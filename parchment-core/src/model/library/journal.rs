//! Date ownership follows page IDs. Titles and sidebar positions remain editable.
use super::*;
use chrono::{Datelike, NaiveDate};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Pattern {
    #[default]
    Journal,
    Blank,
    Saved(Id),
}

impl Pattern {
    const JOURNAL_NAME: &'static str = "Daily journal";
    pub const BUILT_INS: [(Self, &'static str); 2] = [
        (Self::Journal, Self::JOURNAL_NAME),
        (Self::Blank, "Blank page"),
    ];
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DailyNotes {
    pub folder: Option<Id>,
    pub days: BTreeMap<NaiveDate, Id>,
    pub pattern: Pattern,
}

fn page_template(template: &Template) -> bool {
    !template.database() && template.record_collection().is_none()
}

impl DailyNotes {
    pub(super) fn validate(&self, w: &Workspace) -> Result<()> {
        let mut seen = BTreeSet::new();
        for id in self.folder.iter().chain(self.days.values()) {
            ensure!(
                w.pages.contains_key(id) && seen.insert(id),
                "Invalid daily note"
            );
        }
        if let Pattern::Saved(id) = self.pattern {
            ensure!(
                w.library.templates.get(&id).is_some_and(page_template),
                "Missing daily note template"
            );
        }
        Ok(())
    }

    pub(super) fn forget(&mut self, removed: &BTreeSet<Id>) {
        self.folder = self.folder.filter(|id| !removed.contains(id));
        self.days.retain(|_, id| !removed.contains(id));
    }
}

impl Workspace {
    pub fn remove_template(&mut self, id: Id) {
        self.library.templates.remove(&id);
        if self.library.journal.pattern == Pattern::Saved(id) {
            self.library.journal.pattern = Pattern::default();
        }
    }

    pub fn journal_templates(&self) -> Vec<(Pattern, &str)> {
        let mut choices = Pattern::BUILT_INS.to_vec();
        choices.extend(
            self.library
                .templates
                .iter()
                .filter(|(_, t)| page_template(t))
                .map(|(&id, t)| (Pattern::Saved(id), t.name.as_str())),
        );
        choices[Pattern::BUILT_INS.len()..].sort_by_cached_key(|(_, name)| name.to_lowercase());
        choices
    }

    /// Create an independent copy. Only daily_note assigns a calendar date.
    pub fn create_from_pattern(&mut self, pattern: Pattern, parent: Option<Id>) -> Result<Id> {
        if let Pattern::Saved(template) = pattern {
            return self.use_template(template, parent);
        }
        ensure!(
            parent.is_none_or(|id| self.pages.contains_key(&id) && !self.is_hidden(id)),
            "The destination page is unavailable"
        );
        if pattern == Pattern::Blank {
            return Ok(self.add_page("", parent));
        }
        let id = self.add_page(Pattern::JOURNAL_NAME, parent);
        let page = self.pages.get_mut(&id).unwrap();
        page.icon = Some("calendar".into());
        page.blocks = [
            (BlockKind::Heading2, "Priorities"),
            (BlockKind::Checklist { checked: false }, ""),
            (BlockKind::Heading2, "Notes"),
            (BlockKind::Paragraph, ""),
            (BlockKind::Heading2, "Reflection"),
            (BlockKind::Paragraph, ""),
        ]
        .into_iter()
        .map(|(kind, text)| {
            let mut block = Block::of(kind);
            block.text = RichText::from_plain(text);
            block
        })
        .collect();
        Ok(id)
    }

    /// Opening an existing day never changes it. Trashing a day reserves its
    /// date until the user restores or permanently deletes the original page.
    pub fn daily_note(&mut self, date: NaiveDate) -> Result<Id> {
        let notes = &self.library.journal;
        if let Some(&id) = notes.days.get(&date) {
            ensure!(
                !self.is_hidden(id),
                "Restore the daily note for {date} from Trash first."
            );
            return Ok(id);
        }
        let parent = notes.folder;
        ensure!(
            parent.is_none_or(|id| !self.is_hidden(id)),
            "Restore the journal folder from Trash first."
        );
        let pattern = notes.pattern;
        if let Pattern::Saved(template) = pattern {
            ensure!(
                self.library
                    .templates
                    .get(&template)
                    .is_some_and(page_template),
                "Choose a page template for daily notes."
            );
        }
        // Instantiate first so a stale template cannot leave an empty folder.
        let id = self.create_from_pattern(pattern, parent)?;
        let page = self.pages.get_mut(&id).unwrap();
        page.title = date.format("%A, %B %-d, %Y").to_string();
        if matches!(pattern, Pattern::Saved(_)) {
            let iso = date.to_string();
            let weekday = date.format("%A").to_string();
            page.visit_blocks_mut(&mut |block| {
                if matches!(block.kind, BlockKind::Code { .. } | BlockKind::Bookmark) {
                    return;
                }
                for run in &mut block.text.runs {
                    if !run.marks.code && run.text.contains("{{") {
                        run.text = run
                            .text
                            .replace("{{date}}", &iso)
                            .replace("{{weekday}}", &weekday);
                    }
                }
            });
        } else if pattern == Pattern::Blank {
            page.icon = Some("calendar".into());
        }
        if parent.is_none() {
            let folder = self.add_page("Journal", None);
            self.pages.get_mut(&folder).unwrap().icon = Some("book-open".into());
            self.library.journal.folder = Some(folder);
        }
        let page = self.pages.get_mut(&id).unwrap();
        page.parent = self.library.journal.folder;
        page.position = -i64::from(date.num_days_from_ce());
        self.library.journal.days.insert(date, id);
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Store;

    #[test]
    fn built_ins_make_independent_pages_without_booking_a_day() -> Result<()> {
        let mut w = Workspace::default();
        assert_eq!(w.journal_templates(), Pattern::BUILT_INS);
        let parent = w.add_page("Notebook", None);
        let first = w.create_from_pattern(Pattern::Journal, Some(parent))?;
        w.pages.get_mut(&first).unwrap().blocks[1].text = RichText::from_plain("My priority");
        let second = w.create_from_pattern(Pattern::Journal, None)?;
        assert_eq!(w.parent(first), Some(parent));
        assert_eq!(w.parent(second), None);
        let page = &w.pages[&second];
        assert_eq!(page.title, "Daily journal");
        assert_eq!(page.icon.as_deref(), Some("calendar"));
        assert_eq!(
            page.blocks
                .iter()
                .map(|b| b.text.plain())
                .collect::<Vec<_>>(),
            ["Priorities", "", "Notes", "", "Reflection", ""]
        );
        let blank = w.create_from_pattern(Pattern::Blank, Some(parent))?;
        assert_eq!(w.parent(blank), Some(parent));
        assert!(w.pages[&blank].title.is_empty());
        assert!(w.pages[&blank].icon.is_none());
        assert_eq!(w.pages[&blank].blocks.len(), 1);
        assert_eq!(w.library.journal, DailyNotes::default());
        assert!(w.library.templates.is_empty());

        let date = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
        let day = w.daily_note(date)?;
        assert_ne!(day, first);
        assert_ne!(day, second);
        assert_eq!(w.pages[&day].title, "Sunday, December 13, 2026");
        assert_eq!(w.pages[&day].blocks.len(), 6);
        w.library.journal.pattern = Pattern::Blank;
        let journal = w.library.journal.clone();
        w.create_from_pattern(Pattern::Journal, None)?;
        assert_eq!(w.library.journal, journal);
        assert_eq!(w.daily_note(date)?, day);
        w.validate()
    }

    #[test]
    fn built_ins_reject_unavailable_destinations_without_creating_a_root_page() {
        let mut w = Workspace::default();
        let parent = w.add_page("Trashed", None);
        w.pages.get_mut(&parent).unwrap().trashed = true;
        for (pattern, _) in Pattern::BUILT_INS {
            assert!(w.create_from_pattern(pattern, Some(parent)).is_err());
            assert!(w.create_from_pattern(pattern, Some(new_id())).is_err());
        }
        assert_eq!(w.pages.len(), 1);
    }

    #[test]
    fn daily_notes_reopen_by_date_after_renaming_moving_and_saving() -> Result<()> {
        let date = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
        let mut w = Workspace::default();
        let unrelated = w.add_page("Sunday, December 13, 2026", None);
        let note = w.daily_note(date)?;
        assert_ne!(note, unrelated);
        assert_eq!(w.pages[&note].parent, w.library.journal.folder);
        assert_eq!(
            w.pages[&note].blocks[1].kind,
            BlockKind::Checklist { checked: false }
        );
        w.pages.get_mut(&note).unwrap().title = "A snow day".into();
        assert!(w.set_parent(note, Some(unrelated)));
        let copy = w.duplicate(note, false)?;
        assert_ne!(copy, note);
        let inbox = w.add_page("Inbox", None);
        w.library.inbox = Some(inbox);
        w.library.journal.pattern = Pattern::Blank;
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("journal.sqlite3");
        Store::save_copy(&w, Some(note), &file, None)?;
        let (mut store, mut loaded, _) = Store::open(&file)?;
        assert_eq!(loaded.daily_note(date)?, note);
        assert_eq!(loaded, w);
        let next = loaded.daily_note(date.succ_opt().unwrap())?;
        assert_ne!(note, next);
        assert_eq!(loaded.pages[&next].blocks.len(), 1);
        assert_eq!(loaded.pages[&next].icon.as_deref(), Some("calendar"));
        assert_eq!(loaded.pages[&next].parent, w.library.journal.folder);
        loaded.pages.get_mut(&inbox).unwrap().trashed = true;
        loaded.delete_forever(Some(inbox))?;
        assert!(loaded.library.inbox.is_none());
        store.save(&w, &loaded, Some(note))?;
        drop(store);
        assert_eq!(Store::open(&file)?.1, loaded);
        Ok(())
    }

    #[test]
    fn saved_journal_template_expands_dates_without_altering_the_snapshot() -> Result<()> {
        let mut w = Workspace::default();
        let source = w.add_page("Evening", None);
        let line = &mut w.pages.get_mut(&source).unwrap().blocks[0];
        line.text = RichText::with_marks(
            "{{weekday}} {{date}} ",
            Marks {
                bold: true,
                ..Default::default()
            },
        );
        line.text.append(RichText::with_marks(
            "{{date}}",
            Marks {
                code: true,
                ..Default::default()
            },
        ));
        let template = w.save_template(source, "Review", false)?;
        let ordinary = w.create_from_pattern(Pattern::Saved(template), Some(source))?;
        assert_eq!(w.parent(ordinary), Some(source));
        assert_eq!(w.pages[&ordinary].title, "Review");
        assert_eq!(
            w.pages[&ordinary].blocks[0].text.plain(),
            "{{weekday}} {{date}} {{date}}"
        );
        let mut db = Collection::new("Tasks");
        let record = db.add_record(&mut w.pages, "Draft");
        let database = db.id;
        w.collections.insert(database, db);
        w.save_template(record, "Task", false)?;
        w.save_template(database, "Tasks", false)?;
        assert_eq!(w.journal_templates().len(), 3);
        w.library.journal.pattern = Pattern::Saved(template);
        let day = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        let first = w.daily_note(day)?;
        let second = w.daily_note(day.succ_opt().unwrap())?;
        let heading = &w.pages[&first].blocks[0];
        assert_eq!(heading.text.plain(), "Thursday 2024-02-29 {{date}}");
        assert!(heading.text.runs[0].marks.bold);
        assert_ne!(heading.id, w.pages[&second].blocks[0].id);
        assert_eq!(
            w.pages[&second].blocks[0].text.plain(),
            "Friday 2024-03-01 {{date}}"
        );
        assert_eq!(
            w.pages[&source].blocks[0].text.plain(),
            "{{weekday}} {{date}} {{date}}"
        );
        w.remove_template(template);
        assert_eq!(w.library.journal.pattern, Pattern::default());
        assert_eq!(w.daily_note(day)?, first);
        w.validate()
    }

    #[test]
    fn trash_reserves_a_date_and_purging_releases_it() -> Result<()> {
        let mut w = Workspace::default();
        let date = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        let id = w.daily_note(date)?;
        let folder = w.library.journal.folder.unwrap();
        w.pages.get_mut(&id).unwrap().trashed = true;
        let previous = w.clone();
        assert!(w.daily_note(date).is_err());
        assert_eq!(w, previous);
        w.restore_item(id);
        assert_eq!(w.daily_note(date)?, id);
        w.pages.get_mut(&folder).unwrap().trashed = true;
        assert!(w.daily_note(date).is_err());
        assert!(w.daily_note(date.succ_opt().unwrap()).is_err());
        w.delete_forever(Some(folder))?;
        assert_eq!(w, Workspace::default());
        assert_ne!(w.daily_note(date)?, id);
        w.validate()
    }
}
