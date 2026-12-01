# Manual GUI checklist — issue #60 (current-chunk tint)

Run against the issue #60 fixtures:

```bash
cargo run -- tests/fixtures/issue60/a.txt tests/fixtures/issue60/b.txt
```

The fixture pair contains a `Replace` (line 3), a `Delete` (line 6, A only), an
`Insert` (after the anchor, B only) and wide `Equal` regions.

## 1. Light theme, 2 panes

- [ ] Click inside the `Replace` chunk on the left: the text stays a light blue
      tint (not white), and the line-number gutter and action gutter use the
      same tint.
- [ ] Click the corresponding `Replace` chunk on the right: the same chunk is
      tinted in both panes; no extra or lingering tint appears elsewhere.
- [ ] Click the `Delete` chunk (A only): A is tinted green; B shows no tint for
      that chunk.
- [ ] Click the `Insert` chunk (B only): B is tinted green; A shows no tint.
- [ ] Click several chunks on both sides in any order: at most one chunk index
      is tinted, consistently in both panes.
- [ ] Click an `Equal` region: all tints are cleared in both panes.
- [ ] Inline token highlights inside a `Replace` chunk stay dark blue.
- [ ] Clicking inside the same chunk on the other pane does not create a second
      tinted chunk.

## 2. Dark theme, 2 panes

- [ ] Switch to a dark appearance (preferences → Interface Style or Settings):
      the current chunk shows a subtle tint (alpha 0.06), not white at 50 %.
- [ ] The line-number gutter and action gutter match the text tint.
- [ ] Toggle light/dark while a chunk is current: the tint updates in place.

## 3. Navigation

- [ ] Use next/previous diff: the destination chunk is tinted in both panes;
      the previous chunk is cleared.
- [ ] The yellow fading orientation cue still appears for ~500 ms and is not
      hidden by the tint.
- [ ] Navigate repeatedly: no accumulated tinted chunks remain.

## 4. Recompute, edits and filters

- [ ] Type in a pane: after the diff settles, no tint remains on stale lines and
      the chunk under the cursor (if any) is tinted.
- [ ] Toggle "Ignore blank lines": no stale tint remains.
- [ ] Change a text filter: no stale tint remains.
- [ ] Reload/save a file: no stale tint remains.
- [ ] Clear both panes: no tint remains.

## 5. 3-pane merge (out of scope, regression guard)

- [ ] Open a 3-way merge (`open_file_merge`): panes 0/1 behave as in 2-pane.
- [ ] Pane 2 (remote) and the 1↔2 action gutter do not gain a new tint.

## 6. Actions and existing behaviour

- [ ] Push/copy/delete actions still target the correct chunk under the cursor.
- [ ] Toolbar action sensitivity still updates on cursor/focus changes.
- [ ] The "Highlight Current Line" preference still works independently
      (on/off) and is not required for the chunk tint.
- [ ] Diff fills and inline colours are unchanged when no chunk is current.

## 7. Reference cycles / lifecycle

- [ ] Open and close ~10 comparison tabs: no panic, no visible slowdown, and
      memory does not grow continuously per closed tab.
