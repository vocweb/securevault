use super::bindings::{Bindings, Invalid};
use crate::workspace::navigation::{Action as Id, Keymap as Navigation};
use gpui_kit::{
    Action, App, Global, KeyBinding, KeyBindingContextPredicate, KeyBindingMetaIndex, KeyContext,
    Keymap, Keystroke, NoAction, OperatingSystem, SharedString, Unbind,
};
use std::collections::HashMap;

pub type Registration = (Id, Box<dyn Action>, Option<&'static str>);
const USER: KeyBindingMetaIndex = KeyBindingMetaIndex(0);
const BASE: KeyBindingMetaIndex = KeyBindingMetaIndex(1);

pub fn action_id(action: Id) -> &'static str {
    match action {
        Id::QuickOpen => "file_finder::Toggle",
        Id::CommandPalette => "command_palette::Toggle",
        Id::ProjectSearch => "pane::DeploySearch",
        Id::GoToLine => "go_to_line::Toggle",
        Id::ToggleSidebar => "workspace::ToggleLeftDock",
        Id::ReopenWithEncoding => "workspace::ReopenWithEncoding",
        Id::OpenKeymap => "zed::OpenKeymap",
        Id::OpenSettings => "zed::OpenSettings",
        Id::NewFile => "workspace::NewFile",
        Id::OpenPath => "workspace::Open",
        Id::CloseTab => "pane::CloseActiveItem",
        Id::SplitRight => "pane::SplitRight",
        Id::SplitDown => "pane::SplitDown",
        Id::PreviewMarkdown => "markdown::OpenPreview",
        Id::OpenFind => "buffer_search::Deploy",
        Id::OpenReplace => "buffer_search::DeployReplace",
        Id::CutEntry => "project_panel::Cut",
        Id::CopyEntry => "project_panel::Copy",
        Id::PasteEntry => "project_panel::Paste",
        Id::ImportFiles => "workspace::ImportFiles",
        Id::ImportFolder => "workspace::ImportFolder",
        _ => action.id(),
    }
}

pub struct Live {
    pub navigation: Navigation,
    pub actions: Vec<Registration>,
    defaults: Vec<KeyBinding>,
    active: Keymap,
    labels: HashMap<Id, (Vec<SharedString>, bool)>,
}

impl Global for Live {}

pub struct Prepared {
    bindings: Vec<KeyBinding>,
    pub parsed: Bindings,
}

fn predicate(context: &str) -> Result<KeyBindingContextPredicate, ()> {
    let context = match context {
        "" => "Workspace",
        "ProjectSearchBar" => "ProjectSearch || ProjectReplace || BufferSearchBar",
        context => context,
    };
    let context = context.replace("Editor", "(Input && mode == editor)");
    KeyBindingContextPredicate::parse(&context).map_err(|_| ())
}

fn build(
    action: Box<dyn Action>,
    shortcut: &str,
    context: &str,
    equivalents: bool,
    line: usize,
    cx: &App,
) -> Result<KeyBinding, Invalid> {
    let selector = predicate(context).map_err(|_| Invalid::Context {
        line,
        value: context.into(),
    })?;
    KeyBinding::load(
        shortcut,
        action,
        Some(selector.into()),
        equivalents,
        None,
        cx,
    )
    .map_err(|_| Invalid::Shortcut {
        line,
        value: shortcut.into(),
    })
}

impl Live {
    pub fn install(mut actions: Vec<Registration>, cx: &mut App) {
        let os = cx.platform_info().os;
        let mut defaults = cx
            .key_bindings()
            .borrow()
            .bindings()
            .cloned()
            .collect::<Vec<_>>();
        for (id, action, context) in &actions {
            for keys in id.defaults(os).split('|').rev().filter(|k| !k.is_empty()) {
                let binding = build(
                    action.boxed_clone(),
                    keys,
                    context.unwrap_or("Workspace"),
                    false,
                    0,
                    cx,
                )
                .expect("valid default shortcut");
                defaults.push(binding.with_meta(BASE));
            }
        }
        actions.sort_by_key(|(id, _, _)| match id {
            Id::QuickOpen => 0,
            Id::CommandPalette => 1,
            Id::ProjectSearch => 2,
            Id::SaveAll => 3,
            Id::ReopenWithEncoding => 4,
            Id::GoToLine => 5,
            Id::GoBack => 6,
            Id::GoForward => 7,
            _ => 8,
        });
        cx.set_global(Self {
            navigation: Navigation::new(os),
            actions,
            defaults,
            active: Keymap::new(Vec::new()),
            labels: HashMap::new(),
        });
        Self::apply(
            Prepared {
                bindings: vec![],
                parsed: Bindings::default(),
            },
            cx,
        );
    }

    pub fn registered(&self, id: Id) -> Option<&dyn Action> {
        self.actions
            .iter()
            .find(|(key, _, _)| *key == id)
            .map(|(_, action, _)| &**action)
    }

    fn resolve(&self, name: &str) -> Option<&Registration> {
        self.actions.iter().find(|(id, _, _)| {
            *id != Id::AddFolderToProject && (action_id(*id) == name || id.id() == name)
        })
    }

    pub fn prepare(&self, text: &str, cx: &App) -> Result<Prepared, Invalid> {
        let mut parsed = Bindings::default();
        parsed.reload(text, cx.platform_info().os, |name| {
            self.resolve(name).is_some()
        })?;
        let mut bindings = Vec::with_capacity(parsed.entries.len());
        for entry in &parsed.entries {
            let action: Box<dyn Action> = match &entry.action {
                Some(name) => {
                    let (_, action, _) = self.resolve(name).expect("validated action");
                    if entry.unbind {
                        Box::new(Unbind(action.name().into()))
                    } else {
                        action.boxed_clone()
                    }
                }
                None => Box::new(NoAction),
            };
            let binding = build(
                action,
                &entry.shortcut,
                &entry.context,
                entry.equivalents,
                entry.line,
                cx,
            )?;
            bindings.push(binding.with_meta(USER));
        }
        Ok(Prepared { bindings, parsed })
    }

    pub fn apply(prepared: Prepared, cx: &mut App) {
        let os = cx.platform_info().os;
        let live = cx.global_mut::<Self>();
        let mut keys = live.defaults.clone();
        for binding in prepared.bindings {
            if !binding.action().as_any().is::<Unbind>() {
                keys.retain(|old| {
                    old.meta().is_none()
                        || old.keystrokes() != binding.keystrokes()
                        || old.predicate() != binding.predicate()
                });
            }
            keys.push(binding);
        }
        // テスト欄にも実際のキー解決器を使い、コマンド自体は実行しない。
        // Dùng cùng bộ phân giải phím cho ô thử nhưng không thực thi lệnh.
        live.active = Keymap::new(
            keys.iter()
                .filter(|key| key.meta().is_some())
                .cloned()
                .collect(),
        );
        live.labels.clear();
        for (id, action, _) in &live.actions {
            let mut labels = Vec::new();
            let mut custom = false;
            for binding in live.active.bindings_for_action(&**action).rev() {
                if custom && binding.meta() != Some(USER) {
                    break;
                }
                if *id == Id::AddFolderToProject {
                    continue;
                }
                custom = binding.meta() == Some(USER);
                if !labels.is_empty() {
                    labels.push(SharedString::from("/"));
                }
                labels.extend(
                    binding
                        .keystrokes()
                        .iter()
                        .map(|key| key.display(os).to_string().into()),
                );
            }
            live.labels.insert(*id, (labels, custom));
        }
        cx.clear_key_bindings();
        cx.bind_keys(keys);
    }

    pub fn label(&self, id: Id) -> &(Vec<SharedString>, bool) {
        &self.labels[&id]
    }

    pub fn test(&self, input: &[Keystroke], context: usize, os: OperatingSystem) -> Test {
        if context == 3 {
            return Test::Dialog;
        }
        let mut contexts = vec![
            KeyContext::new_with_defaults(os),
            KeyContext::parse("Workspace").unwrap(),
        ];
        let target = match context {
            0 => "Input mode = editor",
            1 => "ProjectPanel",
            _ => "Input BufferSearchBar ProjectSearch ProjectReplace",
        };
        contexts.push(KeyContext::parse(target).unwrap());
        let (matches, pending) = self.active.bindings_for_input(input, &contexts);
        if pending
            && let Some(binding) = self
                .active
                .possible_next_bindings_for_input(input, &contexts)
                .first()
        {
            return Test::Pending(binding.keystrokes()[input.len()].display(os).to_string());
        }
        if let Some(binding) = matches.first()
            && let Some((id, _, _)) = self
                .actions
                .iter()
                .find(|(_, action, _)| action.partial_eq(binding.action()))
        {
            return Test::Run(*id, binding.meta() == Some(USER));
        }
        if context != 1 && input.len() == 1 && input[0].key_char.is_some() {
            Test::Text
        } else {
            Test::None
        }
    }
}

pub enum Test {
    Dialog,
    Ime,
    Pending(String),
    Run(Id, bool),
    Text,
    None,
}
