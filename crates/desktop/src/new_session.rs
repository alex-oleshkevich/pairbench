use crate::composer::{effort_name, model_name, modes};
use crate::hub::{Hub, Told, when_done};
use crate::keys::Keys;
use crate::session_menu::two_lines;
use crate::settings::connect::Connect;
use crate::theme::palette;
use crate::ui::{self, folder_name, muted, plain, quiet, solid};
use crate::words::{fill, t};
use crate::{import, pull, settings};
use debil_core::event::{Mode, ModelInfo, Prompt};
use debil_core::server::{Ask, NewSession as Order, Place};
use debil_core::store::Tuning;
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::look::{Of, Query};
use pairbench::wire::{AgentInfo, Kind, What, WorkerInfo};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Draft {
    text: String,
    dir: PathBuf,
    local: bool,
    worker: String,
    agent: String,
    /// The last choice for each agent.
    models: HashMap<String, String>,
    efforts: HashMap<String, String>,
}

impl Draft {
    fn read() -> Self {
        let kept = std::fs::read(crate::kept().with_file_name("new.json")).ok();
        kept.and_then(|kept| serde_json::from_slice(&kept).ok())
            .unwrap_or_default()
    }

    fn write(&self) {
        let path = crate::kept().with_file_name("new.json");
        let written = path.parent().map_or(Ok(()), std::fs::create_dir_all);
        let written = written.and_then(|()| std::fs::write(&path, json!(self).to_string()));
        if let Err(error) = written {
            log::warn!("the draft: {error}");
        }
    }
}

/// The agent, the model and the effort that were chosen last, for a session made elsewhere.
pub fn last_choice(agents: &[AgentInfo]) -> Option<(String, Option<String>, Option<String>)> {
    let draft = Draft::read();
    let installed = || agents.iter().filter(|agent| agent.installed);
    let agent = installed()
        .find(|agent| agent.id == draft.agent)
        .or_else(|| installed().find(|agent| agent.id == "claude"))
        .or_else(|| installed().next())?;
    let model = draft.models.get(&agent.id).cloned();
    let effort = draft.efforts.get(&agent.id).cloned();
    Some((agent.id.clone(), model, effort))
}

#[derive(Deserialize)]
struct Folder {
    git: bool,
}

pub struct NewSession {
    hub: Entity<Hub>,
    input: Entity<TextareaState>,
    keys: Entity<Keys>,
    worker: Option<String>,
    agent: Option<String>,
    picked: Option<PathBuf>,
    mode: Mode,
    worktree: bool,
    last_worker: String,
    models: HashMap<String, String>,
    efforts: HashMap<String, String>,
    /// Whether the folder of the worker is a repository, once that was asked.
    git: Option<(String, PathBuf, bool)>,
    more: Vec<PathBuf>,
    error: Option<String>,
    busy: bool,
    adding: Option<(String, Vec<PathBuf>)>,
    connect: Option<Entity<Connect>>,
    from: Option<String>,
    _seen: [Subscription; 2],
}

/// What a session starts with if nobody chose is a model of its own in the list, or not known.
fn shown<'a>(offered: &'a [ModelInfo], chosen: Option<&str>) -> Option<&'a ModelInfo> {
    let id = chosen.unwrap_or("default");
    offered.iter().find(|model| model.id == id)
}

impl NewSession {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = Draft::read();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 14)
                .submit_on_enter(true)
                .placeholder(t("Что сделать?"))
                .default_value(draft.text)
        });
        let _seen = [
            cx.subscribe_in(&hub, window, |this, _, told: &Told, _, cx| {
                if matches!(told, Told::List) {
                    this.listed(cx);
                }
            }),
            cx.subscribe_in(
                &input,
                window,
                |this, input, event: &InputEvent, _, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.start(cx),
                    InputEvent::Change => {
                        let mut draft = Draft::read();
                        draft.text = input.read(cx).value().to_string();
                        draft.write();
                        cx.notify();
                    }
                    _ => {}
                },
            ),
        ];
        input.update(cx, |input, cx| input.focus(window, cx));
        let keys = cx.new(|cx| Keys::new(String::new(), hub.clone(), input.clone(), cx));
        let mut this = Self {
            hub,
            input,
            keys,
            worker: None,
            agent: Some(draft.agent).filter(|agent| !agent.is_empty()),
            picked: Some(draft.dir).filter(|dir| !dir.as_os_str().is_empty()),
            mode: Mode::Smart,
            worktree: !draft.local,
            last_worker: draft.worker,
            models: draft.models,
            efforts: draft.efforts,
            git: None,
            more: vec![],
            error: None,
            busy: false,
            adding: None,
            connect: None,
            from: None,
            _seen,
        };
        this.listed(cx);
        this
    }

    fn listed(&mut self, cx: &mut Context<Self>) {
        let hub = self.hub.read(cx);
        if let Some((name, had)) = &self.adding {
            let new = hub.workers.get(name).and_then(|worker| {
                worker
                    .projects
                    .iter()
                    .find(|dir| !had.contains(dir))
                    .cloned()
            });
            if new.is_some() {
                self.picked = new;
                self.adding = None;
            }
        }
        if hub.online && hub.workers.is_empty() && self.connect.is_none() {
            let own = self.hub.clone();
            self.connect = Some(cx.new(|cx| Connect::new(own, Kind::Worker, cx)));
        }
        self.aim(cx);
        cx.notify();
    }

    /// What may be done about a name that is taken depends on the project.
    fn aim(&self, cx: &mut Context<Self>) {
        let dir = self.worker(cx).and_then(|worker| self.dir(&worker));
        self.keys.update(cx, |keys, cx| {
            keys.project = dir;
            cx.notify();
        });
    }

    fn worker(&self, cx: &App) -> Option<WorkerInfo> {
        let workers = &self.hub.read(cx).workers;
        let last = self.picked.as_ref();
        let chosen = self.worker.as_ref().and_then(|name| workers.get(name));
        chosen
            .or_else(|| workers.get(&self.last_worker).filter(|w| w.online))
            .or_else(|| {
                let has =
                    |w: &&WorkerInfo| w.online && last.is_some_and(|d| w.projects.contains(d));
                workers.values().find(has)
            })
            .or_else(|| workers.values().find(|worker| worker.online))
            .or_else(|| workers.values().next())
            .cloned()
    }

    fn dir(&self, worker: &WorkerInfo) -> Option<PathBuf> {
        self.picked
            .clone()
            .or_else(|| worker.projects.first().cloned())
    }

    fn agent(&self, worker: &WorkerInfo) -> Option<(String, String)> {
        let installed = || worker.agents.iter().filter(|agent| agent.installed);
        let named = |id: &str| installed().find(|agent| agent.id == id);
        let chosen = self.agent.as_deref().and_then(named);
        let agent = chosen
            .or_else(|| named("claude"))
            .or_else(|| installed().next())?;
        Some((agent.id.clone(), agent.name.clone()))
    }

    fn is_git(&self, worker: &str, dir: &Path) -> bool {
        let known = self.git.as_ref();
        known.is_none_or(|(name, own, git)| name != worker || own != dir || *git)
    }

    /// What the form needs from the worker, each asked once.
    fn ask_worker(&mut self, worker: &WorkerInfo, cx: &mut Context<Self>) {
        if !worker.online {
            return;
        }
        if let Some((agent, _)) = self.agent(worker) {
            self.hub
                .update(cx, |hub, cx| hub.ask_offered(&worker.name, &agent, cx));
        }
        let Some(dir) = self.dir(worker) else { return };
        let asked = self.git.as_ref();
        if asked.is_some_and(|(name, own, _)| *name == worker.name && *own == dir) {
            return;
        }
        self.git = Some((worker.name.clone(), dir.clone(), true));
        self.from = None;
        let api = &self.hub.read(cx).api;
        let query = Query::Pulls {
            project: dir.clone(),
            what: Of::Pull,
        };
        let info = api.worker::<pull::Info>(&worker.name, query);
        let (name, own) = (worker.name.clone(), dir.clone());
        let work = api.worker::<Folder>(&worker.name, Query::Folders(dir.clone()));
        when_done(info, cx, move |this, info, _| {
            let asked = this.git.as_ref();
            if asked.is_some_and(|asked| asked.0 == name && asked.1 == own) {
                this.from = info.ok().and_then(|info| info.branch);
            }
        });
        let name = worker.name.clone();
        when_done(work, cx, move |this, folder, _| {
            let asked = this.git.as_mut();
            if let (Ok(folder), Some(asked)) = (folder, asked)
                && asked.0 == name
                && asked.1 == dir
            {
                asked.2 = folder.git;
            }
        });
    }

    fn choose(&mut self, agent: &str, model: Option<String>, effort: Option<String>) {
        for (kept, value) in [(&mut self.models, model), (&mut self.efforts, effort)] {
            match value {
                Some(value) => kept.insert(agent.into(), value),
                None => kept.remove(agent),
            };
        }
        let mut draft = Draft::read();
        draft.models.clone_from(&self.models);
        draft.efforts.clone_from(&self.efforts);
        draft.write();
    }

    /// The model and the effort to ask for; what the worker does not offer any more is left out.
    fn chosen(&self, worker: &str, agent: &str, cx: &App) -> (Option<String>, Option<String>) {
        let offered = self.hub.read(cx).offered(worker, agent);
        let model = self.models.get(agent).cloned();
        let model = model.filter(|id| offered.is_empty() || offered.iter().any(|m| m.id == *id));
        let effort = self.efforts.get(agent).cloned();
        let effort = effort.filter(|effort| {
            let own = shown(offered, model.as_deref());
            own.is_some_and(|m| m.efforts.contains(effort))
        });
        (model, effort)
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        let Some(worker) = self.worker(cx) else {
            return;
        };
        let (Some(dir), Some((agent, _))) = (self.dir(&worker), self.agent(&worker)) else {
            return;
        };
        if self.busy || text.trim().is_empty() {
            return;
        }
        self.busy = true;
        self.error = None;
        let stored = self.keys.update(cx, |keys, cx| {
            keys.project = Some(dir.clone());
            keys.any(cx).then(|| keys.store(cx))
        });
        let Some(stored) = stored else {
            return self.create(text, &worker, dir, agent, cx);
        };
        let own = cx.entity();
        when_done(stored, cx, move |this, stored, cx| {
            match stored {
                true => this.create(text, &worker, dir, agent, cx),
                false => this.busy = false,
            }
            // The session starts also when the person has left this page.
            drop(own);
        });
        cx.notify();
    }

    fn create(
        &mut self,
        text: String,
        worker: &WorkerInfo,
        dir: PathBuf,
        agent: String,
        cx: &mut Context<Self>,
    ) {
        let mut draft = Draft::read();
        draft.dir.clone_from(&dir);
        draft.worker.clone_from(&worker.name);
        draft.write();
        self.last_worker.clone_from(&worker.name);
        let (model, effort) = self.chosen(&worker.name, &agent, cx);
        let worktree = self.worktree && self.is_git(&worker.name, &dir);
        let others = worker
            .projects
            .iter()
            .filter(|d| **d != dir && self.more.contains(d));
        let order = Order {
            extra: others.cloned().collect(),
            dir,
            agent,
            mode: self.mode,
            model,
            tuning: Tuning {
                effort,
                fast: false,
            },
            place: if worktree {
                Place::NewWorktree
            } else {
                Place::Local
            },
            ..Order::default()
        };
        let prompt = Prompt {
            text: text.clone(),
            ..Prompt::default()
        };
        let what = What::Ask(Ask::Create(Box::new(order), prompt));
        let answer = self.hub.update(cx, |hub, _| hub.ask(&worker.name, what));
        cx.spawn(async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            // The text is sent even if the person has left this page.
            if answer.is_ok() {
                let mut draft = Draft::read();
                if draft.text == text {
                    draft.text.clear();
                    draft.write();
                }
                let _ = this.update(cx, |this, cx| {
                    this.keys.update(cx, |keys, cx| keys.release("", cx))
                });
            }
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match answer {
                    Ok(id) => this.hub.update(cx, |hub, cx| hub.open(Some(id), cx)),
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set(
        this: &WeakEntity<Self>,
        cx: &mut App,
        change: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        let _ = this.update(cx, |this, cx| {
            change(this, cx);
            this.aim(cx);
            cx.notify();
        });
    }

    fn project_menu(
        &self,
        worker: &WorkerInfo,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let dir = self.dir(worker);
        let mut dirs = worker.projects.clone();
        if let Some(dir) = dir.as_ref().filter(|dir| !dirs.contains(dir)) {
            dirs.push(dir.clone());
        }
        let others: Vec<PathBuf> = worker
            .projects
            .iter()
            .filter(|d| Some(*d) != dir.as_ref())
            .cloned()
            .collect();
        let extra = others.iter().filter(|d| self.more.contains(d)).count();
        let name = dir.as_deref().map(folder_name);
        let mut label = name.clone().unwrap_or_else(|| t("Проект").into());
        let mut spoken = fill(
            "Проект: {0}",
            &[&dir
                .as_ref()
                .map_or(t("не выбран").into(), |d| d.display().to_string())],
        );
        if extra > 0 {
            label = format!("{label} +{extra}");
            spoken = format!("{spoken}{}", fill(", ещё папок: {0}", &[&extra]));
        }
        let (this, hub) = (cx.weak_entity(), self.hub.clone());
        let (name, online, more) = (worker.name.clone(), worker.online, self.more.clone());
        let had = worker.projects.clone();
        quiet("project", cx)
            .icon(IconName::Folder)
            .label(label)
            .accessibility_label(spoken)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, window, cx| {
                let mut menu = dirs.iter().fold(menu, |menu, d| {
                    let (this, picked) = (this.clone(), d.clone());
                    let words = format!(
                        "{}  {}",
                        folder_name(d),
                        ui::visible(&d.display().to_string())
                    );
                    let item = PopupMenuItem::new(words).checked(Some(d) == dir.as_ref());
                    menu.item(item.on_click(move |_, _, cx| {
                        Self::set(&this, cx, |this, _| this.picked = Some(picked.clone()))
                    }))
                });
                menu = menu.separator();
                if !others.is_empty() {
                    let (this, others, more) = (this.clone(), others.clone(), more.clone());
                    menu = menu.submenu(t("Ещё папки"), window, cx, move |menu, _, _| {
                        others.iter().fold(menu, |menu, d| {
                            let (this, d) = (this.clone(), d.clone());
                            let words = format!("{}  {}", folder_name(&d), d.display());
                            let item = PopupMenuItem::new(words).checked(more.contains(&d));
                            menu.item(item.on_click(move |_, _, cx| {
                                Self::set(&this, cx, |this, _| {
                                    match this.more.iter().position(|m| *m == d) {
                                        Some(at) => drop(this.more.remove(at)),
                                        None => this.more.push(d.clone()),
                                    }
                                })
                            }))
                        })
                    });
                }
                let (this, hub, name, had) = (this.clone(), hub.clone(), name.clone(), had.clone());
                let add = PopupMenuItem::new(t("Добавить проект…")).icon(IconName::Plus);
                menu.item(add.disabled(!online).on_click(move |_, window, cx| {
                    let (this, hub, name) = (this.clone(), hub.clone(), name.clone());
                    let had = had.clone();
                    window.defer(cx, move |window, cx| {
                        let waited = name.clone();
                        Self::set(&this, cx, |this, _| this.adding = Some((waited, had)));
                        settings::add_project::open(name, hub, window, cx);
                    });
                }))
            })
    }

    fn model_menu(
        &self,
        worker: &str,
        agent: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let models = self.hub.read(cx).offered(worker, agent).to_vec();
        let (chosen, effort) = self.chosen(worker, agent, cx);
        let usual = models.iter().any(|m| m.id == "default");
        let model = shown(&models, chosen.as_deref());
        let shown = model.map(|m| m.id.clone());
        let label = model.map_or_else(
            || chosen.clone().unwrap_or_else(|| t("Как у агента").into()),
            model_name,
        );
        let spoken = fill("Модель: {0}", &[&label]);
        let (this, agent) = (cx.weak_entity(), agent.to_owned());
        let (hub, worker) = (self.hub.clone(), worker.to_owned());
        quiet("model", cx)
            .accessibility_label(spoken)
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, cx| {
                let loading = hub.update(cx, |hub, cx| hub.reopen_offered(&worker, &agent, cx));
                let mut menu = menu.max_h(px(420.)).scrollable(true);
                let pick = |id: Option<String>, efforts: &[String], item: PopupMenuItem| {
                    let kept = effort.clone().filter(|effort| efforts.contains(effort));
                    let (this, agent, effort) = (this.clone(), agent.clone(), kept);
                    let item = item.checked(id == shown);
                    item.on_click(move |_, _, cx| {
                        Self::set(&this, cx, |this, _| {
                            this.choose(&agent, id.clone(), effort.clone())
                        })
                    })
                };
                if !usual {
                    menu = menu.item(pick(None, &[], PopupMenuItem::new(t("Как у агента"))));
                }
                for m in &models {
                    let (name, about) = (model_name(m), m.description.clone());
                    let item = two_lines(name, about);
                    menu = menu.item(pick(Some(m.id.clone()), &m.efforts, item));
                }
                if loading {
                    menu = menu.item(PopupMenuItem::new(t("Загружаю…")).disabled(true));
                }
                menu
            })
    }

    fn effort_menu(
        &self,
        worker: &str,
        agent: &str,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (chosen, effort) = self.chosen(worker, agent, cx);
        let offered = self.hub.read(cx).offered(worker, agent);
        let own = shown(offered, chosen.as_deref())?;
        let efforts = own.efforts.clone();
        if efforts.is_empty() {
            return None;
        }
        let name = effort.as_deref().map(effort_name);
        let spoken = fill("Рассуждения: {0}", &[&name.unwrap_or(t("как обычно"))]);
        let label = match name {
            Some(_) => spoken.clone(),
            None => t("Рассуждения").to_owned(),
        };
        let (this, agent) = (cx.weak_entity(), agent.to_owned());
        let button = quiet("effort", cx)
            .accessibility_label(spoken)
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let all = efforts.iter().map(|e| Some(e.clone()));
                std::iter::once(None).chain(all).fold(menu, |menu, value| {
                    let (this, agent, model) = (this.clone(), agent.clone(), chosen.clone());
                    let name = value.as_deref().map_or(t("как обычно"), effort_name);
                    let item = PopupMenuItem::new(name.to_owned()).checked(value == effort);
                    menu.item(item.on_click(move |_, _, cx| {
                        Self::set(&this, cx, |this, _| {
                            this.choose(&agent, model.clone(), value.clone())
                        })
                    }))
                })
            });
        Some(button)
    }

    fn tools(&self, worker: &WorkerInfo, ready: bool, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let agent = self.agent(worker);
        let workers: Vec<(String, bool)> = (self.hub.read(cx).workers.values())
            .map(|w| (w.name.clone(), w.online))
            .collect();
        let (this, own) = (cx.weak_entity(), worker.name.clone());
        let place = (workers.len() > 1).then(|| {
            quiet("worker", cx)
                .label(worker.name.clone())
                .accessibility_label(fill("Воркер: {0}", &[&worker.name]))
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, _| {
                    workers.iter().fold(menu, |menu, (name, online)| {
                        let (this, picked) = (this.clone(), name.clone());
                        let words = match online {
                            true => name.clone(),
                            false => format!("{name}  {}", t("не на связи")),
                        };
                        let item = PopupMenuItem::new(words).checked(*name == own);
                        menu.item(item.on_click(move |_, _, cx| {
                            Self::set(&this, cx, |this, cx| {
                                let has = this.picked.as_ref().is_some_and(|dir| {
                                    let worker = this.hub.read(cx).workers.get(&picked);
                                    worker.is_some_and(|w| w.projects.contains(dir))
                                });
                                if !has {
                                    this.picked = None;
                                }
                                this.worker = Some(picked.clone());
                            })
                        }))
                    })
                })
        });
        let model = agent
            .as_ref()
            .map(|(id, _)| self.model_menu(&worker.name, id, cx));
        let effort = agent
            .as_ref()
            .and_then(|(id, _)| self.effort_menu(&worker.name, id, cx));
        let git = self
            .dir(worker)
            .is_none_or(|dir| self.is_git(&worker.name, &dir));
        let own_modes = agent.as_ref().is_some_and(|(id, _)| {
            let mut agents = worker.agents.iter();
            agents.any(|agent| agent.id == *id && agent.own_modes)
        });
        let (this, agents) = (cx.weak_entity(), worker.agents.clone());
        let chosen = agent.as_ref().map(|(id, _)| id.clone());
        let name = agent.map_or_else(|| t("Нет агента").to_owned(), |(_, name)| name);
        let agents = quiet("agent", cx)
            .accessibility_label(fill("Агент: {0}", &[&name]))
            .label(name)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                agents.iter().fold(menu, |menu, agent| {
                    let (this, id) = (this.clone(), agent.id.clone());
                    let words = match agent.installed {
                        true => agent.name.clone(),
                        false => format!("{}  {}", agent.name, t("не установлен")),
                    };
                    let item = PopupMenuItem::new(words)
                        .checked(chosen.as_ref() == Some(&agent.id))
                        .disabled(!agent.installed);
                    menu.item(item.on_click(move |_, _, cx| {
                        Self::set(&this, cx, |this, _| {
                            this.agent = Some(id.clone());
                            let mut draft = Draft::read();
                            draft.agent.clone_from(&id);
                            draft.write();
                        })
                    }))
                })
            });
        let (this, mode) = (cx.weak_entity(), self.mode);
        let name = modes()
            .iter()
            .find(|(m, ..)| *m == mode)
            .map_or("", |m| m.1);
        let modes = quiet("mode", cx)
            .label(name)
            .accessibility_label(fill("Режим: {0}", &[&name]))
            .when(mode == Mode::Bypass, |button| button.text_color(p.danger))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                modes()
                    .into_iter()
                    .fold(menu, |menu, (value, name, about)| {
                        let this = this.clone();
                        let item = two_lines(name, about);
                        let item = item.checked(value == mode);
                        let item = if value == Mode::Bypass {
                            item.danger()
                        } else {
                            item
                        };
                        menu.item(item.on_click(move |_, _, cx| {
                            Self::set(&this, cx, |this, _| this.mode = value)
                        }))
                    })
            });
        let start = solid(
            "start",
            if self.busy {
                t("Создаю")
            } else {
                t("Начать")
            },
        )
        .disabled(!ready)
        .on_click(cx.listener(|this, _, _, cx| this.start(cx)));
        let project = self.dir(worker).is_some();
        let from = self.from.as_ref().filter(|_| git && self.worktree);
        let start = match project {
            true => start,
            false => {
                let (hub, name) = (self.hub.clone(), worker.name.clone());
                let had = worker.projects.clone();
                let this = cx.weak_entity();
                solid("add-project", t("Добавить проект"))
                    .disabled(!worker.online)
                    .on_click(move |_, window, cx| {
                        let waited = (name.clone(), had.clone());
                        Self::set(&this, cx, |this, _| this.adding = Some(waited));
                        settings::add_project::open(name.clone(), hub.clone(), window, cx);
                    })
            }
        };
        let choices = h_flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .gap(px(2.))
            .child(self.project_menu(worker, cx))
            .children(place)
            .children(project.then_some(agents))
            .children(model.filter(|_| project))
            .children(effort.filter(|_| project))
            .children((project && !own_modes).then_some(modes))
            .children(project.then(|| {
                Checkbox::new("worktree")
                    .label(t("Отдельный worktree"))
                    .checked(self.worktree && git)
                    .disabled(!git)
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        this.worktree = *on;
                        let mut draft = Draft::read();
                        draft.local = !*on;
                        draft.write();
                        cx.notify();
                    }))
            }))
            .children(from.map(|branch| muted(fill("от {0}", &[branch]), cx)))
            .children((!git).then(|| muted(t("Папка не git-репозиторий"), cx)));
        h_flex()
            .w_full()
            .items_end()
            .p(px(6.))
            .gap(px(2.))
            .child(choices)
            .child(start)
    }

    fn first_worker(&self, cx: &mut Context<Self>) -> Div {
        column()
            .child(ui::heading(t("Подключите первый воркер")))
            .child(muted(t("Воркер запускает агентов на вашей машине."), cx))
            .children(self.connect.clone())
    }
}

fn column() -> Div {
    v_flex()
        .w_full()
        .max_w(px(640.))
        .mx_auto()
        .px(px(20.))
        .py(px(24.))
        .gap(px(10.))
}

impl Render for NewSession {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let page = div().id("new-session").size_full().overflow_y_scroll();
        let Some(worker) = self.worker(cx) else {
            let online = self.hub.read(cx).online;
            return page.when(online, |page| page.child(self.first_worker(cx)));
        };
        self.ask_worker(&worker, cx);
        let dir = self.dir(&worker);
        let ready = !self.busy
            && !self.input.read(cx).value().trim().is_empty()
            && dir.is_some()
            && self.agent(&worker).is_some();
        let tools = self.tools(&worker, ready, cx);
        let (keys, project) = (self.keys.clone(), dir.clone());
        let old = dir.filter(|_| worker.online).map(|dir| {
            let name = worker.name.clone();
            h_flex().child(
                plain("import", t("Продолжить разговор из Claude Code или Codex")).on_click(
                    cx.listener(move |this, _, window, cx| {
                        import::open(name.clone(), dir.clone(), this.hub.clone(), window, cx)
                    }),
                ),
            )
        });
        page.child(
            column()
                .pt(px(100.))
                .child(ui::heading(t("Новая сессия")))
                .child(
                    v_flex()
                        .w_full()
                        .border_1()
                        .border_color(p.line)
                        .rounded(px(7.))
                        .bg(p.surface)
                        .child(
                            Textarea::new(&self.input)
                                .bordered(false)
                                .aria_label(t("Задача"))
                                .on_paste(move |item, window, cx| {
                                    let text = item.text().unwrap_or_default();
                                    keys.update(cx, |keys, cx| {
                                        let Some(text) = keys.swap(&text, cx) else {
                                            return false;
                                        };
                                        keys.project.clone_from(&project);
                                        keys.paste(text, window, cx);
                                        true
                                    })
                                }),
                        )
                        .child(div().px(px(8.)).child(self.keys.clone()))
                        .child(tools),
                )
                .children(old)
                .when_some(self.error.clone(), |this, error| {
                    this.child(ui::problem(error, cx))
                })
                .when(!worker.online, |this| {
                    let words = fill("Воркер {0} не на связи.", &[&worker.name]);
                    this.child(div().text_color(p.warning).child(words))
                }),
        )
    }
}
