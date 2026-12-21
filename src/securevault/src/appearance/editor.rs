use super::Palette;
use gpui_kit::component::{
    highlighter::{LanguageRegistry, SyntaxHighlighter},
    input::{
        EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
        InputHighlighterFactory, Rope, RopeExt,
    },
};
use gpui_kit::{Context, HighlightStyle, SharedString, Task, Window};
use std::{cell::RefCell, ops::Range, rc::Rc, time::Duration};

// Kit の標準 ThemeStyle には背景色がないため、Base の描画時に完全なスタイルを渡す。
// ThemeStyle của Kit không có màu nền nên cần truyền đủ kiểu chữ khi Base vẽ.
pub fn configure_editor(state: &mut EditorState, palette: &Palette) {
    thread_local! {
        static FACTORY: InputHighlighterFactory = Rc::new(|language| {
            let grammar = LanguageRegistry::singleton().language(language)?;
            grammar.has_grammar().then(|| Box::new(Highlighter {
                language: grammar.name,
                parser: Rc::default(),
                pending: None,
            }) as Box<dyn InputHighlighter>)
        });
    }
    state.ensure_highlighter_factory(FACTORY.with(Rc::clone));
    let mut style = palette.editor_style();
    // Kit の行背景は行番号まで塗るため、本文だけをビュー側で描く。
    // Kit tô nền cả cột số dòng nên view sẽ chỉ tô phần nội dung.
    style.editor_active_line = None;
    state.set_editor_style(style);
}

fn syntax_parser(language: &str) -> SyntaxHighlighter {
    if language != "markdown" {
        return SyntaxHighlighter::new(language);
    }
    // 標準の Markdown は見出し記号と引用を同じ色で扱うため、専用のキャプチャを使う。
    // Markdown mặc định gộp dấu tiêu đề và trích dẫn nên cần tách vai trò màu.
    const NAME: &str = "securevault-markdown";
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let registry = LanguageRegistry::singleton();
        // PHP のフェンスには開始タグが不要だが、通常の PHP ファイルは HTML も含む。
        // Khối PHP trong Markdown không cần thẻ mở, còn tệp PHP thường có thể xen HTML.
        let mut php = registry.language("php").unwrap();
        php.name = "securevault-php-block".into();
        php.language = Some(tree_sitter_php::LANGUAGE_PHP_ONLY.into());
        php.injections = SharedString::default();
        php.highlights = format!(
            "{}\n[\"=\" \"->\" \"::\" \"(\" \")\" \";\" \",\"] @punctuation",
            php.highlights
        ).into();
        registry.register(&php.name, &php);
        let mut inline = registry.language("markdown_inline").unwrap();
        inline.name = "securevault-inline".into();
        inline.highlights = r#"
            (strong_emphasis) @emphasis.strong
            (emphasis) @emphasis
            (code_span) @text.code.span
            (inline_link) @link_text
            [(link_destination) (uri_autolink)] @link_uri
            [(link_label) (link_text) (image_description)] @link_text
        "#.into();
        registry.register(&inline.name, &inline);
        let mut grammar = registry.language("markdown").unwrap();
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
}

impl InputHighlighter for Highlighter {
    fn language(&self) -> SharedString {
        self.language.clone()
    }

    fn update(
        &mut self,
        _: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        self.pending.take();
        let mut slot = self.parser.borrow_mut();
        if text.len() <= 256 * 1024 {
            let budget = if slot.is_some() { 2 } else { 16 };
            let parser = slot.get_or_insert_with(|| syntax_parser(&self.language));
            if parser.update(None, text, Some(Duration::from_millis(budget))) {
                return;
            }
        }
        // 古いバイト範囲を編集後のテキストに使わず、次の編集でタスクも破棄する。
        // Không áp vùng byte cũ lên văn bản mới. Lần sửa tiếp theo cũng huỷ tác vụ này.
        *slot = None;
        let target = self.parser.clone();
        let language = self.language.clone();
        let text = text.clone();
        self.pending = Some(cx.spawn_in(window, async move |entity, cx| {
            let (parser, folds) = cx
                .background_executor()
                .spawn(async move {
                    let mut parser = syntax_parser(&language);
                    parser.update(None, &text, None);
                    let folds = if folding {
                        fold_ranges(&parser, 0..usize::MAX)
                    } else {
                        Vec::new()
                    };
                    (parser, folds)
                })
                .await;
            let _ = entity.update(cx, |state, cx| {
                if state.text() == parser.text() {
                    *target.borrow_mut() = Some(parser);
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
            self.update(None, text, folding, window, cx);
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
