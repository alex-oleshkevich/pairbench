//! What a session has changed, what of it was looked at, and what goes back.

use super::places::begin;
use super::*;
use crate::undo::Put;

impl Back {
    pub(super) fn folders(&self) -> Vec<PathBuf> {
        match self {
            Back::Files { dir, .. } | Back::Part(dir, _) => vec![dir.clone()],
            Back::Folders(all) => all.iter().map(|(dir, _)| dir.clone()).collect(),
            Back::Undo(all) => all.iter().map(|(dir, _)| dir.clone()).collect(),
        }
    }

    fn run(self) -> Vec<(PathBuf, anyhow::Result<Put>)> {
        match self {
            Back::Files {
                dir,
                base,
                others,
                shown,
                paths,
            } => {
                let put = git::differ(&dir, &shown, &paths).and_then(|new| match new.first() {
                    Some(path) => {
                        anyhow::bail!(
                            "{path} has changed since the list was read. Look at it again"
                        )
                    }
                    None => git::reject(&dir, base.as_deref(), &others, &paths),
                });
                vec![(dir, put)]
            }
            Back::Part(dir, part) => {
                let put = git::undo_part(&dir, &part);
                vec![(dir, put)]
            }
            Back::Folders(all) => all
                .into_iter()
                .map(|(dir, tree)| {
                    let put = git::restore(&dir, Some(&tree), None);
                    (dir, put)
                })
                .collect(),
            Back::Undo(all) => all
                .into_iter()
                .map(|(dir, undo)| {
                    let put = git::undo(&dir, &undo);
                    (dir, put)
                })
                .collect(),
        }
    }
}

type Snapshots = Vec<(anyhow::Result<String>, PathBuf)>;

impl Server {
    /// Notes how the folders of an idle session are, and goes on if no turn began meanwhile,
    /// since then its first changes are in there.
    fn note(&self, id: &str, then: impl FnOnce(&mut Self, &str, Snapshots) + 'static) {
        let Some(session) = self.sessions.find(id).filter(|s| !s.is_running()) else {
            return;
        };
        let (id, folders) = (id.to_owned(), session.meta.folders());
        let turn = session.meta.turns.list.len();
        let owner = id.clone();
        let work = move || {
            // A folder without git has nothing to look at.
            let all = folders.into_iter().filter(|dir| git::root(dir).is_some());
            all.map(|dir| (git::snapshot(&dir, &owner), dir)).collect()
        };
        self.later(work, move |this, trees| {
            let same = |s: &Session| !s.is_running() && s.meta.turns.list.len() == turn;
            if this.sessions.find(&id).is_some_and(same) {
                then(this, &id, trees);
            }
        });
    }

    /// Notes how the agent left the files, so that what others do from now on is theirs.
    pub(super) fn note_turn(&self, id: &str) {
        self.note(id, |this, id, trees| {
            this.change(id, |meta| {
                for (tree, dir) in trees {
                    if let Ok(tree) = tree {
                        meta.end_turn(&dir, tree);
                    }
                }
            });
            // A turn that began by itself was not a part of the work until now.
            this.count(id);
        });
    }

    /// Everything as it is now counts as looked at, in all folders.
    pub(super) fn accept(&self, id: &str) {
        self.note(id, |this, id, trees| {
            for (tree, dir) in trees {
                match tree {
                    Ok(tree) => this.change(id, |meta| meta.seen_all(&dir, tree)),
                    Err(error) => this.message(Level::Error, format!("{error:#}")),
                }
            }
            this.count(id);
        });
    }

    /// Counts for the sessions at the top of the list, one after the other, so that the list says
    /// what is new before any of them was opened. Those on a server wait until it is needed.
    pub(super) fn count_recent(&self) {
        let here = |s: &&Session| !s.meta.archived && far(&s.meta).is_none();
        let recent = self.sessions.iter().filter(here).take(12);
        let ids: Vec<_> = recent.map(|s| s.meta.id.clone()).collect();
        let me = self.me.clone();
        spawn_local(async move {
            for id in ids {
                tokio::time::sleep(Duration::from_millis(400)).await;
                let Some(server) = me.upgrade() else { return };
                let mut server = server.borrow_mut();
                if !server.counted.contains(&id) {
                    server.count(&id);
                }
            }
        });
    }

    /// Counts what changed since a person last looked.
    pub(super) fn count(&mut self, id: &str) {
        let Some(session) = self.sessions.find(id) else {
            return;
        };
        let folders = unseen(&session.meta);
        self.counted.insert(id.into());
        let work = move || {
            let branch = folders.first().and_then(|(_, _, dir)| git::branch(dir));
            let (mut files, mut failed) = (Vec::new(), false);
            for (base, own, dir) in folders.iter().filter(|(.., dir)| git::root(dir).is_some()) {
                let Ok(text) = git::changes(dir, base.as_deref()) else {
                    failed = true;
                    continue;
                };
                let text = git::only_own(dir, text, own.as_deref());
                files.extend(diff::split_files(&text).into_iter().map(|(path, text)| {
                    let (added, removed) = diff::stats(&text);
                    (dir.clone(), path, added, removed)
                }));
            }
            (branch, files, failed)
        };
        let session = id.to_owned();
        self.later(work, move |this, (branch, files, failed)| {
            let tally = Tally {
                files: files.len(),
                added: files.iter().map(|f| f.2).sum(),
                removed: files.iter().map(|f| f.3).sum(),
                failed,
            };
            this.news.push(Told::Tally {
                session,
                tally,
                files,
                branch,
            });
        });
    }

    /// A folder counts as looked at as it is in a tree.
    pub(super) fn accept_shown(&mut self, id: &str, dir: PathBuf, tree: String) {
        self.change(id, |meta| meta.seen_all(&dir, tree.clone()));
        let (id, owner) = (id.to_owned(), id.to_owned());
        self.later(
            move || git::keep(&dir, &owner, &[&tree]),
            move |this, kept| {
                if let Err(error) = kept {
                    this.message(Level::Error, format!("{error:#}"));
                }
                this.count(&id);
            },
        );
    }

    /// One part of a change, or some files, count as looked at.
    pub(super) fn accept_some(&mut self, id: &str, dir: PathBuf, what: Taken) {
        let Some(session) = self.sessions.find(id) else {
            return;
        };
        let base = session.meta.unseen_base(&dir);
        let (id, owner) = (id.to_owned(), id.to_owned());
        let work = {
            let (dir, base, what) = (dir.clone(), base.clone(), what.clone());
            move || {
                let base = base.as_deref();
                let tree = match &what {
                    Taken::Part(part) => git::take_part(&dir, base, part),
                    Taken::Files(from, paths) => git::take_files(&dir, base, from, paths),
                }?;
                git::keep(&dir, &owner, &[&tree])?;
                anyhow::Ok(tree)
            }
        };
        self.later(work, move |this, taken| {
            let now = this.sessions.find(&id);
            let now = now.and_then(|s| s.meta.unseen_base(&dir));
            match taken {
                // Something else was accepted meanwhile and must not be lost.
                Ok(_) if now != base => return this.accept_some(&id, dir, what),
                Ok(tree) => this.change(&id, |meta| meta.set_seen(&dir, tree)),
                Err(error) => this.message(Level::Error, format!("{error:#}")),
            }
            this.count(&id);
        });
    }

    /// Remembers how the files are now, under a name.
    pub(super) fn checkpoint(&mut self, id: &str, name: String) {
        let Some(session) = self.sessions.find(id) else {
            return;
        };
        let folders = session.meta.folders();
        let (id, owner) = (id.to_owned(), id.to_owned());
        let work = move || {
            let mut trees = Vec::new();
            for dir in folders {
                if let Some(tree) = begin(&dir, &owner)? {
                    trees.push((dir, tree));
                }
            }
            anyhow::ensure!(
                !trees.is_empty(),
                "this needs a folder that is in a git repository"
            );
            anyhow::Ok(trees)
        };
        self.later(work, move |this, trees| match trees {
            Ok(trees) => {
                let text = format!("Checkpoint “{name}” saved. Find it in the session's menu.");
                let time = now();
                let checkpoint = Checkpoint { name, time, trees };
                this.change(&id, |meta| meta.checkpoints.push(checkpoint));
                this.message(Level::Info, text);
            }
            Err(error) => {
                let text = format!("The checkpoint was not saved: {error:#}");
                this.message(Level::Error, text);
            }
        });
    }

    /// Puts files back, unless an agent is at work there. What they were is kept, and the
    /// message offers to take it back.
    pub(super) fn put_back(&mut self, id: &str, what: Back) {
        self.put_back_then(id, what, |_, _| {});
    }

    pub(super) fn put_back_then(
        &mut self,
        id: &str,
        what: Back,
        then: impl FnOnce(&mut Self, Result<(), String>) + 'static,
    ) {
        if let Some(text) = self.sessions.busy(id, &what.folders()) {
            let text = format!("Nothing was put back. {text}");
            self.message(Level::Warning, text.clone());
            return then(self, Err(text));
        }
        let id = id.to_owned();
        let undoing = matches!(what, Back::Undo(_));
        let part = matches!(what, Back::Part(..));
        self.later(
            move || what.run(),
            move |this, results| {
                let (mut count, mut lines, mut undo) = (0, Vec::new(), Vec::new());
                let mut level = Level::Info;
                for (dir, result) in results {
                    match result {
                        Ok(put) => {
                            count += put.count;
                            if !put.problems.is_empty() {
                                if level != Level::Error {
                                    level = Level::Warning;
                                }
                                // A folder that is in the way can have thousands of files.
                                let more = put.problems.len().saturating_sub(5);
                                lines.extend(put.problems.into_iter().take(5));
                                let more = (more > 0)
                                    .then(|| format!("{more} more were left as they are."));
                                lines.extend(more);
                            }
                            if put.count > 0 {
                                undo.push((dir, put.undo));
                            }
                        }
                        Err(error) => {
                            level = Level::Error;
                            lines.push(format!("{error:#}"));
                        }
                    }
                }
                let what = match (undoing, count) {
                    (true, _) => "Undone.".to_owned(),
                    (_, 0) => "Nothing was put back.".into(),
                    _ if part => "The part was put back.".into(),
                    (_, 1) => "1 file was put back.".into(),
                    (_, n) => format!("{n} files were put back."),
                };
                lines.insert(0, what);
                let text = lines.join("\n");
                let done = match level {
                    Level::Error => Err(text.clone()),
                    _ => Ok(()),
                };
                this.say(News::PutBack(id.clone(), level, text, undo, undoing));
                this.count(&id);
                then(this, done);
            },
        );
    }
}
