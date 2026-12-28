use crate::config::{find_program, search_path};
use crate::debug::plan;
use crate::host;
use crate::process::{GroupGuard, signal_group};
use anyhow::{Context as _, Result, bail, ensure};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::watch;

const MOST_OUTPUT: usize = 1_000_000;
const MOST_SAID: usize = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Case {
    /// How the runner is told to run this one alone.
    pub id: String,
    /// The file or the module, then what is around the test in it.
    pub path: Vec<String>,
    pub name: String,
    pub outcome: Outcome,
    pub seconds: Option<f64>,
    pub said: String,
    pub place: Option<(PathBuf, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub running: bool,
    pub command: String,
    pub cases: Vec<Case>,
    pub error: Option<String>,
    pub seconds: f64,
    /// Which run this is.
    pub number: u64,
}

impl Look {
    pub fn count(&self, outcome: Outcome) -> usize {
        self.cases.iter().filter(|case| case.outcome == outcome).count()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kit {
    Pytest,
    /// Also what Django makes of it.
    Unittest,
    Cargo,
    Go,
    Node,
    Vitest,
    Jest,
    Playwright,
}

impl Kit {
    /// Its results are read from what it prints, and not from a report at the end.
    fn is_read_live(self) -> bool {
        matches!(self, Kit::Cargo | Kit::Go | Kit::Unittest)
    }

    fn printed(self, text: &str, folder: &Path) -> Vec<Case> {
        match self {
            Kit::Go => from_go(text, folder),
            Kit::Unittest => from_unittest(text, folder),
            _ => from_cargo(text, folder),
        }
    }
}

fn kit(words: &[String]) -> Result<Kit> {
    let has = |word: &str| words.iter().any(|w| w == word);
    let first = words.first().map(String::as_str).unwrap_or_default();
    let name = first.rsplit(['/', '\\']).next().unwrap_or(first);
    let ends = |end: &str| words.iter().any(|w| w.rsplit('/').next() == Some(end));
    Ok(match name {
        "cargo" if has("test") || has("t") => Kit::Cargo,
        "go" if has("test") => Kit::Go,
        "node" if has("--test") => Kit::Node,
        _ if has("vitest") => Kit::Vitest,
        _ if has("jest") => Kit::Jest,
        _ if has("playwright") => Kit::Playwright,
        _ if has("pytest") || has("py.test") => Kit::Pytest,
        _ if has("unittest") || (ends("manage.py") && has("test")) => Kit::Unittest,
        _ => bail!(
            "“{}” is no test command that is known here. pytest, unittest, cargo, go, node, vitest, \
             jest and playwright work.",
            words.join(" ")
        ),
    })
}

/// The words to start, which also write a report for us.
fn with_report(kit: Kit, mut words: Vec<String>, folder: &Path, report: &Path) -> Vec<String> {
    let file = report.display();
    let after = |words: &[String], names: &[&str]| {
        words.iter().position(|w| names.contains(&w.as_str())).map_or(words.len(), |at| at + 1)
    };
    let (at, more) = match kit {
        Kit::Pytest => {
            if matches!(words[0].as_str(), "python" | "python3") {
                words[0] = plan::python(folder);
            } else if matches!(words[0].as_str(), "pytest" | "py.test") {
                words.splice(..1, [plan::python(folder), "-m".into(), "pytest".into()]);
            }
            let more = vec![format!("--junitxml={file}"), "-o".into(), "junit_family=xunit1".into()];
            (after(&words, &["pytest"]), more)
        }
        Kit::Unittest => {
            if matches!(words[0].as_str(), "python" | "python3") {
                words[0] = plan::python(folder);
            }
            (after(&words, &["unittest", "test"]), vec!["-v".into()])
        }
        Kit::Go => (after(&words, &["test"]), vec!["-json".into()]),
        Kit::Playwright => (after(&words, &["test"]), vec!["--reporter=list,junit".into()]),
        Kit::Cargo => {
            let more = match words.iter().any(|w| w == "--no-fail-fast") {
                true => vec![],
                false => vec!["--no-fail-fast".into()],
            };
            (after(&words, &["test", "t"]), more)
        }
        Kit::Node => {
            let more = [
                "--test-reporter=junit".into(),
                format!("--test-reporter-destination={file}"),
                "--test-reporter=spec".into(),
                "--test-reporter-destination=stdout".into(),
            ];
            (after(&words, &["--test"]), more.into())
        }
        Kit::Vitest => {
            let more = [
                "--reporter=default".into(),
                "--reporter=junit".into(),
                format!("--outputFile.junit={file}"),
            ];
            let at = after(&words, &["run"]).min(words.len());
            (at, more.into())
        }
        Kit::Jest => {
            (after(&words, &["jest"]), vec!["--json".into(), format!("--outputFile={file}")])
        }
    };
    words.splice(at..at, more);
    words
}

fn quoted(word: &str) -> String {
    shlex::try_quote(word).map_or(word.into(), |word| word.into_owned())
}

/// The command for all tests of a folder.
pub fn all(folder: &Path) -> Vec<String> {
    let has = |name: &str| folder.join(name).is_file();
    let mut found = Vec::new();
    if has("Cargo.toml") {
        found.push("cargo test");
    }
    if has("go.mod") {
        found.push("go test ./...");
    }
    let names = |dir: &str| {
        let entries = std::fs::read_dir(folder.join(dir)).into_iter().flatten().flatten();
        entries.map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>()
    };
    let tests: Vec<_> = ["", "tests", "test"].into_iter().flat_map(names).collect();
    let package = std::fs::read_to_string(folder.join("package.json")).unwrap_or_default();
    let known = [
        ("\"vitest\"", "npx vitest run"),
        ("\"jest\"", "npx jest"),
        ("\"@playwright/test\"", "npx playwright test"),
    ];
    let known = known.iter().filter(|(name, _)| package.contains(name)).map(|(_, command)| *command);
    let known: Vec<_> = known.collect();
    if known.is_empty() && tests.iter().any(|name| name.contains(".test.")) {
        found.push("node --test");
    }
    found.extend(known);
    let python = |name: &String| {
        name.ends_with(".py") && (name.starts_with("test_") || name.ends_with("_test.py"))
    };
    let set_up = ["pytest.ini", "conftest.py", "tox.ini"].iter().any(|name| has(name));
    if has("manage.py") && !set_up {
        found.push("python manage.py test");
    } else if set_up || tests.iter().any(python) {
        found.push("python -m pytest");
    }
    found.into_iter().map(String::from).collect()
}

/// The command that runs only these again.
pub fn again(command: &str, cases: &[&Case]) -> Option<String> {
    let words = shlex::split(command)?;
    let kit = kit(&words).ok()?;
    if cases.is_empty() {
        return None;
    }
    let join = |words: Vec<String>| {
        let mut words: Vec<_> = words.iter().map(|word| quoted(word)).collect();
        words.dedup();
        words.join(" ")
    };
    let ids = join(cases.iter().map(|case| case.id.clone()).collect());
    let pattern = |start: &str, end: &str| {
        let mut names: Vec<_> = cases.iter().map(|case| regex::escape(&case.name)).collect();
        names.sort();
        names.dedup();
        quoted(&format!("{start}({}){end}", names.join("|")))
    };
    let mut files: Vec<_> = cases.iter().filter_map(|case| case.path.first().cloned()).collect();
    files.sort();
    let files = join(files);
    let runner = |name: &str| {
        let at = words.iter().position(|word| word.ends_with(name)).unwrap_or(0);
        join(words[..=at].to_vec())
    };
    Some(match kit {
        Kit::Pytest => format!("python -m pytest {ids}"),
        Kit::Unittest if words.iter().any(|word| word.ends_with("manage.py")) => {
            format!("{} test {ids}", runner("manage.py"))
        }
        Kit::Unittest => format!("python -m unittest {ids}"),
        Kit::Cargo => format!("cargo test -- {ids} --exact"),
        Kit::Go => {
            // A part of a test runs with the whole of it.
            let mut names: Vec<_> = cases.iter().map(|c| regex::escape(c.path.get(1).unwrap_or(&c.name))).collect();
            names.sort();
            names.dedup();
            format!("go test -run {} {files}", quoted(&format!("^({})$", names.join("|"))))
        }
        Kit::Node => format!("node --test --test-name-pattern={} {files}", pattern("^", "$")),
        Kit::Vitest => format!("npx vitest run -t {} {files}", pattern("", "")),
        Kit::Jest => format!("npx jest -t {} {files}", pattern("", "")),
        Kit::Playwright => format!("npx playwright test -g {} {files}", pattern("", "$")),
    })
}

fn cut(text: &str) -> String {
    let mut from = text.len().saturating_sub(MOST_SAID);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    text[from..].trim_matches('\n').to_owned()
}

/// The last place in a report that is in this file, or the first in the folder.
fn place_in(said: &str, folder: &Path, file: Option<&Path>) -> Option<(PathBuf, u32)> {
    static PLACE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?m)(?:^|[\s(@'"]|file://)([^\s:()'"]+\.[A-Za-z]{1,4}):(\d+)"#).unwrap()
    });
    let found = PLACE.captures_iter(said).filter_map(|found| {
        let path = folder.join(&found[1]);
        let line = found[2].parse().ok().filter(|line| *line > 0)?;
        (path.starts_with(folder) && path.is_file()).then_some((path, line))
    });
    let found: Vec<_> = found.take(200).collect();
    let own = file.and_then(|file| found.iter().rfind(|(path, _)| path == file));
    own.or(found.first()).cloned()
}

fn from_junit(text: &str, kit: Kit, folder: &Path) -> Result<Vec<Case>> {
    let options = roxmltree::ParsingOptions { allow_dtd: false, ..Default::default() };
    let text: String = text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t' | '\r')).collect();
    let document = roxmltree::Document::parse_with_options(&text, options)?;
    let cases = document.descendants().filter(|node| node.has_tag_name("testcase"));
    Ok(cases
        .map(|node| {
            let of = |name: &str| node.attribute(name).unwrap_or_default();
            let suite = node.parent().and_then(|suite| suite.attribute("name")).unwrap_or_default();
            let file = match kit {
                Kit::Vitest | Kit::Playwright => suite,
                _ => of("file"),
            };
            let short = Path::new(file).strip_prefix(folder).unwrap_or(Path::new(file));
            let file = short.to_string_lossy().into_owned();
            let mut path = vec![file.clone()];
            let mut name = of("name").to_owned();
            match kit {
                Kit::Pytest => {
                    let module = file.trim_end_matches(".py").replace(['/', '\\'], ".");
                    let inner = of("classname").strip_prefix(&*module).unwrap_or_default();
                    path.extend(inner.split('.').filter(|p| !p.is_empty()).map(str::to_owned));
                }
                Kit::Vitest | Kit::Playwright => {
                    let sign = if kit == Kit::Vitest { " > " } else { " › " };
                    let mut parts: Vec<_> = name.split(sign).map(str::to_owned).collect();
                    name = parts.pop().unwrap_or_default();
                    path.extend(parts);
                }
                _ => {
                    let mut around: Vec<_> = node
                        .ancestors()
                        .filter(|node| node.has_tag_name("testsuite"))
                        .filter_map(|node| node.attribute("name").map(str::to_owned))
                        .collect();
                    around.reverse();
                    path.extend(around);
                }
            }
            let child = |names: &[&str]| node.children().find(|c| names.contains(&c.tag_name().name()));
            let bad = child(&["failure", "error"]);
            let outcome = match (bad.is_some(), child(&["skipped"]).is_some()) {
                (true, _) => Outcome::Failed,
                (_, true) => Outcome::Skipped,
                _ => Outcome::Passed,
            };
            let mut said = String::new();
            for part in node.children().filter(|c| c.is_element()) {
                let text = part.text().unwrap_or_default().trim_matches('\n');
                let text = if text.trim().is_empty() { part.attribute("message").unwrap_or_default() } else { text };
                match part.tag_name().name() {
                    "system-out" => said += "\nPrinted:\n",
                    "system-err" => said += "\nPrinted as errors:\n",
                    "skipped" if text == "true" => continue,
                    _ => {}
                }
                said += text;
                said += "\n";
            }
            let whole = folder.join(&file);
            let own = whole.is_file().then_some(&*whole);
            let place = bad.is_some().then(|| place_in(&said, folder, own)).flatten().or_else(|| {
                // pytest counts these from 0.
                let line = of("line").parse::<u32>().unwrap_or(0) + 1;
                own.map(|file| (file.to_owned(), line))
            });
            let id = path.iter().chain([&name]).cloned().collect::<Vec<_>>().join("::");
            Case {
                id,
                path,
                name,
                outcome,
                seconds: of("time").parse().ok(),
                said: cut(&said),
                place,
            }
        })
        .collect())
}

fn from_jest(text: &str, folder: &Path) -> Result<Vec<Case>> {
    let report: Value = serde_json::from_str(text)?;
    let mut all = Vec::new();
    for file in report["testResults"].as_array().into_iter().flatten() {
        let whole = PathBuf::from(file["name"].as_str().unwrap_or_default());
        let short = whole.strip_prefix(folder).unwrap_or(&whole).to_string_lossy().into_owned();
        for test in file["assertionResults"].as_array().into_iter().flatten() {
            let words = |key: &str| {
                let words = test[key].as_array().into_iter().flatten();
                words.filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>()
            };
            let name = test["title"].as_str().unwrap_or_default().to_owned();
            let path: Vec<_> = [short.clone()].into_iter().chain(words("ancestorTitles")).collect();
            let said = words("failureMessages").join("\n");
            let line = test["location"]["line"].as_u64().unwrap_or(1) as u32;
            all.push(Case {
                id: path.iter().chain([&name]).cloned().collect::<Vec<_>>().join("::"),
                outcome: match test["status"].as_str() {
                    Some("passed") => Outcome::Passed,
                    Some("failed") => Outcome::Failed,
                    _ => Outcome::Skipped,
                },
                seconds: test["duration"].as_f64().map(|ms| ms / 1000.),
                place: place_in(&said, folder, Some(&whole)).or(Some((whole.clone(), line))),
                said: cut(&said),
                path,
                name,
            });
        }
    }
    Ok(all)
}

/// What people would read without `-json`.
fn go_words(lines: &str) -> String {
    let words = lines.lines().map(|line| match serde_json::from_str::<Value>(line) {
        Ok(event) => event["Output"].as_str().unwrap_or_default().to_owned(),
        Err(_) => format!("{line}\n"),
    });
    words.collect()
}

/// What `go test -json` printed so far.
fn from_go(text: &str, folder: &Path) -> Vec<Case> {
    let module = std::fs::read_to_string(folder.join("go.mod")).unwrap_or_default();
    let module = module.lines().find_map(|line| line.strip_prefix("module ")).unwrap_or_default().trim().to_owned();
    let mut order: Vec<(String, String)> = Vec::new();
    let mut said: HashMap<(String, String), String> = HashMap::new();
    let mut ends: HashMap<(String, String), (Outcome, f64)> = HashMap::new();
    let mut parents: std::collections::HashSet<(String, String)> = Default::default();
    for line in text.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else { continue };
        let word = |key: &str| event[key].as_str().unwrap_or_default();
        let action = word("Action");
        if action == "build-output" {
            let package = word("ImportPath").split(' ').next().unwrap_or_default();
            *said.entry((package.into(), String::new())).or_default() += word("Output");
            continue;
        }
        let key = (word("Package").to_owned(), word("Test").to_owned());
        if key.0.is_empty() {
            continue;
        }
        let outcome = match action {
            "output" => {
                let text = word("Output");
                if !text.starts_with("=== ") {
                    *said.entry(key).or_default() += text;
                }
                continue;
            }
            "run" => {
                if let Some((parent, _)) = key.1.rsplit_once('/') {
                    parents.insert((key.0.clone(), parent.into()));
                }
                order.push(key);
                continue;
            }
            "pass" => Outcome::Passed,
            "fail" => Outcome::Failed,
            "skip" => Outcome::Skipped,
            _ => continue,
        };
        // A package that failed without a test did not build.
        if key.1.is_empty() && (outcome != Outcome::Failed || order.iter().any(|(package, _)| *package == key.0)) {
            continue;
        }
        if key.1.is_empty() {
            order.push(key.clone());
        }
        ends.insert(key, (outcome, event["Elapsed"].as_f64().unwrap_or_default()));
    }
    let cases = order.into_iter().filter(|key| !parents.contains(key)).filter_map(|key| {
        let (outcome, seconds) = *ends.get(&key)?;
        let said = said.remove(&key).unwrap_or_default();
        let inner = key.0.strip_prefix(&*module).unwrap_or(&key.0).trim_start_matches('/');
        let short = if inner.is_empty() { ".".to_owned() } else { format!("./{inner}") };
        let mut parts: Vec<_> = key.1.split('/').map(str::to_owned).collect();
        let name = parts.pop().filter(|name| !name.is_empty()).unwrap_or_else(|| "Did not build".into());
        let place = place_in(&said, &folder.join(inner), None).or_else(|| place_in(&said, folder, None));
        Some(Case {
            id: format!("{short}::{}", key.1),
            path: [short].into_iter().chain(parts).collect(),
            name,
            outcome,
            seconds: Some(seconds),
            place,
            said: cut(&said),
        })
    });
    cases.collect()
}

/// What `python -m unittest -v` and Django printed so far.
fn from_unittest(text: &str, folder: &Path) -> Vec<Case> {
    static HEAD: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^(\w+) \(([\w.]+)\)(.*)$").unwrap());
    let mut all: Vec<Case> = Vec::new();
    let mut open: Option<Case> = None;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(head) = line.strip_prefix("FAIL: ").or(line.strip_prefix("ERROR: ")) {
            let mut said = String::new();
            while let Some(line) = lines.next_if(|l| !l.starts_with("======")) {
                if line.starts_with("Ran ") {
                    break;
                }
                said += line;
                said += "\n";
            }
            let id = HEAD.captures(head).map(|found| python_id(&found[1], &found[2]));
            if let Some(case) = all.iter_mut().find(|case| Some(&case.id) == id.as_ref()) {
                case.place = python_place(&said, folder);
                case.said = cut(said.trim_start_matches('-'));
            }
            continue;
        }
        if let Some(found) = HEAD.captures(line) {
            let id = python_id(&found[1], &found[2]);
            let mut path: Vec<_> = id.split('.').map(str::to_owned).collect();
            let name = path.pop().unwrap_or_default();
            open = Some(Case {
                id,
                path,
                name,
                outcome: Outcome::Passed,
                seconds: None,
                said: String::new(),
                place: None,
            });
        }
        let end = line.rsplit_once(" ... ").map_or(line, |(_, end)| end);
        let outcome = match end {
            "ok" | "expected failure" => Outcome::Passed,
            "FAIL" | "ERROR" | "unexpected success" => Outcome::Failed,
            _ if end.starts_with("skipped") => Outcome::Skipped,
            _ => continue,
        };
        if let Some(case) = open.take() {
            all.push(Case { outcome, ..case });
        }
    }
    all
}

/// Before Python 3.11 the name of the test is not in the brackets.
fn python_id(name: &str, around: &str) -> String {
    match around.ends_with(&format!(".{name}")) {
        true => around.to_owned(),
        false => format!("{around}.{name}"),
    }
}

/// The innermost line of the project in a traceback.
fn python_place(said: &str, folder: &Path) -> Option<(PathBuf, u32)> {
    static PLACE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r#"File "([^"]+)", line (\d+)"#).unwrap());
    let found = PLACE.captures_iter(said).filter_map(|place| {
        let path = PathBuf::from(&place[1]);
        let own = path.starts_with(folder) && !place[1].contains("site-packages");
        Some((own.then_some(path)?, place[2].parse().ok()?))
    });
    found.last()
}

/// What `cargo test` printed so far. It has no report that a stable toolchain can write.
fn from_cargo(text: &str, folder: &Path) -> Vec<Case> {
    let mut all: Vec<Case> = Vec::new();
    let (mut unit, mut begin) = (String::new(), 0);
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Running ") {
            unit = rest.split(" (").next().unwrap_or(rest).trim_start_matches("unittests ").to_owned();
            begin = all.len();
        } else if let Some(rest) = trimmed.strip_prefix("Doc-tests ") {
            unit = format!("Examples in the docs of {rest}");
            begin = all.len();
        } else if let Some((name, end)) = line.strip_prefix("test ").and_then(|l| l.rsplit_once(" ... ")) {
            // What a test prints without a line end stands in front of its result.
            let outcome = match end {
                _ if end.ends_with("ok") => Outcome::Passed,
                _ if end.ends_with("FAILED") => Outcome::Failed,
                _ if end.starts_with("ignored") => Outcome::Skipped,
                _ => continue,
            };
            let name = name.trim_end_matches(" - should panic").to_owned();
            let mut parts: Vec<_> = match unit.starts_with("Examples") {
                true => vec![name.clone()],
                false => name.split("::").map(str::to_owned).collect(),
            };
            let last = parts.pop().unwrap_or_default();
            all.push(Case {
                id: name,
                path: [unit.clone()].into_iter().chain(parts).collect(),
                name: last,
                outcome,
                seconds: None,
                said: String::new(),
                place: None,
            });
        } else if let Some(name) = line.strip_prefix("---- ").and_then(|l| l.strip_suffix(" stdout ----")) {
            let mut said = String::new();
            while let Some(line) = lines.next_if(|l| !l.starts_with("---- ") && *l != "failures:") {
                said += line;
                said += "\n";
            }
            if let Some(case) = all[begin..].iter_mut().find(|case| case.id == name) {
                case.place = place_in(&said, folder, None);
                case.said = cut(&said);
            }
        }
    }
    all
}

#[derive(Default)]
struct Run {
    look: Look,
    said: VecDeque<u8>,
    total: u64,
    group: Option<u32>,
}

#[derive(Default)]
struct State {
    runs: HashMap<PathBuf, Run>,
    last: HashMap<PathBuf, HashMap<String, Outcome>>,
    counter: u64,
}

pub struct Hub {
    state: Mutex<State>,
    changes: watch::Sender<u64>,
}

impl Hub {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::default(),
            changes: watch::Sender::new(0),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    fn change(&self) {
        self.changes.send_modify(|n| *n += 1);
    }

    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub fn look(&self, folder: &Path) -> Look {
        self.state().runs.get(folder).map(|run| run.look.clone()).unwrap_or_default()
    }

    /// How the test that a command runs ended the last time.
    pub fn last(&self, folder: &Path, command: &str) -> Option<Outcome> {
        let words = shlex::split(command)?;
        let state = self.state();
        let known = state.last.get(folder)?;
        let bare = |word: &str| word.trim_start_matches('^').trim_end_matches('$').to_owned();
        let after = |option: &str| {
            let at = words.iter().position(|word| word == option)?;
            words.get(at + 1).map(|word| bare(word))
        };
        let last = words.last()?;
        let mut ids: Vec<String> = words.clone();
        if let Some(name) = after("-run").or(after("-t")) {
            ids.push(format!("{last}::{name}"));
        }
        if let Some(name) = words.iter().find_map(|word| word.strip_prefix("--test-name-pattern=")) {
            ids.push(format!("{last}::{}", bare(name)));
        }
        let own = |id: &String| {
            ids.iter().any(|one| {
                let rest = id.strip_prefix(one.as_str());
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
        };
        let ends = known.iter().filter(|(id, _)| own(id)).map(|(_, end)| *end);
        ends.reduce(|a, b| match (a, b) {
            (Outcome::Failed, _) | (_, Outcome::Failed) => Outcome::Failed,
            (Outcome::Passed, _) | (_, Outcome::Passed) => Outcome::Passed,
            _ => Outcome::Skipped,
        })
    }

    /// What was printed after the first `seen` bytes of a run, and how many there are now.
    pub fn news(&self, folder: &Path, seen: u64) -> (u64, Vec<u8>) {
        let state = self.state();
        let Some(run) = state.runs.get(folder) else { return (0, vec![]) };
        let new = (run.total.saturating_sub(seen) as usize).min(run.said.len());
        (run.total, run.said.range(run.said.len() - new..).copied().collect())
    }

    /// The app goes, and nobody would end them then.
    pub fn kill_all(&self) {
        for run in self.state().runs.values().filter(|run| run.look.running) {
            signal_group(run.group, 9);
        }
    }

    pub fn stop(&self, folder: &Path) {
        let group = self.state().runs.get(folder).filter(|run| run.look.running).and_then(|run| run.group);
        if group.is_some() {
            signal_group(group, 15);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                // Its number is not given away while the group has a process.
                signal_group(group, 9);
            });
        }
    }

    /// Runs a command and reads what it says about each test. Waits for the end.
    pub fn run(&self, folder: &Path, command: &str) -> Result<()> {
        ensure!(host::split(folder).is_none(), "tests of a server run in its terminal only");
        let words = shlex::split(command).context("a quote in the command is not closed")?;
        ensure!(!words.is_empty(), "say which tests to run");
        let kit = kit(&words)?;
        let number = {
            let mut state = self.state();
            ensure!(
                !state.runs.get(folder).is_some_and(|run| run.look.running),
                "tests are running already"
            );
            state.counter += 1;
            let number = state.counter;
            let look = Look {
                running: true,
                command: command.into(),
                number,
                ..Look::default()
            };
            state.runs.insert(folder.into(), Run { look, ..Run::default() });
            number
        };
        self.change();
        let begin = Instant::now();
        let done = self.carry_out(folder, kit, words, number);
        let mut state = self.state();
        let State { runs, last, .. } = &mut *state;
        if let Some(run) = runs.get_mut(folder).filter(|run| run.look.number == number) {
            run.look.running = false;
            run.look.seconds = begin.elapsed().as_secs_f64();
            run.group = None;
            match done {
                Ok(cases) => run.look.cases = cases,
                Err(error) => run.look.error = Some(format!("{error:#}")),
            }
            let last = last.entry(folder.into()).or_default();
            // One test can have several sets of values. The worst counts.
            let mut fresh: HashMap<String, Outcome> = HashMap::new();
            for case in &run.look.cases {
                let id = case.id.split('[').next().unwrap_or(&case.id).to_owned();
                let one = fresh.entry(id).or_insert(case.outcome);
                if case.outcome == Outcome::Failed || *one == Outcome::Skipped {
                    *one = case.outcome;
                }
            }
            last.extend(fresh);
        }
        drop(state);
        self.change();
        Ok(())
    }

    fn carry_out(&self, folder: &Path, kit: Kit, words: Vec<String>, number: u64) -> Result<Vec<Case>> {
        let place = tempfile::tempdir()?;
        let report = place.path().join("report");
        let words = with_report(kit, words, folder, &report);
        let program = find_program(&words[0]).with_context(|| format!("“{}” was not found", words[0]))?;
        let (mut output, printed) = std::io::pipe()?;
        let mut order = std::process::Command::new(program);
        order
            .args(&words[1..])
            .current_dir(folder)
            .env("PATH", search_path())
            .env("CARGO_TERM_COLOR", "never")
            .env("PYTHONUNBUFFERED", "1")
            // One name for the newer versions and one for those before.
            .env("PLAYWRIGHT_JUNIT_OUTPUT_FILE", &report)
            .env("PLAYWRIGHT_JUNIT_OUTPUT_NAME", &report)
            .stdin(Stdio::null())
            .stdout(printed.try_clone()?)
            .stderr(printed);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut order, 0);
        let mut child = order.spawn().with_context(|| format!("“{}” could not start", words[0]))?;
        // It holds the pipe open as well.
        drop(order);
        let guard = GroupGuard(Some(child.id()));
        if let Some(run) = self.state().runs.get_mut(folder) {
            run.group = Some(child.id());
        }
        let mut text = Vec::new();
        let mut piece = [0; 16 * 1024];
        let mut read = Instant::now();
        let mut half = Vec::new();
        loop {
            let count = output.read(&mut piece)?;
            if count == 0 {
                break;
            }
            let fresh = &piece[..count];
            text.extend_from_slice(fresh);
            if text.len() > 8 * MOST_OUTPUT {
                text.drain(..4 * MOST_OUTPUT);
            }
            // Reading all of it again takes longer the more there is.
            let pace = Duration::from_millis(300 + text.len() as u64 / 4000);
            let known = (kit.is_read_live() && read.elapsed() > pace).then(|| {
                read = Instant::now();
                kit.printed(&String::from_utf8_lossy(&text), folder)
            });
            let shown = match kit {
                Kit::Go => {
                    half.extend_from_slice(fresh);
                    let whole = half.iter().rposition(|b| *b == b'\n').map_or(0, |at| at + 1);
                    let lines: Vec<u8> = half.drain(..whole).collect();
                    go_words(&String::from_utf8_lossy(&lines)).into_bytes()
                }
                _ => fresh.to_vec(),
            };
            if let Some(run) = self.state().runs.get_mut(folder).filter(|r| r.look.number == number) {
                run.total += shown.len() as u64;
                run.said.extend(shown);
                let over = run.said.len().saturating_sub(MOST_OUTPUT);
                run.said.drain(..over);
                run.look.cases = known.unwrap_or(std::mem::take(&mut run.look.cases));
            }
            self.change();
        }
        let status = child.wait()?;
        drop(guard);
        let text = String::from_utf8_lossy(&text);
        let written = std::fs::read_to_string(&report).unwrap_or_default();
        let cases = match kit {
            _ if kit.is_read_live() => kit.printed(&text, folder),
            _ if written.is_empty() => vec![],
            Kit::Jest => from_jest(&written, folder)?,
            _ => from_junit(&written, kit, folder)?,
        };
        if cases.is_empty() && !status.success() {
            #[cfg(unix)]
            if std::os::unix::process::ExitStatusExt::signal(&status).is_some() {
                bail!("Stopped.");
            }
            if kit == Kit::Pytest && status.code() == Some(5) {
                bail!("There are no tests here.");
            }
            bail!("No test ran. The output says why.");
        }
        Ok(cases)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn python() -> Option<PathBuf> {
        let python = find_program("python3")?;
        let has = std::process::Command::new(&python).args(["-c", "import pytest"]).status().ok()?;
        has.success().then_some(python)
    }

    #[test]
    fn a_report_of_pytest_is_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("tests")).unwrap();
        std::fs::write(dir.path().join("tests/test_a.py"), "\n\n\n").unwrap();
        let text = r#"<?xml version="1.0"?><testsuites><testsuite name="pytest">
            <testcase classname="tests.test_a.TestB" name="test_c" file="tests/test_a.py" line="3" time="0.5"/>
            <testcase classname="tests.test_a" name="test_d[1]" file="tests/test_a.py" line="1" time="0.1">
            <failure message="assert 1 == 2">def test_d():
E  assert 1 == 2

/usr/lib/x.py:9: in f
tests/test_a.py:2: AssertionError</failure><system-out>hey</system-out></testcase>
            <testcase classname="tests.test_a" name="test_e" file="tests/test_a.py"><skipped message="not now"/></testcase>
            </testsuite></testsuites>"#;
        let found = from_junit(text, Kit::Pytest, dir.path()).unwrap();
        assert_eq!(found[0].id, "tests/test_a.py::TestB::test_c");
        assert_eq!(found[0].path, ["tests/test_a.py", "TestB"]);
        let file = dir.path().join("tests/test_a.py");
        assert_eq!(found[0].place, Some((file.clone(), 4)));
        assert_eq!(found[1].place, Some((file, 2)));
        assert!(found[1].said.contains("assert 1 == 2") && found[1].said.contains("Printed:\nhey"));
        let outcomes: Vec<_> = found.iter().map(|case| case.outcome).collect();
        assert_eq!(outcomes, [Outcome::Passed, Outcome::Failed, Outcome::Skipped]);
        let bad: Vec<_> = found.iter().filter(|case| case.outcome == Outcome::Failed).collect();
        let command = again("python -m pytest -x", &bad).unwrap();
        assert_eq!(command, "python -m pytest 'tests/test_a.py::test_d[1]'");
        assert!(from_junit("<!DOCTYPE a [<!ENTITY b \"c\">]><a>&b;</a>", Kit::Pytest, dir.path()).is_err());
    }

    #[test]
    fn what_cargo_prints_is_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/lib.rs"), "\n").unwrap();
        let text = "     Running unittests src/lib.rs (target/debug/deps/a-1)\n\nrunning 3 tests\n\
            test tests::good ... ok\ntest tests::bad ... FAILED\ntest slow ... ignored, takes long\n\nfailures:\n\n\
            ---- tests::bad stdout ----\nhey\n\nthread 'tests::bad' panicked at src/lib.rs:7:9:\nno\n\n\nfailures:\n    tests::bad\n\n\
            test result: FAILED. 1 passed; 1 failed\n\n     Running tests/b.rs (target/debug/deps/b-1)\n\nrunning 1 test\ntest good ... ok\n";
        let found = from_cargo(text, dir.path());
        assert_eq!(found.len(), 4);
        assert_eq!(found[0].path, ["src/lib.rs", "tests"]);
        assert_eq!(found[1].place, Some((dir.path().join("src/lib.rs"), 7)));
        assert!(found[1].said.contains("hey") && !found[1].said.contains("failures:"));
        assert_eq!((found[2].outcome, &*found[3].path[0]), (Outcome::Skipped, "tests/b.rs"));
        assert_eq!(again("cargo test", &[&found[1]]).unwrap(), "cargo test -- tests::bad --exact");
    }

    #[test]
    fn what_go_prints_is_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("go.mod"), "module example.com/shop\n").unwrap();
        std::fs::create_dir(dir.path().join("tax")).unwrap();
        std::fs::write(dir.path().join("tax/a_test.go"), "").unwrap();
        let text = r#"{"ImportPath":"example.com/shop/bad [x]","Action":"build-output","Output":"bad/b.go:5:28: undefined: y\n"}
{"Action":"fail","Package":"example.com/shop/bad","Elapsed":0}
{"Action":"run","Package":"example.com/shop/tax","Test":"TestTable"}
{"Action":"run","Package":"example.com/shop/tax","Test":"TestTable/three"}
{"Action":"output","Package":"example.com/shop/tax","Test":"TestTable/three","Output":"=== RUN   TestTable/three\n"}
{"Action":"output","Package":"example.com/shop/tax","Test":"TestTable/three","Output":"    a_test.go:11: got 3\n"}
{"Action":"fail","Package":"example.com/shop/tax","Test":"TestTable/three","Elapsed":0.5}
{"Action":"fail","Package":"example.com/shop/tax","Test":"TestTable","Elapsed":0.5}
{"Action":"fail","Package":"example.com/shop/tax","Elapsed":1}"#;
        let found = from_go(text, dir.path());
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].name == "Did not build" && found[0].said.contains("undefined"));
        assert_eq!((&*found[1].id, &*found[1].name), ("./tax::TestTable/three", "three"));
        assert_eq!(found[1].place, Some((dir.path().join("tax/a_test.go"), 11)));
        assert_eq!(again("go test ./...", &[&found[1]]).unwrap(), "go test -run '^(TestTable)$' ./tax");
        assert!(go_words(text).contains("    a_test.go:11: got 3\n"));
    }

    #[test]
    fn what_unittest_prints_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test_u.py");
        let text = format!(
            "test_a (test_u.T.test_a)\nDoc line ... FAIL\ntest_b (test_u.T) ... ok\ntest_c (test_u.T.test_c) ... skipped 'no'\n\n\
             ======\nFAIL: test_a (test_u.T.test_a)\nDoc line\n------\nTraceback (most recent call last):\n  File \"{}\", line 6, in test_a\n\
             AssertionError: 1 != 2\n\n------\nRan 3 tests in 0.004s\n",
            file.display()
        );
        let found = from_unittest(&text, dir.path());
        let ends: Vec<_> = found.iter().map(|case| (&*case.id, case.outcome)).collect();
        let (a, b, c) = ("test_u.T.test_a", "test_u.T.test_b", "test_u.T.test_c");
        assert_eq!(ends, [(a, Outcome::Failed), (b, Outcome::Passed), (c, Outcome::Skipped)]);
        assert_eq!(found[0].place, Some((file, 6)));
        assert!(found[0].said.contains("1 != 2"));
        assert_eq!(again("python -m unittest", &[&found[0]]).unwrap(), format!("python -m unittest {a}"));
        assert_eq!(again("python manage.py test", &[&found[0]]).unwrap(), format!("python manage.py test {a}"));
    }

    #[test]
    fn commands_get_a_report_and_others_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let words = |text: &str| shlex::split(text).unwrap();
        let made = |text: &str| {
            let words = words(text);
            with_report(kit(&words).unwrap(), words, dir.path(), Path::new("/r")).join(" ")
        };
        assert!(made("python -m pytest a.py::b").ends_with("-m pytest --junitxml=/r -o junit_family=xunit1 a.py::b"));
        assert!(made("pytest -x").contains("-m pytest --junitxml=/r"));
        assert_eq!(made("cargo test -p a -- b --exact"), "cargo test --no-fail-fast -p a -- b --exact");
        assert!(made("node --test a.js").ends_with("--test-reporter-destination=stdout a.js"));
        assert!(made("npx vitest run a").starts_with("npx vitest run --reporter=default"));
        assert!(kit(&words("rm -rf x")).is_err() && kit(&words("cargo run")).is_err());
    }

    #[test]
    fn tests_run_and_can_be_stopped() {
        let Some(_) = python() else { return };
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().to_owned();
        std::fs::write(
            folder.join("test_x.py"),
            "import time\ndef test_a():\n    print('hey')\n    assert 1 == 2\ndef test_b(): pass\n",
        )
        .unwrap();
        assert_eq!(all(&folder), ["python -m pytest"]);
        std::fs::write(folder.join("go.mod"), "module x\n").unwrap();
        assert_eq!(all(&folder), ["go test ./...", "python -m pytest"]);
        let hub = Hub::new();
        hub.run(&folder, "python -m pytest").unwrap();
        let look = hub.look(&folder);
        assert_eq!((look.count(Outcome::Failed), look.count(Outcome::Passed)), (1, 1), "{look:?}");
        assert_eq!(look.cases[0].place, Some((folder.join("test_x.py"), 4)));
        assert_eq!(hub.last(&folder, "python -m pytest test_x.py::test_a"), Some(Outcome::Failed));
        let (seen, said) = hub.news(&folder, 0);
        assert!(String::from_utf8_lossy(&said).contains("1 failed"));
        assert!(hub.news(&folder, seen).1.is_empty());

        hub.run(&folder, "python -m pytest gone.py").unwrap();
        assert!(hub.look(&folder).error.is_some());

        std::fs::write(folder.join("test_y.py"), "import time\ndef test_a(): time.sleep(60)\n").unwrap();
        let begin = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| hub.run(&folder, "python -m pytest test_y.py").unwrap());
            while !String::from_utf8_lossy(&hub.news(&folder, 0).1).contains("collected") {
                std::thread::sleep(Duration::from_millis(20));
                assert!(begin.elapsed() < Duration::from_secs(20));
            }
            assert!(hub.run(&folder, "python -m pytest").is_err());
            hub.stop(&folder);
        });
        assert!(begin.elapsed() < Duration::from_secs(20) && !hub.look(&folder).running);
    }
}
