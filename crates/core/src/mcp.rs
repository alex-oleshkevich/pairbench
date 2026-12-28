//! MCP servers, so our own agent loop can use their tools. The protocol itself is the work of
//! `rmcp`, the official SDK.

use crate::customize::{McpConfig, McpServer};
use crate::oauth::{self, Logins};
use crate::process::{GroupGuard, Launch, command, not_started};
use anyhow::{Context as _, Result, anyhow, bail};
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderName, HeaderValue};
use rmcp::model::{
    CallToolRequestParams, ClientCapabilities, ClientConfig, ContentBlock, ElicitRequestParams,
    ElicitResult, ElicitationAction, ElicitationCapability, GetPromptRequestParams, Implementation,
    Prompt, ProtocolVersion, ResourceContents,
};
use rmcp::service::{
    ClientInitializeError, ClientLifecycleMode, ClientServiceExt as _, RequestContext,
    RunningService, RxJsonRpcMessage, TxJsonRpcMessage,
};
use rmcp::transport::sink_stream::SinkStreamTransport;
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransportConfig, StreamableHttpError,
};
use rmcp::transport::{StreamableHttpClientTransport, TokioChildProcess};
use rmcp::{ClientHandler, ErrorData, RoleClient};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncReadExt as _;
use tokio::sync::{mpsc::UnboundedSender, oneshot};

const START: Duration = Duration::from_secs(60);
const CALL: Duration = Duration::from_secs(300);
/// A server that repeats its cursor forever must not hang the session.
const PAGES: usize = 50;
const SIGN_IN: &str =
    "the server wants you to sign in. Open Customize, then MCPs, and sign in there";

/// Something a server wants to know from a person while a tool runs.
pub struct Ask {
    /// Of `elicitation/create`.
    pub params: Value,
    pub reply: oneshot::Sender<Value>,
}

/// Answers what a server asks.
#[derive(Default)]
struct Person {
    /// One for each tool call that is on. Nothing is asked outside of one.
    asks: Mutex<Vec<UnboundedSender<Ask>>>,
    /// Questions that wait for an answer.
    open: AtomicUsize,
}

/// A call whose questions reach the person. It may be dropped halfway.
struct Asking<'a>(&'a Person, &'a UnboundedSender<Ask>);

impl<'a> Asking<'a> {
    fn new(person: &'a Person, asks: &'a UnboundedSender<Ask>) -> Self {
        person.asks.lock().expect("not poisoned").push(asks.clone());
        Self(person, asks)
    }
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        let mut all = self.0.asks.lock().expect("not poisoned");
        if let Some(own) = all.iter().position(|other| other.same_channel(self.1)) {
            all.remove(own);
        }
    }
}

#[derive(Clone, Default)]
struct Handler(Arc<Person>);

impl ClientHandler for Handler {
    async fn create_elicitation(
        &self,
        request: ElicitRequestParams,
        _: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        // Servers do not say which call a question belongs to.
        let asks = self.0.asks.lock().expect("not poisoned").iter().rfind(|asks| !asks.is_closed()).cloned();
        let Some(asks) = asks else {
            return Ok(ElicitResult::new(ElicitationAction::Decline));
        };
        let wrong = |e: serde_json::Error| ErrorData::internal_error(e.to_string(), None);
        let params = serde_json::to_value(request).map_err(wrong)?;
        let (reply, answer) = oneshot::channel();
        self.0.open.fetch_add(1, Ordering::SeqCst);
        let _ = asks.send(Ask { params, reply });
        let answer = answer.await;
        self.0.open.fetch_sub(1, Ordering::SeqCst);
        match answer {
            Ok(answer) => serde_json::from_value(answer).map_err(wrong),
            Err(_) => Ok(ElicitResult::new(ElicitationAction::Cancel)),
        }
    }

    fn get_info(&self) -> ClientConfig {
        let mut can = ClientCapabilities::default();
        let forms = ElicitationCapability::new().with_form(Default::default());
        can.elicitation = Some(forms.with_url(Default::default()));
        ClientConfig::new(can, Implementation::new("debil", env!("CARGO_PKG_VERSION")))
    }
}

/// What a tool gave back.
#[derive(Debug, PartialEq)]
pub struct Answer {
    /// An error report if it is not good.
    pub text: String,
    pub good: bool,
    /// As `data:` addresses.
    pub pictures: Vec<String>,
}

/// The last words of a local server on its error output.
type Said = Arc<Mutex<Vec<u8>>>;

pub struct Client {
    pub name: String,
    /// As the server describes them: name, description, inputSchema.
    pub tools: Vec<Value>,
    pub prompts: Vec<Prompt>,
    said: Said,
    service: RunningService<RoleClient, Handler>,
    person: Arc<Person>,
    /// Kills what is left of a local server.
    _guard: GroupGuard,
}

/// Config files need not hold secrets: `${NAME}` and `${env:NAME}` stand for a variable,
/// `${NAME:-text}` for one that may be missing, and `${file:/path}` for what is in a file.
pub fn expand(text: &str) -> Result<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("${") {
        out.push_str(before);
        let Some((inner, tail)) = after.split_once('}') else {
            out.push_str("${");
            rest = after;
            continue;
        };
        rest = tail;
        if let Some(path) = inner.strip_prefix("file:") {
            let file = match path.strip_prefix("~/") {
                Some(path) => crate::config::home().join(path),
                None => PathBuf::from(path),
            };
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("the file {path} it needs could not be read"))?;
            out.push_str(text.trim_end());
            continue;
        }
        let name = inner.strip_prefix("env:").unwrap_or(inner);
        let (name, other) = match name.split_once(":-") {
            Some((name, other)) => (name, Some(other)),
            None => (name, None),
        };
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if name.is_empty() || !name.chars().all(word) {
            // Something for a shell, perhaps.
            out.push_str(&format!("${{{inner}}}"));
            continue;
        }
        match (std::env::var(name).ok().filter(|v| !v.is_empty()), other) {
            (Some(value), _) => out.push_str(&value),
            (None, Some(other)) => out.push_str(other),
            (None, None) => bail!("the variable {name} it needs is not set"),
        }
    }
    Ok(out + rest)
}

impl McpConfig {
    /// With all variables filled in, for a session in `cwd`.
    pub fn ready(&self, cwd: &Path) -> Result<Self> {
        let mut config = self.clone();
        let oauth = &mut config.oauth;
        let texts = [
            &mut config.command,
            &mut config.url,
            &mut oauth.client_id,
            &mut oauth.client_secret,
        ];
        let texts = texts.into_iter().chain(&mut config.args);
        let texts = texts.chain(config.env.values_mut());
        let texts = texts.chain(config.headers.values_mut());
        for text in texts.chain(&mut oauth.resource) {
            *text = expand(text)?;
        }
        config.cwd = match &config.cwd {
            Some(dir) => Some(cwd.join(expand(&dir.to_string_lossy())?)),
            None => None,
        };
        // `tools/server` is meant from the folder, also for agents that start elsewhere.
        let command = Path::new(&config.command);
        if command.components().count() > 1 && !config.command.starts_with("~/") {
            let path = config.cwd.as_deref().unwrap_or(cwd);
            let path = path.join(command.strip_prefix(".").unwrap_or(command));
            config.command = path.display().to_string();
        }
        Ok(config)
    }

    /// The command and its arguments, for agents that cannot be told where to start it.
    pub fn command_line(&self) -> (String, Vec<String>) {
        let Some(dir) = self.cwd.as_ref().filter(|_| cfg!(unix)) else {
            return (self.command.clone(), self.args.clone());
        };
        let script = "cd \"$0\" && exec \"$@\"";
        let mut args = vec!["-c".into(), script.into(), dir.display().to_string()];
        args.push(self.command.clone());
        args.extend(self.args.iter().cloned());
        ("sh".into(), args)
    }
}

/// A server that answered, but not to the usual greeting.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Refused(String);

/// A server that has nothing at this address for the usual protocol.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Old(String);

/// Servers of the old SSE kind only take a GET at their address.
fn is_old(error: &(dyn std::error::Error + 'static)) -> bool {
    match error.downcast_ref::<StreamableHttpError<reqwest::Error>>() {
        Some(StreamableHttpError::UnexpectedServerResponse(text)) => ["400", "404", "405"]
            .iter()
            .any(|status| text.starts_with(&format!("HTTP {status}"))),
        _ => false,
    }
}

/// The protocol before 2025: answers come in one long stream, which begins with the address
/// that messages go to.
async fn old_transport(
    config: &McpConfig,
    headers: HashMap<HeaderName, HeaderValue>,
    logins: &Arc<Logins>,
) -> Result<impl rmcp::transport::Transport<RoleClient, Error = reqwest::Error> + 'static> {
    use futures::StreamExt as _;
    let mut headers: reqwest::header::HeaderMap = headers.into_iter().collect();
    if let Some(login) = logins
        .header(&config.url)
        .filter(|_| !headers.contains_key(AUTHORIZATION))
    {
        headers.insert(AUTHORIZATION, login.parse()?);
    }
    let http = oauth::http()?;
    let base = reqwest::Url::parse(&config.url)?;
    let asked = http.get(base.clone()).headers(headers.clone());
    let answer = asked.header(ACCEPT, "text/event-stream").send().await?;
    if answer.status() == reqwest::StatusCode::UNAUTHORIZED {
        bail!(SIGN_IN);
    }
    let bytes = answer.error_for_status()?.bytes_stream();
    let mut events = sse_stream::SseStream::from_bytes_stream(bytes).boxed();
    let address = loop {
        let event = events.next().await;
        let event = event.context("the server does not speak MCP over SSE")??;
        if event.event.as_deref() == Some("endpoint") {
            break base.join(event.data.unwrap_or_default().trim())?;
        }
    };
    if address.origin() != base.origin() {
        bail!("the server wants messages sent to another place, {address}");
    }
    let stream = events.filter_map(async |event| {
        let text = event.ok()?.data?;
        let message = serde_json::from_str::<RxJsonRpcMessage<RoleClient>>(&text);
        message.inspect_err(|e| log::warn!("MCP message: {e}")).ok()
    });
    let sink = futures::sink::unfold((), move |(), message: TxJsonRpcMessage<RoleClient>| {
        let request = http.post(address.clone()).headers(headers.clone());
        async move {
            request.json(&message).send().await?.error_for_status()?;
            Ok::<_, reqwest::Error>(())
        }
    });
    Ok(SinkStreamTransport::new(Box::pin(sink), stream.boxed()))
}

impl Client {
    pub async fn connect(server: &McpServer, cwd: &Path, logins: &Arc<Logins>) -> Result<Self> {
        let mut server = server.clone();
        server.config = server.config.ready(cwd)?;
        let open = async |server: &McpServer, mode| match server.config.url.is_empty() {
            true => Self::start(server, cwd, mode).await,
            false => Self::reach(server, logins, mode).await,
        };
        let started = tokio::time::timeout(START, async {
            match open(&server, ClientLifecycleMode::Initialize).await {
                // Since 2026-07-28 there is no greeting, and a server may know nothing older.
                Err(first) if first.is::<Refused>() => {
                    let preferred_versions = vec![ProtocolVersion::V_2026_07_28];
                    let new = ClientLifecycleMode::Discover { preferred_versions };
                    open(&server, new).await.map_err(|_| first)
                }
                Err(first) if first.is::<Old>() => {
                    server.config.sse = true;
                    let old = open(&server, ClientLifecycleMode::Initialize).await;
                    old.map_err(|error| {
                        anyhow!("{first}. As a server of the old SSE kind: {error:#}")
                    })
                }
                done => done,
            }
        });
        started.await.map_err(|_| late(START))?
    }

    /// Starts a server on this computer.
    async fn start(server: &McpServer, cwd: &Path, mode: ClientLifecycleMode) -> Result<Self> {
        let config = &server.config;
        let launch = Launch {
            program: config.command.clone(),
            args: config.args.clone(),
            env: config.env.clone().into_iter().collect(),
            cwd: config.cwd.clone().unwrap_or_else(|| cwd.into()),
        };
        let (process, errors) = TokioChildProcess::builder(command(&launch))
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| not_started(&launch, error))?;
        let guard = GroupGuard(process.id());
        let said = Said::default();
        if let Some(mut errors) = errors {
            let said = said.clone();
            tokio::spawn(async move {
                let mut part = [0; 4096];
                while let Ok(count @ 1..) = errors.read(&mut part).await {
                    let mut said = said.lock().expect("not poisoned");
                    said.extend_from_slice(&part[..count]);
                    let extra = said.len().saturating_sub(4000);
                    said.drain(..extra);
                }
            });
        }
        let handler = Handler::default();
        let person = handler.0.clone();
        let service = match handler.serve_with_lifecycle(process, mode).await {
            Ok(service) => service,
            Err(error) => {
                // Its last words may still be on their way.
                tokio::time::sleep(Duration::from_millis(100)).await;
                let said = said.lock().expect("not poisoned");
                let said = crate::process::strip_ansi(&String::from_utf8_lossy(&said));
                if matches!(error, ClientInitializeError::JsonRpcError(_)) {
                    bail!(Refused(format!("{error}\n{}", said.trim()).trim_end().to_owned()));
                }
                // Its own words say more than that the pipe is broken.
                match said.trim() {
                    "" => bail!("{error}"),
                    said => bail!("{said}"),
                }
            }
        };
        Self::ready(server, service, person, guard, said).await
    }

    /// Connects to a server that runs already.
    async fn reach(
        server: &McpServer,
        logins: &Arc<Logins>,
        mode: ClientLifecycleMode,
    ) -> Result<Self> {
        let config = &server.config;
        let mut headers = HashMap::new();
        for (name, value) in &config.headers {
            headers.insert(name.parse::<HeaderName>()?, value.parse::<HeaderValue>()?);
        }
        // What is in the config counts more than what a person signed in with.
        let own = headers.contains_key(&AUTHORIZATION);
        let handler = Handler::default();
        let person = handler.0.clone();
        if config.sse {
            let transport = old_transport(config, headers, logins).await?;
            let service = handler.serve_with_lifecycle(transport, mode).await?;
            let (guard, said) = (GroupGuard(None), Said::default());
            return Self::ready(server, service, person, guard, said).await;
        }
        let about = StreamableHttpClientTransportConfig::with_uri(config.url.as_str())
            .custom_headers(headers);
        let service = if own {
            let transport = StreamableHttpClientTransport::with_client(oauth::http()?, about);
            handler.serve_with_lifecycle(transport, mode).await
        } else {
            let http = oauth::signed(logins, &config.url, &config.oauth).await?;
            let transport = StreamableHttpClientTransport::with_client(http, about);
            handler.serve_with_lifecycle(transport, mode).await
        };
        let service = service.map_err(|error| {
            if error.is_authorization_required() {
                return anyhow!(SIGN_IN);
            }
            match error {
                ClientInitializeError::TransportError { error, .. } if is_old(&*error.error) => {
                    anyhow!(Old(error.to_string()))
                }
                ClientInitializeError::TransportError { error, .. } => anyhow!(error),
                error @ ClientInitializeError::JsonRpcError(_) => {
                    anyhow!(Refused(error.to_string()))
                }
                error => anyhow!(error),
            }
        })?;
        Self::ready(server, service, person, GroupGuard(None), Said::default()).await
    }

    async fn ready(
        server: &McpServer,
        service: RunningService<RoleClient, Handler>,
        person: Arc<Person>,
        guard: GroupGuard,
        said: Said,
    ) -> Result<Self> {
        let tools = service.list_all_tools_with_max_pages(PAGES).await?;
        let off = &server.config.disabled_tools;
        let tools = tools
            .items
            .iter()
            .filter(|t| !off.iter().any(|name| *name == t.name));
        let tools = tools.map(serde_json::to_value);
        let info = service.peer_info();
        let prompts = match info.is_some_and(|info| info.capabilities.prompts.is_some()) {
            true => service.list_all_prompts_with_max_pages(PAGES).await?.items,
            false => vec![],
        };
        Ok(Self {
            name: server.name.clone(),
            tools: tools.collect::<Result<_, _>>()?,
            prompts,
            said,
            service,
            person,
            _guard: guard,
        })
    }

    pub fn log(&self) -> String {
        let said = self.said.lock().expect("not poisoned");
        crate::process::strip_ansi(&String::from_utf8_lossy(&said))
    }

    /// Asks for a prompt. The words go to its arguments in order, the last one gets the rest.
    pub async fn prompt(&self, prompt: &Prompt, words: &str) -> Result<String> {
        let wanted = prompt.arguments.as_deref().unwrap_or_default();
        let mut rest = words.trim();
        let mut arguments = serde_json::Map::new();
        for (n, argument) in wanted.iter().enumerate() {
            let last = n + 1 == wanted.len();
            let (word, after) = match rest.split_once(char::is_whitespace).filter(|_| !last) {
                Some((word, after)) => (word, after.trim_start()),
                None => (rest, ""),
            };
            rest = after;
            if !word.is_empty() {
                arguments.insert(argument.name.clone(), word.into());
            } else if argument.required == Some(true) {
                bail!("it needs a value for “{}” after its name", argument.name);
            }
        }
        let params = GetPromptRequestParams::new(prompt.name.clone()).with_arguments(arguments);
        let work = tokio::time::timeout(START, self.service.get_prompt(params));
        let result = work.await.map_err(|_| late(START))??;
        let texts = result
            .messages
            .iter()
            .map(|message| match &message.content {
                ContentBlock::Text(part) => part.text.clone(),
                ContentBlock::Resource(part) => match &part.resource {
                    ResourceContents::TextResourceContents { text, .. } => text.clone(),
                    _ => "[file not shown]".into(),
                },
                _ => "[not text]".into(),
            });
        Ok(texts.collect::<Vec<_>>().join("\n\n"))
    }

    /// Whether it ended or cannot be reached any more.
    pub fn is_gone(&self) -> bool {
        self.service.is_closed() || self.service.peer().is_transport_closed()
    }

    pub async fn stop(self: Arc<Self>) {
        if let Some(client) = Arc::into_inner(self) {
            let _ = client.service.cancel().await;
        }
    }

    /// Calls a tool.
    pub async fn tool(
        &self,
        name: &str,
        arguments: Value,
        asks: &UnboundedSender<Ask>,
    ) -> Result<Answer> {
        let mut params = CallToolRequestParams::new(name.to_owned());
        if let Value::Object(arguments) = arguments {
            params = params.with_arguments(arguments);
        }
        let asking = Asking::new(&self.person, asks);
        let work = self.service.call_tool(params);
        let result = patient(work, &self.person.open).await;
        drop(asking);
        let result = result??;
        let mut pictures = Vec::new();
        let mut text: Vec<String> = result
            .content
            .iter()
            .map(|part| match part {
                ContentBlock::Text(part) => part.text.clone(),
                ContentBlock::Resource(part) => match &part.resource {
                    ResourceContents::TextResourceContents { text, .. } => text.clone(),
                    _ => "[file not shown]".into(),
                },
                ContentBlock::ResourceLink(link) => link.uri.clone(),
                ContentBlock::Image(part) => {
                    pictures.push(format!("data:{};base64,{}", part.mime_type, part.data));
                    "[the picture follows]".into()
                }
                _ => "[audio, which cannot be passed on]".into(),
            })
            .collect();
        if let Some(value) = result.structured_content.filter(|_| text.is_empty()) {
            text.push(value.to_string());
        }
        Ok(Answer {
            text: text.join("\n"),
            good: result.is_error != Some(true),
            pictures,
        })
    }
}

/// A server from the public registry.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub name: String,
    pub about: String,
    /// Its address, or its command with the variables it needs in front.
    pub line: String,
    /// What a person has to add to its config by hand.
    pub needs: Vec<String>,
}

/// Looks for servers in the registry of the MCP project.
pub async fn search(words: &str) -> Result<Vec<Listed>> {
    let asked = oauth::http()?
        .get("https://registry.modelcontextprotocol.io/v0.1/servers")
        .query(&[("search", words), ("version", "latest"), ("limit", "50")])
        .timeout(Duration::from_secs(20));
    let answer = asked.send().await?.error_for_status()?;
    let answer: Value = answer.json().await?;
    let servers = answer["servers"].as_array();
    let servers = servers.context("the registry gave no list of servers")?;
    Ok(servers
        .iter()
        .filter_map(|s| listed(&s["server"]))
        .collect())
}

fn listed(server: &Value) -> Option<Listed> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let named = |values: Vec<Value>| -> Vec<String> {
        let needed = values.iter().filter(|v| v["isRequired"] == true);
        needed.map(|v| text(&v["name"])).collect()
    };
    let (mut line, mut needs) = (String::new(), Vec::new());
    if let Some(remote) = list(&server["remotes"]).first() {
        line = text(&remote["url"]);
        needs = named(list(&remote["headers"]));
    } else {
        let packages = list(&server["packages"]);
        let (package, start) = packages.iter().find_map(|package| {
            let (id, version) = (text(&package["identifier"]), text(&package["version"]));
            let pinned = match version.is_empty() {
                true => id.clone(),
                false => format!("{id}@{version}"),
            };
            let start: Vec<String> = match package["registryType"].as_str()? {
                "npm" => vec!["npx".into(), "-y".into(), pinned],
                "pypi" => vec!["uvx".into(), pinned],
                "oci" => {
                    let mut words = vec!["docker".into(), "run".into(), "-i".into(), "--rm".into()];
                    for name in named(list(&package["environmentVariables"])) {
                        words.extend(["-e".into(), name]);
                    }
                    words.push(id);
                    words
                }
                _ => return None,
            };
            (package["transport"]["type"] == "stdio").then_some((package, start))
        })?;
        for name in named(list(&package["environmentVariables"])) {
            line.push_str(&format!("{name}= "));
        }
        let mut words = start;
        for argument in list(&package["packageArguments"]) {
            let known = [&argument["value"], &argument["default"]];
            let known = known.into_iter().find_map(Value::as_str);
            if known.is_none() && argument["isRequired"] != true {
                continue;
            }
            if argument["type"] == "named" {
                words.push(text(&argument["name"]));
            }
            let hint = argument["valueHint"].as_str().unwrap_or("value");
            words.push(known.map_or_else(|| format!("<{hint}>"), String::from));
        }
        line.push_str(&shlex::try_join(words.iter().map(String::as_str)).ok()?);
    }
    (!line.is_empty()).then(|| Listed {
        name: text(&server["name"]),
        about: text(&server["description"]),
        line,
        needs,
    })
}

/// Waits for a server, but not while the server itself waits for a person.
async fn patient<T>(work: impl Future<Output = T>, open: &AtomicUsize) -> Result<T> {
    tokio::pin!(work);
    let step = Duration::from_secs(1);
    let mut waited = Duration::ZERO;
    loop {
        if let Ok(result) = tokio::time::timeout(step, &mut work).await {
            return Ok(result);
        }
        if open.load(Ordering::SeqCst) == 0 {
            waited += step;
        }
        if waited >= CALL {
            return Err(late(CALL));
        }
    }
}

fn late(timeout: Duration) -> anyhow::Error {
    anyhow!("no answer after {} s", timeout.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::customize::Scope;
    use serde_json::json;

    #[test]
    fn variables_are_filled_in() {
        // SAFETY: no other test reads this variable.
        unsafe { std::env::set_var("DEBIL_TEST_MCP", "secret") };
        assert_eq!(
            expand("a ${DEBIL_TEST_MCP}${env:DEBIL_TEST_MCP} ${x").unwrap(),
            "a secretsecret ${x"
        );
        assert_eq!(expand("${NOT_SET_9:-b} ${a%b}").unwrap(), "b ${a%b}");
        let error = expand("Bearer ${NOT_SET_9}").unwrap_err().to_string();
        assert!(error.contains("NOT_SET_9"), "{error}");

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("key");
        std::fs::write(&file, "k3y\n").unwrap();
        let config = McpConfig {
            url: "https://${env:DEBIL_TEST_MCP}/mcp".into(),
            headers: [("A".into(), format!("Bearer ${{file:{}}}", file.display()))].into(),
            ..McpConfig::default()
        };
        let config = config.ready(dir.path()).unwrap();
        assert_eq!(config.url, "https://secret/mcp");
        assert_eq!(config.headers["A"], "Bearer k3y");
        let config = McpConfig {
            command: "tools/server".into(),
            ..McpConfig::default()
        };
        let config = config.ready(Path::new("/work")).unwrap();
        assert_eq!(config.command, "/work/tools/server");
    }

    #[test]
    fn servers_of_the_registry_become_a_line() {
        let package = |more: Value| {
            let mut package = json!({ "registryType": "npm", "identifier": "@a/files", "version": "1.2",
                "transport": { "type": "stdio" } });
            package
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            listed(&json!({ "name": "io.a/files", "description": "Files", "packages": [package] }))
        };
        let found = package(json!({
            "environmentVariables": [{ "name": "KEY", "isRequired": true }, { "name": "MORE" }],
            "packageArguments": [
                { "type": "named", "name": "--mode", "value": "read only" },
                { "type": "named", "name": "--more" },
                { "type": "positional", "valueHint": "folder", "isRequired": true }
            ]
        }));
        let line = "KEY= npx -y @a/files@1.2 --mode 'read only' '<folder>'";
        assert_eq!(found.unwrap().line, line);
        let image = json!({ "registryType": "oci", "version": "", "identifier": "ghcr.io/a/b:1",
            "environmentVariables": [{ "name": "KEY", "isRequired": true }] });
        let line = "KEY= docker run -i --rm -e KEY ghcr.io/a/b:1";
        assert_eq!(package(image).unwrap().line, line);
        assert_eq!(package(json!({ "registryType": "mcpb" })), None);
        let remote = json!({ "name": "r", "remotes": [{ "type": "streamable-http", "url": "https://r/mcp",
            "headers": [{ "name": "X-Key", "isRequired": true }] }] });
        let remote = listed(&remote).unwrap();
        assert_eq!(
            (&*remote.line, &*remote.needs),
            ("https://r/mcp", &["X-Key".to_owned()][..])
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn talks_to_a_server() {
        // Just enough of a server, in the shell every Unix has.
        let script = r#"
            while read -r line; do
              id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
              case "$line" in
                *'"initialize"'*) echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{\"tools\":{}},\"serverInfo\":{\"name\":\"math\",\"version\":\"1\"}}}";;
                *'tools/list'*) echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{\"tools\":[{\"name\":\"add\",\"inputSchema\":{\"type\":\"object\"}}]}}";;
                *'tools/call'*) echo '{"jsonrpc":"2.0","id":99,"method":"ping"}'; read -r pong;
                  echo '{"jsonrpc":"2.0","id":98,"method":"elicitation/create","params":{"message":"Sure?","requestedSchema":{"type":"object","properties":{}}}}'; read -r said;
                  text=$(printf '%s' "$said" | sed -n 's/.*"action":"\([a-z]*\)".*/\1/p')
                  echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"$text\"}]}}";;
              esac
            done"#;
        let server = McpServer {
            name: "math".into(),
            config: McpConfig {
                command: "sh".into(),
                args: vec!["-c".into(), script.into()],
                ..McpConfig::default()
            },
            path: "/".into(),
            scope: Scope::User,
        };
        let client = Client::connect(&server, Path::new("/"), &Logins::new().0)
            .await
            .unwrap();
        assert_eq!(client.tools[0]["name"], "add");
        let (asks, mut asked) = tokio::sync::mpsc::unbounded_channel();
        let (answer, _) = tokio::join!(
            client.tool("add", json!({ "a": 1, "b": 2 }), &asks),
            async {
                let ask: Ask = asked.recv().await.unwrap();
                assert_eq!(ask.params["message"], "Sure?");
                ask.reply.send(json!({ "action": "accept" })).unwrap();
            }
        );
        let answer = answer.unwrap();
        assert_eq!((answer.text.as_str(), answer.good), ("accept", true));
        Arc::new(client).stop().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn talks_to_a_server_of_the_new_kind() {
        let script = r#"
            while read -r line; do
              id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
              case "$line" in
                *'"server/discover"'*) echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{\"supportedVersions\":[\"2026-07-28\"],\"capabilities\":{\"tools\":{}},\"serverInfo\":{\"name\":\"new\",\"version\":\"1\"},\"resultType\":\"complete\",\"ttlMs\":0,\"cacheScope\":\"private\"}}";;
                *'tools/list'*) echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{\"tools\":[{\"name\":\"add\",\"inputSchema\":{\"type\":\"object\"}}],\"resultType\":\"complete\",\"ttlMs\":0,\"cacheScope\":\"private\"}}";;
                *) echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"error\":{\"code\":-32601,\"message\":\"no such method\"}}";;
              esac
            done"#;
        let server = McpServer {
            name: "new".into(),
            config: McpConfig {
                command: "sh".into(),
                args: vec!["-c".into(), script.into()],
                ..McpConfig::default()
            },
            path: "/".into(),
            scope: Scope::User,
        };
        let client = Client::connect(&server, Path::new("/"), &Logins::new().0)
            .await
            .unwrap();
        assert_eq!(client.tools[0]["name"], "add");
        Arc::new(client).stop().await;
    }

    /// Reads one request and gives back its first line and its body.
    async fn heard(stream: &mut tokio::net::TcpStream) -> (String, String) {
        let mut text = String::new();
        let mut part = [0; 4096];
        loop {
            let count = stream.read(&mut part).await.unwrap();
            text.push_str(&String::from_utf8_lossy(&part[..count]));
            let Some((head, body)) = text.split_once("\r\n\r\n") else {
                continue;
            };
            let lower = head.to_lowercase();
            let size = lower.split("content-length: ").nth(1);
            let size = size.map_or(0, |s| s.lines().next().unwrap().parse().unwrap());
            if body.len() >= size {
                return (head.lines().next().unwrap().into(), body.into());
            }
        }
    }

    #[tokio::test]
    async fn talks_to_a_server_of_the_old_kind() {
        use tokio::io::AsyncWriteExt as _;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/sse", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut events: Option<tokio::net::TcpStream> = None;
            while let Ok((mut stream, _)) = listener.accept().await {
                let (line, body) = heard(&mut stream).await;
                if line.starts_with("GET /sse") {
                    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n\
                                event: endpoint\ndata: /messages?id=1\n\n";
                    stream.write_all(head.as_bytes()).await.unwrap();
                    events = Some(stream);
                    continue;
                }
                let good = line.starts_with("POST /messages?id=1");
                let status = if good {
                    "202 Accepted"
                } else {
                    "405 Method Not Allowed"
                };
                let answer =
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                stream.write_all(answer.as_bytes()).await.unwrap();
                let Ok(message) = serde_json::from_str::<Value>(&body) else {
                    continue;
                };
                let result = match message["method"].as_str().unwrap_or_default() {
                    "initialize" => json!({ "protocolVersion": "2024-11-05",
                        "capabilities": { "tools": {}, "prompts": {} },
                        "serverInfo": { "name": "old", "version": "1" } }),
                    "tools/list" => json!({ "tools": [] }),
                    "prompts/list" => json!({ "prompts": [{ "name": "review", "arguments": [
                        { "name": "file", "required": true }, { "name": "why" }] }] }),
                    "prompts/get" => json!({ "messages": [{ "role": "user", "content": {
                        "type": "text", "text": message["params"]["arguments"].to_string() } }] }),
                    _ => continue,
                };
                if let Some(events) = events.as_mut().filter(|_| good) {
                    let answer = json!({ "jsonrpc": "2.0", "id": message["id"], "result": result });
                    let text = format!("event: message\ndata: {answer}\n\n");
                    events.write_all(text.as_bytes()).await.unwrap();
                }
            }
        });
        // Nothing says that it is an old one.
        let server = McpServer {
            name: "old".into(),
            config: McpConfig {
                url,
                ..McpConfig::default()
            },
            path: "/".into(),
            scope: Scope::User,
        };
        let client = Client::connect(&server, Path::new("/"), &Logins::new().0)
            .await
            .unwrap();
        let prompt = client.prompts[0].clone();
        let text = client.prompt(&prompt, "a.rs  it is slow").await.unwrap();
        let sent: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(sent, json!({ "file": "a.rs", "why": "it is slow" }));
        let error = client.prompt(&prompt, "").await.unwrap_err().to_string();
        assert!(error.contains("file"), "{error}");
        Arc::new(client).stop().await;
    }
}
