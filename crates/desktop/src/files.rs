use crate::api::Api;
use crate::feed::open_page;
use crate::hub::{Hub, Tab, Told, Want, when_done};
use crate::pull;
use crate::theme::palette;
use crate::ui::{self, blank, choice, folder_name, icon, muted, plain, quiet, solid, visible};
use crate::words::{fill, many, t};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use debil_core::event::{Body, Prompt};
use debil_core::server::Do;
use debil_core::session::When;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffFile, DiffFileStatus, DiffHunkSeparator, DiffLinePosition,
    DiffLineRange, DiffMode, DiffSide, DiffState,
};
use gpui_kit::component::input::{
    Editor, EditorState, Escape, Input, InputEvent, InputState, Position, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, ElementExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::host::artifacts::Artifact;
use pairbench::look::{Of, Query, Span};
use pairbench::wire::What;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(2);
const MOST: u64 = 2 * 1024 * 1024;
const ROW: Pixels = px(26.);

fn panels() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let base = base.unwrap_or_else(|| debil_core::config::home().join(".config"));
    base.join("pairbench/panels.json")
}

fn kept() -> serde_json::Map<String, Value> {
    let text = std::fs::read(panels()).unwrap_or_default();
    serde_json::from_slice(&text).unwrap_or_default()
}

pub fn recall(key: &str) -> Option<Value> {
    kept().remove(key)
}

/// `Null` forgets.
pub fn remember(key: &str, value: Value) {
    let mut all = kept();
    match value {
        Value::Null => drop(all.remove(key)),
        value => drop(all.insert(key.into(), value)),
    }
    let path = panels();
    let _ = path.parent().map(std::fs::create_dir_all);
    if let Err(error) = std::fs::write(path, Value::Object(all).to_string()) {
        log::warn!("panels.json: {error}");
    }
}

#[derive(Deserialize)]
struct Got {
    text: String,
    #[serde(default)]
    generated: Vec<String>,
}

#[derive(Clone, Deserialize)]
struct Commit {
    hash: String,
    subject: String,
}

#[derive(Debug, PartialEq)]
struct Line {
    kind: char,
    old: usize,
    new: usize,
    text: String,
}

/// The source lines of the hunks of one file.
fn lines(patch: &str) -> Vec<Line> {
    let mut all = Vec::new();
    let (mut old, mut new, mut old_left, mut new_left) = (0, 0, 0, 0);
    for line in patch.split('\n') {
        if (old_left > 0 || new_left > 0) && !line.starts_with('\\') {
            let kind = line.chars().next();
            let kind = kind.filter(|kind| "+-".contains(*kind)).unwrap_or(' ');
            all.push(Line {
                kind,
                old: if kind == '+' { 0 } else { old },
                new: if kind == '-' { 0 } else { new },
                text: line.get(1..).unwrap_or("").into(),
            });
            if kind != '+' {
                old += 1;
                old_left -= 1.min(old_left);
            }
            if kind != '-' {
                new += 1;
                new_left -= 1.min(new_left);
            }
        } else if let Some(header) = line.strip_prefix("@@ -") {
            let mut sides = header.split(' ');
            let mut side = || {
                let side = sides.next().unwrap_or("").trim_start_matches('+');
                let (from, count) = side.split_once(',').unwrap_or((side, "1"));
                (from.parse().unwrap_or(0), count.parse().unwrap_or(0))
            };
            (old, old_left) = side();
            (new, new_left) = side();
        }
    }
    all
}

/// A line by its number in the old or the new file.
type At = (bool, usize);

fn find(lines: &[Line], (old, number): At) -> Option<usize> {
    lines.iter().position(|line| {
        if old {
            line.old == number
        } else {
            line.new == number
        }
    })
}

fn anchor(line: &Line) -> At {
    match line.new {
        0 => (true, line.old),
        new => (false, new),
    }
}

fn position(path: &str, (old, line): At) -> DiffLinePosition {
    let side = if old {
        DiffSide::Original
    } else {
        DiffSide::Modified
    };
    DiffLinePosition::new(path.to_owned(), side, line)
}

#[derive(Clone, Serialize, Deserialize)]
struct Note {
    id: String,
    dir: Option<PathBuf>,
    path: String,
    at: At,
    from: usize,
    to: usize,
    code: String,
    text: String,
}

impl Note {
    fn place(&self) -> String {
        match self.from == self.to {
            true => self.from.to_string(),
            false => format!("{}-{}", self.from, self.to),
        }
    }

    fn prompt(&self) -> String {
        let longest = self
            .code
            .split(|c| c != '`')
            .map(str::len)
            .max()
            .unwrap_or(0);
        let fence = "`".repeat(3.max(longest + 1));
        let path = match &self.dir {
            Some(dir) => dir.join(&self.path).display().to_string(),
            None => self.path.clone(),
        };
        format!(
            "{path}:{}\n{fence}diff\n{}\n{fence}\n{}",
            self.place(),
            self.code,
            self.text
        )
    }
}

struct Draft {
    path: String,
    start: At,
    end: At,
    input: Entity<TextareaState>,
    _events: Subscription,
}

struct Changed {
    path: String,
    from: Option<String>,
    deleted: bool,
    added: usize,
    removed: usize,
    generated: bool,
    /// Why there are no lines to show.
    about: Option<&'static str>,
    patch: String,
    file: Option<DiffFile>,
}

fn changed(got: Got) -> Vec<Changed> {
    let one = |(name, patch): (String, String)| {
        let file = DiffFile::parse(&patch)
            .ok()
            .and_then(|files| files.into_iter().next());
        let Some(file) = file else {
            return Changed {
                generated: got.generated.contains(&name),
                path: name,
                from: None,
                deleted: false,
                added: 0,
                removed: 0,
                about: Some(t("Эти изменения не удалось разобрать.")),
                patch,
                file: None,
            };
        };
        let path = file.path().to_string();
        let renamed = file.status() == DiffFileStatus::Renamed;
        let about = if file.is_binary() {
            Some(t("Двоичный файл, изменения не показать."))
        } else if patch.contains("\n@@ ") {
            None
        } else {
            Some(match file.status() {
                DiffFileStatus::Added => t("Пустой новый файл."),
                DiffFileStatus::Deleted => t("Пустой файл удалён."),
                _ => t("Содержимое не изменилось."),
            })
        };
        Changed {
            generated: got.generated.contains(&path),
            from: file
                .original_path()
                .filter(|_| renamed)
                .map(ToString::to_string),
            deleted: file.status() == DiffFileStatus::Deleted,
            added: file.additions(),
            removed: file.deletions(),
            path,
            about,
            patch,
            file: Some(file),
        }
    };
    debil_core::diff::split_files(&got.text)
        .into_iter()
        .map(one)
        .collect()
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn short(text: &str) -> String {
    let text = ui::visible(&text.replace('\n', " "));
    match text.char_indices().nth(40) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text,
    }
}

fn item(
    this: &WeakEntity<Files>,
    label: impl Into<SharedString>,
    on: bool,
    then: impl Fn(&mut Files, &mut Window, &mut Context<Files>) + 'static,
) -> PopupMenuItem {
    let this = this.clone();
    PopupMenuItem::new(label)
        .checked(on)
        .on_click(move |_, window, cx| {
            let _ = this.update(cx, |this, cx| {
                then(this, window, cx);
                cx.notify();
            });
        })
}

/// For `on_prepaint`, where a `notify` of its own is dropped.
fn measure<V: 'static>(
    this: WeakEntity<V>,
    width: fn(&mut V) -> &mut Pixels,
) -> impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) {
    move |bounds, window, _| {
        window.on_next_frame(move |_, cx| {
            let _ = this.update(cx, |this, cx| {
                let kept = width(this);
                if *kept != bounds.size.width {
                    *kept = bounds.size.width;
                    cx.notify();
                }
            });
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listing {
    Changed,
    All,
    Artifacts,
}

pub struct Files {
    pull: Entity<pull::Panel>,
    checked_out: Option<String>,
    session: String,
    hub: Entity<Hub>,
    all: Entity<AllFiles>,
    artifacts: Entity<AllFiles>,
    listing: Listing,
    /// `None` is the last turn.
    span: Option<Span>,
    spaces: bool,
    split: bool,
    width: Pixels,
    dir: Option<PathBuf>,
    changes: Option<Rc<Vec<Changed>>>,
    query: Option<(Option<Span>, bool, Option<PathBuf>)>,
    commits: Vec<Commit>,
    failed: Option<SharedString>,
    chosen: Option<String>,
    unfolded: bool,
    notes: Rc<Vec<Note>>,
    draft: Option<Draft>,
    diff: Entity<DiffState>,
    shown: Option<(String, String)>,
    commit: Option<Entity<InputState>>,
    committing: bool,
    commit_failed: Option<SharedString>,
    stamp: Option<(u64, bool, Option<String>)>,
    stale: bool,
    last: Option<Instant>,
    asked: u64,
    timer: Task<()>,
    list: UniformListScrollHandle,
    _told: Subscription,
}

impl Files {
    pub fn new(
        session: String,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let all = cx.new(|cx| AllFiles::new(session.clone(), hub.clone(), false, window, cx));
        let artifacts = cx.new(|cx| AllFiles::new(session.clone(), hub.clone(), true, window, cx));
        let diff = cx.new(|cx| {
            DiffState::new([], cx)
                .with_context_lines(Some(3))
                .with_min_collapsed_lines(3)
                .with_expansion_lines(100_000)
        });
        let _told = cx.subscribe(&hub, |this, _, told, cx| {
            if let Told::Head(session) = told
                && *session == this.session
            {
                let stamp = this.stamp(cx);
                if stamp != this.stamp {
                    this.stamp = stamp;
                    this.stale = true;
                    cx.notify();
                }
            }
            if matches!(told, Told::Artifacts) {
                this.artifacts.update(cx, |_, cx| cx.notify());
                cx.notify();
            }
        });
        let pull = pull::panel(&session, &hub, cx);
        cx.observe(&pull, |this, _, cx| {
            this.ask_checked_out(cx);
            cx.notify();
        })
        .detach();
        let notes = recall(&format!("notes.{session}"));
        let notes = notes
            .and_then(|notes| serde_json::from_value(notes).ok())
            .unwrap_or_default();
        let mut files = Self {
            pull,
            checked_out: None,
            session,
            hub,
            all,
            artifacts,
            listing: Listing::Changed,
            span: Some(Span::All),
            spaces: true,
            split: recall("diff") == Some(json!("split")),
            width: px(0.),
            dir: None,
            changes: None,
            query: None,
            commits: Vec::new(),
            failed: None,
            chosen: None,
            unfolded: false,
            notes: Rc::new(notes),
            draft: None,
            diff,
            shown: None,
            commit: None,
            committing: false,
            commit_failed: None,
            stamp: None,
            stale: true,
            last: None,
            asked: 0,
            timer: Task::ready(()),
            list: UniformListScrollHandle::new(),
            _told,
        };
        files.stamp = files.stamp(cx);
        files
    }

    pub fn show(
        &mut self,
        path: PathBuf,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handed = self.hub.read(cx).artifacts(&self.session);
        let handed = handed.and_then(|all| all.iter().find(|one| one.path == path));
        if let Some(name) = handed.map(|one| one.name.clone()) {
            self.listing = Listing::Artifacts;
            self.artifacts
                .update(cx, |all, cx| all.open(Some(name), None, window, cx));
            return cx.notify();
        }
        let found = self.hub.read(cx).head(&self.session).and_then(|head| {
            let extra = head.meta.extra.iter().find_map(|extra| {
                let inside = path.strip_prefix(&extra.dir).ok()?;
                Some((Some(extra.dir.clone()), inside.to_owned()))
            });
            let main = || Some((None, path.strip_prefix(&head.meta.cwd).ok()?.to_owned()));
            extra.or_else(main)
        });
        let (dir, path) = match found {
            Some((dir, inside)) => (dir, inside),
            None if path.is_relative() => (self.dir.clone(), path),
            None => (None, path),
        };
        self.turn_to(dir, cx);
        self.listing = Listing::All;
        let path = path.to_string_lossy().into_owned();
        self.all
            .update(cx, |all, cx| all.open(Some(path), line, window, cx));
        cx.notify();
    }

    fn ask_checked_out(&mut self, cx: &mut Context<Self>) {
        let info = self.pull.read(cx).info.clone();
        let alone = info.is_some_and(|info| !info.remote && info.base.is_none());
        let hub = self.hub.read(cx);
        let Some(row) = hub.rows.get(&self.session) else {
            return;
        };
        if !alone || self.checked_out.is_some() || row.branch.is_none() {
            return;
        }
        let query = Query::Pulls {
            project: row.project.clone(),
            what: Of::Pull,
        };
        let info = hub.api.worker::<pull::Info>(&row.worker, query);
        self.checked_out = Some(String::new());
        when_done(info, cx, |this, info, _| {
            this.checked_out = Some(info.ok().and_then(|info| info.branch).unwrap_or_default());
        });
    }

    fn hand_over(&self, first: bool, cx: &mut Context<Self>) -> Vec<Button> {
        let button = |id: &'static str, words: String, main: bool| match main {
            true => solid(id, words),
            false => plain(id, words),
        };
        let info = self.pull.read(cx).info.clone();
        let hub = self.hub.read(cx);
        let alone = info.as_ref().is_some_and(|info| !info.remote);
        let origin = hub
            .head(&self.session)
            .filter(|_| alone && self.dir.is_none())
            .and_then(|head| head.meta.worktree.as_ref())
            .map(|tree| visible(&tree.origin.display().to_string()));
        let only = alone && origin.is_none() && first;
        let commit = button("commit-open", t("Закоммитить").into(), only)
            .on_click(cx.listener(|this, _, window, cx| this.open_commit(window, cx)));
        let mut all = vec![commit];
        if let Some(origin) = origin {
            let base = info.and_then(|info| info.base.clone());
            let base = base.or_else(|| self.checked_out.clone().filter(|b| !b.is_empty()));
            let label = match &base {
                Some(base) => fill("Влить в {0}", &[base]),
                None => t("Влить в основную ветку").into(),
            };
            let text = fill(
                "Закоммить изменения и влей эту ветку в {0} в папке проекта {1}. Если есть конфликты, спроси меня.",
                &[&base.unwrap_or_else(|| t("основную ветку").into()), &origin],
            );
            all.push(button("merge-in", label, first).on_click(cx.listener(
                move |this, _, _, cx| {
                    let want = Want::Insert(text.clone());
                    this.hub.update(cx, |hub, cx| hub.want(want, cx));
                },
            )));
        } else if !alone {
            let number = hub
                .rows
                .get(&self.session)
                .filter(|_| self.dir.is_none())
                .and_then(|row| row.pull.as_ref())
                .map(|pull| pull.number);
            let label = match number {
                Some(number) => fill("Открыть PR #{0}", &[&number]),
                None => t("Создать PR").into(),
            };
            all.push(
                button("create-pr", label, first).on_click(cx.listener(|this, _, _, cx| {
                    this.hub
                        .update(cx, |hub, cx| hub.want(Want::Tab(Tab::Pull), cx));
                })),
            );
        }
        all
    }

    fn open_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_failed = None;
        self.commit = match self.commit.take() {
            Some(_) => None,
            None => {
                let input =
                    cx.new(|cx| InputState::new(window, cx).placeholder(t("Сообщение коммита")));
                input.update(cx, |input, cx| input.focus(window, cx));
                cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
                    InputEvent::PressEnter { .. } => this.commit_all(cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                })
                .detach();
                Some(input)
            }
        };
        cx.notify();
    }

    fn turn_to(&mut self, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.dir == dir {
            return;
        }
        self.dir = dir.clone();
        (self.chosen, self.draft, self.commit_failed) = (None, None, None);
        self.commits.clear();
        if matches!(self.span, Some(Span::Turn(_) | Span::Commit(_))) {
            self.span = Some(Span::All);
        }
        self.all.update(cx, |all, cx| all.turn_to(dir, cx));
        self.load(cx);
        cx.notify();
    }

    fn stamp(&self, cx: &App) -> Option<(u64, bool, Option<String>)> {
        let meta = &self.hub.read(cx).head(&self.session)?.meta;
        let dir = self.dir.as_ref().unwrap_or(&meta.cwd);
        Some((meta.updated, meta.in_turn, meta.seen_of(dir)))
    }

    /// The messages whose turns can be shown, the last one first.
    fn turns(&self, cx: &App) -> Vec<(String, String)> {
        let hub = self.hub.read(cx);
        let Some(head) = hub.head(&self.session) else {
            return Vec::new();
        };
        let snapshots = match &self.dir {
            Some(dir) => {
                let extra = head.meta.extra.iter().find(|extra| extra.dir == *dir);
                extra.map(|extra| &extra.snapshots)
            }
            None => Some(&head.meta.snapshots),
        };
        let turn = |(item, _): &(debil_core::event::Item, u64)| -> Option<(String, String)> {
            match &item.body {
                Body::User(prompt) if snapshots?.contains_key(&item.id) => {
                    Some((item.id.clone(), ui::named(&prompt.text, &hub.rows)))
                }
                _ => None,
            }
        };
        hub.items(&self.session)
            .iter()
            .rev()
            .filter_map(turn)
            .collect()
    }

    fn ask<T: serde::de::DeserializeOwned + Send + 'static>(
        &self,
        what: Of,
        cx: &App,
    ) -> Option<impl Future<Output = anyhow::Result<T>> + use<T>> {
        let hub = self.hub.read(cx);
        let worker = &hub.rows.get(&self.session)?.worker;
        Some(
            hub.api
                .session(worker, &self.session, self.dir.as_deref(), what),
        )
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.last = Some(Instant::now());
        self.asked += 1;
        let mine = self.asked;
        let query = (self.span.clone(), self.spaces, self.dir.clone());
        if self.query.as_ref() != Some(&query) {
            (self.changes, self.failed, self.query) = (None, None, Some(query));
        }
        if let Some(commits) = self.ask::<Vec<Commit>>(Of::Commits, cx) {
            when_done(commits, cx, move |this, all, _| {
                if let Ok(all) = all
                    && mine == this.asked
                {
                    this.commits = all;
                }
            });
        }
        let span = match &self.span {
            Some(span) => Some(span.clone()),
            None => self
                .turns(cx)
                .into_iter()
                .next()
                .map(|(id, _)| Span::Turn(id)),
        };
        let Some(span) = span else {
            self.changes = Some(Rc::default());
            return;
        };
        let what = Of::Changes {
            span,
            spaces: self.spaces,
        };
        if let Some(got) = self.ask::<Got>(what, cx) {
            when_done(got, cx, move |this, got, cx| {
                if mine != this.asked {
                    return;
                }
                match got {
                    Ok(got) => {
                        this.failed = None;
                        this.changes = Some(Rc::new(changed(got)));
                        this.show_chosen(cx);
                    }
                    Err(error) => this.failed = Some(error.to_string().into()),
                }
            });
        }
    }

    fn current(&self) -> Option<&Changed> {
        let files = self.changes.as_ref()?;
        let chosen = files
            .iter()
            .find(|file| Some(&file.path) == self.chosen.as_ref());
        chosen
            .or_else(|| files.iter().find(|file| !file.generated))
            .or_else(|| files.first())
    }

    fn show_chosen(&mut self, cx: &mut Context<Self>) {
        let now = self
            .current()
            .map(|file| (file.path.clone(), file.patch.clone()));
        if now == self.shown {
            return;
        }
        let same = now.as_ref().map(|now| &now.0) == self.shown.as_ref().map(|shown| &shown.0);
        self.shown = now;
        let Some(file) = self.current() else {
            return;
        };
        let (path, parsed) = (file.path.clone(), file.file.clone());
        let noted: Vec<At> = self
            .notes
            .iter()
            .filter(|note| note.path == path && note.dir == self.dir)
            .map(|note| note.at)
            .collect();
        self.diff.update(cx, |diff, cx| {
            let top = same
                .then(|| diff.top_visible_line(DiffSide::Modified))
                .flatten();
            diff.set_files(parsed, cx);
            // Scrolling to a folded line unfolds it.
            for at in &noted {
                diff.scroll_to_line(position(&path, *at), cx);
            }
            match top {
                Some(top) => diff.scroll_to_line(top, cx),
                None if !noted.is_empty() => diff.scroll_to_file(&path, cx),
                None => {}
            }
        });
    }

    fn keep(&mut self, notes: Vec<Note>) {
        let value = match notes.is_empty() {
            true => Value::Null,
            false => json!(notes),
        };
        remember(&format!("notes.{}", self.session), value);
        self.notes = Rc::new(notes);
    }

    fn drop_note(&mut self, id: &str, cx: &mut Context<Self>) {
        let notes = self
            .notes
            .iter()
            .filter(|note| note.id != id)
            .cloned()
            .collect();
        self.keep(notes);
        cx.notify();
    }

    fn comment(&mut self, range: &DiffLineRange, window: &mut Window, cx: &mut Context<Self>) {
        let start = (range.side() == DiffSide::Original, range.start());
        let end = (range.end_side() == DiffSide::Original, range.end());
        let path = range.path().to_string();
        let kept = self
            .draft
            .take()
            .filter(|draft| draft.path == path && draft.start == start);
        let (input, _events) = match kept {
            Some(draft) => (draft.input, draft._events),
            None => {
                let input = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(2, 8)
                        .placeholder(t("Что здесь не так?"))
                });
                let events = cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
                    InputEvent::PressEnter {
                        secondary: true, ..
                    } => this.save_note(cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                });
                (input, events)
            }
        };
        input.update(cx, |input, cx| input.focus(window, cx));
        self.draft = Some(Draft {
            path,
            start,
            end,
            input,
            _events,
        });
        cx.notify();
    }

    fn save_note(&mut self, cx: &mut Context<Self>) {
        let (Some(draft), Some(file)) = (&self.draft, self.current()) else {
            return;
        };
        let text = draft.input.read(cx).value().trim().to_owned();
        let all = lines(&file.patch);
        let (Some(a), Some(b)) = (find(&all, draft.start), find(&all, draft.end)) else {
            return;
        };
        if text.is_empty() || file.path != draft.path {
            return;
        }
        let picked = &all[a.min(b)..=a.max(b)];
        let current = picked.iter().any(|line| line.new != 0);
        let mut numbers = picked
            .iter()
            .map(|line| if current { line.new } else { line.old })
            .filter(|number| *number != 0);
        let Some(from) = numbers.next() else {
            return;
        };
        let code: Vec<String> = picked
            .iter()
            .map(|line| format!("{}{}", line.kind, line.text))
            .collect();
        let note = Note {
            id: uuid::Uuid::new_v4().to_string(),
            dir: self.dir.clone(),
            path: draft.path.clone(),
            at: anchor(&all[a.max(b)]),
            from,
            to: numbers.next_back().unwrap_or(from),
            code: code.join("\n"),
            text,
        };
        let mut notes = self.notes.to_vec();
        notes.push(note);
        self.keep(notes);
        self.draft = None;
        cx.notify();
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let text: Vec<String> = self.notes.iter().map(Note::prompt).collect();
        let prompt = Prompt::from(text.join("\n\n"));
        let session = self.session.clone();
        self.hub
            .update(cx, |hub, cx| hub.submit(&session, prompt, When::Next, cx));
        self.keep(Vec::new());
        cx.notify();
    }

    fn commit_all(&mut self, cx: &mut Context<Self>) {
        let Some(input) = &self.commit else {
            return;
        };
        let message = input.read(cx).value().trim().to_owned();
        if message.is_empty() || self.committing {
            return;
        }
        let Some(done) = self.ask::<Value>(Of::Commit(message), cx) else {
            return;
        };
        (self.committing, self.commit_failed) = (true, None);
        when_done(done, cx, |this, done, cx| {
            this.committing = false;
            match done {
                Ok(_) => this.commit = None,
                Err(error) => this.commit_failed = Some(error.to_string().into()),
            }
            this.load(cx);
        });
        cx.notify();
    }

    fn accept(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.hub.read(cx).rows.get(&self.session) else {
            return;
        };
        let worker = row.worker.clone();
        let ask = debil_core::server::Ask::To(self.session.clone(), Do::Accept);
        let done = self
            .hub
            .update(cx, |hub, _| hub.ask(&worker, What::Ask(ask)));
        when_done(done, cx, |this, done, cx| match done {
            Ok(Err(problem)) => this.hub.update(cx, |hub, cx| hub.problem(problem, cx)),
            _ => this.load(cx),
        });
    }

    fn span_name(&self, turns: &[(String, String)]) -> String {
        match &self.span {
            None => t("Последний ход").into(),
            Some(Span::All) => t("За всю сессию").into(),
            Some(Span::Unseen) => t("Непросмотренное").into(),
            Some(Span::Turn(id)) => {
                let turn = turns.iter().find(|turn| turn.0 == *id);
                short(turn.map_or(t("Ход"), |turn| &turn.1))
            }
            Some(Span::Commit(hash)) => {
                let commit = self.commits.iter().find(|commit| commit.hash == *hash);
                short(commit.map_or(hash, |commit| &commit.subject))
            }
        }
    }

    fn bar(&self, narrow: bool, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let this = cx.entity().downgrade();
        let meta = self.hub.read(cx).head(&self.session).map(|head| &head.meta);
        let folders: Vec<(Option<PathBuf>, String)> = match meta {
            Some(meta) if !meta.extra.is_empty() => {
                let main = (None, folder_name(&meta.cwd));
                let extra = meta.extra.iter();
                let extra = extra.map(|e| (Some(e.dir.clone()), folder_name(&e.dir)));
                std::iter::once(main).chain(extra).collect()
            }
            _ => Vec::new(),
        };
        let count = self
            .changes
            .as_ref()
            .filter(|_| self.listing == Listing::Changed);
        let label = match count {
            Some(files) => fill("Изменённые {0}", &[&files.len()]),
            None => t("Изменённые").into(),
        };
        let mode = |listing: Listing, label: String, cx: &mut Context<Self>| {
            let on = self.listing == listing;
            choice(("mode", listing as usize), label, on, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.listing = listing;
                    cx.notify();
                },
            ))
        };
        let changed = mode(Listing::Changed, label, cx);
        let all = mode(Listing::All, t("Все").into(), cx);
        let handed = self.hub.read(cx).artifacts(&self.session);
        let handed = match handed.map_or(0, <[_]>::len) {
            0 if self.listing != Listing::Artifacts => None,
            0 => Some(t("Артефакты").into()),
            count => Some(fill("Артефакты {0}", &[&count])),
        };
        let handed = handed.map(|label| mode(Listing::Artifacts, label, cx));
        let bar = h_flex()
            .flex_none()
            .flex_wrap()
            .w_full()
            .min_h(ui::BAR)
            .px(px(8.))
            .py(px(3.))
            .gap(px(4.))
            .border_b_1()
            .border_color(p.line)
            .child(changed)
            .child(all)
            .children(handed)
            .when(!folders.is_empty(), |bar| {
                let (this, dir) = (this.clone(), self.dir.clone());
                let name = folders
                    .iter()
                    .find(|f| f.0 == dir)
                    .map_or("", |f| &f.1)
                    .to_owned();
                bar.child(
                    quiet("folder", cx)
                        .icon(IconName::Folder)
                        .label(name)
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu, _, _| {
                            for (folder, name) in folders.clone() {
                                let on = folder == dir;
                                menu = menu.item(item(&this, name, on, move |this, _, cx| {
                                    this.turn_to(folder.clone(), cx)
                                }));
                            }
                            menu
                        }),
                )
            });
        if self.listing != Listing::Changed {
            return bar;
        }
        let turns = self.turns(cx);
        let name = self.span_name(&turns);
        let (span, commits) = (self.span.clone(), self.commits.clone());
        let spans = this.clone();
        let span_menu = quiet("span", cx)
            .label(name)
            .dropdown_caret(true)
            .max_w(px(210.))
            .dropdown_menu(move |menu, _, _| {
                let pick = |value: Option<Span>, label: String| {
                    let on = value == span;
                    item(&spans, label, on, move |this, _, cx| {
                        this.span = value.clone();
                        this.load(cx);
                    })
                };
                let mut menu = menu
                    .scrollable(true)
                    .max_h(px(400.))
                    .item(pick(Some(Span::All), t("За всю сессию").into()))
                    .item(pick(Some(Span::Unseen), t("Непросмотренное").into()))
                    .item(pick(None, t("Последний ход").into()).disabled(turns.is_empty()));
                if turns.len() > 1 {
                    menu = menu.separator().label(t("Ходы"));
                    for (id, text) in &turns {
                        menu = menu.item(pick(Some(Span::Turn(id.clone())), short(text)));
                    }
                }
                if !commits.is_empty() {
                    menu = menu.separator().label(t("Коммиты"));
                    for commit in &commits {
                        let value = Some(Span::Commit(commit.hash.clone()));
                        menu = menu.item(pick(value, short(&commit.subject)));
                    }
                }
                menu
            });
        let (split, columns, spaces) = (
            self.split,
            !narrow && window.viewport_size().width >= px(720.),
            self.spaces,
        );
        let unseen = self.span == Some(Span::Unseen);
        let view = this.clone();
        let more = icon("view", IconName::Ellipsis, t("Вид изменений"), cx).dropdown_menu(
            move |mut menu, _, _| {
                if columns {
                    for (two, label) in [(true, t("В две колонки")), (false, t("В одну колонку"))]
                    {
                        menu = menu.item(item(&view, label, split == two, move |this, _, _| {
                            this.split = two;
                            remember("diff", json!(if two { "split" } else { "one" }));
                        }));
                    }
                    menu = menu.separator();
                }
                menu = menu.item(item(
                    &view,
                    t("Скрыть пробелы"),
                    !spaces,
                    |this, _, cx| {
                        this.spaces = !this.spaces;
                        this.load(cx);
                    },
                ));
                if unseen {
                    let label = t("Отметить всё просмотренным");
                    menu = menu.item(item(&view, label, false, |this, _, cx| this.accept(cx)));
                }
                menu
            },
        );
        let notes = self.notes.len();
        let hand = self.hand_over(notes == 0, cx);
        let shown = notes == 0 || !narrow;
        bar.child(span_menu)
            .child(div().flex_1())
            .child(more)
            .children(hand.into_iter().take(if shown { usize::MAX } else { 1 }))
            .when(notes > 0, |bar| {
                let words = many(notes, "замечание", "замечания", "замечаний");
                bar.child(
                    solid("send", fill("Отправить {0}", &[&words]))
                        .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                )
            })
    }

    fn entry(&self, file: &Changed, shared: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let path = file.path.clone();
        let on = self
            .current()
            .is_some_and(|current| current.path == file.path);
        let notes = self
            .notes
            .iter()
            .filter(|n| n.path == file.path && n.dir == self.dir)
            .count();
        let title = match &file.from {
            Some(from) => format!("{from} → {}", file.path),
            None => file.path.clone(),
        };
        let folder = match parent(&file.path) {
            "" => "./".to_owned(),
            parent => format!("{parent}/"),
        };
        let row = ui::row(SharedString::from(format!("changed-{path}")), on, cx);
        ui::reachable(row, cx)
            .role(Role::Button)
            .aria_label(ui::visible(&title))
            .h(ROW)
            .w_full()
            .tooltip(ui::tip(ui::visible(&title)))
            .child(ui::symbol(IconName::File, cx))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when(file.deleted, |this| this.line_through())
                    .child(ui::visible(base(&file.path))),
            )
            .child(
                muted(
                    if shared {
                        ui::visible(&folder)
                    } else {
                        String::new()
                    },
                    cx,
                )
                .flex_1()
                .min_w_0()
                .truncate(),
            )
            .when(notes > 0, |this| {
                this.child(
                    div()
                        .text_color(p.warning)
                        .text_size(ui::SMALL)
                        .child(notes.to_string()),
                )
            })
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(4.))
                    .text_size(ui::SMALL)
                    .child(
                        div()
                            .text_color(p.added_ink)
                            .child(format!("+{}", file.added)),
                    )
                    .child(
                        div()
                            .text_color(p.removed_ink)
                            .child(format!("−{}", file.removed)),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.chosen = Some(path.clone());
                this.draft = None;
                this.show_chosen(cx);
                cx.notify();
            }))
            .into_any_element()
    }

    /// The files by their places in `changes`, with `None` for the fold of generated ones.
    fn order(&self, files: &[Changed]) -> Vec<Option<usize>> {
        let of = |generated: bool| {
            let matching = files
                .iter()
                .enumerate()
                .filter(move |f| f.1.generated == generated);
            matching.map(|f| Some(f.0))
        };
        let mut order: Vec<_> = of(false).collect();
        if files.iter().any(|file| file.generated) {
            order.push(None);
            if self.unfolded {
                order.extend(of(true));
            }
        }
        order
    }

    fn file_list(
        &self,
        files: Rc<Vec<Changed>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let order = Rc::new(self.order(&files));
        let mut names = HashSet::new();
        let shared: Rc<HashSet<String>> = Rc::new(
            files
                .iter()
                .map(|file| base(&file.path))
                .filter(|name| !names.insert(*name))
                .map(str::to_owned)
                .collect(),
        );
        let count = order.len();
        let row = cx.processor(
            move |this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|at| match order[at] {
                        Some(file) => {
                            let file = &files[file];
                            this.entry(file, shared.contains(base(&file.path)), cx)
                        }
                        None => {
                            let generated = files.iter().filter(|file| file.generated).count();
                            let chevron = match this.unfolded {
                                true => IconName::ChevronDown,
                                false => IconName::ChevronRight,
                            };
                            quiet("generated", cx)
                                .h(ROW)
                                .icon(chevron)
                                .label(fill("Сгенерированные: {0}", &[&generated]))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.unfolded = !this.unfolded;
                                    cx.notify();
                                }))
                                .into_any_element()
                        }
                    })
                    .collect::<Vec<_>>()
            },
        );
        uniform_list("changed-files", count, row)
            .track_scroll(&self.list)
            .size_full()
    }

    fn file_menu(
        &self,
        files: Rc<Vec<Changed>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        let current = self
            .current()
            .map(|file| file.path.clone())
            .unwrap_or_default();
        quiet("file", cx)
            .label(ui::visible(&current))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.scrollable(true).max_h(px(400.));
                for generated in [false, true] {
                    let group = files.iter().filter(|file| file.generated == generated);
                    for (at, file) in group.enumerate() {
                        if generated && at == 0 {
                            menu = menu.separator().label(t("Сгенерированные"));
                        }
                        let path = file.path.clone();
                        let label =
                            format!("{} +{} −{}", ui::visible(&path), file.added, file.removed);
                        menu =
                            menu.item(item(&this, label, path == current, move |this, _, cx| {
                                this.chosen = Some(path.clone());
                                this.draft = None;
                                this.show_chosen(cx);
                            }));
                    }
                }
                menu
            })
    }

    fn diff_view(&self, narrow: bool, window: &Window, cx: &mut Context<Self>) -> Div {
        let Some(file) = self.current() else {
            return div();
        };
        let here = |note: &&Note| note.path == file.path && note.dir == self.dir;
        let draft = self.draft.as_ref().filter(|draft| draft.path == file.path);
        // A scroll draws this on every frame, and a patch can hold thousands of lines.
        let needed = draft.is_some() || self.notes.iter().any(|note| here(&note));
        let all = if needed {
            lines(&file.patch)
        } else {
            Vec::new()
        };
        let (notes, lost): (Vec<Note>, Vec<Note>) = self
            .notes
            .iter()
            .filter(here)
            .cloned()
            .partition(|note| find(&all, note.at).is_some() && file.about.is_none());
        let view = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .children(lost.iter().map(|note| self.lost(note, cx)))
            .when_some(file.from.as_ref(), |view, from| {
                let words = fill("Переименован из {0}", &[&ui::visible(from)]);
                view.child(muted(words, cx).px(px(12.)).py(px(4.)))
            });
        if let Some(about) = file.about {
            return view.child(muted(about, cx).px(px(12.)).py(px(6.)));
        }
        let split = self.split && !narrow && window.viewport_size().width >= px(720.);
        let mode = if split {
            DiffMode::Split
        } else {
            DiffMode::Unified
        };
        self.diff.update(cx, |diff, cx| diff.set_mode(mode, cx));

        let draft = draft.and_then(|draft| {
            let (a, b) = (find(&all, draft.start)?, find(&all, draft.end)?);
            Some((anchor(&all[a.max(b)]), draft.input.clone()))
        });
        let annotation = |id: String, at: At| {
            DiffAnnotation::line(SharedString::from(id), position(&file.path, at))
        };
        let mut annotations: Vec<_> = notes
            .iter()
            .map(|note| annotation(format!("note-{}", note.id), note.at))
            .collect();
        annotations.extend(
            draft
                .as_ref()
                .map(|(at, _)| annotation("draft".into(), *at)),
        );
        let input = draft.map(|(_, input)| input);
        let this = cx.entity().downgrade();
        let comment = this.clone();
        let diff = Diff::new(&self.diff)
            .size_full()
            .border_0()
            .header_visible(false)
            .soft_wrap(split)
            .hunk_separator(DiffHunkSeparator::LineInfo)
            .on_add_annotation(move |range, window, cx| {
                let _ = comment.update(cx, |this, cx| this.comment(range, window, cx));
            })
            .annotations(annotations)
            .render_annotation(move |annotation, _, cx| {
                let note = notes.iter().find(|note| {
                    *annotation.id()
                        == ElementId::from(SharedString::from(format!("note-{}", note.id)))
                });
                match (note, &input) {
                    (Some(note), _) => note_card(note, this.clone(), cx),
                    (None, Some(input)) => draft_card(input, this.clone(), cx),
                    (None, None) => div().into_any_element(),
                }
            });
        view.child(div().flex_1().min_h_0().child(diff))
    }

    fn lost(&self, note: &Note, cx: &mut Context<Self>) -> Div {
        let id = note.id.clone();
        let place = format!("{}:{}", ui::visible(&note.path), note.place());
        h_flex()
            .flex_none()
            .px(px(12.))
            .py(px(4.))
            .gap(px(8.))
            .border_b_1()
            .border_color(palette(cx).line)
            .child(muted(place, cx))
            .child(div().flex_1().min_w_0().child(note.text.clone()))
            .child(
                icon(
                    SharedString::from(format!("drop-{id}")),
                    IconName::X,
                    t("Удалить замечание"),
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.drop_note(&id, cx))),
            )
    }

    fn changed_view(&mut self, narrow: bool, window: &Window, cx: &mut Context<Self>) -> Div {
        let failed = self.failed.clone().map(|failed| {
            h_flex()
                .flex_none()
                .px(px(12.))
                .py(px(4.))
                .gap(px(8.))
                .child(ui::problem(failed, cx).flex_1())
                .child(
                    plain("again", t("Повторить")).on_click(cx.listener(|this, _, _, cx| {
                        this.load(cx);
                        cx.notify();
                    })),
                )
        });
        let elsewhere: Vec<Note> = match &self.changes {
            Some(files) => self
                .notes
                .iter()
                .filter(|note| {
                    note.dir != self.dir || !files.iter().any(|file| file.path == note.path)
                })
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        let view = v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .children(failed)
            .children(elsewhere.iter().map(|note| self.lost(note, cx)));
        let Some(files) = self.changes.clone() else {
            return view.when(self.failed.is_none(), |view| {
                view.child(blank(t("Загружаю…"), cx))
            });
        };
        if files.is_empty() {
            let words = match self.span {
                Some(Span::Unseen) => t("Непросмотренных изменений нет."),
                _ => t("Изменений пока нет."),
            };
            return view.child(blank(words, cx));
        }
        let diff = self.diff_view(narrow, window, cx);
        let body = match narrow {
            true => v_flex()
                .child(
                    div()
                        .flex_none()
                        .px(px(8.))
                        .py(px(4.))
                        .child(self.file_menu(files, cx)),
                )
                .child(diff),
            false => h_flex()
                .items_stretch()
                .child(
                    div()
                        .w(px(188.))
                        .flex_none()
                        .p(px(6.))
                        .border_r_1()
                        .border_color(palette(cx).line)
                        .child(self.file_list(files, cx)),
                )
                .child(diff),
        };
        view.child(body.flex_1().min_h_0().w_full())
    }
}

fn note_card(note: &Note, this: WeakEntity<Files>, cx: &App) -> AnyElement {
    let id = note.id.clone();
    h_flex()
        .gap(px(8.))
        .font_family("Inter")
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(muted(fill("Вы, строка {0}", &[&note.place()]), cx))
                .child(note.text.clone()),
        )
        .child(
            icon(
                SharedString::from(format!("drop-{id}")),
                IconName::X,
                t("Удалить замечание"),
                cx,
            )
            .on_click(move |_, _, cx| {
                let _ = this.update(cx, |this, cx| this.drop_note(&id, cx));
            }),
        )
        .into_any_element()
}

fn draft_card(input: &Entity<TextareaState>, this: WeakEntity<Files>, cx: &App) -> AnyElement {
    let empty = input.read(cx).value().trim().is_empty();
    let cancel = |this: &mut Files, cx: &mut Context<Files>| {
        this.draft = None;
        cx.notify();
    };
    let (escape, close, save) = (this.clone(), this.clone(), this);
    v_flex()
        .gap(px(6.))
        .font_family("Inter")
        .on_action(move |_: &Escape, _, cx| {
            let _ = escape.update(cx, cancel);
        })
        .child(Textarea::new(input).aria_label(t("Замечание")))
        .child(
            h_flex()
                .justify_end()
                .gap(px(6.))
                .child(
                    plain("draft-cancel", t("Отмена")).on_click(move |_, _, cx| {
                        let _ = close.update(cx, cancel);
                    }),
                )
                .child(
                    plain("draft-save", t("Оставить замечание"))
                        .disabled(empty)
                        .on_click(move |_, _, cx| {
                            let _ = save.update(cx, |this, cx| this.save_note(cx));
                        }),
                ),
        )
        .into_any_element()
}

impl Render for Files {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Only a panel that is drawn reads again.
        if std::mem::take(&mut self.stale) {
            let wait = self
                .last
                .map_or(Duration::ZERO, |last| EVERY.saturating_sub(last.elapsed()));
            self.timer = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    this.load(cx);
                    this.all.update(cx, |all, cx| all.stale(cx));
                    cx.notify();
                });
            });
        }
        let narrow = self.width > px(0.) && self.width < px(520.);
        let this = cx.entity().downgrade();
        let bar = self.bar(narrow, window, cx);
        let commit = self
            .commit
            .clone()
            .filter(|_| self.listing == Listing::Changed)
            .map(|input| {
                let empty = input.read(cx).value().trim().is_empty();
                v_flex()
                    .flex_none()
                    .px(px(8.))
                    .py(px(4.))
                    .gap(px(4.))
                    .border_b_1()
                    .border_color(palette(cx).line)
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .child(Input::new(&input).aria_label(t("Сообщение коммита"))),
                            )
                            .child(
                                solid("commit", t("Закоммитить"))
                                    .loading(self.committing)
                                    .disabled(empty || self.committing)
                                    .on_click(cx.listener(|this, _, _, cx| this.commit_all(cx))),
                            ),
                    )
                    .children(
                        self.commit_failed
                            .clone()
                            .map(|failed| ui::problem(failed, cx)),
                    )
            });
        let whole = |all: &Entity<AllFiles>| div().flex_1().min_h_0().w_full().child(all.clone());
        let body = match self.listing {
            Listing::Changed => self.changed_view(narrow, window, cx),
            Listing::All => whole(&self.all),
            Listing::Artifacts => whole(&self.artifacts),
        };
        v_flex()
            .size_full()
            .min_w_0()
            .on_prepaint(measure(this, |this| &mut this.width))
            .child(bar)
            .children(commit)
            .child(body)
    }
}

/// A row of the tree of files, or of what was found.
#[derive(Debug, PartialEq)]
struct Node {
    path: String,
    depth: usize,
    folder: bool,
}

/// Folders come before files, and only those that are open show what they hold.
fn tree(names: &[String], open: &HashSet<String>) -> Vec<Node> {
    let mut sorted: Vec<&String> = names.iter().collect();
    sorted.sort_by_cached_key(|name| {
        let last = name.matches('/').count();
        let parts = name.split('/').enumerate();
        parts
            .map(|(at, part)| (at == last, part.to_lowercase(), part.to_owned()))
            .collect::<Vec<_>>()
    });
    let mut rows = Vec::new();
    let mut folders = HashSet::new();
    'names: for name in sorted {
        let mut depth = 0;
        for (at, _) in name.match_indices('/') {
            let folder = &name[..at];
            if folders.insert(folder) {
                rows.push(Node {
                    path: folder.into(),
                    depth,
                    folder: true,
                });
            }
            if !open.contains(folder) {
                continue 'names;
            }
            depth += 1;
        }
        rows.push(Node {
            path: name.clone(),
            depth,
            folder: false,
        });
    }
    rows
}

enum Look {
    Text {
        editor: Entity<EditorState>,
        markdown: Option<SharedString>,
    },
    Image(Arc<Image>),
    Page(String),
    Other(&'static str),
}

struct Content {
    size: u64,
    data: Vec<u8>,
    look: Look,
}

fn picture(path: &str) -> Option<ImageFormat> {
    Some(match extension(path).as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        "svg" => ImageFormat::Svg,
        _ => return None,
    })
}

fn extension(path: &str) -> String {
    let name = base(path);
    name.rsplit_once('.')
        .map_or(name, |(_, extension)| extension)
        .to_ascii_lowercase()
}

/// `cut` says that only the start of the file is here, which may end inside a letter.
fn text(data: &[u8], cut: bool) -> Option<&str> {
    if data.iter().take(8000).any(|byte| *byte == 0) {
        return None;
    }
    match std::str::from_utf8(data) {
        Ok(text) => Some(text),
        Err(error) if cut && error.error_len().is_none() => {
            std::str::from_utf8(&data[..error.valid_up_to()]).ok()
        }
        Err(_) => None,
    }
}

#[derive(Clone)]
struct Source {
    api: Api,
    worker: String,
    session: String,
    dir: Option<PathBuf>,
    path: PathBuf,
}

impl Source {
    /// The size of the file and what follows `from`.
    async fn part(&self, from: u64) -> anyhow::Result<(u64, Vec<u8>)> {
        #[derive(Deserialize)]
        struct Part {
            size: u64,
            data: String,
        }
        let what = Of::Read {
            path: self.path.clone(),
            from,
        };
        let dir = self.dir.as_deref();
        let part: Part = self
            .api
            .session(&self.worker, &self.session, dir, what)
            .await?;
        Ok((part.size, STANDARD.decode(part.data)?))
    }

    async fn start(&self, image: bool) -> anyhow::Result<(u64, Vec<u8>)> {
        let mut data = Vec::new();
        loop {
            let (size, part) = self.part(data.len() as u64).await?;
            let empty = part.is_empty();
            data.extend(part);
            let read = data.len() as u64;
            if empty || read >= size || read >= MOST || (image && size > MOST) {
                return Ok((size, data));
            }
        }
    }

    /// Into the folder of downloads, under a name that is free.
    async fn save(&self, into: &Path) -> anyhow::Result<PathBuf> {
        use std::io::Write as _;
        let name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file");
        std::fs::create_dir_all(into)?;
        let (stem, ending) = match name.rfind('.') {
            Some(at) if at > 0 => name.split_at(at),
            _ => (name, ""),
        };
        let mut to = into.join(name);
        let mut file = None;
        for again in 1..1000 {
            match std::fs::File::create_new(&to) {
                Ok(new) => {
                    file = Some(new);
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    to = into.join(format!("{stem} ({again}){ending}"));
                }
                Err(error) => return Err(error.into()),
            }
        }
        let mut file =
            file.ok_or_else(|| anyhow::anyhow!(fill("Нет свободного имени для {0}", &[&name])))?;
        let mut from = 0;
        let written = async {
            loop {
                let (size, part) = self.part(from).await?;
                file.write_all(&part)?;
                from += part.len() as u64;
                if part.is_empty() || from >= size {
                    return anyhow::Ok(());
                }
            }
        };
        match written.await {
            Ok(()) => Ok(to),
            Err(error) => {
                let _ = std::fs::remove_file(&to);
                Err(error)
            }
        }
    }
}

/// Answers with what to say of it and whether it failed.
pub(crate) fn download(
    hub: &Hub,
    session: &str,
    dir: Option<PathBuf>,
    path: PathBuf,
    cx: &App,
) -> Option<Task<(SharedString, bool)>> {
    let source = Source {
        api: hub.api.clone(),
        worker: hub.rows.get(session)?.worker.clone(),
        session: session.to_owned(),
        dir,
        path,
    };
    let into = debil_core::config::home().join("Downloads");
    Some(cx.background_executor().spawn(async move {
        match source.save(&into).await {
            Ok(path) => {
                let path = ui::visible(&path.display().to_string());
                (fill("Сохранено: {0}", &[&path]).into(), false)
            }
            Err(error) => (error.to_string().into(), true),
        }
    }))
}

struct AllFiles {
    session: String,
    hub: Entity<Hub>,
    /// Artifacts instead of the files of the folder, by their names.
    handed: bool,
    /// Where the artifact that is shown lies, another place for each version.
    place: Option<PathBuf>,
    dir: Option<PathBuf>,
    names: Option<Rc<Vec<String>>>,
    list_failed: Option<SharedString>,
    find: Entity<InputState>,
    open_folders: HashSet<String>,
    rows: Rc<Vec<Node>>,
    path: Option<String>,
    line: Option<usize>,
    content: Option<Content>,
    failed: Option<SharedString>,
    said: Option<(SharedString, bool)>,
    preview: bool,
    width: Pixels,
    asked: u64,
    listed: bool,
    stale: bool,
    list: UniformListScrollHandle,
    _find: Subscription,
}

impl AllFiles {
    fn new(
        session: String,
        hub: Entity<Hub>,
        handed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(t("Найти файл")));
        let _find = cx.subscribe(&find, |this, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                this.arrange(cx);
            }
        });
        Self {
            session,
            hub,
            handed,
            place: None,
            dir: None,
            names: None,
            list_failed: None,
            find,
            open_folders: HashSet::new(),
            rows: Rc::default(),
            path: None,
            line: None,
            content: None,
            failed: None,
            said: None,
            preview: false,
            width: px(0.),
            asked: 0,
            listed: false,
            stale: false,
            list: UniformListScrollHandle::new(),
            _find,
        }
    }

    fn stale(&mut self, cx: &mut Context<Self>) {
        (self.listed, self.stale) = (false, true);
        cx.notify();
    }

    fn artifact(&self, name: &str, cx: &App) -> Option<Artifact> {
        let all = self.hub.read(cx).artifacts(&self.session)?;
        all.iter().find(|one| one.name == name).cloned()
    }

    fn follow_artifacts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.hub.read(cx).artifacts(&self.session);
        let names = all.map(|all| all.iter().map(|one| one.name.clone()).collect::<Vec<_>>());
        if names.as_ref() != self.names.as_deref() {
            self.names = names.map(Rc::new);
            self.arrange(cx);
        }
        let shown = self.path.as_ref();
        let place = shown.and_then(|name| self.artifact(name, cx));
        let place = place.map(|one| one.path);
        if place != self.place {
            (self.place, self.content, self.failed) = (place, None, None);
            self.read(window, cx);
        }
    }

    fn turn_to(&mut self, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        self.dir = dir;
        (self.names, self.path, self.content) = (None, None, None);
        (self.failed, self.said, self.list_failed) = (None, None, None);
        self.asked += 1;
        self.open_folders.clear();
        self.rows = Rc::default();
        self.listed = false;
        cx.notify();
    }

    fn open(
        &mut self,
        path: Option<String>,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = &path {
            let folders = path.match_indices('/').map(|(at, _)| path[..at].to_owned());
            self.open_folders.extend(folders);
        }
        (self.path, self.line, self.content) = (path, line, None);
        (self.failed, self.said) = (None, None);
        self.preview = line.is_none()
            && self
                .path
                .as_deref()
                .is_some_and(|p| matches!(extension(p).as_str(), "md" | "markdown"));
        self.asked += 1;
        self.arrange(cx);
        self.place = None;
        if !self.handed {
            self.read(window, cx);
        }
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        let find = self.find.read(cx).value().trim().to_lowercase();
        let Some(names) = &self.names else {
            return;
        };
        self.rows = Rc::new(match find.is_empty() && !self.handed {
            true => tree(names, &self.open_folders),
            false => names
                .iter()
                .filter(|name| name.to_lowercase().contains(&find))
                .map(|name| Node {
                    path: name.clone(),
                    depth: 0,
                    folder: false,
                })
                .collect(),
        });
        cx.notify();
    }

    fn source(&self, path: &str, cx: &App) -> Option<Source> {
        let path = match self.handed {
            true => self.place.clone()?,
            false => path.into(),
        };
        let hub = self.hub.read(cx);
        Some(Source {
            api: hub.api.clone(),
            worker: hub.rows.get(&self.session)?.worker.clone(),
            session: self.session.clone(),
            dir: self.dir.clone(),
            path,
        })
    }

    fn list_files(&mut self, cx: &mut Context<Self>) {
        self.listed = true;
        let hub = self.hub.read(cx);
        let Some(row) = hub.rows.get(&self.session) else {
            return;
        };
        let dir = self.dir.clone();
        let names =
            hub.api
                .session::<Vec<String>>(&row.worker, &self.session, dir.as_deref(), Of::Files);
        when_done(names, cx, move |this, names, cx| {
            if dir != this.dir {
                return;
            }
            match names {
                Ok(names) => {
                    this.list_failed = None;
                    this.names = Some(Rc::new(names));
                    this.arrange(cx);
                }
                Err(error) => this.list_failed = Some(error.to_string().into()),
            }
        });
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let Some(source) = self.source(&path, cx) else {
            return;
        };
        self.asked += 1;
        let mine = self.asked;
        let image = picture(&path).is_some();
        cx.spawn_in(window, async move |this, cx| {
            let got = source.start(image).await;
            let _ = cx.update(|window, cx| {
                this.update(cx, |this, cx| {
                    if mine != this.asked {
                        return;
                    }
                    match got {
                        Ok((size, data)) => this.got(&path, size, data, window, cx),
                        Err(error) => this.failed = Some(error.to_string().into()),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }

    fn got(
        &mut self,
        path: &str,
        size: u64,
        data: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.failed = None;
        if self
            .content
            .as_ref()
            .is_some_and(|old| old.size == size && old.data == data)
        {
            return;
        }
        let shown = text(&data, size > data.len() as u64);
        let look = match (picture(path), shown) {
            (Some(_), _) if size > MOST => {
                Look::Other(t("Картинка слишком большая, чтобы показать."))
            }
            (None, Some(shown))
                if self.handed
                    && size <= MOST
                    && matches!(extension(path).as_str(), "html" | "htm") =>
            {
                Look::Page(shown.to_owned())
            }
            (Some(format), _) => Look::Image(Arc::new(Image::from_bytes(format, data.clone()))),
            (None, Some(shown)) => {
                let shown = shown.strip_suffix('\n').unwrap_or(shown).to_owned();
                let markdown = matches!(extension(path).as_str(), "md" | "markdown");
                let markdown = markdown.then(|| SharedString::from(shown.clone()));
                let editor = match self.content.take().map(|old| old.look) {
                    Some(Look::Text { editor, .. }) => {
                        editor.update(cx, |editor, cx| editor.set_value(shown, window, cx));
                        editor
                    }
                    _ => {
                        let language = extension(path);
                        let editor = cx.new(|cx| {
                            EditorState::new(window, cx)
                                .language(language)
                                .line_number(true)
                                .soft_wrap(false)
                                .default_value(shown)
                        });
                        if let Some(line) = self.line {
                            let at = Position::new(line.saturating_sub(1) as u32, 0);
                            editor.update(cx, |editor, cx| {
                                editor.set_cursor_position(at, window, cx)
                            });
                        }
                        editor
                    }
                };
                Look::Text { editor, markdown }
            }
            (None, None) => Look::Other(t("Это не текст, здесь его не показать.")),
        };
        self.content = Some(Content { size, data, look });
    }

    fn link(&mut self, cx: &mut Context<Self>) {
        #[derive(Deserialize)]
        struct Ticket {
            path: String,
        }
        let Some(path) = self.path.clone() else {
            return;
        };
        let hub = self.hub.read(cx);
        let Some(row) = hub.rows.get(&self.session) else {
            return;
        };
        let full = match (&self.place, &self.dir) {
            (Some(place), _) => place.clone(),
            (None, Some(dir)) => dir.join(&path),
            (None, None) => PathBuf::from(&path),
        };
        let what = json!({ "ticket": {
            "worker": row.worker, "session": self.session, "path": full, "shared": true,
        }});
        let base = hub.api.base().to_owned();
        let ticket = hub.api.host::<Ticket, _>(what);
        self.said = None;
        let mine = self.asked;
        when_done(ticket, cx, move |this, ticket, cx| {
            if mine != this.asked {
                return;
            }
            this.said = Some(match ticket {
                Ok(ticket) => {
                    let address = format!("{base}{}", ticket.path);
                    cx.write_to_clipboard(ClipboardItem::new_string(address));
                    (
                        t("Ссылка скопирована. 24 часа файл откроет любой, у кого она есть").into(),
                        false,
                    )
                }
                Err(error) => (error.to_string().into(), true),
            });
        });
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let path = self.place.clone().or(self.path.as_ref().map(PathBuf::from));
        let hub = self.hub.read(cx);
        let work = path.and_then(|path| download(hub, &self.session, self.dir.clone(), path, cx));
        let Some(work) = work else {
            return;
        };
        self.said = Some((t("Скачиваю…").into(), false));
        let mine = self.asked;
        when_done(work, cx, move |this, said, _| {
            if mine == this.asked {
                this.said = Some(said);
            }
        });
        cx.notify();
    }

    fn entry(&self, at: usize, flat: bool, cx: &mut Context<Self>) -> AnyElement {
        let node = &self.rows[at];
        let (path, folder) = (node.path.clone(), node.folder);
        let on = self.path.as_ref() == Some(&node.path);
        let symbol = match (folder, self.open_folders.contains(&node.path)) {
            (true, true) => IconName::FolderOpen,
            (true, false) => IconName::Folder,
            (false, _) => IconName::File,
        };
        let row = ui::row(SharedString::from(format!("all-{path}")), on, cx);
        ui::reachable(row, cx)
            .role(Role::Button)
            .aria_label(ui::visible(&path))
            .h(ROW)
            .w_full()
            .pl(px(8. + 12. * node.depth as f32))
            .tooltip(ui::tip(ui::visible(&path)))
            .child(ui::symbol(symbol, cx))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(ui::visible(base(&node.path))),
            )
            .when(self.handed, |this| {
                let size = self.artifact(&node.path, cx).map(|one| ui::bytes(one.size));
                this.child(div().flex_1())
                    .children(size.map(|size| muted(size, cx).flex_none()))
            })
            .when(flat && !self.handed, |this| {
                let folder = ui::visible(parent(&node.path));
                this.child(muted(folder, cx).flex_1().min_w_0().truncate())
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                if !folder {
                    return this.open(Some(path.clone()), None, window, cx);
                }
                if !this.open_folders.remove(&path) {
                    this.open_folders.insert(path.clone());
                }
                this.arrange(cx);
            }))
            .into_any_element()
    }

    fn names_view(&self, cx: &mut Context<Self>) -> Div {
        let flat = !self.find.read(cx).value().trim().is_empty();
        let count = self.rows.len();
        let state = match (&self.list_failed, &self.names) {
            (Some(failed), _) => Some(
                v_flex()
                    .p(px(7.))
                    .gap(px(6.))
                    .child(ui::problem(failed.clone(), cx))
                    .child(
                        plain("list-again", t("Повторить"))
                            .on_click(cx.listener(|this, _, _, cx| this.list_files(cx))),
                    ),
            ),
            (None, None) => Some(muted(t("Загружаю…"), cx).p(px(7.))),
            (None, Some(names)) if count == 0 => {
                let words = match names.is_empty() {
                    true if self.handed => t("Агент пока ничего не отдал."),
                    true => t("Файлов нет."),
                    false => t("Ничего не нашлось."),
                };
                Some(muted(words, cx).p(px(7.)))
            }
            _ => None,
        };
        let row = cx.processor(
            move |this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                range.map(|at| this.entry(at, flat, cx)).collect::<Vec<_>>()
            },
        );
        v_flex()
            .h_full()
            .child(div().flex_none().p(px(6.)).when(!self.handed, |this| {
                this.child(Input::new(&self.find).aria_label(t("Найти файл")))
            }))
            .children(state)
            .child(
                div().flex_1().min_h_0().px(px(6.)).child(
                    uniform_list("all-files", count, row)
                        .track_scroll(&self.list)
                        .size_full(),
                ),
            )
    }

    fn viewer(&self, path: &str, narrow: bool, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let handed = self.artifact(path, cx).filter(|_| self.handed);
        let gone = self.handed && handed.is_none() && self.names.is_some();
        let size = self.content.as_ref().map(|content| ui::bytes(content.size));
        let size = size.map(|size| match handed {
            Some(one) => format!("{size}, {}", ui::since(one.time)),
            None => size,
        });
        let markdown = matches!(
            &self.content,
            Some(Content {
                look: Look::Text {
                    markdown: Some(_),
                    ..
                },
                ..
            })
        );
        let view = |preview: bool, label: &'static str, cx: &mut Context<Self>| {
            choice(label, label, self.preview == preview, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.preview = preview;
                    cx.notify();
                },
            ))
        };
        let bar = ui::bar(cx)
            .when(narrow, |bar| {
                bar.child(
                    icon("back", IconName::ArrowLeft, t("К списку файлов"), cx).on_click(
                        cx.listener(|this, _, window, cx| this.open(None, None, window, cx)),
                    ),
                )
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .child(div().truncate().child(ui::visible(base(path))))
                    .children(size.map(|size| muted(size, cx))),
            )
            .when(markdown, |bar| {
                bar.child(view(true, t("Вид"), cx))
                    .child(view(false, t("Текст"), cx))
            })
            .when(!self.handed || self.place.is_some(), |bar| {
                bar.child(
                    icon("link", IconName::Link, t("Ссылка на 24 часа"), cx)
                        .on_click(cx.listener(|this, _, _, cx| this.link(cx))),
                )
                .child(
                    icon("save", IconName::Download, t("Скачать"), cx)
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                )
            });
        let line = |child: Div| {
            child
                .flex_none()
                .px(px(12.))
                .py(px(4.))
                .border_b_1()
                .border_color(p.line)
        };
        let said = self.said.clone().map(|(words, bad)| {
            line(div().text_size(ui::SMALL).child(words))
                .when(bad, |this| this.text_color(p.danger))
        });
        let failed = self.failed.clone().map(|failed| {
            line(h_flex().gap(px(8.)))
                .child(ui::problem(failed, cx))
                .child(
                    plain("read-again", t("Повторить"))
                        .on_click(cx.listener(|this, _, window, cx| this.read(window, cx))),
                )
        });
        let body: AnyElement =
            match &self.content {
                _ if gone => blank(t("Агент удалил этот файл."), cx).into_any_element(),
                None if self.failed.is_some() => div().into_any_element(),
                None => blank(t("Загружаю…"), cx).into_any_element(),
                Some(content) => match &content.look {
                    Look::Image(image) => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(px(16.))
                        .bg(p.bg)
                        .child(
                            img(image.clone())
                                .max_w_full()
                                .max_h_full()
                                .object_fit(ObjectFit::ScaleDown),
                        )
                        .into_any_element(),
                    Look::Page(html) => {
                        let place = self.place.as_deref().and_then(Path::parent);
                        let id = place.map(folder_name).unwrap_or_default();
                        let html = html.clone();
                        let about = t("Страница откроется в браузере без доступа к сети.");
                        v_flex()
                            .size_full()
                            .items_center()
                            .justify_center()
                            .gap(px(10.))
                            .child(muted(about, cx))
                            .child(plain("open-page", t("Открыть в браузере")).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Err(error) = open_page(&id, &html, cx) {
                                        this.said = Some((error.to_string().into(), true));
                                        cx.notify();
                                    }
                                }),
                            ))
                            .into_any_element()
                    }
                    Look::Other(words) => v_flex()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .gap(px(10.))
                        .child(muted(*words, cx))
                        .child(
                            plain("save-file", t("Скачать файл"))
                                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        )
                        .into_any_element(),
                    Look::Text { editor, markdown } => {
                        let cut = content.size > content.data.len() as u64;
                        let shown = match markdown.clone().filter(|_| self.preview) {
                            Some(markdown) => {
                                ui::document(SharedString::from(path.to_owned()), markdown)
                                    .scrollable(true)
                                    .size_full()
                                    .p(px(12.))
                                    .into_any_element()
                            }
                            None => Editor::new(editor)
                                .readonly(true)
                                .appearance(false)
                                .bordered(false)
                                .h(relative(1.))
                                .aria_label(t("Содержимое файла"))
                                .into_any_element(),
                        };
                        v_flex()
                            .size_full()
                            .when(cut, |this| {
                                this.child(line(
                                    div()
                                        .text_color(p.warning)
                                        .text_size(ui::SMALL)
                                        .child(t("Показано начало файла: первые 2 МБ.")),
                                ))
                            })
                            .child(div().flex_1().min_h_0().group("code").child(shown))
                            .into_any_element()
                    }
                },
            };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(bar)
            .children(said)
            .children(failed)
            .child(div().flex_1().min_h_0().w_full().child(body))
    }
}

impl Render for AllFiles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.handed {
            self.follow_artifacts(window, cx);
        } else if !self.listed {
            self.list_files(cx);
        }
        if std::mem::take(&mut self.stale) {
            self.read(window, cx);
        }
        let narrow = self.width > px(0.) && self.width < px(520.);
        let this = cx.entity().downgrade();
        let path = self.path.clone();
        let names = (!narrow || path.is_none()).then(|| {
            let names = self.names_view(cx);
            match narrow {
                true => names.flex_1().min_w_0(),
                false => names
                    .w(px(200.))
                    .flex_none()
                    .border_r_1()
                    .border_color(palette(cx).line),
            }
        });
        let viewer = match &path {
            Some(path) => Some(self.viewer(path, narrow, cx)),
            None if narrow => None,
            None => Some(blank(t("Выберите файл."), cx).flex_1()),
        };
        h_flex()
            .size_full()
            .items_stretch()
            .on_prepaint(measure(this, |this| &mut this.width))
            .children(names)
            .children(viewer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn lines_of_a_patch_and_a_tree_of_names() {
        let patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,2 +1,2 @@\n x\n-y\n+z\n";
        let all = lines(patch);
        let places: Vec<_> = all.iter().map(|l| (l.kind, l.old, l.new)).collect();
        assert_eq!(places, [(' ', 1, 1), ('-', 2, 0), ('+', 0, 2)]);
        assert_eq!(find(&all, (true, 2)), Some(1));
        assert_eq!(find(&all, (false, 2)), Some(2));

        let names = ["b", "a/c/d", "a/e"].map(str::to_owned);
        let shown = |open: &[&str]| {
            let open = open.iter().map(|s| s.to_string()).collect();
            tree(&names, &open)
                .into_iter()
                .map(|node| node.path)
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(&[]), ["a", "b"]);
        assert_eq!(shown(&["a"]), ["a", "a/c", "a/e", "b"]);
        assert_eq!(shown(&["a", "a/c"]), ["a", "a/c", "a/c/d", "a/e", "b"]);
    }
}
