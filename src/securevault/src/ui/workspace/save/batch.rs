use super::*;
use std::collections::HashSet;
use transaction::{reason, save};

#[derive(Clone, Copy, PartialEq)]
pub(in crate::ui::workspace) enum Closing {
    SaveAll,
    Tab(usize, EntityId),
    Window,
    Quit,
    Update,
}
impl Closing {
    fn terminal(self) -> bool {
        matches!(self, Self::Quit | Self::Update)
    }
}
struct Item {
    owner: WeakEntity<Workspace>,
    id: EntityId,
    generation: u64,
    name: String,
    disk: Disk,
    named: bool,
    row: DocumentRow,
}
use securevault::appearance::app_dialog::DocumentRow;

impl Item {
    fn failed(&self, key: &str, cx: &App) -> DocumentRow {
        let mut row = self.row.clone();
        let color = if matches!(key, "ad_r_cancelled" | "ad_r_not_tried") {
            "muted_foreground"
        } else {
            "danger"
        };
        row.reason = Some((tr(cx, key).into(), palette(cx).color(color)));
        row
    }
}

impl Workspace {
    pub(crate) fn update_owners(cx: &App) -> Vec<EntityId> {
        cx.global::<open::Windows>()
            .0
            .iter()
            .filter_map(|(_, w)| w.upgrade().map(|w| w.entity_id()))
            .collect()
    }
    pub(crate) fn begin_quit(cx: &mut App) {
        let target = cx
            .global::<open::Windows>()
            .0
            .iter()
            .find_map(|(h, v)| v.upgrade().map(|v| (*h, v)));
        if let Some((handle, owner)) = target {
            let _ = handle.update(cx, |_, w, cx| {
                w.activate_window();
                owner.update(cx, |s, cx| s.close_request(Closing::Quit, w, cx))
            });
        } else {
            cx.quit();
        }
    }
    pub(crate) fn begin_update(cx: &mut App) -> bool {
        let target = cx
            .global::<open::Windows>()
            .0
            .iter()
            .find_map(|(h, v)| v.upgrade().map(|v| (*h, v)));
        let Some((handle, owner)) = target else {
            crate::ui::update::finish(cx);
            return true;
        };
        handle
            .update(cx, |_, w, cx| {
                w.activate_window();
                owner.update(cx, |s, cx| s.close_request(Closing::Update, w, cx));
            })
            .is_ok()
    }
    fn close_blocked(&self) -> bool {
        self.modal_open()
            || self.batch
            || self.files.busy
            || self.docs.iter().any(|d| d.alert.pending)
    }

    pub(in crate::ui::workspace) fn close_request(
        &mut self,
        closing: Closing,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (closing == Closing::Quit || (closing == Closing::Window && cx.windows().len() == 1))
            && crate::ui::update::automatic_quit(w, cx)
        {
            return;
        }
        if self.close_blocked() {
            if closing == Closing::Update {
                crate::ui::update::cancelled(cx);
            }
            return;
        }
        self.batch = true;
        let mut owners = vec![cx.weak_entity()];
        if closing.terminal() {
            owners.extend(
                cx.global::<open::Windows>()
                    .0
                    .iter()
                    .filter(|(handle, v)| *handle != w.window_handle() && v.upgrade().is_some())
                    .map(|(_, v)| v.clone()),
            );
        }
        cx.spawn_in(w, async move |weak, cx| {
            let mut held = vec![weak.clone()];
            for owner in owners.iter().skip(1) {
                if !owner
                    .update(cx, |s, _| {
                        if s.close_blocked() {
                            return false;
                        }
                        s.batch = true;
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
                held.push(owner.clone());
            }
            let success = if owners.len() == held.len() {
                process(&held, closing, cx).await.is_some()
            } else {
                false
            };
            if !success && closing == Closing::Update {
                let _ = cx.update(|_, cx| crate::ui::update::cancelled(cx));
            }
            for owner in held {
                let _ = owner.update_in(cx, |s, w, cx| {
                    s.batch = false;
                    s.show_next_notice(w, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }
    fn ordered(&self, closing: Closing, cx: &Context<Self>) -> Vec<Item> {
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        for pane in self.panes.values() {
            for tab in &pane.tabs {
                let d = &self.docs[tab.doc];
                let id = d.editor.entity_id();
                if matches!(closing,Closing::Tab(_,wanted) if id!=wanted)
                    || !seen.insert(id)
                    || !d.needs_save(cx)
                {
                    continue;
                }
                items.push(Item {
                    owner: cx.weak_entity(),
                    id,
                    generation: d.editor.read(cx).generation(),
                    name: self.display_name(tab.doc, cx),
                    disk: d.binding.file.disk(),
                    row: DocumentRow {
                        name: d.name(cx).into(),
                        icon: icons::bytes(d.kind),
                        color: palette(cx).color(d.token),
                        reason: None,
                        directory: d
                            .path
                            .as_deref()
                            .and_then(Path::parent)
                            .map(|dir| {
                                format!("{}{sep}", dir.display(), sep = std::path::MAIN_SEPARATOR)
                            })
                            .unwrap_or_default()
                            .into(),
                    },
                    named: d.path.is_some(),
                });
            }
        }
        items
    }
}
async fn process(
    owners: &[WeakEntity<Workspace>],
    closing: Closing,
    cx: &mut AsyncWindowContext,
) -> Option<()> {
    let mut items = Vec::new();
    for owner in owners {
        owner
            .update(cx, |s, cx| {
                if s.docs
                    .iter()
                    .any(|d| d.alert.busy.is_some() || d.alert.pending)
                {
                    return None;
                }
                items.extend(s.ordered(closing, cx));
                Some(())
            })
            .ok()??;
    }
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(item.id));
    let single = items.len() == 1 && closing != Closing::SaveAll;
    let save_as = single && (!items[0].named || items[0].disk != Disk::Current);
    let discard = if items.is_empty() || closing == Closing::SaveAll {
        false
    } else {
        let prompt = cx
            .update(|_, cx| {
                if single {
                    let first = &items[0];
                    let detail = match first.disk {
                        Disk::Conflict => "p04_dlg_close_m_changed",
                        Disk::Deleted => "p04_dlg_close_m_deleted",
                        _ => "p04_dlg_close_m",
                    };
                    let label = |key| tr(cx, key).replace("{fileName}", &first.name);
                    Prompt {
                        title: label("p04_dlg_close_t"),
                        message: label(detail),
                        kind: Kind::Warning,
                        body: Body::None,
                        buttons: if save_as {
                            &["p04_btn_discard", "save_as", "cancel"]
                        } else {
                            &["p04_btn_discard", "p04_btn_save", "cancel"]
                        },
                        first: 2,
                    }
                } else {
                    Prompt {
                        title: tr(cx, "p04_dlg_many_t")
                            .replace("{count}", &items.len().to_string()),
                        message: tr(
                            cx,
                            if closing.terminal() {
                                "p04_dlg_many_m_quit"
                            } else {
                                "p04_dlg_many_m_window"
                            },
                        )
                        .into(),
                        kind: Kind::Warning,
                        body: Body::Documents(items.iter().map(|i| i.row.clone()).collect()),
                        buttons: &["p04_btn_discard_all", "p04_btn_save_all", "cancel"],
                        first: 2,
                    }
                }
            })
            .ok()?;
        match prompt.ask(&owners[0], cx).await?.0 {
            0 => true,
            1 => false,
            _ => return None,
        }
    };
    if !discard {
        let mut failed = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let op = if save_as {
                Operation::As
            } else {
                Operation::Save
            };
            if let Err(error) = save(&item.owner, item.id, op, !single, cx).await {
                if single {
                    return None;
                }
                failed.push((item, reason(&error)));
                failed.extend(
                    items[index + 1..]
                        .iter()
                        .map(|item| (item, "ad_r_not_tried")),
                );
                break;
            }
            let still_dirty = item
                .owner
                .update(cx, |s, cx| {
                    s.index(item.id).is_some_and(|i| s.docs[i].needs_save(cx))
                })
                .ok()?;
            if still_dirty {
                failed.push((item, "ad_r_unver"));
            }
        }
        if let Some((first, _)) = failed.first() {
            let prompt = cx
                .update(|_, cx| Prompt {
                    body: Body::Documents(
                        failed
                            .iter()
                            .map(|(item, key)| item.failed(key, cx))
                            .collect(),
                    ),
                    ..Prompt::ok(
                        tr(cx, "p04_dlg_report_t").into(),
                        tr(cx, "ad_report_m").into(),
                        Kind::Error,
                    )
                })
                .ok()?;
            prompt.ask(&owners[0], cx).await?;
            let _ = first.owner.update_in(cx, |s, w, _| {
                w.activate_window();
                s.deferred_focus = Some(first.id);
            });
            return None;
        }
    }
    if closing == Closing::SaveAll {
        return Some(());
    }
    for owner in owners {
        owner
            .update(cx, |s, cx| {
                for item in s.ordered(closing, cx) {
                    if !discard
                        || !items.iter().any(|old| {
                            old.id == item.id
                                && old.generation == item.generation
                                && old.disk == item.disk
                        })
                    {
                        return None;
                    }
                }
                Some(())
            })
            .ok()??;
    }
    if closing.terminal()
        && cx
            .update(|_, cx| {
                cx.global::<open::Windows>()
                    .0
                    .iter()
                    .filter(|(_, v)| v.upgrade().is_some())
                    .count()
            })
            .ok()?
            != owners.len()
    {
        return None;
    }
    let failure = cx
        .update(|w, cx| {
            let primary = owners[0].upgrade()?;
            let tab = if let Closing::Tab(p, id) = closing {
                let s = primary.read(cx);
                let doc = s.index(id)?;
                let i = s.panes.get(&p)?.tabs.iter().position(|t| t.doc == doc)?;
                if s.panes
                    .iter()
                    .any(|(&other, pane)| other != p && pane.tabs.iter().any(|t| t.doc == doc))
                {
                    return None;
                }
                Some((p, i))
            } else {
                None
            };
            // 元に戻して保存済みになった文書にも古い下書きがあるため、閉じる全件を確定する。
            // Chốt mọi tài liệu sắp đóng vì bản đã Undo về sạch vẫn có thể còn nháp cũ.
            let mut targets = Vec::new();
            for owner in owners {
                let owner = owner.upgrade()?;
                let state = owner.read(cx);
                for (index, doc) in state.docs.iter().enumerate() {
                    if matches!(closing, Closing::Tab(_, id) if doc.editor.entity_id() != id) {
                        continue;
                    }
                    targets.push((owner.clone(), index, state.display_name(index, cx)));
                }
            }
            let mut batch = targets
                .iter()
                .map(|(owner, i, _)| {
                    owner.update(cx, |s, _| {
                        let binding = &mut s.docs[*i].binding;
                        (std::mem::take(&mut binding.store), binding.file.clone())
                    })
                })
                .collect::<Vec<_>>();
            if let Err((failed, _)) = local::Workspace::discard_all(&mut batch) {
                for ((owner, i, _), (store, _)) in targets.iter().zip(batch) {
                    owner.update(cx, |s, _| {
                        s.docs[*i].binding.store = store;
                    });
                }
                let (owner, index, _) = &targets[failed];
                owner.update(cx, |s, _| {
                    let binding = &mut s.docs[*index].binding;
                    binding.draft_failed = true;
                    binding.retry_draft_at = binding.store.elapsed() + 5;
                });
                return Some(Err((
                    tr(cx, "ad_draft_disc_t").replace("{fileName}", &targets[failed].2),
                    tr(cx, "ad_draft_disc_m").to_owned(),
                )));
            }
            if matches!(closing, Closing::Window | Closing::Quit | Closing::Update) {
                primary.read(cx).save_session(cx);
            }
            match closing {
                Closing::Tab(..) => {
                    let (p, i) = tab?;
                    primary.update(cx, |s, cx| s.finish_tab(p, i, w, cx));
                }
                Closing::Window => w.remove_window(),
                Closing::Quit => cx.quit(),
                Closing::Update => crate::ui::update::finish(cx),
                Closing::SaveAll => unreachable!(),
            }
            Some(Ok(()))
        })
        .ok()??;
    if let Err((title, detail)) = failure {
        Prompt::ok(title, detail, Kind::Warning)
            .ask(&owners[0], cx)
            .await;
        return None;
    }
    Some(())
}
