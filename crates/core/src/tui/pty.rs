//! A program on a terminal of its own.

use super::{Hub, Proxy, Size};
use crate::process::{Launch, signal_group};
use crate::sandbox::Sandbox;
use alacritty_terminal::event::{Event, WindowSize};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::Term;
use alacritty_terminal::vte::ansi::{NamedColor, Processor, Rgb, StdSyncHandler};
use anyhow::{Context as _, Result};
use std::fs::File;
use std::io::{ErrorKind, Read as _, Write as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::unix::AsyncFd;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::Instant;

/// What a program that does not read may leave unread.
const MOST_INPUT: usize = 1 << 20;
const GRACE: Duration = Duration::from_millis(1500);
const LAST_WORDS: Duration = Duration::from_millis(300);

pub enum Order {
    Input(Vec<u8>),
    Resize(Size),
    Stop,
}

pub struct Pty {
    child: tokio::process::Child,
    pub master: Arc<AsyncFd<File>>,
    _guard: SessionGuard,
}

/// Signals everything on the terminal of `pid`, also what has moved to a group of its own.
fn signal_session(pid: Option<u32>, signal: i32) {
    signal_group(pid, signal);
    let Some(pid) = pid else { return };
    for other in processes().into_iter().flatten().filter(|p| p.session == Some(pid) && p.group != pid) {
        unsafe { libc::kill(other.id as i32, signal) };
    }
}

struct SessionGuard(Option<u32>);

impl Drop for SessionGuard {
    fn drop(&mut self) {
        signal_session(self.0, 9);
    }
}

#[cfg(target_os = "linux")]
use libc::ptsname_r;

// macOS has it, the libc crate does not say so.
#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn ptsname_r(fd: libc::c_int, name: *mut libc::c_char, size: libc::size_t) -> libc::c_int;
}

fn open(size: Size) -> std::io::Result<(File, File)> {
    let failed = std::io::Error::last_os_error;
    // Another program that starts at the same moment must not inherit this end.
    #[cfg(target_os = "linux")]
    let at_once = libc::O_CLOEXEC;
    #[cfg(not(target_os = "linux"))]
    let at_once = 0;
    let master = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | at_once) };
    if master < 0 {
        return Err(failed());
    }
    let master = unsafe { File::from_raw_fd(master) };
    let fd = master.as_raw_fd();
    let mut name = [0; 128];
    let ready = unsafe {
        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) == 0
            && libc::fcntl(fd, libc::F_SETFL, libc::O_RDWR | libc::O_NONBLOCK) == 0
            && libc::grantpt(fd) == 0
            && libc::unlockpt(fd) == 0
            && ptsname_r(fd, name.as_mut_ptr(), name.len()) == 0
    };
    if !ready {
        return Err(failed());
    }
    let name = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
    let slave = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(name.to_string_lossy().as_ref())?;
    #[cfg(target_os = "linux")]
    unsafe {
        let mut settings: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut settings) == 0 {
            settings.c_iflag |= libc::IUTF8;
            libc::tcsetattr(fd, libc::TCSANOW, &settings);
        }
    }
    resize(&master, size)?;
    Ok((master, slave))
}

pub fn resize(master: &File, size: Size) -> std::io::Result<()> {
    let size = libc::winsize {
        ws_row: size.rows as u16,
        ws_col: size.columns as u16,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    match unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

pub fn spawn(
    command: &str,
    cwd: &Path,
    size: Size,
    light: bool,
    remove_env: &[String],
    sandbox: Option<&Sandbox>,
) -> Result<Pty> {
    let (master, slave) = open(size).context("no terminal could be opened")?;
    let mut cmd = crate::process::in_our_group(&Launch {
        program: "bash".into(),
        args: vec!["-c".into(), command.into()],
        env: [
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("COLORFGBG", if light { "0;15" } else { "15;0" }),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .into(),
        cwd: cwd.into(),
    });
    for var in remove_env.iter().map(String::as_str).chain(["LINES", "COLUMNS"]) {
        cmd.env_remove(var);
    }
    // A service is often started without a language, and shells would break up every Cyrillic letter.
    if ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|var| std::env::var_os(var).is_none()) {
        cmd.env("LC_CTYPE", "C.UTF-8");
    }
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    if let Some(sandbox) = sandbox {
        sandbox.apply(&mut cmd)?;
    }
    let child = cmd
        .stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave)
        .kill_on_drop(true)
        .spawn()
        .context("bash could not start")?;
    Ok(Pty {
        _guard: SessionGuard(child.id()),
        child,
        // The file owns its descriptor and is never replaced in there.
        master: Arc::new(unsafe { AsyncFd::register(master) }.map_err(std::io::Error::from)?),
    })
}

impl Pty {
    pub fn id(&self) -> Option<u32> {
        self.child.id()
    }
}

/// A program that may get the keys.
pub struct Reader {
    pub words: Vec<String>,
    /// It has another name than it says, or gets the keys only if another program passes them on.
    pub hidden: bool,
}

/// Every program that may get the keys: those in front, and all that `child` has started, as one
/// of them may pass the keys on to a terminal of its own.
pub fn readers(master: &AsyncFd<File>, child: u32) -> Option<Vec<Reader>> {
    let front = unsafe { libc::tcgetpgrp(master.get_ref().as_raw_fd()) };
    let all = processes()?;
    let mut ours = vec![child];
    let mut from = 0;
    while let Some(parent) = ours.get(from).copied() {
        ours.extend(all.iter().filter(|p| p.parent == parent && p.id != parent).map(|p| p.id));
        from += 1;
    }
    let near = all.into_iter().filter(|p| ours.contains(&p.id) || front > 0 && p.group == front as u32);
    let mut readers = vec![];
    for Process { id, words, .. } in near {
        if let Some(name) = real_name(id) {
            let words = std::iter::once(name).chain(words.iter().skip(1).cloned()).collect();
            readers.push(Reader { words, hidden: true });
        }
        readers.push(Reader { words, hidden: !reads_a_terminal(id) });
    }
    readers.iter().any(|reader| !reader.hidden).then_some(readers)
}

struct Process {
    id: u32,
    parent: u32,
    group: u32,
    /// Known only on Linux.
    session: Option<u32>,
    words: Vec<String>,
}

#[cfg(target_os = "linux")]
fn processes() -> Option<Vec<Process>> {
    let one = |id: u32| {
        let stat = std::fs::read_to_string(format!("/proc/{id}/stat")).ok()?;
        // The name before it may hold anything.
        let mut fields = stat.rsplit_once(')')?.1.split_whitespace().skip(1);
        let mut number = || fields.next()?.parse().ok();
        let (parent, group, session) = (number()?, number()?, number());
        let line = std::fs::read(format!("/proc/{id}/cmdline")).ok()?;
        let words = line.split(|byte| *byte == 0).filter(|word| !word.is_empty());
        let words = words.map(|word| String::from_utf8_lossy(word).into_owned()).collect();
        Some(Process { id, parent, group, session, words })
    };
    let ids = std::fs::read_dir("/proc").ok()?.flatten();
    Some(ids.filter_map(|entry| one(entry.file_name().to_str()?.parse().ok()?)).collect())
}

#[cfg(not(target_os = "linux"))]
fn processes() -> Option<Vec<Process>> {
    let told = std::process::Command::new("ps").args(["-axo", "pid=,ppid=,pgid=,args="]).output().ok()?;
    let one = |line: &str| {
        let mut words = line.split_whitespace();
        let mut number = || words.next()?.parse().ok();
        let (id, parent, group) = (number()?, number()?, number()?);
        Some(Process { id, parent, group, session: None, words: words.map(String::from).collect() })
    };
    Some(String::from_utf8_lossy(&told.stdout).lines().filter_map(one).collect())
}

/// The name of the file that runs, whatever the program calls itself.
fn real_name(id: u32) -> Option<String> {
    let file = std::fs::read_link(format!("/proc/{id}/exe")).ok()?;
    let name = file.file_name()?.to_string_lossy();
    Some(name.trim_end_matches(" (deleted)").to_owned())
}

/// Not for a helper that talks through a pipe. `true` if it cannot be seen, as with `sudo`.
fn reads_a_terminal(id: u32) -> bool {
    let input = std::fs::read_link(format!("/proc/{id}/fd/0"));
    input.map_or(true, |path| path.starts_with("/dev/pts") || path.starts_with("/dev/tty"))
}

/// What a program learns when it asks for a colour nobody has changed.
fn plain_colour(index: usize, light: bool) -> Rgb {
    // ponytail: near what the theme of the app shows, not the same. Take it from there if a program cares.
    const ANSI: [[u32; 16]; 2] = [
        [
            0x3b3b3b, 0xf09ba0, 0x86cfa3, 0xe3bd7c, 0x92bdf2, 0xcda9e8, 0x86c9d6, 0xc3c7cc,
            0xaeb3ba, 0xf5b5b9, 0xa3dfba, 0xeecf9b, 0xb0d0f7, 0xdcc2f0, 0xa6dae3, 0xe2e5e9,
        ],
        [
            0x3b3b3b, 0x9c1f35, 0x11602f, 0x7a4d00, 0x1d4fa3, 0x7a2f9c, 0x0b6070, 0xd4d4d4,
            0x515459, 0xb33a4c, 0x2f7a49, 0x93671c, 0x3f6cbd, 0x9450b3, 0x2c7a8a, 0xf2f2f2,
        ],
    ];
    let rgb = |value: u32| {
        let [_, r, g, b] = value.to_be_bytes();
        Rgb { r, g, b }
    };
    const BACKGROUND: usize = NamedColor::Background as usize;
    let text = if light { 0x1b1e22 } else { 0xe2e5e9 };
    match index {
        0..16 => rgb(ANSI[usize::from(light)][index]),
        16..232 => {
            let level = |n: usize| if n == 0 { 0 } else { 55 + n as u8 * 40 };
            let n = index - 16;
            Rgb { r: level(n / 36), g: level(n / 6 % 6), b: level(n % 6) }
        }
        232..=255 => {
            let level = 8 + (index as u8 - 232) * 10;
            Rgb { r: level, g: level, b: level }
        }
        BACKGROUND => rgb(if light { 0xfdfdfe } else { 0x15181c }),
        _ => rgb(text),
    }
}

/// Carries everything between a program and its screen until the program ends.
pub(super) async fn drive(
    hub: Arc<Hub>,
    (session, number): (String, u64),
    mut pty: Pty,
    screen: Arc<FairMutex<Term<Proxy>>>,
    light: Arc<AtomicBool>,
    mut size: Size,
    (mut orders, mut asked): (UnboundedReceiver<Order>, UnboundedReceiver<Event>),
) {
    let pid = pty.child.id();
    let master = pty.master.clone();
    let mut parser = Processor::<StdSyncHandler>::new();
    let mut waiting: Vec<u8> = Vec::new();
    let mut buffer = [0; 16 * 1024];
    let (mut open, mut reading, mut status) = (true, true, None);
    let alarm = tokio::time::sleep(Duration::MAX);
    tokio::pin!(alarm);
    let mut stopping = false;
    loop {
        tokio::select! {
            order = orders.recv(), if open => match order {
                Some(Order::Input(bytes)) => {
                    if waiting.len() + bytes.len() <= MOST_INPUT {
                        waiting.extend(bytes);
                    }
                }
                Some(Order::Resize(new)) => {
                    size = new;
                    screen.lock().resize(new);
                    if let Err(error) = resize(master.get_ref(), new) {
                        log::warn!("the size of a terminal: {error}");
                    }
                    hub.drew(&session, number);
                }
                Some(Order::Stop) | None => {
                    open = order.is_some();
                    if !stopping {
                        stopping = true;
                        signal_session(pid, 1);
                        signal_session(pid, 15);
                        alarm.as_mut().reset(Instant::now() + GRACE);
                    }
                }
            },
            ready = master.readable(), if reading => {
                let Ok(mut ready) = ready else { reading = false; continue };
                match ready.try_io(|fd| fd.get_ref().read(&mut buffer)) {
                    Ok(Ok(0)) => reading = false,
                    Ok(Ok(count)) => {
                        parser.advance(&mut *screen.lock(), &buffer[..count]);
                        while let Ok(event) = asked.try_recv() {
                            let answer = match event {
                                Event::PtyWrite(text) => text,
                                Event::ColorRequest(index, answer) => {
                                    let set = screen.lock().colors()[index];
                                    answer(set.unwrap_or_else(|| plain_colour(index, light.load(Ordering::Relaxed))))
                                }
                                Event::TextAreaSizeRequest(answer) => answer(WindowSize {
                                    num_lines: size.rows as u16,
                                    num_cols: size.columns as u16,
                                    cell_width: 8,
                                    cell_height: 18,
                                }),
                                // The clipboard is not for a program that an agent may have started.
                                _ => continue,
                            };
                            if waiting.len() + answer.len() <= MOST_INPUT {
                                waiting.extend(answer.into_bytes());
                            }
                        }
                        hub.drew(&session, number);
                        // Endless output must leave room for the agents on this thread.
                        tokio::task::yield_now().await;
                    }
                    Ok(Err(error)) if error.kind() == ErrorKind::Interrupted => {}
                    // Linux says this once nobody has the other end open.
                    Ok(Err(_)) => reading = false,
                    Err(_) => {}
                }
            }
            ready = master.writable(), if !waiting.is_empty() => {
                let Ok(mut ready) = ready else { waiting.clear(); continue };
                match ready.try_io(|fd| fd.get_ref().write(&waiting)) {
                    Ok(Ok(count)) => drop(waiting.drain(..count)),
                    Ok(Err(error)) if error.kind() == ErrorKind::Interrupted => {}
                    Ok(Err(_)) => waiting.clear(),
                    Err(_) => {}
                }
            }
            ended = pty.child.wait(), if status.is_none() => {
                status = Some(ended.ok());
                stopping = true;
                alarm.as_mut().reset(Instant::now() + LAST_WORDS);
            }
            () = &mut alarm => {
                if status.is_some() {
                    break;
                }
                signal_session(pid, 9);
                alarm.as_mut().reset(Instant::now() + GRACE);
            }
        }
        if status.is_some() && !reading {
            break;
        }
    }
    use std::os::unix::process::ExitStatusExt as _;
    let status = status.flatten();
    let code = status.and_then(|status| status.code());
    let signal = status.and_then(|status| status.signal());
    // Nothing of it runs any more once it has ended.
    drop(pty);
    hub.ended(&session, number, code, signal);
}

/// A terminal that shows what it is told, for the start of a run.
pub fn channel() -> (Proxy, UnboundedReceiver<Event>) {
    let (sender, receiver) = unbounded_channel();
    (Proxy(sender), receiver)
}
