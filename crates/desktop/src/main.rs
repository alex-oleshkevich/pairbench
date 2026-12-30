mod api;
mod bench;
mod browser;
mod composer;
mod device;
mod docs;
mod doing;
mod feed;
mod files;
mod flows;
mod hub;
mod import;
mod issues;
mod keys;
mod move_session;
mod new_session;
mod notify;
mod pairing;
mod palette;
mod pull;
mod request;
mod reviews;
mod screen;
mod session_menu;
mod settings;
mod side;
mod sidebar;
mod terminal;
mod theme;
mod ui;
mod usage;
mod words;
mod work;

use crate::words::{fill, t};
use anyhow::{Context as _, Result};
use api::Api;
use bench::Bench;
use debil_core::event::{Body, Item};
use gpui_kit::component::ThemeMode;
use gpui_kit::*;
use hub::Hub;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const MEASURED_ITEMS: usize = 10_000;
const MEASURED_TIME: Duration = Duration::from_secs(8);
const HOST: &str = "http://127.0.0.1:4100";

const HELP: &str =
    "pairbench-desktop [--host <address>] [--code <code>] [--token-file <file>] [--measure]

  --host <address>     Host to connect to, by default the one used last or http://127.0.0.1:4100
  --code <code>        Pairs this computer with the host
  --token-file <file>  Uses the key in this file
  --measure            Scrolls 10 000 items for 8 seconds and tells how long frames took";

fn invented() -> Vec<Item> {
    let words = t("Проверил вход, поправил обработку ошибки и добавил тест. ");
    let item = |n: usize| {
        let body = match n % 4 {
            0 => Body::User(fill("Вопрос {0}: {1}", &[&n, &words.repeat(1 + n % 3)]).into()),
            1 | 2 => Body::Assistant {
                text: fill("Ответ {0}. {1}", &[&n, &words.repeat(2 + n % 17)]),
            },
            _ => Body::Tool(debil_core::event::Tool {
                name: "Bash".into(),
                title: format!("cargo test --package login -- case_{n}"),
                ..Default::default()
            }),
        };
        Item::new(format!("i{n}"), None, body)
    };
    (0..MEASURED_ITEMS).map(item).collect()
}

fn measure(bench: Entity<Bench>, hub: Entity<Hub>, window: &mut Window, cx: &mut App) {
    hub.update(cx, |hub, cx| {
        hub.invent("m", invented());
        hub.open(Some("m".into()), cx);
    });
    window.on_next_frame(move |window, cx| {
        if let Some(feed) = bench.read(cx).feed() {
            let list = feed.read(cx).list().clone();
            list.set_follow_mode(FollowMode::Normal);
            list.scroll_to(ListOffset::default());
            step(hub, list, Instant::now(), window);
        }
    });
    window.refresh();
}

fn step(hub: Entity<Hub>, list: ListState, start: Instant, window: &mut Window) {
    window.on_next_frame(move |window, cx| {
        if start.elapsed() > MEASURED_TIME {
            let frames = window.frame_duration_snapshot().draw_duration_histogram;
            let ms = |q: f64| frames.value_at_quantile(q) as f64 / 1e6;
            println!(
                "{} frames: median {:.2} ms, 99 % {:.2} ms, worst {:.2} ms; 120 Hz allows 8.33 ms",
                frames.len(),
                ms(0.5),
                ms(0.99),
                ms(1.0)
            );
            return cx.quit();
        }
        list.scroll_by(px(160.));
        hub.update(cx, |hub, cx| {
            hub.change("m", MEASURED_ITEMS - 3, |item| {
                if let Body::Assistant { text } = &mut item.body {
                    text.push_str(t("слово "));
                }
            });
            cx.emit(hub::Told::Items {
                session: "m".into(),
                changed: vec![MEASURED_ITEMS - 3],
                all: false,
            });
        });
        window.refresh();
        step(hub, list, start, window);
    });
}

/// Where the address and the key of the host are kept, and the settings of this window.
fn kept() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let base = base.unwrap_or_else(|| debil_core::config::home().join(".config"));
    base.join("pairbench/desktop.json")
}

fn settings() -> serde_json::Value {
    let read = std::fs::read(kept()).ok();
    let read = read.and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    read.filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}))
}

fn write(settings: &serde_json::Value) -> Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let path = kept();
    std::fs::create_dir_all(path.parent().context("no folder")?)?;
    let new = path.with_extension("new");
    let mut options = std::fs::OpenOptions::new();
    let mut file = options
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&new)?;
    file.write_all(settings.to_string().as_bytes())?;
    Ok(std::fs::rename(new, path)?)
}

pub fn keep(host: &str, key: &str) -> Result<()> {
    let mut all = settings();
    all["host"] = host.into();
    all["key"] = key.into();
    write(&all)
}

pub fn setting(name: &str) -> serde_json::Value {
    settings()[name].take()
}

pub fn set_setting(name: &str, value: serde_json::Value) -> Result<()> {
    let mut all = settings();
    all[name] = value;
    write(&all)
}

pub fn kept_theme() -> Option<ThemeMode> {
    match setting("theme").as_str()? {
        "light" => Some(ThemeMode::Light),
        "dark" => Some(ThemeMode::Dark),
        _ => None,
    }
}

fn remembered() -> Option<(String, String)> {
    let kept = settings();
    Some((kept["host"].as_str()?.into(), kept["key"].as_str()?.into()))
}

pub fn address(host: &str) -> String {
    match host.contains("://") {
        true => host.replacen("ws", "http", usize::from(host.starts_with("ws"))),
        false => format!("http://{host}"),
    }
}

pub fn device_name() -> String {
    let name = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
    Some(name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or(t("Десктоп"))
        .to_owned()
}

fn value(args: &[String], flag: &str) -> Option<String> {
    let at = args.iter().position(|arg| arg == flag)?;
    args.get(at + 1).cloned()
}

/// The address and the key, or nothing if this computer has to be paired first.
fn enter(args: &[String], runtime: &tokio::runtime::Runtime) -> Result<Option<(String, String)>> {
    let host = value(args, "--host").map(|host| address(&host));
    if let Some(code) = value(args, "--code") {
        let host = host.unwrap_or_else(|| HOST.into());
        let key = runtime.block_on(Api::new(&host, "", runtime).pair(&code, &device_name()))?;
        keep(&host, &key)?;
        return Ok(Some((host, key)));
    }
    if let Some(path) = value(args, "--token-file") {
        return Ok(Some((
            host.unwrap_or_else(|| HOST.into()),
            std::fs::read_to_string(path)?.trim().into(),
        )));
    }
    if let Some((known, key)) = remembered()
        && host.as_ref().is_none_or(|host| *host == known)
    {
        return Ok(Some((known, key)));
    }
    let path = debil_core::config::home().join(".local/share/pairbench/host/token");
    let key = std::fs::read_to_string(&path).ok();
    Ok(key.map(|key| (host.unwrap_or_else(|| HOST.into()), key.trim().into())))
}

pub fn window_options(start: Size<Pixels>, least: Size<Pixels>, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, start, cx))),
        window_min_size: Some(least),
        app_id: Some("pairbench".into()),
        ..WindowOptions::default()
    }
}

/// Closes this window once the other one is there, so that the app does not end in between.
pub fn close_after<T: 'static>(opened: Task<Result<T>>, window: &Window, cx: &mut App) {
    let own = window.window_handle();
    cx.spawn(async move |cx| {
        if opened.await.is_ok() {
            let _ = own.update(cx, |_, window, _| window.remove_window());
        }
    })
    .detach();
}

pub fn open_bench(
    api: Api,
    key: String,
    measuring: bool,
    cx: &mut App,
) -> Task<Result<(AnyWindowHandle, Entity<Bench>)>> {
    let hub = cx.new(|cx| Hub::new(api, key, cx));
    let options = window_options(size(px(1280.), px(800.)), size(px(720.), px(480.)), cx);
    gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("Pairbench");
        theme::apply(kept_theme(), window, cx);
        window
            .observe_window_appearance(|window, cx| {
                if kept_theme().is_none() {
                    theme::apply(None, window, cx);
                }
            })
            .detach();
        notify::start(&hub, window, cx);
        let bench = cx.new(|cx| Bench::new(hub.clone(), window, cx));
        if measuring {
            measure(bench.clone(), hub, window, cx);
        }
        bench
    })
}

fn main() -> Result<()> {
    env_logger::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{HELP}");
        return Ok(());
    }
    let measuring = args.iter().any(|arg| arg == "--measure");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let entered = match measuring {
        true => Ok(Some(("http://127.0.0.1:9".into(), String::new()))),
        false => enter(&args, &runtime),
    };
    let known = || {
        let host = value(&args, "--host").map(|host| address(&host));
        host.or_else(|| remembered().map(|(host, _)| host))
            .unwrap_or_else(|| HOST.into())
    };
    // The error of a pairing window that opens instead of the app.
    let (host, key, unpaired) = match entered {
        Ok(Some((host, key))) => (host, key, None),
        Ok(None) => (known(), String::new(), Some(String::new())),
        Err(error) => (known(), String::new(), Some(error.to_string())),
    };
    let api = Api::new(&host, &key, &runtime);
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            gpui_kit::component::set_locale(if words::is_english() { "en" } else { "ru" });
            theme::load_fonts(cx);
            bench::keys(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            match unpaired {
                Some(error) => pairing::open(api, host, error, cx).detach_and_log_err(cx),
                None => open_bench(api, key, measuring, cx).detach_and_log_err(cx),
            }
            cx.activate(true);
        });
    drop(runtime);
    Ok(())
}
