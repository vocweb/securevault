use super::{Error, Newline};
use ec4rs::{ConfigFile, Properties, PropertiesSource};
use std::{io::ErrorKind, path::Path, sync::Arc};

fn properties(path: &Path, root: Option<&Path>) -> Result<Properties, Error> {
    let mut props = Properties::default();
    let Some(root) = root.filter(|r| path.starts_with(r)) else {
        return Ok(props);
    };
    let mut files = Vec::new();
    for directory in path.ancestors().skip(1).take_while(|p| p.starts_with(root)) {
        let name = directory.join(".editorconfig");
        match name.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            Ok(meta) if !meta.is_file() => continue,
            Ok(_) => (),
        }
        let file = ConfigFile::open(name).map_err(|_| Error::Io(ErrorKind::InvalidData))?;
        let stop = file.reader.is_root;
        files.push(file);
        if stop {
            break;
        }
    }
    for mut file in files.into_iter().rev() {
        file.apply_to(&mut props, path)
            .map_err(|_| Error::Io(ErrorKind::InvalidData))?;
    }
    Ok(props)
}

pub(super) fn apply(
    path: &Path,
    root: Option<&Path>,
    text: &mut Arc<str>,
    newline: &mut Newline,
) -> Result<(), Error> {
    let props = properties(path, root)?;
    let value = |key| props.get_raw_for_key(key).filter_unset().into_str();
    let md = path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("md") || s.eq_ignore_ascii_case("markdown"));
    let trim = value("trim_trailing_whitespace").parse().unwrap_or(!md);
    let final_lf = value("insert_final_newline").parse().unwrap_or(true);
    *newline = match value("end_of_line") {
        "lf" => Newline::Lf,
        "crlf" => Newline::CrLf,
        _ => *newline,
    };
    let eol = if *newline == Newline::CrLf {
        "\r\n"
    } else {
        "\n"
    };
    // 変更が必要な最初の行まで複製しない。
    // Chỉ sao chép khi gặp dòng đầu tiên cần sửa.
    let mut changed = None;
    let mut offset = 0;
    for part in text.split_inclusive('\n') {
        let line = part
            .strip_suffix('\n')
            .map(|s| s.strip_suffix('\r').unwrap_or(s))
            .unwrap_or(part);
        let body = if trim {
            line.trim_end_matches([' ', '\t'])
        } else {
            line
        };
        let ending = if part.ends_with('\n') || final_lf {
            eol
        } else {
            ""
        };
        if &part[body.len()..] != ending {
            changed.get_or_insert_with(|| {
                let mut out = String::with_capacity(text.len() + 2);
                out.push_str(&text[..offset]);
                out
            });
        }
        if let Some(out) = &mut changed {
            out.push_str(body);
            out.push_str(ending);
        }
        offset += part.len();
    }
    if let Some(out) = changed {
        *text = out.into();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::{Request, Workspace};
    use std::fs;
    #[test]
    fn save_uses_nearest_rules_and_never_cleans_a_later_revision() {
        let root = std::env::temp_dir().join(format!("sv-save-policy-{}", std::process::id()));
        let sub = root.join("notes");
        fs::create_dir_all(&sub).unwrap();
        let path = sub.join("a.md");
        fs::write(&path, "before").unwrap();
        fs::write(
            root.join(".editorconfig"),
            "root=true\n[*]\nend_of_line=crlf\ntrim_trailing_whitespace=true\n",
        )
        .unwrap();
        fs::write(
            sub.join(".editorconfig"),
            "[*.md]\ninsert_final_newline=false\n",
        )
        .unwrap();
        let mut ws = Workspace::default();
        let file = ws.open(&path).unwrap();
        file.edit("a  \nb\t");
        let job = ws.prepare_save(&file, Request::Save).unwrap();
        file.edit("later  ");
        job.run_for_editor(Some(&root)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"a\r\nb");
        assert_eq!(&*file.text(), "later  ");
        assert!(file.dirty());
        fs::write(
            sub.join(".editorconfig"),
            "root=true\n[*]\ninsert_final_newline=false\n",
        )
        .unwrap();
        ws.prepare_save(&file, Request::Save)
            .unwrap()
            .run_for_editor(Some(&root))
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"later  ");
        assert!(!file.dirty());
        fs::remove_dir_all(root).unwrap();
    }
}
