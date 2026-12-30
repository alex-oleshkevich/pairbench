use crate::browser::{Kind, Screen, again, fit, input_canvas, notes};
use crate::hub::Hub;
use crate::theme::palette;
use crate::ui::{self, icon, muted, quiet};
use crate::words::{fill, t};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Selectable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pairbench::screen::{Act, Room, View};
use serde::Deserialize;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Deserialize)]
struct About {
    available: bool,
    /// Why this computer cannot run an emulator.
    obstacle: Option<String>,
    devices: Vec<Avd>,
    screen: Option<Running>,
}

#[derive(Deserialize, Clone)]
struct Avd {
    id: String,
    name: String,
    version: String,
}

#[derive(Deserialize)]
struct Running {
    id: String,
    name: String,
    size: (u32, u32),
    phase: Phase,
    error: Option<String>,
    /// An agent wants to go on and waits until the person is done.
    waiting: bool,
    mark: Option<Mark>,
    crashes: usize,
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Starting,
    Booting,
    Ready,
    Stopping,
    Failed,
}

impl Phase {
    fn words(self) -> &'static str {
        match self {
            Phase::Starting => t("Запускается"),
            Phase::Booting => t("Загружается Android"),
            Phase::Ready => t("Жду картинку"),
            Phase::Stopping => t("Выключается"),
            Phase::Failed => t("Не запустился"),
        }
    }
}

/// What the agent pressed last, in parts of the upright screen.
#[derive(Deserialize)]
struct Mark {
    area: [f32; 4],
    name: String,
}

#[derive(Deserialize)]
struct Log {
    lines: Vec<String>,
    crashes: usize,
}

pub struct Device {
    screen: Entity<Screen>,
    about: Option<Rc<About>>,
    stage: Bounds<Pixels>,
    logged: bool,
    log: Option<Rc<Log>>,
    lines: ListState,
    held: bool,
    moved: Instant,
    _subscriptions: [Subscription; 2],
}

impl Device {
    pub fn new(session: String, hub: Entity<Hub>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let screen = cx.new(|cx| Screen::new(session, &hub, Kind::Device, cx));
        let _subscriptions = [
            cx.observe(&screen, |_, _, cx| cx.notify()),
            cx.subscribe(&screen, Self::told),
        ];
        Self {
            screen,
            about: None,
            stage: Bounds::default(),
            logged: false,
            log: None,
            lines: ListState::new(0, ListAlignment::Top, px(200.)),
            held: false,
            moved: Instant::now(),
            _subscriptions,
        }
    }

    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.screen.update(cx, |screen, cx| screen.show(shown, cx));
    }

    fn told(&mut self, _: Entity<Screen>, view: &View, cx: &mut Context<Self>) {
        match view {
            View::About(value) => {
                if let Ok(about) = serde_json::from_value::<About>(value.clone()) {
                    self.about = Some(Rc::new(about));
                }
            }
            View::Record(value) => {
                if let Ok(log) = serde_json::from_value::<Log>(value.clone()) {
                    self.lines.reset(log.lines.len());
                    self.log = Some(Rc::new(log));
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn send(&self, act: Act, cx: &App) {
        self.screen.read(cx).send(act);
    }

    fn measured(&mut self, stage: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.stage != stage {
            self.stage = stage;
            again(window, cx);
        }
        let side = |side: Pixels| f32::from(side).round() as u32;
        let room = Room {
            width: side(stage.size.width),
            height: side(stage.size.height),
            scale: window.scale_factor().min(2.),
            mobile: false,
        };
        self.screen.update(cx, |screen, cx| screen.resize(room, cx));
    }

    /// The place of the device inside the stage.
    fn shown(&self, cx: &App) -> Bounds<Pixels> {
        let screen = self.screen.read(cx);
        let device = self.about.as_ref().and_then(|about| about.screen.as_ref());
        let (width, height) = match (&screen.image, device) {
            (Some(_), _) => screen.frame,
            (None, Some(device)) => device.size,
            (None, None) => (1, 2),
        };
        let room = size(
            (self.stage.size.width - px(24.)).max(px(0.)),
            (self.stage.size.height - px(24.)).max(px(0.)),
        );
        let mut place = fit(room, (width as f32, height as f32), f32::MAX);
        place.origin += point(px(12.), px(12.));
        place
    }

    fn touch(&mut self, position: Point<Pixels>, down: bool, cx: &App) {
        let shown = self.shown(cx);
        let at = position - self.stage.origin - shown.origin;
        let part = |value: Pixels, of: Pixels| (value / of.max(px(1.))).clamp(0., 1.);
        let (x, y) = (part(at.x, shown.size.width), part(at.y, shown.size.height));
        self.send(Act::Touch { x, y, down }, cx);
    }

    fn pressed(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.screen.read(cx).focus.clone().focus(window, cx);
        (self.held, self.moved) = (true, Instant::now());
        self.touch(event.position, true, cx);
    }

    fn dragged(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.held && self.moved.elapsed() >= Duration::from_millis(16) {
            self.moved = Instant::now();
            self.touch(event.position, true, cx);
        }
    }

    fn released(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.held) {
            self.touch(event.position, false, cx);
        }
    }

    fn journal(&mut self, cx: &mut Context<Self>) {
        self.logged = !self.logged;
        self.log = None;
        if self.logged {
            self.send(Act::Log, cx);
        }
        cx.notify();
    }

    fn confirm(&mut self, id: String, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let words = fill("Выключить {0}?", &[&name]);
        let screen = self.screen.clone();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (screen, id) = (screen.clone(), id.clone());
            dialog
                .title(words.clone())
                .confirm()
                .ok_text("Выключить")
                .cancel_text("Отмена")
                .on_ok(move |_, _, cx| {
                    screen.read(cx).send(Act::Stop(id.clone()));
                    true
                })
        });
    }

    fn tools(&self, about: &About, device: &Running, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let ready = device.phase == Phase::Ready;
        let key = |id: &'static str, symbol, name, key: &'static str, cx: &mut Context<Self>| {
            icon(id, symbol, name, cx)
                .disabled(!ready)
                .on_click(cx.listener(move |this, _, _, cx| this.send(Act::Key(key.into()), cx)))
        };
        let (screen, all) = (self.screen.clone(), about.devices.clone());
        let current = device.id.clone();
        let menu = quiet("device", cx)
            .label(device.name.clone())
            .accessibility_label(fill("Устройство {0}", &[&device.name]))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for one in &all {
                    let (screen, id) = (screen.clone(), one.id.clone());
                    let label = format!("{} {}", one.name, one.version);
                    let item = PopupMenuItem::new(label).checked(one.id == current);
                    menu = menu.item(item.on_click(move |_, _, cx| {
                        screen.read(cx).send(Act::Start(id.clone()));
                    }));
                }
                menu
            });
        let lit = self.logged;
        let journal = match device.crashes {
            0 => t("Журнал").to_owned(),
            count => format!("{}, {}", t("Журнал"), fill("падений: {0}", &[&count])),
        };
        let journal = quiet("journal", cx)
            .label(t("Журнал"))
            .accessibility_label(journal)
            .selected(lit)
            .when(lit, |this| this.bg(p.chosen).text_color(p.accent))
            .when(device.crashes > 0, |this| {
                this.child(ui::problem(device.crashes.to_string(), cx))
            })
            .on_click(cx.listener(|this, _, _, cx| this.journal(cx)));
        let (id, name) = (device.id.clone(), device.name.clone());
        let off = quiet("power", cx)
            .label(t("Выключить"))
            .disabled(device.phase == Phase::Stopping)
            .on_click(
                cx.listener(move |this, _, window, cx| this.confirm(id.clone(), &name, window, cx)),
            );
        h_flex()
            .flex_none()
            .flex_wrap()
            .w_full()
            .min_h(ui::BAR)
            .px(px(8.))
            .py(px(3.))
            .gap(px(2.))
            .border_b_1()
            .border_color(p.line)
            .child(menu)
            .child(div().flex_1())
            .child(key("key-back", IconName::ArrowLeft, t("Назад"), "back", cx))
            .child(key("key-home", IconName::House, t("Домой"), "home", cx))
            .child(key(
                "key-recents",
                IconName::Square,
                t("Недавние"),
                "recents",
                cx,
            ))
            .child(
                icon("rotate", IconName::RotateCcwSquare, t("Повернуть"), cx)
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, _, cx| this.send(Act::Rotate, cx))),
            )
            .child(key(
                "quieter",
                IconName::Volume1,
                t("Тише"),
                "volume_down",
                cx,
            ))
            .child(key(
                "louder",
                IconName::Volume2,
                t("Громче"),
                "volume_up",
                cx,
            ))
            .child(journal)
            .child(off)
    }

    fn stage(&self, about: Option<&About>, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let device = about.and_then(|about| about.screen.as_ref());
        let state = self.screen.read(cx);
        let (image, focus, frame) = (state.image.clone(), state.focus.clone(), state.frame);
        let shown = self.shown(cx);
        let screen = self.screen.clone();
        let stage = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(p.bg)
            .track_focus(&focus)
            .when(focus.is_focused(window), |this| this.key_context("Screen"))
            .on_key_down(move |event, window, cx| {
                screen.update(cx, |screen, cx| screen.key(event, window, cx))
            })
            .child(input_canvas(
                cx.entity(),
                self.screen.clone(),
                Self::measured,
            ));
        let ready = device.filter(|device| device.phase == Phase::Ready);
        if let (Some(device), Some(image)) = (ready, &image) {
            // The mark is in parts of the upright screen, so it means nothing on a turned picture.
            let upright = (frame.0 < frame.1) == (device.size.0 < device.size.1);
            let mark = device.mark.as_ref().filter(|_| upright).map(|mark| {
                let [x, y, width, height] = mark.area;
                div()
                    .absolute()
                    .left(shown.size.width * x)
                    .top(shown.size.height * y)
                    .w(shown.size.width * width)
                    .h(shown.size.height * height)
                    .rounded(px(4.))
                    .border_2()
                    .border_color(p.accent)
                    .child(
                        div()
                            .absolute()
                            .left(px(-2.))
                            .top_full()
                            .px(px(6.))
                            .whitespace_nowrap()
                            .bg(p.accent)
                            .text_color(p.on_accent)
                            .text_size(ui::SMALL)
                            .child(ui::visible(&mark.name)),
                    )
            });
            return stage.child(
                div()
                    .id("device-screen")
                    .role(Role::Image)
                    .aria_label(t("Экран устройства"))
                    .absolute()
                    .left(shown.origin.x)
                    .top(shown.origin.y)
                    .w(shown.size.width)
                    .h(shown.size.height)
                    .bg(black())
                    .child(img(image.clone()).size_full().object_fit(ObjectFit::Fill))
                    .children(mark)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
                    .on_mouse_move(cx.listener(Self::dragged))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::released))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::released)),
            );
        }
        let Some(about) = about else {
            return stage.child(ui::blank(t("Подключаюсь"), cx).absolute().top_0().left_0());
        };
        if !about.available {
            let words = t("На воркере нет Android SDK с эмулятором.");
            return stage.child(ui::blank(words, cx).absolute().top_0().left_0());
        }
        let obstacle = about
            .obstacle
            .as_deref()
            .map(|words| ui::problem(ui::said(words), cx));
        match device {
            None => stage.child(self.devices(about, cx)),
            Some(device) => {
                let failed = device.phase == Phase::Failed;
                let id = device.id.clone();
                stage.child(
                    v_flex()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .p(px(24.))
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .child(muted(device.phase.words(), cx))
                        .children(
                            device
                                .error
                                .as_deref()
                                .map(|error| ui::problem(ui::said(error), cx)),
                        )
                        .children(obstacle)
                        .when(failed, |this| {
                            let again = ui::plain("restart", t("Запустить снова"));
                            this.child(again.disabled(about.obstacle.is_some()).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.send(Act::Start(id.clone()), cx)
                                }),
                            ))
                        }),
                )
            }
        }
    }

    fn devices(&self, about: &About, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = palette(cx);
        let rows: Vec<_> = about
            .devices
            .iter()
            .enumerate()
            .map(|(n, one)| {
                let id = one.id.clone();
                h_flex()
                    .w_full()
                    .min_h(px(34.))
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(p.line)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(6.))
                            .child(div().truncate().child(one.name.clone()))
                            .child(muted(one.version.clone(), cx)),
                    )
                    .child(
                        ui::plain(("start", n), t("Запустить"))
                            .disabled(about.obstacle.is_some())
                            .accessibility_label(fill("Запустить {0}", &[&one.name]))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.send(Act::Start(id.clone()), cx)
                            })),
                    )
            })
            .collect();
        v_flex()
            .id("devices")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .overflow_y_scroll()
            .px(px(12.))
            .py(px(8.))
            .children(
                about
                    .obstacle
                    .as_deref()
                    .map(|words| ui::problem(ui::said(words), cx)),
            )
            .when(rows.is_empty(), |this| {
                this.child(ui::blank(t("Эмуляторов нет"), cx))
            })
            .children(rows)
    }

    fn log_panel(&self, cx: &mut Context<Self>) -> Div {
        let p = palette(cx);
        let crashes = self.log.as_ref().map_or(0, |log| log.crashes);
        let bar = ui::bar(cx)
            .child(t("Журнал"))
            .when(crashes > 0, |this| {
                this.child(ui::problem(fill("падений: {0}", &[&crashes]), cx))
            })
            .child(div().flex_1())
            .child(
                ui::plain("log-again", t("Обновить"))
                    .on_click(cx.listener(|this, _, _, cx| this.send(Act::Log, cx))),
            )
            .child(
                icon("close-log", IconName::X, t("Закрыть журнал"), cx)
                    .on_click(cx.listener(|this, _, _, cx| this.journal(cx))),
            );
        let words = |words: &'static str, cx: &App| {
            muted(words, cx).px(px(12.)).py(px(4.)).into_any_element()
        };
        let body = match self.log.clone() {
            None => words(t("Жду ответа"), cx),
            Some(log) if log.lines.is_empty() => words(t("Пусто"), cx),
            Some(log) => list(self.lines.clone(), move |n, _, _| {
                div()
                    .w_full()
                    .px(px(12.))
                    .font_family("JetBrains Mono")
                    .text_size(ui::SMALL)
                    .children(log.lines.get(n).map(|line| ui::visible(line)))
                    .into_any_element()
            })
            .size_full()
            .into_any_element(),
        };
        v_flex()
            .flex_none()
            .h(relative(0.38))
            .w_full()
            .border_t_1()
            .border_color(p.line)
            .child(bar)
            .child(div().flex_1().min_h_0().w_full().child(body))
    }
}

impl Render for Device {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let about = self.about.clone();
        let about = about.as_deref();
        let device = about.and_then(|about| about.screen.as_ref());
        let tools = about
            .zip(device)
            .map(|(about, device)| self.tools(about, device, cx));
        let waiting = device.is_some_and(|device| device.waiting).then(|| {
            h_flex()
                .flex_none()
                .w_full()
                .px(px(12.))
                .py(px(4.))
                .gap(px(8.))
                .border_b_1()
                .border_color(p.line)
                .bg(p.warning_soft)
                .child(
                    div()
                        .flex_1()
                        .text_color(p.warning)
                        .child(t("Агент ждёт, пока вы закончите")),
                )
                .child(
                    ui::solid("release", t("Готово"))
                        .on_click(cx.listener(|this, _, _, cx| this.send(Act::Release, cx))),
                )
        });
        v_flex()
            .size_full()
            .children(tools)
            .children(notes(&self.screen, cx))
            .children(waiting)
            .child(self.stage(about, window, cx))
            .when(self.logged && device.is_some(), |this| {
                this.child(self.log_panel(cx))
            })
    }
}
