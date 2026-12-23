use super::*;
use serde_json::{Value, json};

pub(super) struct Session {
    layout: Value,
    files: HashMap<PathBuf, Loaded>,
    missing: Vec<PathBuf>,
}

fn path(value: &Value) -> Option<PathBuf> {
    let path = PathBuf::from(value.as_str()?);
    path.is_absolute().then_some(path)
}

impl Session {
    pub(super) fn load() -> Option<Self> {
        let bytes = std::fs::read(config_file()?.with_file_name("session.json")).ok()?;
        let layout: Value = serde_json::from_slice(&bytes).ok()?;
        let mut files = HashMap::new();
        let mut missing = Vec::new();
        for pane in layout["panes"].as_array()?.iter().take(2) {
            for tab in pane["tabs"].as_array()? {
                let Some(file) = path(&tab["path"]) else {
                    continue;
                };
                if files.contains_key(&file) || missing.contains(&file) {
                    continue;
                }
                // セッションには本文を保存せず、再起動時のディスクを正とする。
                // Phiên không chứa nội dung, khi khởi động lại phải đọc bản hiện tại từ đĩa.
                match Workspace::read_text(&file) {
                    Ok(loaded) => {
                        files.insert(file, loaded);
                    }
                    Err(_) => missing.push(file),
                }
            }
        }
        Some(Self {
            layout,
            files,
            missing,
        })
    }
}

impl Workspace {
    pub(super) fn save_session(&self, cx: &App) {
        let Some(file) = config_file() else { return };
        let mut panes = Vec::new();
        for (&id, pane) in &self.panes {
            let tabs: Vec<_> = pane.tabs.iter().enumerate().filter_map(|(i,tab)| {
                let doc = &self.docs[tab.doc];
                let path = doc.path.as_ref()?.to_str()?;
                let view = doc.editor.read(cx).pane(tab.view).read(cx);
                let range = view.selected_range();
                let scroll = view.scroll_offset();
                Some(json!({"path":path,"active":i==pane.selected,"start":range.start,"end":range.end,"x":f32::from(scroll.x),"y":f32::from(scroll.y),"preview":tab.preview}))
            }).collect();
            if !tabs.is_empty() {
                panes.push(json!({"active":id==self.focused,"tabs":tabs}));
            }
        }
        let roots: Vec<_> = self.tree.roots.iter().filter_map(|p| p.to_str()).collect();
        let state = json!({"roots":roots,"panes":panes,"sidebar":self.sidebar,"down":self.layout==Layout::Down});
        if securevault::settings::save_session(&file.with_file_name("session.json"), &state)
            .is_err()
        {
            eprintln!("{}", tr(cx, "session_write_failed"));
        }
    }

    pub(super) fn resume_session(
        &mut self,
        session: Session,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.generation != 0
            || self.docs.len() != 1
            || self.docs[0].path.is_some()
            || self.docs[0].editor.read(cx).generation() != 0
            || self.batch
        {
            return;
        }
        let Session {
            layout,
            mut files,
            mut missing,
        } = session;
        for root in layout["roots"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(path)
        {
            if root.is_dir() {
                self.expand(root, true, w, cx);
            } else {
                missing.push(root);
            }
        }
        let mut focused = 0;
        let mut count = 0;
        for pane in layout["panes"].as_array().into_iter().flatten().take(2) {
            let mut selected = 0;
            let mut opened = false;
            for tab in pane["tabs"].as_array().into_iter().flatten() {
                let Some(file) = path(&tab["path"]) else {
                    continue;
                };
                let data = files.remove(&file);
                let id = data.as_ref().map(|d| d.id).unwrap_or_default();
                let existing = self.document_index(&file, id);
                if existing.is_none() && data.is_none() {
                    continue;
                }
                if !opened {
                    if count == 0 {
                        self.docs.clear();
                        self.panes.get_mut(&0).unwrap().tabs.clear();
                    } else {
                        self.panes.insert(count, Pane::new(count, w, cx));
                        self.next_pane = count + 1;
                        self.layout = if layout["down"] == true {
                            Layout::Down
                        } else {
                            Layout::Right
                        };
                    }
                    opened = true;
                    self.focused = count;
                }
                if let Some(index) = existing {
                    self.activate(index, count, false, w, cx);
                } else if let Some(data) = data {
                    self.add(Some(file), data, false, w, cx);
                }
                let group = self.panes.get_mut(&count).unwrap();
                if tab["active"] == true {
                    selected = group.selected;
                }
                let current = &mut group.tabs[group.selected];
                current.preview = tab["preview"] == true;
                let editor = self.docs[current.doc]
                    .editor
                    .read(cx)
                    .pane(current.view)
                    .clone();
                editor.update(cx, |state, cx| {
                    let offset = |key: &str| {
                        let text = state.text();
                        let byte = (tab[key].as_u64().unwrap_or_default() as usize).min(text.len());
                        text.floor_char_boundary(byte)
                    };
                    let start = offset("start");
                    let end = offset("end").max(start);
                    state.set_selected_range(start..end, cx);
                    let pixel = |k: &str| px(tab[k].as_f64().unwrap_or_default() as f32);
                    state.set_scroll_offset(point(pixel("x"), pixel("y")), cx);
                });
            }
            if opened {
                self.panes.get_mut(&count).unwrap().select(selected);
                if pane["active"] == true {
                    focused = count;
                }
                count += 1;
            }
        }
        self.sidebar = layout["sidebar"].as_bool().unwrap_or(true);
        self.focused = focused;
        self.focus_tab(w, cx);
        for path in missing {
            self.open_error(self.generation, open::OpenIssue::read(path), w, cx);
        }
    }
}
