use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use securevault::update::{encode_hash, hash_file, verify_feed};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const TARGETS: [&str; 3] = [
    "aarch64-apple-darwin",
    "x86_64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
];
type Result<T, E = String> = std::result::Result<T, E>;
fn main() {
    if let Err(e) = run() {
        eprintln!("securevault-release: {e}");
        std::process::exit(1);
    }
}
fn required<'a>(args: &'a BTreeMap<String, String>, key: &str) -> Result<&'a str> {
    args.get(key)
        .map(String::as_str)
        .ok_or_else(|| format!("missing --{key}"))
}
fn bytes(path: &str, max: u64) -> Result<Vec<u8>> {
    let f = fs::File::open(path).map_err(|_| "cannot open input")?;
    let mut out = Vec::new();
    f.take(max + 1)
        .read_to_end(&mut out)
        .map_err(|_| "cannot read input")?;
    if out.len() as u64 > max {
        return Err("input too large".into());
    }
    Ok(out)
}
fn public(path: &str) -> Result<[u8; 32]> {
    bytes(path, 32)?
        .try_into()
        .map_err(|_| "public key must contain 32 raw bytes".into())
}
fn output(path: &str, data: &[u8], private: bool) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(if private { 0o600 } else { 0o644 });
    }
    #[cfg(not(unix))]
    if private {
        return Err("private key creation requires a verified current-user ACL; use a supported Unix maintainer host".into());
    }
    let mut file = options.open(path).map_err(|_| "cannot create new output")?;
    if file.write_all(data).and_then(|_| file.sync_all()).is_err() {
        let _ = fs::remove_file(path);
        return Err("cannot persist output".into());
    }
    Ok(())
}
fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "invalid clock")?
        .as_secs())
}
fn previous(
    path: &str,
    key: &[u8; 32],
    renewal: bool,
) -> Result<(Value, securevault::update::VerifiedFeed)> {
    let envelope = bytes(path, 256 * 1024)?;
    let time = if renewal {
        let e: Value = serde_json::from_slice(&envelope).map_err(|_| "invalid envelope")?;
        let p = STANDARD
            .decode(e["payload"].as_str().ok_or("invalid payload")?)
            .map_err(|_| "invalid base64")?;
        let p: Value = serde_json::from_slice(&p).map_err(|_| "invalid payload")?;
        p["issued_unix"].as_u64().ok_or("invalid issue time")?
    } else {
        now()?
    };
    let verified = verify_feed(&envelope, key, time, None)
        .map_err(|e| format!("feed verification failed: {e}"))?;
    if verified.issued_unix > now()?.saturating_add(300) {
        return Err("feed issue time is in the future".into());
    }
    let e: Value = serde_json::from_slice(&envelope).map_err(|_| "invalid envelope")?;
    let p = STANDARD
        .decode(e["payload"].as_str().ok_or("invalid payload")?)
        .map_err(|_| "invalid base64")?;
    Ok((
        serde_json::from_slice(&p).map_err(|_| "invalid payload")?,
        verified,
    ))
}
fn number(v: &Value, key: &str) -> Result<u64> {
    v[key].as_u64().ok_or_else(|| format!("invalid {key}"))
}
fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key].as_str().ok_or_else(|| format!("invalid {key}"))
}
fn inventory(
    dir: &Path,
    target: &str,
    line: &str,
    version: &str,
    tag: &str,
    sha: &str,
) -> Result<Value> {
    let path = dir.join(format!("{target}.inventory.json"));
    let v: Value = serde_json::from_slice(&bytes(
        path.to_str().ok_or("invalid inventory path")?,
        256 * 1024,
    )?)
    .map_err(|_| "invalid inventory")?;
    if number(&v, "schema")? != 1
        || text(&v, "target")? != target
        || text(&v, "tag")? != tag
        || text(&v, "commit_sha")? != sha
    {
        return Err("inventory identity mismatch".into());
    }
    let probe = &v["probe"];
    if text(probe, "target")? != target
        || text(probe, "product_line")? != line
        || text(probe, "version")? != version
        || number(probe, "updater_protocol")? != 1
        || number(probe, "settings_schema")? != 1
        || (line == "r1" && !probe["vault_format"].is_null())
    {
        return Err("inventory probe mismatch".into());
    }
    let name = text(&v, "artifact")?;
    if Path::new(name).components().count() != 1
        || name.contains(['/', '\\', ':'])
        || name == "."
        || name == ".."
    {
        return Err("invalid artifact name".into());
    }
    let (hash, size) = hash_file(&dir.join(name)).map_err(|_| "cannot hash artifact")?;
    if size != number(&v, "size")? || encode_hash(&hash) != text(&v, "sha256")? {
        return Err("artifact hash or size mismatch".into());
    }
    let files = v["files"].as_array().ok_or("missing file inventory")?;
    let total = files.iter().try_fold(0u64, |sum, f| {
        sum.checked_add(number(f, "size")?)
            .ok_or("file size overflow".to_string())
    })?;
    if files.is_empty() || total != number(&v, "unpacked_size")? {
        return Err("unpacked size mismatch".into());
    }
    if target.contains("linux")
        && (files.len() != 1
            || !text(&files[0], "path")?.ends_with(".AppImage")
            || files[0]["executable"] != true)
    {
        return Err("invalid AppImage inventory".into());
    }
    let url = format!("https://github.com/vocweb/securevault/releases/download/{tag}/{name}");
    if tag.contains(['/', '\\', '?', '#', '%']) || name.contains(['?', '#', '%']) {
        return Err("invalid release URL component".into());
    }
    Ok(
        json!({"url":url,"sha256":encode_hash(&hash),"size":size,"unpacked_size":total,"files":files,"probe":probe}),
    )
}
fn run() -> Result<()> {
    let mut iter = std::env::args().skip(1);
    let command = iter
        .next()
        .ok_or("expected keygen, sign, verify or manifest")?;
    let mut args = BTreeMap::new();
    while let Some(flag) = iter.next() {
        let key = flag
            .strip_prefix("--")
            .ok_or("expected named option")?
            .to_string();
        let value = if key == "renew-expired" {
            "true".into()
        } else {
            iter.next().ok_or("missing option value")?
        };
        if args.insert(key, value).is_some() {
            return Err("duplicate option".into());
        }
    }
    let allowed: &[&str] = match command.as_str() {
        "keygen" => &["private", "public"],
        "sign" => &["key", "payload", "out"],
        "verify" => &["public", "feed", "renew-expired"],
        "manifest" => &[
            "artifacts",
            "line",
            "version",
            "sequence",
            "out",
            "previous-feed",
            "public",
            "bootstrap-artifacts",
            "tag",
            "sha",
        ],
        _ => return Err("unknown command".into()),
    };
    if args.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err("unknown option".into());
    }
    let get = |key| required(&args, key);
    match command.as_str() {
        "keygen" => {
            let private = get("private")?;
            let public = get("public")?;
            if Path::new(private).exists() || Path::new(public).exists() {
                return Err("key output already exists".into());
            }
            let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                .map_err(|_| "key generation failed")?;
            let pair =
                Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| "key generation failed")?;
            output(private, pkcs8.as_ref(), true)?;
            output(public, pair.public_key().as_ref(), false)?;
        }
        "sign" => {
            let key = bytes(get("key")?, 16384)?;
            let pair = Ed25519KeyPair::from_pkcs8(&key).map_err(|_| "invalid signing key")?;
            let payload = bytes(get("payload")?, 192 * 1024)?;
            let envelope=serde_json::to_vec(&json!({"payload":STANDARD.encode(&payload),"signature":STANDARD.encode(pair.sign(&payload).as_ref())})).map_err(|_|"cannot encode feed")?;
            let pubkey: [u8; 32] = pair
                .public_key()
                .as_ref()
                .try_into()
                .map_err(|_| "invalid public key")?;
            verify_feed(&envelope, &pubkey, now()?, None)
                .map_err(|e| format!("refusing invalid payload: {e}"))?;
            output(get("out")?, &envelope, false)?;
        }
        "verify" => {
            previous(
                get("feed")?,
                &public(get("public")?)?,
                args.contains_key("renew-expired"),
            )?;
            println!("verified");
        }
        "manifest" => {
            let line = get("line")?;
            if !["r1", "r2"].contains(&line) {
                return Err("invalid product line".into());
            }
            let version = get("version")?;
            semver::Version::parse(version).map_err(|_| "invalid version")?;
            let sequence: u64 = get("sequence")?.parse().map_err(|_| "invalid sequence")?;
            let tag = get("tag")?;
            if tag != format!("v{version}") {
                return Err("release tag must match version".into());
            }
            let sha = get("sha")?;
            if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("expected full commit SHA".into());
            }
            let key = public(get("public")?)?;
            let mut releases = Vec::new();
            let mut bootstrap = json!([]);
            let mut old_line = None;
            let expected = if let Some(path) = args.get("previous-feed") {
                let (p, f) = previous(path, &key, true)?;
                old_line = p["releases"]
                    .as_array()
                    .ok_or("invalid releases")?
                    .iter()
                    .find(|r| r["product_line"] == line)
                    .cloned();
                releases = p["releases"]
                    .as_array()
                    .ok_or("invalid releases")?
                    .iter()
                    .filter(|r| r["product_line"] != line)
                    .cloned()
                    .collect();
                bootstrap = p["bootstrap_from"].clone();
                f.sequence.checked_add(1).ok_or("sequence overflow")?
            } else {
                1
            };
            if sequence != expected {
                return Err("sequence must increment previous feed exactly once".into());
            }
            let dir = Path::new(get("artifacts")?);
            let actual: BTreeSet<_> = fs::read_dir(dir)
                .map_err(|_| "cannot read artifacts")?
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    e.file_name()
                        .to_str()
                        .filter(|n| n.ends_with(".inventory.json"))
                        .map(str::to_owned)
                })
                .collect();
            let expected: BTreeSet<_> = TARGETS
                .iter()
                .map(|t| format!("{t}.inventory.json"))
                .collect();
            if actual != expected {
                return Err("exactly three target inventories required".into());
            }
            let mut targets = serde_json::Map::new();
            let mut probe: Option<Value> = None;
            for target in TARGETS {
                let mut a = inventory(dir, target, line, version, tag, sha)?;
                let p = a
                    .as_object_mut()
                    .ok_or("invalid artifact")?
                    .remove("probe")
                    .ok_or("missing probe")?;
                if let Some(old) = &probe {
                    if p["vault_format"] != old["vault_format"] {
                        return Err("inconsistent probe format".into());
                    }
                }
                probe = Some(p);
                targets.insert(target.into(), a);
            }
            let p = probe.ok_or("missing probe")?;
            let candidate = json!({"product_line":line,"version":version,"updater_protocol":1,"settings_schema":1,"vault_format":p["vault_format"],"targets":targets});
            if let Some(old) = old_line {
                let old_version = semver::Version::parse(text(&old, "version")?)
                    .map_err(|_| "invalid previous version")?;
                let new_version = semver::Version::parse(version).map_err(|_| "invalid version")?;
                match new_version.cmp_precedence(&old_version) {
                    std::cmp::Ordering::Less => {
                        return Err("release version cannot decrease".into());
                    }
                    std::cmp::Ordering::Equal if old != candidate => {
                        return Err(
                            "published release metadata cannot change at the same version".into(),
                        );
                    }
                    _ => (),
                }
            }
            releases.push(candidate);
            if let Some(dir) = args.get("bootstrap-artifacts") {
                let path = PathBuf::from(dir).join("bootstrap.json");
                let entries: Value = serde_json::from_slice(&bytes(
                    path.to_str().ok_or("invalid baseline path")?,
                    256 * 1024,
                )?)
                .map_err(|_| "invalid baseline")?;
                let list = entries.as_array().ok_or("invalid baseline list")?;
                let existing = bootstrap.as_array_mut().ok_or("invalid bootstrap")?;
                for entry in list {
                    let file = text(entry, "artifact")?;
                    if Path::new(file).components().count() != 1 || file.contains(['/', '\\', ':'])
                    {
                        return Err("invalid bootstrap artifact".into());
                    }
                    let (hash, _) = hash_file(&Path::new(dir).join(file))
                        .map_err(|_| "cannot hash bootstrap executable")?;
                    if encode_hash(&hash) != text(entry, "executable_sha256")? {
                        return Err("bootstrap executable mismatch".into());
                    }
                    let mut clean = entry.clone();
                    clean
                        .as_object_mut()
                        .ok_or("invalid baseline")?
                        .remove("artifact");
                    if !existing.contains(&clean) {
                        existing.push(clean);
                    }
                }
            }
            let baseline_targets: BTreeSet<_> = bootstrap
                .as_array()
                .ok_or("invalid bootstrap list")?
                .iter()
                .map(|entry| text(entry, "target"))
                .collect::<Result<_>>()?;
            if baseline_targets != TARGETS.iter().copied().collect() {
                return Err(
                    "three reviewed bootstrap targets required; supply --bootstrap-artifacts"
                        .into(),
                );
            }
            let issued = now()?;
            let payload=serde_json::to_vec(&json!({"schema":1,"channel":"beta","sequence":sequence,"issued_unix":issued,"expires_unix":issued.checked_add(7*86400).ok_or("clock overflow")?,"releases":releases,"bootstrap_from":bootstrap})).map_err(|_|"cannot encode payload")?;
            securevault::update::validate_payload(&payload, issued)
                .map_err(|e| format!("invalid generated manifest: {e}"))?;
            output(get("out")?, &payload, false)?;
        }
        _ => unreachable!(),
    }
    Ok(())
}
