//! Owns the sessions and everything their agents do. A window only asks for things and shows
//! a copy, so it cannot tell whether this runs in the same process or on another computer.
//!
//! What goes to and fro is plain data. It can be sent as lines of JSON.

mod files;
mod places;
mod sessions;
mod turns;

pub use sessions::{Sessions, slug_of};
pub use turns::{plans, wants_long_plan};

use crate::automation::Automation;
use crate::config::Agent;
use crate::doings::{Doing, Doings};
use crate::event::{Answer, Level, Mode, ModelInfo, Prompt, Request};
use crate::rules::RuleStore;
use crate::runtime::Runtime;
use crate::session::{Remember, Session, Switch, Update, When, workspace_name};
use crate::store::{
    Arena, Checkpoint, SessionMeta, Space, Spans, Store, Team, Tuning, WorktreeInfo, now,
    read_or_keep, write_json,
};
use crate::undo::Undo;
use crate::{diff, git, host, pull};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, spawn_blocking, spawn_local};

/// How often it looks for automations that are due and agents that rest.
const TICK: Duration = Duration::from_secs(20);
/// Seconds after which an agent without work is ended.
const IDLE: u64 = 2 * 60 * 60;
/// How long the app waits for everything to be saved when it quits.
const SAVE: Duration = Duration::from_secs(3);

/// What a person has set up that counts for all sessions.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub agents: Vec<Agent>,
    /// By agent. They are never written to a disk.
    pub keys: HashMap<String, String>,
    pub spend_limit: Option<f64>,
    /// Agents hear what the person does in the editor and the terminal.
    pub tell_edits: bool,
    /// How many sessions may work at once. The others wait, and 0 is as many as there are.
    #[serde(default)]
    pub most: usize,
}

/// Where a new session works.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    #[default]
    Local,
    NewWorktree,
    Worktree(git::Worktree),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewSession {
    pub dir: PathBuf,
    /// Other folders to work in as well.
    pub extra: Vec<PathBuf>,
    pub agent: String,
    pub mode: Mode,
    pub model: Option<String>,
    pub team: Team,
    pub tuning: Tuning,
    pub place: Place,
    /// The session the new one belongs to.
    pub parent: Option<String>,
    pub arena: Option<Arena>,
    /// What the terminal shows, if the message is about it.
    pub terminal: Option<String>,
}

/// What a session changed that nobody has looked at yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tally {
    pub files: usize,
    pub added: usize,
    pub removed: usize,
    /// Some could not be read. The Changes tab says why.
    pub failed: bool,
}

/// What to count as looked at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Taken {
    Part(diff::Part),
    /// Some files as they are in a tree.
    Files(String, Vec<String>),
}

/// What goes back to how it was.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Back {
    /// An agent's changes to some files, as they were shown.
    Files {
        dir: PathBuf,
        base: Option<String>,
        others: Vec<(String, Option<String>)>,
        shown: String,
        paths: Vec<String>,
    },
    Part(PathBuf, diff::Part),
    /// Everything in some folders to how it was at a tree.
    Folders(Vec<(PathBuf, String)>),
    /// What was put back before.
    Undo(Vec<(PathBuf, Undo)>),
}

/// A message in the queue. It may have moved since the person saw it, so its text counts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Queued {
    pub at: usize,
    pub text: String,
}

/// File, line and what is wrong there.
pub type Problem = (PathBuf, u32, String);

/// What a person wants from one session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Do {
    /// Somebody looks at it, so its transcript is needed. Answers once that is there.
    Open,
    Submit {
        prompt: Prompt,
        when: When,
        /// What the terminal shows, if the message is about it.
        terminal: Option<String>,
    },
    Answer {
        request: String,
        answer: Answer,
        remember: Remember,
    },
    Stop,
    /// Also what goes on beside the turn.
    StopAll,
    StopTask(String),
    MoveTask(String),
    SendNow(Queued),
    /// A message is in the message box, or none any more.
    Edit(Option<Queued>),
    Unqueue(Queued),
    ResumeQueue,
    Limit(Option<f64>),
    Implement,
    DropGoal,
    Mode(Mode),
    AgentMode(String),
    AgentOption(String, String),
    Server(String, bool),
    Models {
        model: Option<String>,
        team: Team,
        tuning: Tuning,
    },
    Tuning(Tuning),
    Rename(String),
    /// Of the list of sessions.
    Folder(Option<String>),
    Unread(bool),
    Done(bool),
    Pull(Option<pull::Badge>),
    /// Messages go to all that compete.
    Together(bool),
    /// It is an ordinary session from now on.
    LeaveArena,
    /// The ones it competes with are done.
    Keep,
    AddFolder(PathBuf),
    DropFolder(PathBuf),
    Count,
    /// Everything as it is now was looked at.
    Accept,
    /// A folder was looked at as it is in this tree.
    AcceptShown(PathBuf, String),
    AcceptSome(PathBuf, Taken),
    Checkpoint(String),
    ForgetCheckpoint(Checkpoint),
    /// Stops the agent, then puts these folders back.
    Revert(Vec<(PathBuf, String)>),
    PutBack(Back),
    /// With another model, if one is given.
    Review(Option<String>),
    /// New errors in its folders. Answers with an empty text if there is nothing to tell.
    Problems(Vec<Problem>),
    /// These answer with the id of the new session.
    Duplicate,
    SideChat,
    Delete,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    Setup(Setup),
    /// The sessions on screen.
    Looking(HashSet<String>),
    To(String, Do),
    /// Answers with the id of the session.
    Create(Box<NewSession>, Prompt),
    /// The settings of an agent have changed.
    Renew(String),
    /// Agents learn their tools when they start, which these do again with the next message.
    CloseIdle,
    /// Sessions with these agents, unless they work right now, start anew with the next message.
    Restart(Vec<String>),
    /// Hooks and servers of the folder stay off from now on.
    Distrust(PathBuf),
    /// Removes a worktree. What is not committed is committed first with this message, if there
    /// is one. The last one says whether the person is in it and wants to go to where it came from.
    TakeWorktree(WorktreeInfo, Option<String>, bool),
    Automation(Automation),
    DropAutomation(String),
    RunAutomation(String),
    AddSpace(PathBuf),
    RenameSpace(String, String),
    FoldSpace(String, bool),
    DropSpace(String),
    Did(Doing),
    /// A file was written by the person.
    Wrote(PathBuf),
    Quit,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Own {
    Switch {
        session: String,
        to: Switch,
    },
    Rewind {
        session: String,
        item: String,
        files: bool,
    },
    Import {
        session: String,
        file: PathBuf,
    },
    Raise {
        session: String,
        request: Request,
    },
    Lower {
        session: String,
        request: String,
    },
    Adopt {
        meta: Box<SessionMeta>,
        items: Vec<crate::event::Item>,
    },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum Order {
    Ask(Ask),
    Own(Own),
}

/// Something a person may want to know about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum News {
    Message(Level, String),
    /// A turn begins now.
    Began(String),
    /// A turn is over, and nothing comes after it.
    Ended(String),
    /// A turn ended or a question came up.
    Attention(String),
    /// The person has stopped the agent of this session.
    Halted(String),
    /// The agent did nothing with the first message.
    Refused(String, Prompt),
    /// This could not be sent.
    Unsent(String, Prompt),
    /// It works in other folders now.
    Folders(String),
    /// The person wants to be here now.
    Visit(PathBuf),
    /// What was put back, and how that can be undone. The last one says that this was an undo.
    PutBack(String, Level, String, Vec<(PathBuf, Undo)>, bool),
    /// An agent said what models it has, in this folder.
    Models(String, PathBuf, Vec<ModelInfo>),
}

/// What is there when a window comes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Start {
    pub sessions: Vec<Update>,
    pub spaces: Vec<Space>,
    pub automations: Vec<Automation>,
    /// Folders of sessions that could not be read.
    pub lost: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Told {
    /// The first one.
    Start(Start),
    /// `quiet` if only the conversation goes on. One that is not known yet is new.
    Session {
        update: Box<Update>,
        quiet: bool,
    },
    Gone(String),
    Spaces(Vec<Space>),
    Automations(Vec<Automation>),
    Tally {
        session: String,
        tally: Tally,
        /// Folder, path, lines added and removed.
        files: Vec<(PathBuf, String, usize, usize)>,
        branch: Option<String>,
    },
    News(News),
    /// What came of the request with this number.
    Answer(u64, Result<String, String>),
}

/// The folders of a session, each with the tree its changes count from and the agent's turns.
pub fn unseen(meta: &SessionMeta) -> Vec<(Option<String>, Option<Spans>, PathBuf)> {
    (meta.folders().into_iter())
        .map(|dir| {
            let base = meta.unseen_base(&dir);
            (base.clone(), meta.own(&dir, base.as_ref()), dir)
        })
        .collect()
}

// ---- The side of the window ----

/// The way to a server.
pub struct Client {
    asks: UnboundedSender<(u64, Order)>,
    next: Cell<u64>,
    waiting: RefCell<HashMap<u64, oneshot::Sender<Result<String, String>>>>,
    saved: std::sync::mpsc::Receiver<()>,
}

impl Client {
    /// Starts a server in this process. With `lines` everything is sent as it would be to
    /// another computer, which shows what would not arrive there.
    pub fn here(parts: Parts, lines: bool) -> (Self, UnboundedReceiver<Told>) {
        let (asks, heard) = unbounded_channel();
        let (say, told) = unbounded_channel();
        let (done, saved) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("server".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("tokio runtime");
                let local = tokio::task::LocalSet::new();
                local.block_on(&runtime, async move {
                    match lines {
                        true => run(parts, through_json(heard), as_json(say)).await,
                        false => run(parts, heard, say).await,
                    }
                });
                // Something slow, such as git on a lost disk, does not hold up the end.
                drop(local);
                runtime.shutdown_background();
                let _ = done.send(());
            })
            .expect("server thread");
        let client = Self {
            asks,
            next: Cell::new(1),
            waiting: RefCell::default(),
            saved,
        };
        (client, told)
    }

    pub fn tell(&self, ask: Ask) {
        let _ = self.asks.send((0, Order::Ask(ask)));
    }

    pub fn own(&self, own: Own) {
        let _ = self.asks.send((0, Order::Own(own)));
    }

    /// The answer comes after everything that led to it.
    pub fn ask(&self, ask: Ask) -> oneshot::Receiver<Result<String, String>> {
        self.order(Order::Ask(ask))
    }

    /// Only a rewind has an answer.
    pub fn ask_own(&self, own: Own) -> oneshot::Receiver<Result<String, String>> {
        self.order(Order::Own(own))
    }

    fn order(&self, order: Order) -> oneshot::Receiver<Result<String, String>> {
        let (tx, rx) = oneshot::channel();
        let number = self.next.replace(self.next.get() + 1);
        self.waiting.borrow_mut().insert(number, tx);
        let _ = self.asks.send((number, order));
        rx
    }

    pub fn settle(&self, number: u64, answer: Result<String, String>) {
        if let Some(waiting) = self.waiting.borrow_mut().remove(&number) {
            let _ = waiting.send(answer);
        }
    }

    /// Returns once everything is saved, or after a few seconds.
    pub fn quit(&self) {
        self.tell(Ask::Quit);
        let _ = self.saved.recv_timeout(SAVE);
    }
}

fn turned<T: Serialize + DeserializeOwned>(message: T) -> Option<T> {
    let line = serde_json::to_string(&message).and_then(|line| serde_json::from_str(&line));
    line.map_err(|error| log::error!("a message was lost: {error}"))
        .ok()
}

fn through_json<T>(mut from: UnboundedReceiver<T>) -> UnboundedReceiver<T>
where
    T: Serialize + DeserializeOwned + 'static,
{
    let (tx, rx) = unbounded_channel();
    spawn_local(async move {
        while let Some(message) = from.recv().await {
            turned(message).map(|message| tx.send(message));
        }
    });
    rx
}

fn as_json<T>(to: UnboundedSender<T>) -> UnboundedSender<T>
where
    T: Serialize + DeserializeOwned + 'static,
{
    let (tx, rx) = unbounded_channel();
    let mut rx = through_json(rx);
    spawn_local(async move {
        while let Some(message) = rx.recv().await {
            let _ = to.send(message);
        }
    });
    tx
}

// ---- The server ----

/// What a server works with.
pub struct Parts {
    pub store: Arc<Store>,
    pub rules: Arc<RuleStore>,
    pub runtime: Arc<Runtime>,
}

struct Server {
    me: Weak<RefCell<Server>>,
    store: Arc<Store>,
    rules: Arc<RuleStore>,
    runtime: Arc<Runtime>,
    setup: Setup,
    sessions: Sessions,
    spaces: Vec<Space>,
    automations: Vec<Automation>,
    doings: Doings,
    looking: HashSet<String>,
    /// Copies of sessions whose agent does not know the conversation yet.
    copying: HashSet<String>,
    /// Sessions whose changes are being read for a quick review.
    reviewing: HashSet<String>,
    counted: HashSet<String>,
    pumps: HashMap<String, JoinHandle<()>>,
    /// Sessions that have changed, and whether that was more than their conversation.
    changed: Vec<(String, bool)>,
    /// Said after those.
    news: Vec<Told>,
    out: UnboundedSender<Told>,
}

/// An answer that somebody waits for. It is given in any case.
struct Reply(u64, UnboundedSender<Told>);

impl Reply {
    /// The answer goes out after everything that led to it.
    fn give(mut self, server: &mut Server, answer: Result<String, String>) {
        let number = std::mem::take(&mut self.0);
        if number > 0 {
            server.news.push(Told::Answer(number, answer));
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if self.0 > 0 {
            let _ = self.1.send(Told::Answer(self.0, Err("It was stopped.".into())));
        }
    }
}

async fn run(parts: Parts, mut asks: UnboundedReceiver<(u64, Order)>, out: UnboundedSender<Told>) {
    let server = Server::open(parts, out);
    let ticking = server.clone();
    spawn_local(async move {
        loop {
            tokio::time::sleep(TICK).await;
            let mut server = ticking.borrow_mut();
            server.run_due();
            server.rest();
            server.tell();
        }
    });
    while let Some((number, order)) = asks.recv().await {
        let mut server = server.borrow_mut();
        let ask = match order {
            Order::Ask(ask) => ask,
            Order::Own(own) => {
                let reply = Reply(number, server.out.clone());
                server.hear_own(own, reply);
                server.tell();
                continue;
            }
        };
        if ask == Ask::Quit {
            break;
        }
        let reply = Reply(number, server.out.clone());
        server.hear(ask, reply);
        server.tell();
    }
    server.borrow_mut().save();
}

impl Server {
    fn open(parts: Parts, out: UnboundedSender<Told>) -> Rc<RefCell<Self>> {
        let Parts {
            store,
            rules,
            runtime,
        } = parts;
        let sessions = store.sessions();
        let lost = store.unreadable(&sessions);
        let sessions = sessions.into_iter();
        let mut sessions: Vec<_> = sessions.map(|meta| Session::restore(meta, &store)).collect();
        let automations = read_or_keep(&store.root.join("automations.json")).unwrap_or_default();
        let spaces = store.spaces();
        let start = Start {
            sessions: (sessions.iter_mut())
                .map(|session| {
                    // From now on only what changes is told.
                    session.update();
                    session.everything()
                })
                .collect(),
            spaces: spaces.clone(),
            automations: Vec::clone(&automations),
            lost,
        };
        let _ = out.send(Told::Start(start));
        let server = Rc::new_cyclic(|me| {
            RefCell::new(Self {
                me: me.clone(),
                store,
                rules,
                runtime,
                setup: Setup::default(),
                sessions: Sessions(sessions),
                spaces,
                automations,
                doings: Doings::default(),
                looking: HashSet::new(),
                copying: HashSet::new(),
                reviewing: HashSet::new(),
                counted: HashSet::new(),
                pumps: HashMap::new(),
                changed: vec![],
                news: vec![],
                out,
            })
        });
        server.borrow().count_recent();
        server
    }

    /// Runs something slow beside everything else, and then goes on with what came of it.
    fn later<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Self, T) + 'static,
    ) {
        let me = self.me.clone();
        spawn_local(async move {
            let done = match spawn_blocking(work).await {
                Ok(done) => done,
                Err(error) => return log::error!("{error}"),
            };
            if let Some(server) = me.upgrade() {
                let mut server = server.borrow_mut();
                then(&mut server, done);
                server.tell();
            }
        });
    }

    fn hear_own(&mut self, own: Own, reply: Reply) {
        match own {
            Own::Switch { session, to } => {
                self.with(&session, |s, store| s.ask_switch(to, store));
            }
            Own::Rewind {
                session,
                item,
                files,
            } => self.rewind(session, item, files, reply),
            Own::Raise { session, request } => {
                self.with(&session, |s, store| {
                    s.requests.push(request);
                    s.save_meta(store);
                });
                self.say(News::Attention(session));
            }
            Own::Lower { session, request } => {
                self.with(&session, |s, store| {
                    s.requests.retain(|r| r.id != request);
                    s.save_meta(store);
                });
            }
            Own::Adopt { mut meta, items } => {
                meta.space = Some(self.space_for(meta.project()));
                let session = Session::from_items(*meta, items, &self.store);
                self.insert(session);
            }
            Own::Import { session, file } => {
                let store = self.store.clone();
                let home = crate::config::home();
                let work = move || crate::session::import(session, &home, &file, &store);
                self.later(work, |this, session| match session {
                    Ok(mut session) => {
                        let dir = session.meta.cwd.clone();
                        session.meta.space = Some(this.space_for(&dir));
                        session.save_meta(&this.store);
                        this.insert(session);
                    }
                    Err(error) => {
                        let text = format!("The conversation could not be imported: {error:#}");
                        this.message(Level::Error, text);
                    }
                });
            }
        }
    }

    fn rewind(&mut self, id: String, item: String, files: bool, reply: Reply) {
        self.with(&id, |s, store| s.stop(store));
        self.once_idle(vec![id.clone()], move |this| {
            let Some(session) = this.sessions.find(&id).filter(|s| !s.is_running()) else {
                let text = "The agent did not stop, so nothing was changed.";
                return reply.give(this, Err(text.into()));
            };
            let trees = session.meta.before(&item).into_iter();
            let trees: Vec<_> = trees.filter_map(|(dir, tree)| Some((dir, tree?))).collect();
            let back = Back::Folders(trees);
            if files && let Some(other) = this.sessions.beside(&id, &back.folders()) {
                return reply.give(this, Err(format!("Nothing was put back. {other}")));
            }
            let of = id.clone();
            // The conversation still knows how the files were, in case they cannot be put back.
            let cut = move |this: &mut Self, done: Result<(), String>| {
                let runs = this.sessions.find(&of).is_none_or(|s| s.is_running());
                let done = done.and_then(|()| match runs {
                    true => Err("The agent works again, so the conversation stays.".into()),
                    false => Ok(String::new()),
                });
                if done.is_ok() {
                    this.with(&of, |s, store| s.rewind(&item, store));
                }
                reply.give(this, done);
            };
            match files && !back.folders().is_empty() {
                true => this.put_back_then(&id, back, cut),
                false => cut(this, Ok(())),
            }
        });
    }

    /// Goes on once none of these sessions runs any more, or after a while.
    fn once_idle(&self, ids: Vec<String>, then: impl FnOnce(&mut Self) + 'static) {
        let me = self.me.clone();
        spawn_local(async move {
            for _ in 0..200 {
                let Some(server) = me.upgrade() else { return };
                let running = |id: &String| {
                    let server = server.borrow();
                    server.sessions.find(id).is_some_and(|s| s.is_running())
                };
                if !ids.iter().any(running) {
                    break;
                }
                drop(server);
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            if let Some(server) = me.upgrade() {
                let mut server = server.borrow_mut();
                then(&mut server);
                server.tell();
            }
        });
    }

    fn say(&mut self, news: News) {
        self.news.push(Told::News(news));
    }

    fn message(&mut self, level: Level, text: impl Into<String>) {
        self.say(News::Message(level, text.into()));
    }

    fn mark(&mut self, id: &str, loud: bool) {
        match self.changed.iter_mut().find(|(known, _)| known == id) {
            Some((_, known)) => *known |= loud,
            None => self.changed.push((id.into(), loud)),
        }
    }

    /// Sends everything that is new.
    fn tell(&mut self) {
        for (id, loud) in std::mem::take(&mut self.changed) {
            if let Some(session) = self.sessions.find_mut(&id)
                && let Some(update) = session.update()
            {
                let _ = self.out.send(Told::Session {
                    update: Box::new(update),
                    quiet: !loud,
                });
            }
        }
        for news in std::mem::take(&mut self.news) {
            let _ = self.out.send(news);
        }
    }

    /// Runs `change` on a session together with the store it is saved to.
    fn with<R>(&mut self, id: &str, change: impl FnOnce(&mut Session, &Store) -> R) -> Option<R> {
        let session = self.sessions.find_mut(id)?;
        let result = change(session, &self.store);
        self.mark(id, true);
        Some(result)
    }

    fn insert(&mut self, session: Session) {
        self.mark(&session.meta.id, true);
        self.sessions.0.insert(0, session);
    }

    /// The agent with its key, ready to run.
    fn runnable(&self, id: &str) -> Option<Agent> {
        let mut agent = self.setup.agents.iter().find(|a| a.id == id)?.clone();
        agent.api_key = self.setup.keys.get(id).cloned();
        Some(agent)
    }

    fn hear(&mut self, ask: Ask, reply: Reply) {
        match ask {
            Ask::Setup(setup) => {
                self.setup = setup;
                self.release();
            }
            Ask::Looking(ids) => self.looking = ids,
            Ask::To(id, what) => self.act(&id, what, reply),
            Ask::Create(new, prompt) => {
                self.create(*new, prompt, |this, created| reply.give(this, created))
            }
            Ask::Renew(agent) => self.renew(&agent),
            Ask::CloseIdle => {
                let idle = self.sessions.iter().filter(|s| !s.is_needed());
                self.close_all(idle.map(|s| s.meta.id.clone()).collect());
            }
            Ask::Restart(agents) => {
                let mine = |s: &&Session| agents.contains(&s.meta.agent) && !s.is_running();
                let mine = self.sessions.iter().filter(mine).map(|s| s.meta.id.clone());
                self.close_all(mine.collect());
            }
            Ask::Distrust(dir) => self.distrust(&dir),
            Ask::TakeWorktree(tree, shelve, visit) => self.take_worktree(tree, shelve, visit),
            Ask::Automation(mut job) => {
                match self.automations.iter_mut().find(|a| a.id == job.id) {
                    Some(old) => {
                        // It may have run while the form was open.
                        job.last_run = old.last_run;
                        job.last_session = old.last_session.clone();
                        *old = job;
                    }
                    None => self.automations.push(job),
                }
                self.save_automations();
            }
            Ask::DropAutomation(id) => {
                self.automations.retain(|a| a.id != id);
                self.save_automations();
            }
            Ask::RunAutomation(id) => self.run_automation(&id),
            Ask::AddSpace(dir) => drop(self.space_for(&dir)),
            Ask::RenameSpace(id, name) => {
                let space = self.spaces.iter_mut().find(|s| s.id == id);
                if let Some(space) = space.filter(|_| !name.trim().is_empty()) {
                    space.name = name.trim().into();
                }
                self.save_spaces();
            }
            Ask::FoldSpace(id, folded) => {
                if let Some(space) = self.spaces.iter_mut().find(|s| s.id == id) {
                    space.collapsed = folded;
                }
                self.save_spaces();
            }
            Ask::DropSpace(id) => {
                // Only the grouping goes away; sessions and files stay.
                self.spaces.retain(|s| s.id != id);
                self.save_spaces();
                let own = |s: &&Session| s.meta.space.as_ref() == Some(&id);
                let own = self.sessions.iter().filter(own);
                for session in own.map(|s| s.meta.id.clone()).collect::<Vec<_>>() {
                    self.with(&session, |s, store| {
                        s.meta.space = None;
                        s.save_meta(store);
                    });
                }
            }
            Ask::Did(doing) => self.doings.add(doing),
            Ask::Wrote(path) => {
                let near = self.sessions.iter().filter(|s| {
                    let folders = s.meta.folders();
                    let of = folders.iter().any(|dir| path.starts_with(dir));
                    of && !s.is_running() && !s.meta.archived
                });
                // More would only be old conversations in the same folder.
                let near = near.take(4).map(|s| s.meta.id.clone());
                for id in near.collect::<Vec<_>>() {
                    self.count(&id);
                }
            }
            Ask::Quit => {}
        }
    }

    fn act(&mut self, id: &str, what: Do, reply: Reply) {
        match what {
            Do::Open => {
                self.with(id, |s, store| s.load(store));
                reply.give(self, Ok(id.into()));
            }
            Do::Submit {
                prompt,
                when,
                terminal,
            } => self.send(id, prompt, when, terminal),
            Do::Answer {
                request,
                answer,
                remember,
            } => self.answer(id, &request, answer, remember),
            Do::Stop => drop(self.with(id, |s, store| s.stop(store))),
            Do::StopAll => drop(self.with(id, |s, store| s.stop_all(store))),
            Do::StopTask(task) => drop(self.with(id, |s, _| s.stop_task(task))),
            Do::MoveTask(task) => drop(self.with(id, |s, _| s.move_task(task))),
            Do::SendNow(queued) => self.send_now(id, &queued),
            Do::Edit(queued) => self.edit_queued(id, queued.as_ref()),
            Do::Unqueue(queued) => drop(self.with(id, |s, store| {
                if let Some(at) = place(s, &queued) {
                    s.unqueue(at);
                    s.save_meta(store);
                }
            })),
            Do::ResumeQueue => self.resume_queue(id),
            Do::Limit(limit) => self.raise_limit(id, limit),
            Do::Implement => self.implement(id),
            Do::DropGoal => drop(self.with(id, |s, store| s.drop_goal(store))),
            Do::Mode(mode) => drop(self.with(id, |s, store| s.set_mode(mode, store))),
            Do::AgentMode(mode) => drop(self.with(id, |s, store| s.set_agent_mode(mode, store))),
            Do::AgentOption(option, value) => {
                self.with(id, |s, store| s.set_agent_option(option, value, store));
            }
            Do::Server(name, on) => drop(self.with(id, |s, _| s.set_server(&name, on))),
            Do::Models {
                model,
                team,
                tuning,
            } => drop(self.with(id, |s, store| {
                s.set_tuning(tuning, store);
                if model.is_some() || team == Team::Single {
                    s.set_model(model, store);
                }
                if team != Team::Single {
                    s.set_team(team, store);
                }
            })),
            Do::Tuning(tuning) => drop(self.with(id, |s, store| s.set_tuning(tuning, store))),
            Do::Rename(title) => drop(self.with(id, |s, store| s.rename(title, store))),
            Do::Folder(folder) => self.change(id, |meta| meta.folder = folder),
            Do::Unread(unread) => self.change(id, |meta| meta.unread = unread),
            Do::Done(done) => self.set_done(id, done),
            Do::Pull(badge) => self.change(id, |meta| meta.pull = badge),
            Do::Together(on) => {
                for id in self.sessions.rivals(id).iter().chain([&id.to_owned()]) {
                    self.change(id, |meta| {
                        if let Some(arena) = &mut meta.arena {
                            arena.together = on;
                        }
                    });
                }
            }
            Do::LeaveArena => self.change(id, |meta| meta.arena = None),
            Do::Keep => self.keep(id),
            Do::AddFolder(dir) => self.add_folder(id, dir),
            Do::DropFolder(dir) => self.drop_folder(id, &dir),
            Do::Count => self.count(id),
            Do::Accept => self.accept(id),
            Do::AcceptShown(dir, tree) => self.accept_shown(id, dir, tree),
            Do::AcceptSome(dir, what) => self.accept_some(id, dir, what),
            Do::Checkpoint(name) => self.checkpoint(id, name),
            Do::ForgetCheckpoint(gone) => {
                self.change(id, |meta| meta.checkpoints.retain(|c| *c != gone))
            }
            Do::Revert(folders) => {
                self.with(id, |s, store| s.stop(store));
                let own = id.to_owned();
                self.once_idle(vec![id.into()], move |this| {
                    this.put_back(&own, Back::Folders(folders))
                });
            }
            Do::PutBack(what) => self.put_back(id, what),
            Do::Review(model) => self.quick_review(id, model),
            Do::Problems(problems) => {
                let told = self.tell_problems(id, problems);
                let answer = if told { "told" } else { "" };
                reply.give(self, Ok(answer.into()));
            }
            Do::Duplicate => {
                let copy = self.duplicate(id);
                reply.give(self, copy.ok_or_else(String::new));
            }
            Do::SideChat => {
                let side = self.side_chat(id);
                reply.give(self, side.ok_or_else(String::new));
            }
            Do::Delete => self.delete(id),
        }
    }

    /// Changes what is saved about a session.
    fn change(&mut self, id: &str, change: impl FnOnce(&mut SessionMeta)) {
        self.with(id, |s, store| {
            change(&mut s.meta);
            s.save_meta(store);
        });
    }

    fn close_all(&mut self, ids: Vec<String>) {
        for id in ids {
            self.with(&id, |s, _| s.close());
        }
    }

    /// Running agents of this kind start again with their next turn, so that they notice what
    /// has changed.
    fn renew(&mut self, id: &str) {
        let mut busy = false;
        for session in self.sessions.0.iter_mut().filter(|s| s.meta.agent == id) {
            busy |= session.renew();
        }
        if busy {
            let name = self.setup.agents.iter().find(|a| a.id == id);
            let name = name.map_or(id, |a| &a.name);
            let text = format!("{name} is working. What you changed counts from its next turn.");
            self.message(Level::Info, text);
        }
    }

    fn distrust(&mut self, dir: &Path) {
        if let Err(error) = self.store.set_trusted(dir, false) {
            return self.message(Level::Error, format!("{error:#}"));
        }
        let near = self.sessions.iter().filter(|s| s.meta.project() == dir);
        let (busy, idle): (Vec<_>, Vec<_>) = near.partition(|s| s.is_working());
        let busy = !busy.is_empty();
        // Their agents start again with the next message.
        self.close_all(idle.iter().map(|s| s.meta.id.clone()).collect());
        if busy {
            let text =
                "An agent at work there keeps its hooks and servers. Stop it if it should not.";
            self.message(Level::Warning, text);
        }
    }

    // ---- Spaces ----

    /// The space for a folder, created on first use.
    fn space_for(&mut self, dir: &Path) -> String {
        if let Some(space) = self.spaces.iter().find(|s| s.dir == dir) {
            return space.id.clone();
        }
        let id = SessionMeta::default().id;
        self.spaces.push(Space {
            id: id.clone(),
            name: workspace_name(dir),
            dir: dir.into(),
            agent: None,
            collapsed: false,
        });
        self.save_spaces();
        id
    }

    fn save_spaces(&mut self) {
        if let Err(error) = self.store.save_spaces(&self.spaces) {
            log::error!("spaces: {error:#}");
        }
        self.news.push(Told::Spaces(self.spaces.clone()));
    }

    // ---- What happens by itself ----

    fn save_automations(&mut self) {
        let file = self.store.root.join("automations.json");
        if let Err(error) = write_json(&file, &self.automations) {
            self.message(Level::Error, format!("{error:#}"));
        }
        self.news.push(Told::Automations(self.automations.clone()));
    }

    /// Ends the processes of agents that have had nothing to do for long. The next message
    /// starts them again.
    fn rest(&mut self) {
        let old = now().saturating_sub(IDLE);
        let idle = self.sessions.iter().filter(|s| {
            let seen = self.looking.contains(&s.meta.id);
            s.is_live() && !s.is_needed() && s.meta.updated < old && !seen
        });
        self.close_all(idle.map(|s| s.meta.id.clone()).collect());
    }

    fn run_due(&mut self) {
        let now = now();
        // One at a time: what still works on the last run would only get in its way.
        let busy = |job: &Automation| {
            let last = job.last_session.as_ref();
            let last = last.and_then(|id| self.sessions.find(id));
            last.is_some_and(Session::is_running)
        };
        let due = self.automations.iter();
        let due = due.filter(|a| a.is_due(now) && !busy(a));
        for id in due.map(|a| a.id.clone()).collect::<Vec<_>>() {
            self.run_automation(&id);
        }
    }

    fn run_automation(&mut self, id: &str) {
        let Some(job) = self.automations.iter_mut().find(|a| a.id == id) else {
            return;
        };
        job.last_run = now();
        let job = job.clone();
        self.save_automations();
        let new = NewSession {
            dir: job.dir,
            agent: job.agent,
            mode: job.mode,
            place: match job.worktree {
                true => Place::NewWorktree,
                false => Place::Local,
            },
            ..NewSession::default()
        };
        let (id, name) = (job.id, job.name);
        self.create(new, job.prompt.into(), move |this, created| {
            let error = created.as_ref().err().cloned();
            let job = this.automations.iter_mut().find(|a| a.id == id);
            if let Some(job) = job {
                job.error = error.clone();
                job.last_session = created.as_ref().ok().cloned().or(job.last_session.take());
            }
            this.save_automations();
            if let Ok(session) = created {
                this.with(&session, |s, store| s.rename(name.clone(), store));
            }
            if let Some(error) = error {
                let text = format!("The automation {name} did not start: {error}");
                this.message(Level::Error, text);
            }
        });
    }

    fn save(&mut self) {
        for session in self.sessions.0.iter_mut().filter(|s| s.is_live()) {
            session.flush(&self.store);
        }
    }
}

/// Where a message is in the queue now.
fn place(session: &Session, queued: &Queued) -> Option<usize> {
    let same = |at: usize| (session.meta.queue.get(at)).is_some_and(|p| p.text == queued.text);
    match same(queued.at) {
        true => Some(queued.at),
        false => (0..session.meta.queue.len()).find(|at| same(*at)),
    }
}

/// Another computer, unless it is this one.
fn far(meta: &SessionMeta) -> Option<host::Host> {
    host::of(&meta.cwd)
}
