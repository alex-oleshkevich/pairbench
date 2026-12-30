//! An MCP server of our own, so agents that bring their own loop can use the browser panel, the
//! debugger and, if the person lets them, this computer.
//!
//! The agent starts `debil --mcp`, which only passes lines on to this process. Here the
//! call is checked against the rules and the mode, the same way for every agent.

use crate::android;
use crate::browser::{self, Hub};
use crate::computer::{self, Computer, Gate};
use crate::config::Backend;
use crate::debug;
use crate::customize::{McpConfig, McpServer, Scope};
use crate::event::*;
use crate::provider::SessionSpec;
use crate::rules::{Effect, Subject};
use crate::tui;
use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::{AbortHandle, JoinSet};

pub const NAME: &str = "pairbench_browser";
/// Holds the address and the secret for `debil --mcp`.
const VARIABLE: &str = "DEBIL_MCP";

type Reply = oneshot::Sender<Result<(String, Option<String>), String>>;

/// The server of whoever runs this core, which asks the person itself.
pub const HOST: &str = "pairbench";

pub fn asks_itself(name: &str) -> bool {
    own(name).is_some() || name.strip_prefix("mcp__").is_some_and(|name| name.starts_with(HOST))
}

/// The name of one of our tools, from the name Claude has for it.
pub fn own(name: &str) -> Option<&str> {
    name.strip_prefix("mcp__pairbench_browser__")
}

pub fn card(tool: &str, args: &Value) -> Tool {
    match tool {
        computer::NAME => computer::card(args),
        debug::NAME => debug::card(args),
        tui::NAME => tui::card(args),
        android::NAME => android::card(args),
        _ => browser::card(args, ""),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Use {
    Browser,
    Computer,
    Debugger,
    TerminalApp,
    Android,
}

impl Use {
    fn of(name: &str) -> Option<Self> {
        match name {
            "browser" => Some(Use::Browser),
            computer::NAME => Some(Use::Computer),
            debug::NAME => Some(Use::Debugger),
            tui::NAME => Some(Use::TerminalApp),
            android::NAME => Some(Use::Android),
            _ => None,
        }
    }
}

pub struct Call {
    what: Use,
    args: Value,
    /// Where in the browser it does something.
    site: String,
    /// The run of a terminal app it is about.
    number: u64,
    reply: Reply,
}

/// The bridge of one session. Dropping it closes every connection.
pub struct Bridge {
    pub server: McpServer,
    calls: UnboundedReceiver<Call>,
    /// The call that waits for the person, with its request id.
    asking: Option<(String, Call, bool)>,
    running: JoinSet<()>,
    hub: Option<Arc<Hub>>,
    computer: Option<Arc<Computer>>,
    debugger: Option<Arc<debug::Hub>>,
    terminal_app: Option<Arc<tui::Hub>>,
    /// The key of the agent, which is not for programs.
    key: Option<String>,
    android: Option<Arc<android::Hub>>,
    folder: PathBuf,
    session: String,
    counter: usize,
    _listener: JoinSet<()>,
}

impl Bridge {
    /// `None` for an agent that needs none, or if there is nothing to offer.
    pub async fn open(spec: &SessionSpec) -> Option<Self> {
        let nothing = spec.browser.is_none()
            && spec.computer.is_none()
            && spec.debugger.is_none()
            && spec.terminal_app.is_none()
            && spec.android.is_none();
        if nothing || spec.agent.backend == Backend::OpenAi {
            return None;
        }
        match Self::listen(spec).await {
            Ok(bridge) => Some(bridge),
            Err(error) => {
                log::error!("the agent gets no browser, no debugger and no computer: {error:#}");
                None
            }
        }
    }

    async fn listen(spec: &SessionSpec) -> Result<Self> {
        let tools = [
            spec.browser.as_ref().map(|_| browser::definition()),
            spec.debugger.as_ref().map(|_| debug::definition()),
            spec.terminal_app.as_ref().map(|_| tui::definition(false)),
            spec.android.as_ref().map(|_| android::definition()),
            spec.computer.as_ref().map(|_| computer::definition()),
        ];
        let tools: Vec<Value> = tools.into_iter().flatten().map(offer).collect();
        let tools = Arc::new(Value::Array(tools));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let secret = uuid::Uuid::new_v4().simple().to_string();
        let address = listener.local_addr()?;
        let program = still_there(std::env::current_exe()?);
        let mut env = vec![(VARIABLE.to_owned(), format!("{address} {secret}"))];
        // Codex starts servers with an empty environment, and an app that brings its own
        // libraries would not find them.
        if let Ok(path) = std::env::var("LD_LIBRARY_PATH") {
            env.push(("LD_LIBRARY_PATH".into(), path));
        }
        let config = McpConfig {
            command: program.clone(),
            args: vec!["--mcp".into()],
            env: env.into_iter().collect(),
            ..McpConfig::default()
        };
        let (sender, calls) = unbounded_channel();
        let mut accept = JoinSet::new();
        accept.spawn(async move {
            let mut connections = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                connections.spawn(serve(stream, secret.clone(), tools.clone(), sender.clone()));
                while connections.try_join_next().is_some() {}
            }
        });
        Ok(Self {
            server: McpServer {
                name: NAME.into(),
                config,
                path: program.into(),
                scope: Scope::User,
            },
            calls,
            asking: None,
            running: JoinSet::new(),
            hub: spec.browser.clone(),
            computer: spec.computer.clone(),
            debugger: spec.debugger.clone(),
            terminal_app: spec.terminal_app.clone(),
            key: Some(spec.agent.key_env.clone()).filter(|key| !key.is_empty()),
            android: spec.android.clone(),
            folder: spec.cwd.clone(),
            session: spec.session.clone(),
            counter: 0,
            _listener: accept,
        })
    }

    /// The next call, once the one before is done: an agent may send "open" and "read" at
    /// once and means them in this order.
    pub async fn next(&mut self) -> Option<Call> {
        while self.running.join_next().await.is_some() {}
        if self.asking.is_some() {
            std::future::pending::<()>().await;
        }
        self.calls.recv().await
    }

    /// Runs a call, refuses it, or asks the person first.
    pub async fn handle(
        &mut self,
        mut call: Call,
        spec: &SessionSpec,
        events: &UnboundedSender<Event>,
    ) {
        if call.args["action"].as_str().unwrap_or_default().is_empty() {
            let _ = call.reply.send(Err("Say which action.".into()));
            return;
        }
        if let (Some(hub), Use::Browser) = (&self.hub, call.what) {
            call.args = hub.settle_on(&self.session, call.args);
            call.site = hub.site(&self.session, &call.args);
        }
        if call.what == Use::TerminalApp {
            return self.handle_app(call, spec, events);
        }
        if let (Some(hub), Use::Android) = (&self.android, call.what) {
            call.args = hub.settle_on(&self.session, &self.folder, call.args);
        }
        let action = call.args["action"].as_str().unwrap_or_default();
        let (looks, free, subject, title, detail) = match call.what {
            Use::Computer if let Some(computer) = &self.computer => (
                computer::only_looks(action),
                false,
                computer::SUBJECT.to_owned(),
                computer::QUESTION.to_owned(),
                computer.detail(&call.args),
            ),
            Use::Debugger if let Some(hub) = &self.debugger => (
                debug::only_looks(action),
                hub.is_free(&self.folder, &self.session, &call.args),
                debug::subject(&call.args),
                debug::QUESTION.to_owned(),
                debug::told(&call.args),
            ),
            Use::Android if let Some(hub) = &self.android => (
                android::only_looks(action),
                hub.is_free(&self.session, &spec.folders(), &call.args),
                android::SUBJECT.to_owned(),
                android::QUESTION.to_owned(),
                android::told(&call.args),
            ),
            Use::Browser if let Some(hub) = &self.hub => {
                let site = &call.site;
                (
                    browser::only_looks(action),
                    hub.is_free(&self.session, action, site),
                    format!("BrowserTab {site}"),
                    format!("Use the browser on {site}?"),
                    browser::told(&call.args),
                )
            }
            _ => {
                let _ = call.reply.send(Err("There is no such tool.".into()));
                return;
            }
        };
        let mode = mode_of(spec);
        if matches!(mode, Mode::Ask | Mode::Plan) && !looks {
            let _ = call
                .reply
                .send(Err("Not allowed: you can only read right now.".into()));
            return;
        }
        let gate = match self.computer.as_ref().filter(|_| call.what == Use::Computer) {
            Some(computer) => computer.gate(spec, mode, &call.args).await,
            None => Gate::Open,
        };
        let free = free || mode == Mode::Bypass;
        let mut rule = spec.rule(&Subject::Tool(subject.clone()));
        if gate == Gate::Closed {
            rule = Some(Effect::Deny);
        }
        if let (Gate::Ask(title), true) = (&gate, rule != Some(Effect::Deny)) {
            return self.ask(call, title.to_string(), String::new(), detail, events);
        }
        match rule {
            Some(Effect::Deny) => {
                let _ = call
                    .reply
                    .send(Err("A rule set by the user forbids this.".into()));
            }
            Some(Effect::Allow) => self.run(call),
            None if free => self.run(call),
            _ => self.ask(call, title, subject, detail, events),
        }
    }

    /// The same for a terminal app, where starting one is running a command.
    fn handle_app(&mut self, mut call: Call, spec: &SessionSpec, events: &UnboundedSender<Event>) {
        let refuse = |call: Call, text: String| drop(call.reply.send(Err(text)));
        let Some(hub) = self.terminal_app.clone() else {
            return refuse(call, "There is no such tool.".into());
        };
        let action = call.args["action"].as_str().unwrap_or_default();
        let mode = mode_of(spec);
        if matches!(mode, Mode::Ask | Mode::Plan) && !tui::only_looks(action) {
            return refuse(call, "Not allowed: you can only read right now.".into());
        }
        let bypass = mode == Mode::Bypass;
        const FORBIDDEN: &str = "A rule set by the user forbids this.";
        if action == "start" {
            let command = call.args["command"].as_str().unwrap_or_default().trim().to_owned();
            if command.is_empty() {
                return refuse(call, "Say what to run.".into());
            }
            return match spec.rule(&Subject::Exec(command.clone())) {
                Some(Effect::Deny) => refuse(call, FORBIDDEN.into()),
                Some(Effect::Allow) => self.run(call),
                None if bypass => self.run(call),
                _ => {
                    let title = "Run this command?".to_owned();
                    let reason = "It runs in the tab for terminal apps, outside any sandbox of the agent.";
                    let kind = RequestKind::Command {
                        command,
                        cwd: self.folder.display().to_string(),
                        editable: false,
                    };
                    self.put(call, title, reason.into(), kind, events)
                }
            };
        }
        let wish = match hub.wish(spec, &call.args) {
            Ok(wish) => wish,
            Err(error) => return refuse(call, format!("{error:#}")),
        };
        call.number = wish.number;
        let rule = spec.rule(&Subject::Tool(wish.subject.clone()));
        // Without a subject no rule for the app itself answers in place of the person.
        let subject = match wish.rule {
            Some(_) => String::new(),
            None => wish.subject,
        };
        match wish.rule.max(rule) {
            Some(Effect::Deny) => refuse(call, FORBIDDEN.into()),
            Some(Effect::Allow) => self.run(call),
            None if wish.free || bypass => self.run(call),
            _ => {
                let kind = RequestKind::Other { subject, detail: wish.detail };
                self.put(call, wish.title.into(), wish.reason.into(), kind, events)
            }
        }
    }

    fn ask(
        &mut self,
        call: Call,
        title: String,
        subject: String,
        detail: String,
        events: &UnboundedSender<Event>,
    ) {
        let reason = match call.what {
            Use::Android => android::REASON,
            _ => "",
        };
        self.put(call, title, reason.into(), RequestKind::Other { subject, detail }, events)
    }

    fn put(
        &mut self,
        call: Call,
        title: String,
        reason: String,
        kind: RequestKind,
        events: &UnboundedSender<Event>,
    ) {
        self.counter += 1;
        let id = format!("own-{}", self.counter);
        let again = title == computer::AGAIN;
        let _ = events.send(Event::Request(Request {
            id: id.clone(),
            item: None,
            title,
            reason,
            kind,
            options: vec![],
        }));
        self.asking = Some((id, call, again));
    }

    fn run(&mut self, call: Call) {
        let (hub, computer) = (self.hub.clone(), self.computer.clone());
        let (debugger, folder) = (self.debugger.clone(), self.folder.clone());
        let (terminal_app, key) = (self.terminal_app.clone(), self.key.clone());
        let android = self.android.clone();
        let session = self.session.clone();
        self.running.spawn(async move {
            let Call {
                what,
                args,
                site,
                number,
                mut reply,
            } = call;
            let work = async {
                match what {
                    Use::Computer if let Some(computer) = &computer => {
                        computer.act(&session, &args).await
                    }
                    Use::Browser if let Some(hub) = &hub => hub.act(&session, &args, &site).await,
                    Use::Debugger if let Some(debugger) = &debugger => {
                        let text = debugger.act(&folder, &session, &args).await?;
                        Ok((text, None))
                    }
                    Use::TerminalApp if let Some(hub) = &terminal_app => {
                        if args["action"] != "start" {
                            return Ok((hub.act(&session, number, &args).await?, None));
                        }
                        hub.start(&session, tui::Start {
                            command: args["command"].as_str().unwrap_or_default(),
                            folder: &folder,
                            size: tui::size_of(&args)?.unwrap_or_default(),
                            light: args["light"].as_bool(),
                            agent: true,
                            remove_env: key.as_slice(),
                            sandbox: None,
                        })?;
                        hub.settle(&session).await;
                        Ok((hub.told(&session)?, None))
                    }
                    Use::Android if let Some(hub) = &android => {
                        hub.act(&session, &args).await
                    }
                    _ => Err(anyhow::anyhow!("There is no such tool.")),
                }
            };
            let result = tokio::select! {
                result = work => result,
                // The agent does not wait for it any more.
                _ = reply.closed() => return,
            };
            let _ = reply.send(result.map_err(|e| format!("{e:#}")));
        });
    }

    /// True if the answer was for one of these calls.
    pub fn answer(&mut self, id: &str, answer: &Answer, events: &UnboundedSender<Event>) -> bool {
        let Some((_, call, again)) = self.asking.take_if(|(asked, ..)| asked == id) else {
            return false;
        };
        let _ = events.send(Event::RequestClosed { id: id.into() });
        let refusal = match answer {
            Answer::Allow { .. } => {
                if let Some(hub) = self.hub.as_ref().filter(|_| call.what == Use::Browser) {
                    hub.allow(&self.session, &call.site);
                }
                if let Some(hub) = self.android.as_ref().filter(|_| call.what == Use::Android) {
                    hub.allow(&self.session, &call.args);
                }
                if let Some(computer) = self.computer.as_ref().filter(|_| again) {
                    computer.allow(&self.session);
                }
                self.run(call);
                return true;
            }
            Answer::Deny {
                feedback: Some(text),
            } if !text.trim().is_empty() => format!("The user declined this and said: {text}"),
            _ => "The user declined this. Ask before trying another way.".into(),
        };
        let _ = call.reply.send(Err(refusal));
        true
    }

    /// Nobody waits for these answers any more.
    pub fn end_turn(&mut self, events: &UnboundedSender<Event>) {
        if let Some((id, ..)) = self.asking.take() {
            let _ = events.send(Event::RequestClosed { id });
        }
    }
}

/// ACP agents have modes of their own, which say nothing here.
fn mode_of(spec: &SessionSpec) -> Mode {
    match spec.agent.backend {
        Backend::Acp => Mode::Code,
        _ => spec.mode,
    }
}

/// One connection of `debil --mcp`: first the secret, then JSON-RPC in lines.
async fn serve(stream: TcpStream, secret: String, tools: Arc<Value>, calls: UnboundedSender<Call>) {
    let (input, mut output) = stream.into_split();
    let mut lines = BufReader::new(input).lines();
    match tokio::time::timeout(Duration::from_secs(10), lines.next_line()).await {
        Ok(Ok(Some(line))) if line == secret => {}
        _ => return,
    }
    let (answers, mut ready) = unbounded_channel::<Value>();
    let mut work = JoinSet::new();
    let mut running: HashMap<String, AbortHandle> = HashMap::new();
    loop {
        let line = tokio::select! {
            line = lines.next_line() => match line {
                Ok(Some(line)) => line,
                _ => return,
            },
            Some(answer) = ready.recv() => {
                if output.write_all(format!("{answer}\n").as_bytes()).await.is_err() {
                    return;
                }
                continue;
            }
        };
        while work.try_join_next().is_some() {}
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let (id, params) = (message["id"].clone(), &message["params"]);
        let result = match message["method"].as_str().unwrap_or_default() {
            "initialize" => Ok(json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": NAME, "version": env!("CARGO_PKG_VERSION") }
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": *tools })),
            "tools/call"
                if let Some(what) = Use::of(params["name"].as_str().unwrap_or_default()) =>
            {
                let (reply, answer) = oneshot::channel();
                let _ = calls.send(Call {
                    what,
                    args: params["arguments"].clone(),
                    site: String::new(),
                    number: 0,
                    reply,
                });
                let (answers, key) = (answers.clone(), id.to_string());
                let handle = work.spawn(async move {
                    let answer = answer.await;
                    let answer = answer.unwrap_or_else(|_| Err("The turn has ended.".into()));
                    let result = content(answer);
                    let _ = answers.send(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
                });
                running.retain(|_, handle| !handle.is_finished());
                running.insert(key, handle);
                continue;
            }
            "notifications/cancelled" => {
                if let Some(handle) = running.remove(&params["requestId"].to_string()) {
                    handle.abort();
                }
                continue;
            }
            _ if id.is_null() => continue,
            _ => Err(json!({ "code": -32601, "message": "not supported" })),
        };
        let mut answer = json!({ "jsonrpc": "2.0", "id": id });
        match result {
            Ok(result) => answer["result"] = result,
            Err(error) => answer["error"] = error,
        }
        let _ = answers.send(answer);
    }
}

/// A tool in the words of MCP.
fn offer(definition: Value) -> Value {
    let function = &definition["function"];
    json!({
        "name": function["name"],
        "description": function["description"],
        "inputSchema": function["parameters"]
    })
}

fn content(answer: Result<(String, Option<String>), String>) -> Value {
    let (text, picture, failed) = match answer {
        Ok((text, picture)) => (text, picture, false),
        Err(text) => (text, None, true),
    };
    let mut content = vec![json!({ "type": "text", "text": text })];
    let data = picture
        .as_deref()
        .and_then(|p| p.strip_prefix("data:image/png;base64,"));
    if let Some(data) = data {
        content.push(json!({ "type": "image", "data": data, "mimeType": "image/png" }));
    }
    json!({ "content": content, "isError": failed })
}

/// What `debil --mcp` does: passes everything between the agent and the app.
pub fn pipe() -> Result<()> {
    let place = std::env::var(VARIABLE).context("only debil itself starts this")?;
    let (address, secret) = place.split_once(' ').context("unusable address")?;
    let mut stream = std::net::TcpStream::connect(address)?;
    stream.write_all(format!("{secret}\n").as_bytes())?;
    let mut to_app = stream.try_clone()?;
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut to_app);
        // The agent is gone, and with it the reader of any answer.
        std::process::exit(0);
    });
    let mut out = std::io::stdout();
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = stream.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        out.write_all(&buffer[..count])?;
        out.flush()?;
    }
}

/// After an update of the running app, Linux adds this to the name of its own file.
fn still_there(program: PathBuf) -> String {
    let name = program.to_string_lossy();
    name.strip_suffix(" (deleted)").unwrap_or(&name).to_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_updated_app_is_still_found() {
        let name = |path: &str| super::still_there(path.into());
        assert_eq!(name("/usr/bin/debil (deleted)"), "/usr/bin/debil");
        assert_eq!(name("/usr/bin/debil"), "/usr/bin/debil");
    }
}
