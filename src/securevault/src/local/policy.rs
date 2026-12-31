use super::{Error, Newline};
use ec4rs::{ConfigFile, Properties, PropertiesSource};
use std::{io::ErrorKind, path::Path, sync::Arc};

pub(crate) fn properties(path: &Path, root: Option<&Path>) -> Result<Properties, Error> {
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

impl super::Workspace {
    pub fn new_with_format(&mut self, settings: &crate::settings::EditorSettings) -> super::Pane {
        let mut doc = super::Document::new(
            None,
            Arc::from(""),
            settings.new_encoding,
            self.settings.clone(),
        );
        doc.newline = settings.new_ending;
        doc.saved_newline = doc.newline;
        self.attach(doc)
    }
}

impl super::Target {
    pub(crate) fn settings_bytes(&self) -> Result<Option<&[u8]>, Error> {
        if self.real
            != self
                .path
                .parent()
                .unwrap()
                .canonicalize()?
                .join(self.path.file_name().unwrap())
        {
            return Err(Error::Occupied);
        }
        Ok(self.bytes.as_deref().map(Vec::as_slice))
    }

    pub(crate) fn save_settings(self, bytes: Vec<u8>) -> Result<(), Error> {
        self.publish(bytes.into(), |_| Ok(())).map(drop)
    }
}

pub(super) fn apply(
    editor: &crate::settings::EditorSettings,
    text: &mut Arc<str>,
    newline: &mut Newline,
) {
    let trim = editor.trim;
    let final_lf = editor.final_newline;
    *newline = editor.newline.unwrap_or(*newline);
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
}

#[cfg(test)]
mod tests {
    use crate::local::{Request, Workspace};
    use std::fs;
    #[test]
    fn save_uses_nearest_rules_and_never_cleans_a_later_revision() {
        let root = std::env::temp_dir().join(format!("sv-save-policy-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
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
        job.run_for_editor(Some(&root), None).unwrap();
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
            .run_for_editor(Some(&root), None)
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"later  ");
        assert!(!file.dirty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repeated_editor_saves_keep_last_good_cleanup_and_report_invalid_json() {
        let root = std::env::temp_dir().join(format!("sv-save-last-good-{}", std::process::id()));
        fs::create_dir_all(root.join(".securevault")).unwrap();
        let config = root.join(".securevault/settings.json");
        let path = root.join("notes.txt");
        fs::write(&path, "before\n").unwrap();
        fs::write(
            &config,
            r#"{"remove_trailing_whitespace_on_save":false,"ensure_final_newline_on_save":false}"#,
        )
        .unwrap();
        let mut ws = Workspace::default();
        let file = ws.open(&path).unwrap();
        file.edit("first  ");
        let first = ws
            .prepare_save(&file, Request::Save)
            .unwrap()
            .run_for_editor(Some(&root), None)
            .unwrap();
        assert!(first.is_empty());
        assert_eq!(fs::read(&path).unwrap(), b"first  ");
        fs::write(&config, "{\n?").unwrap();
        file.edit("second\t ");
        let warnings = ws
            .prepare_save(&file, Request::Save)
            .unwrap()
            .run_for_editor(Some(&root), None)
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second\t ");
        assert!(!file.dirty());
        assert!(warnings.iter().any(|warning| {
            warning.path == config
                && warning.detail.contains("line 2")
                && warning.detail.contains("column")
        }));
        assert_eq!(fs::read(&config).unwrap(), b"{\n?");
        let other_path = root.join("fresh.txt");
        fs::write(&other_path, "before\n").unwrap();
        let mut other = Workspace::default();
        let fresh = other.open(&other_path).unwrap();
        fresh.edit("fresh  ");
        let warnings = other
            .prepare_save(&fresh, Request::Save)
            .unwrap()
            .run_for_editor(Some(&root), None)
            .unwrap();
        assert_eq!(fs::read(&other_path).unwrap(), b"fresh\n");
        assert!(!warnings.is_empty());
        let shared_path = root.join("shared.txt");
        fs::write(&shared_path, "before\n").unwrap();
        let shared = ws.open(&shared_path).unwrap();
        shared.edit("same workspace  ");
        let warnings = ws
            .prepare_save(&shared, Request::Save)
            .unwrap()
            .run_for_editor(Some(&root), None)
            .unwrap();
        assert_eq!(fs::read(&shared_path).unwrap(), b"same workspace  ");
        assert!(warnings.iter().any(|w| w.path == config));
        fs::write(
            &config,
            r#"{"remove_trailing_whitespace_on_save":true,"ensure_final_newline_on_save":true}"#,
        )
        .unwrap();
        file.edit("third  ");
        assert!(
            ws.prepare_save(&file, Request::Save)
                .unwrap()
                .run_for_editor(Some(&root), None)
                .unwrap()
                .is_empty()
        );
        assert_eq!(fs::read(&path).unwrap(), b"third\n");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn editor_save_uses_selected_language_instead_of_file_extension() {
        let root = std::env::temp_dir().join(format!("sv-save-language-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("notes.rs");
        let user = root.join("settings.json");
        fs::write(&path, "before\n").unwrap();
        fs::write(
            &user,
            r#"{"languages":{"Markdown":{"ensure_final_newline_on_save":false}}}"#,
        )
        .unwrap();
        let mut ws = Workspace::default();
        let file = ws.open(&path).unwrap();
        file.set_language("markdown".into());
        assert!(!file.dirty());
        file.edit("hard break  ");
        ws.prepare_save(&file, Request::Save)
            .unwrap()
            .run_for_editor(Some(&root), Some(&user))
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"hard break  ");
        assert!(!file.dirty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn save_as_detects_destination_language_unless_manually_overridden() {
        let root = std::env::temp_dir().join(format!("sv-save-as-language-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let source = root.join("source.txt");
        fs::write(&source, "before\n").unwrap();
        let mut workspace = Workspace::default();
        let file = workspace.open(&source).unwrap();
        file.edit("hard break  ");
        let markdown = root.join("detected.md");
        workspace
            .prepare_save(&file, Request::As(&markdown))
            .unwrap()
            .run_for_editor(Some(&root), None)
            .unwrap();
        assert_eq!(fs::read(&markdown).unwrap(), b"hard break  \n");
        file.set_language("plaintext".into());
        let selected = root.join("selected.md");
        file.edit("manual plain text  ");
        workspace
            .prepare_save(&file, Request::As(&selected))
            .unwrap()
            .run_for_editor(Some(&root), None)
            .unwrap();
        assert_eq!(fs::read(&selected).unwrap(), b"manual plain text\n");
        file.set_language("markdown".into());
        let text = root.join("selected.txt");
        file.edit("manual markdown  ");
        workspace
            .prepare_save(&file, Request::As(&text))
            .unwrap()
            .run_for_editor(Some(&root), None)
            .unwrap();
        assert_eq!(fs::read(&text).unwrap(), b"manual markdown  \n");
        fs::remove_dir_all(root).unwrap();
    }
}
