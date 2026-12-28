//! Sessions that start on a schedule while the app is open.

use crate::event::Mode;
use chrono::{DateTime, Datelike as _, Local};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Schedule {
    Every {
        minutes: u32,
    },
    /// `days` counts from Sunday, bit 0; none set means every day.
    At {
        hour: u8,
        minute: u8,
        days: u8,
    },
}

impl Default for Schedule {
    fn default() -> Self {
        Schedule::At {
            hour: 9,
            minute: 0,
            days: 0,
        }
    }
}

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
pub const WORKDAYS: u8 = 0b011_1110;

impl Schedule {
    /// `every 30m`, `every 2h`, `daily 09:00`, `workdays 9:30` or `mon,thu 18:00`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let help = "Write it as “every 30m”, “daily 09:00”, “workdays 09:00” or “mon,thu 18:00”.";
        let text = text.trim().to_lowercase();
        let (first, rest) = text.split_once(' ').ok_or(help)?;
        let rest = rest.trim();
        if first == "every" {
            let number: String = rest.chars().take_while(char::is_ascii_digit).collect();
            let unit = rest[number.len()..].trim();
            let factor = match unit {
                "m" | "min" | "minutes" => 1,
                "h" | "hour" | "hours" => 60,
                "d" | "day" | "days" => 1440,
                _ => return Err(help.into()),
            };
            let minutes = number.parse::<u32>().map_err(|_| help)?;
            let minutes = minutes.checked_mul(factor).ok_or(help)?;
            if minutes < 5 {
                return Err("The shortest interval is 5 minutes.".into());
            }
            return Ok(Schedule::Every { minutes });
        }
        let days = match first {
            "daily" => 0,
            "workdays" | "weekdays" => WORKDAYS,
            names => names.split(',').try_fold(0, |days, name| {
                let day = DAYS
                    .iter()
                    .position(|d| name.starts_with(&d.to_lowercase()));
                day.map(|d| days | 1 << d).ok_or(help)
            })?,
        };
        let (hour, minute) = rest.split_once(':').unwrap_or((rest, "0"));
        match (hour.parse(), minute.parse()) {
            (Ok(hour @ 0..24), Ok(minute @ 0..60)) => Ok(Schedule::At { hour, minute, days }),
            _ => Err(help.into()),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Schedule::Every { minutes } if minutes % 1440 == 0 => {
                format!("every {}d", minutes / 1440)
            }
            Schedule::Every { minutes } if minutes % 60 == 0 => format!("every {}h", minutes / 60),
            Schedule::Every { minutes } => format!("every {minutes}m"),
            Schedule::At { hour, minute, days } => {
                let days = match *days {
                    0 => "daily".into(),
                    WORKDAYS => "workdays".into(),
                    days => (0..7)
                        .filter(|d| days & 1 << d != 0)
                        .map(|d| DAYS[d].to_lowercase())
                        .collect::<Vec<_>>()
                        .join(","),
                };
                format!("{days} {hour:02}:{minute:02}")
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Automation {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub dir: PathBuf,
    pub agent: String,
    pub mode: Mode,
    pub worktree: bool,
    pub schedule: Schedule,
    pub enabled: bool,
    /// Seconds since 1970.
    pub last_run: u64,
    /// When it was set up or switched on; the schedule counts from there.
    pub from: u64,
    pub last_session: Option<String>,
    /// Why the last run did not start.
    pub error: Option<String>,
}

/// The time on the clocks here.
pub fn local(time: u64) -> DateTime<Local> {
    let time = DateTime::from_timestamp(time as i64, 0).unwrap_or_default();
    time.with_timezone(&Local)
}

/// How late the app may be in noticing that the time has come.
const GRACE: u64 = 120;

impl Automation {
    /// When it runs next, if it is switched on.
    pub fn next(&self, now: u64) -> Option<u64> {
        if !self.enabled {
            return None;
        }
        match self.schedule {
            Schedule::Every { minutes } => {
                let step = u64::from(minutes.max(1)) * 60;
                let last = self.last_run.max(self.from).min(now);
                Some(last + ((now - last) / step + 1) * step)
            }
            Schedule::At { hour, minute, days } => {
                let today = local(now);
                (0..8).find_map(|ahead| {
                    let day = today.date_naive() + chrono::Days::new(ahead);
                    if days != 0 && days & 1 << day.weekday().num_days_from_sunday() == 0 {
                        return None;
                    }
                    let time = day.and_hms_opt(hour.into(), minute.into(), 0)?;
                    let time = time.and_local_timezone(Local).earliest()?.timestamp() as u64;
                    (time > now).then_some(time)
                })
            }
        }
    }

    /// Whether it should run now. A time missed while the app was closed is skipped.
    pub fn is_due(&self, now: u64) -> bool {
        if !self.enabled {
            return false;
        }
        // A time that has not come yet means that the clock was set back.
        let known = |time: u64| if time > now + GRACE { 0 } else { time };
        let last = known(self.last_run).max(known(self.from));
        match self.schedule {
            // Counted on from the last run, so that opening the app sets nothing off by itself.
            Schedule::Every { minutes } => {
                let step = u64::from(minutes) * 60;
                let since = now.saturating_sub(last);
                since >= step && since % step < GRACE
            }
            Schedule::At { hour, minute, days } => {
                let today = local(now);
                let day = today.weekday().num_days_from_sunday();
                if days != 0 && days & 1 << day == 0 {
                    return false;
                }
                // An hour that the clocks skip counts as the one after it, and of one that
                // comes twice the first is taken.
                let at = |hour: u32| {
                    let time = today.date_naive().and_hms_opt(hour, minute.into(), 0)?;
                    time.and_local_timezone(Local).earliest()
                };
                let Some(at) = at(hour.into()).or_else(|| at(u32::from(hour) + 1)) else {
                    return false;
                };
                let at = at.timestamp() as u64;
                (at..at + GRACE).contains(&now) && last < at
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike as _;

    #[test]
    fn the_next_time_is_known() {
        let now = 1_700_000_000 / 60 * 60;
        let mut job = Automation {
            enabled: true,
            schedule: Schedule::parse("every 30m").unwrap(),
            from: now - 40 * 60,
            ..Automation::default()
        };
        assert_eq!(job.next(now), Some(now + 20 * 60));
        assert!(job.is_due(now + 20 * 60));
        for text in ["daily 09:05", "workdays 18:00", "sun 07:30"] {
            job.schedule = Schedule::parse(text).unwrap();
            let next = job.next(now).unwrap();
            assert!(next > now && next <= now + 8 * 86400);
            assert!(job.is_due(next), "{text}");
        }
        job.enabled = false;
        assert_eq!(job.next(now), None);
    }

    #[test]
    fn schedules_read_back_and_run_once() {
        for text in [
            "every 30m",
            "every 2h",
            "daily 09:05",
            "workdays 18:00",
            "mon,thu 07:30",
        ] {
            assert_eq!(Schedule::parse(text).unwrap().label(), text);
        }
        for bad in ["every 1m", "daily 25:00", "noday 9:00", "daily"] {
            assert!(Schedule::parse(bad).is_err(), "{bad}");
        }
        let now = 1_700_000_000 / 60 * 60;
        let time = local(now);
        let day = time.weekday().num_days_from_sunday();
        let (hour, minute) = (time.hour() as u8, time.minute() as u8);
        let mut job = Automation {
            enabled: true,
            schedule: Schedule::At {
                hour,
                minute,
                days: 1 << day,
            },
            ..Automation::default()
        };
        assert!(job.is_due(now) && job.is_due(now + 59));
        job.last_run = now;
        assert!(!job.is_due(now + 30), "once per minute");
        assert!(!job.is_due(now + 86_400), "another day");
        assert!(job.is_due(now + 7 * 86_400));
        (job.last_run, job.from) = (0, now + 10);
        assert!(!job.is_due(now + 20), "set up after the time had come");
        job.last_run = now + 86_400 * 30;
        assert!(job.is_due(now + 7 * 86_400), "the clock was set back");
        (job.last_run, job.from) = (now, 0);
        job.schedule = Schedule::Every { minutes: 10 };
        assert!(!job.is_due(now + 599) && job.is_due(now + 600));
        assert!(
            !job.is_due(now + 86_400 + 300) && job.is_due(now + 86_400),
            "the app was closed for a day"
        );
    }
}
