use super::*;
use fs::{Change, Clipboard, Collision, Confirmation, Delete, Kind, Outcome, Transfer};
use securevault::local;
use std::io;

pub(super) enum Job {
    Name(PathBuf, Option<Kind>, String),
    Clip(Vec<PathBuf>, bool),
    Paste(Clipboard, PathBuf),
    Duplicate(Vec<PathBuf>),
    Move(Vec<PathBuf>, PathBuf),
    Delete(Vec<PathBuf>, bool),
    Import(Vec<PathBuf>, PathBuf),
}
#[derive(Default)]
struct Report {
    results: Vec<Outcome>,
    clipboard: Option<Clipboard>,
    created: Option<PathBuf>,
    imported: bool,
}
enum Question {
    Replace(PathBuf),
    Remove(String, bool),
}
impl Question {
    fn prompt(self, cx: &App) -> save::Prompt {
        let (title, message, buttons) = match self {
            Self::Replace(path) => (
                "tree_replace",
                path.display().to_string(),
                &["cancel", "p05_btn_replace"] as &'static [_],
            ),
            Self::Remove(message, true) => (
                "tree_delete",
                message,
                &["cancel", "p05_btn_delete"] as &'static [_],
            ),
            Self::Remove(message, false) => (
                "tree_trash",
                message,
                &["cancel", "p05_btn_trash"] as &'static [_],
            ),
        };
        save::Prompt {
            title: tr(cx, title).into(),
            message,
            kind: save::Kind::Warning,
            body: save::Body::None,
            buttons,
            first: 0,
        }
    }
}
fn moved(source: PathBuf, result: io::Result<fs::PathMove>) -> Outcome {
    Outcome {
        source,
        destination: result.as_ref().ok().map(|m| m.to.clone()),
        result: result.map(Change::Moved).map_err(Into::into),
    }
}
impl Job {
    fn run(self, panes: Vec<local::Pane>, ask: impl Fn(Question) -> bool) -> io::Result<Report> {
        let mut report = Report::default();
        let store = local::Workspace::default();
        let open: Vec<_> = panes.iter().map(|pane| (&store, pane)).collect();
        match self {
            Self::Name(parent, Some(kind), name) => {
                let path = fs::create(&parent, name.as_ref(), kind)?;
                if kind == Kind::File {
                    report.created = Some(path);
                }
            }
            Self::Name(path, None, name) => {
                let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
                let result = fs::move_entry(&path, parent, name.as_ref());
                report.results.push(moved(path, result));
            }
            Self::Move(paths, dir) => {
                for path in paths {
                    let result = fs::move_entry(
                        &path,
                        &dir,
                        path.file_name().ok_or(io::ErrorKind::InvalidInput)?,
                    );
                    report.results.push(moved(path, result));
                }
            }
            Self::Clip(paths, cut) => {
                report.clipboard = Some(Clipboard::new(
                    if cut { Transfer::Cut } else { Transfer::Copy },
                    &paths,
                )?)
            }
            Self::Paste(mut clip, dir) => {
                report.results = clip.paste(&dir);
                report.clipboard = Some(clip);
            }
            Self::Duplicate(paths) => {
                for path in paths {
                    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
                    let mut clip = Clipboard::new(Transfer::Copy, std::slice::from_ref(&path))?;
                    report.results.extend(clip.paste(parent));
                }
            }
            Self::Import(paths, dir) => {
                report.imported = true;
                // 開いている文書の再読込は既存の監視処理に任せ、コピー中の編集を失わない。
                // Để bộ theo dõi nạp lại tệp đang mở, tránh mất thay đổi trong lúc sao chép.
                report.results = fs::import(&paths, &dir, &[], |_, target| {
                    if ask(Question::Replace(target.to_owned())) {
                        Collision::Replace
                    } else {
                        Collision::Cancel
                    }
                });
            }
            Self::Delete(paths, permanent) => {
                let mut trash = trash::trash;
                let action = if permanent {
                    Delete::Permanent
                } else {
                    Delete::Trash(&mut trash)
                };
                report.results = fs::delete(&paths, &open, action, |scope| {
                    let mut message = String::new();
                    for (path, kind) in &scope.items {
                        message.push_str(&path.to_string_lossy());
                        if *kind == Kind::Folder {
                            message.push('/');
                        }
                        message.push('\n');
                    }
                    for path in &scope.dirty {
                        message.push_str("\n* ");
                        message.push_str(&path.to_string_lossy());
                    }
                    if ask(Question::Remove(message, permanent)) {
                        Confirmation::Confirm
                    } else {
                        Confirmation::Cancel
                    }
                })?;
            }
        }
        Ok(report)
    }
}
impl Workspace {
    pub(super) fn file_job(&mut self, job: Job, w: &mut Window, cx: &mut Context<Self>) {
        if self.batch
            || self.files.busy
            || self.modal_open()
            || self
                .docs
                .iter()
                .any(|d| d.alert.pending || d.binding.file.saving())
        {
            return;
        }
        self.files.busy = true;
        let panes = self
            .docs
            .iter_mut()
            .map(|d| {
                d.sync(cx);
                d.binding.file.clone()
            })
            .collect();
        let (tx, rx) = async_channel::bounded(1);
        let task = cx.background_spawn(async move {
            job.run(panes, |question| {
                let (send, recv) = async_channel::bounded(1);
                tx.send_blocking((question, send)).is_ok() && recv.recv_blocking().unwrap_or(false)
            })
        });
        cx.spawn_in(w, async move |weak, cx| {
            while let Ok((q, send)) = rx.recv().await {
                let Ok(prompt) = cx.update(|_, cx| q.prompt(cx)) else {
                    return;
                };
                let answer = prompt.ask(&weak, cx).await;
                let _ = send.try_send(matches!(answer, Some((1, _))));
            }
            let result = task.await;
            let Ok(notice) = weak.update_in(cx, |s, w, cx| s.file_done(result, w, cx)) else {
                return;
            };
            if let Some(prompt) = notice {
                prompt.ask(&weak, cx).await;
            }
        })
        .detach();
    }
    fn file_done(
        &mut self,
        result: io::Result<Report>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<save::Prompt> {
        self.files.busy = false;
        self.tree.pending = true;
        cx.notify();
        let report = match result {
            Ok(report) => report,
            Err(e) => {
                return Some(save::Prompt::ok(
                    tr(cx, "tree_failed").into(),
                    e.to_string(),
                    save::Kind::Error,
                ));
            }
        };
        if report.clipboard.is_some() {
            self.files.clipboard = report.clipboard;
        }
        let mut failed = Vec::new();
        let mut skipped = 0;
        for outcome in &report.results {
            match &outcome.result {
                Ok(Change::Moved(m)) => {
                    for d in &mut self.docs {
                        if d.path.as_deref().is_some_and(|p| p.starts_with(&m.from)) {
                            if d.binding.file.follow_move(m).is_err() {
                                failed.push(m.from.display().to_string());
                            } else {
                                d.reflect(false, w, cx);
                            }
                        }
                    }
                    self.tree.selection.remove(&m.from);
                    self.tree.selection.insert(m.to.clone());
                    self.files.anchor = Some(m.to.clone());
                    self.tree.expanded = std::mem::take(&mut self.tree.expanded)
                        .into_iter()
                        .map(|p| m.rebase(&p).unwrap_or(p))
                        .collect();
                }
                Ok(Change::Deleted) => {
                    self.tree.selection.remove(&outcome.source);
                    for d in &mut self.docs {
                        if d.path
                            .as_deref()
                            .is_some_and(|p| p.starts_with(&outcome.source))
                        {
                            d.reflect(false, w, cx);
                        }
                    }
                }
                Ok(Change::Skipped) => skipped += 1,
                Err(_) => failed.push(outcome.source.display().to_string()),
                _ => {}
            }
        }
        self.refresh_tree(w, cx);
        if let Some(path) = report.created {
            self.open_paths(vec![path], false, w, cx);
        }
        if report.imported {
            let summary = tr(cx, "tree_summary")
                .replace(
                    "{ok}",
                    &(report.results.len() - failed.len() - skipped).to_string(),
                )
                .replace("{skip}", &skipped.to_string())
                .replace("{fail}", &failed.len().to_string());
            return Some(save::Prompt::ok(
                summary,
                if failed.is_empty() {
                    tr(cx, "tree_copied").into()
                } else {
                    failed.join("\n")
                },
                if failed.is_empty() {
                    save::Kind::Info
                } else {
                    save::Kind::Error
                },
            ));
        }
        (!failed.is_empty()).then(|| {
            save::Prompt::ok(
                tr(cx, "tree_failed").into(),
                failed.join("\n"),
                save::Kind::Error,
            )
        })
    }
}
