//! Android emulators that the person and the agents use together: one screen, one queue of
//! touches, one log.

pub mod keys;
mod log;
mod sdk;
mod tools;
mod tree;
mod wire;

pub use log::{Crash, Line};
pub use sdk::{Avd, Sdk};
pub use tools::{NAME, QUESTION, REASON, SUBJECT, card, definition, only_looks, told};
pub use wire::Frame;

use anyhow::{Context as _, Result, bail, ensure};
use sdk::{Adb, Running};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedMutexGuard, mpsc, watch};

/// Pictures come at up to 100 MB a second, which would hold up the thread of the agents.
static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("android")
        .enable_all()
        .build()
        .expect("tokio runtime")
});

/// The agent goes on this long after the person last touched the screen.
const QUIET: Duration = Duration::from_secs(4);
/// An emulator ends by itself when nothing has asked it for so many seconds, such as after
/// debil is closed. While debil is open it asks all the time.
const ALONE: &str = "300";
const START: Duration = Duration::from_secs(90);
const STOP: Duration = Duration::from_secs(30);
const PERSON: u64 = 0;
const AGENT: u64 = 1;

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Starting,
    /// There is a picture, but Android is not ready yet.
    Booting,
    Ready,
    Stopping,
    /// It ended, or never started, for this reason.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub avd: Avd,
    pub on: bool,
}

/// What is there and what is missing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overview {
    pub sdk: Sdk,
    /// Why this computer cannot run an emulator.
    pub obstacle: Option<String>,
    pub devices: Vec<Device>,
}

/// What an agent pressed last: a place in parts of the upright screen, and its name.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub area: [f32; 4],
    pub name: String,
    pub at: Instant,
}

/// What a tab shows of a device.
#[derive(Clone)]
pub struct Screen {
    pub avd: Avd,
    pub phase: Phase,
    pub since: Instant,
    pub frame: Option<Arc<Frame>>,
    pub frames: u64,
    /// An agent wants to go on and waits for the person.
    pub waiting: bool,
    pub mark: Option<Mark>,
    /// Grows with the log.
    pub lines: u64,
}

pub enum Input {
    /// In parts of the picture as it is shown, from the top left.
    Touch {
        x: f32,
        y: f32,
        down: bool,
    },
    Key(&'static str),
    Text(String),
}

struct State {
    overview: Overview,
    looked: bool,
    /// The device of each session.
    chosen: HashMap<String, String>,
    /// Sessions whose agent opened a device, with a number that grows.
    offered: HashMap<String, usize>,
    allowed: HashSet<(String, String)>,
    live: HashMap<String, Arc<Live>>,
    /// Devices that are told to stop.
    ending: HashSet<String>,
    news: Vec<String>,
}

pub struct Hub {
    logs: PathBuf,
    state: Mutex<State>,
    changed: watch::Sender<u64>,
}

struct Now {
    phase: Phase,
    /// The upright screen, in pixels.
    size: (u32, u32),
    since: Instant,
    client: Option<wire::Client>,
    adb: Option<Adb>,
    frame: Option<Arc<Frame>>,
    frames: u64,
    log: log::Log,
    /// When the person last touched it. A finger that is still down has no end.
    touched: Option<Instant>,
    /// The session whose person has a finger down, and where.
    held: Option<(String, (f32, f32))>,
    waiting: usize,
    /// The newest list that the agent of each session got.
    elements: HashMap<String, Vec<tree::Element>>,
    /// The size of the last picture it got, for the places it names.
    pictures: HashMap<String, (u32, u32, u8)>,
    mark: Option<Mark>,
    ours: bool,
}

/// A device that is open here.
struct Live {
    avd: Avd,
    now: Mutex<Now>,
    turn: Arc<tokio::sync::Mutex<()>>,
    person: mpsc::UnboundedSender<Input>,
    /// How large the picture is in each tab that shows it.
    viewers: watch::Sender<BTreeMap<u64, (u32, u32)>>,
    changed: watch::Sender<()>,
}

impl Live {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Lifts the finger of a person who cannot do it any more.
    fn let_go(&self, session: &str) {
        let mut now = self.now();
        if let Some((_, (x, y))) = now.held.take_if(|(who, _)| who == session) {
            now.touched = Some(Instant::now());
            let _ = self.person.send(Input::Touch { x, y, down: false });
        }
    }

    fn is_given_up(&self) -> bool {
        let now = self.now();
        now.phase == Phase::Stopping && now.client.is_none()
    }

    fn client(&self) -> Result<wire::Client> {
        let now = self.now();
        if let Phase::Failed(reason) = &now.phase {
            bail!("{} cannot be used now: {reason}", self.avd.name);
        }
        now.client
            .clone()
            .with_context(|| format!("{} is still starting", self.avd.name))
    }

    fn adb(&self) -> Result<Adb> {
        self.client()?;
        self.now()
            .adb
            .clone()
            .context("adb is missing in the Android SDK")
    }

    async fn touch(
        &self,
        client: &wire::Client,
        finger: u64,
        at: (f32, f32),
        down: bool,
    ) -> Result<()> {
        let (width, height) = self.now().size;
        let place = |part: f32, side: u32| {
            ((part.clamp(0., 1.) * side as f32).round() as u32).min(side - 1)
        };
        client
            .touch(finger, (place(at.0, width), place(at.1, height)), down)
            .await
    }

    /// Waits until the person leaves the screen alone, and keeps other agents off it.
    async fn turn(&self) -> Result<OwnedMutexGuard<()>> {
        struct Waiting<'a>(&'a Live);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.now().waiting -= 1;
                self.0.changed.send_replace(());
            }
        }
        let busy =
            |now: &Now| now.held.is_some() || now.touched.is_some_and(|at| at.elapsed() < QUIET);
        let mut waiting = None;
        let started = Instant::now();
        loop {
            if !busy(&self.now()) {
                let guard = self.turn.clone().lock_owned().await;
                if !busy(&self.now()) {
                    return Ok(guard);
                }
            }
            if waiting.is_none() {
                self.now().waiting += 1;
                waiting = Some(Waiting(self));
                self.changed.send_replace(());
            }
            ensure!(
                started.elapsed() < Duration::from_secs(120),
                "The user is using the emulator. Nothing was done. Ask them before you go on."
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// Where a point of the picture is on the upright screen, both in parts of a whole.
pub fn upright((x, y): (f32, f32), rotation: u8) -> (f32, f32) {
    match rotation {
        1 => (1. - y, x),
        2 => (1. - x, 1. - y),
        3 => (y, 1. - x),
        _ => (x, y),
    }
}

/// The other way round, for an area.
pub fn shown([x, y, width, height]: [f32; 4], rotation: u8) -> [f32; 4] {
    match rotation {
        1 => [y, 1. - x - width, height, width],
        2 => [1. - x - width, 1. - y - height, width, height],
        3 => [1. - y - height, x, height, width],
        _ => [x, y, width, height],
    }
}

impl Hub {
    /// `logs` is a folder for what the emulators print.
    pub fn new(logs: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            logs,
            state: Mutex::new(State {
                overview: Overview::default(),
                looked: false,
                chosen: HashMap::new(),
                offered: HashMap::new(),
                allowed: HashSet::new(),
                live: HashMap::new(),
                ending: HashSet::new(),
                news: vec![],
            }),
            changed: watch::channel(0).0,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn touch(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// What went wrong since the last call.
    pub fn news(&self) -> Vec<String> {
        std::mem::take(&mut self.state().news)
    }

    fn tell(&self, error: anyhow::Error) {
        self.state().news.push(format!("{error:#}"));
        self.touch();
    }

    /// The sessions that have a running device.
    pub fn sessions(&self) -> Vec<String> {
        let state = self.state();
        let runs = |avd: &String| {
            let live = state.live.get(avd);
            live.is_some_and(|live| !matches!(live.now().phase, Phase::Failed(_)))
        };
        let shown = state.chosen.iter().filter(|(_, avd)| runs(avd));
        shown.map(|(session, _)| session.clone()).collect()
    }

    /// `None` until somebody has looked.
    pub fn overview(&self) -> Option<Overview> {
        let state = self.state();
        state.looked.then(|| state.overview.clone())
    }

    /// Looks what is installed and what runs.
    pub fn look(self: &Arc<Self>) {
        let hub = self.clone();
        RUNTIME.spawn(async move { hub.survey().await });
    }

    async fn survey(&self) -> Overview {
        let sdk = sdk::find();
        let known = {
            let state = self.state();
            state.looked && state.overview.obstacle.is_none() && state.overview.sdk == sdk
        };
        let obstacle = match &sdk.emulator {
            Some(emulator) if !known => sdk::can_run(emulator).await.err(),
            _ => None,
        };
        let running = sdk::running();
        let on = |avd: &Avd| running.iter().any(|r| r.avd == avd.id);
        let devices = sdk::avds()
            .into_iter()
            .map(|avd| Device { on: on(&avd), avd });
        let overview = Overview {
            sdk,
            obstacle,
            devices: devices.collect(),
        };
        let mut state = self.state();
        (state.overview, state.looked) = (overview.clone(), true);
        drop(state);
        self.touch();
        overview
    }

    fn live(&self, session: &str) -> Option<Arc<Live>> {
        let state = self.state();
        state.live.get(state.chosen.get(session)?).cloned()
    }

    pub fn screen(&self, session: &str) -> Option<Screen> {
        let live = self.live(session)?;
        let now = live.now();
        Some(Screen {
            avd: Avd {
                size: now.size,
                ..live.avd.clone()
            },
            phase: now.phase.clone(),
            since: now.since,
            frame: now.frame.clone(),
            frames: now.frames,
            waiting: now.waiting > 0,
            mark: now.mark.clone(),
            lines: now.log.turn,
        })
    }

    pub fn log(&self, session: &str) -> Vec<Arc<Line>> {
        let live = self.live(session);
        live.map(|live| live.now().log.lines.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn crashes(&self, session: &str) -> Vec<Crash> {
        self.live(session)
            .map(|live| live.now().log.crashes.clone())
            .unwrap_or_default()
    }

    pub fn clear_log(&self, session: &str) {
        if let Some(live) = self.live(session) {
            live.now().log.clear();
        }
        self.touch();
    }

    /// How often the agent of a session opened a device.
    pub fn offered(&self, session: &str) -> usize {
        self.state().offered.get(session).copied().unwrap_or(0)
    }

    /// Shows a device in a session, and starts it if it does not run.
    pub fn open(self: &Arc<Self>, session: &str, avd: Avd) {
        self.begin(session, avd);
    }

    fn begin(self: &Arc<Self>, session: &str, avd: Avd) -> Arc<Live> {
        let mut state = self.state();
        let old = state.chosen.insert(session.into(), avd.id.clone());
        if let Some(old) = old.filter(|old| *old != avd.id)
            && let Some(live) = state.live.get(&old)
        {
            live.let_go(session);
        }
        let known = state.live.get(&avd.id);
        if let Some(live) = known.filter(|live| !matches!(live.now().phase, Phase::Failed(_))) {
            let live = live.clone();
            drop(state);
            self.touch();
            return live;
        }
        let (person, inputs) = mpsc::unbounded_channel();
        let live = Arc::new(Live {
            now: Mutex::new(Now {
                phase: Phase::Starting,
                size: avd.size,
                since: Instant::now(),
                client: None,
                adb: None,
                frame: None,
                frames: 0,
                log: log::Log::default(),
                touched: None,
                held: None,
                waiting: 0,
                elements: HashMap::new(),
                pictures: HashMap::new(),
                mark: None,
                ours: false,
            }),
            turn: Arc::default(),
            person,
            viewers: watch::channel(BTreeMap::new()).0,
            changed: watch::channel(()).0,
            avd,
        });
        state.live.insert(live.avd.id.clone(), live.clone());
        drop(state);
        self.touch();
        let (hub, kept) = (self.clone(), live.clone());
        RUNTIME.spawn(async move { hub.keep(kept, inputs).await });
        live
    }

    /// The session has no use for its device any more. The device goes on.
    pub fn leave(&self, session: &str) {
        self.let_go(session);
        let mut state = self.state();
        state.chosen.remove(session);
        state.offered.remove(session);
        state.allowed.retain(|(who, _)| who != session);
        // One that failed would be there again with the next look at it.
        let State { live, chosen, .. } = &mut *state;
        live.retain(|id, live| {
            let failed = matches!(live.now().phase, Phase::Failed(_));
            !failed || chosen.values().any(|used| used == id)
        });
        drop(state);
        self.touch();
    }

    /// The tab goes away, maybe with a finger still down.
    pub fn let_go(&self, session: &str) {
        if let Some(live) = self.live(session) {
            live.let_go(session);
        }
    }

    /// How large a tab shows the picture, in pixels. `None` if it does not.
    pub fn view(&self, session: &str, viewer: u64, size: Option<(u32, u32)>) {
        let own = self.live(session);
        let all: Vec<Arc<Live>> = self.state().live.values().cloned().collect();
        for live in all {
            let size = size.filter(|_| own.as_ref().is_some_and(|own| Arc::ptr_eq(own, &live)));
            live.viewers.send_if_modified(|viewers| match size {
                Some(size) => viewers.insert(viewer, size) != Some(size),
                None => viewers.remove(&viewer).is_some(),
            });
        }
    }

    pub fn input(&self, session: &str, input: Input) {
        let Some(live) = self.live(session) else {
            return;
        };
        {
            let mut now = live.now();
            now.touched = Some(Instant::now());
            if let Input::Touch { x, y, down } = input {
                now.held = down.then(|| (session.to_owned(), (x, y)));
            }
            // What the numbers of the agent mean may have changed.
            now.elements.clear();
        }
        let _ = live.person.send(input);
    }

    /// The person is done with the screen, so the agent does not have to wait.
    pub fn give_back(&self, session: &str) {
        if let Some(live) = self.live(session) {
            live.now().touched = None;
        }
    }

    pub fn rotate(self: &Arc<Self>, session: &str) {
        let client = self.live(session).and_then(|live| live.client().ok());
        self.with_adb(session, |adb| async move {
            let client = client.context("the emulator is still starting")?;
            // Android shows nothing upside down, so the way back to upright may take three turns.
            let turns = client.png(160).await?.rotation.max(1);
            for _ in 1..turns {
                adb.ask(&["emu", "rotate"], 20).await?;
            }
            adb.ask(&["emu", "rotate"], 20).await
        });
    }

    fn with_adb<F>(self: &Arc<Self>, session: &str, work: impl FnOnce(Adb) -> F + Send + 'static)
    where
        F: Future<Output = Result<String>> + Send + 'static,
    {
        let (hub, live) = (self.clone(), self.live(session));
        let Some(live) = live else { return };
        RUNTIME.spawn(async move {
            let done = async { work(live.adb()?).await };
            if let Err(error) = done.await {
                hub.tell(error);
            }
        });
    }

    /// Ends an emulator, wherever it was started.
    pub fn stop(self: &Arc<Self>, avd: &str) {
        let (hub, avd) = (self.clone(), avd.to_owned());
        let live = {
            let mut state = self.state();
            if !state.ending.insert(avd.clone()) {
                return;
            }
            state.live.get(&avd).cloned()
        };
        let before = live.as_ref().map(|live| {
            let mut now = live.now();
            let before = now.phase.clone();
            if !matches!(before, Phase::Failed(_)) {
                now.phase = Phase::Stopping;
            }
            drop(now);
            live.changed.send_replace(());
            before
        });
        self.touch();
        RUNTIME.spawn(async move {
            let ours = live.as_ref().is_some_and(|live| live.now().ours);
            if let Err(error) = end(&avd, ours).await {
                if let (Some(live), Some(before)) = (live, before) {
                    let mut now = live.now();
                    if now.phase == Phase::Stopping {
                        now.phase = before;
                    }
                }
                hub.tell(error);
            }
            hub.state().ending.remove(&avd);
            hub.survey().await;
        });
    }

    pub fn is_ending(&self, avd: &str) -> bool {
        self.state().ending.contains(avd)
    }

    async fn keep(self: Arc<Self>, live: Arc<Live>, inputs: mpsc::UnboundedReceiver<Input>) {
        let result = self.run(&live, inputs).await;
        self.settle(&live, result);
        self.touch();
        self.survey().await;
    }

    fn settle(&self, live: &Live, result: Result<()>) {
        let id = &live.avd.id;
        let mut state = self.state();
        let mut now = live.now();
        now.client = None;
        if now.phase == Phase::Stopping {
            state.live.remove(id);
            state.chosen.retain(|_, used| used != id);
        } else {
            let reason = result.err().map(|error| {
                let reason = format!("{error:#}");
                let first = reason.chars().next().unwrap_or('T');
                format!(
                    "{}{}",
                    first.to_uppercase(),
                    &reason[first.len_utf8().min(reason.len())..]
                )
            });
            now.phase = Phase::Failed(reason.unwrap_or_else(|| "The emulator has ended.".into()));
            now.frame = None;
        }
    }

    async fn run(&self, live: &Live, inputs: mpsc::UnboundedReceiver<Input>) -> Result<()> {
        let sdk = sdk::find();
        let on = |r: &Running| r.avd == live.avd.id;
        let mut child = None;
        let output = self.logs.join(format!("{}.log", live.avd.id));
        if !sdk::running().iter().any(on) {
            let emulator = sdk.emulator.context("The Android SDK has no emulator.")?;
            if let Err(obstacle) = sdk::can_run(&emulator).await {
                bail!(obstacle);
            }
            std::fs::create_dir_all(&self.logs)?;
            let file = std::fs::File::create(&output)?;
            let mut command = tokio::process::Command::new(emulator);
            command
                .args(["-avd", &live.avd.id, "-no-window", "-no-metrics"])
                .args(["-grpc-use-token", "-idle-grpc-timeout", ALONE])
                .stdin(Stdio::null())
                .stdout(file.try_clone()?)
                .stderr(file);
            #[cfg(unix)]
            command.process_group(0);
            child = Some(command.spawn().context("The emulator could not start.")?);
            live.now().ours = true;
        }
        // Before it tells about itself nobody else can end it.
        let given_up = async {
            let mut changes = live.changed.subscribe();
            while !live.is_given_up() {
                let _ = changes.changed().await;
            }
        };
        let ended = async {
            let Some(child) = &mut child else {
                return std::future::pending().await;
            };
            tokio::select! {
                _ = child.wait() => {}
                _ = given_up => drop(child.kill().await),
            }
            let log = std::fs::read(&output).unwrap_or_default();
            let why = sdk::why(&String::from_utf8_lossy(&log));
            anyhow::Error::msg(why.unwrap_or_else(|| "The emulator ended by itself.".into()))
        };
        let work = async {
            let started = Instant::now();
            let (running, port, token) = loop {
                if let Some(running) = sdk::running().into_iter().find(on) {
                    match (running.port, running.token.clone()) {
                        (Some(port), Some(token)) => break (running, port, token),
                        _ if started.elapsed() > Duration::from_secs(5) => bail!(
                            "It was started somewhere else without a token, so its screen cannot be shown safely. Stop it and start it here."
                        ),
                        _ => {}
                    }
                }
                ensure!(
                    started.elapsed() < START,
                    "The emulator did not start in {} seconds.",
                    START.as_secs()
                );
                tokio::time::sleep(Duration::from_millis(250)).await;
            };
            let client = wire::Client::connect(port, &token).await?;
            let status = client.status().await?;
            {
                let mut now = live.now();
                // Not every device has it in its settings.
                now.size = status.size.unwrap_or(live.avd.size);
                now.client = Some(client.clone());
                now.adb = sdk.adb.map(|program| Adb {
                    program,
                    serial: running.serial.clone(),
                });
                if now.phase == Phase::Starting {
                    now.phase = Phase::Booting;
                }
            }
            self.touch();
            let watched = tokio::try_join!(
                self.watch_state(live, &client, running.pid),
                self.watch_screen(live, &client),
                self.watch_person(live, &client, inputs),
                self.watch_log(live),
                self.watch_turns(live),
            );
            if watched.is_err() {
                // The connection breaks a moment before it is known that the process is gone.
                tokio::time::sleep(Duration::from_secs(1)).await;
                ensure!(sdk::is_alive(running.pid), "The emulator ended by itself.");
            }
            watched.map(drop)
        };
        let result = tokio::select! {
            biased;
            error = ended => Err(error),
            result = work => result,
        };
        // Nobody could find one that never told about itself, or use it.
        if let Some(child) = &mut child
            && live.now().client.is_none()
        {
            let _ = child.kill().await;
        }
        result
    }

    async fn watch_state(&self, live: &Live, client: &wire::Client, pid: i32) -> Result<()> {
        let mut missed = 0;
        loop {
            for _ in 0..if live.now().phase == Phase::Ready {
                5
            } else {
                1
            } {
                tokio::time::sleep(Duration::from_secs(1)).await;
                ensure!(sdk::is_alive(pid), "The emulator ended by itself.");
            }
            match client.status().await {
                Ok(status) => {
                    missed = 0;
                    let mut now = live.now();
                    if status.booted && now.phase == Phase::Booting {
                        now.phase = Phase::Ready;
                        drop(now);
                        self.touch();
                    }
                }
                Err(error) => {
                    missed += 1;
                    if missed == 3 {
                        return Err(error.context("The emulator does not answer any more"));
                    }
                }
            }
        }
    }

    async fn watch_screen(&self, live: &Live, client: &wire::Client) -> Result<()> {
        let mut viewers = live.viewers.subscribe();
        loop {
            let size = viewers.borrow_and_update().values().copied().max();
            let Some(size) = size else {
                viewers.changed().await?;
                continue;
            };
            let mut pictures = tokio::select! {
                pictures = client.pictures(size) => pictures?,
                changed = viewers.changed() => {
                    changed?;
                    continue;
                }
            };
            loop {
                let frame = tokio::select! {
                    changed = viewers.changed() => {
                        changed?;
                        if viewers.borrow().values().copied().max() == Some(size) {
                            continue;
                        }
                        break;
                    }
                    frame = pictures.frame() => frame?.context("The emulator sends no picture any more.")?,
                };
                // It sends an empty one while nothing was drawn yet.
                let pixels = (frame.width as usize).checked_mul(frame.height as usize);
                let whole = pixels.and_then(|pixels| pixels.checked_mul(3));
                if whole == Some(frame.data.len()) && !frame.data.is_empty() {
                    let mut now = live.now();
                    now.frame = Some(Arc::new(frame));
                    now.frames += 1;
                    drop(now);
                    self.touch();
                }
            }
        }
    }

    async fn watch_person(
        &self,
        live: &Live,
        client: &wire::Client,
        mut inputs: mpsc::UnboundedReceiver<Input>,
    ) -> Result<()> {
        let mut finger = None;
        let mut next = None;
        loop {
            let input = match next.take() {
                Some(input) => input,
                None => inputs.recv().await.context("The tab is gone.")?,
            };
            let done = match input {
                Input::Touch { x, y, down } => {
                    if finger.is_none() {
                        if !down {
                            continue;
                        }
                        finger = Some(live.turn.clone().lock_owned().await);
                    }
                    let rotation = live.now().frame.as_ref().map_or(0, |frame| frame.rotation);
                    let done = live
                        .touch(client, PERSON, upright((x, y), rotation), down)
                        .await;
                    if !down {
                        finger = None;
                    }
                    done
                }
                typed => {
                    // Letters that came while the last ones were typed go together.
                    let mut all = vec![typed];
                    while let Ok(more) = inputs.try_recv() {
                        if matches!(more, Input::Touch { .. }) {
                            next = Some(more);
                            break;
                        }
                        all.push(more);
                    }
                    // A finger that is down has the turn already.
                    let _turn = match finger {
                        Some(_) => None,
                        None => Some(live.turn.clone().lock_owned().await),
                    };
                    keys::enter(live, client, all).await
                }
            };
            if let Err(error) = done {
                self.tell(error);
            }
        }
    }

    async fn watch_log(&self, live: &Live) -> Result<()> {
        let mut since = "500".to_owned();
        loop {
            let adb = live.now().adb.clone();
            if let Some(adb) = adb
                && let Err(error) = self.follow_log(live, &adb, &mut since).await
            {
                ::log::info!("the log of {}: {error:#}", live.avd.name);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    async fn follow_log(&self, live: &Live, adb: &Adb, since: &mut String) -> Result<()> {
        use tokio::io::{AsyncBufReadExt as _, BufReader};
        const NEW_APP: Duration = Duration::from_secs(5);
        let mut command = adb.command(&[
            "logcat",
            "-v",
            "threadtime",
            "-v",
            "uid",
            "-T",
            since.as_str(),
        ]);
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut lines = BufReader::new(child.stdout.take().context("no output")?).split(b'\n');
        let mut asked: Option<Instant> = None;
        while let Some(line) = lines.next_segment().await? {
            let Some(line) = log::parse(String::from_utf8_lossy(&line).trim_end()) else {
                continue;
            };
            *since = line.time.clone();
            let unknown = line
                .uid
                .is_some_and(|uid| uid >= log::FIRST_APP && !live.now().log.knows(uid));
            if unknown && asked.is_none_or(|at| at.elapsed() > NEW_APP) {
                asked = Some(Instant::now());
                if let Ok(apps) = log::apps(adb).await {
                    live.now().log.set_apps(apps);
                }
            }
            live.now().log.add(line);
            self.touch();
        }
        Ok(())
    }

    /// Tells the tab when an agent begins to wait or ends it.
    async fn watch_turns(&self, live: &Live) -> Result<()> {
        let mut changes = live.changed.subscribe();
        loop {
            changes.changed().await?;
            self.touch();
        }
    }
}

async fn end(avd: &str, ours: bool) -> Result<()> {
    let Some(running) = sdk::running().into_iter().find(|r| r.avd == avd) else {
        return Ok(());
    };
    let asked = match sdk::find().adb {
        Some(program) => {
            let adb = Adb {
                program,
                serial: running.serial,
            };
            adb.ask(&["emu", "kill"], 15).await.map(drop)
        }
        None => Err(anyhow::anyhow!("adb is missing in the Android SDK")),
    };
    // It may be too early for adb, but one of ours takes the signal too.
    #[cfg(unix)]
    if asked.is_err() && ours {
        unsafe { libc::kill(running.pid, libc::SIGTERM) };
    }
    if !ours {
        asked?;
    }
    let started = Instant::now();
    while sdk::is_alive(running.pid) {
        if started.elapsed() > STOP {
            ensure!(ours, "The emulator did not stop.");
            #[cfg(unix)]
            unsafe {
                libc::kill(running.pid, libc::SIGKILL)
            };
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_picture_leads_to_the_same_place() {
        for rotation in 0..4 {
            let area = [0.1, 0.2, 0.3, 0.1];
            let [x, y, width, height] = shown(area, rotation);
            let (x, y) = upright((x + width / 2., y + height / 2.), rotation);
            assert!(
                (x - 0.25).abs() < 1e-5 && (y - 0.25).abs() < 1e-5,
                "{rotation}: {x} {y}"
            );
        }
    }
}
