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
actions!(editor, [ReopenWithEncoding]);
mod find;
mod groups;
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
    eol: &'static str,
    wrap: bool,
    whitespace: bool,
    pinned: bool,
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

impl Document {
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
    expanded: Option<bool>,
    size: Option<String>,
}

pub struct Workspace {
    batch: bool,
    banner_focus: HashMap<usize, Vec<FocusHandle>>,
    reloaded: Option<(String, std::time::Instant)>,
    entries: Vec<Entry>,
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
}

impl Workspace {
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
            reloaded: None,
            banner_focus: HashMap::new(),
            entries: Vec::new(),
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
        };
        if let Some(folder) = folder {
            this.expand(folder, true, window, cx);
        }
        if let Some(path) = &path {
            if let Some(folder) = path.parent().filter(|p| p.file_name().is_some()) {
                this.entries.push(Entry {
                    path: folder.to_owned(),
                    expanded: Some(true),
                    size: None,
                });
            }
            this.entries.push(Entry {
                path: path.clone(),
                expanded: None,
                size: None,
            });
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
        cx.observe_global::<Preferences>(|this, cx| {
            let appearance = prefs(cx).appearance.clone();
            let palette = appearance.palette(prefs(cx).dark);
            for doc in &this.docs {
                doc.editor.update(cx, |s, cx| s.apply_palette(palette, cx));
            }
            cx.notify();
        })
        .detach();
        this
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
            cx.notify();
        }
    }

    fn add(
        &mut self,
        path: Option<PathBuf>,
        Loaded { text, id, binding }: Loaded,
        preview: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (kind, token) = path
            .as_ref()
            .map(|p| file_type(&p.to_string_lossy()))
            .unwrap_or(("FilePen", "muted_foreground"));
        let eol = if text.contains("\r\n") { "crlf" } else { "lf" };
        let wrap = matches!(token, "ft_md" | "ft_default" | "muted_foreground");
        binding.file.set_language(token.to_owned());
        let editor = cx.new(|cx| SplitEditor::single(text, w, cx));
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
            whitespace: false,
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

    fn edit(&mut self, cmd: Command, w: &mut Window, cx: &mut Context<Self>) {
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

    fn title(&self, cx: &Context<Self>) -> Div {
        let p = palette(cx);
        row()
            .h(px(38.))
            .flex_shrink_0()
            .pl(px(if cfg!(target_os = "macos") { 88. } else { 12. }))
            .pr(px(10.))
            .bg(p.color("title_bar"))
            .child(
                tool("toggle_sidebar", "PanelLeft", 24., false, cx).on_click(cx.listener(
                    |s, _, _, cx| {
                        s.sidebar = !s.sidebar;
                        cx.notify();
                    },
                )),
            )
            .child(
                spacer()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                tool("settings", "Settings", 24., false, cx)
                    .on_click(|_, _, cx| settings::open(cx)),
            )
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
            .role(Role::Tree)
            .flex_1()
            .min_h_0()
            .text_size(px(13.))
            .line_height(px(16.))
            .overflow_y_scroll()
            .px(px(6.))
            .gap(px(1.));
        let mut root: Option<&std::path::Path> = None;
        let mut collapsed: Option<&std::path::Path> = None;
        for (i, entry) in self.entries.iter().enumerate() {
            if collapsed.is_some_and(|parent| entry.path.starts_with(parent)) {
                continue;
            }
            let folder = entry.expanded;
            collapsed = if folder == Some(false) {
                Some(&entry.path)
            } else {
                None
            };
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
            let selected = doc == Some(self.current().doc);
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
            tree = tree.child(item.cursor_pointer().on_click(cx.listener(
                move |s, event: &ClickEvent, w, cx| {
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
                },
            )));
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
                            .on_click(cx.listener(|s, _, w, cx| s.new_file(w, cx))),
                    )
                    .children(
                        [
                            ("new_folder", "FolderPlus"),
                            ("import", "Import"),
                            ("more", "Ellipsis"),
                        ]
                        .map(|(id, glyph)| tool(id, glyph, 20., false, cx).cursor_default()),
                    ),
            )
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
            let active = i == pane.selected;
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
                    .children(tabs),
            )
            .child(self.pane_tools(id, cx))
    }

    fn pane_tools(&self, id: usize, cx: &Context<Self>) -> Div {
        let split = self.layout == Layout::Right;
        let preview = matches!(self.layout, Layout::Preview(_));
        let enabled = preview || self.docs[self.panes[&id].tab().doc].token == "ft_md";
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
        row()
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
            .child(tr(cx, autosave).replace("{fileName}", &self.display_name(tab.doc, cx)))
            .when_some(self.reloaded.as_ref(), |d, (file, _)| {
                d.child(separator())
                    .child(tr(cx, "p04_st_reloaded").replace("{fileName}", file))
            })
            .child(spacer())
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
            .child(tr(
                cx,
                match doc.token {
                    "ft_md" => "lang_markdown",
                    "ft_php" => "lang_php",
                    _ => "lang_plain",
                },
            ))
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
        let p = palette(cx);
        let panes = self.render_panes(w, cx);
        col()
            .size_full()
            .overflow_hidden()
            .text_size(px(13.))
            .text_color(p.color("foreground"))
            .when(self.save_error.is_none(), |root| {
                root.when_some(self.current().find.as_ref(), find::FindBar::bind)
                    .on_action(
                        cx.listener(|s, _: &FocusBanner, w, cx| s.focus_banner(s.focused, w, cx)),
                    )
                    .on_action(
                        cx.listener(|s, _: &ReopenWithEncoding, w, cx| s.choose_encoding(w, cx)),
                    )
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
                        s.close_tab(s.focused, s.panes[&s.focused].selected, w, cx);
                    }))
                    .on_action(cx.listener(|s, _: &PreviewMarkdown, w, cx| s.toggle_preview(w, cx)))
                    .on_action(cx.listener(|s, _: &NewFile, w, cx| s.new_file(w, cx)))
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
                    .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                        let m = e.keystroke.modifiers;
                        if !cfg!(target_os = "macos") && m.control && !m.alt && !m.platform {
                            match (e.keystroke.key.as_str(), m.shift) {
                                (",", false) => settings::open(cx),
                                ("b", false) => {
                                    s.sidebar = !s.sidebar;
                                    cx.notify();
                                }
                                ("v", true) if s.docs[s.current().doc].token == "ft_md" => {
                                    s.toggle_preview(w, cx)
                                }
                                _ => return,
                            }
                            cx.stop_propagation();
                        }
                    }))
            })
            .child(self.title(cx))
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
