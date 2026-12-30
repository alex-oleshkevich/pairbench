use super::{line, list, secret_form};
use crate::hub::{Hub, when_done};
use crate::theme::palette;
use crate::ui::{self, ago, icon, muted};
use crate::words::{fill, t};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::vault::{Secret, Skill, Tool};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::rc::Rc;

#[derive(Deserialize)]
pub struct Vault {
    pub tools: BTreeMap<String, Tool>,
    pub skills: BTreeMap<String, Skill>,
    /// Without the values.
    pub secrets: BTreeMap<String, Secret>,
    uses: Vec<Used>,
}

#[derive(Deserialize)]
struct Used {
    secret: String,
    title: Option<String>,
    by: String,
    time: u64,
}

/// What the pages of the vault have in common.
pub struct Listing {
    pub hub: Entity<Hub>,
    pub vault: Option<Rc<Vault>>,
    pub error: String,
    count: usize,
    asked: Option<(&'static str, String)>,
}

pub trait Listed: Sized + 'static {
    fn listing(&mut self) -> &mut Listing;
    fn edit(
        &mut self,
        kind: &'static str,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    );
}

impl Listing {
    pub fn new(hub: Entity<Hub>) -> Self {
        Self {
            hub,
            vault: None,
            error: String::new(),
            count: 0,
            asked: None,
        }
    }

    pub fn load<V: Listed>(view: &mut V, cx: &mut Context<V>) {
        let listing = view.listing();
        listing.count += 1;
        let mine = listing.count;
        let work = listing.hub.read(cx).api.host::<Vault, _>("vault");
        when_done(work, cx, move |view, said, _| {
            let listing = view.listing();
            if mine != listing.count {
                return;
            }
            match said {
                Ok(vault) => {
                    listing.vault = Some(Rc::new(vault));
                    listing.error.clear();
                }
                Err(error) => listing.error = error.to_string(),
            }
        });
    }

    fn remove<V: Listed>(view: &mut V, kind: &'static str, name: String, cx: &mut Context<V>) {
        let listing = view.listing();
        listing.asked = None;
        let what = json!({ "drop": [kind, name] });
        let work = listing.hub.read(cx).api.host::<Value, _>(what);
        when_done(work, cx, |view, said, cx| match said {
            Ok(_) => Self::load(view, cx),
            Err(error) => view.listing().error = error.to_string(),
        });
        cx.notify();
    }

    pub fn actions<V: Listed>(
        &self,
        kind: &'static str,
        name: &str,
        cx: &Context<V>,
    ) -> AnyElement {
        let asked = self
            .asked
            .as_ref()
            .is_some_and(|(k, n)| *k == kind && n == name);
        let own = name.to_owned();
        if asked {
            return h_flex()
                .flex_none()
                .gap(px(8.))
                .child(
                    ui::plain(
                        SharedString::from(format!("yes-{kind}-{name}")),
                        t("Да, удалить"),
                    )
                    .danger()
                    .accessibility_label(fill("Да, удалить {0}", &[&name]))
                    .on_click(
                        cx.listener(move |view, _, _, cx| {
                            Self::remove(view, kind, own.clone(), cx)
                        }),
                    ),
                )
                .child(
                    ui::plain(SharedString::from(format!("no-{kind}-{name}")), t("Отмена"))
                        .on_click(cx.listener(|view: &mut V, _, _, cx| {
                            view.listing().asked = None;
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        let view = cx.entity().downgrade();
        let id = SharedString::from(format!("actions-{kind}-{name}"));
        icon(id, IconName::Ellipsis, t("Действия"), cx)
            .accessibility_label(fill("Действия: {0}", &[&name]))
            .dropdown_menu(move |menu, _, _| {
                let (edit, edited) = (view.clone(), own.clone());
                let (ask, gone) = (view.clone(), own.clone());
                menu.item(
                    PopupMenuItem::new(t("Изменить")).on_click(move |_, window, cx| {
                        let _ =
                            edit.update(cx, |view, cx| view.edit(kind, edited.clone(), window, cx));
                    }),
                )
                .item(
                    PopupMenuItem::new(t("Удалить"))
                        .danger()
                        .on_click(move |_, _, cx| {
                            let _ = ask.update(cx, |view, cx| {
                                view.listing().asked = Some((kind, gone.clone()));
                                cx.notify();
                            });
                        }),
                )
            })
            .into_any_element()
    }
}

pub struct Secrets {
    listing: Listing,
}

impl Listed for Secrets {
    fn listing(&mut self) -> &mut Listing {
        &mut self.listing
    }

    fn edit(&mut self, _: &'static str, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.form(Some(name), window, cx);
    }
}

impl Secrets {
    pub fn new(hub: Entity<Hub>, cx: &mut Context<Self>) -> Self {
        let mut secrets = Self {
            listing: Listing::new(hub),
        };
        Listing::load(&mut secrets, cx);
        secrets
    }

    fn form(&mut self, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(vault) = self.listing.vault.clone() else {
            return;
        };
        let form = secret_form::show(name, Secret::default(), vault, self.listing.hub.clone(), window, cx);
        cx.observe_release(&form, |this, _, cx| Listing::load(this, cx))
            .detach();
    }
}

impl Render for Secrets {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let listing = &self.listing;
        let base = listing.hub.read(cx).api.base();
        let together = ["//localhost", "//127.0.0.1", "//[::1]"]
            .iter()
            .any(|own| base.contains(own));
        let head = h_flex().justify_end().child(
            ui::solid("add-secret", t("Добавить секрет"))
                .disabled(listing.vault.is_none())
                .on_click(cx.listener(|this, _, window, cx| this.form(None, window, cx))),
        );
        let body = v_flex()
            .gap(px(14.))
            .child(head)
            .when(together, |this| {
                this.child(div().text_color(p.warning).child(
                    t("Хост и воркер на одной машине: агент может прочитать базу хоста вместе с секретами."),
                ))
            })
            .children((!listing.error.is_empty()).then(|| ui::problem(listing.error.clone(), cx)));
        let Some(vault) = listing.vault.clone() else {
            return body.children(listing.error.is_empty().then(|| muted(t("Загрузка…"), cx)));
        };
        let secrets: Vec<_> = vault
            .secrets
            .iter()
            .map(|(name, secret)| {
                let how = match secret.give {
                    true => t("Выдаётся агенту после разрешения").to_owned(),
                    false if secret.sites.is_empty() => t("Только для MCP-серверов").to_owned(),
                    false => fill(
                        "Хост подставляет в запросы к {0}",
                        &[&secret.sites.join(", ")],
                    ),
                };
                let about = format!("{how}. {}", secret_form::in_projects(&secret.projects));
                line()
                    .flex_nowrap()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::MEDIUM).child(name.clone()))
                            .child(muted(about, cx)),
                    )
                    .child(listing.actions("secret", name, cx))
            })
            .collect();
        let uses: Vec<_> = vault
            .uses
            .iter()
            .map(|used| {
                let title = used.title.as_deref().map(ui::said_title);
                let title = title.unwrap_or_else(|| t("Сессия удалена").into());
                let by = match used.by.as_str() {
                    "agent" => t("выдан агенту").to_owned(),
                    by => fill("для {0}", &[&by]),
                };
                line()
                    .flex_nowrap()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(used.secret.clone()),
                            )
                            .child(muted(format!("{title}, {by}"), cx)),
                    )
                    .child(muted(ago(used.time), cx))
            })
            .collect();
        let secrets = match secrets.is_empty() {
            true => muted(
                t("Секретов пока нет. Агент попросит нужный сам, или добавьте его заранее."),
                cx,
            ),
            false => list(secrets, cx),
        };
        body.child(secrets).when(!uses.is_empty(), |this| {
            this.child(ui::title(t("Последние обращения")))
                .child(list(uses, cx))
        })
    }
}
