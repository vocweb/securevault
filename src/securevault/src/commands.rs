use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Command {
    SelectLine,
    Next,
    Previous,
    Delete,
    MoveUp,
    MoveDown,
    DuplicateUp,
    DuplicateDown,
    Comment,
}

fn occurrence(text: &str, selections: &mut Selections, previous: bool, whole: bool) {
    static WORD: std::sync::LazyLock<fancy_regex::Regex> =
        std::sync::LazyLock::new(|| fancy_regex::Regex::new(r"\w+").unwrap());
    let Some((active, _)) = selections.first_mut() else {
        return;
    };
    if active.start == active.end {
        if let Some(word) = WORD
            .find_iter(text)
            .flatten()
            .find(|m| m.end() >= active.start)
            && word.start() <= active.start
        {
            *active = word.range();
        }
        return;
    }
    let needle = &text[active.clone()];
    let start = active.start;
    let end = active.end;
    let free = |offset: &usize| {
        if whole {
            static BOUNDARY: std::sync::LazyLock<fancy_regex::Regex> =
                std::sync::LazyLock::new(|| fancy_regex::Regex::new(r"\b").unwrap());
            if ![*offset, *offset + needle.len()].into_iter().all(
                |at| matches!(BOUNDARY.find_from_pos(text, at), Ok(Some(m)) if m.start() == at),
            ) {
                return false;
            }
        }
        selections
            .iter()
            .all(|(r, _)| *offset >= r.end || *offset + needle.len() <= r.start)
    };
    let found = if previous {
        text[..start]
            .rmatch_indices(needle)
            .map(|(i, _)| i)
            .chain(text[end..].rmatch_indices(needle).map(|(i, _)| end + i))
            .find(free)
    } else {
        text[end..]
            .match_indices(needle)
            .map(|(i, _)| end + i)
            .chain(text[..start].match_indices(needle).map(|(i, _)| i))
            .find(free)
    };
    if let Some(i) = found {
        selections.insert(0, (i..i + needle.len(), false));
    }
}

fn lines(text: &str, range: &Range<usize>) -> Range<usize> {
    let start = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
    let end = if !range.is_empty() && text[..range.end].ends_with('\n') {
        range.end
    } else {
        text[range.end..]
            .find('\n')
            .map_or(text.len(), |i| range.end + i + 1)
    };
    start..end
}

fn transform(
    text: &str,
    mut range: Range<usize>,
    cmd: Command,
    language: &str,
) -> Option<(Range<usize>, String)> {
    let block = &text[range.clone()];
    let eol = if block.ends_with("\r\n")
        || (!block.ends_with('\n') && text[..range.start].ends_with("\r\n"))
    {
        "\r\n"
    } else {
        "\n"
    };
    let body = block.strip_suffix(eol).unwrap_or(block);
    let result = match cmd {
        Command::Delete => {
            if !block.ends_with('\n') && range.start > 0 {
                range.start -= if text[..range.start].ends_with("\r\n") {
                    2
                } else {
                    1
                };
            }
            String::new()
        }
        Command::DuplicateDown | Command::DuplicateUp => format!("{body}{eol}{block}"),
        Command::MoveUp if range.start > 0 => {
            let prev = lines(text, &(range.start - 1..range.start - 1));
            let above = &text[prev.clone()];
            range.start = prev.start;
            if block.ends_with('\n') {
                format!("{block}{above}")
            } else {
                format!("{block}{eol}{}", above.trim_end_matches(['\r', '\n']))
            }
        }
        Command::MoveDown if block.ends_with('\n') => {
            let next = lines(text, &(range.end..range.end));
            let below = &text[next.clone()];
            range.end = next.end;
            if below.ends_with('\n') {
                format!("{below}{block}")
            } else {
                format!("{below}{eol}{body}")
            }
        }
        Command::Comment => {
            let (prefix, suffix) = match language {
                "ft_sql" => ("-- ", ""),
                "ft_php" => ("// ", ""),
                "ft_md" => ("<!-- ", " -->"),
                _ => return None,
            };
            let remove = body.split('\n').all(|line| {
                let line = line.trim_start().trim_end_matches('\r');
                line.strip_prefix(prefix)
                    .is_some_and(|s| s.ends_with(suffix))
            });
            let mut out = String::new();
            for line in block.split_inclusive('\n') {
                let content = line.trim_end_matches(['\r', '\n']);
                let trimmed = content.trim_start();
                out.push_str(&content[..content.len() - trimmed.len()]);
                if remove {
                    out.push_str(&trimmed[prefix.len()..trimmed.len() - suffix.len()]);
                } else {
                    out.push_str(prefix);
                    out.push_str(trimmed);
                    out.push_str(suffix);
                }
                out.push_str(&line[content.len()..]);
            }
            if block.is_empty() {
                out = format!("{prefix}{suffix}");
            }
            out
        }
        _ => return None,
    };
    Some((range, result))
}

fn comment_position(old: &str, new: &str, pos: usize, language: &str) -> usize {
    let mut base = 0;
    let mut next = 0;
    for (a, b) in old.split_inclusive('\n').zip(new.split_inclusive('\n')) {
        if pos < base + a.len() || !a.ends_with('\n') {
            let indent = a.len() - a.trim_start().len();
            let col = pos - base;
            if col < indent {
                return next + col;
            }
            let size = if language == "ft_md" { 5 } else { 3 };
            let shifted = if b.len() > a.len() {
                col + size
            } else {
                col.saturating_sub(size).max(indent)
            };
            return next + shifted.min(b.trim_end_matches(['\r', '\n']).len());
        }
        base += a.len();
        next += b.len();
    }
    next
}

impl SplitEditor {
    pub fn command(
        &mut self,
        pane: usize,
        cmd: Command,
        language: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(slot) = self.slots.get_mut(pane).and_then(Option::as_mut) else {
            return;
        };
        let view = slot.pane.clone();
        let before = view.read(cx).selections();
        let text = self.history[self.current].text.to_string();
        if matches!(cmd, Command::Next | Command::Previous) {
            let whole = before.first().is_some_and(|(r, _)| r.is_empty())
                || (slot.whole_occurrences && before == slot.selections);
            let mut ranges = before;
            occurrence(&text, &mut ranges, cmd == Command::Previous, whole);
            view.update(cx, |s, cx| {
                s.set_selections(ranges, cx);
                slot.selections = s.selections();
                slot.whole_occurrences = whole;
            });
            return;
        }
        slot.whole_occurrences = false;
        let mut groups: Vec<Range<usize>> = Vec::new();
        let mut ordered = before.clone();
        ordered.sort_unstable_by_key(|(r, _)| r.start);
        for (r, _) in &ordered {
            let block = lines(&text, r);
            if let Some(last) = groups.last_mut()
                && block.start <= last.end
            {
                last.end = last.end.max(block.end);
            } else {
                groups.push(block);
            }
        }
        if cmd == Command::SelectLine {
            view.update(cx, |s, cx| {
                s.set_selections(groups.into_iter().map(|r| (r, false)).collect(), cx)
            });
            return;
        }
        let mut edits = Vec::new();
        let mut after = before.clone();
        let mut delta = 0isize;
        for block in groups {
            let Some((range, replacement)) = transform(&text, block.clone(), cmd, language) else {
                continue;
            };
            let start = range.start.saturating_add_signed(delta);
            let offset = match cmd {
                Command::MoveDown if !text[block.end..range.end].ends_with('\n') => {
                    let eol = if text[block.clone()].ends_with("\r\n") {
                        2
                    } else {
                        1
                    };
                    range.end - block.end + eol
                }
                Command::MoveDown | Command::DuplicateDown => replacement.len() - block.len(),
                _ => 0,
            };
            let map = |pos: usize| {
                let local = pos - block.start;
                let mapped = if cmd == Command::Comment {
                    comment_position(&text[block.clone()], &replacement, local, language)
                } else {
                    offset + local
                };
                start + mapped.min(replacement.len())
            };
            for ((r, _), (target, _)) in before.iter().zip(&mut after) {
                if block.contains(&r.start) || (r.start == block.end && r.start == text.len()) {
                    *target = map(r.start)..map(r.end);
                }
            }
            delta += replacement.len() as isize - range.len() as isize;
            edits.push((range, replacement));
        }
        let revision = self.current;
        self.replace_ranges(edits, window, cx);
        if revision != self.current {
            view.update(cx, |s, cx| s.set_selections(after.clone(), cx));
            self.history[self.current].selection = Some(SelectionChange {
                view: view.entity_id(),
                before,
                after,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, comment_position, occurrence, transform};
    #[test]
    fn combining_mark_and_mixed_line_endings_stay_with_their_text() {
        let mut ranges = vec![(0..0, false)];
        occurrence("a\u{301} b", &mut ranges, false, true);
        assert_eq!(ranges[0].0, 0..3);
        assert_eq!(
            transform("A\nB\r\n", 0..2, Command::DuplicateDown, "")
                .unwrap()
                .1,
            "A\nA\n"
        );
        assert_eq!(comment_position("日\n", "-- 日\n", 3, "ft_sql"), 6);
    }

    #[test]
    fn cursor_words_skip_substrings_but_explicit_selections_keep_them() {
        for (whole, expected) in [(true, 11..14), (false, 4..7)] {
            let mut ranges = vec![(0..3, false)];
            occurrence("foo foobar foo", &mut ranges, false, whole);
            assert_eq!(ranges[0].0, expected);
        }
    }

    #[test]
    fn unicode_occurrences_wrap_without_reselecting() {
        let mut selections = vec![(4..7, false)];
        occurrence("日 日 日", &mut selections, true, true);
        assert_eq!(selections[0].0, 0..3);
        occurrence("日 日 日", &mut selections, false, true);
        assert_eq!(selections[0].0, 8..11);
    }
    #[test]
    fn move_unterminated_line_and_comment_crlf() {
        assert_eq!(
            transform("a\r\n日", 3..6, Command::MoveUp, "").unwrap(),
            (0..6, "日\r\na".into())
        );
        let text = "  a\r\n日\r\n";
        let (_, commented) = transform(text, 0..text.len(), Command::Comment, "ft_sql").unwrap();
        assert_eq!(commented, "  -- a\r\n-- 日\r\n");
        assert_eq!(
            transform(&commented, 0..commented.len(), Command::Comment, "ft_sql")
                .unwrap()
                .1,
            text
        );
    }
}
