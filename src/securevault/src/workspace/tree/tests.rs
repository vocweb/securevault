use super::*;
use std::fs;

#[test]
fn expanded_paths_only_and_independent_roots() -> io::Result<()> {
    let base = std::env::temp_dir()
        .canonicalize()?
        .join(format!("sv-tree-{}", std::process::id()));
    fs::create_dir(&base)?;
    let left = base.join("Việt");
    let right = base.join("日本");
    let deep = left.join("a/b/c/d");
    fs::create_dir_all(&deep)?;
    fs::create_dir(&right)?;
    fs::write(left.join(".gitignore"), "*.tmp\n")?;
    fs::write(left.join(".notes"), "note")?;
    fs::create_dir(left.join(".git"))?;
    fs::write(right.join("x.tmp"), "text")?;
    fs::write(deep.join("x.tmp"), "ignored")?;
    fs::write(deep.join("x.md"), "visible")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&left, deep.join("loop"))?;
    let mut expanded = HashSet::from([left.clone(), right.clone()]);
    let roots = [left.clone(), right.clone()];
    let (first, error) = scan(&roots, &expanded, true);
    assert!(error.is_none());
    assert!(first.iter().any(|r| r.path == left.join(".notes")));
    assert!(
        !first
            .iter()
            .any(|r| r.path.ends_with(".git") || r.path.starts_with(&deep))
    );
    expanded.extend(deep.ancestors().take(4).map(Path::to_owned));
    let (next, error) = scan(&roots, &expanded, false);
    assert!(error.is_none());
    assert!(
        !next
            .iter()
            .any(|r| r.path.ends_with(".notes") || r.path == deep.join("x.tmp"))
    );
    assert!(next.iter().any(|r| r.path == deep.join("x.md")));
    assert!(next.iter().any(|r| r.path == right.join("x.tmp")));
    fs::write(left.join(".gitignore"), "a/\n*.tmp\n")?;
    let (selected, error) = scan(&roots, &expanded, false);
    assert!(error.is_none());
    assert!(selected.iter().any(|r| r.path == deep.join("x.md")));
    assert!(!selected.iter().any(|r| r.path == deep.join("x.tmp")));
    fs::write(deep.join(".gitignore"), "[z-a]\n")?;
    let (_, error) = scan(&roots, &expanded, true);
    assert_eq!(error.unwrap().0, deep);
    fs::remove_dir_all(&left)?;
    fs::write(right.join("new"), "new")?;
    let (refreshed, error) = scan(&roots, &expanded, true);
    let (failed, error) = error.unwrap();
    assert_eq!(failed, left);
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(refreshed.iter().all(|row| row.path.starts_with(&right)));
    assert!(refreshed.iter().any(|row| row.path == right.join("new")));
    fs::remove_dir_all(base)
}
