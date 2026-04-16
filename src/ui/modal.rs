//! Modal overlays: `:messages` (log scrollback) and `:help` (keybinding
//! reference). Both are dismissed by `Esc`.
//!
//! Rendered centered in the frame over the underlying panes. We clear the
//! overlay's region first so panel content behind it doesn't bleed through.

use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget, Wrap};
use ratatui::Frame;

use crate::app::{App, Modal};

pub fn render(frame: &mut Frame, app: &App) {
    let Some(modal) = app.modal else { return };
    let area = centered(frame.area(), 70, 75);
    Clear.render(area, frame.buffer_mut());
    match modal {
        Modal::Messages => render_messages(frame, area, app),
        Modal::Help => render_help(frame, area),
    }
}

fn render_messages(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Messages — Esc to dismiss ")
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    block.render(area, frame.buffer_mut());

    let lines: Vec<Line> = if app.messages.is_empty() {
        vec![Line::from(Span::styled(
            "(no messages yet)",
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC),
        ))]
    } else {
        app.messages
            .iter()
            .map(|m| Line::from(m.clone()))
            .collect()
    };
    Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .render(inner, frame.buffer_mut());
}

fn render_help(frame: &mut Frame, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Help — Esc to dismiss ")
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    block.render(area, frame.buffer_mut());
    Paragraph::new(HELP_CONTENT.iter().map(|l| help_line(l)).collect::<Vec<_>>())
        .alignment(Alignment::Left)
        .wrap(Wrap { trim: false })
        .render(inner, frame.buffer_mut());
}

/// Reference text, kept in sync with `SPEC.md §8` and `§9`.
const HELP_CONTENT: &[&str] = &[
    "CALENDAR",
    "  ← → ↑ ↓      day / week nav",
    "  PgUp/PgDn    month nav",
    "  Shift+PgUp   year nav",
    "  Home / End   first / last of month",
    "  Enter        browse entry",
    "  i            edit entry",
    "  :            command bar",
    "",
    "BROWSE / EDIT",
    "  ← → ↑ ↓      move cursor",
    "  Home / End   line start / end",
    "  Ctrl+Home    buffer start",
    "  Ctrl+End     buffer end",
    "  Esc          back to calendar",
    "  i            (browse only) enter edit",
    "",
    "COMMANDS",
    "  :w           save all dirty buffers",
    "  :q  :q!      quit / force quit",
    "  :wq          save & quit",
    "  :push :pull  manual git sync",
    "  :today       jump to today",
    "  :date YYYY-MM-DD   jump to date",
    "  :reload      re-read journal from disk",
    "  :messages    show recent messages",
    "  :help        this screen",
    "",
    "SHORTCUTS",
    "  Ctrl-S  = :w",
    "  Ctrl-C  = :q",
];

fn help_line(s: &str) -> Line<'static> {
    if s.is_empty() {
        Line::from("")
    } else if !s.starts_with(' ') {
        // Section heading.
        Line::from(Span::styled(
            s.to_string(),
            Style::default()
                .fg(Color::LightMagenta)
                .add_modifier(Modifier::BOLD),
        ))
    } else {
        Line::from(s.to_string())
    }
}

/// Center `pct_x%` by `pct_y%` inside `area`.
fn centered(area: Rect, pct_x: u16, pct_y: u16) -> Rect {
    let vert = Layout::vertical([
        Constraint::Percentage((100 - pct_y) / 2),
        Constraint::Percentage(pct_y),
        Constraint::Percentage((100 - pct_y) / 2),
    ])
    .split(area);
    Layout::horizontal([
        Constraint::Percentage((100 - pct_x) / 2),
        Constraint::Percentage(pct_x),
        Constraint::Percentage((100 - pct_x) / 2),
    ])
    .split(vert[1])[1]
}
