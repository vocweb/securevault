use super::*;
use std::path::Path;

pub(in crate::ui::workspace) struct Preview {
    pub(super) state: Entity<TextViewState>,
    source: EntityId,
    revision: u64,
    cursor: Option<usize>,
    _subscription: Subscription,
}

pub(super) fn local_path(base: Option<&Path>, url: &str) -> Option<PathBuf> {
    let base = base?;
    let raw = url.split(['#', '?']).next()?.trim();
    if !is_local_relative(raw) {
        return None;
    }
    let decoded;
    let relative = if raw.contains('%') {
        let mut bytes = raw.bytes();
        let mut path = Vec::with_capacity(raw.len());
        while let Some(byte) = bytes.next() {
            path.push(if byte == b'%' {
                let high = char::from(bytes.next()?).to_digit(16)?;
                let low = char::from(bytes.next()?).to_digit(16)?;
                ((high << 4) | low) as u8
            } else {
                byte
            });
        }
        decoded = String::from_utf8(path).ok()?;
        decoded.as_str()
    } else {
        raw
    };
    is_local_relative(relative).then(|| base.join(relative))
}

fn is_local_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains([':', '\\'])
        && !path.chars().any(char::is_control)
}

impl Workspace {
    pub(in crate::ui::workspace) fn sync_preview(&mut self, cx: &mut Context<Self>) {
        let Layout::Preview(source) = self.layout else {
            self.preview = None;
            return;
        };
        let Some(tab) = self
            .panes
            .values()
            .flat_map(|p| &p.tabs)
            .find(|t| self.docs[t.doc].editor.entity_id() == source)
        else {
            self.layout = Layout::Single;
            self.preview = None;
            return;
        };
        let editor = self.docs[tab.doc].editor.read(cx);
        let revision = editor.generation();
        let input = editor.pane(tab.view).clone();
        if self.preview.as_ref().is_none_or(|p| p.source != source) {
            let value = input.read(cx).value();
            let state = cx.new(|cx| TextViewState::markdown(&value, cx).hit_testable(true));
            let sub = cx.observe(&state, |_, _, cx| cx.notify());
            self.preview = Some(Preview {
                state,
                source,
                revision,
                cursor: None,
                _subscription: sub,
            });
        }
        let p = self.preview.as_mut().unwrap();
        if p.revision != revision {
            let value = input.read(cx).value();
            p.state.update(cx, |s, cx| s.set_text(&value, cx));
            p.revision = revision;
            p.cursor = None;
        }
        let at = input.read(cx).selected_range().end;
        if p.cursor != Some(at) && !p.state.read(cx).is_parsing() {
            p.cursor = Some(at);
            let text = p.state.read(cx).rendered_text();
            let source = text.source();
            let span = if at == source.len() {
                // 末尾の改行は描画されないので、直前の文字を表示する。
                // Dấu xuống dòng cuối không được vẽ nên cuộn tới ký tự đứng trước.
                let end = source.trim_end().len();
                source[..end]
                    .char_indices()
                    .next_back()
                    .map(|(i, _)| i..end)
            } else {
                source
                    .get(at..)
                    .and_then(|s| s.chars().next())
                    .map(|ch| at..at + ch.len_utf8())
            };
            if let Some(range) = span.and_then(|span| text.range_for_source(span)) {
                p.state.update(cx, |s, cx| {
                    let _ = s.reveal_range(range, cx);
                });
            }
        }
    }
}
use gpui_kit::component::text::{
    MarkdownExtensions, MarkdownNode, MarkdownParseContext, markdown_ast::Node,
};
use std::ops::Range;

struct TaskRow {
    checked: bool,
    label: SharedString,
    bold: Vec<Range<usize>>,
}

fn task(node: &Node) -> Option<TaskRow> {
    let Node::ListItem(item) = node else {
        return None;
    };
    let checked = item.checked?;
    let [Node::Paragraph(paragraph)] = item.children.as_slice() else {
        return None;
    };
    let mut label = String::new();
    let mut bold = Vec::new();
    for part in &paragraph.children {
        match part {
            Node::Text(text) => label.push_str(&text.value),
            Node::Strong(strong) => {
                let [Node::Text(text)] = strong.children.as_slice() else {
                    return None;
                };
                let start = label.len();
                label.push_str(&text.value);
                bold.push(start..label.len());
            }
            _ => return None,
        }
    }
    Some(TaskRow {
        checked,
        label: label.into(),
        bold,
    })
}

enum Block {
    Heading(u8, SharedString),
    Tasks(Vec<TaskRow>),
    Quote(SharedString),
    Code(SharedString),
}

fn parse(node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
    // リンクや入れ子を失わないよう、複雑なブロックは Kit に任せる。
    // Giữ bộ dựng của Kit cho khối phức tạp để không mất liên kết hay cấu trúc lồng nhau.
    let (block, text) = match node {
        Node::Heading(h) if h.depth <= 2 => {
            let [Node::Text(t)] = h.children.as_slice() else {
                return None;
            };
            let text = SharedString::from(t.value.clone());
            (Block::Heading(h.depth, text.clone()), text)
        }
        Node::Blockquote(q) => {
            let [Node::Paragraph(p)] = q.children.as_slice() else {
                return None;
            };
            let [Node::Text(t)] = p.children.as_slice() else {
                return None;
            };
            let text = SharedString::from(t.value.clone());
            (Block::Quote(text.clone()), text)
        }
        Node::List(list) if !list.ordered && !list.spread => {
            let rows = list.children.iter().map(task).collect::<Option<Vec<_>>>()?;
            let text = rows
                .iter()
                .map(|r| r.label.as_ref())
                .collect::<Vec<&str>>()
                .join("\n");
            (Block::Tasks(rows), text.into())
        }
        Node::Code(code) if code.lang.is_none() => {
            let text = SharedString::from(code.value.clone());
            (Block::Code(text.clone()), text)
        }
        _ => return None,
    };
    Some(
        MarkdownNode::new("preview", block)
            .text(text)
            .markdown(cx.node_source(node)?.to_owned()),
    )
}

fn render(node: &MarkdownNode, _: &mut Window, cx: &mut App) -> Div {
    let p = palette(cx);
    let body = col().text_color(p.color("foreground"));
    match node.data::<Block>().unwrap() {
        Block::Heading(level, text) => {
            let (size, height, weight, gap) = if *level == 1 {
                (24., 28., FontWeight::BOLD, 10.)
            } else {
                (18., 21., FontWeight::SEMIBOLD, 8.)
            };
            body.child(
                div()
                    .text_size(px(size))
                    .line_height(px(height))
                    .font_weight(weight)
                    .mb(px(gap - 14.))
                    .child(text.clone()),
            )
        }
        Block::Quote(text) => body
            .py(px(4.))
            .px(px(12.))
            .border_l(px(3.))
            .border_color(p.color("border"))
            .text_color(p.color("muted_foreground"))
            .line_height(px(17.))
            .child(text.clone()),
        Block::Code(text) => body
            .py(px(10.))
            .px(px(12.))
            .rounded(px(6.))
            .bg(p.color("muted"))
            .font_family(Theme::global(cx).mono_font_family.clone())
            .text_size(px(12.))
            .line_height(px(18.))
            .child(text.clone()),
        Block::Tasks(rows) => body.children(rows.iter().map(|task| {
            let check = row()
                .justify_center()
                .size(px(16.))
                .flex_shrink_0()
                .rounded(px(3.))
                .border_1()
                .border_color(p.color(if task.checked { "primary" } else { "input" }))
                .bg(p.color(if task.checked {
                    "primary"
                } else {
                    "background"
                }))
                .when(task.checked, |d| {
                    d.child(icon("Check", 10., p.color("primary_foreground")))
                });
            let label = StyledText::new(task.label.clone()).with_highlights(task.bold.iter().map(
                |range| {
                    (
                        range.clone(),
                        HighlightStyle {
                            font_weight: Some(FontWeight::BOLD),
                            ..Default::default()
                        },
                    )
                },
            ));
            row()
                .min_h(px(24.))
                .gap(px(8.))
                .child(check)
                .child(div().flex_1().min_w_0().line_height(px(17.)).child(label))
        })),
    }
}

pub(super) fn extensions() -> MarkdownExtensions {
    static EXTENSIONS: LazyLock<MarkdownExtensions> = LazyLock::new(|| {
        MarkdownExtensions::default()
            .block_parser(parse)
            .block_renderer("preview", render)
    });
    EXTENSIONS.clone()
}

#[cfg(test)]
mod tests {
    use super::{Path, Workspace, local_path};
    use std::{fs, io};

    #[test]
    fn local_paths_decode_utf8_and_reserved_characters_once() {
        let base = Path::new("notes");
        for (url, path) in [
            ("ghi%20ch%C3%BA.md", "ghi chú.md"),
            ("%E6%97%A5%E6%9C%AC%E8%AA%9E.md", "日本語.md"),
            ("%F0%9F%8C%BB.png", "🌻.png"),
            ("ảnh.png", "ảnh.png"),
            ("photo%23one.png#section", "photo#one.png"),
            ("100%25.png", "100%.png"),
            ("literal%2520.md", "literal%20.md"),
            ("literal%2523.md", "literal%23.md"),
            ("note.md#heading", "note.md"),
            ("note.md?raw=1#heading", "note.md"),
            ("note%3Fname.md", "note?name.md"),
            ("../images/picture.png", "../images/picture.png"),
        ] {
            assert_eq!(local_path(Some(base), url), Some(base.join(path)), "{url}");
            assert_eq!(local_path(None, url), None, "Untitled: {url}");
        }
        for url in ["", "#heading", "?raw=1"] {
            assert_eq!(local_path(Some(base), url), None, "{url}");
        }
    }

    #[test]
    fn local_paths_reject_invalid_escapes_utf8_and_non_local_destinations() {
        for url in [
            "broken%",
            "broken%A",
            "broken%GG",
            "broken%0g",
            "broken%+A",
            "%FF.png",
            "%C0%AF.png",
            "%ED%A0%80.png",
            "%F4%90%80%80.png",
            "https://example.invalid/image.png",
            "file:///tmp/image.png",
            "data:image/png;base64,AAAA",
            "mailto:person@example.invalid",
            "//example.invalid/image.png",
            "/tmp/image.png",
            "\\\\example.invalid\\image.png",
            "C:\\image.png",
            "%68ttps%3A%2F%2Fexample.invalid/image.png",
            "file%3a%2f%2ftmp/image.png",
            "%2f%2fexample.invalid/image.png",
            "%2Ftmp/image.png",
            "%5C%5Cexample.invalid%5Cimage.png",
            "nested%5cimage.png",
            "image%00.png",
            "image\0.png",
            "image%0A.png",
            "image\r.png",
        ] {
            assert_eq!(local_path(Some(Path::new("notes")), url), None, "{url:?}");
        }
    }

    #[test]
    fn encoded_preview_targets_reach_local_image_and_document_files() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("sv-preview-uri-{}", std::process::id()));
        fs::create_dir(&root)?;
        let result = (|| {
            let document = "ghi chú #100%.md";
            fs::write(root.join(document), "Nội dung chưa chạy từ liên kết.\n")?;
            fs::write(root.join("literal%20.md"), "Đúng tệp phần trăm.\n")?;
            fs::write(root.join("literal .md"), "Sai tệp do giải mã hai lần.\n")?;
            for (url, expected) in [
                (
                    "ghi%20ch%C3%BA%20%23100%25.md#heading",
                    "Nội dung chưa chạy từ liên kết.\n",
                ),
                ("literal%2520.md", "Đúng tệp phần trăm.\n"),
            ] {
                let path = local_path(Some(&root), url).unwrap();
                assert_eq!(Workspace::read_text(&path)?.text, expected);
            }

            let image = root.join("ảnh #100%.png");
            let png = b"\x89PNG\r\n\x1a\n";
            fs::write(&image, png)?;
            let path = local_path(Some(&root), "%E1%BA%A3nh%20%23100%25.png#image")
                .filter(|path| path.is_file())
                .unwrap();
            assert_eq!(path, image);
            assert_eq!(fs::read(path)?, png);
            assert!(
                local_path(Some(&root), "missing%20image.png")
                    .filter(|path| path.is_file())
                    .is_none()
            );
            Ok(())
        })();
        fs::remove_dir_all(root)?;
        result
    }
}
