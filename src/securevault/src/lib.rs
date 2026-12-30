pub mod appearance;
pub mod commands;
pub mod editor;
pub mod local;
pub mod paths;
pub mod search;
pub mod settings;
pub mod update;
pub mod workspace;

use gpui_kit::component::RopeExt;
use gpui_kit::component::input::{Editor, EditorState, InputEditsEvent, Redo, Rope, Undo};
use gpui_kit::*;
use std::ops::Range;

struct Patch {
    old: Range<usize>,
    new: Range<usize>,
}

type Selections = Vec<(Range<usize>, bool)>;

struct SelectionChange {
    view: EntityId,
    before: Selections,
    after: Selections,
}

struct Revision {
    text: Rope,
    edits: Vec<Patch>,
    selection: Option<SelectionChange>,
}

impl Revision {
    fn changes(&self, forward: bool) -> impl Iterator<Item = Patch> + '_ {
        (0..self.edits.len()).map(move |i| {
            let index = if forward { i } else { self.edits.len() - 1 - i };
            self.edits[index].directed(forward)
        })
    }
}

impl Patch {
    fn directed(&self, forward: bool) -> Self {
        let (old, new) = if forward {
            (&self.old, &self.new)
        } else {
            (&self.new, &self.old)
        };
        Self {
            old: old.clone(),
            new: new.clone(),
        }
    }

    fn between(before: &Rope, after: &Rope) -> Self {
        let prefix = before
            .bytes()
            .zip(after.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let start = before.floor_char_boundary(prefix);
        let suffix = before
            .bytes_at(before.len())
            .reversed()
            .zip(after.bytes_at(after.len()).reversed())
            .take(before.len().min(after.len()) - start)
            .take_while(|(a, b)| a == b)
            .count();
        let old_end = before.ceil_char_boundary(before.len() - suffix);
        let new_end = after.len() - (before.len() - old_end);
        Self {
            old: start..old_end,
            new: start..new_end,
        }
    }

    fn map(&self, pos: usize) -> usize {
        if pos < self.old.start {
            pos
        } else if pos >= self.old.end {
            self.new.end + (pos - self.old.end)
        } else {
            self.new.start
        }
    }
}

struct EditorView {
    pane: Entity<EditorState>,
    selections: Selections,
    whole_occurrences: bool,
    echoes: usize,
    search: search::Search,
    _subscriptions: [Subscription; 2],
}

impl EditorView {
    fn new(
        index: usize,
        text: SharedString,
        source: Option<&Entity<EditorState>>,
        window: &mut Window,
        cx: &mut Context<SplitEditor>,
    ) -> Self {
        let pane = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .replaceable(true)
                .default_value(text);
            if let Some(source) = source {
                let source = source.read(cx);
                let scroll = source.scroll_offset();
                let y = source.scroll_y_f64();
                state.set_selections(source.selections(), cx);
                state.set_scroll_offset(scroll, cx);
                state.set_scroll_y_f64(y, cx);
            }
            state
        });
        let selection = cx.observe(&pane, move |editor, pane, cx| {
            let state = pane.read(cx);
            if let Some(view) = &mut editor.slots[index]
                && view.pane == pane
                && state.text() == &editor.history[editor.current].text
            {
                let selections = state.selections();
                if view.selections != selections {
                    view.whole_occurrences = false;
                    view.selections = selections;
                }
            }
        });
        let edits = cx.subscribe_in(
            &pane,
            window,
            move |editor, pane, event: &InputEditsEvent, window, cx| {
                editor.edited(index, pane, event, window, cx);
            },
        );
        Self {
            selections: pane.read(cx).selections(),
            whole_occurrences: false,
            pane,
            echoes: 0,
            search: search::Search::default(),
            _subscriptions: [selection, edits],
        }
    }

    fn project(
        &mut self,
        revision: &Revision,
        forward: bool,
        range: Range<usize>,
        replacement: SharedString,
        window: &mut Window,
        cx: &mut Context<SplitEditor>,
    ) {
        // スロットを再利用しても、閉じたビューの選択範囲は復元しない。
        // Khi dùng lại vị trí, không khôi phục vùng chọn của khung đã đóng.
        let selection = revision
            .selection
            .as_ref()
            .filter(|change| change.view == self.pane.entity_id());
        self.echoes += 1;
        self.pane.update(cx, |state, cx| {
            let selections = if let Some(change) = selection {
                if forward {
                    &change.after
                } else {
                    &change.before
                }
                .clone()
            } else {
                let mut selections = state.selections();
                for change in revision.changes(forward) {
                    for (range, _) in &mut selections {
                        *range = change.map(range.start)..change.map(range.end);
                    }
                }
                selections
            };
            let scroll = state.scroll_offset();
            let y = state.scroll_y_f64();
            state.set_selected_range(range, cx);
            state.replace(replacement, window, cx);
            state.set_selections(selections, cx);
            state.set_scroll_offset(scroll, cx);
            state.set_scroll_y_f64(y, cx);
        });
    }
}

pub struct SplitEditor {
    slots: Vec<Option<EditorView>>,
    history: Vec<Revision>,
    current: usize,
    generation: u64,
    saved: Rope,
    match_color: Option<Hsla>,
}

impl SplitEditor {
    pub fn new(text: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut editor = Self::single(text, window, cx);
        editor.add_view(0, window, cx);
        editor
    }

    pub fn single(text: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let left = EditorView::new(0, text.into(), None, window, cx);
        let history = vec![Revision {
            text: left.pane.read(cx).text().clone(),
            edits: Vec::new(),
            selection: None,
        }];
        left.pane.update(cx, |s, cx| s.focus(window, cx));
        Self {
            slots: vec![Some(left)],
            saved: history[0].text.clone(),
            history,
            current: 0,
            generation: 0,
            match_color: None,
        }
    }

    pub fn add_view(
        &mut self,
        source: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let index = self
            .slots
            .iter()
            .position(Option::is_none)
            .unwrap_or(self.slots.len());
        let view = EditorView::new(
            index,
            self.history[self.current].text.to_string().into(),
            Some(self.pane(source)),
            window,
            cx,
        );
        if index == self.slots.len() {
            self.slots.push(Some(view));
        } else {
            self.slots[index] = Some(view);
        }
        cx.notify();
        index
    }

    pub fn remove_view(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.views().nth(1).is_some()
            && let Some(slot) = self.slots.get_mut(index)
            && slot.take().is_some()
        {
            cx.notify();
        }
    }

    fn edited(
        &mut self,
        index: usize,
        pane: &Entity<EditorState>,
        event: &InputEditsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.slots[index].as_mut().filter(|v| &v.pane == pane) else {
            return;
        };
        if view.echoes > 0 {
            view.echoes -= 1;
            return;
        }
        let Some((_, after)) = event.edits().last() else {
            return;
        };
        let mut before = &self.history[self.current].text;
        let mut edits = Vec::with_capacity(event.edits().len());
        for (edit, text) in event.edits() {
            let patch = if edit.start_byte == 0 && edit.old_end_byte == before.len() {
                Patch::between(before, text)
            } else {
                Patch {
                    old: edit.start_byte..edit.old_end_byte,
                    new: edit.start_byte..edit.new_end_byte,
                }
            };
            if before.slice(patch.old.clone()) != text.slice(patch.new.clone()) {
                edits.push(patch);
            }
            before = text;
        }
        if edits.is_empty() {
            return;
        }
        self.history.truncate(self.current + 1);
        self.history.push(Revision {
            text: after.clone(),
            selection: Some(SelectionChange {
                view: pane.entity_id(),
                before: view.selections.clone(),
                after: pane.read(cx).selections(),
            }),
            edits,
        });
        self.commit_edit(Some(pane.entity_id()), window, cx);
    }

    pub fn apply_palette(&mut self, palette: &appearance::Palette, cx: &mut Context<Self>) {
        self.match_color = Some(palette.color("search_match_background"));
        for view in self.slots.iter_mut().flatten() {
            view.pane
                .update(cx, |state, _| appearance::configure_editor(state, palette));
            view.search.highlight(&view.pane, self.match_color, cx);
        }
        cx.notify();
    }

    pub fn surface(editor: &Entity<Self>) -> Div {
        let undo = editor.clone();
        let redo = editor.clone();
        div()
            .flex()
            .size_full()
            .capture_action(move |_: &Undo, w, cx| undo.update(cx, |s, cx| s.travel(-1, w, cx)))
            .capture_action(move |_: &Redo, w, cx| redo.update(cx, |s, cx| s.travel(1, w, cx)))
    }

    pub fn pane(&self, index: usize) -> &Entity<EditorState> {
        &self.slots[index].as_ref().expect("closed view").pane
    }

    pub fn views(&self) -> impl Iterator<Item = (usize, &Entity<EditorState>)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| slot.as_ref().map(|view| (index, &view.pane)))
    }

    // 一覧は詰めて返す。安定した番号が必要なら views() を使う。
    // Danh sách chỉ chứa khung đang mở. Dùng views() khi cần chỉ số ổn định.
    pub fn panes(&self) -> Vec<Entity<EditorState>> {
        self.views().map(|(_, pane)| pane.clone()).collect()
    }

    pub fn dirty(&self) -> bool {
        self.history[self.current].text != self.saved
    }

    pub fn snapshot(&self) -> Rope {
        self.history[self.current].text.clone()
    }

    pub fn confirm_saved(&mut self, snapshot: Rope) {
        self.saved = snapshot;
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn reload(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let positions: Vec<_> = self
            .panes()
            .into_iter()
            .map(|pane| {
                let pos = pane.read(cx).cursor_position();
                (pane, pos)
            })
            .collect();
        self.replace_ranges(vec![(0..self.snapshot().len(), text)], window, cx);
        self.saved = self.snapshot();
        self.history.clear();
        self.history.push(Revision {
            text: self.saved.clone(),
            edits: vec![],
            selection: None,
        });
        self.current = 0;
        for (pane, pos) in positions {
            pane.update(cx, |state, cx| {
                let offset = state.text().position_to_offset(&pos);
                state.set_selected_range(offset..offset, cx);
            });
        }
        cx.notify();
    }

    pub fn replace_ranges(
        &mut self,
        replacements: Vec<(Range<usize>, impl AsRef<str>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut text = self.snapshot();
        let mut edits = Vec::with_capacity(replacements.len());
        let mut boundary = text.len();
        for (old, replacement) in replacements.into_iter().rev() {
            assert!(old.end <= boundary);
            boundary = old.start;
            let replacement = replacement.as_ref();
            if text.slice(old.clone()) == replacement {
                continue;
            }
            let new = old.start..old.start + replacement.len();
            text.replace(old.clone(), replacement);
            edits.push(Patch { old, new });
        }
        if edits.is_empty() {
            return;
        }
        self.history.truncate(self.current + 1);
        self.history.push(Revision {
            text,
            edits,
            selection: None,
        });
        self.commit_edit(None, window, cx);
    }

    fn commit_edit(
        &mut self,
        source: Option<EntityId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for view in self.slots.iter_mut().flatten() {
            view.search.discard_redo();
        }
        self.project(self.current + 1, source, window, cx);
    }

    fn project(
        &mut self,
        next: usize,
        source: Option<EntityId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let revision = &self.history[next.max(self.current)];
        let forward = next > self.current;
        let mut replacement = None;
        for view in self.slots.iter_mut().flatten() {
            if Some(view.pane.entity_id()) != source {
                let (range, text) = replacement.get_or_insert_with(|| {
                    let to = &self.history[next].text;
                    let span = if let [change] = revision.edits.as_slice() {
                        change.directed(forward)
                    } else {
                        Patch::between(&self.history[self.current].text, to)
                    };
                    (span.old, SharedString::from(to.slice(span.new).to_string()))
                });
                if range.start != range.end || !text.is_empty() {
                    view.project(revision, forward, range.clone(), text.clone(), window, cx);
                }
            }
            view.search.rebase(revision, forward);
            view.search.highlight(&view.pane, self.match_color, cx);
        }
        self.current = next;
        self.generation += 1;
        cx.notify();
    }

    fn travel(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some(next) = self.current.checked_add_signed(delta) else {
            return;
        };
        if next >= self.history.len() {
            return;
        }
        self.project(next, None, window, cx);
    }
}

impl Render for SplitEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        Self::surface(&cx.entity()).children(self.views().map(|(_, pane)| {
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(Editor::new(pane).h(relative(1.)))
        }))
    }
}
