use super::apply::Operation as SearchAction;
use super::*;
use gpui_kit::assets::{IconName, icon_assets};
use gpui_kit::component::Theme;

mod results;

icon_assets!(
    ProjectIcons,
    [CaseSensitive, WholeWord, Regex, Replace, ReplaceAll]
);

fn glyph(name: IconName, color: Hsla) -> Svg {
    let bytes = ProjectIcons.load(&name.path()).unwrap().unwrap();
    svg()
        .data(&bytes)
        .size(px(14.))
        .flex_shrink_0()
        .text_color(color)
}

impl Workspace {
    pub(in crate::ui::workspace) fn search_tab(
        &self,
        id: usize,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let tab = &self.project_search;
        if tab.pane != Some(id) {
            return None;
        }
        let p = palette(cx);
        let active = tab.active;
        let hover = p.color("list_hover");
        let title = if tab.query().text.is_empty() {
            tr(cx, "p05_se_tab_empty").to_owned()
        } else {
            tr(cx, "p05_se_tab").replace("{q}", &tab.query().text)
        };
        Some(
            row()
                .id("project-search-tab")
                .role(Role::Tab)
                .aria_selected(active)
                .h_full()
                .flex_shrink_0()
                .pl(px(12.))
                .pr(px(6.))
                .gap(px(6.))
                .border_r_1()
                .border_color(p.color("border"))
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
                .child(icon("Search", 13., p.color("muted_foreground")))
                .child(div().max_w(px(260.)).truncate().child(title))
                .child(
                    tool("close_tab", "Close", 20., false, cx).on_click(cx.listener(
                        |s, _, w, cx| {
                            cx.stop_propagation();
                            if s.project_search.active {
                                s.focused = s.project_search.pane.unwrap();
                                s.close_project_search(w, cx);
                            } else {
                                s.project_search = SearchTab::default();
                                cx.notify();
                            }
                        },
                    )),
                )
                .on_click(cx.listener(|s, _, w, cx| s.open_project_search(w, cx))),
        )
    }

    pub(in crate::ui::workspace) fn search_pane(
        &self,
        id: usize,
        w: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = palette(cx);
        let tab = &self.project_search;
        let focus = tab.results_focus.as_ref().unwrap();
        let body = col()
            .id("project-search-body")
            .role(Role::Search)
            .aria_label(tr(cx, "p05_a_search"))
            .flex_1()
            .min_h_0()
            .w_full()
            .max_w(px(860.))
            .px(px(20.))
            .py(px(16.))
            .gap(px(12.))
            .overflow_y_scroll()
            .child(self.search_field(QUERY, w, cx))
            .child(
                row()
                    .gap(px(8.))
                    .flex_shrink_0()
                    .child(self.search_field(REPLACE, w, cx))
                    .child(
                        Button::new("replace-all")
                            .ghost()
                            .h(px(32.))
                            .px(px(14.))
                            .gap(px(6.))
                            .border_1()
                            .border_color(p.color("border"))
                            .rounded(px(6.))
                            .bg(p.color("secondary"))
                            .text_color(p.color("secondary_foreground"))
                            .text_size(px(13.))
                            .font_weight(system_medium(cx))
                            .accessibility_label(tr(cx, "replace_all"))
                            .disabled(!tab.ready(cx))
                            .when(!tab.ready(cx), |b| {
                                b.tooltip(tr(
                                    cx,
                                    if tab.stale.is_some() {
                                        "p05_n_replace_wait"
                                    } else {
                                        "p05_se_replace_wait"
                                    },
                                ))
                            })
                            .child(glyph(IconName::ReplaceAll, p.color("secondary_foreground")))
                            .child(tr(cx, "replace_all"))
                            .on_click(cx.listener(|s, _, w, cx| s.replace_project(true, w, cx))),
                    ),
            )
            .child(row().gap(px(12.)).flex_shrink_0().children(
                [(INCLUDE, "se_include"), (EXCLUDE, "se_exclude")].map(|(i, key)| {
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_color(p.color("muted_foreground"))
                                .text_size(px(12.))
                                .font_weight(system_medium(cx))
                                .child(tr(cx, key)),
                        )
                        .child(self.search_field(i, w, cx))
                }),
            ))
            .child(self.search_switches(cx))
            .child(tab.summary(cx))
            .children(tab.alert(cx))
            .child(
                row()
                    .flex_shrink_0()
                    .py(px(8.))
                    .px(px(10.))
                    .gap(px(8.))
                    .rounded(px(8.))
                    .bg(p.color("info_bg"))
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .child(icon("Info", 14., p.color("info")))
                    .child(tr(cx, "se_dirty")),
            )
            .children(tab.empty(cx))
            .when(tab.results.as_ref().is_some_and(|r| r.count > 0), |d| {
                d.child(self.search_results(cx).track_focus(focus))
            });
        col()
            .id(("pane", id))
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .track_focus(&self.panes[&id].focus)
            .key_context("ProjectSearch")
            .child(self.tabs(id, w, cx))
            .child(body)
            .when(!self.modal_open(), |root| {
                root.on_action(
                    cx.listener(|s, _: &ToggleFindCase, _, cx| {
                        s.toggle_search(OptionKey::Case, cx)
                    }),
                )
                .on_action(
                    cx.listener(|s, _: &ToggleFindWord, _, cx| {
                        s.toggle_search(OptionKey::Word, cx)
                    }),
                )
                .on_action(cx.listener(|s, _: &ToggleFindRegex, _, cx| {
                    s.toggle_search(OptionKey::Regex, cx)
                }))
                .on_action(cx.listener(|s, _: &ToggleIncludeIgnored, _, cx| {
                    s.toggle_search(OptionKey::Ignored, cx)
                }))
                .on_action(cx.listener(|s, _: &FindNext, w, cx| s.step_search_result(true, w, cx)))
                .on_action(
                    cx.listener(|s, _: &FindPrevious, w, cx| s.step_search_result(false, w, cx)),
                )
                .on_action(cx.listener(|s, _: &OpenFind, w, cx| s.open_project_search(w, cx)))
                .on_action(cx.listener(|s, _: &OpenReplace, w, cx| {
                    s.project_search.fields()[REPLACE].update(cx, |state, cx| {
                        state.focus(w, cx);
                        state.select_all(w, cx);
                    });
                }))
                .on_action(cx.listener(|s, _: &ReplaceNext, w, cx| s.replace_project(false, w, cx)))
                .on_action(cx.listener(|s, _: &ReplaceAll, w, cx| s.replace_project(true, w, cx)))
                .capture_action(cx.listener(|s, _: &input::Enter, w, cx| {
                    if !s.project_search.composing(cx) {
                        cx.stop_propagation();
                        s.submit_project_search(w, cx);
                    }
                }))
                .capture_action(
                    cx.listener(|s, _: &input::MoveDown, w, cx| s.arrow_search(true, w, cx)),
                )
                .capture_action(
                    cx.listener(|s, _: &input::MoveUp, w, cx| s.arrow_search(false, w, cx)),
                )
                .capture_action(cx.listener(|s, _: &input::IndentInline, w, cx| {
                    s.cycle_search_input(false, w, cx)
                }))
                .capture_action(cx.listener(|s, _: &input::OutdentInline, w, cx| {
                    s.cycle_search_input(true, w, cx)
                }))
                .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                    if !s
                        .project_search
                        .results_focus
                        .as_ref()
                        .is_some_and(|f| f.is_focused(w))
                    {
                        return;
                    }
                    match e.keystroke.key.as_str() {
                        "down" => s.step_search_result(true, w, cx),
                        "up" => s.step_search_result(false, w, cx),
                        "enter" => s.submit_project_search(w, cx),
                        "escape" => s.open_project_search(w, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
            })
            .into_any_element()
    }

    fn arrow_search(&mut self, forward: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.project_search.fields()[QUERY]
            .focus_handle(cx)
            .is_focused(w)
            && !self.project_search.composing(cx)
        {
            cx.stop_propagation();
            self.step_search_result(forward, w, cx);
        }
    }

    fn submit_project_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let tab = &self.project_search;
        if tab.fields()[REPLACE].focus_handle(cx).is_focused(w) {
            self.replace_project(false, w, cx);
        } else if tab.results_focus.as_ref().is_some_and(|f| f.is_focused(w)) {
            if let Some(hit) = tab.results.as_ref().and_then(|r| r.selected) {
                self.apply_search(SearchAction::Open(hit), w, cx);
            }
        } else {
            self.project_search.notice = None;
            self.run_project_search(None, cx);
        }
    }

    fn cycle_search_input(&self, back: bool, w: &mut Window, cx: &mut Context<Self>) {
        let fields = self.project_search.fields();
        if self.project_search.composing(cx) {
            return;
        }
        if let Some(index) = fields.iter().position(|f| f.focus_handle(cx).is_focused(w)) {
            cx.stop_propagation();
            let next = (index + if back { fields.len() - 1 } else { 1 }) % fields.len();
            w.focus(&fields[next].focus_handle(cx), cx);
        }
    }

    fn search_field(&self, index: usize, w: &Window, cx: &Context<Self>) -> Div {
        let tab = &self.project_search;
        let state = &tab.fields()[index];
        let focused = state.focus_handle(cx).is_focused(w);
        let invalid = match &tab.error {
            Some(SearchError::Regex(_)) => index == QUERY,
            Some(SearchError::Glob(e)) if index >= INCLUDE => {
                let glob = e.glob().unwrap_or_default().trim_start_matches("**/");
                state
                    .read(cx)
                    .text()
                    .to_string()
                    .contains(glob.trim_end_matches("**"))
            }
            _ => false,
        };
        let p = palette(cx);
        let muted = p.color("muted_foreground");
        let label = match index {
            INCLUDE => "se_include",
            EXCLUDE => "se_exclude",
            _ => PLACEHOLDERS[index],
        };
        let q = tab.query();
        let field = Input::new(state)
            .aria_label(tr(cx, label))
            .appearance(false)
            .bordered(false)
            .h(px(30.))
            .p_0()
            .text_size(px(13.))
            .line_height(px(16.));
        row()
            .min_w_0()
            .h(px(32.))
            .flex_shrink_0()
            .pl(px(10.))
            .pr(px(4.))
            .gap(px(6.))
            .when(index == REPLACE, |d| {
                d.flex_1().key_context("ProjectReplace")
            })
            .border_1()
            .rounded(px(6.))
            .bg(p.color("background"))
            .border_color(p.color(if invalid {
                "danger"
            } else if focused {
                "primary"
            } else {
                "input"
            }))
            .when(focused, |d| {
                d.shadow(vec![
                    BoxShadow::new(px(0.), px(0.), p.color("ring")).spread_radius(px(3.)),
                ])
            })
            .when(index == QUERY, |d| d.child(icon("Search", 14., muted)))
            .when(index == REPLACE, |d| {
                d.child(glyph(IconName::Replace, muted))
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .when(index >= INCLUDE, |d| {
                        d.font_family(Theme::global(cx).mono_font_family.clone())
                    })
                    .child(field),
            )
            .when(index == QUERY, |d| {
                d.children(
                    [
                        (
                            "se_case",
                            IconName::CaseSensitive,
                            OptionKey::Case,
                            q.match_case,
                        ),
                        (
                            "se_word",
                            IconName::WholeWord,
                            OptionKey::Word,
                            q.whole_word,
                        ),
                        ("se_regex", IconName::Regex, OptionKey::Regex, q.regex),
                    ]
                    .map(|(key, name, option, on)| {
                        Button::new(key)
                            .ghost()
                            .p_0()
                            .size(px(22.))
                            .rounded(px(5.))
                            .toggled(on)
                            .when(on, |b| b.bg(p.color("list_active")))
                            .accessibility_label(tr(cx, key))
                            .tooltip(tr(cx, key))
                            .child(glyph(name, p.color("foreground")))
                            .on_click(cx.listener(move |s, _, _, cx| s.toggle_search(option, cx)))
                    }),
                )
            })
    }

    fn search_switches(&self, cx: &Context<Self>) -> Div {
        let p = palette(cx);
        let scope = &self.project_search.scope;
        let combination = match (scope.open_only, scope.include_ignored) {
            (true, true) => "p05_se_comb_both",
            (true, false) => "p05_se_comb_open",
            (false, true) => "p05_se_comb_ign",
            _ => "p05_se_comb_none",
        };
        row()
            .flex_shrink_0()
            .flex_wrap()
            .gap_x(px(18.))
            .gap_y(px(6.))
            .text_size(px(12.))
            .children(
                [
                    ("p05_se_open_only", scope.open_only, OptionKey::Open),
                    ("p05_se_ignored", scope.include_ignored, OptionKey::Ignored),
                ]
                .map(|(key, on, option)| {
                    row()
                        .id(key)
                        .role(Role::Switch)
                        .aria_label(tr(cx, key))
                        .aria_toggled(if on { Toggled::True } else { Toggled::False })
                        .tab_index(0)
                        .gap(px(8.))
                        .child(
                            row()
                                .w(px(28.))
                                .h(px(16.))
                                .p(px(2.))
                                .rounded_full()
                                .bg(p.color(if on { "primary" } else { "switch" }))
                                .when(on, |d| d.justify_end())
                                .child(
                                    div()
                                        .size(px(12.))
                                        .rounded_full()
                                        .bg(p.color("primary_foreground"))
                                        .shadow_sm(),
                                ),
                        )
                        .child(tr(cx, key))
                        .on_click(cx.listener(move |s, _, _, cx| s.toggle_search(option, cx)))
                }),
            )
            .child(
                div()
                    .text_color(p.color("muted_foreground"))
                    .child(tr(cx, combination)),
            )
    }
}
