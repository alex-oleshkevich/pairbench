use super::devices::{Keyed, Keys};
use crate::hub::{Hub, when_done};
use crate::theme::palette;
use crate::ui::{self, muted};
use crate::words::{fill, t};
use debil_core::store::now;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use pairbench::wire::Kind;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

#[derive(Deserialize)]
struct Offer {
    pin: String,
    code: String,
    until: u64,
    url: String,
    link: String,
    qr: Option<String>,
}

struct Connect {
    hub: Entity<Hub>,
    kind: Kind,
    offer: Option<Offer>,
    qr: Option<Arc<Image>>,
    error: String,
    busy: bool,
    copied: &'static str,
    _tick: Task<()>,
}

pub fn open<V: Keyed>(view: &mut V, window: &mut Window, cx: &mut Context<V>) {
    let (hub, kind) = (view.keys().hub.clone(), view.keys().kind);
    let connect = cx.new(|cx| Connect::new(hub, kind, cx));
    cx.observe_release(&connect, |view, _, cx| Keys::load(view, cx))
        .detach();
    let title = match kind {
        Kind::Client => t("Подключить устройство"),
        Kind::Worker => t("Подключить воркер"),
    };
    super::dialog(title, 560., connect, window, cx);
}

impl Connect {
    fn new(hub: Entity<Hub>, kind: Kind, cx: &mut Context<Self>) -> Self {
        let _tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        let mut connect = Self {
            hub,
            kind,
            offer: None,
            qr: None,
            error: String::new(),
            busy: false,
            copied: "",
            _tick,
        };
        connect.get(cx);
        connect
    }

    fn get(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.error.clear();
        self.copied = "";
        let work = self
            .hub
            .read(cx)
            .api
            .host::<Offer, _>(json!({ "offer": self.kind }));
        when_done(work, cx, |this, said, _| {
            this.busy = false;
            match said {
                Ok(offer) => {
                    // The picture has only a viewBox and would be drawn tiny and then stretched.
                    this.qr = offer.qr.as_ref().map(|svg| {
                        let sized = svg.replacen("<svg ", r#"<svg width="420" height="420" "#, 1);
                        Arc::new(Image::from_bytes(ImageFormat::Svg, sized.into_bytes()))
                    });
                    this.offer = Some(offer);
                }
                Err(error) => this.error = error.to_string(),
            }
        });
        cx.notify();
    }

    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = t("Скопировано");
        cx.notify();
    }
}

impl Render for Connect {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let offer = self.offer.as_ref().filter(|offer| offer.until > now());
        let body = match offer {
            Some(offer) => {
                let left = offer.until.saturating_sub(now());
                let time = format!("{}:{:02}", left / 60, left % 60);
                match self.kind {
                    Kind::Client => {
                        let pin = offer.pin.split_at_checked(3);
                        let pin = pin.map_or(offer.pin.clone(), |(a, b)| format!("{a} {b}"));
                        let link = offer.link.clone();
                        v_flex()
                            .gap(px(12.))
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .justify_center()
                                    .gap(px(20.))
                                    .children(self.qr.clone().map(|qr| {
                                        div()
                                            .p(px(6.))
                                            .bg(white())
                                            .rounded(px(5.))
                                            .child(img(qr).size(px(140.)))
                                    }))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w(px(220.))
                                            .items_start()
                                            .gap(px(8.))
                                            .child(t(
                                                "Наведите камеру телефона на код или введите PIN:",
                                            ))
                                            .child(
                                                div()
                                                    .font_family("JetBrains Mono")
                                                    .text_size(px(28.))
                                                    .child(pin),
                                            )
                                            .child(div().w_full().child(offer.link.clone()))
                                            .child(
                                                ui::plain("copy", t("Скопировать ссылку"))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.copy(link.clone(), cx)
                                                        },
                                                    )),
                                            ),
                                    ),
                            )
                            .child(muted(
                                format!(
                                    "{} {}",
                                    fill("Код действует ещё {0}, для одного устройства.", &[&time]),
                                    self.copied
                                ),
                                cx,
                            ))
                    }
                    Kind::Worker => {
                        let url = match offer.url.strip_prefix("http") {
                            Some(rest) => format!("ws{rest}"),
                            None => offer.url.clone(),
                        };
                        let command =
                            format!("pairbench worker --host {url} --code {}", offer.code);
                        let own = command.clone();
                        v_flex()
                            .gap(px(12.))
                            .child(t("Выполните на машине, где будут работать агенты:"))
                            .child(
                                div()
                                    .w_full()
                                    .px(px(14.))
                                    .py(px(12.))
                                    .rounded(px(7.))
                                    .bg(p.bg)
                                    .font_family("JetBrains Mono")
                                    .text_size(ui::SMALL)
                                    .child(command),
                            )
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap(px(8.))
                                    .child(ui::solid("copy", t("Скопировать")).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.copy(own.clone(), cx)
                                        }),
                                    ))
                                    .child(muted(
                                        format!(
                                            "{} {}",
                                            fill("Код одноразовый, действует ещё {0}.", &[&time]),
                                            self.copied
                                        ),
                                        cx,
                                    )),
                            )
                    }
                }
            }
            None if self.busy => v_flex().child(muted(t("Получаю код"), cx)),
            None => v_flex().child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        ui::solid("again", t("Получить новый код"))
                            .on_click(cx.listener(|this, _, _, cx| this.get(cx))),
                    )
                    .children(
                        self.error
                            .is_empty()
                            .then(|| muted(t("Старый код истёк."), cx)),
                    ),
            ),
        };
        v_flex()
            .gap(px(12.))
            .pb(px(4.))
            .child(body)
            .children((!self.error.is_empty()).then(|| ui::problem(self.error.clone(), cx)))
    }
}
