use crate::bench::Talk;
use crate::browser::Browser;
use crate::device::Device;
use crate::feed::handed;
use crate::files::Files;
use crate::hub::{Hub, Tab, Told, Want};
use crate::pull::{self, Pull};
use crate::terminal::Terminals;
use crate::theme::palette;
use crate::ui::{self, icon, muted, quiet};
use crate::words::t;
use debil_core::event::{Body, Item, ToolKind, ToolStatus};
use gpui_kit::assets::IconName;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

fn tabs() -> [(Tab, &'static str); 5] {
    [
        (Tab::Files, t("Файлы")),
        (Tab::Terminal, t("Терминал")),
        (Tab::Browser, t("Браузер")),
        (Tab::Device, t("Эмулятор")),
        (Tab::Pull, "PR"),
    ]
}

/// The tab something new in the session belongs to.
fn fresh_in(item: &Item) -> Option<Tab> {
    let Body::Tool(tool) = &item.body else {
        return None;
    };
    let edited = tool.tool == ToolKind::Edit || !tool.diff.is_empty();
    if matches!(handed(item), Some((true, _))) {
        return Some(Tab::Files);
    }
    if tool.status == ToolStatus::Done && edited {
        return Some(Tab::Files);
    }
    let mut words = tool.title.split(|c: char| !c.is_alphanumeric() && c != '_');
    let opens = words
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("open"));
    (opens && tool.name.to_lowercase().contains("browser")).then_some(Tab::Browser)
}

/// What stands to the right of the conversation. A part is made when it is first looked at.
pub struct Work {
    session: String,
    hub: Entity<Hub>,
    tab: Tab,
    files: Option<Entity<Files>>,
    terminals: Option<Entity<Terminals>>,
    browser: Option<Entity<Browser>>,
    device: Option<Entity<Device>>,
    pull: Option<Entity<Pull>>,
    side: Option<(String, Talk)>,
    /// Tabs where something came while another one was shown.
    news: Vec<Tab>,
    panel: Entity<pull::Panel>,
    _told: Subscription,
}

impl Work {
    pub fn new(
        session: String,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _told = cx.subscribe(&hub, |this, _, told, cx| {
            if let Told::Items {
                session,
                changed,
                all: false,
            } = told
            {
                this.fresh(session, changed, cx);
            }
        });
        let panel = pull::panel(&session, &hub, cx);
        cx.observe(&panel, |_, _, cx| cx.notify()).detach();
        let mut work = Self {
            panel,
            session,
            hub,
            tab: Tab::Files,
            files: None,
            terminals: None,
            browser: None,
            device: None,
            pull: None,
            side: None,
            news: vec![],
            _told,
        };
        work.turn(Tab::Files, window, cx);
        work.beside(window, cx);
        if work.side.is_some() {
            work.turn(Tab::Side, window, cx);
        }
        work
    }

    pub fn side_chat(&self) -> Option<&Talk> {
        self.side.as_ref().map(|(_, talk)| talk)
    }

    /// Follows the side chat of the hub.
    pub fn beside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let beside = self.hub.read(cx).beside.clone();
        if self.side.as_ref().map(|(id, _)| id) == beside.as_ref() {
            return;
        }
        self.side = beside.map(|id| {
            let talk = Talk::new(&id, &self.hub, window, cx);
            (id, talk)
        });
        self.news.retain(|tab| *tab != Tab::Side);
        if self.side.is_none() && self.tab == Tab::Side {
            self.turn(Tab::Files, window, cx);
        }
        cx.notify();
    }

    fn fresh(&mut self, session: &str, changed: &[usize], cx: &mut Context<Self>) {
        let main = session == self.session;
        let side = self
            .side
            .as_ref()
            .is_some_and(|(id, _)| id.as_str() == session);
        if !main && !side {
            return;
        }
        let items = self.hub.read(cx).items(session);
        let changed = changed.iter().filter_map(|at| items.get(*at));
        let new: Vec<Tab> = changed
            .filter_map(|(item, _)| match main {
                true => fresh_in(item),
                false => matches!(item.body, Body::Assistant { .. }).then_some(Tab::Side),
            })
            .collect();
        // The side chat also shows a button once there is an answer to bring back.
        if side || !new.is_empty() {
            cx.notify();
        }
        for tab in new {
            if !self.news.contains(&tab) {
                self.news.push(tab);
            }
        }
    }

    fn turn(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        let (session, hub) = (self.session.clone(), self.hub.clone());
        match tab {
            Tab::Files if self.files.is_none() => {
                self.files = Some(cx.new(|cx| Files::new(session, hub, window, cx)));
            }
            Tab::Terminal if self.terminals.is_none() => {
                self.terminals = Some(cx.new(|cx| Terminals::new(session, hub, window, cx)));
            }
            Tab::Browser if self.browser.is_none() => {
                self.browser = Some(cx.new(|cx| Browser::new(session, hub, window, cx)));
            }
            Tab::Device if self.device.is_none() => {
                self.device = Some(cx.new(|cx| Device::new(session, hub, window, cx)));
            }
            Tab::Pull if self.pull.is_none() => {
                self.pull = Some(cx.new(|cx| Pull::new(session, hub, window, cx)));
            }
            _ => {}
        }
        if let Some(browser) = &self.browser {
            browser.update(cx, |browser, cx| browser.set_shown(tab == Tab::Browser, cx));
        }
        if let Some(device) = &self.device {
            device.update(cx, |device, cx| device.set_shown(tab == Tab::Device, cx));
        }
        cx.notify();
    }

    /// Frames of a screen nobody sees are not worth their way.
    pub fn cover(&mut self, cx: &mut Context<Self>) {
        if let Some(browser) = &self.browser {
            browser.update(cx, |browser, cx| browser.set_shown(false, cx));
        }
        if let Some(device) = &self.device {
            device.update(cx, |device, cx| device.set_shown(false, cx));
        }
    }

    pub fn uncover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.turn(self.tab, window, cx);
    }

    pub fn want(&mut self, want: Want, window: &mut Window, cx: &mut Context<Self>) {
        match want {
            Want::Tab(tab) => {
                self.turn(tab, window, cx);
                let place = match tab {
                    Tab::Side => self.side_chat().map(|talk| talk.typing(cx)),
                    Tab::Terminal => self.terminals.as_ref().map(|all| all.read(cx).typing()),
                    _ => None,
                };
                if let Some(place) = place {
                    // The palette gives the focus back when it closes.
                    window.defer(cx, move |window, cx| {
                        if !window.has_active_dialog(cx) {
                            place.focus(window, cx);
                        }
                    });
                }
            }
            Want::File { path, line } => {
                self.turn(Tab::Files, window, cx);
                if let Some(files) = self.files.clone() {
                    files.update(cx, |files, cx| files.show(path, line, window, cx));
                }
            }
            _ => {}
        }
    }
}

impl Render for Work {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        // What is drawn is seen; a hidden working area is not drawn.
        let alone = self.panel.read(cx).info.as_ref().is_some_and(|i| !i.remote);
        let hub = self.hub.read(cx);
        let android = hub.rows.get(&self.session).is_some_and(|row| {
            let worker = hub.workers.get(&row.worker);
            worker.is_some_and(|worker| worker.android.contains(&row.project))
        });
        let hidden = move |tab: Tab, current: Tab| match tab {
            Tab::Pull => alone,
            Tab::Device => !android && current != Tab::Device,
            _ => false,
        };
        if hidden(self.tab, self.tab) {
            self.tab = Tab::Files;
        }
        let shown = self.tab;
        self.news.retain(|tab| *tab != shown);
        let part: Option<AnyElement> = match self.tab {
            Tab::Files => self.files.clone().map(IntoElement::into_any_element),
            Tab::Terminal => self.terminals.clone().map(IntoElement::into_any_element),
            Tab::Browser => self.browser.clone().map(IntoElement::into_any_element),
            Tab::Device => self.device.clone().map(IntoElement::into_any_element),
            Tab::Pull => self.pull.clone().map(IntoElement::into_any_element),
            Tab::Side => self.side.as_ref().map(|(id, talk)| {
                v_flex()
                    .size_full()
                    .child(
                        ui::bar(cx)
                            .child(
                                muted(t("основной агент его не видит"), cx)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate(),
                            )
                            .children(crate::side::bring_back(&self.hub, id, cx)),
                    )
                    .child(div().flex_1().min_h_0().child(talk.view()))
                    .into_any_element()
            }),
        };
        let side = self.side.as_ref().map(|_| (Tab::Side, t("Боковой чат")));
        v_flex()
            .size_full()
            .min_w_0()
            .child(
                h_flex()
                    .h(px(32.))
                    .flex_none()
                    .px(px(6.))
                    .gap(px(2.))
                    .border_b_1()
                    .border_color(p.line)
                    .id("tabs")
                    .role(Role::TabList)
                    .children(
                        tabs()
                            .into_iter()
                            .chain(side)
                            .filter(|(tab, _)| !hidden(*tab, shown))
                            .map(|(tab, name)| {
                                let on = self.tab == tab;
                                let new = self.news.contains(&tab);
                                div()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .border_b_2()
                                    .border_color(if on { p.accent } else { transparent_black() })
                                    .child(
                                        quiet(name, cx)
                                            .label(name)
                                            .role(Role::Tab)
                                            .aria_selected(on)
                                            .when(on, |this| this.text_color(p.ink))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.want(Want::Tab(tab), window, cx)
                                            })),
                                    )
                                    .when(new, |this| {
                                        this.child(
                                            div()
                                                .id(SharedString::from(format!("new-{name}")))
                                                .size(px(6.))
                                                .mr(px(4.))
                                                .rounded_full()
                                                .bg(p.accent)
                                                .tooltip(ui::tip(t("Есть новое"))),
                                        )
                                    })
                                    .when(tab == Tab::Side, |this| {
                                        let close = t("Закрыть боковой чат");
                                        this.child(
                                            icon("close-beside", IconName::X, close, cx).on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.hub.update(cx, |hub, cx| {
                                                        hub.open_beside(None, cx)
                                                    })
                                                }),
                                            ),
                                        )
                                    })
                            }),
                    ),
            )
            .child(div().flex_1().min_h_0().w_full().children(part))
    }
}
