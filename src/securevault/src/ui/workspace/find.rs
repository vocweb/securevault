use super::*;
use gpui_kit::assets::{IconName, icon_assets};
use gpui_kit::component::input::{InputEvent, RopeExt, Textarea, TextareaState};
use securevault::search::{Direction, Query, Replace, SearchError};

icon_assets!(
    FindIcons,
    [
        CaseSensitive,
        WholeWord,
        Regex,
        Replace,
        Quote,
        SquareDashedMousePointer,
        ChevronLeft,
        ChevronRight,
        ReplaceAll,
        X
    ]
);

#[derive(Clone, Copy)]
enum Cmd {
    Case,
    Word,
    Regex,
    Scope,
    ToggleReplace,
    SelectAll,
    Move(Direction),
    Replace(Replace),
    Close,
}

pub(super) struct FindBar {
    editor: Entity<SplitEditor>,
    view: usize,
    query: Entity<TextareaState>,
    replacement: Entity<TextareaState>,
    options: Query,
    visible: bool,
    replacing: bool,
    replace_error: Option<SearchError>,
    undo_document: bool,
    history: Vec<Query>,
    cursor: usize,
    pending: Option<Task<()>>,
    scroll: ScrollHandle,
}

impl FindBar {
    pub(super) fn new(
        editor: Entity<SplitEditor>,
        view: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut field = |key| {
            cx.new(|cx| {
                TextareaState::new(w, cx)
                    .soft_wrap(false)
                    .placeholder(tr(cx, key))
            })
        };
        let query = field("mi_find");
        let replacement = field("mi_replace");
        cx.subscribe(&query, |s, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && s.visible {
                s.undo_document = false;
                s.history.clear();
                s.refresh(false, Some(Direction::Next), cx);
            }
            cx.notify();
        })
        .detach();
        cx.subscribe(&replacement, |s, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                s.undo_document = false;
                s.replace_error = None;
            }
            cx.notify();
        })
        .detach();
        let pane = editor.read(cx).pane(view).clone();
        cx.observe(&pane, |s, _, cx| {
            if s.visible {
                cx.notify();
            }
        })
        .detach();
        let id = pane.entity_id();
        cx.observe(&editor, move |s, editor, cx| {
            if !s.visible {
                return;
            }
            let editor = editor.read(cx);
            if !editor
                .views()
                .any(|(index, pane)| index == view && pane.entity_id() == id)
            {
                s.pending = None;
                s.visible = false;
                return;
            }
            if matches!(editor.search(view).matches(), Err(SearchError::Stale)) {
                s.refresh(false, None, cx);
            }
            cx.notify();
        })
        .detach();
        Self {
            editor,
            view,
            query,
            replacement,
            options: Query::literal(""),
            visible: false,
            replacing: false,
            replace_error: None,
            undo_document: false,
            history: Vec::new(),
            cursor: 0,
            pending: None,
            scroll: ScrollHandle::new(),
        }
    }

    pub(super) fn bind(root: Div, bar: &Entity<Self>) -> Div {
        fn handler<A>(
            bar: &Entity<FindBar>,
            cmd: Cmd,
        ) -> impl Fn(&A, &mut Window, &mut App) + 'static {
            let bar = bar.downgrade();
            move |_, w, cx| {
                let _ = bar.update(cx, |s, cx| s.run(cmd, w, cx));
            }
        }
        root.on_action(handler::<FindNext>(bar, Cmd::Move(Direction::Next)))
            .on_action(handler::<FindPrevious>(bar, Cmd::Move(Direction::Previous)))
            .on_action(handler::<ToggleFindCase>(bar, Cmd::Case))
            .on_action(handler::<ToggleFindWord>(bar, Cmd::Word))
            .on_action(handler::<ToggleFindRegex>(bar, Cmd::Regex))
            .on_action(handler::<input::Escape>(bar, Cmd::Close))
    }

    pub(super) fn show(&mut self, replace: bool, w: &mut Window, cx: &mut Context<Self>) {
        let in_bar = self.query.focus_handle(cx).is_focused(w)
            || self.replacement.focus_handle(cx).is_focused(w);
        if !in_bar {
            self.use_selection(w, cx);
        }
        self.replacing |= replace;
        let target = if replace && self.query.read(cx).text().len() != 0 {
            &self.replacement
        } else {
            &self.query
        };
        target.update(cx, |field, cx| {
            field.focus(w, cx);
            field.select_all(w, cx);
        });
        cx.notify();
    }

    pub(super) fn use_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let pane = self.editor.read(cx).pane(self.view).read(cx);
        let range = pane.selected_range();
        let seed = if range.is_empty() {
            let text = pane.text();
            let at = if range.start == text.len() {
                text.chars_at(range.start)
                    .reversed()
                    .next()
                    .map_or(0, |ch| range.start - ch.len_utf8())
            } else {
                range.start
            };
            text.word_at(at)
        } else {
            pane.selected_text().to_string()
        };
        if !seed.is_empty() {
            let seed = if self.options.regex {
                fancy_regex::escape(&seed).into_owned()
            } else {
                seed
            };
            self.query
                .update(cx, |field, cx| field.set_value(seed, w, cx));
        }
        self.visible = true;
        self.undo_document = false;
        self.history.clear();
        self.refresh(false, range.is_empty().then_some(Direction::Next), cx);
    }

    pub(super) fn show_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.visible = true;
        self.run(Cmd::Scope, w, cx);
        self.query.update(cx, |field, cx| {
            field.focus(w, cx);
            field.select_all(w, cx);
        });
    }

    pub(super) fn hide(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.pending = None;
        self.visible = false;
        self.replacing = false;
        self.options.in_selection = false;
        self.history.clear();
        self.editor.update(cx, |editor, cx| {
            editor.cancel_find(self.view, cx);
            w.focus(&editor.pane(self.view).focus_handle(cx), cx);
        });
        cx.notify();
    }

    fn refresh(&mut self, capture_scope: bool, select: Option<Direction>, cx: &mut Context<Self>) {
        self.replace_error = None;
        let query = Query {
            text: self.query.read(cx).text().to_string(),
            ..self.options.clone()
        };
        let view = self.view;
        // 移動後の選択ではなく、文書の編集に追従した元の範囲で再検索する。
        // Tìm lại trong phạm vi ban đầu đã cập nhật theo chỉnh sửa, không dùng kết quả đang chọn.
        let task = self.editor.update(cx, |editor, cx| {
            if query.in_selection && !capture_scope {
                let scopes = editor.search(view).scopes().to_vec();
                editor.find_scoped(view, query, scopes, cx)
            } else {
                editor.find(view, query, cx)
            }
        });
        self.pending = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            if let Some(direction) = select
                && matches!(result, Ok(1..))
            {
                let _ = this.update(cx, |s, cx| {
                    s.editor.update(cx, |editor, cx| {
                        let before = editor.pane(view).read(cx).selected_range();
                        let hit = editor.find_match(view, direction, cx);
                        if !s.visible && matches!(hit, Ok(Some(range)) if range == before) {
                            let _ = editor.find_match(view, direction, cx);
                        }
                    });
                });
            }
            if !matches!(result, Err(SearchError::Stale)) {
                let _ = this.update(cx, |s, cx| {
                    if !s.visible {
                        s.editor
                            .update(cx, |editor, cx| editor.cancel_find(view, cx));
                    }
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }

    fn run(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Context<Self>) {
        if !self.visible {
            if let Cmd::Move(direction) = cmd
                && self.query.read(cx).text().len() != 0
            {
                self.refresh(false, Some(direction), cx);
            } else {
                cx.propagate();
            }
            return;
        }
        let view = self.view;
        match cmd {
            Cmd::Close => self.hide(w, cx),
            Cmd::ToggleReplace => {
                self.replacing = !self.replacing;
                let target = if self.replacing {
                    &self.replacement
                } else {
                    &self.query
                };
                w.focus(&target.focus_handle(cx), cx);
            }
            Cmd::Case | Cmd::Word | Cmd::Regex | Cmd::Scope => {
                let option = match cmd {
                    Cmd::Case => &mut self.options.match_case,
                    Cmd::Word => &mut self.options.whole_word,
                    Cmd::Regex => &mut self.options.regex,
                    _ => &mut self.options.in_selection,
                };
                *option = !*option;
                self.refresh(matches!(cmd, Cmd::Scope), None, cx);
            }
            Cmd::Move(direction) => {
                self.editor.update(cx, |editor, cx| {
                    let _ = editor.find_match(view, direction, cx);
                });
            }
            Cmd::SelectAll => {
                let editor = self.editor.read(cx);
                if let Ok(hits) = editor.search(view).matches()
                    && !hits.is_empty()
                {
                    let selections = hits.iter().cloned().map(|r| (r, false)).collect();
                    editor.pane(view).clone().update(cx, |pane, cx| {
                        pane.set_selections(selections, cx);
                        pane.focus(w, cx);
                    });
                }
            }
            Cmd::Replace(mode) => {
                if self.query.read(cx).is_composing() || self.replacement.read(cx).is_composing() {
                    return;
                }
                let replacement = self.replacement.read(cx).value();
                let result = self.editor.update(cx, |editor, cx| {
                    editor.replace_matches(view, mode, &replacement, w, cx)
                });
                match result {
                    Ok(n) => self.undo_document = n != 0,
                    Err(SearchError::Pending | SearchError::Stale) => (),
                    Err(error) => self.replace_error = Some(error),
                }
            }
        }
        cx.notify();
    }

    fn recall(&mut self, older: bool, w: &mut Window, cx: &mut Context<Self>) {
        let field = self.query.read(cx);
        let line = field.cursor_position().line as usize;
        if !self.query.focus_handle(cx).is_focused(w)
            || field.is_composing()
            || (older && line != 0)
            || (!older && line + 1 < field.text().lines_len())
        {
            return;
        }
        cx.stop_propagation();
        // 履歴の再検索で順番が変わっても、編集中の検索語まで戻れるようにする。
        // Giữ thứ tự khi duyệt lịch sử để có thể quay lại truy vấn đang nhập.
        if self.history.is_empty() {
            if !older {
                return;
            }
            self.history.push(Query {
                text: self.query.read(cx).text().to_string(),
                ..self.options.clone()
            });
            let history = self.editor.read(cx).search(self.view).history();
            for query in history {
                if query.text != self.history[0].text {
                    self.history.push(query.clone());
                }
            }
            self.cursor = 0;
        }
        let next = if older {
            self.cursor + 1
        } else {
            self.cursor.saturating_sub(1)
        };
        let Some(query) = self.history.get(next) else {
            return;
        };
        self.cursor = next;
        self.options.match_case = query.match_case;
        self.options.whole_word = query.whole_word;
        self.options.regex = query.regex;
        self.query.update(cx, |field, cx| {
            field.set_value(query.text.clone(), w, cx);
            let end = field.text().len();
            field.set_selected_range(end..end, cx);
        });
        self.refresh(false, Some(Direction::Next), cx);
    }

    pub(super) fn last_field(&self, cx: &App) -> Option<FocusHandle> {
        self.visible.then(|| {
            if self.replacing {
                self.replacement.focus_handle(cx)
            } else {
                self.query.focus_handle(cx)
            }
        })
    }

    fn cycle(&self, back: bool, w: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let in_query = self.query.focus_handle(cx).is_focused(w);
        let handle = if self.replacing && in_query != back {
            if back {
                self.query.focus_handle(cx)
            } else {
                self.replacement.focus_handle(cx)
            }
        } else if !back {
            // 次のタブ停止位置は、警告がある場合だけその先頭ボタンになる。
            // Chỉ khi có cảnh báo, điểm Tab kế tiếp mới là nút đầu của cảnh báo.
            w.focus_next(cx);
            return;
        } else {
            self.editor.read(cx).pane(self.view).focus_handle(cx)
        };
        w.focus(&handle, cx);
    }
}

impl Render for FindBar {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.visible {
            return Empty.into_any_element();
        }
        for (field, key) in [(&self.query, "mi_find"), (&self.replacement, "mi_replace")] {
            let label = tr(cx, key);
            if field.read(cx).presentation().placeholder().as_ref() != label {
                field.update(cx, |state, cx| state.set_placeholder(label, w, cx));
            }
        }
        let editor = self.editor.read(cx);
        let pane = editor.pane(self.view);
        let search = editor.search(self.view);
        let result = search.matches();
        let hits = result.as_deref().unwrap_or_default();
        let selection = pane.read(cx).selected_range();
        let index = hits.partition_point(|r| r.start < selection.start && r.end <= selection.start);
        let current = if hits.is_empty() {
            0
        } else {
            index % hits.len() + 1
        };
        let error = match self
            .replace_error
            .as_ref()
            .or_else(|| result.as_ref().err())
        {
            Some(SearchError::Limit | SearchError::Regex(fancy_regex::Error::RuntimeError(_))) => {
                Some("se_limit")
            }
            Some(SearchError::Regex(_)) => Some("se_invalid"),
            _ if self.options.in_selection && search.scopes().is_empty() => Some("se_select_text"),
            _ => None,
        };
        let count = if matches!(result, Err(SearchError::Pending | SearchError::Stale)) {
            tr(cx, "se_pending").to_owned()
        } else {
            tr(cx, "se_count")
                .replace("{current}", &current.to_string())
                .replace("{total}", &hits.len().to_string())
        };
        let p = palette(cx);
        let enabled = !hits.is_empty() && !self.query.read(cx).is_composing();
        let button =
            |key: &'static str, glyph: IconName, cmd: Cmd, toggled: Option<bool>, enabled: bool| {
                let bytes = FindIcons.load(&glyph.path()).unwrap().unwrap();
                let small = matches!(
                    glyph,
                    IconName::CaseSensitive | IconName::WholeWord | IconName::Regex
                );
                Button::new(key)
                    .ghost()
                    .p_0()
                    .size(px(if small { 20. } else { 24. }))
                    .rounded(px(5.))
                    .tab_stop(false)
                    .accessibility_label(tr(cx, key))
                    .tooltip(tr(cx, key))
                    .disabled(!enabled)
                    .when_some(toggled, |b, selected| {
                        b.toggled(selected)
                            .when(selected, |b| b.bg(p.color("list_active")))
                    })
                    .child(svg().data(&bytes).size(px(14.)).text_color(p.color(
                        if toggled.is_some() {
                            "foreground"
                        } else {
                            "muted_foreground"
                        },
                    )))
                    .on_click(cx.listener(move |s, _, w, cx| s.run(cmd, w, cx)))
            };
        let field = |state: &Entity<TextareaState>, label, invalid| {
            let height = px(16. * state.read(cx).text().lines_len().clamp(1, 4) as f32 + 16.);
            let focused = state.focus_handle(cx).is_focused(w);
            row()
                .w(px(264.))
                .min_w(px(120.))
                .h(height)
                .rounded(px(6.))
                .border_1()
                .border_color(p.color(if invalid {
                    "danger"
                } else if focused {
                    "primary"
                } else {
                    "input"
                }))
                .when(focused && !invalid, |d| {
                    d.shadow(vec![
                        BoxShadow::new(px(0.), px(0.), p.color("ring")).spread_radius(px(3.)),
                    ])
                })
                .bg(p.color("background"))
                .child(
                    div().min_w_0().flex_1().child(
                        Textarea::new(state)
                            .aria_label(tr(cx, label))
                            .appearance(false)
                            .bordered(false)
                            .h(height - px(2.))
                            .text_size(px(13.))
                            .line_height(px(16.)),
                    ),
                )
        };
        let query = field(&self.query, "mi_find", error.is_some()).child(
            row().gap(px(6.)).pr(px(4.)).children([
                button(
                    "se_case",
                    IconName::CaseSensitive,
                    Cmd::Case,
                    Some(self.options.match_case),
                    true,
                ),
                button(
                    "se_word",
                    IconName::WholeWord,
                    Cmd::Word,
                    Some(self.options.whole_word),
                    true,
                ),
                button(
                    "se_regex",
                    IconName::Regex,
                    Cmd::Regex,
                    Some(self.options.regex),
                    true,
                ),
            ]),
        );
        // 件数が長い場合も閉じるボタンを隠さず、検索欄だけを縮める。
        // Chỉ thu ô tìm khi số kết quả dài để không che nút đóng.
        let count = SharedString::from(count);
        let run = w.text_style().to_run(count.len());
        let count_width = w
            .text_system()
            .layout_line(count.clone(), px(12.), &[run], None)
            .width;
        let controls_width = px(80. + 13. + 50. + 7. + 8. + 24.) + count_width;
        let line = || row().gap(px(10.)).min_w(px(120. + 10.) + controls_width);
        let actions = || {
            row()
                .gap(px(4.))
                .flex_grow_1()
                .flex_shrink_0()
                .min_w(controls_width)
        };
        let controls = actions()
            .child(button(
                "se_toggle_replace",
                IconName::Replace,
                Cmd::ToggleReplace,
                Some(self.replacing),
                true,
            ))
            .child(button(
                "se_selection",
                IconName::Quote,
                Cmd::Scope,
                Some(self.options.in_selection),
                true,
            ))
            .child(button(
                "se_select_all",
                IconName::SquareDashedMousePointer,
                Cmd::SelectAll,
                None,
                enabled,
            ))
            .child(
                row()
                    .pl(px(6.))
                    .ml(px(2.))
                    .gap(px(2.))
                    .border_l_1()
                    .border_color(p.color("border"))
                    .child(button(
                        "se_previous",
                        IconName::ChevronLeft,
                        Cmd::Move(Direction::Previous),
                        None,
                        enabled,
                    ))
                    .child(button(
                        "se_next",
                        IconName::ChevronRight,
                        Cmd::Move(Direction::Next),
                        None,
                        enabled,
                    )),
            )
            .map(|d| {
                d.child(
                    div()
                        .ml(px(3.))
                        .mr(px(4.))
                        .flex_1()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(
                            p.color(if !enabled && self.query.read(cx).text().len() > 0 {
                                "danger"
                            } else {
                                "muted_foreground"
                            }),
                        )
                        .child(count),
                )
                .child(button("close", IconName::X, Cmd::Close, None, true))
            });
        let undo_focus = pane.focus_handle(cx);
        let redo_focus = undo_focus.clone();
        col()
            .id("buffer-search")
            .key_context("BufferSearchBar")
            .w_full()
            .flex_shrink_0()
            .track_scroll(&self.scroll)
            .overflow_x_scroll()
            .p(px(8.))
            .gap(px(8.))
            .bg(p.color("editor_background"))
            .border_b_1()
            .border_color(p.color("border"))
            .child(line().child(query).child(controls))
            .when_some(error, |d, key| {
                d.child(
                    div()
                        .id("search-error")
                        .role(Role::Alert)
                        .text_size(px(12.))
                        .text_color(p.color("danger"))
                        .child(tr(cx, key)),
                )
            })
            .when(self.replacing, |d| {
                let ready = enabled && error.is_none() && !self.replacement.read(cx).is_composing();
                d.child(
                    line()
                        .child(field(&self.replacement, "mi_replace", false))
                        .child(
                            actions()
                                .child(button(
                                    "se_replace_next",
                                    IconName::Replace,
                                    Cmd::Replace(Replace::Next),
                                    None,
                                    ready,
                                ))
                                .child(button(
                                    "replace_all",
                                    IconName::ReplaceAll,
                                    Cmd::Replace(Replace::All),
                                    None,
                                    ready,
                                )),
                        ),
                )
            })
            .capture_action(cx.listener(|s, a: &input::Enter, w, cx| {
                cx.stop_propagation();
                let cmd = if a.shift {
                    Cmd::Move(Direction::Previous)
                } else if s.replacement.focus_handle(cx).is_focused(w) {
                    Cmd::Replace(if a.secondary {
                        Replace::All
                    } else {
                        Replace::Next
                    })
                } else {
                    Cmd::Move(Direction::Next)
                };
                s.run(cmd, w, cx);
            }))
            .capture_action(cx.listener(|s, _: &input::MoveUp, w, cx| s.recall(true, w, cx)))
            .capture_action(cx.listener(|s, _: &input::MoveDown, w, cx| s.recall(false, w, cx)))
            .capture_action(cx.listener(|s, _: &input::IndentInline, w, cx| s.cycle(false, w, cx)))
            .capture_action(cx.listener(|s, _: &input::OutdentInline, w, cx| s.cycle(true, w, cx)))
            .when(self.undo_document, |d| {
                d.capture_action(move |a: &input::Undo, w, cx| {
                    undo_focus.dispatch_action(a, w, cx);
                    cx.stop_propagation();
                })
                .capture_action(move |a: &input::Redo, w, cx| {
                    redo_focus.dispatch_action(a, w, cx);
                    cx.stop_propagation();
                })
            })
            .on_action(cx.listener(|s, _: &SelectFindMatches, w, cx| s.run(Cmd::SelectAll, w, cx)))
            .on_action(cx.listener(|s, _: &FindNewline, w, cx| {
                let target = if s.query.focus_handle(cx).is_focused(w) {
                    &s.query
                } else {
                    &s.replacement
                };
                target.update(cx, |field, cx| field.replace("\n", w, cx));
            }))
            .into_any_element()
    }
}
