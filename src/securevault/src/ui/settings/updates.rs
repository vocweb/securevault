use super::*;

pub(super) fn panel(cx: &App) -> Div {
    securevault::settings::updates::panel(
        palette(cx),
        |key| tr(cx, key).into(),
        &super::super::update::snapshot(cx),
        super::super::update::automatic(cx),
        prefs(cx).medium,
        super::super::update::dispatch,
    )
}
