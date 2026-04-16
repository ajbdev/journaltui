//! Editor widget — Phase 1: read-only rendering.
//!
//! Renders the selected date's entry as plain text (no markdown highlighting
//! yet; Phase 2) with a styled, non-editable `## <date>` header on the first
//! line (`SPEC.md §11`). Shows a placeholder when no entry exists.
//!
//! Cursor / soft-wrap / per-keystroke highlighting all arrive in later phases.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget, Wrap};

use crate::app::App;
use crate::journal::format_header;

pub fn render(area: Rect, buf: &mut Buffer, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Entry ")
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    block.clone().render(area, buf);

    // The header line is a derived, non-editable row at the top of the pane
    // (`SPEC.md §11`). It's rendered by us, not stored in any buffer.
    let header = format_header(app.selected);
    let mut lines: Vec<Line> = Vec::with_capacity(3);
    lines.push(Line::from(Span::styled(
        header,
        Style::default()
            .fg(Color::Magenta)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from("")); // blank row between header and body

    match app.journal.get(app.selected) {
        Some(entry) => {
            for body_line in entry.body.lines() {
                lines.push(Line::from(body_line.to_string()));
            }
        }
        None => {
            lines.push(Line::from(Span::styled(
                "(no entry — press i to create)",
                Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::ITALIC),
            )));
        }
    }

    // Wrap long body lines so they don't get truncated. Phase 3 will replace
    // this with our own wrap+cursor mapping (`PLAN.md §5.6`) once we need
    // cursor placement. For read-only Phase 1, ratatui's wrap is fine.
    Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .render(inner, buf);
}
