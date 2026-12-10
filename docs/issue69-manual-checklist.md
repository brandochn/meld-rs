# Manual GUI checklist — issue #69 (directory comparison states)

Verifies the fixes for
[#69](https://github.com/brandochn/meld-rs/issues/69).

Run against the existing fixtures:

```bash
cargo run -- tests/fixtures/issue62/dir_a tests/fixtures/issue62/dir_b
```

On Windows use
`./scripts/run.ps1 tests/fixtures/issue62/dir_a tests/fixtures/issue62/dir_b`.

For the original reproduction, compare two checkouts of this repository at
`9315ba3c` and `79fa5e9e`; `docs/architecture.md` has identical content but
different mtimes.

## 1. Equal content with different timestamps

- [ ] With default deep comparison, `docs/architecture.md` (or any identical
      file whose mtimes differ) is **Same**, not Modified.
- [ ] Opening that file shows "Files are identical".
- [ ] A genuinely modified file is still **Modified**.
- [ ] A file present on only one side is still **New** / **Missing**.

## 2. Comparison settings

- [ ] Preferences → Folder Comparison → "Compare files based only on size and
      timestamp" + "Ignore timestamp": same-size files are **Same**.
- [ ] Turning shallow comparison off and pressing Refresh re-compares contents.
- [ ] Changing a relevant folder setting and closing Preferences rescans once;
      changing unrelated settings (e.g. interface style) does not rescan.

## 3. Filters and auto-collapse

- [ ] With only **Same** enabled, directories are not misleadingly expanded;
      identical files are shown and changed files are hidden.
- [ ] A directory with a visible change expands automatically.
- [ ] A directory whose only changes are filtered out is collapsed/pruned and
      does not auto-expand.
- [ ] Recursive rule holds: a sub-directory alone does not keep an otherwise
      empty parent visible (files count, directories do not).
- [ ] Manual Expand All / Collapse All still work after toggling filters.

## 4. Strikethrough on the absent pane

- [ ] A file present only on the left (`New`) is struck through on the right
      pane and normal on the left.
- [ ] A file present only on the right (`Missing`) is struck through on the left
      pane.
- [ ] Directories are never struck through.
- [ ] Modified/Same files are never struck through.

## 5. Errors

- [ ] A file that cannot be read appears as **Error** while the Modified filter
      is active, instead of disappearing.
- [ ] Error rows still use the red colour.

## 6. Performance sanity (manual)

- [ ] Comparing two checkouts of this repository finishes in reasonable time.
- [ ] Memory stays bounded while scanning large equal-size files.

## 7. Automated checks

- `cargo fmt --check` — pass
- `cargo clippy --all-targets` — no new warnings/errors from this change
  (pre-existing GTK `TreeView` deprecations and unrelated warnings remain)
- `cargo test --no-default-features` — pass
- `cargo test` — pass
- `cargo test --no-default-features --test i18n_verification` — only if
  translatable strings changed (they did not)
- `./scripts/update-po.sh --check` — only if translatable strings changed

## 8. Output

Record pass/fail, theme, pane count, and platform here (interactive GUI run
required).
