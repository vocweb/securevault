use crate::{
    appearance::Palette,
    update::{UpdateError, UpdateOffer, UpdateSnapshot, UpdateStatus},
};
use gpui_kit::{base::Button, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateAction {
    Toggle(bool),
    Check,
    InstallLocal,
    DownloadSame,
    Cancel,
    Restart,
    Retry,
    UpgradeR2,
}

pub fn error_label(error: &UpdateError) -> &'static str {
    match error {
        UpdateError::Network | UpdateError::ConsentRequired => "up_network_error",
        UpdateError::Scope | UpdateError::Incompatible => "up_manual",
        UpdateError::RecoveryRequired => "up_recovery",
        _ => "up_verify_error",
    }
}

pub fn status_label(snapshot: &UpdateSnapshot) -> Option<&'static str> {
    match &snapshot.status {
        UpdateStatus::Checking => Some("up_checking"),
        UpdateStatus::Downloading { .. } => Some("up_downloading"),
        UpdateStatus::Ready => Some("up_ready"),
        UpdateStatus::Closing | UpdateStatus::Installing => Some("up_installing"),
        UpdateStatus::Failed(error) => Some(error_label(error)),
        _ => match snapshot.selection.as_ref() {
            Some(selection) => match &selection.same_line {
                UpdateOffer::Installable(_) => Some("up_available"),
                UpdateOffer::ManualInstallerRequired(_) => Some("up_manual"),
                UpdateOffer::Current if selection.transition.is_none() => Some("up_current"),
                _ => None,
            },
            None => None,
        },
    }
}

pub fn panel(
    p: &Palette,
    label: impl Fn(&str) -> SharedString,
    snapshot: &UpdateSnapshot,
    automatic: bool,
    medium: FontWeight,
    change: impl Fn(UpdateAction, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let terminal = matches!(
        snapshot.status,
        UpdateStatus::Closing | UpdateStatus::Installing
    );
    let busy = terminal
        || matches!(
            snapshot.status,
            UpdateStatus::Checking | UpdateStatus::Downloading { .. }
        );
    let version = snapshot
        .ready
        .as_ref()
        .map(|r| r.version.to_string())
        .or_else(|| {
            snapshot
                .selection
                .as_ref()
                .and_then(|s| match &s.same_line {
                    UpdateOffer::Installable(r) | UpdateOffer::ManualInstallerRequired(r) => {
                        Some(r.version.to_string())
                    }
                    _ => None,
                })
        })
        .unwrap_or_default();
    let percent = match snapshot.status {
        UpdateStatus::Downloading { received, total } if total > 0 => {
            ((received as u128 * 100 / total as u128).min(100)) as u32
        }
        _ => 0,
    };
    let hover = p.color("secondary_hover");
    let button = |key: &'static str, action, disabled| {
        let change = change.clone();
        Button::new(key)
            .accessibility_label(label(key))
            .disabled(disabled)
            .h(px(32.))
            .px(px(14.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.color("border"))
            .line_height(px(16.))
            .font_weight(medium)
            .bg(p.color("secondary"))
            .text_color(p.color("secondary_foreground"))
            .hover(move |s| s.bg(hover))
            .child(div().text_size(px(13.)).child(label(key)))
            .on_click(move |_, w, cx| change(action, w, cx))
    };
    let toggle = change.clone();
    let mut content = div()
        .flex()
        .flex_col()
        .max_w(px(520.))
        .w_full()
        .border_t_1()
        .border_color(p.color("border"))
        .pt(px(16.))
        .gap(px(12.))
        .text_size(px(13.))
        .line_height(px(19.))
        .text_color(p.color("foreground"))
        .child(
            div()
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label("up_title")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(label("up_auto"))
                .child(super::view::switch(
                    "up_auto",
                    label("up_auto"),
                    automatic,
                    terminal,
                    p,
                    move |on, w, cx| toggle(UpdateAction::Toggle(on), w, cx),
                )),
        )
        .child(
            div()
                .text_color(p.color("muted_foreground"))
                .child(label("up_privacy")),
        );
    if let Some(key) = status_label(snapshot) {
        content = content.child(
            div().text_color(p.color("muted_foreground")).child(
                label(key)
                    .replace("{version}", &version)
                    .replace("{percent}", &percent.to_string()),
            ),
        );
    }
    if matches!(snapshot.status, UpdateStatus::Downloading { .. }) {
        content = content.child(
            div()
                .w_full()
                .h(px(4.))
                .rounded(px(2.))
                .bg(p.color("muted"))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(percent as f32 / 100.))
                        .bg(p.color("primary")),
                ),
        );
    }
    let mut buttons = div()
        .flex()
        .flex_wrap()
        .gap(px(8.))
        .child(button("up_check", UpdateAction::Check, busy))
        .child(button("up_local", UpdateAction::InstallLocal, busy));
    match &snapshot.status {
        UpdateStatus::Downloading { .. } => {
            buttons = buttons.child(button("up_cancel_download", UpdateAction::Cancel, false))
        }
        UpdateStatus::Ready => {
            buttons = buttons.child(button("up_restart", UpdateAction::Restart, false))
        }
        UpdateStatus::Failed(_) => {
            buttons = buttons.child(button("up_retry", UpdateAction::Retry, false))
        }
        _ if !busy
            && snapshot
                .selection
                .as_ref()
                .is_some_and(|s| matches!(s.same_line, UpdateOffer::Installable(_))) =>
        {
            buttons = buttons.child(button("up_download", UpdateAction::DownloadSame, false))
        }
        _ => (),
    }
    content = content.child(buttons);
    if snapshot
        .selection
        .as_ref()
        .is_some_and(|s| matches!(s.transition, Some(UpdateOffer::Installable(_))))
    {
        content = content.child(div().child(button("up_upgrade", UpdateAction::UpgradeR2, busy)));
    }
    content
}
