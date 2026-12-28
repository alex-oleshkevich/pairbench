//! Containers of Docker or Podman, and the dev containers that a project describes in its
//! `devcontainer.json`. Those are built by the official command line tool, `devcontainer`.

use crate::config::find_program;
use crate::host::Host;
use anyhow::{Context as _, Result, bail, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, BufReader};

static CHOSEN: Mutex<String> = Mutex::new(String::new());

/// The program a person wants, or an empty text to look for it.
pub fn use_program(program: &str) {
    *CHOSEN.lock().expect("not poisoned") = program.into();
}

/// `docker`, or `podman` where only that is installed.
pub fn program() -> PathBuf {
    found().unwrap_or_else(|| "docker".into())
}

pub fn is_installed() -> bool {
    found().is_some()
}

fn found() -> Option<PathBuf> {
    let chosen = CHOSEN.lock().expect("not poisoned").clone();
    match chosen.is_empty() {
        false => Some(find_program(&chosen).unwrap_or_else(|| chosen.into())),
        true => find_program("docker").or_else(|| find_program("podman")),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub name: String,
    pub image: String,
    /// Who works in it, if that is not its usual user.
    pub user: Option<String>,
    /// The folder of ours it was made for, and the file that describes it.
    pub folder: Option<PathBuf>,
    pub settings: Option<PathBuf>,
}

impl Running {
    pub fn host(&self) -> Result<Host> {
        match &self.user {
            Some(user) => Host::container(&format!("{user}@{}", self.name)),
            None => Host::container(&self.name),
        }
    }
}

fn run(args: &[&str]) -> Result<String> {
    let program = program();
    let done = Command::new(&program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("{} could not be started", program.display()))?;
    if !done.status.success() {
        let said = String::from_utf8_lossy(&done.stderr);
        let last = said.lines().map(str::trim).rfind(|l| !l.is_empty());
        bail!("{}", last.unwrap_or("It failed without a reason"));
    }
    Ok(String::from_utf8_lossy(&done.stdout).into_owned())
}

const LIST: &str = "{{.Names}}\t{{.Image}}\t{{.Label \"devcontainer.local_folder\"}}\t\
                    {{.Label \"devcontainer.config_file\"}}\t{{.Label \"devcontainer.metadata\"}}";

/// The containers that run now.
pub fn running() -> Result<Vec<Running>> {
    Ok(run(&["ps", "--format", LIST])?
        .lines()
        .filter_map(line)
        .collect())
}

/// The project a dev container was made for and the file that describes it.
pub fn origin(host: &Host) -> Option<(PathBuf, PathBuf)> {
    let name = host.name().rsplit('@').next()?;
    let all = run(&["ps", "-a", "--format", LIST]).ok()?;
    let found = all.lines().filter_map(line).find(|c| c.name == name)?;
    Some((found.folder?, found.settings?))
}

fn line(line: &str) -> Option<Running> {
    let mut parts = line.splitn(5, '\t');
    let name = parts.next().filter(|n| !n.is_empty())?;
    let image = parts.next().unwrap_or_default();
    let folder = parts.next().filter(|f| !f.is_empty());
    let settings = parts.next().filter(|f| !f.is_empty());
    let layers = layers(parts.next().unwrap_or_default());
    // Every layer of the image may say it; the last one counts.
    let last = |key: &str| layers.iter().rev().find_map(|l| l[key].as_str());
    let user = last("remoteUser").or_else(|| last("containerUser"));
    Some(Running {
        name: name.into(),
        image: image.into(),
        user: user.map(String::from),
        folder: folder.map(PathBuf::from),
        settings: settings.map(PathBuf::from),
    })
}

/// What the image and the settings say, the most important last.
fn layers(metadata: &str) -> Vec<Value> {
    match serde_json::from_str(metadata) {
        Ok(Value::Array(layers)) => layers,
        Ok(one @ Value::Object(_)) => vec![one],
        _ => vec![],
    }
}

/// Where the folder of a project is in the container that was made for it.
pub fn home_of(container: &Running) -> Option<PathBuf> {
    let mounts = "{{range .Mounts}}{{.Source}}\t{{.Destination}}\n{{end}}";
    let mounts = run(&["inspect", "-f", mounts, &container.name]).ok()?;
    inside(&mounts, container.folder.as_ref()?)
}

/// The whole repository may be there, with the project somewhere in it.
fn inside(mounts: &str, folder: &Path) -> Option<PathBuf> {
    let places = mounts.lines().filter_map(|line| {
        let (from, to) = line.split_once('\t')?;
        let rest = folder.strip_prefix(from).ok()?;
        // Joining nothing would add a slash.
        let place = Path::new(to).join(rest).components().collect();
        Some((from.len(), place))
    });
    places.max_by_key(|p| p.0).map(|p| p.1)
}

/// Commands that set what `remoteEnv` says, by the name of the container.
static ENVIRONMENT: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);

/// For a shell in a container that was woken before.
pub(crate) fn environment(name: &str) -> String {
    let known = ENVIRONMENT.lock().expect("not poisoned");
    known.get(name).cloned().unwrap_or_default()
}

fn exports(metadata: &str) -> String {
    let mut all = BTreeMap::new();
    for layer in &layers(metadata) {
        let set = layer["remoteEnv"].as_object().into_iter().flatten();
        all.extend(set.map(|(name, value)| (name.clone(), value.clone())));
    }
    let good = |name: &str| {
        let fine = |c: char| c.is_ascii_alphanumeric() || c == '_';
        name.chars().all(fine) && !name.starts_with(|c: char| c.is_ascii_digit())
    };
    let mut script = String::new();
    for (name, value) in all.iter().filter(|(name, _)| good(name)) {
        match value.as_str() {
            Some(value) => script += &format!("{name}={}; export {name}; ", spelled(value)),
            None => script += &format!("unset {name}; "),
        }
    }
    script
}

/// A value for the shell, with `${containerEnv:NAME}` and `${localEnv:NAME}` in it.
fn spelled(value: &str) -> String {
    let (mut out, mut rest) = (String::new(), value);
    while let Some((before, after)) = rest.split_once("${") {
        let Some((what, end)) = after.split_once('}') else {
            break;
        };
        let mut parts = what.splitn(3, ':');
        let (kind, name) = (parts.next(), parts.next().unwrap_or_default());
        let default = parts.next().unwrap_or_default();
        out += &crate::host::quoted(before);
        let good = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        match kind {
            Some("containerEnv") if good => {
                out += &format!(
                    "\"${{{name}:-{}}}\"",
                    default.replace(['"', '$', '`', '\\'], "")
                );
            }
            Some("localEnv") => {
                let value = std::env::var(name).unwrap_or_else(|_| default.into());
                out += &crate::host::quoted(&value);
            }
            _ => out += &crate::host::quoted(&format!("${{{what}}}")),
        }
        rest = end;
    }
    out + &crate::host::quoted(rest)
}

const STATE: &str = "{{.State.Running}}\t{{index .Config.Labels \"devcontainer.local_folder\"}}\t\
                     {{index .Config.Labels \"devcontainer.config_file\"}}\t\
                     {{index .Config.Labels \"devcontainer.metadata\"}}";

/// Starts a container that was stopped. `name` may have a user in front.
pub(crate) fn wake(name: &str) -> Result<()> {
    let name = name.rsplit_once('@').map_or(name, |(_, name)| name);
    let state = run(&["inspect", "-f", STATE, name]);
    let state = state.with_context(|| format!("No connection to the container {name}"))?;
    let mut parts = state.trim_end_matches('\n').splitn(4, '\t');
    let mut next = || parts.next().unwrap_or_default();
    let (running, folder, settings, metadata) = (next(), next(), next(), next());
    let mut known = ENVIRONMENT.lock().expect("not poisoned");
    known.insert(name.into(), exports(metadata));
    drop(known);
    if running == "true" {
        return Ok(());
    }
    run(&["start", name]).with_context(|| format!("The container {name} did not start"))?;
    if settings.is_empty() || !Path::new(settings).is_file() {
        return Ok(());
    }
    // Docker knows nothing of `postStartCommand` and the like. What the settings want to run on
    // this computer is left for the dialog that asks before.
    let Some(tool) = find_program("devcontainer") else {
        return Ok(());
    };
    let done = Command::new(tool)
        .arg("run-user-commands")
        .arg("--docker-path")
        .arg(program())
        .args(["--container-id", name, "--workspace-folder", folder])
        .args(["--config", settings])
        .stdin(Stdio::null())
        .output()?;
    if !done.status.success() {
        // It runs, so the next try gets there.
        let said = String::from_utf8_lossy(&done.stderr);
        let last = said.lines().map(str::trim).rfind(|l| !l.is_empty());
        bail!(
            "The container {name} runs, but a command of its devcontainer.json failed: {}. \
             Try again to work in it anyway.",
            last.unwrap_or("no reason given")
        );
    }
    Ok(())
}

/// The files that describe the dev containers of a project, the usual one first.
pub fn settings(project: &Path) -> Vec<PathBuf> {
    let dir = project.join(".devcontainer");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path().join("devcontainer.json"))
        .collect();
    found.sort();
    let usual = [
        dir.join("devcontainer.json"),
        project.join(".devcontainer.json"),
    ];
    found.splice(0..0, usual);
    found.retain(|path| path.is_file());
    found
}

/// What to do with a dev container that is there already.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Build {
    Keep,
    /// Throws it away and makes a new one.
    Again,
    /// The same, and nothing of the image is taken from an earlier build.
    Clean,
}

/// Builds and starts the dev container of a project, or finds it if it is there. Gives the
/// folder of the project in it. `say` hears every line of the work.
pub async fn up(
    project: &Path,
    settings: &Path,
    build: Build,
    mut say: impl FnMut(String),
) -> Result<PathBuf> {
    let Some(tool) = find_program("devcontainer") else {
        bail!(
            "The program `devcontainer` is missing. Install it with \
             `npm install -g @devcontainers/cli`."
        );
    };
    let mut command = crate::process::command(&crate::process::Launch {
        program: tool.display().to_string(),
        args: vec!["up".into(), "--docker-path".into()],
        env: Default::default(),
        cwd: project.into(),
    });
    command
        .arg(program())
        .arg("--workspace-folder")
        .arg(project);
    command.arg("--config").arg(settings);
    if build != Build::Keep {
        command.arg("--remove-existing-container");
    }
    if build == Build::Clean {
        command.arg("--build-no-cache");
    }
    // Sessions find their container by its name, so the next one is called the same.
    let old = match build {
        Build::Keep => None,
        _ => made_for(project, settings).await,
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let _guard = crate::process::GroupGuard(child.id());
    let mut output = child.stdout.take().context("no output")?;
    let errors = child.stderr.take().context("no messages")?;
    let mut result = String::new();
    let (mut last, mut cause) = (None, None);
    crate::host::note(&format!(
        "Dev container of {} ({build:?})",
        project.display()
    ));
    let listen = async {
        let mut lines = BufReader::new(errors).split(b'\n');
        while let Ok(Some(line)) = lines.next_segment().await {
            let line = crate::process::strip_ansi(&String::from_utf8_lossy(&line));
            let line = line.trim_end();
            // Where the tool failed inside itself only hides what the build said.
            if !line.is_empty() && !line.trim_start().starts_with("at ") {
                last = Some(line.to_owned());
                if let Some(why) = reason(line) {
                    cause = Some(why);
                }
                crate::host::note(line);
                say(line.into());
            }
        }
    };
    let (read, ()) = tokio::join!(output.read_to_string(&mut result), listen);
    read?;
    let status = child.wait().await?;
    // The last line is for programs, and there is one even if it failed.
    let answer = result.lines().rev().find_map(|line| {
        let value: Value = serde_json::from_str(line).ok()?;
        value["outcome"].is_string().then_some(value)
    });
    let Some(answer) = answer else {
        bail!("{}", last.unwrap_or_else(|| status.to_string()));
    };
    if answer["outcome"] != "success" {
        // The tool only says that something failed.
        let why = cause
            .as_deref()
            .or(answer["description"].as_str())
            .or(answer["message"].as_str());
        bail!("{}", why.unwrap_or("The dev container could not be built"));
    }
    let id = answer["containerId"].as_str().context("it has no id")?;
    let folder = answer["remoteWorkspaceFolder"].as_str().unwrap_or("/");
    let id = id.to_owned();
    let name = tokio::task::spawn_blocking(move || run(&["inspect", "-f", "{{.Name}}", &id]));
    let name = name.await??;
    let name = name.trim().trim_start_matches('/');
    ensure!(!name.is_empty(), "The container has no name");
    let mut name = name.to_owned();
    if let Some(old) = old.filter(|old| *old != name) {
        let (from, to) = (name.clone(), old.clone());
        tokio::task::spawn_blocking(move || run(&["rename", &from, &to]))
            .await?
            .with_context(|| format!("The new container could not be called {old}"))?;
        name = old;
    }
    let host = match answer["remoteUser"].as_str() {
        Some(user) => Host::container(&format!("{user}@{name}")),
        None => Host::container(&name),
    };
    Ok(host?.join(folder))
}

/// The name of the container that was made from these settings.
async fn made_for(project: &Path, settings: &Path) -> Option<String> {
    let (project, settings) = (project.to_owned(), settings.to_owned());
    let look = move || {
        let all = run(&["ps", "-a", "--format", LIST]).ok()?;
        let mut all = all.lines().filter_map(line);
        let ours = |c: &Running| {
            c.folder.as_ref() == Some(&project) && c.settings.as_ref() == Some(&settings)
        };
        all.find(ours).map(|c| c.name)
    };
    tokio::task::spawn_blocking(look).await.ok()?
}

/// What Docker or a build says went wrong, if the line is about that.
fn reason(line: &str) -> Option<String> {
    let starts = ["Error response from daemon: ", "ERROR: ", "error: "];
    let found = (starts.iter()).find_map(|start| line.split_once(start).map(|(_, why)| why))?;
    let mut letters = found.trim().chars();
    let first = letters.next()?;
    Some(format!("{}{}", first.to_uppercase(), letters.as_str()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_reason_is_what_docker_says() {
        let line = "[2026-12-25T20:39:58.041Z] docker: Error response from daemon: no such mount";
        assert_eq!(super::reason(line).as_deref(), Some("No such mount"));
        assert_eq!(super::reason("Error: Command failed: docker run"), None);
    }

    use super::*;

    #[test]
    fn a_line_tells_who_works_there() {
        let about = r#"[{"remoteUser":"root"},{"remoteUser":"dev"},{"onCreateCommand":"x"}]"#;
        let found = line(&format!("app-1\tnode:24\t/home/me/app\t/f.json\t{about}")).unwrap();
        assert_eq!(found.host().unwrap().name(), "dev@app-1");
        assert_eq!(found.folder.as_deref(), Some(Path::new("/home/me/app")));
        assert_eq!(found.settings.as_deref(), Some(Path::new("/f.json")));
        let found = line("db\tpostgres:18\t\t\t").unwrap();
        assert_eq!((found.user, found.folder), (None, None));
        assert!(line("").is_none());
        // Who the container runs as matters only if nobody says who works in it.
        let about = r#"[{"remoteUser":"dev"},{"containerUser":"root"}]"#;
        let found = line(&format!("a\tb\t\t\t{about}")).unwrap();
        assert_eq!(found.user.as_deref(), Some("dev"));
    }

    #[test]
    fn finds_a_project_inside_what_is_mounted() {
        let mounts = "/home/me\t/host\n/home/me/repo\t/workspaces/repo\nvolume\t/data\n";
        let at = |folder: &str| inside(mounts, Path::new(folder));
        assert_eq!(at("/home/me/repo"), Some("/workspaces/repo".into()));
        assert_eq!(at("/home/me/repo/a/b"), Some("/workspaces/repo/a/b".into()));
        assert_eq!(at("/srv/app"), None);
    }

    #[cfg(unix)]
    #[test]
    fn sets_the_variables_of_the_settings() {
        let script = exports(
            r#"[{"remoteEnv":{"A":"old","GONE":"x"}},
                {"remoteEnv":{"A":"it's $HOME","B":"${containerEnv:BASE}/bin:${containerEnv:NONE:no}","GONE":null,"x;y":"z"}}]"#,
        );
        let done = Command::new("sh")
            .arg("-c")
            .arg(format!("{script}echo \"$A|$B|${{GONE-unset}}\""))
            .env("BASE", "/base")
            .env("GONE", "here")
            .output()
            .unwrap();
        let said = String::from_utf8(done.stdout).unwrap();
        assert_eq!(said.trim(), "it's $HOME|/base/bin:no|unset");
    }

    #[test]
    fn finds_the_settings_of_a_project() {
        let dir = tempfile::tempdir().unwrap();
        let place = |name: &str| dir.path().join(name);
        assert!(settings(dir.path()).is_empty());
        std::fs::create_dir_all(place(".devcontainer/web")).unwrap();
        for file in [".devcontainer/web/devcontainer.json", ".devcontainer.json"] {
            std::fs::write(place(file), "{}").unwrap();
        }
        let web = place(".devcontainer/web/devcontainer.json");
        assert_eq!(settings(dir.path()), [place(".devcontainer.json"), web]);
    }
}
