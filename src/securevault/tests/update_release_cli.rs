use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "sv-release-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
#[cfg(unix)]
fn keygen_is_private_and_never_overwrites() {
    use std::os::unix::fs::PermissionsExt;
    let t = Temp::new();
    let private = t.0.join("key");
    let public = t.0.join("public");
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_securevault-release"))
            .args(["keygen", "--private"])
            .arg(&private)
            .arg("--public")
            .arg(&public)
            .output()
            .unwrap()
    };
    let result = run();
    assert!(result.status.success(), "{:?}", result);
    assert!(result.stdout.is_empty());
    assert_eq!(
        fs::metadata(&private).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(fs::read(&public).unwrap().len(), 32);
    let before = fs::read(&private).unwrap();
    assert!(!run().status.success());
    assert_eq!(fs::read(&private).unwrap(), before);
}
#[test]
fn malformed_feed_and_unknown_flags_fail() {
    let t = Temp::new();
    let key = t.0.join("public");
    let feed = t.0.join("feed");
    fs::write(&key, [0u8; 32]).unwrap();
    fs::write(&feed, b"{}").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_securevault-release"))
        .arg("verify")
        .arg("--public")
        .arg(key)
        .arg("--feed")
        .arg(feed)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_securevault-release"))
            .args(["keygen", "--unknown", "value"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
#[cfg(unix)]
fn signed_feed_roundtrip_and_tampering() {
    use serde_json::json;
    let t = Temp::new();
    let private = t.0.join("key");
    let public = t.0.join("public");
    let cli = env!("CARGO_BIN_EXE_securevault-release");
    assert!(
        Command::new(cli)
            .arg("keygen")
            .arg("--private")
            .arg(&private)
            .arg("--public")
            .arg(&public)
            .status()
            .unwrap()
            .success()
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let payload = t.0.join("payload");
    let feed = t.0.join("feed");
    fs::write(&payload,serde_json::to_vec(&json!({"schema":1,"channel":"beta","sequence":1,"issued_unix":now,"expires_unix":now+3600,"releases":[],"bootstrap_from":[]})).unwrap()).unwrap();
    let result = Command::new(cli)
        .arg("sign")
        .arg("--key")
        .arg(&private)
        .arg("--payload")
        .arg(&payload)
        .arg("--out")
        .arg(&feed)
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", result);
    let verify = || {
        Command::new(cli)
            .arg("verify")
            .arg("--public")
            .arg(&public)
            .arg("--feed")
            .arg(&feed)
            .output()
            .unwrap()
    };
    assert!(verify().status.success());
    let mut envelope: serde_json::Value =
        serde_json::from_slice(&fs::read(&feed).unwrap()).unwrap();
    envelope["signature"] = json!(
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="
    );
    fs::write(&feed, serde_json::to_vec(&envelope).unwrap()).unwrap();
    assert!(!verify().status.success());
}

#[test]
#[cfg(unix)]
fn manifests_preserve_the_other_line_and_freeze_published_artifacts() {
    use serde_json::{Value, json};
    let temp = Temp::new();
    let private = temp.0.join("release.pk8");
    let public = temp.0.join("release.pub");
    let cli = env!("CARGO_BIN_EXE_securevault-release");
    let result = Command::new(cli)
        .args(["keygen", "--private"])
        .arg(&private)
        .arg("--public")
        .arg(&public)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let sha = "1111111111111111111111111111111111111111";
    let inventories = |line: &str, version: &str| {
        for (target, name, path) in [
            (
                "aarch64-apple-darwin",
                "mac.dmg",
                "SecureVault.app/Contents/MacOS/SecureVault",
            ),
            (
                "x86_64-pc-windows-msvc",
                "win.zip",
                "SecureVault/SecureVault.exe",
            ),
            (
                "x86_64-unknown-linux-gnu",
                "SecureVault.AppImage",
                "SecureVault.AppImage",
            ),
        ] {
            fs::write(temp.0.join(name), b"abc").unwrap();
            let value = json!({
                "schema":1,"target":target,"tag":format!("v{version}"),"commit_sha":sha,
                "artifact":name,"size":3,"sha256":hash,"unpacked_size":3,
                "files":[{"path":path,"size":3,"sha256":hash,"executable":true}],
                "probe":{"target":target,"product_line":line,"version":version,
                    "updater_protocol":1,"settings_schema":1,"vault_format":null}
            });
            fs::write(
                temp.0.join(format!("{target}.inventory.json")),
                serde_json::to_vec(&value).unwrap(),
            )
            .unwrap();
        }
    };
    let manifest = |line: &str,
                    version: &str,
                    sequence: &str,
                    previous: Option<&std::path::Path>,
                    name: &str| {
        let mut command = Command::new(cli);
        command
            .args(["manifest", "--artifacts"])
            .arg(&temp.0)
            .args([
                "--line",
                line,
                "--version",
                version,
                "--tag",
                &format!("v{version}"),
                "--sha",
                sha,
                "--sequence",
                sequence,
                "--public",
            ])
            .arg(&public)
            .arg("--out")
            .arg(temp.0.join(name));
        if temp.0.join("bootstrap.json").is_file() {
            command.arg("--bootstrap-artifacts").arg(&temp.0);
        }
        if let Some(previous) = previous {
            command.arg("--previous-feed").arg(previous);
        }
        command.output().unwrap()
    };
    let sign = |input: &str, output: &str| {
        let result = Command::new(cli)
            .args(["sign", "--key"])
            .arg(&private)
            .arg("--payload")
            .arg(temp.0.join(input))
            .arg("--out")
            .arg(temp.0.join(output))
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    };
    inventories("r2", "0.2.0-beta.1");
    assert!(
        !manifest("r2", "0.2.0-beta.1", "1", None, "no-baseline.json")
            .status
            .success()
    );
    assert!(!temp.0.join("no-baseline.json").exists());
    let mut baselines = Vec::new();
    for target in [
        "aarch64-apple-darwin",
        "x86_64-pc-windows-msvc",
        "x86_64-unknown-linux-gnu",
    ] {
        let name = format!("baseline-{target}.bin");
        fs::write(temp.0.join(&name), b"abc").unwrap();
        baselines.push(json!({
            "version":"0.1.0-beta.2","target":target,"executable_sha256":hash,
            "settings_schema":1,"installation_lock_protocol":1,"artifact":name
        }));
    }
    fs::write(
        temp.0.join("bootstrap.json"),
        serde_json::to_vec(&baselines).unwrap(),
    )
    .unwrap();
    let result = manifest("r2", "0.2.0-beta.1", "1", None, "r2.json");
    assert!(result.status.success(), "{result:?}");
    sign("r2.json", "r2.feed");
    inventories("r1", "0.1.0-beta.3");
    let old = temp.0.join("r2.feed");
    assert!(
        !manifest("r1", "0.1.0-beta.3", "1", Some(&old), "wrong-sequence.json")
            .status
            .success()
    );
    let result = manifest("r1", "0.1.0-beta.3", "2", Some(&old), "both.json");
    assert!(result.status.success(), "{result:?}");
    let payload: Value =
        serde_json::from_slice(&fs::read(temp.0.join("both.json")).unwrap()).unwrap();
    let releases = payload["releases"].as_array().unwrap();
    assert!(
        releases
            .iter()
            .any(|r| r["product_line"] == "r1" && r["version"] == "0.1.0-beta.3")
    );
    assert!(
        releases
            .iter()
            .any(|r| r["product_line"] == "r2" && r["version"] == "0.2.0-beta.1")
    );
    sign("both.json", "both.feed");
    let both = temp.0.join("both.feed");
    let result = manifest("r1", "0.1.0-beta.3", "3", Some(&both), "renewed.json");
    assert!(result.status.success(), "{result:?}");
    fs::write(temp.0.join("mac.dmg"), b"abd").unwrap();
    assert!(
        !manifest("r1", "0.1.0-beta.3", "3", Some(&both), "changed-bytes.json")
            .status
            .success()
    );
    inventories("r1", "0.1.0-beta.2");
    assert!(
        !manifest("r1", "0.1.0-beta.2", "3", Some(&both), "older.json")
            .status
            .success()
    );
    inventories("r1", "0.1.0-beta.3");
    fs::remove_file(temp.0.join("aarch64-apple-darwin.inventory.json")).unwrap();
    assert!(
        !manifest(
            "r1",
            "0.1.0-beta.3",
            "3",
            Some(&both),
            "missing-target.json"
        )
        .status
        .success()
    );
}
