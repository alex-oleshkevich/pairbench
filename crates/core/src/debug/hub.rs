//! Every run of a debugger, and the breakpoints. The window and the agents use the same one.

use super::*;
use crate::event::{Tool, ToolKind};
use crate::host;
use crate::process::GroupGuard;
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use dapts as dap;
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{oneshot, watch};

/// More output than this is forgotten from the front.
const MOST_OUTPUT: usize = 400_000;
/// An agent gets the end of what was printed since it last looked.
const FOR_AGENT: usize = 12_000;
const ANSWER: Duration = Duration::from_secs(20);
const PATIENCE: u64 = 30;

pub const NAME: &str = "debug";

type Reply = oneshot::Sender<Result<Value, String>>;

#[derive(Clone, Debug, PartialEq)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub kind: String,
    /// Not zero if there is something inside. It is good until the program goes on.
    pub inside: u64,
    /// Where it belongs to, to change it.
    pub of: u64,
    /// What to write to get it, if the debugger knows.
    pub path: Option<String>,
}

struct Run {
    number: u64,
    look: Look,
    said: VecDeque<(Voice, String)>,
    size: usize,
    /// How much was ever said, and how much of it an agent has read.
    total: u64,
    read: u64,
    orders: Option<UnboundedSender<Order>>,
    asked: HashMap<u64, Reply>,
    /// The session whose agent started it.
    by: Option<String>,
}

#[derive(Default)]
struct State {
    points: Points,
    /// The exceptions a person chose to stop at, by the kind of program.
    traps: HashMap<plan::Kind, Vec<String>>,
    /// What a person ran last in a folder, and the expressions they watch there.
    commands: BTreeMap<PathBuf, String>,
    watched: BTreeMap<PathBuf, Vec<String>>,
    runs: HashMap<PathBuf, Run>,
    counter: u64,
}

pub struct Hub {
    file: PathBuf,
    state: Mutex<State>,
    changed: watch::Sender<u64>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    points: Points,
    traps: HashMap<plan::Kind, Vec<String>>,
    commands: BTreeMap<PathBuf, String>,
    watched: BTreeMap<PathBuf, Vec<String>>,
}

/// What can be run in a folder, on whatever computer it is.
pub fn targets(folder: &Path, file: Option<(&Path, u32)>) -> Result<Vec<plan::Target>> {
    match host::split(folder) {
        Some((there, folder)) => {
            let file = file.and_then(|(path, line)| Some((host::split(path)?.1, line)));
            there.call("debug.targets", (folder, file))
        }
        None => Ok(plan::targets(folder, file)),
    }
}

/// An agent's points do not stop programs of other projects.
fn for_run(folder: &Path, file: &Path, points: &[Point]) -> Vec<Point> {
    let inside = file.starts_with(folder);
    points.iter().filter(|point| inside || !point.agent).cloned().collect()
}

/// Whether a file named by an agent is in the folder it works in.
fn is_inside(folder: &Path, file: &str) -> bool {
    let folder = host::split(folder).map_or(folder.to_owned(), |(_, folder)| folder.to_owned());
    let file = Path::new(file);
    let up = file.components().any(|part| part == std::path::Component::ParentDir);
    !up && folder.join(file).starts_with(&folder)
}

/// The command for the test at each line of a file, if there is one.
pub fn tests(folder: &Path, path: &Path, lines: &[u32]) -> Result<Vec<Option<String>>> {
    match (host::split(folder), host::split(path)) {
        (Some((there, folder)), Some((_, path))) => {
            there.call("debug.tests", (folder, path, lines))
        }
        _ => Ok(plan::tests(folder, path, lines)),
    }
}

impl Hub {
    /// `file` keeps the breakpoints.
    pub fn new(file: PathBuf) -> Arc<Self> {
        let saved = std::fs::read(&file).ok();
        let saved = saved.and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok());
        let saved = saved.unwrap_or_default();
        Arc::new(Self {
            file,
            state: Mutex::new(State {
                points: saved.points,
                traps: saved.traps,
                commands: saved.commands,
                watched: saved.watched,
                ..State::default()
            }),
            changed: watch::channel(0).0,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn change(&self) {
        self.changed.send_modify(|count| *count += 1);
    }

    /// Changes whenever something is different.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn save(&self, state: &State) {
        let saved = json!({
            "points": state.points, "traps": state.traps,
            "commands": state.commands, "watched": state.watched,
        });
        let result = self.file.parent().map(std::fs::create_dir_all).transpose();
        let result = result.and_then(|_| std::fs::write(&self.file, saved.to_string()));
        if let Err(error) = result {
            log::error!("the breakpoints were not saved: {error}");
        }
    }

    pub fn points(&self, file: &Path) -> Vec<Point> {
        self.state().points.get(file).cloned().unwrap_or_default()
    }

    /// The breakpoints of every file below a folder.
    pub fn points_in(&self, folder: &Path) -> Points {
        let state = self.state();
        let below = state.points.iter().filter(|(file, _)| file.starts_with(folder));
        below.map(|(file, points)| (file.clone(), points.clone())).collect()
    }

    pub fn set_points(&self, file: &Path, mut points: Vec<Point>) {
        points.sort_by_key(|point| point.line);
        points.dedup_by_key(|point| point.line);
        let mut state = self.state();
        if state.points.get(file).map_or(&[][..], Vec::as_slice) == points {
            return;
        }
        match points.is_empty() {
            true => state.points.remove(file),
            false => state.points.insert(file.into(), points.clone()),
        };
        self.save(&state);
        let there = host::split(file);
        let plain = there.as_ref().map_or(file, |(_, path)| path);
        for (folder, run) in &state.runs {
            if host::of(folder) == host::of(file)
                && let Some(orders) = &run.orders
            {
                let _ = orders.send(Order::Points(plain.into(), for_run(folder, file, &points)));
            }
        }
        drop(state);
        self.change();
    }

    /// Puts a breakpoint on a line or takes it away.
    pub fn toggle(&self, file: &Path, line: u32) {
        let mut points = self.points(file);
        let count = points.len();
        points.retain(|point| point.line != line);
        if points.len() == count {
            points.push(Point {
                line,
                ..Point::default()
            });
        }
        self.set_points(file, points);
    }

    /// What a person ran last in a folder.
    pub fn command(&self, folder: &Path) -> Option<String> {
        self.state().commands.get(folder).cloned()
    }

    pub fn watched(&self, folder: &Path) -> Vec<String> {
        self.state().watched.get(folder).cloned().unwrap_or_default()
    }

    pub fn watch_for(&self, folder: &Path, expressions: Vec<String>) {
        let mut state = self.state();
        match expressions.is_empty() {
            true => state.watched.remove(folder),
            false => state.watched.insert(folder.into(), expressions),
        };
        self.save(&state);
        drop(state);
        self.change();
    }

    pub fn look(&self, folder: &Path) -> Look {
        let state = self.state();
        state.runs.get(folder).map(|run| run.look.clone()).unwrap_or_default()
    }

    /// The folder whose program stands still and has to do with a file.
    pub fn paused(&self, file: &Path) -> Option<PathBuf> {
        let state = self.state();
        let still = state.runs.iter().filter(|(_, run)| run.look.state == super::State::Paused);
        let own = still.filter(|(folder, run)| {
            let shown = |frame: &Frame| frame.path.as_deref() == Some(file);
            file.starts_with(folder) || run.look.frames.iter().any(shown)
        });
        own.map(|(folder, _)| folder.clone()).max_by_key(|folder| folder.as_os_str().len())
    }

    /// The folders something runs in.
    pub fn running(&self) -> Vec<PathBuf> {
        let state = self.state();
        let on = state.runs.iter().filter(|(_, run)| run.orders.is_some());
        on.map(|(folder, _)| folder.clone()).collect()
    }

    /// What was printed, and a number that grows with it.
    pub fn said(&self, folder: &Path) -> (u64, Vec<(Voice, String)>) {
        match self.state().runs.get(folder) {
            Some(run) => (run.total, run.said.iter().cloned().collect()),
            None => (0, vec![]),
        }
    }

    /// What was printed after `seen`, which names a run and how much of it is known. It is
    /// `true` if what was shown before is over.
    pub fn news(&self, folder: &Path, seen: (u64, u64)) -> ((u64, u64), bool, Vec<(Voice, String)>) {
        let state = self.state();
        let Some(run) = state.runs.get(folder) else {
            return ((0, 0), seen.0 != 0, vec![]);
        };
        let new = run.total.saturating_sub(seen.1);
        let fresh = run.number != seen.0 || new > run.size as u64;
        let mut left = if fresh { run.size } else { new as usize };
        let mut found = Vec::new();
        for (voice, text) in run.said.iter().rev() {
            if left == 0 {
                break;
            }
            let from = text.len().saturating_sub(left);
            left -= text.len() - from;
            found.push((*voice, text[from..].to_owned()));
        }
        found.reverse();
        ((run.number, run.total), fresh, found)
    }

    pub fn clear(&self, folder: &Path) {
        if let Some(run) = self.state().runs.get_mut(folder) {
            run.said.clear();
            run.size = 0;
            run.total += 1;
        }
        self.change();
    }

    fn say(&self, folder: &Path, voice: Voice, text: String) {
        if let Some(run) = self.state().runs.get_mut(folder) {
            run.say(voice, text);
        }
        self.change();
    }

    /// Starts a program. What ran in this folder before is stopped.
    pub async fn start(self: &Arc<Self>, folder: &Path, command: &str, by: Option<&str>) -> Result<()> {
        ensure!(!command.trim().is_empty(), "say what to run");
        self.stop(folder).await;
        let there = host::split(folder);
        let plain = there.as_ref().map_or(folder, |(_, path)| path).to_owned();
        let (orders, received) = unbounded_channel();
        let (tell, news) = unbounded_channel();
        let (number, start) = {
            let mut state = self.state();
            state.counter += 1;
            let number = state.counter;
            if by.is_none() {
                state.commands.insert(folder.into(), command.trim().into());
                self.save(&state);
            }
            let same = state.points.iter().filter_map(|(file, points)| match host::split(file) {
                Some((other, path)) => {
                    (Some(&other) == there.as_ref().map(|(here, _)| here)).then(|| (path, for_run(folder, file, points)))
                }
                None => there.is_none().then(|| (file.clone(), for_run(folder, file, points))),
            });
            let start = Start {
                command: command.trim().into(),
                folder: plain,
                points: same.collect(),
                traps: state.traps.clone(),
            };
            let run = Run {
                number,
                look: Look {
                    state: super::State::Starting,
                    command: start.command.clone(),
                    ..Look::default()
                },
                said: VecDeque::new(),
                size: 0,
                total: 0,
                read: 0,
                orders: Some(orders),
                asked: HashMap::new(),
                by: by.map(Into::into),
            };
            state.runs.insert(folder.into(), run);
            (number, start)
        };
        self.change();
        match there {
            None => drop(tokio::spawn(engine::run(start, received, tell))),
            Some((there, _)) => {
                let folder = folder.to_owned();
                tokio::spawn(async move {
                    if let Err(error) = far(&folder, &start, received, &tell).await {
                        let look = Look {
                            command: start.command,
                            error: Some(format!("{}: {error:#}", there.name())),
                            ..Look::default()
                        };
                        let _ = tell.send(News::Look(Box::new(look)));
                    }
                });
            }
        }
        let (hub, folder) = (self.clone(), folder.to_owned());
        tokio::spawn(async move { hub.follow(folder, number, news).await });
        Ok(())
    }

    async fn follow(&self, folder: PathBuf, number: u64, mut news: UnboundedReceiver<News>) {
        let there = host::of(&folder);
        let full = |path: PathBuf| match &there {
            Some(there) => there.join(path),
            None => path,
        };
        while let Some(first) = news.recv().await {
            let mut state = self.state();
            let Some(run) = state.runs.get_mut(&folder).filter(|run| run.number == number) else {
                return;
            };
            // A program that prints a lot does not wake everybody for each line.
            let mut next = Some(first);
            while let Some(item) = next {
                match item {
                    News::Look(mut look) => {
                        for frame in &mut look.frames {
                            frame.path = frame.path.take().map(full);
                        }
                        let placed = std::mem::take(&mut look.placed).into_iter();
                        look.placed = placed.map(|(path, placed)| (full(path), placed)).collect();
                        if !look.is_on() {
                            run.orders = None;
                            run.asked.clear();
                        }
                        run.look = *look;
                    }
                    News::Said(voice, text) => run.say(voice, text),
                    News::Answer(number, answer) => {
                        if let Some(reply) = run.asked.remove(&number) {
                            let _ = reply.send(answer);
                        }
                    }
                }
                next = news.try_recv().ok();
            }
            drop(state);
            self.change();
        }
        let mut state = self.state();
        if let Some(run) = state.runs.get_mut(&folder).filter(|run| run.number == number) {
            (run.orders, run.look.state) = (None, super::State::Off);
            run.asked.clear();
        }
        drop(state);
        self.change();
    }

    fn order(&self, folder: &Path, order: Order) -> Result<()> {
        let state = self.state();
        let run = state.runs.get(folder).and_then(|run| run.orders.as_ref());
        run.and_then(|orders| orders.send(order).ok()).context("nothing is being debugged here")
    }

    /// Ends the program and waits until it has.
    pub async fn stop(&self, folder: &Path) {
        let mut changes = self.watch();
        if self.order(folder, Order::Stop).is_err() {
            return;
        }
        let over = async {
            while self.state().runs.get(folder).is_some_and(|run| run.orders.is_some()) {
                if changes.changed().await.is_err() {
                    break;
                }
            }
        };
        if tokio::time::timeout(Duration::from_secs(5), over).await.is_err() {
            // Nobody waits for one that does not listen. Without orders it ends as well.
            if let Some(run) = self.state().runs.get_mut(folder) {
                (run.orders, run.look.state) = (None, super::State::Off);
            }
            self.change();
        }
    }

    pub fn step(&self, folder: &Path, step: Step) -> Result<()> {
        self.order(folder, Order::Step(step))
    }

    pub fn thread(&self, folder: &Path, id: u64) -> Result<()> {
        self.order(folder, Order::Thread(id))
    }

    pub fn frame(&self, folder: &Path, id: u64) -> Result<()> {
        self.order(folder, Order::Frame(id))
    }

    /// Which exceptions stop the program, now and the next times.
    pub fn set_traps(&self, folder: &Path, on: Vec<String>) {
        let mut state = self.state();
        if let Some(kind) = state.runs.get(folder).and_then(|run| run.look.kind) {
            state.traps.insert(kind, on.clone());
            self.save(&state);
        }
        drop(state);
        let _ = self.order(folder, Order::Traps(on));
    }

    pub async fn ask(&self, folder: &Path, command: &str, arguments: Value) -> Result<Value> {
        let (reply, answer) = oneshot::channel();
        {
            let mut state = self.state();
            state.counter += 1;
            let number = state.counter;
            let run = state.runs.get_mut(folder).context("nothing is being debugged here")?;
            let orders = run.orders.as_ref().context("the program has ended")?;
            orders.send(Order::Ask(number, command.into(), arguments))?;
            run.asked.insert(number, reply);
        }
        let answer = tokio::time::timeout(ANSWER, answer).await;
        let answer = answer.context("the debugger does not answer")?;
        answer.context("the program has ended")?.map_err(|why| anyhow!(why))
    }

    /// The groups of variables of the frame that is looked at.
    pub async fn scopes(&self, folder: &Path) -> Result<Vec<(String, u64, bool)>> {
        let frame = self.look(folder).frame.context("the program is not paused")?;
        let answer = self.ask(folder, "scopes", json!({ "frameId": frame })).await?;
        let answer: dap::ScopesResponse = serde_json::from_value(answer)?;
        let scopes = answer.scopes.into_iter();
        Ok(scopes.map(|s| (s.name, s.variables_reference.into(), s.expensive)).collect())
    }

    pub async fn variables(&self, folder: &Path, of: u64) -> Result<Vec<Variable>> {
        let arguments = json!({ "variablesReference": of, "start": 0, "count": 200 });
        let answer = self.ask(folder, "variables", arguments).await?;
        let answer: dap::VariablesResponse = serde_json::from_value(answer)?;
        let found = answer.variables.into_iter().take(200);
        Ok(found
            .map(|v| Variable {
                name: v.name,
                value: v.value,
                kind: v.ty.unwrap_or_default(),
                inside: v.variables_reference.into(),
                of,
                path: v.evaluate_name,
            })
            .collect())
    }

    /// Changes a variable and gives what it is then.
    pub async fn set(&self, folder: &Path, variable: &Variable, value: &str) -> Result<String> {
        ensure!(self.look(folder).can_set, "this debugger cannot change variables");
        let arguments = json!({
            "variablesReference": variable.of, "name": variable.name, "value": value,
        });
        let answer = self.ask(folder, "setVariable", arguments).await?;
        Ok(answer["value"].as_str().unwrap_or(value).to_owned())
    }

    /// Works out an expression in the frame that is looked at. A statement, such as `x = 1`,
    /// only runs if that is what a person or an agent `typed`.
    pub async fn evaluate(&self, folder: &Path, text: &str, typed: bool) -> Result<Variable> {
        let look = self.look(folder);
        // For CodeLLDB everything else than "watch" is a command of LLDB.
        let context = match look.kind {
            Some(plan::Kind::Native) => "watch",
            _ if !typed => "watch",
            _ => "repl",
        };
        let mut arguments = json!({ "expression": text, "context": context });
        if let Some(frame) = look.frame {
            arguments["frameId"] = json!(frame);
        }
        let answer = self.ask(folder, "evaluate", arguments).await?;
        Ok(Variable {
            name: text.into(),
            value: answer["result"].as_str().unwrap_or_default().into(),
            kind: answer["type"].as_str().unwrap_or_default().into(),
            inside: answer["variablesReference"].as_u64().unwrap_or(0),
            of: 0,
            path: Some(text.into()),
        })
    }

    /// What a person types into the console.
    pub async fn typed(&self, folder: &Path, text: &str) {
        self.say(folder, Voice::Typed, format!("{text}\n"));
        let (voice, text) = match self.evaluate(folder, text, true).await {
            Ok(result) if result.value.is_empty() => return,
            Ok(result) => (Voice::Output, result.value),
            Err(error) => (Voice::Error, format!("{error:#}")),
        };
        self.say(folder, voice, text.trim_end().to_owned() + "\n");
    }

    /// Whether an agent has to ask a person first.
    pub fn is_free(&self, folder: &Path, session: &str, args: &Value) -> bool {
        let own = || {
            let state = self.state();
            let run = state.runs.get(folder);
            run.is_none_or(|run| run.orders.is_none() || run.by.as_deref() == Some(session))
        };
        // What the program of the person has printed is theirs, also after its end.
        let seen = || {
            let state = self.state();
            state.runs.get(folder).is_none_or(|run| run.by.as_deref() == Some(session))
        };
        // Points of the person are theirs to change.
        let ours = |only: bool| {
            let name = args["file"].as_str().unwrap_or_default();
            let Ok(line) = line_of(args) else { return false };
            let points = self.points(&match host::split(folder) {
                Some((there, folder)) => there.join(folder.join(name)),
                None => folder.join(name),
            });
            let touched = |point: &&Point| (!only && line.is_none()) || line == Some(point.line);
            is_inside(folder, name) && points.iter().filter(touched).all(|point| point.agent)
        };
        match args["action"].as_str().unwrap_or_default() {
            "start" | "evaluate" => false,
            "targets" => true,
            // A message or a condition is code that runs in the program.
            "break" => {
                let code = ["condition", "message", "hits"];
                let plain = code.iter().all(|key| args[*key].as_str().is_none_or(str::is_empty));
                plain && own() && ours(true)
            }
            "unbreak" => own() && (args["file"].as_str().is_none_or(str::is_empty) || ours(false)),
            _ => seen(),
        }
    }

    /// Does what an agent asks for and tells it how things are then.
    pub async fn act(self: &Arc<Self>, folder: &Path, session: &str, args: &Value) -> Result<String> {
        let word = |key: &str| args[key].as_str().unwrap_or_default();
        let patience = args["seconds"].as_u64().unwrap_or(PATIENCE).clamp(1, 300);
        let file = || {
            let path = word("file");
            ensure!(!path.is_empty(), "say which file");
            Ok(match host::split(folder) {
                Some((there, folder)) => there.join(folder.join(path)),
                None => folder.join(path),
            })
        };
        let line = || line_of(args)?.context("say which line, counted from 1");
        match word("action") {
            "targets" => {
                let inside = is_inside(folder, word("file"));
                let place = file().ok().filter(|_| inside).zip(line().ok().or(Some(1)));
                let folder = folder.to_owned();
                let found = tokio::task::spawn_blocking(move || {
                    let place = place.as_ref().map(|(file, line)| (file.as_path(), *line));
                    targets(&folder, place)
                });
                let found = found.await??;
                let lines = found.iter().map(|t| format!("{}: {}", t.name, t.command));
                let lines: Vec<_> = lines.collect();
                Ok(match lines.is_empty() {
                    true => "Nothing was found. start takes any command.".into(),
                    false => lines.join("\n"),
                })
            }
            "break" => {
                let (file, line) = (file()?, line()?);
                let (check, path) = (file.clone(), host::shown(&file));
                let text = tokio::task::spawn_blocking(move || host::read_to_string(&check)).await?;
                let text = text.with_context(|| format!("{path} cannot be read"))?;
                let count = text.lines().count();
                ensure!(line as usize <= count, "{path} has only {count} lines");
                let mut points = self.points(&file);
                points.retain(|point| point.line != line);
                points.push(Point {
                    line,
                    off: false,
                    condition: word("condition").into(),
                    hits: word("hits").into(),
                    message: word("message").into(),
                    agent: true,
                });
                self.set_points(&file, points);
                Ok(self.points_told(folder))
            }
            "unbreak" => {
                match word("file").is_empty() {
                    true => {
                        for (file, mut points) in self.points_in(folder) {
                            points.retain(|point| !point.agent);
                            self.set_points(&file, points);
                        }
                    }
                    false => {
                        let (file, line) = (file()?, line_of(args)?);
                        let mut points = self.points(&file);
                        points.retain(|point| line.is_some_and(|line| point.line != line));
                        self.set_points(&file, points);
                    }
                }
                Ok(self.points_told(folder))
            }
            "start" => {
                self.start(folder, word("command"), Some(session)).await?;
                self.settle(folder, 0, patience).await
            }
            action @ ("continue" | "over" | "into" | "out" | "pause") => {
                let look = self.look(folder);
                let step = match action {
                    "continue" => Step::Continue,
                    "over" => Step::Over,
                    "into" => Step::Into,
                    "out" => Step::Out,
                    _ => Step::Pause,
                };
                ensure!(look.is_on(), "nothing is being debugged here");
                let paused = look.state == super::State::Paused;
                ensure!(paused || step == Step::Pause, "the program is running, so pause it or wait first");
                self.step(folder, step)?;
                match paused && step == Step::Pause {
                    true => self.told(folder).await,
                    false => self.settle(folder, look.stops, patience).await,
                }
            }
            "wait" => self.settle(folder, 0, patience).await,
            "state" => self.told(folder).await,
            "frame" => {
                let look = self.look(folder);
                let at = args["frame"].as_u64().unwrap_or(0) as usize;
                let frame = look.frames.get(at).context("there is no such frame")?;
                self.frame(folder, frame.id)?;
                self.settle(folder, look.stops, patience).await
            }
            "variables" => {
                let of = args["of"].as_u64().context("say of which number")?;
                let found = self.variables(folder, of).await?;
                Ok(found.iter().map(spelled).collect::<Vec<_>>().join("\n"))
            }
            "evaluate" => {
                ensure!(!word("expression").is_empty(), "say which expression");
                let result = self.evaluate(folder, word("expression"), true).await?;
                Ok(spelled(&result) + &self.heard(folder))
            }
            "stop" => {
                self.stop(folder).await;
                Ok(format!("Stopped.{}", self.heard(folder)))
            }
            other => bail!("there is no action {other}"),
        }
    }

    /// Waits for the program to stop somewhere or to end.
    async fn settle(&self, folder: &Path, stops: u64, patience: u64) -> Result<String> {
        let mut changes = self.watch();
        let until = Instant::now() + Duration::from_secs(patience);
        loop {
            changes.borrow_and_update();
            let look = self.look(folder);
            let paused = look.state == super::State::Paused && look.frame.is_some();
            // Cargo may need long, and that is no reason to give up.
            let done = !look.is_on() || (paused && look.stops > stops);
            let left = until.saturating_duration_since(Instant::now());
            if done || tokio::time::timeout(left, changes.changed()).await.is_err() {
                return self.told(folder).await;
            }
        }
    }

    fn points_told(&self, folder: &Path) -> String {
        let look = self.look(folder);
        let mut lines = Vec::new();
        for (file, points) in self.points_in(folder) {
            let short = file.strip_prefix(folder).unwrap_or(&file).display();
            let placed = look.placed.get(&file);
            for (at, point) in points.iter().enumerate() {
                let mut line = format!("{short}:{}", point.line);
                let more = [
                    (" if ", &point.condition),
                    (" on hit ", &point.hits),
                    (" prints ", &point.message),
                ];
                for (name, text) in more.iter().filter(|(_, text)| !text.is_empty()) {
                    line += &format!("{name}{text}");
                }
                if point.off {
                    line += " (off)";
                }
                if let Some(placed) = placed.and_then(|placed| placed.get(at)).filter(|_| !point.off) {
                    match (placed.verified, placed.line) {
                        (true, Some(other)) => line += &format!(" (really on line {other})"),
                        (false, _) => line += &format!(" (not placed: {})", placed.why),
                        _ => {}
                    }
                }
                lines.push(line);
            }
        }
        match lines.is_empty() {
            true => "There are no breakpoints.".into(),
            false => format!("Breakpoints:\n{}", lines.join("\n")),
        }
    }

    /// What was printed since an agent last looked.
    fn heard(&self, folder: &Path) -> String {
        let mut state = self.state();
        let Some(run) = state.runs.get_mut(folder) else {
            return String::new();
        };
        let new = (run.total - run.read).min(run.size as u64) as usize;
        run.read = run.total;
        let all: String = run.said.iter().map(|(_, text)| text.as_str()).collect();
        let mut from = all.len().saturating_sub(new.min(FOR_AGENT));
        while !all.is_char_boundary(from) {
            from += 1;
        }
        let text = all[from..].trim_end();
        let cut = if new > FOR_AGENT { " (the end of it)" } else { "" };
        match text.is_empty() {
            true => String::new(),
            false => format!("\n\nPrinted since you last looked{cut}:\n{text}"),
        }
    }

    async fn told(&self, folder: &Path) -> Result<String> {
        let look = self.look(folder);
        let mut text = match look.state {
            super::State::Off if look.command.is_empty() => "Nothing is being debugged.".into(),
            super::State::Off => match (&look.error, look.code) {
                (Some(error), _) => format!("Error: {error}"),
                (None, Some(code)) => format!("The program ended with code {code}."),
                (None, None) => "The program ended.".into(),
            },
            super::State::Building => "Cargo still builds the program. Use wait.".into(),
            super::State::Starting => "The debugger still starts. Use wait.".into(),
            super::State::Running => "The program runs. Use wait or pause.".into(),
            super::State::Paused => format!("Paused: {}", look.reason),
        };
        if let Some(id) = &look.missing {
            text += &format!(
                "\nThe user can install it in the debugger panel or in Settings, Servers and programs ({id})."
            );
        }
        if look.state == super::State::Paused {
            for (at, frame) in look.frames.iter().take(12).enumerate() {
                let path = frame.path.as_deref().map(|p| p.strip_prefix(folder).unwrap_or(p));
                let path = path.map(|p| format!(" {}:{}", p.display(), frame.line)).unwrap_or_default();
                let mark = if Some(frame.id) == look.frame { ">" } else { " " };
                text += &format!("\n{mark} #{at} {}{path}", frame.name);
            }
            if let Some(more) = look.frames.len().checked_sub(13) {
                text += &format!("\n  and {} more", more + 1);
            }
            let here = look.frames.iter().find(|frame| Some(frame.id) == look.frame);
            if let Some((path, line)) = here.and_then(|frame| Some((frame.path.clone()?, frame.line))) {
                let code = tokio::task::spawn_blocking(move || host::read_to_string(&path)).await?;
                let from = (line as usize).saturating_sub(4);
                for (at, code) in code.unwrap_or_default().lines().enumerate().skip(from).take(7) {
                    let mark = if at + 1 == line as usize { ">" } else { " " };
                    text += &format!("\n{mark}{:5} {code}", at + 1);
                }
            }
            // Only the local ones. The rest can be asked for.
            let mut local = true;
            for (name, of, expensive) in self.scopes(folder).await? {
                text += &format!("\n\n{name} [{of}]");
                let shown = local;
                local &= is_block(&name);
                if shown && !expensive {
                    for variable in self.variables(folder, of).await?.iter().take(60) {
                        text += &format!("\n  {}", spelled(variable));
                    }
                }
            }
        }
        Ok(text + &self.heard(folder))
    }
}

impl Run {
    fn say(&mut self, voice: Voice, text: String) {
        self.total += text.len() as u64;
        self.size += text.len();
        match self.said.back_mut() {
            // Pieces of a moderate size, so that the front can be let go.
            Some((last, all)) if *last == voice && all.len() < 4000 => *all += &text,
            _ => self.said.push_back((voice, text)),
        }
        while self.size > MOST_OUTPUT && self.said.len() > 1 {
            self.size -= self.said.pop_front().map_or(0, |(_, text)| text.len());
        }
    }
}

fn line_of(args: &Value) -> Result<Option<u32>> {
    if args["line"].is_null() {
        return Ok(None);
    }
    let line = args["line"].as_u64().and_then(|line| u32::try_from(line).ok());
    line.filter(|line| *line > 0).map(Some).context("lines are whole numbers, counted from 1")
}

fn spelled(variable: &Variable) -> String {
    let mut value: String = variable.value.chars().take(400).collect();
    if value.len() < variable.value.len() {
        value += "…";
    }
    let kind = match variable.kind.is_empty() {
        true => String::new(),
        false => format!(": {}", variable.kind),
    };
    let inside = match variable.inside {
        0 => String::new(),
        inside => format!(" [{inside}]"),
    };
    format!("{}{kind} = {value}{inside}", variable.name)
}

/// Runs the engine where the folder is.
async fn far(
    folder: &Path,
    start: &Start,
    mut orders: UnboundedReceiver<Order>,
    tell: &UnboundedSender<News>,
) -> Result<()> {
    let place = folder.to_owned();
    let command = tokio::task::spawn_blocking(move || host::debugger(&place)).await??;
    let mut child = tokio::process::Command::from(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()?;
    let _guard = GroupGuard(child.id());
    let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (Some(mut input), Some(output), Some(mut problems)) = pipes else {
        bail!("no pipes");
    };
    let problems = tokio::spawn(async move {
        let mut text = Vec::new();
        let _ = problems.read_to_end(&mut text).await;
        String::from_utf8_lossy(&text).trim().to_owned()
    });
    input.write_all((serde_json::to_string(start)? + "\n").as_bytes()).await?;
    let mut lines = BufReader::new(output).lines();
    let mut over = false;
    let mut open = true;
    loop {
        tokio::select! {
            line = lines.next_line() => {
                let Some(line) = line? else { break };
                // A shell may greet first.
                if let Ok(news) = serde_json::from_str::<News>(&line) {
                    over |= matches!(&news, News::Look(look) if !look.is_on());
                    let _ = tell.send(news);
                }
            }
            order = orders.recv(), if open => {
                // Without orders the other side is told to end.
                open = order.is_some();
                let line = serde_json::to_string(&order.unwrap_or(Order::Stop))? + "\n";
                input.write_all(line.as_bytes()).await?;
            }
        }
    }
    if !over {
        let said = problems.await.unwrap_or_default();
        bail!("the connection to the debugger broke off. {said}");
    }
    Ok(())
}

/// JavaScript has a group for each block, and that of the function after them.
pub fn is_block(name: &str) -> bool {
    name.starts_with("Block")
}

/// Whether an action changes nothing.
pub fn only_looks(action: &str) -> bool {
    matches!(action, "targets" | "state" | "variables" | "wait")
}

/// What a rule about a call is for. One for some code says nothing about other code.
pub fn subject(args: &Value) -> String {
    let action = args["action"].as_str().unwrap_or_default();
    let runs: &[&str] = match action {
        "start" => &["command"],
        "evaluate" => &["expression"],
        "break" => &["condition", "hits", "message"],
        _ => &[],
    };
    let mut text = format!("Debugger {action}");
    for (n, key) in runs.iter().enumerate() {
        if let Some(code) = args[key].as_str().filter(|code| !code.is_empty()) {
            text += &if n == 0 { format!(" {code}") } else { format!(" {key}: {code}") };
        }
    }
    text.trim().to_owned()
}

pub const QUESTION: &str = "Use the debugger?";

/// What a call would do, for the person who has to allow it.
pub fn told(args: &Value) -> String {
    let word = |key: &str| args[key].as_str().unwrap_or_default();
    match word("action") {
        "start" => format!("Run in the debugger, outside the sandbox:\n{}", word("command")),
        "evaluate" => format!("Run in the program:\n{}", word("expression")),
        "break" => {
            let mut text = format!("Breakpoint at {}:{}", word("file"), args["line"]);
            for key in ["condition", "hits", "message"] {
                if !word(key).is_empty() {
                    text += &format!("\n{key}: {}", word(key));
                }
            }
            text
        }
        "unbreak" => format!("Remove breakpoints {}", word("file")),
        "stop" => "End the program that is being debugged".into(),
        action => format!("Debugger: {action}"),
    }
}

/// The card for one call of the tool.
pub fn card(args: &Value) -> Tool {
    let word = |key: &str| args[key].as_str().filter(|text| !text.is_empty());
    let place = word("file").map(|file| match args["line"].as_u64() {
        Some(line) => format!("{file}:{line}"),
        None => file.to_owned(),
    });
    let about = word("command").or(word("expression")).map(str::to_owned).or(place);
    let action = word("action").unwrap_or_default();
    Tool {
        name: "Debugger".into(),
        title: format!("{action} {}", about.unwrap_or_default()).trim().to_owned(),
        tool: ToolKind::Other,
        input: args.clone(),
        ..Tool::default()
    }
}

pub fn definition() -> Value {
    let string = |description: &str| json!({ "type": "string", "description": description });
    let number = |description: &str| json!({ "type": "integer", "description": description });
    json!({ "type": "function", "function": {
        "name": NAME,
        "description": "Run a program of the project in a debugger the user also sees. Use it when reading the code \
            and a test do not explain a bug. Python, Rust, C, C++ and Node.js work. Set breakpoints with break, then \
            start with a command such as `python -m pytest tests/test_a.py::test_b`, `cargo test -p x name`, \
            `./build/app arg` or `node app.js`. start, continue, over, into and out wait until the program stops \
            or ends and answer with the stack, the code and the local variables. A number in [] can be opened with \
            variables until the program goes on.",
        "parameters": { "type": "object", "properties": {
            "action": { "type": "string", "enum": ["targets", "break", "unbreak", "start", "continue", "over", "into", "out", "pause", "wait", "state", "frame", "variables", "evaluate", "stop"] },
            "command": string("For start"),
            "file": string("For break, unbreak and targets, relative to the project"),
            "line": number("For break and unbreak, counted from 1"),
            "condition": string("For break: stop only if this is true"),
            "hits": string("For break: stop only at this hit, such as 5"),
            "message": string("For break: print this and go on. {expression} is worked out"),
            "expression": string("For evaluate"),
            "frame": number("For frame: the number after #"),
            "of": number("For variables: the number in []"),
            "seconds": number("How long to wait for a stop, 30 if left out")
        }, "required": ["action"] }
    } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_agent_asks_before_it_touches_what_is_the_persons() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::new(dir.path().join("debug.json"));
        let (folder, file) = (dir.path(), dir.path().join("a.py"));
        let point = Point {
            line: 3,
            off: false,
            condition: String::new(),
            hits: String::new(),
            message: String::new(),
            agent: false,
        };
        hub.set_points(&file, vec![point]);
        for line in [json!(0), json!(3), json!("3"), json!(u64::from(u32::MAX) + 4)] {
            let args = json!({ "action": "unbreak", "file": "a.py", "line": line });
            assert!(!hub.is_free(folder, "s", &args), "{line}");
        }
        let zero = json!({ "action": "unbreak", "file": "a.py", "line": 0 });
        assert!(hub.act(folder, "s", &zero).await.is_err());
        assert_eq!(hub.points(&file).len(), 1);

        let state = json!({ "action": "state" });
        assert!(hub.is_free(folder, "s", &state));
        let run = |by: Option<&str>| Run {
            number: 1,
            look: Look::default(),
            said: VecDeque::new(),
            size: 0,
            total: 0,
            read: 0,
            orders: None,
            asked: HashMap::new(),
            by: by.map(Into::into),
        };
        hub.state().runs.insert(folder.into(), run(None));
        assert!(!hub.is_free(folder, "s", &state), "what the person's program printed");
        hub.state().runs.insert(folder.into(), run(Some("s")));
        assert!(hub.is_free(folder, "s", &state));
    }

    #[test]
    fn a_rule_is_only_about_the_code_that_was_shown() {
        let evaluate = |code: &str| subject(&json!({ "action": "evaluate", "expression": code }));
        assert_ne!(evaluate("x"), evaluate("os.remove(x)"));
        let point = |condition: &str| subject(&json!({ "action": "break", "file": "a", "line": 1, "condition": condition }));
        assert_eq!(point(""), "Debugger break");
        assert_ne!(point("x"), point("f(x)"));
        let hits = subject(&json!({ "action": "break", "hits": "x" }));
        assert_ne!(point("x"), hits);
    }
}
