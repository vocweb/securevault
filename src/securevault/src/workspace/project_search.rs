mod engine;
mod replace;
mod scope;

use engine::Group;

use crate::search::{Query, SearchError};
use gpui_kit::component::RopeExt;
use gpui_kit::component::input::Rope;
use std::borrow::Cow;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

pub use scope::Scope;

#[derive(Clone, PartialEq, Eq)]
pub struct Document {
    pub id: u64,
    pub path: PathBuf,
    pub open: bool,
    pub ignored: bool,
    pub revision: u64,
    pub text: Rope,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub query: Query,
    pub scope: Scope,
    pub documents: Vec<Document>,
}

struct Run {
    request: Request,
    completed: AtomicUsize,
}

#[must_use]
pub struct Job(Arc<Run>);

#[must_use]
pub struct Outcome(Arc<Run>, Result<Vec<Group>, SearchError>);

pub struct FileMatches<'a> {
    pub document: &'a Document,
    pub ranges: &'a [Range<usize>],
}

pub struct Hit<'a> {
    pub range: Range<usize>,
    pub line: usize,
    pub context: Cow<'a, str>,
}

impl FileMatches<'_> {
    pub fn hit(&self, index: usize) -> Option<Hit<'_>> {
        let range = self.ranges.get(index)?.clone();
        let text = &self.document.text;
        let row = text.offset_to_point(range.start).row;
        let start = text.line_start_offset(row);
        let mut end = text.line_end_offset(row);
        if end > start && text.byte(end - 1) == b'\r' {
            end -= 1;
        }
        Some(Hit {
            range,
            line: row + 1,
            context: text.slice(start..end).into(),
        })
    }
}

pub struct ProjectSearch {
    run: Option<Arc<Run>>,
    groups: Result<Vec<Group>, SearchError>,
}

impl Default for ProjectSearch {
    fn default() -> Self {
        Self {
            run: None,
            groups: Err(SearchError::Stale),
        }
    }
}

impl ProjectSearch {
    pub fn begin(&mut self, request: Request) -> Job {
        let run = Arc::new(Run {
            request,
            completed: AtomicUsize::new(0),
        });
        self.run = Some(run.clone());
        self.groups = Err(SearchError::Pending);
        Job(run)
    }

    pub fn invalidate(&mut self) {
        *self = Self::default();
    }

    pub fn progress(&self) -> (usize, usize) {
        self.run.as_ref().map_or((0, 0), |run| {
            (
                run.completed.load(Ordering::Relaxed),
                run.request.documents.len(),
            )
        })
    }

    pub fn finish(&mut self, outcome: Outcome, current: &Request) -> Result<usize, SearchError> {
        let Outcome(run, groups) = outcome;
        if self
            .run
            .as_ref()
            .is_none_or(|active| !Arc::ptr_eq(active, &run))
        {
            return Err(SearchError::Stale);
        }
        if run.request != *current {
            self.invalidate();
            return Err(SearchError::Stale);
        }
        self.groups = groups;
        Ok(self.files()?.map(|file| file.ranges.len()).sum())
    }

    pub fn files(&self) -> Result<impl Iterator<Item = FileMatches<'_>>, SearchError> {
        let groups = self.groups.as_ref().map_err(Clone::clone)?;
        let run = self.run.as_ref().ok_or(SearchError::Stale)?;
        Ok(groups.iter().map(|group| FileMatches {
            document: &run.request.documents[group.index],
            ranges: &group.matches.ranges,
        }))
    }
}

#[cfg(test)]
mod tests;
