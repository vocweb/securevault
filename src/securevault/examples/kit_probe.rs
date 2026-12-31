use gpui_kit::component::RopeExt;
use gpui_kit::component::input::{FoldRange, Redo, Undo};
use gpui_kit::*;
use securevault::SplitEditor;
use securevault::search::{Direction, Query, Replace, SearchError};
use std::time::Duration;

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn delayed_save(snapshot: &str, edit: impl FnOnce()) {
    use securevault::local::{Request, Stage, Workspace};
    #[cfg(unix)]
    use std::os::unix::fs::DirBuilderExt;
    use std::{fs, sync::mpsc, thread};

    let dir = std::env::temp_dir().join(format!("kit-save-{}", std::process::id()));
    #[cfg(unix)]
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    #[cfg(windows)]
    fs::create_dir(&dir).unwrap();
    let path = dir.join("sample.txt");
    // 改行形式を固定し、OS の既定値ではなく保存中の revision を検証する。
    // Cố định newline để kiểm revision đang lưu, không phụ thuộc mặc định của OS.
    fs::write(&path, "old\n").unwrap();
    let mut workspace = Workspace::default();
    let pane = workspace.open(&path).unwrap();
    pane.edit(snapshot);
    thread::scope(|scope| {
        let (ready, waiting) = mpsc::channel();
        let (resume, paused) = mpsc::channel();
        let worker = scope.spawn(move || {
            workspace.save_with(&pane, Request::Save, |stage| {
                if stage == Stage::BeforeReplace {
                    ready.send(()).unwrap();
                    paused.recv_timeout(Duration::from_secs(3)).unwrap();
                }
                Ok(())
            })
        });
        waiting.recv_timeout(Duration::from_secs(3)).unwrap();
        edit();
        assert_eq!(fs::read(&path).unwrap(), b"old\n");
        resume.send(()).unwrap();
        worker.join().unwrap().unwrap();
    });
    assert_eq!(fs::read(&path).unwrap(), snapshot.as_bytes());
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

fn main() {
    application().with_assets(assets::Assets).run(|cx| {
        init(cx);
        let original = format!("日本語 e\u{301} \u{1f9ea}\n{}", "one two one\n".repeat(150));
        let dir = std::env::temp_dir().join(format!("kit-open-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("日本語");
        std::fs::write(&path, &original).unwrap();
        let pending = open_window(WindowOptions::default(), cx, move |window, cx| {
            use securevault::editor::{OpenMode, Tabs};
            let mut tabs = Tabs::default();
            let first = tabs.open(0, &path, OpenMode::Regular, |file| {
                let text = std::fs::read_to_string(file)?;
                Ok(cx.new(|cx| SplitEditor::new(text, window, cx)))
            }).unwrap();
            let second = tabs.open(1, &path, OpenMode::Regular, |_| unreachable!()).unwrap();
            assert_eq!(tabs.text(first).entity_id(), tabs.text(second).entity_id());
            std::fs::remove_file(path).unwrap();
            std::fs::remove_dir(dir).unwrap();
            tabs.text(second).clone()
        });
        cx.spawn(async move |cx| {
            let executor = cx.background_executor().clone();
            let frame = || executor.timer(Duration::from_millis(200));
            let (window, view) = pending.await.unwrap();
            let (left, right) = cx.update(|cx| {
                let editor = view.read(cx);
                (editor.pane(0).clone(), editor.pane(1).clone())
            });
            frame().await;
            let start = original.find("one").unwrap();
            window.update(cx, |_, w, cx| {
                right.update(cx, |s, cx| {
                    s.set_selected_range(start..start + 3, cx);
                    s.set_scroll_y_f64(-240., cx);
                });
                left.update(cx, |s, cx| {
                    s.focus(w, cx);
                    s.set_selected_range(0..0, cx);
                    s.replace_and_mark_text_in_range(None, "Vie", None, w, cx);
                    s.replace_and_mark_text_in_range(None, "", None, w, cx);
                    s.unmark_text(w, cx);
                });
            }).unwrap();
            frame().await;
            cx.update(|cx| {
                assert!(!view.read(cx).dirty());
                assert_eq!(right.read(cx).selected_value().as_ref(), "one");
                assert_ne!(left.read(cx).scroll_offset(), right.read(cx).scroll_offset());
            });
            window.update(cx, |_, w, cx| {
                left.update(cx, |s, cx| {
                    s.replace_and_mark_text_in_range(None, "Vie", None, w, cx);
                    s.replace_and_mark_text_in_range(None, "Việt", None, w, cx);
                    s.unmark_text(w, cx);
                });
            }).unwrap();
            let check = |text: &str, dirty: bool| cx.update(|cx| {
                for pane in [&left, &right] {
                    assert_eq!(pane.read(cx).value().as_ref(), text);
                }
                assert_eq!(view.read(cx).dirty(), dirty);
            });
            let composed = format!("Việt{original}");
            check(&composed, true);
            cx.update(|cx| assert_eq!(right.read(cx).selected_value().as_ref(), "one"));
            cx.update(|cx| window.update(cx, |_, w, cx| right.update(cx, |s, cx| s.focus(w, cx))).unwrap());
            frame().await;
            let dispatch = |action: Box<dyn Action>| cx.update(|cx| {
                window.update(cx, |_, w, cx| w.dispatch_action(action, cx)).unwrap();
            });
            cx.update(|cx| view.update(cx, |s, cx| {
                s.apply_palette(securevault::appearance::Appearance::default().palette(false), cx)
            }));
            let find = |query| cx.update(|cx| view.update(cx, |s, cx| s.find(1, query, cx)));
            let navigate = |direction| cx.update(|cx| view.update(cx, |s, cx| s.find_match(1, direction, cx)));
            let replace = |mode, replacement: &str| cx.update(|cx| window.update(cx, |_, w, cx| {
                view.update(cx, |s, cx| s.replace_matches(1, mode, replacement, w, cx))
            }).unwrap());
            assert_eq!(find(Query::regex("(?<=Việt)(日本語)")).await.unwrap(), 1);
            assert_eq!(replace(Replace::All, "$1Đ").unwrap(), 1);
            check(&composed.replacen("日本語", "日本語Đ", 1), true);
            dispatch(Box::new(Undo));
            check(&composed, true);
            cx.update(|cx| {
                assert_eq!(right.read(cx).selected_value().as_ref(), "one");
                assert_ne!(left.read(cx).scroll_offset(), right.read(cx).scroll_offset());
            });
            println!("OK: same file, composition, Unicode capture, shared undo and independent views");
            dispatch(Box::new(Undo));
            check(&original, false);
            dispatch(Box::new(Redo));
            check(&composed, true);
            dispatch(Box::new(Undo));
            dispatch(Box::new(Undo));
            check(&original, false);
            println!("OK: composition, cancel, Unicode, independent selection/scroll, cross-pane undo/redo");
            let selections = vec![(start..start+3, false), (start+8..start+11, true)];
            cx.update(|cx| {
                left.update(cx, |s, cx| s.set_selected_range(start+4..start+7, cx));
                right.update(cx, |s, cx| s.set_selections(selections.clone(), cx));
            });
            cx.update(|cx| window.update(cx, |_, w, cx| {
                right.update(cx, |s, cx| s.replace_text_in_range(None, "ba", w, cx));
            }).unwrap());
            check(&original.replacen("one", "ba", 2), true);
            cx.update(|cx| assert_eq!(left.read(cx).selected_value().as_ref(), "two"));
            dispatch(Box::new(Undo));
            check(&original, false);
            cx.update(|cx| assert_eq!(left.read(cx).selected_value().as_ref(), "two"));
            cx.update(|cx| assert_eq!(right.read(cx).selections(), selections));
            assert_eq!(find(Query::regex("(one)")).await.unwrap(), 300);
            assert_eq!(replace(Replace::All, "ba").unwrap(), 300);
            let check_between = || cx.update(|cx| assert_eq!(left.read(cx).selected_value().as_ref(), "two"));
            check(&original.replace("one","ba"), true);
            check_between();
            dispatch(Box::new(Undo));
            check(&original, false);
            check_between();
            dispatch(Box::new(Redo));
            check(&original.replace("one","ba"), true);
            check_between();
            dispatch(Box::new(Undo));
            check(&original, false);
            assert_eq!(find(Query::literal("one")).await.unwrap(), 300);
            assert_eq!(replace(Replace::All, "một").unwrap(), 300);
            check(&original.replace("one", "một"), true);
            check_between();
            dispatch(Box::new(Undo));
            check(&original, false);
            println!("OK: multiple selections, replace all, shared undo to saved revision");
            cx.update(|cx| right.update(cx, |s, cx| s.set_selected_range(start..start+7, cx)));
            let mut scoped = Query::literal("one");
            scoped.in_selection = true;
            scoped.whole_word = true;
            scoped.match_case = true;
            assert_eq!(find(scoped.clone()).await.unwrap(), 1);
            assert_eq!(navigate(Direction::Next).unwrap(), Some(start..start+3));
            check(&original, false);
            cx.update(|cx| right.update(cx, |s, cx| s.set_selected_range(start..start+7, cx)));
            for query in [Query::regex(""), Query::literal("none")] {
                assert_eq!(find(query).await.unwrap(), 0);
                assert_eq!(navigate(Direction::Previous).unwrap(), None);
                assert_eq!(replace(Replace::All, "x").unwrap(), 0);
            }
            assert_eq!(find(Query::literal("one")).await.unwrap(), 300);
            assert!(matches!(find(Query::regex("[")).await, Err(SearchError::Regex(_))));
            assert!(replace(Replace::All, "x").is_err());
            let mut expensive = Query::regex("one|(t+w+)+(?>z)");
            expensive.backtrack_limit = 1;
            assert!(matches!(find(expensive).await,
                Err(SearchError::Regex(fancy_regex::Error::RuntimeError(fancy_regex::RuntimeError::BacktrackLimitExceeded)))
            ));
            assert!(replace(Replace::Next, "x").is_err());
            check(&original, false);
            cx.update(|cx| assert_eq!(right.read(cx).selected_value().as_ref(), "one two"));
            assert_eq!(find(Query::regex("(?<=one )(two)(?= one)")).await.unwrap(), 150);
            assert_eq!(replace(Replace::All, "$1Việt").unwrap(), 150);
            check(&original.replace("two", "twoViệt"), true);
            dispatch(Box::new(Undo));
            check(&original, false);
            assert!(matches!(replace(Replace::All, "x"), Err(SearchError::Stale)));
            assert_eq!(find(Query { regex: true, text: "(one)".into(), ..scoped }).await.unwrap(), 1);
            assert_eq!(replace(Replace::All, "$$1:$1日").unwrap(), 1);
            check(&original.replacen("one", "$1:one日", 1), true);
            dispatch(Box::new(Undo));
            check(&original, false);
            println!("OK: lookaround, capture, Unicode, selection scope, invalid query and resource limit");
            cx.update(|cx| right.update(cx, |s, cx| s.set_selected_range(start..start, cx)));
            assert_eq!(find(Query::literal("one")).await.unwrap(), 300);
            assert_eq!(navigate(Direction::Next).unwrap(), Some(start..start+3));
            assert_eq!(navigate(Direction::Next).unwrap(), Some(start+8..start+11));
            assert_eq!(navigate(Direction::Previous).unwrap(), Some(start..start+3));
            assert_eq!(replace(Replace::Next, "").unwrap(), 1);
            check(&original.replacen("one", "", 1), true);
            dispatch(Box::new(Undo));
            check(&original, false);
            cx.update(|cx| assert_eq!(right.read(cx).selected_range(), start..start+3));
            dispatch(Box::new(Redo));
            check(&original.replacen("one", "", 1), true);
            dispatch(Box::new(Undo));
            check(&original, false);
            assert_eq!(find(Query::literal("two")).await.unwrap(), 150);
            assert_eq!(replace(Replace::All, "").unwrap(), 150);
            check(&original.replace("two", ""), true);
            dispatch(Box::new(Undo));
            check(&original, false);
            cx.update(|cx| right.update(cx, |s, cx| s.set_selected_range(start..start+7, cx)));
            let split = |source| cx.update(|cx| window.update(cx, |_, w, cx| {
                view.update(cx, |editor, cx| {
                    let index = editor.add_view(source, w, cx);
                    (index, editor.pane(index).clone())
                })
            }).unwrap());
            let (middle, removed) = split(1);
            let (last, tail) = split(middle);
            cx.update(|cx| {
                assert_eq!(tail.read(cx).selected_range(), start..start+7);
                removed.update(cx, |s, cx| s.set_selected_range(start..start+3, cx));
                assert_eq!(right.read(cx).selected_range(), start..start+7);
                assert_eq!(tail.read(cx).selected_range(), start..start+7);
            });
            let mut scoped = Query::literal("two");
            scoped.in_selection = true;
            let hits = cx.update(|cx| view.update(cx, |s, cx| s.find(last, scoped.clone(), cx)));
            assert_eq!(hits.await.unwrap(), 1);
            cx.update(|cx| window.update(cx, |_, w, cx| {
                tail.update(cx, |state, cx| {
                    state.set_folding(true, w, cx);
                    state.apply_highlighter_fold_candidates(
                        vec![FoldRange::new(0, 3), FoldRange::new(5, 8)], cx,
                    );
                    assert!(state.set_folded(0, true, cx));
                    assert!(state.set_folded(5, true, cx));
                });
            }).unwrap());
            cx.update(|cx| view.update(cx, |s, cx| {
                assert_eq!(s.find_match(last, Direction::Next, cx).unwrap(), Some(start+4..start+7));
                tail.update(cx, |state, cx| {
                    assert_eq!(state.selected_value().as_ref(), "two");
                    assert!(!state.unfold_at(state.cursor_position(), cx));
                    let other = state.text().offset_to_position(start + 5 * "one two one\n".len());
                    assert!(state.unfold_at(other, cx));
                });
            }));
            assert_eq!(find(Query::literal("one")).await.unwrap(), 300);
            cx.update(|cx| window.update(cx, |_, w, cx| {
                removed.update(cx, |s, cx| s.replace_text_in_range(None, "ba", w, cx));
            }).unwrap());
            let changed = original.replacen("one", "ba", 1);
            check(&changed, true);
            cx.update(|cx| {
                let editor = view.read(cx);
                assert_eq!(tail.read(cx).value().as_ref(), changed);
                assert_eq!(tail.read(cx).selected_value().as_ref(), "two");
                assert_eq!(editor.search(last).scopes(), std::slice::from_ref(&(start..start+6)));
                assert!(matches!(editor.search(last).matches(), Err(SearchError::Stale)));
                assert!(matches!(editor.search(1).matches(), Err(SearchError::Stale)));
            });
            let pending = cx.update(|cx| view.update(cx, |editor, cx| {
                let pending = editor.find(middle, Query::literal("ba"), cx);
                editor.remove_view(middle, cx);
                assert_eq!(editor.pane(last).entity_id(), tail.entity_id());
                assert_eq!(editor.views().map(|(i, _)| i).collect::<Vec<_>>(), [0, 1, last]);
                pending
            }));
            dispatch(Box::new(Undo));
            check(&original, false);
            cx.update(|cx| {
                assert_eq!(tail.read(cx).value().as_ref(), original);
                assert_eq!(view.read(cx).search(last).scopes(), std::slice::from_ref(&(start..start+7)));
            });
            let (reused, fresh) = split(last);
            assert_eq!(reused, middle);
            assert_ne!(fresh.entity_id(), removed.entity_id());
            assert!(matches!(pending.await, Err(SearchError::Stale)));
            cx.update(|cx| window.update(cx, |_, w, cx| {
                removed.update(cx, |s, cx| s.replace_text_in_range(None, "obsolete", w, cx));
            }).unwrap());
            check(&original, false);
            dispatch(Box::new(Redo));
            check(&changed, true);
            cx.update(|cx| {
                assert_eq!(fresh.read(cx).value().as_ref(), changed);
                assert_eq!(fresh.read(cx).selected_value().as_ref(), "two");
                assert!(view.read(cx).search(reused).matches().unwrap().is_empty());
            });
            scoped.text = "ba".into();
            for text in ["t", "tw", "two"] {
                let hits = cx.update(|cx| view.update(cx, |s, cx| {
                    s.find(reused, Query::literal(text), cx)
                }));
                assert_eq!(hits.await.unwrap(), 150);
            }
            cx.update(|cx| {
                let mut history = view.read(cx).search(reused).history();
                assert_eq!(history.next().unwrap().text, "two");
                assert!(history.next().is_none());
            });
            let hits = cx.update(|cx| view.update(cx, |s, cx| {
                let scopes = s.search(last).scopes().to_vec();
                s.find_scoped(last, scoped, scopes, cx)
            }));
            assert_eq!(hits.await.unwrap(), 1);
            cx.update(|cx| window.update(cx, |_, w, cx| {
                view.update(cx, |s, cx| {
                    assert_eq!(s.replace_matches(last, Replace::All, "một", w, cx).unwrap(), 1);
                    assert_eq!(s.search(last).scopes(), std::slice::from_ref(&(start..start+9)));
                });
            }).unwrap());
            check(&original.replacen("one", "một", 1), true);
            dispatch(Box::new(Undo));
            dispatch(Box::new(Undo));
            check(&original, false);
            cx.update(|cx| view.update(cx, |s, cx| {
                s.remove_view(reused, cx);
                s.remove_view(last, cx);
            }));
            println!("OK: nested views, scoped search, release, slot reuse and shared undo/redo");
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            {
                let type_at_start = |text: &str| cx.update(|cx| window.update(cx, |_, w, cx| {
                    left.update(cx, |s, cx| {
                        s.set_selected_range(0..0, cx);
                        s.replace_text_in_range(None, text, w, cx);
                    });
                }).unwrap());
                type_at_start("N\n");
                let saved = cx.update(|cx| view.read(cx).snapshot());
                check(&format!("N\n{original}"), true);
                let newer = format!("N+1\nN\n{original}");
                delayed_save(&saved.to_string(), || {
                    type_at_start("N+1\n");
                    check(&newer, true);
                });
                cx.update(|cx| view.update(cx, |editor, _| editor.confirm_saved(saved)));
                check(&newer, true);
                dispatch(Box::new(Undo));
                check(&format!("N\n{original}"), false);
                dispatch(Box::new(Redo));
                check(&newer, true);
                println!("OK: disk N, both panes N+1 dirty, undo clean, redo dirty");
            }
            cx.update(|cx| view.update(cx, |s, cx| {
                s.remove_view(0, cx);
                s.remove_view(1, cx);
                assert_eq!(s.panes(), vec![right.clone()]);
                assert_eq!(s.pane(1).read(cx).text(), &s.snapshot());
            }));
            cx.update(|cx| cx.quit());
        }).detach();
    });
}
