#![cfg(any(target_os = "macos", target_os = "linux", windows))]

mod support;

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
use support::{Check, Disk, Encoding, Error, Request, Stage, Target, Workspace};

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
    let draft = dir.0.join("draft");
    let mut ws = Workspace::default();
    let left = ws.open(&path).unwrap();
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
            right.snapshot(&draft).unwrap();
            resume.send(()).unwrap();
            job.join().unwrap().unwrap();
        });
    });
    ws.on_event(&left, &event).unwrap();
    ws.on_event(&right, &event).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"N");
    assert_eq!(fs::read(&draft).unwrap(), b"N+1");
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
            ws.open_latin1(&path).unwrap()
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
    let original = ws.open_latin1(&path).unwrap();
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
