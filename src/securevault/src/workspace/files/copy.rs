use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transfer {
    Copy,
    Cut,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Collision {
    #[default]
    Cancel,
    Replace,
}

#[cfg(windows)]
pub(super) type Identity = (u64, u64);
#[cfg(not(windows))]
pub(super) type Identity = FileId;

#[cfg(windows)]
pub(super) use crate::editor::handle_id;

#[cfg(windows)]
pub(super) fn clipboard_id(path: &Path) -> io::Result<Identity> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x02000000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
    let handle = fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    handle_id(&handle)
}

#[cfg(not(windows))]
pub(super) fn handle_id(handle: &fs::File) -> io::Result<Identity> {
    Ok(FileId::from_metadata(&handle.metadata()?))
}

#[cfg(not(windows))]
pub(super) fn clipboard_id(path: &Path) -> io::Result<Identity> {
    Ok(FileId::from_metadata(&path.symlink_metadata()?))
}

pub struct Clipboard {
    mode: Transfer,
    entries: Vec<(PathBuf, Identity)>,
}

impl Clipboard {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn new(mode: Transfer, paths: &[PathBuf]) -> io::Result<Self> {
        let mut entries = Vec::new();
        for path in selection(paths)? {
            let id = clipboard_id(&path)?;
            entries.push((path, id));
        }
        Ok(Self { mode, entries })
    }

    pub fn paste(&mut self, directory: &Path) -> Vec<Outcome> {
        let mut results = Vec::new();
        self.entries.retain(|(source, id)| {
            let attempt = (|| -> io::Result<Option<PathMove>> {
                let before = Stamp::read(source)?;
                #[cfg(windows)]
                let current = clipboard_id(source)?;
                #[cfg(not(windows))]
                let current = before.id;
                if current != *id {
                    return Err(ErrorKind::NotFound.into());
                }
                let path = paste_path(source, directory, before.kind)?;
                if self.mode == Transfer::Cut {
                    return move_entry(source, directory, entry_name(&path)?).map(Some);
                }
                Copier {
                    open: &[],
                    prompt: None,
                    results: &mut results,
                }
                .copy(source, path);
                Ok(None)
            })();
            let (destination, result, retain) = match attempt {
                Ok(None) => return true,
                Ok(Some(moved)) => (Some(moved.to.clone()), Ok(Change::Moved(moved)), false),
                Err(error) => {
                    let retain = error.kind() != ErrorKind::NotFound
                        || clipboard_id(source).is_ok_and(|current| current == *id);
                    (None, Err(error.into()), retain)
                }
            };
            results.push(Outcome {
                source: source.clone(),
                destination,
                result,
            });
            retain
        });
        results
    }
}

fn paste_path(source: &Path, directory: &Path, kind: Kind) -> io::Result<PathBuf> {
    let mut path = directory.join(entry_name(source)?);
    let extension = (kind == Kind::File).then(|| source.extension()).flatten();
    let stem = if extension.is_some() {
        source.file_stem()
    } else {
        source.file_name()
    };
    for n in 0u64.. {
        match path.symlink_metadata() {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(path),
            Err(error) => return Err(error),
            Ok(_) => (),
        }
        let mut name = OsString::from(stem.ok_or(ErrorKind::InvalidInput)?);
        name.push(" copy");
        if n > 0 {
            name.push(format!(" {n}"));
        }
        if let Some(ext) = extension {
            name.push(".");
            name.push(ext);
        }
        path.set_file_name(name);
    }
    Err(ErrorKind::AlreadyExists.into())
}

pub fn import(
    sources: &[PathBuf],
    drop_target: &Path,
    open: OpenFiles<'_>,
    mut prompt: impl FnMut(&Path, &Path) -> Collision,
) -> Vec<Outcome> {
    let parent = Stamp::read(drop_target).and_then(|stamp| match stamp.kind {
        Kind::File => drop_target
            .parent()
            .ok_or_else(|| ErrorKind::InvalidInput.into()),
        Kind::Folder => Ok(drop_target),
    });
    let protected: std::collections::BTreeSet<_> = sources
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .collect();
    let parent = parent.and_then(|directory| {
        if directory
            .canonicalize()?
            .ancestors()
            .any(|p| protected.contains(p))
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        Ok(directory)
    });
    let mut results = Vec::new();
    let mut copier = Copier {
        open,
        prompt: Some(&mut prompt),
        results: &mut results,
    };
    for source in sources {
        let destination = match &parent {
            Ok(directory) => entry_name(source).and_then(|name| {
                let target = directory.join(name);
                if let Ok(real) = target.canonicalize()
                    && protected
                        .range::<PathBuf, _>(&real..)
                        .next()
                        .is_some_and(|p| p.starts_with(&real))
                {
                    return Err(ErrorKind::InvalidInput.into());
                }
                Ok(target)
            }),
            Err(error) => Err(error.kind().into()),
        };
        match destination {
            Ok(target) => {
                copier.copy(source, target);
            }
            Err(error) => copier.results.push(Outcome {
                source: source.clone(),
                destination: None,
                result: Err(error.into()),
            }),
        }
    }
    results
}

type Prompt<'a> = &'a mut dyn FnMut(&Path, &Path) -> Collision;

struct Copier<'a> {
    open: OpenFiles<'a>,
    prompt: Option<Prompt<'a>>,
    results: &'a mut Vec<Outcome>,
}

impl Copier<'_> {
    fn copy(&mut self, source: &Path, target: PathBuf) -> bool {
        let result = self.try_copy(source, &target);
        let complete = result.is_ok();
        self.results.push(Outcome {
            source: source.to_owned(),
            destination: Some(target),
            result,
        });
        complete
    }

    fn try_copy(&mut self, source: &Path, target: &Path) -> Result<Change, Failure> {
        let before = Stamp::read(source)?;
        let parent = target
            .parent()
            .ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
        let directory = parent.canonicalize()?;
        let original = source.canonicalize()?;
        if directory.starts_with(&original) {
            return Err(Failure::Io(ErrorKind::InvalidInput));
        }
        let existing = match Stamp::read(target) {
            Ok(stamp) => {
                if original.starts_with(target.canonicalize()?)
                    || (before.id != FileId::default() && stamp.id == before.id)
                {
                    return Err(Failure::Io(ErrorKind::InvalidInput));
                }
                let prompt = self
                    .prompt
                    .as_mut()
                    .ok_or(Failure::Io(ErrorKind::AlreadyExists))?;
                if prompt(source, target) == Collision::Cancel {
                    return Ok(Change::Skipped);
                }
                if stamp.kind != before.kind {
                    return Err(Failure::Io(ErrorKind::AlreadyExists));
                }
                if parent.canonicalize()? != directory {
                    return Err(Failure::Io(ErrorKind::WouldBlock));
                }
                before.verify(source)?;
                stamp.verify(target)?;
                Some(stamp)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        match before.kind {
            Kind::File => {
                publish::copy_file(source, before, target, existing, self.open)?;
                reconcile(self.open, target)?;
            }
            Kind::Folder => {
                let children = fs::read_dir(source)?;
                if existing.is_none() {
                    fs::create_dir(target)?;
                }
                let mut complete = true;
                for entry in children {
                    let entry = entry?;
                    let name = entry.file_name();
                    check_name(&name)?;
                    complete &= self.copy(&entry.path(), target.join(name));
                }
                if !complete {
                    return Err(Failure::Incomplete);
                }
                if existing.is_some() {
                    return Ok(Change::Merged);
                }
            }
        }
        Ok(if existing.is_some() {
            Change::Replaced
        } else {
            Change::Created
        })
    }
}
