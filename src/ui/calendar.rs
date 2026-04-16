//! Calendar widget.
//!
//! Renders the selected date's month as a Sunday-first grid with visual nav
//! arrows in the header. Colors encode state (`SPEC.md §10`, `PLAN.md §5.5`):
//!
//!   - dim gray:  date has no entry and no dirty buffer
//!   - bold:      date has a saved entry
//!   - bold yellow: dirty buffer — user has edits not yet saved
//!   - underline: today (composes with other styles)
//!   - reverse:   selected (overrides)

use chrono::{Datelike, NaiveDate};
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget};

use crate::app::App;
use crate::journal::month_name;

pub fn render(area: Rect, buf: &mut Buffer, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Calendar ")
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    block.clone().render(area, buf);

    let mut lines: Vec<Line> = Vec::new();

    // Header row: nav arrows + month-year, centered. The arrows are purely
    // visual cues for the key bindings (PgUp/PgDn for months,
    // Shift+PgUp/PgDn for years); no mouse in v1 (`SPEC.md §6`).
    lines.push(Line::from(""));
    let header_text = format!(
        "«   ‹   {} {}   ›   »",
        month_name(app.selected.month()),
        app.selected.year()
    );
    lines.push(Line::from(header_text).alignment(Alignment::Center));
    lines.push(Line::from(""));

    // Weekday row (Sunday-first).
    lines.push(
        Line::from(Span::styled(
            "Su  Mo  Tu  We  Th  Fr  Sa",
            Style::default().add_modifier(Modifier::BOLD),
        ))
        .alignment(Alignment::Center),
    );
    lines.push(Line::from(""));

    // Date grid. One blank row between weeks for breathing room.
    let grid = month_grid(app.selected.year(), app.selected.month());
    for (row_idx, week) in grid.iter().enumerate() {
        if row_idx > 0 {
            lines.push(Line::from(""));
        }
        let mut spans: Vec<Span> = Vec::new();
        for (col, cell) in week.iter().enumerate() {
            if col > 0 {
                spans.push(Span::raw("  ")); // 2-space gap between cells
            }
            match cell {
                None => spans.push(Span::raw("  ")),
                Some(date) => spans.push(cell_span(*date, app)),
            }
        }
        lines.push(Line::from(spans).alignment(Alignment::Center));
    }

    Paragraph::new(lines).render(inner, buf);
}

/// Build a styled span for one date cell based on its state relative to the
/// app (saved entry? dirty buffer? today? selected?).
fn cell_span(date: NaiveDate, app: &App) -> Span<'static> {
    let text = format!("{:>2}", date.day());
    let is_selected = date == app.selected;
    let is_today = date == app.today;
    let has_entry = app.journal.has_entry(date);
    let is_dirty = app
        .buffers
        .get(date)
        .map(|b| b.dirty())
        .unwrap_or(false);

    // Base style from entry state. Dirty takes precedence over plain-saved,
    // since a user looking at the calendar cares more about "what's unsaved"
    // than "what's on disk".
    let mut style = if is_dirty {
        Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
    } else if has_entry {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    if is_today {
        style = style.add_modifier(Modifier::UNDERLINED);
    }
    if is_selected {
        // Selection uses an accent background; fg picks up yellow when
        // dirty so the "this needs saving" signal survives selection.
        let fg = if is_dirty { Color::Yellow } else { Color::White };
        style = Style::default()
            .bg(Color::Blue)
            .fg(fg)
            .add_modifier(Modifier::BOLD);
        if is_today {
            style = style.add_modifier(Modifier::UNDERLINED);
        }
    }
    Span::styled(text, style)
}

/// Build a 6-week grid (Sunday-first) for the given month. Cells before the
/// first of the month and after the last are `None`.
pub fn month_grid(year: i32, month: u32) -> Vec<[Option<NaiveDate>; 7]> {
    let first = NaiveDate::from_ymd_opt(year, month, 1).expect("valid year/month");
    let pad = first.weekday().num_days_from_sunday() as usize;
    let last = last_day_of_month(year, month);

    let mut weeks: Vec<[Option<NaiveDate>; 7]> = Vec::new();
    let mut week: [Option<NaiveDate>; 7] = [None; 7];
    let mut col = pad;
    for day in 1..=last {
        week[col] = Some(NaiveDate::from_ymd_opt(year, month, day).expect("valid ymd"));
        col += 1;
        if col == 7 {
            weeks.push(std::mem::take(&mut week));
            col = 0;
        }
    }
    if col != 0 {
        weeks.push(week);
    }
    weeks
}

fn last_day_of_month(year: i32, month: u32) -> u32 {
    // Go to the first of the NEXT month and step back one day.
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    NaiveDate::from_ymd_opt(ny, nm, 1)
        .expect("valid ymd")
        .pred_opt()
        .expect("previous day exists")
        .day()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn grid_march_2026_is_sunday_first_no_pad() {
        // March 1, 2026 falls on Sunday → week 0 starts with day 1 in col 0.
        let grid = month_grid(2026, 3);
        assert_eq!(grid[0][0].unwrap().day(), 1);
        assert_eq!(grid[0][6].unwrap().day(), 7);
        // Last row has 31 in col 2 (Tue).
        let last = grid.last().unwrap();
        assert_eq!(last[2].unwrap().day(), 31);
    }

    #[test]
    fn grid_april_2026_pads_with_leading_blanks() {
        // April 1, 2026 is Wednesday → 3 leading blanks.
        let grid = month_grid(2026, 4);
        assert!(grid[0][0].is_none());
        assert!(grid[0][1].is_none());
        assert!(grid[0][2].is_none());
        assert_eq!(grid[0][3].unwrap().day(), 1);
    }

    #[test]
    fn last_day_of_february_leap() {
        assert_eq!(last_day_of_month(2024, 2), 29);
        assert_eq!(last_day_of_month(2025, 2), 28);
    }

    #[test]
    fn last_day_of_december_wraps_to_next_year() {
        assert_eq!(last_day_of_month(2025, 12), 31);
    }
}
