//! Command-bar command parsing and execution.
//!
//! The parser runs without touching `App`; only `execute` mutates state.
//! Commands that require I/O (save, git, reload) are stubbed in Phase 5 —
//! they resolve into informational messages until the phase that owns them
//! lands (`PLAN.md §9`).
//!
//! Error returns from `execute` are surfaced by `App` as a sticky status-line
//! error (dismissed with `Esc`). Successful commands may still push info
//! messages into the rolling `messages` log.

use anyhow::{bail, Context, Result};
use chrono::NaiveDate;

use crate::app::App;

/// Parsed command, pre-execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Write { bang: bool },
    Quit { bang: bool },
    WriteQuit,
    Push,
    Pull,
    Today,
    Date(NaiveDate),
    Reload { bang: bool },
    Messages,
    Help,
}

/// Parse a command-bar string. Leading `:` is optional (the command bar
/// strips it on entry, but tests and aliases pass raw strings).
pub fn parse(input: &str) -> Result<Cmd> {
    // Trim whitespace first so `"  :today "` and `":today"` behave the same
    // — the colon is optional and only valid at the logical start.
    let s = input.trim().trim_start_matches(':').trim();
    if s.is_empty() {
        bail!("empty command");
    }
    let (head, rest) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
    let rest = rest.trim();
    match head {
        "w" => empty(rest, Cmd::Write { bang: false }),
        "w!" => empty(rest, Cmd::Write { bang: true }),
        "q" => empty(rest, Cmd::Quit { bang: false }),
        "q!" => empty(rest, Cmd::Quit { bang: true }),
        "wq" => empty(rest, Cmd::WriteQuit),
        "push" => empty(rest, Cmd::Push),
        "pull" => empty(rest, Cmd::Pull),
        "today" => empty(rest, Cmd::Today),
        "date" => {
            let d = NaiveDate::parse_from_str(rest, "%Y-%m-%d")
                .context("usage: :date YYYY-MM-DD")?;
            Ok(Cmd::Date(d))
        }
        "reload" => empty(rest, Cmd::Reload { bang: false }),
        "reload!" => empty(rest, Cmd::Reload { bang: true }),
        "messages" => empty(rest, Cmd::Messages),
        "help" => empty(rest, Cmd::Help),
        _ => bail!("unknown command: :{head}"),
    }
}

/// Helper: accept `rest` only if empty, otherwise report the spurious args.
fn empty(rest: &str, cmd: Cmd) -> Result<Cmd> {
    if !rest.is_empty() {
        bail!("command takes no arguments (got {rest:?})");
    }
    Ok(cmd)
}

/// Execute a parsed command against `app`. Phase 5 stubs the I/O commands;
/// their full implementations land in Phase 6 (`:w`, `:reload`) and Phase 7
/// (`:push`, `:pull`).
pub fn execute(cmd: Cmd, app: &mut App) -> Result<()> {
    match cmd {
        Cmd::Quit { bang: false } => {
            let dirty = app.buffers.dirty_count();
            if dirty > 0 {
                bail!(
                    "{dirty} unsaved {} — use :wq or :q!",
                    if dirty == 1 { "entry" } else { "entries" }
                );
            }
            app.should_quit = true;
        }
        Cmd::Quit { bang: true } => {
            app.should_quit = true;
        }
        Cmd::Write { .. } => {
            // Phase 6 installs the real save pipeline; this stub is here so
            // Ctrl-S works as a muscle-memory no-op before then.
            app.note_info("save (`:w`) is not yet implemented");
        }
        Cmd::WriteQuit => {
            app.note_info("`:wq` is not yet implemented");
        }
        Cmd::Push | Cmd::Pull => {
            bail!("git integration is not yet available");
        }
        Cmd::Today => {
            app.selected = app.today;
        }
        Cmd::Date(d) => {
            app.selected = d;
        }
        Cmd::Reload { .. } => {
            bail!("reload is not yet implemented");
        }
        Cmd::Messages => {
            app.open_messages();
        }
        Cmd::Help => {
            app.open_help();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn parse_accepts_bare_commands() {
        assert_eq!(parse("q").unwrap(), Cmd::Quit { bang: false });
        assert_eq!(parse("q!").unwrap(), Cmd::Quit { bang: true });
        assert_eq!(parse("w").unwrap(), Cmd::Write { bang: false });
        assert_eq!(parse("w!").unwrap(), Cmd::Write { bang: true });
        assert_eq!(parse("wq").unwrap(), Cmd::WriteQuit);
        assert_eq!(parse("push").unwrap(), Cmd::Push);
        assert_eq!(parse("pull").unwrap(), Cmd::Pull);
        assert_eq!(parse("today").unwrap(), Cmd::Today);
        assert_eq!(parse("reload").unwrap(), Cmd::Reload { bang: false });
        assert_eq!(parse("reload!").unwrap(), Cmd::Reload { bang: true });
        assert_eq!(parse("messages").unwrap(), Cmd::Messages);
        assert_eq!(parse("help").unwrap(), Cmd::Help);
    }

    #[test]
    fn parse_strips_leading_colon_and_whitespace() {
        assert_eq!(parse(":q").unwrap(), Cmd::Quit { bang: false });
        assert_eq!(parse("  :today ").unwrap(), Cmd::Today);
    }

    #[test]
    fn parse_date_requires_iso_format() {
        let d = parse("date 2026-03-31").unwrap();
        assert_eq!(
            d,
            Cmd::Date(NaiveDate::from_ymd_opt(2026, 3, 31).unwrap())
        );
        assert!(parse("date 03/31/2026").is_err());
        assert!(parse("date").is_err()); // missing arg
    }

    #[test]
    fn parse_rejects_unknown_command() {
        assert!(parse("wibble").is_err());
    }

    #[test]
    fn parse_rejects_args_to_argless_command() {
        assert!(parse("q now").is_err());
    }

    #[test]
    fn parse_empty_errors() {
        assert!(parse("").is_err());
        assert!(parse(":").is_err());
    }
}
