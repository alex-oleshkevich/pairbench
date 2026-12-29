use crate::files::download;
use crate::hub::{Hub, Told, Want, when_done};
use crate::theme::palette;
use crate::ui::{self, icon, many, markdown, muted, quiet, visible};
use crate::words::{fill, form, t};
use debil_core::event::{Body, Item, Level, Tool, ToolKind, ToolStatus};
use debil_core::server::Own;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// What is drawn as one row of the list.
#[derive(Clone, Debug, PartialEq)]
enum Block {
    One(usize),
    /// Tool calls and thoughts in a row, folded into a line.
    Deeds(Vec<usize>),
}

impl Block {
    fn first(&self) -> usize {
        match self {
            Block::One(at) => *at,
            Block::Deeds(all) => all[0],
        }
    }

    fn has(&self, at: usize) -> bool {
        match self {
            Block::One(own) => *own == at,
            Block::Deeds(all) => all.contains(&at),
        }
    }
}

/// A page the agent made with the tool `show`: its title and HTML.
fn page(tool: &Tool) -> Option<(String, String)> {
    let name = tool.name.replace(" · ", "__").to_lowercase();
    if !name.contains("pairbench") || !name.ends_with("show") {
        return None;
    }
    let input = if tool.input["html"].is_string() {
        &tool.input
    } else {
        &tool.input["arguments"]
    };
    let title = input["title"].as_str().unwrap_or(t("Страница"));
    Some((title.into(), input["html"].as_str()?.into()))
}

/// Whether an artifact was put or deleted here, and its name.
pub(crate) fn handed(item: &Item) -> Option<(bool, String)> {
    let Body::Tool(tool) = &item.body else {
        return None;
    };
    let ours = tool.name.contains("pairbench") && tool.name.ends_with("artifact");
    if !ours || tool.status != ToolStatus::Done || item.parent.is_some() {
        return None;
    }
    let input = match tool.input["action"].is_string() {
        true => &tool.input,
        false => &tool.input["arguments"],
    };
    let text = |key: &str| input[key].as_str().unwrap_or_default().trim().to_owned();
    let put = match text("action").as_str() {
        "put" => true,
        "delete" => false,
        _ => return None,
    };
    let name = match text("name") {
        name if name.is_empty() => ui::folder_name(Path::new(&text("path"))),
        name => name,
    };
    (!name.is_empty()).then_some((put, name))
}

/// The names of the artifacts by the item that shows each: the last one that put it there.
fn cards(items: &[(Item, u64)]) -> HashMap<String, String> {
    let mut last = HashMap::new();
    for (item, _) in items {
        match handed(item) {
            Some((true, name)) => drop(last.insert(name, item.id.clone())),
            Some((false, name)) => drop(last.remove(&name)),
            None => {}
        }
    }
    last.into_iter().map(|(name, id)| (id, name)).collect()
}

/// The page may be made by anybody the agent listened to, so it gets neither the network nor
/// the rights of a file.
pub(crate) fn open_page(id: &str, html: &str, cx: &App) -> anyhow::Result<()> {
    const POLICY: &str = "<meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" \
        content=\"default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
        img-src data:; font-src data:\">";
    let inner = format!("{POLICY}{html}")
        .replace('&', "&amp;")
        .replace('"', "&quot;");
    let outer = format!(
        "<!doctype html>{POLICY}<style>body{{margin:0}}iframe{{border:0;width:100%;height:100vh}}</style>\
         <iframe sandbox=\"allow-scripts\" srcdoc=\"{inner}\"></iframe>"
    );
    let dir = debil_core::config::home().join(".cache/pairbench");
    std::fs::create_dir_all(&dir)?;
    let name: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
    let path = dir.join(format!("{name}.html"));
    std::fs::write(&path, outer)?;
    cx.open_url(&format!("file://{}", path.display()));
    Ok(())
}

const QUESTION: &str = "AskUserQuestion";

/// Claude tells the answers only in the text of the result, as `"question"="answer"`.
fn asked(output: &str) -> Vec<(&str, &str)> {
    let parts: Vec<&str> = output.split('"').collect();
    let pairs = parts.windows(3).filter(|three| three[1] == "=");
    pairs.map(|three| (three[0], three[2])).collect()
}

fn is_card(
    item: &Item,
    under: &HashMap<String, Vec<usize>>,
    cards: &HashMap<String, String>,
) -> bool {
    match &item.body {
        Body::Tool(tool) => {
            tool.tool == ToolKind::Agent
                || tool.name == QUESTION
                || under.contains_key(&item.id)
                || cards.contains_key(&item.id)
                || page(tool).is_some()
        }
        _ => false,
    }
}

fn is_empty(item: &Item) -> bool {
    match &item.body {
        Body::Assistant { text } | Body::Thought { text } => text.is_empty(),
        _ => false,
    }
}

/// Appends the rows of the items from `from` on.
fn arrange(
    items: &[(Item, u64)],
    from: usize,
    under: &HashMap<String, Vec<usize>>,
    cards: &HashMap<String, String>,
    blocks: &mut Vec<Block>,
) {
    for (at, (item, _)) in items.iter().enumerate().skip(from) {
        let inside = item
            .parent
            .as_ref()
            .is_some_and(|parent| under.contains_key(parent));
        if inside || is_empty(item) {
            continue;
        }
        let deed = matches!(item.body, Body::Tool(_) | Body::Thought { .. });
        match blocks.last_mut() {
            Some(Block::Deeds(all)) if deed && !is_card(item, under, cards) => all.push(at),
            _ if deed && !is_card(item, under, cards) => blocks.push(Block::Deeds(vec![at])),
            _ => blocks.push(Block::One(at)),
        }
    }
}

fn summary(tools: &[&Tool]) -> String {
    let of = |kind: ToolKind| tools.iter().filter(move |tool| tool.tool == kind);
    let files: HashSet<&str> = of(ToolKind::Edit).map(|tool| tool.title.as_str()).collect();
    let commands = of(ToolKind::Execute).count();
    let rest = tools.len() - commands - of(ToolKind::Edit).count();
    let edited = many(files.len(), "файл", "файла", "файлов");
    let ran = many(commands, "команда", "команды", "команд");
    let parts = [
        (
            files.len(),
            form(
                files.len(),
                [
                    fill("изменён {0}", &[&edited]),
                    fill("изменены {0}", &[&edited]),
                    fill("изменено {0}", &[&edited]),
                ],
            ),
        ),
        (
            commands,
            form(
                commands,
                [
                    fill("выполнена {0}", &[&ran]),
                    fill("выполнены {0}", &[&ran]),
                    fill("выполнено {0}", &[&ran]),
                ],
            ),
        ),
        (
            rest,
            many(
                rest,
                "другое действие",
                "других действия",
                "других действий",
            ),
        ),
    ];
    let parts: Vec<String> = parts
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(_, text)| text)
        .collect();
    let text = if parts.is_empty() {
        t("рассуждения").into()
    } else {
        parts.join(", ")
    };
    let mut letters = text.chars();
    letters.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

pub struct Feed {
    session: String,
    hub: Entity<Hub>,
    list: ListState,
    blocks: Vec<Block>,
    /// What a subagent did, by the call that started it.
    under: HashMap<String, Vec<usize>>,
    /// The names of artifacts by the item that shows each.
    cards: HashMap<String, String>,
    /// What came of a download, by the item, and whether it failed.
    saved: HashMap<String, (SharedString, bool)>,
    open: HashSet<String>,
    /// A message to scroll to as soon as it is there.
    wanted: Option<String>,
    _told: Subscription,
}

impl Feed {
    pub fn new(session: String, hub: Entity<Hub>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let _told = cx.subscribe(&hub, |this, _, told, cx| {
            if let Told::Items {
                session,
                changed,
                all,
            } = told
                && *session == this.session
            {
                this.follow(changed, *all, cx);
            }
            if matches!(told, Told::Artifacts) {
                cx.notify();
            }
        });
        let list = ListState::new(0, ListAlignment::Bottom, px(600.));
        list.set_follow_mode(FollowMode::Tail);
        let mut feed = Self {
            session,
            hub,
            list,
            blocks: vec![],
            under: HashMap::new(),
            cards: HashMap::new(),
            saved: HashMap::new(),
            open: HashSet::new(),
            wanted: None,
            _told,
        };
        feed.follow(&[], true, cx);
        feed
    }

    pub fn list(&self) -> &ListState {
        &self.list
    }

    fn follow(&mut self, changed: &[usize], all: bool, cx: &mut Context<Self>) {
        let hub = self.hub.read(cx);
        let items = hub.items(&self.session);
        let known: usize = if all {
            0
        } else {
            changed.iter().copied().min().unwrap_or(items.len())
        };
        let mut touched = HashSet::new();
        if all {
            self.under.clear();
        }
        let mut seen: HashMap<&str, usize> = HashMap::new();
        for at in changed
            .iter()
            .copied()
            .chain(if all { 0..items.len() } else { 0..0 })
        {
            let Some((item, _)) = items.get(at) else {
                continue;
            };
            seen.insert(&item.id, at);
            let Some(parent) = &item.parent else { continue };
            let own = self.under.entry(parent.clone()).or_default();
            if !own.contains(&at) {
                own.push(at);
            }
            touched.insert(parent.clone());
        }
        if all {
            self.under
                .retain(|parent, _| seen.contains_key(parent.as_str()));
        }
        // A side chat begins with a copy of the conversation, but has no artifacts.
        let row = hub.rows.get(&self.session);
        let side = row.is_some_and(|row| row.beside.is_some());
        let mut changes = changed.iter().filter_map(|at| items.get(*at));
        if !side && (all || changes.any(|(item, _)| handed(item).is_some())) {
            let new = cards(items);
            let both = self.cards.keys().chain(new.keys());
            let moved = both.filter(|id| self.cards.contains_key(*id) != new.contains_key(*id));
            touched.extend(moved.cloned());
            self.cards = new;
        }
        // A call that turned out to have a subagent leaves the line it was folded into, and so
        // does one that gets or loses the card of an artifact.
        let mut from = known;
        for (n, (item, _)) in items.iter().enumerate().take(known) {
            if touched.contains(&item.id) {
                from = from.min(n);
            }
        }
        let keep = self.blocks.partition_point(|block| block.first() < from);
        // The line before may go on.
        let keep = keep.saturating_sub(1);
        let start = self.blocks.get(keep).map_or(0, Block::first);
        let mut blocks = self.blocks[..keep].to_vec();
        arrange(
            items,
            if keep == 0 { 0 } else { start },
            &self.under,
            &self.cards,
            &mut blocks,
        );
        let (old, new) = (self.blocks.len(), blocks.len());
        if all {
            self.list.reset(new);
            self.list.set_follow_mode(FollowMode::Tail);
        } else {
            let same = old.min(new);
            if new > same {
                self.list.splice(same..old, new - same);
            } else if old > same {
                self.list.splice(same..old, 0);
            }
            for (at, block) in blocks.iter().enumerate().take(same).skip(keep) {
                let moved = self.blocks[at] != *block;
                if moved || changed.iter().any(|item| block.has(*item)) || from < known {
                    self.list.remeasure_items(at..at + 1);
                }
            }
        }
        self.blocks = blocks;
        if let Some(item) = self.wanted.take() {
            self.show(item, cx);
        }
        cx.notify();
    }

    pub fn show(&mut self, item: String, cx: &mut Context<Self>) {
        let items = self.hub.read(cx).items(&self.session);
        let place = |id: &str| items.iter().position(|(item, _)| item.id == id);
        let Some(at) = place(&item) else {
            self.wanted = Some(item);
            return;
        };
        let parent = items[at]
            .0
            .parent
            .clone()
            .filter(|parent| self.under.contains_key(parent));
        let row = parent.as_deref().and_then(place).unwrap_or(at);
        let Some(block) = self.blocks.iter().position(|block| block.has(row)) else {
            return;
        };
        match &self.blocks[block] {
            Block::Deeds(all) => self.open.insert(items[all[0]].0.id.clone()),
            Block::One(_) => self.open.insert(items[row].0.id.clone()),
        };
        self.list.set_follow_mode(FollowMode::Normal);
        self.list.remeasure_items(block..block + 1);
        self.list.scroll_to(ListOffset {
            item_ix: block,
            offset_in_item: px(0.),
        });
        cx.notify();
    }

    fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.open.remove(id) {
            self.open.insert(id.into());
        }
        self.remeasure(id, cx);
    }

    fn remeasure(&mut self, id: &str, cx: &mut Context<Self>) {
        let items = self.hub.read(cx).items(&self.session);
        let at = items.iter().position(|(item, _)| item.id == id);
        let parent = at.and_then(|at| items[at].0.parent.clone());
        let row = parent.and_then(|parent| items.iter().position(|(item, _)| item.id == parent));
        let block = row
            .or(at)
            .and_then(|at| self.blocks.iter().position(|block| block.has(at)));
        if let Some(block) = block {
            self.list.remeasure_items(block..block + 1);
        }
        cx.notify();
    }

    fn fold(
        &self,
        id: &str,
        line: impl IntoElement,
        inside: impl FnOnce() -> Div,
        cx: &Context<Self>,
    ) -> Div {
        let p = palette(cx);
        let open = self.open.contains(id);
        let own = id.to_owned();
        v_flex()
            .w_full()
            .border_1()
            .border_color(p.line)
            .rounded(px(7.))
            .overflow_hidden()
            .child(
                h_flex()
                    .id(SharedString::from(format!("fold-{id}")))
                    .role(Role::Button)
                    .aria_expanded(open)
                    .min_h(px(28.))
                    .px(px(10.))
                    .gap(px(8.))
                    .cursor_pointer()
                    .child(line)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&own, cx))),
            )
            .when(open, |this| {
                this.child(inside().w_full().border_t_1().border_color(p.line))
            })
    }

    fn status(status: ToolStatus, cx: &App) -> Option<Div> {
        let p = palette(cx);
        let (text, colour) = match status {
            ToolStatus::Done => return None,
            ToolStatus::Running => (t("идёт"), p.muted),
            ToolStatus::Failed => (t("ошибка"), p.danger),
            ToolStatus::Declined => (t("отклонено"), p.warning),
            ToolStatus::Stopped => (t("остановлено"), p.warning),
        };
        Some(muted(text, cx).text_color(colour))
    }

    fn code(text: &str, cx: &App) -> Div {
        const MOST: usize = 400;
        let p = palette(cx);
        let is_diff =
            text.starts_with("diff ") || text.starts_with("--- ") || text.starts_with("@@ ");
        let lines: Vec<&str> = text.lines().collect();
        let more = lines.len().saturating_sub(MOST);
        v_flex()
            .w_full()
            .py(px(6.))
            .font_family("JetBrains Mono")
            .text_size(px(12.))
            .children(lines.into_iter().take(MOST).map(|line| {
                let first = line.as_bytes().first().filter(|_| is_diff);
                div()
                    .w_full()
                    .px(px(10.))
                    .map(|this| match first {
                        Some(b'+') => this.bg(p.added).text_color(p.added_ink),
                        Some(b'-') => this.bg(p.removed).text_color(p.removed_ink),
                        Some(b'@') => this.text_color(p.muted),
                        _ => this,
                    })
                    .child(SharedString::from(visible(line).replace('\t', "    ")))
            }))
            .when(more > 0, |this| {
                this.child(
                    muted(
                        fill("Ещё {0}", &[&many(more, "строка", "строки", "строк")]),
                        cx,
                    )
                    .px(px(10.)),
                )
            })
    }

    fn answered(tool: &Tool, cx: &App) -> Div {
        if tool.status == ToolStatus::Running {
            return div();
        }
        let asked = asked(&tool.output);
        if asked.is_empty() {
            return muted(t("Вопрос остался без ответа"), cx);
        }
        v_flex()
            .w_full()
            .children(asked.into_iter().map(|(question, answer)| {
                v_flex()
                    .py(px(2.))
                    .child(muted(question.to_owned(), cx))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(answer.to_owned()),
                    )
            }))
    }

    fn tool(&self, item: &Item, tool: &Tool, cx: &Context<Self>) -> Div {
        let line = h_flex()
            .w_full()
            .gap(px(8.))
            .child(muted(tool.name.clone(), cx).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family("JetBrains Mono")
                    .text_size(px(12.))
                    .child(visible(&tool.title)),
            )
            .children(Self::status(tool.status, cx));
        let inside = || {
            let body = v_flex()
                .id(SharedString::from(format!("body-{}", item.id)))
                .max_h(px(320.))
                .overflow_y_scroll()
                .when(!tool.diff.is_empty(), |this| {
                    this.child(Self::code(&tool.diff, cx))
                })
                .when(!tool.output.is_empty(), |this| {
                    this.child(Self::code(&tool.output, cx))
                })
                .when(tool.diff.is_empty() && tool.output.is_empty(), |this| {
                    this.child(muted(t("Вывода нет."), cx).p(px(10.)))
                });
            div().child(body)
        };
        self.fold(&item.id, line, inside, cx)
    }

    fn subagent(&self, item: &Item, tool: &Tool, items: &[(Item, u64)], cx: &Context<Self>) -> Div {
        let under = self.under.get(&item.id).map_or(&[][..], Vec::as_slice);
        let line = h_flex()
            .w_full()
            .gap(px(8.))
            .child(muted(t("Субагент"), cx).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(tool.title.clone()),
            )
            .when(!under.is_empty(), |this| {
                this.child(muted(many(under.len(), "запись", "записи", "записей"), cx))
            })
            .child(match Self::status(tool.status, cx) {
                Some(status) => status,
                None => muted(t("готово"), cx),
            });
        let inside = || {
            let own = under
                .iter()
                .filter_map(|at| items.get(*at))
                .filter(|(item, _)| !is_empty(item));
            v_flex()
                .gap(px(6.))
                .px(px(10.))
                .py(px(8.))
                .children(own.map(|(item, _)| self.item(item, items, cx)))
                .when(!tool.output.is_empty(), |this| {
                    this.child(markdown(
                        SharedString::from(format!("out-{}", item.id)),
                        &tool.output,
                    ))
                })
                .when(under.is_empty() && tool.output.is_empty(), |this| {
                    this.child(muted(t("Пока ничего не видно."), cx))
                })
        };
        self.fold(&item.id, line, inside, cx)
    }

    fn artifact(&self, id: &str, name: &str, cx: &Context<Self>) -> Div {
        let p = palette(cx);
        let all = self.hub.read(cx).artifacts(&self.session);
        let found = all.and_then(|all| all.iter().find(|one| one.name == name));
        let line = h_flex()
            .min_h(px(40.))
            .px(px(10.))
            .py(px(5.))
            .gap(px(8.))
            .child(ui::symbol(IconName::File, cx));
        let label = ui::visible(name);
        let Some(found) = found else {
            return ui::card(cx).child(
                line.child(muted(label, cx).flex_1().min_w_0().truncate())
                    .when(all.is_some(), |line| {
                        line.child(muted(t("Файла здесь нет"), cx).flex_none())
                    }),
            );
        };
        let (own, shown, saved) = (id.to_owned(), found.path.clone(), found.path.clone());
        let about = match self.saved.get(id) {
            Some((words, bad)) => {
                muted(words.clone(), cx).when(*bad, |this| this.text_color(p.danger))
            }
            None => muted(ui::bytes(found.size), cx),
        };
        let open = quiet(SharedString::from(format!("artifact-{id}")), cx)
            .label(label)
            .text_color(p.accent)
            .on_click(cx.listener(move |this, _, _, cx| {
                let (path, line) = (shown.clone(), None);
                this.hub
                    .update(cx, |hub, cx| hub.want(Want::File { path, line }, cx));
            }));
        let save = ui::plain(SharedString::from(format!("save-{id}")), t("Скачать"))
            .icon(IconName::Download)
            .on_click(cx.listener(move |this, _, _, cx| {
                let Some(work) =
                    download(this.hub.read(cx), &this.session, None, saved.clone(), cx)
                else {
                    return;
                };
                let own = own.clone();
                this.saved
                    .insert(own.clone(), (t("Скачиваю…").into(), false));
                when_done(work, cx, move |this, said, _| {
                    drop(this.saved.insert(own, said))
                });
                cx.notify();
            }));
        ui::card(cx).child(
            line.child(div().min_w_0().overflow_hidden().child(open))
                .child(about.flex_1().min_w_0().truncate())
                .child(save),
        )
    }

    fn shown_page(item: &Item, title: String, html: String, cx: &App) -> Div {
        let id = item.id.clone();
        ui::card(cx).child(
            h_flex()
                .px(px(10.))
                .py(px(6.))
                .gap(px(8.))
                .child(ui::symbol(IconName::PanelTop, cx))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(
                    ui::plain(
                        SharedString::from(format!("page-{id}")),
                        t("Открыть в браузере"),
                    )
                    .on_click(move |_, _, cx| {
                        if let Err(error) = open_page(&id, &html, cx) {
                            log::error!("the page did not open: {error:#}");
                        }
                    }),
                ),
        )
    }

    fn message(&self, item: &Item, text: &str, files: usize, cx: &Context<Self>) -> Div {
        let p = palette(cx);
        let head = self.hub.read(cx).head(&self.session);
        let known = head.is_some_and(|head| head.meta.snapshots.contains_key(&item.id));
        let (hub, session, id) = (self.hub.clone(), self.session.clone(), item.id.clone());
        let own = text.to_owned();
        let group = SharedString::from(format!("me-{id}"));
        let long = text.chars().count() > 4000 || text.lines().count() > 40;
        let key = format!("whole-{id}");
        let whole = self.open.contains(&key);
        let shown = match long && !whole {
            true => {
                let start: Vec<&str> = text.lines().take(20).collect();
                let start: String = start.join("\n").chars().take(2000).collect();
                format!("{start}…")
            }
            false => text.to_owned(),
        };
        let fold = long.then(|| {
            let label = match whole {
                true => t("Свернуть"),
                false => t("Показать полностью"),
            };
            let (key, item) = (key.clone(), id.clone());
            quiet(SharedString::from(key.clone()), cx)
                .label(label)
                .self_start()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.open.remove(&key) {
                        this.open.insert(key.clone());
                    }
                    this.remeasure(&item, cx);
                }))
        });
        h_flex()
            .w_full()
            .justify_end()
            .items_start()
            .gap(px(4.))
            .group(group.clone())
            .child(
                div()
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .child(
                        icon(
                            SharedString::from(format!("edit-{id}")),
                            IconName::Undo2,
                            t("Изменить сообщение"),
                            cx,
                        )
                        .dropdown_menu(move |menu, _, _| {
                            let again = |files: bool| {
                                let (hub, session) = (hub.clone(), session.clone());
                                let (item, text) = (id.clone(), own.clone());
                                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                                    hub.update(cx, |hub, cx| {
                                        let what = Own::Rewind {
                                            session: session.clone(),
                                            item: item.clone(),
                                            files,
                                        };
                                        hub.tell_own(&session, what, cx);
                                        hub.want(Want::Insert(text.clone()), cx);
                                    })
                                }
                            };
                            let copied = own.clone();
                            menu.item(
                                PopupMenuItem::new(t("Изменить, файлы оставить"))
                                    .on_click(again(false)),
                            )
                            .when(known, |menu| {
                                menu.item(
                                    PopupMenuItem::new(t("Изменить и вернуть файлы"))
                                        .on_click(again(true)),
                                )
                            })
                            .item(
                                PopupMenuItem::new(t("Копировать")).on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
                                }),
                            )
                            .item(PopupMenuItem::label(t(
                                "Разговор после этого сообщения исчезнет.",
                            )))
                        }),
                    ),
            )
            .child(
                v_flex()
                    .max_w(relative(0.84))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(7.))
                    .bg(p.bg)
                    .child(SharedString::from(shown))
                    .children(fold)
                    .when(files > 0, |this| {
                        this.child(muted(many(files, "вложение", "вложения", "вложений"), cx))
                    }),
            )
    }

    fn item(&self, item: &Item, items: &[(Item, u64)], cx: &Context<Self>) -> AnyElement {
        let p = palette(cx);
        match &item.body {
            Body::User(prompt) if prompt.text == "/compact" => {
                muted(t("Сжатие разговора"), cx).into_any_element()
            }
            Body::User(prompt) => self
                .message(item, &prompt.text, prompt.images.len(), cx)
                .into_any_element(),
            Body::Assistant { text } => {
                markdown(SharedString::from(item.id.clone()), text).into_any_element()
            }
            Body::Thought { text } => self
                .fold(
                    &item.id,
                    muted(t("Рассуждения"), cx),
                    || {
                        v_flex()
                            .p(px(10.))
                            .text_color(p.muted)
                            .child(SharedString::from(text.clone()))
                    },
                    cx,
                )
                .into_any_element(),
            Body::Tool(tool) => {
                if let Some(name) = self.cards.get(&item.id) {
                    self.artifact(&item.id, name, cx).into_any_element()
                } else if let Some((title, html)) = page(tool) {
                    Self::shown_page(item, title, html, cx).into_any_element()
                } else if tool.name == QUESTION {
                    Self::answered(tool, cx).into_any_element()
                } else if is_card(item, &self.under, &self.cards) {
                    self.subagent(item, tool, items, cx).into_any_element()
                } else {
                    self.tool(item, tool, cx).into_any_element()
                }
            }
            Body::Notice { level, text } => {
                let handed = item
                    .id
                    .starts_with("handoff-")
                    .then(|| text.split_once(" handed over to "));
                if let Some(Some((from, to))) = handed {
                    let line = || div().flex_1().h(px(1.)).bg(p.line);
                    return h_flex()
                        .w_full()
                        .gap(px(10.))
                        .child(line())
                        .child(muted(fill("{0} передал разговор {1}", &[&from, &to]), cx))
                        .child(line())
                        .into_any_element();
                }
                muted(ui::said(text), cx)
                    .text_color(match level {
                        Level::Error => p.danger,
                        Level::Warning => p.warning,
                        Level::Info => p.muted,
                    })
                    .into_any_element()
            }
        }
    }

    fn deeds(&self, all: &[usize], items: &[(Item, u64)], cx: &Context<Self>) -> AnyElement {
        let p = palette(cx);
        let own: Vec<&Item> = all
            .iter()
            .filter_map(|at| Some(&items.get(*at)?.0))
            .collect();
        let Some(first) = own.first() else {
            return Empty.into_any_element();
        };
        let tools: Vec<&Tool> = own
            .iter()
            .filter_map(|item| match &item.body {
                Body::Tool(tool) => Some(tool),
                _ => None,
            })
            .collect();
        let running = tools
            .iter()
            .rev()
            .find(|tool| tool.status == ToolStatus::Running);
        let failed = tools
            .iter()
            .filter(|tool| tool.status == ToolStatus::Failed)
            .count();
        let (id, open) = (first.id.clone(), self.open.contains(&first.id));
        let chevron = if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let line = match running {
            Some(tool) => h_flex()
                .min_w_0()
                .gap(px(6.))
                .child(div().size(px(8.)).flex_none().rounded_full().bg(p.accent))
                .child(
                    div()
                        .truncate()
                        .child(visible(&format!("{}: {}", tool.name, tool.title))),
                ),
            None => h_flex()
                .gap(px(6.))
                .child(summary(&tools))
                .when(failed > 0, |this| {
                    this.child(
                        div()
                            .text_color(p.danger)
                            .child(fill("с ошибкой: {0}", &[&failed])),
                    )
                }),
        };
        // An opened call has the same id as the line if it is the first one, so the line has its own.
        let key = SharedString::from(format!("deeds-{id}"));
        v_flex()
            .w_full()
            .gap(px(6.))
            .child(
                quiet(key, cx)
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(5.))
                            .text_size(ui::SMALL)
                            .child(line)
                            .child(ui::symbol(chevron, cx)),
                    )
                    .self_start()
                    .max_w_full()
                    .aria_expanded(open)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&id, cx))),
            )
            .when(open, |this| {
                let shown = own.into_iter().filter(|item| !is_empty(item));
                this.children(shown.map(|item| self.item(item, items, cx)))
            })
            .into_any_element()
    }

    fn block(&self, at: usize, cx: &Context<Self>) -> AnyElement {
        let items = self.hub.read(cx).items(&self.session);
        let inside = match self.blocks.get(at) {
            Some(Block::One(at)) => items.get(*at).map(|(item, _)| self.item(item, items, cx)),
            Some(Block::Deeds(all)) => Some(self.deeds(all, items, cx)),
            None => None,
        };
        div()
            .w_full()
            .group("code")
            .child(column().py(px(5.)).children(inside))
            .into_any_element()
    }
}

fn column() -> Div {
    div().w_full().max_w(px(860.)).mx_auto().px(px(16.))
}

impl Render for Feed {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = self.hub.read(cx);
        let working = hub
            .head(&self.session)
            .filter(|head| head.meta.in_turn || head.meta.held)
            .map(|head| match head.status_line.as_str() {
                _ if head.meta.held => t("Ждёт свободного места на воркере").to_owned(),
                _ if head.interrupting => t("Останавливаю").to_owned(),
                "" => t("Работает").to_owned(),
                line => line.to_owned(),
            });
        let loaded = hub.is_loaded(&self.session);
        let sending: Vec<SharedString> = hub
            .sending(&self.session)
            .map(|prompt| prompt.text.clone().into())
            .collect();
        let away = !self.list.is_following_tail() && !self.blocks.is_empty();
        let p = palette(cx);
        v_flex()
            .size_full()
            .relative()
            .when(!loaded, |this| {
                this.child(ui::blank(t("Загружаю разговор"), cx))
            })
            .when(loaded, |this| {
                this.child(
                    list(
                        self.list.clone(),
                        cx.processor(|this, at, _, cx| this.block(at, cx)),
                    )
                    .flex_1()
                    .w_full(),
                )
            })
            .children(sending.into_iter().map(|text| {
                column().flex().justify_end().py(px(5.)).child(
                    div()
                        .max_w(relative(0.84))
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(7.))
                        .bg(p.bg)
                        .opacity(0.6)
                        .child(text),
                )
            }))
            .children(working.map(|text| column().pb(px(6.)).child(muted(text, cx))))
            .when(away, |this| {
                this.child(
                    div().absolute().bottom(px(8.)).right(px(16.)).child(
                        ui::plain("to-end", t("К концу"))
                            .icon(IconName::ArrowDown)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.list.set_follow_mode(FollowMode::Tail);
                                this.list.scroll_to_end();
                                cx.notify();
                            })),
                    ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(id: &str, parent: Option<&str>) -> (Item, u64) {
        let tool = Tool {
            tool: ToolKind::Execute,
            ..Tool::default()
        };
        (Item::new(id, parent.map(Into::into), Body::Tool(tool)), 1)
    }

    fn said(id: &str) -> (Item, u64) {
        (Item::new(id, None, Body::Assistant { text: "x".into() }), 1)
    }

    #[::core::prelude::v1::test]
    fn calls_fold_and_subagents_stand_alone() {
        let items = [
            said("a"),
            tool("b", None),
            tool("c", None),
            tool("d", None),
            tool("e", Some("d")),
            said("f"),
        ];
        let under = HashMap::from([("d".to_owned(), vec![4])]);
        let mut blocks = vec![];
        arrange(&items, 0, &under, &HashMap::new(), &mut blocks);
        let deeds = Block::Deeds(vec![1, 2]);
        assert_eq!(blocks, [Block::One(0), deeds, Block::One(3), Block::One(5)]);
        assert_eq!(
            summary(&[&Tool {
                tool: ToolKind::Execute,
                ..Tool::default()
            }]),
            "Выполнена 1 команда"
        );
    }

    fn call(id: &str, status: ToolStatus, input: serde_json::Value) -> (Item, u64) {
        let tool = Tool {
            name: "pairbench · artifact".into(),
            status,
            input,
            ..Tool::default()
        };
        (Item::new(id, None, Body::Tool(tool)), 1)
    }

    #[::core::prelude::v1::test]
    fn only_the_last_version_of_an_artifact_has_a_card() {
        use serde_json::json;
        let put = |id, path| {
            let input = json!({ "action": "put", "path": path });
            call(id, ToolStatus::Done, input)
        };
        let deeper = json!({ "arguments": { "action": "put", "path": "/x", "name": "b.html" } });
        let mut items = vec![put("1", "out/a.apk"), call("2", ToolStatus::Done, deeper)];
        let card = |id: &str, name: &str| (id.to_owned(), name.to_owned());
        assert_eq!(
            cards(&items),
            HashMap::from([card("1", "a.apk"), card("2", "b.html")])
        );
        let failed = json!({ "action": "put", "path": "a.apk" });
        items.push(call("3", ToolStatus::Failed, failed));
        items.push(put("4", "a.apk"));
        let shown = cards(&items);
        assert_eq!(
            shown,
            HashMap::from([card("4", "a.apk"), card("2", "b.html")])
        );
        let mut blocks = vec![];
        arrange(&items, 0, &HashMap::new(), &shown, &mut blocks);
        let deeds = |at| Block::Deeds(vec![at]);
        assert_eq!(blocks, [deeds(0), Block::One(1), deeds(2), Block::One(3)]);
        let gone = json!({ "action": "delete", "name": "a.apk" });
        items.push(call("5", ToolStatus::Done, gone));
        assert_eq!(cards(&items), HashMap::from([card("2", "b.html")]));
    }
}
