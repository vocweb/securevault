use super::{ProjectSearch, Request};
use crate::SplitEditor;
use crate::search::SearchError;
use gpui_kit::{App, Entity, Window};
use std::collections::{HashMap, HashSet};

impl ProjectSearch {
    pub fn replace_next(
        &mut self,
        current: &Request,
        position: (usize, usize),
        replacement: &str,
        editors: &HashMap<u64, Entity<SplitEditor>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<usize, SearchError> {
        let edit = self.prepare_next(current, position, replacement)?;
        self.apply(current, vec![edit], editors, window, cx)
    }

    pub fn replace_all(
        &mut self,
        current: &Request,
        replacement: &str,
        editors: &HashMap<u64, Entity<SplitEditor>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<usize, SearchError> {
        let batch = self.prepare(current, replacement)?;
        self.apply(current, batch, editors, window, cx)
    }

    fn apply(
        &mut self,
        current: &Request,
        batch: Vec<(usize, crate::search::Edits<'_>)>,
        editors: &HashMap<u64, Entity<SplitEditor>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<usize, SearchError> {
        // 末尾の文書が変わっていても、先頭だけを変更しない。
        // Nếu tài liệu cuối đã đổi thì không được sửa riêng các tài liệu đầu.
        let mut seen = HashSet::with_capacity(batch.len());
        let mut count = 0;
        for (index, edits) in &batch {
            let doc = &current.documents[*index];
            let target = editors.get(&doc.id).ok_or(SearchError::Stale)?;
            let editor = target.read(cx);
            if !seen.insert(target.entity_id())
                || editor.generation() != doc.revision
                || editor.snapshot() != doc.text
                || editor
                    .views()
                    .any(|(_, view)| view.read(cx).text() != &doc.text)
            {
                return Err(SearchError::Stale);
            }
            count += edits.len();
        }
        if count != 0 {
            self.invalidate();
            for (index, edits) in batch {
                let editor = &editors[&current.documents[index].id];
                editor.update(cx, |editor, cx| editor.replace_ranges(edits, window, cx));
            }
        }
        Ok(count)
    }
}
