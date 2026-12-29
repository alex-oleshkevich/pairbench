//! The list of sessions, as the server has it and as a window has its copy.

use crate::event::Body;
use crate::session::{Session, Update, first_line};
use crate::store::{SessionMeta, WorktreeInfo};
use std::path::PathBuf;

/// The newest one is the first.
#[derive(Default)]
pub struct Sessions(pub(crate) Vec<Session>);

impl FromIterator<Update> for Sessions {
    fn from_iter<T: IntoIterator<Item = Update>>(all: T) -> Self {
        Self(all.into_iter().map(Session::copy).collect())
    }
}

impl std::ops::Deref for Sessions {
    type Target = [Session];

    fn deref(&self) -> &[Session] {
        &self.0
    }
}

impl<'a> IntoIterator for &'a Sessions {
    type Item = &'a Session;
    type IntoIter = std::slice::Iter<'a, Session>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl Sessions {
    /// Brings a copy up to date. A session that is not known yet is new.
    pub fn follow(&mut self, update: Update) {
        let id = update.session.clone();
        let Some(copy) = self.find_mut(&id) else {
            return self.0.insert(0, Session::copy(update));
        };
        if !copy.follow(update) {
            log::error!("the copy of {id} has missed something");
        }
    }

    pub fn forget(&mut self, id: &str) {
        self.0.retain(|s| s.meta.id != id);
    }

    pub fn find(&self, id: &str) -> Option<&Session> {
        self.iter().find(|s| s.meta.id == id)
    }

    pub(crate) fn find_mut(&mut self, id: &str) -> Option<&mut Session> {
        self.0.iter_mut().find(|s| s.meta.id == id)
    }

    /// The title of a session, other than this one, whose agent works in one of the folders,
    /// or in one around or inside it.
    pub fn at_work(&self, folders: &[PathBuf], id: &str) -> Option<String> {
        let shares = |dir: &PathBuf| {
            let near = |f: &PathBuf| f.starts_with(dir) || dir.starts_with(f);
            folders.iter().any(near)
        };
        self.iter()
            .filter(|s| s.meta.id != id && s.is_working())
            .find(|s| s.meta.folders().iter().any(shares))
            .map(Session::title)
    }

    /// Why nobody should change files in the folders of a session now.
    pub fn busy(&self, id: &str, folders: &[PathBuf]) -> Option<String> {
        if self.find(id).is_some_and(|s| s.is_working()) {
            return Some("The agent is at work. Wait until it is done, or stop it.".into());
        }
        self.beside(id, folders)
    }

    pub fn beside(&self, id: &str, folders: &[PathBuf]) -> Option<String> {
        let other = self.at_work(folders, id)?;
        Some(format!(
            "The agent of “{other}” is at work in the same folder. Wait until it is done, or stop it."
        ))
    }

    /// Every session that works in a worktree, and whether one of them is at work.
    pub fn users_of(&self, tree: &WorktreeInfo) -> (Vec<String>, bool) {
        let uses = |s: &&Session| {
            let own = s.meta.worktree.as_ref();
            let folders = s.meta.folders();
            own.is_some_and(|t| t.path == tree.path)
                || folders.iter().any(|dir| dir.starts_with(&tree.path))
        };
        let all: Vec<&Session> = self.iter().filter(uses).collect();
        let busy = all.iter().any(|s| s.is_working());
        (all.iter().map(|s| s.meta.id.clone()).collect(), busy)
    }

    /// The other sessions that work on the same task.
    pub fn rivals(&self, id: &str) -> Vec<String> {
        let arena = |meta: &SessionMeta| meta.arena.as_ref().map(|a| a.id.clone());
        let Some(own) = self.find(id).and_then(|s| arena(&s.meta)) else {
            return vec![];
        };
        self.iter()
            .filter(|s| s.meta.id != id && arena(&s.meta).as_ref() == Some(&own))
            .map(|s| s.meta.id.clone())
            .collect()
    }

    /// The side chats of a session, which go with it.
    pub fn side_chats(&self, id: &str) -> Vec<String> {
        let own = |s: &&Session| s.meta.side && s.meta.parent.as_deref() == Some(id);
        let own = self.iter().filter(own);
        own.map(|s| s.meta.id.clone()).collect()
    }

    /// The other sessions with what they are called after `@session:`.
    pub fn names(&self, own: &str) -> Vec<(String, &Session)> {
        let others: Vec<_> = (self.iter())
            .filter(|s| s.meta.id != own && !s.meta.side)
            .map(|s| (slug_of(&s.title()), s))
            .collect();
        let same = |name: &str| others.iter().filter(|(n, _)| n == name).count() > 1;
        let named = others.iter().map(|(name, s)| match same(name) {
            true => (format!("{name}-{}", &s.meta.id[..4]), *s),
            false => (name.clone(), *s),
        });
        named.collect()
    }
}

/// How a title is written after `@codemap:` and the like.
pub fn slug_of(title: &str) -> String {
    let words = title.split(|c: char| !c.is_alphanumeric());
    let words: Vec<String> = words
        .filter(|w| !w.is_empty())
        .take(8)
        .map(str::to_lowercase)
        .collect();
    words.join("-")
}

/// The gist of a conversation for another agent: requests and the last answer.
pub(super) fn summary(session: &Session) -> String {
    let mut text = format!("“{}”", session.title());
    for item in &session.items {
        if let Body::User(prompt) = &item.body {
            text.push_str(&format!("\nUser: {}", first_line(&prompt.text, 300)));
        }
    }
    let last = session.items.iter().rev().find_map(|i| match &i.body {
        Body::Assistant { text } if i.parent.is_none() && !text.trim().is_empty() => Some(text),
        _ => None,
    });
    if let Some(last) = last {
        let last: String = last.chars().take(4000).collect();
        text.push_str(&format!("\nLast answer: {last}"));
    }
    text
}
