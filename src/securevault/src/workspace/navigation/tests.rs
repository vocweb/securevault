use super::*;
use crate::editor::{OpenMode, Tabs};
use gpui_kit::{Keystroke, OperatingSystem};
use std::path::Path;

#[test]
fn quick_open_keeps_distinct_paths_and_utf8_highlights() {
    let roots = [Path::new("Đội"), Path::new("日本")];
    let files = [
        Path::new("Đội/mới/Ghi chú.md"),
        Path::new("日本/mới/Ghi chú.md"),
        Path::new("khác/Ghi chú.md"),
        Path::new("日本/../khác/Ghi chú.md"),
    ];
    let mut picker = quick_open(&roots, files, "gCÚ", 42);
    let row = picker.selected().unwrap();
    assert_eq!(row.path, files[0]);
    assert_eq!(row.name_matches, [0..1, 4..5, 6..8]);
    picker.move_by(1);
    let (focus, chosen) = picker.confirm().unwrap();
    assert_eq!(focus, 42);
    assert_eq!(chosen.path, files[1]);
    assert!(chosen.mode == OpenMode::Regular);
    let found = quick_open(&roots, files, "日/mớ/gc", 7);
    assert_eq!(found.selected().unwrap().path, files[1]);
    assert_eq!(found.cancel(), 7);
    let mut empty = quick_open(&roots, files, "khác", 42);
    empty.move_by(-1);
    assert!(empty.confirm().is_none());
}

#[test]
fn jumps_use_editor_columns_not_utf8_offsets_and_keep_the_final_blank_line() {
    let text = Rope::from("Việt\n日本a\u{301}\n");
    let pos = go_to_line(&text, "2:3").unwrap();
    assert_eq!(text.position_to_offset(&pos), "Việt\n日本".len());
    assert_eq!(go_to_line(&text, "2:99"), Some(Position::new(1, 4)));
    assert_eq!(go_to_line(&text, "3"), Some(Position::new(2, 0)));
    for invalid in ["", "0", "1:0", "2:", "1:1:2", "-1", "4294967296"] {
        assert_eq!(go_to_line(&text, invalid), None, "{invalid}");
    }
}

#[test]
fn history_skips_closed_views_and_new_jumps_replace_the_forward_branch() {
    let mut tabs = Tabs::default();
    let a = Location {
        view: tabs.new_text(0, "one"),
        position: Position::new(0, 2),
    };
    let b = Location {
        view: tabs.new_text(1, "two"),
        position: Position::new(0, 1),
    };
    let c = Location {
        view: a.view,
        position: Position::new(0, 0),
    };
    let mut history = History::default();
    history.record(a, b);
    history.record(b, c);
    assert_eq!(history.back(c, |id| tabs.contains(id)), Some(b));
    assert_eq!(history.forward(b, |id| tabs.contains(id)), Some(c));
    tabs.close(b.view, false);
    assert_eq!(history.back(c, |id| tabs.contains(id)), Some(a));
    history.record(
        a,
        Location {
            position: Position::new(0, 1),
            ..a
        },
    );
    assert_eq!(history.forward(a, |id| tabs.contains(id)), None);
}

fn key(map: &mut Keymap, context: Context<'_>, stroke: &'static str) -> KeyResult {
    map.press(context, &Keystroke::parse(stroke).unwrap())
}

#[test]
fn os_chords_must_complete_in_the_same_context() {
    let editor = Context {
        focus: Focus::Editor,
        enabled: &|_| true,
    };
    for (os, save, prefix) in [
        (OperatingSystem::Mac, "cmd-alt-s", "cmd-k"),
        (OperatingSystem::Windows, "s", "ctrl-k"),
        (OperatingSystem::Linux, "ctrl-alt-s", "ctrl-k"),
    ] {
        let mut map = Keymap::new(os);
        for focus in [Focus::Ime, Focus::Dialog, Focus::Search, Focus::Picker] {
            assert_eq!(key(&mut map, editor, prefix), KeyResult::Pending);
            assert_eq!(
                key(&mut map, Context { focus, ..editor }, save),
                KeyResult::Ignored
            );
            assert_eq!(key(&mut map, editor, "n"), KeyResult::Ignored);
        }
        assert_eq!(key(&mut map, editor, prefix), KeyResult::Pending);
        assert_eq!(
            key(&mut map, editor, "n"),
            KeyResult::Run(Action::ReopenWithEncoding)
        );
        if os == OperatingSystem::Windows {
            assert_eq!(key(&mut map, editor, prefix), KeyResult::Pending);
        }
        assert_eq!(key(&mut map, editor, save), KeyResult::Run(Action::SaveAll));
        if os != OperatingSystem::Mac {
            assert_eq!(
                key(&mut map, editor, "f1"),
                KeyResult::Run(Action::CommandPalette)
            );
        }
    }
}

#[test]
fn palette_uses_local_history_but_rechecks_availability_before_dispatch() {
    let mut map = Keymap::new(OperatingSystem::Mac);
    let context = Context {
        focus: Focus::Editor,
        enabled: &|a| matches!(a, Action::Save | Action::SaveAll),
    };
    let label = |action| match action {
        Action::Save => "File: Save",
        Action::SaveAll => "File: Save All",
        _ => unreachable!(),
    };
    assert_eq!(map.dispatch(context, Action::Save), Some(Action::Save));
    assert_eq!(
        key(&mut map, context, "cmd-alt-s"),
        KeyResult::Run(Action::SaveAll)
    );
    let mut restored = Keymap::new(OperatingSystem::Mac);
    restored.restore_recent(map.recent_ids());
    let picker = restored.palette(context, "", label, 9);
    assert_eq!(picker.selected().unwrap().action, Action::SaveAll);
    let (focus, row) = restored
        .palette(context, "fsvall", label, 9)
        .confirm()
        .unwrap();
    assert_eq!(focus, 9);
    assert_eq!(row.action, Action::SaveAll);
    assert_eq!(
        restored.dispatch(
            Context {
                enabled: &|_| false,
                ..context
            },
            row.action
        ),
        None
    );
    assert_eq!(
        restored.dispatch(context, row.action),
        Some(Action::SaveAll)
    );
    assert!(
        restored
            .palette(context, "open", label, 9)
            .selected()
            .is_none()
    );
}

#[test]
fn invalid_binding_file_never_replaces_the_last_good_shortcuts() {
    let editor = Context {
        focus: Focus::Editor,
        enabled: &|_| true,
    };
    let mut map = Keymap::new(OperatingSystem::Windows);
    map.load_json(r#"{"workspace::SaveAll":["ctrl-alt-j"]}"#)
        .unwrap();
    for bad in [
        "{\n\"workspace::SaveAll\": [\"ctrl-\"]}",
        "{\n\"workspace::SaveAll\": [\"ctrl-s\"]}",
        "{\n\"workspace::SaveAll\": [\"ctrl-k\"]}",
        "{\n\"workspace::SaveAll\": [\"j\"]}",
        "{\n\"alien::Launch\": [\"ctrl-j\"]}",
        "{\ninvalid}",
    ] {
        assert_eq!(map.load_json(bad).unwrap_err().line, 2, "{bad}");
        assert_eq!(
            key(&mut map, editor, "ctrl-alt-j"),
            KeyResult::Run(Action::SaveAll)
        );
    }
    assert_eq!(key(&mut map, editor, "ctrl-k"), KeyResult::Pending);
    assert_eq!(key(&mut map, editor, "s"), KeyResult::Ignored);
    map.reset();
    assert_eq!(key(&mut map, editor, "ctrl-alt-j"), KeyResult::Ignored);
    assert_eq!(key(&mut map, editor, "ctrl-k"), KeyResult::Pending);
    assert_eq!(key(&mut map, editor, "s"), KeyResult::Run(Action::SaveAll));
}

#[test]
fn keyboard_actions_follow_focus_instead_of_stealing_text_input() {
    let editor = Context {
        focus: Focus::Editor,
        enabled: &|_| true,
    };
    let mut map = Keymap::new(OperatingSystem::Mac);
    for (stroke, action) in [
        ("cmd-n", Action::NewFile),
        ("cmd-o", Action::OpenPath),
        ("cmd-f", Action::OpenFind),
        ("cmd-s", Action::Save),
        ("cmd-w", Action::CloseTab),
    ] {
        assert_eq!(key(&mut map, editor, stroke), KeyResult::Run(action));
        assert_eq!(
            key(
                &mut map,
                Context {
                    focus: Focus::Search,
                    ..editor
                },
                stroke
            ),
            KeyResult::Ignored
        );
    }
    let tree = Context {
        focus: Focus::Tree,
        ..editor
    };
    assert_eq!(
        key(&mut map, tree, "cmd-x"),
        KeyResult::Run(Action::CutEntry)
    );
    assert_eq!(key(&mut map, editor, "cmd-x"), KeyResult::Run(Action::Cut));
}

#[test]
fn swapping_shortcuts_exposes_the_same_commands_to_palette_and_keys() {
    let context = Context {
        focus: Focus::Editor,
        enabled: &|_| true,
    };
    let mut map = Keymap::new(OperatingSystem::Linux);
    map.load_json(
        r#"{
        "workspace::Save": ["ctrl-alt-s"],
        "workspace::SaveAll": ["ctrl-s"]
    }"#,
    )
    .unwrap();
    let action = Action::SaveAll;
    assert!(map.is_custom(action));
    let shortcut = map.shortcuts(action).next().unwrap();
    assert_eq!(shortcut[0].inner(), &Keystroke::parse("ctrl-s").unwrap());
    assert_eq!(key(&mut map, context, "ctrl-s"), KeyResult::Run(action));
    assert_eq!(map.dispatch(context, action), Some(action));
    assert_eq!(map.recent_ids().collect::<Vec<_>>(), ["workspace::SaveAll"]);
    assert_eq!(
        key(&mut map, context, "ctrl-alt-s"),
        KeyResult::Run(Action::Save)
    );
}

#[test]
fn file_name_matches_rank_above_directory_matches_and_roots_may_overlap() {
    let roots = [Path::new("root"), Path::new("root/file")];
    let files = [
        Path::new("root/file/notes.md"),
        Path::new("root/docs/File.md"),
        Path::new("root/file/notes.md"),
    ];
    let picker = quick_open(&roots, files, "fle", ());
    let paths: Vec<_> = picker.rows().iter().map(|row| row.path).collect();
    assert_eq!(paths, [files[1], files[0]]);
}
