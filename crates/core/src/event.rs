//! The one event model every provider is translated into.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

const SECRETS: &str = "\n\n`@secret:NAME` above stands for a secret that is kept outside the conversation. Never write \
    the mention itself into a file or a command: the program would get it in place of the value. Call the tool \
    `secret` of the MCP server `pairbench` with this NAME first (search for the tool if you do not see it), and use \
    what it gives.";

/// What a person sends: text and pictures.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedPrompt")]
pub struct Prompt {
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<PathBuf>,
    /// What `@` and `/` in the text stand for. The agent gets it, the transcript hides it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub context: String,
    /// Work goes on until this is met, from the turn that begins with this message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
}

/// Older versions saved only the text.
#[derive(Deserialize)]
#[serde(untagged)]
enum SavedPrompt {
    Text(String),
    Full {
        text: String,
        #[serde(default)]
        images: Vec<PathBuf>,
        #[serde(default)]
        context: String,
        #[serde(default)]
        goal: Option<String>,
    },
}

impl From<SavedPrompt> for Prompt {
    fn from(saved: SavedPrompt) -> Self {
        match saved {
            SavedPrompt::Text(text) => text.into(),
            SavedPrompt::Full {
                text,
                images,
                context,
                goal,
            } => Self {
                text,
                images,
                context,
                goal,
            },
        }
    }
}

impl From<String> for Prompt {
    fn from(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

impl From<&str> for Prompt {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl Prompt {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.images.is_empty() && self.context.is_empty()
    }

    /// As the agent gets it.
    pub fn full(&self) -> Self {
        let mut text = format!("{}{}", self.text, self.context);
        // Only what the person wrote: the context may hold an issue of a stranger.
        // Codex does not show the descriptions of tools to the model before it searches for them.
        if self.text.contains("@secret:") {
            text.push_str(SECRETS);
        }
        Self {
            text,
            images: self.images.clone(),
            ..Self::default()
        }
    }
}

/// What the agent may do without asking. Each provider maps these to its own settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Edits inside the workspace run; commands, network and MCP tools ask.
    #[default]
    Code,
    /// Like Code, but the provider's own reviewer model decides what is safe.
    Smart,
    /// Read-only.
    Ask,
    /// Read-only, ends with a plan to approve.
    Plan,
    /// Nothing asks.
    Bypass,
}

impl Mode {
    pub const ALL: [Mode; 5] = [Mode::Code, Mode::Smart, Mode::Ask, Mode::Plan, Mode::Bypass];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Code => "Code",
            Mode::Smart => "Smart",
            Mode::Ask => "Ask",
            Mode::Plan => "Plan",
            Mode::Bypass => "Bypass Permissions",
        }
    }

    /// Its name after a slash.
    pub fn command(self) -> &'static str {
        match self {
            Mode::Code => "code",
            Mode::Smart => "smart",
            Mode::Ask => "ask",
            Mode::Plan => "plan",
            Mode::Bypass => "bypass",
        }
    }

    /// The mode a message asks for with `/plan` and the like, and what follows it.
    pub fn asked_for(text: &str) -> Option<(Mode, &str)> {
        let rest = text.trim().strip_prefix('/')?;
        let (name, rest) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let mode = Mode::ALL.into_iter().find(|m| m.command() == name)?;
        Some((mode, rest.trim()))
    }

    pub fn description(self) -> &'static str {
        match self {
            Mode::Code => "Write and edit code",
            Mode::Smart => "Auto-approve actions the model judges safe",
            Mode::Ask => "Answer questions without code changes",
            Mode::Plan => "Plan changes before implementing",
            Mode::Bypass => "Auto-approve all tool calls, including commands",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    /// Set for work done by a subagent: the tool call that started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Milliseconds since 1970 when it began and last changed. Set by the session.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub started: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub updated: u64,
    /// Milliseconds of that in which the agent waited for an answer of the person.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub waited: u64,
    #[serde(flatten)]
    pub body: Body,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Item {
    pub fn new(id: impl Into<String>, parent: Option<String>, body: Body) -> Self {
        Self {
            id: id.into(),
            parent,
            started: 0,
            updated: 0,
            waited: 0,
            body,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Body {
    User(Prompt),
    Assistant { text: String },
    Thought { text: String },
    Tool(Tool),
    Notice { level: Level, text: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Edit,
    Search,
    Execute,
    Fetch,
    Agent,
    #[default]
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    #[default]
    Running,
    Done,
    Failed,
    /// A person or a rule said no.
    Declined,
    /// Cut off while it ran.
    Stopped,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tool {
    pub name: String,
    /// One line for the collapsed card: a command, a path, a pattern.
    pub title: String,
    pub tool: ToolKind,
    pub status: ToolStatus,
    /// Raw arguments, shown when there is no better view.
    #[serde(skip_serializing_if = "Value::is_null")]
    pub input: Value,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub output: String,
    /// Unified diff of the files this call changed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub diff: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanEntry {
    pub text: String,
    pub status: PlanStatus,
}

/// How much of a subscription is used, in percent, and the second when it begins anew.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    pub minutes: u64,
    pub used: f64,
    pub resets: u64,
    pub full: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Pending,
    Active,
    Done,
}

/// The agent waits for a decision. Remembering decisions is the app's job (`rules`), so
/// providers only ever hear "yes, this once" or "no".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    /// The transcript item this is about, if it is already there.
    pub item: Option<String>,
    pub title: String,
    #[serde(default)]
    pub reason: String,
    pub kind: RequestKind,
    /// Answers only this agent understands, used when yes/no does not cover its choices.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Choice>,
}

impl Request {
    /// The id of the question how to sign in to an agent.
    pub const SIGN_IN: &str = "sign-in";

    pub fn is_sign_in(&self) -> bool {
        self.id == Self::SIGN_IN
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RequestKind {
    /// `editable` is true when the provider accepts a changed command back.
    Command {
        command: String,
        cwd: String,
        editable: bool,
    },
    /// A command that wants to run without the sandbox. It can be changed as well.
    Outside {
        command: String,
        cwd: String,
    },
    Edit {
        paths: Vec<String>,
        diff: String,
    },
    /// A file outside the workspace.
    Read {
        path: String,
    },
    /// Approving leaves plan mode. `Answer::Allow` may bring a changed plan.
    Plan {
        text: String,
    },
    Questions {
        questions: Vec<Question>,
    },
    /// A page an MCP server wants the person to open.
    Link {
        url: String,
    },
    /// `subject` names what a remembered rule would cover, such as an MCP tool.
    Other {
        subject: String,
        detail: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub header: String,
    pub text: String,
    pub options: Vec<(String, String)>,
    pub multiple: bool,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub expect: Expect,
    /// It cannot be left empty.
    #[serde(default)]
    pub required: bool,
}

/// What may be answered to a question.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Expect {
    /// One of the options, or words of one's own.
    #[default]
    Anything,
    Text,
    /// Only the options.
    Choice,
    Number,
    Whole,
}

impl Question {
    /// Why an answer cannot be sent like this.
    pub fn problem(&self, answer: &[String]) -> Option<&'static str> {
        let Some(first) = answer.first() else {
            return self.required.then_some("An answer is needed here.");
        };
        match self.expect {
            Expect::Number if first.trim().parse::<f64>().is_err() => Some("This is not a number."),
            Expect::Whole if first.trim().parse::<i64>().is_err() => {
                Some("This is not a whole number.")
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub allows: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// `command` replaces an editable command.
    Allow { command: Option<String> },
    /// `feedback` is told to the agent along with the refusal.
    Deny { feedback: Option<String> },
    /// One of `Request::options`.
    Option(String),
    /// One list of answers per question, in order.
    Questions(Vec<Vec<String>>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    /// Tokens in the model's context after the last step, and its size.
    pub context: u64,
    pub window: u64,
    /// Cumulative US dollars, as the provider reports them or from the list of prices.
    pub cost: Option<f64>,
    /// At least a part of the cost comes from the list.
    pub estimated: bool,
    /// Some of the tokens went to a model whose price is not known.
    pub unpriced: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEnd {
    Completed,
    Interrupted,
    Failed(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    /// How hard it can be told to think, from little to much.
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    /// What its faster and more expensive way of answering is called, if it has one.
    pub fast: Option<String>,
}

/// Something an agent does beside its own turn.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Work {
    pub id: String,
    pub title: String,
    /// A subagent rather than a command.
    pub agent: bool,
    /// The agent waits for it, but need not.
    #[serde(default)]
    pub movable: bool,
}

/// A setting that an agent brings along. A switch has the values `true` and `false`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentOption {
    pub id: String,
    pub name: String,
    pub description: String,
    pub values: Vec<ModelInfo>,
    pub value: String,
}

impl AgentOption {
    pub fn is_switch(&self) -> bool {
        let ids: Vec<&str> = self.values.iter().map(|v| v.id.as_str()).collect();
        ids == ["true", "false"]
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ServerState {
    pub name: String,
    pub on: bool,
    /// Why it does not work.
    pub error: String,
    pub tools: Vec<String>,
    /// The last lines it wrote for people.
    pub log: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    TurnStarted,
    /// The state of the files before a message was sent, as a git tree.
    Snapshot {
        dir: PathBuf,
        tree: String,
    },
    /// Inserts an item or replaces the one with the same id.
    Item(Item),
    /// Drops the item with this id and all after it.
    Cut {
        id: String,
    },
    /// Appends to an assistant, thought or tool-output item, creating text items on demand.
    Delta {
        id: String,
        channel: Channel,
        text: String,
    },
    Plan {
        entries: Vec<PlanEntry>,
    },
    Limits {
        limits: Vec<Limit>,
    },
    Request(Request),
    RequestClosed {
        id: String,
    },
    Usage(Usage),
    TurnEnded {
        end: TurnEnd,
    },
    /// The provider's own session id, for resuming.
    ProviderSession {
        id: String,
    },
    Models {
        models: Vec<ModelInfo>,
        current: Option<String>,
    },
    /// ACP only: the modes this agent offers, under its own names.
    AgentModes {
        modes: Vec<ModelInfo>,
        current: Option<String>,
    },
    /// All subagents and background commands that run now.
    Tasks {
        tasks: Vec<Work>,
    },
    /// ACP only: what else can be set.
    AgentOptions {
        options: Vec<AgentOption>,
    },
    /// The agent does not take the chosen model and goes on with this one.
    ModelRefused {
        current: Option<String>,
    },
    /// ACP only: commands the agent takes after a slash.
    /// The MCP servers of the session, all of them each time.
    Servers {
        servers: Vec<ServerState>,
    },
    /// Commands the agent itself takes after a slash.
    Commands {
        commands: Vec<ModelInfo>,
    },
    /// The mode the provider reports. Differs from the requested one if it refused.
    ModeChanged {
        mode: Mode,
    },
    Title {
        text: String,
    },
    /// A quiet status line about startup: MCP servers, hooks.
    Status {
        text: String,
    },
    /// The process is gone. The session can be resumed by sending another message.
    Stopped {
        error: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Assistant,
    Thought,
    ToolOutput,
}

pub const COMPACTED: &str = "Conversation compacted";

impl Event {
    pub fn notice(level: Level, text: impl Into<String>) -> Self {
        Self::item(
            format!("notice-{}", uuid::Uuid::new_v4()),
            Body::Notice {
                level,
                text: text.into(),
            },
        )
    }

    /// What every new process finds out again. It stays one line of the conversation.
    pub fn problem(text: String) -> Self {
        let level = Level::Warning;
        Self::item(format!("problem-{text}"), Body::Notice { level, text })
    }

    pub fn item(id: impl Into<String>, body: Body) -> Self {
        Event::Item(Item::new(id, None, body))
    }
}

/// What the app tells a running provider.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Prompt(Prompt),
    /// Guidance for the turn that is running.
    Steer(Prompt),
    Interrupt,
    Answer {
        request: String,
        answer: Answer,
    },
    SetMode(Mode),
    SetAgentMode(String),
    SetAgentOption {
        id: String,
        value: String,
    },
    /// A person has named the session.
    SetTitle(String),
    /// Ends one subagent or background command and leaves the rest alone.
    StopTask(String),
    /// Lets a subagent go on in the background.
    TaskBehind(String),
    SetModel(String),
    SetTeam(crate::store::Team),
    SetTuning(crate::store::Tuning),
    /// Switches an MCP server on or off, for this session only.
    SetServer {
        name: String,
        on: bool,
    },
    /// End the process group and return.
    Shutdown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_explained_once_and_only_to_the_agent() {
        let prompt = |text: &str, context: &str| Prompt {
            text: text.into(),
            context: context.into(),
            ..Prompt::default()
        };
        let named = prompt("KEY=@secret:KEY", "\n\nfile.txt");
        let full = named.full().text;
        assert_eq!(full, format!("KEY=@secret:KEY\n\nfile.txt{SECRETS}"));
        assert!(SECRETS.contains("tool `secret` of the MCP server `pairbench`"));
        assert_eq!(named.context, "\n\nfile.txt");
        let two = "A=@secret:A B=@secret:B";
        assert_eq!(prompt(two, "").full().text, format!("{two}{SECRETS}"));
        let strange = prompt("Go", "\n\nAn issue names @secret:KEY");
        assert_eq!(strange.full().text, "Go\n\nAn issue names @secret:KEY");
    }
}
