pub mod add_project;
pub mod connect;
mod devices;
pub mod general;
mod projects;
pub mod secret_form;
pub mod secrets;
mod servers;
mod sources;
mod tool_form;
mod tools;
mod trees;
mod workers;

use crate::hub::{Hub, Want};
use crate::theme::palette;
use crate::ui::{self, icon, quiet};
use crate::words::{fill, t};
use gpui_kit::assets::IconName;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::{Selectable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub fn pages() -> [(&'static str, &'static str); 7] {
    [
        ("general", t("Общие")),
        ("devices", t("Устройства")),
        ("workers", t("Воркеры")),
        ("projects", t("Проекты")),
        ("tools", t("MCP и скиллы")),
        ("secrets", t("Секреты")),
        ("about", t("О программе")),
    ]
}

pub struct Settings {
    page: &'static str,
    hub: Entity<Hub>,
    view: AnyView,
    focus: FocusHandle,
}

impl Settings {
    pub fn new(
        page: &'static str,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let own = hub.clone();
        let view: AnyView = match page {
            "devices" => cx.new(|cx| devices::Devices::new(own, cx)).into(),
            "workers" => cx.new(|cx| workers::Workers::new(own, window, cx)).into(),
            "projects" => cx.new(|cx| projects::Projects::new(own, window, cx)).into(),
            "tools" => cx.new(|cx| tools::Tools::new(own, cx)).into(),
            "secrets" => cx.new(|cx| secrets::Secrets::new(own, cx)).into(),
            "about" => cx.new(|_| About(own)).into(),
            _ => cx.new(|_| general::General::new()).into(),
        };
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            page,
            hub,
            view,
            focus,
        }
    }

    fn go(&mut self, page: Option<&'static str>, cx: &mut Context<Self>) {
        self.hub
            .update(cx, |hub, cx| hub.want(Want::Settings(page), cx));
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let pages = pages();
        let current = pages
            .iter()
            .find(|(id, _)| *id == self.page)
            .unwrap_or(&pages[0]);
        let sections: Vec<_> = pages
            .iter()
            .map(|&(id, name)| {
                let on = id == current.0;
                quiet(id, cx)
                    .w_full()
                    .selected(on)
                    .when(on, |this| this.bg(p.chosen).text_color(p.ink))
                    .accessibility_label(name)
                    .child(div().w_full().child(name))
                    .on_click(cx.listener(move |this, _, _, cx| this.go(Some(id), cx)))
            })
            .collect();
        h_flex()
            .size_full()
            .items_start()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.go(None, cx);
                }
            }))
            .child(
                v_flex()
                    .w(ui::SIDE)
                    .h_full()
                    .flex_none()
                    .p(px(6.))
                    .gap(px(1.))
                    .bg(p.bg)
                    .border_r_1()
                    .border_color(p.line)
                    .child(
                        quiet("back", cx)
                            .w_full()
                            .icon(IconName::ArrowLeft)
                            .label(t("К сессиям"))
                            .on_click(cx.listener(|this, _, _, cx| this.go(None, cx))),
                    )
                    .children(sections),
            )
            .child(
                div()
                    .id(current.0)
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(760.))
                            .px(px(24.))
                            .py(px(20.))
                            .gap(px(14.))
                            .child(ui::heading(current.1))
                            .child(self.view.clone()),
                    ),
            )
    }
}

struct About(Entity<Hub>);

impl Render for About {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let version = self.0.read(cx).version.clone();
        let version = (!version.is_empty()).then(|| fill("Версия {0}", &[&version]));
        v_flex()
            .gap(px(6.))
            .children(version)
            .child(t("Телеметрии нет, все данные на вашем хосте."))
    }
}

fn line() -> Div {
    h_flex()
        .w_full()
        .flex_wrap()
        .min_h(px(42.))
        .px(px(12.))
        .py(px(6.))
        .gap(px(12.))
}

fn list(rows: impl IntoIterator<Item = Div>, cx: &App) -> Div {
    let line = palette(cx).line;
    ui::card(cx).children(
        rows.into_iter()
            .enumerate()
            .map(|(n, row)| row.when(n > 0, |row| row.border_t_1().border_color(line))),
    )
}

fn field(name: impl Into<SharedString>, input: impl IntoElement) -> Div {
    v_flex()
        .gap(px(4.))
        .child(
            div()
                .text_size(ui::SMALL)
                .font_weight(FontWeight::MEDIUM)
                .child(name.into()),
        )
        .child(input)
}

fn dialog(
    title: &'static str,
    width: f32,
    view: impl Into<AnyView>,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let view = view.into();
    window.open_dialog(cx, move |dialog, _, cx| {
        let close = icon("close-dialog", IconName::X, t("Закрыть"), cx)
            .on_click(|_, window, cx| window.close_dialog(cx));
        dialog
            .w(px(width))
            .close_button(false)
            // A click beside it would throw away what was typed, and Enter belongs to the fields.
            .overlay_closable(false)
            .on_ok(|_, _, _| false)
            .title(
                h_flex()
                    .w_full()
                    .child(div().flex_1().child(title))
                    .child(close),
            )
            .child(view.clone())
    })
}
