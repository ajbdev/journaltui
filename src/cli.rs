//! Command-line argument parsing.
//!
//! Phase 1 only supports a positional journal path. The final CLI surface
//! (`SPEC.md §2`) also handles `init <dir>` and bare invocation — those
//! arrive in Phases 8 and 9 respectively.

use std::path::PathBuf;

use anyhow::{bail, Result};

#[derive(Debug)]
pub enum Invocation {
    /// Open the journal at the given path.
    Open { path: PathBuf },
}

/// Parse `std::env::args()` into an `Invocation`.
///
/// Accepted forms for Phase 1:
///   - `journaltui <path>` → `Open { path }`
///
/// Anything else is rejected with a usage message. (Later phases relax this.)
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Invocation> {
    let mut args = args.into_iter();
    let _prog = args.next(); // argv[0]
    let positional: Vec<String> = args.collect();

    match positional.len() {
        1 => Ok(Invocation::Open { path: PathBuf::from(&positional[0]) }),
        0 => bail!("usage: journaltui <path-to-journal.md>"),
        _ => bail!("usage: journaltui <path-to-journal.md> (too many arguments)"),
    }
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
        let Invocation::Open { path } = inv;
        assert_eq!(path, PathBuf::from("/tmp/journal.md"));
    }

    #[test]
    fn rejects_zero_args() {
        assert!(parse(argv(&[])).is_err());
    }

    #[test]
    fn rejects_too_many_args() {
        assert!(parse(argv(&["a.md", "b.md"])).is_err());
    }
}
