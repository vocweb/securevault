use super::*;
use securevault::appearance::app_dialog::{Action, AppDialog, Dialog, Tone, path_block};
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

#[derive(Default)]
pub(crate) struct Loaded {
    pub(super) text: String,
    pub(super) id: FileId,
    pub(super) binding: save::Binding,
}

impl std::fmt::Debug for Loaded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Loaded")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

pub(super) fn read_stable(
    path: &Path,
    read: impl FnMut(&mut fs::File, &mut Vec<u8>) -> io::Result<usize>,
) -> io::Result<Loaded> {
    read_with_encoding(path, read, None)
}

#[derive(Debug)]
enum OpenFailure {
    NeedsEncoding,
    Binary,
}
impl std::fmt::Display for OpenFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for OpenFailure {}

fn failure(error: &io::Error) -> Option<&OpenFailure> {
    error.get_ref()?.downcast_ref()
}

enum Reason {
    Read,
    Invalid(securevault::local::Encoding),
    Binary,
}

pub(super) struct OpenIssue {
    path: PathBuf,
    reason: Reason,
}

pub(super) struct Continuation {
    paths: std::vec::IntoIter<PathBuf>,
    target: usize,
}

impl OpenIssue {
    pub(super) fn read(path: PathBuf) -> Self {
        Self {
            path,
            reason: Reason::Read,
        }
    }
}

pub(super) struct OpenNotice {
    dialog: AppDialog,
    issue: OpenIssue,
}

pub(super) fn location_parts(location: &str) -> (&str, &str) {
    Path::new(location)
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| location.strip_suffix(name).map(|dir| (dir, name)))
        .unwrap_or(("", location))
}

impl OpenNotice {
    pub(super) fn render(&self, w: &Window, cx: &Context<Workspace>) -> Div {
        let path = &self.issue.path;
        let location = path.to_string_lossy();
        let (directory, name) = location_parts(&location);
        let message = match self.issue.reason {
            Reason::Read => tr(cx, "ad_open_m_io").into(),
            Reason::Invalid(enc) => tr(cx, "ad_open_m_invalid")
                .replace("{enc}", enc.label())
                .into(),
            Reason::Binary => {
                let kind = path
                    .extension()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_else(|| name.into());
                tr(cx, "ad_open_m_binary").replace("{type}", &kind).into()
            }
        };
        let p = palette(cx);
        let spec = Dialog {
            title: tr(cx, "ad_open_t").replace("{fileName}", name).into(),
            message,
            tone: Tone::Danger,
            icon: icons::bytes("CircleAlert"),
            actions: vec![Action {
                label: tr(cx, "open_ok").into(),
                destructive: false,
            }],
            default: 0,
            cancel: 0,
        };
        let body = path_block(
            tr(cx, "ad_location").into(),
            directory.to_owned().into(),
            name.to_owned().into(),
            p,
            cx,
        );
        let workspace = cx.weak_entity();
        let identity = self.dialog.identity();
        self.dialog.render(
            spec,
            Some(body.into_any_element()),
            p,
            w,
            move |_, w, cx| {
                let _ = workspace.update(cx, |s, cx| {
                    if s.open_notice
                        .as_ref()
                        .is_none_or(|n| n.dialog.identity() != identity)
                    {
                        return;
                    }
                    let Some(mut notice) = s.open_notice.take() else {
                        return;
                    };
                    if notice.dialog.answer(w, cx) {
                        cx.notify();
                        s.show_next_notice(w, cx);
                    }
                });
            },
        )
    }
}

fn read_with_encoding(
    path: &Path,
    read: impl FnMut(&mut fs::File, &mut Vec<u8>) -> io::Result<usize>,
    selected: Option<securevault::local::Encoding>,
) -> io::Result<Loaded> {
    let (bytes, id) = securevault::local::read_stable(path, read)?;
    let binding = save::Binding::open(path, bytes, id, selected).map_err(|e| match e {
        securevault::local::Error::Decode => {
            io::Error::new(io::ErrorKind::InvalidData, OpenFailure::NeedsEncoding)
        }
        securevault::local::Error::Binary => {
            io::Error::new(io::ErrorKind::InvalidData, OpenFailure::Binary)
        }
        securevault::local::Error::Io(kind) => io::Error::from(kind),
        _ => io::ErrorKind::InvalidData.into(),
    })?;
    Ok(Loaded {
        text: binding.file.text().to_string(),
        id,
        binding,
    })
}

use securevault::workspace::tree::{Watch, scan};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Tree {
    pub(super) roots: Vec<PathBuf>,
    pub(super) expanded: HashSet<PathBuf>,
    pub(super) selection: HashSet<PathBuf>,
    watch: Option<Watch>,
    scanning: bool,
    pub(super) pending: bool,
    retry: Option<std::time::Instant>,
}

#[derive(Default)]
pub(super) struct Windows(pub Vec<(AnyWindowHandle, WeakEntity<Workspace>)>);
impl Global for Windows {}

impl Workspace {
    fn focus_existing(path: &Path, file: Option<FileId>, current: &Window, cx: &mut App) -> bool {
        let target = cx.global::<Windows>().0.iter().find_map(|(handle, weak)| {
            if *handle == current.window_handle() {
                return None;
            }
            let workspace = weak.upgrade()?;
            let state = workspace.read(cx);
            let index = if let Some(id) = file {
                Some(state.document_index(path, id)?)
            } else {
                state
                    .entries
                    .iter()
                    .any(|e| e.path == path && e.expanded.is_some())
                    .then_some(None)?
            };
            Some((*handle, workspace, index))
        });
        target.is_some_and(|(handle, workspace, index)| {
            handle
                .update(cx, |_, w, cx| {
                    w.activate_window();
                    workspace.update(cx, |s, cx| {
                        if let Some(i) = index {
                            if s.modal_open() || s.batch {
                                s.deferred_focus = Some(s.docs[i].editor.entity_id());
                            } else {
                                s.select(i, w, cx);
                            }
                        } else if s
                            .entries
                            .iter()
                            .any(|e| e.path == path && e.expanded == Some(false))
                        {
                            s.expand(path.to_owned(), false, w, cx);
                        } else {
                            s.sidebar = true;
                            cx.notify();
                        }
                    });
                })
                .is_ok()
        })
    }

    pub(super) fn open_error(
        &mut self,
        generation: u64,
        issue: OpenIssue,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        self.pending_notices.push_back(save::Pending::Open(issue));
        self.show_next_notice(w, cx);
    }

    pub(super) fn show_next_notice(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        // 保存を待つ一括処理中は、開く操作の再開だけを延期する。
        // Khi cả lượt đang chờ quyết định lưu, chỉ hoãn việc tiếp tục mở tệp.
        let next = if self.batch {
            let Some(i) = self
                .pending_notices
                .iter()
                .position(|p| matches!(p, save::Pending::Save(_)))
            else {
                return;
            };
            self.pending_notices.remove(i)
        } else {
            self.pending_notices.pop_front()
        };
        if let Some(next) = next {
            match next {
                save::Pending::Open(issue) => {
                    self.open_notice = Some(OpenNotice {
                        dialog: AppDialog::open(1, 0, w, cx),
                        issue,
                    })
                }
                save::Pending::Save(question) => {
                    self.save_notice = Some(save::Notice::open(*question, w, cx))
                }
            }
            cx.notify();
        } else {
            if let Some(id) = self.deferred_focus.take()
                && let Some(i) = self.index(id)
                && let Some((&p, j)) = self
                    .panes
                    .iter()
                    .filter_map(|(p, pane)| {
                        pane.tabs.iter().position(|t| t.doc == i).map(|j| (p, j))
                    })
                    .min_by_key(|(p, _)| **p != self.focused)
            {
                self.focused = p;
                self.panes.get_mut(&p).unwrap().select(j);
                self.focus_tab(w, cx);
            }
            for next in std::mem::take(&mut self.deferred_opens) {
                if self.panes.contains_key(&next.target) {
                    self.open_into(next.paths, next.target, false, w, cx);
                }
            }
        }
    }

    pub(super) fn document_index(&self, path: &Path, id: FileId) -> Option<usize> {
        self.docs
            .iter()
            .position(|d| d.id.matches(d.path.as_deref(), path, id) || d.binding.reserves(path, id))
    }

    pub(crate) fn read_text(path: &Path) -> io::Result<Loaded> {
        read_stable(path, fs::File::read_to_end)
    }

    pub(super) async fn picker_error(weak: &WeakEntity<Self>, cx: &mut AsyncWindowContext) {
        if let Ok(prompt) = cx.update(|_, cx| {
            save::Prompt::ok(
                tr(cx, "picker_failed_title").into(),
                tr(cx, "picker_failed_message").into(),
                save::Kind::Error,
            )
        }) {
            prompt.ask(weak, cx).await;
        }
    }

    pub(super) fn pick(&mut self, folders_only: bool, w: &Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: !folders_only,
            directories: folders_only || cx.can_select_mixed_files_and_dirs(),
            multiple: true,
            prompt: None,
        });
        let generation = self.generation;
        cx.spawn_in(w, async move |this, cx| {
            let paths = match paths.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) => return,
                _ => return Self::picker_error(&this, cx).await,
            };
            let _ = this.update_in(cx, |s, w, cx| {
                if generation != s.generation {
                    return;
                }
                if folders_only {
                    for path in paths {
                        if !Self::focus_existing(&path, None, w, cx) {
                            s.expand(path, true, w, cx);
                        }
                    }
                } else {
                    s.open_paths(paths, false, w, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_paths(
        &mut self,
        paths: Vec<PathBuf>,
        preview: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        self.open_into(paths.into_iter(), self.focused, preview, w, cx);
    }

    fn open_into(
        &mut self,
        mut paths: std::vec::IntoIter<PathBuf>,
        target: usize,
        preview: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if crate::ui::update::frozen(cx) {
            return;
        }
        self.generation += 1;
        let generation = self.generation;
        cx.spawn_in(w, async move |this, cx| {
            while let Some(path) = paths.next() {
                let resolved = cx
                    .background_executor()
                    .spawn(async move {
                        let resolved = path.canonicalize().and_then(|canonical| {
                            let meta = canonical.metadata()?;
                            let id = FileId::from_path(&canonical)?;
                            Ok((canonical, meta.is_dir(), id))
                        });
                        resolved.map_err(|_| path)
                    })
                    .await;
                let (path, dir, id) = match resolved {
                    Ok(value) => value,
                    Err(path) => {
                        let _ = this.update_in(cx, |s, w, cx| {
                            s.pause_open(
                                preview.then_some(generation),
                                OpenIssue::read(path),
                                Continuation { paths, target },
                                w,
                                cx,
                            );
                        });
                        return;
                    }
                };
                if dir {
                    let _ = this.update_in(cx, |s, w, cx| {
                        if crate::ui::update::frozen(cx) {
                            return;
                        }
                        if Self::focus_existing(&path, None, w, cx) {
                            return;
                        }
                        let empty = s.entries.is_empty()
                            && s.docs.len() == 1
                            && !s.docs[0].editor.read(cx).dirty();
                        if empty || s.entries.iter().any(|e| e.path == path) {
                            s.expand(path, true, w, cx);
                        } else {
                            let folder = path.clone();
                            let pending = open_window(workspace_options(cx), cx, move |w, cx| {
                                w.activate_window();
                                cx.new(|cx| {
                                    Workspace::new(None, Loaded::default(), Some(path), w, cx)
                                })
                            });
                            cx.spawn_in(w, async move |this, cx| {
                                if pending.await.is_err() {
                                    let _ = this.update_in(cx, |s, w, cx| {
                                        s.open_error(generation, OpenIssue::read(folder), w, cx)
                                    });
                                }
                            })
                            .detach();
                        }
                    });
                    continue;
                }
                let existing = this.update_in(cx, |s, w, cx| {
                    if crate::ui::update::frozen(cx) {
                        return None;
                    }
                    if !s.panes.contains_key(&target) || (preview && generation != s.generation) {
                        return None;
                    }
                    if Self::focus_existing(&path, Some(id), w, cx) {
                        return Some(true);
                    }
                    let found = s.document_index(&path, id);
                    if let Some(i) = found {
                        s.activate(i, target, preview, w, cx);
                    }
                    Some(found.is_some())
                });
                match existing {
                    Ok(Some(true)) => continue,
                    Ok(Some(false)) => (),
                    _ => return,
                }
                let (path, mut loaded) = cx
                    .background_spawn(async move {
                        let result = Self::read_text(&path);
                        (path, result)
                    })
                    .await;
                let mut encoding = securevault::local::Encoding::Utf8;
                if loaded
                    .as_ref()
                    .is_err_and(|e| matches!(failure(e), Some(OpenFailure::NeedsEncoding)))
                {
                    if !this
                        .update(cx, |s, cx| {
                            !crate::ui::update::frozen(cx)
                                && s.panes.contains_key(&target)
                                && (!preview || s.generation == generation)
                        })
                        .unwrap_or(false)
                    {
                        return;
                    }
                    let Some(enc) = save::pick_encoding(
                        &this,
                        cx,
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .as_ref(),
                        securevault::local::Encoding::Utf8,
                    )
                    .await
                    else {
                        continue;
                    };
                    encoding = enc;
                    let source = path.clone();
                    loaded = cx
                        .background_spawn(async move {
                            read_with_encoding(&source, fs::File::read_to_end, Some(enc))
                        })
                        .await;
                }
                let text = match loaded {
                    Ok(value) => value,
                    Err(error) => {
                        let reason = match failure(&error) {
                            Some(OpenFailure::Binary) => Reason::Binary,
                            Some(OpenFailure::NeedsEncoding) => Reason::Invalid(encoding),
                            None => Reason::Read,
                        };
                        let _ = this.update_in(cx, |s, w, cx| {
                            if crate::ui::update::frozen(cx) {
                                return;
                            }
                            s.pause_open(
                                preview.then_some(generation),
                                OpenIssue { path, reason },
                                Continuation { paths, target },
                                w,
                                cx,
                            );
                        });
                        return;
                    }
                };
                let _ = this.update_in(cx, |s, w, cx| {
                    if crate::ui::update::frozen(cx) {
                        return;
                    }
                    if !s.panes.contains_key(&target) || (preview && generation != s.generation) {
                        return;
                    }
                    if Self::focus_existing(&path, Some(text.id), w, cx) {
                        return;
                    }
                    if let Some(index) = s.document_index(&path, text.id) {
                        s.activate(index, target, preview, w, cx);
                        return;
                    }
                    if s.panes.contains_key(&target) {
                        s.focused = target;
                        s.add(Some(path), text, preview, w, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn pause_open(
        &mut self,
        preview: Option<u64>,
        issue: OpenIssue,
        next: Continuation,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.panes.contains_key(&next.target) || preview.is_some_and(|g| g != self.generation) {
            return;
        }
        if next.paths.len() != 0 {
            self.deferred_opens.push(next);
        }
        self.open_error(self.generation, issue, w, cx);
    }

    pub(super) fn folder(&mut self, i: usize, w: &Window, cx: &mut Context<Self>) {
        let entry = &mut self.entries[i];
        if entry.group_header {
            entry.expanded = Some(entry.expanded != Some(true));
            if entry.expanded == Some(false) {
                self.tree
                    .selection
                    .retain(|p| p.parent() != Some(entry.path.as_path()));
            }
            cx.notify();
            return;
        }
        let path = entry.path.clone();
        if entry.expanded == Some(true) || !path.is_absolute() {
            entry.expanded = Some(entry.expanded != Some(true));
            if path.is_absolute() {
                self.tree.expanded.retain(|p| !p.starts_with(&path));
                self.tree.pending = true;
                self.refresh_tree(w, cx);
            }
            cx.notify();
        } else {
            self.expand(path, false, w, cx);
        }
    }

    pub(super) fn expand(&mut self, path: PathBuf, root: bool, w: &Window, cx: &mut Context<Self>) {
        if root || self.tree.roots.is_empty() {
            if !self.tree.roots.iter().any(|p| path.starts_with(p)) {
                self.tree.roots.retain(|p| !p.starts_with(&path));
                self.tree.roots.push(path.clone());
            }
            for parent in path.ancestors().skip(1) {
                if !self.tree.roots.iter().any(|r| parent.starts_with(r)) {
                    break;
                }
                self.tree.expanded.insert(parent.to_owned());
            }
        }
        self.tree.expanded.insert(path);
        self.tree.pending = true;
        self.sidebar = true;
        self.refresh_tree(w, cx);
    }

    pub(super) fn refresh_tree(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.tree.scanning
            || (!self.tree.pending
                && !self.tree.watch.as_ref().is_some_and(Watch::take_change)
                && !self
                    .tree
                    .retry
                    .is_some_and(|at| at.elapsed().as_secs() >= 2))
        {
            return;
        }
        self.tree.scanning = true;
        self.tree.pending = false;
        let roots = self.tree.roots.clone();
        let expanded = self.tree.expanded.clone();
        let generation = self.generation;
        let job = cx.background_spawn(async move {
            let watch = Watch::new(&expanded);
            let (rows, failure) = scan(&roots, &expanded, true);
            (watch, rows, failure)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                s.tree.scanning = false;
                if s.tree.pending {
                    s.refresh_tree(w, cx);
                    return;
                }
                let (watch, rows, failure) = result;
                let scan_failed = failure.is_some();
                if let Some((path, _)) = failure {
                    s.tree
                        .roots
                        .retain(|root| rows.iter().any(|row| row.path == *root));
                    s.open_error(generation, OpenIssue::read(path), w, cx);
                }
                s.tree.expanded.clear();
                s.entries = rows
                    .into_iter()
                    .map(|row| {
                        if row.expanded == Some(true) {
                            s.tree.expanded.insert(row.path.clone());
                        }
                        Entry {
                            path: row.path,
                            group_header: false,
                            expanded: row.expanded,
                            size: None,
                        }
                    })
                    .collect();
                s.tree
                    .selection
                    .retain(|path| s.entries.iter().any(|entry| entry.path == *path));
                match watch {
                    Ok(watch) => {
                        s.tree.watch = Some(watch);
                        s.tree.retry = None;
                    }
                    Err(error) => {
                        s.tree.watch = None;
                        if !scan_failed
                            && s.tree.retry.is_none()
                            && let Some(path) = error.paths.first().or_else(|| s.tree.roots.first())
                        {
                            s.open_error(generation, OpenIssue::read(path.clone()), w, cx);
                        }
                        s.tree.retry = Some(std::time::Instant::now());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{HashSet, OpenFailure, Read, Workspace, failure, fs, io, read_stable, scan};

    #[test]
    fn failed_open_preserves_unicode_and_trailing_separators() {
        for (location, parts) in [
            ("Notes/日本語", ("Notes/", "日本語")),
            ("Notes/日本語/", ("", "Notes/日本語/")),
            ("Notes/Việt/.", ("", "Notes/Việt/.")),
            ("/", ("", "/")),
        ] {
            assert_eq!(super::location_parts(location), parts);
        }
    }

    #[test]
    fn changed_file_restarts_once_and_never_returns_mixed_bytes() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("sv-read-{}", std::process::id()));
        fs::create_dir(&root)?;
        let path = root.join("note");
        for mode in ["overwrite", "swap", "continuous"] {
            fs::write(&path, "OLD-HEADOLD-TAIL\n")?;
            let mut attempts = 0;
            let result = read_stable(&path, |file, bytes| {
                attempts += 1;
                (&mut *file).take(8).read_to_end(bytes)?;
                if attempts == 1 {
                    let next = root.join("next");
                    if mode == "swap" {
                        fs::write(&next, "NEW-HEADNEW-TAIL\n")?;
                        fs::File::options()
                            .write(true)
                            .open(&next)?
                            .set_modified(file.metadata()?.modified()?)?;
                        fs::rename(next, &path)?;
                    } else {
                        fs::write(&path, "NEW-HEADNEW-TAIL\n")?;
                        fs::File::options()
                            .write(true)
                            .open(&path)?
                            .set_modified(std::time::SystemTime::UNIX_EPOCH)?;
                    }
                } else if mode == "continuous" {
                    fs::write(&path, "short")?;
                }
                file.read_to_end(bytes)
            });
            assert_eq!(attempts, 2, "{mode}: {result:?}");
            if mode == "continuous" {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WouldBlock);
            } else {
                assert_eq!(result?.text, "NEW-HEADNEW-TAIL\n");
            }
        }
        fs::remove_dir_all(root)
    }

    #[test]
    fn tree_is_lazy_and_rejects_non_text_without_altering_sources() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("sv-tree-{}", std::process::id()));
        fs::create_dir(&root)?;
        let result = (|| {
            let folder = root.join("Sub");
            fs::create_dir(&folder)?;
            let file = root.join("日本語");
            fs::write(&file, "Việt\r\n")?;
            fs::write(folder.join("日本語"), "B")?;
            let roots = std::slice::from_ref(&root);
            let (entries, error) = scan(roots, &HashSet::from([root.clone()]), true);
            assert!(error.is_none());
            assert_eq!(entries.len(), 3);
            assert_eq!(entries[1].path, folder);
            assert_eq!(entries[1].expanded, Some(false));
            assert_eq!(Workspace::read_text(&entries[2].path)?.text, "Việt\r\n");
            let (expanded, error) = scan(roots, &HashSet::from([root.clone(), folder]), true);
            assert!(error.is_none());
            assert_eq!(Workspace::read_text(&expanded[2].path)?.text, "B");
            for (bytes, binary) in [(b"x\0".as_slice(), true), (&[0xff], false)] {
                fs::write(&file, bytes)?;
                let error = Workspace::read_text(&file).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::InvalidData);
                assert_eq!(matches!(failure(&error), Some(OpenFailure::Binary)), binary);
                assert_eq!(fs::read(&file)?, bytes);
            }
            Ok(())
        })();
        fs::remove_dir_all(root)?;
        result
    }
}
