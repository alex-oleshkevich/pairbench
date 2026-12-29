use crate::composer;
use crate::hub::Hub;
use crate::theme::palette;
use crate::ui::{self, muted, plain, quiet};
use crate::words::{fill, is_english, t};
use debil_core::event::Limit;
use debil_core::server::Do;
use debil_core::store::SessionMeta;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// Thousands are kept apart, as in Russian.
fn count(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(if is_english() { ',' } else { '\u{a0}' });
        }
        out.push(digit);
    }
    out
}

pub fn money(value: f64) -> String {
    let sum = |cents: u64| {
        let point = if is_english() { '.' } else { ',' };
        let number = format!("{}{point}{:02}", count(cents / 100), cents % 100);
        fill("{0} $", &[&number])
    };
    if value > 0. && value < 0.01 {
        return format!("< {}", sum(1));
    }
    sum((value * 100.).round() as u64)
}

fn lasted(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match (h, m) {
        (0, 0) => fill("{0} с", &[&s]),
        (0, _) => fill("{0} мин {1} с", &[&m, &s]),
        _ => fill("{0} ч {1} мин", &[&h, &m]),
    }
}

fn span(minutes: u64) -> String {
    match minutes {
        300 => t("5 часов").into(),
        10080 => t("Неделя").into(),
        _ => fill("{0} ч", &[&((minutes + 30) / 60)]),
    }
}

fn line(name: &'static str, value: String) -> Div {
    h_flex()
        .w_full()
        .justify_between()
        .gap(px(12.))
        .child(name)
        .child(value)
}

fn sheet(meta: &SessionMeta, limits: &[Limit], compact: Option<Button>, cx: &App) -> Div {
    let p = palette(cx);
    let usage = meta.usage;
    let rule = || div().w_full().h(px(1.)).my(px(4.)).bg(p.line);
    let mut sheet = v_flex()
        .w(px(288.))
        .gap(px(4.))
        .text_size(px(13.))
        .text_color(p.ink);
    if usage.window > 0 {
        let filled = usage.context as f32 / usage.window as f32 * 100.;
        sheet = sheet
            .child(line(
                t("Контекст"),
                fill("{0} из {1}", &[&count(usage.context), &count(usage.window)]),
            ))
            .child(
                Progress::new("context")
                    .value(filled)
                    .accessibility_label(t("Заполнен контекст")),
            )
            .children(compact.map(|button| {
                v_flex()
                    .gap(px(2.))
                    .items_start()
                    .child(button)
                    .child(muted(
                        t("Останется пересказ, подробности агент забудет"),
                        cx,
                    ))
            }))
            .child(rule());
    }
    for (n, limit) in limits.iter().enumerate() {
        let name = span(limit.minutes);
        let words = format!(
            "{name}: {}, {}",
            fill("{0} %", &[&limit.used.round()]),
            fill("сброс {0}", &[&ui::when(limit.resets, true)])
        );
        let bar = Progress::new(("limit", n))
            .value(limit.used as f32)
            .accessibility_label(fill("Лимит: {0}", &[&name]))
            .when(limit.full || limit.used >= 100., |this| {
                this.color(p.danger)
            });
        sheet = sheet.child(words).child(bar);
    }
    if !limits.is_empty() {
        sheet = sheet.child(rule());
    }
    let cost = usage.cost.map_or_else(|| t("неизвестно").into(), money);
    let seconds = meta
        .last_turn
        .map(|turn| turn.seconds)
        .filter(|seconds| *seconds > 0);
    sheet
        .child(line(t("Прочитано токенов"), count(usage.input)))
        .child(line(t("из них из кэша"), count(usage.cached)).text_color(p.muted))
        .child(line(t("Написано токенов"), count(usage.output)))
        .child(rule())
        .child(line(t("Эта сессия"), cost))
        .when(usage.estimated, |this| {
            this.child(muted(t("Оценка по ценам API"), cx))
        })
        .when(usage.unpriced, |this| {
            this.child(muted(
                match usage.cost {
                    None => t("Цена этой модели неизвестна"),
                    Some(_) => t("Цена части моделей неизвестна, сумма неполная"),
                },
                cx,
            ))
        })
        .when_some(seconds, |this, seconds| {
            this.child(line(t("Последний ход"), lasted(seconds)))
        })
        .child(rule())
}

pub fn chip(session: &str, hub: &Entity<Hub>, cx: &App) -> Option<AnyElement> {
    let head = hub.read(cx).head(session)?;
    let usage = head.meta.usage;
    let full = (usage.window > 0)
        .then(|| (usage.context as f64 / usage.window as f64 * 100.).round() as u64);
    let p = palette(cx);
    let label = full.map_or_else(
        || t("Расход").into(),
        |full| fill("Контекст {0} %", &[&full]),
    );
    let name = full.map_or_else(
        || t("Расход").into(),
        |full| fill("Расход, контекст {0} %", &[&full]),
    );
    let trigger = quiet("usage", cx)
        .label(label)
        .accessibility_label(name)
        .tooltip(t("Расход"))
        .when(full.is_some_and(|full| full >= 80), |this| {
            this.text_color(p.warning)
        });
    let (hub, session) = (hub.clone(), session.to_owned());
    let popover =
        Popover::new("usage-menu")
            .anchor(Anchor::BottomRight)
            .trigger(trigger)
            .content(move |_, window, cx| {
                let Some(head) = hub.read(cx).head(&session) else {
                    return Empty.into_any_element();
                };
                let (meta, limits) = (head.meta.clone(), head.limits.clone());
                let key = SharedString::from(format!("usage-limit-{session}"));
                let value = meta
                    .limit
                    .map(|limit| limit.to_string())
                    .unwrap_or_default();
                let input = window.use_keyed_state(key, cx, |window, cx| {
                    InputState::new(window, cx)
                        .placeholder(t("не задано"))
                        .default_value(value)
                });
                let compacts = hub.read(cx).worker_of(&session).is_some_and(|worker| {
                    let mut agents = worker.agents.iter();
                    agents.any(|agent| agent.id == meta.agent && !agent.own_modes)
                });
                let compact = compacts.then(|| {
                    let (hub, session) = (hub.clone(), session.clone());
                    plain("compact", t("Сжать разговор")).on_click(cx.listener(
                        move |popover, _, window, cx| {
                            hub.update(cx, |hub, cx| hub.tell(&session, composer::compact(), cx));
                            popover.dismiss(window, cx);
                        },
                    ))
                });
                let key = SharedString::from(format!("usage-wrong-{session}"));
                let wrong = window.use_keyed_state(key, cx, |_, _| false);
                let failed = *wrong.read(cx);
                let (hub, session, typed) = (hub.clone(), session.clone(), input.clone());
                let set = plain("set-limit", t("Задать")).on_click(cx.listener(
                    move |popover, _, window, cx| {
                        let text = typed.read(cx).value().trim().replace(',', ".");
                        let limit = match text.is_empty() {
                            true => None,
                            false => match text.parse::<f64>() {
                                Ok(limit) if limit >= 0.01 => Some((limit * 100.).round() / 100.),
                                _ => {
                                    wrong.update(cx, |wrong, _| *wrong = true);
                                    cx.notify();
                                    return;
                                }
                            },
                        };
                        wrong.update(cx, |wrong, _| *wrong = false);
                        hub.update(cx, |hub, cx| hub.tell(&session, Do::Limit(limit), cx));
                        popover.dismiss(window, cx);
                    },
                ));
                sheet(&meta, &limits, compact, cx)
                    .child(t("Остановить на сумме"))
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .child(Input::new(&input).aria_label(t("Остановить на сумме"))),
                            )
                            .child("$")
                            .child(set),
                    )
                    .children(failed.then(|| {
                        ui::problem(fill("Введите сумму не меньше {0}", &[&money(0.01)]), cx)
                    }))
                    .into_any_element()
            });
    Some(popover.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn numbers_read_as_in_russian() {
        assert_eq!(count(1234567), "1\u{a0}234\u{a0}567");
        assert_eq!(money(1234.5), "1\u{a0}234,50 $");
        assert_eq!(money(0.004), "< 0,01 $");
        assert_eq!(lasted(3725), "1 ч 2 мин");
        assert_eq!(lasted(65), "1 мин 5 с");
    }
}
