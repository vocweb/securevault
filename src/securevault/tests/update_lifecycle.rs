use securevault::update::*;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Profile(PathBuf);
impl Profile {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "securevault-public-lifecycle-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn disabled_service_requires_consent_and_cancel_cannot_start_network() {
    let profile = Profile::new();
    let service = UpdateService::new(profile.0.clone(), InstalledRelease::current()).unwrap();
    assert!(matches!(service.snapshot().status, UpdateStatus::Disabled));
    assert_eq!(
        service.check(CheckMode::Automatic),
        Err(UpdateError::ConsentRequired)
    );
    assert_eq!(
        service.check(CheckMode::Manual),
        Err(UpdateError::ConsentRequired)
    );
    service.cancel_network();
    assert!(matches!(service.snapshot().status, UpdateStatus::Disabled));
    while let Ok(snapshot) = service.events().try_recv() {
        assert!(!matches!(
            snapshot.status,
            UpdateStatus::Checking | UpdateStatus::Downloading { .. }
        ));
    }
    assert!(!profile.0.join("updates.json").exists());
}

#[test]
fn invalid_consent_is_preserved_and_no_service_is_started() {
    let profile = Profile::new();
    let path = profile.0.join("updates.json");
    let bytes = br#"{"schema":1,"auto_update":"true"}"#;
    std::fs::write(&path, bytes).unwrap();
    assert!(UpdateService::new(profile.0.clone(), InstalledRelease::current()).is_err());
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    assert!(!profile.0.join("update-state.json").exists());
}

#[test]
fn corrupted_state_blocks_even_when_network_consent_is_disabled() {
    let profile = Profile::new();
    let path = profile.0.join("update-state.json");
    std::fs::write(&path, b"not json").unwrap();
    assert!(matches!(
        UpdateService::new(profile.0.clone(), InstalledRelease::current()),
        Err(UpdateError::RecoveryRequired)
    ));
    assert_eq!(std::fs::read(path).unwrap(), b"not json");
}

#[test]
fn candidate_without_accepted_feed_cannot_be_installed() {
    let profile = Profile::new();
    let artifact = profile.0.join("candidate.part");
    std::fs::write(&artifact, b"synthetic").unwrap();
    let state = serde_json::json!({"schema":1,"accepted":null,"transaction":null,
        "candidate":{"envelope":"e30=","artifact_path":artifact,"product_line":"r1","version":"0.1.0-beta.3","automatic":false}});
    std::fs::write(
        profile.0.join("update-state.json"),
        serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        UpdateService::new(profile.0.clone(), InstalledRelease::current()),
        Err(UpdateError::RecoveryRequired)
    ));
    assert_eq!(std::fs::read(artifact).unwrap(), b"synthetic");
}
