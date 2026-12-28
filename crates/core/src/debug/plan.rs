//! What a command line means for a debugger. The line is all a person sees and changes; there
//! is no file with settings.

use crate::config::find_program;
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Python,
    /// Rust, C and C++.
    Native,
    JavaScript,
    Go,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Python {
        program: String,
        /// Either `-m` with the name of a module, or a file.
        module: bool,
        target: String,
    },
    /// Cargo makes the program first.
    Cargo {
        words: Vec<String>,
        test: bool,
    },
    Program(String),
    Node(String),
    /// The debugger makes the program itself, of a file or the folder of a package.
    Go {
        target: PathBuf,
        test: bool,
        flags: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub what: What,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

impl Plan {
    pub fn kind(&self) -> Kind {
        match self.what {
            What::Python { .. } => Kind::Python,
            What::Cargo { .. } | What::Program(_) => Kind::Native,
            What::Node(_) => Kind::JavaScript,
            What::Go { .. } => Kind::Go,
        }
    }
}

/// Something in a folder that can be run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub name: String,
    pub command: String,
}

fn file_name(word: &str) -> &str {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    name.strip_suffix(".exe").unwrap_or(name)
}

fn is_python(name: &str) -> bool {
    let rest = name.strip_prefix("python").or(name.strip_prefix("pypy"));
    rest.is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// Options of cargo that take the next word as well.
const WITH_VALUE: &[&str] = &[
    "-p", "--package", "--bin", "--example", "--test", "--bench", "-F", "--features", "--target",
    "--profile", "--manifest-path", "-j", "--jobs", "--target-dir", "--color", "--config", "-Z",
    "--exclude", "--lockfile-path",
];

/// Reads a command line.
pub fn read(line: &str, folder: &Path) -> Result<Plan> {
    let words = shlex::split(line).context("a quote in the command is not closed")?;
    let mut words = words.into_iter().peekable();
    let mut env = BTreeMap::new();
    while let Some((name, value)) = words.peek().and_then(|word| word.split_once('=')) {
        let named = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if name.is_empty() || !name.chars().all(named) {
            break;
        }
        env.insert(name.to_owned(), value.to_owned());
        words.next();
    }
    let program = words.next().context("there is no command")?;
    let mut rest: Vec<String> = words.collect();
    let name = file_name(&program).to_owned();
    let bare = !program.contains(['/', '\\']);
    let what = match name.as_str() {
        "pytest" | "py.test" => What::Python {
            program: python(folder),
            module: true,
            target: "pytest".into(),
        },
        name if is_python(name) => {
            // What the interpreter itself takes has no place in the debugger.
            let at = rest.iter().position(|word| !word.starts_with('-') || word == "-m");
            let at = at.context("say which Python file or module to run")?;
            ensure!(at == 0, "options before the file, such as {}, are not supported", rest[0]);
            let module = rest[0] == "-m";
            rest.drain(..usize::from(module));
            ensure!(!rest.is_empty(), "say which Python module to run");
            What::Python {
                // `python3.11` says which one it has to be.
                program: match matches!(name, "python" | "python3") && bare {
                    true => python(folder),
                    false => program,
                },
                module,
                target: rest.remove(0),
            }
        }
        "cargo" => {
            let tool = rest.iter().position(|word| word.starts_with('+'));
            let tool = tool.filter(|at| *at == 0).map(|_| rest.remove(0));
            let order = rest.first().cloned().unwrap_or_default();
            let test = match order.as_str() {
                "run" | "r" => false,
                "test" | "t" => true,
                _ => bail!("debil can debug `cargo run` and `cargo test`"),
            };
            rest.remove(0);
            let own = rest.iter().position(|word| word == "--");
            let mut args = own.map(|at| rest.split_off(at)).unwrap_or_default();
            args.drain(..args.len().min(1));
            let mut cargo: Vec<String> = tool.into_iter().collect();
            cargo.push(if test { "test" } else { "build" }.into());
            let mut names = Vec::new();
            let mut options = rest.into_iter();
            while let Some(word) = options.next() {
                if !word.starts_with('-') {
                    names.push(word);
                    continue;
                }
                let more = WITH_VALUE.contains(&word.as_str());
                cargo.push(word);
                if more {
                    cargo.extend(options.next());
                }
            }
            // Cargo hands the filter on to the program with the tests, too.
            args.splice(0..0, names);
            if test {
                cargo.push("--no-run".into());
            }
            cargo.push("--message-format=json-render-diagnostics".into());
            rest = args;
            What::Cargo { words: cargo, test }
        }
        "node" | "npm" | "npx" | "yarn" | "pnpm" | "tsx" | "bun" | "deno" => {
            ensure!(name != "bun" && name != "deno", "only programs that run in Node.js can be debugged");
            What::Node(program)
        }
        "go" => {
            let (what, args) = read_go(rest, folder)?;
            rest = args;
            what
        }
        "sh" | "bash" | "make" | "java" | "ruby" | "php" | "dotnet" => {
            bail!("there is no debugger here for `{name}`. Python, Rust, C, C++, Go and JavaScript work")
        }
        _ => {
            let own = folder.join(&program);
            let found = match bare && !own.is_file() {
                true => find_program(&program),
                false => Some(own),
            };
            let found = found.filter(|file| file.is_file());
            let found = found.with_context(|| format!("there is no program {program}"))?;
            let ending = |ends: &[&str]| {
                let ending = found.extension().and_then(|e| e.to_str());
                ending.is_some_and(|ending| ends.contains(&ending))
            };
            if ending(&["py"]) {
                What::Python {
                    program: python(folder),
                    module: false,
                    target: found.to_string_lossy().into_owned(),
                }
            } else if ending(&["js", "mjs", "cjs", "ts", "mts"]) {
                rest.insert(0, found.to_string_lossy().into_owned());
                What::Node("node".into())
            } else {
                What::Program(found.to_string_lossy().into_owned())
            }
        }
    };
    Ok(Plan {
        what,
        args: rest,
        env,
    })
}

fn read_go(words: Vec<String>, folder: &Path) -> Result<(What, Vec<String>)> {
    const TAKE: &[&str] = &["run", "count", "timeout", "skip", "bench", "cpu", "parallel", "benchtime"];
    const BUILD: &[&str] = &["tags", "ldflags", "gcflags", "asmflags", "mod", "modfile", "overlay", "p"];
    let mut words = words.into_iter();
    let test = match words.next().as_deref() {
        Some("run") => false,
        Some("test") => true,
        _ => bail!("debil can debug `go run` and `go test`"),
    };
    let (mut packages, mut flags, mut args) = (Vec::new(), Vec::new(), Vec::new());
    while let Some(word) = words.next() {
        let Some(option) = word.strip_prefix('-') else {
            packages.push(word);
            // What follows belongs to the program.
            if !test {
                args.extend(words.by_ref());
            }
            continue;
        };
        if test && option == "args" {
            args.extend(words.by_ref());
            break;
        }
        let option = option.trim_start_matches('-');
        let name = option.split('=').next().unwrap_or(option);
        let own = test && (TAKE.contains(&name) || matches!(name, "v" | "short" | "failfast" | "shuffle"));
        let list = if own { &mut args } else { &mut flags };
        list.push(if own { format!("-test.{option}") } else { word.clone() });
        if (TAKE.contains(&name) && own || BUILD.contains(&name)) && !option.contains('=') {
            list.extend(words.next());
        }
    }
    ensure!(packages.len() < 2 && !packages.iter().any(|name| name.ends_with("...")),
        "the debugger takes one package at a time, such as ./{}", packages.first().map_or("", |p| p.trim_start_matches("./").trim_end_matches("/...")));
    let target = folder.join(packages.first().map_or(".", String::as_str));
    ensure!(target.exists(), "there is no {}", target.display());
    Ok((What::Go { target, test, flags }, args))
}

/// The Python of the project if it has one of its own.
pub fn python(folder: &Path) -> String {
    let own = [".venv/bin/python", "venv/bin/python", ".venv/Scripts/python.exe"];
    let active = std::env::var_os("VIRTUAL_ENV").map(|dir| PathBuf::from(dir).join("bin/python"));
    let mut found = own.iter().map(|path| folder.join(path)).chain(active);
    match found.find(|path| path.is_file()) {
        Some(path) => path.to_string_lossy().into_owned(),
        None => find_program("python3")
            .or_else(|| find_program("python"))
            .map_or("python3".into(), |path| path.to_string_lossy().into_owned()),
    }
}

/// The program cargo has made, from what it printed. Tests run in the folder of their package.
pub fn made_by_cargo(printed: &str, test: bool) -> Result<(String, Option<PathBuf>)> {
    let mut made: Vec<(String, String, Option<PathBuf>)> = Vec::new();
    for line in printed.lines() {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(file) = message["executable"].as_str() else {
            continue;
        };
        if message["profile"]["test"] != test {
            continue;
        }
        let kind = message["target"]["kind"][0].as_str().unwrap_or_default();
        let name = message["target"]["name"].as_str().unwrap_or_default();
        let option = match kind {
            "bin" | "example" | "test" | "bench" => format!("--{kind} {name}"),
            _ => "--lib".into(),
        };
        let folder = message["manifest_path"].as_str();
        let folder = folder.and_then(|path| Path::new(path).parent());
        made.push((option, file.into(), folder.map(Into::into)));
    }
    match made.len() {
        0 => bail!("cargo made no program that can be run"),
        1 => {
            let (_, file, folder) = made.remove(0);
            Ok((file, folder.filter(|_| test)))
        }
        _ => {
            let names: Vec<_> = made.into_iter().map(|(option, ..)| option).collect();
            bail!("there are several programs. Add one of these to the command: {}", names.join(", "))
        }
    }
}

/// Quotes a word if a shell would need it.
fn quoted(word: &str) -> String {
    shlex::try_quote(word).map_or(word.into(), |word| word.into_owned())
}

/// What can be run of one file.
fn of_file(folder: &Path, path: &Path, text: &str, line: u32) -> Vec<Target> {
    let mut found = Vec::new();
    let mut add = |name: String, command: String| found.push(Target { name, command });
    let short = path.strip_prefix(folder).unwrap_or(path);
    let shown = short.to_string_lossy().into_owned();
    let ending = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    match ending {
        "py" => {
            let test = python_test(text, line);
            let name = file_name(&shown);
            let tests = name.starts_with("test_") || name.ends_with("_test.py");
            if let (Some(test), true) = (&test, tests) {
                let place = quoted(&format!("{shown}::{test}"));
                add(format!("Test {}", test.replace("::", ".")), format!("python -m pytest {place}"));
            }
            if tests {
                add(format!("Tests in {name}"), format!("python -m pytest {}", quoted(&shown)));
            } else {
                add(format!("Run {name}"), format!("python {}", quoted(&shown)));
            }
        }
        "rs" => {
            if let Some((package, unit, module)) = rust_place(path)
                && let Some((test, inner)) = rust_test(text, line)
            {
                let all = module.into_iter().chain(inner).chain([test.clone()]);
                let all = all.collect::<Vec<_>>().join("::");
                add(format!("Test {test}"), format!("cargo test -p {package} {unit} -- {all} --exact"));
            }
        }
        "js" | "mjs" | "cjs" | "ts" | "mts" | "jsx" | "tsx" => {
            if [".test.", ".spec."].iter().any(|part| shown.contains(part)) {
                add(format!("Tests in {}", file_name(&shown)), format!("{} {}", script_runner(folder), quoted(&shown)));
            } else {
                add(format!("Run {}", file_name(&shown)), format!("node {}", quoted(&shown)));
            }
        }
        "go" => {
            let place = short.parent().unwrap_or(Path::new("")).to_string_lossy().into_owned();
            let place = if place.is_empty() { ".".into() } else { quoted(&format!("./{place}")) };
            if shown.ends_with("_test.go") {
                add(format!("Tests in {place}"), format!("go test {place}"));
            } else if text.contains("func main()") {
                add(format!("Run {}", file_name(&shown)), format!("go run {place}"));
            }
        }
        _ => {}
    }
    let marked = marked_tests(ending, text);
    let next = marked.iter().rfind(|(at, _)| *at <= line);
    if let Some((_, name)) = next
        && let Some(command) = one_test(folder, ending, &shown, name)
    {
        found.insert(0, Target { name: format!("Test {name}"), command });
    }
    found
}

fn script_runner(folder: &Path) -> &'static str {
    match script_text(folder) {
        text if text.contains("\"vitest\"") => "npx vitest run --no-file-parallelism",
        text if text.contains("\"jest\"") => "npx jest --runInBand",
        text if text.contains("\"@playwright/test\"") => "npx playwright test",
        _ => "node --test",
    }
}

fn one_test(folder: &Path, ending: &str, shown: &str, name: &str) -> Option<String> {
    let file = quoted(shown);
    let dir = Path::new(shown).parent()?.to_string_lossy();
    let exact = quoted(&format!("^{}$", regex::escape(name)));
    Some(match ending {
        "go" if shown.ends_with("_test.go") => {
            let place = if dir.is_empty() { ".".into() } else { quoted(&format!("./{dir}")) };
            format!("go test -run {exact} {place}")
        }
        "js" | "mjs" | "cjs" | "ts" | "mts" | "jsx" | "tsx" => {
            if ![".test.", ".spec."].iter().any(|part| shown.contains(part)) {
                return None;
            }
            let runner = script_runner(folder);
            let name = quoted(&regex::escape(name));
            match runner {
                "node --test" => format!("node --test --test-name-pattern={exact} {file}"),
                "npx playwright test" => format!("{runner} -g {name} {file}"),
                _ => format!("{runner} -t {name} {file}"),
            }
        }
        _ => return None,
    })
}

/// The tests that a pattern finds, each with its line. For the commands, Python and Rust are
/// read with more care.
pub fn marked_tests(ending: &str, text: &str) -> Vec<(u32, String)> {
    let name = match ending {
        "go" => r"(?m)^func ((?:Test|Example|Fuzz)\w*)\(",
        "py" => r"(?m)^[ \t]*(?:async )?def (test\w*)\(",
        "rs" => {
            r"(?m)^[ \t]*#\[(?:\w+::)*test\b[^\n]*\n(?:[ \t]*(?:#\[|//)[^\n]*\n)*[ \t]*(?:pub )?(?:async )?fn (\w+)"
        }
        "js" | "mjs" | "cjs" | "ts" | "mts" | "jsx" | "tsx" => {
            r#"(?m)^[ \t]*(?:it|test)(?:\.(?:only|skip|concurrent))?\(\s*(?:"([^"]+)"|'([^']+)'|`([^`$]+)`)"#
        }
        _ => return vec![],
    };
    let name = regex::Regex::new(name).expect("a fixed pattern");
    let (mut line, mut done) = (1, 0);
    let named = |found: regex::Captures| {
        let name = found.iter().skip(1).flatten().next()?;
        line += text[done..name.start()].matches('\n').count() as u32;
        done = name.start();
        Some((line, name.as_str().to_owned()))
    };
    name.captures_iter(text).filter_map(named).collect()
}

/// The command for the test at each of the lines, if there is one.
pub fn tests(folder: &Path, path: &Path, lines: &[u32]) -> Vec<Option<String>> {
    let text = text_of(path);
    let ending = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    let marked = marked_tests(ending, &text);
    let test = |&line: &u32| {
        // For these the function has to be a test itself, and not come after one.
        if !matches!(ending, "py" | "rs") && !marked.iter().any(|(at, _)| *at == line) {
            return None;
        }
        let first = of_file(folder, path, &text, line).into_iter().next()?;
        first.name.starts_with("Test ").then_some(first.command)
    };
    lines.iter().map(test).collect()
}

/// What can be run in a folder, what belongs to the open file and line first.
pub fn targets(folder: &Path, file: Option<(&Path, u32)>) -> Vec<Target> {
    let mut found = match file {
        Some((path, line)) => {
            let text = text_of(path);
            of_file(folder, path, &text, line)
        }
        None => Vec::new(),
    };
    let mut add = |name: String, command: String| {
        if !found.iter().any(|t: &Target| t.command == command) {
            found.push(Target { name, command });
        }
    };
    if folder.join("Cargo.toml").is_file() {
        for (package, kind, name) in rust_programs(folder) {
            let option = format!("-p {package} --{kind} {name}");
            add(format!("Run {name}"), format!("cargo run {option}"));
        }
    }
    if folder.join("go.mod").is_file() {
        let own = std::fs::read_dir(folder.join("cmd")).into_iter().flatten().flatten();
        let mut own: Vec<_> = own
            .filter(|entry| entry.path().is_dir())
            .map(|entry| format!("./cmd/{}", entry.file_name().to_string_lossy()))
            .collect();
        own.sort();
        if folder.join("main.go").is_file() {
            own.insert(0, ".".into());
        }
        for place in own.into_iter().take(20) {
            add(format!("Run {place}"), format!("go run {}", quoted(&place)));
        }
    }
    let scripts: Value = serde_json::from_str(&script_text(folder)).unwrap_or_default();
    for name in scripts["scripts"].as_object().into_iter().flatten().map(|(name, _)| name) {
        add(format!("npm run {name}"), format!("npm run {}", quoted(name)));
    }
    for name in python_programs(folder) {
        add(format!("Run {name}"), format!("python {}", quoted(&name)));
    }
    for name in programs_in(folder) {
        add(format!("Run {name}"), quoted(&format!("./{name}")));
    }
    found
}

/// Opening a pipe would wait for somebody to write into it.
fn text_of(path: &Path) -> String {
    let text = path.is_file().then(|| std::fs::read_to_string(path).ok());
    text.flatten().unwrap_or_default()
}

fn script_text(folder: &Path) -> String {
    text_of(&folder.join("package.json"))
}

fn python_programs(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten().take(500);
    let names = entries.map(|entry| entry.file_name().to_string_lossy().into_owned());
    let usual = ["main.py", "app.py", "manage.py", "__main__.py"];
    let mut found: Vec<_> = names
        .filter(|name| name.ends_with(".py"))
        .filter(|name| {
            usual.contains(&name.as_str()) || text_of(&folder.join(name)).contains("if __name__ ==")
        })
        .collect();
    found.sort_by_key(|name| (!usual.contains(&name.as_str()), name.clone()));
    found.truncate(20);
    found
}

/// Built programs in the places where C and C++ projects have them.
fn programs_in(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for place in ["", "build", "build/bin", "out", "bin"] {
        let entries = std::fs::read_dir(folder.join(place)).into_iter().flatten();
        for entry in entries.flatten().take(500) {
            // Opening a pipe would wait for somebody to write into it.
            if !entry.path().is_file() {
                continue;
            }
            let mut head = [0; 18];
            let read = std::fs::File::open(entry.path())
                .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut head));
            // An ELF file that is a program and not an object or, by its name, a library.
            let elf = read.is_ok() && head.starts_with(b"\x7fELF") && matches!(head[16], 2 | 3);
            let mac = read.is_ok() && head.starts_with(b"\xcf\xfa\xed\xfe") && head[12] == 2;
            let name = entry.file_name().to_string_lossy().into_owned();
            if (elf && !name.contains(".so") || mac) && !name.ends_with(".o") {
                let path = Path::new(place).join(name);
                found.push(path.to_string_lossy().into_owned());
            }
        }
    }
    found.sort();
    found.truncate(20);
    found
}

/// Packages of a workspace with the programs and examples in them.
fn rust_programs(folder: &Path) -> Vec<(String, String, String)> {
    let output = std::process::Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version=1", "--offline", "--manifest-path"])
        .arg(folder.join("Cargo.toml"))
        // In the folder itself its files could choose another program to run as cargo or rustc.
        .current_dir("/")
        .env("PATH", crate::config::search_path())
        .stdin(std::process::Stdio::null())
        .output();
    let Ok(output) = output else { return vec![] };
    let about: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
    let mut found = Vec::new();
    for package in about["packages"].as_array().into_iter().flatten() {
        for target in package["targets"].as_array().into_iter().flatten() {
            let kind = target["kind"][0].as_str().unwrap_or_default();
            let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            if matches!(kind, "bin" | "example") {
                found.push((text(&package["name"]), kind.to_owned(), text(&target["name"])));
            }
        }
    }
    found.sort_by_key(|(_, kind, _)| kind != "bin");
    found
}

/// The package a file belongs to, the option for its part, and the modules it stands for.
fn rust_place(file: &Path) -> Option<(String, String, Vec<String>)> {
    let root = file.ancestors().find(|dir| dir.join("Cargo.toml").is_file())?;
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).ok()?;
    let mut package = manifest.lines().skip_while(|line| line.trim() != "[package]").skip(1);
    let name = package.find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "name").then(|| value.trim().trim_matches('"').to_owned())
    })?;
    let path = file.strip_prefix(root).ok()?.with_extension("");
    let parts: Vec<String> = path.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let modules = |parts: &[&str]| -> Vec<String> {
        let parts = parts.iter().filter(|p| **p != "mod");
        parts.map(|p| p.to_string()).collect()
    };
    let lib = root.join("src/lib.rs").is_file();
    let (unit, modules) = match parts.as_slice() {
        ["src", "main"] => (format!("--bin {name}"), vec![]),
        ["src", "lib"] => ("--lib".into(), vec![]),
        ["src", "bin", bin, ..] => (format!("--bin {bin}"), vec![]),
        ["src", rest @ ..] if lib => ("--lib".into(), modules(rest)),
        ["src", rest @ ..] => (format!("--bin {name}"), modules(rest)),
        ["tests", test, rest @ ..] => (format!("--test {test}"), modules(rest)),
        ["examples", example, ..] => (format!("--example {example}"), vec![]),
        _ => return None,
    };
    Some((name, unit, modules))
}

/// The test around a line, with the modules of the file it is in.
fn rust_test(text: &str, line: u32) -> Option<(String, Vec<String>)> {
    let mut modules: Vec<(usize, String)> = Vec::new();
    let mut last: Option<(String, usize, Vec<String>)> = None;
    let (mut marked, mut above) = (false, false);
    for (n, text) in text.lines().enumerate() {
        let depth = text.len() - text.trim_start().len();
        let code = text.trim();
        if code.is_empty() {
            continue;
        }
        let word = |after: &str| -> Option<String> {
            let (before, rest) = code.split_once(after)?;
            let fine = before.is_empty() || before.ends_with(' ') && !before.contains("//");
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            (fine && !name.is_empty()).then_some(name)
        };
        // The cursor may be on the attribute, or on one before it.
        if code.starts_with("#[") && (above || (n as u32) < line) {
            marked |= code.contains("test]") || code.contains("test(");
            above = true;
            continue;
        }
        above = false;
        if n as u32 + 1 > line && !marked {
            break;
        }
        modules.retain(|(at, _)| *at < depth);
        if let Some(name) = word("mod ").filter(|_| code.ends_with('{')) {
            modules.push((depth, name));
        } else if let Some(name) = word("fn ") {
            if marked {
                let path = modules.iter().map(|(_, name)| name.clone()).collect();
                last = Some((name, depth, path));
            } else if last.as_ref().is_some_and(|(_, at, _)| *at >= depth) {
                last = None;
            }
            marked = false;
            if n as u32 + 1 > line {
                break;
            }
        }
    }
    last.map(|(name, _, modules)| (name, modules))
}

/// The test around a line, as pytest names it.
fn python_test(text: &str, line: u32) -> Option<String> {
    let mut class: Option<(usize, String)> = None;
    let mut test = None;
    for text in text.lines().take(line as usize) {
        let depth = text.len() - text.trim_start().len();
        let code = text.trim();
        let name = |after: &str| {
            let rest = code.strip_prefix(after)?;
            Some(rest.split(['(', ':']).next()?.trim().to_owned())
        };
        if let Some(name) = name("class ") {
            class = Some((depth, name));
            test = None;
        } else if let Some(name) = name("def ").or_else(|| name("async def ")) {
            if class.as_ref().is_some_and(|(at, _)| depth <= *at) {
                class = None;
            }
            if name.starts_with("test") {
                test = Some(match &class {
                    Some((_, class)) => format!("{class}::{name}"),
                    None => name,
                });
            } else if class.as_ref().map_or(depth == 0, |(at, _)| depth <= at + 4) {
                test = None;
            }
        }
    }
    test
}

/// What the debugger is told about the program to start.
pub fn launch(plan: &Plan, program: &str, cwd: &Path, own_lldb: bool) -> Value {
    let (args, env) = (&plan.args, &plan.env);
    match &plan.what {
        What::Python {
            program: python,
            module,
            target,
        } => {
            let mut launch = json!({
                "type": "python", "request": "launch", "name": "debil",
                "python": [python], "args": args, "cwd": cwd, "env": env,
                "console": "internalConsole", "redirectOutput": true, "subProcess": false,
            });
            launch[if *module { "module" } else { "program" }] = json!(target);
            launch
        }
        What::Node(runtime) => json!({
            "type": "pwa-node", "request": "launch", "name": "debil",
            "runtimeExecutable": runtime, "runtimeArgs": args, "cwd": cwd, "env": env,
            "console": "internalConsole", "outputCapture": "std",
            "skipFiles": ["<node_internals>/**", "**/node_modules/**"],
        }),
        What::Go { target, test, flags } => json!({
            "type": "go", "request": "launch", "name": "debil",
            "mode": if *test { "test" } else { "debug" }, "program": target, "args": args,
            "buildFlags": flags, "env": env, "outputMode": "remote",
            // As `go test` does it.
            "cwd": if *test { target.as_path() } else { cwd },
        }),
        // CodeLLDB prints what the program prints only if it has no terminal of its own.
        _ if own_lldb => json!({
            "type": "lldb", "request": "launch", "name": "debil",
            "program": program, "args": args, "cwd": cwd, "env": env, "terminal": "console",
            "sourceLanguages": ["rust", "cpp"],
        }),
        _ => json!({
            "type": "lldb-dap", "request": "launch", "name": "debil",
            "program": program, "args": args, "cwd": cwd, "env": env,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split(' ').filter(|w| !w.is_empty()).map(String::from).collect()
    }

    #[test]
    fn a_command_line_is_all_a_debugger_needs() {
        let dir = tempfile::tempdir().unwrap();
        let read = |line: &str| read(line, dir.path());
        let plan = read("A=1 B='x y' python tool.py --fast 'a b'").unwrap();
        assert_eq!(plan.env["B"], "x y");
        assert_eq!(plan.args, ["--fast", "a b"]);
        assert!(matches!(&plan.what, What::Python { module: false, target, .. } if target == "tool.py"));
        let plan = read("python -m pytest a.py::test_x").unwrap();
        assert!(matches!(&plan.what, What::Python { module: true, target, .. } if target == "pytest"));

        let plan = read("cargo test -p core --lib name -- --exact").unwrap();
        let cargo = words("test -p core --lib --no-run --message-format=json-render-diagnostics");
        assert_eq!(plan.what, What::Cargo { words: cargo, test: true });
        assert_eq!(plan.args, ["name", "--exact"]);
        let plan = read("cargo +nightly run --bin x -- one").unwrap();
        let cargo = words("+nightly build --bin x --message-format=json-render-diagnostics");
        assert_eq!(plan.what, What::Cargo { words: cargo, test: false });
        assert_eq!(plan.args, ["one"]);

        let plan = read("npm run dev").unwrap();
        assert_eq!((plan.kind(), plan.args), (Kind::JavaScript, words("run dev")));
        for (line, why) in [
            ("", "no command"),
            ("python 'a", "quote"),
            ("python", "which Python file"),
            ("cargo doc", "cargo run"),
            ("./missing", "no program"),
            ("make all", "no debugger"),
        ] {
            let error = format!("{:#}", read(line).unwrap_err());
            assert!(error.contains(why), "{line}: {error}");
        }
    }

    #[test]
    fn python_files_that_run_on_their_own_are_offered() {
        let dir = tempfile::tempdir().unwrap();
        let main = "if __name__ == \"__main__\":\n    pass\n";
        for (name, text) in [("price.py", main), ("lib.py", "x = 1"), ("main.py", ""), ("a b.py", main)] {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let found = targets(dir.path(), None).into_iter().map(|t| t.command).collect::<Vec<_>>();
        assert_eq!(found, ["python main.py", "python 'a b.py'", "python price.py"]);
    }

    #[test]
    fn the_test_at_the_cursor_is_found() {
        let rust = "fn a() {}\n\nmod tests {\n    #[test]\n    fn one() {\n        x();\n    }\n\n    #[tokio::test]\n    async fn two() {\n        fn inner() {}\n        y();\n    }\n    fn helper() {\n        z();\n    }\n}\n";
        let at = |line| rust_test(rust, line).map(|(name, path)| format!("{}::{name}", path.join("::")));
        assert_eq!(at(1), None);
        assert_eq!(at(4).as_deref(), Some("tests::one"), "on the attribute");
        assert_eq!(at(6).as_deref(), Some("tests::one"));
        assert_eq!(at(9).as_deref(), Some("tests::two"), "on the attribute of a later one");
        assert_eq!(at(12).as_deref(), Some("tests::two"));
        assert_eq!(at(15), None, "a function that is no test");

        let two = "#[test]\nfn one() {}\n\n#[ignore]\n#[test]\nfn two() {}\n";
        let at = |line| rust_test(two, line).map(|(name, _)| name);
        assert_eq!(at(4).as_deref(), Some("two"), "on the first of its attributes");

        let python = "def helper():\n    pass\n\nclass TestA:\n    def test_one(self):\n        pass\n\n    def setup(self):\n        pass\n\ndef test_two():\n    x = 1\n";
        let at = |line| python_test(python, line);
        assert_eq!(at(2), None);
        assert_eq!(at(6).as_deref(), Some("TestA::test_one"));
        assert_eq!(at(9), None);
        assert_eq!(at(12).as_deref(), Some("test_two"));
    }

    #[test]
    fn go_is_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("tax")).unwrap();
        let read = |line: &str| read(line, dir.path());
        let plan = read("go test -run '^TestA$' -tags x -v ./tax").unwrap();
        let target = dir.path().join("./tax");
        assert_eq!(plan.what, What::Go { target, test: true, flags: words("-tags x") });
        assert_eq!(plan.args, ["-test.run", "^TestA$", "-test.v"]);
        let plan = read("go run . -v two").unwrap();
        assert_eq!((plan.kind(), plan.args), (Kind::Go, words("-v two")));
        assert!(read("go test ./...").is_err());
        assert!(read("go build").is_err());
    }

    #[test]
    fn tests_of_other_languages_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let of = |name: &str, text: &str, line: u32| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            tests(dir.path(), &path, &[line]).remove(0)
        };
        let go = "package tax\n\nfunc TestA(t *testing.T) {\n}\n\nfunc help() {}\n";
        assert_eq!(of("tax/a_test.go", go, 3).as_deref(), Some("go test -run '^TestA$' ./tax"));
        assert_eq!(of("tax/a_test.go", go, 6), None, "a function that is no test");
        let py = "class A:\n    def test_a(self):\n        pass\nasync def test_b(): pass\ndef x(): pass\n";
        assert_eq!(marked_tests("py", py), [(2, "test_a".into()), (4, "test_b".into())]);
        let rs = "#[tokio::test]\n#[ignore]\nasync fn a() {}\nfn b() {}\n    #[test]\n    fn c() {}\n";
        assert_eq!(marked_tests("rs", rs), [(3, "a".into()), (6, "c".into())]);
        let js = "describe('p', () => {\n  it('adds a+b', () => {})\n})\n";
        let words = |command: Option<String>| shlex::split(&command.unwrap()).unwrap();
        let node = ["node", "--test", r"--test-name-pattern=^adds a\+b$", "p.test.js"];
        assert_eq!(words(of("p.test.js", js, 2)), node);
        assert_eq!(of("p.js", js, 2), None);
        std::fs::write(dir.path().join("package.json"), r#"{"devDependencies": {"vitest": "4"}}"#).unwrap();
        let vitest = words(of("p.test.js", js, 2));
        assert_eq!(vitest, ["npx", "vitest", "run", "--no-file-parallelism", "-t", r"adds a\+b", "p.test.js"]);
    }

    #[test]
    fn cargo_says_which_program_it_made() {
        let line = |kind: &str, name: &str, test: bool| {
            json!({
                "reason": "compiler-artifact", "manifest_path": "/w/core/Cargo.toml",
                "target": { "kind": [kind], "name": name }, "profile": { "test": test },
                "executable": format!("/w/target/{name}"),
            })
            .to_string()
        };
        let one = line("bin", "app", false);
        assert_eq!(made_by_cargo(&one, false).unwrap(), ("/w/target/app".into(), None));
        let test = made_by_cargo(&line("lib", "core", true), true).unwrap();
        assert_eq!(test.1.as_deref(), Some(Path::new("/w/core")));
        let two = format!("{one}\nnoise\n{}", line("bin", "other", false));
        let error = made_by_cargo(&two, false).unwrap_err().to_string();
        assert!(error.contains("--bin app, --bin other"), "{error}");
        assert!(made_by_cargo("", false).is_err());
    }
}
