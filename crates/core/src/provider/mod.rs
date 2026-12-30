//! Providers turn one agent backend into the shared event stream.

pub mod acp;
pub mod claude;
pub mod codex;
pub mod openai;

use crate::config::{Agent, Backend};
use crate::customize::{Customizations, McpServer, Scope};
use crate::event::*;
use crate::oauth::Logins;
use crate::rules::{Effect, Rule, RuleStore, Subject, decide_for};
use crate::store::{Team, Tuning};
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

#[derive(Clone)]
pub struct SessionSpec {
    pub agent: Agent,
    pub cwd: PathBuf,
    /// Other folders the agent may work in as well.
    pub extra: Vec<PathBuf>,
    /// The folder whose permission rules apply; the original one when `cwd` is a worktree.
    pub project: PathBuf,
    /// What `cwd` is a copy of, for a subagent that has one of its own.
    pub original: Option<Arc<crate::rules::Original>>,
    pub mode: Mode,
    pub agent_mode: Option<String>,
    /// Other settings the agent brings along, by their id.
    pub agent_options: BTreeMap<String, String>,
    pub model: Option<String>,
    /// The provider's own session id.
    pub resume: Option<String>,
    /// Continue `resume` as a new session, leaving the original alone.
    pub fork: bool,
    /// Skip the user's own MCP servers, hooks and settings.
    pub clean: bool,
    /// One question nobody will come back to: no MCP servers, hooks or notes, and its
    /// folder is thrown away.
    pub short: bool,
    /// Where the OpenAI-compatible loop keeps the model's context.
    pub context_file: PathBuf,
    pub rules: Arc<RuleStore>,
    /// Our own session id.
    pub session: String,
    /// Hooks and MCP servers from the project may run.
    pub trusted: bool,
    pub team: Team,
    pub tuning: Tuning,
    /// Notes our own agent keeps about this project.
    pub memory_file: PathBuf,
    pub browser: Option<Arc<crate::browser::Hub>>,
    /// The Android emulators the person sees too.
    pub android: Option<Arc<crate::android::Hub>>,
    /// The debugger the person sees too.
    pub debugger: Option<Arc<crate::debug::Hub>>,
    /// The screen for terminal apps, which the person sees too.
    pub terminal_app: Option<Arc<crate::tui::Hub>>,
    /// The person lets agents use this computer.
    pub computer: Option<Arc<crate::computer::Computer>>,
    /// Sign-ins to MCP servers.
    pub logins: Arc<crate::oauth::Logins>,
    /// Our own MCP server, for agents that bring their own loop.
    pub bridge: Option<McpServer>,
    /// From whoever runs this core.
    pub given: Vec<McpServer>,
}

impl SessionSpec {
    /// The folders of the session, the working one first.
    pub(crate) fn folders(&self) -> Vec<PathBuf> {
        let mut folders = vec![self.cwd.clone()];
        folders.extend(self.extra.iter().cloned());
        folders
    }

    /// What the rules say, if any of them does.
    pub(crate) fn rule(&self, subject: &Subject) -> Option<Effect> {
        self.rule_in(&self.rules.for_project(&self.project), subject)
    }

    fn rule_in(&self, rules: &[Rule], subject: &Subject) -> Option<Effect> {
        decide_for(rules, subject, &self.folders(), &self.project, self.original.as_deref())
    }

    /// Whether a path is in one of the session's folders.
    fn inside(&self, path: &Path) -> bool {
        let path = crate::rules::resolve(&self.cwd, path);
        let mut folders = std::iter::once(&self.cwd).chain(&self.extra);
        folders.any(|dir| crate::rules::inside(dir, &path))
    }

    /// Whether a path in one of the session's folders is kept from agents, as `.gitignore` has it.
    fn ignored(&self, path: &Path) -> bool {
        let secret = || crate::safety::touches_secrets(&path.display().to_string());
        if !self.agent.ask_ignored && !secret() {
            return false;
        }
        let path = crate::rules::resolve(&self.cwd, path);
        let folders = std::iter::once(&self.cwd).chain(&self.extra);
        let mut folders = folders.map(|dir| crate::rules::resolve(dir, dir));
        let folder = folders.find(|dir| path.starts_with(dir));
        folder.is_some_and(|dir| crate::tools::kept_back(&dir, &path))
    }

    // Files in the home folder for other agents would cost tokens that the plain program does not use.
    fn reads_home(&self) -> bool {
        matches!(self.agent.backend, Backend::Claude | Backend::Codex)
    }

    /// What the files for agents say, for an agent that does not know them by itself.
    fn guide(&self, own: impl Fn(&Path, &Scope) -> bool) -> (String, Customizations) {
        if self.clean || self.short {
            return Default::default();
        }
        let mut custom = crate::customize::load_all(&self.cwd, &self.extra, self.trusted);
        let foreign = |path: &Path, scope: &Scope| {
            !own(path, scope) && !(self.reads_home() && *scope == Scope::User)
        };
        custom.rules.retain(|r| foreign(&r.path, &r.scope));
        custom.skills.retain(|s| foreign(&s.path, &s.scope));
        custom.subagents.retain(|s| foreign(&s.path, &s.scope));
        (custom.guide(), custom)
    }

    /// The MCP servers to hand to the agent, and what is wrong with those that are left out.
    fn servers(&self) -> (Vec<McpServer>, Vec<String>) {
        let mut servers = Vec::new();
        let mut problems = Vec::new();
        if !self.clean && !self.short {
            for mut server in crate::customize::load(&self.cwd, self.trusted).servers {
                let own = server.scope == Scope::User
                    || crate::customize::known_to_claude(&server, &self.cwd);
                if server.config.disabled || self.reads_home() && own {
                    continue;
                }
                match server.config.ready(&self.cwd) {
                    Ok(config) => {
                        server.config = config;
                        servers.push(server);
                    }
                    Err(error) => problems.push(format!(
                        "The MCP server {} is left out: {error:#}",
                        server.name
                    )),
                }
            }
        }
        self.sign(&mut servers);
        servers.extend(self.bridge.clone());
        if !self.short {
            servers.extend(self.given.clone());
        }
        (servers, problems)
    }

    /// Whether a problem with a file is worth a word in each conversation. All are listed under
    /// “Customize”.
    fn concerns(&self, problem: &str) -> bool {
        let file = problem.split(": ").next().unwrap_or_default();
        // Claude Code reads these itself and may know more than we do. Others do not read them.
        if self.agent.backend != Backend::OpenAi && file.contains(".claude/")
            || self.reads_home() && file.starts_with('~')
        {
            return false;
        }
        // A skill or rule for every project, which this one may not need. A hook may guard something.
        !(file.starts_with('~') && file.ends_with(".md"))
    }

    /// Tells the person what is wrong with their files before the work begins.
    fn report(&self, io: &Io) {
        if self.clean || self.short {
            return;
        }
        let mut problems =
            crate::customize::load_all(&self.cwd, &self.extra, self.trusted).problems;
        problems.retain(|text| self.concerns(text));
        // Our own agent starts them itself and tells how that went.
        if self.agent.backend != Backend::OpenAi {
            problems.extend(self.servers().1);
        }
        for text in problems {
            io.send(Event::problem(text));
        }
    }

    /// Adds what a person signed in with.
    fn sign(&self, servers: &mut [McpServer]) {
        for server in servers {
            let config = &mut server.config;
            let own = config.headers.keys();
            if own
                .into_iter()
                .any(|h| h.eq_ignore_ascii_case("authorization"))
            {
                continue;
            }
            if let Some(header) = self.logins.header(&config.url) {
                config.headers.insert("Authorization".into(), header);
            }
        }
    }

    /// Renews sign-ins that end soon, before the agent gets them.
    pub async fn renew_logins(&self) {
        if self.clean || self.short {
            return;
        }
        renew_logins(&self.logins, &self.servers().0).await;
    }
}

/// All at once, as each may take its time.
pub async fn renew_logins(logins: &Arc<Logins>, servers: &[McpServer]) {
    futures::future::join_all(servers.iter().map(|server| async {
        let config = &server.config;
        if let Err(error) = logins.renew(&config.url, &config.oauth).await {
            log::warn!("sign-in to {}: {error:#}", server.name);
        }
    }))
    .await;
}

pub struct Io {
    pub commands: UnboundedReceiver<Command>,
    pub events: UnboundedSender<Event>,
}

impl Io {
    pub fn send(&self, event: Event) {
        let _ = self.events.send(event);
    }
}

/// Runs one session until it is shut down or its process ends. Nothing starts before
/// the first prompt; settings that arrive earlier are folded into the launch.
pub async fn run(mut spec: SessionSpec, mut io: Io) {
    let events = io.events.clone();
    let first = loop {
        match io.commands.recv().await {
            Some(Command::Prompt(text)) => break text,
            Some(Command::SetMode(mode)) => spec.mode = mode,
            Some(Command::SetAgentMode(mode)) => spec.agent_mode = Some(mode),
            Some(Command::SetAgentOption { id, value }) => {
                spec.agent_options.insert(id, value);
            }
            Some(Command::SetModel(model)) => {
                spec.model = Some(model);
                spec.team = Team::Single;
            }
            Some(Command::SetTeam(team)) => spec.team = team,
            Some(Command::SetTuning(tuning)) => spec.tuning = tuning,
            Some(Command::Shutdown) | None => {
                let _ = events.send(Event::Stopped { error: None });
                return;
            }
            Some(_) => {}
        }
    };
    spec.report(&io);
    let result = match spec.agent.backend {
        Backend::Claude => claude::run(spec, io, first).await,
        Backend::Codex => codex::run(spec, io, first).await,
        Backend::Acp => acp::run(spec, io, first).await,
        Backend::OpenAi => openai::run(spec, io, first).await,
    };
    let _ = events.send(Event::Stopped {
        error: result.err().map(|e| format!("{e:#}")),
    });
}

/// The longest side a picture is sent with. Models shrink larger ones anyway, and some refuse them.
const MAX_SIDE: u32 = 2000;
const MAX_PICTURE: usize = 3_500_000;

/// A picture as models take it: PNG or JPEG, not too large, and the right way up.
fn fit_picture(bytes: Vec<u8>) -> Result<(&'static str, Vec<u8>)> {
    use image::{DynamicImage, ImageDecoder as _, ImageFormat, ImageReader};
    use std::io::Cursor;
    let reader = ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?;
    let format = reader.format();
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    let kind = match format {
        Some(ImageFormat::Png) => Some("image/png"),
        Some(ImageFormat::Jpeg) => Some("image/jpeg"),
        _ => None,
    };
    if let Some(kind) = kind.filter(|_| width.max(height) <= MAX_SIDE)
        && bytes.len() <= MAX_PICTURE
    {
        drop(decoder);
        return Ok((kind, bytes));
    }
    // A photo says in a note how it was held, which is lost here.
    let turn = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(turn);
    if width.max(height) > MAX_SIDE {
        picture = picture.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle);
    }
    let write = |picture: &DynamicImage, format| -> Result<Vec<u8>> {
        let mut out = Cursor::new(Vec::new());
        picture.write_to(&mut out, format)?;
        Ok(out.into_inner())
    };
    if format != Some(ImageFormat::Jpeg) {
        let png = write(&picture, ImageFormat::Png)?;
        if png.len() <= MAX_PICTURE {
            return Ok(("image/png", png));
        }
    }
    let flat = DynamicImage::ImageRgb8(picture.to_rgb8());
    Ok(("image/jpeg", write(&flat, ImageFormat::Jpeg)?))
}

/// Pictures as (media type, base64). One that cannot be read is reported and left out.
pub(crate) fn load_images(paths: &[PathBuf], io: &Io) -> Vec<(&'static str, String)> {
    use base64::Engine as _;
    paths
        .iter()
        .filter_map(|path| {
            match std::fs::read(path)
                .map_err(Into::into)
                .and_then(fit_picture)
            {
                Ok((kind, bytes)) => Some((
                    kind,
                    base64::engine::general_purpose::STANDARD.encode(bytes),
                )),
                Err(error) => {
                    io.send(Event::notice(
                        Level::Warning,
                        format!(
                            "{} could not be attached: {error:#}. PNG, JPEG, GIF and WebP work.",
                            path.display()
                        ),
                    ));
                    None
                }
            }
        })
        .collect()
}

pub fn image_type(path: &Path) -> &'static str {
    let extension = path.extension().unwrap_or_default().to_ascii_lowercase();
    match extension.to_str().unwrap_or_default() {
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => "image/png",
    }
}

/// Whether a message can join the turn that is running. ACP has no way to do that.
pub fn can_steer(backend: Backend) -> bool {
    backend != Backend::Acp
}

pub fn can_fuse(backend: Backend) -> bool {
    matches!(backend, Backend::Claude | Backend::OpenAi)
}

/// Whether each message can go to another model.
pub fn can_adapt(backend: Backend) -> bool {
    backend != Backend::Acp
}

/// Whether `/compact` means something to the agent.
pub fn can_compact(backend: Backend) -> bool {
    backend != Backend::Acp
}

/// What a person reads when an agent's program has no account to work with.
pub const SIGN_IN: &str = "This agent is not signed in. Sign in, then try again.";

/// Whether an agent failed since nobody is signed in to it.
pub fn needs_sign_in(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    [
        "not logged in",
        "run /login",
        "codex login",
        "oauth token has expired",
        "invalid authentication credentials",
    ]
    .iter()
    .any(|words| error.contains(words))
}

/// The command that signs in to an agent, for a terminal. None if it has no account of its own.
pub fn sign_in(agent: &Agent) -> Option<String> {
    let words: &[&str] = match agent.backend {
        Backend::Claude => &["auth", "login"],
        Backend::Codex => &["login"],
        _ => return None,
    };
    let quoted = |word: &str| shlex::try_quote(word).map_or_else(|_| word.into(), String::from);
    // Another folder of settings is another account.
    let env = agent.env.iter().map(|(k, v)| format!("{k}={}", quoted(v)));
    let command = std::iter::once(quoted(&agent.command));
    let all: Vec<String> = env
        .chain(command)
        .chain(words.iter().map(|w| w.to_string()))
        .collect();
    Some(all.join(" "))
}

/// The texts in a list, or those in one field of its entries.
fn texts(list: &serde_json::Value, field: Option<&str>) -> Vec<String> {
    let list = list.as_array().into_iter().flatten();
    let text = |entry: &serde_json::Value| match field {
        Some(field) => entry[field].as_str().map(String::from),
        None => entry.as_str().map(String::from),
    };
    list.filter_map(text).collect()
}

/// The small model Adaptive and helpers use, if one is known.
pub fn fast_model(agent: &Agent) -> Option<String> {
    let set = agent.fast_model.clone().filter(|m| !m.trim().is_empty());
    set.or_else(|| (agent.backend == Backend::Claude).then(|| "sonnet".into()))
}

/// The model for one message in an adaptive session.
fn adaptive_model(spec: &SessionSpec, prompt: &Prompt) -> Option<String> {
    let fast = fast_model(&spec.agent).filter(|_| crate::safety::is_simple(&prompt.text));
    fast.or_else(|| spec.model.clone())
}

/// Asks the backend which models it offers. Free: no model is called.
pub async fn probe_models(spec: &SessionSpec) -> Result<Vec<ModelInfo>> {
    if let Some(host) = crate::host::of(&spec.cwd) {
        // What is signed in there may offer others than here.
        let start = crate::serve::Start::new(spec, vec![], Default::default());
        let work = move || host.call("models", (start,));
        return tokio::task::spawn_blocking(work).await?;
    }
    match spec.agent.backend {
        Backend::Claude => claude::probe(spec).await,
        Backend::Codex => codex::probe(spec).await,
        Backend::Acp => acp::probe(spec).await,
        Backend::OpenAi => openai::probe(spec).await,
    }
}

pub fn supported_modes(backend: Backend) -> &'static [Mode] {
    match backend {
        Backend::Claude | Backend::Codex | Backend::OpenAi => &Mode::ALL,
        // ACP agents bring their own modes.
        Backend::Acp => &[],
    }
}

/// Shown when a session cannot be resumed and starts over.
pub(crate) const LOST: &str = "The earlier conversation could not be resumed, so the agent does not remember the messages above.";

/// Added to a prompt for backends that have no plan mode of their own.
pub(crate) const PLAN_PROMPT: &str = "\n\n(Plan mode: explore read-only and do not change anything. \
End with a concrete, numbered plan and wait for approval before implementing it.)";

/// Card for a Claude-style tool call.
pub(crate) fn tool_from_input(name: &str, input: &Value, cwd: &Path) -> Tool {
    if let Some(tool) = crate::bridge::own(name) {
        return crate::bridge::card(tool, input);
    }
    let text = |key: &str| input[key].as_str().unwrap_or_default();
    let path = || crate::diff::display_path(text("file_path"), cwd);
    let (tool, title) = match name {
        "Bash" | "PowerShell" | "Monitor" => (ToolKind::Execute, text("command").to_owned()),
        "Read" => (ToolKind::Read, path()),
        "Edit" | "Write" | "MultiEdit" => (ToolKind::Edit, path()),
        "NotebookEdit" => (
            ToolKind::Edit,
            crate::diff::display_path(text("notebook_path"), cwd),
        ),
        "Grep" | "Glob" => (ToolKind::Search, text("pattern").to_owned()),
        "WebFetch" => (ToolKind::Fetch, text("url").to_owned()),
        "WebSearch" => (ToolKind::Fetch, text("query").to_owned()),
        "Task" | "Agent" => (ToolKind::Agent, text("description").to_owned()),
        "Skill" => (ToolKind::Other, text("skill").to_owned()),
        _ => {
            // The first short string argument usually says what the call is about.
            let hint = input
                .as_object()
                .into_iter()
                .flatten()
                .find_map(|(_, v)| v.as_str())
                .unwrap_or_default();
            (
                ToolKind::Other,
                hint.lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take(120)
                    .collect(),
            )
        }
    };
    let name = match name.strip_prefix("mcp__") {
        Some(rest) => rest.replacen("__", " · ", 1),
        None => name.to_owned(),
    };
    Tool {
        name,
        title,
        tool,
        input: input.clone(),
        ..Tool::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, GenericImageView as _, ImageFormat};

    #[test]
    fn a_sign_in_is_for_the_same_account_and_program() {
        assert!(needs_sign_in("Not logged in · Please run /login"));
        assert!(!needs_sign_in("the server is busy"));
        let mut agent = Agent {
            backend: Backend::Claude,
            command: "/opt/my tools/claude".into(),
            ..Default::default()
        };
        agent.env.insert("CLAUDE_CONFIG_DIR".into(), "/a b".into());
        assert_eq!(
            sign_in(&agent).unwrap(),
            "CLAUDE_CONFIG_DIR='/a b' '/opt/my tools/claude' auth login"
        );
        agent.backend = Backend::Acp;
        assert_eq!(sign_in(&agent), None);
    }

    #[test]
    fn pictures_are_sent_small_and_in_a_known_format() {
        let picture = |width, height, format| {
            let mut out = std::io::Cursor::new(Vec::new());
            let picture = DynamicImage::new_rgb8(width, height);
            picture.write_to(&mut out, format).unwrap();
            out.into_inner()
        };
        let small = picture(20, 10, ImageFormat::Png);
        assert_eq!(fit_picture(small.clone()).unwrap(), ("image/png", small));
        for (format, wanted) in [
            (ImageFormat::Png, "image/png"),
            (ImageFormat::Jpeg, "image/jpeg"),
            (ImageFormat::Gif, "image/png"),
            (ImageFormat::WebP, "image/png"),
        ] {
            let (kind, bytes) = fit_picture(picture(4000, 1000, format)).unwrap();
            assert_eq!(kind, wanted);
            let sent = image::load_from_memory(&bytes).unwrap();
            assert_eq!(sent.dimensions(), (2000, 500), "{format:?}");
        }
        assert!(fit_picture(b"no picture".to_vec()).is_err());
    }
}
