use super::*;

fn scope(range: Range<usize>) -> Vec<Range<usize>> {
    std::iter::once(range).collect()
}

fn scan(text: &str, query: Query, scopes: Vec<Range<usize>>) -> Search {
    let mut search = Search::default();
    let job = search.begin(query, scopes);
    let _ = search.finish(job.run(&Rope::from(text)));
    search
}

#[test]
fn first_move_skips_an_exact_nonempty_selection_in_both_directions() {
    for (direction, expected) in [(Direction::Next, 4..7), (Direction::Previous, 8..11)] {
        let mut search = scan("foo foo foo", Query::literal("foo"), scope(0..11));
        assert_eq!(search.navigate(0..3, direction).unwrap(), Some(expected));
    }
}

#[test]
fn whole_words_respect_unicode_and_the_document_outside_the_selection() {
    let text = "aone ONE one one_ one日 one\u{301} one";
    let mut query = Query::literal("one");
    query.whole_word = true;
    let ranges = vec![1..12, 13..text.len()];
    let mut search = scan(text, query.clone(), ranges.clone());
    let last = text.len() - 3..text.len();
    assert_eq!(search.matches().unwrap(), &[5..8, 9..12, last.clone()]);
    assert_eq!(search.navigate(1..12, Direction::Next).unwrap(), Some(5..8));
    assert_eq!(search.navigate(5..8, Direction::Next).unwrap(), Some(9..12));
    assert_eq!(
        search.navigate(9..12, Direction::Previous).unwrap(),
        Some(5..8)
    );
    assert_eq!(
        search.navigate(5..8, Direction::Previous).unwrap(),
        Some(last.clone())
    );
    assert_eq!(
        search.navigate(last.clone(), Direction::Next).unwrap(),
        Some(5..8)
    );
    query.match_case = true;
    let search = scan(text, query, ranges);
    assert_eq!(search.matches().unwrap(), &[9..12, last]);
}

#[test]
fn empty_no_match_and_empty_selection_do_not_navigate_or_edit() {
    for (query, scopes) in [
        (Query::regex(""), scope(0..4)),
        (Query::literal("."), scope(0..4)),
        (Query::regex(".*"), vec![]),
    ] {
        let mut search = scan("Kiwi", query, scopes);
        assert_eq!(search.navigate(1..3, Direction::Next).unwrap(), None);
        assert_eq!(search.navigate(1..3, Direction::Previous).unwrap(), None);
        let edits = search
            .edits(&Rope::from("Kiwi"), 1..3, Replace::All, "x")
            .unwrap();
        assert!(edits.is_empty());
    }
}

#[test]
fn literal_mode_never_expands_dollars_or_interprets_regex_metacharacters() {
    let text = "Đ. đx đ.";
    let search = scan(text, Query::literal("đ."), scope(0..text.len()));
    assert_eq!(search.matches().unwrap(), &[0..3, 8..11]);
    let edits = search
        .edits(&Rope::from(text), 5..5, Replace::Next, "$1")
        .unwrap();
    assert_eq!(edits, vec![(8..11, Cow::Borrowed("$1"))]);
}

#[test]
fn captures_can_inspect_both_sides_of_a_selection_without_changing_them() {
    let text = "[日] [水] [月]";
    let mut search = scan(text, Query::regex(r"(?<=\[)(.)(?=\])"), vec![1..4, 13..16]);
    assert_eq!(search.matches().unwrap(), &[1..4, 13..16]);
    let rope = Rope::from(text);
    let edits = search
        .edits(&rope, 0..0, Replace::All, "$$1:$1Đ${1}日\n")
        .unwrap();
    assert_eq!(edits[0].1, "$1:日Đ日日\n");
    assert_eq!(edits[1].1, "$1:月Đ月日\n");
    let selected = search.navigate(0..0, Direction::Previous).unwrap().unwrap();
    let edits = search.edits(&rope, selected, Replace::Next, "").unwrap();
    assert_eq!(edits, vec![(13..16, Cow::Borrowed(""))]);
}

#[test]
fn repeated_and_unmatched_groups_keep_their_own_offsets_across_lines() {
    let text = "A\r\nAB\n";
    let search = scan(
        text,
        Query::regex(r"^(?P<letter>A)(?P<extra>B)?$"),
        scope(0..text.len()),
    );
    let edits = search
        .edits(&Rope::from(text), 0..0, Replace::All, "${extra}$letter-$0")
        .unwrap();
    assert_eq!(
        edits,
        vec![(0..1, Cow::Borrowed("A-A")), (3..5, Cow::Borrowed("BA-AB"))]
    );
}

#[test]
fn zero_width_navigation_advances_by_match_not_byte_and_wraps() {
    let mut search = scan("日本", Query::regex("(?=.)"), scope(0..6));
    assert_eq!(search.navigate(0..0, Direction::Next).unwrap(), Some(0..0));
    assert_eq!(search.navigate(0..0, Direction::Next).unwrap(), Some(3..3));
    assert_eq!(search.navigate(3..3, Direction::Next).unwrap(), Some(0..0));
}

#[test]
fn inserting_at_a_zero_width_hit_does_not_keep_matching_the_same_character() {
    let text = Rope::from("日本");
    assert_eq!(next_anchor(&text, &(0..0), 1), 4);
    assert_eq!(next_anchor(&text, &(3..3), 1), 7);
    assert_eq!(next_anchor(&text, &(6..6), 1), 0);
    assert_eq!(next_anchor(&text, &(0..3), 0), 0);
}

#[test]
fn neither_failed_nor_incomplete_queries_can_replace_previous_hits() {
    let text = Rope::from("one two one");
    let mut search = Search::default();
    let mut backtracking = Query::regex("one|(t+w+)+(?>z)");
    backtracking.backtrack_limit = 1;
    let mut limited = Query::literal("one");
    limited.match_limit = 1;
    for query in [Query::regex("["), backtracking, limited] {
        let good = search.begin(Query::literal("one"), scope(0..11));
        assert_eq!(search.finish(good.run(&text)).unwrap(), 2);
        let job = search.begin(query, scope(0..11));
        assert!(matches!(search.matches(), Err(SearchError::Pending)));
        assert!(search.edits(&text, 0..0, Replace::All, "bad").is_err());
        assert!(search.finish(job.run(&text)).is_err());
        assert!(search.navigate(0..0, Direction::Next).is_err());
        assert!(search.edits(&text, 0..0, Replace::Next, "bad").is_err());
    }
}

#[test]
fn old_work_cannot_publish_after_scope_change_cancellation_or_new_revision() {
    let mut search = Search::default();
    let text = Rope::from("abc abc");
    let old = search.begin(Query::literal("abc"), scope(0..7)).run(&text);
    let current = search.begin(Query::literal("abc"), scope(4..7)).run(&text);
    assert_eq!(search.finish(current).unwrap(), 1);
    assert!(matches!(search.finish(old), Err(SearchError::Stale)));
    assert_eq!(search.matches().unwrap(), scope(4..7));
    let canceled = search.begin(Query::literal("abc"), scope(4..7));
    search.invalidate();
    assert!(matches!(
        search.finish(canceled.run(&text)),
        Err(SearchError::Stale)
    ));
    assert!(matches!(
        search.edits(&text, 4..7, Replace::All, "x"),
        Err(SearchError::Stale)
    ));
}

#[test]
fn history_recalls_options_without_reusing_selection_offsets() {
    let mut search = Search::default();
    let text = Rope::from("abc ABC");
    let mut exact = Query::literal("abc");
    exact.match_case = true;
    for query in [
        exact.clone(),
        Query::literal("ABC"),
        exact.clone(),
        Query::literal(""),
    ] {
        let job = search.begin(query, scope(0..7));
        search.finish(job.run(&text)).unwrap();
    }
    let mut history = search.history();
    assert_eq!(history.next(), Some(&exact));
    assert_eq!(history.next().unwrap().text, "ABC");
    assert!(history.next().is_none());
}

#[test]
fn whole_word_wrapper_cannot_make_an_invalid_pattern_valid() {
    let mut query = Query::regex("one)|(?:two");
    query.whole_word = true;
    let search = scan("one two", query, scope(0..7));
    assert!(matches!(search.matches(), Err(SearchError::Regex(_))));
}

#[test]
fn replacement_budget_rejects_the_entire_batch_before_editing() {
    let mut query = Query::regex("(one)");
    query.byte_limit = 128;
    let text = Rope::from("one one");
    let search = scan("one one", query, scope(0..7));
    assert_eq!(search.matches().unwrap(), &[0..3, 4..7]);
    for replacement in ["$1".repeat(32), "x".repeat(96)] {
        assert_eq!(
            search
                .edits(&text, 0..0, Replace::Next, &replacement)
                .unwrap()[0]
                .1
                .len(),
            96
        );
        assert!(matches!(
            search.edits(&text, 0..0, Replace::All, &replacement),
            Err(SearchError::Limit)
        ));
    }
}

#[test]
fn undo_restores_only_the_original_occurrence_after_whole_buffer_deletion() {
    let mut query = Query::literal("foo");
    query.in_selection = true;
    let mut search = scan("foo foo", query.clone(), scope(4..7));
    let deletion = Revision {
        text: Rope::from(""),
        edits: vec![crate::Patch {
            old: 0..7,
            new: 0..0,
        }],
        selection: None,
    };
    for _ in 0..2 {
        search.rebase(&deletion, true);
        assert_eq!(search.scopes(), scope(0..0));
        search.rebase(&deletion, false);
        let text = Rope::from("foo foo");
        let job = search.begin(query.clone(), search.scopes().to_vec());
        assert_eq!(search.finish(job.run(&text)).unwrap(), 1);
        assert_eq!(
            search.edits(&text, 0..0, Replace::All, "X").unwrap()[0].0,
            4..7
        );
    }
}

#[test]
fn undo_separates_scopes_merged_by_a_replacement() {
    let mut query = Query::literal("a");
    query.in_selection = true;
    let mut search = scan("aa aa", query.clone(), vec![0..2, 3..5]);
    let edit = Revision {
        text: Rope::from("axa"),
        edits: vec![crate::Patch {
            old: 1..4,
            new: 1..2,
        }],
        selection: None,
    };
    search.rebase(&edit, true);
    let job = search.begin(query, search.scopes().to_vec());
    assert_eq!(search.finish(job.run(&edit.text)).unwrap(), 2);
    search.rebase(&edit, false);
    assert_eq!(search.scopes(), &[0..2, 3..5]);
    search.discard_redo();
    let branch = Revision {
        text: Rope::from("aab aa"),
        edits: vec![crate::Patch {
            old: 2..2,
            new: 2..3,
        }],
        selection: None,
    };
    search.rebase(&branch, true);
    assert_eq!(search.scopes(), &[0..3, 4..6]);
}
