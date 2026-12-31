//! Store the start time and already elapsed duration, never one write per tick.
//! A running timer also counts time while the page or notebook is closed.
use serde::{Deserialize, Serialize};
pub const HISTORY_LIMIT: usize = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Stopwatch,
    Countdown,
    Pomodoro,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub mode: Mode,
    pub rest: bool,
    pub end: u64,
    pub duration: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub mode: Mode,
    pub since: Option<u64>,
    pub elapsed: u64,
    pub seconds: u32,
    pub focus_minutes: u32,
    pub break_minutes: u32,
    pub rest: bool,
    pub remember: bool,
    pub history: Vec<Session>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            mode: Mode::Stopwatch,
            since: None,
            elapsed: 0,
            seconds: 300,
            focus_minutes: 25,
            break_minutes: 5,
            rest: false,
            remember: false,
            history: Vec::new(),
        }
    }
}

pub fn label(mode: Mode, rest: bool) -> &'static str {
    match mode {
        Mode::Stopwatch => "Stopwatch",
        Mode::Countdown => "Countdown",
        Mode::Pomodoro if rest => "Break",
        Mode::Pomodoro => "Focus",
    }
}

impl State {
    pub fn search_text(&self) -> String {
        label(self.mode, self.rest).into()
    }

    pub fn limit(&self) -> Option<u64> {
        match self.mode {
            Mode::Stopwatch => None,
            Mode::Countdown => Some(u64::from(self.seconds.max(1)) * 1000),
            Mode::Pomodoro => {
                let minutes = if self.rest {
                    self.break_minutes
                } else {
                    self.focus_minutes
                };
                Some(u64::from(minutes.max(1)) * 60_000)
            }
        }
    }

    pub fn elapsed_at(&self, now: u64) -> u64 {
        self.elapsed
            .saturating_add(self.since.map_or(0, |start| now.saturating_sub(start)))
    }

    pub fn complete(&self) -> bool {
        self.limit().is_some_and(|limit| self.elapsed >= limit)
    }

    pub fn toggle(&mut self, now: u64) {
        if self.since.is_some() {
            self.elapsed = self.elapsed_at(now);
            self.since = None;
        } else {
            if self.complete() {
                if self.mode == Mode::Pomodoro {
                    self.rest = !self.rest;
                }
                self.elapsed = 0;
            }
            self.since = Some(now);
        }
    }

    pub fn reset(&mut self) {
        self.elapsed = 0;
        self.since = None;
    }

    pub fn record(&mut self, end: u64, duration: u64) {
        if self.remember && duration > 0 {
            self.history.insert(
                0,
                Session {
                    mode: self.mode,
                    rest: self.rest,
                    end,
                    duration,
                },
            );
            self.history.truncate(HISTORY_LIMIT);
        }
    }

    pub fn settle(&mut self, now: u64) -> bool {
        let (Some(_), Some(limit)) = (self.since, self.limit()) else {
            return false;
        };
        let elapsed = self.elapsed_at(now);
        if elapsed < limit {
            return false;
        }
        self.record(now.saturating_sub(elapsed - limit), limit);
        self.since = None;
        self.elapsed = limit;
        true
    }
}
