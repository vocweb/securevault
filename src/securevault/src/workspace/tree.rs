use ignore::gitignore::{Gitignore, GitignoreBuilder};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(test)]
mod tests;

pub struct Row {
    pub path: PathBuf,
    pub expanded: Option<bool>,
}

pub struct Watch {
    _watcher: RecommendedWatcher,
    changed: Arc<AtomicBool>,
}

impl Watch {
    pub fn new(directories: &HashSet<PathBuf>) -> notify::Result<Self> {
        let changed = Arc::new(AtomicBool::new(false));
        let signal = changed.clone();
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if !matches!(event, Ok(e) if e.kind.is_access()) {
                    signal.store(true, Ordering::Release);
                }
            })?;
        for directory in directories {
            if directory.is_dir() {
                watcher.watch(directory, RecursiveMode::NonRecursive)?;
            }
        }
        Ok(Self {
            _watcher: watcher,
            changed,
        })
    }

    pub fn take_change(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }
}

pub fn scan(
    roots: &[PathBuf],
    expanded: &HashSet<PathBuf>,
    dotfiles: bool,
) -> (Vec<Row>, Option<(PathBuf, io::Error)>) {
    let mut rows = Vec::new();
    let mut failure = None;
    for root in roots {
        let start = rows.len();
        rows.push(Row {
            path: root.clone(),
            expanded: Some(expanded.contains(root)),
        });
        if expanded.contains(root)
            && let Err(error) = children(
                root,
                expanded,
                dotfiles,
                &mut rows,
                &mut Vec::new(),
                &mut HashSet::new(),
            )
        {
            // 子の列挙が終わるまで行を追加しないため、末尾が失敗したディレクトリを指す。
            // Chỉ thêm hàng con sau khi liệt kê xong nên hàng cuối là thư mục bị lỗi.
            let failed = rows.pop().unwrap().path;
            rows.truncate(start);
            if error.kind() != io::ErrorKind::NotFound || root.is_dir() {
                rows.push(Row {
                    path: root.clone(),
                    expanded: Some(false),
                });
            }
            failure.get_or_insert((failed, error));
        }
    }
    (rows, failure)
}

fn children(
    dir: &Path,
    expanded: &HashSet<PathBuf>,
    dotfiles: bool,
    rows: &mut Vec<Row>,
    filters: &mut Vec<Gitignore>,
    ancestors: &mut HashSet<PathBuf>,
) -> io::Result<()> {
    let real = dir.canonicalize()?;
    if ancestors.contains(&real) {
        return Ok(());
    }
    ancestors.insert(real.clone());
    let mut builder = GitignoreBuilder::new(dir);
    for name in [".gitignore", ".ignore"] {
        let path = dir.join(name);
        if path.is_file()
            && let Some(error) = builder.add(path)
        {
            return Err(io::Error::other(error));
        }
    }
    filters.push(builder.build().map_err(io::Error::other)?);
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if (!dotfiles && name.as_encoded_bytes().starts_with(b"."))
            || matches!(
                name.to_str(),
                Some(".git" | ".svn" | ".hg" | ".DS_Store" | "Thumbs.db" | "Desktop.ini")
            )
        {
            continue;
        }
        let path = entry.path();
        let mut kind = entry.file_type()?;
        if kind.is_symlink() {
            let Ok(target) = path.canonicalize() else {
                continue;
            };
            if ancestors.contains(&target) {
                continue;
            }
            kind = target.metadata()?.file_type();
        }
        if (!kind.is_dir() && !kind.is_file())
            || (!(kind.is_dir() && expanded.contains(&path))
                && filters
                    .iter()
                    .rev()
                    .map(|rules| rules.matched(&path, kind.is_dir()))
                    .find(|m| !m.is_none())
                    .is_some_and(|m| m.is_ignore()))
        {
            continue;
        }
        entries.push((!kind.is_dir(), path));
    }
    entries.sort_unstable();
    for (file, path) in entries {
        let open = !file && expanded.contains(&path);
        let index = rows.len();
        rows.push(Row {
            expanded: (!file).then_some(open),
            path,
        });
        if open {
            let path = rows[index].path.clone();
            children(&path, expanded, dotfiles, rows, filters, ancestors)?;
        }
    }
    ancestors.remove(&real);
    filters.pop();
    Ok(())
}
