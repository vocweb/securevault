use super::{Action, Context, Keymap};
use crate::editor::OpenMode;
use std::ops::Range;
use std::path::{Component, Path};

pub struct Picker<T, F> {
    rows: Vec<T>,
    selection: usize,
    origin: F,
}

impl<T, F> Picker<T, F> {
    fn new(rows: Vec<T>, origin: F) -> Self {
        Self {
            rows,
            selection: 0,
            origin,
        }
    }

    pub fn rows(&self) -> &[T] {
        &self.rows
    }

    pub fn selected(&self) -> Option<&T> {
        self.rows.get(self.selection)
    }

    pub fn move_by(&mut self, distance: isize) {
        self.selection = self
            .selection
            .saturating_add_signed(distance)
            .min(self.rows.len().saturating_sub(1));
    }

    pub fn confirm(mut self) -> Option<(F, T)> {
        if self.rows.is_empty() {
            return None;
        }
        Some((self.origin, self.rows.swap_remove(self.selection)))
    }

    pub fn cancel(self) -> F {
        self.origin
    }
}

#[derive(Default, PartialEq, Eq, PartialOrd, Ord)]
struct Score {
    gaps: usize,
    start: usize,
    length: usize,
}

fn fuzzy(needle: &str, value: &str, mut hit: impl FnMut(Range<usize>)) -> Option<Score> {
    let mut query = needle.chars();
    let Some(mut wanted) = query.next() else {
        return Some(Score::default());
    };
    let mut score = Score {
        length: value.len(),
        ..Score::default()
    };
    let mut last = None;
    for (byte, ch) in value.char_indices() {
        #[cfg(windows)]
        let ch = if ch == '\\' { '/' } else { ch };
        for lower in ch.to_lowercase() {
            if lower != wanted {
                continue;
            }
            if let Some(end) = last {
                score.gaps += byte.saturating_sub(end);
            } else {
                score.start = byte;
            }
            let end = byte + ch.len_utf8();
            if last != Some(end) {
                hit(byte..end);
            }
            last = Some(end);
            let Some(next) = query.next() else {
                return Some(score);
            };
            wanted = next;
        }
    }
    None
}

pub struct FileRow<'a> {
    pub path: &'a Path,
    pub mode: OpenMode,
    pub name_matches: Vec<Range<usize>>,
}

pub fn quick_open<'a, F>(
    roots: &[&Path],
    files: impl IntoIterator<Item = &'a Path>,
    query: &str,
    origin: F,
) -> Picker<FileRow<'a>, F> {
    let needle = query.trim().to_lowercase();
    #[cfg(windows)]
    let needle = needle.replace('\\', "/");
    let mut hits = Vec::new();
    let mut ranges = Vec::new();
    for path in files {
        if !roots
            .iter()
            .any(|root| path != *root && path.starts_with(root))
            || path.components().any(|c| c == Component::ParentDir)
        {
            continue;
        }
        let Some(name) = path.file_name() else {
            continue;
        };
        let name = name.to_string_lossy();
        ranges.clear();
        let score = if let Some(score) = fuzzy(&needle, &name, |r| ranges.push(r)) {
            (false, score)
        } else {
            ranges.clear();
            let full = path.to_string_lossy();
            let prefix = full.len() - name.len();
            let Some(score) = fuzzy(&needle, &full, |r| {
                if r.start >= prefix {
                    ranges.push(r.start - prefix..r.end - prefix);
                }
            }) else {
                continue;
            };
            (true, score)
        };
        let row = FileRow {
            path,
            mode: OpenMode::Regular,
            name_matches: std::mem::take(&mut ranges),
        };
        hits.push((score, row));
    }
    hits.sort_unstable_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.path.cmp(y.path)));
    hits.dedup_by(|a, b| a.1.path == b.1.path);
    Picker::new(hits.into_iter().map(|(_, row)| row).collect(), origin)
}

pub struct CommandRow<'a> {
    pub action: Action,
    pub label: &'a str,
}

impl Keymap {
    pub fn palette<'a, F>(
        &self,
        context: Context<'_>,
        query: &str,
        label: impl Fn(Action) -> &'a str,
        origin: F,
    ) -> Picker<CommandRow<'a>, F> {
        let needle = query.trim().to_lowercase();
        let mut hits = Vec::new();
        for &action in Action::ALL {
            if !context.allows(action) {
                continue;
            }
            let rank = self.rank(action);
            if needle.is_empty() && rank.is_none() {
                continue;
            }
            let label = label(action);
            if let Some(score) = fuzzy(&needle, label, |_| {}) {
                hits.push((
                    (score, rank.unwrap_or(usize::MAX), label),
                    CommandRow { action, label },
                ));
            }
        }
        hits.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
        Picker::new(hits.into_iter().map(|(_, row)| row).collect(), origin)
    }
}
