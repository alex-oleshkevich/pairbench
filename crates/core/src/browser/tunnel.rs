//! `localhost` of a page that belongs to a folder on another computer: a port here that leads
//! to the same port there.

use crate::host::Host;
use anyhow::{Result, bail};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Longer than a program on the same computer ever needs.
const REPLY: Duration = Duration::from_millis(1500);

/// A page asks for hundreds of files at once. Not each has to ask the other computer first.
const FRESH: Duration = Duration::from_secs(2);

/// The port here, and when the one over there answered last.
#[derive(Default)]
pub(super) struct Tunnels(Mutex<HashMap<(Host, u16), (u16, Instant)>>);

impl Tunnels {
    /// The port here that leads to one there. The same number if it is free, since a page may
    /// name it itself. Waits for the other computer.
    pub(super) fn to(&self, host: &Host, port: u16) -> Result<u16> {
        // One at a time, or two requests of a page would make two ways.
        let mut known = self.0.lock().expect("not poisoned");
        let key = (host.clone(), port);
        // It ends with the connection it goes through.
        let old = known.get(&key).copied().filter(|(here, _)| answers(*here));
        if let Some((here, asked)) = old
            && asked.elapsed() < FRESH
        {
            return Ok(here);
        }
        if !host.call::<bool>("listens", (port,))? {
            bail!("Nothing answers at port {port} on {}.", host.name());
        }
        let here = match old {
            Some((here, _)) => here,
            None => {
                let here = free(port)?;
                host.forward(here, port)?;
                here
            }
        };
        known.insert(key, (here, Instant::now()));
        Ok(here)
    }
}

/// Whether something takes connections at a port of this computer.
fn answers(port: u16) -> bool {
    let here = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&here, REPLY).is_ok()
}

/// The same for the computer that `debil-server` runs on, at either of its own addresses.
pub(crate) fn listens(port: u16) -> bool {
    use std::net::ToSocketAddrs as _;
    let all = ("localhost", port).to_socket_addrs();
    all.is_ok_and(|mut all| all.any(|at| TcpStream::connect_timeout(&at, REPLY).is_ok()))
}

fn free(wanted: u16) -> Result<u16> {
    let here = |port| TcpListener::bind((Ipv4Addr::LOCALHOST, port));
    // Something may listen at the other address of this computer, which goes first.
    let taken = listens(wanted);
    let listener = match here(wanted) {
        Ok(listener) if !taken => listener,
        _ => here(0)?,
    };
    Ok(listener.local_addr()?.port())
}

/// The port of an address, and the same address with another one.
pub(super) fn port_of(url: &str) -> Option<u16> {
    reqwest::Url::parse(url).ok()?.port_or_known_default()
}

pub(super) fn with_port(url: &str, port: u16) -> String {
    match reqwest::Url::parse(url) {
        Ok(mut parsed) => {
            // Our end listens only at the old kind of address.
            if parsed.host_str() == Some("[::1]") {
                let _ = parsed.set_host(Some("127.0.0.1"));
            }
            let _ = parsed.set_port(Some(port));
            parsed.into()
        }
        Err(_) => url.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_port_gets_another_number() {
        let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        assert!(answers(port) && listens(port));
        assert_ne!(free(port).unwrap(), port);
        drop(taken);
        // A program that another test starts at this moment holds a copy until it runs.
        let start = Instant::now();
        while answers(port) && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!answers(port));
        assert_eq!(free(port).unwrap(), port);
    }

    #[test]
    fn ports_of_addresses() {
        assert_eq!(port_of("http://localhost/a"), Some(80));
        assert_eq!(port_of("https://localhost"), Some(443));
        assert_eq!(port_of("http://localhost:5173/a?b"), Some(5173));
        assert_eq!(port_of("data:,a"), None);
        assert_eq!(
            with_port("http://localhost:5173/a?b", 4000),
            "http://localhost:4000/a?b"
        );
        assert_eq!(with_port("http://[::1]:1/", 2), "http://127.0.0.1:2/");
    }
}
