use super::*;

#[cfg(test)]
mod tests {
    use super::{Group, Layout::*};
    use Group::{Branch, Leaf};

    #[test]
    fn sibling_splits_flatten_but_perpendicular_splits_preserve_neighbors() {
        let mut root = Leaf(0);
        assert!(root.split(0, 1, Right));
        assert!(root.split(0, 2, Right));
        assert!(root.split(2, 3, Down));
        assert!(root.split(3, 4, Down));
        assert_eq!(
            root,
            Branch(
                Right,
                2,
                vec![
                    Leaf(0),
                    Branch(Down, 4, vec![Leaf(2), Leaf(3), Leaf(4)]),
                    Leaf(1)
                ]
            )
        );
        assert_eq!(root.remove(3), Some(4));
        assert_eq!(root.remove(4), Some(2));
        assert_eq!(root.remove(2), Some(1));
        assert_eq!(root.remove(0), Some(1));
        assert_eq!(root, Leaf(1));
        assert_eq!(root.remove(1), None);
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Group {
    Leaf(usize),
    Branch(Layout, usize, Vec<Group>),
}

impl Group {
    pub(super) fn split(&mut self, target: usize, new: usize, direction: Layout) -> bool {
        match self {
            Self::Leaf(id) if *id == target => {
                *self = Self::Branch(direction, new, vec![Self::Leaf(target), Self::Leaf(new)]);
                true
            }
            Self::Leaf(_) => false,
            Self::Branch(axis, key, children) => {
                if *axis == direction
                    && let Some(i) = children.iter().position(|c| *c == Self::Leaf(target))
                {
                    children.insert(i + 1, Self::Leaf(new));
                    // 分割数が変わったら以前の幅を再利用せず均等に戻す。
                    // Khi số pane thay đổi, chia đều lại thay vì dùng kích thước cũ.
                    *key = new;
                    return true;
                }
                children.iter_mut().any(|c| c.split(target, new, direction))
            }
        }
    }

    fn first(&self) -> usize {
        match self {
            Self::Leaf(id) => *id,
            Self::Branch(_, _, children) => children[0].first(),
        }
    }

    pub(super) fn remove(&mut self, target: usize) -> Option<usize> {
        let Self::Branch(_, _, children) = self else {
            return None;
        };
        if let Some(i) = children.iter().position(|c| *c == Self::Leaf(target)) {
            children.remove(i);
            let next = children[i.min(children.len() - 1)].first();
            if children.len() == 1 {
                *self = children.pop().unwrap();
            }
            Some(next)
        } else {
            children.iter_mut().find_map(|c| c.remove(target))
        }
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
    pub markdown: bool,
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
            markdown: false,
        }
    }
    pub(super) fn tab(&self) -> &Tab {
        &self.tabs[self.selected]
    }
    pub(super) fn select(&mut self, index: usize) {
        self.selected = index;
        self.scroll.scroll_to_item(index);
    }
    fn take(&mut self, index: usize, docs: &[Document]) -> Tab {
        let tab = self.tabs.remove(index);
        self.selected = (self.selected - usize::from(index < self.selected))
            .min(self.tabs.len().saturating_sub(1));
        if self.markdown {
            self.markdown = self
                .tabs
                .get(self.selected)
                .is_some_and(|t| docs[t.doc].token == "ft_md");
        }
        tab
    }
}

#[derive(Clone)]
pub(super) struct DragTab(pub usize, pub EntityId);

impl Workspace {
    pub(super) fn current(&self) -> &Tab {
        self.panes[&self.focused].tab()
    }

    fn focus_tab(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let tab = self.current();
        let doc = &self.docs[tab.doc];
        let state = doc.editor.read(cx).pane(tab.view).clone();
        let pane = self.panes.get_mut(&self.focused).unwrap();
        pane.markdown &= doc.token == "ft_md";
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
        let preview = preview && !self.docs[index].pinned;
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
            let show = doc.whitespace;
            state.update(cx, |s, cx| {
                if source.is_some() {
                    securevault::appearance::configure_editor(s, palette(cx));
                }
                s.set_show_whitespaces(show, w, cx);
                s.set_line_number(true, w, cx);
                s.set_soft_wrap(doc.wrap, w, cx);
                s.set_folding(matches!(doc.token, "ft_md" | "ft_sql" | "ft_php"), w, cx);
                if let Some(lang) = match doc.token {
                    "ft_md" => Some("markdown"),
                    "ft_sql" => Some("sql"),
                    "ft_php" => Some("php"),
                    _ => None,
                } {
                    s.set_highlighter(lang, cx);
                }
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
    }

    fn remove_tab(&mut self, target: usize, i: usize, cx: &mut Context<Self>) {
        let tab = self.panes.get_mut(&target).unwrap().take(i, &self.docs);
        if self
            .panes
            .values()
            .any(|p| p.tabs.iter().any(|t| t.doc == tab.doc))
        {
            self.docs[tab.doc]
                .editor
                .update(cx, |s, cx| s.remove_view(tab.view, cx));
        } else {
            self.docs.remove(tab.doc);
            for t in self.panes.values_mut().flat_map(|p| &mut p.tabs) {
                t.doc -= usize::from(t.doc > tab.doc);
            }
        }
    }

    fn collapse_empty(&mut self, target: usize) {
        if self.panes[&target].tabs.is_empty()
            && let Some(next) = self.group.remove(target)
        {
            self.panes.remove(&target);
            if self.focused == target {
                self.focused = next;
            }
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
        if last && self.docs[index].editor.read(cx).dirty() {
            return;
        }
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
        let mut tab = self.panes.get_mut(&drag.0).unwrap().take(from, &self.docs);
        tab.preview = false;
        let pane = self.panes.get_mut(&target).unwrap();
        let i = to.min(pane.tabs.len());
        pane.tabs.insert(i, tab);
        pane.select(i);
        self.focused = target;
        self.collapse_empty(drag.0);
        self.focus_tab(w, cx);
    }

    pub(super) fn toggle(&mut self, direction: Layout, w: &mut Window, cx: &mut Context<Self>) {
        let doc = self.current().doc;
        self.generation += 1;
        if direction == Layout::Preview {
            if self.docs[doc].token == "ft_md" {
                let p = self.panes.get_mut(&self.focused).unwrap();
                p.markdown = !p.markdown;
                self.focus_tab(w, cx);
            }
            return;
        }
        let id = self.next_pane;
        self.next_pane += 1;
        self.group.split(self.focused, id, direction);
        self.panes.insert(id, Pane::new(id, w, cx));
        self.activate(doc, id, false, w, cx);
    }

    pub(super) fn cycle_tab(&mut self, delta: isize, w: &mut Window, cx: &mut Context<Self>) {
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
