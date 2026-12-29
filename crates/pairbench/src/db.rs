use crate::feed::{Copy, Place};
use crate::host::api::{Key, Ticket};
use crate::wire::Answer;
use anyhow::{Context as _, Result, ensure};
use debil_core::event::Item;
use debil_core::session::Head;
use debil_core::store::now;
use rusqlite::{Connection, OptionalExtension as _, params};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use tokio::sync::oneshot;

const VERSION: i64 = 2;
const SCHEMA: &str = "
    CREATE TABLE about (host TEXT NOT NULL);
    CREATE TABLE sessions (
        id TEXT PRIMARY KEY, worker TEXT NOT NULL, epoch TEXT NOT NULL, number INTEGER NOT NULL,
        head TEXT NOT NULL
    );
    CREATE TABLE items (
        session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, place INTEGER NOT NULL,
        item TEXT NOT NULL, PRIMARY KEY (session, place)
    ) WITHOUT ROWID;
    CREATE TABLE commands (
        number INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE, worker TEXT NOT NULL,
        what TEXT NOT NULL, answer TEXT
    );
    CREATE TABLE keys (hash TEXT PRIMARY KEY, id TEXT NOT NULL UNIQUE, about TEXT NOT NULL, seen INTEGER NOT NULL);
    CREATE TABLE tickets (hash TEXT PRIMARY KEY, about TEXT NOT NULL, until INTEGER NOT NULL);
    CREATE INDEX open_commands ON commands (worker) WHERE answer IS NULL;
";

const THINGS: &str = "
    CREATE TABLE things (
        kind TEXT NOT NULL, name TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (kind, name)
    ) WITHOUT ROWID;
";

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

#[derive(Clone)]
pub struct Db(mpsc::Sender<Job>);

pub struct Saved {
    pub id: String,
    pub worker: String,
    pub place: Place,
    pub head: Box<Head>,
    pub items: Vec<Item>,
}

pub struct Changes {
    pub id: String,
    pub worker: String,
    pub place: Place,
    pub head: String,
    pub items: Vec<(usize, String)>,
    pub count: usize,
}

impl Changes {
    pub fn of(id: &str, worker: &str, place: &Place, copy: &Copy, saved: u64) -> Option<Self> {
        let new = copy
            .items
            .iter()
            .enumerate()
            .filter(|(_, (_, at))| *at > saved);
        Some(Self {
            id: id.into(),
            worker: worker.into(),
            place: place.clone(),
            head: serde_json::to_string(copy.head.as_ref()?).ok()?,
            items: new
                .filter_map(|(n, (item, _))| Some((n, serde_json::to_string(item).ok()?)))
                .collect(),
            count: copy.items.len(),
        })
    }
}

pub struct Command {
    pub number: u64,
    pub new: bool,
    pub answer: Option<Answer>,
}

impl Db {
    pub fn open(path: &Path) -> Result<(Self, String, Vec<Saved>)> {
        let mut db = Connection::open(path).with_context(|| path.display().to_string())?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;",
        )?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        ensure!(
            version <= VERSION,
            "{} was written by a newer version",
            path.display()
        );
        if (1..VERSION).contains(&version) {
            let copy = path.with_extension(format!("db.{version}"));
            let _ = std::fs::remove_file(&copy);
            db.execute("VACUUM INTO ?1", [copy.to_string_lossy()])?;
        }
        if version == 1 {
            let change = db.transaction()?;
            change.execute_batch(THINGS)?;
            change.pragma_update(None, "user_version", VERSION)?;
            change.commit()?;
        }
        if version == 0 {
            let change = db.transaction()?;
            change.execute_batch(SCHEMA)?;
            change.execute_batch(THINGS)?;
            change.execute(
                "INSERT INTO about VALUES (?1)",
                [uuid::Uuid::new_v4().to_string()],
            )?;
            change.pragma_update(None, "user_version", VERSION)?;
            change.commit()?;
        }
        let host = db.query_row("SELECT host FROM about", [], |row| row.get(0))?;
        let sessions = load(&db)?;
        let (jobs, queue) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("database".into())
            .spawn(move || queue.into_iter().for_each(|job| job(&mut db)))?;
        Ok((Self(jobs), host, sessions))
    }

    fn run<T, W>(&self, work: W) -> impl Future<Output = Result<T>> + use<T, W>
    where
        T: Send + 'static,
        W: FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let job: Job = Box::new(move |db| drop(tx.send(work(db))));
        let sent = self.0.send(job);
        async move {
            sent.ok().context("the database is closed")?;
            Ok(rx.await.context("the database is closed")??)
        }
    }

    pub fn save(&self, changes: Vec<Changes>) -> impl Future<Output = Result<()>> + use<> {
        self.run(move |db| {
            let all = db.transaction()?;
            for c in &changes {
                all.prepare_cached(
                    "INSERT INTO sessions VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (id) DO UPDATE SET
                     worker = ?2, epoch = ?3, number = ?4, head = ?5",
                )?
                .execute(params![c.id, c.worker, c.place.epoch, c.place.number as i64, c.head])?;
                all.prepare_cached("DELETE FROM items WHERE session = ?1 AND place >= ?2")?
                    .execute(params![c.id, c.count as i64])?;
                let mut put =
                    all.prepare_cached("INSERT OR REPLACE INTO items VALUES (?1, ?2, ?3)")?;
                for (place, item) in &c.items {
                    put.execute(params![c.id, *place as i64, item])?;
                }
            }
            all.commit()
        })
    }

    pub fn forget(&self, id: String) -> impl Future<Output = Result<()>> + use<> {
        self.run(move |db| {
            db.execute("DELETE FROM sessions WHERE id = ?1", [id])
                .map(drop)
        })
    }

    pub async fn keys(&self) -> Result<Vec<(String, Key)>> {
        let rows: Vec<(String, String, i64)> = self
            .run(|db| {
                let mut all = db.prepare("SELECT hash, about, seen FROM keys")?;
                all.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                    .collect()
            })
            .await?;
        rows.into_iter()
            .map(|(hash, about, seen)| {
                let key: Key = serde_json::from_str(&about)?;
                Ok((
                    hash,
                    Key {
                        seen: seen as u64,
                        ..key
                    },
                ))
            })
            .collect()
    }

    pub async fn add_key(&self, hash: String, key: Key) -> Result<()> {
        let about = serde_json::to_string(&key)?;
        self.run(move |db| {
            db.execute(
                "INSERT INTO keys VALUES (?1, ?2, ?3, ?4)",
                params![hash, key.id, about, key.seen as i64],
            )
            .map(drop)
        })
        .await
    }

    pub fn saw_key(&self, id: String, seen: u64) -> impl Future<Output = Result<()>> + use<> {
        self.run(move |db| {
            db.execute(
                "UPDATE keys SET seen = ?2 WHERE id = ?1",
                params![id, seen as i64],
            )
            .map(drop)
        })
    }

    pub async fn change_key(&self, key: &Key) -> Result<()> {
        let (id, about) = (key.id.clone(), serde_json::to_string(key)?);
        self.run(move |db| {
            db.execute(
                "UPDATE keys SET about = ?2 WHERE id = ?1",
                params![id, about],
            )
            .map(drop)
        })
        .await
    }

    pub async fn drop_key(&self, id: String) -> Result<()> {
        self.run(move |db| db.execute("DELETE FROM keys WHERE id = ?1", [id]).map(drop))
            .await
    }

    pub async fn add_ticket(&self, hash: String, ticket: Ticket) -> Result<()> {
        let about = serde_json::to_string(&ticket)?;
        self.run(move |db| {
            db.execute("DELETE FROM tickets WHERE until < ?1", [now() as i64])?;
            db.execute(
                "INSERT INTO tickets VALUES (?1, ?2, ?3)",
                params![hash, about, ticket.until as i64],
            )
            .map(drop)
        })
        .await
    }

    pub async fn ticket(&self, hash: String) -> Result<Option<Ticket>> {
        let about: Option<String> = self
            .run(move |db| {
                db.query_row("SELECT about FROM tickets WHERE hash = ?1", [hash], |row| {
                    row.get(0)
                })
                .optional()
            })
            .await?;
        Ok(about
            .map(|about| serde_json::from_str(&about))
            .transpose()?)
    }

    pub async fn things(&self) -> Result<Vec<(String, String, String)>> {
        self.run(|db| {
            let mut all = db.prepare("SELECT kind, name, value FROM things")?;
            all.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect()
        })
        .await
    }

    pub async fn put(&self, kind: &'static str, name: String, value: String) -> Result<()> {
        self.run(move |db| {
            db.execute(
                "INSERT OR REPLACE INTO things VALUES (?1, ?2, ?3)",
                params![kind, name, value],
            )
            .map(drop)
        })
        .await
    }

    pub async fn drop_thing(&self, kind: &'static str, name: String) -> Result<()> {
        self.run(move |db| {
            db.execute(
                "DELETE FROM things WHERE kind = ?1 AND name = ?2",
                params![kind, name],
            )
            .map(drop)
        })
        .await
    }

    pub async fn copy_to(&self, path: PathBuf) -> Result<()> {
        self.run(move |db| {
            db.execute("VACUUM INTO ?1", [path.to_string_lossy()])
                .map(drop)
        })
        .await
    }

    pub async fn accept(&self, id: String, worker: String, what: String) -> Result<Command> {
        self.run(move |db| {
            let new = db.execute(
                "INSERT OR IGNORE INTO commands (id, worker, what) VALUES (?1, ?2, ?3)",
                params![id, worker, what],
            )?;
            db.query_row(
                "SELECT number, answer FROM commands WHERE id = ?1",
                [id],
                |row| {
                    let answer: Option<String> = row.get(1)?;
                    Ok(Command {
                        number: row.get::<_, i64>(0)? as u64,
                        new: new > 0,
                        answer: answer.and_then(|a| serde_json::from_str(&a).ok()),
                    })
                },
            )
        })
        .await
    }

    pub async fn highest(&self) -> Result<u64> {
        self.run(|db| {
            let known = db.query_row(
                "SELECT seq FROM sqlite_sequence WHERE name = 'commands'",
                [],
                |row| row.get::<_, i64>(0),
            );
            Ok(known.optional()?.unwrap_or_default() as u64)
        })
        .await
    }

    pub async fn drop_commands(&self, worker: String) -> Result<()> {
        self.run(move |db| {
            db.execute(
                "DELETE FROM commands WHERE worker = ?1 AND answer IS NULL",
                [worker],
            )
            .map(drop)
        })
        .await
    }

    pub async fn open_commands(&self, worker: String, sent: u64) -> Result<Vec<(u64, String)>> {
        self.run(move |db| {
            let mut all = db.prepare_cached(
                "SELECT number, what FROM commands WHERE worker = ?1 AND answer IS NULL AND number > ?2
                 ORDER BY number",
            )?;
            all.query_map(params![worker, sent as i64], |row| Ok((row.get::<_, i64>(0)? as u64, row.get(1)?)))?.collect()
        })
        .await
    }

    pub async fn done(&self, number: u64, answer: Answer) -> Result<Option<String>> {
        self.run(move |db| {
            // The text can hold a secret or a long message, and nobody reads it again.
            db.query_row(
                "UPDATE commands SET answer = ?2, what = '' WHERE number = ?1 AND answer IS NULL RETURNING id",
                params![number as i64, serde_json::to_string(&answer).unwrap_or_default()],
                |row| row.get(0),
            )
            .optional()
        })
        .await
    }
}

fn load(db: &Connection) -> Result<Vec<Saved>> {
    let mut sessions = db.prepare("SELECT id, worker, epoch, number, head FROM sessions")?;
    let mut items = db.prepare("SELECT item FROM items WHERE session = ?1 ORDER BY place")?;
    let mut rows = sessions.query([])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let texts: Vec<String> = items
            .query_map([&id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let head: String = row.get(4)?;
        all.push(Saved {
            worker: row.get(1)?,
            place: Place {
                epoch: row.get(2)?,
                number: row.get::<_, i64>(3)? as u64,
            },
            head: serde_json::from_str(&head).with_context(|| format!("session {id}"))?,
            items: (texts.iter().map(|t| serde_json::from_str(t)))
                .collect::<serde_json::Result<_>>()
                .with_context(|| format!("session {id}"))?,
            id,
        });
    }
    Ok(all)
}
