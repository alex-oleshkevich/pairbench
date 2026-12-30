use crate::api::Api;
use crate::composer;
use crate::feed::handed;
use debil_core::event::{Item, Level, ModelInfo, Prompt};
use debil_core::server::{Ask, Do, News, Own};
use debil_core::session::{Head, When};
use gpui_kit::*;
use pairbench::client::{self, Heard, Wish};
use pairbench::feed::Copy;
use pairbench::host::artifacts::Artifact;
use pairbench::look::Query;
use pairbench::wire::{Answer, Row, State, ToClient, What, WorkerInfo};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Reviews,
    Issues,
    Docs,
    Flows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Files,
    Terminal,
    Browser,
    Device,
    Pull,
    Side,
}

/// Something one part of the window asks of another.
#[derive(Clone)]
pub enum Want {
    Tab(Tab),
    Screen(Option<Screen>),
    Place(String, PathBuf),
    /// A page of the settings by its name in `settings::PAGES`, or none.
    Settings(Option<&'static str>),
    Palette,
    /// Shows a file of the open session.
    File {
        path: PathBuf,
        line: Option<usize>,
    },
    /// Adds text to the message box of the open session.
    Insert(String),
    Rewrite {
        session: String,
        item: String,
        files: bool,
        prompt: Prompt,
    },
    /// Attaches a PNG to the message of the open session.
    Picture(Vec<u8>),
    Attach,
    SendNow,
    /// Scrolls to a message of a session.
    Item {
        session: String,
        item: String,
    },
}

#[derive(Clone)]
pub enum Told {
    /// Sessions, workers or the link to the host.
    List,
    Opened,
    Head(String),
    Artifacts,
    Items {
        session: String,
        changed: Vec<usize>,
        all: bool,
    },
    Want(Want),
    /// A message that was not sent is in the draft of its session again.
    Back(String),
    Problem(SharedString),
}

enum Offered {
    Asked,
    Failed,
    Here(Vec<ModelInfo>),
}

/// What the host says, for all parts of the window.
pub struct Hub {
    pub online: bool,
    pub version: String,
    /// Whether the person looks at the window.
    pub active: bool,
    /// The host does not know this device any more.
    pub refused: Option<String>,
    pub rows: BTreeMap<String, Row>,
    pub workers: BTreeMap<String, WorkerInfo>,
    pub current: Option<String>,
    /// The side chat that is open next to the session.
    pub beside: Option<String>,
    pub api: Api,
    /// Of the open session, or none as long as nothing is known.
    artifacts: Option<Vec<Artifact>>,
    artifacts_asked: u64,
    copies: HashMap<String, Copy>,
    /// What the agents of the workers offer, by worker and agent.
    offered: HashMap<(String, String), Offered>,
    sending: BTreeMap<String, (String, Prompt)>,
    asked: HashMap<String, oneshot::Sender<Answer>>,
    unanswered: HashMap<String, (String, Prompt)>,
    /// Texts this window has sent, for those that come back unsent.
    mine: HashSet<String>,
    wishes: UnboundedSender<Wish>,
}

impl EventEmitter<Told> for Hub {}

impl Hub {
    pub fn new(api: Api, token: String, cx: &mut Context<Self>) -> Self {
        let (wishes, mut heard) = client::connect(&api.websocket(), token);
        cx.spawn(async move |this, cx| {
            while let Some(first) = heard.recv().await {
                let mut all = vec![first];
                while let Ok(next) = heard.try_recv() {
                    all.push(next);
                }
                let told = this.update(cx, |this, cx| {
                    all.into_iter().for_each(|heard| this.hear(heard, cx));
                    cx.notify();
                });
                if told.is_err() {
                    return;
                }
            }
        })
        .detach();
        Self {
            online: false,
            version: String::new(),
            active: true,
            refused: None,
            rows: BTreeMap::new(),
            workers: BTreeMap::new(),
            current: None,
            beside: None,
            api,
            artifacts: None,
            artifacts_asked: 0,
            copies: HashMap::new(),
            offered: HashMap::new(),
            sending: BTreeMap::new(),
            asked: HashMap::new(),
            unanswered: HashMap::new(),
            mine: HashSet::new(),
            wishes,
        }
    }

    fn hear(&mut self, heard: Heard, cx: &mut Context<Self>) {
        let message = match heard {
            Heard::Online(online) => {
                self.online = online;
                if online {
                    self.load_artifacts(cx);
                }
                return cx.emit(Told::List);
            }
            Heard::Message(message) => message,
        };
        match message {
            ToClient::List {
                sessions,
                workers,
                version,
            } => {
                self.version = version;
                self.workers = workers;
                let rows = sessions.into_iter();
                self.rows = rows.map(|row| (row.id.clone(), row)).collect();
                cx.emit(Told::List);
            }
            ToClient::Worker(worker) => {
                if !worker.online {
                    self.offered.retain(|(name, _), _| *name != worker.name);
                }
                self.workers.insert(worker.name.clone(), worker);
                cx.emit(Told::List);
            }
            ToClient::NoWorker(name) => {
                self.workers.remove(&name);
                cx.emit(Told::List);
            }
            ToClient::Row(row) => {
                let seen = [&self.current, &self.beside].map(|id| id.as_ref() == Some(&row.id));
                if row.unread && self.active && seen.contains(&true) {
                    let id = row.id.clone();
                    self.rows.insert(id.clone(), row);
                    self.tell(&id, Do::Unread(false), cx);
                    return cx.emit(Told::List);
                }
                self.rows.insert(row.id.clone(), row);
                cx.emit(Told::List);
            }
            ToClient::Gone(id) => {
                self.rows.remove(&id);
                self.copies.remove(&id);
                if self.current.as_ref() == Some(&id) {
                    self.open(None, cx);
                }
                if self.beside.as_ref() == Some(&id) {
                    self.open_beside(None, cx);
                }
                cx.emit(Told::List);
            }
            ToClient::Step(step) => {
                let session = step.update.session.clone();
                let changed: Vec<usize> = step.update.items.iter().map(|(at, _)| *at).collect();
                let (all, head) = (step.update.all, step.update.head.is_some());
                let copy = self.copies.entry(session.clone());
                let copy = copy.or_insert_with(|| Copy::new("desktop"));
                let works = |copy: &Copy| copy.head.as_ref().is_some_and(|head| head.meta.in_turn);
                let worked = works(copy);
                copy.apply(step.update);
                let gives = |at: &usize| {
                    let item = copy.items.get(*at);
                    item.is_some_and(|(item, _)| handed(item).is_some())
                };
                let new = changed.iter().any(gives) || worked && !works(copy);
                if new && self.current.as_ref() == Some(&session) {
                    self.load_artifacts(cx);
                }
                if head {
                    cx.emit(Told::Head(session.clone()));
                }
                cx.emit(Told::Items {
                    session,
                    changed,
                    all,
                });
            }
            ToClient::Accepted(id) => {
                let session = self.sending.get(&id).map(|(session, _)| session.clone());
                if let Some(session) = session {
                    if self.worker_of(&session).is_some_and(|worker| worker.online) {
                        self.sending.remove(&id);
                    }
                    cx.emit(Told::Head(session));
                }
            }
            ToClient::Done { id, answer } => {
                self.sending.remove(&id);
                if let Some((session, prompt)) = self.unanswered.remove(&id)
                    && answer.is_err()
                {
                    self.give_back(session, prompt, cx);
                }
                if let Some(asked) = self.asked.remove(&id) {
                    let _ = asked.send(answer.map_err(|why| crate::ui::said(&why)));
                }
            }
            ToClient::Refused(why) => {
                self.refused = Some(why);
                cx.emit(Told::List);
            }
            ToClient::News {
                news: News::Message(Level::Error | Level::Warning, text),
                ..
            } => self.problem(crate::ui::said(&text), cx),
            ToClient::News {
                news: News::Unsent(session, prompt),
                ..
            } => self.give_back(session, prompt, cx),
            ToClient::News { .. } | ToClient::Beat => {}
        }
    }

    /// Every window hears of it, only the one that sent it takes it back.
    fn give_back(&mut self, session: String, prompt: Prompt, cx: &mut Context<Self>) {
        if self.mine.remove(&prompt.text) {
            composer::give_back(&session, &prompt, cx);
            cx.emit(Told::Back(session));
        }
    }

    pub fn offered(&self, worker: &str, agent: &str) -> &[ModelInfo] {
        let key = (worker.to_owned(), agent.to_owned());
        match self.offered.get(&key) {
            Some(Offered::Here(models)) => models,
            _ => &[],
        }
    }

    pub fn failed_offered(&self, worker: &str, agent: &str) -> bool {
        let key = (worker.to_owned(), agent.to_owned());
        matches!(self.offered.get(&key), Some(Offered::Failed))
    }

    /// Called as a menu of models opens: asks again after a failure, and tells if it still waits.
    pub fn reopen_offered(&mut self, worker: &str, agent: &str, cx: &mut Context<Self>) -> bool {
        let key = (worker.to_owned(), agent.to_owned());
        if matches!(self.offered.get(&key), Some(Offered::Failed)) {
            self.offered.remove(&key);
            self.ask_offered(worker, agent, cx);
        }
        matches!(self.offered.get(&key), Some(Offered::Asked))
    }

    /// Asked once; a worker that comes back is asked again.
    pub fn ask_offered(&mut self, worker: &str, agent: &str, cx: &mut Context<Self>) {
        let key = (worker.to_owned(), agent.to_owned());
        let online = self.workers.get(worker).is_some_and(|w| w.online);
        if !online || self.offered.contains_key(&key) {
            return;
        }
        self.offered.insert(key.clone(), Offered::Asked);
        let query = Query::Models(agent.into());
        let work = self.api.worker::<Vec<ModelInfo>>(worker, query);
        when_done(work, cx, move |this, models, cx| {
            let offered = match models {
                Ok(models) => Offered::Here(models),
                Err(error) => {
                    log::info!("no models: {error:#}");
                    Offered::Failed
                }
            };
            this.offered.insert(key, offered);
            cx.emit(Told::List);
        });
    }

    pub fn row(&self) -> Option<&Row> {
        self.rows.get(self.current.as_ref()?)
    }

    pub fn worker_of(&self, session: &str) -> Option<&WorkerInfo> {
        self.workers.get(&self.rows.get(session)?.worker)
    }

    pub fn head(&self, session: &str) -> Option<&Head> {
        self.copies.get(session)?.head.as_deref()
    }

    pub fn items(&self, session: &str) -> &[(Item, u64)] {
        self.copies.get(session).map_or(&[], |copy| &copy.items)
    }

    pub fn is_loaded(&self, session: &str) -> bool {
        self.copies.contains_key(session)
    }

    /// None as long as nothing is known.
    pub fn artifacts(&self, session: &str) -> Option<&[Artifact]> {
        let own = self.artifacts.as_deref();
        own.filter(|_| self.current.as_deref() == Some(session))
    }

    fn load_artifacts(&mut self, cx: &mut Context<Self>) {
        self.artifacts_asked += 1;
        let Some(session) = self.current.clone() else {
            return;
        };
        let mine = self.artifacts_asked;
        let what = serde_json::json!({ "artifacts": session });
        let work = self.api.host::<Vec<Artifact>, _>(what);
        when_done(work, cx, move |this, all, cx| match all {
            Ok(all) if mine == this.artifacts_asked => {
                this.artifacts = Some(all);
                cx.emit(Told::Artifacts);
            }
            Ok(_) => {}
            // An older host has none.
            Err(error) => log::info!("no artifacts: {error:#}"),
        });
    }

    /// Messages the host has not taken yet.
    pub fn sending(&self, session: &str) -> impl Iterator<Item = &Prompt> {
        let own = self.sending.values().filter(move |(to, _)| to == session);
        own.map(|(_, prompt)| prompt)
    }

    /// The sessions that wait for the person.
    pub fn waiting(&self) -> Vec<&Row> {
        let waits = |row: &&Row| row.state == State::Waiting;
        self.rows.values().filter(waits).collect()
    }

    pub fn open(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if self.current != id {
            (self.beside, self.artifacts) = (None, None);
        }
        self.current = id;
        self.watch();
        self.load_artifacts(cx);
        self.look(self.current.clone(), cx);
        cx.emit(Told::Opened);
        cx.notify();
    }

    pub fn open_beside(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.beside = id;
        self.watch();
        self.look(self.beside.clone(), cx);
        cx.emit(Told::Opened);
        if self.beside.is_some() {
            cx.emit(Told::Want(Want::Tab(Tab::Side)));
        }
        cx.notify();
    }

    fn look(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if let Some(id) = id
            && self.rows.get(&id).is_some_and(|row| row.unread)
        {
            self.tell(&id, Do::Unread(false), cx);
        }
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if active {
            self.look(self.current.clone(), cx);
            self.look(self.beside.clone(), cx);
        }
    }

    fn watch(&self) {
        let both = [&self.current, &self.beside];
        let both = both.into_iter().flatten().cloned().collect();
        let _ = self.wishes.send(Wish::Watch(both));
    }

    pub fn want(&mut self, want: Want, cx: &mut Context<Self>) {
        cx.emit(Told::Want(want));
    }

    pub fn problem(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        cx.emit(Told::Problem(text.into()));
    }

    /// Asks a worker for something. It is sent again after a lost link, and done once.
    pub fn ask(&mut self, worker: &str, what: What) -> oneshot::Receiver<Answer> {
        let id = uuid::Uuid::new_v4().to_string();
        match &what {
            What::Ask(Ask::To(session, Do::Submit { prompt, .. })) => {
                let message = (session.clone(), prompt.clone());
                self.sending.insert(id.clone(), message.clone());
                self.unanswered.insert(id.clone(), message);
                self.mine.insert(prompt.text.clone());
            }
            What::Ask(Ask::Create(_, prompt)) => {
                self.mine.insert(prompt.text.clone());
            }
            _ => {}
        }
        let (done, answer) = oneshot::channel();
        self.asked.insert(id.clone(), done);
        let worker = worker.to_owned();
        let _ = self.wishes.send(Wish::Do { id, worker, what });
        answer
    }

    /// The same, but only a failure is told.
    pub fn order(&mut self, worker: &str, what: What, cx: &mut Context<Self>) {
        self.then(worker, what, |_, _, _| {}, cx);
    }

    /// `done` gets the answer if there is one, and otherwise the problem is shown.
    pub fn then(
        &mut self,
        worker: &str,
        what: What,
        done: impl FnOnce(&mut Self, String, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let answer = self.ask(worker, what);
        cx.spawn(async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            let _ = this.update(cx, |this, cx| match answer {
                Ok(answer) => done(this, answer, cx),
                Err(problem) => this.problem(problem, cx),
            });
        })
        .detach();
    }

    pub fn tell(&mut self, session: &str, what: Do, cx: &mut Context<Self>) {
        let Some(worker) = self.rows.get(session).map(|row| row.worker.clone()) else {
            return;
        };
        self.order(&worker, What::Ask(Ask::To(session.into(), what)), cx);
    }

    pub fn tell_own(&mut self, session: &str, what: Own, cx: &mut Context<Self>) {
        let Some(worker) = self.rows.get(session).map(|row| row.worker.clone()) else {
            return;
        };
        self.order(&worker, What::Own(what), cx);
    }

    /// Makes a session out of another one and opens it, or puts it next to the open one.
    pub fn copy_of(&mut self, session: &str, what: Do, cx: &mut Context<Self>) {
        let Some(worker) = self.rows.get(session).map(|row| row.worker.clone()) else {
            return;
        };
        let beside = what == Do::SideChat;
        let what = What::Ask(Ask::To(session.into(), what));
        let open = move |this: &mut Self, id, cx: &mut Context<Self>| {
            if beside {
                this.open_beside(Some(id), cx);
            } else {
                this.open(Some(id), cx);
            }
        };
        self.then(&worker, what, open, cx);
    }

    pub fn submit(&mut self, session: &str, prompt: Prompt, when: When, cx: &mut Context<Self>) {
        let what = Do::Submit {
            prompt,
            when,
            terminal: None,
        };
        self.tell(session, what, cx);
        cx.emit(Told::Head(session.into()));
    }

    /// For `--measure`.
    pub fn invent(&mut self, session: &str, items: Vec<Item>) {
        let mut copy = Copy::new("measure");
        copy.items = items.into_iter().map(|item| (item, 1)).collect();
        self.copies.insert(session.into(), copy);
        self.current = Some(session.into());
    }

    pub fn change(&mut self, session: &str, at: usize, change: impl FnOnce(&mut Item)) {
        let copy = self.copies.get_mut(session);
        if let Some((item, _)) = copy.and_then(|copy| copy.items.get_mut(at)) {
            change(item);
        }
    }
}

/// Waits for an answer in the background, then changes the view with it.
pub fn when_done<V: 'static, T: 'static>(
    work: impl Future<Output = T> + 'static,
    cx: &mut Context<V>,
    then: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) {
    cx.spawn(async move |this, cx| {
        let done = work.await;
        let _ = this.update(cx, |this, cx| {
            then(this, done, cx);
            cx.notify();
        });
    })
    .detach();
}
