# Manual GUI checklist — issue #70 (filename filters in directory comparisons)

Verifies the fixes for
[#70](https://github.com/brandochn/meld-rs/issues/70).

Semantics: an **enabled** filename filter *excludes* matching names. With the
default settings, the "Version Control", "Backups", "Binaries" and
"OS-Specific Metadata" filters are enabled, so those entries are hidden.

## Setup

Create two folder trees (or compare one against a copy) containing:

```
.git/            (a directory)
.svn/            (a directory)
CVS              (a directory)
x.orig
y.bak
normal.txt
```

Run the comparison:

```bash
cargo run -- <left-dir> <right-dir>
```

On Windows use `./scripts/run.ps1 <left-dir> <right-dir>`.

## 1. Defaults are applied

- [ ] With default settings, `.git`, `.svn`, `CVS`, `x.orig` and `y.bak` are
      **hidden**.
- [ ] `normal.txt` is still visible.
- [ ] A directory that is only present on one side but matches a filter is
      hidden, not shown as **New** / **Missing**.

## 2. Toggle from Preferences

- [ ] Preferences → Filters → disable "Version Control" → close → the
      comparison rescans and `.git`, `.svn`, `CVS` appear.
- [ ] Re-enable it → they disappear again.
- [ ] Re-enable/disable leaves unrelated files untouched.

## 3. Toggle from the header "File Filters" button

- [ ] A folder comparison shows the **File Filters** button in the header.
- [ ] Clicking it opens a popover with one checkbox per filename filter.
- [ ] Toggling "Version Control" there has the same effect as in Preferences
      (rescan; `.git` shown/hidden accordingly).
- [ ] The popover reflects changes made in Preferences when reopened.

## 4. Disable everything restores the old behaviour

- [ ] Disabling every filename filter shows all entries, including `.git`,
      `.svn`, `CVS`, `x.orig`, `y.bak` (as before this fix).

## 5. Interaction with state filters

- [ ] The New / Modified / Missing / Same toolbars still behave as before.
- [ ] A directory whose only children are filtered out does not leave an orphan
      row; enabling **Same** does not resurrect fully filtered directories.
- [ ] Manual Expand All / Collapse All still work.

## 6. Patterns

- [ ] Brace patterns work: disabling only "Version Control" keeps `x.orig` /
      `y.bak` hidden while "Backups" stays enabled.
- [ ] Space-separated globs in one filter (e.g. `.git .svn CVS`) all apply.
- [ ] Matching is case-sensitive (`CVS` does not hide `cvs`).

## 7. Automated checks

- `cargo fmt --check` — pass
- `cargo clippy --all-targets` — no new warnings/errors from this change
  (pre-existing GTK `TreeView` deprecations and unrelated warnings remain)
- `cargo test --no-default-features` — pass
- `cargo test` — pass
- `cargo test --no-default-features --test i18n_verification` — pass (no new
  translatable strings; "File Filters" already existed)

## 8. Output

Record pass/fail, theme, pane count, and platform here (interactive GUI run
required).
