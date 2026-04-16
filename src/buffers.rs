//! Editable per-date buffers.
//!
//! A `Buffer` is the in-memory representation of one entry's body as a
//! `Vec<String>` of logical lines with a cursor and a scroll offset. One
//! buffer per date visited; they live in a `BufferMap` keyed by `NaiveDate`
//! and survive date-switches.
//!
//! Phase 3 scope (per `PLAN.md §9`): cursor + edit operations only. Dirty
//! tracking, the journal write-back, and the save lifecycle land in Phase 4
//! and Phase 6 respectively — we leave seams here for them (`original`
//! snapshot, a `.dirty()` helper that is always `false` for now).
//!
//! All byte offsets in `CursorPos` sit on UTF-8 char boundaries. Every
//! operation in this module preserves that invariant.

use std::collections::HashMap;

use chrono::NaiveDate;

use crate::journal::Journal;
use crate::prompts::PromptQueue;

/// Cursor position within a buffer. `col` is a **byte offset** into the
/// logical line, not a visual column — the visual column (after tab expansion
/// and wrap) is computed at render time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CursorPos {
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub struct Buffer {
    /// Logical lines. Never empty: an entry with no text is `vec![""]` so the
    /// cursor always has somewhere to sit.
    pub lines: Vec<String>,
    pub cursor: CursorPos,
    /// Index of the first visible visual row. The editor widget keeps this in
    /// sync with cursor movement (`PLAN.md §5.6`).
    pub scroll: u16,
    /// Snapshot of `lines` as of the last load/save. Dirty tracking in
    /// Phase 4 compares the current `lines` against this.
    pub original: Vec<String>,
    /// Journaling prompt shown as placeholder text when this buffer is still
    /// empty (`SPEC.md §11`). `None` for buffers loaded from a saved entry.
    pub prompt: Option<&'static str>,
}

impl Buffer {
    /// Build a buffer from the journal's view of `date`. If the journal has
    /// no entry there, the buffer is a single empty line — the Phase 10
    /// prompt placeholder will sit on top of that at render time.
    pub fn from_journal(date: NaiveDate, journal: &Journal) -> Self {
        let body = journal.get(date).map(|e| e.body.as_str()).unwrap_or("");
        let lines: Vec<String> = if body.is_empty() {
            vec![String::new()]
        } else {
            // `str::lines` drops the trailing `\n` if any, which matches the
            // canonical in-memory shape: logical lines are newline-free.
            body.lines().map(String::from).collect()
        };
        let original = lines.clone();
        Self {
            lines,
            cursor: CursorPos::default(),
            scroll: 0,
            original,
            prompt: None,
        }
    }

    /// Concatenate the logical lines back into a single body string with `\n`
    /// separators (no trailing newline). Used by the save path in Phase 6.
    pub fn to_body(&self) -> String {
        self.lines.join("\n")
    }

    /// Move the cursor to the end of the last line. Called when entering
    /// Edit from Calendar — "ready to append."
    pub fn move_to_end(&mut self) {
        let last = self.lines.len().saturating_sub(1);
        self.cursor = CursorPos {
            line: last,
            col: self.lines[last].len(),
        };
    }

    /// Move the cursor to `(0, 0)`. Called when entering Browse from Calendar.
    pub fn move_to_start(&mut self) {
        self.cursor = CursorPos::default();
    }

    // --- Navigation ---------------------------------------------------------

    pub fn move_left(&mut self) {
        let line = &self.lines[self.cursor.line];
        if self.cursor.col > 0 {
            self.cursor.col = prev_boundary(line, self.cursor.col);
        } else if self.cursor.line > 0 {
            self.cursor.line -= 1;
            self.cursor.col = self.lines[self.cursor.line].len();
        }
    }

    pub fn move_right(&mut self) {
        let line = &self.lines[self.cursor.line];
        if self.cursor.col < line.len() {
            self.cursor.col = next_boundary(line, self.cursor.col);
        } else if self.cursor.line + 1 < self.lines.len() {
            self.cursor.line += 1;
            self.cursor.col = 0;
        }
    }

    pub fn move_up(&mut self) {
        if self.cursor.line == 0 {
            self.cursor.col = 0;
            return;
        }
        self.cursor.line -= 1;
        self.clamp_col_to_line();
    }

    pub fn move_down(&mut self) {
        if self.cursor.line + 1 >= self.lines.len() {
            let last = self.lines.len() - 1;
            self.cursor.col = self.lines[last].len();
            return;
        }
        self.cursor.line += 1;
        self.clamp_col_to_line();
    }

    pub fn move_line_start(&mut self) {
        self.cursor.col = 0;
    }

    pub fn move_line_end(&mut self) {
        self.cursor.col = self.lines[self.cursor.line].len();
    }

    pub fn move_buffer_start(&mut self) {
        self.cursor = CursorPos::default();
    }

    pub fn move_buffer_end(&mut self) {
        self.move_to_end();
    }

    // --- Editing ------------------------------------------------------------

    pub fn insert_char(&mut self, ch: char) {
        let line = &mut self.lines[self.cursor.line];
        line.insert(self.cursor.col, ch);
        self.cursor.col += ch.len_utf8();
    }

    pub fn insert_str(&mut self, s: &str) {
        let line = &mut self.lines[self.cursor.line];
        line.insert_str(self.cursor.col, s);
        self.cursor.col += s.len();
    }

    /// Split the current line at the cursor; move to the start of the new
    /// line. Standard newline insert semantics.
    pub fn insert_newline(&mut self) {
        let tail = self.lines[self.cursor.line].split_off(self.cursor.col);
        self.lines.insert(self.cursor.line + 1, tail);
        self.cursor.line += 1;
        self.cursor.col = 0;
    }

    /// Remove the character before the cursor, or join with the previous
    /// line if at column 0.
    pub fn backspace(&mut self) {
        if self.cursor.col > 0 {
            let start = prev_boundary(&self.lines[self.cursor.line], self.cursor.col);
            self.lines[self.cursor.line].drain(start..self.cursor.col);
            self.cursor.col = start;
        } else if self.cursor.line > 0 {
            let removed = self.lines.remove(self.cursor.line);
            self.cursor.line -= 1;
            self.cursor.col = self.lines[self.cursor.line].len();
            self.lines[self.cursor.line].push_str(&removed);
        }
    }

    /// Remove the character at the cursor, or join with the next line if at
    /// end-of-line.
    pub fn delete_forward(&mut self) {
        let line_len = self.lines[self.cursor.line].len();
        if self.cursor.col < line_len {
            let end = next_boundary(&self.lines[self.cursor.line], self.cursor.col);
            self.lines[self.cursor.line].drain(self.cursor.col..end);
        } else if self.cursor.line + 1 < self.lines.len() {
            let next = self.lines.remove(self.cursor.line + 1);
            self.lines[self.cursor.line].push_str(&next);
        }
    }

    /// Edits since last load/save.
    pub fn dirty(&self) -> bool {
        self.lines != self.original
    }

    /// Snapshot the current `lines` as the saved baseline. Called after a
    /// successful `:w` so `dirty()` returns false until the next edit.
    pub fn mark_saved(&mut self) {
        self.original = self.lines.clone();
    }

    /// True if the buffer would render a prompt placeholder — i.e., no text
    /// has been typed yet. Used by the editor widget; Phase 10 couples a
    /// specific prompt to this.
    pub fn is_empty(&self) -> bool {
        self.lines.len() == 1 && self.lines[0].is_empty()
    }

    // --- Helpers ------------------------------------------------------------

    /// After `line` changes, clamp `col` to a valid byte boundary within the
    /// new line. Used after vertical moves.
    fn clamp_col_to_line(&mut self) {
        let line = &self.lines[self.cursor.line];
        if self.cursor.col > line.len() {
            self.cursor.col = line.len();
            return;
        }
        while self.cursor.col > 0 && !line.is_char_boundary(self.cursor.col) {
            self.cursor.col -= 1;
        }
    }
}

fn prev_boundary(s: &str, from: usize) -> usize {
    let mut i = from.saturating_sub(1);
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_boundary(s: &str, from: usize) -> usize {
    let mut i = from + 1;
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i.min(s.len())
}

/// Map of `NaiveDate` → `Buffer`. Lazy-populated: a date's buffer is created
/// the first time it's visited, loaded from the `Journal` if the entry
/// exists. Owns the shared `PromptQueue` so every empty new buffer can
/// grab a fresh prompt.
#[derive(Debug, Default)]
pub struct BufferMap {
    map: HashMap<NaiveDate, Buffer>,
    prompts: PromptQueue,
}

impl BufferMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, date: NaiveDate) -> Option<&Buffer> {
        self.map.get(&date)
    }

    pub fn get_mut(&mut self, date: NaiveDate) -> Option<&mut Buffer> {
        self.map.get_mut(&date)
    }

    /// Get the buffer for `date`, loading from the journal on first access.
    pub fn ensure(&mut self, date: NaiveDate, journal: &Journal) -> &mut Buffer {
        self.map
            .entry(date)
            .or_insert_with(|| Buffer::from_journal(date, journal))
    }

    /// If the buffer for `date` is currently empty, assign a fresh prompt.
    /// Called when the user enters Edit on an empty date — each re-entry
    /// may show a different prompt (`SPEC.md §11` manual-check).
    pub fn refresh_prompt_if_empty(&mut self, date: NaiveDate) {
        if let Some(buf) = self.map.get_mut(&date) {
            if buf.is_empty() {
                buf.prompt = Some(self.prompts.next());
            }
        }
    }

    /// Iterate over dates whose buffers are currently dirty. Phase 4 uses
    /// this for the status-line unsaved count and the calendar highlight.
    pub fn dirty_dates(&self) -> impl Iterator<Item = NaiveDate> + '_ {
        self.map
            .iter()
            .filter(|(_, b)| b.dirty())
            .map(|(d, _)| *d)
    }

    pub fn dirty_count(&self) -> usize {
        self.dirty_dates().count()
    }

    /// After a successful save, snapshot every buffer's current lines as its
    /// new baseline. Buffers whose entries were removed (empty body) become
    /// dirty-free with a `[""]` baseline, which matches the calendar's
    /// "no entry" view.
    pub fn mark_all_saved(&mut self) {
        for buf in self.map.values_mut() {
            buf.mark_saved();
        }
    }

    /// Drop all buffers. Called by `:reload!` when the user accepts
    /// discarding unsaved changes.
    pub fn clear(&mut self) {
        self.map.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn buf(lines: &[&str]) -> Buffer {
        let lines: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
        let original = lines.clone();
        Buffer {
            lines,
            cursor: CursorPos::default(),
            scroll: 0,
            original,
            prompt: None,
        }
    }

    #[test]
    fn insert_char_advances_cursor_by_byte_len() {
        let mut b = buf(&[""]);
        b.insert_char('a');
        assert_eq!(b.lines, vec!["a"]);
        assert_eq!(b.cursor, CursorPos { line: 0, col: 1 });
        b.insert_char('é'); // 2-byte UTF-8
        assert_eq!(b.cursor.col, 3);
        assert_eq!(b.lines[0], "aé");
    }

    #[test]
    fn insert_newline_splits_line_and_moves_cursor() {
        let mut b = buf(&["hello world"]);
        b.cursor.col = 5; // between "hello" and " world"
        b.insert_newline();
        assert_eq!(b.lines, vec!["hello", " world"]);
        assert_eq!(b.cursor, CursorPos { line: 1, col: 0 });
    }

    #[test]
    fn backspace_removes_prev_char() {
        let mut b = buf(&["abc"]);
        b.cursor.col = 3;
        b.backspace();
        assert_eq!(b.lines, vec!["ab"]);
        assert_eq!(b.cursor.col, 2);
    }

    #[test]
    fn backspace_at_line_start_joins_prev_line() {
        let mut b = buf(&["first", "second"]);
        b.cursor = CursorPos { line: 1, col: 0 };
        b.backspace();
        assert_eq!(b.lines, vec!["firstsecond"]);
        assert_eq!(b.cursor, CursorPos { line: 0, col: 5 });
    }

    #[test]
    fn delete_forward_removes_next_char() {
        let mut b = buf(&["abc"]);
        b.delete_forward();
        assert_eq!(b.lines, vec!["bc"]);
        assert_eq!(b.cursor.col, 0);
    }

    #[test]
    fn delete_forward_at_line_end_joins_next() {
        let mut b = buf(&["first", "second"]);
        b.cursor = CursorPos { line: 0, col: 5 };
        b.delete_forward();
        assert_eq!(b.lines, vec!["firstsecond"]);
    }

    #[test]
    fn move_right_crosses_line_break() {
        let mut b = buf(&["ab", "cd"]);
        b.cursor = CursorPos { line: 0, col: 2 };
        b.move_right();
        assert_eq!(b.cursor, CursorPos { line: 1, col: 0 });
    }

    #[test]
    fn move_left_crosses_line_break() {
        let mut b = buf(&["ab", "cd"]);
        b.cursor = CursorPos { line: 1, col: 0 };
        b.move_left();
        assert_eq!(b.cursor, CursorPos { line: 0, col: 2 });
    }

    #[test]
    fn move_up_clamps_to_shorter_line_end() {
        let mut b = buf(&["ab", "efghij"]);
        b.cursor = CursorPos { line: 1, col: 5 };
        b.move_up();
        assert_eq!(b.cursor, CursorPos { line: 0, col: 2 });
    }

    #[test]
    fn move_right_respects_multibyte_chars() {
        let mut b = buf(&["éé"]);
        assert_eq!(b.cursor.col, 0);
        b.move_right();
        assert_eq!(b.cursor.col, 2); // past one é (2 bytes)
        b.move_right();
        assert_eq!(b.cursor.col, 4);
    }

    #[test]
    fn backspace_respects_multibyte_chars() {
        let mut b = buf(&["é"]);
        b.cursor.col = 2;
        b.backspace();
        assert_eq!(b.lines, vec![""]);
        assert_eq!(b.cursor.col, 0);
    }

    #[test]
    fn dirty_is_false_initially_and_true_after_edit() {
        let mut b = buf(&["hi"]);
        assert!(!b.dirty());
        b.insert_char('!');
        assert!(b.dirty());
    }

    #[test]
    fn to_body_joins_with_newlines() {
        let b = buf(&["one", "", "two"]);
        assert_eq!(b.to_body(), "one\n\ntwo");
    }

    #[test]
    fn move_to_end_places_cursor_at_last_line_end() {
        let mut b = buf(&["one", "two three"]);
        b.move_to_end();
        assert_eq!(b.cursor, CursorPos { line: 1, col: 9 });
    }

    #[test]
    fn is_empty_matches_single_empty_line() {
        assert!(buf(&[""]).is_empty());
        assert!(!buf(&["x"]).is_empty());
        assert!(!buf(&["", ""]).is_empty());
    }

    #[test]
    fn buffer_map_preserves_edits_across_date_switches() {
        // Regression guard for `SPEC.md §11`: "Navigating to other dates
        // does not discard unsaved changes."
        use crate::journal::Journal;
        use std::collections::BTreeMap;
        use std::path::PathBuf;

        let j = Journal {
            path: PathBuf::from("/tmp/nonexistent.md"),
            entries: BTreeMap::new(),
            mtime: None,
        };
        let mut map = BufferMap::new();
        let d1 = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        let d2 = NaiveDate::from_ymd_opt(2026, 3, 2).unwrap();

        map.ensure(d1, &j).insert_str("hello");
        map.ensure(d2, &j).insert_str("world");
        // Come back to d1 — the edit must still be there.
        assert_eq!(map.ensure(d1, &j).lines, vec!["hello"]);
        assert_eq!(map.ensure(d2, &j).lines, vec!["world"]);
    }

    #[test]
    fn dirty_count_tracks_multiple_edited_buffers() {
        use crate::journal::Journal;
        use std::collections::BTreeMap;
        use std::path::PathBuf;

        let j = Journal {
            path: PathBuf::from("/tmp/nonexistent.md"),
            entries: BTreeMap::new(),
            mtime: None,
        };
        let mut map = BufferMap::new();
        let d1 = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        let d2 = NaiveDate::from_ymd_opt(2026, 3, 2).unwrap();
        let d3 = NaiveDate::from_ymd_opt(2026, 3, 3).unwrap();

        map.ensure(d1, &j); // created but untouched → not dirty
        map.ensure(d2, &j).insert_char('x');
        map.ensure(d3, &j).insert_char('y');
        assert_eq!(map.dirty_count(), 2);
    }
}
