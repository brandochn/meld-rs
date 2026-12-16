# Manual GUI checklist — issue #62 (directory comparison)

Verifies the fixes for the defects reported in
[#62](https://github.com/brandochn/meld-rs/issues/62).

Run against the fixtures:

```bash
cargo run -- tests/fixtures/issue62/dir_a tests/fixtures/issue62/dir_b
```

On Windows use `./scripts/run.ps1 tests/fixtures/issue62/dir_a tests/fixtures/issue62/dir_b`.

Fixtures: `same.txt` (identical), `modified.txt`, `only_left.txt` (`New`),
`only_right.txt` (`Missing`), and `sub/changed.txt` (nested change).

## 1. State filters

- [ ] `New` shows/hides `only_left.txt`.
- [ ] `Modified` shows/hides `modified.txt` and `sub/changed.txt`.
- [ ] `Missing` shows/hides `only_right.txt`.
- [ ] `Same` shows/hides `same.txt` (and other identical rows).
- [ ] `Refresh`, `Expand All` and `Collapse All` still work.

## 2. Per-pane values and dates

- [ ] Left and right panes show different size/mtime for `modified.txt`.
- [ ] The absent side is blank for `New`/`Missing` rows.
- [ ] `Modified` values look like `YYYY-MM-DD HH:MM`, not epoch seconds.

## 3. Colours

- [ ] Light theme: `New` green, `Modified` blue, `Missing`/`Error` red; `Same`
      uses the default text colour.
- [ ] Dark theme: same mapping with readable contrast.
- [ ] Changing Interface Style in Preferences recolours the rows without a
      rescan.

## 4. Auto-expansion

- [ ] `sub/` is expanded automatically because `changed.txt` differs.
- [ ] Folders without changes are not expanded.
- [ ] Manual Expand/Collapse still work after toggling filters.

## 5. Open a file comparison

- [ ] Double-click `modified.txt` opens a 2-pane file comparison (left/right).
- [ ] Double-click `only_left.txt` opens the file in the left pane with the
      right pane blank.
- [ ] Double-click `only_right.txt` opens the file in the right pane with the
      left pane blank.
- [ ] Double-click a folder does not open a new tab.
- [ ] Open and close the directory tab ~10 times: memory stays stable (no
      `Rc` cycle between `pages`, `DirDiff` and the callback).

## 5b. Swap panes with one-sided files

- [ ] In the directory comparison, swap panes: `only_left.txt` becomes
      `Missing` on the right and `only_right.txt` becomes `New` on the left
      (not `Modified`).
- [ ] In a one-sided file comparison, `Swap Left and Right Panes` moves the
      file to the other pane (blank pane stays blank); repeated swaps work.
- [ ] Editing either pane still shows the unsaved-edits warning and refuses
      to swap.
- [ ] Repeat opening/closing one-sided comparisons and swapping ~10 times:
      memory stays stable and no stale monitors/pane state remain.

## 6. Label

- [ ] The identical-state checkbox reads `Same`.

## 7. Automated checks

- `cargo fmt --check` — pass
- `cargo clippy --all-targets` — no new warnings/errors (GTK `TreeView`
  deprecations are pre-existing)
- `cargo test --no-default-features` — pass
- `cargo test` — pass
- `cargo run --manifest-path tools/extract-msgids/Cargo.toml -- --check` — pass
- `cargo test --no-default-features --test i18n_verification` — pass
- `./scripts/update-po.sh --check` — pass

## 8. Output

Record pass/fail, theme, and pane count here (interactive GUI run required).
