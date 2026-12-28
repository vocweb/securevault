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
    let e = original
        .resolve_settings(Some(&file), Some(&root), &path, "markdown")
        .unwrap()
        .editor;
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

#[test]
fn document_settings_follow_roots_languages_and_split_without_editing_text() {
    let base = std::env::temp_dir().join(format!("sv-document-settings-{}", std::process::id()));
    let first_root = base.join("first");
    let second_root = base.join("second");
    for root in [&first_root, &second_root] {
        fs::create_dir_all(root.join(".securevault")).unwrap();
        fs::write(root.join("note.rs"), "unchanged  ").unwrap();
    }
    let user = base.join("user.json");
    fs::write(
        &user,
        r#"{"tab_size":2,"buffer_font_family":"User Mono","languages":{"Rust":{"tab_size":3}}}"#,
    )
    .unwrap();
    let first_config = first_root.join(".securevault/settings.json");
    fs::write(&first_config, r#"{"buffer_font_family":"First Mono","languages":{"Rust":{"tab_size":5},"Markdown":{"tab_size":7}}}"#).unwrap();
    fs::write(
        second_root.join(".securevault/settings.json"),
        r#"{"tab_size":6,"buffer_font_family":"Second Mono"}"#,
    )
    .unwrap();
    let mut workspace = local::Workspace::default();
    let first_path = first_root.join("note.rs");
    let second_path = second_root.join("note.rs");
    let first = workspace.open(&first_path).unwrap();
    let second = workspace.open(&second_path).unwrap();
    let resolve = |file: &local::Pane, root: &Path, path: &Path, language| {
        file.resolve_settings(Some(&user), Some(root), path, language)
            .unwrap()
    };
    let a = resolve(&first, &first_root, &first_path, "rust").editor;
    let b = resolve(&second, &second_root, &second_path, "rust").editor;
    assert_eq!((a.tab_size, a.font.as_deref()), (5, Some("First Mono")));
    assert_eq!((b.tab_size, b.font.as_deref()), (6, Some("Second Mono")));
    assert!(!a.wrap && !b.wrap);
    let split = first.clone();
    fs::write(&first_config, "{\n?").unwrap();
    let split_settings = resolve(&split, &first_root, &first_path, "rust");
    assert_eq!(split_settings.editor, a);
    assert!(
        split_settings
            .warnings
            .iter()
            .any(|w| w.detail.contains("line 2"))
    );
    let markdown = resolve(&first, &first_root, &first_path, "markdown").editor;
    assert_eq!(markdown.tab_size, 7);
    assert!(markdown.wrap && !markdown.trim);
    fs::write(
        first_root.join(".editorconfig"),
        "root=true\n[*.rs]\nindent_style=tab\nindent_size=8\n",
    )
    .unwrap();
    let editorconfig = resolve(&first, &first_root, &first_path, "rust").editor;
    assert_eq!(editorconfig.tab_size, 8);
    assert!(editorconfig.hard_tabs);
    assert_eq!(
        resolve(&second, &second_root, &second_path, "rust").editor,
        b
    );
    fs::write(
        &first_config,
        r#"{"tab_size":4,"buffer_font_family":"Updated Mono"}"#,
    )
    .unwrap();
    fs::remove_file(first_root.join(".editorconfig")).unwrap();
    let updated = resolve(&split, &first_root, &first_path, "rust").editor;
    assert_eq!(
        (updated.tab_size, updated.font.as_deref()),
        (4, Some("Updated Mono"))
    );
    for file in [&first, &second, &split] {
        assert_eq!(&*file.text(), "unchanged  ");
        assert_eq!(file.revision(), 0);
        assert!(!file.dirty());
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn bindings_share_last_good_configuration_without_sharing_fixture_state() {
    let root = std::env::temp_dir().join(format!("sv-settings-bindings-{}", std::process::id()));
    fs::create_dir_all(root.join(".securevault")).unwrap();
    let config = root.join(".securevault/settings.json");
    let a = root.join("a.txt");
    let b = root.join("b.txt");
    fs::write(&a, "a\n").unwrap();
    fs::write(&b, "b\n").unwrap();
    fs::write(
        &config,
        r#"{"tab_size":6,"buffer_font_family":"Shared Mono","remove_trailing_whitespace_on_save":false,"ensure_final_newline_on_save":false}"#,
    )
    .unwrap();
    let cache = std::sync::Arc::new(std::sync::Mutex::new(SettingsStore::default()));
    let mut first_binding = local::Workspace::default();
    let first = first_binding.open(&a).unwrap();
    first.set_settings_store(cache.clone());
    let expected = first
        .resolve_settings(None, Some(&root), &a, "plaintext")
        .unwrap()
        .editor;
    fs::write(&config, "{\n?").unwrap();
    let mut second_binding = local::Workspace::default();
    let second = second_binding.open(&b).unwrap();
    let split = second.clone();
    second.set_settings_store(cache);
    let resolution = split
        .resolve_settings(None, Some(&root), &b, "plaintext")
        .unwrap();
    assert_eq!(resolution.editor, expected);
    assert_eq!(resolution.editor.tab_size, 6);
    assert_eq!(resolution.editor.font.as_deref(), Some("Shared Mono"));
    assert!(
        resolution
            .warnings
            .iter()
            .any(|warning| { warning.path == config && warning.detail.contains("line 2") })
    );
    second.edit("keep bytes  ");
    let warnings = second_binding
        .prepare_save(&second, local::Request::Save)
        .unwrap()
        .run_for_editor(Some(&root), None)
        .unwrap();
    assert_eq!(fs::read(&b).unwrap(), b"keep bytes  ");
    assert!(!warnings.is_empty());
    assert!(!split.dirty());
    assert_eq!(&*first.text(), "a\n");
    assert!(!first.dirty());
    fs::remove_dir_all(root).unwrap();
}
