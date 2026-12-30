use super::*;

#[cfg(test)]
mod tests {
    use super::Layout::*;

    #[test]
    fn switching_axis_rotates_but_repeating_it_merges() {
        assert_eq!(Single.toggled(Right).toggled(Down), Down);
        assert_eq!(Down.toggled(Right), Right);
        assert_eq!(Right.toggled(Right), Single);
        assert_eq!(Down.toggled(Down), Single);
        let preview = Preview(1_u64.into());
        assert_eq!(Right.toggled(preview), preview);
        assert_eq!(preview.toggled(Right), Right);
        assert_eq!(preview.toggled(Preview(2_u64.into())), Single);
    }
}

impl Layout {
    fn toggled(self, requested: Self) -> Self {
        if self == requested || matches!((self, requested), (Self::Preview(_), Self::Preview(_))) {
            Self::Single
        } else {
            requested
        }
    }

    fn split(self) -> bool {
        matches!(self, Self::Right | Self::Down)
    }
}

pub(super) struct Tab {
    pub doc: usize,
    pub view: usize,
    pub preview: bool,
    pub find: Option<Entity<find::FindBar>>,
}

pub(super) struct Pane {
    pub focus: FocusHandle,
    _subscription: Subscription,
    pub tabs: Vec<Tab>,
    pub selected: usize,
    pub scroll: ScrollHandle,
}

impl Pane {
    pub(super) fn new(id: usize, w: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let focus = cx.focus_handle();
        let subscription = cx.on_focus_in(&focus, w, move |s, _, cx| {
            if s.focused != id && s.panes.contains_key(&id) {
                s.focused = id;
                cx.notify();
            }
        });
        Self {
            focus,
            _subscription: subscription,
            tabs: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
        }
    }
    pub(super) fn tab(&self) -> &Tab {
        &self.tabs[self.selected]
    }
    pub(super) fn select(&mut self, index: usize) {
        self.selected = index;
        self.scroll.scroll_to_item(index);
    }
    fn take(&mut self, index: usize) -> Tab {
        let tab = self.tabs.remove(index);
        self.selected = (self.selected - usize::from(index < self.selected))
            .min(self.tabs.len().saturating_sub(1));
        tab
    }
}

#[derive(Clone)]
pub(super) struct DragTab(pub usize, pub EntityId);

impl Workspace {
    pub(super) fn current(&self) -> &Tab {
        self.panes[&self.focused].tab()
    }

    pub(super) fn focus_tab(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            // セッション復元の後続タブが、開いている確認からフォーカスを奪わないようにする。
            // Không để tab khôi phục sau giành focus khỏi hộp xác nhận đang mở.
            self.deferred_focus = Some(self.docs[self.current().doc].editor.entity_id());
            return;
        }
        self.hide_project_search(self.focused);
        let tab = self.current();
        let doc = &self.docs[tab.doc];
        let state = doc.editor.read(cx).pane(tab.view).clone();
        if matches!(self.layout, Layout::Preview(_)) && doc.syntax() == "markdown" {
            self.layout = Layout::Preview(doc.editor.entity_id());
        }
        let pane = self.panes.get_mut(&self.focused).unwrap();
        pane.scroll.scroll_to_item(pane.selected);
        state.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }

    pub(super) fn activate(
        &mut self,
        index: usize,
        target: usize,
        preview: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.panes.contains_key(&target) {
            return;
        }
        self.refresh_document_settings(index, w, cx);
        let preview = preview && prefs(cx).editor.preview_tabs && !self.docs[index].pinned;
        let source_pane = self.focused;
        self.focused = target;
        let pane = self.panes.get_mut(&target).unwrap();
        if let Some(i) = pane.tabs.iter().position(|t| t.doc == index) {
            pane.tabs[i].preview &= preview;
            pane.select(i);
        } else {
            let old = if preview {
                pane.tabs
                    .iter()
                    .position(|t| t.preview && !self.docs[t.doc].dirty(cx))
            } else {
                None
            };
            let doc = &self.docs[index];
            let source = self.panes[&source_pane]
                .tabs
                .iter()
                .chain(self.panes.values().flat_map(|p| &p.tabs))
                .find(|t| t.doc == index)
                .map(|t| t.view);
            let view = if let Some(source) = source {
                doc.editor.update(cx, |s, cx| s.add_view(source, w, cx))
            } else {
                0
            };
            let state = doc.editor.read(cx).pane(view).clone();
            state.update(cx, |s, cx| {
                if source.is_some() {
                    securevault::appearance::configure_editor(s, palette(cx));
                }
                doc.apply_controls(s, w, cx);
                s.set_folding(true, w, cx);
                s.set_highlighter(doc.syntax(), cx);
            });
            cx.observe(&state, |_, _, cx| cx.notify()).detach();
            let pane = self.panes.get_mut(&target).unwrap();
            let i = old.unwrap_or(pane.tabs.len());
            pane.tabs.insert(
                i,
                Tab {
                    doc: index,
                    view,
                    preview,
                    find: None,
                },
            );
            pane.select(i);
            if old.is_some() {
                self.remove_tab(target, i + 1, cx);
            }
        }
        self.focus_tab(w, cx);
        self.show_settings_warnings(w, cx);
    }

    fn remove_tab(&mut self, target: usize, i: usize, cx: &mut Context<Self>) {
        let tab = self.panes.get_mut(&target).unwrap().take(i);
        if self
            .panes
            .values()
            .any(|p| p.tabs.iter().any(|t| t.doc == tab.doc))
        {
            self.docs[tab.doc]
                .editor
                .update(cx, |s, cx| s.remove_view(tab.view, cx));
        } else {
            if self.layout == Layout::Preview(self.docs[tab.doc].editor.entity_id()) {
                self.layout = Layout::Single;
            }
            self.docs.remove(tab.doc);
            for t in self.panes.values_mut().flat_map(|p| &mut p.tabs) {
                t.doc -= usize::from(t.doc > tab.doc);
            }
        }
    }

    fn collapse_empty(&mut self, target: usize) {
        if self.panes.len() == 2 && self.panes[&target].tabs.is_empty() {
            self.panes.remove(&target);
            self.focused = *self.panes.first_key_value().unwrap().0;
            self.layout = Layout::Single;
        }
    }

    pub(super) fn close_tab(
        &mut self,
        target: usize,
        i: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = self.panes[&target].tabs[i].doc;
        let last = !self
            .panes
            .iter()
            .any(|(&id, p)| id != target && p.tabs.iter().any(|t| t.doc == index));
        if last {
            self.close_request(
                save::Closing::Tab(target, self.docs[index].editor.entity_id()),
                w,
                cx,
            );
            return;
        }
        self.finish_tab(target, i, w, cx);
    }

    pub(super) fn finish_tab(
        &mut self,
        target: usize,
        i: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.generation += 1;
        self.remove_tab(target, i, cx);
        self.collapse_empty(target);
        if self.docs.is_empty() {
            self.new_file(w, cx);
        } else {
            self.focus_tab(w, cx);
        }
    }

    pub(super) fn move_tab(
        &mut self,
        drag: &DragTab,
        target: usize,
        to: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.panes.get(&drag.0).and_then(|p| {
            p.tabs
                .iter()
                .position(|t| self.docs[t.doc].editor.entity_id() == drag.1)
        }) else {
            return;
        };
        self.generation += 1;
        let index = self.panes[&drag.0].tabs[from].doc;
        if drag.0 != target && self.panes[&target].tabs.iter().any(|t| t.doc == index) {
            self.remove_tab(drag.0, from, cx);
            self.collapse_empty(drag.0);
            self.activate(index, target, false, w, cx);
            return;
        }
        let mut tab = self.panes.get_mut(&drag.0).unwrap().take(from);
        tab.preview = false;
        let pane = self.panes.get_mut(&target).unwrap();
        let i = to.min(pane.tabs.len());
        pane.tabs.insert(i, tab);
        pane.select(i);
        self.focused = target;
        self.collapse_empty(drag.0);
        self.focus_tab(w, cx);
    }

    pub(super) fn toggle_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let doc = &self.docs[self.current().doc];
        if doc.syntax() == "markdown" || matches!(self.layout, Layout::Preview(_)) {
            self.toggle(Layout::Preview(doc.editor.entity_id()), w, cx);
        }
    }

    pub(super) fn toggle(&mut self, requested: Layout, w: &mut Window, cx: &mut Context<Self>) {
        let previous = self.layout;
        self.layout = previous.toggled(requested);
        self.generation += 1;
        if previous.split() && !self.layout.split() {
            // ペイン ID は単調増加するため、後から作った側だけを取り出す。
            // ID tăng dần nên chỉ lấy pane được tạo sau để gộp về pane đầu.
            let (second_id, second) = self.panes.pop_last().unwrap();
            let keep = (self.focused == second_id).then(|| second.tab().doc);
            let (&first, pane) = self.panes.iter_mut().next().unwrap();
            self.focused = first;
            for mut tab in second.tabs {
                let selected = keep == Some(tab.doc);
                if let Some(i) = pane.tabs.iter().position(|t| t.doc == tab.doc) {
                    let existing = &mut pane.tabs[i];
                    if selected {
                        std::mem::swap(existing, &mut tab);
                    }
                    existing.preview &= tab.preview;
                    self.docs[tab.doc]
                        .editor
                        .update(cx, |s, cx| s.remove_view(tab.view, cx));
                    if selected {
                        pane.select(i);
                    }
                } else {
                    tab.preview = false;
                    pane.tabs.push(tab);
                    if selected {
                        pane.select(pane.tabs.len() - 1);
                    }
                }
            }
        } else if !previous.split() && self.layout.split() {
            let doc = self.current().doc;
            let id = self.next_pane;
            self.next_pane += 1;
            self.panes.insert(id, Pane::new(id, w, cx));
            self.activate(doc, id, false, w, cx);
            return;
        }
        if self.layout.split() {
            cx.notify();
        } else {
            self.focus_tab(w, cx);
        }
    }

    pub(super) fn cycle_tab(&mut self, delta: isize, w: &mut Window, cx: &mut Context<Self>) {
        if self.cycle_project_search(delta, w, cx) {
            return;
        }
        let p = &self.panes[&self.focused];
        let i = (p.selected as isize + delta).rem_euclid(p.tabs.len() as isize) as usize;
        self.generation += 1;
        self.activate(p.tabs[i].doc, self.focused, true, w, cx);
    }

    pub(super) fn with_find(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut find::FindBar, &mut Window, &mut Context<find::FindBar>),
    ) {
        let pane = self.panes.get_mut(&self.focused).unwrap();
        let tab = &mut pane.tabs[pane.selected];
        let editor = self.docs[tab.doc].editor.clone();
        let bar = tab
            .find
            .get_or_insert_with(|| cx.new(|cx| find::FindBar::new(editor, tab.view, w, cx)));
        bar.update(cx, |b, cx| action(b, w, cx));
        cx.notify();
    }
}

impl Document {
    pub(super) fn apply_controls(
        &self,
        s: &mut gpui_kit::component::input::EditorState,
        w: &mut Window,
        cx: &mut Context<gpui_kit::component::input::EditorState>,
    ) {
        let settings = &self.settings;
        let tab = gpui_kit::component::input::TabSize {
            tab_size: settings.tab_size,
            hard_tabs: settings.hard_tabs,
        };
        let lines = settings.line_numbers;
        let brackets = settings.brackets;
        s.set_tab_size(tab, cx);
        s.set_auto_close(brackets, w, cx);
        s.set_show_whitespaces(self.whitespace, w, cx);
        s.set_line_number(lines, w, cx);
        s.set_soft_wrap(self.wrap, w, cx);
    }
}
