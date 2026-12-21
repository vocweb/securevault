use super::*;
use gpui_kit::base::input::{Editor, EditorLineNumberRenderer, EditorState};
use gpui_kit::component::{
    RopeExt, Theme, h_resizable,
    input::GutterStyle,
    resizable_panel,
    text::{TextViewStyle, markdown},
    v_resizable,
};
mod preview;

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

fn editor(state: &Entity<EditorState>, zoom: f32, window: &Window, cx: &App) -> Div {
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
    let highlight = canvas(
        |_, _, _| (),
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
        .font_family(Theme::global(cx).mono_font_family.clone())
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
    pub(super) fn render_group(
        &self,
        group: &Group,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id =
            match group {
                Group::Branch(direction, key, children) => {
                    let group = if *direction == Layout::Down {
                        v_resizable(("rows", *key))
                    } else {
                        h_resizable(("columns", *key))
                    };
                    return group
                        .children(children.iter().map(|child| {
                            resizable_panel().child(self.render_group(child, window, cx))
                        }))
                        .into_any_element();
                }
                Group::Leaf(id) => *id,
            };
        let pane = &self.panes[&id];
        let tab = pane.tab();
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
        let left = SplitEditor::surface(&doc.editor)
            .min_h_0()
            .overflow_hidden()
            .child(editor(state, self.zoom, window, cx));
        let root = col()
            .id(("pane", id))
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .track_focus(&pane.focus)
            .when(self.save_error.is_none(), |d| {
                d.on_drop(cx.listener(move |s, paths: &ExternalPaths, w, cx| {
                    s.focused = id;
                    s.open_paths(paths.paths().to_vec(), false, w, cx);
                }))
            })
            .child(self.tabs(id, window, cx))
            .child(crumbs)
            .children(tab.find.clone());
        if !pane.markdown {
            return root.child(left.flex_1()).into_any_element();
        }
        let surface = div().flex().flex_1().min_h_0().overflow_hidden();
        let muted = p.color("muted_foreground");
        let (glyph, title, body) = {
            let style = TextViewStyle::default()
                .paragraph_gap(rems(14. / f32::from(window.rem_size())))
                .heading_font_size(|level, base| match level {
                    1 => px(24.),
                    2 => px(18.),
                    _ => base,
                });
            let preview = col()
                .id("preview")
                .size_full()
                .overflow_y_scroll()
                .py(px(20.))
                .px(px(24.))
                .text_size(px(14.))
                .line_height(px(21.))
                .child(
                    markdown(state.read(cx).value())
                        .style(style)
                        .markdown_extensions(preview::extensions())
                        .link(|_, _| None)
                        .image_source(|_| {
                            ImageSource::Image(std::sync::Arc::new(Image::from_bytes(
                                ImageFormat::Svg,
                                icons::bytes("CircleAlert").to_vec(),
                            )))
                        }),
                );
            (
                icon("BookOpen", 13., muted),
                tr(cx, "preview_of").replace("{file}", &doc.name(cx)),
                preview.into_any_element(),
            )
        };
        let header = row()
            .h(px(29.))
            .flex_shrink_0()
            .px(px(16.))
            .gap(px(6.))
            .border_b_1()
            .border_color(p.color("border"))
            .text_size(px(12.))
            .text_color(muted)
            .child(glyph)
            .child(div().truncate().child(title));
        let right = col()
            .size_full()
            .pl(px(RULE))
            .child(header)
            .child(div().flex_1().min_h_0().child(body));
        let group = h_resizable(("markdown", id));
        root.child(
            surface.child(
                group
                    .child(resizable_panel().child(left))
                    .child(resizable_panel().child(right)),
            ),
        )
        .into_any_element()
    }
}
