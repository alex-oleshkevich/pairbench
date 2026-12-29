use crate::hub::{Hub, Told};
use crate::ui::session_name;
use crate::words::t;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use pairbench::wire::State;
use std::collections::HashMap;

struct Session;

pub fn wanted() -> bool {
    crate::setting("notify").as_bool().unwrap_or(false)
}

/// Tells the system when a session begins to wait or ends while nobody looks at it.
pub fn start(hub: &Entity<Hub>, window: &mut Window, cx: &mut App) {
    let mut seen: HashMap<String, State> = HashMap::new();
    let mut counted = 0;
    window
        .subscribe(hub, cx, move |hub, told: &Told, window, cx| {
            if !matches!(told, Told::List) {
                return;
            }
            let active = window.is_window_active();
            let read = hub.read(cx);
            let mut news = Vec::new();
            for row in read.rows.values() {
                let Some(old) = seen.get(&row.id) else {
                    continue;
                };
                let current = read.current.as_ref() == Some(&row.id);
                let looked = active && (current || read.beside.as_ref() == Some(&row.id));
                if *old == row.state || looked {
                    continue;
                }
                let body = match row.state {
                    State::Waiting => t("Ждёт вас"),
                    State::Failed => t("Ошибка"),
                    // The host counts the open session as looked at, so it never becomes unread.
                    State::Ready if row.unread || current && !active => t("Готово"),
                    _ => continue,
                };
                news.push((row.id.clone(), session_name(row), body));
            }
            seen = read
                .rows
                .values()
                .map(|row| (row.id.clone(), row.state))
                .collect();
            let waits = |row: &&pairbench::wire::Row| {
                row.beside.is_none() && !row.archived && (row.state == State::Waiting || row.unread)
            };
            let count = read.rows.values().filter(waits).count();
            if count != counted {
                counted = count;
                match count {
                    0 => window.set_window_title("Pairbench"),
                    count => window.set_window_title(&format!("({count}) Pairbench")),
                }
            }
            if news.is_empty() || !wanted() {
                return;
            }
            for (id, title, body) in news {
                let (hub, key) = (hub.clone(), SharedString::from(id.clone()));
                let note = Notification::new()
                    .title(title)
                    .message(body)
                    .id1::<Session>(key)
                    .system()
                    .on_click(move |_, _, cx| {
                        hub.update(cx, |hub, cx| hub.open(Some(id.clone()), cx))
                    });
                window.push_notification(note, cx);
            }
        })
        .detach();
}
