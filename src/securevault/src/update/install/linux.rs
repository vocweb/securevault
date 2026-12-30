use super::InstallIdentity;
use crate::update::{UpdateError, manifest::Artifact};
use std::{
    fs,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
};
fn rename(from: &Path, to: &Path, flags: u32) -> Result<(), UpdateError> {
    let f = std::ffi::CString::new(from.as_os_str().as_bytes()).map_err(|_| UpdateError::Scope)?;
    let t = std::ffi::CString::new(to.as_os_str().as_bytes()).map_err(|_| UpdateError::Scope)?;
    if unsafe {
        libc::renameat2(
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
    if a.files.len() != 1
        || !a.files[0].executable
        || a.files[0].path.components().count() != 1
        || a.files[0].path.extension() != Some(std::ffi::OsStr::new("AppImage"))
    {
        return Err(UpdateError::Metadata);
    }
    let dir = tx.join("payload");
    fs::create_dir(&dir).map_err(|_| UpdateError::Install)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
        .map_err(|_| UpdateError::Install)?;
    let path = dir.join(&a.files[0].path);
    let mut input = fs::File::open(source).map_err(|_| UpdateError::Install)?;
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|_| UpdateError::Install)?;
    std::io::copy(&mut input, &mut output).map_err(|_| UpdateError::Install)?;
    output
        .set_permissions(fs::Permissions::from_mode(0o700))
        .map_err(|_| UpdateError::Install)?;
    output.sync_all().map_err(|_| UpdateError::Install)?;
    Ok(path)
}
pub(super) fn commit(i: &InstallIdentity, staged: &Path, backup: &Path) -> Result<(), UpdateError> {
    if i.installed.is_some() {
        if staged != backup {
            return Err(UpdateError::Scope);
        }
        rename(staged, &i.install_path, libc::RENAME_EXCHANGE)
    } else {
        rename(staged, &i.install_path, libc::RENAME_NOREPLACE)
    }
}
pub(super) fn rollback(
    i: &InstallIdentity,
    staged: &Path,
    backup: &Path,
) -> Result<(), UpdateError> {
    if let Some(old) = i.executable_sha256 {
        if staged != backup || super::identity::hash(backup)? != old {
            return Err(UpdateError::RecoveryRequired);
        }
        rename(backup, &i.install_path, libc::RENAME_EXCHANGE)
    } else {
        rename(&i.install_path, staged, libc::RENAME_NOREPLACE)
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn stage_uses_versioned_signed_inventory_name() {
        let d = std::env::temp_dir().join(format!("sv-versioned-appimage-{}", std::process::id()));
        fs::create_dir(&d).unwrap();
        let source = d.join("source");
        fs::write(&source, b"AppImage").unwrap();
        let artifact = super::Artifact {
            url: String::new(),
            sha256: [0; 32],
            size: 8,
            unpacked_size: 8,
            files: vec![crate::update::manifest::FileEntry {
                path: "SecureVault-0.1.0-beta.3-x86_64.AppImage".into(),
                size: 8,
                sha256: super::super::identity::hash(&source).unwrap(),
                executable: true,
            }],
        };
        let identity = super::InstallIdentity {
            config_dir: d.clone(),
            install_path: d.join("SecureVault.AppImage"),
            target: String::new(),
            owner: String::new(),
            package: super::super::PackageKind::LinuxAppImage,
            installed: None,
            executable_sha256: None,
        };
        let staged = super::stage(&artifact, &source, &identity, &d).unwrap();
        assert_eq!(staged.file_name(), artifact.files[0].path.file_name());
        super::super::platform::verify_staged(&staged, &artifact, &identity).unwrap();
        fs::remove_dir_all(d).unwrap();
    }
    use super::*;
    #[test]
    fn exchange_and_restore() {
        let d = std::env::temp_dir().join(format!("sv-exchange-{}", std::process::id()));
        fs::create_dir(&d).unwrap();
        let a = d.join("a");
        let b = d.join("b");
        fs::write(&a, b"old").unwrap();
        fs::write(&b, b"new").unwrap();
        rename(&a, &b, libc::RENAME_EXCHANGE).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"new");
        rename(&a, &b, libc::RENAME_EXCHANGE).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"old");
        assert!(rename(&a, &b, libc::RENAME_NOREPLACE).is_err());
        fs::remove_dir_all(d).unwrap();
    }
}
