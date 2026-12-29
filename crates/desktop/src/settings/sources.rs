use crate::hub::Hub;
use crate::ui::{self, choice, muted};
use crate::words::t;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::sources::{About, Issues, Sources as Saved};
use std::path::PathBuf;

fn trackers() -> [(Issues, &'static str); 3] {
    [
        (Issues::Github, "GitHub"),
        (Issues::Linear, "Linear"),
        (Issues::None, t("Не подключать")),
    ]
}

pub struct Sources {
    worker: String,
    dir: PathBuf,
    hub: Entity<Hub>,
    saved: Option<Saved>,
    issues: Issues,
    shown: bool,
    team: Entity<InputState>,
    folder: Entity<InputState>,
    error: String,
    busy: bool,
    _typed: [Subscription; 2],
}

impl Sources {
    pub fn new(
        worker: String,
        dir: PathBuf,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let team = cx.new(|cx| InputState::new(window, cx).placeholder("PAY"));
        let folder = cx.new(|cx| InputState::new(window, cx).placeholder(t("Весь репозиторий")));
        let _typed = [&team, &folder].map(|input| {
            cx.subscribe_in(
                input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    _ => {}
                },
            )
        });
        let mut sources = Self {
            worker,
            dir,
            hub,
            saved: None,
            issues: Issues::Github,
            shown: true,
            team,
            folder,
            error: String::new(),
            busy: false,
            _typed,
        };
        sources.ask(None, window, cx);
        sources
    }

    fn next(&self, cx: &App) -> Saved {
        let folder = self.folder.read(cx).value();
        Saved {
            issues: self.issues,
            team: self.team.read(cx).value().trim().to_owned(),
            docs: self.shown.then(|| folder.trim().into()),
        }
    }

    fn changed(&self, cx: &App) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|saved| *saved != self.next(cx))
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.next(cx);
        let team_missing = next.issues == Issues::Linear && next.team.is_empty();
        if !self.busy && !team_missing && self.changed(cx) {
            self.ask(Some(next), window, cx);
        }
    }

    fn ask(&mut self, sources: Option<Saved>, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.error.clear();
        let what = About::Sources(sources);
        let api = self.hub.read(cx).api.clone();
        let work = api.project::<Saved>(&self.worker, self.dir.clone(), what);
        cx.spawn_in(window, async move |this, cx| {
            let said = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match said {
                    Ok(said) => {
                        this.issues = said.issues;
                        this.shown = said.docs.is_some();
                        let team = said.team.clone();
                        let folder = said.docs.as_ref().map(|dir| dir.display().to_string());
                        this.team
                            .update(cx, |input, cx| input.set_value(team, window, cx));
                        this.folder.update(cx, |input, cx| {
                            input.set_value(folder.unwrap_or_default(), window, cx)
                        });
                        this.saved = Some(said);
                    }
                    Err(error) => this.error = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn labelled(name: &'static str, control: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(8.))
        .child(muted(name, cx).w(px(110.)).flex_none())
        .child(control)
}

impl Render for Sources {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failed =
            (!self.error.is_empty()).then(|| {
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(ui::problem(self.error.clone(), cx))
                    .when(self.saved.is_none(), |this| {
                        this.child(ui::plain("retry", t("Повторить")).on_click(
                            cx.listener(|this, _, window, cx| this.ask(None, window, cx)),
                        ))
                    })
            });
        let body = v_flex().w_full().gap(px(6.)).items_start();
        if self.saved.is_none() {
            return body
                .children(
                    self.error
                        .is_empty()
                        .then(|| muted(t("Загружаю источники"), cx)),
                )
                .children(failed);
        }
        let trackers: Vec<_> = trackers()
            .into_iter()
            .map(|(issues, name)| {
                choice(name, name, self.issues == issues, cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.issues = issues;
                        cx.notify();
                    },
                ))
            })
            .collect();
        let docs: Vec<_> = [
            (true, t("Папка в репозитории")),
            (false, t("Не показывать")),
        ]
        .into_iter()
        .map(|(shown, name)| {
            choice(name, name, self.shown == shown, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.shown = shown;
                    cx.notify();
                },
            ))
        })
        .collect();
        let linear = self.issues == Issues::Linear;
        let save = if self.busy {
            t("Сохраняю…")
        } else {
            t("Сохранить источники")
        };
        let team_missing = linear && self.team.read(cx).value().trim().is_empty();
        body.child(labelled(
            t("Задачи"),
            h_flex().gap(px(2.)).children(trackers),
            cx,
        ))
        .when(linear, |this| {
            let team = div()
                .w(px(260.))
                .child(Input::new(&self.team).aria_label(t("Ключ команды")));
            this.child(labelled(t("Ключ команды"), team, cx)).child(muted(
                t("Нужен секрет LINEAR_API_KEY для api.linear.app с заголовком Authorization: {}"),
                cx,
            ))
        })
        .child(labelled(t("Доки"), h_flex().gap(px(2.)).children(docs), cx))
        .when(self.shown, |this| {
            let folder = div()
                .w(px(260.))
                .child(Input::new(&self.folder).aria_label(t("Папка с доками")));
            this.child(labelled(t("Папка с доками"), folder, cx))
        })
        .when(self.changed(cx), |this| {
            this.child(
                ui::plain("save-sources", save)
                    .disabled(self.busy || team_missing)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
        })
        .children(failed)
    }
}
