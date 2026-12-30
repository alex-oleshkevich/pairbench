use crate::api::Api;
use crate::bench::Bench;
use crate::theme::{self, palette};
use crate::ui::{self, muted, solid};
use crate::words::t;
use anyhow::Result;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::*;

pub struct Pairing {
    api: Api,
    host: Entity<InputState>,
    code: Entity<InputState>,
    error: SharedString,
    busy: bool,
    _typed: [Subscription; 2],
}

pub fn open(
    api: Api,
    host: String,
    error: String,
    cx: &mut App,
) -> Task<Result<(AnyWindowHandle, Entity<Pairing>)>> {
    let options = crate::window_options(size(px(440.), px(380.)), size(px(360.), px(340.)), cx);
    gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("Pairbench");
        theme::apply(crate::kept_theme(), window, cx);
        cx.new(|cx| Pairing::new(api, host, error, window, cx))
    })
}

/// Closes this window and opens the pairing one, for a key the host no longer takes.
pub fn replace(api: Api, window: &mut Window, cx: &mut Context<Bench>) {
    let host = api.base().to_owned();
    let error = t("Хост больше не знает это устройство").into();
    crate::close_after(open(api, host, error, cx), window, cx);
}

/// The address and the code to pair with. A link of the host carries both.
fn typed(host: &str, code: &str) -> (String, String) {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    match code.split_once("/#pair=") {
        Some((host, code)) => (crate::address(host), code.to_owned()),
        None => (crate::address(host.trim()), code),
    }
}

fn complete(code: &str) -> bool {
    let digits: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    digits.contains("/#pair=") || digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit())
}

impl Pairing {
    fn new(
        api: Api,
        host: String,
        error: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let host = cx.new(|cx| InputState::new(window, cx).default_value(host));
        let code = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&code, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        code.update(cx, |input, cx| input.focus(window, cx));
        let _typed = [&host, &code].map(|input| {
            cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.pair(window, cx);
                }
            })
        });
        Self {
            api,
            host,
            code,
            error: error.into(),
            busy: false,
            _typed,
        }
    }

    fn pair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (host, code) = typed(&self.host.read(cx).value(), &self.code.read(cx).value());
        if self.busy || !complete(&self.code.read(cx).value()) {
            return;
        }
        self.busy = true;
        self.error = "".into();
        let answer = self.api.at(&host, "").pair(&code, &crate::device_name());
        cx.spawn_in(window, async move |this, cx| {
            let key = answer.await.and_then(|key| {
                crate::keep(&host, &key)?;
                Ok(key)
            });
            let _ = this.update_in(cx, |this, window, cx| {
                match key {
                    Ok(key) => {
                        let api = this.api.at(&host, &key);
                        let opened = crate::open_bench(api, key, false, cx);
                        crate::close_after(opened, window, cx);
                    }
                    Err(error) => {
                        this.busy = false;
                        this.error = error.to_string().into();
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Pairing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let about = format!(
            "{} pairbench pair {}",
            t(
                "Введите PIN. Его показывают «Настройки → Устройства» на уже подключённом устройстве или команда"
            ),
            t("на хосте.")
        );
        let error = (!self.error.is_empty()).then(|| ui::problem(self.error.clone(), cx));
        v_flex()
            .size_full()
            .p(px(20.))
            .gap(px(8.))
            .text_size(px(13.))
            .bg(p.surface)
            .text_color(p.ink)
            .child(ui::heading(t("Подключить это устройство")))
            .child(muted(about, cx))
            .child(muted(t("Адрес хоста"), cx))
            .child(Input::new(&self.host).aria_label(t("Адрес хоста")))
            .child(muted(t("PIN или ссылка"), cx))
            .child(Input::new(&self.code).aria_label(t("PIN или ссылка")))
            .children(error)
            .child(
                h_flex().child(
                    solid(
                        "pair",
                        if self.busy {
                            t("Подключаю")
                        } else {
                            t("Подключить")
                        },
                    )
                    .disabled(self.busy || !complete(&self.code.read(cx).value()))
                    .on_click(cx.listener(|this, _, window, cx| this.pair(window, cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_link_carries_the_address_and_the_code() {
        let read = typed("127.0.0.1:4100", " https://bench.example/#pair=abc ");
        assert_eq!(read, ("https://bench.example".into(), "abc".into()));
        let read = typed(" 127.0.0.1:4100 ", "123 456");
        assert_eq!(read, ("http://127.0.0.1:4100".into(), "123456".into()));
        assert!(complete("123 456") && complete("https://bench.example/#pair=abc"));
        assert!(!complete("12345") && !complete("abcdef"));
    }
}
