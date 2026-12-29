use crate::moving::Move;
use crate::sources::About;
use crate::tidy::Rules;
use anyhow::{Context as _, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use debil_core::store::{SessionMeta, Turn};
use debil_core::{git, pull};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub const PART: u64 = 256 * 1024;
const MAX_DIFF: usize = 1_000_000;
const MAX_FILES: usize = 20_000;
pub(crate) const MAX_UPLOAD: u64 = 1 << 30;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Span {
    All,
    Unseen,
    Turn(String),
    Commit(String),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mention {
    Terminal,
    /// Without a number the one of the branch.
    Pull(Option<u64>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Query {
    Folders(PathBuf),
    Clone {
        address: String,
        into: PathBuf,
    },
    /// What an agent offers, by its id.
    Models(String),
    Trees,
    /// Without the files that are not committed it only takes a clean one.
    Tidy {
        path: PathBuf,
        #[serde(default)]
        files: bool,
    },
    DropProject(PathBuf),
    Rules(Option<Rules>),
    Project(PathBuf),
    Trust(PathBuf, bool),
    Terminals(String),
    History(String),
    /// What `@terminal` and `@pr` in a message stand for, as text for the agent.
    Mention {
        session: String,
        what: Mention,
    },
    Talks(PathBuf),
    About {
        project: PathBuf,
        what: About,
    },
    Pulls {
        project: PathBuf,
        what: Of,
    },
    Flows,
    WriteFlow {
        project: PathBuf,
        file: String,
        text: Option<String>,
    },
    StartFlow {
        project: PathBuf,
        file: String,
    },
    AnswerFlow {
        run: String,
        /// Which question it is for, so that two people do not answer the one after it as well.
        #[serde(default)]
        step: Option<usize>,
        yes: bool,
    },
    ResumeFlow {
        run: String,
        skip: bool,
    },
    StopFlow(String),
    /// Somebody has looked at why it failed.
    SeenFlow(String),
    Hook {
        code: String,
        body: String,
    },
    Move(Move),
    Watch {
        session: String,
        on: Option<bool>,
    },
    Later {
        session: String,
        what: Option<(u64, String)>,
    },
    Of {
        session: String,
        /// One of the other folders of the session.
        #[serde(default)]
        dir: Option<PathBuf>,
        what: Of,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Of {
    Changes {
        span: Span,
        spaces: bool,
    },
    Commits,
    Files,
    Size(PathBuf),
    Read {
        path: PathBuf,
        from: u64,
    },
    Keep {
        name: String,
        from: u64,
        data: String,
    },
    Commit(String),
    Push,
    /// How many files are not committed.
    Dirty,
    Pull,
    CreatePull(pull::New),
    MergePull {
        number: u64,
        how: String,
        commit: String,
    },
    ChangePull {
        number: u64,
        what: String,
    },
    PullLog(pull::Check),
    PullDiff(u64),
    Pulls,
    PullOf(u64),
    Submit {
        pull: Box<pull::Pull>,
        review: pull::Review,
    },
    Reply {
        pull: Box<pull::Pull>,
        thread: pull::Thread,
        text: String,
        resolve: bool,
    },
}

pub fn run(dir: &Path, args: &[&str]) -> Result<String> {
    let mut git = Command::new("git");
    git::guard(&mut git, dir, false)?;
    let done = git.current_dir(dir).args(args).output()?;
    ensure!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&done.stdout).into_owned())
}

pub fn folders(dir: &Path) -> Result<Value> {
    let dir = match dir.strip_prefix("~") {
        Ok(rest) if rest.as_os_str().is_empty() => debil_core::config::home(),
        Ok(rest) => debil_core::config::home().join(rest),
        Err(_) => dir.to_owned(),
    };
    ensure!(dir.is_dir(), "There is no such folder.");
    let entries = std::fs::read_dir(&dir).with_context(|| dir.display().to_string())?;
    let mut found: Vec<(String, bool)> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
        .filter(|(name, _)| !name.starts_with('.'))
        .map(|(name, path)| (name, path.join(".git").exists()))
        .collect();
    found.sort_by_key(|(name, _)| name.to_lowercase());
    Ok(json!({ "dir": dir, "git": dir.join(".git").exists(), "folders": found }))
}

pub fn is_android(dir: &Path) -> bool {
    let kinds = ["*AndroidManifest.xml", "pubspec.yaml"];
    let args = [&["ls-files", "--"], &kinds[..]].concat();
    run(dir, &args).is_ok_and(|found| !found.is_empty())
}

pub fn clone(address: &str, into: &Path) -> Result<Value> {
    ensure!(!address.starts_with('-'), "This is not an address.");
    Ok(json!(git::clone(address, into)?))
}

fn within(meta: &SessionMeta, own: &Path, path: &Path) -> Result<PathBuf> {
    let full = meta.cwd.join(path);
    let full = full
        .canonicalize()
        .with_context(|| full.display().to_string())?;
    let mut folders = meta.folders();
    folders.push(own.join("files"));
    let inside = folders
        .iter()
        .filter_map(|dir| dir.canonicalize().ok())
        .any(|dir| full.starts_with(dir));
    ensure!(
        inside,
        "{} is not in a folder of this session.",
        path.display()
    );
    Ok(full)
}

/// The session as if this folder were its own.
pub fn seen_from(meta: &SessionMeta, dir: &Path) -> Result<SessionMeta> {
    let mut meta = meta.clone();
    if meta.cwd == dir {
        return Ok(meta);
    }
    let extra = meta.extra.iter_mut().find(|extra| extra.dir == dir);
    let extra = extra.context("This folder is not of this session.")?;
    std::mem::swap(&mut meta.cwd, &mut extra.dir);
    std::mem::swap(&mut meta.base, &mut extra.base);
    std::mem::swap(&mut meta.head, &mut extra.head);
    std::mem::swap(&mut meta.seen, &mut extra.seen);
    std::mem::swap(&mut meta.snapshots, &mut extra.snapshots);
    std::mem::swap(&mut meta.turns, &mut extra.turns);
    Ok(meta)
}

fn turn(meta: &SessionMeta, item: &str) -> Result<(String, Option<String>)> {
    let before = meta
        .snapshots
        .get(item)
        .context("The files before this message are not known.")?;
    let turns = &meta.turns.list;
    let known = |turn: &&Turn| turn.item.as_deref() == Some(item);
    let at = (turns.iter().position(|turn| known(&turn)))
        .or_else(|| {
            let same = |turn: &Turn| turn.before.as_ref() == Some(before);
            turns.iter().rposition(same)
        })
        .context("What this turn changed is not known.")?;
    Ok((before.clone(), turns[at].after.clone()))
}

fn changes(meta: &SessionMeta, span: &Span, spaces: bool) -> Result<Value> {
    let dir = &meta.cwd;
    let now = |base: Option<&str>| {
        let look = git::look(dir, base, MAX_DIFF, spaces)?;
        Ok(json!({ "text": look.text, "generated": look.generated, "tree": look.tree }))
    };
    let between = |from: &str, to: &str| {
        let mut args = vec![
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--submodule=short",
            "-M",
            from,
            to,
        ];
        if !spaces {
            args.insert(1, "-w");
        }
        Ok(json!({ "text": run(dir, &args)?, "generated": [], "tree": null }))
    };
    match span {
        Span::All => now(meta.base.as_deref()),
        Span::Unseen => now(meta.unseen_base(dir).as_deref()),
        Span::Turn(item) => match turn(meta, item)? {
            (before, Some(after)) => between(&before, &after),
            (before, None) => now(Some(&before)),
        },
        Span::Commit(hash) => {
            ensure!(
                hash.chars().all(|c| c.is_ascii_hexdigit()),
                "This is not a commit."
            );
            let parent = format!("{hash}^");
            let empty = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
            let first = run(dir, &["rev-parse", "--verify", "-q", &parent]).is_err();
            between(if first { empty } else { &parent }, hash)
        }
    }
}

fn commits(meta: &SessionMeta) -> Result<Value> {
    let Some(head) = &meta.head else {
        return Ok(json!([]));
    };
    let range = format!("{head}..HEAD");
    let log = run(
        &meta.cwd,
        &["log", "-200", "--format=%h%x09%ct%x09%s", &range],
    )?;
    let commit = |line: &str| {
        let mut parts = line.splitn(3, '\t');
        let (hash, time) = (parts.next()?, parts.next()?.parse::<u64>().ok()?);
        Some(json!({ "hash": hash, "time": time, "subject": parts.next()? }))
    };
    Ok(log.lines().filter_map(commit).collect())
}

fn files(meta: &SessionMeta) -> Result<Value> {
    if git::root(&meta.cwd).is_none() {
        let entries = std::fs::read_dir(&meta.cwd)?.flatten();
        let names = entries.filter(|e| e.path().is_file());
        return Ok(names
            .filter_map(|e| e.file_name().into_string().ok())
            .collect());
    }
    let list = run(
        &meta.cwd,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )?;
    let mut names: Vec<&str> = list.split('\0').filter(|name| !name.is_empty()).collect();
    names.sort_unstable();
    names.dedup();
    names.truncate(MAX_FILES);
    Ok(json!(names))
}

pub(crate) fn read(path: &Path, from: u64) -> Result<Value> {
    let mut file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    file.seek(SeekFrom::Start(from))?;
    let mut part = Vec::new();
    file.take(PART).read_to_end(&mut part)?;
    Ok(json!({ "size": size, "data": STANDARD.encode(part) }))
}

pub fn file_name(name: &str) -> Result<&OsStr> {
    let mut parts = Path::new(name).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(own)), None) if own == name => Ok(own),
        _ => bail!("This is not the name of a file."),
    }
}

fn keep(own: &Path, name: &str, from: u64, data: &str) -> Result<Value> {
    let name = file_name(name)?;
    let data = STANDARD.decode(data)?;
    ensure!(
        from + data.len() as u64 <= MAX_UPLOAD,
        "This file is too large."
    );
    let dir = own.join("files");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(name);
    let mut options = std::fs::OpenOptions::new();
    let mut file = options
        .create(true)
        .write(true)
        .truncate(from == 0)
        .open(&path)?;
    ensure!(
        file.metadata()?.len() >= from,
        "A part of the file is missing."
    );
    file.seek(SeekFrom::Start(from))?;
    file.write_all(&data)?;
    Ok(json!(path))
}

pub fn pull(dir: &Path, number: Option<u64>) -> Result<String> {
    let found = match number {
        Some(number) => pull::numbered(dir, number)?,
        None => pull::find(dir)?,
    };
    let found = found.context("There is no such pull request.")?;
    let mut text = format!(
        "Pull request #{} “{}” ({:?}, {} into {}): {}\n\n{}\n",
        found.number, found.title, found.state, found.head, found.base, found.url, found.body
    );
    for check in &found.checks {
        text += &format!("- check {}: {:?}\n", check.name, check.outcome);
    }
    for remark in found.remarks.iter().filter(|remark| !remark.resolved) {
        let place = remark.place.as_ref().map(|(file, line)| match line {
            Some(line) => format!(" on {file}:{line}"),
            None => format!(" on {file}"),
        });
        text += &format!(
            "\n{}{}:\n{}\n",
            remark.author,
            place.unwrap_or_default(),
            remark.text
        );
    }
    Ok(text)
}

pub fn present(meta: &SessionMeta) -> Result<()> {
    ensure!(
        meta.worktree.is_none() || meta.cwd.exists(),
        "The worktree was tidied away. It comes back with the next message."
    );
    Ok(())
}

pub fn of(meta: &SessionMeta, own: &Path, what: Of) -> Result<Value> {
    let dir = &meta.cwd;
    if !matches!(what, Of::Keep { .. } | Of::Read { .. } | Of::Size(_)) {
        present(meta)?;
    }
    match what {
        Of::Changes { span, spaces } => changes(meta, &span, spaces),
        Of::Commits => commits(meta),
        Of::Files => files(meta),
        Of::Size(path) => {
            let path = within(meta, own, &path)?;
            let about = path.metadata()?;
            ensure!(about.is_file(), "{} is not a file.", path.display());
            Ok(json!({ "path": path, "size": about.len() }))
        }
        Of::Read { path, from } => read(&within(meta, own, &path)?, from),
        Of::Keep { name, from, data } => keep(own, &name, from, &data),
        Of::Commit(message) => Ok(json!(git::commit_all(dir, &message)?)),
        Of::Push => Ok(json!(git::push_on(dir)?)),
        Of::Dirty => Ok(json!(git::dirty_files(dir).unwrap_or(0))),
        Of::Pull => {
            let remote = !git::remotes(dir).is_empty();
            let found = if remote { pull::find(dir)? } else { None };
            Ok(json!({
                "remote": remote,
                "branch": git::branch(dir),
                "base": found.as_ref().map(|pull| pull.base.clone()).or_else(|| pull::default_branch(dir)),
                "dirty": git::dirty_files(dir).unwrap_or(0),
                "pull": found,
            }))
        }
        Of::CreatePull(new) => {
            pull::create(dir, &new)?;
            Ok(json!(pull::find(dir)?))
        }
        Of::MergePull {
            number,
            how,
            commit,
        } => Ok(json!(pull::merge(dir, number, &how, &commit)?)),
        Of::ChangePull { number, what } => Ok(json!(pull::change(dir, number, &what)?)),
        Of::PullLog(check) => Ok(json!(pull::log_of(dir, &check)?)),
        Of::PullDiff(number) => Ok(json!(pull::diff(dir, number)?)),
        Of::Pulls => Ok(json!(pull::open(dir)?)),
        Of::PullOf(number) => Ok(json!(pull::numbered(dir, number)?)),
        Of::Submit { pull, review } => Ok(json!(pull::submit(dir, &pull, &review)?)),
        Of::Reply {
            pull,
            thread,
            text,
            resolve,
        } => {
            if !text.trim().is_empty() {
                pull::reply(dir, &pull, &thread, &text)?;
            }
            if resolve {
                pull::resolve(dir, &pull, &thread, true)?;
            }
            Ok(Value::Null)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> (tempfile::TempDir, SessionMeta) {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("work");
        std::fs::create_dir(&cwd).unwrap();
        run(&cwd, &["init", "-q", "-b", "main"]).unwrap();
        run(&cwd, &["config", "user.email", "t@example.com"]).unwrap();
        run(&cwd, &["config", "user.name", "t"]).unwrap();
        std::fs::write(cwd.join("a.txt"), "one\n").unwrap();
        run(&cwd, &["add", "."]).unwrap();
        run(&cwd, &["commit", "-qm", "first"]).unwrap();
        let base = run(&cwd, &["rev-parse", "HEAD"]).unwrap().trim().to_owned();
        let meta = SessionMeta {
            cwd,
            head: Some(base.clone()),
            base: Some(base),
            ..SessionMeta::default()
        };
        (root, meta)
    }

    #[test]
    fn a_repository_cannot_name_a_program_to_run() {
        let (root, meta) = session();
        let mark = root.path().join("ran");
        let program = format!("touch {}; true", mark.display());
        run(&meta.cwd, &["config", "core.fsmonitor", &program]).unwrap();
        assert!(!is_android(&meta.cwd));
        std::fs::write(meta.cwd.join("AndroidManifest.xml"), "").unwrap();
        run(&meta.cwd, &["add", "."]).unwrap();
        assert!(is_android(&meta.cwd));
        std::fs::write(meta.cwd.join(".gitattributes"), "*.txt diff=own\n").unwrap();
        run(&meta.cwd, &["config", "diff.own.textconv", &program]).unwrap();
        std::fs::write(meta.cwd.join("a.txt"), "two\n").unwrap();
        run(&meta.cwd, &["add", "."]).unwrap();
        run(&meta.cwd, &["commit", "-qm", "second"]).unwrap();
        let head = run(&meta.cwd, &["rev-parse", "HEAD"]).unwrap();
        let span = Span::Commit(head.trim().into());
        assert!(changes(&meta, &span, false).is_ok());
        assert!(!mark.exists());
    }

    #[test]
    fn changes_of_everything_and_of_a_commit() {
        let (root, meta) = session();
        std::fs::write(meta.cwd.join("a.txt"), "two\n").unwrap();
        of(&meta, root.path(), Of::Commit("second".into())).unwrap();
        std::fs::write(meta.cwd.join("new.txt"), "new\n").unwrap();
        let text = |span| {
            let what = Of::Changes { span, spaces: true };
            of(&meta, root.path(), what).unwrap()["text"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let all = text(Span::All);
        assert!(all.contains("+two") && all.contains("+new"));
        let log = of(&meta, root.path(), Of::Commits).unwrap();
        assert_eq!(log[0]["subject"], "second");
        let one = text(Span::Commit(log[0]["hash"].as_str().unwrap().into()));
        assert!(one.contains("+two") && !one.contains("+new"));
        let bad = Of::Changes {
            span: Span::Commit("--output=x".into()),
            spaces: true,
        };
        assert!(of(&meta, root.path(), bad).is_err());
    }

    #[test]
    fn another_folder_of_the_session() {
        let ((_one, meta), (root, other)) = (session(), session());
        std::fs::write(other.cwd.join("a.txt"), "other\n").unwrap();
        let mut both = meta.clone();
        both.extra.push(debil_core::store::Extra {
            dir: other.cwd.clone(),
            base: other.base.clone(),
            ..Default::default()
        });
        let what = || Of::Changes {
            span: Span::All,
            spaces: true,
        };
        let there = seen_from(&both, &other.cwd).unwrap();
        let text = of(&there, root.path(), what()).unwrap()["text"].to_string();
        assert!(text.contains("+other"));
        let here = seen_from(&both, &both.cwd).unwrap();
        assert_eq!(of(&here, root.path(), what()).unwrap()["text"], "");
        assert!(seen_from(&both, root.path()).is_err());
    }

    #[test]
    fn files_come_and_go_in_parts_but_only_within_the_session() {
        let (root, meta) = session();
        let own = root.path().join("own");
        std::fs::write(root.path().join("secret"), "x").unwrap();
        std::os::unix::fs::symlink(root.path().join("secret"), meta.cwd.join("link")).unwrap();
        for path in ["../secret", "link"] {
            let what = Of::Read {
                path: path.into(),
                from: 0,
            };
            assert!(of(&meta, &own, what).is_err(), "{path}");
        }
        let part = |from, data: &str| Of::Keep {
            name: "b.txt".into(),
            from,
            data: STANDARD.encode(data),
        };
        of(&meta, &own, part(0, "ab")).unwrap();
        let path = of(&meta, &own, part(2, "cd")).unwrap();
        let path = PathBuf::from(path.as_str().unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "abcd");
        let read = of(&meta, &own, Of::Read { path, from: 1 }).unwrap();
        assert_eq!(read["data"], STANDARD.encode("bcd"));
        assert!(of(&meta, &own, part(9, "x")).is_err());
        let up = Of::Keep {
            name: "../up".into(),
            from: 0,
            data: String::new(),
        };
        assert!(of(&meta, &own, up).is_err());
    }
}
