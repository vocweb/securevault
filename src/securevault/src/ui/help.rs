use super::*;
use gpui_kit::component::input::{Input, InputState};
use securevault::workspace::navigation::Action as Id;

const PAGES: [(&str, &str); 6] = [
    ("hp_start", "Rocket"),
    ("hp_files", "Files"),
    ("hp_saving", "Save"),
    ("hp_import", "Import"),
    ("hp_trash", "Delete"),
    ("hp_keys", "Keyboard"),
];
const KEYS: usize = PAGES.len() - 1;

#[derive(Default)]
struct GuideWindow {
    handle: Option<AnyWindowHandle>,
    opening: bool,
}
impl Global for GuideWindow {}

pub(super) fn init(cx: &mut App) {
    cx.set_global(GuideWindow::default());
    let close = if cfg!(target_os = "macos") {
        "cmd-w"
    } else {
        "ctrl-w"
    };
    cx.bind_keys([KeyBinding::new(close, CloseTab, Some("HelpWindow"))]);
}

pub(super) fn open(keys: bool, w: &Window, cx: &mut App) {
    let origin = w.window_handle();
    let page = if keys { KEYS } else { 0 };
    let guide = cx.global::<GuideWindow>();
    if guide.opening {
        return;
    }
    if let Some(handle) = guide.handle {
        if handle == origin {
            return;
        }
        if handle
            .update(cx, |_, w, cx| {
                w.activate_window();
                if let Ok(view) = gpui_kit::base::Root::read(w, cx)
                    .view()
                    .clone()
                    .downcast::<Guide>()
                {
                    view.update(cx, |s, cx| {
                        s.origin = origin;
                        s.search
                            .update(cx, |search, cx| search.set_value("", w, cx));
                        s.select(page, cx);
                    });
                }
            })
            .is_ok()
        {
            return;
        }
    }
    cx.global_mut::<GuideWindow>().opening = true;
    let pending = open_window(window_options(1040., 740., cx), cx, move |w, cx| {
        w.activate_window();
        cx.new(|cx: &mut Context<Guide>| {
            let search = cx.new(|cx| InputState::new(w, cx).placeholder(tr(cx, "hp_search")));
            cx.observe(&search, |_, _, cx| cx.notify()).detach();
            cx.observe_global_in::<Preferences>(w, |s, w, cx| {
                s.search.update(cx, |input, cx| {
                    input.set_placeholder(tr(cx, "hp_search"), w, cx)
                });
                cx.notify();
            })
            .detach();
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            Guide {
                origin,
                page,
                search,
                focus,
                scroll: ScrollHandle::new(),
            }
        })
    });
    cx.spawn(async move |cx| {
        let result = pending.await;
        cx.update(|cx| {
            let guide = cx.global_mut::<GuideWindow>();
            guide.opening = false;
            match result {
                Ok((handle, _)) => guide.handle = Some(handle),
                Err(error) => eprintln!("{error}"),
            }
        });
    })
    .detach();
}

struct Guide {
    origin: AnyWindowHandle,
    page: usize,
    search: Entity<InputState>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

fn english(key: &str) -> &'static str {
    &LABELS[0][key]
}
impl Guide {
    fn select(&mut self, page: usize, cx: &mut Context<Self>) {
        self.page = page;
        self.scroll.set_offset(Default::default());
        cx.notify();
    }
    fn close(&self, w: &mut Window, cx: &mut App) {
        w.remove_window();
        let origin = self.origin;
        cx.defer(move |cx| {
            let _ = origin.update(cx, |_, w, _| w.activate_window());
        });
    }
    fn shortcuts(&self, cx: &App) -> Div {
        let p = palette(cx);
        let mut table = col()
            .border_1()
            .border_color(p.color("border"))
            .rounded(px(8.))
            .overflow_hidden()
            .child(
                row()
                    .h(px(28.))
                    .px(px(12.))
                    .bg(p.color("muted"))
                    .child(english("hp_action"))
                    .child(spacer())
                    .child(english("hp_shortcut")),
            );
        for (id, label) in [
            (Id::QuickOpen, "mi_quickopen"),
            (Id::CommandPalette, "mi_palette"),
            (Id::ProjectSearch, "mi_project_search"),
            (Id::Save, "mi_save"),
            (Id::SaveAs, "mi_saveas"),
            (Id::SaveAll, "mi_saveall"),
            (Id::CloseTab, "mi_closetab"),
            (Id::ToggleSidebar, "mi_sidebar"),
            (Id::PreviewMarkdown, "mi_mdpreview"),
            (Id::FocusBanner, "hp_focus"),
            (Id::OpenSettings, "mi_settings"),
        ] {
            let keys = settings::shortcut_label(id, cx);
            table = table.child(
                row()
                    .min_h(px(49.))
                    .px(px(12.))
                    .py(px(4.))
                    .border_t_1()
                    .border_color(p.color("border"))
                    .child(english(label).trim_end_matches('…'))
                    .child(spacer())
                    .when(!keys.is_empty(), |d| {
                        d.child(
                            div()
                                .rounded(px(4.))
                                .bg(p.color("muted"))
                                .px(px(6.))
                                .text_size(px(12.))
                                .child(keys),
                        )
                    }),
            );
        }
        table
    }
    fn step(&self, index: usize, next: bool, cx: &Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let key = if next { "hp_next" } else { "hp_prev" };
        row()
            .id(key)
            .h(px(30.))
            .px(px(10.))
            .gap(px(6.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.color("border"))
            .text_size(px(12.))
            .role(Role::Button)
            .cursor_pointer()
            .hover(|d| d.bg(p.color("muted")))
            .when(!next, |d| {
                d.child(icon("ArrowLeft", 14., p.color("foreground")))
            })
            .child(format!("{}: {}", tr(cx, key), english(PAGES[index].0)))
            .when(next, |d| {
                d.child(icon("ArrowRight", 14., p.color("foreground")))
            })
            .on_click(cx.listener(move |s, _, _, cx| s.select(index, cx)))
    }
}

impl Render for Guide {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let muted = p.color("muted_foreground");
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut left = col()
            .w(px(240.))
            .h_full()
            .flex_shrink_0()
            .pt(px(44.))
            .px(px(10.))
            .pb(px(12.))
            .gap(px(2.))
            .bg(p.color("sidebar_surface"))
            .border_r_1()
            .border_color(p.color("sidebar_divider"))
            .child(
                div().h(px(28.)).mb(px(10.)).child(
                    Styled::h(
                        Input::new(&self.search).aria_label(tr(cx, "hp_search")),
                        px(28.),
                    )
                    .prefix(icon("Search", 14., muted)),
                ),
            );
        let mut any = false;
        for (i, &(key, glyph)) in PAGES.iter().enumerate() {
            let title = english(key);
            if !title.to_lowercase().contains(&query) {
                continue;
            }
            any = true;
            left = left.child(
                row()
                    .id(key)
                    .role(Role::Button)
                    .aria_label(title)
                    .h(px(30.))
                    .px(px(10.))
                    .gap(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(i == self.page, |d| d.bg(p.color("list_active")))
                    .when(i != self.page, |d| {
                        d.hover(|d| d.bg(p.color("sidebar_hover")))
                    })
                    .child(icon(glyph, 15., muted))
                    .child(title)
                    .on_click(cx.listener(move |s, _, _, cx| s.select(i, cx))),
            );
        }
        if !any {
            left = left.child(
                div()
                    .px(px(10.))
                    .text_color(muted)
                    .child(tr(cx, "fl_r1_hp_none_none")),
            );
        }
        let title = row()
            .relative()
            .h(px(38.))
            .flex_shrink_0()
            .window_control_area(WindowControlArea::Drag)
            .justify_center()
            .bg(p.color("title_bar"))
            .border_b_1()
            .border_color(p.color("title_bar_border"))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(cx, "hp_title")),
            )
            .child(
                row()
                    .id("hp_close")
                    .absolute()
                    .right(px(10.))
                    .top(px(7.))
                    .h(px(24.))
                    .gap(px(6.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .role(Role::Button)
                    .aria_label(tr(cx, "hp_close_aria"))
                    .cursor_pointer()
                    .hover(|d| d.bg(p.color("muted")))
                    .child(icon("Close", 14., muted))
                    .child(tr(cx, "hp_close"))
                    .on_click(cx.listener(|s, _, w, cx| s.close(w, cx))),
            );
        let (key, glyph) = PAGES[self.page];
        let mut article = col().w_full().max_w(px(620.)).gap(px(20.)).flex_shrink_0();
        if prefs(cx).appearance.vietnamese {
            article = article.child(
                row()
                    .bg(p.color("info_bg"))
                    .rounded(px(8.))
                    .p(px(12.))
                    .gap(px(8.))
                    .child(icon("Languages", 16., p.color("primary")))
                    .child(tr(cx, "hp_lang_note")),
            );
        }
        article = article.child(
            row()
                .gap(px(12.))
                .child(
                    row()
                        .size(px(40.))
                        .justify_center()
                        .rounded(px(10.))
                        .bg(p.color("info_bg"))
                        .child(icon(glyph, 20., p.color("primary"))),
                )
                .child(
                    div()
                        .text_size(px(22.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(english(key)),
                ),
        );
        if self.page == KEYS {
            article = article.child(self.shortcuts(cx));
        } else {
            for paragraph in english(&format!("{key}_body")).split("\n\n") {
                article = article.child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(22.))
                        .child(paragraph),
                );
            }
        }
        let nav = row()
            .when(self.page > 0, |d| {
                d.child(self.step(self.page - 1, false, cx))
            })
            .child(spacer())
            .when(self.page < KEYS, |d| {
                d.child(self.step(self.page + 1, true, cx))
            });
        row()
            .size_full()
            .key_context("HelpWindow")
            .track_focus(&self.focus)
            .bg(p.color("background"))
            .text_color(p.color("foreground"))
            .text_size(px(13.))
            .on_action(cx.listener(|s, _: &CloseTab, w, cx| s.close(w, cx)))
            .on_action(cx.listener(|s, _: &Help, _, cx| s.select(0, cx)))
            .on_action(cx.listener(|s, _: &HelpKeys, _, cx| s.select(KEYS, cx)))
            .child(left)
            .child(
                col().flex_1().min_w_0().h_full().child(title).child(
                    col()
                        .id("article")
                        .track_scroll(&self.scroll)
                        .overflow_y_scroll()
                        .flex_1()
                        .min_h_0()
                        .items_center()
                        .py(px(28.))
                        .px(px(40.))
                        .child(article.child(nav)),
                ),
            )
    }
}
