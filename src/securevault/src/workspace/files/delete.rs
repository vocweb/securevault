use super::*;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Confirmation {
    #[default]
    Cancel,
    Confirm,
}

pub enum Delete<'a> {
    Trash(&'a mut dyn FnMut(&Path) -> io::Result<()>),
    Permanent,
}

pub struct DeleteScope {
    pub permanent: bool,
    pub items: Vec<(PathBuf, Kind)>,
    pub dirty: Vec<PathBuf>,
}

fn dirty_under(open: OpenFiles<'_>, root: &Path) -> impl Iterator<Item = PathBuf> {
    open.iter().filter_map(move |(_, pane)| {
        pane.path()
            .filter(|path| path.starts_with(root) && pane.dirty())
    })
}

pub fn delete(
    paths: &[PathBuf],
    open: OpenFiles<'_>,
    mut action: Delete<'_>,
    confirm: impl FnOnce(&DeleteScope) -> Confirmation,
) -> io::Result<Vec<Outcome>> {
    let mut scope = DeleteScope {
        permanent: matches!(action, Delete::Permanent),
        items: Vec::new(),
        dirty: Vec::new(),
    };
    let mut stamps = Vec::new();
    for path in selection(paths)? {
        let stamp = Stamp::read(&path)?;
        scope.dirty.extend(dirty_under(open, &path));
        scope.items.push((path, stamp.kind));
        stamps.push(stamp);
    }
    if scope.items.is_empty() || confirm(&scope) == Confirmation::Cancel {
        return Ok(Vec::new());
    }
    let mut outcomes = Vec::with_capacity(scope.items.len());
    for ((source, kind), before) in scope.items.into_iter().zip(stamps) {
        let result = (|| -> Result<Change, Failure> {
            if dirty_under(open, &source).any(|path| !scope.dirty.contains(&path)) {
                return Err(Failure::Io(ErrorKind::WouldBlock));
            }
            check_idle(open, &source)?;
            before.verify(&source)?;
            let removed = match &mut action {
                Delete::Trash(trash) => trash(&source),
                Delete::Permanent => match kind {
                    Kind::File => fs::remove_file(&source),
                    Kind::Folder => fs::remove_dir_all(&source),
                },
            };
            // 再帰削除が途中で失敗しても、既に消えたファイルを自動保存で復活させない。
            // Dù xoá cây bị lỗi giữa chừng, không để tự lưu tạo lại các tệp đã mất.
            let refreshed = reconcile(open, &source);
            removed?;
            refreshed?;
            if source.try_exists()? {
                return Err(Failure::Io(ErrorKind::WouldBlock));
            }
            Ok(Change::Deleted)
        })();
        outcomes.push(Outcome {
            source,
            destination: None,
            result,
        });
    }
    Ok(outcomes)
}
