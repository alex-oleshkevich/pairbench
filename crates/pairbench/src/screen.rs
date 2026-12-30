use crate::terminal::{Out, Shown};
use anyhow::{Context as _, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use debil_core::android::{self, Frame, Phase};
use debil_core::browser::{self, Hub, Tab};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const PACE: Duration = Duration::from_millis(33);
const IDLE: Duration = Duration::from_secs(10 * 60);
const QUALITY: u8 = 80;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Room {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub mobile: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Browser { session: String, room: Room },
    Device { session: String, room: Room },
    Room(Room),
    Taken,
    Input(browser::Input),
    Tab(String),
    Open(String),
    Go(String),
    Step(i64),
    Reload,
    Close(String),
    Answer { accept: bool, text: Option<String> },
    Choose(Option<usize>),
    Give(Vec<PathBuf>),
    Pick { x: f64, y: f64 },
    Picture,
    Record,
    Start(String),
    Touch { x: f32, y: f32, down: bool },
    Key(String),
    Type(String),
    Rotate,
    Stop(String),
    Release,
    Log,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    About(Value),
    Frame {
        data: String,
        width: u32,
        height: u32,
    },
    Element(Value),
    Picture(String),
    Record(Value),
    Problem(String),
}

pub struct Screens {
    pub browser: Arc<Hub>,
    pub android: Arc<android::Hub>,
    viewers: Mutex<HashMap<u64, (String, UnboundedSender<Act>)>>,
    used: Mutex<HashMap<String, Instant>>,
}

#[derive(Clone)]
struct Say {
    viewer: u64,
    out: Out,
}

impl Say {
    fn view(&self, view: View) {
        let _ = self.out.send((self.viewer, Shown::View(view)));
    }

    fn done<T>(&self, result: Result<T>) -> Option<T> {
        result
            .map_err(|error| self.view(View::Problem(format!("{error:#}"))))
            .ok()
    }
}

impl Screens {
    pub fn new(browser: Arc<Hub>, android: Arc<android::Hub>) -> Self {
        Self {
            browser,
            android,
            viewers: Mutex::default(),
            used: Mutex::default(),
        }
    }

    pub fn hear(&self, viewer: u64, act: Act, out: Option<Out>) {
        let mut viewers = self
            .viewers
            .lock()
            .expect("nothing panics while it has this");
        let Some(out) = out else { return };
        let say = Say { viewer, out };
        match act {
            Act::Browser { session, room } => {
                let (tell, acts) = unbounded_channel();
                viewers.insert(viewer, (session.clone(), tell));
                tokio::spawn(browse(self.browser.clone(), session, room, acts, say));
            }
            Act::Device { session, room } => {
                let (tell, acts) = unbounded_channel();
                viewers.insert(viewer, (session.clone(), tell));
                tokio::spawn(hold(self.android.clone(), session, room, acts, say));
            }
            act => {
                if let Some((_, tell)) = viewers.get(&viewer) {
                    let _ = tell.send(act);
                }
            }
        }
    }

    pub fn leave(&self, viewer: u64) {
        let mut viewers = self
            .viewers
            .lock()
            .expect("nothing panics while it has this");
        viewers.remove(&viewer);
    }

    /// Closes the pages of sessions in which nobody looked at them or worked for a while.
    pub fn rest(&self, busy: &HashSet<String>) {
        let viewers = self
            .viewers
            .lock()
            .expect("nothing panics while it has this");
        let seen: HashSet<_> = viewers.values().map(|(session, _)| session).collect();
        let mut used = self.used.lock().expect("nothing panics while it has this");
        let open = self.browser.sessions();
        used.retain(|session, _| open.contains(session));
        for session in open {
            let last = used.entry(session.clone()).or_insert_with(Instant::now);
            if seen.contains(&session) || busy.contains(&session) {
                *last = Instant::now();
            } else if last.elapsed() > IDLE {
                let browser = self.browser.clone();
                tokio::spawn(async move { browser.close_session(&session).await });
            }
        }
    }

    pub fn leave_all(&self) {
        let mut viewers = self
            .viewers
            .lock()
            .expect("nothing panics while it has this");
        viewers.clear();
    }
}

fn about(tab: &Tab, errors: usize) -> Value {
    let pointer = tab
        .pointer
        .map(|p| json!({ "x": p.x, "y": p.y, "turn": p.turn }));
    json!({
        "id": tab.id, "url": tab.url, "title": tab.title, "loading": tab.loading,
        "size": tab.size, "mobile": tab.mobile, "busy": tab.busy, "agent": tab.agent,
        "crashed": tab.crashed, "dialog": tab.dialog, "choice": tab.choice,
        "files": tab.files.as_ref().map(|wish| wish.many), "pointer": pointer, "errors": errors,
    })
}

async fn browse(
    hub: Arc<Hub>,
    session: String,
    mut room: Room,
    mut acts: UnboundedReceiver<Act>,
    say: Say,
) {
    let mut changed = hub.watch();
    let (mut chosen, mut known) = (String::new(), Vec::<String>::new());
    let (mut told, mut seen) = (Value::Null, (String::new(), 0));
    let (mut free, mut last) = (true, Instant::now() - PACE);
    loop {
        changed.borrow_and_update();
        let tabs: Vec<Tab> = hub.tabs(&session);
        let new = tabs.iter().rfind(|tab| !known.contains(&tab.id));
        let there = tabs.iter().any(|tab| tab.id == chosen);
        let next = match new {
            Some(tab) => tab.id.clone(),
            None if there => chosen.clone(),
            None => tabs.last().map(|tab| tab.id.clone()).unwrap_or_default(),
        };
        known = tabs.iter().map(|tab| tab.id.clone()).collect();
        if next != chosen {
            chosen = next;
            fit(&hub, &chosen, room, &say);
        }
        let all = tabs.iter().map(|tab| about(tab, hub.errors(&tab.id)));
        let now = json!({
            "available": hub.available(), "tab": chosen, "tabs": all.collect::<Vec<_>>(),
        });
        if now != told {
            say.view(View::About(now.clone()));
            told = now;
        }
        let tab = tabs.iter().find(|tab| tab.id == chosen);
        let frame = tab.and_then(|tab| Some((tab, tab.frame.as_ref()?)));
        let frame = frame.filter(|(tab, _)| free && seen != (tab.id.clone(), tab.frames));
        let wait = PACE.saturating_sub(last.elapsed());
        if let Some((tab, frame)) = frame.filter(|_| wait.is_zero()) {
            say.view(View::Frame {
                data: STANDARD.encode(&**frame),
                width: tab.size.0,
                height: tab.size.1,
            });
            seen = (tab.id.clone(), tab.frames);
            (free, last) = (false, Instant::now());
        }
        let later = frame.is_some() && !wait.is_zero();
        let act = tokio::select! {
            act = acts.recv() => act,
            Ok(()) = changed.changed() => continue,
            () = tokio::time::sleep(wait), if later => continue,
        };
        match act {
            None => return,
            Some(Act::Taken) => free = true,
            Some(Act::Tab(id)) => {
                chosen = id;
                fit(&hub, &chosen, room, &say);
            }
            Some(Act::Room(new)) => {
                room = new;
                fit(&hub, &chosen, room, &say);
            }
            Some(Act::Input(input)) => hub.input(&chosen, input),
            // A page can take long, and the person may want to stop it meanwhile.
            Some(act) => {
                let (hub, session, tab, say) =
                    (hub.clone(), session.clone(), chosen.clone(), say.clone());
                tokio::spawn(async move {
                    say.done(browser_act(&hub, &session, &tab, act, &say).await);
                });
            }
        }
    }
}

fn fit(hub: &Arc<Hub>, tab: &str, room: Room, say: &Say) {
    let (hub, tab, say) = (hub.clone(), tab.to_owned(), say.clone());
    if tab.is_empty() {
        return;
    }
    tokio::spawn(async move {
        let size = (room.width.clamp(200, 2560), room.height.clamp(200, 2560));
        let shown = async {
            hub.show(&tab).await?;
            hub.resize(&tab, size, room.scale.clamp(1., 3.), room.mobile)
                .await
        };
        say.done(shown.await);
    });
}

async fn browser_act(hub: &Arc<Hub>, session: &str, tab: &str, act: Act, say: &Say) -> Result<()> {
    match act {
        Act::Open(url) => drop(hub.open(session, &url).await?),
        Act::Go(url) if hub.tab(tab).is_none() => drop(hub.open(session, &url).await?),
        Act::Go(url) => hub.navigate(tab, &url).await?,
        Act::Step(step) => hub.history(tab, step).await?,
        Act::Reload => hub.reload(tab).await?,
        Act::Release => hub.stop(tab).await?,
        Act::Close(tab) => hub.close(&tab).await?,
        Act::Answer { accept, text } => hub.answer(tab, accept, text.as_deref()).await?,
        Act::Choose(index) => {
            let choice = hub.tab(tab).and_then(|tab| tab.choice);
            let choice = choice.context("The list is closed.")?;
            hub.choose(tab, &choice, index).await?;
        }
        Act::Give(files) => {
            let wish = hub.tab(tab).and_then(|tab| tab.files);
            let wish = wish.context("The page does not wait for files any more.")?;
            hub.give(tab, &wish, &files).await?;
        }
        Act::Pick { x, y } => {
            let found = hub.element_at(tab, x, y).await?;
            say.view(View::Element(json!(found)));
        }
        Act::Picture => {
            let picture = hub.picture(tab, None).await?;
            say.view(View::Picture(STANDARD.encode(picture)));
        }
        Act::Record => {
            let record = hub.recorded(tab);
            say.view(View::Record(
                json!({ "lines": record.lines, "loads": record.loads }),
            ));
        }
        _ => {}
    }
    Ok(())
}

fn jpeg(frame: &Frame) -> Result<String> {
    let mut data = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, QUALITY).encode(
        &frame.data,
        frame.width,
        frame.height,
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(STANDARD.encode(data))
}

async fn hold(
    hub: Arc<android::Hub>,
    session: String,
    mut room: Room,
    mut acts: UnboundedReceiver<Act>,
    say: Say,
) {
    let mut changed = hub.watch();
    let (mut told, mut seen) = (Value::Null, 0);
    let (mut free, mut last) = (true, Instant::now() - PACE);
    hub.look();
    // An emulator keeps the picture only as long as somebody looks, and the core counts from 2.
    let viewer = say.viewer + 1000;
    loop {
        changed.borrow_and_update();
        let screen = hub.screen(&session);
        let overview = hub.overview();
        let devices = overview.iter().flat_map(|all| &all.devices);
        let devices = devices.map(
            |d| json!({ "id": d.avd.id, "name": d.avd.name, "version": d.avd.version, "on": d.on }),
        );
        let now = json!({
            "available": hub.available(),
            "obstacle": overview.as_ref().and_then(|all| all.obstacle.clone()),
            "devices": devices.collect::<Vec<_>>(),
            "screen": screen.as_ref().map(|screen| json!({
                "id": screen.avd.id, "name": screen.avd.name, "size": screen.avd.size,
                "phase": match &screen.phase {
                    Phase::Starting => "starting",
                    Phase::Booting => "booting",
                    Phase::Ready => "ready",
                    Phase::Stopping => "stopping",
                    Phase::Failed(_) => "failed",
                },
                "error": match &screen.phase { Phase::Failed(why) => Some(why), _ => None },
                "waiting": screen.waiting,
                "mark": screen.mark.as_ref().map(|m| json!({ "area": m.area, "name": m.name })),
                "crashes": hub.crashes(&session).len(),
            })),
        });
        if now != told {
            say.view(View::About(now.clone()));
            told = now;
        }
        if screen.is_some() {
            let size = |side: u32| (side as f32 * room.scale) as u32;
            hub.view(
                &session,
                viewer,
                Some((size(room.width), size(room.height))),
            );
        }
        let frame = screen.as_ref().filter(|s| free && s.frames != seen);
        let frame = frame.and_then(|s| Some((s.frame.clone()?, s.frames)));
        let wait = PACE.saturating_sub(last.elapsed());
        let later = frame.is_some() && !wait.is_zero();
        if let Some((frame, number)) = frame.filter(|_| wait.is_zero()) {
            let (width, height) = (frame.width, frame.height);
            let data = tokio::task::spawn_blocking(move || jpeg(&frame)).await;
            if let Some(data) = data.ok().and_then(|data| say.done(data)) {
                say.view(View::Frame {
                    data,
                    width,
                    height,
                });
                free = false;
            }
            (seen, last) = (number, Instant::now());
        }
        let act = tokio::select! {
            act = acts.recv() => act,
            Ok(()) = changed.changed() => continue,
            () = tokio::time::sleep(wait), if later => continue,
        };
        let input = |input| hub.input(&session, input);
        match act {
            None => break,
            Some(Act::Taken) => free = true,
            Some(Act::Room(new)) => room = new,
            Some(Act::Start(id)) => {
                let devices = overview.into_iter().flat_map(|all| all.devices);
                if let Some(device) = devices.into_iter().find(|d| d.avd.id == id) {
                    hub.open(&session, device.avd);
                }
            }
            Some(Act::Touch { x, y, down }) => input(android::Input::Touch { x, y, down }),
            Some(Act::Key(name)) => {
                if let Some(key) = say.done(android::keys::known(&name)) {
                    input(android::Input::Key(key));
                }
            }
            Some(Act::Type(text)) => input(android::Input::Text(text)),
            Some(Act::Rotate) => hub.rotate(&session),
            Some(Act::Stop(id)) => hub.stop(&id),
            Some(Act::Release) => hub.give_back(&session),
            Some(Act::Log) => {
                let lines = hub.log(&session).into_iter();
                let lines: Vec<String> = lines.map(|line| line.text.clone()).collect();
                let crashes = hub.crashes(&session).len();
                say.view(View::Record(json!({ "lines": lines, "crashes": crashes })));
            }
            Some(_) => {}
        }
    }
    hub.let_go(&session);
    hub.view(&session, viewer, None);
}
