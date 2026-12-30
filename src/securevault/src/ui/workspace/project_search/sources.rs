use super::*;
use ignore::WalkBuilder;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::{io, path::Path, sync::atomic::AtomicBool};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct OpenFile {
    editor: EntityId,
    path: Option<PathBuf>,
    revision: u64,
}

impl OpenFile {
    pub(super) fn capture(doc: &Document, cx: &App) -> Self {
        Self {
            editor: doc.editor.entity_id(),
            path: doc.path.clone(),
            revision: doc.editor.read(cx).generation(),
        }
    }

    pub(super) fn current(&self, doc: &Document, cx: &App) -> bool {
        self.editor == doc.editor.entity_id()
            && self.path == doc.path
            && self.revision == doc.editor.read(cx).generation()
    }
}

pub(super) struct Sources {
    pub open: Vec<OpenFile>,
    pub disk: HashMap<u64, FileId>,
    pub skipped: usize,
    pub changed: Arc<AtomicBool>,
    _watch: Option<RecommendedWatcher>,
}

fn watch(roots: &[PathBuf], changed: &Arc<AtomicBool>) -> notify::Result<RecommendedWatcher> {
    let flag = changed.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if !matches!(event, Ok(e) if e.kind.is_access()) {
            flag.store(true, Ordering::Release);
        }
    })?;
    for root in roots {
        watcher.watch(root, RecursiveMode::Recursive)?;
    }
    Ok(watcher)
}

fn excluded(name: &std::ffi::OsStr) -> bool {
    matches!(
        name.to_str(),
        Some(".git" | ".svn" | ".hg" | ".DS_Store" | "Thumbs.db" | "Desktop.ini")
    )
}

fn walk(root: &Path, scope: &Scope) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
    builder
        .standard_filters(!scope.include_ignored)
        .parents(false)
        .git_global(false)
        .require_git(false)
        .hidden(false)
        .filter_entry(|entry| entry.depth() == 0 || !excluded(entry.file_name()))
        .sort_by_file_path(|a, b| a.cmp(b));
    builder
}

pub(super) fn scan(
    query: Query,
    scope: Scope,
    mut buffers: Vec<Source>,
    stamps: Vec<OpenFile>,
    progress: &Arc<Progress>,
) -> Result<(Engine, Sources), SearchError> {
    let changed = Arc::new(AtomicBool::new(false));
    let mut sources = Sources {
        _watch: if scope.roots.is_empty() {
            None
        } else {
            watch(&scope.roots, &changed).ok()
        },
        changed,
        disk: HashMap::new(),
        open: stamps,
        skipped: 0,
    };
    if !scope.roots.is_empty() && sources._watch.is_none() {
        return Err(SearchError::Stale);
    }
    let canceled = || Arc::strong_count(progress) == 1;
    let accepts = scope.filter()?;
    let mut candidates = Vec::new();
    if scope.roots.is_empty() {
        buffers.retain(&accepts);
        candidates = buffers;
    } else if scope.open_only {
        let mut matchers = scope
            .roots
            .iter()
            .map(|root| (root, walk(root, &scope).build_matchers().remove(0)))
            .collect::<Vec<_>>();
        candidates = buffers
            .into_iter()
            .filter(|doc| {
                accepts(doc)
                    && matchers.iter_mut().any(|(root, matcher)| {
                        doc.path.strip_prefix(root).is_ok_and(|relative| {
                            !relative.iter().any(excluded)
                                && !matcher.matched(relative, false).is_ignore()
                        })
                    })
            })
            .collect();
    } else {
        let mut next = sources.open.len() as u64;
        let mut open: HashMap<_, _> = buffers
            .into_iter()
            .map(|doc| (doc.path.clone(), doc))
            .collect();
        let mut seen = HashSet::new();
        for root in &scope.roots {
            for entry in walk(root, &scope).build() {
                if canceled() {
                    return Err(SearchError::Stale);
                }
                let Ok(entry) = entry else {
                    sources.skipped += 1;
                    continue;
                };
                if !entry.file_type().is_some_and(|k| k.is_file()) {
                    continue;
                }
                let path = entry.into_path();
                if scope.roots.len() > 1 && !seen.insert(path.clone()) {
                    continue;
                }
                let candidate = if let Some(doc) = open.remove(&path) {
                    doc
                } else {
                    let id = next;
                    next += 1;
                    Source {
                        id,
                        path,
                        open: false,
                        ignored: false,
                        revision: 0,
                        text: Default::default(),
                    }
                };
                if accepts(&candidate) {
                    candidates.push(candidate);
                }
            }
        }
    }
    drop(accepts);
    progress.total.store(candidates.len(), Ordering::Relaxed);
    // 開いたファイルはディスクを読み直さず、未保存の編集を含むスナップショットを検索する。
    // Tìm trên bản chụp có cả phần chưa lưu của tệp đang mở, không đọc lại từ đĩa.
    let files = candidates
        .into_iter()
        .take_while(|_| !canceled())
        .filter_map(|mut doc| {
            progress.done.fetch_add(1, Ordering::Relaxed);
            if !doc.open {
                match Workspace::read_text(&doc.path) {
                    Ok(file) => {
                        sources.disk.insert(doc.id, file.id);
                        doc.text = file.text.as_str().into();
                    }
                    Err(e) => {
                        if e.kind() != io::ErrorKind::InvalidData {
                            sources.skipped += 1;
                        }
                        return None;
                    }
                }
            }
            Some(doc)
        });
    let model = Engine::scan_sources(query, scope, files, canceled)?;
    let matched = model
        .files()?
        .filter(|f| !f.document.open)
        .map(|f| (f.document.id, sources.disk[&f.document.id]))
        .collect();
    sources.disk = matched;
    Ok((model, sources))
}

pub(super) fn reload(
    pending: Vec<(Source, FileId)>,
) -> Result<Vec<(u64, PathBuf, Loaded)>, SearchError> {
    pending
        .into_iter()
        .map(|(doc, id)| {
            let loaded = Workspace::read_text(&doc.path).map_err(|_| SearchError::Stale)?;
            if loaded.id != id || doc.text.slice(..) != loaded.text.as_str() {
                return Err(SearchError::Stale);
            }
            Ok((doc.id, doc.path, loaded))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Arc, HashSet, Ordering, Progress, Query, Scope, Source, io, scan};
    use std::fs;

    #[test]
    fn scan_combines_open_only_with_nested_ignores_and_globs() -> io::Result<()> {
        let fixture = std::env::temp_dir().join(format!("sv-search-ignore-{}", std::process::id()));
        fs::create_dir(&fixture)?;
        let result = (|| {
            let root = fixture.join("project");
            let other = fixture.join("other");
            for directory in [
                root.join(".git/info"),
                root.join("sub/deep"),
                root.join("sub/pruned"),
                other.clone(),
            ] {
                fs::create_dir_all(directory)?;
            }
            fs::write(fixture.join(".ignore"), "*.txt\n")?;
            fs::write(
                root.join(".gitignore"),
                "*.blocked\nsub/pruned/\nsub/overridden.txt\n",
            )?;
            fs::write(root.join(".ignore"), "!sub/priority.txt\n")?;
            fs::write(root.join(".git/info/exclude"), "sub/info.txt\n")?;
            fs::write(
                root.join("sub/.gitignore"),
                "secret.txt\npriority.txt\n!overridden.txt\n",
            )?;
            fs::write(root.join("sub/.ignore"), "dot-ignore.txt\n!keep.blocked\n")?;
            fs::write(root.join("sub/deep/.gitignore"), "deep-secret.txt\n")?;
            fs::write(root.join("sub/pruned/.ignore"), "!revive.txt\n")?;

            let visible = [
                root.join("sub/visible.txt"),
                root.join("sub/overridden.txt"),
                root.join("sub/keep.blocked"),
                root.join("sub/priority.txt"),
                root.join("sub/.note.txt"),
                other.join("visible.txt"),
            ];
            let ignored = [
                root.join("sub/secret.txt"),
                root.join("sub/dot-ignore.txt"),
                root.join("sub/deep/deep-secret.txt"),
                root.join("sub/pruned/revive.txt"),
                root.join("sub/info.txt"),
            ];
            let excluded = [
                root.join("sub/excluded.txt"),
                root.join(".git/metadata.txt"),
                fixture.join("outside.txt"),
            ];
            let closed = root.join("sub/closed.txt");
            fs::write(&closed, "needle on disk")?;
            let buffers = visible
                .iter()
                .chain(&ignored)
                .chain(&excluded)
                .enumerate()
                .map(|(index, path)| {
                    fs::write(path, "old disk contents")?;
                    Ok(Source {
                        id: 100 + index as u64,
                        path: path.clone(),
                        open: true,
                        ignored: false,
                        revision: 7,
                        text: "needle from unsaved buffer".into(),
                    })
                })
                .collect::<io::Result<Vec<_>>>()?;

            for open_only in [false, true] {
                for include_ignored in [false, true] {
                    let scope = Scope {
                        roots: vec![root.clone(), other.clone()],
                        include: vec!["*.txt".into(), "*.blocked".into()],
                        exclude: vec!["excluded.txt".into()],
                        open_only,
                        include_ignored,
                    };
                    let progress = Arc::new(Progress::default());
                    let _ticket = progress.clone();
                    let (model, sources) = scan(
                        Query::literal("needle"),
                        scope,
                        buffers.clone(),
                        Vec::new(),
                        &progress,
                    )
                    .unwrap();
                    let actual = model
                        .files()
                        .unwrap()
                        .map(|file| {
                            assert_eq!(file.ranges.len(), 1);
                            if file.document.open {
                                assert_eq!(
                                    file.document.text.to_string(),
                                    "needle from unsaved buffer"
                                );
                            }
                            file.document.path.clone()
                        })
                        .collect::<HashSet<_>>();
                    let mut expected = visible.iter().cloned().collect::<HashSet<_>>();
                    if include_ignored {
                        expected.extend(ignored.iter().cloned());
                    }
                    if !open_only {
                        expected.insert(closed.clone());
                    }
                    assert_eq!(
                        actual, expected,
                        "open_only={open_only}, include_ignored={include_ignored}"
                    );
                    assert_eq!(sources.skipped, 0);
                    assert_eq!(
                        progress.done.load(Ordering::Relaxed),
                        progress.total.load(Ordering::Relaxed)
                    );
                }
            }
            Ok(())
        })();
        fs::remove_dir_all(fixture)?;
        result
    }
}
