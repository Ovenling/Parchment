//! Share searchable PDF pages between the notebook and the viewer. Extraction,
//! content hashing and FTS construction all run on a separate worker. No
//! extracted text is written to the user's database or to a persistent cache.
#[cfg(target_os = "linux")]
use super::output;
use super::{Arc, Id, OnceLock, Weak, egui, mpsc};
#[cfg(target_os = "linux")]
use anyhow::Context as _;
use anyhow::{Result, ensure};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Mutex};
#[cfg(target_os = "linux")]
use std::{io::Write, process::Command};

const MAX_TEXT: u64 = 8 << 20;
pub(super) const MAX_PAGES: usize = 20_000;
const CACHE_LIMIT: usize = 64 << 20;

// Windows.Data.Pdf exposes rendered sheets, not their text. Decode the text
// here so that search results can point to the original one-based page.
#[cfg(windows)]
fn extract_windows(bytes: &[u8], cancelled: &impl Fn() -> bool) -> Result<Vec<u8>> {
    ensure!(!cancelled(), "PDF search cancelled");
    let pdf = lopdf::Document::load_mem(bytes)?;
    ensure!(!pdf.is_encrypted(), "PDF is password-protected");
    let count = pdf.page_iter().take(MAX_PAGES + 1).count();
    ensure!(count <= MAX_PAGES, "PDF has too many pages to search");
    let mut text = String::new();
    for number in 1..=count as u32 {
        ensure!(!cancelled(), "PDF search cancelled");
        let sheet = pdf.extract_text(&[number])?;
        ensure!(
            text.len() + sheet.len() < MAX_TEXT as usize,
            "PDF text exceeds the size limit"
        );
        text.extend(sheet.chars().map(|c| if c == '\x0c' { ' ' } else { c }));
        text.push('\x0c');
    }
    Ok(text.into_bytes())
}

pub(crate) struct Pages {
    text: Vec<String>,
    // SQLite connections are Send but not Sync. This index only serves
    // queries after the worker has finished its transaction.
    index: Mutex<Connection>,
    bytes: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub number: usize,
    pub snippet: String,
}

impl Pages {
    fn extract(bytes: &[u8], cancelled: impl Fn() -> bool) -> Result<Self> {
        #[cfg(target_os = "android")]
        let (_, out) = super::android_output(bytes, None, MAX_TEXT, &cancelled)?;
        #[cfg(windows)]
        let out = extract_windows(bytes, &cancelled)?;
        #[cfg(target_os = "linux")]
        let out = {
            let mut file = tempfile::NamedTempFile::new()?;
            file.write_all(bytes)?;
            output(
                Command::new("pdftotext")
                    .args(["-q", "-enc", "UTF-8", "-l"])
                    .arg((MAX_PAGES + 1).to_string())
                    .arg(file.path())
                    .arg("-"),
                MAX_TEXT,
                &cancelled,
            )
            .context("Could not extract PDF text")?
        };
        Self::build(std::str::from_utf8(&out)?, cancelled)
    }

    fn build(out: &str, cancelled: impl Fn() -> bool) -> Result<Self> {
        crate::security::initialize()?;
        let mut db = Connection::open_in_memory()?;
        db.execute_batch("PRAGMA temp_store=MEMORY; CREATE VIRTUAL TABLE pages USING fts5(body)")?;
        let tx = db.transaction()?;
        let mut text = Vec::new();
        let mut bytes = 0;
        {
            let mut insert = tx.prepare("INSERT INTO pages(rowid, body) VALUES (?1,?2)")?;
            // A page break also follows blank pages. Never renumber them.
            for raw in out.split_terminator('\u{c}') {
                ensure!(text.len() < MAX_PAGES, "PDF has too many pages to search");
                ensure!(!cancelled(), "PDF search cancelled");
                let mut body = String::new();
                for word in raw.split_whitespace() {
                    if !body.is_empty() {
                        body.push(' ');
                    }
                    body.push_str(word);
                }
                bytes += body.len();
                if !body.is_empty() {
                    insert.execute(rusqlite::params![text.len() as i64 + 1, body])?;
                }
                text.push(body);
            }
        }
        tx.commit()?;
        ensure!(bytes > 0, "No selectable text in this PDF");
        let count: i64 = db.pragma_query_value(None, "page_count", |r| r.get(0))?;
        let size: i64 = db.pragma_query_value(None, "page_size", |r| r.get(0))?;
        bytes += (count * size) as usize + text.len() * size_of::<String>();
        Ok(Self {
            text,
            index: Mutex::new(db),
            bytes,
        })
    }

    pub(crate) fn page(&self, number: usize) -> Option<&str> {
        self.text.get(number.checked_sub(1)?).map(String::as_str)
    }

    /// Borrow the same normalized text used by FTS. Blank sheets are skipped
    /// only after numbering so a match still opens the correct PDF page.
    pub(crate) fn nonempty(&self) -> impl Iterator<Item = (usize, &str)> {
        self.text
            .iter()
            .enumerate()
            .filter(|(_, body)| !body.is_empty())
            .map(|(index, body)| (index + 1, body.as_str()))
    }

    pub(crate) fn find(&self, query: &str, limit: usize) -> Result<Vec<Row>> {
        let terms = crate::storage::search_terms(query);
        if terms.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let db = self
            .index
            .lock()
            .map_err(|_| anyhow::anyhow!("PDF index unavailable"))?;
        let mut s = db.prepare(
            "SELECT rowid, snippet(pages,0,'','','…',18) FROM pages
             WHERE pages MATCH ?1 ORDER BY rowid LIMIT ?2",
        )?;
        let rows = s
            .query_map(rusqlite::params![terms, limit.min(MAX_PAGES) as i64], |r| {
                let snippet: String = r.get(1)?;
                Ok(Row {
                    number: r.get::<_, i64>(0)? as usize,
                    snippet: snippet.chars().take(400).collect(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}

pub(crate) struct Request {
    bytes: crate::model::Media,
    pub result: OnceLock<Result<Arc<Pages>, String>>,
}

type Queue = mpsc::SyncSender<(egui::Context, Weak<Request>)>;
type Shared = HashMap<[u8; 32], Weak<Pages>>;

fn worker() -> Queue {
    let (tx, rx) = mpsc::sync_channel::<(egui::Context, Weak<Request>)>(12);
    std::thread::spawn(move || {
        let mut cache = Shared::new();
        for (ctx, ticket) in rx {
            let Some(bytes) = ticket.upgrade().map(|r| r.bytes.clone()) else {
                continue;
            };
            let bytes = match bytes.load() {
                Ok(bytes) => bytes,
                Err(error) => {
                    if let Some(req) = ticket.upgrade() {
                        let _ = req.result.set(Err(error.to_string()));
                    }
                    ctx.request_repaint();
                    continue;
                }
            };
            let key = Sha256::digest(&bytes).into();
            let pages = if let Some(pages) = cache.get(&key).and_then(Weak::upgrade) {
                Ok(pages)
            } else {
                let mut used = 0;
                cache.retain(|_, pages| {
                    pages.upgrade().is_some_and(|live| {
                        used += live.bytes;
                        true
                    })
                });
                Pages::extract(&bytes, || ticket.strong_count() == 0).and_then(|new| {
                    ensure!(
                        used + new.bytes <= CACHE_LIMIT,
                        "PDF search cache limit reached"
                    );
                    let pages = Arc::new(new);
                    cache.insert(key, Arc::downgrade(&pages));
                    Ok(pages)
                })
            };
            if let Some(req) = ticket.upgrade() {
                let _ = req.result.set(pages.map_err(|e| format!("{e:#}")));
            }
            ctx.request_repaint();
        }
    });
    tx
}

#[derive(Clone)]
struct Pool {
    queue: Queue,
    requests: HashMap<usize, Weak<Request>>,
}

/// Return None only for queue backpressure, in which case the worker will
/// request a repaint when more capacity is available.
pub(crate) fn request(ctx: &egui::Context, bytes: &crate::model::Media) -> Option<Arc<Request>> {
    let result = ctx.data_mut(|d| {
        let pool = d.get_temp_mut_or_insert_with(Id::unique("pdf-text-worker"), || Pool {
            queue: worker(),
            requests: Default::default(),
        });
        // A live media handle prevents this address being reused by another file.
        let key = bytes.identity();
        if let Some(req) = pool.requests.get(&key).and_then(Weak::upgrade) {
            return Some(req);
        }
        if pool.requests.len() > 128 {
            pool.requests.retain(|_, r| r.strong_count() != 0);
        }
        let req = Arc::new(Request {
            bytes: bytes.clone(),
            result: OnceLock::new(),
        });
        match pool.queue.try_send((ctx.clone(), Arc::downgrade(&req))) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => return None,
            Err(mpsc::TrySendError::Disconnected(_)) => {
                let _ = req.result.set(Err("PDF text worker stopped".to_owned()));
            }
        }
        pool.requests.insert(key, Arc::downgrade(&req));
        Some(req)
    });
    if result.is_none() {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_prefixes_are_scoped_to_the_original_pdf_page() -> Result<()> {
        let pages = Pages::build("apples\npie\x0c\x0cCrème  brûlée\nnotes\x0c", || false)?;
        assert_eq!(pages.page(2), Some(""));
        assert_eq!(pages.page(3), Some("Crème brûlée notes"));
        assert_eq!(pages.page(4), None);
        assert_eq!(
            pages.nonempty().collect::<Vec<_>>(),
            [(1, "apples pie"), (3, "Crème brûlée notes")]
        );
        assert_eq!(pages.find("crem bru", 5)?[0].number, 3);
        assert!(pages.find("pie crem", 5)?.is_empty());
        assert!(pages.find("NOT", 0)?.is_empty());
        assert!(Pages::build("\x0c\x0c", || false).is_err());
        Ok(())
    }
}
