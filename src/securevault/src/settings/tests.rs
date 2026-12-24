use super::*;
use std::fs;

#[test]
fn nested_sources_invalid_reload_and_document_override() {
    let root = std::env::temp_dir().join(format!("sv-settings-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let sub = root.join("notes");
    for dir in [&root, &sub] {
        fs::create_dir_all(dir.join(".securevault")).unwrap();
    }
    let user = root.join("settings.json");
    let project = root.join(".securevault/settings.json");
    let nearest = sub.join(".securevault/settings.json");
    let path = sub.join("A.md");
    fs::write(&user, r#"{"tab_size":2,"buffer_font_size":16}"#).unwrap();
    fs::write(&project, r#"{"tab_size":3,"autosave":true,"format_on_save":"external","languages":{"Markdown":{"tab_size":5}}}"#).unwrap();
    fs::write(
        &nearest,
        r#"{"tab_size":6,"languages":{"Markdown":{"tab_size":7}}}"#,
    )
    .unwrap();
    let mut store = SettingsStore::default();
    let resolve = |store: &mut SettingsStore, root, newline| {
        store
            .resolve(Some(&user), root, &path, "Markdown", newline)
            .unwrap()
    };
    let first = resolve(&mut store, Some(&root), None);
    assert_eq!(first.editor.tab_size, 7);
    assert_eq!(first.editor.font_size, Some(16.));
    assert!(!first.editor.autosave && first.editor.wrap && !first.editor.trim);
    assert_eq!(first.warnings.len(), 2);
    fs::write(&nearest, "{\n?").unwrap();
    let bad = resolve(&mut store, Some(&root), None);
    assert_eq!(bad.editor, first.editor);
    assert!(
        bad.warnings
            .iter()
            .any(|w| w.path == nearest && w.detail.contains("line 2"))
    );
    assert_eq!(fs::read_to_string(&nearest).unwrap(), "{\n?");
    fs::remove_file(&nearest).unwrap();
    assert_eq!(resolve(&mut store, Some(&root), None).editor.tab_size, 5);
    fs::write(
        root.join(".editorconfig"),
        "[*]\ntrim_trailing_whitespace=true\n",
    )
    .unwrap();
    fs::write(sub.join(".editorconfig"), "root=true\n[*.txt]\ntrim_trailing_whitespace=true\n[*.md]\nindent_style=tab\nindent_size=tab\ntab_width=8\nend_of_line=crlf\ninsert_final_newline=false\n").unwrap();
    let ec = resolve(&mut store, Some(&root), None).editor;
    assert_eq!(ec.tab_size, 8);
    assert!(ec.hard_tabs && !ec.trim && !ec.final_newline);
    assert_eq!(ec.newline, Some(Newline::CrLf));
    assert_eq!(
        resolve(&mut store, Some(&root), Some(Newline::Lf))
            .editor
            .newline,
        Some(Newline::Lf)
    );
    assert_eq!(resolve(&mut store, None, None).editor.tab_size, 2);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn user_controls_preserve_layers_and_apply_new_format_only_to_new_documents() {
    use local::{Encoding, Request, Workspace};
    use serde_json::json;
    let root = std::env::temp_dir().join(format!("sv-controls-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let file = root.join("settings.json");
    fs::write(&file, r#"{"languages":{"Markdown":{"tab_size":7}}}"#).unwrap();
    let mut ws = Workspace::default();
    let original = ws.new_text();
    for (key, value) in [
        ("buffer_font_size", json!(8)),
        ("tab_size", json!(16)),
        ("new_file_encoding", json!("UTF-16 LE")),
        ("new_file_ending", json!("crlf")),
        ("use_editorconfig", json!(false)),
        ("show_whitespaces", json!("selection")),
    ] {
        update_user(&file, key, value).unwrap();
    }
    let path = root.join("new.md");
    fs::write(
        root.join(".editorconfig"),
        "[*]\nindent_size=3\nend_of_line=lf\n",
    )
    .unwrap();
    let e = EditorSettings::for_save(&path, Some(&root), Some(&file)).unwrap();
    assert_eq!(e.tab_size, 7);
    assert!(e.selection_only && !e.whitespace);
    let pane = ws.new_with_format(&e);
    assert!(!pane.dirty());
    assert_eq!(original.encoding(), Encoding::Utf8);
    pane.edit("a  \nb");
    ws.prepare_save(&pane, Request::As(&path))
        .unwrap()
        .run_for_editor(Some(&root), Some(&file))
        .unwrap();
    assert_eq!(
        fs::read(&path).unwrap(),
        b"\xff\xfea\0 \0 \0\r\0\n\0b\0\r\0\n\0"
    );
    for (key, n) in [
        ("tab_size", 0),
        ("tab_size", 17),
        ("buffer_font_size", 7),
        ("buffer_font_size", 73),
    ] {
        assert!(update_user(&file, key, json!(n)).is_err());
    }
    fs::write(&file, "{bad").unwrap();
    assert!(update_user(&file, "tab_size", json!(2)).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"{bad");
    fs::remove_dir_all(root).unwrap();
}
