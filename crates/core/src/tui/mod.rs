//! One terminal program beside each session, on a screen that the person and the agent share.
//!
//! Starting one is running a command, with the same questions, rules and sandbox. What is typed
//! into it afterwards is a permission of its own, since a program can run what it is told to.

pub mod keys;
#[cfg(unix)]
pub mod pty;
pub mod screen;

use crate::event::{Tool, ToolKind};
use crate::process::ends_of;
use crate::provider::SessionSpec;
use crate::rules::{Effect, Subject};
use crate::sandbox::Sandbox;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term, TermMode};
use anyhow::{Context as _, Result, bail, ensure};
use keys::Key;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::watch;

pub const NAME: &str = "terminal_app";
pub const LABEL: &str = "Terminal app";

/// A screen that has not changed for this long is what the program wanted to show.
const QUIET: Duration = Duration::from_millis(150);
/// Some programs take a while before they show anything.
const FIRST: Duration = Duration::from_secs(5);
/// Something may move there all the time.
const PATIENCE: Duration = Duration::from_millis(1500);
/// Between keys, so that a program sees them one by one.
const BETWEEN: Duration = Duration::from_millis(15);
const MOST_TOLD: usize = 40_000;

const OURS: &str = "The user started this program, so its screen may show what is theirs.";
const TYPING: &str = "A program can run commands for what is typed into it, and your rules for commands do not see them.";
const UNSURE: &str = "Other keys have changed the line, so your rules for commands cannot be checked before this Enter.";
const DOUBT: &str = "Nobody can tell which program gets these keys, and it may run them as commands.";
const RULED: &str = "A rule of yours asks about this command.";
const TAKEN: &str = "The user has taken over the program. You can read and wait, but not type until they hand it back.";
const SHELL: &str = "This is a shell or another prompt that runs what is typed. Use your tool for commands, which \
    follows the rules of the user.";
const ENDED: &str = "The program has ended. Use start.";
const NOTHING: &str = "No program was started here. Use start.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub columns: usize,
    pub rows: usize,
}

impl Size {
    pub fn new(columns: u64, rows: u64) -> Result<Self> {
        let fits = (2..=400).contains(&columns) && (1..=200).contains(&rows);
        ensure!(fits, "the size has to be between 2 × 1 and 400 × 200");
        Ok(Self { columns: columns as usize, rows: rows as usize })
    }
}

impl Default for Size {
    fn default() -> Self {
        Self { columns: 80, rows: 24 }
    }
}

impl std::fmt::Display for Size {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} × {}", self.columns, self.rows)
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

/// Passes on what a terminal has to answer.
#[derive(Clone)]
pub struct Proxy(pub UnboundedSender<Event>);

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

pub type Screen = Arc<FairMutex<Term<Proxy>>>;

/// How the program of a session stands.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub number: u64,
    pub command: String,
    pub size: Size,
    pub light: bool,
    /// The agent started it.
    pub agent: bool,
    /// The agent has used it.
    pub used: bool,
    /// The person has it for themselves.
    pub taken: bool,
    /// How it ended, in words.
    pub end: Option<String>,
}

struct Run {
    look: Look,
    light: Arc<AtomicBool>,
    screen: Screen,
    #[cfg(unix)]
    orders: UnboundedSender<pty::Order>,
    #[cfg(unix)]
    pid: Option<u32>,
    /// Closed when the program has ended.
    #[cfg(unix)]
    master: Option<Arc<tokio::io::unix::AsyncFd<std::fs::File>>>,
    /// The last question said that nobody can tell who gets the keys.
    doubt: bool,
    failed: bool,
    drawn: Instant,
    /// It has shown something.
    begun: bool,
    line: Line,
    /// Keeps the temporary folder of the sandbox.
    _sandbox: Option<Sandbox>,
}

pub struct Hub {
    runs: Mutex<HashMap<String, Run>>,
    counter: Mutex<u64>,
    light: AtomicBool,
    changed: watch::Sender<u64>,
    drawn: watch::Sender<u64>,
}

/// What is to be started, and for whom.
pub struct Start<'a> {
    pub command: &'a str,
    pub folder: &'a Path,
    pub size: Size,
    /// The palette, or the one from before.
    pub light: Option<bool>,
    pub agent: bool,
    pub remove_env: &'a [String],
    pub sandbox: Option<&'a Sandbox>,
}

/// What stands before an action of an agent.
#[derive(Debug, PartialEq)]
pub struct Wish {
    /// The run it is about. By the time of the answer it may be another one.
    pub number: u64,
    pub free: bool,
    pub subject: String,
    pub title: &'static str,
    pub reason: &'static str,
    pub detail: String,
    /// A rule about commands that what is typed looks like. It goes before the other ones.
    pub rule: Option<Effect>,
}

/// One thing an agent types.
enum Stroke {
    /// Without a line break, or nothing but one.
    Text(String),
    Key(Key),
}

impl Stroke {
    /// Whether a prompt would run its line now.
    fn enters(&self) -> bool {
        match self {
            Stroke::Text(text) => text == "\n",
            Stroke::Key(key) => {
                key.name == "enter" || key.held.control && matches!(key.name.as_str(), "j" | "m" | "o")
            }
        }
    }
}

fn strokes(args: &Value) -> Result<Vec<Stroke>> {
    if args["action"] == "type" {
        let text = args["text"].as_str().context("say which text")?.replace("\r\n", "\n");
        let strange = |c: char| c.is_control() && !matches!(c, '\n' | '\t');
        ensure!(!text.contains(strange), "use keys for control characters");
        let parts = text.split_inclusive('\n').flat_map(|line| match line.strip_suffix('\n') {
            Some(line) => [line, "\n"],
            None => [line, ""],
        });
        return Ok(parts.filter(|part| !part.is_empty()).map(|part| Stroke::Text(part.into())).collect());
    }
    let named = match &args["keys"] {
        Value::String(one) => vec![one.as_str()],
        Value::Array(all) => {
            all.iter().map(|key| key.as_str().context("keys are texts")).collect::<Result<_>>()?
        }
        _ => vec![],
    };
    ensure!(!named.is_empty(), "say which keys");
    ensure!(named.len() <= 200, "at most 200 keys at once");
    named.into_iter().map(|key| Ok(Stroke::Key(Key::parse(key)?))).collect()
}

/// What the agent has typed since the last Enter.
#[derive(Clone, Debug, Default, PartialEq)]
struct Line {
    text: String,
    /// Another key may have moved the cursor, or brought back or completed something.
    unsure: bool,
}

/// The lines that stand in a prompt after these strokes, with the unfinished one at the end.
fn typed_lines(before: &Line, strokes: &[Stroke]) -> Vec<Line> {
    let mut lines = vec![before.clone()];
    for stroke in strokes {
        let line = lines.last_mut().expect("there is always one");
        match stroke {
            Stroke::Text(text) => {
                line.unsure |= text.contains('\t');
                let mut parts = text.split('\n');
                line.text.push_str(parts.next().unwrap_or_default());
                lines.extend(parts.map(|text| Line { text: text.into(), unsure: text.contains('\t') }));
            }
            Stroke::Key(key) => match (key.name.as_str(), &key.typed) {
                ("enter", _) => lines.push(Line::default()),
                ("j" | "m" | "o", _) if key.held.control => lines.push(Line::default()),
                _ if key.held.control || key.held.alt => line.unsure = true,
                ("backspace", _) => drop(line.text.pop()),
                (_, Some(text)) => line.text.push_str(text),
                _ => line.unsure = true,
            },
        }
    }
    lines
}

/// Whether what is typed there would be run as commands. Programs that nobody can know, such as
/// an editor with a command line, are why every other one is asked about.
fn runs_what_is_typed(words: &[String]) -> bool {
    let Some((name, rest)) = words.split_first() else {
        return false;
    };
    let name = name.rsplit('/').next().unwrap_or(name).trim_start_matches('-');
    // `tmux: client` is the name it gives itself.
    let name = name.split([':', ' ']).next().unwrap_or(name);
    // On macOS the program of `python3` is `Python`.
    let name = name.to_ascii_lowercase();
    let name = name.as_str();
    let shell = matches!(
        name,
        "sh" | "bash" | "dash" | "ash" | "zsh" | "fish" | "ksh" | "mksh" | "tcsh" | "csh" | "nu" | "pwsh" | "elvish"
    );
    let prompt = ["python", "pypy", "ipython", "node", "irb", "lua", "ghci", "php", "deno", "bun"];
    let prompt = prompt.iter().any(|known| {
        let version = name.strip_prefix(known);
        version.is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.'))
    });
    let always = [
        "ssh", "mosh-client", "telnet", "su", "login", "tmux", "screen", "zellij", "gdb", "lldb", "jshell", "psql",
        "mysql", "mariadb", "sqlite3",
    ];
    if always.contains(&name) || name == "perl" && rest.iter().any(|word| word.starts_with("-d")) {
        return true;
    }
    if matches!(name, "docker" | "podman" | "nerdctl" | "kubectl" | "lxc" | "machinectl") {
        return rest.iter().any(|word| matches!(word.as_str(), "exec" | "run" | "attach" | "start" | "shell"));
    }
    if name == "busybox" {
        return runs_what_is_typed(rest);
    }
    if !shell && !prompt {
        return false;
    }
    let modules = ["code", "asyncio", "pdb", "IPython", "ptpython", "bpython", "sqlite3"];
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--interactive" | "repl" => return true,
            "--rcfile" | "--init-file" | "-o" | "+o" | "-O" | "+O" | "-X" | "-W" => drop(words.next()),
            "--eval" | "--print" => return false,
            joined if joined.starts_with("-W") || joined.starts_with("-X") => {}
            short if short.starts_with('-') && !short.starts_with("--") => {
                let code = if shell { &['c'][..] } else { &['c', 'm', 'e', 'p', 'r'][..] };
                let (flags, value) = match short[1..].split_once(code) {
                    // `bash -ci` has two flags, `python -ci` runs `i`.
                    Some((flags, value)) if !shell => (flags, Some(value)),
                    found => (&short[1..], found.map(|_| "")),
                };
                if flags.contains(if shell { &['i', 's'][..] } else { &['i'][..] }) {
                    return true;
                }
                if let Some(value) = value {
                    let module = if value.is_empty() { words.next().map_or("", |word| word) } else { value };
                    let module = short.contains('m') && modules.contains(&module);
                    return module || rest.iter().any(|word| word == "-i" || word == "--interactive");
                }
            }
            long if long.starts_with(['-', '+']) => {}
            // A script. After it nothing is for the shell.
            _ => return false,
        }
    }
    true
}

/// Fails if a prompt would get the keys. `false` if nobody can tell.
#[cfg(unix)]
fn no_prompt(readers: Option<Vec<pty::Reader>>) -> Result<bool> {
    let Some(readers) = readers else { return Ok(false) };
    let mut prompts = readers.iter().filter(|reader| runs_what_is_typed(&reader.words)).peekable();
    let none = prompts.peek().is_none();
    ensure!(prompts.all(|prompt| prompt.hidden), SHELL);
    Ok(none)
}

/// Whether an agent may start a program in the place of this one.
fn gives_way(look: Option<&Look>) -> Result<()> {
    if let Some(look) = look.filter(|look| look.end.is_none()) {
        ensure!(!look.taken, TAKEN);
        ensure!(look.agent, "The user runs “{}” here. Ask them to stop it first.", look.command);
    }
    Ok(())
}

impl Hub {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            runs: Mutex::default(),
            counter: Mutex::default(),
            light: AtomicBool::default(),
            changed: watch::channel(0).0,
            drawn: watch::channel(0).0,
        })
    }

    fn runs(&self) -> MutexGuard<'_, HashMap<String, Run>> {
        self.runs.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn change(&self) {
        self.changed.send_modify(|count| *count += 1);
        self.drawn.send_modify(|count| *count += 1);
    }

    /// Changes when a program starts, ends or is handed over.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Changes with everything a program draws as well.
    pub fn watch_screens(&self) -> watch::Receiver<u64> {
        self.drawn.subscribe()
    }

    /// The palette for programs that start in a session for the first time.
    pub fn set_light(&self, light: bool) {
        self.light.store(light, Ordering::Relaxed);
    }

    pub fn look(&self, session: &str) -> Option<Look> {
        self.runs().get(session).map(|run| run.look.clone())
    }

    pub fn screen(&self, session: &str) -> Option<Screen> {
        self.runs().get(session).map(|run| run.screen.clone())
    }

    /// Starts a program in the place of the one before.
    #[cfg(unix)]
    pub fn start(self: &Arc<Self>, session: &str, start: Start) -> Result<()> {
        ensure!(!start.command.trim().is_empty(), "say what to run");
        ensure!(
            crate::host::of(start.folder).is_none(),
            "This works only for folders on this computer."
        );
        let before = self.look(session);
        if start.agent {
            gives_way(before.as_ref())?;
        }
        let light = start.light.or(before.map(|look| look.light)).unwrap_or_else(|| self.light.load(Ordering::Relaxed));
        let pty = pty::spawn(
            start.command,
            start.folder,
            start.size,
            light,
            start.remove_env,
            start.sandbox,
        )?;
        let (proxy, asked) = pty::channel();
        let config = Config { scrolling_history: 1000, ..Config::default() };
        let screen = Arc::new(FairMutex::new(Term::new(config, &start.size, proxy)));
        let (orders, received) = unbounded_channel();
        let number = {
            let mut counter = self.counter.lock().unwrap_or_else(|e| e.into_inner());
            *counter += 1;
            *counter
        };
        let shared = Arc::new(AtomicBool::new(light));
        let run = Run {
            look: Look {
                number,
                command: start.command.trim().into(),
                size: start.size,
                light,
                agent: start.agent,
                used: start.agent,
                taken: false,
                end: None,
            },
            light: shared.clone(),
            screen: screen.clone(),
            orders,
            pid: pty.id(),
            master: Some(pty.master.clone()),
            doubt: false,
            failed: false,
            drawn: Instant::now(),
            begun: false,
            line: Line::default(),
            _sandbox: start.sandbox.map(|sandbox| sandbox.beside(&[])),
        };
        {
            let mut runs = self.runs();
            if start.agent {
                gives_way(runs.get(session).map(|run| &run.look))?;
            }
            // Without its orders the one before ends by itself.
            runs.insert(session.into(), run);
        }
        let who = (session.to_owned(), number);
        tokio::spawn(pty::drive(self.clone(), who, pty, screen, shared, start.size, (received, asked)));
        self.change();
        Ok(())
    }

    #[cfg(not(unix))]
    pub fn start(self: &Arc<Self>, _: &str, _: Start) -> Result<()> {
        bail!("Terminal programs work only on Linux and macOS.")
    }

    #[cfg(unix)]
    fn drew(&self, session: &str, number: u64) {
        if let Some(run) = self.runs().get_mut(session).filter(|run| run.look.number == number) {
            (run.drawn, run.begun) = (Instant::now(), true);
        }
        self.drawn.send_modify(|count| *count += 1);
    }

    #[cfg(unix)]
    fn ended(&self, session: &str, number: u64, code: Option<i32>, signal: Option<i32>) {
        if let Some(run) = self.runs().get_mut(session).filter(|run| run.look.number == number) {
            run.failed = code != Some(0);
            run.master = None;
            run.look.taken = false;
            run.look.end = Some(match (code, signal) {
                (Some(127), _) => "Ended with code 127: the program was not found".into(),
                (Some(126), _) => "Ended with code 126: the file cannot be run".into(),
                (Some(code), _) => format!("Ended with code {code}"),
                (None, Some(signal @ (1 | 9 | 15))) => format!("Stopped (signal {signal})"),
                (None, Some(signal @ (4 | 6 | 7 | 8 | 11))) => format!("Crashed (signal {signal})"),
                (None, Some(signal)) => format!("Ended by signal {signal}"),
                (None, None) => "Ended".into(),
            });
        }
        self.change();
    }

    #[cfg(unix)]
    fn order(&self, session: &str, order: pty::Order) {
        if let Some(run) = self.runs().get(session) {
            let _ = run.orders.send(order);
        }
    }

    /// What the person types.
    pub fn input(&self, session: &str, bytes: Vec<u8>) {
        if let Some(run) = self.runs().get_mut(session) {
            run.line = Line { text: String::new(), unsure: true };
        }
        #[cfg(unix)]
        self.order(session, pty::Order::Input(bytes));
        #[cfg(not(unix))]
        let _ = (session, bytes);
    }

    pub fn resize(&self, session: &str, size: Size) {
        if let Some(run) = self.runs().get_mut(session).filter(|run| run.look.end.is_none()) {
            run.look.size = size;
            run.drawn = Instant::now();
        }
        #[cfg(unix)]
        self.order(session, pty::Order::Resize(size));
        self.change();
    }

    pub fn paint_light(&self, session: &str, light: bool) {
        if let Some(run) = self.runs().get_mut(session) {
            run.look.light = light;
            run.light.store(light, Ordering::Relaxed);
        }
        self.change();
    }

    pub fn take(&self, session: &str, taken: bool) {
        if let Some(run) = self.runs().get_mut(session) {
            run.look.taken = taken;
        }
        self.change();
    }

    pub fn stop(&self, session: &str) {
        #[cfg(unix)]
        self.order(session, pty::Order::Stop);
        #[cfg(not(unix))]
        let _ = session;
    }

    /// Ends the program and forgets its screen.
    pub fn close(&self, session: &str) {
        self.runs().remove(session);
        self.change();
    }

    /// What has to be settled before an action of an agent, other than a start.
    pub fn wish(&self, spec: &SessionSpec, args: &Value) -> Result<Wish> {
        let action = args["action"].as_str().unwrap_or_default();
        let known = ["read", "wait", "keys", "type", "click", "resize", "stop"];
        ensure!(known.contains(&action), "there is no action “{action}”");
        let (look, line) = {
            let runs = self.runs();
            let run = runs.get(&spec.session).context(NOTHING)?;
            (run.look.clone(), run.line.clone())
        };
        let looks = only_looks(action);
        let types = matches!(action, "keys" | "type" | "click");
        if !looks {
            ensure!(!look.taken, TAKEN);
        }
        let mut rule = None;
        let mut reason = if types { TYPING } else { OURS };
        if !looks && action != "stop" {
            ensure!(look.end.is_none(), ENDED);
        }
        if types && !self.refuse_shell(&spec.session)? {
            (rule, reason) = (Some(Effect::Ask), DOUBT);
        }
        if matches!(action, "keys" | "type") {
            let lines = typed_lines(&line, &strokes(args)?);
            let sent = &lines[..lines.len() - 1];
            if sent.iter().any(|line| line.unsure) && limits_commands(spec) {
                (rule, reason) = (Some(Effect::Ask), UNSURE);
            }
            for Line { text: line, .. } in &lines {
                // `:!git push` in an editor runs `git push`.
                let bare = line.trim_start_matches(|c: char| !c.is_alphanumeric() && !"/.~$'\"(_".contains(c));
                for command in [line.trim(), bare.trim()].into_iter().filter(|text| !text.is_empty()) {
                    let effect = spec.rule(&Subject::Exec(command.to_owned()));
                    if let Some(effect) = effect.filter(|effect| *effect != Effect::Allow) {
                        (rule, reason) = (rule.max(Some(effect)), RULED);
                    }
                }
            }
        }
        let subject = match looks {
            true => format!("TerminalScreen {}", look.command),
            false => format!("TerminalApp {}", look.command),
        };
        Ok(Wish {
            number: look.number,
            free: look.agent && !types,
            subject,
            title: match (looks, types) {
                (true, _) => "Show the agent this terminal app?",
                (_, true) => "Type into the terminal app?",
                _ => "Change your terminal app?",
            },
            reason,
            detail: format!("{}\n{}", look.command, told(args)),
            rule,
        })
    }

    /// Fails if a prompt would get the keys. `false` if nobody can tell, which is remembered.
    fn refuse_shell(&self, session: &str) -> Result<bool> {
        #[cfg(unix)]
        {
            let run = self.runs().get(session).map(|run| (run.master.clone(), run.pid));
            let known = no_prompt(run.and_then(|(master, pid)| pty::readers(&*master?, pid?)))?;
            if let Some(run) = self.runs().get_mut(session) {
                run.doubt = !known;
            }
            Ok(known)
        }
        #[cfg(not(unix))]
        {
            let _ = session;
            Ok(true)
        }
    }

    /// Looks again right before the keys: the person or the program may have changed something.
    async fn may_type(&self, session: &str, number: u64) -> Result<()> {
        self.still(session, number, false)?;
        #[cfg(unix)]
        {
            let run = self.runs().get(session).map(|run| (run.master.clone(), run.pid, run.doubt));
            let (master, pid, doubt) = run.context(NOTHING)?;
            // It reads many files, and all agents share this thread.
            let readers = tokio::task::spawn_blocking(move || pty::readers(&*master?, pid?)).await?;
            ensure!(no_prompt(readers)? || doubt, "{DOUBT} Read the screen and try again: the user is asked.");
            self.still(session, number, false)?;
        }
        Ok(())
    }

    /// The run an answer was about, if the agent may still use it.
    fn still(&self, session: &str, number: u64, looks: bool) -> Result<Look> {
        let look = self.look(session).context(NOTHING)?;
        ensure!(look.number == number, "Another program was started meanwhile. Read the screen first.");
        ensure!(looks || !look.taken, TAKEN);
        ensure!(looks || look.end.is_none(), ENDED);
        Ok(look)
    }

    /// Does what [`Hub::wish`] was about and answers with the screen.
    pub async fn act(&self, session: &str, number: u64, args: &Value) -> Result<String> {
        let action = args["action"].as_str().unwrap_or_default();
        let look = match action {
            "stop" => self.still(session, number, true).and_then(|look| {
                ensure!(!look.taken, TAKEN);
                Ok(look)
            })?,
            _ => self.still(session, number, only_looks(action))?,
        };
        if !only_looks(action)
            && let Some(run) = self.runs().get_mut(session)
        {
            run.look.used = true;
        }
        match action {
            "read" => return self.told(session),
            "wait" => {
                let text = args["text"].as_str().filter(|text| !text.is_empty());
                let text = text.context("say which text to wait for")?;
                let seconds = args["seconds"].as_u64().unwrap_or(10).clamp(1, 120);
                let found = self.wait_for(session, number, text, Duration::from_secs(seconds)).await;
                let told = self.told(session)?;
                return Ok(match found {
                    true => told,
                    false => match self.look(session).and_then(|look| look.end) {
                        Some(_) => format!("“{text}” did not appear, and the program has ended.\n{told}"),
                        None => format!("“{text}” did not appear in {seconds} s.\n{told}"),
                    },
                });
            }
            "keys" | "type" => {
                for (index, stroke) in strokes(args)?.into_iter().enumerate() {
                    // What came before may have opened a prompt, which gets a moment to appear.
                    if index > 0 && stroke.enters() {
                        self.settle(session).await;
                    }
                    self.may_type(session, number).await?;
                    self.strike(session, stroke);
                    tokio::time::sleep(BETWEEN).await;
                }
            }
            "click" => self.click(session, number, look.size, args).await?,
            "resize" => {
                let size = size_of(args)?.context("say how many columns and rows")?;
                self.resize(session, size);
            }
            "stop" => {
                self.stop(session);
                let mut changes = self.watch();
                let ended = async {
                    while self.still(session, number, true).is_ok_and(|look| look.end.is_none()) {
                        let _ = changes.changed().await;
                    }
                };
                let _ = tokio::time::timeout(Duration::from_secs(5), ended).await;
            }
            other => bail!("there is no action “{other}”"),
        }
        self.settle(session).await;
        self.told(session)
    }

    fn strike(&self, session: &str, stroke: Stroke) {
        let mut runs = self.runs();
        let Some(run) = runs.get_mut(session) else { return };
        let mut lines = typed_lines(&run.line, std::slice::from_ref(&stroke));
        // Nobody needs more to recognise a command.
        run.line = lines.pop().unwrap_or_default();
        if run.line.text.len() > 4000 {
            run.line = Line { text: String::new(), unsure: true };
        }
        run.drawn = Instant::now();
        let app = run.screen.lock().mode().contains(TermMode::APP_CURSOR);
        let bytes = match stroke {
            Stroke::Text(text) => text.replace('\n', "\r").into_bytes(),
            Stroke::Key(key) => key.bytes(app).unwrap_or_default(),
        };
        run.screen.lock().scroll_display(Scroll::Bottom);
        #[cfg(unix)]
        let _ = run.orders.send(pty::Order::Input(bytes));
        #[cfg(not(unix))]
        let _ = bytes;
    }

    async fn click(&self, session: &str, number: u64, size: Size, args: &Value) -> Result<()> {
        let (column, row) = (args["column"].as_u64(), args["row"].as_u64());
        let (column, row) = column.zip(row).context("say which column and row, counted from 1")?;
        let inside = (1..=size.columns as u64).contains(&column) && (1..=size.rows as u64).contains(&row);
        ensure!(inside, "the screen has only {size} cells");
        let (button, turns) = match args["button"].as_str().unwrap_or("left") {
            "left" => (0, false),
            "middle" => (1, false),
            "right" => (2, false),
            "wheel_up" => (64, true),
            "wheel_down" => (65, true),
            other => bail!("there is no button “{other}”"),
        };
        let screen = self.screen(session).context(NOTHING)?;
        let mode = *screen.lock().mode();
        ensure!(
            mode.intersects(TermMode::MOUSE_MODE),
            "This program does not listen to the mouse. Use keys."
        );
        let sgr = mode.contains(TermMode::SGR_MOUSE);
        let (x, y) = (column as usize - 1, row as usize - 1);
        for _ in 0..args["count"].as_u64().unwrap_or(1).clamp(1, 20) {
            self.may_type(session, number).await?;
            let mut bytes = keys::mouse_bytes(button, true, x, y, sgr);
            if !turns {
                bytes.extend(keys::mouse_bytes(button, false, x, y, sgr));
            }
            if let Some(run) = self.runs().get_mut(session) {
                run.drawn = Instant::now();
            }
            self.input(session, bytes);
            tokio::time::sleep(BETWEEN).await;
        }
        Ok(())
    }

    async fn wait_for(&self, session: &str, number: u64, text: &str, limit: Duration) -> bool {
        let mut changes = self.watch_screens();
        let until = Instant::now() + limit;
        loop {
            changes.borrow_and_update();
            let Some(screen) = self.screen(session) else { return false };
            let shown = screen::text(&*screen.lock());
            if shown.contains(text) {
                return true;
            }
            let over = self.still(session, number, true).map_or(true, |look| look.end.is_some());
            let left = until.saturating_duration_since(Instant::now());
            // A program that never stops drawing always has something new.
            if over || left.is_zero() || tokio::time::timeout(left, changes.changed()).await.is_err() {
                return false;
            }
            tokio::time::sleep(BETWEEN).await;
        }
    }

    /// Waits until the program has drawn what it wanted to.
    pub async fn settle(&self, session: &str) {
        let start = Instant::now();
        let mut moving = None;
        loop {
            let state = self.runs().get(session).map(|run| (run.drawn.elapsed(), run.begun, run.look.end.is_some()));
            match state {
                Some((_, false, false)) if start.elapsed() < FIRST => tokio::time::sleep(BETWEEN).await,
                Some((quiet, true, false))
                    if quiet < QUIET && moving.get_or_insert_with(Instant::now).elapsed() < PATIENCE =>
                {
                    tokio::time::sleep(QUIET - quiet).await
                }
                _ => return,
            }
        }
    }

    /// Whether the program ended badly, and what stands on the screen then.
    pub fn failure(&self, session: &str) -> Option<String> {
        let screen = self.runs().get(session).filter(|run| run.failed).map(|run| run.screen.clone())?;
        let text = screen::text(&*screen.lock());
        Some(text)
    }

    /// The screen as an agent gets it.
    pub fn told(&self, session: &str) -> Result<String> {
        let look = self.look(session).context(NOTHING)?;
        let screen = self.screen(session).context(NOTHING)?;
        let term = screen.lock();
        let mut text = format!("{}, {}. ", look.command, look.size);
        text += match (&look.end, look.taken) {
            (Some(end), _) => end,
            (None, true) => "Runs; the user has taken over",
            (None, false) => "Runs",
        };
        if look.end.is_none() {
            let at = term.grid().cursor.point;
            let shown = term.mode().contains(TermMode::SHOW_CURSOR);
            let state = if shown { "cursor" } else { "hidden cursor" };
            text += &format!(", {state} at row {}, column {}", at.line.0 + 1, at.column.0 + 1);
        }
        text += &format!(".\n\n{}", screen::numbered(&screen::text(&term)));
        let colours = screen::colours(&term, |_| true);
        if !colours.is_empty() {
            text += &format!("\nColours:\n{colours}");
        }
        Ok(ends_of(&text, MOST_TOLD))
    }
}

/// Whether a rule keeps some commands from running unasked.
fn limits_commands(spec: &SessionSpec) -> bool {
    let rules = spec.rules.for_project(&spec.project);
    let about = |pattern: &str| ["Exec(", "Read("].iter().any(|kind| pattern.starts_with(kind));
    rules.iter().any(|rule| rule.effect != Effect::Allow && about(&rule.pattern))
}

/// The size an agent asks for, if it does.
pub fn size_of(args: &Value) -> Result<Option<Size>> {
    let (columns, rows) = (args["columns"].as_u64(), args["rows"].as_u64());
    if columns.is_none() && rows.is_none() {
        return Ok(None);
    }
    let usual = Size::default();
    let size = Size::new(columns.unwrap_or(usual.columns as u64), rows.unwrap_or(usual.rows as u64));
    size.map(Some)
}

/// Whether an action changes nothing.
pub fn only_looks(action: &str) -> bool {
    matches!(action, "read" | "wait")
}

/// What a call would do, for the person who has to allow it.
fn told(args: &Value) -> String {
    let word = |key: &str| args[key].as_str().unwrap_or_default();
    match word("action") {
        "start" => word("command").into(),
        "keys" => match &args["keys"] {
            Value::Array(keys) => {
                let keys: Vec<_> = keys.iter().filter_map(Value::as_str).collect();
                format!("Press {}", keys.join(" "))
            }
            one => format!("Press {}", one.as_str().unwrap_or_default()),
        },
        "type" => format!("Type “{}”", word("text")),
        "click" => format!("Click at column {}, row {}", args["column"], args["row"]),
        "resize" => match size_of(args) {
            Ok(Some(size)) => format!("Change the size to {size}"),
            _ => "Change the size".into(),
        },
        "wait" => format!("Wait for “{}”", word("text")),
        "read" => "Read the screen".into(),
        "stop" => "Stop the program".into(),
        other => other.into(),
    }
}

/// The card for one call of the tool.
pub fn card(args: &Value) -> Tool {
    let title = match args["action"].as_str() {
        Some("start") => format!("Start {}", told(args)),
        _ => told(args),
    };
    Tool {
        name: LABEL.into(),
        title,
        tool: ToolKind::Other,
        input: args.clone(),
        ..Tool::default()
    }
}

pub fn definition(sandboxed: bool) -> Value {
    let string = |description: &str| json!({ "type": "string", "description": description });
    let number = |description: &str| json!({ "type": "integer", "description": description });
    let mut properties = json!({
        "action": { "type": "string", "enum": ["start", "read", "keys", "type", "click", "wait", "resize", "stop"] },
        "command": string("For start"),
        "columns": number("For start and resize, 80 if left out"),
        "rows": number("For start and resize, 24 if left out"),
        "light": { "type": "boolean", "description": "For start: a light background instead of the one the user has" },
        "keys": { "type": "array", "items": { "type": "string" }, "description": "For keys: one after the other, such as j, Enter, Escape, ctrl+c, shift+Tab, F5" },
        "text": string("For type: the text, where a line break is Enter. For wait: what has to appear"),
        "column": number("For click, counted from 1"),
        "row": number("For click, counted from 1"),
        "button": { "type": "string", "enum": ["left", "middle", "right", "wheel_up", "wheel_down"] },
        "count": number("For click: how often, 1 if left out"),
        "seconds": number("For wait, 10 if left out")
    });
    if sandboxed {
        properties["outside_sandbox"] = json!({ "type": "boolean", "description":
            "For start: run it without the sandbox. Only after it failed because of the sandbox: the user is asked" });
    }
    json!({ "type": "function", "function": {
        "name": NAME,
        "description": "Run a program with a text interface (TUI) on a screen the user also sees, to try out what \
            you build. The user can start one there too: when they speak of what they have open or see, `read` shows \
            it to you. One program at a time. Every action answers with the screen as text, its rows numbered, \
            and with its colours. Try small sizes and both backgrounds. Not for shells and plain commands. The \
            program keeps running between calls: stop it when you are done.",
        "parameters": { "type": "object", "properties": properties, "required": ["action"] }
    } })
}

#[cfg(all(test, unix))]
mod tests;
