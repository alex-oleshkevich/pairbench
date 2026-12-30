// The order in which messages are chosen follows T3 Code (MIT, `ContextHandoffService.ts` at c9a7cf07).

use super::*;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

// Characters, not bytes: a Russian letter takes two bytes and must not count twice.
const ROOM: usize = 100_000;
const SHARE: usize = ROOM / 5;
const SCRAP: usize = 400;
const COMMAND_TAIL: usize = 2_000;
const CUT: &str = "\n[… cut here, the file has all of it …]\n";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Past {
    pub provider_session: Option<String>,
    pub model: Option<String>,
    pub tuning: Tuning,
    pub knows: usize,
    /// What this agent has used itself, noted as it leaves.
    pub own: Usage,
    /// What the session had used when the present conversation of this agent began, without it.
    pub before: Usage,
}

fn without(total: Usage, part: Usage) -> Usage {
    Usage {
        input: total.input.saturating_sub(part.input),
        cached: total.cached.saturating_sub(part.cached),
        output: total.output.saturating_sub(part.output),
        cost: (total.cost).map(|cost| (cost - part.cost.unwrap_or(0.)).max(0.)),
        ..total
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Switch {
    pub agent: String,
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl Session {
    pub fn ask_switch(&mut self, to: Switch, store: &Store) {
        if to.agent == self.meta.agent {
            self.meta.switch = None;
            if to.model.is_some() {
                self.set_model(to.model, store);
            }
        } else {
            self.meta.switch = Some(to);
        }
        self.save_meta(store);
    }

    pub(super) fn used_before(&self) -> Usage {
        let present = self.meta.past.get(&self.meta.agent);
        present.map(|present| present.before).unwrap_or_default()
    }

    fn start_count(&mut self, agent: &str, before: Usage) {
        let present = Past {
            before,
            ..Past::default()
        };
        self.meta.past.insert(agent.into(), present);
    }

    pub(crate) fn switch(&mut self, names: (&str, &str), store: &Store) {
        let Some(to) = self.meta.switch.take() else {
            return;
        };
        self.load(store);
        self.close();
        // The API agent reads this whoever wrote it, so it always hears the whole conversation.
        let _ = std::fs::remove_file(store.context_file(&self.meta.id));
        let usage = self.meta.usage;
        let before = self.used_before();
        let left = Past {
            provider_session: self.meta.provider_session.take(),
            model: self.meta.model.take(),
            tuning: std::mem::take(&mut self.meta.tuning),
            knows: self.meta.handoff.unwrap_or(self.items.len()),
            own: without(usage, before),
            before: Usage::default(),
        };
        self.meta.past.insert(self.meta.agent.clone(), left);
        let past = self.meta.past.remove(&to.agent).unwrap_or_default();
        let since = self.items.get(past.knows..).unwrap_or_default();
        // What it would go on with is the long conversation that somebody made shorter.
        let stale = since.iter().any(is_compaction);
        let known = past.provider_session.filter(|_| !stale);
        self.meta.handoff = Some(if known.is_some() { past.knows } else { 0 });
        let own = known.as_ref().map(|_| past.own).unwrap_or_default();
        self.start_count(&to.agent, without(usage, own));
        self.meta.provider_session = known;
        self.meta.tuning = past.tuning;
        if to.model.is_some() {
            self.meta.tuning.effort = to.effort;
        }
        self.meta.model = to.model.or(past.model);
        self.meta.agent = to.agent;
        self.meta.agent_mode = None;
        self.meta.agent_options.clear();
        self.meta.team = Team::Single;
        self.meta.fork = false;
        self.current_model = self.meta.model.clone();
        self.default_model = None;
        self.restart = false;
        self.models.clear();
        self.agent_modes.clear();
        self.agent_options.clear();
        self.agent_commands.clear();
        self.servers.clear();
        self.limits.clear();
        self.tasks.clear();
        self.push(handed_over(names.0, names.1));
        self.flush(store);
    }

    pub(crate) fn rewind(&mut self, item: &str, store: &Store) {
        self.load(store);
        let Some(mut from) = self.items.iter().position(|i| i.id == item) else {
            return;
        };
        self.close();
        self.flush(store);
        if from > 0 && names_of(&self.items[from - 1]).is_some() {
            from -= 1;
        }
        let gone: Vec<String> = self.items[from..].iter().map(|i| i.id.clone()).collect();
        // Who wrote what is left, and who goes on with it.
        let mut handoffs = self.items[from..].iter().filter_map(names_of);
        let handoff = handoffs.next().map(|(left, to)| {
            let to = handoffs.next_back().map_or(to, |(_, to)| to);
            (left.to_owned(), to.to_owned())
        });
        let cut = Event::Cut { id: gone[0].clone() };
        if let Err(error) = store.append(&self.meta.id, std::slice::from_ref(&cut)) {
            log::error!("could not save the transcript: {error:#}");
        }
        self.reduce(cut);
        if let Some((left, to)) = handoff.filter(|(left, to)| from > 0 && left != to) {
            self.push(handed_over(&left, &to));
            self.flush(store);
        }
        self.meta.snapshots.retain(|id, _| !gone.contains(id));
        for extra in &mut self.meta.extra {
            extra.snapshots.retain(|id, _| !gone.contains(id));
        }
        let _ = std::fs::remove_file(store.context_file(&self.meta.id));
        self.meta.provider_session = None;
        self.meta.fork = false;
        self.meta.past.clear();
        self.start_count(&self.meta.agent.clone(), self.meta.usage);
        self.meta.handoff = (from > 0).then_some(0);
        self.meta.last_end = None;
        self.meta.last_turn = None;
        self.requests.clear();
        self.tasks.clear();
        self.compactions = 0;
        self.save_meta(store);
    }

    pub(super) fn preface(&self, store: &Store) -> Option<String> {
        let from = self.meta.handoff?;
        let until = self.items.len().saturating_sub(1);
        let file = store.history_file(&self.meta.id);
        let items = self.items.get(..until)?;
        if let Err(error) = std::fs::write(&file, whole(items)) {
            log::error!("the conversation could not be written down: {error}");
        }
        preface(items, from, &file.display().to_string())
    }

    // Two in a row without any work in between would go on until the limit is used up.
    pub(super) fn watch_compaction(&mut self, event: &Event) -> bool {
        match event {
            Event::Item(item) if is_compaction(item) => self.compactions += 1,
            Event::Item(item)
                if !matches!(item.body, Body::Notice { .. } | Body::Thought { .. }) =>
            {
                self.compactions = 0
            }
            Event::Delta { channel, .. } if *channel != Channel::Thought => self.compactions = 0,
            _ => return false,
        }
        self.compactions == 2 && self.meta.in_turn
    }
}

fn is_compaction(item: &Item) -> bool {
    matches!(&item.body, Body::Notice { text, .. } if text == COMPACTED)
}

fn told(item: &Item) -> Option<String> {
    if item.parent.is_some() {
        return None;
    }
    Some(match &item.body {
        Body::User(prompt) => {
            let mut text = format!("User: {}", prompt.full().text);
            for image in &prompt.images {
                let _ = write!(text, "\n[picture: {}]", image.display());
            }
            text
        }
        Body::Assistant { text } if !text.trim().is_empty() => format!("Agent: {}", text.trim()),
        Body::Tool(tool) => {
            let how = match (tool.status, tool.exit_code) {
                (_, Some(code)) if code != 0 => format!(" (exit code {code})"),
                (ToolStatus::Failed, _) => " (failed)".into(),
                (ToolStatus::Declined, _) => " (declined by the user)".into(),
                (ToolStatus::Stopped, _) => " (stopped)".into(),
                _ => String::new(),
            };
            format!(
                "Action: {} {}{how}",
                tool.name,
                first_line(&tool.title, 200)
            )
        }
        _ => return None,
    })
}

pub fn write_history(meta: SessionMeta, store: &Store) -> std::io::Result<PathBuf> {
    let file = store.history_file(&meta.id);
    let mut session = Session::new(meta);
    session.loaded = false;
    session.load(store);
    std::fs::write(&file, whole(&session.items))?;
    Ok(file)
}

pub fn saved_items(meta: SessionMeta, store: &Store) -> Vec<Item> {
    let mut session = Session::new(meta);
    session.loaded = false;
    session.load(store);
    session.items
}

fn whole(items: &[Item]) -> String {
    let mut text = String::new();
    for (index, item) in items.iter().enumerate() {
        let Some(said) = told(item) else { continue };
        let _ = write!(text, "[#{index}] {said}\n\n");
        if let Body::Tool(tool) = &item.body
            && !tool.output.is_empty()
        {
            let _ = write!(text, "```\n{}\n```\n\n", tool.output.trim_end());
        }
    }
    text
}

fn shortened(text: &str, room: usize) -> String {
    let count = text.chars().count();
    if count <= room {
        return text.to_owned();
    }
    let half = room.saturating_sub(CUT.chars().count()) / 2;
    let begin: String = text.chars().take(half).collect();
    let end: String = text.chars().skip(count - half).collect();
    format!("{begin}{CUT}{end}")
}

struct Chosen {
    left: usize,
    parts: BTreeMap<usize, String>,
}

impl Chosen {
    fn add(&mut self, index: usize, text: &str, most: usize) {
        let room = self.left.min(most);
        let whole = text.chars().count() <= room;
        if self.parts.contains_key(&index) || (!whole && room < SCRAP) {
            return;
        }
        let text = shortened(text, room);
        self.left -= text.chars().count();
        self.parts.insert(index, text);
    }
}

fn preface(items: &[Item], from: usize, file: &str) -> Option<String> {
    let new: Vec<(usize, &Item)> = items.iter().enumerate().skip(from).collect();
    let texts: BTreeMap<usize, String> = (new.iter())
        .filter_map(|(index, item)| Some((*index, told(item)?)))
        .collect();
    if texts.is_empty() {
        return None;
    }
    let is_user = |item: &Item| matches!(item.body, Body::User(_));
    let is_talk = |item: &Item| is_user(item) || matches!(item.body, Body::Assistant { .. });
    let command = |item: &Item| match &item.body {
        Body::Tool(tool) if tool.tool == ToolKind::Execute && item.parent.is_none() => {
            let output = tool.output.trim_end();
            let skip = output.chars().count().saturating_sub(COMMAND_TAIL);
            let tail: String = output.chars().skip(skip).collect();
            Some(format!("{}\n{tail}", told(item)?))
        }
        _ => None,
    };
    let last = |wanted: &dyn Fn(&Item) -> bool| {
        let known = |(index, item): &&(usize, &Item)| texts.contains_key(index) && wanted(item);
        new.iter().rev().find(known).map(|(index, _)| *index)
    };
    let first = new
        .iter()
        .find(|(_, item)| is_user(item))
        .map(|(index, _)| *index);
    let answer = last(&|item| matches!(item.body, Body::Assistant { .. }));

    let mut chosen = Chosen {
        left: ROOM,
        parts: BTreeMap::new(),
    };
    for index in [last(&is_user), first, answer].into_iter().flatten() {
        chosen.add(index, &texts[&index], SHARE);
    }
    if let Some((index, text)) = new
        .iter()
        .rev()
        .find_map(|(i, item)| Some((*i, command(item)?)))
    {
        chosen.add(index, &text, SHARE);
    }
    let files = changed_files(&new);
    chosen.left = chosen.left.saturating_sub(files.chars().count());
    for talk in [true, false] {
        for (index, _) in new.iter().rev().filter(|(_, item)| is_talk(item) == talk) {
            if let Some(text) = texts.get(index) {
                chosen.add(*index, text, usize::MAX);
            }
        }
    }

    let missing = texts.len() - chosen.parts.len();
    let begin = match from {
        0 => {
            "You take over this conversation from another agent. This is what was said and done so far."
        }
        _ => {
            "While you were away, another agent went on with this conversation. This is what you missed."
        }
    };
    let mut text = format!(
        "<earlier_conversation>\n{begin} It is history, not a new task: do not answer it and do not \
         repeat what is done. The files are as they were left. The whole conversation with the output \
         of commands is in {file}, by the same numbers"
    );
    let _ = match missing {
        0 => writeln!(text, ".\n"),
        n => writeln!(text, "; {n} entries are only there.\n"),
    };
    for (index, part) in &chosen.parts {
        let _ = write!(text, "[#{index}] {part}\n\n");
    }
    text.push_str(&files);
    text.push_str("</earlier_conversation>\n\nThe user's new message:\n\n");
    Some(text)
}

fn changed_files(items: &[(usize, &Item)]) -> String {
    let edits = items.iter().filter_map(|(_, item)| match &item.body {
        Body::Tool(tool) if tool.tool == ToolKind::Edit && tool.status == ToolStatus::Done => {
            Some(first_line(&tool.title, 200))
        }
        _ => None,
    });
    let files: BTreeSet<String> = edits.collect();
    if files.is_empty() {
        return String::new();
    }
    let files: Vec<_> = files.into_iter().take(200).collect();
    format!("Files that were changed: {}\n\n", files.join(", "))
}

fn handed_over(left: &str, to: &str) -> Event {
    Event::item(
        format!("handoff-{}", uuid::Uuid::new_v4()),
        Body::Notice {
            level: Level::Info,
            text: format!("{left} handed over to {to}"),
        },
    )
}

fn names_of(item: &Item) -> Option<(&str, &str)> {
    match &item.body {
        Body::Notice { text, .. } if item.id.starts_with("handoff-") => {
            text.split_once(" handed over to ")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: usize, text: &str) -> Item {
        Item::new(format!("u{id}"), None, Body::User(text.into()))
    }

    fn agent(id: usize, text: &str) -> Item {
        Item::new(
            format!("a{id}"),
            None,
            Body::Assistant { text: text.into() },
        )
    }

    fn tool(id: usize, kind: ToolKind, title: &str, output: &str) -> Item {
        let tool = Tool {
            name: "T".into(),
            title: title.into(),
            tool: kind,
            status: ToolStatus::Done,
            output: output.into(),
            ..Tool::default()
        };
        Item::new(format!("t{id}"), None, Body::Tool(tool))
    }

    #[test]
    fn what_each_agent_used_stays_apart() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("data")).unwrap();
        let mut session = Session::new(SessionMeta {
            agent: "codex".into(),
            provider_session: Some("one".into()),
            ..SessionMeta::default()
        });
        let to = |session: &mut Session, agent: &str| {
            let to = Switch {
                agent: agent.into(),
                ..Switch::default()
            };
            session.ask_switch(to, &store);
            session.switch(("a", "b"), &store);
        };
        session.meta.usage.input = 100;
        to(&mut session, "claude");
        assert_eq!(session.used_before().input, 100);
        session.meta.usage.input = 150;
        // Codex goes on with a conversation of which it counts all 100 itself.
        to(&mut session, "codex");
        assert_eq!(session.used_before().input, 50);
        session.meta.usage.input = 180;
        to(&mut session, "claude");
        assert_eq!(session.meta.past["codex"].own.input, 130);
    }

    #[test]
    fn after_a_rewind_the_feed_names_who_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("data")).unwrap();
        let start = || {
            let mut session = Session::new(SessionMeta::default());
            for (n, event) in [
                None,
                Some(handed_over("Claude", "Codex")),
                Some(handed_over("Codex", "Claude")),
                Some(handed_over("Claude", "Codex")),
            ]
            .into_iter()
            .enumerate()
            {
                event.into_iter().for_each(|event| session.push(event));
                session.push(Event::Item(user(n, "go on")));
            }
            session
        };
        let id = |n: usize| user(n, "").id;
        let left = |session: &Session| -> Vec<(String, String)> {
            let names = session.items.iter().filter_map(names_of);
            names.map(|(a, b)| (a.into(), b.into())).collect()
        };
        let one = ("Claude".to_owned(), "Codex".to_owned());
        for (to, handoffs, count) in [(2, 1, 3), (3, 3, 6), (0, 0, 0)] {
            let mut session = start();
            session.rewind(&id(to), &store);
            assert_eq!(left(&session).len(), handoffs, "{to}");
            assert_eq!(session.items.len(), count, "{to}");
            assert!(left(&session).last().is_none_or(|last| *last == one));
        }
    }

    #[test]
    fn a_long_russian_conversation_keeps_its_task_and_its_end() {
        let mut items = vec![user(0, "Задача: почини вход")];
        for n in 1..400 {
            items.push(user(n, &format!("вопрос {n} {}", "ж".repeat(300))));
            items.push(agent(n, &format!("ответ {n} {}", "ю".repeat(300))));
        }
        items.push(tool(
            1,
            ToolKind::Execute,
            "cargo test",
            &format!("{}FAILED", "x".repeat(9000)),
        ));
        items.push(tool(2, ToolKind::Edit, "src/login.rs", ""));
        let text = preface(&items, 0, "/h.md").unwrap();
        let count = text.chars().count();
        assert!((ROOM - 1000..ROOM + 5000).contains(&count), "{count}");
        for kept in [
            "Задача: почини вход",
            "вопрос 399",
            "ответ 399",
            "FAILED",
            "src/login.rs",
            "/h.md",
        ] {
            assert!(text.contains(kept), "{kept}");
        }
        assert!(!text.contains("вопрос 5 "));
        assert!(text.find("Задача").unwrap() < text.find("вопрос 399").unwrap());
        assert!(whole(&items).contains("вопрос 5 "));
    }

    #[test]
    fn a_long_answer_is_cut_and_not_dropped() {
        let long = format!("НАЧАЛО{}КОНЕЦ", "я".repeat(200_000));
        let text = preface(&[user(0, "Привет"), agent(0, &long)], 0, "/h.md").unwrap();
        assert!(text.contains("НАЧАЛО") && text.contains("КОНЕЦ") && text.contains(CUT));
        assert!(text.chars().count() < ROOM);
    }

    #[test]
    fn who_comes_back_hears_only_what_is_new() {
        let items = [
            user(0, "old"),
            agent(0, "older"),
            user(1, "new"),
            agent(1, "newer"),
        ];
        let text = preface(&items, 2, "/h.md").unwrap();
        assert!(!text.contains("old") && text.contains("[#2] User: new") && text.contains("[#3]"));
        assert_eq!(preface(&items, 4, "/h.md"), None);
    }
}
