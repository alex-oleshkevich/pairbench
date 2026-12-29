use crate::wire::What;
use crate::worker::Desk;
use debil_core::event::Prompt;
use debil_core::pull::{self, Outcome, Pull};
use debil_core::server::{Ask, Do};
use debil_core::session::When;
use debil_core::store::{SessionMeta, now, read_json, write_json};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard};

const FRESH: u64 = 7 * 24 * 60 * 60;
const LOG: usize = 6_000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Memory {
    /// The commit whose failure the agent was told about last.
    watched: BTreeMap<String, String>,
    later: BTreeMap<String, (u64, String)>,
}

#[derive(Default)]
pub struct Watch {
    memory: Mutex<Memory>,
    looked: Mutex<HashMap<String, u64>>,
}

impl Watch {
    pub fn new(data: &std::path::Path) -> Self {
        Self {
            memory: Mutex::new(read_json(&data.join("watch.json")).unwrap_or_default()),
            looked: Mutex::default(),
        }
    }

    fn memory(&self) -> MutexGuard<'_, Memory> {
        self.memory
            .lock()
            .expect("nothing panics while it has this")
    }
}

fn submit(text: String) -> Do {
    Do::Submit {
        prompt: Prompt::from(text),
        when: When::Next,
        terminal: None,
    }
}

impl Desk {
    fn change_memory<T>(&self, change: impl FnOnce(&mut Memory) -> T) -> T {
        let mut memory = self.watch.memory();
        let before = memory.clone();
        let result = change(&mut memory);
        if *memory != before
            && let Err(error) = write_json(&self.data().join("watch.json"), &*memory)
        {
            log::error!("what is watched could not be saved: {error:#}");
        }
        result
    }

    pub fn set_watch(&self, session: &str, on: Option<bool>) -> bool {
        self.watch
            .looked
            .lock()
            .expect("nothing panics while it has this")
            .remove(session);
        self.change_memory(|memory| {
            match on {
                Some(true) => drop(memory.watched.entry(session.into()).or_default()),
                Some(false) => drop(memory.watched.remove(session)),
                None => {}
            }
            memory.watched.contains_key(session)
        })
    }

    pub fn later(&self, session: &str, what: Option<(u64, String)>) -> Option<(u64, String)> {
        self.change_memory(|memory| {
            match what {
                Some((_, text)) if text.is_empty() => drop(memory.later.remove(session)),
                Some(what) => drop(memory.later.insert(session.into(), what)),
                None => {}
            }
            memory.later.get(session).cloned()
        })
    }

    pub fn send_later(&self) {
        let time = now();
        let due = self.change_memory(|memory| {
            let due = memory.later.iter().filter(|(_, (at, _))| *at <= time);
            let due: Vec<_> = due
                .map(|(id, (_, text))| (id.clone(), text.clone()))
                .collect();
            memory.later.retain(|_, (at, _)| *at > time);
            due
        });
        for (session, text) in due {
            self.send(What::Ask(Ask::To(session, submit(text))));
        }
    }

    /// Looks at the pull requests of the sessions. It may take a while.
    pub fn look_at_pulls(&self) {
        for meta in self.metas() {
            let open = meta
                .pull
                .as_ref()
                .is_some_and(|badge| matches!(badge.state, pull::State::Open | pull::State::Draft));
            let fresh = !meta.archived && meta.updated + FRESH > now();
            let new = {
                let mut looked = self
                    .watch
                    .looked
                    .lock()
                    .expect("nothing panics while it has this");
                looked.insert(meta.id.clone(), meta.updated) != Some(meta.updated)
            };
            // Without a pull request only a turn can bring one.
            if meta.in_turn || !fresh || !(open || new && meta.worktree.is_some()) {
                continue;
            }
            if !meta.cwd.exists() || debil_core::git::remotes(&meta.cwd).is_empty() {
                continue;
            }
            match pull::find(&meta.cwd) {
                Ok(Some(found)) => self.saw(&meta, &found),
                Ok(None) => {}
                Err(error) => log::warn!("{}: {error:#}", meta.cwd.display()),
            }
        }
    }

    fn saw(&self, meta: &SessionMeta, pull: &Pull) {
        let badge = pull.badge();
        if meta.pull.as_ref() != Some(&badge) {
            let what = Do::Pull(Some(badge));
            self.send(What::Ask(Ask::To(meta.id.clone(), what)));
        }
        if !pull.open() {
            self.set_watch(&meta.id, Some(false));
            return;
        }
        let told = self.watch.memory().watched.get(&meta.id).cloned();
        let Some(told) = told else { return };
        let has = |outcome| pull.checks.iter().any(|check| check.outcome == outcome);
        let broken = has(Outcome::Failed) && !has(Outcome::Pending) || pull.conflicts;
        if !broken || told == pull.commit || pull.unpushed > 0 {
            return;
        }
        let mut text = format!("Pull request #{} needs work.", pull.number);
        if pull.conflicts {
            text += &format!(" It has conflicts with {}. Resolve them.", pull.base);
        }
        let failed = pull
            .checks
            .iter()
            .filter(|check| check.outcome == Outcome::Failed);
        for check in failed.take(3) {
            let log = pull::log_of(&meta.cwd, check).unwrap_or_else(|error| format!("{error:#}"));
            let from = log.ceil_char_boundary(log.len().saturating_sub(LOG));
            text += &format!(
                "\n\nThe check “{}” failed:\n```\n{}\n```",
                check.name,
                &log[from..]
            );
        }
        text += "\n\nFix the cause, commit and push.";
        self.change_memory(|memory| {
            memory.watched.insert(meta.id.clone(), pull.commit.clone());
        });
        self.send(What::Ask(Ask::To(meta.id.clone(), submit(text))));
    }
}
