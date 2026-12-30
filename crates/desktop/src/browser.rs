use crate::api::Api;
use crate::hub::{Hub, Want, when_done};
use crate::terminal::keep_keys;
use crate::theme::palette;
use crate::ui::{self, icon, muted, quiet};
use crate::words::{fill, t};
use anyhow::{Context as _, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use debil_core::browser::{Choice, Input as PageInput};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::look::Of;
use pairbench::screen::{Act, Room, View};
use pairbench::terminal::{Shown, Term};
use serde::Deserialize;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

const PART: usize = 192 * 1024;
const PHONE: (u32, u32) = (390, 844);
const ROW: Pixels = px(26.);

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Browser,
    Device,
}

/// What a panel sees of the worker's browser or emulator over one stream, and types into it.
pub struct Screen {
    api: Api,
    worker: String,
    session: String,
    kind: Kind,
    say: Option<UnboundedSender<Term>>,
    link: Option<Task<()>>,
    room: Option<Room>,
    sent: Option<Room>,
    sizing: Option<Task<()>>,
    pause: Duration,
    pub image: Option<Arc<RenderImage>>,
    /// The size of the last frame.
    pub frame: (u32, u32),
    pub lost: bool,
    heard: bool,
    opening: bool,
    has_page: bool,
    held: Option<Act>,
    pub problem: Option<SharedString>,
    pub focus: FocusHandle,
    marked: String,
    _release: Subscription,
}

impl EventEmitter<View> for Screen {}

const FIRST_PAUSE: Duration = Duration::from_millis(250);

fn decode(data: &str) -> Option<Arc<RenderImage>> {
    let jpeg = STANDARD.decode(data).ok()?;
    let mut pixels = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg)
        .ok()?
        .into_rgba8();
    // The window wants blue first.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

impl Screen {
    pub fn new(session: String, hub: &Entity<Hub>, kind: Kind, cx: &mut Context<Self>) -> Self {
        keep_keys(cx);
        let hub = hub.read(cx);
        let worker = hub.rows.get(&session).map(|row| row.worker.clone());
        let api = hub.api.clone();
        let _release = cx.on_release(|this, cx| {
            if let Some(image) = this.image.take() {
                cx.drop_image(image, None);
            }
        });
        Self {
            api,
            worker: worker.unwrap_or_default(),
            session,
            kind,
            say: None,
            link: None,
            room: None,
            sent: None,
            sizing: None,
            pause: FIRST_PAUSE,
            image: None,
            frame: (0, 0),
            lost: false,
            heard: false,
            opening: false,
            has_page: false,
            held: None,
            problem: None,
            focus: cx.focus_handle(),
            marked: String::new(),
            _release,
        }
    }

    pub fn show(&mut self, shown: bool, cx: &mut Context<Self>) {
        if !shown {
            (self.link, self.say, self.sizing, self.lost) = (None, None, None, false);
            self.unheard();
        } else if self.link.is_none() {
            self.pause = FIRST_PAUSE;
            self.connect(cx);
        }
        cx.notify();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let room = self.room.unwrap_or(Room {
            width: 800,
            height: 600,
            scale: 1.,
            mobile: false,
        });
        let (say, mut shown) = self.api.stream(&self.worker);
        let session = self.session.clone();
        let hello = match self.kind {
            Kind::Browser => Act::Browser { session, room },
            Kind::Device => Act::Device { session, room },
        };
        let _ = say.send(Term::Act(hello));
        (self.say, self.sent) = (Some(say), Some(room));
        self.link = Some(cx.spawn(async move |this, cx| {
            while let Some(said) = shown.recv().await {
                let done = match said {
                    Shown::View(View::Frame {
                        data,
                        width,
                        height,
                    }) => {
                        let image = cx.background_spawn(async move { decode(&data) }).await;
                        this.update(cx, |this, cx| this.draw(image, (width, height), cx))
                    }
                    said => this.update(cx, |this, cx| this.hear(said, cx)),
                };
                if done.is_err() {
                    return;
                }
            }
            let Ok(pause) = this.update(cx, |this, cx| {
                (this.say, this.lost) = (None, true);
                this.unheard();
                let pause = this.pause;
                this.pause = (pause * 2).min(Duration::from_secs(10));
                cx.notify();
                pause
            }) else {
                return;
            };
            cx.background_executor().timer(pause).await;
            let _ = this.update(cx, |this, cx| this.connect(cx));
        }));
    }

    fn heard(&mut self) {
        (self.lost, self.pause) = (false, FIRST_PAUSE);
    }

    fn unheard(&mut self) {
        (self.heard, self.opening) = (false, self.held.is_some());
    }

    /// Waits for the worker if it cannot hear now.
    fn open(&mut self, act: Act) {
        (self.problem, self.opening) = (None, !self.heard || !self.has_page);
        if self.heard {
            self.send(act);
        } else {
            self.held = Some(act);
        }
    }

    fn draw(&mut self, image: Option<Arc<RenderImage>>, frame: (u32, u32), cx: &mut Context<Self>) {
        self.heard();
        if let Some(image) = image {
            self.frame = frame;
            if let Some(old) = self.image.replace(image) {
                cx.drop_image(old, None);
            }
        }
        // The worker sends the next frame only after this.
        self.send(Act::Taken);
        cx.notify();
    }

    fn hear(&mut self, said: Shown, cx: &mut Context<Self>) {
        self.heard();
        match said {
            Shown::Ended(why) => {
                self.problem = why.map(|why| crate::ui::said(&why).into());
            }
            Shown::View(View::Problem(why)) => {
                self.problem = Some(crate::ui::said(&why).into());
                self.opening = self.held.is_some();
            }
            Shown::View(view) => {
                if let View::About(about) = &view {
                    self.heard = true;
                    self.has_page = about["tabs"]
                        .as_array()
                        .is_some_and(|tabs| !tabs.is_empty());
                    self.opening &= !self.has_page;
                    if let Some(act) = self.held.take() {
                        self.send(act);
                    }
                }
                cx.emit(view);
            }
            Shown::Again(_) | Shown::More(_) => {}
        }
        cx.notify();
    }

    pub fn send(&self, act: Act) {
        if let Some(say) = &self.say {
            let _ = say.send(Term::Act(act));
        }
    }

    /// The room is told a little later, so that dragging a splitter does not flood the worker.
    pub fn resize(&mut self, room: Room, cx: &mut Context<Self>) {
        if room.width == 0 || room.height == 0 || self.room == Some(room) {
            return;
        }
        self.room = Some(room);
        if self.sizing.is_some() {
            return;
        }
        self.sizing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = this.update(cx, |this, _| {
                this.sizing = None;
                if let Some(room) = this.room.filter(|room| this.sent != Some(*room))
                    && this.say.is_some()
                {
                    this.sent = Some(room);
                    this.send(Act::Room(room));
                }
            });
        }));
    }

    fn text(&self, text: String) {
        self.send(match self.kind {
            Kind::Browser => Act::Input(PageInput::Text(text)),
            Kind::Device => Act::Type(text),
        });
    }

    /// Keys that are not text. Text comes through the input method.
    pub fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        let stroke = &event.keystroke;
        let m = stroke.modifiers;
        if stroke.key == "escape" && m.shift {
            window.blur(cx);
            return cx.stop_propagation();
        }
        if !self.marked.is_empty() {
            return;
        }
        let command = m.control || m.platform;
        if command && stroke.key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.text(text);
            }
            return cx.stop_propagation();
        }
        match self.kind {
            Kind::Browser => {
                if command && matches!(stroke.key.as_str(), "k" | "b" | "j") {
                    return;
                }
                let key = match dom_key(&stroke.key) {
                    Some(key) => key,
                    None if command && stroke.key.chars().count() == 1 => stroke.key.clone(),
                    None => return,
                };
                let modifiers = u32::from(m.alt)
                    | u32::from(m.control) << 1
                    | u32::from(m.platform) << 2
                    | u32::from(m.shift) << 3;
                self.send(Act::Input(PageInput::Key { key, modifiers }));
            }
            Kind::Device => {
                const KEYS: [&str; 9] = [
                    "enter",
                    "backspace",
                    "delete",
                    "tab",
                    "escape",
                    "up",
                    "down",
                    "left",
                    "right",
                ];
                if command || !KEYS.contains(&stroke.key.as_str()) {
                    return;
                }
                self.send(Act::Key(stroke.key.clone()));
            }
        }
        cx.stop_propagation();
    }
}

fn dom_key(key: &str) -> Option<String> {
    let name = match key {
        "enter" => "Enter",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "delete" => "Delete",
        "insert" => "Insert",
        "escape" => "Escape",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        _ => {
            let number = key.strip_prefix('f')?.parse::<u8>().ok()?;
            return (1..=11).contains(&number).then(|| format!("F{number}"));
        }
    };
    Some(name.into())
}

impl EntityInputHandler for Screen {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.marked.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let end = self.marked.encode_utf16().count();
        (end > 0).then_some(0..end)
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        if !std::mem::take(&mut self.marked).is_empty() && self.kind == Kind::Browser {
            self.send(Act::Input(PageInput::Compose(String::new())));
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.marked.clear();
        if !text.is_empty() {
            self.text(text.into());
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.marked = text.into();
        if self.kind == Kind::Browser {
            self.send(Act::Input(PageInput::Compose(text.into())));
        }
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(Bounds::new(element.origin, size(px(1.), px(16.))))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// The largest place of this shape in the middle of an area.
pub fn fit(area: Size<Pixels>, shape: (f32, f32), most: f32) -> Bounds<Pixels> {
    let by = (f32::from(area.width) / shape.0.max(1.))
        .min(f32::from(area.height) / shape.1.max(1.))
        .min(most)
        .max(0.);
    let fitted = size(px(shape.0 * by), px(shape.1 * by));
    let corner = point(
        (area.width - fitted.width) * 0.5,
        (area.height - fitted.height) * 0.5,
    );
    Bounds::new(corner, fitted)
}

/// That the stream is gone, and what went wrong.
pub fn notes(screen: &Entity<Screen>, cx: &App) -> Vec<AnyElement> {
    let p = palette(cx);
    let state = screen.read(cx);
    let note = || {
        h_flex()
            .flex_none()
            .w_full()
            .px(px(12.))
            .py(px(4.))
            .gap(px(6.))
            .border_b_1()
    };
    let mut notes = Vec::new();
    if state.lost {
        let words = muted(t("Нет связи, подключаюсь"), cx);
        notes.push(note().border_color(p.line).child(words).into_any_element());
    }
    if let Some(problem) = state.problem.clone() {
        let screen = screen.clone();
        let hide = icon("hide-problem", IconName::X, t("Скрыть"), cx).on_click(move |_, _, cx| {
            screen.update(cx, |screen, cx| {
                screen.problem = None;
                cx.notify();
            })
        });
        let words = ui::problem(problem, cx).flex_1().min_w_0();
        notes.push(
            note()
                .border_color(p.line)
                .child(words)
                .child(hide)
                .into_any_element(),
        );
    }
    notes
}

/// The canvas through which the stage is measured and text reaches the screen.
pub fn input_canvas<V: 'static>(
    view: Entity<V>,
    screen: Entity<Screen>,
    measured: impl FnOnce(&mut V, Bounds<Pixels>, &mut Window, &mut Context<V>) + 'static,
) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            view.update(cx, |view, cx| measured(view, bounds, window, cx));
        },
        move |bounds, _, window, cx| {
            let focus = screen.read(cx).focus.clone();
            window.handle_input(&focus, ElementInputHandler::new(bounds, screen), cx);
        },
    )
    .absolute()
    .size_full()
}

/// Draws once more, because the layout depends on what was just measured.
pub fn again<V: 'static>(window: &mut Window, cx: &mut Context<V>) {
    let view = cx.entity();
    window.on_next_frame(move |_, cx| view.update(cx, |_, cx| cx.notify()));
}

pub fn fenced(text: &str, language: &str) -> String {
    let fence = if text.contains("```") { "````" } else { "```" };
    format!("{fence}{language}\n{text}\n{fence}")
}

#[derive(Deserialize)]
struct About {
    available: bool,
    tab: String,
    tabs: Vec<Page>,
}

impl About {
    fn open(&self) -> Option<&Page> {
        self.tabs.iter().find(|page| page.id == self.tab)
    }
}

#[derive(Deserialize)]
struct Page {
    id: String,
    url: String,
    title: String,
    loading: bool,
    /// CSS pixels, which are also those of the input.
    size: (u32, u32),
    busy: bool,
    agent: bool,
    crashed: bool,
    dialog: Option<Dialog>,
    choice: Option<Choice>,
    /// The page waits for files: whether it takes many.
    files: Option<bool>,
    pointer: Option<Spot>,
    errors: usize,
}

#[derive(Deserialize)]
struct Spot {
    x: f64,
    y: f64,
}

#[derive(Deserialize)]
struct Dialog {
    kind: String,
    text: String,
    answer: String,
}

#[derive(Deserialize)]
struct Element {
    selector: String,
    html: String,
    components: Vec<String>,
    rect: [f64; 4],
}

#[derive(Deserialize)]
struct Record {
    lines: Vec<Line>,
    loads: Vec<Load>,
}

#[derive(Deserialize)]
struct Line {
    level: String,
    text: String,
    place: String,
}

#[derive(Deserialize)]
struct Load {
    method: String,
    url: String,
    status: i64,
    failure: String,
    time: Option<f64>,
}

impl Load {
    fn bad(&self) -> bool {
        !self.failure.is_empty() || self.status >= 400
    }

    fn outcome(&self) -> String {
        match (self.failure.as_str(), self.status) {
            ("", 0) => "…".into(),
            ("", status) => status.to_string(),
            (failure, _) => failure.into(),
        }
    }
}

impl Record {
    fn failed(&self) -> bool {
        self.lines.iter().any(|line| line.level == "error") || self.loads.iter().any(Load::bad)
    }

    fn errors(&self) -> String {
        let lines = self.lines.iter().filter(|line| line.level == "error");
        let lines = lines.map(|line| match line.place.as_str() {
            "" => line.text.clone(),
            place => format!("{} ({place})", line.text),
        });
        let loads = self.loads.iter().filter(|load| load.bad());
        let loads = loads.map(|load| format!("{} {}: {}", load.method, load.url, load.outcome()));
        lines.chain(loads).collect::<Vec<_>>().join("\n")
    }
}

enum Picking {
    Off,
    Armed,
    Sent,
    Found { element: Element, url: String },
}

fn local(url: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(url).ok()?;
    let here = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    (here && url.scheme().starts_with("http")).then_some(url)
}

/// The rows of an open `<select>`: a group heading, or the number of an option.
fn choice_rows(choice: &Choice) -> Vec<Result<usize, String>> {
    let mut rows = Vec::new();
    let mut group = "";
    for (n, option) in choice.options.iter().enumerate() {
        if !option.group.is_empty() && option.group != group {
            rows.push(Err(option.group.clone()));
        }
        group = &option.group;
        rows.push(Ok(n));
    }
    rows
}

pub struct Browser {
    session: String,
    hub: Entity<Hub>,
    screen: Entity<Screen>,
    about: Option<Rc<About>>,
    address: Entity<InputState>,
    question: Entity<InputState>,
    answer: Entity<InputState>,
    mobile: bool,
    stage: Bounds<Pixels>,
    pick: Picking,
    logged: bool,
    record: Option<Rc<Record>>,
    records: ListState,
    uploading: bool,
    /// How many clicks the button that is down stands for.
    pressed: Option<u32>,
    clicks: u32,
    moving: Option<PageInput>,
    dialog_focus: FocusHandle,
    choice_focus: FocusHandle,
    choice_at: Option<usize>,
    choices: UniformListScrollHandle,
    _subscriptions: [Subscription; 5],
}

impl Browser {
    pub fn new(
        session: String,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let screen = cx.new(|cx| Screen::new(session.clone(), &hub, Kind::Browser, cx));
        let address = cx.new(|cx| InputState::new(window, cx).placeholder(t("Адрес")));
        let question =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("Что с ним сделать?")));
        let answer = cx.new(|cx| InputState::new(window, cx));
        let _subscriptions = [
            cx.observe(&screen, |_, _, cx| cx.notify()),
            cx.subscribe_in(&screen, window, Self::told),
            cx.subscribe_in(
                &address,
                window,
                |this, address, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.go(window, cx),
                    InputEvent::Focus => {
                        address.update(cx, |state, cx| state.select_all(window, cx))
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(&question, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.describe(cx);
                }
            }),
            cx.subscribe_in(
                &answer,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.answer(true, window, cx);
                    }
                },
            ),
        ];
        Self {
            session,
            hub,
            screen,
            about: None,
            address,
            question,
            answer,
            mobile: false,
            stage: Bounds::default(),
            pick: Picking::Off,
            logged: false,
            record: None,
            records: ListState::new(0, ListAlignment::Top, px(200.)),
            uploading: false,
            pressed: None,
            clicks: 1,
            moving: None,
            dialog_focus: cx.focus_handle(),
            choice_focus: cx.focus_handle(),
            choice_at: None,
            choices: UniformListScrollHandle::new(),
            _subscriptions,
        }
    }

    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.screen.update(cx, |screen, cx| screen.show(shown, cx));
    }

    fn send(&self, act: Act, cx: &App) {
        self.screen.read(cx).send(act);
    }

    fn problem(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        self.screen.update(cx, |screen, cx| {
            screen.problem = Some(text);
            cx.notify();
        });
    }

    fn page(&self) -> Option<&Page> {
        self.about.as_ref()?.open()
    }

    fn told(
        &mut self,
        _: &Entity<Screen>,
        view: &View,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match view {
            View::About(value) => {
                if let Ok(about) = serde_json::from_value::<About>(value.clone()) {
                    self.learn(about, window, cx);
                }
            }
            View::Element(value) => self.found(value.clone(), window, cx),
            View::Picture(data) => self.attach(data.clone(), cx),
            View::Record(value) => {
                if let Ok(record) = serde_json::from_value::<Record>(value.clone()) {
                    let count = record.lines.len() + record.loads.len();
                    self.records.reset(count);
                    self.record = Some(Rc::new(record));
                }
            }
            View::Frame { .. } | View::Problem(_) => {}
        }
        cx.notify();
    }

    fn learn(&mut self, about: About, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.about.take();
        let before = old.as_deref().and_then(About::open);
        let now = about.open();
        let place = |page: Option<&Page>| page.map(|page| (page.id.clone(), page.url.clone()));
        if place(before) != place(now) {
            let url = now.map(|page| page.url.clone()).unwrap_or_default();
            let url = if url == "about:blank" {
                String::new()
            } else {
                url
            };
            self.address
                .update(cx, |state, cx| state.set_value(url, window, cx));
            self.pick = Picking::Off;
        }
        let errors = now.map(|page| (page.id.as_str(), page.errors));
        if self.logged
            && errors.is_some()
            && errors != before.map(|page| (page.id.as_str(), page.errors))
        {
            self.send(Act::Record, cx);
        }
        let asks = |page: Option<&Page>| {
            let page = page?;
            let dialog = page.dialog.as_ref()?;
            Some((page.id.clone(), dialog.kind.clone(), dialog.text.clone()))
        };
        if asks(before) != asks(now)
            && let Some(dialog) = now.and_then(|page| page.dialog.as_ref())
        {
            if dialog.kind == "prompt" {
                let value = dialog.answer.clone();
                self.answer.update(cx, |state, cx| {
                    state.set_value(value, window, cx);
                    state.focus(window, cx);
                });
            } else {
                self.dialog_focus.focus(window, cx);
            }
        }
        let turn = |page: Option<&Page>| Some(page?.choice.as_ref()?.turn);
        if turn(before) != turn(now)
            && let Some(choice) = now.and_then(|page| page.choice.as_ref())
        {
            self.choice_at = choice.options.iter().position(|option| option.chosen);
            let chosen = self.choice_at;
            let row = choice_rows(choice)
                .iter()
                .position(|row| row.as_ref().ok() == chosen.as_ref());
            self.choices
                .scroll_to_item(row.unwrap_or(0), ScrollStrategy::Center);
            self.choice_focus.focus(window, cx);
        }
        self.about = Some(Rc::new(about));
    }

    fn found(&mut self, value: serde_json::Value, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.pick, Picking::Sent) {
            return;
        }
        let url = self.page().map(|page| page.url.clone()).unwrap_or_default();
        match serde_json::from_value::<Option<Element>>(value) {
            Ok(Some(element)) => {
                self.pick = Picking::Found { element, url };
                self.question.update(cx, |state, cx| {
                    state.set_value("", window, cx);
                    state.focus(window, cx);
                });
            }
            _ => {
                self.pick = Picking::Off;
                self.problem(t("В этом месте нет элемента."), cx);
            }
        }
    }

    fn hand(&mut self, text: String, cx: &mut Context<Self>) {
        self.hub
            .update(cx, |hub, cx| hub.want(Want::Insert(text), cx));
    }

    fn describe(&mut self, cx: &mut Context<Self>) {
        let Picking::Found { element, url } = &self.pick else {
            return;
        };
        let mut lines = vec![
            fill("Элемент на странице {0}", &[&url]),
            fill("Селектор: `{0}`", &[&element.selector]),
        ];
        if !element.components.is_empty() {
            lines.push(fill("Компоненты: {0}", &[&element.components.join(" > ")]));
        }
        lines.push(fenced(&element.html, "html"));
        let question = self.question.read(cx).value().trim().to_owned();
        if !question.is_empty() {
            lines.push(question);
        }
        self.pick = Picking::Off;
        self.hand(lines.join("\n"), cx);
        cx.notify();
    }

    fn hand_errors(&mut self, cx: &mut Context<Self>) {
        let (Some(record), Some(page)) = (&self.record, self.page()) else {
            return;
        };
        let text = format!(
            "{}\n{}",
            fill("Ошибки на странице {0}", &[&page.url]),
            fenced(&record.errors(), "")
        );
        self.hand(text, cx);
    }

    fn attach(&mut self, data: String, cx: &mut Context<Self>) {
        match STANDARD.decode(data.rsplit(',').next().unwrap_or_default()) {
            Ok(bytes) => self
                .hub
                .update(cx, |hub, cx| hub.want(Want::Picture(bytes), cx)),
            Err(error) => self.problem(error.to_string(), cx),
        }
    }

    fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let to = self.address.read(cx).value().trim().to_owned();
        if to.is_empty() {
            return;
        }
        let act = if self.page().is_some() {
            Act::Go(to)
        } else {
            Act::Open(to)
        };
        self.screen.update(cx, |screen, _| screen.open(act));
        cx.notify();
        self.screen.read(cx).focus.clone().focus(window, cx);
    }

    fn another(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen
            .update(cx, |screen, _| screen.open(Act::Open("about:blank".into())));
        cx.notify();
        self.address.update(cx, |state, cx| state.focus(window, cx));
    }

    fn open_here(&mut self, of: reqwest::Url, cx: &mut Context<Self>) {
        let (api, worker) = {
            let screen = self.screen.read(cx);
            (screen.api.clone(), screen.worker.clone())
        };
        let port = of.port_or_known_default().unwrap_or(80);
        let asked =
            api.host::<u16, _>(serde_json::json!({ "port": { "worker": worker, "port": port } }));
        when_done(asked, cx, move |this, port, cx| {
            let to = port.and_then(|port| {
                let mut to = of.clone();
                let host = reqwest::Url::parse(api.base())?;
                to.set_host(host.host_str())?;
                to.set_port(Some(port))
                    .ok()
                    .context("Этот адрес не открыть")?;
                anyhow::Ok(to)
            });
            match to {
                Ok(to) => cx.open_url(to.as_str()),
                Err(error) => this.problem(format!("{error:#}"), cx),
            }
        });
    }

    fn answer(&mut self, accept: bool, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.page().and_then(|page| page.dialog.as_ref());
        let prompt = prompt.is_some_and(|dialog| dialog.kind == "prompt");
        let text = prompt.then(|| self.answer.read(cx).value().to_string());
        self.send(Act::Answer { accept, text }, cx);
        self.screen.read(cx).focus.clone().focus(window, cx);
    }

    fn choose_files(&mut self, many: bool, cx: &mut Context<Self>) {
        let Some(of) = self.page().map(|page| page.id.clone()) else {
            return;
        };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: many,
            prompt: None,
        });
        let (api, worker) = {
            let screen = self.screen.read(cx);
            (screen.api.clone(), screen.worker.clone())
        };
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let files = match picked.await {
                Ok(Ok(Some(files))) => files,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| this.problem(format!("{error:#}"), cx));
                    return;
                }
                _ => return,
            };
            let told = this.update(cx, |this, cx| {
                this.uploading = true;
                cx.notify();
            });
            if told.is_err() {
                return;
            }
            let upload = async {
                let mut paths = Vec::new();
                for file in files {
                    let own = ui::folder_name(&file);
                    let name = format!("{}-{own}", uuid::Uuid::new_v4().simple());
                    let data = cx
                        .background_spawn(async move { std::fs::read(file) })
                        .await?;
                    let mut path = PathBuf::new();
                    for from in (0..data.len().max(1)).step_by(PART) {
                        let part = &data[from..data.len().min(from + PART)];
                        let what = Of::Keep {
                            name: name.clone(),
                            from: from as u64,
                            data: STANDARD.encode(part),
                        };
                        path = api.session(&worker, &session, None, what).await?;
                    }
                    paths.push(path);
                }
                Result::<_>::Ok(paths)
            };
            let paths = upload.await;
            let _ = this.update(cx, |this, cx| {
                this.uploading = false;
                match paths {
                    Ok(paths) => {
                        let waits = this.page().is_some_and(|p| p.id == of && p.files.is_some());
                        if waits {
                            this.send(Act::Give(paths), cx);
                        }
                    }
                    Err(error) => this.problem(format!("{error:#}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn measured(&mut self, stage: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.stage != stage {
            self.stage = stage;
            again(window, cx);
        }
        let (width, height) = if self.mobile {
            PHONE
        } else {
            let side = |side: Pixels| f32::from(side).round() as u32;
            (side(stage.size.width), side(stage.size.height))
        };
        let room = Room {
            width,
            height,
            scale: window.scale_factor().min(2.),
            mobile: self.mobile,
        };
        self.screen.update(cx, |screen, cx| screen.resize(room, cx));
    }

    /// The place of the page inside the stage.
    fn shown(&self) -> Bounds<Pixels> {
        let (width, height) = self.page().map_or((1, 1), |page| page.size);
        fit(self.stage.size, (width as f32, height as f32), 1.)
    }

    fn at(&self, position: Point<Pixels>) -> Option<(f64, f64)> {
        let (width, height) = self.page()?.size;
        let shown = self.shown();
        let at = position - self.stage.origin - shown.origin;
        let part = |value: Pixels, of: Pixels, to: u32| {
            let to = f64::from(to);
            let value = f64::from(value / of.max(px(1.))) * to;
            value.min(to - 1.).max(0.).round()
        };
        Some((
            part(at.x, shown.size.width, width),
            part(at.y, shown.size.height, height),
        ))
    }

    fn down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.screen.read(cx).focus.clone().focus(window, cx);
        let Some((x, y)) = self.at(event.position) else {
            return;
        };
        match self.pick {
            Picking::Off => {
                self.clicks = event.click_count as u32;
                self.pressed = Some(self.clicks);
                let clicks = self.clicks;
                self.send(Act::Input(PageInput::Down { x, y, clicks }), cx);
            }
            Picking::Armed => {
                self.pick = Picking::Sent;
                self.send(Act::Pick { x, y }, cx);
                cx.notify();
            }
            _ => {}
        }
    }

    fn flush(&mut self, cx: &App) {
        if let Some(moved) = self.moving.take() {
            self.send(Act::Input(moved), cx);
        }
    }

    fn moved(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some((x, y)) = self.at(event.position) else {
            return;
        };
        if !matches!(self.pick, Picking::Off) {
            return;
        }
        let held = event.pressed_button == Some(MouseButton::Left);
        // One movement a frame is enough for the worker.
        if self
            .moving
            .replace(PageInput::Move { x, y, held })
            .is_none()
        {
            let view = cx.entity();
            window.on_next_frame(move |_, cx| view.update(cx, |this, cx| this.flush(cx)));
        }
    }

    fn up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(clicks) = self.pressed.take() else {
            return;
        };
        self.flush(cx);
        if let Some((x, y)) = self.at(event.position) {
            self.send(Act::Input(PageInput::Up { x, y, clicks }), cx);
        }
    }

    fn wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((x, y)) = self.at(event.position) else {
            return;
        };
        let by = event.delta.pixel_delta(px(16.));
        let (dx, dy) = (-f64::from(f32::from(by.x)), -f64::from(f32::from(by.y)));
        self.send(Act::Input(PageInput::Wheel { x, y, dx, dy }), cx);
        cx.stop_propagation();
    }

    fn pages(&self, about: &About, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let tabs = about.tabs.iter().enumerate().map(|(n, page)| {
            let on = page.id == about.tab;
            let name = [&page.title, &page.url].into_iter().find(|s| !s.is_empty());
            let name = name.map_or(t("Новая страница").into(), |name| name.clone());
            let (choose, close) = (page.id.clone(), page.id.clone());
            let label = fill("Закрыть {0}", &[&name]);
            h_flex()
                .max_w(px(200.))
                .min_w_0()
                .rounded(px(5.))
                .when(on, |this| this.bg(p.hover))
                .child(
                    h_flex()
                        .id(("page-tab", n))
                        .role(Role::Tab)
                        .aria_selected(on)
                        .aria_label(SharedString::from(name.clone()))
                        .tooltip(ui::tip(page.url.clone()))
                        .cursor_pointer()
                        .h(px(24.))
                        .min_w(px(40.))
                        .pl(px(9.))
                        .pr(px(4.))
                        .gap(px(5.))
                        .text_color(if on { p.ink } else { p.muted })
                        .when(page.agent, |this| {
                            this.child(div().size(px(6.)).flex_none().rounded_full().bg(p.accent))
                        })
                        .child(div().truncate().child(name))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.send(Act::Tab(choose.clone()), cx)
                        })),
                )
                .child(
                    quiet(("close-page", n), cx)
                        .icon(IconName::X)
                        .accessibility_label(label)
                        .tooltip(t("Закрыть"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.send(Act::Close(close.clone()), cx)
                        })),
                )
        });
        let tabs: Vec<_> = tabs.collect();
        h_flex()
            .id("pages")
            .role(Role::TabList)
            .aria_label(t("Страницы"))
            .flex_none()
            .w_full()
            .overflow_x_scroll()
            .px(px(8.))
            .py(px(3.))
            .gap(px(2.))
            .border_b_1()
            .border_color(p.line)
            .children(tabs)
            .child(
                icon("new-page", IconName::Plus, t("Новая страница"), cx)
                    .on_click(cx.listener(|this, _, window, cx| this.another(window, cx))),
            )
    }

    fn tools(&self, about: Option<&About>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let page = about.and_then(About::open);
        let none = page.is_none();
        let loading = page.is_some_and(|page| page.loading);
        let errors = page.map_or(0, |page| page.errors);
        let here = page.and_then(|page| local(&page.url));
        let picking = !matches!(self.pick, Picking::Off);
        let lit = |on: bool, button: gpui_kit::component::button::Button| {
            button
                .selected(on)
                .when(on, |this| this.bg(p.chosen).text_color(p.accent))
        };
        let back = icon("back", IconName::ArrowLeft, t("Назад"), cx).disabled(none);
        let back = back.on_click(cx.listener(|this, _, _, cx| this.send(Act::Step(-1), cx)));
        let forward = icon("forward", IconName::ArrowRight, t("Вперёд"), cx).disabled(none);
        let forward = forward.on_click(cx.listener(|this, _, _, cx| this.send(Act::Step(1), cx)));
        let reload = if loading {
            icon("stop", IconName::X, t("Остановить загрузку"), cx)
                .on_click(cx.listener(|this, _, _, cx| this.send(Act::Release, cx)))
        } else {
            icon("reload", IconName::RotateCw, t("Обновить"), cx)
                .disabled(none)
                .on_click(cx.listener(|this, _, _, cx| this.send(Act::Reload, cx)))
        };
        let address = div()
            .flex_1()
            .min_w(px(140.))
            .px(px(4.))
            .on_action(cx.listener(|this, _: &Escape, window, cx| {
                let url = this.page().map(|page| page.url.clone()).unwrap_or_default();
                this.address
                    .update(cx, |state, cx| state.set_value(url, window, cx));
            }))
            .child(
                Input::new(&self.address)
                    .small()
                    .aria_label(t("Адрес"))
                    .disabled(about.is_some_and(|about| !about.available)),
            );
        let single = about.is_some_and(|about| about.tabs.len() == 1);
        let mobile = self.mobile;
        let phone = icon(
            "mobile",
            IconName::Smartphone,
            if mobile {
                t("Показать как на компьютере")
            } else {
                t("Показать как на телефоне")
            },
            cx,
        );
        let phone = lit(mobile, phone).on_click(cx.listener(|this, _, _, cx| {
            this.mobile = !this.mobile;
            cx.notify();
        }));
        let pick = icon(
            "pick",
            IconName::SquareMousePointer,
            t("Указать элемент"),
            cx,
        )
        .disabled(none);
        let pick = lit(picking, pick).on_click(cx.listener(|this, _, _, cx| {
            this.pick = match this.pick {
                Picking::Off => Picking::Armed,
                _ => Picking::Off,
            };
            cx.notify();
        }));
        let label = match errors {
            0 => t("Консоль").to_owned(),
            count => fill("Консоль, ошибок: {0}", &[&count]),
        };
        let console = quiet("console", cx)
            .label(t("Консоль"))
            .accessibility_label(label)
            .disabled(none)
            .when(errors > 0, |this| {
                this.child(ui::problem(errors.to_string(), cx))
            });
        let console = lit(self.logged, console).on_click(cx.listener(|this, _, _, cx| {
            this.logged = !this.logged;
            this.record = None;
            if this.logged {
                this.send(Act::Record, cx);
            }
            cx.notify();
        }));
        let picture = quiet("picture", cx)
            .label(t("Снимок в сообщение"))
            .disabled(none)
            .on_click(cx.listener(|this, _, _, cx| this.send(Act::Picture, cx)));
        h_flex()
            .flex_none()
            .flex_wrap()
            .w_full()
            .px(px(8.))
            .py(px(3.))
            .gap(px(2.))
            .border_b_1()
            .border_color(p.line)
            .child(back)
            .child(forward)
            .child(reload)
            .child(address)
            .when(single, |this| {
                this.child(
                    icon("new-page", IconName::Plus, t("Новая страница"), cx)
                        .on_click(cx.listener(|this, _, window, cx| this.another(window, cx))),
                )
            })
            .child(phone)
            .child(pick)
            .child(console)
            .child(picture)
            .when_some(here, |this, url| {
                this.child(
                    icon(
                        "open-here",
                        IconName::ExternalLink,
                        t("Открыть на этом устройстве"),
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.open_here(url.clone(), cx))),
                )
            })
    }

    fn stage(&self, about: Option<&Rc<About>>, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let page = about.and_then(|about| about.open());
        let image = self.screen.read(cx).image.clone();
        let focus = self.screen.read(cx).focus.clone();
        let shown = self.shown();
        let size = page.map_or((1, 1), |page| page.size);
        let across = |x: f64| shown.size.width * (x / f64::from(size.0.max(1))) as f32;
        let down = |y: f64| shown.size.height * (y / f64::from(size.1.max(1))) as f32;
        let picking = !matches!(self.pick, Picking::Off);
        let screen = self.screen.clone();
        let stage = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(p.bg)
            .track_focus(&focus)
            .when(focus.is_focused(window), |this| this.key_context("Screen"))
            .on_key_down(move |event, window, cx| {
                screen.update(cx, |screen, cx| screen.key(event, window, cx))
            })
            .child(input_canvas(
                cx.entity(),
                self.screen.clone(),
                Self::measured,
            ));
        let stage = match (page, image) {
            (Some(page), Some(image)) => {
                let title = match page.title.as_str() {
                    "" => t("Страница").to_owned(),
                    title => title.to_owned(),
                };
                let pointer = page.pointer.as_ref().filter(|_| page.busy).map(|at| {
                    div()
                        .absolute()
                        .left(across(at.x) - px(9.))
                        .top(down(at.y) - px(9.))
                        .size(px(18.))
                        .rounded_full()
                        .border_2()
                        .border_color(white())
                        .bg(p.accent)
                });
                let picked = match &self.pick {
                    Picking::Found { element, .. } => Some(element.rect),
                    _ => None,
                };
                let picked = picked.map(|[x, y, width, height]| {
                    div()
                        .absolute()
                        .left(across(x))
                        .top(down(y))
                        .w(across(width))
                        .h(down(height))
                        .rounded(px(3.))
                        .border_2()
                        .border_color(p.accent)
                });
                stage.child(
                    div()
                        .id("page")
                        .role(Role::Image)
                        .aria_label(SharedString::from(title))
                        .absolute()
                        .left(shown.origin.x)
                        .top(shown.origin.y)
                        .w(shown.size.width)
                        .h(shown.size.height)
                        .bg(white())
                        .when(picking, |this| this.cursor_crosshair())
                        .child(img(image).size_full().object_fit(ObjectFit::Fill))
                        .children(pointer)
                        .children(picked)
                        .on_mouse_down(MouseButton::Left, cx.listener(Self::down))
                        .on_mouse_move(cx.listener(Self::moved))
                        .on_mouse_up(MouseButton::Left, cx.listener(Self::up))
                        .on_mouse_up_out(MouseButton::Left, cx.listener(Self::up))
                        .on_scroll(cx.listener(Self::wheel)),
                )
            }
            _ => stage,
        };
        let empty = match about {
            None => Some(t("Подключаюсь")),
            Some(about) if !about.available => Some(t(
                "На воркере нет Chromium. Установите Chromium, Chrome, Brave или Edge.",
            )),
            Some(_) if page.is_none() && self.screen.read(cx).opening => {
                Some(t("Открываю страницу"))
            }
            Some(_) if page.is_none() => Some(t("Откройте сайт или попросите агента.")),
            Some(_) => None,
        };
        stage
            .when_some(empty, |this, words| {
                this.child(ui::blank(words, cx).absolute().top_0().left_0())
            })
            .children(self.floating(page, cx))
            .children(page.and_then(|page| self.choice(page, cx)))
            .children(page.and_then(|page| self.shade(page, cx)))
    }

    fn floating(&self, page: Option<&Page>, cx: &mut Context<Self>) -> Option<Div> {
        let p = palette(cx);
        let float = || {
            div()
                .border_1()
                .border_color(p.line)
                .rounded(px(7.))
                .bg(p.surface)
                .shadow_lg()
        };
        let caption = |words: &'static str| float().px(px(12.)).py(px(6.)).child(words);
        let busy = page.is_some_and(|page| page.busy);
        let picking = match &self.pick {
            Picking::Off => None,
            Picking::Armed | Picking::Sent => {
                Some(caption(t("Щёлкните по элементу. Escape отменяет.")))
            }
            Picking::Found { element, .. } => Some(
                float()
                    .occlude()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(8.))
                    .w(px(440.))
                    .max_w_full()
                    .child(
                        div()
                            .truncate()
                            .font_family("JetBrains Mono")
                            .text_size(ui::SMALL)
                            .child(ui::visible(&element.selector)),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .child(
                                div().flex_1().child(
                                    Input::new(&self.question)
                                        .small()
                                        .aria_label(t("Что с ним сделать?")),
                                ),
                            )
                            .child(
                                ui::solid("describe", t("Вставить в сообщение"))
                                    .on_click(cx.listener(|this, _, _, cx| this.describe(cx))),
                            )
                            .child(icon("unpick", IconName::X, t("Отменить"), cx).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.pick = Picking::Off;
                                    cx.notify();
                                }),
                            )),
                    ),
            ),
        };
        if !busy && picking.is_none() {
            return None;
        }
        Some(
            v_flex()
                .absolute()
                .bottom(px(14.))
                .left_0()
                .w_full()
                .px(px(10.))
                .items_center()
                .gap(px(6.))
                .when(busy, |this| {
                    this.child(caption(t("Агент работает в браузере")))
                })
                .children(picking),
        )
    }

    fn choice(&self, page: &Page, cx: &mut Context<Self>) -> Option<Div> {
        let p = palette(cx);
        let choice = page.choice.as_ref()?;
        let shown = self.shown();
        let [x, y, width, height] = choice.place;
        let (wide, high) = (self.stage.size.width, self.stage.size.height);
        let scale = shown.size.width / px(page.size.0.max(1) as f32);
        let top = shown.origin.y + px(y as f32 * scale);
        let bottom = top + px(height as f32 * scale);
        let above = (top + bottom) * 0.5 > high * 0.5;
        let room = if above { top } else { high - bottom } - px(4.);
        let rows = Rc::new(choice_rows(choice));
        let tall = (ROW * rows.len() as f32 + px(10.)).min(room.max(ROW));
        let left = (shown.origin.x + px(x as f32 * scale))
            .min(wide - px(204.))
            .max(px(4.));
        let options: Rc<Vec<_>> = Rc::new(choice.options.clone());
        let at = self.choice_at;
        let view = cx.entity();
        let count = rows.len();
        let list = uniform_list("choices", count, move |range, _, cx| {
            let p = palette(cx);
            range
                .map(|row| match &rows[row] {
                    Err(group) => muted(group.clone(), cx)
                        .h(ROW)
                        .px(px(9.))
                        .flex()
                        .items_end()
                        .into_any_element(),
                    &Ok(n) => {
                        let option = &options[n];
                        let view = view.clone();
                        h_flex()
                            .id(("option", n))
                            .role(Role::ListBoxOption)
                            .aria_selected(option.chosen)
                            .h(ROW)
                            .w_full()
                            .px(px(9.))
                            .rounded(px(4.))
                            .when(option.chosen, |this| this.bg(p.chosen))
                            .when(at == Some(n), |this| this.bg(p.hover))
                            .when(option.disabled, |this| this.text_color(p.muted))
                            .child(div().truncate().child(option.text.clone()))
                            .when(!option.disabled, |this| {
                                this.cursor_pointer()
                                    .hover(|style| style.bg(p.hover))
                                    .on_click(move |_, _, cx| {
                                        view.read(cx).send(Act::Choose(Some(n)), cx)
                                    })
                            })
                            .into_any_element()
                    }
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.choices)
        .size_full();
        let box_ = div()
            .id("choice")
            .role(Role::ListBox)
            .aria_label(t("Выбор на странице"))
            .track_focus(&self.choice_focus)
            .occlude()
            .absolute()
            .left(left)
            .map(|this| match above {
                true => this.bottom(high - top),
                false => this.top(bottom),
            })
            .w(px(width as f32 * scale).max(px(200.)).min(wide - px(8.)))
            .h(tall)
            .p(px(4.))
            .border_1()
            .border_color(p.line)
            .rounded(px(7.))
            .bg(p.surface)
            .shadow_lg()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let about = this.about.clone();
                let page = about.as_deref().and_then(About::open);
                let Some(choice) = page.and_then(|page| page.choice.as_ref()) else {
                    return;
                };
                let enabled: Vec<usize> = (0..choice.options.len())
                    .filter(|n| !choice.options[*n].disabled)
                    .collect();
                let step = match event.keystroke.key.as_str() {
                    "escape" => {
                        this.send(Act::Choose(None), cx);
                        return cx.stop_propagation();
                    }
                    "enter" => {
                        if let Some(n) = this.choice_at {
                            this.send(Act::Choose(Some(n)), cx);
                        }
                        return cx.stop_propagation();
                    }
                    "down" => 1,
                    "up" => enabled.len().saturating_sub(1),
                    _ => return,
                };
                let here = enabled.iter().position(|n| Some(*n) == this.choice_at);
                let next = here.map_or(0, |here| (here + step) % enabled.len().max(1));
                this.choice_at = enabled.get(next).copied();
                let chosen = this.choice_at;
                let row = choice_rows(choice)
                    .iter()
                    .position(|row| row.as_ref().ok() == chosen.as_ref());
                this.choices
                    .scroll_to_item(row.unwrap_or(0), ScrollStrategy::Nearest);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(list);
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(
                    div()
                        .id("close-choice")
                        .aria_label(t("Закрыть список"))
                        .occlude()
                        .absolute()
                        .size_full()
                        .on_click(cx.listener(|this, _, _, cx| this.send(Act::Choose(None), cx))),
                )
                .child(box_),
        )
    }

    fn shade(&self, page: &Page, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let p = palette(cx);
        let card = || {
            v_flex()
                .w(px(340.))
                .max_w_full()
                .gap(px(12.))
                .p(px(16.))
                .border_1()
                .border_color(p.line)
                .rounded(px(9.))
                .bg(p.surface)
                .shadow_lg()
        };
        let end = || h_flex().w_full().justify_end().gap(px(6.));
        let card = if page.crashed {
            card().child(t("Страница упала")).child(
                end().child(
                    ui::solid("restore", t("Открыть снова"))
                        .on_click(cx.listener(|this, _, _, cx| this.send(Act::Reload, cx))),
                ),
            )
        } else if let Some(dialog) = &page.dialog {
            let alert = dialog.kind == "alert";
            card()
                .track_focus(&self.dialog_focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "enter" {
                        if this.dialog_focus.is_focused(window) {
                            this.answer(true, window, cx);
                        }
                        cx.stop_propagation();
                    }
                }))
                .child(div().child(ui::visible(&dialog.text)))
                .when(dialog.kind == "prompt", |this| {
                    this.child(Input::new(&self.answer).small().aria_label(t("Ответ")))
                })
                .child(
                    end()
                        .when(!alert, |this| {
                            this.child(ui::plain("refuse", t("Отмена")).on_click(
                                cx.listener(|this, _, window, cx| this.answer(false, window, cx)),
                            ))
                        })
                        .child(
                            ui::solid(
                                "accept",
                                if alert {
                                    t("Понятно")
                                } else {
                                    t("ОК")
                                },
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.answer(true, window, cx)),
                            ),
                        ),
                )
        } else {
            let many = page.files?;
            let words = if many {
                t("Страница ждёт файлы")
            } else {
                t("Страница ждёт файл")
            };
            let choose = if self.uploading {
                t("Загружаю")
            } else {
                t("Выбрать")
            };
            card().child(words).child(
                end()
                    .child(ui::plain("no-files", t("Отмена")).on_click(
                        cx.listener(|this, _, _, cx| this.send(Act::Give(Vec::new()), cx)),
                    ))
                    .child(
                        ui::solid("choose-files", choose)
                            .disabled(self.uploading)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.choose_files(many, cx)),
                            ),
                    ),
            )
        };
        Some(
            div()
                .id("shade")
                .role(Role::AlertDialog)
                .aria_label(t("Сообщение страницы"))
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(12.))
                .bg(black().opacity(0.35))
                .child(card),
        )
    }

    fn console(&self, cx: &mut Context<Self>) -> Div {
        let failed = self.record.as_ref().is_some_and(|record| record.failed());
        let bar = ui::bar(cx)
            .child(div().flex_1().child(t("Консоль")))
            .child(
                ui::plain("record", t("Обновить"))
                    .on_click(cx.listener(|this, _, _, cx| this.send(Act::Record, cx))),
            )
            .child(
                ui::plain("hand-errors", t("Вставить в сообщение"))
                    .disabled(!failed)
                    .on_click(cx.listener(|this, _, _, cx| this.hand_errors(cx))),
            )
            .child(
                icon("close-console", IconName::X, t("Закрыть консоль"), cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.logged = false;
                        cx.notify();
                    },
                )),
            );
        let body = match self.record.clone() {
            None => muted(t("Жду ответа"), cx)
                .px(px(12.))
                .py(px(4.))
                .into_any_element(),
            Some(record) if record.lines.is_empty() && record.loads.is_empty() => {
                muted(t("Пусто"), cx)
                    .px(px(12.))
                    .py(px(4.))
                    .into_any_element()
            }
            Some(record) => list(self.records.clone(), move |n, _, cx| {
                let p = palette(cx);
                let row = div()
                    .w_full()
                    .px(px(12.))
                    .py(px(1.))
                    .font_family("JetBrains Mono")
                    .text_size(ui::SMALL);
                if let Some(line) = record.lines.get(n) {
                    let color = match line.level.as_str() {
                        "error" => p.danger,
                        "warning" => p.warning,
                        _ => p.ink,
                    };
                    return row
                        .text_color(color)
                        .child(ui::visible(&line.text))
                        .child(muted(ui::visible(&line.place), cx))
                        .into_any_element();
                }
                let Some(load) = record.loads.get(n - record.lines.len()) else {
                    return row.into_any_element();
                };
                let time = load
                    .time
                    .map(|time| fill("{0} мс", &[&format!("{time:.0}")]));
                row.flex()
                    .gap(px(8.))
                    .when(load.bad(), |this| this.text_color(p.danger))
                    .child(load.outcome())
                    .child(load.method.clone())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(ui::visible(&load.url)),
                    )
                    .children(time.map(|time| muted(time, cx)))
                    .into_any_element()
            })
            .size_full()
            .into_any_element(),
        };
        v_flex()
            .flex_none()
            .h(relative(0.38))
            .w_full()
            .border_t_1()
            .border_color(palette(cx).line)
            .child(bar)
            .child(div().flex_1().min_h_0().w_full().child(body))
    }
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let about = self.about.clone();
        let many = about.as_deref().filter(|about| about.tabs.len() > 1);
        v_flex()
            .size_full()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !matches!(this.pick, Picking::Off) {
                    this.pick = Picking::Off;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &Escape, _, cx| {
                this.pick = Picking::Off;
                cx.notify();
            }))
            .children(many.map(|about| self.pages(about, cx)))
            .child(self.tools(about.as_deref(), cx))
            .children(notes(&self.screen, cx))
            .child(self.stage(about.as_ref(), window, cx))
            .when(self.logged, |this| this.child(self.console(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_page_keeps_its_shape_and_is_not_enlarged() {
        let place = fit(size(px(400.), px(400.)), (800., 400.), 1.);
        assert_eq!(
            place,
            Bounds::new(point(px(0.), px(100.)), size(px(400.), px(200.)))
        );
        let small = fit(size(px(400.), px(400.)), (100., 100.), 1.);
        assert_eq!(small.size, size(px(100.), px(100.)));
    }

    #[::core::prelude::v1::test]
    fn only_addresses_of_the_worker_itself_are_opened_here() {
        assert!(local("http://localhost:3000/a").is_some());
        assert!(local("https://[::1]/").is_some());
        assert!(local("https://example.com/").is_none());
        assert!(local("about:blank").is_none());
    }
}
