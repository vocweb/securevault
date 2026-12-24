use crate::editor::FileId;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Disk {
    Current,
    Conflict,
    Deleted,
    Uncertain,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    ChooseTarget,
    ConfirmOverwrite,
    Cancelled,
    Occupied,
    Dirty,
    Binary,
    Decode,
    Encode,
    Blocked(Disk),
    Io(ErrorKind),
    AfterReplace(ErrorKind, Check),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    BeforeWrite,
    PartialWrite,
    BeforeReplace,
    AfterReplace,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Check {
    Matches,
    Different,
    Unreadable,
}

fn same_version(a: &fs::Metadata, b: &fs::Metadata) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (a.ctime(), a.ctime_nsec()) != (b.ctime(), b.ctime_nsec()) {
            return Ok(false);
        }
    }
    Ok(FileId::from_metadata(a) == FileId::from_metadata(b)
        && a.len() == b.len()
        && a.modified()? == b.modified()?)
}

pub fn read_stable(
    path: &Path,
    mut read: impl FnMut(&mut File, &mut Vec<u8>) -> io::Result<usize>,
) -> io::Result<(Vec<u8>, FileId)> {
    let mut bytes = Vec::new();
    for _ in 0..2 {
        if !path.metadata()?.is_file() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let mut file = File::open(path)?;
        let before = file.metadata()?;
        if !before.is_file() {
            return Err(ErrorKind::InvalidInput.into());
        }
        bytes.clear();
        bytes
            .try_reserve(usize::try_from(before.len()).map_err(|_| ErrorKind::OutOfMemory)?)
            .map_err(|_| ErrorKind::OutOfMemory)?;
        read(&mut file, &mut bytes)?;
        // 上書きは開いたファイルで、名前の差し替えはパスで検出する。
        // Kiểm tra tệp đang mở để phát hiện ghi đè và đường dẫn để phát hiện đổi tệp.
        if bytes.len() as u64 == before.len()
            && same_version(&before, &file.metadata()?)?
            && same_version(&before, &path.metadata()?)?
        {
            #[cfg(windows)]
            {
                use crate::editor::handle_id;
                // 同じサイズと更新日時でも、パスが別のファイルに差し替わることがある。
                // Đường dẫn có thể trỏ sang tệp khác dù kích thước và thời gian sửa trùng nhau.
                if handle_id(&file)? != handle_id(&File::open(path)?)? {
                    continue;
                }
            }
            return Ok((bytes, FileId::from_metadata(&before)));
        }
    }
    Err(ErrorKind::WouldBlock.into())
}

#[derive(Clone, Eq, PartialEq)]
pub struct Target {
    pub(super) path: PathBuf,
    pub(super) real: PathBuf,
    #[cfg(unix)]
    pub(super) parent_id: FileId,
    pub(super) bytes: Option<Arc<Vec<u8>>>,
    pub(super) id: FileId,
}

impl Target {
    pub(super) fn same_location(&self, other: &Self) -> bool {
        // 置換でファイルの識別子は変わるが、同名の別ディレクトリは保存先ではない。
        // Thay tệp làm đổi định danh tệp, nhưng thư mục khác cùng tên không phải đích đã chọn.
        #[cfg(unix)]
        if self.parent_id != other.parent_id {
            return false;
        }
        self.real == other.real
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn id(&self) -> FileId {
        self.id
    }

    pub fn exists(&self) -> bool {
        self.bytes.is_some()
    }

    pub fn from_read(path: &Path, bytes: Vec<u8>, id: FileId) -> Result<Self, Error> {
        let real = path.canonicalize()?;
        let meta = real.metadata()?;
        if !meta.is_file() {
            return Err(Error::Io(ErrorKind::InvalidInput));
        }
        if FileId::from_metadata(&meta) != id || meta.len() != bytes.len() as u64 {
            return Err(Error::Io(ErrorKind::WouldBlock));
        }
        Ok(Self {
            path: path.to_owned(),
            #[cfg(unix)]
            parent_id: FileId::from_metadata(&real.parent().unwrap().metadata()?),
            real,
            bytes: Some(Arc::new(bytes)),
            id,
        })
    }

    pub fn read(path: &Path) -> Result<Self, Error> {
        match fs::symlink_metadata(path) {
            Ok(_) => {
                let (bytes, id) = read_stable(path, File::read_to_end)?;
                Self::from_read(path, bytes, id)
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let parent = path.parent().ok_or(Error::Io(ErrorKind::InvalidInput))?;
                let name = path.file_name().ok_or(Error::Io(ErrorKind::InvalidInput))?;
                let parent = if parent == Path::new("") {
                    Path::new(".")
                } else {
                    parent
                };
                Ok(Self {
                    path: path.to_owned(),
                    #[cfg(unix)]
                    parent_id: FileId::from_metadata(&parent.metadata()?),
                    real: parent.canonicalize()?.join(name),
                    bytes: None,
                    id: FileId::default(),
                })
            }
            Err(e) => Err(e.into()),
        }
    }

    pub(super) fn refresh(&self) -> Result<Self, Error> {
        match Self::read(&self.path) {
            Err(Error::Io(ErrorKind::NotFound)) => Ok(self.clone().missing()),
            result => result,
        }
    }

    pub(super) fn missing(mut self) -> Self {
        self.bytes = None;
        self.id = FileId::default();
        self
    }

    pub(super) fn check_absent(&self) -> Result<(), Error> {
        match fs::symlink_metadata(&self.path) {
            Ok(_) => Err(Error::Blocked(Disk::Conflict)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    pub(super) fn publish(
        mut self,
        bytes: Arc<Vec<u8>>,
        mut checkpoint: impl FnMut(Stage) -> io::Result<()>,
    ) -> Result<Self, Error> {
        let parent = self
            .real
            .parent()
            .ok_or(Error::Io(ErrorKind::InvalidInput))?;
        #[cfg(unix)]
        let directory = File::open(parent)?;
        #[cfg(unix)]
        if FileId::from_metadata(&directory.metadata()?) != self.parent_id {
            return Err(Error::Cancelled);
        }
        let (mut temp, mut file) = Temp::create(parent)?;
        checkpoint(Stage::BeforeWrite)?;
        let (first, last) = bytes.split_at(bytes.len() / 2);
        file.write_all(first)?;
        checkpoint(Stage::PartialWrite)?;
        file.write_all(last)?;
        file.flush()?;
        if self.bytes.is_some() {
            let permissions = fs::metadata(&self.real)
                .map_err(|error| match error.kind() {
                    ErrorKind::NotFound => Error::Blocked(Disk::Deleted),
                    _ => error.into(),
                })?
                .permissions();
            if permissions.readonly() {
                return Err(Error::Io(ErrorKind::PermissionDenied));
            }
            OpenOptions::new().write(true).open(&self.real)?;
            #[cfg(unix)]
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        let replacement_id = FileId::from_metadata(&file.metadata()?);
        drop(file);
        checkpoint(Stage::BeforeReplace)?;
        if !self.exists() {
            self.check_absent()?;
        }
        let now = Self::read(&self.path)?;
        if now != self {
            return Err(Error::Blocked(if now.bytes.is_none() {
                Disk::Deleted
            } else {
                Disk::Conflict
            }));
        }
        #[cfg(windows)]
        let mut backup = None;
        if self.bytes.is_some() {
            #[cfg(unix)]
            fs::rename(&temp.path, &self.real)?;
            #[cfg(windows)]
            {
                backup = Some(temp.replace(&self, replace_file)?);
            }
            temp.owned = false;
        } else {
            fs::hard_link(&temp.path, &self.real).map_err(|error| match error.kind() {
                ErrorKind::AlreadyExists => Error::Blocked(Disk::Conflict),
                _ => error.into(),
            })?;
        }
        let completion = (|| -> io::Result<()> {
            if temp.owned {
                fs::remove_file(&temp.path)?;
                temp.owned = false;
            }
            #[cfg(unix)]
            directory.sync_all()?;
            #[cfg(windows)]
            OpenOptions::new()
                .write(true)
                .open(&self.real)?
                .sync_all()?;
            checkpoint(Stage::AfterReplace)
        })();
        self.bytes = Some(bytes);
        self.id = replacement_id;
        let check = match Self::read(&self.path) {
            Ok(actual) if actual == self => Check::Matches,
            Ok(actual) if actual.bytes.is_some() => Check::Different,
            _ => Check::Unreadable,
        };
        if let Err(e) = completion {
            return Err(Error::AfterReplace(e.kind(), check));
        }
        if check != Check::Matches {
            return Err(Error::AfterReplace(ErrorKind::InvalidData, check));
        }
        #[cfg(windows)]
        if let Some(path) = backup {
            fs::remove_file(&path)
                .and_then(|_| fs::remove_dir(path.parent().unwrap()))
                .map_err(|err| Error::AfterReplace(err.kind(), check))?;
        }
        Ok(self)
    }
}

#[cfg(windows)]
fn replace_file(target: &Path, replacement: &Path, backup: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReplaceFileW(
            target: *const u16,
            replacement: *const u16,
            backup: *const u16,
            flags: u32,
            exclude: *mut std::ffi::c_void,
            reserved: *mut std::ffi::c_void,
        ) -> i32;
    }

    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let target = wide(target);
    let replacement = wide(replacement);
    let backup = wide(backup);
    // 1176 と 1177 でも元ファイルを残すため、バックアップ先を必ず指定する。
    // Luôn truyền đường dẫn bản sao để giữ tệp gốc kể cả khi gặp lỗi 1176 hoặc 1177.
    let ok = unsafe {
        ReplaceFileW(
            target.as_ptr(),
            replacement.as_ptr(),
            backup.as_ptr(),
            0,
            null_mut(),
            null_mut(),
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

struct Temp {
    path: PathBuf,
    owned: bool,
}

impl Temp {
    #[cfg(windows)]
    fn replace(
        &mut self,
        target: &Target,
        apply: impl FnOnce(&Path, &Path, &Path) -> io::Result<()>,
    ) -> Result<PathBuf, Error> {
        let directory = self.path.with_extension("recovery");
        fs::create_dir(&directory)?;
        let backup = directory.join("original");
        if let Err(error) = apply(&target.real, &self.path, &backup) {
            let _ = fs::remove_dir(&directory);
            let actual = Target::read(&target.path);
            if matches!(error.raw_os_error(), Some(1176 | 1177)) {
                self.owned = false;
            }
            if actual.as_ref() == Ok(target) {
                return Err(error.into());
            }
            self.owned = false;
            let check = match actual {
                Ok(current) if current.bytes.is_some() => Check::Different,
                _ => Check::Unreadable,
            };
            return Err(Error::AfterReplace(error.kind(), check));
        }
        Ok(backup)
    }

    fn create(parent: &Path) -> io::Result<(Self, File)> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(".save-{}-{id}", std::process::id()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let file = options.open(&path)?;
        Ok((Self { path, owned: true }, file))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if self.owned {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(all(test, windows))]
#[test]
fn interrupted_windows_replace_keeps_both_versions() {
    for code in [1176, 1177] {
        let root = std::env::temp_dir().join(format!("sv-recovery-{}-{code}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("target");
        fs::write(&path, b"old").unwrap();
        let target = Target::read(&path).unwrap();
        let (mut temp, mut file) = Temp::create(&root).unwrap();
        file.write_all(b"new").unwrap();
        drop(file);
        let replacement = temp.path.clone();
        let result = temp.replace(&target, |source, _, backup| {
            if code == 1177 {
                fs::rename(source, backup)?;
            }
            Err(io::Error::from_raw_os_error(code))
        });
        drop(temp);
        let original = if code == 1177 {
            assert!(matches!(
                result,
                Err(Error::AfterReplace(_, Check::Unreadable))
            ));
            replacement.with_extension("recovery").join("original")
        } else {
            assert!(matches!(result, Err(Error::Io(_))));
            path
        };
        assert_eq!(fs::read(original).unwrap(), b"old");
        assert_eq!(fs::read(replacement).unwrap(), b"new");
        fs::remove_dir_all(root).unwrap();
    }
}
