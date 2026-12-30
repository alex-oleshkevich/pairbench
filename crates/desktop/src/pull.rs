use crate::api::Api;
use crate::files::{recall, remember};
use crate::hub::{Hub, Want, when_done};
use crate::session_menu;
use crate::theme::palette;
use crate::ui::{self, card, icon, muted, plain, problem, quiet, solid};
use crate::words::{fill, many, t};
use debil_core::pull::{self as pr, Check, Outcome, Remark, State};
use debil_core::server::Do;
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::look::{Of, Query};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

fn hows() -> [(&'static str, &'static str); 3] {
    [
        ("squash", t("Одним коммитом")),
        ("merge", t("Коммитом слияния")),
        ("rebase", t("Перебазированием")),
    ]
}

const RU: [char; 32] = [
    'а', 'б', 'в', 'г', 'д', 'е', 'ж', 'з', 'и', 'й', 'к', 'л', 'м', 'н', 'о', 'п', 'р', 'с', 'т',
    'у', 'ф', 'х', 'ц', 'ч', 'ш', 'щ', 'ъ', 'ы', 'ь', 'э', 'ю', 'я',
];
const LATIN: [&str; 32] = [
    "a", "b", "v", "g", "d", "e", "zh", "z", "i", "y", "k", "l", "m", "n", "o", "p", "r", "s", "t",
    "u", "f", "h", "ts", "ch", "sh", "sch", "", "y", "", "e", "yu", "ya",
];

fn slug(title: &str) -> String {
    let mut latin = String::new();
    for c in title.to_lowercase().chars() {
        let c = if c == 'ё' { 'е' } else { c };
        match RU.iter().position(|ru| *ru == c) {
            Some(at) => latin.push_str(LATIN[at]),
            None if c.is_ascii_lowercase() || c.is_ascii_digit() => latin.push(c),
            None if !latin.ends_with('-') => latin.push('-'),
            None => {}
        }
    }
    latin.truncate(50);
    match latin.trim_matches('-') {
        "" => "changes".into(),
        slug => slug.into(),
    }
}

fn fix_text(number: u64, name: &str, log: &str) -> String {
    let lines: Vec<&str> = log.trim_end().split('\n').collect();
    let tail = lines[lines.len().saturating_sub(60)..].join("\n");
    let tail = &tail[tail.char_indices().rev().nth(3999).map_or(0, |(at, _)| at)..];
    let output = match tail {
        "" => String::new(),
        tail => format!("\n\n```\n{tail}\n```"),
    };
    let text = fill(
        "Проверка «{0}» в PR #{1}{2} упала. Найди причину и почини.",
        &[&name, &number, &""],
    );
    text + &output
}

fn remarks_text(pull: &pr::Pull) -> String {
    let open = pull.remarks.iter().filter(|remark| !remark.resolved);
    let open: Vec<String> = open
        .enumerate()
        .map(|(n, remark)| {
            let place = match &remark.place {
                Some((path, Some(line))) => format!(", {path}:{line}"),
                Some((path, None)) => format!(", {path}"),
                None => String::new(),
            };
            format!("{}. {}{place}\n{}", n + 1, remark.author, remark.text)
        })
        .collect();
    let ask = fill(
        "Разберись с замечаниями в PR #{0}{1}.",
        &[&pull.number, &""],
    );
    format!("{ask}\n\n{}", open.join("\n\n"))
}

#[derive(Deserialize)]
pub struct Info {
    pub remote: bool,
    pub branch: Option<String>,
    pub base: Option<String>,
    dirty: usize,
    pull: Option<pr::Pull>,
}

#[derive(Clone)]
struct At {
    api: Api,
    worker: String,
    session: String,
}

impl At {
    fn ask<T: DeserializeOwned + Send + 'static>(
        &self,
        what: Of,
    ) -> impl Future<Output = anyhow::Result<T>> + use<T> {
        self.api.session(&self.worker, &self.session, None, what)
    }
}

/// Outlives the view, so that another session loses neither what was typed nor what goes on.
pub struct Panel {
    session: String,
    hub: Entity<Hub>,
    pub info: Option<Rc<Info>>,
    /// Why the last reading failed.
    lost: Option<SharedString>,
    loading: bool,
    busy: Option<String>,
    failed: Option<(String, SharedString)>,
    replied: HashSet<String>,
    title: Option<String>,
    body: String,
    branch: Option<String>,
    base: Option<String>,
    draft: bool,
    all: bool,
    message: Option<String>,
    asked: u64,
}

#[derive(Default)]
struct Panels(HashMap<String, Entity<Panel>>);

impl Global for Panels {}

impl Panel {
    fn of(session: &str, hub: &Entity<Hub>, cx: &mut App) -> Entity<Panel> {
        if let Some(panel) = cx.try_global::<Panels>().and_then(|all| all.0.get(session)) {
            return panel.clone();
        }
        let panel = cx.new(|_| Panel {
            session: session.into(),
            hub: hub.clone(),
            info: None,
            lost: None,
            loading: false,
            busy: None,
            failed: None,
            replied: HashSet::new(),
            title: None,
            body: String::new(),
            branch: None,
            base: None,
            draft: false,
            all: true,
            message: None,
            asked: 0,
        });
        cx.default_global::<Panels>()
            .0
            .insert(session.into(), panel.clone());
        panel
    }

    fn at(&self, cx: &App) -> Option<At> {
        let hub = self.hub.read(cx);
        Some(At {
            api: hub.api.clone(),
            worker: hub.rows.get(&self.session)?.worker.clone(),
            session: self.session.clone(),
        })
    }

    fn load(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let Some(at) = self.at(cx) else {
            return Task::ready(());
        };
        self.asked += 1;
        let mine = self.asked;
        self.loading = true;
        cx.notify();
        let info = at.ask::<Info>(Of::Pull);
        cx.spawn(async move |this, cx| {
            let info = info.await;
            let _ = this.update(cx, |this, cx| {
                if mine != this.asked {
                    return;
                }
                match info {
                    Ok(info) => (this.info, this.lost) = (Some(Rc::new(info)), None),
                    Err(error) => this.lost = Some(error.to_string().into()),
                }
                this.loading = false;
                cx.notify();
            });
        })
    }

    fn act(
        &mut self,
        name: String,
        job: impl Future<Output = anyhow::Result<()>> + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() {
            return;
        }
        (self.busy, self.failed) = (Some(name.clone()), None);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = job.await;
            let Ok(load) = this.update(cx, |this, cx| {
                match done {
                    Ok(()) => {
                        if let Some(thread) = name.strip_prefix("reply ") {
                            this.replied.insert(thread.into());
                        }
                    }
                    Err(error) => this.failed = Some((name, error.to_string().into())),
                }
                this.load(cx)
            }) else {
                return;
            };
            load.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                cx.notify();
            });
        })
        .detach();
    }
}

pub fn known(session: &str, cx: &App) -> Option<Rc<Info>> {
    let panel = cx.try_global::<Panels>()?.0.get(session)?;
    panel.read(cx).info.clone()
}

pub fn panel(session: &str, hub: &Entity<Hub>, cx: &mut App) -> Entity<Panel> {
    let panel = Panel::of(session, hub, cx);
    let unknown = panel.read(cx).info.is_none() && !panel.read(cx).loading;
    if unknown {
        panel.update(cx, |panel, cx| panel.load(cx).detach());
    }
    panel
}

struct Log {
    open: bool,
    text: Option<Result<SharedString, SharedString>>,
}

pub struct Pull {
    session: String,
    hub: Entity<Hub>,
    panel: Entity<Panel>,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    branch: Entity<InputState>,
    base: Entity<InputState>,
    message: Entity<InputState>,
    answers: HashMap<String, Entity<TextareaState>>,
    logs: HashMap<String, Log>,
    fixing: Option<String>,
    how: &'static str,
    /// The commit a person agreed to merge although the checks say no.
    sure: Option<String>,
    resolved_shown: bool,
    watched: Option<bool>,
    unwatched: Option<SharedString>,
    asked_watch: u64,
    poll: Option<Task<()>>,
    due: bool,
    _subscriptions: Vec<Subscription>,
}

fn key_of(check: &Check) -> String {
    format!("{} {}", check.name, check.url)
}

impl Pull {
    pub fn new(
        session: String,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let panel = Panel::of(&session, &hub, cx);
        let (draft, message) = {
            let panel = panel.read(cx);
            (panel.body.clone(), panel.message.clone())
        };
        let mut line = |value: Option<String>, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).default_value(value.unwrap_or_default()))
        };
        let title = line(panel.read(cx).title.clone(), cx);
        let branch = line(panel.read(cx).branch.clone(), cx);
        let base = line(panel.read(cx).base.clone(), cx);
        let message = line(message, cx);
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(6, 14)
                .default_value(draft)
        });
        let mut subscriptions = vec![cx.observe(&panel, |_, _, cx| cx.notify())];
        type Write = fn(&mut Panel, String);
        let fields: [(&Entity<InputState>, Write); 4] = [
            (&title, |panel, value| panel.title = Some(value)),
            (&branch, |panel, value| panel.branch = Some(value)),
            (&base, |panel, value| panel.base = Some(value)),
            (&message, |panel, value| panel.message = Some(value)),
        ];
        for (input, write) in fields {
            subscriptions.push(
                cx.subscribe(
                    input,
                    move |this, input, event: &InputEvent, cx| match event {
                        InputEvent::Change => {
                            let value = input.read(cx).value().to_string();
                            this.panel.update(cx, |panel, cx| {
                                write(panel, value);
                                cx.notify();
                            });
                        }
                        InputEvent::PressEnter { .. } => this.create(cx),
                        _ => {}
                    },
                ),
            );
        }
        subscriptions.push(cx.subscribe(&body, |this, body, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                let value = body.read(cx).value().to_string();
                this.panel.update(cx, |panel, _| panel.body = value);
            }
        }));
        let how = recall("merge");
        let how = how.as_ref().and_then(Value::as_str);
        let how = hows()
            .iter()
            .find(|h| Some(h.0) == how)
            .map_or("squash", |h| h.0);
        let mut view = Self {
            session,
            hub,
            panel,
            title,
            body,
            branch,
            base,
            message,
            answers: HashMap::new(),
            logs: HashMap::new(),
            fixing: None,
            how,
            sure: None,
            resolved_shown: false,
            watched: None,
            unwatched: None,
            asked_watch: 0,
            poll: None,
            due: false,
            _subscriptions: subscriptions,
        };
        if view.panel.read(cx).busy.is_none() {
            view.load(cx);
        }
        view.watch(None, cx);
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.panel.update(cx, |panel, cx| panel.load(cx).detach());
    }

    fn at(&self, cx: &App) -> Option<At> {
        self.panel.read(cx).at(cx)
    }

    fn pull(&self, cx: &App) -> Option<pr::Pull> {
        self.panel.read(cx).info.as_ref()?.pull.clone()
    }

    fn act(
        &mut self,
        name: impl Into<String>,
        job: impl Future<Output = anyhow::Result<()>> + 'static,
        cx: &mut Context<Self>,
    ) {
        let name = name.into();
        self.panel.update(cx, |panel, cx| panel.act(name, job, cx));
    }

    fn simple(&mut self, name: &str, what: Of, cx: &mut Context<Self>) {
        let Some(at) = self.at(cx) else {
            return;
        };
        let job = async move { at.ask::<Value>(what).await.map(drop) };
        self.act(name, job, cx);
    }

    fn change(&mut self, what: &'static str, cx: &mut Context<Self>) {
        let Some(pull) = self.pull(cx) else {
            return;
        };
        let number = pull.number;
        self.simple(
            what,
            Of::ChangePull {
                number,
                what: what.into(),
            },
            cx,
        );
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let panel = self.panel.read(cx);
        let Some(info) = panel
            .info
            .clone()
            .filter(|info| info.remote && info.pull.is_none())
        else {
            return;
        };
        let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let (title, base, branch) = (value(&self.title), value(&self.base), value(&self.branch));
        let commit = (info.dirty > 0 && panel.all).then(|| value(&self.message));
        let filled = !title.is_empty() && !base.is_empty() && !branch.is_empty();
        if !filled || commit.as_ref().is_some_and(String::is_empty) {
            return;
        }
        let made = pr::New {
            title,
            body: panel.body.clone(),
            base,
            branch,
            from: info.branch.clone(),
            draft: panel.draft,
        };
        let Some(at) = self.at(cx) else {
            return;
        };
        let job = async move {
            if let Some(message) = commit {
                at.ask::<Value>(Of::Commit(message)).await?;
            }
            at.ask::<Value>(Of::CreatePull(made)).await.map(drop)
        };
        self.act("create", job, cx);
    }

    fn tell_agent(&mut self, text: String, cx: &mut Context<Self>) {
        self.hub
            .update(cx, |hub, cx| hub.want(Want::Insert(text), cx));
    }

    fn log_of(&mut self, check: Check, then_fix: bool, cx: &mut Context<Self>) {
        let Some(at) = self.at(cx) else {
            return;
        };
        let key = key_of(&check);
        let name = check.name.clone();
        let log = self.logs.entry(key.clone()).or_insert(Log {
            open: false,
            text: None,
        });
        log.text = None;
        log.open = true;
        let text = at.ask::<String>(Of::PullLog(check));
        when_done(text, cx, move |this, text, cx| {
            let text = text
                .map(SharedString::from)
                .map_err(|e| SharedString::from(e.to_string()));
            if then_fix {
                this.fixing = None;
                if let Some(pull) = this.pull(cx) {
                    let log = text.as_ref().map_or("", |text| text.as_str());
                    this.tell_agent(fix_text(pull.number, &name, log), cx);
                }
            }
            if let Some(log) = this.logs.get_mut(&key) {
                log.text = Some(text);
            }
        });
        cx.notify();
    }

    fn fix(&mut self, check: Check, cx: &mut Context<Self>) {
        let known = self
            .logs
            .get(&key_of(&check))
            .and_then(|log| log.text.clone());
        match (known, self.pull(cx)) {
            (Some(Ok(log)), Some(pull)) => {
                self.tell_agent(fix_text(pull.number, &check.name, &log), cx)
            }
            _ => {
                self.fixing = Some(key_of(&check));
                self.log_of(check, true, cx);
            }
        }
    }

    fn toggle(&mut self, check: Check, cx: &mut Context<Self>) {
        match self.logs.get_mut(&key_of(&check)) {
            Some(log) if !matches!(log.text, Some(Err(_))) => log.open = !log.open,
            _ => self.log_of(check, false, cx),
        }
        cx.notify();
    }

    fn watch(&mut self, on: Option<bool>, cx: &mut Context<Self>) {
        let Some(at) = self.at(cx) else {
            return;
        };
        self.asked_watch += 1;
        let mine = self.asked_watch;
        let before = self.watched;
        if on.is_some() {
            self.watched = on;
        }
        self.unwatched = None;
        let what = Query::Watch {
            session: self.session.clone(),
            on,
        };
        let now = at.api.worker::<bool>(&at.worker, what);
        when_done(now, cx, move |this, now, _| {
            if mine != this.asked_watch {
                return;
            }
            match now {
                Ok(now) => this.watched = Some(now),
                Err(error) => {
                    this.watched = before;
                    this.unwatched = Some(error.to_string().into());
                }
            }
        });
        cx.notify();
    }

    fn failed(&self, at: &str, cx: &App) -> Option<Div> {
        let failed = self
            .panel
            .read(cx)
            .failed
            .as_ref()
            .filter(|failed| failed.0 == at)?;
        Some(problem(failed.1.clone(), cx))
    }

    fn bar(&self, pull: Option<&pr::Pull>, cx: &mut Context<Self>) -> Div {
        let panel = self.panel.read(cx);
        let busy = panel.busy.is_some();
        let loading = panel.loading;
        let remote = panel.info.as_ref().is_some_and(|info| info.remote);
        let name: AnyElement = match pull {
            Some(pull) => {
                let url = pull.url.clone();
                ui::reachable(h_flex().id("pull-link"), cx)
                    .role(Role::Link)
                    .aria_label(pull.title.clone())
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .cursor_pointer()
                    .font_weight(FontWeight::SEMIBOLD)
                    .tooltip(ui::tip(ui::visible(&pull.url)))
                    .child(muted(format!("#{}", pull.number), cx))
                    .child(div().min_w_0().truncate().child(pull.title.clone()))
                    .child(ui::symbol(IconName::ExternalLink, cx))
                    .on_click(move |_, _, cx| {
                        if ui::is_web_link(&url) {
                            cx.open_url(&url);
                        }
                    })
                    .into_any_element()
            }
            None => ui::title(if remote {
                t("Новый PR")
            } else {
                "Pull request"
            })
            .flex_1()
            .into_any_element(),
        };
        let menu = pull.filter(|pull| pull.state != State::Merged).map(|pull| {
            let live = pull.open();
            let this = cx.entity().downgrade();
            icon("pull-actions", IconName::Ellipsis, t("Действия с PR"), cx).dropdown_menu(
                move |menu, _, _| {
                    let (label, what) = match live {
                        true => (t("Закрыть PR"), "close"),
                        false => (t("Открыть снова"), "reopen"),
                    };
                    let this = this.clone();
                    let item = PopupMenuItem::new(label).disabled(busy);
                    let item = if live { item.danger() } else { item };
                    menu.item(item.on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| this.change(what, cx));
                    }))
                },
            )
        });
        ui::bar(cx)
            .child(name)
            .child(
                icon("reload", IconName::RefreshCw, t("Обновить"), cx)
                    .loading(loading)
                    .disabled(loading || busy)
                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
            )
            .children(menu)
    }

    fn new_pull(&self, info: &Info, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let panel = self.panel.read(cx);
        let title = panel.title.clone().unwrap_or_default();
        let base = panel
            .base
            .clone()
            .or_else(|| info.base.clone())
            .unwrap_or_default();
        let branch = panel.branch.clone().unwrap_or_else(|| {
            let own = info
                .branch
                .clone()
                .filter(|own| Some(own) != info.base.as_ref());
            own.unwrap_or_else(|| slug(&title))
        });
        let message = panel.message.clone().unwrap_or_else(|| title.clone());
        let (draft, all) = (panel.draft, panel.all);
        let creating = panel.busy.as_deref() == Some("create");
        let busy = panel.busy.is_some();
        for (input, value) in [
            (&self.title, &title),
            (&self.base, &base),
            (&self.branch, &branch),
            (&self.message, &message),
        ] {
            if input.read(cx).value().as_str() != value.as_str() {
                input.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
            }
        }
        let empty = [&title, &base, &branch]
            .iter()
            .any(|value| value.trim().is_empty())
            || (info.dirty > 0 && all && message.trim().is_empty());
        if self.title.read(cx).value().is_empty() {
            self.title.update(cx, |input, cx| {
                input.set_placeholder(t("Название"), window, cx)
            });
            self.body.update(cx, |input, cx| {
                input.set_placeholder(t("Что сделано и зачем"), window, cx)
            });
        }
        let field = |label: &'static str, input: &Entity<InputState>, cx: &App| {
            v_flex()
                .gap(px(4.))
                .min_w_0()
                .child(muted(label, cx))
                .child(Input::new(input).aria_label(label))
        };
        let check = |id: &'static str,
                     label: &'static str,
                     on: bool,
                     set: fn(&mut Panel, bool),
                     cx: &mut Context<Self>| {
            Checkbox::new(id)
                .label(label)
                .checked(on)
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    let on = *on;
                    this.panel.update(cx, |panel, cx| {
                        set(panel, on);
                        cx.notify();
                    });
                }))
        };
        let dirty = (info.dirty > 0).then(|| {
            let words = fill("Не закоммичено файлов: {0}", &[&info.dirty]);
            v_flex()
                .gap(px(6.))
                .child(div().text_color(palette(cx).warning).child(words))
                .child(check(
                    "all",
                    t("Закоммитить всё перед созданием"),
                    all,
                    |panel, on| panel.all = on,
                    cx,
                ))
                .child(match all {
                    true => field(t("Сообщение коммита"), &self.message, cx),
                    false => muted(t("Эти изменения не попадут в PR."), cx),
                })
        });
        v_flex()
            .gap(px(12.))
            .child(field(t("Название"), &self.title, cx))
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(muted(t("Описание"), cx))
                    .child(Textarea::new(&self.body).aria_label(t("Описание"))),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap(px(8.))
                    .child(field(t("Ветка"), &self.branch, cx).flex_1())
                    .child(field(t("Куда"), &self.base, cx).w(relative(0.33))),
            )
            .child(check(
                "draft",
                t("Черновик"),
                draft,
                |panel, on| panel.draft = on,
                cx,
            ))
            .children(dirty)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        solid(
                            "create",
                            if creating {
                                t("Создаю…")
                            } else {
                                t("Создать PR")
                            },
                        )
                        .disabled(busy || empty)
                        .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                    )
                    .child(
                        plain("agent", t("Поручить PR агенту"))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let text = fill(
                                    "Подготовь pull request{0}: закоммить изменения, напиши \
     заголовок и описание и создай PR через gh.",
                                    &[&""],
                                );
                                this.tell_agent(text, cx);
                            })),
                    ),
            )
            .children(self.failed("create", cx))
    }

    fn check(&self, at: usize, check: &Check, live: bool, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let (symbol, colour, word) = match check.outcome {
            Outcome::Failed => (IconName::X, p.danger, t("Упала")),
            Outcome::Pending => (IconName::RefreshCw, p.warning, t("Идёт")),
            Outcome::Passed => (IconName::Check, p.added_ink, t("Прошла")),
            Outcome::Skipped => (IconName::Minus, p.muted, t("Пропущена")),
        };
        let key = key_of(check);
        let log = self.logs.get(&key);
        let open = log.is_some_and(|log| log.open);
        let reading = self.fixing.as_ref() == Some(&key);
        let failed = check.outcome == Outcome::Failed;
        let (show, repair) = (check.clone(), check.clone());
        let line = h_flex()
            .flex_wrap()
            .min_h(px(36.))
            .px(px(10.))
            .py(px(4.))
            .gap(px(8.))
            .child(ui::symbol(symbol, cx).text_color(colour))
            .child(
                div()
                    .flex_1()
                    .min_w(px(80.))
                    .child(ui::visible(&check.name)),
            )
            .child(div().text_size(ui::SMALL).text_color(colour).child(word))
            .when(failed, |this| {
                let label = if open {
                    t("Скрыть вывод")
                } else {
                    t("Показать вывод")
                };
                this.child(
                    quiet(("log", at), cx)
                        .label(label)
                        .accessibility_label(format!("{label}: {}", check.name))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle(show.clone(), cx))),
                )
                .children(live.then(|| {
                    plain(
                        ("fix", at),
                        if reading {
                            t("Читаю…")
                        } else {
                            t("Починить")
                        },
                    )
                    .accessibility_label(fill("Починить: {0}", &[&check.name]))
                    .disabled(self.fixing.is_some())
                    .on_click(cx.listener(move |this, _, _, cx| this.fix(repair.clone(), cx)))
                }))
            });
        let output = log.filter(|log| log.open).map(|log| match &log.text {
            Some(Err(error)) => problem(error.clone(), cx)
                .px(px(10.))
                .pb(px(8.))
                .into_any_element(),
            text => {
                let text = match text {
                    Some(Ok(text)) => ui::visible(text).into(),
                    _ => SharedString::from(t("Читаю…")),
                };
                div()
                    .id(("output", at))
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .mx(px(8.))
                    .mb(px(8.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(5.))
                    .bg(p.bg)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(ui::SMALL)
                    .child(text)
                    .into_any_element()
            }
        });
        v_flex().child(line).children(output)
    }

    fn reply(&mut self, at: usize, resolve_only: bool, cx: &mut Context<Self>) {
        let Some(pull) = self.pull(cx) else {
            return;
        };
        let Some(thread) = pull
            .remarks
            .get(at)
            .and_then(|remark| remark.thread.clone())
        else {
            return;
        };
        let text = match resolve_only {
            true => String::new(),
            false => {
                let input = self.answers.get(&thread.id);
                input.map_or_else(String::new, |input| {
                    input.read(cx).value().trim().to_owned()
                })
            }
        };
        if text.is_empty() && !resolve_only {
            return;
        }
        let name = format!("reply {}", thread.id);
        let what = Of::Reply {
            pull: Box::new(pull),
            thread,
            text,
            resolve: resolve_only,
        };
        self.simple(&name, what, cx);
    }

    fn remark(&self, at: usize, remark: &Remark, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let busy = self.panel.read(cx).busy.clone();
        let place = remark.place.clone().map(|(path, line)| {
            let label = match line {
                Some(line) => format!("{path}:{line}"),
                None => path.clone(),
            };
            quiet(("place", at), cx)
                .label(ui::visible(&label))
                .text_color(p.accent)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let want = Want::File {
                        path: path.clone().into(),
                        line: line.map(|line| line as usize),
                    };
                    this.hub.update(cx, |hub, cx| hub.want(want, cx));
                }))
        });
        let view = v_flex()
            .px(px(12.))
            .py(px(7.))
            .gap(px(4.))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(ui::title(remark.author.clone()))
                    .children(place),
            )
            .child(div().child(ui::visible(&remark.text)));
        let Some(thread) = &remark.thread else {
            return view;
        };
        let author = remark.author.clone();
        let id = thread.id.clone();
        let answering = self.answers.get(&thread.id);
        let actions = match answering {
            None => {
                let resolvable = thread.resolvable && !remark.resolved;
                let id = id.clone();
                v_flex().child(
                    h_flex()
                        .gap(px(4.))
                        .child(
                            quiet(("answer", at), cx)
                                .label(t("Ответить"))
                                .accessibility_label(fill("Ответить: {0}", &[&author]))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let input =
                                        cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 8));
                                    input.update(cx, |input, cx| input.focus(window, cx));
                                    cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                                        if let InputEvent::Change = event {
                                            cx.notify();
                                        }
                                    })
                                    .detach();
                                    this.answers.insert(id.clone(), input);
                                    cx.notify();
                                })),
                        )
                        .when(resolvable, |this| {
                            this.child(
                                quiet(("resolve", at), cx)
                                    .label(t("Отметить решённым"))
                                    .accessibility_label(fill("Отметить решённым: {0}", &[&author]))
                                    .disabled(busy.is_some())
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.reply(at, true, cx)),
                                    ),
                            )
                        }),
                )
            }
            Some(input) => {
                let empty = input.read(cx).value().trim().is_empty();
                let sending = busy.as_deref() == Some(format!("reply {id}").as_str());
                let id = id.clone();
                v_flex()
                    .gap(px(4.))
                    .child(Textarea::new(input).aria_label(fill("Ответ: {0}", &[&author])))
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .child(
                                plain(
                                    ("send-answer", at),
                                    if sending {
                                        t("Отправляю…")
                                    } else {
                                        t("Отправить ответ")
                                    },
                                )
                                .disabled(busy.is_some() || empty)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.reply(at, false, cx)),
                                ),
                            )
                            .child(
                                quiet(("cancel-answer", at), cx)
                                    .label(t("Отмена"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.answers.remove(&id);
                                        cx.notify();
                                    })),
                            ),
                    )
            }
        };
        view.child(actions)
            .children(self.failed(&format!("reply {}", thread.id), cx))
    }

    fn view(
        &self,
        info: &Info,
        pull: &pr::Pull,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = palette(cx);
        let panel = self.panel.read(cx);
        let busy = panel.busy.clone();
        let live = pull.open();
        let (state, background, ink) = match pull.state {
            State::Open => (t("Открыт"), p.added, p.added_ink),
            State::Draft => (t("Черновик"), p.surface, p.ink),
            State::Merged => (t("Слит"), p.chosen, p.accent),
            State::Closed => (t("Закрыт"), p.removed, p.removed_ink),
        };
        let review = match pull.review.as_str() {
            "" => None,
            "Approved" => Some(t("Одобрен")),
            "Changes requested" => Some(t("Нужны правки")),
            "Review required" => Some(t("Ждёт ревью")),
            other => Some(other),
        };
        let about = h_flex()
            .flex_wrap()
            .gap(px(10.))
            .child(
                div()
                    .px(px(7.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(p.line)
                    .bg(background)
                    .text_color(ink)
                    .text_size(ui::SMALL)
                    .child(state),
            )
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(ui::SMALL)
                    .child(ui::visible(&format!("{} ← {}", pull.base, pull.head))),
            )
            .children(
                review
                    .filter(|_| live)
                    .map(|review| muted(review.to_owned(), cx)),
            )
            .when(pull.conflicts && live, |this| {
                this.child(problem(t("Конфликты"), cx))
            });
        let mut view = v_flex().gap(px(14.)).child(about);
        if !pull.body.trim().is_empty() {
            let id = format!("body-{}", pull.url);
            view = view.child(ui::description(id, &pull.body, window, cx));
        }
        if info.dirty > 0 && live {
            let words = fill("Не закоммичено файлов: {0}", &[&info.dirty]);
            view = view.child(div().text_color(p.warning).child(words));
        }
        if pull.unpushed > 0 && live {
            let label = match busy.as_deref() {
                Some("push") => t("Отправляю…").to_owned(),
                _ => {
                    let words = many(pull.unpushed, "коммит", "коммита", "коммитов");
                    fill("Отправить {0}", &[&words])
                }
            };
            view = view
                .child(
                    h_flex().child(
                        plain("push", label).disabled(busy.is_some()).on_click(
                            cx.listener(|this, _, _, cx| this.simple("push", Of::Push, cx)),
                        ),
                    ),
                )
                .children(self.failed("push", cx));
        }
        if live {
            view = view.child(
                v_flex()
                    .gap(px(2.))
                    .child(
                        Switch::new("watch")
                            .label(t("Чинить упавшие проверки и конфликты"))
                            .checked(self.watched == Some(true))
                            .disabled(self.watched.is_none())
                            .on_click(
                                cx.listener(|this, on: &bool, _, cx| this.watch(Some(*on), cx)),
                            ),
                    )
                    .child(muted(t("Агент получит их сам"), cx))
                    .children(self.unwatched.clone().map(|error| problem(error, cx))),
            );
        }
        if !pull.checks.is_empty() {
            view = view.child(self.checks(pull, cx));
        }
        if !pull.remarks.is_empty() {
            view = view.child(self.remarks(pull, cx));
        }
        if live {
            view = view.child(self.merge(pull, cx));
        } else if pull.state == State::Merged {
            let row = self.hub.read(cx).rows.get(&self.session);
            let archived = row.is_some_and(|row| row.archived);
            let done = row.map_or(t("Убрать в завершённые"), session_menu::done_label);
            view = view.child(
                v_flex()
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .child(ui::symbol(IconName::Check, cx).text_color(p.added_ink))
                            .child(fill("Слито в {0}", &[&pull.base])),
                    )
                    .child(match archived {
                        true => muted(t("Сессия в завершённых."), cx),
                        false => h_flex().child(solid("finish", done).on_click(cx.listener(
                            |this, _, _, cx| {
                                let session = this.session.clone();
                                this.hub
                                    .update(cx, |hub, cx| hub.tell(&session, Do::Done(true), cx));
                            },
                        ))),
                    }),
            );
        }
        view
    }

    fn checks(&self, pull: &pr::Pull, cx: &mut Context<Self>) -> Div {
        let mut checks: Vec<&Check> = pull.checks.iter().collect();
        checks.sort_by_key(|check| check.outcome);
        let passed = checks
            .iter()
            .filter(|c| c.outcome == Outcome::Passed)
            .count();
        let run = checks
            .iter()
            .filter(|c| c.outcome != Outcome::Skipped)
            .count();
        let line = palette(cx).line;
        let mut list = card(cx);
        for (at, check) in checks.into_iter().enumerate() {
            let check = self.check(at, check, pull.open(), cx);
            list = list.child(check.when(at > 0, |this| this.border_t_1().border_color(line)));
        }
        v_flex()
            .gap(px(6.))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(ui::title(t("Проверки")))
                    .child(muted(fill("Прошли {0} из {1}", &[&passed, &run]), cx)),
            )
            .child(list)
    }

    fn remarks(&self, pull: &pr::Pull, cx: &mut Context<Self>) -> Div {
        let line = palette(cx).line;
        let (resolved, open): (Vec<_>, Vec<_>) = pull
            .remarks
            .iter()
            .enumerate()
            .partition(|(_, remark)| remark.resolved);
        let list = |remarks: &[(usize, &Remark)], cx: &mut Context<Self>| {
            let mut list = card(cx);
            for (n, (at, remark)) in remarks.iter().enumerate() {
                let remark = self.remark(*at, remark, cx);
                list = list.child(remark.when(n > 0, |this| this.border_t_1().border_color(line)));
            }
            list
        };
        let words = match open.len() {
            0 => t("Все решены").to_owned(),
            count => fill("Не решены: {0}", &[&count]),
        };
        let mut view = v_flex().gap(px(8.)).child(
            h_flex()
                .gap(px(8.))
                .child(ui::title(t("Замечания")))
                .child(muted(words, cx)),
        );
        if !open.is_empty() {
            view = view.child(list(&open, cx)).child(h_flex().child(
                plain("all-remarks", t("Отправить агенту нерешённые")).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(pull) = this.pull(cx) {
                            this.tell_agent(remarks_text(&pull), cx);
                        }
                    },
                )),
            ));
        }
        if !resolved.is_empty() {
            let chevron = match self.resolved_shown {
                true => IconName::ChevronDown,
                false => IconName::ChevronRight,
            };
            view = view.child(
                h_flex().child(
                    quiet("resolved", cx)
                        .icon(chevron)
                        .label(fill("Решённые: {0}", &[&resolved.len()]))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.resolved_shown = !this.resolved_shown;
                            cx.notify();
                        })),
                ),
            );
            if self.resolved_shown {
                view = view.child(list(&resolved, cx));
            }
        }
        view
    }

    fn merge(&self, pull: &pr::Pull, cx: &mut Context<Self>) -> Div {
        let busy = self.panel.read(cx).busy.clone();
        let draft = pull.state == State::Draft;
        let hard = match (draft, pull.conflicts) {
            (true, _) => {
                Some(t("Черновик слить нельзя: сначала отметьте, что он готов к ревью.").to_owned())
            }
            (_, true) => Some(fill(
                "Есть конфликты с {0}. Разрешите их и отправьте коммиты.",
                &[&pull.base],
            )),
            _ => None,
        };
        let has = |outcome| pull.checks.iter().any(|check| check.outcome == outcome);
        let soft = if has(Outcome::Failed) {
            Some(t("Есть упавшие проверки."))
        } else if has(Outcome::Pending) {
            Some(t("Проверки ещё идут."))
        } else {
            None
        };
        let mut view = v_flex().gap(px(8.));
        if draft {
            let label = match busy.as_deref() {
                Some("ready") => t("Отмечаю…"),
                _ => t("Готов к ревью"),
            };
            view = view
                .child(
                    h_flex().child(
                        solid("ready", label)
                            .disabled(busy.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.change("ready", cx))),
                    ),
                )
                .children(self.failed("ready", cx));
        }
        let merging = if busy.as_deref() == Some("merge") {
            t("Сливаю…")
        } else {
            t("Слить")
        };
        let button = match draft {
            true => plain("merge", merging),
            false => solid("merge", merging),
        };
        let how = self.how;
        let name = hows().iter().find(|h| h.0 == how).map_or("", |h| h.1);
        let this = cx.entity().downgrade();
        view = view.child(
            h_flex()
                .gap(px(8.))
                .child(
                    button
                        .disabled(busy.is_some() || hard.is_some() || soft.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.do_merge(cx))),
                )
                .child(
                    quiet("how", cx)
                        .label(name)
                        .accessibility_label(fill("Способ слияния: {0}", &[&name]))
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu, _, _| {
                            for (value, name) in hows() {
                                let this = this.clone();
                                let item = PopupMenuItem::new(name).checked(value == how);
                                menu = menu.item(item.on_click(move |_, _, cx| {
                                    remember("merge", json!(value));
                                    let _ = this.update(cx, |this, cx| {
                                        this.how = value;
                                        cx.notify();
                                    });
                                }));
                            }
                            menu
                        }),
                ),
        );
        if let Some(why) = hard.clone().or_else(|| soft.map(str::to_owned)) {
            view = view.child(muted(why, cx));
        }
        if let (None, Some(soft)) = (&hard, soft) {
            if self.sure.as_ref() == Some(&pull.commit) {
                view = view.child(
                    ui::asking(cx)
                        .child(format!(
                            "{soft} {}",
                            fill("Всё равно слить в {0}?", &[&pull.base])
                        ))
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .child(
                                    plain("sure", t("Да, слить"))
                                        .disabled(busy.is_some())
                                        .on_click(cx.listener(|this, _, _, cx| this.do_merge(cx))),
                                )
                                .child(plain("unsure", t("Отмена")).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.sure = None;
                                        cx.notify();
                                    },
                                ))),
                        ),
                );
            } else {
                let commit = pull.commit.clone();
                view = view.child(
                    h_flex().child(
                        plain("anyway", t("Слить всё равно"))
                            .disabled(busy.is_some())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sure = Some(commit.clone());
                                cx.notify();
                            })),
                    ),
                );
            }
        }
        view.children(self.failed("merge", cx))
    }

    fn do_merge(&mut self, cx: &mut Context<Self>) {
        let Some(pull) = self.pull(cx) else {
            return;
        };
        self.sure = None;
        let what = Of::MergePull {
            number: pull.number,
            how: self.how.into(),
            commit: pull.commit,
        };
        self.simple("merge", what, cx);
    }
}

impl Render for Pull {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let replied = self
            .panel
            .update(cx, |panel, _| std::mem::take(&mut panel.replied));
        self.answers.retain(|id, _| !replied.contains(id));
        let panel = self.panel.read(cx);
        let (info, lost, loading) = (panel.info.clone(), panel.lost.clone(), panel.loading);
        let failed = panel
            .failed
            .clone()
            .filter(|f| f.0 == "close" || f.0 == "reopen");
        let pull = info.as_ref().and_then(|info| info.pull.as_ref());

        let pending = pull.is_some_and(|pull| {
            pull.open()
                && pull
                    .checks
                    .iter()
                    .any(|check| check.outcome == Outcome::Pending)
        });
        if std::mem::take(&mut self.due) {
            self.poll = None;
            if self.panel.read(cx).busy.is_none() {
                self.load(cx);
            }
        }
        if pending && self.poll.is_none() {
            // Only a panel that is drawn takes notice, so a hidden one does not ask.
            self.poll = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.due = true;
                    cx.notify();
                });
            }));
        }

        let bar = self.bar(pull, cx);
        let mut body = v_flex().w_full().max_w(px(560.)).gap(px(14.));
        if let Some(lost) = &lost {
            body = body.child(problem(lost.clone(), cx)).child(
                h_flex().child(
                    plain("again", t("Повторить"))
                        .disabled(loading)
                        .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                ),
            );
        }
        body = body.children(failed.map(|failed| problem(failed.1, cx)));
        body = match &info {
            None if lost.is_some() => body,
            None => body.child(muted(t("Загружаю…"), cx)),
            Some(info) if !info.remote => body.child(
                v_flex()
                    .gap(px(4.))
                    .child(t("У проекта нет удалённого репозитория."))
                    .child(muted(t("Добавьте его и обновите панель:"), cx))
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(ui::SMALL)
                            .child("git remote add origin …"),
                    ),
            ),
            Some(info) => match &info.pull {
                Some(pull) => body.child(self.view(info, pull, window, cx)),
                None => body.child(self.new_pull(info, window, cx)),
            },
        };
        v_flex().size_full().min_w_0().child(bar).child(
            div()
                .id("pull-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(16.))
                .py(px(14.))
                .child(body),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn names_of_branches_and_texts_for_the_agent() {
        assert_eq!(slug("Почини вход: щётка №2"), "pochini-vhod-schetka-2");
        assert_eq!(slug("!!!"), "changes");
        let log = "я\n".repeat(100);
        let text = fix_text(7, "test", &log);
        assert_eq!(text.matches('я').count(), 60);
        assert!(!fix_text(7, "test", "").contains("```"));
    }
}
