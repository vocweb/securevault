mod codec;
mod disk;

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub(crate) use codec::Encoding;
pub(crate) use disk::{Check, Disk, Error, Stage, Target};

pub(crate) enum Request<'a> {
    Save,
    Auto,
    As(&'a Path),
    Confirmed(Target),
    Cancel,
}

struct Document {
    target: Option<Target>,
    disk: Disk,
    text: Arc<str>,
    encoding: Encoding,
    revision: u64,
    saved: u64,
    draft: Option<(u64, PathBuf)>,
}

impl Document {
    fn load(target: Target, selected: Option<Encoding>) -> Result<Self, Error> {
        let bytes = target
            .bytes
            .as_ref()
            .ok_or(Error::Io(ErrorKind::NotFound))?;
        let encoding = selected.unwrap_or_else(|| Encoding::detect(bytes));
        let text = encoding.decode(bytes)?;
        Ok(Self {
            target: Some(target),
            disk: Disk::Current,
            text: text.into(),
            encoding,
            revision: 0,
            saved: 0,
            draft: None,
        })
    }

    fn dirty(&self) -> bool {
        self.revision != self.saved || self.disk != Disk::Current
    }
}

#[derive(Clone)]
pub(crate) struct Pane(Arc<Mutex<Document>>);

impl Pane {
    pub(crate) fn edit(&self, text: &str) {
        let mut doc = self.0.lock().unwrap();
        doc.text = Arc::from(text);
        doc.revision += 1;
    }

    pub(crate) fn text(&self) -> Arc<str> {
        self.0.lock().unwrap().text.clone()
    }

    pub(crate) fn dirty(&self) -> bool {
        self.0.lock().unwrap().dirty()
    }

    pub(crate) fn disk(&self) -> Disk {
        self.0.lock().unwrap().disk
    }

    pub(crate) fn encoding(&self) -> Encoding {
        self.0.lock().unwrap().encoding
    }

    pub(crate) fn path(&self) -> Option<PathBuf> {
        self.0
            .lock()
            .unwrap()
            .target
            .as_ref()
            .map(|t| t.path.clone())
    }

    pub(crate) fn snapshot(&self, path: &Path) -> io::Result<()> {
        let mut doc = self.0.lock().unwrap();
        fs::write(path, doc.text.as_bytes())?;
        doc.draft = Some((doc.revision, path.to_owned()));
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Workspace {
    documents: Vec<Pane>,
}

impl Workspace {
    fn attach(&mut self, doc: Document) -> Pane {
        let pane = Pane(Arc::new(Mutex::new(doc)));
        self.documents.push(pane.clone());
        pane
    }

    fn owner(&self, target: &Target) -> Option<&Pane> {
        self.documents.iter().find(|pane| {
            let doc = pane.0.lock().unwrap();
            doc.target
                .as_ref()
                .is_some_and(|open| open.real == target.real)
        })
    }

    pub(crate) fn new_text(&mut self) -> Pane {
        self.attach(Document {
            target: None,
            disk: Disk::Current,
            text: Arc::from(""),
            encoding: Encoding::Utf8,
            revision: 0,
            saved: 0,
            draft: None,
        })
    }

    pub(crate) fn open(&mut self, path: &Path) -> Result<Pane, Error> {
        self.open_with(path, None)
    }

    pub(crate) fn open_latin1(&mut self, path: &Path) -> Result<Pane, Error> {
        self.open_with(path, Some(Encoding::Latin1))
    }

    fn open_with(&mut self, path: &Path, encoding: Option<Encoding>) -> Result<Pane, Error> {
        let target = Target::read(path)?;
        if let Some(owner) = self.owner(&target) {
            return Ok(owner.clone());
        }
        Ok(self.attach(Document::load(target, encoding)?))
    }

    pub(crate) fn save(&mut self, pane: &Pane, request: Request<'_>) -> Result<(), Error> {
        self.save_with(pane, request, |_| Ok(()))
    }

    pub(crate) fn save_with(
        &mut self,
        pane: &Pane,
        request: Request<'_>,
        checkpoint: impl FnMut(Stage) -> io::Result<()>,
    ) -> Result<(), Error> {
        let target = match request {
            Request::Cancel => return Err(Error::Cancelled),
            Request::Save | Request::Auto => {
                let doc = pane.0.lock().unwrap();
                if doc.disk != Disk::Current {
                    return Err(Error::Blocked(doc.disk));
                }
                doc.target.clone().ok_or(Error::ChooseTarget)?
            }
            Request::As(path) => {
                let target = Target::read(path)?;
                if target.bytes.is_some() {
                    return Err(Error::ConfirmOverwrite);
                }
                target
            }
            Request::Confirmed(target) => target,
        };
        if self
            .owner(&target)
            .is_some_and(|other| !Arc::ptr_eq(&other.0, &pane.0))
        {
            return Err(Error::Occupied);
        }
        let (revision, text, encoding, in_place) = {
            let doc = pane.0.lock().unwrap();
            let in_place = doc
                .target
                .as_ref()
                .is_some_and(|old| old.path == target.path);
            (doc.revision, doc.text.clone(), doc.encoding, in_place)
        };
        let result = target.publish(encoding.encode(&text)?, checkpoint);
        let mut doc = pane.0.lock().unwrap();
        match result {
            Ok(target) => {
                doc.target = Some(target);
                doc.disk = Disk::Current;
                doc.saved = revision;
                if let Some((draft_revision, path)) = &doc.draft
                    && *draft_revision <= revision
                {
                    fs::remove_file(path)?;
                    doc.draft = None;
                }
                Ok(())
            }
            Err(error) => {
                if in_place {
                    match error {
                        Error::Blocked(state) => doc.disk = state,
                        Error::AfterReplace(_, _) => doc.disk = Disk::Uncertain,
                        _ => (),
                    }
                }
                Err(error)
            }
        }
    }

    pub(crate) fn on_event(&mut self, pane: &Pane, event: &notify::Event) -> Result<(), Error> {
        let mut doc = pane.0.lock().unwrap();
        let Some(old) = &doc.target else {
            return Ok(());
        };
        if !event.paths.iter().any(|p| p == &old.path || p == &old.real) {
            return Ok(());
        }
        let current = Target::read(&old.path)?;
        if current == *old || doc.disk == Disk::Uncertain {
            return Ok(());
        }
        if current.bytes.is_none() {
            doc.disk = Disk::Deleted;
        } else if doc.dirty() {
            doc.disk = Disk::Conflict;
        } else {
            let selected = (doc.encoding == Encoding::Latin1).then_some(doc.encoding);
            *doc = Document::load(current, selected)?;
        }
        Ok(())
    }

    pub(crate) fn reload(&mut self, pane: &Pane, confirmed: bool) -> Result<(), Error> {
        let mut doc = pane.0.lock().unwrap();
        if doc.dirty() && !confirmed {
            return Err(Error::Cancelled);
        }
        let path = &doc.target.as_ref().ok_or(Error::ChooseTarget)?.path;
        let selected = (doc.encoding == Encoding::Latin1).then_some(doc.encoding);
        *doc = Document::load(Target::read(path)?, selected)?;
        Ok(())
    }

    pub(crate) fn reopen(&mut self, pane: &Pane, encoding: Encoding) -> Result<(), Error> {
        let mut doc = pane.0.lock().unwrap();
        if doc.dirty() {
            return Err(Error::Dirty);
        }
        let path = &doc.target.as_ref().ok_or(Error::ChooseTarget)?.path;
        *doc = Document::load(Target::read(path)?, Some(encoding))?;
        Ok(())
    }
}
