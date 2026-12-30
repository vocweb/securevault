use crate::appearance::Palette;
use gpui_kit::component::{
    button::{Button, ButtonVariants},
    input::{Input, InputState},
    menu::{DropdownMenu, PopupMenuItem},
};
use gpui_kit::{prelude::FluentBuilder, *};

pub fn switch(
    id: &'static str,
    label: SharedString,
    on: bool,
    disabled: bool,
    p: &Palette,
    change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    gpui_kit::base::Switch::new(id)
        .checked(on)
        .disabled(disabled)
        .accessibility_label(label)
        .tab_index(0)
        .flex()
        .items_center()
        .w(px(32.))
        .h(px(18.))
        .p(px(2.))
        .rounded(px(9.))
        .bg(p.color(if on { "primary" } else { "switch" }))
        .when(on, |d| d.justify_end())
        .child(
            div()
                .size(px(14.))
                .rounded(px(7.))
                .bg(p.color("primary_foreground"))
                .shadow_sm(),
        )
        .on_change(move |on, _, w, cx| change(on, w, cx))
}

pub struct Files {
    pub autosave: bool,
    pub trim: bool,
    pub final_newline: bool,
    pub endings: SharedString,
    pub encoding: SharedString,
    pub editorconfig: bool,
    pub restore_on_startup: bool,
}

pub struct Editor {
    pub font: SharedString,
    pub size: f32,
    pub tab: usize,
    pub hard_tabs: bool,
    pub wrap: SharedString,
    pub lines: bool,
    pub whitespace: SharedString,
    pub brackets: bool,
    pub preview: bool,
}

pub enum Section {
    Files(Files),
    Editor(Editor),
}

#[derive(Clone, Copy, Debug)]
pub enum Change {
    Toggle(bool),
    Select(usize),
    Step(i8),
    EditNumber,
}

enum Control {
    Switch(bool),
    Select(SharedString, f32),
    Number(SharedString),
}

fn row() -> Div {
    div().flex().items_center()
}

pub fn section(
    section: Section,
    p: &Palette,
    label: impl Fn(&str) -> SharedString,
    query: &str,
    choices: impl Fn(&str) -> Vec<SharedString>,
    editing: Option<(&str, &Entity<InputState>)>,
    change: impl Fn(&'static str, Change, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    use Control::*;
    let files = matches!(section, Section::Files(_));
    let title = label(if files { "set_files" } else { "set_editor" });
    let query = query.trim().to_lowercase();
    let all = query.is_empty() || title.to_lowercase().contains(&query);
    let mut group = div()
        .flex()
        .flex_col()
        .border_1()
        .border_color(p.color("border"))
        .rounded(px(10.))
        .bg(p.color("background"))
        .overflow_hidden();
    let mut visible = false;
    let mut item = |key: &'static str, detail: Option<&str>, control: Control| {
        let text = label(key);
        if !all && !text.to_lowercase().contains(&query) {
            return;
        }
        visible = true;
        let click = |event| {
            let change = change.clone();
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| change(key, event, w, cx)
        };
        let base = row()
            .id(key)
            .aria_label(text.clone())
            .tab_index(0)
            .flex_shrink_0();
        let border = p.color("input");
        let subtle = p.color("muted_foreground");
        let control = match control {
            Switch(on) => {
                let change = change.clone();
                switch(key, text.clone(), on, false, p, move |on, w, cx| {
                    change(key, Change::Toggle(on), w, cx)
                })
                .into_any_element()
            }
            Select(value, width) => {
                let options = choices(key);
                let change = change.clone();
                Button::new(key)
                    .ghost()
                    .w(px(width))
                    .h(px(28.))
                    .pl(px(10.))
                    .pr(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(border)
                    .bg(p.color("background"))
                    .child(
                        row()
                            .w_full()
                            .gap(px(8.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::NORMAL)
                            .child(div().flex_1().min_w_0().truncate().child(value.clone()))
                            .child(
                                svg()
                                    .data(include_bytes!(
                                        "../../assets/icons/lucide/chevrons-up-down.svg"
                                    ))
                                    .size(px(14.))
                                    .text_color(subtle),
                            ),
                    )
                    .dropdown_menu(move |mut menu, _, _| {
                        for (index, option) in options.iter().enumerate() {
                            let change = change.clone();
                            menu = menu.item(
                                PopupMenuItem::new(option.clone())
                                    .checked(*option == value)
                                    .on_click(move |_, w, cx| {
                                        change(key, Change::Select(index), w, cx)
                                    }),
                            );
                        }
                        menu
                    })
                    .into_any_element()
            }
            Number(value) => {
                let step = |delta, bytes: &'static [u8]| {
                    row()
                        .id((key, usize::from(delta > 0)))
                        .role(Role::Button)
                        .tab_index(0)
                        .size(px(20.))
                        .rounded(px(6.))
                        .justify_center()
                        .child(svg().data(bytes).size(px(14.)).text_color(subtle))
                        .on_click(click(Change::Step(delta)))
                };
                row()
                    .px(px(2.))
                    .h(px(30.))
                    .border_1()
                    .border_color(border)
                    .rounded(px(6.))
                    .child(step(
                        -1,
                        include_bytes!("../../assets/icons/lucide/minus.svg"),
                    ))
                    .child(
                        if let Some((_, state)) = editing.filter(|(k, _)| *k == key) {
                            Input::new(state)
                                .w(px(36.))
                                .px_0()
                                .py_0()
                                .into_any_element()
                        } else {
                            base.w(px(36.))
                                .justify_center()
                                .child(value)
                                .on_click(click(Change::EditNumber))
                                .into_any_element()
                        },
                    )
                    .child(step(
                        1,
                        include_bytes!("../../assets/icons/lucide/plus.svg"),
                    ))
                    .into_any_element()
            }
        };
        group.extend(std::iter::once(
            row()
                .min_h(px(61.))
                .flex_shrink_0()
                .py(px(8.))
                .px(px(14.))
                .gap(px(16.))
                .border_b_1()
                .border_color(p.color("border"))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(text)
                        .when_some(detail, |d, k| {
                            d.child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(subtle)
                                    .child(label(k)),
                            )
                        }),
                )
                .child(control)
                .into_any_element(),
        ));
    };
    match section {
        Section::Files(f) => {
            item("o_autosave", Some("o_autosave_d"), Switch(f.autosave));
            item("o_trim", Some("o_trim_d"), Switch(f.trim));
            item("o_final", None, Switch(f.final_newline));
            item("o_eol", None, Select(f.endings, 140.));
            item("o_enc", None, Select(f.encoding, 140.));
            item("o_editorconfig", None, Switch(f.editorconfig));
            item(
                "o_restore",
                Some("o_restore_d"),
                Switch(f.restore_on_startup),
            );
        }
        Section::Editor(e) => {
            item("o_font", None, Select(e.font, 180.));
            item("o_font_size", None, Number(e.size.to_string().into()));
            item("o_tab", None, Number(e.tab.to_string().into()));
            item("o_hardtabs", None, Switch(e.hard_tabs));
            item("o_wrap", None, Select(e.wrap, 260.));
            item("o_lines", None, Switch(e.lines));
            item("o_ws", None, Select(e.whitespace, 180.));
            item("o_brackets", None, Switch(e.brackets));
            item(
                "o_preview_tabs",
                Some("o_preview_tabs_d"),
                Switch(e.preview),
            );
        }
    }
    div()
        .flex()
        .flex_col()
        .p(px(24.))
        .px(px(32.))
        .text_size(px(13.))
        .line_height(px(16.))
        .text_color(p.color("foreground"))
        .child(
            div()
                .text_size(px(20.))
                .line_height(px(23.))
                .font_weight(FontWeight::SEMIBOLD)
                .mb(px(16.))
                .child(title),
        )
        .when(visible, |d| d.child(group))
        .when(files && all, |d| {
            d.child(
                row()
                    .items_start()
                    .mt(px(12.))
                    .px(px(12.))
                    .py(px(10.))
                    .gap(px(10.))
                    .rounded(px(8.))
                    .bg(p.color("info_bg"))
                    .text_color(p.color("info"))
                    .child(
                        svg()
                            .data(include_bytes!("../../assets/icons/lucide/history.svg"))
                            .size(px(16.))
                            .mt(px(1.))
                            .flex_shrink_0()
                            .text_color(p.color("info")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label("o_drafts_r1")),
                    ),
            )
        })
}
