use super::ImportedTheme;
use gpui_kit::base::input::{DiagnosticColors, HighlightStyleResolver, InputEditorStyle};
use gpui_kit::component::{Colorize, Theme, ThemeConfig, ThemeMode, input::GutterStyle};
use gpui_kit::{App, BoxShadow, FontStyle, FontWeight, HighlightStyle, Hsla, Rgba, px};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, rc::Rc, sync::Arc};

const ROLES: &[(&str, &str)] = &[
    ("background", "background"),
    ("text", "foreground"),
    ("text.muted", "muted_foreground"),
    ("border", "border"),
    ("editor.background", "editor_background"),
    ("editor.foreground", "editor_foreground"),
    ("editor.gutter.background", "editor_gutter"),
    ("editor.line_number", "editor_line_number"),
    ("editor.active_line.background", "editor_active_line"),
    ("panel.background", "sidebar"),
    ("tab_bar.background", "tab_bar"),
    ("tab.active_background", "tab_active"),
    ("tab.inactive_background", "tab"),
];

const OPTIONAL: &[(&str, &str)] = &[
    ("text.placeholder", "input_placeholder"),
    ("text.accent", "primary"),
    ("border.focused", "ring"),
    ("border.selected", "list_active_border"),
    ("border.variant", "input"),
    ("pane_group.border", "sidebar_border"),
    ("scrollbar.thumb.background", "scrollbar_thumb"),
    ("link_text.hover", "link"),
    ("surface.background", "muted"),
    ("element.background", "secondary"),
    ("element.active", "secondary_hover"),
    ("ghost_element.hover", "accent"),
    ("editor.active_line_number", "editor_active_line_number"),
    ("editor.indent_guide", "editor_indent_guide"),
    ("search.match_background", "search_match_background"),
    ("title_bar.background", "title_bar"),
    ("status_bar.background", "status_bar"),
    ("elevated_surface.background", "popover"),
    ("element.hover", "list_hover"),
    ("element.selected", "list_active"),
    ("error", "danger"),
    ("error.background", "danger_bg"),
    ("warning", "warning"),
    ("warning.background", "warning_bg"),
    ("success", "success"),
    ("success.background", "success_bg"),
    ("info", "info"),
    ("info.background", "info_bg"),
];

const SYNTAX: &[(&str, &str)] = &[
    ("title", "syn_heading"),
    ("keyword", "syn_keyword"),
    ("string", "syn_string"),
    ("comment", "syn_comment"),
    ("variable", "syn_variable"),
    ("function", "syn_function"),
    ("type", "syn_function"),
    ("punctuation", "syn_punct"),
    ("link_text", "syn_string"),
    ("link_uri", "syn_string"),
    ("emphasis.strong", "syn_keyword"),
    ("text.code.span", "syn_string"),
];

type Colors = HashMap<&'static str, Hsla>;

pub struct Palette {
    pub dark: bool,
    name: String,
    colors: Colors,
    popover_shadow: [BoxShadow; 2],
    syntax: Arc<Syntax>,
}

#[derive(Clone, Default)]
struct Syntax(HashMap<String, HighlightStyle>);

impl HighlightStyleResolver for Syntax {
    fn style(&self, mut name: &str) -> Option<HighlightStyle> {
        loop {
            if let Some(style) = self.0.get(name) {
                return Some(*style);
            }
            if let Some((parent, _)) = name.rsplit_once('.') {
                name = parent;
                continue;
            }
            // テーマ固有の指定と親の指定を優先し、未定義の分類だけを補う。
            // Chỉ dùng màu dự phòng sau khi đã xét tên riêng và nhóm cha của theme.
            let role = match name {
                "tag" | "method" | "constructor" | "class" | "module" | "namespace" => "function",
                "attribute" | "property" | "parameter" | "field" | "identifier" | "label" => {
                    "variable"
                }
                "number" | "float" | "integer" | "boolean" | "constant" | "character" => "string",
                "conditional" | "repeat" | "exception" | "include" | "directive" | "storage" => {
                    "keyword"
                }
                "operator" | "delimiter" | "bracket" => "punctuation",
                "documentation" => "comment",
                "heading" => "title",
                _ => return None,
            };
            return self.0.get(role).copied();
        }
    }
}

#[derive(Default)]
struct Diagnostics {
    warnings: Vec<String>,
    invalid_colors: Vec<String>,
}

impl Diagnostics {
    fn color(&mut self, role: &str, value: Option<&Value>) -> Option<Hsla> {
        if let Some(color) = value.and_then(Value::as_str).and_then(parse_color) {
            return Some(color);
        }
        self.warnings.push(role.into());
        if value.is_some_and(|v| !v.is_null()) {
            self.invalid_colors.push(role.into());
        }
        None
    }
}

fn parse_color(raw: &str) -> Option<Hsla> {
    let raw = raw.trim();
    if let Some(hex) = raw.strip_prefix('#') {
        if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        return Rgba::try_from(raw).ok().map(Into::into);
    }
    let mut parts = raw
        .strip_prefix("rgba(")?
        .strip_suffix(')')?
        .split(',')
        .map(str::trim);
    let mut channel = || Some(f32::from(parts.next()?.parse::<u8>().ok()?) / 255.0);
    let (r, g, b) = (channel()?, channel()?, channel()?);
    let a = parts.next()?.parse::<f32>().ok()?;
    if parts.next().is_some() || !(0.0..=1.0).contains(&a) {
        return None;
    }
    Some(Rgba { r, g, b, a }.into())
}

// ブラウザーは枠線と選択色をガラス面に重ねてから背景と合成する。
// Trình duyệt ghép viền và màu chọn lên lớp kính trước khi trộn với nền.
#[cfg(target_os = "macos")]
fn sidebar_surface(background: Hsla, sidebar: Hsla, overlay: Hsla) -> Hsla {
    let base = Rgba::from(background);
    let layer = Rgba::from(sidebar);
    let top = Rgba::from(overlay);
    let alpha = (top.a * 255.).round();
    // 8 ビットの乗算済みアルファで、中間レイヤーの量子化を保つ。
    // Giữ bước lượng tử hóa của lớp trung gian với alpha nhân trước 8 bit.
    let over =
        |under: f32, above: f32| (above * alpha).round() + (under * (256. - alpha) / 256.).floor();
    let coverage = over((layer.a * 255.).round(), 1.);
    let gray = 0.213 * base.r + 0.715 * base.g + 0.072 * base.b;
    let channel = |bg: f32, fg: f32, tint: f32| {
        let saturated = (gray + 1.6 * (bg - gray)).clamp(0., 1.);
        let front = over((fg * layer.a * 255.).round(), tint);
        let back = (saturated * (255. - coverage)).round();
        ((front + back) / 255.).min(1.)
    };
    Rgba {
        r: channel(base.r, layer.r, top.r),
        g: channel(base.g, layer.g, top.g),
        b: channel(base.b, layer.b, top.b),
        a: base.a,
    }
    .into()
}

fn shadow_layer(layer: &str) -> Option<BoxShadow> {
    let mut parts = layer.splitn(4, ' ');
    let mut length = || parts.next()?.trim_end_matches("px").parse::<f32>().ok();
    let (x, y, blur) = (length()?, length()?, length()?);
    // CSS のぼかし半径は GPUI が受け取る標準偏差の 2 倍。
    // Bán kính mờ CSS bằng hai lần độ lệch chuẩn mà GPUI nhận.
    Some(BoxShadow::new(px(x), px(y), parse_color(parts.next()?)?).blur_radius(px(blur / 2.)))
}

impl Palette {
    fn chrome(dark: bool) -> (Colors, [BoxShadow; 2]) {
        // Zed にない装飾だけを分離し、テーマの色は必ず共通の変換処理を通す。
        // Chỉ tách trang trí ngoài schema Zed để mọi màu theme đi qua cùng bộ chuyển đổi.
        type Chrome = HashMap<&'static str, [&'static str; 2]>;
        static CHROME: std::sync::LazyLock<Chrome> = std::sync::LazyLock::new(|| {
            serde_json::from_str(include_str!("../../assets/tokens/chrome.json"))
                .expect("Token trang trí không hợp lệ")
        });
        let mode = usize::from(dark);
        let mut colors = Colors::new();
        for (&role, pair) in CHROME.iter() {
            if role != "popover_shadow" {
                colors.insert(
                    role,
                    parse_color(pair[mode]).expect("Token màu không hợp lệ"),
                );
            }
        }
        let (ambient, edge) = CHROME["popover_shadow"][mode]
            .split_once(", ")
            .expect("Thiếu lớp bóng hộp thoại");
        // CSS は先頭の影が最前面だが、GPUI は末尾の影を最後に描く。
        // CSS đặt lớp đầu lên trên, còn GPUI vẽ lớp cuối lên trên.
        let shadow = [edge, ambient]
            .map(|layer| shadow_layer(layer).expect("Token bóng hộp thoại không hợp lệ"));
        (colors, shadow)
    }

    pub fn color(&self, token: &str) -> Hsla {
        self.colors[token]
    }

    pub fn popover_shadow(&self) -> Vec<BoxShadow> {
        self.popover_shadow.to_vec()
    }

    pub(super) fn resolve(
        name: &str,
        dark: bool,
        style: &Map<String, Value>,
        base: Option<&Palette>,
    ) -> ImportedTheme {
        let mut diagnostics = Diagnostics::default();
        let (mut colors, popover_shadow) = match base {
            Some(palette) => (palette.colors.clone(), palette.popover_shadow.clone()),
            None => Self::chrome(dark),
        };
        for &(key, role) in ROLES {
            if let Some(color) = diagnostics.color(key, style.get(key)) {
                colors.insert(role, color);
                match key {
                    "text" => {
                        colors.insert("sidebar_foreground", color);
                        colors.insert("tab_active_foreground", color);
                        colors.insert("secondary_foreground", color);
                        colors.insert("accent_foreground", color);
                    }
                    "text.muted" => {
                        colors.insert("tab_foreground", color);
                    }
                    _ => {}
                }
            }
        }
        for &(key, role) in OPTIONAL {
            if let Some(value) = style.get(key).filter(|v| !v.is_null())
                && let Some(color) = diagnostics.color(key, Some(value))
            {
                colors.insert(role, color);
            }
        }
        let known = &super::BUILTIN["themes"][0]["style"];
        for key in style.keys() {
            if !matches!(
                key.as_str(),
                "players" | "syntax" | "terminal" | "collaboration"
            ) && !key.starts_with("terminal.")
                && !key.starts_with("collaboration.")
                && known.get(key).is_none()
            {
                diagnostics.warnings.push(key.clone());
            }
        }
        let player = style.get("players").and_then(|v| v.get(0));
        for (property, role) in [("cursor", "caret"), ("selection", "selection")] {
            let key = format!("players[0].{property}");
            if let Some(color) = diagnostics.color(&key, player.and_then(|p| p.get(property))) {
                colors.insert(role, color);
            }
        }
        let mut syntax = base.map(|p| p.syntax.clone()).unwrap_or_default();
        if let Some(captures) = style.get("syntax").and_then(Value::as_object) {
            for (capture, entry) in captures {
                let syntax = Arc::make_mut(&mut syntax);
                syntax.refine(capture, entry, &mut diagnostics);
                if let Some((_, role)) = SYNTAX.iter().find(|(key, _)| *key == capture)
                    && let Some(color) = syntax.style(capture).and_then(|s| s.color)
                {
                    colors.insert(role, color);
                }
            }
        } else {
            diagnostics.warnings.push("syntax".into());
        }
        colors.insert("switch", colors["input"]);
        colors.insert("progress_bar", colors["info"]);
        // 両モードで明色テーマのフォーカスリングを使う。
        // Tay kéo dùng màu viền tiêu điểm sáng ở cả hai chế độ.
        if base.is_none() {
            let resize = known["border.focused"]
                .as_str()
                .and_then(parse_color)
                .expect("Thiếu màu viền tiêu điểm sáng");
            colors.insert("sidebar_resize", resize);
        }
        for (role, token) in [
            ("sidebar_surface", "sidebar"),
            ("sidebar_divider", "sidebar_border"),
            ("sidebar_selected", "list_active"),
            ("sidebar_hover", "list_hover"),
        ] {
            let color = colors[token];
            #[cfg(target_os = "macos")]
            let color = sidebar_surface(
                colors["background"],
                colors["sidebar"],
                if token == "sidebar" {
                    Hsla::default()
                } else {
                    color
                },
            );
            colors.insert(role, color);
        }
        ImportedTheme {
            name: name.into(),
            dark,
            warnings: diagnostics.warnings,
            invalid_colors: diagnostics.invalid_colors,
            palette: Rc::new(Self {
                dark,
                name: name.into(),
                colors,
                popover_shadow,
                syntax,
            }),
        }
    }

    pub(super) fn kit_config(&self) -> Rc<ThemeConfig> {
        let mut config = ThemeConfig::default();
        config.name = self.name.clone().into();
        config.mode = if self.dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        macro_rules! map_colors {
            ($($role:ident),+ $(,)?) => {
                $(config.colors.$role = Some(self.color(stringify!($role)).to_hex().into());)+
            };
        }
        map_colors!(
            background,
            foreground,
            border,
            input,
            ring,
            muted,
            muted_foreground,
            primary,
            primary_hover,
            primary_foreground,
            secondary,
            secondary_hover,
            secondary_foreground,
            accent,
            accent_foreground,
            danger,
            danger_foreground,
            warning,
            success,
            info,
            link,
            popover,
            overlay,
            sidebar,
            sidebar_foreground,
            sidebar_border,
            list_hover,
            list_active,
            list_active_border,
            title_bar,
            title_bar_border,
            tab_bar,
            tab,
            tab_active,
            tab_foreground,
            tab_active_foreground,
            status_bar,
            selection,
            caret,
            scrollbar_thumb,
            switch,
            progress_bar,
            window_border,
        );
        let mut highlight = gpui_kit::component::highlighter::HighlightThemeStyle::default();
        highlight.editor_background = Some(self.color("editor_background"));
        highlight.editor_foreground = Some(self.color("editor_foreground"));
        highlight.editor_gutter_background = Some(self.color("editor_gutter"));
        highlight.editor_active_line = Some(self.color("editor_active_line"));
        highlight.editor_line_number = Some(self.color("editor_line_number"));
        highlight.editor_active_line_number = Some(self.color("editor_active_line_number"));
        let mut syntax = Map::new();
        for (capture, style) in &self.syntax.0 {
            let key = if capture == "comment.doc" {
                "comment_doc"
            } else {
                capture
            };
            let font = style.font_style.map(|value| match value {
                FontStyle::Normal => "normal",
                FontStyle::Italic | FontStyle::Oblique => "italic",
            });
            syntax.insert(
                key.into(),
                json!({
                    "color": style.color,
                    "font_style": font,
                    "font_weight": style.font_weight.map(|weight| weight.0 as u16),
                }),
            );
        }
        highlight.syntax =
            serde_json::from_value(Value::Object(syntax)).expect("Kiểu chữ Kit không hợp lệ");
        config.highlight = Some(highlight);
        Rc::new(config)
    }

    pub fn apply(&self, cx: &mut App) {
        let config = self.kit_config();
        static SF_MONO: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let sf_mono = *SF_MONO.get_or_init(|| {
            cx.text_system()
                .all_font_names()
                .iter()
                .any(|name| name == "SF Mono")
        });
        let mono = Theme::global(cx).mono_font_family.clone();
        Theme::update(cx, |theme| {
            theme.apply_config(&config);
            theme.mono_font_family = if sf_mono { "SF Mono".into() } else { mono };
            // 16進表記で丸められた透過率を元の値に戻す。
            // Giữ đúng độ trong suốt ban đầu vì chuỗi hex làm tròn kênh alpha.
            theme.colors.window_border = self.color("window_border");
            theme.colors.ring = self.color("ring");
            theme.colors.overlay = self.color("overlay");
            theme.colors.sidebar = self.color("sidebar");
            theme.colors.sidebar_border = self.color("sidebar_border");
            theme.colors.list_hover = self.color("list_hover");
            theme.colors.list_active = self.color("list_active");
            theme.colors.list_active_border = self.color("list_active_border");
            theme.colors.title_bar = self.color("title_bar");
            theme.colors.title_bar_border = self.color("title_bar_border");
            theme.colors.selection = self.color("selection");
            theme.colors.scrollbar_thumb = self.color("scrollbar_thumb");
            theme.tokens = theme.colors.into();
        });
    }

    pub fn gutter_style(&self) -> GutterStyle {
        GutterStyle::default()
            .with_line_number_font_size(gpui_kit::px(12.))
            .with_line_number_color(self.color("editor_line_number"))
            .with_active_line_number_color(self.color("editor_active_line_number"))
    }

    pub fn editor_style(&self) -> InputEditorStyle {
        InputEditorStyle {
            foreground: self.color("editor_foreground"),
            muted_foreground: self.color("muted_foreground"),
            background: self.color("editor_background"),
            border: self.color("border"),
            selection: self.color("selection"),
            caret: self.color("caret"),
            diagnostics: DiagnosticColors {
                error: self.color("danger"),
                warning: self.color("warning"),
                info: self.color("info"),
                hint: self.color("muted_foreground"),
            },
            highlight_styles: self.syntax.clone(),
            editor_active_line: Some(self.color("editor_active_line")),
            editor_gutter_background: Some(self.color("editor_gutter")),
            editor_invisible: None,
            fold_icon_renderer: None,
        }
    }
}

impl Syntax {
    fn refine(&mut self, capture: &str, entry: &Value, diagnostics: &mut Diagnostics) {
        let Some(properties) = entry.as_object().filter(|_| !capture.is_empty()) else {
            diagnostics.warnings.push(format!("syntax.{capture}"));
            return;
        };
        for key in properties.keys() {
            if !matches!(
                key.as_str(),
                "color"
                    | "foreground"
                    | "background_color"
                    | "background"
                    | "font_style"
                    | "font_weight"
            ) {
                diagnostics.warnings.push(format!("syntax.{capture}.{key}"));
            }
        }
        let mut style = self.style(capture).unwrap_or_default();
        for (key, alias, field) in [
            ("color", "foreground", &mut style.color),
            (
                "background_color",
                "background",
                &mut style.background_color,
            ),
        ] {
            if let Some(value) = entry
                .get(key)
                .or_else(|| entry.get(alias))
                .filter(|v| !v.is_null())
                && let Some(color) =
                    diagnostics.color(&format!("syntax.{capture}.{key}"), Some(value))
            {
                *field = Some(color);
            }
        }
        if !entry["font_style"].is_null() {
            match entry["font_style"].as_str() {
                Some("normal") => style.font_style = Some(FontStyle::Normal),
                Some("italic") => style.font_style = Some(FontStyle::Italic),
                Some("oblique") => style.font_style = Some(FontStyle::Oblique),
                _ => diagnostics
                    .warnings
                    .push(format!("syntax.{capture}.font_style")),
            }
        }
        if !entry["font_weight"].is_null() {
            match entry["font_weight"].as_u64() {
                Some(weight @ 100..=900) if weight % 100 == 0 => {
                    style.font_weight = Some(FontWeight(weight as f32))
                }
                _ => diagnostics
                    .warnings
                    .push(format!("syntax.{capture}.font_weight")),
            }
        }
        self.0.insert(capture.into(), style);
    }
}
