use super::*;
use crate::ui::settings::{bound_action, keymap, keymap_mut, shortcut_label};
use nav::{Context as Scope, Focus};
use std::collections::HashSet;

pub(super) struct Available {
    pub(super) focus: Focus,
    actions: HashSet<Id>,
}

fn recent_path() -> Option<PathBuf> {
    config_file().map(|path| path.with_file_name("recent-commands.json"))
}

impl Available {
    pub(super) fn new(s: &Workspace, w: &Window, cx: &mut App) -> Self {
        if keymap(cx).recent_ids().next().is_none()
            && let Some(path) = recent_path()
            && let Ok(bytes) = std::fs::read(path)
            && let Ok(ids) = serde_json::from_slice::<Vec<&str>>(&bytes)
        {
            keymap_mut(cx).restore_recent(ids);
        }
        let supported = |id| bound_action(id, cx).is_some_and(|a| w.is_action_available(&*a, cx));
        let focus = if s.navigation_editor(cx).focus_handle(cx).is_focused(w) {
            Focus::Editor
        } else if s.files.focus.is_focused(w) {
            Focus::Tree
        } else if s.search_selected(s.focused) || supported(Id::SelectFindMatches) {
            Focus::Search
        } else {
            Focus::Workspace
        };
        let context = Scope {
            focus,
            enabled: &|id| s.command_enabled(id, focus, cx) && supported(id),
        };
        let actions = Id::ALL
            .iter()
            .copied()
            .filter(|&id| context.allows(id))
            .collect();
        Self { focus, actions }
    }

    pub(super) fn matches(&self, query: &str, cx: &App) -> Vec<ChoiceRow> {
        let context = Scope {
            focus: self.focus,
            enabled: &|id| self.actions.contains(&id),
        };
        let query = query.trim().replace("::", ":").replace('_', " ");
        let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
        let picker = keymap(cx).palette(context, &query, |id| action_label(id, cx), ());
        let mut rows = Vec::with_capacity(self.actions.len());
        for item in picker.rows() {
            let heading = (query.is_empty() && rows.is_empty()).then_some("recent");
            rows.push(command_row(item.action, &query, heading, cx));
        }
        if query.is_empty() {
            let has_recent = !rows.is_empty();
            let mut others: Vec<_> = self
                .actions
                .iter()
                .copied()
                .filter(|id| !picker.rows().iter().any(|r| r.action == *id))
                .collect();
            others.sort_unstable_by_key(|&id| action_label(id, cx));
            for (i, id) in others.into_iter().enumerate() {
                let heading = (has_recent && i == 0).then_some("p05_pal_all");
                rows.push(command_row(id, &query, heading, cx));
            }
        } else {
            // 表示言語にかかわらず、キーマップ内の英語の ID でも検索できる。
            // Cho phép tìm theo ID tiếng Anh trong sơ đồ phím bất kể ngôn ngữ hiển thị.
            let ids = keymap(cx).palette(context, &query.replace(' ', ""), Id::id, ());
            for item in ids.rows() {
                if !picker.rows().iter().any(|row| row.action == item.action) {
                    rows.push(command_row(item.action, "", None, cx));
                }
            }
        }
        rows
    }
}

fn command_row(id: Id, query: &str, heading: Option<&'static str>, cx: &App) -> ChoiceRow {
    let label = action_label(id, cx);
    let query = query.to_lowercase();
    let mut needle = query.chars().peekable();
    let mut matches = Vec::new();
    for (offset, ch) in label.char_indices() {
        if needle.peek().is_none() {
            break;
        }
        if ch.to_lowercase().any(|c| needle.peek() == Some(&c)) {
            needle.next();
            matches.push(offset..offset + ch.len_utf8());
        }
    }
    ChoiceRow {
        target: Target::Command(id),
        label: label.into(),
        detail: shortcut_label(id, cx).into(),
        matches,
        heading,
    }
}

impl Workspace {
    fn command_enabled(&self, id: Id, focus: Focus, cx: &App) -> bool {
        let doc = &self.docs[self.current().doc];
        let ready = doc.alert.busy.is_none() && !self.docs.iter().any(|d| d.alert.pending);
        match id {
            Id::CommandPalette => false,
            Id::Save | Id::SaveAs => ready,
            Id::SaveAll => self.docs.iter().any(|d| d.dirty(cx)),
            Id::ReopenWithEncoding => doc.path.is_some() && ready,
            Id::PreviewMarkdown => doc.syntax() == "markdown",
            Id::GoBack | Id::GoForward => self.can_visit(id == Id::GoForward, cx),
            Id::FocusBanner => {
                ready && matches!(doc.alert.disk, Some(Disk::Conflict | Disk::Deleted))
            }
            Id::ReloadFromDisk | Id::OverwriteOnDisk => {
                ready && doc.alert.disk == Some(Disk::Conflict)
            }
            Id::Recreate => ready && doc.alert.disk == Some(Disk::Deleted),
            Id::NextTab | Id::PreviousTab => self.panes[&self.focused].tabs.len() > 1,
            Id::Fold => !self
                .navigation_editor(cx)
                .read(cx)
                .fold_candidates()
                .is_empty(),
            Id::UnfoldLines => !self
                .navigation_editor(cx)
                .read(cx)
                .display_map()
                .folded_ranges()
                .is_empty(),
            Id::ReplaceNext | Id::ReplaceAll => {
                self.search_selected(self.focused) && self.project_search.ready(cx)
            }
            Id::FindNext | Id::FindPrevious | Id::SelectFindMatches => {
                self.current()
                    .find
                    .as_ref()
                    .is_some_and(|bar| bar.read(cx).last_field(cx).is_some())
                    && doc
                        .editor
                        .read(cx)
                        .search(self.current().view)
                        .matches()
                        .is_ok_and(|hits| !hits.is_empty())
            }
            Id::ToggleFindCase | Id::ToggleFindWord | Id::ToggleFindRegex => self
                .current()
                .find
                .as_ref()
                .is_some_and(|bar| bar.read(cx).last_field(cx).is_some()),
            Id::NewFile if focus == Focus::Tree => {
                self.tree.selection.len() <= 1 && !self.files.busy
            }
            Id::NewDirectory | Id::ImportFiles | Id::ImportFolder | Id::RevealInFileManager => {
                self.tree.selection.len() <= 1 && !self.files.busy
            }
            Id::PasteEntry => {
                self.tree.selection.len() <= 1 && self.files.can_paste() && !self.files.busy
            }
            Id::Rename => {
                !self.files.busy
                    && self.tree.selection.len() == 1
                    && !self.protected_selection(None)
            }
            Id::Trash | Id::Delete | Id::Duplicate | Id::MoveTo | Id::CopyEntry | Id::CutEntry => {
                !self.files.busy
                    && !self.tree.selection.is_empty()
                    && !self.protected_selection(None)
            }
            _ => true,
        }
    }

    pub(super) fn dispatch_pending_command(&mut self, w: &Window, cx: &mut Context<Self>) {
        if let Some((id, origin, focus)) = self.navigation.pending_command.take() {
            cx.defer_in(w, move |s, w, cx| {
                if s.modal_open()
                    || s.batch
                    || !origin.is_focused(w)
                    || !s.command_enabled(id, focus, cx)
                {
                    return;
                }
                let Some(action) = bound_action(id, cx) else {
                    return;
                };
                if !w.is_action_available(&*action, cx) {
                    return;
                }
                let context = Scope {
                    focus,
                    enabled: &|_| true,
                };
                if keymap_mut(cx).dispatch(context, id).is_some() {
                    if let Some(path) = recent_path() {
                        let recent = keymap(cx)
                            .recent_ids()
                            .map(serde_json::Value::from)
                            .collect();
                        let _ = securevault::settings::save_session(
                            &path,
                            &serde_json::Value::Array(recent),
                        );
                    }
                    w.dispatch_action(action, cx);
                }
            });
        }
    }
}
