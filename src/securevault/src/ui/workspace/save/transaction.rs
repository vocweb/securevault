use super::*;
use Operation::{As, Auto, Overwrite, Recreate, Reload, Retry, Save};
use std::io::ErrorKind;

impl Operation {
    fn action(self) -> &'static str {
        match self {
            Reload => "reload",
            Overwrite => "overwrite",
            Recreate => "recreate",
            As => "save_as",
            _ => "save",
        }
    }
}

pub(super) async fn ask(
    cx: &mut AsyncWindowContext,
    title: String,
    detail: String,
    keys: &[&str],
) -> Option<usize> {
    let level = match keys {
        ["cancel", "p04_recreate"] => PromptLevel::Info,
        ["retry", "save_as", "cancel"] => PromptLevel::Critical,
        _ => PromptLevel::Warning,
    };
    #[cfg(target_os = "macos")]
    return cx
        .update(|w, cx| macos::alert(w, cx, level, &title, &detail, keys))
        .ok()??
        .await;
    #[cfg(not(target_os = "macos"))]
    cx.update(|w, cx| {
        let buttons = keys
            .iter()
            .map(|key| {
                if *key == "cancel" {
                    PromptButton::cancel(tr(cx, key))
                } else {
                    PromptButton::Other(tr(cx, key).into())
                }
            })
            .collect::<Vec<_>>();
        w.prompt(level, &title, Some(&detail), &buttons, cx)
    })
    .ok()?
    .await
    .ok()
}

fn occupied(s: &Workspace, index: usize, target: &Target, w: &Window, cx: &App) -> bool {
    let path = target.path();
    if config_file()
        .and_then(|p| p.parent().map(|dir| dir.join("drafts")))
        .is_some_and(|dir| path.starts_with(dir))
    {
        return true;
    }
    let owns = |d: &Document| {
        d.id.matches(d.path.as_deref(), path, target.id())
            || d.binding.file.uncertain_path().as_deref() == Some(path)
            || d.binding.reserves(path, target.id())
    };
    s.docs
        .iter()
        .enumerate()
        .any(|(i, d)| i != index && owns(d))
        || cx.global::<open::Windows>().0.iter().any(|(handle, weak)| {
            *handle != w.window_handle()
                && weak
                    .upgrade()
                    .is_some_and(|view| view.read(cx).docs.iter().any(owns))
        })
}

async fn destination(cx: &mut AsyncWindowContext, path: PathBuf) -> Result<Target, Error> {
    cx.background_spawn(async move { Target::read(&path) })
        .await
}

async fn attempt(
    weak: &WeakEntity<Workspace>,
    id: EntityId,
    op: Operation,
    cx: &mut AsyncWindowContext,
) -> Result<(), Error> {
    let (name, path, revision, disk) = weak
        .update_in(cx, |s, _, cx| {
            let i = s.index(id)?;
            let d = &mut s.docs[i];
            d.sync(cx);
            let path = d.path.clone();
            let rev = d.binding.file.revision();
            let disk = d.binding.file.disk();
            Some((s.display_name(i, cx), path, rev, disk))
        })
        .ok()
        .flatten()
        .ok_or(Error::Cancelled)?;
    let mut target = None;
    if op == As {
        let dir = path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_owned)
            .or_else(std::env::home_dir)
            .ok_or(Error::ChooseTarget)?;
        let suggested = path
            .as_ref()
            .and_then(|p| p.file_name()?.to_str())
            .unwrap_or(&name);
        #[cfg(target_os = "macos")]
        let picked = cx
            .update(|w, cx| {
                let key = if disk == Disk::Current {
                    "p04_dlg_saveas_m"
                } else {
                    "p04_dlg_saveas_m_changed"
                };
                macos::save_panel(
                    w,
                    &dir,
                    suggested,
                    &tr(cx, key).replace("{fileName}", &name),
                )
            })
            .ok()
            .flatten()
            .ok_or(Error::Io(ErrorKind::Other))?
            .await
            .ok_or(Error::Cancelled)?;
        #[cfg(not(target_os = "macos"))]
        let picked = cx
            .update(|_, cx| cx.prompt_for_new_path(&dir, Some(suggested)))
            .map_err(|_| Error::Cancelled)?
            .await
            .map_err(|_| Error::Cancelled)?
            .map_err(|_| Error::Io(ErrorKind::Other))?
            .ok_or(Error::Cancelled)?;
        let dest = destination(cx, picked).await?;
        if disk != Disk::Current
            && path.as_deref() == Some(dest.path())
            && weak
                .update_in(cx, |s, _, _| {
                    s.index(id)
                        .is_none_or(|i| s.docs[i].binding.file.disk() != Disk::Current)
                })
                .unwrap_or(true)
        {
            return Err(Error::Occupied);
        }
        if dest.exists() {
            let filename = dest
                .path()
                .file_name()
                .ok_or(Error::ChooseTarget)?
                .to_string_lossy();
            let title = cx
                .update(|_, cx| tr(cx, "p04_dlg_overwrite_t").replace("{fileName}", &filename))
                .map_err(|_| Error::Cancelled)?;
            if ask(
                cx,
                title,
                dest.path().to_string_lossy().into_owned(),
                &["cancel", "p04_overwrite"],
            )
            .await
                != Some(1)
            {
                return Err(Error::Cancelled);
            }
        }
        target = Some(dest);
    } else if matches!(op, Reload | Overwrite | Recreate) {
        if op == Overwrite {
            target = Some(destination(cx, path.clone().ok_or(Error::ChooseTarget)?).await?);
        }
        let action = op.action();
        let (title, detail) = cx
            .update(|_, cx| {
                let title = tr(cx, &format!("p04_dlg_{action}_t")).replace("{fileName}", &name);
                let message = tr(cx, &format!("p04_dlg_{action}_m"));
                let detail = if op == Recreate {
                    let path = path.as_deref().ok_or(Error::ChooseTarget)?;
                    message.replace("{path}", &path.to_string_lossy())
                } else {
                    message.replace("{fileName}", &name)
                };
                Ok::<_, Error>((title, detail))
            })
            .map_err(|_| Error::Cancelled)??;
        if ask(cx, title, detail, &["cancel", &format!("p04_{action}")]).await != Some(1) {
            return Err(Error::Cancelled);
        }
    }
    let retry = op == Retry;
    let reload = op == Reload;
    let mut snapshot = None;
    let task = weak
        .update_in(cx, |s, w, cx| {
            let i = s.index(id).ok_or(Error::Cancelled)?;
            if let Some(dest) = target.as_ref()
                && occupied(s, i, dest, w, cx)
            {
                return Err(Error::Occupied);
            }
            let doc = &mut s.docs[i];
            doc.sync(cx);
            let b = &mut doc.binding;
            if reload && b.file.revision() != revision {
                return Err(Error::Cancelled);
            }
            let root = target
                .as_ref()
                .map(Target::path)
                .or(doc.path.as_deref())
                .and_then(|path| {
                    s.entries
                        .iter()
                        .find(|e| e.expanded.is_some() && path.starts_with(&e.path))
                        .map(|e| e.path.clone())
                });
            doc.alert.pending = false;
            doc.alert.busy = Some(op.action());
            cx.notify();
            b.destination = target.as_ref().map(|t| (t.path().to_owned(), t.id()));
            if retry || reload {
                let mut store = std::mem::take(&mut b.store);
                let file = b.file.clone();
                return Ok(cx.background_spawn(async move {
                    let result = if retry {
                        store.retry(&file)
                    } else {
                        store.reload_revision(&file, revision)
                    };
                    (Some(store), result)
                }));
            }
            let request = match target {
                Some(t) => Request::Confirmed(t),
                None if op == Recreate => Request::Recreate,
                None if op == Auto => Request::Auto,
                _ => Request::Save,
            };
            let job = b.store.prepare_save(&b.file, request)?;
            snapshot = Some((doc.editor.read(cx).snapshot(), b.file.text()));
            b.changed = None;
            Ok(cx.background_spawn(async move { (None, job.run_for_editor(root.as_deref())) }))
        })
        .map_err(|_| Error::Cancelled)??;
    let (store, result) = task.await;
    weak.update_in(cx, |s, w, cx| {
        let i = s.index(id).ok_or(Error::Cancelled)?;
        let d = &mut s.docs[i];
        if let Some(store) = store {
            d.binding.store = store;
        }
        d.reflect(reload && result.is_ok() && !d.binding.file.dirty(), w, cx);
        if result.is_ok() {
            if !reload {
                let saved = d.binding.file.saved_text();
                let current = !d.binding.file.dirty();
                d.eol = match d.binding.file.newline() {
                    local::Newline::CrLf => "crlf",
                    local::Newline::Lf => "lf",
                };
                d.editor.update(cx, |editor, cx| {
                    if let Some((rope, raw)) = snapshot
                        && Arc::ptr_eq(&raw, &saved)
                    {
                        editor.confirm_saved(rope);
                    } else if current && editor.generation() == d.binding.generation {
                        editor.replace_ranges(
                            vec![(0..editor.snapshot().len(), saved.as_ref())],
                            w,
                            cx,
                        );
                        editor.confirm_saved(editor.snapshot());
                        d.binding.generation = editor.generation();
                        d.binding.observed = editor.generation();
                    } else {
                        editor.confirm_saved(saved.as_ref().into());
                    }
                });
            }
            d.autosave_failed = false;
            if op != Auto && s.current().doc == i {
                s.focus_tab(w, cx);
            }
        }
        result
    })
    .map_err(|_| Error::Cancelled)?
}

pub(super) fn reason(error: &Error) -> &'static str {
    match error {
        Error::Blocked(Disk::Deleted) => "p04_reason_deleted",
        Error::Blocked(Disk::Conflict) => "p04_reason_conflict",
        Error::Io(ErrorKind::StorageFull) => "p04_reason_full",
        Error::Io(ErrorKind::PermissionDenied) => "p04_reason_perm",
        Error::Occupied => "p04_reason_occupied",
        Error::Encode => "p04_reason_encode",
        Error::Io(_) => "p04_reason_io",
        _ => "p04_reason_unver",
    }
}

pub(super) async fn save(
    weak: &WeakEntity<Workspace>,
    id: EntityId,
    mut op: Operation,
    batch: bool,
    cx: &mut AsyncWindowContext,
) -> Result<(), Error> {
    loop {
        let requested = weak
            .update_in(cx, |s, _, cx| {
                let i = s.index(id).ok_or(Error::Cancelled)?;
                let doc = &mut s.docs[i];
                if doc.alert.busy.is_some() || doc.alert.pending {
                    return Err(Error::Dirty);
                }
                let disk = doc.binding.file.disk();
                if matches!(op, Save | Auto) && matches!(disk, Disk::Conflict | Disk::Deleted) {
                    doc.alert.note = Some("p04_note_blocked");
                    cx.notify();
                    return Err(Error::Blocked(disk));
                }
                if op == Save {
                    if disk == Disk::Uncertain {
                        op = Retry;
                    } else if doc.path.is_none() {
                        op = As;
                    }
                }
                if (matches!(op, Reload | Overwrite) && disk != Disk::Conflict)
                    || (op == Recreate && disk != Disk::Deleted)
                {
                    return Err(Error::Cancelled);
                }
                doc.binding.epoch += 1;
                doc.alert.pending = matches!(op, As | Reload | Overwrite | Recreate);
                doc.alert.busy = (!doc.alert.pending).then_some(op.action());
                cx.notify();
                Ok(())
            })
            .map_err(|_| Error::Cancelled)?;
        requested?;
        let result = attempt(weak, id, op, cx).await;
        let alert = weak
            .update_in(cx, |s, w, cx| {
                let i = s.index(id)?;
                let name = s.display_name(i, cx);
                let d = &mut s.docs[i];
                let attempted = d.binding.destination.take().map(|(path, _)| path);
                d.alert.pending = false;
                d.alert.busy = None;
                d.reflect(false, w, cx);
                let Err(err) = &result else { return None };
                if matches!(err, Error::Blocked(_)) && d.alert.disk.is_some() {
                    d.alert.note = Some(match op {
                        Overwrite => "p04_note_again",
                        Recreate => "p04_note_exists",
                        _ => "p04_note_blocked",
                    });
                    return None;
                }
                if d.alert.disk.is_some() && !matches!(err, Error::Cancelled) {
                    d.alert.note = Some("p04_note_failed");
                }
                if matches!(err, Error::Cancelled) || batch || (op == Auto && d.autosave_failed) {
                    return None;
                }
                if op == Auto {
                    d.autosave_failed = true;
                }
                d.alert.pending = true;
                let dest = attempted
                    .as_ref()
                    .or(d.path.as_ref())
                    .and_then(|p| p.parent())
                    .unwrap_or(Path::new(""));
                let (title, detail) = match err {
                    Error::Io(ErrorKind::StorageFull) => ("p04_dlg_err_t", "p04_dlg_err_full_m"),
                    Error::Io(ErrorKind::PermissionDenied) => {
                        ("p04_dlg_err_t", "p04_dlg_err_perm_m")
                    }
                    Error::AfterReplace(..) | Error::Blocked(Disk::Uncertain) => {
                        ("p04_dlg_err_unver_t", "p04_dlg_err_unver_m")
                    }
                    Error::Occupied => ("p04_dlg_err_t", "p04_err_occupied"),
                    Error::Encode => ("p04_dlg_err_t", "p04_err_encode"),
                    _ => ("p04_dlg_err_t", "p04_err_io"),
                };
                let label = |k| {
                    tr(cx, k)
                        .replace("{fileName}", &name)
                        .replace("{folder}", &dest.to_string_lossy())
                        .replace("{volume}", &dest.to_string_lossy())
                };
                Some((label(title), label(detail)))
            })
            .ok()
            .flatten();
        let Some((title, detail)) = alert else {
            return result;
        };
        let answer = ask(cx, title, detail, &["retry", "save_as", "cancel"]).await;
        let uncertain = weak
            .update_in(cx, |s, _, cx| {
                let i = s.index(id)?;
                let d = &mut s.docs[i];
                d.alert.pending = false;
                cx.notify();
                Some(d.binding.file.disk() == Disk::Uncertain)
            })
            .ok()
            .flatten()
            .ok_or(Error::Cancelled)?;
        op = match answer {
            Some(0) if uncertain => Retry,
            Some(0) if op == Auto => Save,
            Some(0) => op,
            Some(1) => As,
            _ => return result,
        };
    }
}
