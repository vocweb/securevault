mod help;
mod icons;
mod settings;
mod workspace;

use gpui_kit::{base::input, prelude::FluentBuilder, *};
use securevault::appearance::{Appearance, Choice, Palette};
use std::{collections::HashMap, path::PathBuf, sync::LazyLock};
pub use workspace::Workspace;

struct Preferences {
    editor: securevault::settings::EditorSettings,
    settings_store: std::sync::Arc<std::sync::Mutex<securevault::settings::SettingsStore>>,
    settings_revision: u64,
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

pub(crate) fn config_file() -> Option<PathBuf> {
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

fn reload_editor_preferences(
    cx: &mut App,
) -> Result<Vec<securevault::settings::Warning>, securevault::local::Error> {
    let user = config_file().map(|p| p.with_file_name("settings.json"));
    let resolution = prefs(cx).settings_store.lock().unwrap().resolve(
        user.as_deref(),
        None,
        std::path::Path::new(""),
        "",
        None,
    )?;
    let prefs = cx.global_mut::<Preferences>();
    prefs.editor = resolution.editor;
    prefs.settings_revision += 1;
    Ok(resolution.warnings)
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
    let settings_store = std::sync::Arc::new(std::sync::Mutex::new(
        securevault::settings::SettingsStore::default(),
    ));
    let editor = settings_store
        .lock()
        .unwrap()
        .resolve(
            config_file()
                .map(|p| p.with_file_name("settings.json"))
                .as_deref(),
            None,
            std::path::Path::new(""),
            "",
            None,
        )
        .expect("no project configuration")
        .editor;
    cx.set_global(Preferences {
        editor,
        settings_store,
        settings_revision: 0,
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
    cx.on_action(|_: &OpenKeymap, cx| settings::open_keymap(cx));
    cx.on_action(|_: &About, cx| settings::open_about(cx));
    cx.on_action(|_: &ImportTheme, cx| settings::import_theme(cx));
    help::init(cx);
    bind_keys(cx);
    menus(cx);
}

fn bind_keys(cx: &mut App) {
    use gpui_kit::base::actions::{SelectDown, SelectLeft, SelectRight, SelectUp};

    // 設定の入力欄に影響しないよう、追加の編集キーはエディタだけで有効にする。
    // Chỉ bật phím sửa văn bản bổ sung trong trình soạn thảo để không ảnh hưởng ô nhập ở Cài đặt.
    let editor = Some("Input && mode == editor");
    use securevault::workspace::navigation::Action as Id;
    let os = cx.platform_info().os;
    let mut bindings: Vec<(Id, Box<dyn gpui_kit::Action>, Option<&'static str>)> = Vec::new();
    macro_rules! bind {
        ($context:expr; $($name:ident => $action:path),+ $(,)?) => {
            $(bindings.push((Id::$name, Box::new($action), $context));)+
        };
    }
    // Input の標準 Replace よりプロジェクト検索を優先する。
    // Ưu tiên tìm trong dự án hơn lệnh Replace mặc định của Input.
    bind!(Some("Workspace || Input"); ProjectSearch=>ProjectSearch);
    bind!(Some("ProjectSearch"); ToggleIncludeIgnored=>workspace::ToggleIncludeIgnored);
    bind!(Some("ProjectReplace"); ReplaceNext=>workspace::ReplaceNext, ReplaceAll=>workspace::ReplaceAll);
    use workspace::files::*;
    bind!(Some("ProjectPanel"); NewDirectory=>NewDirectory, Rename=>Rename, Trash=>Trash, Delete=>Delete,
        CutEntry=>CutEntry, CopyEntry=>CopyEntry, PasteEntry=>PasteEntry, Duplicate=>Duplicate,
        MoveTo=>MoveTo, ImportFiles=>ImportFiles, ImportFolder=>ImportFolder, RevealInFileManager=>RevealInFileManager);
    bind!(None;
        About=>About, ImportTheme=>ImportTheme, AddFolderToProject=>OpenFolder,
        Help=>Help,
        OpenKeymap=>OpenKeymap, ToggleWhitespace=>ToggleWhitespace,
        SystemMode=>SystemMode, LightMode=>LightMode, DarkMode=>DarkMode,
        ReloadFromDisk=>workspace::ReloadFromDisk, OverwriteOnDisk=>workspace::OverwriteOnDisk,
        Recreate=>workspace::Recreate,
        QuickOpen=>workspace::QuickOpen, CommandPalette=>workspace::CommandPalette,
        FocusBanner=>workspace::FocusBanner, Save=>workspace::Save, SaveAs=>workspace::SaveAs,
        SaveAll=>workspace::SaveAll, CloseWindow=>workspace::CloseWindow, Quit=>workspace::Quit,
        ReopenWithEncoding=>workspace::ReopenWithEncoding, OpenSettings=>OpenSettings,
        ToggleSidebar=>ToggleSidebar, PreviewMarkdown=>PreviewMarkdown, NewFile=>NewFile,
        OpenPath=>OpenPath, OpenFolder=>OpenFolder, CloseTab=>CloseTab, NextTab=>NextTab,
        PreviousTab=>PreviousTab, OpenReplace=>OpenReplace, OpenFindInSelection=>OpenFindInSelection,
        FindNext=>FindNext, FindPrevious=>FindPrevious, ToggleFindCase=>ToggleFindCase,
        ToggleFindWord=>ToggleFindWord, ToggleFindRegex=>ToggleFindRegex);
    bind!(Some("Input"); OpenFind=>OpenFind);
    bind!(Some("BufferSearchBar"); SelectFindMatches=>SelectFindMatches, FindNewline=>FindNewline);
    bind!(editor;
        Fold=>workspace::Fold, UnfoldLines=>workspace::UnfoldLines,
        Undo=>input::Undo, Redo=>input::Redo, Copy=>input::Copy, Cut=>input::Cut,
        Paste=>input::Paste, SelectAll=>input::SelectAll,
        GoToLine=>workspace::GoToLine, GoBack=>workspace::GoBack, GoForward=>workspace::GoForward,
        SplitRight=>SplitRight, SplitDown=>SplitDown, UseSelectionForFind=>UseSelectionForFind,
        AddCursorAbove=>input::AddCursorAbove, AddCursorBelow=>input::AddCursorBelow,
        SelectLine=>SelectLine, NextOccurrence=>NextOccurrence, PreviousOccurrence=>PreviousOccurrence,
        DeleteLines=>DeleteLines, MoveLinesUp=>MoveLinesUp, MoveLinesDown=>MoveLinesDown,
        DuplicateLinesUp=>DuplicateLinesUp, DuplicateLinesDown=>DuplicateLinesDown,
        ToggleComment=>ToggleComment, ToggleWrap=>ToggleWrap, ZoomIn=>ZoomIn,
        ZoomOut=>ZoomOut, ResetZoom=>ResetZoom);
    if os == OperatingSystem::Mac {
        cx.bind_keys([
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
        ]);
    }
    settings::install_keymap(bindings, cx);
}

actions!(
    secure_vault,
    [
        OpenSettings,
        About,
        ImportTheme,
        Help,
        HelpKeys,
        OpenKeymap,
        ToggleSidebar,
        SplitRight,
        SplitDown,
        PreviewMarkdown,
        NewFile,
        ProjectSearch,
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
            MenuItem::action(tr(cx, "mi_project_search"), ProjectSearch),
            MenuItem::action(tr(cx, "mi_replace"), OpenReplace),
            MenuItem::action(tr(cx, "se_next"), FindNext),
            MenuItem::action(tr(cx, "se_previous"), FindPrevious),
            MenuItem::action(tr(cx, "se_use_selection"), UseSelectionForFind),
            MenuItem::action(tr(cx, "se_selection"), OpenFindInSelection),
            MenuItem::action(tr(cx, "mi_goto"), workspace::GoToLine),
        ]),
        Menu::new(tr(cx, "m_view")).items([
            MenuItem::action(tr(cx, "mi_palette"), workspace::CommandPalette),
            MenuItem::action(tr(cx, "mi_quickopen"), workspace::QuickOpen),
            MenuItem::action(tr(cx, "mi_sidebar"), ToggleSidebar),
            MenuItem::action(tr(cx, "m_whitespace"), ToggleWhitespace),
            MenuItem::action(tr(cx, "mi_mdpreview"), PreviewMarkdown),
            MenuItem::action(tr(cx, "mi_splitr"), SplitRight),
            MenuItem::action(tr(cx, "mi_splitd"), SplitDown),
            MenuItem::action(tr(cx, "mi_go_back"), workspace::GoBack),
            MenuItem::action(tr(cx, "mi_go_forward"), workspace::GoForward),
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
        Menu::new(tr(cx, "help_r1")).items([
            MenuItem::action(tr(cx, "help_tip"), Help),
            MenuItem::action(tr(cx, "hp_keys_menu"), HelpKeys),
            MenuItem::separator(),
            MenuItem::action(tr(cx, "set_about"), About),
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

pub fn workspace_options(cx: &App) -> WindowOptions {
    let mut options = window_options(1280., 800., cx);
    if let Some(bar) = &mut options.titlebar {
        bar.title = Some(tr(cx, "app_name").into());
        bar.appears_transparent = true;
    }
    options.app_owns_titlebar_drag = true;
    options.window_decorations = Some(WindowDecorations::Client);
    options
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
