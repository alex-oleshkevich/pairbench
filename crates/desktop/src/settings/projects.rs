use super::add_project;
use super::servers::{self, Pool};
use super::sources::Sources;
use super::{line, list};
use crate::hub::{Hub, Told, when_done};
use crate::theme::palette;
use crate::ui::{self, folder_name, muted, quiet, visible};
use crate::words::{fill, t};
use debil_core::project;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::*;
use pairbench::look::Query;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn example() -> [String; 5] {
    [
        "prepare: npm ci".into(),
        "copy: [.env]".into(),
        "buttons:".into(),
        format!("  {}: npm run dev", t("Запустить")),
        format!("  {}: npm test", t("Тесты")),
    ]
}

pub struct Projects {
    hub: Entity<Hub>,
    cards: BTreeMap<(String, PathBuf), Entity<Project>>,
    pool: Entity<Pool>,
    _told: Subscription,
}

impl Projects {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _told = cx.subscribe_in(&hub, window, |this, _, told: &Told, window, cx| {
            if matches!(told, Told::List) {
                this.sync(window, cx);
                cx.notify();
            }
        });
        let mut projects = Self {
            pool: cx.new(|cx| Pool::new(hub.clone(), cx)),
            hub,
            cards: BTreeMap::new(),
            _told,
        };
        projects.sync(window, cx);
        projects
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.hub.clone();
        let workers = hub.read(cx).workers.values().filter(|w| w.online);
        let all: Vec<(String, PathBuf)> = workers
            .flat_map(|w| w.projects.iter().map(|dir| (w.name.clone(), dir.clone())))
            .collect();
        self.cards.retain(|key, _| all.contains(key));
        for key in all {
            self.cards.entry(key.clone()).or_insert_with(|| {
                let pool = self.pool.clone();
                cx.new(|cx| Project::new(key.0, key.1, hub.clone(), pool, window, cx))
            });
        }
    }
}

impl Render for Projects {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let workers = self.hub.read(cx).workers.values();
        let workers: Vec<_> = workers
            .filter(|w| !w.projects.is_empty())
            .cloned()
            .collect();
        let empty = workers.is_empty();
        let online: Vec<String> = self
            .hub
            .read(cx)
            .workers
            .values()
            .filter(|w| w.online)
            .map(|w| w.name.clone())
            .collect();
        let hub = self.hub.clone();
        let add = ui::solid("add-project", t("Добавить проект")).disabled(online.is_empty());
        let add = match online.as_slice() {
            [_, _, ..] => add
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, _| {
                    online.iter().fold(menu, |menu, name| {
                        let (hub, name) = (hub.clone(), name.clone());
                        menu.item(PopupMenuItem::new(name.clone()).on_click(
                            move |_, window, cx| {
                                let (hub, name) = (hub.clone(), name.clone());
                                window.defer(cx, move |window, cx| {
                                    add_project::open(name, hub, window, cx)
                                });
                            },
                        ))
                    })
                })
                .into_any_element(),
            _ => add
                .on_click(move |_, window, cx| {
                    if let Some(name) = online.first() {
                        add_project::open(name.clone(), hub.clone(), window, cx);
                    }
                })
                .into_any_element(),
        };
        let sections = workers.into_iter().map(|worker| {
            let section = v_flex().gap(px(10.)).child(ui::title(worker.name.clone()));
            if !worker.online {
                return section.child(div().text_color(p.warning).child(t("Воркер не на связи.")));
            }
            let cards = worker.projects.iter();
            section.children(
                cards
                    .filter_map(|dir| self.cards.get(&(worker.name.clone(), dir.clone())).cloned()),
            )
        });
        v_flex()
            .gap(px(14.))
            .child(h_flex().justify_end().child(add))
            .child(muted(
                t("Хуки, MCP-серверы и команды из репозитория работают только после того, как вы доверяете проекту. Остальное работает и без этого."),
                cx,
            ))
            .children(sections)
            .children(empty.then(|| muted(t("Проектов пока нет"), cx)))
    }
}

#[derive(Deserialize)]
struct Known {
    trusted: bool,
    about: project::Project,
}

struct Project {
    worker: String,
    dir: PathBuf,
    hub: Entity<Hub>,
    known: Option<Known>,
    sources: Entity<Sources>,
    pool: Entity<Pool>,
    _pool: Subscription,
    error: String,
    busy: bool,
    example: bool,
}

impl Project {
    fn new(
        worker: String,
        dir: PathBuf,
        hub: Entity<Hub>,
        pool: Entity<Pool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sources =
            cx.new(|cx| Sources::new(worker.clone(), dir.clone(), hub.clone(), window, cx));
        let mut project = Self {
            worker,
            dir,
            hub,
            known: None,
            sources,
            _pool: cx.observe(&pool, |_, _, cx| cx.notify()),
            pool,
            error: String::new(),
            busy: false,
            example: false,
        };
        project.load(cx);
        project
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.error.clear();
        let query = Query::Project(self.dir.clone());
        let work = self.hub.read(cx).api.worker::<Known>(&self.worker, query);
        when_done(work, cx, |this, said, _| {
            this.busy = false;
            match said {
                Ok(known) => this.known = Some(known),
                Err(error) => this.error = error.to_string(),
            }
        });
    }

    fn drop_it(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.error.clear();
        let query = Query::DropProject(self.dir.clone());
        let work = self.hub.read(cx).api.worker::<Value>(&self.worker, query);
        when_done(work, cx, |this, said, _| {
            this.busy = false;
            if let Err(error) = said {
                this.error = error.to_string();
            }
        });
        cx.notify();
    }

    fn trust(&mut self, on: bool, cx: &mut Context<Self>) {
        self.busy = true;
        self.error.clear();
        let query = Query::Trust(self.dir.clone(), on);
        let work = self.hub.read(cx).api.worker::<Value>(&self.worker, query);
        when_done(work, cx, |this, said, cx| match said {
            Ok(_) => this.load(cx),
            Err(error) => {
                this.busy = false;
                this.error = error.to_string();
            }
        });
        cx.notify();
    }
}

fn mono(text: &str) -> Div {
    div()
        .min_w_0()
        .font_family("JetBrains Mono")
        .text_size(ui::SMALL)
        .child(visible(text))
}

fn pair(name: impl Into<SharedString>, value: &str, cx: &App) -> Div {
    h_flex()
        .w_full()
        .items_start()
        .gap(px(12.))
        .child(muted(name, cx).w(px(130.)).flex_none())
        .child(mono(value).flex_1())
}

impl Render for Project {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let name = folder_name(&self.dir);
        let about = v_flex()
            .flex_1()
            .min_w(px(200.))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(name))
                    .child(mono(&self.dir.display().to_string()).text_color(p.muted)),
            )
            .children(self.known.as_ref().map(|known| {
                match known.trusted {
                    true => muted(t("Доверяете: хуки, MCP и команды проекта работают"), cx),
                    false => muted(t("Не доверяете: хуки, MCP и команды проекта выключены"), cx)
                        .text_color(p.warning),
                }
            }));
        let trust = self.known.as_ref().map(|known| {
            let trusted = known.trusted;
            let label = if trusted {
                t("Отозвать доверие")
            } else {
                t("Доверять")
            };
            ui::plain("trust", label)
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, _, cx| this.trust(!trusted, cx)))
        });
        let mut rows = vec![line().child(about).children(trust)];
        if !self.error.is_empty() {
            rows.push(line().child(ui::problem(self.error.clone(), cx)));
        }
        rows.push(line().child(self.sources.clone()));
        rows.push(servers::list(&self.pool, &self.dir, cx));
        rows.push(
            line()
                .child(muted(t("Папка на диске останется"), cx).flex_1())
                .child(
                    ui::plain("drop", t("Убрать из списка"))
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.drop_it(cx))),
                ),
        );
        match &self.known {
            Some(known) => {
                let about = &known.about;
                let empty =
                    about.prepare.is_none() && about.copy.is_empty() && about.buttons.is_empty();
                let body = v_flex().w_full().gap(px(3.));
                let body =
                    if empty {
                        let icon = match self.example {
                            true => IconName::ChevronDown,
                            false => IconName::ChevronRight,
                        };
                        body.items_start()
                            .child(
                                quiet("example", cx)
                                    .icon(icon)
                                    .label(format!(
                                        "{} .pairbench/project.yaml",
                                        t("Настроек нет. Пример")
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.example = !this.example;
                                        cx.notify();
                                    })),
                            )
                            .children(
                                self.example
                                    .then(|| v_flex().children(example().map(|text| mono(&text)))),
                            )
                    } else {
                        let copy: Vec<_> = about
                            .copy
                            .iter()
                            .map(|path| path.display().to_string())
                            .collect();
                        body.children(
                            about
                                .prepare
                                .as_deref()
                                .map(|command| pair(t("Подготовка"), command, cx)),
                        )
                        .children(
                            (!copy.is_empty()).then(|| pair(t("Копируются"), &copy.join(", "), cx)),
                        )
                        .children(about.buttons.iter().map(
                            |(name, command)| pair(fill("Кнопка «{0}»", &[&name]), command, cx),
                        ))
                    };
                rows.push(line().child(body));
            }
            None if self.error.is_empty() => rows.push(line().child(muted(t("Загружаю"), cx))),
            None => {}
        }
        list(rows, cx)
    }
}
