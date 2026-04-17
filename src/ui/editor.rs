//! Editor widget — Phase 3: buffer rendering with wrap + cursor.
//!
//! Responsibilities:
//!   - Paint the block, title, and the non-editable `## <date>` header row.
//!   - If a buffer exists for the selected date, soft-wrap its lines, auto-
//!     scroll to keep the cursor visible, and place the terminal cursor.
//!   - Otherwise, fall back to the journal entry (read-only) or an empty-
//!     state placeholder.
//!
//! Wrap is hard-break (char-boundary) for v1 simplicity — word-wrap is an
//! easy follow-up if the rendering looks ugly in practice. Tabs are treated
//! as 4 fixed columns for both layout and display, avoiding tabstop-alignment
//! bookkeeping.

use ratatui::buffer::Buffer as TuiBuffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget};
use ratatui::Frame;
use unicode_width::UnicodeWidthChar;

use crate::app::{App, Focus};
use crate::buffers::CursorPos;
use crate::journal::format_header;
use crate::ui::markdown::tokenize_line;

/// Display width of one tab, in columns. Simple fixed width; tabstop-
/// alignment is out of scope for v1.
const TAB_COLS: usize = 4;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Entry ")
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    block.clone().render(area, frame.buffer_mut());

    if inner.width == 0 || inner.height == 0 {
        return;
    }

    // Row 0: the styled, non-editable header. Row 1: blank separator.
    let header_text = format_header(app.selected);
    let header_rect = Rect::new(inner.x, inner.y, inner.width, 1);
    Paragraph::new(Line::from(Span::styled(
        header_text,
        Style::default()
            .fg(Color::LightMagenta)
            .add_modifier(Modifier::BOLD),
    )))
    .render(header_rect, frame.buffer_mut());

    if inner.height < 3 {
        // No room for a body row.
        return;
    }
    let body_rect = Rect::new(inner.x, inner.y + 2, inner.width, inner.height - 2);

    let has_buffer = app.buffers.get(app.selected).is_some();
    let has_entry = app.journal.has_entry(app.selected);

    if has_buffer {
        render_buffer(frame, body_rect, app);
    } else if has_entry {
        render_readonly_entry(frame.buffer_mut(), body_rect, app);
    } else {
        render_placeholder(frame.buffer_mut(), body_rect);
    }
}

fn render_readonly_entry(buf: &mut TuiBuffer, area: Rect, app: &App) {
    let entry = app.journal.get(app.selected).expect("has_entry was true");
    let mut lines: Vec<Line> = Vec::new();
    for body_line in entry.body.lines() {
        // No wrap here — Paragraph::wrap would re-flow, but for the pre-
        // Browse Calendar-only view a simple truncation is acceptable and
        // avoids disagreement with later buffer-rendered layout.
        lines.push(Line::from(tokenize_line(body_line)));
    }
    Paragraph::new(lines).render(area, buf);
}

fn render_placeholder(buf: &mut TuiBuffer, area: Rect) {
    let line = Line::from(Span::styled(
        "(no entry — press i to create)",
        Style::default()
            .fg(Color::DarkGray)
            .add_modifier(Modifier::ITALIC),
    ));
    Paragraph::new(line).render(area, buf);
}

fn render_buffer(frame: &mut Frame, area: Rect, app: &mut App) {
    let selected = app.selected;
    let focus = app.focus;
    let buffer = app.buffers.get_mut(selected).expect("checked by caller");

    let layout = layout_buffer(&buffer.lines, buffer.cursor, area.width);
    buffer.scroll = adjust_scroll(
        layout.cursor_row,
        buffer.scroll,
        area.height,
        layout.rows.len(),
    );
    let scroll = buffer.scroll as usize;

    // Empty buffer with a journaling prompt attached: render the prompt as
    // dim-italic ghost text. The terminal cursor still lands at (0, 0),
    // which sits on the first glyph of the prompt — typing clears it
    // because the buffer stops being empty.
    if let Some(text) = buffer.prompt.filter(|_| buffer.is_empty()) {
        let line = Line::from(Span::styled(
            text.to_string(),
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC),
        ));
        Paragraph::new(line).render(area, frame.buffer_mut());
    } else {
        // Build the visible rows as styled lines.
        let visible_height = area.height as usize;
        let mut out_lines: Vec<Line> = Vec::with_capacity(visible_height);
        for row in layout.rows.iter().skip(scroll).take(visible_height) {
            let logical_line = &buffer.lines[row.logical];
            let spans = if logical_line.is_empty() {
                Vec::new()
            } else {
                let full = tokenize_line(logical_line);
                let sliced = slice_spans(&full, row.start, row.end);
                sliced.into_iter().map(expand_tabs).collect()
            };
            out_lines.push(Line::from(spans));
        }
        Paragraph::new(out_lines).render(area, frame.buffer_mut());
    }

    if matches!(focus, Focus::Browse | Focus::Edit) && layout.cursor_row >= scroll {
        let row_on_screen = layout.cursor_row - scroll;
        if (row_on_screen as u16) < area.height {
            let x = area.x + layout.cursor_col;
            let y = area.y + row_on_screen as u16;
            frame.set_cursor_position((x, y));
        }
    }
}

// --- Layout ----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisualRow {
    pub logical: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone)]
pub struct BufferLayout {
    pub rows: Vec<VisualRow>,
    pub cursor_row: usize,
    pub cursor_col: u16,
}

/// Wrap each logical line to fit `width` columns, and locate the cursor in
/// the resulting visual-row stream. See `PLAN.md §5.6`.
pub fn layout_buffer(lines: &[String], cursor: CursorPos, width: u16) -> BufferLayout {
    let w = width.max(1) as usize;
    let mut rows: Vec<VisualRow> = Vec::new();
    let mut cursor_row = 0usize;
    let mut cursor_col = 0u16;

    for (line_idx, line) in lines.iter().enumerate() {
        let segs = wrap_line(line, w);
        if line_idx == cursor.line {
            let (seg_idx, col) = locate_cursor(line, &segs, cursor.col);
            cursor_row = rows.len() + seg_idx;
            cursor_col = col;
        }
        for (start, end) in segs {
            rows.push(VisualRow {
                logical: line_idx,
                start,
                end,
            });
        }
    }
    if rows.is_empty() {
        rows.push(VisualRow {
            logical: 0,
            start: 0,
            end: 0,
        });
    }
    BufferLayout {
        rows,
        cursor_row,
        cursor_col,
    }
}

/// Word-wrap: walk the line adding char widths; when the next char would
/// overflow, break at the start of the last whitespace run if one exists
/// in the current row, otherwise hard-break at the current position.
/// Whitespace at the break point is consumed (eaten), so neither the
/// broken row nor the continuation starts or ends with an orphan space.
/// Falls back to hard-break for single words wider than `w`.
fn wrap_line(line: &str, w: usize) -> Vec<(usize, usize)> {
    let mut rows = Vec::new();
    if line.is_empty() || w == 0 {
        rows.push((0, 0));
        return rows;
    }
    let mut row_start = 0usize;
    let mut byte = 0usize;
    let mut cols = 0usize;
    // Byte offset of the first whitespace char in the most recent
    // whitespace run within the current row. `None` iff no whitespace has
    // appeared since `row_start` — single long word, must hard-break.
    let mut last_ws: Option<usize> = None;
    let mut in_ws = false;
    while byte < line.len() {
        let ch = line[byte..].chars().next().expect("byte < len");
        let ch_len = ch.len_utf8();
        let ch_cols = if ch == '\t' { TAB_COLS } else { ch.width().unwrap_or(0) };
        if cols + ch_cols > w && row_start != byte {
            if let Some(ws_at) = last_ws {
                rows.push((row_start, ws_at));
                row_start = ws_at;
                // Eat the whitespace run so the next row starts on content.
                while row_start < line.len() {
                    let c = line[row_start..].chars().next().unwrap();
                    if c != ' ' && c != '\t' {
                        break;
                    }
                    row_start += c.len_utf8();
                }
            } else {
                rows.push((row_start, byte));
                row_start = byte;
            }
            byte = row_start;
            cols = 0;
            last_ws = None;
            in_ws = false;
            continue;
        }
        let is_ws = ch == ' ' || ch == '\t';
        if is_ws && !in_ws {
            last_ws = Some(byte);
        }
        in_ws = is_ws;
        cols += ch_cols;
        byte += ch_len;
    }
    if row_start < line.len() {
        rows.push((row_start, line.len()));
    } else if rows.is_empty() {
        rows.push((0, 0));
    }
    rows
}

/// Locate the cursor inside the wrapped rows of a single logical line.
/// At a wrap boundary (cursor exactly at the end of a non-last row) the
/// cursor goes to the start of the next visual row — matches the "just
/// typed past the fold" experience.
fn locate_cursor(line: &str, rows: &[(usize, usize)], col: usize) -> (usize, u16) {
    for (i, &(start, end)) in rows.iter().enumerate() {
        if col < end {
            return (i, measure_cols(&line[start..col]));
        }
        if col == end {
            if i == rows.len() - 1 {
                return (i, measure_cols(&line[start..col]));
            }
            // Mid-line wrap: the cursor belongs on the next row at col 0.
            continue;
        }
    }
    // Shouldn't reach — col should always be ≤ last row's end. Defensive.
    (rows.len().saturating_sub(1), 0)
}

fn measure_cols(s: &str) -> u16 {
    let mut cols: usize = 0;
    for ch in s.chars() {
        cols += if ch == '\t' { TAB_COLS } else { ch.width().unwrap_or(0) };
    }
    cols.min(u16::MAX as usize) as u16
}

/// Scroll to keep `cursor_row` within the visible window of `height` rows,
/// clamped so we never show blank space below the buffer's last row.
pub fn adjust_scroll(cursor_row: usize, scroll: u16, height: u16, total_rows: usize) -> u16 {
    let h = height.max(1) as usize;
    let s = scroll as usize;
    let adjusted = if cursor_row < s {
        cursor_row
    } else if cursor_row >= s + h {
        cursor_row + 1 - h
    } else {
        s
    };
    let max_scroll = total_rows.saturating_sub(h);
    adjusted.min(max_scroll) as u16
}

/// Slice a sequence of spans by byte range against their concatenated text.
/// Preserves each span's style on its surviving portion. Out-of-range spans
/// are dropped entirely.
fn slice_spans(spans: &[Span<'static>], start: usize, end: usize) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    for span in spans {
        let text = span.content.as_ref();
        let sp_end = pos + text.len();
        if sp_end <= start {
            pos = sp_end;
            continue;
        }
        if pos >= end {
            break;
        }
        let cut_start = start.saturating_sub(pos);
        let cut_end = (end - pos).min(text.len());
        // Wrap always breaks on char boundaries; slice on bytes is safe.
        let slice = &text[cut_start..cut_end];
        if !slice.is_empty() {
            out.push(Span::styled(slice.to_string(), span.style));
        }
        pos = sp_end;
    }
    out
}

/// Replace `\t` with `TAB_COLS` spaces inside a span. The layout treats tabs
/// as fixed-width so the rendered glyphs must match.
fn expand_tabs(span: Span<'static>) -> Span<'static> {
    if !span.content.contains('\t') {
        return span;
    }
    let replaced = span.content.replace('\t', &" ".repeat(TAB_COLS));
    Span::styled(replaced, span.style)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn wrap_short_line_is_one_row() {
        assert_eq!(wrap_line("hello", 10), vec![(0, 5)]);
    }

    #[test]
    fn wrap_word_boundary() {
        // "hello world" at width 8: "hello" fits (5), space makes 6, "wo"
        // makes 8 — then "r" overflows. Break at the space boundary.
        let rows = wrap_line("hello world", 8);
        // Row 0: "hello" (bytes 0..5), skip the space, Row 1: "world" (6..11).
        assert_eq!(rows, vec![(0, 5), (6, 11)]);
    }

    #[test]
    fn wrap_hard_break_when_no_whitespace() {
        // Single long word — no whitespace to break on, falls back to
        // hard break at the column limit.
        assert_eq!(wrap_line("abcdef", 3), vec![(0, 3), (3, 6)]);
    }

    #[test]
    fn wrap_empty_line_has_one_zero_row() {
        assert_eq!(wrap_line("", 10), vec![(0, 0)]);
    }

    #[test]
    fn wrap_exact_fit_does_not_wrap() {
        assert_eq!(wrap_line("hello", 5), vec![(0, 5)]);
    }

    #[test]
    fn layout_puts_cursor_at_wrap_boundary_on_next_row() {
        // "abcdef" (no spaces) wrapped at 3: rows [(0,3), (3,6)]. Cursor
        // at col=3 goes to the start of row 1, not the end of row 0.
        let layout = layout_buffer(
            &lines(&["abcdef"]),
            CursorPos { line: 0, col: 3 },
            3,
        );
        assert_eq!(layout.cursor_row, 1);
        assert_eq!(layout.cursor_col, 0);
    }

    #[test]
    fn layout_end_of_last_row_is_eol() {
        let layout = layout_buffer(
            &lines(&["abc"]),
            CursorPos { line: 0, col: 3 },
            10,
        );
        assert_eq!(layout.cursor_row, 0);
        assert_eq!(layout.cursor_col, 3);
    }

    #[test]
    fn layout_spans_multiple_logical_lines() {
        let layout = layout_buffer(
            &lines(&["one", "two", "three"]),
            CursorPos { line: 2, col: 0 },
            10,
        );
        assert_eq!(layout.rows.len(), 3);
        assert_eq!(layout.rows[2].logical, 2);
        assert_eq!(layout.cursor_row, 2);
        assert_eq!(layout.cursor_col, 0);
    }

    #[test]
    fn layout_empty_buffer_has_a_cursor_position() {
        let layout = layout_buffer(&lines(&[""]), CursorPos::default(), 10);
        assert_eq!(layout.rows.len(), 1);
        assert_eq!(layout.cursor_row, 0);
        assert_eq!(layout.cursor_col, 0);
    }

    #[test]
    fn layout_counts_cjk_as_double_width() {
        // Each CJK char is 2 cols. Width 4 fits two chars per row.
        let layout = layout_buffer(
            &lines(&["日本語"]),
            CursorPos { line: 0, col: 6 }, // after second char (2 × 3 bytes)
            4,
        );
        // Row 0: "日本" (4 cols), row 1: "語" (2 cols). Cursor at col=6
        // (byte) is exactly at end of row 0, which is a wrap boundary → row 1.
        assert_eq!(layout.cursor_row, 1);
        assert_eq!(layout.cursor_col, 0);
    }

    #[test]
    fn scroll_keeps_cursor_on_screen_when_below() {
        // 10 rows, height 3, cursor on row 5: scroll to 3.
        let s = adjust_scroll(5, 0, 3, 10);
        assert_eq!(s, 3);
    }

    #[test]
    fn scroll_keeps_cursor_on_screen_when_above() {
        // Previously scrolled to 5; cursor now at row 1: scroll back to 1.
        let s = adjust_scroll(1, 5, 3, 10);
        assert_eq!(s, 1);
    }

    #[test]
    fn scroll_clamps_to_total_minus_height() {
        // Cursor on the last row; don't scroll past the buffer.
        let s = adjust_scroll(9, 0, 3, 10);
        assert_eq!(s, 7);
    }

    #[test]
    fn scroll_stays_when_cursor_visible() {
        let s = adjust_scroll(4, 3, 3, 10);
        assert_eq!(s, 3);
    }

    #[test]
    fn slice_spans_cuts_at_byte_boundaries() {
        let spans = vec![
            Span::raw("hello"),
            Span::raw(" "),
            Span::raw("world"),
        ];
        let sliced = slice_spans(&spans, 3, 8);
        // "lo wo" — last 2 of hello, the space, first 2 of world.
        let txt: String = sliced.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(txt, "lo wo");
    }

    #[test]
    fn expand_tabs_replaces_with_spaces() {
        let s = expand_tabs(Span::raw("a\tb"));
        assert_eq!(s.content.as_ref(), "a    b");
    }
}
