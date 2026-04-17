//! Git integration — shell-outs to the system `git` binary.
//!
//! Design lives in `PLAN.md §5.7` and `§6`. The rebuild algorithm uses only
//! plumbing (`hash-object`, `update-index`, `write-tree`, `commit-tree`)
//! against a throwaway index file, so the user's working tree and index are
//! never perturbed mid-rebuild. The branch ref is swapped in one
//! `update-ref` call at the end — if any step fails we abort with the
//! original ref intact.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{anyhow, bail, Context, Result};
use chrono::NaiveDate;
use tempfile::NamedTempFile;

use crate::journal::{render, Entry};

#[derive(Debug, Clone)]
pub struct Git {
    pub work_dir: PathBuf,
}

impl Git {
    /// Walk up from `start` looking for a `.git` directory (or file, for
    /// worktrees). Returns `None` if no repo is found.
    pub fn detect(start: &Path) -> Option<Self> {
        let mut cur = if start.is_file() {
            start.parent()?.to_path_buf()
        } else {
            start.to_path_buf()
        };
        loop {
            if cur.join(".git").exists() {
                return Some(Self { work_dir: cur });
            }
            if !cur.pop() {
                return None;
            }
        }
    }

    /// `git pull --ff-only`. We never merge — our history is linear and
    /// rewrite-heavy; any divergence is a user-level problem to resolve
    /// with git tools directly.
    pub fn pull(&self) -> Result<()> {
        self.run(&["pull", "--ff-only"], None, None)?;
        Ok(())
    }

    /// `git push --force-with-lease`. Required because every save rewrites
    /// history. Safe-ish because this is a single-user repo per `SPEC.md §1`.
    pub fn push_force_with_lease(&self) -> Result<()> {
        self.run(&["push", "--force-with-lease"], None, None)?;
        Ok(())
    }

    /// Replace the current branch's history with one commit per entry,
    /// ordered ascending by date. The root commit is preserved (so the
    /// initial `init` commit and `.gitignore` survive). See `PLAN.md §5.7`.
    pub fn rebuild_history(&self, entries: &BTreeMap<NaiveDate, Entry>) -> Result<()> {
        let branch = self
            .run(&["symbolic-ref", "--short", "HEAD"], None, None)
            .context("cannot rebuild history on a detached HEAD")?;
        let root_sha = self
            .run(&["rev-list", "--max-parents=0", "HEAD"], None, None)?
            .lines()
            .next()
            .ok_or_else(|| anyhow!("repo has no root commit"))?
            .to_string();
        let root_tree = self.run(
            &["rev-parse", &format!("{root_sha}^{{tree}}")],
            None,
            None,
        )?;

        // Side-index file: all plumbing uses it, so the real `.git/index`
        // (and working tree) stays untouched until the final ref swap.
        let tmp_index = NamedTempFile::new().context("creating temp index")?;
        let idx_path = tmp_index.path().to_path_buf();
        // `read-tree` requires the index to exist but be writable — a fresh
        // tempfile already satisfies that.
        self.run(&["read-tree", &root_tree], None, Some(&idx_path))?;

        let mut parent = root_sha.clone();
        let mut cumulative: BTreeMap<NaiveDate, Entry> = BTreeMap::new();

        // BTreeMap iterates ascending by key — exactly the chronological
        // commit order we want.
        for entry in entries.values() {
            cumulative.insert(entry.date, entry.clone());
            let text = render(&cumulative);

            let blob_sha = self.run(
                &["hash-object", "-w", "--stdin"],
                Some(text.as_bytes()),
                None,
            )?;
            let cacheinfo = format!("100644,{blob_sha},journal.md");
            self.run(
                &["update-index", "--add", "--cacheinfo", &cacheinfo],
                None,
                Some(&idx_path),
            )?;
            let tree_sha = self.run(&["write-tree"], None, Some(&idx_path))?;
            let date_str = entry.date.format("%Y-%m-%d").to_string();
            // Set the commit timestamp to noon on the entry's date so
            // `git log` reads as a chronological timeline.
            let timestamp = format!("{}T12:00:00", date_str);
            let commit_sha = self.run_with_date(
                &[
                    "commit-tree",
                    &tree_sha,
                    "-p",
                    &parent,
                    "-m",
                    &date_str,
                ],
                &timestamp,
            )?;
            parent = commit_sha;
        }

        // One atomic ref swap — all the work above was on a throwaway
        // index, so if we bail before this line the repo is unchanged.
        self.run(
            &["update-ref", &format!("refs/heads/{branch}"), &parent],
            None,
            None,
        )?;

        // The working tree already holds the final `journal.md` (the save
        // step wrote it). No `git checkout` needed.
        Ok(())
    }

    /// Like `run`, but sets `GIT_AUTHOR_DATE` and `GIT_COMMITTER_DATE` so
    /// the resulting commit carries the entry's date rather than "now".
    fn run_with_date(&self, args: &[&str], date: &str) -> Result<String> {
        let mut cmd = Command::new("git");
        cmd.current_dir(&self.work_dir)
            .args(args)
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = cmd
            .output()
            .with_context(|| format!("spawning `git {}`", args.join(" ")))?;
        if !output.status.success() {
            bail!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(String::from_utf8(output.stdout)
            .unwrap_or_default()
            .trim()
            .to_string())
    }

    /// Run `git <args>`, optionally piping `stdin` in and overriding the
    /// index file. Returns stdout (trimmed). Errors include stderr so the
    /// user sees git's own diagnostic message.
    fn run(
        &self,
        args: &[&str],
        stdin: Option<&[u8]>,
        index: Option<&Path>,
    ) -> Result<String> {
        let mut cmd = Command::new("git");
        cmd.current_dir(&self.work_dir)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        }
        if let Some(idx) = index {
            cmd.env("GIT_INDEX_FILE", idx);
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("spawning `git {}`", args.join(" ")))?;
        if let Some(bytes) = stdin {
            child
                .stdin
                .as_mut()
                .expect("stdin piped")
                .write_all(bytes)
                .context("writing git stdin")?;
        }
        let output = child.wait_with_output().context("awaiting git")?;
        if !output.status.success() {
            bail!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(String::from_utf8(output.stdout)
            .unwrap_or_default()
            .trim()
            .to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn make_repo() -> (tempfile::TempDir, Git) {
        let dir = tempdir().unwrap();
        let path = dir.path();
        // Initial repo + commit — mirrors what Phase 8's `init` will do.
        run_git(path, &["init", "--quiet", "--initial-branch=main"]);
        run_git(path, &["config", "user.email", "test@example.com"]);
        run_git(path, &["config", "user.name", "Test"]);
        fs::write(path.join("journal.md"), "").unwrap();
        fs::write(path.join(".gitignore"), "*.tmp\n").unwrap();
        run_git(path, &["add", "journal.md", ".gitignore"]);
        run_git(path, &["commit", "--quiet", "-m", "init"]);
        let git = Git {
            work_dir: path.to_path_buf(),
        };
        (dir, git)
    }

    fn run_git(cwd: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(cwd)
            .args(args)
            .output()
            .unwrap_or_else(|e| panic!("spawn git: {e}"));
        assert!(
            out.status.success(),
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn entry(year: i32, month: u32, day: u32, body: &str) -> Entry {
        Entry {
            date: NaiveDate::from_ymd_opt(year, month, day).unwrap(),
            body: body.to_string(),
        }
    }

    #[test]
    fn rebuild_produces_one_commit_per_entry_in_date_order() {
        let (_dir, git) = make_repo();
        let mut entries = BTreeMap::new();
        entries.insert(entry(2026, 3, 15, "mid").date, entry(2026, 3, 15, "mid"));
        entries.insert(
            entry(2026, 3, 31, "latest").date,
            entry(2026, 3, 31, "latest"),
        );
        entries.insert(
            entry(2026, 3, 1, "earliest").date,
            entry(2026, 3, 1, "earliest"),
        );

        // Write final journal.md (mirrors what the save step would do).
        fs::write(git.work_dir.join("journal.md"), render(&entries)).unwrap();
        git.rebuild_history(&entries).expect("rebuild");

        let log = run_git(&git.work_dir, &["log", "--format=%s", "HEAD"]);
        let mut lines: Vec<&str> = log.lines().collect();
        // First line is the newest commit.
        assert_eq!(
            lines.remove(0),
            "2026-03-31",
            "newest entry must be HEAD"
        );
        assert_eq!(lines.remove(0), "2026-03-15");
        assert_eq!(lines.remove(0), "2026-03-01");
        assert_eq!(lines.remove(0), "init");
        assert!(lines.is_empty(), "unexpected extra commits: {lines:?}");
    }

    #[test]
    fn rebuild_preserves_gitignore_in_root_tree() {
        let (_dir, git) = make_repo();
        let mut entries = BTreeMap::new();
        entries.insert(entry(2026, 3, 1, "x").date, entry(2026, 3, 1, "x"));
        fs::write(git.work_dir.join("journal.md"), render(&entries)).unwrap();
        git.rebuild_history(&entries).unwrap();

        // Inspect HEAD's tree — `.gitignore` must still be there.
        let tree = run_git(&git.work_dir, &["ls-tree", "--name-only", "HEAD"]);
        let names: Vec<&str> = tree.lines().collect();
        assert!(names.contains(&".gitignore"), "names = {names:?}");
        assert!(names.contains(&"journal.md"));
    }

    #[test]
    fn rebuild_with_no_entries_resets_branch_to_root() {
        let (_dir, git) = make_repo();
        fs::write(git.work_dir.join("journal.md"), "").unwrap();
        git.rebuild_history(&BTreeMap::new()).unwrap();

        let log = run_git(&git.work_dir, &["log", "--format=%s", "HEAD"]);
        assert_eq!(log, "init");
    }

    #[test]
    fn rebuild_is_idempotent_when_entries_unchanged() {
        let (_dir, git) = make_repo();
        let mut entries = BTreeMap::new();
        for d in [1, 2, 3] {
            let e = entry(2026, 3, d, &format!("day {d}"));
            entries.insert(e.date, e);
        }
        fs::write(git.work_dir.join("journal.md"), render(&entries)).unwrap();
        git.rebuild_history(&entries).unwrap();
        let first = run_git(&git.work_dir, &["rev-parse", "HEAD"]);
        git.rebuild_history(&entries).unwrap();
        let second = run_git(&git.work_dir, &["rev-parse", "HEAD"]);
        // Same tree content and same parent chain → `commit-tree` uses the
        // current time for committer, so SHAs may differ. Instead, compare
        // tree SHAs — those are content-addressable and must match.
        let tree1 = run_git(&git.work_dir, &["rev-parse", &format!("{first}^{{tree}}")]);
        let tree2 = run_git(
            &git.work_dir,
            &["rev-parse", &format!("{second}^{{tree}}")],
        );
        assert_eq!(tree1, tree2);
    }

    #[test]
    fn rebuild_sets_commit_dates_to_entry_dates() {
        let (_dir, git) = make_repo();
        let mut entries = BTreeMap::new();
        entries.insert(entry(2026, 1, 15, "jan").date, entry(2026, 1, 15, "jan"));
        entries.insert(entry(2026, 6, 20, "jun").date, entry(2026, 6, 20, "jun"));
        fs::write(git.work_dir.join("journal.md"), render(&entries)).unwrap();
        git.rebuild_history(&entries).unwrap();

        // %aI = author date in strict ISO 8601. We expect noon on each
        // entry's date.
        let log = run_git(
            &git.work_dir,
            &["log", "--format=%s %aI", "--reverse", "HEAD"],
        );
        let lines: Vec<&str> = log.lines().collect();
        // Skip the "init" commit (index 0).
        assert!(lines[1].starts_with("2026-01-15 2026-01-15T12:00:00"), "got: {}", lines[1]);
        assert!(lines[2].starts_with("2026-06-20 2026-06-20T12:00:00"), "got: {}", lines[2]);
    }
}
