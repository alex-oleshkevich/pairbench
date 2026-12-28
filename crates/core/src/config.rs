//! Settings, the agents people can pick, and ACP registry files.

use crate::store::{read_or_keep, write_json};
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

pub const PUBLIC_REGISTRY: &str =
    "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    Claude,
    Codex,
    #[default]
    Acp,
    OpenAi,
}

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Backend::Claude => "Claude Agent SDK",
            Backend::Codex => "Codex SDK",
            Backend::Acp => "Agent Client Protocol",
            Backend::OpenAi => "OpenAI-compatible API",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub description: String,
    pub backend: Backend,
    pub enabled: bool,
    /// Program for process-based agents. A bare name is looked up on PATH.
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Leave out the user's MCP servers, hooks and settings.
    pub clean: bool,
    pub model: Option<String>,
    /// Used by quick review, which then switches back; the session's model if empty.
    pub review_model: Option<String>,
    /// A small model for Smart mode's checks, Adaptive, subagents and short texts.
    pub fast_model: Option<String>,
    pub base_url: String,
    /// Name of the variable that holds the key, never the key itself.
    pub key_env: String,
    pub headers: BTreeMap<String, String>,
    /// What commands of an API agent may do.
    pub sandbox: crate::sandbox::Level,
    /// An API agent asks before it reads or edits any file that Git ignores. Without it, only
    /// those that look like keys and passwords are asked about.
    pub ask_ignored: bool,
    /// Folders commands may write to as well, such as the cache of a package manager.
    pub sandbox_folders: Vec<PathBuf>,
    /// An API agent does everything itself.
    pub no_subagents: bool,
    /// Size of the model's context, for trimming old tool output.
    pub context_window: Option<u64>,
    /// Whether a key was put into the keyring; unknown in older settings. Asking the keyring for
    /// nothing makes some desktops offer to create one.
    pub stored_key: Option<bool>,
    /// What its models cost, where that is not known or not right.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub prices: BTreeMap<String, crate::price::Price>,
    /// What the registry last said about how to start it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registry: Option<Start>,
    /// Filled in from the keyring at run time.
    #[serde(skip)]
    pub api_key: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Start {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

impl Agent {
    /// Whether the program exists. `None` for agents that are not processes.
    pub fn installed(&self) -> Option<bool> {
        match self.backend {
            Backend::OpenAi => None,
            _ => Some(find_program(&self.command).is_some()),
        }
    }

    /// Takes over what the registry says now, except for what a person has changed. Gives
    /// whether that made a difference.
    pub fn follow(&mut self, new: &Agent) -> bool {
        let before = self.clone();
        let now = Start {
            command: new.command.clone(),
            args: new.args.clone(),
            env: new.env.clone(),
        };
        match self.registry.replace(now.clone()) {
            Some(old) => {
                if (&self.command, &self.args) == (&old.command, &old.args) {
                    (self.command, self.args) = (now.command, now.args);
                }
                for name in old.env.keys().chain(now.env.keys()) {
                    if self.env.get(name) == old.env.get(name) {
                        match now.env.get(name) {
                            Some(value) => self.env.insert(name.clone(), value.clone()),
                            None => self.env.remove(name),
                        };
                    }
                }
            }
            // From before this was kept, so nobody knows who set a variable.
            None => {
                (self.command, self.args) = (now.command, now.args);
                for (name, value) in now.env {
                    self.env.entry(name).or_insert(value);
                }
            }
        }
        *self != before
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    /// Off by default, like the original.
    pub notifications: bool,
    pub default_agent: String,
    pub agents: Vec<Agent>,
    pub last_dir: Option<PathBuf>,
    /// Reopen on the editor rather than the agent surface.
    pub editor_surface: bool,
    pub font_size: f32,
    /// Fonts of the window and of code; those that come with the app if empty.
    pub font: String,
    pub code_font: String,
    /// Follows `font_size` if not set.
    pub code_font_size: Option<f32>,
    /// OpenAI-compatible agent whose small model completes code in the editor. Off if empty.
    pub tab_agent: String,
    /// What was copied last helps Tab.
    pub tab_clipboard: bool,
    /// So does the end of the conversation with the agent.
    pub tab_chat: bool,
    pub tab_pace: Pace,
    /// Tab also offers edits in other places of the file.
    pub tab_jump: bool,
    /// Buttons above functions in the editor.
    pub lenses: bool,
    /// Models that write code on Ctrl+I, by agent. The small one of the agent otherwise.
    pub inline_models: BTreeMap<String, String>,
    /// Agents hear what was edited and run in the app since their last answer.
    pub tell_edits: bool,
    /// Problems a language server finds after the edits of an agent go back to it.
    pub tell_problems: bool,
    /// Program for the terminal; the shell of the person if empty.
    pub shell: String,
    /// `docker` or `podman`, or where it is; found by itself if empty.
    pub container_program: String,
    /// Programs on a server may use the ssh keys of this computer.
    pub forward_ssh_agent: bool,
    /// Projects whose dev container a person does not want to be offered again.
    pub without_container: BTreeSet<PathBuf>,
    /// Browser program for the panel; the first one found if empty.
    pub browser: String,
    /// GitLab, Gitea and Forgejo, by the name of the computer. The tokens are in the keyring.
    pub forges: BTreeMap<String, crate::pull::Login>,
    /// MCP servers with a sign-in in the keyring, by address.
    pub signed_in: Vec<String>,
    /// Agents may ask to use mouse, keyboard and screen of this computer.
    pub computer_use: bool,
    /// The only program they may use there. All if it is empty.
    pub computer_program: String,
    /// Web links in a conversation open in the browser tab.
    pub links_in_app: bool,
    /// Links were offered to open in the app once.
    pub links_offered: bool,
    pub sidebar: Sidebar,
    /// The overview stands beside a session.
    pub details: bool,
    /// New sessions stop once they have cost this many dollars.
    pub spend_limit: Option<f64>,
    /// How a model was last used, by agent and model.
    pub tunings: BTreeMap<String, crate::store::Tuning>,
    /// The page with all sessions shows them in columns.
    pub board: bool,
    /// Shortcuts a person changed, by the name of the action.
    pub keys: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Grouping {
    /// By time: today, yesterday and so on.
    #[default]
    Recent,
    Workspace,
    Status,
    Folder,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filter {
    /// Everything but finished sessions.
    #[default]
    Open,
    Working,
    NeedsYou,
    Unread,
    Done,
}

/// How soon Tab suggests something.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pace {
    Eager,
    #[default]
    Normal,
    Calm,
}

/// How the list of sessions is arranged.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sidebar {
    pub grouping: Grouping,
    pub filter: Filter,
    /// Only the sessions of this workspace.
    pub space: Option<String>,
    /// Sort by when a session began instead of when it last changed.
    pub by_created: bool,
    /// In pixels, once somebody dragged its edge.
    pub width: Option<u32>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            computer_use: false,
            computer_program: String::new(),
            links_in_app: false,
            links_offered: false,
            notifications: false,
            default_agent: "claude".into(),
            agents: builtin_agents(),
            last_dir: None,
            editor_surface: false,
            font_size: 14.,
            font: String::new(),
            code_font: String::new(),
            code_font_size: None,
            tab_agent: String::new(),
            tab_clipboard: false,
            tab_chat: false,
            tab_pace: Pace::Normal,
            inline_models: BTreeMap::new(),
            tab_jump: true,
            lenses: true,
            tell_edits: true,
            tell_problems: true,
            shell: String::new(),
            container_program: String::new(),
            forward_ssh_agent: false,
            without_container: BTreeSet::new(),
            browser: String::new(),
            signed_in: vec![],
            forges: BTreeMap::new(),
            sidebar: Sidebar::default(),
            details: true,
            spend_limit: None,
            tunings: BTreeMap::new(),
            board: false,
            keys: BTreeMap::new(),
        }
    }
}

fn builtin_agents() -> Vec<Agent> {
    vec![
        Agent {
            id: "claude".into(),
            name: "Claude".into(),
            description: "Claude with your own CLI login".into(),
            backend: Backend::Claude,
            enabled: true,
            command: "claude".into(),
            ..Agent::default()
        },
        Agent {
            id: "codex".into(),
            name: "Codex".into(),
            description: "OpenAI Codex with your own login".into(),
            backend: Backend::Codex,
            enabled: true,
            command: "codex".into(),
            ..Agent::default()
        },
        Agent {
            id: "openai".into(),
            name: "OpenAI API".into(),
            description: "Any model behind /chat/completions".into(),
            backend: Backend::OpenAi,
            base_url: "https://api.openai.com/v1".into(),
            stored_key: Some(false),
            key_env: "OPENAI_API_KEY".into(),
            ..Agent::default()
        },
        Agent {
            id: "local".into(),
            name: "Local model".into(),
            description: "Ollama, llama.cpp, vLLM or LM Studio on this machine".into(),
            backend: Backend::OpenAi,
            base_url: "http://localhost:11434/v1".into(),
            stored_key: Some(false),
            ..Agent::default()
        },
    ]
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        let mut settings: Settings = read_or_keep(path).unwrap_or_default();
        for agent in builtin_agents() {
            if !settings.agents.iter().any(|a| a.id == agent.id) {
                settings.agents.push(agent);
            }
        }
        settings
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_json(path, self)
    }
}

pub fn config_dir() -> PathBuf {
    base_dir("DEBIL_CONFIG_DIR", "XDG_CONFIG_HOME", ".config")
}

pub fn data_dir() -> PathBuf {
    base_dir("DEBIL_DATA_DIR", "XDG_DATA_HOME", ".local/share")
}

fn base_dir(own: &str, xdg: &str, fallback: &str) -> PathBuf {
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    var(own).unwrap_or_else(|| {
        var(xdg)
            .unwrap_or_else(|| home().join(fallback))
            .join("debil")
    })
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into())
}

static SHELL_PATH: OnceLock<String> = OnceLock::new();

/// Apps started from a launcher miss what shell profiles add to PATH. Asks the login
/// shell once and remembers the entries we lack. Blocks for up to five seconds.
pub fn load_shell_path() {
    let current = std::env::var("PATH").unwrap_or_default();
    let mut parts: Vec<String> = std::env::split_paths(&current)
        .map(|p| p.display().to_string())
        .collect();
    #[cfg(unix)]
    if let Some(shell) = shell_path() {
        for part in shell.split(':') {
            if !part.is_empty() && !parts.iter().any(|p| p == part) {
                parts.push(part.into());
            }
        }
    }
    let joined = std::env::join_paths(parts)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or(current);
    let _ = SHELL_PATH.set(joined);
}

#[cfg(unix)]
fn shell_path() -> Option<String> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let shell = std::env::var("SHELL").ok()?;
    let mut child = Command::new(shell)
        .args(["-ilc", "printf '\\n__debil__%s\\n' \"$PATH\""])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout, &mut text);
        let _ = tx.send(text);
    });
    let text = rx.recv_timeout(Duration::from_secs(5));
    crate::process::signal_group(Some(child.id()), 9);
    let _ = child.wait();
    let text = String::from_utf8_lossy(&text.ok()?).into_owned();
    text.lines()
        .find_map(|l| l.strip_prefix("__debil__"))
        .map(String::from)
}

pub fn search_path() -> String {
    SHELL_PATH
        .get()
        .cloned()
        .unwrap_or_else(|| std::env::var("PATH").unwrap_or_default())
}

pub fn find_program(name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let name = match name.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None => PathBuf::from(name),
    };
    if name.components().count() > 1 {
        return name.is_file().then_some(name);
    }
    std::env::split_paths(&search_path())
        .map(|dir| dir.join(&name))
        .find(|p| is_executable(p))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
}

/// Agents from an ACP registry document. Binary distributions are never downloaded:
/// their command has to be installed already. `npx` and `uvx` packages run as they are.
pub fn parse_registry(registry: &Value) -> Vec<Agent> {
    let platform = format!(
        "{}-{}",
        if cfg!(target_os = "macos") {
            "darwin"
        } else {
            std::env::consts::OS
        },
        std::env::consts::ARCH
    );
    let strings = |v: &Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect()
    };
    let mut agents = Vec::new();
    for entry in registry["agents"].as_array().into_iter().flatten() {
        let Some(id) = entry["id"].as_str() else {
            continue;
        };
        let distribution = &entry["distribution"];
        let binary = &distribution["binary"][&platform];
        let binary_command = binary["cmd"].as_str().map(|cmd| {
            // `./agent` is relative to an archive we do not unpack.
            let name = cmd
                .strip_prefix("./")
                .map(|c| c.rsplit('/').next().unwrap_or(c))
                .unwrap_or(cmd);
            (name.to_owned(), strings(&binary["args"]), &binary["env"])
        });
        let installed = binary_command
            .as_ref()
            .is_some_and(|(cmd, ..)| find_program(cmd).is_some());
        let package = |runner: &str, key: &str, flags: &[&str]| {
            let spec = &distribution[key];
            spec["package"].as_str().map(|package| {
                let mut args: Vec<String> = flags.iter().map(|f| f.to_string()).collect();
                args.push(package.into());
                args.extend(strings(&spec["args"]));
                (runner.to_owned(), args, &spec["env"])
            })
        };
        let launch = binary_command
            .clone()
            .filter(|_| installed)
            .or_else(|| package("npx", "npx", &["--yes"]))
            .or_else(|| package("uvx", "uvx", &[]))
            .or(binary_command);
        let Some((command, args, env)) = launch else {
            continue;
        };
        let env = env
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())));
        let start = Start {
            command,
            args,
            env: env.collect(),
        };
        agents.push(Agent {
            id: format!("acp:{id}"),
            name: entry["name"].as_str().unwrap_or(id).into(),
            description: entry["description"].as_str().unwrap_or_default().into(),
            backend: Backend::Acp,
            command: start.command.clone(),
            args: start.args.clone(),
            env: start.env.clone(),
            registry: Some(start),
            ..Agent::default()
        });
    }
    agents
}

pub fn local_registry_path(config: &Path) -> PathBuf {
    config.join("acp").join("registry.json")
}

/// Creates the local registry file with one disabled-by-default example on first use.
pub fn ensure_local_registry(config: &Path) -> Result<PathBuf> {
    let path = local_registry_path(config);
    if !path.exists() {
        write_json(
            &path,
            &json!({ "version": "1.0.0", "agents": [], "extensions": [] }),
        )?;
    }
    Ok(path)
}

pub fn load_local_registry(config: &Path) -> Result<Vec<Agent>> {
    let path = local_registry_path(config);
    if !path.exists() {
        return Ok(vec![]);
    }
    let text = std::fs::read_to_string(&path)?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON", path.display()))?;
    Ok(parse_registry(&value))
}

pub async fn fetch_public_registry() -> Result<Vec<Agent>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()?;
    let value: Value = client
        .get(PUBLIC_REGISTRY)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(parse_registry(&value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_prefers_installed_binaries_and_never_downloads() {
        let platform = format!(
            "{}-{}",
            if cfg!(target_os = "macos") {
                "darwin"
            } else {
                std::env::consts::OS
            },
            std::env::consts::ARCH
        );
        let registry = json!({ "agents": [
            { "id": "a", "name": "A", "distribution": { "binary": { &platform: { "archive": "https://x", "cmd": "sh", "args": ["acp"] } } } },
            { "id": "b", "name": "B", "distribution": {
                "binary": { &platform: { "cmd": "./dist/no-such-agent" } },
                "npx": { "package": "b@1", "args": ["--acp"], "env": { "X": "1" } } } },
            { "id": "c", "name": "C", "distribution": { "binary": { &platform: { "cmd": "./dist/no-such-agent" } } } },
            { "id": "d", "distribution": { "binary": { "other-os": { "cmd": "d" } } } },
            { "name": "no id" }
        ] });
        let agents = parse_registry(&registry);
        assert_eq!(agents.len(), 3);
        assert_eq!(
            (agents[0].command.as_str(), agents[0].args.clone()),
            ("sh", vec!["acp".into()])
        );
        assert_eq!(agents[1].args, ["--yes", "b@1", "--acp"]);
        assert_eq!(agents[1].env["X"], "1");
        assert_eq!(
            (agents[2].command.as_str(), agents[2].installed()),
            ("no-such-agent", Some(false))
        );
    }

    #[test]
    fn the_registry_does_not_undo_what_a_person_changed() {
        let entry = |package: &str, env: Value| {
            let npx = json!({ "package": package, "env": env });
            parse_registry(&json!({ "agents": [{ "id": "a", "distribution": { "npx": npx } }] }))
                .remove(0)
        };
        let mut agent = entry("a@1", json!({ "KEPT": "1", "MINE": "1", "GONE": "1" }));
        assert!(!agent.clone().follow(&agent.clone()));
        agent.env.insert("MINE".into(), "2".into());
        agent.env.insert("OWN".into(), "3".into());
        let new = entry("a@2", json!({ "KEPT": "9", "MINE": "9", "NEW": "9" }));
        assert!(agent.follow(&new));
        assert_eq!(agent.args, ["--yes", "a@2"]);
        let env = json!({ "KEPT": "9", "MINE": "2", "NEW": "9", "OWN": "3" });
        assert_eq!(json!(agent.env), env);

        agent.args.push("--mine".into());
        agent.follow(&entry("a@3", json!({})));
        assert_eq!(agent.args, ["--yes", "a@2", "--mine"]);
    }

    #[test]
    fn settings_keep_builtin_agents_and_never_store_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut settings = Settings::load(&path);
        settings.agents.retain(|a| a.id == "openai");
        settings.agents[0].api_key = Some("sk-secret".into());
        settings.agents[0].enabled = true;
        settings.save(&path).unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("sk-secret")
        );
        let settings = Settings::load(&path);
        assert_eq!(settings.agents.len(), 4);
        assert!(settings.agents[0].enabled);
        std::fs::write(&path, "{\"agents\": [").unwrap();
        Settings::load(&path).save(&path).unwrap();
        let kept = std::fs::read_to_string(crate::store::broken(&path)).unwrap();
        assert_eq!(kept, "{\"agents\": [", "it can still be repaired");
    }
}
