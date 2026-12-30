use super::{Artifact, UpdateError};
use ring::digest::{Context, SHA256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

pub const FEED_URL: &str =
    "https://raw.githubusercontent.com/vocweb/securevault/update-feed/beta.json";
const MAX_FEED: usize = 256 * 1024;

#[derive(Clone)]
pub(super) struct Transport {
    client: reqwest::Client,
    #[cfg(test)]
    endpoint: Option<String>,
}

fn safe_url(url: &reqwest::Url, feed: bool) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
        || (feed && url.as_str() == FEED_URL)
}

impl Transport {
    pub(super) fn new() -> Result<Self, UpdateError> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .user_agent("SecureVault-Updater/1")
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(1800))
            .referer(false)
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() > 5 || !safe_url(attempt.url(), false) {
                    attempt.error("update redirect rejected")
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .map_err(|_| UpdateError::Network)?;
        Ok(Self {
            client,
            #[cfg(test)]
            endpoint: None,
        })
    }
    #[cfg(test)]
    pub(super) fn testing(endpoint: String) -> Self {
        Self {
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
            endpoint: Some(endpoint),
        }
    }
    pub(super) async fn feed(&self) -> Result<Vec<u8>, UpdateError> {
        #[cfg(not(test))]
        let endpoint = FEED_URL;
        #[cfg(test)]
        let endpoint = self.endpoint.as_deref().unwrap_or(FEED_URL);
        let mut response = self
            .client
            .get(endpoint)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| UpdateError::Network)?;
        if response
            .content_length()
            .is_some_and(|size| size > MAX_FEED as u64)
        {
            return Err(UpdateError::Metadata);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| UpdateError::Network)? {
            if chunk.len() > MAX_FEED - bytes.len() {
                return Err(UpdateError::Metadata);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    pub(super) async fn download(
        &self,
        artifact: &Artifact,
        path: &Path,
        progress: impl Fn(u64, u64),
    ) -> Result<PartialFile, UpdateError> {
        let url = reqwest::Url::parse(&artifact.url).map_err(|_| UpdateError::Download)?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let permitted = safe_url(&url, false)
            && url.host_str() == Some("github.com")
            && url
                .path()
                .starts_with("/vocweb/securevault/releases/download/");
        #[cfg(test)]
        let permitted = permitted
            || self
                .endpoint
                .as_ref()
                .is_some_and(|endpoint| artifact.url == *endpoint);
        if !permitted {
            return Err(UpdateError::Scope);
        }
        #[cfg(test)]
        let url = if let Some(endpoint) = &self.endpoint {
            reqwest::Url::parse(endpoint).map_err(|_| UpdateError::Download)?
        } else {
            url
        };
        let mut file = options.open(path).map_err(|_| UpdateError::Download)?;
        let guard = PartialFile {
            path: path.to_owned(),
            retain: false,
        };
        let mut response = self
            .client
            .get(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| UpdateError::Network)?;
        if response
            .content_length()
            .is_some_and(|size| size != artifact.size)
        {
            return Err(UpdateError::Download);
        }
        let mut hash = Context::new(&SHA256);
        let mut received = 0u64;
        let mut percent = 101;
        while let Some(chunk) = response.chunk().await.map_err(|_| UpdateError::Network)? {
            received = received
                .checked_add(chunk.len() as u64)
                .ok_or(UpdateError::Download)?;
            if received > artifact.size {
                return Err(UpdateError::Download);
            }
            hash.update(&chunk);
            file.write_all(&chunk).map_err(|_| UpdateError::Download)?;
            let next = ((received as u128 * 100) / artifact.size.max(1) as u128) as u64;
            if percent != next {
                percent = next;
                progress(received, artifact.size);
            }
        }
        if received != artifact.size || hash.finish().as_ref() != artifact.sha256 {
            return Err(UpdateError::Download);
        }
        file.sync_all().map_err(|_| UpdateError::Download)?;
        Ok(guard)
    }
}

#[derive(Debug)]
pub(super) struct PartialFile {
    path: PathBuf,
    retain: bool,
}
impl PartialFile {
    pub(super) fn retain(mut self) {
        self.retain = true;
    }
}
impl Drop for PartialFile {
    fn drop(&mut self) {
        if !self.retain {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub(super) fn verify_artifact(path: &Path, artifact: &Artifact) -> Result<(), UpdateError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| UpdateError::Download)?;
    if !metadata.is_file() || metadata.len() != artifact.size {
        return Err(UpdateError::Download);
    }
    let mut file = File::open(path).map_err(|_| UpdateError::Download)?;
    let mut hash = Context::new(&SHA256);
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let size = file.read(&mut buffer).map_err(|_| UpdateError::Download)?;
        if size == 0 {
            break;
        }
        hash.update(&buffer[..size]);
    }
    if hash.finish().as_ref() != artifact.sha256 {
        return Err(UpdateError::Download);
    }
    Ok(())
}
