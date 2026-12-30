use super::devices::{Keyed, Keys};
use super::trees::Trees;
use super::{connect, line, list};
use crate::hub::{Hub, Told};
use crate::theme::palette;
use crate::ui::{self, muted, since};
use crate::words::{fill, t};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use pairbench::wire::Kind;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

pub struct Workers {
    keys: Keys,
    trees: BTreeMap<String, Entity<Trees>>,
    /// The worker whose removal waits for a yes.
    forgetting: Option<String>,
    failed: Option<(String, String)>,
    _told: Subscription,
}

impl Keyed for Workers {
    fn keys(&mut self) -> &mut Keys {
        &mut self.keys
    }
}

impl Workers {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _told = cx.subscribe_in(&hub, window, |this, _, told: &Told, window, cx| {
            if matches!(told, Told::List) {
                this.sync(window, cx);
                cx.notify();
            }
        });
        let mut workers = Self {
            keys: Keys::new(hub, Kind::Worker),
            trees: BTreeMap::new(),
            forgetting: None,
            failed: None,
            _told,
        };
        workers.sync(window, cx);
        Keys::load(&mut workers, cx);
        workers
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.keys.hub.clone();
        let online: Vec<String> = {
            let workers = hub.read(cx).workers.values();
            workers
                .filter(|w| w.online)
                .map(|w| w.name.clone())
                .collect()
        };
        self.trees.retain(|name, _| online.contains(name));
        for name in online {
            self.trees
                .entry(name.clone())
                .or_insert_with(|| cx.new(|cx| Trees::new(name, hub.clone(), window, cx)));
        }
    }
}

impl Workers {
    fn forget(&mut self, name: String, cx: &mut Context<Self>) {
        (self.forgetting, self.failed) = (None, None);
        let api = self.keys.hub.read(cx).api.clone();
        let keys = self.keys.list.as_deref().unwrap_or_default();
        let keys: Vec<String> = keys
            .iter()
            .filter(|key| key.name == name)
            .map(|key| key.id.clone())
            .collect();
        let forgotten = name.clone();
        cx.spawn(async move |this, cx| {
            let work = async {
                for key in keys {
                    api.host::<Value, _>(json!({ "revoke": key })).await?;
                }
                let mut left = 10;
                loop {
                    match api.host::<Value, _>(json!({ "forget": forgotten })).await {
                        Ok(_) => return anyhow::Ok(()),
                        Err(error) if left == 0 => return Err(error),
                        Err(_) => left -= 1,
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                }
            };
            let done = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = done {
                    this.failed = Some((name, error.to_string()));
                }
                Keys::load(this, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn forget_buttons(&self, name: &str, cx: &mut Context<Self>) -> Div {
        let row = h_flex().flex_wrap().gap(px(8.));
        let own = name.to_owned();
        let row = if self.forgetting.as_deref() == Some(name) {
            let words = t("Доступ будет закрыт, его сессии пропадут из списка");
            row.child(div().text_size(ui::SMALL).child(words))
                .child(
                    ui::plain(SharedString::from(format!("gone-{name}")), t("Да, убрать"))
                        .danger()
                        .accessibility_label(fill("Да, убрать {0}", &[&name]))
                        .on_click(cx.listener(move |this, _, _, cx| this.forget(own.clone(), cx))),
                )
                .child(
                    ui::plain(SharedString::from(format!("keep-{name}")), t("Отмена")).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.forgetting = None;
                            cx.notify();
                        }),
                    ),
                )
        } else {
            row.child(
                ui::plain(SharedString::from(format!("forget-{name}")), t("Убрать"))
                    .accessibility_label(fill("Убрать {0}", &[&name]))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.forgetting = Some(own.clone());
                        cx.notify();
                    })),
            )
        };
        let failed = self.failed.as_ref().filter(|(failed, _)| failed == name);
        row.children(failed.map(|(_, error)| ui::problem(error.clone(), cx)))
    }
}

impl Render for Workers {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let keys = &self.keys;
        let all = keys.list.as_deref().unwrap_or_default();
        let workers = &keys.hub.read(cx).workers;
        let mut names: Vec<String> = workers.keys().cloned().collect();
        for key in all {
            if !names.contains(&key.name) {
                names.push(key.name.clone());
            }
        }
        let found: Vec<_> = names
            .into_iter()
            .map(|name| {
                let worker = workers.get(&name).cloned();
                (name, worker)
            })
            .collect();
        let mut removing: BTreeMap<String, Div> = found
            .iter()
            .filter(|(name, worker)| {
                let offline = worker.as_ref().is_some_and(|w| !w.online);
                offline || all.iter().any(|key| key.name == *name)
            })
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>()
            .into_iter()
            .map(|name| (name.clone(), self.forget_buttons(&name, cx)))
            .collect();
        let sections: Vec<_> = found
            .into_iter()
            .map(|(name, worker)| {
                let own: Vec<_> = all.iter().filter(|key| key.name == name).collect();
                let online = worker.as_ref().is_some_and(|w| w.online);
                let state = match own.first() {
                    _ if online => t("На связи").to_owned(),
                    Some(key) => fill("Не на связи, был: {0}", &[&since(key.seen)]),
                    None => t("Не на связи").to_owned(),
                };
                let agents = worker.map(|w| w.agents).unwrap_or_default();
                let agents: Vec<_> = agents
                    .iter()
                    .map(|a| {
                        let installed = if a.installed {
                            t("установлен")
                        } else {
                            t("не установлен")
                        };
                        format!("{}: {installed}", a.name)
                    })
                    .collect();
                let about = v_flex()
                    .flex_1()
                    .min_w(px(200.))
                    .child(ui::title(name.clone()).truncate())
                    .child(muted(state, cx).text_color(if online { p.muted } else { p.warning }))
                    .children((!agents.is_empty()).then(|| muted(agents.join(", "), cx)));
                let head = line().child(about).children(removing.remove(&name));
                v_flex()
                    .gap(px(8.))
                    .child(list([head], cx))
                    .children(self.trees.get(&name).cloned())
            })
            .collect();
        let empty = sections.is_empty();
        v_flex()
            .gap(px(14.))
            .child(
                h_flex().justify_end().child(
                    ui::solid("add-worker", t("Подключить воркер")).on_click(
                        cx.listener(|this, _, window, cx| connect::open(this, window, cx)),
                    ),
                ),
            )
            .children((!keys.error.is_empty()).then(|| ui::problem(keys.error.clone(), cx)))
            .children(sections)
            .children(empty.then(|| muted(t("Воркеров пока нет."), cx)))
    }
}
