use super::*;
use crate::local::{Disk, Request, Workspace};
use std::sync::atomic::{AtomicU64, Ordering};

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "securevault-files-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn dir(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn file(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn create_and_move_never_clobber_or_escape_the_parent() {
    let tree = Sandbox::new();
    let parent = create(&tree.0, OsStr::new("notes"), Kind::Folder).unwrap();
    let old = tree.file("notes/old.txt", "old");
    let kept = tree.file("notes/kept.txt", "kept");
    for name in [
        "",
        ".",
        "..",
        "../escaped",
        "old.txt/",
        "sub/name",
        "kept.txt",
    ] {
        assert!(create(&parent, OsStr::new(name), Kind::File).is_err());
        assert!(move_entry(&old, &parent, OsStr::new(name)).is_err());
    }
    assert_eq!(fs::read(&old).unwrap(), b"old");
    assert_eq!(fs::read(&kept).unwrap(), b"kept");
    assert!(!tree.0.join("escaped").exists());
    let made = create(&parent, OsStr::new("新規"), Kind::File).unwrap();
    assert!(made.is_file());
}

#[test]
fn folder_move_rebases_only_descendants_and_rename_preserves_extension() {
    let tree = Sandbox::new();
    let folder = tree.dir("one/sub");
    let file = tree.file("one/sub/日本語.txt", "saved");
    let other = tree.dir("two");
    let mut store = Workspace::default();
    let pane = store.open(&file).unwrap();
    let second = pane.clone();
    pane.edit("unsaved");
    let moved = move_entry(&folder, &other, OsStr::new("notes")).unwrap();
    assert_eq!(moved.rebase(&folder), Some(other.join("notes")));
    assert_eq!(moved.rebase(&tree.0.join("one/sub2/test.txt")), None);
    let new_file = moved.rebase(&file).unwrap();
    assert_eq!(new_file, other.join("notes/日本語.txt"));
    pane.follow_move(&moved).unwrap();
    assert_eq!(second.path(), Some(new_file.clone()));
    assert!(second.dirty());
    let renamed = rename_stem(&new_file, OsStr::new("a.b")).unwrap();
    assert_eq!(renamed.to, other.join("notes/a.b.txt"));
    assert_eq!(fs::read(&renamed.to).unwrap(), b"saved");
    second.follow_move(&renamed).unwrap();
    store.save(&pane, Request::Save).unwrap();
    assert_eq!(fs::read(&renamed.to).unwrap(), b"unsaved");
    assert!(!file.exists());
}

#[test]
fn repeat_copy_keeps_extensions_and_consumed_cut_cannot_move_a_recreated_source() {
    let tree = Sandbox::new();
    let old = tree.file("a.b.md", "A");
    let hidden = tree.file(".env", "B");
    let mut clip = Clipboard::new(Transfer::Copy, &[old.clone(), hidden]).unwrap();
    for _ in 0..2 {
        let report = clip.paste(&tree.0);
        assert!(report.iter().all(|entry| entry.result.is_ok()));
    }
    assert_eq!(fs::read(tree.0.join("a.b copy.md")).unwrap(), b"A");
    assert_eq!(fs::read(tree.0.join("a.b copy 1.md")).unwrap(), b"A");
    assert_eq!(fs::read(tree.0.join(".env copy 1")).unwrap(), b"B");
    let mut clip = Clipboard::new(Transfer::Cut, std::slice::from_ref(&old)).unwrap();
    let dst = tree.dir("dst");
    let result = clip.paste(&dst);
    assert!(matches!(&result[0].result, Ok(Change::Moved(_))));
    assert!(!old.exists());
    fs::write(&old, "unrelated").unwrap();
    assert!(clip.paste(&dst).is_empty());
    assert_eq!(fs::read(old).unwrap(), b"unrelated");
    assert_eq!(fs::read(dst.join("a.b.md")).unwrap(), b"A");
}

#[test]
fn deletion_scopes_dirty_descendants_and_never_substitutes_permanent_for_trash() {
    let tree = Sandbox::new();
    let folder = tree.dir("folder");
    let child = tree.file("folder/a", "old");
    let outside = tree.file("other", "unrelated");
    let mut store = Workspace::default();
    let pane = store.open(&child).unwrap();
    pane.edit("draft");
    let peers = [(&store, &pane)];
    let selection = [folder.clone(), child.clone()];
    let result = delete(&selection, &peers, Delete::Permanent, |scope| {
        assert_eq!(scope.items, [(folder.clone(), Kind::Folder)]);
        assert_eq!(scope.dirty, [child.clone()]);
        Confirmation::Cancel
    })
    .unwrap();
    assert!(result.is_empty());
    assert_eq!(fs::read(&child).unwrap(), b"old");
    let result = delete(
        &selection,
        &peers,
        Delete::Trash(&mut |_| Err(ErrorKind::PermissionDenied.into())),
        |_| Confirmation::Confirm,
    )
    .unwrap();
    assert!(result[0].result.is_err());
    assert_eq!(pane.disk(), Disk::Current);
    assert_eq!(fs::read(&child).unwrap(), b"old");
    let result = delete(&selection, &peers, Delete::Permanent, |_| {
        Confirmation::Confirm
    })
    .unwrap();
    assert!(matches!(result[0].result, Ok(Change::Deleted)));
    assert!(!folder.exists());
    assert_eq!(pane.disk(), Disk::Deleted);
    assert_eq!(&*pane.text(), "draft");
    assert!(store.save(&pane, Request::Auto).is_err());
    assert_eq!(fs::read(outside).unwrap(), b"unrelated");
}

#[test]
fn deletion_rejects_a_replaced_item_and_preserves_other_trash_results() {
    let tree = Sandbox::new();
    let a = tree.file("a", "A");
    let b = tree.file("b", "B");
    let bin = tree.dir("bin");
    let result = delete(
        &[a.clone(), b.clone()],
        &[],
        Delete::Trash(&mut |p| fs::rename(p, bin.join(p.file_name().unwrap()))),
        |_| {
            fs::write(&a, "changed").unwrap();
            Confirmation::Confirm
        },
    )
    .unwrap();
    assert!(result[0].result.is_err());
    assert_eq!(fs::read(a).unwrap(), b"changed");
    assert_eq!(fs::read(bin.join("b")).unwrap(), b"B");
    assert!(!b.exists());
}

#[test]
fn external_drop_on_file_keeps_bytes_skips_one_conflict_and_continues_after_error() {
    let tree = Sandbox::new();
    let src = tree.dir("src");
    let dst = tree.dir("dst");
    let target = tree.file("dst/existing", "old");
    let existing = tree.file("src/existing", "new");
    let folder = tree.dir("src/docs");
    tree.dir("src/docs/empty");
    let binary = tree.file("src/docs/bin", [0, 0xff, 7, 0]);
    tree.file("src/docs/utf16", [0xff, 0xfe, 65, 0]);
    let result = import(
        &[existing, src.join("missing"), folder],
        &target,
        &[],
        |_, _| Collision::Cancel,
    );
    assert!(matches!(result[0].result, Ok(Change::Skipped)));
    assert!(result[1].result.is_err());
    assert_eq!(fs::read(&target).unwrap(), b"old");
    assert!(!dst.join("existing copy").exists());
    assert!(dst.join("docs/empty").is_dir());
    assert_eq!(fs::read(dst.join("docs/bin")).unwrap(), [0, 0xff, 7, 0]);
    assert_eq!(fs::read(binary).unwrap(), [0, 0xff, 7, 0]);
    assert_eq!(
        fs::read(dst.join("docs/utf16")).unwrap(),
        [0xff, 0xfe, 65, 0]
    );
}

#[test]
fn nested_replace_keeps_dirty_buffer_in_conflict_and_cancel_skips_only_its_sibling() {
    let tree = Sandbox::new();
    let src = tree.dir("src/docs");
    let dst = tree.dir("dst");
    tree.dir("dst/docs");
    tree.file("src/docs/a", "new");
    tree.file("src/docs/b", "new B");
    let a = tree.file("dst/docs/a", "old");
    let b = tree.file("dst/docs/b", "old B");
    let mut store = Workspace::default();
    let pane = store.open(&a).unwrap();
    pane.edit("draft");
    let result = import(&[src], &dst, &[(&store, &pane)], |_, target| {
        if target == b {
            Collision::Cancel
        } else {
            Collision::Replace
        }
    });
    assert!(result.iter().all(|item| item.result.is_ok()));
    assert_eq!(fs::read(&a).unwrap(), b"new");
    assert_eq!(fs::read(b).unwrap(), b"old B");
    assert_eq!(pane.disk(), Disk::Conflict);
    assert_eq!(&*pane.text(), "draft");
    assert!(store.save(&pane, Request::Auto).is_err());
}

#[test]
fn import_rechecks_destination_after_prompt_and_rejects_recursive_or_self_copy() {
    let tree = Sandbox::new();
    let src = tree.dir("src");
    let child = tree.dir("src/child");
    let dst = tree.dir("dst");
    let file = tree.file("src/a", "new");
    let kept = tree.file("dst/a", "old");
    let result = import(std::slice::from_ref(&file), &dst, &[], |_, target| {
        fs::write(target, "external change").unwrap();
        Collision::Replace
    });
    assert!(result[0].result.is_err());
    assert_eq!(fs::read(kept).unwrap(), b"external change");
    for (from, to) in [(&file, &src), (&src, &child)] {
        assert!(
            import(std::slice::from_ref(from), to, &[], |_, _| {
                Collision::Replace
            })[0]
                .result
                .is_err()
        );
    }
    assert_eq!(fs::read(file).unwrap(), b"new");
    assert!(!child.join("src").exists());
}

#[cfg(unix)]
#[test]
fn link_collisions_cannot_redirect_external_copy() {
    use std::os::unix::fs::symlink;
    let tree = Sandbox::new();
    tree.dir("src");
    let dst = tree.dir("dst");
    let source = tree.file("src/a", "new");
    let outside = tree.file("outside", "safe");
    symlink(&outside, dst.join("a")).unwrap();
    let report = import(&[source], &dst, &[], |_, _| Collision::Replace);
    assert!(report[0].result.is_err());
    assert_eq!(fs::read(outside).unwrap(), b"safe");
}

#[cfg(unix)]
#[test]
fn failed_child_marks_directory_incomplete_without_losing_independent_entries() {
    let tree = Sandbox::new();
    let folder = tree.dir("src/docs");
    let target = tree.dir("target");
    tree.file("src/docs/kept", "A");
    std::os::unix::fs::symlink(&folder, folder.join("loop")).unwrap();
    let report = import(&[folder.clone()], &target, &[], |_, _| Collision::Cancel);
    assert!(
        report
            .iter()
            .any(|entry| { entry.source == folder && entry.result == Err(Failure::Incomplete) })
    );
    assert_eq!(fs::read(target.join("docs/kept")).unwrap(), b"A");
    assert!(!target.join("docs/loop").exists());
}

#[test]
fn a_destination_cannot_replace_another_selected_source() {
    let tree = Sandbox::new();
    tree.dir("src");
    let dst = tree.dir("dst");
    let a = tree.file("src/a", "A");
    let b = tree.file("dst/a", "B");
    let report = import(&[a.clone(), b.clone()], &dst, &[], |_, _| {
        Collision::Replace
    });
    assert!(report.iter().all(|entry| entry.result.is_err()));
    assert_eq!(fs::read(a).unwrap(), b"A");
    assert_eq!(fs::read(b).unwrap(), b"B");
}

#[test]
fn importing_into_another_selected_folder_does_not_mutate_the_source_tree() {
    let tree = Sandbox::new();
    let selected = tree.dir("original");
    let dst = tree.dir("original/nested");
    let note = tree.file("note", "notes");
    let results = import(&[selected, note], &dst, &[], |_, _| Collision::Replace);
    assert!(results.iter().all(|entry| entry.result.is_err()));
    assert_eq!(fs::read_dir(dst).unwrap().count(), 0);
}

#[test]
fn cut_rejects_an_external_replacement() {
    let tree = Sandbox::new();
    let source = tree.file("note", "one");
    let dest = tree.dir("other");
    let mut clipboard = Clipboard::new(Transfer::Cut, std::slice::from_ref(&source)).unwrap();
    fs::rename(&source, tree.0.join("old")).unwrap();
    tree.file("note", "two");
    assert!(clipboard.paste(&dest)[0].result.is_err());
    assert_eq!(fs::read(source).unwrap(), b"two");
    assert!(!dest.join("note").exists());
}

#[test]
fn a_new_dirty_document_during_confirmation_blocks_permanent_delete() {
    let tree = Sandbox::new();
    let path = tree.file("a", "A");
    let mut store = Workspace::default();
    let pane = store.open(&path).unwrap();
    let report = delete(
        std::slice::from_ref(&path),
        &[(&store, &pane)],
        Delete::Permanent,
        |_| {
            pane.edit("new");
            Confirmation::Confirm
        },
    )
    .unwrap();
    assert!(report[0].result.is_err());
    assert_eq!(fs::read(path).unwrap(), b"A");
    assert_eq!(&*pane.text(), "new");
}

#[test]
fn failed_cut_can_retry_a_missing_destination_without_replaying_successes() {
    let tree = Sandbox::new();
    let source = tree.file("a", "A");
    let mut clipboard = Clipboard::new(Transfer::Cut, std::slice::from_ref(&source)).unwrap();
    let target = tree.0.join("missing");
    assert!(clipboard.paste(&target)[0].result.is_err());
    assert_eq!(fs::read(&source).unwrap(), b"A");
    fs::create_dir(&target).unwrap();
    assert!(matches!(
        clipboard.paste(&target)[0].result,
        Ok(Change::Moved(_))
    ));
    assert_eq!(fs::read(target.join("a")).unwrap(), b"A");
    assert!(clipboard.paste(&target).is_empty());
}
