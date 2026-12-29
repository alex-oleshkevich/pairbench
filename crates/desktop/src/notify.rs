use crate::hub::{Hub, Screen, Told, Want};
use crate::ui::session_name;
use crate::words::t;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use pairbench::wire::State;
use std::collections::HashMap;

struct Session;

fn flow_news(old: (usize, usize), now: (usize, usize)) -> Option<bool> {
    match (now.1 > old.1, now.0 > old.0) {
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    }
}

pub fn wanted() -> bool {
    crate::setting("notify").as_bool().unwrap_or(false)
}

/// Tells the system when a session begins to wait or ends while nobody looks at it.
pub fn start(hub: &Entity<Hub>, window: &mut Window, cx: &mut App) {
    let mut seen: HashMap<String, (State, bool)> = HashMap::new();
    let mut flows: HashMap<String, (usize, usize)> = HashMap::new();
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
                let ready = |state: State, busy: bool| state == State::Ready && !busy;
                let busy = row.commands > 0;
                let same = match ready(row.state, busy) {
                    true => ready(old.0, old.1),
                    false => old.0 == row.state,
                };
                if same || looked {
                    continue;
                }
                let body = match row.state {
                    State::Waiting => t("Ждёт вас"),
                    State::Failed => t("Ошибка"),
                    // The host counts the open session as looked at, so it never becomes unread.
                    State::Ready if !busy && (row.unread || current && !active) => t("Готово"),
                    _ => continue,
                };
                news.push((Some(row.id.clone()), session_name(row), body.to_owned()));
            }
            seen = read
                .rows
                .values()
                .map(|row| (row.id.clone(), (row.state, row.commands > 0)))
                .collect();
            for worker in read.workers.values() {
                let now = (worker.waiting, worker.failed);
                let old = flows.insert(worker.name.clone(), now);
                let title = match old.and_then(|old| flow_news(old, now)) {
                    Some(true) => t("Воркфлоу не выполнен"),
                    Some(false) => t("Воркфлоу ждёт ответа"),
                    None => continue,
                };
                news.push((None, title.to_owned(), worker.name.clone()));
            }
            let waits = |row: &&pairbench::wire::Row| {
                let counts = row.state == State::Waiting || (!row.archived && row.unread);
                row.beside.is_none() && counts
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
                let key = id.clone().unwrap_or_else(|| format!("flows {body}"));
                let (hub, key) = (hub.clone(), SharedString::from(key));
                let note = Notification::new()
                    .title(title)
                    .message(body)
                    .id1::<Session>(key)
                    .system()
                    .on_click(move |_, _, cx| {
                        hub.update(cx, |hub, cx| match &id {
                            Some(id) => hub.open(Some(id.clone()), cx),
                            None => hub.want(Want::Screen(Some(Screen::Flows)), cx),
                        })
                    });
                window.push_notification(note, cx);
            }
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::flow_news;

    #[test]
    fn a_failed_run_is_told_before_a_waiting_one() {
        assert_eq!(flow_news((0, 0), (1, 1)), Some(true));
        assert_eq!(flow_news((0, 1), (1, 1)), Some(false));
        assert_eq!(flow_news((1, 1), (0, 1)), None);
    }
}
