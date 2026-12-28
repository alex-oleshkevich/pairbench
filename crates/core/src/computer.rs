//! The screen, mouse and keyboard of this computer as a tool for agents.
//!
//! What moves the mouse lives in the app, behind [`Desktop`]. Here is who may use it and when.

use crate::event::{Mode, Tool, ToolKind};
use crate::provider::SessionSpec;
use crate::rules::{Effect, Subject};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::watch;

pub const NAME: &str = "computer";
/// What rules call it: `Tool(Computer)`.
pub const SUBJECT: &str = "Computer";
pub const QUESTION: &str = "Use this computer?";
/// Asked in every mode and whatever the rules say.
pub const AGAIN: &str = "You stopped the agent. May it use this computer again?";
const TERMINAL: &str = "Type this into a terminal?";
const LIMITED: &str = "It may only use this program, through the names of its buttons and fields: ";
const REASON: &str = "It sees the whole screen, and clicks and types in any program that is open, also where you are signed in.";
/// Another agent has to be idle this long before the next one may take the mouse.
const TURN: Duration = Duration::from_secs(20);

pub trait Desktop: Send + Sync {
    /// Does one thing and returns text and maybe a picture as a data address. Ends early once
    /// `stop` is set or the person interferes. May block.
    fn act(&self, args: &Value, stop: &AtomicBool) -> Result<(String, Option<String>)>;
    /// Whether the person took the mouse or pressed Escape since the last action. Asking makes it
    /// forget. May block.
    fn is_taken_over(&self) -> bool;
    /// What this action would type into a terminal, where it is a command. May block.
    fn typed_command(&self, args: &Value) -> Option<String>;
    /// The only program that may be used, if there is a limit.
    fn limit(&self) -> Option<String> {
        None
    }
    /// Gives back what the system lent it. May block.
    fn let_go(&self) {}
    /// How the person takes it, in a sentence.
    fn how_to_stop(&self) -> &'static str;
}

#[derive(Default)]
struct State {
    /// The switch in the settings.
    on: bool,
    /// Sessions the person took the computer away from. They have to ask before they go on.
    stopped: HashSet<String>,
    /// Who used it last, and when.
    last: Option<(String, Instant)>,
    /// The person talked to it since, for which they used the mouse too.
    spoken: bool,
    /// Ends the action that is under way.
    halt: Option<Arc<AtomicBool>>,
}

#[derive(Debug, PartialEq)]
pub enum Gate {
    /// The rules decide.
    Open,
    /// Only the person can answer this.
    Ask(&'static str),
    Closed,
}

pub struct Computer {
    desktop: Arc<dyn Desktop>,
    state: Mutex<State>,
    changed: watch::Sender<()>,
}

/// Whether an action changes nothing.
pub fn only_looks(action: &str) -> bool {
    matches!(action, "screenshot" | "list" | "read" | "wait")
}

pub fn definition() -> Value {
    let string = |description: &str| json!({ "type": "string", "description": description });
    let number = |description: &str| json!({ "type": "number", "description": description });
    json!({ "type": "function", "function": {
        "name": NAME,
        "description": "Use the user's own computer: see the screen, move the mouse, type. Only for programs that \
            no other tool reaches; use browser for web pages and files or commands for the rest. Start with \
            read: it lists the buttons and fields of a program with numbers, and click, type and scroll take \
            such a number as `element`. That is cheaper and surer than a picture. Where a program names \
            nothing, use screenshot; x and y are pixels of the newest picture, and such actions answer with a \
            new one. The user can take the mouse back at any time.",
        "parameters": { "type": "object", "properties": {
            "action": { "type": "string", "enum": ["read", "screenshot", "list", "click", "move", "drag", "scroll", "type", "press", "wait"] },
            "program": string("For read: the program, if not the one in front"),
            "element": { "type": "integer", "description": "Number from the newest read, for click, type and scroll" },
            "x": number("For click, move, drag and scroll"),
            "y": number("For click, move, drag and scroll"),
            "to_x": number("For drag"), "to_y": number("For drag"),
            "button": { "type": "string", "enum": ["left", "right", "middle"] },
            "count": { "type": "integer", "description": "2 for a double click" },
            "down": { "type": "integer", "description": "Notches to scroll, negative for up" },
            "text": string("For type"),
            "key": string("For press, such as Enter, ctrl+s or alt+F4"),
            "seconds": number("For wait, at most 10"),
            "screen": { "type": "integer", "description": "Number of the screen from list, 1 if left out" }
        }, "required": ["action"] }
    } })
}

/// The card for one call of the tool.
pub fn card(args: &Value) -> Tool {
    let action = args["action"].as_str().unwrap_or_default();
    let about = match (
        args["text"].as_str().or(args["key"].as_str()),
        &args["x"],
        &args["y"],
    ) {
        (Some(text), ..) => text.to_owned(),
        (None, Value::Number(x), Value::Number(y)) => format!("{x}, {y}"),
        _ => args["program"].as_str().unwrap_or_default().to_owned(),
    };
    let about = match args["element"].as_u64() {
        Some(element) => format!("element {element} {about}"),
        None => about,
    };
    Tool {
        name: "Computer".into(),
        title: format!("{action} {about}").trim().to_owned(),
        tool: ToolKind::Other,
        input: args.clone(),
        ..Tool::default()
    }
}

impl Computer {
    pub fn new(desktop: Arc<dyn Desktop>) -> Arc<Self> {
        Arc::new(Self {
            desktop,
            state: Mutex::default(),
            changed: watch::channel(()).0,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What the person reads before saying yes.
    pub fn detail(&self, args: &Value) -> String {
        let stop = self.desktop.how_to_stop();
        let reason = match self.desktop.limit() {
            Some(program) => format!("{LIMITED}{program}."),
            None => REASON.to_owned(),
        };
        format!("{}\n\n{reason} {stop}", card(args).title)
    }

    pub fn is_on(&self) -> bool {
        self.state().on
    }

    /// Takes effect at once, also for agents that are at work.
    pub fn switch(&self, on: bool) {
        let mut state = self.state();
        state.on = on;
        state.stopped.clear();
        if on {
            return;
        }
        if let Some(halt) = &state.halt {
            halt.store(true, Ordering::Relaxed);
        }
        let desktop = self.desktop.clone();
        std::thread::spawn(move || desktop.let_go());
    }

    /// The person said yes to [`AGAIN`].
    pub fn allow(&self, session: &str) {
        self.state().stopped.remove(session);
    }

    /// The person talks to this agent, for which they use the mouse too.
    pub fn resume(&self, session: &str) {
        let mut state = self.state();
        if state.last.as_ref().is_some_and(|(who, _)| who == session) {
            state.spoken = true;
        }
    }

    /// Changes when an agent begins to use the computer or is stopped.
    pub fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// The session that uses the computer now, or did a moment ago.
    pub fn user(&self) -> Option<String> {
        let state = self.state();
        let fresh = |at: &Instant| state.halt.is_some() || at.elapsed() < TURN;
        let last = state.last.as_ref().filter(|(_, at)| fresh(at));
        last.map(|(who, _)| who.clone())
    }

    /// Takes the computer away from whoever uses it. They have to ask before they go on.
    pub fn stop(&self) {
        let mut state = self.state();
        if let Some(halt) = state.halt.take() {
            halt.store(true, Ordering::Relaxed);
        }
        if let Some((who, _)) = state.last.take() {
            state.stopped.insert(who);
        }
        drop(state);
        self.changed.send_replace(());
    }

    pub fn is_stopped(&self, session: &str) -> bool {
        self.state().stopped.contains(session)
    }

    /// The command this action would type into a terminal, which rules for commands are about.
    async fn typed_command(&self, args: &Value) -> Option<String> {
        if !matches!(args["action"].as_str(), Some("type" | "press")) {
            return None;
        }
        let (desktop, args) = (self.desktop.clone(), args.clone());
        let work = tokio::task::spawn_blocking(move || desktop.typed_command(&args));
        work.await.ok().flatten()
    }

    /// What stands before an action, apart from the rules for the computer itself.
    pub async fn gate(&self, spec: &SessionSpec, mode: Mode, args: &Value) -> Gate {
        let typed = self.typed_command(args).await;
        let rule = typed.map(|command| spec.rule(&Subject::Exec(command)));
        match rule {
            Some(Some(Effect::Deny)) => Gate::Closed,
            _ if self.is_stopped(&spec.session) => Gate::Ask(AGAIN),
            Some(Some(Effect::Ask)) => Gate::Ask(TERMINAL),
            Some(None) if mode != Mode::Bypass => Gate::Ask(TERMINAL),
            _ => Gate::Open,
        }
    }

    pub async fn act(&self, session: &str, args: &Value) -> Result<(String, Option<String>)> {
        let action = args["action"].as_str().unwrap_or_default();
        // Whoever had it before leaves the mouse somewhere, which is no sign from the person.
        let same = {
            let mut state = self.state();
            if !state.on {
                bail!("The user has switched this off in the settings.");
            }
            if state.stopped.contains(session) && !only_looks(action) {
                bail!("The user stopped you meanwhile. Say what you were about to do.");
            }
            let other = state.last.as_ref().filter(|(who, _)| who != session);
            if other.is_some_and(|(_, at)| state.halt.is_some() || at.elapsed() < TURN) {
                bail!("Another agent is using the computer right now. Wait and try again.");
            }
            let same = state.last.as_ref().is_some_and(|(who, _)| who == session);
            let same = !std::mem::take(&mut state.spoken) && same;
            state.last = Some((session.into(), Instant::now()));
            same
        };
        let (desktop, call) = (self.desktop.clone(), args.clone());
        let looks = only_looks(action);
        // Nobody waits for the action any more once this future is dropped, so it has to end.
        let stop = InUse(self, Arc::default());
        let stopped = stop.1.clone();
        self.state().halt = Some(stopped.clone());
        self.changed.send_replace(());
        let work = tokio::task::spawn_blocking(move || {
            let before = desktop.is_taken_over() && same;
            let result = (!before || looks).then(|| desktop.act(&call, &stopped));
            // Also while it was at work.
            (before || desktop.is_taken_over(), result)
        });
        let (taken, result) = work.await?;
        drop(stop);
        let mut state = self.state();
        // Somebody pressed the button for that meanwhile.
        let taken = taken || state.stopped.contains(session) && !looks;
        if taken {
            // A look goes through, but the next click has to ask.
            state.stopped.insert(session.into());
            if !looks {
                state.last = None;
                bail!(
                    "The user took the mouse or pressed Escape, so this was not finished. They want \
                     to stop you: say what you were about to do. If you go on, they are asked \
                     again. Take a new screenshot then."
                );
            }
        }
        if let Some((_, at)) = &mut state.last {
            *at = Instant::now();
        }
        result.unwrap_or_else(|| bail!("Nothing was done."))
    }
}

struct InUse<'a>(&'a Computer, Arc<AtomicBool>);

impl Drop for InUse<'_> {
    fn drop(&mut self) {
        self.1.store(true, Ordering::Relaxed);
        let mut state = self.0.state();
        state.halt.take_if(|halt| Arc::ptr_eq(halt, &self.1));
        drop(state);
        self.0.changed.send_replace(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Pretend(AtomicBool);

    impl Desktop for Pretend {
        fn act(&self, args: &Value, stop: &AtomicBool) -> Result<(String, Option<String>)> {
            while args["text"] == "forever" && !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok((args["action"].to_string(), None))
        }

        fn typed_command(&self, _: &Value) -> Option<String> {
            None
        }

        fn is_taken_over(&self) -> bool {
            self.0.swap(false, Ordering::Relaxed)
        }

        fn how_to_stop(&self) -> &'static str {
            ""
        }
    }

    #[tokio::test]
    async fn moving_the_mouse_takes_the_computer_back() {
        let desktop = Arc::new(Pretend::default());
        let computer = Computer::new(desktop.clone());
        computer.switch(true);
        let (click, look) = (
            json!({ "action": "click" }),
            json!({ "action": "screenshot" }),
        );
        // The mouse was moved long before the agent came.
        desktop.0.store(true, Ordering::Relaxed);
        assert!(computer.act("a", &click).await.is_ok());
        desktop.0.store(true, Ordering::Relaxed);
        assert!(computer.act("a", &click).await.is_err());
        assert!(computer.is_stopped("a"));

        // Neither a message nor another answer gives it back.
        computer.resume("a");
        assert!(computer.is_stopped("a"));
        assert!(computer.act("a", &click).await.is_err());
        computer.allow("a");
        assert!(computer.act("a", &click).await.is_ok());
        // Whoever answers or sends a message moves the mouse for it.
        computer.resume("a");
        desktop.0.store(true, Ordering::Relaxed);
        assert!(computer.act("a", &click).await.is_ok());

        // A look in between does not make it forget.
        desktop.0.store(true, Ordering::Relaxed);
        assert!(computer.act("a", &look).await.is_ok());
        assert!(computer.is_stopped("a"));

        // One agent at a time.
        assert!(computer.act("b", &click).await.is_err());
        assert!(!computer.is_stopped("b"));
    }

    #[tokio::test]
    async fn the_button_takes_it_away_in_the_middle_of_an_action() {
        let computer = Computer::new(Arc::new(Pretend::default()));
        computer.switch(true);
        assert_eq!(computer.user(), None);
        let endless = json!({ "action": "type", "text": "forever" });
        let press = async {
            while computer.user().is_none() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(computer.user().as_deref(), Some("a"));
            computer.stop();
        };
        let (done, ()) = tokio::join!(computer.act("a", &endless), press);
        assert!(done.is_err() && computer.is_stopped("a"));
        assert_eq!(computer.user(), None);
        // Another agent has not been told to stop.
        let click = json!({ "action": "click" });
        assert!(computer.act("b", &click).await.is_ok());
        computer.allow("a");
        assert!(!computer.is_stopped("a"));
    }

    #[test]
    fn a_card_names_the_element() {
        let title = |args| card(&args).title;
        assert_eq!(title(json!({ "action": "click", "element": 3 })), "click element 3");
        assert_eq!(title(json!({ "action": "read", "program": "gedit" })), "read gedit");
    }

    #[tokio::test]
    async fn stop_ends_an_action_that_is_under_way() {
        let computer = Computer::new(Arc::new(Pretend::default()));
        computer.switch(true);
        let endless = json!({ "action": "type", "text": "forever" });
        let work = tokio::time::timeout(Duration::from_millis(50), computer.act("a", &endless));
        assert!(work.await.is_err());
        // The runtime would wait here for a thread that never ends.
    }
}
