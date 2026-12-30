use super::{InstallIdentity, PackageKind};
use crate::update::manifest::VerifiedFeed;
use crate::update::{InstalledRelease, ProductLine, UpdateError};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub(super) fn hash(path: &Path) -> Result<[u8; 32], UpdateError> {
    let mut file = fs::File::open(path).map_err(|_| UpdateError::Scope)?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf).map_err(|_| UpdateError::Scope)?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    Ok(ctx.finish().as_ref().try_into().unwrap())
}
pub(super) fn hex(hash: &[u8; 32]) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}
fn unhex(s: &str) -> Result<[u8; 32], UpdateError> {
    if s.len() != 64 || !s.is_ascii() {
        return Err(UpdateError::Scope);
    }
    let mut h = [0; 32];
    for (i, b) in h.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| UpdateError::Scope)?;
    }
    Ok(h)
}
#[cfg(unix)]
fn home() -> Result<PathBuf, UpdateError> {
    let mut record = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    let mut buffer = vec![0u8; 65536];
    let status = unsafe {
        libc::getpwuid_r(
            libc::geteuid(),
            record.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    if status != 0 || result.is_null() {
        return Err(UpdateError::Scope);
    }
    let record = unsafe { record.assume_init() };
    if record.pw_dir.is_null() {
        return Err(UpdateError::Scope);
    }
    let bytes = unsafe { std::ffi::CStr::from_ptr(record.pw_dir) }.to_bytes();
    use std::os::unix::ffi::OsStrExt;
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}
pub(super) fn owner() -> Result<String, UpdateError> {
    #[cfg(unix)]
    {
        let uid = unsafe { libc::geteuid() };
        if uid == 0 {
            return Err(UpdateError::Scope);
        }
        Ok(uid.to_string())
    }
    #[cfg(windows)]
    {
        super::windows::owner()
    }
}
pub fn managed_install_path() -> Result<PathBuf, UpdateError> {
    owner()?;
    #[cfg(unix)]
    let home = home()?;
    #[cfg(target_os = "macos")]
    let path = home.join("Applications/SecureVault.app");
    #[cfg(target_os = "linux")]
    let path = home.join(".local/opt/securevault/SecureVault.AppImage");
    #[cfg(windows)]
    let path = super::windows::local_app_data()?.join("Programs/SecureVault");
    Ok(path)
}
pub(super) fn native() -> (&'static str, PackageKind) {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        return ("aarch64-apple-darwin", PackageKind::MacosDmg);
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        return ("x86_64-pc-windows-msvc", PackageKind::WindowsZip);
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        return ("x86_64-unknown-linux-gnu", PackageKind::LinuxAppImage);
    }
    #[allow(unreachable_code)]
    ("unsupported", PackageKind::LinuxAppImage)
}
pub(super) fn safe_path(path: &Path, missing: bool) -> Result<(), UpdateError> {
    if !path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return Err(UpdateError::Scope);
    }
    for ancestor in path.ancestors() {
        let m = match fs::symlink_metadata(ancestor) {
            Ok(m) => m,
            Err(e) if missing && e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(UpdateError::Scope),
        };
        if m.file_type().is_symlink() {
            return Err(UpdateError::Scope);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let uid = unsafe { libc::geteuid() };
            if (m.uid() != uid && m.uid() != 0) || m.mode() & 0o022 != 0 {
                return Err(UpdateError::Scope);
            }
            if m.is_file() && m.nlink() != 1 {
                return Err(UpdateError::Scope);
            }
        }
        #[cfg(windows)]
        super::windows::safe_acl(ancestor)?;
        #[cfg(target_os = "macos")]
        super::macos::safe_acl(ancestor)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let existing = path
            .ancestors()
            .find(|p| p.exists())
            .ok_or(UpdateError::Scope)?;
        let c = std::ffi::CString::new(existing.as_os_str().as_bytes())
            .map_err(|_| UpdateError::Scope)?;
        let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
        if unsafe { libc::statfs(c.as_ptr(), info.as_mut_ptr()) } != 0 {
            return Err(UpdateError::Scope);
        }
        let info = unsafe { info.assume_init() };
        #[cfg(target_os = "macos")]
        if info.f_flags & libc::MNT_LOCAL as u32 == 0 {
            return Err(UpdateError::Scope);
        }
        #[cfg(target_os = "linux")]
        if !matches!(
            info.f_type as u64,
            0xef53 | 0x58465342 | 0x9123683e | 0x2fc12fc1 | 0x01021994 | 0x794c7630
        ) {
            return Err(UpdateError::Scope);
        }
    }
    Ok(())
}
pub fn installed_executable(i: &InstallIdentity) -> PathBuf {
    match i.package {
        PackageKind::MacosDmg => i.install_path.join("Contents/MacOS/SecureVault"),
        PackageKind::WindowsZip => i.install_path.join("SecureVault.exe"),
        PackageKind::LinuxAppImage => i.install_path.clone(),
    }
}
pub fn helper_executable(i: &InstallIdentity) -> Result<PathBuf, UpdateError> {
    validate_identity(i)?;
    let p = match i.package {
        PackageKind::MacosDmg => i.install_path.join("Contents/Helpers/securevault-update"),
        PackageKind::WindowsZip => i.install_path.join("securevault-update.exe"),
        PackageKind::LinuxAppImage => {
            let dir = std::env::var_os("APPDIR")
                .map(PathBuf::from)
                .ok_or(UpdateError::Scope)?;
            if std::env::var_os("APPIMAGE").map(PathBuf::from).as_ref() != Some(&i.install_path)
                || fs::canonicalize(dir.join("usr/bin/SecureVault")).ok()
                    != std::env::current_exe()
                        .ok()
                        .and_then(|p| fs::canonicalize(p).ok())
            {
                return Err(UpdateError::Scope);
            }
            dir.join("securevault-update")
        }
    };
    if !p.is_file() {
        return Err(UpdateError::Scope);
    }
    if i.package != PackageKind::LinuxAppImage {
        safe_path(&p, false)?;
    }
    let m = fs::symlink_metadata(&p).map_err(|_| UpdateError::Scope)?;
    if !m.is_file() || m.file_type().is_symlink() {
        return Err(UpdateError::Scope);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.mode() & 0o7022 != 0 || m.nlink() != 1 {
            return Err(UpdateError::Scope);
        }
    }
    Ok(p)
}
pub(super) fn validate_identity_scope(i: &InstallIdentity) -> Result<(), UpdateError> {
    if i.owner != owner()?
        || (i.target.as_str(), i.package) != native()
        || i.target == "unsupported"
        || i.install_path != managed_install_path()?
        || i.installed.is_some() != i.executable_sha256.is_some()
    {
        return Err(UpdateError::Scope);
    }
    safe_path(&i.install_path, true)?;
    safe_path(&i.config_dir, true)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        for p in [&i.config_dir, &i.install_path] {
            if let Ok(m) = fs::symlink_metadata(p) {
                if m.uid() != unsafe { libc::geteuid() } {
                    return Err(UpdateError::Scope);
                }
            }
        }
    }
    let expected = crate::paths::config_file()
        .ok_or(UpdateError::Scope)?
        .parent()
        .ok_or(UpdateError::Scope)?
        .to_path_buf();
    safe_path(&expected, true)?;
    #[cfg(windows)]
    if canonical_missing(&super::windows::roaming_app_data()?.join("SecureVault"))? != i.config_dir
    {
        return Err(UpdateError::Scope);
    }
    if canonical_missing(&expected)? != i.config_dir
        || canonical_missing(&i.config_dir)? != i.config_dir
    {
        return Err(UpdateError::Scope);
    }
    Ok(())
}
pub fn validate_identity(i: &InstallIdentity) -> Result<(), UpdateError> {
    validate_identity_scope(i)?;
    if let Some(expected) = i.executable_sha256 {
        if hash(&installed_executable(i))? != expected {
            return Err(UpdateError::Scope);
        }
    } else {
        if i.install_path
            .try_exists()
            .map_err(|_| UpdateError::Scope)?
        {
            return Err(UpdateError::Scope);
        }
        fresh_profile(&i.config_dir, true)?;
    }
    Ok(())
}
pub(super) fn identity_value(i: &InstallIdentity) -> Result<Value, UpdateError> {
    Ok(
        json!({"schema":1,"updater_protocol":1,"owner":i.owner,"config_dir":i.config_dir.to_str().ok_or(UpdateError::Scope)?,"install_path":i.install_path.to_str().ok_or(UpdateError::Scope)?,"target":i.target,"package":i.package.as_str(),"executable_sha256":i.executable_sha256.as_ref().map(hex),"installed":i.installed.as_ref().map(|r|json!({"product_line":r.product_line.as_str(),"version":r.version.to_string(),"settings_schema":r.settings_schema,"vault_format":r.vault_format,"updater_protocol":r.updater_protocol}))}),
    )
}
pub(super) fn parse_identity(v: Value) -> Result<InstallIdentity, UpdateError> {
    let s = |k: &str| v[k].as_str().map(str::to_owned).ok_or(UpdateError::Scope);
    if v["schema"] != 1 || v["updater_protocol"] != 1 {
        return Err(UpdateError::Scope);
    }
    let installed = if v["installed"].is_null() {
        None
    } else {
        let r = &v["installed"];
        let u = |k: &str| {
            r[k].as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or(UpdateError::Scope)
        };
        Some(InstalledRelease {
            product_line: ProductLine::parse(
                r["product_line"].as_str().ok_or(UpdateError::Scope)?,
            )?,
            version: semver::Version::parse(r["version"].as_str().ok_or(UpdateError::Scope)?)
                .map_err(|_| UpdateError::Scope)?,
            settings_schema: u("settings_schema")?,
            updater_protocol: u("updater_protocol")?,
            vault_format: if r["vault_format"].is_null() {
                None
            } else {
                Some(u("vault_format")?)
            },
        })
    };
    let i = InstallIdentity {
        config_dir: PathBuf::from(s("config_dir")?),
        install_path: PathBuf::from(s("install_path")?),
        target: s("target")?,
        owner: s("owner")?,
        package: PackageKind::parse(&s("package")?)?,
        installed,
        executable_sha256: if v["executable_sha256"].is_null() {
            None
        } else {
            Some(unhex(&s("executable_sha256")?)?)
        },
    };
    if i.installed.is_some() != i.executable_sha256.is_some() {
        return Err(UpdateError::Scope);
    }
    Ok(i)
}
pub fn load_identity(config: &Path) -> Result<InstallIdentity, UpdateError> {
    let path = config.join("installation.json");
    safe_path(&path, false)?;
    if fs::metadata(&path).map_err(|_| UpdateError::Scope)?.len() > 65536 {
        return Err(UpdateError::Scope);
    }
    let i = parse_identity(crate::update::manifest::parse_json(
        &fs::read(path).map_err(|_| UpdateError::Scope)?,
    )?)?;
    if i.config_dir != config {
        return Err(UpdateError::Scope);
    }
    validate_identity(&i)?;
    Ok(i)
}
pub fn save_identity(i: &InstallIdentity) -> Result<(), UpdateError> {
    validate_identity(i)?;
    let p = i.config_dir.join("installation.json");
    safe_path(&p, true)?;
    let target = crate::local::Target::read(&p).map_err(|_| UpdateError::Scope)?;
    target
        .save_settings(serde_json::to_vec(&identity_value(i)?).map_err(|_| UpdateError::Scope)?)
        .map_err(|_| UpdateError::Scope)
}
pub fn bootstrap_identity(
    config: &Path,
    feed: &VerifiedFeed,
) -> Result<InstallIdentity, UpdateError> {
    if fs::symlink_metadata(config.join("installation.json")).is_ok() {
        return load_identity(config);
    }
    let mut i = InstallIdentity {
        config_dir: config.to_path_buf(),
        install_path: managed_install_path()?,
        target: native().0.into(),
        owner: owner()?,
        package: native().1,
        installed: None,
        executable_sha256: None,
    };
    validate_identity_scope(&i)?;
    let exe = installed_executable(&i);
    if exe.exists() {
        let h = hash(&exe)?;
        let b = feed
            .bootstrap_from
            .iter()
            .find(|b| {
                b.target == i.target
                    && b.executable_sha256 == h
                    && b.installation_lock_protocol == 1
            })
            .ok_or(UpdateError::Scope)?;
        i.executable_sha256 = Some(h);
        i.installed = Some(InstalledRelease {
            product_line: ProductLine::R1,
            version: b.version.clone(),
            settings_schema: b.settings_schema,
            vault_format: None,
            updater_protocol: 1,
        });
    } else {
        if i.install_path.exists() {
            return Err(UpdateError::Scope);
        }
        fresh_profile(config, false)?;
    }
    validate_identity(&i)?;
    Ok(i)
}

fn fresh_profile(config: &Path, owned_empty_locks: bool) -> Result<(), UpdateError> {
    let entries = match fs::read_dir(config) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(UpdateError::Scope),
    };
    for entry in entries {
        let entry = entry.map_err(|_| UpdateError::Scope)?;
        let name = entry.file_name();
        match name.to_str() {
            Some("updates.json" | "update-state.json" | "updates.lock" | "installation.json") => {
                if !entry.file_type().map_err(|_| UpdateError::Scope)?.is_file() {
                    return Err(UpdateError::Scope);
                }
                safe_path(&entry.path(), false)?;
            }
            Some("drafts") if owned_empty_locks => {
                if !entry.file_type().map_err(|_| UpdateError::Scope)?.is_dir() {
                    return Err(UpdateError::Scope);
                }
                let mut count = 0;
                for lock in fs::read_dir(entry.path()).map_err(|_| UpdateError::Scope)? {
                    let lock = lock.map_err(|_| UpdateError::Scope)?;
                    if !matches!(
                        lock.file_name().to_str(),
                        Some("startup.lock" | "active.lock")
                    ) || !lock.file_type().map_err(|_| UpdateError::Scope)?.is_file()
                    {
                        return Err(UpdateError::Scope);
                    }
                    safe_path(&lock.path(), false)?;
                    count += 1;
                }
                if count != 2 {
                    return Err(UpdateError::Scope);
                }
            }
            _ => return Err(UpdateError::Scope),
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    #[test]
    fn refuses_links_and_shared_paths() {
        let d = std::env::temp_dir().join(format!("sv-policy-{}", std::process::id()));
        fs::create_dir(&d).unwrap();
        let file = d.join("file");
        fs::write(&file, b"synthetic").unwrap();
        let link = d.join("link");
        symlink(&file, &link).unwrap();
        assert!(safe_path(&link, false).is_err());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(safe_path(&file, false).is_err());
        fs::remove_dir_all(d).unwrap();
    }
}
pub(super) fn canonical_missing(path: &Path) -> Result<PathBuf, UpdateError> {
    match fs::canonicalize(path) {
        Ok(path) => {
            #[cfg(windows)]
            {
                use std::path::{Component, Prefix};
                let mut components = path.components();
                if let Some(Component::Prefix(prefix)) = components.next()
                    && let Prefix::VerbatimDisk(drive) = prefix.kind()
                {
                    // 同じネイティブパスを、アプリ・マーカー・ヘルパーで共通の表記にする。
                    // Thống nhất cách biểu diễn cùng đường dẫn native giữa ứng dụng, marker và helper.
                    let mut normal = PathBuf::from(format!("{}:", char::from(drive)));
                    normal.push(components.as_path());
                    return Ok(normal);
                }
            }
            Ok(path)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(canonical_missing(path.parent().ok_or(UpdateError::Scope)?)?
                .join(path.file_name().ok_or(UpdateError::Scope)?))
        }
        Err(_) => Err(UpdateError::Scope),
    }
}

#[cfg(test)]
mod fresh_profile_tests {
    use super::*;

    fn private_directory(path: &Path) {
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let mut builder = builder;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(path).unwrap();
    }

    fn private_file(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    #[test]
    fn retries_allow_updater_bookkeeping_but_never_discard_r1_profile_data() {
        // Linux の共有 /tmp ではなく、製品と同じ非共有の祖先を持つ場所で成功条件を検証する。
        // Kiểm ca thành công dưới cây riêng như bản cài thật, không dùng /tmp chung trên Linux.
        #[cfg(unix)]
        let base = home().unwrap();
        #[cfg(windows)]
        let base = std::env::temp_dir().canonicalize().unwrap();
        let root = base.join(format!(
            ".sv-fresh-profile-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        private_directory(&root);
        private_file(&root.join("updates.lock"), b"");
        private_file(&root.join("update-state.json"), b"synthetic bookkeeping");
        assert!(fresh_profile(&root, false).is_ok());
        let session = root.join("session.json");
        private_file(&session, b"synthetic R1 session");
        assert!(fresh_profile(&root, false).is_err());
        assert!(fresh_profile(&root, true).is_err());
        assert_eq!(fs::read(&session).unwrap(), b"synthetic R1 session");
        fs::remove_file(session).unwrap();
        let drafts = root.join("drafts");
        private_directory(&drafts);
        private_file(&drafts.join("startup.lock"), b"");
        private_file(&drafts.join("active.lock"), b"");
        assert!(fresh_profile(&root, false).is_err());
        assert!(fresh_profile(&root, true).is_ok());
        let pending = drafts.join("broken.draft");
        private_file(&pending, b"unresolved synthetic draft");
        assert!(fresh_profile(&root, true).is_err());
        assert_eq!(fs::read(pending).unwrap(), b"unresolved synthetic draft");
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn canonical_native_spelling_matches_application_paths() {
        let root = super::super::windows::local_app_data()
            .unwrap()
            .join(format!(
                "SecureVaultCanonicalFixture-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        private_directory(&root);
        let file = root.join("synthetic");
        private_file(&file, b"synthetic");
        let normal = canonical_missing(&file);
        let extended = canonical_missing(&file.canonicalize().unwrap());
        fs::remove_dir_all(root).unwrap();
        assert_eq!(normal.unwrap(), file);
        assert_eq!(extended.unwrap(), file);
    }
}
