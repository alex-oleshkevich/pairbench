use crate::feed::{Place, Step};
use crate::look::Query;
use crate::terminal::{Shown, Term};
use crate::tunnel::Pipe;
use crate::vault::{Catalog, Fetch, Part};
use debil_core::server::{Ask, News, Own};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::time::Duration;

pub const BEAT: Duration = Duration::from_secs(10);
pub const SILENCE: Duration = Duration::from_secs(25);

const PACKED: usize = 64 * 1024;
/// Of a message once it is unpacked.
pub const LARGEST: usize = 256 * 1024 * 1024;

pub type Answer = Result<String, String>;

pub fn packed(text: &str) -> Option<Vec<u8>> {
    if text.len() < PACKED {
        return None;
    }
    let mut small = GzEncoder::new(Vec::new(), Compression::fast());
    small.write_all(text.as_bytes()).ok()?;
    small.finish().ok()
}

pub fn unpacked(small: &[u8]) -> std::io::Result<String> {
    let mut text = String::new();
    GzDecoder::new(small)
        .take(LARGEST as u64)
        .read_to_string(&mut text)?;
    Ok(text)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Client,
    Worker,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Ask(Ask),
    Own(Own),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentInfo {
    pub id: String,
    pub name: String,
    pub installed: bool,
    /// It has modes of its own instead of ours.
    #[serde(default)]
    pub own_modes: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkerInfo {
    pub name: String,
    pub agents: Vec<AgentInfo>,
    pub projects: Vec<PathBuf>,
    /// Runs of workflows that wait for a person.
    #[serde(default)]
    pub waiting: usize,
    #[serde(default)]
    pub online: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FromWorker {
    Hello {
        token: String,
        worker: WorkerInfo,
    },
    Worker(WorkerInfo),
    Step(Step),
    Gone(String),
    Done {
        number: u64,
        answer: Answer,
    },
    News(News),
    Found {
        number: u64,
        answer: Result<serde_json::Value, String>,
    },
    Terminal {
        viewer: u64,
        what: Shown,
    },
    Pipe {
        number: u64,
        what: Pipe,
    },
    Fetch {
        number: u64,
        what: Fetch,
    },
    /// A piece of it has arrived where it goes, so that another one may follow.
    Taken(u64),
    /// Nobody waits for the rest of it.
    Leave(u64),
    Reveal {
        number: u64,
        session: String,
        name: String,
    },
    Beat,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToWorker {
    Welcome {
        host: String,
        places: HashMap<String, Place>,
        /// The number of the last command. It is a smaller one after a backup was put back.
        highest: u64,
    },
    Do {
        number: u64,
        what: What,
    },
    Looking(HashSet<String>),
    Noted(u64),
    Query {
        number: u64,
        query: Query,
    },
    Terminal {
        viewer: u64,
        what: Term,
    },
    Pipe {
        number: u64,
        what: Pipe,
    },
    Again {
        session: String,
        place: Place,
    },
    Catalog(Catalog),
    Fetched {
        number: u64,
        what: Part,
    },
    Revealed {
        number: u64,
        value: Answer,
    },
    /// The key is not right any more.
    Refused,
    Beat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Waiting,
    Failed,
    Ready,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub id: String,
    pub worker: String,
    pub title: String,
    pub agent: String,
    pub project: PathBuf,
    pub branch: Option<String>,
    pub state: State,
    pub unread: bool,
    pub archived: bool,
    pub updated: u64,
    pub folder: Option<String>,
    pub beside: Option<String>,
    /// The session that started this one.
    #[serde(default)]
    pub parent: Option<String>,
    pub pull: Option<debil_core::pull::Badge>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FromClient {
    Hello {
        token: String,
    },
    Watch(HashMap<String, Place>),
    Command {
        id: String,
        worker: String,
        what: What,
    },
    Beat,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToClient {
    List {
        workers: BTreeMap<String, WorkerInfo>,
        sessions: Vec<Row>,
    },
    Worker(WorkerInfo),
    NoWorker(String),
    Row(Row),
    Gone(String),
    Step(Step),
    Accepted(String),
    Done {
        id: String,
        answer: Answer,
    },
    News {
        worker: String,
        news: News,
    },
    Refused(String),
    Beat,
}
