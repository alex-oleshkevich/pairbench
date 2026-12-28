//! Comments on a diff that are not sent yet, and the files somebody has looked at. They are
//! kept with the session.

use crate::pull::Place;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DraftId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineSide {
    Old,
    New,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineRef {
    pub side: LineSide,
    pub line: u32,
}

/// What a comment is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Anchor {
    Line {
        path: Arc<str>,
        start: LineRef,
        end: LineRef,
    },
    File {
        path: Arc<str>,
    },
    /// An answer in a discussion.
    Reply {
        thread_id: Arc<str>,
    },
    /// Another text for a comment that was sent.
    Edit {
        thread_id: Arc<str>,
        note_id: Arc<str>,
    },
}

impl Anchor {
    /// Where the services put it. `None` for what belongs to a discussion.
    pub fn place(&self) -> Option<Place> {
        match self {
            Anchor::Line { path, start, end } => Some(Place {
                path: path.to_string(),
                line: Some(end.line as usize),
                old: end.side == LineSide::Old,
                start: (start != end).then_some((start.side == LineSide::Old, start.line as usize)),
            }),
            Anchor::File { path } => Some(Place {
                path: path.to_string(),
                ..Place::default()
            }),
            Anchor::Reply { .. } | Anchor::Edit { .. } => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub draft_id: DraftId,
    pub anchor: Anchor,
    /// The lines of the diff as they were, to tell whether they are still the same.
    pub quote: Arc<str>,
    pub body: Arc<str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    /// Files that were looked at, with the diff they had then.
    pub viewed: BTreeMap<Arc<str>, u64>,
    pub drafts: Vec<Draft>,
}

/// By what they are about: what is on this computer, or a pull request.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Reviews(BTreeMap<String, Saved>);

const FILE: &str = "review.json";

impl Reviews {
    /// A file that cannot be read is put aside, as somebody wrote what is in it.
    pub fn load(dir: &Path) -> Self {
        let file = dir.join(FILE);
        let Ok(bytes) = std::fs::read(&file) else {
            return Self::default();
        };
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            log::error!("{} cannot be read: {error}", file.display());
            let _ = std::fs::rename(&file, dir.join("review.broken.json"));
            Self::default()
        })
    }

    pub fn save(&self, dir: &Path) -> anyhow::Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut file, self)?;
        file.persist(dir.join(FILE))?;
        Ok(())
    }

    pub fn of(&self, about: &str) -> Saved {
        self.0.get(about).cloned().unwrap_or_default()
    }

    pub fn change(&mut self, about: &str, change: impl FnOnce(&mut Saved)) {
        let saved = self.0.entry(about.to_owned()).or_default();
        change(saved);
        if *saved == Saved::default() {
            self.0.remove(about);
        }
    }

    pub fn next_id(&self) -> DraftId {
        let all = self.0.values().flat_map(|saved| &saved.drafts);
        DraftId(all.map(|draft| draft.draft_id.0).max().unwrap_or(0) + 1)
    }
}

/// The text of a comment for GitLab. It runs `/merge`, `/close` and the like from any comment,
/// and a suggestion there says how many lines it replaces.
pub fn for_gitlab(body: &str, at: Option<&Place>) -> String {
    let text = body.replace('\r', "");
    let lines: Vec<&str> = text.split('\n').collect();

    // An HTML block, `>>>` or `$$` can swallow a fence line, and then no fence is certain.
    let mut certain = !lines.iter().any(|line| {
        line.trim_start().starts_with('<') || line.starts_with(">>>") || line.starts_with("$$")
    });
    let above = at.and_then(|at| match (at.old, at.start, at.line) {
        (false, Some((false, start)), Some(end)) => end.checked_sub(start).filter(|n| *n > 0),
        _ => None,
    });

    let mut fence_end = 0;
    let mut sent = Vec::with_capacity(lines.len());
    for (index, &line) in lines.iter().enumerate() {
        let mut fenced = index < fence_end;
        let mut suggestion = None;
        if !fenced && let Some((run, info)) = fence(line) {
            suggestion = above.filter(|_| info.trim() == "suggestion");
            let ends = |next: &&str| {
                fence(next)
                    .is_some_and(|(other, info)| other.starts_with(run) && info.trim().is_empty())
            };
            let close = lines[index + 1..].iter().position(ends).map(|at| index + 1 + at);
            // The first line that could close it has to do so beyond doubt.
            certain = certain
                && line.starts_with(run)
                && !(run.starts_with('`') && info.contains('`'))
                && close.is_some_and(|at| lines[at].trim_start_matches(&run[..1]).is_empty());
            if certain && let Some(at) = close {
                fence_end = at + 1;
                fenced = true;
            }
        }
        let command = line.strip_prefix('/').is_some_and(|rest| {
            rest.starts_with(|c: char| c.is_ascii_alphabetic()) && !fenced
        });
        sent.push(match suggestion {
            Some(above) => format!("{}:-{above}+0", line.trim_end()),
            None if command => format!("\\{line}"),
            None => line.to_owned(),
        });
    }
    sent.join("\n")
}

fn fence(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_start();
    let mark = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let info = rest.trim_start_matches(mark);
    let run = &rest[..rest.len() - info.len()];
    (run.len() >= 3).then_some((run, info))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(id: u64) -> Draft {
        Draft {
            draft_id: DraftId(id),
            anchor: Anchor::File { path: "a.rs".into() },
            quote: "".into(),
            body: "Why?".into(),
        }
    }

    #[test]
    fn drafts_are_kept_and_a_broken_file_is_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let mut all = Reviews::load(dir.path());
        assert_eq!(all, Reviews::default());
        all.change("pull 3", |saved| saved.drafts.push(draft(4)));
        all.change("local", |saved| {
            saved.viewed.insert("a.rs".into(), u64::MAX);
        });
        all.save(dir.path()).unwrap();
        let again = Reviews::load(dir.path());
        assert_eq!(again, all);
        assert_eq!(again.next_id(), DraftId(5));
        assert!(again.of("pull 4").drafts.is_empty());

        // Nothing is left of a review where nothing is left.
        all.change("local", |saved| saved.viewed.clear());
        assert_eq!(serde_json::to_value(&all).unwrap().as_object().unwrap().len(), 1);

        std::fs::write(dir.path().join(FILE), "{ broken").unwrap();
        assert_eq!(Reviews::load(dir.path()), Reviews::default());
        let kept = std::fs::read_to_string(dir.path().join("review.broken.json")).unwrap();
        assert_eq!(kept, "{ broken");
    }

    #[test]
    fn gitlab_runs_no_commands_from_a_comment() {
        let range = Place {
            path: "a.rs".into(),
            line: Some(9),
            start: Some((false, 7)),
            old: false,
        };
        let text = |body: &str| for_gitlab(body, Some(&range));
        assert_eq!(text("/close\r\nplease"), "\\/close\nplease");
        assert_eq!(text("/ 2 is wrong, see /close"), "/ 2 is wrong, see /close");
        assert_eq!(text("```\n/usr\n```\n/merge"), "```\n/usr\n```\n\\/merge");
        // Not closed, so it is not certain what GitLab makes of it.
        assert_eq!(text("```\n/merge"), "```\n\\/merge");
        assert_eq!(text("```suggestion\nx\n```"), "```suggestion:-2+0\nx\n```");
        let one = Place { start: None, ..range };
        assert_eq!(for_gitlab("```suggestion\nx\n```", Some(&one)), "```suggestion\nx\n```");
    }
}
