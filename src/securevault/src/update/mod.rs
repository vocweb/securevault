pub mod install;
mod preferences;
pub mod service;
mod transport;
pub use preferences::*;
pub use service::*;

mod manifest;
pub use manifest::*;

pub const UPDATER_PROTOCOL: u32 = 1;
pub const SETTINGS_SCHEMA: u32 = 1;
pub const PRODUCT_LINE: ProductLine = ProductLine::R1;
pub const CHANNEL: Channel = Channel::Beta;

#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
pub const TARGET: &str = "aarch64-apple-darwin";
#[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
pub const TARGET: &str = "x86_64-pc-windows-msvc";
#[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
pub const TARGET: &str = "x86_64-unknown-linux-gnu";
#[cfg(not(any(
    all(target_arch = "aarch64", target_os = "macos"),
    all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"),
    all(target_arch = "x86_64", target_os = "linux", target_env = "gnu")
)))]
pub const TARGET: &str = "unsupported";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProductLine {
    R1,
    R2,
}
impl ProductLine {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::R1 => "r1",
            Self::R2 => "r2",
        }
    }
    pub fn parse(value: &str) -> Result<Self, UpdateError> {
        match value {
            "r1" => Ok(Self::R1),
            "r2" => Ok(Self::R2),
            _ => Err(UpdateError::Metadata),
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channel {
    Beta,
}
impl Channel {
    pub fn as_str(self) -> &'static str {
        "beta"
    }
    pub fn parse(value: &str) -> Result<Self, UpdateError> {
        match value {
            "beta" => Ok(Self::Beta),
            _ => Err(UpdateError::Metadata),
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateError {
    ConsentRequired,
    Metadata,
    Signature,
    Expired,
    Replay,
    Incompatible,
    Network,
    Download,
    Scope,
    Running,
    Drafts,
    Interrupted,
    Install,
    RecoveryRequired,
}
impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for UpdateError {}
