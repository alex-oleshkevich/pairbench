use gpui_kit::component::highlighter::SyntaxColors;
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::*;
use std::borrow::Cow;
use std::sync::Arc;

const FONTS: [&[u8]; 7] = [
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Italic.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Inter-Bold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf"),
];

/// The colours of the web client, under the names they have there.
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Hsla,
    pub surface: Hsla,
    pub ink: Hsla,
    pub muted: Hsla,
    pub line: Hsla,
    pub hover: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub chosen: Hsla,
    pub warning: Hsla,
    pub warning_soft: Hsla,
    pub danger: Hsla,
    pub added: Hsla,
    pub added_ink: Hsla,
    pub removed: Hsla,
    pub removed_ink: Hsla,
    pub terminal: Hsla,
    pub terminal_ink: Hsla,
}

fn colours(dark: bool) -> Palette {
    let one = |light: u32, night: u32| rgb(if dark { night } else { light }).into();
    Palette {
        bg: one(0xf3f5f5, 0x101415),
        surface: one(0xffffff, 0x181d1f),
        ink: one(0x15191b, 0xe8eced),
        muted: one(0x566166, 0x9ba8ac),
        line: one(0xdde2e3, 0x2b3336),
        hover: one(0xe9edee, 0x222a2c),
        accent: one(0x0a665f, 0x6cc7ba),
        on_accent: one(0xffffff, 0x0b1514),
        chosen: one(0xe1f0ee, 0x17332f),
        warning: one(0x9a4a06, 0xf0b070),
        warning_soft: one(0xfdf1e2, 0x33261a),
        danger: one(0xb3261e, 0xff9d94),
        added: one(0xe3f3e6, 0x16301f),
        added_ink: one(0x1c6b34, 0x8fdaa4),
        removed: one(0xfdeaea, 0x3a1f1f),
        removed_ink: one(0xa3231c, 0xffaaa3),
        terminal: one(0x121617, 0x0b0e0f),
        terminal_ink: one(0xdfe6e7, 0xdfe6e7),
    }
}

pub fn palette(cx: &App) -> Palette {
    colours(cx.theme().is_dark())
}

pub fn load_fonts(cx: &App) {
    let fonts = FONTS.into_iter().map(Cow::Borrowed).collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        log::error!("the fonts: {error:#}");
    }
}

fn code(dark: bool, p: &Palette) -> SyntaxColors {
    let hex =
        |light: &str, night: &str| serde_json::json!({ "color": if dark { night } else { light } });
    let muted = p.muted.to_rgb();
    let [r, g, b] = [muted.r, muted.g, muted.b].map(|v| (v * 255.).round() as u8);
    let comment = serde_json::json!({ "color": format!("#{r:02x}{g:02x}{b:02x}") });
    let keyword = hex("#7a3e9d", "#c9a4e8");
    let string = hex("#3f6b1f", "#b4d69a");
    let number = hex("#8a5a00", "#e5c07b");
    let kind = hex("#0b6b83", "#7fcbe0");
    let function = hex("#1f55a8", "#8fbcf5");
    serde_json::from_value(serde_json::json!({
        "keyword": keyword, "boolean": keyword, "constant": keyword, "preproc": keyword,
        "number": number, "string": string, "string.escape": number, "string.special": string,
        "type": kind, "attribute": kind, "enum": kind, "constructor": kind,
        "function": function, "property": function, "tag": function, "title": function,
        "link_text": function, "link_uri": string, "text.literal": string,
        "comment": comment, "comment.doc": comment,
    }))
    .expect("the colours above are valid")
}

/// `None` follows the system.
pub fn apply(mode: Option<ThemeMode>, window: &mut Window, cx: &mut App) {
    match mode {
        None => Theme::sync_system_appearance(Some(window), cx),
        Some(mode) => Theme::change(mode, Some(window), cx),
    }
    let dark = cx.theme().is_dark();
    let p = colours(dark);
    // Changing the mode loads the colours of the kit, so ours go on afterwards.
    Theme::update(cx, |theme| {
        theme.font_family = "Inter".into();
        theme.mono_font_family = "JetBrains Mono".into();
        theme.font_size = px(14.);
        theme.mono_font_size = px(12.);
        theme.radius = px(5.);
        theme.radius_lg = px(7.);
        theme.focus_ring = false;
        let mut highlight = (*theme.highlight_theme).clone();
        highlight.style.syntax = code(dark, &p);
        highlight.style.editor_background = Some(p.surface);
        theme.highlight_theme = Arc::new(highlight);
        let c = &mut theme.colors;
        c.background = p.surface;
        c.foreground = p.ink;
        c.border = p.line;
        c.muted = p.hover;
        c.muted_foreground = p.muted;
        c.popover = p.surface;
        c.popover_foreground = p.ink;
        c.accent = p.chosen;
        c.accent_foreground = p.ink;
        c.secondary = p.hover;
        c.secondary_hover = p.line;
        c.secondary_active = p.line;
        c.secondary_foreground = p.ink;
        c.primary = p.accent;
        c.primary_foreground = p.on_accent;
        c.primary_hover = p.accent.opacity(0.88);
        c.primary_active = p.accent.opacity(0.78);
        c.button = p.surface;
        c.button_foreground = p.ink;
        c.button_hover = p.hover;
        c.button_active = p.line;
        c.button_primary = p.accent;
        c.button_primary_foreground = p.on_accent;
        c.button_primary_hover = p.accent.opacity(0.88);
        c.button_primary_active = p.accent.opacity(0.78);
        c.title_bar = p.bg;
        c.title_bar_border = p.line;
        c.status_bar = p.bg;
        c.status_bar_border = p.line;
        c.sidebar = p.bg;
        c.sidebar_foreground = p.ink;
        c.sidebar_border = p.line;
        c.list = p.surface;
        c.list_hover = p.hover;
        c.list_active = p.chosen;
        c.list_active_border = p.chosen;
        c.tab_bar = p.surface;
        c.tab = p.surface;
        c.tab_active = p.surface;
        c.tab_foreground = p.muted;
        c.tab_active_foreground = p.ink;
        c.tab_bar_segmented = p.bg;
        c.input = p.line;
        c.ring = p.accent;
        c.caret = p.ink;
        c.link = p.accent;
        c.link_hover = p.accent;
        c.link_active = p.accent;
        c.selection = p.accent.opacity(0.25);
        c.success = p.added_ink;
        c.danger = p.danger;
        c.danger_foreground = p.surface;
        c.danger_hover = p.danger.opacity(0.88);
        c.danger_active = p.danger.opacity(0.78);
        c.warning = p.warning;
        c.info = p.accent;
        c.switch = p.muted;
        c.progress_bar = p.accent;
    });
}
