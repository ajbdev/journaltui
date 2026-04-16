# journaltui — v1 implementation plan

Companion to `SPEC.md`. **How** we build, not **what**. If a decision isn't in `SPEC.md`, it's not spec'd.

---

## 1. Stack & dependencies

Rust 2021. `Cargo.toml`:

```toml
[dependencies]
anyhow = "1"
chrono = { version = "0.4", default-features = false, features = ["clock", "std"] }
crossterm = "0.28"
dirs = "5"
rand = "0.8"
ratatui = "0.29"
regex = "1"
serde = { version = "1", features = ["derive"] }
toml = "0.8"
unicode-width = "0.1"  # for correct column math in the editor

[dev-dependencies]
tempfile = "3"
pretty_assertions = "1"

[profile.release]
lto = true
codegen-units = 1
strip = true
```

Runtime: system `git` CLI.

**Explicitly not** pulling in:

- `git2` / `libgit2-sys` — we shell out.
- `tui-textarea` — Standard-scope markdown highlighting wants custom per-span rendering, and we also need to layer a prompt placeholder and a synthetic read-only header line; rolling our own is simpler than bending tui-textarea.
- `notify` — mtime check on save is sufficient (per spec §13).
- `clap` — CLI is trivial; hand-roll.
- `pulldown-cmark` — per-line regex handles Standard scope cleanly.
- `tokio`/async — synchronous main loop with a poll timeout is adequate for a single-user TUI.

---

## 2. Module layout

```
journaltui/
├── Cargo.toml
├── SPEC.md
├── PLAN.md
├── .gitignore
├── src/
│   ├── main.rs         entry; terminal setup; panic hook; main loop; tick handling
│   ├── cli.rs          arg parsing; resolve path; run init subcommand
│   ├── config.rs       config.toml read/write with atomic rename
│   ├── app.rs          App state root; event dispatch; focus transitions
│   ├── journal.rs      Entry, Journal; parse/render; date header format
│   ├── buffers.rs      BufferMap; cursor/scroll state per date; dirty tracking
│   ├── git.rs          Git shell-out wrappers; history rebuild; pull/push
│   ├── commands.rs     Command enum; parse; execute against &mut App
│   ├── prompts.rs      hardcoded 36 prompts; shuffle-without-repeat
│   └── ui/
│       ├── mod.rs      top-level draw; layout; focus-driven border styling
│       ├── calendar.rs calendar widget
│       ├── editor.rs   editor widget (renders buffer + header + placeholder + cursor)
│       ├── markdown.rs per-line tokenizer → Vec<Span>
│       ├── status.rs   status line (persistent + transient + error banner)
│       ├── cmdline.rs  command bar widget
│       └── messages.rs :messages modal list
└── tests/
    ├── roundtrip.rs    parse → render → parse stability
    ├── git_history.rs  temp-repo integration tests for rebuild_history
    └── fixtures/       sample journal files (minimal, typical, malformed)
```

---

## 3. Core types

```rust
// journal.rs
pub struct Entry {
    pub date: NaiveDate,
    pub body: String,            // trimmed of surrounding blank lines; preserves internal structure
}
pub struct Journal {
    pub path: PathBuf,
    pub entries: BTreeMap<NaiveDate, Entry>,
    pub mtime: Option<SystemTime>,
}

// buffers.rs
pub struct Buffer {
    pub lines: Vec<String>,      // newline-free
    pub cursor: CursorPos,       // (line, col_byte_offset)
    pub scroll: u16,             // first visible wrapped-row index
    pub dirty: bool,
    pub original: Vec<String>,   // snapshot at load/save for dirty comparison + reset
    pub prompt: Option<&'static str>, // Some(_) iff buffer was created empty from an empty date
}
pub struct CursorPos { pub line: usize, pub col: usize } // col is byte offset within the line

pub struct BufferMap {
    map: HashMap<NaiveDate, Buffer>,
    prompts: PromptQueue,
}

// app.rs
pub enum Focus { Calendar, Browse, Edit }

pub enum StatusKind { Info, Success, Warn, Error }
pub struct StatusMsg { pub kind: StatusKind, pub text: String, pub at: Instant }

pub struct App {
    pub journal: Journal,
    pub buffers: BufferMap,
    pub selected: NaiveDate,
    pub today: NaiveDate,
    pub focus: Focus,
    pub cmdline: Option<String>,         // Some iff command bar open
    pub messages: VecDeque<StatusMsg>,   // rolling history for :messages
    pub transient: Option<StatusMsg>,    // current overlay (fades after 3s)
    pub sticky_error: Option<StatusMsg>, // persistent error banner [!]
    pub git: Option<Git>,
    pub push_due: Option<Instant>,       // debounce timer
    pub should_quit: bool,
}

// git.rs
pub struct Git {
    pub work_dir: PathBuf,
}
pub struct PullOutcome { pub changed: bool, pub message: String }
```

---

## 4. Architecture

### 4.1 Event loop

```rust
// main.rs pseudo
loop {
    terminal.draw(|f| ui::draw(f, &app))?;
    if app.should_quit { break; }

    // Tick cadence: 100ms. Fine enough for fade + push debounce; cheap.
    let has_event = event::poll(Duration::from_millis(100))?;
    if has_event {
        match event::read()? {
            Event::Key(k)      => app.on_key(k),
            Event::Resize(_,_) => { /* next draw picks up new rect */ }
            _                  => {}
        }
    }
    app.tick();   // fade transient, maybe trigger debounced push
}
```

- Ratatui renders every iteration. That's fine: the draw is cheap (~submilliseconds for a handful of widgets).
- **No separate thread** for git in v1. Pull and push run synchronously on the main thread. This may briefly block the UI (tens of ms on LAN, up to a few seconds on bad networks). Documented as a known limitation; thread promotion is a clean follow-up if it becomes annoying.

### 4.2 State ownership

- `App` is the **single mutable state root**. Nothing else owns mutable state.
- **Command dispatch**: `Command::execute(&mut App)`. Commands own the transition logic; App is a passive container.
- **Key dispatch**: `App::on_key` is a giant match on `(self.focus, self.cmdline.is_some(), key)`. No Fancy Dispatcher Pattern — a flat function is the right size.
- **UI** reads `&App` and draws. UI holds no state; it is 100% derived.
- **No Arc/Mutex/channels.** Single-threaded.

### 4.3 Error handling

- `anyhow::Result<T>` everywhere. `.context("…")` at boundaries.
- `unwrap()` is banned outside `main.rs` startup and documented invariants in tests.
- **Three tiers of failure:**
  1. **Bootstrap errors** (can't read CLI args, can't find config dir, can't open journal) → print to stderr + exit non-zero before terminal raw mode is enabled. User sees a normal shell error.
  2. **Recoverable runtime errors** (push fails, pull fails, parse of a command, mtime mismatch) → push a `StatusMsg::Error` into `app.sticky_error` and `app.messages`. App continues; user sees `[!] ...`.
  3. **Panic** (programmer error, invariant violation) → panic hook restores terminal, then re-panics to print the backtrace. User's shell remains usable.

### 4.4 Terminal lifecycle

```rust
fn setup_terminal() -> Result<Terminal<CrosstermBackend<io::Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableFocusChange)?;
    Terminal::new(CrosstermBackend::new(stdout))
        .context("creating ratatui terminal")
}
fn restore_terminal() -> Result<()> {
    disable_raw_mode()?;
    execute!(io::stdout(), LeaveAlternateScreen, DisableFocusChange)?;
    Ok(())
}

fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = restore_terminal();
        default(info);
    }));
}
```

Also: a `TermGuard` RAII value in `main` whose `Drop` calls `restore_terminal()` — belt-and-braces for early returns.

Resize handling: ratatui reads the new size from crossterm on the next draw. Nothing special needed except a redraw, which happens on every loop iteration.

---

## 5. Algorithms

### 5.1 Parsing `journal.md`

Header regex (compiled once):

```
^## (?P<wd>\w+) (?P<mo>\w+) (?P<day>\d+)(?P<suf>st|nd|rd|th), (?P<yr>\d+)$
```

Line-by-line state machine:

```
state: { current: Option<NaiveDate>, body: String }
for each (line_no, line) in file.lines().enumerate():
    if header_re.match(line):
        flush(state) into entries
        date = parse_header(line, line_no)?    // returns Err with line_no on invalid
        validate weekday against chrono; Err on mismatch
        state = { current: Some(date), body: "" }
    else:
        if state.current.is_some():
            body.push_str(line); body.push('\n');
        else:
            // prologue before first header — v1 ERROR: "content before first entry header at line N"
flush(state) at EOF
```

After collection, `body` is trimmed of leading/trailing blank lines (`\n`-delimited blank runs) and stored. One `\n` between content and trailing boundary is preserved as a single trailing newline when rendered.

Errors carry `line_no` for friendly messages:

```
parse error at line 14: expected ordinal suffix (st/nd/rd/th), got "32nd"
```

### 5.2 Rendering `journal.md`

```
fn render(journal: &Journal) -> String {
    let mut out = String::new();
    // Sorted desc (BTreeMap gives asc; iter().rev()):
    for (i, entry) in journal.entries.values().rev().enumerate() {
        if i > 0 { out.push('\n'); }            // blank line between entries
        out.push_str(&format_header(entry.date));
        out.push('\n');
        out.push('\n');                          // blank line between header and body
        out.push_str(entry.body.trim_matches('\n'));
        out.push('\n');                          // body-trailing newline
    }
    out
}
```

**Roundtrip invariant**: `parse(render(parse(s))) == parse(s)`. Tested in `tests/roundtrip.rs` against `fixtures/journal_typical.md`.

### 5.3 Date header format

```rust
pub fn format_header(d: NaiveDate) -> String {
    format!("## {} {} {}{}, {}",
        weekday_name(d.weekday()),
        month_name(d.month()),
        d.day(),
        ordinal_suffix(d.day()),
        d.year()
    )
}
pub fn ordinal_suffix(day: u32) -> &'static str {
    if (11..=13).contains(&(day % 100)) { "th" }
    else { match day % 10 { 1 => "st", 2 => "nd", 3 => "rd", _ => "th" } }
}
```

Unit-tested across days 1..=31 and special cases 11, 12, 13.

### 5.4 Markdown tokenizer

Per-line, ordered matching. No multi-line state.

**Line-prefix rules** (first match wins, consumes prefix, rest goes through inline):

| Prefix regex | Token |
|---|---|
| `^(#{1,3}) ` | Heading (level 1/2/3) — entire line styled bold; `#` sigils accent-colored |
| `^> ` | Blockquote — styled muted; `>` accent |
| `^(\s*)([-*]) ` | Bullet — marker accent, rest inline-parsed |
| `^(\s*)(\d+\.) ` | Numbered list — marker accent, rest inline-parsed |
| `^---+$` or `^===+$` | HR — full dim line rule |
| _else_ | Paragraph — rest inline-parsed |

**Inline matching** (scan the remaining line left-to-right, try each in this order at each position):

1. ` `` ` → span to next `` ` `` — code style
2. `**...**` → bold
3. `~~...~~` → strikethrough
4. `*...*` or `_..._` → italic (only if the `*` is not preceded/followed by a non-space: the simple heuristic)
5. `[label](url)` → link (label styled underline+accent; url dim)

Unclosed markers render as literal characters. We implement this as: for each inline rule, its regex requires a closer; if no closer, the `*`/`**`/etc. is treated as regular text.

Produces `Vec<Span<'static>>` per line. For performance, regexes are `lazy_static`-ish (actually `once_cell::sync::Lazy`). We use `regex::Regex`.

**Test**: `markdown::tests::tokenize_*` — each rule has a golden set of (input, expected-span-shapes).

### 5.5 Calendar layout

Fixed calendar pane width: 32 cols (30 inside borders).

Cell: 2-char right-aligned day number + 2 spaces separator. Row: `7*2 + 6*2 = 26 chars`. Leading pad 2. Total content 28 wide, fits in 30.

```
   Su  Mo  Tu  We  Th  Fr  Sa      ← weekday header (28 chars, 2 leading pad)
                                   ← blank
    1   2   3   4   5   6   7      ← week 1
                                   ← blank
    8   9  10  11  12  13  14
                                   ← blank
   ...
```

**Grid computation:**

```rust
fn month_grid(year: i32, month: u32) -> Vec<[Option<NaiveDate>; 7]> {
    let first = NaiveDate::from_ymd_opt(year, month, 1).unwrap();
    let pad = first.weekday().num_days_from_sunday() as usize;
    let last_day = last_day_of_month(year, month);
    let mut weeks: Vec<[Option<NaiveDate>; 7]> = vec![];
    let mut week = [None; 7];
    let mut col = pad;
    for day in 1..=last_day {
        week[col] = Some(NaiveDate::from_ymd_opt(year, month, day).unwrap());
        col += 1;
        if col == 7 { weeks.push(std::mem::replace(&mut week, [None; 7])); col = 0; }
    }
    if col != 0 { weeks.push(week); }
    weeks
}
```

Rendering each cell: determine state (no entry / has saved / has dirty / today / selected), apply style, render `  D` or ` DD`.

Header nav: `‹‹   ‹   March 2026   ›   ››` centered in 28 chars. Just a `format!` with calculated padding.

### 5.6 Editor rendering

**Buffer model.** `Vec<String>` — one String per logical line. User-inserted newlines create new entries. Each line is arbitrary length.

**Soft wrap.** The editor pane has a known width `W` (inside its borders). For each logical line, we wrap to rows of ≤ `W` visible columns at word boundaries (fallback: hard-break at W if a single word exceeds W).

We use `unicode-width::UnicodeWidthStr` to count columns correctly for variable-width characters. Tab (`\t`) is expanded to the next multiple of 4 columns at render time (in-buffer it stays `\t`).

**Cursor math** is the trickiest part. We store `(line_idx, byte_col)` in the buffer. At render time we need `(screen_row, screen_col)` after wrap + scroll. Algorithm:

```rust
// Compute wrapped rows for each logical line, remembering where the cursor lands.
// Returns: Vec<Vec<Span>> of visual rows, plus (cursor_row, cursor_col) in that layout.
fn layout(lines: &[String], cursor: CursorPos, width: u16) -> LaidOut;
```

Each logical line produces 1+ visual rows. We track wrap-break byte offsets, then map `cursor.col` to a visual row within its logical line and a column within that row.

**Scroll.** `Buffer.scroll: u16` is the index of the first visible visual row. On cursor move, if cursor visual row < scroll → scroll = cursor row; if ≥ scroll+pane_height → scroll = cursor row - pane_height + 1.

**Rendering order** (per visual row shown):

1. Markdown-tokenize the **logical line** this visual row belongs to → `Vec<Span>` for the full logical line.
2. Slice spans by the wrap break points to extract the range covering this visual row.
3. If this is the top visual row (cursor_row == 0 and buffer empty and `buffer.prompt.is_some()`), instead render the placeholder as a single dim-italic span.
4. Emit to the target row in the editor rect.

After rendering all rows, call `frame.set_cursor(editor_rect.x + cursor_col, editor_rect.y + cursor_row - scroll)` — but only if focus is Browse or Edit. In Browse we show the cursor; in Edit, same.

**Header line.** The first row of the editor pane is the styled `## <date>` header, non-editable. The buffer's visual rendering starts below it. The header is **not part of the buffer** and has its own row in the layout.

### 5.7 Git history rebuild

Invoked on every `:w` that results in dirty buffers being flushed. Called by `git::rebuild_history(entries: &[Entry])` after journal.md has been written.

**Assumption:** the repo's root commit is journaltui-managed (i.e. the `init` commit, or whatever root the user began with before any entries). We **replace everything between root and HEAD** with our canonical entry commits.

**Algorithm:**

```
1. root_sha = git rev-list --max-parents=0 HEAD | head -1
   // If multiple roots exist, we pick the first — document this as "don't do that."
2. staging = refs/journaltui/staging
3. git update-ref <staging> <root_sha>                  // staging branch at root
4. Save current branch name: current = git symbolic-ref --short HEAD
5. git checkout --detach <root_sha>                     // detach to avoid dirty-tree issues
6. git read-tree --empty                                // clear the index
7. For each entry in ascending date order:
   a. Compute cumulative journal.md for entries up to and including this one.
   b. Write journal.md (atomic tmp+rename).
   c. git add journal.md
   d. new_tree = git write-tree
   e. Previous: parent_sha. First iteration: parent = root_sha.
   f. new_sha = git commit-tree <new_tree> -p <parent_sha> -m "YYYY-MM-DD"
   g. parent_sha = new_sha
   h. git update-ref <staging> <new_sha>
8. git checkout <current>                               // back to main (or whatever)
9. git update-ref refs/heads/<current> <final_sha>      // atomic swap
10. git update-ref -d <staging>
11. Final working tree: re-checkout journal.md from main so it matches.
    (Or: since step 7b already wrote the final version, and the final commit's tree
     reflects it, a `git checkout journal.md` confirms.)
```

**Why `commit-tree`/`write-tree` instead of `commit`:** bypasses working-tree/index gymnastics. Pure plumbing = fast, deterministic, scriptable. We never dirty the user's working tree unpredictably.

**Author/committer identity:** inherits from the user's git config (we do no `--author` override). Commit timestamps: current time for all regenerated commits. That's fine — the **message** carries the semantic date; the committer date is just "when journaltui wrote this."

**Atomicity.** If any step fails mid-rebuild, we abort and report the error. The main branch was untouched until step 9, so the repo is still valid. The staging ref may dangle; cleanup on next successful rebuild. We can also do `git update-ref -d <staging>` in a `finally`-equivalent.

**Empty journal.** If `entries` is empty: reset main to root commit (no entry commits). Straightforward.

**Non-journaltui-managed repo.** If the root commit message doesn't match our expectations (not `init`, and `HEAD` has commits that aren't `YYYY-MM-DD`), we still rebuild. User's prior non-entry commits get rewritten away. This is a documented "don't mix" behavior.

### 5.8 Push debouncer

```rust
// In App
pub fn on_save(&mut self) {
    // ... flush, write, rebuild_history ...
    self.push_due = Some(Instant::now() + Duration::from_secs(3));
}
pub fn tick(&mut self) {
    if let Some(t) = self.push_due {
        if Instant::now() >= t {
            self.push_due = None;
            self.try_push();   // synchronous
        }
    }
    // also fade transient messages, etc.
}
```

`:wq` path: call `self.on_save()` then force-fire any pending push synchronously before exiting.

### 5.9 Command parsing & execution

```rust
pub enum Cmd {
    Write { bang: bool },
    Quit { bang: bool },
    WriteQuit,
    Push, Pull,
    Today,
    Date(NaiveDate),
    Reload { bang: bool },
    Messages,
    Help,
}
pub fn parse(input: &str) -> Result<Cmd> {
    let s = input.trim_start_matches(':').trim();
    let (cmd, rest) = s.split_once(' ').map(|(c,r)| (c, r.trim())).unwrap_or((s, ""));
    match cmd {
        "w"         => Ok(Cmd::Write { bang: false }),
        "w!"        => Ok(Cmd::Write { bang: true }),
        "q"         => Ok(Cmd::Quit  { bang: false }),
        "q!"        => Ok(Cmd::Quit  { bang: true }),
        "wq"        => Ok(Cmd::WriteQuit),
        "push"      => Ok(Cmd::Push),
        "pull"      => Ok(Cmd::Pull),
        "today"     => Ok(Cmd::Today),
        "date"      => Ok(Cmd::Date(NaiveDate::parse_from_str(rest, "%Y-%m-%d")
                             .context("usage: :date YYYY-MM-DD")?)),
        "reload"    => Ok(Cmd::Reload { bang: false }),
        "reload!"   => Ok(Cmd::Reload { bang: true }),
        "messages"  => Ok(Cmd::Messages),
        "help"      => Ok(Cmd::Help),
        _           => bail!("unknown command: :{}", cmd),
    }
}
pub fn execute(cmd: Cmd, app: &mut App) -> Result<()> { /* big match */ }
```

Unit-tested per variant.

---

## 6. Subprocess design (git)

```rust
pub struct Git { pub work_dir: PathBuf }

impl Git {
    pub fn is_repo(&self) -> bool {
        self.run(&["rev-parse", "--is-inside-work-tree"])
            .map(|o| o.status.success()).unwrap_or(false)
    }
    fn run(&self, args: &[&str]) -> io::Result<Output> {
        Command::new("git").current_dir(&self.work_dir).args(args).output()
    }
    fn run_ok(&self, args: &[&str]) -> Result<String> {
        let o = self.run(args)?;
        if !o.status.success() {
            bail!("git {}: {}", args.join(" "),
                  String::from_utf8_lossy(&o.stderr).trim());
        }
        Ok(String::from_utf8(o.stdout)?.trim().to_string())
    }
    // ... init, pull, push_force_with_lease, rebuild_history, etc.
}
```

- Stdin: inherit. Stdout/stderr: capture for parsing (except for interactive auth prompts — if SSH key is password-protected and agent isn't running, `git` will prompt on stderr; this is a v1 rough edge).
- All invocations use `current_dir(work_dir)` — avoids `-C` flag quirks on Windows.
- Error messages include the stderr from git, which is usually informative.

---

## 7. Cross-platform concerns

- **Line endings.** We always emit `\n`. On load, normalize: `let text = read_to_string().replace("\r\n", "\n");`. git may do its own EOL translation depending on `core.autocrlf`; we don't fight it — journal.md is UTF-8 text, git with default settings is fine.
- **Paths.** `PathBuf` throughout. Never concatenate with `/`.
- **Config dir.** `dirs::config_dir()` resolves to `~/.config` (Linux/WSL), `~/Library/Application Support` (macOS), `%APPDATA%` (Windows).
- **Default journal path.** `dirs::home_dir().join("journal").join("journal.md")`.
- **Git on Windows.** Git for Windows ships `git.exe`; `Command::new("git")` finds it via PATH. No special handling.
- **Terminal.** Crossterm handles Win/Mac/Linux. `Ctrl-C` (SIGINT) is captured as a `Key` event in raw mode — we treat it as `:q`.
- **Unicode width.** `unicode-width` crate for column math. Handles CJK (2-cols), zero-width joiners, combining marks. v1 does not handle emoji-with-modifiers perfectly; acceptable.
- **WSL mtime.** On NTFS-backed paths (e.g. `/mnt/c/...`), mtime resolution is ~1s. Our mtime check tolerates equality; false-negatives on sub-second edits are not a concern for a human-speed journal.

---

## 8. Testing strategy

### Unit tests (`#[cfg(test)]` in-module)

- `journal::parse_header` — valid headers (every month, 1..=31 with suffixes), invalid (bad month name, missing suffix, non-existent date Feb 30, weekday mismatch).
- `journal::ordinal_suffix` — 1..=31, plus 11/12/13, 111/112/113 (if we ever support >3 digit days, ha).
- `journal::format_header` — roundtrip every date in a representative year.
- `ui::markdown::tokenize` — per-rule goldens.
- `commands::parse` — each variant; unknown; malformed date.
- `prompts::PromptQueue::next` — shuffled; never repeats until exhausted.

### Integration tests (`tests/`)

- **`roundtrip.rs`** — parse(render(parse(typical.md))) == parse(typical.md). Use fixture `fixtures/journal_typical.md` (a reduced version of the user's real file, committed to the repo).
- **`git_history.rs`** — in a `tempdir`, run our init logic, simulate entry saves, assert `git log --format=%s` matches expected ISO-date sequence in ascending order.
- **`cli_init.rs`** — run `init` against a temp dir; assert files + git state.

### Manual verification

Each phase has a manual-verification checklist (in §9). We run against the user's actual `/mnt/c/Users/andy/Desktop/journal.md` (copy to a test location so we don't mutate it) to catch real-world edge cases.

### What we're *not* testing in v1

- End-to-end TUI interaction (no terminal-emulation test harness).
- Push/pull against a real remote (manual verification only).
- Concurrent-process races.

---

## 9. Phased build order

Each phase produces a runnable app doing strictly more than the previous. After each, we commit in the **journaltui project repo** (not the user's journal repo), demo if relevant, and only then proceed.

### Phase 0 — skeleton

**Scope:** compilable, runnable, exits cleanly.

**Deliverables:**
- `Cargo.toml` with dependencies.
- `src/main.rs`: terminal setup, panic hook, empty ratatui frame loop, exits on `q` or Esc.
- `src/app.rs`: stub `App` with `should_quit: bool`.
- `.gitignore` (target, Cargo.lock kept).

**Tests:** none yet.

**Manual check:** `cargo run` enters alternate screen, draws a blank frame, `q` exits, terminal is restored.

### Phase 1 — load + read-only display

**Scope:** load an existing journal.md via CLI arg and display it with a working calendar.

**Deliverables:**
- `cli.rs`: accept positional path arg; reject missing or bad paths.
- `journal.rs`: `Entry`, `Journal`, `parse`, `render` (render needed early for the roundtrip test; not wired to disk yet).
- `ui/calendar.rs`: month view with nav keys. Colors for has-entry / today / selected.
- `ui/editor.rs`: renders the selected date's body as plain text with the `## <date>` styled header on top.
- `ui/mod.rs`: two-pane layout + stubbed status line.
- `app.rs`: arrow keys for day/week nav; `PgUp/PgDn` for month; `Shift+PgUp/PgDn` for year; `Home/End`.

**Tests:**
- `journal::tests::parse_*`
- `tests/roundtrip.rs` (minimal)

**Manual check:** `journaltui <test journal>` shows the calendar, arrow-navigating through dates loads entries.

### Phase 2 — markdown highlighting

**Scope:** live styled rendering.

**Deliverables:**
- `ui/markdown.rs`: `tokenize_line(&str) -> Vec<Span<'static>>`.
- Wire into `editor.rs` rendering path (still read-only).

**Tests:** `ui::markdown::tests::*` with golden spans per rule.

**Manual check:** opening the real journal shows styled headers, bold, lists, blockquotes.

### Phase 3 — modal focus (Browse + Edit, in-memory only)

**Scope:** focus transitions + editing without persistence.

**Deliverables:**
- `Focus` enum + transitions in `app.rs`.
- `buffers.rs`: `Buffer` with cursor + scroll (no dirty tracking yet).
- Soft-wrap + cursor positioning in `editor.rs`.
- `frame.set_cursor` in Browse/Edit.
- Edit mode inserts, backspace, delete, Enter (newline), Tab.

**Tests:** `buffers::tests::cursor_motion`, `editor::tests::layout_wrap`.

**Manual check:** can navigate into a buffer, type, move cursor, newline, backspace. No save yet. Exiting loses changes.

### Phase 4 — buffer map & dirty state

**Scope:** multiple buffers, dirty tracking, visible indicators.

**Deliverables:**
- `BufferMap`: lazy-load per date.
- `Buffer::dirty` computed against `original` snapshot.
- Calendar styling for dirty dates (yellow/bold).
- Status line live count "N unsaved".

**Tests:** `buffers::tests::dirty_tracking`, `buffers::tests::preserve_across_switches`.

**Manual check:** edit dates A and B, switch between them, both retain edits, calendar shows both as dirty, status shows "2 unsaved".

### Phase 5 — command bar + no-I/O commands

**Scope:** `:` command bar, and commands that don't touch disk.

**Deliverables:**
- `ui/cmdline.rs`.
- `commands.rs`: parse + execute.
- Key plumbing for `:`, Enter, Esc inside cmdline.
- Esc precedence layered dismiss.
- Implement now: `:today`, `:date`, `:help`, `:q`, `:q!`, `:messages`.
- `Ctrl-S` = `:w` (no-op target until phase 6).
- `Ctrl-C` = `:q`.

**Tests:** `commands::tests::parse_*`.

**Manual check:** `:today` jumps to today, `:date 2026-03-31` jumps, `:q` with dirty shows refuse message, `:q!` quits.

### Phase 6 — save (no git)

**Scope:** persistent writes.

**Deliverables:**
- `journal.rs::Journal::save(&mut self) -> Result<()>`: atomic tmp+rename+fsync.
- `commands::Cmd::Write` flushes dirty buffers into `Journal.entries`, calls save.
- mtime tracking on load and save.
- `:w!` bypass.
- `:reload` / `:reload!`.
- Empty-buffer save removes the entry.
- `:wq` pipeline (save + quit).

**Tests:** `tests/save_roundtrip.rs` — write a file, edit, save, re-read, assert equal.

**Manual check:** edit, `:w`, quit, re-open, see persisted changes. Touch the file externally while running, try `:w`, see the mtime guard fire.

### Phase 7 — git integration

**Scope:** pull on startup, rebuild history on save, debounced push, `:push`/`:pull`.

**Deliverables:**
- `git.rs`: `Git::is_repo`, `init`, `pull`, `push_force_with_lease`, `rebuild_history` (the full §5.7 algorithm).
- App: `Git` optional; wired into `on_save` and startup.
- `push_due` debounce; `tick()` triggers push; `:wq` flushes pending.
- Status line: sync status (`synced HH:MM`, `pushing…`, `offline`).

**Tests:** `tests/git_history.rs` — tempdir, init, simulate adds, assert log order. Also: add-then-edit-old-entry, assert history rebuilt cleanly.

**Manual check:** init a test repo with remote, do saves, observe `git log` chronological. Force offline (unplug wifi), save, see "offline" state. Go online, observe push catches up.

### Phase 8 — `init` subcommand

**Scope:** CLI-level init.

**Deliverables:**
- `cli.rs`: detect `init <dir>`.
- Create dir, `journal.md`, `.gitignore`.
- `git init`, stage, initial commit `init`.
- Exit cleanly with message; don't launch TUI.
- Pre-check: dir exists non-empty → error.

**Tests:** `tests/cli_init.rs`.

**Manual check:** `journaltui init /tmp/newjournal` produces a working repo. `journaltui /tmp/newjournal/journal.md` opens it. Trying to init into a non-empty dir errors cleanly.

### Phase 9 — config & bare invocation

**Scope:** config file, last-used path, default path.

**Deliverables:**
- `config.rs`: read/write `config.toml` (atomic).
- On successful open, update `last_path`.
- Bare `journaltui`: last_path → default → error.

**Tests:** `config::tests::roundtrip`, `tests/cli_bare.rs`.

**Manual check:** `init`, then bare `journaltui` opens the same journal.

### Phase 10 — empty-state prompts

**Scope:** inspirational placeholder text.

**Deliverables:**
- `prompts.rs`: hardcoded `PROMPTS: [&str; 36]` + `PromptQueue` (shuffle-without-repeat).
- `BufferMap::get_or_create_empty` attaches a prompt.
- Editor renders prompt as dim+italic when buffer empty; cleared on first keystroke.

**Tests:** `prompts::tests::queue_no_repeats_until_exhausted`.

**Manual check:** `i` on an empty date shows a prompt; typing clears it; navigating away and back to that still-empty date shows a (possibly different) prompt.

### Phase 11 — notifications & polish

**Scope:** transient overlays, persistent errors, `:messages`, last-mile polish.

**Deliverables:**
- `ui/status.rs`: persistent + transient-fade (using `tick()`).
- Colored variants (green/yellow/red).
- `[!]` persistent errors.
- `ui/messages.rs`: modal list.
- Cleanup: verify panic restores terminal, verify all commands emit sensible status, verify `:help` content.

**Tests:** none new; manual verification heavy.

**Manual check:** full exercise of every key binding and command from `SPEC.md`.

---

## 10. Risks & mitigations

| Risk | Likelihood | Mitigation |
|---|---|---|
| Git history rebuild leaves repo corrupt mid-rebuild | Low | Stage on a separate ref (`refs/journaltui/staging`), swap `main` atomically via `update-ref` only after full build. Plumbing (`write-tree`/`commit-tree`) avoids dirty working tree. |
| Push blocks UI on bad network | Medium | v1 synchronous; tolerable for LAN. Follow-up: move to a background thread with channel, show `pushing…` state. |
| mtime resolution coarse on FAT/NTFS | Low (WSL only) | Equality check tolerates; if it misfires, user runs `:reload` manually. Content-hash fallback is a v2 option. |
| Parse/render drift breaks roundtrip | Medium if we're sloppy | `tests/roundtrip.rs` against real-journal fixture, run every phase 1+. |
| Panic leaves terminal in raw mode | High-ish without the hook | Panic hook installed in Phase 0. `TermGuard` Drop backup. |
| Cursor+wrap math bugs | High | Dedicated `editor::tests::layout_*` with explicit goldens; cursor unit tests separate from render. |
| Markdown tokenizer mis-parses ambiguous inline (e.g. `*emphasis*` mid-word) | Medium | Greedy regex with closer-required; unclosed → literal. Tests cover ambiguity. |
| SSH auth prompts on push break raw-mode TUI | Medium on first push | Document: use `ssh-agent` or passwordless key. V2: detect auth errors and show a friendly hint. |
| User's existing repo has non-entry commits between root and HEAD | Low | Rebuild rewrites everything after root. Document "don't mix." |
| Large journal files slow to re-render history each save | Low | Even 10 years × 365 entries × a few KB each is tiny; `commit-tree` is microseconds. If it bites, incremental rebuild is a v2 option. |

---

## 11. Execution approach

- Walk phases **in order**. Don't stub phase-N+1 during phase-N.
- After each phase: commit in the journaltui project; demo to user if the phase is user-visible.
- If a risk materializes, **stop and reassess**. Don't plow through.
- Track progress as tasks and mark completion phase-by-phase.
- Any deviation from `SPEC.md` is a conversation, not a silent decision.
