use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind},
    path::Path,
};

fn open_lock(path: &Path, create: bool) -> io::Result<File> {
    match path.symlink_metadata() {
        Ok(meta) if !meta.is_file() => return Err(ErrorKind::InvalidData.into()),
        Err(e) if !create || e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .open(path)
}

fn directory(dir: &Path) -> io::Result<()> {
    if !dir.symlink_metadata()?.is_dir() {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(())
}

// 復旧の判定から終了まで同じファイルを保持し、別プロセスの下書きを復旧しない。
// Giữ cùng tệp từ lúc xét phục hồi đến khi thoát để không lấy nháp của tiến trình khác.
pub struct Running {
    _active: File,
    pub first: bool,
}

pub fn start(dir: &Path) -> io::Result<Running> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    directory(dir)?;
    let gate = open_lock(&dir.join("startup.lock"), true)?;
    gate.try_lock()?;
    let active = open_lock(&dir.join("active.lock"), true)?;
    let first = match active.try_lock() {
        Ok(()) => {
            active.unlock()?;
            if dir.join("restart.request").try_exists()? {
                clear_restart_request(dir)?;
            }
            true
        }
        Err(fs::TryLockError::WouldBlock) => false,
        Err(fs::TryLockError::Error(e)) => return Err(e),
    };
    if let Err(error) = active.try_lock_shared() {
        if matches!(error, fs::TryLockError::WouldBlock) {
            // 起動要求を検査側に伝え、置換の確定前に中止させる。
            // Báo yêu cầu mở lại để bên kiểm tra huỷ trước khi thay bản.
            let marker = dir.join("restart.request");
            match File::create_new(marker) {
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        return Err(error.into());
    }
    Ok(Running {
        _active: active,
        first,
    })
}

// 検査結果を許可証として返さず、置換処理が終わるまで排他を維持する。
// Không trả giấy phép rời sau khi kiểm tra, giữ độc quyền đến khi thay xong.
pub fn replace_for_user(
    dir: &Path,
    prepare: impl FnOnce() -> io::Result<()>,
    replace: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    directory(dir)?;
    let gate = open_lock(&dir.join("startup.lock"), false)?;
    gate.try_lock()?;
    let active = open_lock(&dir.join("active.lock"), false)?;
    active.try_lock()?;
    check_entries(dir)?;
    gate.unlock()?;
    prepare()?;
    gate.try_lock()?;
    if dir.join("restart.request").try_exists()? {
        clear_restart_request(dir)?;
        return Err(ErrorKind::Interrupted.into());
    }
    check_entries(dir)?;
    replace()
}

fn clear_restart_request(dir: &Path) -> io::Result<()> {
    let marker = dir.join("restart.request");
    let meta = marker.symlink_metadata()?;
    if !meta.is_file() || meta.len() != 0 {
        return Err(ErrorKind::InvalidData.into());
    }
    fs::remove_file(marker)
}

fn check_entries(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !matches!(
            entry.file_name().to_str(),
            Some("active.lock" | "startup.lock")
        ) || !entry.file_type()?.is_file()
        {
            return Err(ErrorKind::InvalidData.into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_replace_inactive_private_install_without_pending_drafts() {
        let root = std::env::temp_dir().join(format!("sv-update-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dir = root.join("drafts");
        let target = root.join("installed");
        fs::write(&target, "R1").unwrap();
        let replace = || fs::write(&target, "new");
        let ready = || Ok(());
        assert!(replace_for_user(&dir, ready, replace).is_err());
        let first = start(&dir).unwrap();
        let second = start(&dir).unwrap();
        assert!(first.first && !second.first);
        drop(first);
        assert!(replace_for_user(&dir, ready, replace).is_err());
        drop(second);
        let draft = dir.join("broken.draft");
        fs::write(&draft, "incomplete").unwrap();
        assert!(replace_for_user(&dir, ready, replace).is_err());
        assert_eq!(fs::read_to_string(&draft).unwrap(), "incomplete");
        fs::remove_file(draft).unwrap();
        let reopen = || {
            assert!(matches!(start(&dir), Err(e) if e.kind() == ErrorKind::WouldBlock));
            Ok(())
        };
        assert_eq!(
            replace_for_user(&dir, reopen, replace).unwrap_err().kind(),
            ErrorKind::Interrupted
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "R1");
        let cancel = || Err(ErrorKind::Interrupted.into());
        assert_eq!(
            replace_for_user(&dir, cancel, replace).unwrap_err().kind(),
            ErrorKind::Interrupted
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "R1");
        assert!(start(&dir).unwrap().first);
        replace_for_user(&dir, ready, replace).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lock_alias_never_changes_document_bytes() {
        let dir = std::env::temp_dir().join(format!("sv-lock-alias-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let drafts = dir.join("drafts");
        fs::create_dir(&drafts).unwrap();
        let document = dir.join("Notes.md");
        let original = b"example document\n";
        fs::write(&document, original).unwrap();
        fs::hard_link(&document, drafts.join("startup.lock")).unwrap();
        let active = open_lock(&drafts.join("active.lock"), true).unwrap();
        active.lock().unwrap();
        assert!(matches!(start(&drafts), Err(e) if e.kind() == ErrorKind::WouldBlock));
        assert_eq!(fs::read(&document).unwrap(), original);
        drop(active);
        drop(start(&drafts).unwrap());
        let installed = dir.join("installed");
        replace_for_user(&drafts, || Ok(()), || fs::write(&installed, "new")).unwrap();
        assert_eq!(fs::read_to_string(installed).unwrap(), "new");
        assert_eq!(fs::read(document).unwrap(), original);
        fs::remove_dir_all(dir).unwrap();
    }
}
