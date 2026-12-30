//! A window without a window: what it asks the server, and what its copy looks like then.
//! Everything runs twice, inside the process and over lines of JSON, as to another computer.

use debil_core::config::{Agent, Backend};
use debil_core::event::{Answer, Body, Level, Mode, TurnEnd};
use debil_core::rules::RuleStore;
use debil_core::runtime::Runtime;
use debil_core::server::{
    Ask, Back, Client, Do, NewSession, News, Own, Parts, Place, Queued, Sessions, Setup, Tally,
    Told,
};
use debil_core::session::{Remember, Session, Switch, When};
use debil_core::store::Store;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc::UnboundedReceiver, oneshot};

fn main() {
    // The servers and hooks of whoever runs this must not take part.
    let home = tempfile::tempdir().unwrap();
    // SAFETY: nothing else runs yet.
    unsafe {
        std::env::set_var("HOME", home.path());
        for name in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
            std::env::remove_var(name);
        }
    }
    the_list_knows_who_is_where();
    let filter = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    let filter = filter.unwrap_or_default();
    type Test = (&'static str, fn(Desk));
    let tests: &[Test] = &[
        ("a_conversation_and_what_is_left_of_it", a_conversation_and_what_is_left_of_it),
        ("the_queue_goes_on_without_a_window", the_queue_goes_on_without_a_window),
        ("only_so_many_work_at_once", only_so_many_work_at_once),
        ("a_question_is_answered_by_the_copy", a_question_is_answered_by_the_copy),
        ("copies_side_chats_and_the_end_of_them", copies_side_chats_and_the_end_of_them),
        ("a_worktree_comes_and_goes", a_worktree_comes_and_goes),
        (
            "what_cannot_be_sent_comes_back",
            what_cannot_be_sent_comes_back,
        ),
        ("another_agent_takes_over", another_agent_takes_over),
        ("a_talk_goes_back", a_talk_goes_back),
    ];
    let runs = tests.iter().flat_map(|test| [(test, false), (test, true)]);
    let runs = runs.filter(|((name, _), _)| name.contains(&filter));
    let runs = runs.map(|((name, test), lines)| {
        let test = *test;
        (name, lines, std::thread::spawn(move || test(desk(lines))))
    });
    let failed = runs.collect::<Vec<_>>().into_iter().filter_map(|(name, lines, run)| {
        let (way, failed) = (if lines { "over lines" } else { "inside" }, run.join().is_err());
        println!("test {name} {way} ... {}", if failed { "FAILED" } else { "ok" });
        failed.then_some(())
    });
    let failed = failed.count();
    assert_eq!(failed, 0, "tests that failed");
}

/// A model that says what it is told to, when it is told to.
struct Mock {
    url: String,
    say: Sender<&'static str>,
    asked: Receiver<String>,
}

fn mock() -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let ((say, says), (tell, asked)) = (channel::<&str>(), channel());
    let says = Arc::new(Mutex::new(says));
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let (says, tell) = (says.clone(), tell.clone());
            std::thread::spawn(move || talk(stream, &says, &tell));
        }
    });
    Mock { url, say, asked }
}

fn talk(mut stream: TcpStream, says: &Mutex<Receiver<&str>>, tell: &Sender<String>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut line, mut size, mut post) = (String::new(), 0, None);
    while reader.read_line(&mut line).unwrap_or(0) > 2 {
        post.get_or_insert(line.starts_with("POST"));
        if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
            size = n.trim().parse().unwrap();
        }
        line.clear();
    }
    if post != Some(true) {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n");
        return;
    }
    let mut body = vec![0; size];
    reader.read_exact(&mut body).unwrap();
    let _ = tell.send(String::from_utf8(body).unwrap());
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
    let _ = stream.write_all(head.as_bytes());
    let Ok(answer) = says.lock().unwrap().recv() else { return };
    let mut chunk = |delta: serde_json::Value, end: Option<&str>| {
        let chunk = serde_json::json!({"choices": [{"index": 0, "delta": delta, "finish_reason": end}]});
        let _ = write!(stream, "data: {chunk}\n\n");
    };
    match answer.strip_prefix("$ ") {
        Some(command) => {
            let args = serde_json::json!({"command": command}).to_string();
            let call = serde_json::json!({"index": 0, "id": "c1", "type": "function",
                "function": {"name": "bash", "arguments": args}});
            chunk(serde_json::json!({"tool_calls": [call]}), Some("tool_calls"));
        }
        None => {
            // Bit by bit, as a model does.
            for part in answer.split_inclusive(' ') {
                chunk(serde_json::json!({"content": part}), None);
            }
            chunk(serde_json::json!({}), Some("stop"));
        }
    }
    let _ = write!(stream, "data: [DONE]\n\n");
}

/// The part of a window that this is about.
struct Desk {
    client: Client,
    told: UnboundedReceiver<Told>,
    sessions: HashMap<String, Session>,
    /// The newest one is the first.
    order: Vec<String>,
    news: Vec<News>,
    tallies: HashMap<String, Tally>,
    answers: HashMap<u64, Result<String, String>>,
    mock: Mock,
    dir: PathBuf,
    root: PathBuf,
    runtime: Arc<Runtime>,
    lines: bool,
    _folder: Option<tempfile::TempDir>,
}

const PATIENCE: Duration = Duration::from_secs(10);

fn git(dir: &Path, args: &[&str]) {
    let run = std::process::Command::new("git").args(args).current_dir(dir).output();
    let run = run.unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
}

fn open(root: &Path, lines: bool) -> (Client, UnboundedReceiver<Told>, Arc<Runtime>) {
    let runtime = Arc::new(Runtime::new());
    let start = Instant::now();
    // A git that another test has only just forked holds the lock of the last store for a moment.
    let store = loop {
        match Store::open(root.join("data")) {
            Err(_) if start.elapsed() < PATIENCE => std::thread::sleep(Duration::from_millis(2)),
            store => break store.unwrap(),
        }
    };
    let parts = Parts {
        store: Arc::new(store),
        rules: Arc::new(RuleStore::load(root.join("rules.json"))),
        runtime: runtime.clone(),
    };
    let (client, told) = Client::here(parts, lines);
    (client, told, runtime)
}

fn desk(lines: bool) -> Desk {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let dir = root.join("work");
    std::fs::create_dir(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.name", "a"]);
    git(&dir, &["config", "user.email", "a@b"]);
    std::fs::write(dir.join("a.txt"), "one\n").unwrap();
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-qm", "first"]);
    let (client, told, runtime) = open(&root, lines);
    let mut desk = Desk {
        client,
        told,
        sessions: HashMap::new(),
        order: vec![],
        news: vec![],
        tallies: HashMap::new(),
        answers: HashMap::new(),
        mock: mock(),
        dir,
        root,
        runtime,
        lines,
        _folder: Some(folder),
    };
    desk.setup(0);
    desk
}

impl Desk {
    fn setup(&mut self, most: usize) {
        let agent = Agent {
            id: "mock".into(),
            name: "Mock".into(),
            backend: Backend::OpenAi,
            base_url: self.mock.url.clone(),
            model: Some("m".into()),
            enabled: true,
            ..Agent::default()
        };
        self.client.tell(Ask::Setup(Setup {
            agents: vec![
                Agent {
                    id: "other".into(),
                    name: "Other".into(),
                    ..agent.clone()
                },
                agent,
            ],
            keys: ["mock", "other"]
                .map(|id| (id.to_string(), "secret".to_string()))
                .into(),
            spend_limit: None,
            tell_edits: true,
            most,
        }));
    }

    fn hear(&mut self, told: Told) {
        match told {
            Told::Start(start) => {
                for update in start.sessions {
                    self.order.push(update.session.clone());
                    self.sessions.insert(update.session.clone(), Session::copy(update));
                }
            }
            Told::Session { update, .. } => match self.sessions.get_mut(&update.session) {
                Some(copy) => assert!(copy.follow(*update), "nothing gets lost on the way"),
                None => {
                    self.order.insert(0, update.session.clone());
                    self.sessions.insert(update.session.clone(), Session::copy(*update));
                }
            },
            Told::Gone(id) => {
                self.sessions.remove(&id);
                self.order.retain(|known| *known != id);
            }
            Told::Tally { session, tally, .. } => drop(self.tallies.insert(session, tally)),
            Told::News(news) => self.news.push(news),
            Told::Answer(number, answer) => {
                self.client.settle(number, answer.clone());
                self.answers.insert(number, answer);
            }
            Told::Spaces(_) | Told::Automations(_) => {}
        }
    }

    /// Listens until something is so.
    #[track_caller]
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            match self.told.try_recv() {
                Ok(told) => self.hear(told),
                Err(_) if start.elapsed() < PATIENCE => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(_) => panic!(
                    "{what} did not happen (lines: {}): {:?} {:?}",
                    self.lines,
                    self.news,
                    self.sessions.values().map(|s| &s.items).collect::<Vec<_>>()
                ),
            }
        }
    }

    #[track_caller]
    fn ask(&mut self, ask: Ask) -> Result<String, String> {
        let answer = self.client.ask(ask);
        self.answer(answer)
    }

    #[track_caller]
    fn answer(&mut self, mut answer: oneshot::Receiver<Result<String, String>>) -> Result<String, String> {
        let start = Instant::now();
        loop {
            if let Ok(answer) = answer.try_recv() {
                return answer;
            }
            assert!(start.elapsed() < PATIENCE, "no answer");
            match self.told.try_recv() {
                Ok(told) => self.hear(told),
                Err(_) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    }

    fn to(&self, id: &str, what: Do) {
        self.client.tell(Ask::To(id.into(), what));
    }

    fn submit(&self, id: &str, text: &str, when: When) {
        let prompt = text.into();
        self.to(id, Do::Submit { prompt, when, terminal: None });
    }

    fn draft(&self) -> NewSession {
        NewSession {
            dir: self.dir.clone(),
            agent: "mock".into(),
            ..NewSession::default()
        }
    }

    #[track_caller]
    fn create(&mut self, text: &str) -> String {
        let new = Box::new(self.draft());
        let id = self.ask(Ask::Create(new, text.into())).unwrap();
        assert!(self.sessions.contains_key(&id), "the copy is there before the answer");
        id
    }

    fn ended(&self, id: &str) -> usize {
        let ended = |n: &&News| matches!(n, News::Ended(own) if own == id);
        self.news.iter().filter(ended).count()
    }

    fn said(&self, id: &str) -> Vec<String> {
        let items = self.sessions[id].items.iter();
        let said = items.filter_map(|i| match &i.body {
            Body::User(prompt) => Some(format!("> {}", prompt.text)),
            Body::Assistant { text } => Some(text.clone()),
            _ => None,
        });
        said.collect()
    }

    fn messages(&self) -> Vec<String> {
        let texts = self.news.iter().filter_map(|n| match n {
            News::Message(_, text) => Some(text.clone()),
            _ => None,
        });
        texts.collect()
    }

    /// Quits, and starts again with what was saved.
    fn restart(self) -> Self {
        self.client.quit();
        self.runtime.shutdown();
        drop((self.client, self.told, self.runtime));
        let (client, told, runtime) = open(&self.root, self.lines);
        let mut desk = Desk {
            client,
            told,
            runtime,
            sessions: HashMap::new(),
            order: vec![],
            news: vec![],
            tallies: HashMap::new(),
            answers: HashMap::new(),
            ..self
        };
        desk.setup(0);
        let first = desk.told.blocking_recv().expect("it begins with everything");
        assert!(matches!(first, Told::Start(_)));
        desk.hear(first);
        desk
    }
}

fn a_conversation_and_what_is_left_of_it(mut desk: Desk) {
    let id = desk.create("Say hello");
    desk.until("the turn", |d| d.sessions[&id].is_running());
    desk.until("the news", |d| d.news.contains(&News::Began(id.clone())));
    let asked = desk.mock.asked.recv_timeout(PATIENCE).unwrap();
    assert!(asked.contains("Say hello"));
    std::fs::write(desk.dir.join("a.txt"), "one\ntwo\n").unwrap();
    desk.mock.say.send("Hello to all of you").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    assert_eq!(desk.said(&id), ["> Say hello", "Hello to all of you"]);
    let meta = desk.sessions[&id].meta.clone();
    assert_eq!(meta.last_end, Some(TurnEnd::Completed));
    // Nobody was looking at it.
    assert!(meta.unread && desk.news.contains(&News::Attention(id.clone())));
    desk.until("the count", |d| d.tallies.get(&id).is_some_and(|t| t.added == 1));
    desk.until("the note of the files", |d| {
        let turns = &d.sessions[&id].meta.turns.list;
        turns.len() == 1 && format!("{turns:?}").matches("Some").count() == 3
    });
    desk.client.tell(Ask::Looking(HashSet::from([id.clone()])));
    desk.to(&id, Do::Unread(false));
    desk.submit(&id, "Again, KEY=@secret:KEY", When::Next);
    let asked = desk.mock.asked.recv_timeout(PATIENCE).unwrap();
    assert!(asked.contains("Never write the mention itself"));
    desk.mock.say.send("Hello again").unwrap();
    desk.until("the second end", |d| d.ended(&id) == 2);
    assert_eq!(desk.said(&id)[2], "> Again, KEY=@secret:KEY");
    assert!(!desk.sessions[&id].meta.unread);
    desk.to(&id, Do::Rename("Greetings".into()));
    desk.until("the name", |d| d.sessions[&id].title() == "Greetings");

    let mut desk = desk.restart();
    assert_eq!(desk.order, std::slice::from_ref(&id));
    // The transcript only comes once somebody looks.
    assert_eq!(desk.sessions[&id].items.len(), 0);
    assert_eq!(desk.sessions[&id].preview().as_deref(), Some("Hello again"));
    desk.to(&id, Do::Open);
    desk.until("the transcript", |d| d.said(&id).len() == 4);
    assert_eq!(desk.sessions[&id].title(), "Greetings");
}

fn the_queue_goes_on_without_a_window(mut desk: Desk) {
    let id = desk.create("one");
    for text in ["two", "three", "four"] {
        desk.submit(&id, text, When::Next);
    }
    desk.until("the queue", |d| d.sessions[&id].meta.queue.len() == 3);
    let queued = |at: usize, text: &str| Queued { at, text: text.into() };
    // The person saw it at another place, but means this one.
    desk.to(&id, Do::Unqueue(queued(0, "three")));
    desk.to(&id, Do::Edit(Some(queued(1, "four"))));
    desk.until("the edit", |d| d.sessions[&id].editing() == Some(1));
    desk.mock.say.send("1").unwrap();
    // While it is edited, others move up.
    desk.until("the next message", |d| d.sessions[&id].editing() == Some(0));
    desk.submit(&id, "4", When::Place(1));
    desk.until("the change", |d| d.sessions[&id].editing().is_none());
    desk.mock.say.send("2").unwrap();
    desk.mock.say.send("3").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    assert_eq!(desk.said(&id), ["> one", "1", "> two", "2", "> 4", "3"]);
    // One is stopped, and the rest waits.
    desk.submit(&id, "five", When::Next);
    desk.submit(&id, "six", When::Next);
    desk.until("the queue", |d| d.sessions[&id].meta.queue.len() == 1);
    while !desk.mock.asked.recv_timeout(PATIENCE).unwrap().contains("five") {}
    desk.to(&id, Do::Stop);
    desk.until("the stop", |d| !d.sessions[&id].is_running());
    assert!(desk.sessions[&id].meta.queue_paused);
    desk.until("the news", |d| d.news.contains(&News::Halted(id.clone())));
    // The answer to the one that was stopped goes nowhere.
    desk.mock.say.send("late").unwrap();
    desk.to(&id, Do::ResumeQueue);
    desk.mock.say.send("6").unwrap();
    desk.until("the end", |d| d.said(&id).last().is_some_and(|t| t == "6"));
}

fn only_so_many_work_at_once(mut desk: Desk) {
    desk.setup(1);
    let one = desk.create("one");
    desk.until("the first", |d| d.sessions[&one].is_running());
    let two = desk.create("two");
    desk.until("the second waits", |d| d.sessions[&two].meta.held);
    assert!(!desk.sessions[&two].is_running());
    let three = desk.create("three");
    desk.until("the third waits", |d| d.sessions[&three].meta.held);
    desk.to(&three, Do::StopAll);
    desk.until("the stop", |d| !d.sessions[&three].meta.held);
    desk.mock.say.send("1").unwrap();
    desk.mock.say.send("2").unwrap();
    desk.until("the end", |d| d.ended(&two) == 1);
    assert!(!desk.sessions[&two].meta.held && desk.sessions[&two].meta.queue.is_empty());
    assert_eq!(desk.said(&two).last().unwrap(), "2");
    let stopped = &desk.sessions[&three];
    assert!(!stopped.is_running() && stopped.meta.queue.len() == 1);
}

fn a_question_is_answered_by_the_copy(mut desk: Desk) {
    let id = desk.create("Run it");
    desk.mock.say.send("$ touch made").unwrap();
    desk.until("the question", |d| !d.sessions[&id].requests.is_empty());
    desk.until("the news", |d| d.news.contains(&News::Attention(id.clone())));
    assert!(!desk.dir.join("made").exists());
    let request = desk.sessions[&id].requests[0].id.clone();
    desk.to(&id, Do::Answer {
        request,
        answer: Answer::Allow { command: None },
        remember: Remember::Session,
    });
    desk.until("the answer", |d| d.sessions[&id].requests.is_empty());
    desk.mock.say.send("Done").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    assert!(desk.dir.join("made").exists());
    // What the person takes back is as it was before the message.
    let snapshots = desk.sessions[&id].meta.snapshots.clone();
    let tree = snapshots.values().next().unwrap().clone();
    desk.to(&id, Do::PutBack(Back::Folders(vec![(desk.dir.clone(), tree)])));
    let put = |n: &News| matches!(n, News::PutBack(_, Level::Info, text, undo, false)
        if text == "1 file was put back." && undo.len() == 1);
    desk.until("the way back", |d| d.news.iter().any(put));
    assert!(!desk.dir.join("made").exists());
}

fn copies_side_chats_and_the_end_of_them(mut desk: Desk) {
    let id = desk.create("Say hello");
    desk.mock.say.send("Hello").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    let copy = desk.ask(Ask::To(id.clone(), Do::Duplicate)).unwrap();
    let side = desk.ask(Ask::To(id.clone(), Do::SideChat)).unwrap();
    assert_eq!(desk.order, [side.clone(), copy.clone(), id.clone()]);
    assert_eq!(desk.said(&copy), desk.said(&id));
    assert_eq!(desk.sessions[&copy].title(), "Say hello (copy)");
    let meta = &desk.sessions[&side].meta;
    assert!(meta.side && meta.mode == Mode::Ask && meta.parent.as_ref() == Some(&id));
    // The side chat goes with it, the copy does not.
    desk.to(&id, Do::Delete);
    desk.until("the end of both", |d| d.order == [copy.clone()]);
    let gone = desk.root.join("data/sessions").join(&id);
    desk.until("the files", |_| !gone.exists());
    assert!(desk.ask(Ask::To("nobody".into(), Do::Duplicate)).is_err());
}

fn a_worktree_comes_and_goes(mut desk: Desk) {
    std::fs::write(desk.dir.join("b.txt"), "new\n").unwrap();
    let new = NewSession { place: Place::NewWorktree, ..desk.draft() };
    let id = desk.ask(Ask::Create(Box::new(new), "Fix it".into())).unwrap();
    desk.mock.say.send("Fixed").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    let meta = desk.sessions[&id].meta.clone();
    let tree = meta.worktree.unwrap();
    assert!(tree.path.exists() && meta.cwd == tree.path && tree.origin == desk.dir);
    let notice = |i: &debil_core::event::Item| matches!(&i.body, Body::Notice { text, .. }
        if text.contains("without 1 uncommitted change"));
    assert!(desk.sessions[&id].items.iter().any(notice));
    desk.client.tell(Ask::TakeWorktree(tree.clone(), None, true));
    desk.until("the way back", |d| d.sessions[&id].meta.cwd == d.dir);
    assert!(!tree.path.exists() && desk.sessions[&id].meta.worktree.is_none());
    desk.until("the visit", |d| d.news.contains(&News::Visit(d.dir.clone())));
    desk.until("the message", |d| d.messages().iter().any(|t| t.starts_with("Worktree removed.")));
}

fn what_cannot_be_sent_comes_back(mut desk: Desk) {
    let id = desk.create("Say hello");
    desk.mock.say.send("Hello").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    desk.client.tell(Ask::Setup(Setup::default()));
    desk.submit(&id, "Are you there?", When::Next);
    let back = News::Unsent(id.clone(), "Are you there?".into());
    desk.until("the message", |d| d.news.contains(&back));
    assert!(desk.messages()[0].contains("is no longer set up"));
    assert!(!desk.sessions[&id].is_running());
    let new = NewSession { dir: desk.dir.join("missing"), ..desk.draft() };
    desk.setup(0);
    let error = desk.ask(Ask::Create(Box::new(new), "x".into())).unwrap_err();
    assert!(error.contains("missing"), "{error}");
    assert_eq!(desk.order.len(), 1);
}

fn another_agent_takes_over(mut desk: Desk) {
    let switch = |desk: &Desk, id: &str, agent: &str| {
        let to = Switch {
            agent: agent.into(),
            model: (agent == "other").then(|| "m".into()),
            effort: (agent == "other").then(|| "high".into()),
        };
        desk.client.own(Own::Switch {
            session: id.into(),
            to,
        });
    };
    let asked = |desk: &Desk| desk.mock.asked.recv_timeout(PATIENCE).unwrap();
    let id = desk.create("Mend the door");
    desk.mock.say.send("The door is mended").unwrap();
    desk.until("the end", |d| d.ended(&id) == 1);
    assert!(!asked(&desk).contains("earlier_conversation"));

    // It can be taken back, and a message that is on its way still goes to the old one.
    switch(&desk, &id, "other");
    desk.until("the wish", |d| d.sessions[&id].meta.switch.is_some());
    switch(&desk, &id, "mock");
    desk.until("the change of mind", |d| {
        d.sessions[&id].meta.switch.is_none()
    });
    desk.submit(&id, "Paint it", When::Next);
    desk.until("the turn", |d| d.sessions[&id].is_running());
    switch(&desk, &id, "other");
    desk.submit(&id, "Now the window", When::Now);
    desk.until("the queue", |d| d.sessions[&id].meta.queue.len() == 1);
    assert_eq!(desk.sessions[&id].meta.agent, "mock");
    assert!(!asked(&desk).contains("earlier_conversation"));

    desk.mock.say.send("Painted").unwrap();
    let told = asked(&desk);
    for kept in [
        "earlier_conversation",
        "Mend the door",
        "The door is mended",
        "Painted",
        "Now the window",
    ] {
        assert!(told.contains(kept), "{kept}: {told}");
    }
    assert_eq!(told.matches("Now the window").count(), 1, "{told}");
    assert!(told.contains(r#""reasoning_effort":"high""#), "{told}");
    desk.until("the new agent", |d| d.sessions[&id].meta.agent == "other");
    assert!(desk.sessions[&id].meta.handoff.is_some());
    desk.mock.say.send("The window too").unwrap();
    desk.until("the end", |d| d.ended(&id) == 2);
    let meta = &desk.sessions[&id].meta;
    assert!(meta.handoff.is_none() && meta.switch.is_none() && meta.past.contains_key("mock"));
    let notice = |i: &debil_core::event::Item| {
        matches!(&i.body, Body::Notice { text, .. }
        if text == "Mock handed over to Other")
    };
    assert!(desk.sessions[&id].items.iter().any(notice));
    // The person sees what they wrote, without the history.
    assert!(desk.said(&id).contains(&"> Now the window".to_owned()));

    // Once it has answered, it is not told again.
    desk.submit(&id, "Thanks", When::Next);
    assert_eq!(asked(&desk).matches("<earlier_conversation>").count(), 1);
}

fn a_talk_goes_back(mut desk: Desk) {
    let id = desk.create("Mend the door");
    for (count, (answer, next)) in [("Mended", Some("Paint it crimson")), ("Painted", None)]
        .into_iter()
        .enumerate()
    {
        desk.mock.say.send(answer).unwrap();
        desk.until("the end", |d| d.ended(&id) == count + 1);
        if let Some(next) = next {
            desk.submit(&id, next, When::Next);
        }
    }
    let is_red = |i: &&debil_core::event::Item| matches!(&i.body, Body::User(p) if p.text == "Paint it crimson");
    let red = desk.sessions[&id]
        .items
        .iter()
        .find(is_red)
        .unwrap()
        .id
        .clone();
    let back = |desk: &mut Desk| {
        let answer = desk.client.ask_own(Own::Rewind {
            session: id.clone(),
            item: red.clone(),
            files: true,
        });
        desk.answer(answer)
    };
    let other = desk.create("Work beside it");
    desk.until("the other one", |d| d.sessions[&other].is_running());
    assert!(back(&mut desk).unwrap_err().contains("in the same folder"));
    assert!(desk.sessions[&id].items.iter().any(|i| i.id == red));
    desk.mock.say.send("Done").unwrap();
    desk.until("the end", |d| d.ended(&other) == 1);
    let away = desk.dir.with_extension("away");
    std::fs::rename(&desk.dir, &away).unwrap();
    back(&mut desk).unwrap_err();
    assert!(desk.sessions[&id].items.iter().any(|i| i.id == red));
    std::fs::rename(&away, &desk.dir).unwrap();
    while desk.mock.asked.try_recv().is_ok() {}
    back(&mut desk).unwrap();
    assert!(!desk.sessions[&id].items.iter().any(|i| i.id == red));
    assert_eq!(
        desk.sessions[&id]
            .items
            .iter()
            .filter(|i| matches!(i.body, Body::User(_)))
            .count(),
        1
    );

    desk.submit(&id, "Paint it blue", When::Next);
    let told = desk.mock.asked.recv_timeout(PATIENCE).unwrap();
    for kept in [
        "earlier_conversation",
        "Mend the door",
        "Mended",
        "Paint it blue",
    ] {
        assert!(told.contains(kept), "{kept}: {told}");
    }
    assert!(
        !told.contains("crimson") && !told.contains("Painted"),
        "{told}"
    );
    desk.mock.say.send("Blue").unwrap();
    desk.until("the end", |d| {
        d.said(&id).iter().any(|line| line.contains("Blue"))
    });
    assert!(!desk.said(&id).iter().any(|line| line.contains("crimson")));
}

fn the_list_knows_who_is_where() {
    let empty = Sessions::default();
    assert_eq!(empty.busy("a", &["/x".into()]), None);
    assert!(empty.rivals("a").is_empty() && empty.is_empty());
}
