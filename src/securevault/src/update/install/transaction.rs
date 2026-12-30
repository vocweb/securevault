use super::*;
use crate::{
    local::installation::{self, DraftPolicy},
    update::{self, Artifact, ProductLine, Release, UpdateState},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const LIMIT: u64 = 512 * 1024;
fn failure<T>(_: T) -> UpdateError {
    UpdateError::RecoveryRequired
}
fn now() -> Result<u64, UpdateError> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(failure)?
        .as_secs())
}
fn state_path(config: &Path) -> PathBuf {
    config.join("update-state.json")
}
fn config_scope(config: &Path) -> Result<(), UpdateError> {
    let expected = crate::paths::config_file().ok_or(UpdateError::Scope)?;
    let expected = expected.parent().ok_or(UpdateError::Scope)?;
    if !config.try_exists().map_err(failure)? {
        if config != expected {
            return Err(UpdateError::Scope);
        }
        return super::identity::safe_path(config, true);
    }
    if super::identity::canonical_missing(config)? != super::identity::canonical_missing(expected)?
        || super::identity::canonical_missing(config)? != config
    {
        return Err(UpdateError::Scope);
    }
    super::identity::safe_path(config, false)
}
fn private(path: &Path, directory: bool) -> Result<(), UpdateError> {
    let m = path.symlink_metadata().map_err(failure)?;
    if m.file_type().is_symlink() || (directory && !m.is_dir()) || (!directory && !m.is_file()) {
        return Err(UpdateError::Scope);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o077 != 0
            || (!directory && m.nlink() != 1)
        {
            return Err(UpdateError::Scope);
        }
    }
    #[cfg(windows)]
    {
        super::identity::safe_path(path, false)?;
    }
    Ok(())
}
fn open_new(path: &Path) -> Result<File, UpdateError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(failure)
}
fn sync_dir(path: &Path) -> Result<(), UpdateError> {
    #[cfg(unix)]
    {
        File::open(path)
            .and_then(|f| f.sync_all())
            .map_err(failure)?;
    }
    #[cfg(windows)]
    {
        let _ = path;
    }
    Ok(())
}
fn sync_payload(path: &Path) -> Result<(), UpdateError> {
    let metadata = fs::symlink_metadata(path).map_err(failure)?;
    if metadata.is_file() {
        let mut options = OpenOptions::new();
        options.read(true);
        // Windows の FlushFileBuffers は書き込み可能なハンドルを必要とする。
        // FlushFileBuffers trên Windows yêu cầu handle có quyền ghi.
        #[cfg(windows)]
        options.write(true);
        options
            .open(path)
            .and_then(|f| f.sync_all())
            .map_err(failure)?;
    } else if metadata.is_dir() {
        for entry in fs::read_dir(path).map_err(failure)? {
            sync_payload(&entry.map_err(failure)?.path())?;
        }
        sync_dir(path)?;
    } else {
        return Err(UpdateError::Scope);
    }
    Ok(())
}
fn bounded(path: &Path) -> Result<Value, UpdateError> {
    private(path, false)?;
    let f = File::open(path).map_err(failure)?;
    if f.metadata().map_err(failure)?.len() > LIMIT {
        return Err(UpdateError::Metadata);
    }
    let mut bytes = Vec::new();
    f.take(LIMIT + 1).read_to_end(&mut bytes).map_err(failure)?;
    if bytes.len() as u64 > LIMIT {
        return Err(UpdateError::Metadata);
    }
    update::manifest::parse_json(&bytes)
}
fn exact(v: &Value, keys: &[&str]) -> Result<(), UpdateError> {
    let m = v.as_object().ok_or(UpdateError::Metadata)?;
    if m.len() != keys.len() || keys.iter().any(|k| !m.contains_key(*k)) {
        return Err(UpdateError::Metadata);
    }
    Ok(())
}
fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str, UpdateError> {
    v[k].as_str().ok_or(UpdateError::Metadata)
}
fn durable(path: &Path, v: &Value, replace: bool) -> Result<(), UpdateError> {
    let bytes = serde_json::to_vec(v).map_err(failure)?;
    if bytes.len() as u64 > LIMIT {
        return Err(UpdateError::Metadata);
    }
    let dest = if replace {
        let mut nonce = [0u8; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
            .map_err(failure)?;
        path.with_extension(format!(
            "next-{}",
            nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ))
    } else {
        path.to_owned()
    };
    let mut f = open_new(&dest)?;
    let result = (|| {
        f.write_all(&bytes)
            .and_then(|_| f.sync_all())
            .map_err(failure)?;
        if replace {
            fs::rename(&dest, path).map_err(failure)?;
        }
        sync_dir(path.parent().ok_or(UpdateError::Scope)?)
    })();
    if replace && result.is_err() {
        let _ = fs::remove_file(&dest);
    }
    result
}
fn lock(config: &Path) -> Result<File, UpdateError> {
    config_scope(config)?;
    let path = config.join("updates.lock");
    if !path.try_exists().map_err(failure)? {
        match open_new(&path) {
            Ok(f) => {
                f.sync_all().map_err(failure)?;
            }
            Err(_) if path.try_exists().unwrap_or(false) => {}
            Err(e) => return Err(e),
        }
    }
    private(&path, false)?;
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(failure)?;
    f.try_lock().map_err(|_| UpdateError::Running)?;
    Ok(f)
}
fn request_value(r: &InstallRequest) -> Result<Value, UpdateError> {
    Ok(
        json!({"schema":1,"identity":identity_value(&r.identity)?,"candidate":{"envelope":STANDARD.encode(&r.candidate.envelope),"artifact_path":r.candidate.artifact_path,"product_line":r.candidate.product_line.as_str(),"version":r.candidate.version.to_string(),"automatic":r.candidate.automatic},"intent":match r.intent {InstallIntent::SameLine=>"same-line",InstallIntent::ToR2=>"to-r2"},"transaction_dir":r.transaction_dir,"parent_pid":r.parent_pid,"parent_start":r.parent_start,"restart":r.restart}),
    )
}
fn directory_check(r: &InstallRequest) -> Result<(), UpdateError> {
    super::validate_identity_scope(&r.identity)?;
    let parent = r.identity.install_path.parent().ok_or(UpdateError::Scope)?;
    if r.transaction_dir.parent() != Some(parent)
        || !r
            .transaction_dir
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with(".securevault-update-"))
        || super::identity::canonical_missing(&r.transaction_dir)? != r.transaction_dir
    {
        return Err(UpdateError::Scope);
    }
    private(&r.transaction_dir, true)?;
    let state = UpdateState::load(&state_path(&r.identity.config_dir))?;
    if state.transaction.as_ref() != Some(&r.transaction_dir) {
        return Err(UpdateError::RecoveryRequired);
    }
    Ok(())
}
pub fn read_request(path: &Path) -> Result<InstallRequest, UpdateError> {
    if path.file_name().and_then(|s| s.to_str()) != Some("request.json") {
        return Err(UpdateError::Scope);
    }
    let v = bounded(path)?;
    exact(
        &v,
        &[
            "schema",
            "identity",
            "candidate",
            "intent",
            "transaction_dir",
            "parent_pid",
            "parent_start",
            "restart",
        ],
    )?;
    if v["schema"].as_u64() != Some(1) {
        return Err(UpdateError::Metadata);
    }
    let c = &v["candidate"];
    exact(
        c,
        &[
            "envelope",
            "artifact_path",
            "product_line",
            "version",
            "automatic",
        ],
    )?;
    let r = InstallRequest {
        identity: parse_identity(v["identity"].clone())?,
        candidate: StoredCandidate {
            envelope: STANDARD.decode(text(c, "envelope")?).map_err(failure)?,
            artifact_path: PathBuf::from(text(c, "artifact_path")?),
            product_line: ProductLine::parse(text(c, "product_line")?)?,
            version: text(c, "version")?.parse().map_err(failure)?,
            automatic: c["automatic"].as_bool().ok_or(UpdateError::Metadata)?,
        },
        intent: match text(&v, "intent")? {
            "same-line" => InstallIntent::SameLine,
            "to-r2" => InstallIntent::ToR2,
            _ => return Err(UpdateError::Metadata),
        },
        transaction_dir: PathBuf::from(text(&v, "transaction_dir")?),
        parent_pid: v["parent_pid"]
            .as_u64()
            .and_then(|n| n.try_into().ok())
            .ok_or(UpdateError::Metadata)?,
        parent_start: v["parent_start"].as_u64().ok_or(UpdateError::Metadata)?,
        restart: v["restart"].as_bool().ok_or(UpdateError::Metadata)?,
    };
    if path != r.transaction_dir.join("request.json") || r.candidate.envelope.len() > 256 * 1024 {
        return Err(UpdateError::Scope);
    }
    if v != request_value(&r)? {
        return Err(UpdateError::Metadata);
    }
    directory_check(&r)?;
    Ok(r)
}
pub fn write_request(r: &InstallRequest) -> Result<PathBuf, UpdateError> {
    directory_check(r)?;
    let path = r.transaction_dir.join("request.json");
    let value = request_value(r)?;
    if path.try_exists().map_err(failure)? {
        if bounded(&path)? != value {
            return Err(UpdateError::RecoveryRequired);
        }
    } else {
        durable(&path, &value, false)?;
    }
    Ok(path)
}
fn verified(r: &InstallRequest) -> Result<(Release, Artifact), UpdateError> {
    verified_at(r, now()?)
}
fn verified_history(r: &InstallRequest) -> Result<(Release, Artifact), UpdateError> {
    let envelope = update::manifest::parse_json(&r.candidate.envelope)?;
    let payload = STANDARD
        .decode(envelope["payload"].as_str().ok_or(UpdateError::Metadata)?)
        .map_err(failure)?;
    let payload = update::manifest::parse_json(&payload)?;
    verified_at(
        r,
        payload["issued_unix"]
            .as_u64()
            .ok_or(UpdateError::Metadata)?,
    )
}
fn verified_at(r: &InstallRequest, clock: u64) -> Result<(Release, Artifact), UpdateError> {
    let state = UpdateState::load(&state_path(&r.identity.config_dir))?;
    let key: &[u8; 32] = include_bytes!("../../../assets/updates/beta.pub");
    let feed = update::verify_feed(&r.candidate.envelope, key, clock, state.accepted.as_ref())?;
    let release = feed
        .releases
        .into_iter()
        .find(|v| v.product_line == r.candidate.product_line && v.version == r.candidate.version)
        .ok_or(UpdateError::Incompatible)?;
    if release.updater_protocol != update::UPDATER_PROTOCOL {
        return Err(UpdateError::Incompatible);
    }
    match (&r.identity.installed, r.intent) {
        (Some(old), InstallIntent::SameLine)
            if old.product_line == release.product_line
                && old.version < release.version
                && old.settings_schema == release.settings_schema
                && old.vault_format == release.vault_format => {}
        (Some(old), InstallIntent::ToR2)
            if old.product_line == ProductLine::R1 && release.product_line == ProductLine::R2 => {}
        (None, InstallIntent::SameLine) if release.product_line == update::PRODUCT_LINE => {}
        _ => return Err(UpdateError::Incompatible),
    }
    let artifact = release
        .targets
        .get(&r.identity.target)
        .ok_or(UpdateError::Incompatible)?
        .clone();
    if update::hash_file(&r.candidate.artifact_path)? != (artifact.sha256, artifact.size) {
        return Err(UpdateError::Download);
    }
    Ok((release, artifact))
}
fn journal(r: &InstallRequest) -> Result<Value, UpdateError> {
    directory_check(r)?;
    let j = bounded(&r.transaction_dir.join("journal.json"))?;
    exact(
        &j,
        &[
            "schema", "request", "staged", "backup", "phase", "old_hash", "new_hash",
        ],
    )?;
    if j["schema"] != 1 || j["request"] != request_value(r)? {
        return Err(UpdateError::RecoveryRequired);
    }
    if j["old_hash"]
        != json!(
            r.identity
                .executable_sha256
                .map(|h| update::encode_hash(&h))
        )
    {
        return Err(UpdateError::RecoveryRequired);
    }
    update::decode_hash(text(&j, "new_hash")?)?;
    for k in ["staged", "backup"] {
        let p = Path::new(text(&j, k)?);
        if !p.starts_with(&r.transaction_dir)
            || p == r.transaction_dir
            || p.components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(UpdateError::Scope);
        }
        super::identity::safe_path(p, true)?;
    }
    let backup = if cfg!(windows) {
        r.transaction_dir.join("backup")
    } else {
        PathBuf::from(text(&j, "staged")?)
    };
    if Path::new(text(&j, "backup")?) != backup {
        return Err(UpdateError::Scope);
    }
    Ok(j)
}
fn save_journal(r: &InstallRequest, j: &Value) -> Result<(), UpdateError> {
    durable(&r.transaction_dir.join("journal.json"), j, true)
}
fn staged_exe(r: &InstallRequest, staged: &Path) -> PathBuf {
    match r.identity.package {
        PackageKind::MacosDmg => staged.join("Contents/MacOS/SecureVault"),
        PackageKind::WindowsZip => staged.join("SecureVault.exe"),
        PackageKind::LinuxAppImage => staged.to_owned(),
    }
}
fn probe(path: &Path, release: &Release, target: &str) -> Result<(), UpdateError> {
    let output = Command::new(path)
        .arg("--update-probe")
        .output()
        .map_err(|_| UpdateError::Install)?;
    if !output.status.success() || output.stdout.len() > 4096 {
        return Err(UpdateError::Install);
    }
    let v = update::manifest::parse_json(&output.stdout)?;
    if v != json!({"updater_protocol":release.updater_protocol,"product_line":release.product_line.as_str(),"version":release.version.to_string(),"settings_schema":release.settings_schema,"vault_format":release.vault_format,"target":target})
    {
        return Err(UpdateError::Incompatible);
    }
    Ok(())
}
fn create_managed_parent(install: &Path) -> Result<(), UpdateError> {
    if install != super::identity::managed_install_path()? {
        return Err(UpdateError::Scope);
    }
    fn create(path: &Path) -> Result<(), UpdateError> {
        super::identity::safe_path(path, true)?;
        if !path.try_exists().map_err(failure)? {
            create(path.parent().ok_or(UpdateError::Scope)?)?;
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let mut builder = builder;
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(path).map_err(failure)?;
        }
        super::identity::safe_path(path, false)?;
        if !path.is_dir() {
            return Err(UpdateError::Scope);
        }
        Ok(())
    }
    create(install.parent().ok_or(UpdateError::Scope)?)
}

pub fn prepare_install(
    config_dir: &Path,
    candidate: &StoredCandidate,
    intent: InstallIntent,
    restart: bool,
) -> Result<InstallRequest, UpdateError> {
    let key: &[u8; 32] = include_bytes!("../../../assets/updates/beta.pub");
    config_scope(config_dir)?;
    let mut state = UpdateState::load(&state_path(config_dir))?;
    let feed = update::verify_feed(&candidate.envelope, key, now()?, state.accepted.as_ref())?;
    let identity = bootstrap_identity(config_dir, &feed)?;
    if !config_dir.try_exists().map_err(failure)? {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(config_dir).map_err(failure)?;
    }
    let _lock = lock(config_dir)?;
    state = UpdateState::load(&state_path(config_dir))?;
    if state.transaction.is_some() {
        return Err(UpdateError::RecoveryRequired);
    }
    let parent = identity
        .install_path
        .parent()
        .ok_or(UpdateError::Scope)?
        .to_owned();
    create_managed_parent(&identity.install_path)?;
    let mut random = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random)
        .map_err(failure)?;
    let name = random
        .iter()
        .map(|n| format!("{n:02x}"))
        .collect::<String>();
    let transaction_dir = parent.join(format!(".securevault-update-{name}"));
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let mut builder = builder;
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&transaction_dir).map_err(failure)?;
    let r = InstallRequest {
        identity,
        candidate: candidate.clone(),
        intent,
        transaction_dir,
        parent_pid: std::process::id(),
        parent_start: super::parent_start_time()?,
        restart,
    };
    let (_, artifact) = verified(&r)?;
    let staged = stage_artifact(
        &artifact,
        &candidate.artifact_path,
        &r.identity,
        &r.transaction_dir,
    )?;
    sync_payload(&staged)?;
    verify_staged(&staged, &artifact, &r.identity)?;
    let new_hash = update::hash_file(&staged_exe(&r, &staged))?.0;
    let backup = if cfg!(windows) {
        r.transaction_dir.join("backup")
    } else {
        staged.clone()
    };
    let j = json!({"schema":1,"request":request_value(&r)?,"staged":staged,"backup":backup,"phase":"prepared","old_hash":r.identity.executable_sha256.map(|h|update::encode_hash(&h)),"new_hash":update::encode_hash(&new_hash)});
    durable(&r.transaction_dir.join("journal.json"), &j, false)?;
    durable(
        &r.transaction_dir.join("request.json"),
        &request_value(&r)?,
        false,
    )?;
    state.accepted = Some(update::AcceptedFeed {
        sequence: feed.sequence,
        payload_sha256: feed.payload_sha256,
    });
    state.candidate = Some(candidate.clone());
    state.transaction = Some(r.transaction_dir.clone());
    state.save(&state_path(config_dir))?;
    write_request(&r)?;
    sync_dir(&parent)?;
    Ok(r)
}
fn check_old(r: &InstallRequest) -> Result<(), UpdateError> {
    let exe = installed_executable(&r.identity);
    match r.identity.executable_sha256 {
        Some(h) if update::hash_file(&exe)?.0 == h => Ok(()),
        None if !exe.try_exists().map_err(failure)? => Ok(()),
        _ => Err(UpdateError::Scope),
    }
}
fn recovery_policy(intent: InstallIntent, phase: &str) -> Result<DraftPolicy, UpdateError> {
    match phase {
        "prepared" | "rolled_back" => Ok(DraftPolicy::Preserve),
        "committing" | "uncertain" | "committed" => Ok(match intent {
            InstallIntent::SameLine => DraftPolicy::Preserve,
            InstallIntent::ToR2 => DraftPolicy::RequireEmpty,
        }),
        _ => Err(UpdateError::RecoveryRequired),
    }
}

fn with_gate<T>(
    r: &InstallRequest,
    action: impl FnOnce() -> Result<T, UpdateError>,
) -> Result<T, UpdateError> {
    let policy = match r.intent {
        InstallIntent::SameLine => DraftPolicy::Preserve,
        InstallIntent::ToR2 => DraftPolicy::RequireEmpty,
    };
    with_draft_gate(r, policy, action)
}

fn with_draft_gate<T>(
    r: &InstallRequest,
    policy: DraftPolicy,
    action: impl FnOnce() -> Result<T, UpdateError>,
) -> Result<T, UpdateError> {
    let drafts = r.identity.config_dir.join("drafts");
    if r.identity.installed.is_none() && !drafts.try_exists().map_err(failure)? {
        validate_identity(&r.identity)?;
        for entry in fs::read_dir(&r.identity.config_dir).map_err(failure)? {
            let entry = entry.map_err(failure)?;
            if !matches!(
                entry.file_name().to_str(),
                Some("updates.lock" | "update-state.json" | "updates.json")
            ) {
                return Err(UpdateError::Scope);
            }
        }
        let b = fs::DirBuilder::new();
        #[cfg(unix)]
        let mut b = b;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(&drafts).map_err(failure)?;
        for n in ["startup.lock", "active.lock"] {
            open_new(&drafts.join(n))?.sync_all().map_err(failure)?;
        }
        sync_dir(&drafts)?;
    }
    let mut result = None;
    let io = installation::replace_for_user(
        &drafts,
        policy,
        || Ok(()),
        || {
            result = Some(action());
            Ok(())
        },
    );
    io.map_err(|e| match e.kind() {
        std::io::ErrorKind::WouldBlock => UpdateError::Running,
        std::io::ErrorKind::Interrupted => UpdateError::Interrupted,
        std::io::ErrorKind::InvalidData => UpdateError::Drafts,
        _ => UpdateError::RecoveryRequired,
    })?;
    result.ok_or(UpdateError::RecoveryRequired)?
}
pub fn install_verified(r: &InstallRequest) -> Result<InstallReceipt, UpdateError> {
    directory_check(r)?;
    let _lock = lock(&r.identity.config_dir)?;
    let mut j = journal(r)?;
    if j["phase"] != "prepared" {
        return Err(UpdateError::RecoveryRequired);
    }
    let (release, artifact) = verified(r)?;
    let staged = PathBuf::from(text(&j, "staged")?);
    let backup = PathBuf::from(text(&j, "backup")?);
    verify_staged(&staged, &artifact, &r.identity)?;
    check_old(r)?;
    wait_for_parent(r.parent_pid, r.parent_start)?;
    if update::encode_hash(&update::hash_file(&staged_exe(r, &staged))?.0) != text(&j, "new_hash")?
    {
        return Err(UpdateError::RecoveryRequired);
    }
    with_gate(r, || {
        check_old(r)?;
        verify_staged(&staged, &artifact, &r.identity)?;
        #[cfg(windows)]
        super::windows::prepare_backup(&r.identity, &staged, &backup)?;
        j["phase"] = json!("committing");
        save_journal(r, &j)?;
        sync_payload(&staged)?;
        let committed = commit_payload(&r.identity, &staged, &backup)
            .and_then(|_| sync_dir(r.identity.install_path.parent().ok_or(UpdateError::Scope)?));
        let finish = committed.and_then(|_| {
            verify_staged(&r.identity.install_path, &artifact, &r.identity)?;
            probe(
                &installed_executable(&r.identity),
                &release,
                &r.identity.target,
            )
        });
        if let Err(error) = finish {
            rollback_checked(r, &mut j, &staged, &backup)?;
            return Err(error);
        }
        let mut identity = r.identity.clone();
        identity.installed = Some(InstalledRelease {
            product_line: release.product_line,
            version: release.version.clone(),
            settings_schema: release.settings_schema,
            vault_format: release.vault_format,
            updater_protocol: release.updater_protocol,
        });
        identity.executable_sha256 = Some(update::hash_file(&installed_executable(&identity))?.0);
        save_identity(&identity)?;
        j["phase"] = json!("committed");
        save_journal(r, &j)?;
        Ok(InstallReceipt {
            installed: identity.installed.ok_or(UpdateError::Install)?,
            install_path: identity.install_path,
            restart: r.restart,
        })
    })
}
fn rollback_checked(
    r: &InstallRequest,
    j: &mut Value,
    staged: &Path,
    backup: &Path,
) -> Result<(), UpdateError> {
    #[cfg(unix)]
    let current = update::hash_file(&installed_executable(&r.identity))
        .ok()
        .map(|v| update::encode_hash(&v.0));
    #[cfg(windows)]
    {
        rollback_payload(&r.identity, staged, backup)?;
    }
    #[cfg(unix)]
    {
        if current.as_deref() != j["old_hash"].as_str() {
            if current.as_deref() != j["new_hash"].as_str() {
                j["phase"] = json!("uncertain");
                save_journal(r, j)?;
                return Err(UpdateError::RecoveryRequired);
            }
            if let Some(old) = r.identity.executable_sha256 {
                if update::hash_file(&staged_exe(r, staged))?.0 != old {
                    return Err(UpdateError::RecoveryRequired);
                }
            }
            rollback_payload(&r.identity, staged, backup)?;
        }
    }
    check_old(r)?;
    if r.identity.installed.is_some() {
        save_identity(&r.identity)?;
    }
    j["phase"] = json!("rolled_back");
    save_journal(r, j)?;
    Ok(())
}
pub fn recover_pending(config_dir: &Path) -> Result<(), UpdateError> {
    config_scope(config_dir)?;
    let state = UpdateState::load(&state_path(config_dir))?;
    let Some(dir) = state.transaction else {
        return Ok(());
    };
    let r = read_request(&dir.join("request.json"))?;
    if r.identity.config_dir != config_dir {
        return Err(UpdateError::Scope);
    }
    let _lock = lock(config_dir)?;
    let mut j = journal(&r)?;
    verified_history(&r)?;
    let staged = PathBuf::from(text(&j, "staged")?);
    let backup = PathBuf::from(text(&j, "backup")?);
    let policy = recovery_policy(r.intent, text(&j, "phase")?)?;
    with_draft_gate(&r, policy, || {
        match text(&j, "phase")? {
            "prepared" => {
                check_old(&r)?;
                j["phase"] = json!("rolled_back");
                save_journal(&r, &j)?;
                let (_, artifact) = verified_history(&r)?;
                super::platform::cleanup_staged(&staged, &artifact)?;
            }
            "committing" | "uncertain" => {
                rollback_checked(&r, &mut j, &staged, &backup)?;
            }
            "rolled_back" => {
                check_old(&r)?;
                let (_, artifact) = verified_history(&r)?;
                super::platform::cleanup_staged(&staged, &artifact)?;
            }
            "committed" => {
                let (release, artifact) = verified_history(&r)?;
                verify_staged(&r.identity.install_path, &artifact, &r.identity)?;
                probe(
                    &installed_executable(&r.identity),
                    &release,
                    &r.identity.target,
                )?;
            }
            _ => return Err(UpdateError::RecoveryRequired),
        }
        let mut state = UpdateState::load(&state_path(config_dir))?;
        if j["phase"] == "committed" {
            state.candidate = None;
        }
        if j["phase"] == "rolled_back" && r.identity.installed.is_none() {
            save_identity(&r.identity)?;
        }
        state.transaction = None;
        state.save(&state_path(config_dir))
    })
}
pub fn startup_preflight(config_dir: &Path) -> Result<(), UpdateError> {
    let file = match File::open(state_path(config_dir)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(UpdateError::RecoveryRequired),
    };
    let metadata = file.metadata().map_err(failure)?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return Err(UpdateError::RecoveryRequired);
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(failure)?;
    if bytes.len() as u64 > LIMIT {
        return Err(UpdateError::RecoveryRequired);
    }
    let value = update::manifest::parse_json(&bytes).map_err(failure)?;
    if value["schema"].as_u64() != Some(1) {
        return Err(UpdateError::RecoveryRequired);
    }
    let dir = match value.get("transaction") {
        Some(Value::Null) => return Ok(()),
        Some(Value::String(path)) if Path::new(path).is_absolute() => PathBuf::from(path),
        _ => return Err(UpdateError::RecoveryRequired),
    };
    config_scope(config_dir)?;
    let request = read_request(&dir.join("request.json"))?;
    if request.identity.config_dir != config_dir {
        return Err(UpdateError::Scope);
    }
    if matches!(
        journal(&request)?["phase"].as_str(),
        Some("committed" | "prepared" | "rolled_back")
    ) {
        return recover_pending(config_dir);
    }
    Err(UpdateError::RecoveryRequired)
}
pub fn cancel_prepared(r: &InstallRequest) -> Result<(), UpdateError> {
    directory_check(r)?;
    let _lock = lock(&r.identity.config_dir)?;
    let mut j = journal(r)?;
    if j["phase"] != "prepared" {
        return Err(UpdateError::RecoveryRequired);
    }
    check_old(r)?;
    let (_, artifact) = verified_history(r)?;
    let staged = PathBuf::from(text(&j, "staged")?);
    j["phase"] = json!("rolled_back");
    save_journal(r, &j)?;
    super::platform::cleanup_staged(&staged, &artifact)?;
    if r.identity.installed.is_none() {
        save_identity(&r.identity)?;
    }
    let mut state = UpdateState::load(&state_path(&r.identity.config_dir))?;
    state.transaction = None;
    state.save(&state_path(&r.identity.config_dir))?;
    for n in ["request.json", "journal.json"] {
        fs::remove_file(r.transaction_dir.join(n)).map_err(failure)?;
    }
    sync_dir(&r.transaction_dir)?;
    Ok(())
}
fn pending_recovery(config: &Path) -> Result<InstallRequest, UpdateError> {
    config_scope(config)?;
    let state = UpdateState::load(&state_path(config))?;
    let transaction = state.transaction.ok_or(UpdateError::RecoveryRequired)?;
    let request = read_request(&transaction.join("request.json"))?;
    if request.identity.config_dir != config {
        return Err(UpdateError::Scope);
    }
    directory_check(&request)?;
    journal(&request)?;
    verified_history(&request)?;
    Ok(request)
}
fn recovery_parent(value: &Value) -> Result<(u32, u64), UpdateError> {
    exact(value, &["schema", "parent_pid", "parent_start"])?;
    if value["schema"].as_u64() != Some(1) {
        return Err(UpdateError::RecoveryRequired);
    }
    let pid = value["parent_pid"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n != 0)
        .ok_or(UpdateError::RecoveryRequired)?;
    let start = value["parent_start"]
        .as_u64()
        .ok_or(UpdateError::RecoveryRequired)?;
    Ok((pid, start))
}
pub fn spawn_recovery(config: &Path) -> Result<(), UpdateError> {
    let _lock = lock(config)?;
    let request = pending_recovery(config)?;
    let helper = request.transaction_dir.join(if cfg!(windows) {
        "securevault-update.exe"
    } else {
        "securevault-update"
    });
    private(&helper, false)?;
    let gate = request.transaction_dir.join("recovery.json");
    if gate.try_exists().map_err(failure)? {
        private(&gate, false)?;
    }
    durable(
        &gate,
        &json!({
            "schema": 1,
            "parent_pid": std::process::id(),
            "parent_start": super::parent_start_time()?
        }),
        true,
    )?;
    let mut command = Command::new(helper);
    command.arg("--recover").arg(config);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(::windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    }
    command.spawn().map_err(|_| UpdateError::Install)?;
    Ok(())
}
pub fn recover_after_parent(config: &Path) -> Result<(), UpdateError> {
    let request = pending_recovery(config)?;
    let gate = request.transaction_dir.join("recovery.json");
    let (pid, start) = recovery_parent(&bounded(&gate)?)?;
    // 実行中の復旧画面自身を置換しないよう、Windows では終了をハンドルで待つ。
    // Trên Windows, chờ handle của màn phục hồi kết thúc trước khi thay tệp đang chạy.
    super::wait_for_parent(pid, start)?;
    recover_pending(config)
}
pub fn spawn_helper(r: &InstallRequest) -> Result<(), UpdateError> {
    directory_check(r)?;
    let _lock = lock(&r.identity.config_dir)?;
    let j = journal(r)?;
    if j["phase"] != "prepared" {
        return Err(UpdateError::RecoveryRequired);
    }
    let (_, artifact) = verified(r)?;
    let staged = PathBuf::from(text(&j, "staged")?);
    verify_staged(&staged, &artifact, &r.identity)?;
    let source = match helper_executable(&r.identity) {
        Ok(p) if r.identity.installed.is_some() => p,
        _ => super::staged_helper(&r.identity, &staged, &artifact, &r.transaction_dir)?,
    };
    super::identity::safe_path(&source, false)?;
    let expected = update::hash_file(&source)?;
    let dest = r.transaction_dir.join(if cfg!(windows) {
        "securevault-update.exe"
    } else {
        "securevault-update"
    });
    let mut output = open_new(&dest)?;
    let mut input = File::open(source).map_err(failure)?;
    std::io::copy(&mut input, &mut output).map_err(failure)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        output
            .set_permissions(fs::Permissions::from_mode(0o700))
            .map_err(failure)?;
    }
    output.sync_all().map_err(failure)?;
    drop(output);
    if update::hash_file(&dest)? != expected {
        return Err(UpdateError::Signature);
    }
    sync_dir(&r.transaction_dir)?;
    let path = write_request(r)?;
    let mut helper = Command::new(dest);
    helper.arg("--request").arg(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        helper.creation_flags(::windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    }
    helper.spawn().map_err(|_| UpdateError::Install)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let mut nonce = [0u8; 16];
            ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce).unwrap();
            let name = nonce.iter().map(|b| format!("{b:02x}")).collect::<String>();
            let p = std::env::temp_dir().join(format!("sv-transaction-{name}"));
            let b = fs::DirBuilder::new();
            #[cfg(unix)]
            let mut b = b;
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                b.mode(0o700);
            }
            b.create(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn durable_journal_preserves_complete_phase_and_hashes() {
        let f = Fixture::new();
        let path = f.0.join("journal.json");
        let old = f.0.join("old");
        let new = f.0.join("new");
        fs::write(&old, b"synthetic old executable").unwrap();
        fs::write(&new, b"synthetic new executable").unwrap();
        sync_payload(&new).unwrap();
        let old_hash = update::encode_hash(&update::hash_file(&old).unwrap().0);
        let new_hash = update::encode_hash(&update::hash_file(&new).unwrap().0);
        let mut j = json!({"phase":"prepared","old_hash":old_hash,"new_hash":new_hash});
        durable(&path, &j, false).unwrap();
        let stale = path.with_extension("next");
        fs::write(&stale, b"interrupted previous write").unwrap();
        j["phase"] = json!("committing");
        durable(&path, &j, true).unwrap();
        assert_eq!(bounded(&path).unwrap(), j);
        assert_eq!(
            update::encode_hash(&update::hash_file(&old).unwrap().0),
            j["old_hash"]
        );
        assert_eq!(
            update::encode_hash(&update::hash_file(&new).unwrap().0),
            j["new_hash"]
        );
        assert_eq!(fs::read(stale).unwrap(), b"interrupted previous write");
    }
    #[test]
    fn immutable_request_cannot_be_overwritten() {
        let f = Fixture::new();
        let p = f.0.join("request.json");
        durable(&p, &json!({"phase":"prepared"}), false).unwrap();
        assert!(durable(&p, &json!({"phase":"committed"}), false).is_err());
        assert_eq!(bounded(&p).unwrap()["phase"], "prepared");
    }
    #[cfg(unix)]
    #[test]
    fn bounded_journal_refuses_symlink_and_hardlink_aliases() {
        let f = Fixture::new();
        let original = f.0.join("original");
        durable(&original, &json!({"phase":"prepared"}), false).unwrap();
        let link = f.0.join("link");
        std::os::unix::fs::symlink(&original, &link).unwrap();
        assert!(bounded(&link).is_err());
        fs::remove_file(&link).unwrap();
        fs::hard_link(&original, &link).unwrap();
        assert!(bounded(&link).is_err());
        assert!(bounded(&original).is_err());
    }
}

#[cfg(all(test, unix))]
mod exchange_tests {
    use super::*;
    #[test]
    fn crash_after_exchange_retains_both_payload_hashes_and_restores_old() {
        let mut nonce = [0u8; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce).unwrap();
        let name = nonce.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let root = std::env::temp_dir().join(format!("sv-exchange-journal-{name}"));
        fs::create_dir(&root).unwrap();
        #[cfg(target_os = "macos")]
        let (target, staged, package) = (
            root.join("SecureVault.app"),
            root.join("staged.app"),
            PackageKind::MacosDmg,
        );
        #[cfg(target_os = "linux")]
        let (target, staged, package) = (
            root.join("SecureVault.AppImage"),
            root.join("stage/SecureVault.AppImage"),
            PackageKind::LinuxAppImage,
        );
        let identity = InstallIdentity {
            config_dir: root.join("config"),
            install_path: target.clone(),
            target: update::TARGET.to_owned(),
            owner: "fixture".into(),
            package,
            installed: Some(InstalledRelease::current()),
            executable_sha256: None,
        };
        let payload_exe = |p: &Path| match package {
            PackageKind::MacosDmg => p.join("Contents/MacOS/SecureVault"),
            _ => p.to_owned(),
        };
        let old = payload_exe(&target);
        let new = payload_exe(&staged);
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        fs::create_dir_all(new.parent().unwrap()).unwrap();
        fs::write(&old, b"synthetic-old").unwrap();
        fs::write(&new, b"synthetic-new").unwrap();
        let old_hash = update::hash_file(&old).unwrap().0;
        let new_hash = update::hash_file(&new).unwrap().0;
        let identity = InstallIdentity {
            executable_sha256: Some(old_hash),
            ..identity
        };
        let journal = root.join("journal.json");
        durable(&journal,&json!({"phase":"committing","old_hash":update::encode_hash(&old_hash),"new_hash":update::encode_hash(&new_hash)}),false).unwrap();
        commit_payload(&identity, &staged, &staged).unwrap();
        assert_eq!(bounded(&journal).unwrap()["phase"], "committing");
        assert_eq!(update::hash_file(&old).unwrap().0, new_hash);
        assert_eq!(update::hash_file(&new).unwrap().0, old_hash);
        rollback_payload(&identity, &staged, &staged).unwrap();
        assert_eq!(update::hash_file(&old).unwrap().0, old_hash);
        assert_eq!(update::hash_file(&new).unwrap().0, new_hash);
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod recovery_gate_tests {
    use super::*;
    #[test]
    fn recovery_wait_rejects_ambiguous_parent_identity() {
        assert_eq!(
            recovery_parent(&json!({"schema":1,"parent_pid":42,"parent_start":123})),
            Ok((42, 123))
        );
        for value in [
            json!({"schema":2,"parent_pid":42,"parent_start":123}),
            json!({"schema":1,"parent_pid":0,"parent_start":123}),
            json!({"schema":1,"parent_pid":4294967296u64,"parent_start":123}),
            json!({"schema":1,"parent_pid":42,"parent_start":-1}),
            json!({"schema":1,"parent_pid":42}),
        ] {
            assert!(recovery_parent(&value).is_err());
        }
    }

    #[test]
    fn cancelling_a_transition_reopens_r1_with_drafts_but_commit_still_blocks() {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "sv-recovery-gate-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let drafts = root.join("drafts");
        drop(installation::start(&drafts).unwrap());
        let draft = drafts.join("unresolved.draft");
        fs::write(&draft, b"preserve the unresolved synthetic draft").unwrap();
        let recovered = root.join("recovered");
        let request = InstallRequest {
            identity: InstallIdentity {
                config_dir: root.clone(),
                install_path: root.join("application"),
                target: update::TARGET.into(),
                owner: "synthetic".into(),
                package: PackageKind::MacosDmg,
                installed: Some(InstalledRelease::current()),
                executable_sha256: Some([0; 32]),
            },
            candidate: StoredCandidate {
                envelope: Vec::new(),
                artifact_path: root.join("unused"),
                product_line: ProductLine::R2,
                version: "0.2.0-beta.1".parse().unwrap(),
                automatic: false,
            },
            intent: InstallIntent::ToR2,
            transaction_dir: root.join("transaction"),
            parent_pid: 0,
            parent_start: 0,
            restart: false,
        };
        for phase in ["prepared", "rolled_back"] {
            with_draft_gate(
                &request,
                recovery_policy(request.intent, phase).unwrap(),
                || fs::write(&recovered, b"old app usable").map_err(failure),
            )
            .unwrap();
            assert_eq!(fs::read(&recovered).unwrap(), b"old app usable");
            assert_eq!(
                fs::read(&draft).unwrap(),
                b"preserve the unresolved synthetic draft"
            );
            fs::remove_file(&recovered).unwrap();
        }
        let policy = recovery_policy(request.intent, "committing").unwrap();
        assert_eq!(policy, DraftPolicy::RequireEmpty);
        let result = with_draft_gate(&request, policy, || {
            fs::write(&recovered, b"must not commit").map_err(failure)
        });
        assert_eq!(result, Err(UpdateError::Drafts));
        assert!(!recovered.exists());
        assert_eq!(
            fs::read(draft).unwrap(),
            b"preserve the unresolved synthetic draft"
        );
        assert_eq!(
            recovery_policy(request.intent, "unknown"),
            Err(UpdateError::RecoveryRequired)
        );
        fs::remove_dir_all(root).unwrap();
    }
}
