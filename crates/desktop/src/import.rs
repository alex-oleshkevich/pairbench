use crate::hub::{Hub, Told, when_done};
use crate::theme::palette;
use crate::ui::{self, ago, folder_name, muted};
use crate::words::{fill, t};
use debil_core::server::Own;
use debil_core::session::Talk;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{WindowExt as _, v_flex};
use gpui_kit::*;
use pairbench::look::Query;
use pairbench::wire::What;
use std::path::PathBuf;

struct ImportTalks {
    hub: Entity<Hub>,
    worker: String,
    dir: PathBuf,
    word: Entity<InputState>,
    talks: Option<Result<Vec<Talk>, String>>,
    waited: Option<String>,
    _seen: [Subscription; 2],
}

pub fn open(worker: String, dir: PathBuf, hub: Entity<Hub>, window: &mut Window, cx: &mut App) {
    let word = cx.new(|cx| InputState::new(window, cx).placeholder(t("Найти")));
    let field = word.clone();
    let view = cx.new(|cx| {
        let seen = [
            cx.subscribe_in(&hub, window, ImportTalks::told),
            cx.subscribe(&word, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        let api = hub.read(cx).api.clone();
        let talks = api.worker::<Vec<Talk>>(&worker, Query::Talks(dir.clone()));
        when_done(talks, cx, |this: &mut ImportTalks, talks, _| {
            this.talks = Some(talks.map_err(|error| error.to_string()));
        });
        ImportTalks {
            hub,
            worker,
            dir,
            word,
            talks: None,
            waited: None,
            _seen: seen,
        }
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t("Продолжить старый разговор"))
            .w(px(600.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
    field.update(cx, |field, cx| field.focus(window, cx));
}

impl ImportTalks {
    fn told(
        &mut self,
        hub: &Entity<Hub>,
        told: &Told,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match told {
            Told::List => {
                let arrived = self
                    .waited
                    .take_if(|id| hub.read(cx).rows.contains_key(id.as_str()));
                if let Some(id) = arrived {
                    window.close_dialog(cx);
                    hub.update(cx, |hub, cx| hub.open(Some(id), cx));
                }
            }
            Told::Problem(_) => {
                self.waited = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn take(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        let session = uuid::Uuid::new_v4().to_string();
        self.waited = Some(session.clone());
        let what = What::Own(Own::Import { session, file });
        self.hub
            .update(cx, |hub, cx| hub.order(&self.worker, what, cx));
        cx.notify();
    }

    fn shown(&self, cx: &App) -> Vec<&Talk> {
        let word = self.word.read(cx).value().trim().to_lowercase();
        let talks = self.talks.iter().flatten().flatten();
        talks
            .filter(|talk| talk.title.to_lowercase().contains(&word))
            .collect()
    }

    fn line(&self, talk: &Talk, at: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let agent = if talk.agent == "claude" {
            "Claude"
        } else {
            "Codex"
        };
        let (file, waiting) = (talk.file.clone(), self.waited.is_some());
        ui::reachable(ui::row(at, false, cx), cx)
            .w_full()
            .h(px(28.))
            .role(Role::Button)
            .aria_label(talk.title.clone())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(talk.title.replace('\n', " ")),
            )
            .child(muted(format!("{agent}, {}", ago(talk.updated)), cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !waiting {
                    this.take(file.clone(), cx);
                }
            }))
    }
}

impl Render for ImportTalks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.shown(cx).len();
        let words = match &self.talks {
            None => t("Ищу").to_owned(),
            Some(Err(error)) => error.clone(),
            Some(Ok(_)) => t("Разговоров нет.").to_owned(),
        };
        let list = match count {
            0 => muted(words, cx).px(px(9.)).into_any_element(),
            _ => uniform_list(
                "talks",
                count,
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    let shown: Vec<Talk> = this.shown(cx).into_iter().cloned().collect();
                    range
                        .filter_map(|at| Some(this.line(shown.get(at)?, at, cx)))
                        .collect::<Vec<_>>()
                }),
            )
            .size_full()
            .into_any_element(),
        };
        let about = fill(
            "Разговоры Claude Code и Codex из папки {0}. Откроется копия, исходный останется как есть.",
            &[&folder_name(&self.dir)],
        );
        v_flex()
            .w_full()
            .gap(px(10.))
            .child(muted(about, cx))
            .child(Input::new(&self.word).aria_label(t("Найти разговор")))
            .child(
                div()
                    .h(px(360.))
                    .w_full()
                    .p(px(4.))
                    .border_1()
                    .border_color(palette(cx).line)
                    .rounded(px(7.))
                    .child(list),
            )
    }
}
