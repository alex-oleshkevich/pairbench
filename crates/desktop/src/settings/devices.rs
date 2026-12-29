use super::{connect, line, list};
use crate::hub::{Hub, when_done};
use crate::ui::{self, ago, muted, since};
use crate::words::{fill, t};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::*;
use pairbench::host::api::Key;
use pairbench::wire::Kind;
use serde_json::{Value, json};

/// The keys of one kind and the revoking of them.
pub struct Keys {
    pub hub: Entity<Hub>,
    pub kind: Kind,
    pub list: Option<Vec<Key>>,
    pub error: String,
    count: usize,
    asked: Option<String>,
    busy: bool,
    failed: Option<(String, String)>,
}

pub trait Keyed: Sized + 'static {
    fn keys(&mut self) -> &mut Keys;
}

impl Keys {
    pub fn new(hub: Entity<Hub>, kind: Kind) -> Self {
        Self {
            hub,
            kind,
            list: None,
            error: String::new(),
            count: 0,
            asked: None,
            busy: false,
            failed: None,
        }
    }

    pub fn load<V: Keyed>(view: &mut V, cx: &mut Context<V>) {
        let keys = view.keys();
        keys.count += 1;
        let mine = keys.count;
        let work = keys.hub.read(cx).api.host::<Vec<Key>, _>("keys");
        when_done(work, cx, move |view, said, _| {
            let keys = view.keys();
            if mine != keys.count {
                return;
            }
            match said {
                Ok(mut all) => {
                    all.retain(|key| key.kind == keys.kind);
                    keys.list = Some(all);
                    keys.error.clear();
                }
                Err(error) => keys.error = error.to_string(),
            }
        });
    }

    fn revoke<V: Keyed>(view: &mut V, id: String, cx: &mut Context<V>) {
        let keys = view.keys();
        keys.busy = true;
        keys.failed = None;
        let work = keys
            .hub
            .read(cx)
            .api
            .host::<Value, _>(json!({ "revoke": id }));
        when_done(work, cx, move |view, said, cx| {
            let keys = view.keys();
            keys.busy = false;
            match said {
                Ok(_) => {
                    keys.asked = None;
                    Self::load(view, cx);
                }
                Err(error) => keys.failed = Some((id, error.to_string())),
            }
        });
        cx.notify();
    }

    pub fn revoke_buttons<V: Keyed>(&self, id: &str, name: &str, cx: &Context<V>) -> Div {
        let row = h_flex().flex_wrap().gap(px(8.));
        let failed = self.failed.as_ref().filter(|(failed, _)| failed == id);
        let row = if self.asked.as_deref() == Some(id) {
            let own = id.to_owned();
            row.child(div().text_size(ui::SMALL).child(t("Он потеряет доступ.")))
                .child(
                    ui::plain(SharedString::from(format!("yes-{id}")), t("Да, отключить"))
                        .danger()
                        .disabled(self.busy)
                        .accessibility_label(fill("Да, отключить {0}", &[&name]))
                        .on_click(
                            cx.listener(move |view, _, _, cx| Self::revoke(view, own.clone(), cx)),
                        ),
                )
                .child(
                    ui::plain(SharedString::from(format!("no-{id}")), t("Отмена")).on_click(
                        cx.listener(|view: &mut V, _, _, cx| {
                            view.keys().asked = None;
                            cx.notify();
                        }),
                    ),
                )
        } else {
            let own = id.to_owned();
            row.child(
                ui::plain(SharedString::from(format!("revoke-{id}")), t("Отключить"))
                    .accessibility_label(fill("Отключить {0}", &[&name]))
                    .on_click(cx.listener(move |view: &mut V, _, _, cx| {
                        view.keys().asked = Some(own.clone());
                        cx.notify();
                    })),
            )
        };
        row.children(failed.map(|(_, error)| ui::problem(error.clone(), cx)))
    }
}

pub struct Devices {
    keys: Keys,
}

impl Keyed for Devices {
    fn keys(&mut self) -> &mut Keys {
        &mut self.keys
    }
}

impl Devices {
    pub fn new(hub: Entity<Hub>, cx: &mut Context<Self>) -> Self {
        let mut devices = Self {
            keys: Keys::new(hub, Kind::Client),
        };
        Keys::load(&mut devices, cx);
        devices
    }
}

impl Render for Devices {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let keys = &self.keys;
        let body = match &keys.list {
            Some(all) if !all.is_empty() => {
                let rows: Vec<_> = all
                    .iter()
                    .map(|key| {
                        let seen = match ago(key.seen).as_str() {
                            _ if key.own => t("Это устройство").to_owned(),
                            seen if seen == t("сейчас") => t("На связи сейчас").to_owned(),
                            _ => fill("Было на связи: {0}", &[&since(key.seen)]),
                        };
                        line()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(160.))
                                    .child(div().truncate().child(key.name.clone()))
                                    .child(muted(seen, cx)),
                            )
                            .child(keys.revoke_buttons(&key.id, &key.name, cx))
                    })
                    .collect();
                Some(list(rows, cx))
            }
            Some(_) => Some(muted(t("Других устройств нет"), cx)),
            None => keys.error.is_empty().then(|| muted(t("Загружаю"), cx)),
        };
        v_flex()
            .gap(px(14.))
            .child(
                h_flex().justify_end().child(
                    ui::solid("add-device", t("Подключить устройство")).on_click(
                        cx.listener(|this, _, window, cx| connect::open(this, window, cx)),
                    ),
                ),
            )
            .children((!keys.error.is_empty()).then(|| ui::problem(keys.error.clone(), cx)))
            .children(body)
    }
}
