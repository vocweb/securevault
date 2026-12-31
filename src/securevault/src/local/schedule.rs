use super::recovery::{encoding_name, path_units};
use super::{Disk, Document, Error, Pane, Request, Stage, Target, Workspace};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Close {
    Save,
    Discard,
    Cancel,
}

impl Document {
    pub(super) fn due(&self, now: u64) -> bool {
        self.target.is_some()
            && self.status() == Disk::Current
            && !self.saving
            && !self.closed
            && self
                .last_edit
                .is_some_and(|last| now.saturating_sub(last) >= 60)
            && self.dirty()
    }
}

impl Pane {
    pub fn draft_path(&self, directory: &Path) -> PathBuf {
        directory.join(format!("{:032x}.draft", self.id))
    }

    pub fn snapshot(&self, directory: &Path) -> Result<(), Error> {
        self.snapshot_with(directory, |_| Ok(()))
    }

    pub fn snapshot_with(
        &self,
        directory: &Path,
        checkpoint: impl FnMut(Stage) -> std::io::Result<()>,
    ) -> Result<(), Error> {
        let _writer = self.draft_writer.lock().unwrap();
        let path = self.draft_path(directory);
        let doc = self.doc();
        if doc.closed {
            return Err(Error::Cancelled);
        }
        if !doc.dirty() {
            return Ok(());
        }
        let baseline = doc.target.as_ref().and_then(|t| t.bytes.clone());
        let revision = doc.revision;
        let previous = doc.draft.clone();
        let text = doc.text.clone();
        let language = doc.language.clone();
        let source = doc
            .target
            .as_ref()
            .map(|t| std::path::absolute(&t.path))
            .transpose()?;
        let mut bytes = serde_json::to_vec(&serde_json::json!({
            "version":1, "id":format!("{:032x}",self.id), "revision":revision,
            "path":source.as_deref().map(path_units),
            "real_path":doc.target.as_ref().map(|t| path_units(&t.real)),
            "text_len":text.len(), "baseline_len":baseline.as_ref().map_or(0,|b|b.len()),
            "encoding":encoding_name(doc.encoding), "selected":doc.selected.map(encoding_name),
            "newline":format!("{:?}",doc.newline), "language":language,
        }))
        .map_err(|_| Error::Encode)?;
        drop(doc);
        bytes
            .try_reserve(1 + baseline.as_ref().map_or(0, |b| b.len()) + text.len())
            .map_err(|_| Error::Io(std::io::ErrorKind::OutOfMemory))?;
        bytes.push(b'\n');
        if let Some(base) = baseline {
            bytes.extend_from_slice(&base);
        }
        bytes.extend_from_slice(text.as_bytes());
        let target = Target::read(&path)?;
        if target.real != directory.canonicalize()?.join(path.file_name().unwrap())
            || (target.bytes.is_some() && previous.as_ref() != Some(&target))
        {
            return Err(Error::Occupied);
        }
        let bytes = std::sync::Arc::new(bytes);
        let published = match target.publish(bytes.clone(), checkpoint) {
            Ok(published) => published,
            Err(error @ Error::AfterReplace(_, super::Check::Matches)) => {
                // 遅いエラーでも交換済みなら、破棄や再試行は新しい下書きを対象にする。
                // Nếu đã thay tệp rồi mới báo lỗi, lần bỏ hoặc thử lại phải dùng đúng nháp mới.
                if let Ok(actual) = Target::read(&path)
                    && actual.bytes.as_ref() == Some(&bytes)
                    && actual.real == directory.canonicalize()?.join(path.file_name().unwrap())
                {
                    let mut doc = self.doc();
                    doc.draft = Some(actual);
                    doc.snapshot_revision = None;
                }
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let mut doc = self.doc();
        doc.draft = Some(published);
        doc.snapshot_revision = (doc.language == language).then_some(revision);
        Ok(())
    }
}

impl Workspace {
    pub fn autosave(&self) -> bool {
        self.autosave
    }
    pub fn with_preferences(path: &Path) -> Result<Self, Error> {
        let autosave = match Target::read(path)?.bytes.as_deref().map(Vec::as_slice) {
            None | Some(b"false") => false,
            Some(b"true") => true,
            _ => return Err(Error::Decode),
        };
        Ok(Self {
            autosave,
            ..Self::default()
        })
    }
    pub fn set_autosave(&mut self, path: &Path, enabled: bool) -> Result<(), Error> {
        Target::read(path)?.publish(enabled.to_string().into_bytes().into(), |_| Ok(()))?;
        self.autosave = enabled;
        Ok(())
    }

    pub fn elapsed(&self) -> u64 {
        self.origin.elapsed().as_secs()
    }
    pub fn tick(&mut self, now: u64, directory: &Path) -> Result<(), Vec<(u128, Error)>> {
        let mut errors = Vec::new();
        for i in 0..self.documents.len() {
            let pane = self.documents[i].clone();
            let due = self.autosave && pane.doc().due(now);
            if due && let Err(error) = self.write(&pane, Request::Auto, |_| Ok(()), Some(now)) {
                errors.push((pane.id, error));
            }
            if let Err(error) = pane.tick_draft(now, directory) {
                errors.push((pane.id, error));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    pub fn save_all<'a>(
        &mut self,
        ordered: &[&Pane],
        mut choose: impl FnMut(&Pane) -> Request<'a>,
    ) -> Vec<(usize, Error)> {
        let mut seen = HashSet::new();
        for (index, pane) in ordered.iter().enumerate() {
            if !seen.insert(pane.id) || !pane.dirty() {
                continue;
            }
            let request = if pane.path().is_none() {
                choose(pane)
            } else {
                Request::Save
            };
            if let Err(error) = self.save(pane, request) {
                return vec![(index, error)];
            }
        }
        Vec::new()
    }

    pub fn close<'a>(
        &mut self,
        last_views: &[&Pane],
        choice: Close,
        mut choose: impl FnMut(&Pane) -> Request<'a>,
    ) -> Result<(), Error> {
        let mut ids = HashSet::new();
        let docs: Vec<_> = last_views
            .iter()
            .copied()
            .filter(|p| ids.insert(p.id))
            .collect();
        if docs
            .iter()
            .any(|p| !self.documents.iter().any(|d| d.id == p.id))
        {
            return Err(Error::Cancelled);
        }
        if choice == Close::Cancel && docs.iter().any(|p| p.dirty()) {
            return Err(Error::Cancelled);
        }
        if choice == Close::Save {
            let mut dirty = docs.iter().copied().filter(|p| p.dirty());
            if let Some(pane) = dirty.next()
                && dirty.next().is_none()
                && matches!(pane.disk(), Disk::Conflict | Disk::Deleted)
            {
                self.save(pane, choose(pane))?;
            } else if let Some((_, error)) = self.save_all(&docs, choose).into_iter().next() {
                return Err(error);
            }
        }
        Self::finish_close(docs.iter().copied(), choice == Close::Discard)
            .map_err(|(_, error)| error)?;
        self.documents.retain(|p| !ids.contains(&p.id));
        Ok(())
    }

    // ウィンドウをまたいでも、全下書きの削除が済むまで所有権を手放さない。
    // Kể cả khi đóng nhiều cửa sổ, chỉ nhả quyền sở hữu sau khi xoá hết nháp.
    pub fn discard_all(batch: &mut [(Self, Pane)]) -> Result<(), (usize, Error)> {
        for (index, (store, pane)) in batch.iter().enumerate() {
            if !store.documents.iter().any(|p| p.id == pane.id) {
                return Err((index, Error::Cancelled));
            }
        }
        Self::finish_close(batch.iter().map(|(_, pane)| pane), true)?;
        for (store, pane) in batch {
            store.documents.retain(|p| p.id != pane.id);
        }
        Ok(())
    }

    fn finish_close<'a>(
        docs: impl Iterator<Item = &'a Pane> + Clone,
        discard: bool,
    ) -> Result<(), (usize, Error)> {
        let _writers: Vec<_> = docs
            .clone()
            .map(|p| p.draft_writer.lock().unwrap())
            .collect();
        let mut states: Vec<_> = docs.map(|p| p.doc()).collect();
        if let Some(index) = states
            .iter()
            .position(|d| d.saving || (!discard && d.dirty()))
        {
            return Err((index, Error::Dirty));
        }
        for (index, doc) in states.iter_mut().enumerate() {
            // 後続の削除に失敗したら、次の入力を待たずに下書きを作り直す。
            // Nếu mục sau lỗi, tạo lại nháp đã xoá mà không chờ lần sửa tiếp theo.
            if doc.draft.is_some() {
                doc.next_snapshot = Some(0);
                doc.snapshot_revision = None;
                doc.clear_draft().map_err(|error| (index, error))?;
            }
        }
        for doc in &mut states {
            doc.next_snapshot = None;
            doc.closed = true;
        }
        Ok(())
    }
}

impl Pane {
    pub fn draft_due(&self, now: u64) -> bool {
        self.doc()
            .next_snapshot
            .is_some_and(|deadline| now >= deadline)
    }

    pub fn tick_draft(&self, now: u64, directory: &Path) -> Result<(), Error> {
        let mut doc = self.doc();
        if doc.next_snapshot.is_none_or(|deadline| now < deadline) {
            return Ok(());
        }
        doc.next_snapshot = Some(now.saturating_add(5));
        if doc.dirty() {
            if doc.snapshot_revision == Some(doc.revision) {
                return Ok(());
            }
            drop(doc);
            return self.snapshot(directory);
        }
        drop(doc);
        let _writer = self.draft_writer.lock().unwrap();
        let mut doc = self.doc();
        if !doc.dirty() {
            doc.clear_draft()?;
            doc.next_snapshot = None;
        }
        Ok(())
    }
}
