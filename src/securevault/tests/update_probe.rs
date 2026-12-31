use std::{
    fs,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

#[test]
fn probe_returns_release_identity_without_reading_user_profile() {
    let root = std::env::temp_dir().join(format!(
        "securevault-probe-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&root).unwrap();
    let invalid = root.join("not-a-directory");
    fs::write(&invalid, b"do not read or replace").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_securevault"))
        .arg("--update-probe")
        .env("HOME", &invalid)
        .env("APPDATA", &invalid)
        .env("XDG_CONFIG_HOME", &invalid)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let probe: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(probe["target"], securevault::update::TARGET);
    assert_eq!(probe["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(probe["product_line"], "r1");
    assert!(probe["vault_format"].is_null());
    assert_eq!(fs::read(&invalid).unwrap(), b"do not read or replace");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    let rejected = Command::new(env!("CARGO_BIN_EXE_securevault"))
        .args(["--update-probe", "unexpected-document"])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(rejected.stdout.is_empty());
    fs::remove_dir_all(root).unwrap();
}
