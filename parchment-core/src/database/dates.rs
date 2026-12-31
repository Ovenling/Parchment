//! Scheduled values use local wall time. A recurrence is anchored at its
//! original start, so January 31 repeats on February 28 and March 31.
use super::*;
use chrono::{Datelike, Days, Months, NaiveDateTime, NaiveTime, TimeDelta};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CalendarPeriod {
    #[default]
    Month,
    Week,
    Day,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Frequency {
    #[default]
    Once,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Frequency {
    pub const ALL: [Self; 5] = [
        Self::Once,
        Self::Daily,
        Self::Weekly,
        Self::Monthly,
        Self::Yearly,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Once => "Never",
            Self::Daily => "Daily",
            Self::Weekly => "Weekly",
            Self::Monthly => "Monthly",
            Self::Yearly => "Yearly",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub start: NaiveDate,
    pub time: Option<NaiveTime>,
    pub end: Option<NaiveDate>,
    pub end_time: Option<NaiveTime>,
    pub repeat: Frequency,
    pub until: Option<NaiveDate>,
    pub remind_minutes: Option<u32>,
    pub dismissed: Option<NaiveDate>,
    /// The first date identifies the precise recurrence being deferred.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snooze: Option<(NaiveDate, NaiveDateTime)>,
}

impl Schedule {
    pub fn new(start: NaiveDate) -> Self {
        Self {
            start,
            time: None,
            end: None,
            end_time: None,
            repeat: Frequency::Once,
            until: None,
            remind_minutes: None,
            dismissed: None,
            snooze: None,
        }
    }

    pub fn at(stamp: NaiveDateTime) -> Self {
        Self {
            time: Some(stamp.time()),
            ..Self::new(stamp.date())
        }
    }
    pub fn valid(&self) -> bool {
        self.end.is_none_or(|end| end >= self.start)
            && self.end_time.is_none_or(|t| {
                self.end.is_some()
                    && self
                        .time
                        .is_some_and(|s| self.end != Some(self.start) || t >= s)
            })
            && self
                .until
                .is_none_or(|date| self.repeat != Frequency::Once && date >= self.start)
            && self.remind_minutes.is_none_or(|m| m <= 525600)
            && self.snooze.is_none_or(|(day, until)| {
                self.latest(day) == Some(day)
                    && self.trigger(day).is_some_and(|at| at < until)
                    && self.dismissed.is_none_or(|done| done < day)
            })
    }

    /// Reminder bookkeeping does not change the underlying date or automation.
    pub(crate) fn same_value(self, other: Self) -> bool {
        Self {
            dismissed: other.dismissed,
            snooze: other.snooze,
            ..self
        } == other
    }

    pub fn value(self) -> Value {
        if self == Self::new(self.start) {
            Value::Date(self.start)
        } else {
            Value::Schedule(self)
        }
    }

    fn parse_endpoint(raw: &str) -> Option<(NaiveDate, Option<NaiveTime>)> {
        let raw = raw.trim();
        if let Some((date, time)) = raw.split_once([' ', 'T']) {
            return Some((
                date.parse().ok()?,
                Some(NaiveTime::parse_from_str(time.trim(), "%H:%M").ok()?),
            ));
        }
        Some((NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok()?, None))
    }

    pub fn parse(raw: &str) -> Option<Value> {
        let mut chunks = raw.split('·').map(str::trim);
        let span = chunks.next()?;
        let (start, end) = span
            .split_once('→')
            .or_else(|| span.split_once(".."))
            .map_or((span, None), |(a, b)| (a, Some(b)));
        let (start, time) = Self::parse_endpoint(start)?;
        let mut s = Self {
            time,
            ..Self::new(start)
        };
        if let Some(end) = end {
            let (date, time) = Self::parse_endpoint(end)?;
            s.end = Some(date);
            s.end_time = time;
        }
        for chunk in chunks {
            if let Some(until) = chunk.strip_prefix("until ") {
                s.until = Some(until.parse().ok()?);
            } else if let Some(reminder) = chunk.strip_prefix("remind ") {
                s.remind_minutes = Some(reminder.strip_suffix('m')?.parse().ok()?);
            } else {
                s.repeat = Frequency::ALL
                    .into_iter()
                    .find(|f| f.label().eq_ignore_ascii_case(chunk))?;
            }
        }
        s.valid().then(|| s.value())
    }

    pub fn label(&self) -> String {
        let endpoint = |date: NaiveDate, time: Option<NaiveTime>| match time {
            Some(t) => format!("{date} {}", t.format("%H:%M")),
            None => date.to_string(),
        };
        let mut out = endpoint(self.start, self.time);
        if let Some(end) = self.end {
            out.push_str(&format!(" → {}", endpoint(end, self.end_time)));
        }
        if self.repeat != Frequency::Once {
            out.push_str(&format!(" · {}", self.repeat.label()));
        }
        if let Some(date) = self.until {
            out.push_str(&format!(" · until {date}"));
        }
        if let Some(m) = self.remind_minutes {
            out.push_str(&format!(" · remind {m}m"));
        }
        out
    }

    /// Most recent occurrence starting on or before the supplied day.
    pub fn latest(&self, day: NaiveDate) -> Option<NaiveDate> {
        let day = self.until.map_or(day, |last| day.min(last));
        if day < self.start {
            return None;
        }
        let elapsed = day.signed_duration_since(self.start).num_days() as u64;
        match self.repeat {
            Frequency::Once => Some(self.start),
            Frequency::Daily => Some(day),
            Frequency::Weekly => day.checked_sub_days(Days::new(elapsed % 7)),
            Frequency::Monthly | Frequency::Yearly => {
                let period = if self.repeat == Frequency::Monthly {
                    1
                } else {
                    12
                };
                let months = (day.year() - self.start.year()) * 12 + day.month() as i32
                    - self.start.month() as i32;
                let n = months as u32 / period * period;
                let candidate = self.start.checked_add_months(Months::new(n))?;
                if candidate <= day {
                    Some(candidate)
                } else {
                    self.start
                        .checked_add_months(Months::new(n.checked_sub(period)?))
                }
            }
        }
    }
    pub fn on(&self, day: NaiveDate) -> bool {
        let span = self.end.unwrap_or(self.start) - self.start;
        self.latest(day).is_some_and(|start| day - start <= span)
    }

    fn following(&self, occurrence: NaiveDate) -> Option<NaiveDate> {
        let next = match self.repeat {
            Frequency::Once => return None,
            Frequency::Daily => occurrence.succ_opt()?,
            Frequency::Weekly => occurrence.checked_add_days(Days::new(7))?,
            Frequency::Monthly | Frequency::Yearly => {
                // Always anchor to the original day, including after a short month.
                let elapsed = (occurrence.year() - self.start.year()) * 12
                    + occurrence.month() as i32
                    - self.start.month() as i32;
                let step = if self.repeat == Frequency::Monthly {
                    1
                } else {
                    12
                };
                self.start
                    .checked_add_months(Months::new((elapsed + step).try_into().ok()?))?
            }
        };
        self.until.is_none_or(|last| next <= last).then_some(next)
    }

    fn clock(&self) -> NaiveTime {
        self.time
            .unwrap_or_else(|| NaiveTime::from_hms_opt(9, 0, 0).unwrap())
    }

    pub(crate) fn trigger(&self, occurrence: NaiveDate) -> Option<NaiveDateTime> {
        occurrence
            .and_time(self.clock())
            .checked_sub_signed(TimeDelta::minutes(i64::from(self.remind_minutes?)))
    }

    /// Catch up to the most recent outstanding occurrence, otherwise return
    /// the next one. A snooze never shifts the recurrence or hides its successor.
    pub fn next_alert(&self, now: NaiveDateTime) -> Option<(NaiveDate, NaiveDateTime)> {
        let threshold =
            now.checked_add_signed(TimeDelta::minutes(i64::from(self.remind_minutes?)))?;
        let day = if threshold.time() < self.clock() {
            threshold.date().pred_opt()
        } else {
            Some(threshold.date())
        };
        let latest = day.and_then(|d| self.latest(d));
        let occurrence = if let Some(done) = self.dismissed.filter(|d| latest <= Some(*d)) {
            self.following(done)?
        } else {
            latest.unwrap_or(self.start)
        };
        if let Some((deferred, until)) = self.snooze
            && deferred == occurrence
        {
            if let Some(next) = self.following(occurrence)
                && let Some(trigger) = self.trigger(next)
                && trigger <= until
            {
                return Some((next, trigger));
            }
            return Some((occurrence, until));
        }
        Some((occurrence, self.trigger(occurrence)?))
    }

    pub fn due(&self, now: NaiveDateTime) -> Option<NaiveDate> {
        let (day, trigger) = self.next_alert(now)?;
        (trigger <= now).then_some(day)
    }
}

impl Value {
    pub fn schedule(&self) -> Option<Schedule> {
        match self {
            Self::Schedule(s) => Some(*s),
            Self::Date(day) => Some(Schedule::new(*day)),
            _ => None,
        }
    }
    pub fn date(&self) -> Option<NaiveDate> {
        Some(self.schedule()?.start)
    }
    pub fn end_date(&self) -> Option<NaiveDate> {
        let s = self.schedule()?;
        Some(s.end.unwrap_or(s.start))
    }
    pub(super) fn date_key(&self) -> Option<(NaiveDate, Option<NaiveTime>)> {
        let s = self.schedule()?;
        Some((s.start, s.time))
    }
    pub fn moved_to(&self, day: NaiveDate) -> Option<Self> {
        let mut s = self.schedule()?;
        let shift = day - s.start;
        if shift.is_zero() {
            return Some(self.clone());
        }
        if let Some(end) = s.end {
            s.end = Some(end.checked_add_signed(shift)?);
        }
        if let Some(until) = s.until {
            s.until = Some(until.checked_add_signed(shift)?);
        }
        s.start = day;
        s.dismissed = None;
        s.snooze = None;
        Some(s.value())
    }
    pub fn with_end(&self, day: NaiveDate) -> Option<Self> {
        let mut s = self.schedule()?;
        s.end = Some(day);
        s.valid().then(|| s.value())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn next_alert_preserves_month_end_and_lead_time_across_a_snooze() {
        let mut s = Schedule::parse("2028-01-31 00:15 · Monthly · until 2028-03-31 · remind 30m")
            .unwrap()
            .schedule()
            .unwrap();
        let first = s.start.pred_opt().unwrap().and_hms_opt(23, 45, 0).unwrap();
        let leap = NaiveDate::from_ymd_opt(2028, 2, 29).unwrap();
        let march = NaiveDate::from_ymd_opt(2028, 3, 31).unwrap();
        assert_eq!(
            s.next_alert(first - TimeDelta::minutes(1)),
            Some((s.start, first))
        );
        let deferred = first + TimeDelta::hours(1);
        s.snooze = Some((s.start, deferred));
        assert_eq!(s.due(first), None);
        assert_eq!(s.next_alert(first), Some((s.start, deferred)));
        assert_eq!(s.due(deferred), Some(s.start));
        s.snooze = None;
        s.dismissed = Some(s.start);
        assert_eq!(
            s.next_alert(deferred),
            Some((leap, leap.pred_opt().unwrap().and_time(first.time())))
        );
        s.dismissed = Some(leap);
        assert_eq!(
            s.next_alert(deferred),
            Some((march, march.pred_opt().unwrap().and_time(first.time())))
        );
        s.dismissed = Some(march);
        assert_eq!(s.next_alert(deferred), None);
    }

    #[test]
    fn a_long_snooze_never_masks_a_new_occurrence() {
        let mut s = Schedule::parse("2026-12-13 · Daily · remind 0m")
            .unwrap()
            .schedule()
            .unwrap();
        let now = s.start.and_hms_opt(9, 0, 0).unwrap();
        let tomorrow = now + TimeDelta::days(1);
        s.snooze = Some((s.start, tomorrow + TimeDelta::hours(2)));
        assert_eq!(s.next_alert(now), Some((tomorrow.date(), tomorrow)));
        assert_eq!(s.due(tomorrow), Some(tomorrow.date()));
        let moved = s
            .value()
            .moved_to(tomorrow.date())
            .unwrap()
            .schedule()
            .unwrap();
        assert!(moved.snooze.is_none());
        assert_eq!(moved.due(tomorrow), Some(tomorrow.date()));
    }

    #[test]
    fn ranges_move_as_one_and_reminders_only_repeat_when_due() {
        let value = Schedule::parse(
            "2028-01-31 10:00 → 2028-02-01 11:45 · Monthly · until 2028-03-31 · remind 15m",
        )
        .unwrap();
        assert_eq!(Schedule::parse(&value.display(&[])), Some(value.clone()));
        let mut s = value.schedule().unwrap();
        let leap = NaiveDate::from_ymd_opt(2028, 2, 29).unwrap();
        assert!(s.on(leap) && s.on(leap.succ_opt().unwrap()));
        s.dismissed = Some(s.start);
        assert_eq!(s.due(leap.and_hms_opt(9, 44, 59).unwrap()), None);
        assert_eq!(s.due(leap.and_hms_opt(9, 45, 0).unwrap()), Some(leap));
        assert!(s.on(NaiveDate::from_ymd_opt(2028, 3, 31).unwrap()));
        assert!(!s.on(NaiveDate::from_ymd_opt(2028, 4, 30).unwrap()));
        let moved = value.moved_to(leap).unwrap().schedule().unwrap();
        assert_eq!(moved.end, leap.succ_opt());
        assert_eq!(moved.end_time, s.end_time);
        assert!(Schedule::parse("2026-01-01 18:00 → 2026-01-01 15:00").is_none());
        assert!(value.with_end(s.start.pred_opt().unwrap()).is_none());
    }
}
