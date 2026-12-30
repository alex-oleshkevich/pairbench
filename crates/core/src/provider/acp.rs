//! Any agent that speaks the Agent Client Protocol (v1) over stdio.
//!
//! The agent runs commands itself and decides when to ask. We offer file access inside
//! the workspace and no terminals.

use super::{Io, LOST, SessionSpec};
use crate::diff::{display_path, file_diff};
use crate::event::*;
use crate::process::Launch;
use crate::rules::{Effect, Subject};
use crate::wire::{AUTH_REQUIRED, Message, Wire};
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::Responder;
use agent_client_protocol::v1::schema::{
    AuthCapabilities, AuthenticateRequest, BooleanConfigOptionCapabilities, CancelNotification,
    ClientCapabilities, ClientSessionCapabilities, CloseSessionRequest, CompactionCapabilities,
    ContentBlock, ElicitationCapabilities, ElicitationFormCapabilities, ElicitationUrlCapabilities,
    EnvVariable, FileSystemCapabilities, HttpHeader, ImageContent, Implementation,
    InitializeRequest, LoadSessionRequest, McpServer, McpServerHttp, McpServerSse, McpServerStdio,
    NewSessionRequest, NoticeCapabilities, PlanCapabilities, PromptRequest, ReadTextFileResponse,
    RequestPermissionOutcome, RequestPermissionResponse, ResourceLink, ResumeSessionRequest,
    SelectedPermissionOutcome, SessionConfigOptionsCapabilities, SetSessionConfigOptionRequest,
    SetSessionModeRequest, SetSessionTitleRequest, TextContent, WriteTextFileResponse,
};
use agent_client_protocol::{Error, JsonRpcMessage, UntypedMessage};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

const ELICITATION: &str = "elicitation/create";

/// `npx` may have to download the agent first.
const START: Duration = Duration::from_secs(180);

fn launch(spec: &SessionSpec) -> Launch {
    Launch {
        program: spec.agent.command.clone(),
        args: spec.agent.args.clone(),
        env: spec.agent.env.clone(),
        cwd: spec.cwd.clone(),
    }
}

/// The configured MCP servers this agent can connect to, and why others are left out.
fn mcp_servers(spec: &SessionSpec, capabilities: &Value) -> (Vec<McpServer>, Vec<String>) {
    let mut problems = Vec::new();
    let mut servers = Vec::new();
    let (mut far, mut old, mut lost) = (Vec::new(), Vec::new(), Vec::new());
    for server in spec.servers().0 {
        let (c, name) = (&server.config, &server.name);
        if !c.url.is_empty() {
            let kind = if c.sse { "sse" } else { "http" };
            if capabilities["mcpCapabilities"][kind] != true {
                if c.sse { &mut old } else { &mut far }.push(name.clone());
                continue;
            }
            let headers = c.headers.iter().map(|(k, v)| HttpHeader::new(k, v));
            let headers: Vec<_> = headers.collect();
            servers.push(match c.sse {
                true => McpServer::Sse(McpServerSse::new(name, &c.url).headers(headers)),
                false => McpServer::Http(McpServerHttp::new(name, &c.url).headers(headers)),
            });
        } else {
            let (command, args) = c.command_line();
            // The protocol wants a full path here.
            let found = crate::config::find_program(&c.command).is_some();
            let Some(program) = crate::config::find_program(&command).filter(|_| found) else {
                lost.push(name.clone());
                continue;
            };
            let env = c.env.iter().map(|(k, v)| EnvVariable::new(k, v));
            let server = McpServerStdio::new(name, program).args(args);
            servers.push(McpServer::Stdio(server.env(env.collect())));
        }
        if !c.disabled_tools.is_empty() {
            problems.push(format!(
                "The agent sees all tools of the MCP server {name}, also those in disabledTools. \
                 Only the agent itself could hide them."
            ));
        }
    }
    for (names, why) in [
        (far, "This agent only takes MCP servers that run as programs. Left out"),
        (old, "This agent does not take MCP servers of the old SSE kind. Left out"),
        (lost, "The programs of these MCP servers were not found"),
    ] {
        if !names.is_empty() {
            problems.push(format!("{why}: {}", names.join(", ")));
        }
    }
    (servers, problems)
}

fn hello(spec: &SessionSpec) -> InitializeRequest {
    let files = FileSystemCapabilities::new()
        .read_text_file(true)
        .write_text_file(spec.mode != Mode::Ask);
    let me = Implementation::new("debil", env!("CARGO_PKG_VERSION")).title("debil".to_owned());
    let forms = ElicitationCapabilities::new()
        .form(ElicitationFormCapabilities::new())
        .url(ElicitationUrlCapabilities::new());
    let switches =
        SessionConfigOptionsCapabilities::new().boolean(BooleanConfigOptionCapabilities::new());
    let session = ClientSessionCapabilities::new()
        .compaction(CompactionCapabilities::new())
        .config_options(switches)
        .notices(NoticeCapabilities::new());
    let can = ClientCapabilities::new()
        .fs(files)
        .elicitation(forms)
        .plan(PlanCapabilities::new())
        .auth(AuthCapabilities::new().terminal(true))
        .session(session);
    InitializeRequest::new(ProtocolVersion::V1)
        .client_capabilities(can)
        .client_info(me)
}

/// How a session begins.
#[derive(Clone, Copy, PartialEq)]
enum Opening {
    New,
    /// Goes on where it was.
    Resume,
    /// The same, but the agent repeats everything first.
    Load,
}

fn opening(
    spec: &SessionSpec,
    how: Opening,
    servers: &[McpServer],
    extra: &[PathBuf],
) -> Result<UntypedMessage> {
    let id = spec.resume.clone().unwrap_or_default();
    let (cwd, servers, extra) = (spec.cwd.clone(), servers.to_vec(), extra.to_vec());
    Ok(match how {
        Opening::New => NewSessionRequest::new(cwd)
            .mcp_servers(servers)
            .additional_directories(extra)
            .to_untyped_message(),
        Opening::Resume => ResumeSessionRequest::new(id, cwd)
            .mcp_servers(servers)
            .additional_directories(extra)
            .to_untyped_message(),
        Opening::Load => LoadSessionRequest::new(id, cwd)
            .mcp_servers(servers)
            .additional_directories(extra)
            .to_untyped_message(),
    }?)
}

async fn connect(spec: &SessionSpec) -> Result<(Wire, Value)> {
    let mut wire = Wire::open(&launch(spec)).await?;
    match wire.call(hello(spec), START).await {
        Ok(info) if info["protocolVersion"].as_u64() == Some(1) => Ok((wire, info)),
        Ok(info) => {
            wire.stop().await;
            bail!(
                "{} speaks ACP version {}, only version 1 is supported",
                spec.agent.name,
                info["protocolVersion"]
            )
        }
        Err(error) => {
            let tail = wire.process.stderr_tail();
            wire.stop().await;
            // The library refuses another version itself, in words of its own.
            if let Some((_, theirs)) = error.to_string().split_once("peer negotiated ") {
                let theirs = theirs.split(';').next().unwrap_or(theirs);
                bail!(
                    "{} speaks ACP version {theirs}, only version 1 is supported",
                    spec.agent.name
                )
            }
            bail!("{} did not start: {error}\n{tail}", spec.agent.name)
        }
    }
}

/// Starts a session to learn the models. Agents without a model option return none.
pub async fn probe(spec: &SessionSpec) -> Result<Vec<ModelInfo>> {
    let (mut wire, info) = connect(spec).await?;
    let ask = match info["agentCapabilities"]["sessionCapabilities"]["options"].is_object() {
        true => UntypedMessage::new("session/options", json!({ "cwd": spec.cwd }))?,
        false => opening(spec, Opening::New, &[], &[])?,
    };
    let result = wire.call(ask, START).await;
    wire.stop().await;
    let mut options = Options::default();
    options.read(&result?);
    Ok(options.models)
}

/// Models and modes come either from config options or from the older dedicated fields.
#[derive(Default)]
struct Options {
    models: Vec<ModelInfo>,
    model: Option<String>,
    model_option: Option<String>,
    modes: Vec<ModelInfo>,
    mode: Option<String>,
    mode_option: Option<String>,
    /// Everything else that can be set, such as how long to think.
    others: Vec<AgentOption>,
}

fn info(value: &Value, id: &str) -> Option<ModelInfo> {
    let id = value[id].as_str()?;
    Some(ModelInfo {
        id: id.into(),
        name: value["name"].as_str().unwrap_or(id).into(),
        description: value["description"].as_str().unwrap_or_default().into(),
        ..ModelInfo::default()
    })
}

impl Options {
    fn read(&mut self, response: &Value) {
        let modes = &response["modes"];
        if modes.is_object() {
            self.modes = modes["availableModes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| info(m, "id"))
                .collect();
            self.mode = modes["currentModeId"].as_str().map(String::from);
        }
        let models = &response["models"];
        if models.is_object() {
            let list = models["availableModels"].as_array().into_iter().flatten();
            self.models = list.filter_map(|m| info(m, "modelId")).collect();
            self.model = models["currentModelId"].as_str().map(String::from);
        }
        self.read_config(&response["configOptions"]);
    }

    /// The list is always complete, so an option that is not in it is gone.
    fn read_config(&mut self, options: &Value) {
        let Some(options) = options.as_array() else {
            return;
        };
        self.others.clear();
        for option in options {
            let Some(id) = option["id"].as_str() else {
                continue;
            };
            let about = |values, value: String| AgentOption {
                id: id.into(),
                name: option["name"].as_str().unwrap_or(id).into(),
                description: option["description"].as_str().unwrap_or_default().into(),
                values,
                value,
            };
            if let (Some("boolean"), Some(on)) =
                (option["type"].as_str(), option["currentValue"].as_bool())
            {
                let value = |id: &str, name: &str| ModelInfo {
                    id: id.into(),
                    name: name.into(),
                    ..ModelInfo::default()
                };
                let values = vec![value("true", "On"), value("false", "Off")];
                self.others.push(about(values, on.to_string()));
                continue;
            }
            if option["type"] != "select" {
                continue;
            }
            // Values may be a flat list or grouped.
            let values = option["options"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|o| match o["options"].as_array() {
                    Some(group) => group.iter().collect::<Vec<_>>(),
                    None => vec![o],
                });
            let values: Vec<ModelInfo> = values.filter_map(|o| info(o, "value")).collect();
            let current = option["currentValue"].as_str().map(String::from);
            match option["category"].as_str().unwrap_or(id) {
                "mode" => {
                    (self.modes, self.mode, self.mode_option) = (values, current, Some(id.into()))
                }
                "model" => {
                    (self.models, self.model, self.model_option) =
                        (values, current, Some(id.into()))
                }
                _ => (self.others).push(about(values, current.unwrap_or_default())),
            }
        }
    }

    /// Starting mode when nobody chose one: the agent's own, unless it approves everything.
    fn prompting_mode(&self) -> Option<&ModelInfo> {
        let current = self
            .mode
            .as_deref()
            .and_then(|id| self.modes.iter().find(|m| m.id == id))?;
        if !allows_everything(current) {
            return None;
        }
        self.modes.iter().find(|m| asks(m))
    }
}

pub fn allows_everything(mode: &ModelInfo) -> bool {
    let text = format!("{} {}", mode.id, mode.name)
        .to_lowercase()
        .replace([' ', '-', '_'], "");
    [
        "allowall",
        "bypass",
        "yolo",
        "fullaccess",
        "fullauto",
        "dangerous",
        "skippermission",
        "autoapprove",
    ]
    .iter()
    .any(|word| text.contains(word))
}

fn asks(mode: &ModelInfo) -> bool {
    let text = format!("{} {}", mode.id, mode.name).to_lowercase();
    !allows_everything(mode)
        && [
            "prompt",
            "default",
            "ask before",
            "onrequest",
            "on request",
            "manual",
        ]
        .iter()
        .any(|word| text.contains(word))
}

/// Something the agent waits for a person to decide.
struct Pending {
    reply: Responder,
    about: About,
}

enum About {
    Permission {
        tool_call: Option<String>,
        /// `(option id, kind)`.
        options: Vec<(String, String)>,
    },
    /// A file that is read or written through us, with the parameters of the call.
    File { write: bool, params: Value },
    /// Questions or a page to open.
    Form { params: Value },
}

/// What a tool call said about itself besides what is shown.
#[derive(Default)]
struct Named {
    tool: Option<String>,
    paths: BTreeSet<String>,
}

/// A mode or model that was asked for and not confirmed yet.
struct Change {
    mode: bool,
    wanted: String,
    /// What to go back to if the agent refuses.
    old: Option<String>,
}

struct Acp {
    spec: SessionSpec,
    io: Io,
    wire: Wire,
    session: String,
    options: Options,
    sign_ins: Vec<ModelInfo>,
    /// Those that are done with a command in a terminal.
    terminal_sign_ins: HashMap<String, String>,
    /// What the agent can do with a session: `close`, `title`.
    can: Value,
    prompt_request: Option<u64>,
    /// The running message, to send it again once a person has signed in.
    prompted: Option<Prompt>,
    needs_sign_in: bool,
    /// Commands that came while something else was waited for.
    later: VecDeque<Command>,
    cancelled: bool,
    /// Set while a loaded session replays history we already have.
    muted: bool,
    takes_images: bool,
    /// Chunks carry no id of their own in most agents; a new run of chunks is a new item.
    chunk: Option<(Channel, String)>,
    chunks: u64,
    tools: HashMap<String, Tool>,
    named: HashMap<String, Named>,
    requests: HashMap<String, Pending>,
    /// Files that were allowed during this turn, and whether for writing, so that nobody is
    /// asked twice.
    allowed: HashSet<(bool, PathBuf)>,
    changes: HashMap<u64, Change>,
    plans: Vec<(String, Vec<PlanEntry>)>,
    usage: Usage,
}

pub async fn run(spec: SessionSpec, io: Io, first: Prompt) -> Result<()> {
    io.send(Event::TurnStarted);
    let (wire, info) = connect(&spec).await?;
    let methods = info["authMethods"].as_array().into_iter().flatten();
    let terminal_sign_ins = methods
        .filter(|m| m["type"] == "terminal")
        .filter_map(|m| {
            Some((
                m["id"].as_str()?.to_owned(),
                sign_in_command(&spec.agent, m),
            ))
        })
        .collect();
    let mut acp = Acp {
        spec,
        io,
        wire,
        session: String::new(),
        options: Options::default(),
        sign_ins: (info["authMethods"].as_array().into_iter().flatten())
            .filter_map(|m| self::info(m, "id"))
            .collect(),
        terminal_sign_ins,
        can: info["agentCapabilities"]["sessionCapabilities"].clone(),
        prompt_request: None,
        prompted: None,
        needs_sign_in: false,
        later: VecDeque::new(),
        cancelled: false,
        muted: false,
        takes_images: info["agentCapabilities"]["promptCapabilities"]["image"] == true,
        chunk: None,
        chunks: 0,
        tools: HashMap::new(),
        named: HashMap::new(),
        requests: HashMap::new(),
        allowed: HashSet::new(),
        changes: HashMap::new(),
        plans: vec![],
        usage: Usage::default(),
    };
    let result = async {
        acp.open(&info).await?;
        acp.prompt(first);
        acp.serve().await
    }
    .await;
    if acp.can["close"].is_object() && !acp.session.is_empty() {
        // The process ends anyway, so this is only for an agent that wants to tidy up.
        let close = CloseSessionRequest::new(acp.session.clone());
        let _ = acp.wire.call(close, Duration::from_secs(1)).await;
    }
    acp.wire.stop().await;
    result
}

/// What to run in a terminal for this way to sign in.
fn sign_in_command(agent: &crate::config::Agent, method: &Value) -> String {
    let env = method["env"].as_object().into_iter().flatten();
    let env = env.filter_map(|(k, v)| Some(format!("{k}={}", quoted(v.as_str()?))));
    let args = method["args"].as_array().into_iter().flatten();
    let own = std::iter::once(&agent.command).chain(&agent.args);
    let words = own
        .map(String::as_str)
        .chain(args.filter_map(Value::as_str));
    env.chain(words.map(quoted)).collect::<Vec<_>>().join(" ")
}

fn quoted(word: &str) -> String {
    shlex::try_quote(word).map_or_else(|_| word.into(), Into::into)
}

impl Acp {
    async fn open(&mut self, info: &Value) -> Result<()> {
        let capabilities = &info["agentCapabilities"];
        let (servers, problems) = mcp_servers(&self.spec, capabilities);
        for text in problems {
            self.io.send(Event::problem(text));
        }
        let mut extra = self.spec.extra.clone();
        if !extra.is_empty()
            && !capabilities["sessionCapabilities"]["additionalDirectories"].is_object()
        {
            extra.clear();
            self.io.send(Event::notice(
                Level::Warning,
                format!(
                    "{} works in one folder only, so it may refuse to use the others.",
                    self.spec.agent.name
                ),
            ));
        }
        let mut how = match &self.spec.resume {
            None => Opening::New,
            Some(_) if capabilities["sessionCapabilities"]["resume"].is_object() => Opening::Resume,
            Some(_) if capabilities["loadSession"] == true => Opening::Load,
            Some(_) => {
                self.io.send(Event::notice(
                    Level::Warning,
                    format!(
                        "{} cannot resume sessions. It does not remember the messages above.",
                        self.spec.agent.name
                    ),
                ));
                Opening::New
            }
        };
        let first = opening(&self.spec, how, &servers, &extra)?;
        let mut opened = self.call(first.clone(), START).await;
        if let Err(error) = &opened
            && error.to_string().to_lowercase().contains(AUTH_REQUIRED)
        {
            self.sign_in().await?;
            opened = self.call(first, START).await;
        }
        if self.cancelled {
            opened?;
            bail!("stopped");
        }
        if let Err(error) = &opened
            && how != Opening::New
        {
            self.io
                .send(Event::notice(Level::Warning, format!("{LOST} ({error})")));
            how = Opening::New;
            let fresh = opening(&self.spec, how, &servers, &extra)?;
            opened = self.call(fresh, START).await;
        }
        let opened = opened?;
        if how == Opening::Load {
            // The replay arrived before the response. Only the state after it matters.
            self.muted = true;
            while let Some(message) = self.wire.take_buffered() {
                self.message(message);
            }
            self.muted = false;
            self.chunk = None;
        }
        self.session = opened["sessionId"]
            .as_str()
            .or(self.spec.resume.as_deref())
            .unwrap_or_default()
            .into();
        if self.session.is_empty() {
            bail!("{} returned no session id", self.spec.agent.name);
        }
        self.io.send(Event::ProviderSession {
            id: self.session.clone(),
        });
        self.options.read(&opened);

        if let Some(model) = self
            .spec
            .model
            .clone()
            .filter(|m| self.options.model.as_ref() != Some(m))
        {
            self.set_model(&model);
        }
        let wanted = self
            .spec
            .agent_mode
            .clone()
            .or_else(|| self.options.prompting_mode().map(|m| m.id.clone()));
        if let Some(mode) = wanted.filter(|m| self.options.mode.as_ref() != Some(m)) {
            self.set_mode(&mode);
        }
        for (id, value) in self.spec.agent_options.clone() {
            let known = |o: &AgentOption| o.id == id && o.value != value;
            if self.options.others.iter().any(known) {
                self.set_option(&id, &value);
            }
        }
        self.report_options();
        Ok(())
    }

    /// Sends a request and waits for its response. The agent may ask something before it gives
    /// one, for example while it signs in.
    async fn call(&mut self, message: impl JsonRpcMessage, timeout: Duration) -> Result<Value> {
        let method = message.method().to_owned();
        let wanted = self.wire.request(message);
        loop {
            let wait = tokio::time::sleep(timeout);
            tokio::select! {
                command = self.io.commands.recv() => match command {
                    Some(Command::Answer { request, answer }) => self.answer(&request, answer),
                    Some(Command::Interrupt) => {
                        self.cancelled = true;
                        self.cancel_requests();
                        bail!("stopped");
                    }
                    None | Some(Command::Shutdown) => {
                        self.later.push_front(Command::Shutdown);
                        bail!("stopped");
                    }
                    Some(command) => self.later.push_back(command),
                },
                message = self.wire.receive() => match message {
                    Some(Message::Response { id, result }) if id == wanted => {
                        return result.map_err(|e| anyhow!(e));
                    }
                    Some(Message::Request { method, params, reply }) if method == ELICITATION => {
                        self.request(*reply, &method, &params);
                    }
                    Some(message) => self.wire.keep(message),
                    None => bail!("connection closed"),
                },
                // A person may take their time.
                _ = wait, if self.requests.is_empty() => {
                    bail!("no answer to “{method}” within {}s", timeout.as_secs())
                }
            }
        }
    }

    async fn sign_in(&mut self) -> Result<()> {
        let methods = self.sign_ins.clone();
        let name = &self.spec.agent.name;
        if methods.is_empty() {
            bail!(
                "{name} needs you to sign in. Run `{}` in a terminal to do that.",
                self.spec.agent.command
            );
        }
        let title = format!("Sign in to {name}");
        let reason = format!("{name} handles this itself and may open your browser.");
        let ways = methods.iter().map(|m| Choice {
            id: m.id.clone(),
            label: m.name.clone(),
            allows: true,
        });
        let kind = RequestKind::Other {
            subject: String::new(),
            detail: String::new(),
        };
        let method = self
            .choose(title.clone(), reason, kind, ways.collect())
            .await?;
        if let Some(command) = self.terminal_sign_ins.get(&method).cloned() {
            let reason = "Run this in a terminal, and come back when it is done.".into();
            let kind = RequestKind::Command {
                command,
                cwd: self.spec.cwd.display().to_string(),
                editable: false,
            };
            let done = Choice {
                id: "done".into(),
                label: "I have signed in".into(),
                allows: true,
            };
            return self.choose(title, reason, kind, vec![done]).await.map(drop);
        }
        let result = self
            .call(AuthenticateRequest::new(method), Duration::from_secs(300))
            .await;
        result.map(drop).map_err(|e| anyhow!("sign-in failed: {e}"))
    }

    /// Lets a person pick one of the ways to sign in. Whatever else they do has to wait.
    async fn choose(
        &mut self,
        title: String,
        reason: String,
        kind: RequestKind,
        mut options: Vec<Choice>,
    ) -> Result<String> {
        let id = Request::SIGN_IN.to_string();
        options.push(Choice {
            id: String::new(),
            label: "Cancel".into(),
            allows: false,
        });
        self.io.send(Event::Request(Request {
            id: id.clone(),
            item: None,
            title,
            reason,
            kind,
            options,
        }));
        let picked = loop {
            match self.io.commands.recv().await {
                Some(Command::Answer { request, answer }) if request == id => match answer {
                    Answer::Option(picked) if !picked.is_empty() => break picked,
                    _ => {
                        self.io.send(Event::RequestClosed { id });
                        bail!("Sign-in was cancelled");
                    }
                },
                Some(Command::Interrupt) => {
                    self.cancelled = true;
                    self.io.send(Event::RequestClosed { id });
                    bail!("Sign-in was cancelled")
                }
                None | Some(Command::Shutdown) => {
                    self.later.push_front(Command::Shutdown);
                    bail!("Sign-in was cancelled")
                }
                Some(command) => self.later.push_back(command),
            }
        };
        self.io.send(Event::RequestClosed { id });
        Ok(picked)
    }

    fn report_options(&self) {
        let options = &self.options;
        if !options.models.is_empty() {
            self.io.send(Event::Models {
                models: options.models.clone(),
                current: options.model.clone(),
            });
        }
        if !options.modes.is_empty() {
            self.io.send(Event::AgentModes {
                modes: options.modes.clone(),
                current: options.mode.clone(),
            });
        }
        self.io.send(Event::AgentOptions {
            options: options.others.clone(),
        });
    }

    fn set_config(&mut self, option: &str, value: &str) -> u64 {
        let (session, option) = (self.session.clone(), option.to_owned());
        self.wire
            .request(SetSessionConfigOptionRequest::new(session, option, value))
    }

    /// The answer has the new state of all options.
    fn set_option(&mut self, id: &str, value: &str) {
        let Some(option) = self.options.others.iter().find(|o| o.id == id) else {
            return;
        };
        if !option.is_switch() {
            self.set_config(id, value);
            return;
        }
        let params = json!({ "sessionId": self.session, "configId": id, "type": "boolean", "value": value == "true" });
        match UntypedMessage::new("session/set_config_option", params) {
            Ok(message) => drop(self.wire.request(message)),
            Err(error) => log::warn!("{error}"),
        }
    }

    fn set_mode(&mut self, mode: &str) {
        let request = match self.options.mode_option.clone() {
            Some(option) => self.set_config(&option, mode),
            None => {
                let session = self.session.clone();
                self.wire
                    .request(SetSessionModeRequest::new(session, mode.to_owned()))
            }
        };
        let old = self.options.mode.replace(mode.into());
        self.changes.insert(
            request,
            Change {
                mode: true,
                wanted: mode.into(),
                old,
            },
        );
    }

    fn set_model(&mut self, model: &str) {
        let request = match self.options.model_option.clone() {
            Some(option) => self.set_config(&option, model),
            None => {
                // From before models were a config option, so the SDK does not have it.
                let params = json!({ "sessionId": self.session, "modelId": model });
                match UntypedMessage::new("session/set_model", params) {
                    Ok(message) => self.wire.request(message),
                    Err(error) => return log::warn!("{error}"),
                }
            }
        };
        let old = self.options.model.replace(model.into());
        self.changes.insert(
            request,
            Change {
                mode: false,
                wanted: model.into(),
                old,
            },
        );
    }

    fn prompt(&mut self, prompt: Prompt) {
        self.cancelled = false;
        self.chunk = None;
        self.prompted = Some(prompt.clone());
        let files = mentions(&prompt.text, &self.spec.cwd);
        let mut blocks = vec![ContentBlock::Text(TextContent::new(prompt.text))];
        blocks.extend(files);
        if !prompt.images.is_empty() && !self.takes_images {
            self.io.send(Event::notice(
                Level::Warning,
                "This agent does not accept pictures, so only the text was sent.",
            ));
        } else {
            blocks.extend(
                super::load_images(&prompt.images, &self.io)
                    .into_iter()
                    .map(|(mime, data)| ContentBlock::Image(ImageContent::new(data, mime))),
            );
        }
        let prompt = PromptRequest::new(self.session.clone(), blocks);
        self.prompt_request = Some(self.wire.request(prompt));
    }

    async fn serve(&mut self) -> Result<()> {
        loop {
            if std::mem::take(&mut self.needs_sign_in)
                && let Some(prompt) = self.prompted.take()
            {
                match self.sign_in().await {
                    Ok(()) => {
                        self.prompt(prompt);
                        // Once is enough, or this would never end.
                        self.prompted = None;
                    }
                    Err(error) => self.finish(Err(format!("{error:#}"))),
                }
            }
            match self.later.pop_front() {
                Some(Command::Shutdown) => return Ok(()),
                Some(command) => {
                    self.command(command);
                    continue;
                }
                None => {}
            }
            tokio::select! {
                command = self.io.commands.recv() => match command {
                    None | Some(Command::Shutdown) => return Ok(()),
                    Some(command) => self.command(command),
                },
                message = self.wire.next() => match message {
                    Some(message) => self.message(message),
                    None => bail!("{}", self.wire.process.exit_message(&self.spec.agent.name).await),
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
            // The protocol has no way to add to a running turn, so the app queues instead.
            Command::Steer(prompt) => self.command(Command::Prompt(prompt)),
            Command::Interrupt if self.prompt_request.is_some() => {
                self.cancelled = true;
                self.wire
                    .notify(CancelNotification::new(self.session.clone()));
                self.cancel_requests();
                self.end_tools(ToolStatus::Stopped);
            }
            Command::Answer { request, answer } => self.answer(&request, answer),
            Command::SetAgentMode(mode) => {
                self.set_mode(&mode);
                self.report_options();
            }
            Command::SetModel(model) => self.set_model(&model),
            Command::SetAgentOption { id, value } => self.set_option(&id, &value),
            Command::SetTitle(title) if self.can["title"].is_object() => {
                (self.wire).request(SetSessionTitleRequest::new(self.session.clone(), title));
            }
            _ => {}
        }
    }

    /// The protocol requires an answer to every open permission request after a cancel.
    fn cancel_requests(&mut self) {
        for (id, Pending { reply, about }) in std::mem::take(&mut self.requests) {
            match about {
                About::Permission { .. } => decided(reply, None),
                About::Form { .. } => sent(reply.respond(json!({ "action": "cancel" }))),
                About::File { .. } => refused(reply, anyhow!("the person stopped the turn")),
            }
            self.io.send(Event::RequestClosed { id });
        }
    }

    /// The agent no longer wants to know.
    fn withdraw(&mut self, id: &str) {
        if let Some(Pending { reply, .. }) = self.requests.remove(id) {
            sent(reply.respond_with_error(Error::new(-32800, "Request cancelled")));
            self.io.send(Event::RequestClosed { id: id.into() });
        }
    }

    /// Shows how the calls ended that nothing was heard of.
    fn end_tools(&mut self, status: ToolStatus) {
        for (id, tool) in &mut self.tools {
            if tool.status == ToolStatus::Running {
                tool.status = status;
                let item = Event::item(id, Body::Tool(tool.clone()));
                self.io.send(item);
            }
        }
    }

    fn message(&mut self, message: Message) {
        match message {
            Message::Notification { method, params } => {
                let ours = self.session.is_empty() || params["sessionId"] == self.session.as_str();
                if method == "session/update" && ours {
                    self.update(&params["update"]);
                }
                if method == "$/cancel_request" {
                    self.withdraw(&params["requestId"].to_string());
                }
            }
            Message::Request {
                method,
                params,
                reply,
            } => self.request(*reply, &method, &params),
            Message::Response { id, result } if Some(id) == self.prompt_request => {
                self.prompt_request = None;
                let refused = |e: &String| e.to_lowercase().contains(AUTH_REQUIRED);
                match self.prompted.is_some() && !self.cancelled {
                    true if result.as_ref().is_err_and(refused) => self.needs_sign_in = true,
                    _ => self.finish(result),
                }
            }
            Message::Response {
                id,
                result: Ok(value),
            } => {
                self.changes.remove(&id);
                if value["configOptions"].is_array() {
                    self.options.read_config(&value["configOptions"]);
                    self.report_options();
                }
            }
            Message::Response {
                id,
                result: Err(error),
            } => {
                // The buttons show what is really in effect.
                if let Some(change) = self.changes.remove(&id) {
                    self.undo(change);
                }
                self.io.send(Event::notice(
                    Level::Warning,
                    format!("{} refused a change: {error}", self.spec.agent.name),
                ));
            }
        }
    }

    fn undo(&mut self, change: Change) {
        // Another one may have been chosen since, which must not go back to this one.
        let mut newer = self.changes.values_mut();
        let next = newer
            .find(|c| c.mode == change.mode && c.old.as_ref() == Some(&change.wanted))
            .map(|c| &mut c.old);
        let now = match change.mode {
            true => &mut self.options.mode,
            false => &mut self.options.model,
        };
        if let Some(next) = next {
            *next = change.old;
        } else if now.as_ref() == Some(&change.wanted) {
            *now = change.old;
            if !change.mode {
                self.io.send(Event::ModelRefused {
                    current: self.options.model.clone(),
                });
            }
        }
        self.report_options();
    }

    fn finish(&mut self, result: Result<Value, String>) {
        self.chunk = None;
        self.prompted = None;
        self.cancel_requests();
        self.named.clear();
        self.allowed.clear();
        self.end_tools(match &result {
            _ if self.cancelled => ToolStatus::Stopped,
            Err(_) => ToolStatus::Failed,
            Ok(_) => ToolStatus::Done,
        });
        self.tools.clear();
        let end = match result {
            Err(_) if self.cancelled => TurnEnd::Interrupted,
            Err(error) => TurnEnd::Failed(error),
            Ok(value) => match value["stopReason"].as_str() {
                Some("cancelled") => TurnEnd::Interrupted,
                Some("refusal") => TurnEnd::Failed("The model refused to continue.".into()),
                Some("max_tokens") => TurnEnd::Failed("The model reached its output limit.".into()),
                Some("max_turn_requests") => {
                    TurnEnd::Failed("The agent reached its step limit for one turn.".into())
                }
                _ => TurnEnd::Completed,
            },
        };
        self.io.send(Event::TurnEnded { end });
    }

    /// Puts a picture of the agent beside its conversation, so that it can be shown later too.
    fn keep_picture(&self, content: &Value) -> Result<PathBuf> {
        use base64::Engine as _;
        use sha2::Digest as _;
        let data = content["data"].as_str().unwrap_or_default();
        let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
        let kind = match content["mimeType"].as_str().unwrap_or_default() {
            "image/jpeg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            "image/svg+xml" => "svg",
            _ => "png",
        };
        let digest = sha2::Sha256::digest(&bytes);
        let name: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
        let folder = self.spec.context_file.with_file_name("pictures");
        std::fs::create_dir_all(&folder)?;
        let path = folder.join(format!("{name}.{kind}"));
        std::fs::write(&path, bytes)?;
        Ok(path)
    }

    fn text_chunk(&mut self, channel: Channel, update: &Value) {
        let content = &update["content"];
        let text = match content["type"].as_str() {
            Some("text") => content["text"].as_str().unwrap_or_default().to_owned(),
            Some("resource_link") => {
                let uri = content["uri"].as_str().unwrap_or_default();
                let name = content["title"].as_str().or(content["name"].as_str());
                match name.filter(|n| !n.is_empty() && !n.contains(['[', ']'])) {
                    Some(name) => format!("[{name}](<{uri}>)"),
                    None => uri.to_owned(),
                }
            }
            Some("resource") if content["resource"]["text"].is_string() => {
                let text = content["resource"]["text"].as_str().unwrap_or_default();
                let uri = content["resource"]["uri"].as_str().unwrap_or_default();
                format!("\n{uri}\n````\n{text}\n````\n")
            }
            Some("image") => match self.keep_picture(content) {
                Ok(path) => format!("\n![picture](<{}>)\n", path.display()),
                Err(error) => format!("[a picture that could not be saved: {error:#}]"),
            },
            Some(other) => format!("[{other}]"),
            None => return,
        };
        let id = match (&self.chunk, update["messageId"].as_str()) {
            (_, Some(id)) => format!("{id}:{channel:?}"),
            (Some((open, id)), None) if *open == channel => id.clone(),
            _ => {
                self.chunks += 1;
                format!("{}:{}:{}", self.session, crate::store::now(), self.chunks)
            }
        };
        self.chunk = Some((channel, id.clone()));
        if !text.is_empty() {
            self.io.send(Event::Delta { id, channel, text });
        }
    }

    fn update(&mut self, update: &Value) {
        let kind = update["sessionUpdate"].as_str().unwrap_or_default();
        // The conversation is there already. What the agent can do and is set to is news.
        let state = matches!(
            kind,
            "available_commands_update"
                | "current_mode_update"
                | "config_option_update"
                | "session_info_update"
                | "usage_update"
        );
        if self.muted && !state {
            return;
        }
        match kind {
            "agent_message_chunk" => self.text_chunk(Channel::Assistant, update),
            "agent_thought_chunk" => self.text_chunk(Channel::Thought, update),
            "tool_call" | "tool_call_update" => {
                self.chunk = None;
                let Some(id) = update["toolCallId"].as_str() else {
                    return;
                };
                let mut tool = self.tools.remove(id).unwrap_or_default();
                merge_tool(&mut tool, update, &self.spec.cwd);
                self.name(id, update);
                self.io.send(Event::item(id, Body::Tool(tool.clone())));
                self.tools.insert(id.into(), tool);
            }
            "plan" => self.plan("", Some(plan_entries(&update["entries"]))),
            "plan_update" => {
                let plan = &update["plan"];
                let id = plan["planId"].as_str().unwrap_or_default();
                match plan["type"].as_str() {
                    Some("items") => self.plan(id, Some(plan_entries(&plan["entries"]))),
                    Some("markdown") => {
                        self.plan(id, None);
                        let text = plan["content"].as_str().unwrap_or_default().into();
                        let id = format!("plan-{}-{id}", self.session);
                        self.io.send(Event::item(id, Body::Assistant { text }));
                    }
                    _ => {}
                }
            }
            "plan_removed" => self.plan(update["planId"].as_str().unwrap_or_default(), None),
            "compaction_update" => {
                let id = update["compactionId"].as_str().unwrap_or_default();
                let (level, text) = match update["status"].as_str() {
                    Some("completed") => (Level::Info, COMPACTED.to_owned()),
                    Some("cancelled") => (Level::Info, "Compacting was stopped".into()),
                    Some("failed") => {
                        let error = update["error"].as_str().unwrap_or("no reason given");
                        let text = format!("The conversation could not be compacted: {error}");
                        (Level::Warning, text)
                    }
                    _ => (Level::Info, "Compacting the conversation…".into()),
                };
                let id = format!("compaction-{}-{id}", self.session);
                self.io.send(Event::item(id, Body::Notice { level, text }));
            }
            "available_commands_update" => {
                let list = update["availableCommands"].as_array().into_iter().flatten();
                let commands = list.filter_map(|c| info(c, "name")).collect();
                self.io.send(Event::Commands { commands });
            }
            "current_mode_update" => {
                self.options.mode = update["currentModeId"].as_str().map(String::from);
                self.report_options();
            }
            "config_option_update" => {
                self.options.read_config(&update["configOptions"]);
                self.report_options();
            }
            "session_info_update" => {
                if let Some(title) = update["title"].as_str() {
                    self.io.send(Event::Title { text: title.into() });
                }
            }
            "usage_update" => {
                self.usage.context = update["used"].as_u64().unwrap_or(0);
                self.usage.window = update["size"].as_u64().unwrap_or(0);
                if update["cost"]["currency"] == "USD" {
                    self.usage.cost = update["cost"]["amount"].as_f64();
                }
                self.io.send(Event::Usage(self.usage));
            }
            "notice" => {
                let level = match update["severity"].as_str() {
                    Some("warning") => Level::Warning,
                    Some("error") => Level::Error,
                    _ => Level::Info,
                };
                let text = [&update["title"], &update["description"]];
                let text: Vec<&str> = text.into_iter().filter_map(Value::as_str).collect();
                self.io.send(Event::notice(level, text.join("\n")));
            }
            _ => {}
        }
    }

    /// Replaces the steps of one plan. The panel shows those of all.
    fn plan(&mut self, id: &str, entries: Option<Vec<PlanEntry>>) {
        let place = self.plans.iter().position(|(known, _)| known == id);
        match (place, entries) {
            (Some(place), Some(entries)) => self.plans[place].1 = entries,
            (None, Some(entries)) => self.plans.push((id.into(), entries)),
            (Some(place), None) => drop(self.plans.remove(place)),
            (None, None) => return,
        }
        let all = self.plans.iter().flat_map(|(_, entries)| entries.clone());
        self.io.send(Event::Plan {
            entries: all.collect(),
        });
    }

    fn name(&mut self, id: &str, call: &Value) {
        let named = self.named.entry(id.into()).or_default();
        named.paths.extend(named_paths(call));
        if let Some(tool) = call["name"].as_str() {
            named.tool = Some(tool.into());
        }
    }

    fn request(&mut self, reply: Responder, method: &str, params: &Value) {
        match method {
            "fs/write_text_file" if self.spec.mode == Mode::Ask => {
                refused(reply, anyhow!("this session is read-only right now"))
            }
            "session/request_permission" => self.permission(reply, params),
            "fs/read_text_file" => self.file(reply, params, false),
            "fs/write_text_file" => self.file(reply, params, true),
            ELICITATION => self.form(reply, params),
            _ => {
                self.io.send(Event::Status {
                    text: format!(
                        "{} asked for `{method}`, which is not supported",
                        self.spec.agent.name
                    ),
                });
                sent(reply.respond_with_error(Error::method_not_found()));
            }
        }
    }

    fn form(&mut self, reply: Responder, params: &Value) {
        if self.cancelled {
            return sent(reply.respond(json!({ "action": "cancel" })));
        }
        let (title, reason, kind) = crate::form::request(&self.spec.agent.name, params);
        let item = params["toolCallId"].as_str().map(String::from);
        let about = About::Form {
            params: params.clone(),
        };
        self.ask(reply, about, item, title, reason, kind, vec![]);
    }

    #[allow(clippy::too_many_arguments)]
    fn ask(
        &mut self,
        reply: Responder,
        about: About,
        item: Option<String>,
        title: String,
        reason: String,
        kind: RequestKind,
        options: Vec<Choice>,
    ) {
        let id = serde_json::to_string(reply.raw_id()).unwrap_or_default();
        self.requests.insert(id.clone(), Pending { reply, about });
        self.io.send(Event::Request(Request {
            id,
            item,
            title,
            reason,
            kind,
            options,
        }));
    }

    fn effect(&self, subject: &Subject) -> Option<Effect> {
        self.spec.rule(subject)
    }

    /// Reads or writes a file for the agent, after asking if a rule wants that or if the file
    /// decides what runs or what is allowed.
    fn file(&mut self, reply: Responder, params: &Value, write: bool) {
        let (path, effect) = match self.checked_path(params, write) {
            Ok(checked) => checked,
            Err(error) => return refused(reply, error),
        };
        let everything = |id: &String| {
            let mode = self.options.modes.iter().find(|m| m.id == *id);
            mode.is_some_and(allows_everything)
        };
        let governs =
            write && self.governs(&path) && !self.options.mode.as_ref().is_some_and(everything);
        let ask = match effect {
            Some(Effect::Ask) => true,
            Some(_) => false,
            None => governs,
        };
        if !ask || self.allowed.contains(&(write, path.clone())) {
            return self.do_file(reply, params, write);
        }
        if self.cancelled {
            return refused(reply, anyhow!("the person stopped the turn"));
        }
        let shown = display_path(&path.display().to_string(), &self.spec.cwd);
        let (title, kind) = match write {
            true => {
                let old = std::fs::read_to_string(&path).ok();
                let diff = file_diff(&shown, old.as_deref(), params["content"].as_str());
                let paths = vec![path.display().to_string()];
                (format!("Edit {shown}?"), RequestKind::Edit { paths, diff })
            }
            false => {
                let path = path.display().to_string();
                (format!("Read {shown}?"), RequestKind::Read { path })
            }
        };
        let reason = match effect {
            Some(_) => "A rule asks for confirmation.",
            None => "This file can decide what runs on this computer or what agents may do.",
        };
        let about = About::File {
            write,
            params: params.clone(),
        };
        self.ask(reply, about, None, title, reason.into(), kind, vec![]);
    }

    /// Hooks, and the settings of git, editors, agents and MCP servers.
    fn governs(&self, path: &Path) -> bool {
        let root = crate::rules::resolve(&self.spec.cwd, &self.spec.cwd);
        let path = path.strip_prefix(&root).unwrap_or(path);
        path.iter().any(|part| {
            let folders = [
                ".git",
                ".husky",
                ".vscode",
                ".claude",
                ".codex",
                ".cursor",
                ".devin",
                ".windsurf",
            ];
            folders.iter().any(|f| part == *f) || part == ".mcp.json"
        })
    }

    fn do_file(&self, reply: Responder, params: &Value, write: bool) {
        // Looked up again, since time may have passed.
        let done = self
            .checked_path(params, write)
            .and_then(|(path, _)| match write {
                true => write_file(&path, params),
                false => read_file(&path, params),
            });
        match done {
            Ok(value) => sent(reply.respond(value)),
            Err(error) => refused(reply, error),
        }
    }

    /// The file a request is about, with links followed, so that what was checked is what
    /// gets opened.
    fn checked_path(&self, params: &Value, write: bool) -> Result<(PathBuf, Option<Effect>)> {
        let path = params["path"]
            .as_str()
            .ok_or_else(|| anyhow!("missing path"))?;
        let path = crate::rules::resolve(&self.spec.cwd, Path::new(path));
        if !self.spec.inside(&path) {
            bail!("{} is outside the workspace", path.display());
        }
        let effect = self.spec.rule(&match write {
            true => Subject::Edit(vec![path.clone()]),
            false => Subject::Read(path.clone()),
        });
        if effect == Some(Effect::Deny) {
            bail!("a rule set by the user forbids {}", path.display());
        }
        Ok((path, effect))
    }

    fn permission(&mut self, reply: Responder, params: &Value) {
        if self.cancelled || self.muted {
            decided(reply, None);
            return;
        }
        let call = &params["toolCall"];
        let item = call["toolCallId"].as_str().map(String::from);
        let mut tool = item
            .as_ref()
            .and_then(|i| self.tools.get(i))
            .cloned()
            .unwrap_or_default();
        merge_tool(&mut tool, call, &self.spec.cwd);
        if let Some(item) = &item {
            // The request often says more than the call did, such as the command.
            self.io.send(Event::item(item, Body::Tool(tool.clone())));
            self.tools.insert(item.clone(), tool.clone());
        }
        // The request may leave out what the call has already told.
        let key = item.clone().unwrap_or_default();
        self.name(&key, call);
        let named = &self.named[&key];
        let (name, mut paths) = (named.tool.clone(), Vec::from_iter(named.paths.clone()));
        if item.is_none() {
            self.named.remove(&key);
        }
        let offered = params["options"].as_array().into_iter().flatten();
        let mut options: Vec<(String, String, String)> = offered
            .filter_map(|o| {
                let id = o["optionId"].as_str()?;
                Some((
                    id.into(),
                    o["kind"].as_str().unwrap_or_default().into(),
                    o["name"].as_str().unwrap_or(id).into(),
                ))
            })
            .collect();
        safest_first(&mut options);
        let count = |kind: &str| options.iter().filter(|o| o.1 == kind).count();
        let mut reason = String::new();
        // What the title seems to say. A title is not enough to allow anything.
        let mut hint = None;
        let mut site = None;
        let detail = match tool.input.is_null() {
            true => tool.output.clone(),
            false => serde_json::to_string_pretty(&tool.input).unwrap_or_default(),
        };
        let kind = match tool.tool {
            ToolKind::Execute if command_text(&tool.input).is_none() => {
                hint = Some(Subject::Exec(tool.title.trim_matches('`').into()));
                reason = format!(
                    "{} did not say more about the command.",
                    self.spec.agent.name
                );
                RequestKind::Other {
                    subject: String::new(),
                    detail: [tool.title.as_str(), detail.as_str()]
                        .join("\n")
                        .trim()
                        .into(),
                }
            }
            ToolKind::Execute => RequestKind::Command {
                command: command_text(&tool.input).unwrap_or_default(),
                cwd: tool.input["cwd"]
                    .as_str()
                    .map(String::from)
                    .unwrap_or_else(|| self.spec.cwd.display().to_string()),
                editable: false,
            },
            ToolKind::Edit => {
                let paths = std::mem::take(&mut paths);
                if paths.is_empty() {
                    let name = &self.spec.agent.name;
                    reason = format!("{name} did not say which files it wants to change.");
                }
                RequestKind::Edit {
                    paths,
                    diff: tool.diff.clone(),
                }
            }
            ToolKind::Read | ToolKind::Search if paths.len() == 1 => RequestKind::Read {
                path: paths.remove(0),
            },
            ToolKind::Read | ToolKind::Search if !paths.is_empty() => RequestKind::Other {
                subject: String::new(),
                detail: paths.join("\n"),
            },
            ToolKind::Fetch => {
                let url = ["url", "uri"]
                    .iter()
                    .find_map(|key| tool.input[key].as_str());
                let host = url.and_then(host_of);
                site.clone_from(&host);
                // What is sent along must not be hidden.
                let bare = tool.input.as_object().is_some_and(|o| o.len() == 1);
                let detail = url.filter(|_| bare).map_or(detail, String::from);
                let seen = tool.title.split_whitespace().find_map(host_of);
                hint = seen.map(|host| Subject::Tool(format!("WebFetch {host}")));
                RequestKind::Other {
                    // The same words as for the other agents, which `Fetch(host)` looks for.
                    subject: host.map_or(String::new(), |host| format!("WebFetch {host}")),
                    detail,
                }
            }
            _ => RequestKind::Other {
                subject: name.unwrap_or_default(),
                detail,
            },
        };
        // For several files each counts for itself.
        let each: Vec<_> = (paths.iter())
            .filter(|_| matches!(tool.tool, ToolKind::Read | ToolKind::Search))
            .map(|path| self.effect(&Subject::Read(path.into())))
            .collect();
        let hinted = hint.and_then(|subject| self.effect(&subject));
        let ruled = if each.contains(&Some(Effect::Deny)) || hinted == Some(Effect::Deny) {
            Some(Answer::Deny { feedback: None })
        } else if !each.is_empty() && each.iter().all(|e| *e == Some(Effect::Allow)) {
            Some(Answer::Allow { command: None })
        } else {
            None
        };
        // Plain yes/no is covered by our own buttons. Anything richer shows the agent's, and so
        // does a lasting permission that no rule of ours can describe.
        let vague = matches!(&kind, RequestKind::Other { subject, .. } if subject.is_empty());
        let plain = count("allow_once") == 1
            && count("reject_once") + count("reject_always") >= 1
            && count("allow_always") <= usize::from(!vague);
        let title = match &kind {
            RequestKind::Command { .. } => "Run this command?".into(),
            RequestKind::Edit { .. } => "Apply these edits?".into(),
            RequestKind::Read { path } => {
                format!("Read {}?", display_path(path, &self.spec.cwd))
            }
            _ if tool.tool == ToolKind::Execute => "Run this command?".into(),
            _ if !paths.is_empty() && tool.tool == ToolKind::Read => "Read these files?".into(),
            _ if let Some(site) = &site => format!("Read a page from {site}?"),
            _ => format!(
                "Allow {}?",
                if tool.title.is_empty() {
                    &tool.name
                } else {
                    &tool.title
                }
            ),
        };
        let about = About::Permission {
            tool_call: item.clone(),
            options: options.iter().map(|o| (o.0.clone(), o.1.clone())).collect(),
        };
        if let Some(answer) = ruled {
            let word = match answer {
                Answer::Allow { .. } => "Allowed",
                _ => "Denied",
            };
            let text = format!("{word} by rule: {title}");
            self.io.send(Event::Status { text });
            let key = serde_json::to_string(reply.raw_id()).unwrap_or_default();
            self.requests.insert(key.clone(), Pending { reply, about });
            return self.answer(&key, answer);
        }
        let options = options.into_iter().filter(|_| !plain);
        let options = options.map(|(id, kind, label)| Choice {
            id,
            label,
            allows: !kind.starts_with("reject"),
        });
        self.ask(reply, about, item, title, reason, kind, options.collect());
    }

    fn answer(&mut self, key: &str, answer: Answer) {
        let Some(Pending { reply, about }) = self.requests.remove(key) else {
            return;
        };
        self.io.send(Event::RequestClosed { id: key.into() });
        let (tool_call, options) = match about {
            About::Permission { tool_call, options } => (tool_call, options),
            About::Form { params } => {
                return sent(reply.respond(crate::form::result(&params, &answer)));
            }
            About::File { write, params } => {
                return match answer {
                    Answer::Allow { .. } => {
                        if let Ok((path, _)) = self.checked_path(&params, write) {
                            self.allowed.insert((write, path));
                        }
                        self.do_file(reply, &params, write)
                    }
                    Answer::Deny {
                        feedback: Some(text),
                    } => refused(reply, anyhow!("the user declined this and said: {text}")),
                    _ => refused(reply, anyhow!("the user declined this")),
                };
            }
        };
        let of_kind = |kinds: &[&str]| {
            kinds
                .iter()
                .find_map(|k| options.iter().find(|o| o.1 == *k))
                .map(|o| o.0.clone())
        };
        let chosen = match answer {
            Answer::Allow { .. } => of_kind(&["allow_once", "allow_always"]),
            Answer::Deny { .. } | Answer::Questions(_) => {
                of_kind(&["reject_once", "reject_always"])
            }
            Answer::Option(id) => Some(id),
        };
        let refused = chosen.as_ref().is_none_or(|c| {
            options
                .iter()
                .any(|o| o.0 == *c && o.1.starts_with("reject"))
        });
        if let Some(item) = tool_call
            && let Some(tool) = self.tools.get_mut(&item)
        {
            if refused {
                tool.status = ToolStatus::Declined;
                self.io.send(Event::item(item, Body::Tool(tool.clone())));
            } else {
                let paths = self.named.get(&item).map(|n| n.paths.clone());
                for path in paths.unwrap_or_default() {
                    let path = crate::rules::resolve(&self.spec.cwd, Path::new(&path));
                    self.allowed.insert((tool.tool == ToolKind::Edit, path));
                }
            }
        }
        decided(reply, chosen);
    }
}

/// The files that a message names with an `@`. Not every agent looks for them by itself.
fn mentions(text: &str, cwd: &Path) -> Vec<ContentBlock> {
    let mut found: Vec<ContentBlock> = Vec::new();
    for word in text.split_whitespace() {
        let Some(name) = word.strip_prefix('@') else {
            continue;
        };
        let name = name.trim_end_matches(['.', ',', ':', ';', ')', '?', '!']);
        let path = cwd.join(name);
        if name.is_empty() || !path.is_file() {
            continue;
        }
        if let Ok(uri) = reqwest::Url::from_file_path(&path) {
            let link = ContentBlock::ResourceLink(ResourceLink::new(name, uri.to_string()));
            if !found.contains(&link) {
                found.push(link);
            }
        }
    }
    found
}

fn read_file(path: &Path, params: &Value) -> Result<Value> {
    let text = std::fs::read_to_string(path)?;
    let start = params["line"].as_u64().unwrap_or(1).max(1) as usize - 1;
    let limit = params["limit"]
        .as_u64()
        .map(|l| l as usize)
        .unwrap_or(usize::MAX);
    let content: String = text.split_inclusive('\n').skip(start).take(limit).collect();
    Ok(serde_json::to_value(ReadTextFileResponse::new(content))?)
}

fn write_file(path: &Path, params: &Value) -> Result<Value> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(
        path,
        params["content"]
            .as_str()
            .ok_or_else(|| anyhow!("missing content"))?,
    )?;
    Ok(serde_json::to_value(WriteTextFileResponse::new())?)
}

fn plan_entries(list: &Value) -> Vec<PlanEntry> {
    let entries = list.as_array().into_iter().flatten().map(|e| PlanEntry {
        text: e["content"].as_str().unwrap_or_default().into(),
        status: match e["status"].as_str() {
            Some("completed") => PlanStatus::Done,
            Some("in_progress") => PlanStatus::Active,
            _ => PlanStatus::Pending,
        },
    });
    entries.collect()
}

fn host_of(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url).ok()?;
    url.host_str().map(String::from)
}

/// The files a tool call or a permission request is about.
fn named_paths(call: &Value) -> Vec<String> {
    let of = |key: &str| {
        let list = call[key].as_array().into_iter().flatten();
        list.filter_map(|entry| entry["path"].as_str().map(String::from))
            .collect::<Vec<_>>()
    };
    [of("locations"), of("content")].concat()
}

/// Tells the agent which option a person chose. `None` means that the turn was stopped.
fn decided(reply: Responder, option: Option<String>) {
    let outcome = match option {
        Some(id) => RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id)),
        None => RequestPermissionOutcome::Cancelled,
    };
    sent(
        reply
            .cast()
            .respond(RequestPermissionResponse::new(outcome)),
    );
}

fn refused(reply: Responder, why: anyhow::Error) {
    let missing = why
        .downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let code = if missing { -32002 } else { -32603 };
    sent(reply.respond_with_error(Error::new(code, format!("{why:#}"))));
}

fn sent(result: Result<(), Error>) {
    if let Err(error) = result {
        log::warn!("not sent to the agent: {error}");
    }
}

/// The first button is the highlighted one, so it must not be a lasting permission.
/// Options are `(id, kind, label)`.
fn safest_first(options: &mut [(String, String, String)]) {
    let lasting_only = !options.iter().any(|o| o.1 == "allow_once");
    options.sort_by_key(|o| match o.1.as_str() {
        "allow_once" => 0,
        "allow_always" => 1,
        _ if lasting_only => 0,
        _ => 2,
    });
}

/// The full command for the approval card. Agents put it in different places.
fn command_text(input: &Value) -> Option<String> {
    let command = &input["command"];
    if let Some(list) = command.as_array() {
        let words: Vec<&str> = list.iter().filter_map(Value::as_str).collect();
        return Some(match words[..] {
            [_, "-c" | "-lc", script] => script.into(),
            _ => shlex::try_join(words.iter().copied()).unwrap_or_else(|_| words.join(" ")),
        });
    }
    command.as_str().or(input["cmd"].as_str()).map(String::from)
}

/// `tool_call_update` carries only the fields that changed.
fn merge_tool(tool: &mut Tool, update: &Value, cwd: &Path) {
    if let Some(kind) = update["kind"].as_str() {
        (tool.tool, tool.name) = match kind {
            "read" => (ToolKind::Read, "Read".into()),
            "edit" | "delete" | "move" => (ToolKind::Edit, "Edit".into()),
            "search" => (ToolKind::Search, "Search".into()),
            "execute" => (ToolKind::Execute, "Shell".into()),
            "fetch" => (ToolKind::Fetch, "Fetch".into()),
            _ => (ToolKind::Other, "Tool".into()),
        };
    }
    if let Some(name) = update["name"].as_str() {
        tool.name = name.into();
    }
    if let Some(title) = update["title"].as_str() {
        // Commands often come as Markdown.
        let bare = title.strip_prefix('`').and_then(|t| t.strip_suffix('`'));
        tool.title = bare.filter(|t| !t.contains('`')).unwrap_or(title).into();
        if tool.name.is_empty() {
            tool.name = "Tool".into();
        }
    }
    if !update["rawInput"].is_null() {
        tool.input = update["rawInput"].clone();
    }
    // The row already starts with the tool's name.
    if let Some(rest) = tool
        .title
        .strip_prefix(&tool.name)
        .filter(|r| r.is_empty() || r.starts_with([':', ' ']))
    {
        let rest = rest.trim_start_matches([':', ' ']).to_owned();
        tool.title = if rest.is_empty() && tool.tool == ToolKind::Execute {
            command_text(&tool.input).unwrap_or_default()
        } else {
            rest
        };
    }
    // Agents report a refused call as failed.
    if let Some(status) = update["status"]
        .as_str()
        .filter(|_| tool.status != ToolStatus::Declined)
    {
        tool.status = match status {
            "completed" => ToolStatus::Done,
            "failed" => ToolStatus::Failed,
            _ => ToolStatus::Running,
        };
    }
    if let Some(content) = update["content"].as_array() {
        let (mut output, mut diff) = (Vec::new(), String::new());
        for part in content {
            match part["type"].as_str() {
                Some("content") => {
                    let block = &part["content"];
                    output.push(
                        match block["text"]
                            .as_str()
                            .or(block["resource"]["text"].as_str())
                        {
                            Some(text) => crate::process::strip_ansi(text),
                            None => format!("[{}]", block["type"].as_str().unwrap_or("content")),
                        },
                    );
                }
                Some("diff") => {
                    let path = display_path(part["path"].as_str().unwrap_or("file"), cwd);
                    diff.push_str(&file_diff(
                        &path,
                        part["oldText"].as_str(),
                        part["newText"].as_str(),
                    ));
                }
                _ => {}
            }
        }
        tool.output = output.join("\n");
        if !diff.is_empty() {
            tool.diff = diff;
        }
    }
    if tool.output.is_empty() {
        match &update["rawOutput"] {
            Value::Null => {}
            Value::String(text) => tool.output = crate::process::strip_ansi(text),
            other => {
                let text = other["output"].as_str().or(other["stdout"].as_str());
                tool.output = text
                    .map(crate::process::strip_ansi)
                    .unwrap_or_else(|| other.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lasting_permission_is_never_the_first_button() {
        let order = |kinds: &[&str]| {
            let mut options: Vec<_> = kinds
                .iter()
                .map(|k| (String::new(), k.to_string(), String::new()))
                .collect();
            safest_first(&mut options);
            options.into_iter().map(|o| o.1).collect::<Vec<_>>()
        };
        assert_eq!(
            order(&["allow_always", "allow_always", "allow_once", "reject_once"])[0],
            "allow_once"
        );
        assert_eq!(
            order(&["allow_always", "reject_once"]),
            ["reject_once", "allow_always"]
        );
    }

    #[test]
    fn a_title_does_not_repeat_the_tool_name() {
        let title = |update: Value| {
            let mut tool = Tool::default();
            merge_tool(&mut tool, &update, Path::new("/w"));
            tool.title
        };
        assert_eq!(
            title(
                json!({ "kind": "execute", "title": "Shell", "rawInput": { "command": "ls -l" } })
            ),
            "ls -l"
        );
        assert_eq!(
            title(json!({ "kind": "execute", "title": "Shell: ls" })),
            "ls"
        );
        assert_eq!(
            title(json!({ "kind": "edit", "title": "Editing a.rs" })),
            "Editing a.rs"
        );
    }
}
