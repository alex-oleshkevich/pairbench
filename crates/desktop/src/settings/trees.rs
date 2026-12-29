use super::{line, list};
use crate::hub::{Hub, when_done};
use crate::theme::palette;
use crate::ui::{self, bytes, choice, muted, quiet, session_name, visible};
use crate::words::{fill, many, t};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::*;
use pairbench::look::Query;
use pairbench::tidy::{Compact, Rules};
use serde::Deserialize;
use serde_json::Value;
use std::path::PathBuf;

#[derive(Deserialize)]
struct Tree {
    path: PathBuf,
    branch: Option<String>,
    sessions: Vec<String>,
    size: u64,
    kept: Option<String>,
}

fn why(kept: &str) -> String {
    let known = match kept {
        "It is in use." => t("Используется"),
        "Something is running in it." => t("В нём что-то работает"),
        "It is locked with git worktree lock." => t("Заблокирован через git worktree lock"),
        "No session is known for it, so it is left alone." => t("Сессии нет, сам не удаляется"),
        _ => {
            return match kept.strip_suffix(" files are not committed.") {
                Some(count) => fill("Не закоммичено файлов: {0}", &[&count]),
                None => kept.to_owned(),
            };
        }
    };
    known.to_owned()
}

pub struct Trees {
    worker: String,
    hub: Entity<Hub>,
    trees: Option<Vec<Tree>>,
    counting: bool,
    removing: Option<PathBuf>,
    error: String,
    rules: Option<Rules>,
    rules_error: String,
    saved: usize,
    done: Entity<InputState>,
    idle: Entity<InputState>,
    _typed: [Subscription; 2],
}

impl Trees {
    pub fn new(
        worker: String,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let done = cx.new(|cx| InputState::new(window, cx));
        let idle = cx.new(|cx| InputState::new(window, cx));
        let _typed = [&done, &idle].map(|input| {
            cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    this.days(window, cx);
                }
            })
        });
        let mut trees = Self {
            worker,
            hub,
            trees: None,
            counting: false,
            removing: None,
            error: String::new(),
            rules: None,
            rules_error: String::new(),
            saved: 0,
            done,
            idle,
            _typed,
        };
        trees.ask(None, window, cx);
        trees
    }

    fn count(&mut self, cx: &mut Context<Self>) {
        self.counting = true;
        self.error.clear();
        let work = self
            .hub
            .read(cx)
            .api
            .worker::<Vec<Tree>>(&self.worker, Query::Trees);
        when_done(work, cx, |this, said, _| {
            this.counting = false;
            match said {
                Ok(trees) => this.trees = Some(trees),
                Err(error) => this.error = error.to_string(),
            }
        });
        cx.notify();
    }

    fn tidy(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.removing = Some(path.clone());
        self.error.clear();
        let query = Query::Tidy {
            path: path.clone(),
            files: false,
        };
        let work = self.hub.read(cx).api.worker::<Value>(&self.worker, query);
        when_done(work, cx, move |this, said, _| {
            this.removing = None;
            match said {
                Ok(_) => {
                    if let Some(trees) = &mut this.trees {
                        trees.retain(|tree| tree.path != path);
                    }
                }
                Err(error) => this.error = error.to_string(),
            }
        });
        cx.notify();
    }

    fn ask(&mut self, change: Option<Rules>, window: &mut Window, cx: &mut Context<Self>) {
        self.saved += 1;
        let mine = self.saved;
        let work = self
            .hub
            .read(cx)
            .api
            .worker::<Rules>(&self.worker, Query::Rules(change));
        cx.spawn_in(window, async move |this, cx| {
            let said = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if mine != this.saved {
                    return;
                }
                match said {
                    Ok(rules) => {
                        this.rules = Some(rules);
                        this.rules_error.clear();
                        this.fill(window, cx);
                    }
                    Err(error) => this.rules_error = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn fill(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rules) = &self.rules else { return };
        let (done, idle) = (rules.done_days.to_string(), rules.idle_days.to_string());
        self.done
            .update(cx, |input, cx| input.set_value(done, window, cx));
        self.idle
            .update(cx, |input, cx| input.set_value(idle, window, cx));
    }

    fn save(&mut self, rules: Rules, window: &mut Window, cx: &mut Context<Self>) {
        self.rules = Some(rules.clone());
        self.ask(Some(rules), window, cx);
        cx.notify();
    }

    fn days(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(old) = self.rules.clone() else {
            return;
        };
        let typed = |input: &Entity<InputState>| input.read(cx).value().trim().parse::<u64>().ok();
        let mut rules = old.clone();
        rules.done_days = typed(&self.done).unwrap_or(old.done_days);
        rules.idle_days = typed(&self.idle).unwrap_or(old.idle_days);
        if rules == old {
            self.fill(window, cx);
        } else {
            self.save(rules, window, cx);
        }
    }
}

impl Render for Trees {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let place = match &self.trees {
            Some(trees) => {
                let total = trees.iter().map(|tree| tree.size).sum();
                let count = many(trees.len(), "папка", "папки", "папок");
                fill("Место worktree: {0}, {1}", &[&bytes(total), &count])
            }
            None => t("Место worktree").to_owned(),
        };
        let count = if self.counting {
            t("Считаю")
        } else {
            t("Посчитать место")
        };
        let head = h_flex()
            .gap(px(8.))
            .child(div().flex_1().child(place))
            .child(
                ui::plain("count", count)
                    .disabled(self.counting)
                    .on_click(cx.listener(|this, _, _, cx| this.count(cx))),
            );
        let hub = self.hub.read(cx);
        let rows = self.trees.iter().flatten().map(|tree| {
            let path = tree.path.display().to_string();
            let branch = tree.branch.clone().unwrap_or_else(|| t("без ветки").into());
            let sessions = tree.sessions.iter().map(|id| match hub.rows.get(id) {
                Some(row) => {
                    let (hub, id) = (self.hub.clone(), id.clone());
                    let key = SharedString::from(format!("{path}-{id}"));
                    quiet(key, cx)
                        .label(session_name(row))
                        .text_color(p.accent)
                        .on_click(move |_, _, cx| {
                            hub.update(cx, |hub, cx| hub.open(Some(id.clone()), cx))
                        })
                        .into_any_element()
                }
                None => muted(id.clone(), cx).into_any_element(),
            });
            let about = v_flex()
                .flex_1()
                .min_w(px(200.))
                .child(
                    div()
                        .font_family("JetBrains Mono")
                        .text_size(ui::SMALL)
                        .child(visible(&path)),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(10.))
                        .child(muted(branch, cx))
                        .child(muted(bytes(tree.size), cx))
                        .children(sessions),
                )
                .children(
                    tree.kept
                        .as_deref()
                        .map(|kept| muted(why(kept), cx).text_color(p.warning)),
                );
            let remove = tree.kept.is_none().then(|| {
                let own = tree.path.clone();
                let busy = self.removing.as_ref() == Some(&tree.path);
                let label = if busy {
                    t("Убираю")
                } else {
                    t("Убрать сейчас")
                };
                ui::plain(SharedString::from(format!("tidy-{path}")), label)
                    .disabled(self.removing.is_some())
                    .accessibility_label(fill("Убрать сейчас {0}", &[&visible(&path)]))
                    .on_click(cx.listener(move |this, _, _, cx| this.tidy(own.clone(), cx)))
            });
            line().child(about).children(remove)
        });
        let rows: Vec<_> = rows.collect();
        let trees = self.trees.as_ref().map(|trees| match trees.is_empty() {
            true => muted(t("Worktree нет."), cx),
            false => list(rows, cx),
        });
        let rules = self.rules.as_ref().map(|rules| {
            let days = |input: &Entity<InputState>, after: &'static str, name: &'static str| {
                h_flex()
                    .gap(px(7.))
                    .child(t("Через"))
                    .child(
                        div()
                            .w(px(72.))
                            .child(Input::new(input).disabled(!rules.on).aria_label(name)),
                    )
                    .child(after)
            };
            v_flex()
                .gap(px(6.))
                .child(muted(t("Правила уборки"), cx))
                .child(
                    Checkbox::new("tidy-on")
                        .label(t("Убирать worktree самому"))
                        .checked(rules.on)
                        .on_click(cx.listener(|this, on: &bool, window, cx| {
                            if let Some(mut rules) = this.rules.clone() {
                                rules.on = *on;
                                this.save(rules, window, cx);
                            }
                        })),
                )
                .child(days(
                    &self.done,
                    t("дней после завершения сессии"),
                    t("Дней после завершения сессии"),
                ))
                .child(days(&self.idle, t("дней без работы"), t("Дней без работы")))
                .child(muted(t("Сжимать длинные разговоры Claude"), cx).pt(px(6.)))
                .child(h_flex().flex_wrap().gap(px(2.)).children([
                    (Compact::Return, t("Предлагать, когда вы вернётесь")),
                    (Compact::Before, t("Самому, через час простоя")),
                    (Compact::Never, t("Никогда")),
                ].map(|(when, name)| {
                    choice(name, name, rules.compact == when, cx).on_click(cx.listener(
                        move |this, _, window, cx| {
                            if let Some(mut rules) = this.rules.clone() {
                                rules.compact = when;
                                this.save(rules, window, cx);
                            }
                        },
                    ))
                })))
                .child(muted(t("От 200 тысяч токенов. После часа простоя Claude читает такой разговор заново по полной цене."), cx))
        });
        v_flex()
            .gap(px(8.))
            .child(head)
            .children((!self.error.is_empty()).then(|| ui::problem(self.error.clone(), cx)))
            .children(trees)
            .children(rules)
            .children(
                (!self.rules_error.is_empty()).then(|| ui::problem(self.rules_error.clone(), cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn reasons_are_translated() {
        assert_eq!(
            why("3 files are not committed."),
            "Не закоммичено файлов: 3"
        );
        assert_eq!(why("It is in use."), "Используется");
        assert_eq!(why("Anything else"), "Anything else");
    }
}
