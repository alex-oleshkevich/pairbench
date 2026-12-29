use crate::bench::{ToggleSidebar, ToggleWork};
use crate::hub::{Hub, Screen, Tab, Want, when_done};
use crate::settings::{self, general};
use crate::ui::{folder_name, muted, problem, project_name, session_name, symbol, visible};
use crate::words::{fill, is_english, t};
use crate::{composer, move_session, notify, pull, screen, session_menu, side, theme};
use debil_core::server::{Do, Own};
use debil_core::session::Switch;
use gpui_kit::assets::IconName;
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::{WindowExt as _, h_flex};
use gpui_kit::*;
use pairbench::look::Of;
use pairbench::sources::About;
use pairbench::wire::{Row, State};
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
struct Entry {
    icon: IconName,
    label: String,
    about: String,
    run: Run,
}

fn entry(
    icon: IconName,
    label: impl Into<String>,
    about: impl Into<String>,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Entry {
    Entry {
        icon,
        label: label.into(),
        about: about.into(),
        run: Rc::new(run),
    }
}

#[derive(Deserialize)]
struct Found {
    session: String,
    hits: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    item: String,
    text: String,
}

#[derive(Deserialize)]
struct Issue {
    id: String,
    name: String,
    title: String,
}

/// The project of the open session: a worker and a folder.
#[derive(Clone)]
struct Project {
    worker: String,
    dir: PathBuf,
}

/// Shows a screen of the project with this one of its issues or documents open.
fn show(hub: &Entity<Hub>, of: &Project, screen: Screen, what: &str, id: String) -> Run {
    let (hub, of) = (hub.clone(), of.clone());
    let key = screen::key(what, &of.worker, &of.dir);
    Rc::new(move |_: &mut Window, cx: &mut App| {
        screen::keep(&key, Some(id.clone()), cx);
        hub.update(cx, |hub, cx| {
            let place = Want::Place(of.worker.clone(), of.dir.clone());
            hub.want(place, cx);
            hub.want(Want::Screen(Some(screen)), cx);
        })
    })
}

struct Palette {
    project: Option<Project>,
    issues: Vec<Issue>,
    docs: Vec<String>,
    hub: Entity<Hub>,
    state: Entity<CommandState>,
    commands: Vec<Entry>,
    files: Vec<String>,
    said: Vec<Entry>,
    error: Option<String>,
    query: String,
    _search: Task<()>,
}

fn go(hub: &Entity<Hub>, id: &str, cx: &mut App) {
    hub.update(cx, |hub, cx| {
        match hub.rows.get(id).and_then(|row| row.beside.clone()) {
            Some(main) => {
                hub.open(Some(main), cx);
                hub.open_beside(Some(id.into()), cx);
            }
            None => hub.open(Some(id.into()), cx),
        }
    });
}

fn want(hub: &Entity<Hub>, icon: IconName, label: &str, about: &str, wanted: Want) -> Entry {
    let hub = hub.clone();
    entry(icon, label, about, move |_, cx| {
        hub.update(cx, |hub, cx| hub.want(wanted.clone(), cx))
    })
}

/// A part of the open session, which a screen may be covering.
fn part(hub: &Entity<Hub>, id: &str, icon: IconName, label: &str, tab: Tab) -> Entry {
    let (hub, id) = (hub.clone(), id.to_owned());
    entry(icon, label, "", move |_, cx| {
        hub.update(cx, |hub, cx| {
            hub.open(Some(id.clone()), cx);
            hub.want(Want::Tab(tab), cx);
        })
    })
}

fn tell(hub: &Entity<Hub>, id: &str, icon: IconName, label: &str, about: &str, what: Do) -> Entry {
    let (hub, id) = (hub.clone(), id.to_owned());
    entry(icon, label, about, move |_, cx| {
        hub.update(cx, |hub, cx| hub.tell(&id, what.clone(), cx))
    })
}

/// A button of the message box of the open session.
fn press(hub: &Entity<Hub>, id: &str, icon: IconName, label: &str, wanted: Want) -> Entry {
    let (hub, id) = (hub.clone(), id.to_owned());
    entry(icon, label, "", move |_, cx| {
        hub.update(cx, |hub, cx| {
            hub.open(Some(id.clone()), cx);
            hub.want(wanted.clone(), cx);
        })
    })
}

/// What the session menu and the message box offer, as they are now.
fn more(hub: &Entity<Hub>, row: &Row, cx: &App) -> Vec<Entry> {
    let id = row.id.as_str();
    let state = hub.read(cx);
    let folder = |icon, label: &str, what| tell(hub, id, icon, label, "", Do::Folder(what));
    let mut all = vec![press(
        hub,
        id,
        IconName::Paperclip,
        t("Приложить файл"),
        Want::Attach,
    )];
    if composer::written(id, cx) {
        let mut send = press(
            hub,
            id,
            IconName::Send,
            t("Отправить сейчас"),
            Want::SendNow,
        );
        send.about = "Ctrl Enter".into();
        all.push(send);
    }
    if let Some(head) = state.head(id) {
        let meta = &head.meta;
        for mode in &head.agent_modes {
            let label = fill("Режим: {0}", &[&mode.name]);
            let what = Do::AgentMode(mode.id.clone());
            all.push(tell(hub, id, IconName::Pencil, &label, "", what));
        }
        let agents = state.worker_of(id).map_or(&[][..], |w| w.agents.as_slice());
        let own = agents.iter().any(|a| a.id == row.agent && a.own_modes);
        if head.agent_modes.is_empty() && !own {
            for (mode, name, _) in composer::modes() {
                let label = fill("Режим: {0}", &[&name]);
                all.push(tell(hub, id, IconName::Pencil, &label, "", Do::Mode(mode)));
            }
        }
        if meta.queue_paused && !meta.held && !meta.queue.is_empty() {
            let label = t("Продолжить очередь");
            all.push(tell(hub, id, IconName::Play, label, "", Do::ResumeQueue));
        }
        if meta.goal.is_some() {
            let label = t("Снять цель");
            all.push(tell(hub, id, IconName::X, label, "", Do::DropGoal));
        }
        if meta.switch.is_some() {
            let (hub, session, agent) = (hub.clone(), row.id.clone(), row.agent.clone());
            let label = t("Отменить смену агента");
            all.push(entry(IconName::X, label, "", move |_, cx| {
                let what = Own::Switch {
                    session: session.clone(),
                    to: Switch {
                        agent: agent.clone(),
                        ..Switch::default()
                    },
                };
                hub.update(cx, |hub, cx| hub.tell_own(&session, what, cx));
            }));
        }
        for task in &head.tasks {
            let label = fill("Остановить: {0}", &[&visible(&task.title)]);
            let what = Do::StopTask(task.id.clone());
            all.push(tell(hub, id, IconName::CircleStop, &label, "", what));
        }
    }
    if composer::waiting(id, cx).is_some() {
        let (hub, session) = (hub.clone(), row.id.clone());
        let label = t("Отменить отложенное сообщение");
        all.push(entry(IconName::X, label, "", move |_, cx| {
            composer::unplan(&hub, &session, cx);
        }));
    }
    if session_menu::put_off(row) {
        let label = t("Вернуть из отложенных");
        all.push(folder(IconName::Clock, label, None));
    } else {
        let soon = Some(session_menu::in_hours(3));
        all.push(folder(IconName::Clock, t("Отложить на 3 часа"), soon));
        let tomorrow = Some(session_menu::until_tomorrow());
        all.push(folder(IconName::Clock, t("Отложить до завтра"), tomorrow));
    }
    let label = t("Отметить непрочитанной");
    all.push(tell(hub, id, IconName::Mail, label, "", Do::Unread(true)));
    if let Some((extra, free)) = session_menu::folders(state, row)
        && !matches!(row.state, State::Running | State::Waiting)
    {
        for dir in free {
            let label = fill("Добавить папку {0}", &[&folder_name(&dir)]);
            let what = Do::AddFolder(dir);
            all.push(tell(hub, id, IconName::FolderPlus, &label, "", what));
        }
        for dir in extra {
            let label = fill("Убрать папку {0}", &[&folder_name(&dir)]);
            let what = Do::DropFolder(dir);
            all.push(tell(hub, id, IconName::FolderMinus, &label, "", what));
        }
    }
    if session_menu::movable(state, row) {
        let (hub, row) = (hub.clone(), row.clone());
        let label = t("Перенести на другой воркер…");
        all.push(entry(
            IconName::ArrowRightLeft,
            label,
            "",
            move |window, cx| move_session::open(hub.clone(), row.clone(), window, cx),
        ));
    }
    let (hub, session) = (hub.clone(), row.id.clone());
    all.push(entry(
        IconName::Trash,
        t("Удалить сессию"),
        "",
        move |window, cx| session_menu::delete(hub.clone(), session.clone(), window, cx),
    ));
    all
}

/// The settings, one entry for each section and choice.
fn choices(hub: &Entity<Hub>) -> Vec<Entry> {
    let mut all: Vec<Entry> = settings::pages()
        .into_iter()
        .map(|(page, name)| {
            let label = fill("Настройки: {0}", &[&name]);
            let wanted = Want::Settings(Some(page));
            want(hub, IconName::Settings2, &label, "", wanted)
        })
        .collect();
    for (mode, id, name) in general::themes() {
        let hub = hub.clone();
        let label = fill("Тема: {0}", &[&name]);
        all.push(entry(IconName::SunMoon, label, "", move |window, cx| {
            theme::apply(mode, window, cx);
            window.refresh();
            keep(&hub, "theme", json!(mode.map(|_| id)), cx);
        }));
    }
    let language = crate::setting("language");
    let english = language.as_str().map_or_else(is_english, |id| id == "en");
    let (other, name) = match english {
        true => ("ru", "\u{420}\u{443}\u{441}\u{441}\u{43a}\u{438}\u{439}"),
        false => ("en", "English"),
    };
    let own = hub.clone();
    all.push(entry(
        IconName::Languages,
        fill("Язык: {0}", &[&name]),
        t("Подействует со следующего запуска"),
        move |_, cx| keep(&own, "language", json!(other), cx),
    ));
    let own = hub.clone();
    all.push(entry(
        IconName::Bell,
        t("Уведомления"),
        "",
        move |_, cx| keep(&own, "notify", json!(!notify::wanted()), cx),
    ));
    all
}

fn keep(hub: &Entity<Hub>, name: &str, value: serde_json::Value, cx: &mut App) {
    if let Err(error) = crate::set_setting(name, value) {
        hub.update(cx, |hub, cx| hub.problem(format!("{error:#}"), cx));
    }
}

fn commands(hub: &Entity<Hub>, row: Option<&Row>, cx: &App) -> Vec<Entry> {
    let new = hub.clone();
    let mut all = vec![
        entry(
            IconName::Plus,
            t("Новая сессия"),
            "Alt N",
            move |_, cx| new.update(cx, |hub, cx| hub.open(None, cx)),
        ),
        entry(
            IconName::MessageSquare,
            t("Список сессий"),
            "Ctrl B",
            |window, cx| window.dispatch_action(Box::new(ToggleSidebar), cx),
        ),
        entry(
            IconName::PanelRight,
            t("Рабочая зона"),
            "Ctrl J",
            |window, cx| window.dispatch_action(Box::new(ToggleWork), cx),
        ),
        want(
            hub,
            IconName::Settings2,
            t("Настройки"),
            "",
            Want::Settings(Some("general")),
        ),
        want(
            hub,
            IconName::Smartphone,
            t("Подключить устройство"),
            "",
            Want::Settings(Some("devices")),
        ),
    ];
    if let Some(row) = row {
        let id = row.id.as_str();
        let pinned = row.folder.as_deref() == Some("pinned");
        let (beside, beside_id) = (hub.clone(), row.id.clone());
        let (named, own) = (hub.clone(), row.clone());
        let (forked, fork_id) = (hub.clone(), row.id.clone());
        all.extend([
            part(hub, id, IconName::File, t("Файлы и изменения"), Tab::Files),
            part(
                hub,
                id,
                IconName::SquareTerminal,
                t("Терминал"),
                Tab::Terminal,
            ),
            entry(
                IconName::MessageCircle,
                t("Боковой чат"),
                "",
                move |_, cx| side::open(&beside, beside_id.clone(), cx),
            ),
            part(hub, id, IconName::Globe, t("Браузер"), Tab::Browser),
            tell(
                hub,
                id,
                IconName::Shrink,
                t("Сжать разговор"),
                "",
                composer::compact(),
            ),
            tell(
                hub,
                id,
                IconName::Search,
                t("Проверить изменения вторым агентом"),
                t("Ревью агентом"),
                Do::Review(None),
            ),
            entry(
                IconName::Ellipsis,
                t("Переименовать сессию"),
                "",
                move |window, cx| session_menu::rename(named.clone(), &own, window, cx),
            ),
            tell(
                hub,
                id,
                IconName::Pin,
                if pinned {
                    t("Открепить сессию")
                } else {
                    t("Закрепить сессию")
                },
                "",
                Do::Folder((!pinned).then(|| "pinned".into())),
            ),
            tell(
                hub,
                id,
                IconName::Check,
                session_menu::done_label(row),
                "",
                Do::Done(!row.archived),
            ),
            entry(
                IconName::GitFork,
                t("Копия разговора"),
                t("Файлы общие с этой сессией"),
                move |_, cx| forked.update(cx, |hub, cx| hub.copy_of(&fork_id, Do::Duplicate, cx)),
            ),
        ]);
        let works = matches!(row.state, State::Running | State::Waiting) || row.commands > 0;
        if works {
            for (label, what) in [
                (t("Остановить агента"), Do::Stop),
                (t("Остановить всё в сессии"), Do::StopAll),
            ] {
                all.push(tell(hub, id, IconName::CircleStop, label, "", what));
            }
        }
        if !pull::known(id, cx).is_some_and(|info| !info.remote) {
            let icon = IconName::GitPullRequest;
            all.push(part(hub, id, icon, "Pull request", Tab::Pull));
        }
        let state = hub.read(cx);
        let android = state.workers.get(&row.worker);
        if android.is_some_and(|worker| worker.android.contains(&row.project)) {
            let icon = IconName::Smartphone;
            all.push(part(hub, id, icon, t("Эмулятор"), Tab::Device));
        }
        all.extend(more(hub, row, cx));
    }
    let first = hub.read(cx).waiting().first().map(|row| row.id.clone());
    if let Some(first) = first {
        let hub = hub.clone();
        let label = t("К сессии, которая ждёт вас");
        all.push(entry(
            IconName::MessageSquare,
            label,
            "Alt W",
            move |_, cx| go(&hub, &first, cx),
        ));
    }
    all.extend([
        want(
            hub,
            IconName::GitPullRequest,
            t("Ревью"),
            "",
            Want::Screen(Some(Screen::Reviews)),
        ),
        want(
            hub,
            IconName::CircleDot,
            t("Задачи"),
            "",
            Want::Screen(Some(Screen::Issues)),
        ),
        want(
            hub,
            IconName::BookOpen,
            t("Доки"),
            "",
            Want::Screen(Some(Screen::Docs)),
        ),
        want(
            hub,
            IconName::Workflow,
            t("Воркфлоу"),
            "",
            Want::Screen(Some(Screen::Flows)),
        ),
    ]);
    all.extend(choices(hub));
    all
}

pub fn open(hub: Entity<Hub>, window: &mut Window, cx: &mut App) {
    let state = cx.new(|cx| CommandState::new(window, cx));
    let view = cx.new(|cx| {
        let row = hub.read(cx).row().cloned();
        if let Some(row) = &row {
            let api = hub.read(cx).api.clone();
            let files = api.session::<Vec<String>>(&row.worker, &row.id, None, Of::Files);
            cx.spawn(async move |this, cx| {
                // Without the list there are just no files to find.
                let Ok(files) = files.await else { return };
                let _ = this.update(cx, |this: &mut Palette, cx| {
                    this.files = files;
                    cx.notify();
                });
            })
            .detach();
        }
        let project = row.as_ref().map(|row| Project {
            worker: row.worker.clone(),
            dir: row.project.clone(),
        });
        if let Some(Project { worker, dir }) = project.clone() {
            let api = hub.read(cx).api.clone();
            let issues = api.project::<Vec<Issue>>(&worker, dir.clone(), About::Issues);
            when_done(issues, cx, |this: &mut Palette, issues, _| {
                this.issues = issues.unwrap_or_default();
            });
            let docs = api.project::<Vec<String>>(&worker, dir, About::Docs);
            when_done(docs, cx, |this: &mut Palette, docs, _| {
                this.docs = docs.unwrap_or_default();
            });
        }
        Palette {
            project,
            issues: vec![],
            docs: vec![],
            commands: commands(&hub, row.as_ref(), cx),
            hub,
            state: state.clone(),
            files: vec![],
            said: vec![],
            error: None,
            query: String::new(),
            _search: Task::ready(()),
        }
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .w(px(600.))
            .p_0()
            .close_button(false)
            .child(view.clone())
    });
    state.update(cx, |state, cx| state.focus(window, cx));
}

impl Palette {
    fn search(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query;
        self.said.clear();
        self.error = None;
        let wanted = self.query.trim().to_owned();
        self._search = if wanted.chars().count() < 2 {
            Task::ready(())
        } else {
            let api = self.hub.read(cx).api.clone();
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let found: anyhow::Result<Vec<Found>> = api.host(json!({ "search": wanted })).await;
                let _ = this.update(cx, |this, cx| {
                    match found {
                        Ok(found) => this.said = this.hits(found, cx),
                        Err(error) => this.error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            })
        };
        cx.notify();
    }

    fn hits(&self, found: Vec<Found>, cx: &App) -> Vec<Entry> {
        let rows = &self.hub.read(cx).rows;
        let mut said = vec![];
        for Found { session, hits } in found {
            let about = rows
                .get(&session)
                .map_or(t("Новая сессия").into(), session_name);
            for Hit { item, text } in hits {
                let (hub, session) = (self.hub.clone(), session.clone());
                let label = visible(&text.replace('\n', " "));
                said.push(entry(
                    IconName::MessageSquare,
                    label,
                    about.clone(),
                    move |_, cx| {
                        let side = hub
                            .read(cx)
                            .rows
                            .get(&session)
                            .is_some_and(|r| r.beside.is_some());
                        if side {
                            return go(&hub, &session, cx);
                        }
                        let wanted = Want::Item {
                            session: session.clone(),
                            item: item.clone(),
                        };
                        hub.update(cx, |hub, cx| hub.want(wanted, cx))
                    },
                ));
            }
        }
        said
    }

    fn found(&self, cx: &App) -> Vec<Entry> {
        let lower = self.query.to_lowercase();
        let words: Vec<&str> = lower.split_whitespace().collect();
        let fits = |label: &str, about: &str| {
            let text = format!("{label} {about}").to_lowercase();
            words.iter().all(|word| text.contains(word))
        };
        let mut rows: Vec<&Row> = self
            .hub
            .read(cx)
            .rows
            .values()
            .filter(|row| row.beside.is_none())
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.updated));
        let workers = &self.hub.read(cx).workers;
        let sessions = rows.into_iter().map(|row| {
            let (hub, id) = (self.hub.clone(), row.id.clone());
            let about = project_name(&row.project, &row.worker, workers.values());
            entry(
                IconName::MessageSquare,
                session_name(row),
                about,
                move |_, cx| go(&hub, &id, cx),
            )
        });
        let commands = self.commands.iter().filter(|e| fits(&e.label, &e.about));
        let mut commands = commands.cloned();
        if words.is_empty() {
            let mut found: Vec<Entry> = sessions.take(6).collect();
            found.extend(commands.take(9));
            return found;
        }
        let mut found: Vec<Entry> = commands.by_ref().take(20).collect();
        found.extend(sessions.filter(|e| fits(&e.label, &e.about)).take(8));
        let files = self.files.iter().filter_map(|path| {
            let name = folder_name(Path::new(path));
            fits(&name, path).then_some((name, path))
        });
        found.extend(files.take(12).map(|(name, path)| {
            let (hub, path) = (self.hub.clone(), path.clone());
            let id = hub.read(cx).current.clone();
            entry(
                IconName::File,
                visible(&name),
                visible(&path),
                move |_, cx| {
                    let file = Want::File {
                        path: PathBuf::from(&path),
                        line: None,
                    };
                    hub.update(cx, |hub, cx| {
                        hub.open(id.clone(), cx);
                        hub.want(file, cx);
                    })
                },
            )
        }));
        let Some(of) = &self.project else {
            return found;
        };
        let issues = self.issues.iter().filter_map(|issue| {
            let label = visible(&format!("{} {}", issue.name, issue.title));
            fits(&label, "").then(|| Entry {
                icon: IconName::CircleDot,
                label,
                about: t("Задача").into(),
                run: show(&self.hub, of, Screen::Issues, "issue", issue.id.clone()),
            })
        });
        found.extend(issues.take(8));
        let docs = self.docs.iter().filter(|path| fits(path, ""));
        found.extend(docs.take(8).map(|path| Entry {
            icon: IconName::BookOpen,
            label: visible(path),
            about: t("Документ").into(),
            run: show(&self.hub, of, Screen::Docs, "doc", path.clone()),
        }));
        found
    }
}

fn item(entry: &Entry) -> CommandItem {
    let (icon, label, about) = (entry.icon, entry.label.clone(), entry.about.clone());
    CommandItem::new().label(label.clone()).child(move |_, cx| {
        h_flex()
            .w_full()
            .min_w_0()
            .gap(px(8.))
            .child(symbol(icon, cx))
            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
            .child(muted(about.clone(), cx).max_w(relative(0.4)).truncate())
    })
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let groups = [
            (None, self.found(cx)),
            (Some(t("В разговорах")), self.said.clone()),
        ];
        let mut runs: Vec<Vec<Run>> = Vec::new();
        let mut command = Command::new(&self.state)
            .bordered(false)
            .filterable(false)
            .max_h(px(400.))
            .placeholder(t("Команда, сессия, файл или слова из разговора"))
            .aria_label(t("Команда, сессия или файл"))
            .empty(|_, _, cx| muted(t("Ничего не нашлось."), cx).p(px(12.)));
        // The kit counts sections by the groups it was given, so empty ones are left out.
        for (name, list) in groups.into_iter().filter(|(_, list)| !list.is_empty()) {
            runs.push(list.iter().map(|entry| entry.run.clone()).collect());
            let group = CommandGroup::new().items(list.iter().map(item));
            command = command.group(match name {
                Some(name) => group.label(name),
                None => group,
            });
        }
        if let Some(error) = self.error.clone() {
            command =
                command.footer(move |_, _, cx| problem(error.clone(), cx).px(px(14.)).py(px(6.)));
        }
        let this = cx.weak_entity();
        command
            .on_query(move |text, _, cx| {
                let _ = this.update(cx, |this, cx| this.search(text.to_owned(), cx));
            })
            .on_confirm(move |path, window, cx| {
                let Some(run) = runs.get(path.section).and_then(|group| group.get(path.row)) else {
                    return;
                };
                let run = run.clone();
                window.close_dialog(cx);
                run(window, cx);
            })
    }
}
