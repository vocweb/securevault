use crate::local::{self, Error, Newline};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

pub mod keymap;
pub mod updates;
pub mod view;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq)]
pub struct EditorSettings {
    pub tab_size: usize,
    pub hard_tabs: bool,
    pub wrap: bool,
    pub trim: bool,
    pub final_newline: bool,
    pub newline: Option<Newline>,
    pub autosave: bool,
    pub restore_on_startup: bool,
    pub font: Option<String>,
    pub font_size: Option<f32>,
    pub line_numbers: bool,
    pub whitespace: bool,
    pub selection_only: bool,
    pub brackets: bool,
    pub preview_tabs: bool,
    pub use_editorconfig: bool,
    pub new_encoding: local::Encoding,
    pub new_ending: Newline,
    pub wrap_override: Option<bool>,
}

impl EditorSettings {
    pub fn defaults(language: &str) -> Self {
        let language = language_name(language);
        Self {
            tab_size: 4,
            hard_tabs: false,
            wrap: language.eq_ignore_ascii_case("Markdown")
                || language.eq_ignore_ascii_case("Plain Text"),
            trim: !language.eq_ignore_ascii_case("Markdown"),
            final_newline: true,
            newline: None,
            autosave: false,
            restore_on_startup: true,
            font: None,
            font_size: None,
            line_numbers: true,
            whitespace: false,
            selection_only: true,
            brackets: true,
            preview_tabs: true,
            use_editorconfig: true,
            new_encoding: local::Encoding::Utf8,
            new_ending: if cfg!(windows) {
                Newline::CrLf
            } else {
                Newline::Lf
            },
            wrap_override: None,
        }
    }

    fn editorconfig(&mut self, props: &ec4rs::Properties) {
        let value = |key| props.get_raw_for_key(key).filter_unset().into_str();
        match value("indent_style") {
            "tab" => self.hard_tabs = true,
            "space" => self.hard_tabs = false,
            _ => (),
        }
        let width = match value("indent_size") {
            "" | "tab" => value("tab_width"),
            size => size,
        };
        if let Ok(size) = width.parse::<std::num::NonZeroUsize>() {
            self.tab_size = size.get();
        }
        match value("end_of_line") {
            "lf" => self.newline = Some(Newline::Lf),
            "crlf" => self.newline = Some(Newline::CrLf),
            _ => (),
        }
        if let Ok(trim) = value("trim_trailing_whitespace").parse() {
            self.trim = trim;
        }
        if let Ok(final_lf) = value("insert_final_newline").parse() {
            self.final_newline = final_lf;
        }
    }
}

pub struct Warning {
    pub path: PathBuf,
    pub detail: String,
}

pub struct Resolution {
    pub editor: EditorSettings,
    pub warnings: Vec<Warning>,
}

#[derive(Default)]
pub struct SettingsStore {
    last_good: HashMap<PathBuf, Value>,
}

fn language_name(language: &str) -> &str {
    match language {
        "plaintext" => "Plain Text",
        "cpp" => "C++",
        "csharp" => "C#",
        "bash" => "Shell Script",
        "proto" => "Proto",
        "make" => "Make",
        _ => language,
    }
}

fn read_layer(path: &Path, project: bool) -> io::Result<Value> {
    if project && !path.parent().unwrap().symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if !path.symlink_metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let data: Value = serde_json::from_slice(&fs::read(path)?)?;
    validate(&data, project)?;
    Ok(data)
}

fn validate(data: &Value, project: bool) -> io::Result<()> {
    let mut check = EditorSettings::defaults("");
    merge(&mut check, data, !project, &mut |_| {})?;
    if let Some(languages) = data.get("languages") {
        for (name, layer) in languages.as_object().ok_or_else(|| invalid("languages"))? {
            merge(&mut check, layer, false, &mut |_| {})
                .map_err(|e| invalid(&format!("languages.{name}.{e}")))?;
        }
    }
    Ok(())
}

fn invalid(key: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, key.to_owned())
}

fn merge(
    editor: &mut EditorSettings,
    layer: &Value,
    user: bool,
    warn: &mut impl FnMut(&str),
) -> io::Result<()> {
    for (key, value) in layer.as_object().ok_or_else(|| invalid("$"))? {
        let boolean = || value.as_bool().ok_or_else(|| invalid(key));
        match key.as_str() {
            "tab_size" => {
                editor.tab_size = value
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|n| (1..=16).contains(n))
                    .ok_or_else(|| invalid(key))?
            }
            "hard_tabs" => editor.hard_tabs = boolean()?,
            "line_numbers" => editor.line_numbers = boolean()?,
            "show_whitespaces" => {
                editor.selection_only = value == "selection";
                editor.whitespace = !editor.selection_only && boolean()?;
            }
            "auto_close_brackets" => editor.brackets = boolean()?,
            "preview_tabs" if user => editor.preview_tabs = boolean()?,
            "use_editorconfig" if user => editor.use_editorconfig = boolean()?,
            "new_file_encoding" if user => {
                editor.new_encoding = NEW_ENCODINGS
                    .into_iter()
                    .find(|e| value == e.label())
                    .ok_or_else(|| invalid(key))?;
            }
            "new_file_ending" if user => {
                editor.new_ending = match value.as_str() {
                    Some("lf") => Newline::Lf,
                    Some("crlf") => Newline::CrLf,
                    _ => return Err(invalid(key)),
                };
            }
            "remove_trailing_whitespace_on_save" => {
                let trim = boolean()?;
                if !user || !trim {
                    editor.trim = trim;
                }
            }
            "ensure_final_newline_on_save" => editor.final_newline = boolean()?,
            "autosave" if user => editor.autosave = boolean()?,
            "restore_on_startup" if user => {
                editor.restore_on_startup = match value.as_str() {
                    Some("last_session") => true,
                    Some("none") => false,
                    _ => return Err(invalid(key)),
                }
            }
            "buffer_font_family" => {
                editor.font = Some(
                    value
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(|| invalid(key))?
                        .to_owned(),
                )
            }
            "buffer_font_size" => {
                editor.font_size = Some(
                    value
                        .as_f64()
                        .map(|v| v as f32)
                        .filter(|v| (8.0..=72.0).contains(v))
                        .ok_or_else(|| invalid(key))?,
                )
            }
            "soft_wrap" => {
                editor.wrap = match value.as_str() {
                    Some("none") => false,
                    Some("editor_width") => true,
                    _ => return Err(invalid(key)),
                };
                editor.wrap_override = Some(editor.wrap);
            }
            "line_ending" => {
                editor.newline = match value.as_str() {
                    Some("lf") => Some(Newline::Lf),
                    Some("crlf") => Some(Newline::CrLf),
                    Some("detect") => None,
                    _ => return Err(invalid(key)),
                }
            }
            "languages" => (),
            _ => warn(key),
        }
    }
    Ok(())
}

impl SettingsStore {
    fn layer(&mut self, path: &Path, project: bool, language: &str, result: &mut Resolution) {
        let mut warn = |key: &str| {
            result.warnings.push(Warning {
                path: path.to_owned(),
                detail: key.to_owned(),
            })
        };
        match read_layer(path, project) {
            Ok(data) => {
                self.last_good.insert(path.to_owned(), data);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.last_good.remove(path);
                return;
            }
            Err(e) => warn(&e.to_string()),
        }
        if let Some(data) = self.last_good.get(path) {
            merge(&mut result.editor, data, !project, &mut warn).expect("validated settings");
            if let Some(layer) =
                data.get("languages")
                    .and_then(Value::as_object)
                    .and_then(|languages| {
                        languages
                            .iter()
                            .find(|(name, _)| name.eq_ignore_ascii_case(language_name(language)))
                            .map(|(_, layer)| layer)
                    })
            {
                merge(&mut result.editor, layer, false, &mut warn).expect("validated language");
            }
        }
    }

    pub fn resolve(
        &mut self,
        user: Option<&Path>,
        root: Option<&Path>,
        path: &Path,
        language: &str,
        newline: Option<Newline>,
    ) -> Result<Resolution, Error> {
        let mut result = Resolution {
            editor: EditorSettings::defaults(language),
            warnings: Vec::new(),
        };
        if let Some(user) = user {
            self.layer(user, false, language, &mut result);
        }
        if let Some(root) = root.filter(|r| path.starts_with(r)) {
            let dirs: Vec<_> = path
                .ancestors()
                .skip(1)
                .take_while(|p| p.starts_with(root))
                .collect();
            for dir in dirs.into_iter().rev() {
                self.layer(
                    &dir.join(".securevault/settings.json"),
                    true,
                    language,
                    &mut result,
                );
            }
            if result.editor.use_editorconfig {
                result
                    .editor
                    .editorconfig(&local::properties(path, Some(root))?);
            }
        }
        if newline.is_some() {
            result.editor.newline = newline;
        }
        Ok(result)
    }
}

pub const NEW_ENCODINGS: [local::Encoding; 5] = {
    use local::Encoding::*;
    [Utf8, Utf8Bom, Utf16Le, Utf16Be, Latin1]
};

pub fn save_session(path: &Path, session: &Value) -> Result<(), Error> {
    fs::create_dir_all(path.parent().ok_or(Error::Decode)?)?;
    let target = local::Target::read(path)?;
    target.settings_bytes()?;
    target.save_settings(serde_json::to_vec(session).map_err(|_| Error::Encode)?)
}

pub fn update_user(path: &Path, key: &str, value: Value) -> Result<EditorSettings, Error> {
    fs::create_dir_all(path.parent().ok_or(Error::Decode)?)?;
    let target = local::Target::read(path)?;
    let mut data = match target.settings_bytes()? {
        Some(bytes) => serde_json::from_slice(bytes).map_err(|_| Error::Decode)?,
        None => serde_json::json!({}),
    };
    validate(&data, false)?;
    let map = data.as_object_mut().ok_or(Error::Decode)?;
    if value.is_null() {
        map.remove(key);
    } else {
        map.insert(key.into(), value);
    }
    validate(&data, false)?;
    let mut editor = EditorSettings::defaults("");
    merge(&mut editor, &data, true, &mut |_| {})?;
    target.save_settings(serde_json::to_vec_pretty(&data).map_err(|_| Error::Encode)?)?;
    Ok(editor)
}
