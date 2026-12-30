use crate::hub::{Hub, Told, Want};
use crate::theme::palette;
use crate::ui::{self, many, plain, visible};
use crate::words::{fill, t};
use debil_core::event::{Body, Item, PlanEntry, PlanStatus, ToolKind, Work};
use debil_core::server::Do;
use gpui_kit::assets::IconName;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;

/// The plan, the subagents and the commands of a session.
pub struct Doing {
    session: String,
    hub: Entity<Hub>,
    plan_open: bool,
    tasks_open: bool,
    _told: Subscription,
}

impl Doing {
    pub fn new(session: String, hub: Entity<Hub>, cx: &mut Context<Self>) -> Self {
        let _told = cx.subscribe(&hub, |this, _, told, cx| {
            if matches!(told, Told::Head(session) if *session == this.session) {
                cx.notify();
            }
        });
        Self {
            session,
            hub,
            plan_open: false,
            tasks_open: false,
            _told,
        }
    }

    fn summary(id: &'static str, open: bool, text: String, cx: &App) -> Stateful<Div> {
        let chevron = if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        h_flex()
            .id(id)
            .role(Role::Button)
            .aria_expanded(open)
            .min_h(px(26.))
            .px(px(10.))
            .gap(px(7.))
            .cursor_pointer()
            .child(ui::symbol(chevron, cx))
            .child(div().flex_1().min_w_0().truncate().child(text))
    }

    fn entry(entry: &PlanEntry, cx: &App) -> Div {
        let p = palette(cx);
        let mark = match entry.status {
            PlanStatus::Done => ui::symbol(IconName::Check, cx).into_any_element(),
            status => div()
                .size(px(7.))
                .rounded_full()
                .border_1()
                .border_color(p.muted)
                .when(status == PlanStatus::Active, |this| {
                    this.bg(p.accent).border_color(p.accent)
                })
                .into_any_element(),
        };
        h_flex()
            .min_h(px(22.))
            .gap(px(8.))
            .child(
                div()
                    .w(px(14.))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .child(mark),
            )
            .child(div().flex_1().min_w_0().child(visible(&entry.text)))
            .map(|this| match entry.status {
                PlanStatus::Done => this.text_color(p.muted),
                PlanStatus::Active => this.font_weight(FontWeight::MEDIUM),
                PlanStatus::Pending => this,
            })
    }
}

fn now_at(plan: &[PlanEntry]) -> Option<usize> {
    let at = |status| plan.iter().position(|entry| entry.status == status);
    at(PlanStatus::Active).or_else(|| at(PlanStatus::Pending))
}

fn count(tasks: &[Work]) -> String {
    let agents = tasks.iter().filter(|task| task.agent).count();
    let commands = tasks.len() - agents;
    let running = fill(
        "работает в фоне: {0}",
        &[&many(commands, "команда", "команды", "команд")],
    );
    let parts = [
        (agents > 0).then(|| fill("субагенты {0}", &[&agents])),
        (commands > 0).then_some(running),
    ];
    let text = parts.into_iter().flatten().collect::<Vec<_>>().join(", ");
    let mut letters = text.chars();
    letters.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// A task has no id of its call, only the same words.
fn calls(items: &[(Item, u64)], tasks: &[Work]) -> HashMap<String, String> {
    let agents: Vec<&Work> = tasks.iter().filter(|task| task.agent).collect();
    let mut found = HashMap::new();
    for (item, _) in items.iter().rev() {
        if found.len() >= agents.len() {
            break;
        }
        let Body::Tool(tool) = &item.body else {
            continue;
        };
        if tool.tool != ToolKind::Agent || item.parent.is_some() {
            continue;
        }
        let title = tool.title.split('\n').next().unwrap_or_default();
        let task = agents
            .iter()
            .find(|task| !found.contains_key(&task.id) && task.title == title);
        if let Some(task) = task {
            found.insert(task.id.clone(), item.id.clone());
        }
    }
    found
}

impl Render for Doing {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = self.hub.read(cx);
        let Some(head) = hub.head(&self.session) else {
            return Empty.into_any_element();
        };
        let (plan, tasks) = (head.plan.clone(), head.tasks.clone());
        if plan.is_empty() && tasks.is_empty() {
            return Empty.into_any_element();
        }
        let cards = calls(hub.items(&self.session), &tasks);
        let p = palette(cx);
        let now = match now_at(&plan) {
            Some(at) => fill(
                "План {0} из {1}: {2}",
                &[&(at + 1), &plan.len(), &visible(&plan[at].text)],
            ),
            None => fill("План выполнен, {0} из {1}", &[&plan.len(), &plan.len()]),
        };
        let rows: Vec<Div> = tasks
            .iter()
            .map(|task| {
                let title = match task.title.as_str() {
                    "" if task.agent => t("Субагент").into(),
                    "" => t("Команда").into(),
                    title => visible(title),
                };
                let id = task.id.clone();
                let (hub, session) = (self.hub.clone(), self.session.clone());
                h_flex()
                    .min_h(px(26.))
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                    .when_some(cards.get(&task.id).cloned(), |this, item| {
                        let (hub, session) = (hub.clone(), session.clone());
                        this.child(
                            plain(SharedString::from(format!("show-{id}")), t("Показать"))
                                .accessibility_label(fill("Показать: {0}", &[&title]))
                                .on_click(move |_, _, cx| {
                                    let want = Want::Item {
                                        session: session.clone(),
                                        item: item.clone(),
                                    };
                                    hub.update(cx, |hub, cx| hub.want(want, cx));
                                }),
                        )
                    })
                    .child(
                        plain(SharedString::from(format!("stop-{id}")), t("Остановить"))
                            .accessibility_label(fill("Остановить: {0}", &[&title]))
                            .on_click(move |_, _, cx| {
                                hub.update(cx, |hub, cx| {
                                    hub.tell(&session, Do::StopTask(id.clone()), cx)
                                });
                            }),
                    )
            })
            .collect();
        let (has_plan, has_tasks) = (!plan.is_empty(), !tasks.is_empty());
        let body = v_flex()
            .w_full()
            .border_1()
            .border_color(p.line)
            .rounded(px(7.))
            .when(has_plan, |this| {
                let summary = Self::summary("plan", self.plan_open, now, cx);
                this.child(summary.on_click(cx.listener(|this, _, _, cx| {
                    this.plan_open = !this.plan_open;
                    cx.notify();
                })))
                .when(self.plan_open, |this| {
                    let entries = plan.iter().map(|entry| Self::entry(entry, cx));
                    this.child(v_flex().px(px(10.)).pb(px(6.)).children(entries))
                })
            })
            .when(has_tasks, |this| {
                let summary = Self::summary("tasks", self.tasks_open, count(&tasks), cx)
                    .when(has_plan, |this| this.border_t_1().border_color(p.line));
                this.child(summary.on_click(cx.listener(|this, _, _, cx| {
                    this.tasks_open = !this.tasks_open;
                    cx.notify();
                })))
                .when(self.tasks_open, |this| {
                    this.child(v_flex().px(px(10.)).pb(px(6.)).children(rows))
                })
            });
        div()
            .id("doing")
            .w_full()
            .max_w(px(860.))
            .mx_auto()
            .max_h(window.viewport_size().height * 0.35)
            .overflow_y_scroll()
            .child(body)
            .into_any_element()
    }
}
