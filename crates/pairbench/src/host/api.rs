use super::{Hub, Link, Shared, hear, is_own_page, same, say};
use crate::look::{Of, PART, Query};
use crate::moving::Move;
use crate::terminal::{Shown, Term};
use crate::tunnel::{Pipe, pump};
use crate::vault::{Secret, Skill, Tool, is_for};
use crate::wire::{BEAT, Kind, SILENCE, ToClient, ToWorker};
use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{ConnectInfo, Path as Segment, State as Host};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use debil_core::event;
use debil_core::store::now;
use futures_util::{StreamExt as _, stream};
use qrcodegen::{QrCode, QrCodeEcc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc::unbounded_channel;
use tokio::sync::oneshot;
use tokio::task::{AbortHandle, JoinSet, block_in_place};
use tokio::time::timeout;

const PATIENCE: Duration = Duration::from_secs(10 * 60);
const OFFER: u64 = 5 * 60;
const TICKET: u64 = 10 * 60;
const SHARE: u64 = 24 * 60 * 60;
const TRIES: u8 = 5;
const FOUND: usize = 50;

type Said = Result<Value, String>;

pub struct Offer {
    kind: Kind,
    pin: String,
    code: String,
    until: u64,
    tries: u8,
}

pub struct Port {
    number: u16,
    task: AbortHandle,
}

impl Drop for Port {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub created: u64,
    pub seen: u64,
    /// The one that asks.
    #[serde(default)]
    pub own: bool,
    /// The address of the app at Firebase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ticket {
    pub worker: String,
    pub session: String,
    pub path: PathBuf,
    pub until: u64,
    pub shared: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    Offer(Kind),
    Keys,
    Revoke(String),
    /// Where to wake this device. The answer is what its app needs to get such an address, or
    /// nothing if this host cannot wake anybody.
    Push(Option<String>),
    Ticket {
        worker: String,
        session: String,
        path: PathBuf,
        shared: bool,
    },
    Port {
        worker: String,
        port: u16,
    },
    Vault,
    SetTool(String, Tool),
    Assign(String, PathBuf, bool),
    SetSkill(String, Skill),
    SetSecret(String, Secret),
    SameSecret(String, String),
    AddSecrets(Vec<(String, Secret, bool)>),
    Drop(Kept, String),
    Search(String),
    Forget(String),
    Artifacts(String),
    Move {
        session: String,
        to: String,
    },
}

// Whether a name is free and the writing of it are one step.
static SECRETS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kept {
    Tool,
    Skill,
    Secret,
}

impl Kept {
    fn name(self) -> &'static str {
        match self {
            Kept::Tool => "tool",
            Kept::Skill => "skill",
            Kept::Secret => "secret",
        }
    }
}

#[derive(Deserialize)]
pub struct Pair {
    kind: Kind,
    code: String,
    name: String,
}

pub fn hash(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

// Small letters can be longer than large ones, so the place is only about right.
fn around(text: &str, at: usize) -> String {
    let from = text.floor_char_boundary(at.saturating_sub(60));
    let to = text.ceil_char_boundary((at + 140).min(text.len()));
    text[from.min(to)..to]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn random() -> String {
    let part = || uuid::Uuid::new_v4().simple().to_string();
    part() + &part()
}

fn pin() -> String {
    let number = uuid::Uuid::new_v4().as_u128() % 1_000_000;
    format!("{number:06}")
}

pub fn qr(text: &str) -> Option<(i32, impl Fn(i32, i32) -> bool)> {
    let code = QrCode::encode_text(text, QrCodeEcc::Low).ok()?;
    Some((code.size(), move |x, y| code.get_module(x, y)))
}

fn svg(text: &str) -> Option<String> {
    let (size, dark) = qr(text)?;
    let all = (0..size).flat_map(|y| (0..size).map(move |x| (x, y)));
    let dots: String = all
        .filter(|(x, y)| dark(*x, *y))
        .map(|(x, y)| format!("M{},{}h1v1h-1z", x + 4, y + 4))
        .collect();
    let full = size + 8;
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {full} {full}"><path fill="#fff" d="M0,0h{full}v{full}h-{full}z"/><path d="{dots}"/></svg>"##
    ))
}

pub(super) fn answer(said: Said) -> Response {
    let status = match &said {
        Ok(_) => StatusCode::OK,
        Err(_) => StatusCode::UNPROCESSABLE_ENTITY,
    };
    let body = match said {
        Ok(value) => json!({ "Ok": value }),
        Err(error) => json!({ "Err": error }),
    };
    (status, Json(body)).into_response()
}

pub(super) fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?;
    value.to_str().ok()?.strip_prefix("Bearer ")
}

impl Hub {
    pub(super) fn enter(&self, key: &str, kind: Kind) -> Option<Key> {
        if same(key, &self.token) {
            return Some(Key {
                id: String::new(),
                kind,
                name: String::new(),
                created: 0,
                seen: 0,
                own: false,
                push: None,
            });
        }
        let mut state = self.state();
        let known = state
            .keys
            .get_mut(&hash(key))
            .filter(|key| key.kind == kind)?;
        if now().saturating_sub(known.seen) > 60 {
            known.seen = now();
            drop(self.db.saw_key(known.id.clone(), known.seen));
        }
        Some(known.clone())
    }

    fn may(&self, headers: &HeaderMap) -> Option<Key> {
        let key = bearer(headers).filter(|_| is_own_page(self, headers))?;
        self.enter(key, Kind::Client)
    }

    pub(super) async fn ask_worker(&self, worker: &str, query: Query) -> Said {
        let (tell, answer) = oneshot::channel();
        let number = {
            let mut state = self.state();
            state.connections += 1;
            let number = state.connections;
            let gone = || format!("The worker {worker} is not connected.");
            let link = state.links.get(worker).ok_or_else(gone)?;
            let _ = link.say.send(ToWorker::Query { number, query });
            let id = link.id;
            state.asked.insert(number, (id, tell));
            number
        };
        match timeout(PATIENCE, answer).await {
            Ok(Ok(said)) => said,
            Ok(Err(_)) => Err("The connection to the worker was lost.".into()),
            Err(_) => {
                self.state().asked.remove(&number);
                Err("The worker took too long.".into())
            }
        }
    }

    /// Artifacts are here, whether the worker is or not.
    async fn look(&self, worker: &str, query: Query) -> Said {
        let here = match &query {
            Query::Of { session, what, .. } => {
                block_in_place(|| self.artifacts.look(session, what))
            }
            _ => None,
        };
        match here {
            Some(said) => said.map_err(|error| format!("{error:#}")),
            None => self.ask_worker(worker, query).await,
        }
    }

    pub(super) fn answered(&self, number: u64, said: Said) {
        if let Some((_, tell)) = self.state().asked.remove(&number) {
            let _ = tell.send(said);
        }
    }

    // A site has no keys of ours, so only the address that asked for it may see it.
    async fn port(self: &Shared, worker: String, port: u16, person: IpAddr) -> Said {
        let known = (worker.clone(), port, person);
        let link = {
            let state = self.state();
            if let Some(open) = state.ports.get(&known) {
                return Ok(json!(open.number));
            }
            let link = state.links.get(&worker);
            let link = link.ok_or_else(|| format!("The worker {worker} is not connected."))?;
            link.say.clone()
        };
        if self.ip.is_loopback() && !person.is_loopback() {
            let text = "The host listens on its own computer only. Start it with --listen and an \
                        address of the network to open sites on this device.";
            return Err(text.into());
        }
        let listener = TcpListener::bind((self.ip, 0)).await;
        let listener = listener.map_err(|error| error.to_string())?;
        let own = listener.local_addr().map_err(|error| error.to_string())?;
        let hub = self.clone();
        let task = tokio::spawn(async move {
            let mut open = JoinSet::new();
            loop {
                while open.try_join_next().is_some() {}
                let Ok((stream, from)) = listener.accept().await else {
                    return;
                };
                if from.ip().to_canonical() != person {
                    continue;
                }
                let number = {
                    let mut state = hub.state();
                    state.connections += 1;
                    state.connections
                };
                let (hub, link) = (hub.clone(), link.clone());
                open.spawn(async move {
                    let input = hub.pipes.add(number);
                    let say = |what| drop(link.send(ToWorker::Pipe { number, what }));
                    say(Pipe::Open(port));
                    pump(stream, input, say).await;
                    hub.pipes.drop(number);
                });
            }
        });
        let open = Port {
            number: own.port(),
            task: task.abort_handle(),
        };
        self.state().ports.insert(known, open);
        Ok(json!(own.port()))
    }

    async fn set_push(&self, own: &str, device: Option<String>) -> Said {
        let Some(push) = &self.push else {
            return Ok(Value::Null);
        };
        if let Some(device) = device.filter(|device| device.len() <= 4096) {
            let changed = {
                let mut state = self.state();
                let key = state.keys.values_mut().find(|key| key.id == own);
                key.filter(|key| key.push.as_ref() != Some(&device))
                    .map(|key| {
                        key.push = Some(device);
                        key.clone()
                    })
            };
            if let Some(key) = changed {
                let saved = self.db.change_key(&key).await;
                saved.map_err(|error| format!("{error:#}"))?;
            }
        }
        Ok(push.app.clone())
    }

    fn offer(&self, kind: Kind) -> Value {
        let offer = Offer {
            kind,
            pin: pin(),
            code: random(),
            until: now() + OFFER,
            tries: TRIES,
        };
        let url = self.address.clone();
        let link = format!("{url}/#pair={}", offer.code);
        let said = json!({
            "pin": offer.pin, "code": offer.code, "until": offer.until, "url": url, "link": link,
            "qr": svg(&link),
        });
        let mut state = self.state();
        state.offers.retain(|old| old.kind != kind);
        state.offers.push(offer);
        said
    }

    fn take_offer(&self, kind: Kind, code: &str) -> bool {
        let mut state = self.state();
        state
            .offers
            .retain(|offer| offer.until > now() && offer.tries > 0);
        let fits = |offer: &Offer| {
            offer.kind == kind && (same(&offer.pin, code) || same(&offer.code, code))
        };
        match state.offers.iter().position(fits) {
            Some(at) => {
                state.offers.remove(at);
                true
            }
            None => {
                state.offers.iter_mut().for_each(|offer| offer.tries -= 1);
                false
            }
        }
    }

    async fn pair(&self, pair: Pair) -> Said {
        let name = pair.name.trim();
        if name.is_empty() || name.len() > 200 {
            return Err("A name is missing.".into());
        }
        if pair.kind == Kind::Worker && self.state().links.contains_key(name) {
            return Err(format!(
                "A worker {name} is connected already. Give this one another name with --name."
            ));
        }
        if !self.take_offer(pair.kind, &pair.code) {
            return Err("This code is wrong or too old.".into());
        }
        let text = random();
        let key = Key {
            id: uuid::Uuid::new_v4().to_string(),
            kind: pair.kind,
            name: name.into(),
            created: now(),
            seen: now(),
            own: false,
            push: None,
        };
        let saved = self.db.add_key(hash(&text), key.clone()).await;
        saved.map_err(|error| format!("{error:#}"))?;
        self.state().keys.insert(hash(&text), key);
        Ok(json!({ "key": text }))
    }

    async fn keep(&self, kind: Kept, name: String, value: Value) -> Said {
        self.put(kind, name, value).await?;
        self.programs.renew();
        Ok(Value::Null)
    }

    async fn put(&self, kind: Kept, name: String, value: Value) -> Said {
        let good = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        if name.is_empty() || !name.chars().all(good) {
            return Err("A name has letters, digits, _ and - only.".into());
        }
        let value = value.to_string();
        let kept = self.db.put(kind.name(), name.clone(), value.clone()).await;
        kept.and_then(|()| self.state().vault.put(kind.name(), name, &value))
            .map_err(|error| format!("{error:#}"))?;
        self.tell_catalog();
        Ok(Value::Null)
    }

    async fn assign(&self, name: String, project: PathBuf, on: bool) -> Said {
        let tool = self.state().vault.tools.get(&name).cloned();
        let mut tool = tool.ok_or("This server is no longer there.")?;
        tool.assign(project, on);
        self.put(Kept::Tool, name, json!(tool)).await
    }

    async fn move_session(&self, session: String, to: &str) -> Said {
        let from = {
            let state = self.state();
            let from = state.sessions.get(&session).map(|s| s.worker.clone());
            from.ok_or("There is no such session.")?
        };
        if from == to {
            return Err("It is there already.".into());
        }
        let moved = self.carry(&session, &from, to).await;
        for worker in [&*from, to] {
            let rest = Query::Move(Move::Drop(session.clone()));
            let _ = self.ask_worker(worker, rest).await;
        }
        let own = |new: &str| {
            let state = self.state();
            let known = state.sessions.get(new);
            known.is_none_or(|session| session.worker == to)
        };
        if let Ok(Value::String(new)) = &moved
            && own(new)
            && let Err(error) = block_in_place(|| self.artifacts.copy(&session, new))
        {
            log::error!("the artifacts of a moved session stayed behind: {error:#}");
            return Err("The session was moved, but its artifacts were not.".into());
        }
        moved
    }

    async fn carry(&self, session: &str, from: &str, to: &str) -> Said {
        let files = self
            .ask_worker(from, Query::Move(Move::Pack(session.into())))
            .await?;
        for about in files.as_array().into_iter().flatten() {
            let name = about["file"].as_str().unwrap_or_default().to_owned();
            let size = about["size"].as_u64().unwrap_or_default();
            let mut at = 0;
            while at < size {
                let read = Move::Read {
                    file: name.clone().into(),
                    from: at,
                };
                let data = self.ask_worker(from, Query::Move(read)).await?;
                let data = data.as_str().unwrap_or_default().to_owned();
                let count = STANDARD.decode(&data).map_or(0, |data| data.len() as u64);
                if count == 0 {
                    return Err("The session could not be read.".into());
                }
                let write = Move::Write {
                    name: name.clone(),
                    from: at,
                    data,
                };
                self.ask_worker(to, Query::Move(write)).await?;
                at += count;
            }
        }
        let name = session.into();
        self.ask_worker(to, Query::Move(Move::Unpack { name }))
            .await
    }

    /// Takes a worker that will not come back from the list, with its sessions and its key.
    async fn forget_worker(&self, name: &str) -> Said {
        if self.state().links.contains_key(name) {
            return Err("This worker is connected.".into());
        }
        let keys: Vec<String> = {
            let state = self.state();
            let own = |key: &&Key| key.kind == Kind::Worker && key.name == name;
            let own = state.keys.values().filter(own);
            own.map(|key| key.id.clone()).collect()
        };
        for id in keys {
            self.revoke(id).await?;
        }
        let dropped = self.db.drop_commands(name.into()).await;
        dropped.map_err(|error| format!("{error:#}"))?;
        self.forget(|_, session| session.worker == name).await;
        self.state().workers.remove(name);
        self.tell_all(ToClient::NoWorker(name.into()));
        Ok(Value::Null)
    }

    fn search(&self, text: &str) -> Value {
        let wanted = text.trim().to_lowercase();
        if wanted.chars().count() < 2 {
            return json!([]);
        }
        let ids: Vec<String> = self.state().sessions.keys().cloned().collect();
        let mut found: Vec<(u64, Value)> = Vec::new();
        for id in &ids {
            // One by one, so that nobody waits until all of them were read.
            let state = self.state();
            let Some(session) = state.sessions.get(id) else {
                continue;
            };
            let hits = session.copy.items.iter().rev().filter_map(|(item, _)| {
                let said = match &item.body {
                    event::Body::User(prompt) => &prompt.text,
                    event::Body::Assistant { text } => text,
                    _ => return None,
                };
                let at = said.to_lowercase().find(&wanted)?;
                Some(json!({ "item": item.id, "text": around(said, at) }))
            });
            let hits: Vec<Value> = hits.take(3).collect();
            if !hits.is_empty() || session.row.title.to_lowercase().contains(&wanted) {
                found.push((session.row.updated, json!({ "session": id, "hits": hits })));
            }
        }
        found.sort_by_key(|(updated, _)| std::cmp::Reverse(*updated));
        found
            .into_iter()
            .take(FOUND)
            .map(|(_, found)| found)
            .collect()
    }

    async fn revoke(&self, id: String) -> Said {
        let gone = self.db.drop_key(id.clone()).await;
        gone.map_err(|error| format!("{error:#}"))?;
        let mut state = self.state();
        state.keys.retain(|_, key| key.id != id);
        state.doors.retain(|_, (key, _)| *key != id);
        // Nobody knows who has opened them. Those who may open them again.
        state.ports.clear();
        Ok(Value::Null)
    }

    async fn ticket(&self, worker: String, session: String, path: PathBuf, shared: bool) -> Said {
        let what = Of::Size(path);
        let query = Query::Of {
            session: session.clone(),
            dir: None,
            what,
        };
        let about = self.look(&worker, query).await?;
        let path = PathBuf::from(about["path"].as_str().unwrap_or_default());
        let until = now() + if shared { SHARE } else { TICKET };
        let (code, size) = (random(), about["size"].clone());
        let ticket = Ticket {
            worker,
            session,
            path,
            until,
            shared,
        };
        let saved = self.db.add_ticket(hash(&code), ticket).await;
        saved.map_err(|error| format!("{error:#}"))?;
        Ok(json!({ "path": format!("/file/{code}"), "until": until, "size": size }))
    }
}

pub(super) async fn pair(
    Host(hub): Host<Shared>,
    headers: HeaderMap,
    Json(pair): Json<Pair>,
) -> Response {
    if !is_own_page(&hub, &headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    answer(hub.pair(pair).await)
}

// Behind a proxy on this machine every request seems to come from here.
fn person(from: SocketAddr, headers: &HeaderMap) -> IpAddr {
    let ip = from.ip().to_canonical();
    let told = headers.get("x-forwarded-for").filter(|_| ip.is_loopback());
    let told = told.and_then(|value| value.to_str().ok()?.rsplit(',').next()?.trim().parse().ok());
    told.unwrap_or(ip)
}

pub(super) async fn host(
    Host(hub): Host<Shared>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(ask): Json<Ask>,
) -> Response {
    let Some(own) = hub.may(&headers) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    answer(match ask {
        Ask::Offer(kind) => Ok(hub.offer(kind)),
        Ask::Keys => {
            let mut keys: Vec<Key> = hub.state().keys.values().cloned().collect();
            keys.sort_by_key(|key| key.created);
            for key in &mut keys {
                key.own = key.id == own.id;
                key.push = None;
            }
            Ok(json!(keys))
        }
        Ask::Revoke(id) => hub.revoke(id).await,
        Ask::Push(device) => hub.set_push(&own.id, device).await,
        Ask::Ticket {
            worker,
            session,
            path,
            shared,
        } => hub.ticket(worker, session, path, shared).await,
        Ask::Vault => {
            let state = hub.state();
            let (vault, uses) = (&state.vault, &state.vault.uses);
            let titled = uses.iter().map(|used| {
                let title = state.sessions.get(&used.session).map(|s| &s.row.title);
                json!({ "secret": used.secret, "by": used.by, "time": used.time,
                    "session": used.session, "title": title })
            });
            let secrets = vault.secrets.iter().map(|(name, secret)| {
                (
                    name.clone(),
                    json!({ "sites": secret.sites, "header": secret.header,
                    "give": secret.give, "projects": secret.projects }),
                )
            });
            Ok(json!({
                "tools": vault.tools, "skills": vault.skills,
                "secrets": secrets.collect::<serde_json::Map<_, _>>(),
                "uses": titled.collect::<Vec<_>>(),
            }))
        }
        Ask::SetTool(name, tool) => hub.keep(Kept::Tool, name, json!(tool)).await,
        Ask::Assign(name, project, on) => hub.assign(name, project, on).await,
        Ask::SetSkill(name, skill) => hub.keep(Kept::Skill, name, json!(skill)).await,
        Ask::SetSecret(name, mut secret) => {
            let _alone = SECRETS.lock().await;
            // The value never comes back to a client, so one that changes the rest leaves it out.
            if secret.value.is_empty()
                && let Some(old) = hub.state().vault.secrets.get(&name)
            {
                secret.value.clone_from(&old.value);
            }
            hub.keep(Kept::Secret, name, json!(secret)).await
        }
        Ask::SameSecret(name, value) => {
            let state = hub.state();
            let known = state.vault.secrets.get(&name);
            Ok(json!(known.is_some_and(|known| known.value == value)))
        }
        Ask::AddSecrets(all) => {
            let _alone = SECRETS.lock().await;
            let (mut taken, mut new) = (Vec::new(), Vec::new());
            for (name, secret, replace) in all {
                match hub.state().vault.secrets.get(&name) {
                    Some(old) if !replace || old.projects != secret.projects => {
                        let reaches = match secret.projects.as_slice() {
                            [] => old.projects.is_empty(),
                            some => some.iter().all(|own| is_for(&old.projects, own)),
                        };
                        if !reaches || old.value != secret.value {
                            taken.push(name);
                        }
                    }
                    _ => new.push((name, secret)),
                }
            }
            if !taken.is_empty() {
                new.clear();
            }
            let mut said = Ok(json!(taken));
            for (name, secret) in new {
                if let Err(error) = hub.keep(Kept::Secret, name, json!(secret)).await {
                    said = Err(error);
                    break;
                }
            }
            said
        }
        Ask::Drop(kind, name) => {
            let _alone = SECRETS.lock().await;
            let gone = hub.db.drop_thing(kind.name(), name.clone()).await;
            {
                let vault = &mut hub.state().vault;
                match kind {
                    Kept::Tool => drop(vault.tools.remove(&name)),
                    Kept::Skill => drop(vault.skills.remove(&name)),
                    Kept::Secret => drop(vault.secrets.remove(&name)),
                }
            }
            hub.programs.renew();
            hub.tell_catalog();
            gone.map(|()| Value::Null)
                .map_err(|error| format!("{error:#}"))
        }
        Ask::Search(text) => Ok(block_in_place(|| hub.search(&text))),
        Ask::Artifacts(session) => {
            let all = block_in_place(|| hub.artifacts.list(&session));
            all.map(|all| json!(all))
                .map_err(|error| format!("{error:#}"))
        }
        Ask::Forget(worker) => hub.forget_worker(&worker).await,
        Ask::Move { session, to } => hub.move_session(session, &to).await,
        Ask::Port { worker, port } => hub.port(worker, port, person(from, &headers)).await,
    })
}

pub(super) async fn hook(
    Host(hub): Host<Shared>,
    Segment((worker, code)): Segment<(String, String)>,
    body: String,
) -> StatusCode {
    match hub.ask_worker(&worker, Query::Hook { code, body }).await {
        Ok(_) => StatusCode::OK,
        Err(_) => StatusCode::NOT_FOUND,
    }
}

pub(super) async fn worker(
    Host(hub): Host<Shared>,
    Segment(name): Segment<String>,
    headers: HeaderMap,
    Json(query): Json<Query>,
) -> Response {
    if hub.may(&headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    answer(hub.look(&name, query).await)
}

fn range(headers: &HeaderMap, size: u64) -> Option<(u64, u64)> {
    let text = headers.get(header::RANGE)?.to_str().ok()?;
    let (from, to) = text.strip_prefix("bytes=")?.split_once('-')?;
    let from = from.parse().ok()?;
    let to = if to.is_empty() {
        size.checked_sub(1)?
    } else {
        to.parse().ok()?
    };
    (from <= to && from < size).then(|| (from, to.min(size - 1) + 1))
}

pub(super) async fn file(
    Host(hub): Host<Shared>,
    Segment(code): Segment<String>,
    headers: HeaderMap,
) -> Response {
    let Ok(Some(ticket)) = hub.db.ticket(hash(&code)).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if ticket.until < now() {
        return StatusCode::GONE.into_response();
    }
    let of = |what| Query::Of {
        session: ticket.session.clone(),
        dir: None,
        what,
    };
    let size = match hub
        .look(&ticket.worker, of(Of::Size(ticket.path.clone())))
        .await
    {
        Ok(about) => about["size"].as_u64().unwrap_or_default(),
        // It names folders of the worker, and whoever has the link may be a stranger.
        Err(error) => {
            log::warn!("a shared file could not be read: {error}");
            return StatusCode::NOT_FOUND.into_response();
        }
    };
    let part = range(&headers, size);
    let (from, to) = part.unwrap_or((0, size));
    let begin = (hub.clone(), ticket.clone(), from);
    let parts = stream::try_unfold(begin, move |(hub, ticket, at)| async move {
        if at >= to {
            return Ok(None);
        }
        let what = Of::Read {
            path: ticket.path.clone(),
            from: at,
        };
        let query = Query::Of {
            session: ticket.session.clone(),
            dir: None,
            what,
        };
        let said = hub.look(&ticket.worker, query).await;
        let said = said.map_err(std::io::Error::other)?;
        let data = STANDARD.decode(said["data"].as_str().unwrap_or_default());
        let mut data = data.map_err(std::io::Error::other)?;
        data.truncate((to - at).min(PART) as usize);
        if data.is_empty() {
            return Err(std::io::Error::other("the file became shorter"));
        }
        let next = at + data.len() as u64;
        std::io::Result::Ok(Some((Bytes::from(data), (hub, ticket, next))))
    });
    let name = ticket
        .path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let encoded: String = name
        .bytes()
        .map(|b| match b {
            b if b.is_ascii_alphanumeric() || b"-_.".contains(&b) => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect();
    let mut response = Body::from_stream(parts).into_response();
    let mut set = |name: header::HeaderName, value: String| {
        if let Ok(value) = HeaderValue::from_str(&value) {
            response.headers_mut().insert(name, value);
        }
    };
    set(header::CONTENT_TYPE, "application/octet-stream".into());
    set(
        header::CONTENT_DISPOSITION,
        format!("attachment; filename*=UTF-8''{encoded}"),
    );
    set(header::CONTENT_LENGTH, (to - from).to_string());
    set(header::ACCEPT_RANGES, "bytes".into());
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff".into());
    set(header::CACHE_CONTROL, "no-store".into());
    if part.is_some() {
        set(
            header::CONTENT_RANGE,
            format!("bytes {from}-{}/{size}", to - 1),
        );
        *response.status_mut() = StatusCode::PARTIAL_CONTENT;
    }
    response
}

#[derive(Deserialize)]
struct Hello {
    token: String,
    worker: String,
}

pub(super) async fn terminal(
    Host(hub): Host<Shared>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !is_own_page(&hub, &headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    upgrade.on_upgrade(move |socket| async move {
        let (mut out, mut input) = socket.split();
        let Some(Hello { token, worker }) = hear(&mut input, SILENCE).await else {
            return;
        };
        let Some(key) = hub.enter(&token, Kind::Client) else {
            return;
        };
        let (show, mut shown) = unbounded_channel::<Shown>();
        let (door, revoked) = oneshot::channel::<()>();
        let (viewer, link) = {
            let mut state = hub.state();
            state.connections += 1;
            let viewer = state.connections;
            let Some(Link { id, say, .. }) = state.links.get(&worker) else {
                return;
            };
            let (id, say) = (*id, say.clone());
            state.viewers.insert(viewer, (id, show));
            state.doors.insert(viewer, (key.id, door));
            (viewer, say)
        };
        let mut beat = tokio::time::interval(BEAT);
        let tell = async {
            loop {
                let sent = tokio::select! {
                    what = shown.recv() => match what {
                        Some(what) => say(&mut out, &what).await,
                        None => return,
                    },
                    _ = beat.tick() => say(&mut out, &"beat").await,
                };
                if sent.is_err() {
                    return;
                }
            }
        };
        let listen = async {
            while let Some(what) = hear::<Option<Term>>(&mut input, SILENCE).await {
                if let Some(what) = what {
                    let _ = link.send(ToWorker::Terminal { viewer, what });
                }
            }
        };
        tokio::select! {
            () = tell => {}
            () = listen => {}
            _ = revoked => {}
        }
        let mut state = hub.state();
        state.viewers.remove(&viewer);
        state.doors.remove(&viewer);
        let _ = link.send(ToWorker::Terminal {
            viewer,
            what: Term::Leave,
        });
    })
}
