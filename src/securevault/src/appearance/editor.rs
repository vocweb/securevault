use super::Palette;
use gpui_kit::component::{
    highlighter::{LanguageRegistry, SyntaxHighlighter},
    input::{
        EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
        InputHighlighterFactory, Rope, RopeExt,
    },
};
use gpui_kit::{Context, HighlightStyle, SharedString, Task, Window};
use std::{
    cell::RefCell,
    ops::Range,
    rc::Rc,
    sync::{Arc, Weak},
    time::Duration,
};

// Kit の標準 ThemeStyle には背景色がないため、Base の描画時に完全なスタイルを渡す。
// ThemeStyle của Kit không có màu nền nên cần truyền đủ kiểu chữ khi Base vẽ.
pub fn configure_editor(state: &mut EditorState, palette: &Palette) {
    thread_local! {
        static FACTORY: InputHighlighterFactory = Rc::new(|language| {
            Some(Box::new(Highlighter::new(language)) as Box<dyn InputHighlighter>)
        });
    }
    state.ensure_highlighter_factory(FACTORY.with(Rc::clone));
    let mut style = palette.editor_style();
    // Kit の行背景は行番号まで塗るため、本文だけをビュー側で描く。
    // Kit tô nền cả cột số dòng nên view sẽ chỉ tô phần nội dung.
    style.editor_active_line = None;
    state.set_editor_style(style);
}

pub fn syntax_language(path: Option<&std::path::Path>) -> &'static str {
    use std::{collections::HashMap, sync::LazyLock};
    type Index = HashMap<String, &'static str>;
    static NAMES: LazyLock<(Index, Index)> = LazyLock::new(|| {
        let manifest: HashMap<&str, serde_json::Value> =
            serde_json::from_str(include_str!("../../assets/languages.json")).unwrap();
        let index = |key: &str| {
            let mut names = Index::new();
            for (&language, spec) in &manifest {
                for name in spec[key].as_array().unwrap() {
                    let name = name.as_str().unwrap().to_ascii_lowercase();
                    assert!(names.insert(name, language).is_none());
                }
            }
            names
        };
        (index("filenames"), index("extensions"))
    });
    let Some(path) = path else {
        return "plaintext";
    };
    let lookup = |names: &'static Index, name: &std::ffi::OsStr| {
        names.get(&name.to_str()?.to_ascii_lowercase()).copied()
    };
    path.file_name()
        .and_then(|name| lookup(&NAMES.0, name))
        .or_else(|| lookup(&NAMES.1, path.extension()?))
        .unwrap_or("plaintext")
}

fn syntax_parser(language: &str) -> SyntaxHighlighter {
    // Kit の GraphQL 文法には強調規則がなく、Markdown 内でも同じ規則が必要になる。
    // Kit thiếu truy vấn tô màu GraphQL, kể cả khi nhúng trong Markdown.
    static GRAPHQL: std::sync::Once = std::sync::Once::new();
    GRAPHQL.call_once(|| {
        let registry = LanguageRegistry::singleton();
        let Some(mut grammar) = registry.language("graphql") else {
            return;
        };
        grammar.highlights = r#"
            (operation_type) @keyword
            (named_type) @type
            (field (name) @property)
            (variable) @variable
            (comment) @comment
            (string_value) @string
            [(int_value) (float_value)] @number
            (boolean_value) @boolean
        "#
        .into();
        registry.register("graphql", &grammar);
    });
    if language != "markdown" {
        return SyntaxHighlighter::new(language);
    }
    // 標準の Markdown は見出し記号と引用を同じ色で扱うため、専用のキャプチャを使う。
    // Markdown mặc định gộp dấu tiêu đề và trích dẫn nên cần tách vai trò màu.
    const NAME: &str = "securevault-markdown";
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let registry = LanguageRegistry::singleton();
        let Some(mut grammar) = registry.language("markdown") else {
            return;
        };
        // Kit はフェンスの言語名を完全一致で探す。別名は同じ文法とクエリを共有する。
        // Kit so khớp chính xác tên ngôn ngữ. Bí danh viết hoa dùng chung grammar và truy vấn.
        for name in registry.languages() {
            if let Some(config) = registry.language(&name).filter(|c| c.has_grammar()) {
                registry.register(&name.to_ascii_uppercase(), &config);
            }
        }
        // PHP のフェンスには開始タグが不要だが、通常の PHP ファイルは HTML も含む。
        // Khối PHP trong Markdown không cần thẻ mở, còn tệp PHP thường có thể xen HTML.
        if let Some(mut php) = registry.language("php") {
            php.name = "securevault-php-block".into();
            php.language = Some(tree_sitter_php::LANGUAGE_PHP_ONLY.into());
            php.injections = SharedString::default();
            php.highlights = format!(
                "{}\n[\"=\" \"->\" \"::\" \"(\" \")\" \";\" \",\"] @punctuation",
                php.highlights
            )
            .into();
            registry.register(&php.name, &php);
        }
        if let Some(mut inline) = registry.language("markdown_inline") {
            inline.name = "securevault-inline".into();
            inline.highlights = r#"
            (strong_emphasis) @emphasis.strong
            (emphasis) @emphasis
            (code_span) @text.code.span
            (inline_link) @link_text
            [(link_destination) (uri_autolink)] @link_uri
            [(link_label) (link_text) (image_description)] @link_text
        "#
            .into();
            registry.register(&inline.name, &inline);
        }
        grammar.name = NAME.into();
        grammar.injections = r#"
            ((fenced_code_block (info_string (language) @_lang) (code_fence_content) @injection.content)
                (#match? @_lang "^[Pp][Hh][Pp]$")
                (#set! injection.language "securevault-php-block"))
            ((fenced_code_block (info_string (language) @injection.language) (code_fence_content) @injection.content)
                (#not-match? @injection.language "^[Pp][Hh][Pp]$"))
            ((html_block) @injection.content (#set! injection.language "html"))
            ((inline) @injection.content (#set! injection.language "securevault-inline"))
        "#.into();
        grammar.highlights = r#"
            [(atx_heading) (setext_heading)] @title
            [(list_marker_minus) (list_marker_plus) (list_marker_star)
             (list_marker_dot) (list_marker_parenthesis) (task_list_marker_checked)
             (task_list_marker_unchecked) (thematic_break) (pipe_table)
             (fenced_code_block_delimiter) (info_string)] @punctuation
            (block_quote) @comment
            (link_destination) @link_uri
            (link_label) @link_text
            (backslash_escape) @string.escape
        "#
        .into();
        registry.register(NAME, &grammar);
    });
    SyntaxHighlighter::new(NAME)
}

struct Highlighter {
    language: SharedString,
    parser: Rc<RefCell<Option<SyntaxHighlighter>>>,
    pending: Option<Task<()>>,
    generation: Option<Arc<()>>,
}

impl Highlighter {
    fn new(language: &str) -> Self {
        let language = LanguageRegistry::singleton()
            .language(language)
            .filter(|grammar| grammar.has_grammar())
            .map_or_else(|| "plaintext".into(), |grammar| grammar.name);
        Self {
            language,
            parser: Rc::default(),
            pending: None,
            generation: None,
        }
    }

    fn begin_request(&mut self) -> Request {
        let generation = self.generation.insert(Arc::new(()));
        Request(Arc::downgrade(generation))
    }
}

// Undo や言語切替では内容が同一でも古い解析結果を採用できない。
// Khi Undo hoặc đổi ngôn ngữ, nội dung có thể giống hệt nhưng kết quả cũ đã hết hiệu lực.
struct Request(Weak<()>);

impl Request {
    fn active(&self) -> bool {
        self.0.strong_count() != 0
    }

    fn accepts(&self, snapshot: &Rope, current: &Rope) -> bool {
        self.active() && snapshot == current
    }

    fn parse_background(
        &self,
        language: &str,
        previous: Option<SyntaxHighlighter>,
        edit: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        budget: Duration,
    ) -> Option<(Option<SyntaxHighlighter>, Vec<FoldRange>)> {
        if !self.active() {
            return None;
        }
        let parser = parse(language, previous, edit, text, budget);
        if !self.active() {
            return None;
        }
        let folds = if !folding {
            Vec::new()
        } else if let Some(parser) = &parser {
            fold_ranges(parser, 0..usize::MAX)
        } else {
            indent_folds(text, self)
        };
        Some((parser, folds))
    }
}

fn parse(
    language: &str,
    previous: Option<SyntaxHighlighter>,
    edit: Option<InputEdit>,
    text: &Rope,
    budget: Duration,
) -> Option<SyntaxHighlighter> {
    if language == "plaintext" || text.len() > u32::MAX as usize {
        return None;
    }
    let edit = edit.filter(|_| previous.is_some()).map(to_edit);
    let mut parser = previous.unwrap_or_else(|| syntax_parser(language));
    // タイムアウト時に Kit が保持する古い木は新しい本文に適用しない。
    // Khi quá hạn, Kit giữ cây cũ. Không dùng lại các vị trí đó trên văn bản mới.
    (parser.update(edit, text, Some(budget)) && parser.tree().is_some()).then_some(parser)
}

fn to_edit(edit: InputEdit) -> tree_sitter::InputEdit {
    let point = |p: gpui_kit::component::input::Point| tree_sitter::Point::new(p.row, p.column);
    tree_sitter::InputEdit {
        start_byte: edit.start_byte,
        old_end_byte: edit.old_end_byte,
        new_end_byte: edit.new_end_byte,
        start_position: point(edit.start_position),
        old_end_position: point(edit.old_end_position),
        new_end_position: point(edit.new_end_position),
    }
}

fn batch_edit(before: &Rope, edits: &[(InputEdit, Rope)]) -> InputEdit {
    // 各編集で変わらなかった接頭部と接尾部を残し、一度だけ再解析する。
    // Giữ phần đầu và cuối không bị lần sửa nào chạm tới để chỉ phân tích lại một lần.
    let (_, after) = edits.last().unwrap();
    let (start_byte, suffix) = edits.iter().fold(
        (before.len(), before.len()),
        |(start, suffix), (edit, text)| {
            (
                start.min(edit.start_byte),
                suffix.min(text.len() - edit.new_end_byte),
            )
        },
    );
    let old_end_byte = before.len() - suffix;
    let new_end_byte = after.len() - suffix;
    InputEdit {
        start_byte,
        old_end_byte,
        new_end_byte,
        start_position: before.offset_to_point(start_byte),
        old_end_position: before.offset_to_point(old_end_byte),
        new_end_position: after.offset_to_point(new_end_byte),
    }
}

impl InputHighlighter for Highlighter {
    fn language(&self) -> SharedString {
        self.language.clone()
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        self.generation.take();
        let queued = self.pending.take().is_some();
        let mut previous = self.parser.take();
        if text.len() == 0 || (self.language.as_ref() == "plaintext" && !folding) {
            return;
        }
        // 解析が追いつかない間は、キー入力ごとに文法を再構築しない。
        // Khi tác vụ nền chưa theo kịp, tránh khởi tạo lại grammar sau mỗi phím.
        let waiting = queued && previous.is_none();
        if !waiting && self.language.as_ref() != "plaintext" && text.len() <= 256 * 1024 {
            let budget = Duration::from_millis(if previous.is_some() { 2 } else { 16 });
            if let Some(parser) = parse(&self.language, previous.take(), edit, text, budget) {
                self.parser.replace(Some(parser));
                return;
            }
        }
        let request = self.begin_request();
        let target = self.parser.clone();
        let language = self.language.clone();
        let text = text.clone();
        self.pending = Some(cx.spawn_in(window, async move |entity, cx| {
            if waiting || edit.is_some() {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
            }
            let (request, text, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = request.parse_background(
                        &language,
                        previous,
                        edit,
                        &text,
                        folding,
                        Duration::from_millis(250),
                    );
                    (request, text, result)
                })
                .await;
            let Some((parser, folds)) = result else {
                return;
            };
            let _ = entity.update(cx, |state, cx| {
                if request.accepts(&text, state.text()) {
                    *target.borrow_mut() = parser;
                    state.apply_highlighter_fold_candidates(folds, cx);
                }
            });
        }));
    }

    fn update_batch(
        &mut self,
        edits: &[(InputEdit, Rope)],
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        if let Some((_, text)) = edits.last() {
            let edit = self
                .parser
                .borrow()
                .as_ref()
                .map(|parser| batch_edit(parser.text(), edits));
            self.update(edit, text, folding, window, cx);
        }
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        match self.parser.borrow().as_ref() {
            Some(parser) => parser.styles(range, resolver),
            None => vec![(range.clone(), HighlightStyle::default())],
        }
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        self.parser
            .borrow()
            .as_ref()
            .map(|p| fold_ranges(p, 0..usize::MAX))
            .unwrap_or_default()
    }

    fn fold_ranges_for_edit(&self, bytes: Range<usize>, text: &Rope) -> Vec<FoldRange> {
        let first = text.offset_to_point(bytes.start.min(text.len())).row;
        let last = text.offset_to_point(bytes.end.min(text.len())).row;
        self.parser
            .borrow()
            .as_ref()
            .map(|p| fold_ranges(p, first..last + 1))
            .unwrap_or_default()
    }
}

fn indent_folds(text: &Rope, request: &Request) -> Vec<FoldRange> {
    let mut ranges: Vec<FoldRange> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut previous = None;
    for (row, line) in text.iter_lines().enumerate() {
        if !request.active() {
            return Vec::new();
        }
        let mut chars = line.chars().peekable();
        let mut indent = 0;
        while let Some(c) = chars.next_if(|c| matches!(c, ' ' | '\t')) {
            indent += if c == '\t' { 4 - indent % 4 } else { 1 };
        }
        if matches!(chars.peek(), None | Some('\r' | '\n')) {
            continue;
        }
        if let Some((last, depth)) = previous {
            while let Some(&(parent, index)) = stack.last() {
                if parent < indent {
                    break;
                }
                stack.pop();
                ranges[index].end_line = last + 1;
            }
            if depth < indent {
                stack.push((depth, ranges.len()));
                ranges.push(FoldRange::new(last, text.lines_len()));
            }
        }
        previous = Some((row, indent));
    }
    if let Some((last, _)) = previous {
        for (_, index) in stack {
            ranges[index].end_line = last + 1;
        }
    }
    ranges
}

fn fold_ranges(parser: &SyntaxHighlighter, rows: Range<usize>) -> Vec<FoldRange> {
    let Some(tree) = parser.tree() else {
        return Vec::new();
    };
    let mut cursor = tree.walk();
    let mut ranges = Vec::new();
    if !cursor.goto_first_child() {
        return ranges;
    }
    loop {
        let node = cursor.node();
        let start = node.start_position().row;
        let end = node.end_position();
        if start < rows.end && end.row >= rows.start && start < end.row {
            let exclusive = end.row + usize::from(end.column != 0);
            if node.is_named()
                && exclusive > start + 1
                && ranges
                    .last()
                    .is_none_or(|r: &FoldRange| r.start_line != start)
            {
                ranges.push(FoldRange::new(start, exclusive));
            }
            if cursor.goto_first_child() {
                continue;
            }
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return ranges;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_colors(parser: &SyntaxHighlighter, source: &str, tokens: &[(&str, Option<&str>)]) {
        assert_eq!(parser.text().to_string(), source);
        let appearance = crate::appearance::Appearance::default();
        for dark in [false, true] {
            let p = appearance.palette(dark);
            let style = p.editor_style();
            let spans = parser.styles(&(0..source.len()), style.highlight_styles.as_ref());
            let mut end = 0;
            for (range, _) in &spans {
                assert_eq!(range.start, end);
                assert!(source.get(range.clone()).is_some());
                end = range.end;
            }
            assert_eq!(end, source.len());
            for &(token, role) in tokens {
                let offset = source.find(token).unwrap();
                let span = spans.iter().find(|(r, _)| r.contains(&offset)).unwrap();
                assert_eq!(span.1.color, role.map(|r| p.color(r)), "{token}: {source}");
            }
        }
    }

    fn replace(text: &mut Rope, range: Range<usize>, with: &str) -> InputEdit {
        let start_position = text.offset_to_point(range.start);
        let old_end_position = text.offset_to_point(range.end);
        text.replace(range.clone(), with);
        let new_end_byte = range.start + with.len();
        InputEdit {
            start_byte: range.start,
            old_end_byte: range.end,
            new_end_byte,
            start_position,
            old_end_position,
            new_end_position: text.offset_to_point(new_end_byte),
        }
    }

    #[test]
    fn incremental_fence_edits_remove_old_colors_and_survive_unclosed_input() {
        let source = "# Ghi chú\n\n```sql\nSELECT 'hi';\n```\n";
        let mut text = Rope::from_str(source);
        let mut parser = syntax_parser("markdown");
        assert!(parser.update(None, &text, None));
        let quote = source.find("';").unwrap();
        let missing = replace(&mut text, quote..quote + 1, "");
        assert!(parser.update(Some(to_edit(missing)), &text, None));
        assert_colors(
            &parser,
            &source.replace("';", ";"),
            &[("SELECT", Some("syn_keyword"))],
        );
        let end = text.len();
        let edits = [
            (replace(&mut text, end - 4..end, ""), text.clone()),
            (replace(&mut text, quote..quote, "'"), text.clone()),
            (replace(&mut text, 0..0, "日本語\n\n"), text.clone()),
        ];
        let edit = batch_edit(parser.text(), &edits);
        assert!(parser.update(Some(to_edit(edit)), &text, None));
        let incomplete = "日本語\n\n# Ghi chú\n\n```sql\nSELECT 'hi';\n";
        assert_colors(
            &parser,
            incomplete,
            &[
                ("SELECT", Some("syn_keyword")),
                ("'hi'", Some("syn_string")),
            ],
        );
        let tag = incomplete.find("sql").unwrap();
        let change = replace(&mut text, tag..tag + 3, "unknown");
        assert!(parser.update(Some(to_edit(change)), &text, None));
        assert_colors(
            &parser,
            &incomplete.replace("sql", "unknown"),
            &[("SELECT", None), ("Ghi", Some("syn_heading"))],
        );
    }

    #[test]
    fn php_edit_recomputes_html_offsets_and_recovers_after_broken_quote() {
        let source = "<p><?php echo 'abc'; ?></p>";
        let mut text = Rope::from_str(source);
        let mut parser = syntax_parser("php");
        assert!(parser.update(None, &text, None));
        let quote = source.find("';").unwrap();
        for (range, new) in [
            (quote..quote + 1, ""),
            (quote..quote, "日本語'"),
            (1..2, "section"),
        ] {
            let edit = replace(&mut text, range, new);
            assert!(parser.update(Some(to_edit(edit)), &text, None));
            assert_colors(&parser, &text.to_string(), &[("echo", Some("syn_keyword"))]);
        }
        assert_colors(
            &parser,
            "<section><?php echo 'abc日本語'; ?></p>",
            &[
                ("section", Some("syn_function")),
                ("日本語", Some("syn_string")),
                ("p>", Some("syn_function")),
            ],
        );
    }

    #[test]
    fn missing_and_timed_out_parsers_keep_the_whole_rope_and_indent_folds() {
        use crate::local::{Request as SaveRequest, Workspace};
        use std::fs;
        let dir = std::env::temp_dir().join(format!(
            "securevault-syntax-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let source = format!("root\n  {}\nend", "SELECT '日本語'; ".repeat(18_000));
        for language in ["missing-grammar", "sql"] {
            let path = dir.join(format!("note.{language}"));
            fs::write(&path, &source).unwrap();
            let mut workspace = Workspace::default();
            let pane = workspace.open(&path).unwrap();
            let mut text = Rope::from_str(&pane.text());
            let mut h = Highlighter::new(language);
            let budget = if language == "sql" {
                Duration::ZERO
            } else {
                Duration::from_secs(1)
            };
            let result = h
                .begin_request()
                .parse_background(&h.language, None, None, &text, true, budget)
                .unwrap();
            assert!(result.0.is_none());
            assert_eq!(result.1[0].start_line, 0);
            assert_eq!(result.1[0].end_line, 2);
            let p = crate::appearance::Appearance::default()
                .palette(false)
                .editor_style();
            assert_eq!(
                h.styles(&(0..text.len()), p.highlight_styles.as_ref()),
                vec![(0..source.len(), HighlightStyle::default())]
            );
            assert_eq!(text.to_string(), source);
            text.replace(text.len() - 3..text.len(), "kết thúc");
            pane.edit(&text.to_string());
            workspace.save(&pane, SaveRequest::Save).unwrap();
            workspace.detach(&pane).unwrap();
            assert_eq!(
                fs::read(&path).unwrap(),
                source.replace("end", "kết thúc").as_bytes()
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dropped_or_superseded_work_cannot_restore_syntax_after_undo() {
        let text = Rope::from_str("SELECT 42;");
        let mut h = Highlighter::new("sql");
        let old = h.begin_request();
        let current = h.begin_request();
        assert!(!old.accepts(&text, &text));
        assert!(
            old.parse_background("sql", None, None, &text, true, Duration::from_secs(1))
                .is_none()
        );
        assert!(!current.accepts(&text, &Rope::from_str("SELECT 24;")));
        assert!(current.accepts(&text, &text));
        drop(h);
        assert!(!current.accepts(&text, &text));
    }

    #[test]
    fn background_edit_replaces_sql_keyword_with_a_comment_in_the_same_fence() {
        let mut text = Rope::from_str("```sql\nSELECT 42;\n```\n");
        let mut h = Highlighter::new("markdown");
        let budget = Duration::from_secs(2);
        let (parser, _) = h
            .begin_request()
            .parse_background(&h.language, None, None, &text, false, budget)
            .unwrap();
        let parser = parser.unwrap();
        assert_colors(
            &parser,
            "```sql\nSELECT 42;\n```\n",
            &[("SELECT", Some("syn_keyword"))],
        );
        let edit = replace(&mut text, 7..7, "-- ");
        let (parser, _) = h
            .begin_request()
            .parse_background(&h.language, Some(parser), Some(edit), &text, false, budget)
            .unwrap();
        assert_colors(
            &parser.unwrap(),
            "```sql\n-- SELECT 42;\n```\n",
            &[("SELECT", Some("syn_comment"))],
        );
    }

    #[test]
    fn markdown_injects_each_packaged_language_inside_the_fence_body() {
        let fixtures: std::collections::BTreeMap<String, String> =
            serde_json::from_str(include_str!("../../tests/fixtures/syntax.json")).unwrap();
        let mut source = String::new();
        let mut bodies = Vec::new();
        for (name, sample) in fixtures {
            source.push_str(&format!("```{name}\n"));
            let start = source.len();
            source.push_str(&sample);
            bodies.push((name, start..source.len()));
            source.push_str("\n```\n");
        }
        let mut parser = syntax_parser("markdown");
        assert!(parser.update(None, &Rope::from_str(&source), None));
        let appearance = crate::appearance::Appearance::default();
        for dark in [false, true] {
            let style = appearance.palette(dark).editor_style();
            let spans = parser.styles(&(0..source.len()), style.highlight_styles.as_ref());
            for (name, body) in &bodies {
                assert!(
                    spans.iter().any(|(range, highlight)| {
                        range.start < body.end
                            && body.start < range.end
                            && highlight.color.is_some()
                    }),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn php_keeps_keywords_and_variables_inside_html_attributes() {
        let source = "<a href=\"/ảnh/<?php echo $name; ?>.png\"><?php print '日本語'; ?></a>";
        let mut parser = syntax_parser("php");
        assert!(parser.update(None, &Rope::from_str(source), None));
        assert_colors(
            &parser,
            source,
            &[
                ("a href", Some("syn_function")),
                ("href", Some("syn_variable")),
                ("/ảnh", Some("syn_string")),
                ("echo", Some("syn_keyword")),
                ("$", Some("syn_punct")),
                ("name", Some("syn_variable")),
                (".png", Some("syn_string")),
                ("print", Some("syn_keyword")),
                ("日本語", Some("syn_string")),
                ("a>", Some("syn_function")),
            ],
        );
    }

    #[test]
    fn markdown_keeps_unknown_fence_plain_between_packaged_languages() {
        let source = "# Việt\n\n```SQL\nSELECT 2;\n```\n```missing\nSELECT 3;\n```\n~~~Php\n<?php echo $x;\n~~~\n";
        let mut parser = syntax_parser("markdown");
        assert!(parser.update(None, &Rope::from_str(source), None));
        assert_colors(
            &parser,
            source,
            &[
                ("Việt", Some("syn_heading")),
                ("SELECT 2", Some("syn_keyword")),
                ("SELECT 3", None),
                ("echo", Some("syn_keyword")),
                ("$x", Some("syn_variable")),
            ],
        );
    }

    #[test]
    fn catalog_highlights_each_fixture_in_both_themes() {
        let fixtures: std::collections::BTreeMap<String, String> =
            serde_json::from_str(include_str!("../../tests/fixtures/syntax.json")).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../assets/languages.json")).unwrap();
        let appearance = crate::appearance::Appearance::default();
        assert_eq!(fixtures.len(), 36);
        for (name, source) in fixtures {
            let spec = &manifest[&name];
            for ext in spec["extensions"].as_array().unwrap() {
                let file = format!("Example.{}", ext.as_str().unwrap().to_ascii_uppercase());
                assert_eq!(syntax_language(Some(file.as_ref())), name);
            }
            for file in spec["filenames"].as_array().unwrap() {
                assert_eq!(syntax_language(Some(file.as_str().unwrap().as_ref())), name);
            }
            let text = Rope::from_str(&source);
            let mut parser = syntax_parser(&name);
            assert!(parser.update(None, &text, None), "{name}");
            assert!(parser.tree().is_some(), "{name}");
            for dark in [false, true] {
                let style = appearance.palette(dark).editor_style();
                let spans = parser.styles(&(0..text.len()), style.highlight_styles.as_ref());
                assert!(spans.iter().any(|(_, s)| s.color.is_some()), "{name}");
            }
        }
        assert_eq!(syntax_language(None), "plaintext");
        assert_eq!(
            syntax_language(Some("src.rs/file.unknown".as_ref())),
            "plaintext"
        );
    }

    #[test]
    fn plain_text_folds_stop_before_the_next_peer() {
        let text = Rope::from_str("A\n\tB\n\t  C\n\n    D\nE\n  F\n");
        let mut h = Highlighter::new("plaintext");
        let folds = indent_folds(&text, &h.begin_request());
        assert_eq!(
            folds
                .iter()
                .map(|r| (r.start_line, r.end_line))
                .collect::<Vec<_>>(),
            [(0, 5), (1, 3), (5, 7)]
        );
    }

    #[test]
    fn markdown_keeps_inline_styles_and_distinguishes_untagged_php_from_sql() {
        let source = "# Notes\n\n- [ ] Read **bold/**\n\n[link](local.md)\n\n```php\n$item = Store::open(); // note\n```\n\n```sql\nSELECT 2;\n```\n";
        let text = Rope::from_str(source);
        let mut parser = syntax_parser("markdown");
        parser.update(None, &text, None);
        let appearance = crate::appearance::Appearance::default();
        for dark in [false, true] {
            let p = appearance.palette(dark);
            let spans = parser.styles(&(0..text.len()), p.editor_style().highlight_styles.as_ref());
            for (part, role) in [
                ("#", "syn_heading"),
                ("**", "syn_keyword"),
                ("[link", "syn_string"),
                ("$item", "syn_variable"),
                ("Store", "syn_function"),
                ("open", "syn_function"),
                ("//", "syn_comment"),
                ("SELECT", "syn_keyword"),
            ] {
                let offset = source.find(part).unwrap();
                let style = spans
                    .iter()
                    .find(|(range, _)| range.contains(&offset))
                    .unwrap()
                    .1;
                assert_eq!(style.color, Some(p.color(role)), "{part}");
            }
        }
    }
}
