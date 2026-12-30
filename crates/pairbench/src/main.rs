use anyhow::{Context as _, Result, bail};
use debil_core::config::{Agent, Backend, Settings};
use debil_core::server::Setup;
use pairbench::{host, worker};
use serde_json::{Value, json};
use std::fs::Permissions;
use std::io::Write as _;
use std::net::SocketAddr;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use tokio::net::TcpListener;

const HELP: &str = "\
pairbench: coding agents on your own machines

Usage: pairbench <command> [options]

  up        host and worker on this machine
  host      only the host
  worker    only a worker, for a host somewhere else
  pair      show a PIN and a QR code to let another device in
  pair-worker  show the command that connects another machine

Options:
  --listen <address>  where the host listens (127.0.0.1:4100)
  --name-as <name>    another name with port under which browsers reach the host, such as bench.example:443
  --host <url>        for a worker: the host (ws://127.0.0.1:4100)
  --name <name>       for a worker: its name (the name of this computer)
  --code <code>       for a worker: the code that `pairbench pair-worker` shows, only the first time
  --sessions <n>      for a worker: how many sessions may work at once, the others wait (no limit)
  --data <folder>     where everything is kept (~/.local/share/pairbench)
  --backup <folder>   for a host: copy the database there every hour, one copy a day; it has secrets in it
  --web <folder>      the web app";

const ALONE: &str = "\
Only this computer reaches the host now. To let others in, for example over Tailscale:
  tailscale serve --bg {port}
and start the host with --name-as <this machine>.<your net>.ts.net";

struct Options {
    listen: SocketAddr,
    names: Vec<String>,
    host: Option<String>,
    name: String,
    code: Option<String>,
    sessions: usize,
    data: PathBuf,
    web: PathBuf,
    backup: Option<PathBuf>,
}

const OTHERS: [(&str, &str, &[&str]); 7] = [
    ("gemini", "Gemini", &["--experimental-acp"]),
    ("opencode", "OpenCode", &["acp"]),
    ("grok", "Grok", &["agent", "stdio"]),
    ("goose", "Goose", &["acp"]),
    ("qwen", "Qwen Code", &["--experimental-acp"]),
    ("kimi", "Kimi", &["acp"]),
    ("omp", "omp", &["acp"]),
];

fn agents(config: &Path) -> Vec<Agent> {
    let own = |b: Backend| matches!(b, Backend::Claude | Backend::Codex);
    let mut all = Settings::default().agents;
    all.retain(|agent| own(agent.backend));
    let others = OTHERS.map(|(command, name, args)| Agent {
        id: command.into(),
        name: name.into(),
        backend: Backend::Acp,
        enabled: true,
        command: command.into(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        ..Agent::default()
    });
    let added = debil_core::config::load_local_registry(config).unwrap_or_else(|error| {
        log::error!("acp/registry.json: {error:#}");
        vec![]
    });
    let others = others.into_iter().chain(added);
    all.extend(others.filter(|agent| agent.installed() == Some(true)));
    all
}

fn web() -> PathBuf {
    let program = std::env::current_exe().unwrap_or_default();
    let beside = program.parent().and_then(Path::parent);
    let installed = beside.map(|dir| dir.join("share/pairbench/web"));
    let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/dist");
    installed.filter(|dir| dir.exists()).unwrap_or(built)
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Options> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    let name = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
    let mut options = Options {
        listen: ([127, 0, 0, 1], 4100).into(),
        names: vec![],
        host: None,
        name: name.trim().to_owned(),
        code: None,
        sessions: 0,
        data: Path::new(&home).join(".local/share/pairbench"),
        web: web(),
        backup: None,
    };
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--listen" => {
                options.listen = value
                    .parse()
                    .context("--listen takes an address with a port")?
            }
            "--name-as" => options.names.push(value),
            "--host" => options.host = Some(value),
            "--name" => options.name = value,
            "--sessions" => {
                options.sessions = value.parse().context("--sessions takes a number")?
            }
            "--code" => options.code = Some(value),
            "--data" => options.data = std::path::absolute(value)?,
            "--backup" => options.backup = Some(std::path::absolute(value)?),
            "--web" => options.web = value.into(),
            _ => bail!("{flag} is not known\n\n{HELP}"),
        }
    }
    if options.name.is_empty() {
        options.name = "worker".into();
    }
    Ok(options)
}

fn save_key(path: &Path, key: &str) -> Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    Ok(writeln!(file, "{key}")?)
}

fn read_key(path: &Path) -> Option<String> {
    let key = std::fs::read_to_string(path).ok()?;
    Some(key.trim().to_owned()).filter(|key| !key.is_empty())
}

fn post(url: &str, key: Option<&str>, body: &Value) -> Result<Value> {
    let mut request = reqwest::blocking::Client::new().post(url).json(body);
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    let answer: Value = request
        .send()
        .with_context(|| format!("{url} does not answer"))?
        .json()
        .context("the host did not understand this")?;
    match answer["Err"].as_str() {
        Some(error) => bail!("{error}"),
        None => Ok(answer["Ok"].clone()),
    }
}

fn pair(options: &Options, kind: &str) -> Result<()> {
    let key = read_key(&options.data.join("host/token")).context("Start `pairbench up` first")?;
    let url = format!("http://{}/api/host", options.listen);
    let offer = post(&url, Some(&key), &json!({ "offer": kind }))?;
    let text = |name: &str| offer[name].as_str().unwrap_or_default().to_owned();
    let own = ["//127.0.0.1", "//localhost", "//[::1]"];
    if own.iter().any(|own| text("url").contains(own)) {
        println!(
            "{}\n",
            ALONE.replace("{port}", &options.listen.port().to_string())
        );
    }
    if kind == "worker" {
        println!("On the other machine, within 5 minutes:\n");
        let host = text("url").replacen("http", "ws", 1);
        println!("  pairbench worker --host {host} --code {}", text("code"));
        return Ok(());
    }
    let link = text("link");
    if let Some((size, dark)) = pairbench::host::api::qr(&link) {
        for y in (-2..size + 2).step_by(2) {
            let half = |x: i32| match (dark(x, y), dark(x, y + 1)) {
                (false, false) => '█',
                (false, true) => '▀',
                (true, false) => '▄',
                (true, true) => ' ',
            };
            println!("{}", (-2..size + 2).map(half).collect::<String>());
        }
    }
    println!(
        "\nOpen {link}\nor enter {} at {}. It works for 5 minutes.",
        text("pin"),
        text("url")
    );
    Ok(())
}

fn worker_key(options: &Options, data: &Path) -> Result<String> {
    let path = data.join("key");
    if let Some(code) = &options.code {
        let host = options.host.as_deref().context("--code needs --host")?;
        let url = format!(
            "{}/api/pair",
            host.trim_end_matches('/').replacen("ws", "http", 1)
        );
        let body = json!({ "kind": "worker", "code": code, "name": options.name });
        let said = post(&url, None, &body)?;
        save_key(&path, said["key"].as_str().context("the host gave no key")?)?;
    }
    read_key(&path)
        .context("Get a code with `pairbench pair-worker` at the host, and pass it with --code")
}

fn token(data: &Path) -> Result<String> {
    let path = data.join("token");
    if let Some(token) = read_key(&path) {
        return Ok(token);
    }
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    save_key(&path, &token)?;
    Ok(token)
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    if command == "--mcp" {
        return debil_core::bridge::pipe();
    }
    if !matches!(
        command.as_str(),
        "up" | "host" | "worker" | "pair" | "pair-worker"
    ) {
        println!("{HELP}");
        return Ok(());
    }
    let args: Vec<String> = args.collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let options = options(args.into_iter())?;
    match command.as_str() {
        "pair" => return pair(&options, "client"),
        "pair-worker" => return pair(&options, "worker"),
        _ => {}
    }
    let [host_data, worker_data, config] =
        ["host", "worker", "config"].map(|n| options.data.join(n));
    // They hold conversations and keys, and SQLite makes files that everybody can read.
    for dir in [&host_data, &worker_data, &config] {
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, Permissions::from_mode(0o700))?;
    }
    // SAFETY: nothing else runs yet. The core must not touch the sessions and settings of debil.
    unsafe {
        std::env::set_var("DEBIL_DATA_DIR", &worker_data);
        std::env::set_var("DEBIL_CONFIG_DIR", &config);
    }
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    debil_core::config::load_shell_path();
    let token = match command.as_str() {
        "worker" => worker_key(&options, &worker_data)?,
        _ => token(&host_data)?,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let listener = match command.as_str() {
            "worker" => None,
            _ => Some(
                TcpListener::bind(options.listen)
                    .await
                    .with_context(|| options.listen.to_string())?,
            ),
        };
        let own = options
            .host
            .unwrap_or_else(|| format!("ws://{}", options.listen));
        if listener.is_some() {
            println!("Open http://{}/#key={token}", options.listen);
        }
        let host = async {
            match listener {
                Some(listener) => {
                    let config = host::Config {
                        data: host_data,
                        web: options.web,
                        token: token.clone(),
                        names: options.names,
                        backup: options.backup,
                    };
                    host::serve(listener, config, pairbench::stopped()).await
                }
                None => Ok(()),
            }
        };
        let worker = async {
            if command == "host" {
                return Ok(());
            }
            let config = worker::Config {
                name: options.name,
                host: own,
                token: token.clone(),
                data: worker_data,
                setup: Setup {
                    agents: agents(&config),
                    most: options.sessions,
                    ..Setup::default()
                },
            };
            worker::run(config, pairbench::stopped()).await
        };
        tokio::try_join!(host, worker).map(drop)
    })
}
