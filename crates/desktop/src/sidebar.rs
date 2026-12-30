use crate::hub::Hub;
use crate::session_menu;
use crate::theme::palette;
use crate::ui::{self, ago, icon, muted, session_name};
use crate::words::{fill, t};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::wire::{Row, State};
use std::path::PathBuf;

/// The folder of a session that is put off begins with this, and a second of Unix time follows.
const LATER: &str = "later:";

pub fn is_later(row: &Row) -> bool {
    let until = row
        .folder
        .as_deref()
        .and_then(|folder| folder.strip_prefix(LATER));
    let until = until.and_then(|second| second.parse::<u64>().ok());
    row.state != State::Waiting && until.is_some_and(|until| until > debil_core::store::now())
}

fn until(row: &Row) -> Option<String> {
    let second = row.folder.as_deref()?.strip_prefix(LATER)?.parse().ok()?;
    is_later(row).then(|| fill("до {0}", &[&ui::moment(second)]))
}

/// A session that another one of the group started stands right below that one, one step in.
fn nested<'a>(rows: &[&'a Row]) -> Vec<(&'a Row, bool)> {
    let parent = |row: &Row| {
        let id = row.parent.as_ref()?;
        rows.iter().copied().find(|own| own.id == *id)
    };
    let mut out = Vec::new();
    for &row in rows {
        let mut top = row;
        // Bounded, as parents that go round in a circle must not hang the window.
        for _ in 0..rows.len() {
            let Some(above) = parent(top) else { break };
            top = above;
        }
        family(top, false, rows, &mut out);
    }
    out
}

fn family<'a>(row: &'a Row, child: bool, rows: &[&'a Row], out: &mut Vec<(&'a Row, bool)>) {
    if out.iter().any(|(own, _)| own.id == row.id) {
        return;
    }
    out.push((row, child));
    for &own in rows {
        if own.parent.as_ref() == Some(&row.id) {
            family(own, true, rows, out);
        }
    }
}

pub struct Sidebar {
    hub: Entity<Hub>,
    open_later: bool,
    open_done: bool,
    _seen: Subscription,
    _tick: Task<()>,
}

impl Sidebar {
    pub fn new(hub: Entity<Hub>, cx: &mut Context<Self>) -> Self {
        let _tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(30))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        Self {
            _seen: cx.subscribe(&hub, |_, _, told, cx| {
                use crate::hub::Told;
                if matches!(told, Told::List | Told::Opened) {
                    cx.notify();
                }
            }),
            hub,
            open_later: false,
            open_done: false,
            _tick,
        }
    }

    fn session(&self, row: &Row, child: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let on = self.hub.read(cx).current.as_ref() == Some(&row.id);
        let background = row.state == State::Ready && row.commands > 0;
        let (colour, state) = match row.state {
            State::Running => (p.accent, t("Работает")),
            State::Waiting => (p.warning, t("Ждёт вас")),
            State::Failed => (p.danger, t("Ошибка")),
            State::Ready if background => (p.accent, t("Работает в фоне")),
            State::Ready => (transparent_black(), t("Готово")),
        };
        let mark = div().size(px(7.)).flex_none().rounded_full();
        let mark = match row.state {
            State::Running => mark.border_2().border_color(colour),
            _ if background => mark.border_1().border_color(colour),
            _ => mark.bg(colour),
        };
        let mark = div()
            .id("mark")
            .child(mark)
            .when(background, |this| this.tooltip(ui::tip(state)));
        let (id, hub, menu, own) = (
            row.id.clone(),
            self.hub.clone(),
            self.hub.clone(),
            row.clone(),
        );
        let (context, context_row) = (self.hub.clone(), row.clone());
        let group = SharedString::from(format!("row-{}", row.id));
        ui::reachable(ui::row(SharedString::from(row.id.clone()), on, cx), cx)
            .group(group.clone())
            .relative()
            .when(child, |this| this.pl(px(22.)))
            .role(Role::Button)
            .aria_label(format!("{}, {state}", session_name(row)))
            .child(mark)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(row.unread, |this| this.font_weight(FontWeight::SEMIBOLD))
                    .child(session_name(row)),
            )
            .child(
                muted(until(row).unwrap_or_else(|| ago(row.updated)), cx)
                    .group_hover(group.clone(), |style| style.invisible()),
            )
            .child(
                div()
                    .absolute()
                    .right(px(4.))
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .child(
                        icon(
                            SharedString::from(format!("more-{}", row.id)),
                            IconName::Ellipsis,
                            t("Действия с сессией"),
                            cx,
                        )
                        .dropdown_menu(move |list, window, cx| {
                            session_menu::fill(list, &own, &menu, window, cx)
                        }),
                    ),
            )
            .on_click(move |_, _, cx| hub.update(cx, |hub, cx| hub.open(Some(id.clone()), cx)))
            .context_menu(move |list, window, cx| {
                session_menu::fill(list, &context_row, &context, window, cx)
            })
    }

    fn name(text: impl Into<SharedString>, cx: &App) -> Div {
        muted(text, cx)
            .h(px(24.))
            .mt(px(6.))
            .px(px(8.))
            .flex()
            .items_center()
    }

    fn folded(
        &self,
        name: &'static str,
        rows: Vec<&Row>,
        open: bool,
        toggle: fn(&mut Self),
        cx: &Context<Self>,
    ) -> Option<Div> {
        (!rows.is_empty()).then(|| {
            let head = Self::name(format!("{name} {}", rows.len()), cx).id(name);
            let head = ui::reachable(head, cx)
                .role(Role::Button)
                .aria_label(name)
                .aria_expanded(open)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    toggle(this);
                    cx.notify();
                }));
            let shown = nested(&rows).into_iter().filter(|_| open);
            let shown: Vec<_> = shown
                .map(|(row, child)| self.session(row, child, cx))
                .collect();
            v_flex().child(head).children(shown)
        })
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = self.hub.clone();
        let rows = &self.hub.read(cx).rows;
        let mut all: Vec<&Row> = rows.values().filter(|row| row.beside.is_none()).collect();
        all.sort_by_key(|row| std::cmp::Reverse(row.updated));
        let is_pinned = |row: &&Row| row.folder.as_deref() == Some("pinned");
        let is_done = |row: &&Row| row.archived && row.state != State::Waiting;
        let open = || all.iter().copied().filter(|row| !is_done(row));
        let pinned: Vec<&Row> = open().filter(is_pinned).collect();
        let later: Vec<&Row> = open().filter(|row| is_later(row)).collect();
        let done: Vec<&Row> = all.iter().copied().filter(is_done).collect();
        let mut projects: Vec<((&str, &PathBuf), Vec<&Row>)> = Vec::new();
        for row in open().filter(|row| !is_pinned(row) && !is_later(row)) {
            let key = (row.worker.as_str(), &row.project);
            match projects.iter_mut().find(|(own, _)| *own == key) {
                Some((_, own)) => own.push(row),
                None => projects.push((key, vec![row])),
            }
        }
        let pinned = (!pinned.is_empty()).then(|| (t("Закреплённые").to_owned(), pinned));
        let workers = &self.hub.read(cx).workers;
        let projects = projects
            .into_iter()
            .map(|((worker, dir), own)| (ui::project_name(dir, worker, workers.values()), own));
        let groups: Vec<_> = pinned
            .into_iter()
            .chain(projects)
            .map(|(name, own)| {
                let own: Vec<_> = nested(&own)
                    .into_iter()
                    .map(|(row, child)| self.session(row, child, cx))
                    .collect();
                v_flex().child(Self::name(name, cx)).children(own)
            })
            .collect();
        let later = self.folded(
            t("Отложенные"),
            later,
            self.open_later,
            |this| this.open_later = !this.open_later,
            cx,
        );
        let done = self.folded(
            t("Завершённые"),
            done,
            self.open_done,
            |this| this.open_done = !this.open_done,
            cx,
        );
        let state = self.hub.read(cx);
        let empty = match state.online {
            true => t("Сессий пока нет.").to_owned(),
            false => fill("Нет связи с хостом {0}, подключаюсь", &[&state.api.base()]),
        };
        v_flex()
            .size_full()
            .bg(palette(cx).bg)
            .child(
                h_flex()
                    .h(ui::BAR)
                    .flex_none()
                    .pl(px(14.))
                    .pr(px(6.))
                    .child(ui::title(t("Сессии")).flex_1())
                    .child(
                        icon("new", IconName::Plus, t("Новая сессия"), cx)
                            .on_click(move |_, _, cx| hub.update(cx, |hub, cx| hub.open(None, cx))),
                    ),
            )
            .child(
                v_flex()
                    .id("list")
                    .flex_1()
                    .min_h_0()
                    .px(px(6.))
                    .overflow_y_scroll()
                    .when(all.is_empty(), |this| {
                        this.child(muted(empty, cx).p(px(8.)))
                    })
                    .children(groups),
            )
            .child(
                v_flex()
                    .px(px(6.))
                    .pb(px(6.))
                    .max_h(relative(0.5))
                    .id("folded")
                    .overflow_y_scroll()
                    .children(later)
                    .children(done),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn children_stand_below_their_parents() {
        let row = |id: &str, parent: Option<&str>| Row {
            id: id.into(),
            worker: String::new(),
            title: String::new(),
            agent: String::new(),
            project: PathBuf::new(),
            branch: None,
            state: State::Ready,
            commands: 0,
            unread: false,
            archived: false,
            updated: 0,
            folder: None,
            beside: None,
            parent: parent.map(Into::into),
            pull: None,
        };
        let rows = [
            row("child", Some("main")),
            row("other", Some("gone")),
            row("main", None),
            row("grand", Some("child")),
        ];
        let all: Vec<&Row> = rows.iter().collect();
        let shown: Vec<_> = nested(&all)
            .into_iter()
            .map(|(row, child)| (row.id.as_str(), child))
            .collect();
        assert_eq!(
            shown,
            [
                ("main", false),
                ("child", true),
                ("grand", true),
                ("other", false)
            ]
        );
    }
}
