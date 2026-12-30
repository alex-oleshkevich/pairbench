use crate::doing::Doing;
use crate::hub::{Hub, Told, Want};
use crate::keys::Keys;
use crate::request;
use crate::session_menu::two_lines;
use crate::settings::secret_form;
use crate::theme::palette;
use crate::ui::{self, bytes, icon, muted, plain, quiet, solid, visible};
use crate::words::{fill, t};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{Datelike as _, Days, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone as _};
use debil_core::event::{AgentOption, Mode, ModelInfo, Prompt};
use debil_core::server::{Do, Own, Queued};
use debil_core::session::{Switch, When};
use debil_core::store::{Team, Tuning};
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{
    Escape, IndentInline, Input, InputEvent, InputState, MoveDown, MoveUp, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::look::{Mention, Of, Query};
use pairbench::tidy;
use pairbench::wire::{AgentInfo, What};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

const PART: usize = 192 * 1024;
pub fn modes() -> [(Mode, &'static str, &'static str); 5] {
    [
        (
            Mode::Ask,
            t("Только отвечает"),
            t("Файлы не меняет, команды не запускает"),
        ),
        (
            Mode::Plan,
            t("Планирует"),
            t("Только читает и предлагает план"),
        ),
        (
            Mode::Code,
            t("Правит сам"),
            t("Файлы меняет сам, о командах спрашивает"),
        ),
        (
            Mode::Smart,
            t("Работает сам"),
            t("Спрашивает только о рискованном"),
        ),
        (Mode::Bypass, t("Полный доступ"), t("Без вопросов")),
    ]
}

pub fn effort_name(effort: &str) -> &str {
    match effort {
        "minimal" => t("минимум"),
        "low" => t("мало"),
        "medium" => t("средне"),
        "high" => t("много"),
        "xhigh" => t("очень много"),
        "max" => t("максимум"),
        "ultra" => t("предельно"),
        "persistent" => t("пока не получится"),
        other => other,
    }
}

fn fast_name(fast: &str) -> String {
    match fast {
        "fast" => t("Быстрый режим, дороже").into(),
        "priority" => t("Вне очереди, дороже").into(),
        other => other.into(),
    }
}

pub fn model_name(model: &ModelInfo) -> String {
    match model.description.split_once('·') {
        Some((first, _)) if model.id == "default" => fill("{0} (по умолчанию)", &[&first.trim()]),
        _ => model.name.clone(),
    }
}

#[derive(Clone, Default)]
struct Draft {
    text: String,
    editing: Option<Queued>,
    was: (String, Vec<Attached>),
    files: Vec<Attached>,
    rewriting: Option<Rewriting>,
}

#[derive(Clone)]
struct Rewriting {
    item: String,
    files: bool,
    was: (String, Vec<Attached>),
}

#[derive(Default)]
struct Drafts(HashMap<String, Draft>);

impl Global for Drafts {}

#[derive(Default)]
struct Plan {
    asked: u64,
    what: Option<(u64, String)>,
    problem: Option<SharedString>,
}

/// The messages that are to be sent later, as the workers told of them.
#[derive(Default)]
pub struct Planned(HashMap<String, Plan>);

impl Global for Planned {}

/// Asks for the message of a session that waits for its time, or changes it: an empty text
/// takes it back. True if the worker did it.
pub fn later(
    hub: &Entity<Hub>,
    session: &str,
    what: Option<(u64, String)>,
    cx: &mut App,
) -> Task<bool> {
    let hub = hub.read(cx);
    let Some(worker) = hub.rows.get(session).map(|row| row.worker.clone()) else {
        return Task::ready(false);
    };
    let query = Query::Later {
        session: session.into(),
        what,
    };
    let answer = hub.api.worker::<Option<(u64, String)>>(&worker, query);
    let plan = cx
        .default_global::<Planned>()
        .0
        .entry(session.into())
        .or_default();
    plan.asked += 1;
    let (asked, session) = (plan.asked, session.to_owned());
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| {
            let done = answer.is_ok();
            let plan = cx.default_global::<Planned>().0.entry(session).or_default();
            if plan.asked == asked {
                match answer {
                    Ok(what) => (plan.what, plan.problem) = (what, None),
                    Err(error) => plan.problem = Some(error.to_string().into()),
                }
            }
            done
        })
    })
}

pub fn waiting(session: &str, cx: &App) -> Option<(u64, String)> {
    let what = cx.try_global::<Planned>()?.0.get(session)?.what.as_ref()?;
    (what.0 > debil_core::store::now()).then(|| what.clone())
}

pub fn later_problem(session: &str, cx: &App) -> Option<SharedString> {
    cx.try_global::<Planned>()?.0.get(session)?.problem.clone()
}

#[derive(Clone)]
struct Attached {
    id: u64,
    name: String,
    size: usize,
    done: usize,
    path: Option<String>,
    image: bool,
    error: Option<SharedString>,
}

fn next_id() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed)
}

fn joined(old: &str, text: &str) -> String {
    match old.trim().is_empty() {
        true => text.to_owned(),
        false => format!("{}\n\n{text}", old.trim_end()),
    }
}

/// The path in a line of the context that stands for an attached file.
fn kept_file(part: &str) -> Option<&str> {
    let path = &part[part.find(": /")? + 2..];
    let (id, _) = path.rsplit('/').next()?.split_once('-')?;
    let ours = id.len() == 8 && id.bytes().all(|b| b.is_ascii_alphanumeric());
    (ours && !part.contains('\n') && path.contains("/files/")).then_some(path)
}

pub fn carried_names(prompt: &Prompt) -> Vec<String> {
    carried(prompt).into_iter().map(|file| file.name).collect()
}

/// The attachments of a message, as the box had them.
fn carried(prompt: &Prompt) -> Vec<Attached> {
    let file = |path: &str, image| {
        let name = path.rsplit('/').next().unwrap_or(path);
        let own = name.split_once('-').filter(|(id, _)| id.len() == 8);
        Attached {
            id: next_id(),
            name: own.map_or(name, |(_, name)| name).to_owned(),
            size: 0,
            done: 0,
            path: Some(path.to_owned()),
            image,
            error: None,
        }
    };
    let images = prompt.images.iter();
    let images = images.map(|path| file(&path.to_string_lossy(), true));
    // The files come first in the context; what follows is read anew from the text.
    let others = prompt.context.split("\n\n").map_while(kept_file);
    images.chain(others.map(|path| file(path, false))).collect()
}

pub fn unplan(hub: &Entity<Hub>, session: &str, cx: &mut App) {
    let was = waiting(session, cx).map(|(_, text)| text);
    let done = later(hub, session, Some((0, String::new())), cx);
    let (hub, session) = (hub.clone(), session.to_owned());
    cx.spawn(async move |cx| {
        if done.await
            && let Some(text) = was.filter(|text| text != "Continue.")
        {
            cx.update(|cx| {
                give_back(&session, &text.into(), cx);
                hub.update(cx, |_, cx| cx.emit(Told::Back(session)));
            });
        }
    })
    .detach();
}

/// Puts a message that was not sent into the draft of its session.
pub fn give_back(session: &str, prompt: &Prompt, cx: &mut App) {
    let drafts = cx.default_global::<Drafts>();
    let draft = drafts.0.entry(session.into()).or_default();
    let text = match &prompt.goal {
        Some(goal) => format!("/goal {goal}"),
        None => prompt.text.clone(),
    };
    if !draft.text.contains(&text) {
        draft.text = joined(&draft.text, &text);
    }
    for file in carried(prompt) {
        if !draft.files.iter().any(|old| old.path == file.path) {
            draft.files.push(file);
        }
    }
}

pub fn written(session: &str, cx: &App) -> bool {
    let drafts = cx.try_global::<Drafts>();
    let draft = drafts.and_then(|drafts| drafts.0.get(session));
    draft.is_some_and(|draft| !draft.text.trim().is_empty())
}

enum Source {
    File(PathBuf),
    Bytes(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq)]
struct Hint {
    icon: IconName,
    label: String,
    about: String,
    insert: String,
}

/// The `@…` or `/…` that is being typed before the cursor, or nothing.
fn typed(text: &str, cursor: usize) -> &str {
    let before = text.get(..cursor).unwrap_or(text);
    let word = before
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or_default();
    let command = word.starts_with('/') && before.trim_start() == word;
    if command || word.starts_with('@') {
        word
    } else {
        ""
    }
}

fn mentioned(text: &str) -> Vec<String> {
    let ids = text.split("@session:").skip(1).map(|rest| {
        let own = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        rest.chars().take_while(|c| own(*c)).collect::<String>()
    });
    ids.filter(|id| !id.is_empty()).collect()
}

/// What `@terminal`, `@pr` and `@pr:12` in a message stand for, with the words themselves.
fn asked_for(text: &str) -> Vec<(&str, Mention)> {
    let mut found: Vec<(&str, Mention)> = Vec::new();
    for word in text.split_whitespace() {
        let word = word.trim_start_matches(['(', '«', '"']);
        let word = word.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        let what = match word {
            "@terminal" => Mention::Terminal,
            "@pr" => Mention::Pull(None),
            _ => match word.strip_prefix("@pr:").and_then(|n| n.parse().ok()) {
                Some(number) => Mention::Pull(Some(number)),
                None => continue,
            },
        };
        if !found.iter().any(|(own, _)| *own == word) {
            found.push((word, what));
        }
    }
    found
}

fn prompt_of(text: &str, images: Vec<PathBuf>, context: Vec<String>) -> Prompt {
    let trimmed = text.trim();
    let goal = trimmed
        .strip_prefix("/goal")
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map(|rest| rest.trim_start().to_owned())
        .filter(|rest| !rest.is_empty());
    Prompt {
        text: goal.clone().unwrap_or_else(|| trimmed.to_owned()),
        images,
        context: context.join("\n\n"),
        goal,
    }
}

/// `ЧЧ:ММ` of today, or `ДД.ММ ЧЧ:ММ`, which is of the next year if this one has passed.
fn parse_time(text: &str, now: NaiveDateTime) -> Option<NaiveDateTime> {
    let clock = |text: &str| NaiveTime::parse_from_str(text, "%H:%M").ok();
    let Some((date, time)) = text.trim().split_once(' ') else {
        return Some(now.date().and_time(clock(text.trim())?));
    };
    let (day, month) = date.split_once('.')?;
    let (day, month) = (day.parse().ok()?, month.parse().ok()?);
    let time = clock(time.trim())?;
    let at = |year| Some(NaiveDate::from_ymd_opt(year, month, day)?.and_time(time));
    at(now.year())
        .filter(|at| *at > now)
        .or_else(|| at(now.year() + 1))
}

fn second(time: NaiveDateTime) -> Option<u64> {
    let time = Local.from_local_datetime(&time).earliest()?;
    u64::try_from(time.timestamp()).ok()
}

fn times() -> Vec<(&'static str, u64)> {
    let now = debil_core::store::now();
    let today = Local::now().date_naive();
    let at = |days, hour| {
        let day = today.checked_add_days(Days::new(days))?;
        second(day.and_hms_opt(hour, 0, 0)?)
    };
    let all = [
        (t("Через час"), Some(now + 3600)),
        (t("Сегодня вечером"), at(0, 19)),
        (t("Завтра в 9"), at(1, 9)),
    ];
    let all = all.into_iter().filter_map(|(label, at)| Some((label, at?)));
    all.filter(|(_, at)| *at > now).collect()
}

pub fn compact() -> Do {
    Do::Submit {
        prompt: "/compact".into(),
        when: When::Next,
        terminal: None,
    }
}

pub struct Composer {
    session: String,
    hub: Entity<Hub>,
    input: Entity<TextareaState>,
    own_time: Entity<InputState>,
    doing: Entity<Doing>,
    keys: Entity<Keys>,
    files: Vec<Attached>,
    hints: Vec<Hint>,
    chosen: usize,
    /// The text for which the person closed the suggestions.
    dismissed: Option<SharedString>,
    seen: (SharedString, usize),
    names: Option<Vec<String>>,
    asking_names: bool,
    /// Asked anew each time `@` is typed.
    terminal: Option<bool>,
    time_problem: bool,
    /// A cold conversation goes on as it is, not compacted.
    whole: bool,
    rewinding: bool,
    reached: bool,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for Composer {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Composer {
    pub fn new(
        session: String,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft = cx
            .default_global::<Drafts>()
            .0
            .get(&session)
            .cloned()
            .unwrap_or_default();
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(2, 14)
                .submit_on_enter(true)
                .placeholder(t("Напишите агенту"));
            input.set_value(draft.text.clone(), window, cx);
            let end = draft.text.len();
            input.set_selected_range(end..end, cx);
            input
        });
        let own_time = cx.new(|cx| InputState::new(window, cx).placeholder(t("ДД.ММ ЧЧ:ММ")));
        let doing = cx.new(|cx| Doing::new(session.clone(), hub.clone(), cx));
        let keys = cx.new(|cx| Keys::new(session.clone(), hub.clone(), input.clone(), cx));
        let focus = input.focus_handle(cx);
        let subscriptions =
            vec![
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter {
                            shift: false,
                            secondary,
                        } => match this.hints.get(this.chosen).cloned() {
                            Some(hint) => this.take(hint, window, cx),
                            None => this.send(*secondary, window, cx),
                        },
                        InputEvent::Change => {
                            this.keep(cx);
                            cx.notify();
                        }
                        _ => {}
                    }
                }),
                cx.observe(&input, |this, input, cx| {
                    let input = input.read(cx);
                    let now = (input.value(), input.cursor());
                    if now != this.seen {
                        this.seen = now;
                        this.chosen = 0;
                        this.suggest(cx);
                        cx.notify();
                    }
                }),
                cx.on_blur(&focus, window, |this, _, cx| {
                    this.hints.clear();
                    cx.notify();
                }),
                cx.subscribe_in(
                    &hub,
                    window,
                    |this, _, told: &Told, window, cx| match told {
                        Told::Head(session) if *session == this.session => cx.notify(),
                        Told::Back(session) if *session == this.session => this.restore(window, cx),
                        Told::List => this.listed(cx),
                        Told::Want(Want::Rewrite {
                            session,
                            item,
                            files,
                            prompt,
                        }) if *session == this.session => {
                            this.rewrite(item.clone(), *files, prompt, window, cx)
                        }
                        _ => {}
                    },
                ),
                cx.observe_global::<Planned>(|_, cx| cx.notify()),
            ];
        later(&hub, &session, None, cx).detach();
        let seen = (input.read(cx).value(), input.read(cx).cursor());
        Self {
            session,
            hub,
            input,
            own_time,
            doing,
            keys,
            files: draft.files,
            hints: vec![],
            chosen: 0,
            dismissed: None,
            seen,
            names: None,
            asking_names: false,
            terminal: None,
            time_problem: false,
            whole: false,
            rewinding: false,
            reached: true,
            _subscriptions: subscriptions,
        }
    }

    fn listed(&mut self, cx: &mut Context<Self>) {
        let hub = self.hub.read(cx);
        let worker = hub.worker_of(&self.session);
        let reached = hub.online && worker.is_some_and(|worker| worker.online);
        if reached && !self.reached {
            later(&self.hub, &self.session, None, cx).detach();
        }
        self.reached = reached;
        cx.notify();
    }

    fn rewriting(&self, cx: &App) -> Option<Rewriting> {
        let drafts = cx.try_global::<Drafts>()?;
        drafts.0.get(&self.session)?.rewriting.clone()
    }

    fn set_rewriting(&mut self, rewriting: Option<Rewriting>, cx: &mut Context<Self>) {
        let drafts = cx.default_global::<Drafts>();
        drafts.0.entry(self.session.clone()).or_default().rewriting = rewriting;
    }

    fn rewrite(
        &mut self,
        item: String,
        files: bool,
        prompt: &Prompt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_queued(window, cx);
        let was = match self.rewriting(cx) {
            Some(old) => old.was,
            None => (self.input.read(cx).value().to_string(), self.files.clone()),
        };
        self.set_rewriting(Some(Rewriting { item, files, was }), cx);
        self.files = carried(prompt);
        self.write(prompt.text.clone(), window, cx);
        self.input.focus_handle(cx).focus(window, cx);
    }

    fn keep_as_it_was(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rewriting) = self.rewriting(cx) else {
            return;
        };
        self.set_rewriting(None, cx);
        let (text, files) = rewriting.was;
        self.files = files;
        self.write(text, window, cx);
        self.input.focus_handle(cx).focus(window, cx);
    }

    fn queued(&self, cx: &App) -> Option<Queued> {
        let drafts = cx.try_global::<Drafts>()?;
        drafts.0.get(&self.session)?.editing.clone()
    }

    fn leave_queued(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.queued(cx).is_none() {
            return;
        }
        self.tell(Do::Edit(None), cx);
        self.editing(None, cx);
        let drafts = cx.default_global::<Drafts>();
        let draft = drafts.0.entry(self.session.clone()).or_default();
        let (text, files) = std::mem::take(&mut draft.was);
        self.files = files;
        self.write(text, window, cx);
        self.input.focus_handle(cx).focus(window, cx);
    }

    pub fn insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let new = joined(&self.input.read(cx).value(), text);
        self.write(new, window, cx);
        self.input.focus_handle(cx).focus(window, cx);
    }

    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let drafts = cx.default_global::<Drafts>();
        let draft = drafts.0.get(&self.session).cloned().unwrap_or_default();
        for file in draft.files {
            if !self.files.iter().any(|old| old.path == file.path) {
                self.files.push(file);
            }
        }
        self.write(draft.text, window, cx);
    }

    fn write(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let end = text.len();
        self.input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.set_selected_range(end..end, cx);
        });
        self.keep(cx);
        cx.notify();
    }

    fn keep(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        let ready = self.files.iter().filter(|file| file.path.is_some());
        let files = ready.cloned().collect();
        let drafts = cx.default_global::<Drafts>();
        let draft = drafts.0.entry(self.session.clone()).or_default();
        (draft.text, draft.files) = (text, files);
    }

    fn editing(&mut self, what: Option<Queued>, cx: &mut Context<Self>) {
        let drafts = cx.default_global::<Drafts>();
        drafts.0.entry(self.session.clone()).or_default().editing = what;
    }

    fn tell(&mut self, what: Do, cx: &mut Context<Self>) {
        let session = self.session.clone();
        self.hub.update(cx, |hub, cx| hub.tell(&session, what, cx));
    }

    fn suggest(&mut self, cx: &mut Context<Self>) {
        self.hints.clear();
        let input = self.input.read(cx);
        let value = input.value();
        let word = typed(&value, input.cursor()).to_owned();
        if !word.starts_with('@') {
            self.terminal = None;
        }
        if word.is_empty() || self.dismissed.as_ref() == Some(&value) {
            return;
        }
        let wanted = word[1..].to_lowercase();
        let hub = self.hub.read(cx);
        if word.starts_with('/') {
            let goal = ("goal", t("Работать, пока условие не выполнено"));
            let head = hub.head(&self.session);
            let agents = head.into_iter().flat_map(|head| &head.agent_commands);
            let agents = agents.map(|c| {
                let about = match c.id.as_str() {
                    "clear" => t("Начать разговор заново"),
                    "compact" => t("Сжать разговор: останется пересказ"),
                    _ => c.description.as_str(),
                };
                (c.id.as_str(), about)
            });
            let agents = agents.filter(|(id, _)| *id != goal.0);
            let all = std::iter::once(goal).chain(agents);
            let found = all.filter(|(id, _)| id.to_lowercase().contains(&wanted));
            let mut found: Vec<_> = found.collect();
            let first = ["goal", "compact", "clear"];
            found.sort_by_key(|(id, _)| first.iter().position(|own| own == id).unwrap_or(3));
            self.hints = found
                .into_iter()
                .take(12)
                .map(|(id, about)| Hint {
                    icon: IconName::Play,
                    label: format!("/{id}"),
                    about: about.into(),
                    insert: format!("/{id} "),
                })
                .collect();
            return;
        }
        let names = self.names.as_deref().unwrap_or_default();
        let base = |name: &str| name.rsplit('/').next().unwrap_or(name).to_owned();
        let mut found: Vec<(bool, usize, &String)> = names
            .iter()
            .filter(|name| name.to_lowercase().contains(&wanted))
            .map(|name| {
                (
                    !base(name).to_lowercase().starts_with(&wanted),
                    name.len(),
                    name,
                )
            })
            .collect();
        found.sort();
        let pull = hub
            .rows
            .get(&self.session)
            .and_then(|row| row.pull.as_ref());
        let mentions = [
            (
                self.terminal == Some(true),
                IconName::SquareTerminal,
                t("Терминал"),
                "terminal",
            ),
            (
                pull.is_some(),
                IconName::GitPullRequest,
                "Pull request",
                "pr",
            ),
        ];
        let mentions = mentions.into_iter().filter(|(there, _, label, word)| {
            *there && (word.contains(&wanted) || label.to_lowercase().contains(&wanted))
        });
        self.hints = mentions
            .map(|(_, icon, label, word)| Hint {
                icon,
                label: label.into(),
                about: format!("@{word}"),
                insert: format!("@{word} "),
            })
            .collect();
        self.hints
            .extend(found.into_iter().take(9).map(|(_, _, name)| Hint {
                icon: IconName::File,
                label: base(name),
                about: name.clone(),
                insert: format!("@{name} "),
            }));
        if let Some(worker) = hub.rows.get(&self.session).map(|row| row.worker.clone()) {
            let sessions = hub.rows.values().filter(|row| {
                row.id != self.session
                    && row.worker == worker
                    && row.title.to_lowercase().contains(&wanted)
            });
            self.hints.extend(sessions.take(4).map(|row| Hint {
                icon: IconName::MessageSquare,
                label: ui::said_title(&row.title),
                about: t("Сессия").into(),
                insert: format!("@session:{} ", row.id),
            }));
            let api = hub.api.clone();
            if self.terminal.is_none() {
                self.terminal = Some(false);
                let query = Query::Terminals(self.session.clone());
                let live = api.worker::<Vec<serde_json::Value>>(&worker, query);
                crate::hub::when_done(live, cx, |this, live, cx| {
                    if live.is_ok_and(|live| !live.is_empty()) && this.terminal.is_some() {
                        this.terminal = Some(true);
                        this.suggest(cx);
                    }
                });
            }
            if self.names.is_none() && !self.asking_names {
                self.asking_names = true;
                let files = api.session::<Vec<String>>(&worker, &self.session, None, Of::Files);
                crate::hub::when_done(files, cx, |this, files, cx| {
                    this.asking_names = false;
                    this.names = files.ok();
                    if this.names.is_some() {
                        this.suggest(cx);
                    }
                });
            }
        }
    }

    fn take(&mut self, hint: Hint, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let (value, end) = (input.value(), input.cursor());
        let start = end - typed(&value, end).len();
        let text = format!("{}{}{}", &value[..start], hint.insert, &value[end..]);
        let after = start + hint.insert.len();
        self.hints.clear();
        self.input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.set_selected_range(after..after, cx);
        });
        self.keep(cx);
        self.input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn loading(&self) -> bool {
        self.files
            .iter()
            .any(|file| file.path.is_none() && file.error.is_none())
    }

    fn can_send(&self, cx: &App) -> bool {
        let empty = self.input.read(cx).value().trim().is_empty() && self.files.is_empty();
        !empty && !self.loading()
    }

    /// The message as the box has it now, what it names asked of the worker, and what was not told.
    fn prompt(&self, cx: &App) -> impl Future<Output = (Prompt, Vec<String>)> + use<> {
        let text = self.input.read(cx).value().to_string();
        let ready = self
            .files
            .iter()
            .filter_map(|file| Some((file, file.path.as_ref()?)));
        let (mut images, mut context) = (vec![], vec![]);
        for (file, path) in ready {
            if file.image {
                images.push(PathBuf::from(path));
            } else {
                context.push(fill("Приложен файл {0}: {1}", &[&file.name, &path]));
            }
        }
        let hub = self.hub.read(cx);
        let worker = hub.rows.get(&self.session).map(|row| row.worker.clone());
        let history: Vec<_> = worker
            .iter()
            .flat_map(|worker| {
                let ids = mentioned(&text).into_iter();
                ids.map(move |id| hub.api.worker::<String>(worker, Query::History(id)))
            })
            .collect();
        let named: Vec<_> = worker
            .iter()
            .flat_map(|worker| {
                let named = asked_for(&text).into_iter();
                named.map(move |(word, what)| {
                    let session = self.session.clone();
                    let query = Query::Mention { session, what };
                    (word.to_owned(), hub.api.worker::<String>(worker, query))
                })
            })
            .collect();
        async move {
            let mut missing = vec![];
            for line in history {
                if let Ok(line) = line.await {
                    context.push(line);
                }
            }
            for (word, told) in named {
                match told.await {
                    Ok(told) => context.push(told),
                    Err(error) => missing.push(fill("{0} не приложено: {1}", &[&word, &error])),
                }
            }
            (prompt_of(&text, images, context), missing)
        }
    }

    pub fn send(&mut self, now: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_send(cx) || self.rewinding {
            return;
        }
        self.stored(window, cx, move |this, window, cx| {
            this.send_stored(now, window, cx)
        });
    }

    fn send_stored(&mut self, now: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_send(cx) {
            return;
        }
        let prompt = self.prompt(cx);
        let Some(rewriting) = self.rewriting(cx) else {
            return self.deliver(prompt, now, false, window, cx);
        };
        let items = self.hub.read(cx).items(&self.session);
        if !items.iter().any(|(item, _)| item.id == rewriting.item) {
            return self.deliver(prompt, now, true, window, cx);
        }
        let Some(row) = self.hub.read(cx).rows.get(&self.session) else {
            return;
        };
        let worker = row.worker.clone();
        let what = What::Own(Own::Rewind {
            session: self.session.clone(),
            item: rewriting.item,
            files: rewriting.files,
        });
        self.rewinding = true;
        let answer = self.hub.update(cx, |hub, _| hub.ask(&worker, what));
        let own = cx.entity();
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.rewinding = false;
                match answer {
                    Ok(Ok(_)) => this.deliver(prompt, now, true, window, cx),
                    Ok(Err(problem)) => this.hub.update(cx, |hub, cx| hub.problem(problem, cx)),
                    Err(_) => {}
                }
                cx.notify();
            });
            drop(own);
        })
        .detach();
        cx.notify();
    }

    fn deliver(
        &mut self,
        prompt: impl Future<Output = (Prompt, Vec<String>)> + 'static,
        now: bool,
        rewritten: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editing = self.queued(cx);
        let drafts = cx.default_global::<Drafts>();
        let draft = drafts.0.entry(self.session.clone()).or_default();
        let was = std::mem::take(&mut draft.was);
        let rewriting = self.rewriting(cx).map(|rewriting| rewriting.was);
        let (text, files) = rewriting.unwrap_or(was);
        self.editing(None, cx);
        self.set_rewriting(None, cx);
        self.files = files;
        self.hints.clear();
        self.keys.update(cx, |keys, cx| keys.release(&text, cx));
        self.write(text, window, cx);
        let (hub, session) = (self.hub.clone(), self.session.clone());
        let compacts = !rewritten && !self.whole && self.cold(cx).is_some();
        cx.spawn(async move |_, cx| {
            let (prompt, missing) = prompt.await;
            hub.update(cx, |hub, cx| {
                if compacts && !prompt.text.starts_with('/') {
                    hub.tell(&session, compact(), cx);
                }
                for problem in missing {
                    hub.problem(problem, cx);
                }
                let mut when = if now { When::Now } else { When::Next };
                if let Some(queued) = editing {
                    if now {
                        hub.tell(&session, Do::Unqueue(queued), cx);
                    } else {
                        when = When::Place(queued.at);
                        hub.tell(&session, Do::Edit(Some(queued)), cx);
                    }
                }
                hub.submit(&session, prompt, when, cx);
            });
        })
        .detach();
    }

    fn cold(&self, cx: &App) -> Option<u64> {
        let hub = self.hub.read(cx);
        let meta = &hub.head(&self.session)?.meta;
        tidy::cold(
            meta,
            hub.worker_of(&self.session)?,
            debil_core::store::now(),
        )
    }

    fn deferrable(&self, cx: &App) -> bool {
        !self.input.read(cx).value().trim().is_empty()
            && self.files.is_empty()
            && self.rewriting(cx).is_none()
    }

    fn defer(&mut self, at: u64, window: &mut Window, cx: &mut Context<Self>) {
        if !self.deferrable(cx) || at <= debil_core::store::now() || self.rewinding {
            return;
        }
        self.stored(window, cx, move |this, window, cx| {
            this.defer_stored(at, window, cx)
        });
    }

    fn defer_stored(&mut self, at: u64, window: &mut Window, cx: &mut Context<Self>) {
        let sent = self.input.read(cx).value();
        let prompt = self.prompt(cx);
        self.rewinding = true;
        let own = cx.entity();
        cx.spawn_in(window, async move |this, cx| {
            let (prompt, missing) = prompt.await;
            let _ = this.update(cx, |this, cx| {
                this.hub.update(cx, |hub, cx| {
                    for problem in missing {
                        hub.problem(problem, cx);
                    }
                })
            });
            let text = match prompt.context.is_empty() {
                true => sent.trim().to_owned(),
                false => format!("{}\n\n{}", sent.trim(), prompt.context),
            };
            let Ok(done) = this.update(cx, |this, cx| {
                later(&this.hub, &this.session, Some((at, text)), cx)
            }) else {
                return;
            };
            let done = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.rewinding = false;
                if done && this.input.read(cx).value() == sent {
                    this.write(String::new(), window, cx);
                }
                cx.notify();
            });
            drop(own);
        })
        .detach();
    }

    fn defer_own(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.own_time.read(cx).value();
        let at = parse_time(&text, Local::now().naive_local()).and_then(second);
        let at = at.filter(|at| *at > debil_core::store::now());
        self.time_problem = at.is_none();
        if let Some(at) = at {
            self.defer(at, window, cx);
        }
        cx.notify();
        at.is_some()
    }

    fn add(&mut self, name: String, source: Source, cx: &mut Context<Self>) {
        let id = next_id();
        let lower = name.to_lowercase();
        let image = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".svg"]
            .iter()
            .any(|end| lower.ends_with(end));
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let unique = format!("{}-{name}", &unique[..8]);
        self.files.push(Attached {
            id,
            name,
            size: 0,
            done: 0,
            path: None,
            image,
            error: None,
        });
        let hub = self.hub.read(cx);
        let api = hub.api.clone();
        let Some(worker) = hub.rows.get(&self.session).map(|row| row.worker.clone()) else {
            return;
        };
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let work = async {
                let bytes = match source {
                    Source::Bytes(bytes) => bytes,
                    Source::File(path) => {
                        cx.background_spawn(async move { std::fs::read(path) })
                            .await?
                    }
                };
                let size = bytes.len();
                let mut from = 0;
                loop {
                    let to = size.min(from + PART);
                    let what = Of::Keep {
                        name: unique.clone(),
                        from: from as u64,
                        data: STANDARD.encode(&bytes[from..to]),
                    };
                    let path: String = api.session(&worker, &session, None, what).await?;
                    let kept = this.update(cx, |this, cx| {
                        let file = this.files.iter_mut().find(|file| file.id == id);
                        let kept = file.map(|file| {
                            (file.size, file.done) = (size, to);
                            if to == size {
                                file.path = Some(path);
                            }
                        });
                        this.keep(cx);
                        cx.notify();
                        kept.is_some()
                    })?;
                    from = to;
                    // Removed by the person, or all sent.
                    if !kept || from == size {
                        return anyhow::Ok(());
                    }
                }
            };
            if let Err(error) = work.await {
                let _ = this.update(cx, |this, cx| {
                    if let Some(file) = this.files.iter_mut().find(|file| file.id == id) {
                        file.error = Some(error.to_string().into());
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub fn add_picture(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.add("snapshot.png".into(), Source::Bytes(bytes), cx);
    }

    fn add_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        for path in paths {
            self.add(ui::folder_name(path), Source::File(path.clone()), cx);
        }
    }

    pub fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t("Приложить").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update(cx, |this, cx| match picked {
                Ok(Ok(Some(paths))) => this.add_paths(&paths, cx),
                Ok(Err(error)) => this.hub.update(cx, |hub, cx| {
                    hub.problem(
                        fill(
                            "Окно выбора файлов не открылось: {0}",
                            &[&format!("{error:#}")],
                        ),
                        cx,
                    )
                }),
                _ => {}
            });
        })
        .detach();
    }

    /// True if the clipboard held pictures or files, which then are attached.
    fn paste(&mut self, item: &ClipboardItem, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut any = false;
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    let end = match image.format {
                        ImageFormat::Jpeg => "jpg",
                        ImageFormat::Webp => "webp",
                        ImageFormat::Gif => "gif",
                        ImageFormat::Svg => "svg",
                        _ => "png",
                    };
                    self.add(
                        format!("image.{end}"),
                        Source::Bytes(image.bytes.clone()),
                        cx,
                    );
                    any = true;
                }
                ClipboardEntry::ExternalPaths(files) => {
                    self.add_paths(files.paths(), cx);
                    any = true;
                }
                _ => {}
            }
        }
        any || self.paste_keys(item, window, cx)
    }

    /// True if the text held keys: their names are put in its place.
    fn paste_keys(
        &mut self,
        item: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // A field that is only read still tells of a paste.
        if self.rewinding {
            return true;
        }
        let text = item.text().unwrap_or_default();
        let Some(text) = self.keys.update(cx, |keys, cx| keys.swap(&text, cx)) else {
            return false;
        };
        let hub = self.hub.read(cx);
        let project = hub.rows.get(&self.session).map(|row| row.project.clone());
        let open = hub.head(&self.session).map(|head| head.requests.clone());
        let asked = open.iter().flatten().filter_map(|request| {
            let (fresh, name, site) = request::secret(&request.kind)?;
            fresh.then_some((name, site))
        });
        let asked: Vec<_> = asked.collect();
        let only = self.keys.update(cx, |keys, cx| {
            keys.project.clone_from(&project);
            keys.only(&text, cx)
        });
        if let ([(name, site)], Some(key)) = (asked.as_slice(), only)
            && (key.site.is_empty() || key.site == *site)
        {
            self.keys.update(cx, |keys, cx| keys.forget(&key.name, cx));
            let given = secret_form::given(key.value, site, project);
            secret_form::open(Some(name.clone()), given, self.hub.clone(), window, cx);
        } else {
            self.keys
                .update(cx, |keys, cx| keys.paste(text, window, cx));
        }
        true
    }

    /// Runs `then` once the keys of the message are secrets.
    fn stored(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !self.keys.read(cx).any(cx) {
            return then(self, window, cx);
        }
        let project = self.hub.read(cx).rows.get(&self.session);
        let project = project.map(|row| row.project.clone());
        self.rewinding = true;
        let stored = self.keys.update(cx, |keys, cx| {
            keys.project = project;
            keys.store(cx)
        });
        let own = cx.entity();
        cx.spawn_in(window, async move |this, cx| {
            let stored = stored.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.rewinding = false;
                if stored {
                    then(this, window, cx);
                }
                cx.notify();
            });
            // The message goes also when the person has left this page.
            drop(own);
        })
        .detach();
        cx.notify();
    }

    fn queue(&self, queue: &[Prompt], paused: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx);
        let head = self.hub.read(cx).head(&self.session);
        let spent = head.is_some_and(|head| head.meta.limit_hit);
        let mut rows: Vec<AnyElement> = queue
            .iter()
            .enumerate()
            .map(|(at, prompt)| {
                let queued = Queued {
                    at,
                    text: prompt.text.clone(),
                };
                let (now, edit, drop) = (queued.clone(), queued.clone(), queued);
                let kept = prompt.clone();
                h_flex()
                    .w_full()
                    .gap(px(4.))
                    .pb(px(4.))
                    .border_b_1()
                    .border_color(p.line)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(visible(&ui::named(&prompt.text, &self.hub.read(cx).rows))),
                    )
                    .child(
                        plain(("send-now", at), t("Отправить сейчас"))
                            .disabled(spent)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tell(Do::SendNow(now.clone()), cx)
                            })),
                    )
                    .child(
                        icon(("edit", at), IconName::Pencil, t("Изменить"), cx).on_click(
                            cx.listener(move |this, _, window, cx| {
                                if this.queued(cx).is_none() {
                                    let text = this.input.read(cx).value().to_string();
                                    let was = (text, this.files.clone());
                                    let drafts = cx.default_global::<Drafts>();
                                    let draft = drafts.0.entry(this.session.clone()).or_default();
                                    draft.was = was;
                                }
                                this.editing(Some(edit.clone()), cx);
                                this.files = carried(&kept);
                                let text = match &kept.goal {
                                    Some(goal) => format!("/goal {goal}"),
                                    None => kept.text.clone(),
                                };
                                this.write(text, window, cx);
                                this.tell(Do::Edit(Some(edit.clone())), cx);
                                this.input.focus_handle(cx).focus(window, cx);
                            }),
                        ),
                    )
                    .child(
                        icon(("unqueue", at), IconName::X, t("Убрать из очереди"), cx).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.tell(Do::Unqueue(drop.clone()), cx)
                            }),
                        ),
                    )
                    .into_any_element()
            })
            .collect();
        if spent && !queue.is_empty() {
            let words = muted(t("Сначала поднимите предел расходов"), cx);
            rows.push(words.text_color(p.warning).into_any_element());
        }
        if paused && !queue.is_empty() {
            let words = fill(
                "Очередь остановлена. {0}",
                &[&ui::many(
                    queue.len(),
                    "сообщение ждёт",
                    "сообщения ждут",
                    "сообщений ждут",
                )],
            );
            let resume = plain("resume", t("Продолжить"))
                .on_click(cx.listener(|this, _, _, cx| this.tell(Do::ResumeQueue, cx)));
            let line = h_flex()
                .w_full()
                .gap(px(8.))
                .child(muted(words, cx).flex_1().text_color(p.warning))
                .child(resume);
            rows.push(line.into_any_element());
        }
        rows
    }

    fn note(
        text: String,
        id: &'static str,
        action: &'static str,
        cx: &App,
    ) -> (Div, gpui_kit::component::button::Button) {
        let row = h_flex()
            .w_full()
            .gap(px(8.))
            .text_size(ui::SMALL)
            .text_color(palette(cx).accent)
            .child(div().flex_1().min_w_0().truncate().child(text));
        (row, quiet(id, cx).label(action))
    }

    fn chips(&self, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let chips = self.files.iter().map(|file| {
            let id = file.id;
            let state = match (&file.error, &file.path) {
                (Some(_), _) => t("не загружен").into(),
                (_, Some(_)) if file.size == 0 => String::new(),
                (_, Some(_)) => bytes(file.size as u64),
                _ => format!("{} %", file.done * 100 / file.size.max(1)),
            };
            let hover = match &file.error {
                Some(error) => error.clone(),
                None => file
                    .path
                    .clone()
                    .unwrap_or_else(|| file.name.clone())
                    .into(),
            };
            h_flex()
                .id(("file", id as usize))
                .max_w(px(260.))
                .h(px(24.))
                .px(px(6.))
                .gap(px(6.))
                .border_1()
                .border_color(if file.error.is_some() {
                    p.danger
                } else {
                    p.line
                })
                .rounded(px(5.))
                .text_size(ui::SMALL)
                .tooltip(ui::tip(visible(&hover)))
                .child(div().min_w_0().truncate().child(visible(&file.name)))
                .child(muted(state, cx).flex_none())
                .child(
                    quiet(("remove", id as usize), cx)
                        .icon(IconName::X)
                        .accessibility_label(fill("Убрать {0}", &[&visible(&file.name)]))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.files.retain(|file| file.id != id);
                            this.keep(cx);
                            cx.notify();
                        })),
                )
        });
        h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(6.))
            .children(chips.collect::<Vec<_>>())
    }

    fn suggestions(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let rows: Vec<_> = self
            .hints
            .iter()
            .enumerate()
            .map(|(n, hint)| {
                let own = hint.clone();
                ui::row(("hint", n), n == self.chosen, cx)
                    .role(Role::ListBoxOption)
                    .aria_selected(n == self.chosen)
                    // Keeps the focus in the box, which would otherwise close the list.
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.take(own.clone(), window, cx)),
                    )
                    .child(ui::symbol(hint.icon, cx))
                    .child(
                        div()
                            .flex_none()
                            .max_w(relative(0.6))
                            .truncate()
                            .child(hint.label.clone()),
                    )
                    .child(muted(hint.about.clone(), cx).flex_1().min_w_0().truncate())
            })
            .collect();
        deferred(
            v_flex()
                .id("hints")
                .role(Role::ListBox)
                .aria_label(t("Подсказки"))
                .occlude()
                .absolute()
                .left_0()
                .right_0()
                .bottom(relative(1.))
                .mb(px(4.))
                .p(px(4.))
                .max_h(px(320.))
                .overflow_y_scroll()
                .bg(p.surface)
                .border_1()
                .border_color(p.line)
                .rounded(px(7.))
                .shadow_lg()
                .children(rows),
        )
    }

    /// An agent with modes of its own gets those, once it has told them.
    fn mode_button(&self, mode: Mode, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hub = self.hub.read(cx);
        if let Some(head) = hub.head(&self.session)
            && !head.agent_modes.is_empty()
        {
            let (own, chosen) = (head.agent_modes.clone(), head.meta.agent_mode.clone());
            return Some(self.agent_mode_button(own, chosen, cx));
        }
        let agent = &hub.rows.get(&self.session)?.agent;
        let agents = &hub.worker_of(&self.session)?.agents;
        if agents.iter().any(|a| a.id == *agent && a.own_modes) {
            return None;
        }
        let label = modes()
            .iter()
            .find(|(own, ..)| *own == mode)
            .map_or("", |m| m.1);
        let (hub, session) = (self.hub.clone(), self.session.clone());
        let button = quiet("mode", cx)
            .label(label)
            .accessibility_label(fill("Режим: {0}", &[&label]))
            .text_color(palette(cx).accent)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                modes().iter().fold(menu, |menu, &(own, label, about)| {
                    let (hub, session) = (hub.clone(), session.clone());
                    let item = two_lines(label, about);
                    menu.item(item.checked(own == mode).on_click(move |_, _, cx| {
                        hub.update(cx, |hub, cx| hub.tell(&session, Do::Mode(own), cx));
                    }))
                })
            });
        Some(button.into_any_element())
    }

    fn agent_mode_button(
        &self,
        modes: Vec<ModelInfo>,
        chosen: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let own = modes.iter().find(|m| Some(&m.id) == chosen.as_ref());
        let label = own.map_or_else(|| t("Режим").to_owned(), |m| m.name.clone());
        let (hub, session) = (self.hub.clone(), self.session.clone());
        quiet("mode", cx)
            .accessibility_label(fill("Режим: {0}", &[&label]))
            .label(label)
            .text_color(palette(cx).accent)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                let menu = menu.max_h(px(420.)).scrollable(true);
                modes.iter().fold(menu, |menu, mode| {
                    let (hub, session) = (hub.clone(), session.clone());
                    let (name, about) = (mode.name.clone(), mode.description.clone());
                    let item = two_lines(name, about);
                    let what = Do::AgentMode(mode.id.clone());
                    let on = Some(&mode.id) == chosen.as_ref();
                    menu.item(item.checked(on).on_click(move |_, _, cx| {
                        hub.update(cx, |hub, cx| hub.tell(&session, what.clone(), cx));
                    }))
                })
            })
            .into_any_element()
    }

    /// A worker that was restarted tells no models with the session.
    fn ask_models(&self, cx: &mut Context<Self>) {
        let hub = self.hub.read(cx);
        let head = hub.head(&self.session);
        let row = hub.rows.get(&self.session);
        let (Some(head), Some(row)) = (head, row) else {
            return;
        };
        let switch = head.meta.switch.as_ref();
        if switch.is_none() && !head.models.is_empty() {
            return;
        }
        let agent = switch.map_or(&row.agent, |switch| &switch.agent).clone();
        let worker = row.worker.clone();
        self.hub
            .update(cx, |hub, cx| hub.ask_offered(&worker, &agent, cx));
    }

    fn model_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hub = self.hub.read(cx);
        let head = hub.head(&self.session)?;
        let row = hub.rows.get(&self.session)?;
        let current = head.current_model.as_ref().or(head.meta.model.as_ref());
        let agents = hub
            .worker_of(&self.session)
            .map(|w| w.agents.clone())
            .unwrap_or_default();
        let next = head
            .meta
            .switch
            .as_ref()
            .map_or(&row.agent, |switch| &switch.agent)
            .clone();
        let switch = head.meta.switch.clone();
        let models = match switch.is_some() || head.models.is_empty() {
            true => hub.offered(&row.worker, &next),
            false => &head.models,
        };
        let current = match &switch {
            Some(switch) => switch.model.as_ref(),
            None => current,
        };
        let id = current.map_or("default", String::as_str);
        let model = models.iter().find(|m| m.id == id);
        let kept = switch.is_none().then(|| head.meta.model.clone()).flatten();
        let label = model.map_or_else(
            || kept.unwrap_or_else(|| agent_name(&agents, &next)),
            model_name,
        );
        let choices = Choices {
            hub: self.hub.clone(),
            session: self.session.clone(),
            agents,
            next,
            models: models.to_vec(),
            model: model.cloned(),
            chosen: head.meta.model.clone(),
            tuning: match &switch {
                Some(switch) => Tuning {
                    effort: switch.effort.clone(),
                    fast: false,
                },
                None => head.meta.tuning.clone(),
            },
            worker: row.worker.clone(),
            switching: switch.is_some(),
            options: match switch {
                Some(_) => vec![],
                None => head.agent_options.clone(),
            },
        };
        let label = match &choices.tuning.effort {
            Some(effort) => format!("{label} · {}", effort_name(effort)),
            None => label,
        };
        let button = quiet("model", cx)
            .label(label.clone())
            .accessibility_label(format!("{}: {label}", t("Агент и модель")))
            .text_color(palette(cx).accent)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, window, cx| {
                let loading = choices.models.is_empty()
                    && choices.hub.update(cx, |hub, cx| {
                        hub.reopen_offered(&choices.worker, &choices.next, cx)
                    });
                choices.fill(menu, loading, window, cx)
            });
        Some(button.into_any_element())
    }

    fn later_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let composer = cx.weak_entity();
        let own_time = self.own_time.clone();
        let trigger = icon("later", IconName::ChevronDown, t("Отправить позже"), cx);
        Popover::new("later-menu")
            .anchor(Anchor::BottomRight)
            .trigger(trigger)
            .content(move |_, _, cx| {
                let Some(this) = composer.upgrade() else {
                    return Empty.into_any_element();
                };
                let this = this.read(cx);
                let deferrable = this.deferrable(cx);
                let about = match (
                    this.files.is_empty(),
                    this.input.read(cx).value().trim().is_empty(),
                ) {
                    (false, _) => t("Отложить можно только текст, без файлов"),
                    (_, false) => t("Отправить позже"),
                    _ => t("Отправить позже: сначала напишите"),
                };
                let past = parse_time(&own_time.read(cx).value(), Local::now().naive_local());
                let problem = this.time_problem.then(|| match past {
                    Some(_) => t("Это время уже прошло"),
                    None => t("Нужно время в будущем, например 31.12 18:00"),
                });
                let rows: Vec<_> = times()
                    .into_iter()
                    .map(|(label, at)| {
                        let composer = composer.clone();
                        quiet(label, cx)
                            .label(format!("{label}, {}", ui::when(at, false)))
                            .disabled(!deferrable)
                            .on_click(cx.listener(move |popover, _, window, cx| {
                                let _ = composer.update(cx, |this, cx| this.defer(at, window, cx));
                                popover.dismiss(window, cx);
                            }))
                    })
                    .collect();
                let composer = composer.clone();
                let assign = plain("assign", t("Назначить"))
                    .disabled(!deferrable)
                    .on_click(cx.listener(move |popover, _, window, cx| {
                        let done = composer.update(cx, |this, cx| this.defer_own(window, cx));
                        if done.unwrap_or(false) {
                            popover.dismiss(window, cx);
                        }
                        cx.notify();
                    }));
                v_flex()
                    .w(px(260.))
                    .gap(px(4.))
                    .child(muted(about, cx))
                    .children(rows)
                    .child(muted(t("Своё время"), cx))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .child(Input::new(&own_time).aria_label(t("Своё время")))
                            .child(assign),
                    )
                    .children(problem.map(|words| ui::problem(words, cx)))
                    .into_any_element()
            })
    }
}

fn agent_name(agents: &[AgentInfo], id: &str) -> String {
    let agent = agents.iter().find(|agent| agent.id == id);
    agent.map_or_else(|| id.into(), |agent| agent.name.clone())
}

#[derive(Clone)]
struct Choices {
    hub: Entity<Hub>,
    session: String,
    agents: Vec<AgentInfo>,
    next: String,
    models: Vec<ModelInfo>,
    model: Option<ModelInfo>,
    chosen: Option<String>,
    tuning: Tuning,
    worker: String,
    switching: bool,
    options: Vec<AgentOption>,
}

fn switch_to(
    label: PopupMenuItem,
    hub: &Entity<Hub>,
    session: &str,
    agent: &str,
    model: Option<String>,
    effort: Option<String>,
) -> PopupMenuItem {
    let (hub, session) = (hub.clone(), session.to_owned());
    let to = Switch {
        agent: agent.into(),
        model,
        effort,
    };
    label.on_click(move |_, _, cx| {
        let what = Own::Switch {
            session: session.clone(),
            to: to.clone(),
        };
        hub.update(cx, |hub, cx| hub.tell_own(&session, what, cx));
    })
}

fn other_models(
    mut menu: PopupMenu,
    hub: &Entity<Hub>,
    session: &str,
    worker: &str,
    agent: &str,
    cx: &App,
) -> PopupMenu {
    let state = hub.read(cx);
    let models = state.offered(worker, agent).to_vec();
    let failed = state.failed_offered(worker, agent);
    menu = menu.max_h(px(420.)).scrollable(true);
    if !models.iter().any(|model| model.id == "default") {
        let item = PopupMenuItem::new(t("Как у агента"));
        menu = menu.item(switch_to(item, hub, session, agent, None, None));
    }
    for model in &models {
        let (name, about) = (model_name(model), model.description.clone());
        let item = two_lines(name, about);
        let id = Some(model.id.clone());
        menu = menu.item(switch_to(item, hub, session, agent, id, None));
    }
    if !models.is_empty() {
        return menu;
    }
    if !failed {
        return menu.item(PopupMenuItem::new(t("Загружаю…")).disabled(true));
    }
    let (hub, worker, agent) = (hub.clone(), worker.to_owned(), agent.to_owned());
    let again = PopupMenuItem::new(t("Повторить")).on_click(move |_, _, cx| {
        hub.update(cx, |hub, cx| hub.reopen_offered(&worker, &agent, cx));
    });
    menu.label(t("Список моделей не пришёл")).item(again)
}

impl Choices {
    fn does(&self, what: Do) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static + use<> {
        let (hub, session) = (self.hub.clone(), self.session.clone());
        move |_, _, cx| hub.update(cx, |hub, cx| hub.tell(&session, what.clone(), cx))
    }

    fn tune(
        &self,
        model: Option<String>,
        tuning: Tuning,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static + use<> {
        self.does(Do::Models {
            model,
            team: Team::Single,
            tuning,
        })
    }

    fn switch_model(
        &self,
        item: PopupMenuItem,
        model: &ModelInfo,
        effort: Option<String>,
    ) -> PopupMenuItem {
        let id = Some(model.id.clone());
        switch_to(item, &self.hub, &self.session, &self.next, id, effort)
    }

    fn fill(
        &self,
        mut menu: PopupMenu,
        loading: bool,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        menu = menu.max_h(px(420.)).scrollable(true);
        // The menu scrolls to its first checked row, which would hide the agents above it.
        let mut agents: Vec<_> = self.agents.iter().collect();
        agents.sort_by_key(|agent| agent.id != self.next);
        for agent in agents {
            if !agent.installed {
                let label = format!("{} ({})", agent.name, t("не установлен"));
                menu = menu.item(PopupMenuItem::new(label).disabled(true));
                continue;
            }
            if agent.id == self.next {
                menu = menu.item(PopupMenuItem::new(agent.name.clone()).checked(true));
                continue;
            }
            let (hub, session) = (self.hub.clone(), self.session.clone());
            let (worker, id) = (self.worker.clone(), agent.id.clone());
            let label = SharedString::from(agent.name.clone());
            menu = menu.submenu(label, window, cx, move |menu, window, cx| {
                hub.update(cx, |hub, cx| {
                    hub.reopen_offered(&worker, &id, cx);
                    hub.ask_offered(&worker, &id, cx);
                });
                let (own, session, worker, id) =
                    (hub.clone(), session.clone(), worker.clone(), id.clone());
                let filled = other_models(menu, &own, &session, &worker, &id, cx);
                cx.subscribe_in(&hub, window, move |menu, _, told, window, cx| {
                    if matches!(told, Told::List) {
                        menu.rebuild(window, cx, |menu, _, cx| {
                            other_models(menu, &own, &session, &worker, &id, cx)
                        });
                    }
                })
                .detach();
                filled
            });
        }
        if let Some(model) = &self.model {
            if !model.efforts.is_empty() {
                menu = menu.separator().label(t("Рассуждения"));
                let efforts = model.efforts.iter().map(|e| Some(e.clone()));
                for effort in std::iter::once(None).chain(efforts) {
                    let name = effort
                        .as_deref()
                        .map_or(t("как обычно"), effort_name)
                        .to_owned();
                    let on = self.tuning.effort == effort;
                    let item = PopupMenuItem::new(name).checked(on);
                    if self.switching {
                        menu = menu.item(self.switch_model(item, model, effort));
                        continue;
                    }
                    let tuning = Tuning {
                        effort,
                        ..self.tuning.clone()
                    };
                    let click = self.tune(self.chosen.clone(), tuning);
                    menu = menu.item(item.on_click(click));
                }
            }
            if let Some(fast) = model.fast.as_ref().filter(|_| !self.switching) {
                let tuning = Tuning {
                    fast: !self.tuning.fast,
                    ..self.tuning.clone()
                };
                let click = self.tune(self.chosen.clone(), tuning);
                let item = PopupMenuItem::new(fast_name(fast)).checked(self.tuning.fast);
                menu = menu.separator().item(item.on_click(click));
            }
        }
        if loading {
            let item = PopupMenuItem::new(t("Загружаю…")).disabled(true);
            menu = menu.separator().item(item);
        }
        if !self.models.is_empty() {
            menu = menu.separator();
        }
        for model in &self.models {
            let (name, about) = (model_name(model), model.description.clone());
            let item = two_lines(name, about);
            let on = self.model.as_ref().is_some_and(|own| own.id == model.id);
            let item = item.checked(on);
            let kept = self.tuning.effort.clone();
            let effort = kept.filter(|effort| model.efforts.contains(effort));
            menu = menu.item(if self.switching {
                self.switch_model(item, model, effort)
            } else {
                let fast = self.tuning.fast && model.fast.is_some();
                item.on_click(self.tune(Some(model.id.clone()), Tuning { effort, fast }))
            });
        }
        for option in &self.options {
            menu = menu.separator();
            if option.is_switch() {
                let on = option.value == "true";
                let what = Do::AgentOption(option.id.clone(), (!on).to_string());
                let item = PopupMenuItem::new(option.name.clone()).checked(on);
                menu = menu.item(item.on_click(self.does(what)));
                continue;
            }
            menu = menu.label(option.name.clone());
            for value in &option.values {
                let what = Do::AgentOption(option.id.clone(), value.id.clone());
                let item = PopupMenuItem::new(value.name.clone()).checked(option.value == value.id);
                menu = menu.item(item.on_click(self.does(what)));
            }
        }
        menu
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ask_models(cx);
        let p = palette(cx);
        let hub = self.hub.read(cx);
        let head = hub.head(&self.session);
        let meta = head.map(|head| &head.meta);
        let queue = meta.map(|meta| meta.queue.clone()).unwrap_or_default();
        let paused = meta.is_some_and(|meta| meta.queue_paused && !meta.held);
        let goal = meta.and_then(|meta| meta.goal.clone());
        let switch = meta.and_then(|meta| meta.switch.as_ref()).map(|switch| {
            let agents = hub.worker_of(&self.session).map(|w| w.agents.as_slice());
            agent_name(agents.unwrap_or_default(), &switch.agent)
        });
        let own_agent = hub
            .rows
            .get(&self.session)
            .map(|row| row.agent.clone())
            .unwrap_or_default();
        let mode = meta.map(|meta| meta.mode);
        let in_turn = meta.is_some_and(|meta| meta.in_turn);
        let rewriting = self.rewriting(cx);
        let queues = in_turn && rewriting.is_none();
        let stops = in_turn || meta.is_some_and(|meta| meta.held);
        let interrupting = head.is_some_and(|head| head.interrupting);
        let plan = waiting(&self.session, cx);
        let problem = later_problem(&self.session, cx);
        let can_send = self.can_send(cx);
        let open = !self.hints.is_empty();
        let focused = self.input.focus_handle(cx).is_focused(window);
        let entity = cx.entity().downgrade();

        let queue = self.queue(&queue, paused, cx);
        let goal = goal.map(|goal| {
            let (row, button) = Self::note(
                fill("Цель: {0}", &[&visible(&goal)]),
                "drop-goal",
                t("Снять"),
                cx,
            );
            row.child(button.on_click(cx.listener(|this, _, _, cx| this.tell(Do::DropGoal, cx))))
        });
        let switch = switch.map(|name| {
            let words = fill("Следующее сообщение получит {0}", &[&name]);
            let (row, button) = Self::note(words, "keep-agent", t("Отменить"), cx);
            row.child(button.on_click(cx.listener(move |this, _, _, cx| {
                let (session, to) = (this.session.clone(), own_agent.clone());
                let what = Own::Switch {
                    session: session.clone(),
                    to: Switch {
                        agent: to,
                        ..Switch::default()
                    },
                };
                this.hub
                    .update(cx, |hub, cx| hub.tell_own(&session, what, cx));
            })))
        });
        let queued_line = self.queued(cx).map(|_| {
            let words = t("Вы меняете сообщение из очереди.").into();
            let (row, button) = Self::note(words, "keep-queued", t("Отменить"), cx);
            let back = cx.listener(|this, _, window, cx| this.leave_queued(window, cx));
            row.child(button.disabled(self.rewinding).on_click(back))
        });
        let plan = plan.map(|(at, text)| {
            let words = fill(
                "Отправится {0}: {1}",
                &[&ui::when(at, false), &visible(&text)],
            );
            let (row, button) = Self::note(words, "drop-later", t("Отменить"), cx);
            row.child(
                button.on_click(cx.listener(|this, _, _, cx| unplan(&this.hub, &this.session, cx))),
            )
        });
        let rewrite_line = rewriting.as_ref().map(|rewriting| {
            let words = match rewriting.files {
                true => t(
                    "Вы меняете сообщение. После отправки всё, что ниже, исчезнет, файлы вернутся к тому времени.",
                ),
                false => t("Вы меняете сообщение. После отправки всё, что ниже, исчезнет."),
            };
            h_flex()
                .w_full()
                .gap(px(8.))
                .child(muted(words, cx).flex_1().min_w_0().text_color(p.accent))
                .child(
                    quiet("keep-message", cx)
                        .label(t("Отменить"))
                        .disabled(self.rewinding)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.keep_as_it_was(window, cx)
                        })),
                )
        });
        let chips = (!self.files.is_empty()).then(|| self.chips(cx));
        let hints = open.then(|| self.suggestions(cx));
        let cold = self
            .cold(cx)
            .filter(|_| can_send && rewriting.is_none())
            .map(|tokens| {
                let check = Checkbox::new("compact-first")
                    .label(fill(
                        "Сначала сжать разговор ({0} тыс. токенов)",
                        &[&((tokens + 500) / 1000)],
                    ))
                    .checked(!self.whole)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.whole = !on;
                        cx.notify();
                    }));
                v_flex()
                    .w_full()
                    .child(check)
                    .child(muted(t("Дешевле, но подробности агент забудет"), cx).pl(px(24.)))
            });

        let choices = h_flex()
            .flex_auto()
            .max_w_full()
            .flex_wrap()
            .gap(px(2.))
            .child(
                icon("attach", IconName::Paperclip, t("Приложить файл"), cx)
                    .on_click(cx.listener(|this, _, window, cx| this.choose_files(window, cx))),
            )
            .children(mode.and_then(|mode| self.mode_button(mode, cx)))
            .children(self.model_button(cx));
        let sending = h_flex()
            .flex_none()
            .ml_auto()
            .gap(px(2.))
            .when(stops, |this| {
                this.child(
                    icon("stop", IconName::Square, t("Остановить агента"), cx)
                        .disabled(interrupting)
                        .on_click(cx.listener(|this, _, _, cx| this.tell(Do::Stop, cx))),
                )
            })
            .child(
                solid(
                    "send",
                    if queues {
                        t("В очередь")
                    } else {
                        t("Отправить")
                    },
                )
                .disabled(!can_send)
                .tooltip(t(
                    "Enter. Ctrl+Enter отправляет сразу, не дожидаясь конца хода",
                ))
                .on_click(cx.listener(|this, _, window, cx| this.send(false, window, cx))),
            )
            .child(self.later_button(cx));
        let tools = h_flex()
            .w_full()
            .flex_wrap()
            .items_end()
            .gap(px(2.))
            .child(choices)
            .child(sending);

        let card = v_flex()
            .relative()
            .w_full()
            .max_w(px(860.))
            .mx_auto()
            .pt(px(8.))
            .px(px(8.))
            .pb(px(6.))
            .gap(px(6.))
            .border_1()
            .border_color(if focused { p.accent } else { p.line })
            .rounded(px(7.))
            .bg(p.surface)
            .children(hints)
            .children(queue)
            .children(goal)
            .children(switch)
            .children(plan)
            .children(queued_line)
            .children(rewrite_line)
            .children(problem.map(|text| ui::problem(text, cx).text_size(ui::SMALL)))
            .children(chips)
            .child(self.keys.clone())
            .children(cold)
            .child(
                Textarea::new(&self.input)
                    .appearance(false)
                    .readonly(self.rewinding)
                    .aria_label(t("Сообщение агенту"))
                    .on_paste(move |item, window, cx| {
                        entity
                            .update(cx, |this, cx| this.paste(item, window, cx))
                            .unwrap_or(false)
                    }),
            )
            .child(tools);

        v_flex()
            .w_full()
            .flex_none()
            .px(px(10.))
            .pb(px(10.))
            .gap(px(6.))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                let count = this.hints.len();
                if count > 0 {
                    this.chosen = (this.chosen + count - 1) % count;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                let count = this.hints.len();
                if count > 0 {
                    this.chosen = (this.chosen + 1) % count;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                if let Some(hint) = this.hints.get(this.chosen).cloned() {
                    cx.stop_propagation();
                    this.take(hint, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                if !this.hints.is_empty() {
                    this.dismissed = Some(this.input.read(cx).value());
                    this.hints.clear();
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_drop(
                cx.listener(|this, paths: &ExternalPaths, _, cx| this.add_paths(paths.paths(), cx)),
            )
            .child(self.doing.clone())
            .child(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn words_that_open_suggestions() {
        assert_eq!(typed("/go", 3), "/go");
        assert_eq!(typed("  /go", 5), "/go");
        assert_eq!(typed("см /usr", 9), "");
        assert_eq!(typed("см @ma", 8), "@ma");
        assert_eq!(typed("a@b", 3), "");
        assert_eq!(typed("@ma дальше", 3), "@ma");
    }

    #[::core::prelude::v1::test]
    fn goal_and_sessions_are_read_from_the_text() {
        let prompt = prompt_of(" /goal тесты зелёные ", vec![], vec![]);
        assert_eq!(prompt.goal.as_deref(), Some("тесты зелёные"));
        assert_eq!(prompt.text, "тесты зелёные");
        assert_eq!(prompt_of("/goals", vec![], vec![]).goal, None);
        assert_eq!(mentioned("@session:a-1, и @session:b_2"), ["a-1", "b_2"]);
        let named: Vec<_> = asked_for("(@pr) @pr:12, @terminal. @prod a@pr")
            .into_iter()
            .map(|(word, _)| word)
            .collect();
        assert_eq!(named, ["@pr", "@pr:12", "@terminal"]);
    }

    #[::core::prelude::v1::test]
    fn attachments_are_read_back_from_a_message() {
        let context = vec![
            "Приложен файл a: b.txt: /w/files/1a2b3c4d-a: b.txt".into(),
            "a line of history: /etc/passwd".into(),
        ];
        let prompt = prompt_of("x", vec!["/w/files/0a0a0a0a-i.png".into()], context);
        let got: Vec<_> = carried(&prompt)
            .into_iter()
            .map(|file| (file.name, file.image))
            .collect();
        assert_eq!(got, [("i.png".into(), true), ("a: b.txt".into(), false)]);
    }

    #[::core::prelude::v1::test]
    fn own_times() {
        let now = NaiveDate::from_ymd_opt(2026, 12, 29)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap();
        let shown = |text| parse_time(text, now).map(|at| at.format("%Y-%m-%d %H:%M").to_string());
        assert_eq!(shown("18:30").as_deref(), Some("2026-12-29 18:30"));
        assert_eq!(shown("31.12 09:00").as_deref(), Some("2026-12-31 09:00"));
        assert_eq!(shown("02.01 09:00").as_deref(), Some("2027-01-02 09:00"));
        assert_eq!(shown("завтра"), None);
    }
}
