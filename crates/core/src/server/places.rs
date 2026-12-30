//! Sessions come and go, and the folders they work in.

use super::sessions::summary;
use super::*;
use crate::config::Backend;
use crate::customize;
use crate::event::{Body, Event};
use crate::provider;
use crate::session::slug;
use crate::store::{Extra, delete_session};

/// What later changes in a folder are compared with, and go back to: everything as it is now,
/// also what is not committed yet. Nothing for a folder without git.
pub(super) fn begin(dir: &Path, owner: &str) -> anyhow::Result<Option<String>> {
    match git::root(dir) {
        Some(_) => git::snapshot(dir, owner).map(Some),
        None => Ok(None),
    }
}

/// Says that changes cannot be told from what was there before.
fn no_base(dir: &Path, error: &anyhow::Error) -> String {
    let dir = host::shown(dir);
    format!("The files in {dir} could not be noted, so changes cannot be rejected there: {error:#}")
}

/// A folder as it is when a session starts to work in it, and what went wrong.
fn extra(dir: PathBuf, owner: &str) -> (Extra, Option<String>) {
    let base = begin(&dir, owner);
    let problem = base.as_ref().err().map(|error| no_base(&dir, error));
    let extra = Extra {
        base: base.unwrap_or_default(),
        head: git::head(&dir),
        dir,
        ..Extra::default()
    };
    (extra, problem)
}

/// The folder of a new session, made ready on the disk.
struct Ready {
    /// What the person has chosen, which may not be where the agent works.
    dir: PathBuf,
    cwd: PathBuf,
    worktree: Option<WorktreeInfo>,
    base: Option<String>,
    head: Option<String>,
    extra: Vec<Extra>,
    problems: Vec<String>,
}

fn prepare(
    new: &NewSession,
    owner: &str,
    name: &str,
    worktrees: &Path,
    trusted: bool,
) -> Result<Ready, String> {
    let shown = || host::shown(&new.dir);
    let dir = host::canonicalize(&new.dir).map_err(|e| format!("{}: {e:#}", shown()))?;
    match host::folder(&dir) {
        Ok(true) => {}
        Ok(false) => return Err(format!("{} is not a folder", host::shown(&dir))),
        Err(error) => return Err(format!("{}: {error:#}", host::shown(&dir))),
    }
    let mut problems = Vec::new();
    let (cwd, worktree, base) = match &new.place {
        Place::Local => (dir.clone(), None, begin(&dir, owner)),
        place => {
            let tree = match place {
                Place::Worktree(tree) => tree.clone(),
                _ => {
                    let dirty = git::dirty_files(&dir).unwrap_or(0);
                    let tree = git::create_worktree(&dir, worktrees, name)
                        .map_err(|e| format!("{e:#}"))?;
                    if let Err(error) = customize::after_worktree(&dir, &tree.path, trusted) {
                        let _ = git::drop_worktree(&dir, &tree);
                        return Err(error);
                    }
                    if dirty > 0 {
                        let files = match dirty {
                            1 => "1 uncommitted change".into(),
                            n => format!("{n} uncommitted changes"),
                        };
                        problems.push(format!("The worktree starts from the last commit, without {files} in the original folder."));
                    }
                    tree
                }
            };
            let base = begin(&tree.path, owner);
            // Keep working in the same subfolder the person picked.
            let inner = git::root(&dir).and_then(|root| {
                dir.strip_prefix(host::canonicalize(&root).ok()?)
                    .ok()
                    .map(PathBuf::from)
            });
            let info = WorktreeInfo {
                path: tree.path,
                branch: tree.branch,
                origin: dir.clone(),
            };
            let cwd = match inner.filter(|inner| !inner.as_os_str().is_empty()) {
                Some(inner) => info.path.join(inner),
                None => info.path.clone(),
            };
            (cwd, Some(info), base)
        }
    };
    let folders = new.extra.iter().map(|dir| extra(dir.clone(), owner));
    let (extra, unknown): (Vec<Extra>, Vec<_>) = folders.unzip();
    problems.extend(unknown.into_iter().flatten());
    problems.extend(base.as_ref().err().map(|error| no_base(&cwd, error)));
    Ok(Ready {
        dir,
        head: git::head(&cwd),
        cwd,
        worktree,
        base: base.unwrap_or_default(),
        extra,
        problems,
    })
}

impl Server {
    /// Starts a session, and goes on with its id or with why there is none.
    pub(super) fn create(
        &mut self,
        new: NewSession,
        prompt: Prompt,
        then: impl FnOnce(&mut Self, Result<String, String>) + 'static,
    ) {
        if self.runnable(&new.agent).is_none() {
            return then(self, Err("Choose an agent first.".into()));
        }
        let worktrees = self.store.worktrees_dir();
        // What a session starts in its worktree belongs to the same project.
        let parent = new.parent.as_ref().and_then(|id| self.sessions.find(id));
        let parent = parent.and_then(|s| s.meta.worktree.clone());
        let parent = parent.filter(|tree| new.dir.starts_with(&tree.path));
        let origin = parent.as_ref().map_or(&new.dir, |tree| &tree.origin);
        let trusted = self.store.is_trusted(origin);
        let name = slug(prompt.text.trim_start_matches("/goal "));
        // Its snapshots are kept under its name from the beginning.
        let id = SessionMeta::default().id;
        let work = {
            let (id, new) = (id.clone(), new.clone());
            move || prepare(&new, &id, &name, &worktrees, trusted)
        };
        self.later(work, move |this, ready| {
            let mut ready = match ready {
                Ok(ready) => ready,
                Err(error) => return then(this, Err(error)),
            };
            if let Some(parent) = parent {
                ready.dir.clone_from(&parent.origin);
                match &mut ready.worktree {
                    Some(own) => own.origin = parent.origin,
                    None => ready.worktree = Some(parent),
                }
            }
            // An agent with modes of its own knows nothing of ours, and nobody could change
            // it later.
            let agent = this.setup.agents.iter().find(|a| a.id == new.agent);
            let known = agent.map(|a| provider::supported_modes(a.backend));
            let mode = match known.unwrap_or_default().contains(&new.mode) {
                true => new.mode,
                false => Mode::Code,
            };
            let mut session = Session::new(SessionMeta {
                id: id.clone(),
                space: Some(this.space_for(&ready.dir)),
                agent: new.agent,
                cwd: ready.cwd,
                extra: ready.extra,
                worktree: ready.worktree,
                base: ready.base,
                head: ready.head,
                model: new.model,
                limit: this.setup.spend_limit,
                mode,
                team: new.team,
                tuning: new.tuning,
                parent: new.parent,
                arena: new.arena,
                ..SessionMeta::default()
            });
            for text in ready.problems {
                let notice = Event::notice(Level::Warning, text);
                session.apply(notice, &this.store, &this.rules);
            }
            this.insert(session);
            this.send(&id, prompt, When::Next, new.terminal);
            then(this, Ok(id));
        });
    }

    /// Lets a session work in one more folder. That it is one was looked at before.
    pub(super) fn add_folder(&mut self, id: &str, dir: PathBuf) {
        let (id, owner) = (id.to_owned(), id.to_owned());
        self.later(
            move || extra(dir, &owner),
            move |this, (extra, problem)| {
                let Some(session) = this.sessions.find(&id) else {
                    return;
                };
                if session.is_working() {
                    let text = "The agent began to work, so the folder was not added. Wait until it is done, then add it again.";
                    return this.message(Level::Warning, text);
                }
                if session.meta.folders().contains(&extra.dir) {
                    return;
                }
                this.with(&id, |s, store| {
                    s.meta.extra.push(extra);
                    // The agent learns its folders when it starts.
                    s.close();
                    s.save_meta(store);
                });
                if let Some(text) = problem {
                    this.message(Level::Warning, text);
                }
                this.folders_changed(&id);
            },
        );
    }

    pub(super) fn drop_folder(&mut self, id: &str, dir: &Path) {
        if self.sessions.find(id).is_some_and(|s| s.is_working()) {
            let text = "Wait until the agent is done, then take the folder away.";
            return self.message(Level::Warning, text);
        }
        self.with(id, |s, store| {
            s.meta.extra.retain(|e| e.dir != dir);
            s.close();
            s.save_meta(store);
        });
        self.folders_changed(id);
    }

    fn folders_changed(&mut self, id: &str) {
        self.count(id);
        self.say(News::Folders(id.into()));
    }

    pub(super) fn duplicate(&mut self, id: &str) -> Option<String> {
        let copy = match self.with(id, |s, store| s.duplicate(store))? {
            Ok(copy) => copy,
            Err(error) => {
                let text = format!("The session could not be copied: {error:#}");
                self.message(Level::Error, text);
                return None;
            }
        };
        let new = copy.meta.id.clone();
        let names = (id.to_owned(), new.clone());
        // The model's side of the conversation is where the agent runs.
        if let Some(host) = far(&copy.meta) {
            let (id, names) = (new.clone(), names.clone());
            self.copying.insert(id.clone());
            self.later(
                move || host.call::<()>("session.copy", names),
                move |this, copied| {
                    this.copying.remove(&id);
                    if let Err(error) = copied {
                        let text = format!(
                            "The agent of the copy does not know the conversation so far: {error:#}"
                        );
                        this.message(Level::Error, text);
                    }
                },
            );
        }
        let folders = copy.meta.folders();
        spawn_blocking(move || {
            for dir in folders.iter().filter(|dir| git::root(dir).is_some()) {
                if let Err(error) = git::share(dir, &names.0, &names.1) {
                    log::warn!("snapshots are not kept for the copy: {error:#}");
                }
            }
        });
        self.insert(copy);
        Some(new)
    }

    /// A conversation beside another one, which it knows but cannot disturb.
    pub(super) fn side_chat(&mut self, id: &str) -> Option<String> {
        let (text, old) = self.with(id, |session, store| {
            session.load(store);
            (summary(session), session.meta.clone())
        })?;
        let agent = self.setup.agents.iter().find(|a| a.id == old.agent)?;
        let title = self.sessions.find(id)?.title();
        // Copying a conversation is not possible over ACP, so there it gets a summary.
        let copy = if agent.backend == Backend::Acp || old.provider_session.is_none() {
            let text = format!("What the main session is about:\n\n{text}");
            let mut session = Session::new(SessionMeta {
                space: old.space,
                agent: old.agent,
                cwd: old.cwd,
                worktree: old.worktree,
                base: old.base,
                head: old.head,
                model: old.model,
                tuning: old.tuning,
                limit: self.setup.spend_limit,
                about: Some(text.clone()),
                ..SessionMeta::default()
            });
            let notice = Event::notice(Level::Info, text);
            session.apply(notice, &self.store, &self.rules);
            let copy = session.meta.id.clone();
            self.insert(session);
            copy
        } else {
            self.duplicate(id)?
        };
        self.change(&copy, |meta| {
            meta.parent = Some(id.into());
            meta.side = true;
            meta.title = format!("Side chat: {title}");
            meta.renamed = true;
            meta.mode = Mode::Ask;
        });
        Some(copy)
    }

    /// Deletes pasted pictures of a session that no other one shows.
    fn drop_pictures(&self, session: &Session) {
        let dir = self.store.root.join("attachments");
        let sent = session.items.iter().filter_map(|item| match &item.body {
            Body::User(prompt) => Some(prompt),
            _ => None,
        });
        let all = sent.chain(&session.meta.queue).flat_map(|p| &p.images);
        let own = all.filter(|path| path.starts_with(&dir)).cloned();
        let mut pictures: Vec<PathBuf> = own.collect();
        if pictures.is_empty() {
            return;
        }
        let others = self.sessions.iter();
        let others = others.map(|s| self.store.session_dir(&s.meta.id));
        let others: Vec<PathBuf> = others.collect();
        spawn_blocking(move || {
            for dir in others {
                for file in ["events.jsonl", "meta.json"] {
                    let text = std::fs::read_to_string(dir.join(file)).unwrap_or_default();
                    pictures.retain(|path| {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        !text.contains(&*name)
                    });
                }
            }
            for path in pictures {
                let _ = std::fs::remove_file(path);
            }
        });
    }

    pub(super) fn delete(&mut self, id: &str) {
        for side in self.sessions.side_chats(id) {
            self.delete(&side);
        }
        let Some(index) = self.sessions.iter().position(|s| s.meta.id == id) else {
            return;
        };
        let mut session = self.sessions.0.remove(index);
        session.close();
        self.release();
        session.load(&self.store);
        self.drop_pictures(&session);
        self.news.push(Told::Gone(id.into()));
        self.close_pages(id);
        let (folders, owner) = (session.meta.folders(), id.to_owned());
        spawn_blocking(move || {
            for dir in folders.iter().filter(|dir| git::root(dir).is_some()) {
                let _ = git::forget(dir, &owner);
            }
        });
        let far = far(&session.meta);
        let (dir, own) = (self.store.session_dir(id), id.to_owned());
        let work = move || {
            let there = far.filter(host::Host::is_connected);
            let there = there.map(|host| host.call::<Vec<String>>("session.delete", (&own,)));
            let mut saved = delete_session(&dir)?;
            saved.extend(there.transpose()?.unwrap_or_default());
            anyhow::Ok(saved)
        };
        let (pump, me) = (self.pumps.remove(id), self.me.clone());
        spawn_local(async move {
            if let Some(pump) = pump {
                // It ends with the agent, which may still write.
                let _ = tokio::time::timeout(Duration::from_secs(10), pump).await;
            }
            let Some(server) = me.upgrade() else { return };
            server.borrow().later(work, |this, deleted| match deleted {
                Ok(saved) if saved.is_empty() => {}
                Ok(saved) => {
                    let saved = saved.join(", ");
                    let text = format!("Subagents had unfinished work. It is in {saved}.");
                    this.message(Level::Warning, text);
                }
                Err(error) => {
                    let text = format!("The session's files could not be deleted: {error:#}");
                    this.message(Level::Error, text);
                }
            });
        });
    }

    /// Closes the browser pages of a session and its terminal app, and lets go of its emulator.
    fn close_pages(&self, id: &str) {
        if let Some(hub) = &self.runtime.terminal_app {
            hub.close(id);
        }
        if let Some(hub) = &self.runtime.android {
            hub.leave(id);
        }
        if let Some(hub) = self.runtime.browser.clone() {
            let id = id.to_owned();
            drop(self.runtime.run(move || async move { hub.close_session(&id).await }));
        }
    }

    pub(super) fn set_done(&mut self, id: &str, done: bool) {
        for id in self.sessions.side_chats(id).into_iter().chain([id.into()]) {
            self.with(&id, |s, store| {
                s.meta.archived = done;
                if done && s.is_working() {
                    s.stop_all(store);
                }
                // One that still works is ended when it is through.
                if done && !s.is_working() {
                    s.close();
                }
                s.save_meta(store);
            });
            if done {
                self.close_pages(&id);
            }
        }
    }

    /// Removes a worktree, and lets its sessions go on in the original folder. Git refuses if
    /// anything in it is not committed, and the branch stays.
    pub(super) fn take_worktree(
        &mut self,
        tree: WorktreeInfo,
        shelve: Option<String>,
        visit: bool,
    ) {
        let (all, busy) = self.sessions.users_of(&tree);
        if busy {
            let text = "An agent is at work in this worktree. Stop it first.";
            return self.message(Level::Warning, text);
        }
        self.close_all(all.clone());
        let ids = all.clone();
        let work = move || {
            if let Some(text) = shelve {
                git::shelve(&tree.path, &text)?;
            }
            let removed = git::remove_worktree(&tree.origin, &tree.path)?;
            let bases: Vec<_> = ids.iter().map(|id| begin(&tree.origin, id)).collect();
            anyhow::Ok((bases, removed, tree))
        };
        self.later(work, move |this, result| {
            let (bases, removed, tree) = match result {
                Ok(done) => done,
                Err(error) => {
                    let text = format!("The worktree was kept: {error:#}");
                    return this.message(Level::Error, text);
                }
            };
            if visit {
                this.say(News::Visit(tree.origin.clone()));
            }
            for (id, base) in all.iter().zip(bases) {
                if let Err(error) = &base {
                    this.message(Level::Warning, no_base(&tree.origin, error));
                }
                this.change(id, |meta| {
                    meta.extra.retain(|e| !e.dir.starts_with(&tree.path));
                    if meta.cwd.starts_with(&tree.path) {
                        meta.leave_worktree(base.unwrap_or_default());
                        meta.cwd = tree.origin.clone();
                    }
                });
                this.folders_changed(id);
            }
            let mut text = "Worktree removed.".to_owned();
            if !removed.branch.is_empty() {
                text += &format!(" Its commits are on {}.", removed.branch);
            }
            if let Some(place) = removed.copies {
                let place = host::shown(&place);
                text += &format!(" Files that git ignores were copied to {place}, for 30 days.");
            }
            this.message(Level::Info, text);
        });
    }

    /// Goes on with one session of an arena. The others are archived and their work stays on
    /// their branches.
    pub(super) fn keep(&mut self, id: &str) {
        let rivals = self.sessions.rivals(id);
        let parent = |id: &str| self.sessions.find(id).and_then(|s| s.meta.parent.clone());
        // The first one started the group. Whatever it belonged to is where the kept one goes.
        let above = parent(id)
            .filter(|first| rivals.contains(first))
            .map(|first| parent(&first));
        self.change(id, |meta| {
            meta.arena = None;
            if let Some(above) = above {
                meta.parent = above;
            }
        });
        let mut trees = Vec::new();
        for rival in &rivals {
            let tree = self.with(rival, |s, store| {
                s.stop(store);
                s.close();
                s.meta.arena = None;
                s.meta.archived = true;
                s.meta.unread = false;
                s.meta.queue.clear();
                s.save_meta(store);
                s.meta.worktree.clone()
            });
            trees.extend(tree.flatten());
        }
        // Their processes may still be writing the last file.
        self.once_idle(rivals, move |this| {
            for tree in trees {
                // A copy or a child of a rival may go on there.
                let (users, _) = this.sessions.users_of(&tree);
                let mut users = users.iter().filter_map(|id| this.sessions.find(id));
                if let Some(user) = users.find(|s| !s.meta.archived) {
                    let place = host::shown(&tree.path);
                    let title = user.title();
                    let text =
                        format!("The worktree {place} was kept, since “{title}” works in it.");
                    this.message(Level::Info, text);
                    continue;
                }
                this.take_worktree(tree, Some("Not kept in the arena".into()), false);
            }
        });
    }
}
