use super::*;
use std::collections::HashSet;
use transaction::{ask, reason, save};

#[derive(Clone, Copy, PartialEq)]
pub(in crate::ui::workspace) enum Closing {
    SaveAll,
    Tab(usize, EntityId),
    Window,
    Quit,
}
struct Item {
    owner: WeakEntity<Workspace>,
    id: EntityId,
    generation: u64,
    name: String,
    disk: Disk,
    named: bool,
}
impl Workspace {
    pub(in crate::ui::workspace) fn close_request(
        &mut self,
        closing: Closing,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.batch || self.docs.iter().any(|d| d.alert.pending) {
            return;
        }
        self.batch = true;
        let mut owners = vec![cx.weak_entity()];
        if closing == Closing::Quit {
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
                        if s.batch {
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
            if owners.len() == held.len() {
                let _ = process(&held, closing, cx).await;
            }
            for owner in held {
                let _ = owner.update(cx, |s, cx| {
                    s.batch = false;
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
    let single = items.len() == 1 && closing != Closing::SaveAll;
    let save_as = single && (!items[0].named || items[0].disk != Disk::Current);
    let discard = if items.is_empty() || closing == Closing::SaveAll {
        false
    } else {
        let (title, detail, buttons) = cx
            .update(|_, cx| {
                if single {
                    let first = &items[0];
                    let detail = match first.disk {
                        Disk::Conflict => "p04_dlg_close_m_changed",
                        Disk::Deleted => "p04_dlg_close_m_deleted",
                        _ => "p04_dlg_close_m",
                    };
                    let label = |key| tr(cx, key).replace("{fileName}", &first.name);
                    (
                        label("p04_dlg_close_t"),
                        label(detail),
                        [
                            "cancel",
                            if save_as { "save_as" } else { "p04_btn_save" },
                            "p04_btn_discard",
                        ],
                    )
                } else {
                    (
                        tr(cx, "p04_dlg_many_t").replace("{count}", &items.len().to_string()),
                        tr(
                            cx,
                            if closing == Closing::Quit {
                                "p04_dlg_many_m_quit"
                            } else {
                                "p04_dlg_many_m_window"
                            },
                        )
                        .to_owned(),
                        ["cancel", "p04_btn_save_all", "p04_btn_discard_all"],
                    )
                }
            })
            .ok()?;
        match ask(cx, title, detail, &buttons).await? {
            1 => false,
            2 => true,
            _ => return None,
        }
    };
    if !discard {
        let mut failed = Vec::new();
        for item in &items {
            let op = if save_as {
                Operation::As
            } else {
                Operation::Save
            };
            let result = save(&item.owner, item.id, op, !single, cx).await;
            if single && result.is_err() {
                return None;
            }
            let cancelled = matches!(result, Err(Error::Cancelled));
            let still_dirty = item
                .owner
                .update(cx, |s, cx| {
                    s.index(item.id).is_some_and(|i| s.docs[i].needs_save(cx))
                })
                .ok()?;
            if result.is_err() || still_dirty {
                failed.push((
                    item,
                    result
                        .as_ref()
                        .err()
                        .map(reason)
                        .unwrap_or("p04_reason_unver"),
                ));
            }
            if cancelled {
                break;
            }
        }
        if let Some((first, _)) = failed.first() {
            let (title, detail) = cx
                .update(|_, cx| {
                    let list = failed
                        .iter()
                        .map(|(item, key)| tr(cx, key).replace("{fileName}", &item.name))
                        .collect::<Vec<_>>()
                        .join("\n");
                    (
                        tr(cx, "p04_dlg_report_t").to_owned(),
                        tr(cx, "p04_dlg_report_m").replace("{list}", &list),
                    )
                })
                .ok()?;
            ask(cx, title, detail, &["p04_btn_ok"]).await;
            let _ = first.owner.update_in(cx, |s, w, cx| {
                if let Some(i) = s.index(first.id) {
                    w.activate_window();
                    if let Some((&p, j)) = s.panes.iter().find_map(|(p, pane)| {
                        pane.tabs.iter().position(|t| t.doc == i).map(|j| (p, j))
                    }) {
                        s.focused = p;
                        s.panes.get_mut(&p).unwrap().select(j);
                        s.focus_tab(w, cx);
                    }
                }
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
    if closing == Closing::Quit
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
            if discard {
                // 確認後に消えたタブがあっても、他の文書を先に閉じない。
                // Kiểm tra đủ các tab sau xác nhận để không đóng trước tài liệu khác.
                let targets = items
                    .iter()
                    .map(|item| {
                        let owner = item.owner.upgrade()?;
                        let i = owner.read(cx).index(item.id)?;
                        Some((owner, i))
                    })
                    .collect::<Option<Vec<_>>>()?;
                let mut batch = targets
                    .iter()
                    .map(|(owner, i)| {
                        owner.update(cx, |s, _| {
                            let binding = &mut s.docs[*i].binding;
                            (std::mem::take(&mut binding.store), binding.file.clone())
                        })
                    })
                    .collect::<Vec<_>>();
                if let Err((failed, error)) = local::Workspace::discard_all(&mut batch) {
                    let mut report = false;
                    for (index, ((owner, i), (store, _))) in
                        targets.into_iter().zip(batch).enumerate()
                    {
                        owner.update(cx, |s, _| {
                            let binding = &mut s.docs[i].binding;
                            binding.store = store;
                            if index == failed && matches!(error, Error::Io(_)) {
                                report = !binding.draft_failed;
                                binding.draft_failed = true;
                            }
                        });
                    }
                    if !report {
                        return None;
                    }
                    return Some(Err((
                        tr(cx, "p04_draft_failed").replace("{fileName}", &items[failed].name),
                        tr(cx, "p04_draft_detail").to_owned(),
                    )));
                }
            }
            match closing {
                Closing::Tab(..) => {
                    let (p, i) = tab?;
                    primary.update(cx, |s, cx| s.finish_tab(p, i, w, cx));
                }
                Closing::Window => w.remove_window(),
                Closing::Quit => cx.quit(),
                Closing::SaveAll => unreachable!(),
            }
            Some(Ok(()))
        })
        .ok()??;
    if let Err((title, detail)) = failure {
        ask(cx, title, detail, &["p04_btn_ok"]).await;
        return None;
    }
    Some(())
}
