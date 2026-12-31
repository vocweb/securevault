mod codec;
mod disk;
pub mod installation;
mod policy;
mod recovery;
mod schedule;
pub(crate) use policy::properties;

use crate::editor::FileId;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub use codec::Encoding;
pub use disk::{Check, Disk, Error, Stage, Target, read_stable};
pub use recovery::{Draft, scan_drafts};
pub use schedule::Close;

pub enum Request<'a> {
    Save,
    Auto,
    Recreate,
    As(&'a Path),
    Confirmed(Target),
    Cancel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Newline {
    Lf,
    CrLf,
}

impl Newline {
    fn detect(text: &str) -> Self {
        match text.find('\n') {
            Some(i) if text[..i].ends_with('\r') => Self::CrLf,
            None if cfg!(windows) => Self::CrLf,
            _ => Self::Lf,
        }
    }

    fn encode(self, text: &str, encoding: Encoding) -> Result<Vec<u8>, Error> {
        let crlf = self == Self::CrLf;
        if text
            .match_indices('\n')
            .all(|(i, _)| text[..i].ends_with('\r') == crlf)
        {
            return encoding.encode(text);
        }
        let mut output = String::with_capacity(text.len());
        for part in text.split_inclusive('\n') {
            if let Some(line) = part.strip_suffix('\n') {
                output.push_str(line.strip_suffix('\r').unwrap_or(line));
                output.push_str(if crlf { "\r\n" } else { "\n" });
            } else {
                output.push_str(part);
            }
        }
        encoding.encode(&output)
    }
}

#[derive(Clone)]
struct PendingWrite {
    before: Target,
    bytes: Arc<Vec<u8>>,
    text: Arc<str>,
    source_revision: u64,
    newline: Newline,
}

struct Document {
    target: Option<Target>,
    disk: Disk,
    pending: Option<PendingWrite>,
    text: Arc<str>,
    saved: Arc<str>,
    encoding: Encoding,
    selected: Option<Encoding>,
    newline: Newline,
    saved_newline: Newline,
    revision: u64,
    last_edit: Option<u64>,
    next_snapshot: Option<u64>,
    draft: Option<Target>,
    snapshot_revision: Option<u64>,
    closed: bool,
    saving: bool,
    language: String,
    settings: Arc<Mutex<crate::settings::SettingsStore>>,
}

impl Document {
    fn new(
        target: Option<Target>,
        text: Arc<str>,
        encoding: Encoding,
        settings: Arc<Mutex<crate::settings::SettingsStore>>,
    ) -> Self {
        let newline = if cfg!(windows) && target.is_none() {
            Newline::CrLf
        } else {
            Newline::detect(&text)
        };
        Self {
            target,
            disk: Disk::Current,
            pending: None,
            snapshot_revision: None,
            saved: text.clone(),
            text,
            encoding,
            selected: None,
            newline,
            saved_newline: newline,
            revision: 0,
            last_edit: None,
            next_snapshot: None,
            draft: None,
            closed: false,
            saving: false,
            language: String::new(),
            settings,
        }
    }

    fn load(
        target: Target,
        selected: Option<Encoding>,
        settings: Arc<Mutex<crate::settings::SettingsStore>>,
    ) -> Result<Self, Error> {
        let bytes = target
            .bytes
            .as_ref()
            .ok_or(Error::Io(ErrorKind::NotFound))?;
        let (encoding, text) = Encoding::decode(bytes, selected)?;
        let mut doc = Self::new(Some(target), text.into(), encoding, settings);
        doc.selected = selected;
        Ok(doc)
    }

    fn status(&self) -> Disk {
        if self.pending.is_some() {
            Disk::Uncertain
        } else {
            self.disk
        }
    }

    fn dirty(&self) -> bool {
        self.status() != Disk::Current
            || self.newline != self.saved_newline
            || !Arc::ptr_eq(&self.text, &self.saved)
    }

    fn changed(&mut self, now: u64) {
        self.revision += 1;
        self.last_edit = Some(now);
        self.next_snapshot.get_or_insert(now.saturating_add(5));
    }

    fn clear_draft(&mut self) -> Result<(), Error> {
        if let Some(draft) = &self.draft {
            if Target::read(&draft.path)? == *draft {
                fs::remove_file(&draft.path)?;
            }
            self.draft = None;
            self.snapshot_revision = None;
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct Pane {
    state: Arc<Mutex<Document>>,
    draft_writer: Arc<Mutex<()>>,
    id: u128,
    origin: Instant,
}

impl Pane {
    fn doc(&self) -> std::sync::MutexGuard<'_, Document> {
        self.state.lock().unwrap()
    }
    pub fn resolve_settings(
        &self,
        user: Option<&Path>,
        root: Option<&Path>,
        path: &Path,
        language: &str,
    ) -> Result<crate::settings::Resolution, Error> {
        let settings = self.doc().settings.clone();
        settings
            .lock()
            .unwrap()
            .resolve(user, root, path, language, None)
    }

    pub fn set_settings_store(&self, settings: Arc<Mutex<crate::settings::SettingsStore>>) {
        self.doc().settings = settings;
    }

    pub fn edit(&self, text: &str) {
        self.edit_at(text, self.origin.elapsed().as_secs());
    }
    pub fn edit_at(&self, text: &str, now: u64) {
        let mut doc = self.doc();
        if !doc.closed && &*doc.text != text {
            doc.text = if &*doc.saved == text {
                doc.saved.clone()
            } else {
                text.into()
            };
            doc.changed(now);
        }
    }
    pub fn set_newline(&self, newline: Newline, now: u64) {
        let mut doc = self.doc();
        if !doc.closed && doc.newline != newline {
            doc.newline = newline;
            doc.changed(now);
        }
    }
    pub fn set_language(&self, language: String) {
        let mut doc = self.doc();
        if !doc.closed && doc.language != language {
            doc.language = language;
            if doc.dirty() {
                doc.snapshot_revision = None;
                doc.next_snapshot
                    .get_or_insert_with(|| self.origin.elapsed().as_secs().saturating_add(5));
            }
        }
    }
    pub fn text(&self) -> Arc<str> {
        self.doc().text.clone()
    }
    pub fn saved_text(&self) -> Arc<str> {
        self.doc().saved.clone()
    }
    pub fn revision(&self) -> u64 {
        self.doc().revision
    }
    pub fn id(&self) -> FileId {
        self.doc()
            .target
            .as_ref()
            .map(Target::id)
            .unwrap_or_default()
    }
    pub fn uncertain_path(&self) -> Option<PathBuf> {
        self.doc().pending.as_ref().map(|p| p.before.path.clone())
    }
    pub fn dirty(&self) -> bool {
        self.doc().dirty()
    }
    pub fn saving(&self) -> bool {
        self.doc().saving
    }
    pub fn disk(&self) -> Disk {
        self.doc().status()
    }
    pub fn encoding(&self) -> Encoding {
        self.doc().encoding
    }
    pub fn newline(&self) -> Newline {
        self.doc().newline
    }
    pub fn read_current_target(&self) -> Result<Target, Error> {
        let target = self.doc().target.clone().ok_or(Error::ChooseTarget)?;
        target.refresh()
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.doc().target.as_ref().map(|t| t.path.clone())
    }

    pub fn follow_move(&self, moved: &crate::workspace::files::PathMove) -> Result<(), Error> {
        let _writer = self.draft_writer.lock().unwrap();
        let mut doc = self.doc();
        if doc.closed || doc.saving || doc.pending.is_some() {
            return Err(Error::Cancelled);
        }
        let Some(target) = doc.target.as_mut() else {
            return Ok(());
        };
        let Some(path) = moved.rebase(&target.path) else {
            return Ok(());
        };
        let real = path.canonicalize()?;
        if FileId::from_path(&real)? != target.id {
            return Err(Error::Blocked(Disk::Conflict));
        }
        // 外部変更を保存済みとみなさないよう、移動前の内容を比較基準に残す。
        // Giữ mốc nội dung trước khi di chuyển để không coi sửa đổi bên ngoài là nội dung đã lưu.
        #[cfg(unix)]
        {
            target.parent_id = FileId::from_metadata(&real.parent().unwrap().metadata()?);
        }
        target.path = path;
        target.real = real;
        doc.snapshot_revision = None;
        if doc.dirty() {
            doc.next_snapshot = Some(0);
        }
        Ok(())
    }

    fn mark_disk(&self, doc: &mut Document, disk: Disk) {
        doc.disk = disk;
        doc.next_snapshot
            .get_or_insert_with(|| self.origin.elapsed().as_secs().saturating_add(5));
    }

    fn finish(&self, write: PendingWrite, result: Result<Target, Error>) -> Result<(), Error> {
        let _writer = self.draft_writer.lock().unwrap();
        let mut doc = self.doc();
        doc.saving = false;
        match result {
            Ok(target) => {
                doc.target = Some(target);
                doc.pending = None;
                doc.disk = Disk::Current;
                if doc.revision == write.source_revision {
                    doc.text = write.text.clone();
                    doc.newline = write.newline;
                }
                doc.saved = if Arc::ptr_eq(&doc.text, &write.text) || doc.text == write.text {
                    doc.text.clone()
                } else {
                    write.text
                };
                doc.saved_newline = write.newline;
                if doc.dirty() {
                    // 同じ編集版の下書きでも、保存先と比較用の元データが変わり得る。
                    // Dù bản sửa không đổi, đích và dữ liệu đối chiếu trong nháp có thể đã khác.
                    doc.snapshot_revision = None;
                    doc.next_snapshot = Some(0);
                } else {
                    doc.next_snapshot = None;
                    doc.clear_draft()?;
                }
                Ok(())
            }
            Err(error) => {
                match error {
                    Error::AfterReplace(_, _) => {
                        doc.pending = Some(write);
                        doc.next_snapshot.get_or_insert(0);
                    }
                    Error::Blocked(disk) => {
                        if doc
                            .pending
                            .as_ref()
                            .is_some_and(|p| p.before.path == write.before.path)
                        {
                            doc.pending = None;
                        }
                        if doc
                            .target
                            .as_ref()
                            .is_some_and(|t| t.path == write.before.path)
                        {
                            self.mark_disk(&mut doc, disk);
                        }
                    }
                    _ => (),
                }
                Err(error)
            }
        }
    }
}

#[must_use]
pub struct SaveJob {
    pane: Pane,
    target: Target,
    text: Arc<str>,
    encoding: Encoding,
    newline: Newline,
    source_revision: u64,
    original: Option<Arc<Vec<u8>>>,
}

impl SaveJob {
    pub fn run_for_editor(
        mut self,
        root: Option<&Path>,
        user: Option<&Path>,
    ) -> Result<Vec<crate::settings::Warning>, Error> {
        if self.original.is_some() {
            return self.run(|_| Ok(())).map(|()| Vec::new());
        }
        let document = self.pane.doc();
        let language = if document.language.is_empty() {
            crate::appearance::syntax_language(Some(&self.target.path))
        } else {
            &document.language
        };
        let result = document.settings.lock().unwrap().resolve(
            user,
            root,
            &self.target.path,
            language,
            None,
        );
        drop(document);
        let resolution = match result {
            Ok(resolution) => resolution,
            Err(error) => {
                self.pane.doc().saving = false;
                return Err(error);
            }
        };
        policy::apply(&resolution.editor, &mut self.text, &mut self.newline);
        self.run(|_| Ok(()))?;
        Ok(resolution.warnings)
    }

    pub fn run(self, checkpoint: impl FnMut(Stage) -> io::Result<()>) -> Result<(), Error> {
        let Self {
            pane,
            target,
            text,
            encoding,
            newline,
            source_revision,
            original,
        } = self;
        let bytes = if let Some(original) = original {
            original
        } else {
            match newline.encode(&text, encoding) {
                Ok(bytes) => Arc::new(bytes),
                Err(error) => {
                    pane.doc().saving = false;
                    return Err(error);
                }
            }
        };
        let write = PendingWrite {
            before: target.clone(),
            bytes: bytes.clone(),
            source_revision,
            text,
            newline,
        };
        pane.finish(write, target.publish(bytes, checkpoint))
    }
}

pub struct Workspace {
    documents: Vec<Pane>,
    autosave: bool,
    origin: Instant,
    settings: Arc<Mutex<crate::settings::SettingsStore>>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            documents: Vec::new(),
            autosave: false,
            origin: Instant::now(),
            settings: Arc::default(),
        }
    }
}

impl Workspace {
    fn attach(&mut self, doc: Document) -> Pane {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let id = (time << 64)
            | (u128::from(std::process::id()) << 32)
            | u128::from(NEXT.fetch_add(1, Ordering::Relaxed));
        self.attach_with_id(doc, id)
    }

    fn attach_with_id(&mut self, doc: Document, id: u128) -> Pane {
        let pane = Pane {
            state: Arc::new(Mutex::new(doc)),
            draft_writer: Arc::default(),
            id,
            origin: self.origin,
        };
        self.documents.push(pane.clone());
        pane
    }

    fn owner(&self, target: &Target) -> Option<&Pane> {
        let id = |path: &Path| FileId::from_path(path).unwrap_or_default();
        let candidate = id(&target.real);
        self.documents.iter().find(|pane| {
            pane.doc().target.as_ref().is_some_and(|open| {
                open.path == target.path
                    || id(&open.real).matches(Some(&open.real), &target.real, candidate)
            })
        })
    }

    pub fn new_text(&mut self) -> Pane {
        self.attach(Document::new(
            None,
            Arc::from(""),
            Encoding::Utf8,
            self.settings.clone(),
        ))
    }
    pub fn open(&mut self, path: &Path) -> Result<Pane, Error> {
        self.open_with(path, None)
    }
    pub fn open_with(&mut self, path: &Path, encoding: Option<Encoding>) -> Result<Pane, Error> {
        self.attach_target(Target::read(path)?, encoding)
    }

    pub fn attach_target(
        &mut self,
        target: Target,
        selected: Option<Encoding>,
    ) -> Result<Pane, Error> {
        if let Some(owner) = self.owner(&target) {
            return Ok(owner.clone());
        }
        Ok(self.attach(Document::load(target, selected, self.settings.clone())?))
    }

    pub fn detach(&mut self, pane: &Pane) -> Result<(), Error> {
        let Some(index) = self.documents.iter().position(|p| p.id == pane.id) else {
            return Err(Error::Cancelled);
        };
        let _writer = pane.draft_writer.lock().unwrap();
        let mut doc = pane.doc();
        if doc.dirty() {
            return Err(Error::Dirty);
        }
        doc.clear_draft()?;
        doc.closed = true;
        self.documents.remove(index);
        Ok(())
    }

    pub fn save(&mut self, pane: &Pane, request: Request<'_>) -> Result<(), Error> {
        self.save_with(pane, request, |_| Ok(()))
    }

    pub fn save_with(
        &mut self,
        pane: &Pane,
        request: Request<'_>,
        checkpoint: impl FnMut(Stage) -> io::Result<()>,
    ) -> Result<(), Error> {
        self.write(pane, request, checkpoint, None)
    }

    fn write(
        &mut self,
        pane: &Pane,
        request: Request<'_>,
        checkpoint: impl FnMut(Stage) -> io::Result<()>,
        due: Option<u64>,
    ) -> Result<(), Error> {
        if let Some(job) = self.prepare(pane, request, due)? {
            job.run(checkpoint)?;
        }
        Ok(())
    }

    pub fn prepare_save(&self, pane: &Pane, request: Request<'_>) -> Result<SaveJob, Error> {
        self.prepare(pane, request, None)?.ok_or(Error::Cancelled)
    }

    fn prepare(
        &self,
        pane: &Pane,
        request: Request<'_>,
        due: Option<u64>,
    ) -> Result<Option<SaveJob>, Error> {
        if !self.documents.iter().any(|p| p.id == pane.id) {
            return Err(Error::Cancelled);
        }
        let target = match request {
            Request::Cancel => return Err(Error::Cancelled),
            Request::Save | Request::Auto => {
                let doc = pane.doc();
                if doc.status() != Disk::Current {
                    return Err(Error::Blocked(doc.status()));
                }
                doc.target.clone().ok_or(Error::ChooseTarget)?
            }
            Request::Recreate => {
                let doc = pane.doc();
                if doc.status() != Disk::Deleted {
                    return Err(Error::Blocked(doc.status()));
                }
                let target = doc.target.clone().ok_or(Error::ChooseTarget)?.missing();
                drop(doc);
                if let Err(error) = target.check_absent() {
                    if error == Error::Blocked(Disk::Conflict) {
                        pane.mark_disk(&mut pane.doc(), Disk::Conflict);
                    }
                    return Err(error);
                }
                target
            }
            Request::As(path) => {
                let target = Target::read(path)?;
                if target.bytes.is_some() {
                    return Err(Error::ConfirmOverwrite);
                }
                target
            }
            Request::Confirmed(target) => {
                let mut doc = pane.doc();
                if !target.exists()
                    && doc.disk == Disk::Conflict
                    && doc.target.as_ref().is_some_and(|t| t.path == target.path)
                {
                    pane.mark_disk(&mut doc, Disk::Deleted);
                    return Err(Error::Blocked(Disk::Deleted));
                }
                target
            }
        };
        self.check_target(pane, &target)?;
        let (text, encoding, newline, source_revision, original) = {
            let mut doc = pane.doc();
            if due.is_some_and(|now| !doc.due(now)) {
                return Ok(None);
            }
            if doc.saving {
                return Err(Error::Dirty);
            }
            doc.saving = true;
            doc.last_edit = None;
            let original = if doc.encoding.requires_original_bytes() && !doc.dirty() {
                doc.target.as_ref().and_then(|t| t.bytes.clone())
            } else {
                None
            };
            (
                doc.text.clone(),
                doc.encoding,
                doc.newline,
                doc.revision,
                original,
            )
        };
        Ok(Some(SaveJob {
            pane: pane.clone(),
            target,
            text,
            encoding,
            newline,
            source_revision,
            original,
        }))
    }

    fn check_target(&self, pane: &Pane, target: &Target) -> Result<(), Error> {
        if self.documents.iter().any(|p| {
            p.doc().draft.as_ref().is_some_and(|draft| {
                draft.path == target.path
                    || draft.id.matches(Some(&draft.real), &target.real, target.id)
            })
        }) {
            return Err(Error::Occupied);
        }
        if self.owner(target).is_some_and(|other| other.id != pane.id) {
            return Err(Error::Occupied);
        }
        Ok(())
    }

    pub fn retry(&mut self, pane: &Pane) -> Result<(), Error> {
        if !self.documents.iter().any(|p| p.id == pane.id) {
            return Err(Error::Cancelled);
        }
        let write = pane.doc().pending.clone().ok_or(Error::Cancelled)?;
        let current = Target::read(&write.before.path)?;
        self.check_target(pane, &current)?;
        pane.doc().saving = true;
        // 再試行で現在の編集内容を保存すると、確認された版より新しい編集まで公開される。
        // Ghi nội dung hiện tại khi thử lại sẽ công bố cả phần sửa mới hơn bản đã xác nhận.
        let result = if !current.same_location(&write.before) {
            Err(Error::Blocked(Disk::Conflict))
        } else if current.bytes.as_ref() == Some(&write.bytes) {
            Ok(current)
        } else if current.bytes == write.before.bytes {
            current.publish(write.bytes.clone(), |_| Ok(()))
        } else if current.exists() {
            Err(Error::Blocked(Disk::Conflict))
        } else {
            Err(Error::Blocked(Disk::Deleted))
        };
        pane.finish(write, result)
    }

    pub fn on_event(&mut self, pane: &Pane, event: &notify::Event) -> Result<(), Error> {
        let doc = pane.doc();
        if doc.closed {
            return Err(Error::Cancelled);
        }
        let Some(old) = doc.target.clone() else {
            return Ok(());
        };
        if doc
            .pending
            .as_ref()
            .is_some_and(|p| p.before.path == old.path)
        {
            return Ok(());
        }
        drop(doc);
        if !event.need_rescan() && !event.paths.iter().any(|p| p == &old.path || p == &old.real) {
            return Ok(());
        }
        let current = old.refresh()?;
        self.reconcile(pane, current)
    }

    pub fn reconcile(&self, pane: &Pane, current: Target) -> Result<(), Error> {
        let mut doc = pane.doc();
        let old = doc.target.as_ref().ok_or(Error::ChooseTarget)?;
        if old.path != current.path || doc.saving || doc.pending.is_some() || doc.closed {
            return Err(Error::Cancelled);
        }
        if !current.exists() {
            pane.mark_disk(&mut doc, Disk::Deleted);
        } else if doc.disk == Disk::Deleted {
            pane.mark_disk(&mut doc, Disk::Conflict);
        } else if &current != old {
            if doc.dirty() {
                pane.mark_disk(&mut doc, Disk::Conflict);
            } else {
                let selected = doc.selected;
                drop(doc);
                self.replace_buffer(pane, current, selected, None)?;
            }
        }
        Ok(())
    }

    fn replace_buffer(
        &self,
        pane: &Pane,
        target: Target,
        encoding: Option<Encoding>,
        confirmed: Option<u64>,
    ) -> Result<(), Error> {
        if !target.exists() {
            pane.mark_disk(&mut pane.doc(), Disk::Deleted);
            return Err(Error::Blocked(Disk::Deleted));
        }
        let settings = pane.doc().settings.clone();
        let mut next = Document::load(target, encoding, settings)?;
        let _writer = pane.draft_writer.lock().unwrap();
        let mut doc = pane.doc();
        if doc.closed {
            return Err(Error::Cancelled);
        }
        if doc.dirty() && confirmed != Some(doc.revision) {
            pane.mark_disk(&mut doc, Disk::Conflict);
            return Err(Error::Dirty);
        }
        doc.clear_draft()?;
        next.revision = doc.revision + 1;
        next.language = std::mem::take(&mut doc.language);
        *doc = next;
        Ok(())
    }

    pub fn reload(&mut self, pane: &Pane, confirmed: bool) -> Result<(), Error> {
        let doc = pane.doc();
        if doc.pending.is_some() {
            return Err(Error::Blocked(Disk::Uncertain));
        }
        if doc.dirty() && !confirmed {
            return Err(Error::Cancelled);
        }
        let revision = doc.revision;
        drop(doc);
        self.reload_revision(pane, revision)
    }

    pub fn reload_revision(&self, pane: &Pane, revision: u64) -> Result<(), Error> {
        let doc = pane.doc();
        if doc.revision != revision || doc.pending.is_some() || doc.saving {
            return Err(Error::Cancelled);
        }
        let target = doc.target.clone().ok_or(Error::ChooseTarget)?;
        let selected = doc.selected;
        drop(doc);
        self.replace_buffer(pane, target.refresh()?, selected, Some(revision))
    }

    pub fn reopen(&mut self, pane: &Pane, encoding: Encoding) -> Result<(), Error> {
        if pane.dirty() {
            return Err(Error::Dirty);
        }
        let path = pane.path().ok_or(Error::ChooseTarget)?;
        self.replace_buffer(pane, Target::read(&path)?, Some(encoding), None)
    }
}
