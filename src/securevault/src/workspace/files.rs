use crate::editor::FileId;
use crate::local::{self, Pane, Workspace};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};

mod copy;
mod delete;
mod publish;
#[cfg(test)]
mod tests;

pub use copy::{Clipboard, Collision, Transfer, import};
pub use delete::{Confirmation, Delete, DeleteScope, delete};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    File,
    Folder,
}

impl Kind {
    fn of(metadata: &fs::Metadata) -> io::Result<Self> {
        if metadata.is_file() {
            Ok(Self::File)
        } else if metadata.is_dir() {
            Ok(Self::Folder)
        } else {
            Err(ErrorKind::Unsupported.into())
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct PathMove {
    pub from: PathBuf,
    pub to: PathBuf,
}

impl PathMove {
    pub fn rebase(&self, path: &Path) -> Option<PathBuf> {
        let suffix = path.strip_prefix(&self.from).ok()?;
        Some(if suffix.as_os_str().is_empty() {
            self.to.clone()
        } else {
            self.to.join(suffix)
        })
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Change {
    Created,
    Replaced,
    Merged,
    Moved(PathMove),
    Deleted,
    Skipped,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Failure {
    Io(ErrorKind),
    Reconcile(local::Error),
    Incomplete,
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

#[derive(Debug)]
pub struct Outcome {
    pub source: PathBuf,
    pub destination: Option<PathBuf>,
    pub result: Result<Change, Failure>,
}

pub type OpenFiles<'a> = &'a [(&'a Workspace, &'a Pane)];

fn check_idle(open: OpenFiles<'_>, root: &Path) -> io::Result<()> {
    for (_, pane) in open {
        if pane.path().is_some_and(|p| p.starts_with(root))
            && (pane.saving() || pane.uncertain_path().is_some())
        {
            return Err(ErrorKind::WouldBlock.into());
        }
    }
    Ok(())
}

fn reconcile(open: OpenFiles<'_>, root: &Path) -> Result<(), Failure> {
    let mut first_error = None;
    for (store, pane) in open {
        if pane.path().is_some_and(|p| p.starts_with(root)) {
            let result = pane
                .read_current_target()
                .and_then(|target| store.reconcile(pane, target));
            if let Err(error) = result {
                first_error.get_or_insert(Failure::Reconcile(error));
            }
        }
    }
    first_error.map_or(Ok(()), Err)
}

fn check_name(name: &OsStr) -> io::Result<()> {
    if !matches!(Path::new(name).components().next(), Some(Component::Normal(n)) if n == name)
        || name.as_encoded_bytes().contains(&0)
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    #[cfg(windows)]
    {
        let value = name.to_string_lossy();
        let base = value
            .split('.')
            .next()
            .unwrap()
            .trim_end()
            .to_ascii_uppercase();
        let device = base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"));
        if value.ends_with([' ', '.'])
            || value.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*'])
            || value.chars().any(|c| c < ' ')
            || matches!(
                base.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || device.is_some_and(|n| n.chars().count() == 1 && "123456789¹²³".contains(n))
        {
            return Err(ErrorKind::InvalidInput.into());
        }
    }
    Ok(())
}

fn entry_name(path: &Path) -> io::Result<&OsStr> {
    let name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
    check_name(name)?;
    if path.components().any(|c| c == Component::ParentDir) {
        return Err(ErrorKind::InvalidInput.into());
    }
    Ok(name)
}

fn selection(paths: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    let mut selected = Vec::<PathBuf>::new();
    for path in paths {
        entry_name(path)?;
        if !selected.iter().any(|parent| path.starts_with(parent)) {
            selected.retain(|child| !child.starts_with(path));
            selected.push(path.clone());
        }
    }
    Ok(selected)
}

pub fn create(parent: &Path, name: &OsStr, kind: Kind) -> io::Result<PathBuf> {
    check_name(name)?;
    let path = parent.join(name);
    match kind {
        Kind::File => drop(fs::File::create_new(&path)?),
        Kind::Folder => fs::create_dir(&path)?,
    }
    Ok(path)
}

pub fn move_entry(source: &Path, parent: &Path, name: &OsStr) -> io::Result<PathMove> {
    entry_name(source)?;
    check_name(name)?;
    let to = parent.join(name);
    publish::move_new(source, &to)?;
    Ok(PathMove {
        from: source.to_owned(),
        to,
    })
}

pub fn rename_stem(source: &Path, stem: &OsStr) -> io::Result<PathMove> {
    check_name(stem)?;
    let mut name = OsString::from(stem);
    if source.symlink_metadata()?.is_file()
        && let Some(ext) = source.extension()
    {
        name.push(".");
        name.push(ext);
    }
    move_entry(
        source,
        source.parent().ok_or(ErrorKind::InvalidInput)?,
        &name,
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Stamp {
    id: FileId,
    kind: Kind,
    len: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    changed: (i64, i64),
}

impl Stamp {
    fn of(meta: &fs::Metadata, id: FileId) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            id,
            kind: Kind::of(meta)?,
            len: meta.len(),
            modified: meta.modified()?,
            #[cfg(unix)]
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }

    fn read(path: &Path) -> io::Result<Self> {
        Self::of(&path.symlink_metadata()?, FileId::from_path(path)?)
    }

    fn verify(self, path: &Path) -> io::Result<()> {
        if Self::read(path)? != self {
            return Err(ErrorKind::WouldBlock.into());
        }
        Ok(())
    }
}
