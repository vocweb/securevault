use super::*;
use gpui_kit::component::{
    input::{Input, InputEvent, InputState},
    menu::{PopupMenu, PopupMenuItem},
};
use securevault::workspace::{files as fs, navigation::Action as Id};
use std::path::{Path, PathBuf};
mod jobs;
mod trash;
use jobs::Job;

actions!(
    project_panel,
    [
        NewDirectory,
        Rename,
        Trash,
        Delete,
        CutEntry,
        CopyEntry,
        PasteEntry,
        Duplicate,
        MoveTo,
        ImportFiles,
        ImportFolder,
        RevealInFileManager
    ]
);

pub(super) struct Panel {
    pub(super) focus: FocusHandle,
    anchor: Option<PathBuf>,
    edit: Option<Edit>,
    clipboard: Option<fs::Clipboard>,
    pub(super) busy: bool,
}
struct Edit {
    input: Entity<InputState>,
    path: PathBuf,
    create: Option<fs::Kind>,
    _sub: Subscription,
}
impl Panel {
    pub(super) fn can_paste(&self) -> bool {
        self.clipboard.as_ref().is_some_and(|c| !c.is_empty())
    }
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            anchor: None,
            edit: None,
            clipboard: None,
            busy: false,
        }
    }
}

pub(super) fn menu(
    mut menu: PopupMenu,
    owner: &WeakEntity<Workspace>,
    path: &Path,
    cx: &App,
) -> PopupMenu {
    let Some(entity) = owner.upgrade() else {
        return menu;
    };
    let s = entity.read(cx);
    let root = s.protected_selection(Some(path));
    let many = s.tree.selection.contains(path) && s.tree.selection.len() > 1;
    for id in [
        Id::NewFile,
        Id::NewDirectory,
        Id::ImportFiles,
        Id::ImportFolder,
        Id::CutEntry,
        Id::CopyEntry,
        Id::PasteEntry,
        Id::Duplicate,
        Id::Rename,
        Id::MoveTo,
        Id::RevealInFileManager,
        Id::Trash,
        Id::Delete,
    ] {
        if root
            && matches!(
                id,
                Id::CutEntry
                    | Id::CopyEntry
                    | Id::Duplicate
                    | Id::Rename
                    | Id::MoveTo
                    | Id::Trash
                    | Id::Delete
            )
            || many
                && matches!(
                    id,
                    Id::Rename | Id::NewDirectory | Id::NewFile | Id::RevealInFileManager
                )
            || id == Id::PasteEntry && !s.files.can_paste()
        {
            continue;
        }
        if matches!(id, Id::CutEntry | Id::Rename | Id::Trash) {
            menu = menu.separator();
        }
        let label = if id == Id::NewFile {
            tr(cx, "p05_a_new_file")
        } else {
            action_label(id, cx)
                .split_once(": ")
                .map_or(action_label(id, cx), |(_, s)| s)
        };
        let owner = owner.clone();
        let path = path.to_owned();
        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, w, cx| {
            let _ = owner.update(cx, |s, cx| {
                if !s.tree.selection.contains(&path) {
                    s.tree.selection.clear();
                    s.tree.selection.insert(path.clone());
                }
                s.files.anchor = Some(path.clone());
                s.tree_action(id, w, cx);
            });
        }));
    }
    menu
}
impl Workspace {
    pub(super) fn protected_selection(&self, target: Option<&Path>) -> bool {
        let include_selection = target.is_none_or(|path| self.tree.selection.contains(path));
        let protected = |path: &Path| {
            target == Some(path) || (include_selection && self.tree.selection.contains(path))
        };
        self.tree.roots.iter().any(|root| protected(root))
            || self
                .entries
                .iter()
                .any(|e| e.group_header && protected(&e.path))
    }

    // 単独ファイルの親は表示用で、非表示の兄弟を操作対象に含めない。
    // Thư mục cha chỉ để nhóm tệp lẻ, không đưa các tệp cùng cấp bị ẩn vào thao tác.
    pub(super) fn visible_entries(&self) -> impl Iterator<Item = (usize, &Entry)> {
        let mut collapsed: Option<&Path> = None;
        self.entries.iter().enumerate().filter(move |(_, entry)| {
            if !entry.group_header && collapsed.is_some_and(|p| entry.path.starts_with(p)) {
                return false;
            }
            collapsed = (entry.expanded == Some(false)).then_some(entry.path.as_path());
            true
        })
    }

    pub(super) fn bind_tree(&self, root: Div, w: &Window, cx: &Context<Self>) -> Div {
        if self.files.edit.is_some() {
            return root.on_action(cx.listener(|s, _: &input::Escape, w, cx| {
                s.files.edit = None;
                w.focus(&s.files.focus, cx);
                cx.notify();
            }));
        }
        if !self.files.focus.is_focused(w) {
            return root;
        }
        macro_rules! bind {($($id:ident),*)=>{root$(.on_action(cx.listener(|s,_:&$id,w,cx|s.tree_action(Id::$id,w,cx))))*}}
        bind!(
            NewDirectory,
            Rename,
            Trash,
            Delete,
            CutEntry,
            CopyEntry,
            PasteEntry,
            Duplicate,
            MoveTo,
            ImportFiles,
            ImportFolder,
            RevealInFileManager
        )
    }
    fn target(&self) -> Option<PathBuf> {
        self.files
            .anchor
            .as_ref()
            .filter(|p| self.tree.selection.contains(*p))
            .or_else(|| self.tree.selection.iter().next())
            .or(self.docs[self.current().doc].path.as_ref())
            .or_else(|| self.tree.roots.first())
            .cloned()
    }
    fn directory(&self) -> Option<PathBuf> {
        let p = self.target()?;
        if self
            .entries
            .iter()
            .any(|e| e.path == p && e.expanded.is_some())
            || self.tree.roots.contains(&p)
        {
            Some(p)
        } else {
            Some(p.parent()?.to_owned())
        }
    }
    pub(super) fn select_tree(
        &mut self,
        i: usize,
        event: &ClickEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        w.focus(&self.files.focus, cx);
        if event.modifiers().shift
            && let Some(start) = self
                .entries
                .iter()
                .position(|e| Some(&e.path) == self.files.anchor.as_ref())
        {
            self.tree.selection = self
                .visible_entries()
                .take_while(|(n, _)| *n <= start.max(i))
                .filter(|(n, e)| *n >= start.min(i) && !e.group_header)
                .map(|(_, e)| e.path.clone())
                .collect();
            if self.tree.selection.is_empty() {
                self.tree.selection.insert(self.entries[i].path.clone());
            }
            cx.notify();
            return true;
        }
        self.files.anchor = Some(self.entries[i].path.clone());
        false
    }
    pub(super) fn tree_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.entries.is_empty() || self.modal_open() {
            return;
        }
        let i = self
            .entries
            .iter()
            .position(|e| Some(&e.path) == self.files.anchor.as_ref());
        let at = i.unwrap_or(0);
        let item = &self.entries[at];
        let next = match e.keystroke.key.as_str() {
            "up" => self
                .visible_entries()
                .take_while(|(n, _)| *n < at)
                .last()
                .map_or(at, |(n, _)| n),
            "down" => self
                .visible_entries()
                .find(|(n, _)| i.is_none_or(|i| *n > i))
                .map_or(at, |(n, _)| n),
            "right" if item.expanded == Some(false) => {
                self.folder(at, w, cx);
                return;
            }
            "left" if item.expanded == Some(true) => {
                self.folder(at, w, cx);
                return;
            }
            "left" => self
                .entries
                .iter()
                .position(|e| Some(e.path.as_path()) == item.path.parent())
                .unwrap_or(at),
            "space" | "enter" if e.keystroke.key == "space" || !cfg!(target_os = "macos") => {
                if item.expanded.is_some() {
                    self.folder(at, w, cx)
                } else {
                    self.open_paths(vec![item.path.clone()], e.keystroke.key == "space", w, cx)
                }
                cx.stop_propagation();
                return;
            }
            _ => return,
        };
        let path = self.entries[next].path.clone();
        self.files.anchor = Some(path.clone());
        self.tree.selection.clear();
        self.tree.selection.insert(path);
        cx.stop_propagation();
        cx.notify();
    }
    pub(super) fn tree_tool(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        match id {
            "new_folder" => self.new_entry(true, w, cx),
            "import" => self.tree_action(Id::ImportFiles, w, cx),
            _ => self.pick(true, w, cx),
        }
    }
    pub(super) fn new_entry(&mut self, folder: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(parent) = self.directory() {
            self.edit_entry(
                parent,
                Some(if folder {
                    fs::Kind::Folder
                } else {
                    fs::Kind::File
                }),
                w,
                cx,
            )
        } else if folder {
            self.pick(true, w, cx)
        } else {
            self.new_file(w, cx)
        }
    }
    pub(super) fn entry_input(&self, cx: &App) -> Option<Div> {
        let edit = self.files.edit.as_ref()?;
        let key = match edit.create {
            None => "p05_a_rename",
            Some(fs::Kind::File) => "p05_a_new_file",
            Some(fs::Kind::Folder) => "p05_a_new_folder",
        };
        Some(
            row()
                .px(px(6.))
                .child(Input::new(&edit.input).aria_label(tr(cx, key))),
        )
    }
    fn edit_entry(
        &mut self,
        path: PathBuf,
        create: Option<fs::Kind>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.files.busy || self.modal_open() {
            return;
        }
        let input = cx.new(|cx| InputState::new(w, cx));
        input.update(cx, |s, cx| {
            if create.is_none() {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let end = if self
                    .entries
                    .iter()
                    .any(|e| e.path == path && e.expanded.is_some())
                {
                    name.len()
                } else {
                    path.file_stem().unwrap_or_default().to_string_lossy().len()
                };
                s.set_value(name.into_owned(), w, cx);
                s.set_selected_range(0..end, cx);
            }
            s.focus(w, cx);
        });
        let sub = cx.subscribe_in(&input, w, |s, field, event: &InputEvent, w, cx| {
            if matches!(event, InputEvent::Blur) {
                s.files.edit = None;
                cx.notify();
                return;
            }
            if matches!(event, InputEvent::PressEnter { .. })
                && let Some(edit) = s.files.edit.take()
            {
                let name = field.read(cx).value().to_string();
                w.focus(&s.files.focus, cx);
                s.file_job(Job::Name(edit.path, edit.create, name), w, cx);
            }
        });
        self.files.edit = Some(Edit {
            input,
            path,
            create,
            _sub: sub,
        });
        cx.notify();
    }
    pub(super) fn import_entries(
        &mut self,
        paths: Vec<PathBuf>,
        target: PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_job(Job::Import(paths, target), w, cx)
    }
    fn tree_action(&mut self, id: Id, w: &mut Window, cx: &mut Context<Self>) {
        if self.files.busy || self.modal_open() {
            return;
        }
        let Some(target) = self.target() else {
            self.pick(true, w, cx);
            return;
        };
        let Some(dir) = self.directory() else { return };
        let mut paths: Vec<_> = self
            .entries
            .iter()
            .filter(|e| self.tree.selection.contains(&e.path))
            .map(|e| e.path.clone())
            .collect();
        if paths.is_empty() {
            paths.push(target.clone());
        }
        if (self.protected_selection(None) || self.protected_selection(Some(&target)))
            && matches!(
                id,
                Id::Trash
                    | Id::Delete
                    | Id::Rename
                    | Id::MoveTo
                    | Id::CutEntry
                    | Id::CopyEntry
                    | Id::Duplicate
            )
        {
            return;
        }
        let job = match id {
            Id::NewDirectory | Id::NewFile => return self.new_entry(id == Id::NewDirectory, w, cx),
            Id::Rename => return self.edit_entry(target, None, w, cx),
            Id::RevealInFileManager => return cx.reveal_path(&target),
            Id::CutEntry | Id::CopyEntry => Job::Clip(paths, id == Id::CutEntry),
            Id::Duplicate => Job::Duplicate(paths),
            Id::PasteEntry => {
                let Some(clip) = self.files.clipboard.take() else {
                    return;
                };
                Job::Paste(clip, dir)
            }
            Id::Delete | Id::Trash => Job::Delete(paths, id == Id::Delete),
            Id::MoveTo | Id::ImportFiles | Id::ImportFolder => {
                let picker = cx.prompt_for_paths(PathPromptOptions {
                    files: id == Id::ImportFiles,
                    directories: id != Id::ImportFiles || cx.can_select_mixed_files_and_dirs(),
                    multiple: id != Id::MoveTo,
                    prompt: None,
                });
                cx.spawn_in(w, async move |weak, cx| {
                    let mut chosen = match picker.await {
                        Ok(Ok(Some(chosen))) => chosen,
                        Ok(Ok(None)) => return,
                        _ => return Self::picker_error(&weak, cx).await,
                    };
                    let _ = weak.update_in(cx, |s, w, cx| {
                        if id == Id::MoveTo {
                            if let Some(dest) = chosen.pop() {
                                s.file_job(Job::Move(paths, dest), w, cx)
                            }
                        } else {
                            s.import_entries(chosen, dir, w, cx)
                        }
                    });
                })
                .detach();
                return;
            }
            _ => return,
        };
        self.file_job(job, w, cx);
    }
}
