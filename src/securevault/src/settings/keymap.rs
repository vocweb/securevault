pub mod bindings;
pub mod file;
pub mod live;

use crate::appearance::Palette;
use gpui_kit::{
    component::{
        Theme,
        input::{Input, InputState, Textarea, TextareaState},
    },
    prelude::FluentBuilder,
    *,
};

pub struct Binding {
    pub id: SharedString,
    pub title: SharedString,
    pub keys: Vec<SharedString>,
    pub user: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum Command {
    Open,
    Reset,
    Context(usize),
}

pub enum Notice {
    Success,
    Warning,
    Info,
}

pub struct Keymap<'a> {
    pub search: &'a Entity<InputState>,
    pub json: &'a Entity<TextareaState>,
    pub tester: &'a Entity<InputState>,
    pub bindings: &'a [Binding],
    pub notice: Option<(Notice, SharedString)>,
    pub context: usize,
    pub result: Option<SharedString>,
    pub chord_hint: Option<SharedString>,
}

fn row() -> Div {
    div().flex().items_center()
}
fn col() -> Div {
    div().flex().flex_col()
}
fn button(
    key: &'static str,
    label: SharedString,
    icon: Option<&'static [u8]>,
    p: &Palette,
) -> Stateful<Div> {
    let hover = p.color(if icon.is_some() {
        "secondary_hover"
    } else {
        "list_hover"
    });
    row()
        .id(key)
        .role(Role::Button)
        .tab_index(0)
        .aria_label(label.clone())
        .h(px(32.))
        .px(px(14.))
        .gap(px(6.))
        .rounded(px(6.))
        .border_1()
        .border_color(transparent_black())
        .font_weight(FontWeight::MEDIUM)
        .when_some(icon, |d, bytes| {
            d.border_color(p.color("border"))
                .bg(p.color("secondary"))
                .child(
                    svg()
                        .data(bytes)
                        .size(px(16.))
                        .text_color(p.color("secondary_foreground")),
                )
        })
        .hover(move |s| s.bg(hover))
        .child(label)
}

impl Keymap<'_> {
    pub fn render(
        self,
        p: &Palette,
        label: impl Fn(&str) -> SharedString,
        cx: &App,
        send: impl Fn(Command, &mut Window, &mut App) + Clone + 'static,
    ) -> Div {
        let command = |cmd| {
            let send = send.clone();
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| send(cmd, w, cx)
        };
        let subtle = p.color("muted_foreground");
        let border = p.color("border");
        let mono = Theme::global(cx).mono_font_family.clone();
        let query = self.search.read(cx).value().trim().to_lowercase();
        let toolbar = row()
            .gap(px(8.))
            .flex_shrink_0()
            .child(
                div().flex_1().min_w_0().child(
                    Styled::h(
                        Input::new(self.search).aria_label(label("km_search")),
                        px(32.),
                    )
                    .prefix(
                        svg()
                            .data(include_bytes!("../../assets/icons/lucide/search.svg"))
                            .size(px(14.))
                            .text_color(subtle),
                    )
                    .text_size(px(13.))
                    .bg(p.color("background")),
                ),
            )
            .child(
                button(
                    "open_keymap",
                    label("open_keymap"),
                    Some(include_bytes!("../../assets/icons/lucide/file-code.svg")),
                    p,
                )
                .on_click(command(Command::Open)),
            )
            .child(
                button("reset_default", label("reset_default"), None, p)
                    .on_click(command(Command::Reset)),
            );
        let columns = || {
            row()
                .gap(px(12.))
                .px(px(12.))
                .flex_shrink_0()
                .border_b_1()
                .border_color(border)
        };
        let mut list = col().id("bindings").flex_1().min_h_0().overflow_y_scroll();
        let mut empty = true;
        for binding in self.bindings {
            if !query.is_empty()
                && !binding.title.to_lowercase().contains(&query)
                && !binding.id.to_lowercase().contains(&query)
            {
                continue;
            }
            empty = false;
            list = list.child(
                columns()
                    .min_h(px(40.))
                    .py(px(2.))
                    .child(
                        col()
                            .w(px(300.))
                            .min_w_0()
                            .child(
                                div()
                                    .line_height(px(16.))
                                    .truncate()
                                    .child(binding.title.clone()),
                            )
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_size(px(10.))
                                    .line_height(px(12.))
                                    .text_color(subtle)
                                    .truncate()
                                    .child(binding.id.clone()),
                            ),
                    )
                    .child(
                        row()
                            .w(px(170.))
                            .gap(px(4.))
                            .text_color(subtle)
                            .when(binding.keys.is_empty(), |d| d.child(label("km_none")))
                            .children(binding.keys.iter().map(|key| {
                                div()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(border)
                                    .bg(p.color("muted"))
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .py(px(1.))
                                    .px(px(5.))
                                    .child(key.clone())
                            })),
                    )
                    .child(
                        div()
                            .w(px(120.))
                            .text_size(px(12.))
                            .text_color(if binding.user {
                                p.color("primary")
                            } else {
                                subtle
                            })
                            .when(binding.user, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(label(if binding.user {
                                "km_user"
                            } else {
                                "km_default"
                            })),
                    ),
            );
        }
        let table = col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .border_1()
            .border_color(border)
            .rounded(px(8.))
            .bg(p.color("background"))
            .overflow_hidden()
            .child(
                columns()
                    .h(px(28.))
                    .bg(p.color("muted"))
                    .text_size(px(11.))
                    .text_color(subtle)
                    .font_weight(FontWeight::SEMIBOLD)
                    .children(
                        [("km_action", 300.), ("km_key", 170.), ("km_source", 120.)]
                            .map(|(k, width)| div().w(px(width)).child(label(k))),
                    ),
            )
            .child(list.when(empty, |d| {
                d.child(div().py(px(16.)).px(px(12.)).text_color(subtle).child(
                    label("km_none_match").replace("{q}", self.search.read(cx).value().trim()),
                ))
            }));
        let file = col()
            .w(px(250.))
            .min_h_0()
            .flex_shrink_0()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label("km_file")),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .text_color(subtle)
                    .child(label("km_file_d")),
            )
            .child(
                div().flex_1().min_h_0().child(
                    Textarea::new(self.json)
                        .aria_label(label("km_file"))
                        .size_full()
                        .p(px(8.))
                        .rounded(px(8.))
                        .font_family(mono)
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .bg(p.color("background")),
                ),
            );
        let contexts = row()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(7.))
            .bg(p.color("muted"))
            .children(
                [
                    "km_ctx_editor",
                    "km_ctx_tree",
                    "km_ctx_search",
                    "km_ctx_dialog",
                ]
                .into_iter()
                .enumerate()
                .map(|(i, k)| {
                    row()
                        .id(k)
                        .tab_index(0)
                        .h(px(24.))
                        .px(px(9.))
                        .rounded(px(5.))
                        .role(Role::RadioButton)
                        .aria_selected(i == self.context)
                        .text_color(subtle)
                        .when(i == self.context, |d| {
                            d.bg(p.color("list_active"))
                                .text_color(p.color("foreground"))
                        })
                        .child(label(k))
                        .on_click(command(Command::Context(i)))
                }),
            );
        let tester = col()
            .border_1()
            .border_color(border)
            .rounded(px(8.))
            .bg(p.color("background"))
            .p(px(10.))
            .gap(px(6.))
            .text_size(px(12.))
            .flex_shrink_0()
            .child(
                row()
                    .gap(px(10.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label("km_test")),
                    )
                    .child(
                        div().w(px(170.)).child(
                            Styled::h(
                                Input::new(self.tester).aria_label(label("km_test")),
                                px(28.),
                            )
                            .bg(p.color("muted"))
                            .text_size(px(12.)),
                        ),
                    )
                    .child(div().text_color(subtle).child(label("km_ctx")))
                    .child(contexts),
            )
            .when_some(self.result, |d, text| {
                d.child(div().id("keymap-result").role(Role::Status).child(text))
            })
            .when_some(self.chord_hint, |d, text| {
                d.child(div().text_size(px(11.)).text_color(subtle).child(text))
            });
        col()
            .size_full()
            .py(px(20.))
            .px(px(24.))
            .gap(px(12.))
            .text_size(px(13.))
            .line_height(px(16.))
            .text_color(p.color("foreground"))
            .bg(p.color("muted"))
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(23.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label("set_keymap")),
            )
            .child(toolbar)
            .when_some(self.notice, |d, (kind, text)| {
                let (color, bg, icon): (_, _, &'static [u8]) = match kind {
                    Notice::Success => (
                        "success",
                        "success_bg",
                        include_bytes!("../../assets/icons/lucide/circle-check.svg"),
                    ),
                    Notice::Warning => (
                        "warning",
                        "warning_bg",
                        include_bytes!("../../assets/icons/lucide/triangle-alert.svg"),
                    ),
                    Notice::Info => (
                        "info",
                        "info_bg",
                        include_bytes!("../../assets/icons/lucide/info.svg"),
                    ),
                };
                let fg = p.color(color);
                d.child(
                    row()
                        .id("keymap-notice")
                        .role(Role::Status)
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .bg(p.color(bg))
                        .text_color(fg)
                        .line_height(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(svg().data(icon).size(px(16.)).text_color(fg))
                        .child(text),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(12.))
                    .child(table)
                    .child(file),
            )
            .child(tester)
    }
}

pub struct Reset {
    cancel: FocusHandle,
    reset: FocusHandle,
    container: FocusHandle,
    previous: Option<FocusHandle>,
}

impl Reset {
    pub fn open(w: &mut Window, cx: &mut App) -> Self {
        let previous = w.focused(cx);
        let cancel = cx.focus_handle().tab_stop(true);
        w.focus(&cancel, cx);
        Self {
            cancel,
            reset: cx.focus_handle().tab_stop(true),
            container: cx.focus_handle(),
            previous,
        }
    }

    pub fn restore(self, w: &mut Window, cx: &mut App) {
        if let Some(handle) = self.previous {
            w.focus(&handle, cx);
        }
    }

    pub fn render(
        &self,
        p: &Palette,
        label: impl Fn(&str) -> SharedString,
        respond: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
    ) -> Div {
        use gpui_kit::base::FocusTrapElement;
        let action = |reset: bool| {
            let (key, handle, bg, fg) = if reset {
                ("reset_default", &self.reset, "danger_bg", "danger")
            } else {
                ("cancel", &self.cancel, "primary", "primary_foreground")
            };
            let send = respond.clone();
            let ring = p.color("ring");
            row()
                .id(("reset-choice", usize::from(reset)))
                .role(Role::Button)
                .track_focus(handle)
                .h(px(32.))
                .px(px(14.))
                .rounded(px(6.))
                .bg(p.color(bg))
                .text_color(p.color(fg))
                .font_weight(FontWeight::MEDIUM)
                .focus(move |s| {
                    s.shadow(vec![
                        BoxShadow::new(px(0.), px(0.), ring).spread_radius(px(2.)),
                    ])
                })
                .child(label(key))
                .on_click(move |_, w, cx| send(reset, w, cx))
        };
        let footer = row()
            .justify_end()
            .px(px(20.))
            .py(px(14.))
            .gap(px(8.))
            .border_t_1()
            .border_color(p.color("border"))
            .rounded_b(px(11.))
            .bg(p.color("muted"))
            .child(action(true))
            .child(action(false));
        let reset = self.reset.clone();
        let cancel = self.cancel.clone();
        let panel = col()
            .id("keymap-reset")
            .track_focus(&self.container)
            .role(Role::Dialog)
            .aria_label(label("km_reset_t"))
            .w(px(400.))
            .border_1()
            .border_color(p.color("popover_border"))
            .rounded(px(12.))
            .bg(p.color("popover"))
            .shadow(p.popover_shadow())
            .text_size(px(13.))
            .text_color(p.color("foreground"))
            .child(
                col()
                    .p(px(20.))
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label("km_reset_t")),
                    )
                    .child(
                        div()
                            .line_height(px(18.))
                            .text_color(p.color("muted_foreground"))
                            .child(label("km_reset_d")),
                    ),
            )
            .child(footer)
            .on_key_down(move |e: &KeyDownEvent, w, cx| {
                cx.stop_propagation();
                if e.is_held {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "escape" => respond(false, w, cx),
                    "tab" => {
                        w.prevent_default();
                        w.focus(if reset.is_focused(w) { &cancel } else { &reset }, cx);
                    }
                    _ => (),
                }
            });
        row()
            .absolute()
            .inset_0()
            .occlude()
            .justify_center()
            .bg(p.color("overlay"))
            .child(panel.focus_trap("keymap-reset-focus", &self.container))
    }
}

pub fn about(
    p: &Palette,
    label: impl Fn(&str) -> SharedString,
    licenses: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let heading = || {
        div()
            .text_size(px(20.))
            .line_height(px(23.))
            .font_weight(FontWeight::SEMIBOLD)
    };
    col()
        .px(px(32.))
        .py(px(24.))
        .gap(px(16.))
        .text_size(px(13.))
        .line_height(px(16.))
        .text_color(p.color("foreground"))
        .child(heading().child(label("set_about")))
        .child(
            row()
                .mt(px(12.))
                .gap(px(16.))
                .child(
                    row()
                        .size(px(72.))
                        .rounded(px(18.))
                        .bg(p.color("primary"))
                        .shadow_md()
                        .justify_center()
                        .child(
                            svg()
                                .data(include_bytes!("../../assets/logo/mark-white.svg"))
                                .size(px(46.))
                                .text_color(p.color("primary_foreground")),
                        ),
                )
                .child(
                    col()
                        .gap(px(4.))
                        .child(heading().child(label("app_name")))
                        .child(div().text_color(p.color("muted_foreground")).child(
                            label("ab_version_r1").replace("{version}", env!("CARGO_PKG_VERSION")),
                        )),
                ),
        )
        .child(
            div()
                .max_w(px(520.))
                .line_height(px(19.))
                .child(label("ab_d_r1")),
        )
        .child(
            row().child(
                button(
                    "ab_licenses",
                    label("ab_licenses"),
                    Some(include_bytes!("../../assets/icons/lucide/scroll-text.svg")),
                    p,
                )
                .on_click(licenses),
            ),
        )
}
