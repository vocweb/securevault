use securevault::update::{
    AcceptedFeed, ProductLine, StoredCandidate, UpdateError, UpdatePreferences, UpdateState,
    set_auto_update,
};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct Profile(PathBuf);
impl Profile {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "securevault-update-preferences-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn consent_is_explicit_and_persisted_separately() {
    let profile = Profile::new();
    fs::write(profile.file("settings.json"), br#"{"auto_update":true}"#).unwrap();
    let path = profile.file("updates.json");
    assert!(!UpdatePreferences::load(&path).unwrap().auto_update);
    assert!(set_auto_update(&path, true).unwrap().auto_update);
    assert!(UpdatePreferences::load(&path).unwrap().auto_update);
    assert!(!set_auto_update(&path, false).unwrap().auto_update);
    assert!(!UpdatePreferences::load(&path).unwrap().auto_update);
}

#[test]
fn malformed_consent_is_never_replaced() {
    let profile = Profile::new();
    let path = profile.file("updates.json");
    for bytes in [
        r#"{"schema":1,"auto_update":"true"}"#,
        r#"{"schema":2,"auto_update":true}"#,
        r#"{"schema":1,"auto_update":true,"project":true}"#,
        r#"{"schema":1,"schema":1,"auto_update":true}"#,
        "{",
    ] {
        fs::write(&path, bytes).unwrap();
        assert!(UpdatePreferences::load(&path).is_err());
        assert!(set_auto_update(&path, true).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes.as_bytes());
    }
}

#[test]
fn failed_save_keeps_callers_last_persisted_snapshot() {
    let profile = Profile::new();
    let path = profile.file("updates.json");
    let mut snapshot = set_auto_update(&path, false).unwrap();
    let original = fs::read(&path).unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions.clone()).unwrap();
    if let Ok(saved) = set_auto_update(&path, true) {
        snapshot = saved;
    }
    assert!(!snapshot.auto_update);
    assert_eq!(fs::read(&path).unwrap(), original);
    permissions.set_readonly(false);
    fs::set_permissions(&path, permissions).unwrap();
}

#[test]
fn state_preserves_envelope_bytes_without_claiming_verification() {
    let profile = Profile::new();
    let path = profile.file("update-state.json");
    let state = UpdateState {
        accepted: Some(AcceptedFeed {
            sequence: 42,
            payload_sha256: [0xab; 32],
        }),
        candidate: Some(StoredCandidate {
            envelope: b"unverified persisted bytes".to_vec(),
            artifact_path: profile.file("candidate.pkg"),
            product_line: ProductLine::R1,
            version: "0.1.0-beta.3".parse().unwrap(),
            automatic: false,
        }),
        transaction: Some(profile.file("transaction")),
    };
    state.save(&path).unwrap();
    let loaded = UpdateState::load(&path).unwrap();
    assert_eq!(loaded.accepted.unwrap().payload_sha256, [0xab; 32]);
    let candidate = loaded.candidate.unwrap();
    assert_eq!(candidate.envelope, b"unverified persisted bytes");
    assert_eq!(candidate.artifact_path, profile.file("candidate.pkg"));
    assert!(!candidate.automatic);
    assert_eq!(loaded.transaction, state.transaction);
}

#[test]
fn corrupt_state_blocks_load_and_save_without_overwrite() {
    let profile = Profile::new();
    let path = profile.file("update-state.json");
    assert!(UpdateState::load(&path).unwrap().accepted.is_none());
    for bytes in [
        b"{".to_vec(),
        vec![b' '; 512 * 1024 + 1],
        br#"{"schema":1,"accepted":null,"candidate":null,"transaction":"relative"}"#.to_vec(),
    ] {
        fs::write(&path, &bytes).unwrap();
        assert!(matches!(
            UpdateState::load(&path),
            Err(UpdateError::RecoveryRequired)
        ));
        assert!(matches!(
            UpdateState::default().save(&path),
            Err(UpdateError::RecoveryRequired)
        ));
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn relative_root_and_candidate_paths_are_rejected() {
    assert!(UpdatePreferences::load(std::path::Path::new("updates.json")).is_err());
    let profile = Profile::new();
    let state = UpdateState {
        transaction: Some(PathBuf::from("relative")),
        ..Default::default()
    };
    assert!(state.save(&profile.file("update-state.json")).is_err());
    assert!(!profile.file("update-state.json").exists());
}

#[cfg(unix)]
#[test]
fn symlinks_cannot_supply_consent_or_state() {
    let profile = Profile::new();
    let real = profile.file("real.json");
    let link = profile.file("updates.json");
    fs::write(&real, br#"{"schema":1,"auto_update":true}"#).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(UpdatePreferences::load(&link).is_err());
    assert!(set_auto_update(&link, false).is_err());
    assert!(UpdateState::load(&link).is_err());
    assert_eq!(
        fs::read(&real).unwrap(),
        br#"{"schema":1,"auto_update":true}"#
    );
}

#[test]
fn invalid_persisted_candidate_and_digest_require_recovery() {
    let profile = Profile::new();
    let path = profile.file("update-state.json");
    let base = serde_json::json!({
        "schema": 1,
        "accepted": {"sequence": 1, "payload_sha256hex": "ab".repeat(32)},
        "candidate": {
            "envelope": "AA==",
            "artifact_path": profile.file("artifact"),
            "product_line": "r1",
            "version": "0.1.0-beta.3",
            "automatic": false
        },
        "transaction": null
    });
    for (field, value) in [
        ("envelope", serde_json::json!("not base64")),
        ("artifact_path", serde_json::json!("../artifact")),
        ("product_line", serde_json::json!("r3")),
        ("version", serde_json::json!("not-semver")),
        ("automatic", serde_json::json!("true")),
    ] {
        let mut broken = base.clone();
        broken["candidate"][field] = value;
        let bytes = serde_json::to_vec(&broken).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert!(matches!(
            UpdateState::load(&path),
            Err(UpdateError::RecoveryRequired)
        ));
        assert!(UpdateState::default().save(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    let mut broken = base;
    broken["accepted"]["payload_sha256hex"] = serde_json::json!("00");
    fs::write(&path, serde_json::to_vec(&broken).unwrap()).unwrap();
    assert!(matches!(
        UpdateState::load(&path),
        Err(UpdateError::RecoveryRequired)
    ));
}

#[test]
fn non_file_roots_are_errors_not_fresh_profiles() {
    let profile = Profile::new();
    let path = profile.file("updates.json");
    fs::create_dir(&path).unwrap();
    assert!(UpdatePreferences::load(&path).is_err());
    assert!(set_auto_update(&path, true).is_err());
    assert!(matches!(
        UpdateState::load(&path),
        Err(UpdateError::RecoveryRequired)
    ));
}
