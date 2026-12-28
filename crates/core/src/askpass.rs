//! Questions that ssh asks while it connects, such as for a password or whether a new server is
//! the right one. ssh starts a program for them. That is the app again, which passes the question
//! on to the window that is open.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

const SOCKET: &str = "DEBIL_ASKPASS";
const SERVER: &str = "DEBIL_ASKPASS_SERVER";

/// Dropping `answer` without an answer means that the person does not want to go on.
pub struct Question {
    pub server: String,
    pub text: String,
    /// The same ssh has asked this before, so the last answer was refused.
    pub again: bool,
    pub answer: mpsc::Sender<String>,
}

impl Question {
    /// ssh wants to hear `yes` or `no`, and what it shows is no secret.
    pub fn is_choice(&self) -> bool {
        self.text.contains("(yes/no")
    }

    /// What there is to know, without how to answer in a terminal.
    pub fn shown(&self) -> String {
        let lines = self.text.trim().lines();
        let lines: Vec<_> = lines.filter(|line| !line.contains("(yes/no")).collect();
        lines
            .join("\n")
            .replace(" (<no hostip for proxy command>)", "")
    }
}

#[derive(Serialize, Deserialize)]
struct Asked {
    server: String,
    text: String,
    /// The process of the ssh that asks.
    #[serde(default)]
    ssh: u32,
}

struct Listening {
    program: PathBuf,
    socket: PathBuf,
}

static LISTENING: OnceLock<Listening> = OnceLock::new();
static OPEN: AtomicUsize = AtomicUsize::new(0);

/// Whether a person is being asked right now, who may take their time.
pub(crate) fn is_asking() -> bool {
    OPEN.load(Ordering::SeqCst) > 0
}

/// Lets ssh ask instead of giving up. False if nobody listens.
pub(crate) fn prepare(command: &mut Command, server: &str) -> bool {
    let Some(listening) = LISTENING.get() else {
        return false;
    };
    command
        .env("SSH_ASKPASS", &listening.program)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env(SOCKET, &listening.socket)
        .env(SERVER, server);
    true
}

/// Answers questions from now on. `program` has to call `answer` when it starts.
#[cfg(unix)]
pub fn listen(program: PathBuf, ask: impl Fn(Question) + Send + Sync + 'static) -> Result<()> {
    use anyhow::Context as _;
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::os::unix::net::UnixListener;
    let dir = crate::host::control_dir().context("There is no private folder for it")?;
    let socket = dir.join(format!("ask-{}", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    let _ = LISTENING.set(Listening { program, socket });
    let ask = std::sync::Arc::new(ask);
    let before = std::sync::Arc::new(std::sync::Mutex::new(None));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (ask, before) = (ask.clone(), before.clone());
            std::thread::spawn(move || {
                let mut line = String::new();
                let _ = BufReader::new(&stream).read_line(&mut line);
                let Ok(asked) = serde_json::from_str::<Asked>(&line) else {
                    return;
                };
                let (answer, answered) = mpsc::channel();
                let Asked { server, text, ssh } = asked;
                let this = Some((ssh, text.clone()));
                let mut last = before.lock().unwrap_or_else(|e| e.into_inner());
                let again = std::mem::replace(&mut *last, this.clone()) == this;
                drop(last);
                OPEN.fetch_add(1, Ordering::SeqCst);
                ask(Question {
                    server,
                    text,
                    again,
                    answer,
                });
                let answer = answered.recv();
                OPEN.fetch_sub(1, Ordering::SeqCst);
                if let Ok(answer) = answer {
                    let _ = (&stream).write_all(answer.as_bytes());
                }
            });
        }
    });
    Ok(())
}

#[cfg(not(unix))]
pub fn listen(_: PathBuf, _: impl Fn(Question) + Send + Sync + 'static) -> Result<()> {
    anyhow::bail!("ssh cannot ask anything on this system")
}

/// What to do when this program was started by ssh for a question. `None` if it was not.
#[cfg(unix)]
pub fn answer() -> Option<Result<()>> {
    use std::io::{Read as _, Write as _};
    let socket = std::env::var_os(SOCKET)?;
    let ask = || {
        let asked = Asked {
            server: std::env::var(SERVER).unwrap_or_default(),
            text: std::env::args().nth(1).unwrap_or_default(),
            ssh: std::os::unix::process::parent_id(),
        };
        let mut stream = std::os::unix::net::UnixStream::connect(socket)?;
        writeln!(stream, "{}", serde_json::to_string(&asked)?)?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer)?;
        anyhow::ensure!(!answer.is_empty(), "Nobody answered");
        println!("{answer}");
        Ok(())
    };
    Some(ask())
}

#[cfg(not(unix))]
pub fn answer() -> Option<Result<()>> {
    None
}
