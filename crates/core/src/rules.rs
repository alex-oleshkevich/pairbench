//! Remembered permission decisions, shared by all providers and kept in our own data
//! directory. Nothing is ever written to a provider's configuration.
//!
//! A rule is `Exec(git status)`, `Edit(src/**)`, `Read(~/notes/**)`, `Fetch(*.rs)`,
//! `BrowserTab(example.com)`, `Outside(git push)` or `Tool(mcp__github__*)`.
//!
//! `Exec(git)` stands for every command that begins with that word, `Exec(=git push)` for
//! exactly this one. `Outside` is about leaving the sandbox. Paths that do not start with `/`
//! or `~` count from the folders of the session, and a folder stands for all that is in it.
//!
//! Deny beats Ask, which beats Allow. Only a command, tool or host that is allowed at least as
//! closely as the rule that asks is not asked about.

use crate::event::{Request, RequestKind};
use crate::safety::is_control;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Allow,
    Ask,
    Deny,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub effect: Effect,
    pub pattern: String,
}

/// What a decision is about, as seen by the rules.
#[derive(Clone, Debug, PartialEq)]
pub enum Subject {
    Exec(String),
    Edit(Vec<PathBuf>),
    Read(PathBuf),
    Tool(String),
    /// A web page, by its address.
    Fetch(String),
    /// A command that is to run without the sandbox.
    Outside(String),
}

impl Subject {
    pub fn of(request: &Request) -> Option<Self> {
        Some(match &request.kind {
            RequestKind::Command { command, .. } => Subject::Exec(command.clone()),
            RequestKind::Edit { paths, .. } if !paths.is_empty() => {
                Subject::Edit(paths.iter().map(PathBuf::from).collect())
            }
            RequestKind::Read { path } => Subject::Read(path.into()),
            RequestKind::Outside { command, .. } => Subject::Outside(command.clone()),
            RequestKind::Other { subject, detail } if !subject.is_empty() => {
                // Some agents send the address alone, others all that the tool gets.
                let input: serde_json::Value = serde_json::from_str(detail).unwrap_or_default();
                let url = input["url"].as_str().unwrap_or(detail);
                match subject.starts_with("WebFetch ") && host_of(url).is_some() {
                    true => Subject::Fetch(url.into()),
                    false => Subject::Tool(subject.clone()),
                }
            }
            _ => return None,
        })
    }

    /// The patterns an "always allow" answer saves: this exact command, these files, this tool.
    pub fn patterns(&self, workspace: &Path) -> Vec<String> {
        match self {
            Subject::Exec(command) => vec![format!("Exec(={})", command.trim())],
            Subject::Outside(command) => vec![format!("Outside(={})", command.trim())],
            Subject::Fetch(url) => vec![format!("Fetch({})", host_of(url).unwrap_or_default())],
            Subject::Tool(name) => match name.strip_prefix("BrowserTab ") {
                Some(site) => vec![format!("BrowserTab({site})")],
                None if name.ends_with('*') => vec![format!("Tool(={name})")],
                None => vec![format!("Tool({name})")],
            },
            Subject::Read(path) => vec![path_pattern("Read", path, workspace)],
            Subject::Edit(paths) => paths
                .iter()
                .map(|path| path_pattern("Edit", path, workspace))
                .collect(),
        }
    }
}

fn path_pattern(kind: &str, path: &Path, workspace: &Path) -> String {
    let path = resolve(workspace, path);
    let path = path
        .strip_prefix(resolve(workspace, workspace))
        .unwrap_or(&path);
    format!("{kind}({})", globset::escape(&path.display().to_string()))
}

/// The rule for everything a server offers, from the subject of one of its tools.
pub fn server_pattern(subject: &str) -> Option<String> {
    let (server, _) = subject.strip_prefix("mcp__")?.split_once("__")?;
    Some(format!("Tool(mcp__{server}__*)"))
}

/// The host of a web address.
pub fn host_of(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url).ok()?;
    let web = matches!(url.scheme(), "http" | "https");
    url.host_str().filter(|_| web).map(String::from)
}

/// Text in which `*` stands for anything.
fn stars(text: &str, start: &str, end: &str) -> Option<regex::Regex> {
    let parts: Vec<String> = text.split('*').map(regex::escape).collect();
    regex::Regex::new(&format!("{start}{}{end}", parts.join(".*"))).ok()
}

/// How closely an `Exec` or `Outside` rule describes a command.
fn fits(body: &str, command: &str) -> Option<usize> {
    if let Some(exact) = body.strip_prefix('=') {
        return (command == exact.trim()).then_some(EXACT);
    }
    let body = body.trim();
    // `git push *` is `git push`, with or without more words.
    let words = body.trim_end_matches('*');
    let body = if words.ends_with(' ') { words } else { body }.trim_end();
    let end = if body.ends_with('*') { "" } else { r"(\s|$)" };
    let same = stars(body, "(?s)^", end)?.is_match(command);
    same.then(|| body.replace('*', "").len())
}

const EXACT: usize = usize::MAX;

impl Rule {
    pub fn parse(effect: Effect, pattern: &str) -> Result<Self, String> {
        Ok(Self {
            effect,
            pattern: read(pattern.trim())?,
        })
    }

    /// What is written to the settings of git and agents can start programs later. "All files"
    /// was not meant for them, so a rule that allows them has to name the folder or the file.
    fn names_control(&self, subject: &Subject, folders: &[PathBuf]) -> bool {
        let Subject::Edit(paths) = subject else {
            return true;
        };
        paths.iter().all(|path| {
            let within = folders.iter().find_map(|dir| path.strip_prefix(dir).ok());
            let path = within.unwrap_or(path);
            let settings = |name: &str| {
                is_control(Path::new(name)) || is_control(&Path::new(name).join("a.json"))
            };
            !is_control(path)
                || path
                    .iter()
                    .filter_map(|name| name.to_str())
                    .any(|name| settings(name) && self.pattern.contains(name))
        })
    }

    /// How closely the rule describes this, if it does at all.
    fn matches(&self, subject: &Subject, folders: &[PathBuf], project: &Path) -> Option<usize> {
        let (kind, body) = self.pattern.split_once('(')?;
        let body = body.strip_suffix(')')?;
        match (kind, subject) {
            ("Exec", Subject::Exec(command)) | ("Outside", Subject::Outside(command)) => {
                let command = command.trim();
                let whole = fits(body, command);
                if self.effect == Effect::Allow {
                    // `git status` must not let `git status; rm -rf ~` ride along.
                    return whole.filter(|n| *n == EXACT || !is_compound(command));
                }
                // What is forbidden stays so in `cd x && sudo /bin/rm y`.
                let hidden = || {
                    crate::safety::programs(command).iter().any(|words| {
                        let name = words[0].rsplit('/').next().unwrap_or_default();
                        let rest = words[1..].iter().map(|w| format!(" {w}"));
                        let rest: String = rest.collect();
                        fits(body, &format!("{}{rest}", words[0])).is_some()
                            || fits(body, &format!("{name}{rest}")).is_some()
                    })
                };
                // Only the very same command can be excused from what is inside it.
                whole.or_else(|| hidden().then_some(EXACT - 1))
            }
            ("Tool", Subject::Tool(name)) => match body.strip_suffix('*') {
                _ if body.starts_with('=') => (name == &body[1..]).then_some(EXACT),
                Some(prefix) => name.starts_with(prefix).then_some(prefix.len()),
                // What forbids an action of the debugger is about any code.
                None if self.effect != Effect::Allow && body.starts_with("Debugger ") => name
                    .strip_prefix(body)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
                    .then_some(EXACT),
                None => (name == body).then_some(EXACT),
            },
            ("Tool", Subject::Fetch(url)) => {
                let name = Subject::Tool(format!("WebFetch {}", host_of(url)?));
                self.matches(&name, folders, project)
            }
            ("Fetch", Subject::Fetch(url)) => {
                let (host, path) = body.trim().split_once('/').unwrap_or((body.trim(), ""));
                let url = reqwest::Url::parse(url).ok()?;
                let mut below = url.path().trim_start_matches('/').to_owned();
                if let Some(query) = url.query() {
                    below.push_str(&format!("?{query}"));
                }
                let same = path.is_empty() || stars(path, "(?s)^", "$")?.is_match(&below);
                same.then(|| {
                    fits_host(host, url.host_str()?).map(|n| n.saturating_add(path.len()))
                })?
            }
            // Who asks knows only the host. What may be forbidden there is.
            ("Fetch" | "BrowserTab", Subject::Tool(name)) => {
                let (tool, host) = name.split_once(' ').unwrap_or((name, ""));
                let wanted = if kind == "Fetch" { "WebFetch" } else { kind };
                let (wanted_host, path) = body.trim().split_once('/').unwrap_or((body.trim(), ""));
                let sure = path.is_empty() || self.effect != Effect::Allow;
                (tool == wanted && sure).then(|| fits_host(wanted_host, host))?
            }
            ("Read", Subject::Read(path)) => self
                .covers(body, std::slice::from_ref(path), folders, project)
                .then_some(0),
            // Reading it with a command would be the way around the rule.
            ("Read", Subject::Exec(command)) if self.effect != Effect::Allow => {
                let cut = |c: char| c.is_whitespace() || "'\"`=:;,(){}<>|&".contains(c);
                let mut words = command.split(cut).filter(|word| !word.is_empty());
                let named = words.any(|word| {
                    let path = PathBuf::from(absolute(word).replace('\\', ""));
                    let path = folders.first().map(|base| base.join(path));
                    path.is_some_and(|path| {
                        path.exists() && self.covers(body, &[path], folders, project)
                    })
                });
                named.then_some(EXACT - 1)
            }
            ("Edit", Subject::Edit(paths)) => {
                self.covers(body, paths, folders, project).then_some(0)
            }
            _ => None,
        }
    }

    fn covers(&self, body: &str, paths: &[PathBuf], folders: &[PathBuf], project: &Path) -> bool {
        let allows = self.effect == Effect::Allow;
        let Some(glob) = path_glob(body) else {
            return false;
        };
        let absolute = glob.glob().glob().starts_with('/');
        // `src` and `**/src` are folders with all they hold. What is forbidden or asked about is
        // read as widely as possible.
        let last = body.trim_end_matches('/').rsplit('/').next();
        let deep = !allows || last.is_some_and(|l| !l.contains(['*', '?', '[', '{']));
        let fits = |path: &Path| {
            let mut above = path
                .ancestors()
                .skip(1)
                .filter(|p| !p.as_os_str().is_empty());
            glob.is_match(path)
                // `secret/**` is about the folder too.
                || !allows && glob.is_match(format!("{}/", path.display()))
                || deep && above.any(|p| glob.is_match(p))
        };
        let Some(base) = folders.first() else {
            return false;
        };
        let mut roots: Vec<PathBuf> = folders.iter().map(|f| resolve(f, f)).collect();
        if !allows {
            // From a worktree, what is forbidden stays forbidden in the original folder.
            roots.push(resolve(project, project));
        }
        let hit = |path: &PathBuf| {
            let full = resolve(base, path);
            if absolute {
                // The rule may name a link.
                return fits(&full) || !allows && fits(&base.join(path));
            }
            roots
                .iter()
                .any(|root| full.strip_prefix(root).is_ok_and(fits))
        };
        // Allowing needs every file covered; denying needs only one.
        if allows {
            paths.iter().all(hit)
        } else {
            paths.iter().any(hit)
        }
    }
}

/// Puts a rule, also as Devin writes it, into the form that is kept.
fn read(pattern: &str) -> Result<String, String> {
    const HELP: &str = "Write a rule as Exec(command), Edit(path glob), Read(path glob), Fetch(host), BrowserTab(host), Outside(command) or Tool(name)";
    let (kind, body) = match pattern.split_once('(') {
        Some((kind, rest)) => (kind.trim(), rest.strip_suffix(')').ok_or(HELP)?.trim()),
        None => match pattern {
            "exec" => return Ok("Exec(*)".into()),
            "read" => return Ok("Read(/**)".into()),
            "edit" | "write" => return Ok("Edit(/**)".into()),
            "grep" | "glob" => {
                return Err(
                    "Searching counts as reading here. Write read, or Read(path glob)".into(),
                );
            }
            name if name.starts_with("mcp__") => return Ok(format!("Tool({name})")),
            _ => return Err(HELP.into()),
        },
    };
    if body.is_empty() || body == "=" {
        return Err(HELP.into());
    }
    match kind {
        "Exec" | "Outside" | "Tool" => Ok(format!("{kind}({body})")),
        "Computer" if matches!(body, "*" | "**") => {
            Ok(format!("Tool({})", crate::computer::SUBJECT))
        }
        "Computer" => {
            Err("Only Computer(*) works: rules for single programs are not possible".into())
        }
        "Edit" | "Write" | "Read" => {
            globset::Glob::new(body).map_err(|e| e.to_string())?;
            let kind = if kind == "Read" { kind } else { "Edit" };
            Ok(format!("{kind}({body})"))
        }
        "Fetch" => {
            let address = ["https://", "http://", "*://", "domain:"];
            let short = address.iter().find_map(|start| body.strip_prefix(start));
            let short = short.unwrap_or(body);
            let (host, path) = short.split_once('/').unwrap_or((short, ""));
            globset::Glob::new(host).map_err(|e| e.to_string())?;
            if host.is_empty() || host.contains(':') {
                return Err("Give a host, for example Fetch(docs.rs), or an address, for example Fetch(https://docs.rs/tokio/*)".into());
            }
            Ok(match path {
                "" | "*" | "**" => format!("Fetch({host})"),
                path => format!("Fetch({host}/{path})"),
            })
        }
        "BrowserTab" => {
            if body.contains('/') {
                return Err("Give only the host, for example BrowserTab(docs.rs)".into());
            }
            globset::Glob::new(body).map_err(|e| e.to_string())?;
            Ok(format!("{kind}({body})"))
        }
        _ => Err(HELP.into()),
    }
}

fn fits_host(pattern: &str, host: &str) -> Option<usize> {
    let glob = globset::GlobBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .ok()?;
    let exact = !pattern.contains(['*', '?', '[', '{']);
    let weight = if exact { EXACT } else { pattern.len() };
    glob.compile_matcher().is_match(host).then_some(weight)
}

/// `~` is the home folder.
fn absolute(body: &str) -> String {
    let body = match body.trim_end_matches('/') {
        "" => "/",
        body => body,
    };
    match body.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            let home = crate::config::home().display().to_string();
            format!("{}{rest}", globset::escape(home.trim_end_matches('/')))
        }
        _ => body.to_owned(),
    }
}

fn path_glob(body: &str) -> Option<globset::GlobMatcher> {
    let body = absolute(body);
    let body = body.strip_prefix("./").unwrap_or(&body);
    let glob = globset::GlobBuilder::new(body)
        .literal_separator(true)
        .build();
    Some(glob.ok()?.compile_matcher())
}

fn is_compound(command: &str) -> bool {
    command.contains([';', '&', '|', '`', '\n', '<', '>', '(', ')']) || command.contains("$(")
}

/// `workspace` is where the agent works; `project` is the folder the rules belong to. They
/// differ when the session runs in a worktree.
pub fn decide<'a>(
    rules: impl IntoIterator<Item = &'a Rule>,
    subject: &Subject,
    workspace: &Path,
    project: &Path,
) -> Option<Effect> {
    decide_in(rules, subject, &[workspace.to_owned()], project)
}

/// The same for a session with several folders. Relative paths count from the first.
pub fn decide_in<'a>(
    rules: impl IntoIterator<Item = &'a Rule>,
    subject: &Subject,
    folders: &[PathBuf],
    project: &Path,
) -> Option<Effect> {
    let found = rules.into_iter().filter_map(|rule| {
        let weight = rule.matches(subject, folders, project)?;
        if rule.effect == Effect::Allow && !rule.names_control(subject, folders) {
            return None;
        }
        Some((weight, rule.effect))
    });
    let found: Vec<(usize, Effect)> = found.collect();
    if matches!(subject, Subject::Outside(_)) {
        // The closest rule counts, so that all but one command can be kept in.
        return found.into_iter().max().map(|(_, effect)| effect);
    }
    let closest = |wanted| {
        let same = found.iter().filter(move |(_, effect)| *effect == wanted);
        same.map(|(weight, _)| *weight).max()
    };
    if closest(Effect::Deny).is_some() {
        return Some(Effect::Deny);
    }
    let files = matches!(subject, Subject::Edit(_) | Subject::Read(_));
    match (closest(Effect::Ask), closest(Effect::Allow)) {
        (Some(ask), Some(allow)) if !files && allow >= ask => Some(Effect::Allow),
        (Some(_), _) => Some(Effect::Ask),
        (None, allow) => allow.map(|_| Effect::Allow),
    }
}

/// The project that a subagent works in a copy of. Its rules hold in the copy too.
pub struct Original {
    pub copy: PathBuf,
    pub root: PathBuf,
    /// The folders of the agent that set it to work.
    pub folders: Vec<PathBuf>,
    /// That one may work in a copy as well.
    pub above: Option<Arc<Original>>,
}

impl Original {
    fn all(first: Option<&Self>) -> impl Iterator<Item = &Self> {
        std::iter::successors(first, |place| place.above.as_deref())
    }

    /// The same, as if it was about the original.
    fn subject(&self, subject: &Subject) -> Subject {
        let copy = resolve(&self.copy, &self.copy);
        let path = |path: &PathBuf| {
            let base = self.folders.first().unwrap_or(&self.root);
            let full = resolve(base, path);
            full.strip_prefix(&copy).map(|rest| self.root.join(rest)).unwrap_or(full)
        };
        match subject {
            Subject::Edit(paths) => Subject::Edit(paths.iter().map(path).collect()),
            Subject::Read(file) => Subject::Read(path(file)),
            Subject::Exec(command) => {
                let root = self.root.to_string_lossy();
                let mut command = command.clone();
                for copy in [&copy, &self.copy] {
                    command = command.replace(&*copy.to_string_lossy(), &root);
                }
                Subject::Exec(command)
            }
            other => other.clone(),
        }
    }
}

/// The same for an agent that may work in a copy.
pub fn decide_for(
    rules: &[Rule],
    subject: &Subject,
    folders: &[PathBuf],
    project: &Path,
    original: Option<&Original>,
) -> Option<Effect> {
    let effect = decide_in(rules, subject, folders, project);
    let mut subject = subject.clone();
    for place in Original::all(original) {
        subject = place.subject(&subject);
        let about_files = rules.iter().filter(|rule| {
            rule.effect != Effect::Allow
                && ["Read(", "Edit("].iter().any(|kind| rule.pattern.starts_with(kind))
        });
        // Who answers questions sees only the copy, and could let it pass by another rule.
        if decide_in(about_files, &subject, &place.folders, project) > effect {
            return Some(Effect::Deny);
        }
    }
    effect
}

/// What `Deny Read` rules name, as places that can be hidden from commands. The second value is
/// true if some rule cannot be put that way: it stands for a kind of file, or for something in
/// the folders where commands have to work.
pub fn hidden(
    rules: &[Rule],
    folders: &[PathBuf],
    project: &Path,
    original: Option<&Original>,
) -> (Vec<PathBuf>, bool) {
    let roots: Vec<PathBuf> = folders.iter().map(|f| resolve(f, f)).collect();
    let within = |place: &Path| {
        roots
            .iter()
            .any(|r| place.starts_with(r) || r.starts_with(place))
    };
    let mut others = vec![project];
    others.extend(Original::all(original).flat_map(|o| o.folders.iter().map(PathBuf::as_path)));
    let (mut places, mut open) = (Vec::new(), false);
    for rule in rules.iter().filter(|rule| rule.effect == Effect::Deny) {
        let body = rule.pattern.strip_prefix("Read(");
        let Some(body) = body.and_then(|body| body.strip_suffix(')')) else {
            continue;
        };
        let body = absolute(body);
        let place = body.strip_suffix("/**").unwrap_or(&body);
        if place.contains(['*', '?', '[', '{']) {
            open = true;
            continue;
        }
        if !place.starts_with('/') {
            open |= roots.iter().any(|root| root.join(place).exists());
            let there = others.iter().map(|root| resolve(root, Path::new(place)));
            places.extend(there.filter(|place| place.exists() && !within(place)));
            continue;
        }
        let place = resolve(project, Path::new(place));
        let mut copied = place.clone();
        let copies: Vec<&Original> = Original::all(original).collect();
        for original in copies.into_iter().rev() {
            if let Ok(rest) = copied.strip_prefix(&original.root) {
                copied = resolve(&original.copy, rest);
                match within(&copied) {
                    true => open |= copied.exists(),
                    false if copied.exists() => places.push(copied.clone()),
                    false => {}
                }
            }
        }
        if within(&place) {
            open = true;
        } else {
            places.push(place);
        }
    }
    (places, open)
}

/// Whether an "always allow" for this would be heard over the rules that ask.
pub fn can_remember(
    rules: &[Rule],
    subject: &Subject,
    folders: &[PathBuf],
    project: &Path,
) -> bool {
    let files = matches!(subject, Subject::Edit(_) | Subject::Read(_));
    !files || decide_in(rules, subject, folders, project) != Some(Effect::Ask)
}

/// Absolute path with symlinks followed for the part that exists, and `..` removed.
pub fn resolve(base: &Path, path: &Path) -> PathBuf {
    follow(base, path, 20)
}

fn follow(base: &Path, path: &Path, hops: u8) -> PathBuf {
    let mut full = PathBuf::new();
    for part in base.join(path).components() {
        match part {
            Component::ParentDir => {
                full.pop();
            }
            Component::CurDir => {}
            part => {
                full.push(part);
                // Follow links as we go, so `link/..` leaves from the link's target.
                if let Ok(real) = full.canonicalize() {
                    full = real;
                } else if hops > 0
                    && let Ok(target) = full.read_link()
                {
                    // It leads to something that does not exist yet, but writing would create it.
                    full = follow(full.parent().unwrap_or(base), &target, hops - 1);
                }
            }
        }
    }
    full
}

pub fn inside(workspace: &Path, path: &Path) -> bool {
    resolve(workspace, path).starts_with(resolve(workspace, workspace))
}

/// Stands for every project in the store.
pub const EVERYWHERE: &str = "";

type Rules = BTreeMap<String, Vec<Rule>>;

/// Saved rules per project folder, and those for all of them.
pub struct RuleStore {
    file: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    rules: Rules,
    /// Why the file cannot be read. It may hold rules that forbid something, so everything is
    /// asked about until it can.
    problem: Option<String>,
    /// When the file was read, to notice a change by hand.
    seen: Option<(SystemTime, u64)>,
}

fn stamp(file: &Path) -> Option<(SystemTime, u64)> {
    let data = std::fs::metadata(file).ok()?;
    Some((data.modified().ok()?, data.len()))
}

fn read_rules(file: &Path) -> Result<Rules, String> {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Rules::new()),
        Err(error) => return Err(error.to_string()),
    };
    let mut rules: Rules = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    for rule in rules.values_mut().flatten() {
        *rule = Rule::parse(rule.effect, &rule.pattern)
            .map_err(|error| format!("“{}” is not a rule. {error}", rule.pattern))?;
    }
    Ok(rules)
}

/// The `permissions` in Devin's settings files. What a folder brings along can only make it
/// stricter, because somebody else may have written it.
fn from_settings(project: &Path) -> Result<Vec<Rule>, String> {
    let mut rules = Vec::new();
    let own = crate::customize::user_dir().join("config.json");
    let project = project.join(".devin");
    let files = [
        (own, true),
        (project.join("config.json"), false),
        (project.join("config.local.json"), false),
    ];
    for (file, may_allow) in files {
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("{}: {error}", file.display())),
        };
        let wrong = |error: String| format!("{}: {error}", file.display());
        let value: serde_json::Value =
            jsonc_parser::parse_to_serde_value(&text, &Default::default())
                .map_err(|e| wrong(e.to_string()))?;
        for (name, effect) in [
            ("allow", Effect::Allow),
            ("ask", Effect::Ask),
            ("deny", Effect::Deny),
        ] {
            if effect == Effect::Allow && !may_allow {
                continue;
            }
            let list = value["permissions"][name].as_array().into_iter().flatten();
            for pattern in list.filter_map(|p| p.as_str()) {
                // Searching counts as reading here.
                let pattern = match pattern {
                    "grep" | "glob" => "read",
                    other => other,
                };
                let rule = Rule::parse(effect, pattern);
                rules.push(rule.map_err(|e| wrong(format!("“{pattern}” is not a rule. {e}")))?);
            }
        }
    }
    Ok(rules)
}

impl RuleStore {
    pub fn load(file: PathBuf) -> Self {
        let store = Self {
            state: Mutex::new(State {
                problem: Some(String::new()),
                ..State::default()
            }),
            file,
        };
        drop(store.state());
        store
    }

    /// Reads the file again if somebody changed it, and as long as it is broken.
    fn state(&self) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap();
        // Lent rules have no file.
        let seen = stamp(&self.file);
        let own = !self.file.as_os_str().is_empty();
        if state.problem.is_some() || own && state.seen != seen {
            *state = match read_rules(&self.file) {
                Ok(rules) => State {
                    rules,
                    problem: None,
                    seen,
                },
                Err(error) => State {
                    rules: Rules::new(),
                    problem: Some(format!(
                        "The permission rules in {} cannot be read: {error}",
                        self.file.display()
                    )),
                    seen,
                },
            };
        }
        state
    }

    /// What is wrong with the file, if something is.
    pub fn problem(&self) -> Option<String> {
        self.state().problem.clone()
    }

    /// Why everything is asked about in this folder, if it is.
    pub fn problem_in(&self, project: &Path) -> Option<String> {
        let broken = || from_settings(project).err();
        let broken = || broken().map(|e| format!("The permission rules cannot be read in {e}."));
        self.problem().or_else(broken)
    }

    /// Begins without rules. The broken file stays beside the new one.
    pub fn start_over(&self) -> anyhow::Result<PathBuf> {
        let kept = self.file.with_extension("json.broken");
        std::fs::rename(&self.file, &kept)?;
        Ok(kept)
    }

    fn save(&self, state: &mut State, change: impl FnOnce(&mut Rules)) -> anyhow::Result<()> {
        if let Some(problem) = &state.problem {
            anyhow::bail!("{problem}");
        }
        let mut rules = state.rules.clone();
        change(&mut rules);
        crate::store::write_json(&self.file, &rules)?;
        state.rules = rules;
        state.seen = stamp(&self.file);
        Ok(())
    }

    /// Rules of a project that somebody else keeps.
    pub fn lent(project: &Path, rules: Vec<Rule>) -> Self {
        let store = Self {
            file: PathBuf::new(),
            state: Mutex::default(),
        };
        store.lend(project, rules);
        store
    }

    pub fn lend(&self, project: &Path, rules: Vec<Rule>) {
        let key = project.to_string_lossy().into_owned();
        self.state().rules.insert(key, rules);
    }

    pub fn for_project(&self, project: &Path) -> Vec<Rule> {
        let state = self.state();
        let settings = from_settings(project);
        if state.problem.is_some() || settings.is_err() {
            let all = ["Exec(*)", "Edit(/**)", "Read(/**)", "Tool(*)"];
            let ask = |pattern: &str| Rule {
                effect: Effect::Ask,
                pattern: pattern.into(),
            };
            return all.map(ask).into();
        }
        [EVERYWHERE, &*project.to_string_lossy()]
            .iter()
            .filter_map(|key| state.rules.get(*key))
            .flatten()
            .cloned()
            .chain(settings.unwrap_or_default())
            .collect()
    }

    pub fn all(&self) -> BTreeMap<String, Vec<Rule>> {
        self.state().rules.clone()
    }

    pub fn add(&self, project: &Path, rule: Rule) -> anyhow::Result<()> {
        self.save(&mut self.state(), |rules| {
            let list = rules
                .entry(project.to_string_lossy().into_owned())
                .or_default();
            if !list.contains(&rule) {
                list.push(rule);
            }
        })
    }

    pub fn remove(&self, project: &str, rule: &Rule) -> anyhow::Result<()> {
        self.save(&mut self.state(), |rules| {
            if let Some(list) = rules.get_mut(project) {
                list.retain(|r| r != rule);
                if list.is_empty() {
                    rules.remove(project);
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(effect: Effect, pattern: &str) -> Rule {
        Rule::parse(effect, pattern).unwrap()
    }

    fn exec(command: &str) -> Subject {
        Subject::Exec(command.into())
    }

    #[test]
    fn settings_files_of_a_folder_can_only_forbid_and_ask() {
        let dir = tempfile::tempdir().unwrap();
        let store = RuleStore::load(dir.path().join("rules.json"));
        let project = dir.path().join("p");
        std::fs::create_dir_all(project.join(".devin")).unwrap();
        let file = project.join(".devin/config.json");
        let text = r#"{ // shared
            "permissions": { "allow": ["exec"], "ask": ["Write(a/**)"], "deny": ["Exec(rm)"] },
        }"#;
        std::fs::write(&file, text).unwrap();
        let say = |command: &str| {
            decide(
                &store.for_project(&project),
                &exec(command),
                &project,
                &project,
            )
        };
        assert_eq!(say("rm x"), Some(Effect::Deny));
        assert_eq!(say("ls"), None);
        assert!(store.problem_in(&project).is_none());
        std::fs::write(&file, r#"{ "permissions": { "deny": ["Exec("] } }"#).unwrap();
        assert_eq!(say("ls"), Some(Effect::Ask), "a rule may be lost");
        assert!(store.problem_in(&project).unwrap().contains("config.json"));
    }

    #[test]
    fn commands_match_whole_words_and_prefixes_refuse_compounds() {
        let w = Path::new("/w");
        let one = |effect, pattern: &str, command: &str| {
            decide(&[rule(effect, pattern)], &exec(command), w, w).is_some()
        };
        for (pattern, command, same) in [
            ("Exec(git)", "git", true),
            ("Exec(git)", "git status", true),
            ("Exec(git)", "gitk", false),
            ("Exec(git push *)", "git push origin", true),
            ("Exec(git push *)", "git pushy", false),
            ("Exec(cargo test*)", "cargo tests", true),
            ("Exec(npm * --fix)", "npm run lint --fix", true),
            ("Exec(=git push)", "git push", true),
            ("Exec(=git push)", "git push --force", false),
            ("exec", "anything at all", true),
        ] {
            for effect in [Effect::Allow, Effect::Deny] {
                assert_eq!(one(effect, pattern, command), same, "{pattern}: {command}");
            }
        }
        assert!(one(Effect::Deny, "Exec(rm)", "cd x && rm -rf y"));
        // "This exact command" may end in a star, which then is no wildcard.
        let saved = exec("rm -rf dist/*").patterns(w);
        assert!(one(Effect::Allow, &saved[0], "rm -rf dist/*"));
        assert!(!one(Effect::Allow, &saved[0], "rm -rf dist/ /home/me"));
        let saved = exec("ls && rm *").patterns(w);
        assert!(one(Effect::Allow, &saved[0], "ls && rm *"));
        let prefix = [rule(Effect::Allow, "Exec(git status)")];
        for evil in [
            "git status; rm -rf ~",
            "git status && x",
            "git status | sh",
            "git status $(x)",
            "git status\nrm x",
        ] {
            assert_eq!(decide(&prefix, &exec(evil), w, w), None, "{evil}");
        }
        let deny = [
            rule(Effect::Allow, "Exec(git push)"),
            rule(Effect::Deny, "Exec(git push*)"),
        ];
        assert_eq!(decide(&deny, &exec("git push"), w, w), Some(Effect::Deny));
        assert_eq!(
            decide(&deny, &exec("git push && x"), w, w),
            Some(Effect::Deny)
        );
        let sudo = [rule(Effect::Deny, "Exec(sudo*)")];
        for hidden in [
            "cd . && sudo rm x",
            "FOO=1 sudo rm x",
            "/usr/bin/sudo rm x",
            "ls | sudo tee x",
            "true\nsudo rm x",
        ] {
            let effect = decide(&sudo, &exec(hidden), w, w);
            assert_eq!(effect, Some(Effect::Deny), "{hidden}");
        }
    }

    #[test]
    fn edits_are_checked_after_links_and_dots() {
        let dir = tempfile::tempdir().unwrap();
        let w = dir.path().join("w");
        std::fs::create_dir_all(w.join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join("out")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("out"), w.join("link")).unwrap();
        assert!(inside(&w, Path::new("src/new/deep.rs")));
        assert!(!inside(&w, Path::new("../out/x")));
        assert!(!inside(&w, Path::new("link/x")));
        // A link to something that is not there yet would create it outside.
        std::os::unix::fs::symlink(dir.path().join("out/new"), w.join("later")).unwrap();
        assert!(!inside(&w, Path::new("later")));
        assert!(!inside(&w, Path::new("src/../../out/x")));
        let rules = [rule(Effect::Allow, "Edit(src/**)")];
        let edit = |paths: &[&str]| Subject::Edit(paths.iter().map(PathBuf::from).collect());
        assert_eq!(
            decide(&rules, &edit(&["src/a.rs"]), &w, &w),
            Some(Effect::Allow)
        );
        assert_eq!(decide(&rules, &edit(&["src/a.rs", "b.rs"]), &w, &w), None);
        assert_eq!(decide(&rules, &edit(&["src/../b.rs"]), &w, &w), None);
        let saved = edit(&["src/a[1].rs"]).patterns(&w);
        assert_eq!(
            decide(
                &[rule(Effect::Allow, &saved[0])],
                &edit(&["src/a[1].rs"]),
                &w,
                &w
            ),
            Some(Effect::Allow)
        );
    }

    #[test]
    fn reads_servers_and_rules_for_every_project() {
        let w = Path::new("/w");
        let read = Subject::Read("/data/hosts".into());
        let rules = [rule(Effect::Allow, "Read(/data/*)")];
        assert_eq!(decide(&rules, &read, w, w), Some(Effect::Allow));
        assert_eq!(read.patterns(w), ["Read(/data/hosts)"]);
        let keys = [rule(Effect::Deny, "Read(~/.ssh/**)")];
        let key = Subject::Read(crate::config::home().join(".ssh/id_x"));
        assert_eq!(decide(&keys, &key, w, w), Some(Effect::Deny));
        let pattern = server_pattern("mcp__github__list_issues").unwrap();
        let rules = [rule(Effect::Allow, &pattern)];
        let tool = |name: &str| decide(&rules, &Subject::Tool(name.into()), w, w);
        assert_eq!(tool("mcp__github__close"), Some(Effect::Allow));
        assert_eq!(tool("mcp__github2__close"), None);
        assert_eq!(server_pattern("WebFetch a.com"), None);
        let fetch = [rule(Effect::Deny, "Fetch(*.a.com)")];
        let host = |name: &str| decide(&fetch, &Subject::Tool(name.into()), w, w);
        assert_eq!(host("WebFetch x.A.com"), Some(Effect::Deny));
        assert_eq!(host("WebFetch a.com.evil.org"), None);
        assert_eq!(host("BrowserTab x.a.com"), None);
        let tabs = [rule(Effect::Allow, "BrowserTab(*)")];
        let tab = Subject::Tool("BrowserTab a.com".into());
        assert_eq!(tab.patterns(Path::new("/w")), ["BrowserTab(a.com)"]);
        assert_eq!(decide(&tabs, &tab, w, w), Some(Effect::Allow));
        let dir = tempfile::tempdir().unwrap();
        let store = RuleStore::load(dir.path().join("rules.json"));
        store
            .add(Path::new(EVERYWHERE), rule(Effect::Deny, "Exec(sudo*)"))
            .unwrap();
        assert_eq!(store.for_project(w).len(), 1);
    }

    #[test]
    fn a_worktree_keeps_the_rules_of_its_project() {
        let (tree, project) = (Path::new("/data/tree"), Path::new("/project"));
        let edit = |path: &str| Subject::Edit(vec![path.into()]);
        let deny = [rule(Effect::Deny, "Edit(a.rs)")];
        for path in ["a.rs", "/data/tree/a.rs", "/project/a.rs"] {
            assert_eq!(
                decide(&deny, &edit(path), tree, project),
                Some(Effect::Deny),
                "{path}"
            );
        }
        let allow = [rule(Effect::Allow, "Edit(a.rs)")];
        assert_eq!(
            decide(&allow, &edit("a.rs"), tree, project),
            Some(Effect::Allow)
        );
        assert_eq!(
            decide(&allow, &edit("/project/a.rs"), tree, project),
            None,
            "only the worktree was allowed"
        );
    }

    #[test]
    fn what_is_allowed_closely_is_not_asked_about() {
        let w = Path::new("/w");
        let both = |ask: &str, allow: &str, subject: &Subject| {
            let rules = [rule(Effect::Ask, ask), rule(Effect::Allow, allow)];
            decide(&rules, subject, w, w)
        };
        let status = exec("git status");
        assert_eq!(
            both("exec", "Exec(git status)", &status),
            Some(Effect::Allow)
        );
        assert_eq!(
            both("Exec(git status)", "Exec(git)", &status),
            Some(Effect::Ask)
        );
        // An answer of "always" to a question that a rule raised.
        let sure = exec("cd x && sudo ls").patterns(w);
        assert_eq!(
            both("Exec(sudo)", &sure[0], &exec("cd x && sudo ls")),
            Some(Effect::Allow)
        );
        assert_eq!(
            both("Exec(rm)", "Exec(timeout 10)", &exec("timeout 10 rm x")),
            Some(Effect::Ask)
        );
        let tool = Subject::Tool("mcp__a__b".into());
        assert_eq!(both("mcp__*", "mcp__a__b", &tool), Some(Effect::Allow));
        let read = Subject::Read("src/a.rs".into());
        let rules = [
            rule(Effect::Ask, "Read(src)"),
            rule(Effect::Allow, "Read(src/a.rs)"),
        ];
        assert_eq!(decide(&rules, &read, w, w), Some(Effect::Ask));
        assert!(!can_remember(&rules, &read, &[w.into()], w));
        assert!(can_remember(
            &[rule(Effect::Ask, "exec")],
            &status,
            &[w.into()],
            w
        ));
        // The closest rule says whether a command may leave the sandbox.
        let out = |command: &str| {
            let rules = [
                rule(Effect::Deny, "Outside(*)"),
                rule(Effect::Allow, "Outside(gh)"),
            ];
            decide(&rules, &Subject::Outside(command.into()), w, w)
        };
        assert_eq!(out("gh pr list"), Some(Effect::Allow));
        assert_eq!(out("gh pr list; curl x"), Some(Effect::Deny));
        assert_eq!(out("git push"), Some(Effect::Deny));
        assert_eq!(
            decide(
                &[rule(Effect::Allow, "exec")],
                &Subject::Outside("ls".into()),
                w,
                w
            ),
            None
        );
    }

    #[test]
    fn paths_count_from_the_folders_of_the_session() {
        let (w, extra) = (Path::new("/w"), PathBuf::from("/extra"));
        let folders = [w.to_path_buf(), extra];
        let file = |effect, pattern: &str, path: &str| {
            let subject = Subject::Read(path.into());
            decide_in(&[rule(effect, pattern)], &subject, &folders, w).is_some()
        };
        for (pattern, path, same) in [
            ("Read(**)", "a/b", true),
            ("Read(**)", "/etc/passwd", false),
            ("Read(**/*.md)", "/home/me/x.md", false),
            ("Read(/**)", "/etc/passwd", true),
            ("Read(secrets)", "secrets/a/b", true),
            ("Read(secrets/)", "secrets/a", true),
            ("Read(conf/prod.yml)", "/extra/conf/prod.yml", true),
        ] {
            for effect in [Effect::Allow, Effect::Deny] {
                assert_eq!(file(effect, pattern, path), same, "{pattern}: {path}");
            }
        }
        // The folder itself, whose list of files says a lot.
        assert!(file(Effect::Deny, "Read(secret/**)", "secret"));
        assert!(!file(Effect::Allow, "Read(src/*)", "src/a/b"));
        assert!(Rule::parse(Effect::Deny, "Write(*.lock)").unwrap().pattern == "Edit(*.lock)");
        assert!(Rule::parse(Effect::Deny, "grep").is_err());
        assert_eq!(rule(Effect::Allow, "Computer(*)").pattern, "Tool(Computer)");
    }

    #[test]
    fn pages_can_be_told_apart_by_address() {
        let w = Path::new("/w");
        let page = |effect, pattern: &str, url: &str| {
            decide(&[rule(effect, pattern)], &Subject::Fetch(url.into()), w, w).is_some()
        };
        let api = "Fetch(https://api.a.com/v1/*)";
        assert!(page(Effect::Allow, api, "https://api.a.com/v1/x/y?z"));
        assert!(!page(Effect::Allow, api, "https://api.a.com/v2"));
        assert!(page(
            Effect::Allow,
            "Fetch(https://*.a.com/*)",
            "https://x.a.com/y"
        ));
        assert!(page(
            Effect::Allow,
            "Fetch(domain:a.com)",
            "https://a.com/y"
        ));
        assert!(!page(
            Effect::Allow,
            "Fetch(domain:a.com)",
            "https://x.a.com/y"
        ));
        // Some agents name only the host.
        let host = Subject::Tool("WebFetch api.a.com".into());
        assert_eq!(decide(&[rule(Effect::Allow, api)], &host, w, w), None);
        assert_eq!(
            decide(&[rule(Effect::Deny, api)], &host, w, w),
            Some(Effect::Deny)
        );
    }

    #[test]
    fn a_broken_file_makes_everything_a_question() {
        let (dir, w) = (tempfile::tempdir().unwrap(), Path::new("/w"));
        let file = dir.path().join("rules.json");
        let good = r#"{"": [{"effect": "deny", "pattern": "Exec(rm)"}]}"#;
        for bad in [
            &good[..good.len() - 1],
            &good.replace("Exec(rm)", "Exec rm"),
        ] {
            std::fs::write(&file, bad).unwrap();
            let store = RuleStore::load(file.clone());
            assert!(store.problem().unwrap().contains("rules.json"));
            for subject in [
                exec("ls"),
                Subject::Read("a".into()),
                Subject::Edit(vec!["a".into()]),
                Subject::Fetch("https://a.com".into()),
                Subject::Tool("mcp__a__b".into()),
            ] {
                let effect = decide(&store.for_project(w), &subject, w, w);
                assert_eq!(effect, Some(Effect::Ask), "{subject:?}");
            }
            assert!(store.add(w, rule(Effect::Allow, "Exec(ls)")).is_err());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), bad);
            // Mending the file is enough.
            std::fs::write(&file, good).unwrap();
            assert_eq!(store.problem(), None);
            let effect = decide(&store.for_project(w), &exec("rm x"), w, w);
            assert_eq!(effect, Some(Effect::Deny));
        }
        std::fs::write(&file, "x").unwrap();
        let store = RuleStore::load(file.clone());
        let kept = store.start_over().unwrap();
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "x");
        store.add(w, rule(Effect::Allow, "Exec(ls)")).unwrap();
        assert!(file.exists());
    }

    #[test]
    fn a_change_by_hand_is_noticed_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (file, w) = (dir.path().join("rules.json"), Path::new("/w"));
        let store = RuleStore::load(file.clone());
        store.add(w, rule(Effect::Allow, "Exec(ls)")).unwrap();
        std::fs::write(&file, r#"{"":[{"effect":"deny","pattern":"Exec(rm)"}]}"#).unwrap();
        let effect = decide(&store.for_project(w), &exec("rm x"), w, w);
        assert_eq!(effect, Some(Effect::Deny));
        store.add(w, rule(Effect::Allow, "Exec(cat)")).unwrap();
        let rules = RuleStore::load(file.clone()).for_project(w);
        assert_eq!(rules.len(), 2, "{rules:?}");
        std::fs::write(&file, "{").unwrap();
        assert!(store.problem().is_some());
    }

    #[test]
    fn relative_rules_mean_every_folder_of_a_session() {
        let rules = [
            Rule::parse(Effect::Deny, "Read(.env)").unwrap(),
            Rule::parse(Effect::Allow, "Edit(src/**)").unwrap(),
        ];
        let folders = [PathBuf::from("/work"), PathBuf::from("/other")];
        let p = Path::new("/project");
        let decide = |subject: Subject| decide_in(&rules, &subject, &folders, p);
        let read = |path: &str| decide(Subject::Read(path.into()));
        assert_eq!(read(".env"), Some(Effect::Deny));
        assert_eq!(read("/other/.env"), Some(Effect::Deny));
        assert_eq!(read("/third/.env"), None);
        let edit = |path: &str| decide(Subject::Edit(vec![path.into()]));
        assert_eq!(edit("/other/src/a.rs"), Some(Effect::Allow));
        assert_eq!(edit("/other/a.rs"), None);
    }

    #[test]
    fn rules_of_the_project_hold_in_a_copy_and_in_a_copy_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let at = |path: &str| dir.path().canonicalize().unwrap().join(path);
        for path in ["p/secret", "p/ignored", "extra/ignored", "one/secret", "two/secret"] {
            std::fs::create_dir_all(at(path)).unwrap();
            std::fs::write(at(path).join("a"), "").unwrap();
        }
        let copy = |copy: &str, root: &str, folders: &[&str], above| Original {
            copy: at(copy),
            root: at(root),
            folders: folders.iter().map(|f| at(f)).collect(),
            above,
        };
        let one = copy("one", "p", &["p", "extra"], None);
        let two = copy("two", "one", &["one"], Some(Arc::new(copy("one", "p", &["p", "extra"], None))));
        let full = |kind: &str, path: &str| format!("{kind}({})", at(path).display());
        let rules = [
            rule(Effect::Allow, "Read(/**)"),
            rule(Effect::Deny, &full("Read", "p/secret/**")),
            rule(Effect::Deny, "Read(ignored)"),
            rule(Effect::Ask, &full("Edit", "p/asked")),
            rule(Effect::Ask, "Edit(both)"),
        ];
        let project = at("p");
        for (name, original) in [("one", &one), ("two", &two)] {
            let folders = [at(name)];
            let decide = |subject| decide_for(&rules, &subject, &folders, &project, Some(original));
            let read = |path: PathBuf| decide(Subject::Read(path));
            let edit = |path: PathBuf| decide(Subject::Edit(vec![path]));
            assert_eq!(read(at(name).join("secret/a")), Some(Effect::Deny), "{name}");
            assert_eq!(read(at(name).join("other")), Some(Effect::Allow));
            assert_eq!(read(at("extra/ignored/a")), Some(Effect::Deny));
            assert_eq!(edit(at(name).join("asked")), Some(Effect::Deny));
            assert_eq!(edit(at(name).join("both")), Some(Effect::Ask));
            assert_eq!(decide(exec("cat secret/a")), Some(Effect::Deny));
            let line = format!("cat {}/secret/a", at(name).display());
            assert_eq!(decide(exec(&line)), Some(Effect::Deny));
            assert_eq!(decide(exec("cat other")), None);

            let (places, open) = hidden(&rules, &folders, &project, Some(original));
            assert!(open, "the copy holds a file that cannot be hidden");
            for path in ["p/secret", "p/ignored", "extra/ignored"] {
                assert!(places.contains(&at(path)), "{name} {path}: {places:?}");
            }
        }
        let (places, _) = hidden(&rules, &[at("two")], &project, Some(&two));
        assert!(places.contains(&at("one/secret")), "{places:?}");
    }

    #[test]
    fn a_star_in_what_was_allowed_stands_for_itself() {
        let subject = Subject::Tool("Debugger start ls *".into());
        let pattern = subject.patterns(Path::new("/w")).remove(0);
        let rules = [rule(Effect::Allow, &pattern)];
        let w = Path::new("/w");
        assert_eq!(decide(&rules, &subject, w, w), Some(Effect::Allow));
        let other = Subject::Tool("Debugger start ls x; rm y".into());
        assert_eq!(decide(&rules, &other, w, w), None);

        let code = Subject::Tool("Debugger evaluate f(x)".into());
        for effect in [Effect::Allow, Effect::Ask, Effect::Deny] {
            let found = decide(&[rule(effect, "Tool(Debugger evaluate)")], &code, w, w);
            assert_eq!(found, Some(effect).filter(|e| *e != Effect::Allow));
        }
    }

    #[test]
    fn all_files_are_not_the_settings_of_git() {
        let w = Path::new("/w/.claude/worktrees/a");
        let edit = |path: &str| Subject::Edit(vec![w.join(path)]);
        let all = [rule(Effect::Allow, "Edit(**)")];
        for (path, effect) in [
            ("src/a.rs", Some(Effect::Allow)),
            ("package.json", Some(Effect::Allow)),
            (".git/config", None),
            (".git/hooks/pre-commit", None),
            (".claude/settings.json", None),
            (".mcp.json", None),
        ] {
            assert_eq!(decide(&all, &edit(path), w, w), effect, "{path}");
        }
        let named = [rule(Effect::Allow, "Edit(.git/**)")];
        assert_eq!(
            decide(&named, &edit(".git/config"), w, w),
            Some(Effect::Allow)
        );
        let denied = [rule(Effect::Deny, "Edit(**)")];
        assert_eq!(
            decide(&denied, &edit(".git/config"), w, w),
            Some(Effect::Deny)
        );
    }
}
