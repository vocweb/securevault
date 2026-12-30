mod identity;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod platform;
mod transaction;
#[cfg(target_os = "windows")]
mod windows;

use super::{InstalledRelease, StoredCandidate, UpdateError};
use std::path::PathBuf;

pub use identity::{
    bootstrap_identity, helper_executable, installed_executable, load_identity,
    managed_install_path, save_identity, validate_identity,
};
use identity::{identity_value, parse_identity, validate_identity_scope};
use platform::{
    commit_payload, parent_start_time, rollback_payload, stage_artifact, staged_helper,
    verify_staged, wait_for_parent,
};
pub use transaction::{
    cancel_prepared, install_verified, prepare_install, read_request, recover_after_parent,
    recover_pending, spawn_helper, spawn_recovery, startup_preflight, write_request,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageKind {
    MacosDmg,
    WindowsZip,
    LinuxAppImage,
}
impl PackageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MacosDmg => "macos-dmg",
            Self::WindowsZip => "windows-zip",
            Self::LinuxAppImage => "linux-appimage",
        }
    }
    pub fn parse(value: &str) -> Result<Self, UpdateError> {
        match value {
            "macos-dmg" => Ok(Self::MacosDmg),
            "windows-zip" => Ok(Self::WindowsZip),
            "linux-appimage" => Ok(Self::LinuxAppImage),
            _ => Err(UpdateError::Metadata),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallIntent {
    SameLine,
    ToR2,
}
impl InstallIntent {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SameLine => "same-line",
            Self::ToR2 => "to-r2",
        }
    }
    pub fn parse(value: &str) -> Result<Self, UpdateError> {
        match value {
            "same-line" => Ok(Self::SameLine),
            "to-r2" => Ok(Self::ToR2),
            _ => Err(UpdateError::Metadata),
        }
    }
}

#[derive(Clone, Debug)]
pub struct InstallIdentity {
    pub config_dir: PathBuf,
    pub install_path: PathBuf,
    pub target: String,
    pub owner: String,
    pub package: PackageKind,
    pub installed: Option<InstalledRelease>,
    pub executable_sha256: Option<[u8; 32]>,
}

#[derive(Clone, Debug)]
pub struct InstallRequest {
    pub identity: InstallIdentity,
    pub candidate: StoredCandidate,
    pub intent: InstallIntent,
    pub transaction_dir: PathBuf,
    pub parent_pid: u32,
    pub parent_start: u64,
    pub restart: bool,
}

#[derive(Clone, Debug)]
pub struct InstallReceipt {
    pub installed: InstalledRelease,
    pub install_path: PathBuf,
    pub restart: bool,
}

pub fn probe_json() -> serde_json::Value {
    let installed = InstalledRelease::current();
    serde_json::json!({
        "updater_protocol": installed.updater_protocol,
        "product_line": installed.product_line.as_str(),
        "version": installed.version.to_string(),
        "settings_schema": installed.settings_schema,
        "vault_format": installed.vault_format,
        "target": super::TARGET,
    })
}
