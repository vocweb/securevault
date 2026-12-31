use super::*;
use gpui_kit::component::input::Rope;
impl Workspace {
    pub(crate) fn recover_drafts(
        &mut self,
        resume: bool,
        first: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dir) = config_file().and_then(|p| p.parent().map(|p| p.join("drafts"))) else {
            return;
        };
        let resume = resume && prefs(cx).editor.restore_on_startup;
        let scan = cx.background_spawn(async move {
            let drafts = if first {
                local::scan_drafts(&dir)?
            } else {
                Vec::new()
            };
            let session = (first && resume).then(session::Session::load).flatten();
            Ok::<_, Error>((drafts, session))
        });
        cx.spawn_in(w, async move |weak, cx| {
            let drafts = match scan.await {
                Ok((drafts, session)) => {
                    if let Some(session) = session {
                        let _ = weak.update_in(cx, |s, w, cx| s.resume_session(session, w, cx));
                    }
                    drafts
                }
                Err(error) => vec![Err(error)],
            };
            for item in drafts {
                let Ok(draft) = item else {
                    failure(&weak, None, cx).await;
                    continue;
                };
                let Some((name, prompt)) = weak
                    .update(cx, |s, cx| {
                        let name = draft
                            .path()
                            .and_then(Path::file_name)
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| {
                                tr(cx, "untitled").replace("{number}", &s.next.to_string())
                            });
                        let prompt = Prompt {
                            title: tr(cx, "draft_restore_t").replace("{fileName}", &name),
                            message: tr(cx, "draft_restore_m").into(),
                            kind: Kind::Warning,
                            body: draft
                                .path()
                                .map_or(Body::None, |p| Body::Path("ad_location", p.to_owned())),
                            buttons: &["cancel", "p04_btn_discard", "draft_restore"],
                            first: 0,
                        };
                        (name, prompt)
                    })
                    .ok()
                else {
                    return;
                };
                match prompt.ask_with_default(0, &weak, cx).await {
                    Some((1, _)) => {
                        if cx
                            .background_spawn(async move { draft.discard() })
                            .await
                            .is_err()
                        {
                            failure(&weak, Some(name), cx).await;
                        }
                    }
                    Some((2, _)) => {
                        let result = cx
                            .background_spawn(async move {
                                let mut store = local::Workspace::default();
                                let file = store.restore(&draft)?;
                                Ok::<_, Error>((store, file, draft))
                            })
                            .await;
                        let installed = weak.update_in(cx, |s, w, cx| {
                            result.is_ok_and(|(store, file, draft)| {
                                s.install_draft(store, file, &draft, w, cx)
                            })
                        });
                        if matches!(installed, Ok(false)) {
                            failure(&weak, None, cx).await;
                        }
                    }
                    Some(_) => (),
                    None => return,
                }
            }
        })
        .detach();
    }

    fn install_draft(
        &mut self,
        store: local::Workspace,
        file: local::Pane,
        draft: &local::Draft,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let path = file.path();
        let id = file.id();
        let existing = path.as_deref().and_then(|p| self.document_index(p, id));
        let replace = existing.or_else(|| {
            (self.docs.len() == 1
                && self.docs[0].path.is_none()
                && self.docs[0].editor.read(cx).generation() == 0)
                .then_some(0)
        });
        let mut views = Vec::new();
        if let Some(index) = replace {
            let d = &self.docs[index];
            if !d.needs_save(cx)
                && d.alert.busy.is_none()
                && !d.alert.pending
                && d.path.as_ref() == path.as_ref().filter(|_| existing.is_some())
            {
                for (&pane, group) in &self.panes {
                    if let Some(tab) = group.tabs.iter().position(|tab| tab.doc == index) {
                        views.push((pane, tab));
                    }
                }
            }
            if existing.is_some() && views.is_empty() {
                return false;
            }
        }
        if self.batch
            || path.as_ref().is_some_and(|p| {
                cx.global::<open::Windows>().0.iter().any(|(handle, weak)| {
                    *handle != w.window_handle()
                        && weak
                            .upgrade()
                            .is_some_and(|other| other.read(cx).document_index(p, id).is_some())
                })
            })
        {
            return false;
        }
        let saved = file.saved_text();
        let loaded = Loaded {
            text: file.text().to_string(),
            id,
            binding: Binding::new(store, file),
        };
        // 復元した文書を元のペインだけに配置し、最後に操作中のペインへ戻す。
        // Chỉ đặt bản khôi phục vào các khung cũ và trở lại khung đang dùng sau cùng.
        if let Some(i) = views.iter().position(|&(pane, _)| pane == self.focused) {
            let last = views.len() - 1;
            views.swap(i, last);
        }
        if let Some(&(pane, _)) = views.first() {
            self.focused = pane;
        }
        self.add(path, loaded, false, w, cx);
        let doc = self.docs.last_mut().unwrap();
        doc.editor.update(cx, |editor, _| {
            editor.confirm_saved(Rope::from(saved.as_ref()))
        });
        doc.pinned = true;
        doc.syntax_override = SYNTAX_NAMES
            .iter()
            .copied()
            .find(|&s| s == draft.language());
        doc.refresh_syntax(w, cx);
        doc.reflect(false, w, cx);
        let restored = self.docs.len() - 1;
        for (pane, tab) in views {
            if pane != self.focused {
                self.activate(restored, pane, false, w, cx);
            }
            let group = self.panes.get_mut(&pane).unwrap();
            let added = group.selected;
            group.tabs.swap(tab, added);
            group.select(tab);
            self.finish_tab(pane, added, w, cx);
        }
        self.show_settings_warnings(w, cx);
        true
    }
}

async fn failure(
    weak: &WeakEntity<Workspace>,
    discard: Option<String>,
    cx: &mut AsyncWindowContext,
) {
    let Ok(prompt) = cx.update(|_, cx| {
        let (title, message) = match discard {
            Some(name) => (
                tr(cx, "ad_draft_disc_t").replace("{fileName}", &name),
                "draft_discard_m",
            ),
            None => (tr(cx, "draft_read_t").to_owned(), "draft_read_m"),
        };
        Prompt::ok(title, tr(cx, message).into(), Kind::Error)
    }) else {
        return;
    };
    prompt.ask(weak, cx).await;
}
