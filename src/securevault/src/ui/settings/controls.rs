use super::*;
use gpui_kit::component::{Theme, input::InputEvent};
use securevault::{
    local::{Newline, Workspace as Store},
    settings::{
        NEW_ENCODINGS, update_user,
        view::{self, Change, Section},
    },
};
use serde_json::json;

pub(super) fn monospace(cx: &App) -> Vec<SharedString> {
    let system = cx.text_system();
    let mut names: Vec<SharedString> = system
        .all_font_names()
        .into_iter()
        .filter(|name| {
            let id = system.resolve_font(&font(name.clone()));
            let width = |c| system.advance(id, px(16.), c).ok().map(|s| s.width);
            let narrow = width('i');
            narrow.is_some() && narrow == width('W') && narrow == width('0')
        })
        .map(Into::into)
        .collect();
    names.sort();
    names.dedup();
    names
}

impl Settings {
    pub(super) fn controls(&self, cx: &Context<Self>) -> Div {
        let e = &prefs(cx).editor;
        let label = |key: &str| SharedString::from(tr(cx, key));
        let section = if self.page == "set_files" {
            Section::Files(view::Files {
                autosave: prefs(cx).autosave,
                trim: e.trim,
                final_newline: e.final_newline,
                endings: label(if e.new_ending == Newline::Lf {
                    "lf"
                } else {
                    "crlf"
                }),
                encoding: e.new_encoding.label().into(),
                editorconfig: e.use_editorconfig,
                restore_on_startup: e.restore_on_startup,
            })
        } else {
            Section::Editor(view::Editor {
                font: e
                    .font
                    .clone()
                    .map(Into::into)
                    .unwrap_or_else(|| Theme::global(cx).mono_font_family.clone()),
                size: e.font_size.unwrap_or(13.),
                tab: e.tab_size,
                hard_tabs: e.hard_tabs,
                wrap: label(match e.wrap_override {
                    None => "o_wrap_v",
                    Some(true) => "o_width",
                    Some(false) => "o_off",
                }),
                lines: e.line_numbers,
                whitespace: label(if e.selection_only {
                    "o_ws_v"
                } else if e.whitespace {
                    "o_always"
                } else {
                    "o_off"
                }),
                brackets: e.brackets,
                preview: e.preview_tabs,
            })
        };
        let weak = cx.weak_entity();
        view::section(
            section,
            palette(cx),
            label,
            &self.search.read(cx).value(),
            |key| match key {
                "o_font" => self.fonts.clone(),
                "o_wrap" => vec![label("o_wrap_v"), label("o_off"), label("o_width")],
                "o_ws" => vec![label("o_off"), label("o_ws_v"), label("o_always")],
                "o_eol" => vec![label("lf"), label("crlf")],
                "o_enc" => NEW_ENCODINGS.iter().map(|e| e.label().into()).collect(),
                _ => unreachable!(),
            },
            self.number.as_ref().map(|(key, state, _)| (*key, state)),
            move |key, event, w, cx| {
                let _ = weak.update(cx, |s, cx| s.change(key, event, w, cx));
            },
        )
    }

    fn persist(&mut self, key: &str, value: serde_json::Value, cx: &mut Context<Self>) {
        let result = config_file()
            .and_then(|f| update_user(&f.with_file_name("settings.json"), key, value).ok());
        if let Some(editor) = result {
            cx.global_mut::<Preferences>().editor = editor;
        } else {
            self.error = Some((None, SettingsError::Save));
        }
        cx.notify();
    }

    fn change(&mut self, key: &'static str, event: Change, w: &mut Window, cx: &mut Context<Self>) {
        use Change::*;
        let e = &prefs(cx).editor;
        let (setting, value) = match (key, event) {
            ("o_autosave", Toggle(on)) => {
                let saved = config_file().and_then(|f| {
                    std::fs::create_dir_all(f.parent()?).ok()?;
                    Store::default()
                        .set_autosave(&f.with_file_name("autosave.json"), on)
                        .ok()
                });
                if saved.is_some() {
                    cx.global_mut::<Preferences>().autosave = on;
                } else {
                    self.error = Some((None, SettingsError::Save));
                }
                cx.notify();
                return;
            }
            ("o_restore", Toggle(on)) => (
                "restore_on_startup",
                json!(if on { "last_session" } else { "none" }),
            ),
            ("o_editorconfig", Toggle(on)) => ("use_editorconfig", json!(on)),
            ("o_final", Toggle(on)) => ("ensure_final_newline_on_save", json!(on)),
            ("o_trim", Toggle(on)) => ("remove_trailing_whitespace_on_save", json!(on)),
            ("o_eol", Select(i)) => ("new_file_ending", json!(["lf", "crlf"][i])),
            ("o_enc", Select(i)) => ("new_file_encoding", json!(NEW_ENCODINGS[i].label())),
            ("o_lines", Toggle(on)) => ("line_numbers", json!(on)),
            ("o_brackets", Toggle(on)) => ("auto_close_brackets", json!(on)),
            ("o_preview_tabs", Toggle(on)) => ("preview_tabs", json!(on)),
            ("o_hardtabs", Toggle(on)) => ("hard_tabs", json!(on)),
            ("o_ws", Select(i)) => (
                "show_whitespaces",
                [json!(false), json!("selection"), json!(true)][i].clone(),
            ),
            ("o_wrap", Select(i)) => (
                "soft_wrap",
                json!([None, Some("none"), Some("editor_width")][i]),
            ),
            ("o_font", Select(i)) => ("buffer_font_family", json!(self.fonts[i].as_str())),
            ("o_tab" | "o_font_size", event) => {
                let (setting, current, min, max) = if key == "o_tab" {
                    ("tab_size", e.tab_size as i32, 1, 16)
                } else {
                    ("buffer_font_size", e.font_size.unwrap_or(13.) as i32, 8, 72)
                };
                if let Step(delta) = event {
                    (setting, json!((current + i32::from(delta)).clamp(min, max)))
                } else {
                    let state = cx.new(|cx| {
                        InputState::new(w, cx)
                            .validate(|s, _| s.len() <= 2 && s.bytes().all(|b| b.is_ascii_digit()))
                    });
                    state.update(cx, |s, cx| s.set_value(current.to_string(), w, cx));
                    let sub =
                        cx.subscribe_in(&state, w, move |s, state, event: &InputEvent, w, cx| {
                            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                                let value = state.read(cx).value().parse::<i32>().ok();
                                s.number = None;
                                if matches!(event, InputEvent::PressEnter { .. }) {
                                    w.focus(&s.focus, cx);
                                }
                                if let Some(n) = value {
                                    s.persist(setting, json!(n.clamp(min, max)), cx);
                                }
                                cx.notify();
                            }
                        });
                    w.focus(&state.focus_handle(cx), cx);
                    self.number = Some((key, state, sub));
                    cx.notify();
                    return;
                }
            }
            _ => unreachable!(),
        };
        self.persist(setting, value, cx);
    }
}
