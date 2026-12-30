use crate::composer::{self, Planned};
use crate::hub::{Hub, Told};
use crate::keys;
use crate::settings::secret_form;
use crate::theme::palette;
use crate::ui::{self, markdown, muted, plain, solid, visible};
use crate::usage;
use crate::words::{fill, t};
use debil_core::event::{Answer, Body, Question, Request, RequestKind, TurnEnd};
use debil_core::server::Do;
use debil_core::session::{Head, Remember, When};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;
use std::collections::HashMap;

/// What the person has put into one request so far.
#[derive(Default)]
struct Card {
    instead: Option<Entity<InputState>>,
    picked: Vec<Vec<String>>,
    own: Vec<Entity<InputState>>,
    busy: bool,
    error: SharedString,
    _typed: Vec<Subscription>,
}

/// Why the last turn failed, while its card is shown.
pub fn failed(head: &Head) -> Option<&String> {
    match &head.meta.last_end {
        Some(TurnEnd::Failed(why)) if !head.meta.in_turn && head.requests.is_empty() => Some(why),
        _ => None,
    }
}

pub struct Requests {
    session: String,
    hub: Entity<Hub>,
    cards: HashMap<String, Card>,
    _subscriptions: Vec<Subscription>,
}

/// The name and the site of a secret an agent asks for, and whether it is a new one.
pub fn secret(kind: &RequestKind) -> Option<(bool, String, String)> {
    let RequestKind::Other { subject, detail } = kind else {
        return None;
    };
    if subject != "secret-new" && subject != "secret-give" {
        return None;
    }
    let detail: Value = serde_json::from_str(detail).ok()?;
    let site = detail["site"].as_str().unwrap_or_default().trim();
    let site = site
        .strip_prefix("https://")
        .or_else(|| site.strip_prefix("http://"))
        .unwrap_or(site);
    let site = site.split('/').next().unwrap_or_default();
    Some((
        subject == "secret-new",
        detail["name"].as_str()?.into(),
        site.into(),
    ))
}

fn detail(kind: &RequestKind) -> String {
    match kind {
        RequestKind::Command { command, .. } | RequestKind::Outside { command, .. } => {
            command.clone()
        }
        RequestKind::Edit { paths, diff } if diff.is_empty() => paths.join("\n"),
        RequestKind::Edit { diff, .. } => diff.clone(),
        RequestKind::Read { path } => path.clone(),
        RequestKind::Plan { text } => text.clone(),
        RequestKind::Link { url } => url.clone(),
        RequestKind::Other { detail, .. } => detail.clone(),
        RequestKind::Questions { .. } => String::new(),
    }
}

fn id(name: &str, request: &str) -> SharedString {
    format!("{name}-{request}").into()
}

impl Requests {
    pub fn new(
        session: String,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.subscribe_in(&hub, window, |this, _, told, window, cx| {
                if matches!(told, Told::Head(session) if *session == this.session) {
                    this.follow(window, cx);
                }
            }),
            cx.observe_global::<Planned>(|_, cx| cx.notify()),
        ];
        let mut requests = Self {
            session,
            hub,
            cards: HashMap::new(),
            _subscriptions: subscriptions,
        };
        requests.follow(window, cx);
        requests
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let head = self.hub.read(cx).head(&self.session);
        let open = head.map(|head| head.requests.clone()).unwrap_or_default();
        self.cards
            .retain(|id, _| open.iter().any(|request| request.id == *id));
        for request in open {
            if self.cards.contains_key(&request.id) {
                continue;
            }
            let mut card = Card::default();
            if let RequestKind::Questions { questions } = &request.kind {
                card.picked = vec![vec![]; questions.len()];
                for (n, question) in questions.iter().enumerate() {
                    let secret = question.secret;
                    let input = cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(t("Свой ответ"))
                            .masked(secret)
                    });
                    let own = request.id.clone();
                    card._typed.push(cx.subscribe(
                        &input,
                        move |this, input, event: &InputEvent, cx| {
                            if !matches!(event, InputEvent::Change) {
                                return;
                            }
                            let text = input.read(cx).value().trim().to_owned();
                            let card = this.cards.get_mut(&own);
                            if let Some(picked) = card.and_then(|card| card.picked.get_mut(n)) {
                                *picked = if text.is_empty() { vec![] } else { vec![text] };
                                cx.notify();
                            }
                        },
                    ));
                    card.own.push(input);
                }
            }
            let asks = !matches!(request.kind, RequestKind::Questions { .. });
            if asks && request.options.is_empty() && secret(&request.kind).is_none() {
                let input = cx.new(|cx| {
                    InputState::new(window, cx).placeholder(t("Что сделать вместо этого"))
                });
                card._typed
                    .push(cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                    }));
                card.instead = Some(input);
            }
            self.cards.insert(request.id.clone(), card);
        }
        cx.notify();
    }

    fn tell(&mut self, what: Do, cx: &mut Context<Self>) {
        let session = self.session.clone();
        self.hub.update(cx, |hub, cx| hub.tell(&session, what, cx));
    }

    fn answer(
        &mut self,
        request: &str,
        answer: Answer,
        remember: Remember,
        cx: &mut Context<Self>,
    ) {
        let what = Do::Answer {
            request: request.into(),
            answer,
            remember,
        };
        self.tell(what, cx);
    }

    fn button(
        button: gpui_kit::component::button::Button,
        request: &str,
        answer: Answer,
        remember: Remember,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::button::Button {
        let request = request.to_owned();
        button.on_click(
            cx.listener(move |this, _, _, cx| this.answer(&request, answer.clone(), remember, cx)),
        )
    }

    /// A new secret is allowed only once the project of the session has it.
    fn allow_saved(&mut self, request: String, name: String, cx: &mut Context<Self>) {
        let hub = self.hub.read(cx);
        let Some(project) = hub.rows.get(&self.session).map(|row| row.project.clone()) else {
            return;
        };
        let vault = hub.api.host::<Value, _>("vault");
        let Some(card) = self.cards.get_mut(&request) else {
            return;
        };
        (card.busy, card.error) = (true, "".into());
        crate::hub::when_done(vault, cx, move |this, vault, cx| {
            let problem = match vault {
                Err(error) => Some(error.to_string()),
                Ok(vault) => {
                    let projects = vault["secrets"][&name]["projects"].as_array();
                    let has = projects
                        .is_some_and(|all| all.iter().any(|one| one.as_str() == project.to_str()));
                    (!has).then(|| {
                        fill(
                            "Секрета {0} у этого проекта ещё нет. Сначала добавьте его.",
                            &[&name],
                        )
                    })
                }
            };
            match problem {
                None => {
                    let answer = Answer::Allow { command: None };
                    this.answer(&request, answer, Remember::Once, cx);
                }
                Some(problem) => {
                    if let Some(card) = this.cards.get_mut(&request) {
                        (card.busy, card.error) = (false, problem.into());
                    }
                }
            }
        });
        cx.notify();
    }

    fn question(
        &self,
        request: &str,
        n: usize,
        question: &Question,
        cx: &mut Context<Self>,
    ) -> Div {
        let card = self.cards.get(request);
        let picked = card.and_then(|card| card.picked.get(n));
        let options = question
            .options
            .iter()
            .enumerate()
            .map(|(at, (label, about))| {
                let on = picked.is_some_and(|picked| picked.contains(label));
                let (own, value) = (request.to_owned(), label.clone());
                let multiple = question.multiple;
                let option = id(&format!("option-{n}-{at}"), request);
                let words = v_flex()
                    .py(px(3.))
                    .min_w_0()
                    .items_start()
                    .whitespace_normal()
                    .child(label.clone())
                    .when(!about.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(ui::SMALL)
                                .opacity(0.75)
                                .child(about.clone()),
                        )
                    });
                let button = match on {
                    true => Button::new(option).primary().icon(IconName::Check),
                    false => Button::new(option).outline(),
                };
                button
                    .small()
                    .h_auto()
                    .max_w_full()
                    .accessibility_label(label.clone())
                    .child(words)
                    .selected(on)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let card = this.cards.get_mut(&own);
                        let Some(picked) = card.and_then(|card| card.picked.get_mut(n)) else {
                            return;
                        };
                        let had = picked.iter().position(|old| *old == value);
                        match had {
                            Some(at) if multiple => drop(picked.remove(at)),
                            None if multiple => picked.push(value.clone()),
                            _ => *picked = vec![value.clone()],
                        }
                        cx.notify();
                    }))
            });
        let options: Vec<_> = options.collect();
        v_flex()
            .w_full()
            .gap(px(6.))
            .child(div().child(question.text.clone()))
            .child(h_flex().flex_wrap().gap(px(6.)).children(options))
            .children(
                card.and_then(|card| card.own.get(n))
                    .map(|input| Input::new(input).aria_label(t("Свой ответ"))),
            )
    }

    fn request(&self, request: &Request, cx: &mut Context<Self>) -> Div {
        let own = request.id.as_str();
        let allow = || Answer::Allow { command: None };
        let deny = || Answer::Deny { feedback: None };
        let card = ui::asking(cx)
            .child(ui::title(visible(&ui::said(&request.title))))
            .when(!request.reason.is_empty(), |this| {
                this.child(div().child(visible(&ui::said(&request.reason))))
            });
        let row = || h_flex().flex_wrap().gap(px(6.));
        let refuse = |label: &'static str, cx: &mut Context<Self>| {
            let button = plain(id("deny", own), label);
            Self::button(button, own, deny(), Remember::Once, cx)
        };
        if let Some((fresh, name, site)) = secret(&request.kind) {
            if !fresh {
                let give = solid(id("allow", own), t("Выдать этой сессии"));
                let give = Self::button(give, own, allow(), Remember::Once, cx);
                return card
                    .child(t("Агент увидит значение и сможет его скопировать."))
                    .child(row().child(give).child(refuse(t("Отклонить"), cx)));
            }
            let state = self.cards.get(own);
            let busy = state.is_some_and(|card| card.busy);
            let error = state
                .map(|card| card.error.clone())
                .filter(|error| !error.is_empty());
            let words = match site.as_str() {
                "" => t("Агент увидит значение только после вашего разрешения.").to_owned(),
                site => fill(
                    "Хост подставит его в запросы к {0}. Агент значение не увидит.",
                    &[&visible(site)],
                ),
            };
            let (hub, form) = (self.hub.clone(), name.clone());
            let row_of = hub.read(cx).rows.get(&self.session);
            let given =
                secret_form::given(String::new(), &site, row_of.map(|row| row.project.clone()));
            let page = keys::about(&site).1;
            let page = (!page.is_empty()).then(|| {
                let words = fill("Где взять: {0}", &[&page.trim_start_matches("https://")]);
                ui::quiet(id("page", own), cx)
                    .label(words)
                    .self_start()
                    .on_click(move |_, _, cx| cx.open_url(page))
            });
            let request = own.to_owned();
            return card
                .child(words)
                .children(page)
                .children(error.map(|error| ui::problem(error, cx)))
                .child(
                    row()
                        .child(solid(id("add", own), t("Добавить секрет")).on_click(
                            move |_, window, cx| {
                                secret_form::open(
                                    Some(form.clone()),
                                    given.clone(),
                                    hub.clone(),
                                    window,
                                    cx,
                                );
                            },
                        ))
                        .child(
                            plain(id("allow", own), t("Разрешить"))
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.allow_saved(request.clone(), name.clone(), cx)
                                })),
                        )
                        .child(refuse(t("Отклонить"), cx).disabled(busy)),
                );
        }
        if let RequestKind::Questions { questions } = &request.kind {
            let fields: Vec<Div> = questions
                .iter()
                .enumerate()
                .map(|(n, question)| self.question(own, n, question, cx))
                .collect();
            let request = own.to_owned();
            let chosen = self
                .cards
                .get(own)
                .is_some_and(|card| card.picked.iter().any(|picked| !picked.is_empty()));
            let send = solid(id("send", own), t("Ответить")).disabled(!chosen);
            let send = send.on_click(cx.listener(move |this, _, _, cx| {
                let Some(card) = this.cards.get(&request) else {
                    return;
                };
                let answer = Answer::Questions(card.picked.clone());
                this.answer(&request, answer, Remember::Once, cx);
            }));
            return card
                .children(fields)
                .child(row().child(send).child(refuse(t("Пропустить"), cx)));
        }
        let text = detail(&request.kind);
        let plan = matches!(request.kind, RequestKind::Plan { .. });
        let card = card.when(!text.is_empty(), |this| {
            // Never cut: the buttons come after the end of what they allow.
            let shown = div().w_full();
            this.child(match plan {
                true => shown.group("code").child(markdown(id("plan", own), &text)),
                false => shown
                    .font_family("JetBrains Mono")
                    .text_size(px(12.))
                    .child(visible(&text).replace('\t', "    ")),
            })
        });
        if !request.options.is_empty() {
            let options: Vec<_> = request
                .options
                .iter()
                .map(|option| {
                    let button = plain(
                        id(&format!("choice-{}", option.id), own),
                        visible(&ui::said(&option.label)),
                    );
                    let answer = Answer::Option(option.id.clone());
                    Self::button(button, own, answer, Remember::Once, cx)
                })
                .collect();
            return card.child(row().children(options));
        }
        let allowed = match plan {
            true => t("Выполнить"),
            false => t("Разрешить"),
        };
        let instead = self.cards.get(own).and_then(|card| card.instead.clone());
        let written = instead
            .as_ref()
            .is_some_and(|input| !input.read(cx).value().trim().is_empty());
        let main = |name, words, first: bool| match first {
            true => solid(name, words),
            false => plain(name, words),
        };
        let once = main(id("allow", own), allowed, !written);
        let once = Self::button(once, own, allow(), Remember::Once, cx);
        let commands = matches!(
            request.kind,
            RequestKind::Command { .. } | RequestKind::Outside { .. }
        );
        let always = (!plan).then(|| {
            let words = match commands {
                true => t("Разрешать такие команды до конца сессии"),
                false => t("Разрешать такое до конца сессии"),
            };
            let button = plain(id("always", own), words);
            Self::button(button, own, allow(), Remember::Session, cx)
        });
        let request = own.to_owned();
        let typed = instead.clone();
        let deny = match written {
            true => t("Отклонить и ответить"),
            false => t("Отклонить"),
        };
        let refused =
            main(id("deny", own), deny, written).on_click(cx.listener(move |this, _, _, cx| {
                let feedback = typed
                    .as_ref()
                    .map(|input| input.read(cx).value().trim().to_owned())
                    .filter(|text| !text.is_empty());
                this.answer(&request, Answer::Deny { feedback }, Remember::Once, cx);
            }));
        card.children(
            instead.map(|input| Input::new(&input).aria_label(t("Что сделать вместо этого"))),
        )
        .child(row().child(once).children(always).child(refused))
        .when(plan, |this| {
            this.child(muted(t("Дальше режим «Правит сам»"), cx))
        })
    }

    /// Sends the last message of the person once more.
    fn again(&mut self, cx: &mut Context<Self>) {
        let items = self.hub.read(cx).items(&self.session);
        let last = items.iter().rev().find_map(|(item, _)| match &item.body {
            Body::User(prompt) if item.parent.is_none() => Some(prompt.clone()),
            _ => None,
        });
        if let Some(prompt) = last {
            let session = self.session.clone();
            self.hub
                .update(cx, |hub, cx| hub.submit(&session, prompt, When::Next, cx));
        }
    }

    fn failed(&self, why: &str, reset: Option<u64>, sending: bool, cx: &mut Context<Self>) -> Div {
        let plan = composer::waiting(&self.session, cx);
        let problem = composer::later_problem(&self.session, cx);
        let second = reset.is_some() || plan.is_some();
        let again = match second {
            true => plain("again", t("Повторить")),
            false => solid("again", t("Повторить")),
        };
        let other = match (&plan, reset) {
            (Some(_), _) => Some(plain("drop-continue", t("Отменить")).on_click(
                cx.listener(|this, _, _, cx| composer::unplan(&this.hub, &this.session, cx)),
            )),
            (None, Some(reset)) => {
                let label = fill("Продолжить в {0}", &[&ui::when(reset, false)]);
                Some(
                    solid("continue", label).on_click(cx.listener(move |this, _, _, cx| {
                        let what = Some((reset, "Continue.".to_owned()));
                        composer::later(&this.hub, &this.session, what, cx).detach();
                    })),
                )
            }
            _ => None,
        };
        ui::asking(cx)
            .child(ui::title(t("Ход не закончился")))
            .child(div().w_full().child(visible(&ui::said(why))))
            .children(
                plan.map(|(at, _)| muted(fill("Продолжит в {0}", &[&ui::when(at, false)]), cx)),
            )
            .children(problem.map(|text| ui::problem(text, cx)))
            .child(
                h_flex().flex_wrap().gap(px(6.)).children(other).child(
                    again
                        .disabled(sending)
                        .on_click(cx.listener(|this, _, _, cx| this.again(cx))),
                ),
            )
    }
}

impl Render for Requests {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = self.hub.read(cx);
        let Some(head) = hub.head(&self.session) else {
            return Empty.into_any_element();
        };
        let requests = head.requests.clone();
        let failed = failed(head).cloned();
        let spent = head.meta.limit.filter(|_| head.meta.limit_hit);
        let now = debil_core::store::now();
        let full = head
            .limits
            .iter()
            .filter(|l| (l.full || l.used >= 100.) && l.resets > now);
        let reset = full.map(|l| l.resets).max().map(|resets| resets + 60);
        let sending = hub.sending(&self.session).next().is_some();
        if requests.is_empty() && failed.is_none() && !head.meta.limit_hit {
            return Empty.into_any_element();
        }
        let limit_hit = head.meta.limit_hit;
        let line = palette(cx).line;
        let cards: Vec<Div> = requests
            .iter()
            .map(|request| self.request(request, cx))
            .collect();
        let failed = failed.map(|why| self.failed(&why, reset, sending, cx));
        let limit = limit_hit.then(|| {
            let words = match spent {
                Some(limit) => fill("Сессия дошла до предела {0}", &[&usage::money(limit)]),
                None => t("Сессия дошла до предела расходов").into(),
            };
            let go_on = solid("no-limit", t("Продолжить без предела"))
                .on_click(cx.listener(|this, _, _, cx| this.tell(Do::Limit(None), cx)));
            ui::asking(cx)
                .child(ui::title(words))
                .child(h_flex().child(go_on))
        });
        div()
            .id("requests")
            .w_full()
            .flex_none()
            .border_t_1()
            .border_color(line)
            .child(
                div()
                    .w_full()
                    .max_h(window.viewport_size().height * 0.6)
                    .px(px(16.))
                    .py(px(6.))
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(828.))
                            .mx_auto()
                            .gap(px(8.))
                            .children(cards)
                            .children(failed)
                            .children(limit),
                    )
                    .overflow_y_scrollbar(),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_site_of_a_secret_is_a_bare_host() {
        let kind = RequestKind::Other {
            subject: "secret-new".into(),
            detail: r#"{"name":"KEY","site":" https://api.example.com/v1 "}"#.into(),
        };
        let found = secret(&kind);
        assert_eq!(found, Some((true, "KEY".into(), "api.example.com".into())));
    }
}
