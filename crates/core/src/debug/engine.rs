//! Talks to one debugger from start to end.

use super::plan::{self, Kind, Plan, What};
use super::*;
use crate::process::{GroupGuard, Launch, command};
use crate::programs;
use anyhow::{Context as _, Result, anyhow, bail};
use dapts as dap;
use serde::de::DeserializeOwned;
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{
    AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader,
};
use tokio::process::Child;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// A debugger that says nothing for so long at the start will not say anything any more.
const START: Duration = Duration::from_secs(40);
const GOODBYE: Duration = Duration::from_millis(1500);
const LARGEST: usize = 64_000_000;
const MAX_FRAMES: u64 = 200;

/// What a request was for.
enum Want {
    Hello,
    Launch,
    Points(PathBuf),
    Ready,
    Threads,
    Stack(u64),
    Why,
    Step,
    /// The threads, to pause one of them.
    Pause,
    Paused,
    Caller(u64),
    Nothing,
}

struct Line {
    out: UnboundedSender<Value>,
    seq: i64,
    /// What it is asked to start, once it has said hello.
    launch: Value,
    /// `launch` or `attach`.
    how: String,
    /// It has said that it takes breakpoints now.
    ready: bool,
    closed: bool,
}

struct Engine<'a> {
    start: Start,
    look: Look,
    tell: &'a UnboundedSender<News>,
    lines: Vec<Line>,
    heard: UnboundedSender<(usize, Option<Value>)>,
    wants: HashMap<(usize, i64), Want>,
    /// The numbers the debugger gave to points, by file and place in the list.
    numbers: HashMap<u64, (PathBuf, usize)>,
    /// How further connections are made, for a debugger that needs one for each process.
    address: Option<String>,
    can: Value,
    /// The connection whose program is looked at.
    front: usize,
    told: Look,
    ended: bool,
}

/// Runs until the program ends or an order says so.
pub async fn run(start: Start, orders: UnboundedReceiver<Order>, tell: UnboundedSender<News>) {
    let mut look = Look {
        state: State::Starting,
        command: start.command.clone(),
        ..Look::default()
    };
    let result = work(start, orders, &tell, &mut look).await;
    look.state = State::Off;
    look.threads.clear();
    look.frames.clear();
    look.placed.clear();
    (look.thread, look.frame) = (None, None);
    if let Err(error) = result {
        look.error = Some(format!("{error:#}"));
    }
    let _ = tell.send(News::Look(Box::new(look)));
}

/// For `debil-server`: lines of JSON in both directions. The first is the start.
pub async fn serve() -> Result<()> {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let first = lines.next_line().await?.context("nothing to start")?;
    let start: Start = serde_json::from_str(&first)?;
    let (orders, received) = unbounded_channel();
    let (tell, mut news) = unbounded_channel::<News>();
    tokio::spawn(async move {
        // The end of the input is the end of the person's program.
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(order) = serde_json::from_str(&line) else {
                continue;
            };
            if orders.send(order).is_err() {
                break;
            }
        }
    });
    let work = tokio::spawn(run(start, received, tell));
    let mut out = tokio::io::stdout();
    while let Some(news) = news.recv().await {
        out.write_all((serde_json::to_string(&news)? + "\n").as_bytes()).await?;
        out.flush().await?;
    }
    work.await?;
    Ok(())
}

/// How long Python may take to say whether it has a debugger.
const PROBE: Duration = Duration::from_secs(25);

async fn work(
    start: Start,
    mut orders: UnboundedReceiver<Order>,
    tell: &UnboundedSender<News>,
    look: &mut Look,
) -> Result<()> {
    let plan = plan::read(&start.command, &start.folder)?;
    look.kind = Some(plan.kind());
    let show = |look: &Look| drop(tell.send(News::Look(Box::new(look.clone()))));
    let mut cwd = start.folder.clone();
    let mut early = Vec::new();
    // Looked for first, so that nobody waits for a build that is of no use.
    let (wanted, folder) = (plan.clone(), start.folder.clone());
    let adapter = tokio::task::spawn_blocking(move || adapter(&wanted, &folder));
    let adapter = adapter.await?;
    let adapter = adapter.inspect_err(|error| {
        look.missing = error.downcast_ref::<Missing>().map(|m| m.0.to_owned());
    })?;
    let program = match &plan.what {
        What::Cargo { words, test } => {
            look.state = State::Building;
            show(look);
            let work = build(words, &plan, &start.folder, tell);
            tokio::pin!(work);
            let printed = loop {
                tokio::select! {
                    printed = &mut work => break printed?,
                    order = orders.recv() => match order {
                        None | Some(Order::Stop) => return Ok(()),
                        Some(order) => early.push(order),
                    }
                }
            };
            let (program, folder) = plan::made_by_cargo(&printed, *test)?;
            cwd = folder.unwrap_or(cwd);
            program
        }
        What::Program(program) => program.clone(),
        _ => String::new(),
    };
    look.state = State::Starting;
    show(look);
    let launch = plan::launch(&plan, &program, &cwd, adapter.own_lldb);

    let (mut child, address) = adapter.start(tell).await?;
    let _guard = GroupGuard(child.id());
    let (heard, mut incoming) = unbounded_channel();
    let mut engine = Engine {
        start,
        told: look.clone(),
        look: look.clone(),
        tell,
        lines: vec![],
        heard,
        wants: HashMap::new(),
        numbers: HashMap::new(),
        address,
        can: Value::Null,
        front: 0,
        ended: false,
    };
    match &engine.address {
        None => {
            let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
                bail!("the debugger has no pipes");
            };
            engine.connect(input, output, launch, "launch");
        }
        Some(_) => engine.connect_again(launch, "launch").await?,
    }
    for order in early {
        engine.obey(order);
    }
    let late = tokio::time::sleep(START);
    tokio::pin!(late);
    let mut stopped = false;
    let result = loop {
        engine.show();
        if engine.ended {
            break Ok(());
        }
        tokio::select! {
            // In this order, so that the last words of the program are read before its end counts.
            biased;
            heard = incoming.recv() => match heard {
                Some((0, None)) | None => {
                    let known = engine.look.code.is_some() || engine.look.state != State::Starting;
                    break match known {
                        true => Ok(()),
                        false => Err(anyhow!("the debugger ended before the program began")),
                    };
                }
                Some((line, None)) => engine.close(line),
                Some((line, Some(message))) => if let Err(error) = engine.hear(line, message).await {
                    break Err(error);
                },
            },
            order = orders.recv() => match order {
                None | Some(Order::Stop) => {
                    stopped = true;
                    break Ok(());
                }
                Some(order) => engine.obey(order),
            },
            () = &mut late, if engine.look.state == State::Starting => {
                break Err(anyhow!("the debugger did not start within {} seconds", START.as_secs()));
            }
        }
    };
    engine.goodbye();
    let _ = tokio::time::timeout(GOODBYE, child.wait()).await;
    // What was still on its way is told as well.
    while let Ok((_, message)) = incoming.try_recv() {
        if let Some(message) = message.filter(|m| m["event"] == "output" || m["event"] == "exited") {
            let _ = engine.hear(0, message).await;
        }
    }
    if stopped {
        // That it was killed is no news.
        engine.look.code = None;
    }
    *look = engine.look;
    result
}

#[derive(Debug)]
struct Missing(&'static str, &'static str);

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is not installed", self.1)
    }
}

impl std::error::Error for Missing {}

fn missing(id: &'static str) -> anyhow::Error {
    let name = programs::program(id).map_or(id, |program| program.name);
    Missing(id, name).into()
}

struct Adapter {
    launch: Launch,
    /// It is spoken to over a port that it prints.
    port: bool,
    own_lldb: bool,
}

fn adapter(plan: &Plan, folder: &Path) -> Result<Adapter> {
    let mut launch = Launch {
        cwd: folder.into(),
        ..Launch::default()
    };
    let text = |path: PathBuf| path.to_string_lossy().into_owned();
    let mut port = false;
    let mut own_lldb = false;
    match plan.kind() {
        Kind::Python => {
            let What::Python { program, .. } = &plan.what else {
                unreachable!("only that is Python")
            };
            launch.program = program.clone();
            launch.args = ["-m", "debugpy.adapter"].map(String::from).into();
            let mut probe = std::process::Command::new(program)
                .args(["-c", "import debugpy.adapter"])
                .current_dir(folder)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("{program} cannot be started"))?;
            let end = std::time::Instant::now() + PROBE;
            let has = loop {
                if let Some(status) = probe.try_wait()? {
                    break status;
                }
                if std::time::Instant::now() > end {
                    let _ = probe.kill();
                    let _ = probe.wait();
                    bail!("the debugger was not found in time, because Python does not answer");
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            if !has.success() {
                let own = programs::installed("debugpy").ok_or_else(|| missing("debugpy"))?;
                let place = own.parent().and_then(Path::parent).unwrap_or(&own);
                let own = std::env::var_os("PYTHONPATH").unwrap_or_default();
                let own = std::env::split_paths(&own).filter(|path| !path.as_os_str().is_empty());
                let all = std::env::join_paths(std::iter::once(place.to_owned()).chain(own))?;
                launch.env.insert("PYTHONPATH".into(), text(all.into()));
            }
        }
        Kind::Native => {
            let installed = || crate::config::find_program("codelldb");
            match programs::installed("codelldb").or_else(installed) {
                Some(program) => {
                    own_lldb = true;
                    launch.program = text(program);
                }
                None => {
                    let other = crate::config::find_program("lldb-dap");
                    launch.program = text(other.ok_or_else(|| missing("codelldb"))?);
                }
            }
        }
        Kind::JavaScript => {
            let node = crate::config::find_program("node");
            launch.program = text(node.context("Node.js is not installed")?);
            let server = programs::installed("js-debug").ok_or_else(|| missing("js-debug"))?;
            launch.args = vec![text(server), "0".into(), "127.0.0.1".into()];
            port = true;
        }
        Kind::Go => {
            let own = programs::installed("delve").or_else(|| crate::config::find_program("dlv"));
            launch.program = text(own.ok_or_else(|| missing("delve"))?);
            launch.args = ["dap", "--listen=127.0.0.1:0"].map(String::from).into();
            // It starts go itself.
            launch.env.insert("PATH".into(), crate::config::search_path());
            port = true;
        }
    }
    Ok(Adapter {
        launch,
        port,
        own_lldb,
    })
}

impl Adapter {
    async fn start(&self, tell: &UnboundedSender<News>) -> Result<(Child, Option<String>)> {
        let mut child = command(&self.launch)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("{} cannot be started", self.launch.program))?;
        if let Some(errors) = child.stderr.take() {
            let tell = tell.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(errors).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    log::debug!("debugger: {line}");
                    let _ = tell.send(News::Said(Voice::Debugger, line + "\n"));
                }
            });
        }
        if !self.port {
            return Ok((child, None));
        }
        let output = child.stdout.take().context("the debugger has no pipes")?;
        let mut lines = BufReader::new(output).lines();
        let read = async {
            while let Some(line) = lines.next_line().await? {
                // Such as "Debug server listening at 127.0.0.1:4000".
                if let Some((_, address)) = line.split_once("listening at") {
                    return Ok(address.trim_start_matches(':').trim().to_owned());
                }
            }
            bail!("the debugger ended at once")
        };
        let address = tokio::time::timeout(START, read).await;
        let address = address.context("the debugger does not say where it is")??;
        // It goes on printing and must not wait for somebody who reads.
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        Ok((child, Some(address)))
    }
}

/// Runs cargo and gives what it printed for programs. What it says to people goes on.
async fn build(
    words: &[String],
    plan: &Plan,
    folder: &Path,
    tell: &UnboundedSender<News>,
) -> Result<String> {
    let cargo = crate::config::find_program("cargo").context("cargo is not installed")?;
    let launch = Launch {
        program: cargo.to_string_lossy().into_owned(),
        args: words.to_vec(),
        env: plan.env.clone(),
        cwd: folder.into(),
    };
    let mut child = command(&launch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let _guard = GroupGuard(child.id());
    let (Some(mut output), Some(errors)) = (child.stdout.take(), child.stderr.take()) else {
        bail!("cargo has no pipes");
    };
    let mut printed = String::new();
    let mut lines = BufReader::new(errors).lines();
    let says = async {
        while let Ok(Some(line)) = lines.next_line().await {
            let line = crate::process::strip_ansi(&line);
            let _ = tell.send(News::Said(Voice::Debugger, line + "\n"));
        }
    };
    let (read, ()) = tokio::join!(output.read_to_string(&mut printed), says);
    read?;
    if !child.wait().await?.success() {
        bail!("cargo could not build it, see the console");
    }
    Ok(printed)
}

async fn read_message(input: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Result<Option<Value>> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line).await? == 0 {
            return Ok(None);
        }
        let line = line.trim();
        if line.is_empty() {
            let Some(length) = length.take() else {
                continue;
            };
            if length > LARGEST {
                bail!("a message of {length} bytes");
            }
            let mut body = vec![0; length];
            input.read_exact(&mut body).await?;
            return Ok(Some(serde_json::from_slice(&body)?));
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse()?);
        }
    }
}

/// Reads what the protocol says is there. A debugger that is wrong about it is told on.
fn parsed<T: DeserializeOwned>(value: &Value) -> Result<T> {
    serde_json::from_value(value.clone()).context("the debugger sent something odd")
}

/// What a frame, a scope or a source is called without the parts nobody can use.
fn frame(frame: &dap::StackFrame) -> Frame {
    let source = frame.source.as_ref();
    // Code that is in no file has a number instead.
    let path = source.filter(|s| s.source_reference.unwrap_or(0) == 0);
    let path = path.and_then(|s| s.path.clone()).map(PathBuf::from);
    let hint = frame.presentation_hint;
    use dap::StackFramePresentationHint as Hint;
    let quiet = matches!(hint, Some(Hint::Label | Hint::Subtle | Hint::Deemphasize));
    let quiet_source = source
        .and_then(|s| serde_json::to_value(s).ok())
        .is_some_and(|s| s["presentationHint"] == "deemphasize");
    Frame {
        id: frame.id,
        name: frame.name.clone(),
        dim: quiet || quiet_source || path.is_none(),
        path,
        line: frame.line,
        column: frame.column,
    }
}

impl Engine<'_> {
    fn show(&mut self) {
        if self.look != self.told {
            self.told = self.look.clone();
            let _ = self.tell.send(News::Look(Box::new(self.look.clone())));
        }
    }

    fn say(&self, voice: Voice, text: impl Into<String>) {
        let _ = self.tell.send(News::Said(voice, text.into()));
    }

    fn connect(
        &mut self,
        mut input: impl AsyncWrite + Unpin + Send + 'static,
        output: impl AsyncRead + Unpin + Send + 'static,
        launch: Value,
        how: &str,
    ) {
        let (out, mut queue) = unbounded_channel::<Value>();
        // Tasks of their own, so that a debugger that is busy writing is still read.
        tokio::spawn(async move {
            while let Some(message) = queue.recv().await {
                let body = message.to_string();
                let text = format!("Content-Length: {}\r\n\r\n{body}", body.len());
                if input.write_all(text.as_bytes()).await.is_err() || input.flush().await.is_err() {
                    break;
                }
            }
        });
        let (heard, line) = (self.heard.clone(), self.lines.len());
        tokio::spawn(async move {
            let mut output = BufReader::new(output);
            loop {
                let message = read_message(&mut output).await;
                if let Err(error) = &message {
                    log::warn!("debugger: {error:#}");
                }
                let message = message.ok().flatten();
                let ended = message.is_none();
                if heard.send((line, message)).is_err() || ended {
                    break;
                }
            }
        });
        self.lines.push(Line {
            out,
            seq: 0,
            launch,
            how: how.into(),
            ready: false,
            closed: false,
        });
        let hello = json!({
            "clientID": "debil", "clientName": "debil", "adapterID": self.lines[line].launch["type"],
            "pathFormat": "path", "linesStartAt1": true, "columnsStartAt1": true,
            "supportsVariableType": true, "supportsVariablePaging": true,
            "supportsStartDebuggingRequest": self.address.is_some(),
        });
        self.ask(line, "initialize", hello, Want::Hello);
    }

    async fn connect_again(&mut self, launch: Value, how: &str) -> Result<()> {
        let address = self.address.clone().context("no address")?;
        let stream = tokio::net::TcpStream::connect(&address).await?;
        let (output, input) = stream.into_split();
        self.connect(input, output, launch, how);
        Ok(())
    }

    fn ask(&mut self, line: usize, command: &str, arguments: Value, want: Want) {
        let Some(to) = self.lines.get_mut(line) else {
            return;
        };
        to.seq += 1;
        let mut request = json!({ "seq": to.seq, "type": "request", "command": command });
        if !arguments.is_null() {
            request["arguments"] = arguments;
        }
        self.wants.insert((line, to.seq), want);
        let _ = to.out.send(request);
    }

    fn can(&self, what: &str) -> bool {
        self.can[what] == true
    }

    /// What a point needs that this debugger does not have. It would stop everywhere without it.
    fn lacks(&self, point: &Point) -> Option<&'static str> {
        let needs = [
            (&point.condition, "supportsConditionalBreakpoints", "conditions"),
            (&point.hits, "supportsHitConditionalBreakpoints", "hit counts"),
            (&point.message, "supportsLogPoints", "messages"),
        ];
        let mut needs = needs.into_iter();
        needs.find_map(|(text, can, name)| (!text.trim().is_empty() && !self.can(can)).then_some(name))
    }

    /// Tells the debugger the points of a file.
    fn send_points(&mut self, line: usize, file: &Path) {
        let points = self.start.points.get(file).cloned().unwrap_or_default();
        let some = |text: &str| Some(text.trim().to_owned()).filter(|t| !t.is_empty());
        let on = points.iter().filter(|point| !point.off && self.lacks(point).is_none());
        let on: Vec<dap::SourceBreakpoint> = on
            .map(|point| dap::SourceBreakpoint {
                column: None,
                condition: some(&point.condition),
                hit_condition: some(&point.hits),
                line: point.line,
                log_message: some(&point.message),
                mode: None,
            })
            .collect();
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let arguments = json!({
            "source": { "path": file, "name": name }, "breakpoints": on, "sourceModified": false,
        });
        self.ask(line, "setBreakpoints", arguments, Want::Points(file.into()));
    }

    fn send_traps(&mut self, line: usize) {
        let on = self.look.traps.iter().filter(|trap| trap.on);
        let on: Vec<&String> = on.map(|trap| &trap.id).collect();
        let arguments = json!({ "filters": on });
        if !self.look.traps.is_empty() {
            self.ask(line, "setExceptionBreakpoints", arguments, Want::Nothing);
        }
    }

    fn obey(&mut self, order: Order) {
        let front = self.front;
        let thread = self.look.thread;
        match order {
            Order::Points(file, points) => {
                self.start.points.insert(file.clone(), points);
                for line in 0..self.lines.len() {
                    if self.lines[line].ready {
                        self.send_points(line, &file);
                    }
                }
            }
            Order::Traps(on) => {
                if let Some(kind) = self.look.kind {
                    self.start.traps.insert(kind, on);
                }
                self.choose_traps();
                for line in 0..self.lines.len() {
                    if self.lines[line].ready {
                        self.send_traps(line);
                    }
                }
            }
            Order::Step(Step::Pause) => {
                if self.look.state == State::Running {
                    // Nothing may have stopped yet, so its threads are not known.
                    self.ask(self.running(), "threads", Value::Null, Want::Pause);
                }
            }
            Order::Step(step) => {
                let paused = self.look.state == State::Paused;
                // It takes the only one there is if nothing has stopped yet.
                let thread = thread.or(self.look.threads.first().map(|(id, _)| *id));
                let command = match step {
                    Step::Continue if paused => "continue",
                    Step::Over if paused => "next",
                    Step::Into if paused => "stepIn",
                    Step::Out if paused => "stepOut",
                    _ => return,
                };
                self.leave_stop();
                let arguments = json!({ "threadId": thread.unwrap_or(1) });
                self.ask(front, command, arguments, Want::Step);
            }
            Order::Thread(id) => {
                self.look.thread = Some(id);
                (self.look.frames, self.look.frame) = (vec![], None);
                self.ask_stack(id);
            }
            Order::Frame(id) => {
                self.look.frame = Some(id);
                self.look.stops += 1;
            }
            Order::Ask(number, command, arguments) => {
                self.ask(front, &command, arguments, Want::Caller(number));
            }
            Order::Stop => self.ended = true,
        }
    }

    /// The connection to the program that runs. The first one of js-debug only starts others.
    fn running(&self) -> usize {
        let open = |line: &usize| !self.lines[*line].closed;
        match self.front {
            0 => (0..self.lines.len()).rev().find(open).unwrap_or(0),
            front => front,
        }
    }

    /// One of several processes has ended.
    fn close(&mut self, line: usize) {
        self.lines[line].closed = true;
        let waiting: Vec<_> = self.wants.keys().filter(|(of, _)| *of == line).copied().collect();
        for key in waiting {
            if let Some(Want::Caller(number)) = self.wants.remove(&key) {
                let why = "the program has ended".to_owned();
                let _ = self.tell.send(News::Answer(number, Err(why)));
            }
        }
        if line == self.front {
            self.front = 0;
            self.look.thread = None;
            if self.look.state == State::Paused {
                self.leave_stop();
            }
        }
    }

    fn ask_stack(&mut self, thread: u64) {
        let arguments = json!({ "threadId": thread, "startFrame": 0, "levels": MAX_FRAMES });
        self.ask(self.front, "stackTrace", arguments, Want::Stack(thread));
    }

    /// The program goes on, so what was known about it is over.
    fn leave_stop(&mut self) {
        self.look.state = State::Running;
        self.look.frames.clear();
        self.look.frame = None;
        self.look.reason.clear();
    }

    fn choose_traps(&mut self) {
        if let Some(on) = self.look.kind.and_then(|kind| self.start.traps.get(&kind)) {
            for trap in &mut self.look.traps {
                trap.on = on.contains(&trap.id);
            }
        }
    }

    async fn hear(&mut self, line: usize, message: Value) -> Result<()> {
        match message["type"].as_str().unwrap_or_default() {
            "response" => {
                let answer: dap::Response = parsed(&message)?;
                self.answer(line, answer)
            }
            "event" => {
                let event: dap::Event = parsed(&message)?;
                self.event(line, event)
            }
            "request" => {
                let request: dap::Request = parsed(&message)?;
                let mine = request.command == "startDebugging" && self.address.is_some();
                let to = &mut self.lines[line];
                to.seq += 1;
                let mut reply = json!({
                    "seq": to.seq, "type": "response", "request_seq": request.seq,
                    "command": request.command, "success": mine,
                });
                if !mine {
                    reply["message"] = json!("notSupported");
                }
                let _ = to.out.send(reply);
                if mine {
                    let launch = request.arguments["configuration"].clone();
                    let how = request.arguments["request"].as_str().unwrap_or("launch");
                    self.connect_again(launch, how).await?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn answer(&mut self, line: usize, answer: dap::Response) -> Result<()> {
        let Some(want) = self.wants.remove(&(line, answer.request_seq)) else {
            return Ok(());
        };
        let body = answer.body.unwrap_or_default();
        if !answer.success {
            let said = body["error"]["format"].as_str().map(|text| {
                // Such as "File {path} does not exist".
                let all = body["error"]["variables"].as_object().into_iter().flatten();
                all.fold(text.to_owned(), |text, (name, value)| {
                    text.replace(&format!("{{{name}}}"), value.as_str().unwrap_or_default())
                })
            });
            let why = said.filter(|text| !text.is_empty()).or(answer.message);
            let why = why.unwrap_or_else(|| "the debugger does not say why".into());
            match want {
                Want::Caller(number) => {
                    let _ = self.tell.send(News::Answer(number, Err(why)));
                }
                Want::Hello | Want::Launch => bail!("the debugger could not start it: {why}"),
                Want::Points(file) => {
                    let count = self.start.points.get(&file).map_or(0, Vec::len);
                    let placed = Placed {
                        why,
                        ..Placed::default()
                    };
                    self.look.placed.insert(file, vec![placed; count]);
                }
                Want::Step => {
                    self.say(Voice::Debugger, format!("{why}\n"));
                    if let Some(thread) = self.look.thread {
                        self.look.state = State::Paused;
                        self.ask_stack(thread);
                    }
                }
                Want::Pause | Want::Paused => self.say(Voice::Debugger, format!("{why}\n")),
                _ => log::warn!("debugger: {why}"),
            }
            return Ok(());
        }
        match want {
            Want::Hello => {
                if self.can.is_null() || line > 0 {
                    self.can = body;
                }
                self.look.can_set = self.can("supportsSetVariable");
                let filters = self.can["exceptionBreakpointFilters"].as_array();
                let filters: Vec<Trap> = (filters.into_iter().flatten())
                    .filter_map(|filter| parsed::<dap::ExceptionBreakpointsFilter>(filter).ok())
                    .map(|filter| Trap {
                        id: filter.filter,
                        name: filter.label,
                        on: filter.default == Some(true),
                    })
                    .collect();
                self.look.traps = filters;
                self.choose_traps();
                let (launch, how) = (self.lines[line].launch.clone(), self.lines[line].how.clone());
                self.ask(line, &how, launch, Want::Launch);
            }
            Want::Launch | Want::Ready => {
                if self.look.state == State::Starting {
                    self.look.state = State::Running;
                }
            }
            Want::Points(file) => {
                let answer: dap::SetBreakpointsResponse = parsed(&body)?;
                let points = self.start.points.get(&file).cloned().unwrap_or_default();
                let mut made = answer.breakpoints.into_iter().peekable();
                let mut placed = Vec::new();
                for (at, point) in points.iter().enumerate() {
                    if let Some(name) = self.lacks(point).filter(|_| !point.off) {
                        placed.push(Placed {
                            why: format!("this debugger has no {name}"),
                            ..Placed::default()
                        });
                        continue;
                    }
                    let made = made.next_if(|_| !point.off);
                    if let Some(id) = made.as_ref().and_then(|made| made.id) {
                        self.numbers.insert(id, (file.clone(), at));
                    }
                    placed.push(made.map_or(Placed::default(), |made| place(&made, point.line)));
                }
                self.look.placed.insert(file, placed);
            }
            Want::Pause => {
                let answer: dap::ThreadsResponse = parsed(&body)?;
                let threads: Vec<_> = answer.threads.into_iter().map(|t| (t.id, t.name)).collect();
                let known = |id: &u64| threads.iter().any(|(other, _)| other == id);
                let first = threads.first().map(|(id, _)| *id);
                match self.look.thread.filter(known).or(first) {
                    Some(thread) => {
                        self.ask(line, "pause", json!({ "threadId": thread }), Want::Paused);
                    }
                    None => self.say(Voice::Debugger, "There is nothing to pause yet.\n"),
                }
                self.look.threads = threads;
            }
            Want::Threads => {
                let answer: dap::ThreadsResponse = parsed(&body)?;
                let threads = answer.threads.into_iter().map(|t| (t.id, t.name));
                self.look.threads = threads.collect();
                // Not every stop says which thread it was.
                let known = |id: &u64| self.look.threads.iter().any(|(other, _)| other == id);
                if line == self.front && self.look.state == State::Paused && !self.look.thread.as_ref().is_some_and(known)
                    && let Some((first, _)) = self.look.threads.first().cloned()
                {
                    self.look.thread = Some(first);
                    self.ask_stack(first);
                }
            }
            Want::Stack(thread) if self.look.thread == Some(thread) => {
                let answer: dap::StackTraceResponse = parsed(&body)?;
                self.look.frames = answer.stack_frames.iter().map(frame).collect();
                let own = self.look.frames.iter().find(|frame| !frame.dim);
                let first = own.or(self.look.frames.first());
                self.look.frame = first.map(|frame| frame.id);
                self.look.stops += 1;
            }
            Want::Why => {
                let about: dap::ExceptionInfoResponse = parsed(&body)?;
                let text = about.description.unwrap_or_default();
                let text = match text.contains(&about.exception_id) || about.exception_id.is_empty() {
                    true => text,
                    false => format!("{}: {text}", about.exception_id),
                };
                if !text.trim_matches([':', ' ']).is_empty() && self.look.state == State::Paused {
                    let words: Vec<_> = text.split_whitespace().collect();
                    self.look.reason = words.join(" ").trim_end_matches([':', ' ']).to_owned();
                }
            }
            Want::Caller(number) => {
                let _ = self.tell.send(News::Answer(number, Ok(body)));
            }
            Want::Stack(_) | Want::Step | Want::Paused | Want::Nothing => {}
        }
        Ok(())
    }

    fn event(&mut self, line: usize, event: dap::Event) -> Result<()> {
        let body = event.body;
        match event.event.as_str() {
            "initialized" => {
                self.lines[line].ready = true;
                let files: Vec<PathBuf> = self.start.points.keys().cloned().collect();
                for file in files {
                    self.send_points(line, &file);
                }
                self.send_traps(line);
                if self.can("supportsConfigurationDoneRequest") {
                    self.ask(line, "configurationDone", Value::Null, Want::Ready);
                }
            }
            "stopped" => {
                let stop: dap::StoppedEvent = parsed(&body)?;
                use dap::StoppedEventReason as Reason;
                self.front = line;
                self.look.state = State::Paused;
                (self.look.frames, self.look.frame) = (vec![], None);
                self.look.thread = stop.thread_id.or(self.look.thread);
                let said = stop.text.filter(|text| !text.is_empty());
                let exception = stop.reason == Reason::Exception;
                self.look.reason = match stop.reason {
                    Reason::Breakpoint => "Breakpoint".into(),
                    Reason::Step => "Step".into(),
                    Reason::Pause => "Paused".into(),
                    Reason::Entry => "Start of the program".into(),
                    _ => (said.clone().or(stop.description)).unwrap_or_else(|| "Stopped".into()),
                };
                self.ask(line, "threads", Value::Null, Want::Threads);
                if let Some(thread) = self.look.thread {
                    self.ask_stack(thread);
                    if exception && self.can("supportsExceptionInfoRequest") {
                        let arguments = json!({ "threadId": thread });
                        self.ask(line, "exceptionInfo", arguments, Want::Why);
                    }
                }
            }
            "continued" if line == self.front => self.leave_stop(),
            "thread" => self.ask(line, "threads", Value::Null, Want::Threads),
            "output" => {
                let said: dap::OutputEvent = parsed(&body)?;
                use dap::OutputEventCategory as Category;
                let voice = match said.category {
                    Some(Category::Telemetry) => return Ok(()),
                    Some(Category::Stdout) => Voice::Output,
                    Some(Category::Stderr) => Voice::Error,
                    _ => Voice::Debugger,
                };
                self.say(voice, crate::process::strip_ansi(&said.output));
            }
            "breakpoint" => {
                let news: dap::BreakpointEvent = parsed(&body)?;
                let known = news.breakpoint.id.and_then(|id| self.numbers.get(&id));
                if let Some((file, at)) = known.cloned()
                    && let Some(point) = self.start.points.get(&file).and_then(|p| p.get(at))
                    && let Some(old) = self.look.placed.get_mut(&file).and_then(|p| p.get_mut(at))
                {
                    *old = place(&news.breakpoint, point.line);
                }
            }
            "capabilities" => {
                for (name, value) in body["capabilities"].as_object().into_iter().flatten() {
                    self.can[name.as_str()] = value.clone();
                }
            }
            "exited" => {
                // Not through the type, which knows no numbers below zero.
                self.look.code = body["exitCode"].as_i64();
            }
            // One of several processes may end before the others.
            "terminated" if line == 0 => self.ended = true,
            _ => {}
        }
        Ok(())
    }

    fn goodbye(&mut self) {
        for line in 0..self.lines.len() {
            let arguments = json!({ "terminateDebuggee": true });
            self.ask(line, "disconnect", arguments, Want::Nothing);
        }
    }
}

fn place(made: &dap::Breakpoint, line: u32) -> Placed {
    Placed {
        verified: made.verified,
        line: made.line.filter(|l| *l != line && *l > 0),
        why: made.message.clone().unwrap_or_default(),
    }
}
