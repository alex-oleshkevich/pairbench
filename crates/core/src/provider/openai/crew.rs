//! The subagents of a session. Each works on its own, with a conversation and a queue of
//! questions of its own, next to the agent that set it to work.

use super::*;
use crate::git::{self, Fork};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::{JoinHandle, spawn_blocking};

/// How a message begins that brings the report of a subagent.
pub(super) const REPORT: &str = "[Report of a subagent]";
/// So many may work at the same time.
const MAX_AT_WORK: usize = 10;
/// How long subagents that were stopped get for their last words.
const LAST_WORDS: Duration = Duration::from_secs(8);

/// What all agents of one session share.
pub(super) struct Crew {
    state: Mutex<State>,
    /// Where it is kept what they know, and where their copies of the project are.
    dir: PathBuf,
}

#[derive(Default)]
struct State {
    usage: Usage,
    members: Vec<Member>,
    /// How many there were in this session.
    count: usize,
    /// Subagents at work, or whose report was not taken yet.
    held: HashSet<String>,
    /// Cards that are there. Those of all agents are in one list.
    cards: HashSet<String>,
}

/// Nobody else may wake this subagent while it is held.
struct Hold(Arc<Crew>, String);

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.state().held.remove(&self.1);
    }
}

struct Member {
    work: Work,
    /// What the model calls it.
    name: String,
    boss: Option<String>,
    commands: UnboundedSender<Command>,
    news: UnboundedSender<News>,
    handle: Option<JoinHandle<()>>,
}

/// What an agent hears of those it set to work.
pub(super) enum News {
    Done(Box<Report>),
    /// The person does not want the agent to wait for this one.
    Behind(String),
}

pub(super) struct Report {
    /// Its card.
    id: String,
    /// What the card stands below.
    above: Option<String>,
    card: Tool,
    kept: Kept,
    /// Some it set to work have not ended, and use its copy.
    left: bool,
    _hold: Option<Hold>,
}

/// What stays of a subagent, so that it can go on later.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Kept {
    /// What the model calls it, such as `agent-2`. Empty for one that is not kept.
    pub name: String,
    pub title: String,
    pub profile: String,
    pub chat: Chat,
    /// Its own copy of the project, if it holds something that is not merged.
    pub fork: Option<Fork>,
    pub status: ToolStatus,
    pub report: String,
}

/// A subagent as the model asked for it.
struct Order {
    kept: Kept,
    task: String,
    behind: bool,
    hold: Option<Hold>,
}

impl Kept {
    /// Whether it could change files.
    fn writes(&self) -> bool {
        let tools = ["edit_file", "write_file", "delete_file", "bash"];
        !self.chat.read_only && tools.iter().any(|tool| self.chat.lists(tool))
    }

    fn last_words(&self) -> String {
        let mut last = String::new();
        for message in self.chat.messages.iter().rev() {
            let text = message["content"].as_str().unwrap_or_default();
            if message["role"] == "assistant" && !text.is_empty() {
                last.insert_str(0, text);
            } else if !last.is_empty() && text != CONTINUE {
                break;
            }
        }
        last
    }
}

impl Crew {
    pub fn new(context_file: &Path, usage: Usage) -> Self {
        let dir = context_file.with_file_name("agents");
        let number = |entry: std::io::Result<std::fs::DirEntry>| {
            let name = entry.ok()?.file_name();
            let name = name.to_str()?.strip_prefix("agent-")?;
            name.strip_suffix(".json")?.parse::<usize>().ok()
        };
        let known = std::fs::read_dir(&dir).into_iter().flatten();
        let state = State {
            usage,
            count: known.filter_map(number).max().unwrap_or(0),
            ..State::default()
        };
        Self {
            state: Mutex::new(state),
            dir,
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("not poisoned")
    }

    /// Changes what the session used, and tells the new sum.
    pub fn count(&self, change: impl FnOnce(&mut Usage)) -> Usage {
        let mut state = self.state();
        change(&mut state.usage);
        state.usage
    }

    /// Whether no other agent has a card with this id. It is taken now.
    pub fn is_new(&self, id: &str) -> bool {
        self.state().cards.insert(id.to_owned())
    }

    fn next_name(&self) -> String {
        let mut state = self.state();
        state.count += 1;
        format!("agent-{}", state.count)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.json"))
    }

    fn read(&self, name: &str) -> Option<Kept> {
        let fine = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        read_json(&self.file(name)).filter(|_| fine && !name.is_empty())
    }

    pub fn keep(&self, kept: &Kept) {
        if kept.name.is_empty() {
            return;
        }
        let result = std::fs::create_dir_all(&self.dir)
            .map_err(Into::into)
            .and_then(|_| write_json(&self.file(&kept.name), kept));
        if let Err(error) = result {
            log::error!("could not save what {} knows: {error:#}", kept.name);
        }
    }

    /// Shows who is at work.
    fn tell(&self, io: &Io) {
        // Under the lock, so that an older list never comes after a newer one.
        let state = self.state();
        io.send(Event::Tasks {
            tasks: state.members.iter().map(|m| m.work.clone()).collect(),
        });
    }

    fn hold(self: &Arc<Self>, name: &str) -> Option<Hold> {
        let new = self.state().held.insert(name.to_owned());
        new.then(|| Hold(self.clone(), name.to_owned()))
    }

    fn is_at_work(&self, name: &str) -> bool {
        self.state().members.iter().any(|m| m.name == name)
    }

    /// Whether somebody works for the agent with this card.
    fn works_for(&self, boss: &str) -> bool {
        let state = self.state();
        (state.members.iter()).any(|m| m.boss.as_deref() == Some(boss))
    }

    fn send(&self, id: &str, command: Command) {
        if let Some(member) = self.state().members.iter().find(|m| m.work.id == id) {
            let _ = member.commands.send(command);
        }
    }

    /// Ends all and gives them time to save what they know.
    pub async fn close(&self) {
        let handles: Vec<_> = {
            let mut state = self.state();
            (state.members.iter_mut())
                .filter_map(|member| {
                    let _ = member.commands.send(Command::Shutdown);
                    member.handle.take()
                })
                .collect()
        };
        let all = futures::future::join_all(handles);
        let _ = tokio::time::timeout(LAST_WORDS, all).await;
    }

    /// Hands commands to those they are for, also while the main agent is busy.
    pub async fn route(&self, mut from: UnboundedReceiver<Command>, main: UnboundedSender<Command>) {
        while let Some(command) = from.recv().await {
            let state = self.state();
            match &command {
                Command::Answer { request, .. } => {
                    let asked = |m: &&Member| {
                        let rest = request.strip_prefix(&m.work.id);
                        rest.is_some_and(|rest| rest.starts_with("/ask-"))
                    };
                    if let Some(member) = state.members.iter().find(asked) {
                        let _ = member.commands.send(command);
                        continue;
                    }
                }
                Command::StopTask(id) => {
                    if let Some(member) = state.members.iter().find(|m| m.work.id == *id) {
                        let _ = member.commands.send(Command::Interrupt);
                    }
                    continue;
                }
                Command::TaskBehind(id) => {
                    let movable = |m: &&Member| m.work.id == *id && m.work.movable;
                    if let Some(member) = state.members.iter().find(movable) {
                        let _ = member.news.send(News::Behind(id.clone()));
                    }
                    continue;
                }
                Command::SetMode(_) => {
                    for member in &state.members {
                        let _ = member.commands.send(command.clone());
                    }
                }
                _ => {}
            }
            drop(state);
            if main.send(command).is_err() {
                return;
            }
        }
    }
}

impl Loop {
    /// Whether this agent may set others to work.
    pub(super) fn may_hire(&self) -> bool {
        !self.spec.agent.no_subagents && self.chat.depth < self.chat.nesting.max(1)
    }

    /// A tool of the model: a new subagent, or an old one that goes on.
    fn order(&self, args: &Value) -> Result<Order> {
        let text = |key: &str| args[key].as_str().unwrap_or_default().trim().to_owned();
        let (task, title) = (text("task"), text("title"));
        if task.is_empty() {
            bail!("the task is missing");
        }
        let mut hold = None;
        let mut kept = match text("resume") {
            name if !name.is_empty() => {
                hold = self.crew.hold(&name);
                if hold.is_none() {
                    bail!("{name} is still at work. Wait for its report");
                }
                let kept = self.crew.read(&name);
                let mut kept =
                    kept.with_context(|| format!("there is no subagent {name} in this session"))?;
                // It may not do more than whoever wakes it, and stands below them now.
                kept.chat.read_only |= self.chat.read_only;
                kept.chat.depth = self.chat.depth + 1;
                kept.chat.nesting = kept.chat.nesting.min(self.chat.nesting);
                kept
            }
            _ => self.new_member(&text("profile"), None)?,
        };
        if !title.is_empty() {
            kept.title = title;
        }
        Ok(Order {
            kept,
            task,
            behind: args["background"] == true,
            hold,
        })
    }

    pub(super) fn new_member(&self, profile: &str, model: Option<String>) -> Result<Kept> {
        let profile = profile.strip_prefix("subagent_").unwrap_or(profile);
        let custom = self.custom.subagents.iter().find(|s| s.name == profile);
        let mut chat = match (profile, custom) {
            (_, Some(agent)) => Chat {
                model: match agent.model.as_deref() {
                    None => self.fast_model().or_else(|| self.model().ok()),
                    Some(name) => known_model(name).or_else(|| self.model().ok()),
                },
                tools: agent.tools.clone(),
                role: Some(agent.prompt.clone()),
                ..Chat::default()
            },
            ("explore", _) => Chat {
                model: self.fast_model().or_else(|| self.model().ok()),
                read_only: true,
                role: Some("You are a research helper for a coding agent. Find what you are asked for and report it with file paths and line numbers.".into()),
                ..Chat::default()
            },
            ("general", _) => Chat {
                model: self.model().ok(),
                role: Some("You are a helper for a coding agent. Do the task and report briefly what you did and what you checked.".into()),
                ..Chat::default()
            },
            _ => bail!("there is no subagent named {profile}"),
        };
        chat.model = model.or(chat.model);
        chat.read_only |= self.chat.read_only;
        chat.depth = self.chat.depth + 1;
        let own = custom.and_then(|agent| agent.max_nesting);
        chat.nesting = own.unwrap_or(self.chat.nesting);
        chat.name = profile.to_owned();
        Ok(Kept {
            profile: profile.to_owned(),
            chat,
            ..Kept::default()
        })
    }

    /// Carries out calls that ask for subagents. Those of one answer work at the same time.
    pub(super) async fn hire_all(
        &mut self,
        calls: &[Call],
    ) -> Result<HashMap<String, (String, bool)>, Stop> {
        let mut done = HashMap::new();
        let mut orders = Vec::new();
        for call in calls {
            let (args, context) = match self.check(call).await? {
                Step::Done(output, malformed) => {
                    done.insert(call.id.clone(), (output, malformed));
                    continue;
                }
                Step::Go { args, context } => (args, context),
            };
            if !self.may_hire() {
                let text = "Error: you may not use subagents here.".to_owned();
                done.insert(call.id.clone(), (text, true));
                continue;
            }
            match self.order(&args) {
                Ok(order) => orders.push((call, args, context, order)),
                Err(error) => {
                    let card = Tool {
                        name: "Agent".into(),
                        title: args["title"].as_str().unwrap_or("Subagent").into(),
                        tool: ToolKind::Agent,
                        input: args,
                        ..Tool::default()
                    };
                    done.insert(call.id.clone(), (self.failed(call, card, error), true));
                }
            }
        }
        let reads_only = self.read_only();
        let writes = |order: &Order| !reads_only && order.kept.writes();
        let dir = self.spec.cwd.clone();
        // Two agents that change the same files at the same time would undo each other's work.
        let apart = orders.iter().any(|(.., order)| writes(order))
            && spawn_blocking(move || git::root(&dir).is_some()).await?;
        let many = orders.iter().filter(|(.., o)| writes(o)).count() > 1;
        let mut waits = Vec::new();
        for (call, args, context, mut order) in orders {
            let writes = writes(&order);
            let own = writes && apart && (many || order.behind) || order.kept.fork.is_some();
            // Without git there is no way to bring its changes together with those of others.
            let alone = writes && !own;
            let told = match order.behind && alone {
                true => "\n[It did not run in the background, because this folder is no git repository.]",
                false => "",
            };
            order.behind &= !alone;
            let behind = order.behind;
            let text = match self.hire(&call.id, order, own).await? {
                Err(text) => Some(text),
                Ok(name) if behind => Some(format!(
                    "{name} works in the background. Its report comes to you as a message by itself. Go on with something else, or end your answer if there is nothing else to do. Do not do its work yourself."
                )),
                Ok(_) => None,
            };
            let output = match text {
                Some(text) => text,
                None if alone && many => {
                    let mut texts = self.wait_for(vec![call.id.clone()]).await?;
                    texts.remove(&call.id).unwrap_or_default() + told
                }
                None => {
                    waits.push((call, args, context, told));
                    continue;
                }
            };
            let output = self.finish(call, &args, context, output, false).await?;
            done.insert(call.id.clone(), (output, false));
        }
        let ids = waits.iter().map(|(call, ..)| call.id.clone()).collect();
        let mut texts = self.wait_for(ids).await?;
        for (call, args, context, told) in waits {
            let output = texts.remove(&call.id).unwrap_or_default() + told;
            let output = self.finish(call, &args, context, output, false).await?;
            done.insert(call.id.clone(), (output, false));
        }
        Ok(done)
    }

    /// Runs one subagent and waits for it. Its conversation comes back with its report.
    pub(super) async fn have_done(
        &mut self,
        call: &Call,
        mut kept: Kept,
        title: &str,
        task: String,
    ) -> Result<String, Stop> {
        kept.title = title.to_owned();
        let order = Order {
            kept,
            task,
            behind: false,
            hold: None,
        };
        match self.hire(&call.id, order, false).await? {
            Err(text) => Ok(text),
            Ok(_) => {
                let mut texts = self.wait_for(vec![call.id.clone()]).await?;
                Ok(texts.remove(&call.id).unwrap_or_default())
            }
        }
    }

    /// Sets a subagent to work. Gives its name, or why it does not work.
    async fn hire(
        &mut self,
        id: &str,
        order: Order,
        own: bool,
    ) -> Result<Result<String, String>, Stop> {
        let Order {
            mut kept,
            task,
            behind,
            mut hold,
        } = order;
        let lead = kept.profile == SIDEKICK;
        let mut card = Tool {
            name: "Agent".into(),
            title: match kept.title.is_empty() {
                true => kept.profile.clone(),
                false => format!("{} ({})", kept.title, kept.profile),
            },
            tool: ToolKind::Agent,
            input: json!({ "task": task }),
            ..Tool::default()
        };
        self.show(id, Body::Tool(card.clone()));
        let busy = self.crew.state().members.len() >= MAX_AT_WORK;
        let place = self.crew.dir.join(format!("copy-{}", uuid::Uuid::new_v4().simple()));
        let copied = match own && kept.fork.is_none() && !busy {
            true => {
                let dir = self.spec.cwd.clone();
                let work = spawn_blocking(move || git::fork(&dir, &place));
                let work = stoppable(&mut self.io, &mut self.waiting, work).await?;
                work?.map(Some)
            }
            false => Ok(kept.fork.take()),
        };
        let ready = match copied {
            _ if busy => Err(anyhow!("{MAX_AT_WORK} subagents are at work already. Wait for a report")),
            Err(error) => Err(error.context("it could not get a copy of the project")),
            Ok(fork) => {
                kept.fork = fork;
                let mut folders = self.spec.folders();
                let mut original = self.spec.original.clone();
                if let Some(fork) = &kept.fork {
                    // The others have no copies, and somebody else may be at work there.
                    let below = fork.dir.strip_prefix(&fork.root).map_or(0, |p| p.components().count());
                    let cwd = rules::resolve(&self.spec.cwd, &self.spec.cwd);
                    original = Some(Arc::new(rules::Original {
                        copy: fork.root.clone(),
                        root: cwd.ancestors().nth(below).unwrap_or(&cwd).to_owned(),
                        folders,
                        above: original,
                    }));
                    folders = vec![fork.dir.clone()];
                }
                let sandbox = self.sandbox.as_ref().map(|s| s.beside(&folders));
                Ok((folders, original, sandbox))
            }
        };
        let (folders, original, sandbox) = match ready {
            Ok(ready) => ready,
            Err(error) => {
                let text = format!("Error: {error:#}.");
                card.status = ToolStatus::Failed;
                card.output = text.clone();
                self.show(id, Body::Tool(card));
                return Ok(Err(text));
            }
        };
        if kept.name.is_empty() && !lead {
            kept.name = self.crew.next_name();
            hold = self.crew.hold(&kept.name);
        }
        kept.status = ToolStatus::Running;
        kept.chat.parent = Some(id.to_owned());
        (kept.chat.messages).push(json!({ "role": "user", "content": task }));
        let movable = !behind && !lead && (own || !kept.writes());
        let (commands, receiver) = unbounded_channel();
        let (desk, news) = unbounded_channel();
        let name = kept.name.clone();
        let child = Loop {
            spec: SessionSpec {
                cwd: folders[0].clone(),
                extra: folders[1..].to_vec(),
                original,
                ..self.spec.clone()
            },
            io: Io {
                commands: receiver,
                events: self.io.events.clone(),
            },
            api: self.api.clone(),
            waiting: VecDeque::new(),
            usage: Usage {
                window: self.usage.window,
                ..Usage::default()
            },
            stream_usage: self.stream_usage,
            counter: 0,
            custom: self.custom.clone(),
            servers: self.servers.clone(),
            begun: true,
            last: ToolStatus::Done,
            sidekick: vec![],
            context: vec![],
            sandbox,
            resumed: true,
            prompt_id: self.prompt_id.clone(),
            // What the skill of its boss allows is not for others.
            following: vec![],
            said: None,
            broken: BTreeMap::new(),
            switched: BTreeMap::new(),
            crew: self.crew.clone(),
            desk,
            news,
            later: vec![],
            chat: std::mem::take(&mut kept.chat),
            kept: Some(kept),
        };
        let member = Member {
            work: Work {
                id: id.to_owned(),
                title: card.title.clone(),
                agent: true,
                movable,
            },
            name: name.clone(),
            boss: self.chat.parent.clone(),
            commands,
            news: self.desk.clone(),
            handle: None,
        };
        self.crew.state().members.push(member);
        self.crew.tell(&self.io);
        let above = self.chat.parent.clone();
        let handle = tokio::spawn(child.work(id.to_owned(), above, card, self.desk.clone(), hold));
        let mut state = self.crew.state();
        if let Some(member) = state.members.iter_mut().find(|m| m.work.id == id) {
            member.handle = Some(handle);
        }
        drop(state);
        Ok(Ok(name))
    }

    /// What a subagent does from its task to its report.
    fn work(
        mut self,
        id: String,
        above: Option<String>,
        mut card: Tool,
        boss: UnboundedSender<News>,
        hold: Option<Hold>,
    ) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            let end = self.until_done(&id).await;
            if end.is_err() {
                // Those below use its folder, and only this one can take what they did.
                let below: Vec<String> = (self.crew.state().members.iter())
                    .filter(|m| m.boss.as_deref() == Some(id.as_str()))
                    .map(|m| m.work.id.clone())
                    .collect();
                self.recall(below, matches!(end, Err(Stop::Shutdown))).await;
            }
            let left = self.crew.works_for(&id);
            self.close_open_calls();
            let mut kept = self.kept.take().unwrap_or_default();
            kept.chat = std::mem::take(&mut self.chat);
            let mut last = kept.last_words();
            if last.is_empty() {
                last = "It finished without a report.".into();
            }
            (kept.status, kept.report) = match end {
                Ok(()) => (ToolStatus::Done, last),
                Err(Stop::Failed(error)) => {
                    let text = format!("Error: {error:#}\nIts last words: {last}");
                    (ToolStatus::Failed, text)
                }
                Err(Stop::Interrupted | Stop::Shutdown) => {
                    let text = format!(
                        "The user stopped this subagent. Do not start it again unasked. Its last words: {last}"
                    );
                    (ToolStatus::Stopped, text)
                }
            };
            self.crew.keep(&kept);
            if let Some(cost) = self.usage.cost {
                card.title += &match cost < 0.01 {
                    true => " · under $0.01".to_owned(),
                    false => format!(" · ${cost:.2}"),
                };
            }
            card.status = kept.status;
            card.output = kept.report.clone();
            let body = Body::Tool(card.clone());
            self.io
                .send(Event::Item(Item::new(&id, above.clone(), body)));
            self.crew.state().members.retain(|m| m.work.id != id);
            self.crew.tell(&self.io);
            let _ = boss.send(News::Done(Box::new(Report {
                id,
                above,
                card,
                kept,
                left,
                _hold: hold,
            })));
        })
    }

    async fn until_done(&mut self, id: &str) -> Result<(), Stop> {
        loop {
            self.steps().await?;
            // It answers for those it set to work itself.
            if !self.crew.works_for(id) && self.news.is_empty() && self.later.is_empty() {
                return Ok(());
            }
            let news = stoppable(&mut self.io, &mut self.waiting, self.news.recv()).await?;
            self.later.extend(news);
        }
    }

    /// Waits for the reports of these.
    async fn wait_for(&mut self, mut ids: Vec<String>) -> Result<HashMap<String, String>, Stop> {
        let mut texts = HashMap::new();
        // One may have finished while the agent waited for another.
        for news in std::mem::take(&mut self.later) {
            match news {
                News::Done(report) if ids.contains(&report.id) => {
                    ids.retain(|id| *id != report.id);
                    texts.insert(report.id.clone(), self.take(*report).await);
                }
                news => self.later.push(news),
            }
        }
        while !ids.is_empty() {
            let news = match stoppable(&mut self.io, &mut self.waiting, self.news.recv()).await {
                Ok(news) => news,
                Err(stop) => {
                    self.recall(ids, matches!(stop, Stop::Shutdown)).await;
                    return Err(stop);
                }
            };
            match news {
                Some(News::Behind(id)) if ids.contains(&id) => {
                    ids.retain(|other| *other != id);
                    let mut state = self.crew.state();
                    if let Some(member) = state.members.iter_mut().find(|m| m.work.id == id) {
                        member.work.movable = false;
                    }
                    drop(state);
                    self.crew.tell(&self.io);
                    texts.insert(id, "The user moved this subagent to the background. It goes on, and its report comes to you as a message by itself.".into());
                }
                Some(News::Done(report)) if ids.contains(&report.id) => {
                    ids.retain(|id| *id != report.id);
                    let id = report.id.clone();
                    texts.insert(id, self.take(*report).await);
                }
                Some(news) => self.later.push(news),
                None => break,
            }
        }
        Ok(texts)
    }

    /// Ends those the agent waited for, since it was stopped itself.
    async fn recall(&mut self, mut ids: Vec<String>, for_good: bool) {
        for id in &ids {
            self.crew.send(id, match for_good {
                true => Command::Shutdown,
                false => Command::Interrupt,
            });
        }
        let end = tokio::time::Instant::now() + LAST_WORDS;
        while !ids.is_empty()
            && let Ok(Some(news)) = tokio::time::timeout_at(end, self.news.recv()).await
        {
            match news {
                News::Done(report) if ids.contains(&report.id) => {
                    ids.retain(|id| *id != report.id);
                    let text = self.take(*report).await;
                    self.context.push(text);
                }
                news => self.later.push(news),
            }
        }
    }

    /// Reports that came by themselves, as messages of this conversation.
    pub(super) async fn hear(&mut self) -> bool {
        while let Ok(news) = self.news.try_recv() {
            self.later.push(news);
        }
        let mut heard = false;
        for news in std::mem::take(&mut self.later) {
            if let News::Done(report) = news {
                let text = self.take(*report).await;
                let text = format!("{REPORT} {text}");
                (self.chat.messages).push(json!({ "role": "user", "content": text }));
                heard = true;
            }
        }
        heard
    }

    /// While the agent has nothing to do. True if it has now.
    pub(super) async fn hear_idle(&mut self, news: News) -> bool {
        match news {
            News::Behind(_) => false,
            // The person did that, so nothing has to be said about it before they ask.
            News::Done(report) if report.kept.status == ToolStatus::Stopped => {
                let text = self.take(*report).await;
                self.context.push(text);
                false
            }
            news => {
                self.later.push(news);
                true
            }
        }
    }

    /// Accepts a report: what the subagent changed in its copy comes into the folder of this one.
    async fn take(&mut self, report: Report) -> String {
        let Report {
            id,
            above,
            mut card,
            mut kept,
            left,
            _hold,
        } = report;
        self.last = kept.status;
        if kept.profile == SIDEKICK {
            // Also after a stop, so that it knows what it did.
            self.sidekick = std::mem::take(&mut kept.chat.messages);
            return kept.report;
        }
        let mut notes = Vec::new();
        if let Some(fork) = kept.fork.take() {
            let (dir, copy) = (self.spec.cwd.clone(), fork.clone());
            let finished = kept.status == ToolStatus::Done;
            let work = spawn_blocking(move || match finished {
                _ if left => bail!("some it set to work have not ended yet"),
                true => git::join(&copy, &dir),
                // Half of the work helps nobody, but it is not thrown away.
                false if git::is_changed(&copy)? => bail!("it did not finish"),
                false => Ok(git::Joined::default()),
            });
            let result = work.await.map_err(Into::into).and_then(|result| result);
            match result {
                Ok(joined) => {
                    if joined.problems.is_empty() {
                        let (dir, copy) = (self.spec.cwd.clone(), fork.clone());
                        let gone = spawn_blocking(move || git::drop_fork(&dir, &copy)).await;
                        if let Ok(Err(error)) = gone {
                            log::warn!("the copy of {} is still there: {error:#}", kept.name);
                        }
                    } else {
                        notes.push(format!("Its own copy is still in {}.", fork.dir.display()));
                        kept.fork = Some(fork);
                    }
                    if !joined.files.is_empty() {
                        notes.push(format!(
                            "It worked in a copy of the project. Its changes are in your folder now: {}.",
                            joined.files.join(", ")
                        ));
                    }
                    if !joined.conflicts.is_empty() {
                        let files = joined.conflicts.join(", ");
                        notes.push(format!(
                            "The same lines were changed on both sides, so there are conflict markers in {files}. Settle them before you go on."
                        ));
                        self.io.send(Event::notice(
                            Level::Warning,
                            format!("“{}” changed the same lines as others in {files}. Both versions are marked there, and the agent was told to settle it.", card.title),
                        ));
                    }
                    for problem in joined.problems {
                        self.io.send(Event::notice(Level::Warning, problem.clone()));
                        notes.push(problem);
                    }
                }
                Err(error) => {
                    notes.push(format!(
                        "Its changes are not in your folder: {error:#}. They are in {}. Resume it to let it finish.",
                        fork.dir.display()
                    ));
                    kept.fork = Some(fork);
                }
            }
            self.crew.keep(&kept);
        }
        let mut text = kept.report.clone();
        if !notes.is_empty() {
            text = format!("{text}\n\n[{}]", notes.join(" "));
            card.output = text.clone();
            let body = Body::Tool(card.clone());
            self.io.send(Event::Item(Item::new(&id, above, body)));
        }
        let word = match kept.status {
            ToolStatus::Done => "has finished",
            ToolStatus::Failed => "failed",
            _ => "was stopped",
        };
        format!(
            "{} ({}) {word}. To let it go on with what it knows, pass \"resume\": \"{}\".\n\n{text}",
            kept.name, card.title, kept.name
        )
    }

    /// How a subagent is getting on.
    pub(super) fn look_after(&self, name: &str) -> Result<String> {
        let kept = self.crew.read(name);
        let kept = kept.with_context(|| format!("there is no subagent {name} in this session"))?;
        if !self.crew.is_at_work(name) {
            let text = match kept.report.as_str() {
                "" => format!("Its last words: {}", kept.last_words()),
                report => report.to_owned(),
            };
            return Ok(format!("{name} is not at work.\n\n{text}"));
        }
        let steps = kept.chat.messages.iter();
        let steps = steps.filter(|m| m["role"] == "tool").count();
        let last = kept.last_words();
        Ok(format!(
            "{name} is at work, with {steps} tool calls so far. Its report will come by itself. Its last words: {}",
            if last.is_empty() { "none yet" } else { &last }
        ))
    }
}
