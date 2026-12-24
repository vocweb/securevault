use crate::editor::ViewId;
use gpui_kit::component::input::{Position, Rope, RopeExt};

mod actions;
mod keymap;
mod picker;

pub use actions::{Action, Context, Focus};
pub use keymap::{BindingError, BindingProblem, KeyResult, Keymap};
pub use picker::{CommandRow, FileRow, Picker, quick_open};

pub fn go_to_line(text: &Rope, input: &str) -> Option<Position> {
    fn index(value: &str) -> Option<u32> {
        value.trim().parse::<u32>().ok()?.checked_sub(1)
    }
    let (line, column) = input.split_once(':').unwrap_or((input, "1"));
    let row = (index(line)? as usize).min(text.lines_len().saturating_sub(1));
    let line = text.slice_line(row);
    let mut end = line.len_chars();
    if line.len() > 0 && line.is_char_boundary(line.len() - 1) && line.char(line.len() - 1) == '\r'
    {
        end -= 1;
    }
    let col = (index(column)? as usize).min(end);
    Some(Position::new(row as u32, col as u32))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location<V = ViewId> {
    pub view: V,
    pub position: Position,
}

pub struct History<V = ViewId> {
    back: Vec<Location<V>>,
    forward: Vec<Location<V>>,
}

impl<V> Default for History<V> {
    fn default() -> Self {
        Self {
            back: Vec::new(),
            forward: Vec::new(),
        }
    }
}

impl<V: Copy + Eq> History<V> {
    pub fn entries(&self, forward: bool) -> &[Location<V>] {
        if forward { &self.forward } else { &self.back }
    }

    pub fn record(&mut self, from: Location<V>, to: Location<V>) {
        if from != to {
            if self.back.last() != Some(&from) {
                self.back.push(from);
            }
            self.forward.clear();
        }
    }

    pub fn back(
        &mut self,
        current: Location<V>,
        live: impl FnMut(V) -> bool,
    ) -> Option<Location<V>> {
        Self::visit(&mut self.back, &mut self.forward, current, live)
    }

    pub fn forward(
        &mut self,
        current: Location<V>,
        live: impl FnMut(V) -> bool,
    ) -> Option<Location<V>> {
        Self::visit(&mut self.forward, &mut self.back, current, live)
    }

    fn visit(
        from: &mut Vec<Location<V>>,
        to: &mut Vec<Location<V>>,
        current: Location<V>,
        mut live: impl FnMut(V) -> bool,
    ) -> Option<Location<V>> {
        while let Some(target) = from.pop() {
            if target != current && live(target.view) {
                to.push(current);
                return Some(target);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests;
