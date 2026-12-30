use super::Palette;
use gpui_kit::{base::FocusTrapElement, prelude::FluentBuilder, *};

pub enum Tone {
    Info,
    Warning,
    Danger,
}

pub struct Action {
    pub label: SharedString,
    pub destructive: bool,
}

pub struct Dialog {
    pub title: SharedString,
    pub message: SharedString,
    pub tone: Tone,
    pub icon: &'static [u8],
    pub actions: Vec<Action>,
    pub default: usize,
    pub cancel: usize,
}

pub struct AppDialog {
    container: FocusHandle,
    previous: Option<FocusHandle>,
    buttons: Vec<FocusHandle>,
    picker: Option<ChoiceList>,
    first: usize,
    navigated: std::rc::Rc<std::cell::Cell<bool>>,
    answered: bool,
}

impl AppDialog {
    pub fn open(count: usize, first: usize, w: &mut Window, cx: &mut App) -> Self {
        let buttons: Vec<_> = (0..count)
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
        let previous = w.focused(cx);
        w.focus(&buttons[first], cx);
        Self {
            container: cx.focus_handle(),
            previous,
            buttons,
            picker: None,
            first,
            navigated: Default::default(),
            answered: false,
        }
    }

    pub fn with_choices(
        mut self,
        choices: &'static [&'static str],
        current: usize,
        w: &mut Window,
        cx: &mut App,
    ) -> Self {
        let list = ChoiceList::new(choices, current, cx);
        w.focus(&list.focus, cx);
        self.buttons.push(list.focus.clone());
        self.picker = Some(list);
        self
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.picker.as_ref().map(|list| list.selected.get())
    }

    pub fn choice_body(
        &self,
        current: SharedString,
        hint: SharedString,
        p: &Palette,
    ) -> Option<AnyElement> {
        self.picker
            .as_ref()
            .map(|list| list.render(current, hint, p).into_any_element())
    }

    pub fn identity(&self) -> FocusHandle {
        self.container.clone()
    }

    pub fn answer(&mut self, w: &mut Window, cx: &mut App) -> bool {
        if self.answered {
            return false;
        }
        self.answered = true;
        if let Some(previous) = self.previous.take() {
            w.focus(&previous, cx);
        }
        true
    }

    pub fn render(
        &self,
        spec: Dialog,
        body: Option<AnyElement>,
        palette: &Palette,
        w: &Window,
        respond: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    ) -> Div {
        let p = palette;
        let (bg, fg) = match spec.tone {
            Tone::Info => ("info_bg", "info"),
            Tone::Warning => ("warning_bg", "warning"),
            Tone::Danger => ("danger_bg", "danger"),
        };
        let header = div()
            .flex()
            .gap(px(12.))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(36.))
                    .flex_shrink_0()
                    .rounded(px(9.))
                    .bg(p.color(bg))
                    .child(svg().data(spec.icon).size(px(18.)).text_color(p.color(fg))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(spec.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .text_color(p.color("muted_foreground"))
                            .child(spec.message),
                    ),
            );
        let mut footer = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(8.))
            .py(px(14.))
            .px(px(20.))
            .border_t_1()
            .border_color(p.color("border"))
            .bg(p.color("muted"))
            .rounded_b(px(11.));
        let mut spacer = false;
        let action_count = spec.actions.len();
        for (index, action) in spec.actions.into_iter().enumerate() {
            if !action.destructive && !spacer {
                footer = footer.child(div().flex_1());
                spacer = true;
            }
            let (background, foreground, hover) = if index == spec.default {
                ("primary", "primary_foreground", "primary_hover")
            } else if action.destructive {
                ("danger_bg", "danger", "danger_bg")
            } else {
                ("secondary", "secondary_foreground", "secondary_hover")
            };
            let hover = p.color(hover);
            let respond = respond.clone();
            let ring = p.color("ring");
            footer = footer.child(
                div()
                    .id(("dialog-action", index))
                    .role(Role::Button)
                    .aria_label(action.label.clone())
                    .track_focus(&self.buttons[index])
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(32.))
                    .px(px(14.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.color(if index == spec.default || action.destructive {
                        background
                    } else {
                        "border"
                    }))
                    .text_size(px(13.))
                    .line_height(px(16.))
                    .font_weight(if cfg!(target_os = "macos") {
                        FontWeight(FontWeight::MEDIUM.0 + 1.)
                    } else {
                        FontWeight::MEDIUM
                    })
                    .bg(p.color(background))
                    .text_color(p.color(foreground))
                    .hover(move |s| s.bg(hover))
                    .focus(move |s| {
                        s.shadow(vec![
                            BoxShadow::new(px(0.), px(0.), ring).spread_radius(px(2.)),
                        ])
                    })
                    .on_click(move |_, w, cx| {
                        cx.stop_propagation();
                        respond(index, w, cx);
                    })
                    .child(action.label),
            );
        }
        let buttons = self.buttons.clone();
        let navigated = self.navigated.clone();
        let first = self.first;
        let picker = self.picker.clone();
        let size = w.viewport_size();
        let panel = div()
            .id("app-dialog")
            .role(if picker.is_some() {
                Role::Dialog
            } else {
                Role::AlertDialog
            })
            .aria_label(spec.title)
            .track_focus(&self.container)
            .flex()
            .flex_col()
            // HTMLのcontent-box寸法に含まれない1px枠を、GPUIのborder-boxへ換算する。
            // Quy đổi viền 1 px nằm ngoài content-box HTML sang kích thước border-box GPUI.
            .w(px(462.).min(size.width - px(38.)))
            .max_h(size.height - px(78.))
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(p.color("popover_border"))
            .bg(p.color("popover"))
            .text_color(p.color("foreground"))
            .shadow(p.popover_shadow())
            .on_key_down(move |event: &KeyDownEvent, w, cx| {
                cx.stop_propagation();
                if event.is_held {
                    return;
                }
                let active = buttons.iter().position(|h| h.is_focused(w));
                match event.keystroke.key.as_str() {
                    "escape" => respond(spec.cancel, w, cx),
                    "up" | "down" if picker.is_some() => {
                        if let Some(list) = &picker {
                            if !list.focus.is_focused(w) {
                                return;
                            }
                            let len = list.choices.len();
                            let delta = if event.keystroke.key == "up" {
                                len - 1
                            } else {
                                1
                            };
                            list.select((list.selected.get() + delta) % len, w, cx);
                        }
                    }
                    "enter" | "space" => {
                        let focused = active.filter(|&i| i < action_count);
                        let focused = focused.filter(|&index| {
                            index != first || event.keystroke.key != "enter" || navigated.get()
                        });
                        if event.keystroke.key == "enter" || focused.is_some() {
                            respond(focused.unwrap_or(spec.default), w, cx);
                        }
                    }
                    "tab" => {
                        w.prevent_default();
                        navigated.set(true);
                        let delta = if event.keystroke.modifiers.shift {
                            buttons.len() - 1
                        } else {
                            1
                        };
                        w.focus(
                            &buttons[(active.unwrap_or(spec.default) + delta) % buttons.len()],
                            cx,
                        );
                    }
                    _ => (),
                }
            })
            .child(
                div()
                    .id("dialog-body")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(20.))
                    .gap(px(14.))
                    .child(header)
                    .when_some(body, |d, b| d.child(b)),
            )
            .child(footer);
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.color("overlay"))
            .child(panel.focus_trap("app-dialog-trap", &self.container))
    }
}

#[derive(Clone)]
struct ChoiceList {
    choices: &'static [&'static str],
    current: usize,
    selected: std::rc::Rc<std::cell::Cell<usize>>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl ChoiceList {
    fn new(choices: &'static [&'static str], index: usize, cx: &mut App) -> Self {
        let scroll = ScrollHandle::new();
        scroll.scroll_to_item(index);
        Self {
            choices,
            current: index,
            selected: std::rc::Rc::new(std::cell::Cell::new(index)),
            focus: cx.focus_handle().tab_stop(true),
            scroll,
        }
    }

    fn select(&self, index: usize, w: &mut Window, cx: &mut App) {
        self.selected.set(index);
        self.scroll.scroll_to_item(index);
        w.focus(&self.focus, cx);
        w.refresh();
    }

    fn render(&self, current: SharedString, hint: SharedString, p: &Palette) -> Div {
        let hover = p.color("list_hover");
        let ring = p.color("ring");
        let rows = self.choices.iter().enumerate().map(|(index, &label)| {
            let list = self.clone();
            let selected = self.selected.get() == index;
            div()
                .id(("choice", index))
                .role(Role::RadioButton)
                .aria_label(label)
                .aria_selected(selected)
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(8.))
                .h(px(28.))
                .px(px(8.))
                .rounded(px(5.))
                .cursor_pointer()
                .border_2()
                .border_color(transparent_black())
                .when(selected, |row| {
                    row.track_focus(&self.focus)
                        .bg(p.color("list_active"))
                        .focus(move |row| row.border_color(ring))
                })
                .when(!selected, |row| row.hover(move |row| row.bg(hover)))
                .on_click(move |_, w, cx| list.select(index, w, cx))
                .child(
                    div()
                        .size(px(14.))
                        .rounded_full()
                        .border_1()
                        .border_color(p.color("input"))
                        .bg(p.color("background"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(selected, |dot| {
                            dot.child(div().size(px(6.)).rounded_full().bg(p.color("primary")))
                        }),
                )
                .child(div().text_size(px(13.)).child(label))
                .when(index == self.current, |row| {
                    row.child(
                        div()
                            .ml_auto()
                            .text_size(px(11.))
                            .text_color(p.color("muted_foreground"))
                            .child(current.clone()),
                    )
                })
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .border_1()
                    .border_color(p.color("border"))
                    .rounded(px(8.))
                    .p(px(6.))
                    .child(
                        div()
                            .id("choice-list")
                            .role(Role::RadioGroup)
                            .track_scroll(&self.scroll)
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .h(px(115.))
                            .children(rows),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(15.))
                    .text_color(p.color("muted_foreground"))
                    .child(hint),
            )
    }
}

#[derive(Clone)]
pub struct DocumentRow {
    pub icon: &'static [u8],
    pub color: Hsla,
    pub name: SharedString,
    pub directory: SharedString,
    pub reason: Option<(SharedString, Hsla)>,
}

pub fn documents(
    rows: impl IntoIterator<Item = DocumentRow>,
    p: &Palette,
    cx: &App,
) -> Stateful<Div> {
    let mono = gpui_kit::component::Theme::global(cx)
        .mono_font_family
        .clone();
    div()
        .id("dialog-documents")
        .flex()
        .flex_col()
        .max_h(px(220.))
        .overflow_y_scroll()
        .px(px(12.))
        .border_1()
        .border_color(p.color("border"))
        .rounded(px(8.))
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .gap(px(8.))
                .py(px(6.))
                .when(index > 0, |d| {
                    d.border_t_1().border_color(p.color("border"))
                })
                .child(
                    svg()
                        .data(row.icon)
                        .size(px(14.))
                        .flex_shrink_0()
                        .text_color(row.color),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .line_height(px(17.))
                                .child(div().text_size(px(13.)).child(row.name))
                                .child(
                                    div()
                                        .font_family(mono.clone())
                                        .text_size(px(12.))
                                        .text_color(p.color("muted_foreground"))
                                        .child(row.directory),
                                ),
                        )
                        .when_some(row.reason, |d, (reason, color)| {
                            d.child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(color)
                                    .child(reason),
                            )
                        }),
                )
        }))
}

pub fn path_block(
    label: SharedString,
    directory: SharedString,
    name: SharedString,
    p: &Palette,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .px(px(10.))
        .py(px(8.))
        .gap(px(4.))
        .border_1()
        .rounded(px(8.))
        .border_color(p.color("border"))
        .bg(p.color("muted"))
        .text_color(p.color("muted_foreground"))
        .child(
            div()
                .text_size(px(11.))
                .line_height(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(
            div()
                .font_family(
                    gpui_kit::component::Theme::global(cx)
                        .mono_font_family
                        .clone(),
                )
                .text_size(px(12.))
                .line_height(px(17.))
                .child(
                    StyledText::new(format!("{directory}{name}")).with_highlights([(
                        directory.len()..directory.len() + name.len(),
                        HighlightStyle {
                            color: Some(p.color("foreground")),
                            font_weight: Some(FontWeight::SEMIBOLD),
                            ..Default::default()
                        },
                    )]),
                ),
        )
}
