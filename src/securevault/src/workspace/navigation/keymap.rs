use super::{Action, Context, Focus};
use gpui_kit::{KeybindingKeystroke, Keystroke, OperatingSystem};
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq)]
pub enum BindingProblem {
    Json(String),
    UnknownAction(String),
    InvalidShortcut(String),
    Conflict(Action),
}

#[derive(Debug, PartialEq, Eq)]
pub struct BindingError {
    pub line: usize,
    pub problem: BindingProblem,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyResult {
    Ignored,
    Pending,
    Run(Action),
}

struct Binding {
    action: Action,
    keys: Vec<KeybindingKeystroke>,
}

impl Binding {
    fn parse(os: OperatingSystem, action: Action, shortcut: &str) -> Result<Self, BindingProblem> {
        let invalid = || BindingProblem::InvalidShortcut(shortcut.to_owned());
        let mut keys = Vec::new();
        for stroke in shortcut.split_whitespace() {
            let key = Keystroke::parse_with_os(stroke, os).map_err(|_| invalid())?;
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
            );
            let printable = name.chars().count() == 1 && !name.starts_with(char::is_control);
            let modified =
                modifiers.control || modifiers.platform || modifiers.alt || modifiers.function;
            if keys.len() == 2
                || key.key_char.is_some()
                || !(function || named || printable)
                || (keys.is_empty()
                    && !modified
                    && !function
                    && !(named && matches!(action.scope(), super::actions::Scope::Tree)))
            {
                return Err(invalid());
            }
            keys.push(KeybindingKeystroke::from_keystroke(key));
        }
        if keys.is_empty() {
            return Err(invalid());
        }
        Ok(Self { action, keys })
    }

    fn conflicts(&self, other: &Self) -> bool {
        (self.keys.starts_with(&other.keys) || other.keys.starts_with(&self.keys))
            && self.action.scope().overlaps(other.action.scope())
    }
}

pub struct Keymap {
    os: OperatingSystem,
    bindings: Vec<Binding>,
    custom: Vec<Action>,
    pending: Option<(Focus, Keystroke)>,
    recent: Vec<Action>,
}

impl Keymap {
    pub fn new(os: OperatingSystem) -> Self {
        let mut map = Self {
            os,
            bindings: Vec::new(),
            custom: Vec::new(),
            pending: None,
            recent: Vec::new(),
        };
        map.reset();
        map
    }

    pub fn reset(&mut self) {
        self.pending = None;
        self.custom.clear();
        self.bindings.clear();
        for &action in Action::ALL {
            for shortcut in action
                .defaults(self.os)
                .split('|')
                .filter(|s| !s.is_empty())
            {
                let binding =
                    Binding::parse(self.os, action, shortcut).expect("invalid default shortcut");
                debug_assert!(
                    !self.bindings.iter().any(|b| b.conflicts(&binding)),
                    "{action:?}"
                );
                self.bindings.push(binding);
            }
        }
    }

    pub fn load_json(&mut self, source: &str) -> Result<(), BindingError> {
        let overrides: BTreeMap<&str, Vec<String>> =
            serde_json::from_str(source).map_err(|e| BindingError {
                line: e.line(),
                problem: BindingProblem::Json(e.to_string()),
            })?;
        let mut next = Self::new(self.os);
        let mut changes = Vec::with_capacity(overrides.len());
        for (id, shortcuts) in overrides {
            let offset = id.as_ptr() as usize - source.as_ptr() as usize;
            let line = 1 + source[..offset].bytes().filter(|&b| b == b'\n').count();
            let Some(action) = Self::lookup(id) else {
                return Err(BindingError {
                    line,
                    problem: BindingProblem::UnknownAction(id.to_owned()),
                });
            };
            next.custom.push(action);
            changes.push((line, action, shortcuts));
        }
        // キーの交換は両方の既定値を外してから検証する。
        // Gỡ cả hai phím mặc định trước khi kiểm tra thao tác đổi phím cho nhau.
        next.bindings.retain(|b| !next.custom.contains(&b.action));
        changes.sort_unstable_by_key(|(line, _, _)| *line);
        for (line, action, shortcuts) in changes {
            for shortcut in shortcuts {
                let binding = Binding::parse(self.os, action, &shortcut)
                    .map_err(|problem| BindingError { line, problem })?;
                if let Some(other) = next.bindings.iter().find(|b| b.conflicts(&binding)) {
                    return Err(BindingError {
                        line,
                        problem: BindingProblem::Conflict(other.action),
                    });
                }
                next.bindings.push(binding);
            }
        }
        next.recent = std::mem::take(&mut self.recent);
        *self = next;
        Ok(())
    }

    pub fn is_custom(&self, action: Action) -> bool {
        self.custom.contains(&action)
    }

    pub fn shortcuts(&self, action: Action) -> impl Iterator<Item = &[KeybindingKeystroke]> {
        self.bindings
            .iter()
            .filter(move |b| b.action == action)
            .map(|b| b.keys.as_slice())
    }

    pub fn cancel_chord(&mut self) {
        self.pending = None;
    }

    pub fn press(&mut self, context: Context<'_>, key: &Keystroke) -> KeyResult {
        let pending = self
            .pending
            .take()
            .filter(|(focus, _)| *focus == context.focus);
        for binding in &self.bindings {
            let keys = match &pending {
                Some((_, first)) if first.should_match(&binding.keys[0]) => &binding.keys[1..],
                Some(_) => continue,
                None => binding.keys.as_slice(),
            };
            if !keys.first().is_some_and(|target| key.should_match(target)) {
                continue;
            }
            if keys.len() == 2 {
                if context.allows(binding.action) {
                    self.pending = Some((context.focus, key.clone()));
                    return KeyResult::Pending;
                }
            } else if binding.action.scope().contains(context.focus) {
                return self
                    .dispatch(context, binding.action)
                    .map_or(KeyResult::Ignored, KeyResult::Run);
            }
        }
        KeyResult::Ignored
    }

    pub fn dispatch(&mut self, context: Context<'_>, action: Action) -> Option<Action> {
        self.cancel_chord();
        if !context.allows(action) {
            return None;
        }
        if self.recent.first() == Some(&action) {
            return Some(action);
        }
        self.recent.retain(|&a| a != action);
        self.recent.insert(0, action);
        Some(action)
    }

    fn lookup(id: &str) -> Option<Action> {
        Action::ALL.iter().copied().find(|a| a.id() == id)
    }

    pub fn recent_ids(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.recent.iter().map(|a| a.id())
    }

    pub fn restore_recent<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) {
        self.recent.clear();
        for action in ids.into_iter().filter_map(Self::lookup) {
            if !self.recent.contains(&action) {
                self.recent.push(action);
            }
        }
    }

    pub(super) fn rank(&self, action: Action) -> Option<usize> {
        self.recent.iter().position(|&a| a == action)
    }
}
