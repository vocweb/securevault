use super::*;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use securevault::search::{Query, SearchError};
use securevault::workspace::project_search::{Document as Source, ProjectSearch as Engine, Scope};
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

mod apply;
mod sources;
mod view;

use sources::{OpenFile, Sources};

actions!(search, [ReplaceNext, ReplaceAll, ToggleIncludeIgnored]);

const PLACEHOLDERS: [&str; 4] = [
    "p05_se_ph",
    "p05_se_replace_ph",
    "p05_se_include_ph",
    "p05_se_exclude_ph",
];
const QUERY: usize = 0;
const REPLACE: usize = 1;
const INCLUDE: usize = 2;
const EXCLUDE: usize = 3;

type Position = (usize, usize);

struct Resume {
    group: usize,
    path: PathBuf,
    offset: usize,
}

#[derive(Clone, Copy)]
enum OptionKey {
    Case,
    Word,
    Regex,
    Open,
    Ignored,
}

#[derive(Default)]
struct Progress {
    done: AtomicUsize,
    total: AtomicUsize,
}

struct Results {
    model: Engine,
    sources: Sources,
    count: usize,
    rows: Vec<(usize, Option<usize>)>,
    folded: HashSet<usize>,
    selected: Option<Position>,
}

impl Results {
    fn rebuild(&mut self) {
        self.rows.clear();
        if let Ok(files) = self.model.files() {
            for (file, matches) in files.enumerate() {
                self.rows.push((file, None));
                if !self.folded.contains(&file) {
                    self.rows
                        .extend((0..matches.ranges.len()).map(|hit| (file, Some(hit))));
                }
            }
        }
    }

    fn stale(&self, workspace: &Workspace, cx: &App) -> Option<&'static str> {
        let request = self.model.request()?;
        if self.sources.changed.load(Ordering::Acquire)
            || request.scope.roots != workspace.tree.roots
            || self.sources.open.len() != workspace.docs.len()
        {
            return Some("p05_se_stale_files");
        }
        self.sources
            .open
            .iter()
            .zip(&workspace.docs)
            .any(|(before, doc)| !before.current(doc, cx))
            .then_some("p05_se_stale_edited")
    }
}

#[derive(Default)]
pub(super) struct SearchTab {
    pane: Option<usize>,
    active: bool,
    fields: Option<[Entity<InputState>; 4]>,
    results_focus: Option<FocusHandle>,
    query: Option<Query>,
    scope: Scope,
    replacement: String,
    touched: bool,
    results: Option<Results>,
    error: Option<SearchError>,
    stale: Option<&'static str>,
    notice: Option<(usize, usize)>,
    progress: Option<Arc<Progress>>,
    debounce: Option<Task<()>>,
    monitor: Option<Task<()>>,
    pending: Option<Task<()>>,
    scroll: UniformListScrollHandle,
}

impl SearchTab {
    fn fields(&self) -> &[Entity<InputState>; 4] {
        self.fields.as_ref().unwrap()
    }

    fn query(&self) -> &Query {
        self.query.as_ref().unwrap()
    }

    pub(super) fn composing(&self, cx: &App) -> bool {
        self.fields()
            .iter()
            .any(|field| field.read(cx).is_composing())
    }

    pub(super) fn ready(&self, cx: &App) -> bool {
        self.progress.is_none()
            && self.pending.is_none()
            && self.debounce.is_none()
            && self.stale.is_none()
            && self.error.is_none()
            && self
                .results
                .as_ref()
                .is_some_and(|r| r.count != 0 && r.sources.skipped == 0)
            && !self.composing(cx)
    }
}

// 波括弧内とエスケープされたカンマはパターンの一部として扱う。
// Giữ dấu phẩy trong ngoặc nhọn hoặc đã thoát bên trong cùng một mẫu.
fn patterns(text: &str) -> Vec<String> {
    let (mut depth, mut escaped) = (0usize, false);
    text.split(|c| {
        if escaped {
            escaped = false;
        } else {
            match c {
                '\\' => escaped = true,
                '{' => depth += 1,
                '}' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => return true,
                _ => (),
            }
        }
        false
    })
    .map(str::trim)
    .filter(|p| !p.is_empty())
    .map(str::to_owned)
    .collect()
}

impl Workspace {
    pub(super) fn search_selected(&self, pane: usize) -> bool {
        self.project_search.pane == Some(pane) && self.project_search.active
    }

    pub(super) fn project_search_notice(&self, cx: &App) -> Option<String> {
        let (count, files) = self.project_search.notice?;
        self.search_selected(self.focused).then(|| {
            tr(cx, "p05_n_replaced")
                .replace("{n}", &count.to_string())
                .replace("{files}", &files.to_string())
        })
    }

    pub(super) fn hide_project_search(&mut self, pane: usize) {
        if self.search_selected(pane) {
            self.project_search.active = false;
            self.project_search.pending = None;
        }
    }

    pub(super) fn close_project_search(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.search_selected(self.focused) {
            return false;
        }
        self.project_search = SearchTab::default();
        self.focus_tab(w, cx);
        true
    }

    pub(super) fn cycle_project_search(
        &mut self,
        delta: isize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.project_search.pane != Some(self.focused) {
            return false;
        }
        let pane = &self.panes[&self.focused];
        if self.project_search.active {
            let index = if delta > 0 { 0 } else { pane.tabs.len() - 1 };
            self.activate(pane.tabs[index].doc, self.focused, true, w, cx);
        } else if (delta > 0 && pane.selected + 1 == pane.tabs.len())
            || (delta < 0 && pane.selected == 0)
        {
            self.open_project_search(w, cx);
        } else {
            return false;
        }
        true
    }

    pub(super) fn open_project_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        if self.project_search.fields.is_none() {
            let fields = PLACEHOLDERS
                .map(|key| cx.new(|cx| InputState::new(w, cx).placeholder(tr(cx, key))));
            for (i, field) in fields.iter().enumerate() {
                cx.subscribe(field, move |s, field, event: &InputEvent, cx| {
                    if !matches!(event, InputEvent::Change) {
                        return;
                    }
                    let tab = &mut s.project_search;
                    if !tab.fields.as_ref().is_some_and(|all| all[i] == field) {
                        return;
                    }
                    tab.pending = None;
                    tab.notice = None;
                    if i == REPLACE {
                        tab.replacement = field.read(cx).text().to_string();
                        tab.touched = true;
                        cx.notify();
                    } else {
                        s.queue_project_search(i == QUERY, cx);
                    }
                })
                .detach();
            }
            self.project_search.fields = Some(fields);
            self.project_search.results_focus = Some(cx.focus_handle().tab_stop(true));
            self.project_search.query = Some(Query::literal(""));
        }
        let tab = &mut self.project_search;
        let pane = *tab.pane.get_or_insert(self.focused);
        self.focused = pane;
        tab.active = true;
        self.generation += 1;
        self.panes[&pane]
            .scroll
            .scroll_to_item(self.panes[&pane].tabs.len());
        tab.fields()[QUERY].update(cx, |field, cx| {
            field.focus(w, cx);
            field.select_all(w, cx);
        });
        cx.notify();
    }

    pub(super) fn check_project_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.project_search.pane else {
            return;
        };
        if !self.panes.contains_key(&owner) {
            self.project_search.pane = Some(self.focused);
            self.project_search.active = false;
            self.project_search.pending = None;
        }
        for (field, key) in self.project_search.fields().iter().zip(PLACEHOLDERS) {
            let label = tr(cx, key);
            if field.read(cx).presentation().placeholder().as_ref() != label {
                field.update(cx, |s, cx| s.set_placeholder(label, w, cx));
            }
        }
        if self.project_search.stale.is_none() {
            self.project_search.stale = self
                .project_search
                .results
                .as_ref()
                .and_then(|r| r.stale(self, cx));
        }
        if self.project_search.stale.is_some() {
            self.project_search.pending = None;
            self.project_search.notice = None;
        }
    }

    fn toggle_search(&mut self, option: OptionKey, cx: &mut Context<Self>) {
        let tab = &mut self.project_search;
        if tab.composing(cx) {
            return;
        }
        let q = tab.query.as_mut().unwrap();
        match option {
            OptionKey::Case => q.match_case ^= true,
            OptionKey::Word => q.whole_word ^= true,
            OptionKey::Regex => q.regex ^= true,
            OptionKey::Open => tab.scope.open_only ^= true,
            OptionKey::Ignored => tab.scope.include_ignored ^= true,
        }
        tab.notice = None;
        self.run_project_search(None, cx);
    }

    fn queue_project_search(&mut self, query: bool, cx: &mut Context<Self>) {
        let tab = &mut self.project_search;
        tab.progress = None;
        tab.monitor = None;
        tab.error = None;
        tab.stale = tab.results.as_ref().map(|_| {
            if query {
                "p05_se_stale_query"
            } else {
                "p05_se_stale_filters"
            }
        });
        tab.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update(cx, |s, cx| s.run_project_search(None, cx));
        }));
        cx.notify();
    }

    fn run_project_search(&mut self, next: Option<Resume>, cx: &mut Context<Self>) {
        let tab = &mut self.project_search;
        tab.debounce = None;
        tab.pending = None;
        tab.progress = None;
        tab.results = None;
        tab.error = None;
        tab.stale = None;
        tab.monitor = None;
        let text = tab.fields()[QUERY].read(cx).text().to_string();
        tab.scope.include = patterns(&tab.fields()[INCLUDE].read(cx).text().to_string());
        tab.scope.exclude = patterns(&tab.fields()[EXCLUDE].read(cx).text().to_string());
        tab.scope.roots.clone_from(&self.tree.roots);
        tab.query.as_mut().unwrap().text = text;
        cx.notify();
        if tab.query().text.is_empty() {
            return;
        }
        let scope = tab.scope.clone();
        let query = tab.query().clone();
        let stamps = self
            .docs
            .iter()
            .map(|doc| OpenFile::capture(doc, cx))
            .collect();
        let buffers = self
            .docs
            .iter()
            .enumerate()
            .filter_map(|(index, doc)| {
                let path = match &doc.path {
                    Some(path) => path.clone(),
                    None if scope.roots.is_empty() => PathBuf::from(doc.name(cx)),
                    None => return None,
                };
                let editor = doc.editor.read(cx);
                Some(Source {
                    id: index as u64,
                    path,
                    open: true,
                    ignored: false,
                    revision: editor.generation(),
                    text: editor.snapshot(),
                })
            })
            .collect();
        let progress = Arc::new(Progress::default());
        let ticket = Arc::downgrade(&progress);
        tab.progress = Some(progress.clone());
        let job =
            cx.background_spawn(
                async move { sources::scan(query, scope, buffers, stamps, &progress) },
            );
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |s, cx| {
                let tab = &mut s.project_search;
                if !tab
                    .progress
                    .as_ref()
                    .is_some_and(|p| ticket.ptr_eq(&Arc::downgrade(p)))
                {
                    return;
                }
                tab.progress = None;
                match outcome {
                    Ok((model, sources)) => {
                        let count = model.files().unwrap().map(|f| f.ranges.len()).sum();
                        let mut results = Results {
                            model,
                            sources,
                            count,
                            selected: None,
                            rows: Vec::new(),
                            folded: HashSet::new(),
                        };
                        results.rebuild();
                        let mut scroll = 0;
                        if let Some(next) = next {
                            // 置換後も一致する挿入文字を再度置換しない。
                            // Không thay lại phần vừa chèn dù nó vẫn khớp truy vấn.
                            results.selected = results
                                .model
                                .files()
                                .unwrap()
                                .enumerate()
                                .skip(next.group)
                                .find_map(|(group, file)| {
                                    let hit = if file.document.path == next.path {
                                        file.ranges.partition_point(|r| r.start < next.offset)
                                    } else {
                                        0
                                    };
                                    (hit < file.ranges.len()).then_some((group, hit))
                                });
                            if let Some((group, hit)) = results.selected {
                                scroll = results
                                    .rows
                                    .iter()
                                    .position(|row| *row == (group, Some(hit)))
                                    .unwrap();
                            }
                        }
                        tab.results = Some(results);
                        tab.scroll.scroll_to_item(scroll, ScrollStrategy::Top);
                    }
                    Err(error) => tab.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        tab.monitor = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let active = this.update(cx, |s, cx| {
                    let tab = &s.project_search;
                    if tab.progress.is_some() {
                        cx.notify();
                        return true;
                    }
                    if tab.stale.is_none()
                        && let Some(results) = &tab.results
                    {
                        if !results.sources.changed.load(Ordering::Acquire) {
                            return !tab.scope.roots.is_empty();
                        }
                        cx.notify();
                    }
                    false
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        }));
    }
}
