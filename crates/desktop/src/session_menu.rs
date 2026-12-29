use crate::hub::Hub;
use crate::ui::{folder_name, plain, solid};
use crate::words::t;
use crate::{move_session, side};
use chrono::{Local, NaiveTime};
use debil_core::server::Do;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use pairbench::wire::{Row, State};
use std::path::PathBuf;
use std::rc::Rc;

pub fn in_hours(hours: u64) -> String {
    format!("later:{}", debil_core::store::now() + hours * 3600)
}

pub fn until_tomorrow() -> String {
    format!("later:{}", tomorrow())
}

pub fn put_off(row: &Row) -> bool {
    let folder = row.folder.as_deref();
    folder.is_some_and(|folder| folder.starts_with("later:"))
}

pub fn movable(state: &Hub, row: &Row) -> bool {
    let own = state.workers.get(&row.worker);
    own.is_some_and(|worker| worker.online)
        && state
            .workers
            .values()
            .any(|worker| worker.online && worker.name != row.worker)
}

/// The other folders of a session and those it can get. Only a session on screen tells them.
pub fn folders(state: &Hub, row: &Row) -> Option<(Vec<PathBuf>, Vec<PathBuf>)> {
    let on_screen = [&state.current, &state.beside]
        .into_iter()
        .flatten()
        .any(|id| *id == row.id);
    let meta = &state.head(&row.id).filter(|_| on_screen)?.meta;
    let extra: Vec<PathBuf> = meta.extra.iter().map(|extra| extra.dir.clone()).collect();
    let free = state.workers.get(&row.worker).map_or(vec![], |worker| {
        let free =
            |dir: &&PathBuf| **dir != row.project && **dir != meta.cwd && !extra.contains(dir);
        worker.projects.iter().filter(free).cloned().collect()
    });
    Some((extra, free))
}

fn tomorrow() -> u64 {
    let nine = NaiveTime::from_hms_opt(9, 0, 0).unwrap_or_default();
    let day = Local::now().date_naive().succ_opt();
    let time = day.and_then(|day| day.and_time(nine).and_local_timezone(Local).earliest());
    time.map_or(debil_core::store::now() + 86_400, |time| {
        time.timestamp() as u64
    })
}

pub fn fill(
    menu: PopupMenu,
    row: &Row,
    hub: &Entity<Hub>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let tell = |label: SharedString, what: Do| {
        let (hub, id) = (hub.clone(), row.id.clone());
        PopupMenuItem::new(label)
            .on_click(move |_, _, cx| hub.update(cx, |hub, cx| hub.tell(&id, what.clone(), cx)))
    };
    let state = hub.read(cx);
    let folders = folders(state, row);
    let working = matches!(row.state, State::Running | State::Waiting);
    let movable = movable(state, row);

    let (beside, beside_id) = (hub.clone(), row.id.clone());
    let (named, own) = (hub.clone(), row.clone());
    let pinned = row.folder.as_deref() == Some("pinned");
    let mut menu = menu
        .item(
            PopupMenuItem::new(t("Боковой чат"))
                .on_click(move |_, _, cx| side::open(&beside, beside_id.clone(), cx)),
        )
        .item(
            PopupMenuItem::new(t("Переименовать")).on_click(move |_, window, cx| {
                let (hub, row) = (named.clone(), own.clone());
                // After the menu has given the focus back.
                window.defer(cx, move |window, cx| rename(hub, &row, window, cx));
            }),
        )
        .item(tell(
            if pinned {
                t("Открепить")
            } else {
                t("Закрепить")
            }
            .into(),
            Do::Folder((!pinned).then(|| "pinned".into())),
        ));
    if put_off(row) {
        menu = menu.item(tell(t("Вернуть из отложенных").into(), Do::Folder(None)));
    } else {
        menu = menu
            .item(tell(
                t("Отложить на 3 часа").into(),
                Do::Folder(Some(in_hours(3))),
            ))
            .item(tell(
                t("Отложить до завтра").into(),
                Do::Folder(Some(until_tomorrow())),
            ));
    }
    let (forked, fork_id) = (hub.clone(), row.id.clone());
    menu = menu
        .item(tell(t("Отметить непрочитанной").into(), Do::Unread(true)))
        .item(
            PopupMenuItem::new(t("Сделать копию")).on_click(move |_, _, cx| {
                forked.update(cx, |hub, cx| hub.copy_of(&fork_id, Do::Duplicate, cx))
            }),
        );
    if let Some((extra, free)) = folders {
        if working {
            menu = menu.item(PopupMenuItem::new(t("Добавить папку…")).disabled(true));
        } else {
            let (hub, id) = (hub.clone(), row.id.clone());
            menu = menu.submenu(
                t("Добавить папку…"),
                window,
                cx,
                move |menu, _, _| {
                    if free.is_empty() {
                        return menu.label(t("Других проектов на этом воркере нет."));
                    }
                    free.iter().fold(menu, |menu, dir| {
                        let (hub, id, dir) = (hub.clone(), id.clone(), dir.clone());
                        let label = format!("{}  {}", folder_name(&dir), dir.display());
                        menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            let what = Do::AddFolder(dir.clone());
                            hub.update(cx, |hub, cx| hub.tell(&id, what, cx))
                        }))
                    })
                },
            );
        }
        for dir in &extra {
            let label = crate::words::fill("Убрать папку {0}", &[&folder_name(dir)]);
            menu = menu.item(tell(label.into(), Do::DropFolder(dir.clone())).disabled(working));
        }
        if working && !extra.is_empty() {
            menu = menu.label(t("Папки меняются, когда агент не работает."));
        }
    }
    if movable {
        let (hub, own) = (hub.clone(), row.clone());
        menu = menu.item(
            PopupMenuItem::new(t("Перенести на другой воркер…")).on_click(move |_, window, cx| {
                let (hub, row) = (hub.clone(), own.clone());
                window.defer(cx, move |window, cx| {
                    move_session::open(hub, row, window, cx)
                });
            }),
        );
    }
    let (doomed, doomed_id) = (hub.clone(), row.id.clone());
    menu.item(tell(
        if row.archived {
            t("Вернуть в работу")
        } else {
            t("Завершить")
        }
        .into(),
        Do::Done(!row.archived),
    ))
    .separator()
    .item(
        PopupMenuItem::new(t("Удалить"))
            .danger()
            .on_click(move |_, window, cx| {
                let (hub, id) = (doomed.clone(), doomed_id.clone());
                window.defer(cx, move |window, cx| delete(hub, id, window, cx));
            }),
    )
}

pub fn delete(hub: Entity<Hub>, id: String, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (hub, id) = (hub.clone(), id.clone());
        dialog
            .title(t("Удалить сессию, разговор и артефакты?"))
            .description(t("Коммиты останутся в ветке."))
            .ok_text(t("Удалить"))
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(t("Отмена"))
            .show_cancel(true)
            .on_ok(move |_, _, cx| {
                hub.update(cx, |hub, cx| hub.tell(&id, Do::Delete, cx));
                true
            })
    });
}

pub fn rename(hub: Entity<Hub>, row: &Row, window: &mut Window, cx: &mut App) {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(row.title.clone()));
    let (id, field) = (row.id.clone(), input.clone());
    window.open_dialog(cx, move |dialog, _, _| {
        let (hub, id, typed) = (hub.clone(), id.clone(), field.clone());
        let save = Rc::new(move |cx: &mut App| {
            let title = typed.read(cx).value().trim().to_owned();
            if !title.is_empty() {
                hub.update(cx, |hub, cx| hub.tell(&id, Do::Rename(title), cx));
            }
        });
        let click = save.clone();
        dialog
            .title(t("Название сессии"))
            .w(px(420.))
            .child(Input::new(&field).aria_label(t("Название сессии")))
            .footer(
                DialogFooter::new()
                    .child(
                        plain("cancel", t("Отмена"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        solid("save", t("Сохранить")).on_click(move |_, window, cx| {
                            click(cx);
                            window.close_dialog(cx);
                        }),
                    ),
            )
            .on_ok(move |_, _, cx| {
                save(cx);
                true
            })
    });
    input.update(cx, |input, cx| input.focus(window, cx));
}
