# Manual GUI checklist — issue #71 (directory comparison pane sync)

Verifies that the two panes of a directory comparison stay in sync, as requested in
[#71](https://github.com/brandochn/meld-rs/issues/71).

Run against the existing fixtures:

```bash
cargo run -- tests/fixtures/issue62/dir_a tests/fixtures/issue62/dir_b
```

On Windows use
`./scripts/run.ps1 tests/fixtures/issue62/dir_a tests/fixtures/issue62/dir_b`.

For horizontal overflow, use the dedicated fixture with long file names:

```bash
cargo run -- tests/fixtures/issue71/dir_a tests/fixtures/issue71/dir_b
```

Fixtures: `issue71` contains long-named files (identical, modified, one-sided), a
nested directory, and a right-only file.

## 1. Vertical scroll sync

- [ ] With a tree tall enough to overflow the viewport, scroll the left pane down:
      the right pane follows.
- [ ] Scroll the right pane down: the left pane follows.
- [ ] Scroll both panes to the bottom: they stop at the same row.
- [ ] Resize the window shorter and repeat.

## 2. Horizontal scroll sync

- [ ] Narrow the window (or resize the columns) so a horizontal scrollbar appears.
- [ ] Scroll the left pane horizontally: the right pane follows.
- [ ] Scroll the right pane horizontally: the left pane follows.
- [ ] No jitter or oscillation while dragging either scrollbar.

## 3. Expand / collapse sync

- [ ] Expand a directory row in the left pane: the same row expands on the right.
- [ ] Collapse it again in either pane: the other pane collapses it too.
- [ ] Nested directories: expanding/collapsing an inner row keeps both panes aligned.
- [ ] `nested/` in the `issue62` fixture is auto-expanded on both panes after the scan.

## 4. Expand All / Collapse All

- [ ] `Expand All` expands both panes; `Collapse All` collapses both panes.
- [ ] Pressing them repeatedly does not recurse, freeze, or desynchronise the panes.

## 5. Filters and Refresh with collapsed rows

- [ ] Manually collapse a changed directory, then toggle each state filter
      (`New`, `Modified`, `Missing`, `Same`): the panes stay consistent and do not
      recurse or panic.
- [ ] Press `Refresh` with rows collapsed: both panes rebuild consistently.
- [ ] Change a folder-related setting in Preferences and close the dialog: the rescan
      completes without a panic and both panes remain consistent.

## 6. Regression sanity

- [ ] Double-click a file row: a file comparison opens as before.
- [ ] Click and drag the overview map: the left pane scrolls and the right pane follows.
- [ ] Open and close the directory tab ~10 times: memory stays stable; no panic.
- [ ] Two-pane comparison only (the constructor still creates two panes).

## 7. Automated checks

- `cargo fmt --check` — pass
- `cargo clippy --all-targets` — no new warnings/errors from this change
  (pre-existing GTK `TreeView`/`TreeStore` deprecations remain)
- `cargo test --no-default-features` — pass
- `cargo test` — pass

## 8. Output

Record pass/fail, theme, window size, and platform here (interactive GUI run
required).
