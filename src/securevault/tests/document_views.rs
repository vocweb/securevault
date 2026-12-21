use securevault::editor::{OpenMode, Tabs};
use std::fs;
use std::io;

#[test]
fn later_preview_cannot_evict_the_last_view_of_an_edited_file() -> io::Result<()> {
    let mut tabs = Tabs::default();
    let path = std::path::Path::new("Cargo.toml");
    let a = tabs.open(0, path, OpenMode::Regular, |p| fs::read_to_string(p))?;
    tabs.edit(a, |s| s.push_str("unsaved"));
    let b = tabs.open(1, path, OpenMode::Preview, |_| unreachable!())?;
    assert!(tabs.close(a, true));
    tabs.open(1, "Cargo.lock".as_ref(), OpenMode::Preview, |p| {
        fs::read_to_string(p)
    })?;
    assert!(tabs.contains(b));
    assert!(tabs.text(b).ends_with("unsaved"));
    assert!(!tabs.close(b, true));
    Ok(())
}

#[test]
fn alternate_paths_share_edits_but_equal_names_and_untitled_do_not() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("sv-views-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let result = (|| -> io::Result<()> {
        let other = dir.join("Team");
        fs::create_dir(&other)?;
        let file = dir.join("日本語");
        fs::write(&file, "Việt")?;
        fs::write(other.join("日本語"), "Team")?;
        let mut tabs = Tabs::default();
        let a = tabs.open(0, &file, OpenMode::Preview, |p| fs::read_to_string(p))?;
        tabs.edit(a, |s| s.push_str(" e\u{301}"));
        let alias = other.join("../日本語");
        let b = tabs.open(1, &alias, OpenMode::Regular, |_| panic!("reloaded"))?;
        assert_eq!(tabs.text(b), "Việt e\u{301}");
        assert_eq!(
            tabs.open(0, &alias, OpenMode::Regular, |_| unreachable!())?,
            a
        );
        #[cfg(unix)]
        {
            let link = dir.join("hard.txt");
            fs::hard_link(&file, &link)?;
            assert_eq!(
                tabs.open(1, &link, OpenMode::Regular, |_| unreachable!())?,
                b
            );
            assert_eq!(tabs.path(b), Some(file.canonicalize()?.as_path()));
            fs::remove_file(&file)?;
            fs::write(&file, "New")?;
            let detached = tabs.open(1, &link, OpenMode::Regular, |p| fs::read_to_string(p))?;
            assert_eq!(tabs.text(detached), "Việt");
            assert_ne!(detached, b);
            fs::remove_file(&file)?;
            fs::hard_link(&link, &file)?;
        }
        let c = tabs.open(0, &other.join("日本語"), OpenMode::Preview, |p| {
            fs::read_to_string(p)
        })?;
        assert_eq!(tabs.text(c), "Team");
        assert_eq!(tabs.text(a), tabs.text(b));
        assert!(tabs.close(a, true));
        assert!(!tabs.close(b, true));
        assert_eq!(tabs.text(b), "Việt e\u{301}");
        assert_eq!(fs::read_to_string(file)?, "Việt");
        let first = tabs.new_text(1, String::new());
        let second = tabs.new_text(1, String::new());
        tabs.edit(first, |s| s.push('日'));
        assert_eq!(tabs.text(second), "");
        assert!(tabs.path(first).is_none());
        Ok(())
    })();
    fs::remove_dir_all(dir)?;
    result
}

#[test]
fn preview_replacement_is_atomic_and_first_edit_pins_the_tab() -> io::Result<()> {
    let mut tabs = Tabs::default();
    let first = tabs.open(0, "Cargo.toml".as_ref(), OpenMode::Preview, |p| {
        fs::read_to_string(p)
    })?;
    let error = tabs.open(0, "Cargo.lock".as_ref(), OpenMode::Preview, |_| {
        Err(io::ErrorKind::Interrupted.into())
    });
    assert_eq!(error.unwrap_err().kind(), io::ErrorKind::Interrupted);
    assert!(tabs.text(first).contains("[package]"));
    let next = tabs.open(0, "Cargo.lock".as_ref(), OpenMode::Preview, |p| {
        fs::read_to_string(p)
    })?;
    assert!(!tabs.contains(first));
    tabs.edit(next, |s| s.clear());
    tabs.open(0, "Cargo.toml".as_ref(), OpenMode::Preview, |p| {
        fs::read_to_string(p)
    })?;
    assert_eq!(tabs.text(next), "");
    Ok(())
}
