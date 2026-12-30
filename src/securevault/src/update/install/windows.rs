use super::InstallIdentity;
use crate::update::{UpdateError, manifest::Artifact};
use ::windows::Win32::System::Threading::CREATE_NO_WINDOW;
use std::{
    fs,
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
};
fn powershell() -> Result<PathBuf, UpdateError> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }
    let mut b = [0u16; 32768];
    let n = unsafe { GetSystemDirectoryW(b.as_mut_ptr(), b.len() as u32) } as usize;
    if n == 0 || n >= b.len() {
        return Err(UpdateError::Scope);
    }
    Ok(
        PathBuf::from(String::from_utf16(&b[..n]).map_err(|_| UpdateError::Scope)?)
            .join("WindowsPowerShell/v1.0/powershell.exe"),
    )
}
fn ps(code: &str, args: &[&std::ffi::OsStr]) -> Result<String, UpdateError> {
    use std::io::Write;
    let values: Vec<_> = args
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let script = if args.is_empty() {
        code.to_owned()
    } else {
        format!("$arguments=@(ConvertFrom-Json ([Console]::In.ReadToEnd())); {code} @arguments")
    };
    let script = format!(
        "[Console]::InputEncoding=New-Object Text.UTF8Encoding($false); [Console]::OutputEncoding=New-Object Text.UTF8Encoding($false); {script}"
    );
    let mut child = Command::new(powershell()?)
        .creation_flags(CREATE_NO_WINDOW.0)
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| UpdateError::Scope)?;
    child
        .stdin
        .take()
        .ok_or(UpdateError::Scope)?
        .write_all(&serde_json::to_vec(&values).map_err(|_| UpdateError::Scope)?)
        .map_err(|_| UpdateError::Scope)?;
    let out = child.wait_with_output().map_err(|_| UpdateError::Scope)?;
    if !out.status.success() {
        return Err(UpdateError::Scope);
    }
    String::from_utf8(out.stdout)
        .map(|s| s.trim().to_owned())
        .map_err(|_| UpdateError::Scope)
}
pub(super) fn local_app_data() -> Result<PathBuf, UpdateError> {
    ps("[Environment]::GetFolderPath('LocalApplicationData')", &[]).map(PathBuf::from)
}
pub(super) fn roaming_app_data() -> Result<PathBuf, UpdateError> {
    ps("[Environment]::GetFolderPath('ApplicationData')", &[]).map(PathBuf::from)
}
pub(super) fn owner() -> Result<String, UpdateError> {
    ps(
        "[Security.Principal.WindowsIdentity]::GetCurrent().User.Value",
        &[],
    )
}
pub(super) fn safe_acl(p: &Path) -> Result<(), UpdateError> {
    if p.is_file() {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
        };
        let file = fs::File::open(p).map_err(|_| UpdateError::Scope)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.is_err()
            || info.nNumberOfLinks != 1
        {
            return Err(UpdateError::Scope);
        }
    }
    // Rust の正規パスと .NET のドライブ表記を区別し、継承専用 ACE を対象自身の権限と誤認しない。
    // Phân biệt namespace canonical với tên ổ của .NET, không coi ACE chỉ để kế thừa là quyền trên mục hiện tại.
    ps(
        "& { param($p) $ErrorActionPreference='Stop'; $normal=$p.Replace('/','\\'); if($normal.StartsWith('\\\\?\\')){$normal=$normal.Substring(4)}; $root=[IO.Path]::GetPathRoot($normal); if($root.Length -ne 3 -or $root[1] -ne ':' -or $root[2] -ne '\\'){throw 'Remote'}; if((New-Object IO.DriveInfo($root)).DriveType -ne 'Fixed'){throw 'Remote'}; $f=Get-Item -LiteralPath $p -Force; if(($f.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0){throw 'Reparse'}; $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value; $a=Get-Acl -LiteralPath $p; $raw=[Security.AccessControl.RawSecurityDescriptor]::new($a.GetSecurityDescriptorBinaryForm(),0); if(($raw.ControlFlags -band [Security.AccessControl.ControlFlags]::DiscretionaryAclPresent) -eq 0 -or $null -eq $raw.DiscretionaryAcl){throw 'Shared write'}; $o=$a.GetOwner([Security.Principal.SecurityIdentifier]).Value; $trusted=@($sid,'S-1-5-18','S-1-5-32-544','S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464'); if($trusted -notcontains $o){throw 'Owner'}; $profile=[Environment]::GetFolderPath('UserProfile'); $mask=0x500D0156; if($profile.StartsWith($normal.TrimEnd('\\')+'\\',[StringComparison]::OrdinalIgnoreCase)){$mask=0x500D0150}; foreach($r in $a.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])){if(($r.PropagationFlags -band [Security.AccessControl.PropagationFlags]::InheritOnly) -ne 0){continue}; if($r.AccessControlType -eq 'Allow' -and ([int]$r.FileSystemRights -band $mask) -ne 0 -and $trusted -notcontains $r.IdentityReference.Value){throw 'Shared write'}}; if(!$f.PSIsContainer){$streams=@(Get-Item -LiteralPath $p -Stream *); if(@($streams | Where-Object {$_.Stream -ne ':$DATA'}).Count -ne 0){throw 'ADS'}} }",
        &[p.as_os_str()],
    )?;
    Ok(())
}
fn allowed_name(name: &str) -> bool {
    matches!(
        name,
        "SecureVault.exe"
            | "securevault-update.exe"
            | "securevault.png"
            | "LICENSE"
            | "LICENSE.Tree-sitter-0.24.7"
            | "UPDATER_NOTICES.txt"
    ) || (name.starts_with("THIRD_PARTY_NOTICES") && name.ends_with(".txt"))
}
pub(super) fn stage(
    _a: &Artifact,
    source: &Path,
    _i: &InstallIdentity,
    tx: &Path,
) -> Result<PathBuf, UpdateError> {
    for f in &_a.files {
        let name = f
            .path
            .strip_prefix("SecureVault")
            .map_err(|_| UpdateError::Scope)?;
        if name.components().count() != 1
            || !allowed_name(name.to_str().ok_or(UpdateError::Scope)?)
            || f.executable != (name.extension() == Some(std::ffi::OsStr::new("exe")))
        {
            return Err(UpdateError::Scope);
        }
    }
    let script = tx.join("extract-windows.ps1");
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&script)
        .map_err(|_| UpdateError::Install)?;
    use std::io::Write;
    file.write_all(include_bytes!("extract-windows.ps1"))
        .and_then(|_| file.sync_all())
        .map_err(|_| UpdateError::Install)?;
    // PowerShell は書き込みハンドルが残っているスクリプトを開けない。
    // PowerShell không mở được script khi handle ghi vẫn còn giữ.
    drop(file);
    let destination = tx.join("payload");
    fs::create_dir(&destination).map_err(|_| UpdateError::Install)?;
    let status = Command::new(powershell()?)
        .creation_flags(CREATE_NO_WINDOW.0)
        .args(["-NoProfile", "-NonInteractive", "-File"])
        .arg(&script)
        .arg("-Archive")
        .arg(source)
        .arg("-Destination")
        .arg(&destination)
        .arg("-Limit")
        .arg(_a.unpacked_size.to_string())
        .status()
        .map_err(|_| UpdateError::Install)?;
    if !status.success() {
        return Err(UpdateError::Install);
    }
    Ok(destination.join("SecureVault"))
}
fn replace(target: &Path, new: &Path, backup: Option<&Path>) -> Result<(), UpdateError> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReplaceFileW(
            target: *const u16,
            new: *const u16,
            backup: *const u16,
            flags: u32,
            exclude: *mut core::ffi::c_void,
            reserved: *mut core::ffi::c_void,
        ) -> i32;
    }
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let t = wide(target);
    let n = wide(new);
    let b = backup.map(wide);
    if unsafe {
        ReplaceFileW(
            t.as_ptr(),
            n.as_ptr(),
            b.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(UpdateError::RecoveryRequired);
    }
    Ok(())
}
fn files(dir: &Path) -> Result<Vec<PathBuf>, UpdateError> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).map_err(|_| UpdateError::Scope)? {
        let p = e.map_err(|_| UpdateError::Scope)?.path();
        safe_acl(&p)?;
        if !p.is_file() {
            return Err(UpdateError::Scope);
        }
        out.push(p)
    }
    out.sort_by_key(|p| p.file_name() == Some(std::ffi::OsStr::new("SecureVault.exe")));
    Ok(out)
}
fn copy_new(from: &Path, to: &Path) -> Result<(), UpdateError> {
    let mut input = fs::File::open(from).map_err(|_| UpdateError::Install)?;
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .map_err(|_| UpdateError::Install)?;
    std::io::copy(&mut input, &mut output)
        .and_then(|_| output.sync_all())
        .map_err(|_| UpdateError::RecoveryRequired)?;
    Ok(())
}
fn move_new(from: &Path, to: &Path) -> Result<(), UpdateError> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(from: *const u16, to: *const u16) -> i32;
    }
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let f = wide(from);
    let t = wide(to);
    if unsafe { MoveFileW(f.as_ptr(), t.as_ptr()) } == 0 {
        return Err(UpdateError::RecoveryRequired);
    }
    Ok(())
}
pub(super) fn prepare_backup(
    i: &InstallIdentity,
    staged: &Path,
    backup: &Path,
) -> Result<(), UpdateError> {
    fs::create_dir(backup).map_err(|_| UpdateError::Install)?;
    let old = backup.join("old");
    let displaced = backup.join("displaced");
    fs::create_dir(&old)
        .and_then(|_| fs::create_dir(&displaced))
        .map_err(|_| UpdateError::Install)?;
    let mut inventory = serde_json::Map::new();
    if i.installed.is_some() {
        for p in files(&i.install_path)? {
            let name = p.file_name().ok_or(UpdateError::Scope)?;
            copy_new(&p, &old.join(name))?;
            inventory.insert(name.to_str().ok_or(UpdateError::Scope)?.into(),serde_json::json!({"old":super::identity::hex(&super::identity::hash(&p)?),"new":null}));
        }
    }
    let payload = files(staged)?;
    for p in &payload {
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(UpdateError::Scope)?;
        if !allowed_name(name) {
            return Err(UpdateError::Scope);
        }
    }
    for p in &payload {
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or(UpdateError::Scope)?;
        inventory
            .entry(name.to_owned())
            .or_insert(serde_json::json!({"old":null,"new":null}))["new"] =
            serde_json::json!(super::identity::hex(&super::identity::hash(p)?));
    }
    let mut journal = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(backup.join("inventory.json"))
        .map_err(|_| UpdateError::Install)?;
    use std::io::Write;
    journal
        .write_all(&serde_json::to_vec(&inventory).map_err(|_| UpdateError::Install)?)
        .and_then(|_| journal.sync_all())
        .map_err(|_| UpdateError::Install)?;
    Ok(())
}
pub(super) fn commit(i: &InstallIdentity, staged: &Path, backup: &Path) -> Result<(), UpdateError> {
    let bytes =
        fs::read(backup.join("inventory.json")).map_err(|_| UpdateError::RecoveryRequired)?;
    let value = crate::update::manifest::parse_json(&bytes)?;
    let inventory = value.as_object().ok_or(UpdateError::RecoveryRequired)?;
    let displaced = backup.join("displaced");
    let payload = files(staged)?;
    if i.installed.is_none() {
        fs::create_dir(&i.install_path).map_err(|_| UpdateError::Install)?;
    }
    if i.installed.is_some() {
        for (name, entry) in inventory {
            if entry["new"].is_null() {
                let target = i.install_path.join(name);
                if super::identity::hex(&super::identity::hash(&target)?)
                    != entry["old"].as_str().ok_or(UpdateError::RecoveryRequired)?
                {
                    return Err(UpdateError::RecoveryRequired);
                }
                fs::remove_file(target).map_err(|_| UpdateError::RecoveryRequired)?;
            }
        }
    }
    for p in payload {
        let name = p.file_name().ok_or(UpdateError::Scope)?;
        let target = i.install_path.join(name);
        if target.exists() {
            replace(&target, &p, Some(&displaced.join(name)))?;
        } else {
            move_new(&p, &target)?;
        }
    }
    Ok(())
}
pub(super) fn rollback(
    i: &InstallIdentity,
    _staged: &Path,
    backup: &Path,
) -> Result<(), UpdateError> {
    let bytes =
        fs::read(backup.join("inventory.json")).map_err(|_| UpdateError::RecoveryRequired)?;
    if bytes.len() > 65536 {
        return Err(UpdateError::RecoveryRequired);
    }
    let v = crate::update::manifest::parse_json(&bytes)?;
    let map = v.as_object().ok_or(UpdateError::RecoveryRequired)?;
    for name in map.keys() {
        if name.contains(['/', '\\', ':']) || name == "." || name == ".." {
            return Err(UpdateError::RecoveryRequired);
        }
    }
    let old = backup.join("old");
    if i.install_path.exists() {
        for p in files(&i.install_path)? {
            if !map.contains_key(
                p.file_name()
                    .and_then(|n| n.to_str())
                    .ok_or(UpdateError::RecoveryRequired)?,
            ) {
                return Err(UpdateError::RecoveryRequired);
            }
        }
    }
    for (name, entry) in map {
        if let Some(h) = entry["old"].as_str() {
            if super::identity::hex(&super::identity::hash(&old.join(name))?) != h {
                return Err(UpdateError::RecoveryRequired);
            }
        }
    }
    if let Some(h) = i.executable_sha256 {
        if super::identity::hash(&old.join("SecureVault.exe"))? != h {
            return Err(UpdateError::RecoveryRequired);
        }
    }
    let mut names: Vec<_> = map.keys().collect();
    names.sort_by_key(|n| n.as_str() == "SecureVault.exe");
    for name in names {
        let entry = &map[name];
        let target = i.install_path.join(name);
        let saved = old.join(name);
        let current = if target.exists() {
            Some(super::identity::hex(&super::identity::hash(&target)?))
        } else {
            None
        };
        let before = entry["old"].as_str();
        let after = entry["new"].as_str();
        if current.as_deref() == before {
            continue;
        }
        if current.is_some() && current.as_deref() != after {
            return Err(UpdateError::RecoveryRequired);
        }
        if let Some(before) = before {
            if super::identity::hex(&super::identity::hash(&saved)?) != before {
                return Err(UpdateError::RecoveryRequired);
            }
            let restore = backup.join(format!("restore-{name}"));
            if restore.exists() {
                if super::identity::hex(&super::identity::hash(&restore)?) != before {
                    return Err(UpdateError::RecoveryRequired);
                }
            } else {
                copy_new(&saved, &restore)?;
            }
            if target.exists() {
                replace(&target, &restore, None)?;
            } else {
                move_new(&restore, &target)?;
            }
        } else if current.is_some() {
            fs::remove_file(&target).map_err(|_| UpdateError::RecoveryRequired)?;
        }
    }
    if i.installed.is_none()
        && i.install_path
            .try_exists()
            .map_err(|_| UpdateError::RecoveryRequired)?
    {
        fs::remove_dir(&i.install_path).map_err(|_| UpdateError::RecoveryRequired)?;
    }
    Ok(())
}
#[repr(C)]
#[derive(Default)]
struct FileTime {
    low: u32,
    high: u32,
}
type Handle = *mut core::ffi::c_void;
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> Handle;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn GetProcessTimes(
        process: Handle,
        creation: *mut FileTime,
        exit: *mut FileTime,
        kernel: *mut FileTime,
        user: *mut FileTime,
    ) -> i32;
    fn WaitForSingleObject(handle: Handle, millis: u32) -> u32;
    fn CloseHandle(handle: Handle) -> i32;
    fn GetLastError() -> u32;
}
fn creation(handle: Handle) -> Result<u64, UpdateError> {
    let (mut c, mut e, mut k, mut u) = (
        FileTime::default(),
        FileTime::default(),
        FileTime::default(),
        FileTime::default(),
    );
    if unsafe { GetProcessTimes(handle, &mut c, &mut e, &mut k, &mut u) } == 0 {
        return Err(UpdateError::Running);
    }
    Ok(((c.high as u64) << 32) | c.low as u64)
}
pub(super) fn parent_start_time() -> Result<u64, UpdateError> {
    creation(unsafe { GetCurrentProcess() })
}
pub(super) fn wait_for_parent(pid: u32, created: u64) -> Result<(), UpdateError> {
    let handle = unsafe { OpenProcess(0x00100000 | 0x1000, 0, pid) };
    if handle.is_null() {
        return if unsafe { GetLastError() } == 87 {
            Ok(())
        } else {
            Err(UpdateError::Running)
        };
    }
    let result = (|| {
        if creation(handle)? != created {
            return Err(UpdateError::Running);
        }
        if unsafe { WaitForSingleObject(handle, u32::MAX) } != 0 {
            return Err(UpdateError::Running);
        }
        Ok(())
    })();
    unsafe { CloseHandle(handle) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::install::PackageKind;
    use crate::update::{InstalledRelease, ProductLine};

    fn private_fixture(name: &str) -> PathBuf {
        use ring::rand::SecureRandom;
        let mut nonce = [0; 8];
        ring::rand::SystemRandom::new().fill(&mut nonce).unwrap();
        let path = std::env::temp_dir().join(format!("{name}-{:016x}", u64::from_ne_bytes(nonce)));
        fs::create_dir(&path).unwrap();
        // 一時フォルダーが共有ドライブ上でも、本番と同じ非共有 ACL を継承させる。
        // Fixture kế thừa ACL riêng như bản cài thật dù thư mục tạm nằm trên ổ dùng chung.
        ps(
            "& { param($p) $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User; $acl=New-Object Security.AccessControl.DirectorySecurity; $acl.SetOwner($sid); $acl.SetAccessRuleProtection($true,$false); foreach($id in @($sid.Value,'S-1-5-18','S-1-5-32-544')) { $rule=New-Object Security.AccessControl.FileSystemAccessRule([Security.Principal.SecurityIdentifier]$id,'FullControl','ContainerInherit,ObjectInherit','None','Allow'); $acl.AddAccessRule($rule) }; Set-Acl -LiteralPath $p -AclObject $acl }",
            &[path.as_os_str()],
        ).unwrap();
        path
    }
    #[test]
    fn exe_last_replace_and_restore_full_tree() {
        let d = private_fixture("sv-win-replace");
        let target = d.join("installed");
        let staged = d.join("staged");
        fs::create_dir(&target).unwrap();
        fs::create_dir(&staged).unwrap();
        fs::write(target.join("SecureVault.exe"), b"old-exe").unwrap();
        fs::write(target.join("LICENSE"), b"old-notice").unwrap();
        fs::write(staged.join("SecureVault.exe"), b"new-exe").unwrap();
        fs::write(staged.join("LICENSE"), b"new-notice").unwrap();
        let i = InstallIdentity {
            config_dir: d.clone(),
            install_path: target.clone(),
            target: "x86_64-pc-windows-msvc".into(),
            owner: owner().unwrap(),
            package: PackageKind::WindowsZip,
            installed: Some(InstalledRelease {
                product_line: ProductLine::R1,
                version: semver::Version::parse("0.1.0-beta.2").unwrap(),
                settings_schema: 1,
                vault_format: None,
                updater_protocol: 1,
            }),
            executable_sha256: Some(
                super::super::identity::hash(&target.join("SecureVault.exe")).unwrap(),
            ),
        };
        let backup = d.join("backup");
        let invalid = staged.join("unexpected.dll");
        fs::write(&invalid, b"not allowed").unwrap();
        let failed_backup = d.join("failed-backup");
        assert!(prepare_backup(&i, &staged, &failed_backup).is_err());
        assert!(!failed_backup.join("inventory.json").exists());
        assert_eq!(
            fs::read(target.join("SecureVault.exe")).unwrap(),
            b"old-exe"
        );
        assert_eq!(fs::read(target.join("LICENSE")).unwrap(), b"old-notice");
        fs::remove_file(invalid).unwrap();
        prepare_backup(&i, &staged, &backup).unwrap();
        commit(&i, &staged, &backup).unwrap();
        assert_eq!(
            fs::read(target.join("SecureVault.exe")).unwrap(),
            b"new-exe"
        );
        assert_eq!(fs::read(target.join("LICENSE")).unwrap(), b"new-notice");
        rollback(&i, &staged, &backup).unwrap();
        assert_eq!(
            fs::read(target.join("SecureVault.exe")).unwrap(),
            b"old-exe"
        );
        assert_eq!(fs::read(target.join("LICENSE")).unwrap(), b"old-notice");
        fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn fresh_install_with_updater_notice_rolls_back_to_absent_target() {
        let d = private_fixture("sv-win-fresh");
        let staged = d.join("staged");
        fs::create_dir(&staged).unwrap();
        fs::write(staged.join("SecureVault.exe"), b"new-exe").unwrap();
        fs::write(staged.join("UPDATER_NOTICES.txt"), b"synthetic-notice").unwrap();
        let i = InstallIdentity {
            config_dir: d.clone(),
            install_path: d.join("installed"),
            target: "x86_64-pc-windows-msvc".into(),
            owner: owner().unwrap(),
            package: PackageKind::WindowsZip,
            installed: None,
            executable_sha256: None,
        };
        let backup = d.join("backup");
        prepare_backup(&i, &staged, &backup).unwrap();
        commit(&i, &staged, &backup).unwrap();
        assert_eq!(
            fs::read(i.install_path.join("UPDATER_NOTICES.txt")).unwrap(),
            b"synthetic-notice"
        );
        rollback(&i, &staged, &backup).unwrap();
        assert!(!i.install_path.exists());
        rollback(&i, &staged, &backup).unwrap();
        assert!(!i.install_path.exists());
        fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn hardlink_alias_cannot_authorize_replacement() {
        let d = private_fixture("sv-win-links");
        let file = d.join("payload");
        fs::write(&file, b"synthetic").unwrap();
        safe_acl(&file).unwrap();
        let alias = d.join("alias");
        fs::hard_link(&file, &alias).unwrap();
        assert_eq!(safe_acl(&file), Err(UpdateError::Scope));
        assert_eq!(safe_acl(&alias), Err(UpdateError::Scope));
        fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn native_private_paths_keep_their_scope_after_canonicalization() {
        let d = local_app_data().unwrap().join(format!(
            "SecureVaultAclFixture-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&d).unwrap();
        let file = d.join("synthetic");
        fs::write(&file, b"synthetic").unwrap();
        let regular = super::super::identity::safe_path(&file, false);
        let canonical = super::super::identity::safe_path(&file.canonicalize().unwrap(), false);
        fs::remove_dir_all(d).unwrap();
        assert_eq!(regular, Ok(()));
        assert_eq!(canonical, Ok(()));
    }
    #[test]
    fn null_dacl_never_authorizes_a_private_installation() {
        use windows::Win32::Security::{
            Authorization::{SE_FILE_OBJECT, SetNamedSecurityInfoW},
            DACL_SECURITY_INFORMATION,
        };
        let d = private_fixture("sv-win-null-dacl");
        safe_acl(&d).unwrap();
        let wide: Vec<u16> = d.as_os_str().encode_wide().chain(Some(0)).collect();
        let changed = unsafe {
            SetNamedSecurityInfoW(
                windows::core::PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                None,
                None,
            )
        };
        assert_eq!(changed.0, 0);
        let result = safe_acl(&d);
        fs::remove_dir_all(d).unwrap();
        assert_eq!(result, Err(UpdateError::Scope));
    }
    #[test]
    fn powershell_roundtrips_unicode_paths_and_output() {
        let d = private_fixture("sv-win-unicode");
        let file = d.join("café-日本語-tiếng Việt");
        fs::write(&file, b"synthetic").unwrap();
        let value = ps(
            "& { param($p) if(!(Test-Path -LiteralPath $p)){throw 'missing'}; [IO.Path]::GetFileName($p) }",
            &[file.as_os_str()],
        )
        .unwrap();
        assert_eq!(value, "café-日本語-tiếng Việt");
        safe_acl(&file).unwrap();
        fs::remove_dir_all(d).unwrap();
    }
}
