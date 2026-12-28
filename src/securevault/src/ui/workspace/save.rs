use super::*;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use securevault::local::{self, Encoding, Error, Request, Target};
use std::{
    cell::Cell,
    rc::Rc,
    task::{Poll, Waker},
};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
fn completion<T: 'static>() -> (impl Fn(T) + 'static, impl Future<Output = T> + 'static) {
    let value = Rc::new(Cell::new(None));
    let waker = Rc::new(Cell::new(None::<Waker>));
    let (result, waiting) = (value.clone(), waker.clone());
    (
        move |v| {
            value.set(Some(v));
            if let Some(w) = waker.take() {
                w.wake();
            }
        },
        std::future::poll_fn(move |cx| {
            if let Some(v) = result.take() {
                Poll::Ready(v)
            } else {
                waiting.set(Some(cx.waker().clone()));
                Poll::Pending
            }
        }),
    )
}
mod batch;
mod dialog;
#[cfg(target_os = "macos")]
mod macos;
mod recovery;
pub(super) use batch::Closing;
pub(super) use dialog::{Body, Kind, Prompt};
pub(super) use dialog::{Notice, Pending};
mod transaction;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Operation {
    Save,
    As,
    Auto,
    Reload,
    Overwrite,
    Recreate,
    Retry,
}

pub(super) struct Binding {
    store: local::Workspace,
    pub(super) file: local::Pane,
    generation: u64,
    observed: u64,
    flush_at: Option<u64>,
    epoch: u64,
    retry_draft_at: u64,
    destination: Option<(PathBuf, FileId)>,
    changed: Option<Instant>,
    signal: Arc<AtomicBool>,
    watcher: Option<RecommendedWatcher>,
    checking: bool,
    retry_check: bool,
    drafting: bool,
    draft_failed: bool,
    checked: Instant,
}
impl Drop for Binding {
    fn drop(&mut self) {
        // Undo の直後に最後のビューを閉じても古い下書きを復元しない。
        // Không phục hồi nháp cũ khi đóng view cuối ngay sau Undo.
        if !self.file.dirty() && !self.file.saving() {
            let _ = self.store.detach(&self.file);
        }
    }
}
impl Default for Binding {
    fn default() -> Self {
        let mut store = local::Workspace::default();
        let file = store.new_text();
        Self::new(store, file)
    }
}
impl Binding {
    pub(super) fn untitled(settings: &securevault::settings::EditorSettings) -> Self {
        let mut store = local::Workspace::default();
        let file = store.new_with_format(settings);
        Self::new(store, file)
    }
    fn new(store: local::Workspace, file: local::Pane) -> Self {
        let mut binding = Self {
            store,
            file,
            destination: None,
            generation: 0,
            observed: 0,
            flush_at: None,
            epoch: 0,
            retry_draft_at: 0,
            changed: None,
            signal: Arc::default(),
            watcher: None,
            checking: false,
            retry_check: false,
            drafting: false,
            draft_failed: false,
            checked: Instant::now(),
        };
        binding.watch();
        binding
    }
    pub(super) fn reserves(&self, path: &Path, id: FileId) -> bool {
        self.destination
            .as_ref()
            .is_some_and(|(dest, file)| file.matches(Some(dest), path, id))
    }
    pub(super) fn open(
        path: &Path,
        bytes: Vec<u8>,
        id: FileId,
        selected: Option<Encoding>,
    ) -> Result<Self, Error> {
        let mut store = local::Workspace::default();
        let file = store.attach_target(Target::from_read(path, bytes, id)?, selected)?;
        Ok(Self::new(store, file))
    }
    fn watch(&mut self) {
        let Some(path) = self.file.path() else { return };
        let signal = self.signal.clone();
        let real = path.canonicalize().ok();
        self.watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if event.is_err()
                || event.is_ok_and(|e| {
                    e.need_rescan()
                        || e.paths.contains(&path)
                        || real.as_ref().is_some_and(|p| e.paths.contains(p))
                })
            {
                signal.store(true, Ordering::Release);
            }
        })
        .ok()
        .and_then(|mut watcher| {
            let path = self.file.path()?;
            watcher
                .watch(path.parent()?, RecursiveMode::NonRecursive)
                .ok()?;
            if let Ok(real) = path.canonicalize()
                && real != path
            {
                watcher
                    .watch(real.parent()?, RecursiveMode::NonRecursive)
                    .ok()?;
            }
            Some(watcher)
        });
        self.signal.store(true, Ordering::Release);
    }
    pub(super) fn encoding_label(&self, cx: &App) -> &'static str {
        match self.file.encoding() {
            Encoding::Utf8 => tr(cx, "utf8"),
            encoding => encoding.label(),
        }
    }
}
impl Document {
    pub(super) fn edited(&mut self, cx: &App) {
        let generation = self.editor.read(cx).generation();
        let b = &mut self.binding;
        if generation == b.observed {
            return;
        }
        b.observed = generation;
        b.changed = Some(Instant::now());
        // 入力のたびに巨大な Rope を複製せず、次の下書きか保存時にだけ展開する。
        // Chỉ trải Rope lớn khi cần ghi nháp hoặc lưu thay vì sao chép sau mỗi lần gõ.
        b.flush_at.get_or_insert(b.store.elapsed() + 5);
        if self.alert.busy.is_some() || !self.editor.read(cx).dirty() {
            self.sync(cx);
        }
    }
    pub(super) fn sync(&mut self, cx: &App) {
        let editor = self.editor.read(cx);
        if editor.generation() == self.binding.generation {
            return;
        }
        self.binding.generation = editor.generation();
        let first = self
            .binding
            .flush_at
            .take()
            .map(|t| t.saturating_sub(5))
            .unwrap_or_else(|| self.binding.store.elapsed());
        self.binding
            .file
            .edit_at(&editor.snapshot().to_string(), first);
    }
    pub(super) fn reflect(&mut self, reload: bool, w: &mut Window, cx: &mut Context<Workspace>) {
        let file = &self.binding.file;
        self.alert.disk = match file.disk() {
            d @ (Disk::Conflict | Disk::Deleted) => Some(d),
            Disk::Uncertain => self.alert.disk,
            Disk::Current => None,
        };
        if self.alert.disk.is_none() {
            self.alert.note = None;
        }
        self.id = file.id();
        let path = file.path();
        let same_relative = self.path.as_ref().is_some_and(|shown| {
            shown.is_relative()
                && std::env::current_dir().is_ok_and(|cwd| Some(&cwd.join(shown)) == path.as_ref())
        });
        if self.path != path && !same_relative {
            self.path = path;
            if let Some(path) = &self.path {
                (self.kind, self.token) = file_type(&path.to_string_lossy());
                self.refresh_syntax(w, cx);
            }
            self.binding.watch();
        }
        if reload {
            let text = self.binding.file.text();
            self.eol = if text.contains("\r\n") { "crlf" } else { "lf" };
            self.editor
                .update(cx, |editor, cx| editor.reload(&text, w, cx));
            self.binding.generation = self.editor.read(cx).generation();
            self.binding.observed = self.binding.generation;
            self.binding.flush_at = None;
            self.binding.changed = None;
            self.autosave_failed = false;
        }
        cx.notify();
    }
}
impl Workspace {
    pub(super) fn show_settings_warnings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let current: std::collections::HashSet<_> = self
            .docs
            .iter()
            .flat_map(|doc| &doc.settings_warnings)
            .map(|warning| (warning.path.clone(), warning.detail.clone()))
            .collect();
        for (path, detail) in current.difference(&self.settings_reported) {
            let prompt = Prompt {
                body: Body::Path("ad_location", path.clone()),
                ..Prompt::ok(
                    tr(cx, "settings").into(),
                    tr(cx, "settings_invalid").replace("{detail}", detail),
                    Kind::Error,
                )
            };
            cx.spawn_in(w, async move |weak, cx| {
                prompt.ask(&weak, cx).await;
            })
            .detach();
        }
        self.settings_reported = current;
    }

    pub(super) fn index(&self, id: EntityId) -> Option<usize> {
        self.docs.iter().position(|d| d.editor.entity_id() == id)
    }
    pub(super) fn start_monitor(w: &Window, cx: &mut Context<Self>) {
        let timer = cx.background_executor().clone();
        cx.spawn_in(w, async move |weak, cx| {
            loop {
                timer.timer(Duration::from_millis(200)).await;
                if weak.update_in(cx, |s, w, cx| s.monitor(w, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }
    fn monitor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.refresh_tree(w, cx);
        if self
            .reloaded
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(5))
        {
            self.reloaded = None;
            cx.notify();
        }
        for index in 0..self.docs.len() {
            let doc = &mut self.docs[index];
            let id = doc.editor.entity_id();
            let now = doc.binding.store.elapsed();
            if doc.binding.flush_at.is_some_and(|deadline| now >= deadline)
                || doc.binding.file.draft_due(now)
            {
                doc.sync(cx);
            }
            let b = &mut doc.binding;
            if !b.drafting
                && b.retry_draft_at <= now
                && b.file.draft_due(now)
                && let Some(root) =
                    config_file().and_then(|p| p.parent().map(|dir| dir.join("drafts")))
            {
                b.drafting = true;
                let file = b.file.clone();
                let job = cx.background_spawn(async move {
                    let mut dir = std::fs::DirBuilder::new();
                    dir.recursive(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::DirBuilderExt;
                        dir.mode(0o700);
                    }
                    dir.create(&root)
                        .map_err(Error::from)
                        .and_then(|_| file.tick_draft(now, &root))
                });
                cx.spawn_in(w, async move |weak, cx| {
                    let result = job.await;
                    let notice = weak
                        .update_in(cx, |s, _, cx| {
                            let i = s.index(id)?;
                            let b = &mut s.docs[i].binding;
                            b.drafting = false;
                            if result.is_err() {
                                b.retry_draft_at = now + 5;
                            }
                            let report =
                                result.is_err() && !s.docs.iter().any(|d| d.binding.draft_failed);
                            s.docs[i].binding.draft_failed = result.is_err();
                            report.then(|| {
                                if !s.docs[i].needs_save(cx) {
                                    return Prompt::ok(
                                        tr(cx, "ad_draft_disc_t")
                                            .replace("{fileName}", &s.display_name(i, cx)),
                                        tr(cx, "ad_draft_disc_m").into(),
                                        Kind::Warning,
                                    );
                                }
                                let n = s.docs.iter().filter(|d| d.needs_save(cx)).count();
                                let key = if n == 1 {
                                    "ad_draft_m_one"
                                } else {
                                    "ad_draft_m_other"
                                };
                                Prompt::ok(
                                    tr(cx, "ad_draft_t").into(),
                                    tr(cx, key).replace("{n}", &n.to_string()),
                                    Kind::Warning,
                                )
                            })
                        })
                        .ok()
                        .flatten();
                    if let Some(prompt) = notice {
                        prompt.ask(&weak, cx).await;
                    }
                })
                .detach();
            }
            if doc.alert.busy.is_some() || doc.alert.pending || b.checking || doc.path.is_none() {
                continue;
            }
            if b.signal.swap(false, Ordering::AcqRel)
                || ((b.watcher.is_none() || b.retry_check)
                    && b.checked.elapsed() >= Duration::from_secs(2))
            {
                b.checked = Instant::now();
                b.checking = true;
                let epoch = b.epoch;
                let file = b.file.clone();
                let task = cx.background_spawn(async move { file.read_current_target() });
                cx.spawn_in(w, async move |weak, cx| {
                    let result = task.await;
                    let _ = weak.update_in(cx, |s, w, cx| {
                        let Some(i) = s.index(id) else { return };
                        let d = &mut s.docs[i];
                        d.binding.checking = false;
                        if epoch != d.binding.epoch || d.alert.busy.is_some() || d.alert.pending {
                            d.binding.signal.store(true, Ordering::Release);
                            return;
                        }
                        d.sync(cx);
                        let file = &d.binding.file;
                        let rev = file.revision();
                        let disk = file.disk();
                        d.binding.retry_check = result
                            .and_then(|target| d.binding.store.reconcile(file, target))
                            .is_err();
                        if d.binding.retry_check {
                            return;
                        }
                        let reload = file.revision() != rev;
                        if !reload && disk == file.disk() {
                            return;
                        }
                        if disk == Disk::Deleted && file.disk() == Disk::Conflict {
                            d.alert.note = Some("p04_note_exists");
                        }
                        d.reflect(reload, w, cx);
                        if reload {
                            s.reloaded = Some((s.display_name(i, cx), Instant::now()));
                        }
                    });
                })
                .detach();
            } else if !self.batch
                && !self.files.busy
                && prefs(cx).autosave
                && b.changed
                    .is_some_and(|t| t.elapsed() >= Duration::from_secs(60))
                && b.file.dirty()
                && b.file.disk() == Disk::Current
            {
                self.begin(id, Operation::Auto, w, cx);
            }
        }
    }
    pub(super) fn run_save(&mut self, op: Operation, w: &mut Window, cx: &mut Context<Self>) {
        if self.search_selected(self.focused) || self.files.busy {
            return;
        }
        if !self.batch {
            self.begin(self.docs[self.current().doc].editor.entity_id(), op, w, cx);
        }
    }
    fn begin(&mut self, id: EntityId, op: Operation, w: &mut Window, cx: &mut Context<Self>) {
        if self.docs.iter().any(|d| d.alert.pending) {
            return;
        }
        cx.spawn_in(w, async move |weak, cx| {
            let _ = transaction::save(&weak, id, op, false, cx).await;
        })
        .detach();
    }
}

pub(super) async fn pick_encoding(
    weak: &WeakEntity<Workspace>,
    cx: &mut AsyncWindowContext,
    name: &str,
    encoding: Encoding,
) -> Option<Encoding> {
    use securevault::local::Encoding::*;
    static CHOICES: std::sync::LazyLock<Vec<Encoding>> = std::sync::LazyLock::new(|| {
        let first = [Utf8, Utf16Le, Utf16Be, Latin1];
        first
            .into_iter()
            .chain(
                Encoding::CATALOG
                    .iter()
                    .copied()
                    .filter(|e| !first.contains(e)),
            )
            .collect()
    });
    static LABELS: LazyLock<Vec<&str>> =
        LazyLock::new(|| CHOICES.iter().map(|e| e.label()).collect());
    let current = encoding;
    let label = if current == Utf8Bom {
        Utf8.label()
    } else {
        current.label()
    };
    let index = CHOICES.iter().position(|e| e.label() == label).unwrap_or(0);
    let prompt = cx
        .update(|_, cx| Prompt {
            title: tr(cx, "ad_enc_t").replace("{fileName}", name),
            message: tr(cx, "ad_enc_m").into(),
            kind: Kind::Picker,
            body: Body::Choices(&LABELS, index, "ad_enc_bom"),
            buttons: &["cancel", "ad_btn_reopen"],
            first: 1,
        })
        .ok()?;
    let (choice, selection) = prompt.ask(weak, cx).await?;
    if choice == 1 {
        Some(CHOICES[selection?])
    } else {
        None
    }
}

impl Workspace {
    pub(super) fn choose_syntax(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.batch || self.docs.iter().any(|doc| doc.alert.pending) {
            return;
        }
        let i = self.current().doc;
        let name = self.display_name(i, cx);
        let doc = &mut self.docs[i];
        let id = doc.editor.entity_id();
        let current = doc.syntax_index();
        let prompt = Prompt {
            title: tr(cx, "syntax_title").replace("{fileName}", &name),
            message: tr(cx, "syntax_message").into(),
            kind: Kind::Picker,
            body: Body::Choices(syntax_labels(cx), current, "syntax_hint"),
            buttons: &["cancel", "p04_btn_ok"],
            first: 1,
        };
        doc.alert.pending = true;
        cx.spawn_in(w, async move |weak, cx| {
            let answer = prompt.ask(&weak, cx).await;
            let _ = weak.update_in(cx, |s, w, cx| {
                let Some(i) = s.index(id) else { return };
                let doc = &mut s.docs[i];
                doc.alert.pending = false;
                if let Some((1, Some(index))) = answer {
                    doc.syntax_override = Some(SYNTAX_NAMES[index]);
                    doc.refresh_syntax(w, cx);
                    if doc.syntax() != "markdown" && s.layout == Layout::Preview(id) {
                        s.toggle(Layout::Preview(id), w, cx);
                    }
                }
                s.show_settings_warnings(w, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn choose_encoding(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let i = self.current().doc;
        let d = &mut self.docs[i];
        if self.batch || d.path.is_none() || d.alert.pending || d.alert.busy.is_some() {
            return;
        }
        d.sync(cx);
        let id = d.editor.entity_id();
        let dirty = d.needs_save(cx);
        let encoding = d.binding.file.encoding();
        d.alert.pending = true;
        let name = self.display_name(i, cx);
        cx.spawn_in(w, async move |weak, cx| {
            let selected = if dirty {
                if let Ok(prompt) = cx.update(|_, cx| {
                    Prompt::ok(
                        tr(cx, "p04_save_first_t").replace("{fileName}", &name),
                        tr(cx, "p04_save_first").into(),
                        Kind::Warning,
                    )
                }) {
                    prompt.ask(&weak, cx).await;
                }
                None
            } else {
                pick_encoding(&weak, cx, &name, encoding).await
            };
            let job = weak
                .update_in(cx, |s, _, cx| {
                    let i = s.index(id)?;
                    let d = &mut s.docs[i];
                    d.alert.pending = false;
                    cx.notify();
                    let enc = selected?;
                    if d.needs_save(cx) {
                        return None;
                    }
                    d.alert.busy = Some("reload");
                    d.binding.epoch += 1;
                    let mut store = std::mem::take(&mut d.binding.store);
                    let file = d.binding.file.clone();
                    Some(cx.background_spawn(async move {
                        let result = store.reopen(&file, enc);
                        (store, result)
                    }))
                })
                .ok()
                .flatten();
            let Some(job) = job else { return };
            let (store, result) = job.await;
            let message = weak
                .update_in(cx, |s, w, cx| {
                    let i = s.index(id)?;
                    let d = &mut s.docs[i];
                    d.binding.store = store;
                    d.alert.busy = None;
                    d.reflect(result.is_ok() && !d.binding.file.dirty(), w, cx);
                    let error = result.err()?;
                    match error {
                        // UTF-16 のゼロバイトは別の文字コードではバイナリと判定される。
                        // Byte 0 của UTF-16 có thể bị coi là nhị phân khi chọn bảng mã khác.
                        Error::Decode | Error::Binary => (),
                        Error::Cancelled | Error::Dirty => return None,
                        _ => {
                            let issue = open::OpenIssue::read(d.path.clone()?);
                            s.open_error(s.generation, issue, w, cx);
                            return None;
                        }
                    }
                    let enc = selected?.label();
                    Some(Prompt::ok(
                        tr(cx, "ad_dec_t")
                            .replace("{enc}", enc)
                            .replace("{fileName}", &name),
                        tr(cx, "ad_dec_m")
                            .replace("{enc}", enc)
                            .replace("{old}", encoding.label()),
                        Kind::Error,
                    ))
                })
                .ok()
                .flatten();
            if let Some(prompt) = message {
                prompt.ask(&weak, cx).await;
            }
        })
        .detach();
    }
}
