use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind},
    path::Path,
};

struct InstallationLock {
    file: File,
    held: bool,
}

impl InstallationLock {
    fn try_lock(&mut self) -> Result<(), fs::TryLockError> {
        self.file.try_lock()?;
        self.held = true;
        Ok(())
    }

    fn try_lock_shared(&mut self) -> Result<(), fs::TryLockError> {
        self.file.try_lock_shared()?;
        self.held = true;
        Ok(())
    }

    fn unlock(&mut self) -> io::Result<()> {
        self.file.unlock()?;
        self.held = false;
        Ok(())
    }
}

impl Drop for InstallationLock {
    fn drop(&mut self) {
        // fork した OS プロセスが同じ FD を保持していても、所有したロックだけを終了時に解放する。
        // Nhả rõ khóa đã sở hữu khi kết thúc, dù tiến trình OS được fork còn giữ FD kế thừa.
        if self.held {
            let _ = self.file.unlock();
        }
    }
}

fn open_lock(path: &Path, create: bool) -> io::Result<InstallationLock> {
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
        .map(|file| InstallationLock { file, held: false })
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
    _active: InstallationLock,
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
    let mut gate = open_lock(&dir.join("startup.lock"), true)?;
    gate.try_lock()?;
    let mut active = open_lock(&dir.join("active.lock"), true)?;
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DraftPolicy {
    RequireEmpty,
    Preserve,
}

// 検査結果を許可証として返さず、置換処理が終わるまで排他を維持する。
// Không trả giấy phép rời sau khi kiểm tra, giữ độc quyền đến khi thay xong.
pub fn replace_for_user(
    dir: &Path,
    policy: DraftPolicy,
    prepare: impl FnOnce() -> io::Result<()>,
    replace: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    directory(dir)?;
    let mut gate = open_lock(&dir.join("startup.lock"), false)?;
    gate.try_lock()?;
    let mut active = open_lock(&dir.join("active.lock"), false)?;
    active.try_lock()?;
    check_entries(dir, policy)?;
    gate.unlock()?;
    prepare()?;
    gate.try_lock()?;
    if dir.join("restart.request").try_exists()? {
        clear_restart_request(dir)?;
        return Err(ErrorKind::Interrupted.into());
    }
    check_entries(dir, policy)?;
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

fn check_entries(dir: &Path, policy: DraftPolicy) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if matches!(name.to_str(), Some("active.lock" | "startup.lock")) {
            if !entry.file_type()?.is_file() {
                return Err(ErrorKind::InvalidData.into());
            }
        } else if policy == DraftPolicy::RequireEmpty {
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
        assert!(replace_for_user(&dir, DraftPolicy::RequireEmpty, ready, replace).is_err());
        let first = start(&dir).unwrap();
        let second = start(&dir).unwrap();
        assert!(first.first && !second.first);
        drop(first);
        assert!(replace_for_user(&dir, DraftPolicy::RequireEmpty, ready, replace).is_err());
        drop(second);
        let draft = dir.join("broken.draft");
        fs::write(&draft, "incomplete").unwrap();
        assert!(replace_for_user(&dir, DraftPolicy::RequireEmpty, ready, replace).is_err());
        assert_eq!(fs::read_to_string(&draft).unwrap(), "incomplete");
        fs::remove_file(draft).unwrap();
        let reopen = || {
            assert!(matches!(start(&dir), Err(e) if e.kind() == ErrorKind::WouldBlock));
            Ok(())
        };
        assert_eq!(
            replace_for_user(&dir, DraftPolicy::RequireEmpty, reopen, replace)
                .unwrap_err()
                .kind(),
            ErrorKind::Interrupted
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "R1");
        let cancel = || Err(ErrorKind::Interrupted.into());
        assert_eq!(
            replace_for_user(&dir, DraftPolicy::RequireEmpty, cancel, replace)
                .unwrap_err()
                .kind(),
            ErrorKind::Interrupted
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "R1");
        assert!(start(&dir).unwrap().first);
        replace_for_user(&dir, DraftPolicy::RequireEmpty, ready, replace).unwrap();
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
        let mut active = open_lock(&drafts.join("active.lock"), true).unwrap();
        active.try_lock().unwrap();
        assert!(matches!(start(&drafts), Err(e) if e.kind() == ErrorKind::WouldBlock));
        assert_eq!(fs::read(&document).unwrap(), original);
        drop(active);
        drop(start(&drafts).unwrap());
        let installed = dir.join("installed");
        replace_for_user(
            &drafts,
            DraftPolicy::RequireEmpty,
            || Ok(()),
            || fs::write(&installed, "new"),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(installed).unwrap(), "new");
        assert_eq!(fs::read(document).unwrap(), original);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn same_line_preserves_pending_drafts_but_never_bypasses_process_exclusion() {
        let root = std::env::temp_dir().join(format!("sv-preserve-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let drafts = root.join("drafts");
        let running = start(&drafts).unwrap();
        let snapshot = drafts.join("unresolved.draft");
        fs::write(&snapshot, b"unchanged recovery bytes").unwrap();
        let target = root.join("installed");
        fs::write(&target, b"old").unwrap();
        assert!(
            replace_for_user(
                &drafts,
                DraftPolicy::Preserve,
                || Ok(()),
                || fs::write(&target, b"new")
            )
            .is_err()
        );
        assert_eq!(fs::read(&target).unwrap(), b"old");
        drop(running);
        assert!(
            replace_for_user(
                &drafts,
                DraftPolicy::RequireEmpty,
                || Ok(()),
                || fs::write(&target, b"new")
            )
            .is_err()
        );
        replace_for_user(
            &drafts,
            DraftPolicy::Preserve,
            || Ok(()),
            || fs::write(&target, b"new"),
        )
        .unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert_eq!(fs::read(&snapshot).unwrap(), b"unchanged recovery bytes");
        let reopened = replace_for_user(
            &drafts,
            DraftPolicy::Preserve,
            || {
                assert!(matches!(start(&drafts), Err(e) if e.kind() == ErrorKind::WouldBlock));
                Ok(())
            },
            || fs::write(&target, b"unexpected"),
        );
        assert_eq!(reopened.unwrap_err().kind(), ErrorKind::Interrupted);
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert_eq!(fs::read(snapshot).unwrap(), b"unchanged recovery bytes");
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn finished_session_releases_lock_before_inherited_child_descriptor_closes() {
        let root = std::env::temp_dir().join(format!("sv-lock-child-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let drafts = root.join("drafts");
        let running = start(&drafts).unwrap();
        let mut ready = [0; 2];
        let mut finish = [0; 2];
        unsafe {
            assert_eq!(libc::pipe(ready.as_mut_ptr()), 0);
            assert_eq!(libc::pipe(finish.as_mut_ptr()), 0);
            let pid = libc::fork();
            assert!(pid >= 0);
            if pid == 0 {
                libc::close(ready[0]);
                libc::close(finish[1]);
                let byte = [1u8];
                libc::write(ready[1], byte.as_ptr().cast(), 1);
                let mut signal = [0u8];
                libc::read(finish[0], signal.as_mut_ptr().cast(), 1);
                libc::_exit(0);
            }
            libc::close(ready[1]);
            libc::close(finish[0]);
            let mut signal = [0u8];
            libc::read(ready[0], signal.as_mut_ptr().cast(), 1);
            drop(running);
            let target = root.join("installed");
            let result = replace_for_user(
                &drafts,
                DraftPolicy::Preserve,
                || Ok(()),
                || fs::write(&target, b"verified replacement"),
            );
            libc::write(finish[1], signal.as_ptr().cast(), 1);
            libc::close(ready[0]);
            libc::close(finish[1]);
            libc::waitpid(pid, std::ptr::null_mut(), 0);
            result.unwrap();
            assert_eq!(fs::read(target).unwrap(), b"verified replacement");
        }
        fs::remove_dir_all(root).unwrap();
    }
}
