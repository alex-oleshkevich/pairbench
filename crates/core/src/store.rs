//! Everything on disk. One folder per session:
//! `meta.json` (replaced atomically), `events.jsonl` (append-only), `context.json`.

use crate::event::{Event, Item, Mode, Prompt, TurnEnd, Usage};
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    replace(path, &serde_json::to_vec_pretty(value)?)
}

/// Writes a file in one step. A link stays a link, and who may read the file stays the same.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    if crate::host::of(path).is_some() {
        return crate::host::write(path, bytes);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let path = &path.canonicalize().unwrap_or_else(|_| path.into());
    let temp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
    let write = || {
        let mut file = std::fs::File::create(&temp)?;
        if let Ok(old) = path.metadata() {
            file.set_permissions(old.permissions())?;
        }
        file.write_all(bytes)?;
        std::fs::rename(&temp, path)
    };
    write()
        .inspect_err(|_| drop(std::fs::remove_file(&temp)))
        .with_context(|| format!("could not write {}", path.display()))
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = crate::host::read(path).ok()?;
    match serde_json::from_slice(&bytes) {
        Ok(value) => Some(value),
        Err(error) => {
            log::error!("{}: {error}", path.display());
            None
        }
    }
}

/// Where a file that could not be read is kept.
pub fn broken(path: &Path) -> PathBuf {
    path.with_extension("json.broken")
}

/// Like [`read_json`], for what is written back later: a file that cannot be read is copied
/// first, because someone may still want to repair it.
pub fn read_or_keep<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let value = read_json(path);
    if value.is_none() && path.exists() {
        let _ = std::fs::copy(path, broken(path));
    }
    value
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Space {
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
    /// Agent preselected for new sessions here.
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub collapsed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorktreeInfo {
    pub path: PathBuf,
    pub branch: Option<String>,
    /// The repository folder it came from.
    pub origin: PathBuf,
}

/// Who does the work when it is not one model alone.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Team {
    #[default]
    Single,
    /// A strong model leads and hands routine work to a cheaper one.
    Fusion { lead: String, sidekick: String },
    /// A model is picked for every message by how hard it is.
    Adaptive,
}

/// How a model works. What is not set is up to the agent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tuning {
    pub effort: Option<String>,
    pub fast: bool,
}

/// A folder a session works in next to its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Extra {
    pub dir: PathBuf,
    /// These mean what the fields of the same name in [`SessionMeta`] mean, for this folder.
    pub base: Option<String>,
    pub head: Option<String>,
    pub seen: Option<String>,
    pub snapshots: BTreeMap<String, String>,
    pub turns: Turns,
}

/// When the agent was at work in a folder. What changed in between was done by others.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Turns {
    pub list: Vec<Turn>,
    /// How many there were, and how the files were, when everything was marked as seen.
    pub seen: Option<(usize, String)>,
}

/// The files before and after, as git trees, if they are known.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Turn {
    pub before: Option<String>,
    pub after: Option<String>,
    /// The message it began with.
    pub item: Option<String>,
}

/// Pairs of trees, from one to the other or until now.
pub type Spans = Vec<(String, Option<String>)>;

impl Turns {
    /// The files before and after everything the agent did since `base`, the last time until
    /// now if it is still at work. `None` if that is not known for each turn.
    fn own(&self, base: Option<&String>) -> Option<Spans> {
        let skip = match &self.seen {
            Some((count, tree)) if base == Some(tree) => *count,
            _ => 0,
        };
        let turns = self.list.get(skip..)?;
        if self.list.is_empty() || base.is_none() {
            return None;
        }
        let last = turns.len().saturating_sub(1);
        (turns.iter().enumerate())
            .map(|(n, turn)| match &turn.after {
                None if n < last => None,
                after => Some((turn.before.clone()?, after.clone())),
            })
            .collect()
    }

    /// The files before and after everything others did since `base`, the last time until now.
    fn others(&self, base: Option<String>) -> Spans {
        let (skip, mut from) = match &self.seen {
            Some((count, tree)) if base.as_ref() == Some(tree) => (*count, base),
            _ => (0, base),
        };
        let mut others = Vec::new();
        if self.list.is_empty() {
            return others;
        }
        for turn in self.list.iter().skip(skip) {
            if let (Some(from), Some(to)) = (from.take(), &turn.before) {
                others.push((from, Some(to.clone())));
            }
            from = turn.after.clone();
        }
        others.extend(from.map(|from| (from, None)));
        others
    }
}

/// How the files were when a person gave that moment a name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Checkpoint {
    pub name: String,
    pub time: u64,
    /// A git tree for each folder.
    pub trees: Vec<(PathBuf, String)>,
}

/// Several sessions work on the same task until a person keeps one of them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Arena {
    /// The same for all sessions that compete.
    pub id: String,
    /// Tells the sessions apart while the agents are not named.
    pub seat: u8,
    /// Do not say which agent and model it is before one is kept.
    pub blind: bool,
    /// Messages go to all of them.
    pub together: bool,
}

impl Arena {
    /// "Agent A", "Agent B" and so on.
    pub fn seat_name(&self) -> String {
        format!("Agent {}", (b'A' + self.seat % 26) as char)
    }
}

/// For the numbers below an answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastTurn {
    /// What the session had used when the turn began.
    pub before: Usage,
    pub seconds: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionMeta {
    pub id: String,
    pub title: String,
    /// Named by a person, so the agent's own titles are ignored.
    pub renamed: bool,
    pub space: Option<String>,
    pub agent: String,
    pub cwd: PathBuf,
    pub extra: Vec<Extra>,
    pub worktree: Option<WorktreeInfo>,
    /// The files when the session began; Changes compares against them.
    pub base: Option<String>,
    /// The commit that was checked out when the session began.
    pub head: Option<String>,
    pub model: Option<String>,
    pub mode: Mode,
    pub agent_mode: Option<String>,
    pub agent_options: BTreeMap<String, String>,
    pub provider_session: Option<String>,
    /// The next start continues `provider_session` as a new conversation.
    pub fork: bool,
    pub duplicated_from: Option<String>,
    /// The session this one was started from, to show it below.
    pub parent: Option<String>,
    /// Shown inside `parent` as its side chat.
    pub side: bool,
    /// A folder in the sidebar.
    pub folder: Option<String>,
    /// Git tree of the workspace when a person last looked at the changes.
    pub seen: Option<String>,
    /// Git tree before each message, by item id, for going back.
    pub snapshots: BTreeMap<String, String>,
    pub checkpoints: Vec<Checkpoint>,
    pub turns: Turns,
    /// The latest plan, saved as a Markdown file.
    pub plan_file: Option<PathBuf>,
    /// The model, team and mode to go back to when a quick review is done.
    pub review_from: Option<(Option<String>, Team, Mode)>,
    /// The pull request of its branch, as it was last seen.
    pub pull: Option<crate::pull::Badge>,
    /// Keep going until this holds.
    pub goal: Option<String>,
    /// Models that work together in this session.
    pub team: Team,
    /// For the model that is chosen, or the one that leads.
    pub tuning: Tuning,
    pub arena: Option<Arena>,
    pub created: u64,
    pub updated: u64,
    pub unread: bool,
    pub archived: bool,
    pub queue: Vec<Prompt>,
    /// What waited for an answer when this was saved.
    pub open: Vec<crate::event::Request>,
    pub queue_paused: bool,
    /// The first of its queue waits until fewer sessions work.
    pub held: bool,
    pub usage: Usage,
    /// Work stops once the session has cost this many dollars.
    pub limit: Option<f64>,
    /// The last turn was stopped for that.
    pub limit_hit: bool,
    pub last_turn: Option<LastTurn>,
    /// Set while a turn runs, so a crash is noticed on the next start.
    /// What the agent has to know before its first message, for a session that begins beside another.
    pub about: Option<String>,
    /// The last thing the agent said, in short.
    pub preview: Option<String>,
    pub in_turn: bool,
    pub last_end: Option<TurnEnd>,
    pub past: BTreeMap<String, crate::session::Past>,
    pub switch: Option<crate::session::Switch>,
    pub handoff: Option<usize>,
}

impl SessionMeta {
    /// Every folder the session works in, its own first.
    pub fn folders(&self) -> Vec<PathBuf> {
        let extra = self.extra.iter().map(|e| e.dir.clone());
        std::iter::once(self.cwd.clone()).chain(extra).collect()
    }

    fn extra(&self, dir: &Path) -> Option<&Extra> {
        self.extra.iter().find(|e| e.dir == dir)
    }

    /// The commit one of the folders was at when the session began.
    pub fn base_of(&self, dir: &Path) -> Option<String> {
        match self.extra(dir) {
            Some(extra) => extra.base.clone(),
            None => self.base.clone(),
        }
    }

    pub fn seen_of(&self, dir: &Path) -> Option<String> {
        match self.extra(dir) {
            Some(extra) => extra.seen.clone(),
            None => self.seen.clone(),
        }
    }

    /// What changes in a folder are compared with to find those nobody looked at.
    pub fn unseen_base(&self, dir: &Path) -> Option<String> {
        self.seen_of(dir).or_else(|| self.base_of(dir))
    }

    /// What others changed in a folder while the agent was not at work, since one of the
    /// trees that changes are compared with.
    pub fn others(&self, dir: &Path, base: Option<String>) -> Spans {
        match self.extra(dir) {
            Some(extra) => extra.turns.others(base),
            None => self.turns.others(base),
        }
    }

    /// When the agent itself was at work in a folder since one of these trees.
    pub fn own(&self, dir: &Path, base: Option<&String>) -> Option<Spans> {
        match self.extra(dir) {
            Some(extra) => extra.turns.own(base),
            None => self.turns.own(base),
        }
    }

    /// The turns in a folder, and whether some may have been before they were noted.
    fn turns_mut(&mut self, dir: &Path) -> (&mut Turns, bool) {
        match self.extra.iter_mut().find(|e| e.dir == dir) {
            Some(extra) => (&mut extra.turns, !extra.snapshots.is_empty()),
            None => (&mut self.turns, !self.snapshots.is_empty()),
        }
    }

    pub fn begin_turn(&mut self) {
        for dir in self.folders() {
            let (turns, older) = self.turns_mut(&dir);
            if turns.list.is_empty() && older {
                turns.list.push(Turn::default());
            }
            turns.list.push(Turn::default());
        }
    }

    /// The files of a folder after the last turn.
    pub fn end_turn(&mut self, dir: &Path, tree: String) {
        if let Some(turn) = self.turns_mut(dir).0.list.last_mut() {
            turn.after = Some(tree);
        }
    }

    /// Everything in a folder counts as looked at.
    pub fn seen_all(&mut self, dir: &Path, tree: String) {
        let turns = self.turns_mut(dir).0;
        turns.seen = Some((turns.list.len(), tree.clone()));
        self.set_seen(dir, tree);
    }

    /// The worktree is gone, so the session goes on in the original folder. The trees were
    /// of the worktree: going back to them there would undo what others did.
    pub fn leave_worktree(&mut self, base: Option<String>) {
        for checkpoint in &mut self.checkpoints {
            checkpoint.trees.retain(|(dir, _)| *dir != self.cwd);
        }
        self.checkpoints.retain(|c| !c.trees.is_empty());
        if let Some(tree) = self.worktree.take() {
            self.cwd = tree.origin;
        }
        self.base = base;
        self.head = None;
        self.seen = None;
        self.snapshots.clear();
        self.turns = Turns::default();
    }

    pub fn set_seen(&mut self, dir: &Path, tree: String) {
        match self.extra.iter_mut().find(|e| e.dir == dir) {
            Some(extra) => extra.seen = Some(tree),
            None => self.seen = Some(tree),
        }
    }

    pub fn add_snapshot(&mut self, dir: &Path, item: &str, tree: String) {
        if let Some(turn) = self.turns_mut(dir).0.list.last_mut() {
            turn.before = Some(tree.clone());
            turn.item = Some(item.into());
        }
        let map = match self.extra.iter_mut().find(|e| e.dir == dir) {
            Some(extra) => &mut extra.snapshots,
            None => &mut self.snapshots,
        };
        map.insert(item.into(), tree);
    }

    /// How every folder was before a message was sent.
    pub fn before(&self, item: &str) -> Vec<(PathBuf, Option<String>)> {
        let extra = self.extra.iter().map(|e| (&e.dir, &e.snapshots));
        std::iter::once((&self.cwd, &self.snapshots))
            .chain(extra)
            .filter_map(|(dir, map)| Some((dir.clone(), Some(map.get(item)?.clone()))))
            .collect()
    }

    /// The folder the person picked, also when the agent works in a worktree of it.
    pub fn project(&self) -> &Path {
        self.worktree
            .as_ref()
            .map_or(&self.cwd, |tree| &tree.origin)
    }
}

impl Default for SessionMeta {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            title: String::new(),
            renamed: false,
            space: None,
            agent: String::new(),
            cwd: PathBuf::new(),
            extra: vec![],
            worktree: None,
            base: None,
            head: None,
            model: None,
            mode: Mode::default(),
            agent_mode: None,
            agent_options: BTreeMap::new(),
            provider_session: None,
            fork: false,
            duplicated_from: None,
            parent: None,
            side: false,
            folder: None,
            seen: None,
            snapshots: BTreeMap::new(),
            checkpoints: vec![],
            turns: Turns::default(),
            plan_file: None,
            review_from: None,
            pull: None,
            goal: None,
            team: Team::default(),
            tuning: Tuning::default(),
            arena: None,
            created: now(),
            updated: now(),
            unread: false,
            archived: false,
            queue: vec![],
            open: vec![],
            queue_paused: false,
            held: false,
            usage: Usage::default(),
            limit: None,
            limit_hit: false,
            last_turn: None,
            about: None,
            preview: None,
            in_turn: false,
            last_end: None,
            past: BTreeMap::new(),
            switch: None,
            handoff: None,
        }
    }
}

pub struct Store {
    pub root: PathBuf,
    _lock: std::fs::File,
}

pub fn session_dir(root: &Path, id: &str) -> PathBuf {
    root.join("sessions").join(id)
}

pub fn project_dir(root: &Path, project: &Path) -> PathBuf {
    use sha2::{Digest as _, Sha256};
    let name = project.file_name().unwrap_or_default().to_string_lossy();
    let dir = |hash: u32| root.join("projects").join(format!("{name}-{hash:08x}"));
    let hash = Sha256::digest(project.as_os_str().as_encoded_bytes());
    let new = dir(u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]));
    let old = dir(old_hash(project));
    if !new.exists() && old.exists() {
        return old;
    }
    new
}

/// Older versions named the folders with this, which may differ in another build of the app.
fn old_hash(project: &Path) -> u32 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hash = std::hash::DefaultHasher::new();
    project.hash(&mut hash);
    hash.finish() as u32
}

impl Store {
    /// Fails if another running app uses the same folder.
    pub fn open(root: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(root.join("sessions"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Transcripts can hold anything the agent read.
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
        }
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join("lock"))?;
        lock.try_lock()
            .map_err(|_| anyhow::anyhow!("Pairbench is already running with {}", root.display()))?;
        Ok(Self { root, _lock: lock })
    }

    pub fn session_dir(&self, id: &str) -> PathBuf {
        session_dir(&self.root, id)
    }

    pub fn history_file(&self, id: &str) -> PathBuf {
        self.session_dir(id).join("history.md")
    }

    pub fn context_file(&self, id: &str) -> PathBuf {
        self.session_dir(id).join("context.json")
    }

    /// Where our own agent keeps notes about a project.
    pub fn memory_file(&self, project: &Path) -> PathBuf {
        self.project_dir(project).join("memory.md")
    }

    /// Things about a project that are not in the project itself.
    pub fn project_dir(&self, project: &Path) -> PathBuf {
        project_dir(&self.root, project)
    }

    pub fn plans_dir(&self) -> PathBuf {
        self.root.join("plans")
    }

    /// Folders whose hooks and MCP servers may run.
    pub fn trusted(&self) -> Vec<PathBuf> {
        read_or_keep(&self.root.join("trusted.json")).unwrap_or_default()
    }

    pub fn is_trusted(&self, project: &Path) -> bool {
        // A folder may have been picked through a link.
        let real = |dir: &Path| crate::host::canonicalize(dir).unwrap_or_else(|_| dir.into());
        let list = self.trusted();
        list.iter().any(|dir| dir == project)
            || (!list.is_empty() && crate::host::of(project).is_none())
                && list.iter().any(|dir| real(dir) == real(project))
    }

    pub fn set_trusted(&self, project: &Path, trusted: bool) -> Result<()> {
        let mut list = self.trusted();
        let real = |dir: &Path| crate::host::canonicalize(dir).unwrap_or_else(|_| dir.into());
        let own = real(project);
        list.retain(|dir| dir != project && (crate::host::of(dir).is_some() || real(dir) != own));
        if trusted {
            list.push(project.into());
        }
        write_json(&self.root.join("trusted.json"), &list)
    }

    pub fn worktrees_dir(&self) -> PathBuf {
        self.root.join("worktrees")
    }

    pub fn spaces(&self) -> Vec<Space> {
        read_or_keep(&self.root.join("spaces.json")).unwrap_or_default()
    }

    pub fn save_spaces(&self, spaces: &[Space]) -> Result<()> {
        write_json(&self.root.join("spaces.json"), &spaces)
    }

    /// All sessions, newest first. A folder that cannot be read is skipped and left on disk.
    pub fn sessions(&self) -> Vec<SessionMeta> {
        let dirs = std::fs::read_dir(self.root.join("sessions"))
            .into_iter()
            .flatten()
            .flatten();
        let mut list: Vec<SessionMeta> = dirs
            .filter_map(|d| read_json(&d.path().join("meta.json")))
            .collect();
        list.sort_by_key(|m| std::cmp::Reverse(m.updated));
        list
    }

    /// Folders of sessions that are not among those which could be read.
    pub fn unreadable(&self, known: &[SessionMeta]) -> Vec<PathBuf> {
        let dirs = std::fs::read_dir(self.root.join("sessions"))
            .into_iter()
            .flatten()
            .flatten();
        let known: std::collections::HashSet<_> =
            known.iter().map(|m| self.session_dir(&m.id)).collect();
        dirs.map(|d| d.path())
            .filter(|dir| dir.join("meta.json").exists() && !known.contains(dir))
            .collect()
    }

    pub fn save_meta(&self, meta: &SessionMeta) -> Result<()> {
        write_json(&self.session_dir(&meta.id).join("meta.json"), meta)
    }

    pub fn append(&self, id: &str, events: &[Event]) -> Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let dir = self.session_dir(id);
        std::fs::create_dir_all(&dir)?;
        let mut text = String::new();
        for event in events {
            text.push_str(&serde_json::to_string(event)?);
            text.push('\n');
        }
        let path = dir.join("events.jsonl");
        // A crash can leave half a line behind. Start on a fresh one so only that line is lost.
        let last = std::fs::File::open(&path).and_then(|mut file| {
            use std::io::{Read as _, Seek as _, SeekFrom};
            file.seek(SeekFrom::End(-1))?;
            let mut last = [0];
            file.read_exact(&mut last)?;
            Ok(last[0])
        });
        if last.is_ok_and(|last| last != b'\n') {
            text.insert(0, '\n');
        }
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
            .write_all(text.as_bytes())?;
        Ok(())
    }

    /// The saved events, skipping lines that do not parse.
    pub fn events(&self, id: &str) -> Vec<Event> {
        let text = std::fs::read(self.session_dir(id).join("events.jsonl")).unwrap_or_default();
        text.split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .filter_map(|line| {
                serde_json::from_slice(line)
                    .map_err(|e| log::warn!("skipped a transcript line: {e}"))
                    .ok()
            })
            .collect()
    }

    pub fn copy_transcript(&self, from: &str, to: &str, items: &[Item]) -> Result<()> {
        self.append(
            to,
            &items.iter().cloned().map(Event::Item).collect::<Vec<_>>(),
        )?;
        for name in ["context.json", "sidekick.json"] {
            let context = self.session_dir(from).join(name);
            if context.exists() {
                std::fs::copy(context, self.session_dir(to).join(name))?;
            }
        }
        copy_agents(&self.session_dir(from), &self.session_dir(to))
    }
}

/// What subagents know, but not the copies of the project they work in.
pub fn copy_agents(from: &Path, to: &Path) -> Result<()> {
    for entry in std::fs::read_dir(from.join("agents")).into_iter().flatten() {
        let path = entry?.path();
        let Some(name) = path.file_name().filter(|_| path.is_file()) else {
            continue;
        };
        let mut known: serde_json::Value = read_json(&path).unwrap_or_default();
        known["fork"] = serde_json::Value::Null;
        std::fs::create_dir_all(to.join("agents"))?;
        write_json(&to.join("agents").join(name), &known)?;
    }
    Ok(())
}

/// Work of subagents that is nowhere else is kept. Tells where.
pub fn delete_session(dir: &Path) -> Result<Vec<String>> {
    let entries = std::fs::read_dir(dir.join("agents")).into_iter().flatten().flatten();
    let paths: Vec<PathBuf> = entries.map(|entry| entry.path()).collect();
    let known: Vec<serde_json::Value> =
        paths.iter().filter(|path| path.is_file()).filter_map(|path| read_json(path)).collect();
    let mut saved = Vec::new();
    for copy in paths.iter().filter(|path| path.is_dir()) {
        let own = |known: &&serde_json::Value| known["fork"]["root"].as_str().map(Path::new) == Some(copy);
        let base = known.iter().find(own).and_then(|known| known["fork"]["base"].as_str());
        match crate::git::rescue(copy, base) {
            Ok(branch) => saved.extend(branch.map(|name| format!("the branch {name}"))),
            // No branch can hold it, so the folder itself stays.
            Err(error) => {
                log::warn!("{} is kept: {error:#}", copy.display());
                let name = copy.file_name().unwrap_or_default();
                let place = dir.join("../../kept").join(name);
                let kept = std::fs::create_dir_all(place.parent().unwrap_or(dir))
                    .and_then(|_| std::fs::rename(copy, &place));
                kept.with_context(|| format!("the work of a subagent in {} could not be saved", copy.display()))?;
                saved.push(place.canonicalize().unwrap_or(place).display().to_string());
                continue;
            }
        }
        // Only so that git does not list it any more.
        let gone = crate::git::Fork { root: copy.clone(), ..Default::default() };
        let _ = crate::git::drop_fork(copy, &gone);
    }
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Body;

    #[test]
    fn knows_when_others_changed_something() {
        let dir = Path::new("/p");
        let tree = |name: &str| Some(name.to_owned());
        let mut meta = SessionMeta {
            cwd: dir.into(),
            base: tree("base"),
            ..SessionMeta::default()
        };
        assert_eq!(meta.others(dir, tree("base")), []);
        for n in 1..4 {
            meta.begin_turn();
            // The second one was not noted.
            if n != 2 {
                meta.add_snapshot(dir, &n.to_string(), format!("before {n}"));
            }
            meta.end_turn(dir, format!("after {n}"));
        }
        let others = |meta: &SessionMeta, base: &str| -> Vec<String> {
            let list = meta.others(dir, tree(base)).into_iter();
            list.map(|(from, to)| format!("{from} - {}", to.unwrap_or("now".into())))
                .collect()
        };
        assert_eq!(
            others(&meta, "base"),
            ["base - before 1", "after 2 - before 3", "after 3 - now"]
        );
        // For the second one it is not known what the agent did.
        assert_eq!(meta.own(dir, tree("base").as_ref()), None);
        meta.seen_all(dir, "seen".into());
        assert_eq!(meta.unseen_base(dir), tree("seen"));
        assert_eq!(meta.own(dir, tree("seen").as_ref()), Some(vec![]));
        let mut later = meta.clone();
        later.begin_turn();
        later.add_snapshot(dir, "4", "before 4".into());
        let own = |end: Option<String>| Some(vec![("before 4".to_owned(), end)]);
        assert_eq!(later.own(dir, tree("seen").as_ref()), own(None));
        later.end_turn(dir, "after 4".into());
        assert_eq!(later.own(dir, tree("seen").as_ref()), own(tree("after 4")));
        assert_eq!(others(&meta, "seen"), ["seen - now"]);
        meta.worktree = Some(WorktreeInfo {
            path: dir.into(),
            branch: None,
            origin: "/origin".into(),
        });
        let checkpoint = |dirs: &[&str]| Checkpoint {
            trees: dirs.iter().map(|d| (d.into(), "tree".into())).collect(),
            ..Checkpoint::default()
        };
        meta.checkpoints = vec![checkpoint(&["/p"]), checkpoint(&["/p", "/other"])];
        meta.leave_worktree(tree("new"));
        // Those of the worktree would undo what others did in the original folder.
        assert_eq!(meta.checkpoints, [checkpoint(&["/other"])]);
        assert_eq!(
            (meta.cwd.as_path(), meta.unseen_base(Path::new("/origin"))),
            (Path::new("/origin"), tree("new"))
        );
        assert!(meta.before("1").is_empty() && meta.others(dir, tree("new")).is_empty());
        // An older version did not note anything, so nobody knows who did what before.
        meta.snapshots.insert("0".into(), "old".into());
        meta.begin_turn();
        meta.end_turn(Path::new("/origin"), "after".into());
        assert_eq!(others(&meta, "new"), ["after - now"]);
    }

    #[test]
    fn survives_a_torn_line_and_refuses_a_second_instance() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("d")).unwrap();
        assert!(Store::open(dir.path().join("d")).is_err());
        let item = |id: &str| Event::item(id, Body::User("héllo".into()));
        store.append("s", &[item("1")]).unwrap();
        let path = store.session_dir("s").join("events.jsonl");
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(b"{\"type\":\"item\",\"id\":\"2\",\"ki")
            .unwrap();
        store.append("s", &[item("3")]).unwrap();
        assert_eq!(store.events("s"), vec![item("1"), item("3")]);
    }

    #[test]
    fn a_list_that_cannot_be_read_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().into()).unwrap();
        for name in ["spaces.json", "trusted.json"] {
            std::fs::write(dir.path().join(name), "[{").unwrap();
        }
        store.save_spaces(&store.spaces()).unwrap();
        store.set_trusted(Path::new("/x"), true).unwrap();
        for name in ["spaces.json", "trusted.json"] {
            let kept = std::fs::read_to_string(broken(&dir.path().join(name))).unwrap();
            assert_eq!(kept, "[{", "{name} can still be repaired");
        }
    }

    #[test]
    fn the_folder_of_a_project_has_a_lasting_name() {
        let dir = tempfile::tempdir().unwrap();
        let project = Path::new("/home/someone/app");
        let new = project_dir(dir.path(), project);
        assert!(new.ends_with("projects/app-bd8453fe"), "{}", new.display());
        let old = format!("projects/app-{:08x}", old_hash(project));
        std::fs::create_dir_all(dir.path().join(&old)).unwrap();
        assert!(project_dir(dir.path(), project).ends_with(old));
    }

    #[test]
    fn meta_round_trips_and_unknown_fields_are_fine() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().into()).unwrap();
        let meta = SessionMeta {
            title: "t".into(),
            last_end: Some(TurnEnd::Failed("x".into())),
            ..Default::default()
        };
        store.save_meta(&meta).unwrap();
        assert_eq!(store.sessions(), vec![meta.clone()]);
        let path = store.session_dir(&meta.id).join("meta.json");
        std::fs::write(
            &path,
            format!(r#"{{"id":"{}","title":"t","future":1}}"#, meta.id),
        )
        .unwrap();
        assert_eq!(store.sessions()[0].title, "t");
        assert!(store.unreadable(&store.sessions()).is_empty());
        std::fs::write(&path, "{").unwrap();
        let lost = store.unreadable(&store.sessions());
        assert_eq!(lost, [store.session_dir(&meta.id)]);
        assert!(delete_session(&store.session_dir(&meta.id)).unwrap().is_empty());
        assert!(store.sessions().is_empty());
    }

    #[test]
    fn the_work_of_a_subagent_outlives_the_session() {
        let project = crate::git::tests::repo();
        let project = project.path();
        std::fs::write(project.join("a"), "1").unwrap();
        crate::git::commit_all(project, "first").unwrap();
        let session = tempfile::tempdir().unwrap();
        let session = session.path().join("sessions/s");
        let agents = session.join("agents");
        let fork = |name: &str| crate::git::fork(project, &agents.join(name)).unwrap();
        let (idle, busy) = (fork("copy-idle"), fork("copy-busy"));
        write_json(&agents.join("agent-1.json"), &serde_json::json!({ "fork": busy })).unwrap();
        std::fs::write(busy.dir.join("new"), "work").unwrap();
        assert!(idle.dir.exists());
        let saved = delete_session(&session).unwrap();
        assert!(!session.exists() && saved.len() == 1, "{saved:?}");
        let show = std::process::Command::new("git")
            .current_dir(project)
            .args(["show", &format!("{}:new", saved[0].trim_start_matches("the branch "))])
            .output()
            .unwrap();
        assert_eq!(show.stdout, b"work");

        // The project was moved, so git cannot open the copy.
        let copy = agents.join("copy-lost");
        std::fs::create_dir_all(&copy).unwrap();
        std::fs::write(copy.join(".git"), "gitdir: /nowhere").unwrap();
        std::fs::write(copy.join("new"), "work").unwrap();
        let saved = delete_session(&session).unwrap();
        assert!(!session.exists() && saved.len() == 1, "{saved:?}");
        assert_eq!(std::fs::read(Path::new(&saved[0]).join("new")).unwrap(), b"work");
    }
}
