use crate::theme::palette;
use crate::words::{fill, is_english, t};
use chrono::{DateTime, Datelike as _, Local};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::wire::{Row, WorkerInfo};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::LazyLock;

pub const BAR: Pixels = px(34.);
pub const STATUS: Pixels = px(26.);
pub const SIDE: Pixels = px(226.);
pub const SMALL: Pixels = px(12.);

/// The main button of a place. There is one at most.
pub fn solid(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).primary().small().label(label)
}

pub fn plain(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).outline().small().label(label)
}

/// Grey text or an icon with a background only under the pointer.
pub fn quiet(id: impl Into<ElementId>, cx: &App) -> Button {
    let p = palette(cx);
    let look = ButtonCustomVariant::new(cx)
        .color(transparent_black())
        .foreground(p.muted)
        .hover(p.hover)
        .hover_foreground(p.ink)
        .active(p.line);
    Button::new(id).small().compact().custom(look)
}

/// `name` is read aloud and shown under the pointer.
pub fn icon(id: impl Into<ElementId>, icon: IconName, name: &'static str, cx: &App) -> Button {
    quiet(id, cx)
        .icon(icon)
        .accessibility_label(name)
        .tooltip(name)
}

pub fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(SMALL)
        .text_color(palette(cx).muted)
        .child(text.into())
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

pub fn title(text: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

pub fn problem(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_color(palette(cx).danger).child(text.into())
}

/// Rows with lines between them inside a border.
pub fn card(cx: &App) -> Div {
    let p = palette(cx);
    v_flex()
        .w_full()
        .border_1()
        .border_color(p.line)
        .rounded(px(7.))
        .bg(p.surface)
}

/// Something that waits for the person.
pub fn asking(cx: &App) -> Div {
    let p = palette(cx);
    v_flex()
        .w_full()
        .gap(px(8.))
        .px(px(12.))
        .py(px(11.))
        .border_1()
        .border_color(p.warning)
        .rounded(px(7.))
        .bg(p.warning_soft)
}

/// The words in the middle of a place with nothing in it.
pub fn blank(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .text_center()
        .text_color(palette(cx).muted)
        .child(div().min_w_0().child(text.into()))
}

/// A bar above a list or a page.
pub fn bar(cx: &App) -> Div {
    h_flex()
        .h(BAR)
        .flex_none()
        .w_full()
        .px(px(10.))
        .gap(px(6.))
        .border_b_1()
        .border_color(palette(cx).line)
}

/// One of a few choices next to each other.
pub fn choice(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    cx: &App,
) -> Button {
    let p = palette(cx);
    quiet(id, cx)
        .label(label)
        .selected(on)
        .when(on, |this| this.bg(p.chosen).text_color(p.ink))
}

pub fn row(id: impl Into<ElementId>, on: bool, cx: &App) -> Stateful<Div> {
    let p = palette(cx);
    h_flex()
        .id(id)
        .min_h(px(26.))
        .px(px(8.))
        .gap(px(7.))
        .rounded(px(4.))
        .cursor_pointer()
        .when(on, |this| this.bg(p.chosen))
        .when(!on, |this| this.hover(|style| style.bg(p.hover)))
}

/// Tab goes to it and Enter presses it.
pub fn reachable(row: Stateful<Div>, cx: &App) -> Stateful<Div> {
    let accent = palette(cx).accent;
    row.tab_index(0)
        .border_1()
        .border_color(transparent_black())
        .focus_visible(|style| style.border_color(accent))
}

pub fn symbol(icon: IconName, cx: &App) -> Icon {
    Icon::new(icon).size(px(14.)).text_color(palette(cx).muted)
}

pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

/// Shows characters that could hide a part of a command.
pub fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let hidden = matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{00ad}');
        if hidden || (c.is_control() && c != '\n' && c != '\t') {
            out.push_str(&format!("⟨U+{:04X}⟩", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

pub fn is_web_link(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// What an agent or another person wrote. It can repeat anything, so pictures are not loaded
/// and only links to the web open.
pub fn document(id: impl Into<ElementId>, text: impl Into<SharedString>) -> TextView {
    view(id, tags_shown(&text.into(), true))
}

fn view(id: impl Into<ElementId>, text: String) -> TextView {
    let mut table = StyleRefinement::default();
    table.overflow.x = Some(Overflow::Scroll);
    TextView::markdown(id, text)
        .style(TextViewStyle::default().table(table))
        .selectable(true)
        .image_source(|_| ImageSource::from("icons/image-off.svg"))
        .on_link_click(|url, click, _, cx| {
            if is_web_link(url) && !click.is_right_click() {
                cx.open_url(url);
            }
        })
        .link_tooltip(|url, window, cx| Tooltip::new(visible(url)).build(window, cx))
        .code_block_actions(|block, _, cx| {
            let copy = Clipboard::new("copy")
                .value(block.code())
                .tooltip(t("Копировать"))
                .accessibility_label(t("Копировать"));
            h_flex()
                .gap(px(6.))
                .children(block.lang().map(|lang| muted(lang, cx)))
                .child(
                    div()
                        .invisible()
                        .group_hover("code", |style| style.visible())
                        .child(copy),
                )
        })
}

/// The same for a chat, where a new line is meant as one.
pub fn markdown(id: impl Into<ElementId>, text: &str) -> TextView {
    view(id, hard_breaks(&tags_shown(text, false)))
}

pub fn comment(id: impl Into<ElementId>, text: &str) -> TextView {
    view(id, hard_breaks(&tags_shown(text, true)))
}

const TAGS: &str = " a abbr b blockquote br center code dd del details div dl dt em h1 h2 h3 h4 h5 h6 \
hr i img ins kbd li mark ol p picture pre s samp small source span strong sub summary sup table \
tbody td tfoot th thead tr u ul var ";

fn tags_shown(text: &str, html: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    let (mut indented, mut blank) = (false, true);
    for line in text.split_inclusive('\n') {
        let start = line.trim_start();
        let marker = ["```", "~~~"].into_iter().find(|m| start.starts_with(m));
        match (fence, marker) {
            (None, Some(marker)) => fence = Some(marker),
            (Some(open), Some(marker)) if open == marker => fence = None,
            _ => {}
        }
        indented = (line.starts_with("    ") || line.starts_with('\t')) && (blank || indented);
        blank = start.is_empty();
        if fence.is_some() || marker.is_some() || indented {
            out.push_str(line);
            continue;
        }
        let mut rest = line;
        while let Some(at) = rest.find(['`', '<']) {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            if rest.starts_with('`') {
                let run = rest.len() - rest.trim_start_matches('`').len();
                let end = closing(&rest[run..], run).map_or(run, |end| run + end);
                out.push_str(&rest[..end]);
                rest = &rest[end..];
                continue;
            }
            rest = &rest[1..];
            let tag = rest.starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c));
            let kept = rest.starts_with("http://")
                || rest.starts_with("https://")
                || html && (rest.starts_with("!--") || known(rest));
            if tag && !kept {
                out.push('\\');
            }
            out.push('<');
        }
        out.push_str(rest);
    }
    out
}

fn closing(text: &str, run: usize) -> Option<usize> {
    let mut at = 0;
    while let Some(found) = text[at..].find('`') {
        let start = at + found;
        let length = text.len() - start - text[start..].trim_start_matches('`').len();
        at = start + length;
        if length == run {
            return Some(at);
        }
    }
    None
}

fn known(tag: &str) -> bool {
    let name = tag.trim_start_matches('/');
    let end = name.find(|c: char| !c.is_ascii_alphanumeric());
    let name = name[..end.unwrap_or(name.len())].to_ascii_lowercase();
    TAGS.contains(&format!(" {name} "))
}

// The kit parses only the last block again while the result grows at its end.
fn hard_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut fence: Option<&str> = None;
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        out.push_str(line);
        let start = line.trim_start();
        let marker = ["```", "~~~"].into_iter().find(|m| start.starts_with(m));
        match (fence, marker) {
            (None, Some(marker)) => fence = Some(marker),
            (Some(open), Some(marker)) if open == marker => fence = None,
            (None, None) if !start.is_empty() && lines.peek().is_some() => out.push_str("  "),
            _ => {}
        }
        if lines.peek().is_some() {
            out.push('\n');
        }
    }
    out
}

pub fn named(text: &str, rows: &BTreeMap<String, Row>) -> String {
    let mut parts = text.split("@session:");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let end = part.find(|c: char| !c.is_ascii_alphanumeric() && !"-_".contains(c));
        let (id, rest) = part.split_at(end.unwrap_or(part.len()));
        match rows.get(id).filter(|row| !row.title.is_empty()) {
            Some(row) => out.extend(["@", &said_title(&row.title)]),
            None => out.extend(["@session:", id]),
        }
        out.push_str(rest);
    }
    out
}

pub fn folder_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

pub fn project_name<'a>(
    dir: &Path,
    worker: &str,
    workers: impl IntoIterator<Item = &'a WorkerInfo>,
) -> String {
    let name = folder_name(dir);
    let twin = workers
        .into_iter()
        .any(|own| own.name != worker && own.projects.iter().any(|dir| folder_name(dir) == name));
    match twin {
        true => format!("{name} · {worker}"),
        false => name,
    }
}

pub fn local_only(url: &str) -> Option<u16> {
    let url = reqwest::Url::parse(url).ok()?;
    let local = matches!(url.host_str()?, "127.0.0.1" | "localhost" | "[::1]");
    url.port_or_known_default().filter(|_| local)
}

pub fn session_name(row: &pairbench::wire::Row) -> String {
    match row.title.as_str() {
        "" => t("Новая сессия").into(),
        title => said_title(title),
    }
}

pub use crate::words::many;

fn month(at: u32) -> &'static str {
    [
        t("янв."),
        t("февр."),
        t("мар."),
        t("апр."),
        t("мая"),
        t("июн."),
        t("июл."),
        t("авг."),
        t("сент."),
        t("окт."),
        t("нояб."),
        t("дек."),
    ][at as usize]
}

fn weekday(time: DateTime<Local>) -> &'static str {
    let days = [
        t("пн"),
        t("вт"),
        t("ср"),
        t("чт"),
        t("пт"),
        t("сб"),
        t("вс"),
    ];
    days[time.weekday().num_days_from_monday() as usize]
}

fn local(second: u64) -> DateTime<Local> {
    let time = DateTime::from_timestamp(second as i64, 0).unwrap_or_default();
    time.with_timezone(&Local)
}

/// How long ago a second of Unix time was.
pub fn ago(second: u64) -> String {
    match debil_core::store::now().saturating_sub(second) {
        0..60 => t("сейчас").into(),
        s @ 60..3600 => fill("{0} мин", &[&(s / 60)]),
        s @ 3600..86_400 => fill("{0} ч", &[&(s / 3600)]),
        86_400..172_800 => t("вчера").into(),
        172_800..604_800 => weekday(local(second)).into(),
        _ => day(second),
    }
}

pub fn since(second: u64) -> String {
    match debil_core::store::now().saturating_sub(second) {
        60..86_400 => fill("{0} назад", &[&ago(second)]),
        _ => ago(second),
    }
}

fn day(second: u64) -> String {
    let time = local(second);
    let month = month(time.month0());
    match is_english() {
        true => format!("{month} {}", time.day()),
        false => format!("{} {month}", time.day()),
    }
}

/// The time of day, with the date unless it is today.
pub fn moment(second: u64) -> String {
    let time = local(second);
    let clock = time.format("%H:%M");
    if time.date_naive() == Local::now().date_naive() {
        clock.to_string()
    } else {
        format!("{}, {clock}", day(second))
    }
}

pub fn bytes(count: u64) -> String {
    let (mut size, mut at) = (count as f64, 0);
    let units = [t("Б"), t("КБ"), t("МБ"), t("ГБ")];
    while size >= 1000. && at < units.len() - 1 {
        size /= 1000.;
        at += 1;
    }
    if size >= 10. || at == 0 {
        format!("{size:.0} {}", units[at])
    } else {
        format!("{size:.1} {}", units[at])
    }
}

/// A second to come; the date is left out for today unless `full`.
pub fn when(second: u64, full: bool) -> String {
    let time = local(second);
    let clock = time.format("%H:%M");
    if !full && time.date_naive() == Local::now().date_naive() {
        clock.to_string()
    } else if second > debil_core::store::now() + 6 * 86_400 {
        format!("{}, {clock}", day(second))
    } else {
        format!("{}, {clock}", weekday(time))
    }
}

/// The description of a pull request; a long one shows its beginning until asked for more.
pub fn description(id: String, body: &str, window: &mut Window, cx: &mut App) -> Div {
    let key = SharedString::from(id);
    let open = window.use_keyed_state(key.clone(), cx, |_, _| false);
    let shown = *open.read(cx);
    let long = body.lines().count() > 12 || body.chars().count() > 900;
    let toggle = long.then(|| {
        let label = if shown {
            t("Свернуть")
        } else {
            t("Показать полностью")
        };
        quiet(SharedString::from(format!("more-{key}")), cx)
            .label(label)
            .on_click(move |_, _, cx| {
                open.update(cx, |open, cx| {
                    *open = !*open;
                    cx.notify();
                })
            })
    });
    v_flex()
        .w_full()
        .gap(px(4.))
        .items_start()
        .child(
            div()
                .w_full()
                .group("code")
                .when(long && !shown, |this| {
                    this.max_h(px(240.)).overflow_hidden()
                })
                .child(document(key, body.to_owned())),
        )
        .children(toggle)
}

/// A text with places: what stands around them, their numbers, and whether `!` marks one more text of the server.
type Shape = (Vec<String>, Vec<(usize, bool)>);

fn shape(text: &str) -> Shape {
    let (mut pieces, mut places, mut rest) = (vec![String::new()], Vec::new(), text);
    while let Some(at) = rest.find('{') {
        let after = &rest[at + 1..];
        let place = after.split_once('}');
        let number = |n: &str| n.trim_end_matches('!').parse::<usize>().ok();
        match place.and_then(|(n, left)| Some(((number(n)?, n.ends_with('!')), left))) {
            Some((n, left)) => {
                pieces[places.len()].push_str(&rest[..at]);
                places.push(n);
                pieces.push(String::new());
                rest = left;
            }
            None => {
                pieces[places.len()].push_str(&rest[..=at]);
                rest = after;
            }
        }
    }
    pieces[places.len()].push_str(rest);
    (pieces, places)
}

struct Shaped {
    english: Shape,
    russian: Shape,
}

impl Shaped {
    fn say(&self, text: &str, all: &Dictionary, deeper: u8) -> Option<String> {
        let (pieces, places) = &self.english;
        if text.contains('\n') && !pieces.iter().any(|piece| piece.contains('\n')) {
            return None;
        }
        let (first, rest) = pieces.split_first()?;
        let (last, middle) = rest.split_last()?;
        let mut rest = text.strip_prefix(first.as_str())?;
        rest = rest.strip_suffix(last.as_str())?;
        let mut found = Vec::new();
        for piece in middle {
            let (value, left) = rest.split_once(piece.as_str())?;
            found.push(value);
            rest = left;
        }
        found.push(rest);
        let (around, order) = &self.russian;
        let mut out = around[0].clone();
        for ((n, server), piece) in order.iter().zip(&around[1..]) {
            let at = places.iter().position(|(own, _)| own == n);
            let own = at.and_then(|at| found.get(at).copied()).unwrap_or_default();
            match *server && deeper > 0 {
                true => out.push_str(&all.say(own, deeper - 1)),
                false => out.push_str(own),
            }
            out.push_str(piece);
        }
        Some(out)
    }
}

struct Dictionary {
    exact: HashMap<String, String>,
    shaped: Vec<Shaped>,
}

impl Dictionary {
    fn new(entries: Vec<(String, String)>) -> Self {
        let (mut exact, mut shaped) = (HashMap::new(), Vec::new());
        for (english, russian) in entries {
            let own = shape(&english);
            if own.1.is_empty() {
                exact.insert(english, russian);
            } else {
                shaped.push(Shaped {
                    english: own,
                    russian: shape(&russian),
                });
            }
        }
        // The one that says the most itself is tried first.
        shaped.sort_by_key(|one| std::cmp::Reverse(one.english.0.concat().chars().count()));
        Self { exact, shaped }
    }

    fn say(&self, text: &str, deeper: u8) -> String {
        let exact = self.exact.get(text).cloned();
        let found = exact.or_else(|| {
            self.shaped
                .iter()
                .find_map(|one| one.say(text, self, deeper))
        });
        found.unwrap_or_else(|| match text.contains('\n') {
            true => {
                let lines: Vec<_> = text
                    .split('\n')
                    .map(|line| self.say(line, deeper))
                    .collect();
                lines.join("\n")
            }
            false => text.to_owned(),
        })
    }
}

static SAID: LazyLock<Dictionary> = LazyLock::new(|| {
    let words = include_str!("../../../words/said.ru.json");
    Dictionary::new(serde_json::from_str(words).unwrap_or_default())
});

/// What the server says in English, in Russian.
pub fn said(text: &str) -> String {
    match is_english() {
        true => text.to_owned(),
        false => SAID.say(text, 3),
    }
}

/// A title is the words of a person, unless the server made it.
pub fn said_title(title: &str) -> String {
    let copied = title.strip_suffix(" (copy)");
    let name = copied.unwrap_or(title);
    let own = match name.strip_prefix("Side chat: ") {
        Some(name) => said("Side chat: ") + name,
        None => name.to_owned(),
    };
    match copied {
        Some(_) if is_english() => format!("Copy: {own}"),
        Some(_) => said(" (copy)") + &own,
        None => own,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_server_is_said_in_russian() {
        let words = [
            ("Stopped", "Остановлено"),
            ("{0} (copy)", "{0} (копия)"),
            ("{0} took {1}.", "{1} взял {0}."),
            ("Not done. {0}", "Не сделано. {0!}"),
            ("no start of {0}", "{0} не запущен"),
            ("no start of {0} in {1}: {2}", "{0} не запущен в {1}: {2!}"),
            ("{0} is busy", "{0} занят"),
            ("“{0}” failed:\n{1}", "«{0}» упал:\n{1}"),
        ];
        let words = words.map(|(a, b)| (a.to_owned(), b.to_owned()));
        let dictionary = Dictionary::new(words.into());
        let say = |text: &str| dictionary.say(text, 3);
        assert_eq!(
            say("Not done. no start of sh in /a: Stopped"),
            "Не сделано. sh не запущен в /a: Остановлено"
        );
        let deep = say(&("Not done. ".repeat(9999) + "Stopped"));
        assert!(deep.starts_with(&("Не сделано. ".repeat(4) + "Not done. ")));
        assert_eq!(say("Stopped"), "Остановлено");
        assert_eq!(say("Вход (copy)"), "Вход (копия)");
        assert_eq!(say("Box took 2 {x}."), "2 {x} взял Box.");
        assert_eq!(say("Stopped now"), "Stopped now");
        assert_eq!(say("Not done. Box is busy"), "Не сделано. Box занят");
        assert_eq!(say("Stopped\nBox is busy"), "Остановлено\nBox занят");
        assert_eq!(say("“ls” failed:\nStopped\nx"), "«ls» упал:\nStopped\nx");
    }

    #[::core::prelude::v1::test]
    fn streamed_text_only_grows_at_its_end() {
        let text = "a\nb\n\n- c\n- d\n```\ne\n```\nf";
        for (end, _) in text.char_indices() {
            assert!(hard_breaks(text).starts_with(&hard_breaks(&text[..end])));
        }
    }

    #[::core::prelude::v1::test]
    fn local_addresses_and_twin_projects_are_told_apart() {
        assert_eq!(local_only("http://127.0.0.1:4270"), Some(4270));
        assert_eq!(local_only("ws://[::1]:4100"), Some(4100));
        assert_eq!(local_only("https://bench.tail.ts.net"), None);
        let worker = |name: &str, dir: &str| WorkerInfo {
            name: name.into(),
            projects: vec![dir.into()],
            ..WorkerInfo::default()
        };
        let all = [worker("a", "/x/shop"), worker("b", "/y/shop")];
        assert_eq!(project_name(Path::new("/x/shop"), "a", &all), "shop · a");
        assert_eq!(project_name(Path::new("/x/site"), "a", &all), "site");
    }

    #[::core::prelude::v1::test]
    fn a_tag_in_words_is_no_markup() {
        let said = "Vec<String> and `Vec<T>` <div>\n```\n<a>\n```";
        let shown = "Vec\\<String> and `Vec<T>` \\<div>\n```\n<a>\n```";
        assert_eq!(tags_shown(said, false), shown);
        let written = "<details><T></details> <!-- x -->";
        assert_eq!(
            tags_shown(written, true),
            "<details>\\<T></details> <!-- x -->"
        );
    }

    #[::core::prelude::v1::test]
    fn a_link_to_a_session_is_said_by_its_title() {
        let row = Row {
            id: "a-1".into(),
            worker: String::new(),
            title: "Login".into(),
            agent: String::new(),
            project: "/x".into(),
            branch: None,
            state: pairbench::wire::State::Ready,
            commands: 0,
            unread: false,
            archived: false,
            updated: 0,
            folder: None,
            beside: None,
            parent: None,
            pull: None,
        };
        let rows = BTreeMap::from([("a-1".to_owned(), row)]);
        let said = named("см. @session:a-1, и @session:b", &rows);
        assert_eq!(said, "см. @Login, и @session:b");
    }

    #[::core::prelude::v1::test]
    fn a_title_keeps_the_words_of_the_person() {
        let own = "a is not a git repository";
        assert_eq!(said_title(own), own);
        assert_eq!(
            said_title(&format!("Side chat: {own} (copy)")),
            format!("Копия: Боковой чат: {own}")
        );
        assert_eq!(said_title("a (copy) (copy)"), "Копия: a (copy)");
    }

    #[::core::prelude::v1::test]
    fn words_follow_numbers() {
        let files = |n| many(n, "файл", "файла", "файлов");
        assert_eq!(files(1), "1 файл");
        assert_eq!(files(3), "3 файла");
        assert_eq!(files(11), "11 файлов");
        assert_eq!(files(112), "112 файлов");
        assert_eq!(files(121), "121 файл");
        assert_eq!(bytes(1500), "1.5 КБ");
    }
}
