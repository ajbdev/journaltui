//! Command-line argument parsing and the `init` subcommand.
//!
//! Per `SPEC.md §2`:
//!   - `journaltui init <dir>` → scaffolds a new journal.
//!   - `journaltui <path>`      → opens an existing journal.
//!   - `journaltui`             → opens the last-used (Phase 9).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

use crate::config;

#[derive(Debug)]
pub enum Invocation {
    /// Open the journal at the given path.
    Open { path: PathBuf },
    /// Bare `journaltui` with no args — resolve via config or default.
    OpenDefault,
    /// Scaffold a new journal at `dir`.
    Init { dir: PathBuf },
    /// Print version and exit.
    Version,
}

/// Parse `std::env::args()` into an `Invocation`.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Invocation> {
    let mut args = args.into_iter();
    let _prog = args.next(); // argv[0]
    let positional: Vec<String> = args.collect();

    match positional.as_slice() {
        [] => Ok(Invocation::OpenDefault),
        [flag] if flag == "--version" || flag == "-V" || flag == "version" => {
            Ok(Invocation::Version)
        }
        [first, rest @ ..] if first == "init" => match rest {
            [dir] => Ok(Invocation::Init {
                dir: PathBuf::from(dir),
            }),
            [] => bail!("usage: journaltui init <dir>"),
            _ => bail!("usage: journaltui init <dir> (too many arguments)"),
        },
        [path] => Ok(Invocation::Open {
            path: PathBuf::from(path),
        }),
        _ => bail!("usage: journaltui <path-to-journal.md> (too many arguments)"),
    }
}

/// Default `.gitignore` emitted by `journaltui init`. Keeps swap / editor
/// litter and our own atomic-write tempfile out of the repo.
const DEFAULT_GITIGNORE: &str = "*.swp\n*.tmp\n.DS_Store\njournal.md.tmp\n";

/// Run the `init` subcommand: create `<dir>/journal.md` and `.gitignore`,
/// initialize a git repo, and land an `init` commit. Does **not** enter
/// the TUI (`SPEC.md §4` step 8).
pub fn run_init(dir: &Path) -> Result<()> {
    // Pre-check: a non-empty existing directory is a refusal. An empty or
    // non-existent one is fine — we'll create/populate it.
    if dir.exists() {
        if !dir.is_dir() {
            bail!("{} exists and is not a directory", dir.display());
        }
        let mut iter = fs::read_dir(dir)
            .with_context(|| format!("reading {}", dir.display()))?;
        if iter.next().is_some() {
            bail!("{} exists and is not empty", dir.display());
        }
    } else {
        fs::create_dir_all(dir)
            .with_context(|| format!("creating {}", dir.display()))?;
    }

    let journal_path = dir.join("journal.md");
    let gitignore_path = dir.join(".gitignore");
    fs::write(&journal_path, "")
        .with_context(|| format!("writing {}", journal_path.display()))?;
    fs::write(&gitignore_path, DEFAULT_GITIGNORE)
        .with_context(|| format!("writing {}", gitignore_path.display()))?;

    git(dir, &["init", "--quiet", "--initial-branch=main"])?;
    git(dir, &["add", "journal.md", ".gitignore"])?;
    // Commit message is literally `init` — must NOT match `^\d{4}-\d{2}-\d{2}$`
    // per `SPEC.md §4` so it never collides with entry commits.
    git(dir, &["commit", "--quiet", "-m", "init"])?;

    // Record this as the last-used path so bare `journaltui` opens it next.
    // Best-effort — if the config dir is unavailable we continue silently.
    config::record_last_path(&journal_path);

    println!("initialized journal at {}", dir.display());
    println!("run 'journaltui' to open it");
    Ok(())
}

/// Resolve a bare `journaltui` invocation to a concrete journal path.
/// Preference: `config.last_path` (if it exists on disk) → default path
/// (if it exists) → error with a pointer to `init`.
pub fn resolve_default_path() -> Result<PathBuf> {
    let cfg = config::Config::load().unwrap_or_default();
    if let Some(p) = cfg.last_path {
        if p.exists() {
            return Ok(p);
        }
    }
    let default = config::default_journal_path()?;
    if default.exists() {
        return Ok(default);
    }
    bail!(
        "no journal found — run 'journaltui init <dir>' to create one, or \
         'journaltui <path>' to open an existing file"
    );
}

/// Shell-out helper scoped to this subcommand. `git::Git` is for repos we've
/// opened to operate on; here we're bootstrapping a new repo and need to
/// run plain `git init`, so we invoke directly.
fn git(cwd: &Path, args: &[&str]) -> Result<()> {
    let output = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .with_context(|| format!("spawning git {}", args.join(" ")))?;
    if !output.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn argv(a: &[&str]) -> Vec<String> {
        std::iter::once("journaltui")
            .chain(a.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn parses_positional_path() {
        let inv = parse(argv(&["/tmp/journal.md"])).unwrap();
        match inv {
            Invocation::Open { path } => {
                assert_eq!(path, PathBuf::from("/tmp/journal.md"))
            }
            other => panic!("expected Open, got {other:?}"),
        }
    }

    #[test]
    fn parses_init_with_dir() {
        let inv = parse(argv(&["init", "/tmp/newjournal"])).unwrap();
        match inv {
            Invocation::Init { dir } => {
                assert_eq!(dir, PathBuf::from("/tmp/newjournal"))
            }
            other => panic!("expected Init, got {other:?}"),
        }
    }

    #[test]
    fn rejects_init_without_dir() {
        assert!(parse(argv(&["init"])).is_err());
    }

    #[test]
    fn rejects_init_with_extra_args() {
        assert!(parse(argv(&["init", "/a", "/b"])).is_err());
    }

    #[test]
    fn zero_args_opens_default() {
        match parse(argv(&[])).unwrap() {
            Invocation::OpenDefault => {}
            other => panic!("expected OpenDefault, got {other:?}"),
        }
    }

    #[test]
    fn rejects_too_many_args() {
        assert!(parse(argv(&["a.md", "b.md"])).is_err());
    }
}
