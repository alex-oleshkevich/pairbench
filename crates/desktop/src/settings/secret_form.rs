use super::field;
use super::secrets::Vault;
use crate::hub::Hub;
use crate::keys;
use crate::ui::{self, folder_name, muted, project_name};
use crate::words::{fill, t};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::vault::{Secret, is_for};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::rc::Rc;

pub fn in_projects(projects: &[PathBuf]) -> String {
    let names: Vec<_> = projects.iter().map(|dir| folder_name(dir)).collect();
    match names.is_empty() {
        true => t("Проекты: все").into(),
        false => fill("Проекты: {0}", &[&names.join(", ")]),
    }
}

fn known(chosen: &[PathBuf], hub: &Entity<Hub>, cx: &App) -> Vec<PathBuf> {
    let workers = hub.read(cx).workers.values();
    let mut all: Vec<PathBuf> = Vec::new();
    for dir in workers.flat_map(|w| &w.projects).chain(chosen) {
        if !all.contains(dir) {
            all.push(dir.clone());
        }
    }
    all
}

pub fn boxes<V: 'static>(
    chosen: &[PathBuf],
    hub: &Entity<Hub>,
    own: fn(&mut V) -> &mut Vec<PathBuf>,
    cx: &Context<V>,
) -> Div {
    let boxes = known(chosen, hub, cx).into_iter().map(|dir| {
        let full = dir.display().to_string();
        let mut owners = hub.read(cx).workers.values();
        let worker = owners.find(|w| w.projects.contains(&dir));
        let worker = worker.map_or(String::new(), |w| w.name.clone());
        let name = project_name(&dir, &worker, hub.read(cx).workers.values());
        Checkbox::new(SharedString::from(full.clone()))
            .label(name)
            .tooltip(full)
            .checked(chosen.contains(&dir))
            .on_click(cx.listener(move |view: &mut V, on: &bool, _, cx| {
                let chosen = own(view);
                chosen.retain(|other| *other != dir);
                if *on {
                    chosen.push(dir.clone());
                }
                cx.notify();
            }))
    });
    h_flex().flex_wrap().gap(px(14.)).children(boxes)
}

pub fn project_boxes<V: 'static>(
    chosen: &[PathBuf],
    hub: &Entity<Hub>,
    own: fn(&mut V) -> &mut Vec<PathBuf>,
    cx: &Context<V>,
) -> Div {
    let only = !chosen.is_empty();
    let first = known(chosen, hub, cx).into_iter().next();
    v_flex()
        .gap(px(4.))
        .child(div().font_weight(FontWeight::MEDIUM).child(t("Проекты")))
        .child(
            Radio::new("everywhere")
                .label(t("Во всех проектах"))
                .checked(!only)
                .on_change(cx.listener(move |view: &mut V, _: &bool, _, cx| {
                    own(view).clear();
                    cx.notify();
                })),
        )
        .child(
            Radio::new("only")
                .label(t("Только в выбранных"))
                .checked(only)
                .on_change(cx.listener(move |view: &mut V, _: &bool, _, cx| {
                    let chosen = own(view);
                    if chosen.is_empty() {
                        chosen.extend(first.clone());
                    }
                    cx.notify();
                })),
        )
        .when(only, |this| {
            this.child(boxes(chosen, hub, own, cx).pl(px(24.)))
        })
}

/// What the form of a new secret begins with.
pub fn given(value: String, site: &str, project: Option<PathBuf>) -> Secret {
    Secret {
        value,
        sites: vec![site.to_owned()]
            .into_iter()
            .filter(|site| !site.is_empty())
            .collect(),
        header: keys::about(site).0.into(),
        give: site.is_empty(),
        projects: project.into_iter().collect(),
    }
}

/// `name` is of a secret to change, or of one to add under this name.
pub fn open(
    name: Option<String>,
    given: Secret,
    hub: Entity<Hub>,
    window: &mut Window,
    cx: &mut App,
) {
    let work = hub.read(cx).api.host::<Vault, _>("vault");
    window
        .spawn(cx, async move |cx| {
            let said = work.await;
            let _ = cx.update(|window, cx| match said {
                Ok(vault) => {
                    let old = name.as_ref().and_then(|name| vault.secrets.get(name));
                    let asker = given.projects.first();
                    if let (Some(name), Some(old), Some(project)) = (&name, old, asker)
                        && !is_for(&old.projects, project)
                    {
                        let words = fill(
                            "Секрет {0} уже есть у других проектов. Добавьте этот проект в настройках секретов или отклоните запрос.",
                            &[name],
                        );
                        return hub.update(cx, |hub, cx| hub.problem(words, cx));
                    }
                    drop(show(name, given, Rc::new(vault), hub, window, cx))
                }
                Err(error) => hub.update(cx, |hub, cx| hub.problem(error.to_string(), cx)),
            });
        })
        .detach();
}

pub(super) fn show(
    name: Option<String>,
    given: Secret,
    vault: Rc<Vault>,
    hub: Entity<Hub>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SecretForm> {
    let fixed = name
        .as_ref()
        .is_some_and(|name| vault.secrets.contains_key(name));
    let form = cx.new(|cx| SecretForm::new(name, given, vault, hub, window, cx));
    let title = if fixed {
        t("Изменить секрет")
    } else {
        t("Добавить секрет")
    };
    let id = super::dialog(title, 560., form.clone(), window, cx);
    form.update(cx, |form, cx| {
        form.dialog = Some(id);
        let first = if fixed || !form.name.read(cx).value().is_empty() {
            &form.value
        } else {
            &form.name
        };
        first.update(cx, |input, cx| input.focus(window, cx));
    });
    form
}

pub(super) struct SecretForm {
    hub: Entity<Hub>,
    vault: Rc<Vault>,
    fixed: bool,
    name: Entity<InputState>,
    value: Entity<InputState>,
    sites: Entity<InputState>,
    header: Entity<InputState>,
    give: bool,
    projects: Vec<PathBuf>,
    error: String,
    busy: bool,
    dialog: Option<DialogId>,
    _typed: [Subscription; 4],
}

impl SecretForm {
    fn new(
        name: Option<String>,
        given: Secret,
        vault: Rc<Vault>,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let old = name.as_ref().and_then(|name| vault.secrets.get(name));
        let fixed = old.is_some();
        let value = if fixed {
            String::new()
        } else {
            given.value.clone()
        };
        let old = old.cloned().unwrap_or(given);
        let called = name.unwrap_or_default();
        let empty = if fixed {
            t("Пусто — оставить старое")
        } else {
            ""
        };
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("SENTRY_TOKEN")
                .default_value(called)
        });
        let value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(empty)
                .masked(true)
                .default_value(value)
        });
        let sites = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("sentry.io, api.github.com")
                .default_value(old.sites.join(", "))
        });
        let header = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Authorization: Bearer {}")
                .default_value(old.header)
        });
        let _typed = [&name, &value, &sites, &header].map(|input| {
            cx.subscribe_in(
                input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    _ => {}
                },
            )
        });
        Self {
            hub,
            vault,
            fixed,
            name,
            value,
            sites,
            header,
            give: old.give,
            projects: old.projects,
            error: String::new(),
            busy: false,
            dialog: None,
            _typed,
        }
    }

    fn complete(&self, cx: &App) -> bool {
        !self.name.read(cx).value().is_empty()
            && (self.fixed || !self.value.read(cx).value().is_empty())
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.complete(cx) {
            return;
        }
        let name = self.name.read(cx).value().to_string();
        let value = self.value.read(cx).value().to_string();
        let header = self.header.read(cx).value().trim().to_owned();
        let sites: Vec<String> = self
            .sites
            .read(cx)
            .value()
            .split(',')
            .filter_map(site)
            .collect();
        let give = self.give;
        let wrong = if !self.fixed && !is_name(&name) {
            Some(t("Заглавные латинские буквы, цифры и _"))
        } else if !self.fixed && self.vault.secrets.contains_key(&name) {
            Some(t("Такое имя уже есть."))
        } else if !give && !header.is_empty() && !(header.contains(':') && header.contains("{}")) {
            Some(t("Заголовок пишется как «X-Api-Key: {}»."))
        } else {
            None
        };
        if let Some(wrong) = wrong {
            self.error = wrong.into();
            return cx.notify();
        }
        self.busy = true;
        self.error.clear();
        let secret = Secret {
            value,
            sites: if give { Vec::new() } else { sites },
            header: if give { String::new() } else { header },
            give,
            projects: self.projects.clone(),
        };
        let what = match self.fixed {
            true => json!({ "set_secret": [name, secret] }),
            false => json!({ "add_secret": [name, secret, false] }),
        };
        let work = self.hub.read(cx).api.host::<Value, _>(what);
        cx.spawn_in(window, async move |this, cx| {
            let said = work.await;
            let _ = this.update_in(cx, |this, window, cx| match said {
                Ok(Value::Bool(false)) => {
                    this.busy = false;
                    this.error = t("Такое имя уже есть.").into();
                    cx.notify();
                }
                Ok(_) => {
                    if let Some(id) = this.dialog {
                        window.close_dialog_by_id(id, cx);
                    }
                }
                Err(error) => {
                    this.busy = false;
                    this.error = error.to_string();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

fn is_name(name: &str) -> bool {
    name.chars()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn site(typed: &str) -> Option<String> {
    let site = typed.trim();
    let site = site
        .strip_prefix("https://")
        .or_else(|| site.strip_prefix("http://"))
        .unwrap_or(site);
    let site = site.split('/').next().unwrap_or_default();
    (!site.is_empty()).then(|| site.to_owned())
}

impl Render for SecretForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let how = |id: &'static str, give: bool, name: &'static str, about: &'static str| {
            v_flex()
                .child(
                    Radio::new(id)
                        .label(name)
                        .checked(self.give == give)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.give = give;
                            cx.notify();
                        })),
                )
                .child(muted(about, cx).pl(px(24.)))
        };
        v_flex()
            .gap(px(12.))
            .pb(px(4.))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_start()
                    .gap(px(12.))
                    .child(
                        field(
                            t("Название"),
                            Input::new(&self.name)
                                .readonly(self.fixed)
                                .font_family("JetBrains Mono")
                                .aria_label(t("Название")),
                        )
                        .flex_1()
                        .min_w(px(200.)),
                    )
                    .child(
                        field(
                            t("Значение"),
                            Input::new(&self.value).aria_label(t("Значение")),
                        )
                        .flex_1()
                        .min_w(px(200.)),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("Как использовать")),
                    )
                    .child(how(
                        "by-host",
                        false,
                        t("Подставляет хост"),
                        t("Агент значение не увидит. Работает для HTTP и MCP"),
                    ))
                    .child(how(
                        "by-agent",
                        true,
                        t("Выдавать агенту с разрешения"),
                        t("Для паролей базы и файлов .env"),
                    )),
            )
            .when(!self.give, |this| {
                this.child(
                    h_flex()
                        .flex_wrap()
                        .items_start()
                        .gap(px(12.))
                        .child(
                            field(
                                t("Только для сайтов"),
                                Input::new(&self.sites).aria_label(t("Только для сайтов")),
                            )
                            .flex_1()
                            .min_w(px(200.)),
                        )
                        .child(
                            field(
                                t("Заголовок, если нужен"),
                                Input::new(&self.header)
                                    .font_family("JetBrains Mono")
                                    .aria_label(t("Заголовок, если нужен")),
                            )
                            .flex_1()
                            .min_w(px(200.)),
                        ),
                )
            })
            .child(project_boxes(
                &self.projects,
                &self.hub,
                |this: &mut Self| &mut this.projects,
                cx,
            ))
            .children((!self.error.is_empty()).then(|| ui::problem(self.error.clone(), cx)))
            .child(
                h_flex().child(
                    ui::solid("save", t("Сохранить"))
                        .disabled(self.busy || !self.complete(cx))
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn sites_lose_scheme_and_path() {
        assert_eq!(
            site(" https://sentry.io/api/0 ").as_deref(),
            Some("sentry.io")
        );
        assert_eq!(site("api.github.com").as_deref(), Some("api.github.com"));
        assert_eq!(site("  "), None);
        assert!(is_name("SENTRY_TOKEN") && !is_name("token"));
    }
}
