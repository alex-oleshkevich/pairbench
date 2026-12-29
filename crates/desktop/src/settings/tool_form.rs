use super::field;
use super::secret_form::{boxes, project_boxes};
use super::secrets::Vault;
use crate::hub::Hub;
use crate::ui::{self, choice, icon, muted, quiet};
use crate::words::{fill, t};
use gpui_kit::assets::IconName;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::vault::{Skill, Tool};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

pub(super) fn show(
    kind: &'static str,
    old: Option<String>,
    project: Option<PathBuf>,
    vault: Rc<Vault>,
    hub: Entity<Hub>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ToolForm> {
    let title = match (&old, kind) {
        (None, _) if project.is_some() => t("Добавить сервер"),
        (None, _) => t("Добавить"),
        (Some(_), "tool") => t("Изменить сервер"),
        _ => t("Изменить скилл"),
    };
    let fresh = old.is_none();
    let form = cx.new(|cx| ToolForm::new(kind, old, project, vault, hub, window, cx));
    let id = super::dialog(title, 560., form.clone(), window, cx);
    form.update(cx, |form, cx| {
        form.dialog = Some(id);
        if fresh {
            form.name.update(cx, |input, cx| input.focus(window, cx));
        }
    });
    form
}

struct Pair {
    id: usize,
    key: Entity<InputState>,
    value: Entity<InputState>,
}

pub(super) struct ToolForm {
    hub: Entity<Hub>,
    vault: Rc<Vault>,
    old: Option<String>,
    kind: &'static str,
    name: Entity<InputState>,
    target: Entity<InputState>,
    pairs: Vec<Pair>,
    ids: usize,
    about: Entity<InputState>,
    text: Entity<TextareaState>,
    projects: Vec<PathBuf>,
    /// Of a server. A skill without projects is in all of them.
    only: bool,
    for_project: bool,
    wrong: String,
    busy: bool,
    dialog: Option<DialogId>,
    _typed: [Subscription; 4],
}

/// The name, the description and the rest of a pasted `SKILL.md`.
fn front(text: &str) -> Option<(Option<String>, Option<String>, String)> {
    let mut lines = text.split_inclusive('\n');
    let first = lines.next()?;
    if first.trim_end_matches(['\r', '\n']) != "---" {
        return None;
    }
    let mut head = Vec::new();
    let mut length = first.len();
    loop {
        let line = lines.next()?;
        length += line.len();
        if line.trim_end() == "---" {
            break;
        }
        head.push(line.trim_end());
    }
    let field = |key: &str| {
        let at = head.iter().position(|line| {
            line.strip_prefix(key)
                .is_some_and(|rest| rest.starts_with(':'))
        })?;
        let first = head[at][key.len() + 1..].trim();
        let first = first
            .trim_start_matches(['>', '|'])
            .trim_start_matches(['+', '-']);
        let more = head[at + 1..]
            .iter()
            .take_while(|line| line.starts_with([' ', '\t']));
        let words: Vec<&str> = std::iter::once(&first)
            .chain(more)
            .flat_map(|line| line.split_whitespace())
            .collect();
        let value = words.join(" ");
        let quoted = ['"', '\'']
            .into_iter()
            .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote));
        Some(quoted.unwrap_or(&value).to_owned())
    };
    let (name, about) = (field("name"), field("description"));
    if name.is_none() && about.is_none() {
        return None;
    }
    let rest = text[length..].trim_start_matches(['\r', '\n']);
    Some((name, about, rest.to_owned()))
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out
}

fn line_input(
    text: String,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<ToolForm>,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(text)
    })
}

impl ToolForm {
    fn new(
        kind: &'static str,
        old: Option<String>,
        project: Option<PathBuf>,
        vault: Rc<Vault>,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = old.clone().unwrap_or_default();
        let tool = vault
            .tools
            .get(&name)
            .filter(|_| kind == "tool")
            .cloned()
            .unwrap_or_default();
        let skill = vault
            .skills
            .get(&name)
            .filter(|_| kind == "skill")
            .cloned()
            .unwrap_or_default();
        let values = if tool.url.is_empty() {
            &tool.env
        } else {
            &tool.headers
        };
        let values: Vec<_> = values.clone().into_iter().collect();
        let target = if tool.url.is_empty() {
            tool.command
        } else {
            tool.url
        };
        let only = old.is_none() || tool.unassigned || !tool.projects.is_empty();
        let for_project = project.is_some();
        let mut projects = if kind == "tool" {
            tool.projects
        } else {
            skill.projects
        };
        projects.extend(project);
        let name = line_input(name, "", window, cx);
        let target = line_input(target, "https://mcp.sentry.dev/mcp", window, cx);
        let about = line_input(skill.about, "", window, cx);
        let text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(9, 18)
                .placeholder(t("Можно вставить SKILL.md целиком"))
                .default_value(skill.text)
        });
        let changed = |this: &mut Self,
                       _: &Entity<InputState>,
                       event: &InputEvent,
                       window: &mut Window,
                       cx: &mut Context<Self>| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.save(window, cx),
            _ => {}
        };
        let _typed = [
            cx.subscribe_in(&name, window, changed),
            cx.subscribe_in(&target, window, changed),
            cx.subscribe_in(&about, window, changed),
            cx.subscribe_in(&text, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.pasted(window, cx);
                    cx.notify();
                }
            }),
        ];
        let mut form = Self {
            hub,
            vault,
            old,
            kind,
            name,
            target,
            pairs: Vec::new(),
            ids: 0,
            about,
            text,
            projects,
            only,
            for_project,
            wrong: String::new(),
            busy: false,
            dialog: None,
            _typed,
        };
        for (key, value) in values {
            form.add_pair(key, value, window, cx);
        }
        form
    }

    fn add_pair(
        &mut self,
        key: String,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ids += 1;
        let key = line_input(key, "", window, cx);
        let value = line_input(value, "", window, cx);
        self.pairs.push(Pair {
            id: self.ids,
            key,
            value,
        });
    }

    fn pasted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, about, rest)) = front(&self.text.read(cx).value()) else {
            return;
        };
        if let Some(name) = name.filter(|name| !name.is_empty() && self.old.is_none()) {
            self.name
                .update(cx, |input, cx| input.set_value(slug(&name), window, cx));
        }
        if let Some(about) = about.filter(|about| !about.is_empty()) {
            self.about
                .update(cx, |input, cx| input.set_value(about, window, cx));
        }
        self.text
            .update(cx, |input, cx| input.set_value(rest, window, cx));
    }

    fn web(&self, cx: &App) -> bool {
        let target = self.target.read(cx).value().trim().to_ascii_lowercase();
        target.starts_with("http://") || target.starts_with("https://")
    }

    fn complete(&self, cx: &App) -> bool {
        let filled = |input: &Entity<InputState>| !input.read(cx).value().is_empty();
        filled(&self.name)
            && match self.kind {
                "tool" => filled(&self.target),
                _ => filled(&self.about) && !self.text.read(cx).value().is_empty(),
            }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.complete(cx) {
            return;
        }
        let name = self.name.read(cx).value().to_string();
        let target = self.target.read(cx).value().trim().to_owned();
        let web = self.web(cx);
        let taken = match self.kind {
            "tool" => self.vault.tools.contains_key(&name),
            _ => self.vault.skills.contains_key(&name),
        };
        let address = target
            .split_once("://")
            .is_some_and(|(scheme, _)| !scheme.contains(' '));
        let allowed = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        let wrong = if self.old.is_none() && !name.chars().all(allowed) {
            Some(t("Латинские буквы, цифры, _ и -"))
        } else if self.old.is_none() && taken {
            Some(t("Такое имя уже есть."))
        } else if self.kind == "tool" && !web && address {
            Some(t("Адрес начинается с http:// или https://."))
        } else {
            None
        };
        if let Some(wrong) = wrong {
            self.wrong = wrong.into();
            return cx.notify();
        }
        self.busy = true;
        self.wrong.clear();
        let projects = self.projects.clone();
        let what = if self.kind == "skill" {
            let skill = Skill {
                about: self.about.read(cx).value().trim().to_owned(),
                text: self.text.read(cx).value().to_string(),
                projects,
            };
            json!({ "set_skill": [name, skill] })
        } else {
            let pairs: BTreeMap<String, String> = self
                .pairs
                .iter()
                .filter_map(|pair| {
                    let key = pair.key.read(cx).value().trim().to_owned();
                    (!key.is_empty()).then(|| (key, pair.value.read(cx).value().to_string()))
                })
                .collect();
            let mut tool = Tool {
                unassigned: self.only && projects.is_empty(),
                projects,
                ..Tool::default()
            };
            if web {
                (tool.url, tool.headers) = (target, pairs);
            } else {
                (tool.command, tool.env) = (target, pairs);
            }
            json!({ "set_tool": [name, tool] })
        };
        let work = self.hub.read(cx).api.host::<Value, _>(what);
        cx.spawn_in(window, async move |this, cx| {
            let said = work.await;
            let _ = this.update_in(cx, |this, window, cx| match said {
                Ok(_) => {
                    if let Some(id) = this.dialog {
                        window.close_dialog_by_id(id, cx);
                    }
                }
                Err(error) => {
                    this.busy = false;
                    this.wrong = error.to_string();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn reach(&self, cx: &Context<Self>) -> Div {
        let empty = self.projects.is_empty();
        v_flex()
            .gap(px(4.))
            .child(div().font_weight(FontWeight::MEDIUM).child(t("Проекты")))
            .child(
                Radio::new("everywhere")
                    .label(t("Во всех проектах"))
                    .checked(!self.only)
                    .on_change(cx.listener(|this, _, _, cx| {
                        this.only = false;
                        this.projects.clear();
                        cx.notify();
                    })),
            )
            .child(
                Radio::new("only")
                    .label(t("Только в выбранных"))
                    .checked(self.only)
                    .on_change(cx.listener(|this, _, _, cx| {
                        this.only = true;
                        cx.notify();
                    })),
            )
            .when(self.only, |this| {
                this.child(
                    boxes(
                        &self.projects,
                        &self.hub,
                        |this: &mut Self| &mut this.projects,
                        cx,
                    )
                    .pl(px(24.)),
                )
            })
            .when(self.only && empty, |this| {
                let none = t("Сервер останется в пуле, агенты его не увидят");
                this.child(muted(none, cx).pl(px(24.)))
            })
    }

    fn pairs(&self, cx: &Context<Self>) -> Div {
        let web = self.web(cx);
        let secrets: Vec<String> = self.vault.secrets.keys().cloned().collect();
        let rows = self.pairs.iter().enumerate().map(|(n, pair)| {
            let id = pair.id;
            let insert = (!secrets.is_empty()).then(|| {
                let (value, secrets) = (pair.value.clone(), secrets.clone());
                quiet(("secret", id), cx)
                    .label(t("Секрет"))
                    .accessibility_label(fill("Вставить секрет в значение {0}", &[&(n + 1)]))
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, _| {
                        for secret in &secrets {
                            let (value, secret) = (value.clone(), secret.clone());
                            menu = menu.item(PopupMenuItem::new(secret.clone()).on_click(
                                move |_, window, cx| {
                                    value.update(cx, |input, cx| {
                                        let text = format!("{}${{secret:{secret}}}", input.value());
                                        input.set_value(text, window, cx);
                                    })
                                },
                            ));
                        }
                        menu
                    })
            });
            h_flex()
                .w_full()
                .gap(px(6.))
                .child(
                    div().w(px(150.)).flex_none().child(
                        Input::new(&pair.key)
                            .font_family("JetBrains Mono")
                            .aria_label(fill("Имя {0}", &[&(n + 1)])),
                    ),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&pair.value)
                            .font_family("JetBrains Mono")
                            .aria_label(fill("Значение {0}", &[&(n + 1)])),
                    ),
                )
                .children(insert)
                .child(
                    icon(("drop-pair", id), IconName::X, t("Убрать строку"), cx)
                        .accessibility_label(fill("Убрать строку {0}", &[&(n + 1)]))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pairs.retain(|pair| pair.id != id);
                            cx.notify();
                        })),
                )
        });
        let title = if web {
            t("Заголовки")
        } else {
            t("Переменные окружения")
        };
        let add = if web {
            t("Добавить заголовок")
        } else {
            t("Добавить переменную")
        };
        v_flex()
            .gap(px(6.))
            .items_start()
            .child(div().font_weight(FontWeight::MEDIUM).child(title))
            .children(rows)
            .child(
                ui::plain("add-pair", add).on_click(cx.listener(|this, _, window, cx| {
                    this.add_pair(String::new(), String::new(), window, cx);
                    cx.notify();
                })),
            )
    }
}

impl Render for ToolForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kinds =
            (self.old.is_none() && !self.for_project).then(|| {
                h_flex().gap(px(2.)).children(
                    [("tool", t("MCP-сервер")), ("skill", t("Скилл"))].map(|(kind, label)| {
                        choice(kind, label, self.kind == kind, cx).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.kind = kind;
                                cx.notify();
                            },
                        ))
                    }),
                )
            });
        let save = if self.old.is_none() {
            t("Добавить")
        } else {
            t("Сохранить")
        };
        let body = v_flex()
            .gap(px(12.))
            .pb(px(4.))
            .children(kinds)
            .child(field(
                t("Название"),
                Input::new(&self.name)
                    .readonly(self.old.is_some())
                    .aria_label(t("Название")),
            ));
        body.map(|body| match self.kind {
            "tool" => body
                .child(field(
                    t("Адрес или команда запуска"),
                    Input::new(&self.target)
                        .font_family("JetBrains Mono")
                        .aria_label(t("Адрес или команда запуска")),
                ))
                .child(self.pairs(cx))
                .child(self.reach(cx)),
            _ => body
                .child(field(
                    t("Когда нужен"),
                    Input::new(&self.about).aria_label(t("Когда нужен")),
                ))
                .child(field(
                    t("Текст"),
                    Textarea::new(&self.text)
                        .font_family("JetBrains Mono")
                        .aria_label(t("Текст")),
                ))
                .child(project_boxes(
                    &self.projects,
                    &self.hub,
                    |this: &mut Self| &mut this.projects,
                    cx,
                )),
        })
        .children((!self.wrong.is_empty()).then(|| ui::problem(self.wrong.clone(), cx)))
        .child(
            h_flex().child(
                ui::solid("save", save)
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
    fn a_pasted_skill_is_taken_apart() {
        let text = "---\nname: My skill\ndescription: >\n  Does a thing\n  well.\n---\n\nBody\n";
        let (name, about, rest) = front(text).unwrap();
        assert_eq!(name.as_deref(), Some("My skill"));
        assert_eq!(about.as_deref(), Some("Does a thing well."));
        assert_eq!(rest, "Body\n");
        assert_eq!(slug("My  skill!"), "My-skill-");
        assert_eq!(front("---\ntitle: x\n---\n"), None);
        assert_eq!(front("plain"), None);
    }
}
