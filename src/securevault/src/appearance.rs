pub mod app_dialog;
mod editor;
mod palette;
#[cfg(test)]
mod tests;

pub use editor::{configure_editor, syntax_language};
pub use palette::Palette;

use serde_json::Value;
use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::Path,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

pub fn system_medium(cx: &gpui_kit::App) -> gpui_kit::FontWeight {
    use gpui_kit::{Font, FontWeight};
    if cfg!(target_os = "macos") {
        let face = |weight| {
            cx.text_system().resolve_font(&Font {
                weight,
                ..Font::default()
            })
        };
        // macOS で 500 が Regular に戻る場合だけ、直上の Medium を選び、Semibold は避ける。
        // Khi macOS trả Regular cho 500, chọn mặt chữ Medium kế tiếp, không dùng Semibold.
        if face(FontWeight::MEDIUM) == face(FontWeight::NORMAL) {
            let next = FontWeight(FontWeight::MEDIUM.0 + 1.);
            if face(next) != face(FontWeight::SEMIBOLD) {
                return next;
            }
        }
    }
    FontWeight::MEDIUM
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Choice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone)]
pub struct ImportedTheme {
    pub name: String,
    pub dark: bool,
    pub warnings: Vec<String>,
    pub invalid_colors: Vec<String>,
    palette: Rc<Palette>,
}

impl ImportedTheme {
    pub fn palette(&self) -> &Palette {
        &self.palette
    }
}

#[derive(Clone)]
pub struct Appearance {
    choice: Choice,
    pub vietnamese: bool,
    light: Option<usize>,
    dark: Option<usize>,
    defaults: [Rc<Palette>; 2],
    families: Vec<Rc<Value>>,
    themes: Rc<Vec<ImportedTheme>>,
}

static BUILTIN: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    parse_family(include_bytes!("../assets/themes/securevault.json").to_vec())
        .expect("Theme SecureVault không hợp lệ")
});

thread_local! {
    static DEFAULTS: [Rc<Palette>; 2] = {
        let themes = Appearance::resolve_family(&BUILTIN, None)
            .expect("Family SecureVault không hợp lệ");
        let [light, dark] = themes.as_slice() else {
            panic!("Cần đúng hai theme SecureVault");
        };
        assert!(!light.dark && dark.dark);
        [light.palette.clone(), dark.palette.clone()]
    };
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            choice: Choice::System,
            vietnamese: false,
            light: None,
            dark: None,
            defaults: DEFAULTS.with(Clone::clone),
            families: Vec::new(),
            themes: Rc::default(),
        }
    }
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn name(value: &Value) -> io::Result<&str> {
    value["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(invalid)
}

impl Appearance {
    pub fn choice(&self) -> Choice {
        self.choice
    }

    pub fn select(&mut self, choice: Choice) -> io::Result<()> {
        self.choice = choice;
        Ok(())
    }

    pub fn family_name(&self) -> &str {
        self.families
            .last()
            .and_then(|v| v["name"].as_str())
            .unwrap_or_default()
    }

    pub fn themes(&self) -> &[ImportedTheme] {
        &self.themes
    }

    pub fn pair(&self) -> (Option<usize>, Option<usize>) {
        (self.light, self.dark)
    }

    pub fn set_pair(&mut self, light: Option<usize>, dark: Option<usize>) -> io::Result<()> {
        for (index, is_dark) in [(light, false), (dark, true)] {
            if let Some(i) = index
                && self.themes.get(i).is_none_or(|theme| theme.dark != is_dark)
            {
                return Err(invalid());
            }
        }
        (self.light, self.dark) = (light, dark);
        Ok(())
    }

    pub fn reset(&mut self) {
        (self.light, self.dark) = (None, None);
    }

    pub fn palette(&self, system_dark: bool) -> &Palette {
        let dark = match self.choice {
            Choice::System => system_dark,
            Choice::Light => false,
            Choice::Dark => true,
        };
        match if dark { self.dark } else { self.light } {
            Some(i) => &self.themes[i].palette,
            None => &self.defaults[usize::from(dark)],
        }
    }

    pub fn import(&mut self, path: &Path) -> io::Result<()> {
        self.add_family(Self::read_family(path)?)
    }

    pub fn read_family(path: &Path) -> io::Result<Value> {
        parse_family(fs::read(path)?)
    }

    pub fn add_family(&mut self, family: Value) -> io::Result<()> {
        let themes = Self::resolve_family(&family, Some(&self.defaults))?;
        self.families.push(Rc::new(family));
        Rc::make_mut(&mut self.themes).extend(themes);
        Ok(())
    }

    fn resolve_family(
        family: &Value,
        defaults: Option<&[Rc<Palette>; 2]>,
    ) -> io::Result<Vec<ImportedTheme>> {
        name(family)?;
        for key in ["author", "$schema"] {
            if family
                .get(key)
                .is_some_and(|v| !v.is_string() && !v.is_null())
            {
                return Err(invalid());
            }
        }
        let entries = family["themes"]
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or_else(invalid)?;
        let mut themes = Vec::with_capacity(entries.len());
        for entry in entries {
            let dark = match entry["appearance"].as_str() {
                Some("light") => false,
                Some("dark") => true,
                _ => return Err(invalid()),
            };
            let style = entry["style"].as_object().ok_or_else(invalid)?;
            let base = defaults.map(|pair| pair[usize::from(dark)].as_ref());
            themes.push(Palette::resolve(name(entry)?, dark, style, base));
        }
        Ok(themes)
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        Self::decode(&bytes)
    }

    fn decode(bytes: &[u8]) -> io::Result<Self> {
        let mut data: Value = serde_json::from_slice(bytes)?;
        let mut state = Self::default();
        let choice = match data["choice"].as_str() {
            Some("system") => Choice::System,
            Some("light") => Choice::Light,
            Some("dark") => Choice::Dark,
            _ => return Err(invalid()),
        };
        for family in data["families"]
            .as_array_mut()
            .ok_or_else(invalid)?
            .drain(..)
        {
            state.add_family(family)?;
        }
        let selected = |key: &str| -> io::Result<Option<usize>> {
            match data.get(key).ok_or_else(invalid)? {
                Value::Null => Ok(None),
                value => value
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .map(Some)
                    .ok_or_else(invalid),
            }
        };
        state.set_pair(selected("light")?, selected("dark")?)?;
        state.select(choice)?;
        if let Some(language) = data.get("language") {
            state.vietnamese = match language.as_str() {
                Some("en") => false,
                Some("vi") => true,
                _ => return Err(invalid()),
            };
        }
        Ok(state)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = path.parent().ok_or_else(invalid)?;
        fs::create_dir_all(parent)?;
        let temp = parent.join(format!(
            ".appearance-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let file = File::create_new(&temp)?;
        let result = (|| {
            let mut out = BufWriter::new(file);
            let choice = match self.choice {
                Choice::System => "system",
                Choice::Light => "light",
                Choice::Dark => "dark",
            };
            let language = if self.vietnamese { "vi" } else { "en" };
            write!(
                out,
                "{{\"choice\":\"{choice}\",\"language\":\"{language}\",\"light\":"
            )?;
            serde_json::to_writer(&mut out, &self.light)?;
            out.write_all(b",\"dark\":")?;
            serde_json::to_writer(&mut out, &self.dark)?;
            out.write_all(b",\"families\":[")?;
            for (index, family) in self.families.iter().enumerate() {
                if index != 0 {
                    out.write_all(b",")?;
                }
                serde_json::to_writer(&mut out, family.as_ref())?;
            }
            out.write_all(b"]}")?;
            out.flush()?;
            out.get_ref().sync_all()?;
            drop(out);
            // 保存用の外枠で JSON の深さ制限を超える場合は元の設定を残す。
            // Giữ cấu hình cũ nếu lớp bọc khi lưu làm JSON vượt giới hạn độ sâu.
            Self::decode(&fs::read(&temp)?)?;
            fs::rename(&temp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}

// 空白で置換し、コメントの前後の値が結合しないようにする。
// Thay bằng khoảng trắng để hai giá trị ở hai bên chú thích không dính vào nhau.
fn parse_family(mut bytes: Vec<u8>) -> io::Result<Value> {
    let mut i = 0;
    let mut previous = None;
    let mut trailing = None;
    while i < bytes.len() {
        let ch = bytes[i];
        match ch {
            b' ' | b'\t' | b'\n' | b'\r' => {
                i += 1;
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && !matches!(bytes[i], b'\n' | b'\r') {
                    bytes[i] = b' ';
                    i += 1;
                }
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let Some(offset) = bytes[i + 2..].windows(2).position(|x| x == b"*/") else {
                    // 最初の構文エラーの位置を保つため、閉じていないコメントはパーサーに渡す。
                    // Giữ nguyên chú thích chưa đóng để bộ phân tích báo đúng vị trí lỗi cú pháp đầu tiên.
                    break;
                };
                let end = i + 4 + offset;
                for byte in &mut bytes[i..end] {
                    if !matches!(*byte, b'\r' | b'\n') {
                        *byte = b' ';
                    }
                }
                i = end;
                continue;
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
            }
            b']' | b'}' => {
                if let Some(comma) = trailing {
                    bytes[comma] = b' ';
                }
            }
            _ => {}
        }
        trailing = (ch == b',' && !matches!(previous, None | Some(b'[' | b'{' | b',' | b':')))
            .then_some(i);
        previous = Some(ch);
        i += 1;
    }
    Ok(serde_json::from_slice(&bytes)?)
}
