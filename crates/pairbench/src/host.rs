use crate::db::{Changes, Db, Saved};
use crate::feed::{Copy, Follower, Place, Step};
use crate::push::{self, Push};
use crate::terminal::Shown;
use crate::tunnel::Pipes;
use crate::vault::{self, Fetch, Part, Programs, Vault};
use crate::wire::{
    self, BEAT, Frame, FromClient, FromWorker, Kind, LARGEST, Outbox, Pieces, Row, SILENCE,
    State as SessionState, ToClient, ToWorker, What, WorkerInfo,
};
use anyhow::{Context as _, Result};
use axum::Router;
use axum::extract::State as Of;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::serve::ListenerExt as _;
use debil_core::event::TurnEnd;
use debil_core::session::Head;
use debil_core::store::now;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt as _, Stream, StreamExt as _};
use serde::{Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::Permissions;
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, Semaphore, broadcast, oneshot};
use tokio::time::timeout;

pub mod api;
pub mod artifacts;

use artifacts::Artifacts;

const SAVE_EVERY: Duration = Duration::from_millis(500);
const DAY: u64 = 24 * 60 * 60;
const BACKUPS: u64 = 7;
const HELLO: Duration = Duration::from_secs(10);
const BEHIND: usize = 256;
const WINDOW: usize = 64;
const LIST: &str = "list";
/// Stands for the workflows where a phone is told of a session.
const FLOW: &str = "flow";

pub struct Config {
    pub data: PathBuf,
    pub web: PathBuf,
    pub token: String,
    pub names: Vec<String>,
    pub backup: Option<PathBuf>,
}

#[derive(Clone)]
enum Happened {
    Line(Arc<ToClient>),
    Step(Arc<Step>),
}

struct Session {
    worker: String,
    place: Place,
    copy: Copy,
    row: Row,
    saved: u64,
}

struct Link {
    id: u64,
    say: UnboundedSender<ToWorker>,
    commands: Arc<Notify>,
}

#[derive(Default)]
struct State {
    sessions: HashMap<String, Session>,
    workers: BTreeMap<String, WorkerInfo>,
    links: HashMap<String, Link>,
    looking: HashMap<u64, HashSet<String>>,
    waiting: HashMap<String, UnboundedSender<ToClient>>,
    connections: u64,
    asked: HashMap<u64, (u64, oneshot::Sender<Result<serde_json::Value, String>>)>,
    viewers: HashMap<u64, (u64, UnboundedSender<Shown>)>,
    doors: HashMap<u64, (String, oneshot::Sender<()>)>,
    keys: HashMap<String, api::Key>,
    offers: Vec<api::Offer>,
    ports: HashMap<(String, u16, IpAddr), api::Port>,
    vault: Vault,
}

struct Hub {
    state: Mutex<State>,
    happened: broadcast::Sender<Happened>,
    db: Db,
    id: String,
    epoch: String,
    token: String,
    names: Vec<String>,
    address: String,
    ip: IpAddr,
    pipes: Pipes,
    programs: Programs,
    artifacts: Artifacts,
    push: Option<Arc<Push>>,
}

type Shared = Arc<Hub>;

pub async fn serve(
    listener: TcpListener,
    config: Config,
    stop: impl Future<Output = ()>,
) -> Result<()> {
    let address = listener.local_addr()?;
    let (db, id, saved) = Db::open(&config.data.join("host.db"))?;
    let public = config.names.first().map(|name| match name.contains("://") {
        true => name.clone(),
        false => format!("https://{name}"),
    });
    let bare = |name: String| match name.split_once("://") {
        Some((_, name)) => name.to_owned(),
        None => name,
    };
    let mut names: Vec<String> = config.names.into_iter().map(bare).collect();
    names.extend([address.to_string(), format!("localhost:{}", address.port())]);
    let hub = Arc::new(Hub {
        state: Mutex::default(),
        happened: broadcast::channel(BEHIND).0,
        db,
        id,
        epoch: uuid::Uuid::new_v4().to_string(),
        token: config.token,
        names,
        address: public.unwrap_or_else(|| format!("http://{address}")),
        ip: address.ip(),
        pipes: Pipes::default(),
        programs: Programs::default(),
        artifacts: Artifacts::new(&config.data),
        push: Push::load(&config.data.join("push.json"))
            .context("push.json")?
            .map(Arc::new),
    });
    hub.restore(saved);
    let keys = hub.db.keys().await?;
    hub.state().keys.extend(keys);
    for (kind, name, value) in hub.db.things().await? {
        hub.state().vault.put(&kind, name, &value)?;
    }
    let app = Router::new()
        .route("/api/pair", post(api::pair))
        .route("/hook/{worker}/{code}", post(api::hook))
        .route("/api/host", post(api::host))
        .route("/api/worker/{name}", post(api::worker))
        .route("/api/artifacts/{session}", get(artifacts::hand))
        .route(
            "/api/artifacts/{session}/{name}",
            put(artifacts::hand).delete(artifacts::hand),
        )
        .fallback_service(tower_http::services::ServeDir::new(config.web))
        .layer(tower_http::compression::CompressionLayer::new())
        .layer(axum::middleware::map_response(guarded))
        .route("/ws/client", get(client))
        .route("/ws/worker", get(worker))
        .route("/ws/terminal", get(api::terminal))
        .route("/file/{code}", get(api::file))
        .with_state(hub.clone());
    let listener = listener.tap_io(|stream| wire::prompt(stream));
    tokio::select! {
        done = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).into_future() => done?,
        () = stop => {}
        () = back_up(&hub.db, config.backup.as_deref()) => {}
        () = async {
            loop {
                tokio::time::sleep(SAVE_EVERY).await;
                hub.save().await;
                hub.programs.rest();
            }
        } => {}
    }
    hub.save().await;
    Ok(())
}

// What a page may do is not said here: the pages that agents show would inherit it.
async fn guarded(mut answer: Response) -> Response {
    let rule = "frame-ancestors 'none'; object-src 'none'; base-uri 'none'";
    let headers = answer.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(rule),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    answer
}

async fn back_up(db: &Db, folder: Option<&Path>) {
    let Some(folder) = folder else {
        return std::future::pending().await;
    };
    loop {
        let day = now() / DAY;
        let name = |day: u64| folder.join(format!("pairbench-{day}.db"));
        // It has secrets in it. A name of its own until it is whole.
        let part = folder.join("part.db");
        let made = async {
            std::fs::create_dir_all(folder)?;
            let _ = std::fs::remove_file(&part);
            std::fs::write(&part, "")?;
            std::fs::set_permissions(&part, Permissions::from_mode(0o600))?;
            db.copy_to(part.clone()).await?;
            anyhow::Ok(std::fs::rename(&part, name(day))?)
        };
        match made.await {
            Ok(()) => drop(std::fs::remove_file(name(day.saturating_sub(BACKUPS)))),
            Err(error) => log::error!("the backup failed: {error:#}"),
        }
        tokio::time::sleep(Duration::from_secs(60 * 60)).await;
    }
}

fn row(id: &str, worker: &str, head: &Head) -> Row {
    let meta = &head.meta;
    let state = if !head.requests.is_empty() {
        SessionState::Waiting
    } else if meta.in_turn || meta.held || head.tasks.iter().any(|t| t.agent) {
        SessionState::Running
    } else if matches!(meta.last_end, Some(TurnEnd::Failed(_))) {
        SessionState::Failed
    } else {
        SessionState::Ready
    };
    Row {
        id: id.into(),
        worker: worker.into(),
        title: meta.title.clone(),
        agent: meta.agent.clone(),
        project: meta.project().into(),
        branch: meta.worktree.as_ref().and_then(|t| t.branch.clone()),
        state,
        commands: head.tasks.iter().filter(|task| !task.agent).count(),
        unread: meta.unread,
        archived: meta.archived,
        updated: meta.updated,
        folder: meta.folder.clone(),
        beside: meta.parent.clone().filter(|_| meta.side),
        parent: meta.parent.clone(),
        pull: meta.pull.clone(),
    }
}

impl Hub {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("nothing panics while it has this")
    }

    fn restore(&self, saved: Vec<Saved>) {
        let mut state = self.state();
        for s in saved {
            let row = row(&s.id, &s.worker, &s.head);
            state
                .workers
                .entry(s.worker.clone())
                .or_insert_with(|| WorkerInfo {
                    name: s.worker.clone(),
                    ..WorkerInfo::default()
                });
            let copy = Copy::saved(&self.epoch, s.head, s.items);
            state.sessions.insert(
                s.id,
                Session {
                    worker: s.worker,
                    place: s.place,
                    saved: copy.number,
                    copy,
                    row,
                },
            );
        }
    }

    async fn save(&self) {
        let (numbers, saved) = {
            let state = self.state();
            let new = state
                .sessions
                .iter()
                .filter(|(_, s)| s.copy.number > s.saved);
            let changes: Vec<_> = new
                .filter_map(|(id, s)| {
                    let changes = Changes::of(id, &s.worker, &s.place, &s.copy, s.saved)?;
                    Some(((id.clone(), s.copy.number), changes))
                })
                .collect();
            if changes.is_empty() {
                return;
            }
            let (numbers, changes): (Vec<_>, Vec<_>) = changes.into_iter().unzip();
            // Goes in line while nothing can be forgotten, or a deleted session would come back.
            (numbers, self.db.save(changes))
        };
        if let Err(error) = saved.await {
            return log::error!("the sessions could not be saved: {error:#}");
        }
        let mut state = self.state();
        for (id, number) in numbers {
            if let Some(session) = state.sessions.get_mut(&id) {
                session.saved = number;
            }
        }
    }

    fn tell_all(&self, message: ToClient) {
        let _ = self.happened.send(Happened::Line(Arc::new(message)));
    }

    fn take(&self, worker: &str, step: Step) -> Option<ToWorker> {
        let id = step.update.session.clone();
        let mut state = self.state();
        let known = state.sessions.get_mut(&id);
        if let Some(session) = known.as_ref().filter(|s| s.worker != worker) {
            log::warn!("{worker} sent session {id} of {}", session.worker);
            return None;
        }
        let mut new = None;
        let session = match known {
            Some(session) => session,
            None if step.update.all => new.insert(Session {
                worker: worker.into(),
                place: Place::default(),
                copy: Copy::new(&self.epoch),
                row: row(&id, worker, step.update.head.as_ref()?),
                saved: 0,
            }),
            None => {
                let place = Place::default();
                return Some(ToWorker::Again { session: id, place });
            }
        };
        if step.is_old(&session.place) {
            return None;
        }
        let place = step.end();
        let fits = step.fits(&session.place);
        let update = keep_what_is_known(step.update, &session.copy);
        let Some(taken) = fits.then(|| session.copy.apply(update)).flatten() else {
            session.place = Place::default();
            let place = Place::default();
            return Some(ToWorker::Again { session: id, place });
        };
        session.place = place;
        let is_new = new.is_some();
        let session = match new {
            Some(new) => state
                .sessions
                .entry(id.clone())
                .insert_entry(new)
                .into_mut(),
            None => state.sessions.get_mut(&id)?,
        };
        let now = row(&id, worker, session.copy.head.as_ref()?);
        if is_new || now != session.row {
            let was = (!is_new).then_some(session.row.state);
            session.row = now.clone();
            let listed = !now.archived || now.state == SessionState::Waiting;
            if listed && now.beside.is_none() && push::is_news(was, now.state) {
                self.wake_phones(&state, &id, now.state);
            }
            self.tell_all(ToClient::Row(now));
        }
        let _ = self.happened.send(Happened::Step(Arc::new(taken)));
        None
    }

    fn wake_phones(&self, all: &State, id: &str, state: SessionState) {
        let Some(push) = &self.push else { return };
        for device in all.keys.values().filter_map(|key| key.push.clone()) {
            let (push, id) = (push.clone(), id.to_owned());
            tokio::spawn(async move {
                if let Err(error) = push.wake(&device, &id, state).await {
                    log::warn!("a phone could not be woken: {error:#}");
                }
            });
        }
    }

    async fn forget(&self, gone: impl Fn(&str, &Session) -> bool) {
        let forgotten: Vec<_> = {
            let mut state = self.state();
            let ids: Vec<_> = (state.sessions.iter())
                .filter(|(id, session)| gone(id, session))
                .map(|(id, _)| id.clone())
                .collect();
            let forget = |id: String| {
                state.sessions.remove(&id);
                self.programs.end(&id);
                self.tell_all(ToClient::Gone(id.clone()));
                (id.clone(), self.db.forget(id))
            };
            ids.into_iter().map(forget).collect()
        };
        for (id, done) in forgotten {
            tokio::task::block_in_place(|| self.artifacts.forget(&id));
            if let Err(error) = done.await {
                log::error!("a deleted session is still in the database: {error:#}");
            }
        }
    }

    fn tell_looking(&self) {
        let state = self.state();
        let all: HashSet<&String> = state.looking.values().flatten().collect();
        for (name, link) in &state.links {
            let own = |id: &&&String| state.sessions.get(**id).is_some_and(|s| s.worker == *name);
            let own = all.iter().filter(own).map(|id| id.to_string()).collect();
            let _ = link.say.send(ToWorker::Looking(own));
        }
    }

    async fn command(
        &self,
        id: String,
        worker: String,
        what: What,
        answer: UnboundedSender<ToClient>,
    ) {
        let refuse = |text: String| {
            let _ = answer.send(ToClient::Done {
                id: id.clone(),
                answer: Err(text),
            });
        };
        if !self.state().workers.contains_key(&worker) {
            return refuse(format!("There is no worker “{worker}”."));
        }
        self.state().waiting.insert(id.clone(), answer.clone());
        let command = match self
            .db
            .accept(id.clone(), worker.clone(), line(&what))
            .await
        {
            Ok(command) => command,
            Err(error) => return refuse(format!("The host could not save this: {error:#}")),
        };
        let _ = answer.send(ToClient::Accepted(id.clone()));
        let mut state = self.state();
        if let Some(done) = command.answer {
            state.waiting.remove(&id);
            let _ = answer.send(ToClient::Done { id, answer: done });
        } else if command.new
            && let Some(link) = state.links.get(&worker)
        {
            link.commands.notify_one();
        }
    }
}

// A worker that has just started knows no transcripts yet, so its empty copy must not replace ours.
fn keep_what_is_known(
    mut update: debil_core::session::Update,
    copy: &Copy,
) -> debil_core::session::Update {
    let was_loaded = copy.head.as_ref().is_none_or(|head| head.loaded);
    match update.head.as_ref().map(|head| head.loaded) {
        Some(false) if update.all && !copy.items.is_empty() => update.all = false,
        Some(true) if !was_loaded => update.all = true,
        _ => {}
    }
    // An agent of its own modes only names them once it runs.
    if let (Some(new), Some(old)) = (&mut update.head, &copy.head)
        && new.agent_modes.is_empty()
        && !new.live
        && new.meta.agent == old.meta.agent
    {
        new.agent_modes.clone_from(&old.agent_modes);
    }
    update
}

type Out = SplitSink<WebSocket, Message>;
type In = SplitStream<WebSocket>;

fn line(message: &impl Serialize) -> String {
    serde_json::to_string(message).expect("plain data")
}

async fn say(out: &mut Out, message: &impl Serialize) -> Result<()> {
    Ok(out.send(Message::text(line(message))).await?)
}

async fn hear<T: DeserializeOwned>(input: &mut In, patience: Duration) -> Option<T> {
    loop {
        let message = timeout(patience, input.next()).await.ok()??.ok()?;
        let message = match &message {
            Message::Text(text) => serde_json::from_str(text),
            _ => continue,
        };
        match message {
            Ok(message) => return Some(message),
            Err(error) => log::warn!("a message was not understood: {error}"),
        }
    }
}

// Packed ones only come from who has shown a key.
async fn hear_packed<T: DeserializeOwned>(
    input: &mut (impl Stream<Item = Result<Message, axum::Error>> + Unpin),
    pieces: &mut Pieces,
) -> Option<T> {
    loop {
        let message = timeout(SILENCE, input.next()).await.ok()??.ok()?;
        let text = match message {
            Message::Text(text) => text.to_string(),
            Message::Binary(piece) => match pieces.add(&piece) {
                Some(text) => text.ok()?,
                None => continue,
            },
            _ => continue,
        };
        match serde_json::from_str(&text) {
            Ok(message) => return Some(message),
            Err(error) => log::warn!("a message was not understood: {error}"),
        }
    }
}

fn same(a: &str, b: &str) -> bool {
    // Takes as long for a wrong token as for the right one.
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |all, (a, b)| all | (a ^ b))
            == 0
}

// Other pages in the browser may not connect, also not by a name that they let point here.
fn is_own_page(hub: &Hub, headers: &HeaderMap) -> bool {
    // Browsers leave out the usual port.
    let bare = |name: &str| {
        let bare = name.strip_suffix(":443").or(name.strip_suffix(":80"));
        bare.unwrap_or(name).to_owned()
    };
    let known = |name: &str| hub.names.iter().any(|own| bare(own) == bare(name));
    let text = |name| {
        headers
            .get(name)
            .map(|value| value.to_str().unwrap_or_default())
    };
    let origin = text(header::ORIGIN).map(|o| o.split_once("://").map_or("", |(_, name)| name));
    text(header::HOST).is_some_and(known) && origin.is_none_or(known)
}

async fn client(Of(hub): Of<Shared>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    if !is_own_page(&hub, &headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    upgrade.on_upgrade(move |socket| async move {
        let (mut out, mut input) = socket.split();
        let key = match hear(&mut input, HELLO).await {
            Some(FromClient::Hello { token }) => hub.enter(&token, Kind::Client),
            _ => None,
        };
        let Some(key) = key else {
            let _ = say(&mut out, &ToClient::Refused("The key is not right.".into())).await;
            return;
        };
        let (door, revoked) = oneshot::channel::<()>();
        let id = {
            let mut state = hub.state();
            state.connections += 1;
            let id = state.connections;
            state.doors.insert(id, (key.id, door));
            id
        };
        let (own, answers) = unbounded_channel();
        let (watch, watched) = unbounded_channel();
        tokio::select! {
            _ = tell_client(&hub, out, answers, watched) => {}
            () = hear_client(&hub, id, input, own, watch) => {}
            _ = revoked => {}
        }
        {
            let mut state = hub.state();
            state.looking.remove(&id);
            state.doors.remove(&id);
        }
        hub.tell_looking();
    })
}

// Beside what is sent, so that a message to an agent gets through while a slow line is busy.
async fn hear_client(
    hub: &Shared,
    id: u64,
    mut input: In,
    own: UnboundedSender<ToClient>,
    watch: UnboundedSender<HashMap<String, Place>>,
) {
    while let Some(message) = hear(&mut input, SILENCE).await {
        match message {
            FromClient::Watch(places) => {
                hub.state()
                    .looking
                    .insert(id, places.keys().cloned().collect());
                let _ = watch.send(places);
                hub.tell_looking();
            }
            FromClient::Command { id, worker, what } => {
                hub.command(id, worker, what, own.clone()).await
            }
            FromClient::Hello { .. } | FromClient::Beat => {}
        }
    }
}

async fn tell_client(
    hub: &Shared,
    mut out: Out,
    mut own: UnboundedReceiver<ToClient>,
    mut watched: UnboundedReceiver<HashMap<String, Place>>,
) -> Result<()> {
    let mut happened = hub.happened.subscribe();
    let list = || {
        let state = hub.state();
        ToClient::List {
            workers: state.workers.clone(),
            sessions: state.sessions.values().map(|s| s.row.clone()).collect(),
            version: env!("CARGO_PKG_VERSION").into(),
        }
    };
    let catch_up = |follower: &mut Follower| -> Vec<Step> {
        let state = hub.state();
        let ids: Vec<_> = follower.0.keys().cloned().collect();
        let copies = ids
            .iter()
            .filter_map(|id| Some((id, &state.sessions.get(id)?.copy)));
        copies
            .filter_map(|(id, copy)| follower.catch_up(id, copy))
            .collect()
    };
    let mut follower = Follower::default();
    let mut beat = tokio::time::interval(BEAT);
    let mut waiting = Outbox::default();
    waiting.add(Some(LIST), &list());
    // Sessions that went on while something about them was still to be sent.
    let mut late = BTreeSet::new();
    let step = |waiting: &mut Outbox, step: Step| {
        waiting.add(Some(&step.update.session.clone()), &ToClient::Step(step));
    };
    loop {
        let caught_up = late.extract_if(.., |id: &String| !waiting.holds(id));
        let steps: Vec<_> = {
            let state = hub.state();
            let step = |id: String| {
                let copy = &state.sessions.get(&id)?.copy;
                follower
                    .0
                    .contains_key(&id)
                    .then(|| follower.catch_up(&id, copy))?
            };
            caught_up.filter_map(step).collect()
        };
        for missed in steps {
            step(&mut waiting, missed);
        }
        tokio::select! {
            biased;
            Some(message) = own.recv() => waiting.add(None, &message),
            Some(mut places) = watched.recv() => {
                // The client does not know yet what is on its way to it.
                for (id, place) in &mut places {
                    if let Some(own) = follower.0.get(id).filter(|_| waiting.holds(id)) {
                        place.clone_from(own);
                    }
                }
                follower.0 = places;
                for missed in catch_up(&mut follower) {
                    step(&mut waiting, missed);
                }
            }
            _ = beat.tick() => waiting.add(None, &ToClient::Beat),
            what = happened.recv() => match what {
                Ok(Happened::Line(message)) => waiting.add(Some(LIST), &*message),
                Ok(Happened::Step(news)) => {
                    let id = &news.update.session;
                    if waiting.holds(id) {
                        late.insert(id.clone());
                        continue;
                    }
                    let place = follower.0.get(id).cloned().unwrap_or_default();
                    let missed = || hub.state().sessions.get(id)?.copy.since(id, &place);
                    if let Some(news) = follower.next(&news, missed) {
                        step(&mut waiting, Step::clone(&news));
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    waiting.add(Some(LIST), &list());
                    for missed in catch_up(&mut follower) {
                        step(&mut waiting, missed);
                    }
                }
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            },
            // Last, so that nothing that has happened stands behind the next piece.
            () = std::future::ready(()), if !waiting.is_empty() => {
                let Some(frame) = waiting.pop() else { continue };
                let message = match frame {
                    Frame::Text(text) => Message::text(text),
                    Frame::Piece(piece) => Message::binary(piece),
                };
                out.send(message).await?;
            }
        }
    }
}

async fn worker(Of(hub): Of<Shared>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    // Only programs are workers.
    if headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let upgrade = upgrade.max_frame_size(LARGEST).max_message_size(LARGEST);
    upgrade.on_upgrade(move |socket| async move {
        let (mut out, mut input) = socket.split();
        let entered = match hear(&mut input, HELLO).await {
            Some(FromWorker::Hello { token, worker }) => {
                hub.enter(&token, Kind::Worker).map(|key| (key, worker))
            }
            _ => None,
        };
        let Some((key, info)) = entered else {
            let _ = say(&mut out, &ToWorker::Refused).await;
            return log::warn!("a worker without the right key was turned away");
        };
        let name = info.name.clone();
        // A key of its own is only good for the name it was made for.
        if !key.id.is_empty() && key.name != name {
            return log::warn!("the worker {} called itself {name}", key.name);
        }
        let (door, revoked) = oneshot::channel::<()>();
        let (link_say, messages) = unbounded_channel();
        let commands = Arc::new(Notify::new());
        let (id, places) = {
            let mut state = hub.state();
            state.connections += 1;
            let id = state.connections;
            state.doors.insert(id, (key.id, door));
            // A new link takes the place of one that is dead without anybody having noticed.
            state.ports.retain(|(worker, ..), _| *worker != name);
            state.links.insert(
                name.clone(),
                Link {
                    id,
                    say: link_say.clone(),
                    commands: commands.clone(),
                },
            );
            let own = state.sessions.iter().filter(|(_, s)| s.worker == name);
            (
                id,
                own.map(|(id, s)| (id.clone(), s.place.clone())).collect(),
            )
        };
        let highest = match hub.db.highest().await {
            Ok(highest) => highest,
            Err(error) => return log::error!("the commands could not be read: {error:#}"),
        };
        let welcome = ToWorker::Welcome {
            host: hub.id.clone(),
            places,
            highest,
        };
        if say(&mut out, &welcome).await.is_ok() {
            hub.set_worker(WorkerInfo {
                online: true,
                ..info
            });
            let _ = link_say.send(ToWorker::Catalog(hub.state().vault.catalog()));
            hub.tell_looking();
            tokio::select! {
                _ = tell_worker(&hub, &name, out, messages, &commands) => {}
                () = hear_worker(&hub, &name, input, &link_say) => {}
                _ = revoked => {}
            }
        }
        let gone = {
            let mut state = hub.state();
            state.doors.remove(&id);
            state.asked.retain(|_, (link, _)| *link != id);
            state.viewers.retain(|_, (link, _)| *link != id);
            let own = state.links.get(&name).is_some_and(|link| link.id == id);
            if own {
                state.links.remove(&name);
                state.ports.retain(|(worker, ..), _| *worker != name);
            }
            state.workers.get(&name).filter(|_| own).cloned()
        };
        if let Some(info) = gone {
            hub.set_worker(WorkerInfo {
                online: false,
                ..info
            });
        }
    })
}

impl Hub {
    fn set_worker(&self, info: WorkerInfo) {
        let mut state = self.state();
        let was = state.workers.insert(info.name.clone(), info.clone());
        let was = was.map_or((0, 0), |was| (was.waiting, was.failed));
        if info.waiting > was.0 {
            self.wake_phones(&state, FLOW, SessionState::Waiting);
        }
        if info.failed > was.1 {
            self.wake_phones(&state, FLOW, SessionState::Failed);
        }
        drop(state);
        self.tell_all(ToClient::Worker(info));
    }
}

impl Hub {
    // A worker may only speak for its own sessions.
    fn project(&self, worker: &str, session: &str) -> Result<PathBuf, String> {
        let state = self.state();
        let own = state.sessions.get(session).filter(|s| s.worker == worker);
        own.map(|s| s.row.project.clone())
            .ok_or_else(|| "The host does not know this session.".into())
    }

    fn fetch(
        self: Arc<Self>,
        worker: &str,
        number: u64,
        what: Fetch,
        out: UnboundedSender<ToWorker>,
        window: Arc<Semaphore>,
    ) {
        let say = move |what| drop(out.send(ToWorker::Fetched { number, what }));
        let project = match &what.project {
            None => self.project(worker, &what.session),
            Some(project) => {
                let state = self.state();
                let info = state.workers.get(worker);
                info.filter(|info| info.projects.contains(project))
                    .map(|_| project.clone())
                    .ok_or_else(|| "The host does not know this project.".into())
            }
        };
        let plan = project.and_then(|project| {
            let plan = self.state().vault.plan(&what, &project);
            plan.map_err(|error| format!("{error:#}"))
        });
        match plan {
            Ok(plan) => drop(tokio::spawn(async move {
                vault::fetch(what, plan, &self.programs, &window, say).await;
            })),
            Err(error) => say(Part::End(Some(error))),
        }
    }

    pub(crate) fn tell_catalog(&self) {
        let state = self.state();
        let catalog = state.vault.catalog();
        for link in state.links.values() {
            let _ = link.say.send(ToWorker::Catalog(catalog.clone()));
        }
    }
}

async fn tell_worker(
    hub: &Shared,
    name: &str,
    mut out: Out,
    mut messages: UnboundedReceiver<ToWorker>,
    commands: &Notify,
) -> Result<()> {
    let mut sent = 0;
    let mut beat = tokio::time::interval(BEAT);
    commands.notify_one();
    loop {
        tokio::select! {
            Some(message) = messages.recv() => say(&mut out, &message).await?,
            _ = beat.tick() => say(&mut out, &ToWorker::Beat).await?,
            () = commands.notified() => {
                // Only from here and in order, because the worker takes a smaller number for an old one.
                for (number, what) in hub.db.open_commands(name.into(), sent).await? {
                    sent = number;
                    match serde_json::from_str(&what) {
                        Ok(what) => say(&mut out, &ToWorker::Do { number, what }).await?,
                        Err(error) => log::error!("command {number} cannot be read: {error}"),
                    }
                }
            }
        }
    }
}

#[derive(Default)]
struct Windows(HashMap<u64, Arc<Semaphore>>);

impl Drop for Windows {
    fn drop(&mut self) {
        self.0.values().for_each(|window| window.close());
    }
}

async fn hear_worker(hub: &Shared, name: &str, mut input: In, out: &UnboundedSender<ToWorker>) {
    let mut windows = Windows::default();
    // Outlives a message, because small ones come in between the pieces of a large one.
    let mut pieces = Pieces::default();
    while let Some(message) = hear_packed(&mut input, &mut pieces).await {
        match message {
            FromWorker::Worker(info) => hub.set_worker(WorkerInfo {
                name: name.into(),
                online: true,
                ..info
            }),
            FromWorker::Gone(gone) => hub.forget(|id, s| s.worker == name && id == gone).await,
            FromWorker::Step(step) => {
                if let Some(again) = hub.take(name, step) {
                    let _ = out.send(again);
                }
            }
            FromWorker::Done { number, answer } => {
                match hub.db.done(number, answer.clone()).await {
                    Ok(id) => {
                        let _ = out.send(ToWorker::Noted(number));
                        let Some(id) = id else { continue };
                        if let Some(waiting) = hub.state().waiting.remove(&id) {
                            let _ = waiting.send(ToClient::Done { id, answer });
                        }
                    }
                    Err(error) => {
                        log::error!("the end of command {number} was not saved: {error:#}")
                    }
                }
            }
            FromWorker::News(news) => hub.tell_all(ToClient::News {
                worker: name.into(),
                news,
            }),
            FromWorker::Found { number, answer } => hub.answered(number, answer),
            FromWorker::Terminal { viewer, what } => {
                if let Some((_, show)) = hub.state().viewers.get(&viewer) {
                    let _ = show.send(what);
                }
            }
            FromWorker::Pipe { number, what } => hub.pipes.hear(number, what),
            FromWorker::Fetch { number, what } => {
                windows.0.retain(|_, window| Arc::strong_count(window) > 1);
                let window = Arc::new(Semaphore::new(WINDOW));
                windows.0.insert(number, window.clone());
                hub.clone().fetch(name, number, what, out.clone(), window)
            }
            FromWorker::Taken(number) => {
                if let Some(window) = windows.0.get(&number) {
                    window.add_permits(1);
                }
            }
            FromWorker::Leave(number) => {
                if let Some(window) = windows.0.remove(&number) {
                    window.close();
                }
            }
            FromWorker::Reveal {
                number,
                session,
                name: secret,
                again,
            } => {
                let value = hub.project(name, &session).and_then(|project| {
                    let mut state = hub.state();
                    let value = state.vault.value(&secret, &project);
                    if value.is_ok() {
                        let by = if again { "restart" } else { "agent" };
                        state.vault.used(&secret, &session, by);
                    }
                    value.map_err(|error| format!("{error:#}"))
                });
                let _ = out.send(ToWorker::Revealed { number, value });
            }
            FromWorker::Hello { .. } | FromWorker::Beat => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_small_message_does_not_spoil_a_large_one() {
        let large: String = (0..200_000u32)
            .map(|n| format!("{:x}", n.wrapping_mul(n) % 7919))
            .collect();
        let packed = crate::wire::packed(&serde_json::to_string(&large).unwrap()).unwrap();
        let mut frames: Vec<_> = packed.into_iter().map(Message::binary).collect();
        assert!(frames.len() > 2);
        frames.insert(1, Message::text("\"small\""));
        let mut input = futures_util::stream::iter(frames.into_iter().map(Ok));
        let mut pieces = Pieces::default();
        let first: String = hear_packed(&mut input, &mut pieces).await.unwrap();
        assert_eq!(first, "small");
        let second: String = hear_packed(&mut input, &mut pieces).await.unwrap();
        assert_eq!(second, large);
    }
}
