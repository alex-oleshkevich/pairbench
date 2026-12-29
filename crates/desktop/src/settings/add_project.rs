use super::field;
use crate::hub::{Hub, Told};
use crate::theme::palette;
use crate::ui::{self, choice, icon, muted, quiet, symbol};
use crate::words::{fill, t};
use anyhow::Result;
use gpui_kit::assets::IconName;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use pairbench::look::Query;
use serde::Deserialize;
use std::ops::Range;
use std::path::PathBuf;

#[derive(Deserialize)]
struct Folders {
    dir: PathBuf,
    git: bool,
    folders: Vec<(String, bool)>,
}

struct AddProject {
    worker: String,
    hub: Entity<Hub>,
    cloning: bool,
    path: Entity<InputState>,
    address: Entity<InputState>,
    into: Entity<InputState>,
    here: Option<Folders>,
    error: String,
    busy: bool,
    asked: usize,
    dialog: Option<DialogId>,
    _typed: [Subscription; 3],
}

pub fn open(worker: String, hub: Entity<Hub>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| AddProject::new(worker, hub, window, cx));
    let id = super::dialog(t("Добавить проект"), 520., view.clone(), window, cx);
    view.update(cx, |view, cx| {
        view.dialog = Some(id);
        view.path.update(cx, |path, cx| {
            path.focus(window, cx);
            path.select_all(window, cx);
        });
    });
}

impl AddProject {
    fn new(worker: String, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = cx.new(|cx| InputState::new(window, cx).default_value("~"));
        let address =
            cx.new(|cx| InputState::new(window, cx).placeholder("git@github.com:team/app.git"));
        let into = cx.new(|cx| InputState::new(window, cx).default_value("~/projects"));
        let cloned = |this: &mut Self,
                      _: &Entity<InputState>,
                      event: &InputEvent,
                      window: &mut Window,
                      cx: &mut Context<Self>| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.clone_it(window, cx),
            _ => {}
        };
        let _typed = [
            cx.subscribe_in(
                &path,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        this.error.clear();
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {
                        let to = this.typed(cx);
                        this.browse(to, window, cx);
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(&address, window, cloned),
            cx.subscribe_in(&into, window, cloned),
        ];
        let mut view = Self {
            worker,
            hub,
            cloning: false,
            path,
            address,
            into,
            here: None,
            error: String::new(),
            busy: false,
            asked: 0,
            dialog: None,
            _typed,
        };
        view.browse("~".into(), window, cx);
        view
    }

    fn typed(&self, cx: &App) -> PathBuf {
        match self.path.read(cx).value().trim() {
            "" => "~".into(),
            path => path.into(),
        }
    }

    fn browse(&mut self, to: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.asked += 1;
        let mine = self.asked;
        self.error.clear();
        let sent = self.path.read(cx).value();
        let query = Query::Folders(to);
        let work = self.hub.read(cx).api.worker::<Folders>(&self.worker, query);
        cx.spawn_in(window, async move |this, cx| {
            let said = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if mine != this.asked {
                    return;
                }
                match said {
                    Ok(found) => {
                        if this.path.read(cx).value() == sent {
                            let dir = found.dir.display().to_string();
                            this.path.update(cx, |input, cx| {
                                input.set_value(dir, window, cx);
                                if sent == "~" {
                                    input.select_all(window, cx);
                                }
                            });
                        }
                        this.here = Some(found);
                    }
                    Err(error) => this.error = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn finish(
        &mut self,
        work: impl Future<Output = Result<PathBuf>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.error.clear();
        cx.spawn_in(window, async move |this, cx| {
            let said = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match said {
                    Ok(dir) => {
                        this.added(dir, cx);
                        if let Some(id) = this.dialog {
                            window.close_dialog_by_id(id, cx);
                        }
                    }
                    Err(error) => this.error = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // The host lists a project only after its first session, so the list here is told at once.
    fn added(&self, dir: PathBuf, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| {
            if let Some(worker) = hub.workers.get_mut(&self.worker)
                && !worker.projects.contains(&dir)
            {
                worker.projects.push(dir);
                cx.emit(Told::List);
                cx.notify();
            }
        });
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.path.read(cx).value();
        let looked = self
            .here
            .as_ref()
            .filter(|here| self.error.is_empty() && here.dir.to_str() == Some(typed.as_ref()));
        if let Some(dir) = looked.map(|here| here.dir.clone()) {
            return self.finish(async move { Ok(dir) }, window, cx);
        }
        self.busy = true;
        self.error.clear();
        let query = Query::Folders(self.typed(cx));
        let work = self.hub.read(cx).api.worker::<Folders>(&self.worker, query);
        cx.spawn_in(window, async move |this, cx| {
            let said = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match said {
                    Ok(found) => {
                        let dir = found.dir.display().to_string();
                        this.path
                            .update(cx, |input, cx| input.set_value(dir, window, cx));
                        let git = found.git;
                        this.here = Some(found);
                        if git {
                            this.choose(window, cx);
                        }
                    }
                    Err(error) => this.error = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn clone_it(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.address.read(cx).value().trim().to_owned();
        let into = self.into.read(cx).value().trim().to_owned();
        if self.busy || address.is_empty() || into.is_empty() {
            return;
        }
        let api = self.hub.read(cx).api.clone();
        let worker = self.worker.clone();
        let work = async move {
            // git does not know `~`, so the worker is asked where its home is.
            let rest = match into.as_str() {
                "~" => Some(""),
                into => into.strip_prefix("~/"),
            };
            let into = match rest {
                Some(rest) => {
                    let home = Query::Folders("~".into());
                    api.worker::<Folders>(&worker, home).await?.dir.join(rest)
                }
                None => into.into(),
            };
            api.worker::<PathBuf>(&worker, Query::Clone { address, into })
                .await
        };
        self.finish(work, window, cx);
    }

    fn folders(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let p = palette(cx);
        let Some(here) = &self.here else {
            return Vec::new();
        };
        here.folders
            .get(range)
            .unwrap_or_default()
            .iter()
            .map(|(name, git)| {
                let to = here.dir.join(name);
                let row = h_flex()
                    .w_full()
                    .gap(px(7.))
                    .child(symbol(IconName::Folder, cx))
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .children(
                        git.then(|| div().text_size(ui::SMALL).text_color(p.accent).child("git")),
                    );
                div().w_full().h(px(28.)).child(
                    quiet(SharedString::from(name.clone()), cx)
                        .w_full()
                        .accessibility_label(name.clone())
                        .child(row)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.browse(to.clone(), window, cx)
                        })),
                )
            })
            .collect()
    }
}

impl Render for AddProject {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let tabs = [
            (false, fill("Папка на {0}", &[&self.worker])),
            (true, t("Клонировать").into()),
        ]
        .map(|(cloning, label)| {
            let id = if cloning { "tab-clone" } else { "tab-folder" };
            choice(id, label, self.cloning == cloning, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.cloning = cloning;
                    this.error.clear();
                    cx.notify();
                },
            ))
        });
        let body = v_flex()
            .gap(px(10.))
            .pb(px(4.))
            .child(h_flex().gap(px(2.)).children(tabs));
        let error = (!self.error.is_empty()).then(|| ui::problem(self.error.clone(), cx));
        if self.cloning {
            let empty = self.address.read(cx).value().trim().is_empty()
                || self.into.read(cx).value().trim().is_empty();
            let label = if self.busy {
                t("Клонирую")
            } else {
                t("Клонировать")
            };
            return body
                .child(field(
                    t("Адрес репозитория"),
                    Input::new(&self.address)
                        .font_family("JetBrains Mono")
                        .aria_label(t("Адрес репозитория")),
                ))
                .child(field(
                    t("В папку"),
                    Input::new(&self.into)
                        .font_family("JetBrains Mono")
                        .aria_label(t("В папку")),
                ))
                .children(error)
                .child(
                    h_flex().justify_end().child(
                        ui::solid("clone", label)
                            .disabled(self.busy || empty)
                            .on_click(cx.listener(|this, _, window, cx| this.clone_it(window, cx))),
                    ),
                );
        }
        let up = self
            .here
            .as_ref()
            .and_then(|here| here.dir.parent().map(PathBuf::from));
        let failed = !self.error.is_empty();
        let count = match &self.here {
            Some(here) if !failed => here.folders.len(),
            _ => 0,
        };
        let none = (count == 0).then(|| match &self.here {
            _ if failed => ui::problem(self.error.clone(), cx),
            Some(_) => muted(t("Вложенных папок нет."), cx),
            None => muted(t("Загружаю"), cx),
        });
        let repository = self
            .here
            .as_ref()
            .filter(|here| {
                !failed && here.dir.to_str() == Some(self.path.read(cx).value().as_ref())
            })
            .map(|here| here.git);
        let empty = self.path.read(cx).value().trim().is_empty();
        let no_parent = up.is_none();
        body.child(
            h_flex()
                .gap(px(6.))
                .child(
                    icon("up", IconName::ArrowUp, t("Наверх"), cx)
                        .disabled(no_parent)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(up) = up.clone() {
                                this.browse(up, window, cx);
                            }
                        })),
                )
                .child(
                    div().flex_1().child(
                        Input::new(&self.path)
                            .font_family("JetBrains Mono")
                            .aria_label(t("Папка")),
                    ),
                ),
        )
        .child(
            ui::card(cx)
                .h(px(240.))
                .p(px(4.))
                .border_color(p.line)
                .children(none.map(|none| none.p(px(5.))))
                .child(
                    uniform_list("folders", count, cx.processor(Self::folders))
                        .w_full()
                        .flex_1(),
                ),
        )
        .children((repository == Some(false)).then(|| {
            muted(
                t("Это не репозиторий Git: изменений, веток и PR не будет."),
                cx,
            )
            .text_color(p.warning)
        }))
        .child(
            h_flex()
                .gap(px(8.))
                .child(div().flex_1().children(
                    (repository == Some(true)).then(|| muted(t("Это репозиторий git"), cx)),
                ))
                .child(
                    ui::solid("choose", t("Добавить"))
                        .disabled(self.busy || empty)
                        .on_click(cx.listener(|this, _, window, cx| this.choose(window, cx))),
                ),
        )
    }
}
