#![cfg(any(target_os = "macos", target_os = "linux", windows))]

#[cfg(unix)]
use std::fs::Permissions;
use std::fs::{self, DirBuilder};
use std::io::{self, ErrorKind};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use notify::{Event, RecursiveMode, Watcher};
use securevault::local::{
    Check, Close, Disk, Encoding, Error, Newline, Request, Stage, Target, Workspace, read_stable,
};

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap();
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!("securevault-io-{}-{id}", std::process::id()));
        #[cfg(unix)]
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        #[cfg(windows)]
        DirBuilder::new().create(&path).unwrap();
        Self(path)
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

fn observe(path: &Path, action: impl FnOnce()) -> Event {
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(tx).unwrap();
    watcher
        .watch(path.parent().unwrap(), RecursiveMode::NonRecursive)
        .unwrap();
    action();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let event = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
            .unwrap();
        if event.paths.iter().any(|changed| changed == path) {
            return event;
        }
    }
}

#[test]
fn completing_n_and_replaying_its_watcher_event_keep_n_plus_one_in_both_panes_and_draft() {
    let dir = Sandbox::new();
    let path = dir.file("notes.txt", "base");
    let mut ws = Workspace::default();
    let left = ws.open(&path).unwrap();
    let draft = left.draft_path(&dir.0);
    let right = ws.open(&path).unwrap();
    left.edit("N");
    let event = observe(&path, || {
        thread::scope(|scope| {
            let (ready, started) = mpsc::channel();
            let (resume, wait) = mpsc::channel();
            let writer = &mut ws;
            let pane = &left;
            let job = scope.spawn(move || {
                writer.save_with(pane, Request::Save, |stage| {
                    if stage == Stage::BeforeReplace {
                        ready.send(()).unwrap();
                        wait.recv_timeout(Duration::from_secs(5)).unwrap();
                    }
                    Ok(())
                })
            });
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"base");
            right.edit("N+1");
            right.snapshot(&dir.0).unwrap();
            resume.send(()).unwrap();
            job.join().unwrap().unwrap();
        });
    });
    ws.on_event(&left, &event).unwrap();
    ws.on_event(&right, &event).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"N");
    assert_eq!(draft_text(&draft), "N+1");
    for pane in [&left, &right] {
        assert_eq!(&*pane.text(), "N+1");
        assert!(pane.dirty());
        assert_eq!(pane.disk(), Disk::Current);
    }
    ws.save(&right, Request::Auto).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"N+1");
    assert!(!left.dirty());
    assert!(!draft.exists());
}

#[test]
fn cancelled_or_failed_save_as_never_rebinds_a_named_or_untitled_document() {
    let dir = Sandbox::new();
    let source = dir.file("notes.txt", "base");
    let dest = dir.file("notes.md", "other");
    let mut ws = Workspace::default();
    let named = ws.open(&source).unwrap();
    let other_view = ws.open(&source).unwrap();
    let untitled = ws.new_text();
    assert_eq!(ws.save(&untitled, Request::Save), Err(Error::ChooseTarget));
    for (pane, old_path) in [(&named, Some(source.clone())), (&untitled, None)] {
        pane.edit("edited");
        assert_eq!(
            ws.save(pane, Request::As(&dest)),
            Err(Error::ConfirmOverwrite)
        );
        assert_eq!(ws.save(pane, Request::Cancel), Err(Error::Cancelled));
        let denied = dir.0.join("missing").join("notes.md");
        assert_eq!(
            ws.save(pane, Request::As(&denied)),
            Err(Error::Io(ErrorKind::NotFound))
        );
        assert_eq!(pane.path(), old_path);
        assert_eq!(&*pane.text(), "edited");
        assert!(pane.dirty());
        assert_eq!(fs::read(&dest).unwrap(), b"other");
    }
    ws.save(&named, Request::Confirmed(Target::read(&dest).unwrap()))
        .unwrap();
    assert_eq!(other_view.path().as_deref(), Some(dest.as_path()));
    assert!(!other_view.dirty());
    assert_eq!(fs::read(&source).unwrap(), b"base");
    assert_eq!(fs::read(&dest).unwrap(), b"edited");
}

#[cfg(windows)]
fn junction(root: &Path, target: &str) {
    let status = std::process::Command::new("cmd.exe")
        .current_dir(root)
        .args(["/d", "/c", "mklink", "/J", "alias", target])
        .status()
        .unwrap();
    assert!(status.success());
}

#[cfg(windows)]
#[test]
fn junction_preserves_owner_and_retarget_cannot_redirect_a_save() {
    let dir = Sandbox::new();
    for name in ["a", "b"] {
        fs::create_dir(dir.0.join(name)).unwrap();
        dir.file(&format!("{name}/notes"), "base");
    }
    junction(&dir.0, "a");
    let alias = dir.0.join("alias");
    let path = alias.join("notes");
    let mut ws = Workspace::default();
    let pane = ws.open(&path).unwrap();
    let other = ws.new_text();
    other.edit("other");
    let target = Target::read(&dir.0.join("a/notes")).unwrap();
    assert_eq!(
        ws.save(&other, Request::Confirmed(target)),
        Err(Error::Occupied)
    );
    pane.edit("new");
    let result = ws.save_with(&pane, Request::Save, |stage| {
        if stage == Stage::BeforeReplace {
            fs::remove_dir(&alias)?;
            junction(&dir.0, "b");
        }
        Ok(())
    });
    assert_eq!(result, Err(Error::Blocked(Disk::Conflict)));
    assert!(pane.dirty());
    assert_eq!(fs::read(dir.0.join("a/notes")).unwrap(), b"base");
    assert_eq!(fs::read(&path).unwrap(), b"base");
    fs::remove_dir(alias).unwrap();
}

#[cfg(windows)]
#[test]
fn locked_or_readonly_target_keeps_original_then_retry_preserves_ntfs_stream() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = Sandbox::new();
    let path = dir.file("notes.txt", "base");
    let stream = dir.file("notes.txt:label", "metadata");
    let mut ws = Workspace::default();
    let pane = ws.open(&path).unwrap();
    pane.edit("new");
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(&path)
        .unwrap();
    assert!(matches!(ws.save(&pane, Request::Save), Err(Error::Io(_))));
    assert_eq!(fs::read(&path).unwrap(), b"base");
    assert!(pane.dirty());
    drop(locked);
    let original = fs::metadata(&path).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly).unwrap();
    let result = ws.save(&pane, Request::Save);
    fs::set_permissions(&path, original).unwrap();
    assert_eq!(result, Err(Error::Io(ErrorKind::PermissionDenied)));
    assert_eq!(fs::read(&path).unwrap(), b"base");
    assert!(pane.dirty());
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    ws.save(&pane, Request::Save).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read(stream).unwrap(), b"metadata");
    assert!(!pane.dirty());
}

#[cfg(unix)]
#[test]
fn save_as_does_not_take_over_another_open_document_even_through_a_link() {
    let dir = Sandbox::new();
    let dest = dir.file("target", "base");
    let link = dir.0.join("alias");
    symlink("target", &link).unwrap();
    let mut ws = Workspace::default();
    let owner = ws.open(&dest).unwrap();
    owner.edit("mine");
    let incoming = ws.new_text();
    incoming.edit("theirs");
    let confirmed = Request::Confirmed(Target::read(&link).unwrap());
    assert_eq!(ws.save(&incoming, confirmed), Err(Error::Occupied));
    assert_eq!(fs::read(&dest).unwrap(), b"base");
    assert_eq!(&*owner.text(), "mine");
    assert!(owner.dirty() && incoming.dirty());
    assert!(incoming.path().is_none());
}

#[cfg(unix)]
#[test]
fn save_through_a_relative_symlink_preserves_the_link_and_target_mode() {
    let dir = Sandbox::new();
    let target = dir.file("target", "old");
    let link = dir.0.join("alias");
    symlink("target", &link).unwrap();
    fs::set_permissions(&target, Permissions::from_mode(0o640)).unwrap();
    let mut ws = Workspace::default();
    let pane = ws.open(&link).unwrap();
    pane.edit("updated");
    ws.save(&pane, Request::Save).unwrap();
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("target"));
    assert_eq!(pane.path().as_deref(), Some(link.as_path()));
    assert_eq!(fs::read(&target).unwrap(), b"updated");
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o640
    );
    fs::set_permissions(&target, Permissions::from_mode(0o444)).unwrap();
    pane.edit("denied");
    assert_eq!(
        ws.save(&pane, Request::Save),
        Err(Error::Io(ErrorKind::PermissionDenied))
    );
    assert_eq!(fs::read(&target).unwrap(), b"updated");
    assert!(pane.dirty());
}

#[test]
fn partial_writes_and_pre_replace_failures_leave_only_the_last_good_file() {
    let dir = Sandbox::new();
    let path = dir.file("preserve", "old");
    let mut ws = Workspace::default();
    let pane = ws.open(&path).unwrap();
    pane.edit("new contents");
    for (point, kind) in [
        (Stage::BeforeWrite, ErrorKind::PermissionDenied),
        (Stage::PartialWrite, ErrorKind::StorageFull),
        (Stage::BeforeReplace, ErrorKind::Other),
    ] {
        let result = ws.save_with(&pane, Request::Save, |stage| {
            if stage == point {
                Err(kind.into())
            } else {
                Ok(())
            }
        });
        assert_eq!(result, Err(Error::Io(kind)));
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
        assert_eq!(&*pane.text(), "new contents");
        assert!(pane.dirty());
    }
}

#[test]
fn post_replace_error_reports_the_readback_without_announcing_success() {
    for expected in [Check::Matches, Check::Different, Check::Unreadable] {
        let dir = Sandbox::new();
        let path = dir.file("notes", "old");
        let mut ws = Workspace::default();
        let pane = ws.open(&path).unwrap();
        pane.edit("new");
        let result = ws.save_with(&pane, Request::Save, |stage| {
            if stage == Stage::AfterReplace {
                assert_eq!(fs::read(&path)?, b"new");
                match expected {
                    Check::Matches => (),
                    Check::Different => fs::write(&path, "external")?,
                    Check::Unreadable => fs::remove_file(&path)?,
                }
                return Err(io::Error::other("sync"));
            }
            Ok(())
        });
        assert_eq!(result, Err(Error::AfterReplace(ErrorKind::Other, expected)));
        assert_eq!(&*pane.text(), "new");
        assert!(pane.dirty());
        assert_eq!(pane.disk(), Disk::Uncertain);
        assert_eq!(
            ws.save(&pane, Request::Auto),
            Err(Error::Blocked(Disk::Uncertain))
        );
    }
}

#[test]
fn changed_target_after_confirmation_or_during_write_is_not_overwritten() {
    let dir = Sandbox::new();
    let path = dir.file("notes", "old");
    let mut ws = Workspace::default();
    let pane = ws.open(&path).unwrap();
    pane.edit("mine");
    let result = ws.save_with(&pane, Request::Save, |stage| {
        if stage == Stage::BeforeReplace {
            fs::write(&path, "theirs")?;
        }
        Ok(())
    });
    assert_eq!(result, Err(Error::Blocked(Disk::Conflict)));
    let confirmed = Request::Confirmed(Target::read(&path).unwrap());
    fs::write(&path, "newest").unwrap();
    assert_eq!(
        ws.save(&pane, confirmed),
        Err(Error::Blocked(Disk::Conflict))
    );
    assert_eq!(fs::read(&path).unwrap(), b"newest");
    assert_eq!(&*pane.text(), "mine");
    assert!(pane.dirty());
    ws.save(&pane, Request::Confirmed(Target::read(&path).unwrap()))
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"mine");
    assert_eq!(pane.disk(), Disk::Current);
    assert!(!pane.dirty());
}

#[test]
fn watcher_reloads_clean_but_blocks_dirty_autosave_until_resolution_succeeds() {
    let dir = Sandbox::new();
    let path = dir.file("notes", "old");
    let mut ws = Workspace::default();
    let pane = ws.open(&path).unwrap();
    let event = observe(&path, || fs::write(&path, "external").unwrap());
    ws.on_event(&pane, &event).unwrap();
    assert_eq!(&*pane.text(), "external");
    assert!(!pane.dirty());
    pane.edit("mine");
    let event = observe(&path, || fs::write(&path, "external 2").unwrap());
    ws.on_event(&pane, &event).unwrap();
    assert_eq!(pane.disk(), Disk::Conflict);
    pane.edit("still editing");
    assert_eq!(ws.reload(&pane, false), Err(Error::Cancelled));
    assert_eq!(ws.save(&pane, Request::Cancel), Err(Error::Cancelled));
    assert_eq!(
        ws.save(&pane, Request::Auto),
        Err(Error::Blocked(Disk::Conflict))
    );
    assert_eq!(&*pane.text(), "still editing");
    assert_eq!(fs::read(&path).unwrap(), b"external 2");
    fs::write(&path, [0xff]).unwrap();
    assert_eq!(ws.reload(&pane, true), Err(Error::Decode));
    assert_eq!(pane.disk(), Disk::Conflict);
    assert_eq!(&*pane.text(), "still editing");
    fs::write(&path, "readable").unwrap();
    ws.reload(&pane, true).unwrap();
    assert_eq!(&*pane.text(), "readable");
    assert!(!pane.dirty());
    assert_eq!(pane.disk(), Disk::Current);
}

#[test]
fn watcher_deletion_never_recreates_clean_or_dirty_files_without_consent() {
    for dirty in [false, true] {
        let dir = Sandbox::new();
        let path = dir.file("notes", "original");
        let mut ws = Workspace::default();
        let pane = ws.open(&path).unwrap();
        if dirty {
            pane.edit("unsaved");
        }
        let event = observe(&path, || fs::remove_file(&path).unwrap());
        ws.on_event(&pane, &event).unwrap();
        assert_eq!(pane.disk(), Disk::Deleted);
        for request in [Request::Save, Request::Auto] {
            assert_eq!(ws.save(&pane, request), Err(Error::Blocked(Disk::Deleted)));
        }
        assert!(!path.exists());
        if dirty {
            let copy = dir.0.join("copy");
            ws.save(&pane, Request::As(&copy)).unwrap();
            assert_eq!(fs::read(copy).unwrap(), b"unsaved");
            assert!(!path.exists());
        } else {
            ws.save(&pane, Request::Confirmed(Target::read(&path).unwrap()))
                .unwrap();
            assert_eq!(fs::read(path).unwrap(), b"original");
        }
        assert_eq!(pane.disk(), Disk::Current);
    }
}

#[test]
fn binary_and_broken_unicode_are_rejected_without_lossy_rewrites() {
    let dir = Sandbox::new();
    for (bytes, error) in [
        (&b"GIF89a\x01\0\x01\0\x80\0\0"[..], Error::Binary),
        (&b"abc\xc3("[..], Error::Decode),
        (&b"\xff\xfe\x41"[..], Error::Decode),
        (&b"\xfe\xff\xd8\x00"[..], Error::Decode),
    ] {
        let path = dir.file("not-trusted.txt", bytes);
        assert_eq!(Workspace::default().open(&path).err(), Some(error));
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn unicode_and_legacy_round_trip_preserves_bom_newlines_and_trailing_spaces() {
    let dir = Sandbox::new();
    for (bytes, text, encoding) in [
        (
            "Việt 日本 e\u{301} \u{1f680}  \n".as_bytes(),
            "Việt 日本 e\u{301} \u{1f680}  \n",
            Encoding::Utf8,
        ),
        (&b"\xef\xbb\xbfA \r\n"[..], "A \r\n", Encoding::Utf8Bom),
        (&b"\xff\xfeA\0\r\0\n\0"[..], "A\r\n", Encoding::Utf16Le),
        (&b"\xfe\xff\0A\0\n"[..], "A\n", Encoding::Utf16Be),
        (&b"caf\xe9\r\n"[..], "café\r\n", Encoding::Latin1),
    ] {
        let path = dir.file("fixture.bin", bytes);
        let mut ws = Workspace::default();
        let pane = if encoding == Encoding::Latin1 {
            ws.open_with(&path, Some(Encoding::Latin1)).unwrap()
        } else {
            ws.open(&path).unwrap()
        };
        assert_eq!(pane.encoding(), encoding);
        assert_eq!(&*pane.text(), text);
        pane.edit("different");
        pane.edit(text);
        ws.save(&pane, Request::Save).unwrap();
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn unrepresentable_edit_can_be_copied_to_new_utf8_without_reloading_or_overwriting_source() {
    let dir = Sandbox::new();
    let path = dir.file("legacy", b"caf\xe9");
    let mut ws = Workspace::default();
    let original = ws.open_with(&path, Some(Encoding::Latin1)).unwrap();
    original.edit("café 日本");
    assert_eq!(ws.save(&original, Request::Save), Err(Error::Encode));
    assert_eq!(ws.reopen(&original, Encoding::Utf8), Err(Error::Dirty));
    let copy = ws.new_text();
    copy.edit(&original.text());
    let dest = dir.0.join("copy.txt");
    ws.save(&copy, Request::As(&dest)).unwrap();
    assert_eq!(fs::read(&dest).unwrap(), "café 日本".as_bytes());
    assert_eq!(fs::read(&path).unwrap(), b"caf\xe9");
    assert!(original.dirty());
    assert_eq!(&*original.text(), "café 日本");
}

#[test]
fn long_line_and_multiline_above_ten_mib_retain_the_tail_after_edit() {
    let dir = Sandbox::new();
    for chunk in ["abcdefgh", "abcdefg\n"] {
        let mut text = chunk.repeat(11 * 1024 * 1024 / chunk.len());
        let path = dir.file("large", &text);
        let mut ws = Workspace::default();
        let start = Instant::now();
        let pane = ws.open(&path).unwrap();
        let loaded = Instant::now();
        assert!(pane.text().as_ref() == text);
        text.push_str("cuối");
        pane.edit(&text);
        let edited = Instant::now();
        ws.save(&pane, Request::Save).unwrap();
        let saved = Instant::now();
        assert!(fs::read(&path).unwrap() == text.as_bytes());
        eprintln!(
            "bytes={} multiline={} load={:?} compare_edit={:?} save={:?}",
            text.len(),
            chunk.ends_with('\n'),
            loaded - start,
            edited - loaded,
            saved - edited
        );
    }
}

#[test]
fn conflict_survives_failed_overwrite_and_save_as_then_resolves_to_a_new_path() {
    let dir = Sandbox::new();
    let path = dir.file("source", "original");
    let copy = dir.0.join("copy");
    let mut ws = Workspace::default();
    let pane = ws.open(&path).unwrap();
    pane.edit("mine");
    fs::write(&path, "external").unwrap();
    assert_eq!(
        ws.save(&pane, Request::Save),
        Err(Error::Blocked(Disk::Conflict))
    );
    for request in [
        Request::Confirmed(Target::read(&path).unwrap()),
        Request::As(&copy),
    ] {
        let result = ws.save_with(&pane, request, |stage| {
            if stage == Stage::BeforeReplace {
                return Err(ErrorKind::PermissionDenied.into());
            }
            Ok(())
        });
        assert_eq!(result, Err(Error::Io(ErrorKind::PermissionDenied)));
        assert_eq!(pane.disk(), Disk::Conflict);
        assert_eq!(pane.path().as_deref(), Some(path.as_path()));
        assert_eq!(fs::read(&path).unwrap(), b"external");
        assert!(!copy.exists());
    }
    ws.save(&pane, Request::As(&copy)).unwrap();
    assert_eq!(pane.path().as_deref(), Some(copy.as_path()));
    assert_eq!(pane.disk(), Disk::Current);
    assert!(!pane.dirty());
    assert_eq!(fs::read(&copy).unwrap(), b"mine");
    assert_eq!(fs::read(&path).unwrap(), b"external");
}

#[cfg(unix)]
#[test]
fn absent_save_as_target_is_bound_to_the_selected_directory() {
    for link in [false, true] {
        let dir = Sandbox::new();
        let source = dir.file("source", "original");
        let selected = dir.0.join("selected");
        let other = dir.0.join("other");
        fs::create_dir(&selected).unwrap();
        let path = selected.join("copy");
        let mut ws = Workspace::default();
        let pane = ws.open(&source).unwrap();
        pane.edit("private");
        let target = Target::read(&path).unwrap();
        fs::rename(&selected, dir.0.join("previous")).unwrap();
        if link {
            fs::create_dir(&other).unwrap();
            symlink(&other, &selected).unwrap();
        } else {
            fs::create_dir(&selected).unwrap();
        }
        assert!(ws.save(&pane, Request::Confirmed(target)).is_err());
        assert_eq!(fs::read_dir(&selected).unwrap().count(), 0);
        assert_eq!(fs::read(&source).unwrap(), b"original");
        assert_eq!(pane.path().as_deref(), Some(source.as_path()));
        assert!(pane.dirty());
    }
}

#[cfg(unix)]
#[test]
fn symlink_retargeted_to_identical_content_before_replace_does_not_redirect_a_save() {
    let dir = Sandbox::new();
    let a = dir.file("a", "base");
    let b = dir.file("b", "base");
    let alias = dir.0.join("alias");
    symlink("a", &alias).unwrap();
    let mut ws = Workspace::default();
    let pane = ws.open(&alias).unwrap();
    pane.edit("new");
    let result = ws.save_with(&pane, Request::Save, |stage| {
        if stage == Stage::BeforeReplace {
            fs::remove_file(&alias)?;
            symlink("b", &alias)?;
        }
        Ok(())
    });
    assert_eq!(result, Err(Error::Blocked(Disk::Conflict)));
    assert_eq!(fs::read_link(&alias).unwrap(), Path::new("b"));
    assert_eq!(fs::read(a).unwrap(), b"base");
    assert_eq!(fs::read(b).unwrap(), b"base");
    assert!(pane.dirty());
}

fn draft_text(path: &Path) -> String {
    let bytes = fs::read(path).unwrap();
    let (header, data) = bytes.split_at(bytes.iter().position(|b| *b == b'\n').unwrap());
    let info: serde_json::Value = serde_json::from_slice(header).unwrap();
    assert_eq!(info["version"], 1);
    String::from_utf8(data[1 + info["baseline_len"].as_u64().unwrap() as usize..].to_vec()).unwrap()
}

#[test]
fn deadlines_follow_edits_not_focus_and_survive_cancel() {
    let dir = Sandbox::new();
    let prefs = dir.0.join("preferences");
    let mut ws = Workspace::default();
    let a = ws.open(&dir.file("a", "old")).unwrap();
    let b = ws.open(&dir.file("b", "old")).unwrap();
    let c = ws.new_text();
    for doc in [&a, &b, &c] {
        doc.edit_at("first", 0);
    }
    for second in 1..=10 {
        c.edit_at(&second.to_string(), second);
        ws.tick(second, &dir.0).unwrap();
        if second >= 5 {
            assert_eq!(
                draft_text(&c.draft_path(&dir.0)),
                (second / 5 * 5).to_string()
            );
        }
    }
    ws.tick(60, &dir.0).unwrap();
    assert_eq!(fs::read(a.path().unwrap()).unwrap(), b"old");
    ws.set_autosave(&prefs, true).unwrap();
    for (pane, expected) in [(&a, "first"), (&b, "first"), (&c, "10")] {
        assert_eq!(&*pane.text(), expected);
        assert!(pane.dirty());
    }
    assert_eq!(fs::read(a.path().unwrap()).unwrap(), b"old");
    assert_eq!(fs::read(b.path().unwrap()).unwrap(), b"old");
    assert!(Workspace::with_preferences(&prefs).unwrap().autosave());
    a.edit_at("last", 60);
    b.edit_at("last", 60);
    a.edit_at("again", 119);
    assert_eq!(
        ws.close(&[&a], Close::Cancel, |_| Request::Save),
        Err(Error::Cancelled)
    );
    ws.tick(120, &dir.0).unwrap();
    assert!(a.dirty() && !b.dirty() && c.dirty());
    ws.tick(178, &dir.0).unwrap();
    assert!(a.dirty());
    ws.tick(179, &dir.0).unwrap();
    assert_eq!(fs::read(a.path().unwrap()).unwrap(), b"again");
    assert!(!a.dirty() && c.path().is_none());
}

#[test]
fn batch_stops_at_first_error_or_cancel_and_keeps_prior_saves() {
    let dir = Sandbox::new();
    let mut ws = Workspace::default();
    let a = ws.new_text();
    let b = ws.new_text();
    let c = ws.new_text();
    for doc in [&a, &b, &c] {
        doc.edit("new");
    }
    let out = dir.0.join("first");
    let missing = dir.0.join("missing/file");
    let mut calls = 0;
    let batch = ws.save_all(&[&a, &a, &b, &c], |_| {
        calls += 1;
        match calls {
            1 => Request::As(&missing),
            2 => Request::As(&out),
            _ => Request::Cancel,
        }
    });
    assert_eq!(batch, vec![(0, Error::Io(ErrorKind::NotFound))]);
    assert_eq!(calls, 1);
    assert!(a.dirty() && b.dirty() && c.dirty());
    assert!(!out.exists());
    let mut requests = [Request::As(&out), Request::Cancel].into_iter();
    assert_eq!(
        ws.save_all(&[&a, &a, &b, &c], |_| requests.next().unwrap()),
        vec![(2, Error::Cancelled)]
    );
    assert!(!a.dirty() && b.dirty() && c.dirty());
    assert_eq!(fs::read(&out).unwrap(), b"new");
    assert!(
        ws.close(&[&b, &c], Close::Save, |_| Request::As(&missing))
            .is_err()
    );
    ws.tick(5, &dir.0).unwrap();
    let draft = c.draft_path(&dir.0);
    assert!(draft.exists());
    ws.close(&[&c], Close::Discard, |_| unreachable!()).unwrap();
    assert_eq!(c.snapshot(&draft), Err(Error::Cancelled));
    assert!(!draft.exists());
}

#[test]
fn failed_discard_all_keeps_every_store_writable_and_rearms_removed_drafts() {
    let dir = Sandbox::new();
    let mut first = Workspace::default();
    let mut second = Workspace::default();
    let source = dir.file("A.txt", "saved");
    let a = first.open(&source).unwrap();
    let b = second.new_text();
    a.edit_at("A", 0);
    b.edit_at("B", 0);
    first.tick(5, &dir.0).unwrap();
    second.tick(5, &dir.0).unwrap();
    let draft_a = a.draft_path(&dir.0);
    let draft_b = b.draft_path(&dir.0);
    let backup = dir.0.join("B.previous");
    fs::rename(&draft_b, &backup).unwrap();
    fs::create_dir(&draft_b).unwrap();

    let mut batch = [(first, a.clone()), (second, b.clone())];
    assert_eq!(
        Workspace::discard_all(&mut batch),
        Err((1, Error::Io(ErrorKind::InvalidInput)))
    );
    let [(mut first, _), (mut second, _)] = batch;
    assert!(a.dirty() && b.dirty());
    assert_eq!(fs::read(&source).unwrap(), b"saved");
    assert_eq!(draft_text(&backup), "B");
    fs::remove_dir(&draft_b).unwrap();
    fs::rename(&backup, &draft_b).unwrap();
    first.tick(6, &dir.0).unwrap();
    second.tick(6, &dir.0).unwrap();
    assert_eq!(draft_text(&draft_a), "A");
    assert_eq!(draft_text(&draft_b), "B");

    a.edit("A+");
    b.edit("B+");
    first.save(&a, Request::Save).unwrap();
    let output = dir.0.join("B.txt");
    second.save(&b, Request::As(&output)).unwrap();
    assert_eq!(fs::read(source).unwrap(), b"A+");
    assert_eq!(fs::read(output).unwrap(), b"B+");
    assert!(!draft_a.exists() && !draft_b.exists());
}

#[test]
fn discard_all_drains_a_snapshot_in_flight_and_rejects_late_writers() {
    let dir = Sandbox::new();
    let mut first = Workspace::default();
    let mut second = Workspace::default();
    let source = dir.file("A.txt", "saved");
    let a = first.open(&source).unwrap();
    let b = second.new_text();
    a.edit_at("discard A", 0);
    b.edit_at("discard B", 0);
    first.tick(5, &dir.0).unwrap();
    let mut batch = [(first, a.clone()), (second, b.clone())];
    thread::scope(|scope| {
        let (ready, started) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let pane = &b;
        let root = &dir.0;
        let writer = scope.spawn(move || {
            pane.snapshot_with(root, |stage| {
                if stage == Stage::BeforeReplace {
                    ready.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                Ok(())
            })
        });
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let close = scope.spawn(|| Workspace::discard_all(&mut batch));
        resume.send(()).unwrap();
        writer.join().unwrap().unwrap();
        close.join().unwrap().unwrap();
    });
    for (store, pane) in &mut batch {
        assert_eq!(store.save(pane, Request::Save), Err(Error::Cancelled));
        assert_eq!(pane.snapshot(&dir.0), Err(Error::Cancelled));
        pane.tick_draft(60, &dir.0).unwrap();
        assert!(!pane.draft_path(&dir.0).exists());
    }
    assert_eq!(fs::read(source).unwrap(), b"saved");
}

#[test]
fn copied_folder_reopens_after_close_without_the_session_or_original_files() {
    let copy = Sandbox::new();
    {
        let original = Sandbox::new();
        let drafts = Sandbox::new();
        let mut ws = Workspace::default();
        let a = ws.open(&original.file("日本語.txt", "old\r\n")).unwrap();
        let b = ws.new_text();
        a.edit_at("mới\r\n", 0);
        b.edit_at("日本語", 0);
        ws.tick(5, &drafts.0).unwrap();
        let destination = original.0.join("B.txt");
        ws.close(&[&a, &b], Close::Save, |_| Request::As(&destination))
            .unwrap();
        assert!(fs::read_dir(&drafts.0).unwrap().next().is_none());
        for entry in fs::read_dir(&original.0).unwrap() {
            let file = entry.unwrap();
            fs::copy(file.path(), copy.0.join(file.file_name())).unwrap();
        }
    }
    let mut reopened = Workspace::default();
    let a = reopened.open(&copy.0.join("日本語.txt")).unwrap();
    let b = reopened.open(&copy.0.join("B.txt")).unwrap();
    assert_eq!(&*a.text(), "mới\r\n");
    assert_eq!(&*b.text(), "日本語");
    assert!(!a.dirty() && !b.dirty());
}

#[test]
fn newline_encoding_and_undo_follow_last_commit() {
    let dir = Sandbox::new();
    let mut ws = Workspace::default();
    let path = dir.file("n", b"A\0B\0C\0\n\0");
    let doc = ws.open(&path).unwrap();
    doc.edit("new");
    doc.edit("ABC\n");
    assert!(!doc.dirty());
    doc.set_newline(Newline::CrLf, 0);
    assert!(doc.dirty());
    ws.save(&doc, Request::Save).unwrap();
    assert_eq!(fs::read(path).unwrap(), b"A\0B\0C\0\r\0\n\0");
    let untitled = ws.new_text();
    untitled.edit("first\nsecond\n");
    let new_path = dir.0.join("new.txt");
    ws.save(&untitled, Request::As(&new_path)).unwrap();
    let expected: &[u8] = if cfg!(windows) {
        b"first\r\nsecond\r\n"
    } else {
        b"first\nsecond\n"
    };
    assert_eq!(fs::read(new_path).unwrap(), expected);
}

#[test]
fn replacement_separates_old_hard_link_from_new_disk_identity() {
    let dir = Sandbox::new();
    let mut ws = Workspace::default();
    let path = dir.file("original", "before");
    let alias = dir.0.join("alias");
    fs::hard_link(&path, &alias).unwrap();
    let doc = ws.open(&path).unwrap();
    doc.edit("after");
    assert_eq!(&*ws.open(&alias).unwrap().text(), "after");
    ws.save(&doc, Request::Save).unwrap();
    assert_eq!(&*ws.open(&alias).unwrap().text(), "before");
    assert_eq!(&*doc.text(), "after");
}

#[test]
fn manual_save_wins_due_timer_and_keeps_later_edit_after_replace() {
    let dir = Sandbox::new();
    let mut ws = Workspace::default();
    ws.set_autosave(&dir.0.join("pref"), true).unwrap();
    let path = dir.file("named", "base");
    let doc = ws.open(&path).unwrap();
    doc.edit_at("N", 0);
    ws.save_with(&doc, Request::Save, |stage| {
        if stage == Stage::AfterReplace {
            assert!(doc.saving());
            assert_eq!(fs::read(&path)?, b"N");
            doc.edit_at("N+1", 60);
        }
        Ok(())
    })
    .unwrap();
    ws.tick(60, &dir.0).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"N");
    assert_eq!(draft_text(&doc.draft_path(&dir.0)), "N+1");
    ws.tick(120, &dir.0).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"N+1");
    assert!(!doc.dirty());
    assert!(!doc.draft_path(&dir.0).exists());
    ws.close(&[&doc], Close::Save, |_| unreachable!()).unwrap();
    assert_eq!(&*ws.open(&path).unwrap().text(), "N+1");
}

#[test]
fn independent_autosaves_and_failed_write_wait_for_new_edit() {
    let dir = Sandbox::new();
    let mut ws = Workspace::default();
    let prefs = dir.0.join("pref");
    ws.set_autosave(&prefs, true).unwrap();
    let a = ws.open(&dir.file("a", "old")).unwrap();
    let a_other_view = ws.open(&a.path().unwrap()).unwrap();
    let b = ws.open(&dir.file("b", "old")).unwrap();
    let legacy = ws
        .open_with(&dir.file("c", "old"), Some(Encoding::Latin1))
        .unwrap();
    a.edit_at("first", 0);
    b.edit_at("second", 0);
    legacy.edit_at("日本", 0);
    a_other_view.edit_at("third", 59);
    let errors = ws.tick(60, &dir.0).unwrap_err();
    assert_eq!(
        errors.into_iter().map(|(_, e)| e).collect::<Vec<_>>(),
        [Error::Encode]
    );
    assert_eq!(fs::read(a.path().unwrap()).unwrap(), b"old");
    assert_eq!(&*a.text(), "third");
    assert!(a.dirty() && a_other_view.dirty());
    assert_eq!(fs::read(b.path().unwrap()).unwrap(), b"second");
    ws.tick(118, &dir.0).unwrap();
    assert!(a.dirty());
    ws.tick(119, &dir.0).unwrap();
    assert_eq!(fs::read(a.path().unwrap()).unwrap(), b"third");
    assert!(!a.dirty() && !a_other_view.dirty());
    assert!(legacy.dirty());
    assert_eq!(draft_text(&legacy.draft_path(&dir.0)), "日本");
    ws.set_autosave(&prefs, false).unwrap();
    assert!(!Workspace::with_preferences(&prefs).unwrap().autosave());
    assert_eq!(&*legacy.text(), "日本");
    assert!(legacy.dirty());
    assert_eq!(fs::read(legacy.path().unwrap()).unwrap(), b"old");
}

#[test]
fn save_as_never_publishes_over_a_managed_snapshot() {
    let dir = Sandbox::new();
    let mut ws = Workspace::default();
    let doc = ws.new_text();
    doc.edit("draft text");
    doc.snapshot(&dir.0).unwrap();
    let path = doc.draft_path(&dir.0);
    let other = ws.new_text();
    other.edit("other");
    for pane in [&doc, &other] {
        let request = Request::Confirmed(Target::read(&path).unwrap());
        assert_eq!(ws.save(pane, request), Err(Error::Occupied));
        assert!(pane.dirty() && pane.path().is_none());
        assert_eq!(draft_text(&path), "draft text");
    }
}

#[test]
fn replaced_draft_is_neither_overwritten_nor_deleted() {
    let dir = Sandbox::new();
    let mut ws = Workspace::default();
    let doc = ws.new_text();
    doc.edit("draft text");
    doc.snapshot(&dir.0).unwrap();
    let path = doc.draft_path(&dir.0);
    fs::rename(&path, dir.0.join("moved")).unwrap();
    fs::write(&path, "unrelated").unwrap();
    doc.edit("new text");
    assert_eq!(doc.snapshot(&dir.0), Err(Error::Occupied));
    ws.close(&[&doc], Close::Discard, |_| unreachable!())
        .unwrap();
    assert_eq!(fs::read(path).unwrap(), b"unrelated");
}

#[test]
fn background_open_preserves_identity_and_detach_refuses_unsaved_changes() {
    let dir = Sandbox::new();
    let path = dir.file("source", b"caf\xe9");
    let (bytes, id) = read_stable(&path, io::Read::read_to_end).unwrap();
    let target = Target::from_read(&path, bytes, id).unwrap();
    assert_eq!(target.id(), id);
    assert_eq!(target.path(), path);
    let mut ws = Workspace::default();
    let pane = ws.attach_target(target, Some(Encoding::Latin1)).unwrap();
    let other = ws.open(&path).unwrap();
    assert_eq!(pane.id(), id);
    let before = pane.revision();
    pane.edit("mine");
    assert!(other.revision() > before);
    assert_eq!(ws.detach(&pane), Err(Error::Dirty));
    assert_eq!(&*ws.open(&path).unwrap().text(), "mine");
    other.edit("café");
    ws.detach(&pane).unwrap();
    fs::write(&path, "different").unwrap();
    let fresh = ws.open(&path).unwrap();
    assert_eq!(&*fresh.text(), "different");
    assert_eq!(ws.save(&other, Request::Save), Err(Error::Cancelled));
    assert_eq!(other.snapshot(&dir.0), Err(Error::Cancelled));
}

#[cfg(unix)]
#[test]
fn background_open_rejects_replaced_identity_even_at_same_length() {
    let dir = Sandbox::new();
    let path = dir.file("source", "abc");
    let (bytes, id) = read_stable(&path, io::Read::read_to_end).unwrap();
    fs::rename(dir.file("other", "xyz"), &path).unwrap();
    assert_eq!(
        Target::from_read(&path, bytes, id).err(),
        Some(Error::Io(ErrorKind::WouldBlock))
    );
}

#[cfg(unix)]
#[test]
fn retry_neither_writes_nor_confirms_a_file_in_a_swapped_directory() {
    for replacement in ["base", "edited"] {
        let dir = Sandbox::new();
        let folder = dir.0.join("selected");
        fs::create_dir(&folder).unwrap();
        let path = folder.join("note");
        fs::write(&path, "base").unwrap();
        let mut ws = Workspace::default();
        let pane = ws.open(&path).unwrap();
        pane.edit("edited");
        let result = ws.save_with(&pane, Request::Save, |stage| {
            if stage == Stage::AfterReplace {
                return Err(io::Error::other("sync"));
            }
            Ok(())
        });
        assert!(matches!(result, Err(Error::AfterReplace(..))));
        fs::rename(&folder, dir.0.join("original")).unwrap();
        fs::create_dir(&folder).unwrap();
        fs::write(&path, replacement).unwrap();

        assert_eq!(ws.retry(&pane), Err(Error::Blocked(Disk::Conflict)));
        assert_eq!(fs::read_to_string(&path).unwrap(), replacement);
        assert_eq!(pane.disk(), Disk::Conflict);
        assert!(pane.dirty());
        assert_eq!(&*pane.text(), "edited");
    }
}

#[test]
fn retry_verifies_the_saved_revision_without_replacing_or_losing_newer_text() {
    let dir = Sandbox::new();
    let path = dir.file("source", b"\xff\xfeA\0\r\0\n\0");
    let mut ws = Workspace::default();
    let pane = ws.open(&path).unwrap();
    pane.edit("N\n");
    let result = ws.save_with(&pane, Request::Save, |stage| {
        if stage == Stage::AfterReplace {
            pane.edit("N+1\n");
            return Err(io::Error::other("sync"));
        }
        Ok(())
    });
    assert_eq!(
        result,
        Err(Error::AfterReplace(ErrorKind::Other, Check::Matches))
    );
    assert_eq!(pane.uncertain_path(), Some(path.clone()));
    let event = Event::new(notify::EventKind::Any).add_path(path.clone());
    ws.on_event(&pane, &event).unwrap();
    assert_eq!(pane.disk(), Disk::Uncertain);
    assert_eq!(
        ws.save(&pane, Request::Save),
        Err(Error::Blocked(Disk::Uncertain))
    );
    let original = fs::File::open(&path).unwrap();
    ws.retry(&pane).unwrap();
    assert_eq!(pane.uncertain_path(), None);
    assert_eq!(&*pane.saved_text(), "N\n");
    assert_eq!(&*pane.text(), "N+1\n");
    assert!(pane.dirty());
    assert_eq!(fs::read(&path).unwrap(), b"\xff\xfeN\0\r\0\n\0");
    #[cfg(unix)]
    assert_eq!(
        pane.id(),
        securevault::editor::FileId::from_metadata(&original.metadata().unwrap())
    );
    drop(original);
    ws.tick(5, &dir.0).unwrap();
    assert_eq!(draft_text(&pane.draft_path(&dir.0)), "N+1\n");
    pane.edit("N\n");
    assert!(!pane.dirty());
}

#[test]
fn retry_replays_only_n_if_old_bytes_remain_and_rebinds_save_as_only_on_success() {
    let dir = Sandbox::new();
    let source = dir.file("source", "original");
    let dest = dir.file("dest", "before");
    let mut ws = Workspace::default();
    let pane = ws.open(&source).unwrap();
    pane.edit("N");
    let request = Request::Confirmed(Target::read(&dest).unwrap());
    let error = ws.save_with(&pane, request, |stage| {
        if stage == Stage::AfterReplace {
            fs::write(&dest, "before")?;
            pane.edit("N+1");
        }
        Ok(())
    });
    assert!(matches!(
        error,
        Err(Error::AfterReplace(_, Check::Different))
    ));
    assert_eq!(pane.path(), Some(source.clone()));
    assert_eq!(pane.uncertain_path(), Some(dest.clone()));
    ws.retry(&pane).unwrap();
    assert_eq!(pane.path(), Some(dest.clone()));
    assert_eq!(fs::read(source).unwrap(), b"original");
    assert_eq!(fs::read(dest).unwrap(), b"N");
    assert_eq!(&*pane.text(), "N+1");
    assert!(pane.dirty());
}

#[test]
fn retry_does_not_accept_same_length_external_bytes_or_recreate_deleted_sources() {
    for disk in [Disk::Conflict, Disk::Deleted] {
        let dir = Sandbox::new();
        let path = dir.file("source", "old");
        let mut ws = Workspace::default();
        let pane = ws.open(&path).unwrap();
        pane.edit("new");
        let result = ws.save_with(&pane, Request::Save, |stage| {
            if stage == Stage::AfterReplace {
                return Err(io::Error::other("sync"));
            }
            Ok(())
        });
        assert!(matches!(
            result,
            Err(Error::AfterReplace(_, Check::Matches))
        ));
        if disk == Disk::Deleted {
            fs::remove_file(&path).unwrap();
        } else {
            fs::write(&path, "ext").unwrap();
        }
        assert_eq!(ws.retry(&pane), Err(Error::Blocked(disk)));
        assert_eq!(pane.disk(), disk);
        assert_eq!(&*pane.text(), "new");
        assert!(pane.dirty());
        if disk == Disk::Deleted {
            assert!(!path.exists());
        } else {
            assert_eq!(fs::read(path).unwrap(), b"ext");
        }
    }
}

#[test]
fn deleted_clean_buffer_is_preserved_even_when_the_same_file_reappears() {
    let dir = Sandbox::new();
    let path = dir.file("source", "base");
    let moved = dir.0.join("away");
    let mut ws = Workspace::default();
    let pane = ws.open(&path).unwrap();
    let event = Event::new(notify::EventKind::Any).add_path(path.clone());
    fs::rename(&path, &moved).unwrap();
    ws.on_event(&pane, &event).unwrap();
    assert_eq!(ws.detach(&pane), Err(Error::Dirty));
    ws.tick(ws.elapsed() + 5, &dir.0).unwrap();
    assert_eq!(draft_text(&pane.draft_path(&dir.0)), "base");
    fs::rename(&moved, &path).unwrap();
    ws.on_event(&pane, &event).unwrap();
    assert_eq!(pane.disk(), Disk::Conflict);
    pane.edit("mine");
    fs::remove_file(&path).unwrap();
    assert_eq!(ws.reload(&pane, true), Err(Error::Blocked(Disk::Deleted)));
    assert_eq!(pane.disk(), Disk::Deleted);
    fs::write(&path, "another").unwrap();
    assert_eq!(
        ws.save(&pane, Request::Recreate),
        Err(Error::Blocked(Disk::Conflict))
    );
    assert_eq!(pane.disk(), Disk::Conflict);
    assert_eq!(fs::read(&path).unwrap(), b"another");
    assert_eq!(&*pane.text(), "mine");
}

#[test]
fn recreate_rechecks_the_path_immediately_before_publishing() {
    let dir = Sandbox::new();
    let path = dir.file("source", "old");
    let mut ws = Workspace::default();
    let pane = ws.open(&path).unwrap();
    let event = Event::new(notify::EventKind::Any).add_path(path.clone());
    fs::remove_file(&path).unwrap();
    ws.on_event(&pane, &event).unwrap();
    let result = ws.save_with(&pane, Request::Recreate, |stage| {
        if stage == Stage::BeforeReplace {
            fs::write(&path, "external")?;
        }
        Ok(())
    });
    assert_eq!(result, Err(Error::Blocked(Disk::Conflict)));
    assert_eq!(fs::read(&path).unwrap(), b"external");
    fs::remove_file(&path).unwrap();
    ws.on_event(&pane, &event).unwrap();
    ws.save(&pane, Request::Recreate).unwrap();
    assert_eq!(fs::read(path).unwrap(), b"old");
    assert!(!pane.dirty());
}

#[test]
fn late_snapshot_cannot_resurrect_a_saved_draft() {
    let dir = Sandbox::new();
    let mut ws = Workspace::default();
    let pane = ws.new_text();
    pane.edit("saved");
    pane.snapshot(&dir.0).unwrap();
    let path = dir.0.join("saved");
    ws.save(&pane, Request::As(&path)).unwrap();
    pane.snapshot(&dir.0).unwrap();
    assert!(!pane.draft_path(&dir.0).exists());
    assert_eq!(fs::read(path).unwrap(), b"saved");
}

#[test]
fn explicit_unicode_reopen_keeps_bom_out_of_text_and_preserves_newlines() {
    let dir = Sandbox::new();
    for (bytes, selection, detected) in [
        (&b"\xef\xbb\xbfA\r\n"[..], Encoding::Utf8, Encoding::Utf8Bom),
        (
            &b"A\0\r\0\n\0"[..],
            Encoding::Utf16Le,
            Encoding::Utf16LeBare,
        ),
        (
            &b"\xfe\xff\0A\0\r\0\n"[..],
            Encoding::Utf16BeBare,
            Encoding::Utf16Be,
        ),
    ] {
        let mut ws = Workspace::default();
        let path = dir.file("source", bytes);
        let pane = ws.open(&path).unwrap();
        ws.reopen(&pane, selection).unwrap();
        assert_eq!(&*pane.text(), "A\r\n");
        assert_eq!(pane.encoding(), detected);
        assert_eq!(pane.newline(), Newline::CrLf);
        ws.save(&pane, Request::Save).unwrap();
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn a_failed_draft_refresh_retries_the_new_baseline_without_waiting_for_an_edit() {
    let dir = Sandbox::new();
    let mut ws = Workspace::default();
    let path = dir.file("source", "before");
    let pane = ws.open(&path).unwrap();
    pane.edit_at("N", 0);
    ws.save_with(&pane, Request::Save, |stage| {
        if stage == Stage::AfterReplace {
            pane.edit_at("N+1", 1);
            pane.snapshot(&dir.0).unwrap();
        }
        Ok(())
    })
    .unwrap();
    let draft = pane.draft_path(&dir.0);
    let moved = dir.0.join("saved-draft");
    fs::rename(&draft, &moved).unwrap();
    fs::write(&draft, "unrelated").unwrap();
    assert_eq!(ws.tick(1, &dir.0).unwrap_err()[0].1, Error::Occupied);
    assert_eq!(fs::read(&draft).unwrap(), b"unrelated");
    fs::remove_file(&draft).unwrap();
    fs::rename(&moved, &draft).unwrap();
    ws.tick(6, &dir.0).unwrap();
    let bytes = fs::read(&draft).unwrap();
    let header_end = bytes.iter().position(|b| *b == b'\n').unwrap();
    assert_eq!(&bytes[header_end + 1..], b"NN+1");
    assert_eq!(draft_text(&draft), "N+1");
}

#[test]
fn closing_one_deleted_document_uses_save_as_but_batch_save_stays_blocked() {
    let dir = Sandbox::new();
    let mut ws = Workspace::default();
    let path = dir.file("source", "only copy");
    let pane = ws.open(&path).unwrap();
    fs::remove_file(&path).unwrap();
    let event = Event::new(notify::EventKind::Any).add_path(path.clone());
    ws.on_event(&pane, &event).unwrap();
    let new_path = dir.0.join("copy");
    assert_eq!(
        ws.save_all(&[&pane], |_| Request::As(&new_path)),
        vec![(0, Error::Blocked(Disk::Deleted))]
    );
    assert!(!new_path.exists());
    ws.close(&[&pane], Close::Save, |_| Request::As(&new_path))
        .unwrap();
    assert_eq!(fs::read(new_path).unwrap(), b"only copy");
    assert!(!path.exists());
}

#[test]
fn retry_of_a_changed_save_as_destination_does_not_rebind_or_overwrite_the_source() {
    let dir = Sandbox::new();
    let path = dir.file("source", "old");
    let dest = dir.0.join("copy");
    let mut ws = Workspace::default();
    let pane = ws.open(&path).unwrap();
    pane.edit("new");
    let result = ws.save_with(&pane, Request::As(&dest), |stage| {
        if stage == Stage::AfterReplace {
            fs::write(&dest, "ext")?;
        }
        Ok(())
    });
    assert!(matches!(
        result,
        Err(Error::AfterReplace(_, Check::Different))
    ));
    assert_eq!(ws.retry(&pane), Err(Error::Blocked(Disk::Conflict)));
    assert_eq!(pane.disk(), Disk::Current);
    assert_eq!(pane.path(), Some(path.clone()));
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert_eq!(fs::read(&dest).unwrap(), b"ext");
    assert_eq!(&*pane.text(), "new");
    assert!(pane.dirty());
}

#[test]
fn overwrite_does_not_turn_into_recreate_when_the_file_disappears() {
    let dir = Sandbox::new();
    let path = dir.file("source", "base");
    let mut ws = Workspace::default();
    let pane = ws.open(&path).unwrap();
    pane.edit("mine");
    let event = Event::new(notify::EventKind::Any).add_path(path.clone());
    fs::write(&path, "external").unwrap();
    ws.on_event(&pane, &event).unwrap();
    assert_eq!(pane.disk(), Disk::Conflict);
    fs::remove_file(&path).unwrap();
    let missing = Target::read(&path).unwrap();
    assert_eq!(
        ws.save(&pane, Request::Confirmed(missing)),
        Err(Error::Blocked(Disk::Deleted))
    );
    assert!(!path.exists());
    assert_eq!(pane.disk(), Disk::Deleted);
    assert_eq!(&*pane.text(), "mine");
}

#[test]
fn queued_save_freezes_text_before_background_execution() {
    let dir = Sandbox::new();
    let path = dir.file("queued", "base");
    let mut ws = Workspace::default();
    let pane = ws.open(&path).unwrap();
    pane.edit("N");
    let job = ws.prepare_save(&pane, Request::Save).unwrap();
    pane.edit("N+1");
    pane.snapshot(&dir.0).unwrap();
    assert_eq!(ws.save(&pane, Request::Auto), Err(Error::Dirty));
    job.run(|_| Ok(())).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"N");
    assert_eq!(&*pane.saved_text(), "N");
    assert_eq!(draft_text(&pane.draft_path(&dir.0)), "N+1");
    assert!(pane.dirty());
}

#[test]
fn reload_consent_does_not_discard_a_later_edit() {
    let dir = Sandbox::new();
    let path = dir.file("reload", "base");
    let mut ws = Workspace::default();
    let pane = ws.open(&path).unwrap();
    pane.edit("mine");
    fs::write(&path, "remote").unwrap();
    ws.on_event(
        &pane,
        &Event::new(notify::EventKind::Any).add_path(path.clone()),
    )
    .unwrap();
    let revision = pane.revision();
    pane.edit("newer");
    assert_eq!(ws.reload_revision(&pane, revision), Err(Error::Cancelled));
    assert_eq!(&*pane.text(), "newer");
    assert_eq!(pane.disk(), Disk::Conflict);
    assert_eq!(fs::read(&path).unwrap(), b"remote");
}

#[cfg(windows)]
mod windows_security {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    const OWNER_GROUP_DACL: u32 = 1 | 2 | 4;
    const PROTECTED_DACL: u32 = 4 | 0x8000_0000;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        #[link_name = "GetFileSecurityW"]
        fn get_file_security(
            path: *const u16,
            information: u32,
            descriptor: *mut c_void,
            capacity: u32,
            needed: *mut u32,
        ) -> i32;
        #[link_name = "SetFileSecurityW"]
        fn set_file_security(path: *const u16, information: u32, descriptor: *const c_void) -> i32;
        #[link_name = "ConvertStringSecurityDescriptorToSecurityDescriptorW"]
        fn parse_security(
            text: *const u16,
            revision: u32,
            descriptor: *mut *mut c_void,
            size: *mut u32,
        ) -> i32;
        #[link_name = "ConvertSecurityDescriptorToStringSecurityDescriptorW"]
        fn format_security(
            descriptor: *const c_void,
            revision: u32,
            information: u32,
            text: *mut *mut u16,
            size: *mut u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        #[link_name = "LocalFree"]
        fn local_free(memory: *mut c_void) -> *mut c_void;
    }

    struct Local(*mut c_void);

    impl Drop for Local {
        fn drop(&mut self) {
            unsafe {
                local_free(self.0);
            }
        }
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    #[derive(Debug, PartialEq, Eq)]
    struct Security {
        identities_and_aces: String,
        inheritance_blocked: bool,
    }

    fn security(path: &Path) -> Security {
        let path = wide(path);
        let mut needed = 0;
        unsafe {
            get_file_security(
                path.as_ptr(),
                OWNER_GROUP_DACL,
                std::ptr::null_mut(),
                0,
                &mut needed,
            );
        }
        assert!(needed > 0, "{}", io::Error::last_os_error());
        let mut descriptor = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
        assert_ne!(
            unsafe {
                get_file_security(
                    path.as_ptr(),
                    OWNER_GROUP_DACL,
                    descriptor.as_mut_ptr().cast(),
                    needed,
                    &mut needed,
                )
            },
            0,
            "{}",
            io::Error::last_os_error()
        );
        let mut text = std::ptr::null_mut();
        assert_ne!(
            unsafe {
                format_security(
                    descriptor.as_ptr().cast(),
                    1,
                    OWNER_GROUP_DACL,
                    &mut text,
                    std::ptr::null_mut(),
                )
            },
            0,
            "{}",
            io::Error::last_os_error()
        );
        let allocation = Local(text.cast());
        let mut length = 0;
        while unsafe { *text.add(length) } != 0 {
            length += 1;
        }
        let mut value =
            String::from_utf16(unsafe { std::slice::from_raw_parts(text, length) }).unwrap();
        drop(allocation);
        let flags = value.find("D:").expect("a DACL was requested") + 2;
        let aces = value[flags..]
            .find('(')
            .map_or(value.len(), |offset| flags + offset);
        let inheritance_blocked = value[flags..aces].contains('P');
        // ReplaceFile は AI を付け得るため、SID・ACE 順序・継承保護という権限を比較する。
        // ReplaceFile có thể thêm AI; so SID, thứ tự ACE và cờ chặn kế thừa thay vì dấu ghi nhận này.
        drop(value.drain(flags..aces));
        Security {
            identities_and_aces: value,
            inheritance_blocked,
        }
    }

    #[test]
    fn save_keeps_ntfs_owner_and_protected_dacl() {
        let dir = Sandbox::new();
        let path = dir.file("permissions.txt", b"old");
        // 親から継承した ACL と区別し、置換でファイル固有の権限が消える回帰を検出する。
        // Tách khỏi ACL kế thừa để bắt lỗi làm mất quyền riêng của tệp khi thay thế.
        let policy: Vec<u16> = "D:P(A;;FA;;;OW)(A;;FR;;;WD)"
            .encode_utf16()
            .chain([0])
            .collect();
        let mut descriptor = std::ptr::null_mut();
        assert_ne!(
            unsafe { parse_security(policy.as_ptr(), 1, &mut descriptor, std::ptr::null_mut()) },
            0,
            "{}",
            io::Error::last_os_error()
        );
        let allocation = Local(descriptor);
        assert_ne!(
            unsafe { set_file_security(wide(&path).as_ptr(), PROTECTED_DACL, descriptor) },
            0,
            "{}",
            io::Error::last_os_error()
        );
        drop(allocation);
        let before = security(&path);
        assert!(before.inheritance_blocked);
        let mut workspace = Workspace::default();
        let pane = workspace.open(&path).unwrap();
        pane.edit("saved");
        workspace.save(&pane, Request::Save).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"saved");
        assert_eq!(security(&path), before);
        assert!(!pane.dirty());
    }
}
