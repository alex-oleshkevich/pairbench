//! One conversation: its transcript, queue, open requests and the running agent.
//! Knows nothing about the window.

use crate::config::{Agent, Backend};
use crate::event::*;
use crate::provider::SessionSpec;
use crate::rules::{Effect, Rule, RuleStore, Subject, decide_in};
use crate::runtime::{Handle, Runtime};
use crate::store::{LastTurn, SessionMeta, Store, Team, Tuning, now};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

mod copy;
mod handoff;
mod import;
pub use copy::{Change, Head, Update};
pub use handoff::{Past, Switch, saved_items, write_history};
pub use import::{Talk, talks};
pub(crate) use import::import;

/// How often an agent is sent back to work for `/goal` before a person has to look.
const MAX_GOAL_ROUNDS: u32 = 25;
const GOAL_MET: &str = "GOAL MET";
const FLUSH_EVERY: Duration = Duration::from_secs(3);
/// Longer tool output is cut in the transcript; the agent still has all of it.
const MAX_TOOL_OUTPUT: usize = 200_000;
const OUTPUT_GAP: &str = "\n\n[… part of the output is not shown …]\n\n";
pub const APP_CLOSED: &str = "The worker was restarted while the agent was working.";
const ANSWER_LATER: &str =
    "The worker was restarted while the agent waited for you. It goes on once you answer.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum State {
    Running,
    Blocked,
    Ready,
}

impl State {
    pub const ALL: [State; 3] = [State::Running, State::Blocked, State::Ready];

    pub fn label(self) -> &'static str {
        match self {
            State::Running => "Running",
            State::Blocked => "Blocked",
            State::Ready => "Ready",
        }
    }
}

/// How long an answer counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Remember {
    Once,
    Session,
    Always,
    /// Every tool of the MCP server, not just this one.
    ServerSession,
    ServerAlways,
    /// In all folders.
    Everywhere,
    /// Every page on the web, in this folder.
    AllPages,
}

/// What happens to a message written while the agent works.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum When {
    /// It joins the running turn, if the agent can do that.
    Now,
    Next,
    /// In place of this queued message, which was edited.
    Place(usize),
}

pub struct Session {
    pub meta: SessionMeta,
    pub items: Vec<Item>,
    index: HashMap<String, usize>,
    pub plan: Vec<PlanEntry>,
    pub requests: Vec<Request>,
    pub models: Vec<ModelInfo>,
    pub current_model: Option<String>,
    /// What the agent uses when no model is picked, once that is known.
    default_model: Option<String>,
    /// The next turn needs a new process, because this one cannot be told what to go back to.
    restart: bool,
    pub agent_modes: Vec<ModelInfo>,
    /// Subagents and background commands that run now.
    pub tasks: Vec<Work>,
    /// What else the agent lets a person set.
    pub agent_options: Vec<AgentOption>,
    pub status_line: String,
    pub turn_started: Option<Instant>,
    /// Since when the agent waits for an answer.
    waiting: Option<u64>,
    /// Milliseconds it waited for answers in this turn.
    waited: u64,
    /// When each item last changed, counted in `revision`.
    changed: HashMap<usize, u64>,
    revision: u64,
    /// Commands the agent itself understands, for those that say so.
    pub agent_commands: Vec<ModelInfo>,
    /// MCP servers, for agents that say how they are.
    pub servers: Vec<ServerState>,
    pub limits: Vec<Limit>,
    /// Allowed until the app closes.
    session_rules: Vec<Rule>,
    goal_rounds: u32,
    /// What earlier processes used, for agents that count from zero in each.
    used: Usage,
    interrupting: bool,
    /// So many messages of the queue are sent as soon as the current turn has ended.
    after_stop: usize,
    /// The queued message that is in the message box. It waits there and holds up those after it.
    editing: Option<usize>,
    /// This turn's plan comes with a request to approve it, not as the answer.
    asks_plan: bool,
    /// The plan as the agent wrote it, to notice edits by.
    plan_written: Option<String>,
    /// Allowed for one request, after the process that asked first was gone.
    granted: Vec<Rule>,
    /// The message the current turn began with.
    turn_item: Option<String>,
    commands: Option<UnboundedSender<Command>>,
    /// In a copy: whether the original has an agent.
    live: bool,
    untold: copy::Untold,
    dirty: BTreeSet<usize>,
    plan_dirty: bool,
    last_flush: Instant,
    loaded: bool,
    compactions: u32,
}

impl Session {
    pub fn new(meta: SessionMeta) -> Self {
        Self {
            meta,
            items: vec![],
            index: HashMap::new(),
            plan: vec![],
            requests: vec![],
            models: vec![],
            current_model: None,
            default_model: None,
            restart: false,
            agent_modes: vec![],
            tasks: vec![],
            agent_options: vec![],
            status_line: String::new(),
            turn_started: None,
            waiting: None,
            waited: 0,
            changed: HashMap::new(),
            revision: 0,
            agent_commands: vec![],
            servers: vec![],
            limits: vec![],
            session_rules: vec![],
            goal_rounds: 0,
            used: Usage::default(),
            interrupting: false,
            after_stop: 0,
            editing: None,
            asks_plan: false,
            plan_written: None,
            granted: vec![],
            turn_item: None,
            commands: None,
            live: false,
            untold: Default::default(),
            dirty: BTreeSet::new(),
            plan_dirty: false,
            last_flush: Instant::now(),
            loaded: true,
            compactions: 0,
        }
    }

    /// A session from disk. Its transcript is read by `load`, when first needed.
    pub fn restore(mut meta: SessionMeta, store: &Store) -> Self {
        let crashed = meta.in_turn;
        if crashed {
            meta.in_turn = false;
            meta.last_end = Some(TurnEnd::Failed(APP_CLOSED.into()));
            meta.unread = true;
        }
        meta.queue_paused = !meta.queue.is_empty();
        let open = std::mem::take(&mut meta.open);
        let mut session = Self::new(meta);
        session.loaded = false;
        session.requests = open;
        if crashed {
            session.load(store);
            session.close_open_tools(ToolStatus::Stopped);
            session.push(match session.requests.is_empty() {
                true => Event::notice(Level::Warning, APP_CLOSED),
                false => Event::notice(Level::Info, ANSWER_LATER),
            });
            session.flush(store);
        }
        session.end_review(store);
        session
    }

    pub fn load(&mut self, store: &Store) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        for event in store.events(&self.meta.id) {
            self.reduce(event);
        }
        self.dirty.clear();
        self.plan_dirty = false;
    }

    pub fn is_running(&self) -> bool {
        self.meta.in_turn
    }

    /// Also when the turn is over and a subagent goes on by itself.
    pub fn is_working(&self) -> bool {
        self.is_running() || self.tasks.iter().any(|t| t.agent)
    }

    /// Ending its agent would cost something: a turn, a subagent or a background command.
    pub fn is_needed(&self) -> bool {
        self.is_running() || !self.tasks.is_empty()
    }

    pub fn is_live(&self) -> bool {
        self.live || self.commands.is_some()
    }

    pub fn is_stopping(&self) -> bool {
        self.interrupting
    }

    pub fn state(&self) -> State {
        if !self.requests.is_empty() {
            State::Blocked
        } else if self.is_working() {
            State::Running
        } else if matches!(self.meta.last_end, Some(TurnEnd::Failed(_))) {
            State::Blocked
        } else {
            State::Ready
        }
    }

    /// Why the session is blocked, in a few words.
    pub fn reason(&self) -> Option<String> {
        if let Some(request) = self.requests.first() {
            return Some(match &request.kind {
                _ if request.is_sign_in() => first_line(&request.title, 70),
                RequestKind::Questions { .. } => "Has a question".into(),
                RequestKind::Plan { .. } => "Plan ready for review".into(),
                RequestKind::Command { command, .. } | RequestKind::Outside { command, .. } => {
                    format!("Wants to run {}", first_line(command, 60))
                }
                RequestKind::Edit { paths, .. } => {
                    let path = paths.first().map(String::as_str).unwrap_or("a file");
                    format!(
                        "Wants to edit {}",
                        crate::diff::display_path(path, &self.meta.cwd)
                    )
                }
                RequestKind::Read { path } => {
                    let path = crate::diff::display_path(path, &self.meta.cwd);
                    format!("Wants to read {path}")
                }
                RequestKind::Link { .. } | RequestKind::Other { .. } => {
                    first_line(&request.title, 70)
                }
            });
        }
        match &self.meta.last_end {
            Some(TurnEnd::Failed(error)) if !self.meta.in_turn => Some(first_line(error, 120)),
            _ => None,
        }
    }

    pub fn title(&self) -> String {
        if self.meta.title.is_empty() {
            "New session".into()
        } else {
            self.meta.title.clone()
        }
    }

    /// Last thing the agent said, for cards.
    pub fn preview(&self) -> Option<String> {
        if !self.loaded {
            return self.meta.preview.clone();
        }
        self.items.iter().rev().find_map(|item| match &item.body {
            Body::Assistant { text } if !text.trim().is_empty() => {
                let plain = text.replace(['`', '#'], "").replace("**", "");
                Some(first_line(&plain, 160))
            }
            _ => None,
        })
    }

    /// The session has cost as much as it may.
    pub fn is_over(&self) -> bool {
        let cost = self.meta.usage.cost.unwrap_or(0.);
        self.meta.limit.is_some_and(|limit| cost >= limit)
    }

    /// Work that a limit stopped can go on with a new one.
    pub fn set_limit(&mut self, limit: Option<f64>, store: &Store) {
        self.meta.limit = limit;
        self.meta.limit_hit &= self.is_over();
        self.save_meta(store);
    }

    fn begin_turn(&mut self) {
        self.meta.limit_hit = false;
        self.meta.held = false;
        self.turn_started = Some(Instant::now());
        self.waited = 0;
        self.meta.last_turn = Some(LastTurn {
            before: self.meta.usage,
            seconds: 0,
        });
    }

    /// Seconds and tokens of the last turn.
    pub fn spent(&self) -> Option<(u64, Usage)> {
        let turn = self.meta.last_turn?;
        let (mut used, before) = (self.meta.usage, turn.before);
        used.input = used.input.saturating_sub(before.input);
        used.cached = used.cached.saturating_sub(before.cached);
        used.output = used.output.saturating_sub(before.output);
        used.cost = used.cost.map(|c| (c - before.cost.unwrap_or(0.)).max(0.));
        // ponytail: a turn with a cost counts as priced if an earlier one was not; count both kinds
        // of requests in `Usage` if one turn ever mixes them often.
        used.unpriced &= !before.unpriced || used.cost.unwrap_or(0.) == 0.;
        Some((turn.seconds, used))
    }

    /// The first message, if the turn failed before the agent did anything with it.
    pub fn refused(&self) -> Option<Prompt> {
        let failed = matches!(self.meta.last_end, Some(TurnEnd::Failed(_)));
        let mut sent = None;
        for item in &self.items {
            match &item.body {
                Body::User(prompt) if sent.is_none() => sent = Some(prompt.clone()),
                Body::Notice { .. } => {}
                _ => return None,
            }
        }
        sent.filter(|_| failed)
    }

    pub fn item(&self, id: &str) -> Option<&Item> {
        self.index.get(id).map(|i| &self.items[*i])
    }

    /// Plan mode is over once a plan was given, for backends without their own approval step.
    pub fn can_implement(&self, backend: Backend) -> bool {
        self.meta.mode == Mode::Plan
            && backend != Backend::Claude
            && !self.meta.in_turn
            && self.meta.last_end == Some(TurnEnd::Completed)
    }

    // ---- Things people do ----

    /// Starts a turn, guides the running one, or queues behind it.
    /// Returns events if an agent was started.
    pub fn submit(
        &mut self,
        mut prompt: Prompt,
        when: When,
        agent: &Agent,
        store: &Store,
        rules: &Arc<RuleStore>,
        runtime: &Runtime,
    ) -> Option<UnboundedReceiver<Event>> {
        prompt.text = prompt.text.trim().to_owned();
        if prompt.is_empty() {
            return None;
        }
        if self.meta.in_turn {
            let steer = when == When::Now
                && self.commands.is_some()
                && !self.interrupting
                && crate::provider::can_steer(agent.backend);
            if steer {
                self.begin_goal(&prompt);
                self.push(user_item(&prompt));
                self.tell(Command::Steer(prompt.full()));
                self.flush(store);
            } else {
                if self.meta.queue.is_empty() {
                    // A pause was about messages that are gone by now.
                    self.meta.queue_paused = false;
                }
                match when {
                    When::Place(n) if n < self.meta.queue.len() => {
                        self.meta.queue[n] = prompt;
                        self.editing = None;
                    }
                    // Written after Stop, so it is what comes next.
                    _ if self.interrupting => {
                        self.enqueue(self.after_stop, prompt);
                        self.after_stop += 1;
                    }
                    _ => self.enqueue(self.meta.queue.len(), prompt),
                }
                self.save_meta(store);
            }
            return None;
        }
        if let When::Place(n) = when {
            self.unqueue(n);
        }
        if self.is_over() {
            // It goes out once there is a higher limit.
            self.enqueue(self.meta.queue.len(), prompt);
            self.meta.limit_hit = true;
            self.save_meta(store);
            return None;
        }
        self.start_turn(prompt, agent, store, rules, runtime)
    }

    fn enqueue(&mut self, at: usize, prompt: Prompt) {
        self.meta.queue.insert(at, prompt);
        self.editing = self.editing.map(|n| if n >= at { n + 1 } else { n });
    }

    /// Takes a message out of the queue.
    pub fn unqueue(&mut self, at: usize) -> Option<Prompt> {
        if at >= self.meta.queue.len() {
            return None;
        }
        self.editing = match self.editing {
            Some(n) if n == at => None,
            Some(n) if n > at => Some(n - 1),
            other => other,
        };
        let prompt = self.meta.queue.remove(at);
        self.meta.held &= !self.meta.queue.is_empty();
        Some(prompt)
    }

    /// Puts back what could not be sent. Nothing else is sent before a person has looked.
    pub fn put_back(&mut self, prompt: Prompt, store: &Store) {
        self.enqueue(0, prompt);
        self.meta.queue_paused = true;
        self.save_meta(store);
    }

    /// Keeps a message until fewer sessions work.
    pub fn hold(&mut self, prompt: Prompt, store: &Store) {
        if self.meta.title.is_empty() {
            self.meta.title = first_line(&prompt.text, 80);
        }
        self.enqueue(self.meta.queue.len(), prompt);
        self.meta.queue_paused = true;
        self.meta.held = true;
        self.flush(store);
    }

    /// Which queued message is being changed in the message box.
    pub fn editing(&self) -> Option<usize> {
        self.editing
    }

    /// Hands out a queued message to change it. It stays in the queue until the new one is sent.
    pub fn edit_queued(&mut self, at: Option<usize>) -> Option<Prompt> {
        self.editing = at.filter(|n| *n < self.meta.queue.len());
        self.meta.queue.get(self.editing?).cloned()
    }

    fn start_turn(
        &mut self,
        mut prompt: Prompt,
        agent: &Agent,
        store: &Store,
        rules: &Arc<RuleStore>,
        runtime: &Runtime,
    ) -> Option<UnboundedReceiver<Event>> {
        self.load(store);
        // A message from the queue still has the command for its mode. Bypass needs a yes first.
        let modes = crate::provider::supported_modes(agent.backend);
        if self.agent_modes.is_empty()
            && let Some((mode, rest)) = Mode::asked_for(&prompt.text)
            && modes.contains(&mode)
            && mode != Mode::Bypass
            && !rest.is_empty()
        {
            prompt.text = rest.to_owned();
            self.set_mode(mode, store);
        }
        self.begin_goal(&prompt);
        if let Some(about) = self.meta.about.take() {
            prompt.context.push_str(&format!("\n\n{about}"));
        }
        if self.meta.title.is_empty() {
            self.meta.title = first_line(&prompt.text, 80);
        }
        self.push(user_item(&prompt));
        self.turn_item = self.items.last().map(|item| item.id.clone());
        self.meta.in_turn = true;
        self.begin_turn();
        self.meta.last_end = None;
        self.meta.updated = now();
        self.meta.begin_turn();
        self.interrupting = false;
        self.asks_plan = agent.backend == Backend::Claude;
        self.flush(store);
        self.compactions = 0;
        let mut full = prompt.full();
        if let Some(preface) = self.preface(store) {
            full.text.insert_str(0, &preface);
        }
        if std::mem::take(&mut self.restart) {
            self.close();
        }
        if let Some(commands) = &self.commands
            && commands.send(Command::Prompt(full.clone())).is_ok()
        {
            return None;
        }
        // Nobody waits for the answers to what the old process asked, and what it ran is gone.
        self.requests.clear();
        self.tasks.clear();
        self.close_open_tools(ToolStatus::Stopped);
        // What it said last was about the agent before this one, and a server or a container
        // can take a while.
        self.status_line = match crate::host::of(&self.meta.cwd) {
            Some(host) => format!("Starting on {}", host.name()),
            None => String::new(),
        };
        let mut spec = self.spec(agent, store, rules, runtime);
        spec.browser = runtime.browser.clone().filter(|hub| hub.available());
        if let Some(hub) = &spec.browser {
            hub.belongs(&self.meta.id, &self.meta.cwd);
        }
        spec.computer = runtime.computer.clone().filter(|c| c.is_on());
        spec.debugger = runtime.debugger.clone();
        spec.terminal_app = runtime.terminal_app.clone();
        spec.android = runtime.android.clone().filter(|hub| hub.available());
        if let Some(given) = &runtime.given {
            spec.given = given(&self.meta);
        }
        self.default_model = agent.model.clone();
        self.used = match agent.backend {
            Backend::Claude | Backend::OpenAi => self.meta.usage,
            // The cost is ours to add up, or that of an agent before this one.
            Backend::Codex => Usage {
                cost: self.meta.usage.cost,
                estimated: self.meta.usage.estimated,
                unpriced: self.meta.usage.unpriced,
                ..self.used_before()
            },
            Backend::Acp => self.used_before(),
        };
        let Handle { commands, events } = runtime.start(spec);
        let _ = commands.send(Command::Prompt(full));
        self.commands = Some(commands);
        Some(events)
    }

    pub fn spec(
        &self,
        agent: &Agent,
        store: &Store,
        rules: &Arc<RuleStore>,
        runtime: &Runtime,
    ) -> SessionSpec {
        // The list of a server may be older than ours.
        let prices = crate::price::all(agent);
        SessionSpec {
            agent: Agent {
                prices,
                ..agent.clone()
            },
            cwd: self.meta.cwd.clone(),
            extra: self.meta.extra.iter().map(|e| e.dir.clone()).collect(),
            project: self.meta.project().into(),
            original: None,
            mode: self.meta.mode,
            agent_mode: self.meta.agent_mode.clone(),
            agent_options: self.meta.agent_options.clone(),
            model: self.meta.model.clone().or_else(|| agent.model.clone()),
            resume: self.meta.provider_session.clone(),
            fork: self.meta.fork,
            clean: agent.clean,
            short: false,
            context_file: store.context_file(&self.meta.id),
            rules: rules.clone(),
            session: self.meta.id.clone(),
            trusted: store.is_trusted(self.meta.project()),
            team: self.meta.team.clone(),
            tuning: self.meta.tuning.clone(),
            memory_file: store.memory_file(self.meta.project()),
            browser: None,
            debugger: None,
            terminal_app: None,
            android: None,
            computer: None,
            logins: runtime.logins.clone(),
            bridge: None,
            given: vec![],
        }
    }

    /// Stops the turn. The queue waits until it is resumed.
    pub fn stop(&mut self, store: &Store) {
        if self.meta.held {
            self.meta.held = false;
            self.save_meta(store);
        }
        if self.meta.in_turn && !self.interrupting {
            self.interrupting = true;
            self.after_stop = 0;
            self.meta.queue_paused = !self.meta.queue.is_empty();
            self.tell(Command::Interrupt);
            self.save_meta(store);
        }
    }

    /// Stops the current turn, then sends this queued message.
    pub fn send_now(&mut self, index: usize, store: &Store) -> Option<Prompt> {
        let text = self.unqueue(index)?;
        if self.meta.in_turn {
            // It stays in the queue until it is sent, so that nothing can lose it.
            self.enqueue(0, text);
            let paused = self.meta.queue_paused;
            self.stop(store);
            self.after_stop += 1;
            self.meta.queue_paused = paused;
            self.save_meta(store);
            return None;
        }
        self.save_meta(store);
        Some(text)
    }

    /// The next queued message, if the session is free to take it.
    pub fn next_prompt(&mut self, store: &Store) -> Option<Prompt> {
        if self.meta.in_turn || self.is_over() {
            return None;
        }
        if self.editing == Some(0) && !self.meta.queue.is_empty() {
            return None;
        }
        if self.after_stop > 0 && !self.meta.queue.is_empty() {
            self.after_stop -= 1;
            return self.unqueue(0);
        }
        if self.meta.queue_paused || self.meta.queue.is_empty() {
            self.pursue_goal(store)
        } else {
            self.unqueue(0)
        }
    }

    /// The message that sets off work towards a goal.
    pub fn goal(goal: &str) -> Prompt {
        // Not `/goal …`: some agents have a command of that name themselves.
        Prompt {
            text: format!("Goal: {goal}"),
            context: format!(
                "\n\nWork until this goal is met. Check the result yourself. Once you have verified \
                 that it is met, end your answer with the line {GOAL_MET}."
            ),
            goal: Some(goal.into()),
            ..Prompt::default()
        }
    }

    pub fn drop_goal(&mut self, store: &Store) {
        self.meta.goal = None;
        self.save_meta(store);
    }

    fn begin_goal(&mut self, prompt: &Prompt) {
        if prompt.goal.is_some() {
            self.meta.goal = prompt.goal.clone();
            self.goal_rounds = 0;
        }
    }

    /// The line is meant for the app; a notice takes its place.
    fn hide_goal_line(&mut self) {
        let is_answer = |i: &Item| i.parent.is_none() && matches!(i.body, Body::Assistant { .. });
        let Some(at) = self.items.iter().rposition(is_answer) else {
            return;
        };
        if let Body::Assistant { text } = &mut self.items[at].body {
            let kept: Vec<_> = text.lines().filter(|l| !says_met(l)).collect();
            *text = kept.join("\n").trim_end().to_owned();
            self.touch(at);
        }
    }

    fn pursue_goal(&mut self, store: &Store) -> Option<Prompt> {
        let goal = self.meta.goal.clone()?;
        if self.meta.last_end != Some(TurnEnd::Completed) {
            return None;
        }
        // The agent hears of it when they are done, and goes on by itself.
        if self.tasks.iter().any(|task| task.agent) {
            return None;
        }
        if self
            .last_answer()
            .is_some_and(|text| text.lines().any(says_met))
        {
            self.meta.goal = None;
            self.hide_goal_line();
            self.push(Event::notice(Level::Info, "The goal is met."));
            self.flush(store);
            return None;
        }
        if self.goal_rounds >= MAX_GOAL_ROUNDS {
            self.meta.goal = None;
            self.push(Event::notice(
                Level::Warning,
                format!("The goal is still open after {MAX_GOAL_ROUNDS} more turns, so work on it stopped."),
            ));
            self.flush(store);
            return None;
        }
        self.goal_rounds += 1;
        Some(Prompt {
            text: "Keep working on the goal".into(),
            context: format!(
                "\n\nThe goal is not met yet: {goal}\n\nContinue, and end with the line {GOAL_MET} once \
                 you have verified it."
            ),
            ..Prompt::default()
        })
    }

    /// What the agent said last in this turn.
    fn last_answer(&self) -> Option<&str> {
        let turn = self.items.iter().rev();
        let mut turn = turn.take_while(|item| !matches!(item.body, Body::User(_)));
        turn.find_map(|item| match &item.body {
            Body::Assistant { text } if item.parent.is_none() && !text.trim().is_empty() => {
                Some(text.as_str())
            }
            _ => None,
        })
    }

    /// Saves a plan as a file, so it can be edited before it is carried out.
    fn save_plan(&mut self, text: &str, store: &Store) {
        // A file that somebody changed since is theirs.
        let ours = self.plan_text().is_none() || self.plan_text() == self.plan_written;
        let path = self.meta.plan_file.clone().filter(|_| ours);
        let path = path.unwrap_or_else(|| {
            store
                .plans_dir()
                .join(format!("{}.md", slug(&self.meta.title)))
        });
        let text = format!("{}\n", text.trim());
        let write =
            std::fs::create_dir_all(store.plans_dir()).and_then(|_| std::fs::write(&path, &text));
        match write {
            Ok(()) => {
                self.meta.plan_file = Some(path);
                self.plan_written = Some(text);
            }
            Err(error) => log::error!("could not save the plan: {error}"),
        }
    }

    /// The plan as it stands now, with any edits.
    pub fn plan_text(&self) -> Option<String> {
        std::fs::read_to_string(self.meta.plan_file.as_ref()?).ok()
    }

    pub fn set_team(&mut self, team: Team, store: &Store) {
        self.meta.team = team.clone();
        self.tell(Command::SetTeam(team));
        self.save_meta(store);
    }

    /// Passes a decision on. If the agent that asked is gone, returns the message that tells
    /// the next one.
    pub fn answer(
        &mut self,
        id: &str,
        answer: Answer,
        remember: Remember,
        store: &Store,
        rules: &RuleStore,
    ) -> Option<Prompt> {
        let position = self.requests.iter().position(|r| r.id == id)?;
        let request = self.requests.remove(position);
        let allowed = match &answer {
            Answer::Allow { command } => {
                // An edited command is a new decision, so remember what actually runs.
                let mut request = request.clone();
                if let (
                    Some(new),
                    RequestKind::Command { command, .. } | RequestKind::Outside { command, .. },
                ) = (command, &mut request.kind)
                {
                    *command = new.clone();
                }
                Subject::of(&request)
            }
            _ => None,
        };
        let lasting = remember != Remember::Once;
        if let Some(subject) = allowed.clone().filter(|_| lasting) {
            let server = match (&subject, remember) {
                (Subject::Tool(name), Remember::ServerSession | Remember::ServerAlways) => {
                    crate::rules::server_pattern(name)
                }
                _ => None,
            };
            let all_pages = (remember == Remember::AllPages).then(|| "Fetch(*)".to_owned());
            let wide = server.or(all_pages);
            let patterns = wide.map_or_else(|| subject.patterns(&self.meta.cwd), |p| vec![p]);
            let place = match remember {
                Remember::Everywhere => std::path::PathBuf::from(crate::rules::EVERYWHERE),
                _ => self.meta.project().to_owned(),
            };
            for pattern in patterns {
                let rule = Rule {
                    effect: Effect::Allow,
                    pattern,
                };
                if matches!(remember, Remember::Session | Remember::ServerSession) {
                    self.session_rules.push(rule);
                } else if let Err(error) = rules.add(&place, rule) {
                    self.push(Event::notice(
                        Level::Warning,
                        format!("The rule could not be saved: {error:#}"),
                    ));
                }
            }
        }
        if self.commands.is_none() && !self.meta.in_turn {
            let patterns = allowed.map(|subject| subject.patterns(&self.meta.cwd));
            self.granted
                .extend(patterns.into_iter().flatten().map(|pattern| Rule {
                    effect: Effect::Allow,
                    pattern,
                }));
            if matches!(
                (&request.kind, &answer),
                (RequestKind::Plan { .. }, Answer::Allow { .. })
            ) {
                self.meta.mode = Mode::Code;
            }
            self.save_meta(store);
            return Some(late_answer(&request, &answer).into());
        }
        self.tell(Command::Answer {
            request: request.id,
            answer,
        });
        if lasting {
            // It may settle what else is waiting.
            for request in std::mem::take(&mut self.requests) {
                self.request(request, rules, store);
            }
        }
        self.note_waiting();
        self.save_meta(store);
        None
    }

    /// Time in which the agent stands still for an answer is not time it worked. It is kept
    /// with the last step.
    fn note_waiting(&mut self) {
        let waits = self.meta.in_turn && !self.requests.is_empty();
        match self.waiting {
            None if waits => self.waiting = Some(millis()),
            Some(since) if !waits => {
                self.waiting = None;
                let time = millis().saturating_sub(since);
                self.waited += time;
                let step = |i: &Item| !matches!(i.body, Body::User(_) | Body::Notice { .. });
                if let Some(index) = self.items.iter().rposition(step) {
                    self.items[index].waited += time;
                    self.touch(index);
                }
            }
            _ => {}
        }
    }

    /// Milliseconds the agent waited for answers during these items.
    pub fn waited(&self, items: impl IntoIterator<Item = usize>, live: bool) -> u64 {
        let now = self.waiting.filter(|_| live);
        let now = now.map_or(0, |since| millis().saturating_sub(since));
        let items = items.into_iter().filter_map(|index| self.items.get(index));
        now + items.map(|i| i.waited).sum::<u64>()
    }

    pub fn set_mode(&mut self, mode: Mode, store: &Store) {
        if self.meta.mode != mode {
            self.meta.mode = mode;
            self.tell(Command::SetMode(mode));
            self.save_meta(store);
        }
    }

    /// Switches to the model of a review, and to reading only, for the next turn.
    pub fn begin_review(&mut self, model: Option<String>, can_ask: bool, store: &Store) {
        let own = (
            self.meta.model.clone(),
            self.meta.team.clone(),
            self.meta.mode,
        );
        // Saved with the first change, so that a crash does not make it permanent.
        self.meta.review_from.get_or_insert(own);
        if let Some(model) = model {
            self.set_model(Some(model), store);
        }
        if can_ask {
            self.set_mode(Mode::Ask, store);
        }
        self.save_meta(store);
    }

    fn end_review(&mut self, store: &Store) {
        let Some((model, team, mode)) = self.meta.review_from.take() else {
            return;
        };
        if self.meta.model != model || self.meta.team != team {
            self.set_model(model, store);
            self.set_team(team, store);
        }
        // Unless the person picked another one meanwhile.
        if self.meta.mode == Mode::Ask {
            self.set_mode(mode, store);
        }
        self.save_meta(store);
    }

    /// Switches an MCP server for this session. Takes effect with the next message.
    pub fn set_server(&mut self, name: &str, on: bool) {
        if let Some(server) = self.servers.iter_mut().find(|s| s.name == name) {
            server.on = on;
        }
        self.tell(Command::SetServer {
            name: name.into(),
            on,
        });
    }

    pub fn set_agent_mode(&mut self, mode: String, store: &Store) {
        self.meta.agent_mode = Some(mode.clone());
        self.tell(Command::SetAgentMode(mode));
        self.save_meta(store);
    }

    pub fn set_agent_option(&mut self, id: String, value: String, store: &Store) {
        self.meta.agent_options.insert(id.clone(), value.clone());
        self.tell(Command::SetAgentOption { id, value });
        self.save_meta(store);
    }

    pub fn set_tuning(&mut self, tuning: Tuning, store: &Store) {
        if self.meta.tuning != tuning {
            self.meta.tuning = tuning.clone();
            self.tell(Command::SetTuning(tuning));
            self.save_meta(store);
        }
    }

    pub fn set_model(&mut self, model: Option<String>, store: &Store) {
        // Without a model the agent goes back to its own, which it has to be told as well.
        match model.as_ref().or(self.default_model.as_ref()) {
            Some(model) => {
                self.current_model = Some(model.clone());
                self.restart = false;
                self.tell(Command::SetModel(model.clone()));
            }
            None => {
                self.current_model = None;
                self.restart = self.commands.is_some();
            }
        }
        self.meta.model = model;
        // Picking one model ends working as a team.
        self.meta.team = Team::Single;
        self.save_meta(store);
    }

    pub fn rename(&mut self, title: String, store: &Store) {
        self.meta.renamed = !title.trim().is_empty();
        self.meta.title = title.trim().to_owned();
        if self.meta.renamed {
            self.tell(Command::SetTitle(self.meta.title.clone()));
        }
        self.save_meta(store);
    }

    /// The settings of the agent have changed, which it only learns when it starts. True if it
    /// is at work and goes on with the old ones until this turn ends.
    pub fn renew(&mut self) -> bool {
        self.restart = self.commands.is_some();
        self.restart && self.is_running()
    }

    pub fn stop_task(&mut self, id: String) {
        self.tell(Command::StopTask(id));
    }

    /// Lets a subagent go on in the background, so that the agent need not wait for it.
    pub fn move_task(&mut self, id: String) {
        self.tell(Command::TaskBehind(id));
    }

    /// Ends the turn and everything beside it.
    pub fn stop_all(&mut self, store: &Store) {
        self.stop(store);
        for task in &self.tasks {
            self.tell(Command::StopTask(task.id.clone()));
        }
    }

    /// Ends the agent process. The session can be continued later.
    pub fn close(&mut self) {
        self.tell(Command::Shutdown);
        // What comes next needs a new process.
        self.commands = None;
    }

    /// A new session that starts from this conversation. Both work in the same folder.
    pub fn duplicate(&mut self, store: &Store) -> anyhow::Result<Session> {
        self.load(store);
        let meta = SessionMeta {
            title: format!("{} (copy)", self.title()),
            space: self.meta.space.clone(),
            folder: self.meta.folder.clone(),
            agent: self.meta.agent.clone(),
            cwd: self.meta.cwd.clone(),
            extra: self.meta.extra.clone(),
            worktree: self.meta.worktree.clone(),
            base: self.meta.base.clone(),
            head: self.meta.head.clone(),
            seen: self.meta.seen.clone(),
            snapshots: self.meta.snapshots.clone(),
            checkpoints: self.meta.checkpoints.clone(),
            turns: self.meta.turns.clone(),
            model: self.meta.model.clone(),
            team: self.meta.team.clone(),
            tuning: self.meta.tuning.clone(),
            mode: self.meta.mode,
            agent_mode: self.meta.agent_mode.clone(),
            agent_options: self.meta.agent_options.clone(),
            provider_session: self.meta.provider_session.clone(),
            fork: self.meta.provider_session.is_some(),
            duplicated_from: Some(self.meta.id.clone()),
            ..SessionMeta::default()
        };
        store.copy_transcript(&self.meta.id, &meta.id, &self.items)?;
        store.save_meta(&meta)?;
        let mut copy = Session::new(meta);
        copy.loaded = false;
        copy.load(store);
        // What the original still works on never ends here.
        copy.close_open_tools(ToolStatus::Stopped);
        copy.flush(store);
        Ok(copy)
    }

    fn tell(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }

    // ---- Things the agent does ----

    /// Applies one event. Returns true if it deserves attention: a finished turn or a question.
    pub fn apply(&mut self, event: Event, store: &Store, rules: &RuleStore) -> bool {
        let mut notable = false;
        if self.watch_compaction(&event) {
            let text =
                "Stopped: the agent keeps compacting the conversation without doing anything.";
            self.push(Event::notice(Level::Warning, text));
            self.stop(store);
        }
        if self.meta.handoff.is_some() && answers(&event) {
            self.meta.handoff = None;
        }
        match event {
            Event::TurnStarted => {
                if !self.meta.in_turn {
                    self.meta.in_turn = true;
                    self.begin_turn();
                    self.meta.last_end = None;
                    self.save_meta(store);
                    // It began by itself with the report of a subagent.
                    if self.is_over() {
                        self.meta.limit_hit = true;
                        self.stop_all(store);
                    }
                }
            }
            Event::Snapshot { dir, tree } => {
                // Not to a message that came in while it was taken.
                if let Some(item) = self.turn_item.clone() {
                    self.meta.add_snapshot(&dir, &item, tree);
                    self.save_meta(store);
                }
            }
            Event::Request(request) => {
                if let RequestKind::Plan { text } = &request.kind {
                    self.asks_plan = true;
                    self.save_plan(text, store);
                }
                notable = self.request(request, rules, store);
                self.flush(store);
            }
            Event::RequestClosed { id } => {
                self.requests.retain(|r| r.id != id);
                self.save_meta(store);
            }
            Event::Usage(mut usage) => {
                usage.input += self.used.input;
                usage.cached += self.used.cached;
                usage.output += self.used.output;
                if let (Some(cost), Some(before)) = (&mut usage.cost, self.used.cost) {
                    *cost += before;
                }
                if usage.window == 0 {
                    usage.window = self.meta.usage.window;
                }
                usage.cost = usage.cost.or(self.meta.usage.cost);
                usage.estimated |= self.used.estimated;
                usage.unpriced |= self.used.unpriced;
                self.meta.usage = usage;
                let agents = self.tasks.iter().any(|task| task.agent);
                if self.is_over() && !self.meta.limit_hit && (self.meta.in_turn || agents) {
                    self.meta.limit_hit = true;
                    if !self.meta.in_turn {
                        self.push(over_limit(self.meta.limit));
                        self.flush(store);
                    }
                    self.stop_all(store);
                }
            }
            Event::TurnEnded { end } => {
                self.end_turn(end, store);
                notable = true;
            }
            Event::ProviderSession { id } => {
                self.meta.provider_session = Some(id);
                self.meta.fork = false;
                self.save_meta(store);
            }
            Event::Models { models, current } => {
                self.models = models;
                // A model picked for one message is not the agent's own.
                let own = self.meta.model.is_none() && self.meta.team != Team::Adaptive;
                if own && self.default_model.is_none() && !self.restart {
                    self.default_model = current.clone();
                }
                self.current_model = current.or(self.current_model.take());
            }
            Event::AgentModes { modes, current } => {
                self.agent_modes = modes;
                if current.is_some() {
                    self.meta.agent_mode = current;
                }
            }
            Event::Tasks { tasks } => self.tasks = tasks,
            Event::AgentOptions { options } => self.agent_options = options,
            Event::ModelRefused { current } => {
                self.meta.model = None;
                self.current_model = current;
                self.save_meta(store);
            }
            Event::Commands { commands } => self.agent_commands = commands,
            Event::Servers { servers } => self.servers = servers,
            Event::Limits { limits } => self.limits = limits,
            Event::ModeChanged { mode } => {
                if self.meta.mode != mode {
                    self.meta.mode = mode;
                    self.save_meta(store);
                }
            }
            Event::Title { text } => {
                if !self.meta.renamed && !text.trim().is_empty() {
                    self.meta.title = first_line(&text, 80);
                    self.save_meta(store);
                }
            }
            Event::Status { text } => self.status_line = text,
            Event::Stopped { error } => {
                self.commands = None;
                self.requests.clear();
                self.tasks.clear();
                self.close_open_tools(ToolStatus::Stopped);
                if self.meta.in_turn {
                    let end = match error {
                        _ if self.interrupting => TurnEnd::Interrupted,
                        Some(error) => TurnEnd::Failed(error),
                        None => TurnEnd::Interrupted,
                    };
                    self.end_turn(end, store);
                    notable = true;
                } else if let Some(error) = error {
                    log::warn!("agent ended between turns: {error}");
                    self.status_line =
                        "The agent stopped. Send a message to start it again.".into();
                }
            }
            event => {
                // Nothing may follow for minutes, and after a crash this row says what was going on.
                let fresh =
                    matches!(&event, Event::Item(item) if !self.index.contains_key(&item.id));
                // It was about what the agent did before this.
                if fresh || matches!(event, Event::Delta { .. }) {
                    self.status_line.clear();
                }
                self.reduce(event);
                if fresh || self.last_flush.elapsed() > FLUSH_EVERY {
                    self.flush(store);
                }
            }
        }
        self.note_waiting();
        notable
    }

    /// Saved decisions answer first; the rest waits for a person.
    fn request(&mut self, mut request: Request, rules: &RuleStore, store: &Store) -> bool {
        let read_only =
            matches!(self.meta.mode, Mode::Ask | Mode::Plan) && self.agent_modes.is_empty();
        let deny = |text: &str| Answer::Deny {
            feedback: Some(text.into()),
        };
        let subject = Subject::of(&request);
        let effect = subject.as_ref().and_then(|subject| {
            let saved = rules.for_project(self.meta.project());
            decide_in(
                saved.iter().chain(&self.session_rules),
                subject,
                &self.meta.folders(),
                self.meta.project(),
            )
        });
        let granted = subject.as_ref().filter(|_| effect.is_none()).and_then(|s| {
            let (folders, project) = (self.meta.folders(), self.meta.project());
            let mut rules = self.granted.iter();
            rules.position(|rule| decide_in(std::iter::once(rule), s, &folders, project).is_some())
        });
        let effect = effect.or(granted.map(|n| self.granted.remove(n).effect));
        // It was given to the agent to look things up in.
        let own = std::fs::canonicalize(store.history_file(&self.meta.id)).ok();
        let history = |path: &str| own.is_some() && std::fs::canonicalize(path).ok() == own;
        let answer = match (effect, &request.kind) {
            (_, RequestKind::Edit { .. }) if read_only => {
                Some(deny("This session is read-only right now."))
            }
            (Some(Effect::Deny), _) => Some(deny("A rule set by the user forbids this.")),
            (_, RequestKind::Read { path }) if history(path) => {
                Some(Answer::Allow { command: None })
            }
            (Some(Effect::Allow), _) if !read_only => Some(Answer::Allow { command: None }),
            _ => None,
        };
        if let Some(answer) = answer {
            let word = if matches!(answer, Answer::Allow { .. }) {
                "Allowed"
            } else {
                "Denied"
            };
            self.status_line = format!("{word} by rule: {}", first_line(&request.title, 80));
            self.tell(Command::Answer {
                request: request.id,
                answer,
            });
            return false;
        }
        if let Some(problem) = rules
            .problem_in(self.meta.project())
            .filter(|_| subject.is_some())
        {
            request.reason = format!("{problem}. Until it is mended, everything is asked about.");
        }
        self.requests.retain(|r| r.id != request.id);
        self.requests.push(request);
        true
    }

    fn end_turn(&mut self, end: TurnEnd, store: &Store) {
        // Backends without an approval step give the plan as their answer.
        if self.meta.mode == Mode::Plan
            && !self.asks_plan
            && end == TurnEnd::Completed
            && let Some(text) = self.last_answer().map(String::from)
            && text.lines().count() > 3
        {
            self.save_plan(&text, store);
        }
        self.close_open_tools(if end == TurnEnd::Completed {
            ToolStatus::Done
        } else {
            ToolStatus::Stopped
        });
        let end = match end {
            TurnEnd::Failed(error) => {
                self.unsay(&error);
                TurnEnd::Failed(match crate::provider::needs_sign_in(&error) {
                    true => crate::provider::SIGN_IN.into(),
                    false => error,
                })
            }
            end => end,
        };
        match &end {
            TurnEnd::Failed(error) => self.push(Event::notice(Level::Error, error.clone())),
            // The last answer may have been what it cost.
            TurnEnd::Interrupted | TurnEnd::Completed if self.meta.limit_hit => {
                self.push(over_limit(self.meta.limit));
            }
            TurnEnd::Interrupted => self.push(Event::notice(Level::Info, "Stopped")),
            TurnEnd::Completed => {}
        }
        if end != TurnEnd::Completed && !self.interrupting {
            self.after_stop = 0;
        }
        if end != TurnEnd::Completed && !self.meta.queue.is_empty() && self.after_stop == 0 {
            self.meta.queue_paused = true;
        }
        self.meta.preview = self.preview();
        self.granted.clear();
        self.interrupting = false;
        self.meta.in_turn = false;
        self.note_waiting();
        self.meta.last_end = Some(end);
        self.meta.updated = now();
        self.end_review(store);
        if let (Some(start), Some(turn)) = (self.turn_started.take(), &mut self.meta.last_turn) {
            let waited = Duration::from_millis(self.waited);
            turn.seconds = start.elapsed().saturating_sub(waited).as_secs();
        }
        self.flush(store);
    }

    /// Some agents give an error as their answer as well, which reads twice.
    fn unsay(&mut self, error: &str) {
        let last = self.items.iter_mut().enumerate().next_back();
        if let Some((index, item)) = last
            && let Body::Assistant { text } = &mut item.body
            && text.trim() == error.trim()
        {
            text.clear();
            self.touch(index);
        }
    }

    fn close_open_tools(&mut self, status: ToolStatus) {
        // Those go on, with everything below them.
        let mut busy: HashSet<String> = self.tasks.iter().map(|t| t.id.clone()).collect();
        let mut stopped = Vec::new();
        for (index, item) in self.items.iter_mut().enumerate() {
            if item.parent.as_ref().is_some_and(|p| busy.contains(p)) {
                busy.insert(item.id.clone());
            }
            if let Body::Tool(tool) = &mut item.body
                && tool.status == ToolStatus::Running
                && !busy.contains(&item.id)
            {
                tool.status = status;
                stopped.push(index);
            }
        }
        for index in stopped {
            self.touch(index);
        }
    }

    fn touch(&mut self, index: usize) {
        self.untold.changed(index);
        self.note(index);
    }

    fn note(&mut self, index: usize) {
        self.dirty.insert(index);
        self.revision += 1;
        self.changed.insert(index, self.revision);
    }

    /// The items that changed after a view last looked, and what to pass next time.
    pub fn changes_since(&self, seen: u64) -> (u64, BTreeSet<usize>) {
        let new = self.changed.iter().filter(|(_, at)| **at > seen);
        (self.revision, new.map(|(index, _)| *index).collect())
    }

    fn push(&mut self, event: Event) {
        self.reduce(event);
    }

    /// Changes the transcript. The same path serves live events and those read from disk.
    fn reduce(&mut self, event: Event) {
        match event {
            Event::Item(mut item) => {
                // Items read from disk bring their times along.
                if item.updated == 0 {
                    item.updated = millis();
                    let before = self.index.get(&item.id).map(|i| &self.items[*i]);
                    item.waited = before.map_or(0, |i| i.waited);
                    item.started = before.map_or(item.updated, |i| i.started);
                }
                if let Body::Tool(tool) = &mut item.body {
                    cut(&mut tool.output);
                }
                let index = match self.index.get(&item.id) {
                    Some(index) => {
                        self.items[*index] = item;
                        *index
                    }
                    None => {
                        self.index.insert(item.id.clone(), self.items.len());
                        self.items.push(item);
                        self.items.len() - 1
                    }
                };
                self.touch(index);
            }
            Event::Cut { id } => {
                let Some(from) = self.index.get(&id).copied() else {
                    return;
                };
                self.items.truncate(from);
                self.index.retain(|_, index| *index < from);
                self.changed.retain(|index, _| *index < from);
                self.dirty.split_off(&from);
                self.untold.cut();
                self.plan.clear();
                self.plan_dirty = false;
            }
            Event::Delta { id, channel, text } => {
                let known = self.index.get(&id).copied();
                let index = match known {
                    Some(index) => index,
                    None => {
                        let text = String::new();
                        let body = match channel {
                            Channel::Assistant => Body::Assistant { text },
                            Channel::Thought => Body::Thought { text },
                            Channel::ToolOutput => return,
                        };
                        self.index.insert(id.clone(), self.items.len());
                        self.items.push(Item::new(id, None, body));
                        self.items.len() - 1
                    }
                };
                let now = millis();
                let item = &mut self.items[index];
                item.updated = now;
                let first = item.started == 0;
                if first {
                    item.started = now;
                }
                add(&mut item.body, &text);
                if known.is_none() || first {
                    return self.touch(index);
                }
                self.untold.grown(index, &text);
                self.note(index);
            }
            Event::Plan { entries } => {
                self.plan = entries;
                self.plan_dirty = true;
            }
            _ => {}
        }
    }

    /// Writes changed items and the metadata.
    pub fn flush(&mut self, store: &Store) {
        self.last_flush = Instant::now();
        let mut events: Vec<Event> = std::mem::take(&mut self.dirty)
            .into_iter()
            .map(|i| Event::Item(self.items[i].clone()))
            .collect();
        if std::mem::take(&mut self.plan_dirty) {
            events.push(Event::Plan {
                entries: self.plan.clone(),
            });
        }
        if let Err(error) = store.append(&self.meta.id, &events) {
            log::error!("could not save the transcript: {error:#}");
        }
        self.save_meta(store);
    }

    pub fn save_meta(&self, store: &Store) {
        // A page to open belongs to a server that is gone by the next start.
        let open = self.requests.iter();
        let open = open.filter(|r| !matches!(r.kind, RequestKind::Link { .. }));
        let meta = SessionMeta {
            open: open.cloned().collect(),
            ..self.meta.clone()
        };
        if let Err(error) = store.save_meta(&meta) {
            log::error!("could not save the session: {error:#}");
        }
    }
}

fn says_met(line: &str) -> bool {
    line.trim().trim_matches(['*', '`', '.', ' ']) == GOAL_MET
}

/// Milliseconds since 1970.
pub fn millis() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1)
}

fn over_limit(limit: Option<f64>) -> Event {
    let limit = limit.unwrap_or(0.);
    Event::notice(
        Level::Warning,
        format!("Stopped, because this session has reached its limit of ${limit}"),
    )
}

fn user_item(prompt: &Prompt) -> Event {
    Event::item(
        format!("user-{}", uuid::Uuid::new_v4()),
        Body::User(prompt.clone()),
    )
}

fn answers(event: &Event) -> bool {
    match event {
        Event::Item(item) => matches!(item.body, Body::Assistant { .. } | Body::Tool(_)),
        Event::Delta { channel, .. } => *channel == Channel::Assistant,
        _ => false,
    }
}

/// What an agent says bit by bit.
pub fn add(body: &mut Body, more: &str) {
    match body {
        Body::Assistant { text } | Body::Thought { text } | Body::User(Prompt { text, .. }) => {
            text.push_str(more)
        }
        Body::Tool(tool) => {
            tool.output.push_str(more);
            cut(&mut tool.output);
        }
        Body::Notice { .. } => {}
    }
}

/// Drops the middle of a long output: how it began and how it ended is what matters.
fn cut(output: &mut String) {
    if output.len() > MAX_TOOL_OUTPUT {
        // A running command adds more all the time, so there is room for some of it.
        let begin = output.floor_char_boundary(MAX_TOOL_OUTPUT / 4);
        let end = output.ceil_char_boundary(output.len() - MAX_TOOL_OUTPUT / 4);
        output.replace_range(begin..end, OUTPUT_GAP);
    }
}

/// What tells an agent about a decision when the one that asked for it is gone.
fn late_answer(request: &Request, answer: &Answer) -> String {
    let what = match &request.kind {
        RequestKind::Command { command, .. } => format!("run `{command}`"),
        RequestKind::Edit { paths, .. } => format!("edit {}", paths.join(", ")),
        RequestKind::Read { path } => format!("read {path}"),
        RequestKind::Plan { .. } => "carry out the plan".into(),
        _ => request.title.clone(),
    };
    match answer {
        Answer::Questions(answers) => {
            let RequestKind::Questions { questions } = &request.kind else {
                return "Go on.".into();
            };
            let lines = questions.iter().zip(answers).map(|(question, answer)| {
                let answer = match answer.as_slice() {
                    [] => "No answer".into(),
                    given => given.join(", "),
                };
                format!("{}\n{answer}", question.text)
            });
            format!(
                "Here are my answers to your questions. Go on with them.\n\n{}",
                lines.collect::<Vec<_>>().join("\n\n")
            )
        }
        Answer::Allow { command } => match (&request.kind, command) {
            (RequestKind::Plan { text }, plan) => {
                format!("Implement this plan:\n\n{}", plan.as_ref().unwrap_or(text))
            }
            (_, Some(command)) => format!("You may run `{command}`. Go on with it."),
            (_, None) => format!("You asked for this, and I allow it: {what}. Go on with it."),
        },
        Answer::Option(id) => {
            let choice = request.options.iter().find(|o| o.id == *id);
            let choice = choice.map_or(id, |o| &o.label);
            format!("You asked for this: {what}. My answer: {choice}")
        }
        Answer::Deny { feedback } => match feedback {
            Some(text) => format!("You asked for this, and I do not want it: {what}. {text}"),
            None => format!("You asked for this, and I do not want it: {what}. Go on without it."),
        },
    }
}

pub fn first_line(text: &str, max: usize) -> String {
    let line = text.trim().lines().next().unwrap_or_default().trim();
    if line.chars().count() <= max {
        return line.to_owned();
    }
    let short: String = line.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", short.trim_end())
}

/// Folder name for a worktree made from a message.
pub fn slug(text: &str) -> String {
    slug_with(text, &uuid::Uuid::new_v4().simple().to_string()[..4])
}

fn latin(letter: char) -> String {
    const LATIN: [&str; 32] = [
        "a", "b", "v", "g", "d", "e", "zh", "z", "i", "y", "k", "l", "m", "n", "o", "p", "r", "s",
        "t", "u", "f", "h", "ts", "ch", "sh", "sch", "", "y", "", "e", "yu", "ya",
    ];
    match letter.to_lowercase().next() {
        Some('ё') => "e".into(),
        Some(low @ 'а'..='я') => LATIN[low as usize - 'а' as usize].into(),
        _ => letter.into(),
    }
}

/// The same with a known ending, for a name that is shown before it is used.
pub fn slug_with(text: &str, end: &str) -> String {
    let text: String = text.chars().map(latin).collect();
    let words: Vec<String> = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(5)
        .map(str::to_ascii_lowercase)
        .collect();
    let mut name: String = words.join("-").chars().take(40).collect();
    if !name.is_empty() {
        name.push('-');
    }
    name + end
}

pub fn workspace_name(cwd: &std::path::Path) -> String {
    let name = cwd.file_name().map(|n| n.to_string_lossy().into_owned());
    match crate::host::split(cwd) {
        Some((host, path)) => {
            let name = path.file_name().map_or("/".into(), |n| n.to_string_lossy());
            format!("{name} [{}]", host.name())
        }
        None => name.unwrap_or_else(|| cwd.display().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::WorktreeInfo;
    use std::path::PathBuf;

    struct Fixture {
        store: Store,
        rules: RuleStore,
        session: Session,
        sent: UnboundedReceiver<Command>,
        _dir: tempfile::TempDir,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("data")).unwrap();
        let rules = RuleStore::load(dir.path().join("rules.json"));
        let mut session = Session::new(SessionMeta {
            cwd: dir.path().into(),
            ..Default::default()
        });
        let (tx, sent) = tokio::sync::mpsc::unbounded_channel();
        session.commands = Some(tx);
        session.meta.in_turn = true;
        Fixture {
            store,
            rules,
            session,
            sent,
            _dir: dir,
        }
    }

    impl Fixture {
        fn apply(&mut self, event: Event) -> bool {
            self.session.apply(event, &self.store, &self.rules)
        }
    }

    fn command(id: &str, text: &str) -> Event {
        Event::Request(Request {
            id: id.into(),
            item: None,
            title: "Run this command?".into(),
            reason: String::new(),
            kind: RequestKind::Command {
                command: text.into(),
                cwd: "/".into(),
                editable: true,
            },
            options: vec![],
        })
    }

    #[test]
    fn branches_have_latin_names() {
        assert_eq!(
            slug_with("Почини вход, ёжик: API №7", "x"),
            "pochini-vhod-ezhik-api-7-x"
        );
    }

    #[test]
    fn only_its_own_history_is_read_without_asking() {
        let mut f = fixture();
        let own = f.store.history_file(&f.session.meta.id);
        let dir = f._dir.path().to_owned();
        let fake = dir.join("repo").join(&f.session.meta.id);
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&fake).unwrap();
        std::fs::write(&own, "").unwrap();
        std::fs::write(dir.join("secret"), "").unwrap();
        std::os::unix::fs::symlink(dir.join("secret"), fake.join("history.md")).unwrap();
        let read = |id: &str, path: &std::path::Path| {
            Event::Request(Request {
                id: id.into(),
                item: None,
                title: "Read this file?".into(),
                reason: String::new(),
                kind: RequestKind::Read {
                    path: path.display().to_string(),
                },
                options: vec![],
            })
        };
        assert!(!f.apply(read("own", &own)));
        assert!(f.apply(read("fake", &fake.join("history.md"))));
        assert_eq!(f.session.requests.len(), 1);
        let deny = Rule {
            effect: Effect::Deny,
            pattern: format!("Read({})", own.display()),
        };
        f.rules.add(f.session.meta.project(), deny).unwrap();
        while f.sent.try_recv().is_ok() {}
        assert!(!f.apply(read("denied", &own)));
        let sent = f.sent.try_recv().unwrap();
        assert!(
            matches!(
                sent,
                Command::Answer {
                    answer: Answer::Deny { .. },
                    ..
                }
            ),
            "{sent:?}"
        );
    }

    #[test]
    fn transcript_survives_a_reload() {
        let mut f = fixture();
        let delta = |t: &str| Event::Delta {
            id: "a".into(),
            channel: Channel::Assistant,
            text: t.into(),
        };
        f.apply(delta("Hel"));
        f.apply(delta("lo"));
        f.apply(Event::item(
            "t",
            Body::Tool(Tool {
                name: "Shell".into(),
                ..Tool::default()
            }),
        ));
        f.apply(Event::Plan {
            entries: vec![PlanEntry {
                text: "x".into(),
                status: PlanStatus::Done,
            }],
        });
        f.apply(Event::TurnEnded {
            end: TurnEnd::Completed,
        });
        let meta = f.store.sessions().remove(0);
        let mut again = Session::restore(meta, &f.store);
        again.load(&f.store);
        assert_eq!(again.items, f.session.items);
        assert_eq!(
            again.items[0].body,
            Body::Assistant {
                text: "Hello".into()
            }
        );
        assert_eq!(again.plan.len(), 1);
        assert_eq!(again.state(), State::Ready);
    }

    /// What was sent, as it arrives on another computer.
    fn sent(update: Update) -> Update {
        serde_json::from_str(&serde_json::to_string(&update).unwrap()).unwrap()
    }

    #[test]
    fn a_copy_follows_its_original() {
        let mut f = fixture();
        let mut copy = Session::copy(sent(f.session.everything()));
        let delta = |id: &str, channel, text: &str| Event::Delta {
            id: id.into(),
            channel,
            text: text.into(),
        };
        let shell = |status| {
            let tool = Tool {
                name: "Shell".into(),
                status,
                ..Tool::default()
            };
            Event::item("t", Body::Tool(tool))
        };
        let long = "é".repeat(MAX_TOOL_OUTPUT / 3);
        let steps = [
            vec![delta("a", Channel::Assistant, "Hel")],
            vec![delta("a", Channel::Assistant, "lo"), delta("a", Channel::Assistant, "!")],
            vec![shell(ToolStatus::Running), delta("t", Channel::ToolOutput, "one")],
            vec![delta("t", Channel::ToolOutput, &long)],
            // The middle of it is dropped on both sides in the same way.
            vec![delta("t", Channel::ToolOutput, &long)],
            vec![command("r", "ls"), delta("a", Channel::Assistant, " again")],
            vec![Event::RequestClosed { id: "r".into() }],
            vec![Event::Status { text: "busy".into() }],
            vec![Event::TurnEnded { end: TurnEnd::Failed("no".into()) }],
        ];
        for events in steps {
            for event in events {
                f.apply(event);
            }
            let update = f.session.update().expect("something has changed");
            assert!(copy.follow(sent(update)));
            assert_eq!(copy.items, f.session.items);
            assert_eq!(copy.everything(), f.session.everything());
            assert_eq!(copy.state(), f.session.state());
            assert!(f.session.update().is_none(), "it is told once");
        }
        assert!(copy.is_live());
        // One that missed something says so, and starts over with everything.
        let mut late = Session::copy(Session::new(SessionMeta::default()).everything());
        f.apply(delta("a", Channel::Assistant, " more"));
        assert!(!late.follow(f.session.update().unwrap()));
        assert!(late.follow(sent(f.session.everything())));
        assert_eq!(late.items, f.session.items);
        assert_eq!(late.item("t"), f.session.item("t"));
    }

    #[test]
    fn a_crash_is_noticed_and_the_queue_waits() {
        let mut f = fixture();
        f.session.meta.queue.push("next".into());
        // Saved at once, without waiting for another event.
        f.apply(Event::item("t", Body::Tool(Tool::default())));
        let mut again = Session::restore(f.store.sessions().remove(0), &f.store);
        assert_eq!(again.state(), State::Blocked);
        assert!(again.reason().unwrap().contains("was restarted"));
        assert_eq!(again.next_prompt(&f.store), None);
        assert!(matches!(&again.items[0].body, Body::Tool(t) if t.status == ToolStatus::Stopped));
    }

    #[test]
    fn a_review_gives_model_and_mode_back() {
        let mut f = fixture();
        f.session.meta.model = Some("own".into());
        for crash in [false, true] {
            f.session.begin_review(Some("other".into()), true, &f.store);
            f.session.begin_review(Some("third".into()), true, &f.store);
            assert_eq!(f.session.meta.mode, Mode::Ask);
            f.session.meta.in_turn = true;
            f.session.save_meta(&f.store);
            if crash {
                let meta = f.session.meta.clone();
                f.session = Session::restore(meta, &f.store);
            } else {
                f.apply(Event::TurnEnded {
                    end: TurnEnd::Completed,
                });
            }
            let meta = &f.session.meta;
            assert_eq!(
                (meta.model.as_deref(), meta.mode),
                (Some("own"), Mode::Code)
            );
            assert!(meta.review_from.is_none());
        }
    }

    #[test]
    fn queue_continues_after_success_and_pauses_after_stop() {
        let mut f = fixture();
        f.session.meta.queue = vec!["one".into(), "two".into()];
        f.apply(Event::TurnEnded {
            end: TurnEnd::Completed,
        });
        assert_eq!(f.session.next_prompt(&f.store), Some("one".into()));
        f.session.meta.in_turn = true;
        f.session.stop(&f.store);
        assert_eq!(f.sent.try_recv().unwrap(), Command::Interrupt);
        f.apply(Event::TurnEnded {
            end: TurnEnd::Interrupted,
        });
        assert_eq!(f.session.next_prompt(&f.store), None);
        assert_eq!(f.session.meta.queue, [Prompt::from("two")]);
        assert_eq!(f.session.state(), State::Ready);
        f.session.meta.in_turn = true;
        assert_eq!(f.session.send_now(0, &f.store), None);
        f.apply(Event::TurnEnded {
            end: TurnEnd::Interrupted,
        });
        assert_eq!(f.session.next_prompt(&f.store), Some("two".into()));
        // Two in a row: the later one goes first, and none is lost.
        f.session.meta.queue = vec!["a".into(), "b".into(), "c".into()];
        f.session.meta.in_turn = true;
        assert_eq!(f.session.send_now(1, &f.store), None);
        assert_eq!(f.session.send_now(2, &f.store), None);
        f.apply(Event::TurnEnded {
            end: TurnEnd::Interrupted,
        });
        assert_eq!(f.session.next_prompt(&f.store), Some("c".into()));
        assert_eq!(f.session.meta.queue, [Prompt::from("b"), "a".into()]);
    }

    #[test]
    fn a_queued_message_changes_the_mode_when_its_turn_comes() {
        let mut f = fixture();
        f.session.meta.in_turn = true;
        let agent = crate::config::Settings::default().agents.remove(0);
        let rules = Arc::new(RuleStore::load("/nonexistent".into()));
        let runtime = Runtime::new();
        let text = "/plan look around";
        (f.session).submit(text.into(), When::Next, &agent, &f.store, &rules, &runtime);
        assert_eq!(f.session.meta.mode, Mode::Code);
        f.apply(Event::TurnEnded {
            end: TurnEnd::Completed,
        });
        let next = f.session.next_prompt(&f.store).unwrap();
        (f.session).submit(next, When::Now, &agent, &f.store, &rules, &runtime);
        assert_eq!(f.session.meta.mode, Mode::Plan);
        assert_eq!(f.sent.try_recv().unwrap(), Command::SetMode(Mode::Plan));
        assert_eq!(
            f.sent.try_recv().unwrap(),
            Command::Prompt("look around".into())
        );
    }

    #[test]
    fn an_emptied_queue_does_not_stay_paused() {
        let mut f = fixture();
        f.session.meta.queue_paused = true;
        f.session.meta.in_turn = true;
        let agent = crate::config::Settings::default().agents.remove(0);
        let runtime = Runtime::new();
        f.session.submit(
            "one".into(),
            When::Next,
            &agent,
            &f.store,
            &Arc::new(RuleStore::load("/nonexistent".into())),
            &runtime,
        );
        let end = TurnEnd::Completed;
        f.apply(Event::TurnEnded { end });
        assert_eq!(f.session.next_prompt(&f.store), Some("one".into()));
    }

    #[test]
    fn going_back_to_the_default_model_reaches_the_agent() {
        let mut f = fixture();
        let (sender, mut sent) = tokio::sync::mpsc::unbounded_channel();
        f.session.commands = Some(sender);
        // Unknown so far, so only a new process can go back to it.
        f.session.set_model(Some("big".into()), &f.store);
        f.session.set_model(None, &f.store);
        assert!(f.session.restart);
        f.session.restart = false;
        let current = Some("small".to_owned());
        let models = vec![];
        f.apply(Event::Models { models, current });
        f.session.set_model(Some("big".into()), &f.store);
        f.session.set_model(None, &f.store);
        assert!(!f.session.restart);
        assert_eq!(f.session.meta.model, None);
        let mut last = None;
        while let Ok(command) = sent.try_recv() {
            last = Some(command);
        }
        assert!(matches!(last, Some(Command::SetModel(m)) if m == "small"));
    }

    #[test]
    fn a_goal_goes_on_until_it_is_met() {
        let mut f = fixture();
        f.session.begin_goal(&Session::goal("tests pass"));
        let say = |f: &mut Fixture, id: &str, text: &str| {
            f.session.meta.in_turn = true;
            let text = text.into();
            f.apply(Event::item(id, Body::Assistant { text }));
            let end = TurnEnd::Completed;
            f.apply(Event::TurnEnded { end });
            f.session.next_prompt(&f.store)
        };
        let next = say(&mut f, "1", "Half done.").unwrap();
        assert!(next.context.contains("tests pass"));
        assert!(say(&mut f, "1b", "It is not GOAL MET yet.").is_some());
        assert_eq!(say(&mut f, "2", "Done.\nGOAL MET"), None);
        assert_eq!(f.session.meta.goal, None);
        assert_eq!(f.store.sessions()[0].goal, None);
        let bodies: Vec<_> = f
            .session
            .items
            .iter()
            .rev()
            .take(2)
            .map(|i| &i.body)
            .collect();
        assert!(matches!(bodies[0], Body::Notice { text, .. } if text == "The goal is met."));
        assert!(matches!(bodies[1], Body::Assistant { text } if text == "Done."));

        // Messages held back after Stop do not keep a goal from being worked on.
        f.session.meta.queue = vec!["later".into()];
        f.session.meta.queue_paused = true;
        f.session.begin_goal(&Session::goal("docs exist"));
        assert!(say(&mut f, "3", "Started.").is_some());
        assert_eq!(say(&mut f, "4", "GOAL MET"), None);
    }

    #[test]
    fn a_plan_is_saved_and_messages_remember_the_files() {
        let mut f = fixture();
        f.session.push(user_item(&"hi".into()));
        f.session.turn_item = f.session.items.last().map(|i| i.id.clone());
        f.session.push(user_item(&"and this".into()));
        let dir = f.session.meta.cwd.clone();
        f.apply(Event::Snapshot {
            dir,
            tree: "abc".into(),
        });
        assert_eq!(f.session.meta.snapshots[&f.session.items[0].id], "abc");
        let Event::Request(mut request) = command("1", "") else {
            unreachable!()
        };
        request.kind = RequestKind::Plan {
            text: "# Plan\n1. a".into(),
        };
        f.apply(Event::Request(request));
        assert_eq!(f.session.plan_text().unwrap(), "# Plan\n1. a\n");
    }

    #[test]
    fn one_answer_can_cover_a_whole_server() {
        let mut f = fixture();
        let tool = |id: &str, name: &str| {
            let Event::Request(mut request) = command(id, "") else {
                unreachable!()
            };
            request.kind = RequestKind::Other {
                subject: name.into(),
                detail: String::new(),
            };
            Event::Request(request)
        };
        f.apply(tool("1", "mcp__git__list"));
        let allow = Answer::Allow { command: None };
        f.session
            .answer("1", allow, Remember::ServerSession, &f.store, &f.rules);
        assert!(!f.apply(tool("2", "mcp__git__close")));
        assert!(f.apply(tool("3", "mcp__web__open")));
        assert!(f.rules.all().is_empty());
    }

    #[test]
    fn rules_answer_requests_but_not_in_read_only_modes() {
        let mut f = fixture();
        assert!(f.apply(command("1", "ls")));
        assert_eq!(f.session.state(), State::Blocked);
        f.session.answer(
            "1",
            Answer::Allow { command: None },
            Remember::Always,
            &f.store,
            &f.rules,
        );
        f.session.answer(
            "1",
            Answer::Allow { command: None },
            Remember::Always,
            &f.store,
            &f.rules,
        );
        assert!(!f.apply(command("2", "ls")), "answered by the saved rule");
        let mut answers = 0;
        while let Ok(Command::Answer {
            answer: Answer::Allow { .. },
            ..
        }) = f.sent.try_recv()
        {
            answers += 1;
        }
        assert_eq!(answers, 2, "each request is answered once");
        f.session.meta.mode = Mode::Plan;
        assert!(f.apply(command("3", "ls")), "plan mode still asks");
        f.rules
            .add(
                &f.session.meta.cwd,
                Rule::parse(Effect::Deny, "Exec(rm*)").unwrap(),
            )
            .unwrap();
        assert!(!f.apply(command("4", "rm x")));
        assert_eq!(f.session.requests.len(), 1);
    }

    #[test]
    fn a_worktree_session_shares_the_rules_of_its_project() {
        let mut f = fixture();
        let origin = PathBuf::from("/project");
        f.session.meta.worktree = Some(WorktreeInfo {
            path: f.session.meta.cwd.clone(),
            branch: None,
            origin: origin.clone(),
        });
        f.rules
            .add(&origin, Rule::parse(Effect::Deny, "Exec(rm*)").unwrap())
            .unwrap();
        assert!(
            !f.apply(command("1", "rm x")),
            "denied by the project's rule"
        );
        f.apply(command("2", "ls"));
        f.session.answer(
            "2",
            Answer::Allow { command: None },
            Remember::Always,
            &f.store,
            &f.rules,
        );
        assert_eq!(f.rules.for_project(&origin).len(), 2);
    }

    #[test]
    fn an_edited_command_is_what_gets_remembered() {
        let mut f = fixture();
        f.apply(command("1", "rm -rf /"));
        let answer = Answer::Allow {
            command: Some("ls".into()),
        };
        f.session
            .answer("1", answer, Remember::Session, &f.store, &f.rules);
        assert!(f.apply(command("2", "rm -rf /")));
        assert!(!f.apply(command("3", "ls")));
        assert!(f.rules.all().is_empty());
    }

    #[test]
    fn numbers_of_the_last_turn_leave_out_earlier_ones() {
        let mut f = fixture();
        let usage = |input, output, cost| {
            Event::Usage(Usage {
                input,
                output,
                cost: Some(cost),
                ..Default::default()
            })
        };
        let end = || Event::TurnEnded {
            end: TurnEnd::Completed,
        };
        f.apply(usage(100, 10, 1.));
        f.apply(end());
        f.apply(Event::TurnStarted);
        f.apply(usage(150, 30, 1.5));
        f.apply(end());
        let (_, spent) = f.session.spent().unwrap();
        assert_eq!((spent.input, spent.output, spent.cost), (50, 20, Some(0.5)));
    }

    #[test]
    fn a_limit_stops_the_work_until_it_is_raised() {
        let mut f = fixture();
        let cost = |cost| {
            Event::Usage(Usage {
                cost: Some(cost),
                ..Usage::default()
            })
        };
        f.session.meta.limit = Some(1.);
        f.session.meta.in_turn = true;
        f.session.begin_turn();
        f.session.meta.queue.push("next".into());
        f.apply(cost(0.9));
        assert!(!f.session.is_over() && !f.session.is_stopping());
        f.apply(cost(1.));
        assert!(f.session.is_stopping());
        f.apply(Event::TurnEnded {
            end: TurnEnd::Interrupted,
        });
        let last = f.session.items.last().map(|i| i.body.clone());
        assert!(matches!(last, Some(Body::Notice { text, .. }) if text.contains("limit of $1")));
        assert!(f.session.meta.limit_hit && f.session.next_prompt(&f.store).is_none());
        f.session.set_limit(Some(2.), &f.store);
        f.session.meta.queue_paused = false;
        assert_eq!(f.session.next_prompt(&f.store).unwrap().text, "next");
    }

    #[test]
    fn a_first_message_that_was_refused_is_known() {
        let mut f = fixture();
        f.session.push(user_item(&"hi".into()));
        let failed = || Event::TurnEnded {
            end: TurnEnd::Failed("not signed in".into()),
        };
        f.apply(failed());
        assert_eq!(f.session.refused(), Some("hi".into()));
        let text = "Hello".into();
        f.apply(Event::item("a", Body::Assistant { text }));
        f.apply(failed());
        assert_eq!(f.session.refused(), None);
    }

    #[test]
    fn an_agent_without_an_account_says_so_once() {
        let mut f = fixture();
        let text = String::from("Not logged in · Please run /login");
        f.apply(Event::item("a", Body::Assistant { text: text.clone() }));
        f.apply(Event::TurnEnded {
            end: TurnEnd::Failed(text),
        });
        assert_eq!(
            f.session.reason().as_deref(),
            Some(crate::provider::SIGN_IN)
        );
        let said = |i: &Item| matches!(&i.body, Body::Assistant { text } if !text.is_empty());
        assert!(!f.session.items.iter().any(said));
    }

    #[test]
    fn a_dead_agent_fails_the_turn_unless_it_was_stopped() {
        let mut f = fixture();
        f.apply(Event::Stopped {
            error: Some("boom".into()),
        });
        assert_eq!(f.session.reason().as_deref(), Some("boom"));
        assert!(!f.session.is_live());
        let mut f = fixture();
        f.session.stop(&f.store);
        f.apply(Event::Stopped {
            error: Some("killed".into()),
        });
        assert_eq!(f.session.state(), State::Ready);
    }

    #[test]
    fn a_message_after_stop_is_sent_once_the_agent_has_stopped() {
        let mut f = fixture();
        f.session.meta.queue = vec!["queued".into()];
        f.session.stop(&f.store);
        let agent = crate::config::Settings::default().agents.remove(0);
        let rules = Arc::new(RuleStore::load("/nonexistent".into()));
        let runtime = Runtime::new();
        for text in ["one", "two"] {
            let when = When::Now;
            f.session
                .submit(text.into(), when, &agent, &f.store, &rules, &runtime);
        }
        let end = TurnEnd::Interrupted;
        f.apply(Event::TurnEnded { end });
        assert_eq!(f.session.next_prompt(&f.store), Some("one".into()));
        f.session.meta.in_turn = true;
        let end = TurnEnd::Completed;
        f.apply(Event::TurnEnded { end });
        assert_eq!(f.session.next_prompt(&f.store), Some("two".into()));
        assert_eq!(f.session.next_prompt(&f.store), None, "the rest was paused");
        assert_eq!(f.session.meta.queue, [Prompt::from("queued")]);
    }

    #[test]
    fn a_queued_message_waits_while_it_is_edited() {
        let mut f = fixture();
        f.session.meta.queue = vec!["a".into(), "b".into(), "c".into()];
        assert_eq!(f.session.edit_queued(Some(1)), Some("b".into()));
        let end = TurnEnd::Completed;
        f.apply(Event::TurnEnded { end });
        assert_eq!(f.session.next_prompt(&f.store), Some("a".into()));
        assert_eq!(f.session.next_prompt(&f.store), None);
        assert_eq!(f.store.sessions()[0].queue.len(), 3, "nothing is lost");
        f.session.meta.in_turn = true;
        let agent = crate::config::Settings::default().agents.remove(0);
        let place = When::Place(f.session.editing().unwrap());
        f.session.submit(
            "new b".into(),
            place,
            &agent,
            &f.store,
            &Arc::new(RuleStore::load("/nonexistent".into())),
            &Runtime::new(),
        );
        assert_eq!(f.session.meta.queue, [Prompt::from("new b"), "c".into()]);
        f.session.meta.in_turn = false;
        assert_eq!(f.session.next_prompt(&f.store), Some("new b".into()));
    }

    #[test]
    fn waiting_for_an_answer_is_not_work() {
        let mut f = fixture();
        f.session.meta.in_turn = false;
        f.apply(Event::TurnStarted);
        f.apply(Event::item(
            "a",
            Body::Assistant {
                text: "I ask".into(),
            },
        ));
        f.apply(command("1", "make"));
        assert!(f.session.waiting.is_some());
        f.session.waiting = Some(millis() - 5000);
        assert!(f.session.waited(0..1, true) >= 5000, "it still waits");
        f.apply(Event::RequestClosed { id: "1".into() });
        assert!(f.session.waiting.is_none());
        assert!((5000..6000).contains(&f.session.items[0].waited));
        // Kept when the same step says more.
        f.apply(Event::item(
            "a",
            Body::Assistant {
                text: "I asked".into(),
            },
        ));
        assert!(f.session.waited(0..1, true) >= 5000);
        let end = TurnEnd::Completed;
        f.apply(Event::TurnEnded { end });
        assert_eq!(f.session.spent().unwrap().0, 0);
        assert_eq!(f.session.meta.last_end, Some(TurnEnd::Completed));
    }

    #[test]
    fn a_plan_that_was_approved_or_edited_is_not_written_over() {
        let mut f = fixture();
        let plan = |f: &mut Fixture, id: &str, text: &str| {
            let Event::Request(mut request) = command(id, "") else {
                unreachable!()
            };
            request.kind = RequestKind::Plan { text: text.into() };
            f.apply(Event::Request(request));
        };
        f.session.meta.mode = Mode::Plan;
        plan(&mut f, "1", "the plan");
        let text = "What I will do next:\n- a\n- b\n- c".into();
        f.apply(Event::item("a", Body::Assistant { text }));
        let end = TurnEnd::Completed;
        f.apply(Event::TurnEnded { end });
        assert_eq!(f.session.plan_text().unwrap(), "the plan\n");
        let first = f.session.meta.plan_file.clone().unwrap();
        plan(&mut f, "2", "a better plan");
        assert_eq!(f.session.meta.plan_file.as_ref(), Some(&first));
        std::fs::write(&first, "mine").unwrap();
        plan(&mut f, "3", "the last plan");
        assert_eq!(std::fs::read_to_string(first).unwrap(), "mine");
        assert_eq!(f.session.plan_text().unwrap(), "the last plan\n");
    }

    #[test]
    fn an_open_question_survives_the_end_of_the_app() {
        let mut f = fixture();
        f.apply(command("1", "make"));
        let mut again = Session::restore(f.store.sessions().remove(0), &f.store);
        assert_eq!(again.state(), State::Blocked);
        assert_eq!(again.requests.len(), 1);
        let allow = Answer::Allow { command: None };
        let told = again
            .answer("1", allow, Remember::Once, &f.store, &f.rules)
            .unwrap();
        assert!(told.text.contains("`make`"));
        // The agent asks again, and that was answered already, but only once.
        again.meta.in_turn = true;
        assert!(!again.apply(command("2", "make"), &f.store, &f.rules));
        assert!(again.apply(command("3", "make"), &f.store, &f.rules));
    }

    #[test]
    fn a_lasting_answer_settles_the_same_question_elsewhere() {
        let mut f = fixture();
        for id in ["1", "2"] {
            assert!(f.apply(command(id, "ls")));
        }
        assert!(f.apply(command("3", "rm x")));
        let allow = Answer::Allow { command: None };
        f.session
            .answer("1", allow, Remember::Session, &f.store, &f.rules);
        let open: Vec<&str> = f.session.requests.iter().map(|r| &*r.id).collect();
        assert_eq!(open, ["3"]);
    }

    #[test]
    fn a_copy_of_a_working_session_does_not_work_forever() {
        let mut f = fixture();
        f.apply(Event::item("t", Body::Tool(Tool::default())));
        f.session.meta.tuning.effort = Some("low".into());
        let copy = f.session.duplicate(&f.store).unwrap();
        assert_eq!(copy.meta.tuning.effort.as_deref(), Some("low"));
        let mut copy = Session::restore(copy.meta, &f.store);
        copy.load(&f.store);
        assert!(matches!(&copy.items[0].body, Body::Tool(t) if t.status == ToolStatus::Stopped));
    }

    #[test]
    fn a_long_output_keeps_its_end() {
        let mut output = format!("first{}error: last", "é".repeat(MAX_TOOL_OUTPUT));
        cut(&mut output);
        assert!(output.starts_with("first") && output.ends_with("error: last"));
        assert!(output.len() < MAX_TOOL_OUTPUT && output.contains(OUTPUT_GAP));
    }

    #[test]
    fn long_lines_and_slugs() {
        assert_eq!(first_line("  héllo wörld\nx", 6), "héllo…");
        assert!(slug("Fix the /login bug: now, please!").starts_with("fix-the-login-bug-now-"));
        assert_eq!(slug("日本").len(), 4);
    }
}
