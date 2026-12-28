//! What the Android SDK of the person has: programs, virtual devices, and those that run.

use crate::config::{find_program, home};
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sdk {
    pub root: Option<PathBuf>,
    pub adb: Option<PathBuf>,
    pub emulator: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Avd {
    /// What the emulator calls it.
    pub id: String,
    pub name: String,
    /// Such as `API 36`, or nothing.
    pub version: String,
    /// The upright screen, in pixels.
    pub size: (u32, u32),
    /// Whether it takes letters from a keyboard. Otherwise they have to go through adb.
    pub keyboard: bool,
}

/// An emulator that runs, as it tells about itself in a file only its user can read.
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub avd: String,
    pub pid: i32,
    pub serial: String,
    pub port: Option<u16>,
    pub token: Option<String>,
}

fn variable(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn find() -> Sdk {
    let mut roots: Vec<PathBuf> = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .into_iter()
        .filter_map(variable)
        .collect();
    roots.extend([
        home().join("Android/Sdk"),
        home().join("Library/Android/sdk"),
    ]);
    if let Some(local) = variable("LOCALAPPDATA") {
        roots.push(local.join("Android/Sdk"));
    }
    let root = roots.into_iter().find(|root| root.is_dir());
    let program = |folder: &str, name: &str| {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        let own = root.as_ref().map(|root| root.join(folder).join(file));
        own.filter(|file| file.is_file())
            .or_else(|| find_program(name))
    };
    Sdk {
        adb: program("platform-tools", "adb"),
        emulator: program("emulator", "emulator"),
        root,
    }
}

fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut lines = text.lines().filter_map(|line| line.split_once('='));
    let found = lines.find(|(name, _)| name.trim() == key)?.1.trim();
    (!found.is_empty()).then_some(found)
}

pub fn avds() -> Vec<Avd> {
    let place = variable("ANDROID_AVD_HOME")
        .or_else(|| Some(variable("ANDROID_USER_HOME")?.join("avd")))
        .or_else(|| Some(variable("ANDROID_EMULATOR_HOME")?.join("avd")))
        .unwrap_or_else(|| home().join(".android/avd"));
    avds_in(&place)
}

fn avds_in(place: &Path) -> Vec<Avd> {
    let files = std::fs::read_dir(place).into_iter().flatten().flatten();
    let mut avds: Vec<Avd> = files.filter_map(|file| avd(place, &file.path())).collect();
    avds.sort_by(|a, b| a.name.cmp(&b.name));
    avds
}

fn avd(place: &Path, file: &Path) -> Option<Avd> {
    if file.extension()? != "ini" {
        return None;
    }
    let id = file.file_stem()?.to_str()?.to_owned();
    let about = std::fs::read_to_string(file).ok()?;
    let folder =
        value(&about, "path").map_or_else(|| place.join(format!("{id}.avd")), PathBuf::from);
    let config = std::fs::read_to_string(folder.join("config.ini")).ok()?;
    let name =
        value(&config, "avd.ini.displayname").map_or_else(|| id.replace('_', " "), String::from);
    let image = value(&config, "image.sysdir.1").unwrap_or_default();
    let image = image.split('/').chain(value(&about, "target"));
    let version = image
        .filter_map(|part| part.strip_prefix("android-"))
        .next();
    let side = |key: &str, usual| {
        value(&config, key)
            .and_then(|n| n.parse().ok())
            .filter(|n| *n > 0)
            .unwrap_or(usual)
    };
    Some(Avd {
        version: version.map(|v| format!("API {v}")).unwrap_or_default(),
        size: (side("hw.lcd.width", 1080), side("hw.lcd.height", 1920)),
        keyboard: value(&config, "hw.keyboard") == Some("yes"),
        id,
        name,
    })
}

pub fn running() -> Vec<Running> {
    let mut places = vec![
        home().join(".android/avd/running"),
        home().join("Library/Caches/TemporaryItems/avd/running"),
    ];
    places.extend(variable("XDG_RUNTIME_DIR").map(|dir| dir.join("avd/running")));
    places.extend(variable("ANDROID_EMULATOR_HOME").map(|dir| dir.join("avd/running")));
    places.extend(variable("LOCALAPPDATA").map(|dir| dir.join("Temp/avd/running")));
    let files = places
        .iter()
        .filter_map(|place| std::fs::read_dir(place).ok());
    let files = files.flatten().flatten().map(|file| file.path());
    let mut running: Vec<Running> = files
        .filter_map(|file| tells(&file))
        .filter(|r| is_alive(r.pid))
        .collect();
    // Two of the places can be the same folder.
    running.sort_by_key(|r| r.pid);
    running.dedup_by_key(|r| r.pid);
    running
}

fn tells(file: &Path) -> Option<Running> {
    let name = file.file_name()?.to_str()?.strip_prefix("pid_")?;
    let digits = name
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(name.len());
    let text = std::fs::read_to_string(file).ok()?;
    Some(Running {
        avd: value(&text, "avd.id")
            .or_else(|| value(&text, "avd.name"))?
            .to_owned(),
        pid: name[..digits].parse().ok().filter(|pid| *pid > 0)?,
        serial: format!(
            "emulator-{}",
            value(&text, "port.serial")?.parse::<u16>().ok()?
        ),
        port: value(&text, "grpc.port").and_then(|port| port.parse().ok()),
        token: value(&text, "grpc.token").map(String::from),
    })
}

pub fn is_alive(pid: i32) -> bool {
    #[cfg(unix)]
    return unsafe { libc::kill(pid, 0) } == 0;
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

/// Whether this computer can run emulators, in the words of the emulator itself if not.
pub async fn can_run(emulator: &Path) -> Result<(), String> {
    let mut check = tokio::process::Command::new(emulator);
    check
        .arg("-accel-check")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(20), check.output()).await else {
        return Err("The emulator does not start.".into());
    };
    if output.status.success() {
        return Ok(());
    }
    if cfg!(target_os = "linux") && !Path::new("/dev/kvm").exists() {
        return Err("KVM is off, so an emulator cannot start.".into());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let told = text.lines().map(str::trim).find(|line| line.len() > 8);
    Err(told
        .unwrap_or("Hardware acceleration is missing, so an emulator cannot start.")
        .into())
}

/// The device that adb is to talk to.
#[derive(Clone)]
pub struct Adb {
    pub program: PathBuf,
    pub serial: String,
}

impl Adb {
    pub fn command(&self, args: &[&str]) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(&self.program);
        command.args(["-s", &self.serial]).args(args);
        command.stdin(Stdio::null()).kill_on_drop(true);
        command
    }

    /// It can wait forever for a device that hangs, so nothing is asked without a limit.
    pub async fn ask(&self, args: &[&str], seconds: u64) -> Result<String> {
        let work = self.command(args).output();
        let Ok(output) = tokio::time::timeout(Duration::from_secs(seconds), work).await else {
            bail!(
                "adb did not answer in {seconds} seconds. If this goes on, run “adb kill-server” in a terminal, or stop the emulator and start it again"
            );
        };
        let output = output.context("adb could not start")?;
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if output.status.success() {
            return Ok(text);
        }
        let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let told = if error.is_empty() { text } else { error };
        ensure!(!told.is_empty(), "adb failed without a reason");
        Err(anyhow!(
            "adb: {}",
            told.strip_prefix("adb: ").unwrap_or(&told)
        ))
    }

    pub async fn shell(&self, script: &str, seconds: u64) -> Result<String> {
        self.ask(&["shell", script], seconds).await
    }
}

/// The line of the emulator's output that says why it ended.
pub fn why(log: &str) -> Option<String> {
    let bad = |line: &&str| {
        ["FATAL", "PANIC", "ERROR"]
            .iter()
            .any(|word| line.contains(word))
    };
    let line = log.lines().rfind(bad)?;
    let text = line.split_once('|').map_or(line, |(_, text)| text).trim();
    Some(text.chars().take(300).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_devices_and_those_that_run() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let file = dir.path().join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        write("Pixel_9.ini", "target=android-36\n");
        write(
            "Pixel_9.avd/config.ini",
            "hw.keyboard = yes\nhw.lcd.width=1080\nhw.lcd.height=2424\nimage.sysdir.1=system-images/android-35/google_apis/x86_64/\n",
        );
        write("gone.ini", "path=/nowhere\n");
        let expected = Avd {
            id: "Pixel_9".into(),
            name: "Pixel 9".into(),
            version: "API 35".into(),
            size: (1080, 2424),
            keyboard: true,
        };
        assert_eq!(avds_in(dir.path()), [expected]);

        let file = format!("pid_{}.ini", std::process::id());
        write(
            &file,
            "port.serial=5554\navd.id=Pixel_9\ngrpc.port=8554\ngrpc.token=abc\n",
        );
        let told = tells(&dir.path().join(&file)).unwrap();
        assert_eq!(
            (told.serial.as_str(), told.port),
            ("emulator-5554", Some(8554))
        );
        assert!(is_alive(told.pid));
        write("pid_1_info.ini", "port.serial=5554;x\navd.id=Pixel_9\n");
        assert_eq!(tells(&dir.path().join("pid_1_info.ini")), None);
    }

    #[test]
    fn tells_why_the_emulator_ended() {
        let log = "INFO | fine\nERROR        | Not enough space\nINFO | bye";
        assert_eq!(why(log).as_deref(), Some("Not enough space"));
        assert_eq!(why("INFO | fine"), None);
    }
}
