use super::*;
use gpui_kit::component::input::{EditorState, Input, InputEvent, InputState, Position, RopeExt};
use securevault::workspace::navigation::{self as nav, Action as Id};
use std::{ops::Range, path::Path, sync::Arc};

mod commands;
mod files;
mod history;
mod line;
mod render;

actions!(secure_vault, [QuickOpen, CommandPalette, GoToLine]);
actions!(pane, [GoBack, GoForward]);

pub(in crate::ui) fn action_label(action: Id, cx: &App) -> &'static str {
    tr(cx, action.id())
}

#[derive(Default)]
pub(super) struct Navigation {
    overlay: Option<Overlay>,
    pending_command: Option<(Id, FocusHandle, nav::Focus)>,
    history: history::Timeline,
    message: Option<&'static str>,
    clear_message: Option<Task<()>>,
}

impl Navigation {
    pub(super) fn is_open(&self) -> bool {
        self.overlay.is_some()
    }

    pub(super) fn status(&self, cx: &App) -> Option<Div> {
        self.message.map(|key| div().truncate().child(tr(cx, key)))
    }
}

enum Mode {
    Files(files::Index),
    Commands(commands::Available),
    Line(line::Jump),
}

enum Target {
    File(PathBuf),
    Command(Id),
}

struct ChoiceRow {
    target: Target,
    label: SharedString,
    detail: SharedString,
    matches: Vec<Range<usize>>,
    heading: Option<&'static str>,
}

struct Overlay {
    input: Entity<InputState>,
    _subscription: Subscription,
    origin: FocusHandle,
    container: FocusHandle,
    pane: usize,
    mode: Mode,
    rows: Vec<ChoiceRow>,
    total: usize,
    selected: usize,
    scroll: ScrollHandle,
    vietnamese: bool,
}

impl Overlay {
    fn select(&mut self, index: usize, scroll: bool) {
        self.selected = index;
        if scroll {
            let headers = self
                .rows
                .iter()
                .take(index + 1)
                .filter(|r| r.heading.is_some())
                .count();
            self.scroll
                .scroll_to_item(if index == 0 { 0 } else { index + headers });
        }
    }

    fn refresh(&mut self, cx: &mut Context<Workspace>) {
        let query = self.input.read(cx).value();
        self.vietnamese = prefs(cx).appearance.vietnamese;
        self.rows.clear();
        self.total = 0;
        match &mut self.mode {
            Mode::Commands(commands) => {
                self.rows = commands.matches(&query, cx);
                self.total = self.rows.len();
            }
            Mode::Files(files) => files.search(&query, self.input.entity_id(), cx),
            Mode::Line(jump) => jump.preview(&query, cx),
        }
        self.select(0, true);
        cx.notify();
    }
}

impl Workspace {
    fn navigation_editor(&self, cx: &App) -> Entity<EditorState> {
        let tab = self.current();
        self.docs[tab.doc].editor.read(cx).pane(tab.view).clone()
    }

    pub(super) fn bind_navigation(&self, root: Div, _: &Window, cx: &Context<Self>) -> Div {
        root.on_action(cx.listener(|s, _: &QuickOpen, w, cx| s.open_picker(Id::QuickOpen, w, cx)))
            .on_action(
                cx.listener(|s, _: &CommandPalette, w, cx| {
                    s.open_picker(Id::CommandPalette, w, cx)
                }),
            )
            .on_action(cx.listener(|s, _: &GoToLine, w, cx| s.open_picker(Id::GoToLine, w, cx)))
            .on_action(cx.listener(|s, _: &GoBack, w, cx| s.visit_position(false, w, cx)))
            .on_action(cx.listener(|s, _: &GoForward, w, cx| s.visit_position(true, w, cx)))
    }

    fn open_picker(&mut self, id: Id, w: &mut Window, cx: &mut Context<Self>) {
        let searching = self.search_selected(self.focused);
        if self.modal_open()
            || self.batch
            || self.navigation_editor(cx).read(cx).is_composing()
            || (searching && (id == Id::GoToLine || self.project_search.composing(cx)))
        {
            return;
        }
        self.track_navigation(cx);
        let editor = self.navigation_editor(cx);
        let origin = w.focused(cx).unwrap_or_else(|| editor.focus_handle(cx));
        let input = cx.new(|cx| InputState::new(w, cx));
        let mode = match id {
            Id::QuickOpen => Mode::Files(files::Index::new(self, input.entity_id(), cx)),
            Id::CommandPalette => Mode::Commands(commands::Available::new(self, w, cx)),
            Id::GoToLine => Mode::Line(line::Jump::new(editor, cx)),
            _ => unreachable!(),
        };
        let subscription = cx.subscribe(&input, |s, field, event: &InputEvent, cx| {
            if let Some(overlay) = s.navigation.overlay.as_mut()
                && overlay.input == field
                && matches!(event, InputEvent::Change)
            {
                overlay.refresh(cx);
            }
        });
        let mut overlay = Overlay {
            container: cx.focus_handle(),
            input,
            _subscription: subscription,
            origin,
            pane: self.focused,
            mode,
            rows: Vec::new(),
            total: 0,
            selected: 0,
            scroll: ScrollHandle::new(),
            vietnamese: prefs(cx).appearance.vietnamese,
        };
        overlay.refresh(cx);
        w.focus(&overlay.input.focus_handle(cx), cx);
        self.navigation.overlay = Some(overlay);
    }

    fn cancel_navigation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(overlay) = self.navigation.overlay.take() {
            if let Mode::Line(jump) = overlay.mode {
                jump.restore(cx);
            }
            w.focus(&overlay.origin, cx);
            self.show_next_notice(w, cx);
            cx.notify();
        }
    }

    fn confirm_navigation(&mut self, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(overlay) = self.navigation.overlay.as_ref() else {
            return;
        };
        if overlay.input.read(cx).is_composing() {
            return;
        }
        if !self.panes.contains_key(&overlay.pane) {
            self.cancel_navigation(w, cx);
            return;
        }
        let index = index.unwrap_or(overlay.selected);
        if let Mode::Line(jump) = &overlay.mode {
            let Some(position) = jump.destination(&overlay.input.read(cx).value(), cx) else {
                return;
            };
            if jump.editor != self.navigation_editor(cx) {
                self.cancel_navigation(w, cx);
                return;
            }
            self.navigation.overlay = None;
            self.jump_to(position, true, w, cx);
        } else {
            if index >= overlay.rows.len() {
                return;
            }
            let mut overlay = self.navigation.overlay.take().unwrap();
            let target = overlay.rows.swap_remove(index).target;
            self.focused = overlay.pane;
            w.focus(&overlay.origin, cx);
            match target {
                Target::File(path) => {
                    if let Some(index) = self
                        .docs
                        .iter()
                        .position(|d| d.path.as_ref() == Some(&path))
                    {
                        self.generation += 1;
                        self.activate(index, overlay.pane, false, w, cx);
                    } else {
                        self.open_paths(vec![path], false, w, cx);
                    }
                }
                Target::Command(id) => {
                    let Mode::Commands(commands) = overlay.mode else {
                        unreachable!()
                    };
                    // モーダルが閉じてから、元のフォーカス経路で同じアクションを実行する。
                    // Sau khi đóng hộp, chạy cùng lệnh theo đường focus ban đầu.
                    self.navigation.pending_command = Some((id, overlay.origin, commands.focus));
                }
            }
        }
        self.show_next_notice(w, cx);
        cx.notify();
    }

    fn move_choice(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(overlay) = self.navigation.overlay.as_mut()
            && !overlay.rows.is_empty()
            && !overlay.input.read(cx).is_composing()
        {
            let next = (overlay.selected as isize + delta).rem_euclid(overlay.rows.len() as isize);
            overlay.select(next as usize, true);
            cx.notify();
        }
    }
}
