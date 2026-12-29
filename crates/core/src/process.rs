//! Agent subprocesses that speak one JSON value per line on stdio.
//!
//! Every agent runs in its own process group, so stopping a session also stops
//! whatever the agent started. On Linux the direct child gets SIGTERM if the app dies.

use anyhow::{Context as _, Result};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

#[derive(Clone, Debug, Default)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: PathBuf,
}

/// Variables that tie a process to the agent session that launched us. A child that
/// inherits them believes it is nested. User settings (`CLAUDE_CONFIG_DIR`,
/// `CLAUDE_CODE_USE_BEDROCK`, ...) are left alone.
const SESSION_VARS: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CLAUDE_AGENT_SDK_VERSION",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_STARTER_READS_FOLDER_SETTINGS",
    "CLAUDE_CODE_TASK_LIST_ID",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
];

pub fn command(launch: &Launch) -> tokio::process::Command {
    let mut cmd = in_our_group(launch);
    #[cfg(unix)]
    cmd.process_group(0);
    cmd
}

/// The same for a child that starts a session of its own, which the leader of a group cannot.
pub(crate) fn in_our_group(launch: &Launch) -> tokio::process::Command {
    let program = crate::config::find_program(&launch.program)
        .unwrap_or_else(|| launch.program.clone().into());
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(&launch.args)
        .current_dir(&launch.cwd)
        .env("PATH", crate::config::search_path());
    for var in SESSION_VARS {
        cmd.env_remove(var);
    }
    cmd.envs(&launch.env);
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            // What an agent builds must not slow down whoever answers the clients.
            libc::setpriority(libc::PRIO_PROCESS as _, 0, 10);
            Ok(())
        });
    }
    #[cfg(target_os = "linux")]
    unsafe {
        let parent = libc::getpid();
        cmd.pre_exec(move || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            // The app may have died before the signal was set up.
            if libc::getppid() != parent {
                libc::_exit(1);
            }
            Ok(())
        });
    }
    cmd
}

pub fn signal_group(pid: Option<u32>, signal: i32) {
    #[cfg(unix)]
    if let Some(pid) = pid {
        unsafe {
            libc::killpg(pid as i32, signal);
        }
    }
    #[cfg(not(unix))]
    let _ = (pid, signal);
}

/// Whether anything of the group still runs.
fn has_group(pid: Option<u32>) -> bool {
    #[cfg(unix)]
    return pid.is_some_and(|pid| unsafe { libc::killpg(pid as i32, 0) } == 0);
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// Kills the whole group if its owner goes away without a graceful stop.
pub struct GroupGuard(pub Option<u32>);

impl Drop for GroupGuard {
    fn drop(&mut self) {
        signal_group(self.0.take(), 9);
    }
}

/// Says what is missing instead of the words of the system.
pub(crate) fn not_started(launch: &Launch, error: std::io::Error) -> anyhow::Error {
    let (program, cwd) = (&launch.program, launch.cwd.display());
    match error.kind() {
        std::io::ErrorKind::NotFound if !launch.cwd.is_dir() => {
            anyhow::anyhow!("The folder {cwd} is gone, so “{program}” could not start.")
        }
        std::io::ErrorKind::NotFound => anyhow::anyhow!(
            "“{program}” was not found. Install it on the computer that has the folder, or change the path in the settings."
        ),
        _ => anyhow::Error::new(error).context(format!("“{program}” could not start")),
    }
}

pub struct LineProcess {
    stdin: Option<mpsc::UnboundedSender<String>>,
    lines: mpsc::UnboundedReceiver<Value>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    child: tokio::process::Child,
    guard: GroupGuard,
}

const STDERR_LINES: usize = 40;

impl LineProcess {
    pub fn spawn(launch: &Launch) -> Result<Self> {
        let mut child = command(launch)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| not_started(launch, error))?;
        let guard = GroupGuard(child.id());

        let mut stdin = child.stdin.take().context("no stdin")?;
        let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Some(line) = stdin_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });

        let stdout = child.stdout.take().context("no stdout")?;
        let (line_tx, lines) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                // Some agents print banners on stdout; those are not protocol frames.
                match serde_json::from_slice::<Value>(&buf) {
                    Ok(value) if value.is_object() => {
                        if line_tx.send(value).is_err() {
                            break;
                        }
                    }
                    _ => log::debug!(
                        "non-protocol output: {}",
                        String::from_utf8_lossy(&buf).trim_end()
                    ),
                }
            }
        });

        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        let tail = stderr.clone();
        let mut reader = BufReader::new(child.stderr.take().context("no stderr")?);
        tokio::spawn(async move {
            let mut buf = Vec::new();
            while let Ok(n) = reader.read_until(b'\n', &mut buf).await {
                if n == 0 {
                    break;
                }
                let line = strip_ansi(String::from_utf8_lossy(&buf).trim_end());
                buf.clear();
                let mut tail = tail.lock().unwrap();
                if tail.len() == STDERR_LINES {
                    tail.pop_front();
                }
                tail.push_back(line);
            }
        });

        Ok(Self {
            stdin: Some(stdin_tx),
            lines,
            stderr,
            child,
            guard,
        })
    }

    /// Where to write whole lines and what comes back, for someone who does both themselves.
    pub fn pipes(
        &mut self,
    ) -> Option<(
        mpsc::UnboundedSender<String>,
        mpsc::UnboundedReceiver<Value>,
    )> {
        let (_, none) = mpsc::unbounded_channel();
        Some((self.stdin.take()?, std::mem::replace(&mut self.lines, none)))
    }

    pub fn send(&self, value: &Value) {
        if let Some(stdin) = &self.stdin {
            let _ = stdin.send(format!("{value}\n"));
        }
    }

    /// Next protocol frame, or `None` once the agent closed stdout. Cancel-safe.
    pub async fn next(&mut self) -> Option<Value> {
        self.lines.recv().await
    }

    pub fn stderr_tail(&self) -> String {
        let tail = self.stderr.lock().unwrap();
        tail.iter().cloned().collect::<Vec<_>>().join("\n")
    }

    /// Text for a process that ended on its own.
    pub async fn exit_message(&mut self, name: &str) -> String {
        let status = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
        let status = match status {
            Ok(Ok(status)) => status.to_string(),
            _ => "closed its output".into(),
        };
        let tail = self.stderr_tail();
        let tail = tail.trim();
        if tail.is_empty() {
            format!("{name} stopped ({status})")
        } else {
            format!("{name} stopped ({status})\n{tail}")
        }
    }

    /// Close stdin, then SIGTERM, then SIGKILL for the group.
    pub async fn stop(mut self) {
        self.stdin = None;
        let pid = self.guard.0;
        if tokio::time::timeout(Duration::from_millis(1500), self.child.wait())
            .await
            .is_err()
        {
            signal_group(pid, 15);
            let _ = tokio::time::timeout(Duration::from_millis(1500), self.child.wait()).await;
        }
        // The guard's drop kills anything still left in the group.
    }
}

pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            if c != '\r' {
                out.push(c);
            }
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

pub struct ShellOutput {
    pub text: String,
    pub code: Option<i32>,
    pub timed_out: bool,
    /// Something was still at work in the background and ended with the command.
    pub left_running: bool,
}

/// How long output is read after the shell has ended.
const LAST_WORDS: Duration = Duration::from_millis(200);

/// Both ends of a text that is longer than `max` characters. Errors tend to stand at the end.
pub fn ends_of(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_owned();
    }
    let (head, tail) = (max / 3, max - max / 3);
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!(
        "{start}\n[{} of {count} characters left out here]\n{end}",
        count - max
    )
}

/// Runs a shell command in its own group with a time limit and capped output.
pub async fn run_shell(
    command_line: &str,
    cwd: &std::path::Path,
    remove_env: &[String],
    sandbox: Option<&crate::sandbox::Sandbox>,
    timeout: Duration,
    max_bytes: usize,
) -> Result<ShellOutput> {
    let (program, flag) = if cfg!(windows) {
        ("cmd", "/C")
    } else {
        ("bash", "-c")
    };
    let mut cmd = command(&Launch {
        program: program.into(),
        // One pipe for both streams keeps their order.
        args: vec![
            flag.into(),
            if cfg!(windows) {
                command_line.into()
            } else {
                format!("exec 2>&1\n{command_line}")
            },
        ],
        env: BTreeMap::new(),
        cwd: cwd.into(),
    });
    for var in remove_env {
        cmd.env_remove(var);
    }
    if let Some(sandbox) = sandbox {
        sandbox.apply(&mut cmd)?;
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    // Dropped on return: background jobs the command left behind end with it.
    let pid = child.id();
    let _guard = GroupGuard(pid);
    let mut stdout = child.stdout.take().context("no stdout")?;
    let mut kept: Vec<u8> = Vec::new();
    let mut end: VecDeque<u8> = VecDeque::new();
    let room = max_bytes / 3;
    let mut total = 0usize;
    let mut left_running = false;
    let result = tokio::time::timeout(timeout, async {
        let mut buf = [0u8; 8192];
        let mut ended = None;
        // A job in the background keeps the output open, which must not hold up the answer.
        let last = tokio::time::sleep(Duration::MAX);
        tokio::pin!(last);
        loop {
            let n = tokio::select! {
                biased;
                n = stdout.read(&mut buf) => n?,
                status = child.wait(), if ended.is_none() => {
                    ended = Some(status?);
                    last.as_mut().reset(tokio::time::Instant::now() + LAST_WORDS);
                    continue;
                }
                () = &mut last, if ended.is_some() => break,
            };
            if n == 0 {
                break;
            }
            total += n;
            let head = n.min(room.saturating_sub(kept.len()));
            kept.extend_from_slice(&buf[..head]);
            end.extend(&buf[head..n]);
            let over = end.len().saturating_sub(max_bytes - room);
            end.drain(..over);
        }
        match ended {
            Some(status) => Ok(status),
            None => child.wait().await,
        }
    })
    .await;
    if let Ok(Ok(_)) = &result {
        left_running = has_group(pid);
        if left_running {
            // The rest of a pipe may just be about to end.
            tokio::time::sleep(Duration::from_millis(50)).await;
            left_running = has_group(pid);
        }
    }
    let shown = kept.len() + end.len();
    if total > shown {
        let note = format!("\n[{} of {total} bytes left out here]\n", total - shown);
        kept.extend_from_slice(note.as_bytes());
    }
    kept.extend(end);
    let text = strip_ansi(&String::from_utf8_lossy(&kept));
    Ok(match result {
        Ok(status) => ShellOutput {
            text,
            code: status?.code(),
            timed_out: false,
            left_running,
        },
        Err(_) => ShellOutput {
            text,
            code: None,
            timed_out: true,
            left_running: false,
        },
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_job_in_the_background_does_not_hold_up_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let limit = Duration::from_secs(20);
        let line = "sleep 30 & echo started; exit 3";
        let begin = std::time::Instant::now();
        let done = run_shell(line, dir.path(), &[], None, limit, 100)
            .await
            .unwrap();
        assert_eq!((done.text.as_str(), done.code), ("started\n", Some(3)));
        assert!(!done.timed_out && begin.elapsed() < Duration::from_secs(10));
    }
}
