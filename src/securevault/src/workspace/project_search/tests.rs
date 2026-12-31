use super::*;
use std::path::Path;

fn document(id: u64, path: &str, text: &str) -> Document {
    Document {
        id,
        path: path.into(),
        open: true,
        ignored: false,
        revision: 0,
        text: Rope::from(text),
    }
}

fn request() -> Request {
    Request {
        query: Query::literal("cat"),
        scope: Scope {
            roots: vec!["alpha".into(), "beta".into()],
            ..Default::default()
        },
        documents: vec![
            document(1, "alpha/one.md", "note\r\n日 cat CAT\r\nnext"),
            document(2, "beta/notes/two.md", "cat"),
        ],
    }
}

fn scan(search: &mut ProjectSearch, request: &Request) -> Result<usize, SearchError> {
    let job = search.begin(request.clone());
    let outcome = std::thread::spawn(move || job.run()).join().unwrap();
    search.finish(outcome, request)
}

#[test]
fn parent_components_cannot_target_documents_outside_the_root() {
    let mut req = request();
    req.scope.roots.truncate(1);
    req.documents[1].path = "alpha/../beta/other.md".into();
    let mut search = ProjectSearch::default();
    scan(&mut search, &req).unwrap();
    let batch = search.prepare(&req, "x").unwrap();
    assert_eq!(
        batch.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
        [0]
    );
}

#[test]
fn scope_is_root_relative_and_keeps_open_and_ignored_independent() {
    let mut search = ProjectSearch::default();
    let mut req = request();
    req.documents[1].open = false;
    req.documents.extend([
        document(3, "alpha/notes/private/sub/skip.md", "cat"),
        document(4, "alpha/notes/wrong.sql", "cat"),
        document(5, "gamma/notes/remote.txt", "cat"),
        Document {
            ignored: true,
            ..document(6, "beta/notes/深い/other.txt", "cat")
        },
    ]);
    req.scope.include = vec!["notes/**/*.{md,txt}".into()];
    req.scope.exclude = vec!["notes/private/**".into()];
    for (open_only, include_ignored, ids) in [
        (false, false, vec![2]),
        (true, false, vec![]),
        (true, true, vec![6]),
        (false, true, vec![2, 6]),
    ] {
        req.scope.open_only = open_only;
        req.scope.include_ignored = include_ignored;
        scan(&mut search, &req).unwrap();
        let found: Vec<_> = search.files().unwrap().map(|f| f.document.id).collect();
        assert_eq!(found, ids);
    }
}

#[test]
fn hits_group_by_document_and_open_at_utf8_offsets_with_line_context() {
    let req = request();
    let mut search = ProjectSearch::default();
    assert_eq!(scan(&mut search, &req).unwrap(), 3);
    assert_eq!(search.progress(), (2, 2));
    let first = search.files().unwrap().next().unwrap();
    assert_eq!(first.document.path, Path::new("alpha/one.md"));
    assert_eq!(first.ranges, &[10..13, 14..17]);
    let hit = first.hit(1).unwrap();
    assert_eq!(hit.line, 2);
    assert_eq!(hit.context, "日 cat CAT");
    assert_eq!(hit.range, 14..17);
}

#[test]
fn renamed_source_and_late_query_cannot_retarget_previous_offsets() {
    let mut req = request();
    let mut search = ProjectSearch::default();
    scan(&mut search, &req).unwrap();
    req.documents[0].path = "alpha/renamed.md".into();
    assert!(matches!(search.prepare(&req, "x"), Err(SearchError::Stale)));
    let late = search.begin(req.clone()).run();
    req.query = Query::literal("note");
    let job = search.begin(req.clone());
    assert!(matches!(
        search.prepare(&req, "x"),
        Err(SearchError::Pending)
    ));
    assert_eq!(search.finish(job.run(), &req).unwrap(), 1);
    assert!(matches!(search.finish(late, &req), Err(SearchError::Stale)));
    let edits = search.prepare(&req, "x").unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].1, vec![(0..4, Cow::Borrowed("x"))]);
}

#[test]
fn scope_options_identity_and_revision_guard_the_whole_batch() {
    let req = request();
    let mut search = ProjectSearch::default();
    scan(&mut search, &req).unwrap();
    let changes: [fn(&mut Request); 8] = [
        |r| r.query.whole_word = true,
        |r| r.query.text = "CAT".into(),
        |r| r.scope.roots.truncate(1),
        |r| r.documents[1].id += 100,
        |r| r.documents[1].ignored = true,
        |r| r.documents[1].revision += 1,
        |r| r.documents[1].text = Rope::from("日"),
        |r| r.documents[1].open = false,
    ];
    for change in changes {
        let mut now = req.clone();
        change(&mut now);
        assert!(matches!(
            search.prepare(&now, "bad"),
            Err(SearchError::Stale)
        ));
    }
    let job = search.begin(req.clone());
    let mut changed = req.clone();
    changed.documents[1].revision += 1;
    assert!(matches!(
        search.finish(job.run(), &changed),
        Err(SearchError::Stale)
    ));
    assert!(matches!(search.files(), Err(SearchError::Stale)));
}

#[test]
fn cancel_and_same_query_restart_reject_both_running_and_finished_work() {
    let req = request();
    let mut search = ProjectSearch::default();
    let late = search.begin(req.clone()).run();
    let canceled = search.begin(req.clone());
    search.invalidate();
    assert!(matches!(
        search.finish(canceled.run(), &req),
        Err(SearchError::Stale)
    ));
    let active = search.begin(req.clone());
    assert!(matches!(search.finish(late, &req), Err(SearchError::Stale)));
    assert_eq!(search.progress(), (0, 2));
    assert_eq!(search.finish(active.run(), &req).unwrap(), 3);
}

#[test]
fn regex_errors_and_project_wide_limits_cannot_reuse_a_complete_batch() {
    let mut req = request();
    let mut search = ProjectSearch::default();
    scan(&mut search, &req).unwrap();
    req.query.match_limit = 2;
    assert!(matches!(scan(&mut search, &req), Err(SearchError::Limit)));
    assert!(matches!(search.prepare(&req, ""), Err(SearchError::Limit)));
    req.query.match_limit = 3;
    req.query.byte_limit = 5;
    assert_eq!(scan(&mut search, &req).unwrap(), 3);
    assert!(matches!(
        search.prepare(&req, "xx"),
        Err(SearchError::Limit)
    ));
    req.query = Query::regex("[");
    req.documents.clear();
    assert!(matches!(
        scan(&mut search, &req),
        Err(SearchError::Regex(_))
    ));
    assert!(matches!(
        search.prepare(&req, "x"),
        Err(SearchError::Regex(_))
    ));
}

#[test]
fn capture_edits_preserve_unmatched_text_and_group_one_transaction_per_document() {
    let mut req = request();
    req.query = Query::regex(r"(?<!\w)(cat)(?!\w)");
    let mut search = ProjectSearch::default();
    scan(&mut search, &req).unwrap();
    let changes = search.prepare(&req, "$1日").unwrap();
    assert_eq!(changes.len(), 2);
    for (index, edits) in changes {
        let text = &mut req.documents[index].text;
        for (range, replacement) in edits.into_iter().rev() {
            text.replace(range, &replacement);
        }
    }
    assert_eq!(req.documents[0].text, "note\r\n日 cat日 CAT日\r\nnext");
    assert_eq!(req.documents[1].text, "cat日");
    assert!(matches!(search.prepare(&req, ""), Err(SearchError::Stale)));
}

#[test]
fn bare_globs_match_nested_files_and_invalid_globs_disable_replace() {
    let mut req = request();
    req.scope.include = vec!["*.md".into()];
    let mut search = ProjectSearch::default();
    assert_eq!(scan(&mut search, &req).unwrap(), 3);
    req.scope.exclude = vec!["notes/".into()];
    assert_eq!(scan(&mut search, &req).unwrap(), 2);
    req.scope.exclude = vec!["[".into()];
    assert!(matches!(scan(&mut search, &req), Err(SearchError::Glob(_))));
    assert!(matches!(
        search.prepare(&req, "x"),
        Err(SearchError::Glob(_))
    ));
}

#[test]
fn capture_and_expansion_budgets_span_files_not_panes() {
    let mut req = request();
    req.documents.push(req.documents[0].clone());
    req.query = Query::regex("(cat)");
    req.query.byte_limit = 2 * size_of::<Option<Range<usize>>>();
    let mut search = ProjectSearch::default();
    assert!(matches!(scan(&mut search, &req), Err(SearchError::Limit)));
    req.query.byte_limit = 96;
    assert_eq!(scan(&mut search, &req).unwrap(), 3);
    assert!(matches!(
        search.prepare(&req, &"$1".repeat(12)),
        Err(SearchError::Limit)
    ));
    let edits = search.prepare(&req, "").unwrap();
    assert_eq!(edits.len(), 2);
    assert_eq!(edits[1].1, vec![(0..3, Cow::Borrowed(""))]);
}
