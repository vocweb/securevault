use gpui_kit::component::{
    Theme, ThemeMode,
    input::{Editor, EditorState, TabSize, Textarea, TextareaState},
};
use gpui_kit::*;
use std::{ops::Range, time::Duration};

struct Probe {
    editor: Entity<EditorState>,
    query: Entity<TextareaState>,
}

impl Render for Probe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(Theme::global(cx).mono_font_family.clone())
            .text_size(px(13.))
            .line_height(px(20.))
            .child(Textarea::new(&self.query).h(px(32.)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(Editor::new(&self.editor).h_full()),
            )
    }
}

fn check(
    label: &str,
    editor: &Entity<EditorState>,
    source: &str,
    selected: Range<usize>,
    reversed: bool,
    cx: &App,
) {
    let state = editor.read(cx);
    let geometry = state.prepaint_caret_geometry().expect("painted editor");
    let mut viewport = geometry.input_bounds();
    let gutter = state.line_number_width();
    viewport.origin.x += gutter;
    viewport.size.width -= gutter;
    let caret = geometry.cursor_bounds();
    let visible = caret.left() >= viewport.left()
        && caret.right() <= viewport.right()
        && caret.top() >= viewport.top()
        && caret.bottom() <= viewport.bottom();
    let selection = state.range_to_bounds(&selected);
    let range_visible = selected.is_empty()
        || selection.is_some_and(|bounds| {
            // 幅に収まらない選択は、B21 の契約どおり head の表示だけを必須にする。
            // Vùng chọn rộng hơn khung chỉ cần hiện head theo đúng hợp đồng B21.
            bounds.size.width > viewport.size.width
                || (bounds.left() >= viewport.left()
                    && bounds.right() <= viewport.right()
                    && bounds.top() >= viewport.top()
                    && bounds.bottom() <= viewport.bottom())
        });
    if !visible
        || !range_visible
        || state.selected_range() != selected
        || state.is_selection_reversed() != reversed
        || state.value().as_ref() != source
    {
        eprintln!(
            "FAIL {label}: caret={caret:?}, viewport={viewport:?}, selection={selection:?}, range={:?}, reversed={}",
            state.selected_range(),
            state.is_selection_reversed(),
        );
        std::process::exit(1);
    }
    println!("OK {label}");
}

fn main() {
    application().with_assets(assets::Assets).run(|cx| {
        init(cx);
        Theme::change(ThemeMode::Light, None, cx);
        let pending = open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1000.), px(600.)),
                    cx,
                ))),
                ..Default::default()
            },
            cx,
            |window, cx| {
                let editor = cx.new(|cx| EditorState::new(window, cx));
                editor.update(cx, |state, cx| state.set_soft_wrap(false, window, cx));
                let query = cx.new(|cx| TextareaState::new(window, cx).default_value("ENDMARK"));
                cx.new(|_| Probe { editor, query })
            },
        );
        cx.spawn(async move |cx| {
            let (window, view) = pending.await.unwrap();
            let (editor, query) = cx.update(|cx| {
                let view = view.read(cx);
                (view.editor.clone(), view.query.clone())
            });
            // anchor だけが見えて head が切れる条件を、小さい実データで再現する。
            // Dùng dữ liệu thật nhỏ để tái hiện khi chỉ anchor hiện còn head bị cắt.
            let line = format!("// {} ENDMARK\n", "x".repeat(256));
            let unicode = format!("{} ENDMARK\n", "Việt 日本語 e\u{301} 😀 ".repeat(32));
            // 16 桁のタブで、大きい X 座標の f32 丸めを小さな入力から検証する。
            // Dùng tab 16 cột để kiểm làm tròn f32 ở tọa độ X lớn với dữ liệu nhỏ.
            let wide = format!("{}{}ENDMARK\n", "\t".repeat(720_000), "x".repeat(109));
            let cases = [
                ("forward-find-focus", line.clone(), false, false),
                (
                    "previous-from-right",
                    format!("ENDMARK {} ENDMARK\n", "x".repeat(256)),
                    false,
                    false,
                ),
                ("reverse-find-focus", line.clone(), true, false),
                ("forward-editor-focus", line.clone(), false, true),
                (
                    "unseen-row",
                    format!("{}{line}", "line\n".repeat(80)),
                    false,
                    false,
                ),
                ("unicode-prefix", unicode, false, false),
                ("empty-caret", line.clone(), false, false),
                ("repeat-after-pan", line.clone(), false, false),
                ("large-coordinate-forward", wide.clone(), false, false),
                ("large-coordinate-reverse", wide.clone(), true, false),
                ("large-coordinate-short-forward", wide.clone(), false, false),
                ("large-coordinate-short-reverse", wide.clone(), true, false),
                ("multiple-selections", line, false, false),
            ];
            for (label, source, reversed, focus_editor) in cases {
                window
                    .update(cx, |_, window, cx| {
                        editor.update(cx, |state, cx| {
                            state.set_tab_size(
                                TabSize {
                                    tab_size: if label.starts_with("large-coordinate") {
                                        16
                                    } else {
                                        4
                                    },
                                    hard_tabs: false,
                                },
                                cx,
                            );
                            state.set_value(source.clone(), window, cx);
                        });
                        if focus_editor {
                            editor.update(cx, |state, cx| state.focus(window, cx));
                        } else {
                            query.update(cx, |state, cx| state.focus(window, cx));
                        }
                    })
                    .unwrap();
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                if label == "previous-from-right" {
                    let start = source.rfind("ENDMARK").unwrap();
                    window
                        .update(cx, |_, _, cx| {
                            editor.update(cx, |state, cx| {
                                state.set_selected_range(start..start + 7, cx);
                            });
                        })
                        .unwrap();
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    cx.update(|cx| {
                        check(
                            "previous-starts-on-right",
                            &editor,
                            &source,
                            start..start + 7,
                            false,
                            cx,
                        )
                    });
                }
                let start = source.find("ENDMARK").unwrap();
                let range = if label == "empty-caret" {
                    start + 7..start + 7
                } else if matches!(
                    label,
                    "large-coordinate-forward" | "large-coordinate-reverse"
                ) {
                    start - 109..start + 7
                } else {
                    start..start + 7
                };
                window
                    .update(cx, |_, _, cx| {
                        editor.update(cx, |state, cx| {
                            if label == "multiple-selections" {
                                state.set_selections(
                                    vec![(range.clone(), false), (0..1, false)],
                                    cx,
                                );
                            } else {
                                state.set_selected_range_with_direction(
                                    range.clone(),
                                    reversed,
                                    cx,
                                );
                            }
                        });
                    })
                    .unwrap();
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                cx.update(|cx| check(label, &editor, &source, range.clone(), reversed, cx));
                if label == "repeat-after-pan" {
                    window
                        .update(cx, |_, _, cx| {
                            editor.update(cx, |state, cx| {
                                state.set_scroll_offset(point(px(0.), px(0.)), cx);
                            });
                        })
                        .unwrap();
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    window
                        .update(cx, |_, _, cx| {
                            editor.update(cx, |state, cx| {
                                state.set_selected_range(range.clone(), cx);
                            });
                        })
                        .unwrap();
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    cx.update(|cx| {
                        check(
                            "same-match-revealed",
                            &editor,
                            &source,
                            range.clone(),
                            false,
                            cx,
                        )
                    });
                }
                if label == "multiple-selections" {
                    cx.update(|cx| {
                        assert_eq!(
                            editor.read(cx).selections(),
                            vec![(range, false), (0..1, false)]
                        );
                    });
                }
                let scroll = cx.update(|cx| editor.read(cx).scroll_offset());
                window
                    .update(cx, |_, window, cx| {
                        editor.update(cx, |state, cx| state.select_all(window, cx));
                    })
                    .unwrap();
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                cx.update(|cx| {
                    assert_eq!(editor.read(cx).selected_range(), 0..source.len());
                    assert_eq!(editor.read(cx).scroll_offset(), scroll);
                });
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
