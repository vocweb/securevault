mod icons;
mod settings;
mod workspace;

use gpui_kit::{base::input, prelude::FluentBuilder, *};
use securevault::appearance::{Appearance, Choice, Palette};
use std::{collections::HashMap, path::PathBuf, sync::LazyLock};
pub use workspace::Workspace;

struct Preferences {
    autosave: bool,
    appearance: Appearance,
    file: Option<PathBuf>,
    dark: bool,
    medium: FontWeight,
    settings: Option<AnyWindowHandle>,
    opening: bool,
}
impl Global for Preferences {}

fn system_medium(cx: &App) -> FontWeight {
    if cfg!(target_os = "macos") {
        let face = |weight| {
            cx.text_system().resolve_font(&Font {
                weight,
                ..Font::default()
            })
        };
        // macOS で 500 が Regular に戻る場合だけ、直上の Medium を選び、Semibold は避ける。
        // Khi macOS trả Regular cho 500, chọn mặt chữ Medium kế tiếp, không dùng Semibold.
        if face(FontWeight::MEDIUM) == face(FontWeight::NORMAL) {
            let next = FontWeight(FontWeight::MEDIUM.0 + 1.);
            if face(next) != face(FontWeight::SEMIBOLD) {
                return next;
            }
        }
    }
    FontWeight::MEDIUM
}

fn config_file() -> Option<PathBuf> {
    let root = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::home_dir().map(|p| p.join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::home_dir().map(|p| p.join(".config")))
    };
    root.map(|p| p.join("SecureVault/appearance.json"))
}

fn dark(mode: WindowAppearance) -> bool {
    matches!(mode, WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

pub fn init_preferences(cx: &mut App) {
    let mut file = config_file();
    let appearance = match file.as_deref().map(Appearance::load).transpose() {
        Ok(state) => state.unwrap_or_default(),
        Err(error) => {
            eprintln!("{error}");
            file = None;
            Appearance::default()
        }
    };
    let dark = dark(cx.window_appearance());
    appearance.palette(dark).apply(cx);
    cx.set_global(Preferences {
        autosave: config_file()
            .and_then(|f| {
                securevault::local::Workspace::with_preferences(&f.with_file_name("autosave.json"))
                    .ok()
            })
            .is_some_and(|s| s.autosave()),
        file,
        appearance,
        dark,
        medium: system_medium(cx),
        settings: None,
        opening: false,
    });
    cx.on_action(|_: &OpenSettings, cx| settings::open(cx));
    #[cfg(target_os = "macos")]
    bind_keys(cx);
    menus(cx);
}

#[cfg(target_os = "macos")]
fn bind_keys(cx: &mut App) {
    use gpui_kit::base::actions::{SelectDown, SelectLeft, SelectRight, SelectUp};

    // 設定の入力欄に影響しないよう、追加の編集キーはエディタだけで有効にする。
    // Chỉ bật phím sửa văn bản bổ sung trong trình soạn thảo để không ảnh hưởng ô nhập ở Cài đặt.
    let editor = Some("Input && mode == editor");
    cx.bind_keys([
        KeyBinding::new("f6", workspace::FocusBanner, None),
        KeyBinding::new("cmd-s", workspace::Save, None),
        KeyBinding::new("cmd-shift-s", workspace::SaveAs, None),
        KeyBinding::new("alt-cmd-s", workspace::SaveAll, None),
        KeyBinding::new("cmd-shift-w", workspace::CloseWindow, None),
        KeyBinding::new("cmd-q", workspace::Quit, None),
        KeyBinding::new("cmd-k n", workspace::ReopenWithEncoding, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-shift-v", PreviewMarkdown, None),
        KeyBinding::new("cmd-n", NewFile, None),
        KeyBinding::new("cmd-o", OpenPath, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("alt-cmd-right", NextTab, None),
        KeyBinding::new("alt-cmd-left", PreviousTab, None),
        KeyBinding::new("cmd-f", OpenFind, Some("Input")),
        KeyBinding::new("alt-cmd-f", OpenReplace, None),
        KeyBinding::new("alt-cmd-l", OpenFindInSelection, None),
        KeyBinding::new("cmd-e", UseSelectionForFind, editor),
        KeyBinding::new("cmd-g", FindNext, None),
        KeyBinding::new("shift-cmd-g", FindPrevious, None),
        KeyBinding::new("alt-cmd-c", ToggleFindCase, None),
        KeyBinding::new("alt-cmd-w", ToggleFindWord, None),
        KeyBinding::new("alt-cmd-x", ToggleFindRegex, None),
        KeyBinding::new("alt-enter", SelectFindMatches, Some("BufferSearchBar")),
        KeyBinding::new("ctrl-enter", FindNewline, Some("BufferSearchBar")),
        KeyBinding::new("ctrl-d", input::Delete, editor),
        KeyBinding::new("ctrl-w", input::DeleteToPreviousWordStart, editor),
        KeyBinding::new("ctrl-p", input::MoveUp, editor),
        KeyBinding::new("ctrl-n", input::MoveDown, editor),
        KeyBinding::new("cmd-home", input::MoveToStart, editor),
        KeyBinding::new("cmd-end", input::MoveToEnd, editor),
        KeyBinding::new("ctrl-shift-p", SelectUp, editor),
        KeyBinding::new("ctrl-shift-n", SelectDown, editor),
        KeyBinding::new("ctrl-shift-b", SelectLeft, editor),
        KeyBinding::new("ctrl-shift-f", SelectRight, editor),
        KeyBinding::new("cmd-ctrl-p", input::AddCursorAbove, editor),
        KeyBinding::new("cmd-ctrl-n", input::AddCursorBelow, editor),
        KeyBinding::new("cmd-l", SelectLine, editor),
        KeyBinding::new("cmd-d", NextOccurrence, editor),
        KeyBinding::new("ctrl-cmd-d", PreviousOccurrence, editor),
        KeyBinding::new("cmd-shift-k", DeleteLines, editor),
        KeyBinding::new("alt-up", MoveLinesUp, editor),
        KeyBinding::new("alt-down", MoveLinesDown, editor),
        KeyBinding::new("alt-shift-up", DuplicateLinesUp, editor),
        KeyBinding::new("alt-shift-down", DuplicateLinesDown, editor),
        KeyBinding::new("cmd-/", ToggleComment, editor),
        KeyBinding::new("cmd-k z", ToggleWrap, editor),
        KeyBinding::new("cmd-=", ZoomIn, editor),
        KeyBinding::new("cmd--", ZoomOut, editor),
        KeyBinding::new("cmd-0", ResetZoom, editor),
    ]);
}

actions!(
    secure_vault,
    [
        OpenSettings,
        ToggleSidebar,
        SplitRight,
        SplitDown,
        PreviewMarkdown,
        NewFile,
        OpenPath,
        OpenFolder,
        CloseTab,
        NextTab,
        PreviousTab,
        ToggleWhitespace,
        OpenFind,
        OpenReplace,
        OpenFindInSelection,
        UseSelectionForFind,
        FindNext,
        FindPrevious,
        ToggleFindCase,
        ToggleFindWord,
        ToggleFindRegex,
        SelectFindMatches,
        FindNewline,
        SelectLine,
        NextOccurrence,
        PreviousOccurrence,
        DeleteLines,
        MoveLinesUp,
        MoveLinesDown,
        DuplicateLinesUp,
        DuplicateLinesDown,
        ToggleComment,
        ToggleWrap,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        SystemMode,
        LightMode,
        DarkMode
    ]
);

fn menus(cx: &App) {
    cx.set_menus([
        Menu::new(tr(cx, "app_name")).items([
            MenuItem::action(tr(cx, "mi_settings"), OpenSettings),
            MenuItem::separator(),
            MenuItem::action(tr(cx, "mi_quit"), workspace::Quit),
        ]),
        Menu::new(tr(cx, "m_file")).items([
            MenuItem::action(tr(cx, "mi_newfile"), NewFile),
            MenuItem::action(tr(cx, "mi_open"), OpenPath),
            MenuItem::action(tr(cx, "mi_openfolder"), OpenFolder),
            MenuItem::separator(),
            MenuItem::action(tr(cx, "mi_save"), workspace::Save),
            MenuItem::action(tr(cx, "mi_saveas"), workspace::SaveAs),
            MenuItem::action(tr(cx, "mi_saveall"), workspace::SaveAll),
            MenuItem::separator(),
            MenuItem::action(tr(cx, "mi_reopen_enc"), workspace::ReopenWithEncoding),
            MenuItem::separator(),
            MenuItem::action(tr(cx, "mi_closetab"), CloseTab),
        ]),
        Menu::new(tr(cx, "m_edit")).items([
            MenuItem::os_action(tr(cx, "mi_undo"), input::Undo, OsAction::Undo),
            MenuItem::os_action(tr(cx, "mi_redo"), input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(tr(cx, "mi_cut"), input::Cut, OsAction::Cut),
            MenuItem::os_action(tr(cx, "mi_copy"), input::Copy, OsAction::Copy),
            MenuItem::os_action(tr(cx, "mi_paste"), input::Paste, OsAction::Paste),
            MenuItem::os_action(
                tr(cx, "mi_selectall"),
                input::SelectAll,
                OsAction::SelectAll,
            ),
            MenuItem::separator(),
            MenuItem::action(tr(cx, "mi_find"), OpenFind),
            MenuItem::action(tr(cx, "mi_replace"), OpenReplace),
            MenuItem::action(tr(cx, "se_next"), FindNext),
            MenuItem::action(tr(cx, "se_previous"), FindPrevious),
            MenuItem::action(tr(cx, "se_use_selection"), UseSelectionForFind),
            MenuItem::action(tr(cx, "se_selection"), OpenFindInSelection),
        ]),
        Menu::new(tr(cx, "m_view")).items([
            MenuItem::action(tr(cx, "mi_sidebar"), ToggleSidebar),
            MenuItem::action(tr(cx, "m_whitespace"), ToggleWhitespace),
            MenuItem::action(tr(cx, "mi_mdpreview"), PreviewMarkdown),
            MenuItem::action(tr(cx, "mi_splitr"), SplitRight),
            MenuItem::action(tr(cx, "mi_splitd"), SplitDown),
            MenuItem::separator(),
            MenuItem::action(tr(cx, "mi_zoomin"), ZoomIn),
            MenuItem::action(tr(cx, "mi_zoomout"), ZoomOut),
            MenuItem::separator(),
            MenuItem::submenu(Menu::new(tr(cx, "mi_appearance")).items([
                MenuItem::action(tr(cx, "ap_system"), SystemMode),
                MenuItem::action(tr(cx, "ap_light"), LightMode),
                MenuItem::action(tr(cx, "ap_dark"), DarkMode),
            ])),
        ]),
    ]);
}

fn save_appearance(appearance: Appearance, cx: &mut App) -> bool {
    if !prefs(cx)
        .file
        .as_ref()
        .is_some_and(|path| appearance.save(path).is_ok())
    {
        return false;
    }
    apply(appearance, cx);
    true
}

pub fn window_options(w: f32, h: f32, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(w), px(h)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: None,
            appears_transparent: cfg!(target_os = "macos"),
            traffic_light_position: Some(point(px(12.), px(13.))),
        }),
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    }
}

fn prefs(cx: &App) -> &Preferences {
    cx.global::<Preferences>()
}
fn palette(cx: &App) -> &Palette {
    let p = prefs(cx);
    p.appearance.palette(p.dark)
}
fn apply(appearance: Appearance, cx: &mut App) {
    appearance.palette(prefs(cx).dark).apply(cx);
    cx.global_mut::<Preferences>().appearance = appearance;
    cx.refresh_windows();
}

type Labels = HashMap<String, String>;
static LABELS: LazyLock<[Labels; 2]> = LazyLock::new(|| {
    [
        include_str!("../../assets/i18n/en.json"),
        include_str!("../../assets/i18n/vi.json"),
    ]
    .map(|s| serde_json::from_str(s).expect("invalid locale"))
});
fn tr(cx: &App, key: &str) -> &'static str {
    &LABELS[usize::from(prefs(cx).appearance.vietnamese)][key]
}
fn row() -> Div {
    div().flex().items_center()
}
fn col() -> Div {
    div().flex().flex_col()
}
fn spacer() -> Div {
    div().flex_1().min_w_0()
}
fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg()
        .data(icons::bytes(name))
        .size(px(size))
        .flex_shrink_0()
        .text_color(color)
}
fn tool(id: &'static str, glyph: &str, size: f32, selected: bool, cx: &App) -> Stateful<Div> {
    let p = palette(cx);
    let hover = p.color("list_hover");
    let active = p.color("list_active");
    row()
        .id(id)
        .size(px(size))
        .justify_center()
        .rounded(px(6.))
        .flex_shrink_0()
        .role(Role::Button)
        .aria_label(tr(cx, id))
        .cursor_pointer()
        .when(selected, |b| b.bg(active))
        .when(!selected, |b| b.hover(move |s| s.bg(hover)))
        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tr(cx, id)).build(w, cx))
        .active(move |s| s.bg(active))
        .child(icon(glyph, 14., p.color("muted_foreground")))
}

#[cfg(test)]
mod tests {
    use super::LABELS;
    #[test]
    fn language_switch_preserves_template_arguments() {
        fn fields(s: &str) -> Vec<&str> {
            let mut f: Vec<_> = s
                .split('{')
                .skip(1)
                .map(|s| s.split_once('}').unwrap().0)
                .collect();
            f.sort();
            f
        }
        for (key, en) in &LABELS[0] {
            assert_eq!(fields(en), fields(&LABELS[1][key]), "{key}");
        }
    }
}
