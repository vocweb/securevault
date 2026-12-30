use super::*;
use fs::{Change, Clipboard, Collision, Confirmation, Delete, Kind, Outcome, Transfer};
use securevault::editor::FileId;
use securevault::local;
use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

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
fn timestamp(time: SystemTime) -> String {
    let seconds = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i128::from(duration.as_secs()),
        Err(error) => {
            let duration = error.duration();
            -i128::from(duration.as_secs()) - i128::from(duration.subsec_nanos() != 0)
        }
    };
    // 負の時刻も切り下げ、グレゴリオ暦の400年周期でUTC日付に変換する。
    // Làm tròn xuống cả trước epoch và đổi ngày UTC theo chu kỳ 400 năm của lịch Gregory.
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = month_index + if month_index < 10 { 3 } else { -9 };
    let year = year_of_era + era * 400 + i128::from(month <= 2);
    let clock = seconds.rem_euclid(86_400);
    let hour = clock / 3_600;
    let minute = clock % 3_600 / 60;
    let second = clock % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

enum EntryInfo {
    File(u64, String),
    Folder(String),
}
impl EntryInfo {
    fn read(path: &Path) -> io::Result<Self> {
        let metadata = path.symlink_metadata()?;
        let modified = timestamp(metadata.modified()?);
        Ok(if metadata.is_dir() {
            Self::Folder(modified)
        } else {
            Self::File(metadata.len(), modified)
        })
    }

    fn label(&self, cx: &App) -> String {
        match self {
            Self::File(bytes, modified) => format!("{bytes} B · {modified}"),
            Self::Folder(modified) => format!("{} · {modified}", tr(cx, "k_folder")),
        }
    }
}

enum Question {
    Replace {
        source: PathBuf,
        target: PathBuf,
        source_info: EntryInfo,
        target_info: EntryInfo,
        dirty: Option<PathBuf>,
    },
    Remove {
        items: Vec<(PathBuf, Kind)>,
        dirty: Vec<PathBuf>,
        files: usize,
        permanent: bool,
    },
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn message(cx: &App, key: &str, values: &[(&str, &str)]) -> String {
    let template = tr(cx, key);
    let mut text = String::with_capacity(template.len());
    for part in template.split_inclusive('}') {
        if let Some((prefix, parameter)) = part.rsplit_once('{')
            && let Some((_, value)) = values
                .iter()
                .find(|(key, _)| parameter.strip_suffix('}') == Some(*key))
        {
            text.push_str(prefix);
            text.push_str(value);
        } else {
            text.push_str(part);
        }
    }
    text
}

fn file_count(items: &[(PathBuf, Kind)]) -> io::Result<usize> {
    let mut files = 0;
    let mut directories = Vec::new();
    for (path, kind) in items {
        match kind {
            Kind::File => files += 1,
            Kind::Folder => directories.push(path.clone()),
        }
    }
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            // リンク先は削除対象ではないため、実ディレクトリだけを数える。
            // Chỉ duyệt thư mục thật vì đích của liên kết không thuộc phạm vi xoá.
            if entry.file_type()?.is_dir() {
                directories.push(entry.path());
            } else {
                files += 1;
            }
        }
    }
    Ok(files)
}

impl Question {
    fn replace(source: &Path, target: &Path, panes: &[local::Pane]) -> io::Result<Self> {
        let source_info = EntryInfo::read(source)?;
        let target_info = EntryInfo::read(target)?;
        let target_id = FileId::from_path(target)?;
        let dirty = panes.iter().find_map(|pane| {
            let path = pane.path()?;
            (pane.dirty() && pane.id().matches(Some(&path), target, target_id)).then_some(path)
        });
        Ok(Self::Replace {
            source: source.to_owned(),
            target: target.to_owned(),
            source_info,
            target_info,
            dirty,
        })
    }

    fn remove(scope: &fs::DeleteScope, panes: &[local::Pane]) -> io::Result<Self> {
        let roots = scope
            .items
            .iter()
            .map(|(path, _)| path.canonicalize())
            .collect::<io::Result<Vec<_>>>()?;
        let mut dirty = scope.dirty.clone();
        for pane in panes.iter().filter(|pane| pane.dirty()) {
            if let Some(path) = pane.path()
                && path
                    .canonicalize()
                    .is_ok_and(|real| roots.iter().any(|root| real.starts_with(root)))
                && !dirty.contains(&path)
            {
                dirty.push(path);
            }
        }
        let mut seen = std::collections::HashSet::new();
        dirty.retain(|path| seen.insert(path.canonicalize().unwrap_or_else(|_| path.clone())));
        Ok(Self::Remove {
            items: scope.items.clone(),
            dirty,
            files: file_count(&scope.items)?,
            permanent: scope.permanent,
        })
    }

    fn prompt(self, cx: &App) -> save::Prompt {
        let (title, message, kind, buttons) = match self {
            Self::Replace {
                source,
                target,
                source_info,
                target_info,
                dirty,
            } => (
                tr(cx, "p05_dlg_conflict_t").replace("{name}", &name(&target)),
                message(
                    cx,
                    if dirty.is_some() {
                        "p05_dlg_conflict_open_m"
                    } else {
                        "p05_dlg_conflict_m"
                    },
                    &[
                        ("src", &source.to_string_lossy()),
                        ("dst", &target.to_string_lossy()),
                        ("srcInfo", &source_info.label(cx)),
                        ("dstInfo", &target_info.label(cx)),
                        ("name", &name(dirty.as_deref().unwrap_or(&target))),
                    ],
                ),
                save::Kind::Warning,
                &["p05_btn_replace", "cancel"] as &'static [_],
            ),
            Self::Remove {
                items,
                dirty,
                files,
                permanent,
            } => {
                let names: Vec<_> = items
                    .iter()
                    .map(|(path, kind)| {
                        let mut label = name(path);
                        if *kind == Kind::Folder {
                            label.push('/');
                        }
                        label
                    })
                    .collect();
                let mut list = names[..names.len().min(5)].join(", ");
                if names.len() > 5 {
                    list.push(' ');
                    list.push_str(
                        &tr(cx, "p05_more").replace("{n}", &(names.len() - 5).to_string()),
                    );
                }
                let unsaved = dirty
                    .iter()
                    .map(|path| name(path))
                    .collect::<Vec<_>>()
                    .join(", ");
                let title = match (permanent, items.len() == 1) {
                    (true, true) => "p05_dlg_delete_t1",
                    (true, false) => "p05_dlg_delete_tn",
                    (false, true) => "p05_dlg_trash_t1",
                    (false, false) => "p05_dlg_trash_tn",
                };
                let simple = items.len() == 1 && items[0].1 == Kind::File;
                let detail = match (permanent, dirty.is_empty(), simple) {
                    (true, false, _) => "p05_dlg_delete_m_unsaved",
                    (false, false, _) => "p05_dlg_trash_m_unsaved",
                    (true, true, true) => "p05_dlg_delete_m1",
                    (false, true, true) => "p05_dlg_trash_m1",
                    (true, true, false) => "p05_dlg_delete_mn",
                    (false, true, false) => "p05_dlg_trash_mn",
                };
                (
                    message(
                        cx,
                        title,
                        &[("name", &names[0]), ("count", &items.len().to_string())],
                    ),
                    message(
                        cx,
                        detail,
                        &[
                            ("list", &list),
                            ("files", &files.to_string()),
                            ("unsavedN", &dirty.len().to_string()),
                            ("unsaved", &unsaved),
                        ],
                    ),
                    if permanent {
                        save::Kind::Delete
                    } else {
                        save::Kind::Trash
                    },
                    if permanent {
                        &["p05_btn_delete", "cancel"] as &'static [_]
                    } else {
                        &["p05_btn_trash", "cancel"] as &'static [_]
                    },
                )
            }
        };
        save::Prompt {
            title,
            message,
            kind,
            body: save::Body::None,
            buttons,
            first: 1,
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
                let mut inspection_errors = Vec::new();
                report.results =
                    fs::import(&paths, &dir, &[], |source, target| match Question::replace(
                        source, target, &panes,
                    ) {
                        Ok(question) => {
                            if ask(question) {
                                Collision::Replace
                            } else {
                                Collision::Cancel
                            }
                        }
                        Err(error) => {
                            inspection_errors.push((target.to_owned(), error));
                            Collision::Cancel
                        }
                    });
                for outcome in &mut report.results {
                    if matches!(outcome.result, Ok(Change::Skipped))
                        && let Some(index) = inspection_errors
                            .iter()
                            .position(|(path, _)| outcome.destination.as_ref() == Some(path))
                    {
                        outcome.result = Err(inspection_errors.swap_remove(index).1.into());
                    }
                }
            }
            Self::Delete(paths, permanent) => {
                let mut trash = trash::trash;
                let action = if permanent {
                    Delete::Permanent
                } else {
                    Delete::Trash(&mut trash)
                };
                let mut inspection_error = None;
                report.results =
                    fs::delete(&paths, &open, action, |scope| {
                        match Question::remove(scope, &panes) {
                            Ok(question) => {
                                if ask(question) {
                                    Confirmation::Confirm
                                } else {
                                    Confirmation::Cancel
                                }
                            }
                            Err(error) => {
                                inspection_error = Some(error);
                                Confirmation::Cancel
                            }
                        }
                    })?;
                if let Some(error) = inspection_error {
                    return Err(error);
                }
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
                let _ = send.try_send(matches!(answer, Some((0, _))));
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
                    for index in 0..self.docs.len() {
                        let doc = &mut self.docs[index];
                        if doc.path.as_deref().is_some_and(|p| p.starts_with(&m.from)) {
                            if doc.binding.file.follow_move(m).is_err() {
                                failed.push(m.from.display().to_string());
                            } else {
                                doc.reflect(false, w, cx);
                                self.refresh_document_settings(index, w, cx);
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
        self.show_settings_warnings(w, cx);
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

#[cfg(test)]
mod tests {
    use super::{EntryInfo, Kind, Question, fs, local, timestamp};
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "securevault-dialog-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn remove_metadata_counts_descendants_and_names_dirty_document() {
        let fixture = Fixture::new();
        let folder = fixture.0.join("Folder");
        std::fs::create_dir_all(folder.join("Nested")).unwrap();
        let edited = folder.join("Edited.txt");
        std::fs::write(&edited, "saved").unwrap();
        std::fs::write(folder.join("Nested/Other.txt"), "other").unwrap();
        let mut store = local::Workspace::default();
        let pane = store.open(&edited).unwrap();
        pane.edit("unsaved");
        let scope = fs::DeleteScope {
            items: vec![(folder.clone(), Kind::Folder)],
            dirty: vec![edited.clone()],
            permanent: true,
        };
        let Question::Remove { dirty, files, .. } = Question::remove(&scope, &[pane]).unwrap()
        else {
            panic!("remove metadata expected")
        };
        assert_eq!(files, 2);
        assert_eq!(dirty, vec![edited]);
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(Question::remove(&scope, &[]).is_err());
    }

    #[test]
    fn replacement_metadata_warns_for_dirty_destination_hardlink() {
        let fixture = Fixture::new();
        let source = fixture.0.join("Source.txt");
        let target = fixture.0.join("Target.txt");
        let alias = fixture.0.join("Alias.txt");
        std::fs::write(&source, "source").unwrap();
        std::fs::write(&target, "target").unwrap();
        std::fs::hard_link(&target, &alias).unwrap();
        let mut store = local::Workspace::default();
        let pane = store.open(&alias).unwrap();
        pane.edit("unsaved alias");
        let Question::Replace {
            dirty, source_info, ..
        } = Question::replace(&source, &target, &[pane]).unwrap()
        else {
            panic!("replacement metadata expected")
        };
        assert_eq!(dirty, Some(alias));
        assert!(matches!(source_info, EntryInfo::File(6, _)));
        std::fs::remove_file(&target).unwrap();
        assert!(Question::replace(&source, &target, &[]).is_err());
    }

    #[test]
    fn utc_metadata_covers_epoch_and_rounds_negative_fractional_seconds_down() {
        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(
            timestamp(UNIX_EPOCH + Duration::from_secs(1)),
            "1970-01-01T00:00:01Z"
        );
        assert_eq!(
            timestamp(UNIX_EPOCH - Duration::from_secs(1)),
            "1969-12-31T23:59:59Z"
        );
        // Windows の FILETIME でも表現できる最小単位で負の端数を検証する。
        // Dùng đơn vị nhỏ nhất FILETIME của Windows biểu diễn được để kiểm phần giây âm.
        assert_eq!(
            timestamp(UNIX_EPOCH - Duration::from_nanos(100)),
            "1969-12-31T23:59:59Z"
        );
    }

    #[test]
    fn utc_metadata_distinguishes_leap_centuries() {
        for (seconds, expected) in [
            (951_782_399, "2000-02-28T23:59:59Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (951_868_799, "2000-02-29T23:59:59Z"),
            (951_868_800, "2000-03-01T00:00:00Z"),
            (4_107_542_399, "2100-02-28T23:59:59Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
        ] {
            assert_eq!(
                timestamp(UNIX_EPOCH + Duration::from_secs(seconds)),
                expected
            );
        }
    }
}
