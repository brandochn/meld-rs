# Translation catalogs

These gettext `.po` catalogs are taken from the reference **GNOME Meld** project
and vendored here so that meld-rs can ship the same set of UI translations.

- Upstream: <https://gitlab.gnome.org/GNOME/meld> (`po/` directory)
- License: GPL-2.0-or-later (same as meld-rs) — see the repository `LICENSE`.
- `LINGUAS` lists the 50 supported languages; `*.po` are the per-language
  catalogs (translator credits are preserved in each file header).

Catalog keys are the English `msgid` strings, so translations apply to any
meld-rs user-visible string that matches Meld's wording exactly. Strings unique
to meld-rs fall back to English until a translation exists.

Compiled `.mo` files are build artifacts and are not committed.

## Shipping the catalogs

`build.rs` compiles these catalogs with `msgfmt` into
`target/<profile>/share/locale/<lang>/LC_MESSAGES/meld-rs.mo`. At runtime the
application looks for them at `<executable dir>/share/locale` (overridable with
the `MELD_RS_LOCALEDIR` environment variable), then at `/usr/share/locale` on
Unix.

When packaging a build, the `share/locale` tree must ship next to the binary;
if it is missing, the UI silently falls back to English. `scripts/copy-dlls.ps1`
warns if the catalogs are absent from the distribution directory.

If `msgfmt` is not installed at build time, the build still succeeds with a
warning and the resulting binary is English-only.

## Maintenance: never run `msgmerge` on these catalogs

These catalogs are treated as **read-only, vendored upstream data**. They must
not be regenerated or merged against a meld-rs-generated template with
`msgmerge --update`: a POT that only covers meld-rs marks the bulk of Meld's
entries obsolete (measured on `de.po`: 544 translated → 6, with 660 entries
obsoleted). Obsolete entries are omitted from the compiled `.mo`, so this
silently removes most translations.

### Generating the template

`po/meld-rs.pot` is generated from `src/` by the in-repo extractor
`tools/extract-msgids` (a small `proc-macro2` binary; no AGPL tooling):

```bash
cargo run --manifest-path tools/extract-msgids/Cargo.toml -- --output po/meld-rs.pot
cargo run --manifest-path tools/extract-msgids/Cargo.toml -- --check
```

The extractor collects every `tr!("literal")` and the fixed strings declared in
`tools/extract-msgids/config.toml` (helper arguments, column labels, enum
labels). `--check` compares msgids and header with the committed POT and ignores
`#:` location lines, so moving code does not invalidate the template.

### Updating the catalogs (opt-in)

`scripts/update-po.sh` adds new msgids with `msgcat --use-first` (a union that
keeps every existing translation) and sorts the catalogs; it refuses to write a
catalog whose translated count drops:

```bash
scripts/update-po.sh            # dry-run (default)
scripts/update-po.sh --check    # same as default
scripts/update-po.sh --write    # apply to po/*.po
```

`--po-dir DIR` operates on a copy. The vendored catalogs are not modified by
this repository's build or tests; the script is run deliberately when new
meld-rs strings are to be handed to translators. CI validates the workflow on a
temporary copy.

Alternatively, a separate catalog domain could hold meld-rs-only strings and be
added to the runtime lookup as a fallback behind the Meld domain.

## Desktop entry

The desktop entry is generated from `resources/org.gnome.meld-rs.desktop.in`
with `msgfmt --desktop` and the catalogs in this directory:

```bash
mkdir -p target/debug/share/applications
msgfmt --desktop \
  --template=resources/org.gnome.meld-rs.desktop.in \
  -d po \
  -o target/debug/share/applications/org.gnome.meld-rs.desktop
```

`build.rs` runs this automatically into
`target/<profile>/share/applications/`. The template uses plain keys only
(`Name`, `GenericName`, `Comment`, `Keywords`); `_`-prefixed keys are not part
of the Desktop Entry Specification and are dropped by `msgfmt`. `Name=Meld-rs`
is intentionally left untranslated because no catalog contains that msgid. If
`msgfmt` is unavailable, the English template is installed unchanged.
