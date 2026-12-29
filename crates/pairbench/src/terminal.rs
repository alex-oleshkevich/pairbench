use crate::screen::{Act, View};
use anyhow::{Context as _, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use debil_core::process::strip_ansi;
use debil_core::tui::{Size, pty};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::io::Interest;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const KEPT: usize = 256 * 1024;
const LINES: usize = 100;
const PIECE: usize = 16 * 1024;
const MAX_OWED: usize = 256 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Term {
    Open {
        session: String,
        id: String,
        command: Option<String>,
        columns: u64,
        rows: u64,
    },
    Input(String),
    Size {
        columns: u64,
        rows: u64,
    },
    Taken(usize),
    Close,
    Leave,
    Act(Act),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shown {
    Again(String),
    More(String),
    Ended(Option<String>),
    View(View),
}

pub type Out = UnboundedSender<(u64, Shown)>;

#[derive(Default)]
struct Viewer {
    owed: usize,
    behind: bool,
}

struct Running {
    session: String,
    command: Option<String>,
    old: VecDeque<u8>,
    viewers: HashMap<u64, Viewer>,
    input: UnboundedSender<Vec<u8>>,
    pty: pty::Pty,
}

impl Running {
    fn again(&mut self, viewer: u64, out: &Out) {
        let viewed = Viewer {
            owed: self.old.len(),
            behind: false,
        };
        self.viewers.insert(viewer, viewed);
        let text = STANDARD.encode(self.old.make_contiguous());
        let _ = out.send((viewer, Shown::Again(text)));
    }
}

fn last_lines(shown: &[u8]) -> String {
    let text = String::from_utf8_lossy(shown);
    let line = |line: &str| {
        let line = line.trim_end_matches('\r').rsplit('\r').next();
        strip_ansi(line.unwrap_or_default()).trim_end().to_owned()
    };
    let lines: Vec<String> = text.trim_end().lines().map(line).collect();
    lines[lines.len().saturating_sub(LINES)..].join("\n")
}

#[derive(Default)]
struct State {
    running: BTreeMap<String, Running>,
    out: Option<Out>,
}

#[derive(Clone, Default)]
pub struct Terminals(Arc<Mutex<State>>);

impl Terminals {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().expect("nothing panics while it has this")
    }

    pub fn connected(&self) -> UnboundedReceiver<(u64, Shown)> {
        let (out, shown) = unbounded_channel();
        let mut state = self.state();
        state.running.values_mut().for_each(|t| t.viewers.clear());
        state.out = Some(out);
        shown
    }

    pub fn out(&self) -> Option<Out> {
        self.state().out.clone()
    }

    pub fn of(&self, session: &str) -> Value {
        let state = self.state();
        let own = state.running.iter().filter(|(_, t)| t.session == session);
        own.map(|(id, t)| json!({ "id": id, "command": t.command }))
            .collect()
    }

    /// The end of what every terminal of the session shows, as text.
    pub fn text(&self, session: &str) -> String {
        let state = self.state();
        let own = state.running.values().filter(|t| t.session == session);
        own.map(|t| {
            let (front, back) = t.old.as_slices();
            let name = t.command.as_deref().unwrap_or("shell");
            format!("--- {name}\n{}\n", last_lines(&[front, back].concat()))
        })
        .collect()
    }

    pub fn in_use(&self, session: &str) -> bool {
        self.state().running.values().any(|t| t.session == session)
    }

    pub fn close_all(&self, session: &str) {
        self.state().running.retain(|_, t| t.session != session);
    }

    pub fn hear(&self, viewer: u64, what: Term, cwd: Option<PathBuf>) {
        let mut state = self.state();
        let Some(out) = state.out.clone() else { return };
        if let Term::Open {
            session,
            id,
            command,
            columns,
            rows,
        } = what
        {
            if !state.running.contains_key(&id) {
                let started = cwd
                    .context("There is no such session.")
                    .and_then(|cwd| self.start(&id, &cwd, command.as_deref(), columns, rows));
                match started {
                    Ok((pty, input)) => {
                        let viewers = HashMap::new();
                        let old = VecDeque::new();
                        let running = Running {
                            session,
                            command,
                            old,
                            viewers,
                            input,
                            pty,
                        };
                        state.running.insert(id.clone(), running);
                    }
                    Err(error) => {
                        let _ = out.send((viewer, Shown::Ended(Some(format!("{error:#}")))));
                        return;
                    }
                }
            }
            if let Some(running) = state.running.get_mut(&id) {
                running.again(viewer, &out);
                resize(running, columns, rows);
            }
            return;
        }
        let own = state
            .running
            .iter_mut()
            .find(|(_, t)| t.viewers.contains_key(&viewer));
        let Some((id, running)) = own else { return };
        match what {
            Term::Input(text) => {
                if let Ok(bytes) = STANDARD.decode(text) {
                    let _ = running.input.send(bytes);
                }
            }
            Term::Size { columns, rows } => resize(running, columns, rows),
            Term::Taken(count) => {
                let viewed = running.viewers.entry(viewer).or_default();
                viewed.owed = viewed.owed.saturating_sub(count);
                if viewed.behind && viewed.owed < MAX_OWED / 2 {
                    running.again(viewer, &out);
                }
            }
            Term::Close => {
                let id = id.clone();
                let closed = state.running.remove(&id);
                for viewer in closed.iter().flat_map(|t| t.viewers.keys()) {
                    let _ = out.send((*viewer, Shown::Ended(None)));
                }
            }
            Term::Leave => drop(running.viewers.remove(&viewer)),
            Term::Open { .. } | Term::Act(_) => {}
        }
    }

    fn start(
        &self,
        id: &str,
        cwd: &Path,
        command: Option<&str>,
        columns: u64,
        rows: u64,
    ) -> Result<(pty::Pty, UnboundedSender<Vec<u8>>)> {
        let shell = r#"exec "${SHELL:-bash}" -l"#;
        let pty = pty::spawn(
            command.unwrap_or(shell),
            cwd,
            Size::new(columns, rows)?,
            false,
            &[],
            None,
        )?;
        let (input, mut typed) = unbounded_channel::<Vec<u8>>();
        let master = pty.master.clone();
        tokio::spawn(async move {
            while let Some(bytes) = typed.recv().await {
                let mut rest = &bytes[..];
                while !rest.is_empty() {
                    match master
                        .async_io(Interest::WRITABLE, |mut file| file.write(rest))
                        .await
                    {
                        Ok(count) => rest = &rest[count..],
                        Err(_) => return,
                    }
                }
            }
        });
        let (master, all, id, pid) = (pty.master.clone(), self.clone(), id.to_owned(), pty.id());
        tokio::spawn(async move {
            let mut piece = vec![0; PIECE];
            loop {
                let read = master.async_io(Interest::READABLE, |mut file| file.read(&mut piece));
                match read.await {
                    Ok(0) => break,
                    Ok(count) => all.show(&id, pid, &piece[..count]),
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    // Linux says EIO once the last program on the terminal is gone.
                    Err(_) => break,
                }
            }
            all.ended(&id, pid);
        });
        Ok((pty, input))
    }

    fn show(&self, id: &str, pid: Option<u32>, piece: &[u8]) {
        let mut state = self.state();
        let out = state.out.clone();
        let Some(running) = state.running.get_mut(id).filter(|t| t.pty.id() == pid) else {
            return;
        };
        running.old.extend(piece);
        let extra = running.old.len().saturating_sub(KEPT);
        running.old.drain(..extra);
        let Some(out) = out else { return };
        let mut text = None;
        for (viewer, viewed) in &mut running.viewers {
            if viewed.behind || viewed.owed > MAX_OWED {
                viewed.behind = true;
                continue;
            }
            viewed.owed += piece.len();
            let text = text.get_or_insert_with(|| STANDARD.encode(piece));
            let _ = out.send((*viewer, Shown::More(text.clone())));
        }
    }

    fn ended(&self, id: &str, pid: Option<u32>) {
        let mut state = self.state();
        if state.running.get(id).is_none_or(|t| t.pty.id() != pid) {
            return;
        }
        let ended = state.running.remove(id);
        for viewer in ended.iter().flat_map(|t| t.viewers.keys()) {
            if let Some(out) = &state.out {
                let _ = out.send((*viewer, Shown::Ended(None)));
            }
        }
    }
}

fn resize(running: &Running, columns: u64, rows: u64) {
    if let Ok(size) = Size::new(columns, rows) {
        let _ = pty::resize(running.pty.master.get_ref(), size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    async fn until(
        shown: &mut UnboundedReceiver<(u64, Shown)>,
        viewer: u64,
        wanted: &str,
    ) -> String {
        let mut seen = String::new();
        let look = async {
            while !seen.contains(wanted) {
                let (to, what) = shown.recv().await.unwrap();
                match what {
                    Shown::Again(text) | Shown::More(text) if to == viewer => {
                        seen += &String::from_utf8_lossy(&STANDARD.decode(text).unwrap());
                    }
                    Shown::Ended(why) => seen += &format!("[ended {why:?}]"),
                    _ => {}
                }
            }
        };
        let done = tokio::time::timeout(Duration::from_secs(20), look).await;
        assert!(done.is_ok(), "{wanted} not in {seen}");
        seen
    }

    fn open(id: &str, command: &str) -> Term {
        let (session, id, command) = ("s".into(), id.into(), Some(command.into()));
        Term::Open {
            session,
            id,
            command,
            columns: 80,
            rows: 24,
        }
    }

    #[test]
    fn a_terminal_as_text() {
        let shown = b"\x1b[32mok\x1b[0m\r\n10%\r50%\r100%\r\nend\r\n\r\n";
        assert_eq!(last_lines(shown), "ok\n100%\nend");
    }

    #[tokio::test]
    async fn somebody_who_comes_back_sees_what_was_there() {
        let all = Terminals::default();
        let mut shown = all.connected();
        let here = Some(std::env::temp_dir());
        all.hear(
            1,
            open("t", "echo ready; read line; echo got $line; sleep 60"),
            here.clone(),
        );
        until(&mut shown, 1, "ready").await;
        all.hear(1, Term::Input(STANDARD.encode("one\n")), here.clone());
        until(&mut shown, 1, "got one").await;
        all.hear(1, Term::Leave, here.clone());
        all.hear(2, open("t", "echo another"), here.clone());
        let seen = until(&mut shown, 2, "got one").await;
        assert!(seen.contains("ready") && !seen.contains("another"));
        assert!(all.in_use("s"));
        all.hear(2, Term::Close, here.clone());
        until(&mut shown, 2, "[ended").await;
        assert!(!all.in_use("s"));
    }

    #[tokio::test]
    async fn a_slow_viewer_is_not_buried() {
        let all = Terminals::default();
        let mut shown = all.connected();
        let here = Some(std::env::temp_dir());
        all.hear(
            1,
            open(
                "t",
                "head -c 5000000 /dev/zero | tr '\\0' x; echo; echo end; sleep 60",
            ),
            here.clone(),
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut size = 0;
        while let Ok((_, what)) = shown.try_recv() {
            if let Shown::Again(text) | Shown::More(text) = what {
                size += STANDARD.decode(text).unwrap().len();
            }
        }
        assert!(size <= MAX_OWED + 2 * PIECE, "{size}");
        all.hear(1, Term::Taken(size), here.clone());
        until(&mut shown, 1, "end").await;
    }
}
