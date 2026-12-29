//! A session has one owner, the server. Whoever shows it has a copy, which follows the
//! original by what is sent here.

use super::*;
use std::collections::BTreeMap;

/// All of a session but its transcript.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Head {
    pub meta: SessionMeta,
    pub plan: Vec<PlanEntry>,
    pub requests: Vec<Request>,
    pub models: Vec<ModelInfo>,
    pub current_model: Option<String>,
    pub agent_modes: Vec<ModelInfo>,
    pub tasks: Vec<Work>,
    pub agent_options: Vec<AgentOption>,
    pub status_line: String,
    pub waiting: Option<u64>,
    pub agent_commands: Vec<ModelInfo>,
    pub servers: Vec<ServerState>,
    #[serde(default)]
    pub limits: Vec<Limit>,
    pub interrupting: bool,
    pub editing: Option<usize>,
    pub live: bool,
    pub loaded: bool,
}

/// What happened to one item of a transcript.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Whole(Box<Item>),
    /// Only so much was added to its text, which is most of what a working agent does.
    More {
        text: String,
        updated: u64,
    },
}

/// What brings a copy up to date.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Update {
    pub session: String,
    /// Left out if it is the same as before.
    pub head: Option<Box<Head>>,
    pub items: Vec<(usize, Change)>,
    /// The copy starts over with this.
    pub all: bool,
}

/// What a copy does not have yet, by item.
#[derive(Default)]
pub(super) struct Untold {
    items: BTreeMap<usize, Option<String>>,
    head: Option<Box<Head>>,
    all: bool,
}

impl Untold {
    pub(super) fn cut(&mut self) {
        self.items.clear();
        self.all = true;
    }

    pub(super) fn changed(&mut self, index: usize) {
        self.items.insert(index, None);
    }

    pub(super) fn grown(&mut self, index: usize, text: &str) {
        // An item that is sent as a whole has it already.
        let more = self.items.entry(index);
        if let Some(more) = more.or_insert_with(|| Some(String::new())) {
            more.push_str(text);
        }
    }
}

impl Session {
    fn head(&self) -> Head {
        Head {
            meta: self.meta.clone(),
            plan: self.plan.clone(),
            requests: self.requests.clone(),
            models: self.models.clone(),
            current_model: self.current_model.clone(),
            agent_modes: self.agent_modes.clone(),
            tasks: self.tasks.clone(),
            agent_options: self.agent_options.clone(),
            status_line: self.status_line.clone(),
            waiting: self.waiting,
            agent_commands: self.agent_commands.clone(),
            servers: self.servers.clone(),
            limits: self.limits.clone(),
            interrupting: self.interrupting,
            editing: self.editing,
            live: self.is_live(),
            loaded: self.loaded,
        }
    }

    /// What has changed since this was asked for last, if anything has.
    pub fn update(&mut self) -> Option<Update> {
        // ponytail: compares the whole head for every update; note what changed if sessions
        // with thousands of snapshots ever show up in a profile.
        let head = Box::new(self.head());
        if std::mem::take(&mut self.untold.all) {
            self.untold.items.clear();
            self.untold.head = Some(head);
            return Some(self.everything());
        }
        let same = self.untold.head.as_ref() == Some(&head);
        let items = std::mem::take(&mut self.untold.items);
        if same && items.is_empty() {
            return None;
        }
        let change = |(index, more): (usize, Option<String>)| {
            let item = &self.items[index];
            let change = match more {
                Some(text) => Change::More {
                    text,
                    updated: item.updated,
                },
                None => Change::Whole(Box::new(item.clone())),
            };
            (index, change)
        };
        let items = items.into_iter().map(change).collect();
        if !same {
            self.untold.head = Some(head.clone());
        }
        Some(Update {
            session: self.meta.id.clone(),
            head: (!same).then_some(head),
            items,
            all: false,
        })
    }

    /// Everything, for somebody who has no copy yet.
    pub fn everything(&self) -> Update {
        let items = self.items.iter().cloned().map(Box::new).map(Change::Whole);
        Update {
            session: self.meta.id.clone(),
            head: Some(Box::new(self.head())),
            items: items.enumerate().collect(),
            all: true,
        }
    }

    /// A copy that somebody else keeps up to date.
    pub fn copy(update: Update) -> Self {
        let mut copy = Self::new(SessionMeta::default());
        copy.follow(update);
        copy
    }

    /// Brings a copy up to date. False if something before this is missing.
    pub fn follow(&mut self, update: Update) -> bool {
        if update.all {
            self.items.clear();
            self.index.clear();
        }
        if let Some(head) = update.head {
            let Head {
                meta,
                plan,
                requests,
                models,
                current_model,
                agent_modes,
                tasks,
                agent_options,
                status_line,
                waiting,
                agent_commands,
                servers,
                limits,
                interrupting,
                editing,
                live,
                loaded,
            } = *head;
            self.meta = meta;
            self.plan = plan;
            self.requests = requests;
            self.models = models;
            self.current_model = current_model;
            self.agent_modes = agent_modes;
            self.tasks = tasks;
            self.agent_options = agent_options;
            self.status_line = status_line;
            self.waiting = waiting;
            self.agent_commands = agent_commands;
            self.servers = servers;
            self.limits = limits;
            self.interrupting = interrupting;
            self.editing = editing;
            self.live = live;
            self.loaded = loaded;
        }
        for (index, change) in update.items {
            match change {
                Change::Whole(item) if index < self.items.len() => self.items[index] = *item,
                Change::Whole(item) if index == self.items.len() => {
                    self.index.insert(item.id.clone(), index);
                    self.items.push(*item);
                }
                Change::More { text, updated } if index < self.items.len() => {
                    let item = &mut self.items[index];
                    item.updated = updated;
                    add(&mut item.body, &text);
                }
                _ => return false,
            }
            self.touch(index);
        }
        // Nobody follows a copy.
        self.untold.items.clear();
        true
    }
}
