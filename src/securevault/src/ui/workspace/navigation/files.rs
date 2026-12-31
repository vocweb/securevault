use super::*;
use ignore::WalkBuilder;
use std::{
    collections::HashSet,
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) struct Index {
    pub(super) roots: String,
    data: Arc<Paths>,
    cancelled: Arc<AtomicBool>,
    search: Option<Task<()>>,
}

#[derive(Clone)]
struct Paths {
    roots: Vec<PathBuf>,
    open: HashSet<PathBuf>,
    files: Vec<PathBuf>,
}

impl Drop for Index {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Index {
    pub(super) fn new(workspace: &Workspace, input: EntityId, cx: &mut Context<Workspace>) -> Self {
        let roots = workspace.tree.roots.clone();
        let open: HashSet<_> = workspace
            .docs
            .iter()
            .filter_map(|d| d.path.clone())
            .collect();
        let cancelled = Arc::new(AtomicBool::new(false));
        let root_names = roots
            .iter()
            .map(|root| root_label(root, &roots))
            .collect::<Vec<_>>()
            .join(", ");
        let data = Arc::new(Paths {
            roots,
            open,
            files: Vec::new(),
        });
        if !data.roots.is_empty() {
            let paths = data.clone();
            let stop = cancelled.clone();
            let scan = cx.background_spawn(async move {
                let mut files = Vec::new();
                for root in &paths.roots {
                    let walker = WalkBuilder::new(root)
                        .hidden(false)
                        .require_git(false)
                        .filter_entry(|entry| entry.file_name() != ".git")
                        .build();
                    for entry in walker.flatten() {
                        if stop.load(Ordering::Relaxed) {
                            return None;
                        }
                        if entry.file_type().is_some_and(|t| t.is_file())
                            && !paths.open.contains(entry.path())
                        {
                            files.push(entry.into_path());
                        }
                    }
                }
                Some(files)
            });
            cx.spawn(async move |this, cx| {
                let Some(files) = scan.await else { return };
                let _ = this.update(cx, |s, cx| {
                    let Some(overlay) = s.navigation.overlay.as_mut() else {
                        return;
                    };
                    if overlay.input.entity_id() == input
                        && let Mode::Files(index) = &mut overlay.mode
                    {
                        Arc::make_mut(&mut index.data).files = files;
                        overlay.refresh(cx);
                    }
                });
            })
            .detach();
        }
        Self {
            roots: root_names,
            data,
            cancelled,
            search: None,
        }
    }

    pub(super) fn search(&mut self, query: &str, input: EntityId, cx: &mut Context<Workspace>) {
        let data = self.data.clone();
        let query: String = query.split_whitespace().collect();
        let work = cx.background_spawn(async move { data.matches(&query) });
        // 前の検索タスクを破棄し、古い結果が新しい選択を上書きするのを防ぐ。
        // Huỷ tác vụ cũ để kết quả đến muộn không ghi đè lựa chọn mới.
        self.search = Some(cx.spawn(async move |this, cx| {
            let (rows, total) = work.await;
            let _ = this.update(cx, |s, cx| {
                if let Some(overlay) = s.navigation.overlay.as_mut()
                    && overlay.input.entity_id() == input
                {
                    overlay.rows = rows;
                    overlay.total = total;
                    overlay.select(0, true);
                    cx.notify();
                }
            });
        }));
    }
}

fn root_label(root: &Path, roots: &[PathBuf]) -> String {
    let distinct = roots
        .iter()
        .all(|r| r == root || r.file_name() != root.file_name());
    if distinct && let Some(name) = root.file_name() {
        name.to_string_lossy().into_owned()
    } else {
        root.to_string_lossy().into_owned()
    }
}

impl Paths {
    fn matches(&self, query: &str) -> (Vec<ChoiceRow>, usize) {
        let mut roots: Vec<_> = self.roots.iter().map(PathBuf::as_path).collect();
        for path in &self.open {
            if !roots.iter().any(|root| path.starts_with(root))
                && let Some(parent) = path.parent()
            {
                roots.push(parent);
            }
        }
        let files = self.open.iter().chain(&self.files).map(PathBuf::as_path);
        let picker = nav::quick_open(&roots, files, query, ());
        let total = picker.rows().len();
        let mut rows = Vec::with_capacity(total.min(50));
        let add = |rows: &mut Vec<_>, hit: &nav::FileRow<'_>| {
            let path = hit.path;
            let parent = path.parent().unwrap_or(path);
            let detail = if let Some(root) = self.roots.iter().find(|root| parent.starts_with(root))
            {
                let name = root_label(root, &self.roots);
                if root == parent {
                    name
                } else {
                    format!(
                        "{} · {}",
                        parent.strip_prefix(root).unwrap().display(),
                        name
                    )
                }
            } else {
                parent.to_string_lossy().into_owned()
            };
            rows.push(ChoiceRow {
                target: Target::File(path.to_owned()),
                label: path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
                    .into(),
                detail: detail.into(),
                matches: hit.name_matches.clone(),
                heading: None,
            });
        };
        if query.is_empty() {
            for hit in picker
                .rows()
                .iter()
                .filter(|r| self.open.contains(r.path))
                .take(50)
            {
                add(&mut rows, hit);
            }
            if let Some(first) = rows.first_mut() {
                first.heading = Some("p05_qo_recent");
            }
        }
        for hit in picker
            .rows()
            .iter()
            .filter(|r| !query.is_empty() || !self.open.contains(r.path))
            .take(50 - rows.len())
        {
            add(&mut rows, hit);
        }
        (rows, total)
    }
}
