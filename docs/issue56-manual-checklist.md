# Manual GUI checklist: issue #56 (horizontal scroll syncing)

CI runs `cargo test --no-default-features`, which does not compile the GTK code
(`src/diff/filediff.rs` is behind `cfg(feature = "gui")`), so the scroll behavior
must be checked by hand.

Run: `./scripts/run.ps1` (Windows) or `./scripts/run.sh` (Linux).

Use two files with lines wider than the pane and `Wrap Text = Never` (the
default). The difference can be a single long line.

## 1. Two-pane horizontal sync

- [ ] Drag the left pane's horizontal scrollbar: the right pane follows.
- [ ] Drag the right pane's horizontal scrollbar: the left pane follows.
- [ ] Shift+mouse-wheel (or a trackpad horizontal gesture) on either pane: the
      other follows.
- [ ] Character columns stay aligned when inspecting an inline difference on a
      long line.
- [ ] Zooming the font in/out keeps the panes aligned at the current offset.

## 2. Three-pane comparison (merge)

- [ ] Scroll horizontally on any pane: the other two follow.
- [ ] No flicker / oscillation between panes while dragging.
- [ ] A pane whose content is narrower than the viewport stays at its left edge
      while the others scroll (expected: raw value copy, upstream parity).

## 3. Lock Scrolling toggle

- [ ] Enable "Lock Scrolling" (View menu / gear menu): horizontal scrolling no
      longer propagates between panes.
- [ ] While locked, vertical scrolling also no longer propagates (consistency
      fix).
- [ ] Disable "Lock Scrolling": both axes sync again.

## 4. Wrap mode transitions

- [ ] With `Wrap Text = Never`, scroll horizontally, then switch to `At Spaces`
      or `Anywhere`: no error and panes reset to the left edge.
- [ ] Switch back to `Never`: horizontal syncing still works.

## 5. Regressions

- [ ] Vertical sync still works (page scroll, top/bottom) with sync unlocked.
- [ ] Resize the window / pane divider to force overflow: horizontal sync works.
- [ ] No scroll feedback loop, no flicker, no `RefCell already borrowed` panic.
- [ ] Diff navigation (`Ctrl+Down`/`Ctrl+Up`) still scrolls all panes to the
      chunk.
