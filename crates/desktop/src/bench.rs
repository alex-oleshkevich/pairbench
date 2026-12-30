use crate::composer::Composer;
use crate::docs::Docs;
use crate::feed::Feed;
use crate::files;
use crate::flows::Flows;
use crate::hub::{Hub, Screen, Told, Want};
use crate::issues::Issues;
use crate::new_session::NewSession;
use crate::pairing;
use crate::pull;
use crate::request::Requests;
use crate::reviews::Reviews;
use crate::settings::{Settings, add_project};
use crate::sidebar::Sidebar;
use crate::theme::palette;
use crate::ui::{self, icon, muted, quiet};
use crate::words::{fill, many, t};
use crate::work::Work;
use crate::{palette as commands, session_menu, usage};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;

actions!(
    pairbench,
    [
        ShowPalette,
        ToggleSidebar,
        ToggleWork,
        NewSessionHere,
        ShowSettings,
        NextWaiting,
        GoBack,
        CloseWindow
    ]
);

pub fn keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-k", ShowPalette, None),
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-j", ToggleWork, None),
        KeyBinding::new("alt-n", NewSessionHere, None),
        KeyBinding::new("ctrl-,", ShowSettings, None),
        KeyBinding::new("alt-w", NextWaiting, None),
        KeyBinding::new("alt-left", GoBack, None),
        KeyBinding::new("ctrl-q", CloseWindow, None),
    ]);
}

fn screens() -> [(Screen, &'static str, IconName); 4] {
    [
        (Screen::Reviews, t("Ревью"), IconName::GitPullRequest),
        (Screen::Issues, t("Задачи"), IconName::CircleDot),
        (Screen::Docs, t("Доки"), IconName::BookOpen),
        (Screen::Flows, t("Воркфлоу"), IconName::Workflow),
    ]
}

/// A session with what belongs to it.
pub struct Talk {
    feed: Entity<Feed>,
    requests: Entity<Requests>,
    composer: Entity<Composer>,
    focus: FocusHandle,
}

impl Talk {
    pub fn new(session: &str, hub: &Entity<Hub>, window: &mut Window, cx: &mut App) -> Self {
        let own = || (session.to_owned(), hub.clone());
        Self {
            feed: cx.new(|cx| Feed::new(own().0, own().1, window, cx)),
            requests: cx.new(|cx| Requests::new(own().0, own().1, window, cx)),
            composer: cx.new(|cx| Composer::new(own().0, own().1, window, cx)),
            focus: cx.focus_handle(),
        }
    }

    pub fn typing(&self, cx: &App) -> FocusHandle {
        self.composer.focus_handle(cx)
    }

    pub fn view(&self) -> Div {
        v_flex()
            .track_focus(&self.focus)
            .size_full()
            .min_w_0()
            .child(div().flex_1().min_h_0().child(self.feed.clone()))
            .child(self.requests.clone())
            .child(self.composer.clone())
    }
}

enum Page {
    New(Entity<NewSession>),
    Session { talk: Talk, work: Entity<Work> },
    Screen(Screen, AnyView),
    Settings(Entity<Settings>),
}

pub struct Bench {
    hub: Entity<Hub>,
    sidebar: Entity<Sidebar>,
    page: Page,
    shown: Option<String>,
    /// The working area of the session that a screen or the settings cover, so it misses nothing.
    covered: Option<(String, Entity<Work>)>,
    /// The pairing window is on its way to replace this one.
    leaving: bool,
    screen: Option<Screen>,
    settings: Option<&'static str>,
    /// The project the screens are about: a worker and a folder.
    place: Option<(String, PathBuf)>,
    has_sidebar: bool,
    has_work: bool,
    split: f32,
    focus: FocusHandle,
    _panel: Option<Subscription>,
    _told: Subscription,
    _active: Subscription,
    _lost: Subscription,
}

impl Bench {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _told = cx.subscribe_in(&hub, window, Self::told);
        let _active = cx.observe_window_activation(window, |this, window, cx| {
            let active = window.is_window_active();
            this.hub.update(cx, |hub, cx| hub.set_active(active, cx));
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let _lost = cx.on_focus_lost(window, |this, window, cx| {
            let left = window.focus_lost_restore_target(cx);
            let to = match &this.page {
                Page::Session { talk, work } => {
                    let side = work
                        .read(cx)
                        .side_chat()
                        .filter(|side| left.is_some_and(|left| side.focus.contains(&left, window)));
                    side.unwrap_or(talk).composer.focus_handle(cx)
                }
                _ => this.focus.clone(),
            };
            to.focus(window, cx);
            // The focus is moved after the frame is drawn.
            window.defer(cx, |window, _| window.refresh());
        });
        Self {
            sidebar: cx.new(|cx| Sidebar::new(hub.clone(), cx)),
            page: Page::New(cx.new(|cx| NewSession::new(hub.clone(), window, cx))),
            shown: None,
            covered: None,
            leaving: false,
            screen: None,
            settings: None,
            place: None,
            has_sidebar: true,
            has_work: true,
            split: files::recall("split")
                .and_then(|width| width.as_f64())
                .map_or(440., |width| width as f32),
            focus,
            _panel: None,
            hub,
            _told,
            _active,
            _lost,
        }
    }

    pub fn feed(&self) -> Option<Entity<Feed>> {
        match &self.page {
            Page::Session { talk, .. } => Some(talk.feed.clone()),
            _ => None,
        }
    }

    fn told(&mut self, _: &Entity<Hub>, told: &Told, window: &mut Window, cx: &mut Context<Self>) {
        match told {
            Told::Opened => {
                (self.screen, self.settings) = (None, None);
                self.turn(window, cx);
            }
            Told::Problem(text) => window.push_notification(Notification::error(text.clone()), cx),
            Told::Want(want) => self.want(want.clone(), window, cx),
            Told::List if !self.leaving && self.hub.read(cx).refused.is_some() => {
                self.leaving = true;
                pairing::replace(self.hub.read(cx).api.clone(), window, cx);
            }
            Told::List | Told::Head(_) => cx.notify(),
            Told::Items { .. } | Told::Artifacts | Told::Back(_) => {}
        }
    }

    fn want(&mut self, want: Want, window: &mut Window, cx: &mut Context<Self>) {
        match want {
            Want::Screen(screen) => {
                (self.screen, self.settings) = (screen, None);
                self.turn(window, cx);
            }
            Want::Settings(page) => {
                self.settings = page;
                self.turn(window, cx);
            }
            Want::Place(worker, dir) => self.set_place((worker, dir), window, cx),
            Want::Palette => commands::open(self.hub.clone(), window, cx),
            Want::Tab(_) | Want::File { .. } => {
                self.has_work = true;
                let Page::Session { work, .. } = &self.page else {
                    return;
                };
                work.update(cx, |work, cx| work.want(want, window, cx));
            }
            Want::Insert(text) => {
                if let Page::Session { talk, .. } = &self.page {
                    let composer = talk.composer.clone();
                    composer.update(cx, |composer, cx| composer.insert(&text, window, cx));
                }
            }
            Want::Picture(bytes) => {
                if let Page::Session { talk, .. } = &self.page {
                    let composer = talk.composer.clone();
                    composer.update(cx, |composer, cx| composer.add_picture(bytes, cx));
                }
            }
            Want::Attach => {
                if let Page::Session { talk, .. } = &self.page {
                    let composer = talk.composer.clone();
                    composer.update(cx, |composer, cx| composer.choose_files(window, cx));
                }
            }
            Want::SendNow => {
                if let Page::Session { talk, .. } = &self.page {
                    let composer = talk.composer.clone();
                    composer.update(cx, |composer, cx| composer.send(true, window, cx));
                }
            }
            Want::Rewrite { .. } => {}
            Want::Item { session, item } => {
                if self.shown.as_ref() != Some(&session) || self.screen.is_some() {
                    self.hub.update(cx, |hub, cx| hub.open(Some(session), cx));
                }
                if let Some(feed) = self.feed() {
                    feed.update(cx, |feed, cx| feed.show(item, cx));
                }
            }
        }
        cx.notify();
    }

    /// The project of the open session, or the one that was used last.
    fn place(&mut self, cx: &App) -> Option<(String, PathBuf)> {
        let hub = self.hub.read(cx);
        let known = |(worker, dir): &(String, PathBuf)| {
            let worker = hub.workers.get(worker);
            worker.is_some_and(|worker| worker.projects.contains(dir))
        };
        let own = hub
            .row()
            .map(|row| (row.worker.clone(), row.project.clone()));
        let last = hub.rows.values().max_by_key(|row| row.updated);
        let last = last.map(|row| (row.worker.clone(), row.project.clone()));
        let first = hub.workers.values().find_map(|worker| {
            let dir = worker.projects.first()?;
            Some((worker.name.clone(), dir.clone()))
        });
        let all = [self.place.clone(), own, last, first];
        self.place = all.into_iter().flatten().find(known);
        self.place.clone()
    }

    fn set_place(&mut self, place: (String, PathBuf), window: &mut Window, cx: &mut Context<Self>) {
        self.place = Some(place);
        self.turn(window, cx);
    }

    /// Builds the page that belongs to what is open.
    fn turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.hub.clone();
        let current = hub.read(cx).current.clone();
        let covers = self.settings.is_some() || self.screen.is_some() || self.shown != current;
        if covers && let Page::Session { work, .. } = &self.page {
            let work = work.clone();
            work.update(cx, |work, cx| work.cover(cx));
            self.covered = self.shown.take().map(|id| (id, work));
        }
        self.page = if let Some(page) = self.settings {
            Page::Settings(cx.new(|cx| Settings::new(page, hub.clone(), window, cx)))
        } else if let Some(screen) = self.screen {
            let place = self.place(cx);
            Page::Screen(screen, self.screen_view(screen, place, window, cx))
        } else if let Some(id) = &current {
            match std::mem::replace(
                &mut self.page,
                Page::Screen(Screen::Docs, cx.new(|_| Empty).into()),
            ) {
                page @ Page::Session { .. } if self.shown == current => page,
                _ => {
                    let kept = self.covered.take().filter(|(own, _)| own == id);
                    let work = match kept {
                        Some((_, work)) => {
                            work.update(cx, |work, cx| work.uncover(window, cx));
                            work
                        }
                        None => cx.new(|cx| Work::new(id.clone(), hub.clone(), window, cx)),
                    };
                    let talk = Talk::new(id, &hub, window, cx);
                    talk.composer.focus_handle(cx).focus(window, cx);
                    Page::Session { talk, work }
                }
            }
        } else {
            Page::New(cx.new(|cx| NewSession::new(hub.clone(), window, cx)))
        };
        self.shown = match self.page {
            Page::Session { .. } => current,
            _ => None,
        };
        if let Page::Session { work, .. } = &self.page {
            let work = work.clone();
            work.update(cx, |work, cx| work.beside(window, cx));
        }
        let row = self
            .shown
            .as_ref()
            .and_then(|id| self.hub.read(cx).rows.get(id));
        if let Some(row) = row {
            self.place = Some((row.worker.clone(), row.project.clone()));
        }
        self._panel = self.shown.clone().map(|id| {
            let panel = pull::panel(&id, &self.hub, cx);
            cx.observe(&panel, |_, _, cx| cx.notify())
        });
        cx.notify();
    }

    fn screen_view(
        &self,
        screen: Screen,
        place: Option<(String, PathBuf)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyView {
        let Some((worker, dir)) = place else {
            let hub = self.hub.clone();
            return cx.new(|_| NoProjects(hub)).into();
        };
        let hub = self.hub.clone();
        match screen {
            Screen::Reviews => cx
                .new(|cx| Reviews::new(worker, dir, hub, window, cx))
                .into(),
            Screen::Issues => cx
                .new(|cx| Issues::new(worker, dir, hub, window, cx))
                .into(),
            Screen::Docs => cx.new(|cx| Docs::new(worker, dir, hub, window, cx)).into(),
            Screen::Flows => cx.new(|cx| Flows::new(worker, dir, hub, window, cx)).into(),
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hub = self.hub.read(cx);
        let row = hub
            .row()
            .filter(|_| matches!(self.page, Page::Session { .. }))
            .cloned();
        let name = match (&self.page, &row) {
            (Page::Settings(_), _) => t("Настройки").into(),
            (Page::Screen(screen, _), _) => {
                let own = screens().into_iter().find(|(id, ..)| id == screen);
                own.map_or(String::new(), |(_, name, _)| name.into())
            }
            (_, Some(row)) => ui::session_name(row),
            _ => "Pairbench".into(),
        };
        let named = |worker: &str, dir: &PathBuf| {
            ui::project_name(dir, worker, self.hub.read(cx).workers.values())
        };
        let project = match (&self.page, &row) {
            (Page::Screen(..), _) => {
                let place = self.place.as_ref();
                place.map(|(worker, dir)| named(worker, dir))
            }
            (_, Some(row)) => Some(named(&row.worker, &row.project)),
            _ => None,
        };
        let branch = row.as_ref().and_then(|row| {
            let head = self.hub.read(cx).head(&row.id)?;
            if head.meta.worktree.is_some() {
                return row.branch.clone();
            }
            let info = pull::known(&row.id, cx);
            let branch = row.branch.clone().or_else(|| info?.branch.clone());
            let words = branch.into_iter().chain([t("папка проекта").to_owned()]);
            Some(words.collect::<Vec<_>>().join(", "))
        });
        let full = row.as_ref().map(ui::session_name);
        let hub = self.hub.clone();
        let title = div()
            .font_weight(FontWeight::MEDIUM)
            .truncate()
            .child(name.clone());
        ui::bar(cx)
            .bg(palette(cx).bg)
            .when_some(project, |this, project| {
                this.child(muted(project, cx)).child(muted("/", cx))
            })
            .map(|this| match row.clone() {
                None => this.child(title),
                Some(row) => this.child(
                    quiet("session-menu", cx)
                        .label(name)
                        .when_some(full, |this, full| this.tooltip(full))
                        .min_w_0()
                        .flex_shrink_1()
                        .text_color(palette(cx).ink)
                        .dropdown_caret(true)
                        .dropdown_menu(move |menu, window, cx| {
                            session_menu::fill(menu, &row, &hub, window, cx)
                        }),
                ),
            })
            .when_some(branch, |this, branch| {
                this.child(ui::symbol(IconName::GitBranch, cx))
                    .child(muted(branch, cx).min_w_0().truncate())
            })
            .child(div().flex_1())
            .child(
                quiet("palette", cx)
                    .icon(IconName::Search)
                    .label(t("Поиск и команды"))
                    .tooltip_with_action(t("Поиск и команды"), &ShowPalette, None)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.want(Want::Palette, window, cx)),
                    ),
            )
            .child(
                icon("settings", IconName::Settings2, t("Настройки"), cx).on_click(cx.listener(
                    |this, _, window, cx| {
                        let page = this.settings.is_none().then_some("general");
                        this.want(Want::Settings(page), window, cx)
                    },
                )),
            )
    }

    fn status(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hub = self.hub.read(cx);
        let p = palette(cx);
        let session = matches!(self.page, Page::Session { .. });
        let worker = match &self.page {
            Page::Session { .. } => hub.row().map(|row| row.worker.clone()),
            Page::Screen(..) => self.place.as_ref().map(|(worker, _)| worker.clone()),
            _ => None,
        };
        let away = worker
            .as_ref()
            .and_then(|name| hub.workers.get(name))
            .is_some_and(|w| !w.online);
        let words = match (&hub.refused, hub.online, worker) {
            (Some(_), ..) => t("Хост больше не знает это устройство").into(),
            (_, false, _) => fill("Нет связи с хостом {0}, подключаюсь", &[&hub.api.base()]),
            (_, _, Some(name)) if away => fill("Воркер {0} не на связи", &[&name]),
            (_, _, name) => name.unwrap_or_default(),
        };
        let first = hub.waiting().first().map(|row| row.id.clone());
        let runs: usize = hub.workers.values().map(|worker| worker.waiting).sum();
        let asking = hub.waiting().len() + runs;
        let current = hub.current.clone().filter(|_| session);
        h_flex()
            .h(ui::STATUS)
            .flex_none()
            .w_full()
            .px(px(6.))
            .gap(px(4.))
            .border_t_1()
            .border_color(p.line)
            .bg(p.bg)
            .text_size(ui::SMALL)
            .text_color(p.muted)
            .child(
                icon("sessions", IconName::MessageSquare, t("Список сессий"), cx)
                    .when(self.has_sidebar && self.screen.is_none(), |this| {
                        this.text_color(p.accent)
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.sessions(window, cx))),
            )
            .children(screens().map(|(screen, name, symbol)| {
                let on = self.screen == Some(screen);
                let count = if screen == Screen::Flows { runs } else { 0 };
                icon(name, symbol, name, cx)
                    .when(count > 0, |this| {
                        this.label(count.to_string())
                            .accessibility_label(fill("{0}, ждут вас: {1}", &[&name, &count]))
                    })
                    .when(on, |this| this.text_color(p.accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.want(Want::Screen(Some(screen)), window, cx)
                    }))
            }))
            .child(
                div()
                    .px(px(6.))
                    .truncate()
                    .when(!hub.online || away, |this| {
                        this.text_color(p.warning).font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(words),
            )
            .when(asking > 0, |this| {
                this.child(
                    quiet("waiting", cx)
                        .label(many(asking, "ждёт вас", "ждут вас", "ждут вас"))
                        .text_color(p.warning)
                        .on_click(cx.listener(move |this, _, window, cx| match &first {
                            Some(id) => {
                                let id = Some(id.clone());
                                this.hub.update(cx, |hub, cx| hub.open(id, cx))
                            }
                            None => this.want(Want::Screen(Some(Screen::Flows)), window, cx),
                        })),
                )
            })
            .child(div().flex_1())
            .when_some(current, |this, id| {
                this.children(usage::chip(&id, &self.hub, cx)).child(
                    icon("work", IconName::PanelRight, t("Рабочая зона"), cx)
                        .when(self.has_work, |this| this.text_color(p.accent))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.has_work = !this.has_work;
                            cx.notify();
                        })),
                )
            })
    }

    fn sessions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen.is_some() || self.settings.is_some() {
            (self.screen, self.settings) = (None, None);
            self.has_sidebar = true;
            self.turn(window, cx);
        } else {
            self.has_sidebar = !self.has_sidebar;
        }
        cx.notify();
    }

    fn body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let room = f32::from(window.viewport_size().width) - 600.;
        let (width, bench) = (self.split.min(room).max(300.), cx.entity().downgrade());
        let (talk, work) = match &self.page {
            Page::Screen(_, view) => return view.clone().into_any_element(),
            Page::Settings(view) => return view.clone().into_any_element(),
            Page::New(view) => (view.clone().into_any_element(), None),
            Page::Session { talk, work } => (talk.view().into_any_element(), Some(work.clone())),
        };
        h_flex()
            .size_full()
            .items_start()
            .when(self.has_sidebar, |this| {
                let side = div().w(ui::SIDE).h_full().flex_none();
                this.child(
                    side.border_r_1()
                        .border_color(p.line)
                        .child(self.sidebar.clone()),
                )
            })
            .child(div().flex_1().min_w_0().h_full().map(|this| {
                match work.filter(|_| self.has_work) {
                    None => this.child(talk),
                    Some(work) => this.child(
                        h_resizable("split")
                            .on_resize(move |state, _, cx| {
                                if let Some(width) = state.read(cx).sizes().first().copied() {
                                    let width = f32::from(width);
                                    let _ = bench.update(cx, |this, _| this.split = width);
                                    files::remember("split", width.into());
                                }
                            })
                            .child(
                                resizable_panel()
                                    .size(px(width))
                                    .size_range(px(300.)..px(1200.))
                                    .child(talk),
                            )
                            .child(resizable_panel().child(work)),
                    ),
                }
            }))
            .into_any_element()
    }
}

struct NoProjects(Entity<Hub>);

impl Render for NoProjects {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = self.0.clone();
        let workers = self.0.read(cx).workers.values();
        let online = workers.into_iter().find(|w| w.online);
        let online = online.map(|w| w.name.clone());
        let add = ui::solid("add-project", t("Добавить проект"))
            .disabled(online.is_none())
            .on_click(move |_, window, cx| {
                if let Some(worker) = online.clone() {
                    add_project::open(worker, hub.clone(), window, cx);
                }
            });
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(muted(t("Проектов пока нет"), cx))
            .child(add)
    }
}

impl Focusable for Bench {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Bench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .text_size(px(13.))
            .bg(p.surface)
            .text_color(p.ink)
            .on_action(
                cx.listener(|this, _: &ShowPalette, window, cx| {
                    this.want(Want::Palette, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| this.sessions(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleWork, _, cx| {
                this.has_work = !this.has_work;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NewSessionHere, _, cx| {
                this.hub.update(cx, |hub, cx| hub.open(None, cx))
            }))
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                this.want(Want::Settings(Some("general")), window, cx)
            }))
            .on_action(cx.listener(|this, _: &NextWaiting, _, cx| {
                this.hub.update(cx, |hub, cx| {
                    let first = hub.waiting().first().map(|row| row.id.clone());
                    if first.is_some() {
                        hub.open(first, cx);
                    }
                })
            }))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| {
                if this.screen.is_some() || this.settings.is_some() {
                    this.sessions(window, cx);
                }
            }))
            .on_action(|_: &CloseWindow, _, cx| cx.quit())
            .child(self.header(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.body(window, cx)),
            )
            .child(self.status(cx))
    }
}
