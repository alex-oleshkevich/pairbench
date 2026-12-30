use anyhow::{Context as _, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use debil_core::store::now;
use futures_util::StreamExt as _;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::{Client, Method, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::{Semaphore, oneshot};

const USES: usize = 100;
const ANSWER: Duration = Duration::from_secs(60 * 60);
const IDLE: u64 = 30 * 60;
const SAID: usize = 2_000;
// The rest is about the connection to the worker and not for the site.
const PASSED: [&str; 11] = [
    "accept",
    "content-type",
    "mcp-session-id",
    "mcp-protocol-version",
    "last-event-id",
    "user-agent",
    "x-github-api-version",
    // Anthropic answers nothing without it.
    "anthropic-version",
    "anthropic-beta",
    "if-none-match",
    "range",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tool {
    pub url: String,
    pub command: String,
    pub env: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    pub projects: Vec<PathBuf>,
    /// Without it no projects means all of them, as it did before there was a pool.
    pub unassigned: bool,
}

impl Tool {
    fn is_for(&self, project: &Path) -> bool {
        !self.unassigned && is_for(&self.projects, project)
    }

    pub fn assign(&mut self, project: PathBuf, on: bool) {
        if self.projects.is_empty() && !self.unassigned {
            return;
        }
        self.projects.retain(|own| *own != project);
        if on {
            self.projects.push(project);
        }
        self.unassigned = self.projects.is_empty();
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Skill {
    pub about: String,
    pub text: String,
    pub projects: Vec<PathBuf>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Secret {
    pub value: String,
    pub sites: Vec<String>,
    /// `{}` stands for the value.
    pub header: String,
    pub give: bool,
    pub projects: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Known {
    pub sites: Vec<String>,
    pub give: bool,
    pub projects: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub tools: BTreeMap<String, Vec<PathBuf>>,
    pub skills: BTreeMap<String, Skill>,
    pub secrets: BTreeMap<String, Known>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Use {
    pub secret: String,
    pub session: String,
    pub by: String,
    pub time: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Tool(String),
    Secret(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Fetch {
    pub session: String,
    /// For what no session asks, one of the projects of the worker.
    #[serde(default)]
    pub project: Option<PathBuf>,
    pub target: Target,
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Head {
        status: u16,
        headers: Vec<(String, String)>,
    },
    Data(String),
    End(Option<String>),
}

pub fn is_for(projects: &[PathBuf], project: &Path) -> bool {
    projects.is_empty() || projects.iter().any(|own| own == project)
}

#[derive(Default)]
pub struct Vault {
    pub tools: BTreeMap<String, Tool>,
    pub skills: BTreeMap<String, Skill>,
    pub secrets: BTreeMap<String, Secret>,
    pub uses: VecDeque<Use>,
}

impl Vault {
    pub fn put(&mut self, kind: &str, name: String, value: &str) -> Result<()> {
        match kind {
            "tool" => drop(self.tools.insert(name, serde_json::from_str(value)?)),
            "skill" => drop(self.skills.insert(name, serde_json::from_str(value)?)),
            "secret" => drop(self.secrets.insert(name, serde_json::from_str(value)?)),
            _ => {}
        }
        Ok(())
    }

    pub fn catalog(&self) -> Catalog {
        let known = |secret: &Secret| Known {
            sites: secret.sites.clone(),
            give: secret.give,
            projects: secret.projects.clone(),
        };
        let tools = self.tools.iter().filter(|(_, tool)| !tool.unassigned);
        let secrets = self.secrets.iter();
        Catalog {
            tools: tools
                .map(|(name, tool)| (name.clone(), tool.projects.clone()))
                .collect(),
            skills: self.skills.clone(),
            secrets: secrets
                .map(|(name, secret)| (name.clone(), known(secret)))
                .collect(),
        }
    }

    pub fn used(&mut self, secret: &str, session: &str, by: &str) {
        self.uses
            .retain(|old| old.secret != secret || old.session != session || old.by != by);
        self.uses.push_front(Use {
            secret: secret.into(),
            session: session.into(),
            by: by.into(),
            time: now(),
        });
        self.uses.truncate(USES);
    }

    fn secret(&self, name: &str, project: &Path) -> Result<&Secret> {
        let secret = self.secrets.get(name);
        secret
            .filter(|secret| is_for(&secret.projects, project))
            .with_context(|| format!("There is no secret {name} for this project."))
    }

    pub fn value(&self, name: &str, project: &Path) -> Result<String> {
        let secret = self.secret(name, project)?;
        ensure!(secret.give, "{name} is not given to agents.");
        Ok(secret.value.clone())
    }

    fn filled(&mut self, text: &str, project: &Path, session: &str, by: &str) -> Result<String> {
        let (mut rest, mut full) = (text, String::new());
        while let Some((before, after)) = rest.split_once("${secret:") {
            let (name, after) = after.split_once('}').context("a secret without its end")?;
            full += before;
            full += &self.secret(name, project)?.value;
            self.used(name, session, by);
            rest = after;
        }
        Ok(full + rest)
    }

    /// Where a request goes and what is added to it.
    pub fn plan(&mut self, fetch: &Fetch, project: &Path) -> Result<Plan> {
        let session = &fetch.session;
        match &fetch.target {
            Target::Tool(name) => {
                let tool = self.tools.get(name).cloned();
                let tool = tool
                    .filter(|tool| tool.is_for(project))
                    .with_context(|| format!("There is no server {name} for this project."))?;
                let fill = |vault: &mut Self, all: &BTreeMap<String, String>| {
                    all.iter()
                        .map(|(key, value)| {
                            Ok((key.clone(), vault.filled(value, project, session, name)?))
                        })
                        .collect::<Result<Vec<_>>>()
                };
                if !tool.command.is_empty() {
                    let env = fill(self, &tool.env)?;
                    return Ok(Plan::Program {
                        name: name.clone(),
                        command: tool.command,
                        env,
                    });
                }
                Ok(Plan::Site {
                    url: Url::parse(&tool.url)?,
                    headers: fill(self, &tool.headers)?,
                })
            }
            Target::Secret(name) => {
                let secret = self.secret(name, project)?.clone();
                let rest = fetch.path.trim_start_matches('/');
                let site = rest.split(['/', '?']).next().unwrap_or_default();
                ensure!(
                    secret.sites.iter().any(|own| own == site),
                    "{name} may only go to {}.",
                    secret.sites.join(", ")
                );
                let url = Url::parse(&format!("https://{rest}"))?;
                ensure!(
                    url.host_str() == Some(site.split(':').next().unwrap_or_default()),
                    "This address is not allowed."
                );
                let header = match secret.header.as_str() {
                    "" => "Authorization: Bearer {}",
                    own => own,
                };
                let (key, value) = header.split_once(':').context("the header has no name")?;
                let value = value.trim().replace("{}", &secret.value);
                self.used(name, session, site);
                Ok(Plan::Site {
                    url,
                    headers: vec![(key.trim().into(), value)],
                })
            }
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Plan {
    Site {
        url: Url,
        headers: Vec<(String, String)>,
    },
    Program {
        name: String,
        command: String,
        env: Vec<(String, String)>,
    },
}

static CLIENT: LazyLock<Client> = LazyLock::new(|| {
    // A site could send the secret on to another one.
    let client = Client::builder().redirect(Policy::none());
    client
        .connect_timeout(Duration::from_secs(20))
        .build()
        .expect("a client without special settings")
});

struct Program {
    input: tokio::sync::Mutex<ChildStdin>,
    waiting: Mutex<HashMap<String, oneshot::Sender<String>>>,
    used: Mutex<u64>,
    said: Arc<Mutex<String>>,
    gone: AtomicBool,
    greeted: tokio::sync::Mutex<bool>,
    _child: Child,
}

impl Program {
    async fn tell(&self, name: &str, message: &Value) -> Result<Option<String>> {
        let id = &message["id"];
        let answer = (!id.is_null() && message["method"].is_string()).then(|| {
            let (tell, answer) = oneshot::channel();
            let mut waiting = self
                .waiting
                .lock()
                .expect("nothing panics while it has this");
            waiting.insert(id.to_string(), tell);
            answer
        });
        let mut input = self.input.lock().await;
        let sent = input.write_all(format!("{message}\n").as_bytes()).await;
        drop(input);
        if sent.is_err() {
            // The end of what it says may still be on its way.
            tokio::time::sleep(Duration::from_millis(200)).await;
            bail!(self.end(name));
        }
        let Some(answer) = answer else {
            return Ok(None);
        };
        match tokio::time::timeout(ANSWER, answer).await {
            Ok(Ok(line)) => Ok(Some(line)),
            _ => bail!(self.end(name)),
        }
    }

    fn end(&self, name: &str) -> String {
        let said = self.said.lock().expect("nothing panics while it has this");
        format!("The server {name} has ended.\n{}", said.trim())
    }
}

type Key = (String, String);

#[derive(Default)]
pub struct Programs {
    running: Mutex<HashMap<Key, Arc<Program>>>,
    /// One that is started again has to be greeted before anything else.
    greetings: Mutex<HashMap<Key, Value>>,
}

impl Programs {
    pub fn rest(&self) {
        let mut all = self
            .running
            .lock()
            .expect("nothing panics while it has this");
        all.retain(|_, program| {
            let used = *program
                .used
                .lock()
                .expect("nothing panics while it has this");
            let waits = &program
                .waiting
                .lock()
                .expect("nothing panics while it has this");
            !waits.is_empty() || used + IDLE > now()
        });
    }

    /// Those started from now on get the commands and secrets as they are now.
    pub fn renew(&self) {
        let mut all = self
            .running
            .lock()
            .expect("nothing panics while it has this");
        all.clear();
    }

    pub fn end(&self, session: &str) {
        let mut all = self
            .running
            .lock()
            .expect("nothing panics while it has this");
        all.retain(|(own, _), _| own != session);
        let mut greetings = self
            .greetings
            .lock()
            .expect("nothing panics while it has this");
        greetings.retain(|(own, _), _| own != session);
    }

    fn get(
        &self,
        key: Key,
        command: &str,
        env: Vec<(String, String)>,
        fresh: bool,
    ) -> Result<Arc<Program>> {
        let mut all = self
            .running
            .lock()
            .expect("nothing panics while it has this");
        let there = |program: &&Arc<Program>| !fresh && !program.gone.load(Ordering::Relaxed);
        if let Some(program) = all.get(&key).filter(there) {
            return Ok(program.clone());
        }
        let mut child = tokio::process::Command::new("bash")
            .args(["-c", command])
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let input = child.stdin.take().context("no way in")?;
        let output = child.stdout.take().context("no way out")?;
        let errors = child.stderr.take().context("no way out")?;
        let said = Arc::new(Mutex::new(String::new()));
        let heard = said.clone();
        let errors = tokio::spawn(async move {
            let mut lines = BufReader::new(errors).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut said = heard.lock().expect("nothing panics while it has this");
                *said += &line;
                said.push('\n');
                let extra = said.len().saturating_sub(SAID);
                let extra = said.ceil_char_boundary(extra);
                said.drain(..extra);
            }
        });
        let program = Arc::new(Program {
            input: tokio::sync::Mutex::new(input),
            waiting: Mutex::default(),
            used: Mutex::new(now()),
            said,
            gone: AtomicBool::new(false),
            greeted: tokio::sync::Mutex::new(fresh),
            _child: child,
        });
        let known = Arc::downgrade(&program);
        tokio::spawn(async move {
            let mut lines = BufReader::new(output).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Some(program) = known.upgrade() else {
                    return;
                };
                let Ok(said) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let mut waiting = program
                    .waiting
                    .lock()
                    .expect("nothing panics while it has this");
                if let Some(tell) = waiting.remove(&said["id"].to_string()) {
                    let _ = tell.send(line);
                }
            }
            let _ = tokio::time::timeout(Duration::from_secs(1), errors).await;
            // Whoever waits hears that it is gone.
            if let Some(program) = known.upgrade() {
                program.gone.store(true, Ordering::Relaxed);
                let mut waiting = program
                    .waiting
                    .lock()
                    .expect("nothing panics while it has this");
                waiting.clear();
            }
        });
        all.insert(key, program.clone());
        Ok(program)
    }

    async fn ask(
        &self,
        session: &str,
        name: String,
        command: &str,
        env: Vec<(String, String)>,
        body: &[u8],
    ) -> Result<Option<String>> {
        let message: Value = serde_json::from_slice(body).context("this is not a message")?;
        let fresh = message["method"] == "initialize";
        let key = (session.to_owned(), name.clone());
        let program = self.get(key.clone(), command, env, fresh)?;
        *program
            .used
            .lock()
            .expect("nothing panics while it has this") = now();
        let greeting = {
            let mut greetings = self
                .greetings
                .lock()
                .expect("nothing panics while it has this");
            if fresh {
                greetings.insert(key.clone(), message.clone());
            }
            greetings.get(&key).cloned().unwrap_or_else(greeting)
        };
        {
            let mut greeted = program.greeted.lock().await;
            if !*greeted {
                program.tell(&name, &greeting).await?;
                let done = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
                program.tell(&name, &done).await?;
                *greeted = true;
            }
        }
        program.tell(&name, &message).await
    }
}

/// For a program that an agent greeted before the host was started again.
fn greeting() -> Value {
    json!({ "jsonrpc": "2.0", "id": "pairbench", "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": { "name": "pairbench", "version": env!("CARGO_PKG_VERSION") }
    } })
}

/// `window` has a permit for every piece that may be on its way. Closing it ends the fetch.
pub async fn fetch(
    fetch: Fetch,
    plan: Plan,
    programs: &Programs,
    window: &Semaphore,
    say: impl Fn(Part),
) {
    let done = send(fetch, plan, programs, window, &say).await;
    say(Part::End(done.err().map(|error| format!("{error:#}"))));
}

async fn send(
    fetch: Fetch,
    plan: Plan,
    programs: &Programs,
    window: &Semaphore,
    say: &impl Fn(Part),
) -> Result<()> {
    let body = STANDARD.decode(&fetch.body)?;
    let head = |status: u16, headers: &[(&str, &str)]| Part::Head {
        status,
        headers: headers
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect(),
    };
    let (url, added) = match plan {
        Plan::Site { url, headers } => (url, headers),
        Plan::Program { .. } if fetch.method != "POST" => {
            say(head(405, &[]));
            return Ok(());
        }
        Plan::Program { name, command, env } => {
            let answer = programs
                .ask(&fetch.session, name, &command, env, &body)
                .await;
            // An agent drops the text of any other kind of error.
            let answer = answer.or_else(|error| {
                let id = &serde_json::from_slice::<Value>(&body)?["id"];
                ensure!(!id.is_null(), error);
                let error = json!({ "code": -32000, "message": format!("{error:#}") });
                Ok(Some(
                    json!({ "jsonrpc": "2.0", "id": id, "error": error }).to_string(),
                ))
            })?;
            match answer {
                Some(line) => {
                    say(head(200, &[("content-type", "application/json")]));
                    say(Part::Data(STANDARD.encode(line)));
                }
                None => say(head(202, &[])),
            }
            return Ok(());
        }
    };
    let mut headers = HeaderMap::new();
    let passed = fetch.headers.iter();
    let passed = passed.filter(|(key, _)| PASSED.contains(&key.to_ascii_lowercase().as_str()));
    for (key, value) in passed.chain(&added) {
        let mut value = HeaderValue::from_str(value)?;
        value.set_sensitive(true);
        headers.insert(HeaderName::from_bytes(key.as_bytes())?, value);
    }
    let answer = CLIENT
        .request(Method::from_bytes(fetch.method.as_bytes())?, url)
        .headers(headers)
        .body(body)
        .send()
        .await
        .map_err(|error| error.without_url())?;
    let kept = ["content-type", "mcp-session-id", "etag", "link", "location"];
    let headers = answer.headers().iter();
    let headers = headers.filter(|(key, _)| kept.contains(&key.as_str()));
    say(Part::Head {
        status: answer.status().as_u16(),
        headers: headers
            .filter_map(|(key, value)| Some((key.to_string(), value.to_str().ok()?.to_owned())))
            .collect(),
    });
    let mut data = answer.bytes_stream();
    loop {
        window.acquire().await?.forget();
        let piece = tokio::select! {
            piece = data.next() => piece,
            () = closed(window) => return Ok(()),
        };
        let Some(piece) = piece else {
            return Ok(());
        };
        say(Part::Data(STANDARD.encode(piece?)));
    }
}

async fn closed(window: &Semaphore) {
    while !window.is_closed() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault() -> Vault {
        let mut vault = Vault::default();
        let secret = |sites: &[&str], give| Secret {
            value: "s3cret".into(),
            sites: sites.iter().map(|site| site.to_string()).collect(),
            give,
            projects: vec!["/work".into()],
            ..Secret::default()
        };
        vault
            .secrets
            .insert("HUB".into(), secret(&["api.hub.test"], false));
        vault.secrets.insert("DB".into(), secret(&[], true));
        vault
    }

    fn to(target: Target, path: &str) -> Fetch {
        Fetch {
            session: "s".into(),
            project: None,
            target,
            method: "GET".into(),
            path: path.into(),
            headers: vec![],
            body: String::new(),
        }
    }

    #[test]
    fn a_secret_goes_only_where_it_may() {
        let mut vault = vault();
        let hub = || Target::Secret("HUB".into());
        let work = Path::new("/work");
        let plan = vault
            .plan(&to(hub(), "/api.hub.test/repos?x=1"), work)
            .unwrap();
        let Plan::Site { url, headers } = plan else {
            panic!()
        };
        assert_eq!(url.as_str(), "https://api.hub.test/repos?x=1");
        assert_eq!(headers, [("Authorization".into(), "Bearer s3cret".into())]);
        for path in [
            "/evil.test/x",
            "/api.hub.test@evil.test/x",
            "/api.hub.test:443@evil.test/x",
            "/api.hub.test\\@evil.test/",
            "//evil.test/api.hub.test",
        ] {
            assert!(vault.plan(&to(hub(), path), work).is_err(), "{path}");
        }
        assert!(
            vault
                .plan(&to(hub(), "/api.hub.test/"), Path::new("/other"))
                .is_err()
        );
        assert!(vault.value("HUB", work).is_err());
        assert_eq!(vault.value("DB", work).unwrap(), "s3cret");
        assert!(vault.value("DB", Path::new("/other")).is_err());
        vault.used("HUB", "s", "api.hub.test");
        vault.used("DB", "s", "agent");
        let used: Vec<_> = vault.uses.iter().map(|used| used.secret.as_str()).collect();
        assert_eq!(used, ["DB", "HUB"]);
        assert!(
            !serde_json::to_string(&vault.catalog())
                .unwrap()
                .contains("s3cret")
        );
    }

    #[test]
    fn a_server_gets_a_secret_only_in_its_projects() {
        let mut vault = vault();
        let everywhere = Tool {
            url: "https://hub.test/mcp".into(),
            headers: [("X-Key".to_owned(), "${secret:DB}".to_owned())].into(),
            ..Tool::default()
        };
        vault.tools.insert("own".into(), everywhere);
        let own = to(Target::Tool("own".into()), "");
        assert!(vault.plan(&own, Path::new("/work")).is_ok());
        assert!(vault.plan(&own, Path::new("/other")).is_err());
    }

    #[test]
    fn a_server_is_only_where_it_is_assigned() {
        let mut vault = Vault::default();
        let old = r#"{"url":"https://hub.test/mcp","projects":[]}"#;
        vault.put("tool", "all".into(), old).unwrap();
        let new = r#"{"url":"https://hub.test/mcp","unassigned":true}"#;
        vault.put("tool", "pool".into(), new).unwrap();
        let (work, other) = (Path::new("/work"), Path::new("/other"));
        let may = |vault: &mut Vault, name: &str, project| {
            let told = vault.catalog().tools;
            let told = told.get(name).is_some_and(|own| is_for(own, project));
            let plan = vault.plan(&to(Target::Tool(name.into()), ""), project);
            assert_eq!(told, plan.is_ok(), "{name}");
            told
        };
        assert!(may(&mut vault, "all", work) && !may(&mut vault, "pool", work));

        let assign = |vault: &mut Vault, name: &str, on| {
            let tool = vault.tools.get_mut(name).unwrap();
            tool.assign("/work".into(), on);
        };
        assign(&mut vault, "pool", true);
        assert!(may(&mut vault, "pool", work) && !may(&mut vault, "pool", other));
        assign(&mut vault, "pool", false);
        assert!(!may(&mut vault, "pool", work) && !may(&mut vault, "pool", other));
        assign(&mut vault, "all", true);
        assert!(may(&mut vault, "all", other));
    }

    #[tokio::test]
    async fn a_program_answers_as_a_site_would() {
        let mut vault = vault();
        let answer = r#"while read -r line; do case "$line" in *\"id\"*) echo "{\"jsonrpc\":\"2.0\",\"id\":7,\"result\":\"$KEY\"}";; esac; done"#;
        let tool = Tool {
            command: answer.into(),
            env: [("KEY".to_owned(), "key ${secret:DB}".to_owned())].into(),
            ..Tool::default()
        };
        vault.tools.insert("own".into(), tool);
        let programs = Programs::default();
        let ask = |body: &str| Fetch {
            method: "POST".into(),
            body: STANDARD.encode(body),
            ..to(Target::Tool("own".into()), "")
        };
        let mut said = Vec::new();
        for body in [
            r#"{"jsonrpc":"2.0","id":7,"method":"initialize"}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#,
        ] {
            let ask = ask(body);
            let plan = vault.plan(&ask, Path::new("/work")).unwrap();
            let parts = Mutex::new(Vec::new());
            fetch(ask, plan, &programs, &Semaphore::new(0), |part| {
                parts.lock().unwrap().push(part)
            })
            .await;
            said.push(parts.into_inner().unwrap());
        }
        assert!(matches!(said[1][0], Part::Head { status: 202, .. }));
        let Part::Data(data) = &said[2][1] else {
            panic!("{said:?}")
        };
        let data = String::from_utf8(STANDARD.decode(data).unwrap()).unwrap();
        assert!(data.contains("key s3cret"), "{data}");
        assert_eq!(said[2][2], Part::End(None));

        let greeting = json!({ "id": 1, "method": "initialize" });
        let key = || ("s".to_owned(), "again".to_owned());
        programs.greetings.lock().unwrap().insert(key(), greeting);
        let list = br#"{"id":8,"method":"tools/list"}"#;
        let greeted = r#"read -r line; echo '{"id":1}'; read -r _; read -r _; echo "{\"id\":8,\"result\":$line}""#;
        for _ in 0..2 {
            let answer = programs.ask("s", "again".into(), greeted, vec![], list);
            let answer = answer.await.unwrap().unwrap();
            assert!(answer.contains("initialize"), "{answer}");
            tokio::time::sleep(Duration::from_millis(500)).await;
        }

        vault.tools.get_mut("own").unwrap().command = "echo no such key >&2; exit 1".into();
        let ask = ask(r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#);
        let plan = vault.plan(&ask, Path::new("/work")).unwrap();
        let said = Mutex::new(String::new());
        fetch(ask, plan, &programs, &Semaphore::new(0), |part| {
            if let Part::Data(data) = part {
                let data = STANDARD.decode(data).unwrap();
                *said.lock().unwrap() = String::from_utf8(data).unwrap();
            }
        })
        .await;
        let why = said.into_inner().unwrap();
        assert!(why.contains("no such key"), "{why}");
    }
}
