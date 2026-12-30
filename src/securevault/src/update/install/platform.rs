use super::identity::{hash, safe_path};
use super::{InstallIdentity, PackageKind};
use crate::update::{UpdateError, manifest::Artifact};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) fn stage_artifact(
    a: &Artifact,
    source: &Path,
    i: &InstallIdentity,
    tx: &Path,
) -> Result<PathBuf, UpdateError> {
    safe_path(source, false)?;
    safe_path(tx, false)?;
    if fs::metadata(source)
        .map_err(|_| UpdateError::Download)?
        .len()
        != a.size
        || hash(source)? != a.sha256
    {
        return Err(UpdateError::Signature);
    }
    #[cfg(target_os = "macos")]
    let staged = super::macos::stage(a, source, i, tx)?;
    #[cfg(target_os = "linux")]
    let staged = super::linux::stage(a, source, i, tx)?;
    #[cfg(windows)]
    let staged = super::windows::stage(a, source, i, tx)?;
    verify_staged(&staged, a, i)?;
    #[cfg(unix)]
    let root = staged.parent().ok_or(UpdateError::Scope)?;
    #[cfg(unix)]
    for file in &a.files {
        fs::File::open(root.join(&file.path))
            .and_then(|f| f.sync_all())
            .map_err(|_| UpdateError::Install)?;
    }
    sync_parent(&staged)?;
    Ok(staged)
}
pub(super) fn verify_staged(
    staged: &Path,
    a: &Artifact,
    i: &InstallIdentity,
) -> Result<(), UpdateError> {
    let _ = i;
    if i.package == PackageKind::LinuxAppImage
        && staged.file_name() != a.files.first().map(|f| f.path.as_os_str())
    {
        if a.files.len() != 1 {
            return Err(UpdateError::Signature);
        }
        let mut renamed = a.clone();
        renamed.files[0].path = staged.file_name().ok_or(UpdateError::Scope)?.into();
        return verify_staged(staged, &renamed, i);
    }
    let root = staged.parent().ok_or(UpdateError::Scope)?;
    let mut actual = std::collections::BTreeSet::new();
    fn walk(
        p: &Path,
        root: &Path,
        out: &mut std::collections::BTreeSet<PathBuf>,
        a: &Artifact,
    ) -> Result<(), UpdateError> {
        let m = fs::symlink_metadata(p).map_err(|_| UpdateError::Scope)?;
        if m.file_type().is_symlink() {
            return Err(UpdateError::Scope);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if m.is_file() && m.nlink() != 1 {
                return Err(UpdateError::Scope);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return Err(UpdateError::Scope);
            }
            super::windows::safe_acl(p)?;
        }
        if m.is_dir() {
            let relative = p.strip_prefix(root).map_err(|_| UpdateError::Scope)?;
            if !a.files.iter().any(|f| f.path.starts_with(relative)) {
                return Err(UpdateError::Signature);
            }
            for e in fs::read_dir(p).map_err(|_| UpdateError::Scope)? {
                walk(&e.map_err(|_| UpdateError::Scope)?.path(), root, out, a)?;
            }
        } else if m.is_file() {
            out.insert(
                p.strip_prefix(root)
                    .map_err(|_| UpdateError::Scope)?
                    .to_path_buf(),
            );
        } else {
            return Err(UpdateError::Scope);
        }
        Ok(())
    }
    walk(staged, root, &mut actual, a)?;
    let expected: std::collections::BTreeSet<_> = a.files.iter().map(|f| f.path.clone()).collect();
    if actual != expected || expected.len() != a.files.len() {
        return Err(UpdateError::Signature);
    }
    let mut total = 0u64;
    for f in &a.files {
        if f.path.is_absolute()
            || f.path
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
            || f.path.to_string_lossy().contains(':')
        {
            return Err(UpdateError::Scope);
        }
        let p = root.join(&f.path);
        let m = fs::symlink_metadata(&p).map_err(|_| UpdateError::Scope)?;
        total = total.checked_add(m.len()).ok_or(UpdateError::Signature)?;
        if m.len() != f.size || hash(&p)? != f.sha256 {
            return Err(UpdateError::Signature);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (m.mode() & 0o111 != 0) != f.executable || m.mode() & 0o7022 != 0 {
                return Err(UpdateError::Scope);
            }
        }
    }
    if total != a.unpacked_size {
        return Err(UpdateError::Signature);
    }
    Ok(())
}
pub(super) fn cleanup_staged(staged: &Path, artifact: &Artifact) -> Result<(), UpdateError> {
    fn inspect(
        p: &Path,
        root: &Path,
        a: &Artifact,
        files: &mut Vec<PathBuf>,
        dirs: &mut Vec<PathBuf>,
    ) -> Result<(), UpdateError> {
        let m = match fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(UpdateError::RecoveryRequired),
        };
        if m.file_type().is_symlink() {
            return Err(UpdateError::RecoveryRequired);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return Err(UpdateError::RecoveryRequired);
            }
            super::windows::safe_acl(p)?;
        }
        let relative = p.strip_prefix(root).map_err(|_| UpdateError::Scope)?;
        if m.is_dir() {
            if !a.files.iter().any(|f| f.path.starts_with(relative)) {
                return Err(UpdateError::RecoveryRequired);
            }
            for entry in fs::read_dir(p).map_err(|_| UpdateError::RecoveryRequired)? {
                inspect(
                    &entry.map_err(|_| UpdateError::RecoveryRequired)?.path(),
                    root,
                    a,
                    files,
                    dirs,
                )?;
            }
            dirs.push(p.to_owned());
        } else if m.is_file() {
            let signed = a
                .files
                .iter()
                .find(|f| f.path == relative)
                .ok_or(UpdateError::RecoveryRequired)?;
            if m.len() != signed.size || hash(p)? != signed.sha256 {
                return Err(UpdateError::RecoveryRequired);
            }
            files.push(p.to_owned());
        } else {
            return Err(UpdateError::RecoveryRequired);
        }
        Ok(())
    }
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    inspect(
        staged,
        staged.parent().ok_or(UpdateError::Scope)?,
        artifact,
        &mut files,
        &mut dirs,
    )?;
    for file in files {
        fs::remove_file(file).map_err(|_| UpdateError::RecoveryRequired)?;
    }
    for dir in dirs {
        fs::remove_dir(dir).map_err(|_| UpdateError::RecoveryRequired)?;
    }
    sync_parent(staged)
}

pub(super) fn commit_payload(
    i: &InstallIdentity,
    staged: &Path,
    backup: &Path,
) -> Result<(), UpdateError> {
    #[cfg(target_os = "macos")]
    {
        super::macos::commit(i, staged, backup)
    }
    #[cfg(target_os = "linux")]
    {
        super::linux::commit(i, staged, backup)
    }
    #[cfg(windows)]
    {
        super::windows::commit(i, staged, backup)
    }
}
pub(super) fn rollback_payload(
    i: &InstallIdentity,
    staged: &Path,
    backup: &Path,
) -> Result<(), UpdateError> {
    #[cfg(target_os = "macos")]
    {
        super::macos::rollback(i, staged, backup)
    }
    #[cfg(target_os = "linux")]
    {
        super::linux::rollback(i, staged, backup)
    }
    #[cfg(windows)]
    {
        super::windows::rollback(i, staged, backup)
    }
}
pub(super) fn parent_start_time() -> Result<u64, UpdateError> {
    #[cfg(windows)]
    {
        super::windows::parent_start_time()
    }
    #[cfg(unix)]
    {
        Ok(0)
    }
}
pub(super) fn wait_for_parent(pid: u32, created: u64) -> Result<(), UpdateError> {
    #[cfg(windows)]
    {
        super::windows::wait_for_parent(pid, created)
    }
    // Unix は実行中ファイルをロックせず、active.lock が排他を保証する。
    // Unix không khóa tệp đang chạy, active.lock bảo đảm loại trừ tiến trình.
    #[cfg(unix)]
    {
        let _ = (pid, created);
        Ok(())
    }
}
pub(super) fn sync_parent(p: &Path) -> Result<(), UpdateError> {
    #[cfg(unix)]
    {
        fs::File::open(p.parent().ok_or(UpdateError::Scope)?)
            .and_then(|f| f.sync_all())
            .map_err(|_| UpdateError::Install)
    }
    // Windows はディレクトリの FlushFileBuffers を提供しない。各ファイルを先に永続化する。
    // Windows không hỗ trợ FlushFileBuffers cho thư mục. Từng tệp được ghi bền trước.
    #[cfg(windows)]
    {
        let _ = p;
        Ok(())
    }
}
pub(super) fn staged_helper(
    i: &InstallIdentity,
    staged: &Path,
    a: &Artifact,
    tx: &Path,
) -> Result<PathBuf, UpdateError> {
    verify_staged(staged, a, i)?;
    match i.package {
        PackageKind::MacosDmg => Ok(staged.join("Contents/Helpers/securevault-update")),
        PackageKind::WindowsZip => Ok(staged.join("securevault-update.exe")),
        PackageKind::LinuxAppImage => {
            let dir = tx.join("helper-extract");
            fs::create_dir(&dir).map_err(|_| UpdateError::Install)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
                    .map_err(|_| UpdateError::Install)?;
            }
            if !std::process::Command::new(staged)
                .current_dir(&dir)
                .args(["--appimage-extract", "securevault-update"])
                .status()
                .map_err(|_| UpdateError::Install)?
                .success()
            {
                return Err(UpdateError::Install);
            }
            let helper = dir.join("squashfs-root/securevault-update");
            safe_path(&helper, false)?;
            Ok(helper)
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::update::manifest::FileEntry;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn signed_inventory_rejects_changed_and_extra_files() {
        let d = std::env::temp_dir().join(format!("sv-inventory-{}", std::process::id()));
        fs::create_dir(&d).unwrap();
        let app = d.join("SecureVault");
        fs::create_dir(&app).unwrap();
        let file = app.join("SecureVault.exe");
        fs::write(&file, b"synthetic").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let i = InstallIdentity {
            config_dir: d.clone(),
            install_path: app.clone(),
            target: String::new(),
            owner: String::new(),
            package: PackageKind::WindowsZip,
            installed: None,
            executable_sha256: None,
        };
        let a = Artifact {
            url: String::new(),
            sha256: [0; 32],
            size: 9,
            unpacked_size: 9,
            files: vec![FileEntry {
                path: PathBuf::from("SecureVault/SecureVault.exe"),
                size: 9,
                sha256: hash(&file).unwrap(),
                executable: false,
            }],
        };
        verify_staged(&app, &a, &i).unwrap();
        fs::write(&file, b"tampering").unwrap();
        assert!(verify_staged(&app, &a, &i).is_err());
        fs::write(&file, b"synthetic").unwrap();
        fs::write(app.join("extra"), b"x").unwrap();
        assert!(verify_staged(&app, &a, &i).is_err());
        assert!(cleanup_staged(&app, &a).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"synthetic");
        fs::remove_file(app.join("extra")).unwrap();
        fs::remove_file(&file).unwrap();
        cleanup_staged(&app, &a).unwrap();
        cleanup_staged(&app, &a).unwrap();
        assert!(!app.exists());
        fs::remove_dir_all(d).unwrap();
    }
}
