//! The log of a device, and the crashes in it.

use super::sdk::Adb;
use anyhow::Result;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

const KEPT: usize = 5000;
const KEPT_CRASHES: usize = 20;
/// Lines of one crash. A stack that overflowed has a thousand.
const LONGEST: usize = 60;
/// Android gives apps numbers from here on.
pub(super) const FIRST_APP: u32 = 10_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub time: String,
    pub uid: Option<u32>,
    pub pid: u32,
    /// `V`, `D`, `I`, `W`, `E` or `F`.
    pub level: char,
    pub tag: String,
    pub text: String,
    /// From an app that was installed later, rather than one that came with Android.
    pub mine: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Crash {
    /// Grows from one crash to the next.
    pub number: usize,
    pub time: String,
    pub app: String,
    pub title: String,
    pub lines: Vec<String>,
    pub mine: bool,
    pid: u32,
    tag: String,
}

/// An app: its number, its name, and whether it was installed later.
pub(super) type App = (u32, String, bool);

#[derive(Default)]
pub(super) struct Log {
    pub lines: VecDeque<Arc<Line>>,
    pub crashes: Vec<Crash>,
    /// All crashes ever, also those that were cleared away.
    pub total: usize,
    pub turn: u64,
    /// Some apps share a number.
    apps: HashMap<u32, Vec<(String, bool)>>,
}

/// `12-27 10:50:08.123 10145  1234  1250 I Tag     : text`
pub(super) fn parse(line: &str) -> Option<Line> {
    let (date, rest) = line.split_once(' ')?;
    let (time, rest) = rest.split_once(' ')?;
    let mut rest = rest.trim_start();
    let mut words = [""; 4];
    for word in &mut words {
        let end = rest.find(' ')?;
        *word = rest[..end].trim_end_matches(':');
        rest = rest[end..].trim_start();
    }
    let [uid, pid, _, level] = words;
    let (tag, text) = rest.split_once(':')?;
    let level = level.chars().next().filter(|_| level.len() == 1)?;
    Some(Line {
        time: format!("{date} {time}"),
        // System programs have names there.
        uid: uid.parse().ok(),
        pid: pid.parse().ok()?,
        level,
        tag: tag.trim().into(),
        text: text.strip_prefix(' ').unwrap_or(text).into(),
        mine: false,
    })
}

pub(super) async fn apps(adb: &Adb) -> Result<Vec<App>> {
    let list = |flag: &'static str| async move {
        let text = adb
            .shell(&format!("pm list packages -U {flag}"), 20)
            .await?;
        anyhow::Ok(text.lines().filter_map(app).collect::<Vec<_>>())
    };
    let later = list("-3").await?;
    let all = list("").await?.into_iter();
    Ok(all
        .map(|(uid, name)| (uid, name.clone(), later.contains(&(uid, name))))
        .collect())
}

/// `package:com.example uid:10145`
fn app(line: &str) -> Option<(u32, String)> {
    let (name, uid) = line.trim().strip_prefix("package:")?.split_once(" uid:")?;
    Some((uid.split(',').next()?.parse().ok()?, name.into()))
}

impl Log {
    pub fn knows(&self, uid: u32) -> bool {
        self.apps.contains_key(&uid)
    }

    pub fn set_apps(&mut self, apps: Vec<App>) {
        self.apps.clear();
        for (uid, name, mine) in apps {
            self.apps.entry(uid).or_default().push((name, mine));
        }
        self.turn += 1;
        let is_mine = |uid: Option<u32>| {
            uid.and_then(|uid| self.apps.get(&uid))
                .is_some_and(|apps| apps.iter().any(|app| app.1))
        };
        for line in &mut self.lines {
            if line.mine != is_mine(line.uid) {
                let line = Arc::make_mut(line);
                line.mine = is_mine(line.uid);
            }
        }
        let names: Vec<&String> = self
            .apps
            .values()
            .flatten()
            .filter(|app| app.1)
            .map(|app| &app.0)
            .collect();
        for crash in &mut self.crashes {
            crash.mine = names.contains(&&crash.app);
        }
    }

    pub fn number_of(&self, name: &str) -> Option<u32> {
        self.apps
            .iter()
            .find(|(_, apps)| apps.iter().any(|app| app.0 == name))
            .map(|(uid, _)| *uid)
    }

    pub fn add(&mut self, mut line: Line) {
        line.mine = line
            .uid
            .and_then(|uid| self.apps.get(&uid))
            .is_some_and(|apps| apps.iter().any(|app| app.1));
        self.notice(&line);
        self.lines.push_back(Arc::new(line));
        if self.lines.len() > KEPT {
            self.lines.pop_front();
        }
        self.turn += 1;
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.crashes.clear();
        self.turn += 1;
    }

    fn notice(&mut self, line: &Line) {
        let text = line.text.trim();
        let stopped =
            || line.tag == "ActivityManager" && line.level == 'E' && text.starts_with("ANR in ");
        let begins = match line.tag.as_str() {
            "AndroidRuntime" => line.level == 'E' && text.starts_with("FATAL EXCEPTION"),
            "DEBUG" => line.level == 'F' && text.starts_with("*** ***"),
            _ => stopped(),
        };
        if begins {
            let app = text
                .strip_prefix("ANR in ")
                .and_then(|rest| rest.split_whitespace().next());
            self.total += 1;
            self.crashes.push(Crash {
                number: self.total,
                time: line.time.clone(),
                title: app
                    .map(|_| "It does not respond.".into())
                    .unwrap_or_default(),
                app: app.unwrap_or_default().into(),
                pid: line.pid,
                tag: line.tag.clone(),
                ..Crash::default()
            });
            if self.crashes.len() > KEPT_CRASHES {
                self.crashes.remove(0);
            }
        }
        // The system goes on after an app that hangs, and has other things to say.
        let own = |crash: &&mut Crash| {
            crash.pid == line.pid && crash.tag == line.tag && matches!(line.level, 'E' | 'F')
        };
        let Some(crash) = self.crashes.last_mut().filter(own) else {
            return;
        };
        if crash.lines.len() < LONGEST {
            crash.lines.push(line.text.clone());
        }
        if let Some(rest) = text.strip_prefix("Process: ") {
            crash.app = rest.split(',').next().unwrap_or(rest).into();
        } else if let Some((_, rest)) = text.split_once(">>> ") {
            crash.app = rest.split(" <<<").next().unwrap_or(rest).into();
        } else if crash.title.is_empty()
            && !begins
            && (line.tag != "DEBUG" || text.starts_with("signal "))
        {
            crash.title = text.into();
        }
        let name = &crash.app;
        crash.mine = self
            .apps
            .values()
            .flatten()
            .any(|app| app.1 && app.0 == *name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crash_is_found_with_its_app_and_reason() {
        let mut log = Log::default();
        log.set_apps(vec![(10145, "com.parcels".into(), true)]);
        for line in [
            "12-27 09:41:07.120 10145  4242  4242 I ParcelStore: loaded: 3 parcels",
            "12-27 09:41:14.001 10145  4242  4242 E AndroidRuntime: FATAL EXCEPTION: main",
            "12-27 09:41:14.001 10145  4242  4242 E AndroidRuntime: Process: com.parcels, PID: 4242",
            "12-27 09:41:14.001 10145  4242  4242 E AndroidRuntime: java.lang.NumberFormatException: For input string: \"\"",
            "12-27 09:41:14.001 10145  4242  4242 E AndroidRuntime: \tat com.parcels.ParcelForm.save(ParcelForm.kt:48)",
            "12-27 09:41:15.000 system  600   700 E ActivityManager: ANR in com.other (com.other/.Main)",
            "12-27 09:41:15.100 system  600   700 I ActivityManager: Start proc 77:com.third",
            "--------- beginning of crash",
        ] {
            if let Some(line) = parse(line) {
                log.add(line);
            }
        }
        assert_eq!(log.lines.len(), 7);
        assert_eq!(
            (log.lines[0].tag.as_str(), log.lines[0].text.as_str()),
            ("ParcelStore", "loaded: 3 parcels")
        );
        assert!(log.lines[0].mine && !log.lines[5].mine);
        let [first, second] = &log.crashes[..] else {
            panic!("{:?}", log.crashes)
        };
        assert_eq!(first.app, "com.parcels");
        assert!(first.mine && first.title.starts_with("java.lang.NumberFormatException"));
        assert_eq!(first.lines.len(), 4);
        assert_eq!((second.app.as_str(), second.mine), ("com.other", false));
        assert_eq!((second.lines.len(), second.number), (1, 2));
    }

    #[test]
    fn a_crash_in_native_code_is_found_too() {
        let mut log = Log::default();
        for text in [
            "*** *** *** *** ***",
            "Build fingerprint: 'x'",
            "pid: 7, tid: 7, name: game  >>> com.game <<<",
            "signal 11 (SIGSEGV), code 1 (SEGV_MAPERR), fault addr 0x0",
        ] {
            log.add(
                parse(&format!(
                    "12-27 09:41:14.001  root  99  99 F DEBUG   : {text}"
                ))
                .unwrap(),
            );
        }
        assert_eq!(log.crashes[0].app, "com.game");
        assert!(log.crashes[0].title.starts_with("signal 11"));
    }
}
