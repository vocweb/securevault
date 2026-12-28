use super::*;
mod banner;
mod save;
use save::Operation;
use securevault::local::Disk;

actions!(
    file_conflict,
    [ReloadFromDisk, OverwriteOnDisk, Recreate, FocusBanner]
);
actions!(workspace, [Save, SaveAs, SaveAll, CloseWindow]);
actions!(zed, [Quit]);
actions!(editor, [ReopenWithEncoding, Fold, UnfoldLines]);
mod find;
mod groups;
mod navigation;
pub(super) use navigation::{CommandPalette, GoBack, GoForward, GoToLine, QuickOpen, action_label};
mod project_search;
pub(super) use project_search::{ReplaceAll, ReplaceNext, ToggleIncludeIgnored};
pub(super) mod files;
use gpui_kit::component::menu::ContextMenuExt;
mod session;
use groups::{DragTab, Pane};
use std::collections::BTreeMap;
mod help_tip;
mod open;
use open::Loaded;
use securevault::editor::FileId;
mod pane;
use gpui_kit::component::{
    Disableable,
    button::{Button, ButtonVariants},
};
use securevault::SplitEditor;
use securevault::commands::Command;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Layout {
    Single,
    Right,
    Down,
    Preview(EntityId),
}

struct Document {
    binding: save::Binding,
    alert: banner::Alert,
    autosave_failed: bool,
    editor: Entity<SplitEditor>,
    path: Option<PathBuf>,
    id: FileId,
    number: usize,
    kind: &'static str,
    token: &'static str,
    syntax_override: Option<&'static str>,
    eol: &'static str,
    wrap: bool,
    whitespace: bool,
    selection_only: bool,
    pinned: bool,
    settings: securevault::settings::EditorSettings,
    settings_root: Option<PathBuf>,
    settings_warnings: Vec<securevault::settings::Warning>,
}

fn file_type(name: &str) -> (&'static str, &'static str) {
    static TYPES: LazyLock<Vec<serde_json::Value>> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../../assets/icons/file-types.json")).unwrap()
    });
    let lower = name.to_lowercase();
    for group in TYPES.iter() {
        if group["extensions"].as_array().is_some_and(|exts| {
            exts.iter().any(|e| {
                lower
                    .strip_suffix(e.as_str().unwrap())
                    .is_some_and(|prefix| prefix.ends_with('.'))
            })
        }) {
            return (
                group["icon_name"].as_str().unwrap(),
                group["token"].as_str().unwrap(),
            );
        }
    }
    ("File", "ft_default")
}

static SYNTAX_NAMES: LazyLock<Vec<&str>> = LazyLock::new(|| {
    let catalog: BTreeMap<&str, serde_json::Value> =
        serde_json::from_str(include_str!("../../assets/languages.json")).unwrap();
    let mut names: Vec<_> = catalog.into_keys().collect();
    names.insert(0, "plaintext");
    names
});

fn syntax_labels(cx: &App) -> &'static [&'static str] {
    static LANGUAGES: LazyLock<[Vec<&str>; 2]> = LazyLock::new(|| {
        std::array::from_fn(|locale| {
            SYNTAX_NAMES
                .iter()
                .map(|&name| {
                    let name = if name == "plaintext" { "plain" } else { name };
                    LABELS[locale][&format!("lang_{name}")].as_str()
                })
                .collect()
        })
    });
    &LANGUAGES[usize::from(prefs(cx).appearance.vietnamese)]
}

impl Document {
    fn syntax(&self) -> &'static str {
        self.syntax_override
            .unwrap_or_else(|| securevault::appearance::syntax_language(self.path.as_deref()))
    }

    fn syntax_index(&self) -> usize {
        let name = self.syntax();
        SYNTAX_NAMES.iter().position(|&s| s == name).unwrap_or(0)
    }

    fn refresh_syntax(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        let language = self.syntax();
        self.binding
            .file
            .set_language(self.syntax_override.unwrap_or("").to_owned());
        self.refresh_settings(w, cx);
        self.editor.update(cx, |editor, cx| {
            for (_, pane) in editor.views() {
                pane.update(cx, |state, cx| state.set_highlighter(language, cx));
            }
        });
    }

    fn refresh_settings(&mut self, w: &mut Window, cx: &mut Context<Workspace>) {
        let user = config_file().map(|p| p.with_file_name("settings.json"));
        let result = self.binding.file.resolve_settings(
            user.as_deref(),
            self.settings_root.as_deref(),
            self.path.as_deref().unwrap_or(std::path::Path::new("")),
            self.syntax(),
        );
        let resolution = match result {
            Ok(resolution) => resolution,
            Err(error) => {
                self.settings_warnings = vec![securevault::settings::Warning {
                    path: self.path.clone().unwrap_or_default(),
                    detail: format!("{error:?}"),
                }];
                return;
            }
        };
        self.settings_warnings = resolution.warnings;
        let next = resolution.editor;
        if self.settings.wrap != next.wrap || self.settings.wrap_override != next.wrap_override {
            self.wrap = next.wrap;
        }
        if (self.settings.whitespace, self.settings.selection_only)
            != (next.whitespace, next.selection_only)
        {
            self.whitespace = next.whitespace;
            self.selection_only = next.selection_only;
        }
        self.settings = next;
        self.editor.update(cx, |editor, cx| {
            for (_, pane) in editor.views() {
                pane.update(cx, |state, cx| self.apply_controls(state, w, cx));
            }
        });
    }

    fn name(&self, cx: &App) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| tr(cx, "untitled").replace("{number}", &self.number.to_string()))
    }
    fn dirty(&self, cx: &App) -> bool {
        self.path.is_none() || self.needs_save(cx)
    }
    fn needs_save(&self, cx: &App) -> bool {
        self.editor.read(cx).dirty() || self.binding.file.disk() != Disk::Current
    }
}

struct Entry {
    path: PathBuf,
    group_header: bool,
    expanded: Option<bool>,
    size: Option<String>,
}

pub struct Workspace {
    batch: bool,
    navigation: navigation::Navigation,
    files: files::Panel,
    preview: Option<pane::Preview>,
    project_search: project_search::SearchTab,
    banner_focus: HashMap<usize, Vec<FocusHandle>>,
    reloaded: Option<(String, std::time::Instant)>,
    entries: Vec<Entry>,
    tree: open::Tree,
    docs: Vec<Document>,
    panes: BTreeMap<usize, Pane>,
    layout: Layout,
    focused: usize,
    next_pane: usize,
    generation: u64,
    zoom: f32,
    tab_width: Pixels,
    next: usize,
    sidebar: bool,
    sidebar_width: f32,
    save_error: Option<settings::DialogFocus>,
    open_notice: Option<open::OpenNotice>,
    save_notice: Option<save::Notice>,
    deferred_opens: Vec<open::Continuation>,
    deferred_focus: Option<EntityId>,
    pending_notices: std::collections::VecDeque<save::Pending>,
    settings_reported: std::collections::HashSet<(PathBuf, String)>,
    settings_revision: u64,
}

impl Workspace {
    fn settings_root(&self, path: Option<&std::path::Path>) -> Option<PathBuf> {
        let path = path?;
        self.tree
            .roots
            .iter()
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.components().count())
            .cloned()
    }

    fn refresh_document_settings(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let root = self.settings_root(self.docs[index].path.as_deref());
        let doc = &mut self.docs[index];
        doc.settings_root = root;
        doc.refresh_settings(w, cx);
    }

    fn refresh_saved_settings(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let user = config_file().map(|p| p.with_file_name("settings.json"));
        let configuration = self.docs[index].path.as_deref().is_some_and(|path| {
            Some(path) == user.as_deref()
                || path.file_name().is_some_and(|name| name == ".editorconfig")
                || path.ends_with(".securevault/settings.json")
        });
        if !configuration {
            self.refresh_document_settings(index, w, cx);
            return;
        }
        let warnings = match reload_editor_preferences(cx) {
            Ok(warnings) => warnings,
            Err(error) => vec![securevault::settings::Warning {
                path: user.unwrap_or_default(),
                detail: format!("{error:?}"),
            }],
        };
        self.settings_revision = prefs(cx).settings_revision;
        for index in 0..self.docs.len() {
            self.refresh_document_settings(index, w, cx);
        }
        self.docs[index].settings_warnings.extend(warnings);
    }

    fn banner_action(
        &mut self,
        pane: usize,
        index: usize,
        action: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.panes.get(&pane).is_some_and(|p| p.tab().doc == index) {
            return;
        }
        self.focused = pane;
        let command: Box<dyn Action> = match action {
            "reload" => Box::new(ReloadFromDisk),
            "overwrite" => Box::new(OverwriteOnDisk),
            "recreate" => Box::new(Recreate),
            "save_as" => Box::new(SaveAs),
            _ => return,
        };
        w.dispatch_action(command, cx);
    }

    pub fn new(
        path: Option<PathBuf>,
        text: Loaded,
        folder: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let weak = cx.weak_entity();
        let windows = &mut cx.default_global::<open::Windows>().0;
        windows.retain(|(_, weak)| weak.upgrade().is_some());
        windows.push((window.window_handle(), weak));
        let mut this = Self {
            batch: false,
            navigation: Default::default(),
            project_search: Default::default(),
            reloaded: None,
            files: files::Panel::new(cx),
            preview: None,
            banner_focus: HashMap::new(),
            entries: Vec::new(),
            tree: open::Tree::default(),
            docs: Vec::new(),
            panes: BTreeMap::from([(0, Pane::new(0, window, cx))]),
            layout: Layout::Single,
            focused: 0,
            next_pane: 1,
            tab_width: px(0.),
            next: 1,
            sidebar: true,
            sidebar_width: 248.,
            generation: 0,
            zoom: 0.,
            save_error: None,
            open_notice: None,
            save_notice: None,
            deferred_opens: Vec::new(),
            deferred_focus: None,
            pending_notices: Default::default(),
            settings_reported: Default::default(),
            settings_revision: prefs(cx).settings_revision,
        };
        if let Some(folder) = folder {
            this.expand(folder, true, window, cx);
        }
        this.add(path, text, false, window, cx);
        let workspace = cx.weak_entity();
        window.on_window_should_close(cx, move |w, cx| {
            if let Some(view) = workspace.upgrade() {
                view.update(cx, |s, cx| s.close_request(save::Closing::Window, w, cx));
                false
            } else {
                true
            }
        });
        Self::start_monitor(window, cx);
        #[cfg(debug_assertions)]
        if let Some(file) = std::env::var_os("SECUREVAULT_UI_FIXTURE") {
            if let Some(path) = &mut this.docs[0].path
                && let Ok(cwd) = std::env::current_dir()
                && let Ok(relative) = path.strip_prefix(cwd)
            {
                *path = relative.to_owned();
            }
            let fixture: serde_json::Value =
                serde_json::from_slice(&std::fs::read(file).expect("fixture"))
                    .expect("fixture JSON");
            this.entries = fixture["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| Entry {
                    path: e["path"].as_str().unwrap().into(),
                    group_header: false,
                    expanded: e["expanded"].as_bool(),
                    size: e["size"].as_str().map(str::to_owned),
                })
                .collect();
            for tab in fixture["tabs"].as_array().unwrap() {
                this.add(
                    tab["path"].as_str().map(PathBuf::from),
                    Loaded {
                        text: tab["text"].as_str().unwrap_or_default().to_owned(),
                        ..Default::default()
                    },
                    false,
                    window,
                    cx,
                );
                this.panes
                    .get_mut(&0)
                    .unwrap()
                    .tabs
                    .last_mut()
                    .unwrap()
                    .preview = tab["preview"].as_bool().unwrap_or(false);
            }
            this.select(0, window, cx);
            let pane = this.docs[0].editor.read(cx).pane(0).clone();
            pane.update(cx, |state, cx| {
                let end = state.text().len();
                state.set_selected_range(end..end, cx);
                state.replace(fixture["append"].as_str().unwrap_or_default(), window, cx);
                let offset = fixture["cursor"].as_u64().unwrap() as usize;
                state.set_selected_range(offset..offset, cx);
            });
            if fixture["split"].as_bool() == Some(true) {
                this.toggle(Layout::Right, window, cx);
            }
            this.docs[0].alert.disk = match fixture["alert"].as_str() {
                Some("changed") => Some(Disk::Conflict),
                Some("deleted") => Some(Disk::Deleted),
                _ => None,
            };
        }
        cx.observe_window_appearance(window, |_, w, cx| {
            cx.global_mut::<Preferences>().dark = dark(w.appearance());
            let appearance = prefs(cx).appearance.clone();
            appearance.palette(prefs(cx).dark).apply(cx);
            cx.refresh_windows();
        })
        .detach();
        cx.observe_global_in::<Preferences>(window, move |this, w, cx| {
            let appearance = prefs(cx).appearance.clone();
            let palette = appearance.palette(prefs(cx).dark);
            let changed = this.settings_revision != prefs(cx).settings_revision;
            this.settings_revision = prefs(cx).settings_revision;
            for index in 0..this.docs.len() {
                if changed {
                    this.refresh_document_settings(index, w, cx);
                }
                let doc = &this.docs[index];
                doc.editor.update(cx, |s, cx| s.apply_palette(palette, cx));
            }
            this.show_settings_warnings(w, cx);
            cx.notify();
        })
        .detach();
        this
    }

    fn modal_open(&self) -> bool {
        self.navigation.is_open()
            || self.save_error.is_some()
            || self.open_notice.is_some()
            || self.save_notice.is_some()
    }

    fn set_mode(&mut self, choice: Choice, w: &mut Window, cx: &mut Context<Self>) {
        let mut appearance = prefs(cx).appearance.clone();
        if appearance.select(choice).is_err() || !save_appearance(appearance, cx) {
            self.save_error = Some(settings::DialogFocus::open(w, cx));
            cx.notify();
        }
    }

    fn close_error(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut focus) = self.save_error.take() {
            focus.restore(w, cx);
            self.show_next_notice(w, cx);
            cx.notify();
        }
    }

    fn show_standalone_file(&mut self, path: &std::path::Path) {
        if self.entries.iter().any(|entry| entry.path == path) {
            return;
        }
        let row = Entry {
            path: path.to_owned(),
            group_header: false,
            expanded: None,
            size: None,
        };
        if let Some(folder) = path.parent().filter(|p| p.file_name().is_some()) {
            if let Some(index) = self.entries.iter().rposition(|entry| {
                entry.path == folder
                    || (entry.expanded.is_none() && entry.path.parent() == Some(folder))
            }) {
                self.entries.insert(index + 1, row);
                return;
            }
            self.entries.push(Entry {
                path: folder.to_owned(),
                group_header: true,
                expanded: Some(true),
                size: None,
            });
        }
        self.entries.push(row);
    }

    fn add(
        &mut self,
        path: Option<PathBuf>,
        Loaded { text, id, binding }: Loaded,
        preview: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 単独ファイルを開いても、親フォルダー全体を検索対象にしない。
        // Không mở rộng phạm vi tìm kiếm tới thư mục cha khi mở từng tệp lẻ.
        if self.tree.roots.is_empty()
            && let Some(path) = &path
        {
            self.show_standalone_file(path);
        }
        let (kind, token) = path
            .as_ref()
            .map(|p| file_type(&p.to_string_lossy()))
            .unwrap_or(("FilePen", "muted_foreground"));
        let binding = if path.is_none() && !binding.file.dirty() {
            save::Binding::untitled(&prefs(cx).editor)
        } else {
            binding
        };
        binding
            .file
            .set_settings_store(prefs(cx).settings_store.clone());
        let settings_root = self.settings_root(path.as_deref());
        let language = securevault::appearance::syntax_language(path.as_deref());
        let settings = securevault::settings::EditorSettings::defaults(language);
        let eol = if binding.file.newline() == securevault::local::Newline::CrLf {
            "crlf"
        } else {
            "lf"
        };
        let wrap = settings.wrap;
        // Editorの生成自体がフォーカスを移すため、表示中モーダルの対象を保持する。
        // Constructor editor tự chuyển focus, nên giữ lại đích của hộp đang mở.
        let modal_focus = self.modal_open().then(|| w.focused(cx)).flatten();
        let editor = cx.new(|cx| SplitEditor::single(text, w, cx));
        if let Some(focus) = modal_focus {
            w.focus(&focus, cx);
        }
        let appearance = prefs(cx).appearance.clone();
        let palette = appearance.palette(prefs(cx).dark);
        editor.update(cx, |doc, cx| {
            doc.apply_palette(palette, cx);
        });
        cx.observe(&editor, |s, editor, cx| {
            if let Some(doc) = s.docs.iter_mut().find(|d| d.editor == editor) {
                doc.edited(cx);
            }
            // 編集を取り消しても、確定したタブをプレビューに戻さない。
            // Hoàn tác nội dung không đưa tab đã chỉnh sửa về chế độ xem nhanh.
            if editor.read(cx).dirty()
                && let Some(index) = s.docs.iter().position(|d| d.editor == editor)
                && !s.docs[index].pinned
            {
                s.docs[index].pinned = true;
                for tab in s
                    .panes
                    .values_mut()
                    .flat_map(|p| &mut p.tabs)
                    .filter(|t| t.doc == index)
                {
                    tab.preview = false;
                }
            }
            cx.notify();
        })
        .detach();
        let number = self.next;
        if path.is_none() {
            self.next += 1;
        }
        self.docs.push(Document {
            syntax_override: None,
            binding,
            alert: banner::Alert::default(),
            autosave_failed: false,
            editor,
            path,
            id,
            number,
            kind,
            token,
            eol,
            wrap,
            whitespace: settings.whitespace,
            selection_only: settings.selection_only,
            settings,
            settings_root,
            settings_warnings: Vec::new(),
            pinned: false,
        });
        self.activate(self.docs.len() - 1, self.focused, preview, w, cx);
    }

    fn new_file(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.generation += 1;
        self.add(None, Loaded::default(), false, w, cx);
    }

    fn click_document(
        &mut self,
        index: usize,
        event: &ClickEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.generation += 1;
        self.activate(index, self.focused, event.click_count() == 1, w, cx);
    }

    fn set_fold(&self, fold: bool, cx: &mut Context<Self>) {
        if self.search_selected(self.focused) {
            return;
        }
        let tab = self.current();
        let state = self.docs[tab.doc].editor.read(cx).pane(tab.view).clone();
        state.update(cx, |s, cx| {
            let line = s.cursor_position().line as usize;
            if let Some(start) = s
                .fold_candidates()
                .iter()
                .filter(|f| {
                    f.start_line <= line
                        && line < f.end_line
                        && s.display_map().is_folded_at(f.start_line) != fold
                })
                .map(|f| f.start_line)
                .max()
            {
                s.set_folded(start, fold, cx);
            }
        });
    }

    fn edit(&mut self, cmd: Command, w: &mut Window, cx: &mut Context<Self>) {
        if self.search_selected(self.focused) {
            return;
        }
        let tab = self.current();
        let doc = &self.docs[tab.doc];
        doc.editor
            .update(cx, |s, cx| s.command(tab.view, cmd, doc.token, w, cx));
    }

    fn zoom(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.zoom = if delta == 0. {
            0.
        } else {
            (self.zoom + delta).max(-7.)
        };
        cx.notify();
    }

    fn select(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.generation += 1;
        self.activate(index, self.focused, false, w, cx);
    }

    fn title(&self, w: &Window, cx: &Context<Self>) -> Div {
        let p = palette(cx);
        let bar = component::TitleBar::new()
            .h(px(38.))
            .pl(px(if cfg!(target_os = "macos") { 88. } else { 12. }))
            .pr(px(if cfg!(target_os = "macos") { 10. } else { 0. }))
            .bg(p.color("title_bar"))
            .on_close_window(cx.listener(|s, _, w, cx| {
                s.close_request(save::Closing::Window, w, cx);
            }))
            .child(
                tool("toggle_sidebar", "PanelLeft", 24., false, cx)
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.sidebar = !s.sidebar;
                        cx.notify();
                    })),
            )
            .child(
                tool("settings", "Settings", 24., false, cx)
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(|_, _, cx| settings::open(cx)),
            );
        let server_title =
            cfg!(target_os = "linux") && matches!(w.window_decorations(), Decorations::Server);
        div()
            .relative()
            .flex_shrink_0()
            .child(bar)
            .when(!server_title, |outer| {
                outer.child(
                    row()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .justify_center()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.color("foreground"))
                        .child(tr(cx, "app_name")),
                )
            })
    }

    fn sidebar(&self, cx: &Context<Self>) -> Div {
        struct ResizeSidebar;
        const MIN_WIDTH: f32 = 180.;
        const MAX_WIDTH: f32 = 420.;

        let p = palette(cx);
        let hover = p.color("sidebar_hover");
        let handle_highlight = p.color("sidebar_resize");
        let mut tree = col()
            .id("tree")
            .track_focus(&self.files.focus)
            .key_context("ProjectPanel")
            .on_key_down(cx.listener(Self::tree_key))
            .role(Role::Tree)
            .flex_1()
            .min_h_0()
            .text_size(px(13.))
            .line_height(px(16.))
            .overflow_y_scroll()
            .px(px(6.))
            .gap(px(1.));
        let mut root: Option<&std::path::Path> = None;
        for (i, entry) in self.visible_entries() {
            let folder = entry.expanded;
            let doc = self
                .docs
                .iter()
                .position(|d| d.path.as_ref() == Some(&entry.path));
            let label = entry
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let (glyph, token) = if let Some(expanded) = folder {
                (
                    if expanded { "FolderOpen" } else { "Folder" },
                    "muted_foreground",
                )
            } else {
                file_type(&label)
            };
            let depth = match root.and_then(|dir| entry.path.strip_prefix(dir).ok()) {
                Some(relative) => relative.components().count(),
                None => {
                    root = folder.map(|_| entry.path.as_path());
                    0
                }
            };
            let selected = if self.tree.selection.is_empty() {
                doc == Some(self.current().doc)
            } else {
                self.tree.selection.contains(&entry.path)
            };
            let item = row()
                .id(("file", i))
                .role(Role::TreeItem)
                .aria_level(depth + 1)
                .aria_selected(selected)
                .when_some(folder, |d, open| d.aria_expanded(open))
                .h(px(24.))
                .flex_shrink_0()
                .pl(px(8. + 14. * depth as f32))
                .pr(px(10.))
                .gap(px(5.))
                .rounded(px(5.))
                .when(!selected, |d| d.hover(move |s| s.bg(hover)))
                .when(selected, |d| d.bg(p.color("sidebar_selected")))
                .child(if let Some(open) = folder {
                    icon(
                        if open { "ChevronDown" } else { "ChevronRight" },
                        12.,
                        p.color("muted_foreground"),
                    )
                    .into_any_element()
                } else {
                    div().w(px(12.)).flex_shrink_0().into_any_element()
                })
                .child(icon(glyph, 14., p.color(token)))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when_some(entry.size.clone(), |d, size| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .line_height(px(13.))
                            .text_size(px(11.))
                            .text_color(p.color("muted_foreground"))
                            .child(size),
                    )
                })
                .when(doc.is_some_and(|i| self.docs[i].dirty(cx)), |d| {
                    d.aria_description(tr(cx, "st_unsaved")).child(
                        div()
                            .flex_shrink_0()
                            .rounded_full()
                            .size(px(7.))
                            .bg(p.color("foreground")),
                    )
                });
            let target = entry.path.clone();
            let menu_target = target.clone();
            let owner = cx.weak_entity();
            let item = item.on_drop(cx.listener(move |s, paths: &ExternalPaths, w, cx| {
                s.import_entries(paths.paths().to_vec(), target.clone(), w, cx);
            }));
            tree = tree.child(
                item.cursor_pointer()
                    .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                        if s.select_tree(i, event, w, cx) {
                            return;
                        }
                        if event.modifiers().platform || event.modifiers().control {
                            let selection = &mut s.tree.selection;
                            if selection.is_empty()
                                && let Some(path) = &s.docs[s.panes[&s.focused].tab().doc].path
                            {
                                selection.insert(path.clone());
                            }
                            let path = &s.entries[i].path;
                            if !selection.remove(path) {
                                selection.insert(path.clone());
                            }
                            cx.notify();
                            return;
                        }
                        s.tree.selection.clear();
                        s.tree.selection.insert(s.entries[i].path.clone());
                        if let Some(index) = doc {
                            s.click_document(index, event, w, cx);
                        } else if folder.is_some() {
                            s.folder(i, w, cx);
                        } else {
                            s.open_paths(
                                vec![s.entries[i].path.clone()],
                                event.click_count() == 1,
                                w,
                                cx,
                            );
                        }
                    }))
                    .context_menu(move |menu, _, cx| files::menu(menu, &owner, &menu_target, cx)),
            );
        }
        col()
            .relative()
            .w(px(self.sidebar_width))
            .flex_shrink_0()
            .bg(p.color("sidebar_surface"))
            .text_color(p.color("sidebar_foreground"))
            .border_r_1()
            .border_color(p.color("sidebar_divider"))
            .child(
                row()
                    .h(px(30.))
                    .flex_shrink_0()
                    .pl(px(14.))
                    .pr(px(8.))
                    .justify_end()
                    .gap(px(2.))
                    .child(
                        tool("new_file", "FilePlus", 20., false, cx)
                            .on_click(cx.listener(|s, _, w, cx| s.new_entry(false, w, cx))),
                    )
                    .children(
                        [
                            ("new_folder", "FolderPlus"),
                            ("import", "Import"),
                            ("more", "Ellipsis"),
                        ]
                        .map(|(id, glyph)| {
                            tool(id, glyph, 20., false, cx)
                                .on_click(cx.listener(move |s, _, w, cx| s.tree_tool(id, w, cx)))
                        }),
                    ),
            )
            .children(self.entry_input(cx))
            .child(tree)
            .child(
                row()
                    .h(px(41.))
                    .flex_shrink_0()
                    .pt(px(10.))
                    .pb(px(8.))
                    .border_t_1()
                    .border_color(p.color("sidebar_divider"))
                    .justify_end()
                    .pr(px(10.))
                    .child(help_tip::HelpButton),
            )
            .child(
                div()
                    .id("sidebar_resize")
                    .absolute()
                    .top_0()
                    .right(px(-1.))
                    .w(px(4.))
                    .h_full()
                    .cursor_col_resize()
                    .role(Role::Splitter)
                    .aria_orientation(Orientation::Vertical)
                    .aria_min_numeric_value(MIN_WIDTH.into())
                    .aria_max_numeric_value(MAX_WIDTH.into())
                    .aria_numeric_value(self.sidebar_width.into())
                    .focusable()
                    .tab_stop(true)
                    .hover(move |s| s.bg(handle_highlight))
                    .focus_visible(move |s| s.bg(handle_highlight))
                    .on_drag(ResizeSidebar, |_, _, _, cx| cx.new(|_| Empty))
                    .on_drag_move(cx.listener(|s, e: &DragMoveEvent<ResizeSidebar>, _, cx| {
                        let width = e.event.position.x.as_f32().clamp(MIN_WIDTH, MAX_WIDTH);
                        if width != s.sidebar_width {
                            s.sidebar_width = width;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(|s, e: &ClickEvent, _, cx| {
                        if e.click_count() == 2 {
                            s.sidebar_width = 248.;
                            cx.notify();
                        }
                    })),
            )
    }

    fn tabs(&self, id: usize, window: &Window, cx: &Context<Self>) -> Div {
        let p = palette(cx);
        let border = p.color("border");
        let hover = p.color("list_hover");
        let pane = &self.panes[&id];
        let tabs = pane.tabs.iter().enumerate().map(|(i, tab)| {
            let doc = &self.docs[tab.doc];
            let index = tab.doc;
            let active = i == pane.selected && !self.search_selected(id);
            let dirty = doc.dirty(cx);
            let name = SharedString::from(self.display_name(index, cx));
            let mut run = window.text_style().to_run(name.len());
            if tab.preview {
                run.font.style = FontStyle::Italic;
            }
            // タブごとの切り上げを避け、境界まで小数幅を保つ。
            // Giữ độ rộng phân số để không cộng dồn sai số làm tròn lên ở từng tab.
            let width = window
                .text_system()
                .layout_line(name.clone(), px(12.), &[run], None)
                .width;
            row()
                .id(("tab", i))
                .role(Role::Tab)
                .aria_selected(active)
                .h_full()
                .flex_shrink_0()
                .pl(px(12.))
                .pr(px(6.))
                .gap(px(6.))
                .border_r_1()
                .border_color(border)
                .text_size(px(12.))
                .line_height(px(15.))
                .whitespace_nowrap()
                .cursor_pointer()
                .bg(p.color(if active { "tab_active" } else { "tab" }))
                .text_color(p.color(if active {
                    "tab_active_foreground"
                } else {
                    "tab_foreground"
                }))
                .when(active, |d| {
                    d.relative().child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(2.))
                            .bg(p.color("primary")),
                    )
                })
                .when(!active, |d| d.border_b_1().hover(move |s| s.bg(hover)))
                .child(icon(doc.kind, 13., p.color(doc.token)))
                .child(
                    div()
                        .w(width)
                        .when(tab.preview, |d| d.italic())
                        // 選択中のタブだけ下罫線がなく、Retina で半ポイントずれる。
                        // Chỉ tab đang chọn không có viền dưới nên lệch nửa điểm trên Retina.
                        .when(
                            cfg!(target_os = "macos") && active && window.scale_factor() == 2.,
                            |d| d.relative().top(px(0.5)),
                        )
                        .child(name),
                )
                .when(dirty, |d| {
                    d.aria_description(tr(cx, "st_unsaved")).child(
                        div()
                            .flex_shrink_0()
                            .mx(px(4.))
                            .size(px(8.))
                            .rounded_full()
                            .bg(p.color("foreground")),
                    )
                })
                .when(!dirty, |d| {
                    d.child(
                        row()
                            .id(("close_tab", i))
                            .role(Role::Button)
                            .aria_label(tr(cx, "close_tab"))
                            .flex_shrink_0()
                            .rounded(px(6.))
                            .hover(move |s| s.bg(hover))
                            .size(px(20.))
                            .justify_center()
                            .child(icon("Close", 14., p.color("muted_foreground")))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                cx.stop_propagation();
                                s.close_tab(id, i, w, cx);
                            })),
                    )
                })
                .on_drag(DragTab(id, doc.editor.entity_id()), |_, _, _, cx| {
                    cx.new(|_| Empty)
                })
                .on_drop(
                    cx.listener(move |s, drag: &DragTab, w, cx| s.move_tab(drag, id, i, w, cx)),
                )
                .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                    s.focused = id;
                    s.click_document(index, event, w, cx)
                }))
        });
        row()
            .h(px(36.))
            .flex_shrink_0()
            .bg(p.color("tab_bar"))
            .child(
                row()
                    .id("tabs")
                    .role(Role::TabList)
                    .h_full()
                    .min_w_0()
                    .overflow_x_scroll()
                    .track_scroll(&pane.scroll)
                    .children(tabs)
                    .children(self.search_tab(id, cx)),
            )
            .child(self.pane_tools(id, cx))
    }

    fn pane_tools(&self, id: usize, cx: &Context<Self>) -> Div {
        let split = self.layout == Layout::Right;
        let preview = matches!(self.layout, Layout::Preview(_));
        let enabled = preview || self.docs[self.panes[&id].tab().doc].syntax() == "markdown";
        row()
            .flex_grow_1()
            .flex_shrink_0()
            .h_full()
            .justify_end()
            .border_b_1()
            .border_color(palette(cx).color("border"))
            .px(px(8.))
            .gap(px(2.))
            .child(
                tool("split_right", "Columns2", 24., split, cx)
                    .aria_toggled(split.into())
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.focused = id;
                        s.toggle(Layout::Right, w, cx)
                    })),
            )
            .map(|bar| {
                if enabled {
                    bar.child(
                        tool("toggle_preview", "BookOpen", 24., preview, cx)
                            .aria_toggled(preview.into())
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.focused = id;
                                s.toggle_preview(w, cx)
                            })),
                    )
                } else {
                    bar.child(
                        row()
                            .id("toggle_preview")
                            .size(px(24.))
                            .justify_center()
                            .role(Role::Button)
                            .aria_label(tr(cx, "toggle_preview"))
                            .a11y_synthetic_children(|tree| tree.parent_node().set_disabled())
                            .opacity(0.4)
                            .child(icon("BookOpen", 14., palette(cx).color("muted_foreground"))),
                    )
                }
            })
    }

    fn status(&self, cx: &Context<Self>) -> Div {
        let tab = self.current();
        let doc = &self.docs[tab.doc];
        let p = palette(cx);
        let autosave = if !prefs(cx).autosave {
            "st_autosave_off"
        } else if doc.alert.disk.is_some() {
            "p04_st_autosave_paused"
        } else if doc.autosave_failed {
            "p04_st_autosave_failed"
        } else {
            "p04_st_autosave_on"
        };
        let separator = || div().w(px(1.)).h(px(12.)).bg(p.color("border"));
        let bar = row()
            .h(px(26.))
            .flex_shrink_0()
            .pt(px(1.))
            .px(px(12.))
            .gap(px(10.))
            .border_t_1()
            .border_color(p.color("border"))
            .bg(p.color("status_bar"))
            .text_size(px(11.))
            .line_height(px(13.))
            .whitespace_nowrap()
            .text_color(p.color("muted_foreground"))
            .child(env!("CARGO_PKG_VERSION"))
            .child(separator())
            .child(tr(cx, autosave).replace("{fileName}", &self.display_name(tab.doc, cx)))
            .children(self.navigation.status(cx))
            .when_some(self.reloaded.as_ref(), |d, (file, _)| {
                d.child(separator())
                    .child(tr(cx, "p04_st_reloaded").replace("{fileName}", file))
            });
        if self.search_selected(self.focused) {
            return bar.children(self.project_search_notice(cx));
        }

        let pos = doc
            .editor
            .read(cx)
            .pane(tab.view)
            .read(cx)
            .cursor_position();
        let location = tr(cx, "st_ln")
            .replace("{line}", &(pos.line + 1).to_string())
            .replace("{column}", &(pos.character + 1).to_string());
        let dirty = doc.dirty(cx);
        bar.child(spacer())
            .child(location)
            .child(separator())
            .child(
                div()
                    .id("encoding")
                    .child(doc.binding.encoding_label(cx))
                    .when(doc.path.is_some(), |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(|s, _, w, cx| s.choose_encoding(w, cx)))
                    }),
            )
            .child(separator())
            .child(tr(cx, doc.eol))
            .child(separator())
            .child(
                div()
                    .id("syntax-language")
                    .cursor_pointer()
                    .child(syntax_labels(cx)[doc.syntax_index()])
                    .on_click(cx.listener(|s, _, w, cx| s.choose_syntax(w, cx))),
            )
            .child(separator())
            .child(
                row()
                    .gap(px(5.))
                    .child(div().size(px(6.)).rounded_full().bg(p.color(if dirty {
                        "warning"
                    } else {
                        "success"
                    })))
                    .child(tr(
                        cx,
                        if doc.alert.busy.is_some() {
                            "p04_st_saving"
                        } else if dirty {
                            "st_unsaved"
                        } else {
                            "st_saved"
                        },
                    )),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.track_navigation(cx);
        self.check_project_search(w, cx);
        let width =
            w.viewport_size().width - px(if self.sidebar { self.sidebar_width } else { 0. });
        if self.tab_width != width {
            self.tab_width = width;
            for pane in self.panes.values() {
                pane.scroll.scroll_to_item(pane.selected);
            }
        }
        self.banner_focus
            .retain(|id, _| self.panes.contains_key(id));
        for id in self.panes.keys() {
            self.banner_focus
                .entry(*id)
                .or_insert_with(|| (0..3).map(|_| cx.focus_handle().tab_stop(true)).collect());
        }
        self.sync_preview(cx);
        let p = palette(cx);
        let panes = self.render_panes(w, cx);
        col()
            .key_context("Workspace")
            .size_full()
            .overflow_hidden()
            .text_size(px(13.))
            .text_color(p.color("foreground"))
            .when(!self.modal_open(), |root| {
                let root = self.bind_tree(root, w, cx);
                self.bind_navigation(root, w, cx)
                    .when_some(
                        self.current()
                            .find
                            .as_ref()
                            .filter(|_| !self.search_selected(self.focused)),
                        find::FindBar::bind,
                    )
                    .on_action(
                        cx.listener(|s, _: &ProjectSearch, w, cx| s.open_project_search(w, cx)),
                    )
                    .on_action(
                        cx.listener(|s, _: &FocusBanner, w, cx| s.focus_banner(s.focused, w, cx)),
                    )
                    .on_action(cx.listener(|s, _: &ReopenWithEncoding, w, cx| {
                        if !s.search_selected(s.focused) {
                            s.choose_encoding(w, cx)
                        }
                    }))
                    .on_action(cx.listener(|s, _: &Save, w, cx| s.run_save(Operation::Save, w, cx)))
                    .on_action(cx.listener(|s, _: &SaveAs, w, cx| s.run_save(Operation::As, w, cx)))
                    .on_action(cx.listener(|s, _: &ReloadFromDisk, w, cx| {
                        s.run_save(Operation::Reload, w, cx)
                    }))
                    .on_action(cx.listener(|s, _: &OverwriteOnDisk, w, cx| {
                        s.run_save(Operation::Overwrite, w, cx)
                    }))
                    .on_action(
                        cx.listener(|s, _: &Recreate, w, cx| {
                            s.run_save(Operation::Recreate, w, cx)
                        }),
                    )
                    .on_action(cx.listener(|s, _: &SaveAll, w, cx| {
                        s.close_request(save::Closing::SaveAll, w, cx)
                    }))
                    .on_action(cx.listener(|s, _: &CloseWindow, w, cx| {
                        s.close_request(save::Closing::Window, w, cx)
                    }))
                    .on_action(
                        cx.listener(|s, _: &Quit, w, cx| {
                            s.close_request(save::Closing::Quit, w, cx)
                        }),
                    )
                    .on_action(cx.listener(|s, _: &OpenFind, w, cx| {
                        s.with_find(w, cx, |b, w, cx| b.show(false, w, cx))
                    }))
                    .on_action(cx.listener(|s, _: &OpenReplace, w, cx| {
                        s.with_find(w, cx, |b, w, cx| b.show(true, w, cx))
                    }))
                    .on_action(cx.listener(|s, _: &OpenFindInSelection, w, cx| {
                        s.with_find(w, cx, find::FindBar::show_selection)
                    }))
                    .on_action(cx.listener(|s, _: &UseSelectionForFind, w, cx| {
                        s.with_find(w, cx, find::FindBar::use_selection)
                    }))
                    .on_action(cx.listener(|s, _: &NextTab, w, cx| s.cycle_tab(1, w, cx)))
                    .on_action(cx.listener(|s, _: &PreviousTab, w, cx| s.cycle_tab(-1, w, cx)))
                    .on_action(cx.listener(|s, _: &ToggleWhitespace, w, cx| {
                        let index = s.current().doc;
                        let doc = &mut s.docs[index];
                        doc.whitespace = !doc.whitespace;
                        doc.selection_only = false;
                        doc.editor.update(cx, |editor, cx| {
                            for (_, pane) in editor.views() {
                                pane.update(cx, |state, cx| {
                                    state.set_show_whitespaces(doc.whitespace, w, cx)
                                });
                            }
                        });
                    }))
                    .on_action(cx.listener(|s, _: &ToggleSidebar, _, cx| {
                        s.sidebar = !s.sidebar;
                        cx.notify();
                    }))
                    .on_action(
                        cx.listener(|s, _: &SplitRight, w, cx| s.toggle(Layout::Right, w, cx)),
                    )
                    .on_action(cx.listener(|s, _: &SplitDown, w, cx| s.toggle(Layout::Down, w, cx)))
                    .on_action(cx.listener(|s, _: &OpenPath, w, cx| s.pick(false, w, cx)))
                    .on_action(cx.listener(|s, _: &OpenFolder, w, cx| s.pick(true, w, cx)))
                    .on_action(cx.listener(|s, _: &CloseTab, w, cx| {
                        if !s.close_project_search(w, cx) {
                            s.close_tab(s.focused, s.panes[&s.focused].selected, w, cx);
                        }
                    }))
                    .on_action(cx.listener(|s, _: &PreviewMarkdown, w, cx| {
                        if !s.search_selected(s.focused) {
                            s.toggle_preview(w, cx)
                        }
                    }))
                    .on_action(cx.listener(|s, _: &Fold, _, cx| s.set_fold(true, cx)))
                    .on_action(cx.listener(|s, _: &UnfoldLines, _, cx| s.set_fold(false, cx)))
                    .on_action(cx.listener(|_, _: &Help, w, cx| help::open(false, w, cx)))
                    .on_action(cx.listener(|_, _: &HelpKeys, w, cx| help::open(true, w, cx)))
                    .on_action(cx.listener(|s, _: &NewFile, w, cx| {
                        if s.files.focus.is_focused(w) {
                            s.new_entry(false, w, cx)
                        } else {
                            s.new_file(w, cx)
                        }
                    }))
                    .on_action(
                        cx.listener(|s, _: &SelectLine, w, cx| s.edit(Command::SelectLine, w, cx)),
                    )
                    .on_action(
                        cx.listener(|s, _: &NextOccurrence, w, cx| s.edit(Command::Next, w, cx)),
                    )
                    .on_action(cx.listener(|s, _: &PreviousOccurrence, w, cx| {
                        s.edit(Command::Previous, w, cx)
                    }))
                    .on_action(
                        cx.listener(|s, _: &DeleteLines, w, cx| s.edit(Command::Delete, w, cx)),
                    )
                    .on_action(
                        cx.listener(|s, _: &MoveLinesUp, w, cx| s.edit(Command::MoveUp, w, cx)),
                    )
                    .on_action(
                        cx.listener(|s, _: &MoveLinesDown, w, cx| s.edit(Command::MoveDown, w, cx)),
                    )
                    .on_action(cx.listener(|s, _: &DuplicateLinesUp, w, cx| {
                        s.edit(Command::DuplicateUp, w, cx)
                    }))
                    .on_action(cx.listener(|s, _: &DuplicateLinesDown, w, cx| {
                        s.edit(Command::DuplicateDown, w, cx)
                    }))
                    .on_action(
                        cx.listener(|s, _: &ToggleComment, w, cx| s.edit(Command::Comment, w, cx)),
                    )
                    .on_action(cx.listener(|s, _: &ZoomIn, _, cx| s.zoom(1., cx)))
                    .on_action(cx.listener(|s, _: &ZoomOut, _, cx| s.zoom(-1., cx)))
                    .on_action(cx.listener(|s, _: &ResetZoom, _, cx| s.zoom(0., cx)))
                    .on_action(cx.listener(|s, _: &ToggleWrap, w, cx| {
                        let index = s.current().doc;
                        let doc = &mut s.docs[index];
                        doc.wrap = !doc.wrap;
                        doc.editor.update(cx, |editor, cx| {
                            for (_, pane) in editor.views() {
                                pane.update(cx, |state, cx| state.set_soft_wrap(doc.wrap, w, cx));
                            }
                        });
                    }))
                    .on_action(
                        cx.listener(|s, _: &SystemMode, w, cx| s.set_mode(Choice::System, w, cx)),
                    )
                    .on_action(
                        cx.listener(|s, _: &LightMode, w, cx| s.set_mode(Choice::Light, w, cx)),
                    )
                    .on_action(
                        cx.listener(|s, _: &DarkMode, w, cx| s.set_mode(Choice::Dark, w, cx)),
                    )
            })
            .child(self.title(w, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(self.sidebar, |d| d.child(self.sidebar(cx)))
                    .child(
                        col()
                            .min_w_0()
                            .flex_1()
                            .bg(p.color("editor_background"))
                            .child(panes),
                    ),
            )
            .child(self.status(cx))
            .children(self.render_navigation(w, cx))
            .when_some(self.save_notice.as_ref(), |root, notice| {
                root.on_action(|_: &OpenSettings, _, cx| cx.stop_propagation())
                    .child(notice.render(w, cx))
            })
            .when_some(self.open_notice.as_ref(), |root, notice| {
                root.on_action(|_: &OpenSettings, _, cx| cx.stop_propagation())
                    .child(notice.render(w, cx))
            })
            .when_some(self.save_error.as_ref(), |root, focus| {
                root.on_action(|_: &OpenSettings, _, cx| cx.stop_propagation())
                    .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                        if e.keystroke.key == "escape" {
                            s.close_error(w, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(focus.save_error(w, cx, cx.listener(|s, _, w, cx| s.close_error(w, cx))))
            })
    }
}
