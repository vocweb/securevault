use securevault::update::{
    UpdateState,
    install::{
        read_request, recover_after_parent, recover_pending, spawn_recovery, startup_preflight,
    },
};
use std::{fs, path::PathBuf};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let mut random = [0; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random).unwrap();
        let name = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let path = std::env::temp_dir().join(format!("securevault-install-{name}"));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn arbitrary_profile_cannot_authorize_recovery_or_requests() {
    let f = Fixture::new();
    fs::write(f.0.join("document.txt"), b"synthetic unchanged document").unwrap();
    let request = f.0.join("request.json");
    fs::write(&request, b"{\"schema\":1,\"schema\":1}").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&request, fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(read_request(&request).is_err());
    assert!(recover_pending(&f.0).is_err());
    assert!(spawn_recovery(&f.0).is_err());
    assert!(recover_after_parent(&f.0).is_err());
    assert!(startup_preflight(&f.0).is_ok());
    assert_eq!(
        fs::read(f.0.join("document.txt")).unwrap(),
        b"synthetic unchanged document"
    );
    assert!(!f.0.join("updates.lock").exists());
}

#[test]
fn malformed_pending_state_blocks_before_document_access() {
    let f = Fixture::new();
    fs::write(
        f.0.join("update-state.json"),
        b"{\"schema\":1,\"accepted\":null,\"candidate\":null,\"transaction\":\"../outside\"}",
    )
    .unwrap();
    assert!(UpdateState::load(&f.0.join("update-state.json")).is_err());
    assert!(startup_preflight(&f.0).is_err());
    assert!(recover_pending(&f.0).is_err());
}

#[test]
fn helper_request_rejects_unbounded_json_without_following_paths() {
    let f = Fixture::new();
    let request = f.0.join("request.json");
    fs::write(&request, vec![b' '; 512 * 1024 + 1]).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&request, fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(read_request(&request).is_err());
    assert!(!f.0.join("installation.json").exists());
}

#[test]
fn ordinary_editor_accepts_state_without_pending_install() {
    let f = Fixture::new();
    UpdateState::default()
        .save(&f.0.join("update-state.json"))
        .unwrap();
    assert!(startup_preflight(&f.0).is_ok());
    assert!(!f.0.join("updates.lock").exists());
}

#[cfg(unix)]
#[test]
fn editor_only_startup_accepts_a_symlinked_configuration_without_authorizing_install() {
    let f = Fixture::new();
    UpdateState::default()
        .save(&f.0.join("update-state.json"))
        .unwrap();
    let alias = f.0.join("alias");
    std::os::unix::fs::symlink(&f.0, &alias).unwrap();
    assert!(startup_preflight(&alias).is_ok());
    assert!(recover_pending(&alias).is_err());
    assert!(!f.0.join("updates.lock").exists());
}
