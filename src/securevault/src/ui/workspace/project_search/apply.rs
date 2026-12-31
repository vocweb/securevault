use super::*;
use gpui_kit::component::RopeExt;

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Open(Position),
    Next(Position),
    All,
}

impl Workspace {
    pub(super) fn step_search_result(
        &mut self,
        forward: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = &mut self.project_search;
        if tab.composing(cx) || tab.stale.is_some() {
            return;
        }
        let Some(results) = &mut tab.results else {
            return;
        };
        let rows = &results.rows;
        let current = results
            .selected
            .and_then(|(g, h)| rows.iter().position(|p| *p == (g, Some(h))));
        let start = current.unwrap_or(if forward {
            rows.len().saturating_sub(1)
        } else {
            0
        });
        for d in 1..=rows.len() {
            let index = if forward {
                start + d
            } else {
                start + rows.len() - d
            } % rows.len();
            if let (group, Some(hit)) = rows[index] {
                results.selected = Some((group, hit));
                tab.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
                w.focus(tab.results_focus.as_ref().unwrap(), cx);
                cx.notify();
                break;
            }
        }
    }

    pub(super) fn replace_project(&mut self, all: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !self.project_search.ready(cx) {
            return;
        }
        let position = self
            .project_search
            .results
            .as_ref()
            .and_then(|r| r.selected)
            .unwrap_or((0, 0));
        self.apply_search(
            if all {
                Operation::All
            } else {
                Operation::Next(position)
            },
            w,
            cx,
        );
    }

    pub(super) fn apply_search(
        &mut self,
        operation: Operation,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() || self.batch || !self.project_search.active {
            return;
        }
        self.check_project_search(w, cx);
        let tab = &mut self.project_search;
        if tab.stale.is_some() || tab.pending.is_some() || tab.composing(cx) {
            return;
        }
        let Some(results) = &mut tab.results else {
            return;
        };
        let mut pending = Vec::new();
        let Ok(files) = results.model.files() else {
            return;
        };
        for (group, file) in files.enumerate() {
            match operation {
                Operation::All => (),
                Operation::Open((target, hit)) | Operation::Next((target, hit)) => {
                    if group != target {
                        continue;
                    }
                    if hit >= file.ranges.len() {
                        return;
                    }
                    results.selected = Some((target, hit));
                }
            }
            let doc = file.document;
            if !doc.open && !self.docs.iter().any(|d| d.path.as_ref() == Some(&doc.path)) {
                pending.push((doc.clone(), results.sources.disk[&doc.id]));
            }
        }
        let job = cx.background_spawn(async move { sources::reload(pending) });
        let generation = self.generation;
        tab.pending = Some(cx.spawn_in(w, async move |this, cx| {
            let loaded = job.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.project_search.pending = None;
                cx.notify();
                if s.generation != generation
                    || s.modal_open()
                    || s.batch
                    || !s.project_search.active
                {
                    return;
                }
                s.check_project_search(w, cx);
                if s.project_search.stale.is_some() || s.project_search.composing(cx) {
                    return;
                }
                if let Err(error) =
                    loaded.and_then(|loaded| s.commit_search(operation, loaded, w, cx))
                {
                    match error {
                        SearchError::Stale => s.project_search.stale = Some("p05_se_stale_files"),
                        error => s.project_search.error = Some(error),
                    }
                }
            });
        }));
        cx.notify();
    }

    fn commit_search(
        &mut self,
        operation: Operation,
        loaded: Vec<(u64, PathBuf, Loaded)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), SearchError> {
        let tab = &self.project_search;
        let owner = tab.pane.ok_or(SearchError::Stale)?;
        let results = tab.results.as_ref().ok_or(SearchError::Stale)?;
        let mut current = results.model.request().ok_or(SearchError::Stale)?.clone();
        if results.stale(self, cx).is_some()
            || current.query != *tab.query()
            || current.scope != tab.scope
            || current.query.text != *tab.fields()[QUERY].read(cx).text()
            || current.scope.include != patterns(&tab.fields()[INCLUDE].read(cx).text().to_string())
            || current.scope.exclude != patterns(&tab.fields()[EXCLUDE].read(cx).text().to_string())
        {
            return Err(SearchError::Stale);
        }
        // 書き換える前に、全対象が現在のビューと同じ文書を指すことを確かめる。
        // Trước khi sửa, kiểm tra mọi đích vẫn trỏ tới đúng tài liệu của các khung hiện tại.
        let mut editors = HashMap::new();
        for source in &mut current.documents {
            let existing = if source.open {
                self.docs.get(source.id as usize)
            } else {
                self.docs
                    .iter()
                    .find(|doc| doc.path.as_ref() == Some(&source.path))
            };
            if let Some(doc) = existing {
                let editor = doc.editor.read(cx);
                if editor.generation() != source.revision
                    || editor.snapshot() != source.text
                    || editor
                        .views()
                        .any(|(_, view)| view.read(cx).text() != &source.text)
                {
                    return Err(SearchError::Stale);
                }
                source.revision = editor.generation();
                source.text = editor.snapshot();
                editors.insert(source.id, doc.editor.clone());
            }
        }
        for (index, (_, path, file)) in loaded.iter().enumerate() {
            if self.document_index(path, file.id).is_some()
                || loaded[..index]
                    .iter()
                    .any(|(_, other, f)| f.id.matches(Some(other), path, file.id))
                || cx
                    .global::<open::Windows>()
                    .0
                    .iter()
                    .any(|(handle, workspace)| {
                        *handle != w.window_handle()
                            && workspace.upgrade().is_some_and(|ws| {
                                ws.read(cx).document_index(path, file.id).is_some()
                            })
                    })
            {
                return Err(SearchError::Stale);
            }
        }
        let target = if matches!(operation, Operation::Open(_)) {
            self.track_navigation(cx);
            self.navigation.record_jump();
            self.panes
                .keys()
                .copied()
                .find(|&id| id != owner)
                .unwrap_or(owner)
        } else {
            owner
        };
        let original = self.panes[&owner].selected;
        self.focused = target;
        for (id, path, loaded) in loaded {
            self.add(Some(path), loaded, false, w, cx);
            editors.insert(id, self.docs.last().unwrap().editor.clone());
        }
        self.generation += 1;
        if let Operation::Open((group, hit)) = operation {
            let results = self.project_search.results.as_mut().unwrap();
            let file = results.model.file_at(group).ok_or(SearchError::Stale)?;
            let range = file.ranges.get(hit).ok_or(SearchError::Stale)?.clone();
            let editor = editors.get(&file.document.id).ok_or(SearchError::Stale)?;
            let index = self
                .docs
                .iter()
                .position(|d| d.editor == *editor)
                .ok_or(SearchError::Stale)?;
            results.sources.open = self
                .docs
                .iter()
                .map(|doc| OpenFile::capture(doc, cx))
                .collect();
            self.activate(index, target, false, w, cx);
            let state = editor.read(cx).pane(self.current().view).clone();
            state.update(cx, |field, cx| {
                field.set_selected_range(range.clone(), cx);
                if !field.fold_candidates().is_empty() {
                    field.unfold_at(field.text().offset_to_position(range.start), cx);
                    field.unfold_at(field.text().offset_to_position(range.end), cx);
                }
                field.focus(w, cx);
            });
            return Ok(());
        }
        self.panes.get_mut(&owner).unwrap().select(original);
        let tab = &mut self.project_search;
        tab.active = true;
        w.focus(&tab.fields()[REPLACE].focus_handle(cx), cx);
        let results = tab.results.as_mut().unwrap();
        let model = &mut results.model;
        let (count, files, next) = if let Operation::Next(position) = operation {
            let file = model.file_at(position.0).ok_or(SearchError::Stale)?;
            let range = &file.ranges[position.1];
            let inserted = model.replacement_at(position, &tab.replacement)?.len();
            let offset = if range.is_empty() {
                if range.start == file.document.text.len() {
                    usize::MAX
                } else {
                    file.document.text.ceil_char_boundary(range.start + 1) + inserted
                }
            } else {
                range.start + inserted
            };
            let resume = Resume {
                group: position.0,
                path: file.document.path.clone(),
                offset,
            };
            let count =
                model.replace_next(&current, position, &tab.replacement, &editors, w, cx)?;
            (count, 1, Some(resume))
        } else {
            let count = model.replace_all(&current, &tab.replacement, &editors, w, cx)?;
            (count, current.documents.len(), None)
        };
        tab.notice = Some((count, files));
        self.run_project_search(next, cx);
        Ok(())
    }
}
