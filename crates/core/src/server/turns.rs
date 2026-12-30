//! Messages to an agent, and what comes back.

use super::sessions::summary;
use super::*;
use crate::assist::{self, Codemap};
use crate::config::Backend;
use crate::customize::{self, Customizations};
use crate::event::{Event, TurnEnd};
use crate::provider;
use crate::store::read_json;

/// Agent events are applied at most this often, so fast streams do not flood the window.
const COALESCE: Duration = Duration::from_millis(33);
/// More errors would only be the same mistake again.
const MANY: usize = 20;

const LONG_PLAN: &str = "\n\nThe user wants an extensive plan. Explore widely, compare different ways to do it, and ask \
    at least one question that matters for the plan before you write it.";

const SECRETS: &str = "\n\n`@secret:NAME` above stands for a secret that is kept outside the conversation. Never write \
    the mention itself into a file or a command: the program would get it in place of the value. Call the tool \
    `secret` of the MCP server `pairbench` with this NAME first (search for the tool if you do not see it), and use \
    what it gives.";

/// Words that ask for a plan, and for more than the usual one.
pub fn wants_long_plan(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric()).any(|word| {
        let known = ["megaplan", "ultraplan", "masterplan"];
        known.iter().any(|k| word.eq_ignore_ascii_case(k))
    })
}

/// Whether a message may name something that is looked up for it.
fn refers(text: &str) -> bool {
    text.contains(['@', '/']) || wants_long_plan(text)
}

/// What files say about the words of a message.
#[derive(Default)]
struct Known {
    custom: Customizations,
    /// The instructions of the skill it starts with, or why they cannot be read.
    skill: Option<Result<String, String>>,
}

impl Known {
    fn read(cwd: &Path, extra: &[PathBuf], trusted: bool, backend: Backend, text: &str) -> Self {
        let custom = customize::load_all(cwd, extra, trusted);
        let skill = text.strip_prefix('/').and_then(|rest| {
            // The other computer cannot be reached.
            if host::of(cwd).is_some() && custom.skills.is_empty() && custom.rules.is_empty() {
                let problem = custom.problems.first()?;
                return Some(Err(format!("{problem}.")));
            }
            let (name, arguments) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            // Claude Code finds the skills in its own folders by itself.
            let own = |path: &Path| {
                backend == Backend::Claude && path.components().any(|c| c.as_os_str() == ".claude")
            };
            let skill = custom.skill(name).filter(|s| !own(&s.path))?;
            let text = skill.load(arguments);
            Some(text.map_err(|e| format!("The skill {name} could not be read: {e:#}.")))
        });
        Self { custom, skill }
    }
}

/// The plans agents wrote, newest first, by the names of their files.
pub fn plans(dir: &Path) -> Vec<(String, PathBuf)> {
    let files = std::fs::read_dir(dir).into_iter();
    let mut files: Vec<_> = files
        .flatten()
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "md"))
        .map(|f| (f.metadata().and_then(|m| m.modified()).ok(), f.path()))
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    let named = files.into_iter().filter_map(|(_, path)| {
        let name = path.file_stem()?.to_string_lossy().into_owned();
        Some((name, path))
    });
    named.collect()
}

impl Server {
    /// A message from a person. It goes back to them if it could not be sent.
    pub(super) fn send(
        &mut self,
        id: &str,
        prompt: Prompt,
        when: When,
        terminal: Option<String>,
    ) {
        if self.sessions.find(id).is_some_and(|s| s.meta.archived) {
            self.set_done(id, false);
        }
        if !self.submit(id, prompt.clone(), when, terminal) {
            self.say(News::Unsent(id.into(), prompt));
        }
    }

    /// Returns whether the message was taken. If not, the person was told why.
    pub(super) fn submit(
        &mut self,
        id: &str,
        prompt: Prompt,
        when: When,
        terminal: Option<String>,
    ) -> bool {
        if !self.switch(id) {
            return false;
        }
        let Some(session) = self.sessions.find(id) else {
            return false;
        };
        // It may have moved since the person took it out to change it.
        let when = match when {
            When::Place(_) => session.editing().map_or(When::Next, When::Place),
            when => when,
        };
        if self.copying.contains(id) {
            let text = "The conversation is still being copied. Send the message again in a moment.";
            self.message(Level::Info, text);
            return false;
        }
        let meta = &session.meta;
        let Some(agent) = self.runnable(&meta.agent) else {
            let name = meta.agent.trim_start_matches("acp:");
            let text = format!("The agent “{name}” is no longer set up. Add it in Settings.");
            self.message(Level::Error, text);
            return false;
        };
        if !prompt.context.is_empty() || !prompt.text.contains(['@', '/']) {
            self.submit_known(id, prompt, when, terminal, Known::default(), agent);
            return true;
        }
        let (dir, trusted) = (meta.cwd.clone(), self.store.is_trusted(&meta.cwd));
        let extra: Vec<_> = meta.extra.iter().map(|e| e.dir.clone()).collect();
        let (far, text) = (far(meta).is_some(), prompt.text.clone());
        let backend = agent.backend;
        let read = move || Known::read(&dir, &extra, trusted, backend, &text);
        if !far {
            self.submit_known(id, prompt, when, terminal, read(), agent);
            return true;
        }
        // Another computer may take its time.
        let id = id.to_owned();
        self.later(read, move |this, known| {
            this.submit_known(&id, prompt, when, terminal, known, agent)
        });
        true
    }

    fn switch(&mut self, id: &str) -> bool {
        let Some(session) = self.sessions.find(id).filter(|s| !s.is_running()) else {
            return true;
        };
        let Some(to) = &session.meta.switch else {
            return true;
        };
        let name = |id: &str| {
            let agent = self.setup.agents.iter().find(|a| a.id == id);
            agent.map(|a| (a.name.clone(), provider::supported_modes(a.backend)))
        };
        let Some((new, modes)) = name(&to.agent) else {
            let text = format!(
                "The agent “{}” is not set up. Add it in Settings.",
                to.agent
            );
            self.message(Level::Error, text);
            return false;
        };
        let old = name(&session.meta.agent).map_or(session.meta.agent.clone(), |(name, _)| name);
        self.with(id, |s, store| {
            s.switch((&old, &new), store);
            if !modes.contains(&s.meta.mode) {
                s.set_mode(Mode::Code, store);
            }
        });
        true
    }

    fn submit_known(
        &mut self,
        id: &str,
        prompt: Prompt,
        when: When,
        terminal: Option<String>,
        known: Known,
        agent: Agent,
    ) {
        let Some(session) = self.sessions.find(id) else {
            return;
        };
        // The bare command would mean nothing to the agent.
        if let Some(Err(error)) = known.skill {
            let text = format!("{error} The message was not sent, it is in the field again.");
            self.message(Level::Error, text);
            return self.say(News::Unsent(id.into(), prompt));
        }
        let queue = &session.meta.queue;
        let old = match when {
            When::Place(n) => queue.get(n).cloned(),
            _ => None,
        };
        let typed = prompt.context.is_empty();
        let mut prompt = self.expand(id, known, terminal, prompt);
        if let Some(old) = old
            && typed
            && old.goal.is_none()
            && !refers(&old.text)
        {
            // It came with more than its text, such as the output of a failed check.
            prompt.context.insert_str(0, &old.context);
        }
        self.add_news(id, &mut prompt);
        if let Some(goal) = prompt.text.strip_prefix("/goal ") {
            let goal = Session::goal(goal.trim());
            prompt = Prompt {
                images: prompt.images,
                context: prompt.context + &goal.context,
                ..goal
            };
        }
        if let Some(goal) = &prompt.goal {
            let about = Session::goal(goal).context;
            if !prompt.context.contains(&about) {
                prompt.context.push_str(&about);
            }
        }
        if let Some(hub) = &self.runtime.browser {
            hub.new_turn(id);
        }
        let full = self.must_wait(id);
        let Some(session) = self.sessions.find_mut(id) else {
            return;
        };
        let begun = !session.meta.in_turn;
        if begun && full && !matches!(when, When::Place(_)) {
            session.hold(prompt, &self.store);
            return self.mark(id, true);
        }
        // It is for the other agent, so it does not join the turn of this one.
        let when = match when {
            When::Now if session.meta.switch.is_some() => When::Next,
            when => when,
        };
        let (store, rules, runtime) = (&self.store, &self.rules, &self.runtime);
        let joins = provider::can_steer(agent.backend) || begun || session.is_stopping();
        let waiting = session.meta.queue.len();
        let events = session.submit(prompt, when, &agent, store, rules, runtime);
        if when == When::Now && !joins && session.meta.queue.len() > waiting {
            session.send_now(session.meta.queue.len() - 1, store);
        }
        let begun = begun && session.meta.in_turn;
        if let Some(events) = events {
            self.pump(id, events);
        }
        self.mark(id, true);
        if begun {
            self.say(News::Began(id.into()));
        }
    }

    fn is_full(&self) -> bool {
        let most = self.setup.most;
        most > 0 && self.sessions.iter().filter(|s| s.is_running()).count() >= most
    }

    fn must_wait(&self, id: &str) -> bool {
        // Whoever started a session may wait for its answer and keeps its own place until then.
        let waited_for = |s: &Session| s.meta.parent.is_some() && !s.meta.side;
        self.is_full() && !self.sessions.find(id).is_some_and(waited_for)
    }

    /// Lets those begin that waited until fewer sessions work.
    pub(super) fn release(&mut self) {
        while !self.is_full() {
            let waits = self.sessions.iter().filter(|s| s.meta.held && !s.is_running());
            let Some(id) = waits.min_by_key(|s| s.meta.updated).map(|s| s.meta.id.clone()) else {
                return;
            };
            self.with(&id, |s, _| s.meta.held = false);
            self.resume_queue(&id);
        }
    }

    /// Sends what was taken out of the queue, and puts it back if that is not possible.
    fn submit_queued(&mut self, id: &str, prompt: Prompt) {
        if self.must_wait(id) {
            self.with(id, |s, store| {
                s.meta.held = true;
                s.put_back(prompt, store);
            });
            return;
        }
        if !self.submit(id, prompt.clone(), When::Next, None) {
            self.with(id, |s, store| s.put_back(prompt, store));
        }
    }

    /// Adds to a message what the person did since the one before.
    fn add_news(&mut self, id: &str, prompt: &mut Prompt) {
        let Some(session) = self.sessions.find(id) else {
            return;
        };
        let meta = &session.meta;
        let begun = meta.in_turn || meta.last_end.is_some();
        // An agent would take this for arguments of its command.
        if prompt.text.starts_with('/') {
            return;
        }
        let news = self.doings.news(id, &meta.folders());
        if begun && self.setup.tell_edits {
            prompt.context.push_str(&news);
        }
    }

    /// New errors after a turn go to the agent. Returns whether there were any that are its own.
    pub(super) fn tell_problems(&mut self, id: &str, mut problems: Vec<Problem>) -> bool {
        let session = self.sessions.find(id).filter(|s| !s.is_running());
        let Some(own) = session.map(|s| s.meta.cwd.clone()) else {
            return true;
        };
        // What the person is working on is not the agent's.
        problems.retain(|(path, ..)| !self.doings.touched(id, path));
        if problems.is_empty() {
            return false;
        }
        let lines = problems.iter().take(MANY).map(|(path, line, text)| {
            let name = path.strip_prefix(&own).unwrap_or(path);
            format!("- `{}:{line}` {text}", host::shown(name))
        });
        let mut lines: Vec<String> = lines.collect();
        if problems.len() > MANY {
            lines.push(format!("- and {} more", problems.len() - MANY));
        }
        let text = format!(
            "The language server reports new errors after this change:\n{}\nFix those that come from it.",
            lines.join("\n")
        );
        self.submit(id, text.into(), When::Next, None);
        true
    }

    fn pump(&mut self, id: &str, mut events: UnboundedReceiver<Event>) {
        let (me, key) = (self.me.clone(), id.to_owned());
        let task = spawn_local(async move {
            while let Some(first) = events.recv().await {
                let mut batch = vec![first];
                while let Ok(event) = events.try_recv() {
                    batch.push(event);
                }
                let Some(server) = me.upgrade() else { return };
                {
                    let mut server = server.borrow_mut();
                    server.apply(&key, batch);
                    server.tell();
                }
                drop(server);
                tokio::time::sleep(COALESCE).await;
            }
        });
        // This drops what an earlier process of this session still had to say.
        if let Some(old) = self.pumps.insert(id.into(), task) {
            old.abort();
        }
    }

    fn apply(&mut self, id: &str, events: Vec<Event>) {
        let looking = self.looking.contains(id);
        let Some(session) = self.sessions.find_mut(id) else {
            return;
        };
        let (mut notable, mut quiet) = (false, true);
        let mut models = None;
        // Whoever stops an agent need not be told that it stopped.
        let by_hand = session.is_stopping();
        let events = match &self.runtime.hide {
            Some(hide) => hide(id, events),
            None => events,
        };
        for event in events {
            quiet &= matches!(
                event,
                Event::Delta { .. } | Event::Item(_) | Event::Usage(_) | Event::Status { .. }
            );
            if let Event::Models { models: all, .. } = &event
                && !all.is_empty()
            {
                models = Some(all.clone());
            }
            notable |= session.apply(event, &self.store, &self.rules);
        }
        let next = session.next_prompt(&self.store);
        let ended = notable && !session.is_running();
        if ended && next.is_none() && session.meta.archived && !session.is_working() {
            session.close();
        }
        let mut news = Vec::new();
        if let Some(models) = models {
            let meta = &session.meta;
            news.push(News::Models(meta.agent.clone(), meta.cwd.clone(), models));
        }
        if ended && by_hand && next.is_none() {
            news.push(News::Halted(id.into()));
        } else if notable && next.is_none() {
            if !looking {
                session.meta.unread = true;
                session.save_meta(&self.store);
            }
            news.push(News::Attention(id.into()));
        }
        if let Some(prompt) = session.refused().filter(|_| ended) {
            news.push(News::Refused(id.into(), prompt));
        }
        self.mark(id, !quiet);
        news.into_iter().for_each(|news| self.say(news));
        if ended {
            self.note_turn(id);
            self.count(id);
        }
        match next {
            Some(prompt) => self.submit_queued(id, prompt),
            None if ended => self.say(News::Ended(id.into())),
            None => {}
        }
        if ended {
            self.release();
        }
    }

    pub(super) fn answer(&mut self, id: &str, request: &str, answer: Answer, remember: Remember) {
        let rules = self.rules.clone();
        // Rules answer too, but only a person moves the mouse for it.
        if let Some(computer) = &self.runtime.computer {
            computer.resume(id);
        }
        let late = self.with(id, |session, store| {
            session.answer(request, answer, remember, store, &rules)
        });
        if let Some(Some(prompt)) = late {
            self.send(id, prompt, When::Next, None);
        }
    }

    pub(super) fn send_now(&mut self, id: &str, queued: &Queued) {
        let next = self.with(id, |s, store| s.send_now(place(s, queued)?, store));
        if let Some(Some(prompt)) = next {
            self.submit_queued(id, prompt);
        }
    }

    pub(super) fn edit_queued(&mut self, id: &str, queued: Option<&Queued>) {
        let next = self.with(id, |s, store| {
            let at = queued.and_then(|queued| place(s, queued));
            s.edit_queued(at);
            // The queue may have been held up by it.
            let waits = queued.is_none() && !s.meta.queue.is_empty() && !s.meta.queue_paused;
            waits.then(|| s.next_prompt(store)).flatten()
        });
        if let Some(Some(next)) = next {
            self.submit_queued(id, next);
        }
    }

    pub(super) fn resume_queue(&mut self, id: &str) {
        if self.must_wait(id) {
            self.with(id, |s, store| {
                s.meta.held = !s.meta.queue.is_empty() && !s.is_running();
                s.save_meta(store);
            });
            return self.mark(id, true);
        }
        let next = self.with(id, |s, store| {
            s.meta.queue_paused = false;
            s.save_meta(store);
            s.next_prompt(store)
        });
        if let Some(Some(prompt)) = next {
            self.submit_queued(id, prompt);
        }
    }

    /// Allows a session that its limit stopped to cost more, and goes on with it.
    pub(super) fn raise_limit(&mut self, id: &str, limit: Option<f64>) {
        let hit = self.sessions.find(id).is_some_and(|s| s.meta.limit_hit);
        let cut = self.with(id, |s, store| {
            s.set_limit(limit, store);
            let cut = s.meta.last_end == Some(TurnEnd::Interrupted);
            cut && s.meta.queue.is_empty() && !s.is_running() && !s.is_over()
        });
        match cut.filter(|_| hit) {
            Some(true) => {
                let text = "Continue where you left off.";
                self.send(id, text.into(), When::Next, None);
            }
            Some(false) => self.resume_queue(id),
            None => {}
        }
    }

    /// Leaves plan mode and asks for the plan to be carried out.
    pub(super) fn implement(&mut self, id: &str) {
        // The file may have been edited, so the agent gets it as it is now.
        let plan = self.with(id, |s, store| {
            s.set_mode(Mode::Code, store);
            s.plan_text()
        });
        let text = match plan.flatten() {
            Some(plan) => format!("Implement this plan:\n\n{plan}"),
            None => "Implement the plan.".into(),
        };
        self.send(id, text.into(), When::Next, None);
    }

    /// Reviews the changes in the session itself, with another model if one is given.
    pub(super) fn quick_review(&mut self, id: &str, model: Option<String>) {
        let session = self.sessions.find(id).filter(|s| !s.is_running());
        let Some(session) = session.filter(|_| !self.reviewing.contains(id)) else {
            return;
        };
        let meta = &session.meta;
        let folders = unseen(meta);
        let agent = self.setup.agents.iter().find(|a| a.id == meta.agent);
        let can_ask =
            agent.is_some_and(|a| provider::supported_modes(a.backend).contains(&Mode::Ask));
        let model = model.or_else(|| agent?.review_model.clone());
        let model = model.filter(|m| !m.is_empty() && meta.model.as_ref() != Some(m));
        let id = id.to_owned();
        self.reviewing.insert(id.clone());
        // It may not run git itself while it can only read.
        let read = move || {
            let mut all = String::new();
            for (base, own, dir) in folders {
                if git::root(&dir).is_none() {
                    continue;
                }
                let text = git::changes(&dir, base.as_deref()).map_err(|e| format!("{e:#}"))?;
                let text = git::only_own(&dir, text, own.as_deref());
                if !text.is_empty() {
                    all += &format!("In {}:\n{text}\n", host::shown(&dir));
                }
            }
            match all.is_empty() {
                true => Err("There are no changes to review.".to_owned()),
                false => Ok(all),
            }
        };
        self.later(read, move |this, diff| {
            this.reviewing.remove(&id);
            let diff = match diff {
                Ok(diff) => diff,
                Err(error) => {
                    let text = format!("The review was not started. {error}");
                    return this.message(Level::Warning, text);
                }
            };
            if this.sessions.find(&id).is_none_or(|s| s.is_running()) {
                let text = "The review was not started, since the agent is at work.";
                return this.message(Level::Warning, text);
            }
            let prompt = Prompt {
                text: "Quick review of the changes".into(),
                context: format!("\n\n{}", assist::quick_review(&diff)),
                ..Prompt::default()
            };
            this.with(&id, |s, store| s.begin_review(model, can_ask, store));
            this.submit(&id, prompt, When::Next, None);
        });
    }

    /// Adds what `@codemap:`, `@session:` and `@rule:` stand for, and a skill's instructions.
    fn expand(
        &mut self,
        own: &str,
        known: Known,
        terminal: Option<String>,
        mut prompt: Prompt,
    ) -> Prompt {
        let words: Vec<String> = prompt.text.split_whitespace().map(String::from).collect();
        if !prompt.context.is_empty() {
            return prompt;
        }
        if wants_long_plan(&prompt.text) {
            prompt.context.push_str(LONG_PLAN);
        }
        // Codex does not show the descriptions of tools to the model before it searches for them.
        if prompt.text.contains("@secret:") {
            prompt.context.push_str(SECRETS);
        }
        if !refers(&prompt.text) {
            return prompt;
        }
        let custom = known.custom;
        let mut context = std::mem::take(&mut prompt.context);
        if let Some(Ok(text)) = known.skill {
            context.push_str(&format!("\n\n{text}"));
        }
        for (n, word) in words.iter().enumerate() {
            // The first one is a command, with everything after it as its arguments.
            if n > 0
                && let Some(skill) = word.strip_prefix('/').and_then(|name| custom.skill(name))
            {
                match skill.load("") {
                    Ok(text) => context.push_str(&format!("\n\n{word}:\n{text}")),
                    Err(error) => log::error!("skill {word}: {error}"),
                }
                continue;
            }
            // `(see @codemap:queue).`
            let word = word.trim_start_matches(['(', '[', '"', '\'', '“']);
            let word =
                word.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '"', '\'', '”']);
            if word == "@diff" {
                context.push_str("\n\n@diff: what is changed here and not committed yet. Look at it with `git status` and `git diff HEAD`.");
                continue;
            }
            if word == "@terminal" {
                if let Some(text) = &terminal {
                    context.push_str(&format!("\n\n@terminal shows:\n{text}"));
                }
                continue;
            }
            let Some((kind, name)) = word.strip_prefix('@').and_then(|w| w.split_once(':')) else {
                continue;
            };
            let same = |title: &str| slug_of(title) == name;
            let text = match kind {
                "mcp" => (custom.servers.iter())
                    .find(|s| !s.config.disabled && same(&s.name))
                    .map(|s| format!("Use the tools of the MCP server {} for this.", s.name)),
                "codemap" => self.sessions.find(own).and_then(|session| {
                    let dir = self.store.project_dir(session.meta.project());
                    let maps: Vec<Codemap> = read_json(&dir.join("codemaps.json"))?;
                    let map = maps.iter().find(|m| same(&m.title));
                    map.map(Codemap::to_markdown)
                }),
                "session" => {
                    let names = self.sessions.names(own);
                    let exact = names.iter().find(|(known, _)| known == name);
                    let near = || names.iter().find(|(_, s)| same(&s.title()));
                    let id = exact.or_else(near).map(|(_, s)| s.meta.id.clone());
                    id.and_then(|id| {
                        self.with(&id, |session, store| {
                            session.load(store);
                            summary(session)
                        })
                    })
                }
                "plan" => {
                    let plans = plans(&self.store.plans_dir());
                    let plan = plans.into_iter().find(|(known, _)| same(known));
                    plan.and_then(|(_, path)| std::fs::read_to_string(path).ok())
                }
                "commit" => Some(format!("The commit {name}, as `git show {name}` tells it.")),
                "rule" => {
                    let rule = custom.rules.iter().find(|r| same(&r.name));
                    rule.map(|r| r.text.clone())
                }
                _ => None,
            };
            if let Some(text) = text {
                context.push_str(&format!("\n\n{word}:\n{text}"));
            }
        }
        prompt.context = context;
        prompt
    }
}
