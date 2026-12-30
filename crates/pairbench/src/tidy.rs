use crate::wire::WorkerInfo;
use anyhow::{Context as _, Result, bail};
use debil_core::event::TurnEnd;
use debil_core::store::{SessionMeta, WorktreeInfo, now, read_json, write_json};
use debil_core::{customize, git, pull, undo};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

const DAY: u64 = 24 * 60 * 60;
const LARGE: u64 = 50_000_000;

/// When a long conversation that rests is compacted. Its next message would be paid in full,
/// because the provider has forgotten the prompt by then.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Compact {
    /// Clients offer it with the next message.
    #[default]
    Return,
    /// Shortly before the prompt is forgotten, which costs a tenth.
    Before,
    Never,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub on: bool,
    pub done_days: u64,
    pub idle_days: u64,
    pub compact: Compact,
}

const LONG: u64 = 200_000;
/// Claude keeps a prompt for an hour; the compaction has to begin while it still does.
const FORGETS_SOON: std::ops::Range<u64> = 56 * 60..59 * 60;

/// Its provider has surely forgotten it, whoever kept it warm.
const FORGOTTEN: u64 = 70 * 60;

/// The tokens a next message would pay in full, if the person should be offered to compact them.
pub fn cold(meta: &SessionMeta, worker: &WorkerInfo, now: u64) -> Option<u64> {
    let cools = worker.agents.iter().any(|a| a.cools && a.id == meta.agent);
    let rests = !meta.in_turn && meta.queue.is_empty() && meta.switch.is_none();
    let offered = worker.compact == Compact::Return && cools && rests;
    let long = meta.usage.context >= LONG && now.saturating_sub(meta.updated) > FORGOTTEN;
    (offered && long).then_some(meta.usage.context)
}

pub fn cools_soon(meta: &SessionMeta, now: u64) -> bool {
    let rests = !meta.in_turn && !meta.archived && meta.queue.is_empty() && meta.open.is_empty();
    rests
        && meta.usage.context >= LONG
        && meta.last_end == Some(TurnEnd::Completed)
        && meta.switch.is_none()
        && meta.cwd.exists()
        && FORGETS_SOON.contains(&now.saturating_sub(meta.updated))
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            on: true,
            done_days: 7,
            idle_days: 14,
            compact: Compact::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tree {
    pub info: WorktreeInfo,
    #[serde(default)]
    pub doomed: bool,
    /// The files as the first session found them, with all that was put there to begin with.
    #[serde(default)]
    pub base: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Shown {
    pub path: PathBuf,
    pub origin: Option<PathBuf>,
    pub branch: Option<String>,
    pub sessions: Vec<String>,
    pub size: u64,
    pub kept: Option<String>,
}

pub struct User {
    pub meta: SessionMeta,
    pub busy: bool,
}

pub struct Tidy {
    file: PathBuf,
    rules: PathBuf,
    folder: PathBuf,
    writing: Mutex<()>,
}

fn command(dir: &Path, args: &[&str]) -> Result<String> {
    let mut git = Command::new("git");
    git::guard(&mut git, dir, false)?;
    let done = git.current_dir(dir).args(args).output()?;
    if !done.status.success() {
        bail!("{}", String::from_utf8_lossy(&done.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&done.stdout).trim().to_owned())
}

/// The files that are not committed, and how many of them are not as they were in `base`.
fn loose(path: &Path, base: Option<&str>) -> Result<(Vec<String>, usize)> {
    let index = command(path, &["ls-files", "-s", "-z"])?;
    let modules = index.split('\0').filter(|line| line.starts_with("160000 "));
    let mut modules = modules.filter_map(|line| Some(line.split_once('\t')?.1));
    if modules.any(|name| path.join(name).join(".git").exists()) {
        bail!("It has submodules.");
    }
    let args = [
        "status",
        "--porcelain",
        "-z",
        "--no-renames",
        "-uall",
        "--ignore-submodules=all",
    ];
    let mut git = Command::new("git");
    git::guard(&mut git, path, false)?;
    let done = git.current_dir(path).args(args).output()?;
    if !done.status.success() {
        bail!("{}", String::from_utf8_lossy(&done.stderr).trim());
    }
    let status = String::from_utf8(done.stdout).context("A file has a name that is not text.")?;
    let names = status.split('\0').filter_map(|line| line.get(3..));
    let names: Vec<String> = names.map(str::to_owned).collect();
    let known = base.filter(|_| !names.is_empty());
    let known = known.map(|base| command(path, &["ls-tree", "-r", "-z", "--full-tree", base]));
    let known = known.and_then(Result::ok).unwrap_or_default();
    let known = known.split('\0').filter_map(|line| {
        let (about, name) = line.split_once('\t')?;
        Some((name, about.split(' ').nth(2)?))
    });
    let known: BTreeMap<&str, &str> = known.collect();
    let as_before = |name: &&String| {
        let own = command(path, &["hash-object", "--", name]).ok();
        own.is_some() && own.as_deref() == known.get(name.as_str()).copied()
    };
    let changed = names.iter().filter(|name| !as_before(name)).count();
    Ok((names, changed))
}

fn is_cache(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "node_modules")
        || path.join("CACHEDIR.TAG").exists()
}

fn walk(dir: &Path, found: &mut impl FnMut(&Path) -> bool) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) && found(&entry.path()) {
            walk(&entry.path(), found);
        }
    }
}

fn unfinished(path: &Path) -> Result<()> {
    let inside = PathBuf::from(command(path, &["rev-parse", "--absolute-git-dir"])?);
    if inside.join("locked").exists() {
        bail!("It is locked with git worktree lock.");
    }
    let open = [
        "rebase-merge",
        "rebase-apply",
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_LOG",
    ];
    if let Some(name) = open.iter().find(|name| inside.join(name).exists()) {
        bail!("Something is not finished in git: {name}.");
    }
    let mut nested = None;
    walk(path, &mut |dir| {
        if dir != path.join(".git") && dir.join(".git").exists() {
            nested.get_or_insert_with(|| dir.to_owned());
        }
        nested.is_none() && !is_cache(dir) && !dir.ends_with(".git")
    });
    match nested {
        Some(dir) => bail!("There is another repository in it: {}.", dir.display()),
        None => Ok(()),
    }
}

fn clear_caches(path: &Path) -> Result<u64> {
    let mut caches = Vec::new();
    walk(path, &mut |dir| {
        let cache = is_cache(dir);
        if cache {
            caches.push(dir.to_owned());
        }
        !cache && !dir.ends_with(".git")
    });
    let mut freed = 0;
    for cache in caches {
        let name = cache.to_string_lossy();
        let size = undo::size(&cache);
        if size > LARGE && command(path, &["check-ignore", "-q", &name]).is_ok() {
            std::fs::remove_dir_all(&cache)?;
            freed += size;
        }
    }
    Ok(freed)
}

/// Only the files that were looked at, so that Git refuses if there are more by now.
fn put_aside(path: &Path, aside: &Path, names: &[String]) -> Result<()> {
    if names.is_empty() {
        return Ok(());
    }
    command(path, &["reset", "-q"])?;
    for name in names {
        let to = aside.join(name);
        std::fs::create_dir_all(to.parent().unwrap_or(aside))?;
        std::fs::rename(path.join(name), to)?;
        // It fails for those that Git does not know.
        let _ = command(path, &["checkout", "-q", "HEAD", "--", name]);
    }
    Ok(())
}

fn drop_merged(origin: &Path, branch: &str) -> Result<()> {
    let range = format!("{branch}@{{upstream}}..{branch}");
    if command(origin, &["rev-list", "--count", &range])? == "0" {
        command(origin, &["branch", "-D", "--", branch])?;
    }
    Ok(())
}

impl Tidy {
    pub fn new(data: &Path, folder: PathBuf) -> Self {
        Self {
            file: data.join("trees.json"),
            rules: data.join("tidy.json"),
            folder,
            writing: Mutex::default(),
        }
    }

    pub fn rules(&self) -> Rules {
        read_json(&self.rules).unwrap_or_default()
    }

    pub fn set_rules(&self, rules: &Rules) -> Result<()> {
        write_json(&self.rules, rules)
    }

    fn trees(&self) -> BTreeMap<PathBuf, Tree> {
        read_json(&self.file).unwrap_or_default()
    }

    pub fn note(&self, metas: &[&SessionMeta]) -> Result<()> {
        let _one = self
            .writing
            .lock()
            .expect("nothing panics while it has this");
        let mut trees = self.trees();
        let before = trees.clone();
        // One that was started by another begins with what that one has not committed.
        let mut metas = metas.to_vec();
        metas.sort_by_key(|meta| meta.parent.is_some());
        for meta in metas {
            let Some(info) = &meta.worktree else { continue };
            if info.path.starts_with(&self.folder) {
                let known = trees.get(&info.path);
                let tree = Tree {
                    info: info.clone(),
                    doomed: false,
                    base: known.map_or_else(|| meta.base.clone(), |tree| tree.base.clone()),
                };
                trees.insert(info.path.clone(), tree);
            }
        }
        if trees != before {
            write_json(&self.file, &trees)?;
        }
        Ok(())
    }

    pub fn session_deleted(&self, info: &WorktreeInfo, left: &[&SessionMeta]) -> Result<()> {
        let _one = self
            .writing
            .lock()
            .expect("nothing panics while it has this");
        let mut trees = self.trees();
        let used = left
            .iter()
            .flat_map(|meta| meta.folders())
            .any(|dir| dir.starts_with(&info.path));
        if let Some(tree) = trees.get_mut(&info.path).filter(|_| !used) {
            tree.doomed = true;
            write_json(&self.file, &trees)?;
        }
        Ok(())
    }

    fn why(&self, tree: &Tree, users: &[&User]) -> Option<&'static str> {
        let rules = self.rules();
        if users.is_empty() {
            return tree.doomed.then_some("The session was deleted.");
        }
        let merged = |user: &&User| {
            user.meta
                .pull
                .as_ref()
                .is_some_and(|pull| pull.state == pull::State::Merged)
        };
        let old = |user: &&User, days: u64| now().saturating_sub(user.meta.updated) > days * DAY;
        if users.iter().all(merged) {
            Some("The pull request was merged.")
        } else if users
            .iter()
            .all(|user| user.meta.archived && old(user, rules.done_days))
        {
            Some("The session was done long ago.")
        } else if users.iter().all(|user| old(user, rules.idle_days)) {
            Some("Nobody worked in it for long.")
        } else {
            None
        }
    }

    fn users<'a>(path: &Path, all: &'a [User]) -> Vec<&'a User> {
        let own = |user: &&User| user.meta.folders().iter().any(|dir| dir.starts_with(path));
        all.iter().filter(own).collect()
    }

    pub fn list(&self, all: &[User]) -> Vec<Shown> {
        let trees = self.trees();
        let mut paths: Vec<PathBuf> = trees.keys().filter(|path| path.exists()).cloned().collect();
        let projects = std::fs::read_dir(&self.folder)
            .into_iter()
            .flatten()
            .flatten();
        let folders = projects.filter_map(|project| std::fs::read_dir(project.path()).ok());
        paths.extend(folders.flatten().flatten().map(|entry| entry.path()));
        paths.sort();
        paths.dedup();
        let shown = |path: PathBuf| {
            let tree = trees.get(&path);
            let users = Self::users(&path, all);
            let kept = match tree {
                None => Some("No session is known for it, so it is left alone.".into()),
                Some(tree) => self
                    .keeps(tree, &users)
                    .err()
                    .map(|error| format!("{error:#}")),
            };
            Shown {
                size: undo::size(&path),
                origin: tree.map(|tree| tree.info.origin.clone()),
                branch: tree.and_then(|tree| tree.info.branch.clone()),
                sessions: users.iter().map(|user| user.meta.id.clone()).collect(),
                kept,
                path,
            }
        };
        paths.into_iter().map(shown).collect()
    }

    /// Fails if it has to stay. The files are there from the beginning and come again with it.
    fn keeps(&self, tree: &Tree, users: &[&User]) -> Result<Vec<String>> {
        let path = &tree.info.path;
        if users.iter().any(|user| user.busy) {
            bail!("Something is running in it.");
        }
        unfinished(path)?;
        match loose(path, tree.base.as_deref())? {
            (names, 0) => Ok(names),
            (_, count) => bail!("{count} files are not committed."),
        }
    }

    pub fn remove(&self, path: &Path, files: bool, users: &dyn Fn() -> Vec<User>) -> Result<()> {
        let trees = self.trees();
        let tree = trees
            .get(path)
            .context("This worktree was not made here.")?;
        let all = users();
        let using = Self::users(path, &all);
        let branch = git::branch(path).filter(|own| tree.info.branch.as_ref() == Some(own));
        if path.exists() && files {
            if using.iter().any(|user| user.busy) {
                bail!("Something is running in it.");
            }
            let path = path.display().to_string();
            command(&tree.info.origin, &["worktree", "remove", "--force", &path])?;
        } else if path.exists() {
            let names = self.keeps(tree, &using)?;
            // The look at the files took a while, and somebody may have begun to work.
            if Self::users(path, &users()).iter().any(|user| user.busy) {
                bail!("Something is running in it.");
            }
            let inside = PathBuf::from(command(path, &["rev-parse", "--absolute-git-dir"])?);
            let aside = inside.join("aside");
            let gone = put_aside(path, &aside, &names);
            let gone = gone.and_then(|()| git::remove_worktree(&tree.info.origin, path));
            if let Err(error) = gone {
                for name in &names {
                    let _ = std::fs::rename(aside.join(name), path.join(name));
                }
                return Err(error);
            }
        } else {
            git::remove_worktree(&tree.info.origin, path)?;
        }
        let merged =
            !using.is_empty() && self.why(tree, &using) == Some("The pull request was merged.");
        if let Some(branch) = branch.filter(|_| merged) {
            let _ = drop_merged(&tree.info.origin, &branch);
        }
        if using.is_empty() {
            let _one = self
                .writing
                .lock()
                .expect("nothing panics while it has this");
            let mut trees = self.trees();
            trees.remove(path);
            write_json(&self.file, &trees)?;
        }
        Ok(())
    }

    pub fn run(&self, users: &dyn Fn() -> Vec<User>) -> Vec<String> {
        let mut said = Vec::new();
        if !self.rules().on {
            return said;
        }
        for (path, tree) in self.trees() {
            let all = users();
            let using = Self::users(&path, &all);
            let Some(why) = self.why(&tree, &using) else {
                continue;
            };
            if !path.exists() && !using.is_empty() {
                continue;
            }
            match self.remove(&path, false, users) {
                Ok(()) => said.push(format!(
                    "The worktree {} was removed. {why}",
                    path.display()
                )),
                Err(error) => {
                    log::info!("{} stays: {error:#}", path.display());
                    let quiet = !using.iter().any(|user| user.busy) && unfinished(&path).is_ok();
                    match quiet.then(|| clear_caches(&path)) {
                        Some(Ok(freed)) if freed > 0 => said.push(format!(
                            "{} MB that can be made again were deleted in {}. The worktree stays: {error:#}",
                            freed / 1_000_000,
                            path.display(),
                        )),
                        Some(Err(error)) => log::warn!("{}: {error:#}", path.display()),
                        _ => {}
                    }
                }
            }
        }
        said
    }
}

pub fn bring_back(info: &WorktreeInfo, trusted: bool) -> Result<()> {
    if info.path.exists() {
        return Ok(());
    }
    let path = info.path.to_string_lossy();
    let branch = info.branch.as_deref().context("Its branch is not known.")?;
    command(&info.origin, &["worktree", "prune"])?;
    if let Some(parent) = info.path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let local = format!("refs/heads/{branch}");
    if command(&info.origin, &["rev-parse", "--verify", "-q", &local]).is_ok() {
        command(&info.origin, &["worktree", "add", &path, branch])?;
    } else {
        let remote = git::remotes(&info.origin).into_iter().next();
        let fetched = remote
            .is_some_and(|remote| command(&info.origin, &["fetch", "--", &remote, branch]).is_ok());
        // A branch that was merged is often deleted, and its work is in the main one.
        let from = if fetched { "FETCH_HEAD" } else { "HEAD" };
        command(
            &info.origin,
            &["worktree", "add", "-b", branch, &path, from],
        )?;
    }
    let ready = customize::after_worktree(&info.origin, &info.path, trusted);
    ready.map_err(|error| {
        let _ = command(&info.origin, &["worktree", "remove", "--force", &path]);
        anyhow::Error::msg(error)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_long_conversation_that_rests_is_compacted_ahead() {
        let mut meta = SessionMeta {
            cwd: std::env::temp_dir(),
            updated: 1000,
            last_end: Some(TurnEnd::Completed),
            ..SessionMeta::default()
        };
        meta.usage.context = LONG;
        let at = 1000 + 57 * 60;
        assert!(cools_soon(&meta, at));
        assert!(!cools_soon(&meta, 1000 + 30 * 60));
        assert!(!cools_soon(&meta, 1000 + 60 * 60));
        let spoil: [fn(&mut SessionMeta); 3] = [
            |meta| meta.usage.context = LONG - 1,
            |meta| meta.in_turn = true,
            |meta| meta.last_end = Some(TurnEnd::Interrupted),
        ];
        for spoil in spoil {
            let mut meta = meta.clone();
            spoil(&mut meta);
            assert!(!cools_soon(&meta, at));
        }
    }

    struct Place {
        root: tempfile::TempDir,
        tidy: Tidy,
        origin: PathBuf,
    }

    fn place() -> Place {
        let root = tempfile::tempdir().unwrap();
        let origin = root.path().join("repo");
        std::fs::create_dir(&origin).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "t"],
            &["commit", "-qm", "first", "--allow-empty"],
        ] {
            command(&origin, args).unwrap();
        }
        let tidy = Tidy::new(root.path(), root.path().join("trees"));
        Place { root, tidy, origin }
    }

    impl Place {
        fn session(&self, name: &str, days: u64, archived: bool) -> SessionMeta {
            let tree = git::create_worktree(&self.origin, &self.tidy.folder, name).unwrap();
            let info = WorktreeInfo {
                path: tree.path,
                branch: tree.branch,
                origin: self.origin.clone(),
            };
            SessionMeta {
                cwd: info.path.clone(),
                worktree: Some(info),
                updated: now() - days * DAY - 1,
                archived,
                ..SessionMeta::default()
            }
        }

        fn run(&self, metas: &[SessionMeta], busy: bool) -> Vec<String> {
            self.tidy.note(&metas.iter().collect::<Vec<_>>()).unwrap();
            let users = || {
                metas
                    .iter()
                    .map(|meta| User {
                        meta: meta.clone(),
                        busy,
                    })
                    .collect()
            };
            self.tidy.run(&users)
        }
    }

    #[test]
    fn only_old_worktrees_go_and_they_come_back() {
        let place = place();
        let new = place.session("new", 1, true);
        let done = place.session("done", 8, true);
        let idle = place.session("idle", 8, false);
        let old = place.session("old", 15, false);
        let all = [new, done, idle, old];
        std::fs::write(all[1].cwd.join("a"), "work").unwrap();
        git::commit_all(&all[1].cwd, "work").unwrap();
        assert!(place.run(&all, true).is_empty());
        assert_eq!(place.run(&all, false).len(), 2);
        let there: Vec<_> = all.iter().map(|meta| meta.cwd.exists()).collect();
        assert_eq!(there, [true, false, true, false]);
        assert!(place.run(&all, false).is_empty());
        bring_back(all[1].worktree.as_ref().unwrap(), true).unwrap();
        assert_eq!(
            std::fs::read_to_string(all[1].cwd.join("a")).unwrap(),
            "work"
        );
        assert!(place.root.path().exists());

        let info = all[1].worktree.as_ref().unwrap();
        git::remove_worktree(&place.origin, &info.path).unwrap();
        let branch = info.branch.as_deref().unwrap();
        command(&place.origin, &["branch", "-D", branch]).unwrap();
        bring_back(info, true).unwrap();
        assert_eq!(git::branch(&info.path).as_deref(), Some(branch));
    }

    #[test]
    fn what_could_be_lost_stays() {
        let place = place();
        let dirty = place.session("dirty", 30, true);
        std::fs::write(dirty.cwd.join("a"), "work").unwrap();
        std::fs::write(dirty.cwd.join(".gitignore"), "target\nsmall\n").unwrap();
        for (name, size) in [("target", 51_000_000), ("small", 10)] {
            let cache = dirty.cwd.join(name);
            std::fs::create_dir(&cache).unwrap();
            std::fs::write(cache.join("CACHEDIR.TAG"), "").unwrap();
            std::fs::write(cache.join("big"), vec![0; size]).unwrap();
        }
        let nested = place.session("nested", 30, true);
        std::fs::create_dir(nested.cwd.join("inner")).unwrap();
        command(&nested.cwd.join("inner"), &["init", "-q"]).unwrap();
        let locked = place.session("locked", 30, true);
        let path = locked.cwd.to_string_lossy();
        command(&place.origin, &["worktree", "lock", &path]).unwrap();
        let foreign = git::create_worktree(&place.origin, &place.tidy.folder, "foreign").unwrap();
        let modules = place.session("modules", 30, true);
        let head = command(&modules.cwd, &["rev-parse", "HEAD"]).unwrap();
        let link = format!("160000,{head},mod");
        std::fs::create_dir(modules.cwd.join("mod")).unwrap();
        command(&modules.cwd.join("mod"), &["init", "-q"]).unwrap();
        command(
            &modules.cwd,
            &["update-index", "--add", "--cacheinfo", &link],
        )
        .unwrap();
        command(&modules.cwd, &["commit", "-qm", "module"]).unwrap();
        let all = [dirty, nested, locked, modules];
        let said = place.run(&all, false);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(all.iter().all(|meta| meta.cwd.exists()) && foreign.path.exists());
        assert!(!all[0].cwd.join("target").exists() && all[0].cwd.join("small").exists());
        assert!(all[0].cwd.join("a").exists());
    }

    #[test]
    fn what_was_put_there_to_begin_with_is_not_work() {
        let place = place();
        let mut meta = place.session("copied", 30, true);
        std::fs::write(meta.cwd.join(".env.local"), "KEY=1").unwrap();
        meta.base = Some(git::snapshot(&meta.cwd, "own").unwrap());
        std::fs::write(meta.cwd.join("work"), "x").unwrap();
        assert!(place.run(std::slice::from_ref(&meta), false).is_empty());
        assert!(meta.cwd.join(".env.local").exists());
        let names = [".env.local".to_owned()];
        let aside = place.root.path().join("aside");
        put_aside(&meta.cwd, &aside, &names).unwrap();
        assert!(!meta.cwd.join(".env.local").exists() && aside.join(".env.local").exists());
        std::fs::rename(aside.join(".env.local"), meta.cwd.join(".env.local")).unwrap();
        std::fs::remove_file(meta.cwd.join("work")).unwrap();
        assert_eq!(place.run(std::slice::from_ref(&meta), false).len(), 1);
        assert!(!meta.cwd.exists());
    }

    #[test]
    fn the_worktree_of_a_deleted_session_goes_and_its_branch_stays() {
        let place = place();
        let meta = place.session("gone", 0, false);
        assert!(place.run(std::slice::from_ref(&meta), false).is_empty());
        std::fs::write(meta.cwd.join("a"), "work").unwrap();
        git::commit_all(&meta.cwd, "work").unwrap();
        assert!(place.run(&[], false).is_empty());
        place
            .tidy
            .session_deleted(meta.worktree.as_ref().unwrap(), &[&meta])
            .unwrap();
        assert!(place.run(&[], false).is_empty());
        place
            .tidy
            .session_deleted(meta.worktree.as_ref().unwrap(), &[])
            .unwrap();
        assert_eq!(place.run(&[], false).len(), 1);
        assert!(!meta.cwd.exists() && place.tidy.trees().is_empty());
        assert!(command(&place.origin, &["rev-parse", "--verify", "pairbench/gone"]).is_ok());
    }
}
