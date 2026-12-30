use crate::host::artifacts::Artifact;
use crate::look::{MAX_UPLOAD, file_name};
use crate::vault::{Catalog, Fetch, Part, Target, is_for};
use crate::wire::{Answer, FromWorker, What};
use crate::worker::Desk;
use anyhow::{Context as _, Result, bail, ensure};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path as Segments, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, post};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use debil_core::bridge::HOST;
use debil_core::customize::{McpConfig, McpServer, Scope};
use debil_core::event::{self, Channel, Event, Mode, Prompt, Request, RequestKind, TurnEnd};
use debil_core::provider::supported_modes;
use debil_core::server::{Ask, Do, NewSession, Own, Place};
use debil_core::session::When;
use debil_core::store::{SessionMeta, write_json};
use futures_util::{StreamExt as _, stream};
use serde_json::{Value, json};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::Permissions;
use std::io::ErrorKind;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

const PING: Duration = Duration::from_secs(10);
const LONGEST: Duration = Duration::from_secs(50 * 60);
const SHORTEST: usize = 4;
const ASKED: &str = "pairbench-";
const HOLDS: &str =
    "The task holds a secret. Name the secret instead, the other agent asks for it itself.";

#[derive(Default)]
struct Shared {
    port: u16,
    keys: HashMap<String, String>,
    catalog: Catalog,
    parts: HashMap<u64, UnboundedSender<Part>>,
    values: HashMap<u64, oneshot::Sender<Answer>>,
    asked: HashMap<String, oneshot::Sender<event::Answer>>,
    granted: HashSet<(String, String)>,
    /// The values that agents were given, the longest first, because one may begin with another.
    hidden: Vec<String>,
    /// The ends of texts that may be the start of a secret, by session and item.
    held: HashMap<String, BTreeMap<String, (Channel, String)>>,
}

fn cover_text(text: &mut String, hidden: &[String]) -> bool {
    let mut found = false;
    for secret in hidden {
        if text.contains(secret.as_str()) {
            *text = text.replace(secret.as_str(), "••••");
            found = true;
        }
    }
    found
}

/// Covers what is sure and leaves in `text` the end that may go on as a secret.
fn cover_start(text: &mut String, hidden: &[String]) -> String {
    let mut done = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(next) = rest.chars().next() {
        let goes_on = |secret: &String| secret.len() > rest.len() && secret.starts_with(rest);
        if hidden.iter().any(goes_on) {
            break;
        }
        match hidden.iter().find(|secret| rest.starts_with(*secret)) {
            Some(secret) => {
                done.push_str("••••");
                rest = &rest[secret.len()..];
            }
            None => {
                done.push(next);
                rest = &rest[next.len_utf8()..];
            }
        }
    }
    *text = rest.to_owned();
    done
}

fn cover_value(value: &mut Value, hidden: &[String]) {
    match value {
        Value::String(text) => {
            cover_text(text, hidden);
        }
        Value::Array(list) => list.iter_mut().for_each(|one| cover_value(one, hidden)),
        Value::Object(map) => map.values_mut().for_each(|one| cover_value(one, hidden)),
        _ => {}
    }
}

/// Ids, folders and paths stay, because the core and the agent go by them.
fn covered(mut event: Event, hidden: &[String]) -> Event {
    let hide = |text: &mut String| {
        cover_text(text, hidden);
    };
    match &mut event {
        Event::Item(item) => match &mut item.body {
            event::Body::User(prompt) => {
                hide(&mut prompt.text);
                hide(&mut prompt.context);
                prompt.goal.iter_mut().for_each(hide);
            }
            event::Body::Assistant { text }
            | event::Body::Thought { text }
            | event::Body::Notice { text, .. } => hide(text),
            event::Body::Tool(tool) => {
                hide(&mut tool.title);
                hide(&mut tool.output);
                hide(&mut tool.diff);
                cover_value(&mut tool.input, hidden);
            }
        },
        Event::Plan { entries } => entries.iter_mut().for_each(|entry| hide(&mut entry.text)),
        Event::Request(request) => {
            hide(&mut request.title);
            hide(&mut request.reason);
            let options = request.options.iter_mut();
            options.for_each(|option| hide(&mut option.label));
            match &mut request.kind {
                RequestKind::Command { command: text, .. }
                | RequestKind::Outside { command: text, .. }
                | RequestKind::Edit { diff: text, .. }
                | RequestKind::Plan { text }
                | RequestKind::Link { url: text }
                | RequestKind::Other { detail: text, .. } => hide(text),
                RequestKind::Questions { questions } => {
                    for question in questions {
                        hide(&mut question.header);
                        hide(&mut question.text);
                        for (label, about) in &mut question.options {
                            hide(label);
                            hide(about);
                        }
                    }
                }
                RequestKind::Read { .. } => {}
            }
        }
        Event::Tasks { tasks } => tasks.iter_mut().for_each(|task| hide(&mut task.title)),
        Event::Servers { servers } => {
            for server in servers {
                hide(&mut server.error);
                hide(&mut server.log);
            }
        }
        Event::Delta { text, .. } | Event::Title { text } | Event::Status { text } => hide(text),
        Event::TurnEnded {
            end: TurnEnd::Failed(text),
        }
        | Event::Stopped { error: Some(text) } => hide(text),
        Event::TurnStarted
        | Event::Snapshot { .. }
        | Event::Cut { .. }
        | Event::Limits { .. }
        | Event::RequestClosed { .. }
        | Event::Usage(_)
        | Event::TurnEnded { .. }
        | Event::ProviderSession { .. }
        | Event::Models { .. }
        | Event::AgentModes { .. }
        | Event::AgentOptions { .. }
        | Event::ModelRefused { .. }
        | Event::Commands { .. }
        | Event::ModeChanged { .. }
        | Event::Stopped { .. } => {}
    }
    event
}

#[derive(Default)]
pub struct Tools {
    /// The values as well, as the conversation of the agent on this disk has them anyway.
    kept: PathBuf,
    shared: Mutex<Shared>,
    next: AtomicU64,
}

impl Tools {
    pub fn open(kept: PathBuf) -> Result<Self> {
        let mut hidden: Vec<String> = match std::fs::read(&kept) {
            Err(error) if error.kind() == ErrorKind::NotFound => vec![],
            // It is made empty before the first value is written.
            Ok(bytes) if bytes.is_empty() => vec![],
            bytes => bytes
                .map_err(anyhow::Error::from)
                .and_then(|bytes| Ok(serde_json::from_slice(&bytes)?))
                .with_context(|| {
                    format!(
                        "{} tells which secrets to cover in conversations, and it cannot be read",
                        kept.display()
                    )
                })?,
        };
        hidden.retain(|secret| secret.len() >= SHORTEST);
        hidden.sort_by_key(|secret| Reverse(secret.len()));
        let shared = Shared {
            hidden,
            ..Shared::default()
        };
        Ok(Self {
            kept,
            shared: Mutex::new(shared),
            next: AtomicU64::new(0),
        })
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared
            .lock()
            .expect("nothing panics while it has this")
    }

    fn number(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    pub fn learn(&self, catalog: Catalog) {
        self.shared().catalog = catalog;
    }

    /// Covers the secrets that agents were given. A text comes in pieces, so an end that may be the
    /// start of a secret waits for the next piece.
    pub fn hide(&self, session: &str, events: Vec<Event>) -> Vec<Event> {
        let mut shared = self.shared();
        let Shared { hidden, held, .. } = &mut *shared;
        if hidden.is_empty() {
            return events;
        }
        let mut ends = held.remove(session).unwrap_or_default();
        let mut all = Vec::with_capacity(events.len());
        for event in events {
            match event {
                Event::Delta { id, channel, text } => {
                    let end = ends.remove(&id).map(|(_, end)| end);
                    let mut text = end.unwrap_or_default() + &text;
                    let sure = cover_start(&mut text, hidden);
                    if !text.is_empty() {
                        ends.insert(id.clone(), (channel, text));
                    }
                    let text = sure;
                    all.push(Event::Delta { id, channel, text });
                    continue;
                }
                Event::Item(ref item) => drop(ends.remove(&item.id)),
                Event::Cut { .. } => ends.clear(),
                Event::TurnEnded { .. } => {
                    let ends = std::mem::take(&mut ends).into_iter();
                    let ends = ends.map(|(id, (channel, text))| Event::Delta { id, channel, text });
                    all.extend(ends.map(|end| covered(end, hidden)));
                }
                _ => {}
            }
            all.push(covered(event, hidden));
        }
        if !ends.is_empty() {
            held.insert(session.into(), ends);
        }
        all
    }

    /// Has to work before an agent gets the value.
    fn conceal(&self, value: &str) -> Result<()> {
        let whole = value.trim();
        ensure!(
            whole.len() >= SHORTEST,
            "The value is too short to be covered in the conversation, so it is not given."
        );
        let mut shared = self.shared();
        if !shared.hidden.iter().any(|known| known == whole) {
            let mut hidden = shared.hidden.clone();
            hidden.push(whole.into());
            hidden.sort_by_key(|secret| Reverse(secret.len()));
            // A file that is replaced keeps who may read it.
            let mut own = std::fs::OpenOptions::new();
            let file = own.create(true).append(true).mode(0o600).open(&self.kept)?;
            file.set_permissions(Permissions::from_mode(0o600))?;
            write_json(&self.kept, &hidden)?;
            shared.hidden = hidden;
        }
        Ok(())
    }

    fn hides(&self, text: &str) -> bool {
        cover_text(&mut text.to_owned(), &self.shared().hidden)
    }

    pub fn fetched(&self, number: u64, what: Part) {
        let mut shared = self.shared();
        let ended = matches!(what, Part::End(_));
        if let Some(parts) = shared.parts.get(&number) {
            let _ = parts.send(what);
        }
        if ended {
            shared.parts.remove(&number);
        }
    }

    pub fn revealed(&self, number: u64, value: Answer) {
        if let Some(tell) = self.shared().values.remove(&number) {
            let _ = tell.send(value);
        }
    }

    /// True if one of our own requests was waiting for this.
    pub fn answered(&self, request: &str, answer: &event::Answer) -> bool {
        let tell = self.shared().asked.remove(request);
        tell.map(|tell| drop(tell.send(answer.clone()))).is_some()
    }

    pub fn disconnected(&self) {
        let mut shared = self.shared();
        shared.parts.clear();
        shared.values.clear();
    }

    pub fn servers(&self, meta: &SessionMeta) -> Vec<McpServer> {
        let mut shared = self.shared();
        if shared.port == 0 {
            return vec![];
        }
        let known = shared.keys.iter().find(|(_, id)| **id == meta.id);
        let key = known.map(|(key, _)| key.clone()).unwrap_or_else(|| {
            let key = uuid::Uuid::new_v4().simple().to_string();
            shared.keys.insert(key.clone(), meta.id.clone());
            key
        });
        let base = format!("http://127.0.0.1:{}/{key}", shared.port);
        let server = |name: &str, url: String| McpServer {
            name: name.into(),
            config: McpConfig {
                url,
                ..McpConfig::default()
            },
            path: PathBuf::new(),
            scope: Scope::User,
        };
        let project = meta.project();
        let tools = shared.catalog.tools.iter();
        let own = tools.filter(|(_, projects)| is_for(projects, project));
        let own = own.map(|(name, _)| server(name, format!("{base}/tool/{name}")));
        std::iter::once(server(HOST, format!("{base}/mcp")))
            .chain(own)
            .collect()
    }

    fn session(&self, key: &str) -> Option<String> {
        self.shared().keys.get(key).cloned()
    }
}

pub async fn serve(desk: Arc<Desk>) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    desk.tools.shared().port = listener.local_addr()?.port();
    let app = Router::new()
        .route("/{key}/mcp", post(own).get(nothing).delete(nothing))
        .route("/{key}/tool/{name}", any(tool))
        .route("/{key}/secret/{name}/{*rest}", any(secret))
        .with_state(desk);
    Ok(axum::serve(listener, app).await?)
}

impl Desk {
    pub fn fetch(self: &Arc<Self>, what: Fetch) -> Option<Coming> {
        let number = self.tools.number();
        let (tell, parts) = unbounded_channel();
        self.tools.shared().parts.insert(number, tell);
        if !self.tell_host(FromWorker::Fetch { number, what }) {
            self.tools.shared().parts.remove(&number);
            return None;
        }
        Some(Coming {
            desk: self.clone(),
            number,
            parts,
            ended: false,
        })
    }
}

pub struct Coming {
    desk: Arc<Desk>,
    number: u64,
    parts: UnboundedReceiver<Part>,
    ended: bool,
}

impl Coming {
    pub async fn next(&mut self) -> Option<Part> {
        let part = self.parts.recv().await;
        if matches!(part, Some(Part::Data(_))) {
            self.desk.tell_host(FromWorker::Taken(self.number));
        }
        self.ended = matches!(part, None | Some(Part::End(_)));
        part
    }
}

impl Drop for Coming {
    fn drop(&mut self) {
        if !self.ended {
            self.desk.tools.shared().parts.remove(&self.number);
            self.desk.tell_host(FromWorker::Leave(self.number));
        }
    }
}

async fn nothing() -> StatusCode {
    StatusCode::METHOD_NOT_ALLOWED
}

type Here = State<Arc<Desk>>;

async fn tool(
    State(desk): Here,
    Segments((key, name)): Segments<(String, String)>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    pass(
        &desk,
        &key,
        Target::Tool(name),
        &method,
        String::new(),
        &headers,
        &body,
    )
    .await
}

async fn secret(
    State(desk): Here,
    Segments((key, name, rest)): Segments<(String, String, String)>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let query = uri
        .query()
        .map(|query| format!("?{query}"))
        .unwrap_or_default();
    let path = format!("{rest}{query}");
    pass(
        &desk,
        &key,
        Target::Secret(name),
        &method,
        path,
        &headers,
        &body,
    )
    .await
}

async fn pass(
    desk: &Arc<Desk>,
    key: &str,
    target: Target,
    method: &Method,
    path: String,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    let Some(session) = desk.tools.session(key) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let passed = headers.iter();
    let passed = passed
        .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())));
    let what = Fetch {
        session,
        project: None,
        target,
        method: method.to_string(),
        path,
        headers: passed.collect(),
        body: STANDARD.encode(body),
    };
    let Some(mut parts) = desk.fetch(what) else {
        return (StatusCode::BAD_GATEWAY, "The host is not connected.").into_response();
    };
    let (status, told) = match parts.next().await {
        Some(Part::Head { status, headers }) => (status, headers),
        Some(Part::End(Some(error))) => return (StatusCode::BAD_GATEWAY, error).into_response(),
        _ => return (StatusCode::BAD_GATEWAY, "The host was lost.").into_response(),
    };
    let data = stream::unfold(parts, |mut parts| async move {
        let piece = match parts.next().await? {
            Part::Data(text) => STANDARD.decode(text).map_err(std::io::Error::other),
            Part::End(None) | Part::Head { .. } => return None,
            Part::End(Some(error)) => Err(std::io::Error::other(error)),
        };
        Some((piece, parts))
    });
    let mut answer = Response::new(Body::from_stream(data));
    *answer.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
    for (name, value) in told {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(&value),
        ) {
            answer.headers_mut().insert(name, value);
        }
    }
    answer
}

async fn own(
    State(desk): Here,
    Segments(key): Segments<String>,
    axum::Json(message): axum::Json<Value>,
) -> Response {
    let Some(session) = desk.tools.session(&key) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (id, params) = (message["id"].clone(), &message["params"]);
    if id.is_null() {
        return StatusCode::ACCEPTED.into_response();
    }
    let say = |result: Value| json!({ "jsonrpc": "2.0", "id": id, "result": result });
    match message["method"].as_str().unwrap_or_default() {
        "initialize" => axum::Json(say(json!({
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": HOST, "version": env!("CARGO_PKG_VERSION") },
            "instructions": "The user may be on another device, often a phone, and cannot open paths or \
                links to files on this machine. When they ask for a file, hand it over with the tool \
                `artifact`, if you have it. `@secret:NAME` in their message stands for a secret kept outside \
                the conversation: get it with the tool `secret`."
        })))
        .into_response(),
        "ping" => axum::Json(say(json!({}))).into_response(),
        "tools/list" => {
            axum::Json(say(json!({ "tools": offered(&desk, &session) }))).into_response()
        }
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default().to_owned();
            let (args, key) = (params["arguments"].clone(), key.clone());
            let work = async move {
                let done = call(&desk, &session, &key, &name, &args).await;
                let (text, failed) = match done {
                    Ok(text) => (text, false),
                    Err(error) => (format!("{error:#}"), true),
                };
                let result =
                    json!({ "content": [{ "type": "text", "text": text }], "isError": failed });
                json!({ "jsonrpc": "2.0", "id": id, "result": result })
            };
            // Programs give up on an answer whose beginning takes long, and this may wait for a person.
            let lines = stream::unfold(Some(Box::pin(work)), |work| async move {
                let mut work = work?;
                Some(tokio::select! {
                    answer = &mut work => (format!("event: message\ndata: {answer}\n\n"), None),
                    () = tokio::time::sleep(PING) => (": wait\n\n".to_owned(), Some(work)),
                })
            });
            let body = Body::from_stream(lines.map(Ok::<_, std::io::Error>));
            ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
        }
        _ => {
            let error = json!({ "code": -32601, "message": "not supported" });
            axum::Json(json!({ "jsonrpc": "2.0", "id": id, "error": error })).into_response()
        }
    }
}

fn offered(desk: &Desk, session: &str) -> Vec<Value> {
    let tool = |name: &str, about: String, properties: Value, required: &[&str]| {
        json!({ "name": name, "description": about, "inputSchema": {
            "type": "object", "properties": properties, "required": required
        }, "_meta": {
            // Claude Code looks for the others only when it thinks of them.
            "anthropic/alwaysLoad": true
        } })
    };
    let agents: Vec<String> = desk.installed();
    let mut tools = vec![
        tool(
            "agent",
            format!(
                "Gives work to another agent in a session of its own, which the user can open and follow. \
                 Installed agents: {}. “start” begins a session with a task that says everything the agent \
                 needs, and waits for its answer unless `wait` is false. “send” goes on in such a session, \
                 “read” gives its last answer and whether it still works, “stop” ends its turn, “list” \
                 names yours.",
                agents.join(", ")
            ),
            json!({
                "action": { "type": "string", "enum": ["start", "send", "read", "stop", "list"] },
                "task": { "type": "string", "description": "For start and send." },
                "agent": { "type": "string", "description": "For start; your own kind if left out." },
                "model": { "type": "string" },
                "worktree": { "type": "boolean", "description": "Work in a Git worktree of its own, not in your folder." },
                "wait": { "type": "boolean" },
                "session": { "type": "string", "description": "The id from start, for send, read and stop." }
            }),
            &["action"],
        ),
        tool(
            "show",
            "Shows the user a small page in the conversation: a chart, a diagram, a table or a sketch. \
             Self-contained HTML with inline CSS, SVG and scripts, nothing from the network. Follow \
             `prefers-color-scheme`, use a transparent background and set no fixed width."
                .into(),
            json!({
                "title": { "type": "string" },
                "html": { "type": "string" }
            }),
            &["title", "html"],
        ),
    ];
    let Some(meta) = desk.meta(session) else {
        return tools;
    };
    if !meta.side {
        tools.push(tool(
            "artifact",
            "Hands the user a finished file: a build, a report, an export, a picture. The user may be on \
             a phone and sees it in the conversation, opens it or downloads it. Use it for every file the \
             user asked for that does not belong in the repository. “put” hands over the file at `path`; \
             the same name replaces the older version, so keep the name. “delete” takes one away, “list” \
             names them. Pack a folder into one file first. HTML has to be self-contained."
                .into(),
            json!({
                "action": { "type": "string", "enum": ["put", "list", "delete"] },
                "path": { "type": "string", "description": "For put." },
                "name": { "type": "string", "description": "For delete, and for put if the user should see another name." }
            }),
            &["action"],
        ));
    }
    let shared = desk.tools.shared();
    let project = meta.project();
    let secrets = shared.catalog.secrets.iter();
    let secrets: Vec<String> = secrets
        .filter(|(_, known)| is_for(&known.projects, project))
        // The others are only for the servers of the user.
        .filter(|(_, known)| known.give || !known.sites.is_empty())
        .map(|(name, known)| match known.give {
            true => format!("{name} (the user is asked)"),
            false => format!("{name} (for {})", known.sites.join(", ")),
        })
        .collect();
    let there = match secrets.is_empty() {
        true => "There are none yet.".to_owned(),
        false => format!("There are: {}.", secrets.join("; ")),
    };
    tools.push(tool(
        "secret",
        format!(
            "Tokens and passwords that the user keeps here. {there} For one with sites this gives an \
             address on this computer to use in place of https://<site>, which adds the secret by itself. \
             Any other is only given if the user agrees. Ask for one that is missing with `site` for a \
             token of a web service, or without it for a value a program has to read. Never ask the user \
             to write a secret into the conversation. `@secret:NAME` in a message of the user stands \
             for the one with this name, kept here: ask for it by NAME, and never write the mention itself \
             into a file or a command."
        ),
        json!({
            "name": { "type": "string", "description": "Such as SENTRY_TOKEN." },
            "why": { "type": "string", "description": "What it is needed for, one sentence for the user." },
            "site": { "type": "string", "description": "Such as sentry.io." }
        }),
        &["name", "why"],
    ));
    let skills = shared.catalog.skills.iter();
    let skills: Vec<String> = skills
        .filter(|(_, skill)| is_for(&skill.projects, project))
        .map(|(name, skill)| format!("- {name}: {}", skill.about))
        .collect();
    if !skills.is_empty() {
        tools.push(tool(
            "skill",
            format!(
                "Instructions of the user for certain kinds of work. Read the one that fits before you \
                 begin:\n{}",
                skills.join("\n")
            ),
            json!({ "name": { "type": "string" } }),
            &["name"],
        ));
    }
    tools
}

async fn call(desk: &Desk, session: &str, key: &str, name: &str, args: &Value) -> Result<String> {
    let text = |key: &str| args[key].as_str().unwrap_or_default().trim().to_owned();
    match name {
        "show" => Ok("The user sees it.".into()),
        "skill" => {
            let project = desk.meta(session).context("The session is gone.")?;
            let shared = desk.tools.shared();
            let skill = shared.catalog.skills.get(&text("name"));
            let skill = skill.filter(|skill| is_for(&skill.projects, project.project()));
            Ok(skill.context("There is no such skill.")?.text.clone())
        }
        "secret" => {
            secret_for(
                desk,
                session,
                key,
                &text("name"),
                &text("why"),
                &text("site"),
            )
            .await
        }
        "agent" => agent(desk, session, args).await,
        "artifact" => artifact(desk, session, args).await,
        _ => bail!("There is no such tool."),
    }
}

async fn secret_for(
    desk: &Desk,
    session: &str,
    key: &str,
    name: &str,
    why: &str,
    site: &str,
) -> Result<String> {
    let good = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    ensure!(
        !name.is_empty() && name.chars().all(good),
        "This is not a name."
    );
    ensure!(
        ![name, why, site].iter().any(|text| desk.tools.hides(text)),
        "Do not write a secret into `name`, `why` or `site`."
    );
    let project = desk.meta(session).context("The session is gone.")?;
    let grant = (session.to_owned(), name.to_owned());
    let known = || {
        let shared = desk.tools.shared();
        let known = shared.catalog.secrets.get(name).cloned();
        known.filter(|known| is_for(&known.projects, project.project()))
    };
    if known().is_none() {
        let detail = json!({ "name": name, "site": site, "why": why });
        if !ask(
            desk,
            session,
            "secret-new",
            format!("The secret {name} is needed"),
            why,
            detail,
        )
        .await?
        {
            bail!("The user did not give {name}. Go on without it or say what is missing.");
        }
        // The host tells of it a moment after the client has saved it.
        for _ in 0..50 {
            if known().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    } else if known().is_some_and(|known| known.give)
        && !desk.tools.shared().granted.contains(&grant)
    {
        let detail = json!({ "name": name, "why": why });
        if !ask(
            desk,
            session,
            "secret-give",
            format!("Give the secret {name}?"),
            why,
            detail,
        )
        .await?
        {
            bail!("The user declined to give {name}. Ask before trying another way.");
        }
    }
    let known = known().with_context(|| format!("The user did not save {name}."))?;
    if !known.give {
        ensure!(
            !known.sites.is_empty(),
            "{name} is only for the servers of the user."
        );
        let port = desk.tools.shared().port;
        let all = known.sites.iter().map(|site| {
            format!("https://{site}/ → http://127.0.0.1:{port}/{key}/secret/{name}/{site}/")
        });
        return Ok(format!(
            "Use these addresses, without a token of your own. They work for this session only:\n{}",
            all.collect::<Vec<_>>().join("\n")
        ));
    }
    let value = reveal(desk, session, name).await?;
    desk.tools.shared().granted.insert(grant);
    Ok(value)
}

async fn reveal(desk: &Desk, session: &str, name: &str) -> Result<String> {
    let number = desk.tools.number();
    let (tell, value) = oneshot::channel();
    desk.tools.shared().values.insert(number, tell);
    let sent = desk.tell_host(FromWorker::Reveal {
        number,
        session: session.into(),
        name: name.into(),
    });
    ensure!(sent, "The host is not connected.");
    match value.await {
        Ok(Ok(value)) => {
            desk.tools.conceal(&value)?;
            Ok(value)
        }
        Ok(Err(error)) => bail!("{error}"),
        Err(_) => bail!("The connection to the host was lost."),
    }
}

async fn ask(
    desk: &Desk,
    session: &str,
    kind: &str,
    title: String,
    why: &str,
    detail: Value,
) -> Result<bool> {
    let id = format!("{ASKED}{}", uuid::Uuid::new_v4().simple());
    let (tell, answer) = oneshot::channel();
    desk.tools.shared().asked.insert(id.clone(), tell);
    let request = Request {
        id: id.clone(),
        item: None,
        title,
        reason: why.into(),
        kind: RequestKind::Other {
            subject: kind.into(),
            detail: detail.to_string(),
        },
        options: vec![],
    };
    // Also when the agent gives up on it, so that no card stays behind.
    let _lower = Lower(desk, session, &id);
    desk.order(What::Own(Own::Raise {
        session: session.into(),
        request,
    }))
    .await?;
    Ok(matches!(answer.await, Ok(event::Answer::Allow { .. })))
}

struct Lower<'a>(&'a Desk, &'a str, &'a str);

impl Drop for Lower<'_> {
    fn drop(&mut self) {
        self.0.tools.shared().asked.remove(self.2);
        self.0.send(What::Own(Own::Lower {
            session: self.1.into(),
            request: self.2.into(),
        }));
    }
}

async fn artifact(desk: &Desk, session: &str, args: &Value) -> Result<String> {
    let text = |key: &str| args[key].as_str().unwrap_or_default().trim().to_owned();
    let meta = desk.meta(session).context("The session is gone.")?;
    ensure!(!meta.side, "A side chat has no artifacts.");
    match text("action").as_str() {
        "put" => {
            let path = PathBuf::from(text("path"));
            ensure!(!path.as_os_str().is_empty(), "Say which file with `path`.");
            let place = path.display();
            let file = meta.cwd.join(&path);
            let about = tokio::fs::metadata(&file).await;
            let about = about.with_context(|| place.to_string())?;
            ensure!(
                !about.is_dir(),
                "{place} is a folder. Pack it into one file first."
            );
            // Others may never end.
            ensure!(about.is_file(), "{place} is not a file.");
            ensure!(
                about.len() <= MAX_UPLOAD,
                "{place} is too large. The limit is 1 GiB."
            );
            let own = path.file_name().unwrap_or_default().to_string_lossy();
            let name = match text("name") {
                name if name.is_empty() => own.into_owned(),
                name => name,
            };
            file_name(&name)?;
            ensure!(
                !desk.tools.hides(&name),
                "The name holds a secret. Choose another `name`."
            );
            let file = tokio::fs::File::open(&file).await;
            let file = file.with_context(|| place.to_string())?;
            desk.hand(Method::PUT, &[session, &name], Some(file))
                .await?;
            Ok(format!("The user sees {name}."))
        }
        "delete" => {
            let name = text("name");
            file_name(&name)?;
            desk.hand(Method::DELETE, &[session, &name], None).await?;
            Ok(format!("The user no longer sees {name}."))
        }
        "list" => {
            let all = desk.hand(Method::GET, &[session], None).await?;
            let all: Vec<Artifact> = serde_json::from_value(all)?;
            let all = all
                .iter()
                .map(|one| format!("{} ({} bytes)", one.name, one.size));
            let all: Vec<_> = all.collect();
            Ok(match all.is_empty() {
                true => "There are none yet.".into(),
                false => all.join("\n"),
            })
        }
        _ => bail!("`action` is put, list or delete."),
    }
}

async fn agent(desk: &Desk, session: &str, args: &Value) -> Result<String> {
    let text = |key: &str| args[key].as_str().unwrap_or_default().trim().to_owned();
    let own = |id: &str| {
        let meta = desk.meta(id);
        meta.filter(|meta| meta.parent.as_deref() == Some(session))
            .context("You have no such session. “list” names those you started.")
    };
    match text("action").as_str() {
        "start" => {
            let task = text("task");
            ensure!(!task.is_empty(), "Say what the task is.");
            ensure!(!desk.tools.hides(&task), "{}", HOLDS);
            let meta = desk.meta(session).context("The session is gone.")?;
            ensure!(
                meta.parent.is_none() || meta.side,
                "You were started by another agent and cannot start more. Do the work yourself."
            );
            let agent = match text("agent") {
                agent if agent.is_empty() => meta.agent.clone(),
                agent => agent,
            };
            let installed = desk.installed();
            ensure!(
                installed.contains(&agent),
                "{agent} is not installed. There are: {}.",
                installed.join(", ")
            );
            // Otherwise it would work with fewer questions than its parent.
            if matches!(meta.mode, Mode::Ask | Mode::Plan) {
                let setup = desk.agents().iter().find(|known| known.id == agent);
                let backend = setup.context("This agent is not known here.")?.backend;
                ensure!(
                    supported_modes(backend).contains(&meta.mode),
                    "{agent} cannot work in the mode of this session."
                );
            }
            let model = Some(text("model")).filter(|model| !model.is_empty());
            let own_model = meta.model.clone().filter(|_| agent == meta.agent);
            let new = NewSession {
                dir: meta.cwd.clone(),
                extra: meta.folders().into_iter().skip(1).collect(),
                model: model.or(own_model),
                mode: meta.mode,
                parent: Some(session.into()),
                place: match args["worktree"] == true {
                    true => Place::NewWorktree,
                    false => Place::Local,
                },
                agent,
                ..NewSession::default()
            };
            let prompt = Prompt::from(task.as_str());
            let id = desk
                .order(What::Ask(Ask::Create(Box::new(new), prompt)))
                .await?;
            answer_of(desk, &id, args).await
        }
        "send" => {
            let id = text("session");
            let (helper, meta) = (own(&id)?, desk.meta(session));
            let meta = meta.context("The session is gone.")?;
            ensure!(
                !matches!(meta.mode, Mode::Ask | Mode::Plan) || helper.mode == meta.mode,
                "{} cannot work in the mode of this session.",
                helper.agent
            );
            let prompt = Prompt::from(text("task").as_str());
            ensure!(!prompt.is_empty(), "Say what to send.");
            ensure!(!desk.tools.hides(&prompt.text), "{}", HOLDS);
            let submit = Do::Submit {
                prompt,
                when: When::Next,
                terminal: None,
            };
            desk.order(What::Ask(Ask::To(id.clone(), submit))).await?;
            answer_of(desk, &id, args).await
        }
        "read" => {
            let id = text("session");
            own(&id)?;
            Ok(desk.last_answer(&id))
        }
        "stop" => {
            let id = text("session");
            own(&id)?;
            desk.order(What::Ask(Ask::To(id, Do::StopAll))).await?;
            Ok("It was told to stop.".into())
        }
        "list" => {
            let all = desk.metas().into_iter();
            let all = all.filter(|meta| meta.parent.as_deref() == Some(session));
            let all: Vec<String> = all
                .map(|meta| {
                    let state = if meta.in_turn { "works" } else { "done" };
                    format!("{} {} {state}: {}", meta.id, meta.agent, meta.title)
                })
                .collect();
            Ok(match all.is_empty() {
                true => "You have started none.".into(),
                false => all.join("\n"),
            })
        }
        _ => bail!("`action` is start, send, read, stop or list."),
    }
}

async fn answer_of(desk: &Desk, id: &str, args: &Value) -> Result<String> {
    if args["wait"] == false {
        return Ok(format!(
            "It works in session {id}. “read” gives its answer later."
        ));
    }
    let done = tokio::time::timeout(LONGEST, desk.turn_ends(id)).await;
    let answer = desk.last_answer(id);
    Ok(match done {
        Ok(()) => format!("Session {id}:\n\n{answer}"),
        Err(_) => format!("Session {id} still works. Ask again with “read”.\n\n{answer}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use debil_core::event::{Body, Item};

    #[test]
    fn a_given_secret_is_covered_wherever_it_stands() {
        let dir = tempfile::tempdir().unwrap();
        let tools = Tools::open(dir.path().join("given.json")).unwrap();
        let event = |text: &str| {
            let text = text.into();
            Event::Item(Item::new("a", None, Body::Assistant { text }))
        };
        let hide = |event: Event| tools.hide("s", vec![event]).remove(0);
        let said = event("DB=p\"ss wörd and p\"ss wörd");
        assert_eq!(hide(said.clone()), said);
        tools.conceal(" p\"ss wörd\n").unwrap();
        assert_eq!(hide(said), event("DB=•••• and ••••"));
        assert_eq!(hide(event("nothing")), event("nothing"));
    }

    #[test]
    fn a_secret_in_pieces_is_covered() {
        let dir = tempfile::tempdir().unwrap();
        let tools = Tools::open(dir.path().join("given.json")).unwrap();
        tools.conceal("pässword-1").unwrap();
        let said = |pieces: &[(&str, &str)]| {
            let pieces = pieces.iter().map(|(id, text)| Event::Delta {
                id: (*id).into(),
                channel: Channel::Assistant,
                text: (*text).into(),
            });
            let end = Event::TurnEnded {
                end: event::TurnEnd::Completed,
            };
            let mut text = HashMap::<String, String>::new();
            for event in pieces.chain([end]) {
                for event in tools.hide("s", vec![event]) {
                    if let Event::Delta { id, text: more, .. } = event {
                        *text.entry(id).or_default() += &more;
                    }
                }
                assert!(text.values().all(|text| !text.contains("pä")), "{text:?}");
            }
            text
        };
        let all = said(&[("a", "it is p"), ("b", "p"), ("a", "ässwo"), ("a", "rd-1!")]);
        assert_eq!(all["a"], "it is ••••!");
        assert_eq!(all["b"], "p");
        assert_eq!(said(&[("a", "a cap")])["a"], "a cap");
        tools.conceal("pässword-1-more").unwrap();
        let all = said(&[
            ("a", "pässword-1"),
            ("a", "-more"),
            ("b", "pässword-1"),
            ("b", "-m"),
        ]);
        assert_eq!(all["a"], "••••");
        assert_eq!(all["b"], "••••-m");
    }

    #[test]
    fn what_was_given_is_covered_after_a_start() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("given.json");
        let tools = Tools::open(file.clone()).unwrap();
        assert!(tools.conceal("abc").is_err());
        for value in ["first-1", "first-1-and-more", "done"] {
            tools.conceal(value).unwrap();
        }
        let tool = |status: &str, output: &str| {
            let tool = json!({ "name": "Bash", "status": status, "output": output });
            let tool = serde_json::from_value(tool).unwrap();
            Event::Item(Item::new("a", None, Body::Tool(tool)))
        };
        let mode = file.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let again = Tools::open(file.clone()).unwrap();
        let said = tool("done", "first-1-and-more first-1 done");
        assert_eq!(
            again.hide("s", vec![said]),
            [tool("done", "•••• •••• ••••")]
        );
        assert!(again.hides("it is first-1"));
        for event in [
            Event::Snapshot {
                dir: "/work/done".into(),
                tree: "first-1".into(),
            },
            Event::RequestClosed {
                id: "first-1".into(),
            },
        ] {
            assert_eq!(again.hide("s", vec![event.clone()]), [event]);
        }
        std::fs::write(&file, r#"["", "first-1"]"#).unwrap();
        let odd = Tools::open(file.clone()).unwrap();
        let said = |text: &str| Event::Delta {
            id: "a".into(),
            channel: Channel::Assistant,
            text: text.into(),
        };
        assert_eq!(odd.hide("s", vec![said("a first-1.")]), [said("a ••••.")]);
        std::fs::write(&file, "[").unwrap();
        assert!(Tools::open(file).is_err());
    }
}
