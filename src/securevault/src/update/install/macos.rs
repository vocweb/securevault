use super::InstallIdentity;
use crate::update::{UpdateError, manifest::Artifact};
use std::{
    fs,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};
fn command(program: &str, args: &[&std::ffi::OsStr]) -> Result<(), UpdateError> {
    if !Command::new(program)
        .args(args)
        .status()
        .map_err(|_| UpdateError::Install)?
        .success()
    {
        return Err(UpdateError::Install);
    }
    Ok(())
}
fn rename(from: &Path, to: &Path, flags: u32) -> Result<(), UpdateError> {
    let f = std::ffi::CString::new(from.as_os_str().as_bytes()).map_err(|_| UpdateError::Scope)?;
    let t = std::ffi::CString::new(to.as_os_str().as_bytes()).map_err(|_| UpdateError::Scope)?;
    if unsafe {
        libc::renameatx_np(
            libc::AT_FDCWD,
            f.as_ptr(),
            libc::AT_FDCWD,
            t.as_ptr(),
            flags,
        )
    } != 0
    {
        return Err(UpdateError::Install);
    }
    super::platform::sync_parent(to)
}
pub(super) fn stage(
    a: &Artifact,
    source: &Path,
    _i: &InstallIdentity,
    tx: &Path,
) -> Result<PathBuf, UpdateError> {
    let mount = tx.join("mount");
    let payload = tx.join("payload");
    for p in [&mount, &payload] {
        fs::create_dir(p).map_err(|_| UpdateError::Install)?;
        fs::set_permissions(p, fs::Permissions::from_mode(0o700))
            .map_err(|_| UpdateError::Install)?;
    }
    // 起動元の DMG が既にマウントされていても、利用者のマウントを借用・解除しない。
    // Dùng ảnh riêng đã xác minh để không mượn hoặc tháo DMG mà người dùng đang chạy.
    let image = tx.join("package.dmg");
    fs::copy(source, &image).map_err(|_| UpdateError::Install)?;
    fs::set_permissions(&image, fs::Permissions::from_mode(0o600))
        .map_err(|_| UpdateError::Install)?;
    if crate::update::hash_file(&image)? != (a.sha256, a.size) {
        return Err(UpdateError::Download);
    }
    command(
        "/usr/bin/hdiutil",
        &[
            "attach".as_ref(),
            "-readonly".as_ref(),
            "-nobrowse".as_ref(),
            "-noautoopen".as_ref(),
            "-mountpoint".as_ref(),
            mount.as_os_str(),
            image.as_os_str(),
        ],
    )?;
    let staged = payload.join("SecureVault.app");
    let result = (|| {
        let app = mount.join("SecureVault.app");
        if fs::symlink_metadata(&app)
            .map_err(|_| UpdateError::Scope)?
            .file_type()
            .is_symlink()
        {
            return Err(UpdateError::Scope);
        }
        command("/usr/bin/ditto", &[app.as_os_str(), staged.as_os_str()])?;
        let out = Command::new("/usr/libexec/PlistBuddy")
            .arg("-c")
            .arg("Print :CFBundleIdentifier")
            .arg(staged.join("Contents/Info.plist"))
            .output()
            .map_err(|_| UpdateError::Install)?;
        if !out.status.success() || out.stdout != b"com.vocweb.securevault\n" {
            return Err(UpdateError::Signature);
        }
        command(
            "/usr/bin/codesign",
            &["--verify".as_ref(), "--strict".as_ref(), staged.as_os_str()],
        )?;
        Ok(staged)
    })();
    let detached = Command::new("/usr/bin/hdiutil")
        .arg("detach")
        .arg(&mount)
        .status()
        .map_err(|_| UpdateError::Install)?;
    if !detached.success() {
        if detached.code() != Some(16) {
            return Err(UpdateError::Install);
        }
        // 専用の読み取り専用マウントだけを、EBUSY の場合に限って強制解除する。
        // Chỉ ép tháo mount chỉ đọc do tác vụ này tạo khi hệ điều hành báo EBUSY.
        command(
            "/usr/bin/hdiutil",
            &["detach".as_ref(), "-force".as_ref(), mount.as_os_str()],
        )?;
    }
    fs::remove_file(&image).map_err(|_| UpdateError::Install)?;
    result
}
pub(super) fn commit(i: &InstallIdentity, staged: &Path, backup: &Path) -> Result<(), UpdateError> {
    if i.installed.is_some() {
        if staged != backup {
            return Err(UpdateError::Scope);
        }
        rename(staged, &i.install_path, libc::RENAME_SWAP)
    } else {
        rename(staged, &i.install_path, libc::RENAME_EXCL)
    }
}
pub(super) fn rollback(
    i: &InstallIdentity,
    staged: &Path,
    backup: &Path,
) -> Result<(), UpdateError> {
    if let Some(old) = i.executable_sha256 {
        if staged != backup {
            return Err(UpdateError::Scope);
        }
        let exe = backup.join("Contents/MacOS/SecureVault");
        if super::identity::hash(&exe)? != old {
            return Err(UpdateError::RecoveryRequired);
        }
        rename(backup, &i.install_path, libc::RENAME_SWAP)
    } else {
        rename(&i.install_path, staged, libc::RENAME_EXCL)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn swap_and_exclusive() {
        let d = std::env::temp_dir().join(format!("sv-swap-{}", std::process::id()));
        fs::create_dir(&d).unwrap();
        let a = d.join("a");
        let b = d.join("b");
        fs::write(&a, b"old").unwrap();
        fs::write(&b, b"new").unwrap();
        rename(&a, &b, libc::RENAME_SWAP).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"new");
        rename(&a, &b, libc::RENAME_SWAP).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"old");
        assert!(rename(&a, &b, libc::RENAME_EXCL).is_err());
        fs::remove_dir_all(d).unwrap();
    }
}
pub(super) fn safe_acl(path: &Path) -> Result<(), UpdateError> {
    let out = Command::new("/bin/ls")
        .arg("-lde")
        .arg(path)
        .output()
        .map_err(|_| UpdateError::Scope)?;
    if !out.status.success() {
        return Err(UpdateError::Scope);
    }
    let text = String::from_utf8(out.stdout).map_err(|_| UpdateError::Scope)?;
    for line in text.lines().skip(1) {
        if let Some((index, entry)) = line.trim().split_once(':') {
            if index.chars().all(|c| c.is_ascii_digit()) && entry.contains(" allow ") {
                let rights = entry.split(" allow ").nth(1).ok_or(UpdateError::Scope)?;
                if rights.split(',').any(|r| {
                    matches!(
                        r.trim(),
                        "write"
                            | "append"
                            | "writeattr"
                            | "writeextattr"
                            | "writesecurity"
                            | "chown"
                            | "delete"
                            | "delete_child"
                            | "add_file"
                            | "add_subdirectory"
                    )
                }) {
                    return Err(UpdateError::Scope);
                }
            }
        }
    }
    Ok(())
}
