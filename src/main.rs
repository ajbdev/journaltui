//! journaltui — entry point + terminal lifecycle + main loop.
//!
//! Phase 0 deliverables (see `PLAN.md §9`):
//!   * Enter raw mode + alternate screen on startup.
//!   * Install a panic hook that restores the terminal before the default hook
//!     prints the backtrace.
//!   * `TermGuard` RAII value whose `Drop` also restores the terminal, so any
//!     early `?`-return in `main` still cleans up.
//!   * Main loop polls crossterm events with a 100ms timeout (see `PLAN.md §4.1`),
//!     dispatches keys to `App::on_key`, calls `App::tick` each iteration, and
//!     redraws. Exits when `app.should_quit == true`.
//!   * For Phase 0, the frame itself is blank aside from a minimal hint.

mod app;

use std::io::{self, Stdout};
use std::time::Duration;

use anyhow::{Context, Result};
use crossterm::event::{self, Event};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Alignment;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Terminal;

use crate::app::App;

type Tui = Terminal<CrosstermBackend<Stdout>>;

/// RAII guard: disables raw mode and leaves the alternate screen on drop, no
/// matter how `main` exits (early `?`, panic-via-hook, or normal return).
struct TermGuard;

impl Drop for TermGuard {
    fn drop(&mut self) {
        // Best-effort cleanup. If this fails the user's terminal is already in
        // a bad state and there's nothing we can do about it from here.
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}

fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        default(info);
    }));
}

fn setup_terminal() -> Result<Tui> {
    enable_raw_mode().context("enable raw mode")?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen).context("enter alternate screen")?;
    Terminal::new(CrosstermBackend::new(stdout)).context("create ratatui terminal")
}

fn main() -> Result<()> {
    install_panic_hook();
    let mut terminal = setup_terminal()?;
    let _guard = TermGuard;

    let mut app = App::new();
    // `_guard` drops on return here, restoring the terminal whether `run`
    // returned Ok, Err, or bailed mid-loop via `?`.
    run(&mut terminal, &mut app)
}

fn run(terminal: &mut Tui, app: &mut App) -> Result<()> {
    loop {
        terminal.draw(|frame| draw_phase0(frame, app))?;

        if app.should_quit {
            break;
        }

        if event::poll(Duration::from_millis(100)).context("poll events")? {
            // Resize is handled implicitly by the next `terminal.draw` —
            // ratatui reads the new size from crossterm. Other event kinds
            // are ignored in Phase 0.
            if let Event::Key(key) = event::read().context("read event")? {
                app.on_key(key);
            }
        }

        app.tick();
    }
    Ok(())
}

/// Phase 0 placeholder UI. A single-line hint centered in the frame so the
/// terminal isn't suspiciously blank during development.
fn draw_phase0(frame: &mut ratatui::Frame, _app: &App) {
    let area = frame.area();
    let hint = Paragraph::new(vec![
        Line::from(""),
        Line::from(Span::styled(
            "journaltui — phase 0 skeleton",
            Style::default().add_modifier(Modifier::BOLD),
        ))
        .alignment(Alignment::Center),
        Line::from(""),
        Line::from(Span::styled(
            "press q, Esc, or Ctrl-C to quit",
            Style::default().add_modifier(Modifier::DIM),
        ))
        .alignment(Alignment::Center),
    ]);
    frame.render_widget(hint, area);
}
