use crate::feed::{Place, Step};
use crate::look::Query;
use crate::terminal::{Shown, Term};
use crate::tidy::Compact;
use crate::tunnel::Pipe;
use crate::vault::{Catalog, Fetch, Part};
use debil_core::server::{Ask, News, Own};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::time::Duration;

pub const BEAT: Duration = Duration::from_secs(10);
pub const SILENCE: Duration = Duration::from_secs(25);

const PACKED: usize = 64 * 1024;
const PIECE: usize = 32 * 1024;
/// What the system may hold back per connection; more would delay everything that comes after it.
#[cfg(target_os = "linux")]
const UNSENT: u32 = 64 * 1024;
/// Of a message once it is unpacked.
pub const LARGEST: usize = 256 * 1024 * 1024;

pub type Answer = Result<String, String>;

/// A large message as gzip in pieces, because on a slow line a whole one would look like silence.
/// Only the last piece is shorter than `PIECE`.
pub fn packed(text: &str) -> Option<Vec<Vec<u8>>> {
    if text.len() < PACKED {
        return None;
    }
    let mut small = GzEncoder::new(Vec::new(), Compression::fast());
    small.write_all(text.as_bytes()).ok()?;
    let small = small.finish().ok()?;
    let mut pieces: Vec<Vec<u8>> = small.chunks(PIECE).map(<[u8]>::to_vec).collect();
    if small.len().is_multiple_of(PIECE) {
        pieces.push(Vec::new());
    }
    Some(pieces)
}

pub fn prompt(stream: &tokio::net::TcpStream) {
    let _ = stream.set_nodelay(true);
    #[cfg(target_os = "linux")]
    let _ = socket2::SockRef::from(stream).set_tcp_notsent_lowat(UNSENT);
}

pub enum Frame {
    Text(String),
    Piece(Vec<u8>),
}

/// What waits to be sent. Small messages go in between the pieces of a large one, except those
/// about the same thing.
#[derive(Default)]
pub struct Outbox {
    quick: VecDeque<(Option<String>, String)>,
    slow: VecDeque<(Option<String>, Frame)>,
}

impl Outbox {
    pub fn add(&mut self, about: Option<&str>, message: &impl Serialize) {
        let text = serde_json::to_string(message).expect("plain data");
        let frames = match packed(&text) {
            Some(pieces) => pieces.into_iter().map(Frame::Piece).collect(),
            None if self
                .slow
                .iter()
                .any(|(own, _)| about.is_some() && own.as_deref() == about) =>
            {
                vec![Frame::Text(text)]
            }
            None => return self.quick.push_back((about.map(String::from), text)),
        };
        let about = about.map(String::from);
        let frames = frames.into_iter().map(|frame| (about.clone(), frame));
        self.slow.extend(frames);
    }

    pub fn holds(&self, about: &str) -> bool {
        let quick = self.quick.iter().map(|(own, _)| own);
        let mut all = quick.chain(self.slow.iter().map(|(own, _)| own));
        all.any(|own| own.as_deref() == Some(about))
    }

    pub fn pop(&mut self) -> Option<Frame> {
        let quick = self.quick.pop_front().map(|(_, text)| Frame::Text(text));
        quick.or_else(|| Some(self.slow.pop_front()?.1))
    }

    pub fn is_empty(&self) -> bool {
        self.quick.is_empty() && self.slow.is_empty()
    }
}

#[derive(Default)]
pub struct Pieces(Vec<u8>);

impl Pieces {
    pub fn add(&mut self, piece: &[u8]) -> Option<std::io::Result<String>> {
        self.0.extend_from_slice(piece);
        if piece.len() == PIECE && self.0.len() < LARGEST {
            return None;
        }
        let mut text = String::new();
        let small = std::mem::take(&mut self.0);
        let mut all = GzDecoder::new(&small[..]).take(LARGEST as u64);
        Some(all.read_to_string(&mut text).map(|_| text))
    }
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
    /// It reads a long conversation at full price once it has rested for an hour.
    #[serde(default)]
    pub cools: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkerInfo {
    pub name: String,
    pub agents: Vec<AgentInfo>,
    pub projects: Vec<PathBuf>,
    /// Runs of workflows that wait for a person.
    #[serde(default)]
    pub waiting: usize,
    /// Runs of workflows that failed and that nobody has looked at.
    #[serde(default)]
    pub failed: usize,
    /// Projects that an emulator is of use for.
    #[serde(default)]
    pub android: Vec<PathBuf>,
    #[serde(default)]
    pub compact: Compact,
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
        /// The worker was started again and has to know what to cover.
        #[serde(default)]
        again: bool,
    },
    Beat,
}

impl FromWorker {
    pub fn about(&self) -> Option<String> {
        match self {
            Self::Worker(_) => Some("worker".into()),
            Self::Step(step) => Some(step.update.session.clone()),
            // The answer names a new session, which has to be known by then.
            Self::Gone(session)
            | Self::Done {
                answer: Ok(session),
                ..
            } => Some(session.clone()),
            Self::Terminal { viewer, .. } => Some(format!("viewer {viewer}")),
            Self::Pipe { number, .. } => Some(format!("pipe {number}")),
            _ => None,
        }
    }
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
    /// Commands that go on after the turn.
    #[serde(default)]
    pub commands: usize,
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
        #[serde(default)]
        version: String,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_make_the_whole_again() {
        assert!(packed("short").is_none());
        let noise = |n: usize| -> String {
            let mut x = 7u32;
            let next = |_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                char::from(b' ' + (x >> 24) as u8 % 90)
            };
            (0..n).map(next).collect()
        };
        let mut pieces = Pieces::default();
        for text in [noise(300_000), "a".repeat(PACKED)] {
            let sent = packed(&text).unwrap();
            let (last, first) = sent.split_last().unwrap();
            assert!(first.iter().all(|piece| pieces.add(piece).is_none()));
            assert_eq!(pieces.add(last).unwrap().unwrap(), text);
        }
    }

    #[test]
    fn small_messages_pass_a_large_one_about_something_else() {
        let mut out = Outbox::default();
        let large: String = (0..200_000u32)
            .map(|n| format!("{:x}", n.wrapping_mul(n) % 7919))
            .collect();
        out.add(Some("a"), &large);
        assert!(out.holds("a") && !out.holds("b"));
        let first = out.pop();
        assert!(matches!(first, Some(Frame::Piece(_))));
        out.add(Some("a"), &"later");
        out.add(Some("b"), &"now");
        assert!(out.holds("b"));
        out.add(None, &"also now");
        let mut texts = vec![];
        let mut pieces = Pieces::default();
        let Some(Frame::Piece(first)) = first else {
            return;
        };
        assert!(pieces.add(&first).is_none());
        while let Some(frame) = out.pop() {
            match frame {
                Frame::Text(text) => texts.push(text),
                Frame::Piece(piece) => texts.extend(pieces.add(&piece).map(|_| "large".into())),
            }
        }
        assert_eq!(texts, ["\"now\"", "\"also now\"", "large", "\"later\""]);
        assert!(out.is_empty() && !out.holds("a"));
    }
}
