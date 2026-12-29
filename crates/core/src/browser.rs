//! A Chromium that sessions and the person share. It runs without a window of its own; we
//! talk to it over the DevTools protocol through two pipes, so no port is open to others.

mod design;
mod tools;
mod tunnel;

pub use design::{Change, Draft, Look, PROPERTIES, Step, wish};
pub(crate) use tunnel::listens;

use crate::config::home;
use crate::event::{Tool, ToolKind};
use crate::host::Host;
use anyhow::{Context as _, Result, anyhow, bail};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, watch};
use tunnel::Tunnels;

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_TEXT: usize = 20_000;
pub const NO_BROWSER: &str = "No Chromium-based browser was found. Install Chromium, Chrome, Brave or Edge, \
or set its path in Settings.";

/// A page as the panel shows it. `frame` is a JPEG.
#[derive(Clone, Default)]
pub struct Tab {
    pub id: String,
    /// The debil session it belongs to.
    pub session: String,
    pub url: String,
    pub title: String,
    pub loading: bool,
    /// Where it is going, until something else of it than the empty page is there.
    pub wanted: String,
    pub frame: Option<Arc<Vec<u8>>>,
    /// Counts frames, so a view knows when to draw again.
    pub frames: u64,
    /// CSS pixels of the page area.
    pub size: (u32, u32),
    pub mobile: bool,
    /// The agent is using it.
    pub busy: bool,
    /// The agent used it since the person's last message.
    pub used: bool,
    /// The agent opened it, so it may close it.
    pub agent: bool,
    /// The page it was opened from by a link.
    pub opener: Option<String>,
    /// Its process ended. Loading it again starts a new one.
    pub crashed: bool,
    /// A question of the page, which stands still until it is answered.
    pub dialog: Option<Dialog>,
    /// A list of choices that the person opened. The browser would draw it in a window of its
    /// own, which nobody sees.
    pub choice: Option<Choice>,
    /// The page wants files from the person.
    pub files: Option<FileWish>,
    /// Where the agent did something last.
    pub pointer: Option<Pointer>,
    /// The tab that this one shows the developer tools for.
    pub inspects: Option<String>,
    channel: String,
    /// When its title was last asked for.
    looked: Option<Instant>,
}

/// In pixels of the page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pointer {
    pub x: f64,
    pub y: f64,
    /// Counts what was done, so the same place again is seen as well.
    pub turn: u64,
}

/// The open list of a `<select>`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    /// Where it stands, in pixels of the page: left, top, width, height.
    pub place: [f64; 4],
    pub options: Vec<Choosable>,
    /// Counts, so that the same list opened again is another one.
    pub turn: u64,
    /// The world of the script that knows the list.
    #[serde(skip)]
    context: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Choosable {
    pub text: String,
    pub group: String,
    pub chosen: bool,
    pub disabled: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileWish {
    pub many: bool,
    node: i64,
}

/// What `alert`, `confirm`, `prompt` or leaving a page with unsaved text asks.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Dialog {
    pub kind: String,
    pub text: String,
    /// What a prompt begins with.
    pub answer: String,
}

/// A page that was looked at.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Visit {
    pub url: String,
    pub title: String,
}

const MAX_VISITS: usize = 500;
/// More pages than this are not opened by an agent at the same time.
const MAX_PAGES: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warning,
    Error,
}

/// A line of the console.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LogLine {
    pub level: LogLevel,
    pub text: String,
    /// `file.js:12`, or empty.
    pub place: String,
}

/// Something the page loaded.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Load {
    id: String,
    pub method: String,
    pub url: String,
    /// `Document`, `Fetch`, `Image` and so on.
    pub kind: String,
    /// 0 until the answer begins.
    pub status: i64,
    /// Why there was none.
    pub failure: String,
    pub bytes: u64,
    started: f64,
    /// Milliseconds, once it is complete.
    pub time: Option<u64>,
}

/// What the page has said and loaded since it was opened.
#[derive(Clone, Debug, Default)]
pub struct Record {
    pub lines: VecDeque<LogLine>,
    pub loads: VecDeque<Load>,
}

const MAX_RECORD: usize = 500;

impl Record {
    fn say(&mut self, level: LogLevel, text: String, place: String) {
        if self.lines.len() == MAX_RECORD {
            self.lines.pop_front();
        }
        let text = text.chars().take(4000).collect();
        self.lines.push_back(LogLine { level, text, place });
    }

    fn load(&mut self, id: &Value) -> Option<&mut Load> {
        self.loads.iter_mut().rev().find(|l| *id == *l.id)
    }

    /// Takes one event of the page. False if it was about something else.
    fn take(&mut self, method: &str, params: &Value) -> bool {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        match method {
            "Runtime.consoleAPICalled" => {
                let level = match params["type"].as_str() {
                    Some("error" | "assert") => LogLevel::Error,
                    Some("warning") => LogLevel::Warning,
                    Some("clear") => {
                        self.lines.clear();
                        return true;
                    }
                    _ => LogLevel::Info,
                };
                let args = params["args"].as_array().into_iter().flatten();
                let words: Vec<String> = args.map(shown).collect();
                let frame = &params["stackTrace"]["callFrames"][0];
                self.say(level, words.join(" "), place(frame));
            }
            "Runtime.exceptionThrown" => {
                let details = &params["exceptionDetails"];
                let said = match details["exception"]["description"].as_str() {
                    Some(description) => description.to_owned(),
                    None => text(&details["text"]),
                };
                self.say(LogLevel::Error, said, place(details));
            }
            "Log.entryAdded" => {
                let entry = &params["entry"];
                let level = match entry["level"].as_str() {
                    Some("error") => LogLevel::Error,
                    Some("warning") => LogLevel::Warning,
                    _ => LogLevel::Info,
                };
                self.say(level, text(&entry["text"]), place(entry));
            }
            "Network.requestWillBeSent" => {
                let id = &params["requestId"];
                let request = &params["request"];
                // A redirect uses the same id again.
                if let Some(load) = self.load(id).filter(|l| l.time.is_none()) {
                    load.status = params["redirectResponse"]["status"].as_i64().unwrap_or(0);
                    let now = params["timestamp"].as_f64().unwrap_or(load.started);
                    load.time = Some(((now - load.started) * 1000.) as u64);
                }
                if self.loads.len() == MAX_RECORD {
                    self.loads.pop_front();
                }
                self.loads.push_back(Load {
                    id: text(id),
                    method: text(&request["method"]),
                    // A picture may be written out in its own address.
                    url: text(&request["url"]).chars().take(2000).collect(),
                    kind: text(&params["type"]),
                    started: params["timestamp"].as_f64().unwrap_or(0.),
                    ..Load::default()
                });
            }
            "Network.responseReceived" => {
                if let Some(load) = self.load(&params["requestId"]) {
                    load.status = params["response"]["status"].as_i64().unwrap_or(0);
                }
            }
            "Network.loadingFinished" | "Network.loadingFailed" => {
                if let Some(load) = self.load(&params["requestId"]) {
                    let now = params["timestamp"].as_f64().unwrap_or(load.started);
                    load.time = Some(((now - load.started) * 1000.).max(0.) as u64);
                    load.bytes = params["encodedDataLength"].as_f64().unwrap_or(0.) as u64;
                    load.failure = text(&params["errorText"]);
                }
            }
            _ => return false,
        }
        true
    }
}

/// A value as the console would print it.
fn shown(value: &Value) -> String {
    match &value["value"] {
        Value::String(text) => return text.clone(),
        Value::Null => {}
        other => return other.to_string(),
    }
    let preview = &value["preview"];
    let Some(properties) = preview["properties"].as_array() else {
        let text = |key: &str| value[key].as_str().map(String::from);
        return text("description")
            .or_else(|| text("unserializableValue"))
            .or_else(|| text("type").filter(|t| t == "undefined"))
            .unwrap_or_else(|| "null".into());
    };
    let list = preview["subtype"] == "array";
    let mut parts: Vec<String> = properties
        .iter()
        .map(|p| {
            let value = p["value"].as_str().unwrap_or("…");
            let value = if p["type"] == "string" {
                format!("{value:?}")
            } else {
                value.to_owned()
            };
            if list {
                value
            } else {
                format!("{}: {value}", p["name"].as_str().unwrap_or_default())
            }
        })
        .collect();
    if preview["overflow"] == true {
        parts.push("…".into());
    }
    let parts = parts.join(", ");
    if list {
        format!("[{parts}]")
    } else {
        format!("{{{parts}}}")
    }
}

fn place(frame: &Value) -> String {
    let url = frame["url"].as_str().unwrap_or_default();
    let name = url.split(['?', '#']).next().unwrap_or_default();
    let name = name.rsplit('/').find(|p| !p.is_empty()).unwrap_or_default();
    match frame["lineNumber"].as_u64() {
        _ if url.is_empty() || url.starts_with("data:") => String::new(),
        Some(line) => format!("{name}:{}", line + 1),
        None => name.into(),
    }
}

/// What a click in selection mode found.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Element {
    pub selector: String,
    pub html: String,
    /// The React components it is in, the outer one first.
    pub components: Vec<String>,
    /// x, y, width and height in CSS pixels.
    pub rect: [f64; 4],
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Input {
    Move {
        x: f64,
        y: f64,
        held: bool,
    },
    Down {
        x: f64,
        y: f64,
        clicks: u32,
    },
    Up {
        x: f64,
        y: f64,
        clicks: u32,
    },
    Wheel {
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    },
    Text(String),
    /// What an input method shows before it is accepted. Empty takes it away.
    Compose(String),
    /// A key by its DOM name, such as `Enter`, with the modifier bits of DevTools.
    Key {
        key: String,
        modifiers: u32,
    },
}

struct Connection {
    /// A browser that hangs does not read, so another thread does the writing.
    out: mpsc::Sender<Vec<u8>>,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>,
    /// What developer tools have asked, by the number we gave it.
    relays: Mutex<HashMap<u64, tools::Relay>>,
    next: std::sync::atomic::AtomicU64,
    child: Mutex<std::process::Child>,
    alive: std::sync::atomic::AtomicBool,
}

impl Drop for Connection {
    fn drop(&mut self) {
        end(&mut self.child.lock().unwrap());
    }
}

/// Ends the browser with the processes it has started, which have files open as well.
fn end(child: &mut std::process::Child) {
    // Once it is known to have ended, its number may belong to another program.
    if matches!(child.try_wait(), Ok(None)) {
        // SAFETY: a plain system call. The browser leads a group of its own, see `launch`.
        unsafe {
            libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
        }
    }
    let _ = child.wait();
}

impl Connection {
    /// Sends without waiting for the answer.
    fn send(&self, channel: &str, method: &str, params: Value) -> Result<()> {
        self.write(self.number(), channel, method, params)
    }

    fn number(&self) -> u64 {
        self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    fn write(&self, id: u64, channel: &str, method: &str, params: Value) -> Result<()> {
        let mut message = json!({ "id": id, "method": method, "params": params });
        if !channel.is_empty() {
            message["sessionId"] = json!(channel);
        }
        let mut bytes = serde_json::to_vec(&message)?;
        bytes.push(0);
        let sent = self.out.send(bytes);
        sent.map_err(|_| anyhow!("the browser has closed"))
    }

    async fn call(&self, channel: &str, method: &str, params: Value) -> Result<Value> {
        for _ in 0..30 {
            match self.ask(channel, method, params.clone()).await {
                // The page is just being replaced by the next one, and nothing was done.
                Err(error) if error.to_string().contains("Not attached to an active page") => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                result => return result,
            }
        }
        self.ask(channel, method, params).await
    }

    async fn ask(&self, channel: &str, method: &str, params: Value) -> Result<Value> {
        let (tx, rx) = oneshot::channel();
        // Noted first, so the answer cannot come before we expect it.
        let id = self.number();
        {
            let mut waiting = self.waiting.lock().unwrap();
            // Who reads the answers clears the list once, after noting the end.
            if !self.alive.load(std::sync::atomic::Ordering::Relaxed) {
                bail!("the browser has closed");
            }
            waiting.insert(id, tx);
        }
        self.write(id, channel, method, params)?;
        tokio::time::timeout(TIMEOUT, rx)
            .await
            .map_err(|_| anyhow!("the page did not answer ({method})"))?
            .map_err(|_| anyhow!("the browser has closed"))?
    }
}

#[derive(Default)]
struct State {
    tabs: Vec<Tab>,
    /// By the id of the tab.
    records: HashMap<String, Record>,
    /// Sessions and the sites the person let their agents use.
    allowed: HashSet<(String, String)>,
    connection: Option<Arc<Connection>>,
    /// The other computers that sessions work on.
    places: HashMap<String, Host>,
    /// Open developer tools, by the id of their own tab.
    tools: HashMap<String, tools::Link>,
    /// The newest last.
    history: Option<Vec<Visit>>,
    /// Files being downloaded, with their names, by the id of the download.
    downloads: HashMap<String, String>,
    /// What the person should hear about, such as a file that is there now.
    news: Vec<Result<String, String>>,
    /// Whether a browser is installed, and when that was looked up.
    found: Option<(Instant, bool)>,
}

pub struct Hub {
    profile: PathBuf,
    program: Mutex<Option<PathBuf>>,
    state: Mutex<State>,
    starting: tokio::sync::Mutex<()>,
    /// A picture taken while the size changes puts the old size back.
    sizing: tokio::sync::Mutex<()>,
    changed: watch::Sender<u64>,
    tunnels: Arc<Tunnels>,
}

/// The first installed browser that speaks DevTools.
pub fn find_program() -> Option<PathBuf> {
    let names = [
        "chromium",
        "chromium-browser",
        "google-chrome-stable",
        "google-chrome",
        "brave",
        "brave-browser",
        "microsoft-edge-stable",
        "microsoft-edge",
        "vivaldi-stable",
    ];
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mac = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    ];
    names
        .iter()
        .flat_map(|name| std::env::split_paths(&path).map(move |dir| dir.join(name)))
        .chain(mac.iter().map(PathBuf::from))
        .find(|p| p.is_file())
}

/// `example.com` becomes an https address; what is no address becomes a search.
pub fn address(text: &str) -> String {
    let text = text.trim();
    if text.contains("://") || text.starts_with("about:") || text.starts_with("data:") {
        return text.into();
    }
    let host = text.split(['/', '?', '#']).next().unwrap_or_default();
    let (name, port) = host.rsplit_once(':').unwrap_or((host, ""));
    // A name of the own network, or the address of a computer, is not for a search engine.
    let here = !text.contains(' ')
        && (!port.is_empty() && port.parse::<u16>().is_ok()
            || host.starts_with('[') && host.ends_with(']')
            || !host.is_empty() && *text == format!("{host}/"));
    if name.contains('.') && port.is_empty() && name.parse::<std::net::Ipv4Addr>().is_err() && here
    {
        format!("https://{text}")
    } else if here || name == "localhost" || name.parse::<std::net::Ipv4Addr>().is_ok() {
        format!("http://{text}")
    } else if name.contains('.') && !text.contains(' ') {
        format!("https://{text}")
    } else {
        let query: String = text
            .bytes()
            .map(|b| match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                    (b as char).to_string()
                }
                b' ' => "+".into(),
                other => format!("%{other:02X}"),
            })
            .collect();
        format!("https://duckduckgo.com/?q={query}")
    }
}

/// Only pages of the web. `file:` would show what the agent may not read, and `javascript:`
/// would run in whatever page is open.
fn is_page(url: &str) -> bool {
    let url = reqwest::Url::parse(url);
    url.is_ok_and(|u| matches!(u.scheme(), "http" | "https") || u.as_str() == "about:blank")
}

fn host(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(url) => match url.host_str() {
            Some(host) => host.into(),
            None => format!("{}:", url.scheme()),
        },
        Err(_) => String::new(),
    }
}

/// The person's own dev server needs no question.
pub fn is_local(site: &str) -> bool {
    matches!(site, "localhost" | "127.0.0.1" | "[::1]" | "about:") || site.ends_with(".localhost")
}

/// Actions that cannot change anything on the page.
pub fn only_looks(action: &str) -> bool {
    matches!(
        action,
        "list" | "open" | "read" | "screenshot" | "scroll" | "back" | "console" | "network"
    )
}

/// The line of a browser's own log that says why it ended.
fn why(log: &str) -> Option<String> {
    let mut lines = log.lines().map(str::trim).filter(|l| !l.is_empty());
    let line = lines
        .clone()
        .find(|l| l.contains("ERROR") || l.contains("FATAL"))
        .or_else(|| lines.next_back())?;
    let text = line.split_once("] ").map_or(line, |l| l.1);
    Some(text.chars().take(300).collect())
}

pub fn definition() -> Value {
    let string = |description: &str| json!({ "type": "string", "description": description });
    json!({ "type": "function", "function": {
        "name": "browser",
        "description": "Use the browser panel the user also sees. open a url first. read returns the text and \
            numbered elements; click and type take such a number. screenshot shows the page as a picture. \
            console returns errors and what the page logged, network what it loaded. run evaluates JavaScript in \
            the page. A question of the page, such as confirm(), is answered with dialog. Pages the user opened \
            are marked in list: use them only by their id, and never close them.",
        "parameters": { "type": "object", "properties": {
            "action": { "type": "string", "enum": ["list", "open", "read", "click", "type", "press", "scroll", "screenshot", "console", "network", "back", "run", "dialog", "close"] },
            "url": string("For open"),
            "element": { "type": "integer", "description": "Element number from read, for click and type" },
            "x": { "type": "number" }, "y": { "type": "number" },
            "text": string("For type, also the choice of a select, and for dialog the answer to a prompt"),
            "key": string("For press, such as Enter, Tab, Space, a or Control+A"),
            "script": string("For run: an expression, may be a promise"),
            "accept": { "type": "boolean", "description": "For dialog: OK or Cancel" },
            "down": { "type": "integer", "description": "Pixels to scroll, negative for up" },
            "tab": string("Tab id from list; the newest one you opened otherwise")
        }, "required": ["action"] }
    } })
}

/// What a call would do, for the person who has to allow it.
pub fn told(args: &Value) -> String {
    let word = |key: &str| args[key].as_str().unwrap_or_default().to_owned();
    let place = match (
        args["element"].as_u64(),
        args["x"].as_f64(),
        args["y"].as_f64(),
    ) {
        (Some(element), ..) => format!(" element {element} of the page"),
        (_, Some(x), Some(y)) => format!(" the page at {x:.0}, {y:.0}"),
        _ => " the page".into(),
    };
    match args["action"].as_str().unwrap_or_default() {
        "open" => format!("Open {}", word("url")),
        "read" => "Read the page".into(),
        "click" => format!("Click{place}"),
        "type" => format!("Type into{place}: {}", word("text")),
        "press" => format!("Press {}", word("key")),
        "scroll" => "Scroll the page".into(),
        "screenshot" => "Take a picture of the page".into(),
        "console" => "Read the console of the page".into(),
        "network" => "Look at what the page loaded".into(),
        "back" => "Go back a page".into(),
        "run" => format!("Run in the page:\n{}", word("script")),
        "dialog" => match (args["accept"].as_bool(), word("text")) {
            (Some(true), text) if !text.is_empty() => {
                format!("Answer the question of the page: {text}")
            }
            (Some(true), _) => "Answer the question of the page with OK".into(),
            _ => "Answer the question of the page with Cancel".into(),
        },
        "close" => "Close the page".into(),
        _ => args.to_string(),
    }
}

/// The card for one call of the tool.
pub fn card(args: &Value, site: &str) -> Tool {
    let about = ["url", "text", "key", "script"]
        .iter()
        .find_map(|k| args[*k].as_str());
    let action = args["action"].as_str().unwrap_or_default();
    Tool {
        name: "Browser".into(),
        title: format!("{action} {}", about.unwrap_or(site))
            .trim()
            .to_owned(),
        tool: ToolKind::Fetch,
        input: args.clone(),
        ..Tool::default()
    }
}

/// Numbers what can be clicked and returns it with the text of the page.
const READ: &str = r#"(() => {
  const list = window.__debil = [];
  const lines = [];
  const seen = document.querySelectorAll('a[href],button,input,textarea,select,[role=button],[role=link],[role=tab],[role=menuitem],[role=checkbox],[contenteditable=true],[onclick]');
  for (const e of seen) {
    const r = e.getBoundingClientRect();
    if (!r.width || !r.height || getComputedStyle(e).visibility === 'hidden') continue;
    const secret = e.type === 'password';
    const name = (e.getAttribute('aria-label') || e.innerText || e.placeholder || e.name || e.title || '').trim().replace(/\s+/g, ' ').slice(0, 80);
    const value = 'value' in e && e.value && !secret ? ' = ' + String(e.value).slice(0, 80) : '';
    lines.push(`[${list.push(e) - 1}] ${e.tagName.toLowerCase()}${e.type ? ':' + e.type : ''} ${name}${value}`);
    if (list.length >= 200) break;
  }
  return JSON.stringify({ title: document.title, url: location.href, text: document.body ? document.body.innerText : '', lines });
})()"#;

/// The world of our own scripts in a page.
const WORLD: &str = "debil";

/// Tells about lists that open, in a world of its own, where the page does not see it.
const CHOOSE: &str = r#"(() => {
  let open, turn = 0;
  const single = e => {
    const list = e.composedPath()[0]?.closest?.('select');
    return list && !list.multiple && list.size < 2 && !list.disabled ? list : null;
  };
  const show = (event, list) => {
    let { left, top, width, height } = list.getBoundingClientRect();
    try {
      for (let w = window; w !== w.parent; w = w.parent) {
        const r = w.frameElement.getBoundingClientRect();
        left += r.left + w.frameElement.clientLeft; top += r.top + w.frameElement.clientTop;
      }
    } catch { return; }
    event.preventDefault();
    list.focus();
    open = list;
    const options = [...list.options].map(o => ({
      text: o.label.trim(), chosen: o.selected,
      group: o.parentElement.tagName === 'OPTGROUP' ? o.parentElement.label : '',
      disabled: o.disabled || !!o.parentElement.disabled,
    }));
    debilChoice(JSON.stringify({ place: [left, top, width, height], options, turn: Date.now() + turn++ }));
  };
  addEventListener('mousedown', e => {
    const list = e.isTrusted && !e.defaultPrevented && e.button === 0 && single(e);
    if (list) show(e, list);
  });
  addEventListener('keydown', e => {
    const list = e.isTrusted && !e.defaultPrevented && single(e);
    if (list && (e.key === ' ' || e.key === 'Enter' || e.altKey && /^Arrow(Up|Down)$/.test(e.key))) show(e, list);
  });
  globalThis.debilChoose = index => {
    if (!open || open.selectedIndex === index) return;
    open.selectedIndex = index;
    open.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
    open.dispatchEvent(new Event('change', { bubbles: true }));
  };
})()"#;

/// What an element is called: `path` for a selector, and `components` for those of React.
const WHO: &str = r#"
  const path = e => {
    const parts = [];
    for (let n = e; n && n.nodeType === 1 && parts.length < 5; n = n.parentElement) {
      if (n.id) { parts.unshift('#' + CSS.escape(n.id)); break; }
      let part = n.tagName.toLowerCase();
      const twins = n.parentElement ? [...n.parentElement.children].filter(c => c.tagName === n.tagName) : [];
      if (twins.length > 1) part += `:nth-of-type(${twins.indexOf(n) + 1})`;
      parts.unshift(part);
    }
    return parts.join(' > ');
  };
  const components = e => {
    const names = [];
    // Only a build for development has names that mean something.
    if (!/^(localhost|127\.0\.0\.1|\[::1\]|.*\.localhost)$/.test(location.hostname)) return names;
    const key = Object.keys(e).find(k => k.startsWith('__reactFiber$') || k.startsWith('__reactInternalInstance$'));
    for (let f = key && e[key]; f && names.length < 4; f = f.return) {
      const t = f.type && (f.type.render || f.type.type || f.type);
      const name = typeof t === 'function' && (f.type.displayName || t.displayName || t.name);
      if (name && names[names.length - 1] !== name) names.push(name);
    }
    return names.reverse();
  };
"#;

const DESCRIBE: &str = r#"((x, y) => {
  const e = document.elementFromPoint(x, y);
  if (!e) return null;
  const r = e.getBoundingClientRect();
  return JSON.stringify({ selector: path(e), html: e.outerHTML.slice(0, 2000), rect: [r.x, r.y, r.width, r.height], names: components(e) });
})"#;

/// The largest elements that are completely inside an area.
const INSIDE: &str = r#"((x, y, w, h) => {
  const found = [];
  const walk = n => {
    for (const e of n.children) {
      const r = e.getBoundingClientRect();
      if (found.length >= 20) return;
      if (!r.width || !r.height || r.right < x || r.bottom < y || r.left > x + w || r.top > y + h) continue;
      if (r.left >= x && r.top >= y && r.right <= x + w && r.bottom <= y + h) found.push(e.outerHTML.slice(0, 500));
      else walk(e);
    }
  };
  if (document.body) walk(document.body);
  return found;
})"#;

impl Hub {
    pub fn new(profile: PathBuf, program: Option<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            profile,
            program: Mutex::new(program),
            state: Mutex::default(),
            starting: tokio::sync::Mutex::new(()),
            sizing: tokio::sync::Mutex::new(()),
            changed: watch::channel(0).0,
            tunnels: Arc::default(),
        })
    }

    pub fn set_program(&self, program: Option<PathBuf>) {
        *self.program.lock().unwrap() = program;
    }

    /// Asked for every drawn frame, so the answer is remembered for a while.
    pub fn available(&self) -> bool {
        if self.program.lock().unwrap().is_some() {
            return true;
        }
        let fresh = |at: Instant| at.elapsed() < Duration::from_secs(5);
        if let Some((at, found)) = self.state().found
            && (found || fresh(at))
        {
            return found;
        }
        let found = find_program().is_some();
        self.state().found = Some((Instant::now(), found));
        found
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Changes when a tab does.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn touch(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    pub fn tabs(&self, session: &str) -> Vec<Tab> {
        let state = self.state();
        let tabs = state.tabs.iter().filter(|t| t.session == session);
        tabs.cloned().collect()
    }

    pub fn sessions(&self) -> HashSet<String> {
        let state = self.state();
        state.tabs.iter().map(|t| t.session.clone()).collect()
    }

    /// Those with a page in them.
    fn own_tabs(&self, session: &str) -> Vec<Tab> {
        let tabs = self.tabs(session).into_iter();
        tabs.filter(|tab| !tab.is_tools()).collect()
    }

    pub fn tab(&self, id: &str) -> Option<Tab> {
        self.state().tabs.iter().find(|t| t.id == id).cloned()
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut Tab)) {
        if let Some(tab) = self.state().tabs.iter_mut().find(|t| t.id == id) {
            change(tab);
        }
        self.touch();
    }

    async fn connect(self: &Arc<Self>) -> Result<Arc<Connection>> {
        let _one = self.starting.lock().await;
        let alive = |c: &Arc<Connection>| c.alive.load(std::sync::atomic::Ordering::Relaxed);
        if let Some(connection) = self.state().connection.clone().filter(alive) {
            return Ok(connection);
        }
        let program = self.program.lock().unwrap().clone();
        let program = program.or_else(find_program).context(NO_BROWSER)?;
        let connection = self.launch(&program)?;
        {
            let mut state = self.state();
            state.tabs.clear();
            state.records.clear();
            state.tools.clear();
            state.downloads.clear();
            state.connection = Some(connection.clone());
        }
        connection
            .call("", "Target.setDiscoverTargets", json!({ "discover": true }))
            .await
            .map_err(|error| {
                // What the browser itself says, such as that it has no usable sandbox.
                let log = std::fs::read_to_string(self.log()).unwrap_or_default();
                let reason = why(&log).unwrap_or_else(|| error.to_string());
                anyhow!("{} did not start: {reason}", program.display())
            })?;
        // Under a name of its own first, so that it replaces no file of the same name.
        let folder = self.profile.join("debil-downloads");
        std::fs::create_dir_all(&folder)?;
        let params = json!({
            "behavior": "allowAndName", "downloadPath": folder, "eventsEnabled": true
        });
        if let Err(error) = connection
            .call("", "Browser.setDownloadBehavior", params)
            .await
        {
            log::warn!("downloads do not work: {error:#}");
        }
        Ok(connection)
    }

    fn log(&self) -> PathBuf {
        self.profile.join("debil.log")
    }

    #[cfg(not(unix))]
    fn launch(self: &Arc<Self>, _: &Path) -> Result<Arc<Connection>> {
        bail!("The browser panel does not work on this system yet.")
    }

    #[cfg(unix)]
    fn launch(self: &Arc<Self>, program: &Path) -> Result<Arc<Connection>> {
        use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
        use std::os::unix::process::CommandExt as _;
        std::fs::create_dir_all(&self.profile)?;
        let pipe = || -> Result<(OwnedFd, OwnedFd)> {
            let mut ends = [0; 2];
            // SAFETY: `ends` has room for the two descriptors, which we own from here on.
            unsafe {
                if libc::pipe(ends.as_mut_ptr()) != 0 {
                    return Err(std::io::Error::last_os_error().into());
                }
                for end in ends {
                    libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC);
                }
                Ok((OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])))
            }
        };
        let (child_in, ours_out) = pipe()?;
        let (ours_in, child_out) = pipe()?;
        let mut command = std::process::Command::new(program);
        command
            .args([
                "--headless=new",
                "--remote-debugging-pipe",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-sync",
                "--mute-audio",
                "--hide-scrollbars",
                "--window-size=1280,800",
            ])
            .arg(format!("--user-data-dir={}", self.profile.display()))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(self.log())?)
            .process_group(0);
        let (a, b) = (child_in.as_raw_fd(), child_out.as_raw_fd());
        // SAFETY: only async-signal-safe calls between fork and exec. The descriptors are
        // moved out of the way first, since either may already be 3 or 4.
        unsafe {
            command.pre_exec(move || {
                let a = libc::fcntl(a, libc::F_DUPFD, 10);
                let b = libc::fcntl(b, libc::F_DUPFD, 10);
                if a < 0 || b < 0 || libc::dup2(a, 3) < 0 || libc::dup2(b, 4) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                libc::close(a);
                libc::close(b);
                Ok(())
            });
        }
        let child = command
            .spawn()
            .with_context(|| format!("could not start {}", program.display()))?;
        drop((child_in, child_out));
        let (out, queue) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut pipe = std::fs::File::from(ours_out);
            while let Ok(bytes) = queue.recv() {
                if pipe.write_all(&bytes).is_err() {
                    return;
                }
            }
        });
        let connection = Arc::new(Connection {
            out,
            waiting: Mutex::default(),
            relays: Mutex::default(),
            next: 1.into(),
            child: Mutex::new(child),
            alive: true.into(),
        });
        let (hub, weak) = (Arc::downgrade(self), Arc::downgrade(&connection));
        let runtime = tokio::runtime::Handle::current();
        let mut input = std::fs::File::from(ours_in);
        std::thread::spawn(move || {
            let mut buffer = Vec::new();
            let mut chunk = vec![0; 1 << 16];
            while let Ok(size) = input.read(&mut chunk)
                && size > 0
            {
                buffer.extend_from_slice(&chunk[..size]);
                while let Some(end) = buffer.iter().position(|b| *b == 0) {
                    let message = serde_json::from_slice::<Value>(&buffer[..end]);
                    buffer.drain(..=end);
                    let (Some(connection), Ok(message)) = (weak.upgrade(), message) else {
                        continue;
                    };
                    if let Some(id) = message["id"].as_u64() {
                        let relay = connection.relays.lock().unwrap().remove(&id);
                        if let Some(relay) = relay {
                            relay.answer(&connection, message);
                        } else if let Some(reply) = connection.waiting.lock().unwrap().remove(&id) {
                            let _ = reply.send(match message.get("error") {
                                Some(error) => Err(anyhow!(
                                    "{}",
                                    error["message"].as_str().unwrap_or("the browser refused")
                                )),
                                None => Ok(message["result"].clone()),
                            });
                        }
                    } else if let Some(hub) = hub.upgrade() {
                        hub.event(&connection, message, &runtime);
                    }
                }
            }
            if let Some(connection) = weak.upgrade() {
                connection
                    .alive
                    .store(false, std::sync::atomic::Ordering::Relaxed);
                connection.waiting.lock().unwrap().clear();
            }
            if let Some(hub) = hub.upgrade() {
                let mut state = hub.state();
                // Another browser may have been started meanwhile.
                let own = |c: &Arc<Connection>| std::ptr::eq(Arc::as_ptr(c), weak.as_ptr());
                if state.connection.as_ref().is_none_or(own) {
                    state.tabs.clear();
                }
                drop(state);
                hub.touch();
            }
        });
        Ok(connection)
    }

    fn event(
        self: &Arc<Self>,
        connection: &Arc<Connection>,
        message: Value,
        runtime: &tokio::runtime::Handle,
    ) {
        let params = &message["params"];
        let channel = message["sessionId"].as_str().unwrap_or_default();
        let method = message["method"].as_str().unwrap_or_default();
        if self.relay(connection, channel, &message) {
            return;
        }
        if self.record(channel, method, params) {
            return self.touch();
        }
        match method {
            "Page.screencastFrame" => {
                let _ = connection.send(
                    channel,
                    "Page.screencastFrameAck",
                    json!({ "sessionId": params["sessionId"] }),
                );
                let data = params["data"].as_str().unwrap_or_default();
                if let Ok(frame) = base64::engine::general_purpose::STANDARD.decode(data) {
                    self.on_channel(channel, |tab| {
                        tab.frame = Some(Arc::new(frame));
                        tab.frames += 1;
                    });
                }
                self.look_again(connection, channel, Duration::from_secs(1), runtime);
            }
            // The page itself, not a frame in it, such as an advertisement.
            "Page.frameStartedLoading" => self.on_channel(channel, |tab| {
                tab.loading |= params["frameId"] == *tab.id;
            }),
            "Page.frameStoppedLoading" | "Page.loadEventFired" => {
                self.on_channel(channel, |tab| {
                    let inner = params["frameId"].as_str().is_some_and(|f| f != tab.id);
                    tab.loading &= inner;
                });
                self.look_again(connection, channel, Duration::ZERO, runtime);
            }
            "Page.javascriptDialogOpening" => {
                let text = |key: &str| params[key].as_str().unwrap_or_default().to_owned();
                let dialog = Dialog {
                    kind: text("type"),
                    text: text("message"),
                    answer: text("defaultPrompt"),
                };
                let mut leave = false;
                self.on_channel(channel, |tab| {
                    // The agent wants to leave its own page, or it would not have tried to.
                    leave = dialog.kind == "beforeunload" && tab.agent;
                    tab.dialog = (!leave).then_some(dialog);
                });
                if leave {
                    let yes = json!({ "accept": true });
                    let _ = connection.send(channel, "Page.handleJavaScriptDialog", yes);
                }
            }
            "Runtime.bindingCalled" if params["name"] == "debilChoice" => {
                let told = params["payload"].as_str().unwrap_or_default();
                if let Ok(mut choice) = serde_json::from_str::<Choice>(told) {
                    choice.context = params["executionContextId"].as_i64().unwrap_or_default();
                    // The agent names what it wants instead.
                    self.on_channel(channel, |tab| {
                        tab.choice = (!tab.busy).then_some(choice);
                    });
                }
            }
            "Page.fileChooserOpened" => self.on_channel(channel, |tab| {
                let node = params["backendNodeId"].as_i64();
                let many = params["mode"] == "selectMultiple";
                tab.files = node
                    .filter(|_| !tab.busy)
                    .map(|node| FileWish { many, node });
            }),
            "Page.javascriptDialogClosed" => self.on_channel(channel, |tab| tab.dialog = None),
            "Target.targetCrashed" => {
                let id = params["targetId"].as_str().unwrap_or_default();
                self.update(id, |tab| (tab.crashed, tab.loading) = (true, false));
            }
            "Browser.downloadWillBegin" => {
                let text = |key: &str| params[key].as_str().unwrap_or_default().to_owned();
                (self.state().downloads).insert(text("guid"), text("suggestedFilename"));
            }
            "Browser.downloadProgress" => {
                let id = params["guid"].as_str().unwrap_or_default();
                let news = match params["state"].as_str() {
                    Some("completed") => {
                        let name = self.state().downloads.remove(id).unwrap_or_default();
                        let from = self.profile.join("debil-downloads").join(id);
                        let kept = keep_download(&from, &downloads_dir(), &name);
                        kept.map(|to| format!("Downloaded to {}", to.display()))
                            .map_err(|e| format!("{name} could not be saved: {e:#}"))
                    }
                    Some("canceled") => match self.state().downloads.remove(id) {
                        Some(name) => Err(format!("{name} was not downloaded.")),
                        None => return,
                    },
                    _ => return,
                };
                self.state().news.push(news);
                self.touch();
            }
            "Target.targetInfoChanged" => {
                self.describe(&params["targetInfo"]);
            }
            "Target.targetDestroyed" => {
                let id = params["targetId"].as_str().unwrap_or_default();
                self.end_tools(connection, id);
                {
                    let mut state = self.state();
                    state.tabs.retain(|t| t.id != id);
                    state.records.remove(id);
                }
                for tools in self.tools_of(id) {
                    let end = json!({ "targetId": tools });
                    let _ = connection.send("", "Target.closeTarget", end);
                }
                self.touch();
            }
            "Fetch.requestPaused" => {
                let (hub, connection) = (self.clone(), connection.clone());
                let (channel, params) = (channel.to_owned(), params.clone());
                runtime.spawn(async move { hub.lead(&connection, &channel, &params).await });
            }
            "Target.targetCreated" => {
                // A page opened by one of ours, such as a link with target=_blank.
                let info = &params["targetInfo"];
                let opener = info["openerId"].as_str().and_then(|id| self.tab(id));
                if let (Some(opener), Some("page")) = (opener, info["type"].as_str()) {
                    let id = info["targetId"].as_str().unwrap_or_default().to_owned();
                    let (hub, connection) = (self.clone(), connection.clone());
                    runtime.spawn(async move {
                        if let Err(error) = hub
                            .adopt(&connection, id, &opener.session, Some(&opener))
                            .await
                        {
                            log::warn!("browser: {error:#}");
                        }
                    });
                }
            }
            _ => {}
        }
    }

    /// Notes what a page says and loads. False if this is another kind of event.
    fn record(&self, channel: &str, method: &str, params: &Value) -> bool {
        let mut state = self.state();
        let State { tabs, records, .. } = &mut *state;
        let Some(tab) = tabs.iter().find(|t| t.channel == channel) else {
            return false;
        };
        let record = records.entry(tab.id.clone()).or_default();
        if method == "Network.requestWillBeSent"
            && params["type"] == "Document"
            && params["frameId"] == *tab.id
            && params["redirectResponse"].is_null()
        {
            // Another page begins.
            *record = Record::default();
        }
        record.take(method, params)
    }

    pub fn recorded(&self, id: &str) -> Record {
        self.state().records.get(id).cloned().unwrap_or_default()
    }

    pub fn forget(&self, id: &str) {
        self.state().records.remove(id);
        self.touch();
    }

    /// Runs what was typed into the console, and notes it with its result.
    pub async fn console(&self, id: &str, script: &str) -> Result<()> {
        let params = json!({
            "expression": script, "replMode": true, "awaitPromise": true,
            "generatePreview": true, "userGesture": true
        });
        let note = |level, text| {
            let mut state = self.state();
            let record = state.records.entry(id.into()).or_default();
            record.say(level, text, String::new());
            drop(state);
            self.touch();
        };
        note(LogLevel::Info, format!("> {script}"));
        let result = self.call(id, "Runtime.evaluate", params).await?;
        let details = &result["exceptionDetails"];
        let (level, answer) = if details.is_null() {
            (LogLevel::Info, shown(&result["result"]))
        } else {
            let thrown = details["exception"]["description"].as_str();
            let thrown = thrown.or(details["text"].as_str()).unwrap_or("Error");
            (LogLevel::Error, thrown.to_owned())
        };
        note(level, answer);
        Ok(())
    }

    fn on_channel(&self, channel: &str, change: impl FnOnce(&mut Tab)) {
        if let Some(tab) = self.state().tabs.iter_mut().find(|t| t.channel == channel) {
            change(tab);
        }
        self.touch();
    }

    /// Takes a page in: one that a link of `opener` made, or one that was asked for.
    async fn adopt(
        &self,
        connection: &Connection,
        id: String,
        session: &str,
        opener: Option<&Tab>,
    ) -> Result<()> {
        let attached = connection
            .call(
                "",
                "Target.attachToTarget",
                json!({ "targetId": id, "flatten": true }),
            )
            .await?;
        let channel = attached["sessionId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        self.state().tabs.push(Tab {
            id: id.clone(),
            session: session.into(),
            size: (1280, 800),
            channel: channel.clone(),
            agent: opener.is_some_and(|tab| tab.agent),
            opener: opener.map(|tab| tab.id.clone()),
            ..Tab::default()
        });
        // What changed before the tab was known was not noted.
        let info = connection
            .call("", "Target.getTargetInfo", json!({ "targetId": id }))
            .await?;
        self.describe(&info["targetInfo"]);
        connection.call(&channel, "Page.enable", json!({})).await?;
        // Without these a page works as well, only some of its fields do not.
        for (method, params) in [
            (
                "Runtime.addBinding",
                json!({ "name": "debilChoice", "executionContextName": WORLD }),
            ),
            (
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": CHOOSE, "worldName": WORLD, "runImmediately": true }),
            ),
            (
                "Page.setInterceptFileChooserDialog",
                json!({ "enabled": true }),
            ),
        ] {
            if let Err(error) = connection.call(&channel, method, params).await {
                log::warn!("browser: {method}: {error:#}");
            }
        }
        for domain in ["Runtime.enable", "Log.enable", "Network.enable"] {
            connection.call(&channel, domain, json!({})).await?;
        }
        if self.place(session).is_some() {
            let names = ["localhost", "127.0.0.1", "[::1]", "*.localhost"];
            let all = names.iter().flat_map(|name| ["/*", ":*"].map(|end| format!("*://{name}{end}")));
            let patterns: Vec<Value> = all.map(|all| json!({ "urlPattern": all })).collect();
            let params = json!({ "patterns": patterns });
            connection.call(&channel, "Fetch.enable", params).await?;
        }
        self.start_frames(connection, &channel).await?;
        self.touch();
        Ok(())
    }

    /// Where a session works, so that `localhost` in its pages means that computer.
    pub fn belongs(&self, session: &str, folder: &Path) {
        let mut state = self.state();
        match crate::host::of(folder) {
            Some(host) => state.places.insert(session.into(), host),
            None => state.places.remove(session),
        };
    }

    fn place(&self, session: &str) -> Option<Host> {
        self.state().places.get(session).cloned()
    }

    /// Makes a way to where an address leads on another computer. Returns the port of it here,
    /// or nothing for any other address.
    async fn way(&self, session: &str, url: &str) -> Result<Option<u16>> {
        let port = tunnel::port_of(url).filter(|_| is_local(&host(url)));
        let (Some(port), Some(place)) = (port, self.place(session)) else {
            return Ok(None);
        };
        let tunnels = self.tunnels.clone();
        let here = tokio::task::spawn_blocking(move || tunnels.to(&place, port)).await??;
        Ok(Some(here))
    }

    /// Sends a request of a page for `localhost` on to the computer that is meant.
    async fn lead(&self, connection: &Connection, channel: &str, params: &Value) {
        let url = params["request"]["url"].as_str().unwrap_or_default();
        let tab = |t: &&Tab| t.channel == channel;
        let session = self.state().tabs.iter().find(tab).map(|t| t.session.clone());
        let id = &params["requestId"];
        let (method, answer) = match self.way(&session.unwrap_or_default(), url).await {
            Ok(None) => ("Fetch.continueRequest", json!({ "requestId": id })),
            Ok(Some(here)) => {
                let url = tunnel::with_port(url, here);
                ("Fetch.continueRequest", json!({ "requestId": id, "url": url }))
            }
            Err(error) => {
                log::info!("browser: {error:#}");
                let why = json!({ "requestId": id, "errorReason": "ConnectionRefused" });
                ("Fetch.failRequest", why)
            }
        };
        let _ = connection.send(channel, method, answer);
    }

    /// Asks for the title of a page, since the browser tells it only when the address changes.
    fn look_again(
        self: &Arc<Self>,
        connection: &Arc<Connection>,
        channel: &str,
        after: Duration,
        runtime: &tokio::runtime::Handle,
    ) {
        let id = {
            let mut state = self.state();
            let tab = state.tabs.iter_mut().find(|t| t.channel == channel);
            let Some(tab) = tab.filter(|t| t.looked.is_none_or(|at| at.elapsed() >= after)) else {
                return;
            };
            tab.looked = Some(Instant::now());
            tab.id.clone()
        };
        let (hub, connection) = (self.clone(), connection.clone());
        runtime.spawn(async move {
            let asked = json!({ "targetId": id });
            if let Ok(info) = connection.call("", "Target.getTargetInfo", asked).await {
                hub.describe(&info["targetInfo"]);
            }
        });
    }

    fn describe(&self, info: &Value) {
        let text = |key: &str| info[key].as_str().unwrap_or_default().to_owned();
        let (url, title) = (text("url"), text("title"));
        self.update(&text("targetId"), |tab| {
            tab.url.clone_from(&url);
            tab.title.clone_from(&title);
        });
        self.visit(Visit { url, title });
    }

    fn history_file(&self) -> PathBuf {
        self.profile.join("debil-history.json")
    }

    /// Notes a page for the list of recent ones.
    fn visit(&self, visit: Visit) {
        if !visit.url.starts_with("http") || visit.title.is_empty() {
            return;
        }
        let mut history = self.recent();
        history.reverse();
        if history.last() == Some(&visit) {
            return;
        }
        history.retain(|old| old.url != visit.url);
        history.push(visit);
        history.drain(..history.len().saturating_sub(MAX_VISITS));
        if let Err(error) = crate::store::write_json(&self.history_file(), &history) {
            log::warn!("the browser's history was not saved: {error:#}");
        }
        self.state().history = Some(history);
    }

    /// Pages that were looked at, also before the last start, the newest first.
    pub fn recent(&self) -> Vec<Visit> {
        let known = self.state().history.clone();
        let mut all = known.unwrap_or_else(|| {
            let read = crate::store::read_json(&self.history_file()).unwrap_or_default();
            self.state().history = Some(read);
            self.state().history.clone().unwrap_or_default()
        });
        all.reverse();
        all
    }

    /// What happened that the person should hear about, once.
    pub fn news(&self) -> Vec<Result<String, String>> {
        std::mem::take(&mut self.state().news)
    }

    /// The person sent a message, so what the agent used before is old.
    pub fn new_turn(&self, session: &str) {
        for tab in self
            .state()
            .tabs
            .iter_mut()
            .filter(|t| t.session == session)
        {
            tab.used = false;
            tab.pointer = None;
        }
        self.touch();
    }

    /// Answers what a page asks.
    pub async fn answer(&self, id: &str, accept: bool, text: Option<&str>) -> Result<()> {
        let mut params = json!({ "accept": accept });
        if let Some(text) = text {
            params["promptText"] = json!(text);
        }
        self.call(id, "Page.handleJavaScriptDialog", params).await?;
        self.update(id, |tab| tab.dialog = None);
        Ok(())
    }

    /// Takes one of the choices of a list, or closes it.
    pub async fn choose(&self, id: &str, choice: &Choice, index: Option<usize>) -> Result<()> {
        self.update(id, |tab| tab.choice = None);
        if let Some(index) = index {
            let params = json!({
                "expression": format!("debilChoose({index})"), "contextId": choice.context
            });
            self.call(id, "Runtime.evaluate", params).await?;
        }
        Ok(())
    }

    /// Gives a page the files it asked for. None if the person wants to give it nothing.
    pub async fn give(&self, id: &str, wish: &FileWish, files: &[PathBuf]) -> Result<()> {
        self.update(id, |tab| tab.files = None);
        if !files.is_empty() {
            let params = json!({ "files": files, "backendNodeId": wish.node });
            self.call(id, "DOM.setFileInputFiles", params).await?;
        }
        Ok(())
    }

    /// Brings a page to the front of its window; one behind another is not drawn.
    pub async fn show(&self, id: &str) -> Result<()> {
        let done = self.call(id, "Page.bringToFront", json!({})).await;
        done.map(|_| ())
    }

    async fn start_frames(&self, connection: &Connection, channel: &str) -> Result<()> {
        let params =
            json!({ "format": "jpeg", "quality": 85, "maxWidth": 2560, "maxHeight": 2560 });
        match connection
            .call(channel, "Page.startScreencast", params)
            .await
        {
            // A new tab got its size while it was still being set up.
            Err(error) if error.to_string().contains("already active") => Ok(()),
            result => result.map(|_| ()),
        }
    }

    pub async fn open(self: &Arc<Self>, session: &str, url: &str) -> Result<String> {
        self.open_for(session, url, false).await
    }

    async fn open_for(self: &Arc<Self>, session: &str, url: &str, agent: bool) -> Result<String> {
        let connection = self.connect().await?;
        let created = connection
            .call(
                "",
                "Target.createTarget",
                // A tab behind another one would not be drawn, so each gets a window.
                json!({ "url": "about:blank", "newWindow": true, "width": 1280, "height": 800 }),
            )
            .await?;
        let id = created["targetId"].as_str().context("no tab came back")?;
        self.adopt(&connection, id.into(), session, None).await?;
        self.update(id, |tab| tab.agent = agent);
        if let Err(error) = self.navigate(id, url).await {
            // The browser has a page of its own for what it could not reach.
            if !error.to_string().contains("net::ERR_") {
                let _ = self.close(id).await;
            }
            return Err(error);
        }
        Ok(id.into())
    }

    fn channel(&self, id: &str) -> Result<(Arc<Connection>, String)> {
        let state = self.state();
        let tab = state.tabs.iter().find(|t| t.id == id);
        let tab = tab.context("the browser tab is closed")?;
        let connection = state.connection.clone().context("the browser has closed")?;
        Ok((connection, tab.channel.clone()))
    }

    async fn call(&self, id: &str, method: &str, params: Value) -> Result<Value> {
        let (connection, channel) = self.channel(id)?;
        connection.call(&channel, method, params).await
    }

    pub async fn navigate(&self, id: &str, url: &str) -> Result<()> {
        let url = address(url);
        if url == "about:blank" {
            return Ok(());
        }
        if !is_page(&url) {
            bail!("only http and https addresses can be opened here");
        }
        self.update(id, |tab| {
            (tab.crashed, tab.loading) = (false, true);
            tab.wanted = url.clone();
            tab.pointer = None;
        });
        // Said here, it is more than that a connection was refused.
        let session = self.tab(id).map(|tab| tab.session).unwrap_or_default();
        if let Err(error) = self.way(&session, &url).await {
            self.update(id, |tab| tab.loading = false);
            return Err(error);
        }
        let result = self
            .call(id, "Page.navigate", json!({ "url": url }))
            .await?;
        if let Some(error) = result["errorText"].as_str() {
            // `stop` has cleared the mark: someone did not want to wait, which is no failure.
            if error == "net::ERR_ABORTED" && self.tab(id).is_some_and(|t| !t.loading) {
                return Ok(());
            }
            self.update(id, |tab| tab.loading = false);
            bail!("{url} could not be opened: {error}");
        }
        Ok(())
    }

    /// Steps through the history: -1 is back.
    pub async fn history(&self, id: &str, step: i64) -> Result<()> {
        let history = self
            .call(id, "Page.getNavigationHistory", json!({}))
            .await?;
        let index = history["currentIndex"].as_i64().unwrap_or(0) + step;
        let entry = usize::try_from(index).ok().map(|i| &history["entries"][i]);
        if let Some(entry) = entry.and_then(|e| e["id"].as_i64()) {
            self.call(
                id,
                "Page.navigateToHistoryEntry",
                json!({ "entryId": entry }),
            )
            .await?;
        }
        Ok(())
    }

    /// The pages before and after this one: how far away, title and address.
    pub async fn visited(&self, id: &str) -> Result<Vec<(i64, String, String)>> {
        let history = self
            .call(id, "Page.getNavigationHistory", json!({}))
            .await?;
        let now = history["currentIndex"].as_i64().unwrap_or(0);
        let entries = history["entries"].as_array().into_iter().flatten();
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let entries = entries
            .zip(0i64..)
            .map(|(entry, index)| (index - now, text(&entry["title"]), text(&entry["url"])));
        Ok(entries.collect())
    }

    pub async fn stop(&self, id: &str) -> Result<()> {
        self.update(id, |tab| tab.loading = false);
        self.call(id, "Page.stopLoading", json!({})).await?;
        Ok(())
    }

    pub async fn reload(&self, id: &str) -> Result<()> {
        self.update(id, |tab| tab.crashed = false);
        self.call(id, "Page.reload", json!({})).await.map(|_| ())
    }

    pub async fn close(&self, id: &str) -> Result<()> {
        let (connection, _) = self.channel(id)?;
        let mut all = self.tools_of(id);
        all.push(id.into());
        for id in &all {
            self.end_tools(&connection, id);
        }
        {
            let mut state = self.state();
            state.tabs.retain(|t| !all.contains(&t.id));
            state.records.retain(|id, _| !all.contains(id));
        }
        self.touch();
        let mut done = Ok(Value::Null);
        for id in &all {
            let end = json!({ "targetId": id });
            done = connection.call("", "Target.closeTarget", end).await;
        }
        // The last one is the page itself.
        done.map(|_| ())
    }

    /// Forgets everything that sites have stored, and which pages were looked at. The
    /// browser starts again for that, and the open pages are loaded again.
    pub async fn clear_data(self: &Arc<Self>) -> Result<()> {
        let (tabs, cleared) = {
            let _one = self.starting.lock().await;
            let (tabs, connection) = {
                let mut state = self.state();
                state.records.clear();
                state.tools.clear();
                (std::mem::take(&mut state.tabs), state.connection.take())
            };
            if let Some(connection) = connection {
                end(&mut connection.child.lock().unwrap());
            }
            // Everything of the sites is in here; the rest is of the browser itself.
            let data = self.profile.join("Default");
            let mut cleared = Ok(());
            // Its processes may write a last file while they end.
            for _ in 0..30 {
                cleared = match std::fs::remove_dir_all(&data) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                    _ => Ok(()),
                };
                if cleared.is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let _ = std::fs::remove_file(self.history_file());
            self.state().history = Some(vec![]);
            (
                tabs,
                cleared.with_context(|| format!("{} could not be deleted", data.display())),
            )
        };
        self.touch();
        // The pages come back in any case.
        for tab in tabs.into_iter().filter(|tab| !tab.is_tools()) {
            self.open_for(&tab.session, &tab.url, tab.agent).await?;
        }
        cleared
    }

    pub async fn close_session(&self, session: &str) {
        for tab in self.own_tabs(session) {
            let _ = self.close(&tab.id).await;
        }
    }

    /// Sets the page area. `scale` is the pixel ratio of the screen.
    pub async fn resize(&self, id: &str, size: (u32, u32), scale: f32, mobile: bool) -> Result<()> {
        let _one = self.sizing.lock().await;
        self.update(id, |tab| {
            tab.size = size;
            tab.mobile = mobile;
        });
        self.call(
            id,
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": size.0, "height": size.1, "deviceScaleFactor": scale, "mobile": mobile }),
        )
        .await?;
        self.call(
            id,
            "Emulation.setTouchEmulationEnabled",
            json!({ "enabled": mobile }),
        )
        .await?;
        // Chromium sends no new picture of a still page, so the old one would stay, stretched.
        let (connection, channel) = self.channel(id)?;
        connection
            .call(&channel, "Page.stopScreencast", json!({}))
            .await?;
        self.start_frames(&connection, &channel).await
    }

    /// Passes on what the person does. Errors only mean the page is gone.
    pub fn input(&self, id: &str, input: Input) {
        let Ok((connection, channel)) = self.channel(id) else {
            return;
        };
        for (method, params) in input_events(input) {
            let _ = connection.send(&channel, method, params);
        }
    }

    async fn evaluate(&self, id: &str, script: &str) -> Result<Value> {
        let result = self
            .call(
                id,
                "Runtime.evaluate",
                json!({ "expression": script, "returnByValue": true, "awaitPromise": true }),
            )
            .await?;
        if let Some(error) = result["exceptionDetails"]["exception"]["description"].as_str() {
            bail!("{}", error.lines().next().unwrap_or(error));
        }
        Ok(result["result"]["value"].clone())
    }

    /// Selects the next match on the page. False if there is none.
    pub async fn find(&self, id: &str, text: &str, back: bool) -> Result<bool> {
        let script = format!("window.find({}, false, {back}, true)", json!(text));
        Ok(self.evaluate(id, &script).await? == true)
    }

    pub async fn element_at(&self, id: &str, x: f64, y: f64) -> Result<Option<Element>> {
        let script = format!("(() => {{ {WHO}\nreturn {DESCRIBE}({x}, {y}) }})()");
        let found = self.evaluate(id, &script).await?;
        let Some(text) = found.as_str() else {
            return Ok(None);
        };
        let found: Value = serde_json::from_str(text)?;
        let side = |n: usize| found["rect"][n].as_f64().unwrap_or(0.);
        Ok(Some(Element {
            selector: found["selector"].as_str().unwrap_or_default().into(),
            html: found["html"].as_str().unwrap_or_default().into(),
            components: (found["names"].as_array().into_iter().flatten())
                .filter_map(|n| n.as_str().map(String::from))
                .collect(),
            rect: [side(0), side(1), side(2), side(3)],
        }))
    }

    /// The HTML of what is inside a part of the visible page.
    pub async fn elements_in(&self, id: &str, area: [f64; 4]) -> Result<Vec<String>> {
        let [x, y, w, h] = area;
        let found = self
            .evaluate(id, &format!("{INSIDE}({x}, {y}, {w}, {h})"))
            .await?;
        let found = found.as_array().into_iter().flatten();
        Ok(found.filter_map(|e| e.as_str().map(String::from)).collect())
    }

    /// The whole page as a PDF.
    pub async fn print(&self, id: &str) -> Result<Vec<u8>> {
        let params = json!({ "printBackground": true, "preferCSSPageSize": true });
        let result = self.call(id, "Page.printToPDF", params).await?;
        let data = result["data"].as_str().unwrap_or_default();
        Ok(base64::engine::general_purpose::STANDARD.decode(data)?)
    }

    /// A PNG of the visible page or a part of it, measured from the corner of what is visible.
    pub async fn picture(&self, id: &str, part: Option<[f64; 4]>) -> Result<Vec<u8>> {
        let _one = self.sizing.lock().await;
        let mut params = json!({ "format": "png" });
        if let Some([x, y, width, height]) = part {
            // The browser counts from the top of the whole page.
            let metrics = self.call(id, "Page.getLayoutMetrics", json!({})).await?;
            let seen = &metrics["cssVisualViewport"];
            let (x, y) = (
                x + seen["pageX"].as_f64().unwrap_or(0.),
                y + seen["pageY"].as_f64().unwrap_or(0.),
            );
            params["clip"] = json!({ "x": x, "y": y, "width": width.max(1.), "height": height.max(1.), "scale": 1 });
        }
        let result = self.call(id, "Page.captureScreenshot", params).await?;
        let data = result["data"].as_str().unwrap_or_default();
        Ok(base64::engine::general_purpose::STANDARD.decode(data)?)
    }

    /// The page an agent means. Without an id that is one of its own, or, if it has none, the
    /// one the person has open.
    fn target(&self, session: &str, args: &Value) -> Option<Tab> {
        let mut tabs = self.own_tabs(session);
        match args["tab"].as_str().filter(|t| !t.is_empty()) {
            Some(id) => tabs.into_iter().find(|t| t.id == id),
            None if tabs.iter().any(|t| t.agent) => tabs.into_iter().rfind(|t| t.agent),
            None => tabs.pop(),
        }
    }

    /// Writes the page into a call before anybody is asked about it, since another one may
    /// be the newest by the time of the answer.
    pub fn settle_on(&self, session: &str, mut args: Value) -> Value {
        if !matches!(args["action"].as_str(), Some("open" | "list"))
            && let Some(tab) = self.target(session, &args)
        {
            args["tab"] = json!(tab.id);
        }
        args
    }

    /// The host an agent's action would touch.
    pub fn site(&self, session: &str, args: &Value) -> String {
        match args["url"].as_str().filter(|_| args["action"] == "open") {
            Some(url) => host(&address(url)),
            None => self
                .target(session, args)
                .map(|tab| host(&tab.url))
                .unwrap_or_default(),
        }
    }

    /// Notes that the person allowed an action on this site.
    pub fn allow(&self, session: &str, site: &str) {
        let key = (session.to_owned(), site.to_owned());
        self.state().allowed.insert(key);
    }

    /// Whether an action needs no question: on this computer, or a look at a site the person
    /// has let the agent use before.
    pub fn is_free(&self, session: &str, action: &str, site: &str) -> bool {
        let key = (session.to_owned(), site.to_owned());
        action == "list"
            || is_local(site)
            || only_looks(action) && self.state().allowed.contains(&key)
    }

    /// How many lines of the console are errors.
    pub fn errors(&self, id: &str) -> usize {
        let state = self.state();
        let lines = state.records.get(id).into_iter().flat_map(|r| &r.lines);
        lines.filter(|l| l.level == LogLevel::Error).count()
    }

    /// Carries out an agent's action on a site that it may use. Returns text and maybe a
    /// picture as a data address.
    pub async fn act(
        self: &Arc<Self>,
        session: &str,
        args: &Value,
        site: &str,
    ) -> Result<(String, Option<String>)> {
        let action = args["action"].as_str().unwrap_or_default();
        let now = self.site(session, args);
        if action != "list" && now != site {
            bail!(
                "the page is on {now} now and no longer on {site}, so nothing was done. Try again"
            );
        }
        if action == "list" {
            let tabs = self.own_tabs(session);
            let lines: Vec<String> = tabs
                .iter()
                .map(|t| {
                    let whose = if t.agent {
                        ""
                    } else {
                        " (the user's own page)"
                    };
                    format!("{} {} {}{whose}", t.id, t.url, t.title)
                })
                .collect();
            return Ok((
                if lines.is_empty() {
                    "No tab is open.".into()
                } else {
                    lines.join("\n")
                },
                None,
            ));
        }
        let existing = self.target(session, args);
        let id = match (action, existing) {
            ("open", existing) => {
                let url = args["url"].as_str().context("`url` is missing")?;
                let own = self.tabs(session).iter().filter(|t| t.agent).count();
                match existing {
                    Some(tab) if !args["tab"].is_null() && !tab.agent => {
                        bail!("that page is the user's own. Open one of yours, without `tab`")
                    }
                    Some(tab)
                        if !args["tab"].is_null() || tab.agent && tab.url == "about:blank" =>
                    {
                        self.navigate(&tab.id, url).await?;
                        tab.id
                    }
                    _ if own >= MAX_PAGES => bail!(
                        "{own} of your pages are open. Give the `tab` of one to use it again, or close some"
                    ),
                    _ => self.open_for(session, url, true).await?,
                }
            }
            ("close", Some(tab)) if !tab.agent => {
                bail!("the user opened that page, so only the user closes it")
            }
            (_, Some(tab)) => tab.id,
            (_, None) if !args["tab"].is_null() => bail!("that tab is closed; use list"),
            (_, None) => bail!("no browser tab is open; use open with a url"),
        };
        /// Stopping the agent drops the work in the middle.
        struct Busy<'a>(&'a Hub, &'a str);
        impl Drop for Busy<'_> {
            fn drop(&mut self) {
                self.0.update(self.1, |tab| tab.busy = false);
            }
        }
        self.update(&id, |tab| (tab.busy, tab.used) = (true, true));
        let _busy = Busy(self, &id);
        if action == "dialog" {
            let accept = args["accept"].as_bool().context("`accept` is missing")?;
            if self.tab(&id).is_none_or(|tab| tab.dialog.is_none()) {
                bail!("the page asks nothing");
            }
            self.answer(&id, accept, args["text"].as_str()).await?;
        }
        let work = async {
            // It may be behind another page of the same window.
            self.show(&id).await?;
            self.act_on(&id, action, args).await
        };
        // A page that asks something answers nothing else.
        tokio::select! {
            biased;
            asked = self.asked(&id) => {
                let options = if asked.kind == "prompt" { "accept and text" } else { "accept" };
                Ok((format!(
                    "The page stands still, since it asks this ({}): {}\nAnswer it with the action dialog, with {options}.",
                    asked.kind, asked.text
                ), None))
            }
            result = work => result,
        }
    }

    /// Waits until a page asks something.
    async fn asked(&self, id: &str) -> Dialog {
        let mut changes = self.watch();
        loop {
            if let Some(dialog) = self.tab(id).and_then(|tab| tab.dialog) {
                return dialog;
            }
            if changes.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }

    async fn act_on(
        &self,
        id: &str,
        action: &str,
        args: &Value,
    ) -> Result<(String, Option<String>)> {
        match action {
            "open" | "dialog" => {}
            "run" => {
                let script = args["script"].as_str().context("`script` is missing")?;
                let params = json!({
                    "expression": script, "replMode": true, "awaitPromise": true,
                    "generatePreview": true, "userGesture": true
                });
                let result = self.call(id, "Runtime.evaluate", params).await?;
                if let Some(error) = result["exceptionDetails"]["exception"]["description"].as_str()
                {
                    bail!("{error}");
                }
                let text: String = shown(&result["result"]).chars().take(MAX_TEXT).collect();
                return Ok((text, None));
            }
            "read" => return Ok((self.read(id).await?, None)),
            "screenshot" => {
                let picture = self.picture(id, None).await?;
                let data = base64::engine::general_purpose::STANDARD.encode(picture);
                let text = "The screenshot follows.".into();
                return Ok((text, Some(format!("data:image/png;base64,{data}"))));
            }
            "console" => {
                let lines: Vec<String> = self
                    .recorded(id)
                    .lines
                    .iter()
                    .map(|l| {
                        format!("{:?} {} {}", l.level, l.text, l.place)
                            .trim_end()
                            .into()
                    })
                    .collect();
                return Ok((last_lines(lines, "The console is empty."), None));
            }
            "network" => {
                let lines: Vec<String> = self
                    .recorded(id)
                    .loads
                    .iter()
                    .map(|l| {
                        let state = match (l.failure.as_str(), l.status) {
                            ("", 0) => "pending".to_owned(),
                            ("", status) => status.to_string(),
                            (failure, _) => failure.to_owned(),
                        };
                        let time = l.time.map(|t| format!(" {t} ms")).unwrap_or_default();
                        let url: String = l.url.chars().take(300).collect();
                        format!("{state} {} {url} {}{time}", l.method, l.kind)
                    })
                    .collect();
                return Ok((last_lines(lines, "Nothing was loaded."), None));
            }
            "close" => {
                self.close(id).await?;
                return Ok(("Closed.".into(), None));
            }
            "back" => self.history(id, -1).await?,
            "scroll" => {
                let down = args["down"].as_f64().unwrap_or(600.);
                self.evaluate(id, &format!("window.scrollBy(0, {down})"))
                    .await?;
            }
            "click" => {
                let (x, y) = self.point(id, args).await?;
                self.point_out(id, x, y);
                for input in [
                    Input::Move { x, y, held: false },
                    Input::Down { x, y, clicks: 1 },
                    Input::Up { x, y, clicks: 1 },
                ] {
                    for (method, params) in input_events(input) {
                        self.call(id, method, params).await?;
                    }
                }
            }
            "type" => {
                let text = args["text"].as_str().context("`text` is missing")?;
                let mut found = json!(true);
                if let Some(element) = args["element"].as_u64() {
                    let text = json!(text.trim());
                    let script = format!(
                        r#"(() => {{
                          const e = (window.__debil || [])[{element}];
                          if (!e) return false;
                          e.focus();
                          if (e.tagName !== 'SELECT') {{ if (e.select) e.select(); return true; }}
                          const option = [...e.options].find(o => o.label.trim() === {text} || o.value === {text});
                          if (!option) return [...e.options].map(o => o.label.trim()).join(', ').slice(0, 2000);
                          option.selected = true;
                          for (const name of ['input', 'change']) e.dispatchEvent(new Event(name, {{ bubbles: true }}));
                          return null;
                        }})()"#
                    );
                    found = self.evaluate(id, &script).await?;
                    if let Ok((x, y)) = self.point(id, args).await {
                        self.point_out(id, x, y);
                    }
                }
                match &found {
                    Value::Bool(true) => {
                        self.call(id, "Input.insertText", json!({ "text": text }))
                            .await?;
                    }
                    // A choice of a list was taken.
                    Value::Null => {}
                    Value::String(choices) => {
                        bail!("that is a list without such a choice. It has: {choices}")
                    }
                    _ => bail!("there is no element {}; use read again", args["element"]),
                }
            }
            "press" => {
                let key = args["key"].as_str().context("`key` is missing")?;
                let (key, modifiers) = chord(key)?;
                for (method, params) in key_events(&key, modifiers) {
                    self.call(id, method, params).await?;
                }
            }
            other => bail!("there is no browser action named {other}"),
        }
        self.settle(id).await;
        let now = self
            .evaluate(id, "document.title + '\\n' + location.href")
            .await?;
        let now = now.as_str().unwrap_or_default();
        Ok((format!("Done. The page is now:\n{now}"), None))
    }

    /// Notes where the agent does something, for the person who watches.
    fn point_out(&self, id: &str, x: f64, y: f64) {
        self.update(id, |tab| {
            let turn = tab.pointer.map_or(0, |last| last.turn) + 1;
            tab.pointer = Some(Pointer { x, y, turn });
        });
    }

    /// Gives a page that started loading some time to finish.
    async fn settle(&self, id: &str) {
        tokio::time::sleep(Duration::from_millis(300)).await;
        for _ in 0..50 {
            if !self.tab(id).is_some_and(|t| t.loading) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    async fn read(&self, id: &str) -> Result<String> {
        let text = self.evaluate(id, READ).await?;
        let page: Value = serde_json::from_str(text.as_str().unwrap_or("{}"))?;
        let body = page["text"].as_str().unwrap_or_default();
        let mut out = format!(
            "{}\n{}\n\n{}",
            page["title"].as_str().unwrap_or_default(),
            page["url"].as_str().unwrap_or_default(),
            body.chars().take(MAX_TEXT).collect::<String>()
        );
        if body.chars().count() > MAX_TEXT {
            out.push_str("\n[the rest was cut]");
        }
        out.push_str("\n\nElements:\n");
        for line in page["lines"].as_array().into_iter().flatten() {
            out.push_str(line.as_str().unwrap_or_default());
            out.push('\n');
        }
        Ok(out)
    }

    async fn point(&self, id: &str, args: &Value) -> Result<(f64, f64)> {
        if let (Some(x), Some(y)) = (args["x"].as_f64(), args["y"].as_f64()) {
            return Ok((x, y));
        }
        let element = args["element"]
            .as_u64()
            .context("say which `element`, or give `x` and `y`")?;
        let script = format!(
            "(() => {{ const e = (window.__debil || [])[{element}]; if (!e || !e.isConnected) return null; e.scrollIntoView({{ block: 'center', behavior: 'instant' }}); const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2] }})()"
        );
        let found = self.evaluate(id, &script).await?;
        match (found[0].as_f64(), found[1].as_f64()) {
            (Some(x), Some(y)) => Ok((x, y)),
            _ => bail!("there is no element {element}; use read again"),
        }
    }
}

/// The end of a long list, as the newest lines matter most.
fn last_lines(lines: Vec<String>, none: &str) -> String {
    let mut size = 0;
    let kept = lines.iter().rev().take_while(|line| {
        size += line.chars().count() + 1;
        size <= MAX_TEXT
    });
    let kept = kept.count();
    match lines.len() - kept {
        _ if lines.is_empty() => none.into(),
        0 => lines.join("\n"),
        left => format!("[{left} earlier]\n{}", lines[left..].join("\n")),
    }
}

fn input_events(input: Input) -> Vec<(&'static str, Value)> {
    let mouse = |kind: &str, x: f64, y: f64, held: bool, clicks: u32| {
        json!({
            "type": kind, "x": x, "y": y, "clickCount": clicks,
            "button": if held { "left" } else { "none" }, "buttons": held as u32
        })
    };
    let event = match input {
        Input::Move { x, y, held } => mouse("mouseMoved", x, y, held, 0),
        Input::Down { x, y, clicks } => mouse("mousePressed", x, y, true, clicks),
        Input::Up { x, y, clicks } => {
            let mut event = mouse("mouseReleased", x, y, true, clicks);
            event["buttons"] = json!(0);
            event
        }
        Input::Wheel { x, y, dx, dy } => {
            json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy })
        }
        // One character comes from a key, and pages listen to keys.
        Input::Text(text) => {
            let mut chars = text.chars();
            return match (chars.next(), chars.next()) {
                (Some(_), None) => key_events(&text, 0),
                _ => vec![("Input.insertText", json!({ "text": text }))],
            };
        }
        Input::Compose(text) => {
            let end = text.encode_utf16().count();
            let params = json!({ "text": text, "selectionStart": end, "selectionEnd": end });
            return vec![("Input.imeSetComposition", params)];
        }
        Input::Key { key, modifiers } => return key_events(&key, modifiers),
    };
    vec![("Input.dispatchMouseEvent", event)]
}

const ALT: u32 = 1;
const CONTROL: u32 = 2;
const META: u32 = 4;
const SHIFT: u32 = 8;

/// Reads `Enter`, `a` or `Control+Shift+K`.
fn chord(text: &str) -> Result<(String, u32)> {
    let (before, key) = match text.strip_suffix("++") {
        Some(before) => (before, "+"),
        None => text
            .rsplit_once('+')
            .filter(|(_, key)| !key.is_empty())
            .unwrap_or(("", text)),
    };
    let mut modifiers = 0;
    for name in before.split('+').filter(|n| !n.is_empty()) {
        modifiers |= match name.to_ascii_lowercase().as_str() {
            "alt" | "option" => ALT,
            "control" | "ctrl" => CONTROL,
            "meta" | "cmd" | "command" | "super" => META,
            "shift" => SHIFT,
            _ => bail!("there is no key {name} to hold; use Control, Shift, Alt or Meta"),
        };
    }
    let key = match key.to_ascii_lowercase().as_str() {
        "space" => " ".into(),
        "esc" => "Escape".into(),
        "return" => "Enter".into(),
        "left" | "right" | "up" | "down" => {
            let (first, rest) = key.split_at(1);
            format!("Arrow{}{}", first.to_uppercase(), rest.to_lowercase())
        }
        // Holding Control turns no letter into a capital one.
        lower if key.chars().count() == 1 && modifiers & !SHIFT != 0 => lower.into(),
        _ => key.into(),
    };
    if key.chars().count() != 1 && named(&key).is_none() {
        bail!(
            "there is no key named {key}; use a character, Enter, Tab, Space, Escape, Backspace, Delete, \
             Insert, Home, End, PageUp, PageDown, ArrowLeft and so on, or F1 to F12"
        );
    }
    Ok((key, modifiers))
}

/// The number of a key that has a name.
fn named(key: &str) -> Option<u32> {
    Some(match key {
        "Enter" => 13,
        "Tab" => 9,
        "Backspace" => 8,
        "Delete" => 46,
        "Insert" => 45,
        "Escape" => 27,
        "ArrowLeft" => 37,
        "ArrowUp" => 38,
        "ArrowRight" => 39,
        "ArrowDown" => 40,
        "Home" => 36,
        "End" => 35,
        "PageUp" => 33,
        "PageDown" => 34,
        key => {
            let number: u32 = key.strip_prefix('F')?.parse().ok()?;
            return (1..=12).contains(&number).then_some(111 + number);
        }
    })
}

/// The number and the name of the key that writes a character on a US keyboard, and whether
/// Shift is held for it.
fn typed(c: char) -> (u32, String, bool) {
    const PLAIN: &str = "`-=[]\\;',./1234567890";
    const SHIFTED: &str = "~_+{}|:\"<>?!@#$%^&*()";
    let base = SHIFTED.chars().position(|s| s == c);
    let plain = base.and_then(|at| PLAIN.chars().nth(at)).unwrap_or(c);
    let shift = base.is_some() || c.is_ascii_uppercase();
    let (code, name) = match plain {
        'a'..='z' | 'A'..='Z' => {
            let upper = plain.to_ascii_uppercase();
            (upper as u32, format!("Key{upper}"))
        }
        '0'..='9' => (plain as u32, format!("Digit{plain}")),
        ' ' => (32, "Space".into()),
        '`' => (192, "Backquote".into()),
        '-' => (189, "Minus".into()),
        '=' => (187, "Equal".into()),
        '[' => (219, "BracketLeft".into()),
        ']' => (221, "BracketRight".into()),
        '\\' => (220, "Backslash".into()),
        ';' => (186, "Semicolon".into()),
        '\'' => (222, "Quote".into()),
        ',' => (188, "Comma".into()),
        '.' => (190, "Period".into()),
        '/' => (191, "Slash".into()),
        // Another keyboard has it.
        _ => (0, String::new()),
    };
    (code, name, shift)
}

fn key_events(key: &str, mut modifiers: u32) -> Vec<(&'static str, Value)> {
    let mut chars = key.chars();
    let (code, name, text) = match (chars.next(), chars.next()) {
        (Some(c), None) => {
            let (code, name, shift) = typed(c);
            if shift {
                modifiers |= SHIFT;
            }
            // With Control held a key writes nothing.
            let writes = modifiers & (ALT | CONTROL | META) == 0;
            (code, name, if writes { key } else { "" })
        }
        _ => {
            let text = if key == "Enter" { "\r" } else { "" };
            (named(key).unwrap_or(0), key.to_owned(), text)
        }
    };
    let mut down = json!({
        "type": if text.is_empty() { "rawKeyDown" } else { "keyDown" },
        "key": key, "code": name, "windowsVirtualKeyCode": code, "modifiers": modifiers
    });
    if !text.is_empty() {
        down["text"] = json!(text);
    }
    // Headless pages have no menu that would turn these into edits.
    let command = match (modifiers & (CONTROL | META) != 0, key) {
        (true, "a") => "selectAll",
        (true, "c") => "copy",
        (true, "x") => "cut",
        (true, "z") if modifiers & SHIFT == 0 => "undo",
        (true, "z" | "y") => "redo",
        _ => "",
    };
    if !command.is_empty() {
        down["commands"] = json!([command]);
    }
    let up = json!({ "type": "keyUp", "key": key, "code": name, "windowsVirtualKeyCode": code, "modifiers": modifiers });
    vec![
        ("Input.dispatchKeyEvent", down),
        ("Input.dispatchKeyEvent", up),
    ]
}

/// Where people look for downloads.
fn downloads_dir() -> PathBuf {
    let named = std::fs::read_to_string(home().join(".config/user-dirs.dirs"));
    let named = named.unwrap_or_default();
    let line = named
        .lines()
        .find_map(|l| l.strip_prefix("XDG_DOWNLOAD_DIR="));
    let folder = line.map(|l| {
        PathBuf::from(
            l.trim_matches('"')
                .replace("$HOME", &home().to_string_lossy()),
        )
    });
    let folder = folder.filter(|dir| dir.is_absolute());
    folder.unwrap_or_else(|| home().join("Downloads"))
}

/// Moves a file that is complete to its place, beside one that has its name.
fn keep_download(from: &Path, folder: &Path, name: &str) -> Result<PathBuf> {
    // The page chose the name.
    let name = Path::new(name).file_name().map(PathBuf::from);
    let name = name.unwrap_or_else(|| "download".into());
    let stem = name.file_stem().unwrap_or_default().to_string_lossy();
    let end = name
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()));
    let end = end.unwrap_or_default();
    std::fs::create_dir_all(folder)?;
    for number in 0..1000 {
        let to = match number {
            0 => folder.join(&name),
            n => folder.join(format!("{stem} ({n}){end}")),
        };
        // Fails if there is one, also if it came this moment.
        match std::fs::File::create_new(&to) {
            Ok(_) => {
                if std::fs::rename(from, &to).is_err() {
                    std::fs::copy(from, &to)?;
                    std::fs::remove_file(from)?;
                }
                return Ok(to);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    bail!(
        "there are too many files with this name in {}",
        folder.display()
    )
}

/// Saves something under a name that is free among the person's downloads.
pub fn save_download(bytes: &[u8], name: &str) -> Result<PathBuf> {
    let name: String = name
        .chars()
        .map(|c| if c == '/' || c.is_control() { ' ' } else { c })
        .take(100)
        .collect();
    let file = std::env::temp_dir().join(format!("debil-{}", uuid::Uuid::new_v4()));
    std::fs::write(&file, bytes)?;
    keep_download(&file, &downloads_dir(), name.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_is_told_in_words() {
        let told = |args| told(&args);
        assert_eq!(
            told(json!({ "action": "run", "script": "a()" })),
            "Run in the page:\na()"
        );
        assert_eq!(
            told(json!({ "action": "type", "element": 3, "text": "x" })),
            "Type into element 3 of the page: x"
        );
        assert_eq!(
            told(json!({ "action": "click", "x": 1.2, "y": 9 })),
            "Click the page at 1, 9"
        );
        // Nothing is hidden behind words that do not fit.
        assert!(told(json!({ "action": "fly", "to": "x" })).contains("fly"));
    }

    #[test]
    fn a_browser_that_does_not_start_says_why() {
        let log = "[1:1:ERROR:a.cc(1)] No usable sandbox!\n#0 0x55\n";
        assert_eq!(why(log).unwrap(), "No usable sandbox!");
        assert_eq!(why("sh: 1: x\n\n").unwrap(), "sh: 1: x");
        assert_eq!(why("\n"), None);
    }

    /// It may be gone before the first question is even asked.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_browser_that_ends_at_once_keeps_nobody_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::new(dir.path().into(), None);
        for _ in 0..20 {
            let connection = hub.launch(Path::new("true")).unwrap();
            let asked = connection.ask("", "Any.thing", json!({}));
            let answer = tokio::time::timeout(Duration::from_secs(5), asked).await;
            assert!(answer.expect("it still waits").is_err());
        }
    }

    #[test]
    fn keys_arrive_as_keys() {
        let down = |key: &str| {
            let (key, modifiers) = chord(key).unwrap();
            key_events(&key, modifiers)[0].1.clone()
        };
        let space = down("Space");
        assert_eq!(
            (&space["key"], &space["text"], &space["code"]),
            (&json!(" "), &json!(" "), &json!("Space"))
        );
        let all = down("Control+A");
        assert_eq!(
            (&all["key"], &all["modifiers"], &all["text"]),
            (&json!("a"), &json!(2), &json!(null))
        );
        assert_eq!(
            (&all["windowsVirtualKeyCode"], &all["commands"][0]),
            (&json!(65), &json!("selectAll"))
        );
        assert_eq!(down("Ctrl+Shift+z")["commands"][0], "redo");
        assert_eq!(down("F5")["windowsVirtualKeyCode"], 116);
        assert_eq!(down("+")["code"], "Equal");
        assert_eq!(down("Control++")["modifiers"], 10);
        assert_eq!(down("left")["key"], "ArrowLeft");
        assert!(chord("Entr").is_err() && chord("Hyper+a").is_err());
        let typed = &input_events(Input::Text("?".into()))[0].1;
        assert_eq!(
            (&typed["text"], &typed["code"], &typed["modifiers"]),
            (&json!("?"), &json!("Slash"), &json!(8))
        );
        assert_eq!(
            input_events(Input::Text("日本".into()))[0].0,
            "Input.insertText"
        );
    }

    /// A hub with pages, without a browser.
    fn hub_with(tabs: &[(&str, &str, bool)]) -> (tempfile::TempDir, Arc<Hub>) {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::new(dir.path().into(), Some("/none".into()));
        for (id, url, agent) in tabs {
            hub.state().tabs.push(Tab {
                id: (*id).into(),
                session: "s".into(),
                url: (*url).into(),
                agent: *agent,
                ..Tab::default()
            });
        }
        (dir, hub)
    }

    #[tokio::test]
    async fn an_agent_leaves_the_persons_pages_alone() {
        let (_dir, hub) = hub_with(&[
            ("1", "https://a.com/", true),
            ("2", "https://b.com/", false),
        ]);
        let click = hub.settle_on("s", json!({ "action": "click", "element": 1 }));
        assert_eq!(
            (&click["tab"], hub.site("s", &click)),
            (&json!("1"), "a.com".into())
        );
        // While the person is asked, the page goes somewhere else.
        hub.update("1", |tab| tab.url = "https://c.com/".into());
        let error = hub.act("s", &click, "a.com").await.unwrap_err().to_string();
        assert!(error.contains("c.com"), "{error}");
        let close = json!({ "action": "close", "tab": "2" });
        let error = hub.act("s", &close, "b.com").await.unwrap_err().to_string();
        assert!(error.contains("the user opened"), "{error}");
        let open = json!({ "action": "open", "tab": "2", "url": "https://d.com" });
        assert!(hub.act("s", &open, "d.com").await.is_err());
        let (list, _) = hub
            .act("s", &json!({ "action": "list" }), "")
            .await
            .unwrap();
        assert_eq!(list.matches("the user's own page").count(), 1, "{list}");
        for n in 0..MAX_PAGES {
            hub.state().tabs.push(Tab {
                id: format!("own{n}"),
                session: "s".into(),
                agent: true,
                url: "https://a.com/".into(),
                ..Tab::default()
            });
        }
        let open = json!({ "action": "open", "url": "https://d.com" });
        let error = hub.act("s", &open, "d.com").await.unwrap_err().to_string();
        assert!(error.contains("pages are open"), "{error}");
    }

    #[test]
    fn downloads_replace_nothing_and_history_lasts() {
        let (dir, hub) = hub_with(&[]);
        let from = dir.path().join("x");
        for expected in ["a.txt", "a (1).txt"] {
            std::fs::write(&from, expected).unwrap();
            let to = keep_download(&from, dir.path(), "../../a.txt").unwrap();
            assert_eq!(to, dir.path().join(expected));
            assert_eq!(std::fs::read_to_string(to).unwrap(), expected);
        }
        let visit = |url: &str| Visit {
            url: url.into(),
            title: "T".into(),
        };
        for url in [
            "https://a.com",
            "https://b.com",
            "https://a.com",
            "about:blank",
        ] {
            hub.visit(visit(url));
        }
        let again = Hub::new(dir.path().into(), None);
        assert_eq!(
            again.recent(),
            [visit("https://a.com"), visit("https://b.com")]
        );
    }

    #[test]
    fn addresses_hosts_and_searches() {
        assert_eq!(address("example.com/a"), "https://example.com/a");
        assert_eq!(address("localhost:3000"), "http://localhost:3000");
        assert_eq!(address("rust book"), "https://duckduckgo.com/?q=rust+book");
        assert_eq!(address("about:blank"), "about:blank");
        assert_eq!(address("myserver:8080/x"), "http://myserver:8080/x");
        assert_eq!(address("myserver/"), "http://myserver/");
        assert_eq!(address("[::1]:3000"), "http://[::1]:3000");
        assert_eq!(address("192.168.0.1"), "http://192.168.0.1");
        assert_eq!(address("example.com/"), "https://example.com/");
        assert_eq!(
            address("what is 3:4"),
            "https://duckduckgo.com/?q=what+is+3%3A4"
        );
        assert_eq!(host("http://localhost:3000/x"), "localhost");
        assert!(is_page("https://a.b/c") && is_page("about:blank"));
        assert!(!is_page("file:///etc/passwd") && !is_page("javascript://localhost/%0ax"));
        assert!(is_local(&host("about:blank")));
        assert!(!is_local("example.com"));
    }

    /// Needs a browser: `DEBIL_TEST_BROWSER=/path/to/chrome cargo test -p debil-core -- --ignored`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn an_agent_can_use_a_page() {
        let dir = tempfile::tempdir().unwrap();
        let program = std::env::var_os("DEBIL_TEST_BROWSER").map(PathBuf::from);
        let hub = Hub::new(dir.path().into(), program);
        let form = "<title>T</title><input placeholder=Name><button onclick=\"document.title=document.querySelector('input').value\">Go</button>";
        let tall = "<body style='margin:0'><div style='height:2000px;background:red'></div><div style='height:2000px;background:blue'></div>";
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0; 4096];
                let size = stream.read(&mut request).await.unwrap_or(0);
                let path = String::from_utf8_lossy(&request[..size]);
                let body = match path.split(' ').nth(1) {
                    Some("/form") => form,
                    Some("/tall") => tall,
                    Some("/link") => "<a href='/form' target=_blank>open</a>",
                    _ => "hi",
                };
                let answer = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        let act = async |args: Value| {
            let args = hub.settle_on("s", args);
            hub.act("s", &args, &hub.site("s", &args)).await.unwrap()
        };
        act(json!({ "action": "open", "url": format!("{site}/form") })).await;
        let (text, _) = act(json!({ "action": "read" })).await;
        assert!(text.contains("[0] input:text Name"), "{text}");
        assert!(text.contains("[1] button:submit Go"), "{text}");
        act(json!({ "action": "type", "element": 0, "text": "hello" })).await;
        let (text, _) = act(json!({ "action": "click", "element": 1 })).await;
        assert!(text.contains("hello"), "{text}");
        let (_, picture) = act(json!({ "action": "screenshot" })).await;
        assert!(picture.unwrap().starts_with("data:image/png;base64,iVBOR"));
        let id = hub.tabs("s")[0].id.clone();
        let element = hub.element_at(&id, 20., 20.).await.unwrap().unwrap();
        assert!(element.html.starts_with("<input"), "{element:?}");
        assert!(hub.tab(&id).unwrap().frames > 0);
        assert!(hub.tabs("other").is_empty());
        for bad in [
            "javascript://localhost/%0aalert(1)",
            "file:///etc/hosts",
            "data:text/html,x",
        ] {
            assert!(hub.navigate(&id, bad).await.is_err(), "{bad}");
        }
        hub.navigate(&id, &format!("{site}/tall")).await.unwrap();
        hub.settle(&id).await;
        let red = hub.picture(&id, Some([0., 0., 20., 20.])).await.unwrap();
        hub.evaluate(&id, "scrollTo(0, 2500)").await.unwrap();
        let blue = hub.picture(&id, Some([0., 0., 20., 20.])).await.unwrap();
        assert_ne!(red, blue, "the part that is visible now");
        hub.navigate(&id, &format!("{site}/link")).await.unwrap();
        hub.settle(&id).await;
        act(json!({ "action": "read" })).await;
        act(json!({ "action": "click", "element": 0 })).await;
        let tabs = hub.tabs("s");
        assert_eq!(tabs.len(), 2, "a page the link opened");
        assert!(tabs[1].url.ends_with("/form"), "{}", tabs[1].url);
        assert_eq!(hub.visited(&id).await.unwrap().last().unwrap().0, 0);
        hub.close(&tabs[1].id).await.unwrap();
        // Cookies need a real site.
        hub.navigate(&id, &site).await.unwrap();
        hub.settle(&id).await;
        let script =
            "console.warn('careful', {a: 1, b: 'x'}, [1, 2]); (await fetch('/more')).status";
        hub.console(&id, script).await.unwrap();
        hub.console(&id, "nothing.here").await.unwrap();
        let (text, _) = act(json!({ "action": "console" })).await;
        assert!(
            text.contains("Warning careful {a: 1, b: \"x\"} [1, 2]"),
            "{text}"
        );
        assert!(text.contains("Info 200"), "{text}");
        assert!(text.contains("Error ReferenceError"), "{text}");
        let (text, _) = act(json!({ "action": "network" })).await;
        assert!(
            text.starts_with(&format!("200 GET {site}/ Document")),
            "{text}"
        );
        assert!(text.contains("/more Fetch"), "{text}");
        hub.navigate(&id, &format!("{site}/form")).await.unwrap();
        hub.settle(&id).await;
        let ask = "document.title = prompt('Your name?', 'x')";
        let (text, _) = act(json!({ "action": "run", "script": ask })).await;
        assert!(text.contains("Your name?"), "{text}");
        let (text, _) = act(json!({ "action": "dialog", "accept": true, "text": "Ann" })).await;
        assert!(text.contains("Ann"), "{text}");
        let (text, _) = act(json!({ "action": "run", "script": "1 + 1" })).await;
        assert_eq!(text, "2");
        let press = "onkeydown = e => { document.title = e.key + e.code + e.ctrlKey }";
        act(json!({ "action": "run", "script": press })).await;
        let (text, _) = act(json!({ "action": "press", "key": "Control+B" })).await;
        assert!(text.contains("bKeyBtrue"), "{text}");
        assert_eq!(
            hub.elements_in(&id, [0., 0., 900., 700.])
                .await
                .unwrap()
                .len(),
            2
        );
        assert!(hub.print(&id).await.unwrap().starts_with(b"%PDF"));
        let cookies = async |id: &str| {
            let all = hub.call(id, "Network.getAllCookies", json!({})).await;
            all.unwrap()["cookies"].as_array().unwrap().len()
        };
        let cookie = json!({ "name": "a", "value": "b", "url": site });
        hub.call(&id, "Network.setCookie", cookie).await.unwrap();
        assert_eq!(cookies(&id).await, 1);
        assert!(!hub.recent().is_empty());
        hub.clear_data().await.unwrap();
        let id = hub.tabs("s")[0].id.clone();
        assert_eq!(cookies(&id).await, 0);
        hub.close_session("s").await;
        assert!(hub.tabs("s").is_empty());
    }

    /// Needs a browser as well, see above.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn a_person_can_look_into_a_page_and_try_another_design() {
        let dir = tempfile::tempdir().unwrap();
        let program = std::env::var_os("DEBIL_TEST_BROWSER").map(PathBuf::from);
        let hub = Hub::new(dir.path().into(), program);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let body = "<title>T</title><body style='margin:0'><h1 id=top style='margin:0;color:red'>Hello</h1><div><b>a</b> b</div>";
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.read(&mut [0; 4096]).await;
                let answer = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        let id = hub.open("s", &site).await.unwrap();
        hub.settle(&id).await;

        let set = |name: &str, value: &str| Step::Set(name.into(), value.into());
        let draft = hub.design(&id, Step::At(10., 10.)).await.unwrap();
        let look = draft.look.unwrap();
        assert_eq!((look.selector.as_str(), look.text.as_deref()), ("#top", Some("Hello")));
        assert_eq!(look.style("color"), "rgb(255, 0, 0)");
        let draft = hub.design(&id, set("color", "blue")).await.unwrap();
        assert_eq!(draft.look.unwrap().style("color"), "rgb(0, 0, 255)");
        let bad = hub.design(&id, set("color", "nonsense")).await.unwrap_err();
        assert!(bad.to_string().contains("nonsense"), "{bad}");
        let draft = hub.design(&id, set("text", "Bye \"you\"")).await.unwrap();
        assert_eq!(draft.changes.len(), 2, "{draft:?}");
        assert_eq!(draft.changes[1].before, "Hello");
        let text = hub.evaluate(&id, "document.querySelector('h1').innerText").await;
        assert_eq!(text.unwrap(), "Bye \"you\"");
        // What was there before comes back.
        let draft = hub.design(&id, Step::Undo(0)).await.unwrap();
        assert_eq!(draft.look.unwrap().style("color"), "rgb(255, 0, 0)");
        let draft = hub.design(&id, set("text", "Hello")).await.unwrap();
        assert!(draft.changes.is_empty(), "{draft:?}");
        hub.design(&id, set("font-size", "50px")).await.unwrap();
        let draft = hub.design(&id, Step::UndoAll).await.unwrap();
        assert!(draft.changes.is_empty() && draft.look.unwrap().style("font-size") != "50px");
        let draft = hub.design(&id, Step::Out).await.unwrap();
        assert_eq!(draft.look.unwrap().selector, "html > body");
        assert!(hub.design(&id, set("text", "x")).await.is_err(), "it has elements");

        let tools = hub.open_tools(&id, Some((10., 10.)), true).await.unwrap();
        assert_eq!(hub.tab(&tools).unwrap().inspects.as_deref(), Some(id.as_str()));
        assert_eq!(hub.open_tools(&id, None, true).await.unwrap(), tools, "only once");
        // The page has its elements in there, behind several borders of components.
        let shown = "(() => { const all = n => (n.shadowRoot ? all(n.shadowRoot) : '') + [...n.childNodes].map(c => c.nodeType === 3 ? c.data : all(c)).join(''); return all(document.body) })()";
        let mut text = String::new();
        for _ in 0..50 {
            text = hub.evaluate(&tools, shown).await.unwrap().to_string();
            if text.contains("Hello") && text.contains("h1#top") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert!(text.contains("Hello") && text.contains("h1#top"), "{text}");
        assert!(hub.evaluate(&tools, "matchMedia('(prefers-color-scheme: dark)').matches").await.unwrap() == true);
        // An agent has no use of them.
        let (list, _) = hub.act("s", &json!({ "action": "list" }), "").await.unwrap();
        assert_eq!(list.lines().count(), 1, "{list}");
        let sneaky = json!({ "action": "read", "tab": tools });
        assert!(hub.act("s", &sneaky, &hub.site("s", &sneaky)).await.is_err());
        // Both go together, but the page does not go with its tools.
        hub.close(&tools).await.unwrap();
        assert_eq!(hub.tabs("s").len(), 1);
        hub.open_tools(&id, None, false).await.unwrap();
        hub.close(&id).await.unwrap();
        assert!(hub.tabs("s").is_empty() && hub.state().tools.is_empty());
    }
}
