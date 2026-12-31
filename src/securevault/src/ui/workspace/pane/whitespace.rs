use super::*;
use gpui_kit::component::input::Rope;
use std::ops::Range;

fn markers<'a>(
    text: &'a Rope,
    selected: &Range<usize>,
    visible: Range<usize>,
) -> impl Iterator<Item = (usize, bool)> + 'a {
    let start = selected.start.max(visible.start);
    let end = selected.end.min(visible.end);
    text.bytes_at(start)
        .take(end.saturating_sub(start))
        .enumerate()
        .filter_map(move |(i, byte)| {
            matches!(byte, b' ' | b'\t').then_some((start + i, byte == b'\t'))
        })
}

pub(super) fn paint(state: &Entity<EditorState>, zoom: f32, window: &mut Window, cx: &mut App) {
    let editor = state.read(cx);
    let selections = editor.selections();
    if selections.iter().all(|(range, _)| range.is_empty()) {
        return;
    }
    let Some(height) = editor.line_height() else {
        return;
    };
    let mut bounds = editor.input_bounds();
    let gutter = editor.line_number_width();
    bounds.origin.x += gutter;
    bounds.size.width -= gutter;
    if bounds.size.width <= px(0.) || height <= px(0.) {
        return;
    }
    // 折り返し、折り畳み、横スクロールに追従し、全選択でも画面外の本文を走査しない。
    // Dùng tọa độ Kit sau khi ngắt, gấp và cuộn dòng để không quét cả tệp khi chọn tất cả.
    let mut cells = Vec::new();
    let mut y = bounds.top();
    while y < bounds.bottom() {
        let start = editor.index_for_mouse_position(point(bounds.left(), y)).0;
        let end = editor.index_for_mouse_position(point(bounds.right(), y)).0;
        let Some(row) = editor.range_to_bounds(&(start..start)) else {
            break;
        };
        let next = row.bottom();
        if next <= y {
            break;
        }
        y = next;
        if start == end && start == editor.text().len() {
            break;
        }
        for (selection, _) in &selections {
            if selection.start >= end || selection.end <= start {
                continue;
            }
            for (offset, tab) in markers(editor.text(), selection, start..end) {
                if let Some(cell) = editor.range_to_bounds(&(offset..offset + 1)) {
                    cells.push((cell, tab));
                }
            }
        }
    }
    if cells.is_empty() {
        return;
    }
    let color = palette(cx).color("muted_foreground");
    let shape = |text: &'static str, size| {
        window.text_system().shape_line(
            text.into(),
            size,
            &[TextRun {
                len: text.len(),
                font: window.text_style().font(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        )
    };
    let size = px(13. + zoom);
    let dot = shape("•", size.half());
    let arrow = shape("→", size);
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for (mut cell, tab) in cells {
            if cell.size.height > height || cell.size.width <= px(0.) {
                cell.size.height = height;
                cell.size.width = arrow.width;
            }
            let mark = if tab { &arrow } else { &dot };
            let mut origin = cell.origin;
            if !tab {
                origin.x += (cell.size.width - mark.width).half();
            }
            window.with_content_mask(Some(ContentMask { bounds: cell }), |window| {
                let _ = mark.paint(origin, height, TextAlign::Left, None, window, cx);
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{Rope, markers};

    #[test]
    fn only_selected_visible_spaces_and_tabs_use_utf8_offsets() {
        let text = Rope::from(" 日 \tữ \n ");
        assert_eq!(
            markers(&text, &(1..9), 0..text.len()).collect::<Vec<_>>(),
            [(4, false), (5, true)]
        );
        assert_eq!(
            markers(&text, &(0..text.len()), 5..10).collect::<Vec<_>>(),
            [(5, true), (9, false)]
        );
        assert_eq!(markers(&text, &(4..4), 0..text.len()).next(), None);
    }
}
