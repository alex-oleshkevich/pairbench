//! What a person does in the app between two messages, so that the agent does not have to be told.

use crate::diff::file_diff;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

/// Older ones are forgotten.
const KEPT: usize = 100;
/// A longer diff says only which file it was.
const LONG: usize = 4000;
/// All that is told at once.
const MOST: usize = 12_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Doing {
    Edited(PathBuf, String),
    Ran(PathBuf, String),
}

impl Doing {
    /// Nothing if the text is the same.
    pub fn edited(path: &Path, before: &str, after: &str) -> Option<Self> {
        let short = before.len().max(after.len()) < 1_000_000;
        let name = path.display().to_string();
        let diff = short.then(|| file_diff(&name, Some(before), Some(after)));
        if diff.as_deref() == Some("") {
            return None;
        }
        // The names above the first part are said anyway.
        let diff = diff.and_then(|d| Some(d[d.find("@@")?..].to_owned()));
        let diff = diff.filter(|d| d.len() < LONG).unwrap_or_default();
        Some(Doing::Edited(path.into(), diff))
    }

    /// `line` is what stood in the terminal, with its prompt.
    pub fn ran(dir: &Path, line: &str) -> Option<Self> {
        let line: String = line.trim().chars().take(500).collect();
        (!line.is_empty()).then(|| Doing::Ran(dir.into(), line))
    }
}

#[derive(Default)]
pub struct Doings {
    all: VecDeque<(u64, Doing)>,
    count: u64,
    /// How far each session was told.
    told: HashMap<String, u64>,
}

impl Doings {
    pub fn add(&mut self, doing: Doing) {
        self.count += 1;
        self.all.push_back((self.count, doing));
        if self.all.len() > KEPT {
            self.all.pop_front();
        }
    }

    fn new_to<'a>(&'a self, session: &str) -> impl Iterator<Item = &'a Doing> + use<'a> {
        let from = self.told.get(session).copied().unwrap_or(0);
        let new = self.all.iter().filter(move |(at, _)| *at > from);
        new.map(|(_, doing)| doing)
    }

    /// Whether the person saved a file and the session was not told yet.
    pub fn touched(&self, session: &str, path: &Path) -> bool {
        let mut new = self.new_to(session);
        new.any(|doing| matches!(doing, Doing::Edited(p, _) if p == path))
    }

    /// What happened in the folders of a session since it was asked for last, or nothing.
    pub fn news(&mut self, session: &str, folders: &[PathBuf]) -> String {
        let near = |path: &Path| folders.iter().any(|dir| path.starts_with(dir));
        let (mut edits, mut commands) = (String::new(), String::new());
        for doing in self.new_to(session) {
            match doing {
                Doing::Edited(path, diff) if near(path) => {
                    edits.push_str(&format!("\nEdited {}:\n", path.display()));
                    match diff.is_empty() || edits.len() + diff.len() > MOST {
                        true => edits.push_str("(read it to see the change)\n"),
                        false => edits.push_str(diff),
                    }
                }
                Doing::Ran(dir, line) if near(dir) => commands.push_str(&format!("\n{line}")),
                _ => {}
            }
        }
        self.told.insert(session.into(), self.count);
        if edits.is_empty() && commands.is_empty() {
            return String::new();
        }
        if !commands.is_empty() {
            commands = format!("\nLines they entered in the terminal:{commands}\n");
        }
        format!(
            "\n\n[Since your last answer the user did this in the editor. It is background, not a \
             request, and may have nothing to do with the message.]\n{edits}{commands}"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Doings {
        fn edited(&mut self, path: &Path, before: &str, after: &str) {
            if let Some(doing) = Doing::edited(path, before, after) {
                self.add(doing);
            }
        }

        fn ran(&mut self, dir: &Path, line: &str) {
            if let Some(doing) = Doing::ran(dir, line) {
                self.add(doing);
            }
        }
    }

    #[test]
    fn each_session_hears_once_what_happened_in_its_folders() {
        let mut doings = Doings::default();
        let folders = [PathBuf::from("/p")];
        doings.edited(Path::new("/p/a.rs"), "one\ntwo\n", "one\n2\n");
        doings.edited(Path::new("/p/same.rs"), "x", "x");
        doings.edited(Path::new("/other/b.rs"), "", "secret");
        doings.ran(Path::new("/p/sub"), "$ cargo test  ");
        doings.ran(Path::new("/p"), "  ");
        assert!(doings.touched("s", Path::new("/p/a.rs")));
        let news = doings.news("s", &folders);
        assert!(news.contains("Edited /p/a.rs:\n@@"), "{news}");
        assert!(news.contains("-two\n+2\n"), "{news}");
        assert!(news.contains("\n$ cargo test\n"), "{news}");
        assert!(
            !news.contains("same.rs") && !news.contains("secret"),
            "{news}"
        );
        assert_eq!(doings.news("s", &folders), "");
        assert!(!doings.touched("s", Path::new("/p/a.rs")));
        assert!(!doings.news("t", &folders).is_empty());
    }

    #[test]
    fn a_long_change_is_only_named() {
        let mut doings = Doings::default();
        doings.edited(Path::new("/p/a"), "", &"long line\n".repeat(1000));
        let news = doings.news("s", &[PathBuf::from("/p")]);
        assert!(news.contains("Edited /p/a:\n(read it"), "{news}");
        assert!(news.len() < 500);
    }
}
