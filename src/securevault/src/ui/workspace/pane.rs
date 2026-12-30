use super::*;
use gpui_kit::base::input::{Editor, EditorLineNumberRenderer, EditorState};
use gpui_kit::component::{
    Colorize, RopeExt, Theme,
    input::GutterStyle,
    text::{TextView, TextViewState, TextViewStyle},
};
mod preview;
pub(super) use preview::Preview;
mod whitespace;

const GUTTER: f32 = 44.;
const NUMBER_INSET: f32 = 10.;
const RULE: f32 = 1.;
const TEXT_INSET: f32 = 16.;

struct Numbers {
    style: GutterStyle,
    digits: usize,
}

impl EditorLineNumberRenderer for Numbers {
    fn measure_line_numbers(
        &self,
        count: usize,
        body: &TextStyle,
        window: &Window,
    ) -> (Pixels, Pixels) {
        // Kit の最小桁数ではなく、表示する番号に合わせて余白を広げる。
        // Chỉ mở rộng lề khi số dòng thực tế không còn vừa khung.
        let (width, _) = self
            .style
            .measure_line_numbers(count.min(self.digits), body, window);
        let lane = px(GUTTER - NUMBER_INSET - RULE);
        (width.max(lane), px(NUMBER_INSET + RULE + TEXT_INSET))
    }

    fn resolve_line_number_baseline_offset(&self, body: &TextStyle, window: &Window) -> Pixels {
        self.style.resolve_line_number_baseline_offset(body, window)
    }

    fn shape_line_number(
        &self,
        number: usize,
        active: bool,
        body: &TextStyle,
        window: &Window,
        cx: &App,
    ) -> ShapedLine {
        self.style
            .shape_line_number(number, active, body, window, cx)
    }
}

fn editor(
    state: &Entity<EditorState>,
    zoom: f32,
    selection_only: bool,
    settings: &securevault::settings::EditorSettings,
    window: &Window,
    cx: &App,
) -> Div {
    let zoom = (settings.font_size.unwrap_or(13.) + zoom).max(6.) - 13.;
    let p = palette(cx);
    let border = p.color("border");
    let digits = state.read(cx).text().lines_len().max(1).ilog10() as usize + 1;
    let input = Editor::new(state).with_line_number_renderer(Numbers {
        style: p.gutter_style(),
        digits,
    });
    let active = p.color("editor_active_line");
    // Retina では本文と行番号の基線だけが 1 デバイスピクセル低い。行背景は元のグリッドに残す。
    // Trên Retina, chữ và số dòng thấp hơn mẫu một pixel thiết bị. Giữ nền dòng trên lưới cũ.
    let baseline_shift = if cfg!(target_os = "macos") && window.scale_factor() == 2. {
        px(0.5)
    } else {
        px(0.)
    };
    let current = state.clone();
    let viewport = state.clone();
    let highlight = canvas(
        move |bounds, _, cx| {
            // Kit はフォーカス中のビューしか追従しないので、各ペインの縮小前の位置を使う。
            // Kit chỉ theo con trỏ ở view có focus nên dùng vị trí trước khi từng pane thu nhỏ.
            let state = viewport.read(cx);
            if let Some(old) = state.prepaint_caret_geometry() {
                let height = bounds.size.height - px(8.);
                let bottom = old.cursor_bounds().bottom() - old.input_bounds().top();
                if height > old.line_height()
                    && bottom > height
                    && bottom <= old.input_bounds().size.height
                {
                    let shift = bottom - height + px(8.);
                    let y = state.scroll_y_f64() - f64::from(f32::from(shift));
                    viewport.update(cx, |s, cx| s.set_scroll_y_f64(y, cx));
                }
            }
        },
        move |_, _, window, cx| {
            let state = current.read(cx);
            if let Some(mut row) = state.row_bounds(state.cursor_position().line as usize) {
                row.origin.y += baseline_shift;
                window.paint_quad(fill(row, active));
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full();
    let state = state.clone();
    // 折り返しやスクロールで罫線が動かないよう、配置済みの幅から描画位置を決める。
    // Dùng độ rộng sau bố cục để vạch ngăn không di chuyển khi cuộn hoặc ngắt dòng.
    let rule = canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            if selection_only {
                whitespace::paint(&state, zoom, window, cx);
            }
            let state = state.read(cx);
            let width = state.line_number_width();
            if width > px(0.) {
                let left = bounds.left() + width - px(TEXT_INSET + RULE);
                // Kit のガターには本文側の余白も含まれ、その部分だけ背景を補う。
                // Kit phủ nền cả phần đệm bên phải vạch nên cần nối lại màu dòng tại đó.
                if let Some(row) = state.row_bounds(state.cursor_position().line as usize) {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(left + px(RULE), row.top() + baseline_shift),
                            size(px(TEXT_INSET), row.size.height),
                        ),
                        active,
                    ));
                }
                window.paint_quad(fill(
                    Bounds::new(
                        point(left, bounds.top()),
                        size(px(RULE), bounds.size.height),
                    ),
                    border,
                ));
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full();
    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .text_color(p.color("editor_foreground"))
        .text_size(px(13. + zoom))
        .line_height(px(20. + zoom))
        .font_family(
            settings
                .font
                .clone()
                .map(SharedString::from)
                .unwrap_or_else(|| Theme::global(cx).mono_font_family.clone()),
        )
        .child(
            div().size_full().pt(px(8.)).child(
                div()
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .child(highlight)
                    .child(div().absolute().inset_0().top(-baseline_shift).child(input)),
            ),
        )
        .child(rule)
}

impl Workspace {
    pub(super) fn render_panes(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let (&first, pane) = self.panes.first_key_value().unwrap();
        let left = self.render_pane(first, pane.tab(), false, window, cx);
        let down = self.layout == Layout::Down;
        let right = match self.layout {
            Layout::Single => return left,
            Layout::Preview(source) => {
                let tab = pane
                    .tabs
                    .iter()
                    .find(|t| self.docs[t.doc].editor.entity_id() == source)
                    .unwrap();
                self.render_pane(first, tab, true, window, cx)
            }
            Layout::Right | Layout::Down => {
                let (&second, pane) = self.panes.last_key_value().unwrap();
                self.render_pane(second, pane.tab(), false, window, cx)
            }
        };
        let half = || col().flex_1().min_h_0().min_w_0().overflow_hidden();
        div()
            .flex()
            .size_full()
            .when(down, |d| d.flex_col())
            .child(half().child(left))
            .child(
                div()
                    .flex_shrink_0()
                    .bg(palette(cx).color("border"))
                    .map(|d| if down { d.h(px(1.)) } else { d.w(px(1.)) }),
            )
            .child(half().child(right))
            .into_any_element()
    }

    fn render_pane(
        &self,
        id: usize,
        tab: &groups::Tab,
        preview: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        if !preview && self.search_selected(id) {
            return self.search_pane(id, window, cx);
        }
        let pane = &self.panes[&id];
        let doc = &self.docs[tab.doc];
        let state = doc.editor.read(cx).pane(tab.view);
        let p = palette(cx);
        let parent = doc
            .path
            .as_ref()
            .and_then(|path| path.parent()?.file_name());
        let crumbs = row()
            .h(px(29.))
            .flex_shrink_0()
            .px(px(16.))
            .gap(px(4.))
            .text_size(px(12.))
            .border_b_1()
            .border_color(p.color("border"))
            .text_color(p.color("muted_foreground"))
            .when_some(parent, |d, name| {
                d.child(name.to_string_lossy().into_owned()).child(icon(
                    "ChevronRight",
                    12.,
                    p.color("muted_foreground"),
                ))
            })
            .child(doc.name(cx));
        let root = col().size_full().min_w_0().min_h_0().overflow_hidden();
        if !preview {
            let left = SplitEditor::surface(&doc.editor)
                .min_h_0()
                .overflow_hidden()
                .child(editor(
                    state,
                    self.zoom,
                    doc.selection_only,
                    &doc.settings,
                    window,
                    cx,
                ));
            return root
                .id(("pane", id))
                .track_focus(&pane.focus)
                .when(!self.modal_open(), |d| {
                    d.on_drop(cx.listener(move |s, paths: &ExternalPaths, w, cx| {
                        s.focused = id;
                        s.open_paths(paths.paths().to_vec(), false, w, cx);
                    }))
                })
                .child(self.tabs(id, window, cx))
                .child(crumbs)
                .children(tab.find.clone())
                .children(self.file_banner(id, tab.doc, window, cx))
                .child(left.flex_1())
                .into_any_element();
        }
        let muted = p.color("muted_foreground");
        let (glyph, title, body) = {
            let style = TextViewStyle::default()
                .paragraph_gap(rems(14. / f32::from(window.rem_size())))
                .heading_font_size(|level, base| match level {
                    1 => px(24.),
                    2 => px(18.),
                    _ => base,
                });
            let rendered = &self.preview.as_ref().unwrap().state;
            let hit = rendered.clone();
            let source = state.clone();
            let base = doc
                .path
                .as_deref()
                .and_then(std::path::Path::parent)
                .map(std::path::Path::to_owned);
            let images = base.clone();
            let warning = p.color("warning");
            let missing_image = std::sync::OnceLock::new();
            let owner = cx.weak_entity();
            let preview = col()
                .id("preview")
                .size_full()
                .overflow_hidden()
                .py(px(20.))
                .px(px(24.))
                .text_size(px(14.))
                .line_height(px(21.))
                .child(
                    TextView::new(rendered)
                        .scrollable(true)
                        .style(style)
                        .markdown_extensions(preview::extensions())
                        .on_link_click(move |url, _, w, cx| {
                            if let Some(path) = preview::local_path(base.as_deref(), url) {
                                let _ = owner
                                    .update(cx, |s, cx| s.open_paths(vec![path], false, w, cx));
                            }
                        })
                        .image_source(move |url| {
                            if let Some(path) = preview::local_path(images.as_deref(), url.as_ref())
                                .filter(|p| p.is_file())
                            {
                                return ImageSource::from(path);
                            }
                            // 単独の SVG はビューの文字色を継承しないため、テーマの警告色を埋め込む。
                            // SVG độc lập không kế thừa màu chữ của view nên cần gắn màu cảnh báo của theme.
                            let image = missing_image.get_or_init(|| {
                                let svg = std::str::from_utf8(icons::bytes("CircleAlert"))
                                    .expect("CircleAlert SVG")
                                    .replace("currentColor", &warning.to_hex());
                                std::sync::Arc::new(Image::from_bytes(
                                    ImageFormat::Svg,
                                    svg.into_bytes(),
                                ))
                            });
                            ImageSource::Image(image.clone())
                        }),
                )
                .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                    if event.click_count() != 2 || hit.read(cx).is_parsing() {
                        return;
                    }
                    let Some(at) = hit.read(cx).source_offset_for_point(event.position()) else {
                        return;
                    };
                    if hit.read(cx).rendered_text().source() != source.read(cx).value().as_ref() {
                        return;
                    }
                    if let Some(i) = s
                        .docs
                        .iter()
                        .position(|d| d.editor.read(cx).views().any(|(_, v)| v == &source))
                    {
                        s.activate(i, id, false, w, cx);
                        source.update(cx, |state, cx| {
                            state.set_selected_range(at.offset()..at.offset(), cx)
                        });
                    }
                }));
            (
                icon("BookOpen", 13., muted),
                tr(cx, "preview_of").replace("{file}", &self.display_name(tab.doc, cx)),
                preview.into_any_element(),
            )
        };
        let hover = p.color("list_hover");
        let header = row()
            .h(px(36.))
            .flex_shrink_0()
            .bg(p.color("tab_bar"))
            .child(
                row()
                    .id("preview-tab")
                    .role(Role::Tab)
                    .aria_selected(true)
                    .h_full()
                    .min_w_0()
                    .border_r_1()
                    .border_color(p.color("border"))
                    .relative()
                    .bg(p.color("tab_active"))
                    .text_color(p.color("tab_active_foreground"))
                    .pl(px(12.))
                    .pr(px(6.))
                    .gap(px(6.))
                    .text_size(px(12.))
                    .line_height(px(15.))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(2.))
                            .bg(p.color("primary")),
                    )
                    .child(glyph)
                    .child(div().truncate().child(title))
                    .child(
                        row()
                            .id("close_preview")
                            .role(Role::Button)
                            .aria_label(tr(cx, "close_tab"))
                            .size(px(20.))
                            .flex_shrink_0()
                            .justify_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .child(icon("Close", 14., muted))
                            .on_click(cx.listener(|s, _, w, cx| s.toggle_preview(w, cx))),
                    ),
            )
            .child(self.pane_tools(id, cx));
        root.id("markdown-pane")
            .child(header)
            .child(crumbs)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}
