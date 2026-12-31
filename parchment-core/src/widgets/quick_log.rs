//! Entries keep their original wall time and offset when a notebook travels.
use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub at: DateTime<FixedOffset>,
    pub text: String,
}

impl State {
    pub fn append(&mut self, at: DateTime<FixedOffset>, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        // A clock correction can put a new entry before the last one.
        let index = self.entries.partition_point(|entry| entry.at <= at);
        self.entries.insert(
            index,
            Entry {
                at,
                text: text.to_owned(),
            },
        );
    }

    pub fn search_text(&self) -> String {
        self.entries
            .iter()
            .map(|entry| {
                format!(
                    "{} · {}",
                    entry.at.format("%Y-%m-%d %H:%M:%S %:z"),
                    entry.text
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chronological_order_reflects_instants_and_breaks_ties_in_insertion_order() {
        let mut log = State::default();
        let later = "2027-10-31T02:10:23+01:00".parse().unwrap();
        let earlier = "2027-10-31T02:50:00+02:00".parse().unwrap();
        log.append(later, "  Follow up ");
        log.append(earlier, "Start");
        log.append(later, "  ");
        log.append(later, "Done");
        let saved = serde_json::to_string(&log).unwrap();
        let reopened: State = serde_json::from_str(&saved).unwrap();
        assert_eq!(log, reopened);
        assert_eq!(
            reopened.search_text(),
            "2027-10-31 02:50:00 +02:00 · Start\n2027-10-31 02:10:23 +01:00 · Follow up\n2027-10-31 02:10:23 +01:00 · Done"
        );
    }
}
