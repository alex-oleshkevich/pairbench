//! One thread owns every agent process and its I/O.
//!
//! The kernel sends a child its "parent died" signal when the thread that started it ends,
//! so agents must all be started from a thread that lives as long as the app.

use crate::bridge::Bridge;
use crate::browser::Hub;
use crate::computer::Computer;
use crate::customize::McpServer;
use crate::event::{Command, Event, Level, TurnEnd};
use crate::oauth::{Change, Logins};
use crate::provider::{self, Io, SessionSpec};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

/// How long an agent gets to confirm Stop before its process group is ended.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// Closing stdin, SIGTERM and SIGKILL together take at most this long.
const EXIT_GRACE: Duration = Duration::from_millis(3500);

/// A very large repository may take longer; then going back to a message is not offered.
const SNAPSHOT: Duration = Duration::from_secs(20);

/// How the folders are now, for going back to it later. Says why if it could not be noted.
async fn note_files(folders: Vec<PathBuf>, owner: String) -> Vec<Event> {
    let mut events = Vec::new();
    for dir in folders {
        let work = tokio::task::spawn_blocking({
            let (dir, owner) = (dir.clone(), owner.clone());
            // A folder without git has nothing to go back to.
            move || crate::git::root(&dir).map(|_| crate::git::snapshot(&dir, &owner))
        });
        let error = match tokio::time::timeout(SNAPSHOT, work).await {
            Ok(Ok(None)) => continue,
            Ok(Ok(Some(Ok(tree)))) => {
                events.push(Event::Snapshot { dir, tree });
                continue;
            }
            Ok(Ok(Some(Err(error)))) => format!("{error:#}"),
            Ok(Err(error)) => error.to_string(),
            Err(_) => "it took too long".into(),
        };
        let dir = dir.display();
        events.push(Event::notice(
            Level::Warning,
            format!("The files in {dir} were not noted before this message, so they cannot be put back later: {error}"),
        ));
    }
    events
}

type Job = Box<dyn FnOnce(watch::Receiver<bool>) -> Pin<Box<dyn Future<Output = ()>>> + Send>;

pub type Given = Arc<dyn Fn(&crate::store::SessionMeta) -> Vec<McpServer> + Send + Sync>;
pub type Hide = Arc<dyn Fn(&str, Vec<Event>) -> Vec<Event> + Send + Sync>;

pub struct Runtime {
    /// Given to sessions that can use a browser.
    pub browser: Option<Arc<Hub>>,
    pub debugger: Option<Arc<crate::debug::Hub>>,
    pub terminal_app: Option<Arc<crate::tui::Hub>>,
    pub android: Option<Arc<crate::android::Hub>>,
    /// Given to sessions while the person lets agents use this computer.
    pub computer: Option<Arc<Computer>>,
    /// More MCP servers for a session.
    pub given: Option<Given>,
    /// Covers secrets in what agents say, before it is shown or saved.
    pub hide: Option<Hide>,
    pub logins: Arc<Logins>,
    /// Sign-ins that were renewed or are of no use any more, for whoever stores them.
    pub renewed: Option<UnboundedReceiver<Change>>,
    jobs: Mutex<Option<UnboundedSender<Job>>>,
    done: Mutex<std::sync::mpsc::Receiver<()>>,
}

/// A running session. Dropping `commands` ends it.
pub struct Handle {
    pub commands: UnboundedSender<Command>,
    pub events: UnboundedReceiver<Event>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

impl Runtime {
    pub fn new() -> Self {
        let (jobs, mut queue) = unbounded_channel::<Job>();
        let (done_tx, done) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("agents".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("tokio runtime");
                let (stop, stopped) = watch::channel(false);
                let local = tokio::task::LocalSet::new();
                local.block_on(&runtime, async {
                    while let Some(job) = queue.recv().await {
                        tokio::task::spawn_local(job(stopped.clone()));
                    }
                });
                let _ = stop.send(true);
                runtime.block_on(async {
                    let _ =
                        tokio::time::timeout(EXIT_GRACE + Duration::from_millis(500), local).await;
                });
                runtime.shutdown_background();
                let _ = done_tx.send(());
            })
            .expect("agent thread");
        let (logins, renewed) = Logins::new();
        Self {
            browser: None,
            debugger: None,
            terminal_app: None,
            android: None,
            computer: None,
            given: None,
            hide: None,
            logins,
            renewed: Some(renewed),
            jobs: Mutex::new(Some(jobs)),
            done: Mutex::new(done),
        }
    }

    fn submit(&self, job: Job) {
        if let Some(jobs) = &*self.jobs.lock().expect("not poisoned") {
            let _ = jobs.send(job);
        }
    }

    /// Runs one future on the agent thread. The receiver fails if the app is quitting.
    pub fn run<T, F>(&self, work: impl FnOnce() -> F + Send + 'static) -> oneshot::Receiver<T>
    where
        T: Send + 'static,
        F: Future<Output = T> + 'static,
    {
        let (tx, rx) = oneshot::channel();
        self.submit(Box::new(move |_| {
            Box::pin(async move {
                let _ = tx.send(work().await);
            })
        }));
        rx
    }

    /// The same for work that is of no use without its answer: it ends when the receiver is dropped.
    pub fn ask<T, F>(&self, work: impl FnOnce() -> F + Send + 'static) -> oneshot::Receiver<T>
    where
        T: Send + 'static,
        F: Future<Output = T> + 'static,
    {
        let (mut tx, rx) = oneshot::channel();
        self.submit(Box::new(move |_| {
            Box::pin(async move {
                let answer = tokio::select! {
                    answer = work() => answer,
                    () = tx.closed() => return,
                };
                let _ = tx.send(answer);
            })
        }));
        rx
    }

    /// Runs something that lasts. It is told when the app is quitting.
    pub fn keep<F>(&self, work: impl FnOnce(watch::Receiver<bool>) -> F + Send + 'static)
    where
        F: Future<Output = ()> + 'static,
    {
        self.submit(Box::new(move |stopped| Box::pin(work(stopped))));
    }

    pub fn start(&self, spec: SessionSpec) -> Handle {
        let (commands, command_rx) = unbounded_channel();
        let (event_tx, events) = unbounded_channel();
        if let Some(host) = crate::host::of(&spec.cwd) {
            self.submit(Box::new(move |stopped| {
                Box::pin(crate::host::relay(
                    host, spec, command_rx, event_tx, stopped,
                ))
            }));
            return Handle { commands, events };
        }
        self.submit(Box::new(move |stopped| {
            Box::pin(supervise(spec, command_rx, event_tx, stopped))
        }));
        Handle { commands, events }
    }

    /// Ends every agent. Blocks for up to about four seconds.
    pub fn shutdown(&self) {
        let jobs = self.jobs.lock().expect("not poisoned").take();
        if jobs.is_some() {
            drop(jobs);
            let done = self.done.lock().expect("not poisoned");
            let _ = done.recv_timeout(EXIT_GRACE + Duration::from_secs(1));
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Passes commands and events through, and ends an agent that ignores Stop or Shutdown.
async fn supervise(
    mut spec: SessionSpec,
    mut commands: UnboundedReceiver<Command>,
    events: UnboundedSender<Event>,
    mut stopped: watch::Receiver<bool>,
) {
    let (inner_tx, inner_rx) = unbounded_channel();
    let (event_tx, mut event_rx) = unbounded_channel();
    let mut bridge = Bridge::open(&spec).await;
    spec.bridge = bridge.as_ref().map(|b| b.server.clone());
    let agent = {
        let spec = spec.clone();
        let io = Io {
            commands: inner_rx,
            events: event_tx,
        };
        async move {
            spec.renew_logins().await;
            provider::run(spec, io).await;
        }
    };
    tokio::pin!(agent);
    let mut deadline: Option<Instant> = None;
    let mut ending = false;
    let mut finished = false;
    let mut working = false;
    // While the files are noted, the message waits, and what is sent after it.
    let mut notes: Option<Pin<Box<dyn Future<Output = Vec<Event>>>>> = None;
    let mut held: Vec<Command> = Vec::new();
    loop {
        tokio::select! {
            biased;
            found = async { notes.as_mut().expect("there are some").await }, if notes.is_some() => {
                notes = None;
                for event in found {
                    let _ = events.send(event);
                }
                for command in held.drain(..) {
                    let _ = inner_tx.send(command);
                }
            }
            event = event_rx.recv() => match event {
                Some(Event::Stopped { error }) => {
                    let error = if ending { None } else { error };
                    let _ = events.send(Event::Stopped { error });
                    return;
                }
                Some(event) => {
                    if matches!(event, Event::TurnStarted) {
                        working = true;
                    }
                    if matches!(event, Event::TurnEnded { .. }) {
                        working = false;
                        if !ending {
                            deadline = None;
                        }
                        if let Some(bridge) = &mut bridge {
                            bridge.end_turn(&events);
                        }
                    }
                    if let Event::ModeChanged { mode } = event {
                        spec.mode = mode;
                    }
                    let _ = events.send(event);
                }
                None => return,
            },
            Some(call) = async { bridge.as_mut()?.next().await } => {
                if let Some(bridge) = &mut bridge {
                    bridge.handle(call, &spec, &events).await;
                }
            }
            _ = &mut agent, if !finished => finished = true,
            command = commands.recv(), if !ending => match command {
                Some(command) => {
                    let spoke = matches!(command, Command::Prompt(_) | Command::Steer(_));
                    if let Some(computer) = spec.computer.as_ref().filter(|_| spoke) {
                        computer.resume(&spec.session);
                    }
                    match &command {
                        Command::Answer { request, answer } => {
                            if let Some(bridge) = &mut bridge
                                && bridge.answer(request, answer, &events)
                            {
                                continue;
                            }
                        }
                        Command::SetMode(mode) => spec.mode = *mode,
                        // The turn before this one may have ended while it was being stopped.
                        Command::Prompt(_) => {
                            working = true;
                            deadline = None;
                        }
                        // The agent has not heard of the message yet, and never will.
                        Command::Interrupt if notes.take().is_some() => {
                            working = false;
                            held.retain(|c| !matches!(c, Command::Prompt(_) | Command::Steer(_)));
                            for command in held.drain(..) {
                                let _ = inner_tx.send(command);
                            }
                            if let Some(bridge) = &mut bridge {
                                bridge.end_turn(&events);
                            }
                            let _ = events.send(Event::TurnEnded { end: TurnEnd::Interrupted });
                            continue;
                        }
                        Command::Interrupt if working => {
                            deadline = deadline.or(Some(Instant::now() + STOP_GRACE))
                        }
                        Command::Shutdown => {
                            notes = None;
                            held.clear();
                            ending = true;
                            deadline = Some(Instant::now() + EXIT_GRACE);
                        }
                        _ => {}
                    }
                    // A short job changes nothing.
                    if matches!(command, Command::Prompt(_)) && !spec.short && notes.is_none() {
                        // Before the agent can change anything.
                        let folders = std::iter::once(&spec.cwd).chain(&spec.extra);
                        let folders = folders.cloned().collect();
                        notes = Some(Box::pin(note_files(folders, spec.session.clone())));
                    }
                    if notes.is_some() {
                        held.push(command);
                        continue;
                    }
                    let _ = inner_tx.send(command);
                }
                None => {
                    ending = true;
                    deadline = Some(Instant::now() + EXIT_GRACE);
                    let _ = inner_tx.send(Command::Shutdown);
                }
            },
            _ = stopped.wait_for(|s| *s), if !ending => {
                ending = true;
                deadline = Some(Instant::now() + EXIT_GRACE);
                let _ = inner_tx.send(Command::Shutdown);
            }
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                if !ending {
                    // Stop was not confirmed: end the process, the session can be resumed.
                    ending = true;
                    deadline = Some(Instant::now() + EXIT_GRACE);
                    let _ = inner_tx.send(Command::Shutdown);
                } else {
                    // Dropping the agent kills its process group.
                    let _ = events.send(Event::Stopped { error: None });
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_ends_when_nobody_waits_for_its_answer() {
        struct Told(std::sync::mpsc::Sender<()>);
        impl Drop for Told {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let runtime = Runtime::new();
        assert_eq!(runtime.ask(|| async { 1 }).blocking_recv(), Ok(1));
        let (begun, has_begun) = std::sync::mpsc::channel();
        let (sender, ended) = std::sync::mpsc::channel();
        let answer = runtime.ask(move || async move {
            let _told = Told(sender);
            let _ = begun.send(());
            std::future::pending::<()>().await
        });
        let patience = Duration::from_secs(10);
        has_begun.recv_timeout(patience).unwrap();
        drop(answer);
        ended.recv_timeout(patience).unwrap();
    }
}
