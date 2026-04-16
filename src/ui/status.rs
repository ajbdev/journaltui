//! Status line — Phase 1: persistent fields only.
//!
//! Full status model (transient overlays, sticky errors, fade timers) lands
//! with notifications in Phase 11 (`SPEC.md §12`, `PLAN.md §4.4` on timing).
//!
//! For now: a single dim row showing focus state, selected date, and a
//! stub unsaved-count. The unsaved count becomes real in Phase 4.

use chrono::Datelike;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::app::App;
use crate::journal::{month_name, ordinal_suffix};

pub fn render(area: Rect, buf: &mut Buffer, app: &App) {
    let date_short = format!(
        "{} {}{}, {}",
        // Abbreviate for the status line (full name takes too much space
        // alongside the other fields).
        &month_name(app.selected.month())[..3],
        app.selected.day(),
        ordinal_suffix(app.selected.day()),
        app.selected.year()
    );
    let line = Line::from(vec![
        Span::styled(" CALENDAR ", Style::default().add_modifier(Modifier::BOLD)),
        Span::raw(" · "),
        Span::raw(date_short),
        Span::raw(" · "),
        Span::raw("0 unsaved"),
    ]);
    Paragraph::new(line)
        .style(Style::default().fg(Color::DarkGray))
        .render(area, buf);
}
