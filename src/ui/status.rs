//! Status line — Phase 3: focus-aware persistent row.
//!
//! Full status model (transient overlays, sticky errors, fade timers) lands
//! with notifications in Phase 11 (`SPEC.md §12`). The unsaved count becomes
//! real here in Phase 4 once `BufferMap::dirty_count` is populated.

use chrono::Datelike;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::app::{App, Focus};
use crate::journal::{month_name, ordinal_suffix};

pub fn render(area: Rect, buf: &mut Buffer, app: &App) {
    let date_short = format!(
        "{} {}{}, {}",
        &month_name(app.selected.month())[..3],
        app.selected.day(),
        ordinal_suffix(app.selected.day()),
        app.selected.year()
    );
    let mode = match app.focus {
        Focus::Calendar => " CALENDAR ",
        Focus::Browse => " BROWSE ",
        Focus::Edit => " EDIT ",
    };
    let unsaved = app.buffers.dirty_count();
    let mut spans = vec![
        Span::styled(mode.to_string(), Style::default().add_modifier(Modifier::BOLD)),
        Span::raw(" · "),
        Span::raw(date_short),
    ];
    if unsaved > 0 {
        spans.push(Span::raw(" · "));
        spans.push(Span::raw(format!("{unsaved} unsaved")));
    }
    Paragraph::new(Line::from(spans))
        .style(Style::default().fg(Color::DarkGray))
        .render(area, buf);
}
