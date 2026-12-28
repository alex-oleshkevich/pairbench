//! Language servers: programs that know a language and tell the editor about errors,
//! completions and definitions. What is not installed can be fetched, see [`crate::programs`].
//!
//! Positions are given and returned as line and characters of that line, whatever the
//! server counts in.

use crate::host::{self, Host};
use crate::programs;
use crate::process::{GroupGuard, Launch, command};
use crate::runtime::Runtime;
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt as _, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _,
    BufReader,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

const LARGEST: usize = 256_000_000;
const GOODBYE: Duration = Duration::from_millis(1500);
/// How long a server may take to say what it can do. It reads the project later.
const START: Duration = Duration::from_secs(60);
/// After the last key before a server is asked for problems, if it has to be asked.
const PAUSE: Duration = Duration::from_millis(300);

/// A language with the programs that know it, best first.
#[derive(Debug)]
pub struct Kind {
    pub name: &'static str,
    programs: &'static [&'static [&'static str]],
    /// One of them that debil can fetch, as in [`crate::programs`], with what it is started with.
    pub own: Option<(&'static str, &'static [&'static str])>,
    /// Ending of a file and what the protocol calls its language.
    endings: &'static [(&'static str, &'static str)],
}

const KINDS: &[Kind] = &[
    Kind {
        name: "Rust",
        own: Some(("rust-analyzer", &[])),
        programs: &[&["rust-analyzer"]],
        endings: &[("rs", "rust")],
    },
    Kind {
        name: "Python",
        own: Some(("basedpyright", &["--stdio"])),
        programs: &[
            &["basedpyright-langserver", "--stdio"],
            &["pyright-langserver", "--stdio"],
            &["pylsp"],
        ],
        endings: &[("py", "python"), ("pyi", "python")],
    },
    Kind {
        name: "TypeScript",
        own: Some(("typescript", &["--lsp", "--stdio"])),
        // The compiler is a server itself since version 7. The others need an older one.
        programs: &[
            &["tsc", "--lsp", "--stdio"],
            &["typescript-language-server", "--stdio"],
            &["vtsls", "--stdio"],
        ],
        endings: &[
            ("ts", "typescript"),
            ("mts", "typescript"),
            ("cts", "typescript"),
            ("tsx", "typescriptreact"),
            ("js", "javascript"),
            ("mjs", "javascript"),
            ("cjs", "javascript"),
            ("jsx", "javascriptreact"),
        ],
    },
    Kind {
        name: "Go",
        own: None,
        programs: &[&["gopls"]],
        endings: &[("go", "go")],
    },
    Kind {
        name: "C and C++",
        own: Some(("clangd", &[])),
        programs: &[&["clangd"]],
        endings: &[
            ("c", "c"),
            ("h", "c"),
            ("cc", "cpp"),
            ("cpp", "cpp"),
            ("cxx", "cpp"),
            ("hh", "cpp"),
            ("hpp", "cpp"),
        ],
    },
    Kind {
        name: "C#",
        own: None,
        programs: &[
            &["csharp-ls"],
            &["OmniSharp", "-lsp"],
            &["omnisharp", "-lsp"],
        ],
        endings: &[("cs", "csharp"), ("csx", "csharp")],
    },
];

impl Kind {
    pub fn of(path: &Path) -> Option<&'static Kind> {
        KINDS.iter().find(|kind| kind.language(path).is_some())
    }

    fn language(&self, path: &Path) -> Option<&'static str> {
        let ending = path.extension()?.to_str()?;
        let found = self.endings.iter().find(|(e, _)| *e == ending);
        found.map(|(_, language)| *language)
    }

    /// The programs that would do, for someone who has none of them.
    pub fn wanted(&self) -> String {
        let mut names: Vec<_> = self.programs.iter().map(|p| p[0]).collect();
        names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        names.join(" or ")
    }

    /// What starts one of the programs that is installed, the first `skip` left aside. Tools
    /// a project brings go first. `None` if there is none.
    fn launch(&self, root: &Path, skip: usize) -> Option<(Launch, usize)> {
        let count = self.programs.len();
        if skip > count {
            return None;
        }
        let own = self.own.and_then(|(id, args)| {
            let mut words = programs::start(root, id)?;
            words.extend(args.iter().map(|arg| arg.to_string()));
            Some(words)
        });
        let words = |of: &&[&str]| of.iter().map(|word| word.to_string()).collect();
        let choices: Vec<Vec<String>> = self.programs.iter().map(words).chain(own).collect();
        let choices = choices.get(skip..).filter(|choices| !choices.is_empty())?;
        if let Some((program, args)) = host::program(root, TOOLS, choices) {
            let cwd = "/".into();
            let launch = Launch {
                program,
                args,
                cwd,
                ..Default::default()
            };
            return Some((launch, skip + 1));
        }
        let mut found = choices.iter().enumerate().filter_map(|(at, words)| {
            let own = root.join(TOOLS).join(&words[0]);
            let program = match own.is_file() {
                true => own,
                false => crate::config::find_program(&words[0])?,
            };
            let launch = Launch {
                program: program.to_string_lossy().into_owned(),
                args: words[1..].to_vec(),
                cwd: root.into(),
                ..Default::default()
            };
            Some((launch, skip + at + 1))
        });
        found.next()
    }
}

/// Where npm puts the programs of a project.
const TOOLS: &str = "node_modules/.bin";

/// What a server tells on its own.
#[derive(Debug, PartialEq)]
pub enum Notice {
    /// None of the programs for this language is installed.
    Missing,
    /// It answers now. Its capabilities.
    Ready(Value),
    /// What it is doing at the moment, like reading the project.
    Busy(Option<String>),
    /// It runs, but something keeps it from helping, like a project it cannot read. What it
    /// says, or nothing once all is well again.
    Unwell(Option<String>),
    /// All problems of a file, as the protocol writes them.
    Problems(PathBuf, Value),
    /// A change to files that a command asked for, as a workspace edit. The first value is for
    /// the answer, see [`Server::applied`].
    Apply(Value, Value),
    Ended(String),
}

enum Out {
    Ask(&'static str, Value, oneshot::Sender<Result<Value, String>>),
    Text(PathBuf, String),
    Saved(PathBuf),
    Close(PathBuf),
    Touched(Vec<(PathBuf, u8)>),
    Applied(Value, Result<(), String>),
}

/// A running server. Dropping it ends the program.
#[derive(Clone)]
pub struct Server {
    out: UnboundedSender<Out>,
}

impl Server {
    pub fn ask(
        &self,
        method: &'static str,
        params: Value,
    ) -> oneshot::Receiver<Result<Value, String>> {
        let (reply, answer) = oneshot::channel();
        let _ = self.out.send(Out::Ask(method, params, reply));
        answer
    }

    /// What is in the editor. Cheap if nothing changed.
    pub fn text(&self, path: &Path, text: String) {
        let _ = self.out.send(Out::Text(path.into(), text));
    }

    pub fn saved(&self, path: &Path) {
        let _ = self.out.send(Out::Saved(path.into()));
    }

    pub fn close(&self, path: &Path) {
        let _ = self.out.send(Out::Close(path.into()));
    }

    /// Files that someone else wrote: 1 for a new one, 2 for a changed one, 3 for a deleted one.
    pub fn touched(&self, files: Vec<(PathBuf, u8)>) {
        let _ = self.out.send(Out::Touched(files));
    }

    /// Tells whether a change it asked for was made.
    pub fn applied(&self, id: Value, result: Result<(), String>) {
        let _ = self.out.send(Out::Applied(id, result));
    }
}

/// Starts the server of a language in a folder, on the computer the folder is on.
pub fn start(
    runtime: &Runtime,
    kind: &'static Kind,
    root: &Path,
) -> (Server, UnboundedReceiver<Notice>) {
    let (out, outs) = unbounded_channel();
    let (notices, heard) = unbounded_channel();
    let root = root.to_owned();
    runtime.keep(move |stopped| async move {
        let end = match serve(kind, &root, outs, &notices, stopped).await {
            Ok(notice) => notice,
            Err(error) => Notice::Ended(format!("{error:#}")),
        };
        let _ = notices.send(end);
    });
    (Server { out }, heard)
}

async fn serve(
    kind: &'static Kind,
    root: &Path,
    mut outs: UnboundedReceiver<Out>,
    notices: &UnboundedSender<Notice>,
    mut stopped: watch::Receiver<bool>,
) -> Result<Notice> {
    let mut last = Notice::Missing;
    let mut skip = 0;
    loop {
        // It may have to ask another computer.
        let place = root.to_owned();
        let found = tokio::task::spawn_blocking(move || kind.launch(&place, skip)).await?;
        let Some((launch, next)) = found else { break };
        let work = attempt(kind, root, &launch, &mut outs, notices);
        let (notice, was_ready) = tokio::select! {
            result = work => result?,
            _ = stopped.wait_for(|stop| *stop) => break,
        };
        if notice == Notice::Missing {
            break;
        }
        last = notice;
        // A program can be there and not work, like an older or newer version of it.
        if was_ready || notices.is_closed() {
            break;
        }
        skip = next;
    }
    Ok(last)
}

/// Runs a server until it ends. Tells how, and whether it ever was ready.
async fn attempt(
    kind: &'static Kind,
    root: &Path,
    launch: &Launch,
    outs: &mut UnboundedReceiver<Out>,
    notices: &UnboundedSender<Notice>,
) -> Result<(Notice, bool)> {
    let mut child = command(launch)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let _guard = GroupGuard(child.id());
    let (Some(input), Some(output), Some(errors)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        bail!("no pipes");
    };
    let said = Arc::new(Mutex::new(String::new()));
    let tail = said.clone();
    let listener = tokio::task::spawn_local(async move {
        let mut lines = BufReader::new(errors).split(b'\n');
        while let Ok(Some(line)) = lines.next_segment().await {
            let line = crate::process::strip_ansi(String::from_utf8_lossy(&line).trim());
            log::debug!("{}: {line}", kind.name);
            if !line.is_empty() {
                *tail.lock().unwrap() = line;
            }
        }
    });
    let mut talk = Talk::new(kind, root, outs, notices);
    let result = talk.run(BufReader::new(output), input).await;
    let ready = talk.ready;
    let status = tokio::time::timeout(GOODBYE, child.wait()).await;
    let _ = tokio::time::timeout(Duration::from_millis(200), listener).await;
    let code = status.ok().and_then(Result::ok).and_then(|s| s.code());
    if code == Some(127) && host::of(root).is_some() {
        return Ok((Notice::Missing, ready));
    }
    let last = said.lock().unwrap().clone();
    let why = match result {
        Err(error) => format!("{error:#}"),
        Ok(()) if last.is_empty() => "It stopped".into(),
        Ok(()) => last,
    };
    Ok((Notice::Ended(why), ready))
}

type Text = Arc<str>;

struct Pending {
    to: To,
    /// The file it was about, to find out what positions in the answer mean.
    text: Option<Text>,
}

/// Who wanted to know something.
enum To {
    Caller(oneshot::Sender<Result<Value, String>>),
    /// The problems of this version of a file.
    Problems(PathBuf, i64),
}

struct Talk<'a> {
    kind: &'static Kind,
    root: &'a Path,
    host: Option<Host>,
    outs: &'a mut UnboundedReceiver<Out>,
    notices: &'a UnboundedSender<Notice>,
    ready: bool,
    patience: Duration,
    /// It only tells problems when it is asked.
    asks: bool,
    /// When to ask next.
    check: Option<Instant>,
    open: HashMap<PathBuf, (i64, Text)>,
    pending: HashMap<u64, Pending>,
    next_id: u64,
    /// It counts in UTF-16, not in characters.
    utf16: bool,
    /// Tokens and titles of work it does.
    work: Vec<(Value, String)>,
}

impl<'a> Talk<'a> {
    fn new(
        kind: &'static Kind,
        root: &'a Path,
        outs: &'a mut UnboundedReceiver<Out>,
        notices: &'a UnboundedSender<Notice>,
    ) -> Self {
        Self {
            kind,
            root,
            host: host::of(root),
            outs,
            notices,
            ready: false,
            patience: START,
            asks: false,
            check: None,
            open: HashMap::new(),
            pending: HashMap::new(),
            next_id: 1,
            utf16: true,
            work: vec![],
        }
    }

    /// Until the server ends or nobody needs it any more.
    async fn run(
        &mut self,
        output: impl AsyncBufRead + Unpin + 'static,
        mut input: impl AsyncWrite + Unpin + 'static,
    ) -> Result<()> {
        // Written by a task of its own, so that a server that is busy writing is still read.
        let (frames, mut queue) = unbounded_channel::<Value>();
        let writer = tokio::task::spawn_local(async move {
            while let Some(frame) = queue.recv().await {
                let body = frame.to_string();
                let head = format!("Content-Length: {}\r\n\r\n", body.len());
                if input.write_all(head.as_bytes()).await.is_err()
                    || input.write_all(body.as_bytes()).await.is_err()
                    || input.flush().await.is_err()
                {
                    break;
                }
            }
        });
        let (heard, mut incoming) = unbounded_channel::<Value>();
        tokio::task::spawn_local(async move {
            let mut output = output;
            while let Ok(Some(frame)) = read_frame(&mut output).await {
                if heard.send(frame).is_err() {
                    break;
                }
            }
        });

        let _ = frames.send(json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": self.hello(),
        }));
        let notices = self.notices;
        let late = Instant::now() + self.patience;
        loop {
            tokio::select! {
                frame = incoming.recv() => {
                    let Some(frame) = frame else { return Ok(()) };
                    if !self.ready && frame["id"] == json!(0) && frame.get("method").is_none() {
                        if let Some(error) = frame.get("error") {
                            bail!("{}", message(error));
                        }
                        self.ready = true;
                        let mut can = frame["result"]["capabilities"].clone();
                        self.utf16 = can["positionEncoding"] != json!("utf-32");
                        // We did not say that we ask, so it cannot do anything else.
                        self.asks = !can["diagnosticProvider"].is_null();
                        let _ = frames.send(note("initialized", json!({})));
                        let _ = self.notices.send(Notice::Ready(can.take()));
                        continue;
                    }
                    if let Some(answer) = self.heard(frame) {
                        let _ = frames.send(answer);
                    }
                }
                () = tokio::time::sleep_until(late), if !self.ready => {
                    bail!("It did not answer within {} seconds", self.patience.as_secs());
                }
                // Given up before it was ready.
                () = notices.closed() => break,
                () = tokio::time::sleep_until(self.check.unwrap_or_else(Instant::now)),
                    if self.check.is_some() =>
                {
                    self.check = None;
                    for frame in self.ask_for_problems() {
                        let _ = frames.send(frame);
                    }
                }
                out = self.outs.recv(), if self.ready => {
                    let Some(out) = out else { break };
                    if self.asks && !matches!(out, Out::Ask(..)) {
                        self.check = Some(Instant::now() + PAUSE);
                    }
                    for frame in self.out(out) {
                        let _ = frames.send(frame);
                    }
                }
            }
        }
        let _ = frames.send(json!({"jsonrpc": "2.0", "id": self.next_id, "method": "shutdown"}));
        let _ = frames.send(note("exit", Value::Null));
        drop(frames);
        let _ = tokio::time::timeout(GOODBYE, writer).await;
        Ok(())
    }

    fn hello(&self) -> Value {
        let markup = json!(["markdown", "plaintext"]);
        json!({
            // Of another computer it would be the wrong process to watch.
            "processId": self.host.is_none().then(std::process::id),
            "clientInfo": { "name": "debil" },
            "rootUri": uri(self.root),
            "workspaceFolders": [self.folder()],
            "capabilities": {
                "general": { "positionEncodings": ["utf-32", "utf-16"] },
                "window": { "workDoneProgress": true },
                // Of rust-analyzer, which tells only there that it cannot read the project.
                "experimental": { "serverStatusNotification": true },
                "workspace": {
                    "applyEdit": true,
                    "configuration": true,
                    "workspaceFolders": true,
                    "workspaceEdit": { "documentChanges": true },
                },
                "textDocument": {
                    "synchronization": { "didSave": true },
                    "completion": {
                        "contextSupport": true,
                        "completionItem": {
                            "snippetSupport": false,
                            "documentationFormat": markup,
                            "labelDetailsSupport": true,
                            // Servers leave out names that still have to be imported otherwise.
                            "resolveSupport": { "properties": ["additionalTextEdits"] },
                        },
                    },
                    "hover": { "contentFormat": markup },
                    "definition": { "linkSupport": true },
                    "references": {},
                    "rename": {},
                    "formatting": {},
                    "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                    "codeAction": {
                        "dataSupport": true,
                        "resolveSupport": { "properties": ["edit"] },
                        "codeActionLiteralSupport": { "codeActionKind": { "valueSet": [
                            "quickfix", "refactor", "refactor.extract", "refactor.inline",
                            "refactor.rewrite", "source", "source.organizeImports",
                        ] } },
                    },
                    "publishDiagnostics": { "versionSupport": true },
                },
            },
        })
    }

    fn folder(&self) -> Value {
        let name = self.root.file_name().unwrap_or_default();
        json!({ "uri": uri(self.root), "name": name.to_string_lossy() })
    }

    fn out(&mut self, out: Out) -> Vec<Value> {
        match out {
            Out::Ask(method, mut params, reply) => {
                let mut frames = Vec::new();
                // Nobody waits for these any more, like completions for an older text.
                let dropped: Vec<u64> = self
                    .pending
                    .iter()
                    .filter(|(_, p)| matches!(&p.to, To::Caller(reply) if reply.is_closed()))
                    .map(|(id, _)| *id)
                    .collect();
                for id in dropped {
                    self.pending.remove(&id);
                    frames.push(note("$/cancelRequest", json!({ "id": id })));
                }
                let id = self.next_id;
                self.next_id += 1;
                let about = params["textDocument"]["uri"].as_str();
                let text = about.and_then(|uri| self.text_of(uri));
                if self.utf16 {
                    convert(&mut params, text.as_ref(), Count::Utf16, &|uri| {
                        self.text_of(uri)
                    });
                }
                let to = To::Caller(reply);
                self.pending.insert(id, Pending { to, text });
                frames.push(json!({
                    "jsonrpc": "2.0", "id": id, "method": method, "params": params,
                }));
                frames
            }
            Out::Text(path, text) => {
                let text = Text::from(text);
                let Some((version, known)) = self.open.get_mut(&path) else {
                    let document = json!({
                        "uri": uri(&path),
                        "languageId": self.kind.language(&path).unwrap_or_default(),
                        "version": 1,
                        "text": *text,
                    });
                    self.open.insert(path, (1, text));
                    return vec![note(
                        "textDocument/didOpen",
                        json!({ "textDocument": document }),
                    )];
                };
                if *known == text {
                    return vec![];
                }
                *version += 1;
                *known = text.clone();
                vec![note(
                    "textDocument/didChange",
                    json!({
                        "textDocument": { "uri": uri(&path), "version": *version },
                        "contentChanges": [{ "text": *text }],
                    }),
                )]
            }
            Out::Saved(path) => vec![note(
                "textDocument/didSave",
                json!({ "textDocument": { "uri": uri(&path) } }),
            )],
            Out::Close(path) => {
                if self.open.remove(&path).is_none() {
                    return vec![];
                }
                vec![note(
                    "textDocument/didClose",
                    json!({ "textDocument": { "uri": uri(&path) } }),
                )]
            }
            Out::Touched(files) => {
                let changes = files
                    .iter()
                    .map(|(path, kind)| json!({ "uri": uri(path), "type": kind }));
                let changes: Vec<_> = changes.collect();
                vec![note(
                    "workspace/didChangeWatchedFiles",
                    json!({ "changes": changes }),
                )]
            }
            Out::Applied(id, result) => {
                let result = match result {
                    Ok(()) => json!({ "applied": true }),
                    Err(why) => json!({ "applied": false, "failureReason": why }),
                };
                vec![json!({ "jsonrpc": "2.0", "id": id, "result": result })]
            }
        }
    }

    /// A change in one file may be a problem for another, so all of them.
    fn ask_for_problems(&mut self) -> Vec<Value> {
        let open: Vec<_> = self.open.iter().collect();
        let mut frames = Vec::new();
        for (path, (version, text)) in open {
            let to = To::Problems(path.clone(), *version);
            let text = Some(text.clone());
            self.pending.insert(self.next_id, Pending { to, text });
            frames.push(json!({
                "jsonrpc": "2.0", "id": self.next_id, "method": "textDocument/diagnostic",
                "params": { "textDocument": { "uri": uri(path) } },
            }));
            self.next_id += 1;
        }
        frames
    }

    fn text_of(&self, uri: &str) -> Option<Text> {
        let path = path_of(uri, self.host.as_ref())?;
        self.open.get(&path).map(|(_, text)| text.clone())
    }

    /// Something from the server. Returns what to answer.
    fn heard(&mut self, mut frame: Value) -> Option<Value> {
        let Some(method) = frame["method"].as_str().map(str::to_owned) else {
            let pending = self.pending.remove(&frame["id"].as_u64()?)?;
            let result = match frame.get("error") {
                Some(error) => Err(message(error)),
                None => Ok(frame["result"].take()),
            };
            self.answer(pending, result);
            return None;
        };
        let mut params = frame["params"].take();
        let mut result = Value::Null;
        match method.as_str() {
            "textDocument/publishDiagnostics" => {
                let uri = params["uri"].as_str().unwrap_or_default().to_owned();
                let path = path_of(&uri, self.host.as_ref())?;
                let open = self.open.get(&path);
                // About a text that was changed since. The next ones are on their way.
                let old = params["version"].as_i64();
                if old.zip(open).is_some_and(|(old, (now, _))| old < *now) {
                    return None;
                }
                if self.utf16 {
                    let text = open.map(|(_, text)| text.clone());
                    convert(&mut params, text.as_ref(), Count::Characters, &|_| {
                        text.clone()
                    });
                }
                let _ = self
                    .notices
                    .send(Notice::Problems(path, params["diagnostics"].take()));
            }
            "$/progress" => {
                let (token, value) = (&params["token"], &params["value"]);
                let known = self.work.iter().position(|(t, _)| t == token);
                match (value["kind"].as_str(), known) {
                    (Some("begin"), _) => {
                        let title = value["title"].as_str().unwrap_or("Working");
                        self.work.push((token.clone(), title.to_owned()));
                    }
                    (Some("end"), Some(at)) => drop(self.work.remove(at)),
                    _ => return None,
                }
                let now = self.work.last().map(|(_, title)| title.clone());
                let _ = self.notices.send(Notice::Busy(now));
            }
            "workspace/configuration" => {
                let count = params["items"].as_array().map_or(0, Vec::len);
                result = json!(vec![Value::Null; count]);
            }
            "workspace/workspaceFolders" => result = json!([self.folder()]),
            "workspace/applyEdit" => {
                let mut edit = params["edit"].take();
                if self.utf16 {
                    convert(&mut edit, None, Count::Characters, &|uri| self.text_of(uri));
                }
                let id = frame["id"].take();
                let _ = self.notices.send(Notice::Apply(id, edit));
                return None;
            }
            "workspace/diagnostic/refresh" => self.check = Some(Instant::now()),
            "client/registerCapability"
            | "client/unregisterCapability"
            | "window/workDoneProgress/create"
            | "window/showMessageRequest" => {}
            "experimental/serverStatus" => {
                let well = params["health"] == json!("ok");
                let text = params["message"].as_str().unwrap_or("It is not well.");
                let why = (!well).then(|| text.trim().to_owned());
                let _ = self.notices.send(Notice::Unwell(why));
            }
            "window/logMessage" | "window/showMessage" => {
                log::debug!("{}: {}", self.kind.name, params["message"]);
                // 1 stands for an error, and this one is meant for the person.
                if method == "window/showMessage" && params["type"] == json!(1) {
                    let text = params["message"].as_str().unwrap_or_default();
                    let _ = self.notices.send(Notice::Unwell(Some(text.to_owned())));
                }
            }
            _ if frame.get("id").is_some() => {
                return Some(json!({
                    "jsonrpc": "2.0", "id": frame["id"],
                    "error": { "code": -32601, "message": "not supported" },
                }));
            }
            _ => {}
        }
        let id = frame.get("id")?;
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    fn answer(&self, pending: Pending, result: Result<Value, String>) {
        let Pending { to, text } = pending;
        let reply = match to {
            To::Caller(reply) => reply,
            To::Problems(path, version) => {
                let now = self.open.get(&path).map(|(version, _)| *version);
                let Ok(mut report) = result else { return };
                if now == Some(version) && report["kind"] == json!("full") {
                    if self.utf16 {
                        convert(&mut report, text.as_ref(), Count::Characters, &|_| None);
                    }
                    let items = report["items"].take();
                    let _ = self.notices.send(Notice::Problems(path, items));
                }
                return;
            }
        };
        let mut value = match result {
            Ok(value) if self.utf16 => value,
            other => return drop(reply.send(other)),
        };
        let mut texts: HashMap<String, Option<Text>> = HashMap::new();
        named(&value, &mut |uri| {
            texts.entry(uri.into()).or_insert_with(|| self.text_of(uri));
        });
        let host = self.host.clone();
        // Files that are not open have to be read, maybe from another computer.
        tokio::task::spawn_blocking(move || {
            for (uri, text) in texts.iter_mut().filter(|(_, text)| text.is_none()) {
                let read = path_of(uri, host.as_ref()).map(|path| host::read_to_string(&path));
                *text = read.and_then(Result::ok).map(Text::from);
            }
            convert(&mut value, text.as_ref(), Count::Characters, &|uri| {
                texts.get(uri).cloned().flatten()
            });
            let _ = reply.send(Ok(value));
        });
    }
}

fn note(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

fn message(error: &Value) -> String {
    error["message"].as_str().unwrap_or("it failed").to_owned()
}

/// The next message. Anything else a shell or the program prints is skipped.
async fn read_frame(output: &mut (impl AsyncBufRead + Unpin)) -> Result<Option<Value>> {
    let mut size = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        if output.read_until(b'\n', &mut line).await? == 0 {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim();
        // A program may print something without ending the line.
        if let Some(at) = text.to_ascii_lowercase().find("content-length:") {
            size = text[at + "content-length:".len()..].trim().parse().ok();
        } else if let (true, Some(size)) = (text.is_empty(), size) {
            ensure!(size <= LARGEST, "a message of {size} bytes");
            let mut body = vec![0; size];
            output.read_exact(&mut body).await?;
            return Ok(Some(serde_json::from_slice(&body)?));
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Count {
    Characters,
    Utf16,
}

/// Every file a message has positions in.
fn named(value: &Value, found: &mut impl FnMut(&str)) {
    match value {
        Value::Array(all) => all.iter().for_each(|v| named(v, found)),
        Value::Object(map) => {
            for key in ["uri", "targetUri"] {
                if let Some(uri) = map.get(key).and_then(Value::as_str) {
                    found(uri);
                }
            }
            if let Some(Value::Object(changes)) = map.get("changes") {
                changes.keys().for_each(|uri| found(uri));
            }
            map.values().for_each(|v| named(v, found));
        }
        _ => {}
    }
}

/// Counts the columns of all positions another way. `text` is the file they are in, unless
/// the message itself names another one.
fn convert(value: &mut Value, text: Option<&Text>, to: Count, find: &dyn Fn(&str) -> Option<Text>) {
    match value {
        Value::Array(all) => {
            for item in all {
                convert(item, text, to, find);
            }
        }
        Value::Object(map) => {
            if let (Some(line), Some(column)) = (
                map.get("line").and_then(Value::as_u64),
                map.get("character").and_then(Value::as_u64),
            ) {
                // Only what lies beyond U+FFFF counts differently.
                if let Some(text) = text.filter(|t| t.bytes().any(|b| b >= 0xF0)) {
                    let line = text.split('\n').nth(line as usize).unwrap_or_default();
                    map.insert("character".into(), json!(recount(line, column, to)));
                }
                return;
            }
            let uri = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_owned);
            let own = uri(map.get("targetUri"))
                .or(uri(map.get("uri")))
                .or(uri(map.get("textDocument").and_then(|d| d.get("uri"))));
            let own = match own {
                Some(uri) => find(&uri),
                None => text.cloned(),
            };
            for (key, item) in map.iter_mut() {
                match item {
                    Value::Object(changes) if key == "changes" => {
                        for (uri, edits) in changes {
                            convert(edits, find(uri).as_ref(), to, find);
                        }
                    }
                    _ if key == "originSelectionRange" => convert(item, text, to, find),
                    _ => convert(item, own.as_ref(), to, find),
                }
            }
        }
        _ => {}
    }
}

fn recount(line: &str, column: u64, to: Count) -> u64 {
    let (mut characters, mut units) = (0, 0);
    for c in line.chars() {
        let now = if to == Count::Utf16 {
            characters
        } else {
            units
        };
        if now >= column {
            break;
        }
        characters += 1;
        units += c.len_utf16() as u64;
    }
    if to == Count::Utf16 {
        units
    } else {
        characters
    }
}

/// How the protocol writes a path, on the computer it is on.
pub fn uri(path: &Path) -> String {
    let there = host::split(path).map(|(_, there)| there);
    let path = there.as_deref().unwrap_or(path).to_string_lossy();
    let mut uri = String::from("file://");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// The path of a file, as this program names files of that computer.
pub fn path_of(uri: &str, host: Option<&Host>) -> Option<PathBuf> {
    let bytes = uri.strip_prefix("file://")?.as_bytes();
    let mut path = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        path.push(code.unwrap_or(bytes[at]));
        at += if code.is_some() { 3 } else { 1 };
    }
    let path = String::from_utf8(path).ok()?;
    path.starts_with('/').then(|| match host {
        Some(host) => host.join(path),
        None => path.into(),
    })
}

/// The files a workspace edit changes, with the edits of each.
pub fn edits_by_file(edit: &Value, host: Option<&Host>) -> Result<Vec<(PathBuf, Vec<Value>)>> {
    let mut found: Vec<(PathBuf, Vec<Value>)> = Vec::new();
    let mut add = |uri: &str, edits: &Value| {
        let Some(path) = path_of(uri, host) else {
            bail!("{uri} is not a file");
        };
        let edits = edits.as_array().cloned().unwrap_or_default();
        match found.iter_mut().find(|(known, _)| *known == path) {
            Some((_, all)) => all.extend(edits),
            None => found.push((path, edits)),
        }
        Ok(())
    };
    if let Some(all) = edit["documentChanges"].as_array() {
        for change in all {
            ensure!(
                change.get("kind").is_none(),
                "it also wants to create, rename or delete files"
            );
            add(
                change["textDocument"]["uri"].as_str().unwrap_or_default(),
                &change["edits"],
            )?;
        }
    } else if let Some(all) = edit["changes"].as_object() {
        for (uri, edits) in all {
            add(uri, edits)?;
        }
    }
    Ok(found)
}

/// A text with edits made to it. Fails if they do not fit.
pub fn edited(text: &str, edits: &[Value]) -> Result<String> {
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
    let place = |position: &Value| {
        let line = position["line"].as_u64().unwrap_or(0) as usize;
        // The place after the last line is how "to the end" is written.
        let Some(&start) = starts.get(line) else {
            return text.len();
        };
        let line = text[start..].split('\n').next().unwrap_or_default();
        let column = position["character"].as_u64().unwrap_or(0) as usize;
        start
            + line
                .char_indices()
                .nth(column)
                .map_or(line.len(), |(at, _)| at)
    };
    let mut parts: Vec<_> = edits
        .iter()
        .map(|edit| {
            let range = &edit["range"];
            let new = edit["newText"].as_str().unwrap_or_default();
            (place(&range["start"]), place(&range["end"]), new)
        })
        .collect();
    // Several pieces of text at one place stay in their order.
    parts.sort_by_key(|(start, end, _)| (*start, *end));
    let (mut out, mut last) = (String::with_capacity(text.len()), 0);
    for (start, end, new) in parts {
        ensure!(start >= last && end >= start, "the edits overlap");
        out.push_str(&text[last..start]);
        out.push_str(new);
        last = end;
    }
    out.push_str(&text[last..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(line: u64, character: u64) -> Value {
        json!({ "line": line, "character": character })
    }

    #[test]
    fn paths_survive_as_addresses() {
        let path = Path::new("/home/me/a b/ü%[1].rs");
        let there = uri(path);
        assert_eq!(there, "file:///home/me/a%20b/%C3%BC%25%5B1%5D.rs");
        assert_eq!(path_of(&there, None).unwrap(), path);
        let host = Host::ssh("box").unwrap();
        let far = host.join("/srv/a.rs");
        assert_eq!(uri(&far), "file:///srv/a.rs");
        assert_eq!(path_of("file:///srv/a.rs", Some(&host)).unwrap(), far);
        assert!(path_of("untitled:1", None).is_none());
    }

    #[test]
    fn edits_go_where_they_belong() {
        let text = "let a = 1;\nlet ü = a;\n";
        let edit = |from: (u64, u64), to: (u64, u64), new: &str| {
            json!({ "range": { "start": position(from.0, from.1), "end": position(to.0, to.1) },
                    "newText": new })
        };
        let both = [edit((1, 8), (1, 9), "total"), edit((0, 4), (0, 5), "total")];
        let new = edited(text, &both).unwrap();
        assert_eq!(new, "let total = 1;\nlet ü = total;\n");
        let all = [edit((0, 0), (9, 0), "x")];
        assert_eq!(edited(text, &all).unwrap(), "x");
        let clash = [edit((0, 0), (0, 5), "x"), edit((0, 4), (0, 6), "y")];
        assert!(edited(text, &clash).is_err());
    }

    #[test]
    fn columns_are_counted_as_the_server_does() {
        let text = Text::from("a\n😀😀 b");
        let mut there = json!({ "position": position(1, 3) });
        convert(&mut there, Some(&text), Count::Utf16, &|_| None);
        assert_eq!(there["position"], position(1, 5));
        convert(&mut there, Some(&text), Count::Characters, &|_| None);
        assert_eq!(there["position"], position(1, 3));

        // A place in another file, and where the link starts in this one.
        let mut link = json!([{ "targetUri": "file:///b", "targetRange": { "start": position(0, 2) },
                                "originSelectionRange": { "start": position(1, 4) } }]);
        convert(&mut link, Some(&text), Count::Characters, &|uri| {
            (uri == "file:///b").then(|| Text::from("😀x"))
        });
        assert_eq!(link[0]["targetRange"]["start"], position(0, 1));
        assert_eq!(link[0]["originSelectionRange"]["start"], position(1, 2));

        let mut changes = json!({ "changes": { "file:///b": [{ "start": position(0, 2) }] } });
        convert(&mut changes, None, Count::Characters, &|_| {
            Some(Text::from("😀x"))
        });
        assert_eq!(changes["changes"]["file:///b"][0]["start"], position(0, 1));
    }

    #[test]
    fn a_server_is_greeted_and_told_about_files() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&runtime, async {
            let (ours, theirs) = tokio::io::duplex(1 << 16);
            let (read, write) = tokio::io::split(ours);
            let (out, mut outs) = unbounded_channel();
            let (notices, mut heard) = unbounded_channel();
            let server = Server { out };
            let file = Path::new("/work/a.py");
            // Before it is ready, and twice the same.
            server.text(file, "😀 = 1".into());
            server.text(file, "😀 = 1".into());
            server.text(file, "😀 = 2".into());
            let answer = server.ask(
                "textDocument/hover",
                json!({ "textDocument": { "uri": uri(file) }, "position": position(0, 2) }),
            );
            let task = tokio::task::spawn_local(async move {
                let kind = Kind::of(Path::new("a.py")).unwrap();
                let mut talk = Talk::new(kind, Path::new("/work"), &mut outs, &notices);
                talk.run(BufReader::new(read), write).await
            });

            let (read, mut write) = tokio::io::split(theirs);
            let mut read = BufReader::new(read);
            let mut say = async |value: Value| {
                let body = value.to_string();
                let frame = format!("Content-Length: {}\r\n\r\n{body}", body.len());
                write.write_all(frame.as_bytes()).await.unwrap();
            };
            let mut methods = Vec::new();
            loop {
                let frame = read_frame(&mut read).await.unwrap().unwrap();
                let method = frame["method"].as_str().unwrap().to_owned();
                methods.push(method.clone());
                match method.as_str() {
                    "initialize" => say(json!({ "id": 0, "result": { "capabilities": {} } })).await,
                    "textDocument/didChange" => {
                        // The older one is about a text that is gone.
                        for version in [1, 2] {
                            say(note(
                                "textDocument/publishDiagnostics",
                                json!({ "uri": uri(file), "version": version, "diagnostics": [
                                    { "range": { "start": position(0, 5) }, "message": version },
                                ] }),
                            ))
                            .await;
                        }
                    }
                    "textDocument/hover" => {
                        assert_eq!(frame["params"]["position"], position(0, 3));
                        let status = json!({ "health": "error", "message": "no cargo" });
                        say(note("experimental/serverStatus", status)).await;
                        say(json!({ "id": frame["id"], "result": { "contents": "int" } })).await;
                        break;
                    }
                    _ => {}
                }
            }
            assert_eq!(answer.await.unwrap().unwrap()["contents"], "int");
            assert_eq!(heard.recv().await, Some(Notice::Ready(json!({}))));
            let Some(Notice::Problems(path, items)) = heard.recv().await else {
                panic!("no problems");
            };
            assert_eq!((path.as_path(), items.as_array().unwrap().len()), (file, 1));
            assert_eq!(items[0]["message"], 2);
            assert_eq!(items[0]["range"]["start"], position(0, 4));
            let why = Some("no cargo".to_owned());
            assert_eq!(heard.recv().await, Some(Notice::Unwell(why)));

            drop(server);
            let last = read_frame(&mut read).await.unwrap().unwrap();
            assert_eq!(last["method"], "shutdown");
            task.await.unwrap().unwrap();
            assert_eq!(
                methods,
                [
                    "initialize",
                    "initialized",
                    "textDocument/didOpen",
                    "textDocument/didChange",
                    "textDocument/hover",
                ]
            );
        });
    }

    #[test]
    fn a_server_that_never_answers_is_given_up() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&runtime, async {
            let (ours, _theirs) = tokio::io::duplex(1 << 16);
            let (read, write) = tokio::io::split(ours);
            let (_out, mut outs) = unbounded_channel();
            let (notices, _heard) = unbounded_channel();
            let kind = Kind::of(Path::new("a.cs")).unwrap();
            let mut talk = Talk::new(kind, Path::new("/work"), &mut outs, &notices);
            talk.patience = Duration::from_millis(20);
            let end = talk.run(BufReader::new(read), write).await;
            assert!(end.unwrap_err().to_string().contains("did not answer"));
        });
    }

    #[test]
    fn a_server_learns_whether_its_change_was_made() {
        let (_out, mut outs) = unbounded_channel();
        let (notices, mut heard) = unbounded_channel();
        let kind = Kind::of(Path::new("a.py")).unwrap();
        let mut talk = Talk::new(kind, Path::new("/work"), &mut outs, &notices);
        let edit = json!({ "changes": {} });
        let ask = json!({ "id": "x", "method": "workspace/applyEdit", "params": { "edit": edit } });
        assert_eq!(talk.heard(ask), None, "nobody has decided yet");
        assert_eq!(heard.try_recv(), Ok(Notice::Apply(json!("x"), edit)));
        let answer = talk
            .out(Out::Applied(json!("x"), Err("no".into())))
            .remove(0);
        assert_eq!(answer["id"], "x");
        assert_eq!(
            answer["result"],
            json!({ "applied": false, "failureReason": "no" })
        );
        let answer = talk.out(Out::Applied(json!("x"), Ok(()))).remove(0);
        assert_eq!(answer["result"], json!({ "applied": true }));
    }

    #[test]
    fn noise_before_a_message_is_skipped() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let mut said = &b"Welcome!\n\nhi Content-Length: 2\r\nContent-Type: x\r\n\r\n{}"[..];
        let frame = runtime.block_on(read_frame(&mut said)).unwrap();
        assert_eq!(frame, Some(json!({})));
        assert_eq!(runtime.block_on(read_frame(&mut said)).unwrap(), None);
    }
}
