use super::{line, list};
use crate::theme::{self, palette};
use crate::ui::{self, choice, muted};
use crate::words::{is_english, t};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ThemeMode, h_flex, v_flex};
use gpui_kit::*;
use serde_json::json;

pub fn themes() -> [(Option<ThemeMode>, &'static str, &'static str); 3] {
    [
        (None, "", t("Как в системе")),
        (Some(ThemeMode::Light), "light", t("Светлая")),
        (Some(ThemeMode::Dark), "dark", t("Тёмная")),
    ]
}

fn shortcuts() -> [(&'static str, &'static str); 18] {
    [
        ("Ctrl+K", t("Палитра команд")),
        ("Ctrl+B", t("Список сессий")),
        ("Ctrl+J", t("Рабочая зона")),
        ("Alt+N", t("Новая сессия")),
        ("Ctrl+,", t("Настройки")),
        ("Alt+W", t("К сессии, которая ждёт вас")),
        ("Alt+←", t("Назад")),
        ("Ctrl+Q", t("Закрыть окно")),
        ("Enter", t("Отправить")),
        ("Shift+Enter", t("Новая строка")),
        ("Ctrl+Enter", t("Отправить сразу, не дожидаясь конца хода")),
        ("Ctrl+Enter", t("Сохранить замечание к строке")),
        ("↑ ↓", t("Выбор в подсказках, меню и палитре")),
        ("Tab", t("Принять подсказку")),
        ("Esc", t("Закрыть подсказки, меню или окно")),
        ("Shift+Esc", t("Выйти из терминала или эмулятора")),
        ("Ctrl+Shift+C", t("Копировать из терминала")),
        ("Ctrl+Shift+V", t("Вставить в терминал")),
    ]
}

pub struct General {
    theme: &'static str,
    english: bool,
    notify: bool,
    error: String,
}

impl General {
    pub fn new() -> Self {
        let kept = crate::setting("theme");
        let theme = themes()
            .into_iter()
            .find(|(_, id, _)| kept.as_str() == Some(*id));
        let language = crate::setting("language");
        Self {
            theme: theme.map_or("", |(_, id, _)| id),
            english: language.as_str().map_or_else(is_english, |id| id == "en"),
            notify: crate::notify::wanted(),
            error: String::new(),
        }
    }

    fn keep(&mut self, name: &str, value: serde_json::Value, cx: &mut Context<Self>) {
        let kept = crate::set_setting(name, value);
        self.error = kept
            .err()
            .map_or(String::new(), |error| format!("{error:#}"));
        cx.notify();
    }
}

fn about(name: &'static str, text: &'static str, cx: &App) -> Div {
    v_flex()
        .flex_1()
        .min_w(px(200.))
        .child(div().font_weight(FontWeight::MEDIUM).child(name))
        .child(muted(text, cx))
}

impl Render for General {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let themes: Vec<_> = themes()
            .into_iter()
            .map(|(mode, id, name)| {
                choice(name, name, self.theme == id, cx).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.theme = id;
                        this.keep("theme", json!(mode.map(|_| id)), cx);
                        theme::apply(mode, window, cx);
                        window.refresh();
                    },
                ))
            })
            .collect();
        let languages = [
            (
                false,
                "ru",
                "\u{420}\u{443}\u{441}\u{441}\u{43a}\u{438}\u{439}",
            ),
            (true, "en", "English"),
        ]
        .map(|(english, id, name)| {
            choice(id, name, self.english == english, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.english = english;
                    this.keep("language", json!(id), cx);
                },
            ))
        });
        let settings = [
            line()
                .child(about(t("Тема"), t("Меняется сразу на этом устройстве"), cx))
                .child(h_flex().gap(px(2.)).children(themes)),
            line()
                .child(about(t("Язык"), t("Подействует со следующего запуска"), cx))
                .child(h_flex().gap(px(2.)).children(languages)),
            line()
                .child(about(
                    t("Уведомления"),
                    t("Когда агент ждёт вас, закончил или упал, а вы смотрите в другое место"),
                    cx,
                ))
                .child(
                    Switch::new("notify")
                        .checked(self.notify)
                        .accessibility_label(t("Уведомления"))
                        .on_click(cx.listener(|this, on: &bool, _, cx| {
                            this.notify = *on;
                            this.keep("notify", json!(*on), cx);
                        })),
                ),
        ];
        let keys = shortcuts().map(|(key, what)| {
            line()
                .min_h(px(30.))
                .py(px(3.))
                .child(div().flex_1().child(what))
                .child(
                    div()
                        .font_family("JetBrains Mono")
                        .text_size(ui::SMALL)
                        .child(key),
                )
                .text_color(palette(cx).ink)
        });
        v_flex()
            .gap(px(14.))
            .child(list(settings, cx))
            .children((!self.error.is_empty()).then(|| ui::problem(self.error.clone(), cx)))
            .child(ui::title(t("Клавиши")))
            .child(list(keys, cx))
    }
}
