use super::*;
use gpui_kit::component::{RopeExt, tooltip::Tooltip};
use securevault::workspace::project_search::FileMatches;

impl SearchTab {
    pub(super) fn summary(&self, cx: &App) -> Div {
        let p = palette(cx);
        let muted = p.color("muted_foreground");
        let mut bar = row()
            .id("search-count")
            .role(Role::Status)
            .min_h(px(20.))
            .flex_shrink_0()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(muted);
        if let Some(progress) = &self.progress {
            let total = progress.total.load(Ordering::Relaxed);
            let done = progress.done.load(Ordering::Relaxed).min(total);
            let label = if total == 0 {
                tr(cx, "se_pending").to_owned()
            } else {
                tr(cx, "p05_se_searching")
                    .replace("{done}", &done.to_string())
                    .replace("{total}", &total.to_string())
            };
            bar = bar
                .child(icon("LoaderCircle", 13., muted))
                .child(label)
                .child(
                    div()
                        .h(px(4.))
                        .w(px(120.))
                        .rounded(px(2.))
                        .overflow_hidden()
                        .bg(p.color("muted"))
                        .child(
                            div()
                                .h_full()
                                .w(relative(done as f32 / total.max(1) as f32))
                                .bg(p.color("progress_bar")),
                        ),
                );
        } else if let Some(results) = &self.results
            && results.count != 0
        {
            let files = results.model.request().unwrap().documents.len();
            let results_label = tr(
                cx,
                if results.count == 1 {
                    "p05_se_results_one"
                } else {
                    "p05_se_results_other"
                },
            );
            let files_label = tr(
                cx,
                if files == 1 {
                    "p05_se_files_one"
                } else {
                    "p05_se_files_other"
                },
            );
            let label = tr(cx, "p05_se_count")
                .replace(
                    "{results}",
                    &results_label.replace("{n}", &results.count.to_string()),
                )
                .replace("{files}", &files_label.replace("{n}", &files.to_string()));
            bar = bar.child(
                div()
                    .font_weight(system_medium(cx))
                    .when(results.sources.skipped != 0, |d| {
                        d.text_color(p.color("warning"))
                    })
                    .child(label),
            );
        }
        row()
            .flex_shrink_0()
            .gap(px(8.))
            .child(bar)
            .child(spacer())
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(tr(cx, "p05_se_bin")),
            )
    }

    pub(super) fn alert(&self, cx: &Context<Workspace>) -> Option<Stateful<Div>> {
        let (tone, message, retry) = if let Some(reason) = self.stale {
            ("warning", tr(cx, reason).to_owned(), true)
        } else if let Some(error) = &self.error {
            match error {
                SearchError::Regex(fancy_regex::Error::RuntimeError(_)) | SearchError::Limit => {
                    ("warning", tr(cx, "p05_se_limit").to_owned(), true)
                }
                SearchError::Regex(_) => ("danger", tr(cx, "p05_se_bad_regex").to_owned(), false),
                SearchError::Glob(e) => (
                    "danger",
                    tr(cx, "p05_se_bad_glob").replace("{glob}", e.glob().unwrap_or_default()),
                    false,
                ),
                SearchError::Stale => ("warning", tr(cx, "p05_se_stale_files").to_owned(), true),
                SearchError::Pending => return None,
            }
        } else if let Some(r) = &self.results
            && r.sources.skipped > 0
        {
            (
                "warning",
                tr(cx, "p05_se_incomplete").replace("{n}", &r.sources.skipped.to_string()),
                true,
            )
        } else {
            return None;
        };
        let p = palette(cx);
        let danger = tone == "danger";
        Some(
            div()
                .id("project-search-alert")
                .role(Role::Alert)
                .flex()
                .flex_shrink_0()
                .py(px(8.))
                .px(px(10.))
                .gap(px(8.))
                .rounded(px(8.))
                .bg(p.color(if danger { "danger_bg" } else { "warning_bg" }))
                .child(icon(
                    if danger {
                        "CircleAlert"
                    } else {
                        "TriangleAlert"
                    },
                    14.,
                    p.color(tone),
                ))
                .child(
                    col()
                        .min_w_0()
                        .flex_1()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .child(message)
                        .when(retry, |d| {
                            d.child(
                                row().child(
                                    Button::new("search-again")
                                        .ghost()
                                        .h(px(26.))
                                        .px(px(10.))
                                        .gap(px(6.))
                                        .border_1()
                                        .border_color(p.color("border"))
                                        .rounded(px(6.))
                                        .bg(p.color("secondary"))
                                        .text_size(px(12.))
                                        .child(icon(
                                            "RefreshCw",
                                            13.,
                                            p.color("secondary_foreground"),
                                        ))
                                        .child(tr(cx, "p05_se_rerun"))
                                        .on_click(cx.listener(|s, _, _, cx| {
                                            s.run_project_search(None, cx)
                                        })),
                                ),
                            )
                        }),
                ),
        )
    }

    pub(super) fn empty(&self, cx: &App) -> Option<Div> {
        if self.progress.is_some()
            || self.error.is_some()
            || self.stale.is_some()
            || self
                .results
                .as_ref()
                .is_some_and(|r| r.count != 0 || r.sources.skipped > 0)
        {
            return None;
        }
        let p = palette(cx);
        let muted = p.color("muted_foreground");
        let scope = &self.scope;
        let (title, detail) = if self.query().text.is_empty() {
            (tr(cx, "p05_se_empty_t").to_owned(), "p05_se_empty_d")
        } else {
            let filtered = scope.open_only
                || !scope.include_ignored
                || !scope.include.is_empty()
                || !scope.exclude.is_empty();
            (
                tr(cx, "p05_se_none_t").replace("{q}", &self.query().text),
                if filtered {
                    "p05_se_none_d_filters"
                } else {
                    "p05_se_none_d"
                },
            )
        };
        Some(
            col()
                .items_center()
                .flex_shrink_0()
                .py(px(32.))
                .gap(px(6.))
                .text_center()
                .child(icon("Search", 22., muted))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(system_medium(cx))
                        .child(title),
                )
                .child(
                    div()
                        .max_w(px(420.))
                        .text_color(muted)
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .child(tr(cx, detail)),
                ),
        )
    }
}

impl Workspace {
    pub(super) fn search_results(&self, cx: &Context<Self>) -> Stateful<Div> {
        let tab = &self.project_search;
        let rows = tab.results.as_ref().unwrap().rows.len();
        let workspace = cx.weak_entity();
        let list = uniform_list("search-hits", rows, move |range, _, cx| {
            let Some(entity) = workspace.upgrade() else {
                return Vec::new();
            };
            let s = entity.read(cx);
            range
                .filter_map(|index| s.search_result(index, workspace.clone(), cx))
                .collect()
        })
        .track_scroll(&tab.scroll)
        .size_full();
        col()
            .id("search-results")
            .role(Role::Tree)
            .aria_label(tr(cx, "p05_a_results"))
            .flex_1()
            .min_h(px(72.))
            .when(tab.stale.is_some(), |d| d.opacity(0.55))
            .child(list)
    }

    fn search_result(
        &self,
        index: usize,
        workspace: WeakEntity<Self>,
        cx: &App,
    ) -> Option<Stateful<Div>> {
        let tab = &self.project_search;
        let results = tab.results.as_ref()?;
        let &(group, hit) = results.rows.get(index)?;
        let file = results.model.file_at(group)?;
        let p = palette(cx);
        let muted = p.color("muted_foreground");
        let hover = p.color("list_hover");
        let path = &file.document.path;
        let mut title = path.to_string_lossy().into_owned();
        let mut item = row()
            .id(("search-row", index))
            .role(Role::TreeItem)
            .w_full()
            .h(px(24.))
            .rounded(px(5.))
            .hover(move |d| d.bg(hover))
            .pr(px(8.))
            .cursor_default();
        if let Some(hit) = hit {
            let (line, column, text) = tab.highlighted(&file, (group, hit), cx)?;
            title = format!("{title}:{line}:{column}");
            let selected = results.selected == Some((group, hit));
            let font = Theme::global(cx).mono_font_family.clone();
            item = item
                .aria_level(2)
                .aria_selected(selected)
                .pl(px(30.))
                .gap(px(10.))
                .when(selected, |d| d.bg(p.color("list_active")))
                .child(
                    div()
                        .w(px(34.))
                        .flex_shrink_0()
                        .text_right()
                        .font_family(font.clone())
                        .text_color(p.color("editor_line_number"))
                        .text_size(px(11.))
                        .child(line.to_string()),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .font_family(font)
                        .text_color(muted)
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .child(text),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(muted)
                        .child(tr(cx, "p05_se_col").replace("{col}", &column.to_string())),
                );
        } else {
            let open = !results.folded.contains(&group);
            let name = path.file_name()?.to_string_lossy().into_owned();
            let (glyph, token) = file_type(&name);
            let directory = path.parent()?.to_string_lossy().into_owned();
            let dirty = self
                .docs
                .iter()
                .any(|d| d.path.as_ref() == Some(path) && d.dirty(cx));
            let weak = workspace.clone();
            item = item
                .aria_level(1)
                .aria_expanded(open)
                .pl(px(8.))
                .gap(px(6.))
                .child(
                    row()
                        .id(("toggle-group", group))
                        .role(Role::Button)
                        .aria_expanded(open)
                        .child(icon(
                            if open { "ChevronDown" } else { "ChevronRight" },
                            12.,
                            muted,
                        ))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let _ = weak.update(cx, |s, cx| {
                                if let Some(results) = &mut s.project_search.results {
                                    if !results.folded.remove(&group) {
                                        results.folded.insert(group);
                                    }
                                    results.rebuild();
                                    cx.notify();
                                }
                            });
                        }),
                )
                .child(icon(glyph, 14., p.color(token)))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(system_medium(cx))
                        .truncate()
                        .child(name),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(directory),
                )
                .when(dirty, |d| {
                    d.child(div().size(px(7.)).rounded_full().bg(p.color("foreground")))
                })
                .child(spacer())
                .child(
                    div()
                        .flex_shrink_0()
                        .h(px(18.))
                        .px(px(7.))
                        .rounded_full()
                        .bg(p.color("muted"))
                        .text_size(px(11.))
                        .line_height(px(18.))
                        .text_color(muted)
                        .child(file.ranges.len().to_string()),
                );
        }
        Some(
            item.tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx))
                .on_click(move |_, w, cx| {
                    let _ = workspace.update(cx, |s, cx| {
                        s.apply_search(SearchAction::Open((group, hit.unwrap_or(0))), w, cx)
                    });
                }),
        )
    }
}

impl SearchTab {
    fn highlighted(
        &self,
        file: &FileMatches<'_>,
        position: Position,
        cx: &App,
    ) -> Option<(usize, usize, StyledText)> {
        let text = &file.document.text;
        let range = file.ranges.get(position.1)?;
        let row = text.offset_to_point(range.start).row;
        let start = text.line_start_offset(row);
        let end = text.line_end_offset(row);
        let pre = text.slice(start..range.start);
        let column = pre.len_chars() + 1;
        let mut label = String::new();
        if column > 41 {
            label.push('…');
        }
        label.extend(pre.chars_at(pre.char_to_byte_idx(column.saturating_sub(41))));
        let first = label.len();
        label.extend(
            text.slice(range.start..range.end.min(end))
                .chars()
                .take(120),
        );
        let last = label.len();
        let p = palette(cx);
        let replacing = self.touched && self.ready(cx);
        let mut marks = vec![(
            first..last,
            HighlightStyle {
                background_color: Some(p.color("search_match_background")),
                color: Some(p.color("foreground")),
                strikethrough: replacing.then_some(StrikethroughStyle {
                    thickness: px(1.),
                    color: None,
                }),
                ..Default::default()
            },
        )];
        if replacing
            && !self.replacement.is_empty()
            && let Ok(preview) = self
                .results
                .as_ref()?
                .model
                .replacement_at(position, &self.replacement)
        {
            label.extend(preview.chars().take(120));
            marks.push((
                last..label.len(),
                HighlightStyle {
                    background_color: Some(p.color("success_bg")),
                    color: Some(p.color("success")),
                    ..Default::default()
                },
            ));
        }
        if range.end < end {
            label.extend(text.slice(range.end..end).chars().take(80));
        }
        Some((
            row + 1,
            column,
            StyledText::new(label).with_highlights(marks),
        ))
    }
}
