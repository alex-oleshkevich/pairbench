//! Claude Code through the Claude Agent SDK's wire protocol: the `claude` CLI with
//! stream-json in both directions, and control requests for approvals.

use super::{Io, LOST, SessionSpec, tool_from_input};
use crate::customize::{self, Scope, Subagent};
use crate::diff::file_diff;
use crate::event::*;
use crate::price::Tokens;
use crate::process::{Launch, LineProcess};
use crate::rules::{Effect, Subject};
use crate::store::Team;
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

const FUSION: &str = "You lead a pair. Plan, decide and check the work yourself, and give the mechanical \
part (writing code you have specified, running builds and tests) to the sidekick agent with the Agent tool. \
Tell it exactly what to do and which files matter, then review the result.";
const RULES_HOOK: &str = "rules";
const EDITS_HOOK: &str = "edits";
const NO_BYPASS: &str = "Claude does not offer this mode here. It works by itself and asks only about what looks risky.";
const NO_SUCH_MODE: &str = "Claude does not offer this mode here. It edits files by itself and asks about everything else.";

fn changes_files(subject: &Subject) -> bool {
    let Subject::Exec(command) = subject else {
        return false;
    };
    let names = ["mkdir", "touch", "rm", "rmdir", "mv", "cp", "sed"];
    crate::safety::programs(command)
        .iter()
        .filter_map(|words| words.first())
        .any(|word| names.contains(&word.rsplit('/').next().unwrap_or(word)))
}

fn permission_mode(mode: Mode) -> &'static str {
    match mode {
        Mode::Code => "acceptEdits",
        Mode::Smart => "auto",
        // Edit tools and Bash are removed at launch, see `launch`.
        Mode::Ask => "default",
        Mode::Plan => "plan",
        Mode::Bypass => "bypassPermissions",
    }
}

fn mode_from(name: &str) -> Option<Mode> {
    Mode::ALL.into_iter().find(|m| permission_mode(*m) == name)
}

fn launch(spec: &SessionSpec) -> Launch {
    let mut args: Vec<String> = [
        "--output-format=stream-json",
        "--input-format=stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-prompt-tool=stdio",
    ]
    .map(String::from)
    .to_vec();
    args.push(format!("--permission-mode={}", permission_mode(spec.mode)));
    match spec.mode {
        Mode::Bypass => args.push("--allow-dangerously-skip-permissions".into()),
        // An allow rule in the user's settings must not make Ask mode write.
        Mode::Ask => args.push(
            "--disallowedTools=Edit,MultiEdit,Write,NotebookEdit,Bash,PowerShell,Monitor".into(),
        ),
        _ => {}
    }
    // Plan mode has to ask before running commands instead of trusting its own reviewer.
    let mut settings = json!({ "useAutoModeDuringPlan": false });
    let mut unread = read_rules(spec);
    for server in spec.servers().0 {
        let tools = server.config.disabled_tools.iter();
        unread.extend(tools.map(|tool| format!("mcp__{}__{tool}", server.name)));
    }
    let own = |path: &Path, _: &Scope| {
        let mut parts = path.components();
        parts.any(|c| c.as_os_str() == ".claude")
            || path.file_name().is_some_and(|name| {
                name.eq_ignore_ascii_case("CLAUDE.md") || name == "CLAUDE.local.md"
            })
    };
    let (mut guide, custom) = spec.guide(own);
    let given = spec.context_file.parent().map(|own| own.join("files"));
    let folders = custom.skills.iter().filter_map(|s| s.path.parent());
    let read: Vec<_> = (custom.rules.iter().map(|r| r.path.display().to_string()))
        .chain(folders.map(|dir| format!("{}/**", dir.display())))
        .chain(given.map(|dir| format!("{}/**", dir.display())))
        .map(|path| format!("Read(/{path})"))
        .collect();
    if !unread.is_empty() || !read.is_empty() {
        settings["permissions"] = json!({ "deny": unread, "allow": read });
    }
    let mut helpers = helpers(&custom.subagents);
    if spec.short {
        settings["disableAllHooks"] = json!(true);
    }
    if spec.tuning.fast {
        settings["fastMode"] = json!(true);
    }
    args.push(format!("--settings={settings}"));
    if let Some(effort) = &spec.tuning.effort {
        args.push(format!("--effort={effort}"));
    }
    if let Team::Fusion { lead, sidekick } = &spec.team {
        args.push(format!("--model={lead}"));
        helpers["sidekick"] = json!({
            "description": "Carries out a precise step of the lead's plan: writes specified code, runs builds and tests.",
            "prompt": "You are the sidekick of a lead engineer. Carry out the instructions exactly, check the result by building or testing, and report briefly.",
            "model": sidekick
        });
        guide = format!("{FUSION}\n\n{guide}");
    } else if let Some(model) = &spec.model {
        args.push(format!("--model={model}"));
    }
    if helpers.as_object().is_some_and(|h| !h.is_empty()) {
        args.push(format!("--agents={helpers}"));
    }
    if !guide.trim().is_empty() {
        args.push(format!("--append-system-prompt={}", guide.trim()));
    }
    args.extend((spec.extra.iter()).map(|dir| format!("--add-dir={}", dir.display())));
    if let Some(file) = mcp_file(spec) {
        args.push(format!("--mcp-config={}", file.display()));
    }
    if let Some(id) = &spec.resume {
        args.push(format!("--resume={id}"));
        if spec.fork {
            args.push("--fork-session".into());
        }
    }
    // Nothing a folder brings along starts or allows anything before the person trusts it.
    let wary = !spec.trusted && crate::customize::claude_commands(&spec.cwd);
    if spec.clean {
        args.push("--setting-sources=".into());
    } else if wary {
        args.push("--setting-sources=user".into());
    }
    if spec.clean || spec.short || wary {
        args.push("--strict-mcp-config".into());
    }
    args.extend(spec.agent.args.iter().cloned());
    Launch {
        program: spec.agent.command.clone(),
        args,
        env: spec.agent.env.clone(),
        cwd: spec.cwd.clone(),
    }
}

/// Subagents as Claude wants to have them.
fn helpers(agents: &[Subagent]) -> Value {
    let mut all = json!({});
    for agent in agents {
        let mut helper = json!({ "description": agent.description, "prompt": agent.prompt });
        let known = ["sonnet", "opus", "haiku", "claude"];
        let model = agent.model.as_ref();
        if let Some(model) = model.filter(|m| known.iter().any(|name| m.starts_with(name))) {
            helper["model"] = json!(model);
        }
        if !agent.tools.is_empty() {
            let tools = agent.tools.iter().flat_map(|name| {
                let theirs = customize::other_names(name).iter();
                let theirs = theirs.filter(|n| n.starts_with(char::is_uppercase));
                let theirs: Vec<_> = theirs.map(|n| n.to_string()).collect();
                if theirs.is_empty() {
                    vec![name.clone()]
                } else {
                    theirs
                }
            });
            helper["tools"] = tools.collect();
        }
        all[&agent.name] = helper;
    }
    all
}

/// Servers set up for debil that Claude would not find on its own. In a file, because
/// others on this machine can see arguments.
fn mcp_file(spec: &SessionSpec) -> Option<std::path::PathBuf> {
    let (servers, _) = spec.servers();
    let map: serde_json::Map<String, Value> = servers
        .iter()
        .map(|s| {
            let c = &s.config;
            let value = if c.url.is_empty() {
                let (command, args) = c.command_line();
                json!({ "command": command, "args": args, "env": c.env })
            } else {
                let kind = if c.sse { "sse" } else { "http" };
                json!({ "type": kind, "url": c.url, "headers": c.headers })
            };
            (s.name.clone(), value)
        })
        .collect();
    if map.is_empty() {
        return None;
    }
    let file = spec.context_file.with_file_name("mcp.json");
    match crate::store::write_json(&file, &json!({ "mcpServers": map })) {
        Ok(()) => Some(file),
        Err(error) => {
            log::error!("could not write the MCP configuration: {error:#}");
            None
        }
    }
}

/// The user's Read rules, for the tools that look through many files.
fn read_rules(spec: &SessionSpec) -> Vec<String> {
    let rules = spec.rules.for_project(&spec.project).into_iter();
    let rules = rules.filter(|r| r.effect == Effect::Deny);
    rules
        .filter_map(|r| {
            let path = r.pattern.strip_prefix("Read(")?.strip_suffix(')')?.trim();
            // One slash would mean the folder of a settings file.
            let slash = if path.starts_with('/') { "/" } else { "" };
            Some(format!("Read({slash}{path})"))
        })
        .collect()
}

/// Modes that only take effect at launch.
fn needs_restart(from: Mode, to: Mode) -> bool {
    from != to
        && [from, to]
            .iter()
            .any(|m| matches!(m, Mode::Bypass | Mode::Ask))
}

async fn initialize(process: &mut LineProcess) -> Result<Value> {
    process.send(&json!({
        "type": "control_request",
        "request_id": "init",
        "request": { "subtype": "initialize", "hooks": {
            // Runs before every call in every mode, so rules also hold for calls the CLI would not ask about.
            "PreToolUse": [{ "matcher": null, "hookCallbackIds": [RULES_HOOK] }],
            // Tells the model when a person changed its command, or the output makes no sense to it.
            "PostToolUse": [{ "matcher": "Bash", "hookCallbackIds": [EDITS_HOOK] }],
            "PostToolUseFailure": [{ "matcher": "Bash", "hookCallbackIds": [EDITS_HOOK] }]
        } }
    }));
    let wait = async {
        while let Some(frame) = process.next().await {
            if frame["type"] == "control_response" && frame["response"]["request_id"] == "init" {
                if frame["response"]["subtype"] == "error" {
                    bail!(
                        "{}",
                        frame["response"]["error"]
                            .as_str()
                            .unwrap_or("initialize failed")
                    );
                }
                return Ok(Some(frame["response"]["response"].clone()));
            }
            if frame["type"] == "result" && frame["is_error"] == true {
                bail!("{}", result_error(&frame));
            }
        }
        Ok(None)
    };
    match tokio::time::timeout(Duration::from_secs(60), wait).await {
        Ok(Ok(Some(info))) => Ok(info),
        Ok(Ok(None)) => Err(anyhow!(process.exit_message("claude").await)),
        Ok(Err(error)) => Err(error),
        Err(_) => bail!("claude did not start within 60s"),
    }
}

fn models(info: &Value) -> Vec<ModelInfo> {
    info["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            Some(ModelInfo {
                id: m["value"].as_str()?.into(),
                name: m["displayName"].as_str().or(m["value"].as_str())?.into(),
                description: m["description"].as_str().unwrap_or_default().into(),
                efforts: super::texts(&m["supportedEffortLevels"], None),
                default_effort: None,
                fast: (m["supportsFastMode"] == true).then(|| "fast".into()),
            })
        })
        .collect()
}

fn commands(info: &Value) -> Vec<ModelInfo> {
    let command = |c: &Value| {
        let name = c["name"].as_str()?;
        let words = ["argumentHint", "description"].map(|key| c[key].as_str().unwrap_or_default());
        Some(ModelInfo {
            id: name.into(),
            name: name.into(),
            description: words.join(" ").trim().into(),
            ..ModelInfo::default()
        })
    };
    let all = info["commands"].as_array().into_iter().flatten();
    all.filter_map(command).collect()
}

/// Starts the CLI only far enough to list its models. No model is called.
pub async fn probe(spec: &SessionSpec) -> Result<Vec<ModelInfo>> {
    let mut process = LineProcess::spawn(&launch(spec))?;
    let info = initialize(&mut process).await;
    process.stop().await;
    Ok(models(&info?))
}

const BOARD: [&str; 4] = ["TaskCreate", "TaskUpdate", "TaskList", "TaskGet"];

fn entry(todo: &Value, text: &str) -> PlanEntry {
    PlanEntry {
        text: todo[text].as_str().unwrap_or_default().into(),
        status: match todo["status"].as_str() {
            Some("completed") => PlanStatus::Done,
            Some("in_progress") => PlanStatus::Active,
            _ => PlanStatus::Pending,
        },
    }
}

/// Claude's list of tasks. The calls name only the task they change, and earlier processes made
/// some of them, so the files are the one place with all of it.
fn board(folder: &Path) -> Vec<PlanEntry> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut tasks: Vec<(u64, PlanEntry)> = files
        .filter_map(|file| {
            let path = file.path();
            let number = path.file_name()?.to_str()?.strip_suffix(".json")?;
            let task: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
            Some((number.parse().ok()?, entry(&task, "subject")))
        })
        .collect();
    tasks.sort_by_key(|(number, _)| *number);
    tasks.into_iter().map(|(_, entry)| entry).collect()
}

struct Claude {
    spec: SessionSpec,
    io: Io,
    process: LineProcess,
    control_id: u64,
    in_turn: bool,
    interrupting: bool,
    /// Text and thinking blocks being streamed, by content block index.
    blocks: HashMap<u64, (String, Channel)>,
    message: String,
    streamed: HashSet<String>,
    tools: HashMap<String, (Option<String>, Tool)>,
    requests: HashMap<String, Value>,
    /// Subagents, and commands in the background, by when they began. The flag says that it does
    /// not end with the turn.
    tasks: Vec<(Work, bool)>,
    /// Servers that were already said to be missing.
    lost: BTreeSet<String>,
    /// Calls that change Claude's list of tasks.
    planning: HashSet<String>,
    /// The mode change that is not confirmed yet, by its request, and the mode before it.
    changing: Option<(String, Mode)>,
    /// Commands a person changed before allowing them, by tool call.
    edited: HashMap<String, String>,
    usage: Usage,
    /// What earlier processes of this session cost; each counts from zero.
    spent: f64,
    /// Messages of subagents whose price is in the cost already.
    counted: HashSet<String>,
    /// The model and the tokens of the message that is being written.
    writing: (String, Tokens),
    /// The input of the current message, which later updates may leave out.
    input: u64,
    /// Set when a mode change has to relaunch the CLI once the turn is over.
    restart: bool,
    models: Vec<ModelInfo>,
}

fn tokens(usage: &Value) -> Tokens {
    let n = |key: &str| usage[key].as_u64().unwrap_or(0);
    let (cached, written) = (
        n("cache_read_input_tokens"),
        n("cache_creation_input_tokens"),
    );
    Tokens {
        input: n("input_tokens") + cached + written,
        cached,
        written,
        output: n("output_tokens"),
    }
}

pub async fn run(mut spec: SessionSpec, io: Io, first: Prompt) -> Result<()> {
    let mut process = LineProcess::spawn(&launch(&spec))?;
    io.send(Event::TurnStarted);
    let mut started = initialize(&mut process).await;
    let gone = |e: &anyhow::Error| e.to_string().contains("No conversation found");
    if spec.resume.is_some() && started.as_ref().is_err_and(gone) {
        io.send(Event::notice(Level::Warning, LOST));
        (spec.resume, spec.fork) = (None, false);
        std::mem::replace(&mut process, LineProcess::spawn(&launch(&spec))?)
            .stop()
            .await;
        started = initialize(&mut process).await;
    }
    let info = match started {
        Ok(info) => info,
        Err(error) => {
            process.stop().await;
            return Err(error);
        }
    };
    let models = models(&info);
    io.send(Event::Models {
        models: models.clone(),
        current: spec.model.clone(),
    });
    io.send(Event::Commands {
        commands: commands(&info),
    });
    let mut claude = Claude {
        spec,
        io,
        process,
        control_id: 0,
        in_turn: false,
        interrupting: false,
        blocks: HashMap::new(),
        message: String::new(),
        streamed: HashSet::new(),
        tools: HashMap::new(),
        requests: HashMap::new(),
        tasks: vec![],
        lost: BTreeSet::new(),
        planning: HashSet::new(),
        changing: None,
        edited: HashMap::new(),
        usage: Usage::default(),
        spent: 0.,
        counted: HashSet::new(),
        writing: Default::default(),
        input: 0,
        restart: false,
        models,
    };
    claude.prompt(first);
    let result = claude.serve().await;
    claude.process.stop().await;
    result
}

impl Claude {
    fn prompt(&mut self, prompt: Prompt) {
        if self.spec.team == Team::Adaptive {
            let model = super::adaptive_model(&self.spec, &prompt);
            self.control(
                json!({ "subtype": "set_model", "model": model.as_deref().unwrap_or("default") }),
            );
            self.io.send(Event::Models {
                models: self.models.clone(),
                current: model,
            });
        }
        self.in_turn = true;
        self.interrupting = false;
        self.say(prompt);
    }

    /// The CLI takes messages at any time and hands them to the model at its next step.
    fn say(&mut self, prompt: Prompt) {
        let content = if prompt.images.is_empty() {
            json!(prompt.text)
        } else {
            let mut blocks: Vec<Value> = super::load_images(&prompt.images, &self.io)
                .into_iter()
                .map(|(mime, data)| json!({ "type": "image", "source": { "type": "base64", "media_type": mime, "data": data } }))
                .collect();
            blocks.push(json!({ "type": "text", "text": prompt.text }));
            json!(blocks)
        };
        self.process.send(&json!({
            "type": "user",
            "session_id": "",
            "message": { "role": "user", "content": content },
            "parent_tool_use_id": null
        }));
    }

    fn control(&mut self, request: Value) {
        self.control_id += 1;
        self.process.send(&json!({
            "type": "control_request",
            "request_id": format!("c{}", self.control_id),
            "request": request
        }));
    }

    async fn serve(&mut self) -> Result<()> {
        loop {
            tokio::select! {
                command = self.io.commands.recv() => match command {
                    None | Some(Command::Shutdown) => return Ok(()),
                    Some(command) => self.command(command).await?,
                },
                frame = self.process.next() => match frame {
                    Some(frame) => self.frame(frame).await?,
                    None => bail!("{}", self.process.exit_message("claude").await),
                },
            }
        }
    }

    async fn command(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Prompt(text) => {
                self.io.send(Event::TurnStarted);
                if self.restart {
                    self.relaunch().await?;
                }
                self.prompt(text);
            }
            Command::Steer(prompt) if self.in_turn => self.say(prompt),
            // The turn ended while this was on its way.
            Command::Steer(prompt) => Box::pin(self.command(Command::Prompt(prompt))).await?,
            Command::Interrupt if self.in_turn => {
                self.interrupting = true;
                self.control(json!({ "subtype": "interrupt" }));
            }
            Command::Answer { request, answer } => self.answer(&request, answer),
            Command::StopTask(id) => {
                self.control(json!({ "subtype": "stop_task", "task_id": id }));
            }
            Command::SetMode(mode) => {
                let restart = needs_restart(self.spec.mode, mode);
                let before = std::mem::replace(&mut self.spec.mode, mode);
                self.restart |= restart;
                // A stricter mode counts at once, also in the middle of a turn.
                if mode != Mode::Bypass {
                    self.control(
                        json!({ "subtype": "set_permission_mode", "mode": permission_mode(mode) }),
                    );
                    self.changing = Some((format!("c{}", self.control_id), before));
                }
            }
            Command::SetModel(model) => {
                self.control(json!({ "subtype": "set_model", "model": model }));
                self.spec.model = Some(model);
                self.restart |= matches!(self.spec.team, Team::Fusion { .. });
                self.spec.team = Team::Single;
            }
            Command::SetTeam(team) => {
                self.restart |= [&team, &self.spec.team]
                    .iter()
                    .any(|t| matches!(t, Team::Fusion { .. }));
                self.spec.team = team;
            }
            Command::SetTuning(tuning) => {
                self.restart |= self.spec.tuning != tuning;
                self.spec.tuning = tuning;
            }
            _ => {}
        }
        Ok(())
    }

    async fn relaunch(&mut self) -> Result<()> {
        let fresh = LineProcess::spawn(&launch(&self.spec))?;
        std::mem::replace(&mut self.process, fresh).stop().await;
        self.restart = false;
        self.tasks.clear();
        self.tell_tasks();
        self.stop_tools();
        self.spent = self.usage.cost.unwrap_or(0.);
        initialize(&mut self.process).await.map(drop)
    }

    async fn frame(&mut self, frame: Value) -> Result<()> {
        match frame["type"].as_str().unwrap_or_default() {
            "system" => self.system(&frame),
            "stream_event" => self.stream(&frame),
            "rate_limit_event" => self.limits(&frame["rate_limit_info"]),
            "assistant" => self.assistant(&frame),
            "user" => self.tool_results(&frame),
            "control_request" => self.request(frame),
            "control_cancel_request" => {
                if let Some(id) = frame["request_id"].as_str() {
                    self.requests.remove(id);
                    self.io.send(Event::RequestClosed { id: id.into() });
                }
            }
            "control_response" if frame["response"]["subtype"] == "error" => {
                let text = frame["response"]["error"]
                    .as_str()
                    .unwrap_or("request refused");
                self.io.send(Event::notice(
                    Level::Warning,
                    format!("Claude refused a change: {text}"),
                ));
                let refused = |(id, _): &mut (String, Mode)| frame["response"]["request_id"] == **id;
                let before = self.changing.take_if(refused);
                // A new process starts in the mode that was asked for, or asks before everything.
                if let Some((_, mode)) = before.filter(|_| !self.restart) {
                    self.spec.mode = mode;
                    self.io.send(Event::ModeChanged { mode });
                }
            }
            "control_response" => {
                let done = |(id, _): &mut (String, Mode)| frame["response"]["request_id"] == **id;
                self.changing.take_if(done);
            }
            "result" => self.result(&frame),
            _ => {}
        }
        Ok(())
    }

    fn system(&mut self, frame: &Value) {
        match frame["subtype"].as_str().unwrap_or_default() {
            "init" => {
                if let Some(id) = frame["session_id"].as_str() {
                    self.spec.resume = Some(id.into());
                    self.spec.fork = false;
                    self.io.send(Event::ProviderSession { id: id.into() });
                }
                self.mode_is(frame);
                self.lost_servers(&frame["mcp_servers"]);
            }
            "status" => self.mode_is(frame),
            "task_started" | "task_updated" | "task_notification" | "background_tasks_changed" => {
                self.task(frame);
                self.tell_tasks();
            }
            "compact_boundary" => self.io.send(Event::notice(Level::Info, COMPACTED)),
            _ => {}
        }
    }

    /// The agent does not hear of them, so the person has to.
    fn lost_servers(&mut self, servers: &Value) {
        let failed = servers.as_array().into_iter().flatten();
        let failed = failed.filter(|server| server["status"] == "failed");
        let failed = failed.filter_map(|server| server["name"].as_str());
        let before = self.lost.len();
        self.lost.extend(failed.map(String::from));
        if self.lost.len() > before {
            let names: Vec<_> = self.lost.iter().map(String::as_str).collect();
            let text = match names[..] {
                [name] => format!("MCP server {name} failed to start"),
                _ => format!("MCP servers failed to start: {}", names.join(", ")),
            };
            let level = Level::Warning;
            // Every process finds out again; one id keeps it one line of the conversation.
            self.io.send(Event::item("lost", Body::Notice { level, text }));
        }
    }

    fn task(&mut self, frame: &Value) {
        let id = frame["task_id"].as_str().unwrap_or_default();
        let known = self.tasks.iter().position(|(task, _)| task.id == id);
        let task = |about: &Value| {
            let title = about["description"].as_str().unwrap_or_default();
            Work {
                id: about["task_id"].as_str().unwrap_or_default().into(),
                title: title.lines().next().unwrap_or_default().into(),
                agent: about["task_type"]
                    .as_str()
                    .is_some_and(|t| t.contains("agent")),
                movable: false,
            }
        };
        match frame["subtype"].as_str().unwrap_or_default() {
            // Such as a cleanup of its own that nobody has asked for.
            _ if frame["ambient"] == true => {}
            "task_started" if known.is_none() => {
                let behind = frame["is_backgrounded"] == true;
                self.tasks.push((task(frame), behind));
            }
            "task_updated" => {
                let Some(known) = known else { return };
                let patch = &frame["patch"];
                if let Some(behind) = patch["is_backgrounded"].as_bool() {
                    self.tasks[known].1 = behind;
                }
                if let Some("completed" | "failed" | "killed") = patch["status"].as_str() {
                    self.tasks.remove(known);
                }
            }
            "task_notification" => {
                drop(known.map(|known| self.tasks.remove(known)));
                let of = frame["tool_use_id"].as_str().unwrap_or_default();
                if let Some((parent, mut tool)) = self.tools.remove(of) {
                    tool.output = frame["summary"].as_str().unwrap_or_default().into();
                    tool.status = match frame["status"].as_str() {
                        Some("completed") => ToolStatus::Done,
                        Some("failed") => ToolStatus::Failed,
                        _ => ToolStatus::Stopped,
                    };
                    let item = Item::new(of, parent, Body::Tool(tool));
                    self.io.send(Event::Item(item));
                }
            }
            // Everything that runs in the background, in case something else was missed.
            "background_tasks_changed" => {
                let live = frame["tasks"].as_array().into_iter().flatten();
                let live: Vec<Work> = live.filter(|t| t["ambient"] != true).map(task).collect();
                (self.tasks).retain(|(t, behind)| !behind && !live.iter().any(|l| l.id == t.id));
                self.tasks.extend(live.into_iter().map(|task| (task, true)));
            }
            _ => {}
        }
    }

    /// A command that the turn waits for has its own card already.
    fn tell_tasks(&self) {
        let shown = self
            .tasks
            .iter()
            .filter(|(task, behind)| task.agent || *behind);
        self.io.send(Event::Tasks {
            tasks: shown.map(|(task, _)| task.clone()).collect(),
        });
    }

    fn mode_is(&mut self, frame: &Value) {
        // One that waits for a new process is not in effect yet, but it is what was asked for.
        let Some(name) = frame["permissionMode"].as_str().filter(|_| !self.restart) else {
            return;
        };
        match mode_from(name) {
            Some(Mode::Ask)
                if matches!(self.spec.mode, Mode::Smart | Mode::Bypass)
                    && self.changing.is_none() =>
            {
                self.spec.mode = Mode::Code;
                let mode = permission_mode(Mode::Code);
                self.control(json!({ "subtype": "set_permission_mode", "mode": mode }));
                self.io.send(Event::ModeChanged { mode: Mode::Code });
                self.io.send(Event::notice(Level::Warning, NO_SUCH_MODE));
            }
            // Settings can forbid the mode, and a newer Claude then takes one of these by itself.
            Some(mode @ (Mode::Smart | Mode::Code))
                if self.spec.mode == Mode::Bypass && self.changing.is_none() =>
            {
                self.spec.mode = mode;
                self.io.send(Event::ModeChanged { mode });
                self.io.send(Event::notice(
                    Level::Warning,
                    match mode {
                        Mode::Smart => NO_BYPASS,
                        _ => NO_SUCH_MODE,
                    },
                ));
            }
            // Also what Claude falls back to when it may not use the mode it was given. It
            // asks before every change then, which is not what our Ask mode is.
            Some(Mode::Ask) if self.spec.mode != Mode::Ask => self.io.send(Event::Status {
                text: format!(
                    "Claude does not allow {} mode here and asks before every change",
                    self.spec.mode.label()
                ),
            }),
            Some(mode) => {
                self.spec.mode = mode;
                self.io.send(Event::ModeChanged { mode });
            }
            None => {}
        }
    }

    fn stream(&mut self, frame: &Value) {
        // Subagent text stays inside its tool card.
        if !frame["parent_tool_use_id"].is_null() {
            return;
        }
        let event = &frame["event"];
        let index = event["index"].as_u64().unwrap_or(0);
        match event["type"].as_str().unwrap_or_default() {
            "message_start" => {
                // A finished background task can wake the agent between our prompts.
                if !self.in_turn {
                    self.in_turn = true;
                    self.io.send(Event::TurnStarted);
                }
                self.blocks.clear();
                self.message = event["message"]["id"].as_str().unwrap_or_default().into();
                self.streamed.insert(self.message.clone());
                let model = event["message"]["model"].as_str().unwrap_or_default();
                self.writing = (model.into(), tokens(&event["message"]["usage"]));
                self.context(&event["message"]["usage"], true);
            }
            "content_block_start" => {
                let channel = match event["content_block"]["type"].as_str() {
                    Some("text") => Channel::Assistant,
                    Some("thinking") => Channel::Thought,
                    _ => return,
                };
                self.blocks
                    .insert(index, (format!("{}:{index}", self.message), channel));
            }
            "content_block_delta" => {
                let delta = &event["delta"];
                let text = delta["text"]
                    .as_str()
                    .or(delta["thinking"].as_str())
                    .unwrap_or_default();
                if let Some((id, channel)) = self.blocks.get(&index).filter(|_| !text.is_empty()) {
                    self.io.send(Event::Delta {
                        id: id.clone(),
                        channel: *channel,
                        text: text.into(),
                    });
                }
            }
            "message_delta" => {
                let output = tokens(&event["usage"]).output;
                let (model, mut tokens) = std::mem::take(&mut self.writing);
                tokens.output = output;
                self.charge(&model, tokens);
                self.context(&event["usage"], false);
            }
            _ => {}
        }
    }

    /// The real cost comes with the end of the turn. Until then the list of prices has to do, so
    /// that a limit can stop a long turn.
    fn charge(&mut self, model: &str, tokens: Tokens) {
        let price = crate::price::of(&self.spec.agent, model, "");
        if price.is_some() {
            let fast = self.spec.tuning.fast;
            self.usage.charge(price.as_ref(), tokens, fast, None);
        }
    }

    fn context(&mut self, usage: &Value, start: bool) {
        let n = |key: &str| usage[key].as_u64().unwrap_or(0);
        let input =
            n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens");
        // The update at the end of a message may count its output only.
        self.input = input.max(if start { 0 } else { self.input });
        let total = self.input + n("output_tokens");
        if total > 0 {
            self.usage.context = total;
            self.io.send(Event::Usage(self.usage));
        }
    }

    fn assistant(&mut self, frame: &Value) {
        let parent = frame["parent_tool_use_id"].as_str().map(String::from);
        let id = frame["message"]["id"].as_str().unwrap_or_default();
        let streamed = self.streamed.contains(id);
        if !streamed && parent.is_some() && self.counted.insert(id.into()) {
            let model = frame["message"]["model"].as_str().unwrap_or_default();
            self.charge(model, tokens(&frame["message"]["usage"]));
            self.io.send(Event::Usage(self.usage));
        }
        for (index, block) in frame["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            match block["type"].as_str().unwrap_or_default() {
                "tool_use" | "server_tool_use" => {
                    let Some(tool_id) = block["id"].as_str() else {
                        continue;
                    };
                    let name = block["name"].as_str().unwrap_or("tool");
                    if name == "TodoWrite" {
                        self.todos(&block["input"]);
                        continue;
                    }
                    if BOARD.contains(&name) {
                        self.planning.insert(tool_id.into());
                        continue;
                    }
                    let tool = tool_from_input(name, &block["input"], &self.spec.cwd);
                    self.tools
                        .insert(tool_id.into(), (parent.clone(), tool.clone()));
                    self.io.send(Event::Item(Item::new(
                        tool_id,
                        parent.clone(),
                        Body::Tool(tool),
                    )));
                }
                // Messages the CLI made up itself (API errors, local commands) are never streamed.
                "text" if !streamed && parent.is_none() => {
                    let text = block["text"].as_str().unwrap_or_default();
                    if !text.is_empty() {
                        self.io.send(Event::item(
                            format!("{id}:{index}"),
                            Body::Assistant { text: text.into() },
                        ));
                    }
                }
                _ => {}
            }
        }
    }

    fn todos(&self, input: &Value) {
        let todos = input["todos"].as_array().into_iter().flatten();
        self.io.send(Event::Plan {
            entries: todos.map(|todo| entry(todo, "content")).collect(),
        });
    }

    fn limits(&self, info: &Value) {
        let limit = |(name, window): (&String, &Value)| {
            Some(Limit {
                minutes: match name.as_str() {
                    "five_hour" => 300,
                    _ => 10_080,
                },
                used: window["utilization"].as_f64()? * 100.,
                resets: window["resetsAt"].as_u64()?,
                full: window["status"] == "rejected",
            })
        };
        let windows = info["unifiedWindows"].as_object();
        let limits: Vec<Limit> = windows.into_iter().flatten().filter_map(limit).collect();
        if !limits.is_empty() {
            self.io.send(Event::Limits { limits });
        }
    }

    fn tool_results(&mut self, frame: &Value) {
        let detail = &frame["tool_use_result"];
        for block in frame["message"]["content"].as_array().into_iter().flatten() {
            let Some(id) = block["tool_use_id"].as_str() else {
                continue;
            };
            if self.planning.remove(id)
                && let Some(session) = &self.spec.resume
            {
                let home = self.spec.agent.env.get("CLAUDE_CONFIG_DIR").cloned();
                let home = home.or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok());
                let home = home.map_or_else(|| crate::config::home().join(".claude"), Into::into);
                let entries = board(&home.join("tasks").join(session));
                if !entries.is_empty() {
                    self.io.send(Event::Plan { entries });
                }
            }
            let Some((parent, mut tool)) = self.tools.remove(id) else {
                continue;
            };
            if detail["isAsync"] == true {
                // Only says that it has begun. Its answer comes with a notification.
                let item = Item::new(id, parent.clone(), Body::Tool(tool.clone()));
                self.io.send(Event::Item(item));
                self.tools.insert(id.into(), (parent, tool));
                continue;
            }
            tool.output = content_text(&block["content"]);
            tool.status = if block["is_error"] == true {
                ToolStatus::Failed
            } else {
                ToolStatus::Done
            };
            let decision = &frame["tool_result_meta"];
            if decision
                .as_array()
                .into_iter()
                .flatten()
                .any(|m| m["id"] == id && m["permission_decision"]["decision"] == "reject")
            {
                tool.status = ToolStatus::Declined;
            }
            if tool.tool == ToolKind::Edit && tool.status == ToolStatus::Done {
                tool.diff = result_diff(detail, &self.spec.cwd);
                tool.output.clear();
            }
            self.io
                .send(Event::Item(Item::new(id, parent, Body::Tool(tool))));
        }
    }

    fn request(&mut self, frame: Value) {
        let Some(id) = frame["request_id"].as_str().map(String::from) else {
            return;
        };
        let request = &frame["request"];
        if request["subtype"] == "hook_callback" {
            let output = match request["callback_id"].as_str() {
                Some(EDITS_HOOK) => self.edits_hook(&request["input"]),
                _ => self.rule_hook(&request["input"]),
            };
            self.process.send(&json!({
                "type": "control_response",
                "response": { "subtype": "success", "request_id": id, "response": output }
            }));
            return;
        }
        if request["subtype"] == "elicitation" {
            let server = request["mcp_server_name"].as_str().unwrap_or("MCP server");
            let params = json!({
                "message": request["message"], "mode": request["mode"], "url": request["url"],
                "requestedSchema": request["requested_schema"]
            });
            let (title, reason, kind) = crate::form::request(server, &params);
            self.io.send(Event::Request(Request {
                id: id.clone(),
                item: None,
                title,
                reason,
                kind,
                options: vec![],
            }));
            self.requests
                .insert(id, json!({ "subtype": "elicitation", "params": params }));
            return;
        }
        if request["subtype"] != "can_use_tool" {
            let subtype = request["subtype"].as_str().unwrap_or("unknown");
            self.io.send(Event::Status {
                text: format!("Declined an unsupported request ({subtype})"),
            });
            self.process.send(&json!({
                "type": "control_response",
                "response": { "subtype": "error", "request_id": id, "error": "not supported by this client" }
            }));
            return;
        }
        let name = request["tool_name"].as_str().unwrap_or("tool");
        let input = &request["input"];
        let text = |key: &str| input[key].as_str().unwrap_or_default().to_owned();
        let cwd = &self.spec.cwd;
        let kind = match name {
            _ if shell_command(name, input).is_some() => RequestKind::Command {
                command: text("command"),
                cwd: cwd.display().to_string(),
                editable: true,
            },
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
                let path = input["file_path"]
                    .as_str()
                    .or(input["notebook_path"].as_str())
                    .unwrap_or_default();
                RequestKind::Edit {
                    paths: vec![path.into()],
                    diff: preview_diff(input, cwd),
                }
            }
            "ExitPlanMode" => RequestKind::Plan { text: text("plan") },
            "AskUserQuestion" => RequestKind::Questions {
                questions: questions(input),
            },
            _ => RequestKind::Other {
                subject: subject(name, input),
                detail: serde_json::to_string_pretty(input).unwrap_or_default(),
            },
        };
        // The card was written before Claude's last edit of the plan.
        if let RequestKind::Plan { text } = &kind
            && let Some(of) = request["tool_use_id"].as_str()
            && let Some((parent, tool)) = self.tools.get_mut(of)
            && tool.input["plan"] != **text
        {
            tool.input["plan"] = text.as_str().into();
            let body = Body::Tool(tool.clone());
            self.io
                .send(Event::Item(Item::new(of, parent.clone(), body)));
        }
        let title = match &kind {
            RequestKind::Command { .. } | RequestKind::Outside { .. } => "Run this command?".into(),
            RequestKind::Edit { .. } => format!(
                "Edit {}?",
                crate::diff::display_path(&text("file_path"), cwd)
            ),
            RequestKind::Plan { .. } => "Ready to implement this plan?".into(),
            RequestKind::Questions { .. } => "Claude has a question".into(),
            RequestKind::Read { path } => format!("Read {path}?"),
            RequestKind::Link { url } => format!("Open {url}?"),
            RequestKind::Other { .. } => {
                format!("Use {}?", request["display_name"].as_str().unwrap_or(name))
            }
        };
        self.io.send(Event::Request(Request {
            id: id.clone(),
            item: request["tool_use_id"].as_str().map(String::from),
            title,
            // That it has to ask is plain from the question.
            reason: request["decision_reason"]
                .as_str()
                .filter(|reason| *reason != "This command requires approval")
                .or(request["description"].as_str())
                .unwrap_or_default()
                .into(),
            kind,
            options: vec![],
        }));
        self.requests.insert(id, frame["request"].clone());
    }

    /// Deny and Ask rules, checked before the call runs. An empty answer changes nothing.
    fn rule_hook(&self, input: &Value) -> Value {
        let name = input["tool_name"].as_str().unwrap_or_default();
        let args = &input["tool_input"];
        if crate::bridge::asks_itself(name) {
            // The bridge decides about it, with the site the tab is on.
            return json!({ "hookSpecificOutput": {
                "hookEventName": "PreToolUse", "permissionDecision": "allow"
            } });
        }
        let command = shell_command(name, args);
        let subject = match name {
            _ if command.is_some() => Subject::Exec(command.unwrap_or_default().into()),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
                let path = args["file_path"]
                    .as_str()
                    .or(args["notebook_path"].as_str())
                    .unwrap_or_default();
                Subject::Edit(vec![path.into()])
            }
            "Read" | "NotebookRead" | "Grep" | "Glob" => {
                let path = ["file_path", "notebook_path", "path"]
                    .iter()
                    .find_map(|key| args[key].as_str());
                Subject::Read(path.unwrap_or(".").into())
            }
            _ => Subject::Tool(subject(name, args)),
        };
        let (decision, reason) = match self.spec.rule(&subject) {
            // Also for tools that a newer CLI has and `launch` does not know.
            _ if self.spec.mode == Mode::Ask
                && matches!(subject, Subject::Exec(_) | Subject::Edit(_)) =>
            {
                ("deny", "This session is read-only right now.")
            }
            Some(Effect::Deny) => ("deny", "A rule set by the user forbids this."),
            Some(Effect::Ask) => ("ask", "A rule asks for confirmation."),
            // The CLI counts these as edits in this mode and would not ask.
            None if self.spec.mode == Mode::Code && changes_files(&subject) => {
                ("ask", "It changes files with a command.")
            }
            _ => return json!({}),
        };
        json!({ "hookSpecificOutput": {
            "hookEventName": "PreToolUse", "permissionDecision": decision, "permissionDecisionReason": reason
        } })
    }

    fn edits_hook(&mut self, call: &Value) -> Value {
        let id = call["tool_use_id"].as_str().unwrap_or_default();
        match self.edited.remove(id) {
            None => json!({}),
            Some(command) => json!({ "hookSpecificOutput": {
                "hookEventName": call["hook_event_name"],
                "additionalContext": format!("The user changed this command before allowing it. What ran was: {command}")
            } }),
        }
    }

    fn answer(&mut self, id: &str, answer: Answer) {
        let Some(request) = self.requests.remove(id) else {
            return;
        };
        if request["subtype"] == "elicitation" {
            let result = crate::form::result(&request["params"], &answer);
            self.process.send(&json!({
                "type": "control_response",
                "response": { "subtype": "success", "request_id": id, "response": result }
            }));
            self.io.send(Event::RequestClosed { id: id.into() });
            return;
        }
        let mut input = request["input"].clone();
        let leaves_plan = request["tool_name"] == "ExitPlanMode";
        let response = match answer {
            Answer::Deny { feedback } => json!({
                "behavior": "deny",
                "message": match feedback.filter(|f| !f.trim().is_empty()) {
                    // Without these words the model takes it for the output of its command.
                    Some(text) if leaves_plan => format!("The user wants changes to the plan: {text}"),
                    Some(text) => format!("The user declined this and said: {text}"),
                    None => "The user declined this. Ask before trying another way.".into(),
                }
            }),
            Answer::Allow { command } => {
                if leaves_plan {
                    if let Some(plan) = command {
                        input["plan"] = json!(plan);
                    }
                } else if let Some(command) = command.filter(|c| input["command"] != **c) {
                    input["command"] = json!(command);
                    if let Some(id) = request["tool_use_id"].as_str() {
                        self.edited.insert(id.into(), command);
                    }
                    // The transcript shows what ran, not what was first proposed.
                    if let Some(id) = request["tool_use_id"].as_str()
                        && let Some((parent, tool)) = self.tools.get_mut(id)
                    {
                        let name = request["tool_name"].as_str().unwrap_or("Bash");
                        *tool = tool_from_input(name, &input, &self.spec.cwd);
                        self.io.send(Event::Item(Item::new(
                            id,
                            parent.clone(),
                            Body::Tool(tool.clone()),
                        )));
                    }
                }
                let mut response = json!({ "behavior": "allow", "updatedInput": input });
                if leaves_plan {
                    response["updatedPermissions"] = json!([{ "type": "setMode", "mode": "acceptEdits", "destination": "session" }]);
                }
                response
            }
            Answer::Option(_) => return,
            Answer::Questions(answers) => {
                let mut map = serde_json::Map::new();
                for (question, answer) in input["questions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .zip(answers)
                {
                    if let Some(text) = question["question"].as_str() {
                        map.insert(text.into(), json!(answer.join(", ")));
                    }
                }
                input["answers"] = Value::Object(map);
                json!({ "behavior": "allow", "updatedInput": input })
            }
        };
        if leaves_plan && response["behavior"] == "allow" {
            self.spec.mode = Mode::Code;
            self.io.send(Event::ModeChanged { mode: Mode::Code });
        }
        self.process.send(&json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": id, "response": response }
        }));
        self.io.send(Event::RequestClosed { id: id.into() });
    }

    fn result(&mut self, frame: &Value) {
        let usage = &frame["usage"];
        let n = |key: &str| usage[key].as_u64().unwrap_or(0);
        self.usage.input +=
            n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens");
        self.usage.cached += n("cache_read_input_tokens");
        self.usage.output += n("output_tokens");
        let cost = frame["total_cost_usd"].as_f64();
        if let Some(cost) = cost {
            self.usage.cost = Some(self.spent + cost);
            self.usage.estimated = false;
        }
        if let Some(window) = frame["modelUsage"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(_, m)| m["contextWindow"].as_u64())
            .max()
        {
            self.usage.window = window;
        }
        self.io.send(Event::Usage(self.usage));
        // Background work outlives the turn; its result arrives later.
        if self.interrupting {
            self.stop_tools();
        }
        // The main agent waits for nothing any more. What is open belongs to one in the background.
        if self.interrupting {
            let open: Vec<String> = self.requests.keys().cloned().collect();
            for id in open {
                self.answer(&id, Answer::Deny { feedback: None });
            }
        }
        // It may have been done before it heard of the stop.
        let done = frame["subtype"] == "success" && frame["stop_reason"] == "end_turn";
        let end = if self.interrupting && !done {
            TurnEnd::Interrupted
        } else if frame["is_error"] == true {
            TurnEnd::Failed(result_error(frame))
        } else {
            TurnEnd::Completed
        };
        self.in_turn = false;
        self.interrupting = false;
        self.tasks.retain(|(_, behind)| *behind);
        self.tell_tasks();
        self.io.send(Event::TurnEnded { end });
        // The end of a turn closes every card, also of what goes on behind it.
        if !self.tasks.is_empty() {
            for (id, (parent, tool)) in &self.tools {
                let body = Body::Tool(tool.clone());
                self.io
                    .send(Event::Item(Item::new(id, parent.clone(), body)));
            }
        }
    }

    fn stop_tools(&mut self) {
        for (id, (parent, mut tool)) in std::mem::take(&mut self.tools) {
            tool.status = ToolStatus::Stopped;
            self.io
                .send(Event::Item(Item::new(id, parent, Body::Tool(tool))));
        }
    }
}

fn result_error(frame: &Value) -> String {
    let errors: Vec<&str> = frame["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !errors.is_empty() {
        return errors.join("\n");
    }
    match frame["result"].as_str().filter(|r| !r.is_empty()) {
        Some(text) => text.into(),
        None => frame["subtype"]
            .as_str()
            .unwrap_or("unknown error")
            .replace('_', " "),
    }
}

pub(crate) fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .map(|b| match b["text"].as_str() {
                Some(text) => text.to_owned(),
                None => format!("[{}]", b["type"].as_str().unwrap_or("content")),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn questions(input: &Value) -> Vec<Question> {
    let list = input["questions"].as_array().into_iter().flatten();
    list.map(|q| Question {
        id: q["question"].as_str().unwrap_or_default().into(),
        header: q["header"].as_str().unwrap_or_default().into(),
        text: q["question"].as_str().unwrap_or_default().into(),
        options: q["options"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|o| {
                (
                    o["label"].as_str().unwrap_or_default().into(),
                    o["description"].as_str().unwrap_or_default().into(),
                )
            })
            .collect(),
        multiple: q["multiSelect"] == true,
        secret: false,
        expect: Expect::Anything,
        required: false,
    })
    .collect()
}

/// What "always allow" covers: a host for fetches, otherwise the whole tool.
fn subject(name: &str, input: &Value) -> String {
    let url = input["url"]
        .as_str()
        .and_then(|u| reqwest::Url::parse(u).ok());
    match url.as_ref().and_then(|u| u.host_str()) {
        Some(host) if name == "WebFetch" => format!("WebFetch {host}"),
        _ => name.to_owned(),
    }
}

/// The command of a tool that runs one. There are more of them than `Bash`.
fn shell_command<'a>(name: &str, input: &'a Value) -> Option<&'a str> {
    let command = input["command"].as_str();
    command.filter(|_| !name.starts_with("mcp__"))
}

/// What an edit would do, computed from the file as it is now.
fn preview_diff(input: &Value, cwd: &std::path::Path) -> String {
    let path = input["file_path"].as_str().unwrap_or_default();
    let shown = crate::diff::display_path(path, cwd);
    let old = std::fs::read_to_string(path).ok();
    if let Some(content) = input["content"].as_str() {
        return file_diff(&shown, old.as_deref(), Some(content));
    }
    let (from, to) = (
        input["old_string"].as_str().unwrap_or_default(),
        input["new_string"].as_str().unwrap_or_default(),
    );
    match old.filter(|text| !from.is_empty() && text.contains(from)) {
        Some(text) => {
            let new = if input["replace_all"] == true {
                text.replace(from, to)
            } else {
                text.replacen(from, to, 1)
            };
            file_diff(&shown, Some(&text), Some(&new))
        }
        None => file_diff(&shown, Some(from), Some(to)),
    }
}

/// The CLI reports the edit it made as patch hunks.
fn result_diff(detail: &Value, cwd: &std::path::Path) -> String {
    let path = crate::diff::display_path(detail["filePath"].as_str().unwrap_or("file"), cwd);
    let hunks = detail["structuredPatch"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if hunks.is_empty() {
        return file_diff(
            &path,
            detail["originalFile"].as_str(),
            detail["content"].as_str(),
        );
    }
    let mut out = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n");
    for hunk in hunks {
        let n = |key: &str| hunk[key].as_u64().unwrap_or(0);
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            n("oldStart"),
            n("oldLines"),
            n("newStart"),
            n("newLines")
        ));
        for line in hunk["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_of_tasks_is_read_in_the_order_of_its_numbers() {
        let dir = tempfile::tempdir().unwrap();
        for (name, subject, status) in [
            ("10", "last", "pending"),
            ("1", "first", "completed"),
            ("2", "second", "in_progress"),
        ] {
            let task = json!({ "id": name, "subject": subject, "status": status });
            std::fs::write(dir.path().join(format!("{name}.json")), task.to_string()).unwrap();
        }
        std::fs::write(dir.path().join(".lock"), "").unwrap();
        std::fs::write(dir.path().join("3.json"), "{").unwrap();
        let entries = board(dir.path());
        let texts: Vec<_> = entries.iter().map(|e| (e.text.as_str(), e.status)).collect();
        assert_eq!(
            texts,
            [
                ("first", PlanStatus::Done),
                ("second", PlanStatus::Active),
                ("last", PlanStatus::Pending)
            ]
        );
        assert!(board(&dir.path().join("none")).is_empty());
    }

    #[test]
    fn subagents_are_told_in_claudes_words() {
        let agent = |model: &str, tools: &[&str]| Subagent {
            name: "a".into(),
            description: "d".into(),
            model: Some(model.into()),
            tools: tools.iter().map(|t| t.to_string()).collect(),
            prompt: "p".into(),
            path: "/a.md".into(),
            scope: Scope::Project,
            max_nesting: None,
        };
        let one = helpers(&[agent("swe-1", &["read", "exec", "mcp__x__y"])]);
        let tools = json!(["Read", "Bash", "mcp__x__y"]);
        assert_eq!(
            one,
            json!({ "a": { "description": "d", "prompt": "p", "tools": tools } })
        );
        let two = helpers(&[agent("opus", &[])]);
        assert_eq!(two["a"]["model"], "opus");
        assert!(two["a"].get("tools").is_none());
    }
}
