//! Journal loading, parsing, rendering, and date-header formatting.
//!
//! The on-disk format is a markdown file whose entries are delimited by
//! `## <Weekday> <Month> <Day><suffix>, <Year>` headers, newest first. The
//! header is authoritative — bodies are freeform markdown between headers.
//!
//! See `SPEC.md §3` for the format contract and `PLAN.md §5.1–5.3` for the
//! algorithms implemented here.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use anyhow::{anyhow, bail, Context, Result};
use chrono::{Datelike, NaiveDate, Weekday};
use regex::Regex;

/// Strict date-header matcher. Captures:
///   - `wd`  : weekday name (validated against the computed date)
///   - `mo`  : month name (validated against a fixed table)
///   - `day` : day-of-month (1–2 digits)
///   - `suf` : ordinal suffix (validated against `ordinal_suffix`)
///   - `yr`  : 4-digit year
///
/// Any structural deviation falls into `parse_header`'s "malformed" branch,
/// which reports the offending line. Semantic mismatches (wrong weekday,
/// unknown month, etc.) have their own targeted error messages.
static HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^## (?P<wd>[A-Za-z]+) (?P<mo>[A-Za-z]+) (?P<day>\d{1,2})(?P<suf>st|nd|rd|th), (?P<yr>\d{4})$",
    )
    .expect("header regex is static and valid")
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub date: NaiveDate,
    /// Body text, with surrounding blank lines trimmed. Internal blank lines
    /// are preserved. Never contains the `## <date>` header.
    pub body: String,
}

#[derive(Debug)]
pub struct Journal {
    pub path: PathBuf,
    pub entries: BTreeMap<NaiveDate, Entry>,
    /// mtime at last successful load or save. Used by `:w` to detect external
    /// modifications between reads and writes (`SPEC.md §13`).
    pub mtime: Option<SystemTime>,
}

impl Journal {
    /// Load a journal from disk. A non-existent file yields an empty journal
    /// with `mtime = None`; the caller can treat this as a not-yet-initialized
    /// file and the first save will create it.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let (text, mtime) = match fs::read_to_string(&path) {
            Ok(s) => {
                let mtime = fs::metadata(&path).ok().and_then(|m| m.modified().ok());
                (s, mtime)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (String::new(), None),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        // Normalize line endings up-front (see `PLAN.md §7`). The on-disk form
        // is always LF-only; we don't preserve CRLF round-trips by design.
        let text = text.replace("\r\n", "\n");
        let entries = parse_text(&text)
            .with_context(|| format!("parsing {}", path.display()))?;
        Ok(Self { path, entries, mtime })
    }

    pub fn get(&self, date: NaiveDate) -> Option<&Entry> {
        self.entries.get(&date)
    }

    pub fn has_entry(&self, date: NaiveDate) -> bool {
        self.entries.contains_key(&date)
    }

    /// Replace the stored body for `date`. An empty body (after trimming
    /// surrounding blank lines) deletes the entry — matches `SPEC.md §11`:
    /// "saving a buffer that's been emptied deletes the entry."
    pub fn apply_entry(&mut self, date: NaiveDate, body: String) {
        let trimmed = trim_blank_lines(&body);
        if trimmed.is_empty() {
            self.entries.remove(&date);
        } else {
            self.entries.insert(date, Entry { date, body: trimmed });
        }
    }

    /// Fail with a helpful message if `journal.md` has been modified on disk
    /// since we last loaded or saved it. Bypassed by `:w!`.
    pub fn check_mtime_unchanged(&self) -> Result<()> {
        let disk = fs::metadata(&self.path)
            .ok()
            .and_then(|m| m.modified().ok());
        if disk != self.mtime {
            bail!("file changed on disk — use :reload to re-read or :w! to overwrite");
        }
        Ok(())
    }

    /// Atomically write the current entries back to disk. Sequence:
    /// `write → fsync → rename → fsync(parent)`. The parent-dir fsync is a
    /// no-op on platforms that don't support it. See `SPEC.md §3`.
    pub fn save(&mut self) -> Result<()> {
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        if !parent.exists() {
            fs::create_dir_all(&parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }

        // Per-spec tmp name: `<path>.tmp` (not `<stem>.tmp`) so git-ignore
        // rules in the user's repo match `journal.md.tmp` cleanly.
        let tmp = {
            let mut os = self.path.as_os_str().to_os_string();
            os.push(".tmp");
            PathBuf::from(os)
        };
        let text = render(&self.entries);
        {
            let mut f =
                File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
            f.write_all(text.as_bytes())
                .with_context(|| format!("writing {}", tmp.display()))?;
            f.sync_all()
                .with_context(|| format!("fsync {}", tmp.display()))?;
        }
        fs::rename(&tmp, &self.path)
            .with_context(|| format!("rename {} → {}", tmp.display(), self.path.display()))?;

        // Best-effort parent-dir fsync. On Unix this pins the rename durably;
        // on Windows the File::open of a directory will error and we skip.
        if let Ok(dir) = File::open(&parent) {
            let _ = dir.sync_all();
        }

        self.mtime = fs::metadata(&self.path).ok().and_then(|m| m.modified().ok());
        Ok(())
    }

    /// Re-read the journal from disk in place. Caller is responsible for
    /// deciding what to do with stale in-memory buffers.
    pub fn reload(&mut self) -> Result<()> {
        let fresh = Journal::load(&self.path)?;
        *self = fresh;
        Ok(())
    }
}

/// Parse a full journal document into a date-keyed map of entries.
///
/// Errors:
///   - malformed date header (bad structure, unknown month, bad suffix, weekday
///     mismatch, non-existent calendar date) → concrete message with line number.
///   - content appearing before the first header → "content before first entry header".
///   - duplicate dates → "duplicate entry for YYYY-MM-DD".
pub fn parse_text(text: &str) -> Result<BTreeMap<NaiveDate, Entry>> {
    let mut entries: BTreeMap<NaiveDate, Entry> = BTreeMap::new();
    let mut current: Option<(NaiveDate, String)> = None;

    for (i, line) in text.lines().enumerate() {
        let line_no = i + 1;
        if line.starts_with("## ") {
            // Flush the previous entry (if any) before starting a new one.
            if let Some((date, body)) = current.take() {
                entries.insert(
                    date,
                    Entry { date, body: trim_blank_lines(&body) },
                );
            }
            let date = parse_header(line, line_no)?;
            if entries.contains_key(&date) {
                bail!("duplicate entry for {} at line {}", date, line_no);
            }
            current = Some((date, String::new()));
        } else if let Some((_, body)) = current.as_mut() {
            body.push_str(line);
            body.push('\n');
        } else if !line.trim().is_empty() {
            // Content before the first header is a hard error: we don't know
            // what entry it belongs to, and silently dropping it would lose
            // the user's data.
            bail!(
                "content before first entry header at line {}: {:?}",
                line_no,
                line
            );
        }
    }
    if let Some((date, body)) = current {
        entries.insert(
            date,
            Entry { date, body: trim_blank_lines(&body) },
        );
    }
    Ok(entries)
}

/// Parse a single `## ...` header line into a `NaiveDate`, validating the
/// weekday and ordinal suffix against the date itself.
fn parse_header(line: &str, line_no: usize) -> Result<NaiveDate> {
    let caps = HEADER_RE.captures(line).ok_or_else(|| {
        anyhow!(
            "malformed entry header at line {line_no}: {line:?} (expected `## Weekday Month Day{{st|nd|rd|th}}, Year`)"
        )
    })?;
    let wd_txt = &caps["wd"];
    let mo_txt = &caps["mo"];
    let day: u32 = caps["day"].parse().context("day")?;
    let suf = &caps["suf"];
    let year: i32 = caps["yr"].parse().context("year")?;

    let month = parse_month(mo_txt)
        .ok_or_else(|| anyhow!("unknown month {mo_txt:?} at line {line_no}"))?;
    let date = NaiveDate::from_ymd_opt(year, month, day)
        .ok_or_else(|| anyhow!("invalid date {year}-{month:02}-{day:02} at line {line_no}"))?;

    let expected_suf = ordinal_suffix(day);
    if suf != expected_suf {
        bail!(
            "wrong ordinal suffix at line {line_no}: expected `{expected_suf}`, got `{suf}`"
        );
    }
    let expected_wd = weekday_name(date.weekday());
    if wd_txt != expected_wd {
        bail!(
            "weekday mismatch at line {line_no}: {date} is {expected_wd}, got `{wd_txt}`"
        );
    }
    Ok(date)
}

/// Render entries to the canonical on-disk form: newest first, one blank line
/// between header and body, one blank line between entries, and a single
/// trailing newline on every body. See `PLAN.md §5.2`.
pub fn render(entries: &BTreeMap<NaiveDate, Entry>) -> String {
    let mut out = String::new();
    for (i, entry) in entries.values().rev().enumerate() {
        if i > 0 {
            out.push('\n'); // separator blank line between entries
        }
        out.push_str(&format_header(entry.date));
        out.push('\n'); // end of header line
        out.push('\n'); // blank line between header and body
        out.push_str(&entry.body);
        out.push('\n'); // trailing newline for the body
    }
    out
}

/// Render a date as `## Weekday Month Day{st|nd|rd|th}, Year`.
pub fn format_header(date: NaiveDate) -> String {
    format!(
        "## {} {} {}{}, {}",
        weekday_name(date.weekday()),
        month_name(date.month()),
        date.day(),
        ordinal_suffix(date.day()),
        date.year()
    )
}

/// English ordinal suffix for a day-of-month.
///
/// The 11..=13 range always takes `th`, overriding the naive last-digit rule
/// (11th, 12th, 13th; not 11st, 12nd, 13rd).
pub fn ordinal_suffix(day: u32) -> &'static str {
    if (11..=13).contains(&(day % 100)) {
        "th"
    } else {
        match day % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        }
    }
}

pub fn weekday_name(wd: Weekday) -> &'static str {
    match wd {
        Weekday::Mon => "Monday",
        Weekday::Tue => "Tuesday",
        Weekday::Wed => "Wednesday",
        Weekday::Thu => "Thursday",
        Weekday::Fri => "Friday",
        Weekday::Sat => "Saturday",
        Weekday::Sun => "Sunday",
    }
}

pub fn month_name(month: u32) -> &'static str {
    // 1-indexed; panics if month is out of range, which would indicate a
    // bug elsewhere (NaiveDate would never hand us an invalid month).
    [
        "January", "February", "March", "April", "May", "June", "July", "August",
        "September", "October", "November", "December",
    ][(month - 1) as usize]
}

fn parse_month(s: &str) -> Option<u32> {
    Some(match s {
        "January" => 1,
        "February" => 2,
        "March" => 3,
        "April" => 4,
        "May" => 5,
        "June" => 6,
        "July" => 7,
        "August" => 8,
        "September" => 9,
        "October" => 10,
        "November" => 11,
        "December" => 12,
        _ => return None,
    })
}

/// Strip leading and trailing blank lines (`""` or whitespace-only) from a
/// body, preserving all internal blank lines.
fn trim_blank_lines(s: &str) -> String {
    let lines: Vec<&str> = s.lines().collect();
    let start = lines.iter().position(|l| !l.trim().is_empty()).unwrap_or(lines.len());
    let end = lines
        .iter()
        .rposition(|l| !l.trim().is_empty())
        .map(|i| i + 1)
        .unwrap_or(0);
    if start >= end {
        String::new()
    } else {
        lines[start..end].join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn ordinal_suffix_edges() {
        assert_eq!(ordinal_suffix(1), "st");
        assert_eq!(ordinal_suffix(2), "nd");
        assert_eq!(ordinal_suffix(3), "rd");
        assert_eq!(ordinal_suffix(4), "th");
        assert_eq!(ordinal_suffix(10), "th");
        assert_eq!(ordinal_suffix(11), "th");
        assert_eq!(ordinal_suffix(12), "th");
        assert_eq!(ordinal_suffix(13), "th");
        assert_eq!(ordinal_suffix(14), "th");
        assert_eq!(ordinal_suffix(21), "st");
        assert_eq!(ordinal_suffix(22), "nd");
        assert_eq!(ordinal_suffix(23), "rd");
        assert_eq!(ordinal_suffix(24), "th");
        assert_eq!(ordinal_suffix(31), "st");
    }

    #[test]
    fn ordinal_suffix_covers_all_day_values() {
        for d in 1..=31u32 {
            let suf = ordinal_suffix(d);
            assert!(
                ["st", "nd", "rd", "th"].contains(&suf),
                "day {d} returned {suf:?}"
            );
        }
    }

    #[test]
    fn format_header_basic() {
        let d = NaiveDate::from_ymd_opt(2026, 3, 31).unwrap();
        assert_eq!(format_header(d), "## Tuesday March 31st, 2026");
    }

    #[test]
    fn format_header_leap_day() {
        let d = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        assert_eq!(format_header(d), "## Thursday February 29th, 2024");
    }

    #[test]
    fn parse_header_roundtrips_every_day_of_a_year() {
        // Sampling every day of a non-leap year exercises every suffix branch,
        // every weekday, and every month.
        let mut d = NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
        let end = NaiveDate::from_ymd_opt(2025, 12, 31).unwrap();
        while d <= end {
            let header = format_header(d);
            let parsed = parse_header(&header, 1).expect(&header);
            assert_eq!(parsed, d);
            d = d.succ_opt().unwrap();
        }
    }

    #[test]
    fn parse_header_weekday_mismatch_reports_line() {
        // 2026-03-31 is a Tuesday, not Monday.
        let err = parse_header("## Monday March 31st, 2026", 42).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("weekday mismatch"), "got {msg:?}");
        assert!(msg.contains("line 42"), "got {msg:?}");
    }

    #[test]
    fn parse_header_wrong_suffix() {
        let err = parse_header("## Tuesday March 31nd, 2026", 7).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("wrong ordinal suffix"), "got {msg:?}");
        assert!(msg.contains("line 7"), "got {msg:?}");
    }

    #[test]
    fn parse_header_unknown_month() {
        let err = parse_header("## Tuesday Jarch 31st, 2026", 1).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("unknown month"), "got {msg:?}");
    }

    #[test]
    fn parse_header_nonexistent_date() {
        // Feb 30 never exists.
        let err = parse_header("## Friday February 30th, 2024", 1).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("invalid date"), "got {msg:?}");
    }

    #[test]
    fn parse_header_malformed_structure() {
        let err = parse_header("## not a header", 3).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("malformed entry header"), "got {msg:?}");
        assert!(msg.contains("line 3"), "got {msg:?}");
    }

    #[test]
    fn parse_rejects_prologue() {
        let input = "stray text\n\n## Tuesday March 31st, 2026\n\nbody\n";
        let err = parse_text(input).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("content before first entry header"), "got {msg:?}");
    }

    #[test]
    fn parse_rejects_duplicate_dates() {
        let input = "\
## Tuesday March 31st, 2026

one

## Tuesday March 31st, 2026

two
";
        let err = parse_text(input).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("duplicate entry"), "got {msg:?}");
    }

    #[test]
    fn roundtrip_minimal_one_entry() {
        let input = "## Tuesday March 31st, 2026\n\nhello\n";
        let entries = parse_text(input).unwrap();
        assert_eq!(render(&entries), input);
    }

    #[test]
    fn roundtrip_two_entries_reverse_chronological() {
        // Render emits newest-first regardless of insertion order.
        let input = "\
## Tuesday March 31st, 2026

later

## Thursday January 1st, 2026

earlier
";
        let entries = parse_text(input).unwrap();
        assert_eq!(render(&entries), input);
    }

    #[test]
    fn roundtrip_preserves_internal_blank_lines() {
        let input = "\
## Tuesday March 31st, 2026

para one

para two
";
        let entries = parse_text(input).unwrap();
        assert_eq!(render(&entries), input);
    }

    #[test]
    fn empty_input_yields_empty_map() {
        assert!(parse_text("").unwrap().is_empty());
    }

    #[test]
    fn trim_blank_lines_cases() {
        assert_eq!(trim_blank_lines(""), "");
        assert_eq!(trim_blank_lines("\n\n"), "");
        assert_eq!(trim_blank_lines("one\n"), "one");
        assert_eq!(trim_blank_lines("\n\none\n\n"), "one");
        assert_eq!(trim_blank_lines("one\n\ntwo"), "one\n\ntwo");
        assert_eq!(trim_blank_lines("\none\n\ntwo\n"), "one\n\ntwo");
    }
}
