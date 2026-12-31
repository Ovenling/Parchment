//! Conversations use the open workspace connection, so protection changes
//! and full backups include them. Keeping them outside Workspace also keeps
//! them out of LAN sync, page history, undo, and the notes search indexes.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatThread {
    pub id: Id,
    pub title: String,
    pub updated_ms: i64,
    pub pinned: bool,
}

const MISSING: &str = "This chat is no longer available.";

fn checked_title(title: &str) -> Result<&str> {
    let title = title.trim();
    ensure!(!title.is_empty(), "Enter a chat title.");
    Ok(title)
}

// SQLite backups include free pages. Clear old payloads on replacement as
// well as deletion, including overflow pages from long conversations.
fn secure_delete(db: &Connection) -> Result<()> {
    let mode: i32 = db.pragma_update_and_check(None, "secure_delete", 1, |row| row.get(0))?;
    ensure!(
        mode == 1,
        "Could not enable secure deletion of chat history."
    );
    Ok(())
}

impl Store {
    /// Load only the metadata used by the picker, newest activity first.
    pub fn chat_threads(&self) -> Result<Vec<ChatThread>> {
        let mut statement = self.connection.prepare(
            "SELECT id, title, updated_ms, pinned FROM chat_threads ORDER BY updated_ms DESC, rowid DESC"
        )?;
        let mut rows = statement.query([])?;
        let mut threads = Vec::new();
        while let Some(row) = rows.next()? {
            threads.push(ChatThread {
                id: Id::parse_str(&row.get::<_, String>(0)?)?,
                title: row.get(1)?,
                updated_ms: row.get(2)?,
                pinned: row.get(3)?,
            });
        }
        Ok(threads)
    }

    pub fn load_chat(&self, id: Id) -> Result<String> {
        self.chat_transcript(id, true)
    }

    /// Read the header and messages from one SQLite snapshot. Recall
    /// excludes images so searching never reads the photo column.
    pub fn chat_transcript(&self, id: Id, images: bool) -> Result<String> {
        let tx = self.connection.unchecked_transaction()?;
        let (header, count): (String, i64) = tx
            .query_row(
                "SELECT header, message_count FROM chat_threads WHERE id=?1",
                [id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .context(MISSING)?;
        let count = usize::try_from(count)?;
        let mut transcript = header
            .strip_suffix('}')
            .context("Invalid chat header")?
            .to_owned();
        if transcript != "{" {
            transcript.push(',');
        }
        transcript.push_str(r#""messages":["#);
        let sql = if images {
            "SELECT position, body, images FROM chat_messages WHERE thread=?1 ORDER BY position"
        } else {
            "SELECT position, body, NULL FROM chat_messages WHERE thread=?1 ORDER BY position"
        };
        let mut stmt = tx.prepare_cached(sql)?;
        let mut rows = stmt.query([id.to_string()])?;
        let mut seen = 0usize;
        while let Some(row) = rows.next()? {
            ensure!(
                row.get::<_, i64>(0)? == i64::try_from(seen)?,
                "Missing chat message"
            );
            if seen != 0 {
                transcript.push(',');
            }
            let body = row.get_ref(1)?.as_str()?;
            if let Some(images) = row.get_ref(2)?.as_str_or_null()? {
                let fields = body.strip_suffix('}').context("Invalid chat message")?;
                transcript.push_str(fields);
                if fields != "{" {
                    transcript.push(',');
                }
                transcript.push_str(r#""images":"#);
                transcript.push_str(images);
                transcript.push('}');
            } else {
                transcript.push_str(body);
            }
            seen += 1;
        }
        ensure!(seen == count, "Incomplete chat history");
        transcript.push_str("]}");
        Ok(transcript)
    }

    /// Create a thread on the first message. Later writes compare the
    /// cursor and append the new messages with the updated working context.
    pub fn append_chat(
        &self,
        thread: &ChatThread,
        first: usize,
        header: &str,
        messages: &[(String, Option<String>)],
    ) -> Result<()> {
        let count = first
            .checked_add(messages.len())
            .context("Too many messages")?;
        ensure!(count > 0, "Empty conversation");
        let count = i64::try_from(count)?;
        secure_delete(&self.connection)?;
        let tx = self.connection.unchecked_transaction()?;
        let id = thread.id.to_string();
        if first == 0 {
            tx.execute(
                "INSERT INTO chat_threads (id, title, updated_ms, pinned, header, message_count)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    id,
                    checked_title(&thread.title)?,
                    thread.updated_ms,
                    thread.pinned,
                    header,
                    count
                ],
            )?;
        } else {
            let updated = tx.execute(
                "UPDATE chat_threads SET updated_ms=?2, header=?3, message_count=?4
                 WHERE id=?1 AND message_count=?5",
                params![id, thread.updated_ms, header, count, i64::try_from(first)?],
            )?;
            ensure!(
                updated == 1,
                "Chat was deleted or changed. Reopen the conversation."
            );
        }
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO chat_messages (thread, position, body, images) VALUES (?1,?2,?3,?4)",
            )?;
            for (offset, (body, images)) in messages.iter().enumerate() {
                insert.execute(params![id, i64::try_from(first + offset)?, body, images])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// A pin changes the display order only. Don't make an older chat the
    /// most recent conversation or rewrite its transcript when pinning.
    pub fn set_chat_pinned(&self, id: Id, pinned: bool) -> Result<()> {
        let updated = self.connection.execute(
            "UPDATE chat_threads SET pinned=?2 WHERE id=?1",
            params![id.to_string(), pinned],
        )?;
        ensure!(updated == 1, MISSING);
        Ok(())
    }

    pub fn rename_chat(&self, id: Id, title: &str) -> Result<()> {
        let title = checked_title(title)?;
        secure_delete(&self.connection)?;
        let updated = self.connection.execute(
            "UPDATE chat_threads SET title=?2 WHERE id=?1",
            params![id.to_string(), title],
        )?;
        ensure!(updated == 1, MISSING);
        Ok(())
    }

    pub fn delete_chat(&self, id: Id) -> Result<()> {
        secure_delete(&self.connection)?;
        let deleted = self
            .connection
            .execute("DELETE FROM chat_threads WHERE id=?1", [id.to_string()])?;
        ensure!(deleted == 1, MISSING);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::Key;

    fn thread(title: &str, updated_ms: i64) -> ChatThread {
        ChatThread {
            id: Id::new_v4(),
            title: title.into(),
            updated_ms,
            pinned: false,
        }
    }

    fn message(text: &str) -> (String, Option<String>) {
        (serde_json::json!({"body":text}).to_string(), None)
    }

    const HEADER: &str = r#"{"pending":false}"#;

    #[test]
    fn appends_leave_earlier_images_untouched_and_failure_rolls_back() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (store, _, _) = Store::open(&dir.path().join("notes"))?;
        let row = thread("Images", 2);
        let photo = (r#"{"body":"photo"}"#.into(), Some(r#"["abc"]"#.into()));
        store.append_chat(&row, 0, r#"{"pending":true}"#, &[photo])?;
        assert!(!store.chat_transcript(row.id, false)?.contains("abc"));
        store.connection.execute_batch(
            "CREATE TEMP TRIGGER keep_old_messages BEFORE UPDATE ON chat_messages
             BEGIN SELECT RAISE(ABORT,'unexpected update'); END;
             CREATE TEMP TRIGGER forbid_delete BEFORE DELETE ON chat_messages
             BEGIN SELECT RAISE(ABORT,'unexpected deletion'); END;",
        )?;
        let changes = store.connection.total_changes();
        store.append_chat(&row, 1, HEADER, &[message("reply")])?;
        assert_eq!(store.connection.total_changes() - changes, 2);
        let saved = store.load_chat(row.id)?;
        assert!(saved.contains("abc") && saved.contains("reply"));
        assert!(
            store
                .append_chat(&row, 1, HEADER, &[message("stale")])
                .is_err()
        );
        store.connection.execute_batch(
            "CREATE TEMP TRIGGER fail_append BEFORE INSERT ON chat_messages
             BEGIN SELECT RAISE(ABORT,'simulated write failure'); END;",
        )?;
        assert!(
            store
                .append_chat(&row, 2, r#"{"pending":true}"#, &[message("lost")])
                .is_err()
        );
        assert_eq!(store.load_chat(row.id)?, saved);
        store.connection.execute_batch(
            "DROP TRIGGER keep_old_messages; DROP TRIGGER forbid_delete; DROP TRIGGER fail_append;",
        )?;
        store.delete_chat(row.id)?;
        assert!(store.append_chat(&row, 2, HEADER, &[]).is_err());
        let entries: i64 =
            store
                .connection
                .query_row("SELECT count(*) FROM chat_messages", [], |row| row.get(0))?;
        assert_eq!(entries, 0);
        Ok(())
    }

    #[test]
    fn missing_messages_do_not_open_as_a_partial_transcript() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (store, _, _) = Store::open(&dir.path().join("notes"))?;
        let row = thread("Lost", 1);
        store.append_chat(&row, 0, HEADER, &[message("first"), message("second")])?;
        store
            .connection
            .execute("DELETE FROM chat_messages WHERE position=0", [])?;
        assert!(store.load_chat(row.id).is_err());
        store.connection.execute("DELETE FROM chat_messages", [])?;
        assert!(store.load_chat(row.id).is_err());
        Ok(())
    }

    #[test]
    fn existing_threads_keep_their_content_and_recency_when_pinned() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notes");
        let (store, _, _) = Store::open(&path)?;
        let mut old = thread("Plans", 1);
        store.append_chat(&old, 0, HEADER, &[message("details")])?;
        let newer = thread("Latest", 2);
        store.append_chat(&newer, 0, HEADER, &[message("separate")])?;
        let prior = store.load_chat(old.id)?;
        store.set_chat_pinned(old.id, true)?;
        assert_eq!(store.load_chat(old.id)?, prior);
        store.rename_chat(old.id, "Updated plans")?;
        old.title = "Updated plans".into();
        store.append_chat(&old, 1, HEADER, &[message("continued")])?;
        drop(store);
        let (store, _, _) = Store::open(&path)?;
        old.pinned = true;
        assert_eq!(store.chat_threads()?, [newer, old.clone()]);
        assert!(store.load_chat(old.id)?.contains("continued"));
        store.set_chat_pinned(old.id, false)?;
        assert!(!store.chat_threads()?[1].pinned);
        store.delete_chat(old.id)?;
        assert!(store.set_chat_pinned(old.id, true).is_err());
        Ok(())
    }

    #[test]
    fn chat_activity_preserves_sessions_and_never_recreates_deleted_threads() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notebook.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        assert!(store.chat_threads()?.is_empty());
        let mut w = empty.clone();
        let note = w.add_page("Tasks", None);
        store.save_with_session(&empty, &w, Some(note), Some("[]"))?;
        let revision = store.revision;
        let mut first = thread("PrivateThread", 1);
        let second = thread("Another chat", 2);
        store.append_chat(&first, 0, HEADER, &[message("PrivatePayload 🍪")])?;
        store.append_chat(&second, 0, HEADER, &[message("separate")])?;
        assert!(
            store
                .append_chat(&first, 0, HEADER, &[message("duplicate")])
                .is_err()
        );
        assert!(store.rename_chat(first.id, " ").is_err());
        store.rename_chat(first.id, "  PrivateChat  ")?;
        assert_eq!(store.chat_threads()?[0], second);
        first.updated_ms = 3;
        store.append_chat(&first, 1, r#"{"summary":"Привет"}"#, &[])?;
        assert_eq!(store.revision, revision);
        assert!(store.versions(note)?.is_empty());
        assert!(store.search("Private")?.is_empty());
        drop(store);

        let (store, loaded, recent) = Store::open(&path)?;
        assert_eq!(store.revision, revision);
        assert_eq!(store.tab_session()?.as_deref(), Some("[]"));
        assert_eq!(recent, Some(note));
        assert_eq!(loaded, w);
        first.title = "PrivateChat".into();
        assert_eq!(store.chat_threads()?, vec![first.clone(), second.clone()]);
        let body: serde_json::Value = serde_json::from_str(&store.load_chat(first.id)?)?;
        assert_eq!(body["summary"], "Привет");
        assert_eq!(body["messages"][0]["body"], "PrivatePayload 🍪");
        store.delete_chat(first.id)?;
        assert!(store.load_chat(first.id).is_err());
        assert!(store.append_chat(&first, 1, HEADER, &[]).is_err());
        assert!(store.rename_chat(first.id, "Late rename").is_err());
        assert_eq!(store.chat_threads()?, vec![second]);
        Ok(())
    }

    #[test]
    fn chat_is_local_to_its_replica_and_deleted_bytes_stay_out_of_new_backups() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut store, empty, _) = Store::open(&dir.path().join("host"))?;
        let row = thread("Local", 4);
        let marker = "chat-overflow-secret";
        let long = marker.repeat(5000);
        let header = serde_json::json!({"summary":long}).to_string();
        store.append_chat(&row, 0, &header, &[message("first")])?;
        let mut remote = empty.clone();
        remote.add_page("Shared", None);
        store.append_peer_state(&empty, &remote, None, b"base", b"", b"settings")?;
        assert!(store.load_chat(row.id)?.contains(&long));
        let replica = dir.path().join("peer");
        Store::create_synced(
            &replica,
            &remote,
            None,
            b"settings",
            &crate::storage::LanJournal {
                header: b"base".to_vec(),
                entries: vec![],
            },
        )?;
        let (peer, _, _) = Store::open(&replica)?;
        assert!(peer.chat_threads()?.is_empty());
        for replace in [true, false] {
            store.connection.pragma_update(None, "secure_delete", 0)?;
            if replace {
                store.append_chat(&row, 1, HEADER, &[])?;
            } else {
                store.append_chat(&row, 1, HEADER, &[message(&long)])?;
                store.delete_chat(row.id)?;
            }
            let backup = dir.path().join(if replace { "updated" } else { "deleted" });
            store.backup_to(&backup)?;
            assert!(
                !fs::read(backup)?
                    .windows(marker.len())
                    .any(|s| s == marker.as_bytes())
            );
        }
        Ok(())
    }

    #[test]
    fn full_backups_and_password_changes_preserve_chats() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("protected");
        let backup = dir.path().join("backup");
        let restored = dir.path().join("restored");
        let (mut store, _, _) = Store::open(&path)?;
        let first = (Key::new([15; 32]), [16; 16]);
        let next = (Key::new([17; 32]), [18; 16]);
        let mut row = thread("Private Chat", 9);
        row.pinned = true;
        store.append_chat(&row, 0, HEADER, &[message("Private Conversation")])?;
        store.protect(Some(first))?;
        store.append_chat(&row, 1, HEADER, &[message("Protected")])?;
        let body = store.load_chat(row.id)?;
        store.protect(Some(next.clone()))?;
        store.backup_to(&backup)?;
        assert!(!fs::read(&backup)?.windows(7).any(|s| s == b"Private"));
        Store::restore_with_key(&backup, &restored, Some(next.clone()))?;
        let (mut reopened, _, _) = Store::open_with_key(&restored, Some(next))?;
        assert_eq!(reopened.chat_threads()?, vec![row.clone()]);
        reopened.protect(None)?;
        assert_eq!(reopened.load_chat(row.id)?, body);
        Ok(())
    }
}
