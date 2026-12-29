use crate::api::Api;
use crate::hub::{Hub, Told, Want};
use crate::screen;
use crate::theme::palette;
use crate::ui::{self, blank, folder_name, icon, muted, plain, solid, symbol};
use crate::words::{fill, t};
use debil_core::event::Prompt;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::sources::{About, Sources};
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// A line of the tree.
#[derive(Debug, PartialEq)]
struct Node {
    depth: usize,
    /// Of a folder or a file, from the root of the project.
    path: String,
    folder: bool,
}

#[derive(Default)]
struct Folder<'a> {
    folders: BTreeMap<&'a str, Folder<'a>>,
    files: Vec<&'a str>,
}

impl Folder<'_> {
    fn flatten(&self, above: &str, depth: usize, folded: &HashSet<String>, out: &mut Vec<Node>) {
        for (name, folder) in &self.folders {
            let path = format!("{above}{name}");
            let open = !folded.contains(&path);
            let below = format!("{path}/");
            out.push(Node {
                depth,
                path,
                folder: true,
            });
            if open {
                folder.flatten(&below, depth + 1, folded, out);
            }
        }
        out.extend(self.files.iter().map(|file| Node {
            depth,
            path: (*file).into(),
            folder: false,
        }));
    }
}

/// The files whose path has every word of the query, folders first.
fn tree(paths: &[String], query: &str, folded: &HashSet<String>) -> Vec<Node> {
    let words: Vec<String> = query
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let mut root = Folder::default();
    for path in paths {
        let lower = path.to_lowercase();
        if !words.iter().all(|word| lower.contains(word)) {
            continue;
        }
        let mut at = &mut root;
        if let Some((folders, _)) = path.rsplit_once('/') {
            for name in folders.split('/') {
                at = at.folders.entry(name).or_default();
            }
        }
        at.files.push(path);
    }
    let mut out = Vec::new();
    root.flatten("", 0, folded, &mut out);
    out
}

fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let (mut out, mut at) = (Vec::with_capacity(bytes.len()), 0);
    while at < bytes.len() {
        let hex = bytes.get(at + 1..at + 3).filter(|_| bytes[at] == b'%');
        let hex = hex.and_then(|hex| std::str::from_utf8(hex).ok());
        match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The document a link of another one leads to.
fn linked(from: &str, to: &str) -> Option<String> {
    let scheme = to.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    let name = decoded(&to[..to.find(['#', '?']).unwrap_or(to.len())]);
    if scheme || !name.to_ascii_lowercase().ends_with(".md") {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    if !name.starts_with('/') {
        parts.extend(from.split('/'));
        parts.pop();
    }
    for part in name.split('/') {
        match part {
            ".." => {
                parts.pop();
            }
            "" | "." => {}
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

pub struct Docs {
    worker: String,
    dir: PathBuf,
    hub: Entity<Hub>,
    off: bool,
    paths: Option<Vec<String>>,
    list_error: String,
    query: Entity<InputState>,
    folded: HashSet<String>,
    nodes: Vec<Node>,
    path: Option<String>,
    text: Option<SharedString>,
    error: String,
    asked: u64,
    starting: bool,
    start_error: String,
    _subscriptions: Vec<Subscription>,
}

impl Docs {
    pub fn new(
        worker: String,
        project: PathBuf,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("Найти документ")));
        let _subscriptions = vec![
            cx.subscribe(&hub, |_, _, told, cx| {
                if matches!(told, Told::List) {
                    cx.notify();
                }
            }),
            cx.subscribe(&query, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.flatten(cx);
                }
            }),
        ];
        let mut this = Self {
            worker,
            dir: project,
            hub,
            off: false,
            paths: None,
            list_error: String::new(),
            query,
            folded: HashSet::new(),
            nodes: Vec::new(),
            path: None,
            text: None,
            error: String::new(),
            asked: 0,
            starting: false,
            start_error: String::new(),
            _subscriptions,
        };
        let sources = this.about::<Sources>(About::Sources(None), cx);
        screen::then(sources, window, cx, |this, done, _, _| {
            this.off = done.is_ok_and(|sources| sources.docs.is_none());
        });
        this.load(window, cx);
        if let Some(path) = screen::kept(&this.key(), cx) {
            this.show(path, window, cx);
        }
        this
    }

    fn key(&self) -> String {
        screen::key("doc", &self.worker, &self.dir)
    }

    fn api(&self, cx: &App) -> Api {
        self.hub.read(cx).api.clone()
    }

    fn about<T: DeserializeOwned + Send + 'static>(
        &self,
        what: About,
        cx: &App,
    ) -> impl Future<Output = anyhow::Result<T>> + use<T> {
        self.api(cx)
            .project::<T>(&self.worker, self.dir.clone(), what)
    }

    fn flatten(&mut self, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value();
        self.nodes = tree(
            self.paths.as_deref().unwrap_or_default(),
            &query,
            &self.folded,
        );
        cx.notify();
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list_error.clear();
        let work = self.about::<Vec<String>>(About::Docs, cx);
        screen::then(work, window, cx, |this, done, _, cx| match done {
            Ok(paths) => {
                this.paths = Some(paths);
                this.flatten(cx);
            }
            Err(error) => this.list_error = error.to_string(),
        });
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        self.asked += 1;
        let mine = self.asked;
        self.error.clear();
        let work = self.about::<String>(About::Doc(path.into()), cx);
        screen::then(work, window, cx, move |this, done, _, _| {
            if mine != this.asked {
                return;
            }
            match done {
                Ok(text) => this.text = Some(text.into()),
                Err(error) => this.error = error.to_string(),
            }
        });
    }

    fn show(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        screen::keep(&self.key(), Some(path.clone()), cx);
        self.path = Some(path);
        self.text = None;
        self.start_error.clear();
        self.read(window, cx);
        cx.notify();
    }

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = &self.path else { return };
        if self.starting {
            return;
        }
        let prompt = Prompt {
            text: fill(
                "Прочитай @{0}. Вопрос напишу следующим сообщением.",
                &[&path],
            ),
            ..Default::default()
        };
        self.starting = true;
        self.start_error.clear();
        let started = screen::start(
            &self.hub,
            &self.worker,
            &self.dir,
            prompt,
            window,
            cx,
            |this, error| {
                this.starting = false;
                this.start_error = error.unwrap_or_default();
            },
        );
        if let Err(error) = started {
            self.starting = false;
            self.start_error = error;
        }
        cx.notify();
    }

    fn line(&self, at: usize, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let node = self.nodes.get(at)?;
        let (path, folder) = (node.path.clone(), node.folder);
        let name = ui::visible(&folder_name(Path::new(&path)));
        let open = !self.folded.contains(&path);
        let mark = match (folder, open) {
            (true, true) => IconName::ChevronDown,
            (true, false) => IconName::ChevronRight,
            _ => IconName::File,
        };
        let on = !folder && self.path.as_ref() == Some(&path);
        let tip = ui::visible(&path);
        let row = ui::reachable(ui::row(("node", at), on, cx), cx)
            .w_full()
            .h(px(26.))
            .pl(px(8. + 12. * node.depth as f32))
            .role(Role::Button)
            .aria_label(name.clone())
            .when(folder, |this| this.aria_expanded(open))
            .tooltip(ui::tip(tip))
            .child(symbol(mark, cx))
            .child(div().flex_1().min_w_0().truncate().child(name));
        Some(row.on_click(cx.listener(move |this, _, window, cx| {
            if !folder {
                return this.show(path.clone(), window, cx);
            }
            if !this.folded.remove(&path) {
                this.folded.insert(path.clone());
            }
            this.flatten(cx);
        })))
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let list = v_flex().size_full().px(px(6.)).pb(px(6.));
        if self.off {
            let settings =
                plain("sources", t("Настроить")).on_click(cx.listener(|this, _, _, cx| {
                    this.hub
                        .update(cx, |hub, cx| hub.want(Want::Settings(Some("projects")), cx));
                }));
            return list
                .child(screen::note(t("Документы не показываются."), cx))
                .child(h_flex().px(px(8.)).child(settings))
                .into_any_element();
        }
        let note = match &self.paths {
            Some(paths) if paths.is_empty() => Some(t("В проекте нет файлов .md.")),
            Some(_) if self.nodes.is_empty() => Some(t("Ничего не нашлось.")),
            None if self.list_error.is_empty() => Some(t("Загружаю…")),
            _ => None,
        };
        let some = self.paths.as_ref().is_some_and(|paths| !paths.is_empty());
        list.when(!self.list_error.is_empty(), |this| {
            this.child(screen::failure(self.list_error.clone(), cx))
        })
        .when(some, |this| {
            let search = Input::new(&self.query)
                .small()
                .aria_label(t("Найти документ"));
            this.child(div().flex_none().py(px(4.)).child(search))
        })
        .children(note.map(|note| screen::note(note, cx)))
        .child(
            uniform_list(
                "docs",
                self.nodes.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    range.filter_map(|at| this.line(at, cx)).collect::<Vec<_>>()
                }),
            )
            .flex_1()
            .min_h_0(),
        )
        .into_any_element()
    }

    fn page(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(path) = &self.path else {
            let listed = self.paths.as_ref().is_some_and(|paths| !paths.is_empty());
            let words = match listed {
                true => t("Выберите документ слева."),
                false => "",
            };
            return blank(words, cx).into_any_element();
        };
        let online = screen::online(&self.hub, &self.worker, cx);
        let bar = ui::bar(cx)
            .child(muted(ui::visible(path), cx).flex_1().min_w_0().truncate())
            .child(
                solid(
                    "ask",
                    if self.starting {
                        t("Создаю…")
                    } else {
                        t("Спросить агента")
                    },
                )
                .disabled(self.starting || !online)
                .on_click(cx.listener(|this, _, window, cx| this.ask(window, cx))),
            );
        let body = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .px(px(24.))
            .py(px(16.))
            .group("code");
        let body = if !self.error.is_empty() {
            body.child(
                v_flex()
                    .gap(px(8.))
                    .child(ui::problem(self.error.clone(), cx))
                    .child(
                        h_flex()
                            .child(plain("again", t("Повторить")).on_click(
                                cx.listener(|this, _, window, cx| this.read(window, cx)),
                            )),
                    ),
            )
        } else {
            match &self.text {
                None => body.child(muted(t("Загружаю…"), cx)),
                Some(text) if text.trim().is_empty() => body.child(muted(t("Файл пуст."), cx)),
                Some(text) => {
                    let (this, from) = (cx.weak_entity(), path.clone());
                    let document =
                        ui::document(SharedString::from(format!("doc:{path}")), text.clone())
                            .scrollable(true)
                            .on_link_click(move |url, click, window, cx| {
                                if click.is_right_click() {
                                    return;
                                }
                                if ui::is_web_link(url) {
                                    cx.open_url(url);
                                } else if let Some(to) = linked(&from, url) {
                                    let _ = this.update(cx, |this, cx| this.show(to, window, cx));
                                }
                            });
                    body.child(div().size_full().max_w(px(632.)).child(document))
                }
            }
        };
        let p = palette(cx);
        v_flex()
            .size_full()
            .child(bar)
            .when(!self.start_error.is_empty(), |this| {
                let error = div()
                    .flex_none()
                    .px(px(12.))
                    .py(px(6.))
                    .text_color(p.danger);
                this.child(error.child(self.start_error.clone()))
            })
            .child(body)
            .into_any_element()
    }
}

impl Render for Docs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reload = icon("reload", IconName::RefreshCw, t("Обновить список"), cx)
            .on_click(cx.listener(|this, _, window, cx| {
                this.load(window, cx);
                this.read(window, cx);
                cx.notify();
            }))
            .into_any_element();
        let list = self.list(cx);
        let page = self.page(cx);
        screen::frame(
            t("Доки"),
            &self.worker,
            &self.dir,
            &self.hub,
            reload,
            list,
            page,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn links_lead_to_documents() {
        assert_eq!(
            linked("docs/a/b.md", "../c.md#top").as_deref(),
            Some("docs/c.md")
        );
        assert_eq!(
            linked("docs/b.md", "/README.md").as_deref(),
            Some("README.md")
        );
        assert_eq!(linked("b.md", "%D0%B0%20b.md").as_deref(), Some("а b.md"));
        assert_eq!(linked("b.md", "mailto:a@b.md"), None);
        assert_eq!(linked("b.md", "main.rs"), None);
        assert_eq!(linked("b.md", "#part"), None);
    }

    #[::core::prelude::v1::test]
    fn folders_come_first_and_fold() {
        let paths = ["a.md".to_owned(), "z/b.md".to_owned()];
        let names = |folded: &HashSet<String>, query| -> Vec<String> {
            tree(&paths, query, folded)
                .into_iter()
                .map(|node| node.path)
                .collect()
        };
        assert_eq!(names(&HashSet::new(), ""), ["z", "z/b.md", "a.md"]);
        assert_eq!(names(&HashSet::from(["z".to_owned()]), ""), ["z", "a.md"]);
        assert_eq!(names(&HashSet::new(), "Z B"), ["z", "z/b.md"]);
    }
}
