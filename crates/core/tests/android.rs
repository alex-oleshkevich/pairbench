//! Android emulators, with this program as a stand-in for `emulator` and `adb`. Links to it with
//! these names in a folder like that of the SDK are enough to try the tab, too.

use anyhow::{Context as _, Result};
use debil_core::android::{Avd, Hub, Input, Line, Phase};
use h2::server;
use serde_json::{Value, json};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SIZE: (u32, u32) = (300, 600);

fn main() {
    let name = std::env::args().next().unwrap_or_default();
    match Path::new(&name).file_stem().and_then(|n| n.to_str()) {
        Some("emulator") => emulator(),
        Some("adb") => adb(),
        _ => tests(),
    }
}

/// What the stand-ins share.
fn place(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("ANDROID_AVD_HOME").expect("no folder")).join(name)
}

fn is(name: &str) -> bool {
    place(name).exists()
}

fn say(file: &str, line: &str) {
    let mut file = std::fs::File::options()
        .create(true)
        .append(true)
        .open(place(file))
        .unwrap();
    writeln!(file, "{line}").unwrap();
}

fn running() -> PathBuf {
    PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap()).join("avd/running")
}

// ---- emulator ----

fn emulator() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "-accel-check") {
        std::process::exit(is("no-kvm").into());
    }
    if is("broken") {
        println!("INFO         | Checking system compatibility");
        println!("ERROR        | Not enough disk space to run this device");
        std::process::exit(1);
    }
    assert!(
        args.iter().any(|a| a == "-grpc-use-token"),
        "nobody may start it without a token"
    );
    let avd = &args[args.iter().position(|a| a == "-avd").unwrap() + 1];
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::create_dir_all(running()).unwrap();
        let token = if is("no-token") {
            ""
        } else {
            "grpc.token=secret\n"
        };
        let about = format!("port.serial=5554\navd.id={avd}\ngrpc.port={port}\n{token}");
        std::fs::write(
            running().join(format!("pid_{}.ini", std::process::id())),
            about,
        )
        .unwrap();
        let started = Instant::now();
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut connection = server::Builder::new().handshake(stream).await?;
                while let Some(request) = connection.accept().await {
                    let (request, answer) = request?;
                    tokio::spawn(serve(request, answer, started));
                }
                anyhow::Ok(())
            });
        }
    });
}

fn varint(out: &mut Vec<u8>, mut n: u64) {
    while n > 0x7f {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn number(out: &mut Vec<u8>, field: u64, n: u64) {
    varint(out, field << 3);
    varint(out, n);
}

fn bytes(out: &mut Vec<u8>, field: u64, data: &[u8]) {
    varint(out, field << 3 | 2);
    varint(out, data.len() as u64);
    out.extend_from_slice(data);
}

/// A screen that changes: a bar moves over it.
fn picture(tick: u32, png: bool) -> Vec<u8> {
    let (width, height) = SIZE;
    let mut pixels = image::RgbImage::from_pixel(width, height, image::Rgb([250, 251, 253]));
    for (x, y, pixel) in pixels.enumerate_pixels_mut() {
        if y < 40 {
            *pixel = image::Rgb([29, 92, 67]);
        } else if (500..560).contains(&y) && (20..280).contains(&x) {
            *pixel = image::Rgb([47, 111, 214]);
        } else if y / 10 == 10 + tick % 30 {
            *pixel = image::Rgb([220, 40, 40]);
        }
    }
    let data = match png {
        true => {
            let mut file = std::io::Cursor::new(vec![]);
            pixels.write_to(&mut file, image::ImageFormat::Png).unwrap();
            file.into_inner()
        }
        false => pixels.into_raw(),
    };
    let (mut format, mut image) = (vec![], vec![]);
    if is("turned") {
        bytes(&mut format, 2, &[8, 1]);
    }
    number(&mut format, 3, width.into());
    number(&mut format, 4, height.into());
    bytes(&mut image, 1, &format);
    bytes(&mut image, 4, &data);
    image
}

fn framed(message: &[u8]) -> Vec<u8> {
    let mut out = vec![0];
    out.extend((message.len() as u32).to_be_bytes());
    out.extend_from_slice(message);
    out
}

async fn serve(
    request: http::Request<h2::RecvStream>,
    mut answer: server::SendResponse<std::io::Cursor<Vec<u8>>>,
    started: Instant,
) -> Result<()> {
    let known = request
        .headers()
        .get("authorization")
        .is_some_and(|v| v == "Bearer secret");
    let method = request
        .uri()
        .path()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_owned();
    let mut body = request.into_body();
    let mut asked = vec![];
    while let Some(chunk) = body.data().await {
        asked.extend_from_slice(&chunk?);
    }
    let start = http::Response::builder().header("content-type", "application/grpc");
    if !known {
        answer.send_response(start.header("grpc-status", "16").body(())?, true)?;
        return Ok(());
    }
    // The real one is silent until Android has drawn something.
    while method == "streamScreenshot" && is("dark") {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut out = answer.send_response(start.body(())?, false)?;
    let mut send = |message: Vec<u8>| out.send_data(std::io::Cursor::new(framed(&message)), false);
    match method.as_str() {
        "getStatus" => {
            let mut status = vec![];
            number(
                &mut status,
                3,
                (started.elapsed() > Duration::from_millis(1500)).into(),
            );
            let mut settings = vec![];
            for (key, side) in [("hw.lcd.width", SIZE.0), ("hw.lcd.height", SIZE.1)] {
                let mut setting = vec![];
                bytes(&mut setting, 1, key.as_bytes());
                bytes(&mut setting, 2, side.to_string().as_bytes());
                bytes(&mut settings, 1, &setting);
            }
            bytes(&mut status, 5, &settings);
            send(status)?;
        }
        "getScreenshot" => send(picture(0, true))?,
        "streamScreenshot" => {
            for tick in 0.. {
                if send(picture(tick, false)).is_err() {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(if is("fast") { 16 } else { 200 })).await;
            }
        }
        _ => {
            let words: Vec<String> = asked[5..].iter().map(|b| b.to_string()).collect();
            say("calls", &format!("{method} {}", words.join(" ")));
            if method == "sendTouch" && asked.last() == Some(&0) && is("crashes") {
                crash();
            }
            send(vec![])?;
        }
    }
    let mut end = http::HeaderMap::new();
    end.insert("grpc-status", http::HeaderValue::from_static("0"));
    out.send_trailers(end)?;
    Ok(())
}

fn crash() {
    for text in [
        "FATAL EXCEPTION: main",
        "Process: com.parcels, PID: 4242",
        "java.lang.NumberFormatException: For input string: \"\"",
        "\tat com.parcels.ParcelForm.save(ParcelForm.kt:48)",
    ] {
        say(
            "log",
            &format!("12-27 09:41:14.001 10145  4242  4242 E AndroidRuntime: {text}"),
        );
    }
}

// ---- adb ----

const SCREEN: &str = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation="0">
    <node class="android.widget.TextView" text="Parcels" bounds="[0,0][300,40]" enabled="true"/>
    <node class="android.widget.EditText" resource-id="com.parcels:id/number" text="" hint="Number" clickable="true" bounds="[20,60][280,90]" enabled="true"/>
    <node class="android.widget.Button" text="Save" clickable="true" bounds="[20,500][280,560]" enabled="true"/></hierarchy>
UI hierchary dumped to: /dev/tty"#;

fn adb() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if is("adb-hangs") {
        std::thread::sleep(Duration::from_secs(3600));
    }
    let ["-s", "emulator-5554", rest @ ..] = &words[..] else {
        eprintln!("adb: device not found");
        std::process::exit(1);
    };
    match rest {
        ["exec-out", "uiautomator", ..] => println!("{SCREEN}"),
        ["emu", "kill"] => {
            for file in std::fs::read_dir(running()).unwrap().flatten() {
                let name = file.file_name().to_string_lossy().into_owned();
                let pid = name
                    .trim_start_matches("pid_")
                    .trim_end_matches(".ini")
                    .parse()
                    .unwrap();
                unsafe { libc::kill(pid, libc::SIGTERM) };
                std::fs::remove_file(file.path()).unwrap();
            }
        }
        ["shell", script] if script.starts_with("pm list packages") => {
            println!("package:com.parcels uid:10145");
            if !script.contains("-3") {
                println!("package:com.android.settings uid:1000");
            }
        }
        ["shell", script] if script.starts_with("cmd package") => {
            println!("priority=0\ncom.parcels/.Main")
        }
        ["logcat", ..] => follow(),
        rest => {
            say("calls", &rest.join(" "));
            println!("Success");
        }
    }
}

fn follow() {
    let mut shown = 0;
    loop {
        let text = std::fs::read_to_string(place("log")).unwrap_or_default();
        for line in text.lines().skip(shown) {
            println!("{line}");
            shown += 1;
        }
        std::thread::sleep(Duration::from_millis(50));
        if unsafe { libc::getppid() } == 1 {
            return;
        }
    }
}

// ---- tests ----

fn tests() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let own = std::env::current_exe().unwrap();
    // Nothing else runs yet.
    unsafe {
        std::env::set_var("ANDROID_HOME", dir.join("sdk"));
        std::env::remove_var("ANDROID_SDK_ROOT");
        std::env::set_var("ANDROID_AVD_HOME", dir);
        std::env::set_var("XDG_RUNTIME_DIR", dir.join("run"));
        std::env::set_var("HOME", dir);
    }
    for (folder, name) in [("emulator", "emulator"), ("platform-tools", "adb")] {
        std::fs::create_dir_all(dir.join("sdk").join(folder)).unwrap();
        std::os::unix::fs::symlink(&own, dir.join("sdk").join(folder).join(name)).unwrap();
    }
    std::fs::create_dir(dir.join("small.avd")).unwrap();
    std::fs::write(dir.join("small.ini"), "target=android-36\n").unwrap();
    // The settings can be wrong about the screen. The emulator itself knows.
    let config = "hw.keyboard=no\nhw.lcd.width=150\nhw.lcd.height=150\n";
    std::fs::write(dir.join("small.avd/config.ini"), config).unwrap();
    std::fs::write(dir.join("app.apk"), "").unwrap();
    std::fs::write(
        place("log"),
        "12-27 09:41:07.120 10145  4242  4242 I ParcelStore: loaded 3 parcels\n",
    )
    .unwrap();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        what_goes_wrong_is_told(dir).await;
        println!("test what_goes_wrong_is_told ... ok");
        an_agent_and_a_person_share_a_device(dir).await;
        println!("test an_agent_and_a_person_share_a_device ... ok");
    });
}

fn small() -> Avd {
    Avd {
        id: "small".into(),
        name: "small".into(),
        version: "API 36".into(),
        size: (150, 150),
        keyboard: false,
    }
}

async fn until<T>(what: &str, mut found: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(found) = found() {
            return found;
        }
        assert!(started.elapsed() < Duration::from_secs(30), "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn failure(hub: &Hub) -> String {
    until("it fails", || match hub.screen("s")?.phase {
        Phase::Failed(reason) => Some(reason),
        _ => None,
    })
    .await
}

async fn stopped() {
    until("it is gone", || {
        std::fs::read_dir(running())
            .unwrap()
            .next()
            .is_none()
            .then_some(())
    })
    .await
}

async fn what_goes_wrong_is_told(dir: &Path) {
    let hub = Hub::new(dir.join("logs"));
    std::fs::write(place("no-kvm"), "").unwrap();
    hub.look();
    let overview = until("a look", || hub.overview()).await;
    assert_eq!(overview.devices[0].avd, small());
    assert!(overview.obstacle.is_some());
    hub.open("s", small());
    assert!(failure(&hub).await.contains("an emulator cannot start"));
    assert!(hub.sessions().is_empty());
    std::fs::remove_file(place("no-kvm")).unwrap();

    std::fs::write(place("broken"), "").unwrap();
    hub.open("s", small());
    let reason = until("another reason", || match hub.screen("s")?.phase {
        Phase::Failed(reason) if reason.contains("disk") => Some(reason),
        _ => None,
    });
    assert_eq!(reason.await, "Not enough disk space to run this device");
    std::fs::remove_file(place("broken")).unwrap();

    std::fs::write(place("no-token"), "").unwrap();
    hub.open("s", small());
    until("it starts", || {
        (hub.screen("s")?.phase == Phase::Starting).then_some(())
    })
    .await;
    assert!(failure(&hub).await.contains("without a token"));
    std::fs::remove_file(place("no-token")).unwrap();
    // Nobody can use this one, so it does not go on.
    let file = std::fs::read_dir(running()).unwrap().next().unwrap();
    let file = file.unwrap().path();
    let number = number_in(&file);
    until("it is ended", || {
        (unsafe { libc::kill(number, 0) } != 0).then_some(())
    })
    .await;
    std::fs::remove_file(file).unwrap();
}

/// The process that a file is about.
fn number_in(file: &Path) -> i32 {
    let name = file.file_stem().unwrap().to_string_lossy();
    name.trim_start_matches("pid_").parse().unwrap()
}

async fn an_agent_and_a_person_share_a_device(dir: &Path) {
    let hub = Hub::new(dir.join("logs"));
    let act = |args: Value| {
        let hub: Arc<Hub> = hub.clone();
        async move {
            let args = hub.settle_on("s", dir, args);
            hub.act("s", &args).await.map_err(|e| format!("{e:#}"))
        }
    };
    let folders = [dir.to_owned()];
    let is_free = |session: &str, args: &Value| hub.is_free(session, &folders, args);
    let calls = || std::fs::read_to_string(place("calls")).unwrap_or_default();

    // Asked once for a device in a session, and again after the tab was closed.
    let open = hub.settle_on("s", dir, json!({ "action": "open" }));
    assert_eq!(open["device"], "small");
    assert!(!is_free("s", &open) && is_free("s", &json!({ "action": "list" })));
    hub.allow("s", &hub.settle_on("s", dir, json!({ "action": "list" })));
    assert!(!is_free("s", &open));
    hub.allow("s", &open);
    assert!(is_free("s", &open) && !is_free("other", &open));
    // A file from somewhere else is another question, also behind a link.
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(elsewhere.path().join("other.apk"), "").unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), dir.join("link")).unwrap();
    let install =
        |path: &str| hub.settle_on("s", dir, json!({ "action": "install", "path": path }));
    assert!(is_free("s", &install("app.apk")));
    for path in ["../other.apk", "/tmp/other.apk", "link/other.apk"] {
        assert!(!is_free("s", &install(path)), "{path}");
    }

    assert!(
        act(json!({ "action": "look" }))
            .await
            .unwrap_err()
            .contains("not open")
    );
    let (text, _) = act(json!({ "action": "open" })).await.unwrap();
    assert!(text.contains("3 button “Save”"), "{text}");
    std::fs::write(place("dark"), "").unwrap();
    hub.view("s", 1, Some(SIZE));
    // Longer than any other call may take.
    tokio::time::sleep(Duration::from_millis(10_500)).await;
    let dark = hub.screen("s").unwrap();
    assert!(dark.phase == Phase::Ready && dark.frame.is_none());
    std::fs::remove_file(place("dark")).unwrap();
    let frame = until("a picture", || hub.screen("s")?.frame).await;
    assert_eq!((frame.width, frame.data.len()), (300, 300 * 600 * 3));
    assert_eq!(hub.screen("s").unwrap().avd.size, SIZE);

    let (text, picture) = act(json!({ "action": "screenshot" })).await.unwrap();
    assert!(
        text.contains("300 × 600") && picture.unwrap().starts_with("data:image/png;base64,iVBOR")
    );
    assert!(
        act(json!({ "action": "press", "x": 900, "y": 3 }))
            .await
            .unwrap_err()
            .contains("outside")
    );

    std::fs::write(place("crashes"), "").unwrap();
    until("the log", || (!hub.log("s").is_empty()).then_some(())).await;
    let (text, _) = act(json!({ "action": "press", "name": "save" }))
        .await
        .unwrap();
    std::fs::remove_file(place("crashes")).unwrap();
    assert!(
        text.starts_with("Pressed button “Save”.\n\nOn the screen now:"),
        "{text}"
    );
    // The middle of the button is at 150, 530, and the finger goes up again.
    assert!(
        calls().contains("sendTouch 10 11 8 150 1 16 146 4 24 1 32 128 4\n"),
        "{}",
        calls()
    );
    assert!(
        calls().contains("sendTouch 10 10 8 150 1 16 146 4 24 1 32 0\n"),
        "{}",
        calls()
    );
    // Its first line comes without the name of the app.
    let named = || hub.crashes("s").pop().filter(|crash| !crash.app.is_empty());
    let crash = until("the crash", named).await;
    assert_eq!((crash.app.as_str(), crash.mine), ("com.parcels", true));
    let whole = |line: &Arc<Line>| line.text.contains("ParcelForm.kt:48");
    until("the rest", || hub.log("s").iter().any(whole).then_some(())).await;
    let (text, _) = act(json!({ "action": "logs", "level": "E" }))
        .await
        .unwrap();
    assert!(
        text.contains("ParcelForm.kt:48") && !text.contains("loaded"),
        "{text}"
    );

    act(json!({ "action": "type", "element": 2, "text": "it's 5" }))
        .await
        .unwrap();
    assert!(
        calls().contains(r#"shell input text "it's 5""#),
        "{}",
        calls()
    );
    let (text, _) = act(json!({ "action": "install", "path": "app.apk" }))
        .await
        .unwrap();
    assert!(text.contains("com.parcels"));
    act(json!({ "action": "start", "app": "com.parcels" }))
        .await
        .unwrap();
    assert!(
        act(json!({ "action": "start", "app": "a.b; reboot" }))
            .await
            .is_err()
    );
    assert!(
        act(json!({ "action": "press", "name": "Delete" }))
            .await
            .unwrap_err()
            .contains("There is:")
    );

    // No tab shows it, so only the emulator knows that it was turned.
    hub.view("s", 1, None);
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(place("turned"), "").unwrap();
    act(json!({ "action": "swipe", "direction": "up" }))
        .await
        .unwrap();
    std::fs::remove_file(place("turned")).unwrap();
    assert!(
        calls().ends_with("sendTouch 10 10 8 234 1 16 172 2 24 1 32 0\n"),
        "{}",
        calls()
    );

    // What one agent does makes the numbers of another one old.
    hub.open("other", small());
    let other = |args: Value| {
        let args = hub.settle_on("other", dir, args);
        let hub = hub.clone();
        async move { hub.act("other", &args).await.map_err(|e| format!("{e:#}")) }
    };
    other(json!({ "action": "look" })).await.unwrap();
    act(json!({ "action": "press", "element": 3 }))
        .await
        .unwrap();
    let old = other(json!({ "action": "press", "element": 3 })).await;
    assert!(old.unwrap_err().contains("Use look again"));
    act(json!({ "action": "press", "element": 3 }))
        .await
        .unwrap();
    assert_eq!(hub.sessions().len(), 2);
    hub.leave("other");
    assert_eq!(hub.sessions(), ["s"]);

    // While a finger of the person is down, the agent waits.
    hub.input(
        "s",
        Input::Touch {
            x: 0.5,
            y: 0.5,
            down: true,
        },
    );
    let press = act(json!({ "action": "press", "name": "Save" }));
    let person = async {
        until("the agent waits", || hub.screen("s")?.waiting.then_some(())).await;
        let before = calls().matches("24 1 32").count();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(calls().matches("24 1 32").count(), before);
        hub.input(
            "s",
            Input::Touch {
                x: 0.5,
                y: 0.5,
                down: false,
            },
        );
        hub.give_back("s");
        Instant::now()
    };
    let (pressed, given) = tokio::join!(press, person);
    pressed.unwrap();
    assert!(
        given.elapsed() < Duration::from_secs(4),
        "the button does not have to wait"
    );
    assert!(!hub.screen("s").unwrap().waiting);
    let touch = |down| {
        let (x, y) = (0.5, 0.5);
        hub.input("s", Input::Touch { x, y, down });
    };
    touch(true);
    hub.input("s", Input::Key("back"));
    let called = |what: &str| calls().contains(what).then_some(());
    until("the key", || called("shell input keyevent 4\n")).await;
    hub.rotate("s");
    until("it turns", || called("emu rotate\n")).await;

    // Closing the tab lifts the finger and leaves the device alone, but the agent has to ask
    // again.
    let lifted = || calls().matches("8 150 1 16 172 2 24 0 32 0\n").count();
    let before = lifted();
    hub.leave("s");
    until("the finger is lifted", || {
        (lifted() == before + 1).then_some(())
    })
    .await;
    assert!(hub.screen("s").is_none() && !is_free("s", &open));
    assert!(act(json!({ "action": "look" })).await.is_err());
    hub.open("s", small());
    assert!(hub.screen("s").unwrap().phase == Phase::Ready);

    // It is killed, and started again.
    let pid = std::fs::read_dir(running())
        .unwrap()
        .flatten()
        .next()
        .context("it runs")
        .unwrap();
    unsafe { libc::kill(number_in(&pid.path()), libc::SIGKILL) };
    assert_eq!(failure(&hub).await, "The emulator ended by itself.");
    std::fs::remove_file(pid.path()).unwrap();
    hub.open("s", small());
    until("it runs again", || {
        (hub.screen("s")?.phase == Phase::Ready).then_some(())
    })
    .await;
    hub.stop("small");
    assert!(hub.is_ending("small") && hub.screen("s").unwrap().phase == Phase::Stopping);
    until("the tab is empty", || {
        (hub.screen("s").is_none() && !hub.is_ending("small")).then_some(())
    })
    .await;
    stopped().await;
}
