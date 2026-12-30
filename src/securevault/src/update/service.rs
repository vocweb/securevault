use super::{
    preferences::{StoredCandidate, UpdatePreferences, UpdateState, set_auto_update},
    transport::{Transport, verify_artifact},
    *,
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const PUBLIC_KEY: &[u8; 32] = include_bytes!("../../assets/updates/beta.pub");
const INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckMode {
    Automatic,
    Manual,
}
#[derive(Clone, Debug)]
pub enum UpdateStatus {
    Disabled,
    Idle,
    Checking,
    Available,
    Downloading { received: u64, total: u64 },
    Ready,
    Closing,
    Installing,
    Failed(UpdateError),
}
#[derive(Clone, Debug)]
pub struct UpdateSnapshot {
    pub status: UpdateStatus,
    pub selection: Option<UpdateSelection>,
    pub ready: Option<StoredCandidate>,
}
struct Shared {
    snapshot: UpdateSnapshot,
    state: UpdateState,
    automatic: bool,
    manual: bool,
    generation: u64,
    busy: bool,
    feed: Option<(Vec<u8>, VerifiedFeed)>,
    transition: Option<([u8; 32], String)>,
}
#[derive(Clone)]
struct Context {
    shared: Arc<Mutex<Shared>>,
    events: async_channel::Sender<UpdateSnapshot>,
    state_path: PathBuf,
    dir: PathBuf,
    installed: InstalledRelease,
    #[cfg(test)]
    test_transport: Option<Transport>,
    #[cfg(test)]
    test_key: Option<[u8; 32]>,
}
impl Context {
    fn transport(&self) -> Result<Transport, UpdateError> {
        #[cfg(test)]
        if let Some(transport) = &self.test_transport {
            return Ok(transport.clone());
        }
        Transport::new()
    }
    fn key(&self) -> &[u8; 32] {
        #[cfg(test)]
        if let Some(key) = &self.test_key {
            return key;
        }
        PUBLIC_KEY
    }
}
enum Command {
    Check(u64, bool),
    Download(u64, Release),
    Install(
        u64,
        async_channel::Sender<Result<StoredCandidate, UpdateError>>,
    ),
    ValidateReady(u64),
    Reload(u64),
    Cancel,
    Automatic,
    Stop,
}
pub struct UpdateService {
    context: Context,
    commands: async_channel::Sender<Command>,
    events: async_channel::Receiver<UpdateSnapshot>,
    worker: Option<thread::JoinHandle<()>>,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn publish(context: &Context, shared: &Shared) {
    let _ = context.events.try_send(shared.snapshot.clone());
}
fn terminal(status: &UpdateStatus) -> bool {
    matches!(status, UpdateStatus::Closing | UpdateStatus::Installing)
}
fn release_key(release: &Release) -> String {
    format!(
        "{}:{}:{}",
        release.product_line.as_str(),
        release.version,
        TARGET
    )
}
fn offered(selection: &UpdateSelection, release: &Release) -> bool {
    let same =
        |offer: &UpdateOffer| matches!(offer, UpdateOffer::Installable(value) if value == release);
    same(&selection.same_line) || selection.transition.as_ref().is_some_and(same)
}

fn restore_candidate(
    state: &mut UpdateState,
    state_path: &std::path::Path,
    installed: &InstalledRelease,
    key: &[u8; 32],
    now_unix: u64,
) -> Result<Option<(Vec<u8>, VerifiedFeed, UpdateSelection)>, UpdateError> {
    if state.transaction.is_some() {
        return Err(UpdateError::RecoveryRequired);
    }
    let Some(candidate) = &state.candidate else {
        return Ok(None);
    };
    let accepted = state
        .accepted
        .as_ref()
        .ok_or(UpdateError::RecoveryRequired)?;
    let verified = match verify_feed(&candidate.envelope, key, now_unix, Some(accepted)) {
        Ok(feed) => feed,
        Err(UpdateError::Expired) => {
            // 日本語: 期限切れでも構造とリプレイ検査を完了してから候補だけを無効化する。
            // Tiếng Việt: Dù hết hạn, kiểm đủ cấu trúc và chống phát lại trước khi bỏ ứng viên.
            let issued = (|| {
                use base64::{Engine, engine::general_purpose::STANDARD};
                let envelope: serde_json::Value =
                    serde_json::from_slice(&candidate.envelope).ok()?;
                let payload = STANDARD.decode(envelope.get("payload")?.as_str()?).ok()?;
                let payload: serde_json::Value = serde_json::from_slice(&payload).ok()?;
                payload.get("issued_unix")?.as_u64()
            })()
            .ok_or(UpdateError::RecoveryRequired)?;
            let feed = verify_feed(&candidate.envelope, key, issued, Some(accepted))
                .map_err(|_| UpdateError::RecoveryRequired)?;
            let selected = select_release(&feed, installed, TARGET)
                .map_err(|_| UpdateError::RecoveryRequired)?;
            if !feed.releases.iter().any(|release| {
                release.product_line == candidate.product_line
                    && release.version == candidate.version
                    && offered(&selected, release)
            }) {
                return Err(UpdateError::RecoveryRequired);
            }
            let mut cleared = state.clone();
            cleared.candidate = None;
            cleared.save(state_path)?;
            *state = cleared;
            return Ok(None);
        }
        Err(_) => return Err(UpdateError::RecoveryRequired),
    };
    let selected =
        select_release(&verified, installed, TARGET).map_err(|_| UpdateError::RecoveryRequired)?;
    if !verified.releases.iter().any(|release| {
        release.product_line == candidate.product_line
            && release.version == candidate.version
            && offered(&selected, release)
    }) {
        return Err(UpdateError::RecoveryRequired);
    }
    Ok(Some((candidate.envelope.clone(), verified, selected)))
}

impl UpdateService {
    pub fn new(config_dir: PathBuf, installed: InstalledRelease) -> Result<Self, UpdateError> {
        let preferences = UpdatePreferences::load(&config_dir.join("updates.json"))?;
        let state_path = config_dir.join("update-state.json");
        let mut state = UpdateState::load(&state_path)?;
        let restored = restore_candidate(&mut state, &state_path, &installed, PUBLIC_KEY, now())?;
        let (feed, selection) = match restored {
            Some((envelope, verified, selected)) => (Some((envelope, verified)), Some(selected)),
            None => (None, None),
        };
        let status = if preferences.auto_update {
            UpdateStatus::Idle
        } else {
            UpdateStatus::Disabled
        };
        let snapshot = UpdateSnapshot {
            status,
            selection,
            ready: None,
        };
        let (events_tx, events) = async_channel::unbounded();
        let context = Context {
            shared: Arc::new(Mutex::new(Shared {
                snapshot,
                state,
                automatic: preferences.auto_update,
                manual: false,
                generation: 0,
                busy: false,
                feed,
                transition: None,
            })),
            events: events_tx,
            state_path,
            dir: config_dir,
            installed,
            #[cfg(test)]
            test_transport: None,
            #[cfg(test)]
            test_key: None,
        };
        let (commands, receiver) = async_channel::unbounded();
        let worker_context = context.clone();
        let worker = thread::Builder::new()
            .name("securevault-updater".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime.block_on(worker(worker_context, receiver)),
                    Err(_) => {
                        let mut shared = worker_context.shared.lock().unwrap();
                        shared.snapshot.status = UpdateStatus::Failed(UpdateError::Network);
                        publish(&worker_context, &shared);
                    }
                }
            })
            .map_err(|_| UpdateError::Network)?;
        let service = Self {
            context,
            commands,
            events,
            worker: Some(worker),
        };
        if service
            .context
            .shared
            .lock()
            .unwrap()
            .state
            .candidate
            .is_some()
        {
            service
                .commands
                .try_send(Command::ValidateReady(0))
                .map_err(|_| UpdateError::Interrupted)?;
        }
        if preferences.auto_update {
            service
                .commands
                .try_send(Command::Automatic)
                .map_err(|_| UpdateError::Interrupted)?;
        }
        Ok(service)
    }
    pub fn snapshot(&self) -> UpdateSnapshot {
        self.context.shared.lock().unwrap().snapshot.clone()
    }
    pub fn can_install_on_quit(&self) -> bool {
        let shared = self.context.shared.lock().unwrap();
        shared.automatic
            && matches!(shared.snapshot.status, UpdateStatus::Ready)
            && shared.snapshot.ready.as_ref().is_some_and(|candidate| {
                candidate.automatic && candidate.product_line == self.context.installed.product_line
            })
    }
    pub fn events(&self) -> async_channel::Receiver<UpdateSnapshot> {
        self.events.clone()
    }
    pub fn authorize_manual_check(&self) {
        self.context.shared.lock().unwrap().manual = true;
    }
    pub fn check(&self, mode: CheckMode) -> Result<(), UpdateError> {
        let mut shared = self.context.shared.lock().unwrap();
        if terminal(&shared.snapshot.status) || shared.busy {
            return Err(UpdateError::Running);
        }
        let allowed = match mode {
            CheckMode::Automatic => shared.automatic,
            CheckMode::Manual => std::mem::take(&mut shared.manual),
        };
        if !allowed {
            return Err(UpdateError::ConsentRequired);
        }
        shared.busy = true;
        self.commands
            .try_send(Command::Check(
                shared.generation,
                mode == CheckMode::Automatic,
            ))
            .map_err(|_| UpdateError::Interrupted)
    }
    pub fn set_automatic(&self, enabled: bool) -> Result<(), UpdateError> {
        let mut shared = self.context.shared.lock().unwrap();
        set_auto_update(&self.context.dir.join("updates.json"), enabled)?;
        shared.automatic = enabled;
        if !enabled && !terminal(&shared.snapshot.status) {
            let result = cancel(&self.context, &mut shared);
            let cancelled = self
                .commands
                .try_send(Command::Cancel)
                .map_err(|_| UpdateError::Interrupted);
            if let Err(error) = result {
                shared.snapshot.status = UpdateStatus::Failed(error.clone());
                publish(&self.context, &shared);
                return Err(error);
            }
            cancelled?;
        } else if enabled {
            self.commands
                .try_send(Command::Automatic)
                .map_err(|_| UpdateError::Interrupted)?;
        }
        Ok(())
    }
    pub fn transition_challenge(&self, release: &Release) -> Result<[u8; 32], UpdateError> {
        let shared = self.context.shared.lock().unwrap();
        let (_, feed) = shared.feed.as_ref().ok_or(UpdateError::ConsentRequired)?;
        if release.product_line == self.context.installed.product_line
            || !shared
                .snapshot
                .selection
                .as_ref()
                .is_some_and(|s| offered(s, release))
        {
            return Err(UpdateError::Incompatible);
        }
        Ok(feed.payload_sha256)
    }
    pub fn transition_authorized(&self, release: &Release) -> bool {
        let shared = self.context.shared.lock().unwrap();
        shared.feed.as_ref().is_some_and(|(_, feed)| {
            shared.transition.as_ref() == Some(&(feed.payload_sha256, release_key(release)))
                && shared
                    .snapshot
                    .selection
                    .as_ref()
                    .is_some_and(|s| offered(s, release))
        })
    }
    pub fn authorize_transition(
        &self,
        release: &Release,
        expected_feed: [u8; 32],
    ) -> Result<(), UpdateError> {
        let mut shared = self.context.shared.lock().unwrap();
        let (_, feed) = shared.feed.as_ref().ok_or(UpdateError::ConsentRequired)?;
        if feed.payload_sha256 != expected_feed {
            return Err(UpdateError::ConsentRequired);
        }
        if release.product_line == self.context.installed.product_line
            || !shared
                .snapshot
                .selection
                .as_ref()
                .is_some_and(|s| offered(s, release))
        {
            return Err(UpdateError::Incompatible);
        }
        shared.transition = Some((feed.payload_sha256, release_key(release)));
        Ok(())
    }
    pub fn download(&self, release: Release) -> Result<(), UpdateError> {
        let mut shared = self.context.shared.lock().unwrap();
        if shared.busy || terminal(&shared.snapshot.status) {
            return Err(UpdateError::Running);
        }
        let (_, feed) = shared.feed.as_ref().ok_or(UpdateError::Metadata)?;
        if !shared
            .snapshot
            .selection
            .as_ref()
            .is_some_and(|s| offered(s, &release))
        {
            return Err(UpdateError::Incompatible);
        }
        if release.product_line != self.context.installed.product_line
            && shared.transition.as_ref() != Some(&(feed.payload_sha256, release_key(&release)))
        {
            return Err(UpdateError::ConsentRequired);
        }
        let canonical = feed
            .releases
            .iter()
            .find(|r| release_key(r) == release_key(&release))
            .ok_or(UpdateError::Metadata)?
            .clone();
        shared.busy = true;
        self.commands
            .try_send(Command::Download(shared.generation, canonical))
            .map_err(|_| UpdateError::Interrupted)
    }
    pub fn cancel_network(&self) {
        let mut shared = self.context.shared.lock().unwrap();
        if terminal(&shared.snapshot.status) {
            return;
        }
        if let Err(error) = cancel(&self.context, &mut shared) {
            shared.snapshot.status = UpdateStatus::Failed(error);
            publish(&self.context, &shared);
        }
        let _ = self.commands.try_send(Command::Cancel);
    }
    pub async fn request_install(&self) -> Result<StoredCandidate, UpdateError> {
        let (sender, receiver) = async_channel::bounded(1);
        {
            let mut shared = self.context.shared.lock().unwrap();
            if shared.busy || !matches!(shared.snapshot.status, UpdateStatus::Ready) {
                return Err(UpdateError::Install);
            }
            shared.busy = true;
            self.commands
                .try_send(Command::Install(shared.generation, sender))
                .map_err(|_| UpdateError::Interrupted)?;
        }
        receiver
            .recv()
            .await
            .map_err(|_| UpdateError::Interrupted)?
    }
    pub fn suspend_installation(&self) {
        let mut shared = self.context.shared.lock().unwrap();
        shared.generation += 1;
        shared.busy = false;
        shared.manual = false;
        shared.transition = None;
        shared.snapshot.status = UpdateStatus::Closing;
        let _ = self.commands.try_send(Command::Cancel);
        publish(&self.context, &shared);
    }
    pub fn installation_cancelled(&self) {
        let mut shared = self.context.shared.lock().unwrap();
        if matches!(shared.snapshot.status, UpdateStatus::Closing) {
            shared.generation += 1;
            shared.busy = true;
            let _ = self.commands.try_send(Command::Reload(shared.generation));
        }
    }
    pub fn mark_installing(&self) {
        let mut shared = self.context.shared.lock().unwrap();
        if matches!(shared.snapshot.status, UpdateStatus::Closing) {
            shared.snapshot.status = UpdateStatus::Installing;
            publish(&self.context, &shared);
        }
    }
}
impl Drop for UpdateService {
    fn drop(&mut self) {
        self.context.shared.lock().unwrap().generation += 1;
        let _ = self.commands.try_send(Command::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn cancel(context: &Context, shared: &mut Shared) -> Result<(), UpdateError> {
    shared.generation += 1;
    shared.busy = false;
    shared.manual = false;
    shared.transition = None;
    shared.state.candidate = None;
    shared.snapshot.ready = None;
    shared.snapshot.status = if shared.automatic {
        UpdateStatus::Idle
    } else {
        UpdateStatus::Disabled
    };
    shared.state.save(&context.state_path)?;
    publish(context, shared);
    Ok(())
}
async fn worker(context: Context, commands: async_channel::Receiver<Command>) {
    let mut job: Option<tokio::task::JoinHandle<()>> = None;
    let mut deadline = tokio::time::Instant::now() + INTERVAL;
    loop {
        let command = match tokio::time::timeout_at(deadline, commands.recv()).await {
            Ok(Ok(command)) => command,
            Ok(Err(_)) => break,
            Err(_) => Command::Automatic,
        };
        if matches!(command, Command::Stop) {
            break;
        }
        if matches!(command, Command::Cancel) {
            if let Some(task) = job.take() {
                task.abort();
                let _ = task.await;
            }
            continue;
        }
        let (generation, operation) = match command {
            Command::Automatic => {
                deadline = tokio::time::Instant::now() + INTERVAL;
                let mut shared = context.shared.lock().unwrap();
                if !shared.automatic
                    || shared.busy
                    || terminal(&shared.snapshot.status)
                    || shared.state.candidate.is_some()
                {
                    continue;
                }
                shared.busy = true;
                (shared.generation, None)
            }
            Command::Check(generation, automatic) => {
                if let Some(task) = job.take() {
                    task.abort();
                    let _ = task.await;
                }
                let context = context.clone();
                job = Some(tokio::spawn(async move {
                    run_check(context, generation, automatic).await;
                }));
                continue;
            }
            Command::Download(generation, release) => (generation, Some(release)),
            Command::Install(generation, reply) => {
                let result = revalidate_install(&context, generation);
                if let Err(error) = &result {
                    failed(&context, generation, error.clone());
                }
                let _ = reply.try_send(result);
                continue;
            }
            Command::Reload(generation) => {
                if let Err(error) = reload_state(&context, generation) {
                    failed(&context, generation, error);
                }
                continue;
            }
            Command::ValidateReady(generation) => {
                let result = validate_restored(&context, generation);
                if let Err(error) = result {
                    failed(&context, generation, error);
                }
                continue;
            }
            _ => continue,
        };
        if let Some(task) = job.take() {
            task.abort();
            let _ = task.await;
        }
        let context = context.clone();
        job = Some(tokio::spawn(async move {
            if let Some(release) = operation {
                finish_download(context, generation, release, false).await;
            } else {
                run_check(context, generation, true).await;
            }
        }));
    }
    if let Some(task) = job {
        task.abort();
        let _ = task.await;
    }
}
fn failed(context: &Context, generation: u64, error: UpdateError) {
    let mut shared = context.shared.lock().unwrap();
    if shared.generation != generation {
        return;
    }
    shared.busy = false;
    shared.snapshot.status = UpdateStatus::Failed(error);
    publish(context, &shared);
}
async fn run_check(context: Context, generation: u64, automatic: bool) {
    let accepted = {
        let mut shared = context.shared.lock().unwrap();
        if shared.generation != generation {
            return;
        }
        shared.snapshot.status = UpdateStatus::Checking;
        publish(&context, &shared);
        shared.state.accepted.clone()
    };
    let result = async {
        let transport = context.transport()?;
        let envelope = transport.feed().await?;
        let feed = verify_feed(&envelope, context.key(), now(), accepted.as_ref())?;
        let selection = select_release(&feed, &context.installed, TARGET)?;
        Ok::<_, UpdateError>((envelope, feed, selection))
    }
    .await;
    let download = match result {
        Err(error) => {
            failed(&context, generation, error);
            return;
        }
        Ok((envelope, feed, selection)) => {
            let mut shared = context.shared.lock().unwrap();
            if shared.generation != generation {
                return;
            }
            if shared
                .state
                .accepted
                .as_ref()
                .is_none_or(|accepted| accepted.payload_sha256 != feed.payload_sha256)
            {
                shared.state.candidate = None;
                shared.snapshot.ready = None;
            }
            shared.state.accepted = Some(AcceptedFeed {
                sequence: feed.sequence,
                payload_sha256: feed.payload_sha256,
            });
            if let Err(error) = shared.state.save(&context.state_path) {
                drop(shared);
                failed(&context, generation, error);
                return;
            }
            let download = if automatic && shared.automatic && shared.state.candidate.is_none() {
                match &selection.same_line {
                    UpdateOffer::Installable(release) => Some(release.clone()),
                    _ => None,
                }
            } else {
                None
            };
            shared.transition = None;
            shared.feed = Some((envelope, feed));
            shared.snapshot.status = if shared.state.candidate.is_some() {
                UpdateStatus::Ready
            } else if matches!(selection.same_line, UpdateOffer::Current)
                && selection.transition.is_none()
            {
                UpdateStatus::Idle
            } else {
                UpdateStatus::Available
            };
            shared.snapshot.selection = Some(selection);
            shared.busy = download.is_some();
            publish(&context, &shared);
            download
        }
    };
    if let Some(release) = download {
        finish_download(context, generation, release, true).await;
    }
}
async fn finish_download(context: Context, generation: u64, release: Release, automatic: bool) {
    let result = async {
        let artifact = release
            .targets
            .get(TARGET)
            .ok_or(UpdateError::Incompatible)?;
        let envelope = {
            let mut shared = context.shared.lock().unwrap();
            if shared.generation != generation {
                return Err(UpdateError::Interrupted);
            }
            shared.snapshot.status = UpdateStatus::Downloading {
                received: 0,
                total: artifact.size,
            };
            publish(&context, &shared);
            shared.feed.as_ref().ok_or(UpdateError::Metadata)?.0.clone()
        };
        let mut nonce = [0u8; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
            .map_err(|_| UpdateError::Download)?;
        let name: String = nonce.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = context.dir.join(format!("update-{name}.part"));
        let transport = context.transport()?;
        let partial = transport
            .download(artifact, &path, |received, total| {
                let mut shared = context.shared.lock().unwrap();
                if shared.generation == generation {
                    shared.snapshot.status = UpdateStatus::Downloading { received, total };
                    publish(&context, &shared);
                }
            })
            .await?;
        let mut shared = context.shared.lock().unwrap();
        if shared.generation != generation {
            return Err(UpdateError::Interrupted);
        }
        let candidate = StoredCandidate {
            envelope,
            artifact_path: path,
            product_line: release.product_line,
            version: release.version,
            automatic,
        };
        shared.state.candidate = Some(candidate.clone());
        if let Err(error) = shared.state.save(&context.state_path) {
            shared.state.candidate = None;
            return Err(error);
        }
        partial.retain();
        shared.snapshot.ready = Some(candidate);
        shared.snapshot.status = UpdateStatus::Ready;
        shared.busy = false;
        publish(&context, &shared);
        Ok::<_, UpdateError>(())
    }
    .await;
    if let Err(error) = result {
        failed(&context, generation, error);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::atomic::{AtomicUsize, Ordering},
    };
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    pub(super) struct Directory(pub(super) PathBuf);
    impl Directory {
        pub(super) fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "securevault-lifecycle-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    pub(super) fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }
    pub(super) fn server(bodies: Vec<Vec<u8>>, status: u16) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        thread::spawn(move || {
            for body in bodies {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = [0; 8192];
                let _ = stream.read(&mut request);
                write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                let _ = stream.write_all(&body);
            }
        });
        endpoint
    }
    pub(super) fn envelope() -> (Vec<u8>, [u8; 32]) {
        let key = Ed25519KeyPair::from_seed_unchecked(&[31; 32]).unwrap();
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let release = |line: &str, version: &str| {
            serde_json::json!({
                "product_line":line,"version":version,"updater_protocol":1,"settings_schema":1,"vault_format":null,
                "targets":{TARGET:{"url":"https://github.com/vocweb/securevault/releases/download/synthetic/package",
                    "sha256":hash,"size":3,"unpacked_size":3,
                    "files":[{"path":"SecureVault.AppImage","size":3,"sha256":hash,"executable":true}]}}
            })
        };
        let payload = serde_json::to_vec(&serde_json::json!({
            "schema":1,"channel":"beta","sequence":1,"issued_unix":now(),"expires_unix":now()+3600,
            "releases":[release("r1","0.1.0-beta.3"),release("r2","0.2.0-beta.1")],"bootstrap_from":[]
        })).unwrap();
        (serde_json::to_vec(&serde_json::json!({"payload":STANDARD.encode(&payload),"signature":STANDARD.encode(key.sign(&payload).as_ref())})).unwrap(),
            key.public_key().as_ref().try_into().unwrap())
    }
    pub(super) fn service(
        dir: &Directory,
        endpoint: String,
        key: [u8; 32],
        automatic: bool,
    ) -> UpdateService {
        let (sender, events) = async_channel::unbounded();
        let (commands, _) = async_channel::unbounded();
        let context = Context {
            shared: Arc::new(Mutex::new(Shared {
                snapshot: UpdateSnapshot {
                    status: UpdateStatus::Disabled,
                    selection: None,
                    ready: None,
                },
                state: UpdateState::default(),
                automatic,
                manual: false,
                generation: 0,
                busy: false,
                feed: None,
                transition: None,
            })),
            events: sender,
            state_path: dir.0.join("update-state.json"),
            dir: dir.0.clone(),
            installed: InstalledRelease {
                product_line: ProductLine::R1,
                version: "0.1.0-beta.2".parse().unwrap(),
                settings_schema: 1,
                vault_format: None,
                updater_protocol: 1,
            },
            test_transport: Some(Transport::testing(endpoint)),
            test_key: Some(key),
        };
        UpdateService {
            context,
            commands,
            events,
            worker: None,
        }
    }
    #[test]
    fn manual_check_never_downloads_and_transition_requires_bound_consent() {
        let dir = Directory::new();
        let (bytes, key) = envelope();
        let service = service(&dir, server(vec![bytes], 200), key, false);
        runtime().block_on(run_check(service.context.clone(), 0, false));
        let snapshot = service.snapshot();
        assert!(matches!(snapshot.status, UpdateStatus::Available));
        assert!(snapshot.ready.is_none());
        assert!(!dir.0.read_dir().unwrap().any(|entry| {
            entry
                .unwrap()
                .path()
                .extension()
                .is_some_and(|e| e == "part")
        }));
        let Some(UpdateOffer::Installable(transition)) = snapshot.selection.unwrap().transition
        else {
            panic!("missing transition")
        };
        assert_eq!(
            service.download(transition.clone()),
            Err(UpdateError::ConsentRequired)
        );
        service
            .authorize_transition(
                &transition,
                service.transition_challenge(&transition).unwrap(),
            )
            .unwrap();
        service.cancel_network();
        assert_eq!(
            service.download(transition),
            Err(UpdateError::ConsentRequired)
        );
    }
    #[test]
    fn automatic_downloads_only_same_line_and_preserves_transition_offer() {
        let dir = Directory::new();
        let (bytes, key) = envelope();
        let service = service(&dir, server(vec![bytes, b"abc".to_vec()], 200), key, true);
        runtime().block_on(run_check(service.context.clone(), 0, true));
        let snapshot = service.snapshot();
        assert!(matches!(snapshot.status, UpdateStatus::Ready));
        let candidate = snapshot.ready.unwrap();
        assert_eq!(candidate.product_line, ProductLine::R1);
        assert!(candidate.automatic);
        assert!(service.can_install_on_quit());
        assert!(
            UpdateState::load(&dir.0.join("update-state.json"))
                .unwrap()
                .candidate
                .unwrap()
                .automatic
        );
        assert_eq!(std::fs::read(candidate.artifact_path).unwrap(), b"abc");
        assert!(snapshot.selection.unwrap().transition.is_some());
    }

    #[test]
    fn explicit_download_is_not_auto_applied_even_with_automatic_preferences() {
        let dir = Directory::new();
        let (bytes, key) = envelope();
        let service = service(&dir, server(vec![bytes, b"abc".to_vec()], 200), key, true);
        runtime().block_on(async {
            run_check(service.context.clone(), 0, false).await;
            let UpdateOffer::Installable(release) = service.snapshot().selection.unwrap().same_line
            else {
                panic!("missing same-line release")
            };
            finish_download(service.context.clone(), 0, release, false).await;
        });
        assert!(matches!(service.snapshot().status, UpdateStatus::Ready));
        assert!(!service.can_install_on_quit());
        let saved = UpdateState::load(&dir.0.join("update-state.json")).unwrap();
        assert!(!saved.candidate.unwrap().automatic);
    }
    #[test]
    fn stale_check_does_not_contact_transport_or_accept_feed() {
        let dir = Directory::new();
        let service = service(&dir, "http://127.0.0.1:1/".into(), [0; 32], false);
        service.cancel_network();
        runtime().block_on(run_check(service.context.clone(), 0, false));
        assert!(matches!(service.snapshot().status, UpdateStatus::Disabled));
        assert!(
            UpdateState::load(&dir.0.join("update-state.json"))
                .unwrap()
                .accepted
                .is_none()
        );
    }
    #[test]
    fn network_failure_is_not_current() {
        let dir = Directory::new();
        let service = service(&dir, server(vec![Vec::new()], 503), [0; 32], false);
        runtime().block_on(run_check(service.context.clone(), 0, false));
        assert!(matches!(
            service.snapshot().status,
            UpdateStatus::Failed(UpdateError::Network)
        ));
        assert!(service.snapshot().selection.is_none());
    }
    #[test]
    fn download_rejects_missing_excess_and_corrupted_bytes_without_leaking_partial() {
        for bytes in [b"ab".to_vec(), b"abcd".to_vec(), b"abd".to_vec()] {
            let dir = Directory::new();
            let transport = Transport::testing(server(vec![bytes], 200));
            let artifact = Artifact {
                url: "https://github.com/vocweb/securevault/releases/download/synthetic/package"
                    .into(),
                sha256: ring::digest::digest(&ring::digest::SHA256, b"abc")
                    .as_ref()
                    .try_into()
                    .unwrap(),
                size: 3,
                unpacked_size: 3,
                files: Vec::new(),
            };
            let path = dir.0.join("owned.part");
            let result = runtime().block_on(transport.download(&artifact, &path, |_, _| {}));
            assert!(matches!(result, Err(UpdateError::Download)));
            assert!(!path.exists());
        }
    }
}

fn revalidate_install(context: &Context, generation: u64) -> Result<StoredCandidate, UpdateError> {
    let (candidate, accepted) = {
        let shared = context.shared.lock().unwrap();
        if shared.generation != generation || !matches!(shared.snapshot.status, UpdateStatus::Ready)
        {
            return Err(UpdateError::Interrupted);
        }
        (
            shared.state.candidate.clone().ok_or(UpdateError::Install)?,
            shared.state.accepted.clone(),
        )
    };
    let accepted = accepted.ok_or(UpdateError::RecoveryRequired)?;
    let feed = verify_feed(&candidate.envelope, context.key(), now(), Some(&accepted))?;
    let selection = select_release(&feed, &context.installed, TARGET)?;
    let release = feed
        .releases
        .iter()
        .find(|r| r.product_line == candidate.product_line && r.version == candidate.version)
        .ok_or(UpdateError::Metadata)?;
    if !offered(&selection, release) {
        return Err(UpdateError::Incompatible);
    }
    if let Err(error) = verify_artifact(
        &candidate.artifact_path,
        release
            .targets
            .get(TARGET)
            .ok_or(UpdateError::Incompatible)?,
    ) {
        let mut shared = context.shared.lock().unwrap();
        if shared.generation == generation {
            shared.state.candidate = None;
            shared.snapshot.ready = None;
            shared.snapshot.status = UpdateStatus::Failed(error.clone());
            shared.state.save(&context.state_path)?;
            publish(context, &shared);
        }
        return Err(error);
    }
    let mut shared = context.shared.lock().unwrap();
    if shared.generation != generation
        || !matches!(shared.snapshot.status, UpdateStatus::Ready)
        || shared
            .feed
            .as_ref()
            .is_none_or(|(_, current)| current.payload_sha256 != feed.payload_sha256)
    {
        return Err(UpdateError::Interrupted);
    }
    if release.product_line != context.installed.product_line
        && shared.transition.as_ref() != Some(&(feed.payload_sha256, release_key(release)))
    {
        return Err(UpdateError::ConsentRequired);
    }
    shared.busy = false;
    shared.snapshot.status = UpdateStatus::Closing;
    publish(context, &shared);
    Ok(candidate)
}

fn reload_state(context: &Context, generation: u64) -> Result<(), UpdateError> {
    let mut shared = context.shared.lock().unwrap();
    if shared.generation != generation {
        return Err(UpdateError::Interrupted);
    }
    let mut state = UpdateState::load(&context.state_path)?;
    let restored = restore_candidate(
        &mut state,
        &context.state_path,
        &context.installed,
        context.key(),
        now(),
    )?;
    shared.state = state;
    shared.snapshot.ready = None;
    shared.transition = None;
    shared.manual = false;
    shared.busy = false;
    let validate = if let Some((envelope, feed, selection)) = restored {
        shared.feed = Some((envelope, feed));
        shared.snapshot.selection = Some(selection);
        true
    } else {
        shared.feed = None;
        shared.snapshot.selection = None;
        shared.snapshot.status = if shared.automatic {
            UpdateStatus::Idle
        } else {
            UpdateStatus::Disabled
        };
        publish(context, &shared);
        false
    };
    drop(shared);
    if validate {
        validate_restored(context, generation)?;
    }
    Ok(())
}

fn validate_restored(context: &Context, generation: u64) -> Result<(), UpdateError> {
    let (candidate, artifact) = {
        let shared = context.shared.lock().unwrap();
        if shared.generation != generation {
            return Err(UpdateError::Interrupted);
        }
        let candidate = shared
            .state
            .candidate
            .clone()
            .ok_or(UpdateError::RecoveryRequired)?;
        let (_, feed) = shared.feed.as_ref().ok_or(UpdateError::RecoveryRequired)?;
        let release = feed
            .releases
            .iter()
            .find(|r| r.product_line == candidate.product_line && r.version == candidate.version)
            .ok_or(UpdateError::RecoveryRequired)?;
        let artifact = release
            .targets
            .get(TARGET)
            .ok_or(UpdateError::RecoveryRequired)?
            .clone();
        (candidate, artifact)
    };
    verify_artifact(&candidate.artifact_path, &artifact)
        .map_err(|_| UpdateError::RecoveryRequired)?;
    let mut shared = context.shared.lock().unwrap();
    if shared.generation != generation {
        return Err(UpdateError::Interrupted);
    }
    shared.snapshot.ready = Some(candidate);
    shared.snapshot.status = UpdateStatus::Ready;
    publish(context, &shared);
    Ok(())
}

#[cfg(test)]
mod race_tests {
    use super::tests::{Directory, envelope, runtime, server, service};
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    #[test]
    fn manual_authorization_is_consumed_by_exactly_one_check() {
        let dir = Directory::new();
        let mut service = service(&dir, "http://127.0.0.1:1/".into(), [0; 32], false);
        let (sender, receiver) = async_channel::unbounded();
        service.commands = sender;
        assert_eq!(
            service.check(CheckMode::Manual),
            Err(UpdateError::ConsentRequired)
        );
        service.authorize_manual_check();
        service.check(CheckMode::Manual).unwrap();
        assert!(matches!(
            receiver.try_recv().unwrap(),
            Command::Check(0, false)
        ));
        service.context.shared.lock().unwrap().busy = false;
        assert_eq!(
            service.check(CheckMode::Manual),
            Err(UpdateError::ConsentRequired)
        );
        assert!(!service.context.shared.lock().unwrap().automatic);
    }
    #[test]
    fn disabling_while_response_is_pending_discards_late_feed() {
        let dir = Directory::new();
        let (bytes, key) = envelope();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let (entered_tx, entered_rx) = async_channel::bounded(1);
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 8192];
            stream.read(&mut request).unwrap();
            entered_tx.send_blocking(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            stream.write_all(&bytes).unwrap();
        });
        let mut service = service(&dir, endpoint, key, true);
        let (sender, _receiver) = async_channel::unbounded();
        service.commands = sender;
        runtime().block_on(async {
            let task = tokio::spawn(run_check(service.context.clone(), 0, true));
            entered_rx.recv().await.unwrap();
            service.set_automatic(false).unwrap();
            release_tx.send(()).unwrap();
            task.await.unwrap();
        });
        server.join().unwrap();
        assert!(matches!(service.snapshot().status, UpdateStatus::Disabled));
        assert!(service.snapshot().selection.is_none());
        assert!(
            UpdateState::load(&dir.0.join("update-state.json"))
                .unwrap()
                .accepted
                .is_none()
        );
    }
    #[test]
    fn tampered_ready_artifact_is_rejected_before_closing() {
        let dir = Directory::new();
        let (bytes, key) = envelope();
        let service = service(&dir, server(vec![bytes, b"abc".to_vec()], 200), key, true);
        runtime().block_on(run_check(service.context.clone(), 0, true));
        let candidate = service.snapshot().ready.unwrap();
        std::fs::write(&candidate.artifact_path, b"abd").unwrap();
        assert!(matches!(
            revalidate_install(&service.context, 0),
            Err(UpdateError::Download)
        ));
        assert!(service.snapshot().ready.is_none());
        assert!(
            UpdateState::load(&dir.0.join("update-state.json"))
                .unwrap()
                .candidate
                .is_none()
        );
        assert!(!matches!(
            service.snapshot().status,
            UpdateStatus::Closing | UpdateStatus::Installing
        ));
    }
}

#[cfg(test)]
mod cancellation_tests {
    use super::tests::{Directory, runtime};
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    #[test]
    fn aborting_stream_removes_only_its_owned_partial() {
        let dir = Directory::new();
        let unrelated = dir.0.join("unrelated.part");
        std::fs::write(&unrelated, b"keep").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let (entered_tx, entered_rx) = async_channel::bounded(1);
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 8192];
            stream.read(&mut request).unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\na")
                .unwrap();
            entered_tx.send_blocking(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        let path = dir.0.join("owned.part");
        let owned = path.clone();
        runtime().block_on(async {
            let task = tokio::spawn(async move {
                let transport = Transport::testing(endpoint);
                let artifact = Artifact {
                    url:
                        "https://github.com/vocweb/securevault/releases/download/synthetic/package"
                            .into(),
                    sha256: [0; 32],
                    size: 3,
                    unpacked_size: 3,
                    files: Vec::new(),
                };
                transport.download(&artifact, &owned, |_, _| {}).await
            });
            entered_rx.recv().await.unwrap();
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            release_tx.send(()).unwrap();
        });
        server.join().unwrap();
        assert!(!path.exists());
        assert_eq!(std::fs::read(unrelated).unwrap(), b"keep");
    }
}

#[cfg(test)]
mod transition_binding_tests {
    use super::tests::{Directory, envelope, runtime, server, service};
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use ring::signature::Ed25519KeyPair;

    #[test]
    fn a_stale_or_reloaded_transition_needs_fresh_consent_for_the_exact_feed() {
        let dir = Directory::new();
        let (first, public) = envelope();
        let encoded: serde_json::Value = serde_json::from_slice(&first).unwrap();
        let mut payload: serde_json::Value = serde_json::from_slice(
            &STANDARD
                .decode(encoded["payload"].as_str().unwrap())
                .unwrap(),
        )
        .unwrap();
        payload["sequence"] = serde_json::json!(2);
        let bytes = serde_json::to_vec(&payload).unwrap();
        let signing = Ed25519KeyPair::from_seed_unchecked(&[31; 32]).unwrap();
        let second = serde_json::to_vec(&serde_json::json!({
            "payload":STANDARD.encode(&bytes),
            "signature":STANDARD.encode(signing.sign(&bytes).as_ref())
        }))
        .unwrap();
        let service = service(
            &dir,
            server(vec![first, second, b"abc".to_vec()], 200),
            public,
            false,
        );
        runtime().block_on(async {
            run_check(service.context.clone(), 0, false).await;
            let Some(UpdateOffer::Installable(release)) =
                service.snapshot().selection.unwrap().transition
            else {
                panic!("missing transition")
            };
            let old_challenge = service.transition_challenge(&release).unwrap();
            run_check(service.context.clone(), 0, false).await;
            assert_eq!(
                service.authorize_transition(&release, old_challenge),
                Err(UpdateError::ConsentRequired)
            );
            assert!(!service.transition_authorized(&release));
            let mut altered = release.clone();
            altered.targets.get_mut(TARGET).unwrap().size += 1;
            assert_eq!(
                service.transition_challenge(&altered),
                Err(UpdateError::Incompatible)
            );
            let fresh_challenge = service.transition_challenge(&release).unwrap();
            service
                .authorize_transition(&release, fresh_challenge)
                .unwrap();
            finish_download(service.context.clone(), 0, release.clone(), false).await;
            let saved = UpdateState::load(&dir.0.join("update-state.json")).unwrap();
            assert_eq!(
                saved.candidate.as_ref().unwrap().product_line,
                ProductLine::R2
            );
            assert!(!saved.candidate.unwrap().automatic);
            assert!(!service.can_install_on_quit());
            service.context.shared.lock().unwrap().transition = None;
            assert!(!service.transition_authorized(&release));
            assert!(matches!(
                revalidate_install(&service.context, 0),
                Err(UpdateError::ConsentRequired)
            ));
            assert!(!matches!(
                service.snapshot().status,
                UpdateStatus::Closing | UpdateStatus::Installing
            ));
            service
                .authorize_transition(&release, service.transition_challenge(&release).unwrap())
                .unwrap();
            let approved = revalidate_install(&service.context, 0).unwrap();
            assert_eq!(approved.product_line, ProductLine::R2);
            assert!(matches!(service.snapshot().status, UpdateStatus::Closing));
        });
    }
}

#[cfg(test)]
mod expired_candidate_tests {
    use super::tests::{Directory, envelope, runtime, server, service};
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use ring::signature::Ed25519KeyPair;

    fn signed_at(sequence: u64, issued: u64, expires: u64) -> (Vec<u8>, [u8; 32]) {
        let (bytes, public) = envelope();
        let outer: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let mut payload: serde_json::Value =
            serde_json::from_slice(&STANDARD.decode(outer["payload"].as_str().unwrap()).unwrap())
                .unwrap();
        payload["sequence"] = sequence.into();
        payload["issued_unix"] = issued.into();
        payload["expires_unix"] = expires.into();
        let payload = serde_json::to_vec(&payload).unwrap();
        let key = Ed25519KeyPair::from_seed_unchecked(&[31; 32]).unwrap();
        (
            serde_json::to_vec(&serde_json::json!({
                "payload": STANDARD.encode(&payload),
                "signature": STANDARD.encode(key.sign(&payload).as_ref())
            }))
            .unwrap(),
            public,
        )
    }

    fn persist(dir: &Directory, bytes: Vec<u8>, key: &[u8; 32]) -> UpdateState {
        let verified = verify_feed(&bytes, key, 1500, None).unwrap();
        let artifact_path = dir.0.join("unowned-file");
        std::fs::write(&artifact_path, b"keep").unwrap();
        let state = UpdateState {
            accepted: Some(AcceptedFeed {
                sequence: verified.sequence,
                payload_sha256: verified.payload_sha256,
            }),
            candidate: Some(StoredCandidate {
                envelope: bytes,
                artifact_path,
                product_line: ProductLine::R1,
                version: "0.1.0-beta.3".parse().unwrap(),
                automatic: true,
            }),
            ..UpdateState::default()
        };
        state.save(&dir.0.join("update-state.json")).unwrap();
        UpdateState::load(&dir.0.join("update-state.json")).unwrap()
    }

    #[test]
    fn expired_candidate_keeps_watermark_and_allows_fresh_manual_check() {
        let dir = Directory::new();
        let (expired, key) = signed_at(7, 1000, 2000);
        let mut state = persist(&dir, expired, &key);
        let accepted = state.accepted.clone().unwrap();
        let (fresh, _) = signed_at(8, now(), now() + 3600);
        let mut service = service(&dir, server(vec![fresh], 200), key, false);
        let (commands, _receiver) = async_channel::unbounded();
        service.commands = commands;
        assert!(
            restore_candidate(
                &mut state,
                &service.context.state_path,
                &service.context.installed,
                &key,
                2000
            )
            .unwrap()
            .is_none()
        );
        let saved = UpdateState::load(&service.context.state_path).unwrap();
        assert!(saved.candidate.is_none());
        assert!(saved.transaction.is_none());
        assert_eq!(saved.accepted.as_ref().unwrap().sequence, accepted.sequence);
        assert_eq!(
            saved.accepted.as_ref().unwrap().payload_sha256,
            accepted.payload_sha256
        );
        assert_eq!(std::fs::read(dir.0.join("unowned-file")).unwrap(), b"keep");
        service.context.shared.lock().unwrap().state = saved;
        assert_eq!(
            service.check(CheckMode::Automatic),
            Err(UpdateError::ConsentRequired)
        );
        assert_eq!(
            service.check(CheckMode::Manual),
            Err(UpdateError::ConsentRequired)
        );
        service.authorize_manual_check();
        service.check(CheckMode::Manual).unwrap();
        runtime().block_on(run_check(service.context.clone(), 0, false));
        let saved = UpdateState::load(&service.context.state_path).unwrap();
        assert_eq!(saved.accepted.as_ref().unwrap().sequence, 8);
        let (older, _) = signed_at(7, now(), now() + 3600);
        assert!(matches!(
            verify_feed(&older, &key, now(), saved.accepted.as_ref()),
            Err(UpdateError::Replay)
        ));
        assert!(service.snapshot().ready.is_none());
        assert!(!service.context.shared.lock().unwrap().automatic);
    }

    #[test]
    fn expired_invalid_or_replayed_candidate_still_requires_recovery() {
        for failure in ["signature", "replay", "malformed", "transaction"] {
            let dir = Directory::new();
            let (bytes, key) = signed_at(7, 1000, 2000);
            let mut state = persist(&dir, bytes, &key);
            match failure {
                "signature" => state.candidate.as_mut().unwrap().envelope[20] ^= 1,
                "replay" => state.accepted.as_mut().unwrap().sequence = 8,
                "malformed" => {
                    let (bytes, _) = signed_at(7, 1000, 2000);
                    let mut outer: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                    let mut payload: serde_json::Value = serde_json::from_slice(
                        &STANDARD.decode(outer["payload"].as_str().unwrap()).unwrap(),
                    )
                    .unwrap();
                    payload["releases"] = serde_json::json!([{}]);
                    let payload = serde_json::to_vec(&payload).unwrap();
                    let signer = Ed25519KeyPair::from_seed_unchecked(&[31; 32]).unwrap();
                    outer["payload"] = STANDARD.encode(&payload).into();
                    outer["signature"] = STANDARD.encode(signer.sign(&payload).as_ref()).into();
                    state.candidate.as_mut().unwrap().envelope =
                        serde_json::to_vec(&outer).unwrap();
                }
                _ => state.transaction = Some(dir.0.join("unknown-transaction")),
            }
            let service = service(&dir, "http://127.0.0.1:1/".into(), key, false);
            assert!(matches!(
                restore_candidate(
                    &mut state,
                    &service.context.state_path,
                    &service.context.installed,
                    &key,
                    2000
                ),
                Err(UpdateError::RecoveryRequired)
            ));
            assert!(state.candidate.is_some());
        }
    }

    #[test]
    fn expired_candidate_state_write_failure_is_not_masked() {
        let dir = Directory::new();
        let (bytes, key) = signed_at(7, 1000, 2000);
        let mut state = persist(&dir, bytes, &key);
        let service = service(&dir, "http://127.0.0.1:1/".into(), key, false);
        let blocked_parent = dir.0.join("not-a-directory");
        std::fs::write(&blocked_parent, b"keep").unwrap();
        let invalid_path = blocked_parent.join("update-state.json");
        assert!(
            restore_candidate(
                &mut state,
                &invalid_path,
                &service.context.installed,
                &key,
                2000
            )
            .is_err()
        );
        assert!(state.candidate.is_some());
        assert!(
            UpdateState::load(&service.context.state_path)
                .unwrap()
                .candidate
                .is_some()
        );
    }
}

#[cfg(test)]
mod local_installer_tests {
    use super::tests::{Directory, envelope, runtime, server, service};
    use super::*;

    #[test]
    fn local_watermark_survives_cancel_and_rejects_old_online_feed() {
        let dir = Directory::new();
        let (bytes, key) = envelope();
        let service = service(&dir, server(vec![bytes.clone(), bytes], 200), key, false);
        runtime().block_on(run_check(service.context.clone(), 0, false));
        service.suspend_installation();
        let mut state = UpdateState::load(&service.context.state_path).unwrap();
        state.accepted = Some(AcceptedFeed {
            sequence: 2,
            payload_sha256: [7; 32],
        });
        state.save(&service.context.state_path).unwrap();
        assert_eq!(
            service.check(CheckMode::Automatic),
            Err(UpdateError::Running)
        );
        service.installation_cancelled();
        let generation = service.context.shared.lock().unwrap().generation;
        reload_state(&service.context, generation).unwrap();
        runtime().block_on(run_check(service.context.clone(), generation, false));
        assert!(matches!(
            service.snapshot().status,
            UpdateStatus::Failed(UpdateError::Replay)
        ));
        assert_eq!(
            UpdateState::load(&service.context.state_path)
                .unwrap()
                .accepted
                .unwrap()
                .sequence,
            2
        );
    }

    #[test]
    fn suspended_service_does_not_overwrite_pending_local_transaction() {
        let dir = Directory::new();
        let (_, key) = envelope();
        let service = service(&dir, "http://127.0.0.1:1/".into(), key, true);
        service.suspend_installation();
        let mut state = UpdateState::default();
        state.accepted = Some(AcceptedFeed {
            sequence: 2,
            payload_sha256: [7; 32],
        });
        state.transaction = Some(dir.0.join("pending-transaction"));
        state.save(&service.context.state_path).unwrap();
        runtime().block_on(run_check(service.context.clone(), 0, true));
        service.installation_cancelled();
        let generation = service.context.shared.lock().unwrap().generation;
        assert_eq!(
            reload_state(&service.context, generation),
            Err(UpdateError::RecoveryRequired)
        );
        let saved = UpdateState::load(&service.context.state_path).unwrap();
        assert_eq!(saved.transaction, state.transaction);
        assert_eq!(saved.accepted.unwrap().sequence, 2);
    }
}
