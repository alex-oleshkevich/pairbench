//! The part that runs on another computer: it does there what a person asks for here.
//! Lines of JSON come in on stdin and go out on stdout, so it needs no port and no password.

use crate::config::{Agent, data_dir, home};
use crate::event::{Command, Event, Level, Mode};
use crate::oauth::Logins;
use crate::provider::SessionSpec;
use crate::rules::{Rule, RuleStore};
use crate::runtime::{Handle, Runtime};
use crate::store::{Team, Tuning, project_dir, session_dir};
use crate::{customize, git, host, programs, pull, tools};
use anyhow::{Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, to_value};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

/// The first line, after whatever the shell of the person prints.
pub const READY: &str = "debil-ready";

/// What the app says.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Down {
    Call {
        id: u64,
        name: String,
        args: Value,
    },
    Start {
        session: u64,
        start: Box<Start>,
    },
    Command {
        session: u64,
        command: Command,
        /// The pictures of a message, which are files on the computer of the person.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pictures: Vec<String>,
    },
    Rules {
        session: u64,
        rules: Vec<Rule>,
    },
}

/// What the other computer says.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Up {
    Answer {
        id: u64,
        answer: Result<Value, String>,
    },
    Event {
        session: u64,
        event: Event,
    },
}

/// A session as it is sent. What stays on the computer of the person is left out.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Start {
    agent: Agent,
    /// Not part of the agent when it is saved. The server only has it in memory.
    key: Option<String>,
    cwd: PathBuf,
    extra: Vec<PathBuf>,
    project: PathBuf,
    mode: Mode,
    agent_mode: Option<String>,
    #[serde(default)]
    agent_options: BTreeMap<String, String>,
    model: Option<String>,
    resume: Option<String>,
    fork: bool,
    clean: bool,
    session: String,
    trusted: bool,
    team: Team,
    #[serde(default)]
    tuning: Tuning,
    rules: Vec<Rule>,
    /// Access to MCP servers, by address.
    logins: BTreeMap<String, String>,
    /// A question nobody will come back to.
    short: bool,
}

impl Start {
    pub fn new(spec: &SessionSpec, rules: Vec<Rule>, logins: BTreeMap<String, String>) -> Self {
        let spec = spec.clone();
        Self {
            short: spec.short,
            key: spec.agent.api_key.clone(),
            agent: spec.agent,
            cwd: spec.cwd,
            extra: spec.extra,
            project: spec.project,
            mode: spec.mode,
            agent_mode: spec.agent_mode,
            agent_options: spec.agent_options,
            model: spec.model,
            resume: spec.resume,
            fork: spec.fork,
            clean: spec.clean,
            session: spec.session,
            trusted: spec.trusted,
            team: spec.team,
            tuning: spec.tuning,
            rules,
            logins,
        }
    }

    fn spec(self) -> SessionSpec {
        let logins = Logins::new().0;
        for (server, token) in self.logins {
            logins.set(&server, crate::oauth::lent(token));
        }
        let folder = match self.short {
            true => std::env::temp_dir().join(format!("debil-{}", uuid::Uuid::new_v4())),
            false => session_dir(&data_dir(), &self.session),
        };
        SessionSpec {
            agent: Agent {
                api_key: self.key,
                ..self.agent
            },
            context_file: folder.join("context.json"),
            memory_file: project_dir(&data_dir(), &self.project).join("memory.md"),
            rules: Arc::new(RuleStore::lent(&self.project, self.rules)),
            cwd: self.cwd,
            extra: self.extra,
            project: self.project,
            mode: self.mode,
            original: None,
            agent_mode: self.agent_mode,
            agent_options: self.agent_options,
            model: self.model,
            resume: self.resume,
            fork: self.fork,
            clean: self.clean,
            short: self.short,
            session: self.session,
            trusted: self.trusted,
            team: self.team,
            tuning: self.tuning,
            browser: None,
            debugger: None,
            terminal_app: None,
            android: None,
            computer: None,
            logins,
            bridge: None,
            given: vec![],
        }
    }
}

impl Down {
    /// A command with the content of the pictures it names.
    pub fn command(session: u64, mut command: Command, events: &UnboundedSender<Event>) -> Self {
        let mut pictures = Vec::new();
        if let Command::Prompt(prompt) | Command::Steer(prompt) = &mut command {
            prompt.images.retain(|path| match std::fs::read(path) {
                Ok(bytes) => {
                    pictures.push(STANDARD.encode(bytes));
                    true
                }
                Err(error) => {
                    let text = format!("{} could not be attached: {error}", path.display());
                    let _ = events.send(Event::notice(Level::Warning, text));
                    false
                }
            });
        }
        Down::Command {
            session,
            command,
            pictures,
        }
    }
}

fn say(message: &Up) {
    let line = serde_json::to_string(message).expect("messages are plain data");
    // One lock for all of it, so that lines of several threads do not mix.
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

struct Running {
    commands: UnboundedSender<Command>,
    rules: Arc<RuleStore>,
    project: PathBuf,
}

/// What agents read ends up in here.
fn open_only_to_us(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

static AWAY: AtomicBool = AtomicBool::new(false);

/// Whether this program is the part of the app that runs on a server or in a container.
pub fn is_away() -> bool {
    AWAY.load(Ordering::Relaxed)
}

/// Works until the connection ends, which also ends every agent.
pub fn run() -> Result<()> {
    AWAY.store(true, Ordering::Relaxed);
    crate::config::load_shell_path();
    open_only_to_us(&data_dir())?;
    std::thread::spawn(|| forget_pictures(&data_dir().join("pictures")));
    println!("{READY}");
    let runtime = Runtime::new();
    let mut sessions: HashMap<u64, Running> = HashMap::new();
    for line in std::io::stdin().lock().lines() {
        let message = match serde_json::from_str(&line?) {
            Ok(message) => message,
            Err(error) => {
                eprintln!("unknown message: {error}");
                continue;
            }
        };
        match message {
            Down::Call { id, name, args } => {
                std::thread::spawn(move || {
                    let answer = answer(&name, args).map_err(|e| format!("{e:#}"));
                    say(&Up::Answer { id, answer });
                });
            }
            Down::Start { session, start } => {
                sessions.retain(|_, s| !s.commands.is_closed());
                let short = start.short;
                let spec = start.spec();
                let (rules, project) = (spec.rules.clone(), spec.project.clone());
                let folder = spec.context_file.parent().map(Path::to_owned);
                let Handle {
                    commands,
                    mut events,
                } = runtime.start(spec);
                std::thread::spawn(move || {
                    while let Some(event) = events.blocking_recv() {
                        say(&Up::Event { session, event });
                    }
                    if let Some(folder) = folder.filter(|_| short) {
                        let _ = std::fs::remove_dir_all(folder);
                    }
                });
                sessions.insert(
                    session,
                    Running {
                        commands,
                        rules,
                        project,
                    },
                );
            }
            Down::Command {
                session,
                mut command,
                pictures,
            } => {
                let Some(running) = sessions.get(&session) else {
                    continue;
                };
                if let Command::Prompt(prompt) | Command::Steer(prompt) = &mut command {
                    prompt.images = keep(&prompt.images, &pictures);
                }
                let _ = running.commands.send(command);
            }
            Down::Rules { session, rules } => {
                if let Some(running) = sessions.get(&session) {
                    running.rules.lend(&running.project, rules);
                }
            }
        }
    }
    drop(sessions);
    runtime.shutdown();
    Ok(())
}

/// Removes pictures that no conversation has needed for a month.
fn forget_pictures(dir: &Path) {
    let month = Duration::from_secs(30 * 24 * 3600);
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let changed = entry.metadata().and_then(|m| m.modified());
        let age = changed.ok().and_then(|when| when.elapsed().ok());
        if age.is_some_and(|age| age > month) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Puts pictures where an agent can read them.
fn keep(names: &[PathBuf], pictures: &[String]) -> Vec<PathBuf> {
    let dir = data_dir().join("pictures");
    let one = |(name, picture): (&PathBuf, &String)| {
        let kind = name.extension().and_then(|e| e.to_str()).unwrap_or("png");
        let file = dir.join(format!("{}.{kind}", uuid::Uuid::new_v4()));
        let written = std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(&file, STANDARD.decode(picture).unwrap_or_default()));
        written
            .map_err(|e| eprintln!("{}: {e}", file.display()))
            .ok()
            .map(|()| file)
    };
    names.iter().zip(pictures).filter_map(one).collect()
}

fn plain<A: DeserializeOwned, R: Serialize>(
    args: Value,
    work: impl FnOnce(A) -> R,
) -> Result<Value> {
    Ok(to_value(work(serde_json::from_value(args)?))?)
}

fn tried<A: DeserializeOwned, R: Serialize>(
    args: Value,
    work: impl FnOnce(A) -> Result<R>,
) -> Result<Value> {
    Ok(to_value(work(serde_json::from_value(args)?)?)?)
}

type One = (PathBuf,);
type Two = (PathBuf, Option<String>);

/// The functions the app calls for a folder that is here. Each has the name it has there.
fn answer(name: &str, args: Value) -> Result<Value> {
    match name {
        "is_dir" => plain(args, |(p,): One| p.is_dir()),
        "listens" => plain(args, |(port,): (u16,)| crate::browser::listens(port)),
        "is_file" => plain(args, |(p,): One| p.is_file()),
        "are_files" => plain(args, |(paths,): (Vec<PathBuf>,)| {
            paths.iter().map(|p| p.is_file()).collect::<Vec<_>>()
        }),
        "exists" => plain(args, |(p,): One| p.exists()),
        "canonicalize" => tried(args, |(p,): One| {
            let path = match p.strip_prefix("/~") {
                Ok(rest) => home().join(rest),
                Err(_) => p,
            };
            host::canonicalize(&path)
        }),
        "read" => tried(args, |(p,): One| Ok(STANDARD.encode(std::fs::read(p)?))),
        "write" => tried(args, |(p, text): (PathBuf, String)| {
            host::write(&p, STANDARD.decode(text)?)
        }),
        "create" => tried(args, |(p,): One| host::create(&p)),
        "create_dir" => tried(args, |(p,): One| host::create_dir(&p)),
        "rename" => tried(args, |(p, to): (PathBuf, PathBuf)| host::rename(&p, &to)),
        "remove" => tried(args, |(p,): One| host::remove(&p)),
        "size" => tried(args, |(p,): One| host::size(&p)),
        "stamp" => tried(args, |(p,): One| host::stamp(&p)),
        "folders" => tried(args, |(p,): One| host::folders(&p)),

        "programs.start" => plain(args, |(dir, id): (PathBuf, String)| programs::start(&dir, &id)),
        "programs.offer" => tried(args, |(id,): (String,)| programs::offer(&id)),
        "programs.fetch" => tried(args, |(offer,): (programs::Offer,)| {
            programs::fetch(&offer, |_| true)
        }),
        "programs.list" => plain(args, |(): ()| programs::list()),
        "programs.remove" => tried(args, |(id,): (String,)| programs::remove(&id)),
        "debug.tests" => plain(args, |(d, path, lines): (PathBuf, PathBuf, Vec<u32>)| {
            crate::debug::plan::tests(&d, &path, &lines)
        }),
        "debug.targets" => plain(args, |(d, file): (PathBuf, Option<(PathBuf, u32)>)| {
            let file = file.as_ref().map(|(path, line)| (path.as_path(), *line));
            crate::debug::plan::targets(&d, file)
        }),

        "git.root" => plain(args, |(d,): One| git::root(&d)),
        "git.store" => plain(args, |(d,): One| git::store(&d)),
        "git.head" => plain(args, |(d,): One| git::head(&d)),
        "git.branch" => plain(args, |(d,): One| git::branch(&d)),
        "git.checkouts" => tried(args, |(d,): One| git::checkouts(&d)),
        "git.create_worktree" => tried(args, |(d, name): (PathBuf, String)| {
            git::create_worktree(&d, &data_dir().join("worktrees"), &name)
        }),
        "git.changes" => tried(args, |(d, base): Two| git::changes(&d, base.as_deref())),
        "git.look" => tried(args, |(d, base, max, spaces)| {
            let (d, base): (PathBuf, Option<String>) = (d, base);
            git::look(&d, base.as_deref(), max, spaces)
        }),
        "git.snapshot" => tried(args, |(d, owner): (PathBuf, String)| {
            git::snapshot(&d, &owner)
        }),
        "git.keep" => tried(args, |(d, owner, trees): (PathBuf, String, Vec<String>)| {
            let trees: Vec<&str> = trees.iter().map(String::as_str).collect();
            git::keep(&d, &owner, &trees)
        }),
        "git.share" => tried(args, |(d, from, to): (PathBuf, String, String)| {
            git::share(&d, &from, &to)
        }),
        "git.forget" => tried(args, |(d, owner): (PathBuf, String)| {
            git::forget(&d, &owner)
        }),
        "git.drop_worktree" => tried(args, |(d, tree): (PathBuf, git::Worktree)| {
            git::drop_worktree(&d, &tree)
        }),
        "git.restore" => tried(args, |(d, tree, paths)| {
            let (d, tree): Two = (d, tree);
            let paths: Option<Vec<String>> = paths;
            git::restore(&d, tree.as_deref(), paths.as_deref())
        }),
        "git.reject" => tried(args, |(d, base, others, paths)| {
            let (d, base): Two = (d, base);
            let others: Vec<(String, Option<String>)> = others;
            let paths: Vec<String> = paths;
            git::reject(&d, base.as_deref(), &others, &paths)
        }),
        "git.undo" => tried(args, |(d, what)| {
            let d: PathBuf = d;
            git::undo(&d, &what)
        }),
        "git.undo_part" => tried(args, |(d, part)| {
            let d: PathBuf = d;
            git::undo_part(&d, &part)
        }),
        "git.look_staging" => tried(args, |(d, staged, max, spaces)| {
            let d: PathBuf = d;
            git::look_staging(&d, staged, max, spaces)
        }),
        "git.index_tree" => tried(args, |(d,): One| git::index_tree(&d)),
        "git.staged" => tried(args, |(d,): One| git::staged(&d)),
        "git.stage" => tried(args, |(d, paths, on)| {
            let (d, paths): (PathBuf, Vec<String>) = (d, paths);
            git::stage(&d, &paths, on)
        }),
        "git.stage_part" => tried(args, |(d, part, on)| {
            let d: PathBuf = d;
            git::stage_part(&d, &part, on)
        }),
        "git.commit_staged" => tried(args, |(d, text)| {
            let (d, text): (PathBuf, String) = (d, text);
            git::commit_staged(&d, &text)
        }),
        "git.take_part" => tried(args, |(d, tree, part)| {
            let (d, tree): Two = (d, tree);
            git::take_part(&d, tree.as_deref(), &part)
        }),
        "git.take_files" => tried(args, |(d, tree, from, paths)| {
            let (d, tree): Two = (d, tree);
            let (from, paths): (String, Vec<String>) = (from, paths);
            git::take_files(&d, tree.as_deref(), &from, &paths)
        }),
        "git.differ" => tried(args, |(d, tree, paths): (PathBuf, String, Vec<String>)| {
            git::differ(&d, &tree, &paths)
        }),
        "git.changed_in" => tried(args, |(d, turns): (PathBuf, crate::store::Spans)| {
            git::changed_in(&d, &turns)
        }),
        "git.recent_subjects" => plain(args, |(d,): One| git::recent_subjects(&d)),
        "git.recent_commits" => plain(args, |(d,): One| git::recent_commits(&d)),
        "git.touched" => plain(args, |(d, before): (PathBuf, git::Seen)| {
            git::touched(&d, &before)
        }),
        "git.dirty_files" => tried(args, |(d,): One| git::dirty_files(&d)),
        "git.shelve" => tried(args, |(d, text): (PathBuf, String)| git::shelve(&d, &text)),
        "git.bring" => tried(args, |(from, base, into): (PathBuf, String, PathBuf)| {
            git::bring(&from, &base, &into)
        }),
        "git.remove_worktree" => tried(args, |(d, path): (PathBuf, PathBuf)| {
            git::remove_worktree(&d, &path)
        }),
        "git.commit" => tried(args, |(d, text, paths)| {
            let (d, text): (PathBuf, String) = (d, text);
            let paths: Option<Vec<String>> = paths;
            git::commit(&d, &text, paths.as_deref())
        }),
        "git.remote_head" => plain(args, |(d, remote): (PathBuf, String)| {
            git::remote_head(&d, &remote)
        }),
        "git.remote_url" => plain(args, |(d, remote): (PathBuf, String)| {
            git::remote_url(&d, &remote)
        }),
        "git.new_branch" => tried(args, |(d, name): (PathBuf, String)| {
            git::new_branch(&d, &name)
        }),
        "git.push" => tried(args, |(d, remote, branch): (PathBuf, String, String)| {
            git::push(&d, &remote, &branch)
        }),
        "git.contains" => plain(args, |(d, branch, commit): (PathBuf, String, String)| {
            git::contains(&d, &branch, &commit)
        }),
        "git.is_fetched" => plain(args, |(d, branch): (PathBuf, String)| git::is_fetched(&d, &branch)),
        "git.switch_to_fetched" => tried(args, |(d, remote, from, branch)| {
            let (d, remote): (PathBuf, String) = (d, remote);
            let (from, branch): (String, String) = (from, branch);
            git::switch_to_fetched(&d, &remote, &from, &branch)
        }),
        "git.since" => plain(args, |(d, commit): (PathBuf, String)| git::since(&d, &commit)),
        "git.remotes" => plain(args, |(d,): One| git::remotes(&d)),
        "git.ahead" => tried(args, |(d, base): (PathBuf, String)| git::ahead(&d, &base)),

        "tools.files" => plain(args, |(d, max): (PathBuf, usize)| tools::files(&d, max)),
        "tools.kept_back" => plain(args, |(d, file): (PathBuf, PathBuf)| {
            tools::kept_back(&d, &file)
        }),
        "tools.grep" => tried(args, |(d, args): (PathBuf, Value)| tools::grep(&args, &d)),

        "customize.load" => plain(args, |(d, trusted): (PathBuf, bool)| {
            customize::load(&d, trusted)
        }),
        "customize.set_server_disabled" => tried(args, |(server, off)| {
            let server: customize::McpServer = server;
            customize::set_server_disabled(&server, off)
        }),
        "customize.keep_out_of_git" => tried(args, |(file,): One| {
            crate::customize::keep_out_of_git(&file)
        }),
        "customize.after_worktree" => plain(args, |(d, tree, trusted)| {
            let (d, tree): (PathBuf, PathBuf) = (d, tree);
            customize::after_worktree(&d, &tree, trusted)
        }),

        "pull.find" => tried(args, |(d,): One| pull::find(&d)),
        "pull.open" => tried(args, |(d,): One| pull::open(&d)),
        "pull.log_of" => tried(args, |(d, check)| {
            let d: PathBuf = d;
            pull::log_of(&d, &check)
        }),
        "pull.default_branch" => plain(args, |(d,): One| pull::default_branch(&d)),
        "pull.create" => tried(args, |(d, new)| {
            let d: PathBuf = d;
            pull::create(&d, &new)
        }),
        "pull.merge" => tried(args, |(d, number, how, commit)| {
            let (d, number): (PathBuf, u64) = (d, number);
            let (how, commit): (String, String) = (how, commit);
            pull::merge(&d, number, &how, &commit)
        }),
        "pull.change" => tried(args, |(d, number, what): (PathBuf, u64, String)| {
            pull::change(&d, number, &what)
        }),
        "pull.diff" => tried(args, |(d, number): (PathBuf, u64)| pull::diff(&d, number)),
        "pull.comment" => tried(args, |(d, pull, at, text)| {
            let (d, at, text): (PathBuf, Option<pull::Place>, String) = (d, at, text);
            pull::comment(&d, &pull, at.as_ref(), &text)
        }),
        "pull.reply" => tried(args, |(d, pull, thread, text)| {
            let (d, text): (PathBuf, String) = (d, text);
            pull::reply(&d, &pull, &thread, &text)
        }),
        "pull.resolve" => tried(args, |(d, pull, thread, on)| {
            let d: PathBuf = d;
            pull::resolve(&d, &pull, &thread, on)
        }),
        "pull.rewrite" => tried(args, |(d, pull, thread, note, text)| {
            let (d, note, text): (PathBuf, String, Option<String>) = (d, note, text);
            pull::rewrite(&d, &pull, &thread, &note, text.as_deref())
        }),
        "pull.submit" => tried(args, |(d, pull, review)| {
            let d: PathBuf = d;
            pull::submit(&d, &pull, &review)
        }),
        "pull.push" => tried(args, |(d,): One| pull::push(&d)),

        "models" => tried(args, |(start,): (Start,)| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(crate::provider::probe_models(&start.spec()))
        }),
        "session.copy" => tried(args, |(from, to): (String, String)| {
            let file = |id: &str| session_dir(&data_dir(), id).join("context.json");
            if file(&from).exists() {
                host::write(&file(&to), std::fs::read(file(&from))?)?;
            }
            let dir = |id: &str| session_dir(&data_dir(), id);
            crate::store::copy_agents(&dir(&from), &dir(&to))
        }),
        "session.delete" => tried(args, |(id,): (String,)| {
            crate::store::delete_session(&session_dir(&data_dir(), &id))
        }),
        _ => bail!("the server does not know {name}"),
    }
}
