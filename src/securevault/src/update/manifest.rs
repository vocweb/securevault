use super::{
    CHANNEL, Channel, PRODUCT_LINE, ProductLine, SETTINGS_SCHEMA, UPDATER_PROTOCOL, UpdateError,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{digest, signature};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

const TARGETS: [&str; 3] = [
    "aarch64-apple-darwin",
    "x86_64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
];
const MAX_ENVELOPE: usize = 256 * 1024;
#[derive(Clone, Debug)]
pub struct AcceptedFeed {
    pub sequence: u64,
    pub payload_sha256: [u8; 32],
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileEntry {
    pub path: PathBuf,
    pub size: u64,
    pub sha256: [u8; 32],
    pub executable: bool,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Artifact {
    pub url: String,
    pub sha256: [u8; 32],
    pub size: u64,
    pub unpacked_size: u64,
    pub files: Vec<FileEntry>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Release {
    pub product_line: ProductLine,
    pub version: semver::Version,
    pub updater_protocol: u32,
    pub settings_schema: u32,
    pub vault_format: Option<u32>,
    pub targets: BTreeMap<String, Artifact>,
}
#[derive(Clone, Debug)]
pub struct BootstrapFrom {
    pub version: semver::Version,
    pub target: String,
    pub executable_sha256: [u8; 32],
    pub settings_schema: u32,
    pub installation_lock_protocol: u32,
}
#[derive(Clone, Debug)]
pub struct VerifiedFeed {
    pub sequence: u64,
    pub payload_sha256: [u8; 32],
    pub issued_unix: u64,
    pub expires_unix: u64,
    pub releases: Vec<Release>,
    pub bootstrap_from: Vec<BootstrapFrom>,
}
#[derive(Clone, Debug)]
pub struct InstalledRelease {
    pub product_line: ProductLine,
    pub version: semver::Version,
    pub settings_schema: u32,
    pub vault_format: Option<u32>,
    pub updater_protocol: u32,
}
impl InstalledRelease {
    pub fn current() -> Self {
        Self {
            product_line: PRODUCT_LINE,
            version: semver::Version::parse(env!("CARGO_PKG_VERSION"))
                .expect("Cargo package version"),
            settings_schema: SETTINGS_SCHEMA,
            vault_format: None,
            updater_protocol: UPDATER_PROTOCOL,
        }
    }
}
#[derive(Clone, Debug)]
pub enum UpdateOffer {
    Current,
    Installable(Release),
    ManualInstallerRequired(Release),
}
#[derive(Clone, Debug)]
pub struct UpdateSelection {
    pub same_line: UpdateOffer,
    pub transition: Option<UpdateOffer>,
}

struct UniqueValue(Value);
impl<'de> Deserialize<'de> for UniqueValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UniqueVisitor;
        impl<'de> Visitor<'de> for UniqueVisitor {
            type Value = UniqueValue;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON without duplicate keys")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
                let mut map = Map::new();
                while let Some(key) = access.next_key::<String>()? {
                    if map.contains_key(&key) {
                        return Err(de::Error::custom("duplicate JSON key"));
                    }
                    map.insert(key, access.next_value::<UniqueValue>()?.0);
                }
                Ok(UniqueValue(Value::Object(map)))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(value) = access.next_element::<UniqueValue>()? {
                    values.push(value.0);
                }
                Ok(UniqueValue(Value::Array(values)))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::String(v.into())))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::String(v)))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::Number(v.into())))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::Number(v.into())))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
                Number::from_f64(v)
                    .map(|n| UniqueValue(Value::Number(n)))
                    .ok_or_else(|| de::Error::custom("invalid number"))
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::Bool(v)))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::Null))
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                self.visit_unit()
            }
        }
        deserializer.deserialize_any(UniqueVisitor)
    }
}
pub(crate) fn parse_json(bytes: &[u8]) -> Result<Value, UpdateError> {
    serde_json::from_slice::<UniqueValue>(bytes)
        .map(|v| v.0)
        .map_err(|_| UpdateError::Metadata)
}
fn object<'a>(v: &'a Value, keys: &[&str]) -> Result<&'a Map<String, Value>, UpdateError> {
    let map = v.as_object().ok_or(UpdateError::Metadata)?;
    if map.len() != keys.len() || keys.iter().any(|key| !map.contains_key(*key)) {
        return Err(UpdateError::Metadata);
    }
    Ok(map)
}
fn text<'a>(m: &'a Map<String, Value>, key: &str) -> Result<&'a str, UpdateError> {
    m.get(key)
        .and_then(Value::as_str)
        .ok_or(UpdateError::Metadata)
}
fn number(m: &Map<String, Value>, key: &str) -> Result<u64, UpdateError> {
    m.get(key)
        .and_then(Value::as_u64)
        .ok_or(UpdateError::Metadata)
}
fn integer(m: &Map<String, Value>, key: &str) -> Result<u32, UpdateError> {
    number(m, key)?
        .try_into()
        .map_err(|_| UpdateError::Metadata)
}
fn positive(m: &Map<String, Value>, key: &str) -> Result<u32, UpdateError> {
    let n = integer(m, key)?;
    if n == 0 {
        Err(UpdateError::Metadata)
    } else {
        Ok(n)
    }
}
fn array<'a>(m: &'a Map<String, Value>, key: &str) -> Result<&'a Vec<Value>, UpdateError> {
    m.get(key)
        .and_then(Value::as_array)
        .ok_or(UpdateError::Metadata)
}
fn version(m: &Map<String, Value>) -> Result<semver::Version, UpdateError> {
    semver::Version::parse(text(m, "version")?).map_err(|_| UpdateError::Metadata)
}

pub fn verify_feed(
    envelope: &[u8],
    public_key: &[u8; 32],
    now_unix: u64,
    accepted: Option<&AcceptedFeed>,
) -> Result<VerifiedFeed, UpdateError> {
    if envelope.len() > MAX_ENVELOPE {
        return Err(UpdateError::Metadata);
    }
    let e = parse_json(envelope)?;
    let e = object(&e, &["payload", "signature"])?;
    let payload = STANDARD
        .decode(text(e, "payload")?)
        .map_err(|_| UpdateError::Metadata)?;
    let sig = STANDARD
        .decode(text(e, "signature")?)
        .map_err(|_| UpdateError::Signature)?;
    signature::UnparsedPublicKey::new(&signature::ED25519, public_key)
        .verify(&payload, &sig)
        .map_err(|_| UpdateError::Signature)?;
    let feed = validate_payload(&payload, now_unix)?;
    if accepted.is_some_and(|a| {
        feed.sequence < a.sequence
            || (feed.sequence == a.sequence && feed.payload_sha256 != a.payload_sha256)
    }) {
        return Err(UpdateError::Replay);
    }
    Ok(feed)
}

pub fn validate_payload(payload: &[u8], now_unix: u64) -> Result<VerifiedFeed, UpdateError> {
    if payload.len() > MAX_ENVELOPE {
        return Err(UpdateError::Metadata);
    }
    let value = parse_json(payload)?;
    let m = object(
        &value,
        &[
            "schema",
            "channel",
            "sequence",
            "issued_unix",
            "expires_unix",
            "releases",
            "bootstrap_from",
        ],
    )?;
    if integer(m, "schema")? != 1 || Channel::parse(text(m, "channel")?)? != CHANNEL {
        return Err(UpdateError::Metadata);
    }
    let sequence = number(m, "sequence")?;
    if sequence == 0 {
        return Err(UpdateError::Metadata);
    }
    let payload_sha256 = sha256(payload);
    let issued_unix = number(m, "issued_unix")?;
    let expires_unix = number(m, "expires_unix")?;
    if issued_unix > now_unix.saturating_add(300)
        || expires_unix <= issued_unix
        || expires_unix - issued_unix > 30 * 86400
    {
        return Err(UpdateError::Metadata);
    }
    if expires_unix <= now_unix {
        return Err(UpdateError::Expired);
    }
    let mut releases = Vec::new();
    let mut lines = BTreeSet::new();
    for value in array(m, "releases")? {
        let release = parse_release(value)?;
        if !lines.insert(release.product_line.as_str()) {
            return Err(UpdateError::Metadata);
        }
        releases.push(release);
    }
    let mut bootstrap_from = Vec::new();
    let mut baselines = BTreeSet::new();
    for value in array(m, "bootstrap_from")? {
        let b = object(
            value,
            &[
                "version",
                "target",
                "executable_sha256",
                "settings_schema",
                "installation_lock_protocol",
            ],
        )?;
        let version = version(b)?;
        let target = text(b, "target")?;
        if !TARGETS.contains(&target)
            || integer(b, "installation_lock_protocol")? != 1
            || !baselines.insert((version.clone(), target.to_owned()))
        {
            return Err(UpdateError::Metadata);
        }
        bootstrap_from.push(BootstrapFrom {
            version,
            target: target.into(),
            executable_sha256: decode_hash(text(b, "executable_sha256")?)?,
            settings_schema: positive(b, "settings_schema")?,
            installation_lock_protocol: 1,
        });
    }
    Ok(VerifiedFeed {
        sequence,
        payload_sha256,
        issued_unix,
        expires_unix,
        releases,
        bootstrap_from,
    })
}
fn parse_release(value: &Value) -> Result<Release, UpdateError> {
    let m = object(
        value,
        &[
            "product_line",
            "version",
            "updater_protocol",
            "settings_schema",
            "vault_format",
            "targets",
        ],
    )?;
    let product_line = ProductLine::parse(text(m, "product_line")?)?;
    let vault_format = match m.get("vault_format") {
        Some(Value::Null) => None,
        Some(_) => Some(positive(m, "vault_format")?),
        None => return Err(UpdateError::Metadata),
    };
    if product_line == ProductLine::R1 && vault_format.is_some() {
        return Err(UpdateError::Metadata);
    }
    let map = m
        .get("targets")
        .and_then(Value::as_object)
        .ok_or(UpdateError::Metadata)?;
    if map.is_empty() {
        return Err(UpdateError::Metadata);
    }
    let mut targets = BTreeMap::new();
    for (target, value) in map {
        if !TARGETS.contains(&target.as_str()) {
            return Err(UpdateError::Metadata);
        }
        targets.insert(target.clone(), parse_artifact(value, target)?);
    }
    Ok(Release {
        product_line,
        version: version(m)?,
        updater_protocol: positive(m, "updater_protocol")?,
        settings_schema: positive(m, "settings_schema")?,
        vault_format,
        targets,
    })
}
fn portable_path(path: &str) -> Result<String, UpdateError> {
    if path.is_empty() || path.contains(['\\', ':']) || path.chars().any(|c| c.is_control()) {
        return Err(UpdateError::Metadata);
    }
    for component in path.split('/') {
        if component.is_empty()
            || component == "."
            || component == ".."
            || component.ends_with(['.', ' '])
            || component.contains(['<', '>', '"', '|', '?', '*'])
        {
            return Err(UpdateError::Metadata);
        }
        let stem = component
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end_matches(' ')
            .to_ascii_uppercase();
        if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && matches!(stem.as_bytes()[3], b'1'..=b'9'))
        {
            return Err(UpdateError::Metadata);
        }
        if !component.is_ascii() {
            return Err(UpdateError::Metadata);
        }
    }
    Ok(path.to_ascii_lowercase())
}
fn artifact_url(url: &str) -> Result<(), UpdateError> {
    const PREFIX: &str = "https://github.com/vocweb/securevault/releases/download/";
    let rest = url.strip_prefix(PREFIX).ok_or(UpdateError::Metadata)?;
    if !url.is_ascii()
        || url.contains(['?', '#', '\\', '%'])
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
        || rest.split('/').count() < 2
        || rest
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return Err(UpdateError::Metadata);
    }
    let parsed = reqwest::Url::parse(url).map_err(|_| UpdateError::Metadata)?;
    if parsed.scheme() != "https"
        || parsed.host_str() != Some("github.com")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(UpdateError::Metadata);
    }
    Ok(())
}
fn parse_artifact(value: &Value, target: &str) -> Result<Artifact, UpdateError> {
    let m = object(value, &["url", "sha256", "size", "unpacked_size", "files"])?;
    let url = text(m, "url")?;
    artifact_url(url)?;
    let size = number(m, "size")?;
    let unpacked_size = number(m, "unpacked_size")?;
    if size == 0 || unpacked_size == 0 {
        return Err(UpdateError::Metadata);
    }
    let mut files = Vec::new();
    let mut paths = BTreeSet::new();
    let mut spellings = BTreeMap::new();
    let mut total = 0u64;
    for value in array(m, "files")? {
        let f = object(value, &["path", "size", "sha256", "executable"])?;
        let path = text(f, "path")?;
        let normalized = portable_path(path)?;
        if !paths.insert(normalized) {
            return Err(UpdateError::Metadata);
        }
        for end in path
            .match_indices('/')
            .map(|(index, _)| index)
            .chain(std::iter::once(path.len()))
        {
            let prefix = &path[..end];
            if let Some(previous) = spellings.insert(prefix.to_ascii_lowercase(), prefix) {
                if previous != prefix {
                    return Err(UpdateError::Metadata);
                }
            }
        }
        let file_size = number(f, "size")?;
        total = total.checked_add(file_size).ok_or(UpdateError::Metadata)?;
        files.push(FileEntry {
            path: PathBuf::from(path),
            size: file_size,
            sha256: decode_hash(text(f, "sha256")?)?,
            executable: f
                .get("executable")
                .and_then(Value::as_bool)
                .ok_or(UpdateError::Metadata)?,
        });
    }
    for path in &paths {
        for (index, _) in path.match_indices('/') {
            if paths.contains(&path[..index]) {
                return Err(UpdateError::Metadata);
            }
        }
    }
    if files.is_empty() || total != unpacked_size {
        return Err(UpdateError::Metadata);
    }
    let sha256 = decode_hash(text(m, "sha256")?)?;
    if target == "x86_64-unknown-linux-gnu"
        && (files.len() != 1
            || !files[0].path.to_string_lossy().ends_with(".AppImage")
            || files[0].path.components().count() != 1
            || !files[0].executable
            || files[0].size != size
            || files[0].sha256 != sha256)
    {
        return Err(UpdateError::Metadata);
    }
    Ok(Artifact {
        url: url.into(),
        sha256,
        size,
        unpacked_size,
        files,
    })
}
pub fn select_release(
    feed: &VerifiedFeed,
    installed: &InstalledRelease,
    target: &str,
) -> Result<UpdateSelection, UpdateError> {
    if !TARGETS.contains(&target) {
        return Err(UpdateError::Incompatible);
    }
    let mut same_line = UpdateOffer::Current;
    let mut transition = None;
    for release in &feed.releases {
        if release.product_line != installed.product_line
            && !(installed.product_line == ProductLine::R1
                && release.product_line == ProductLine::R2)
        {
            continue;
        }
        if !release.targets.contains_key(target) {
            return Err(UpdateError::Incompatible);
        }
        let same = release.product_line == installed.product_line;
        if same && release.version.cmp_precedence(&installed.version) != std::cmp::Ordering::Greater
        {
            continue;
        }
        let manual = release.updater_protocol > installed.updater_protocol
            || release.updater_protocol > UPDATER_PROTOCOL
            || (same
                && (release.settings_schema != installed.settings_schema
                    || release.vault_format != installed.vault_format));
        let offer = if manual {
            UpdateOffer::ManualInstallerRequired(release.clone())
        } else {
            UpdateOffer::Installable(release.clone())
        };
        if same {
            same_line = offer;
        } else {
            transition = Some(offer);
        }
    }
    Ok(UpdateSelection {
        same_line,
        transition,
    })
}
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    digest::digest(&digest::SHA256, bytes)
        .as_ref()
        .try_into()
        .expect("SHA256 length")
}
pub fn hash_file(path: &Path) -> Result<([u8; 32], u64), UpdateError> {
    let mut file = File::open(path).map_err(|_| UpdateError::Download)?;
    let mut context = digest::Context::new(&digest::SHA256);
    let mut buffer = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = match file.read(&mut buffer) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(UpdateError::Download),
        };
        if n == 0 {
            break;
        }
        size = size.checked_add(n as u64).ok_or(UpdateError::Download)?;
        context.update(&buffer[..n]);
    }
    Ok((
        context.finish().as_ref().try_into().expect("SHA256 length"),
        size,
    ))
}
pub fn encode_hash(hash: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(64);
    for byte in hash {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 15) as usize] as char);
    }
    output
}
pub fn decode_hash(hash: &str) -> Result<[u8; 32], UpdateError> {
    if hash.len() != 64 {
        return Err(UpdateError::Metadata);
    }
    let mut output = [0u8; 32];
    fn nibble(b: u8) -> Result<u8, UpdateError> {
        match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            b'A'..=b'F' => Ok(b - b'A' + 10),
            _ => Err(UpdateError::Metadata),
        }
    }
    for (index, pair) in hash.as_bytes().chunks_exact(2).enumerate() {
        output[index] = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Ok(output)
}
