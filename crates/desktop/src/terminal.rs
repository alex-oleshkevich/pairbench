use crate::api::Api;
use crate::browser::{again, fenced};
use crate::hub::{Hub, Want, when_done};
use crate::theme::palette;
use crate::ui::{self, icon, muted, quiet};
use crate::words::{fill, t};
use alacritty_terminal::event::{Event, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Point as Cell, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use debil_core::tui::Proxy;
use debil_core::tui::keys::{Held, key_bytes, mouse_bytes};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::look::Query;
use pairbench::terminal::{Shown, Term as Say};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Once;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const LEFT: Pixels = px(12.);
const TOP: Pixels = px(8.);
const HISTORY: usize = 5000;
const RECENT: usize = 100;
const FIRST_PAUSE: Duration = Duration::from_millis(250);

/// Keys that a terminal or a remote screen has to get, although the app binds them.
pub fn keep_keys(cx: &mut App) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let shells = ["tab", "shift-tab", "ctrl-k", "ctrl-b", "ctrl-j"];
        let shells = shells.map(|keys| KeyBinding::new(keys, NoAction, Some("Terminal")));
        let screens = ["tab", "shift-tab"];
        let screens = screens.map(|keys| KeyBinding::new(keys, NoAction, Some("Screen")));
        cx.bind_keys(shells.into_iter().chain(screens));
    });
}

#[derive(Clone, Copy, PartialEq)]
struct Grid {
    columns: usize,
    lines: usize,
}

impl Dimensions for Grid {
    fn total_lines(&self) -> usize {
        self.lines
    }

    fn screen_lines(&self) -> usize {
        self.lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

fn blank_term(grid: Grid, proxy: &Proxy) -> Term<Proxy> {
    let config = Config {
        scrolling_history: HISTORY,
        ..Config::default()
    };
    Term::new(config, &grid, proxy.clone())
}

/// A stretch of a line whose characters are all equally wide.
struct Piece {
    line: usize,
    column: usize,
    /// How many cells each character takes.
    cells: usize,
    text: String,
    runs: Vec<TextRun>,
}

/// Characters that take no cell of their own.
fn is_mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{200d}' | '\u{20d0}'..='\u{20ff}' | '\u{fe00}'..='\u{fe0f}')
}

impl Piece {
    /// Whether it is a single character with marks on it.
    fn ends_marked(&self) -> bool {
        self.runs.len() == 1 && self.text.chars().nth(1).is_some_and(is_mark)
    }

    fn paint(
        self,
        origin: Point<Pixels>,
        cell: Size<Pixels>,
        font_size: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) {
        let at = |cells: usize| cell.width * (self.column + cells) as f32;
        let top = origin.y + cell.height * self.line as f32;
        let (mut byte, mut column) = (0, 0);
        for run in &self.runs {
            let end = byte + run.len;
            let letters = self.text[byte..end].chars().filter(|c| !is_mark(*c));
            let count = letters.count() * self.cells;
            if let Some(color) = run.background_color {
                let corner = point(origin.x + at(column), top);
                let area = size(at(column + count) - at(column), cell.height);
                window.paint_quad(gpui_kit::fill(Bounds::new(corner, area), color));
            }
            (byte, column) = (end, column + count);
        }
        let empty = self.text.chars().all(|c| c == ' ');
        if empty && self.runs.iter().all(|r| r.underline.is_none()) {
            return;
        }
        let mut runs = self.runs;
        for run in &mut runs {
            run.background_color = None;
        }
        let width = cell.width * self.cells as f32;
        let corner = point(origin.x + cell.width * self.column as f32, top);
        let system = window.text_system().clone();
        let line = system.shape_line(self.text.into(), font_size, &runs, Some(width));
        if let Err(error) = line.paint(corner, cell.height, TextAlign::Left, None, window, cx) {
            log::debug!("terminal line: {error:#}");
        }
    }
}

/// The first 16 colours are those of xterm, which the web client has.
const ANSI: [u32; 16] = [
    0x2e3436, 0xcc0000, 0x4e9a06, 0xc4a000, 0x3465a4, 0x75507b, 0x06989a, 0xd3d7cf, 0x555753,
    0xef2929, 0x8ae234, 0xfce94f, 0x729fcf, 0xad7fa8, 0x34e2e2, 0xeeeeec,
];

fn indexed(index: u8) -> Hsla {
    let from = |r: u8, g: u8, b: u8| Hsla::from(rgb(u32::from_be_bytes([0, r, g, b])));
    match index {
        0..16 => rgb(ANSI[index as usize]).into(),
        16..232 => {
            let level = |n: u8| if n == 0 { 0 } else { 55 + n * 40 };
            let n = index - 16;
            from(level(n / 36), level(n / 6 % 6), level(n % 6))
        }
        _ => {
            let level = 8 + (index - 232) * 10;
            from(level, level, level)
        }
    }
}

/// `None` is the terminal's own foreground or background.
fn color(color: Color) -> Option<Hsla> {
    match color {
        Color::Named(NamedColor::Foreground | NamedColor::Background | NamedColor::Cursor) => None,
        Color::Named(NamedColor::BrightForeground | NamedColor::DimForeground) => None,
        Color::Named(name) => {
            let index = name as usize;
            // The dim variants follow the special colours, in the order of the first eight.
            Some(if index < 16 {
                indexed(index as u8)
            } else {
                indexed((index - NamedColor::DimBlack as usize) as u8).opacity(0.7)
            })
        }
        Color::Spec(c) => Some(rgb(u32::from_be_bytes([0, c.r, c.g, c.b])).into()),
        Color::Indexed(index) => Some(indexed(index)),
    }
}

/// What a program learns when it asks for a colour.
fn told_color(index: usize, ground: Hsla, ink: Hsla) -> Rgb {
    let shown = match u8::try_from(index) {
        Ok(index) => indexed(index),
        Err(_) if index == NamedColor::Background as usize => ground,
        Err(_) => ink,
    };
    let c = Rgba::from(shown);
    let part = |value: f32| (value * 255.).round() as u8;
    Rgb {
        r: part(c.r),
        g: part(c.g),
        b: part(c.b),
    }
}

/// An escape in the text could end the paste, and the rest would run as typed.
fn pasted(text: &str, bracketed: bool) -> String {
    let hidden = |c: &char| matches!(c, '\0'..='\x08' | '\x0b' | '\x0c' | '\x0e'..='\x1f' | '\x7f'..='\u{9f}');
    let text: String = text.chars().filter(|c| !hidden(c)).collect();
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        format!("\x1b[200~{text}\x1b[201~")
    } else {
        text
    }
}

fn button_code(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    }
}

/// Ligatures would join characters that belong to cells of their own.
fn mono() -> Font {
    let mut mono = font("JetBrains Mono");
    mono.features = FontFeatures::disable_ligatures();
    mono
}

#[derive(Deserialize)]
struct Live {
    id: String,
    command: Option<String>,
}

/// The terminal has to be started once more.
struct Again;

struct TerminalView {
    api: Api,
    worker: String,
    session: String,
    id: String,
    command: Option<String>,
    term: Term<Proxy>,
    proxy: Proxy,
    events: UnboundedReceiver<Event>,
    parser: Processor,
    grid: Grid,
    cell: Size<Pixels>,
    origin: Point<Pixels>,
    say: Option<UnboundedSender<Say>>,
    link: Option<Task<()>>,
    /// The worker has answered over this link.
    open: bool,
    ended: Option<Option<SharedString>>,
    lost: bool,
    /// The worker has had it once, so it must not be started by opening it again.
    shown: bool,
    pause: Duration,
    sizing: Option<Task<()>>,
    syncing: Option<Task<()>>,
    focus: FocusHandle,
    /// Takes the focus when it is drawn next.
    grab: bool,
    marked: String,
    selecting: bool,
    /// The program was told about a button that is still down.
    held_down: bool,
    reported: Option<Cell>,
    /// Part of a line the wheel has moved but the grid has not.
    scrolled: Pixels,
}

impl EventEmitter<Again> for TerminalView {}

impl TerminalView {
    fn new(
        api: Api,
        worker: String,
        session: String,
        id: String,
        command: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (sender, events) = unbounded_channel();
        let proxy = Proxy(sender);
        let grid = Grid {
            columns: 80,
            lines: 24,
        };
        let mut this = Self {
            api,
            worker,
            session,
            id,
            command,
            term: blank_term(grid, &proxy),
            proxy,
            events,
            parser: Processor::new(),
            grid,
            cell: size(px(7.), px(16.)),
            origin: Point::default(),
            say: None,
            link: None,
            open: false,
            ended: None,
            lost: false,
            shown: false,
            pause: FIRST_PAUSE,
            sizing: None,
            syncing: None,
            focus: cx.focus_handle(),
            grab: false,
            marked: String::new(),
            selecting: false,
            held_down: false,
            reported: None,
            scrolled: px(0.),
        };
        this.connect(cx);
        this
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let (say, mut shown) = self.api.stream(&self.worker);
        let _ = say.send(Say::Open {
            session: self.session.clone(),
            id: self.id.clone(),
            command: self.command.clone(),
            columns: self.grid.columns as u64,
            rows: self.grid.lines as u64,
        });
        (self.say, self.open) = (Some(say), false);
        let id = self.id.clone();
        self.link = Some(cx.spawn(async move |this, cx| {
            while let Some(first) = shown.recv().await {
                let mut batch = vec![first];
                while let Ok(next) = shown.try_recv() {
                    batch.push(next);
                }
                let heard = this.update(cx, |this, cx| {
                    batch.into_iter().for_each(|said| this.hear(said, cx));
                });
                if heard.is_err() {
                    return;
                }
            }
            let Ok(Some(mut pause)) = this.update(cx, |this, cx| this.broken(cx)) else {
                return;
            };
            // Opening a command that has ended would run it once more.
            loop {
                cx.background_executor().timer(pause).await;
                let asked = this.update(cx, |this, _| {
                    this.shown.then(|| {
                        let query = Query::Terminals(this.session.clone());
                        this.api.worker::<Vec<Live>>(&this.worker, query)
                    })
                });
                let Ok(asked) = asked else { return };
                let Some(asked) = asked else { break };
                match asked.await {
                    Ok(live) if live.iter().any(|terminal| terminal.id == id) => break,
                    Ok(_) => {
                        let _ = this.update(cx, |this, cx| this.finish(None, cx));
                        return;
                    }
                    Err(_) => match this.update(cx, |this, cx| this.broken(cx)) {
                        Ok(Some(next)) => pause = next,
                        _ => return,
                    },
                }
            }
            let _ = this.update(cx, |this, cx| this.connect(cx));
        }));
    }

    /// How long to wait before the next try, unless there is nothing to try.
    fn broken(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        if self.ended.is_some() {
            return None;
        }
        (self.say, self.open, self.lost) = (None, false, true);
        let pause = self.pause;
        self.pause = (pause * 2).min(Duration::from_secs(10));
        cx.notify();
        Some(pause)
    }

    fn hear(&mut self, said: Shown, cx: &mut Context<Self>) {
        if self.ended.is_some() {
            return;
        }
        (self.open, self.lost, self.pause) = (true, false, FIRST_PAUSE);
        match said {
            Shown::Again(data) => {
                self.shown = true;
                self.output(&data, true, cx);
                self.size_soon(cx);
            }
            Shown::More(data) => self.output(&data, false, cx),
            Shown::Ended(why) => self.finish(why.map(|why| crate::ui::said(&why).into()), cx),
            Shown::View(_) => {}
        }
        cx.notify();
    }

    fn finish(&mut self, why: Option<SharedString>, cx: &mut Context<Self>) {
        self.parser.advance(&mut self.term, b"\x1b[?25l");
        (self.ended, self.say, self.lost) = (Some(why), None, false);
        cx.notify();
    }

    /// `replay` is what was there before, whose questions must not be answered again.
    fn output(&mut self, data: &str, replay: bool, cx: &mut Context<Self>) {
        let Ok(bytes) = STANDARD.decode(data) else {
            return;
        };
        if replay {
            self.term = blank_term(self.grid, &self.proxy);
            self.parser = Processor::new();
        }
        self.parser.advance(&mut self.term, &bytes);
        while let Ok(event) = self.events.try_recv() {
            if !replay {
                self.answer(event, cx);
            }
        }
        // A program that never ends its synchronized update must not freeze the screen.
        self.syncing = self.parser.sync_timeout().sync_timeout().map(|_| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.parser.stop_sync(&mut this.term);
                    cx.notify();
                });
            })
        });
        self.send(Say::Taken(bytes.len()));
    }

    fn answer(&mut self, event: Event, cx: &App) {
        let p = palette(cx);
        match event {
            Event::PtyWrite(text) => self.input(text.as_bytes()),
            Event::ColorRequest(index, answer) => {
                let set = self.term.colors()[index];
                let color = set.unwrap_or_else(|| told_color(index, p.terminal, p.terminal_ink));
                self.input(answer(color).as_bytes());
            }
            Event::TextAreaSizeRequest(answer) => {
                let size = WindowSize {
                    num_lines: self.grid.lines as u16,
                    num_cols: self.grid.columns as u16,
                    cell_width: f32::from(self.cell.width) as u16,
                    cell_height: f32::from(self.cell.height) as u16,
                };
                self.input(answer(size).as_bytes());
            }
            // Letting programs use the clipboard would hand them whatever was copied last.
            _ => {}
        }
    }

    fn send(&self, what: Say) {
        if let Some(say) = &self.say {
            let _ = say.send(what);
        }
    }

    fn input(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.send(Say::Input(STANDARD.encode(bytes)));
        }
    }

    /// Input from the person: jumps back to the prompt and drops the selection.
    fn typed(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.term.scroll_display(Scroll::Bottom);
        self.term.selection = None;
        self.input(bytes);
        cx.notify();
    }

    fn put(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = pasted(text, self.term.mode().contains(TermMode::BRACKETED_PASTE));
        self.typed(text.as_bytes(), cx);
    }

    /// False if the worker cannot be told now.
    fn close(&self) -> bool {
        if self.ended.is_some() {
            return true;
        }
        if !self.open {
            return false;
        }
        self.send(Say::Close);
        true
    }

    /// The selection, or else the end of what the terminal shows and showed.
    fn text(&self) -> String {
        if let Some(chosen) = self.term.selection_to_string()
            && !chosen.trim().is_empty()
        {
            return chosen;
        }
        let start = Cell::new(self.term.topmost_line(), Column(0));
        let end = Cell::new(self.term.bottommost_line(), self.term.last_column());
        let all = self.term.bounds_to_string(start, end);
        let lines = all.lines().rev().map(str::trim_end);
        let mut lines: Vec<&str> = lines.filter(|line| !line.is_empty()).take(RECENT).collect();
        lines.reverse();
        lines.join("\n")
    }

    fn size_soon(&mut self, cx: &mut Context<Self>) {
        if self.sizing.is_some() {
            return;
        }
        self.sizing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let _ = this.update(cx, |this, _| {
                this.sizing = None;
                this.send(Say::Size {
                    columns: this.grid.columns as u64,
                    rows: this.grid.lines as u64,
                });
            });
        }));
    }

    fn fit(
        &mut self,
        bounds: Bounds<Pixels>,
        cell: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.origin = bounds.origin + point(LEFT, TOP);
        let columns = ((bounds.size.width - LEFT - px(4.)) / cell.width).floor();
        let lines = ((bounds.size.height - TOP - px(4.)) / cell.height).floor();
        let grid = Grid {
            columns: (columns.max(0.) as usize).clamp(2, 400),
            lines: (lines.max(0.) as usize).clamp(1, 200),
        };
        let resized = grid != self.grid;
        if resized || cell != self.cell {
            (self.grid, self.cell) = (grid, cell);
            if resized {
                self.term.resize(grid);
                self.size_soon(cx);
            }
            again(window, cx);
        }
    }

    fn cell_at(&self, position: Point<Pixels>) -> (Cell, Side) {
        let x = ((position.x - self.origin.x) / self.cell.width).max(0.);
        let y = ((position.y - self.origin.y) / self.cell.height).max(0.) as usize;
        let cell = Cell::new(
            y.min(self.grid.lines - 1),
            Column((x as usize).min(self.grid.columns - 1)),
        );
        let side = if x.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        (
            viewport_to_point(self.term.grid().display_offset(), cell),
            side,
        )
    }

    /// Whether the program wants the mouse. Shift keeps it for selecting.
    fn follows_mouse(&self, modifiers: Modifiers) -> bool {
        !modifiers.shift && self.term.mode().intersects(TermMode::MOUSE_MODE)
    }

    /// Tells the program about a button or the wheel.
    fn report(&self, button: u8, down: bool, position: Point<Pixels>, modifiers: Modifiers) {
        let (cell, _) = self.cell_at(position);
        let offset = self.term.grid().display_offset() as i32;
        let (x, y) = (cell.column.0, (cell.line.0 + offset).max(0) as usize);
        let keys = 8 * u8::from(modifiers.alt) + 16 * u8::from(modifiers.control);
        let sgr = self.term.mode().contains(TermMode::SGR_MOUSE);
        self.input(&mouse_bytes(button + keys, down, x, y, sgr));
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        if self.follows_mouse(event.modifiers) {
            if let Some(button) = button_code(event.button) {
                self.report(button, true, event.position, event.modifiers);
                self.held_down = true;
            }
            return cx.stop_propagation();
        }
        if event.button != MouseButton::Left {
            return;
        }
        let (cell, side) = self.cell_at(event.position);
        let kind = match event.click_count {
            1 if event.modifiers.alt => SelectionType::Block,
            1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        self.selecting = true;
        self.term.selection = Some(Selection::new(kind, cell, side));
        cx.notify();
    }

    fn release(&mut self, event: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.reported = None;
        let told = std::mem::take(&mut self.held_down);
        if !std::mem::take(&mut self.selecting)
            && told
            && self.follows_mouse(event.modifiers)
            && let Some(button) = button_code(event.button)
        {
            self.report(button, false, event.position, event.modifiers);
        }
    }

    fn drag(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (cell, side) = self.cell_at(event.position);
        if self.selecting && event.pressed_button == Some(MouseButton::Left) {
            if let Some(selection) = &mut self.term.selection {
                selection.update(cell, side);
            }
            return cx.notify();
        }
        self.selecting = false;
        let mode = *self.term.mode();
        let held = event.pressed_button.and_then(button_code);
        let wanted = mode.contains(TermMode::MOUSE_MOTION)
            || (held.is_some() && mode.contains(TermMode::MOUSE_DRAG));
        if wanted && !event.modifiers.shift && self.reported != Some(cell) {
            self.reported = Some(cell);
            // 3 stands for no button, 32 for a movement.
            self.report(
                held.unwrap_or(3) + 32,
                true,
                event.position,
                event.modifiers,
            );
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.scrolled += event.delta.pixel_delta(self.cell.height).y;
        let lines = (self.scrolled / self.cell.height).trunc();
        self.scrolled -= self.cell.height * lines;
        if lines == 0. {
            return;
        }
        let mode = *self.term.mode();
        let count = lines.abs() as usize;
        if mode.intersects(TermMode::MOUSE_MODE) && !event.modifiers.shift {
            let button = if lines > 0. { 64 } else { 65 };
            for _ in 0..count {
                self.report(button, true, event.position, event.modifiers);
            }
        } else if mode.contains(TermMode::ALT_SCREEN) {
            // Pagers and editors have no scrollback here; they expect arrow keys.
            let key = match (lines > 0., mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => "\x1bOA",
                (true, false) => "\x1b[A",
                (false, true) => "\x1bOB",
                (false, false) => "\x1b[B",
            };
            if mode.contains(TermMode::ALTERNATE_SCROLL) {
                self.input(key.repeat(count).as_bytes());
            }
        } else {
            self.term.scroll_display(Scroll::Delta(lines as i32));
        }
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let m = stroke.modifiers;
        if m.platform || (m.control && m.shift) {
            match stroke.key.as_str() {
                "c" => {
                    if let Some(text) = self.term.selection_to_string().filter(|t| !t.is_empty()) {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                    return cx.stop_propagation();
                }
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        self.put(&text, cx);
                    }
                    return cx.stop_propagation();
                }
                _ => {}
            }
        }
        // Plain characters come as text, also those an input method makes of several keys.
        let printed = |text: &String| !text.contains(char::is_control);
        if m.is_subset_of(&Modifiers::shift()) && stroke.key_char.as_ref().is_some_and(printed) {
            return;
        }
        let held = Held {
            shift: m.shift,
            alt: m.alt,
            control: m.control,
        };
        let app_cursor = self.term.mode().contains(TermMode::APP_CURSOR);
        let bytes = key_bytes(&stroke.key, stroke.key_char.as_deref(), held, app_cursor);
        if let Some(bytes) = bytes.filter(|_| !m.platform) {
            self.typed(&bytes, cx);
            cx.stop_propagation();
        }
    }

    fn pieces(&self, focused: bool, ground: Hsla, ink: Hsla) -> Vec<Piece> {
        let base = mono();
        let selection_color: Hsla = rgba(0x6cc7ba55).into();
        let content = self.term.renderable_content();
        let mut pieces: Vec<Piece> = Vec::new();
        let cursor = content.cursor;
        let set = content.colors;
        for cell in content.display_iter {
            let line = cell.point.line.0 + content.display_offset as i32;
            let Some(line) = usize::try_from(line).ok().filter(|l| *l < self.grid.lines) else {
                continue;
            };
            let spacers = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
            if cell.flags.intersects(spacers) {
                continue;
            }
            let own = |c: Color| {
                let changed = match c {
                    Color::Named(name) => set[name],
                    Color::Indexed(index) => set[index as usize],
                    Color::Spec(_) => None,
                };
                let changed = changed.map(|c| rgb(u32::from_be_bytes([0, c.r, c.g, c.b])).into());
                changed.or_else(|| color(c))
            };
            let (mut fg, mut bg) = (own(cell.fg), own(cell.bg));
            if cell.flags.contains(Flags::INVERSE) {
                (fg, bg) = (Some(bg.unwrap_or(ground)), Some(fg.unwrap_or(ink)));
            }
            if content.selection.is_some_and(|s| s.contains(cell.point)) {
                bg = Some(selection_color);
            }
            if cell.point == cursor.point && cursor.shape != CursorShape::Hidden {
                if focused {
                    (fg, bg) = (Some(ground), Some(ink));
                } else {
                    bg = Some(ink.opacity(0.3));
                }
            }
            let mut color = fg.unwrap_or(ink);
            if cell.flags.contains(Flags::DIM) {
                color.a *= 0.6;
            }
            let mut font = base.clone();
            if cell.flags.contains(Flags::BOLD) {
                font.weight = FontWeight::BOLD;
            }
            if cell.flags.contains(Flags::ITALIC) {
                font.style = FontStyle::Italic;
            }
            let underlined = cell.flags.intersects(Flags::ALL_UNDERLINES);
            let struck = cell.flags.contains(Flags::STRIKEOUT);
            let hidden = cell.flags.contains(Flags::HIDDEN) || cell.c.is_control();
            let mut text = String::from(if hidden { ' ' } else { cell.c });
            text.extend(cell.zerowidth().into_iter().flatten());
            let run = TextRun {
                len: text.len(),
                font,
                color,
                background_color: bg,
                underline: underlined.then_some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color),
                    wavy: false,
                }),
                strikethrough: struck.then_some(StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(color),
                }),
            };
            let cells = if cell.flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
            // Marks that sit on another character would shift what comes after them.
            let marked = cell.zerowidth().is_some_and(|z| !z.is_empty());
            let last = pieces.last_mut().filter(|p| {
                p.line == line && p.cells == cells && cells == 1 && !marked && !p.ends_marked()
            });
            match last {
                Some(piece) => {
                    piece.text.push_str(&text);
                    let same = |a: &TextRun| {
                        a.font == run.font
                            && a.color == run.color
                            && a.background_color == run.background_color
                            && a.underline == run.underline
                            && a.strikethrough == run.strikethrough
                    };
                    match piece.runs.last_mut().filter(|a| same(a)) {
                        Some(last) => last.len += run.len,
                        None => piece.runs.push(run),
                    }
                }
                None => pieces.push(Piece {
                    line,
                    column: cell.point.column.0,
                    cells,
                    text,
                    runs: vec![run],
                }),
            }
        }
        pieces
    }
}

impl EntityInputHandler for TerminalView {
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
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        cx.notify();
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.put(&text, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked.clear();
        self.typed(text.as_bytes(), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = text.replace('\n', " ");
        cx.notify();
    }

    /// Where the list of an input method opens.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let at = self.term.grid().cursor.point;
        let line = (at.line.0 + self.term.grid().display_offset() as i32).max(0);
        let place = point(
            self.cell.width * at.column.0 as f32,
            self.cell.height * line as f32,
        );
        Some(Bounds::new(self.origin + place, self.cell))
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

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.grab) {
            self.focus.focus(window, cx);
        }
        let p = palette(cx);
        let font_size = px(12.);
        let height = px(16.);
        let pieces = self.pieces(self.focus.is_focused(window), p.terminal, p.terminal_ink);
        let marked = (!self.marked.is_empty()).then(|| {
            let run = TextRun {
                len: self.marked.len(),
                font: mono(),
                color: p.terminal_ink,
                background_color: Some(p.terminal),
                underline: Some(UnderlineStyle {
                    thickness: px(1.),
                    ..UnderlineStyle::default()
                }),
                strikethrough: None,
            };
            (SharedString::from(self.marked.clone()), run)
        });
        let cursor = self.term.grid().cursor.point;
        let line = (cursor.line.0 + self.term.grid().display_offset() as i32).max(0);
        let column = cursor.column.0;
        let (input, focus, view) = (cx.entity(), self.focus.clone(), cx.entity());
        let drawing = canvas(
            move |bounds, window, cx| {
                let system = window.text_system();
                let width = system.ch_advance(system.resolve_font(&mono()), font_size);
                let cell = size(width.unwrap_or(px(7.)), height);
                view.update(cx, |this, cx| this.fit(bounds, cell, window, cx));
                cell
            },
            move |bounds, cell, window, cx| {
                let origin = bounds.origin + point(LEFT, TOP);
                for piece in pieces {
                    piece.paint(origin, cell, font_size, window, cx);
                }
                if let Some((text, run)) = marked {
                    let place = point(cell.width * column as f32, cell.height * line as f32);
                    let system = window.text_system().clone();
                    let text = system.shape_line(text, font_size, &[run], None);
                    let (at, height) = (origin + place, cell.height);
                    let _ = text.paint_background(at, height, TextAlign::Left, None, window, cx);
                    let _ = text.paint(at, height, TextAlign::Left, None, window, cx);
                }
                window.handle_input(&focus, ElementInputHandler::new(bounds, input), cx);
            },
        );
        let screen = div()
            .id("terminal")
            .role(Role::Terminal)
            .aria_label(t("Терминал"))
            .key_context("Terminal")
            .track_focus(&self.focus)
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(p.terminal)
            .cursor_text()
            .on_key_down(cx.listener(Self::key))
            .on_any_mouse_down(cx.listener(Self::press))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::release))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Right, cx.listener(Self::release))
            .on_mouse_move(cx.listener(Self::drag))
            .on_scroll(cx.listener(Self::scroll))
            .child(drawing.absolute().size_full());
        let foot = || {
            h_flex()
                .flex_none()
                .w_full()
                .px(px(10.))
                .py(px(5.))
                .gap(px(8.))
                .border_t_1()
                .border_color(p.line)
        };
        let foot = match &self.ended {
            Some(why) => Some(
                foot()
                    .child(muted(t("Завершено"), cx))
                    .child(
                        ui::problem(why.clone().unwrap_or_default(), cx)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        ui::plain("again", t("Запустить снова"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Again))),
                    ),
            ),
            None => self
                .lost
                .then(|| foot().child(muted(t("Нет связи, подключаюсь"), cx))),
        };
        v_flex().size_full().child(screen).children(foot)
    }
}

#[derive(Deserialize)]
struct Project {
    trusted: bool,
    about: Commands,
}

#[derive(Deserialize)]
struct Commands {
    buttons: BTreeMap<String, String>,
}

/// The names and the order of the tabs of sessions that were looked at.
#[derive(Default)]
struct Seen(HashMap<String, (Vec<(String, String)>, String)>);

impl Global for Seen {}

struct Tab {
    id: String,
    name: String,
    command: Option<String>,
    view: Entity<TerminalView>,
    _again: Subscription,
}

pub struct Terminals {
    session: String,
    hub: Entity<Hub>,
    worker: String,
    dir: PathBuf,
    tabs: Vec<Tab>,
    active: String,
    loaded: bool,
    failed: Option<SharedString>,
    project: Option<Project>,
    refused: Option<SharedString>,
    /// A command of an untrusted project that waits for the person: name and command.
    asked: Option<(String, String)>,
    trusting: bool,
    /// Holds the focus until there is a terminal to give it to.
    focus: FocusHandle,
    /// A command that came before the project was known.
    _release: Subscription,
}

impl Terminals {
    pub fn new(session: String, hub: Entity<Hub>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        keep_keys(cx);
        let row = hub.read(cx).rows.get(&session);
        let (worker, dir) = row
            .map(|row| (row.worker.clone(), row.project.clone()))
            .unwrap_or_default();
        let _release = cx.on_release(|this, cx| {
            if this.loaded {
                let tabs = this.tabs.iter().map(|t| (t.id.clone(), t.name.clone()));
                let kept = (tabs.collect(), this.active.clone());
                cx.default_global::<Seen>()
                    .0
                    .insert(this.session.clone(), kept);
            }
        });
        let mut this = Self {
            session,
            hub,
            worker,
            dir,
            tabs: Vec::new(),
            active: String::new(),
            loaded: false,
            failed: None,
            project: None,
            refused: None,
            asked: None,
            trusting: false,
            focus: cx.focus_handle(),
            _release,
        };
        this.load(cx);
        this
    }

    pub fn typing(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn api(&self, cx: &App) -> Api {
        self.hub.read(cx).api.clone()
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        (self.loaded, self.failed, self.refused) = (false, None, None);
        (self.project, self.asked) = (None, None);
        self.tabs.clear();
        let api = self.api(cx);
        let terminals =
            api.worker::<Vec<Live>>(&self.worker, Query::Terminals(self.session.clone()));
        when_done(terminals, cx, |this, live, cx| match live {
            Ok(live) => this.restore(live, cx),
            Err(error) => this.failed = Some(format!("{error:#}").into()),
        });
        let project = api.worker::<Project>(&self.worker, Query::Project(self.dir.clone()));
        when_done(project, cx, |this, project, _| match project {
            Ok(project) => this.project = Some(project),
            Err(error) => this.refused = Some(format!("{error:#}").into()),
        });
    }

    fn restore(&mut self, mut live: Vec<Live>, cx: &mut Context<Self>) {
        let before = cx
            .try_global::<Seen>()
            .and_then(|seen| seen.0.get(&self.session));
        let (names, active) = before.cloned().unwrap_or_default();
        let place = |id: &str| names.iter().position(|(known, _)| known == id);
        live.sort_by_key(|terminal| place(&terminal.id));
        for terminal in live {
            let name = place(&terminal.id).map(|at| names[at].1.clone());
            let name = name.or_else(|| terminal.command.clone());
            let name = name.unwrap_or_else(|| self.shell_name());
            self.add(terminal.id, name, terminal.command, cx);
        }
        self.loaded = true;
        if self.tabs.is_empty() {
            let id = uuid::Uuid::new_v4().to_string();
            self.add(id, self.shell_name(), None, cx);
        }
        let known = self.tabs.iter().find(|tab| tab.id == active);
        let first = known.or_else(|| self.tabs.first());
        self.active = first.map(|tab| tab.id.clone()).unwrap_or_default();
    }

    fn shell_name(&self) -> String {
        let mut n = 1;
        loop {
            let name = fill("Терминал {0}", &[&n]);
            if self.tabs.iter().all(|tab| tab.name != name) {
                return name;
            }
            n += 1;
        }
    }

    fn tab(
        &self,
        id: String,
        name: String,
        command: Option<String>,
        cx: &mut Context<Self>,
    ) -> Tab {
        let api = self.api(cx);
        let (worker, session) = (self.worker.clone(), self.session.clone());
        let (own, run) = (id.clone(), command.clone());
        let view = cx.new(|cx| TerminalView::new(api, worker, session, own, run, cx));
        let old = id.clone();
        let _again = cx.subscribe(&view, move |this, _, _: &Again, cx| this.restart(&old, cx));
        Tab {
            id,
            name,
            command,
            view,
            _again,
        }
    }

    fn add(&mut self, id: String, name: String, command: Option<String>, cx: &mut Context<Self>) {
        let tab = self.tab(id, name, command, cx);
        self.tabs.push(tab);
    }

    fn open(&mut self, command: Option<String>, cx: &mut Context<Self>) {
        let id = uuid::Uuid::new_v4().to_string();
        let name = command.clone().unwrap_or_else(|| self.shell_name());
        self.add(id.clone(), name, command, cx);
        self.choose(id, cx);
    }

    fn choose(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) {
            tab.view.update(cx, |view, cx| {
                view.grab = true;
                cx.notify();
            });
        }
        self.active = id;
        cx.notify();
    }

    fn restart(&mut self, old: &str, cx: &mut Context<Self>) {
        let Some(at) = self.tabs.iter().position(|tab| tab.id == old) else {
            return;
        };
        let id = uuid::Uuid::new_v4().to_string();
        let (name, command) = (self.tabs[at].name.clone(), self.tabs[at].command.clone());
        self.tabs[at] = self.tab(id.clone(), name, command, cx);
        self.choose(id, cx);
    }

    fn close(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(at) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        if !self.tabs[at].view.read(cx).close() {
            return;
        }
        self.tabs.remove(at);
        if self.active == id {
            let next = self.tabs.get(at).or_else(|| self.tabs.last());
            self.active = next.map(|tab| tab.id.clone()).unwrap_or_default();
        }
        cx.notify();
    }

    fn start(&mut self, name: String, command: String, cx: &mut Context<Self>) {
        self.refused = None;
        if self.project.as_ref().is_some_and(|project| project.trusted) {
            self.open(Some(command), cx);
        } else {
            self.asked = Some((name, command));
        }
        cx.notify();
    }

    fn trust(&mut self, cx: &mut Context<Self>) {
        let Some(wanted) = self.asked.clone() else {
            return;
        };
        (self.trusting, self.refused) = (true, None);
        let query = Query::Trust(self.dir.clone(), true);
        let trusted = self.api(cx).worker::<()>(&self.worker, query);
        when_done(trusted, cx, move |this, trusted, cx| {
            this.trusting = false;
            match trusted {
                Ok(()) if this.asked.as_ref() == Some(&wanted) => {
                    if let Some(project) = &mut this.project {
                        project.trusted = true;
                    }
                    this.asked = None;
                    this.open(Some(wanted.1.clone()), cx);
                }
                Ok(()) => {}
                Err(error) => this.refused = Some(format!("{error:#}").into()),
            }
        });
        cx.notify();
    }

    fn hand(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == self.active) else {
            return;
        };
        let text = tab.view.read(cx).text();
        if text.is_empty() {
            return;
        }
        let text = format!("{}\n{}", t("Вывод терминала:"), fenced(&text, ""));
        self.hub
            .update(cx, |hub, cx| hub.want(Want::Insert(text), cx));
    }

    fn buttons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let commands = self
            .project
            .iter()
            .flat_map(|project| &project.about.buttons);
        let buttons: Vec<_> = commands
            .enumerate()
            .map(|(n, (name, command))| {
                let (own_name, own) = (name.clone(), command.clone());
                ui::plain(("command", n), name.clone())
                    .when(n == 0, |this| this.icon(IconName::Play))
                    .tooltip(ui::visible(command))
                    .disabled(!self.loaded)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.start(own_name.clone(), own.clone(), cx)
                    }))
            })
            .collect();
        h_flex()
            .flex_none()
            .w_full()
            .min_h(ui::BAR)
            .px(px(10.))
            .py(px(3.))
            .gap(px(6.))
            .border_b_1()
            .border_color(palette(cx).line)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(buttons),
            )
            .child(
                ui::plain("hand", t("Вставить в сообщение"))
                    .tooltip(t("Выделенное или последние 100 строк"))
                    .disabled(self.active.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.hand(cx))),
            )
    }

    fn names(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(n, tab)| {
                let on = tab.id == self.active;
                let (choose, close) = (tab.id.clone(), tab.id.clone());
                let label = fill("Закрыть {0}", &[&tab.name]);
                let full = ui::visible(tab.command.as_deref().unwrap_or(&tab.name));
                h_flex()
                    .flex_none()
                    .rounded(px(4.))
                    .when(on, |this| this.bg(p.hover))
                    .child(
                        ui::reachable(div().id(("terminal-tab", n)), cx)
                            .role(Role::Tab)
                            .aria_selected(on)
                            .aria_label(SharedString::from(tab.name.clone()))
                            .tooltip(ui::tip(full))
                            .cursor_pointer()
                            .max_w(px(180.))
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .pl(px(8.))
                            .pr(px(4.))
                            .text_color(if on { p.ink } else { p.muted })
                            .child(div().truncate().child(ui::visible(&tab.name)))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.choose(choose.clone(), cx)),
                            ),
                    )
                    .child(
                        quiet(("close-terminal", n), cx)
                            .icon(IconName::X)
                            .accessibility_label(label)
                            .tooltip(t("Закрыть"))
                            .on_click(cx.listener(move |this, _, _, cx| this.close(&close, cx))),
                    )
            })
            .collect();
        h_flex()
            .flex_none()
            .w_full()
            .px(px(8.))
            .py(px(2.))
            .gap(px(2.))
            .border_b_1()
            .border_color(p.line)
            .child(
                h_flex()
                    .id("terminals")
                    .role(Role::TabList)
                    .aria_label(t("Терминалы"))
                    .min_w_0()
                    .overflow_x_scroll()
                    .gap(px(2.))
                    .children(tabs),
            )
            .child(
                icon("new-terminal", IconName::Plus, t("Новый терминал"), cx)
                    .disabled(!self.loaded)
                    .on_click(cx.listener(|this, _, _, cx| this.open(None, cx))),
            )
    }

    fn ask(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (name, command) = self.asked.as_ref()?;
        let words = fill(
            "Проект ещё не доверенный. «{0}» выполнит на воркере:",
            &[name],
        );
        Some(
            div().flex_none().w_full().p(px(8.)).child(
                ui::asking(cx)
                    .child(words)
                    .child(
                        div()
                            .id("asked-command")
                            .max_h(px(120.))
                            .overflow_y_scroll()
                            .font_family("JetBrains Mono")
                            .text_size(ui::SMALL)
                            .child(ui::visible(command)),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .flex_wrap()
                            .gap(px(6.))
                            .child(ui::plain("distrust", t("Отмена")).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.asked = None;
                                    cx.notify();
                                },
                            )))
                            .child(
                                ui::solid("trust", t("Доверять и запустить"))
                                    .disabled(self.trusting)
                                    .on_click(cx.listener(|this, _, _, cx| this.trust(cx))),
                            ),
                    ),
            ),
        )
    }
}

impl Render for Terminals {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.tabs.iter().find(|tab| tab.id == self.active);
        let active = active.map(|tab| tab.view.clone());
        if let Some(view) = active.as_ref().filter(|_| self.focus.is_focused(window)) {
            view.read(cx).focus.clone().focus(window, cx);
        }
        let body = if let Some(failed) = self.failed.clone() {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(ui::problem(failed, cx))
                .child(ui::plain("retry", t("Повторить")).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.load(cx);
                        cx.notify();
                    },
                )))
                .into_any_element()
        } else if let Some(view) = active {
            view.into_any_element()
        } else if self.loaded {
            ui::blank(t("Терминалов нет"), cx).into_any_element()
        } else {
            div().into_any_element()
        };
        v_flex()
            .track_focus(&self.focus)
            .size_full()
            .child(self.buttons(cx))
            .child(self.names(cx))
            .children(self.ask(cx))
            .children(
                self.refused
                    .clone()
                    .map(|refused| ui::problem(refused, cx).flex_none().px(px(12.)).py(px(4.))),
            )
            .child(div().flex_1().min_h_0().w_full().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn pasted_text_cannot_leave_the_paste() {
        assert_eq!(
            pasted("a\x1b[201~\nrm\r\n", true),
            "\x1b[200~a[201~\rrm\r\x1b[201~"
        );
        assert_eq!(pasted("a\tb\u{9b}\x03", false), "a\tb");
    }

    #[::core::prelude::v1::test]
    fn colours_of_the_cube_and_the_greys() {
        assert_eq!(indexed(196), Hsla::from(rgb(0xff0000)));
        assert_eq!(indexed(232), Hsla::from(rgb(0x080808)));
    }
}
