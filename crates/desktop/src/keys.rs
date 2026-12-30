use crate::hub::Hub;
use crate::session_menu::two_lines;
use crate::settings::secrets::Vault;
use crate::theme::palette;
use crate::ui::{self, icon, quiet, visible};
use crate::words::{fill, t};
use gpui_kit::assets::IconName;
use gpui_kit::component::h_flex;
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::vault::{Secret, is_for};
use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

#[derive(Deserialize)]
struct Shape {
    name: String,
    pattern: String,
    #[serde(default)]
    site: String,
    #[serde(default)]
    header: String,
    #[serde(default)]
    page: String,
}

#[derive(Deserialize)]
struct Table {
    shapes: Vec<Shape>,
    line: String,
    secret: String,
    address: String,
    sample: String,
    public: String,
}

struct Rules {
    shapes: Vec<(Regex, Shape)>,
    line: Regex,
    secret: Regex,
    address: Regex,
    sample: Regex,
    public: Regex,
    before: Regex,
}

static RULES: LazyLock<Rules> = LazyLock::new(|| {
    let words = include_str!("../../../words/keys.json");
    let table: Table = serde_json::from_str(words).expect("our own file");
    let plain = |pattern: &str| Regex::new(pattern).expect("our own file");
    let shapes = table.shapes.into_iter();
    Rules {
        shapes: shapes.map(|shape| (plain(&shape.pattern), shape)).collect(),
        line: RegexBuilder::new(&table.line)
            .multi_line(true)
            .crlf(true)
            .build()
            .expect("our own file"),
        secret: plain(&table.secret),
        address: plain(&table.address),
        sample: RegexBuilder::new(&table.sample)
            .case_insensitive(true)
            .build()
            .expect("our own file"),
        public: plain(&table.public),
        before: plain(r#"(?:^|[^A-Za-z0-9_])([A-Z][A-Z0-9_]{1,63})["']?[ \t]*[:=][ \t]*["']?$"#),
    }
});

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Key {
    pub name: String,
    pub value: String,
    pub site: String,
    header: String,
}

/// The header for this site and the page where its keys are made.
pub fn about(site: &str) -> (&'static str, &'static str) {
    let own = RULES.shapes.iter().map(|(_, shape)| shape);
    let own = own.filter(|shape| !site.is_empty() && shape.site == site);
    let best = own.max_by_key(|shape| !shape.page.is_empty());
    best.map_or(("", ""), |shape| (&shape.header, &shape.page))
}

fn mention(name: &str) -> String {
    format!("@secret:{name}")
}

/// Where a text names secrets.
pub fn mentions(text: &str) -> Vec<std::ops::Range<usize>> {
    let starts = text
        .match_indices("@secret:")
        .map(|(at, word)| (at, at + word.len()));
    let whole = starts.map(|(at, from)| {
        let rest = &text[from..];
        let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && !"-_".contains(c));
        at..from + end.unwrap_or(rest.len())
    });
    whole
        .filter(|range| range.len() > "@secret:".len())
        .collect()
}

fn renamed(text: &str, name: &str, by: &str) -> String {
    let own = mention(name);
    let mut text = text.to_owned();
    for range in mentions(&text.clone()).into_iter().rev() {
        if text[range.clone()] == own {
            text.replace_range(range, by);
        }
    }
    text
}

fn names(text: &str, name: &str) -> bool {
    let own = mention(name);
    mentions(text).into_iter().any(|range| text[range] == own)
}

fn free(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut next = name.to_owned();
    let mut n = 2;
    while taken(&next) {
        next = format!("{name}_{n}");
        n += 1;
    }
    next
}

/// Takes the keys out of a text and leaves their names there.
fn take(text: &str, known: &[(String, String)]) -> (String, Vec<Key>) {
    let rules = &*RULES;
    let mut found: Vec<(usize, Key)> = Vec::new();
    let mut add = |at: usize, key: Key| {
        let end = at + key.value.len();
        if !found
            .iter()
            .any(|(old, had)| at < old + had.value.len() && *old < end)
        {
            found.push((at, key));
        }
    };
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    for (pattern, shape) in &rules.shapes {
        for all in pattern.captures_iter(text) {
            let whole = all.get(0).expect("the match itself");
            if text[..whole.start()].ends_with(word) || text[whole.end()..].starts_with(word) {
                continue;
            }
            // Such as ghp_xxxx in a manual.
            let same = |body: &str| body.chars().all(|c| body.starts_with(c));
            if all.get(1).is_some_and(|body| same(body.as_str())) {
                continue;
            }
            let line = text[..whole.start()]
                .rsplit('\n')
                .next()
                .unwrap_or_default();
            let own = rules.before.captures(line).map(|own| own[1].to_owned());
            if own.as_deref().is_some_and(|own| rules.public.is_match(own)) {
                continue;
            }
            let key = Key {
                name: own.unwrap_or_else(|| shape.name.clone()),
                value: whole.as_str().into(),
                site: shape.site.clone(),
                header: shape.header.clone(),
            };
            add(whole.start(), key);
        }
    }
    for all in rules.line.captures_iter(text) {
        let value = (2..5).find_map(|quoted| all.get(quoted));
        let (name, value) = (&all[1], value.expect("one of them in every match"));
        let own = value.as_str();
        let says = rules.secret.is_match(name)
            && !rules.public.is_match(name)
            && own.contains(|c: char| c.is_ascii_alphabetic())
            && own.contains(|c: char| c.is_ascii_digit())
            && !rules.sample.is_match(own);
        if says || rules.address.is_match(own) {
            let key = Key {
                name: name.into(),
                value: own.into(),
                ..Key::default()
            };
            add(value.start(), key);
        }
    }
    found.sort_by_key(|(at, _)| *at);
    let mut all = known.to_vec();
    let (mut done, mut from, mut keys) = (String::new(), 0, vec![]);
    for (at, mut key) in found {
        let end = at + key.value.len();
        let same = all.iter().find(|(_, value)| *value == key.value);
        let name = match same {
            Some((name, _)) => name.clone(),
            None => {
                let name = free(&key.name, |name| all.iter().any(|(own, _)| own == name));
                all.push((name.clone(), key.value.clone()));
                key.name.clone_from(&name);
                keys.push(key);
                name
            }
        };
        done += &text[from..at];
        done += &mention(&name);
        from = end;
    }
    (done + &text[from..], keys)
}

/// A pasted key that waits for its message.
#[derive(Clone)]
struct Held {
    key: Key,
    secret: Secret,
    /// The vault had it already when it was pasted, or has it since.
    saved: bool,
    /// It takes the place of the secret of this name when the message goes.
    replace: bool,
    /// The secret that has its name now.
    taken: Option<Secret>,
}

impl Held {
    fn new(key: Key) -> Self {
        let secret = how(&key, key.site.is_empty());
        Self {
            key,
            secret,
            saved: false,
            replace: false,
            taken: None,
        }
    }
}

fn how(key: &Key, give: bool) -> Secret {
    Secret {
        give,
        sites: if give { vec![] } else { vec![key.site.clone()] },
        header: if give {
            String::new()
        } else {
            key.header.clone()
        },
        ..Secret::default()
    }
}

/// By session, or under an empty name for a new one, so that they outlive the page.
#[derive(Default)]
struct AllHeld(HashMap<String, Vec<Held>>);

impl Global for AllHeld {}

type Secrets = BTreeMap<String, Secret>;

pub struct Keys {
    owner: String,
    hub: Entity<Hub>,
    input: Entity<TextareaState>,
    pub project: Option<PathBuf>,
    storing: bool,
    error: Option<String>,
}

impl Keys {
    pub fn new(
        owner: String,
        hub: Entity<Hub>,
        input: Entity<TextareaState>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        cx.observe_global::<AllHeld>(|_, cx| cx.notify()).detach();
        cx.default_global::<AllHeld>();
        Self {
            owner,
            hub,
            input,
            project: None,
            storing: false,
            error: None,
        }
    }

    fn all<'a>(&self, cx: &'a mut App) -> &'a mut Vec<Held> {
        let all = &mut cx.default_global::<AllHeld>().0;
        all.entry(self.owner.clone()).or_default()
    }

    /// What the person chooses for a key. Not while the message is on its way.
    fn choose(&self, name: &str, cx: &mut App, change: impl FnOnce(&mut Held)) {
        if !self.storing {
            self.change(name, cx, change);
        }
    }

    fn change(&self, name: &str, cx: &mut App, change: impl FnOnce(&mut Held)) {
        let found = self.all(cx).iter_mut().find(|held| held.key.name == name);
        found.map(change);
    }

    fn shown(&self, cx: &App) -> Vec<Held> {
        let text = self.input.read(cx).value();
        let all = cx.try_global::<AllHeld>();
        let own = all.and_then(|all| all.0.get(&self.owner));
        let own = own.into_iter().flatten();
        own.filter(|held| names(&text, &held.key.name))
            .cloned()
            .collect()
    }

    pub fn any(&self, cx: &App) -> bool {
        !self.shown(cx).is_empty()
    }

    /// The text with names in place of the keys. Nothing if there is no key in it.
    pub fn swap(&self, text: &str, cx: &mut App) -> Option<String> {
        let there = self.input.read(cx).value();
        let all = self.all(cx);
        // One that is gone from the box stays for an undo, unless the vault has it.
        all.retain(|held| !held.saved || names(&there, &held.key.name));
        let known: Vec<_> = all
            .iter()
            .map(|held| (held.key.name.clone(), held.key.value.clone()))
            .collect();
        let (next, keys) = take(text, &known);
        all.extend(keys.into_iter().map(Held::new));
        (next != text).then_some(next)
    }

    pub fn forget(&self, name: &str, cx: &mut App) {
        self.all(cx).retain(|held| held.key.name != name);
    }

    /// The key if this is only the name of one that the box does not have yet.
    pub fn only(&self, text: &str, cx: &mut App) -> Option<Key> {
        let there = self.input.read(cx).value();
        let all = self.all(cx).iter();
        let mut found = all.filter(|held| {
            mention(&held.key.name) == text.trim() && !names(&there, &held.key.name)
        });
        found.next().map(|held| held.key.clone())
    }

    pub fn paste(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.replace(text, window, cx));
        let look = self.look(cx);
        cx.spawn(async move |_, _| look.await).detach();
    }

    /// Finds out whose names are taken.
    fn look(&self, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let unknown = |held: &Held| !held.saved && !held.replace;
        if !self.shown(cx).iter().any(unknown) {
            return Task::ready(Ok(()));
        }
        let vault = self.hub.read(cx).api.host::<Vault, _>("vault");
        cx.spawn(async move |this, cx| {
            let secrets = vault.await.map_err(|error| error.to_string())?.secrets;
            let waiting = this.read_with(cx, |this, cx| {
                let shown = this.shown(cx).into_iter();
                shown.filter(unknown).collect::<Vec<_>>()
            });
            for held in waiting.unwrap_or_default() {
                let name = held.key.name;
                let old = secrets.get(&name).cloned();
                let same = match old.is_some() {
                    true => {
                        let what = json!({ "same_secret": [name, held.key.value] });
                        let ask = this
                            .read_with(cx, |this, cx| this.hub.read(cx).api.host::<bool, _>(what));
                        match ask {
                            // An older host does not know this question.
                            Ok(ask) => ask.await.unwrap_or(false),
                            Err(_) => return Err(String::new()),
                        }
                    }
                    false => false,
                };
                let _ = this.update(cx, |this, cx| {
                    let usable = old.as_ref().is_some_and(|old| this.usable(old));
                    this.change(&name, cx, |held| match old {
                        Some(_) if same && usable => (held.saved, held.taken) = (true, None),
                        old => held.taken = old,
                    });
                });
            }
            Ok(())
        })
    }

    fn usable(&self, secret: &Secret) -> bool {
        let project = self.project.as_deref().unwrap_or(Path::new(""));
        is_for(&secret.projects, project)
    }

    /// Puts the keys of the message into the vault. False if that did not work or the person has
    /// to choose, which is shown.
    pub fn store(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        self.error = None;
        let shown = self.shown(cx);
        let Some(project) = self.project.clone() else {
            return Task::ready(shown.is_empty());
        };
        let all = shown.iter().map(|held| {
            let secret = Secret {
                value: held.key.value.clone(),
                projects: vec![project.clone()],
                ..held.secret.clone()
            };
            (&held.key.name, secret, held.replace)
        });
        let what = json!({ "add_secrets": all.collect::<Vec<_>>() });
        let work = self.hub.read(cx).api.host::<Vec<String>, _>(what);
        self.storing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let said = work.await;
            let look = this.update(cx, |this, cx| {
                this.storing = false;
                let taken = match said {
                    Ok(taken) => taken,
                    Err(error) => {
                        this.error = Some(error.to_string());
                        cx.notify();
                        return None;
                    }
                };
                for held in shown {
                    let own = taken.contains(&held.key.name);
                    if own || taken.is_empty() {
                        this.change(&held.key.name, cx, |held| {
                            (held.saved, held.replace, held.taken) = (!own, false, None);
                        });
                    }
                }
                Some((taken.is_empty(), this.look(cx)))
            });
            let Ok(Some((done, look))) = look else {
                return false;
            };
            if !done && let Err(error) = look.await {
                let _ = this.update(cx, |this, cx| {
                    this.error = Some(error);
                    cx.notify();
                });
            }
            done
        })
    }

    /// Leaves only the keys that a text names.
    pub fn release(&self, text: &str, cx: &mut App) {
        self.all(cx).retain(|held| names(text, &held.key.name));
    }

    fn write(&self, text: String, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |input, cx| {
            let end = text.len();
            input.replace_all(text, window, cx);
            input.set_selected_range(end..end, cx);
            input.focus(window, cx);
        });
    }

    fn put(&self, name: &str, by: &str, window: &mut Window, cx: &mut App) {
        if self.storing {
            return;
        }
        let text = renamed(&self.input.read(cx).value(), name, by);
        self.forget(name, cx);
        self.write(text, window, cx);
    }

    fn rename(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let vault = self.hub.read(cx).api.host::<Vault, _>("vault");
        cx.spawn_in(window, async move |this, cx| {
            let vault = vault.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let secrets: Secrets = match vault {
                    Ok(vault) => vault.secrets,
                    Err(error) => {
                        this.error = Some(error.to_string());
                        return cx.notify();
                    }
                };
                if this.storing {
                    return;
                }
                let all = this.all(cx);
                let next = free(&name, |name| {
                    secrets.contains_key(name) || all.iter().any(|held| held.key.name == name)
                });
                this.change(&name, cx, |held| {
                    held.key.name.clone_from(&next);
                    held.taken = None;
                });
                let text = renamed(&this.input.read(cx).value(), &name, &mention(&next));
                this.write(text, window, cx);
            });
        })
        .detach();
    }

    fn chip(&self, held: &Held, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let (name, secret) = (held.key.name.clone(), &held.secret);
        let reader = match (secret.give, secret.sites.is_empty()) {
            (true, _) => t("агент увидит, если разрешите").to_owned(),
            (_, false) => fill("только для {0}", &[&visible(&secret.sites.join(", "))]),
            _ => t("только для MCP-серверов").to_owned(),
        };
        let about = match (held.saved, held.replace) {
            (true, _) => t("уже сохранён").to_owned(),
            (_, true) => fill("{0}, заменит старый", &[&reader]),
            _ => reader.clone(),
        };
        let (this, own) = (cx.weak_entity(), held.clone());
        let menu = quiet(SharedString::from(format!("key-{name}")), cx)
            .icon(IconName::Lock)
            .accessibility_label(fill("Секрет {0}: {1}", &[&name, &reader]))
            .child(
                h_flex()
                    .gap(px(6.))
                    .text_size(ui::SMALL)
                    .child(div().text_color(p.ink).child(name.clone()))
                    .child(about),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let (name, key) = (own.key.name.clone(), own.key.clone());
                let start: Vec<char> = key.value.chars().rev().take(4).collect();
                let end: String = start.into_iter().rev().collect();
                let choose = |give: bool| {
                    let (this, key) = (this.clone(), key.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |this, cx| {
                            this.choose(&key.name, cx, |held| held.secret = how(&key, give))
                        });
                    }
                };
                let raw = this.clone();
                menu.label(fill(
                    "Заканчивается на {0}",
                    &[&format!("…{}", visible(&end))],
                ))
                .when(!own.saved && own.taken.is_none(), |menu| {
                    menu.when(!key.site.is_empty(), |menu| {
                        let words = fill("Агент значение не увидит. Только для {0}", &[&key.site]);
                        let item = two_lines(t("Подставляет хост"), words);
                        menu.item(item.checked(!own.secret.give).on_click(choose(false)))
                    })
                    .item(
                        two_lines(
                            t("Выдавать агенту с разрешения"),
                            t("Для паролей базы и файлов .env"),
                        )
                        .checked(own.secret.give)
                        .on_click(choose(true)),
                    )
                    .separator()
                })
                .item(
                    two_lines(t("Вставить как текст"), t("Ключ останется в разговоре"))
                        .danger()
                        .on_click(move |_, window, cx| {
                            let _ =
                                raw.update(cx, |this, cx| this.put(&name, &key.value, window, cx));
                        }),
                )
            });
        let gone = name.clone();
        h_flex()
            .border_1()
            .border_color(match held.taken {
                Some(_) => p.warning,
                None => p.line,
            })
            .rounded(px(5.))
            .child(menu)
            .child(
                icon(
                    SharedString::from(format!("drop-key-{name}")),
                    IconName::X,
                    t("Убрать"),
                    cx,
                )
                .on_click(cx.listener(move |this, _, window, cx| this.put(&gone, "", window, cx))),
            )
    }

    fn conflict(&self, held: &Held, cx: &mut Context<Self>) -> Div {
        // What other projects use is changed in the settings.
        let old = held.taken.as_ref().map(|old| old.projects.as_slice());
        let can = old.is_some_and(|old| matches!(old, [own] if Some(own) == self.project.as_ref()));
        let name = held.key.name.clone();
        let words = match can {
            true => fill("Секрет {0} уже есть, значение другое.", &[&name]),
            false => fill("Секрет {0} уже есть у других проектов.", &[&name]),
        };
        let own = name.clone();
        let other = quiet(SharedString::from(format!("rename-key-{name}")), cx);
        h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(8.))
            .text_size(ui::SMALL)
            .text_color(palette(cx).warning)
            .child(div().flex_auto().min_w_0().child(words))
            .when(can, |row| {
                let replace = quiet(SharedString::from(format!("replace-key-{name}")), cx);
                row.child(replace.label(t("Заменить")).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.choose(&own, cx, |held| {
                            (held.replace, held.taken) = (true, None);
                        });
                        this.input.update(cx, |input, cx| input.focus(window, cx));
                    },
                )))
            })
            .child(other.label(t("Сохранить под другим именем")).on_click(
                cx.listener(move |this, _, window, cx| this.rename(name.clone(), window, cx)),
            ))
    }
}

impl Render for Keys {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.shown(cx);
        let chips: Vec<_> = shown.iter().map(|held| self.chip(held, cx)).collect();
        let taken = shown.iter().filter(|held| held.taken.is_some());
        let conflicts: Vec<_> = taken.map(|held| self.conflict(held, cx)).collect();
        let error = self.error.clone().filter(|_| !shown.is_empty());
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .when(!chips.is_empty(), |this| {
                this.child(h_flex().w_full().flex_wrap().gap(px(6.)).children(chips))
            })
            .children(conflicts)
            .children(error.map(|error| ui::problem(error, cx).text_size(ui::SMALL)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Case {
        text: String,
        out: Option<String>,
        #[serde(default)]
        keys: Vec<String>,
    }

    fn chars(count: usize) -> String {
        "aB3dE5gH7jK9mN1pQ2rS4tU6vW8xY0z".repeat(3)[..count].into()
    }

    #[::core::prelude::v1::test]
    fn keys_leave_their_names_in_a_pasted_text() {
        let own = [
            (
                "{openrouter}",
                format!("sk-or-v1-{}", "0123456789abcdef".repeat(4)),
            ),
            ("{github}", format!("ghp_{}", chars(36))),
            ("{github2}", format!("ghp_9{}", chars(35))),
            ("{groq}", format!("gsk_{}", chars(52))),
            ("{google}", format!("AIza{}", chars(35))),
        ];
        let cases = include_str!("../../../web/tests/keys.json");
        for case in serde_json::from_str::<Vec<Case>>(cases).unwrap() {
            let filled = own.iter().fold(case.text.clone(), |text, (name, value)| {
                text.replace(name, value)
            });
            let (text, keys) = take(&filled, &[]);
            assert_eq!(text, case.out.unwrap_or(filled), "{}", case.text);
            let keys: Vec<_> = keys
                .iter()
                .map(|k| format!("{} {}", k.name, k.site))
                .collect();
            assert_eq!(keys, case.keys, "{}", case.text);
        }
        let known = [("OWN".to_owned(), own[1].1.clone())];
        assert_eq!(take(&own[1].1, &known), ("@secret:OWN".into(), vec![]));
    }

    #[::core::prelude::v1::test]
    fn a_name_is_told_from_a_longer_one() {
        assert!(!names("@secret:KEY_2", "KEY"));
        assert_eq!(
            renamed("(@secret:KEY) @secret:KEY_2", "KEY", "x"),
            "(x) @secret:KEY_2"
        );
        assert_eq!(free("KEY", |name| name != "KEY_3"), "KEY_3");
    }
}
