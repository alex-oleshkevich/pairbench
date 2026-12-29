use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const PIECE: usize = 32 * 1024;
const MAX_OWED: usize = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pipe {
    Open(u16),
    Data(String),
    Taken(usize),
    End,
    Close,
}

#[derive(Default)]
pub struct Pipes(Mutex<HashMap<u64, UnboundedSender<Pipe>>>);

impl Pipes {
    fn all(&self) -> std::sync::MutexGuard<'_, HashMap<u64, UnboundedSender<Pipe>>> {
        self.0.lock().expect("nothing panics while it has this")
    }

    pub fn add(&self, number: u64) -> UnboundedReceiver<Pipe> {
        let (tell, input) = unbounded_channel();
        self.all().insert(number, tell);
        input
    }

    pub fn hear(&self, number: u64, what: Pipe) {
        let mut all = self.all();
        let closed = what == Pipe::Close;
        if let Some(pipe) = all.get(&number) {
            let _ = pipe.send(what);
        }
        if closed {
            all.remove(&number);
        }
    }

    pub fn drop(&self, number: u64) {
        self.all().remove(&number);
    }

    pub fn clear(&self) {
        self.all().clear();
    }
}

pub async fn pump(stream: TcpStream, mut input: UnboundedReceiver<Pipe>, say: impl Fn(Pipe)) {
    let (mut read, mut write) = stream.into_split();
    let (owed, less, closed) = (AtomicUsize::new(0), Notify::new(), Notify::new());
    let (tell, mut data) = unbounded_channel::<Option<Vec<u8>>>();
    let send = async {
        let mut piece = vec![0; PIECE];
        loop {
            while owed.load(Ordering::Acquire) > MAX_OWED {
                less.notified().await;
            }
            match read.read(&mut piece).await {
                Ok(0) => break say(Pipe::End),
                Ok(count) => {
                    owed.fetch_add(count, Ordering::AcqRel);
                    say(Pipe::Data(STANDARD.encode(&piece[..count])));
                }
                Err(_) => return false,
            }
        }
        true
    };
    let send = async {
        tokio::select! {
            sent = send => sent,
            () = closed.notified() => true,
        }
    };
    // Apart from the writing, or two sides that both wait to write would wait for ever.
    let sort = async {
        let tell = tell;
        while let Some(what) = input.recv().await {
            match what {
                Pipe::Data(text) => match STANDARD.decode(text) {
                    Ok(bytes) => drop(tell.send(Some(bytes))),
                    Err(_) => break,
                },
                Pipe::Taken(count) => {
                    let less_now = |owed: usize| Some(owed.saturating_sub(count));
                    let _ = owed.try_update(Ordering::AcqRel, Ordering::Acquire, less_now);
                    less.notify_one();
                }
                Pipe::End => drop(tell.send(None)),
                Pipe::Close => break,
                Pipe::Open(_) => {}
            }
        }
        // What came before the end is still to be written.
        drop(tell);
        closed.notify_one();
        std::future::pending::<()>().await
    };
    let take = async {
        while let Some(Some(bytes)) = data.recv().await {
            if write.write_all(&bytes).await.is_err() {
                return false;
            }
            say(Pipe::Taken(bytes.len()));
        }
        write.shutdown().await.is_ok()
    };
    let both = async {
        tokio::pin!(send, take);
        let (sent, taken) = tokio::select! {
            sent = &mut send => (sent, sent && take.await),
            taken = &mut take => (taken && send.await, taken),
        };
        sent && taken
    };
    tokio::select! {
        _ = both => {}
        () = sort => {}
    }
    say(Pipe::Close);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::net::TcpListener;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_large_page_comes_whole_and_the_end_is_heard() {
        let site = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let there = site.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = site.accept().await.unwrap();
            let mut asked = Vec::new();
            stream.read_to_end(&mut asked).await.unwrap();
            stream.write_all(&vec![7; 3_000_000]).await.unwrap();
            stream.write_all(&asked).await.unwrap();
        });
        let home = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let here = home.local_addr().unwrap();
        let (near, far) = (Arc::new(Pipes::default()), Arc::new(Pipes::default()));
        let (to_near, to_far) = (near.clone(), far.clone());
        let pumps = tokio::spawn(async move {
            let (stream, _) = home.accept().await.unwrap();
            let (one, two) = (near.add(1), far.add(1));
            let other = TcpStream::connect(there).await.unwrap();
            tokio::join!(
                pump(stream, one, |what| to_far.hear(1, what)),
                pump(other, two, |what| to_near.hear(1, what)),
            );
        });
        let mut person = TcpStream::connect(here).await.unwrap();
        person.write_all(b"hello").await.unwrap();
        person.shutdown().await.unwrap();
        let mut got = Vec::new();
        person.read_to_end(&mut got).await.unwrap();
        assert_eq!(got.len(), 3_000_005);
        assert!(got.ends_with(b"hello"));
        pumps.await.unwrap();
    }
}
