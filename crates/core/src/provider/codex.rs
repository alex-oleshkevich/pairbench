//! Codex through `codex app-server`, the protocol the Codex SDK and IDE extensions use.

use super::{Io, LOST, PLAN_PROMPT, SessionSpec};
use crate::customize::Scope;
use crate::diff::{display_path, file_diff};
use crate::event::*;
use crate::price::Tokens;
use crate::process::Launch;
use crate::rpc::{Message, Rpc};
use crate::rules;
use crate::store::Team;
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

const START: Duration = Duration::from_secs(60);

/// Codex takes only simple names, and a dot in the key would mean something else.
fn server_key(name: &str) -> String {
    let simple = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    name.chars()
        .map(|c| if simple(c) { c } else { '_' })
        .collect()
}

/// Whether a rule may forbid a command or an edit, or wants to be asked about it.
fn has_limits(spec: &SessionSpec) -> bool {
    let rules = spec.rules.for_project(&spec.project);
    rules.iter().any(|r| {
        r.effect != rules::Effect::Allow
            && (r.pattern.starts_with("Exec(") || r.pattern.starts_with("Edit("))
    })
}

/// What Codex can be told about rules for the tools of MCP servers.
#[derive(Default)]
struct ToolLimits {
    /// Settings below `mcp_servers`, by server.
    servers: BTreeMap<String, Vec<(String, Value)>>,
    /// Rules that it has no way to keep.
    unkept: Vec<String>,
}

fn tool_limits(rules: &[rules::Rule]) -> ToolLimits {
    let mut limits = ToolLimits::default();
    let mut denied: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for rule in rules.iter().filter(|r| r.effect != rules::Effect::Allow) {
        let pattern = rule.pattern.as_str();
        if pattern.starts_with("Exec(") || pattern.starts_with("Edit(") {
            continue;
        }
        let deny = rule.effect == rules::Effect::Deny;
        let of = pattern
            .strip_prefix("Tool(mcp__")
            .and_then(|p| p.strip_suffix(')'))
            .and_then(|p| p.split_once("__"))
            .filter(|(server, _)| !server.contains('*'));
        match of {
            Some((server, "*")) => {
                let set = match deny {
                    true => ("enabled".into(), json!(false)),
                    false => ("default_tools_approval_mode".into(), json!("prompt")),
                };
                limits.servers.entry(server.into()).or_default().push(set);
            }
            Some((server, tool)) if !tool.contains('*') && deny => {
                denied.entry(server).or_default().push(tool);
            }
            Some((server, tool)) if !tool.contains(['*', '.']) => {
                let set = (format!("tools.{tool}.approval_mode"), json!("prompt"));
                limits.servers.entry(server.into()).or_default().push(set);
            }
            _ => limits.unkept.push(pattern.into()),
        }
    }
    for (server, tools) in denied {
        let set = ("disabled_tools".into(), json!(tools));
        limits.servers.entry(server.into()).or_default().push(set);
    }
    limits
}

struct Policy {
    approval: &'static str,
    reviewer: &'static str,
    /// Name in `thread/start`; `turn/start` takes the object form.
    sandbox: &'static str,
}

fn policy(spec: &SessionSpec) -> Policy {
    let (approval, reviewer, sandbox) = match spec.mode {
        Mode::Code => ("untrusted", "user", "workspace-write"),
        Mode::Smart => ("on-request", "auto_review", "workspace-write"),
        Mode::Ask | Mode::Plan => ("never", "user", "read-only"),
        // Codex does not know our rules, so it has to ask, and `request` answers.
        Mode::Bypass if has_limits(spec) => ("untrusted", "user", "danger-full-access"),
        Mode::Bypass => ("never", "user", "danger-full-access"),
    };
    Policy {
        approval,
        reviewer,
        sandbox,
    }
}

/// `extra` are the folders besides the one the session works in.
fn sandbox_policy(name: &str, extra: &[PathBuf]) -> Value {
    match name {
        "workspace-write" => json!({
            "type": "workspaceWrite", "writableRoots": extra, "networkAccess": false,
            "excludeTmpdirEnvVar": false, "excludeSlashTmp": false
        }),
        "danger-full-access" => json!({ "type": "dangerFullAccess" }),
        _ => json!({ "type": "readOnly", "networkAccess": false }),
    }
}

fn launch(spec: &SessionSpec) -> Launch {
    let mut args = vec!["app-server".to_string()];
    if spec.clean || spec.short {
        // Configured MCP servers are switched off by name in `open_thread`.
        for feature in ["hooks", "plugins", "apps", "memories"] {
            args.extend(["--disable".into(), feature.into()]);
        }
    }
    args.extend(spec.agent.args.iter().cloned());
    Launch {
        program: spec.agent.command.clone(),
        args,
        env: spec.agent.env.clone(),
        cwd: spec.cwd.clone(),
    }
}

async fn connect(spec: &SessionSpec) -> Result<Rpc> {
    let mut rpc = Rpc::spawn(&launch(spec))?;
    let info = json!({
        "clientInfo": { "name": "debil", "title": "debil", "version": env!("CARGO_PKG_VERSION") },
        // Codex takes more than one folder and ends a command only for a client that asks for this.
        "capabilities": { "experimentalApi": true }
    });
    if let Err(error) = rpc.call("initialize", info, START).await {
        let tail = rpc.process.stderr_tail();
        rpc.process.stop().await;
        bail!("codex app-server did not start: {error}\n{tail}");
    }
    rpc.notify("initialized", json!({}));
    Ok(rpc)
}

async fn list_models(rpc: &mut Rpc) -> Result<Vec<ModelInfo>> {
    let mut found = Vec::new();
    let mut params = json!({});
    loop {
        let list = rpc.call("model/list", params, START).await?;
        found.extend(list["data"].as_array().into_iter().flatten().cloned());
        if list["nextCursor"].is_null() || list["data"].as_array().is_none_or(Vec::is_empty) {
            break;
        }
        params = json!({ "cursor": list["nextCursor"] });
    }
    let models = found.iter().filter(|m| m["hidden"] != true);
    Ok(models
        .filter_map(|m| {
            Some(ModelInfo {
                id: m["model"].as_str()?.into(),
                name: m["displayName"].as_str().or(m["model"].as_str())?.into(),
                description: m["description"].as_str().unwrap_or_default().into(),
                efforts: super::texts(&m["supportedReasoningEfforts"], Some("reasoningEffort")),
                default_effort: m["defaultReasoningEffort"].as_str().map(String::from),
                fast: fast_tier(&m["serviceTiers"]),
            })
        })
        .collect())
}

/// Which of the ways to answer is the fast one.
fn fast_tier(tiers: &Value) -> Option<String> {
    let mut tiers = tiers.as_array()?.iter();
    let named = |tier: &&Value, key: &str| {
        let name = tier[key].as_str().unwrap_or_default();
        name.to_lowercase().contains("fast")
    };
    let fast = tiers.find(|tier| named(tier, "id") || named(tier, "name"))?;
    fast["id"].as_str().map(String::from)
}

pub async fn probe(spec: &SessionSpec) -> Result<Vec<ModelInfo>> {
    let mut rpc = connect(spec).await?;
    let models = list_models(&mut rpc).await;
    rpc.process.stop().await;
    models
}

struct Shell {
    process: String,
    title: String,
    /// A person stopped it, which Codex tells as a failure.
    stopped: bool,
}

struct Codex {
    spec: SessionSpec,
    io: Io,
    rpc: Rpc,
    thread: String,
    /// What the thread began with. Codex keeps the model of the last turn otherwise.
    model: Option<String>,
    turn: Option<String>,
    /// Stop pressed before the server told us the turn's id.
    interrupt_early: bool,
    /// Guidance that came before the turn had an id.
    early: Vec<Prompt>,
    steering: HashMap<i64, Prompt>,
    start_request: i64,
    /// `turn/start` was sent and not answered yet.
    starting: bool,
    /// A person stopped this turn.
    stopped: bool,
    failure: Option<String>,
    tools: HashMap<String, Tool>,
    /// Commands that run now, by item. They can outlive their turn.
    shells: BTreeMap<String, Shell>,
    /// The commands that Codex was asked to end, by request.
    ending: HashMap<i64, String>,
    /// Edits of subagents, which only their approvals need.
    far: HashMap<String, Tool>,
    /// The turns of subagents that run now, by thread.
    agents: BTreeMap<String, String>,
    /// What the subagents were asked to do.
    names: HashMap<String, String>,
    /// The cards of the subagents, by thread.
    crew: HashMap<String, Tool>,
    requests: HashMap<String, (Value, String, Value)>,
    /// Of the current turn, for its price.
    used_model: Option<String>,
    usage: Usage,
    models: Vec<ModelInfo>,
    /// The thread keeps the last effort it was given.
    kept_effort: bool,
}

pub async fn run(spec: SessionSpec, io: Io, first: Prompt) -> Result<()> {
    io.send(Event::TurnStarted);
    let mut rpc = connect(&spec).await?;
    let opened = open_thread(&spec, &io, &mut rpc).await;
    let (thread, model, models) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            rpc.process.stop().await;
            return Err(error);
        }
    };
    let mut codex = Codex {
        spec,
        io,
        rpc,
        thread,
        model,
        turn: None,
        interrupt_early: false,
        early: vec![],
        steering: HashMap::new(),
        start_request: 0,
        starting: false,
        stopped: false,
        failure: None,
        tools: HashMap::new(),
        shells: BTreeMap::new(),
        ending: HashMap::new(),
        far: HashMap::new(),
        agents: BTreeMap::new(),
        names: HashMap::new(),
        crew: HashMap::new(),
        requests: HashMap::new(),
        used_model: None,
        usage: Usage::default(),
        models,
        kept_effort: false,
    };
    codex.prompt(first);
    let result = codex.serve().await;
    codex.rpc.process.stop().await;
    result
}

/// Gives the id of the thread, its model and all models.
async fn open_thread(
    spec: &SessionSpec,
    io: &Io,
    rpc: &mut Rpc,
) -> Result<(String, Option<String>, Vec<ModelInfo>)> {
    let wanted = policy(spec);
    let mut params = json!({
        "cwd": spec.cwd,
        "approvalPolicy": wanted.approval,
        "approvalsReviewer": wanted.reviewer,
        "sandbox": wanted.sandbox,
    });
    if !spec.extra.is_empty() {
        let folders: Vec<_> = std::iter::once(&spec.cwd).chain(&spec.extra).collect();
        params["runtimeWorkspaceRoots"] = json!(folders);
    }
    if let Some(model) = &spec.model {
        params["model"] = json!(model);
    }
    // Codex finds these two by itself.
    let own = |path: &Path, scope: &Scope| {
        let mut parts = path.components();
        *scope == Scope::Project && path.file_name().is_some_and(|name| name == "AGENTS.md")
            || parts.any(|c| {
                [".agents", ".codex"]
                    .iter()
                    .any(|dir| c.as_os_str() == *dir)
            })
    };
    let guide = spec.guide(own).0;
    if !guide.is_empty() {
        params["developerInstructions"] = json!(guide);
    }
    let mut changes = serde_json::Map::new();
    let limits = tool_limits(&spec.rules.for_project(&spec.project));
    let config = rpc
        .call("config/read", json!({ "cwd": spec.cwd }), START)
        .await?;
    let known = config["config"]["mcp_servers"].as_object();
    let names: Vec<String> = known
        .into_iter()
        .flatten()
        .map(|(name, _)| name.clone())
        .collect();
    if spec.clean || spec.short {
        let off = names.iter();
        changes.extend(off.map(|name| (format!("mcp_servers.{name}.enabled"), json!(false))));
    }
    // A server that Codex does not know must not be mentioned.
    for name in &names {
        for (key, value) in limits.servers.get(name).into_iter().flatten() {
            changes.insert(format!("mcp_servers.{name}.{key}"), value.clone());
        }
    }
    for server in spec.servers().0 {
        // Codex merges a server into its own of the same name and then refuses the mixture.
        if names.contains(&server.name) {
            continue;
        }
        let c = server.config;
        if c.sse {
            let text = format!(
                "The MCP server {} is left out: Codex cannot use servers of the old SSE kind.",
                server.name
            );
            io.send(Event::notice(Level::Warning, text));
            continue;
        }
        let mut value = if c.url.is_empty() {
            json!({ "command": c.command, "args": c.args, "env": c.env })
        } else {
            json!({ "url": c.url, "http_headers": c.headers })
        };
        if [crate::bridge::NAME, crate::bridge::HOST].contains(&server.name.as_str()) {
            // The bridge asks itself, and the person may take a while to answer.
            value["default_tools_approval_mode"] = json!("approve");
            value["tool_timeout_sec"] = json!(3600);
        }
        for (key, limit) in limits.servers.get(&server.name).into_iter().flatten() {
            let place = key
                .split('.')
                .fold(&mut value, |value, key| &mut value[key]);
            *place = limit.clone();
        }
        if let Some(dir) = &c.cwd {
            value["cwd"] = json!(dir);
        }
        // Next to those that rules forbid.
        for tool in &c.disabled_tools {
            match value["disabled_tools"].as_array_mut() {
                Some(tools) => tools.push(json!(tool)),
                None => value["disabled_tools"] = json!([tool]),
            }
        }
        changes.insert(format!("mcp_servers.{}", server_key(&server.name)), value);
    }
    if !limits.unkept.is_empty() {
        io.send(Event::notice(
            Level::Warning,
            format!(
                "Codex has no way to keep to these rules of yours: {}",
                limits.unkept.join(", ")
            ),
        ));
    }
    if !changes.is_empty() {
        params["config"] = Value::Object(changes);
    }
    let method = match &spec.resume {
        Some(id) => {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            if spec.fork {
                "thread/fork"
            } else {
                "thread/resume"
            }
        }
        None => "thread/start",
    };
    let opened = match rpc.call(method, params.clone(), START).await {
        // Anything else may pass, and starting over would lose the conversation for good.
        Err(error) if is_gone(&error.to_string(), spec.resume.as_deref()) => {
            io.send(Event::notice(Level::Warning, format!("{LOST} ({error})")));
            params
                .as_object_mut()
                .expect("an object")
                .retain(|key, _| key != "threadId" && key != "excludeTurns");
            rpc.call("thread/start", params, START).await?
        }
        opened => opened?,
    };
    let thread = opened["thread"]["id"]
        .as_str()
        .ok_or_else(|| anyhow!("codex returned no thread id"))?
        .to_owned();
    io.send(Event::ProviderSession { id: thread.clone() });

    // Managed requirements can overrule what we asked for. Say so instead of showing the wrong mode.
    let sandbox = match opened["sandbox"]["type"].as_str().unwrap_or_default() {
        "workspaceWrite" => "workspace-write",
        "dangerFullAccess" => "danger-full-access",
        "readOnly" => "read-only",
        other => other,
    };
    let (approval, reviewer) = (
        opened["approvalPolicy"].as_str(),
        opened["approvalsReviewer"].as_str(),
    );
    if approval != Some(wanted.approval)
        || reviewer != Some(wanted.reviewer)
        || sandbox != wanted.sandbox
    {
        io.send(Event::notice(
            Level::Warning,
            format!(
                "Codex did not accept {} mode as asked. In effect: approvals {}, reviewed by {}, sandbox {sandbox}.",
                spec.mode.label(),
                approval.unwrap_or("custom"),
                reviewer.unwrap_or("unknown"),
            ),
        ));
    }
    if spec.mode == Mode::Smart && has_limits(spec) {
        io.send(Event::notice(
            Level::Info,
            "In Smart mode Codex runs commands inside its sandbox without asking, so your rules \
             only hold for what it does ask about. Code mode checks every command.",
        ));
    }
    let current = opened["model"].as_str().map(String::from);
    let models = match list_models(rpc).await {
        Ok(models) => {
            io.send(Event::Models {
                models: models.clone(),
                current: current.clone(),
            });
            models
        }
        Err(error) => {
            log::warn!("model/list: {error}");
            vec![]
        }
    };
    Ok((thread, current, models))
}

/// Whether Codex no longer has the conversation. A model or a program may be missing as well.
fn is_gone(error: &str, thread: Option<&str>) -> bool {
    let Some(thread) = thread else { return false };
    let error = error.to_lowercase();
    let has = |texts: &[&str]| texts.iter().any(|text| error.contains(text));
    has(&["no rollout found", "thread not found", "no such thread"])
        || error.contains(&thread.to_lowercase()) && has(&["not found", "does not exist"])
}

impl Codex {
    fn input(prompt: Prompt) -> Value {
        let mut input = vec![json!({ "type": "text", "text": prompt.text, "text_elements": [] })];
        input.extend(
            prompt
                .images
                .iter()
                .map(|path| json!({ "type": "localImage", "path": path })),
        );
        json!(input)
    }

    fn prompt(&mut self, mut prompt: Prompt) {
        if prompt.text.trim() == "/compact" {
            self.failure = None;
            self.interrupt_early = false;
            self.early.clear();
            (self.starting, self.stopped) = (true, false);
            let params = json!({ "threadId": self.thread });
            self.start_request = self.rpc.request("thread/compact/start", params);
            return;
        }
        let adaptive = super::adaptive_model(&self.spec, &prompt);
        if self.spec.mode == Mode::Plan {
            prompt.text.push_str(PLAN_PROMPT);
        }
        let policy = policy(&self.spec);
        let mut params = json!({
            "threadId": self.thread,
            "input": Self::input(prompt),
            "approvalPolicy": policy.approval,
            "approvalsReviewer": policy.reviewer,
            "sandboxPolicy": sandbox_policy(policy.sandbox, &self.spec.extra),
        });
        let model = match self.spec.team {
            Team::Adaptive => adaptive,
            _ => self.spec.model.clone(),
        };
        if let Some(model) = model.as_ref().or(self.model.as_ref()) {
            params["model"] = json!(model);
        }
        self.used_model = model.clone().or(self.model.clone());
        self.tune(model.as_deref(), &mut params);
        self.failure = None;
        self.interrupt_early = false;
        self.early.clear();
        (self.starting, self.stopped) = (true, false);
        self.start_request = self.rpc.request("turn/start", params);
    }

    fn tune(&mut self, model: Option<&str>, params: &mut Value) {
        let info = self.models.iter().find(|m| Some(m.id.as_str()) == model);
        let first = info.and_then(|m| m.default_effort.clone());
        let effort = match &self.spec.tuning.effort {
            Some(effort) => Some(effort.clone()),
            None => first.filter(|_| self.kept_effort),
        };
        if let Some(effort) = effort {
            params["effort"] = json!(effort);
            self.kept_effort = true;
        }
        if self.spec.tuning.fast {
            let tier = info.and_then(|m| m.fast.clone());
            params["serviceTierForTurn"] = json!(tier.unwrap_or("fast".into()));
        }
    }

    async fn serve(&mut self) -> Result<()> {
        loop {
            tokio::select! {
                command = self.io.commands.recv() => match command {
                    None | Some(Command::Shutdown) => return Ok(()),
                    Some(command) => self.command(command),
                },
                message = self.rpc.next() => match message {
                    Some(Message::Notification { method, params }) => self.notification(&method, &params),
                    Some(Message::Request { id, method, params }) => self.request(id, &method, params),
                    Some(Message::Response { id, result }) => self.response(id, result),
                    None => bail!("{}", self.rpc.process.exit_message("codex").await),
                },
            }
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Prompt(text) => {
                self.io.send(Event::TurnStarted);
                self.prompt(text);
            }
            Command::Steer(prompt) => match self.turn.clone() {
                Some(turn) => {
                    let input = Self::input(prompt.clone());
                    let id = self.rpc.request(
                        "turn/steer",
                        json!({ "threadId": self.thread, "expectedTurnId": turn, "input": input }),
                    );
                    self.steering.insert(id, prompt);
                }
                None if self.starting => self.early.push(prompt),
                // The turn ended while this was on its way.
                None => self.command(Command::Prompt(prompt)),
            },
            Command::Interrupt => self.interrupt(),
            Command::StopTask(thread) => {
                if let Some(turn) = self.agents.get(&thread) {
                    let params = json!({ "threadId": thread, "turnId": turn });
                    self.rpc.request("turn/interrupt", params);
                    let params = json!({ "threadId": thread });
                    self.rpc
                        .request("thread/backgroundTerminals/clean", params);
                } else {
                    self.end_shell(&thread);
                }
            }
            Command::Answer { request, answer } => self.answer(&request, answer),
            // Sent along with the next turn.
            Command::SetMode(mode) => self.spec.mode = mode,
            Command::SetModel(model) => {
                self.spec.model = Some(model);
                self.spec.team = Team::Single;
            }
            Command::SetTeam(team) => self.spec.team = team,
            Command::SetTuning(tuning) => self.spec.tuning = tuning,
            _ => {}
        }
    }

    fn interrupt(&mut self) {
        self.stopped = true;
        match &self.turn {
            Some(turn) => {
                self.rpc.request(
                    "turn/interrupt",
                    json!({ "threadId": self.thread, "turnId": turn }),
                );
            }
            None => self.interrupt_early = true,
        }
    }

    /// Codex lets a command go on when its turn is stopped.
    fn end_shell(&mut self, id: &str) {
        if let Some(shell) = self.shells.get_mut(id).filter(|shell| !shell.stopped) {
            shell.stopped = true;
            let request = self.rpc.request(
                "thread/backgroundTerminals/terminate",
                json!({ "threadId": self.thread, "processId": shell.process }),
            );
            self.ending.insert(request, id.into());
        }
    }

    fn response(&mut self, id: i64, result: Result<Value, String>) {
        match result {
            Ok(value) if id == self.start_request => {
                self.starting = false;
                if self.turn.is_none() {
                    self.turn = value["turn"]["id"].as_str().map(String::from);
                }
                // Compacting tells its turn in a notification.
                if self.turn.is_none() {
                    return;
                }
                if std::mem::take(&mut self.interrupt_early) {
                    self.interrupt();
                }
                for prompt in std::mem::take(&mut self.early) {
                    self.command(Command::Steer(prompt));
                }
            }
            Err(error) if id == self.start_request => {
                self.starting = false;
                self.io.send(Event::TurnEnded {
                    end: TurnEnd::Failed(error),
                });
                // What was added meanwhile has not been tried yet.
                if !self.stopped {
                    for prompt in std::mem::take(&mut self.early) {
                        self.command(Command::Steer(prompt));
                    }
                }
            }
            Err(error) => {
                log::warn!("codex: {error}");
                let ending = self.ending.remove(&id);
                if let Some(shell) = ending.and_then(|id| self.shells.get_mut(&id)) {
                    shell.stopped = false;
                    self.io.send(Event::notice(
                        Level::Warning,
                        format!("Codex could not stop the command: {}", shell.title),
                    ));
                }
                // The turn ended before the message got there, so it becomes the next one.
                if let Some(prompt) = self.steering.remove(&id) {
                    if self.stopped {
                        self.io.send(Event::notice(
                            Level::Info,
                            "Stopped before Codex read the last message.",
                        ));
                    } else if self.turn.is_none() {
                        self.command(Command::Prompt(prompt));
                    } else {
                        self.io.send(Event::notice(
                            Level::Warning,
                            format!("Codex did not take the message: {error}"),
                        ));
                    }
                }
            }
            Ok(value) => {
                self.steering.remove(&id);
                let ending = self.ending.remove(&id);
                if let Some(shell) = ending.and_then(|id| self.shells.get_mut(&id)) {
                    // It has ended by itself otherwise.
                    shell.stopped = value["terminated"] == true;
                }
            }
        }
    }

    fn notification(&mut self, method: &str, params: &Value) {
        // Subagent threads share the connection; the parent's tool card stands for them.
        if params["threadId"]
            .as_str()
            .is_some_and(|id| id != self.thread)
        {
            self.far_turn(method, params);
            return self.far_edit(method, params);
        }
        let text = |key: &str| params[key].as_str().unwrap_or_default().to_owned();
        let delta = |channel| Event::Delta {
            id: self.item_id(params, &params["itemId"]),
            channel,
            text: text("delta"),
        };
        match method {
            "turn/started" => {
                self.turn = params["turn"]["id"].as_str().map(String::from);
                self.starting = false;
                if std::mem::take(&mut self.interrupt_early) {
                    self.interrupt();
                }
                for prompt in std::mem::take(&mut self.early) {
                    self.command(Command::Steer(prompt));
                }
            }
            "turn/completed" => self.completed(&params["turn"]),
            "item/started" | "item/completed" => self.item(params, method == "item/completed"),
            "item/agentMessage/delta" => self.io.send(delta(Channel::Assistant)),
            "item/reasoning/summaryTextDelta" => self.io.send(delta(Channel::Thought)),
            "item/reasoning/summaryPartAdded" if params["summaryIndex"].as_u64() > Some(0) => {
                self.io.send(Event::Delta {
                    id: self.item_id(params, &params["itemId"]),
                    channel: Channel::Thought,
                    text: "\n\n".into(),
                });
            }
            "item/commandExecution/outputDelta" => {
                self.io.send(delta(Channel::ToolOutput));
                // Kept for a command that is stopped and so never reports its output.
                let id = self.item_id(params, &params["itemId"]);
                if let Some(tool) = self.tools.get_mut(&id) {
                    tool.output.push_str(&text("delta"));
                }
            }
            // The model looks again whether something it left running has said more.
            "item/commandExecution/terminalInteraction" if text("stdin").is_empty() => {
                self.io.send(Event::Status {
                    text: "Waiting for a background command".into(),
                });
            }
            "turn/plan/updated" => {
                let entries =
                    params["plan"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|step| PlanEntry {
                            text: step["step"].as_str().unwrap_or_default().into(),
                            status: match step["status"].as_str() {
                                Some("completed") => PlanStatus::Done,
                                Some("inProgress") => PlanStatus::Active,
                                _ => PlanStatus::Pending,
                            },
                        });
                self.io.send(Event::Plan {
                    entries: entries.collect(),
                });
            }
            "account/rateLimits/updated" => {
                let all = &params["rateLimits"];
                let full = !all["rateLimitReachedType"].is_null();
                let limits: Vec<Limit> = [&all["primary"], &all["secondary"]]
                    .into_iter()
                    .filter_map(|window| {
                        let used = window["usedPercent"].as_f64()?;
                        Some(Limit {
                            minutes: window["windowDurationMins"].as_u64().unwrap_or(0),
                            used,
                            resets: window["resetsAt"].as_u64()?,
                            full: full && used >= 100.,
                        })
                    })
                    .collect();
                if !limits.is_empty() {
                    self.io.send(Event::Limits { limits });
                }
            }
            "thread/tokenUsage/updated" => {
                let usage = &params["tokenUsage"];
                let total = |key: &str| usage["total"][key].as_u64().unwrap_or(0);
                let last = |key: &str| usage["last"][key].as_u64().unwrap_or(0);
                let before = self.usage;
                self.usage = Usage {
                    input: total("inputTokens"),
                    cached: total("cachedInputTokens"),
                    output: total("outputTokens"),
                    context: usage["last"]["totalTokens"].as_u64().unwrap_or(0),
                    window: usage["modelContextWindow"].as_u64().unwrap_or(0),
                    ..before
                };
                // The same numbers can come twice.
                if (self.usage.input, self.usage.output) != (before.input, before.output) {
                    let tokens = Tokens {
                        input: last("inputTokens"),
                        cached: last("cachedInputTokens"),
                        output: last("outputTokens"),
                        written: 0,
                    };
                    let model = self.used_model.as_deref().unwrap_or_default();
                    let price = crate::price::of(&self.spec.agent, model, "");
                    let fast = self.spec.tuning.fast;
                    self.usage.charge(price.as_ref(), tokens, fast, None);
                }
                self.io.send(Event::Usage(self.usage));
            }
            "thread/name/updated" => {
                if let Some(name) = params["threadName"].as_str() {
                    self.io.send(Event::Title { text: name.into() });
                }
            }
            "error" => {
                let message = params["error"]["message"]
                    .as_str()
                    .unwrap_or("unknown error")
                    .to_owned();
                if params["willRetry"] == true {
                    self.io.send(Event::Status {
                        text: format!("Retrying: {message}"),
                    });
                } else {
                    self.failure = Some(message);
                }
            }
            "mcpServer/startupStatus/updated" if params["status"] == "failed" => {
                self.io.send(Event::Status {
                    text: format!("MCP server {} failed to start", text("name")),
                });
            }
            "warning" | "guardianWarning" => self.io.send(Event::Status {
                text: text("message"),
            }),
            "serverRequest/resolved" => {
                let id = request_key(&params["requestId"]);
                if self.requests.remove(&id).is_some() {
                    self.io.send(Event::RequestClosed { id });
                }
            }
            _ => {}
        }
    }

    fn far_turn(&mut self, method: &str, params: &Value) {
        let thread = params["threadId"].as_str().unwrap_or_default();
        match method {
            "turn/started" => {
                let turn = params["turn"]["id"].as_str().unwrap_or_default();
                self.agents.insert(thread.into(), turn.into());
                self.tell_card(thread, ToolStatus::Running);
            }
            "turn/completed" | "thread/closed" => {
                let status = match params["turn"]["status"].as_str() {
                    Some("completed") => ToolStatus::Done,
                    Some("failed") => ToolStatus::Failed,
                    _ => ToolStatus::Stopped,
                };
                if self.agents.remove(thread).is_some() {
                    self.tell_card(thread, status);
                }
            }
            "item/started" if params["item"]["type"] == "subAgentActivity" => {
                return self.join(&params["item"]);
            }
            _ => return,
        }
        self.tell_agents();
    }

    fn join(&mut self, item: &Value) {
        let thread = item["agentThreadId"].as_str().unwrap_or_default();
        let path = item["agentPath"].as_str().unwrap_or_default();
        let name = path.strip_prefix("/root/").unwrap_or(path);
        self.names.insert(thread.into(), name.into());
        let card = Tool {
            name: "Subagent".into(),
            title: name.into(),
            tool: ToolKind::Agent,
            input: json!({ "model": item["model"] }),
            ..Tool::default()
        };
        // A new process of Codex goes on with a subagent of the last one.
        self.crew.entry(thread.into()).or_insert(card);
        let runs = self.agents.contains_key(thread);
        if runs || item["kind"] == "started" {
            self.tell_card(thread, ToolStatus::Running);
        }
        if runs {
            self.tell_agents();
        }
    }

    /// A card with the id of the task stays open after the turn.
    fn tell_card(&mut self, thread: &str, status: ToolStatus) {
        if let Some(card) = self.crew.get_mut(thread) {
            card.status = status;
            let card = Body::Tool(card.clone());
            self.io.send(Event::item(thread, card));
        }
    }

    fn tell_agents(&self) {
        let tasks = self.agents.keys().map(|thread| Work {
            id: thread.clone(),
            title: self.names.get(thread).cloned().unwrap_or_default(),
            agent: true,
            movable: false,
        });
        // A command that the turn waits for has its own card already.
        let left = |(id, _): &(&String, &Shell)| !self.tools.contains_key(*id);
        let shells = self.shells.iter().filter(left).map(|(id, shell)| Work {
            id: id.clone(),
            title: shell.title.clone(),
            agent: false,
            movable: false,
        });
        self.io.send(Event::Tasks {
            tasks: tasks.chain(shells).collect(),
        });
    }

    /// Remembers which files a subagent wants to change, since the approval does not say it.
    fn far_edit(&mut self, method: &str, params: &Value) {
        let item = &params["item"];
        let id = self.item_id(params, &item["id"]);
        match method {
            "item/started" if item["type"] == "fileChange" => {
                let edit = tool("fileChange", item, &self.spec.cwd, false);
                self.far.extend(edit.map(|edit| (id, edit)));
            }
            "item/completed" => drop(self.far.remove(&id)),
            _ => {}
        }
    }

    fn edit(&self, item: &Option<String>) -> Option<&Tool> {
        let id = item.as_ref()?;
        self.tools.get(id).or_else(|| self.far.get(id))
    }

    fn completed(&mut self, turn: &Value) {
        self.turn = None;
        self.starting = false;
        // Subagents may still work and wait for theirs.
        let thread = &self.thread;
        let ours = |request: &(Value, String, Value)| {
            request.2["threadId"].as_str().is_none_or(|t| t == thread)
        };
        for (id, _) in self.requests.extract_if(|_, request| ours(request)) {
            self.io.send(Event::RequestClosed { id });
        }
        for (id, mut tool) in std::mem::take(&mut self.tools) {
            tool.status = if turn["status"] == "interrupted" {
                self.end_shell(&id);
                ToolStatus::Stopped
            } else if self.shells.contains_key(&id) {
                ToolStatus::Done
            } else {
                ToolStatus::Failed
            };
            self.io.send(Event::item(id, Body::Tool(tool)));
        }
        if !self.shells.is_empty() {
            self.tell_agents();
        }
        let error = turn["error"]["message"]
            .as_str()
            .map(String::from)
            .or(self.failure.take());
        let end = match turn["status"].as_str() {
            Some("interrupted") => TurnEnd::Interrupted,
            Some("failed") => TurnEnd::Failed(error.unwrap_or_else(|| "the turn failed".into())),
            _ => TurnEnd::Completed,
        };
        self.io.send(Event::TurnEnded { end });
    }

    /// Item ids come from the model's server, and not every server makes them unique beyond a turn.
    fn item_id(&self, params: &Value, id: &Value) -> String {
        let turn = params["turnId"]
            .as_str()
            .or(self.turn.as_deref())
            .unwrap_or_default();
        format!("{turn}/{}", id.as_str().unwrap_or_default())
    }

    fn item(&mut self, params: &Value, done: bool) {
        let item = &params["item"];
        let id = self.item_id(params, &item["id"]);
        if item["type"] == "collabAgentToolCall" && item["tool"] == "spawnAgent" {
            let task = item["prompt"].as_str().and_then(|p| p.lines().next());
            let threads = item["receiverThreadIds"].as_array().into_iter().flatten();
            for thread in threads.filter_map(Value::as_str) {
                self.names
                    .insert(thread.into(), task.unwrap_or_default().into());
            }
            if !self.agents.is_empty() {
                self.tell_agents();
            }
        }
        let joined = |key: &str| {
            let parts = item[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str);
            parts.collect::<Vec<_>>().join("\n\n")
        };
        let body = match item["type"].as_str().unwrap_or_default() {
            "agentMessage" | "plan" => Body::Assistant {
                text: item["text"].as_str().unwrap_or_default().into(),
            },
            "reasoning" => Body::Thought {
                text: joined("summary"),
            },
            "subAgentActivity" => {
                if !done {
                    self.join(item);
                }
                return;
            }
            "contextCompaction" => Body::Notice {
                level: Level::Info,
                text: COMPACTED.into(),
            },
            kind => match tool(kind, item, &self.spec.cwd, done) {
                Some(mut tool) => {
                    if tool.status == ToolStatus::Running {
                        self.tools.insert(id.clone(), tool.clone());
                        if let Some(process) = item["processId"].as_str() {
                            let shell = Shell {
                                process: process.into(),
                                title: tool.title.clone(),
                                stopped: false,
                            };
                            self.shells.insert(id.clone(), shell);
                        }
                    } else {
                        let ours = self.tools.remove(&id).is_some();
                        if let Some(shell) = self.shells.remove(&id) {
                            if shell.stopped {
                                tool.status = ToolStatus::Stopped;
                            }
                            if !ours {
                                self.tell_agents();
                            }
                        }
                    }
                    Body::Tool(tool)
                }
                None => return,
            },
        };
        // An item that starts empty only shows up once it has text.
        if matches!(&body, Body::Assistant { text } | Body::Thought { text } if text.is_empty()) {
            return;
        }
        self.io.send(Event::item(id, body));
    }

    fn request(&mut self, id: Value, method: &str, params: Value) {
        let item = params["itemId"]
            .is_string()
            .then(|| self.item_id(&params, &params["itemId"]));
        let title;
        let mut reason = params["reason"].as_str().unwrap_or_default().to_owned();
        let network = &params["networkApprovalContext"];
        let kind = match method {
            "item/commandExecution/requestApproval" if network.is_object() => {
                let host = network["host"].as_str().unwrap_or_default();
                let protocol = network["protocol"].as_str().unwrap_or_default();
                title = format!("Allow access to {host}?");
                let command = params["command"].as_str().map(shell_line);
                RequestKind::Other {
                    // The same words as for the other agents, which `Fetch(host)` looks for.
                    subject: format!("WebFetch {host}"),
                    detail: format!("{protocol} {host}\n{}", command.unwrap_or_default())
                        .trim()
                        .into(),
                }
            }
            "item/commandExecution/requestApproval" => {
                title = "Run this command?".to_owned();
                let command = shell_line(params["command"].as_str().unwrap_or_default());
                if command.is_empty() && reason.is_empty() {
                    reason = "Codex did not say which command it wants to run.".into();
                }
                RequestKind::Command {
                    command,
                    cwd: params["cwd"].as_str().unwrap_or_default().into(),
                    editable: false,
                }
            }
            "item/fileChange/requestApproval" => {
                let edit = self.edit(&item);
                let diff = edit.map(|t| t.diff.clone()).unwrap_or_default();
                // `untrusted` also asks about edits. Code mode promises that edits inside the
                // workspace just happen, so answer those here.
                if self.spec.mode == Mode::Code
                    && params["grantRoot"].is_null()
                    && self.may_edit(&item)
                {
                    self.rpc.respond(&id, json!({ "decision": "accept" }));
                    return;
                }
                title = "Apply these edits?".into();
                let paths = self.edit(&item).and_then(|t| t.input.as_array());
                let paths = paths.into_iter().flatten().filter_map(Value::as_str);
                let paths: Vec<String> = paths.map(String::from).collect();
                if paths.is_empty() && reason.is_empty() {
                    reason = "Codex did not say which files it wants to change.".into();
                }
                RequestKind::Edit { paths, diff }
            }
            "item/permissions/requestApproval" => {
                title = "Grant extra access?".into();
                RequestKind::Other {
                    subject: String::new(),
                    detail: access(&params["permissions"]),
                }
            }
            "item/tool/requestUserInput" => {
                title = "Codex has a question".into();
                let questions = params["questions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|q| Question {
                        id: q["id"].as_str().unwrap_or_default().into(),
                        header: q["header"].as_str().unwrap_or_default().into(),
                        text: q["question"].as_str().unwrap_or_default().into(),
                        options: q["options"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|o| {
                                let text =
                                    |key: &str| o[key].as_str().unwrap_or_default().to_owned();
                                (text("label"), text("description"))
                            })
                            .collect(),
                        multiple: false,
                        secret: q["isSecret"] == true,
                        expect: Expect::Anything,
                        required: false,
                    });
                RequestKind::Questions {
                    questions: questions.collect(),
                }
            }
            "mcpServer/elicitation/request" => {
                let server = params["serverName"].as_str().unwrap_or("MCP server");
                let kind;
                (title, reason, kind) = crate::form::request(server, &params);
                kind
            }
            _ => {
                self.io.send(Event::Status {
                    text: format!("Codex asked for “{method}”, which is not supported"),
                });
                self.rpc
                    .respond_error(&id, -32601, "not supported by this client");
                return;
            }
        };
        let key = request_key(&id);
        let request = Request {
            id: key.clone(),
            item,
            title,
            reason,
            kind,
            options: vec![],
        };
        // Asked only for the sake of the rules, see `policy`.
        if self.spec.mode == Mode::Bypass
            && method.ends_with("/requestApproval")
            && !self.is_limited(&request)
        {
            let answer = Answer::Allow { command: None };
            self.requests
                .insert(key.clone(), (id, method.into(), params));
            return self.answer(&key, answer);
        }
        self.io.send(Event::Request(request));
        self.requests.insert(key, (id, method.into(), params));
    }

    /// Whether a rule forbids this or wants a person to decide.
    fn is_limited(&self, request: &Request) -> bool {
        // Nobody can say that no rule is about files that are not known.
        if matches!(&request.kind, RequestKind::Edit { paths, .. } if paths.is_empty()) {
            return true;
        }
        let effect = rules::Subject::of(request).and_then(|subject| self.spec.rule(&subject));
        matches!(effect, Some(rules::Effect::Deny | rules::Effect::Ask))
    }

    /// True when every file of the pending change is inside the workspace and no rule objects.
    fn may_edit(&self, item: &Option<String>) -> bool {
        let Some(tool) = self.edit(item) else {
            return false;
        };
        let paths = tool.input.as_array().map(Vec::as_slice).unwrap_or_default();
        let paths: Vec<PathBuf> = paths
            .iter()
            .filter_map(Value::as_str)
            .map(PathBuf::from)
            .collect();
        let inside = !paths.is_empty() && paths.iter().all(|p| self.spec.inside(p));
        let effect = self.spec.rule(&rules::Subject::Edit(paths));
        inside && !matches!(effect, Some(rules::Effect::Deny | rules::Effect::Ask))
    }

    fn answer(&mut self, key: &str, answer: Answer) {
        let Some((id, method, params)) = self.requests.remove(key) else {
            return;
        };
        let mut told = None;
        if let Answer::Deny {
            feedback: Some(text),
        } = &answer
            && method.ends_with("/requestApproval")
            && !text.trim().is_empty()
        {
            told = Some(text.clone());
        }
        let result = match (method.as_str(), answer) {
            ("item/tool/requestUserInput", Answer::Questions(answers)) => {
                let questions = params["questions"].as_array().into_iter().flatten();
                let map: serde_json::Map<String, Value> = questions
                    .zip(answers)
                    .filter_map(|(q, a)| {
                        Some((q["id"].as_str()?.to_owned(), json!({ "answers": a })))
                    })
                    .collect();
                json!({ "answers": map })
            }
            ("item/tool/requestUserInput", _) => json!({ "answers": {} }),
            ("item/permissions/requestApproval", answer) => {
                let granted = if allows(&answer) {
                    params["permissions"].clone()
                } else {
                    json!({})
                };
                json!({ "permissions": granted, "scope": "turn" })
            }
            ("mcpServer/elicitation/request", answer) => {
                let mut result = crate::form::result(&params, &answer);
                result["_meta"] = Value::Null;
                result
            }
            (_, answer) => {
                json!({ "decision": if allows(&answer) { "accept" } else { "decline" } })
            }
        };
        self.rpc.respond(&id, result);
        self.io.send(Event::RequestClosed { id: key.into() });
        // The answer itself has no room for the reason.
        if let Some(text) = told {
            let text = format!("I declined that. {text}");
            self.command(Command::Steer(text.into()));
        }
    }
}

fn allows(answer: &Answer) -> bool {
    matches!(answer, Answer::Allow { .. })
}

fn request_key(id: &Value) -> String {
    id.as_str()
        .map(String::from)
        .unwrap_or_else(|| id.to_string())
}

/// Codex wraps commands as `/bin/bash -lc '...'`; show what is inside.
fn shell_line(command: &str) -> String {
    for prefix in [
        "/bin/bash -lc ",
        "/usr/bin/bash -lc ",
        "bash -lc ",
        "/bin/zsh -lc ",
        "/usr/bin/zsh -lc ",
        "zsh -lc ",
    ] {
        if let Some(inner) = command.strip_prefix(prefix) {
            for quote in ['\'', '"'] {
                let bare = inner
                    .strip_prefix(quote)
                    .and_then(|i| i.strip_suffix(quote));
                // Leave anything with nested quoting as it was, so it is never shown wrongly.
                if let Some(bare) = bare.filter(|b| !b.contains(quote) && !b.contains('\\')) {
                    return bare.into();
                }
            }
            if !inner.contains(['\'', '"', '\\', ' ']) {
                return inner.into();
            }
        }
    }
    command.into()
}

/// `done` is whether Codex reports the end of it, since not every kind of item has a status.
fn tool(kind: &str, item: &Value, cwd: &Path, done: bool) -> Option<Tool> {
    let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
    let status = match item["status"].as_str() {
        Some("completed") => ToolStatus::Done,
        Some("failed") => ToolStatus::Failed,
        Some("declined") => ToolStatus::Declined,
        Some("interrupted") => ToolStatus::Stopped,
        Some(_) => ToolStatus::Running,
        None if done => ToolStatus::Done,
        None => ToolStatus::Running,
    };
    Some(match kind {
        "commandExecution" => Tool {
            name: "Shell".into(),
            title: shell_line(&text("command")),
            tool: ToolKind::Execute,
            output: crate::process::strip_ansi(&text("aggregatedOutput")),
            exit_code: item["exitCode"].as_i64().map(|c| c as i32),
            status,
            ..Tool::default()
        },
        "fileChange" => {
            let changes = item["changes"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let names: Vec<String> = changes
                .iter()
                .map(|c| display_path(c["path"].as_str().unwrap_or_default(), cwd))
                .collect();
            Tool {
                name: "Edit".into(),
                title: names.join(", "),
                tool: ToolKind::Edit,
                diff: changes
                    .iter()
                    .zip(&names)
                    .map(|(c, name)| change_diff(c, name))
                    .collect(),
                input: changes.iter().map(|c| c["path"].clone()).collect(),
                status,
                ..Tool::default()
            }
        }
        "mcpToolCall" => Tool {
            output: match item["error"]["message"].as_str() {
                Some(error) => error.into(),
                None => super::claude::content_text(&item["result"]["content"]),
            },
            status,
            ..if text("server") == crate::bridge::NAME {
                crate::bridge::card(&text("tool"), &item["arguments"])
            } else {
                Tool {
                    name: format!("{} · {}", text("server"), text("tool")),
                    input: item["arguments"].clone(),
                    ..Tool::default()
                }
            }
        },
        "webSearch" => Tool {
            name: "Web search".into(),
            title: text("query"),
            tool: ToolKind::Fetch,
            status,
            ..Tool::default()
        },
        "imageView" => Tool {
            name: "View image".into(),
            title: text("path"),
            tool: ToolKind::Read,
            status,
            ..Tool::default()
        },
        "dynamicToolCall" => Tool {
            name: text("tool"),
            input: item["arguments"].clone(),
            status,
            ..Tool::default()
        },
        "collabAgentToolCall" if item["tool"] == "wait" => return None,
        "collabAgentToolCall" => Tool {
            name: "Subagent".into(),
            title: text("prompt").lines().next().unwrap_or_default().into(),
            tool: ToolKind::Agent,
            input: json!({ "action": item["tool"], "model": item["model"] }),
            status,
            ..Tool::default()
        },
        _ => return None,
    })
}

fn change_diff(change: &Value, name: &str) -> String {
    let diff = change["diff"].as_str().unwrap_or_default();
    match change["kind"]["type"].as_str() {
        // New and deleted files carry their content instead of a patch.
        Some("add") if !diff.starts_with("@@") => file_diff(name, None, Some(diff)),
        Some("delete") if !diff.starts_with("@@") => file_diff(name, Some(diff), None),
        _ => {
            let body = diff.find("@@").map(|at| &diff[at..]).unwrap_or_default();
            let end = if body.ends_with('\n') || body.is_empty() {
                ""
            } else {
                "\n"
            };
            format!("diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n{body}{end}")
        }
    }
}

/// The extra permissions Codex asks for, a line each. What is not known here is shown as it came.
fn access(asked: &Value) -> String {
    let none = serde_json::Map::new();
    let mut lines = Vec::new();
    for (area, wish) in asked.as_object().unwrap_or(&none) {
        for (key, value) in wish.as_object().unwrap_or(&none) {
            let paths: Option<Vec<&str>> = (value.as_array())
                .and_then(|list| list.iter().map(Value::as_str).collect::<Option<_>>());
            match (area.as_str(), key.as_str(), paths) {
                ("fileSystem", "read", Some(paths)) => {
                    lines.extend(paths.iter().map(|p| format!("Read {p}")))
                }
                ("fileSystem", "write", Some(paths)) => {
                    lines.extend(paths.iter().map(|p| format!("Write {p}")))
                }
                ("network", "enabled", _) if value == true => lines.push("Use the network".into()),
                _ if value.is_null() || value == false => {}
                _ => lines.push(format!("{area}, {key}: {value}")),
            }
        }
        if !wish.is_object() && !wish.is_null() {
            lines.push(format!("{area}: {wish}"));
        }
    }
    if lines.is_empty() {
        lines.push("Codex did not say what it needs.".into());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_access_reads_as_words() {
        let asked = json!({ "fileSystem": { "read": null, "write": ["/a", "/b"], "depth": 2 },
            "network": { "enabled": true }, "clock": "all" });
        let mut lines: Vec<String> = access(&asked).lines().map(String::from).collect();
        lines.sort();
        assert_eq!(
            lines,
            [
                "Use the network",
                "Write /a",
                "Write /b",
                "clock: \"all\"",
                "fileSystem, depth: 2"
            ]
        );
        assert_eq!(access(&json!({})), "Codex did not say what it needs.");
    }

    #[test]
    fn server_names_are_one_key() {
        assert_eq!(server_key("acme.tools x"), "acme_tools_x");
        assert_eq!(server_key("git-hub_1"), "git-hub_1");
    }

    #[test]
    fn unwraps_only_simple_shell_lines() {
        assert_eq!(shell_line("/bin/bash -lc 'ls -la'"), "ls -la");
        assert_eq!(shell_line("/bin/bash -lc ls"), "ls");
        assert_eq!(
            shell_line(r#"/bin/bash -lc "echo \"x\"""#),
            r#"/bin/bash -lc "echo \"x\"""#
        );
        assert_eq!(shell_line("rm -rf x"), "rm -rf x");
    }
}
