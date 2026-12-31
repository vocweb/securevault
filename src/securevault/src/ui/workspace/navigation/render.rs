use super::*;
use gpui_kit::assets::{IconName, icon_assets};
use gpui_kit::base::FocusTrapElement;

icon_assets!(NavigationIcons, [Hash]);

impl Workspace {
    pub(in crate::ui::workspace) fn render_navigation(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        self.dispatch_pending_command(w, cx);
        let overlay = self.navigation.overlay.as_mut()?;
        if overlay.vietnamese != prefs(cx).appearance.vietnamese {
            overlay.refresh(cx);
        }
        let (title, placeholder, enter, glyph) = match overlay.mode {
            Mode::Files(_) => ("mi_quickopen", "p05_qo_ph", "open_file_hint", "Search"),
            Mode::Commands(_) => ("mi_palette", "pal_ph", "open_hint", "ChevronRight"),
            Mode::Line(_) => ("mi_goto", "p05_gl_ph", "p05_gl_enter", "Hash"),
        };
        let placeholder = tr(cx, placeholder);
        if overlay.input.read(cx).presentation().placeholder().as_ref() != placeholder {
            overlay
                .input
                .update(cx, |state, cx| state.set_placeholder(placeholder, w, cx));
        }
        let p = palette(cx);
        let muted = p.color("muted_foreground");
        let leading = if glyph == "Hash" {
            let bytes = NavigationIcons
                .load(&IconName::Hash.path())
                .unwrap()
                .unwrap();
            svg()
                .data(&bytes)
                .size(px(15.))
                .flex_shrink_0()
                .text_color(muted)
        } else {
            icon(glyph, 15., muted)
        };
        let field = row()
            .h(px(44.))
            .flex_shrink_0()
            .px(px(14.))
            .gap(px(8.))
            .border_b_1()
            .border_color(p.color("border"))
            .child(leading)
            .child(
                div().min_w_0().flex_1().child(
                    Styled::h(
                        Input::new(&overlay.input)
                            .aria_label(placeholder)
                            .role(Role::EditableComboBox)
                            .appearance(false)
                            .bordered(false),
                        px(42.),
                    )
                    .p_0()
                    .text_size(px(15.))
                    .line_height(px(19.)),
                ),
            );
        let mut panel = col()
            .id("navigation-picker")
            .key_context("NavigationPicker")
            .role(Role::Dialog)
            .aria_label(tr(cx, title))
            .w(px(620.).min((w.viewport_size().width - px(48.)).max(px(0.))))
            .max_h((w.viewport_size().height - px(80.)).max(px(0.)))
            .rounded(px(10.))
            .border_1()
            .border_color(p.color("popover_border"))
            .bg(p.color("popover"))
            .shadow(p.popover_shadow())
            .overflow_hidden()
            .on_mouse_down_out(cx.listener(|s, _, w, cx| {
                cx.stop_propagation();
                s.cancel_navigation(w, cx);
            }))
            .on_action(cx.listener(|s, _: &QuickOpen, _, cx| {
                if matches!(
                    s.navigation.overlay.as_ref().map(|o| &o.mode),
                    Some(Mode::Files(_))
                ) {
                    s.move_choice(1, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &CommandPalette, w, cx| {
                if s.navigation.overlay.as_ref().is_some_and(|o| {
                    matches!(o.mode, Mode::Commands(_)) && !o.input.read(cx).is_composing()
                }) {
                    s.cancel_navigation(w, cx);
                }
            }))
            .on_action(|_: &OpenSettings, _, cx| cx.stop_propagation())
            .capture_action(cx.listener(|s, _: &input::Escape, w, cx| {
                cx.stop_propagation();
                if s.navigation
                    .overlay
                    .as_ref()
                    .is_some_and(|o| !o.input.read(cx).is_composing())
                {
                    s.cancel_navigation(w, cx);
                }
            }))
            .capture_action(cx.listener(|s, _: &input::Enter, w, cx| {
                cx.stop_propagation();
                s.confirm_navigation(None, w, cx);
            }))
            .capture_action(cx.listener(|s, _: &input::MoveDown, _, cx| {
                cx.stop_propagation();
                s.move_choice(1, cx);
            }))
            .capture_action(cx.listener(|s, _: &input::MoveUp, _, cx| {
                cx.stop_propagation();
                s.move_choice(-1, cx);
            }))
            .capture_action(cx.listener(|s, _: &input::IndentInline, w, cx| {
                cx.stop_propagation();
                if let Some(o) = &s.navigation.overlay
                    && let Mode::Line(jump) = &o.mode
                    && !o.input.read(cx).is_composing()
                    && o.input.read(cx).text().len() == 0
                {
                    let value = jump.current();
                    o.input.update(cx, |field, cx| {
                        let end = value.len();
                        field.set_value(value, w, cx);
                        field.set_selected_range(end..end, cx);
                    });
                    cx.notify();
                }
            }))
            .capture_action(|_: &input::OutdentInline, _, cx| cx.stop_propagation())
            .child(field);
        let value = overlay.input.read(cx).value();
        let mut backdrop = col()
            .absolute()
            .inset_0()
            .occlude()
            .pt(px(72.))
            .items_center();
        if let Mode::Line(jump) = &overlay.mode
            && let Some(position) = jump.destination(&value, cx)
        {
            let editor = jump.editor.clone();
            let color = p.color("selection");
            backdrop = backdrop.child(
                canvas(
                    |_, _, _| (),
                    move |_, _, w, cx| {
                        let state = editor.read(cx);
                        if let Some(row) = state.row_bounds(position.line as usize) {
                            w.paint_quad(fill(row.intersect(&state.input_bounds()), color));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        if overlay.rows.is_empty() {
            let (text, error) = match &overlay.mode {
                Mode::Line(jump) => jump.hint(&value, cx),
                Mode::Commands(_) => (tr(cx, "p05_pal_none").replace("{q}", &value), false),
                Mode::Files(_) => (tr(cx, "p05_qo_none").replace("{q}", &value), false),
            };
            panel = panel.child(
                row()
                    .id("navigation-message")
                    .role(if error { Role::Alert } else { Role::Status })
                    .py(px(12.))
                    .px(px(14.))
                    .gap(px(8.))
                    .text_size(px(13.))
                    .line_height(px(16.))
                    .text_color(if error { p.color("danger") } else { muted })
                    .when(error, |d| {
                        d.child(icon("CircleAlert", 14., p.color("danger")))
                    })
                    .child(div().min_w_0().truncate().child(text)),
            );
        } else {
            panel = panel.child(overlay.list(cx));
        }
        panel = panel.child(overlay.footer(enter, cx));
        Some(backdrop.child(panel.focus_trap("navigation-trap", &overlay.container)))
    }
}

impl Overlay {
    fn list(&self, cx: &Context<Workspace>) -> Stateful<Div> {
        let p = palette(cx);
        let muted = p.color("muted_foreground");
        let hover = p.color("list_hover");
        let mut list = col()
            .id("navigation-results")
            .role(Role::ListBox)
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .max_h(px(360.))
            .min_h_0()
            .p(px(6.))
            .gap(px(1.));
        for (i, item) in self.rows.iter().enumerate() {
            if let Some(heading) = item.heading {
                list = list.child(
                    div()
                        .flex_shrink_0()
                        .pt(px(8.))
                        .px(px(10.))
                        .pb(px(4.))
                        .text_color(muted)
                        .text_size(px(11.))
                        .line_height(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr(cx, heading).to_uppercase()),
                );
            }
            let selected = i == self.selected;
            let is_file = matches!(item.target, Target::File(_));
            let label = StyledText::new(item.label.clone()).with_highlights(
                item.matches.iter().cloned().map(|r| {
                    (
                        r,
                        HighlightStyle {
                            font_weight: Some(FontWeight::BOLD),
                            ..Default::default()
                        },
                    )
                }),
            );
            let option =
                row()
                    .id(("navigation-item", i))
                    .role(Role::ListBoxOption)
                    .aria_selected(selected)
                    .aria_label(if is_file {
                        format!("{} {}", item.label, item.detail).into()
                    } else {
                        item.label.clone()
                    })
                    .h(px(32.))
                    .flex_shrink_0()
                    .py(px(4.))
                    .px(px(10.))
                    .gap(px(10.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .when(selected, |d| d.bg(p.color("list_active")))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover)))
                    .when(is_file, |d| {
                        let (glyph, token) = file_type(&item.label);
                        d.child(icon(glyph, 15., p.color(token)))
                    })
                    .child(
                        row()
                            .flex_1()
                            .min_w_0()
                            .gap(px(8.))
                            .child(div().min_w_0().truncate().text_size(px(13.)).child(label))
                            .when(is_file, |d| {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.))
                                        .text_color(muted)
                                        .child(item.detail.clone()),
                                )
                            }),
                    )
                    .when(!is_file && !item.detail.is_empty(), |d| {
                        d.child(row().flex_shrink_0().gap(px(3.)).children(
                            keycaps(&item.detail).map(|key| {
                                row()
                                    .h(px(18.))
                                    .min_w(px(18.))
                                    .px(px(4.))
                                    .justify_center()
                                    .border_1()
                                    .border_color(p.color("border"))
                                    .rounded(px(4.))
                                    .bg(p.color("muted"))
                                    .text_color(muted)
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .child(key)
                            }),
                        ))
                    })
                    .on_mouse_move(cx.listener(move |s, _, _, cx| {
                        if let Some(overlay) = s.navigation.overlay.as_mut()
                            && i < overlay.rows.len()
                            && i != overlay.selected
                        {
                            overlay.select(i, false);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |s, _, w, cx| s.confirm_navigation(Some(i), w, cx)));
            list = list.child(option);
        }
        list
    }

    fn footer(&self, enter: &str, cx: &App) -> Div {
        let p = palette(cx);
        let hint = |key, text| row().gap(px(4.)).child(tr(cx, key)).child(tr(cx, text));
        let count = self.total.to_string();
        let summary = match &self.mode {
            Mode::Files(files) if files.roots.is_empty() => {
                tr(cx, "nav_file_count").replace("{n}", &count)
            }
            Mode::Files(files) => tr(cx, "p05_qo_count")
                .replace("{n}", &count)
                .replace("{roots}", &files.roots),
            Mode::Commands(_) => tr(
                cx,
                if self.total == 1 {
                    "p05_pal_count_one"
                } else {
                    "p05_pal_count_other"
                },
            )
            .replace("{n}", &count),
            Mode::Line(_) => String::new(),
        };
        row()
            .h(px(30.))
            .flex_shrink_0()
            .px(px(14.))
            .gap(px(14.))
            .border_t_1()
            .border_color(p.color("border"))
            .bg(p.color("muted"))
            .text_color(p.color("muted_foreground"))
            .text_size(px(11.))
            .line_height(px(14.))
            .whitespace_nowrap()
            .when(!self.rows.is_empty(), |d| {
                d.child(hint("nav_arrows", "nav_hint"))
            })
            .child(hint("nav_enter", enter))
            .child(hint("nav_escape", "esc_hint"))
            .child(spacer())
            .child(div().min_w_0().truncate().child(summary))
    }
}

fn keycaps(shortcut: &str) -> impl Iterator<Item = String> + '_ {
    shortcut.split_whitespace().flat_map(|stroke| {
        let keys = stroke.trim_start_matches(['⌘', '⌃', '⌥', '⇧']);
        let modifiers = &stroke[..stroke.len() - keys.len()];
        modifiers
            .chars()
            .map(|ch| ch.to_string())
            .chain(keys.split('+').filter(|s| !s.is_empty()).map(str::to_owned))
    })
}
