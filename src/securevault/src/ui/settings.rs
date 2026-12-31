use super::*;
mod controls;
mod keymap;
mod updates;
use gpui_kit::base::FocusTrapElement;
use gpui_kit::component::{
    button::{Button, ButtonVariants},
    input::{Input, InputState, Textarea, TextareaState},
    menu::{DropdownMenu, PopupMenuItem},
};
pub(super) use keymap::{bound_action, install_keymap, keymap, keymap_mut, shortcut_label};

pub(super) fn open(cx: &mut App) {
    open_at(None, false, cx);
}

pub(super) fn open_keymap(cx: &mut App) {
    open_at(Some("set_keymap"), false, cx);
}

pub(super) fn open_about(cx: &mut App) {
    open_at(Some("set_about"), false, cx);
}

pub(super) fn import_theme(cx: &mut App) {
    open_at(Some("set_general"), true, cx);
}

fn open_at(page: Option<&'static str>, import: bool, cx: &mut App) {
    if prefs(cx).opening {
        return;
    }
    if let Some(handle) = prefs(cx).settings
        && handle
            .update(cx, |_, w, cx| {
                w.activate_window();
                if let Some(page) = page
                    && let Ok(view) = gpui_kit::base::Root::read(w, cx)
                        .view()
                        .clone()
                        .downcast::<Settings>()
                {
                    view.update(cx, |s, cx| {
                        if s.review.is_none() && s.error.is_none() && !s.keys.confirming() {
                            s.search
                                .update(cx, |search, cx| search.set_value("", w, cx));
                            s.select_page(page, w, cx);
                            if import {
                                s.pick(cx);
                            }
                        }
                    });
                }
            })
            .is_ok()
    {
        return;
    }
    cx.global_mut::<Preferences>().opening = true;
    let pending = open_window(window_options(980., 720., cx), cx, move |w, cx| {
        w.on_window_should_close(cx, |w, cx| {
            super::update::dismiss_confirmation(w, cx);
            true
        });
        cx.new(|cx| {
            let mut settings = Settings::new(w, cx);
            if let Some(page) = page {
                settings.select_page(page, w, cx);
            }
            if import {
                settings.pick(cx);
            }
            settings
        })
    });
    cx.spawn(async move |cx| {
        let result = pending.await;
        cx.update(|cx| {
            let prefs = cx.global_mut::<Preferences>();
            prefs.opening = false;
            match result {
                Ok((handle, _)) => prefs.settings = Some(handle),
                Err(e) => eprintln!("{e}"),
            }
        });
    })
    .detach();
}

struct Review {
    file: String,
    first: usize,
    draft: Appearance,
}

pub(super) struct DialogFocus {
    container: FocusHandle,
    primary: FocusHandle,
    previous: Option<FocusHandle>,
}

impl DialogFocus {
    fn new(cx: &mut App) -> Self {
        Self {
            container: cx.focus_handle(),
            primary: cx.focus_handle(),
            previous: None,
        }
    }

    pub(super) fn open(window: &mut Window, cx: &mut App) -> Self {
        let mut focus = Self::new(cx);
        focus.previous = window.focused(cx);
        window.focus(&focus.primary, cx);
        focus
    }

    pub(super) fn restore(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(previous) = self.previous.take() {
            window.focus(&previous, cx);
        }
    }
}

#[derive(Debug, PartialEq)]
enum SettingsError {
    Syntax { line: usize, column: usize },
    Format,
    Read,
    Save,
}

impl SettingsError {
    fn import(error: std::io::Error) -> Self {
        if let Some(json) = error
            .get_ref()
            .and_then(|e| e.downcast_ref::<serde_json::Error>())
        {
            Self::Syntax {
                line: json.line(),
                column: json.column(),
            }
        } else if error.kind() == std::io::ErrorKind::InvalidData {
            Self::Format
        } else {
            Self::Read
        }
    }

    fn message(&self, cx: &App) -> (&'static str, String) {
        match self {
            Self::Syntax { line, column } => (
                tr(cx, "ti_err_t"),
                tr(cx, "ti_err_d")
                    .replace("{line}", &line.to_string())
                    .replace("{column}", &column.to_string()),
            ),
            Self::Format => (tr(cx, "ti_format_t"), tr(cx, "ti_format_d").into()),
            Self::Read => (tr(cx, "ti_read_t"), tr(cx, "ti_read_d").into()),
            Self::Save => (tr(cx, "ti_save_t"), tr(cx, "ti_save_d").into()),
        }
    }
}

// 外部のテーマ名に含まれる波括弧を置換しないよう、翻訳文だけを一度走査する。
// Chỉ duyệt bản dịch một lần để không thay dấu ngoặc trong tên theme bên ngoài.
fn theme_label(template: &str, values: &[(&str, &str)]) -> String {
    let mut label = String::with_capacity(template.len());
    for part in template.split_inclusive('}') {
        if let Some((prefix, key)) = part.strip_suffix('}').and_then(|s| s.rsplit_once('{'))
            && let Some((_, value)) = values.iter().find(|(name, _)| *name == key)
        {
            label.push_str(prefix);
            label.push_str(value);
        } else {
            label.push_str(part);
        }
    }
    label
}

struct Settings {
    page: &'static str,
    keys: keymap::Page,
    licenses: Option<Entity<TextareaState>>,
    number: Option<(&'static str, Entity<InputState>, Subscription)>,
    fonts: Vec<SharedString>,
    focus: FocusHandle,
    dialog_focus: DialogFocus,
    focus_primary: bool,
    search: Entity<InputState>,
    review: Option<Review>,
    error: Option<(Option<String>, SettingsError)>,
    done: Option<usize>,
    generation: u64,
}

fn name(appearance: &Appearance, dark: bool, cx: &App) -> String {
    let (l, d) = appearance.pair();
    (if dark { d } else { l })
        .map(|i| appearance.themes()[i].name.clone())
        .unwrap_or_else(|| tr(cx, if dark { "base_dark" } else { "base_light" }).to_owned())
}

fn button_label(key: &str, size: Pixels, window: &Window, cx: &App) -> Div {
    let label = tr(cx, key);
    let mut run = window.text_style().to_run(label.len());
    run.font.weight = prefs(cx).medium;
    // GPUI の切り上げが隣接ボタンごとに累積しないようにする。
    // Làm tròn theo độ rộng chữ thực để tránh cộng dồn sai số làm tròn lên giữa các nút.
    let width = window
        .text_system()
        .layout_line(label, size, &[run], None)
        .width;
    div()
        .text_size(size)
        .font_weight(prefs(cx).medium)
        .whitespace_nowrap()
        .w(width.round())
        .child(label)
}

fn button(
    key: &'static str,
    glyph: Option<&str>,
    primary: bool,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    let p = palette(cx);
    let ghost = matches!(key, "reset_default" | "ti_other");
    let small = matches!(key, "import_theme" | "reset_default");
    let (text, hover) = if primary {
        ("primary_foreground", "primary_hover")
    } else if ghost {
        ("foreground", "list_hover")
    } else {
        ("secondary_foreground", "secondary_hover")
    };
    let fg = p.color(text);
    let hover = p.color(hover);
    row()
        .id(key)
        .tab_index(0)
        .role(Role::Button)
        .aria_label(tr(cx, key))
        .focus_visible(|s| {
            let s = if ghost {
                s.bg(p.color(if small { "background" } else { "muted" }))
            } else {
                s
            };
            s.shadow(vec![
                BoxShadow::new(px(0.), px(0.), p.color("ring")).spread_radius(px(3.)),
            ])
        })
        .flex_shrink_0()
        .rounded(px(6.))
        .gap(px(6.))
        .border_1()
        .px(px(if small { 8. } else { 14. }))
        .h(px(if small { 24. } else { 32. }))
        .line_height(px(if small { 15. } else { 16. }))
        .text_color(fg)
        .when(ghost, |d| d.border_color(transparent_black()))
        .when(!ghost, |d| {
            d.bg(p.color(if primary { "primary" } else { "secondary" }))
                .border_color(p.color(if primary { "primary" } else { "border" }))
        })
        .hover(move |s| s.bg(hover))
        .when_some(glyph, |d, g| {
            d.child(icon(g, if small { 14. } else { 16. }, fg))
        })
        .child(button_label(
            key,
            px(if small { 12. } else { 13. }),
            window,
            cx,
        ))
}

fn alert(kind: &'static str, title: String, detail: impl IntoElement, cx: &App) -> Stateful<Div> {
    let p = palette(cx);
    let fg = p.color(kind);
    row()
        .id(kind)
        .role(if kind == "danger" {
            Role::Alert
        } else {
            Role::Status
        })
        .flex_shrink_0()
        .rounded(px(8.))
        .px(px(12.))
        .py(px(10.))
        .items_start()
        .gap(px(10.))
        .bg(p.color(&format!("{kind}_bg")))
        .text_color(fg)
        .child(
            icon(
                match kind {
                    "success" => "CircleCheck",
                    "warning" => "TriangleAlert",
                    _ => "CircleAlert",
                },
                16.,
                fg,
            )
            .mt(px(1.)),
        )
        .child(
            col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .line_height(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(p.color("foreground"))
                        .child(detail),
                ),
        )
}

const SECTIONS: [(&str, &str, &[&str]); 5] = [
    (
        "set_general",
        "Settings",
        &[
            "o_lang",
            "o_appearance",
            "o_theme_l",
            "o_theme_d",
            "o_import_theme",
        ],
    ),
    (
        "set_editor",
        "Type",
        &[
            "o_font",
            "o_font_size",
            "o_tab",
            "o_hardtabs",
            "o_wrap",
            "o_lines",
            "o_ws",
            "o_brackets",
            "o_preview_tabs",
        ],
    ),
    (
        "set_files",
        "Save",
        &[
            "o_autosave",
            "o_trim",
            "o_final",
            "o_eol",
            "o_enc",
            "o_editorconfig",
            "o_restore",
        ],
    ),
    (
        "set_keymap",
        "Keyboard",
        &["open_keymap", "reset_default", "km_search", "km_test"],
    ),
    (
        "set_about",
        "Info",
        &["ab_licenses", "up_title", "up_auto", "up_check", "up_local"],
    ),
];

const LICENSES: &str = concat!(
    include_str!("../../THIRD_PARTY_NOTICES.txt"),
    "\n\n",
    include_str!("../../THIRD_PARTY_NOTICES_GRAMMARS.txt"),
    "\n\n",
    include_str!("../../THIRD_PARTY_NOTICES_PLATFORMS.txt"),
    "\n\n",
    include_str!("../../THIRD_PARTY_NOTICES_DEV.txt"),
    "\n\n",
    include_str!("../../THIRD_PARTY_NOTICES_UPSTREAM.txt"),
    "\n\n",
    include_str!("../../packaging/UPDATER_NOTICES.txt"),
);

impl Settings {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        let search = cx.new(|cx| InputState::new(w, cx));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        Self {
            page: "set_general",
            keys: keymap::Page::new(w, cx),
            licenses: None,
            number: None,
            fonts: Vec::new(),
            focus,
            dialog_focus: DialogFocus::new(cx),
            focus_primary: false,
            search,
            review: None,
            error: None,
            done: None,
            generation: 0,
        }
    }
    fn select_page(&mut self, key: &'static str, w: &mut Window, cx: &mut Context<Self>) {
        self.licenses = None;
        self.page = key;
        if key == "set_editor" && self.fonts.is_empty() {
            self.fonts = controls::monospace(cx);
        }
        if key == "set_keymap" {
            self.keys.reload(w, cx);
        }
        cx.notify();
    }

    fn about(&self, window: &Window, cx: &Context<Self>) -> Div {
        let Some(text) = &self.licenses else {
            return securevault::settings::keymap::about(
                palette(cx),
                |key| tr(cx, key).into(),
                cx.listener(|s, _, w, cx| {
                    let text = cx.new(|cx| TextareaState::new(w, cx).soft_wrap(true));
                    text.update(cx, |text, cx| text.set_value(LICENSES, w, cx));
                    w.focus(&text.focus_handle(cx), cx);
                    s.licenses = Some(text);
                    cx.notify();
                }),
            )
            .child(updates::panel(cx));
        };
        col()
            .size_full()
            .px(px(32.))
            .py(px(24.))
            .gap(px(16.))
            .child(
                row()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr(cx, "ab_licenses")),
                    )
                    .child(
                        button("ab_back", None, false, window, cx).on_click(cx.listener(
                            |s, _, w, cx| {
                                w.focus(&s.focus, cx);
                                s.select_page("set_about", w, cx);
                            },
                        )),
                    ),
            )
            .child(
                div().flex_1().min_h_0().child(
                    Textarea::new(text)
                        .aria_label(tr(cx, "ab_licenses"))
                        .readonly(true)
                        .size_full()
                        .rounded(px(8.))
                        .bg(palette(cx).color("background")),
                ),
            )
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.review = None;
        self.error = None;
        cx.notify();
    }
    fn save(&mut self, a: Appearance, cx: &mut Context<Self>) -> bool {
        self.dismiss(cx);
        if !save_appearance(a, cx) {
            self.error = Some((None, SettingsError::Save));
            self.focus_primary = true;
            return false;
        }
        true
    }
    fn pick(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let mut draft = prefs(cx).appearance.clone();
        cx.spawn(async move |this, cx| {
            let outcome = match paths.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    let path = paths.into_iter().next().unwrap();
                    let file = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let family = cx
                        .background_executor()
                        .spawn(async move { Appearance::read_family(&path) })
                        .await;
                    let review = family
                        .and_then(|value| {
                            let first = draft.themes().len();
                            draft.add_family(value)?;
                            let find = |dark| {
                                draft
                                    .themes()
                                    .iter()
                                    .enumerate()
                                    .skip(first)
                                    .find(|(_, theme)| theme.dark == dark)
                                    .map(|(i, _)| i)
                            };
                            let (l, d) = draft.pair();
                            draft.set_pair(find(false).or(l), find(true).or(d))?;
                            Ok((first, draft))
                        })
                        .map_err(SettingsError::import);
                    match review {
                        Ok((first, draft)) => Ok(Review { file, first, draft }),
                        Err(message) => Err((Some(file), message)),
                    }
                }
                Ok(Err(_)) => Err((None, SettingsError::Read)),
                _ => return,
            };
            let _ = this.update(cx, |s, cx| {
                if s.generation != generation {
                    return;
                }
                s.dismiss(cx);
                s.focus_primary = true;
                match outcome {
                    Ok(r) => s.review = Some(r),
                    Err(e) => s.error = Some(e),
                }
            });
        })
        .detach();
    }
    fn select(&self, dark: bool, review: bool, cx: &Context<Self>) -> impl IntoElement {
        let a = &prefs(cx).appearance;
        let (first, a) = if review {
            let r = self.review.as_ref().unwrap();
            (r.first, &r.draft)
        } else {
            (0, a)
        };
        let label = name(a, dark, cx);
        let (light, night) = a.pair();
        let selected = if dark { night } else { light };
        let mut choices = Vec::new();
        if !review {
            choices.push((
                None,
                tr(cx, if dark { "base_dark" } else { "base_light" }).to_owned(),
            ));
        }
        choices.extend(
            a.themes()
                .iter()
                .enumerate()
                .skip(first)
                .filter(|(_, t)| t.dark == dark)
                .map(|(i, t)| (Some(i), t.name.clone())),
        );
        let view = cx.weak_entity();
        let p = palette(cx);
        let id = match (dark, review) {
            (true, true) => "review-dark",
            (true, false) => "dark",
            (false, true) => "review-light",
            _ => "light",
        };
        Button::new(id)
            .ghost()
            .when(review, |b| b.w_full())
            .when(!review, |b| b.w(px(200.)).flex_shrink_0())
            .pl(px(10.))
            .pr(px(8.))
            .h(px(28.))
            .border_1()
            .border_color(p.color("input"))
            .rounded(px(6.))
            .bg(p.color("background"))
            .child(
                row()
                    .w_full()
                    .min_w_0()
                    .text_size(px(13.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(p.color("foreground"))
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(icon("ChevronsUpDown", 14., p.color("muted_foreground"))),
            )
            .dropdown_menu(move |mut menu, _, _| {
                for (index, text) in &choices {
                    let view = view.clone();
                    let index = *index;
                    menu = menu.item(
                        PopupMenuItem::new(text.clone())
                            .checked(index == selected)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |s, cx| {
                                    let mut a = if review {
                                        let Some(r) = &s.review else { return };
                                        r.draft.clone()
                                    } else {
                                        prefs(cx).appearance.clone()
                                    };
                                    let (l, d) = a.pair();
                                    let result = if dark {
                                        a.set_pair(l, index)
                                    } else {
                                        a.set_pair(index, d)
                                    };
                                    if result.is_err() {
                                        s.error = Some((None, SettingsError::Format));
                                        cx.notify();
                                        return;
                                    }
                                    if review {
                                        s.review.as_mut().unwrap().draft = a;
                                        cx.notify();
                                    } else {
                                        s.save(a, cx);
                                    }
                                });
                            }),
                    );
                }
                menu
            })
    }
    fn segment(&self, language: bool, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let p = palette(cx);
        let vi = prefs(cx).appearance.vietnamese;
        let mut group = row()
            .id(if language { "language" } else { "appearance" })
            .role(Role::Group)
            .aria_label(tr(cx, if language { "o_lang" } else { "o_appearance" }))
            .flex_shrink_0()
            .bg(p.color("secondary"))
            .rounded(px(7.))
            .p(px(2.))
            .gap(px(2.));
        let buttons: &[(&str, Option<&str>, Option<Choice>)] = if language {
            &[("english", None, None), ("vietnamese", None, None)]
        } else {
            &[
                ("ap_system", Some("Monitor"), Some(Choice::System)),
                ("ap_light", Some("Sun"), Some(Choice::Light)),
                ("ap_dark", Some("Moon"), Some(Choice::Dark)),
            ]
        };
        for &(key, glyph, choice) in buttons {
            let selected = choice.map_or(vi == (key == "vietnamese"), |c| {
                prefs(cx).appearance.choice() == c
            });
            let fg = p.color(if selected {
                "foreground"
            } else {
                "muted_foreground"
            });
            group = group.child(
                row()
                    .id(key)
                    .tab_index(0)
                    .role(Role::Button)
                    .aria_label(tr(cx, key))
                    .aria_selected(selected)
                    .focus_visible(|s| {
                        s.bg(p.color(if selected { "background" } else { "secondary" }))
                            .shadow(vec![
                                BoxShadow::new(px(0.), px(0.), p.color("ring"))
                                    .spread_radius(px(3.)),
                            ])
                    })
                    .h(px(24.))
                    .px(px(10.))
                    .gap(px(6.))
                    .line_height(px(15.))
                    .text_color(fg)
                    .rounded(px(5.))
                    .when(selected, |d| {
                        d.bg(p.color("background")).shadow(vec![
                            BoxShadow::new(px(0.), px(1.), p.color("overlay").alpha(0.15))
                                .blur_radius(px(1.)),
                        ])
                    })
                    .when_some(glyph, |d, g| d.child(icon(g, 13., fg)))
                    .child(button_label(key, px(12.), window, cx))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if selected {
                            return;
                        }
                        let mut a = prefs(cx).appearance.clone();
                        if let Some(c) = choice {
                            if a.select(c).is_err() {
                                s.error = Some((None, SettingsError::Format));
                                cx.notify();
                                return;
                            }
                            s.save(a, cx);
                        } else {
                            a.vietnamese = !vi;
                            if !s.save(a, cx) {
                                return;
                            }
                            menus(cx);
                        }
                    })),
            );
        }
        group
    }
    fn general(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = palette(cx);
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut group = col()
            .border_1()
            .border_color(p.color("border"))
            .rounded(px(10.))
            .bg(p.color("background"))
            .overflow_hidden();
        let show_all = query.is_empty() || tr(cx, "set_general").to_lowercase().contains(&query);
        let mut rows = [
            ("o_lang", Some("o_lang_d")),
            ("o_appearance", Some("o_appearance_d")),
            ("o_theme_l", None),
            ("o_theme_d", None),
            ("o_import_theme", Some("o_import_theme_d")),
        ]
        .into_iter()
        .enumerate()
        .filter(|(_, (key, _))| show_all || tr(cx, key).to_lowercase().contains(&query))
        .peekable();
        while let Some((i, (key, detail))) = rows.next() {
            let control =
                match i {
                    0 | 1 => self.segment(i == 0, window, cx).into_any_element(),
                    2 | 3 => self.select(i == 3, false, cx).into_any_element(),
                    _ => row()
                        .flex_shrink_0()
                        .gap(px(8.))
                        .child(
                            button("import_theme", Some("Palette"), false, window, cx)
                                .on_click(cx.listener(|s, _, _, cx| s.pick(cx))),
                        )
                        .child(button("reset_default", None, false, window, cx).on_click(
                            cx.listener(|s, _, _, cx| {
                                let mut a = prefs(cx).appearance.clone();
                                a.reset();
                                if s.save(a, cx) {
                                    s.done = None;
                                }
                            }),
                        ))
                        .into_any_element(),
                };
            group = group.child(
                row()
                    .min_h(px(61.))
                    .px(px(14.))
                    .py(px(8.))
                    .gap(px(16.))
                    .border_b_1()
                    // GPUI の矩形クリップでは最終行の罫線が角からはみ出す。
                    // GPUI cắt theo hình chữ nhật nên phải bo viền hàng cuối theo góc trong.
                    .when(rows.peek().is_none(), |d| d.rounded_b(px(9.)))
                    .border_color(p.color("border"))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(tr(cx, key))
                            .when_some(detail, |d, k| {
                                d.child(
                                    div()
                                        .text_size(px(12.))
                                        .line_height(px(16.))
                                        // macOS では行の高さを保ったまま Chromium のベースラインに合わせる。
                                        // Căn đường cơ sở theo Chromium trên macOS mà không đổi chiều cao dòng.
                                        .when(cfg!(target_os = "macos"), |d| {
                                            d.relative().top(px(-1. / window.scale_factor()))
                                        })
                                        .text_color(p.color("muted_foreground"))
                                        .child(tr(cx, k)),
                                )
                            }),
                    )
                    .child(control),
            );
        }
        let a = &prefs(cx).appearance;
        col()
            .p(px(24.))
            .px(px(32.))
            .gap(px(16.))
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(23.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(cx, "set_general")),
            )
            .when_some(self.done, |d, count| {
                d.child(div().mb(px(12.)).child(alert(
                    "success",
                    theme_label(
                        tr(cx, "ti_done_t"),
                        &[("family", a.family_name()), ("count", &count.to_string())],
                    ),
                    theme_label(
                        tr(cx, "ti_done_d"),
                        &[("light", &name(a, false, cx)), ("dark", &name(a, true, cx))],
                    ),
                    cx,
                )))
            })
            .child(group)
    }

    fn dialog(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = palette(cx);
        let muted = p.color("muted_foreground");
        let focus = &self.dialog_focus;
        if let Some((file, error)) = &self.error {
            let close = cx.listener(|s, _, _, cx| s.dismiss(cx));
            let other = (!matches!(error, SettingsError::Save)).then(|| {
                button("ti_other", Some("FolderOpen"), false, window, cx)
                    .on_click(cx.listener(|s, _, _, cx| s.pick(cx)))
            });
            return focus.error_dialog(window, cx, error, file.as_deref(), other, close);
        }
        let title = tr(cx, "ti_title");
        let mut header = dialog_header(title);
        let mut content = dialog_content();
        let mut footer = dialog_footer(cx)
            .child(
                button("ti_other", Some("FolderOpen"), false, window, cx)
                    .on_click(cx.listener(|s, _, _, cx| s.pick(cx))),
            )
            .child(spacer());
        if let Some(r) = &self.review {
            let themes = &r.draft.themes()[r.first..];
            header = header.child(dialog_description(
                muted,
                theme_label(
                    tr(cx, "ti_desc"),
                    &[
                        ("file", &r.file),
                        ("family", r.draft.family_name()),
                        ("count", &themes.len().to_string()),
                    ],
                ),
            ));
            content = content
                .child(
                    row()
                        .flex_shrink_0()
                        .gap(px(12.))
                        .children([false, true].map(|dark| {
                            col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .line_height(px(15.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(tr(cx, if dark { "ti_use_d" } else { "ti_use_l" })),
                                )
                                .child(self.select(dark, true, cx))
                        })),
                )
                .child(
                    col()
                        .flex_shrink_0()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .line_height(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child(tr(cx, "ti_in_file").to_uppercase()),
                        )
                        .child(
                            col()
                                .rounded(px(8.))
                                .overflow_hidden()
                                .border_1()
                                .border_color(p.color("border"))
                                .children(themes.iter().enumerate().map(|(index, t)| {
                                    let sample = t.palette();
                                    row()
                                        .h(px(37.))
                                        .flex_shrink_0()
                                        .gap(px(10.))
                                        .px(px(10.))
                                        .border_b_1()
                                        .when(index + 1 == themes.len(), |d| d.rounded_b(px(7.)))
                                        .border_color(p.color("border"))
                                        .child(
                                            row()
                                                .w(px(66.))
                                                .h(px(26.))
                                                .flex_shrink_0()
                                                .justify_center()
                                                .gap(px(3.))
                                                .rounded(px(5.))
                                                .border_1()
                                                .border_color(p.color("theme_swatch_border"))
                                                .bg(sample.color("editor_background"))
                                                .child(
                                                    div()
                                                        .w(px(18.))
                                                        .h(px(4.))
                                                        .rounded(px(2.))
                                                        .bg(sample.color("editor_foreground")),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(10.))
                                                        .h(px(4.))
                                                        .rounded(px(2.))
                                                        .bg(sample.color("caret")),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .font_weight(prefs(cx).medium)
                                                .child(t.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .whitespace_nowrap()
                                                .rounded(px(9.))
                                                .px(px(6.))
                                                .line_height(px(18.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_size(px(11.))
                                                .text_color(if t.dark {
                                                    muted
                                                } else {
                                                    p.color("info")
                                                })
                                                .bg(p.color(if t.dark {
                                                    "secondary"
                                                } else {
                                                    "info_bg"
                                                }))
                                                .child(tr(
                                                    cx,
                                                    if t.dark { "ap_dark_b" } else { "ap_light_b" },
                                                )),
                                        )
                                })),
                        ),
                );
            let mut invalid: Vec<_> = themes
                .iter()
                .flat_map(|t| {
                    t.warnings
                        .iter()
                        .chain(&t.invalid_colors)
                        .map(String::as_str)
                })
                .collect();
            invalid.sort_unstable();
            invalid.dedup();
            if let Some((&last, rest)) = invalid.split_last() {
                let tokens = if rest.is_empty() {
                    last.to_owned()
                } else {
                    theme_label(
                        tr(cx, "ti_warn_pair"),
                        &[("first", &rest.join(", ")), ("last", last)],
                    )
                };
                // 行末の空白が折り返し幅を消費しないよう、実際の字幅を補う。
                // Bù độ rộng thực của dấu cách cuối dòng để nó không đẩy từ trước xuống dòng.
                let detail = tr(cx, "ti_warn_d").replace("{tokens}", &tokens);
                let space = window
                    .text_system()
                    .layout_line(" ", px(12.), &[window.text_style().to_run(1)], None)
                    .width;
                let message = div().mr(-space).child(detail);
                content = content.child(alert(
                    "warning",
                    tr(cx, "ti_warn_t").replace("{count}", &invalid.len().to_string()),
                    message,
                    cx,
                ));
            }
            content = content.child(
                row()
                    .flex_shrink_0()
                    .items_start()
                    .gap(px(6.))
                    .text_color(muted)
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .child(icon("Info", 13., muted).mt(px(2.)))
                    .child(div().flex_1().min_w_0().child(tr(cx, "ti_ignored"))),
            );
            footer = footer
                .child(
                    button("cancel", None, false, window, cx)
                        .on_click(cx.listener(|s, _, _, cx| s.dismiss(cx))),
                )
                .child(
                    button("ti_import", Some("Palette"), true, window, cx)
                        .track_focus(&self.dialog_focus.primary)
                        .on_click(cx.listener(|s, _, _, cx| s.commit(cx))),
                );
        }
        focus.frame(window, cx, title, false, (header, content, footer))
    }
    fn commit(&mut self, cx: &mut Context<Self>) {
        if let Some(mut r) = self.review.take() {
            // プレビュー中でもメインウィンドウのメニューから表示モードを変更できる。
            // Người dùng vẫn có thể đổi chế độ từ menu cửa sổ chính khi đang xem trước.
            if r.draft.select(prefs(cx).appearance.choice()).is_err() {
                self.error = Some((None, SettingsError::Format));
                cx.notify();
                return;
            }
            let count = r.draft.themes().len() - r.first;
            if self.save(r.draft, cx) {
                self.done = Some(count);
            }
        }
    }
}

fn dialog_content() -> Stateful<Div> {
    col()
        .id("review-body")
        .overflow_y_scroll()
        .min_h_0()
        .p(px(20.))
        .pt(px(16.))
        .gap(px(14.))
}

fn dialog_footer(cx: &App) -> Div {
    let p = palette(cx);
    row()
        .flex_shrink_0()
        .px(px(20.))
        .py(px(14.))
        .gap(px(8.))
        .border_t_1()
        .border_color(p.color("border"))
        .rounded_b(px(11.))
        .bg(p.color("muted"))
}

fn dialog_header(title: &'static str) -> Div {
    col().flex_1().min_w_0().gap(px(4.)).child(
        div()
            .text_size(px(15.))
            .line_height(px(18.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(title),
    )
}

fn dialog_description(muted: Hsla, text: String) -> Div {
    div()
        .text_size(px(13.))
        .line_height(px(18.))
        .truncate()
        .text_color(muted)
        .child(text)
}

impl DialogFocus {
    pub(super) fn save_error(
        &self,
        window: &Window,
        cx: &App,
        close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Div {
        self.error_dialog(window, cx, &SettingsError::Save, None, None, close)
    }

    fn error_dialog(
        &self,
        window: &Window,
        cx: &App,
        error: &SettingsError,
        file: Option<&str>,
        other: Option<Stateful<Div>>,
        close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Div {
        let title = tr(
            cx,
            if matches!(error, SettingsError::Save) {
                "settings"
            } else {
                "ti_title"
            },
        );
        let mut header = dialog_header(title);
        if let Some(file) = file {
            header = header.child(dialog_description(
                palette(cx).color("muted_foreground"),
                file.to_owned(),
            ));
        }
        let (heading, detail) = error.message(cx);
        let content = dialog_content().child(alert("danger", heading.into(), detail, cx));
        let footer = dialog_footer(cx).children(other).child(spacer()).child(
            button("close", None, true, window, cx)
                .track_focus(&self.primary)
                .on_click(close),
        );
        self.frame(window, cx, title, true, (header, content, footer))
    }

    fn frame(
        &self,
        window: &Window,
        cx: &App,
        title: &'static str,
        failed: bool,
        (header, content, footer): (Div, Stateful<Div>, Div),
    ) -> Div {
        let p = palette(cx);
        let viewport = window.viewport_size();
        let width = px(if failed { 482. } else { 542. }).min(viewport.width);
        let mut body = col()
            .id("theme-dialog")
            .track_focus(&self.container)
            .tab_stop(false)
            .role(Role::Dialog)
            .aria_label(title)
            .max_h(viewport.height * 0.94)
            .w(width)
            .rounded(px(12.))
            .shadow(p.popover_shadow())
            .bg(p.color("popover"))
            .border_1()
            .border_color(p.color("popover_border"))
            .overflow_hidden();
        body = body
            .child(
                row()
                    .items_start()
                    .flex_shrink_0()
                    .p(px(20.))
                    .pb_0()
                    .gap(px(12.))
                    .child(
                        row()
                            .flex_shrink_0()
                            .size(px(36.))
                            .justify_center()
                            .rounded(px(9.))
                            .bg(p.color(if failed { "danger_bg" } else { "info_bg" }))
                            .child(icon(
                                "Palette",
                                18.,
                                p.color(if failed { "danger" } else { "info" }),
                            )),
                    )
                    .child(header),
            )
            .child(content)
            .child(footer);
        // 高さが奇数でも、枠と見本をブラウザーの 1× グリッドに揃える。
        // Neo cả hộp thoại để viền và mẫu màu khớp lưới 1× khi chiều cao lẻ.
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(p.color("overlay"))
            .child(
                anchored()
                    .anchor(Anchor::LeftCenter)
                    .position(point((viewport.width - width) / 2., viewport.height / 2.))
                    .snap_to_window()
                    .child(body.focus_trap("theme-dialog", &self.container)),
            )
    }
}

impl Render for Settings {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let modal = self.review.is_some() || self.error.is_some();
        if modal {
            if self.dialog_focus.previous.is_none() {
                self.dialog_focus.previous =
                    Some(w.focused(cx).unwrap_or_else(|| self.focus.clone()));
                self.focus_primary = true;
            }
            if std::mem::take(&mut self.focus_primary) {
                w.focus(&self.dialog_focus.primary, cx);
            }
        } else if let Some(previous) = self.dialog_focus.previous.take() {
            w.focus(&previous, cx);
        }
        let query = self.search.read(cx).value().trim().to_lowercase();
        let visible = SECTIONS.map(|(key, _, labels)| {
            query.is_empty()
                || tr(cx, key).to_lowercase().contains(&query)
                || labels
                    .iter()
                    .any(|label| tr(cx, label).to_lowercase().contains(&query))
        });
        let sections = || {
            SECTIONS
                .into_iter()
                .zip(visible)
                .filter_map(|(row, show)| show.then_some(row))
        };
        let first = sections().next();
        if let Some((page, _, _)) = first
            && !sections().any(|section| section.0 == self.page)
        {
            self.select_page(page, w, cx);
        }
        if self.page == "set_keymap" {
            self.keys.translate(w, cx);
        }
        let p = palette(cx);
        let search_label = tr(cx, "set_search");
        // Kit はヒントと補助文字に同じ色を使うため、空欄のヒントだけを分ける。
        // Kit dùng chung màu chữ phụ nên chỉ tách gợi ý khi ô tìm kiếm trống.
        let search_icon = row()
            .relative()
            .child(icon("Search", 14., p.color("muted_foreground")))
            .when(self.search.read(cx).text().len() == 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(14. + 8.))
                        .whitespace_nowrap()
                        .text_color(p.color("input_placeholder"))
                        .child(search_label),
                )
            });
        let sidebar = col()
            .w(px(241.))
            .flex_shrink_0()
            .pt(px(44.))
            .pb(px(12.))
            .px(px(10.))
            .gap(px(2.))
            .bg(p.color("sidebar_surface"))
            .text_color(p.color("sidebar_foreground"))
            .border_r_1()
            .border_color(p.color("sidebar_divider"))
            .child(
                div().h(px(30.)).mb(px(8.)).child(
                    Styled::h(Input::new(&self.search).aria_label(search_label), px(30.))
                        .px(px(10.))
                        .py_0()
                        .gap(px(8.))
                        .rounded(px(6.))
                        .bg(p.color("background"))
                        .text_size(px(13.))
                        .line_height(px(16.))
                        .prefix(search_icon),
                ),
            )
            .children(sections().map(|(key, glyph, _)| {
                row()
                    .h(px(30.))
                    .px(px(10.))
                    .gap(px(8.))
                    .rounded(px(6.))
                    .id(key)
                    .when(key == self.page, |d| d.bg(p.color("sidebar_selected")))
                    .role(Role::Button)
                    .tab_index(0)
                    .aria_label(tr(cx, key))
                    .aria_selected(key == self.page)
                    .cursor_pointer()
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.select_page(key, w, cx);
                    }))
                    .child(icon(glyph, 15., p.color("muted_foreground")))
                    .child(tr(cx, key))
            }));
        div()
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .text_size(px(13.))
            .line_height(px(16.))
            .bg(p.color("background"))
            .text_color(p.color("foreground"))
            .flex()
            .on_key_down(cx.listener(
                |s, e: &KeyDownEvent, w, cx| match e.keystroke.key.as_str() {
                    "escape" if s.review.is_some() || s.error.is_some() => s.dismiss(cx),
                    "escape" if s.keys.confirming() => s.keys.confirm(false, w, cx),
                    "escape" if s.licenses.is_some() => {
                        w.focus(&s.focus, cx);
                        s.select_page("set_about", w, cx);
                    }
                    "escape" if s.number.is_some() => {
                        s.number = None;
                        w.focus(&s.focus, cx);
                        cx.notify();
                    }
                    "escape" => {
                        super::update::dismiss_confirmation(w, cx);
                        w.remove_window();
                    }
                    _ => {}
                },
            ))
            .child(sidebar)
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        row()
                            .h(px(39.))
                            .flex_shrink_0()
                            .window_control_area(WindowControlArea::Drag)
                            .justify_center()
                            .font_weight(FontWeight::SEMIBOLD)
                            .bg(p.color("title_bar"))
                            .border_b_1()
                            .border_color(p.color("title_bar_border"))
                            .child(tr(cx, "settings")),
                    )
                    .child(
                        div()
                            .id(self.page)
                            .flex_1()
                            .min_h_0()
                            .bg(p.color("muted"))
                            .when(self.page != "set_keymap" && self.licenses.is_none(), |d| {
                                d.overflow_y_scroll()
                            })
                            .child(if first.is_none() {
                                div()
                                    .p(px(24.))
                                    .text_color(p.color("muted_foreground"))
                                    .child(
                                        tr(cx, "set_no_results")
                                            .replace("{q}", self.search.read(cx).value().trim()),
                                    )
                            } else {
                                match self.page {
                                    "set_editor" | "set_files" => self.controls(cx),
                                    "set_keymap" => self.keys.render(cx),
                                    "set_about" => self.about(w, cx),
                                    _ => self.general(w, cx),
                                }
                            }),
                    ),
            )
            .when(modal, |d| d.child(self.dialog(w, cx)))
            .children(self.keys.dialog(cx))
            .children(super::update::confirmation(w, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Appearance, SettingsError};

    #[test]
    fn imported_names_are_literal_even_when_they_contain_translation_fields() {
        let fields = [
            ("file", "{family}.json"),
            ("family", "Studio {count}"),
            ("count", "4"),
        ];
        for (labels, expected) in super::LABELS.iter().zip([
            "{family}.json · Studio {count} family · 4 themes",
            "{family}.json · họ Studio {count} · 4 theme",
        ]) {
            assert_eq!(super::theme_label(&labels["ti_desc"], &fields), expected);
        }
    }

    #[test]
    fn import_distinguishes_syntax_structure_and_read_failures() {
        let syntax = serde_json::from_str::<serde_json::Value>("{\n  ?}").unwrap_err();
        assert_eq!(
            SettingsError::import(syntax.into()),
            SettingsError::Syntax { line: 2, column: 3 }
        );
        let family = serde_json::json!({
            "name": "A",
            "themes": [{"name": "B", "appearance": "dark"}]
        });
        let error = Appearance::default().add_family(family).unwrap_err();
        assert_eq!(SettingsError::import(error), SettingsError::Format);
        for kind in [
            std::io::ErrorKind::PermissionDenied,
            std::io::ErrorKind::NotFound,
        ] {
            assert_eq!(SettingsError::import(kind.into()), SettingsError::Read);
        }
    }
}
