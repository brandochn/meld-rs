# Manual GUI checklist — issue #80 (invisible copy arrows in the dark theme)

Verifies that the action-gutter icons between the diff panes (the
copy/replace arrows, and the delete/insert-mode icons sharing the same
button) remain legible in both themes, as requested in
[#80](https://github.com/brandochn/meld-rs/issues/80).

Run against any two differing files, for example:

```bash
cargo run -- <file-a> <file-b>
```

## Background

The gutter icons were drawn in fixed dark colours (arrow `#333333`,
delete dark red, insert dark green). On the dark theme's chunk fills
(insert `#123806`, replace `#003266`) that is roughly 1:1 contrast —
effectively invisible. The icon colour is now adjusted per chunk with
`utils::color::ensure_contrast` so the blended result reaches at least
3:1 (WCAG non-text) against the background actually painted underneath
it: the chunk fill, the current-chunk tint, or — for zero-span chunks
with no fill — the theme background showing through the transparent
gutter. Colours that already pass (the light theme) are unchanged.

## 1. Dark theme, idle

- [ ] Switch to a dark appearance (preferences → Interface Style, or the
      system dark theme).
- [ ] Every changed chunk shows its copy arrow in the gutter between the
      panes, pointing toward the other side, in both gutters.
- [ ] Arrows on green (insert/delete) and blue (replace) chunks are
      equally legible — light icons on the dark fills.
- [ ] Clicking an arrow still copies/replaces the chunk as before.

## 2. Dark theme, hover / pressed

- [ ] Hovering a chunk's arrow brightens the icon and shows the button
      border; the border is visible on the dark fill.
- [ ] Pressing (holding the mouse button down) keeps the icon legible
      against the pressed wash.

## 3. Dark theme, Shift (delete) and Ctrl (insert) modes

- [ ] Shift: the × icon is legible on dark fills.
- [ ] Ctrl: the + icon is legible on dark fills.

## 4. Zero-span insertions

- [ ] A chunk that exists only on one side (shown as a single line in
      the gutter on the empty side) shows a legible arrow in the gutter
      on that side.

## 5. Light theme (regression)

- [ ] Arrows remain dark on the light chunk fills, as before.
- [ ] Hover/press feedback and the delete/insert mode icons look
      unchanged.

## 6. Automated checks

- `cargo fmt --check` — pass
- `cargo clippy --all-targets` — no new warnings from this change
  (pre-existing warnings remain)
- `cargo test --no-default-features` — pass
- `cargo test` — pass
- New regression tests in `src/utils/color.rs` assert ≥3:1 blended
  contrast for all three icon colours at idle/hover/pressed alphas on
  every theme fill, current-chunk tint, theme background, and
  pressed-wash combination.

## 7. Output

Record pass/fail, theme, and platform here.

- 2026-12-13, Linux/X11: idle arrows verified by screenshot in both
  themes (`GTK_THEME=Adwaita:dark` and `GTK_THEME=Adwaita` runs with a
  small two-file diff). Dark: light arrows clearly visible on the dark
  blue replace fills in both gutters. Light: dark arrows unchanged on
  the light fills. Hover/pressed and Shift/Ctrl mode icons are covered
  by the automated contrast tests above; a final interactive pass on
  those states is still welcome.
