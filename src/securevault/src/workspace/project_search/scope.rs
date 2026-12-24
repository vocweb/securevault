use super::Document;
use crate::search::SearchError;
use globset::{Candidate, GlobBuilder, GlobSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Scope {
    pub roots: Vec<PathBuf>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub open_only: bool,
    pub include_ignored: bool,
}

fn compile(patterns: &[String]) -> Result<GlobSet, SearchError> {
    let mut set = GlobSet::builder();
    for pattern in patterns.iter().filter(|pattern| !pattern.is_empty()) {
        let expanded;
        let pattern = if !pattern.contains('/') {
            expanded = format!("**/{pattern}");
            &expanded
        } else if pattern.ends_with('/') {
            expanded = format!("{pattern}**");
            &expanded
        } else {
            pattern
        };
        let glob = GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .map_err(SearchError::Glob)?;
        set.add(glob);
    }
    set.build().map_err(SearchError::Glob)
}

impl Scope {
    pub fn filter(&self) -> Result<impl Fn(&Document) -> bool + '_, SearchError> {
        let include = compile(&self.include)?;
        let exclude = compile(&self.exclude)?;
        let accepts = move |path: &Path| {
            let candidate = Candidate::new(path);
            (include.is_empty() || include.is_match_candidate(&candidate))
                && !exclude.is_match_candidate(&candidate)
        };
        Ok(move |document: &Document| {
            if document
                .path
                .components()
                .any(|part| part == std::path::Component::ParentDir)
            {
                return false;
            }
            if (self.open_only && !document.open) || (document.ignored && !self.include_ignored) {
                return false;
            }
            if self.roots.is_empty() {
                return accepts(&document.path);
            }
            self.roots
                .iter()
                .any(|root| document.path.strip_prefix(root).is_ok_and(&accepts))
        })
    }
}
