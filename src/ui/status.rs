//! Status line.
//!
//! Three display modes, in priority order:
//!   1. Command bar (handled by `ui::draw`, not here — it needs `Frame` to
//!      place the terminal cursor after the input).
//!   2. Sticky error banner (`[!] …`) if `App::sticky_error` is set.
//!   3. Persistent fields: focus / selected date / unsaved count.
//!
//! Transient-with-fade overlays and the full `StatusMsg` typed model arrive
//! in Phase 11 (`SPEC.md §12`).

use chrono::Datelike;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::app::{App, Focus};
use crate::journal::{month_name, ordinal_suffix};

pub fn render(area: Rect, buf: &mut Buffer, app: &App) {
    if let Some(err) = &app.sticky_error {
        render_error(area, buf, err);
        return;
    }
    render_persistent(area, buf, app);
}

fn render_error(area: Rect, buf: &mut Buffer, err: &str) {
    let line = Line::from(vec![
        Span::styled(
            "[!] ",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
        Span::styled(err.to_string(), Style::default().fg(Color::Red)),
        Span::styled(
            "   (Esc to dismiss)",
            Style::default().fg(Color::DarkGray),
        ),
    ]);
    Paragraph::new(line).render(area, buf);
}

fn render_persistent(area: Rect, buf: &mut Buffer, app: &App) {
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
        Span::styled(
            mode.to_string(),
            Style::default().add_modifier(Modifier::BOLD),
        ),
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
