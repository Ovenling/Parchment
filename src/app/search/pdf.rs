//! PDF text is read only from the visible workspace. Multiple blocks may
//! share a file, but each search result must point to its own location.
use crate::{
    database::{PropertyKind, Value},
    model::{Attachment, BlockKind, Id, Workspace},
    storage::SEARCH_LIMIT,
    widgets::{
        Kind,
        pdf::{self, text},
    },
};
use eframe::egui;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    sync::{Arc, Weak},
};

pub(in crate::app) struct Hit {
    pub page: Id,
    pub block: Id,
    pub property: Option<Id>,
    pub number: usize,
    pub preview: String,
}

struct Source {
    page: Id,
    block: Id,
    property: Option<Id>,
    embedded: bool,
    file: Weak<Attachment>,
    request: Option<Arc<text::Request>>,
}

fn sources(w: &Workspace) -> Vec<Source> {
    let hidden = w.hidden_pages();
    let mut found = Vec::new();
    for p in w.pages.values().filter(|p| !hidden.contains(&p.id)) {
        p.visit_blocks(&mut |b| {
            let embedded = b.kind == BlockKind::Widget(Kind::Pdf);
            if let Some(file) = &b.attachment
                && (embedded
                    || (matches!(
                        b.kind,
                        BlockKind::File | BlockKind::Widget(Kind::PdfExcerpt)
                    ) && pdf::is_pdf(file)))
            {
                found.push(Source {
                    page: p.id,
                    block: b.id,
                    property: None,
                    embedded,
                    file: Arc::downgrade(file),
                    request: None,
                });
            }
        });
    }
    for db in w.collections.values().filter(|db| !w.is_hidden(db.id)) {
        let files = db
            .properties
            .iter()
            .filter(|p| p.kind == PropertyKind::Files && !p.archived);
        for field in files {
            for (&page, cells) in &db.records {
                if hidden.contains(&page) || !w.pages.contains_key(&page) {
                    continue;
                }
                let Some(Value::Files(list)) = cells.get(&field.id) else {
                    continue;
                };
                for (position, file) in list.iter().enumerate().filter(|(_, f)| pdf::is_pdf(f)) {
                    // Property attachments have no block ID. Use the same
                    // location tuple as record_files, stable across searches.
                    let digest = Sha256::new()
                        .chain_update(page.as_bytes())
                        .chain_update(field.id.as_bytes())
                        .chain_update((position as u64).to_le_bytes())
                        .finalize();
                    let block = Id::from_bytes(digest[..16].try_into().unwrap());
                    found.push(Source {
                        page,
                        block,
                        property: Some(field.id),
                        embedded: false,
                        file: Arc::downgrade(file),
                        request: None,
                    });
                }
            }
        }
    }
    found
}

impl Source {
    fn pages(&self) -> Option<&text::Pages> {
        self.request.as_ref()?.result.get()?.as_deref().ok()
    }
}

#[derive(Default)]
pub(in crate::app) struct Index {
    scanned: bool,
    sources: Vec<Source>,
    active: Vec<usize>,
    pending: usize,
    pending_pages: BTreeSet<Id>,
    errors: Vec<String>,
    viewer: Option<pdf::Preview>,
}

impl Index {
    pub(in crate::app) fn open_file(&mut self, file: Arc<Attachment>, number: usize) {
        self.viewer = Some(pdf::Preview::new(file, number, ""));
    }

    pub(in crate::app) fn invalidate(&mut self) {
        self.scanned = false;
        self.active.clear();
        self.pending = 0;
        self.pending_pages.clear();
        self.errors.clear();
    }

    pub(super) fn prepare(&mut self, w: &Workspace) {
        if !self.scanned {
            self.sources = sources(w);
            self.scanned = true;
        }
    }

    pub(super) fn select(
        &mut self,
        ctx: &egui::Context,
        w: &Workspace,
        allowed: impl Fn(Id, Option<Id>) -> bool,
    ) {
        // Hold existing tickets through the rescan, so changing a title or
        // tab does not re-extract unchanged documents.
        let _previous = (!self.scanned).then(|| std::mem::replace(&mut self.sources, sources(w)));
        self.scanned = true;
        self.active.clear();
        for (i, source) in self.sources.iter_mut().enumerate() {
            if allowed(source.page, source.property) {
                self.active.push(i);
            } else {
                // A scoped search shouldn't compete with unrelated documents
                // for worker slots or the in-memory PDF text budget.
                source.request = None;
            }
        }
        self.pending = self.active.len();
        self.errors.clear();
        self.refresh(ctx);
    }

    pub(super) fn refresh(&mut self, ctx: &egui::Context) -> bool {
        if !self.scanned {
            return true; // Rebuild the set with the current query first.
        }
        self.pending_pages.clear();
        if self.pending == 0 {
            return false;
        }
        let old = self.pending;
        self.pending = 0;
        self.errors.clear();
        let mut capacity = true;
        for &i in &self.active {
            let item = &mut self.sources[i];
            if item.request.is_none() && capacity {
                let Some(file) = item.file.upgrade() else {
                    continue;
                };
                item.request = text::request(ctx, &file.bytes);
                capacity = item.request.is_some();
            }
            match item.request.as_ref().and_then(|r| r.result.get()) {
                None => {
                    self.pending += 1;
                    self.pending_pages.insert(item.page);
                }
                Some(Err(message)) => self.errors.push(message.clone()),
                Some(Ok(_)) => {}
            }
        }
        self.pending != old
    }

    /// Keep negated matches conservative for this entire search pass, even
    /// if a worker finishes after its file was skipped by the visitor.
    pub(super) fn pending_on(&self, page: Id) -> bool {
        self.pending_pages.contains(&page)
    }

    fn indexed(&self) -> impl Iterator<Item = (&Source, &text::Pages, Arc<Attachment>)> {
        self.active.iter().filter_map(|&i| {
            let source = &self.sources[i];
            Some((source, source.pages()?, source.file.upgrade()?))
        })
    }

    /// Visit all searchable sheets, without the visible results limit. An
    /// attachment shared by several blocks or properties keeps each location.
    pub(super) fn visit_pages(&self, mut visit: impl FnMut(Id, Id, Option<Id>, usize, &str, &str)) {
        for (source, pages, file) in self.indexed() {
            for (number, body) in pages.nonempty() {
                visit(
                    source.page,
                    source.block,
                    source.property,
                    number,
                    &file.name,
                    body,
                );
            }
        }
    }

    pub(super) fn hits(&self, query: &str) -> Vec<Hit> {
        let mut hits = Vec::new();
        if query.trim().is_empty() {
            return hits;
        }
        for (source, pages, file) in self.indexed() {
            let Ok(rows) = pages.find(query, SEARCH_LIMIT - hits.len()) else {
                continue;
            };
            for row in rows {
                hits.push(Hit {
                    page: source.page,
                    block: source.block,
                    property: source.property,
                    number: row.number,
                    preview: format!("{} · p. {} · {}", file.name, row.number, row.snippet),
                });
            }
            if hits.len() == SEARCH_LIMIT {
                break;
            }
        }
        hits
    }

    pub(super) fn reading(&self) -> bool {
        self.pending != 0
    }

    pub(in crate::app) fn status(&self) -> Option<String> {
        if self.pending != 0 {
            Some(format!(
                "Reading PDFs · {} of {}",
                self.active.len() - self.pending,
                self.active.len()
            ))
        } else {
            self.errors.first().map(|error| {
                if self.errors.len() == 1 {
                    format!("PDF · {error}")
                } else {
                    format!("{} PDFs unavailable · {error}", self.errors.len())
                }
            })
        }
    }

    pub(in crate::app) fn excerpt(&self, block: Id, number: usize) -> Option<&str> {
        self.sources
            .iter()
            .find(|s| s.block == block)?
            .pages()?
            .page(number)
    }

    pub(in crate::app) fn reveal(
        &mut self,
        ctx: &egui::Context,
        block: Id,
        number: usize,
        query: &str,
    ) {
        let Some(item) = self.sources.iter().find(|s| s.block == block) else {
            return;
        };
        let Some(file) = item.file.upgrade() else {
            return;
        };
        if item.embedded {
            pdf::reveal(ctx, block, number, query);
        } else {
            self.viewer = Some(pdf::Preview::new(file, number, query));
        }
        ctx.request_repaint();
    }

    pub(in crate::app) fn show(&mut self, ctx: &egui::Context) {
        if let Some(viewer) = &mut self.viewer
            && !viewer.show(ctx)
        {
            self.viewer = None;
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn test_pages(lines: &[&str]) -> anyhow::Result<Arc<[u8]>> {
    use anyhow::Context as _;
    let pdf = cairo::PdfSurface::for_stream(300., 200., Vec::<u8>::new())?;
    {
        let cr = cairo::Context::new(&pdf)?;
        for line in lines {
            cr.move_to(10., 50.);
            cr.show_text(line)?;
            cr.show_page()?;
        }
    }
    let data = pdf.finish_output_stream().map_err(|e| e.error)?;
    Ok(Arc::from(
        *data.downcast::<Vec<u8>>().ok().context("Missing PDF")?,
    ))
}

#[cfg(all(test, windows))]
pub(super) fn test_pages(lines: &[&str]) -> anyhow::Result<Arc<[u8]>> {
    use lopdf::{Document, Object, Stream, dictionary};
    let mut pdf = Document::with_version("1.4");
    let pages = pdf.new_object_id();
    let font = pdf.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
    });
    let mut kids = Vec::<Object>::new();
    for line in lines {
        let content = format!("BT /F1 12 Tf 10 50 Td ({line}) Tj ET");
        let stream = pdf.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let page = pdf.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "Contents" => stream,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        });
        kids.push(page.into());
    }
    pdf.objects.insert(
        pages,
        dictionary! {
            "Type" => "Pages", "Count" => lines.len() as i64, "Kids" => kids,
            "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
        }
        .into(),
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    pdf.trailer.set("Root", root);
    let mut data = Vec::new();
    pdf.save_to(&mut data)?;
    Ok(data.into())
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use crate::{database::Collection, model::Block};
    use anyhow::Result;
    #[cfg(target_os = "linux")]
    use std::process::Command;
    use std::time::{Duration, Instant};

    fn document() -> Result<Arc<Attachment>> {
        Ok(Arc::new(Attachment {
            name: "Baking.PDF".into(),
            bytes: test_pages(&["First sheet", "Marzipan recipe", "Almond and marzipan"])?.into(),
        }))
    }

    fn complete(index: &mut Index, ctx: &egui::Context, w: &Workspace) {
        let until = Instant::now() + Duration::from_secs(10);
        index.select(ctx, w, |_, _| true);
        while index.pending != 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
            index.refresh(ctx);
        }
        assert_eq!(index.pending, 0);
    }

    #[test]
    fn text_extraction_is_shared_by_documents_but_each_location_can_be_revealed() -> Result<()> {
        #[cfg(target_os = "linux")]
        if Command::new("pdftotext").arg("-v").output().is_err() {
            return Ok(());
        }
        let mut w = Workspace::default();
        let p = w.add_page("Daily recipes", None);
        let file = document()?;
        let mut block = Block::of(BlockKind::Widget(Kind::Pdf));
        let viewer = block.id;
        block.attachment = Some(file.clone());
        let mut ordinary = Block::of(BlockKind::File);
        let ordinary_id = ordinary.id;
        // The second PDF is byte-identical but does not share the Arc.
        ordinary.attachment = Some(Arc::new(Attachment {
            name: "Copy".into(),
            bytes: file.bytes.load()?.as_ref().into(),
        }));
        w.pages.get_mut(&p).unwrap().blocks = vec![Block::in_layout(vec![block]), ordinary];
        let mut db = Collection::new("Books");
        let prop = db.add_property("Contents", PropertyKind::Files);
        let row = db.add_record(&mut w.pages, "Recipe book");
        db.records
            .get_mut(&row)
            .unwrap()
            .insert(prop, Value::Files(vec![file.clone()]));
        let db_id = db.id;
        w.collections.insert(db_id, db);
        let ctx = egui::Context::default();
        let mut index = Index::default();
        index.select(&ctx, &w, |_, prop| prop.is_some());
        assert_eq!(index.pending_on(row), index.reading());
        assert!(!index.pending_on(p));
        complete(&mut index, &ctx, &w);
        assert_eq!(index.status(), None);
        assert_eq!(index.sources.len(), 3);
        assert!(
            index
                .sources
                .iter()
                .all(|s| std::ptr::eq(s.pages().unwrap(), index.sources[0].pages().unwrap()))
        );
        let hits = index.hits("marzi");
        assert_eq!(hits.len(), 6);
        let mut visited = Vec::new();
        index.visit_pages(|owner, id, field, number, name, text| {
            if number == 2 {
                assert_eq!(text, "Marzipan recipe");
                visited.push((owner, id, field, name.to_owned()));
            }
        });
        let property = hits.iter().find(|h| h.property == Some(prop)).unwrap();
        assert_eq!(
            visited,
            [
                (p, viewer, None, "Baking.PDF".to_owned()),
                (p, ordinary_id, None, "Copy".to_owned()),
                (row, property.block, Some(prop), "Baking.PDF".to_owned()),
            ]
        );
        index.select(&ctx, &w, |_, prop| prop.is_some());
        assert_eq!(index.hits("marzi").len(), 2);
        let mut scoped = Vec::new();
        index.visit_pages(|owner, _, field, number, _, _| {
            assert_eq!((owner, field), (row, Some(prop)));
            scoped.push(number);
        });
        assert_eq!(scoped, [1, 2, 3]);
        assert!(
            index
                .sources
                .iter()
                .all(|s| s.request.is_some() == s.property.is_some())
        );
        complete(&mut index, &ctx, &w);
        let second = hits.iter().find(|h| h.block == viewer).unwrap();
        assert_eq!(second.page, p);
        assert_eq!(second.number, 2);
        assert!(second.preview.contains("Marzipan recipe"));
        assert_eq!(index.excerpt(second.block, 2), Some("Marzipan recipe"));
        index.reveal(&ctx, viewer, 2, "marzi");
        assert!(index.viewer.is_none());
        index.reveal(&ctx, ordinary_id, 2, "marzi");
        assert!(index.viewer.is_some());
        assert_eq!(property.page, row);
        index.reveal(&ctx, property.block, property.number, "marzi");
        assert!(index.viewer.is_some());
        w.pages.get_mut(&p).unwrap().trashed = true;
        index.invalidate();
        index.visit_pages(|_, _, _, _, _, _| panic!("Stale PDF after invalidation"));
        complete(&mut index, &ctx, &w);
        assert_eq!(index.hits("marzi").len(), 2);
        index.visit_pages(|owner, _, _, _, _, _| assert_eq!(owner, row));
        w.collections
            .get_mut(&db_id)
            .unwrap()
            .properties
            .iter_mut()
            .find(|f| f.id == prop)
            .unwrap()
            .archived = true;
        index.invalidate();
        complete(&mut index, &ctx, &w);
        assert!(index.hits("marzi").is_empty());
        index.visit_pages(|_, _, _, _, _, _| panic!("Hidden or archived PDF"));
        Ok(())
    }

    #[test]
    fn visiting_shared_pages_is_not_limited_by_the_visible_hit_count() -> Result<()> {
        #[cfg(target_os = "linux")]
        if Command::new("pdftotext").arg("-v").output().is_err() {
            return Ok(());
        }
        let mut w = Workspace::default();
        let owner = w.add_page("Library", None);
        let file = document()?;
        let count = SEARCH_LIMIT + 1;
        w.pages.get_mut(&owner).unwrap().blocks = (0..count)
            .map(|_| {
                let mut block = Block::of(BlockKind::File);
                block.attachment = Some(file.clone());
                block
            })
            .collect();
        let mut index = Index::default();
        complete(&mut index, &egui::Context::default(), &w);
        assert_eq!(index.hits("marzi").len(), SEARCH_LIMIT);
        let mut visited = 0;
        index.visit_pages(|_, _, _, _, _, _| visited += 1);
        assert_eq!(visited, count * 3);
        assert!(!index.pending_on(owner));
        Ok(())
    }

    #[test]
    fn malformed_pdf_is_reported_without_disrupting_search() {
        let mut w = Workspace::default();
        let p = w.add_page("Unreadable", None);
        let mut block = Block::of(BlockKind::File);
        block.attachment = Some(Arc::new(Attachment {
            name: "Invalid.pdf".into(),
            bytes: (&b"broken"[..]).into(),
        }));
        w.pages.get_mut(&p).unwrap().blocks.push(block);
        let mut index = Index::default();
        complete(&mut index, &egui::Context::default(), &w);
        assert!(index.status().is_some_and(|s| s.contains("PDF")));
        assert!(index.hits("a").is_empty());
        assert!(!index.pending_on(p));
        index.visit_pages(|_, _, _, _, _, _| panic!("Unreadable PDF"));
    }
}
