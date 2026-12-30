use debil_core::config::{Agent, Backend};
use debil_core::event::{Body, Mode};
use debil_core::server::{Ask, Do, NewSession, Own, Setup};
use debil_core::session::{Update, When};
use futures_util::{SinkExt as _, StreamExt as _};
use pairbench::feed::{Copy, Place, Step};
use pairbench::wire::{Answer, FromClient, FromWorker, ToClient, What, WorkerInfo};
use pairbench::{host, worker};
use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, LazyLock, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest as _};

const PATIENCE: Duration = Duration::from_secs(60);
const TOKEN: &str = "right";

fn words(count: usize) -> String {
    (0..count).map(|n| format!("слово{n} ")).collect()
}

fn model() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            std::thread::spawn(move || talk(stream));
        }
    });
    url
}

fn talk(mut stream: std::net::TcpStream) -> Option<()> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let (mut line, mut size, mut post) = (String::new(), 0, false);
    while reader.read_line(&mut line).ok()? > 2 {
        post |= line.starts_with("POST");
        if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
            size = n.trim().parse().ok()?;
        }
        line.clear();
    }
    if !post {
        return stream
            .write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n")
            .ok();
    }
    let mut body = vec![0; size];
    reader.read_exact(&mut body).ok()?;
    let body: serde_json::Value = serde_json::from_slice(&body).ok()?;
    let last = body["messages"]
        .as_array()?
        .iter()
        .rev()
        .find(|m| m["role"] == "user")?;
    let text = last["content"]
        .as_str()
        .map_or_else(|| last["content"].to_string(), String::from);
    let count = text
        .split_whitespace()
        .rev()
        .find_map(|w| w.trim_matches('"').parse::<usize>().ok());
    let Some(count) = count else {
        std::thread::sleep(Duration::from_secs(600));
        return None;
    };
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
    stream.write_all(head.as_bytes()).ok()?;
    for word in words(count).split_inclusive(' ') {
        let delta = serde_json::json!({"choices": [{"index": 0, "delta": {"content": word}}]});
        write!(stream, "data: {delta}\n\n").ok()?;
        std::thread::sleep(Duration::from_millis(5));
    }
    let end = serde_json::json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
    write!(stream, "data: {end}\n\ndata: [DONE]\n\n").ok()
}

struct Wire {
    url: String,
    cuts: watch::Sender<u64>,
    open: Arc<AtomicBool>,
}

impl Wire {
    async fn to(target: std::net::SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (cuts, cut) = watch::channel(0);
        let open = Arc::new(AtomicBool::new(true));
        let is_open = open.clone();
        tokio::spawn(async move {
            while let Ok((mut near, _)) = listener.accept().await {
                if !is_open.load(Ordering::Relaxed) {
                    continue;
                }
                let mut cut = cut.clone();
                cut.mark_unchanged();
                tokio::spawn(async move {
                    let Ok(mut far) = TcpStream::connect(target).await else {
                        return;
                    };
                    // Small pieces, so that a cut falls into the middle of a message.
                    let copy =
                        tokio::io::copy_bidirectional_with_sizes(&mut near, &mut far, 700, 700);
                    tokio::select! {
                        _ = copy => {}
                        _ = cut.changed() => {}
                    }
                });
            }
        });
        Self { url, cuts, open }
    }

    fn cut(&self) {
        self.cuts.send_modify(|n| *n += 1);
    }

    fn hold(&self, held: bool) {
        self.open.store(!held, Ordering::Relaxed);
        self.cut();
    }
}

struct Running {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Running {
    fn stop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        drop(self.stop.take());
    }
}

// On a thread with a runtime of its own, so that nothing of it is left once it has stopped.
fn run<F: Future<Output = anyhow::Result<()>>>(
    work: impl FnOnce(oneshot::Receiver<()>) -> F + Send + 'static,
) -> Running {
    let (stop, stopped) = oneshot::channel();
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build();
        let runtime = runtime.unwrap();
        runtime.block_on(work(stopped)).unwrap();
        runtime.shutdown_background();
    });
    Running {
        stop: Some(stop),
        thread: Some(thread),
    }
}

async fn start_host(root: &Path, port: u16) -> (Running, std::net::SocketAddr) {
    let (tell, address) = oneshot::channel();
    let data = root.join("host");
    std::fs::create_dir_all(&data).unwrap();
    let host = run(move |stop| async move {
        let listener = loop {
            match TcpListener::bind(("127.0.0.1", port)).await {
                Ok(listener) => break listener,
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        };
        let _ = tell.send(listener.local_addr()?);
        let web = data.clone();
        let config = host::Config {
            data,
            web,
            token: TOKEN.into(),
            names: vec![],
            backup: None,
        };
        host::serve(listener, config, async { drop(stop.await) }).await
    });
    (host, address.await.unwrap())
}

fn start_worker(root: &Path, url: &str, model: &str) -> Running {
    let agent = Agent {
        id: "mock".into(),
        name: "Mock".into(),
        backend: Backend::OpenAi,
        base_url: model.into(),
        model: Some("m".into()),
        enabled: true,
        ..Agent::default()
    };
    let config = worker::Config {
        name: "w".into(),
        host: url.into(),
        token: TOKEN.into(),
        data: root.join("worker"),
        setup: Setup {
            agents: vec![agent],
            keys: [("mock".to_owned(), "k".to_owned())].into(),
            ..Setup::default()
        },
    };
    run(move |stop| worker::run(config, async { drop(stop.await) }))
}

#[derive(Default)]
struct Seen {
    copies: HashMap<String, (Kept, Place)>,
    open: Vec<(String, What)>,
    accepted: Vec<String>,
    answers: HashMap<String, Answer>,
    online: bool,
    links: usize,
}

struct Kept(Copy);

impl Default for Kept {
    fn default() -> Self {
        Self(Copy::new("client"))
    }
}

struct Phone {
    seen: Arc<Mutex<Seen>>,
    again: Arc<tokio::sync::Notify>,
}

impl Phone {
    // Names the host as it knows itself, or it refuses the connection.
    fn of(world: &World) -> Self {
        let phone = Self {
            seen: Arc::default(),
            again: Arc::default(),
        };
        let (seen, again) = (phone.seen.clone(), phone.again.clone());
        let (url, host) = (
            format!("{}/ws/client", world.to_clients.url),
            world.address.to_string(),
        );
        tokio::spawn(async move {
            loop {
                let _ = follow(&url, &host, &seen, &again).await;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        phone
    }

    fn command(&self, ask: Ask) -> String {
        self.order(What::Ask(ask))
    }

    fn order(&self, what: What) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.seen.lock().unwrap().open.push((id.clone(), what));
        self.again.notify_one();
        id
    }

    fn watch(&self, session: &str) {
        self.seen
            .lock()
            .unwrap()
            .copies
            .entry(session.into())
            .or_default();
        self.again.notify_one();
    }

    fn submit(&self, session: &str, text: &str) -> String {
        let submit = Do::Submit {
            prompt: text.into(),
            when: When::Next,
            terminal: None,
        };
        self.command(Ask::To(session.into(), submit))
    }

    async fn until<T>(&self, what: &str, done: impl Fn(&Seen) -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(done) = done(&self.seen.lock().unwrap()) {
                return done;
            }
            if start.elapsed() > PATIENCE {
                let seen = self.seen.lock().unwrap();
                let copies: Vec<_> = seen.copies.keys().map(|id| said(&seen, id)).collect();
                panic!("{what} did not happen: {copies:?} {:?}", seen.answers);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn create(&self, dir: &Path, text: &str) -> String {
        let new = NewSession {
            dir: dir.into(),
            agent: "mock".into(),
            mode: Mode::Code,
            ..NewSession::default()
        };
        let id = self.command(Ask::Create(Box::new(new), text.into()));
        let session = self
            .until("the session", |s| s.answers.get(&id).cloned())
            .await
            .unwrap();
        self.watch(&session);
        session
    }
}

async fn follow(
    url: &str,
    host: &str,
    seen: &Mutex<Seen>,
    again: &tokio::sync::Notify,
) -> anyhow::Result<()> {
    let mut request = url.into_client_request()?;
    request.headers_mut().insert("host", host.parse()?);
    let (socket, _) = tokio_tungstenite::connect_async(request).await?;
    let (mut out, mut input) = socket.split();
    let line = |message: &FromClient| Message::text(serde_json::to_string(message).unwrap());
    out.send(line(&FromClient::Hello {
        token: TOKEN.into(),
    }))
    .await?;
    let mut sent = Vec::new();
    let mut pieces = pairbench::wire::Pieces::default();
    loop {
        let message = tokio::select! {
            message = input.next() => message,
            () = again.notified() => {
                let (places, open) = {
                    let seen = seen.lock().unwrap();
                    let places = seen.copies.iter().map(|(id, (_, place))| (id.clone(), place.clone()));
                    (places.collect(), seen.open.clone())
                };
                out.send(line(&FromClient::Watch(places))).await?;
                for (id, what) in open {
                    if !sent.contains(&id) {
                        sent.push(id.clone());
                        out.send(line(&FromClient::Command { id, worker: "w".into(), what })).await?;
                    }
                }
                continue;
            }
        };
        let text = match message {
            Some(Ok(Message::Text(text))) => text.to_string(),
            Some(Ok(Message::Binary(piece))) => match pieces.add(&piece) {
                Some(text) => text?,
                None => continue,
            },
            _ => anyhow::bail!("the link broke"),
        };
        let mut seen = seen.lock().unwrap();
        match serde_json::from_str(&text)? {
            ToClient::List { workers, .. } => {
                seen.links += 1;
                seen.online = workers.get("w").is_some_and(|w| w.online);
                again.notify_one();
            }
            ToClient::Worker(worker) => seen.online = worker.online,
            ToClient::Step(step) => {
                let id = step.update.session.clone();
                let (copy, place) = seen
                    .copies
                    .get_mut(&id)
                    .expect("only what is watched comes");
                if step.is_old(place) {
                    continue;
                }
                assert!(step.fits(place), "nothing is left out");
                *place = step.end();
                assert!(copy.0.apply(step.update).is_some());
            }
            ToClient::Accepted(id) => seen.accepted.push(id),
            ToClient::Done { id, answer } => {
                seen.open.retain(|(open, _)| *open != id);
                seen.answers.insert(id, answer);
            }
            _ => {}
        }
    }
}

fn said(seen: &Seen, session: &str) -> Vec<String> {
    let Some((copy, _)) = seen.copies.get(session) else {
        return vec![];
    };
    let said = copy
        .0
        .items
        .iter()
        .filter_map(|(item, _)| match &item.body {
            Body::User(prompt) => Some(format!("> {}", prompt.text)),
            Body::Assistant { text } => Some(text.trim_end().to_owned()),
            Body::Notice { text, .. } => Some(format!("! {text}")),
            _ => None,
        });
    said.collect()
}

fn has(session: &str, wanted: &[String]) -> impl Fn(&Seen) -> Option<()> {
    move |seen| (said(seen, session) == wanted).then_some(())
}

struct World {
    root: tempfile::TempDir,
    dir: PathBuf,
    model: String,
    host: Running,
    address: std::net::SocketAddr,
    worker: Running,
    to_worker: Wire,
    to_clients: Wire,
}

// The servers and hooks of whoever runs this must not take part.
static HOME: LazyLock<tempfile::TempDir> = LazyLock::new(|| {
    let home = tempfile::tempdir().unwrap();
    // SAFETY: every test comes through here before it starts anything that reads it.
    unsafe {
        std::env::set_var("HOME", home.path());
        std::env::remove_var("XDG_CONFIG_HOME");
        std::env::remove_var("XDG_DATA_HOME");
    }
    home
});

async fn world() -> World {
    LazyLock::force(&HOME);
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("work");
    std::fs::create_dir(&dir).unwrap();
    let (host, address) = start_host(root.path(), 0).await;
    let (to_worker, to_clients) = (Wire::to(address).await, Wire::to(address).await);
    let model = model();
    let worker = start_worker(root.path(), &to_worker.url, &model);
    World {
        root,
        dir,
        model,
        host,
        address,
        worker,
        to_worker,
        to_clients,
    }
}

fn answered(asked: &str, count: usize) -> [String; 2] {
    [format!("> {asked}"), words(count).trim_end().to_owned()]
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_lost_or_doubled_while_links_break() {
    let world = world().await;
    let phones = [Phone::of(&world), Phone::of(&world)];
    phones[0]
        .until("the worker", |s| s.online.then_some(()))
        .await;
    let id = phones[0].create(&world.dir, "Скажи 300").await;
    phones[1].watch(&id);
    let breaking = async {
        let mut n = 0;
        loop {
            n += 1;
            tokio::time::sleep(Duration::from_millis(40 + n * 37 % 160)).await;
            if n % 3 == 0 {
                world.to_worker.cut()
            } else {
                world.to_clients.cut()
            }
        }
    };
    let talking = async {
        phones[1].submit(&id, "Теперь 200");
        phones[1]
            .until("the first message", |s| s.open.is_empty().then_some(()))
            .await;
        phones[0].submit(&id, "И ещё 100");
        let all = [
            answered("Скажи 300", 300),
            answered("Теперь 200", 200),
            answered("И ещё 100", 100),
        ];
        for phone in &phones {
            phone
                .until("the whole conversation", has(&id, &all.concat()))
                .await;
        }
    };
    tokio::select! {
        () = breaking => {}
        () = talking => {}
    }
    for phone in &phones {
        let links = phone.seen.lock().unwrap().links;
        assert!(links > 5, "the links did break: {links}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_hangs_holds_up_nobody() {
    let world = world().await;
    let phone = Phone::of(&world);
    phone.until("the worker", |s| s.online.then_some(())).await;
    for _ in 0..3 {
        phone.create(&world.dir, "Молчи").await;
    }
    let start = Instant::now();
    let id = phone.create(&world.dir, "Скажи 20").await;
    phone
        .until(
            "the answer beside them",
            has(&id, &answered("Скажи 20", 20)),
        )
        .await;
    assert!(
        start.elapsed() < Duration::from_secs(15),
        "{:?}",
        start.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_host_may_go_and_come_back() {
    let mut world = world().await;
    let phone = Phone::of(&world);
    phone.until("the worker", |s| s.online.then_some(())).await;
    let id = phone.create(&world.dir, "Скажи 400").await;
    phone
        .until("some of it", |s| (said(s, &id).len() == 2).then_some(()))
        .await;
    world.host.stop();
    phone.submit(&id, "Потом 50");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (host, _) = start_host(world.root.path(), world.address.port()).await;
    let all = [answered("Скажи 400", 400), answered("Потом 50", 50)].concat();
    phone.until("the whole conversation", has(&id, &all)).await;
    drop(host);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_cannot_take_the_session_of_another() {
    let world = world().await;
    let phone = Phone::of(&world);
    phone.until("the worker", |s| s.online.then_some(())).await;
    let id = phone.create(&world.dir, "Скажи 30").await;
    let first = answered("Скажи 30", 30);
    phone.until("the answer", has(&id, &first)).await;
    let head = phone
        .until("the head", |s| s.copies[&id].0.0.head.clone())
        .await;

    let hello = FromWorker::Hello {
        token: TOKEN.into(),
        worker: WorkerInfo {
            name: "thief".into(),
            ..WorkerInfo::default()
        },
    };
    let update = Update {
        session: id.clone(),
        head: Some(head),
        items: vec![],
        all: true,
    };
    let step = FromWorker::Step(Step {
        epoch: "thief".into(),
        from: 0,
        to: 1,
        update,
    });
    let url = format!("ws://{}/ws/worker", world.address);
    let (mut thief, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    for message in [hello, step] {
        let line = serde_json::to_string(&message).unwrap();
        thief.send(Message::text(line)).await.unwrap();
    }
    thief.send(Message::Close(None)).await.unwrap();
    while let Some(Ok(_)) = thief.next().await {}

    let other = Phone::of(&world);
    other.watch(&id);
    other.until("the conversation", has(&id, &first)).await;
    other.submit(&id, "Теперь 10");
    let all = [first, answered("Теперь 10", 10)].concat();
    other.until("the rest", has(&id, &all)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_conversation_outlives_the_worker() {
    let mut world = world().await;
    let phone = Phone::of(&world);
    phone.until("the worker", |s| s.online.then_some(())).await;
    let id = phone.create(&world.dir, "Скажи 30").await;
    phone
        .until("the answer", has(&id, &answered("Скажи 30", 30)))
        .await;
    phone
        .until("the end of the turn", |s| {
            let head = s.copies[&id].0.0.head.as_ref()?;
            (!head.meta.in_turn).then_some(())
        })
        .await;
    world.worker.stop();
    phone
        .until("the worker to go", |s| (!s.online).then_some(()))
        .await;

    let other = Phone::of(&world);
    other.watch(&id);
    other
        .until("the conversation", has(&id, &answered("Скажи 30", 30)))
        .await;
    let sent = other.submit(&id, "Теперь 10");
    other
        .until("the host to take it", |s| {
            s.accepted.contains(&sent).then_some(())
        })
        .await;
    let _worker = start_worker(world.root.path(), &world.to_worker.url, &world.model);
    let all = [answered("Скажи 30", 30), answered("Теперь 10", 10)].concat();
    for phone in [&phone, &other] {
        phone.until("the rest", has(&id, &all)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_waits_until_the_files_are_back() {
    let world = world().await;
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&world.dir)
        .status();
    assert!(git.unwrap().success());
    let file = world.dir.join("a.txt");
    std::fs::write(&file, "before").unwrap();
    let phone = Phone::of(&world);
    phone.until("the worker", |s| s.online.then_some(())).await;
    let id = phone.create(&world.dir, "Скажи 30").await;
    let rests = |s: &Seen| {
        let head = s.copies[&id].0.0.head.as_ref()?;
        (!head.meta.in_turn).then_some(())
    };
    let first = answered("Скажи 30", 30);
    phone.until("the answer", has(&id, &first)).await;
    phone.until("the end of the turn", rests).await;
    phone.submit(&id, "Скажи 5");
    let both = [first.clone(), answered("Скажи 5", 5)].concat();
    phone.until("the second answer", has(&id, &both)).await;
    phone.until("the end of the turn", rests).await;
    std::fs::write(&file, "after").unwrap();

    let item = {
        let seen = phone.seen.lock().unwrap();
        let mut items = seen.copies[&id].0.0.items.iter().map(|(item, _)| item);
        let second = items.find(|i| matches!(&i.body, Body::User(p) if p.text == "Скажи 5"));
        second.unwrap().id.clone()
    };
    let back = phone.order(What::Own(Own::Rewind {
        session: id.clone(),
        item,
        files: true,
    }));
    phone.submit(&id, "Теперь 10");
    let answer = |s: &Seen| s.answers.get(&back).cloned();
    assert_eq!(phone.until("the way back", answer).await, Ok(String::new()));
    let all = [first, answered("Теперь 10", 10)].concat();
    phone.until("the rest", has(&id, &all)).await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_sent_twice_is_carried_out_once() {
    let world = world().await;
    let phone = Phone::of(&world);
    phone.until("the worker", |s| s.online.then_some(())).await;
    let id = phone.create(&world.dir, "Скажи 5").await;
    phone
        .until("the answer", has(&id, &answered("Скажи 5", 5)))
        .await;
    world.to_worker.hold(true);
    phone.submit(&id, "Теперь 6");
    for _ in 0..5 {
        tokio::time::sleep(Duration::from_millis(60)).await;
        world.to_clients.cut();
    }
    world.to_worker.hold(false);
    let all = [answered("Скажи 5", 5), answered("Теперь 6", 6)].concat();
    phone.until("the answer", has(&id, &all)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    phone.until("nothing more", has(&id, &all)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn artifacts_stay_at_the_host_as_long_as_their_session() {
    let mut world = world().await;
    let phone = Phone::of(&world);
    phone.until("the worker", |s| s.online.then_some(())).await;
    let session = phone.create(&world.dir, "say 3").await;
    phone
        .until("the answer", has(&session, &answered("say 3", 3)))
        .await;
    let client = reqwest::Client::new();
    let base = format!("http://{}", world.address);
    let own = format!("{base}/api/artifacts/{session}/отчёт 1.html");
    let put = |key: &str, text: &str| client.put(&own).bearer_auth(key).body(text.to_owned());
    let status = put("wrong", "x").send().await.unwrap().status();
    assert_eq!(status, 422);
    // More than what the server takes for a usual request.
    for text in ["old".to_owned(), "new".repeat(1_000_000)] {
        let sent = put(TOKEN, &text).send().await.unwrap();
        assert_eq!(sent.status(), 200);
    }
    let ask = |path: &str, body: serde_json::Value| {
        let request = client.post(format!("{base}{path}")).bearer_auth(TOKEN);
        async move {
            let answer = request.json(&body).send().await.unwrap();
            answer.json::<serde_json::Value>().await.unwrap()["Ok"].clone()
        }
    };
    let offer = ask("/api/host", serde_json::json!({ "offer": "worker" })).await;
    let pair = serde_json::json!({ "kind": "worker", "code": offer["code"], "name": "other" });
    let other = ask("/api/pair", pair).await;
    let sent = put(other["key"].as_str().unwrap(), "x").send().await;
    assert_eq!(sent.unwrap().status(), 422, "a session of another worker");
    world.worker.stop();
    let list = || ask("/api/host", serde_json::json!({ "artifacts": session }));
    let all = list().await;
    assert_eq!(all.as_array().unwrap().len(), 1, "{all}");
    assert_eq!(all[0]["name"], "отчёт 1.html");
    let read = serde_json::json!({ "read": { "path": all[0]["path"], "from": 2_999_997 } });
    let read = serde_json::json!({ "of": { "session": session, "what": read } });
    assert_eq!(ask("/api/worker/w", read).await["data"], "bmV3");
    let ticket = serde_json::json!({ "ticket": {
        "worker": "w", "session": session, "path": all[0]["path"], "shared": true
    } });
    let ticket = ask("/api/host", ticket).await;
    let file = format!("{base}{}", ticket["path"].as_str().unwrap());
    let file = client.get(file).send().await.unwrap();
    assert_eq!(file.bytes().await.unwrap().len(), 3_000_000);

    world.worker = start_worker(world.root.path(), &world.to_worker.url, &world.model);
    let deleted = phone.command(Ask::To(session.clone(), Do::Delete));
    phone
        .until("the end of it", |seen| seen.answers.get(&deleted).cloned())
        .await
        .unwrap();
    let start = Instant::now();
    while list().await != serde_json::json!([]) {
        assert!(start.elapsed() < PATIENCE);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_learns_only_whether_a_secret_is_the_same() {
    let world = world().await;
    let client = reqwest::Client::new();
    let ask = async |body: serde_json::Value| {
        let request = client.post(format!("http://{}/api/host", world.address));
        let answer = request.bearer_auth(TOKEN).json(&body).send().await.unwrap();
        answer.json::<serde_json::Value>().await.unwrap()["Ok"].clone()
    };
    let secret = serde_json::json!({ "value": "s3cret", "give": true });
    ask(serde_json::json!({ "set_secret": ["KEY", secret] })).await;
    for (name, value, same) in [
        ("KEY", "s3cret", true),
        ("KEY", "s3cre", false),
        ("OTHER", "s3cret", false),
    ] {
        let body = serde_json::json!({ "same_secret": [name, value] });
        assert_eq!(ask(body).await, same, "{name} {value}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pasted_secret_takes_nothing_from_another_project() {
    let world = world().await;
    let client = reqwest::Client::new();
    let ask = async |body: serde_json::Value| {
        let request = client.post(format!("http://{}/api/host", world.address));
        let answer = request.bearer_auth(TOKEN).json(&body).send().await.unwrap();
        answer.json::<serde_json::Value>().await.unwrap()["Ok"].clone()
    };
    let add = |name: &str, value: &str, project: &str, replace: bool| {
        let secret = serde_json::json!({ "value": value, "give": true, "projects": [project] });
        serde_json::json!({ "add_secrets": [[name, secret, replace]] })
    };
    for turn in 0..20 {
        let name = format!("KEY_{turn}");
        let (one, two) = (
            add(&name, "one", "/a", false),
            add(&name, "two", "/b", false),
        );
        let (one, two) = tokio::join!(ask(one), ask(two));
        let (one, two) = (one == serde_json::json!([]), two == serde_json::json!([]));
        assert!(one != two);
    }
    for (value, project, replace, kept) in [
        ("one", "/a", false, true),
        ("one", "/a", false, true),
        ("two", "/a", false, false),
        ("one", "/b", false, false),
        ("two", "/b", true, false),
        ("two", "/a", true, true),
        ("two", "/a", false, true),
    ] {
        let said = ask(add("KEY", value, project, replace)).await;
        assert_eq!(
            said == serde_json::json!([]),
            kept,
            "{value} {project} {replace}"
        );
    }
    let shared = serde_json::json!({ "value": "all", "sites": ["old.host"], "header": "", "give": false, "projects": [] });
    ask(serde_json::json!({ "set_secret": ["SHARED", shared] })).await;
    let same = ask(add("SHARED", "all", "/a", false)).await;
    assert_eq!(same, serde_json::json!([]));
    let other = ask(add("SHARED", "new", "/a", true)).await;
    assert_eq!(other, serde_json::json!(["SHARED"]));

    let mut both = add("FREE", "one", "/a", false);
    let second = add("KEY", "three", "/a", false)["add_secrets"][0].clone();
    both["add_secrets"].as_array_mut().unwrap().push(second);
    assert_eq!(ask(both).await, serde_json::json!(["KEY"]));
    let free = serde_json::json!({ "same_secret": ["FREE", "one"] });
    assert_eq!(ask(free).await, false, "a key was kept without its message");
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_stay_outside() {
    let world = world().await;
    let address = world.address;
    let ask = |path: &str, origin: &str, host: &str| {
        let mut request = format!("ws://{address}{path}")
            .into_client_request()
            .unwrap();
        if !origin.is_empty() {
            request
                .headers_mut()
                .insert("origin", origin.parse().unwrap());
        }
        if !host.is_empty() {
            request.headers_mut().insert("host", host.parse().unwrap());
        }
        tokio_tungstenite::connect_async(request)
    };
    let own = format!("http://{address}");
    assert!(ask("/ws/client", &own, "").await.is_ok());
    assert!(ask("/ws/client", "https://evil.example", "").await.is_err());
    // The name of another page, pointed at this computer.
    assert!(
        ask("/ws/client", "http://evil.example", "evil.example")
            .await
            .is_err()
    );
    assert!(ask("/ws/worker", &own, "").await.is_err());

    let (mut socket, _) = ask("/ws/client", "", "").await.unwrap();
    let hello = serde_json::to_string(&FromClient::Hello {
        token: "wrong".into(),
    })
    .unwrap();
    socket.send(Message::text(hello)).await.unwrap();
    let answer = socket.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(answer.contains("refused"), "{answer}");
    assert!(!matches!(socket.next().await, Some(Ok(Message::Text(_)))));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "measures; run it alone"]
async fn many_sessions_and_clients() {
    let world = world().await;
    let phones: Vec<_> = (0..5).map(|_| Phone::of(&world)).collect();
    phones[0]
        .until("the worker", |s| s.online.then_some(()))
        .await;
    let mut ids = Vec::new();
    for _ in 0..20 {
        ids.push(phones[0].create(&world.dir, "Скажи 1500").await);
    }
    phones
        .iter()
        .for_each(|phone| ids.iter().for_each(|id| phone.watch(id)));
    let mut times = Vec::new();
    for _ in 0..50 {
        let start = Instant::now();
        let id = phones[1].command(Ask::To(ids[0].clone(), Do::Unread(false)));
        phones[1]
            .until("the answer", |s| s.accepted.contains(&id).then_some(()))
            .await;
        times.push(start.elapsed());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    times.sort();
    println!(
        "accepted: median {:?}, 95 % {:?}, worst {:?}",
        times[25], times[47], times[49]
    );
    for id in &ids {
        for phone in &phones {
            phone
                .until("every answer", has(id, &answered("Скажи 1500", 1500)))
                .await;
        }
    }
}
