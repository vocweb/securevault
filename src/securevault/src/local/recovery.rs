use super::{Disk, Document, Encoding, Error, Newline, Pane, Target, Workspace};
use crate::editor::FileId;
use serde_json::Value;
use std::fs;
use std::io::ErrorKind;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

#[cfg(unix)]
pub(super) fn path_units(path: &Path) -> &[u8] {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes()
}

#[cfg(windows)]
pub(super) fn path_units(path: &Path) -> Value {
    use std::os::windows::ffi::OsStrExt;
    serde_json::json!({"wide":path.as_os_str().encode_wide().collect::<Vec<_>>()})
}

fn parse_path(value: &Value) -> Result<PathBuf, Error> {
    // 永続データは OS の内部表現として信用せず、各 OS の公開 API で復元する。
    // Dựng đường dẫn qua API của từng hệ điều hành, không tin biểu diễn nội bộ ghi trên đĩa.
    fn units<T: TryFrom<u64>>(value: &Value) -> Result<Vec<T>, Error> {
        value
            .as_array()
            .ok_or(Error::Decode)?
            .iter()
            .map(|v| {
                v.as_u64()
                    .filter(|&n| n != 0)
                    .and_then(|n| T::try_from(n).ok())
                    .ok_or(Error::Decode)
            })
            .collect()
    }
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(units(value)?))
    };
    #[cfg(windows)]
    let path = if let Some(wide) = value.get("wide") {
        use std::os::windows::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_wide(&units(wide)?))
    } else {
        PathBuf::from(String::from_utf8(units(value)?).map_err(|_| Error::Decode)?)
    };
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(Error::Decode);
    }
    Ok(path)
}

pub(super) fn encoding_name(encoding: Encoding) -> &'static str {
    match encoding {
        Encoding::Utf16BeBare => "UTF-16 BE bare",
        Encoding::Utf16LeBare => "UTF-16 LE bare",
        _ => encoding.label(),
    }
}

fn parse_encoding(value: &Value) -> Result<Encoding, Error> {
    let name = value.as_str().ok_or(Error::Decode)?;
    let encodings = Encoding::CATALOG.iter().copied().chain([
        Encoding::Utf8Bom,
        Encoding::Utf16LeBare,
        Encoding::Utf16BeBare,
    ]);
    if let Some(codec) = encodings.clone().find(|&e| encoding_name(e) == name) {
        return Ok(codec);
    }
    // 初期の v1 は Debug 名を保存した。元バイトの制限は読み込み時に再判定する。
    // Bản v1 đầu dùng tên Debug. Kiểm lại giới hạn mã hoá từ byte gốc khi đọc.
    let old = name.replace("original_only: true", "original_only: false");
    encodings
        .into_iter()
        .find(|e| format!("{e:?}") == old)
        .ok_or(Error::Decode)
}

#[derive(Clone)]
pub struct Draft(Arc<Snapshot>);

struct Snapshot {
    file: Target,
    modified: SystemTime,
    id: u128,
    path: Option<PathBuf>,
    real: Option<PathBuf>,
    revision: u64,
    encoding: Encoding,
    selected: Option<Encoding>,
    newline: Newline,
    language: String,
    baseline: Range<usize>,
    resolved: Mutex<bool>,
}

pub fn scan_drafts(directory: &Path) -> Result<Vec<Result<Draft, Error>>, Error> {
    match fs::symlink_metadata(directory) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
        Ok(meta) if !meta.is_dir() => return Err(Error::Io(ErrorKind::InvalidInput)),
        Ok(_) => (),
    }
    let root = directory.canonicalize()?;
    let mut drafts = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                drafts.push(Err(error.into()));
                continue;
            }
        };
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "draft") {
            drafts.push(Draft::read(&path, &root));
        }
    }
    drafts
        .sort_by_key(|item| std::cmp::Reverse(item.as_ref().ok().map(|d| (d.modified(), d.0.id))));
    Ok(drafts)
}

impl Draft {
    fn read(path: &Path, root: &Path) -> Result<Self, Error> {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or(Error::Decode)?;
        let id = u128::from_str_radix(stem, 16).map_err(|_| Error::Decode)?;
        if stem != format!("{id:032x}") {
            return Err(Error::Decode);
        }
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file() {
            return Err(Error::Occupied);
        }
        let file = Target::read(path)?;
        if file.real != root.join(path.file_name().unwrap()) || file.id != FileId::from_path(path)?
        {
            return Err(Error::Occupied);
        }
        let bytes = file.bytes.as_ref().ok_or(Error::Cancelled)?;
        let end = bytes
            .iter()
            .take(1024 * 1024)
            .position(|&b| b == b'\n')
            .ok_or(Error::Decode)?;
        let header: Value = serde_json::from_slice(&bytes[..end]).map_err(|_| Error::Decode)?;
        if header["version"] != 1 || header["id"] != stem {
            return Err(Error::Decode);
        }
        let start = end + 1;
        let length = header["baseline_len"].as_u64().ok_or(Error::Decode)?;
        let length = usize::try_from(length).map_err(|_| Error::Decode)?;
        let text = bytes[start..].get(length..).ok_or(Error::Decode)?;
        if header.get("text_len").is_some_and(|len| len != text.len()) {
            return Err(Error::Decode);
        }
        std::str::from_utf8(text).map_err(|_| Error::Decode)?;
        let path = match header.get("path").ok_or(Error::Decode)? {
            Value::Null if length == 0 => None,
            value => Some(parse_path(value)?),
        };
        let real = match header.get("real_path") {
            None => None,
            Some(Value::Null) if path.is_none() => None,
            Some(value) if path.is_some() => Some(parse_path(value)?),
            _ => return Err(Error::Decode),
        };
        if path.as_ref() == Some(&file.path) || real.as_ref() == Some(&file.real) {
            return Err(Error::Occupied);
        }
        let encoding = parse_encoding(&header["encoding"])?;
        let selected = match header.get("selected") {
            None => Some(encoding),
            Some(Value::Null) => None,
            Some(value) => Some(parse_encoding(value)?),
        };
        let newline = match header["newline"].as_str() {
            Some("Lf") => Newline::Lf,
            Some("CrLf") => Newline::CrLf,
            _ => return Err(Error::Decode),
        };
        let revision = header["revision"]
            .as_u64()
            .filter(|n| *n <= i64::MAX as u64)
            .ok_or(Error::Decode)?;
        Ok(Self(Arc::new(Snapshot {
            file,
            modified: meta.modified()?,
            id,
            path,
            real,
            revision,
            encoding,
            selected,
            newline,
            language: header["language"].as_str().ok_or(Error::Decode)?.to_owned(),
            baseline: start..start + length,
            resolved: Mutex::new(false),
        })))
    }

    pub fn path(&self) -> Option<&Path> {
        self.0.path.as_deref()
    }

    pub fn language(&self) -> &str {
        &self.0.language
    }

    pub fn revision(&self) -> u64 {
        self.0.revision
    }

    pub fn modified(&self) -> SystemTime {
        self.0.modified
    }

    fn verify(&self) -> Result<(), Error> {
        let file = &self.0.file;
        if !fs::symlink_metadata(&file.path)?.is_file() || Target::read(&file.path)? != *file {
            return Err(Error::Occupied);
        }
        Ok(())
    }

    pub fn discard(&self) -> Result<(), Error> {
        let mut resolved = self.0.resolved.lock().unwrap();
        if *resolved {
            return Err(Error::Cancelled);
        }
        self.verify()?;
        fs::remove_file(&self.0.file.path)?;
        *resolved = true;
        Ok(())
    }
}

impl Workspace {
    pub fn restore(&mut self, draft: &Draft) -> Result<Pane, Error> {
        let snapshot = &draft.0;
        let mut resolved = snapshot.resolved.lock().unwrap();
        if *resolved {
            return Err(Error::Cancelled);
        }
        if self.documents.iter().any(|pane| pane.id == snapshot.id)
            || self.owner(&snapshot.file).is_some()
        {
            return Err(Error::Occupied);
        }
        let bytes = snapshot.file.bytes.as_ref().ok_or(Error::Decode)?;
        let baseline = &bytes[snapshot.baseline.clone()];
        let mut doc = if let Some(path) = &snapshot.path {
            let mut target = match Target::read(path) {
                Ok(target) => target,
                Err(Error::Io(ErrorKind::NotFound)) => Target {
                    path: path.clone(),
                    real: snapshot.real.clone().unwrap_or_else(|| path.clone()),
                    #[cfg(unix)]
                    parent_id: FileId::default(),
                    bytes: None,
                    id: FileId::default(),
                },
                Err(error) => return Err(error),
            };
            if self.owner(&target).is_some()
                || snapshot
                    .file
                    .id
                    .matches(Some(&snapshot.file.real), &target.real, target.id)
            {
                return Err(Error::Occupied);
            }
            // 復元後の再スナップショットでも、競合したディスク内容を基準にしない。
            // Khi chụp lại sau phục hồi, không lấy bản trên đĩa đang xung đột làm mốc.
            let disk = if !target.exists() {
                Disk::Deleted
            } else if target.bytes.as_deref().map(Vec::as_slice) != Some(baseline)
                || snapshot
                    .real
                    .as_ref()
                    .is_some_and(|real| *real != target.real)
            {
                Disk::Conflict
            } else {
                Disk::Current
            };
            if disk != Disk::Current {
                target.bytes = Some(Arc::new(baseline.to_vec()));
                if let Some(real) = &snapshot.real {
                    target.real.clone_from(real);
                }
            }
            let mut doc = Document::load(target, Some(snapshot.encoding), self.settings.clone())?;
            if encoding_name(doc.encoding) != encoding_name(snapshot.encoding) {
                return Err(Error::Decode);
            }
            doc.disk = disk;
            doc
        } else {
            Document::new(
                None,
                Arc::from(""),
                snapshot.encoding,
                self.settings.clone(),
            )
        };
        draft.verify()?;
        // 復元を入力扱いにすると、確認する前に自動保存が原本を書き換えてしまう。
        // Không tính phục hồi là lần gõ mới, tránh tự lưu đè bản gốc trước khi người dùng xem.
        let text =
            std::str::from_utf8(&bytes[snapshot.baseline.end..]).map_err(|_| Error::Decode)?;
        doc.text = Arc::from(text);
        doc.selected = snapshot.selected;
        doc.newline = snapshot.newline;
        doc.revision = snapshot.revision;
        doc.language.clone_from(&snapshot.language);
        doc.draft = Some(snapshot.file.clone());
        doc.snapshot_revision = Some(snapshot.revision);
        *resolved = true;
        Ok(self.attach_with_id(doc, snapshot.id))
    }
}

#[cfg(test)]
mod tests {
    use super::{Draft, scan_drafts};
    use crate::local::{Check, Close, Disk, Encoding, Error, Newline, Request, Stage, Workspace};
    use std::fs;
    use std::io::{self, ErrorKind};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "securevault-recovery-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn discard_after_late_io_error_removes_the_verified_replacement() {
        let dir = Sandbox::new();
        let mut ws = Workspace::default();
        let doc = ws.new_text();
        doc.edit("A");
        doc.snapshot(&dir.0).unwrap();
        doc.edit("B");
        assert_eq!(
            doc.snapshot_with(&dir.0, |stage| {
                if stage == Stage::AfterReplace {
                    return Err(io::Error::other("sync"));
                }
                Ok(())
            }),
            Err(Error::AfterReplace(ErrorKind::Other, Check::Matches))
        );
        ws.close(&[&doc], Close::Discard, |_| unreachable!())
            .unwrap();
        assert!(!doc.draft_path(&dir.0).exists());
    }

    fn only(dir: &Sandbox) -> Draft {
        let mut items = scan_drafts(&dir.0).unwrap();
        assert_eq!(items.len(), 1);
        items.pop().unwrap().unwrap()
    }

    #[test]
    fn restored_named_buffer_keeps_its_format_and_does_not_arm_autosave() {
        let dir = Sandbox::new();
        let source = dir.0.join("Nhật 日本.txt");
        let initial = b"\xff\xfeA\0\r\0\n\0";
        fs::write(&source, initial).unwrap();
        let mut first = Workspace::default();
        let original = first.open(&source).unwrap();
        original.edit_at("B\n", 0);
        original.set_newline(Newline::Lf, 1);
        first.tick(5, &dir.0).unwrap();
        original.set_language("markdown".into());
        first.tick(10, &dir.0).unwrap();
        let draft = only(&dir);
        assert_eq!(draft.path(), Some(source.as_path()));
        assert_eq!(draft.language(), "markdown");
        assert_eq!(draft.revision(), 2);
        let mut ws = Workspace::default();
        ws.set_autosave(&dir.0.join("prefs"), true).unwrap();
        let restored = ws.restore(&draft).unwrap();
        assert_eq!(restored.disk(), Disk::Current);
        assert_eq!(restored.newline(), Newline::Lf);
        assert_eq!(restored.encoding(), Encoding::Utf16Le);
        assert_eq!(restored.revision(), 2);
        assert_eq!(restored.path(), Some(source.clone()));
        assert_eq!(&*restored.text(), "B\n");
        assert_eq!(&*restored.saved_text(), "A\r\n");
        ws.tick(600, &dir.0).unwrap();
        assert!(restored.dirty());
        assert_eq!(fs::read(&source).unwrap(), initial);
        assert_eq!(draft.discard(), Err(Error::Cancelled));
        let view = ws.open(&source).unwrap();
        view.edit_at("C\n", 601);
        ws.tick(606, &dir.0).unwrap();
        assert_eq!(only(&dir).revision(), 3);
        ws.tick(661, &dir.0).unwrap();
        assert_eq!(fs::read(source).unwrap(), b"\xff\xfeC\0\n\0");
        assert!(scan_drafts(&dir.0).unwrap().is_empty());
        assert!(!restored.dirty());
    }

    #[test]
    fn changed_or_deleted_source_stays_blocked_through_a_second_crash() {
        for disk in [Disk::Conflict, Disk::Deleted] {
            let dir = Sandbox::new();
            let source = dir.0.join("entry");
            fs::write(&source, b"base").unwrap();
            let original = Workspace::default().open(&source).unwrap();
            original.edit("nháp");
            original.snapshot(&dir.0).unwrap();
            let draft = only(&dir);
            if disk == Disk::Conflict {
                fs::write(&source, b"edit").unwrap();
            } else {
                fs::remove_file(&source).unwrap();
            }
            let mut ws = Workspace::default();
            let restored = ws.restore(&draft).unwrap();
            assert_eq!(restored.disk(), disk);
            assert_eq!(&*restored.saved_text(), "base");
            restored.edit_at("nháp mới", 0);
            ws.tick(5, &dir.0).unwrap();
            let mut next = Workspace::default();
            let doc = next.restore(&only(&dir)).unwrap();
            assert_eq!(doc.disk(), disk);
            assert_eq!(next.save(&doc, Request::Save), Err(Error::Blocked(disk)));
            assert_eq!(&*doc.text(), "nháp mới");
            let copy = dir.0.join("copy");
            next.save(&doc, Request::As(&copy)).unwrap();
            assert_eq!(fs::read_to_string(copy).unwrap(), "nháp mới");
            if disk == Disk::Conflict {
                assert_eq!(fs::read(source).unwrap(), b"edit");
            } else {
                assert!(!source.exists());
            }
            assert!(scan_drafts(&dir.0).unwrap().is_empty());
        }
    }

    #[test]
    fn untitled_uses_last_complete_snapshot_and_discard_stops_late_callbacks() {
        let dir = Sandbox::new();
        let doc = Workspace::default().new_text();
        doc.edit("a\u{301}\n日本");
        doc.snapshot(&dir.0).unwrap();
        doc.edit("lost");
        assert_eq!(
            doc.snapshot_with(&dir.0, |stage| {
                if stage == Stage::PartialWrite {
                    return Err(ErrorKind::WriteZero.into());
                }
                Ok(())
            }),
            Err(Error::Io(ErrorKind::WriteZero))
        );
        let draft = only(&dir);
        assert!(draft.path().is_none());
        let mut ws = Workspace::default();
        let restored = ws.restore(&draft).unwrap();
        assert!(restored.dirty());
        assert_eq!(&*restored.text(), "a\u{301}\n日本");
        assert_eq!(ws.save(&restored, Request::Save), Err(Error::ChooseTarget));
        ws.close(&[&restored], Close::Discard, |_| unreachable!())
            .unwrap();
        assert_eq!(restored.snapshot(&dir.0), Err(Error::Cancelled));
        assert!(scan_drafts(&dir.0).unwrap().is_empty());
    }

    #[test]
    fn stale_choice_cannot_discard_or_restore_a_replacement() {
        let dir = Sandbox::new();
        let source = dir.0.join("entry.txt");
        fs::write(&source, "source").unwrap();
        let doc = Workspace::default().open(&source).unwrap();
        doc.edit("A");
        doc.snapshot(&dir.0).unwrap();
        let stale = only(&dir);
        doc.edit("B");
        doc.snapshot(&dir.0).unwrap();
        assert_eq!(stale.discard(), Err(Error::Occupied));
        let mut ws = Workspace::default();
        assert!(matches!(ws.restore(&stale), Err(Error::Occupied)));
        let current = only(&dir);
        let existing = ws.open(&source).unwrap();
        existing.edit("local");
        assert!(matches!(ws.restore(&current), Err(Error::Occupied)));
        assert_eq!(&*existing.text(), "local");
        current.discard().unwrap();
        assert!(scan_drafts(&dir.0).unwrap().is_empty());
        assert_eq!(fs::read(source).unwrap(), b"source");
    }

    #[test]
    fn bad_headers_and_truncated_text_do_not_hide_a_good_legacy_draft() {
        let dir = Sandbox::new();
        let legacy = dir.0.join("00000000000000000000000000000001.draft");
        let header = r#"{"version":1,"id":"00000000000000000000000000000001","revision":4,"path":null,"encoding":"Utf8","newline":"Lf","language":"sql","baseline_len":0}"#;
        fs::write(&legacy, format!("{header}\nSELECT 1")).unwrap();
        fs::write(dir.0.join(".save-1"), b"temp").unwrap();
        let doc = Workspace::default().new_text();
        doc.edit("untitled");
        doc.snapshot(&dir.0).unwrap();
        let path = doc.draft_path(&dir.0);
        let mut bytes = fs::read(&path).unwrap();
        bytes.pop();
        fs::write(&path, &bytes).unwrap();
        let wrong_id = dir.0.join("00000000000000000000000000000002.draft");
        fs::copy(&legacy, &wrong_id).unwrap();
        let entries = scan_drafts(&dir.0).unwrap();
        assert_eq!(
            entries
                .iter()
                .filter(|e| matches!(e, Err(Error::Decode)))
                .count(),
            2
        );
        let good = entries.into_iter().find_map(Result::ok).unwrap();
        let pane = Workspace::default().restore(&good).unwrap();
        assert_eq!(&*pane.text(), "SELECT 1");
        assert_eq!(pane.revision(), 4);
        assert_eq!(fs::read(path).unwrap(), bytes);
        assert!(wrong_id.exists());
    }

    #[cfg(unix)]
    #[test]
    fn redirected_source_is_not_trusted_even_when_its_bytes_match() {
        use std::os::unix::fs::symlink;
        let dir = Sandbox::new();
        let source = dir.0.join("link");
        let first = dir.0.join("a");
        let second = dir.0.join("b");
        fs::write(&first, "same").unwrap();
        fs::write(&second, "same").unwrap();
        symlink(&first, &source).unwrap();
        let doc = Workspace::default().open(&source).unwrap();
        doc.edit("changed");
        doc.snapshot(&dir.0).unwrap();
        fs::remove_file(&source).unwrap();
        symlink(&second, &source).unwrap();
        let restored = Workspace::default().restore(&only(&dir)).unwrap();
        assert_eq!(restored.disk(), Disk::Conflict);
        let draft = only(&dir);
        let path = doc.draft_path(&dir.0);
        fs::remove_file(&path).unwrap();
        symlink(&second, &path).unwrap();
        assert_eq!(draft.discard(), Err(Error::Occupied));
        assert!(matches!(
            scan_drafts(&dir.0).unwrap().as_slice(),
            [Err(Error::Occupied)]
        ));
        assert_eq!(fs::read(second).unwrap(), b"same");
    }

    #[cfg(unix)]
    #[test]
    fn unix_paths_recover_non_utf8_bytes_without_a_lossy_conversion() {
        use std::os::unix::ffi::OsStrExt;
        let bytes = b"/notes-\xff.txt";
        let path = super::parse_path(&serde_json::json!(bytes)).unwrap();
        assert_eq!(path.as_os_str().as_bytes(), bytes);
    }

    #[test]
    fn explicit_encoding_survives_a_missing_parent() {
        let dir = Sandbox::new();
        let folder = dir.0.join("parent");
        fs::create_dir(&folder).unwrap();
        let source = folder.join("Ghi chú.txt");
        fs::write(&source, b"caf\xe9").unwrap();
        let doc = Workspace::default()
            .open_with(&source, Some(Encoding::Latin1))
            .unwrap();
        doc.edit("café 2");
        doc.snapshot(&dir.0).unwrap();
        fs::rename(&folder, dir.0.join("moved")).unwrap();
        let mut ws = Workspace::default();
        let restored = ws.restore(&only(&dir)).unwrap();
        assert_eq!(restored.path().as_ref(), Some(&source));
        assert_eq!(restored.encoding(), Encoding::Latin1);
        assert_eq!(&*restored.saved_text(), "café");
        assert_eq!(restored.disk(), Disk::Deleted);
        let copy = dir.0.join("copy");
        ws.save(&restored, Request::As(&copy)).unwrap();
        assert_eq!(fs::read(copy).unwrap(), b"caf\xe9 2");
        assert!(!folder.exists());
    }

    #[test]
    fn malformed_lengths_and_metadata_never_become_an_untitled_buffer() {
        let dir = Sandbox::new();
        let path = dir.0.join("00000000000000000000000000000001.draft");
        for (field, value) in [
            ("revision", serde_json::json!(u64::MAX)),
            ("baseline_len", serde_json::json!(u64::MAX)),
            ("baseline_len", serde_json::json!(1)),
            ("encoding", serde_json::json!("unknown")),
            ("path", serde_json::json!([0, 256])),
            ("path", serde_json::json!([46, 46, 47, 97])),
        ] {
            let mut header = serde_json::json!({
                "version":1,"id":"00000000000000000000000000000001",
                "revision":1,"path":null,"encoding":"Utf8","newline":"Lf",
                "language":"","baseline_len":0
            });
            header[field] = value;
            let bytes = format!("{header}\nabc");
            fs::write(&path, &bytes).unwrap();
            assert!(matches!(
                scan_drafts(&dir.0).unwrap().as_slice(),
                [Err(Error::Decode)]
            ));
            assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
        }
    }
}
