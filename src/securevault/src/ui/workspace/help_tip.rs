use super::*;
use gpui_kit::base::Tooltip;
use std::time::Duration;

#[derive(IntoElement)]
pub(super) struct HelpButton;

struct Trigger {
    focus: FocusHandle,
    hovered: bool,
    visible: bool,
    delay: Option<Task<()>>,
}

impl Trigger {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        cx.on_focus(&focus, window, Self::sync).detach();
        cx.on_blur(&focus, window, Self::sync).detach();
        Self {
            focus,
            hovered: false,
            visible: false,
            delay: None,
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = window.last_input_was_keyboard() && self.focus.is_focused(window);
        if !self.hovered && !focused {
            self.delay = None;
            if self.visible {
                self.visible = false;
                cx.notify();
            }
        } else if !self.visible && self.delay.is_none() {
            if cx.reduce_motion() {
                self.visible = true;
                cx.notify();
            } else {
                self.delay = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    let _ = this.update(cx, |state, cx| {
                        state.visible = true;
                        cx.notify();
                    });
                }));
            }
        }
    }
}

impl RenderOnce for HelpButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let trigger = window.use_keyed_state("help-trigger", cx, Trigger::new);
        let state = trigger.read(cx);
        let p = palette(cx);
        let label = tr(cx, "help_tip");
        row()
            .id("help_tip")
            .relative()
            .role(Role::Button)
            .aria_label(label)
            .track_focus(&state.focus)
            .cursor_pointer()
            .on_click(|_, w, cx| w.dispatch_action(Box::new(Help), cx))
            .size(px(22.))
            .justify_center()
            .rounded(px(6.))
            .child(icon("CircleHelp", 15., p.color("muted_foreground")))
            .when(state.visible, |button| {
                let tip = Tooltip::new("help-label")
                    .absolute()
                    .right(px(-4.))
                    .bottom(px(30.))
                    .max_w(px(220.))
                    .whitespace_nowrap()
                    .px(px(9.))
                    .py(px(6.))
                    .border_1()
                    .border_color(p.color("popover_border"))
                    .rounded(px(6.))
                    .bg(p.color("popover"))
                    .shadow(p.popover_shadow())
                    .text_color(p.color("foreground"))
                    .text_size(px(12.))
                    .line_height(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label);
                if cx.reduce_motion() {
                    button.child(tip)
                } else {
                    button.child(tip.with_animation(
                        "help-fade",
                        Animation::new(Duration::from_millis(120)).with_easing(ease_in_out),
                        |tip, opacity| tip.opacity(opacity),
                    ))
                }
            })
            .on_hover(move |hovered, window, cx| {
                trigger.update(cx, |state, cx| {
                    state.hovered = *hovered;
                    state.sync(window, cx);
                });
            })
    }
}
