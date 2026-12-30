use crate::api::Api;
use crate::hub::{Hub, Told};
use crate::screen;
use crate::theme::palette;
use crate::ui::{self, blank, folder_name, icon, moment, muted, plain, solid};
use crate::words::{fill, is_english, t};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::flows::{Flow, Run, State, Step};
use pairbench::look::Query;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

fn example() -> &'static str {
    t("name: Разбор новых задач
# Уберите знаки #, чтобы запускать по расписанию
# when:
#   schedule: workdays 09:00
steps:
  - agent: |
      Прочитай новые задачи. Для каждой найди причину в коде и напиши, что менять.
  - ask: Начать работу над этими задачами?
  - run: npm test
")
}

#[derive(Clone, Deserialize)]
struct FlowFile {
    project: PathBuf,
    file: String,
    text: String,
    hook: Option<String>,
    trusted: bool,
    next: Option<u64>,
    error: Option<String>,
    flow: Option<Flow>,
}

#[derive(Deserialize)]
struct Listed {
    flows: Vec<FlowFile>,
    runs: Vec<Run>,
}

#[derive(Clone, PartialEq)]
enum Selected {
    Run {
        worker: String,
        id: String,
    },
    File {
        worker: String,
        project: PathBuf,
        file: String,
    },
    New {
        worker: String,
        project: PathBuf,
    },
}

#[derive(Default)]
struct Last(Option<Selected>);

impl Global for Last {}

pub async fn news(api: Api, worker: String, failed: bool) -> anyhow::Result<Option<Run>> {
    let listed = api.worker::<Listed>(&worker, Query::Flows).await?;
    let wanted = |run: &Run| match run.state {
        State::Failed => failed && !run.seen,
        State::Waiting | State::Interrupted => !failed,
        _ => false,
    };
    let at = |run: &Run| run.done.last().map_or(0, |done| done.to).max(run.since);
    Ok(listed.runs.into_iter().filter(wanted).max_by_key(at))
}

pub fn choose(run: Option<(String, String)>, cx: &mut App) {
    cx.default_global::<Last>().0 = run.map(|(worker, id)| Selected::Run { worker, id });
}

fn state_words(state: State) -> &'static str {
    match state {
        State::Running => t("Идёт"),
        State::Waiting => t("Ждёт вас"),
        State::Interrupted => t("Прерван"),
        State::Failed => t("Ошибка"),
        State::Done => t("Готово"),
        State::Stopped => t("Остановлен"),
    }
}

fn goes_on(state: State) -> bool {
    matches!(state, State::Running | State::Waiting | State::Interrupted)
}

fn schedule(written: &str) -> String {
    let lower = written.trim().to_lowercase();
    let (first, rest) = lower
        .split_once(char::is_whitespace)
        .unwrap_or((&lower, ""));
    let rest = rest.trim_start();
    if first == "every" {
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        let (count, unit) = rest.split_at(digits);
        let unit = unit.trim_start();
        if count.is_empty() || !unit.starts_with(|c: char| c.is_ascii_lowercase()) {
            return written.into();
        }
        let every = match unit.chars().next() {
            Some('m') => t("Каждые {0} мин"),
            Some('h') => t("Каждые {0} ч"),
            _ => t("Каждые {0} дн."),
        };
        return fill(every, &[&count]);
    }
    let days = match first {
        "daily" => t("Каждый день").to_owned(),
        "workdays" | "weekdays" => t("По будням").to_owned(),
        _ => {
            let days: Vec<&str> = first
                .split(',')
                .map(|day| match day.get(..3).unwrap_or(day) {
                    "mon" => t("пн"),
                    "tue" => t("вт"),
                    "wed" => t("ср"),
                    "thu" => t("чт"),
                    "fri" => t("пт"),
                    "sat" => t("сб"),
                    "sun" => t("вс"),
                    _ => day,
                })
                .collect();
            fill("По дням: {0}", &[&days.join(", ")])
        }
    };
    match rest.contains(':') {
        true => fill("{0} в {1}", &[&days, &rest]),
        false => fill("{0} в {1}", &[&days, &format!("{rest}:00")]),
    }
}

fn causes(flow: Option<&Flow>) -> Vec<String> {
    let Some(when) = flow.map(|flow| &flow.when) else {
        return Vec::new();
    };
    [
        when.schedule
            .as_deref()
            .map(|written| format!("{}.", schedule(written))),
        when.webhook.then(|| t("По запросу на вебхук.").into()),
        when.pull.then(|| t("Когда открывают pull request.").into()),
        when.issue.then(|| t("Когда заводят задачу.").into()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn cause(said: &str) -> String {
    let number = |kind: &str| {
        let number = said.strip_prefix(kind)?.strip_prefix(" #")?;
        let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
        digits.then_some(number)
    };
    match said {
        "" => t("вручную").into(),
        "webhook" => t("вебхуком").into(),
        _ => match (number("pull"), number("issue")) {
            (Some(n), _) => fill("по PR {0}", &[&format!("#{n}")]),
            (_, Some(n)) => fill("по задаче {0}", &[&format!("#{n}")]),
            _ => t("по расписанию").into(),
        },
    }
}

fn title(step: &Step) -> String {
    let long = step
        .agent
        .as_deref()
        .or(step.run.as_deref())
        .unwrap_or_default();
    let first = long.trim().lines().next().unwrap_or_default();
    step.name
        .clone()
        .or_else(|| step.ask.clone())
        .unwrap_or_else(|| first.into())
}

fn about(step: &Step) -> String {
    match (&step.run, &step.agent, &step.model) {
        (Some(run), ..) => {
            let first = run.trim().lines().next().unwrap_or_default();
            match step.name.is_some() || step.ask.is_some() {
                true => fill("Команда {0}", &[&first]),
                false => t("Команда").into(),
            }
        }
        (_, Some(_), Some(model)) => fill("Агент: {0}", &[model]),
        (_, Some(_), None) => t("Агент").into(),
        _ => t("Вопрос вам").into(),
    }
}

/// `None` is a step that has not begun.
fn state_of(run: &Run, at: usize) -> Option<State> {
    let done = run.done.len();
    if at < done {
        let failed = run.done[at].failed || run.state == State::Failed && at == done - 1;
        return Some(if failed { State::Failed } else { State::Done });
    }
    let over = matches!(run.state, State::Done | State::Failed);
    (at == done && !over).then_some(run.state)
}

fn took(from: u64, to: u64) -> String {
    match to.saturating_sub(from) {
        s @ 0..60 => fill("{0} с", &[&s]),
        s @ 60..3600 => fill("{0} мин", &[&((s + 30) / 60)]),
        s => {
            let hours = format!("{:.1}", s as f64 / 3600.);
            let hours = match is_english() {
                true => hours,
                false => hours.replace('.', ","),
            };
            fill("{0} ч", &[&hours])
        }
    }
}

fn file_name(name: &str) -> String {
    let name = name.trim();
    match name.ends_with(".yaml") || name.ends_with(".yml") {
        true => name.into(),
        false => format!("{name}.yaml"),
    }
}

fn dot(state: State, cx: &App) -> Div {
    let p = palette(cx);
    let mark = div().size(px(8.)).flex_none().rounded_full();
    match state {
        State::Running => mark.border_2().border_color(p.accent),
        State::Waiting | State::Interrupted => mark.bg(p.warning),
        State::Stopped => mark.bg(p.muted),
        State::Failed => mark.bg(p.danger),
        State::Done => mark,
    }
}

pub struct Flows {
    worker: String,
    dir: PathBuf,
    hub: Entity<Hub>,
    told: HashMap<String, Listed>,
    errors: BTreeMap<String, String>,
    asked: HashMap<String, u64>,
    selected: Option<Selected>,
    busy: bool,
    failed: String,
    copied: bool,
    name: Entity<InputState>,
    editor: Entity<TextareaState>,
    /// What was last put into the editor or typed there.
    shown: String,
    /// Steps whose output was folded or unfolded by hand.
    turned: HashSet<usize>,
    _subscriptions: Vec<Subscription>,
    _poll: Task<()>,
}

impl Flows {
    pub fn new(
        worker: String,
        project: PathBuf,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("Имя файла, например triage.yaml"))
        });
        let editor = cx.new(|cx| TextareaState::new(window, cx).soft_wrap(false));
        let _subscriptions = vec![
            // A worker that comes online is asked at once, not at the next tick.
            cx.subscribe(&hub, |this, _, told, cx| {
                if matches!(told, Told::List) {
                    for worker in this.online(cx) {
                        if !this.asked.contains_key(&worker) {
                            this.read(worker, cx);
                        }
                    }
                    cx.notify();
                }
            }),
            cx.observe(&name, |_, _, cx| cx.notify()),
            cx.subscribe(&editor, |this, editor, event: &InputEvent, cx| {
                let text = editor.read(cx).value();
                if matches!(event, InputEvent::Change)
                    && *text != *this.shown
                    && let Some(key) = this.draft_key()
                {
                    this.shown = text.to_string();
                    screen::keep(&key, Some(this.shown.clone()), cx);
                    cx.notify();
                }
            }),
        ];
        let _poll = cx.spawn(async move |this, cx| {
            loop {
                let asked = this.update(cx, |this, cx| {
                    let online = this.online(cx).into_iter();
                    online
                        .map(|worker| this.ask(worker, cx))
                        .collect::<Vec<_>>()
                });
                let Ok(asked) = asked else { return };
                for (worker, mine, work) in asked {
                    let said = work.await;
                    let applied = this.update(cx, |this, cx| this.apply(worker, mine, said, cx));
                    if applied.is_err() {
                        return;
                    }
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        });
        let last = cx.try_global::<Last>().and_then(|last| last.0.clone());
        // What belongs to another project is not shown under the one chosen now.
        let selected = last.filter(|selected| match selected {
            Selected::Run { .. } => true,
            Selected::File {
                worker: w,
                project: p,
                ..
            }
            | Selected::New {
                worker: w,
                project: p,
            } => *w == worker && *p == project,
        });
        Self {
            worker,
            dir: project,
            hub,
            told: HashMap::new(),
            errors: BTreeMap::new(),
            asked: HashMap::new(),
            selected,
            busy: false,
            failed: String::new(),
            copied: false,
            name,
            editor,
            shown: String::new(),
            turned: HashSet::new(),
            _subscriptions,
            _poll,
        }
    }

    fn api(&self, cx: &App) -> Api {
        self.hub.read(cx).api.clone()
    }

    fn online(&self, cx: &App) -> Vec<String> {
        let workers = self.hub.read(cx).workers.values();
        workers
            .filter(|worker| worker.online)
            .map(|worker| worker.name.clone())
            .collect()
    }

    fn ask(
        &mut self,
        worker: String,
        cx: &App,
    ) -> (
        String,
        u64,
        impl Future<Output = anyhow::Result<Listed>> + use<>,
    ) {
        let mine = self.asked.entry(worker.clone()).or_default();
        *mine += 1;
        let mine = *mine;
        let work = self.api(cx).worker::<Listed>(&worker, Query::Flows);
        (worker, mine, work)
    }

    fn apply(
        &mut self,
        worker: String,
        mine: u64,
        said: anyhow::Result<Listed>,
        cx: &mut Context<Self>,
    ) {
        if self.asked.get(&worker) != Some(&mine) {
            return;
        }
        match said {
            Ok(listed) => {
                self.errors.remove(&worker);
                self.told.insert(worker, listed);
                if cx.active_window().is_some() {
                    self.see(cx);
                }
            }
            Err(error) => {
                self.errors.insert(worker, error.to_string());
            }
        }
        cx.notify();
    }

    fn read(&mut self, worker: String, cx: &mut Context<Self>) {
        let (worker, mine, work) = self.ask(worker, cx);
        crate::hub::when_done(work, cx, move |this, said, cx| {
            this.apply(worker, mine, said, cx)
        });
    }

    fn file(&self) -> Option<&FlowFile> {
        let Some(Selected::File {
            worker,
            project,
            file,
        }) = &self.selected
        else {
            return None;
        };
        let flows = &self.told.get(worker)?.flows;
        flows
            .iter()
            .find(|f| f.project == *project && f.file == *file)
    }

    fn run(&self) -> Option<&Run> {
        let Some(Selected::Run { worker, id }) = &self.selected else {
            return None;
        };
        let online = self.told.get(worker)?;
        online.runs.iter().find(|run| run.id == *id)
    }

    fn draft_key(&self) -> Option<String> {
        match self.selected.as_ref()? {
            Selected::Run { .. } => None,
            Selected::File {
                worker,
                project,
                file,
            } => Some(format!("{}\n{file}", screen::key("flow", worker, project))),
            Selected::New { worker, project } => Some(screen::key("flow", worker, project)),
        }
    }

    fn text(&self, cx: &App) -> String {
        if let Some(draft) = self.draft_key().and_then(|key| screen::kept(&key, cx)) {
            return draft;
        }
        match (&self.selected, self.file()) {
            (_, Some(file)) => file.text.clone(),
            (Some(Selected::New { .. }), _) => example().into(),
            _ => String::new(),
        }
    }

    fn show(&mut self, next: Option<Selected>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = next.clone();
        cx.default_global::<Last>().0 = next;
        self.see(cx);
        self.failed.clear();
        self.copied = false;
        self.turned.clear();
        self.name
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn see(&mut self, cx: &mut Context<Self>) {
        let Some(Selected::Run { worker, id }) = self.selected.clone() else {
            return;
        };
        let unseen = self
            .run()
            .is_some_and(|run| run.state == State::Failed && !run.seen);
        if !unseen {
            return;
        }
        let seen = self
            .api(cx)
            .worker::<Value>(&worker, Query::SeenFlow(id.clone()));
        crate::hub::when_done(seen, cx, move |this, said, cx| {
            if said.is_ok() {
                this.read(worker, cx);
            }
        });
    }

    /// Asks a worker to do something, then for its list, and only then goes on.
    fn act(
        &mut self,
        worker: String,
        query: Query,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Value, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.failed.clear();
        let on = self.selected.clone();
        let api = self.api(cx);
        let work = api.worker::<Value>(&worker, query);
        cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            let Ok((worker, mine, list)) = this.update(cx, |this, cx| this.ask(worker, cx)) else {
                return;
            };
            let said = list.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.apply(worker, mine, said, cx);
                this.busy = false;
                match done {
                    Ok(value) => then(this, value, window, cx),
                    Err(error) if this.selected == on => this.failed = error.to_string(),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Answers a run, goes on with it or stops it.
    fn on_run(
        &mut self,
        query: impl FnOnce(String) -> Query,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(Selected::Run { worker, id }) = self.selected.clone() {
            self.act(worker, query(id), window, cx, |_, _, _, _| {});
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.selected.clone();
        let (worker, project, file, new) = match was.clone() {
            Some(Selected::File {
                worker,
                project,
                file,
            }) => (worker, project, file, false),
            Some(Selected::New { worker, project }) => {
                let name = self.name.read(cx).value();
                if name.trim().is_empty() {
                    return;
                }
                (worker, project, file_name(&name), true)
            }
            _ => return,
        };
        let listed = self
            .told
            .get(&worker)
            .map_or(&[][..], |listed| &listed.flows);
        if new
            && listed
                .iter()
                .any(|f| f.project == project && f.file == file)
        {
            self.failed = fill("Файл {0} уже есть.", &[&file]);
            return cx.notify();
        }
        let Some(key) = self.draft_key() else { return };
        let query = Query::WriteFlow {
            project: project.clone(),
            file: file.clone(),
            text: Some(self.text(cx)),
        };
        self.act(
            worker.clone(),
            query,
            window,
            cx,
            move |this, _, window, cx| {
                screen::keep(&key, None, cx);
                if new && this.selected == was {
                    let next = Selected::File {
                        worker,
                        project,
                        file,
                    };
                    this.show(Some(next), window, cx);
                }
            },
        );
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.selected.clone();
        let Some(Selected::File {
            worker,
            project,
            file,
        }) = was.clone()
        else {
            return;
        };
        let Some(key) = self.draft_key() else { return };
        let query = Query::WriteFlow {
            project,
            file,
            text: None,
        };
        self.act(worker, query, window, cx, move |this, _, window, cx| {
            screen::keep(&key, None, cx);
            if this.selected == was {
                this.show(None, window, cx);
            }
        });
    }

    fn ask_remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.file() else { return };
        let title = fill("Удалить файл {0}?", &[&ui::visible(&file.file)]);
        let (this, on) = (cx.weak_entity(), self.selected.clone());
        screen::confirm(
            title,
            t("Удалить"),
            true,
            window,
            cx,
            move |window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.selected == on {
                        this.remove(window, cx);
                    }
                });
            },
        );
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.selected.clone();
        let Some(Selected::File {
            worker,
            project,
            file,
        }) = was.clone()
        else {
            return;
        };
        let query = Query::StartFlow { project, file };
        self.act(
            worker.clone(),
            query,
            window,
            cx,
            move |this, id, window, cx| {
                if let Value::String(id) = id
                    && this.selected == was
                {
                    this.show(Some(Selected::Run { worker, id }), window, cx);
                }
            },
        );
    }

    fn list(&self, online: &[String], cx: &mut Context<Self>) -> AnyElement {
        let mut list = screen::list();
        for (worker, error) in &self.errors {
            if online.contains(worker) {
                list = list.child(screen::failure(format!("{worker}: {error}"), cx));
            }
        }
        let workers = &self.hub.read(cx).workers;
        let mut known: Vec<_> = self.told.iter().collect();
        known.retain(|(worker, _)| workers.contains_key(*worker));
        known.sort_by_key(|(worker, _)| *worker);
        let going: Vec<(&String, &Run)> = known
            .into_iter()
            .flat_map(|(worker, listed)| listed.runs.iter().map(move |run| (worker, run)))
            .filter(|(_, run)| goes_on(run.state) || run.state == State::Failed && !run.seen)
            .collect();
        if !going.is_empty() {
            list = list.child(screen::group(t("Запуски"), cx));
        }
        for (at, (worker, run)) in going.into_iter().enumerate() {
            let next = Selected::Run {
                worker: worker.clone(),
                id: run.id.clone(),
            };
            let name = match run.flow.name.as_str() {
                "" => run.file.clone(),
                name => name.to_owned(),
            };
            let other = (run.project != self.dir).then(|| folder_name(&run.project));
            let place = fill("{0} на {1}", &[&folder_name(&run.project), &worker]);
            let tip = format!("{}, {place}", state_words(run.state));
            let on = self.selected.as_ref() == Some(&next);
            let row = ui::reachable(ui::row(("going", at), on, cx), cx)
                .w_full()
                .flex_none()
                .role(Role::Button)
                .aria_label(format!("{name}, {}", state_words(run.state)))
                .child(dot(run.state, cx))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .children(other.map(|other| muted(other, cx).flex_none()))
                .tooltip(ui::tip(tip))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show(Some(next.clone()), window, cx)
                }));
            list = list.child(row);
        }
        list = list.child(screen::group(t("Файлы"), cx));
        let listed = self.told.get(&self.worker);
        let away = !online.contains(&self.worker);
        if away {
            let text = fill("Воркер {0} не на связи.", &[&self.worker]);
            list = list.child(screen::note(text, cx));
        }
        let Some(listed) = listed else {
            if !away && !self.errors.contains_key(&self.worker) {
                list = list.child(screen::note(t("Загружаю…"), cx));
            }
            return list.into_any_element();
        };
        let files = listed.flows.iter().filter(|f| f.project == self.dir);
        let mut none = true;
        for (at, file) in files.enumerate() {
            none = false;
            let next = Selected::File {
                worker: self.worker.clone(),
                project: file.project.clone(),
                file: file.file.clone(),
            };
            let name = file.flow.as_ref().map(|flow| flow.name.clone());
            let name = name
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| file.file.clone());
            let short = match file.error {
                Some(_) => Some(t("ошибка").to_owned()),
                None => file.next.map(moment),
            };
            let on = self.selected.as_ref() == Some(&next);
            list = list.child(screen::item(("flow", at), on, name, short, cx).on_click(
                cx.listener(move |this, _, window, cx| this.show(Some(next.clone()), window, cx)),
            ));
        }
        if none {
            let text = t("В проекте нет воркфлоу. Они лежат в .pairbench/workflows.");
            list = list.child(screen::note(text, cx));
        }
        list.into_any_element()
    }

    fn away(&self, worker: &str, cx: &App) -> Option<Div> {
        let away = !self.online(cx).iter().any(|name| name == worker);
        away.then(|| {
            let words = fill("Воркер {0} не на связи.", &[&worker]);
            muted(words, cx).text_color(palette(cx).warning)
        })
    }

    fn wrong(&self, cx: &App) -> Option<Div> {
        (!self.failed.is_empty()).then(|| ui::problem(self.failed.clone(), cx).flex_none())
    }

    fn yaml(&self, cx: &App) -> Div {
        let mono = cx.theme().mono_font_family.clone();
        div()
            .flex_1()
            .min_h(px(240.))
            .w_full()
            .font_family(mono)
            .text_size(ui::SMALL)
            .on_action(|_: &Escape, window, cx| window.focus_next(cx))
            .child(
                Textarea::new(&self.editor)
                    .h(relative(1.))
                    .appearance(false)
                    .aria_label(t("YAML воркфлоу")),
            )
    }

    fn run_page(&self, worker: &str, run: &Run, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let busy = self.busy || self.away(worker, cx).is_some();
        let started = fill(
            "Запущен {0}, {1}",
            &[&cause(&run.cause), &moment(run.started)],
        );
        let bar = ui::bar(cx)
            .child(muted(started, cx).flex_1().min_w_0().truncate())
            .when(goes_on(run.state), |this| {
                this.child(plain("stop", t("Остановить")).disabled(busy).on_click(
                    cx.listener(|this, _, window, cx| this.on_run(Query::StopFlow, window, cx)),
                ))
            });
        let name = match run.flow.name.as_str() {
            "" => &run.file,
            name => name,
        };
        let colour = if run.state == State::Failed {
            p.danger
        } else {
            p.muted
        };
        let place = fill("{0} на {1}", &[&folder_name(&run.project), &worker]);
        let place = format!("{}, {place}", state_words(run.state));
        let mut column = v_flex()
            .child(ui::heading(name.to_owned()))
            .child(div().text_size(ui::SMALL).text_color(colour).child(place))
            .children(self.away(worker, cx))
            .children(self.wrong(cx));
        if run.state == State::Waiting {
            let question = run
                .flow
                .steps
                .get(run.done.len())
                .and_then(|step| step.ask.clone());
            let step = Some(run.done.len());
            let answer =
                |id: &'static str, name: &'static str, yes: bool, cx: &mut Context<Self>| {
                    let button = if yes {
                        solid(id, name)
                    } else {
                        plain(id, name)
                    };
                    button
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.on_run(|run| Query::AnswerFlow { run, step, yes }, window, cx)
                        }))
                };
            let yes = answer("yes", t("Да, продолжить"), true, cx);
            let no = answer("no", t("Остановить"), false, cx);
            column = column.child(
                ui::asking(cx)
                    .child(ui::title(question.unwrap_or_default()))
                    .child(h_flex().gap(px(6.)).child(yes).child(no)),
            );
        } else if matches!(run.state, State::Interrupted | State::Failed) {
            let interrupted = run.state == State::Interrupted;
            let words = if interrupted {
                t(
                    "Запуск прервался, и шаг мог выполниться наполовину. Проверьте, что он успел сделать.",
                )
            } else {
                t("Шаг закончился ошибкой, она в его выводе.")
            };
            let resume =
                |id: &'static str, name: &'static str, skip: bool, cx: &mut Context<Self>| {
                    let button = if skip {
                        plain(id, name)
                    } else {
                        solid(id, name)
                    };
                    button
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.on_run(|run| Query::ResumeFlow { run, skip }, window, cx)
                        }))
                };
            let again = resume("again", t("Повторить шаг"), false, cx);
            let next = resume("next", t("Пропустить шаг"), true, cx);
            column = column.child(
                ui::asking(cx).child(words).child(
                    h_flex()
                        .gap(px(6.))
                        .child(again)
                        .child(next)
                        .when(interrupted, |this| {
                            this.child(plain("give-up", t("Остановить")).disabled(busy).on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.on_run(Query::StopFlow, window, cx)
                                }),
                            ))
                        }),
                ),
            );
        }
        let mut steps = ui::card(cx);
        for (at, step) in run.flow.steps.iter().enumerate() {
            let state = state_of(run, at);
            let done = run.done.get(at);
            let session = match done {
                Some(done) => done.session.clone(),
                None => run.session.clone().filter(|_| at == run.done.len()),
            };
            let session = session.filter(|id| self.hub.read(cx).rows.contains_key(id));
            let mark = match state {
                Some(_) if done.is_some_and(|done| done.skipped) => None,
                Some(State::Done) => Some(ui::symbol(IconName::Check, cx).into_any_element()),
                Some(State::Failed) => {
                    let cross = ui::symbol(IconName::X, cx).text_color(p.danger);
                    Some(cross.into_any_element())
                }
                Some(state) => Some(dot(state, cx).into_any_element()),
                None => None,
            };
            let mut status = state.map_or_else(String::new, |state| state_words(state).into());
            match done {
                Some(done) if done.skipped => status = t("Пропущен").into(),
                Some(done) => status = format!("{status}, {}", took(done.from, done.to)),
                None => {}
            }
            let colour = match state {
                Some(State::Failed) => p.danger,
                Some(State::Waiting | State::Interrupted) => p.warning,
                _ => p.muted,
            };
            let row = h_flex()
                .min_h(px(44.))
                .px(px(12.))
                .py(px(5.))
                .gap(px(10.))
                .child(
                    div()
                        .w(px(14.))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .children(mark),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .when(state.is_none(), |this| this.text_color(p.muted))
                        .child(div().truncate().child(ui::visible(&title(step))))
                        .child(muted(ui::visible(&about(step)), cx).truncate()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(ui::SMALL)
                        .text_color(colour)
                        .child(status),
                )
                .when_some(session, |this, id| {
                    let button = plain(("session", at), t("Сессия"))
                        .accessibility_label(fill("Сессия шага {0}", &[&(at + 1)]));
                    this.child(button.on_click(cx.listener(move |this, _, _, cx| {
                        this.hub
                            .update(cx, |hub, cx| hub.open(Some(id.clone()), cx));
                    })))
                });
            let output = done
                .map(|done| done.output.as_str())
                .filter(|out| !out.is_empty());
            let open = (state == Some(State::Failed)) != self.turned.contains(&at);
            let mut step_box = v_flex()
                .when(at > 0, |this| this.border_t_1().border_color(p.line))
                .child(row);
            if let Some(output) = output {
                let mark = if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                };
                let toggle = ui::quiet(("output", at), cx)
                    .icon(mark)
                    .label(t("Вывод"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.turned.remove(&at) {
                            this.turned.insert(at);
                        }
                        cx.notify();
                    }));
                step_box = step_box.child(
                    v_flex()
                        .pl(px(36.))
                        .pr(px(12.))
                        .pb(px(6.))
                        .items_start()
                        .child(toggle)
                        .when(open, |this| {
                            this.child(
                                div()
                                    .id(("pre", at))
                                    .w_full()
                                    .max_h(px(320.))
                                    .overflow_y_scroll()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .rounded(px(5.))
                                    .bg(p.bg)
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(ui::SMALL)
                                    .child(ui::visible(output)),
                            )
                        }),
                );
            }
            steps = steps.child(step_box);
        }
        column = column.child(steps);
        v_flex()
            .size_full()
            .child(bar)
            .child(screen::body(
                SharedString::from(format!("run:{}", run.id)),
                column,
            ))
            .into_any_element()
    }

    fn file_page(
        &self,
        worker: &str,
        file: &FlowFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let busy = self.busy || self.away(worker, cx).is_some();
        let dirty = self.text(cx) != file.text;
        let path = format!(".pairbench/workflows/{}", file.file);
        let cannot_run = busy || dirty || !file.trusted || file.error.is_some();
        let primary = |id: &'static str, name: &'static str, main: bool| {
            if main {
                solid(id, name)
            } else {
                plain(id, name)
            }
        };
        let bar = ui::bar(cx)
            .child(muted(ui::visible(&path), cx).flex_1().min_w_0().truncate())
            .child(
                plain("remove", t("Удалить"))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.ask_remove(window, cx))),
            )
            .when(dirty, |this| {
                this.child(plain("discard", t("Отменить правки")).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(key) = this.draft_key() {
                            screen::keep(&key, None, cx);
                        }
                        cx.notify();
                    },
                )))
            })
            .child(
                primary("save", t("Сохранить"), dirty)
                    .disabled(busy || !dirty)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
            .child(
                primary("run", t("Запустить"), !dirty)
                    .icon(IconName::Play)
                    .disabled(cannot_run)
                    .when(dirty, |this| this.tooltip(t("Сначала сохраните")))
                    .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
            );
        let project = file.project.clone();
        let mut editing = v_flex()
            .id("flow-editing")
            .overflow_y_scroll()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .px(px(16.))
            .py(px(12.))
            .gap(px(8.));
        if !file.trusted {
            let trust = solid("trust", t("Доверять проекту"))
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let Some(Selected::File { worker, .. }) = this.selected.clone() else {
                        return;
                    };
                    let query = Query::Trust(project.clone(), true);
                    this.act(worker, query, window, cx, |_, _, _, _| {});
                }));
            editing = editing.child(
                ui::asking(cx)
                    .flex_none()
                    .child(t("Вы не доверяете этому проекту. Воркфлоу выполняет команды из файлов репозитория, поэтому без доверия он не запускается."))
                    .child(h_flex().child(trust)),
            );
        }
        let editing = editing
            .when_some(file.error.clone(), |this, error| {
                this.child(ui::problem(error, cx).flex_none())
            })
            .children(self.away(worker, cx))
            .children(self.wrong(cx))
            .child(self.yaml(cx));

        let lines = causes(file.flow.as_ref());
        let lines = match lines.is_empty() {
            true => vec![t("Только вручную.").to_owned()],
            false => lines,
        };
        let mut past: Vec<&Run> = self
            .told
            .get(worker)
            .into_iter()
            .flat_map(|listed| &listed.runs)
            .filter(|run| run.project == file.project && run.file == file.file)
            .collect();
        past.sort_by_key(|run| std::cmp::Reverse(run.started));
        let past: Vec<Stateful<Div>> = past
            .into_iter()
            .enumerate()
            .map(|(at, run)| {
                let next = Selected::Run {
                    worker: worker.to_owned(),
                    id: run.id.clone(),
                };
                let colour = if run.state == State::Failed {
                    p.danger
                } else {
                    p.muted
                };
                let what = format!("{}, {}", state_words(run.state), cause(&run.cause));
                ui::reachable(ui::row(("past", at), false, cx), cx)
                    .flex_col()
                    .items_start()
                    .gap(px(0.))
                    .py(px(6.))
                    .role(Role::Button)
                    .aria_label(format!("{}, {what}", moment(run.started)))
                    .child(moment(run.started))
                    .child(div().text_size(ui::SMALL).text_color(colour).child(what))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show(Some(next.clone()), window, cx)
                    }))
            })
            .collect();
        let hook = file.hook.as_ref().and_then(|hook| {
            let mut url = reqwest::Url::parse(self.hub.read(cx).api.base()).ok()?;
            url.path_segments_mut()
                .ok()?
                .pop_if_empty()
                .extend(["hook", worker, hook]);
            Some(url.to_string())
        });
        let copy = if self.copied {
            t("Скопировано")
        } else {
            t("Копировать")
        };
        let about = v_flex()
            .gap(px(6.))
            .child(ui::title(t("Когда запускать")))
            .children(lines.into_iter().map(|line| muted(line, cx)))
            .when_some(file.next, |this, next| {
                this.child(muted(fill("Следующий раз {0}.", &[&moment(next)]), cx))
            })
            .when_some(hook, |this, hook| {
                let shown = hook.clone();
                let button = plain("copy", copy).on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(hook.clone()));
                    this.copied = true;
                    cx.notify();
                }));
                this.child(div().text_size(ui::SMALL).child(shown))
                    .child(h_flex().child(button))
            })
            .child(ui::title(t("Прошлые запуски")).mt(px(8.)))
            .when(past.is_empty(), |this| {
                this.child(muted(t("Ещё не запускался."), cx))
            })
            .when(!past.is_empty(), |this| {
                this.child(ui::card(cx).children(past))
            });
        let wide = window.viewport_size().width >= px(1000.);
        let about = div()
            .id("flow-about")
            .flex_none()
            .overflow_y_scroll()
            .px(px(16.))
            .py(px(14.))
            .border_color(p.line)
            .map(|this| match wide {
                true => this.w(px(320.)).h_full().border_l_1(),
                false => this.w_full().max_h(relative(0.4)).border_t_1(),
            })
            .child(about);
        let body = div().flex_1().min_h_0().w_full().flex();
        let body = match wide {
            true => body.flex_row(),
            false => body.flex_col(),
        };
        v_flex()
            .size_full()
            .child(bar)
            .child(body.child(editing).child(about))
            .into_any_element()
    }

    fn page(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(selected) = &self.selected else {
            let text = t(
                "Выберите запуск или файл слева. Воркфлоу это цепочка шагов: агент, команда или вопрос вам.",
            );
            return blank(text, cx).into_any_element();
        };
        if let Selected::New { project, .. } = selected {
            let named = !self.name.read(cx).value().trim().is_empty();
            let words = fill("Новый воркфлоу в {0}", &[&folder_name(project)]);
            let bar = ui::bar(cx)
                .child(muted(words, cx).flex_1().min_w_0().truncate())
                .child(
                    solid("create", t("Создать"))
                        .disabled(self.busy || !named)
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                );
            return v_flex()
                .size_full()
                .child(bar)
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .px(px(16.))
                        .py(px(12.))
                        .gap(px(8.))
                        .child(Input::new(&self.name).aria_label(t("Имя файла")))
                        .children(self.wrong(cx))
                        .child(self.yaml(cx)),
                )
                .into_any_element();
        }
        if let (Selected::Run { worker, .. }, Some(run)) = (selected, self.run()) {
            return self.run_page(worker, run, cx);
        }
        if let (Selected::File { worker, .. }, Some(file)) = (selected, self.file()) {
            return self.file_page(worker, file, window, cx);
        }
        let worker = match selected {
            Selected::Run { worker, .. }
            | Selected::File { worker, .. }
            | Selected::New { worker, .. } => worker,
        };
        let text = if self.told.contains_key(worker) {
            t("Этого больше нет.")
        } else {
            t("Загружаю…")
        };
        blank(text, cx).into_any_element()
    }
}

impl Render for Flows {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wanted = self.text(cx);
        if wanted != self.shown {
            self.shown = wanted.clone();
            self.editor
                .update(cx, |input, cx| input.set_value(wanted, window, cx));
        }
        let online = self.online(cx);
        let here = online.contains(&self.worker);
        let new = icon("new-flow", IconName::Plus, t("Новый воркфлоу"), cx)
            .disabled(!here)
            .on_click(cx.listener(|this, _, window, cx| {
                let next = Selected::New {
                    worker: this.worker.clone(),
                    project: this.dir.clone(),
                };
                this.show(Some(next), window, cx);
            }))
            .into_any_element();
        let list = self.list(&online, cx);
        let page = self.page(window, cx);
        screen::frame(
            t("Воркфлоу"),
            &self.worker,
            &self.dir,
            &self.hub,
            new,
            list,
            page,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn flows_are_told_in_words() {
        assert_eq!(schedule("workdays 09:00"), "По будням в 09:00");
        assert_eq!(schedule("mon,fri 9"), "По дням: пн, пт в 9:00");
        assert_eq!(schedule("every 15m"), "Каждые 15 мин");
        assert_eq!(schedule("every 2 hours"), "Каждые 2 ч");
        assert_eq!(cause("pull #12"), "по PR #12");
        assert_eq!(cause("schedule"), "по расписанию");
        assert_eq!(took(0, 90), "2 мин");
        assert_eq!(file_name(" triage "), "triage.yaml");
    }
}
