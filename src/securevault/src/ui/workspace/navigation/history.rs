use super::*;
use nav::{History, Location};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Timeline {
    panes: HashMap<usize, Trail>,
    paths: HashMap<EntityId, PathBuf>,
    pending: Option<Reopen>,
    record_jump: bool,
}

#[derive(Default)]
struct Trail {
    previous: Option<(Location<EntityId>, u64)>,
    history: History<EntityId>,
}

struct Reopen {
    path: PathBuf,
    pane: usize,
    generation: u64,
    position: Position,
}

impl Navigation {
    pub(in crate::ui::workspace) fn record_jump(&mut self) {
        self.history.record_jump = true;
    }
}

fn place_cursor(editor: &Entity<EditorState>, mut position: Position, cx: &mut App) {
    editor.update(cx, |state, cx| {
        position.line = position
            .line
            .min(state.text().lines_len().saturating_sub(1) as u32);
        let offset = state.text().position_to_offset(&position);
        state.set_selected_range(offset..offset, cx);
        if !state.fold_candidates().is_empty() {
            state.unfold_at(state.cursor_position(), cx);
        }
    });
}

impl Workspace {
    pub(in crate::ui::workspace) fn track_navigation(&mut self, cx: &mut Context<Self>) {
        let tab = self.current();
        let doc = &self.docs[tab.doc];
        let view = doc.editor.entity_id();
        let revision = doc.editor.read(cx).generation();
        let editor = doc.editor.read(cx).pane(tab.view).clone();
        let find = tab
            .find
            .as_ref()
            .is_some_and(|bar| bar.read(cx).last_field(cx).is_some());
        let state = &mut self.navigation.history;
        state.panes.retain(|pane, _| self.panes.contains_key(pane));
        if let Some(path) = &doc.path
            && state.paths.get(&view) != Some(path)
        {
            state.paths.insert(view, path.clone());
        }
        let trail = state.panes.entry(self.focused).or_default();
        if let Some(pending) = &state.pending {
            if self.generation != pending.generation {
                state.pending = None;
            } else if self.focused == pending.pane && doc.path.as_ref() == Some(&pending.path) {
                place_cursor(&editor, pending.position, cx);
                state.pending = None;
                trail.previous = None;
            }
        }
        let current = Location {
            view,
            position: editor.read(cx).cursor_position(),
        };
        let explicit = std::mem::take(&mut state.record_jump);
        if let Some((old, generation)) = trail.previous.replace((current, revision)) {
            // 通常の入力と短いカーソル移動では、戻る履歴を消費しない。
            // Không ghi lịch sử khi gõ bình thường hoặc di chuyển con trỏ một đoạn ngắn.
            let distant = old.position.line.abs_diff(current.position.line) >= 10;
            let search = find && !editor.read(cx).selected_range().is_empty();
            if old.view != view || explicit || (revision == generation && (distant || search)) {
                trail.history.record(old, current);
            }
        }
    }

    pub(super) fn jump_to(
        &mut self,
        position: Position,
        record: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if record {
            self.navigation.record_jump();
        } else if let Some(trail) = self.navigation.history.panes.get_mut(&self.focused) {
            trail.previous = None;
        }
        let editor = self.navigation_editor(cx);
        place_cursor(&editor, position, cx);
        w.focus(&editor.focus_handle(cx), cx);
        self.track_navigation(cx);
        cx.notify();
    }

    fn history_target_exists(
        docs: &[Document],
        paths: &HashMap<EntityId, PathBuf>,
        id: EntityId,
    ) -> bool {
        if let Some(doc) = docs.iter().find(|d| d.editor.entity_id() == id) {
            return doc.alert.disk != Some(Disk::Deleted);
        }
        paths.get(&id).is_some_and(|path| path.is_file())
    }

    pub(super) fn can_visit(&self, forward: bool, cx: &App) -> bool {
        let timeline = &self.navigation.history;
        let Some(trail) = timeline.panes.get(&self.focused) else {
            return false;
        };
        let current = self.navigation_editor(cx).read(cx).cursor_position();
        let id = self.docs[self.current().doc].editor.entity_id();
        trail.history.entries(forward).iter().rev().any(|entry| {
            (entry.view != id || entry.position != current)
                && Self::history_target_exists(&self.docs, &timeline.paths, entry.view)
        })
    }

    pub(super) fn visit_position(&mut self, forward: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open()
            || self.batch
            || self.search_selected(self.focused)
            || self.navigation_editor(cx).read(cx).is_composing()
        {
            return;
        }
        self.track_navigation(cx);
        let timeline = &mut self.navigation.history;
        let trail = timeline.panes.get_mut(&self.focused).unwrap();
        let (current, _) = trail.previous.unwrap();
        let live = |id| Self::history_target_exists(&self.docs, &timeline.paths, id);
        let target = if forward {
            trail.history.forward(current, live)
        } else {
            trail.history.back(current, live)
        };
        self.navigation.message = None;
        let Some(target) = target else {
            self.navigation.message = Some(if forward {
                "p05_n_no_fwd"
            } else {
                "p05_n_no_back"
            });
            let wait = cx.background_executor().timer(Duration::from_secs(3));
            self.navigation.clear_message = Some(cx.spawn(async move |this, cx| {
                wait.await;
                let _ = this.update(cx, |s, cx| {
                    s.navigation.message = None;
                    cx.notify();
                });
            }));
            cx.notify();
            return;
        };
        let path = timeline.paths.get(&target.view);
        let existing = self.docs.iter().position(|doc| {
            doc.editor.entity_id() == target.view || (path.is_some() && doc.path.as_ref() == path)
        });
        if let Some(index) = existing {
            self.generation += 1;
            self.activate(index, self.focused, false, w, cx);
            self.jump_to(target.position, false, w, cx);
        } else if let Some(path) = path.cloned() {
            // 通常の読み込み経路を通し、対象のタブが開いたときだけ位置を復元する。
            // Dùng luồng mở file thông thường, chỉ khôi phục vị trí khi đúng tab đã mở.
            self.open_paths(vec![path.clone()], false, w, cx);
            self.navigation.history.pending = Some(Reopen {
                path,
                pane: self.focused,
                generation: self.generation,
                position: target.position,
            });
        }
    }
}
