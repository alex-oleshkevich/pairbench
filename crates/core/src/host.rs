//! Folders on other computers. Their paths start with the name of the computer, such as
//! `/ssh:me@server/home/me/app`, so everything that keeps a path can keep one of these.
//!
//! A container is another computer too, such as in `/docker:me@name/workspaces/app`.
//!
//! On the other side runs `debil-server` (see `serve`), which this starts over `ssh` or
//! `docker exec` and talks to in lines of JSON. It is copied there the first time.

use crate::event::{Command, Event};
use crate::provider::SessionSpec;
use crate::serve::{Down, Start, Up};
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest as _, Sha256};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;

/// Pushing a large repository may take long. A dead connection is noticed much sooner.
const LONGEST: Duration = Duration::from_secs(600);
/// The window must not freeze when a computer is slow to answer.
const WINDOW: Duration = Duration::from_millis(400);
/// After a failure, others who want the same connection get the same error for a while.
const FAILED: Duration = Duration::from_secs(5);
const CONNECT: Duration = Duration::from_secs(120);
const EXIT: Duration = Duration::from_secs(4);

thread_local!(static IN_WINDOW: Cell<bool> = const { Cell::new(false) });

/// Told by the thread that draws. It never waits for a connection to be made.
pub fn mark_window_thread() {
    IN_WINDOW.set(true);
}

/// A computer that can be reached.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Host(String);

impl Host {
    /// `server`, `me@server` or `me@server:2222`, or a name from the ssh settings.
    pub fn ssh(name: &str) -> Result<Self> {
        let name = name.trim();
        let good = |c: char| c.is_alphanumeric() || "._-@:[]%".contains(c);
        ensure!(!name.is_empty(), "The name of the server is missing.");
        ensure!(
            // Otherwise ssh would take it for an option.
            name.chars().all(good) && !name.starts_with('-') && !name.contains("@-"),
            "{name} is not the name of a server."
        );
        Ok(Self(format!("ssh:{name}")))
    }

    /// The name of a container, or `me@name` for someone else than its usual user.
    pub fn container(name: &str) -> Result<Self> {
        let name = name.trim();
        let good = |c: char| c.is_ascii_alphanumeric() || "_.-@".contains(c);
        ensure!(
            // Otherwise docker would take it for an option.
            !name.is_empty() && name.chars().all(good) && !name.starts_with('-'),
            "{name} is not the name of a container."
        );
        Ok(Self(format!("docker:{name}")))
    }

    pub fn is_container(&self) -> bool {
        self.0.starts_with("docker:")
    }

    /// With the kind of connection, so that no other computer has the same.
    pub fn key(&self) -> &str {
        &self.0
    }

    /// Without what kind of connection it is.
    pub fn name(&self) -> &str {
        self.0.split_once(':').map_or(&self.0, |(_, name)| name)
    }

    /// Where a path of that computer is for us.
    pub fn join(&self, path: impl AsRef<Path>) -> PathBuf {
        let path = path.as_ref().to_string_lossy();
        PathBuf::from(format!("/{}/{}", self.0, path.trim_start_matches('/')))
    }

    fn prefix(&self) -> String {
        format!("/{}/", self.0)
    }
}

/// The computer a path is on and what it is called there. `None` for our own.
pub fn split(path: &Path) -> Option<(Host, PathBuf)> {
    let text = path.to_str()?.strip_prefix('/')?;
    if !text.starts_with("ssh:") && !text.starts_with("docker:") {
        return None;
    }
    let (host, rest) = text.split_once('/').unwrap_or((text, ""));
    Some((Host(host.into()), PathBuf::from(format!("/{rest}"))))
}

pub fn of(path: &Path) -> Option<Host> {
    split(path).map(|(host, _)| host)
}

/// A path as a person would write it: `server:/home/me/app` or `docker:name:/app`.
pub fn shown(path: &Path) -> String {
    match split(path) {
        Some((host, path)) if host.is_container() => format!("{}:{}", host.0, path.display()),
        Some((host, path)) => format!("{}:{}", host.name(), path.display()),
        None => path.display().to_string(),
    }
}

/// The same without the folder of the person, only to look at.
pub fn short(path: &Path) -> String {
    let below = path.strip_prefix(crate::config::home()).ok();
    match below.filter(|_| split(path).is_none()) {
        Some(below) if below.as_os_str().is_empty() => "~".into(),
        Some(below) => Path::new("~").join(below).display().to_string(),
        None => shown(path),
    }
}

/// The other way round, or a path that is ours already.
pub fn from_shown(text: &Path) -> Option<PathBuf> {
    if split(text).is_some() {
        return Some(text.to_owned());
    }
    let (name, path) = text.to_str()?.split_once(":/")?;
    let host = match name.strip_prefix("docker:") {
        // A server may be called docker, and this is its port.
        Some(name) if name.parse::<u16>().is_err() => Host::container(name),
        _ => Host::ssh(name),
    };
    let host = host.ok().filter(|_| !name.contains('/'))?;
    Some(host.join(path))
}

/// The names in the ssh settings that stand for one computer.
pub fn known() -> Vec<String> {
    let mut found = Vec::new();
    let dir = crate::config::home().join(".ssh");
    names(&dir.join("config"), &dir, 0, &mut found);
    found
}

/// `dir` is where the files are that an `Include` names without a full path.
fn names(file: &Path, dir: &Path, depth: usize, found: &mut Vec<String>) {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    for line in text.lines() {
        // Both `Host name` and `Host=name` are fine.
        let line = line.trim();
        let Some((key, rest)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else {
            continue;
        };
        let words = shlex::split(rest.trim_start_matches([' ', '\t', '='])).unwrap_or_default();
        if key.eq_ignore_ascii_case("include") {
            // The limit of ssh itself.
            for word in words.iter().filter(|_| depth < 16) {
                let path = match word.strip_prefix("~/") {
                    Some(rest) => crate::config::home().join(rest),
                    None => dir.join(word),
                };
                let files = glob::glob(&path.to_string_lossy());
                for file in files.into_iter().flatten().flatten() {
                    names(&file, dir, depth + 1, found);
                }
            }
        }
        if !key.eq_ignore_ascii_case("host") {
            continue;
        }
        for word in words {
            let one = !word.contains(['*', '?', '!']) && Host::ssh(&word).is_ok();
            if one && !found.contains(&word) {
                found.push(word);
            }
        }
    }
}

// ---- The connection ----

type Reply = Result<serde_json::Value, String>;

struct Link {
    lines: mpsc::Sender<String>,
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, mpsc::Sender<Reply>>>,
    sessions: Mutex<HashMap<u64, UnboundedSender<Event>>>,
    alive: AtomicBool,
}

#[derive(Default)]
struct Slot {
    link: Option<Arc<Link>>,
    failed: Option<(Instant, String)>,
}

/// One per computer. The lock is held while connecting, so nobody connects twice.
static SLOTS: LazyLock<Mutex<HashMap<Host, Arc<Mutex<Slot>>>>> = LazyLock::new(Mutex::default);

fn slot(host: &Host) -> Arc<Mutex<Slot>> {
    let mut slots = SLOTS.lock().expect("not poisoned");
    slots.entry(host.clone()).or_default().clone()
}

impl Link {
    fn send(&self, message: &Down) {
        let line = serde_json::to_string(message).expect("messages are plain data");
        let _ = self.lines.send(line);
    }

    /// Whoever still waits learns that there will be no answer.
    fn end(&self, host: &Host) {
        self.alive.store(false, Ordering::SeqCst);
        self.waiting.lock().expect("not poisoned").clear();
        let sessions = std::mem::take(&mut *self.sessions.lock().expect("not poisoned"));
        for events in sessions.into_values() {
            let _ = events.send(Event::Stopped {
                error: Some(lost(host)),
            });
        }
    }

    fn receive(&self, line: &str) {
        match serde_json::from_str(line) {
            Ok(Up::Answer { id, answer }) => {
                if let Some(to) = self.waiting.lock().expect("not poisoned").remove(&id) {
                    let _ = to.send(answer);
                }
            }
            Ok(Up::Event { session, event }) => {
                let mut sessions = self.sessions.lock().expect("not poisoned");
                let last = matches!(event, Event::Stopped { .. });
                if let Some(to) = sessions.get(&session) {
                    let _ = to.send(event);
                }
                if last {
                    sessions.remove(&session);
                }
            }
            Err(error) => log::warn!("the server said something unknown: {error}"),
        }
    }
}

fn lost(host: &Host) -> String {
    format!(
        "The connection to {} was lost. Send a message to go on.",
        host.name()
    )
}

/// The program for the other computer, by what `uname -sm` says there.
struct Program {
    machine: &'static str,
    /// From its content, so that every build gets its own.
    version: String,
    bytes: Vec<u8>,
}

fn programs() -> Result<Vec<Program>> {
    let own = std::env::current_exe()?;
    let own = own.parent().unwrap_or(Path::new("/"));
    let mut found = Vec::new();
    for (machine, architecture) in [("Linux x86_64", "x86_64"), ("Linux aarch64", "aarch64")] {
        let file = format!("debil-server-{architecture}");
        let mut places = vec![own.join(&file)];
        if let Some(dir) = std::env::var_os("DEBIL_SERVER_DIR") {
            places.insert(0, PathBuf::from(dir).join(&file));
        }
        // How cargo leaves it, next to a debug or release build of the app.
        for dir in own.ancestors().take(3) {
            let target = format!("{architecture}-unknown-linux-musl/release/debil-server");
            places.push(dir.join(target));
        }
        let Some(place) = places.into_iter().find(|p| p.is_file()) else {
            continue;
        };
        let bytes = std::fs::read(&place).with_context(|| place.display().to_string())?;
        let digest = Sha256::digest(&bytes);
        let version = digest.iter().take(8);
        found.push(Program {
            machine,
            version: version.map(|b| format!("{b:02x}")).collect(),
            bytes,
        });
    }
    ensure!(
        !found.is_empty(),
        "debil-server-x86_64 is missing. It belongs next to the app."
    );
    Ok(found)
}

pub(crate) fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

static FORWARD: AtomicBool = AtomicBool::new(false);

/// Whether programs on a server may use the ssh keys of this computer. Off leaves it to the
/// settings of ssh.
pub fn forward_agent(on: bool) {
    FORWARD.store(on, Ordering::Relaxed);
}

static LOG: OnceLock<PathBuf> = OnceLock::new();

/// Keeps what ssh, containers and their builds say in this file.
pub fn log_to(file: PathBuf) {
    let _ = LOG.set(file);
}

pub(crate) fn note(text: &str) {
    let Some(file) = LOG.get() else { return };
    // Older things are of no use any more.
    if file.metadata().is_ok_and(|m| m.len() > 1_000_000) {
        let _ = std::fs::remove_file(file);
    }
    let open = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(file);
    if let Err(error) = open.and_then(|mut file| writeln!(file, "{text}")) {
        log::warn!("{}: {error}", file.display());
    }
}

/// What a connection is for.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    /// The first one, which the others share.
    Server,
    Terminal,
    Program,
    /// The first connection also leads a port here to one there.
    Forward(u16, u16),
}

/// `ssh` with what every connection needs, up to the name of the server.
fn ssh(host: &Host, purpose: Use) -> std::process::Command {
    let mut command = std::process::Command::new("ssh");
    let name = host.name();
    let (name, port) = match name.rsplit_once(':') {
        Some((rest, port))
            if !rest.contains(':') && !port.is_empty() && port.parse::<u16>().is_ok() =>
        {
            (rest, Some(port))
        }
        _ => (name, None),
    };
    // Others go through the connection that is already there, without signing in again.
    if let Some(dir) = control_dir() {
        let master = if purpose == Use::Server { "auto" } else { "no" };
        command
            .arg(format!("-oControlMaster={master}"))
            .arg(format!("-oControlPath={}/%C", dir.display()));
    }
    command.args([
        "-oConnectTimeout=15",
        "-oServerAliveInterval=15",
        "-oServerAliveCountMax=3",
    ]);
    if FORWARD.load(Ordering::Relaxed) {
        command.arg("-A");
    }
    if let Use::Forward(here, port) = purpose {
        let way = format!("127.0.0.1:{here}:localhost:{port}");
        command.args(["-O", "forward", "-L", &way]);
    } else if purpose != Use::Server {
        // Ports are forwarded by the first connection already.
        command.arg("-oClearAllForwardings=yes");
    }
    if purpose == Use::Terminal {
        command.arg("-tt");
    } else {
        command.arg("-T");
        // Only the first connection has to sign in.
        if purpose != Use::Server || !crate::askpass::prepare(&mut command, host.name()) {
            // Nobody could answer a question.
            command.arg("-oBatchMode=yes");
        }
    }
    if let Some(port) = port {
        command.args(["-p", port]);
    }
    command.args(["--", name]);
    command
}

/// Runs a script on another computer.
fn reach(host: &Host, purpose: Use, script: &str) -> std::process::Command {
    if !host.is_container() {
        let mut command = ssh(host, purpose);
        // Whatever the shell of that person is.
        command.arg(format!("exec sh -c {}", quoted(script)));
        return command;
    }
    let mut command = std::process::Command::new(crate::container::program());
    command.args(["exec", "-i"]);
    if purpose == Use::Terminal {
        command.args(["-t", "-e", "TERM=xterm-256color"]);
    }
    let name = match host.name().rsplit_once('@') {
        Some((user, name)) => {
            command.args(["-u", user]);
            name
        }
        None => host.name(),
    };
    command.args([name, "sh", "-c"]);
    let set = crate::container::environment(name);
    command.arg(format!("{SHELL}{set}{script}"));
    command
}

/// Nobody signs in to a container, so nobody has set this.
const SHELL: &str = "[ -n \"$SHELL\" ] || \
    SHELL=$(sed -n \"s|^[^:]*:[^:]*:$(id -u):.*:||p\" /etc/passwd | head -n 1); \
    [ -x \"$SHELL\" ] || SHELL=/bin/sh; export SHELL; ";

/// Only we may use the connections in here.
pub(crate) fn control_dir() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
            Some(base) => PathBuf::from(base).join("debil-ssh"),
            None => crate::config::home().join(".cache/debil/ssh"),
        };
        std::fs::create_dir_all(&dir).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let only_us = std::fs::Permissions::from_mode(0o700);
            std::fs::set_permissions(&dir, only_us).ok()?;
        }
        // The name of a socket cannot be longer than about a hundred bytes.
        (dir.as_os_str().len() < 50).then_some(dir)
    })
    .clone()
}

/// A program and its arguments that show a shell in a folder of another computer.
pub fn terminal(dir: &Path) -> Option<(String, Vec<String>)> {
    let (host, dir) = split(dir)?;
    let start = format!(
        "cd {} && exec \"${{SHELL:-sh}}\" -l",
        quoted(&dir.to_string_lossy())
    );
    Some(spelled(&reach(&host, Use::Terminal, &start)))
}

/// What starts the first of some programs that is installed on another computer, in a
/// folder of it. It ends with 127 if there is none. `tools` is a folder with programs of the
/// project itself, which go first.
pub fn program(dir: &Path, tools: &str, choices: &[Vec<String>]) -> Option<(String, Vec<String>)> {
    let (host, dir) = split(dir)?;
    let mut start = format!(
        "cd {} || exit 1; PATH=\"$PWD/{tools}:$PATH\"; ",
        quoted(&dir.to_string_lossy())
    );
    for choice in choices {
        let words: Vec<_> = choice.iter().map(|word| quoted(word)).collect();
        let (name, words) = (&words[0], words.join(" "));
        start += &format!("command -v {name} >/dev/null && exec {words}; ");
    }
    start += "exit 127";
    // The shell of that person knows where their programs are.
    let login = format!("exec sh -c {}", quoted(&start));
    let outer = format!("exec \"${{SHELL:-sh}}\" -lc {}", quoted(&login));
    Some(spelled(&reach(&host, Use::Program, &outer)))
}

/// Starts the debugger part of `debil-server` where a folder is.
pub fn debugger(dir: &Path) -> Result<std::process::Command> {
    let (host, dir) = split(dir).context("this folder is on this computer")?;
    // Copies the server there if it has to.
    let _: bool = host.call("is_dir", (&dir,))?;
    part(&host, "debug")
}

/// Another part of `debil-server`, which has to be there already.
fn part(host: &Host, words: &str) -> Result<std::process::Command> {
    let start = format!("{} {words}", script(&programs()?));
    let login = format!("exec sh -c {}", quoted(&start));
    let outer = format!("exec \"${{SHELL:-sh}}\" -lc {}", quoted(&login));
    Ok(reach(host, Use::Program, &outer))
}

fn spelled(command: &std::process::Command) -> (String, Vec<String>) {
    let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
    let program = text(command.get_program());
    (program, command.get_args().map(text).collect())
}

/// Starts the server, after copying it there if that computer does not have all of this version.
/// Versions that nobody has started for a month are removed.
fn script(programs: &[Program]) -> String {
    let versions: String = programs
        .iter()
        .map(|p| format!("\"{}\") v={} s={};; ", p.machine, p.version, p.bytes.len()))
        .collect();
    format!(
        "m=$(uname -sm); \
         case \"$m\" in {versions}*) echo \"debil has no server part for $m\" >&2; exit 1;; esac; \
         d=\"${{XDG_CACHE_HOME:-$HOME/.cache}}/debil\"; f=\"$d/server-$v\"; \
         whole() {{ [ -f \"$1\" ] && [ \"$(wc -c < \"$1\")\" -eq \"$s\" ]; }}; \
         if ! whole \"$f\"; then \
           p=\"$f.$$\"; \
           mkdir -p \"$d\" || exit 1; \
           echo \"debil-need $v\"; \
           read -r size || exit 1; \
           head -c \"$size\" > \"$p\" && chmod 700 \"$p\" || {{ rm -f \"$p\"; exit 1; }}; \
           whole \"$p\" || {{ rm -f \"$p\"; echo 'The copy of debil-server was cut short.' >&2; exit 1; }}; \
           mv \"$p\" \"$f\" || exit 1; \
           find \"$d\" -name 'server-*' -mtime +30 -exec rm -f {{}} + 2>/dev/null; \
         fi; \
         touch \"$f\" 2>/dev/null; \
         exec \"$f\""
    )
}

fn connect(host: &Host) -> Result<Arc<Link>> {
    let programs = programs()?;
    if host.is_container() {
        crate::container::wake(host.name())?;
    }
    let mut command = reach(host, Use::Server, &script(&programs));
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| {
            let program = command.get_program().to_string_lossy();
            format!("{program} could not be started")
        })?;
    let mut input = child.stdin.take().context("no input")?;
    let output = child.stdout.take().context("no output")?;
    let mut problems = child.stderr.take().context("no messages")?;
    let said = Arc::new(Mutex::new(Vec::new()));
    let (noted, closed) = mpsc::channel::<()>();
    std::thread::spawn({
        let said = said.clone();
        move || {
            let _noted = noted;
            let mut part = [0; 4096];
            while let Ok(count @ 1..) = problems.read(&mut part) {
                let mut said = said.lock().expect("not poisoned");
                said.extend_from_slice(&part[..count]);
                let extra = said.len().saturating_sub(16_000);
                said.drain(..extra);
            }
        }
    });
    let (ready, started) = mpsc::channel();
    std::thread::spawn(move || {
        let mut output = BufReader::new(output);
        let copied = || drop(ready.send(None));
        let result = begin(&mut input, &mut output, &programs, copied);
        let _ = ready.send(Some(result.map(|()| (input, output))));
    });
    // Only time in which nothing happens counts. A copy over a slow line may take longer.
    let started = loop {
        match started.recv_timeout(CONNECT) {
            Ok(None) => {}
            Ok(Some(result)) => break result,
            Err(mpsc::RecvTimeoutError::Timeout) if crate::askpass::is_asking() => {}
            Err(_) => break Err(anyhow!("it did not answer in time")),
        }
    };
    let (input, output) = match started {
        Ok(streams) => streams,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = closed.recv_timeout(Duration::from_millis(500));
            let said = said.lock().expect("not poisoned");
            note(&format!(
                "{}\n{}",
                host.name(),
                String::from_utf8_lossy(&said).trim()
            ));
            bail!("{}", reason(host, &String::from_utf8_lossy(&said), &error));
        }
    };
    Ok(open(host.clone(), child, input, output))
}

/// What went wrong, with what to do about it where ssh does not say so.
fn reason(host: &Host, said: &str, error: &anyhow::Error) -> String {
    let name = host.name();
    let last = said.lines().map(str::trim).rfind(|l| !l.is_empty());
    let hint = if host.is_container() {
        String::new()
    } else if said.contains("IDENTIFICATION HAS CHANGED") {
        " It has another key than before, so it may not be the same server. If you know why, \
          remove the old key with `ssh-keygen -R` and connect again."
            .into()
    } else if said.contains("Host key verification failed") {
        " It was not confirmed that this is the right server.".into()
    } else if said.contains("Permission denied") {
        format!(" The server did not accept the key or password. Try `ssh {name}` in a terminal.")
    } else {
        String::new()
    };
    match last {
        Some(last) => format!("No connection to {name}: {last}{hint}"),
        None => format!("No connection to {name}: {error:#}"),
    }
}

/// Waits for the server to run, and copies it there if it is asked for.
fn begin(
    input: &mut ChildStdin,
    output: &mut BufReader<ChildStdout>,
    programs: &[Program],
    copied: impl Fn(),
) -> Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        if output.read_line(&mut line)? == 0 {
            bail!("it ended the connection");
        }
        // Anything else is what the profile of the shell prints.
        if line.trim() == crate::serve::READY {
            return Ok(());
        }
        if let Some(version) = line.trim().strip_prefix("debil-need ") {
            let mut programs = programs.iter();
            let program = programs.find(|p| p.version == version);
            let bytes = &program.context("it wants an unknown version")?.bytes;
            writeln!(input, "{}", bytes.len())?;
            for part in bytes.chunks(64 * 1024) {
                input.write_all(part)?;
                copied();
            }
            input.flush()?;
        }
    }
}

fn open(
    host: Host,
    mut child: std::process::Child,
    mut input: ChildStdin,
    output: BufReader<ChildStdout>,
) -> Arc<Link> {
    let (lines, queue) = mpsc::channel::<String>();
    let link = Arc::new(Link {
        lines,
        next: AtomicU64::new(1),
        waiting: Mutex::default(),
        sessions: Mutex::default(),
        alive: AtomicBool::new(true),
    });
    std::thread::spawn(move || {
        for line in queue {
            if writeln!(input, "{line}").is_err() {
                return;
            }
        }
    });
    let own = Arc::downgrade(&link);
    std::thread::spawn(move || {
        for line in output.lines() {
            let (Ok(line), Some(link)) = (line, own.upgrade()) else {
                break;
            };
            link.receive(&line);
        }
        if let Some(link) = own.upgrade() {
            link.end(&host);
        }
        let _ = child.kill();
        let _ = child.wait();
    });
    link
}

/// Carries one connection over the input and output of a program there.
fn lead(host: &Host, port: u16, stream: std::net::TcpStream) -> Result<()> {
    use std::process::Stdio;
    let mut child = part(host, &format!("connect {port}"))?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().context("it has no input")?;
    let mut output = BufReader::new(child.stdout.take().context("it has no output")?);
    let mut from = stream.try_clone()?;
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut from, &mut input);
    });
    let mut to = stream;
    std::thread::spawn(move || {
        // The profile of the shell may print something first, see `begin`.
        let mut line = String::new();
        while line.trim() != crate::serve::READY {
            line.clear();
            if output.read_line(&mut line).unwrap_or_default() == 0 {
                break;
            }
        }
        let _ = std::io::copy(&mut output, &mut to);
        // Also ends the other half, which waits for the page.
        let _ = to.shutdown(std::net::Shutdown::Both);
        let _ = child.kill();
        let _ = child.wait();
    });
    Ok(())
}

/// The other end of `lead`: what comes in goes to a port of this computer.
pub fn connect_port(port: u16) -> Result<()> {
    let mut stream = std::net::TcpStream::connect(("localhost", port))?;
    let mut to = stream.try_clone()?;
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut to);
        let _ = to.shutdown(std::net::Shutdown::Write);
    });
    // Without a buffer that would keep the last bytes of an answer.
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", crate::serve::READY)?;
    out.flush()?;
    let mut part = [0; 1 << 16];
    loop {
        let size = std::io::Read::read(&mut stream, &mut part)?;
        if size == 0 {
            return Ok(());
        }
        out.write_all(&part[..size])?;
        out.flush()?;
    }
}

impl Host {
    /// Connects if that has not happened yet. The thread of the window gets an error instead.
    fn link(&self) -> Result<Arc<Link>> {
        let slot = slot(self);
        let mut slot = match IN_WINDOW.get() {
            true => (slot.try_lock()).map_err(|_| anyhow!("{} is busy", self.name()))?,
            false => slot.lock().expect("not poisoned"),
        };
        if let Some(link) = &slot.link
            && link.alive.load(Ordering::SeqCst)
        {
            return Ok(link.clone());
        }
        if let Some((when, error)) = &slot.failed
            && when.elapsed() < FAILED
        {
            bail!("{error}");
        }
        ensure!(!IN_WINDOW.get(), "{} is not connected yet", self.name());
        match connect(self) {
            Ok(link) => {
                slot.link = Some(link.clone());
                slot.failed = None;
                Ok(link)
            }
            Err(error) => {
                slot.link = None;
                slot.failed = Some((Instant::now(), format!("{error:#}")));
                Err(error)
            }
        }
    }

    /// Leads a port of this computer to one over there. The computer has to be connected.
    pub fn forward(&self, here: u16, port: u16) -> Result<()> {
        if !self.is_container() && control_dir().is_some() {
            let done = ssh(self, Use::Forward(here, port)).output()?;
            if done.status.success() {
                return Ok(());
            }
            note(&String::from_utf8_lossy(&done.stderr));
        }
        // Without a shared connection each one of the page gets a program of its own.
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, here))?;
        let host = self.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if let Err(error) = lead(&host, port, stream) {
                    note(&format!("port {port} of {}: {error:#}", host.name()));
                }
            }
        });
        Ok(())
    }

    pub fn is_connected(&self) -> bool {
        let slot = slot(self);
        let slot = slot.try_lock();
        slot.is_ok_and(|s| {
            let link = s.link.as_ref();
            link.is_some_and(|l| l.alive.load(Ordering::SeqCst))
        })
    }

    /// Runs one of the functions in `serve::answer` over there. Paths of that computer may be
    /// given as we write them; what comes back has its own.
    pub fn call<T: DeserializeOwned>(&self, name: &str, args: impl Serialize) -> Result<T> {
        let link = self.link()?;
        let mut args = serde_json::to_value(args)?;
        there(&mut args, &self.prefix());
        let id = link.next.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = mpsc::channel();
        link.waiting
            .lock()
            .expect("not poisoned")
            .insert(id, answer);
        link.send(&Down::Call {
            id,
            name: name.into(),
            args,
        });
        // It may have ended between the check and our entry in the list.
        if !link.alive.load(Ordering::SeqCst) {
            bail!("{}", lost(self));
        }
        let wait = if IN_WINDOW.get() { WINDOW } else { LONGEST };
        match answered.recv_timeout(wait) {
            Ok(Ok(value)) => Ok(serde_json::from_value(value)?),
            Ok(Err(error)) => bail!("{error}"),
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!("{}", lost(self)),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                link.waiting.lock().expect("not poisoned").remove(&id);
                bail!("{} did not answer in time", self.name())
            }
        }
    }
}

/// Paths as they are called on the other computer, wherever they are in a message.
fn there(value: &mut serde_json::Value, prefix: &str) {
    use serde_json::Value;
    match value {
        Value::String(text) if text.contains(prefix) => *text = text.replace(prefix, "/"),
        Value::Array(list) => list.iter_mut().for_each(|v| there(v, prefix)),
        Value::Object(fields) => fields.values_mut().for_each(|v| there(v, prefix)),
        _ => {}
    }
}

// ---- Sessions ----

/// Runs a session on the computer its folder is on.
pub(crate) async fn relay(
    host: Host,
    spec: SessionSpec,
    mut commands: UnboundedReceiver<Command>,
    events: UnboundedSender<Event>,
    mut stopped: watch::Receiver<bool>,
) {
    let stop = |error: Option<String>| {
        let _ = events.send(Event::Stopped { error });
    };
    // Nothing starts before the first message, so a window full of sessions connects to nobody.
    let mut early = Vec::new();
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Shutdown) | None => return stop(None),
                Some(command) => {
                    let first = matches!(command, Command::Prompt(_));
                    early.push(command);
                    if first {
                        break;
                    }
                }
            },
            _ = stopped.wait_for(|s| *s) => return stop(None),
        }
    }
    let prepared = tokio::task::spawn_blocking({
        let (host, spec) = (host.clone(), spec.clone());
        move || {
            let link = host.link()?;
            // Its servers are asked for here, as only we can renew a sign-in.
            let servers = crate::customize::load(&spec.cwd, spec.trusted).servers;
            anyhow::Ok((link, servers))
        }
    });
    let (link, servers) = tokio::select! {
        prepared = prepared => match prepared {
            Ok(Ok(prepared)) => prepared,
            Ok(Err(error)) => return stop(Some(format!("{error:#}"))),
            Err(error) => return stop(Some(error.to_string())),
        },
        _ = stopped.wait_for(|s| *s) => return stop(None),
    };
    let used = servers.into_iter().filter(|s| !s.config.disabled);
    let mut servers: Vec<_> = used.filter(|_| !spec.clean && !spec.short).collect();
    for server in &mut servers {
        if let Ok(config) = server.config.ready(&spec.cwd) {
            server.config = config;
        }
    }
    {
        let renewed = crate::provider::renew_logins(&spec.logins, &servers);
        tokio::pin!(renewed);
        loop {
            tokio::select! {
                _ = &mut renewed => break,
                command = commands.recv() => match command {
                    Some(Command::Shutdown | Command::Interrupt) | None => return stop(None),
                    Some(command) => early.push(command),
                },
                _ = stopped.wait_for(|s| *s) => return stop(None),
            }
        }
    }
    let urls = servers.into_iter().map(|server| server.config.url);
    let logins: BTreeMap<_, _> = urls
        .filter_map(|url| Some((url.clone(), spec.logins.access(&url)?)))
        .collect();
    let mut rules = spec.rules.for_project(&spec.project);
    let id = link.next.fetch_add(1, Ordering::Relaxed);
    let (event_tx, mut received) = unbounded_channel();
    link.sessions
        .lock()
        .expect("not poisoned")
        .insert(id, event_tx);
    let send = |message: Down| {
        let mut value = serde_json::to_value(message).expect("messages are plain data");
        there(&mut value, &host.prefix());
        let _ = link.lines.send(value.to_string());
    };
    send(Down::Start {
        session: id,
        start: Box::new(Start::new(&spec, rules.clone(), logins)),
    });
    for command in early {
        send(Down::command(id, command, &events));
    }
    if !link.alive.load(Ordering::SeqCst) {
        return stop(Some(lost(&host)));
    }
    let mut deadline = None;
    loop {
        tokio::select! {
            biased;
            event = received.recv() => {
                let Some(event) = event else { return stop(Some(lost(&host))) };
                let last = matches!(event, Event::Stopped { .. });
                let _ = events.send(here(event, &host));
                if last {
                    return;
                }
            }
            command = commands.recv(), if deadline.is_none() => {
                // A person may have allowed something for good before answering.
                let now = spec.rules.for_project(&spec.project);
                if now != rules {
                    rules = now;
                    send(Down::Rules { session: id, rules: rules.clone() });
                }
                let command = command.unwrap_or(Command::Shutdown);
                if command == Command::Shutdown {
                    deadline = Some(tokio::time::Instant::now() + EXIT);
                }
                send(Down::command(id, command, &events));
            }
            _ = stopped.wait_for(|s| *s), if deadline.is_none() => {
                deadline = Some(tokio::time::Instant::now() + EXIT);
                send(Down::command(id, Command::Shutdown, &events));
            }
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(tokio::time::Instant::now)), if deadline.is_some() => {
                link.sessions.lock().expect("not poisoned").remove(&id);
                return stop(None);
            }
        }
    }
}

/// An event with the paths that we use as such, as we write them.
fn here(event: Event, host: &Host) -> Event {
    use crate::event::RequestKind;
    let ours = |path: &mut String| {
        if path.starts_with('/') {
            *path = host.join(&*path).to_string_lossy().into_owned();
        }
    };
    match event {
        Event::Snapshot { dir, tree } => Event::Snapshot {
            dir: host.join(dir),
            tree,
        },
        Event::Request(mut request) => {
            match &mut request.kind {
                RequestKind::Edit { paths, .. } => paths.iter_mut().for_each(ours),
                RequestKind::Read { path } => ours(path),
                _ => {}
            }
            Event::Request(request)
        }
        event => event,
    }
}

// ---- Files ----

pub fn is_dir(path: &Path) -> bool {
    folder(path).unwrap_or(false)
}

/// Whether it is a folder. An error means that the other computer could not be asked.
pub fn folder(path: &Path) -> Result<bool> {
    match of(path) {
        Some(host) => host.call("is_dir", (path,)),
        None => Ok(path.is_dir()),
    }
}

/// For a folder that was fine before. One on another computer may not be reachable yet.
pub fn may_be_dir(path: &Path) -> bool {
    of(path).is_some() || path.is_dir()
}

/// What is known about files that a conversation mentions, and what is still being asked.
#[derive(Default)]
struct Mentioned {
    known: HashMap<PathBuf, (bool, Instant)>,
    asked: Vec<PathBuf>,
}

static MENTIONED: LazyLock<Mutex<Mentioned>> = LazyLock::new(Mutex::default);
const FRESH: Duration = Duration::from_secs(30);

/// Like `is_file`, but never waits: for another computer, it says no until it has an answer.
pub fn is_file_by_now(path: &Path) -> bool {
    let Some(host) = of(path) else {
        return path.is_file();
    };
    let mut mentioned = MENTIONED.lock().expect("not poisoned");
    let known = mentioned.known.get(path).copied();
    let old = known.is_none_or(|(_, when)| when.elapsed() > FRESH);
    if old && host.is_connected() && !mentioned.asked.iter().any(|p| p == path) {
        mentioned.asked.push(path.into());
        // The first one asks for all that come up until it gets to run.
        if mentioned.asked.len() == 1 {
            std::thread::spawn(ask_for_files);
        }
    }
    known.is_some_and(|(is, _)| is)
}

/// Whether `is_file_by_now` may soon say something else.
pub fn is_asking() -> bool {
    !MENTIONED.lock().expect("not poisoned").asked.is_empty()
}

fn ask_for_files() {
    std::thread::sleep(Duration::from_millis(30));
    let mut done = 0;
    loop {
        let paths = MENTIONED.lock().expect("not poisoned").asked[done..].to_vec();
        if paths.is_empty() {
            // Only cleared once all of it is known, so that one thread asks at a time.
            break;
        }
        let mut by_host: BTreeMap<Host, Vec<PathBuf>> = BTreeMap::new();
        done += paths.len();
        for path in paths {
            if let Some(host) = of(&path) {
                by_host.entry(host).or_default().push(path);
            }
        }
        for (host, paths) in by_host {
            let answers: Vec<bool> = host.call("are_files", (&paths,)).unwrap_or_default();
            let answers = answers.into_iter().chain(std::iter::repeat(false));
            let mut mentioned = MENTIONED.lock().expect("not poisoned");
            for (path, is) in paths.into_iter().zip(answers) {
                mentioned.known.insert(path, (is, Instant::now()));
            }
        }
    }
    MENTIONED.lock().expect("not poisoned").asked.clear();
}

pub fn is_file(path: &Path) -> bool {
    match of(path) {
        Some(host) => host.call("is_file", (path,)).unwrap_or(false),
        None => path.is_file(),
    }
}

pub fn exists(path: &Path) -> bool {
    match of(path) {
        Some(host) => host.call("exists", (path,)).unwrap_or(false),
        None => path.exists(),
    }
}

/// The real path. On another computer, `~` at the start is the home folder there.
pub fn canonicalize(path: &Path) -> Result<PathBuf> {
    match of(path) {
        Some(host) => (host.call::<PathBuf>("canonicalize", (path,))).map(|p| host.join(p)),
        None => Ok(path.canonicalize()?),
    }
}

pub fn read(path: &Path) -> Result<Vec<u8>> {
    use base64::Engine as _;
    let Some(host) = of(path) else {
        return Ok(std::fs::read(path)?);
    };
    let text: String = host.call("read", (path,))?;
    Ok(base64::engine::general_purpose::STANDARD.decode(text)?)
}

pub fn read_to_string(path: &Path) -> Result<String> {
    Ok(String::from_utf8(read(path)?)?)
}

/// Creates the folder of the file if needed.
pub fn write(path: &Path, bytes: impl AsRef<[u8]>) -> Result<()> {
    use base64::Engine as _;
    if let Some(host) = of(path) {
        let text = base64::engine::general_purpose::STANDARD.encode(bytes);
        return host.call("write", (path, text));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    Ok(std::fs::write(path, bytes)?)
}

/// Makes an empty file, and the folders it is in.
pub fn create(path: &Path) -> Result<()> {
    if let Some(host) = of(path) {
        return host.call("create", (path,));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::File::create_new(path)?;
    Ok(())
}

pub fn create_dir(path: &Path) -> Result<()> {
    if let Some(host) = of(path) {
        return host.call("create_dir", (path,));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    Ok(std::fs::create_dir(path)?)
}

/// Copies a file. What is already at the new place stays, and this fails.
pub fn copy(from: &Path, to: &Path) -> Result<()> {
    if of(from).is_some() {
        let bytes = read(from)?;
        create(to)?;
        return write(to, bytes);
    }
    create(to)?;
    std::fs::copy(from, to)?;
    Ok(())
}

/// Moves a file or a folder. What is already at the new place stays, and this fails.
pub fn rename(from: &Path, to: &Path) -> Result<()> {
    if let Some(host) = of(from) {
        return host.call("rename", (from, to));
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // On disks that take `A` and `a` for the same name, the other one is this file.
    let same = || Ok::<_, std::io::Error>(from.canonicalize()? == to.canonicalize()?);
    if to.symlink_metadata().is_ok() && !same().unwrap_or(false) {
        bail!("{} already exists", to.display());
    }
    Ok(std::fs::rename(from, to)?)
}

/// Deletes a file, or a folder with all that is in it. Of a link only the link itself.
pub fn remove(path: &Path) -> Result<()> {
    if let Some(host) = of(path) {
        return host.call("remove", (path,));
    }
    match path.symlink_metadata()?.is_dir() {
        true => std::fs::remove_dir_all(path)?,
        false => std::fs::remove_file(path)?,
    }
    Ok(())
}

pub fn size(path: &Path) -> Result<u64> {
    match of(path) {
        Some(host) => host.call("size", (path,)),
        None => Ok(path.metadata()?.len()),
    }
}

/// Changes when somebody writes to the file.
pub fn stamp(path: &Path) -> Result<(u64, u64)> {
    if let Some(host) = of(path) {
        return host.call("stamp", (path,));
    }
    let about = path.metadata()?;
    let since = about.modified()?.duration_since(std::time::UNIX_EPOCH);
    Ok((since.unwrap_or_default().as_nanos() as u64, about.len()))
}

/// Names of the folders in a folder, those that start with a dot last.
pub fn folders(path: &Path) -> Result<Vec<String>> {
    if let Some(host) = of(path) {
        return host.call("folders", (path,));
    }
    let entries = std::fs::read_dir(path)?.flatten();
    let mut names: Vec<String> = entries
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by_key(|n| (n.starts_with('.'), n.to_lowercase()));
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_tells_its_computer() {
        let host = Host::ssh("me@server:2222").unwrap();
        let far = host.join("/srv/a");
        assert_eq!(from_shown(Path::new(&shown(&far))), Some(far));
        assert_eq!(from_shown(Path::new("/tmp/a:/b")), None);
        let path = host.join("/home/me/app");
        assert_eq!(path, Path::new("/ssh:me@server:2222/home/me/app"));
        assert_eq!(
            split(&path),
            Some((host.clone(), PathBuf::from("/home/me/app")))
        );
        assert_eq!(split(&path.join("src/a.rs")).unwrap().0, host);
        assert_eq!(shown(&path), "me@server:2222:/home/me/app");
        assert_eq!(split(Path::new("/home/me")), None);
        assert_eq!(split(Path::new("ssh:x/y")), None);
        for bad in ["", "-oProxyCommand=x", "me@-x", "a b", "a/b", "a;b"] {
            assert!(Host::ssh(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn files_are_made_moved_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        create(&at("new/a")).unwrap();
        assert!(create(&at("new/a")).is_err());
        std::fs::write(at("new/a"), "text").unwrap();
        std::fs::write(at("b"), "other").unwrap();
        // Another file is never lost.
        assert!(rename(&at("new/a"), &at("b")).is_err());
        assert_eq!(std::fs::read_to_string(at("b")).unwrap(), "other");
        rename(&at("new/a"), &at("c/d")).unwrap();
        assert_eq!(std::fs::read_to_string(at("c/d")).unwrap(), "text");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(at("c"), at("link")).unwrap();
            remove(&at("link")).unwrap();
            assert!(at("c/d").exists());
        }
        remove(&at("c")).unwrap();
        assert!(!at("c").exists());
        assert!(remove(&at("c")).is_err());
    }

    #[test]
    fn a_container_is_a_computer_too() {
        let host = Host::container("me@app_dev-1").unwrap();
        let path = host.join("/work/a.rs");
        assert_eq!(path, Path::new("/docker:me@app_dev-1/work/a.rs"));
        assert_eq!(split(&path), Some((host, "/work/a.rs".into())));
        assert_eq!(shown(&path), "docker:me@app_dev-1:/work/a.rs");
        assert_eq!(from_shown(Path::new(&shown(&path))), Some(path.clone()));
        let port = from_shown(Path::new("docker:2222:/a")).unwrap();
        assert_eq!(port, Path::new("/ssh:docker:2222/a"));
        assert!(Host::container("-v/:/host").is_err() && Host::container("a b").is_err());
        let (_, args) = terminal(Path::new("/docker:me@app_dev-1/work")).unwrap();
        let start = [
            "exec",
            "-i",
            "-t",
            "-e",
            "TERM=xterm-256color",
            "-u",
            "me",
            "app_dev-1",
        ];
        assert_eq!(args[..8], start);
    }

    #[test]
    fn reads_names_from_the_ssh_settings() {
        let dir = tempfile::tempdir().unwrap();
        let put = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
        put(
            "config",
            "Host work build-*\n  HostName 10.0.0.1\nInclude more-*.conf config\nhost *\n\
             Host=me home !x\nHost work\n",
        );
        put("more-1.conf", "Host \"inner\"\n");
        put("other.conf", "Host unused\n");
        let mut found = Vec::new();
        names(&dir.path().join("config"), dir.path(), 0, &mut found);
        assert_eq!(found, ["work", "inner", "me", "home"]);
    }

    /// Runs the script the way ssh does, with a server that is only a text.
    #[cfg(unix)]
    #[test]
    fn a_copy_that_was_cut_short_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let system = std::process::Command::new("uname").arg("-sm").output();
        let machine = String::from_utf8(system.unwrap().stdout).unwrap();
        let bytes = b"#!/bin/sh\necho it runs\n".to_vec();
        let program = Program {
            machine: Box::leak(machine.trim().to_owned().into_boxed_str()),
            version: "v1".into(),
            bytes: bytes.clone(),
        };
        let start = |input: Vec<u8>| {
            let mut child = std::process::Command::new("sh")
                .arg("-c")
                .arg(script(std::slice::from_ref(&program)))
                .env("XDG_CACHE_HOME", dir.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let _ = child.stdin.take().unwrap().write_all(&input);
            let done = child.wait_with_output().unwrap();
            let text = |bytes| String::from_utf8(bytes).unwrap();
            (text(done.stdout), text(done.stderr))
        };
        let whole = [format!("{}\n", bytes.len()).into_bytes(), bytes.clone()].concat();
        let file = dir.path().join("debil/server-v1");
        let (_, error) = start(whole[..whole.len() - 5].to_vec());
        assert!(error.contains("cut short"), "{error}");
        let left = std::fs::read_dir(dir.path().join("debil")).unwrap().count();
        assert_eq!(left, 0, "nothing stays of it");

        // What an older version of the app has left there.
        std::fs::write(&file, &bytes[..5]).unwrap();
        assert_eq!(start(whole.clone()).0, "debil-need v1\nit runs\n");
        assert_eq!(start(vec![]).0, "it runs\n", "it is there now");
    }

    #[test]
    fn paths_are_translated_both_ways() {
        let host = Host::ssh("s").unwrap();
        let mut value = serde_json::json!({
            "a": ["/ssh:s/home/x"], "text": "see /ssh:s/etc/y and /ssh:other/z"
        });
        there(&mut value, &host.prefix());
        assert_eq!(
            value,
            serde_json::json!({ "a": ["/home/x"], "text": "see /etc/y and /ssh:other/z" })
        );
    }
}
