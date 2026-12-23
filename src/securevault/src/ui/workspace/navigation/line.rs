use super::*;

pub(super) struct Jump {
    pub(super) editor: Entity<EditorState>,
    start: Position,
    scroll: f64,
}

impl Jump {
    pub(super) fn new(editor: Entity<EditorState>, cx: &App) -> Self {
        let state = editor.read(cx);
        Self {
            start: state.cursor_position(),
            scroll: state.scroll_y_f64(),
            editor,
        }
    }

    pub(super) fn current(&self) -> String {
        format!("{}:{}", self.start.line + 1, self.start.character + 1)
    }

    fn parse(&self, value: &str) -> Option<(u32, Option<u32>)> {
        let (line, column) = value.trim().split_once(':').unwrap_or((value.trim(), ""));
        let mut direction = None;
        let digits = line.trim_start_matches(|c| {
            if matches!(c, '+' | 'f' | 'F' | '-' | 'b' | 'B') {
                direction = Some(c);
                true
            } else {
                false
            }
        });
        let n = digits.trim().parse::<u32>().ok()?;
        let start = self.start.line.saturating_add(1);
        match direction {
            Some('+' | 'f' | 'F') => Some((start.saturating_add(n), None)),
            Some(_) => Some((start.saturating_sub(n).max(1), None)),
            None => Some((
                n.max(1),
                column.trim().parse::<u32>().ok().map(|c| c.max(1)),
            )),
        }
    }

    pub(super) fn destination(&self, value: &str, cx: &App) -> Option<Position> {
        let (line, col) = self.parse(value)?;
        let input = format!("{line}:{}", col.unwrap_or(1));
        nav::go_to_line(self.editor.read(cx).text(), &input)
    }

    pub(super) fn hint(&self, value: &str, cx: &App) -> (String, bool) {
        let n = self.editor.read(cx).text().lines_len();
        if value.trim().is_empty() {
            let message = tr(cx, "p05_gl_hint")
                .replace("{line}", &(self.start.line + 1).to_string())
                .replace("{col}", &(self.start.character + 1).to_string())
                .replace("{n}", &n.to_string());
            return (message, false);
        }
        let Some((line, column)) = self.parse(value) else {
            return (tr(cx, "p05_gl_bad").to_owned(), true);
        };
        let position = self.destination(value, cx).unwrap();
        let row = (position.line + 1).to_string();
        let mut message = if let Some(col) = column {
            let mut text = tr(cx, "p05_gl_go_col")
                .replace("{line}", &row)
                .replace("{col}", &col.to_string());
            if col > position.character + 1 {
                text.push(' ');
                text.push_str(
                    &tr(cx, "p05_gl_col_clamp")
                        .replace("{col}", &(position.character + 1).to_string()),
                );
            }
            text
        } else {
            tr(cx, "p05_gl_go").replace("{line}", &row)
        };
        if line as usize > n {
            message = tr(cx, "p05_gl_range")
                .replace("{line}", &line.to_string())
                .replace("{n}", &n.to_string());
        }
        (message, line as usize > n)
    }

    pub(super) fn preview(&self, value: &str, cx: &mut App) {
        let Some(pos) = self.destination(value, cx) else {
            return;
        };
        self.editor.update(cx, |state, cx| {
            let Some(height) = state.line_height() else {
                return;
            };
            let row = state
                .display_map()
                .buffer_line_to_display_row(pos.line as usize);
            let center = f64::from(f32::from(state.input_bounds().size.height)) / 2.;
            let top = (row as f64 + 0.5) * f64::from(f32::from(height));
            state.set_scroll_y_f64((center - top).min(0.), cx);
        });
    }

    pub(super) fn restore(self, cx: &mut App) {
        self.editor
            .update(cx, |state, cx| state.set_scroll_y_f64(self.scroll, cx));
    }
}
