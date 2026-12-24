use super::*;
use gpui_kit::component::input::InputEvent;
use notify::{RecursiveMode, Watcher};
use securevault::{
    local::Error,
    settings::keymap::{
        self as view, Command, Notice, Reset,
        bindings::{Duplicate, Invalid},
        file,
        live::{Live, Prepared, Registration, Test, action_id},
    },
    workspace::navigation::{Action as Id, Keymap as Navigation},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub(in crate::ui) fn keymap(cx: &App) -> &Navigation {
    &cx.global::<Live>().navigation
}

pub(in crate::ui) fn keymap_mut(cx: &mut App) -> &mut Navigation {
    &mut cx.global_mut::<Live>().navigation
}

pub(in crate::ui) fn bound_action(id: Id, cx: &App) -> Option<Box<dyn gpui_kit::Action>> {
    cx.global::<Live>()
        .registered(id)
        .map(|action| action.boxed_clone())
}

pub(in crate::ui) fn shortcut_label(id: Id, cx: &App) -> String {
    let labels = &cx.global::<Live>().label(id).0;
    labels
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn path() -> Option<PathBuf> {
    config_file().map(|p| p.with_file_name("keymap.json"))
}

#[derive(Default)]
struct Source {
    saved: Option<SharedString>,
    status: Option<Status>,
}
impl Global for Source {}

enum Status {
    Invalid(Invalid),
    Message(&'static str),
    Duplicate(Duplicate),
    Loaded(usize),
    Reset,
}

impl Status {
    fn notice(&self, cx: &App) -> (Notice, SharedString) {
        let error = |line: usize, key, value: &str| {
            let detail = tr(cx, key).replace("{value}", value);
            theme_label(
                tr(cx, "km_err_syntax"),
                &[("line", &line.to_string()), ("msg", &detail)],
            )
        };
        let message = match self {
            Self::Message(key) => return (Notice::Warning, tr(cx, key).into()),
            Self::Reset => return (Notice::Success, tr(cx, "km_reset_done").into()),
            Self::Loaded(count) => {
                return (
                    Notice::Success,
                    tr(cx, "km_ok").replace("{n}", &count.to_string()).into(),
                );
            }
            Self::Duplicate(dup) => {
                let keys = dup
                    .shortcut
                    .split_whitespace()
                    .filter_map(|s| Keystroke::parse_with_os(s, cx.platform_info().os).ok())
                    .map(|key| key.display(cx.platform_info().os).to_string())
                    .collect::<Vec<_>>()
                    .join(" ");
                let message = theme_label(
                    tr(cx, "km_dup"),
                    &[
                        ("keys", &keys),
                        ("ctx", &dup.context),
                        ("a", &dup.previous),
                        ("b", &dup.current),
                    ],
                );
                return (Notice::Info, message.into());
            }
            Self::Invalid(invalid) => match invalid {
                Invalid::Syntax(e) => error(e.line(), "km_bad_json", ""),
                Invalid::Structure { line, field } => error(*line, "km_bad_shape", field),
                Invalid::Context { line, value } => error(*line, "km_bad_context", value),
                Invalid::Shortcut { line, value } => error(*line, "km_bad_key", value),
                Invalid::Unknown { action, line } => theme_label(
                    tr(cx, "km_err_action"),
                    &[("line", &line.unwrap_or(1).to_string()), ("action", action)],
                ),
            },
        };
        (Notice::Warning, message.into())
    }
}

fn publish(mut ready: Prepared, saved: Option<SharedString>, reset: bool, cx: &mut App) {
    let count = ready.parsed.entries.len();
    let status = if reset {
        Some(Status::Reset)
    } else if let Some(dup) = ready.parsed.duplicate.take() {
        Some(Status::Duplicate(dup))
    } else {
        (count > 0).then_some(Status::Loaded(count))
    };
    Live::apply(ready, cx);
    cx.set_global(Source { saved, status });
    menus(cx);
    cx.refresh_windows();
}

fn reload_disk(cx: &mut App) {
    let Some(source) = path().and_then(|p| file::read(&p).ok()) else {
        cx.global_mut::<Source>().status = Some(Status::Message("km_read_error"));
        return;
    };
    let saved = source.map(SharedString::from);
    let last = cx.global::<Source>();
    if saved == last.saved && !matches!(last.status, Some(Status::Message("km_read_error"))) {
        return;
    }
    match cx
        .global::<Live>()
        .prepare(saved.as_deref().unwrap_or("[]"), cx)
    {
        Ok(ready) => publish(ready, saved, false, cx),
        Err(invalid) => cx.set_global(Source {
            saved,
            status: Some(Status::Invalid(invalid)),
        }),
    }
}

pub(in crate::ui) fn install_keymap(actions: Vec<Registration>, cx: &mut App) {
    Live::install(actions, cx);
    cx.set_global(Source::default());
    reload_disk(cx);
    let Some(path) = path() else { return };
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let dirty = Arc::new(AtomicBool::new(false));
    let signal = dirty.clone();
    let Ok(mut watcher) =
        notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if event.is_err()
                || event.is_ok_and(|e| e.paths.iter().any(|p| p.ends_with("keymap.json")))
            {
                signal.store(true, Ordering::Release);
            }
        })
    else {
        return;
    };
    if watcher.watch(parent, RecursiveMode::NonRecursive).is_err() {
        return;
    }
    let timer = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let _watcher = watcher;
        loop {
            timer.timer(Duration::from_millis(200)).await;
            if dirty.swap(false, Ordering::AcqRel) {
                cx.update(reload_disk);
            }
        }
    })
    .detach();
}

pub(super) struct Page {
    search: Entity<InputState>,
    json: Entity<TextareaState>,
    tester: Entity<InputState>,
    _intercept: Subscription,
    saved: Option<SharedString>,
    warning: Option<Status>,
    reset: Option<Reset>,
    vietnamese: bool,
    context: usize,
    strokes: Vec<Keystroke>,
    result: Option<Test>,
    timeout: Option<Task<()>>,
}

impl Page {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Settings>) -> Self {
        let search = cx.new(|cx| InputState::new(w, cx).placeholder(tr(cx, "km_search")));
        let json = cx.new(|cx| TextareaState::new(w, cx).soft_wrap(false));
        let tester = cx.new(|cx| InputState::new(w, cx).placeholder(tr(cx, "km_test_ph")));
        let saved = cx.global::<Source>().saved.clone();
        json.update(cx, |s, cx| {
            s.set_value(saved.as_deref().unwrap_or("[]").to_owned(), w, cx)
        });
        cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        cx.subscribe(&json, |s, field, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change | InputEvent::Blur)
                && !field.read(cx).is_composing()
            {
                let value = field.read(cx).value();
                if value.trim().is_empty() && matches!(event, InputEvent::Change) {
                    return;
                }
                s.keys.save(value, false, cx);
            }
        })
        .detach();
        cx.observe_global_in::<Source>(w, |s, w, cx| {
            s.keys.sync(false, w, cx);
            cx.notify();
        })
        .detach();
        let weak = cx.weak_entity();
        let handle = tester.focus_handle(cx);
        let _intercept = cx.intercept_keystrokes(move |event, w, cx| {
            if !handle.is_focused(w)
                || event.keystroke.is_modifier_key()
                || event.keystroke.key == "tab"
            {
                return;
            }
            let _ = weak.update(cx, |s, cx| {
                if s.page != "set_keymap" || s.keys.confirming() {
                    return;
                }
                s.keys.test(&event.keystroke, w, cx);
            });
        });
        Self {
            search,
            json,
            tester,
            _intercept,
            saved,
            warning: None,
            reset: None,
            vietnamese: prefs(cx).appearance.vietnamese,
            context: 0,
            strokes: vec![],
            result: None,
            timeout: None,
        }
    }

    pub(super) fn translate(&mut self, w: &mut Window, cx: &mut Context<Settings>) {
        let vi = prefs(cx).appearance.vietnamese;
        if self.vietnamese != vi {
            self.vietnamese = vi;
            self.search
                .update(cx, |s, cx| s.set_placeholder(tr(cx, "km_search"), w, cx));
            self.tester
                .update(cx, |s, cx| s.set_placeholder(tr(cx, "km_test_ph"), w, cx));
        }
    }

    fn sync(&mut self, force: bool, w: &mut Window, cx: &mut Context<Settings>) {
        let disk = &cx.global::<Source>().saved;
        if self.saved == *disk && !force {
            return;
        }
        if !force
            && (self.reset.is_some()
                || self.json.read(cx).value().as_str() != self.saved.as_deref().unwrap_or("[]"))
        {
            self.warning = Some(Status::Message("km_external"));
            return;
        }
        self.saved = disk.clone();
        self.warning = None;
        let text = self.saved.as_deref().unwrap_or("[]").to_owned();
        self.json.update(cx, |s, cx| s.set_value(text, w, cx));
    }

    pub(super) fn reload(&mut self, w: &mut Window, cx: &mut Context<Settings>) {
        reload_disk(cx);
        self.sync(false, w, cx);
    }

    fn save(&mut self, value: SharedString, reset: bool, cx: &mut Context<Settings>) -> bool {
        cx.notify();
        if !reset && value.as_str() == self.saved.as_deref().unwrap_or("[]") {
            self.warning = None;
            return true;
        }
        let ready = match cx.global::<Live>().prepare(&value, cx) {
            Ok(result) => result,
            Err(invalid) => {
                self.warning = Some(Status::Invalid(invalid));
                return false;
            }
        };
        let result = path()
            .ok_or(Error::Decode)
            .and_then(|p| file::save(&p, self.saved.as_deref(), &value, reset));
        if let Err(error) = result {
            self.warning = Some(Status::Message(match error {
                Error::Occupied => "km_external",
                _ if reset => "km_reset_error",
                _ => "km_save_error",
            }));
            return false;
        }
        self.saved = Some(value);
        self.warning = None;
        publish(ready, self.saved.clone(), reset, cx);
        self.resolve(cx);
        true
    }

    pub(super) fn confirming(&self) -> bool {
        self.reset.is_some()
    }

    pub(super) fn confirm(&mut self, yes: bool, w: &mut Window, cx: &mut Context<Settings>) {
        let Some(reset) = self.reset.take() else {
            return;
        };
        reset.restore(w, cx);
        if yes && self.save("[]".into(), true, cx) {
            self.json.update(cx, |s, cx| s.set_value("[]", w, cx));
        }
        cx.notify();
    }

    pub(super) fn dialog(&self, cx: &Context<Settings>) -> Option<Div> {
        let reset = self.reset.as_ref()?;
        let weak = cx.weak_entity();
        Some(reset.render(
            palette(cx),
            |key| tr(cx, key).into(),
            move |yes, w, cx| {
                let _ = weak.update(cx, |s, cx| s.keys.confirm(yes, w, cx));
            },
        ))
    }

    fn command(&mut self, event: Command, w: &mut Window, cx: &mut Context<Settings>) {
        match event {
            Command::Open => {
                reload_disk(cx);
                self.sync(
                    matches!(self.warning, Some(Status::Message("km_external"))),
                    w,
                    cx,
                );
                w.focus(&self.json.focus_handle(cx), cx);
            }
            Command::Reset => self.reset = Some(Reset::open(w, cx)),
            Command::Context(index) => {
                self.context = index;
                self.resolve(cx);
                w.focus(&self.tester.focus_handle(cx), cx);
            }
        }
        cx.notify();
    }

    fn resolve(&mut self, cx: &mut Context<Settings>) {
        self.timeout = None;
        self.result = (!self.strokes.is_empty()).then(|| {
            cx.global::<Live>()
                .test(&self.strokes, self.context, cx.platform_info().os)
        });
        if matches!(self.result, Some(Test::Pending(_))) {
            let timer = cx.background_executor().clone();
            self.timeout = Some(cx.spawn(async move |weak, cx| {
                timer.timer(Duration::from_millis(1500)).await;
                let _ = weak.update(cx, |s, cx| {
                    s.keys.result = Some(Test::None);
                    cx.notify();
                });
            }));
        }
    }

    fn test(&mut self, key: &Keystroke, w: &mut Window, cx: &mut Context<Settings>) {
        if self.tester.read(cx).is_composing() || key.is_ime_in_progress() {
            self.strokes.clear();
            self.timeout = None;
            self.result = Some(Test::Ime);
        } else {
            cx.stop_propagation();
            w.prevent_default();
            if !matches!(self.result, Some(Test::Pending(_))) {
                self.strokes.clear();
            }
            self.strokes.push(key.clone());
            self.resolve(cx);
            let keys = self
                .strokes
                .iter()
                .map(|k| k.display(cx.platform_info().os).to_string())
                .collect::<Vec<_>>()
                .join(" ");
            self.tester.update(cx, |s, cx| s.set_value(keys, w, cx));
        }
        cx.notify();
    }

    pub(super) fn render(&self, cx: &Context<Settings>) -> Div {
        let live = cx.global::<Live>();
        let rows = live
            .actions
            .iter()
            .filter(|(id, _, _)| *id != Id::AddFolderToProject)
            .map(|(id, _, _)| {
                let (keys, user) = live.label(*id);
                view::Binding {
                    id: action_id(*id).into(),
                    title: workspace::action_label(*id, cx).into(),
                    keys: keys.clone(),
                    user: *user,
                }
            })
            .collect::<Vec<_>>();
        let mut chord_hint = None;
        let result = self.result.as_ref().map(|test| {
            let keys = self.tester.read(cx).value();
            let context = [
                "km_ctx_editor",
                "km_ctx_tree",
                "km_ctx_search",
                "km_ctx_dialog",
            ][self.context];
            let (label, action, source) = match test {
                Test::Run(id, user) => (
                    "km_res_run",
                    action_id(*id),
                    tr(cx, if *user { "km_user" } else { "km_default" }),
                ),
                Test::Ime => ("km_res_ime", "", ""),
                Test::Dialog => ("km_res_dialog", "", ""),
                Test::Text => ("km_res_text", "", ""),
                Test::None => ("km_res_none", "", ""),
                Test::Pending(second) => {
                    chord_hint = Some(
                        theme_label(tr(cx, "km_chord"), &[("first", &keys), ("second", second)])
                            .into(),
                    );
                    ("km_res_wait", "", "")
                }
            };
            theme_label(
                tr(cx, label),
                &[
                    ("keys", &keys),
                    ("action", action),
                    ("src", source),
                    ("ctx", &tr(cx, context).to_lowercase()),
                ],
            )
            .into()
        });
        let weak = cx.weak_entity();
        view::Keymap {
            search: &self.search,
            json: &self.json,
            tester: &self.tester,
            bindings: &rows,
            notice: self
                .warning
                .as_ref()
                .or(cx.global::<Source>().status.as_ref())
                .map(|s| s.notice(cx)),
            context: self.context,
            result,
            chord_hint,
        }
        .render(
            palette(cx),
            |key| tr(cx, key).into(),
            cx,
            move |event, w, cx| {
                let _ = weak.update(cx, |s, cx| s.keys.command(event, w, cx));
            },
        )
    }
}
