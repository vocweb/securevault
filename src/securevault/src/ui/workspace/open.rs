use super::*;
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

fn read_stable(
    path: &Path,
    read: impl FnMut(&mut fs::File, &mut Vec<u8>) -> io::Result<usize>,
) -> io::Result<Loaded> {
    read_with_encoding(path, read, None)
}

#[derive(Debug)]
struct NeedsEncoding;
impl std::fmt::Display for NeedsEncoding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Decode")
    }
}
impl std::error::Error for NeedsEncoding {}

fn read_with_encoding(
    path: &Path,
    read: impl FnMut(&mut fs::File, &mut Vec<u8>) -> io::Result<usize>,
    selected: Option<securevault::local::Encoding>,
) -> io::Result<Loaded> {
    let (bytes, id) = securevault::local::read_stable(path, read)?;
    let binding = save::Binding::open(path, bytes, id, selected).map_err(|e| match e {
        securevault::local::Error::Decode => {
            io::Error::new(io::ErrorKind::InvalidData, NeedsEncoding)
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

fn children(root: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(root)? {
        let item = item?;
        let kind = item.file_type()?;
        if kind.is_dir() || kind.is_file() {
            entries.push(Entry {
                path: item.path(),
                expanded: kind.is_dir().then_some(false),
                size: None,
            });
        }
    }
    entries.sort_unstable_by(|a, b| {
        b.expanded
            .is_some()
            .cmp(&a.expanded.is_some())
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(entries)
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
                            s.select(i, w, cx);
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

    fn open_error(
        &self,
        generation: u64,
        error: io::Error,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        let detail = if error.kind() == io::ErrorKind::InvalidData {
            "open_invalid_text"
        } else {
            "open_read_error"
        };
        drop(w.prompt(
            PromptLevel::Warning,
            tr(cx, "open_failed"),
            Some(tr(cx, detail)),
            &[tr(cx, "open_ok")],
            cx,
        ));
    }

    pub(super) fn document_index(&self, path: &Path, id: FileId) -> Option<usize> {
        self.docs
            .iter()
            .position(|d| d.id.matches(d.path.as_deref(), path, id) || d.binding.reserves(path, id))
    }

    pub(crate) fn read_text(path: &Path) -> io::Result<Loaded> {
        read_stable(path, fs::File::read_to_end)
    }

    pub(super) fn pick(&mut self, folders_only: bool, w: &Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: !folders_only,
            directories: true,
            multiple: false,
            prompt: None,
        });
        let generation = self.generation;
        cx.spawn_in(w, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update_in(cx, |s, w, cx| {
                    if generation == s.generation {
                        s.open_paths(paths, false, w, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn open_initial(&mut self, path: PathBuf, w: &Window, cx: &mut Context<Self>) {
        self.open_paths(vec![path], false, w, cx);
    }
    pub(super) fn open_paths(
        &mut self,
        paths: Vec<PathBuf>,
        preview: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        self.generation += 1;
        let generation = self.generation;
        let target = self.focused;
        cx.spawn_in(w, async move |this, cx| {
            for path in paths {
                let resolved = cx
                    .background_executor()
                    .spawn(async move {
                        let path = path.canonicalize()?;
                        let meta = path.metadata()?;
                        io::Result::Ok((path, meta.is_dir(), FileId::from_metadata(&meta)))
                    })
                    .await;
                let (path, dir, id) = match resolved {
                    Ok(value) => value,
                    Err(error) => {
                        let _ =
                            this.update_in(cx, |s, w, cx| s.open_error(generation, error, w, cx));
                        continue;
                    }
                };
                if dir {
                    let _ = this.update_in(cx, |s, w, cx| {
                        if Self::focus_existing(&path, None, w, cx) {
                            return;
                        }
                        let empty = s.entries.is_empty()
                            && s.docs.len() == 1
                            && !s.docs[0].editor.read(cx).dirty();
                        if empty || s.entries.iter().any(|e| e.path == path) {
                            s.expand(path, true, w, cx);
                        } else {
                            let pending =
                                open_window(window_options(1280., 800., cx), cx, move |w, cx| {
                                    w.activate_window();
                                    cx.new(|cx| {
                                        Workspace::new(None, Loaded::default(), Some(path), w, cx)
                                    })
                                });
                            cx.spawn_in(w, async move |this, cx| {
                                if pending.await.is_err() {
                                    let _ = this.update_in(cx, |s, w, cx| {
                                        s.open_error(generation, io::ErrorKind::Other.into(), w, cx)
                                    });
                                }
                            })
                            .detach();
                        }
                    });
                    continue;
                }
                let existing = this.update_in(cx, |s, w, cx| {
                    if preview && generation != s.generation {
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
                if loaded
                    .as_ref()
                    .is_err_and(|e| e.get_ref().is_some_and(|e| e.is::<NeedsEncoding>()))
                {
                    if !this
                        .update(cx, |s, _| s.generation == generation)
                        .unwrap_or(false)
                    {
                        return;
                    }
                    let Some(enc) =
                        save::pick_encoding(cx, securevault::local::Encoding::Utf8).await
                    else {
                        continue;
                    };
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
                        let _ =
                            this.update_in(cx, |s, w, cx| s.open_error(generation, error, w, cx));
                        continue;
                    }
                };
                let _ = this.update_in(cx, |s, w, cx| {
                    if preview && generation != s.generation {
                        return;
                    }
                    if Self::focus_existing(&path, Some(text.id), w, cx) {
                        return;
                    }
                    if let Some(index) = s.document_index(&path, text.id) {
                        s.activate(index, target, preview, w, cx);
                        return;
                    }
                    if s.entries.is_empty() {
                        s.entries.push(Entry {
                            path: path.clone(),
                            expanded: None,
                            size: None,
                        });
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

    pub(super) fn folder(&mut self, i: usize, w: &Window, cx: &mut Context<Self>) {
        let entry = &mut self.entries[i];
        let path = entry.path.clone();
        if entry.expanded == Some(true) || !path.is_absolute() {
            entry.expanded = Some(entry.expanded != Some(true));
            if path.is_absolute() {
                let count = self.entries[i + 1..]
                    .iter()
                    .take_while(|e| e.path.starts_with(&path))
                    .count();
                self.entries.drain(i + 1..i + 1 + count);
            }
            cx.notify();
        } else {
            self.expand(path, false, w, cx);
        }
    }

    pub(super) fn expand(&mut self, path: PathBuf, root: bool, w: &Window, cx: &mut Context<Self>) {
        let generation = self.generation;
        cx.spawn_in(w, async move |this, cx| {
            let listing = cx
                .background_executor()
                .spawn(async move { children(&path).map(|rows| (path, rows)) })
                .await;
            let (path, rows) = match listing {
                Ok(value) => value,
                Err(error) => {
                    let _ = this.update_in(cx, |s, w, cx| s.open_error(generation, error, w, cx));
                    return;
                }
            };
            let _ = this.update_in(cx, |s, _, cx| {
                let index = match s.entries.iter().position(|e| e.path == path) {
                    Some(i) => i,
                    None if root => {
                        s.entries.retain(|e| !e.path.starts_with(&path));
                        s.entries.push(Entry {
                            path,
                            expanded: Some(false),
                            size: None,
                        });
                        s.entries.len() - 1
                    }
                    None => return,
                };
                if root && s.entries[index].expanded == Some(true) {
                    let count = s.entries[index + 1..]
                        .iter()
                        .take_while(|e| e.path.starts_with(&s.entries[index].path))
                        .count();
                    s.entries.drain(index + 1..index + 1 + count);
                }
                if root || s.entries[index].expanded == Some(false) {
                    s.entries[index].expanded = Some(true);
                    s.entries.splice(index + 1..index + 1, rows);
                }
                s.sidebar = true;
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Read, Workspace, children, fs, io, read_stable};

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
            assert_eq!(attempts, 2);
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
            let entries = children(&root)?;
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[0].path, folder);
            assert_eq!(entries[0].expanded, Some(false));
            assert_eq!(Workspace::read_text(&entries[1].path)?.text, "Việt\r\n");
            assert_eq!(Workspace::read_text(&children(&folder)?[0].path)?.text, "B");
            for bytes in [b"x\0".as_slice(), &[0xff]] {
                fs::write(&file, bytes)?;
                assert_eq!(
                    Workspace::read_text(&file).unwrap_err().kind(),
                    io::ErrorKind::InvalidData
                );
                assert_eq!(fs::read(&file)?, bytes);
            }
            Ok(())
        })();
        fs::remove_dir_all(root)?;
        result
    }
}
