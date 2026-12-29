use crate::api::Api;
use crate::hub::{Hub, Told};
use crate::screen;
use crate::theme::palette;
use crate::ui::{self, blank, folder_name, icon, muted, plain, solid};
use crate::words::{fill, many, t};
use debil_core::event::Prompt;
use debil_core::pull::{Brief, Outcome, Place, Pull, Remark, Review, State, Thread, Verdict};
use gpui_kit::assets::IconName;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffFile, DiffFileStatus, DiffLinePosition, DiffLineRange, DiffSide,
    DiffState,
};
use gpui_kit::component::input::{Escape, InputEvent, Textarea, TextareaState};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::look::{Of, Query};
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// Comments on lines that are not sent yet, by project and pull request.
type Notes = BTreeMap<String, Vec<(Place, String)>>;

type Suggested = (usize, String, String);

fn verdicts() -> [(Verdict, &'static str); 3] {
    [
        (Verdict::Comment, t("Комментарий")),
        (Verdict::Approve, t("Одобрить")),
        (Verdict::RequestChanges, t("Нужны правки")),
    ]
}

fn notes_file() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let base = base.unwrap_or_else(|| debil_core::config::home().join(".config"));
    base.join("pairbench/review-notes.json")
}

fn all_notes() -> Notes {
    debil_core::store::read_json(&notes_file()).unwrap_or_default()
}

fn place_of(range: &DiffLineRange) -> Place {
    let old = |side| side == DiffSide::Original;
    let one = range.start() == range.end() && range.side() == range.end_side();
    Place {
        path: range.path().to_string(),
        line: Some(range.end()),
        old: old(range.end_side()),
        start: (!one).then(|| (old(range.side()), range.start())),
    }
}

fn lines(place: &Place) -> String {
    let end = place.line.unwrap_or_default();
    match place.start {
        Some((_, start)) => format!("{start}-{end}"),
        None => end.to_string(),
    }
}

fn position(place: &Place) -> Option<DiffLinePosition> {
    let side = if place.old {
        DiffSide::Original
    } else {
        DiffSide::Modified
    };
    Some(DiffLinePosition::new(place.path.clone(), side, place.line?))
}

fn state_words(state: State) -> &'static str {
    match state {
        State::Open => t("Открыт"),
        State::Draft => t("Черновик"),
        State::Merged => t("Слит"),
        State::Closed => t("Закрыт"),
    }
}

fn review_words(review: &str) -> &str {
    match review {
        "Approved" => t("Одобрен"),
        "Changes requested" => t("Нужны правки"),
        "Review required" => t("Ждёт ревью"),
        other => other,
    }
}

fn outcome_words(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Failed => t("Упала"),
        Outcome::Pending => t("Идёт"),
        Outcome::Passed => t("Прошла"),
        Outcome::Skipped => t("Пропущена"),
    }
}

pub struct Reviews {
    worker: String,
    dir: PathBuf,
    hub: Entity<Hub>,
    pulls: Option<Vec<Brief>>,
    list_error: String,
    number: Option<u64>,
    pull: Option<Pull>,
    error: String,
    asked: u64,
    text: Option<String>,
    files: Vec<DiffFile>,
    path: SharedString,
    diff: Entity<DiffState>,
    show_diff: bool,
    notes: Vec<(Place, String)>,
    draft: Option<Place>,
    comment: Entity<TextareaState>,
    verdict: Verdict,
    summary: Entity<TextareaState>,
    sending: bool,
    send_error: String,
    dialog: Option<DialogId>,
    answers: HashMap<String, (Entity<TextareaState>, Subscription)>,
    replying: bool,
    reply_error: Option<(String, String)>,
    starting: bool,
    start_error: String,
    _subscriptions: Vec<Subscription>,
}

impl Reviews {
    pub fn new(
        worker: String,
        project: PathBuf,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let comment = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .placeholder(t("Что здесь не так?"))
        });
        let summary = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 10)
                .placeholder(t("Что сказать в целом"))
        });
        let _subscriptions = vec![
            cx.subscribe(&hub, |_, _, told, cx| {
                if matches!(told, Told::List) {
                    cx.notify();
                }
            }),
            cx.subscribe(&comment, |this, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter {
                    secondary: true, ..
                } => this.leave_note(cx),
                _ => cx.notify(),
            }),
            cx.observe(&summary, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            worker,
            dir: project,
            hub,
            pulls: None,
            list_error: String::new(),
            number: None,
            pull: None,
            error: String::new(),
            asked: 0,
            text: None,
            files: Vec::new(),
            path: SharedString::default(),
            diff: cx.new(|cx| DiffState::new([], cx)),
            show_diff: false,
            notes: Vec::new(),
            draft: None,
            comment,
            verdict: Verdict::Comment,
            summary,
            sending: false,
            send_error: String::new(),
            dialog: None,
            answers: HashMap::new(),
            replying: false,
            reply_error: None,
            starting: false,
            start_error: String::new(),
            _subscriptions,
        };
        this.load(window, cx);
        let chosen = screen::kept(&this.key(), cx).and_then(|n| n.parse().ok());
        if let Some(number) = chosen {
            this.show(number, window, cx);
        }
        this
    }

    fn key(&self) -> String {
        screen::key("review", &self.worker, &self.dir)
    }

    fn notes_key(&self, number: u64) -> String {
        format!("{}\n{number}", self.key())
    }

    fn api(&self, cx: &App) -> Api {
        self.hub.read(cx).api.clone()
    }

    fn ask<T: DeserializeOwned + Send + 'static>(
        &self,
        what: Of,
        cx: &App,
    ) -> impl Future<Output = anyhow::Result<T>> + use<T> {
        let query = Query::Pulls {
            project: self.dir.clone(),
            what,
        };
        self.api(cx).worker::<T>(&self.worker, query)
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list_error.clear();
        let work = self.ask::<Vec<Brief>>(Of::Pulls, cx);
        screen::then(work, window, cx, |this, done, _, _| match done {
            Ok(pulls) => this.pulls = Some(pulls),
            Err(error) => this.list_error = error.to_string(),
        });
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(number) = self.number else { return };
        self.asked += 1;
        let mine = self.asked;
        self.error.clear();
        let of = self.ask::<Option<Pull>>(Of::PullOf(number), cx);
        let text = self.ask::<String>(Of::PullDiff(number), cx);
        let work = async move { anyhow::Ok((of.await?, text.await?)) };
        screen::then(work, window, cx, move |this, done, _, cx| {
            if mine != this.asked {
                return;
            }
            match done {
                Ok((of, text)) => {
                    if of.is_none() {
                        this.error = t("Такого pull request больше нет.").into();
                    }
                    this.pull = of;
                    this.take_diff(text, cx);
                }
                Err(error) => this.error = error.to_string(),
            }
        });
    }

    fn take_diff(&mut self, text: String, cx: &mut Context<Self>) {
        if self.text.as_ref() == Some(&text) {
            return;
        }
        match DiffFile::parse(&text) {
            Ok(files) => self.files = files,
            Err(error) => {
                self.files.clear();
                self.error = error.to_string();
            }
        }
        self.text = Some(text);
        let file = self.files.iter().find(|file| *file.path() == self.path);
        let path = file.or(self.files.first()).map(|file| file.path().clone());
        self.turn(path.unwrap_or_default(), cx);
    }

    fn turn(&mut self, path: SharedString, cx: &mut Context<Self>) {
        let file = self.files.iter().find(|file| *file.path() == path).cloned();
        self.path = path;
        self.diff.update(cx, |diff, cx| diff.set_files(file, cx));
        cx.notify();
    }

    fn show(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        screen::keep(&self.key(), Some(number.to_string()), cx);
        self.number = Some(number);
        self.pull = None;
        self.text = None;
        self.files.clear();
        self.path = SharedString::default();
        self.diff.update(cx, |diff, cx| diff.set_files([], cx));
        self.draft = None;
        self.reply_error = None;
        self.send_error.clear();
        self.start_error.clear();
        self.verdict = Verdict::Comment;
        self.show_diff = false;
        self.answers.clear();
        self.summary
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.notes = all_notes()
            .remove(&self.notes_key(number))
            .unwrap_or_default();
        self.read(window, cx);
        cx.notify();
    }

    fn save_notes(&self, number: u64, notes: Vec<(Place, String)>, cx: &mut Context<Self>) {
        let mut all = all_notes();
        let key = self.notes_key(number);
        match notes.is_empty() {
            true => all.remove(&key),
            false => all.insert(key, notes),
        };
        let path = notes_file();
        let written = path.parent().map_or(Ok(()), std::fs::create_dir_all);
        let written = written
            .map_err(anyhow::Error::from)
            .and_then(|()| debil_core::store::write_json(&path, &all));
        if let Err(error) = written {
            let text = fill("Замечания не сохранились: {0}", &[&format!("{error:#}")]);
            self.hub.update(cx, |hub, cx| hub.problem(text, cx));
        }
    }

    fn keep_notes(&mut self, cx: &mut Context<Self>) {
        if let Some(number) = self.number {
            self.save_notes(number, self.notes.clone(), cx);
        }
        cx.notify();
    }

    fn comment_on(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = Some(place);
        self.comment
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.comment.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn drop_draft(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        cx.notify();
    }

    fn leave_note(&mut self, cx: &mut Context<Self>) {
        let text = self.comment.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        if let Some(place) = self.draft.take() {
            self.notes.push((place, text));
            self.keep_notes(cx);
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pull) = self.pull.clone() else {
            return;
        };
        if self.sending {
            return;
        }
        self.sending = true;
        self.send_error.clear();
        let number = pull.number;
        let review = Review {
            verdict: self.verdict,
            text: self.summary.read(cx).value().trim().to_owned(),
            comments: self.notes.clone(),
        };
        let what = Of::Submit {
            pull: Box::new(pull),
            review,
        };
        let work = self.ask::<serde_json::Value>(what, cx);
        screen::then(work, window, cx, move |this, done, window, cx| {
            this.sending = false;
            match done {
                Ok(_) => {
                    this.save_notes(number, Vec::new(), cx);
                    if this.number == Some(number) {
                        this.notes.clear();
                        this.summary
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        this.close_dialog(window, cx);
                        this.read(window, cx);
                    }
                }
                Err(error) if this.number == Some(number) => this.send_error = error.to_string(),
                Err(_) => {}
            }
        });
        cx.notify();
    }

    fn reply(
        &mut self,
        thread: Thread,
        resolve: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pull) = self.pull.clone() else {
            return;
        };
        if self.replying {
            return;
        }
        let answer = self.answers.get(&thread.id);
        let text = answer.map(|(input, _)| input.read(cx).value().trim().to_owned());
        self.replying = true;
        self.reply_error = None;
        let (number, id) = (pull.number, thread.id.clone());
        let what = Of::Reply {
            pull: Box::new(pull),
            thread,
            text: text.unwrap_or_default(),
            resolve,
        };
        let work = self.ask::<serde_json::Value>(what, cx);
        screen::then(work, window, cx, move |this, done, window, cx| {
            this.replying = false;
            match done {
                Ok(_) if this.number == Some(number) => {
                    this.answers.remove(&id);
                    this.read(window, cx);
                }
                Ok(_) => {}
                Err(error) => this.reply_error = Some((id, error.to_string())),
            }
        });
        cx.notify();
    }

    fn brief(&self) -> Option<&Brief> {
        self.pulls
            .iter()
            .flatten()
            .find(|brief| Some(brief.number) == self.number)
    }

    fn hand(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let of = match (&self.pull, self.brief()) {
            (Some(pull), _) => (pull.number, pull.title.clone(), pull.url.clone()),
            (None, Some(brief)) => (brief.number, brief.title.clone(), brief.url.clone()),
            _ => return,
        };
        let (number, title, url) = of;
        let prompt = Prompt {
            text: fill(
                "Проверь pull request #{0} «{1}». Возьми его ветку через gh pr checkout {0}, прочитай изменения и напиши, что в них не так.\n{2}",
                &[&number, &title, &url],
            ),
            ..Default::default()
        };
        self.starting = true;
        self.start_error.clear();
        let started = screen::start(
            &self.hub,
            &self.worker,
            &self.dir,
            prompt,
            window,
            cx,
            |this, error| {
                this.starting = false;
                this.start_error = error.unwrap_or_default();
            },
        );
        if let Err(error) = started {
            self.starting = false;
            self.start_error = error;
        }
        cx.notify();
    }

    fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.dialog.take() {
            window.close_dialog_by_id(id, cx);
        }
    }

    fn open_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(number) = self.number else { return };
        self.close_dialog(window, cx);
        let this = cx.weak_entity();
        self.dialog = Some(window.open_dialog(cx, move |dialog, _, cx| {
            let form = this.update(cx, |this, cx| this.form(cx));
            dialog
                .title(fill("Отправить ревью в PR {0}", &[&number]))
                .w(px(440.))
                .children(form.ok())
        }));
    }

    fn form(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let empty = self.notes.is_empty() && self.summary.read(cx).value().trim().is_empty();
        let nothing = self.verdict != Verdict::Approve && empty;
        let verdicts = verdicts().map(|(verdict, name)| {
            ui::choice(name, name, self.verdict == verdict, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.verdict = verdict;
                    cx.notify();
                },
            ))
        });
        let notes: Vec<Div> =
            self.notes
                .iter()
                .enumerate()
                .map(|(at, (place, text))| {
                    let at_line = format!("{}:{}", place.path, lines(place));
                    h_flex()
                        .gap(px(8.))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(muted(ui::visible(&at_line), cx))
                                .child(text.clone()),
                        )
                        .child(
                            icon(("drop-note", at), IconName::X, t("Удалить замечание"), cx)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if at < this.notes.len() {
                                        this.notes.remove(at);
                                        this.keep_notes(cx);
                                    }
                                })),
                        )
                })
                .collect();
        v_flex()
            .gap(px(10.))
            .child(muted(t("Вердикт"), cx))
            .child(h_flex().flex_wrap().gap(px(6.)).children(verdicts))
            .child(Textarea::new(&self.summary).aria_label(t("Общий текст")))
            .when(!notes.is_empty(), |this| {
                let list = v_flex()
                    .id("notes")
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .gap(px(6.));
                this.child(list.children(notes))
            })
            .when(!self.send_error.is_empty(), |this| {
                this.child(ui::problem(self.send_error.clone(), cx))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(6.))
                    .child(
                        plain("cancel-review", t("Отмена")).on_click(
                            cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                        ),
                    )
                    .child(
                        solid(
                            "send-review",
                            if self.sending {
                                t("Отправляю…")
                            } else {
                                t("Отправить")
                            },
                        )
                        .disabled(self.sending || nothing)
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
            .into_any_element()
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut list = screen::list();
        if !self.list_error.is_empty() {
            list = list.child(screen::failure(self.list_error.clone(), cx));
        }
        match &self.pulls {
            Some(pulls) if pulls.is_empty() => {
                list = list.child(screen::note(t("Открытых pull request нет."), cx));
            }
            None if self.list_error.is_empty() => {
                list = list.child(screen::note(t("Загружаю…"), cx))
            }
            _ => {}
        }
        for (name, draft) in [(t("Открытые"), false), (t("Черновики"), true)] {
            let own = self
                .pulls
                .iter()
                .flatten()
                .filter(|pull| pull.draft == draft);
            let mut own = own.peekable();
            if own.peek().is_some() {
                list = list.child(screen::group(name, cx));
            }
            for pull in own {
                let number = pull.number;
                let tip = format!("{}, {}, {}", pull.title, pull.author, pull.day);
                list = list.child(
                    screen::item(
                        ("pull", number),
                        self.number == Some(number),
                        pull.title.clone(),
                        Some(number.to_string()),
                        cx,
                    )
                    .tooltip(ui::tip(tip))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.show(number, window, cx)),
                    ),
                );
            }
        }
        list.into_any_element()
    }

    fn bar(&self, number: u64, cx: &mut Context<Self>) -> Div {
        let brief = self.brief();
        let who = match brief {
            Some(brief) => format!("PR {number}, {}", brief.author),
            None => format!("PR {number}"),
        };
        let url = self.pull.as_ref().map(|pull| pull.url.clone());
        let url = url.or_else(|| brief.map(|brief| brief.url.clone()));
        let url = url.filter(|url| ui::is_web_link(url));
        let known = self.pull.is_some() || brief.is_some();
        let online = screen::online(&self.hub, &self.worker, cx);
        let send = match self.notes.len() {
            0 => t("Отправить ревью").to_owned(),
            n => fill(
                "Отправить {0}",
                &[&many(n, "замечание", "замечания", "замечаний")],
            ),
        };
        ui::bar(cx)
            .child(muted(who, cx).flex_1().min_w_0().truncate())
            .when_some(url, |this, url| {
                this.child(
                    icon("site", IconName::ExternalLink, t("Открыть на сайте"), cx)
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            })
            .child(
                plain(
                    "hand",
                    if self.starting {
                        t("Создаю…")
                    } else {
                        t("Поручить агенту")
                    },
                )
                .disabled(self.starting || !online || !known)
                .on_click(cx.listener(|this, _, window, cx| this.hand(window, cx))),
            )
            .child(
                solid("review", send)
                    .disabled(self.pull.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.open_dialog(window, cx))),
            )
    }

    fn remark(
        &mut self,
        n: usize,
        remark: &Remark,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut place = String::new();
        if let Some((path, line)) = &remark.place {
            place = folder_name(Path::new(path));
            if let Some(line) = line {
                place = format!("{place}, {}", fill("строка {0}", &[line]));
            }
        }
        if remark.resolved {
            place.push(' ');
            place.push_str(t("(решено)"));
        }
        let head = h_flex()
            .gap(px(6.))
            .child(ui::title(remark.author.clone()).text_size(ui::SMALL))
            .child(muted(ui::visible(&place), cx));
        let mut card = ui::card(cx).child(
            v_flex()
                .px(px(10.))
                .py(px(8.))
                .gap(px(4.))
                .group("code")
                .child(head)
                .child(ui::comment(("remark", n), &remark.text)),
        );
        let Some(thread) = remark.thread.clone() else {
            return card;
        };
        let (input, _) = self.answers.entry(thread.id.clone()).or_insert_with(|| {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(1, 6)
                    .placeholder(t("Ответить"))
            });
            let seen = cx.observe(&input, |_, _, cx| cx.notify());
            (input, seen)
        });
        let input = input.clone();
        let blank = input.read(cx).value().trim().is_empty();
        let resolvable = thread.resolvable && !remark.resolved;
        let error = self.reply_error.as_ref().filter(|(id, _)| *id == thread.id);
        let error = error.map(|(_, text)| text.clone());
        let (answer, done) = (thread.clone(), thread);
        card = card.child(
            v_flex()
                .px(px(10.))
                .pb(px(8.))
                .gap(px(6.))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .child(
                            div().flex_1().min_w_0().child(
                                Textarea::new(&input)
                                    .small()
                                    .aria_label(fill("Ответ для {0}", &[&remark.author])),
                            ),
                        )
                        .child(
                            plain(("answer", n), t("Ответить"))
                                .disabled(self.replying || blank)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.reply(answer.clone(), false, window, cx)
                                })),
                        )
                        .when(resolvable, |this| {
                            this.child(
                                plain(("resolve", n), t("Отметить решённым"))
                                    .disabled(self.replying)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.reply(done.clone(), true, window, cx)
                                    })),
                            )
                        }),
                )
                .when_some(error, |this, error| this.child(ui::problem(error, cx))),
        );
        card
    }

    fn about(&mut self, pull: &Pull, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let undecided = matches!(pull.state, State::Open | State::Draft);
        let review = match pull.review.as_str() {
            review if review.is_empty() || !undecided => String::new(),
            review => format!(", {}", review_words(review)),
        };
        let state = format!(
            "{}, {} → {}{review}",
            state_words(pull.state),
            pull.head,
            pull.base
        );
        let checks = pull.checks.iter().enumerate().map(|(n, check)| {
            let colour = if check.outcome == Outcome::Failed {
                p.danger
            } else {
                p.muted
            };
            h_flex()
                .min_h(px(30.))
                .px(px(10.))
                .gap(px(8.))
                .when(n > 0, |this| this.border_t_1().border_color(p.line))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(check.name.clone()),
                )
                .child(
                    div()
                        .text_size(ui::SMALL)
                        .text_color(colour)
                        .child(outcome_words(check.outcome)),
                )
        });
        let checks: Vec<Div> = checks.collect();
        let mut remarks = Vec::with_capacity(pull.remarks.len());
        for (n, remark) in pull.remarks.iter().enumerate() {
            remarks.push(self.remark(n, remark, window, cx));
        }
        let body = (!pull.body.trim().is_empty()).then(|| {
            let id = format!("body-{}", pull.url);
            ui::description(id, &pull.body, window, cx)
        });
        let column = v_flex()
            .child(ui::heading(pull.title.clone()))
            .child(muted(state, cx))
            .children(body)
            .when(pull.conflicts, |this| {
                let text = fill("Есть конфликты с {0}.", &[&pull.base]);
                this.child(ui::problem(text, cx).text_size(ui::SMALL))
            })
            .when(!checks.is_empty(), |this| {
                this.child(ui::title(t("Проверки")))
                    .child(ui::card(cx).children(checks))
            })
            .child(ui::title(t("Замечания")))
            .when(remarks.is_empty(), |this| {
                this.child(muted(t("Замечаний нет."), cx))
            })
            .children(remarks);
        screen::body(("about", pull.number), column).into_any_element()
    }

    fn changes(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.files.is_empty() {
            return blank(t("Изменений нет."), cx).into_any_element();
        }
        let p = palette(cx);
        let nav = uniform_list(
            "pull-files",
            self.files.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|at| {
                        let path = this.files.get(at)?.path().clone();
                        let count = this.notes.iter().filter(|(to, _)| to.path == *path).count();
                        let name = folder_name(Path::new(&*path));
                        let count = (count > 0).then(|| count.to_string());
                        let on = this.path == path;
                        let tip = ui::visible(&path);
                        Some(
                            screen::item(("file", at), on, ui::visible(&name), count, cx)
                                .h(px(26.))
                                .tooltip(ui::tip(tip))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.draft = None;
                                    this.turn(path.clone(), cx);
                                })),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full();

        let mut blocks = Vec::<(ElementId, Option<Suggested>)>::new();
        let mut annotations = Vec::new();
        let here = |place: &Place| *place.path == *self.path;
        for (at, (place, text)) in self.notes.iter().enumerate().filter(|(_, n)| here(&n.0)) {
            let Some(position) = position(place) else {
                continue;
            };
            let id = ElementId::from(("note", at));
            let lost = !self.diff.read(cx).has_line(&position);
            annotations.push(match lost {
                true => DiffAnnotation::file(id.clone(), self.path.clone()),
                false => DiffAnnotation::line(id.clone(), position),
            });
            let head = fill("Вы, строка {0}", &[&lines(place)]);
            blocks.push((id, Some((at, head, text.clone()))));
        }
        if let Some(position) = self
            .draft
            .as_ref()
            .filter(|draft| here(draft))
            .and_then(position)
        {
            let id = ElementId::from("draft");
            annotations.push(DiffAnnotation::line(id.clone(), position));
            blocks.push((id, None));
        }

        let (this, adds) = (cx.weak_entity(), cx.weak_entity());
        let comment = self.comment.clone();
        let diff = Diff::new(&self.diff)
            .size_full()
            .on_add_annotation(move |range, window, cx| {
                let place = place_of(range);
                let _ = adds.update(cx, |this, cx| this.comment_on(place, window, cx));
            })
            .annotations(annotations)
            .render_annotation(move |annotation, _, cx| {
                let block = blocks.iter().find(|(id, _)| id == annotation.id());
                let card = ui::card(cx).m(px(6.)).px(px(10.)).py(px(8.)).gap(px(6.));
                match block {
                    Some((_, Some((at, head, text)))) => {
                        let (this, at) = (this.clone(), *at);
                        card.flex_row()
                            .items_center()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(muted(head.clone(), cx))
                                    .child(text.clone()),
                            )
                            .child(
                                icon(("drop", at), IconName::X, t("Удалить замечание"), cx)
                                    .on_click(move |_, _, cx| {
                                        let _ = this.update(cx, |this, cx| {
                                            if at < this.notes.len() {
                                                this.notes.remove(at);
                                                this.keep_notes(cx);
                                            }
                                        });
                                    }),
                            )
                    }
                    Some((_, None)) => {
                        let (cancel, leave, escape) = (this.clone(), this.clone(), this.clone());
                        let card = card.on_action(move |_: &Escape, _, cx| {
                            let _ = escape.update(cx, |this, cx| this.drop_draft(cx));
                        });
                        let empty = comment.read(cx).value().trim().is_empty();
                        card.child(Textarea::new(&comment).aria_label(t("Замечание")))
                            .child(
                                h_flex()
                                    .justify_end()
                                    .gap(px(6.))
                                    .child(plain("drop-draft", t("Отмена")).on_click(
                                        move |_, _, cx| {
                                            let _ =
                                                cancel.update(cx, |this, cx| this.drop_draft(cx));
                                        },
                                    ))
                                    .child(
                                        plain("leave", t("Оставить замечание"))
                                            .disabled(empty)
                                            .on_click(move |_, _, cx| {
                                                let _ = leave
                                                    .update(cx, |this, cx| this.leave_note(cx));
                                            }),
                                    ),
                            )
                    }
                    None => div(),
                }
            })
            .notice(|file, _, cx| {
                let words = if file.is_binary() {
                    t("Двоичный файл, изменения не показать.")
                } else {
                    match file.status() {
                        DiffFileStatus::Added => t("Пустой новый файл."),
                        DiffFileStatus::Deleted => t("Пустой файл удалён."),
                        _ => t("Содержимое не изменилось."),
                    }
                };
                Some(muted(words, cx).p(px(12.)))
            });
        h_flex()
            .size_full()
            .items_start()
            .child(
                div()
                    .w(px(168.))
                    .h_full()
                    .flex_none()
                    .p(px(6.))
                    .border_r_1()
                    .border_color(p.line)
                    .child(nav),
            )
            .child(div().flex_1().min_w_0().h_full().child(diff))
            .into_any_element()
    }

    fn page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(number) = self.number else {
            return blank(t("Выберите pull request слева."), cx).into_any_element();
        };
        let p = palette(cx);
        let mut page = v_flex().size_full().child(self.bar(number, cx));
        let line = || h_flex().flex_none().px(px(12.)).py(px(6.)).gap(px(8.));
        if !self.start_error.is_empty() {
            page = page.child(line().child(ui::problem(self.start_error.clone(), cx)));
        }
        if !self.error.is_empty() {
            page = page.child(
                line().child(ui::problem(self.error.clone(), cx)).child(
                    plain("again", t("Повторить"))
                        .on_click(cx.listener(|this, _, window, cx| this.read(window, cx))),
                ),
            );
        }
        let Some(pull) = self.pull.clone() else {
            return page
                .when(self.error.is_empty(), |this| {
                    this.child(blank(t("Загружаю…"), cx))
                })
                .into_any_element();
        };
        let wide = window.viewport_size().width >= px(1100.);
        let show_diff = self.show_diff;
        if !wide {
            let side = |name: &'static str, diff: bool, cx: &mut Context<Self>| {
                ui::choice(name, name, show_diff == diff, cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.show_diff = diff;
                        cx.notify();
                    },
                ))
            };
            let about = side(t("О PR"), false, cx);
            let changes = side(t("Изменения"), true, cx);
            page = page.child(line().child(about).child(changes));
        }
        let body = h_flex().flex_1().min_h_0().w_full().items_start();
        let body = if wide {
            let about = self.about(&pull, window, cx);
            let changes = self.changes(cx);
            body.child(
                v_flex()
                    .w(relative(0.4))
                    .h_full()
                    .border_r_1()
                    .border_color(p.line)
                    .child(about),
            )
            .child(div().flex_1().min_w_0().h_full().child(changes))
        } else if show_diff {
            body.child(div().size_full().child(self.changes(cx)))
        } else {
            body.child(v_flex().size_full().child(self.about(&pull, window, cx)))
        };
        page.child(body).into_any_element()
    }
}

impl Render for Reviews {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reload = icon("reload", IconName::RefreshCw, t("Обновить список"), cx)
            .on_click(cx.listener(|this, _, window, cx| {
                this.load(window, cx);
                this.read(window, cx);
                cx.notify();
            }))
            .into_any_element();
        let list = self.list(cx);
        let page = self.page(window, cx);
        screen::frame(
            t("Ревью"),
            &self.worker,
            &self.dir,
            &self.hub,
            reload,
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
    fn a_range_becomes_a_place() {
        let one = place_of(&DiffLineRange::new("a.rs", DiffSide::Modified, 4, 4));
        assert_eq!((one.line, one.old, one.start), (Some(4), false, None));
        let range = DiffLineRange::new("a.rs", DiffSide::Original, 2, 5);
        let many = place_of(&range.with_end_side(DiffSide::Modified));
        assert_eq!(
            (many.line, many.old, many.start),
            (Some(5), false, Some((true, 2)))
        );
        assert_eq!(lines(&many), "2-5");
    }
}
