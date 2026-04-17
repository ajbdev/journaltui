//! journaltui — entry point.
//!
//! Thin wrapper around the library (`src/lib.rs`). Responsible for:
//!   * Parsing CLI args.
//!   * Loading the journal from disk.
//!   * Terminal lifecycle (raw mode + alternate screen, panic hook,
//!     RAII guard). See `PLAN.md §4.4`.
//!   * Running the main event loop (`PLAN.md §4.1`).

use std::io::{self, Stdout};
use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use chrono::Local;
use crossterm::event::{self, Event};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use journaltui::app::App;
use journaltui::cli::{self, Invocation};
use journaltui::config;
use journaltui::git::Git;
use journaltui::journal::Journal;
use journaltui::ui;

type Tui = Terminal<CrosstermBackend<Stdout>>;

/// RAII guard that unconditionally restores terminal state on drop, even if
/// `main` bails early via `?` or unwinds via panic.
struct TermGuard;

impl Drop for TermGuard {
    fn drop(&mut self) {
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
    let invocation = cli::parse(std::env::args())?;

    let path = match invocation {
        Invocation::Open { path } => path,
        Invocation::OpenDefault => cli::resolve_default_path()?,
        Invocation::Version => {
            println!("journaltui {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Invocation::Init { dir } => {
            // `init` runs entirely before raw-mode setup so its prints and
            // any errors land in the user's normal shell. It does not launch
            // the TUI (`SPEC.md §4`).
            return cli::run_init(&dir);
        }
    };
    let journal = load_journal(&path)?;
    // Best-effort: record this as the most recently opened journal so bare
    // `journaltui` next time goes straight here.
    config::record_last_path(&path);

    // Detect git before entering raw mode — if pull prompts for auth on
    // stderr (e.g., missing SSH key), the user's shell should see the
    // message in context.
    let git = Git::detect(&journal.path);
    // Spec §5: best-effort pull on startup. A failure surfaces as a status-
    // line warning once the app is constructed, but does not block entry.
    let pull_err: Option<String> = git
        .as_ref()
        .and_then(|g| g.pull().err().map(|e| format!("{e}")));

    let today = Local::now().date_naive();
    let mut app = App::new(journal, today).with_git(git);
    if let Some(msg) = pull_err {
        app.note_warn(format!("pull failed: {msg}"));
    }

    install_panic_hook();
    let mut terminal = setup_terminal()?;
    let _guard = TermGuard;
    run(&mut terminal, &mut app)
}

fn load_journal(path: &Path) -> Result<Journal> {
    if !path.exists() {
        bail!(
            "no journal at {}. Run `journaltui init <dir>` to create one.",
            path.display()
        );
    }
    Journal::load(path).with_context(|| format!("loading {}", path.display()))
}

fn run(terminal: &mut Tui, app: &mut App) -> Result<()> {
    loop {
        // The editor pane mutates per-buffer scroll during render to keep the
        // cursor in view, so we pass `&mut app` through to the draw tree.
        terminal.draw(|frame| ui::draw(frame, app))?;

        if app.should_quit {
            break;
        }

        if event::poll(Duration::from_millis(100)).context("poll events")? {
            // Resize is handled implicitly by the next `terminal.draw` —
            // ratatui reads the new size from crossterm. Other event kinds
            // (mouse, paste) are ignored until their features land.
            if let Event::Key(key) = event::read().context("read event")? {
                app.on_key(key);
            }
        }

        app.tick();
    }
    Ok(())
}
