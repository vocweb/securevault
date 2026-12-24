use gpui_kit::{KeyBindingContextPredicate, Keystroke, OperatingSystem};
use serde_json::Value;
use std::borrow::Cow;

#[derive(Debug)]
pub enum Invalid {
    Syntax(serde_json::Error),
    Structure { line: usize, field: String },
    Context { line: usize, value: String },
    Shortcut { line: usize, value: String },
    Unknown { action: String, line: Option<usize> },
}

pub struct Entry {
    pub line: usize,
    pub context: String,
    pub shortcut: String,
    pub action: Option<String>,
    pub unbind: bool,
    pub equivalents: bool,
    keys: Vec<Keystroke>,
}

pub struct Duplicate {
    pub previous: String,
    pub current: String,
    pub context: String,
    pub shortcut: String,
}

#[derive(Default)]
pub struct Bindings {
    pub entries: Vec<Entry>,
    pub duplicate: Option<Duplicate>,
}

// JSON のコメントを空白で置き換え、行番号と文字列内の記号を保つ。
// Thay chú thích JSON bằng khoảng trắng để giữ số dòng và ký tự trong chuỗi.
fn without_comments(text: &str) -> Cow<'_, str> {
    if !text.contains("//") && !text.contains("/*") {
        return Cow::Borrowed(text);
    }
    let mut bytes = text.as_bytes().to_vec();
    let mut quoted = false;
    let mut i = 0;
    while i < bytes.len() {
        if quoted && bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            quoted = !quoted;
        }
        if !quoted && bytes[i] == b'/' {
            let end = match bytes.get(i + 1) {
                Some(b'/') => text[i..].find(['\r', '\n']).map_or(bytes.len(), |n| i + n),
                Some(b'*') => {
                    let Some(n) = text[i + 2..].find("*/") else {
                        break;
                    };
                    i + n + 4
                }
                _ => {
                    i += 1;
                    continue;
                }
            };
            for b in &mut bytes[i..end] {
                if *b != b'\n' && *b != b'\r' {
                    *b = b' ';
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    Cow::Owned(String::from_utf8(bytes).expect("valid UTF-8"))
}

// Value のマップでは重複したキーが消えるため、検証後に元の順序で項目を読む。
// Đọc các mục theo thứ tự gốc sau khi kiểm tra vì bản đồ Value bỏ mất khóa trùng.
struct Cursor<'a> {
    rest: &'a str,
    line: usize,
}

impl Cursor<'_> {
    fn advance(&mut self, n: usize) {
        self.line += self.rest[..n].bytes().filter(|&b| b == b'\n').count();
        self.rest = &self.rest[n..];
    }

    fn skip(&mut self) {
        self.advance(
            self.rest.len()
                - self
                    .rest
                    .trim_start_matches([' ', '\t', '\r', '\n', ':', ','])
                    .len(),
        );
    }

    fn eat(&mut self, c: char) -> bool {
        self.skip();
        if self.rest.starts_with(c) {
            self.advance(1);
            true
        } else {
            false
        }
    }

    fn value(&mut self) -> Value {
        self.skip();
        let mut stream = serde_json::Deserializer::from_str(self.rest).into_iter::<Value>();
        let value = stream
            .next()
            .expect("validated JSON")
            .expect("validated value");
        self.advance(stream.byte_offset());
        value
    }
}

fn valid_key(key: &Keystroke, first: bool, tree: bool) -> bool {
    let modifiers = key.modifiers;
    let name = key.key.as_str();
    let function = name
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n));
    let named = matches!(
        name,
        "up" | "down"
            | "left"
            | "right"
            | "pageup"
            | "pagedown"
            | "home"
            | "end"
            | "insert"
            | "backspace"
            | "delete"
            | "enter"
            | "space"
            | "tab"
            | "escape"
    );
    let printable = name.chars().count() == 1 && !name.starts_with(char::is_control);
    key.key_char.is_none()
        && (printable || named || function)
        && (!first
            || function
            || (tree && named)
            || modifiers.control
            || modifiers.platform
            || modifiers.alt
            || modifiers.function)
}

impl Bindings {
    pub fn reload(
        &mut self,
        source: &str,
        os: OperatingSystem,
        known: impl Fn(&str) -> bool,
    ) -> Result<(), Invalid> {
        let text = without_comments(source);
        let mut next = Self::default();
        if text.trim().is_empty() {
            *self = next;
            return Ok(());
        }
        let data: Value = serde_json::from_str(&text).map_err(Invalid::Syntax)?;
        let mut cursor = Cursor {
            rest: &text,
            line: 1,
        };
        let invalid = |line, field: &str| Invalid::Structure {
            line,
            field: field.into(),
        };
        let groups = data.as_array().ok_or_else(|| invalid(1, "$"))?;
        cursor.eat('[');
        for group in groups {
            if !cursor.eat('{') {
                return Err(invalid(cursor.line, "bindings"));
            }
            let context = match group.get("context") {
                None => "Workspace",
                Some(value) => value
                    .as_str()
                    .ok_or_else(|| invalid(cursor.line, "context"))?,
            };
            let equivalents = match group.get("use_key_equivalents") {
                None => false,
                Some(value) => value
                    .as_bool()
                    .ok_or_else(|| invalid(cursor.line, "use_key_equivalents"))?,
            };
            let start = next.entries.len();
            while !cursor.eat('}') {
                let Value::String(field) = cursor.value() else {
                    unreachable!()
                };
                match field.as_str() {
                    "context" => {
                        if !context.is_empty()
                            && KeyBindingContextPredicate::parse(context).is_err()
                        {
                            return Err(Invalid::Context {
                                line: cursor.line,
                                value: context.into(),
                            });
                        }
                        cursor.value();
                        continue;
                    }
                    "use_key_equivalents" => {
                        cursor.value();
                        continue;
                    }
                    "bindings" | "unbind" if cursor.eat('{') => (),
                    _ => return Err(invalid(cursor.line, &field)),
                }
                let unbind = field == "unbind";
                while !cursor.eat('}') {
                    let line = cursor.line;
                    let Value::String(shortcut) = cursor.value() else {
                        unreachable!()
                    };
                    let action = match cursor.value() {
                        Value::String(name) => Some(name),
                        Value::Null if !unbind => None,
                        _ => return Err(invalid(line, &shortcut)),
                    };
                    if let Some(name) = &action
                        && !known(name)
                    {
                        return Err(Invalid::Unknown {
                            action: name.clone(),
                            line: Some(line),
                        });
                    }
                    let error = || Invalid::Shortcut {
                        line,
                        value: shortcut.clone(),
                    };
                    let mut keys = Vec::new();
                    for stroke in shortcut.split_whitespace() {
                        let key = Keystroke::parse_with_os(stroke, os).map_err(|_| error())?;
                        if !valid_key(&key, keys.is_empty(), context == "ProjectPanel") {
                            return Err(error());
                        }
                        keys.push(key);
                    }
                    if keys.is_empty() {
                        return Err(error());
                    }
                    if !unbind
                        && let Some(current) = &action
                        && let Some(previous) = next.lookup(context, &keys)
                    {
                        next.duplicate = Some(Duplicate {
                            previous: previous.into(),
                            current: current.clone(),
                            context: context.into(),
                            shortcut: shortcut.clone(),
                        });
                    }
                    next.entries.push(Entry {
                        line,
                        context: context.into(),
                        shortcut,
                        action,
                        unbind,
                        equivalents,
                        keys,
                    });
                }
            }
            next.entries[start..].sort_by_key(|entry| !entry.unbind);
        }
        *self = next;
        Ok(())
    }

    pub fn lookup(&self, context: &str, keys: &[Keystroke]) -> Option<&str> {
        self.entries
            .iter()
            .rev()
            .find(|entry| !entry.unbind && entry.context == context && entry.keys == keys)?
            .action
            .as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_shortcut_wins_only_in_its_context_and_failed_reload_is_atomic() {
        let mut map = Bindings::default();
        let known = |name: &str| matches!(name, "file_finder::Toggle" | "command_palette::Toggle");
        map.reload(r#"[
            {"context":"Workspace","bindings":{"cmd-shift-o":"file_finder::Toggle","cmd-shift-o":"command_palette::Toggle"}},
            {"context":"Editor","bindings":{"cmd-shift-o":"file_finder::Toggle"}}
        ]"#,OperatingSystem::Mac,known).unwrap();
        let keys = [Keystroke::parse("cmd-shift-o").unwrap()];
        assert_eq!(
            map.duplicate.as_ref().unwrap().previous,
            "file_finder::Toggle"
        );
        assert_eq!(map.lookup("Editor", &keys), Some("file_finder::Toggle"));
        assert_eq!(
            map.lookup("Workspace", &keys),
            Some("command_palette::Toggle")
        );
        assert!(
            matches!(map.reload("[\n?",OperatingSystem::Mac,known),Err(Invalid::Syntax(e)) if e.line()==2)
        );
        let invalid = r#"[
  {
    "context": "Workspace",
    "bindings": {
      "cmd-shift-o": "file_finder::Toggle",
      "cmd-shift-o": "workspace::AddFolderToProject"
    }
  }
]"#;
        assert!(matches!(
            map.reload(invalid, OperatingSystem::Mac, known),
            Err(Invalid::Unknown { line: Some(6), .. })
        ));
        assert_eq!(
            map.lookup("Workspace", &keys),
            Some("command_palette::Toggle")
        );
        assert!(matches!(
            map.reload(
                "[\n{\"bindings\":{\"j\":\"file_finder::Toggle\"}}]",
                OperatingSystem::Mac,
                known
            ),
            Err(Invalid::Shortcut { line: 2, .. })
        ));
        assert_eq!(
            map.lookup("Workspace", &keys),
            Some("command_palette::Toggle")
        );
        map.reload("[]", OperatingSystem::Mac, known).unwrap();
        assert_eq!(map.lookup("Workspace", &keys), None);
    }
}
