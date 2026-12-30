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

fn target_label(path: &Path) -> String {
    let short = path
        .parent()
        .and_then(Path::parent)
        .and_then(|dir| path.strip_prefix(dir).ok())
        .unwrap_or(path);
    short.to_string_lossy().into_owned()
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
    chosen: &mut Option<PathBuf>,
    #[cfg(target_os = "macos")] confirmed: &mut Option<macos::Version>,
    cx: &mut AsyncWindowContext,
) -> Result<(), Error> {
    let (name, path, revision, _disk) = weak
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
        let changed = chosen.is_some();
        if !changed {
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
            let (picked, version) = cx
                .update(|w, cx| {
                    let key = if _disk == Disk::Current {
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
            #[cfg(target_os = "macos")]
            {
                *confirmed = Some(version);
            }
            #[cfg(not(target_os = "macos"))]
            let picked = cx
                .update(|_, cx| cx.prompt_for_new_path(&dir, Some(suggested)))
                .map_err(|_| Error::Cancelled)?
                .await
                .map_err(|_| Error::Cancelled)?
                .map_err(|_| Error::Io(ErrorKind::Other))?
                .ok_or(Error::Cancelled)?;
            *chosen = Some(picked);
        }
        let picked = chosen.as_ref().ok_or(Error::ChooseTarget)?;
        #[cfg(target_os = "macos")]
        let (dest, changed) = {
            let path = picked.clone();
            let confirmed = confirmed.ok_or(Error::Cancelled)?;
            cx.background_spawn(async move {
                // ファイルが消えても、確認した親ディレクトリ以外には保存しない。
                // Dù tệp biến mất, không ghi vào thư mục khác với thư mục đã chọn.
                let inspect = || {
                    macos::Version::read(&path)
                        .filter(|v| v.parent == confirmed.parent)
                        .ok_or(Error::Io(ErrorKind::Other))
                };
                let before = inspect()?;
                let target = Target::read(&path)?;
                let after = inspect()?;
                if !target.exists() && (confirmed.file.is_some() || changed) {
                    return Err(Error::Io(ErrorKind::NotFound));
                }
                let changed = changed || before != confirmed || after != confirmed;
                Ok::<_, Error>((target, changed))
            })
            .await?
        };
        #[cfg(not(target_os = "macos"))]
        let dest = destination(cx, picked.clone()).await?;
        let (same, busy) = weak
            .update_in(cx, |s, w, cx| {
                let i = s.index(id)?;
                let doc = &s.docs[i];
                let same = doc.binding.file.disk() != Disk::Current
                    && doc.id.matches(doc.path.as_deref(), dest.path(), dest.id());
                Some((same, occupied(s, i, &dest, w, cx)))
            })
            .ok()
            .flatten()
            .ok_or(Error::Cancelled)?;
        if same {
            let prompt = cx
                .update(|_, cx| Prompt {
                    body: Body::Path("ad_target", picked.clone()),
                    ..Prompt::ok(
                        tr(cx, "ad_sar_self_t").replace("{fileName}", &name),
                        tr(cx, "ad_sar_self_m").into(),
                        Kind::Warning,
                    )
                })
                .map_err(|_| Error::Cancelled)?;
            prompt.ask(weak, cx).await;
            return Err(Error::Cancelled);
        }
        if busy {
            return Err(Error::Occupied);
        }
        // macOS は既存ファイルの置換を確認済みなので、変更後のみ再確認する。
        // macOS đã xác nhận thay tệp có sẵn, chỉ hỏi lại khi đích đổi.
        if dest.exists() && (changed || !cfg!(target_os = "macos")) {
            let prompt = cx
                .update(|_, cx| Prompt {
                    title: tr(cx, "ad_sar_t").replace("{target}", &target_label(picked)),
                    message: tr(
                        cx,
                        if changed {
                            "ad_sar_m_changed"
                        } else {
                            "ad_sar_m"
                        },
                    )
                    .into(),
                    kind: Kind::Warning,
                    body: Body::Path("ad_target", picked.clone()),
                    buttons: &["p04_overwrite", "cancel"],
                    first: 1,
                })
                .map_err(|_| Error::Cancelled)?;
            if !matches!(prompt.ask(weak, cx).await, Some((0, _))) {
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
        let (buttons, kind, body): (&'static [&'static str], _, _) = match op {
            Recreate => (
                &["p04_recreate", "cancel"],
                Kind::Recreate,
                Body::Path("ad_location", path.clone().ok_or(Error::ChooseTarget)?),
            ),
            Reload => (&["p04_reload", "cancel"], Kind::Warning, Body::None),
            _ => (&["p04_overwrite", "cancel"], Kind::Warning, Body::None),
        };
        let prompt = Prompt {
            title,
            message: detail,
            kind,
            body,
            buttons,
            first: 1,
        };
        if !matches!(prompt.ask(weak, cx).await, Some((0, _))) {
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
            let root = s.settings_root(
                target
                    .as_ref()
                    .map(Target::path)
                    .or(s.docs[i].path.as_deref()),
            );
            let doc = &mut s.docs[i];
            doc.sync(cx);
            let b = &mut doc.binding;
            if reload && b.file.revision() != revision {
                return Err(Error::Cancelled);
            }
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
                    (Some(store), result.map(|()| Vec::new()))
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
            let user = config_file().map(|f| f.with_file_name("settings.json"));
            Ok(cx.background_spawn(async move {
                (None, job.run_for_editor(root.as_deref(), user.as_deref()))
            }))
        })
        .map_err(|_| Error::Cancelled)??;
    let (store, result) = task.await;
    let (result, warnings) = match result {
        Ok(warnings) => (Ok(()), warnings),
        Err(error) => (Err(error), Vec::new()),
    };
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
        if result.is_ok() && !reload {
            s.refresh_saved_settings(i, w, cx);
        } else {
            s.refresh_document_settings(i, w, cx);
        }
        s.docs[i].settings_warnings.extend(warnings);
        s.show_settings_warnings(w, cx);
        result
    })
    .map_err(|_| Error::Cancelled)?
}

pub(super) fn reason(error: &Error) -> &'static str {
    match error {
        Error::Cancelled => "ad_r_cancelled",
        Error::Blocked(Disk::Deleted) => "ad_r_deleted",
        Error::Blocked(Disk::Conflict) => "ad_r_conflict",
        Error::Io(ErrorKind::StorageFull) => "ad_r_full",
        Error::Io(ErrorKind::PermissionDenied) => "ad_r_perm",
        Error::Occupied => "ad_r_occupied",
        Error::Encode => "ad_r_encode",
        Error::Io(_) => "ad_r_io",
        _ => "ad_r_unver",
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
        let mut chosen = None;
        #[cfg(target_os = "macos")]
        let mut confirmed = None;
        let result = loop {
            let result = attempt(
                weak,
                id,
                op,
                &mut chosen,
                #[cfg(target_os = "macos")]
                &mut confirmed,
                cx,
            )
            .await;
            if op != As || !matches!(result, Err(Error::Blocked(Disk::Conflict))) {
                break result;
            }
            let retry = weak
                .update_in(cx, |s, _, cx| {
                    let i = s.index(id)?;
                    let d = &mut s.docs[i];
                    d.binding.destination.take()?;
                    d.alert.pending = true;
                    d.alert.busy = None;
                    cx.notify();
                    Some(())
                })
                .ok()
                .flatten();
            if retry.is_none() {
                break result;
            }
        };
        #[cfg(target_os = "macos")]
        let volume = if !batch && matches!(result, Err(Error::Io(ErrorKind::StorageFull))) {
            let path = weak
                .update_in(cx, |s, _, _| {
                    let d = &s.docs[s.index(id)?];
                    chosen
                        .as_ref()
                        .or_else(|| d.binding.destination.as_ref().map(|(path, _)| path))
                        .or(d.path.as_ref())
                        .cloned()
                })
                .map_err(|_| Error::Cancelled)?;
            cx.background_spawn(async move { path.as_deref().and_then(macos::volume_name) })
                .await
        } else {
            None
        };
        let alert = weak
            .update_in(cx, |s, w, cx| {
                let i = s.index(id)?;
                let name = s.display_name(i, cx);
                let d = &mut s.docs[i];
                let attempted = d.binding.destination.take().map(|(path, _)| path);
                d.alert.pending = false;
                d.alert.busy = None;
                d.reflect(false, w, cx);
                cx.notify();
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
                let location = chosen.or(attempted).or_else(|| d.path.clone());
                let dest = location
                    .as_deref()
                    .and_then(Path::parent)
                    .unwrap_or(Path::new(""));
                let (title, detail) = match err {
                    Error::Io(ErrorKind::StorageFull) => ("p04_dlg_err_t", "p04_dlg_err_full_m"),
                    Error::Io(ErrorKind::PermissionDenied) => {
                        ("p04_dlg_err_t", "p04_dlg_err_perm_m")
                    }
                    Error::AfterReplace(..) | Error::Blocked(Disk::Uncertain) => {
                        ("p04_dlg_err_unver_t", "p04_dlg_err_unver_m")
                    }
                    Error::Occupied => ("p04_dlg_err_t", "ad_err_occ_m"),
                    Error::Encode => ("p04_dlg_err_t", "ad_err_enc_m"),
                    _ => ("p04_dlg_err_t", "ad_err_io_m"),
                };
                let message = match err {
                    Error::Occupied => tr(cx, detail).replace(
                        "{target}",
                        &location
                            .as_deref()
                            .map(target_label)
                            .unwrap_or_else(|| name.clone()),
                    ),
                    Error::Encode => {
                        tr(cx, detail).replace("{enc}", d.binding.file.encoding().label())
                    }
                    Error::Io(ErrorKind::StorageFull) => {
                        #[cfg(not(target_os = "macos"))]
                        let volume: Option<String> = None;
                        let label = volume
                            .as_deref()
                            .map(std::borrow::Cow::Borrowed)
                            .unwrap_or_else(|| dest.to_string_lossy());
                        tr(cx, detail).replace("{volume}", &label)
                    }
                    Error::Io(ErrorKind::PermissionDenied) => {
                        tr(cx, detail).replace("{folder}", &dest.to_string_lossy())
                    }
                    _ => tr(cx, detail).to_owned(),
                };
                Some(Prompt {
                    title: tr(cx, title).replace("{fileName}", &name),
                    message,
                    kind: if matches!(
                        err,
                        Error::AfterReplace(..) | Error::Blocked(Disk::Uncertain)
                    ) {
                        Kind::Unverified
                    } else {
                        Kind::Error
                    },
                    body: location.map_or(Body::None, |path| Body::Path("ad_location", path)),
                    buttons: &["cancel", "save_as", "retry"],
                    first: if matches!(err, Error::Occupied) { 1 } else { 2 },
                })
            })
            .ok()
            .flatten();
        let Some(prompt) = alert else { return result };
        let answer = prompt.ask(weak, cx).await.map(|(i, _)| i);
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
            Some(2) if uncertain => Retry,
            Some(2) if op == Auto => Save,
            Some(2) => op,
            Some(1) => As,
            _ => return result,
        };
    }
}
