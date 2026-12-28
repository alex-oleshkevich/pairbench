//! Runs a program in a debugger, for a person and for an agent, who see and move the same one.
//!
//! The debuggers speak the Debug Adapter Protocol. Its types come from `dapts`. The engine is
//! where the program is: here, or in `debil-server` on another computer.

mod engine;
mod hub;
pub mod plan;

pub use engine::{run, serve};
pub use hub::{Hub, NAME, QUESTION, Variable, card, definition, is_block, only_looks, subject, targets, tests, told};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

/// A place where the program stops, or says something.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Point {
    /// Counted from 1.
    pub line: u32,
    pub off: bool,
    /// Stops only if this is true.
    pub condition: String,
    /// Stops only the time that this says, such as `5` or `>= 5`.
    pub hits: String,
    /// Prints this instead of stopping. What is in `{}` is worked out.
    pub message: String,
    /// An agent put it there.
    pub agent: bool,
}

/// What the debugger made of a point.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Placed {
    pub verified: bool,
    /// Where it is, if not on its own line.
    pub line: Option<u32>,
    pub why: String,
}

/// Whether a program can stop in a file like this.
pub fn takes_points(file: &std::path::Path) -> bool {
    let ending = file.extension().and_then(|e| e.to_str()).unwrap_or_default();
    [
        "py", "pyw", "rs", "go", "c", "h", "cc", "cpp", "cxx", "hh", "hpp", "hxx", "js", "mjs", "cjs",
        "jsx", "ts", "mts", "cts", "tsx", "vue", "svelte",
    ]
    .contains(&ending)
}

pub type Points = BTreeMap<PathBuf, Vec<Point>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Off,
    /// Cargo makes the program.
    Building,
    Starting,
    Running,
    Paused,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub id: u64,
    pub name: String,
    pub path: Option<PathBuf>,
    pub line: u32,
    pub column: u32,
    /// Not code of the person.
    pub dim: bool,
}

/// A kind of exception the debugger can stop at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trap {
    pub id: String,
    pub name: String,
    pub on: bool,
}

/// How the debugger stands.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub state: State,
    pub command: String,
    pub kind: Option<plan::Kind>,
    /// Why it stopped, in words.
    pub reason: String,
    pub threads: Vec<(u64, String)>,
    pub thread: Option<u64>,
    pub frames: Vec<Frame>,
    /// The one that is looked at.
    pub frame: Option<u64>,
    pub placed: BTreeMap<PathBuf, Vec<Placed>>,
    pub traps: Vec<Trap>,
    /// How it ended.
    pub code: Option<i64>,
    pub error: Option<String>,
    /// A program that has to be fetched first, by its id.
    pub missing: Option<String>,
    pub can_set: bool,
    /// Grows with every stop, since what was known about variables is over then.
    pub stops: u64,
}

impl Look {
    pub fn is_on(&self) -> bool {
        self.state != State::Off
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Continue,
    Pause,
    Over,
    Into,
    Out,
}

/// What the engine is told.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    Points(PathBuf, Vec<Point>),
    /// The ids of the traps that are on.
    Traps(Vec<String>),
    Step(Step),
    Thread(u64),
    Frame(u64),
    /// Any request of the protocol. The answer comes with this number.
    Ask(u64, String, Value),
    Stop,
}

/// Where the engine begins.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Start {
    pub command: String,
    pub folder: PathBuf,
    pub points: Points,
    /// The exceptions to stop at. The debugger decides for a kind that is not here.
    pub traps: HashMap<plan::Kind, Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Voice {
    Output,
    Error,
    /// The debugger and not the program.
    Debugger,
    /// What a person typed.
    Typed,
}

/// What the engine tells.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum News {
    Look(Box<Look>),
    Said(Voice, String),
    Answer(u64, Result<Value, String>),
}
