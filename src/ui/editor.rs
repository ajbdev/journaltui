//! Editor widget — Phase 2: read-only rendering with markdown highlighting.
//!
//! Renders the selected date's entry via the per-line markdown tokenizer
//! (`PLAN.md §5.4`) with a styled, non-editable `## <date>` header on the
//! first line (`SPEC.md §11`). Shows a placeholder when no entry exists.
//!
//! Cursor / soft-wrap / editing arrive in Phase 3.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget, Wrap};

use crate::app::App;
use crate::journal::format_header;
use crate::ui::markdown::tokenize_line;

pub fn render(area: Rect, buf: &mut Buffer, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Entry ")
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    block.clone().render(area, buf);

    // The header line is a derived, non-editable row at the top of the pane
    // (`SPEC.md §11`). It's rendered by us, not stored in any buffer. Styled
    // as H2 since `## <date>` literally is an H2 in the on-disk format.
    let header = format_header(app.selected);
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        header,
        Style::default()
            .fg(Color::LightMagenta)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from("")); // blank row between header and body

    match app.journal.get(app.selected) {
        Some(entry) => {
            for body_line in entry.body.lines() {
                lines.push(Line::from(tokenize_line(body_line)));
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

    // Ratatui's built-in wrap is acceptable for the read-only Phase 2 view;
    // Phase 3 replaces it with our own wrap + cursor mapping (`PLAN.md §5.6`).
    Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .render(inner, buf);
}
