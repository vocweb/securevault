use super::*;
use securevault::local::Disk;
use std::time::Duration;

#[derive(Clone, Default)]
pub(super) struct Alert {
    pub(super) disk: Option<Disk>,
    pub(super) note: Option<&'static str>,
    pub(super) busy: Option<&'static str>,
    pub(super) pending: bool,
}

struct Action {
    id: &'static str,
    label: &'static str,
    glyph: Option<&'static str>,
}

const SAVE_AS: Action = Action {
    id: "save_as",
    label: "save_as",
    glyph: None,
};
const CHANGED: &[Action] = &[
    Action {
        id: "reload",
        label: "p04_reload",
        glyph: Some("RefreshCw"),
    },
    Action {
        id: "overwrite",
        label: "p04_overwrite",
        glyph: None,
    },
    SAVE_AS,
];
const DELETED: &[Action] = &[
    Action {
        id: "recreate",
        label: "p04_recreate",
        glyph: Some("FilePlus"),
    },
    SAVE_AS,
];

fn spinner(color: Hsla, cx: &App) -> AnyElement {
    let glyph = icon("LoaderCircle", 14., color);
    if cx.reduce_motion() {
        return glyph.into_any_element();
    }
    glyph
        .with_animation(
            "writing",
            Animation::new(Duration::from_secs(1)).repeat(),
            |s, delta| s.with_transformation(Transformation::rotate(percentage(delta))),
        )
        .into_any_element()
}

impl Workspace {
    pub(super) fn display_name(&self, index: usize, cx: &App) -> String {
        let doc = &self.docs[index];
        let Some(path) = &doc.path else {
            return doc.name(cx);
        };
        // 同じ親フォルダ名が続く場合にも、別のファイルを上書きしないために区別する。
        // Phân biệt cả khi trùng tên thư mục cha để tránh ghi đè nhầm tệp.
        let shared = self
            .docs
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .filter_map(|(_, d)| d.path.as_ref())
            .filter(|other| other.file_name() == path.file_name())
            .map(|other| {
                path.components()
                    .rev()
                    .zip(other.components().rev())
                    .take_while(|(left, right)| left == right)
                    .count()
            })
            .max()
            .unwrap_or(0);
        path.ancestors()
            .nth(shared + 1)
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    }

    fn banner_disabled(&self, alert: &Alert) -> bool {
        alert.busy.is_some() || self.docs.iter().any(|doc| doc.alert.pending)
    }

    pub(super) fn focus_banner(
        &mut self,
        pane: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let alert = &self.docs[self.panes[&pane].tab().doc].alert;
        if matches!(alert.disk, Some(Disk::Conflict | Disk::Deleted))
            && !self.banner_disabled(alert)
        {
            window.focus(&self.banner_focus[&pane][0], cx);
        }
    }

    fn banner_key(
        &mut self,
        pane: usize,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stroke = &event.keystroke;
        let m = stroke.modifiers;
        if m.platform || m.control || m.alt {
            return;
        }
        match stroke.key.as_str() {
            "escape" => self.focus_tab(w, cx),
            "tab" => {
                let tab = self.panes[&pane].tab();
                let handles = &self.banner_focus[&pane];
                let target = if m.shift && handles[0].is_focused(w) {
                    tab.find
                        .as_ref()
                        .and_then(|bar| bar.read(cx).last_field(cx))
                } else {
                    let count = if self.docs[tab.doc].alert.disk == Some(Disk::Deleted) {
                        2
                    } else {
                        3
                    };
                    handles[..count]
                        .iter()
                        .position(|h| h.is_focused(w))
                        .and_then(|i| {
                            let next = if m.shift { i.checked_sub(1)? } else { i + 1 };
                            handles[..count].get(next).cloned()
                        })
                };
                if let Some(target) = target {
                    w.focus(&target, cx);
                } else {
                    self.focus_tab(w, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn file_banner(
        &self,
        pane: usize,
        index: usize,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let doc = &self.docs[index];
        let alert = &doc.alert;
        let (glyph, title, desc, actions) = match alert.disk? {
            Disk::Conflict => ("TriangleAlert", "p04_changed_t", "p04_changed_d", CHANGED),
            Disk::Deleted => ("FileX", "p04_deleted_t", "p04_deleted_d", DELETED),
            Disk::Current | Disk::Uncertain => return None,
        };
        let title: SharedString = tr(cx, title)
            .replace("{fileName}", &self.display_name(index, cx))
            .into();
        let desc = tr(cx, desc);
        let note = alert
            .note
            .filter(|_| alert.busy.is_none())
            .map(|key| tr(cx, key));
        let p = palette(cx);
        let disabled = self.banner_disabled(alert);
        let buttons = actions.iter().enumerate().map(|(i, action)| {
            let busy = alert.busy == Some(action.id);
            let handle = &self.banner_focus[&pane][i];
            let fg = p.color("secondary_foreground");
            let hover = p.color("secondary_hover");
            let press = p.color("input");
            let label = tr(cx, action.label);
            let mut run = window.text_style().to_run(label.len());
            run.font.weight = prefs(cx).medium;
            let width = window
                .text_system()
                .layout_line(label, px(12.), &[run], None)
                .width;
            let button = row()
                .id(action.id)
                .role(Role::Button)
                .aria_label(label)
                .flex_shrink_0()
                .h(px(24.))
                .px(px(8.))
                .gap(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(p.color("border"))
                .bg(p.color("secondary"))
                .text_size(px(12.))
                .line_height(px(15.))
                .font_weight(prefs(cx).medium)
                .text_color(fg)
                .whitespace_nowrap()
                .when(busy, |d| {
                    d.aria_description(tr(cx, "p04_working"))
                        .child(spinner(fg, cx))
                })
                .when_some(action.glyph.filter(|_| !busy), |d, name| {
                    d.child(icon(name, 14., fg))
                })
                .child(div().w(width.round()).child(label));
            if disabled {
                return button.opacity(0.45).a11y_synthetic_children(move |tree| {
                    let node = tree.parent_node();
                    node.set_disabled();
                    if busy {
                        node.set_busy();
                    }
                });
            }
            button
                .track_focus(handle)
                .focus_visible(|s| {
                    s.border_color(p.color("primary")).shadow(vec![
                        BoxShadow::new(px(0.), px(0.), p.color("ring")).spread_radius(px(3.)),
                    ])
                })
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .on_click(cx.listener(move |s, _, w, cx| {
                    cx.stop_propagation();
                    s.focused = pane;
                    w.focus(&s.banner_focus[&pane][i], cx);
                    s.banner_action(pane, index, action.id, w, cx);
                }))
        });
        let controls = row()
            .id("file-actions")
            .role(Role::Group)
            .aria_label(title.clone())
            .mt(px(8.))
            .gap(px(6.))
            .flex_wrap()
            .children(buttons)
            .on_action(cx.listener(|s, _: &input::Escape, w, cx| {
                cx.stop_propagation();
                s.focus_tab(w, cx);
            }))
            .on_key_down(cx.listener(move |s, e, w, cx| s.banner_key(pane, e, w, cx)));
        let content = col()
            .flex_1()
            .min_w_0()
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(p.color("foreground"))
            .whitespace_normal()
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.color("warning"))
                    .child(title.clone()),
            )
            .child(div().mt(px(2.)).child(desc))
            .when_some(note, |d, text| {
                d.child(div().mt(px(4.)).font_weight(prefs(cx).medium).child(text))
            })
            .child(controls);
        Some(
            div()
                .id("file-banner")
                .role(Role::Status)
                .a11y_synthetic_children(move |tree| {
                    let node = tree.parent_node();
                    let mut message = format!("{title} {desc}");
                    if let Some(note) = note {
                        message.push(' ');
                        message.push_str(note);
                    }
                    node.set_live(accesskit::Live::Polite);
                    node.set_label(message.clone());
                    node.set_value(message);
                })
                .w_full()
                .flex_shrink_0()
                .pt(px(10.))
                .px(px(12.))
                .child(
                    row()
                        .items_start()
                        .px(px(12.))
                        .py(px(10.))
                        .gap(px(10.))
                        .rounded(px(8.))
                        .bg(p.color("warning_bg"))
                        .child(icon(glyph, 16., p.color("warning")).mt(px(1.)))
                        .child(content),
                )
                .into_any_element(),
        )
    }
}
