//! A calendar target is an instant, unlike the timer's relative duration.
//! Retain the original offset for stable search and export on other devices.
use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub title: String,
    pub target: Option<DateTime<FixedOffset>>,
}

impl State {
    pub fn search_text(&self) -> String {
        let Some(target) = self.target else {
            return self.title.clone();
        };
        let timestamp = target.format("%Y-%m-%d %H:%M %:z");
        if self.title.is_empty() {
            timestamp.to_string()
        } else {
            format!("{} · {timestamp}", self.title)
        }
    }
}

/// Round upcoming events up, and elapsed time down. There should never
/// be a minute of "0 minutes left" just before the target.
pub fn minutes_until(target: DateTime<FixedOffset>, now: DateTime<FixedOffset>) -> i64 {
    let delta = target - now;
    let minutes = delta.num_minutes();
    minutes + i64::from(delta > chrono::TimeDelta::minutes(minutes))
}

pub fn remaining(target: DateTime<FixedOffset>, now: DateTime<FixedOffset>) -> String {
    let delta = minutes_until(target, now);
    let minutes = delta.unsigned_abs();
    if minutes == 0 {
        return "Now".to_owned();
    }
    let mut parts = Vec::with_capacity(3);
    for (number, unit) in [
        (minutes / 1440, "day"),
        (minutes / 60 % 24, "hour"),
        (minutes % 60, "minute"),
    ] {
        if number > 0 {
            let suffix = if number == 1 { "" } else { "s" };
            parts.push(format!("{number} {unit}{suffix}"));
        }
    }
    let direction = if delta > 0 { "left" } else { "elapsed" };
    format!("{} {direction}", parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_from_remaining_to_elapsed_without_writing_the_block() {
        let target = "2028-03-01T00:00:00+01:00".parse().unwrap();
        let state = State {
            title: "Launch".into(),
            target: Some(target),
        };
        let saved = serde_json::to_string(&state).unwrap();
        for (now, label) in [
            ("2028-02-28T23:59:00+01:00", "1 day 1 minute left"),
            ("2028-02-29T22:59:59.999Z", "1 minute left"),
            ("2028-02-29T23:00:00Z", "Now"),
            ("2028-03-01T01:01:00+01:00", "1 hour 1 minute elapsed"),
            ("2028-03-02T01:00:00+02:00", "1 day elapsed"),
        ] {
            assert_eq!(remaining(target, now.parse().unwrap()), label);
        }
        let reopened: State = serde_json::from_str(&saved).unwrap();
        assert_eq!(reopened, state);
        assert_eq!(reopened.search_text(), "Launch · 2028-03-01 00:00 +01:00");
    }
}
