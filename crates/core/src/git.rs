//! The few git operations the app needs, through the `git` command. All blocking.

use crate::diff::Part;
use crate::host;
use crate::undo::{self, Put, Safe, Undo};
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// What git gets instead of a program that the configuration of a repository names. `None` if
/// the setting starts nothing.
fn instead(key: &str, value: &str) -> Option<&'static str> {
    let (section, rest) = key.split_once('.')?;
    let name = rest.rsplit('.').next().unwrap_or(rest);
    Some(match (section, name) {
        ("core", "sshcommand") => "ssh",
        ("core", "gitproxy") => "none",
        ("core", "editor") | ("sequence", "editor") | ("gpg", "defaultkeycommand") => "true",
        ("core", "askpass") => "",
        ("gpg", "program") if rest.starts_with("ssh.") => "ssh-keygen",
        ("gpg", "program") if rest.starts_with("x509.") => "gpgsm",
        ("gpg", "program") => "gpg",
        // What `git lfs install --local` writes. Without it whole files would be committed.
        ("filter", "clean" | "smudge" | "process")
            if ["clean", "smudge", "filter-process"].iter().any(|verb| {
                let known = format!("git-lfs {verb}");
                let rest = value.strip_prefix(&known).unwrap_or("?");
                ["", " -- %f", " --skip", " --skip -- %f"].contains(&rest)
            }) =>
        {
            return None;
        }
        ("filter", "clean" | "smudge" | "process") => "",
        ("filter", "required") => "false",
        ("lfs", "path" | "clean" | "smudge") => "",
        // The one git uses by itself.
        ("merge", "driver") => "git merge-file --marker-size=%L %A %O %B",
        ("remote", "uploadpack") => "git-upload-pack",
        ("remote", "receivepack") => "git-receive-pack",
        ("remote", "vcs") => "none",
        ("gc", "recentobjectshook") => "true",
        ("credential", "helper") => "",
        _ => return None,
    })
}

/// Keeps git, also when another program starts it, from running what the configuration of the
/// repository names: whoever may write there could run anything that way. The person's own
/// configuration still counts. Gives the settings that were left out.
pub fn guard(command: &mut Command, dir: &Path, hooks: bool) -> Result<Vec<String>> {
    let list = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["config", "--show-scope", "-z", "--list"])
        .env("LC_ALL", "C")
        .output()?;
    if !list.status.success() {
        bail!(
            "git config: {}",
            String::from_utf8_lossy(&list.stderr).trim()
        );
    }
    let list = String::from_utf8_lossy(&list.stdout);
    let mut words = list.split('\0');
    let (mut own, mut foreign) = (Vec::new(), Vec::new());
    while let (Some(scope), Some(entry)) = (words.next(), words.next()) {
        let (key, value) = entry.split_once('\n').unwrap_or((entry, "true"));
        match scope {
            "local" | "worktree" => foreign.push((key, value)),
            _ => own.push((key, value)),
        }
    }
    let of_own = |key: &str| own.iter().rev().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let ext = of_own("protocol.ext.allow").unwrap_or("never");
    let mut set = vec![("core.fsmonitor", "false"), ("protocol.ext.allow", ext)];
    if !hooks {
        set.push(("core.hooksPath", "/dev/null"));
    }
    let mut left_out = Vec::new();
    for (key, value) in &foreign {
        let Some(other) = instead(key, value) else {
            continue;
        };
        if key.ends_with(".helper") {
            // An empty one clears the list, and then come those of the person.
            set.push(("credential.helper", ""));
            let helpers =
                |(key, _): &&(&str, &str)| instead(key, "") == Some("") && key.ends_with(".helper");
            set.extend(own.iter().filter(helpers).copied());
        } else {
            set.push((key, of_own(key).unwrap_or(other)));
        }
        if !left_out.iter().any(|k| k == key) && !key.ends_with(".required") {
            left_out.push(key.to_string());
        }
    }
    let before = std::env::var("GIT_CONFIG_COUNT").ok();
    let before: usize = before.and_then(|n| n.parse().ok()).unwrap_or(0);
    for (n, (key, value)) in set.iter().enumerate() {
        let n = before + n;
        command.env(format!("GIT_CONFIG_KEY_{n}"), key);
        command.env(format!("GIT_CONFIG_VALUE_{n}"), value);
    }
    command.env("GIT_CONFIG_COUNT", (before + set.len()).to_string());
    Ok(left_out)
}

/// The settings in a configuration file that make git run a program, also those that only the
/// person's own git would follow.
pub fn programs_in(config: &[u8]) -> Vec<(String, String)> {
    use std::io::Write as _;
    let list = || -> Result<Vec<u8>> {
        let mut child = Command::new("git")
            .args(["config", "--file", "-", "--no-includes", "-z", "--list"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        child.stdin.take().context("no stdin")?.write_all(config)?;
        Ok(child.wait_with_output()?.stdout)
    };
    let list = list().unwrap_or_default();
    let list = String::from_utf8_lossy(&list);
    let entries = list.split('\0').filter(|entry| !entry.is_empty());
    let entries = entries.map(|entry| entry.split_once('\n').unwrap_or((entry, "true")));
    let runs = |key: &str, value: &str| {
        let (section, name) = key.split_once('.').unwrap_or((key, ""));
        instead(key, value).is_some()
            || matches!(section, "include" | "includeif" | "pager" | "protocol")
            || section == "alias" && value.trim_start().starts_with('!')
            || matches!(key, "core.fsmonitor" | "core.hookspath" | "core.pager")
            || matches!(
                section,
                "diff" | "difftool" | "mergetool" | "interactive" | "browser" | "man"
            ) && [
                "command",
                "external",
                "textconv",
                "cmd",
                "path",
                "difffilter",
            ]
            .contains(&name.rsplit('.').next().unwrap_or(name))
    };
    let entries = entries.filter(|(key, value)| runs(key, value));
    entries.map(|(k, v)| (k.into(), v.into())).collect()
}

/// Says that something may have failed because a setting was left out.
pub fn left_out(keys: &[String]) -> String {
    match keys.is_empty() {
        true => String::new(),
        false => format!(
            "\nNot used, because it runs a program that this repository names: {}. If you trust it, \
             put it into your own ~/.gitconfig.",
            keys.join(", ")
        ),
    }
}

/// A git command in a folder. Hooks run only for what the person does: a commit or a push.
fn command(dir: &Path, args: &[&str], env: &[(&str, &Path)]) -> Result<(Command, Vec<String>)> {
    let mut args = args.to_vec();
    let first = args.first().copied().unwrap_or_default();
    let hooks = first == "push" || first == "commit" && !args.contains(&"--no-verify");
    // Programs that show differences would run here too.
    let shows = |arg: &&str| ["diff", "show", "log"].contains(arg);
    if let Some(at) = args.iter().position(shows) {
        args.splice(at + 1..at + 1, ["--no-ext-diff", "--no-textconv"]);
    }
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C");
    let left_out = guard(&mut cmd, dir, hooks)?;
    for (key, value) in env {
        cmd.env(key, value);
    }
    Ok((cmd, left_out))
}

fn output(args: &[&str], output: Output) -> Result<Vec<u8>> {
    if !output.status.success() {
        // What git was asked to do, without its options.
        let mut words = args
            .iter()
            .skip_while(|a| a.starts_with('-') || a.contains('='));
        bail!(
            "git {}: {}",
            words.next().unwrap_or(&""),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

fn git_env(dir: &Path, args: &[&str], env: &[(&str, &Path)]) -> Result<String> {
    let (mut cmd, ignored) = command(dir, args, env)?;
    let bytes = output(args, cmd.output()?).map_err(|e| anyhow!("{e:#}{}", left_out(&ignored)))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Runs git with something to read. What it says is given even if it fails, since some
/// commands answer with their exit code.
fn git_with(dir: &Path, args: &[&str], env: &[(&str, &Path)], input: &[u8]) -> Result<Output> {
    let mut child = command(dir, args, env)?
        .0
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().context("no input")?;
    let input = input.to_owned();
    // Written beside the reading, or both sides could wait for each other.
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let done = child.wait_with_output()?;
    let _ = writer.join();
    Ok(done)
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(git_env(dir, args, &[])?.trim_end().to_owned())
}

pub fn root(dir: &Path) -> Option<PathBuf> {
    if let Some(host) = host::of(dir) {
        return (host
            .call::<Option<PathBuf>>("git.root", (dir,))
            .unwrap_or_default())
        .map(|p| host.join(p));
    }
    git(dir, &["rev-parse", "--show-toplevel"])
        .ok()
        .map(PathBuf::from)
}

/// Where the repository of a folder keeps its commits, also for a worktree.
pub fn store(dir: &Path) -> Option<PathBuf> {
    if let Some(host) = host::of(dir) {
        return (host
            .call::<Option<PathBuf>>("git.store", (dir,))
            .unwrap_or_default())
        .map(|p| host.join(p));
    }
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    git(dir, &args).ok().map(PathBuf::from)
}

pub fn head(dir: &Path) -> Option<String> {
    if let Some(host) = host::of(dir) {
        return host.call("git.head", (dir,)).unwrap_or_default();
    }
    git(dir, &["rev-parse", "--verify", "-q", "HEAD"]).ok()
}

pub fn branch(dir: &Path) -> Option<String> {
    if let Some(host) = host::of(dir) {
        return host.call("git.branch", (dir,)).unwrap_or_default();
    }
    git(dir, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok()
        .filter(|b| !b.is_empty())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: Option<String>,
}

impl Worktree {
    fn on(self, host: &host::Host) -> Self {
        Self {
            path: host.join(self.path),
            ..self
        }
    }
}

/// Linked worktrees of the repository, without the main one.
pub fn worktrees(dir: &Path) -> Result<Vec<Worktree>> {
    Ok(checkouts(dir)?.into_iter().skip(1).collect())
}

/// All folders the repository is checked out in, the main one first. The copies that
/// subagents work in for a while are left out.
pub fn checkouts(dir: &Path) -> Result<Vec<Worktree>> {
    if let Some(host) = host::of(dir) {
        return Ok((host.call::<Vec<Worktree>>("git.checkouts", (dir,))?)
            .into_iter()
            .map(|t| t.on(&host))
            .collect());
    }
    let text = git(dir, &["worktree", "list", "--porcelain"])?;
    Ok(text
        .split("\n\n")
        .filter(|block| !block.lines().any(|l| l.starts_with("prunable")))
        .filter_map(|block| {
            let path = block.lines().find_map(|l| l.strip_prefix("worktree "))?;
            let copy = |path: &Path| {
                let name = path.file_name()?.to_str()?;
                Some(name.starts_with("copy-") && path.parent()?.ends_with("agents"))
            };
            if copy(Path::new(path)) == Some(true) {
                return None;
            }
            let branch = block
                .lines()
                .find_map(|l| l.strip_prefix("branch refs/heads/"));
            Some(Worktree {
                path: path.into(),
                branch: branch.map(Into::into),
            })
        })
        .collect())
}

/// Creates `<parent>/<repo>-<name>` on a new branch `debil/<name>` from HEAD.
pub fn create_worktree(repo: &Path, parent: &Path, name: &str) -> Result<Worktree> {
    if let Some(host) = host::of(repo) {
        return Ok(host
            .call::<Worktree>("git.create_worktree", (repo, name))?
            .on(&host));
    }
    let root = need_root(repo)?;
    if head(&root).is_none() {
        bail!("the repository has no commits yet, so a worktree cannot be created");
    }
    let repo_name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    let path = parent.join(&repo_name).join(format!("{repo_name}-{name}"));
    std::fs::create_dir_all(path.parent().unwrap())?;
    let branch = format!("pairbench/{name}");
    git(
        &root,
        &["worktree", "add", "-b", &branch, &path.to_string_lossy()],
    )?;
    Ok(Worktree {
        path,
        branch: Some(branch),
    })
}

/// Everything that differs from `base` (HEAD when `None`), including untracked files.
/// Works on a scratch index, so the user's staging area is untouched.
pub fn changes(dir: &Path, base: Option<&str>) -> Result<String> {
    if let Some(host) = host::of(dir) {
        return host.call("git.changes", (dir, base));
    }
    let root = need_root(dir)?;
    diff(&everything(&root)?, base, "-U3")
}

/// The changes as they are shown to a person, and the files they were read from.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Look {
    pub root: PathBuf,
    pub text: String,
    /// All files at that moment, as a tree. It is not kept from being cleaned up by git.
    pub tree: String,
    /// Files that a program made, as `.gitattributes` says.
    #[serde(default)]
    pub generated: Vec<String>,
}

/// The same with all unchanged lines of the changed files, unless that is more than `max`.
/// Without `spaces`, lines that differ only in white space count as unchanged.
pub fn look(dir: &Path, base: Option<&str>, max: usize, spaces: bool) -> Result<Look> {
    if let Some(host) = host::of(dir) {
        let look: Look = host.call("git.look", (dir, base, max, spaces))?;
        return Ok(Look {
            root: host.join(look.root),
            ..look
        });
    }
    let root = need_root(dir)?;
    let index = everything(&root)?;
    seen(&index, base, max, spaces)
}

fn seen(index: &Index, base: Option<&str>, max: usize, spaces: bool) -> Result<Look> {
    let how = |context: &'static str| match spaces {
        true => vec![context],
        false => vec![context, "-w", "--ignore-blank-lines"],
    };
    let mut text = diff_as(index, base, &how("-U1000000"))?;
    if text.len() > max {
        text = diff_as(index, base, &how("-U3"))?;
    }
    Ok(Look {
        generated: generated(&index.root, &text),
        tree: index.git(&["write-tree"])?.trim().to_owned(),
        root: index.root.clone(),
        text,
    })
}

/// The files of a diff that a program made. Nothing depends on it, so errors are left out.
fn generated(root: &Path, text: &str) -> Vec<String> {
    let files = crate::diff::split_files(text);
    let mut args = vec!["check-attr", "-z", "linguist-generated", "gitlab-generated", "--"];
    // A command line cannot have any length.
    args.extend(files.iter().take(1000).map(|(path, _)| path.as_str()));
    let said = match files.is_empty() {
        true => String::new(),
        false => git(root, &args).unwrap_or_default(),
    };
    let fields: Vec<&str> = said.split('\0').collect();
    let set = fields.as_chunks::<3>().0.iter().filter(|three| matches!(three[2], "set" | "true"));
    set.map(|three| three[0].to_owned()).collect()
}

/// Leaves only the files in a diff that changed while the agent was at work. Without its turns,
/// or if they cannot be read any more, all of them stay.
pub fn only_own(dir: &Path, text: String, turns: Option<&[(String, Option<String>)]>) -> String {
    let (Some(turns), false) = (turns, text.is_empty()) else {
        return text;
    };
    let Ok(own) = changed_in(dir, turns) else {
        return text;
    };
    // Git puts names with signs of their own in quotes.
    let stays = |path: &str| own.contains(path) || path.contains('\\');
    (crate::diff::split_files(&text).into_iter())
        .filter(|(path, _)| stays(path))
        .map(|(_, text)| text)
        .collect()
}

/// The names of all files that differ between these pairs of trees.
pub fn changed_in(dir: &Path, turns: &[(String, Option<String>)]) -> Result<BTreeSet<String>> {
    if let Some(host) = host::of(dir) {
        return host.call("git.changed_in", (dir, turns));
    }
    let root = need_root(dir)?;
    let names = ["diff-tree", "-r", "--name-only", "--no-renames", "-z"];
    let mut all = BTreeSet::new();
    for (before, after) in turns {
        let found = match after {
            Some(after) if after == before => continue,
            Some(after) => git(&root, &[&names[..], &[before, after]].concat())?,
            None => {
                let now = everything(&root)?;
                let tree = now.git(&["write-tree"])?;
                git(&root, &[&names[..], &[before, tree.trim()]].concat())?
            }
        };
        all.extend(
            found
                .split('\0')
                .filter(|n| !n.is_empty())
                .map(str::to_owned),
        );
    }
    Ok(all)
}

/// Whatever people set for their own diffs, these are read by a program.
const PLAIN: [&str; 10] = [
    "-c",
    "core.quotepath=off",
    "-c",
    "diff.noprefix=false",
    "-c",
    "diff.mnemonicPrefix=false",
    "-c",
    "diff.suppressBlankEmpty=false",
    "-c",
    "diff.orderFile=/dev/null",
];
const AS_PATCH: [&str; 5] = [
    "--no-color",
    "--no-ext-diff",
    "--submodule=short",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

/// The tree of what is staged.
fn staged_tree(root: &Path) -> Result<String> {
    // Of a copy: the real one may be locked by another git.
    let tree = Index::copy(root)?.git(&["write-tree"]);
    let tree = tree.context("There are conflicts to solve first. Then run git add for them")?;
    Ok(tree.trim().to_owned())
}

/// What is staged, as a tree that files can be put back to.
pub fn index_tree(dir: &Path) -> Result<String> {
    if let Some(host) = host::of(dir) {
        return host.call("git.index_tree", (dir,));
    }
    staged_tree(&need_root(dir)?)
}

/// What is staged, or what is not. `tree` is that of the files or of the index.
pub fn look_staging(dir: &Path, staged: bool, max: usize, spaces: bool) -> Result<Look> {
    if let Some(host) = host::of(dir) {
        let look: Look = host.call("git.look_staging", (dir, staged, max, spaces))?;
        return Ok(Look {
            root: host.join(look.root),
            ..look
        });
    }
    let root = need_root(dir)?;
    let tree = staged_tree(&root)?;
    let (index, base) = match staged {
        true => (Index::of(&root, &tree)?, None),
        false => (everything(&root)?, Some(tree.as_str())),
    };
    seen(&index, base, max, spaces)
}

/// Files with something staged, and whether that is all that changed in them.
pub fn staged(dir: &Path) -> Result<Vec<(String, bool)>> {
    if let Some(host) = host::of(dir) {
        return host.call("git.staged", (dir,));
    }
    let root = need_root(dir)?;
    let names = |args: &[&str]| -> Result<BTreeSet<String>> {
        let args = [&["diff", "--name-only", "--no-renames", "-z"], args].concat();
        let names = git(&root, &args)?;
        let names = names.split('\0').filter(|n| !n.is_empty());
        Ok(names.map(String::from).collect())
    };
    let base = head(&root).unwrap_or_else(|| EMPTY_TREE.into());
    let staged = names(&["--cached", &base])?;
    let more = match staged.is_empty() {
        true => BTreeSet::new(),
        false => names(&[])?,
    };
    let whole = |path: String| {
        let whole = !more.contains(&path);
        (path, whole)
    };
    Ok(staged.into_iter().map(whole).collect())
}

/// Puts files into the index as they are now, or takes their changes out of it.
pub fn stage(dir: &Path, paths: &[String], on: bool) -> Result<()> {
    if let Some(host) = host::of(dir) {
        return host.call("git.stage", (dir, paths, on));
    }
    let root = need_root(dir)?;
    if paths.is_empty() {
        return Ok(());
    }
    let run = |args: &[&str], paths: &[&str]| {
        let from = ["--pathspec-from-file=-", "--pathspec-file-nul"];
        let args = [&["--literal-pathspecs"], args, &from].concat();
        let list = paths.join("\0");
        output(&args, git_with(&root, &args, &[], list.as_bytes())?).map(drop)
    };
    let all: Vec<&str> = paths.iter().map(String::as_str).collect();
    match (on, head(&root)) {
        (true, _) => {
            // Git refuses the whole list for a path that is nowhere.
            let known = git(&root, &["ls-files", "-z"])?;
            let known: BTreeSet<&str> = known.split('\0').collect();
            let there = |path: &&str| {
                known.contains(path) || std::fs::symlink_metadata(root.join(path)).is_ok()
            };
            let there: Vec<&str> = all.into_iter().filter(there).collect();
            match there.is_empty() {
                true => Ok(()),
                false => run(&["add", "-A"], &there),
            }
        }
        (false, Some(_)) => run(&["reset", "-q"], &all),
        (false, None) => run(&["rm", "--cached", "-r", "-q", "--ignore-unmatch"], &all),
    }
}

/// Puts one part of a change into the index, or takes it out.
pub fn stage_part(dir: &Path, part: &Part, on: bool) -> Result<()> {
    if let Some(host) = host::of(dir) {
        return host.call("git.stage_part", (dir, part, on));
    }
    let root = need_root(dir)?;
    let patch = match (on, &part.take) {
        (false, _) => &part.undo,
        (true, Some(take)) => take,
        (true, None) => bail!("A renamed file can only be staged as a whole"),
    };
    with_patch(patch, |file| {
        let mut args = vec!["apply", "--cached", "--whitespace=nowarn"];
        if !on {
            args.push("-R");
        }
        args.push(file);
        git(&root, &args).map(drop).map_err(|error| {
            match patch.contains(char::REPLACEMENT_CHARACTER) {
                true => anyhow::anyhow!("This file is not UTF-8, so it can only be staged as a whole"),
                false => error.context("The file has changed since. Read the changes again"),
            }
        })
    })
}

/// Commits what is staged and nothing else.
pub fn commit_staged(dir: &Path, message: &str) -> Result<String> {
    if let Some(host) = host::of(dir) {
        return host.call("git.commit_staged", (dir, message));
    }
    let root = need_root(dir)?;
    staged_tree(&root)?;
    if staged(&root)?.is_empty() {
        bail!("Nothing is staged");
    }
    git(&root, &["commit", "-m", message])?;
    git(&root, &["rev-parse", "--short", "HEAD"])
}

fn diff(index: &Index, base: Option<&str>, context: &str) -> Result<String> {
    diff_as(index, base, &[context])
}

fn diff_as(index: &Index, base: Option<&str>, how: &[&str]) -> Result<String> {
    let base = match base {
        Some(base) => base.to_owned(),
        None => head(&index.root).unwrap_or_else(|| EMPTY_TREE.into()),
    };
    let args = [
        &PLAIN[..],
        &["diff", "--cached"],
        &AS_PATCH,
        &["-M"],
        how,
        &[&base],
    ]
    .concat();
    let text = index.git(&args)?;
    let name = |id: &str| format!("Subproject commit {id}");
    Ok(text
        .replace(
            &name(UNREADABLE),
            "This cannot be read here, so its changes are not shown.",
        )
        .replace(&name(LARGE), "This file is too large to be compared."))
}

fn need_root(dir: &Path) -> Result<PathBuf> {
    root(dir).with_context(|| {
        let shown = dir.display();
        let refused = git(dir, &["rev-parse"]).is_err_and(|e| e.to_string().contains("dubious"));
        match refused {
            true => format!(
                "Git does not trust {shown}, since the folder belongs to another user. If you do, run: git config --global --add safe.directory {shown}"
            ),
            false => format!("{shown} is not a git repository"),
        }
    })
}

/// An index that is only ours, so that the person's staging area is not touched.
struct Index {
    root: PathBuf,
    file: PathBuf,
}

impl Index {
    fn new(root: &Path) -> Self {
        let name = format!("debil-index-{}", uuid::Uuid::new_v4());
        Self {
            root: root.into(),
            file: std::env::temp_dir().join(name),
        }
    }

    fn copy(root: &Path) -> Result<Self> {
        let index = Self::new(root);
        if let Ok(real) = git(
            root,
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        ) {
            // With its time, or git takes a file for unchanged that was written in the same second.
            let time = std::fs::metadata(&real).and_then(|m| m.modified());
            if std::fs::copy(real, &index.file).is_ok()
                && let Ok(time) = time
            {
                let copy = std::fs::File::options().write(true).open(&index.file)?;
                copy.set_modified(time)?;
            }
        }
        Ok(index)
    }

    /// The files of a tree.
    fn of(root: &Path, tree: &str) -> Result<Self> {
        let index = Self::new(root);
        index.git(&["read-tree", tree])?;
        Ok(index)
    }

    fn env(&self) -> [(&str, &Path); 1] {
        [("GIT_INDEX_FILE", &self.file)]
    }

    fn git(&self, args: &[&str]) -> Result<String> {
        git_env(&self.root, args, &self.env())
    }

    /// Puts one entry of a tree in, as `<mode> <id>`, or takes the path out.
    fn set(&self, path: &str, entry: Option<&(String, String)>) -> Result<()> {
        match entry {
            Some((mode, id)) => {
                let entry = format!("{mode},{id},{path}");
                self.git(&["update-index", "--add", "--replace", "--cacheinfo", &entry])
            }
            None => self.git(&["update-index", "--force-remove", "--", path]),
        }
        .map(drop)
    }
}

impl Drop for Index {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

/// Stand in a tree for files that are there but not in it, in the way a submodule does.
const UNREADABLE: &str = "1111111111111111111111111111111111111111";
const LARGE: &str = "2222222222222222222222222222222222222222";
/// New files above this are not copied into the repository.
const MAX_FILE: u64 = 100_000_000;

/// An index with all files as they are now, without the ignored ones.
fn everything(root: &Path) -> Result<Index> {
    // Starting from the real index keeps `git add` from re-hashing unchanged files.
    let index = Index::copy(root)?;
    let new = ["ls-files", "-o", "--exclude-standard", "-z"];
    let size = |path: &&str| std::fs::symlink_metadata(root.join(path)).map_or(0, |m| m.len());
    let untracked = index.git(&new)?;
    let large: Vec<&str> = (untracked.split('\0'))
        .filter(|path| !path.is_empty() && size(path) > MAX_FILE)
        .collect();
    let mark = |path: &str, id: &str| {
        let entry = ("160000".to_owned(), id.to_owned());
        index.set(path.trim_end_matches('/'), Some(&entry))
    };
    let excluded: Vec<String> = (large.iter())
        .map(|path| format!(":(exclude,literal){path}"))
        .collect();
    let mut args = vec!["add", "-A", "--ignore-errors", "--", "."];
    args.extend(excluded.iter().map(String::as_str));
    if let Err(error) = index.git(&args) {
        // One bad file must not hide all others. Anything else is a real failure.
        let left = index.git(&new)? + &index.git(&["diff-files", "--name-only", "-z"])?;
        let left = left
            .split('\0')
            .filter(|p| !p.is_empty() && !large.contains(p));
        let left: Vec<&str> = left.collect();
        let bad = |path: &&str| {
            let full = root.join(path);
            full.is_dir() || !full.is_symlink() && std::fs::File::open(full).is_err()
        };
        if left.is_empty() || !left.iter().all(bad) {
            return Err(error);
        }
        for path in left {
            mark(path, UNREADABLE)?;
        }
    }
    for path in large {
        mark(path, LARGE)?;
    }
    Ok(index)
}

/// All files as they are now, as a tree object. Ignored files are not in it. It is kept for
/// `owner` until `forget`, since git deletes after a while what nothing points at.
pub fn snapshot(dir: &Path, owner: &str) -> Result<String> {
    if let Some(host) = host::of(dir) {
        return host.call("git.snapshot", (dir, owner));
    }
    let root = need_root(dir)?;
    let tree = everything(&root)?.git(&["write-tree"])?.trim().to_owned();
    if let Err(error) = keep(&root, owner, &[&tree]) {
        log::warn!("the snapshot may be cleaned up by git: {error:#}");
    }
    Ok(tree)
}

fn kept(owner: &str) -> String {
    format!("refs/debil/{owner}")
}

/// Puts trees into the one tree that a session's ref points at. A ref to a tree does not
/// show up among the commits in `git log --all`.
pub fn keep(dir: &Path, owner: &str, trees: &[&str]) -> Result<()> {
    if let Some(host) = host::of(dir) {
        return host.call("git.keep", (dir, owner, trees));
    }
    if owner.is_empty() {
        return Ok(());
    }
    let name = kept(owner);
    // Another one may be added at the same time, and then it is read again.
    let mut last = Ok(());
    for _ in 0..20 {
        let before = git(dir, &["rev-parse", "--verify", "-q", &name]).unwrap_or_default();
        let mut list = match before.as_str() {
            "" => String::new(),
            before => git(dir, &["ls-tree", before])?,
        };
        let size = list.len();
        for tree in trees {
            if !list.contains(tree) {
                list += &format!("\n040000 tree {tree}\t{tree}");
            }
        }
        if list.len() == size {
            return Ok(());
        }
        let args = ["mktree"];
        let list = list.trim_start().to_owned() + "\n";
        let all = output(&args, git_with(dir, &args, &[], list.as_bytes())?)?;
        let all = String::from_utf8_lossy(&all).trim().to_owned();
        // An empty old value means that there must be none.
        last = git(dir, &["update-ref", &name, &all, &before]).map(drop);
        if last.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    last
}

/// Keeps for one session what is kept for another one.
pub fn share(dir: &Path, from: &str, to: &str) -> Result<()> {
    if let Some(host) = host::of(dir) {
        return host.call("git.share", (dir, from, to));
    }
    git(dir, &["update-ref", &kept(to), &kept(from)]).map(drop)
}

/// Lets git clean up the snapshots of a session that is gone.
pub fn forget(dir: &Path, owner: &str) -> Result<()> {
    if let Some(host) = host::of(dir) {
        return host.call("git.forget", (dir, owner));
    }
    git(dir, &["update-ref", "-d", &kept(owner)]).map(drop)
}

/// Puts files back to how they are in `tree` (HEAD when `None`): `paths`, relative to the
/// repository, or everything in `dir`. Files the tree does not have are deleted. All of
/// them can be brought back with `undo`. The person's staging area is not touched.
pub fn restore(dir: &Path, tree: Option<&str>, paths: Option<&[String]>) -> Result<Put> {
    if let Some(host) = host::of(dir) {
        return host.call("git.restore", (dir, tree, paths));
    }
    let root = need_root(dir)?;
    let tree = match tree {
        Some(tree) => tree.to_owned(),
        // Going back to nothing would delete the whole project.
        None => head(&root).context("there is no commit to go back to")?,
    };
    let inside = git(dir, &["rev-parse", "--show-prefix"])?;
    put(&everything(&root)?, &tree, |path| match paths {
        Some(paths) => paths.iter().any(|p| p == path),
        None => path.starts_with(&inside),
    })
}

/// Makes files what they are in a tree.
fn put(now: &Index, tree: &str, wanted: impl Fn(&str) -> bool) -> Result<Put> {
    let root = &now.root;
    let args = [
        "diff",
        "--cached",
        "--name-only",
        "--no-renames",
        "-z",
        tree,
    ];
    let changed = now.git(&args)?;
    let then = Index::of(root, tree)?;
    let kept = entries(&then.git(&["ls-files", "-s", "-z"])?);
    let mut changed: Vec<&str> = changed
        .split('\0')
        .filter(|path| !path.is_empty() && wanted(path))
        .collect();
    // First what is new, since it may stand where something else was.
    changed.sort_by_key(|path| kept.contains_key(*path));
    let new = changed.iter().copied().filter(|p| !kept.contains_key(*p));
    let ignored = ignored_in(&then, &new.collect::<Vec<_>>())?;
    let mut safe = Safe::new(root)?;
    for path in changed {
        match kept.get(path) {
            Some((mode, id)) if mode == "160000" => safe.problem(match id.as_str() {
                UNREADABLE | LARGE => format!(
                    "{path} was left as it is: there is no copy of how it was, since it could not be read or was too large"
                ),
                _ => format!("{path} is a repository of its own and was left as it is"),
            }),
            Some(_) => {
                // Git stores some files with other line ends than they have on disk.
                let place = ["--literal-pathspecs", "ls-files", "--eol", "--", path];
                let eol = now.git(&place).unwrap_or_default();
                let crlf = eol.starts_with("i/lf") && eol.contains("w/crlf");
                let ends = format!("core.autocrlf={crlf}");
                let mut args = vec!["checkout-index", "-f", "--", path];
                if crlf {
                    args.splice(0..0, ["-c", &ends]);
                }
                safe.replace(path, |_| then.git(&args).map(drop));
            }
            None if root.join(path).is_dir() && !root.join(path).is_symlink() => {
                safe.problem(format!(
                    "{path} is a repository of its own and was left as it is"
                ));
            }
            // It may have been there all the time, unseen by the snapshot.
            None if ignored.contains(path) => safe.problem(format!(
                "{path} was not deleted: git ignored it before, so it may be older than the change"
            )),
            None => safe.delete(path),
        }
    }
    Ok(safe.done())
}

/// `<mode> <id> <stage>\t<path>` or `<mode> <type> <id>\t<path>`, by path.
fn entries(text: &str) -> HashMap<String, (String, String)> {
    let entry = |line: &str| {
        let (entry, path) = line.split_once('\t')?;
        let mut words = entry.split(' ');
        let (mode, second, third) = (words.next()?, words.next()?, words.next()?);
        let id = if second.len() < 40 { third } else { second };
        Some((path.into(), (mode.into(), id.into())))
    };
    text.split('\0').filter_map(entry).collect()
}

/// Which files the ignore rules in an index cover, whatever the rules on disk are now.
fn ignored_in(index: &Index, paths: &[&str]) -> Result<HashSet<String>> {
    if paths.is_empty() {
        return Ok(HashSet::new());
    }
    let rules = index.git(&["ls-files", "-z", "--", ".gitignore", "**/.gitignore"])?;
    let place = std::env::temp_dir().join(format!("debil-rules-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&place)?;
    let work = (|| {
        let prefix = format!("--prefix={}/", place.display());
        let args = ["checkout-index", "-z", "--stdin", &prefix];
        let done = git_with(&index.root, &args, &index.env(), rules.as_bytes())?;
        output(&args, done)?;
        let folder = git(&index.root, &["rev-parse", "--absolute-git-dir"])?;
        let env = [
            ("GIT_DIR", Path::new(&folder)),
            ("GIT_WORK_TREE", place.as_path()),
        ];
        let args = ["check-ignore", "--no-index", "-z", "--stdin"];
        let done = git_with(&place, &args, &env, paths.join("\0").as_bytes())?;
        // One means that none is ignored.
        match done.status.code() {
            Some(1) => Ok(vec![]),
            _ => output(&args, done),
        }
    })();
    let _ = std::fs::remove_dir_all(&place);
    let found = String::from_utf8_lossy(&work?).into_owned();
    Ok(found.split('\0').map(String::from).collect())
}

/// Takes an agent's changes to `paths` back: they become what they are in `base`, with
/// what others did to them. `others` are the times when the agent was not at work, as trees
/// before and after, the last one until now. Where both changed the same lines, the lines
/// of `base` are taken.
pub fn reject(
    dir: &Path,
    base: Option<&str>,
    others: &[(String, Option<String>)],
    paths: &[String],
) -> Result<Put> {
    if let Some(host) = host::of(dir) {
        return host.call("git.reject", (dir, base, others, paths));
    }
    let root = need_root(dir)?;
    let base = match base {
        Some(base) => base.to_owned(),
        None => head(&root).context("there is no commit to go back to")?,
    };
    let now = everything(&root)?;
    let end = now.git(&["write-tree"])?.trim().to_owned();
    let goal = Index::of(&root, &base)?;
    let mut files = entries(&goal.git(&["ls-files", "-s", "-z"])?);
    for (from, to) in others {
        let to = to.as_deref().unwrap_or(&end);
        if from == to {
            continue;
        }
        let names = git(
            &root,
            &[
                "diff-tree",
                "-r",
                "--no-renames",
                "--name-only",
                "-z",
                from,
                to,
            ],
        )?;
        let names: Vec<&str> = names.split('\0').collect();
        for path in paths.iter().filter(|p| names.contains(&p.as_str())) {
            let old = entry(&root, from, path)?;
            let new = entry(&root, to, path)?;
            let ours = files.get(path).cloned();
            let merged = if ours == old {
                new
            } else if let (Some(ours), Some(old), Some(new)) = (&ours, &old, &new) {
                merge(&root, ours, old, new)?.or(Some(ours.clone()))
            } else {
                ours
            };
            goal.set(path, merged.as_ref())?;
            match merged {
                Some(entry) => files.insert(path.clone(), entry),
                None => files.remove(path),
            };
        }
    }
    let goal = goal.git(&["write-tree"])?.trim().to_owned();
    put(&now, &goal, |path| paths.iter().any(|p| p == path))
}

fn entry(root: &Path, tree: &str, path: &str) -> Result<Option<(String, String)>> {
    let args = ["--literal-pathspecs", "ls-tree", "-z", tree, "--", path];
    Ok(entries(&git_env(root, &args, &[])?).remove(path))
}

/// The difference between two files made in a third one. `None` for what is not text.
fn merge(
    root: &Path,
    ours: &(String, String),
    old: &(String, String),
    new: &(String, String),
) -> Result<Option<(String, String)>> {
    if [ours, old, new]
        .iter()
        .any(|(mode, _)| !mode.starts_with("100"))
    {
        return Ok(None);
    }
    let name =
        |n: usize| std::env::temp_dir().join(format!("debil-merge-{}-{n}", uuid::Uuid::new_v4()));
    let files = [name(0), name(1), name(2)];
    let work = (|| -> Result<Option<String>> {
        for ((_, id), file) in [ours, old, new].iter().zip(&files) {
            let args = ["cat-file", "blob", id];
            std::fs::write(file, output(&args, command(root, &args, &[])?.0.output()?)?)?;
        }
        let [ours, old, new] = files.each_ref().map(|f| f.to_string_lossy());
        let args = ["merge-file", "-p", "--ours", &ours, &old, &new];
        let Ok(text) = output(&args, command(root, &args, &[])?.0.output()?) else {
            return Ok(None);
        };
        let args = ["hash-object", "-w", "--stdin"];
        let id = output(&args, git_with(root, &args, &[], &text)?)?;
        Ok(Some(String::from_utf8_lossy(&id).trim().to_owned()))
    })();
    for file in &files {
        let _ = std::fs::remove_file(file);
    }
    Ok(work?.map(|id| (ours.0.clone(), id)))
}

/// Brings back what `restore`, `reject` or `undo_part` took away. What is there now goes to
/// a safe place as well, so this can be undone in turn.
pub fn undo(dir: &Path, what: &Undo) -> Result<Put> {
    if let Some(host) = host::of(dir) {
        return host.call("git.undo", (dir, what));
    }
    if !what.place.is_dir() {
        bail!("{} is not there any more", what.place.display());
    }
    let mut safe = Safe::new(&need_root(dir)?)?;
    let was = |path: &&String| std::fs::symlink_metadata(what.place.join(path)).is_ok();
    // First what goes, since it may stand where something else was.
    for path in what.paths.iter().filter(|p| !was(p)) {
        safe.delete(path);
    }
    for path in what.paths.iter().filter(was) {
        safe.replace(path, |full| undo::copy_file(&what.place.join(path), full));
    }
    Ok(safe.done())
}

/// Takes one part of a change back in the files, leaving everything else. Fails without
/// touching the file if those lines are not there any more.
pub fn undo_part(dir: &Path, part: &Part) -> Result<Put> {
    if let Some(host) = host::of(dir) {
        return host.call("git.undo_part", (dir, part));
    }
    let root = need_root(dir)?;
    with_patch(&part.undo, |patch| {
        let apply = ["apply", "-R", "--whitespace=nowarn", patch];
        let check = [&apply[..], &["--check"]].concat();
        if let Err(error) = git(&root, &check) {
            // The patch is text, and what is no text was lost in it.
            return Err(match part.undo.contains(char::REPLACEMENT_CHARACTER) {
                true => anyhow::anyhow!(
                    "This file is not UTF-8, so only all of its changes can be rejected at once"
                ),
                false => error.context("The file has changed since. Read the changes again"),
            });
        }
        let names = [&apply[..], &["--numstat", "-z"]].concat();
        let names = git(&root, &names)?;
        let mut safe = Safe::new(&root)?;
        for name in names.split('\0').filter_map(|n| n.splitn(3, '\t').nth(2)) {
            safe.change(name, || git(&root, &apply).map(drop));
        }
        Ok(safe.done())
    })
}

/// The tree (HEAD when `None`) with one part of a change added to it.
pub fn take_part(dir: &Path, tree: Option<&str>, part: &Part) -> Result<String> {
    if let Some(host) = host::of(dir) {
        return host.call("git.take_part", (dir, tree, part));
    }
    let Some(take) = &part.take else {
        bail!("a renamed file can only be taken as a whole")
    };
    with_tree(dir, tree, |index| {
        with_patch(take, |patch| {
            let args = ["apply", "--cached", "--whitespace=nowarn", patch];
            index.git(&args).map(drop)
        })
    })
}

/// The tree with some files as they are in the tree `from`.
pub fn take_files(dir: &Path, tree: Option<&str>, from: &str, paths: &[String]) -> Result<String> {
    if let Some(host) = host::of(dir) {
        return host.call("git.take_files", (dir, tree, from, paths));
    }
    with_tree(dir, tree, |index| {
        for path in paths {
            index.set(path, entry(&index.root, from, path)?.as_ref())?;
        }
        Ok(())
    })
}

/// Which of some files are not any more what they are in a tree.
pub fn differ(dir: &Path, tree: &str, paths: &[String]) -> Result<Vec<String>> {
    if let Some(host) = host::of(dir) {
        return host.call("git.differ", (dir, tree, paths));
    }
    let index = everything(&need_root(dir)?)?;
    let names = index.git(&[
        "diff",
        "--cached",
        "--name-only",
        "--no-renames",
        "-z",
        tree,
    ])?;
    let mut names: Vec<String> = names.split('\0').map(String::from).collect();
    names.retain(|name| paths.contains(name));
    Ok(names)
}

/// Changes a tree through a scratch index and gives the new one.
fn with_tree(
    dir: &Path,
    tree: Option<&str>,
    change: impl FnOnce(&Index) -> Result<()>,
) -> Result<String> {
    let root = need_root(dir)?;
    let tree = match tree {
        Some(tree) => tree.to_owned(),
        None => head(&root).unwrap_or_else(|| EMPTY_TREE.into()),
    };
    let index = Index::of(&root, &tree)?;
    change(&index)?;
    Ok(index.git(&["write-tree"])?.trim().to_owned())
}

fn with_patch<T>(text: &str, run: impl FnOnce(&str) -> Result<T>) -> Result<T> {
    // Bytes that are no UTF-8 were replaced when the diff was read, and would be in the file then.
    ensure!(
        !text.contains('\u{FFFD}'),
        "this part has characters that are not UTF-8, so only the whole file can be taken"
    );
    let file = std::env::temp_dir().join(format!("debil-patch-{}", uuid::Uuid::new_v4()));
    std::fs::write(&file, text)?;
    let result = run(&file.to_string_lossy());
    let _ = std::fs::remove_file(&file);
    result
}

/// Subjects of the latest commits.
pub fn recent_subjects(dir: &Path) -> String {
    if let Some(host) = host::of(dir) {
        return host.call("git.recent_subjects", (dir,)).unwrap_or_default();
    }
    git(dir, &["log", "-8", "--format=%s"]).unwrap_or_default()
}

/// The latest commits with their subjects.
pub fn recent_commits(dir: &Path) -> Vec<(String, String)> {
    if let Some(host) = host::of(dir) {
        return host.call("git.recent_commits", (dir,)).unwrap_or_default();
    }
    let log = git(dir, &["log", "-50", "--format=%h %s"]).unwrap_or_default();
    let lines = log.lines().filter_map(|line| line.split_once(' '));
    lines
        .map(|(id, subject)| (id.into(), subject.into()))
        .collect()
}

/// Files with uncommitted changes, including untracked ones.
pub fn dirty_files(dir: &Path) -> Result<usize> {
    if let Some(host) = host::of(dir) {
        return host.call("git.dirty_files", (dir,));
    }
    // Also where the person told git not to list new files.
    let args = ["status", "--porcelain", "--untracked-files=normal"];
    Ok(git(dir, &args)?.lines().count())
}

/// How a folder was when somebody asked for its touched files.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    head: Option<String>,
    files: Vec<(PathBuf, u8)>,
}

/// Files that are not as they were `before`, or not committed: 1 for a new one, 2 for a changed
/// one, 3 for a deleted one. The other value is for the next time.
pub fn touched(dir: &Path, before: &Seen) -> (Vec<(PathBuf, u8)>, Seen) {
    if let Some(host) = host::of(dir) {
        let far = |files: Vec<(PathBuf, u8)>| {
            let far = files
                .into_iter()
                .map(|(path, kind)| (host.join(path), kind));
            far.collect::<Vec<_>>()
        };
        let answer = host.call::<(Vec<(PathBuf, u8)>, Seen)>("git.touched", (dir, before));
        // Without an answer it is compared once more.
        let Ok((files, now)) = answer else {
            return (vec![], before.clone());
        };
        let files_now = far(now.files);
        return (
            far(files),
            Seen {
                files: files_now,
                ..now
            },
        );
    }
    let Some(root) = root(dir) else {
        return Default::default();
    };
    let args = ["status", "--porcelain", "-z", "-uall", "--no-renames"];
    let text = git(&root, &args).unwrap_or_default();
    let file = |entry: &str| {
        let (sign, path) = entry.split_at_checked(3)?;
        let kind = match sign {
            s if s.contains('D') => 3,
            s if s.contains(['?', 'A']) => 1,
            _ => 2,
        };
        Some((root.join(path), kind))
    };
    let now = Seen {
        head: head(&root),
        files: text.split('\0').filter_map(file).collect(),
    };
    let mut files = now.files.clone();
    let mut add = |path: PathBuf| {
        if !files.iter().any(|(known, _)| *known == path) {
            let kind = if path.exists() { 2 } else { 3 };
            files.push((path, kind));
        }
    };
    // What was committed or put back since, and what a checkout or a pull brought.
    before.files.iter().for_each(|(path, _)| add(path.clone()));
    if let (Some(old), Some(new)) = (&before.head, &now.head)
        && old != new
    {
        let args = ["diff", "--name-only", "-z", "--no-renames", old, new];
        let text = git(&root, &args).unwrap_or_default();
        let names = text.split('\0').filter(|name| !name.is_empty());
        names.for_each(|name| add(root.join(name)));
    }
    (files, now)
}

/// Commits everything on the branch of a worktree that is about to go, hooks aside, so
/// that nothing is lost. Does nothing if there is nothing to commit.
pub fn shelve(dir: &Path, message: &str) -> Result<()> {
    if let Some(host) = host::of(dir) {
        return host.call("git.shelve", (dir, message));
    }
    if dirty_files(dir)? == 0 {
        return Ok(());
    }
    git(dir, &["add", "-A"])?;
    let commit = [
        "commit",
        "-q",
        "--no-verify",
        "--no-gpg-sign",
        "-m",
        message,
    ];
    if git(dir, &["config", "user.email"]).is_ok() {
        return git(dir, &commit).map(drop);
    }
    // Without a name git refuses, and then the work could not be kept.
    let mut args = vec!["-c", "user.name=debil", "-c", "user.email=debil@localhost"];
    args.extend(commit);
    git(dir, &args).map(drop)
}

/// Makes the changes since `base` in one checkout also in another one, all or none. The
/// result is not committed. Gives the number of files.
pub fn bring(from: &Path, base: &str, into: &Path) -> Result<usize> {
    if let Some(host) = host::of(from) {
        return host.call("git.bring", (from, base, into));
    }
    let (Some(from), Some(into)) = (root(from), root(into)) else {
        bail!("both folders have to be git repositories")
    };
    let index = everything(&from)?;
    let names = index.git(&["diff", "--cached", "--name-only", "-z", base])?;
    let count = names.split('\0').filter(|n| !n.is_empty()).count();
    if count == 0 {
        bail!("nothing was changed there");
    }
    // Written by git itself, since not every file is UTF-8.
    let file = std::env::temp_dir().join(format!("debil-patch-{}", uuid::Uuid::new_v4()));
    let output = format!("--output={}", file.display());
    let args = [
        &PLAIN[..],
        &["diff", "--cached", "--binary"],
        &AS_PATCH,
        &[&output, base],
    ]
    .concat();
    let result = index.git(&args).and_then(|_| {
        let patch = file.to_string_lossy();
        git(&into, &["apply", "--whitespace=nowarn", &patch])
            .context("The same lines were changed in both places, so nothing was brought over")
    });
    let _ = std::fs::remove_file(&file);
    result.map(|_| count)
}

/// A copy of a folder as it is now, for an agent that works next to others.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fork {
    /// The whole checkout, and the place in it that stands for the folder.
    pub root: PathBuf,
    pub dir: PathBuf,
    /// The commit it began with. It holds what was not committed then, too.
    pub base: String,
}

/// What came of bringing a copy back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Joined {
    pub files: Vec<String>,
    /// Those where both sides changed the same lines. Both versions are marked in them.
    pub conflicts: Vec<String>,
    pub problems: Vec<String>,
}

/// A commit that no branch knows of.
fn loose_commit(root: &Path, tree: &str, parent: Option<&str>, about: &str) -> Result<String> {
    let mut args = vec!["-c", "user.name=debil", "-c", "user.email=debil@localhost"];
    args.extend(["commit-tree", "--no-gpg-sign", "-m", about, tree]);
    args.extend(parent.into_iter().flat_map(|parent| ["-p", parent]));
    Ok(git(root, &args)?.trim().to_owned())
}

/// Copies the project as it is now, with what is not committed but without what git ignores.
pub fn fork(dir: &Path, place: &Path) -> Result<Fork> {
    let root = need_root(dir)?;
    let tree = everything(&root)?.git(&["write-tree"])?;
    let base = loose_commit(&root, tree.trim(), head(&root).as_deref(), "Before a subagent began")?;
    if let Some(parent) = place.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let path = place.to_string_lossy();
    git(&root, &["worktree", "add", "--detach", &path, &base])?;
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let (dir, root) = (real(dir), real(&root));
    Ok(Fork {
        root: place.to_owned(),
        dir: place.join(dir.strip_prefix(root).unwrap_or(Path::new(""))),
        base,
    })
}

/// Whether anything was changed in a copy.
pub fn is_changed(fork: &Fork) -> Result<bool> {
    let tree = everything(&fork.root)?.git(&["write-tree"])?;
    let base = git(&fork.root, &["rev-parse", &format!("{}^{{tree}}", fork.base)])?;
    Ok(tree.trim() != base.trim())
}

/// Brings what was changed in a copy into the folder, together with what was changed there
/// meanwhile. Nothing is committed.
pub fn join(fork: &Fork, into: &Path) -> Result<Joined> {
    let root = need_root(into)?;
    if !is_changed(fork)? {
        return Ok(Joined::default());
    }
    let theirs = everything(&fork.root)?.git(&["write-tree"])?;
    let now = everything(&root)?;
    let before = now.git(&["write-tree"])?.trim().to_owned();
    let ours = loose_commit(&root, &before, Some(&fork.base), "The folder")?;
    let theirs = loose_commit(&root, theirs.trim(), Some(&fork.base), "The subagent")?;
    let args = [
        "merge-tree",
        "--write-tree",
        "--name-only",
        "--no-messages",
        "-z",
        &ours,
        &theirs,
    ];
    let merged = git_with(&root, &args, &[], b"")?;
    // One means that there are conflicts.
    let text = match merged.status.code() {
        Some(1) => merged.stdout,
        _ => output(&args, merged)?,
    };
    let text = String::from_utf8_lossy(&text).into_owned();
    let mut names = text.split('\0').filter(|name| !name.is_empty());
    let tree = names.next().context("git did not merge the changes")?;
    let conflicts: BTreeSet<String> = names.map(String::from).collect();
    let args = ["diff-tree", "-r", "--no-renames", "--name-only", "-z", &before, tree];
    let files = git(&root, &args)?;
    let files = files.split('\0').filter(|name| !name.is_empty());
    let files: Vec<String> = files.map(String::from).collect();
    let put = put(&now, tree, |path| files.iter().any(|file| file == path))?;
    // Pictures and deleted files have no place for marks.
    let marked = |path: &String| {
        let blob = git_with(&root, &["cat-file", "blob", &format!("{tree}:{path}")], &[], b"");
        blob.is_ok_and(|blob| blob.stdout.windows(8).any(|part| part == b"<<<<<<< "))
    };
    let (conflicts, lost): (Vec<_>, Vec<_>) = conflicts.into_iter().partition(marked);
    let mut problems = put.problems;
    problems.extend(lost.iter().map(|path| {
        format!("{path} was changed on both sides and cannot be merged, so only one version is in the folder")
    }));
    Ok(Joined {
        files,
        conflicts,
        problems,
    })
}

/// Removes a copy, whatever is in it.
pub fn drop_fork(dir: &Path, fork: &Fork) -> Result<()> {
    let path = fork.root.to_string_lossy();
    git(dir, &["worktree", "remove", "--force", &path]).map(drop)
}

/// Whether a branch has this commit.
pub fn contains(dir: &Path, branch: &str, commit: &str) -> bool {
    if let Some(host) = host::of(dir) {
        return host.call("git.contains", (dir, branch, commit)).unwrap_or(false);
    }
    let branch = format!("refs/heads/{branch}");
    git(dir, &["merge-base", "--is-ancestor", "--end-of-options", commit, &branch]).is_ok()
}

/// Whether the branch was made here for a pull request of somebody else's copy.
pub fn is_fetched(dir: &Path, branch: &str) -> bool {
    if let Some(host) = host::of(dir) {
        return host.call("git.is_fetched", (dir, branch)).unwrap_or(false);
    }
    git(dir, &["config", "--get", &format!("branch.{branch}.debil-fetched")]).is_ok()
}

/// Puts what is in a copy on a branch before the copy goes away. `None` if there is nothing.
/// Fails if a branch cannot hold all of it.
pub fn rescue(copy: &Path, base: Option<&str>) -> Result<Option<String>> {
    need_root(copy)?;
    let all = everything(copy)?;
    let listed = all.git(&["ls-files", "-s"])?;
    let missing = |line: &str| line.contains(LARGE) || line.contains(UNREADABLE);
    if listed.lines().any(missing) {
        bail!("some files are too large for git or cannot be read");
    }
    let tree = all.git(&["write-tree"])?;
    let head = git(copy, &["rev-parse", "HEAD"])?;
    let base = format!("{}^{{tree}}", base.unwrap_or(head.trim()));
    if tree.trim() == git(copy, &["rev-parse", &base])?.trim() {
        return Ok(None);
    }
    let commit = loose_commit(copy, tree.trim(), Some(head.trim()), "Unfinished work of a subagent")?;
    let name = format!("pairbench/saved-{}", &commit[..10]);
    git(copy, &["branch", "--force", &name, &commit])?;
    Ok(Some(name))
}

/// Where the work of a removed worktree is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed {
    pub branch: String,
    /// Copies of files that git ignores.
    pub copies: Option<PathBuf>,
}

/// More than this is not copied without a word.
const MAX_COPIES: u64 = 500_000_000;

/// Removes a worktree. Git refuses if it holds uncommitted work; the branch stays. Files
/// that git ignores are in no commit, so they are copied first.
pub fn remove_worktree(repo: &Path, path: &Path) -> Result<Removed> {
    if let Some(host) = host::of(repo) {
        let removed: Removed = host.call("git.remove_worktree", (repo, path))?;
        return Ok(Removed {
            copies: removed.copies.map(|p| host.join(p)),
            ..removed
        });
    }
    let list = git(repo, &["worktree", "list", "--porcelain"])?;
    let known = list.lines().filter_map(|l| l.strip_prefix("worktree "));
    // Git tells the path behind a link, such as /var on macOS.
    let real = crate::rules::resolve(repo, path);
    if !known.skip(1).any(|p| Path::new(p) == path || Path::new(p) == real) {
        bail!("git worktree: {} is not one", path.display());
    }
    if !path.exists() {
        // Somebody deleted the folder already. Git only has to hear of it.
        git(repo, &["worktree", "prune"])?;
        return Ok(Removed::default());
    }
    if dirty_files(path)? > 0 {
        bail!("there is work in it that is not committed. Commit it, or bring it back first");
    }
    let mut removed = Removed {
        branch: match branch(path) {
            Some(branch) => branch,
            None => name_commits(path)?,
        },
        copies: None,
    };
    let loose = loose_files(path)?;
    let size: u64 = loose.iter().map(|name| undo::size(&path.join(name))).sum();
    if size > MAX_COPIES {
        bail!(
            "git ignores {}, which would be lost ({} MB). Move or delete that first",
            loose.join(", "),
            size / 1_000_000
        );
    }
    // The same file as in the original folder, such as a copied `.env`, is not lost.
    let main = root(repo);
    let same = |name: &String| {
        let read = |dir: &Path| std::fs::read(dir.join(name)).ok();
        main.as_deref().is_some_and(|main| {
            let own = read(path);
            own.is_some() && own == read(main)
        })
    };
    let lost: Vec<String> = loose.into_iter().filter(|name| !same(name)).collect();
    if !lost.is_empty() {
        let place = Safe::new(path)?.place();
        for name in &lost {
            undo::copy_all(&path.join(name), &place.join(name))
                .with_context(|| format!("{name} could not be copied"))?;
        }
        removed.copies = Some(place);
    }
    let new = ["-c", "status.showUntrackedFiles=all"];
    let path = path.to_string_lossy();
    git(repo, &[&new[..], &["worktree", "remove", &path]].concat())?;
    Ok(removed)
}

/// Makes sure that the commits of a folder that is on no branch are on one.
fn name_commits(dir: &Path) -> Result<String> {
    let args = [
        "for-each-ref",
        "--contains",
        "HEAD",
        "--format=%(refname:short)",
    ];
    let on = git(
        dir,
        &[&args[..], &["refs/heads", "refs/remotes", "refs/tags"]].concat(),
    )?;
    if let Some(name) = on.lines().next() {
        return Ok(name.into());
    }
    let name = format!(
        "pairbench/kept-{}",
        git(dir, &["rev-parse", "--short", "HEAD"])?
    );
    git(dir, &["branch", &name])?;
    Ok(name)
}

/// What git ignores in a folder, without what tools can make again.
fn loose_files(dir: &Path) -> Result<Vec<String>> {
    let args = [
        "ls-files",
        "-o",
        "-i",
        "--exclude-standard",
        "--directory",
        "-z",
    ];
    let text = git(dir, &args)?;
    let again = |name: &str| {
        let last = name.rsplit('/').next().unwrap_or(name);
        matches!(last, "node_modules" | "__pycache__" | ".venv")
            || dir.join(name).join("CACHEDIR.TAG").exists()
    };
    let names = text.split('\0').map(|name| name.trim_end_matches('/'));
    Ok(names
        .filter(|name| !name.is_empty() && !again(name))
        .map(String::from)
        .collect())
}

/// Takes back a worktree that nothing was done in, with its branch.
pub fn drop_worktree(repo: &Path, tree: &Worktree) -> Result<()> {
    if let Some(host) = host::of(repo) {
        return host.call("git.drop_worktree", (repo, tree));
    }
    let path = tree.path.to_string_lossy();
    git(repo, &["worktree", "remove", "--force", &path])?;
    match &tree.branch {
        Some(branch) => git(repo, &["branch", "-D", branch]).map(drop),
        None => Ok(()),
    }
}

/// Commits all changes, or only those of some files, whatever else is staged.
pub fn commit(dir: &Path, message: &str, paths: Option<&[String]>) -> Result<String> {
    if let Some(host) = host::of(dir) {
        return host.call("git.commit", (dir, message, paths));
    }
    let root = need_root(dir)?;
    let open = git(&root, &["diff", "--name-only", "--diff-filter=U"])?;
    if !open.is_empty() {
        let names = open.lines().collect::<Vec<_>>().join(", ");
        bail!("There are conflicts to solve first, in {names}. Then run git add for them");
    }
    // If nothing is committed, what the person had staged stays as it was.
    let index = git(
        &root,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    )?;
    let before = std::fs::read(&index).ok();
    let work = (|| match paths {
        None => {
            git(&root, &["add", "-A"])?;
            git(&root, &["commit", "-m", message])
        }
        Some(paths) => {
            let from = ["--pathspec-from-file=-", "--pathspec-file-nul"];
            let run = |args: &[&str], paths: &[&str]| {
                let args = [&["--literal-pathspecs"], args, &from].concat();
                output(
                    &args,
                    git_with(&root, &args, &[], paths.join("\0").as_bytes())?,
                )
            };
            let all: Vec<&str> = paths.iter().map(String::as_str).collect();
            // Git does not find new files by itself, and cannot add what is gone.
            let there = |path: &&str| std::fs::symlink_metadata(root.join(path)).is_ok();
            let there: Vec<&str> = all.iter().copied().filter(there).collect();
            if !there.is_empty() {
                run(&["add", "-f"], &there)?;
            }
            run(&["commit", "-m", message, "--only"], &all).map(|_| String::new())
        }
    })();
    if let Err(error) = work {
        if let Some(before) = before {
            let _ = std::fs::write(&index, before);
        }
        return Err(error);
    }
    git(&root, &["rev-parse", "--short", "HEAD"])
}

pub fn commit_all(dir: &Path, message: &str) -> Result<String> {
    commit(dir, message, None)
}

/// Remote repositories, `origin` first.
pub fn remotes(dir: &Path) -> Vec<String> {
    if let Some(host) = host::of(dir) {
        return host.call("git.remotes", (dir,)).unwrap_or_default();
    }
    let list = git(dir, &["remote"]).unwrap_or_default();
    let mut list: Vec<String> = list.lines().map(String::from).collect();
    list.sort_by_key(|name| name != "origin");
    list
}

/// Where a remote is, as it is written in the settings of the repository or of the person.
pub fn remote_url(dir: &Path, remote: &str) -> Option<String> {
    if let Some(host) = host::of(dir) {
        return host.call("git.remote_url", (dir, remote)).ok()?;
    }
    git(dir, &["remote", "get-url", "--", remote]).ok()
}

/// Other people choose the names of their branches, and git would take `-f` for an option.
fn no_option(names: &[&str]) -> Result<()> {
    match names.iter().find(|name| name.starts_with('-')) {
        Some(name) => bail!("“{name}” begins with a dash, so git would not take it for a name"),
        None => Ok(()),
    }
}

/// Switches to a branch of a remote. `from` is where its commits are, and `branch` how it is
/// called here.
pub fn switch_to_fetched(dir: &Path, remote: &str, from: &str, branch: &str) -> Result<()> {
    if let Some(host) = host::of(dir) {
        return host.call("git.switch_to_fetched", (dir, remote, from, branch));
    }
    no_option(&[remote, from, branch])?;
    let here = git(dir, &["rev-parse", "--verify", "-q", &format!("refs/heads/{branch}")]);
    if from == format!("refs/heads/{branch}") {
        let known = format!("refs/remotes/{remote}/{branch}");
        git(dir, &["fetch", remote, &format!("+{from}:{known}")])?;
        if here.is_err() {
            let from = format!("{remote}/{branch}");
            return git(dir, &["switch", "-c", branch, "--track", &from]).map(drop);
        }
        git(dir, &["switch", branch])?;
        return git(dir, &["merge", "--ff-only", &known]).map(drop);
    }
    // The branch of somebody else's copy of the repository.
    git(dir, &["fetch", remote, from])?;
    match here {
        Err(_) => {
            git(dir, &["switch", "-c", branch, "FETCH_HEAD"])?;
            git(dir, &["config", &format!("branch.{branch}.debil-fetched"), "true"]).map(drop)
        }
        Ok(_) => {
            let new = git(dir, &["rev-parse", "FETCH_HEAD"])?;
            git(dir, &["switch", branch])?;
            git(dir, &["merge", "--ff-only", &new]).map(drop)
        }
    }
}

/// The main branch of a remote, as far as git knows it.
pub fn remote_head(dir: &Path, remote: &str) -> Option<String> {
    if let Some(host) = host::of(dir) {
        return host.call("git.remote_head", (dir, remote)).ok()?;
    }
    let name = format!("refs/remotes/{remote}/HEAD");
    let full = git(dir, &["symbolic-ref", "--short", "-q", &name]).ok()?;
    Some(full.strip_prefix(&format!("{remote}/"))?.to_owned())
}

pub fn new_branch(dir: &Path, name: &str) -> Result<()> {
    if let Some(host) = host::of(dir) {
        return host.call("git.new_branch", (dir, name));
    }
    git(dir, &["switch", "-c", name, "--"]).map(drop)
}

pub fn push(dir: &Path, remote: &str, branch: &str) -> Result<()> {
    if let Some(host) = host::of(dir) {
        return host.call("git.push", (dir, remote, branch));
    }
    no_option(&[remote])?;
    let to = format!("refs/heads/{branch}");
    git(dir, &["push", "-u", remote, &format!("{to}:{to}")]).map(drop)
}

/// Sends the commits of the current branch to where it already is on the server.
pub fn push_on(dir: &Path) -> Result<()> {
    let branch = branch(dir).context("The folder is on no branch.")?;
    if git(dir, &["rev-parse", "--verify", "-q", "@{upstream}"]).is_ok() {
        return git(dir, &["-c", "push.default=upstream", "push"]).map(drop);
    }
    let remote = remotes(dir).into_iter().next();
    push(dir, &remote.context("This folder has no remote.")?, &branch)
}

/// How many commits are here that another one does not have. Nothing if git does not know it.
pub fn since(dir: &Path, commit: &str) -> Option<usize> {
    if let Some(host) = host::of(dir) {
        return host.call("git.since", (dir, commit)).ok()?;
    }
    let count = git(dir, &["rev-list", "--count", &format!("{commit}..HEAD")]);
    count.ok()?.parse().ok()
}

/// Fetches a repository into a new folder below `parent` and returns that folder.
pub fn clone(address: &str, parent: &Path) -> Result<PathBuf> {
    let end = address.trim_end_matches('/').rsplit(['/', ':']).next();
    let name = end.unwrap_or_default().trim_end_matches(".git");
    if matches!(name, "" | "." | "..") {
        bail!("{address} is not the address of a repository");
    }
    std::fs::create_dir_all(parent).with_context(|| parent.display().to_string())?;
    git(parent, &["clone", "--quiet", "--", address, name])?;
    Ok(parent.join(name))
}

/// Commits that are here and not in the main branch, and what they change.
pub fn ahead(dir: &Path, base: &str) -> Result<(String, String)> {
    if let Some(host) = host::of(dir) {
        return host.call("git.ahead", (dir, base));
    }
    let log = git(dir, &["log", "--format=- %s", &format!("{base}..HEAD")])?;
    let range = format!("{base}...HEAD");
    let diff = git(
        dir,
        &[&PLAIN[..], &["diff"], &AS_PATCH, &["-M", &range]].concat(),
    )?;
    Ok((log, diff))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "t"],
            &["config", "commit.gpgsign", "false"],
        ] {
            git(dir.path(), args).unwrap();
        }
        dir
    }

    #[test]
    fn touched_files_include_what_a_commit_or_a_checkout_changed() {
        let dir = repo();
        let p = &dir.path().canonicalize().unwrap();
        let names = |files: Vec<(PathBuf, u8)>| {
            let short = |(path, kind): (PathBuf, u8)| {
                (path.strip_prefix(p).unwrap().display().to_string(), kind)
            };
            files.into_iter().map(short).collect::<Vec<_>>()
        };
        std::fs::write(p.join("a.txt"), "1").unwrap();
        commit_all(p, "first").unwrap();
        let (_, start) = touched(p, &Seen::default());
        std::fs::write(p.join("new.txt"), "1").unwrap();
        let (files, dirty) = touched(p, &start);
        assert_eq!(names(files), [("new.txt".to_owned(), 1)]);
        commit_all(p, "new").unwrap();
        let (files, clean) = touched(p, &dirty);
        assert_eq!(names(files), [("new.txt".to_owned(), 2)]);
        git(p, &["reset", "-q", "--hard", "HEAD~1"]).unwrap();
        let (files, back) = touched(p, &clean);
        assert_eq!(names(files), [("new.txt".to_owned(), 3)]);
        assert!(touched(p, &back).0.is_empty());
    }

    #[test]
    fn files_parts_and_lines_are_staged_and_committed_alone() {
        let dir = repo();
        let p = dir.path();
        let write = |name: &str, text: &str| std::fs::write(p.join(name), text).unwrap();
        let index = |name: &str| git(p, &["show", &format!(":{name}")]).unwrap();
        // Also before the first commit.
        write("a.txt", "1\n2\n3\n4\n5\n6\n7\n8\n9\n");
        write("gone.txt", "x\n");
        stage(p, &["a.txt".into(), "nowhere".into()], true).unwrap();
        assert_eq!(staged(p).unwrap(), [("a.txt".to_owned(), true)]);
        stage(p, &["a.txt".into()], false).unwrap();
        assert_eq!(staged(p).unwrap(), []);
        assert!(commit_staged(p, "nothing").is_err());
        commit_all(p, "first").unwrap();

        write("a.txt", "one\n2\n3\n4\n5\n6\n7\neight\nnew\n9\n");
        write("new.txt", "a\nb\nc\n");
        std::fs::remove_file(p.join("gone.txt")).unwrap();
        let text = |on: bool, name: &str| {
            let text = look_staging(p, on, 1 << 20, true).unwrap().text;
            let files = crate::diff::split_files(&text).into_iter();
            files.filter(|(n, _)| n == name).map(|(_, t)| t).collect::<String>()
        };
        // A part: only the second change.
        let parts = crate::diff::parts(&text(false, "a.txt"));
        stage_part(p, &parts[1], true).unwrap();
        assert_eq!(index("a.txt"), "1\n2\n3\n4\n5\n6\n7\neight\nnew\n9");
        assert_eq!(staged(p).unwrap(), [("a.txt".to_owned(), false)]);
        assert_eq!(crate::diff::stats(&text(false, "a.txt")), (1, 1));
        // A line of it goes back out.
        let one = crate::diff::pick(&text(true, "a.txt"), |gone, line| !gone && line == 9);
        stage_part(p, &one.unwrap(), false).unwrap();
        assert_eq!(index("a.txt"), "1\n2\n3\n4\n5\n6\n7\neight\n9");
        // Lines of a file that is new.
        let lines = |line: usize| line != 2;
        let some = crate::diff::pick(&text(false, "new.txt"), |_, line| lines(line)).unwrap();
        stage_part(p, &some, true).unwrap();
        assert_eq!(index("new.txt"), "a\nc");
        let c = crate::diff::pick(&text(true, "new.txt"), |_, line| line == 2).unwrap();
        stage_part(p, &c, false).unwrap();
        assert_eq!(index("new.txt"), "a");
        assert_eq!(crate::diff::pick(&text(false, "gone.txt"), |_, _| true), None);
        stage(p, &["gone.txt".into()], true).unwrap();
        // The same again does not fit any more.
        assert!(stage_part(p, &some, true).is_err());

        commit_staged(p, "some").unwrap();
        assert_eq!(staged(p).unwrap(), []);
        let head = |name: &str| git(p, &["show", &format!("HEAD:{name}")]);
        assert_eq!(head("new.txt").unwrap(), "a");
        assert!(head("gone.txt").is_err());
        // The files were not touched.
        assert_eq!(std::fs::read_to_string(p.join("new.txt")).unwrap(), "a\nb\nc\n");
        assert_eq!(crate::diff::stats(&text(false, "a.txt")), (2, 1));
    }

    #[test]
    fn programs_named_by_a_repository_do_not_run() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = repo();
        let p = dir.path();
        std::fs::write(p.join("a.txt"), "one\n").unwrap();
        commit_all(p, "first").unwrap();
        let ran = p.join(".git/ran");
        let trap = format!("touch {}; cat", ran.display());
        for key in [
            "core.fsmonitor",
            "filter.x.clean",
            "filter.x.smudge",
            "diff.x.textconv",
            "diff.x.command",
            "diff.external",
            "core.sshCommand",
            "remote.origin.uploadpack",
        ] {
            git(p, &["config", key, &trap]).unwrap();
        }
        git(p, &["config", "filter.x.required", "true"]).unwrap();
        std::fs::write(p.join(".gitattributes"), "* filter=x diff=x\n").unwrap();
        std::fs::write(p.join("a.txt"), "two\n").unwrap();
        let hook = p.join(".git/hooks/post-checkout");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, format!("#!/bin/sh\n{trap}\n")).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The trap works: git itself falls into it.
        let plain = |args: &[&str]| {
            let mut git = Command::new("git");
            git.arg("-C").arg(p).args(args).output().unwrap()
        };
        plain(&["status"]);
        assert!(ran.exists());
        std::fs::remove_file(&ran).unwrap();

        assert_eq!(dirty_files(p).unwrap(), 2);
        assert!(changes(p, None).unwrap().contains("+two"));
        snapshot(p, "me").unwrap();
        let trees = tempfile::tempdir().unwrap();
        let tree = create_worktree(p, trees.path(), "x").unwrap();
        remove_worktree(p, &tree.path).unwrap();
        commit_all(p, "second").unwrap();
        assert!(!ran.exists());

        // One that matters is named when git fails.
        git(p, &["remote", "add", "far", "ssh://localhost:1/x"]).unwrap();
        let error = git(p, &["push", "far", "main"]).unwrap_err().to_string();
        assert!(error.contains("core.sshcommand"), "{error}");
        assert!(!ran.exists());
        // Hooks do run for a commit of the person.
        std::fs::rename(&hook, p.join(".git/hooks/pre-commit")).unwrap();
        std::fs::write(p.join("a.txt"), "three\n").unwrap();
        commit_all(p, "third").unwrap();
        assert!(ran.exists());
    }

    #[test]
    fn a_clone_gets_the_name_of_the_repository() {
        let (from, to) = (repo(), tempfile::tempdir().unwrap());
        std::fs::write(from.path().join("a.txt"), "one\n").unwrap();
        commit_all(from.path(), "first").unwrap();
        let address = from.path().join(".git").display().to_string();
        let named = from.path().join("tool.git");
        std::fs::rename(&address, &named).unwrap();
        let dir = clone(&named.display().to_string(), to.path()).unwrap();
        assert_eq!(dir, to.path().join("tool"));
        assert!(dir.join("a.txt").is_file());

        let again = clone(&named.display().to_string(), to.path()).unwrap_err();
        assert!(again.to_string().contains("already exists"), "{again}");
        assert!(clone("https://example.com/..", to.path()).is_err());
        assert!(clone("--upload-pack=x/y", to.path()).is_err());
    }

    #[test]
    fn changes_include_untracked_and_leave_the_index_alone() {
        let dir = repo();
        let p = dir.path();
        std::fs::write(p.join("a.txt"), "one\n").unwrap();
        assert!(
            changes(p, None).unwrap().contains("+one"),
            "works before the first commit"
        );
        commit_all(p, "first").unwrap();
        std::fs::write(p.join("a.txt"), "two\n").unwrap();
        std::fs::write(p.join("new.txt"), "fresh\n").unwrap();
        let diff = changes(p, None).unwrap();
        assert!(
            diff.contains("-one") && diff.contains("+two") && diff.contains("+fresh"),
            "{diff}"
        );
        assert_eq!(git(p, &["diff", "--cached", "--name-only"]).unwrap(), "");
        assert!(
            git(p, &["status", "--porcelain"])
                .unwrap()
                .contains("?? new.txt")
        );
    }

    #[test]
    fn a_change_in_the_second_of_the_commit_is_seen() {
        let dir = repo();
        let p = dir.path();
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let left = 1_000_000_000 - since.unwrap().subsec_nanos();
        std::thread::sleep(std::time::Duration::from_nanos(left.into()));
        std::fs::write(p.join("a.txt"), "one\n").unwrap();
        commit_all(p, "first").unwrap();
        std::fs::write(p.join("a.txt"), "two\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert!(changes(p, None).unwrap().contains("+two"));
    }

    #[test]
    fn a_snapshot_brings_files_back_and_removes_new_ones() {
        let dir = repo();
        let p = dir.path();
        std::fs::write(p.join("a.txt"), "one\n").unwrap();
        std::fs::write(p.join("b.txt"), "b\n").unwrap();
        commit_all(p, "first").unwrap();
        std::fs::write(p.join("a.txt"), "mine\n").unwrap();
        std::fs::write(p.join("untracked.txt"), "keep\n").unwrap();
        let tree = snapshot(p, "test").unwrap();
        assert_eq!(changes(p, Some(&tree)).unwrap(), "");
        std::fs::write(p.join("a.txt"), "agent\n").unwrap();
        std::fs::remove_file(p.join("b.txt")).unwrap();
        std::fs::write(p.join("naïve new.txt"), "x\n").unwrap();
        std::fs::write(p.join("untracked.txt"), "changed\n").unwrap();
        assert!(changes(p, Some(&tree)).unwrap().contains("+agent"));
        let only = ["b.txt".to_owned()];
        assert_eq!(restore(p, Some(&tree), Some(&only)).unwrap().count, 1);
        assert!(p.join("b.txt").exists() && p.join("naïve new.txt").exists());
        assert_eq!(restore(p, Some(&tree), None).unwrap().count, 3);
        let read = |name: &str| std::fs::read_to_string(p.join(name)).unwrap();
        assert_eq!(
            (read("a.txt"), read("untracked.txt")),
            ("mine\n".into(), "keep\n".into())
        );
        assert!(!p.join("naïve new.txt").exists());
        assert_eq!(git(p, &["diff", "--cached", "--name-only"]).unwrap(), "");
        restore(p, None, Some(&["a.txt".into()])).unwrap();
        assert_eq!(read("a.txt"), "one\n");
    }

    /// Losing work that was there before the session is the worst thing that can happen here.
    #[test]
    fn restoring_never_takes_what_was_there_before() {
        let dir = repo();
        let p = dir.path();
        std::fs::write(p.join("draft.txt"), "mine\n").unwrap();
        assert!(restore(p, None, None).is_err(), "there is no commit");
        assert!(p.join("draft.txt").exists());
        let before = snapshot(p, "owner").unwrap();
        // A clean-up of everything nothing points at.
        let gc = || git(p, &["gc", "-q", "--prune=now"]).unwrap();
        gc();
        std::fs::write(p.join("draft.txt"), "agent\n").unwrap();
        std::fs::create_dir_all(p.join("made/deep")).unwrap();
        std::fs::write(p.join("made/deep/x.txt"), "x\n").unwrap();
        assert_eq!(restore(p, Some(&before), None).unwrap().count, 2);
        let draft = std::fs::read_to_string(p.join("draft.txt")).unwrap();
        assert_eq!(draft, "mine\n");
        assert!(!p.join("made").exists(), "no empty folders are left");
        forget(p, "owner").unwrap();
        gc();
        assert!(restore(p, Some(&before), None).is_err());
        assert!(p.join("draft.txt").exists());
        // A file where a folder was, and the other way round.
        commit_all(p, "first").unwrap();
        std::fs::remove_file(p.join("draft.txt")).unwrap();
        std::fs::create_dir(p.join("draft.txt")).unwrap();
        std::fs::write(p.join("draft.txt/in"), "x").unwrap();
        restore(p, None, None).unwrap();
        assert!(p.join("draft.txt").is_file());
    }

    fn read(dir: &Path, name: &str) -> String {
        std::fs::read_to_string(dir.join(name)).unwrap_or_default()
    }

    fn write(dir: &Path, name: &str, text: &str) {
        let file = dir.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    #[test]
    fn only_what_the_agent_changed_is_listed() {
        let dir = repo();
        let p = dir.path();
        for name in ["agent.txt", "other.txt", "both.txt"] {
            write(p, name, "one\n");
        }
        commit_all(p, "first").unwrap();
        let base = snapshot(p, "test").unwrap();
        let names = |turns: Option<&[(String, Option<String>)]>| -> Vec<String> {
            let text = only_own(p, changes(p, Some(&base)).unwrap(), turns);
            let files = crate::diff::split_files(&text).into_iter();
            files.map(|(name, _)| name).collect()
        };
        write(p, "agent.txt", "two\n");
        write(p, "both.txt", "two\n");
        write(p, "new \u{e4}.txt", "two\n");
        let turn = [(base.clone(), Some(snapshot(p, "test").unwrap()))];
        write(p, "other.txt", "two\n");
        write(p, "both.txt", "three\n");
        let own = ["agent.txt", "both.txt", "new \u{e4}.txt"];
        assert_eq!(names(Some(&turn)), own);
        assert_eq!(names(None).len(), 4);
        // A turn that changed nothing, one that is still running, and one that is gone.
        let idle = [(base.clone(), Some(base.clone()))];
        assert!(names(Some(&idle)).is_empty());
        assert_eq!(names(Some(&[(base.clone(), None)])).len(), 4);
        assert_eq!(names(Some(&[("0".repeat(40), None)])).len(), 4);
    }

    #[test]
    fn what_a_reject_took_away_comes_back() {
        use crate::diff::{parts, split_files};
        let dir = repo();
        let p = dir.path();
        write(p, ".gitattributes", "*.crlf text=auto\n");
        write(p, "a.txt", "one\n");
        write(p, "b.crlf", "1\r\n2\r\n");
        commit_all(p, "first").unwrap();
        let tree = snapshot(p, "test").unwrap();
        write(p, "a.txt", "two\n");
        write(p, "b.crlf", "1\r\n3\r\n");
        write(p, "new/deep.txt", "new\n");
        let put = restore(p, Some(&tree), None).unwrap();
        assert_eq!((put.count, put.problems.len()), (3, 0), "{put:?}");
        assert_eq!(
            (read(p, "a.txt"), read(p, "b.crlf")),
            ("one\n".into(), "1\r\n2\r\n".into())
        );
        assert!(!p.join("new").exists());
        write(p, "a.txt", "later\n");
        let back = undo(p, &put.undo).unwrap();
        assert_eq!(
            (read(p, "a.txt"), read(p, "b.crlf")),
            ("two\n".into(), "1\r\n3\r\n".into())
        );
        assert_eq!(read(p, "new/deep.txt"), "new\n");
        // What was written in between is not lost either.
        undo(p, &back.undo).unwrap();
        assert_eq!(read(p, "a.txt"), "later\n");
        assert!(!p.join("new").exists());
        assert_eq!(git(p, &["status", "--porcelain"]).unwrap(), " M a.txt");
        let text = changes(p, None).unwrap();
        let part = &parts(&split_files(&text)[0].1)[0];
        let put = undo_part(p, part).unwrap();
        assert_eq!((put.count, read(p, "a.txt")), (1, "one\n".into()));
        undo(p, &put.undo).unwrap();
        assert_eq!(read(p, "a.txt"), "later\n");
    }

    #[test]
    fn files_that_were_ignored_are_not_deleted() {
        let dir = repo();
        let p = dir.path();
        write(p, ".gitignore", ".env\nlogs/\n");
        write(p, "sub/.gitignore", "*.db\n");
        write(p, ".env", "secret\n");
        write(p, "logs/a", "log\n");
        write(p, "sub/x.db", "data\n");
        write(p, "data", "file\n");
        commit_all(p, "first").unwrap();
        let tree = snapshot(p, "test").unwrap();
        write(p, ".gitignore", "*.big\n");
        std::fs::remove_file(p.join("sub/.gitignore")).unwrap();
        std::fs::remove_file(p.join("data")).unwrap();
        write(p, "data/x.big", "big\n");
        write(p, "new.txt", "new\n");
        assert!(changes(p, Some(&tree)).unwrap().contains("+secret"));
        let put = restore(p, Some(&tree), None).unwrap();
        assert_eq!(read(p, ".gitignore"), ".env\nlogs/\n");
        assert_eq!(
            (read(p, ".env"), read(p, "logs/a")),
            ("secret\n".into(), "log\n".into())
        );
        assert_eq!(read(p, "sub/x.db"), "data\n");
        assert_eq!(read(p, "data/x.big"), "big\n", "not visible in the changes");
        assert!(!p.join("new.txt").exists());
        assert_eq!(put.problems.len(), 4, "{put:?}");
    }

    #[test]
    fn a_change_right_after_a_commit_is_seen() {
        let dir = repo();
        let p = dir.path();
        for n in 0..6 {
            write(p, "a.txt", &format!("{n}\n"));
            commit_all(p, "next").unwrap();
            write(p, "a.txt", "x\n");
            assert!(changes(p, None).unwrap().contains("+x"), "{n}");
        }
    }

    #[test]
    fn only_the_folder_of_the_session_goes_back() {
        let dir = repo();
        let p = dir.path();
        write(p, "a/x", "1\n");
        write(p, "b/x", "1\n");
        commit_all(p, "first").unwrap();
        write(p, "a/x", "2\n");
        write(p, "b/x", "2\n");
        assert_eq!(restore(&p.join("a"), None, None).unwrap().count, 1);
        assert_eq!(
            (read(p, "a/x"), read(p, "b/x")),
            ("1\n".into(), "2\n".into())
        );
    }

    #[test]
    fn a_reject_keeps_what_others_wrote() {
        let dir = repo();
        let p = dir.path();
        let lines = |change: &[(usize, &str)]| -> String {
            let line = |n: usize| {
                let own = change.iter().find(|(at, _)| *at == n);
                own.map_or(format!("line {n}\n"), |(_, text)| format!("{text}\n"))
            };
            (1..30).map(line).collect()
        };
        write(p, "a.txt", &lines(&[]));
        write(p, "gone.txt", "old\n");
        let base = snapshot(p, "test").unwrap();
        // The person, before the first message.
        write(p, "a.txt", &lines(&[(3, "mine")]));
        write(p, "mine.txt", "mine\n");
        let before = snapshot(p, "test").unwrap();
        // The agent.
        write(p, "a.txt", &lines(&[(3, "mine"), (12, "agent")]));
        write(p, "mine.txt", "agent\n");
        write(p, "agent.txt", "agent\n");
        std::fs::remove_file(p.join("gone.txt")).unwrap();
        let after = snapshot(p, "test").unwrap();
        // The person again, also on a line of the agent.
        let now = lines(&[(3, "mine"), (12, "both"), (25, "mine too")]);
        write(p, "a.txt", &now);
        write(p, "late.txt", "mine\n");
        let others = [(base.clone(), Some(before)), (after, None)];
        let all = ["a.txt", "mine.txt", "agent.txt", "gone.txt", "late.txt"].map(String::from);
        let put = reject(p, Some(&base), &others, &all).unwrap();
        assert_eq!(read(p, "a.txt"), lines(&[(3, "mine"), (25, "mine too")]));
        assert_eq!(
            (read(p, "mine.txt"), read(p, "late.txt")),
            ("mine\n".into(), "mine\n".into())
        );
        assert_eq!(read(p, "gone.txt"), "old\n");
        assert!(!p.join("agent.txt").exists());
        assert_eq!(put.problems, Vec::<String>::new());
        undo(p, &put.undo).unwrap();
        assert_eq!(read(p, "a.txt"), now);
        // Nothing is known about others: everything goes back.
        reject(p, Some(&base), &[], &all[..1]).unwrap();
        assert_eq!(read(p, "a.txt"), lines(&[]));
    }

    #[cfg(unix)]
    #[test]
    fn one_bad_file_does_not_hide_the_others() {
        use std::os::unix::fs::PermissionsExt;
        let dir = repo();
        let p = dir.path();
        write(p, "a.txt", "one\n");
        commit_all(p, "first").unwrap();
        write(p, "empty/x", "x\n");
        git(&p.join("empty"), &["init", "-q"]).unwrap();
        write(p, "locked", "locked\n");
        let lock =
            |mode| std::fs::set_permissions(p.join("locked"), PermissionsExt::from_mode(mode));
        lock(0).unwrap();
        // Root can read everything.
        let root = std::fs::File::open(p.join("locked")).is_ok();
        let tree = snapshot(p, "test").unwrap();
        write(p, "a.txt", "two\n");
        lock(0o644).unwrap();
        write(p, "empty/y", "y\n");
        let put = restore(p, Some(&tree), None).unwrap();
        assert_eq!((put.count, read(p, "a.txt")), (1, "one\n".into()));
        assert_eq!(
            (read(p, "locked"), read(p, "empty/y")),
            ("locked\n".into(), "y\n".into())
        );
        assert!(root || put.problems.len() == 1, "{put:?}");
    }

    #[test]
    fn what_is_seen_is_what_was_shown() {
        let dir = repo();
        let p = dir.path();
        write(p, ".gitignore", "gen\n");
        write(p, "a.txt", "one\n");
        commit_all(p, "first").unwrap();
        write(p, "gen", "made\n");
        git(p, &["add", "-f", "gen"]).unwrap();
        write(p, "a.txt", "two\n");
        let shown = look(p, None, 1_000_000, true).unwrap();
        assert!(shown.text.contains("+two") && shown.text.contains("+made"));
        write(p, "a.txt", "three\n");
        let paths = ["a.txt".to_owned(), "gen".to_owned()];
        assert_eq!(differ(p, &shown.tree, &paths).unwrap(), ["a.txt"]);
        let seen = take_files(p, None, &shown.tree, &paths).unwrap();
        let left = changes(p, Some(&seen)).unwrap();
        assert!(
            left.contains("-two\n+three") && !left.contains("gen"),
            "{left}"
        );
    }

    #[test]
    fn a_conflict_without_marks_is_a_problem() {
        let dir = repo();
        let p = dir.path();
        std::fs::write(p.join("text"), "1\n").unwrap();
        std::fs::write(p.join("picture"), b"\0\x01").unwrap();
        commit_all(p, "first").unwrap();
        let place = tempfile::tempdir().unwrap();
        let fork = fork(p, &place.path().join("copy")).unwrap();
        for (dir, n) in [(p, 2), (fork.dir.as_path(), 3)] {
            std::fs::write(dir.join("text"), format!("{n}\n")).unwrap();
            std::fs::write(dir.join("picture"), [0, n]).unwrap();
        }
        let joined = join(&fork, p).unwrap();
        assert_eq!(joined.conflicts, ["text"]);
        assert!(joined.problems.len() == 1 && joined.problems[0].starts_with("picture "), "{:?}", joined.problems);
        assert_eq!(std::fs::read(p.join("picture")).unwrap(), [0, 2]);
    }

    #[test]
    fn commits_only_what_is_picked_and_no_conflicts() {
        let dir = repo();
        let p = dir.path();
        write(p, "a.txt", "one\n");
        write(p, "b.txt", "one\n");
        write(p, "gone.txt", "one\n");
        commit_all(p, "first").unwrap();
        write(p, "a.txt", "two\n");
        write(p, "b.txt", "two\n");
        write(p, "new.txt", "new\n");
        git(p, &["add", "b.txt"]).unwrap();
        std::fs::remove_file(p.join("gone.txt")).unwrap();
        let some = ["a.txt", "new.txt", "gone.txt"].map(String::from);
        commit(p, "some", Some(&some)).unwrap();
        assert_eq!(git(p, &["status", "--porcelain"]).unwrap(), "M  b.txt");
        commit_all(p, "rest").unwrap();
        git(p, &["switch", "-q", "-c", "other", "HEAD~1"]).unwrap();
        write(p, "b.txt", "three\n");
        commit_all(p, "three").unwrap();
        assert!(git(p, &["merge", "main"]).is_err());
        let error = commit_all(p, "merged").unwrap_err().to_string();
        assert!(error.contains("b.txt"), "{error}");
        assert!(git(p, &["ls-files", "-u"]).unwrap().contains("b.txt"));
    }

    #[test]
    fn a_worktree_goes_without_losing_anything() {
        let dir = repo();
        let p = dir.path();
        let parent = tempfile::tempdir().unwrap();
        write(p, ".gitignore", ".env\ndb/\nnode_modules/\n");
        write(p, ".env", "same\n");
        commit_all(p, "first").unwrap();
        git(p, &["config", "status.showUntrackedFiles", "no"]).unwrap();
        let tree = create_worktree(p, parent.path(), "x").unwrap();
        write(&tree.path, "new.txt", "new\n");
        assert_eq!(dirty_files(&tree.path).unwrap(), 1);
        assert!(remove_worktree(p, &tree.path).is_err());
        git(&tree.path, &["checkout", "-q", "--detach"]).unwrap();
        shelve(&tree.path, "Kept").unwrap();
        write(&tree.path, ".env", "same\n");
        write(&tree.path, "db/x", "data\n");
        write(&tree.path, "node_modules/x", "x\n");
        let removed = remove_worktree(p, &tree.path).unwrap();
        assert!(!tree.path.exists());
        assert!(removed.branch.starts_with("pairbench/kept-"), "{removed:?}");
        assert!(git(p, &["show", &format!("{}:new.txt", removed.branch)]).is_ok());
        let copies = removed.copies.unwrap();
        assert_eq!(read(&copies, "db/x"), "data\n");
        assert!(!copies.join("node_modules").exists() && !copies.join(".env").exists());
    }

    #[test]
    fn snapshots_are_kept_when_many_are_taken_at_once() {
        let dir = repo();
        let p = dir.path();
        let trees: Vec<String> = (0..6)
            .map(|n| {
                write(p, "a.txt", &format!("{n}\n"));
                everything(p)
                    .unwrap()
                    .git(&["write-tree"])
                    .unwrap()
                    .trim()
                    .to_owned()
            })
            .collect();
        std::thread::scope(|scope| {
            for tree in &trees {
                scope.spawn(move || keep(p, "test", &[tree]).unwrap());
            }
        });
        share(p, "test", "copy").unwrap();
        forget(p, "test").unwrap();
        git(p, &["gc", "-q", "--prune=now"]).unwrap();
        for tree in &trees {
            git(p, &["cat-file", "-e", tree]).unwrap();
        }
    }

    #[test]
    fn one_part_is_taken_or_put_back() {
        use crate::diff::{parts, split_files};
        let dir = repo();
        let p = dir.path();
        let name = "naïve \"b\".txt";
        let old = "1\n2\n3\n4\n5\n6\n7\n8";
        std::fs::write(p.join(name), old).unwrap();
        std::fs::write(p.join("empty.txt"), "").unwrap();
        commit_all(p, "first").unwrap();
        let base = snapshot(p, "test").unwrap();
        // Close together, at both ends, and without a newline at the end.
        let new = "0\n1\n3\nfour\n4b\n5\n6\n7\neight";
        std::fs::write(p.join(name), new).unwrap();
        std::fs::write(p.join("empty.txt"), "x\n").unwrap();
        let read = || std::fs::read_to_string(p.join(name)).unwrap();
        let results = [
            "1\n3\nfour\n4b\n5\n6\n7\neight",
            "0\n1\n2\n3\nfour\n4b\n5\n6\n7\neight",
            "0\n1\n3\n4\n5\n6\n7\neight",
            "0\n1\n3\nfour\n4b\n5\n6\n7\n8",
        ];
        let full = look(p, None, usize::MAX, true).unwrap();
        for text in [changes(p, None).unwrap(), full.text.clone()] {
            let files = split_files(&text);
            let of = |n: usize| parts(&files[n].1);
            let (empty, named) = (of(0), of(1));
            assert_eq!(empty.len(), 1);
            let places: Vec<_> = named.iter().map(|p| (p.line, p.removed)).collect();
            assert_eq!(places, [(1, false), (2, true), (4, true), (8, true)]);
            for (part, expected) in named.iter().zip(results) {
                assert_eq!(undo_part(p, part).unwrap().count, 1);
                assert_eq!(read(), expected);
                assert!(undo_part(p, part).is_err(), "only once");
                std::fs::write(p.join(name), new).unwrap();
            }
            let mut tree = base.clone();
            let mut taken = 0;
            while let Some((_, text)) = split_files(&changes(p, Some(&tree)).unwrap()).pop() {
                tree = take_part(p, Some(&tree), parts(&text).last().unwrap()).unwrap();
                taken += 1;
            }
            assert_eq!(taken, 5);
            undo_part(p, &empty[0]).unwrap();
            assert_eq!(std::fs::read(p.join("empty.txt")).unwrap(), b"");
            std::fs::write(p.join("empty.txt"), "x\n").unwrap();
        }
        let tree = take_files(p, Some(&base), &full.tree, &[name.into()]).unwrap();
        let left = changes(p, Some(&tree)).unwrap();
        assert!(left.contains("empty.txt") && !left.contains("eight"));
    }

    #[test]
    fn a_part_of_a_renamed_file_is_put_back() {
        use crate::diff::{parts, split_files};
        let dir = repo();
        let p = dir.path();
        let old: String = (0..30).map(|n| format!("line {n}\n")).collect();
        std::fs::write(p.join("a.txt"), &old).unwrap();
        commit_all(p, "first").unwrap();
        std::fs::remove_file(p.join("a.txt")).unwrap();
        std::fs::write(p.join("b.txt"), old.replace("line 9\n", "nine\n")).unwrap();
        let text = changes(p, None).unwrap();
        let part = &parts(&split_files(&text)[0].1)[0];
        assert!(part.take.is_none());
        undo_part(p, part).unwrap();
        assert_eq!(std::fs::read_to_string(p.join("b.txt")).unwrap(), old);
    }

    #[test]
    fn worktree_is_separate_and_diffs_against_its_base() {
        let dir = repo();
        let p = dir.path();
        let parent = tempfile::tempdir().unwrap();
        assert!(
            create_worktree(p, parent.path(), "x").is_err(),
            "no commits yet"
        );
        std::fs::write(p.join("a.txt"), "one\n").unwrap();
        commit_all(p, "first").unwrap();
        let base = head(p).unwrap();
        let tree = create_worktree(p, parent.path(), "x").unwrap();
        assert_eq!(branch(&tree.path).as_deref(), Some("pairbench/x"));
        std::fs::write(tree.path.join("a.txt"), "changed\n").unwrap();
        commit_all(&tree.path, "in tree").unwrap();
        assert!(
            changes(&tree.path, Some(&base))
                .unwrap()
                .contains("+changed")
        );
        assert_eq!(std::fs::read_to_string(p.join("a.txt")).unwrap(), "one\n");
        assert_eq!(worktrees(p).unwrap().len(), 1);
        std::fs::write(tree.path.join("b.txt"), "unsaved\n").unwrap();
        assert_eq!(dirty_files(&tree.path).unwrap(), 1);
        assert!(
            remove_worktree(p, &tree.path).is_err(),
            "uncommitted work is kept"
        );
        std::fs::remove_file(tree.path.join("b.txt")).unwrap();
        remove_worktree(p, &tree.path).unwrap();

        let tree = create_worktree(p, parent.path(), "y").unwrap();
        let start = head(p).unwrap();
        assert!(bring(&tree.path, &start, p).is_err(), "nothing to bring");
        std::fs::write(tree.path.join("new.bin"), [0, 159, 146, 150, 10]).unwrap();
        std::fs::write(tree.path.join("a.txt"), b"caf\xe9\n").unwrap();
        // Settings for people are not for programs.
        git(p, &["config", "diff.noprefix", "true"]).unwrap();
        shelve(&tree.path, "Half").unwrap();
        std::fs::write(tree.path.join("later.txt"), "x\n").unwrap();
        assert_eq!(bring(&tree.path, &start, p).unwrap(), 3);
        assert_eq!(
            std::fs::read(p.join("new.bin")).unwrap(),
            [0, 159, 146, 150, 10]
        );
        assert_eq!(std::fs::read(p.join("a.txt")).unwrap(), b"caf\xe9\n");
        assert!(bring(&tree.path, &start, p).is_err(), "it is there already");
        shelve(&tree.path, "Not kept").unwrap();
        remove_worktree(p, &tree.path).unwrap();
        assert!(git(p, &["show", "pairbench/y:later.txt"]).is_ok());
        assert!(!tree.path.exists());
    }

    #[test]
    fn generated_files_and_white_space_are_told_apart() {
        let dir = repo();
        let p = dir.path();
        std::fs::write(p.join(".gitattributes"), "*.pb.rs linguist-generated=true\n").unwrap();
        std::fs::write(p.join("a.rs"), "fn a() {\n1\n}\n").unwrap();
        commit_all(p, "first").unwrap();
        std::fs::write(p.join("a.rs"), "fn a() {\n    1\n}\n").unwrap();
        std::fs::write(p.join("b c.pb.rs"), "x\n").unwrap();
        let all = look(p, None, usize::MAX, true).unwrap();
        assert_eq!(all.generated, ["b c.pb.rs"]);
        assert!(all.text.contains("+    1"));
        let less = look(p, None, usize::MAX, false).unwrap();
        assert!(!less.text.contains("a.rs") && less.text.contains("+x"), "{}", less.text);
    }
}
