use crate::hub::{Hub, Want};
use crate::new_session::last_choice;
use crate::theme::palette;
use crate::ui::{self, folder_name, muted, quiet};
use crate::words::{fill, t};
use debil_core::event::{Mode, Prompt};
use debil_core::server::{Ask, NewSession, Place};
use debil_core::store::Tuning;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::wire::What;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Default)]
struct Kept(HashMap<String, String>);

impl Global for Kept {}

pub fn key(what: &str, worker: &str, dir: &Path) -> String {
    format!("{what}\n{worker}\n{}", dir.display())
}

/// What a panel had before it was left, as every visit makes a new one.
pub fn kept(key: &str, cx: &App) -> Option<String> {
    cx.try_global::<Kept>()?.0.get(key).cloned()
}

pub fn keep(key: &str, value: Option<String>, cx: &mut App) {
    let all = &mut cx.default_global::<Kept>().0;
    match value {
        Some(value) => all.insert(key.into(), value),
        None => all.remove(key),
    };
}

pub fn online(hub: &Entity<Hub>, worker: &str, cx: &App) -> bool {
    hub.read(cx)
        .workers
        .get(worker)
        .is_some_and(|worker| worker.online)
}

/// Like `hub::when_done`, for an answer that needs the window.
pub fn then<V: 'static, T: 'static>(
    work: impl Future<Output = T> + 'static,
    window: &Window,
    cx: &mut Context<V>,
    done: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
) {
    cx.spawn_in(window, async move |this, cx| {
        let out = work.await;
        let _ = this.update_in(cx, |this, window, cx| {
            done(this, out, window, cx);
            cx.notify();
        });
    })
    .detach();
}

/// Makes a session in a new worktree and opens it. `done` gets what went wrong.
pub fn start<V: 'static>(
    hub: &Entity<Hub>,
    worker: &str,
    dir: &Path,
    prompt: Prompt,
    window: &Window,
    cx: &mut Context<V>,
    done: impl FnOnce(&mut V, Option<String>) + 'static,
) -> Result<(), String> {
    let agents = hub
        .read(cx)
        .workers
        .get(worker)
        .map(|worker| &worker.agents);
    let chosen = last_choice(agents.map_or(&[][..], Vec::as_slice));
    let (agent, model, effort) = chosen.ok_or(t("На воркере нет установленного агента."))?;
    let new = NewSession {
        dir: dir.into(),
        agent,
        model,
        tuning: Tuning {
            effort,
            fast: false,
        },
        mode: Mode::Smart,
        place: Place::NewWorktree,
        ..Default::default()
    };
    let what = What::Ask(Ask::Create(Box::new(new), prompt));
    let answer = hub.update(cx, |hub, _| hub.ask(worker, what));
    let hub = hub.clone();
    then(
        answer,
        window,
        cx,
        move |this, answer, _, cx| match answer {
            Ok(Ok(id)) => {
                done(this, None);
                hub.update(cx, |hub, cx| hub.open(Some(id), cx));
            }
            Ok(Err(problem)) => done(this, Some(problem)),
            Err(_) => done(this, Some(t("Нет связи с хостом.").into())),
        },
    );
    Ok(())
}

pub fn confirm(
    title: String,
    ok: &'static str,
    danger: bool,
    window: &mut Window,
    cx: &mut App,
    run: impl Fn(&mut Window, &mut App) + 'static,
) {
    let run = Rc::new(run);
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let run = run.clone();
        dialog
            .title(title.clone())
            .ok_text(ok)
            .when(danger, |dialog| dialog.ok_variant(ButtonVariant::Danger))
            .cancel_text(t("Отмена"))
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                run(window, cx);
                true
            })
    });
}

fn projects(worker: &str, dir: &Path, hub: &Entity<Hub>, cx: &App) -> impl IntoElement + use<> {
    let places: Vec<(String, PathBuf)> = hub
        .read(cx)
        .workers
        .values()
        .filter(|worker| worker.online)
        .flat_map(|worker| {
            worker
                .projects
                .iter()
                .map(|dir| (worker.name.clone(), dir.clone()))
        })
        .collect();
    let (here, hub) = ((worker.to_owned(), dir.to_owned()), hub.clone());
    quiet("project", cx)
        .icon(IconName::Folder)
        .label(folder_name(dir))
        .dropdown_caret(true)
        .accessibility_label(fill("Проект: {0} на {1}", &[&folder_name(dir), &worker]))
        .tooltip(ui::visible(&dir.display().to_string()))
        .dropdown_menu(move |mut menu, _, _| {
            for place in &places {
                let name = format!("{} ({})", folder_name(&place.1), place.0);
                let (hub, want) = (hub.clone(), Want::Place(place.0.clone(), place.1.clone()));
                let item = PopupMenuItem::new(name).checked(*place == here);
                menu = menu.item(item.on_click(move |_, _, cx| {
                    hub.update(cx, |hub, cx| hub.want(want.clone(), cx))
                }));
            }
            menu
        })
}

/// The list on the left with the project picker, and the page on the right.
#[allow(clippy::too_many_arguments)]
pub fn frame(
    title: &'static str,
    worker: &str,
    dir: &Path,
    hub: &Entity<Hub>,
    tool: AnyElement,
    list: AnyElement,
    page: AnyElement,
    cx: &App,
) -> Div {
    let p = palette(cx);
    let aside = v_flex()
        .w(ui::SIDE)
        .h_full()
        .flex_none()
        .bg(p.bg)
        .border_r_1()
        .border_color(p.line)
        .child(
            h_flex()
                .h(ui::BAR)
                .flex_none()
                .pl(px(14.))
                .pr(px(6.))
                .child(ui::title(title).flex_1())
                .child(tool),
        )
        .child(
            h_flex()
                .flex_none()
                .px(px(8.))
                .pb(px(2.))
                .child(projects(worker, dir, hub, cx)),
        )
        .child(v_flex().flex_1().min_h_0().child(list));
    h_flex().size_full().items_start().child(aside).child(
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(p.surface)
            .child(page),
    )
}

pub fn list() -> Stateful<Div> {
    v_flex()
        .id("screen-list")
        .size_full()
        .px(px(6.))
        .pb(px(6.))
        .overflow_y_scroll()
}

pub fn group(name: &'static str, cx: &App) -> Div {
    muted(name, cx)
        .h(px(24.))
        .flex_none()
        .mt(px(6.))
        .px(px(8.))
        .flex()
        .items_center()
}

pub fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    muted(text, cx).flex_none().p(px(8.))
}

pub fn failure(text: impl Into<SharedString>, cx: &App) -> Div {
    ui::problem(text, cx)
        .flex_none()
        .p(px(8.))
        .text_size(ui::SMALL)
}

pub fn item(
    id: impl Into<ElementId>,
    on: bool,
    title: impl Into<SharedString>,
    num: Option<String>,
    cx: &App,
) -> Stateful<Div> {
    let title: SharedString = title.into();
    ui::reachable(ui::row(id, on, cx), cx)
        .w_full()
        .flex_none()
        .role(Role::Button)
        .aria_label(title.clone())
        .child(div().flex_1().min_w_0().truncate().child(title))
        .when_some(num, |this, num| this.child(muted(num, cx).flex_none()))
}

/// The scrolled part of a page, with its column.
pub fn body(id: impl Into<ElementId>, column: Div) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .px(px(24.))
        .py(px(16.))
        .child(column.w_full().max_w(px(632.)).gap(px(12.)))
}
