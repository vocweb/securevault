use super::*;
use std::fs::{File, OpenOptions};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn move_new(source: &Path, target: &Path) -> io::Result<()> {
    use std::ffi::{CString, c_char, c_int, c_uint};
    use std::os::unix::ffi::OsStrExt;

    unsafe extern "C" {
        #[cfg(target_os = "macos")]
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
        #[cfg(target_os = "linux")]
        fn renameat2(
            from_dir: c_int,
            from: *const c_char,
            to_dir: c_int,
            to: *const c_char,
            flags: c_uint,
        ) -> c_int;
    }

    let source = CString::new(source.as_os_str().as_bytes())?;
    let target = CString::new(target.as_os_str().as_bytes())?;
    // 事前確認と移動の間に作られた別のファイルを上書きしない。
    // Không ghi đè tệp khác được tạo giữa bước kiểm tra và di chuyển.
    #[cfg(target_os = "macos")]
    let result = {
        const RENAME_EXCL: c_uint = 4;
        unsafe { renamex_np(source.as_ptr(), target.as_ptr(), RENAME_EXCL) }
    };
    #[cfg(target_os = "linux")]
    let result = {
        const AT_FDCWD: c_int = -100;
        const RENAME_NOREPLACE: c_uint = 1;
        unsafe {
            renameat2(
                AT_FDCWD,
                source.as_ptr(),
                AT_FDCWD,
                target.as_ptr(),
                RENAME_NOREPLACE,
            )
        }
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn move_new(source: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(source: *const u16, target: *const u16, flags: u32) -> i32;
    }
    let wide = |path: &Path| -> io::Result<Vec<u16>> {
        let mut value = path.as_os_str().encode_wide().collect::<Vec<_>>();
        if value.contains(&0) {
            return Err(ErrorKind::InvalidInput.into());
        }
        value.push(0);
        Ok(value)
    };
    let source = wide(source)?;
    let target = wide(target)?;
    // 既存項目の置換も、別ボリュームへのコピー後の削除も許可しない。
    // Không cho phép ghi đè hoặc sao chép rồi xoá nguồn khi khác ổ đĩa.
    if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(super) fn move_new(_: &Path, _: &Path) -> io::Result<()> {
    Err(ErrorKind::Unsupported.into())
}

struct StagedFile {
    path: PathBuf,
    parent: copy::Identity,
    output: File,
}

impl StagedFile {
    fn verify(&self) -> io::Result<()> {
        let parent = self
            .path
            .parent()
            .ok_or(ErrorKind::InvalidInput)?
            .canonicalize()?;
        let id = copy::handle_id(&self.output)?;
        if id == copy::Identity::default()
            || self.parent == copy::Identity::default()
            || copy::clipboard_id(&parent)? != self.parent
            || copy::clipboard_id(&self.path)? != id
        {
            return Err(ErrorKind::WouldBlock.into());
        }
        Ok(())
    }

    fn cancel(self) -> io::Result<()> {
        // 一時ファイル名が再利用された場合、別のファイルを削除しない。
        // Không xoá tệp khác nếu tên tệp tạm đã được dùng lại.
        self.verify()?;
        fs::remove_file(&self.path)
    }

    fn create(target: &Path) -> io::Result<Self> {
        let directory = target
            .parent()
            .ok_or(ErrorKind::InvalidInput)?
            .canonicalize()?;
        let parent = copy::clipboard_id(&directory)?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = target.with_file_name(format!(".copy-{}-{id}", std::process::id()));
            if path == target {
                continue;
            }
            match options.open(&path) {
                Ok(output) => {
                    return Ok(Self {
                        path,
                        parent,
                        output,
                    });
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

pub(super) fn copy_file(
    source: &Path,
    before: Stamp,
    target: &Path,
    existing: Option<Stamp>,
    open: OpenFiles<'_>,
) -> io::Result<()> {
    let mut input = File::open(source)?;
    if Stamp::of(&input.metadata()?, FileId::from_file(&input)?)? != before {
        return Err(ErrorKind::WouldBlock.into());
    }
    let mut staged = StagedFile::create(target)?;
    let result = (|| -> io::Result<()> {
        let output = &mut staged.output;
        let copied = io::copy(&mut input, output)?;
        if copied != before.len {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        if existing.is_some() {
            let permissions = target.symlink_metadata()?.permissions();
            if permissions.readonly() {
                return Err(ErrorKind::PermissionDenied.into());
            }
            OpenOptions::new().write(true).open(target)?;
            #[cfg(unix)]
            output.set_permissions(permissions)?;
        }
        output.sync_all()?;
        let replacement = Stamp::of(&output.metadata()?, FileId::from_file(output)?)?;
        before.verify(source)?;
        check_idle(open, target)?;
        replacement.verify(&staged.path)?;
        staged.verify()?;
        if let Some(previous) = existing {
            previous.verify(target)?;
            fs::rename(&staged.path, target)?;
        } else {
            move_new(&staged.path, target)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        staged.cancel()?;
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_only_removes_the_original_stage_in_its_original_parent() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("sv-staged-{}", std::process::id()));
        fs::create_dir(&root)?;
        let target = root.join("note");
        let staged = StagedFile::create(&target)?;
        let path = staged.path.clone();
        fs::rename(&path, root.join("moved"))?;
        fs::write(&path, b"unrelated")?;
        assert_eq!(staged.cancel().unwrap_err().kind(), ErrorKind::WouldBlock);
        assert_eq!(fs::read(&path)?, b"unrelated");

        let parent = root.join("dir");
        fs::create_dir(&parent)?;
        let stage = StagedFile::create(&parent.join("note"))?;
        let original = stage.path.clone();
        let old = root.join("old");
        // Windows では開いた子ファイルがある親を改名できないため、先に同じファイルを退避する。
        // Windows không cho đổi tên thư mục có tệp đang mở nên chuyển chính tệp đó ra trước.
        let parked = root.join("parked");
        fs::rename(&original, &parked)?;
        fs::rename(&parent, &old)?;
        fs::create_dir(&parent)?;
        fs::rename(parked, &original)?;
        assert_eq!(stage.cancel().unwrap_err().kind(), ErrorKind::WouldBlock);
        assert!(original.exists());

        let stage = StagedFile::create(&target)?;
        let path = stage.path.clone();
        stage.cancel()?;
        assert!(!path.exists());
        fs::remove_dir_all(root)
    }
}
