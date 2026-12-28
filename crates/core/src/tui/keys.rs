//! What a terminal sends for keys and the mouse.

use anyhow::{Result, bail, ensure};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Held {
    pub shift: bool,
    pub alt: bool,
    pub control: bool,
}

/// `typed` is the text the key stands for, if any. `None` leaves the key to the app.
pub fn key_bytes(name: &str, typed: Option<&str>, m: Held, app_cursor: bool) -> Option<Vec<u8>> {
    let modifier = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let letter = |c: char| match (modifier, app_cursor) {
        (1, true) => format!("\x1bO{c}"),
        (1, false) => format!("\x1b[{c}"),
        _ => format!("\x1b[1;{modifier}{c}"),
    };
    let tilde = |n: u8| {
        if modifier == 1 {
            format!("\x1b[{n}~")
        } else {
            format!("\x1b[{n};{modifier}~")
        }
    };
    let text = match name {
        "enter" if m.alt => "\x1b\r".into(),
        "enter" => "\r".into(),
        "tab" if m.shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "escape" => "\x1b".into(),
        "backspace" if m.alt => "\x1b\x7f".into(),
        "backspace" if m.control => "\x08".into(),
        "backspace" => "\x7f".into(),
        "up" => letter('A'),
        "down" => letter('B'),
        "right" => letter('C'),
        "left" => letter('D'),
        "home" => letter('H'),
        "end" => letter('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => "\x1bOP".into(),
        "f2" => "\x1bOQ".into(),
        "f3" => "\x1bOR".into(),
        "f4" => "\x1bOS".into(),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        "space" if m.control => "\0".into(),
        name if m.control => {
            let c = name.chars().next().filter(|_| name.len() == 1)?;
            let code = match c {
                'a'..='z' => c as u8 & 0x1f,
                '@' | '2' => 0,
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '/' | '-' | '7' => 0x1f,
                _ => return None,
            };
            let prefix = if m.alt { "\x1b" } else { "" };
            format!("{prefix}{}", code as char)
        }
        name => {
            let typed = typed.or_else(|| (name.chars().count() == 1).then_some(name))?;
            match m.alt {
                true => format!("\x1b{typed}"),
                false => typed.to_owned(),
            }
        }
    };
    Some(text.into_bytes())
}

/// A key as an agent names it, such as `j`, `Enter` or `ctrl+c`.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub name: String,
    pub typed: Option<String>,
    pub held: Held,
}

impl Key {
    pub fn parse(text: &str) -> Result<Self> {
        // Such a character would be Enter or Escape under a name that nobody checks.
        ensure!(!text.contains(char::is_control), "write control keys by name, such as Enter or ctrl+c");
        let mut held = Held::default();
        let mut rest = text;
        while let Some(at) = rest.find(['+', '-']).filter(|at| *at > 0 && at + 1 < rest.len()) {
            match rest[..at].to_lowercase().as_str() {
                "ctrl" | "control" | "c" => held.control = true,
                "alt" | "meta" | "option" | "m" => held.alt = true,
                "shift" | "s" => held.shift = true,
                _ => bail!("there is no key “{text}”"),
            }
            rest = &rest[at + 1..];
        }
        let mut typed = None;
        let mut name = rest.to_lowercase();
        if rest.chars().count() == 1 {
            typed = Some(match held.shift {
                true => rest.to_uppercase(),
                false => rest.to_owned(),
            });
        } else {
            let known = match name.as_str() {
                "return" => "enter",
                "esc" => "escape",
                "del" => "delete",
                "ins" => "insert",
                "pgup" | "page_up" => "pageup",
                "pgdn" | "pgdown" | "page_down" => "pagedown",
                "arrowup" => "up",
                "arrowdown" => "down",
                "arrowleft" => "left",
                "arrowright" => "right",
                other => other,
            };
            name = known.to_owned();
            if name == "space" {
                typed = Some(" ".into());
            }
        }
        let key = Self { name, typed, held };
        match key.bytes(false) {
            Some(bytes) if !bytes.is_empty() => Ok(key),
            _ => bail!("there is no key “{text}”"),
        }
    }

    pub fn bytes(&self, app_cursor: bool) -> Option<Vec<u8>> {
        key_bytes(&self.name, self.typed.as_deref(), self.held, app_cursor)
    }
}

/// A report about the mouse, in the newer form or the one from X10.
pub fn mouse_bytes(button: u8, down: bool, x: usize, y: usize, sgr: bool) -> Vec<u8> {
    if sgr {
        let end = if down { 'M' } else { 'm' };
        return format!("\x1b[<{button};{};{}{end}", x + 1, y + 1).into_bytes();
    }
    // The old form has no room for places further out, nor for which button was let go.
    if x > 222 || y > 222 {
        return vec![];
    }
    let button = if down { button } else { button & !3 | 3 };
    let mut bytes = b"\x1b[M".to_vec();
    bytes.extend([32 + button, 33 + x as u8, 33 + y as u8]);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_can_name_keys() {
        let bytes = |text: &str| Key::parse(text).unwrap().bytes(false).unwrap();
        assert_eq!(bytes("j"), b"j");
        assert_eq!(bytes("J"), b"J");
        assert_eq!(bytes("shift+j"), b"J");
        assert_eq!(bytes("Enter"), b"\r");
        assert_eq!(bytes("Ctrl+C"), b"\x03");
        assert_eq!(bytes("ctrl-right"), b"\x1b[1;5C");
        assert_eq!(bytes("space"), b" ");
        assert_eq!(bytes("-"), b"-");
        assert_eq!(bytes("+"), b"+");
        assert_eq!(bytes("ctrl--"), b"\x1f");
        assert_eq!(bytes("ü"), "ü".as_bytes());
        for wrong in ["", "nope", "hyper+x", "ctrl+", "enterr", "\r", "\n", "\u{1b}", "alt+\r", "\u{9b}"] {
            assert!(Key::parse(wrong).is_err(), "{wrong}");
        }
    }
}
