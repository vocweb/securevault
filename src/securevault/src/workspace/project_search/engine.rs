use super::{Document, FileMatches, Job, Outcome, ProjectSearch, Request, Run, Scope};
use crate::search::{Edits, Matcher, Matches, Query, Replacer, SearchError};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

pub(super) struct Group {
    pub index: usize,
    pub matches: Matches,
}

impl Job {
    pub fn run(self) -> Outcome {
        let result = self.scan();
        Outcome(self.0, result)
    }

    fn scan(&self) -> Result<Vec<Group>, SearchError> {
        let request = &self.0.request;
        let mut groups = Vec::new();
        scan(
            &request.query,
            &request.scope,
            request.documents.iter(),
            || Arc::strong_count(&self.0) == 1,
            |index, _, matches| groups.push(Group { index, matches }),
            |completed| self.0.completed.store(completed, Ordering::Relaxed),
        )?;
        Ok(groups)
    }
}

fn scan<D: std::borrow::Borrow<Document>>(
    query: &Query,
    scope: &Scope,
    documents: impl IntoIterator<Item = D>,
    canceled: impl Fn() -> bool,
    mut keep: impl FnMut(usize, D, Matches),
    mut progress: impl FnMut(usize),
) -> Result<(), SearchError> {
    if canceled() || query.in_selection {
        return Err(SearchError::Stale);
    }
    if query.text.is_empty() {
        return Ok(());
    }
    let mut matcher = Matcher::new(query)?;
    let accepts = scope.filter()?;
    let mut seen = HashSet::new();
    for (index, source) in documents.into_iter().enumerate() {
        if canceled() {
            return Err(SearchError::Stale);
        }
        let doc = source.borrow();
        if accepts(doc) && seen.insert(doc.id) {
            let matches = matcher.scan(&doc.text, std::iter::once(0..doc.text.len()), &canceled)?;
            if !matches.ranges.is_empty() {
                keep(index, source, matches);
            }
        }
        progress(index + 1);
    }
    Ok(())
}

impl ProjectSearch {
    // ディスクから一件ずつ読み、該当する文書のスナップショットだけを残す。
    // Đọc từng tệp từ đĩa, chỉ giữ bản chụp của tài liệu có kết quả.
    pub fn scan_sources(
        query: Query,
        scope: Scope,
        sources: impl IntoIterator<Item = Document>,
        canceled: impl Fn() -> bool,
    ) -> Result<Self, SearchError> {
        let mut documents = Vec::new();
        let mut groups = Vec::new();
        scan(
            &query,
            &scope,
            sources,
            canceled,
            |_, document, matches| {
                groups.push(Group {
                    index: documents.len(),
                    matches,
                });
                documents.push(document);
            },
            |_| {},
        )?;
        let completed = documents.len().into();
        let request = Request {
            query,
            scope,
            documents,
        };
        Ok(Self {
            run: Some(Arc::new(Run { request, completed })),
            groups: Ok(groups),
        })
    }

    pub fn request(&self) -> Option<&Request> {
        self.run.as_ref().map(|run| &run.request)
    }

    pub fn file_at(&self, index: usize) -> Option<FileMatches<'_>> {
        let group = self.groups.as_ref().ok()?.get(index)?;
        Some(FileMatches {
            document: &self.request()?.documents[group.index],
            ranges: &group.matches.ranges,
        })
    }

    pub fn replacement_at<'a>(
        &self,
        (file, hit): (usize, usize),
        replacement: &'a str,
    ) -> Result<std::borrow::Cow<'a, str>, SearchError> {
        let request = &self.run.as_ref().ok_or(SearchError::Stale)?.request;
        let group = self
            .groups
            .as_ref()
            .map_err(Clone::clone)?
            .get(file)
            .ok_or(SearchError::Stale)?;
        if hit >= group.matches.ranges.len() {
            return Err(SearchError::Stale);
        }
        let mut replacer = Replacer::new(&request.query, &group.matches, replacement)?;
        let text = &request.documents[group.index].text;
        let mut edits = replacer.edits(&group.matches, text, hit..hit + 1)?;
        Ok(edits.remove(0).1)
    }

    pub(super) fn prepare_next<'a>(
        &self,
        current: &Request,
        position: (usize, usize),
        replacement: &'a str,
    ) -> Result<(usize, Edits<'a>), SearchError> {
        let groups = self.groups.as_ref().map_err(Clone::clone)?;
        if self.run.as_ref().is_none_or(|run| run.request != *current) {
            return Err(SearchError::Stale);
        }
        let replacement = self.replacement_at(position, replacement)?;
        let group = &groups[position.0];
        let range = group.matches.ranges[position.1].clone();
        Ok((group.index, vec![(range, replacement)]))
    }

    pub(super) fn prepare<'a>(
        &self,
        current: &Request,
        replacement: &'a str,
    ) -> Result<Vec<(usize, Edits<'a>)>, SearchError> {
        let groups = self.groups.as_ref().map_err(Clone::clone)?;
        if self.run.as_ref().is_none_or(|run| run.request != *current) {
            return Err(SearchError::Stale);
        }
        let Some(first) = groups.first() else {
            return Ok(Vec::new());
        };
        let mut replacer = Replacer::new(&current.query, &first.matches, replacement)?;
        let mut batch = Vec::with_capacity(groups.len());
        for group in groups {
            let text = &current.documents[group.index].text;
            let hits = &group.matches;
            let edits = replacer.edits(hits, text, 0..hits.ranges.len())?;
            batch.push((group.index, edits));
        }
        Ok(batch)
    }
}
