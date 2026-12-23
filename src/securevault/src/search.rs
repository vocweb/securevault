use crate::{Revision, SelectionChange, SplitEditor};
use fancy_regex::{Regex, RegexBuilder, RegexInput};
use gpui_kit::base::input::{TextDecoration, TextDecorationCollection};
use gpui_kit::component::RopeExt;
use gpui_kit::component::input::{EditorState, Rope};
use gpui_kit::{App, Context, Entity, HighlightStyle, Hsla, Task, Window};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::{Arc, LazyLock};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub regex: bool,
    pub match_case: bool,
    pub whole_word: bool,
    pub in_selection: bool,
    pub match_limit: usize,
    pub backtrack_limit: usize,
    pub byte_limit: usize,
}

impl Query {
    pub fn literal(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            regex: false,
            match_case: false,
            whole_word: false,
            in_selection: false,
            match_limit: 100_000,
            backtrack_limit: 1_000_000,
            byte_limit: 64 * 1024 * 1024,
        }
    }

    pub fn regex(text: impl Into<String>) -> Self {
        Self {
            regex: true,
            ..Self::literal(text)
        }
    }

    fn compile(&self) -> Result<Regex, SearchError> {
        let mut pattern = if self.regex {
            Cow::Borrowed(self.text.as_str())
        } else {
            fancy_regex::escape(&self.text)
        };
        if self.whole_word {
            if self.regex {
                fancy_regex::Expr::parse_tree(&pattern).map_err(SearchError::Regex)?;
            }
            pattern = Cow::Owned(format!(r"(?<!\w)(?:{pattern})(?!\w)"));
        }
        RegexBuilder::new(&pattern)
            .case_insensitive(!self.match_case)
            .multi_line(true)
            .crlf(true)
            .backtrack_limit(self.backtrack_limit)
            .build()
            .map_err(SearchError::Regex)
    }
}

#[derive(Clone, Debug)]
pub enum SearchError {
    Pending,
    Stale,
    Limit,
    Regex(fancy_regex::Error),
    Glob(globset::Error),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Next,
    Previous,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Replace {
    Next,
    All,
}

#[derive(Clone)]
struct Request {
    query: Arc<Query>,
    scopes: Vec<Range<usize>>,
}

struct Job(Arc<Request>);
struct Outcome(Arc<Request>, Result<Matches, SearchError>);

pub(crate) type Edits<'a> = Vec<(Range<usize>, Cow<'a, str>)>;

#[derive(Default)]
pub(crate) struct Matches {
    pub(crate) ranges: Vec<Range<usize>>,
    names: Arc<[Option<String>]>,
    captures: Vec<Option<Range<usize>>>,
}

impl Job {
    fn run(self, text: &Rope) -> Outcome {
        let result = self.scan(text);
        Outcome(self.0, result)
    }

    fn scan(&self, text: &Rope) -> Result<Matches, SearchError> {
        let query = &self.0.query;
        if query.text.is_empty() {
            return Ok(Matches::default());
        }
        if Arc::strong_count(&self.0) == 1 {
            return Err(SearchError::Stale);
        }
        Matcher::new(query)?.scan(text, self.0.scopes.iter().cloned(), || {
            Arc::strong_count(&self.0) == 1
        })
    }
}

pub(crate) struct Matcher {
    regex: Regex,
    names: Arc<[Option<String>]>,
    in_selection: bool,
    remaining: usize,
    slots: usize,
}

impl Matcher {
    pub(crate) fn new(query: &Query) -> Result<Self, SearchError> {
        let regex = query.compile()?;
        let names = if regex.captures_len() > 1 {
            regex
                .capture_names()
                .skip(1)
                .map(|name| name.map(str::to_owned))
                .collect()
        } else {
            Arc::default()
        };
        Ok(Self {
            regex,
            names,
            in_selection: query.in_selection,
            remaining: query.match_limit,
            slots: query.byte_limit / size_of::<Option<Range<usize>>>(),
        })
    }

    pub(crate) fn scan(
        &mut self,
        text: &Rope,
        scopes: impl IntoIterator<Item = Range<usize>>,
        canceled: impl Fn() -> bool,
    ) -> Result<Matches, SearchError> {
        let mut hits = Matches {
            ranges: Vec::new(),
            names: self.names.clone(),
            captures: Vec::new(),
        };
        let scopes = scopes.into_iter();
        if scopes.size_hint().1 == Some(0) {
            return Ok(hits);
        }
        // 部分文字列に切り出すと、選択端の単語境界と先読み・後読みが変わる。
        // Cắt chuỗi theo vùng chọn sẽ làm sai biên từ và ngữ cảnh trước, sau vùng chọn.
        let text: Cow<'_, str> = text.slice(..).into();
        for scope in scopes {
            if scope.start > scope.end
                || scope.end > text.len()
                || !text.is_char_boundary(scope.start)
                || !text.is_char_boundary(scope.end)
            {
                return Err(SearchError::Stale);
            }
            if self.in_selection && scope.is_empty() {
                continue;
            }
            let input = RegexInput::new(text.as_ref()).range(scope);
            for result in self.regex.captures_iter_input(input) {
                if canceled() {
                    return Err(SearchError::Stale);
                }
                let captures = result.map_err(SearchError::Regex)?;
                let range = captures.get(0).unwrap().range();
                if range.is_empty() && hits.ranges.last() == Some(&range) {
                    continue;
                }
                // 多数の捕捉グループがあると、件数だけではメモリ使用量を制限できない。
                // Chỉ giới hạn số kết quả không đủ khống chế bộ nhớ khi có nhiều nhóm bắt.
                self.remaining = self.remaining.checked_sub(1).ok_or(SearchError::Limit)?;
                self.slots = self
                    .slots
                    .checked_sub(hits.names.len())
                    .ok_or(SearchError::Limit)?;
                hits.ranges.push(range);
                hits.captures
                    .extend((1..captures.len()).map(|i| captures.get(i).map(|m| m.range())));
            }
        }
        Ok(hits)
    }
}

enum Part<'a> {
    Text(&'a str),
    Group(usize),
}

impl Matches {
    fn template<'a>(&self, replacement: &'a str) -> Result<Vec<Part<'a>>, SearchError> {
        // $1日 の「日」をグループ名に含めず、$$1 は文字列の $1 として扱う。
        // Không gộp 日 vào tên nhóm trong $1日, còn $$1 phải tạo ra chuỗi $1.
        static REFERENCE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\$\$|\$\{(\w+)\}|\$([0-9]+)|\$([^\W\d]\w*)").unwrap());
        let mut parts = Vec::new();
        let mut end = 0;
        for result in REFERENCE.captures_iter(replacement) {
            let captures = result.map_err(SearchError::Regex)?;
            let token = captures.get(0).unwrap();
            parts.push(Part::Text(&replacement[end..token.start()]));
            end = token.end();
            if token.as_str() == "$$" {
                parts.push(Part::Text("$"));
                continue;
            }
            let name = (1..4).find_map(|i| captures.get(i)).unwrap().as_str();
            let index = name.parse::<usize>().ok().or_else(|| {
                self.names
                    .iter()
                    .rposition(|n| n.as_deref() == Some(name))
                    .map(|i| i + 1)
            });
            if let Some(i) = index.filter(|&i| i <= self.names.len()) {
                parts.push(Part::Group(i));
            }
        }
        parts.push(Part::Text(&replacement[end..]));
        Ok(parts)
    }

    fn expand(
        &self,
        text: &Rope,
        hit: usize,
        parts: &[Part<'_>],
        remaining: &mut usize,
    ) -> Result<String, SearchError> {
        let mut expanded = String::new();
        for part in parts {
            let range = match *part {
                Part::Text(value) => {
                    *remaining = remaining
                        .checked_sub(value.len())
                        .ok_or(SearchError::Limit)?;
                    expanded.push_str(value);
                    continue;
                }
                Part::Group(0) => &self.ranges[hit],
                Part::Group(group) => {
                    let Some(range) = &self.captures[hit * self.names.len() + group - 1] else {
                        continue;
                    };
                    range
                }
            };
            *remaining = remaining
                .checked_sub(range.len())
                .ok_or(SearchError::Limit)?;
            for chunk in text.slice(range.clone()).chunks() {
                expanded.push_str(chunk);
            }
        }
        Ok(expanded)
    }

    fn nearest(&self, selection: &Range<usize>, direction: Direction) -> usize {
        match direction {
            Direction::Next => {
                self.ranges
                    .partition_point(|r| r.start < selection.start && r.end <= selection.start)
                    % self.ranges.len()
            }
            Direction::Previous => self
                .ranges
                .partition_point(|r| r.start < selection.end)
                .checked_sub(1)
                .unwrap_or(self.ranges.len() - 1),
        }
    }
}

pub(crate) struct Replacer<'a> {
    replacement: &'a str,
    template: Option<Vec<Part<'a>>>,
    remaining: usize,
}

impl<'a> Replacer<'a> {
    pub(crate) fn new(
        query: &Query,
        hits: &Matches,
        replacement: &'a str,
    ) -> Result<Self, SearchError> {
        let template = (query.regex && replacement.contains('$'))
            .then(|| hits.template(replacement))
            .transpose()?;
        Ok(Self {
            replacement,
            template,
            remaining: query.byte_limit,
        })
    }

    pub(crate) fn edits(
        &mut self,
        hits: &Matches,
        text: &Rope,
        indices: Range<usize>,
    ) -> Result<Edits<'a>, SearchError> {
        if self.template.is_none() {
            let size = self
                .replacement
                .len()
                .checked_mul(indices.len())
                .ok_or(SearchError::Limit)?;
            self.remaining = self.remaining.checked_sub(size).ok_or(SearchError::Limit)?;
        }
        indices
            .map(|i| {
                let value = match &self.template {
                    Some(parts) => Cow::Owned(hits.expand(text, i, parts, &mut self.remaining)?),
                    None => Cow::Borrowed(self.replacement),
                };
                Ok((hits.ranges[i].clone(), value))
            })
            .collect()
    }
}

pub struct Search {
    request: Option<Arc<Request>>,
    retained_scopes: Vec<Range<usize>>,
    scope_undo: Vec<Vec<Range<usize>>>,
    scope_redo: Vec<Vec<Range<usize>>>,
    result: Result<Matches, SearchError>,
    active: Option<usize>,
    history: VecDeque<Arc<Query>>,
    marks: Option<TextDecorationCollection>,
}

impl Default for Search {
    fn default() -> Self {
        Self {
            request: None,
            retained_scopes: Vec::new(),
            scope_undo: Vec::new(),
            scope_redo: Vec::new(),
            result: Ok(Matches::default()),
            active: None,
            history: VecDeque::new(),
            marks: None,
        }
    }
}

impl Search {
    pub fn history(&self) -> impl Iterator<Item = &Query> {
        self.history.iter().map(AsRef::as_ref)
    }

    pub fn scopes(&self) -> &[Range<usize>] {
        match &self.request {
            Some(request) if request.query.in_selection => &request.scopes,
            _ => &self.retained_scopes,
        }
    }

    pub fn matches(&self) -> Result<&[Range<usize>], SearchError> {
        self.result
            .as_ref()
            .map(|hits| hits.ranges.as_slice())
            .map_err(Clone::clone)
    }

    fn begin(&mut self, query: Query, scopes: Vec<Range<usize>>) -> Job {
        if !query.in_selection || scopes != self.scopes() {
            self.clear_scope_history();
        }
        let request = Arc::new(Request {
            query: Arc::new(query),
            scopes,
        });
        self.retained_scopes.clear();
        self.request = Some(request.clone());
        self.active = None;
        self.result = Err(SearchError::Pending);
        Job(request)
    }

    fn invalidate(&mut self) {
        self.request = None;
        self.retained_scopes.clear();
        self.result = Err(SearchError::Stale);
        self.active = None;
    }

    fn clear_scope_history(&mut self) {
        self.scope_undo.clear();
        self.scope_redo.clear();
    }

    pub(super) fn discard_redo(&mut self) {
        self.scope_redo.clear();
    }

    pub(super) fn rebase(&mut self, revision: &Revision, forward: bool) {
        if let Some(request) = self.request.take() {
            self.invalidate();
            if request.query.in_selection {
                self.retained_scopes = Arc::unwrap_or_clone(request).scopes;
            }
        }
        if self.retained_scopes.is_empty() {
            return;
        }
        // 削除で異なる境界が同じ位置に潰れるため、逆変換だけでは復元できない。
        // Khi xoá, nhiều biên trùng nhau nên ánh xạ ngược không khôi phục được vùng gốc.
        let (restore, save) = if forward {
            (&mut self.scope_redo, &mut self.scope_undo)
        } else {
            (&mut self.scope_undo, &mut self.scope_redo)
        };
        if let Some(previous) = restore.pop()
            && !previous.is_empty()
        {
            save.push(std::mem::replace(&mut self.retained_scopes, previous));
            return;
        }
        // 境界に触れない単一編集は逆方向の移動だけで戻せる。
        // Một lần sửa không chạm biên chỉ cần dịch ngược, không phải sao chép mọi vùng.
        let reversible = revision.edits.len() == 1 && {
            let change = revision.edits[0].directed(forward);
            self.retained_scopes.iter().all(|scope| {
                scope.end < change.old.start
                    || scope.start > change.old.end
                    || (scope.start < change.old.start && scope.end > change.old.end)
            })
        };
        save.push(if reversible {
            Vec::new()
        } else {
            self.retained_scopes.clone()
        });
        // 選択範囲の両端で挿入した文字も検索対象に含める。
        // Giữ cả phần chèn tại hai đầu vùng chọn trong phạm vi tìm kiếm.
        for change in revision.changes(forward) {
            for scope in &mut self.retained_scopes {
                if scope.start > change.old.start {
                    scope.start = change.map(scope.start);
                }
                scope.end = if scope.end > change.old.start && scope.end < change.old.end {
                    change.new.end
                } else {
                    change.map(scope.end)
                };
            }
        }
        if !reversible {
            Self::merge_scopes(&mut self.retained_scopes);
        }
    }

    fn merge_scopes(scopes: &mut Vec<Range<usize>>) {
        scopes.dedup_by(|next, previous| {
            if next.start < previous.end {
                previous.end = previous.end.max(next.end);
                true
            } else {
                false
            }
        });
    }

    fn finish(&mut self, Outcome(request, result): Outcome) -> Result<usize, SearchError> {
        // 同じ検索語に戻っても、以前の文書や選択範囲で得た位置は採用しない。
        // Dù nhập lại cùng truy vấn, không dùng vị trí từ bản văn hoặc vùng chọn cũ.
        if self
            .request
            .as_ref()
            .is_none_or(|r| !Arc::ptr_eq(r, &request))
        {
            return Err(SearchError::Stale);
        }
        self.result = result;
        let count = self.matches()?.len();
        if !request.query.text.is_empty() {
            if let Some(previous) = self.history.front()
                && request.query.text.contains(previous.text.as_str())
            {
                self.history.pop_front();
            }
            self.history.retain(|query| query != &request.query);
            self.history.push_front(request.query.clone());
            self.history.truncate(50);
        }
        Ok(count)
    }

    fn navigate(
        &mut self,
        selection: Range<usize>,
        direction: Direction,
    ) -> Result<Option<Range<usize>>, SearchError> {
        let hits = self.result.as_ref().map_err(Clone::clone)?;
        let n = hits.ranges.len();
        if n == 0 {
            return Ok(None);
        }
        let index = match self.active.filter(|&i| hits.ranges[i] == selection) {
            Some(i) if direction == Direction::Next => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None => {
                let i = hits.nearest(&selection, direction);
                if selection.is_empty() || hits.ranges[i] != selection {
                    i
                } else if direction == Direction::Next {
                    (i + 1) % n
                } else {
                    (i + n - 1) % n
                }
            }
        };
        self.active = Some(index);
        Ok(Some(hits.ranges[index].clone()))
    }

    fn edits<'a>(
        &self,
        text: &Rope,
        selection: Range<usize>,
        mode: Replace,
        replacement: &'a str,
    ) -> Result<Edits<'a>, SearchError> {
        let hits = self.result.as_ref().map_err(Clone::clone)?;
        if hits.ranges.is_empty() {
            return Ok(Vec::new());
        }
        let indices = match mode {
            Replace::All => 0..hits.ranges.len(),
            Replace::Next => {
                let i = hits.nearest(&selection, Direction::Next);
                i..i + 1
            }
        };
        let query = &self.request.as_ref().unwrap().query;
        Replacer::new(query, hits, replacement)?.edits(hits, text, indices)
    }

    pub(super) fn highlight(
        &mut self,
        pane: &Entity<EditorState>,
        color: Option<Hsla>,
        cx: &mut App,
    ) {
        let ranges = self.matches().unwrap_or_default();
        if ranges.is_empty() {
            if let Some(marks) = &self.marks {
                marks.clear(cx);
            }
            return;
        }
        let Some(color) = color else { return };
        let style = HighlightStyle {
            background_color: Some(color),
            ..Default::default()
        };
        let decorations = ranges
            .iter()
            .cloned()
            .map(|r| TextDecoration::new(r, style))
            .collect();
        if let Some(marks) = &self.marks {
            marks.set(decorations, cx);
        } else {
            self.marks = Some(pane.update(cx, |state, cx| {
                state.create_decorations_collection(decorations, cx)
            }));
        }
    }
}

fn next_anchor(text: &Rope, hit: &Range<usize>, inserted: usize) -> usize {
    if !hit.is_empty() {
        return hit.start + inserted;
    }
    // 幅ゼロの一致では、挿入した文字の直後に同じ一致が再び現れる。
    // Với kết quả có độ dài bằng không, ngay sau phần vừa chèn vẫn là vị trí cũ.
    if hit.start == text.len() {
        0
    } else {
        text.ceil_char_boundary(hit.start + 1) + inserted
    }
}

impl SplitEditor {
    pub fn search(&self, pane: usize) -> &Search {
        &self.slots[pane].as_ref().expect("closed view").search
    }

    pub fn cancel_find(&mut self, pane: usize, cx: &mut Context<Self>) {
        let Some(view) = self.slots.get_mut(pane).and_then(Option::as_mut) else {
            return;
        };
        view.search.invalidate();
        view.search.clear_scope_history();
        view.search.highlight(&view.pane, self.match_color, cx);
        cx.notify();
    }

    pub fn find(
        &mut self,
        pane: usize,
        query: Query,
        cx: &mut Context<Self>,
    ) -> Task<Result<usize, SearchError>> {
        let scopes = if query.in_selection {
            let Some(view) = self.slots.get_mut(pane).and_then(Option::as_mut) else {
                return Task::ready(Err(SearchError::Stale));
            };
            view.search.clear_scope_history();
            view.pane
                .read(cx)
                .selections()
                .into_iter()
                .map(|(range, _)| range)
                .filter(|r| !r.is_empty())
                .collect()
        } else {
            Vec::new()
        };
        self.find_scoped(pane, query, scopes, cx)
    }

    pub fn find_scoped(
        &mut self,
        pane: usize,
        query: Query,
        scopes: Vec<Range<usize>>,
        cx: &mut Context<Self>,
    ) -> Task<Result<usize, SearchError>> {
        self.scan(pane, query, scopes, None, cx)
    }

    fn scan(
        &mut self,
        pane: usize,
        query: Query,
        mut scopes: Vec<Range<usize>>,
        advance: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Task<Result<usize, SearchError>> {
        let text = self.snapshot();
        let Some(view) = self.slots.get_mut(pane).and_then(Option::as_mut) else {
            return Task::ready(Err(SearchError::Stale));
        };
        if query.in_selection {
            scopes.sort_unstable_by_key(|r| r.start);
            Search::merge_scopes(&mut scopes);
        } else {
            scopes.clear();
            scopes.push(0..text.len());
        }
        let job = view.search.begin(query, scopes);
        view.search.highlight(&view.pane, self.match_color, cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { job.run(&text) })
                .await;
            this.update(cx, |editor, cx| {
                let Some(view) = editor.slots.get_mut(pane).and_then(Option::as_mut) else {
                    return Err(SearchError::Stale);
                };
                let result = view.search.finish(outcome);
                if matches!(result, Err(SearchError::Stale)) {
                    return result;
                }
                view.search.highlight(&view.pane, editor.match_color, cx);
                if let Some(at) = advance
                    && result.is_ok()
                    && view.pane.read(cx).selected_range() == (at..at)
                {
                    editor.find_match(pane, Direction::Next, cx)?;
                    let state = &editor.slots[pane].as_ref().unwrap().pane;
                    if let Some(change) = &mut editor.history[editor.current].selection
                        && change.view == state.entity_id()
                    {
                        change.after = state.read(cx).selections();
                    }
                }
                cx.notify();
                result
            })
            .unwrap_or(Err(SearchError::Stale))
        })
    }

    pub fn find_match(
        &mut self,
        pane: usize,
        direction: Direction,
        cx: &mut Context<Self>,
    ) -> Result<Option<Range<usize>>, SearchError> {
        let view = self
            .slots
            .get_mut(pane)
            .and_then(Option::as_mut)
            .ok_or(SearchError::Stale)?;
        let state = &view.pane;
        let range = view
            .search
            .navigate(state.read(cx).selected_range(), direction)?;
        if let Some(hit) = &range {
            state.update(cx, |state, cx| {
                state.set_selected_range(hit.clone(), cx);
                if !state.fold_candidates().is_empty() {
                    let end = state.cursor_position();
                    state.unfold_at(end, cx);
                    if state.text().offset_to_point(hit.start).row != end.line as usize {
                        state.unfold_at(state.text().offset_to_position(hit.start), cx);
                    }
                }
            });
        }
        Ok(range)
    }

    pub fn replace_matches(
        &mut self,
        pane: usize,
        mode: Replace,
        replacement: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<usize, SearchError> {
        let text = &self.history[self.current].text;
        if self.views().any(|(_, state)| state.read(cx).text() != text) {
            return Err(SearchError::Stale);
        }
        let view = self
            .slots
            .get(pane)
            .and_then(Option::as_ref)
            .ok_or(SearchError::Stale)?;
        let state = view.pane.read(cx);
        let search = &view.search;
        let edits = search.edits(text, state.selected_range(), mode, replacement)?;
        if edits.is_empty() {
            return Ok(0);
        }
        let count = edits.len();
        let before = state.selections();
        let next = if mode == Replace::Next {
            let request = search.request.as_ref().unwrap();
            let (hit, new) = &edits[0];
            Some((
                request.query.as_ref().clone(),
                next_anchor(text, hit, new.len()),
            ))
        } else {
            None
        };
        let revision = self.current;
        self.replace_ranges(edits, window, cx);
        if revision == self.current {
            if mode == Replace::Next {
                self.find_match(pane, Direction::Next, cx)?;
            }
            return Ok(count);
        }
        if let Some((query, at)) = next {
            let view = self.slots[pane].as_mut().unwrap();
            view.pane
                .update(cx, |state, cx| state.set_selected_range(at..at, cx));
            let scopes = view.search.retained_scopes.clone();
            self.scan(pane, query, scopes, Some(at), cx).detach();
        }
        let state = self.pane(pane);
        self.history[self.current].selection = Some(SelectionChange {
            view: state.entity_id(),
            before,
            after: state.read(cx).selections(),
        });
        Ok(count)
    }
}

#[cfg(test)]
mod tests;
