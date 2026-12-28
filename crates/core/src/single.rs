//! One window per data folder: a second start hands its argument to the first one.

use anyhow::{Context as _, Result, ensure};
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(3);

/// Its folder can only be read by the person who owns it.
fn door(root: &Path) -> PathBuf {
    root.join("window.json")
}

/// Calls `opened` with what later starts were given. It is empty if they got nothing.
pub fn listen(root: &Path, opened: impl Fn(String) + Send + 'static) -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let secret = uuid::Uuid::new_v4().simple().to_string();
    crate::store::write_json(&door(root), &(listener.local_addr()?, &secret))?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            match receive(stream, &secret) {
                Ok(argument) => opened(argument),
                Err(error) => log::warn!("another start: {error:#}"),
            }
        }
    });
    Ok(())
}

fn receive(stream: TcpStream, secret: &str) -> Result<String> {
    stream.set_read_timeout(Some(PATIENCE))?;
    let mut line = String::new();
    let mut limited = std::io::Read::take(&stream, 64 * 1024);
    BufReader::new(&mut limited).read_line(&mut line)?;
    let (given, argument): (String, String) = serde_json::from_str(&line)?;
    ensure!(given == secret, "wrong secret");
    (&stream).write_all(b"ok\n")?;
    Ok(argument)
}

/// Fails if no window answers.
pub fn forward(root: &Path, argument: &str) -> Result<()> {
    let (address, secret): (SocketAddr, String) =
        crate::store::read_json(&door(root)).context("no window is known")?;
    let mut stream = TcpStream::connect_timeout(&address, PATIENCE)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    let mut line = serde_json::to_string(&(secret, argument))?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    ensure!(answer == "ok\n", "the window did not answer");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_start_reaches_the_first() {
        let root = tempfile::tempdir().unwrap();
        assert!(forward(root.path(), "/a").is_err());
        let (sender, seen) = std::sync::mpsc::channel();
        listen(root.path(), move |argument| sender.send(argument).unwrap()).unwrap();
        forward(root.path(), "/a folder").unwrap();
        assert_eq!(seen.recv_timeout(PATIENCE).unwrap(), "/a folder");
        // Without the secret nothing gets in.
        let (address, _): (SocketAddr, String) =
            crate::store::read_json(&door(root.path())).unwrap();
        let mut stream = TcpStream::connect(address).unwrap();
        stream.write_all(b"[\"guess\",\"/b\"]\n").unwrap();
        forward(root.path(), "").unwrap();
        assert_eq!(seen.recv_timeout(PATIENCE).unwrap(), "");
    }
}
