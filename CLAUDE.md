# quadpad: rules for workers

quadpad is a Notepad-style editor on quadraui and the quadraui editor crates. Its
first job is to exercise those crates, so a gap in them is the main finding, not a
problem to route around.

## The quadraui rule (overrides everything else)

- **Never work around a quadraui or editor-crate gap.** If you need something they
  lack, stop. File an issue on `JDonaghy/quadraui` (self-contained: what is
  missing, the API you expected, a failing test if you can write one), say so in
  your final message, and do not implement the feature locally. The coordinator
  queues the quadraui issue and unblocks yours when it merges.
- **Never edit `~/src/quadraui`.** Read it for API shape, nothing more.
- **No per-backend code.** Platform binaries are a few lines of wiring that hand
  the app to quadraui's runner. All behaviour lives in `quadpad-core`.
- **quadraui comes from one git revision**, set once in `[workspace.dependencies]`
  for every quadraui crate together (`quadraui`, `quadraui-edit`, `quadraui-vim`,
  `quadraui-text`, `quadraui-editor`). Never mix revisions, and never bump the pin
  unless your issue says to. The pin moves to crates.io versions at MVP.

## Scope: what quadpad is

- Windows Notepad's editing capabilities, as a baseline: undo/redo, cut/copy/paste,
  select all, find, replace, go to line, word wrap, zoom, font choice, insert
  date/time. Exceeding that is welcome. Print is out.
- Multiple tabs and VS Code-style split editor groups with tab dragging.
- Side-by-side markdown preview in the same window.
- VS Code-style keybindings by default (the common set only), Vim mode as a setting.
  The Vim mode target is to pass the same Neovim-recorded corpus as vimcode for the
  features it exposes. That corpus belongs to `quadraui-vim`. Do not copy it here.
- **Not an IDE, and not folder-aware.** No file tree, no project concept, no
  terminal, no language servers.
- **No terminal UI binary.** Headless `TuiDriver` tests are fine and encouraged.

## Behaviour that is decided

- **Persistence.** Every buffer is saved shortly after each edit (a short delay is
  fine). Each buffer's text is stored in its own file, separate from the layout
  index, so a damaged index loses layout but never text. Writes are atomic
  (write a temp file, then rename). The store carries a format version from day one.
  Restored state is text, tab order, tab groups and splits, cursor and scroll.
  Undo history is not restored.
- **Where state lives.** The per-user data directory from quadraui's app paths.
  Settings are a small file in the same place. A settings form is after MVP.
- **Close versus quit.** Closing a tab asks whether to save. Declining discards a
  scratchpad permanently. Closing the window, or quitting, never asks and never
  discards: buffers come back next launch.
- **Files.** `quadpad file.txt` adds the file to the open buffers. When the window
  regains focus, a file-backed buffer whose file changed on disk reloads if the
  buffer is unmodified, and warns if it has unsaved edits. A buffer with unsaved
  edits is never overwritten on restore. A file that was deleted or moved stays as
  an editable tab marked missing.
- **Single instance.** A second launch hands its arguments to the running instance
  over a local socket or pipe and exits. If quadraui lacks an API for this, file it.
- **Line endings.** New buffers default to CRLF on Windows and LF elsewhere. Enter
  inserts the buffer's own ending. Save keeps each line's original ending, and a
  buffer with several endings shows "Mixed". The status bar shows the active
  buffer's ending and lets the user convert it.
- **Encoding.** Match Notepad: UTF-8 without BOM by default, BOM preserved if the
  file had one, UTF-16 LE/BE detected from its BOM. Anything else is treated as
  UTF-8. A file with NUL bytes or otherwise binary content is refused with a clear
  message. A file that fails to decode shows a clear message and is not opened.

## Architecture

- **`quadpad-core` holds everything** that is not platform wiring. It is
  backend-neutral and owns all state. Platform binaries (added by issues) stay thin.
- Paint through quadraui's screen layout and widgets. Do not build widgets here.
  If one is missing, that is a quadraui issue.
- Core logic gets unit tests that need no display.

## Testing

- **A black-box test drives the running app and asserts on what it renders.** Write
  it once, generic over `quadraui::testing::ConformanceDriver`, and run it against
  both `TuiDriver` and `GtkDriver`. Locate things with `click_text` / `type_text` /
  `press_named` and assert with `screen_has`. Never use literal `click(x, y)`
  coordinates, because cells and pixels are different units.
- A `TuiDriver`-only test is fine when the behaviour genuinely cannot run on GTK
  yet. Say which, in the test's doc comment.
- For a bug fix, commit the failing test first as its own commit, run it and see it
  fail, then commit the fix.
- macOS and Windows are assumed to work if the Linux headless suites pass. A
  platform-only failure is a quadraui bug, so file it there.
- Every test passes with no `DISPLAY` set.

## Process

- Branch off `develop` (`issue-{n}-{short-description}`). Never commit to `develop`
  or push to `main`. PRs target `develop` and say "Closes #N". `main` is
  release-only and moves by a `develop` to `main` PR.
- Before you finish, run `cargo fmt --all`, `cargo clippy --workspace --all-targets
  -- -D warnings`, and the tests you touched. CI also builds on macOS and Windows.
- Comments describe the code as it is. No issue numbers, no history ("used to",
  "previously", "this fix"). The why of a change goes in the commit message and your
  final message.
- `gh` is on the worker deny-list. Use plain `git`.
- Commit and push before your final message, even if unfinished.
- Do not edit `README.md` or add a changelog. The coordinator owns docs.
