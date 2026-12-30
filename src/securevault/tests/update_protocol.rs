use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature::{Ed25519KeyPair, KeyPair};
use securevault::update::*;
use serde_json::{Value, json};

const TARGET_LINUX: &str = "x86_64-unknown-linux-gnu";
const HASH: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
fn payload() -> Value {
    json!({"schema":1,"channel":"beta","sequence":7,"issued_unix":1000,"expires_unix":2000,
        "releases":[release("r1", "0.1.0-beta.3"),release("r2", "0.2.0-beta.1")],"bootstrap_from":[]})
}
fn release(line: &str, version: &str) -> Value {
    json!({"product_line":line,"version":version,"updater_protocol":1,"settings_schema":1,
        "vault_format":null,"targets":{TARGET_LINUX:{"url":"https://github.com/vocweb/securevault/releases/download/test/SecureVault.AppImage",
        "sha256":HASH,"size":3,"unpacked_size":3,"files":[{"path":"SecureVault.AppImage","size":3,"sha256":HASH,"executable":true}]}}})
}
fn signed(bytes: &[u8]) -> (Vec<u8>, [u8; 32]) {
    let key = Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap();
    (serde_json::to_vec(&json!({"payload":STANDARD.encode(bytes),"signature":STANDARD.encode(key.sign(bytes).as_ref())})).unwrap(), key.public_key().as_ref().try_into().unwrap())
}
fn verify(value: &Value) -> Result<VerifiedFeed, UpdateError> {
    let (envelope, key) = signed(&serde_json::to_vec(value).unwrap());
    verify_feed(&envelope, &key, 1500, None)
}
fn installed(line: ProductLine) -> InstalledRelease {
    InstalledRelease {
        product_line: line,
        version: "0.1.0-beta.2".parse().unwrap(),
        settings_schema: 1,
        vault_format: None,
        updater_protocol: 1,
    }
}
#[test]
fn separates_same_line_and_transition_without_downgrade() {
    let feed = verify(&payload()).unwrap();
    assert_eq!(feed.sequence, 7);
    let selected = select_release(&feed, &installed(ProductLine::R1), TARGET_LINUX).unwrap();
    assert!(
        matches!(&selected.same_line,UpdateOffer::Installable(r) if r.version.to_string()=="0.1.0-beta.3")
    );
    assert!(
        matches!(&selected.transition,Some(UpdateOffer::Installable(r)) if r.product_line==ProductLine::R2)
    );
    let mut current = installed(ProductLine::R2);
    current.version = "0.3.0".parse().unwrap();
    let selected = select_release(&feed, &current, TARGET_LINUX).unwrap();
    assert!(matches!(selected.same_line, UpdateOffer::Current));
    assert!(selected.transition.is_none());
    assert_eq!(
        select_release(&feed, &current, "unsupported").unwrap_err(),
        UpdateError::Incompatible
    );
    assert_eq!(
        select_release(&feed, &current, "aarch64-apple-darwin").unwrap_err(),
        UpdateError::Incompatible
    );
}
#[test]
fn gates_same_line_data_but_not_explicit_transition() {
    let mut p = payload();
    p["releases"][0]["settings_schema"] = json!(2);
    p["releases"][1]["vault_format"] = json!(1);
    let selected = select_release(
        &verify(&p).unwrap(),
        &installed(ProductLine::R1),
        TARGET_LINUX,
    )
    .unwrap();
    assert!(matches!(
        selected.same_line,
        UpdateOffer::ManualInstallerRequired(_)
    ));
    assert!(matches!(
        selected.transition,
        Some(UpdateOffer::Installable(_))
    ));
    p["releases"][1]["updater_protocol"] = json!(2);
    assert!(matches!(
        select_release(
            &verify(&p).unwrap(),
            &installed(ProductLine::R1),
            TARGET_LINUX
        )
        .unwrap()
        .transition,
        Some(UpdateOffer::ManualInstallerRequired(_))
    ));
    p["releases"] = json!([]);
    assert!(matches!(
        select_release(
            &verify(&p).unwrap(),
            &installed(ProductLine::R1),
            TARGET_LINUX
        )
        .unwrap()
        .same_line,
        UpdateOffer::Current
    ));
}
#[test]
fn authenticates_exact_bytes_and_rejects_bad_envelopes() {
    let (bytes, key) = signed(&serde_json::to_vec(&payload()).unwrap());
    let mut envelope: Value = serde_json::from_slice(&bytes).unwrap();
    envelope["payload"] = json!(STANDARD.encode(b"{}"));
    assert_eq!(
        verify_feed(&serde_json::to_vec(&envelope).unwrap(), &key, 1500, None).unwrap_err(),
        UpdateError::Signature
    );
    for field in ["payload", "signature"] {
        let mut e: Value = serde_json::from_slice(&bytes).unwrap();
        e[field] = json!("!");
        assert!(verify_feed(&serde_json::to_vec(&e).unwrap(), &key, 1500, None).is_err());
    }
    assert_eq!(
        verify_feed(&vec![b' '; 256 * 1024 + 1], &key, 1500, None).unwrap_err(),
        UpdateError::Metadata
    );
    let raw = String::from_utf8(bytes).unwrap();
    let duplicate = raw.replacen("{", "{\"payload\":\"e30=\",", 1);
    assert_eq!(
        verify_feed(duplicate.as_bytes(), &key, 1500, None).unwrap_err(),
        UpdateError::Metadata
    );
    let raw = serde_json::to_string(&payload())
        .unwrap()
        .replacen("{", "{\"schema\":1,", 1);
    let (e, k) = signed(raw.as_bytes());
    assert_eq!(
        verify_feed(&e, &k, 1500, None).unwrap_err(),
        UpdateError::Metadata
    );
    let raw = serde_json::to_string(&payload())
        .unwrap()
        .replace("\"size\":3", "\"size\":3,\"size\":3");
    let (e, k) = signed(raw.as_bytes());
    assert_eq!(
        verify_feed(&e, &k, 1500, None).unwrap_err(),
        UpdateError::Metadata
    );
}
#[test]
fn enforces_time_and_replay_without_overflow() {
    let p = payload();
    let (e, k) = signed(&serde_json::to_vec(&p).unwrap());
    let feed = verify(&p).unwrap();
    let accepted = AcceptedFeed {
        sequence: 7,
        payload_sha256: feed.payload_sha256,
    };
    assert!(verify_feed(&e, &k, 1500, Some(&accepted)).is_ok());
    for a in [
        AcceptedFeed {
            sequence: 8,
            payload_sha256: feed.payload_sha256,
        },
        AcceptedFeed {
            sequence: 7,
            payload_sha256: [0; 32],
        },
    ] {
        assert_eq!(
            verify_feed(&e, &k, 1500, Some(&a)).unwrap_err(),
            UpdateError::Replay
        );
    }
    assert_eq!(
        verify_feed(&e, &k, 2000, None).unwrap_err(),
        UpdateError::Expired
    );
    for (field, value) in [
        ("issued_unix", 1801),
        ("issued_unix", 2001),
        ("expires_unix", 1000 + 30 * 86400 + 1),
        ("expires_unix", u64::MAX),
    ] {
        let mut p = payload();
        p[field] = json!(value);
        assert!(verify(&p).is_err(), "{field} {value}");
    }
    let mut p = payload();
    p["issued_unix"] = json!(u64::MAX - 1);
    p["expires_unix"] = json!(u64::MAX);
    let (e, k) = signed(&serde_json::to_vec(&p).unwrap());
    assert!(verify_feed(&e, &k, u64::MAX - 1, None).is_ok());
}
#[test]
fn rejects_malformed_authenticated_metadata() {
    for (field, value) in [
        ("schema", json!(2)),
        ("sequence", json!(-1)),
        ("channel", json!("stable")),
        (
            "bootstrap_from",
            json!([{"version":"0.1.0","target":TARGET_LINUX,"executable_sha256":HASH,"settings_schema":1,"installation_lock_protocol":2}]),
        ),
    ] {
        let mut p = payload();
        p[field] = value;
        assert!(verify(&p).is_err(), "{field}");
    }
    for (field, value) in [
        ("version", json!("bad")),
        ("targets", json!({})),
        ("updater_protocol", json!(4294967296u64)),
    ] {
        let mut p = payload();
        p["releases"][0][field] = value;
        assert!(verify(&p).is_err(), "{field}");
    }
    let mut p = payload();
    p["releases"][1] = p["releases"][0].clone();
    assert!(verify(&p).is_err());
    for url in [
        "http://github.com/vocweb/securevault/releases/download/x/a",
        "https://user@github.com/vocweb/securevault/releases/download/x/a",
        "https://github.com/vocweb/securevault/releases/download/x/a?q=x",
        "https://github.com/vocweb/securevault/releases/download/x/a#x",
        "https://github.com/other/securevault/releases/download/x/a",
        "https://github.com/vocweb/securevault/releases/download/../a",
    ] {
        let mut p = payload();
        p["releases"][0]["targets"][TARGET_LINUX]["url"] = json!(url);
        assert!(verify(&p).is_err(), "{url}");
    }
    for path in [
        "/a",
        "../a",
        "a/../b",
        "C:/a",
        "a:b",
        "a\\b",
        "./a",
        "a//b",
        "CON",
        "a. ",
        "a\u{0000}b",
    ] {
        let mut p = payload();
        p["releases"][0]["targets"][TARGET_LINUX]["files"][0]["path"] = json!(path);
        assert!(verify(&p).is_err(), "{path}");
    }
    for field in ["sha256", "size", "unpacked_size"] {
        let mut p = payload();
        p["releases"][0]["targets"][TARGET_LINUX][field] = json!(0);
        assert!(verify(&p).is_err(), "{field}");
    }
    let mut p = payload();
    let artifact = &mut p["releases"][0]["targets"][TARGET_LINUX];
    artifact["files"][0]["sha256"] = json!("00");
    assert!(verify(&p).is_err());
}
#[test]
fn rejects_case_aliases_and_file_directory_conflicts() {
    for other in ["securevault.appimage", "SecureVault.AppImage/child"] {
        let mut p = payload();
        let a = &mut p["releases"][0]["targets"][TARGET_LINUX];
        let mut f = a["files"][0].clone();
        f["path"] = json!(other);
        a["files"].as_array_mut().unwrap().push(f);
        a["unpacked_size"] = json!(6);
        let a = p["releases"][0]["targets"]
            .as_object_mut()
            .unwrap()
            .remove(TARGET_LINUX)
            .unwrap();
        p["releases"][0]["targets"]["x86_64-pc-windows-msvc"] = a;
        assert!(verify(&p).is_err());
    }
}
#[test]
fn hashes_files_and_validates_hex() {
    assert_eq!(encode_hash(&sha256(b"abc")), HASH);
    assert_eq!(decode_hash(HASH).unwrap(), sha256(b"abc"));
    for invalid in [
        "",
        "00",
        "zz7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    ] {
        assert!(decode_hash(invalid).is_err());
    }
    let path =
        std::env::temp_dir().join(format!("securevault-protocol-{}.bin", std::process::id()));
    std::fs::write(&path, b"abc").unwrap();
    let result = hash_file(&path);
    std::fs::remove_file(path).unwrap();
    assert_eq!(result.unwrap(), (decode_hash(HASH).unwrap(), 3));
}

#[test]
fn validates_maintainer_payload_and_bootstrap_identity() {
    let mut p = payload();
    p["bootstrap_from"] = json!([{"version":"0.1.0-beta.1","target":TARGET_LINUX,"executable_sha256":HASH,"settings_schema":1,"installation_lock_protocol":1}]);
    let bytes = serde_json::to_vec(&p).unwrap();
    let feed = validate_payload(&bytes, 1500).unwrap();
    assert_eq!(feed.bootstrap_from[0].version.to_string(), "0.1.0-beta.1");
    assert_eq!(
        feed.bootstrap_from[0].executable_sha256,
        decode_hash(HASH).unwrap()
    );
    let b = p["bootstrap_from"][0].clone();
    p["bootstrap_from"].as_array_mut().unwrap().push(b);
    assert!(validate_payload(&serde_json::to_vec(&p).unwrap(), 1500).is_err());
    assert!(validate_payload(&vec![b' '; 256 * 1024 + 1], 1500).is_err());
}

#[test]
fn rejects_portable_directory_case_aliases_and_reserved_stems() {
    for paths in [["Dir/a", "dir/b"], ["CON .txt", "safe"]] {
        let mut p = payload();
        let a = &mut p["releases"][0]["targets"][TARGET_LINUX];
        let mut other = a["files"][0].clone();
        a["files"][0]["path"] = json!(paths[0]);
        other["path"] = json!(paths[1]);
        a["files"].as_array_mut().unwrap().push(other);
        a["unpacked_size"] = json!(6);
        let a = p["releases"][0]["targets"]
            .as_object_mut()
            .unwrap()
            .remove(TARGET_LINUX)
            .unwrap();
        p["releases"][0]["targets"]["x86_64-pc-windows-msvc"] = a;
        assert!(verify(&p).is_err());
    }
}
