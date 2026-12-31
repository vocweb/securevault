use super::{AcceptedFeed, ProductLine, UpdateError, decode_hash, encode_hash};
use crate::local::{Error, Target};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use std::{
    fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

const MAX_FILE: u64 = 512 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UpdatePreferences {
    pub auto_update: bool,
}

impl UpdatePreferences {
    pub fn load(path: &Path) -> Result<Self, UpdateError> {
        let target = read_target(path).map_err(|_| UpdateError::ConsentRequired)?;
        match target
            .as_ref()
            .map(Target::settings_bytes)
            .transpose()
            .map_err(|_| UpdateError::ConsentRequired)?
            .flatten()
        {
            Some(bytes) => parse_preferences(bytes).map_err(|_| UpdateError::ConsentRequired),
            None => Ok(Self::default()),
        }
    }
}

pub fn set_auto_update(path: &Path, enabled: bool) -> Result<UpdatePreferences, UpdateError> {
    let target = writable_target(path).map_err(|_| UpdateError::ConsentRequired)?;
    if let Some(bytes) = target
        .settings_bytes()
        .map_err(|_| UpdateError::ConsentRequired)?
    {
        parse_preferences(bytes).map_err(|_| UpdateError::ConsentRequired)?;
    }
    let bytes = serde_json::to_vec(&json!({"schema":1,"auto_update":enabled}))
        .map_err(|_| UpdateError::ConsentRequired)?;
    target
        .save_settings(bytes)
        .map_err(|_| UpdateError::ConsentRequired)?;
    Ok(UpdatePreferences {
        auto_update: enabled,
    })
}

#[derive(Clone, Debug)]
pub struct StoredCandidate {
    pub envelope: Vec<u8>,
    pub artifact_path: PathBuf,
    pub product_line: ProductLine,
    pub version: semver::Version,
    pub automatic: bool,
}

#[derive(Clone, Debug, Default)]
pub struct UpdateState {
    pub accepted: Option<AcceptedFeed>,
    pub candidate: Option<StoredCandidate>,
    pub transaction: Option<PathBuf>,
}

impl UpdateState {
    pub fn load(path: &Path) -> Result<Self, UpdateError> {
        let target = read_target(path).map_err(|_| UpdateError::RecoveryRequired)?;
        match target
            .as_ref()
            .map(Target::settings_bytes)
            .transpose()
            .map_err(|_| UpdateError::RecoveryRequired)?
            .flatten()
        {
            Some(bytes) => parse_state(bytes).map_err(|_| UpdateError::RecoveryRequired),
            None => Ok(Self::default()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), UpdateError> {
        let build = || -> Result<Vec<u8>, ()> {
            let accepted = self.accepted.as_ref().map(|accepted| json!({"sequence":accepted.sequence,"payload_sha256hex":encode_hash(&accepted.payload_sha256)}));
            let candidate = self.candidate.as_ref().map(|candidate| {
                validate_path(&candidate.artifact_path)?;
                if candidate.envelope.len() > 256 * 1024 { return Err(()); }
                Ok(json!({"envelope":STANDARD.encode(&candidate.envelope),"artifact_path":candidate.artifact_path.to_str().ok_or(())?,"product_line":candidate.product_line.as_str(),"version":candidate.version.to_string(),"automatic":candidate.automatic}))
            }).transpose()?;
            if let Some(path) = &self.transaction {
                validate_path(path)?;
            }
            let transaction = self
                .transaction
                .as_ref()
                .map(|p| p.to_str().ok_or(()))
                .transpose()?;
            let bytes = serde_json::to_vec(&json!({"schema":1,"accepted":accepted,"candidate":candidate,"transaction":transaction})).map_err(|_| ())?;
            if bytes.len() as u64 > MAX_FILE {
                return Err(());
            }
            Ok(bytes)
        };
        let bytes = build().map_err(|_| UpdateError::RecoveryRequired)?;
        let target = writable_target(path).map_err(|_| UpdateError::RecoveryRequired)?;
        if let Some(previous) = target
            .settings_bytes()
            .map_err(|_| UpdateError::RecoveryRequired)?
        {
            parse_state(previous).map_err(|_| UpdateError::RecoveryRequired)?;
        }
        target
            .save_settings(bytes)
            .map_err(|_| UpdateError::RecoveryRequired)
    }
}

fn validate_path(path: &Path) -> Result<(), ()> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(());
    }
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(());
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if meta.file_attributes() & 0x400 != 0 {
                        return Err(());
                    }
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(_) => return Err(()),
        }
    }
    Ok(())
}

fn read_target(path: &Path) -> Result<Option<Target>, ()> {
    validate_path(path)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() || meta.len() > MAX_FILE => return Err(()),
        Ok(_) => (),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    }
    let target = Target::read(path).map_err(|_| ())?;
    if target
        .settings_bytes()
        .map_err(|_| ())?
        .is_some_and(|bytes| bytes.len() as u64 > MAX_FILE)
    {
        return Err(());
    }
    Ok(Some(target))
}

fn writable_target(path: &Path) -> Result<Target, ()> {
    if let Some(target) = read_target(path)? {
        return Ok(target);
    }
    fs::create_dir_all(path.parent().ok_or(())?).map_err(|_| ())?;
    validate_path(path)?;
    let target = Target::read(path).map_err(|_: Error| ())?;
    if target
        .settings_bytes()
        .map_err(|_| ())?
        .is_some_and(|bytes| bytes.len() as u64 > MAX_FILE)
    {
        return Err(());
    }
    Ok(target)
}

fn object(value: Value, keys: &[&str]) -> Result<Map<String, Value>, ()> {
    let Value::Object(map) = value else {
        return Err(());
    };
    if map.len() != keys.len() || keys.iter().any(|key| !map.contains_key(*key)) {
        return Err(());
    }
    Ok(map)
}

fn parse_preferences(bytes: &[u8]) -> Result<UpdatePreferences, ()> {
    let map = object(parse(bytes)?, &["schema", "auto_update"])?;
    if map["schema"].as_u64() != Some(1) {
        return Err(());
    }
    Ok(UpdatePreferences {
        auto_update: map["auto_update"].as_bool().ok_or(())?,
    })
}

fn parse_state(bytes: &[u8]) -> Result<UpdateState, ()> {
    let mut map = object(
        parse(bytes)?,
        &["schema", "accepted", "candidate", "transaction"],
    )?;
    if map["schema"].as_u64() != Some(1) {
        return Err(());
    }
    let accepted = match map.remove("accepted").ok_or(())? {
        Value::Null => None,
        value => {
            let value = object(value, &["sequence", "payload_sha256hex"])?;
            Some(AcceptedFeed {
                sequence: value["sequence"].as_u64().ok_or(())?,
                payload_sha256: decode_hash(value["payload_sha256hex"].as_str().ok_or(())?)
                    .map_err(|_| ())?,
            })
        }
    };
    let candidate = match map.remove("candidate").ok_or(())? {
        Value::Null => None,
        value => {
            let value = object(
                value,
                &[
                    "envelope",
                    "artifact_path",
                    "product_line",
                    "version",
                    "automatic",
                ],
            )?;
            let artifact_path = PathBuf::from(value["artifact_path"].as_str().ok_or(())?);
            validate_path(&artifact_path)?;
            let envelope = STANDARD
                .decode(value["envelope"].as_str().ok_or(())?)
                .map_err(|_| ())?;
            if envelope.len() > 256 * 1024 {
                return Err(());
            }
            Some(StoredCandidate {
                envelope,
                automatic: value["automatic"].as_bool().ok_or(())?,
                artifact_path,
                product_line: ProductLine::parse(value["product_line"].as_str().ok_or(())?)
                    .map_err(|_| ())?,
                version: value["version"]
                    .as_str()
                    .ok_or(())?
                    .parse()
                    .map_err(|_| ())?,
            })
        }
    };
    let transaction = match map.remove("transaction").ok_or(())? {
        Value::Null => None,
        Value::String(value) => {
            let path = PathBuf::from(value);
            validate_path(&path)?;
            Some(path)
        }
        _ => return Err(()),
    };
    Ok(UpdateState {
        accepted,
        candidate,
        transaction,
    })
}

fn parse(bytes: &[u8]) -> Result<Value, ()> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(());
    }
    super::manifest::parse_json(bytes).map_err(|_| ())
}
