use super::*;
use gpui_kit::component::{Theme, highlighter::SyntaxHighlighter, input::Rope};
use gpui_kit::{FontStyle, FontWeight, rgb, rgba};
use serde_json::json;

#[test]
fn bundled_family_can_be_imported_and_applied_in_either_mode() {
    let mut state = Appearance::default();
    let source = include_bytes!("../../assets/themes/securevault.json");
    state
        .add_family(parse_family(source.to_vec()).unwrap())
        .unwrap();
    state.set_pair(Some(0), Some(1)).unwrap();
    for dark in [false, true] {
        let theme = &state.themes()[usize::from(dark)];
        assert!(theme.warnings.is_empty(), "{:?}", theme.warnings);
        let mut kit = Theme::default();
        kit.apply_config(&state.palette(dark).kit_config());
        assert_eq!(kit.is_dark(), dark);
        assert_eq!(kit.theme_name().as_ref(), theme.name);
        let editor = state.palette(dark).editor_style();
        assert_ne!(editor.background, editor.foreground);
        assert_ne!(editor.background, editor.caret);
        assert_eq!(
            editor.highlight_styles.style("title").unwrap().font_weight,
            Some(FontWeight::SEMIBOLD)
        );
    }
}

#[test]
fn partial_theme_uses_corresponding_base_and_applies_zed_controls() {
    let mut state = Appearance::default();
    let base = state.palette(true).color("sidebar_surface");
    state
        .add_family(json!({"name":"Sample", "themes":[{
            "name":"Night", "appearance":"dark", "style":{
                "text.placeholder":"#987654", "text.muted":"#abcdef",
                "scrollbar.thumb.background":"#556677", "border.focused":"#667788",
                "panel.background":null, "terminal.ansi.blue":"#123456",
                "pane_group.border":"#445566", "accents":["#010203"]
            }
        }]}))
        .unwrap();
    state.set_pair(None, Some(0)).unwrap();
    let palette = state.palette(true);
    assert_eq!(palette.color("sidebar_surface"), base);
    assert_eq!(palette.color("input_placeholder"), rgb(0x987654).into());
    assert_eq!(palette.color("scrollbar_thumb"), rgb(0x556677).into());
    assert_eq!(palette.color("ring"), rgb(0x667788).into());
    assert!(
        !state.themes()[0]
            .warnings
            .iter()
            .any(|w| w == "accents" || w == "pane_group.border")
    );
}

#[test]
fn jsonc_block_comments_preserve_error_positions() {
    for newline in ["\n", "\r\n"] {
        for (lines, expected) in [
            (
                &["{", "  /* A", "     B", "     C */", "  ?", "}"][..],
                (5, 3),
            ),
            (&["{", "  /* A", "     B", "}"][..], (2, 3)),
            (&["{}", " /*"][..], (2, 2)),
            (&["{", " ?", " /*"][..], (2, 2)),
        ] {
            let input = lines.join(newline);
            let error = parse_family(input.into_bytes()).unwrap_err();
            let json = error
                .get_ref()
                .unwrap()
                .downcast_ref::<serde_json::Error>()
                .unwrap();
            assert_eq!((json.line(), json.column()), expected, "{lines:?}");
        }
    }
}

const FAMILY: &str = r##"{
    "$schema": "https://example.invalid/themes/v0.2.0/nowhere.json",
    "name": "Mẫu // /* sáng */ \"tối\"",
    "themes": [
        {"name":"Ngày", "appearance":"light", "style":{"text":"#001122"}},
        /* 文字列の外にあるコメントを無視するための例。
           Mẫu để kiểm tra bỏ qua chú thích ngoài chuỗi. */
        {"name":"Đêm", "appearance":"dark", "style":{
            "background":"#123456", "text":"#abcdef", "text.muted":"#abbccd", "border":"#234567",
            "editor.background":"#171819", "editor.foreground":"#bcbdbf",
            "editor.gutter.background":"#252627", "editor.line_number":"#898a8b",
            "editor.active_line.background":"#38393a", "panel.background":"#404142",
            "tab_bar.background":"#525354", "tab.active_background":"#626364",
            "tab.inactive_background":"#727374",
            "players":[{"cursor":"#fff", "selection":"#abcdef66"}, {"cursor":"#000"}],
            "syntax":{"keyword":{"color":"#cafeba", "background_color":"#405060",
                "font_style":"italic", "font_weight":700,}},
        }}, // 末尾のコンマを検出するため。 Để kiểm tra dấu phẩy cuối.
    ],
}"##;

fn imported() -> Appearance {
    let mut state = Appearance::default();
    state
        .add_family(parse_family(FAMILY.as_bytes().to_vec()).unwrap())
        .unwrap();
    state.set_pair(Some(0), Some(1)).unwrap();
    state
}

#[test]
fn jsonc_preserves_strings_and_kit_receives_distinct_workbench_editor_and_syntax_roles() {
    let state = imported();
    assert_eq!(state.family_name(), "Mẫu // /* sáng */ \"tối\"");
    assert_eq!(state.themes()[0].name, "Ngày");
    assert!(state.themes()[1].warnings.is_empty());
    assert_eq!(
        state.palette(false).color("foreground"),
        rgb(0x001122).into()
    );
    let palette = state.palette(true);
    let mut theme = Theme::default();
    theme.apply_config(&palette.kit_config());
    assert!(theme.is_dark());
    assert_eq!(theme.theme_name().as_ref(), "Đêm");
    assert_eq!(theme.background, rgb(0x123456).into());
    assert_eq!(theme.foreground, rgb(0xabcdef).into());
    assert_eq!(theme.muted_foreground, rgb(0xabbccd).into());
    assert_eq!(theme.border, rgb(0x234567).into());
    assert_eq!(theme.sidebar, rgb(0x404142).into());
    assert_eq!(theme.tab_bar, rgb(0x525354).into());
    assert_eq!(theme.tab_active, rgb(0x626364).into());
    assert_eq!(theme.tab, rgb(0x727374).into());
    assert_eq!(
        theme.highlight_theme.style.editor_line_number,
        Some(rgb(0x898a8b).into())
    );
    let editor = palette.editor_style();
    assert_eq!(editor.background, rgb(0x171819).into());
    assert_eq!(editor.foreground, rgb(0xbcbdbf).into());
    assert_eq!(editor.editor_gutter_background, Some(rgb(0x252627).into()));
    assert_eq!(editor.editor_active_line, Some(rgb(0x38393a).into()));
    assert_eq!(editor.selection, rgba(0xabcdef66).into());
    assert_eq!(editor.caret, rgb(0xffffff).into());
    let mut parser = SyntaxHighlighter::new("sql");
    let text = Rope::from_str("SELECT 42;");
    parser.update(None, &text, None);
    let spans = parser.styles(&(0..text.len()), editor.highlight_styles.as_ref());
    let keyword = spans
        .iter()
        .find(|(range, _)| range.contains(&0))
        .unwrap()
        .1;
    assert_eq!(keyword.color, Some(rgb(0xcafeba).into()));
    assert_eq!(keyword.background_color, Some(rgb(0x405060).into()));
    assert_eq!(keyword.font_style, Some(FontStyle::Italic));
    assert_eq!(keyword.font_weight, Some(FontWeight::BOLD));
}

#[test]
fn bad_tokens_fall_back_individually_without_losing_valid_sibling_styles() {
    let mut state = Appearance::default();
    let fallback = state.palette(true).editor_style();
    state
        .add_family(json!({"name":"Mẫu", "themes":[{
            "name":"Tối", "appearance":"dark", "style":{
                "editor.background":"#notrgb", "editor.foreground":"#ffcc00",
                "players":[{"cursor":"#234xyz", "selection":"#12345678"}],
                "terminal.background":"#000", "unknown.role":"#999",
                "syntax":{"keyword":{"color":false,"font_style":"italic","font_weight":455}}
            }
        }]}))
        .unwrap();
    state.set_pair(None, Some(0)).unwrap();
    let editor = state.palette(true).editor_style();
    assert_eq!(editor.background, fallback.background);
    assert_eq!(editor.caret, fallback.caret);
    assert_eq!(editor.foreground, rgb(0xffcc00).into());
    assert_eq!(editor.selection, rgba(0x12345678).into());
    let keyword = editor.highlight_styles.style("keyword").unwrap();
    assert_eq!(
        keyword.color,
        fallback.highlight_styles.style("keyword").unwrap().color
    );
    assert_eq!(keyword.font_style, Some(FontStyle::Italic));
    assert_eq!(keyword.font_weight, None);
    let warnings = &state.themes()[0].warnings;
    for role in [
        "editor.background",
        "players[0].cursor",
        "border",
        "unknown.role",
        "syntax.keyword.color",
        "syntax.keyword.font_weight",
    ] {
        assert!(warnings.iter().any(|s| s == role), "{role}: {warnings:?}");
    }
    assert!(!warnings.iter().any(|s| s.contains("terminal")));
}

#[test]
fn malformed_family_or_wrong_mode_cannot_replace_even_half_a_pair() {
    let mut state = imported();
    for data in ["{}/*", "[1,,]", "{,}", "[/* */ ,]", "{\"a\":1/* */2}"] {
        assert!(parse_family(data.as_bytes().to_vec()).is_err(), "{data}");
    }
    for bad in [
        json!([]),
        json!({"name":"A","themes":[]}),
        json!({"name":"A","themes":[
            {"name":"B","appearance":"light","style":{}}, {"name":"C","appearance":"dark","style":[]}
        ]}),
        json!({"name":"A","themes":[{"name":"B","appearance":"dim","style":{}}]}),
    ] {
        assert!(state.add_family(bad).is_err());
    }
    assert!(state.set_pair(None, Some(0)).is_err());
    assert!(state.set_pair(Some(2), None).is_err());
    assert_eq!(state.pair(), (Some(0), Some(1)));
    assert_eq!(
        state.palette(true).color("background"),
        rgb(0x123456).into()
    );
}

#[test]
fn selected_pair_survives_source_deletion_mode_changes_and_restart() {
    let dir = std::env::temp_dir().join(format!(
        "securevault-themes-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let source = dir.join("family.json");
    let config = dir.join("config/appearance.json");
    fs::write(&source, FAMILY).unwrap();
    let mut state = Appearance::load(&config).unwrap();
    state.import(&source).unwrap();
    state.set_pair(Some(0), Some(1)).unwrap();
    state.select(Choice::Dark).unwrap();
    state.vietnamese = true;
    state.save(&config).unwrap();
    let saved = fs::read(&config).unwrap();
    let mut nested = json!(0);
    for _ in 0..125 {
        nested = Value::Array(vec![nested]);
    }
    let mut family = parse_family(FAMILY.as_bytes().to_vec()).unwrap();
    family["extra"] = nested;
    fs::write(&source, serde_json::to_vec(&family).unwrap()).unwrap();
    state.import(&source).unwrap();
    assert!(state.save(&config).is_err());
    assert_eq!(fs::read(&config).unwrap(), saved);
    fs::remove_file(source).unwrap();
    let mut restored = Appearance::load(&config).unwrap();
    assert!(restored.vietnamese);
    assert_eq!(
        restored.palette(false).color("background"),
        rgb(0x123456).into()
    );
    restored.select(Choice::Light).unwrap();
    assert_eq!(
        restored.palette(true).color("foreground"),
        rgb(0x001122).into()
    );
    restored.select(Choice::System).unwrap();
    assert!(restored.palette(true).dark);
    assert!(!restored.palette(false).dark);
    restored.reset();
    restored.save(&config).unwrap();
    let restored = Appearance::load(&config).unwrap();
    assert!(restored.vietnamese);
    assert_eq!(restored.pair(), (None, None));
    assert_eq!(
        restored.palette(true).color("background"),
        Appearance::default().palette(true).color("background")
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn legacy_appearance_uses_english_but_invalid_language_is_rejected() {
    let mut data = json!({"choice":"dark","light":null,"dark":null,"families":[]});
    let state = Appearance::decode(&serde_json::to_vec(&data).unwrap()).unwrap();
    assert!(!state.vietnamese);
    assert!(state.palette(false).dark);
    data["language"] = json!("unknown");
    assert!(Appearance::decode(&serde_json::to_vec(&data).unwrap()).is_err());
}
