use crate::hub::{Hub, when_done};
use crate::theme::palette;
use crate::ui::{card, many, muted, plain, problem, solid};
use crate::words::{fill, t};
use debil_core::server::Do;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::wire::{Row, State};
use serde_json::json;

struct MoveSession {
    hub: Entity<Hub>,
    row: Row,
    to: Option<String>,
    busy: bool,
    problem: Option<String>,
    moved: Option<String>,
    _seen: Subscription,
}

pub fn open(hub: Entity<Hub>, row: Row, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| MoveSession {
        _seen: cx.observe(&hub, |_, _, cx| cx.notify()),
        hub,
        row,
        to: None,
        busy: false,
        problem: None,
        moved: None,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let asked = view.clone();
        dialog
            .title(t("Перенести на другой воркер"))
            .w(px(420.))
            .close_button(false)
            .overlay_closable(false)
            .on_cancel(move |_, _, cx| !asked.read(cx).busy)
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

impl MoveSession {
    fn send(&mut self, to: String, cx: &mut Context<Self>) {
        self.busy = true;
        self.problem = None;
        let question = json!({ "move": { "session": self.row.id, "to": to } });
        let answer = self.hub.read(cx).api.host(question);
        when_done(answer, cx, |this, id: anyhow::Result<String>, cx| {
            this.busy = false;
            match id {
                Ok(id) => {
                    this.moved = Some(to);
                    this.hub.update(cx, |hub, cx| hub.open(Some(id), cx));
                }
                Err(error) => this.problem = Some(error.to_string()),
            }
        });
        cx.notify();
    }
}

impl Render for MoveSession {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let buttons = h_flex().w_full().flex_wrap().justify_end().gap(px(6.));
        let all = v_flex().w_full().gap(px(12.));
        if let Some(moved) = &self.moved {
            let words = fill(
                "Сессия перенесена на {0}. Завершить старую на {1}?",
                &[&moved, &self.row.worker],
            );
            return all.child(words).child(
                buttons
                    .child(
                        plain("keep", t("Оставить"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(solid("finish", t("Завершить старую")).on_click(cx.listener(
                        |this, _, window, cx| {
                            let id = this.row.id.clone();
                            this.hub
                                .update(cx, |hub, cx| hub.tell(&id, Do::Done(true), cx));
                            window.close_dialog(cx);
                        },
                    ))),
            );
        }
        let hub = self.hub.read(cx);
        let others: Vec<(String, usize)> = (hub.workers.values())
            .filter(|worker| worker.online && worker.name != self.row.worker)
            .map(|worker| {
                let runs = |row: &&Row| row.worker == worker.name && row.state == State::Running;
                (worker.name.clone(), hub.rows.values().filter(runs).count())
            })
            .collect();
        let state = hub.rows.get(&self.row.id).map(|row| row.state);
        let working = matches!(state, Some(State::Running | State::Waiting));
        let chosen = others
            .iter()
            .find(|(name, _)| Some(name) == self.to.as_ref());
        let chosen = chosen.or(others.first()).map(|(name, _)| name.clone());
        let busy = self.busy;
        let choices = others.iter().enumerate().map(|(at, (name, runs))| {
            let words = match *runs {
                0 => t("Свободен").to_owned(),
                runs => fill("Работает {0}", &[&many(runs, "сессия", "сессии", "сессий")]),
            };
            let picked = name.clone();
            h_flex()
                .min_h(px(44.))
                .px(px(12.))
                .py(px(6.))
                .gap(px(10.))
                .when(at > 0, |this| this.border_t_1().border_color(p.line))
                .child(
                    Radio::new(SharedString::from(name.clone()))
                        .accessibility_label(format!("{name}, {words}"))
                        .checked(chosen.as_ref() == Some(name))
                        .disabled(busy)
                        .on_change(cx.listener(move |this, _: &bool, _, cx| {
                            this.to = Some(picked.clone());
                            cx.notify();
                        })),
                )
                .child(v_flex().child(name.clone()).child(muted(words, cx)))
        });
        let choices: Vec<_> = choices.collect();
        let label = match &chosen {
            _ if busy => t("Переношу…").to_owned(),
            Some(name) => fill("Перенести на {0}", &[&name]),
            None => t("Перенести").to_owned(),
        };
        let none = others.is_empty();
        all.child(match none {
            true => muted(t("Других воркеров на связи нет."), cx),
            false => card(cx).children(choices),
        })
        .child(muted(
            t("Коммиты, незакоммиченные правки, разговор и артефакты. Файлы, которых Git не видит, останутся."),
            cx,
        ))
        .when(working, |this| {
            this.child(div().text_color(p.warning).child(
                t("Агент работает. Дождитесь конца хода или остановите его, тогда сессию можно перенести."),
            ))
        })
        .when_some(self.problem.clone(), |this, words| this.child(problem(words, cx)))
        .child(
            buttons
                .child(
                    plain("cancel", t("Отмена"))
                        .disabled(busy)
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .when(working, |this| {
                    this.child(plain("stop", t("Остановить агента")).on_click(cx.listener(
                        |this, _, _, cx| {
                            let id = this.row.id.clone();
                            this.hub.update(cx, |hub, cx| hub.tell(&id, Do::Stop, cx));
                        },
                    )))
                })
                .child(
                    solid("move", label)
                        .disabled(busy || working || none)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(to) = chosen.clone() {
                                this.send(to, cx);
                            }
                        })),
                ),
        )
    }
}
