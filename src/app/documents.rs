//! A worker runs the platform picker and performs document I/O.
use super::*;
#[cfg(not(target_os = "android"))]
use crate::file_chooser::{FileFilter, WindowIdentifier};
#[cfg(target_os = "linux")]
use crate::pdf_output;
use crate::{csv_io, file_chooser, markdown_io};
use anyhow::ensure;
#[cfg(target_os = "linux")]
use ashpd::desktop::print::{PreparePrintOptions, PrintOptions, PrintProxy};
#[cfg(target_os = "linux")]
use std::io::Seek;
use std::{io::Read, sync::mpsc};

#[cfg(any(test, windows, target_os = "android"))]
mod text;
#[cfg(windows)]
mod win_print;

#[derive(Clone, Copy)]
pub(super) enum Job {
    ImportMarkdown,
    ImportCsv,
    Markdown(Id),
    Pdf(Printable),
    Print(Printable),
    Csv(Id, Option<Id>),
    #[cfg(target_os = "android")]
    Backup,
}

#[derive(Clone, Copy)]
pub(super) enum Printable {
    Page(Id),
    View(Id, Id),
}

/// A temporary print body for both the text and PDF renderers. Only the
/// selected blocks are in scope for outlines, footnotes and layout panels.
/// Nested page embeds stay links, including cycles back to the printed page.
pub(crate) fn print_selection(source: &crate::model::Page, ids: &[Id]) -> crate::model::Page {
    use crate::model::{Block, Page, RichText};

    let mut body = Page::new("");
    body.id = source.id;
    body.blocks = source
        .selected_blocks(ids)
        .into_iter()
        .map(|block| match block.kind {
            BlockKind::PageEmbed { page } => Block::of(BlockKind::PageLink { page }),
            BlockKind::Widget(kind)
                if block
                    .widget
                    .as_ref()
                    .is_some_and(|w| !w.panels().is_empty()) =>
            {
                let mut label = Block::of(BlockKind::Paragraph);
                label.text = RichText::from_plain(kind.label());
                label
            }
            _ => block.clone(),
        })
        .collect();
    if body.blocks.is_empty() {
        let mut missing = Block::of(BlockKind::Paragraph);
        missing.text = RichText::from_plain("Selected blocks unavailable");
        body.blocks.push(missing);
    }
    body
}

#[cfg(target_os = "linux")]
impl Printable {
    fn render(self, w: &Workspace) -> Result<Vec<u8>> {
        match self {
            Self::Page(id) => pdf_output::render(w, id),
            Self::View(db, view) => pdf_output::render_view(w, db, view),
        }
    }
}

#[cfg(target_os = "android")]
impl Printable {
    fn publish(self, workspace: &Workspace, name: &str, print: bool) -> Outcome {
        use std::{io::Seek, os::fd::AsRawFd};
        let (title, body) = self.text(workspace)?;
        let staging = file_chooser::staging()?;
        let mut input = tempfile::tempfile_in(staging.path())?;
        input.write_all(body.as_bytes())?;
        input.rewind()?;
        drop(body);
        let path = staging.path().join("document.pdf");
        let output = fs::File::create_new(&path)?;
        let request = serde_json::json!({
            "action": if print { "print" } else { "export" },
            "title": title,
            "name": name,
            "input": input.as_raw_fd(),
            "output": output.as_raw_fd(),
        });
        crate::android::call("pdf", &request.to_string())?;
        if print {
            // Android owns the confirmation and status of the queued job.
            return Ok(None);
        }
        ensure!(output.metadata()?.len() > 0, "No PDF was produced");
        Ok(file_chooser::export(&path, name, "application/pdf")?.map(Output::Saved))
    }
}

enum Output {
    Imported(Box<Workspace>),
    Saved(PathBuf),
    #[cfg(not(target_os = "android"))]
    Printed,
}

type Outcome = Result<Option<Output>>;

pub(super) struct Documents {
    job: Job,
    working: Option<mpsc::Receiver<Outcome>>,
}

impl Documents {
    pub(super) fn title(&self) -> &'static str {
        self.job.title()
    }
}

impl Job {
    fn title(self) -> &'static str {
        match self {
            Self::ImportMarkdown => "Import Markdown",
            Self::ImportCsv => "Import CSV",
            Self::Markdown(_) => "Export Markdown",
            Self::Pdf(_) => "Export PDF",
            Self::Print(Printable::Page(_)) => "Print page",
            Self::Print(Printable::View(..)) => "Print view",
            Self::Csv(_, Some(_)) => "Export view as CSV",
            Self::Csv(_, None) => "Export database as CSV",
            #[cfg(target_os = "android")]
            Self::Backup => "Back up workspace",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::ImportMarkdown | Self::Markdown(_) => "md",
            Self::ImportCsv | Self::Csv(..) => "csv",
            Self::Print(_) | Self::Pdf(_) => "pdf",
            #[cfg(target_os = "android")]
            Self::Backup => "sqlite3",
        }
    }

    #[cfg(not(target_os = "android"))]
    fn filters(self) -> Vec<FileFilter> {
        let filter = match self.extension() {
            "csv" => FileFilter::new("CSV").glob("*.csv").glob("*.CSV"),
            "pdf" => FileFilter::new("PDF").glob("*.pdf"),
            _ => FileFilter::new("Markdown")
                .glob("*.md")
                .glob("*.markdown")
                .glob("*.MD"),
        };
        vec![filter, FileFilter::new("All files").glob("*")]
    }

    fn filename(self, w: &Workspace) -> String {
        let title = match self {
            Self::Markdown(page)
            | Self::Pdf(Printable::Page(page))
            | Self::Print(Printable::Page(page)) => w.item_name(page).to_owned(),
            Self::Pdf(Printable::View(db, view)) | Self::Print(Printable::View(db, view)) => {
                return Self::Csv(db, Some(view))
                    .filename(w)
                    .trim_end_matches(".csv")
                    .to_owned()
                    + ".pdf";
            }
            Self::Csv(db, view) => {
                let name = w.item_name(db);
                if let Some(view) = view.and_then(|v| {
                    w.collections
                        .get(&db)?
                        .views
                        .iter()
                        .find(|item| item.id == v)
                }) {
                    format!(
                        "{name} - {}",
                        if view.name.is_empty() {
                            view.layout.label()
                        } else {
                            &view.name
                        }
                    )
                } else {
                    name.to_owned()
                }
            }
            _ => String::new(),
        };
        let stem: String = title
            .chars()
            .map(|ch| {
                if ch.is_control() || "/\\:*?\"<>|".contains(ch) {
                    '_'
                } else {
                    ch
                }
            })
            .take(56)
            .collect();
        let stem = stem.trim_matches(|c: char| c.is_whitespace() || c == '.');
        format!(
            "{}.{}",
            if stem.is_empty() { "Untitled" } else { stem },
            self.extension()
        )
    }

    #[cfg(target_os = "android")]
    fn run(
        self,
        w: Workspace,
        active: &Path,
        credentials: Option<crate::security::Credentials>,
    ) -> Outcome {
        if matches!(self, Self::ImportCsv | Self::ImportMarkdown) {
            // Some providers identify plain-text Markdown and CSV as binary files.
            let limit = self.import_limit()? * 1024 * 1024;
            let Some(files) = file_chooser::open(&[], false, limit, limit)? else {
                return Ok(None);
            };
            return Ok(Some(Output::Imported(Box::new(import(
                self,
                &files.paths[0],
            )?))));
        }
        if matches!(self, Self::Backup) {
            let staging = file_chooser::staging()?;
            let path = staging.path().join("backup.sqlite3");
            // Include committed WAL pages and remove this device's pairing material.
            Store::restore_with_key(active, &path, credentials)?;
            let name = format!(
                "parchment-backup-{}.sqlite3",
                chrono::Utc::now().timestamp()
            );
            return Ok(
                file_chooser::export(&path, &name, "application/octet-stream")?.map(Output::Saved),
            );
        }
        let (mime, bytes) = match self {
            Self::Markdown(id) => ("text/markdown", markdown_io::export(&w, id)?.into_bytes()),
            Self::Csv(id, view) => ("text/csv", csv_io::export(&w, id, view)?),
            Self::Print(target) | Self::Pdf(target) => {
                return target.publish(&w, &self.filename(&w), matches!(self, Self::Print(_)));
            }
            _ => unreachable!(),
        };
        Ok(file_chooser::save(&self.filename(&w), mime, &bytes)?.map(Output::Saved))
    }

    fn import_limit(self) -> Result<u64> {
        match self {
            Self::ImportCsv => Ok(16),
            Self::ImportMarkdown => Ok(32),
            _ => bail!("Choose an import format"),
        }
    }

    #[cfg(not(target_os = "android"))]
    async fn run(self, w: Workspace, parent: Option<WindowIdentifier>, active: &Path) -> Outcome {
        if matches!(self, Self::ImportMarkdown | Self::ImportCsv) {
            let Some(path) = file_chooser::open(parent, self.title(), None, self.filters()).await?
            else {
                return Ok(None);
            };
            let imported = import(self, &path)
                .with_context(|| format!("Could not import {}", path.display()))?;
            return Ok(Some(Output::Imported(Box::new(imported))));
        }
        if let Self::Print(id) = self {
            #[cfg(windows)]
            return win_print::print(parent, id.text(&w)?);
            #[cfg(target_os = "linux")]
            let data = id.render(&w)?;
            #[cfg(target_os = "linux")]
            return match print(parent, &data, self.title()).await {
                Ok(()) => Ok(Some(Output::Printed)),
                Err(ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) => Ok(None),
                Err(e) => Err(e).context("Could not print through the desktop print portal"),
            };
        }
        let dir = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map_or_else(env::temp_dir, PathBuf::from);
        let suggested = dir.join(self.filename(&w));
        let Some(path) =
            file_chooser::save(parent, self.title(), &suggested, self.filters()).await?
        else {
            return Ok(None);
        };
        let bytes = match self {
            Self::Markdown(id) => markdown_io::export(&w, id)?.into_bytes(),
            #[cfg(target_os = "linux")]
            Self::Pdf(id) => id.render(&w)?,
            #[cfg(windows)]
            Self::Pdf(id) => win_print::pdf(id.text(&w)?)?,
            Self::Csv(id, view) => csv_io::export(&w, id, view)?,
            _ => unreachable!(),
        };
        let saved = export_file(path, active, self.extension(), &bytes)?;
        Ok(Some(Output::Saved(saved)))
    }
}

fn import(job: Job, path: &Path) -> Result<Workspace> {
    let max = job.import_limit()?;
    let limit = max * 1024 * 1024;
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= limit,
        "Choose a regular file up to {max} MiB."
    );
    let mut text = String::new();
    file.take(limit + 1)
        .read_to_string(&mut text)
        .context("Select a UTF-8 text file")?;
    ensure!(text.len() as u64 <= limit, "File exceeds {max} MiB.");
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Imported");
    let text = text.trim_start_matches('\u{feff}');
    if matches!(job, Job::ImportCsv) {
        csv_io::import(text, name)
    } else {
        let mut w = Workspace::default();
        let page = markdown_io::import(text, name)?;
        w.pages.insert(page.id, page);
        Ok(w)
    }
}

#[cfg(any(test, not(target_os = "android")))]
fn export_file(mut path: PathBuf, active: &Path, ext: &str, bytes: &[u8]) -> Result<PathBuf> {
    let appended = path.extension().is_none();
    if appended {
        path.set_extension(ext);
    }
    let suffix = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    ensure!(
        suffix.eq_ignore_ascii_case(ext)
            || (ext == "md" && suffix.eq_ignore_ascii_case("markdown")),
        "Choose a .{ext} filename."
    );
    ensure!(
        path != active && !(path.exists() && path.canonicalize()? == active.canonicalize()?),
        "Choose a different file from the open workspace."
    );
    let folder = path.parent().context("No export directory")?;
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    if appended {
        // The dialog didn't confirm replacement of this suffixed path.
        temp.persist_noclobber(&path).with_context(|| {
            format!(
                "Could not create {}. Choose the full filename to replace it.",
                path.display()
            )
        })?;
    } else {
        temp.persist(&path)
            .with_context(|| format!("Could not save {}", path.display()))?;
    }
    Ok(path)
}

#[cfg(target_os = "linux")]
async fn print(parent: Option<WindowIdentifier>, data: &[u8], title: &str) -> ashpd::Result<()> {
    let mut document = tempfile::tempfile()?;
    document.write_all(data)?;
    document.rewind()?;
    let proxy = PrintProxy::new().await?;
    let prepared = proxy
        .prepare_print(
            parent.as_ref(),
            title,
            Default::default(),
            Default::default(),
            PreparePrintOptions::default().set_modal(true),
        )
        .await?
        .response()?;
    proxy
        .print(
            parent.as_ref(),
            title,
            &document,
            PrintOptions::default()
                .set_modal(true)
                .set_token(prepared.token),
        )
        .await?
        .response()
}

impl Notebook {
    pub(super) fn request_document(&mut self, job: Job) {
        if self.documents.is_some() {
            self.status = Some(Notice::error(
                "File dialog already open",
                "Finish the current import, export or print job first.",
            ));
            return;
        }
        self.documents = Some(Documents { job, working: None });
    }

    pub(super) fn start_document(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(doc) = self.documents.as_mut().filter(|doc| doc.working.is_none()) else {
            return;
        };
        let job = doc.job;
        let (tx, rx) = mpsc::channel();
        doc.working = Some(rx);
        let snapshot = match job {
            Job::ImportCsv | Job::ImportMarkdown => Workspace::default(),
            #[cfg(target_os = "android")]
            Job::Backup => Workspace::default(),
            _ => self.workspace.clone(),
        };
        let active = self.store.path().to_owned();
        #[cfg(target_os = "android")]
        let credentials = {
            let _ = frame;
            self.store
                .credentials()
                .filter(|_| matches!(job, Job::Backup))
                .map(|(key, id)| (key.clone(), id))
        };
        #[cfg(not(target_os = "android"))]
        let resolve_parent = crate::file_chooser::parent(frame);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            #[cfg(target_os = "android")]
            let result = job.run(snapshot, &active, credentials);
            #[cfg(not(target_os = "android"))]
            let result =
                futures_lite::future::block_on(job.run(snapshot, resolve_parent(), &active));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub(super) fn poll_document(&mut self) -> Option<Workspace> {
        let doc = self.documents.as_ref()?;
        let job = doc.job;
        let title = job.title();
        let result = match doc.working.as_ref()?.try_recv() {
            Ok(out) => out,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("The file worker stopped"))
            }
        };
        self.documents = None;
        self.status = match result {
            Ok(Some(Output::Imported(w))) => return Some(*w),
            #[cfg(target_os = "android")]
            Ok(Some(Output::Saved(path))) if matches!(job, Job::Backup) => {
                Some(Notice::success("Backup saved", path.display().to_string()))
            }
            Ok(Some(Output::Saved(path))) => Some(Notice::success(
                "Export complete",
                path.display().to_string(),
            )),
            #[cfg(not(target_os = "android"))]
            Ok(Some(Output::Printed)) => Some(Notice::success("Sent to the print service", "")),
            Ok(None) => return None,
            Err(e) => Some(Notice::error(format!("{title} failed"), format!("{e:#}"))),
        };
        None
    }

    pub(super) fn insert_import(&mut self, imported: Workspace) -> Result<()> {
        let route = if let Some(&id) = imported.collections.keys().next() {
            Route::Collection(id)
        } else {
            Route::Page(*imported.pages.keys().next().context("No pages found")?)
        };
        ensure!(
            imported
                .pages
                .keys()
                .chain(imported.collections.keys())
                .all(|id| !self.workspace.pages.contains_key(id)
                    && !self.workspace.collections.contains_key(id)),
            "An imported item already exists."
        );
        let mut next = self.workspace.clone();
        next.pages.extend(imported.pages);
        next.collections.extend(imported.collections);
        next.validate()?;
        self.workspace = next;
        self.navigate(route);
        self.last_typing = None;
        Ok(())
    }
}

impl Notebook {
    pub(super) fn import_actions(&mut self, ui: &mut Ui) {
        for (action, job) in [
            (Action::ImportMarkdown, Job::ImportMarkdown),
            (Action::ImportCsv, Job::ImportCsv),
        ] {
            if menu::enabled_action(ui, self.documents.is_none(), action.icon(), action.label())
                .clicked()
            {
                self.request_document(job);
                ui.close();
            }
        }
    }

    pub(super) fn page_files(&mut self, ui: &mut Ui, id: Id) {
        menu::submenu(ui, Icon::Glyph("file-output"), "Export", |ui| {
            for (action, job) in [
                (Action::ExportMarkdown, Job::Markdown(id)),
                (Action::ExportPdf, Job::Pdf(Printable::Page(id))),
            ] {
                let label =
                    if cfg!(any(windows, target_os = "android")) && action == Action::ExportPdf {
                        "Export PDF (text only)…"
                    } else {
                        action.label()
                    };
                if menu::enabled_action(ui, self.documents.is_none(), action.icon(), label)
                    .clicked()
                {
                    self.request_document(job);
                    ui.close();
                }
            }
        });
        let label = if cfg!(any(windows, target_os = "android")) {
            "Print (text only)…"
        } else {
            "Print…"
        };
        if menu::enabled_action(ui, self.documents.is_none(), Action::Print.icon(), label)
            .on_hover_text(shortcuts::hint(ui.ctx(), Action::Print, "Print page"))
            .clicked()
        {
            self.request_document(Job::Print(Printable::Page(id)));
            ui.close();
        }
    }

    fn active_view(&self, db: Id) -> Option<Id> {
        let collection = self.workspace.collections.get(&db)?;
        let selected = self.tabs.current().databases.selected_view(db);
        collection
            .views
            .iter()
            .find(|v| Some(v.id) == selected)
            .or_else(|| collection.views.first())
            .map(|v| v.id)
    }

    pub(super) fn request_csv(&mut self, db: Id, only_view: bool) {
        let view = if only_view {
            let Some(view) = self.active_view(db) else {
                return;
            };
            Some(view)
        } else {
            None
        };
        self.request_document(Job::Csv(db, view));
    }

    pub(super) fn view_document(&mut self, db: Id, print: bool) {
        if let Some(view) = self.active_view(db) {
            let target = Printable::View(db, view);
            self.request_document(if print {
                Job::Print(target)
            } else {
                Job::Pdf(target)
            });
        }
    }

    pub(super) fn database_files(&mut self, ui: &mut Ui, db: Id) {
        menu::submenu(ui, Icon::Glyph("file-output"), "Export", |ui| {
            for (label, icon, view) in [
                ("Current view as CSV…", Icon::Glyph("sheet"), true),
                ("Entire database as CSV…", Icon::Table, false),
            ] {
                if menu::enabled_action(ui, self.documents.is_none(), icon, label)
                    .on_hover_text(if view {
                        "Use this saved view’s visible columns, filters and sorts."
                    } else {
                        "All records and non-archived fields, including hidden columns."
                    })
                    .clicked()
                {
                    self.request_csv(db, view);
                    ui.close();
                }
            }
            ui.separator();
            if menu::enabled_action(
                ui,
                self.documents.is_none(),
                Icon::FileText,
                if cfg!(any(windows, target_os = "android")) {
                    "Current view as PDF (text only)…"
                } else {
                    "Current view as PDF…"
                },
            )
            .clicked()
            {
                self.view_document(db, false);
                ui.close();
            }
        });
        if menu::enabled_action(
            ui,
            self.documents.is_none(),
            Action::Print.icon(),
            if cfg!(any(windows, target_os = "android")) {
                "Print current view (text only)…"
            } else {
                "Print current view…"
            },
        )
        .clicked()
        {
            self.view_document(db, true);
            ui.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completed(app: &mut Notebook, job: Job, output: Outcome) {
        let (tx, rx) = mpsc::channel();
        tx.send(output).unwrap();
        app.documents = Some(Documents {
            job,
            working: Some(rx),
        });
    }

    fn frame(app: &mut Notebook, ctx: &egui::Context, events: Vec<egui::Event>) {
        let mut frame = eframe::Frame::_new_kittest();
        ctx.run_ui(
            egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1040., 680.),
                )),
                ..Default::default()
            },
            |ui| app.ui(ui, &mut frame),
        )
        .drop_without_applying_deltas();
    }

    #[test]
    fn importing_a_csv_from_a_worker_is_one_undo_and_preserves_existing_notes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("notes.sqlite3"), None, false)?;
        let path = dir.path().join("Holidays.csv");
        fs::write(&path, "Name,Days\r\nLisbon,4\r\nNaples,6\r\n")?;
        let before = app.workspace.clone();
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        frame(&mut app, &ctx, vec![]);
        completed(
            &mut app,
            Job::ImportCsv,
            Ok(Some(Output::Imported(Box::new(import(
                Job::ImportCsv,
                &path,
            )?)))),
        );
        frame(&mut app, &ctx, vec![]);
        let db = app.route().collection().unwrap();
        assert_eq!(app.workspace.collections[&db].name, "Holidays");
        assert_eq!(app.workspace.pages.len(), before.pages.len() + 2);
        assert_eq!(app.undo.len(), 1);
        assert_eq!(Store::open(app.store.path())?.1, app.workspace);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: Key::Z,
                pressed: true,
                repeat: false,
                physical_key: None,
                modifiers: Modifiers::COMMAND,
            }],
        );
        assert_eq!(app.workspace, before);
        Ok(())
    }

    #[test]
    fn markdown_io_is_utf8_atomic_and_cannot_replace_the_open_workspace() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notes.sqlite3");
        let mut app = Notebook::open(&path, None, false)?;
        let source = dir.path().join("page.md");
        fs::write(&source, "# День\n\nA **bold** word.")?;
        app.insert_import(import(Job::ImportMarkdown, &source)?)?;
        let Route::Page(id) = app.route() else {
            panic!()
        };
        let doc = &app.workspace.pages[&id];
        assert_eq!(doc.title, "День");
        assert!(doc.blocks[0].text.runs[1].marks.bold);
        let bytes = markdown_io::export(&app.workspace, id)?.into_bytes();
        let target = dir.path().join("export");
        let saved = export_file(target.clone(), &path, "md", &bytes)?;
        assert_eq!(saved.extension().unwrap(), "md");
        assert!(export_file(target, &path, "md", b"unconfirmed overwrite").is_err());
        assert!(export_file(saved.clone(), &saved, "md", b"unsafe").is_err());
        assert_eq!(fs::read(saved)?, bytes);
        assert!(export_file(path.clone(), &path, "md", &bytes).is_err());
        let mut conflicting = Workspace::default();
        conflicting.pages.insert(id, doc.clone());
        let before = app.workspace.clone();
        assert!(app.insert_import(conflicting).is_err());
        assert_eq!(before, app.workspace);
        Ok(())
    }

    #[test]
    fn file_actions_use_the_intended_page_and_view_and_cancel_without_edits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("notes.db"), None, false)?;
        let page = app.recent_page.unwrap();
        app.workspace.pages.get_mut(&page).unwrap().title = "../a:b/../notes".into();
        assert!(
            !Job::Pdf(Printable::Page(page))
                .filename(&app.workspace)
                .contains('/')
        );
        let db = Collection::new("Tasks");
        let id = db.id;
        let selected = db.views.last().unwrap().id;
        app.workspace.collections.insert(id, db);
        app.tabs.current_mut().databases.select_view(id, selected);
        app.request_csv(id, true);
        let Some(Documents {
            job: Job::Csv(owner, Some(view)),
            ..
        }) = app.documents.take()
        else {
            panic!()
        };
        assert_eq!((owner, view), (id, selected));
        let before = app.workspace.clone();
        completed(&mut app, Job::ImportMarkdown, Ok(None));
        assert!(app.poll_document().is_none() && app.documents.is_none());
        assert_eq!(before, app.workspace);
        Ok(())
    }
}
