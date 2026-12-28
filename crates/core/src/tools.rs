//! Tools for our own agent loop. The loop asks for approval; these just do the work.

use crate::diff::{display_path, file_diff};
use crate::event::{PlanEntry, PlanStatus, Tool, ToolKind};
use crate::rules::resolve;
use anyhow::{Context as _, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_OUTPUT: usize = 30_000;
const MAX_LINES: usize = 2000;
const MAX_FILE: u64 = 10 * 1024 * 1024;

/// How a call touches the machine, which decides whether it needs approval.
#[derive(Clone, Debug, PartialEq)]
pub enum Access {
    None,
    Read(PathBuf),
    Write(PathBuf),
    Shell(String),
}

pub fn definitions(read_only: bool, sandboxed: bool) -> Value {
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({ "type": "function", "function": {
            "name": name, "description": description,
            "parameters": { "type": "object", "properties": properties, "required": required }
        } })
    };
    let string = |description: &str| json!({ "type": "string", "description": description });
    let number = |description: &str| json!({ "type": "integer", "description": description });
    let mut tools = vec![
        tool(
            "read_file",
            "Read a text file. Lines are numbered in the output.",
            json!({ "path": string("File path, relative to the working folder"), "offset": number("First line, from 1"), "limit": number("Number of lines") }),
            &["path"],
        ),
        tool(
            "list_dir",
            "List a directory.",
            json!({ "path": string("Directory path, relative to the working folder, which is the default") }),
            &[],
        ),
        tool(
            "grep",
            "Search file contents with a regular expression. Leaves out what .gitignore and .devinignore list.",
            json!({
                "pattern": string("Regular expression"),
                "path": string("File or directory to search"),
                "glob": string("Only files matching this glob, such as *.rs")
            }),
            &["pattern"],
        ),
        tool(
            "update_plan",
            "Show the user your task list. Send the whole list each time.",
            json!({ "steps": { "type": "array", "items": { "type": "object", "properties": {
                "text": string("Step"), "status": { "type": "string", "enum": ["pending", "active", "done"] }
            }, "required": ["text", "status"] } } }),
            &["steps"],
        ),
    ];
    if !read_only {
        let mut shell = json!({ "command": string("Command"), "timeout": number("Seconds, default 120, at most 600") });
        if sandboxed {
            shell["outside_sandbox"] = json!({ "type": "boolean", "description":
                "Run it without the sandbox. Only after it failed because of the sandbox: the user is asked" });
        }
        tools.extend([
            tool(
                "edit_file",
                "Replace text in a file. old_string must match exactly and be unique unless replace_all is true.",
                json!({
                    "path": string("File path, relative to the working folder"), "old_string": string("Text to replace"), "new_string": string("Replacement"),
                    "replace_all": { "type": "boolean" }
                }),
                &["path", "old_string", "new_string"],
            ),
            tool(
                "write_file",
                "Create a file or replace its whole content.",
                json!({ "path": string("File path, relative to the working folder"), "content": string("Full content") }),
                &["path", "content"],
            ),
            tool(
                "delete_file",
                "Delete a file.",
                json!({ "path": string("File path, relative to the working folder") }),
                &["path"],
            ),
            tool(
                "bash",
                "Run a shell command in the workspace.",
                shell,
                &["command"],
            ),
        ]);
    }
    json!(tools)
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .with_context(|| format!("missing string argument `{key}`"))
}

/// For arguments that mean nothing when blank, such as a path or a command.
fn filled<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    let value = required(args, key)?;
    ensure!(!value.trim().is_empty(), "argument `{key}` is empty");
    Ok(value)
}

pub fn access(name: &str, args: &Value, cwd: &Path) -> Result<Access> {
    let path = |key: &str| resolve(cwd, Path::new(args[key].as_str().unwrap_or(".")));
    Ok(match name {
        "read_file" => {
            filled(args, "path")?;
            Access::Read(path("path"))
        }
        "list_dir" | "grep" => Access::Read(path("path")),
        "edit_file" | "write_file" | "delete_file" => {
            filled(args, "path")?;
            Access::Write(path("path"))
        }
        "bash" => Access::Shell(filled(args, "command")?.to_owned()),
        "update_plan" => Access::None,
        _ => bail!("there is no tool named `{name}`"),
    })
}

pub fn card(name: &str, args: &Value, cwd: &Path) -> Tool {
    let text = |key: &str| args[key].as_str().unwrap_or_default().to_owned();
    let path = || display_path(&text("path"), cwd);
    let (label, tool, title) = match name {
        "read_file" => ("Read", ToolKind::Read, path()),
        "list_dir" => (
            "List",
            ToolKind::Read,
            if text("path").is_empty() {
                ".".into()
            } else {
                path()
            },
        ),
        "grep" => ("Search", ToolKind::Search, text("pattern")),
        "edit_file" => ("Edit", ToolKind::Edit, path()),
        "write_file" => ("Write", ToolKind::Edit, path()),
        "delete_file" => ("Delete", ToolKind::Edit, path()),
        "bash" => ("Shell", ToolKind::Execute, text("command")),
        other => (other, ToolKind::Other, String::new()),
    };
    Tool {
        name: label.into(),
        title,
        tool,
        input: args.clone(),
        ..Tool::default()
    }
}

pub fn plan(args: &Value) -> Vec<PlanEntry> {
    let steps = args["steps"].as_array().into_iter().flatten();
    steps
        .map(|s| PlanEntry {
            text: s["text"].as_str().unwrap_or_default().into(),
            status: match s["status"].as_str() {
                Some("done") => PlanStatus::Done,
                Some("active") => PlanStatus::Active,
                _ => PlanStatus::Pending,
            },
        })
        .collect()
}

/// What deleting a file takes away, as a diff. Links are not followed.
pub fn prepare_delete(args: &Value, cwd: &Path) -> Result<(PathBuf, String)> {
    let named = Path::new(filled(args, "path")?);
    let shown = named.display();
    // The link itself goes, not what it leads to.
    let path = match (cwd.join(named).parent(), named.file_name()) {
        (Some(folder), Some(name)) => resolve(cwd, folder).join(name),
        _ => bail!("{shown} is not a file"),
    };
    let about = path.symlink_metadata();
    let about = about.with_context(|| format!("cannot delete {shown}"))?;
    ensure!(
        !about.is_dir(),
        "{shown} is a directory. Delete its files, or use a command"
    );
    // Of other files than texts there is nothing to show.
    let old = std::fs::read_to_string(&path).ok();
    let old = old.filter(|_| about.is_file() && about.len() <= MAX_FILE);
    let diff = old.map(|old| file_diff(&shown.to_string(), Some(&old), None));
    Ok((path, diff.unwrap_or_default()))
}

/// New content for an edit, with the diff. Nothing is written yet.
pub fn prepare_edit(name: &str, args: &Value, cwd: &Path) -> Result<(PathBuf, String, String)> {
    let path = resolve(cwd, Path::new(filled(args, "path")?));
    let shown = display_path(&path.display().to_string(), &resolve(cwd, cwd));
    let old = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("cannot edit {shown}")),
    };
    let new = if name == "write_file" {
        required(args, "content")?.to_owned()
    } else {
        let old = old
            .as_deref()
            .with_context(|| format!("{shown} does not exist"))?;
        let (from, to) = (required(args, "old_string")?, required(args, "new_string")?);
        if from.is_empty() {
            bail!("old_string is empty");
        }
        // read_file shows no difference between the two kinds of line ends, so the edit goes by
        // those of the file.
        let windows = old.contains("\r\n");
        let same = |text: &str| match windows {
            true => text.replace("\r\n", "\n").replace('\n', "\r\n"),
            false => text.replace("\r\n", "\n"),
        };
        let (from, to) = match old.contains(from) {
            true if windows => (from.to_owned(), same(to)),
            true => (from.to_owned(), to.to_owned()),
            false => (same(from), same(to)),
        };
        let (from, to) = (from.as_str(), to.as_str());
        match old.matches(from).count() {
            0 => bail!(
                "old_string was not found in {shown}. Read the file and copy the text exactly."
            ),
            1 => old.replacen(from, to, 1),
            _ if args["replace_all"] == true => old.replace(from, to),
            n => bail!(
                "old_string appears {n} times in {shown}. Add surrounding lines or set replace_all."
            ),
        }
    };
    let diff = file_diff(&shown, old.as_deref(), Some(&new));
    Ok((path, new, diff))
}

pub fn write(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(std::fs::write(path, content)?)
}

pub fn read_file(args: &Value, cwd: &Path) -> Result<String> {
    let path = resolve(cwd, Path::new(filled(args, "path")?));
    let meta =
        std::fs::metadata(&path).with_context(|| format!("cannot read {}", path.display()))?;
    if meta.is_dir() {
        bail!("{} is a directory, use list_dir", path.display());
    }
    if meta.len() > MAX_FILE {
        bail!("{} is too large ({} bytes)", path.display(), meta.len());
    }
    let bytes = std::fs::read(&path)?;
    if bytes.iter().take(8000).any(|b| *b == 0) {
        bail!("{} is a binary file", path.display());
    }
    let text = String::from_utf8_lossy(&bytes);
    let offset = args["offset"].as_u64().unwrap_or(1).max(1) as usize;
    let limit = (args["limit"].as_u64().unwrap_or(MAX_LINES as u64) as usize).clamp(1, MAX_LINES);
    let total = text.lines().count();
    let mut out = String::new();
    for (n, line) in text.lines().enumerate().skip(offset - 1).take(limit) {
        out.push_str(&format!("{:>5}  {line}\n", n + 1));
        if out.len() > MAX_OUTPUT {
            out.push_str(&format!(
                "[cut at line {} of {total}; use offset to continue]\n",
                n + 1
            ));
            return Ok(out);
        }
    }
    if out.is_empty() {
        return Ok(if total == 0 {
            "[empty file]".into()
        } else {
            format!("[the file has only {total} lines]")
        });
    }
    if offset - 1 + limit < total {
        out.push_str(&format!("[{total} lines in total]\n"));
    }
    Ok(out)
}

pub fn list_dir(args: &Value, cwd: &Path) -> Result<String> {
    let path = resolve(cwd, Path::new(args["path"].as_str().unwrap_or(".")));
    let mut names: Vec<String> = std::fs::read_dir(&path)
        .with_context(|| format!("cannot list {}", path.display()))?
        .flatten()
        .map(|e| {
            let slash = if e.file_type().is_ok_and(|t| t.is_dir()) {
                "/"
            } else {
                ""
            };
            format!("{}{slash}", e.file_name().to_string_lossy())
        })
        .collect();
    names.sort();
    let extra = names.len().saturating_sub(500);
    names.truncate(500);
    if extra > 0 {
        names.push(format!("[{extra} more]"));
    }
    Ok(if names.is_empty() {
        "[empty directory]".into()
    } else {
        names.join("\n")
    })
}

/// True for files that `.gitignore` or `.devinignore` keep to the person, such as secrets.
/// Their content is not sent to a model unless an agent reads them by itself.
pub fn kept_back(root: &Path, file: &Path) -> bool {
    if let Some(host) = crate::host::of(root) {
        return host.call("tools.kept_back", (root, file)).unwrap_or(true);
    }
    let Ok(below) = file.strip_prefix(root) else {
        return true;
    };
    let mut folders: Vec<&Path> = below.ancestors().skip(1).collect();
    // A rule nearer to the file wins, so the last one that says anything counts.
    folders.reverse();
    let mut result = false;
    let mut look = |rules: ignore::gitignore::Gitignore| match rules
        .matched_path_or_any_parents(file, file.is_dir())
    {
        ignore::Match::Ignore(_) => result = true,
        ignore::Match::Whitelist(_) => result = false,
        ignore::Match::None => {}
    };
    // What the person ignores everywhere, and in this repository only for themselves.
    look(
        ignore::gitignore::GitignoreBuilder::new(root)
            .build_global()
            .0,
    );
    if let Some(list) = own_excludes(root) {
        let mut rules = ignore::gitignore::GitignoreBuilder::new(root);
        let _ = rules.add(list);
        rules.build().into_iter().for_each(&mut look);
    }
    for folder in folders {
        let folder = root.join(folder);
        for name in [
            ".gitignore",
            ".codeiumignore",
            ".windsurfignore",
            ".devinignore",
        ] {
            let list = folder.join(name);
            if !list.is_file() {
                continue;
            }
            let mut rules = ignore::gitignore::GitignoreBuilder::new(&folder);
            // A line that cannot be read does not make the others invalid.
            let _ = rules.add(list);
            rules.build().into_iter().for_each(&mut look);
        }
    }
    result
}

/// `.git/info/exclude` of the repository that starts in this folder.
fn own_excludes(root: &Path) -> Option<PathBuf> {
    let git = root.join(".git");
    // A worktree has a file there that names the real place.
    let store = match git.is_file() {
        true => crate::git::store(root)?,
        false => git,
    };
    Some(store.join("info/exclude")).filter(|list| list.is_file())
}

/// Goes through a folder without what the ignore files leave out, also where there is no git.
fn walker(root: &Path) -> ignore::WalkBuilder {
    let mut walk = ignore::WalkBuilder::new(root);
    walk.hidden(false)
        .require_git(false)
        .filter_entry(|e| e.file_name() != ".git" && e.file_name() != ".jj");
    for name in [".codeiumignore", ".windsurfignore", ".devinignore"] {
        walk.add_custom_ignore_filename(name);
    }
    walk
}

/// Files below a folder that git would not ignore, relative to it and sorted with folders
/// first. The second value is true if there were more than `max`.
pub fn files(root: &Path, max: usize) -> (Vec<PathBuf>, bool) {
    if let Some(host) = crate::host::of(root) {
        return host.call("tools.files", (root, max)).unwrap_or_default();
    }
    let walk = walker(root).build();
    let mut found = walk
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .filter_map(|e| e.path().strip_prefix(root).ok().map(Path::to_path_buf));
    let mut files: Vec<PathBuf> = found.by_ref().take(max).collect();
    files.sort();
    (files, found.next().is_some())
}

/// Files of several folders: those of the first relative to it, the others with their full path.
pub fn files_in(folders: &[PathBuf], max: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for (index, folder) in folders.iter().enumerate() {
        let list = files(folder, max.saturating_sub(found.len())).0.into_iter();
        if index == 0 {
            found.extend(list);
        } else {
            found.extend(list.map(|file| folder.join(file)));
        }
    }
    found
}

/// A web page as text. A redirect to another host is reported, since only `host` was approved.
pub async fn fetch(url: &str, host: &str) -> Result<String> {
    let host = host.to_owned();
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() > 5 {
            attempt.error("too many redirects")
        } else if attempt.url().host_str() == Some(&host) {
            attempt.follow()
        } else {
            attempt.stop()
        }
    });
    let client = reqwest::Client::builder()
        .redirect(policy)
        .timeout(Duration::from_secs(60))
        .build()?;
    let mut response = client.get(url).send().await?;
    let status = response.status();
    if status.is_redirection() {
        let to = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        bail!("the page moved to {to}; fetch that address instead");
    }
    ensure!(status.is_success(), "the server answered {status}");
    let kind = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 > MAX_FILE {
            break;
        }
    }
    ensure!(
        !bytes.iter().take(8000).any(|b| *b == 0),
        "{url} is not text ({kind})"
    );
    let text = String::from_utf8_lossy(&bytes);
    let text = if kind.contains("html") {
        page_text(&text)
    } else {
        text.into_owned()
    };
    if text.chars().count() <= MAX_OUTPUT {
        return Ok(text);
    }
    let mut text: String = text.chars().take(MAX_OUTPUT).collect();
    text.push_str("\n[the rest was cut]");
    Ok(text)
}

/// HTML without markup. Rough, but enough for a model to read.
fn page_text(html: &str) -> String {
    let replace = |text: &str, pattern: &str, with: &str| {
        regex::Regex::new(pattern)
            .expect("a fixed pattern")
            .replace_all(text, with)
            .into_owned()
    };
    let mut text = html.to_owned();
    for tag in ["script", "style", "svg", "noscript", "head"] {
        text = replace(&text, &format!(r"(?is)<{tag}\b.*?</{tag}\s*>"), " ");
    }
    text = replace(&text, r"(?s)<!--.*?-->", " ");
    text = replace(&text, r"\s+", " ");
    text = replace(&text, r"(?i)<li\b[^>]*>", "\n- ");
    text = replace(
        &text,
        r"(?i)</?(p|div|br|h[1-6]|tr|ul|ol|pre|section|article)\b[^>]*>",
        "\n",
    );
    text = replace(&text, r"(?s)<[^>]*>", "");
    for (from, to) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        text = text.replace(from, to);
    }
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn grep(args: &Value, cwd: &Path) -> Result<String> {
    grep_but(args, cwd, |_| false)
}

/// Where a text stands in another one, in capitals or not.
pub fn find_text(text: &str, what: &str) -> Vec<std::ops::Range<usize>> {
    let what = regex::RegexBuilder::new(&regex::escape(what))
        .case_insensitive(true)
        .build();
    match what {
        Ok(what) => what
            .find_iter(text)
            .map(|found| found.range())
            .filter(|range| !range.is_empty())
            .collect(),
        // Too long to be looked for.
        Err(_) => Vec::new(),
    }
}

/// The same, without the files `skip` says to leave out. The answer says how many those are.
pub fn grep_but(args: &Value, cwd: &Path, skip: impl Fn(&Path) -> bool) -> Result<String> {
    if let Some(host) = crate::host::of(cwd) {
        return host.call("tools.grep", (cwd, args));
    }
    let pattern = regex::Regex::new(filled(args, "pattern")?)?;
    let root = resolve(cwd, Path::new(args["path"].as_str().unwrap_or(".")));
    let mut walk = walker(&root);
    if let Some(glob) = args["glob"].as_str().filter(|g| !g.is_empty()) {
        walk.overrides(
            ignore::overrides::OverrideBuilder::new(&root)
                .add(glob)?
                .build()?,
        );
    }
    let base = resolve(cwd, cwd);
    let mut out = String::new();
    let mut hits = 0;
    let mut skipped = 0;
    for entry in walk.build().flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file())
            || entry.metadata().is_ok_and(|m| m.len() > MAX_FILE)
        {
            continue;
        }
        if skip(entry.path()) {
            skipped += 1;
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        for (n, line) in text
            .lines()
            .enumerate()
            .filter(|(_, l)| pattern.is_match(l))
        {
            hits += 1;
            if hits > 200 || out.len() > MAX_OUTPUT {
                out.push_str("[more matches not shown]\n");
                return Ok(out);
            }
            let line: String = line.chars().take(300).collect();
            out.push_str(&format!(
                "{}:{}: {line}\n",
                display_path(&entry.path().display().to_string(), &base),
                n + 1
            ));
        }
    }
    if out.is_empty() {
        out.push_str("[no matches]");
    }
    if skipped > 0 {
        out.push_str(&format!(
            "\n[{skipped} files were not searched, because the user wants to be asked about them or \
             forbids it. Give the path of one to ask]"
        ));
    }
    Ok(out)
}

pub async fn bash(
    args: &Value,
    cwd: &Path,
    remove_env: &[String],
    sandbox: Option<&crate::sandbox::Sandbox>,
) -> Result<(String, Option<i32>)> {
    let seconds = args["timeout"].as_u64().unwrap_or(120).clamp(1, 600);
    let output = crate::process::run_shell(
        filled(args, "command")?,
        cwd,
        remove_env,
        sandbox,
        Duration::from_secs(seconds),
        MAX_OUTPUT,
    )
    .await?;
    let mut text = output.text;
    if output.timed_out {
        text.push_str(&format!("\n[stopped after {seconds}s]"));
    }
    if output.left_running {
        text.push_str(
            "\n[Programs this command left in the background were ended with it. Nothing keeps running \
             after a command: do what needs a server in the same command, or ask the user to start it.]",
        );
    }
    Ok((text, output.code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_found_in_any_case() {
        assert_eq!(find_text("Größe, GRÖSSE, größe", "größe"), [0..7, 18..25]);
        assert_eq!(find_text("a.b axb A.B", "a.b"), [0..3, 8..11]);
        assert!(find_text("abc", "").is_empty());
    }

    #[test]
    fn ignored_files_are_kept_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("app/vendor")).unwrap();
        std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        std::fs::write(root.join(".devinignore"), "*.pem\nvendor/\n").unwrap();
        std::fs::write(root.join(".windsurfignore"), "*.key\n").unwrap();
        std::fs::write(root.join("app/.gitignore"), "!keep.log\n").unwrap();
        let kept = |path: &str| kept_back(root, &root.join(path));
        assert!(kept("a.log") && kept("a.key") && kept("app/key.pem") && kept("app/vendor/x.rs"));
        assert!(!kept("app/main.rs") && !kept("app/keep.log"));
        assert!(kept_back(&root.join("app"), &root.join("a.rs")), "outside");
    }

    #[test]
    fn what_only_this_person_ignores_is_kept_back() {
        let dir = crate::git::tests::repo();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/info/exclude"), "/notes.txt\n").unwrap();
        assert!(kept_back(root, &root.join("notes.txt")));
        assert!(!kept_back(root, &root.join("app/notes.txt")));
        std::fs::write(root.join("a.txt"), "").unwrap();
        crate::git::commit_all(root, "first").unwrap();
        let trees = tempfile::tempdir().unwrap();
        let tree = crate::git::create_worktree(root, trees.path(), "a").unwrap();
        assert!(kept_back(&tree.path, &tree.path.join("notes.txt")));
    }

    #[test]
    fn blank_commands_and_paths_are_errors_but_empty_text_is_not() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one two").unwrap();
        assert!(access("bash", &json!({ "command": " " }), dir.path()).is_err());
        assert!(access("edit_file", &json!({ "path": "" }), dir.path()).is_err());
        let args = json!({ "path": "a.txt", "old_string": " two", "new_string": "" });
        assert_eq!(
            prepare_edit("edit_file", &args, dir.path()).unwrap().1,
            "one"
        );
        assert_eq!(
            prepare_edit(
                "write_file",
                &json!({ "path": "b", "content": "" }),
                dir.path()
            )
            .unwrap()
            .1,
            ""
        );
    }

    #[test]
    fn edits_keep_the_line_ends_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let edit = |old: &str, from: &str, to: &str| {
            std::fs::write(dir.path().join("a"), old).unwrap();
            let args = json!({ "path": "a", "old_string": from, "new_string": to });
            prepare_edit("edit_file", &args, dir.path()).unwrap().1
        };
        assert_eq!(edit("a\r\nb\r\nc\r\n", "a\nb", "x\ny"), "x\r\ny\r\nc\r\n");
        assert_eq!(edit("a\r\nb\r\n", "a", "x\ny"), "x\r\ny\r\nb\r\n");
        assert_eq!(edit("a\nb\n", "a\r\nb", "x"), "x\n");
    }

    #[tokio::test]
    async fn long_output_keeps_its_end_and_lost_programs_are_told() {
        let dir = tempfile::tempdir().unwrap();
        let run = async |command: &str| {
            let args = json!({ "command": command });
            bash(&args, dir.path(), &[], None).await.unwrap().0
        };
        let long = run("echo first; seq 1 20000; echo 'error: last'").await;
        assert!(long.starts_with("first") && long.contains("left out here"));
        assert!(long.ends_with("error: last\n") && long.len() < MAX_OUTPUT + 200);
        let begin = std::time::Instant::now();
        let server = run("sleep 30 & echo started").await;
        assert!(
            server.contains("started") && server.contains("ended with it"),
            "{server}"
        );
        assert!(begin.elapsed() < Duration::from_secs(10));
        assert_eq!(run("echo a | cat").await, "a\n");
    }

    #[test]
    fn ignore_files_count_without_git_and_for_searching() {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [
            (".gitignore", "a.log"),
            (".devinignore", "b.pem"),
            ("a.log", "word"),
            ("b.pem", "word"),
            ("c.rs", "word"),
        ] {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let found = files(dir.path(), 100).0;
        let wanted = [".devinignore", ".gitignore", "c.rs"].map(PathBuf::from);
        assert_eq!(found, wanted);
        let hits = grep(&json!({ "pattern": "word" }), dir.path()).unwrap();
        assert_eq!(hits, "c.rs:1: word\n");
    }

    #[test]
    fn files_leave_out_what_git_ignores() {
        let dir = crate::git::tests::repo();
        std::fs::write(dir.path().join(".gitignore"), "target\n").unwrap();
        std::fs::create_dir(dir.path().join("target")).unwrap();
        std::fs::write(dir.path().join("target/x"), "").unwrap();
        let (files, more) = files(dir.path(), 100);
        assert!(files.contains(&PathBuf::from(".gitignore")) && !more);
        assert!(
            !files
                .iter()
                .any(|f| f.starts_with("target") || f.starts_with(".git/"))
        );
        assert!(super::files(dir.path(), 0).1);
    }
}
