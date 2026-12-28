//! A screen as text, with its colours in words.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::{Color, NamedColor};
use std::ops::Range;

/// More stretches of colour than this say nothing any more.
const MOST: usize = 120;

/// What a cell shows, before a theme gives the colours a value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub text: char,
    fg: Color,
    bg: Color,
    flags: Flags,
}

const BLANK: Look = Look {
    text: ' ',
    fg: Color::Named(NamedColor::Foreground),
    bg: Color::Named(NamedColor::Background),
    flags: Flags::empty(),
};

/// The cells of a screen, line by line.
pub type Shot = Vec<Vec<Look>>;

fn look(cell: &Cell) -> Look {
    let shown = Flags::INVERSE
        | Flags::BOLD
        | Flags::ITALIC
        | Flags::ALL_UNDERLINES
        | Flags::DIM
        | Flags::HIDDEN
        | Flags::STRIKEOUT;
    Look {
        text: if cell.c.is_control() { ' ' } else { cell.c },
        fg: cell.fg,
        bg: cell.bg,
        flags: cell.flags & shown,
    }
}

pub fn shot<T: EventListener>(term: &Term<T>) -> Shot {
    let line = |line| (0..term.columns()).map(move |c| look(&term.grid()[Line(line)][Column(c)]));
    (0..term.screen_lines() as i32).map(|n| line(n).collect()).collect()
}

/// The places where two screens differ. What only one of them has counts if it is not blank.
pub fn differences(a: &Shot, b: &Shot) -> Vec<(usize, Range<usize>)> {
    let at = |shot: &Shot, line: usize, column: usize| {
        shot.get(line).and_then(|cells| cells.get(column)).copied().unwrap_or(BLANK)
    };
    let mut found: Vec<(usize, Range<usize>)> = Vec::new();
    for line in 0..a.len().max(b.len()) {
        let width = [a, b].map(|shot| shot.get(line).map_or(0, Vec::len));
        for column in 0..width[0].max(width[1]) {
            if at(a, line, column) == at(b, line, column) {
                continue;
            }
            match found.last_mut().filter(|(l, range)| *l == line && range.end == column) {
                Some((_, range)) => range.end += 1,
                None => found.push((line, column..column + 1)),
            }
        }
    }
    found
}

/// The lines of the screen, each with its number, whatever the person has scrolled to.
pub fn text<T: EventListener>(term: &Term<T>) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in 0..term.screen_lines() as i32 {
        let mut text = String::new();
        for column in 0..term.columns() {
            let cell = &term.grid()[Line(line)][Column(column)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            text.push(match cell.flags.contains(Flags::HIDDEN) {
                true => ' ',
                false => look(cell).text,
            });
            text.extend(cell.zerowidth().into_iter().flatten());
        }
        lines.push(text.trim_end().to_owned());
    }
    lines.join("\n")
}

pub fn numbered(text: &str) -> String {
    let count = text.trim_end().lines().count();
    if count == 0 {
        return "(the screen is empty)".into();
    }
    let lines = text.lines().take(count).enumerate();
    lines.map(|(n, line)| format!("{:>3} {line}\n", n + 1)).collect()
}

fn color_name(color: Color) -> Option<String> {
    const NAMES: [&str; 8] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
    let ansi = |n: usize| match n {
        0..8 => NAMES[n].to_owned(),
        _ => format!("bright {}", NAMES[n - 8]),
    };
    Some(match color {
        Color::Named(NamedColor::Foreground | NamedColor::Background | NamedColor::Cursor) => return None,
        Color::Named(NamedColor::BrightForeground) => "bright".into(),
        Color::Named(NamedColor::DimForeground) => "dim".into(),
        Color::Named(name) => match name as usize {
            n @ 0..16 => ansi(n),
            n => format!("dim {}", NAMES[(n - NamedColor::DimBlack as usize).min(7)]),
        },
        Color::Indexed(n @ 0..16) => ansi(n.into()),
        Color::Indexed(n) => format!("colour {n}"),
        Color::Spec(c) => format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b),
    })
}

/// `None` for cells that look like plain text, or show nothing.
fn style(look: &Look) -> Option<String> {
    let (fg, bg) = (color_name(look.fg), color_name(look.bg));
    let lines = Flags::ALL_UNDERLINES | Flags::STRIKEOUT | Flags::INVERSE;
    if look.text == ' ' && bg.is_none() && !look.flags.intersects(lines) {
        return None;
    }
    let mut words = Vec::new();
    match (fg, bg) {
        (Some(fg), Some(bg)) => words.push(format!("{fg} on {bg}")),
        (Some(fg), None) => words.push(fg),
        (None, Some(bg)) => words.push(format!("on {bg}")),
        (None, None) => {}
    }
    for (flag, word) in [
        (Flags::INVERSE, "reversed"),
        (Flags::BOLD, "bold"),
        (Flags::DIM, "dim"),
        (Flags::ITALIC, "italic"),
        (Flags::ALL_UNDERLINES, "underlined"),
        (Flags::STRIKEOUT, "struck out"),
        (Flags::HIDDEN, "hidden"),
    ] {
        if look.flags.intersects(flag) {
            words.push(word.into());
        }
    }
    (!words.is_empty()).then(|| words.join(", "))
}

/// Where the screen has colours, for the cells that `wanted` names.
pub fn colours<T: EventListener>(term: &Term<T>, wanted: impl Fn(Point) -> bool) -> String {
    struct Stretch {
        style: String,
        rows: Range<usize>,
        columns: Range<usize>,
    }
    let mut all: Vec<Stretch> = Vec::new();
    for (row, cells) in shot(term).iter().enumerate() {
        let mut found: Vec<(String, Range<usize>)> = Vec::new();
        for (column, look) in cells.iter().enumerate() {
            let point = Point::new(Line(row as i32), Column(column));
            let Some(style) = style(look).filter(|_| wanted(point)) else {
                continue;
            };
            match found.last_mut() {
                Some((last, range)) if *last == style && range.end == column => range.end += 1,
                _ => found.push((style, column..column + 1)),
            }
        }
        for (style, columns) in found {
            // The same in the row above is one block.
            let above = all.iter_mut().rev().find(|s| {
                s.rows.end == row && s.columns == columns && s.style == style
            });
            match above {
                Some(above) => above.rows.end += 1,
                None => all.push(Stretch { style, rows: row..row + 1, columns }),
            }
        }
    }
    let span = |range: &Range<usize>| match range.len() {
        1 => format!("{}", range.start + 1),
        _ => format!("{}–{}", range.start + 1, range.end),
    };
    let lines = all.iter().take(MOST).map(|s| {
        format!("row {}, column {}: {}\n", span(&s.rows), span(&s.columns), s.style)
    });
    let mut text: String = lines.collect();
    if all.len() > MOST {
        text += &format!("and {} more\n", all.len() - MOST);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::super::Size;
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    fn drawn(text: &str) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &Size { columns: 20, rows: 4 }, VoidListener);
        Processor::<StdSyncHandler>::new().advance(&mut term, text.as_bytes());
        term
    }

    #[test]
    fn a_screen_is_told_with_its_colours() {
        let term = drawn("ab \x1b[1;31mred\x1b[0m\r\n\x1b[44m  漢\x1b[0m.\r\n\x1b[44m  漢\x1b[0m\x1b[7m \x1b[0m");
        assert_eq!(text(&term), "ab red\n  漢.\n  漢\n");
        assert!(numbered(&text(&term)).starts_with("  1 ab red\n  2 "));
        let told = colours(&term, |_| true);
        assert!(told.contains("row 1, column 4–6: red, bold\n"), "{told}");
        assert!(told.contains("row 2–3, column 1–4: on blue\n"), "{told}");
        assert!(told.contains("row 3, column 5: reversed\n"), "{told}");
        assert_eq!(colours(&term, |p| p.line == 0 && p.column == 3), "row 1, column 4: red, bold\n");
        assert_eq!(numbered(&text(&drawn(""))), "(the screen is empty)");
    }

    #[test]
    fn two_screens_are_compared_cell_by_cell() {
        let (a, b) = (shot(&drawn("one two")), shot(&drawn("one \x1b[31mtwo\x1b[0m!")));
        assert_eq!(differences(&a, &b), [(0, 4..8)]);
        assert!(differences(&a, &a).is_empty());
        let mut small = a.clone();
        small.truncate(1);
        small[0].truncate(5);
        assert_eq!(differences(&a, &small), [(0, 5..7)]);
    }
}
