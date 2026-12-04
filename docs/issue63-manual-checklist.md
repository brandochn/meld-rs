# Manual GUI checklist — issue #63 (current line vs. line number)

Verifies that the text current-line background and the line-number gutter stay in
sync when "Highlight current line" is enabled.

Run against the issue #60 fixtures (they include Replace/Delete/Insert/Equal
regions):

```bash
cargo run -- tests/fixtures/issue60/a.txt tests/fixtures/issue60/b.txt
```

Enable "Highlight current line" (status bar → Display, or Preferences → Editor)
for sections 1-3.

## 1. Desync / fix (2 panes, light theme)

- [ ] Click an equal (white) line: the text line and its line-number row are
      highlighted together.
- [ ] Click another line: both backgrounds move together — the line number must
      not lag until the pointer enters the gutter.
- [ ] Click a line inside a hunk: the current-chunk tint and the current-line
      background stay consistent between text and gutter.
- [ ] Move with arrow keys / Page Up/Down: the gutter current-line background
      follows on every cursor move.
- [ ] Hover over the line-number bar: no visible "jump"/catch-up occurs (it was
      already in sync).

## 2. Dark theme

- [ ] Repeat section 1 in dark mode: the gutter and text current-line
      backgrounds match.

## 3. Both panes

- [ ] Click lines in the left pane, then the right pane: each pane's gutter
      tracks its own cursor.
- [ ] 3-pane merge (regression guard): each pane's gutter tracks its cursor; no
      panics.

## 4. Setting OFF (regression guard)

- [ ] Disable "Highlight current line": no current-line background appears in
      text or gutter, and clicking/moving does not add one.

## 5. Implementation note

Fix: `src/diff/filediff.rs` (`connect_cursor_tracking`) now queues a redraw of
the left GtkSource gutter on each `cursor-position` change when
`highlight-current-line` is enabled. This mirrors GtkSourceView's own
`gtk_source_view_queue_draw()` (view + both gutters); the upstream
`buffer_cursor_moved_cb` only redraws the view, which is why the gutter lagged
until pointer motion over the gutter forced a repaint.

Automated checks (not a substitute for the GUI checklist above):

- `cargo fmt --check` — pass
- `cargo clippy --all-targets` — pass (pre-existing warnings only)
- `cargo test --no-default-features` — pass
- `cargo test` — pass (259 lib tests + integration)

## 6. Output

Record pass/fail, theme, and pane count here (interactive GUI run required).
