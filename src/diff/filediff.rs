#![cfg(feature = "gui")]
//! Full file comparison view matching the original Meld `filediff.py`.
//!
//! Layout uses a GtkGrid with three rows (toolbars, content, statusbars)
//! and shared columns so that the link-map and action-gutter widgets are
//! structurally constrained to the content row only, preventing bezier
//! curves from bleeding into the status-bar and action-bar areas.
//!
//! Columns (2-pane):  [pane0] [g0] [lm0] [g1] [pane1] [maps]
//! Columns (3-pane):  [pane0] [g0] [lm0] [g1] [pane1] [g2] [lm1] [g3] [pane2] [maps]
//!
//! Row 0: toolbars + dummy spacers for separator columns
//! Row 1: content (msgarea + scrolled, gutters, linkmaps, maps) — vexpand
//! Row 2: statusbars + dummy spacers for separator columns

use gdk4 as gdk;
use gio::prelude::*;
use glib;
use gtk4 as gtk;
use gtk4::prelude::*;
use pango;
use sourceview5 as gsv;
use sourceview5::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::config::settings::MeldSettings;
use crate::diff::diff_state::{DiffResult, DiffState};
use crate::diff::drop_rules::{resolve_file_drop, FileDropAction, FileDropArea};
use crate::diff::engine::{
    adjacent_change_chunks, locate_change_chunk, Chunk, DiffOp, Differ, InlineDiffer, LineCache,
    ThreeWayDiffer,
};
use crate::diff::inline_cache::InlineDiffCache;
use crate::diff::settle::{ProgressSettleTracker, SettleOutcome};
use crate::tr;
use crate::ui::action_gutter::{ActionGutter, ActionMode, GutterAction, GutterDirection};
use crate::ui::chunk_gutter::ChunkGutterRenderer;
use crate::ui::diff_map::DiffMap;
use crate::ui::dnd::{files_from_drop_value, FileDropFallback};
use crate::ui::find_bar::FindBar;
use crate::ui::link_map::LinkMap;
use crate::ui::msgarea::MsgArea;
use crate::ui::pathlabel::PathLabel;
use crate::ui::statusbar::StatusBar;
use crate::ui::style;
use crate::undo::UndoSequence;
use crate::window::{ChangeActionSensitivity, MeldPage};

/// Callback invoked when a page's busy state changes.
type BusyWatch = Rc<RefCell<Option<Box<dyn Fn() + 'static>>>>;

/// Callback invoked when change-action sensitivity may have changed.
type ChangeActionWatch = Rc<RefCell<Option<Box<dyn Fn() + 'static>>>>;

/// Name of the text tag used to mark the chunk under the cursor.
const CURRENT_CHUNK_TAG: &str = "meld-current-chunk-highlight";

/// The main file-comparison view supporting 2 or 3 panes.
pub struct FileDiff {
    /// Top-level vertical container.
    container: gtk::Box,
    /// Per-pane data.
    panes: Vec<PaneData>,
    /// Total number of text panes (2 or 3).
    num_panes: usize,
    /// Cached diff chunks shared across gutters and highlights.
    chunks: Rc<RefCell<Vec<Chunk>>>,
    /// Optional merge output path.
    merge_output: Rc<RefCell<Option<String>>>,
    /// Per-pane display labels.
    labels: Rc<RefCell<Vec<String>>>,
    /// Action gutters (one per adjacent pane pair, two per pair for
    /// bidirectional actions).
    gutters: Vec<Rc<ActionGutter>>,
    /// Link maps (one per adjacent pane pair).
    link_maps: Vec<Rc<LinkMap>>,
    /// Overview (chunk) maps on the right edge, one per displayed pane.
    diff_maps: Vec<Rc<DiffMap>>,
    /// Container holding the overview maps (toggled by `show_overview_map`).
    overview_map_box: gtk::Box,
    /// Shared message area at the top.
    shared_msgarea: Rc<MsgArea>,
    /// Guard against recomputing diffs during programmatic buffer changes.
    loading: Rc<Cell<bool>>,
    /// Currently selected chunk index for gutter operations, if any.
    current_chunk_idx: Rc<Cell<Option<usize>>>,
    /// Tracks the currently focused pane index for action targeting.
    focused_pane: Rc<Cell<usize>>,
    /// Shared current-chunk highlight state across panes and gutters.
    highlighter: Rc<CurrentChunkHighlight>,
    /// O(1) line-to-chunk mapping for fast navigation (mirrors Meld's line cache).
    line_cache: Rc<RefCell<LineCache>>,
    /// LRU cache for inline (character-level) diff results to avoid recomputation.
    inline_cache: Rc<InlineDiffCache>,
    /// Background diff computation state.
    diff_state: Rc<RefCell<DiffState>>,
    /// Flag: trim blank lines from diff chunk boundaries.
    ignore_blank_lines: Rc<Cell<bool>>,
    /// Flag: show link-map bezier connectors between panes.
    show_connectors: Rc<Cell<bool>>,
    /// Inline diff mode: "characters", "tokens", or "none".
    inline_diff_mode: Rc<RefCell<String>>,
    /// Cached compiled text-filter patterns used for diffing and visual dimming.
    text_filter_patterns: Rc<RefCell<Vec<regex::bytes::Regex>>>,
    /// Shared find bar (Ctrl+F) for in-file text search.
    find_bar: Rc<FindBar>,
    /// File monitors for detecting external file changes.
    file_monitors: Rc<RefCell<Vec<Option<gio::FileMonitor>>>>,
    /// Tracked file paths for each pane.
    file_paths: Rc<RefCell<Vec<Option<gio::File>>>>,
    /// Detected encoding name for each pane ("UTF-8", "ISO-8859-1", …).
    encodings: Rc<RefCell<Vec<Option<String>>>>,
    /// Modification time of each file when last loaded/saved, used to detect
    /// external changes before overwriting (mirrors Meld's `current_on_disk`).
    mtimes: Rc<RefCell<Vec<Option<std::time::SystemTime>>>>,
    /// Lock synchronized scrolling across panes.
    lock_scrolling: Rc<Cell<bool>>,
    /// Undo/redo sequence shared across panes.
    undo_sequence: Rc<UndoSequence>,
    /// Suppress undo recording while loading file contents.
    suppress_undo: Rc<Cell<bool>>,
    /// Callback fired when change-action sensitivity may have changed.
    change_action_watch: ChangeActionWatch,
    /// True while a diff / inline-tagging pipeline is pending for this page.
    busy: Rc<Cell<bool>>,
    /// Callback fired whenever `busy` changes.
    busy_watch: BusyWatch,
    /// Cursors captured from each pane view before entering the busy state.
    saved_cursors: Rc<RefCell<Vec<Option<gdk::Cursor>>>>,
    /// Pending timer that delays clearing `busy` until layout settles.
    busy_clear_source: Rc<RefCell<Option<glib::SourceId>>>,
    /// Pending time-sliced inline-highlighting job.
    inline_job_source: Rc<RefCell<Option<glib::SourceId>>>,
    /// Fraction (0.0..=1.0) of the document whose inline markup is applied.
    /// Drives the overview progress track and the busy indicator.
    inline_progress: Rc<Cell<f32>>,
    /// Whether in-page file drop targets have been installed.
    drops_enabled: Cell<bool>,
    /// Application-level fallback for drops that cannot be handled in-page.
    drop_fallback: RefCell<Option<FileDropFallback>>,
}

/// Per-pane data bundles the widgets that make up one column.
struct PaneData {
    scrolled: gtk::ScrolledWindow,
    view: gsv::View,
    buffer: gsv::Buffer,
    msgarea: Rc<MsgArea>,
    statusbar: Rc<StatusBar>,
    save_button: gtk::Button,
    file_label: Rc<PathLabel>,
    /// Custom line-number gutter that paints chunk backgrounds opaquely.
    line_gutter: ChunkGutterRenderer,
    /// Transparent DrawingArea overlay that draws Insert boundary markers.
    insert_overlay: gtk::DrawingArea,
}

/// Shared state for the current-chunk highlight.
///
/// `FileDiff` owns the only strong reference; long-lived signal handlers and
/// diff-completion callbacks capture a `Weak` so closing a tab releases the
/// page and its widgets.
struct CurrentChunkHighlight {
    chunks: Rc<RefCell<Vec<Chunk>>>,
    current_chunk_idx: Rc<Cell<Option<usize>>>,
    focused_pane: Rc<Cell<usize>>,
    change_action_watch: ChangeActionWatch,
    buffers: Vec<gsv::Buffer>,
    line_gutters: Vec<ChunkGutterRenderer>,
    action_gutters: Vec<Rc<ActionGutter>>,
    link_maps: Vec<Rc<LinkMap>>,
}

impl CurrentChunkHighlight {
    fn current_idx(&self) -> Option<usize> {
        self.current_chunk_idx.get()
    }

    /// Clear the previous highlight and paint `idx` (if valid) in panes 0/1.
    fn refresh(&self, idx: Option<usize>) {
        let chunk = {
            let chunks = self.chunks.borrow();
            idx.and_then(|i| chunks.get(i))
                .filter(|chunk| chunk.op != DiffOp::Equal)
                .map(|chunk| {
                    (
                        chunk.op,
                        chunk.start_a,
                        chunk.end_a,
                        chunk.start_b,
                        chunk.end_b,
                    )
                })
        };
        let valid_idx = if chunk.is_some() { idx } else { None };
        let tint_rgb = chunk.and_then(|(op, ..)| style::current_chunk_fill_rgb(op));

        for buffer in &self.buffers {
            let tag_table = buffer.tag_table();
            if let Some(tag) = tag_table.lookup(CURRENT_CHUNK_TAG) {
                let start = buffer.start_iter();
                let end = buffer.end_iter();
                buffer.remove_tag(&tag, &start, &end);
            }
        }

        if let Some((op, start_a, end_a, start_b, end_b)) = chunk {
            if let Some(tint) = style::current_chunk_fill_hex(op) {
                for (pi, buffer) in self.buffers.iter().enumerate().take(2) {
                    let (start, end) = if pi == 0 {
                        (start_a, end_a)
                    } else {
                        (start_b, end_b)
                    };
                    if start >= end {
                        continue;
                    }
                    let tag_table = buffer.tag_table();
                    let tag = match tag_table.lookup(CURRENT_CHUNK_TAG) {
                        Some(tag) => tag,
                        None => {
                            let tag = gtk::TextTag::builder().name(CURRENT_CHUNK_TAG).build();
                            tag_table.add(&tag);
                            tag
                        }
                    };
                    tag.set_property("paragraph-background", tint.as_str());
                    let s = iter_at_line_or_end(buffer, start as i32);
                    let e = iter_at_line_or_end(buffer, end as i32);
                    if s.offset() < e.offset() {
                        buffer.apply_tag(&tag, &s, &e);
                    }
                }
            }
        }

        for (pi, gutter) in self.line_gutters.iter().enumerate() {
            let highlight = if pi < 2 {
                chunk.and_then(|(_, start_a, end_a, start_b, end_b)| {
                    let (start, end) = if pi == 0 {
                        (start_a, end_a)
                    } else {
                        (start_b, end_b)
                    };
                    if start >= end {
                        return None;
                    }
                    let (r, g, b) = tint_rgb?;
                    Some((
                        start,
                        end,
                        gdk::RGBA::new(r as f32, g as f32, b as f32, 1.0),
                    ))
                })
            } else {
                None
            };
            gutter.set_highlight(highlight);
        }

        for lm in &self.link_maps {
            lm.set_current_chunk(valid_idx);
        }
        for gutter in &self.action_gutters {
            gutter.set_current_chunk(valid_idx, tint_rgb);
        }
        self.current_chunk_idx.set(valid_idx);

        // Do not hold a `chunks` borrow while the watch runs: it may query
        // `current_chunk()`.
        if let Some(cb) = self.change_action_watch.borrow().as_ref() {
            cb();
        }
    }

    /// Resolve the chunk under the focused pane's cursor and refresh.
    fn refresh_from_cursor(&self) {
        let idx = if self.buffers.is_empty() {
            None
        } else {
            let pane = self.focused_pane.get().min(self.buffers.len() - 1);
            let buffer = &self.buffers[pane];
            let offset = buffer.cursor_position();
            let line = buffer.iter_at_offset(offset).line().max(0) as usize;
            let chunks = self.chunks.borrow();
            locate_change_chunk(&chunks, pane, line)
        };
        self.refresh(idx);
    }
}

impl FileDiff {
    /// Create a new `FileDiff` with the given number of text panes
    /// (typically 2 for file diff, 3 for merge).
    pub fn new(num_panes: usize) -> Self {
        assert!(
            num_panes >= 2 && num_panes <= 3,
            "FileDiff requires 2 or 3 panes"
        );

        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        container.add_css_class("meld-notebook-child");

        let shared_msgarea = Rc::new(MsgArea::new());
        container.append(shared_msgarea.widget());

        // Use a GtkGrid instead of a single horizontal GtkBox so that the
        // linkmap and action-gutter widgets are structurally constrained to
        // the content row only. This mirrors the original Meld's
        // filediff.ui GtkGrid layout and prevents bezier curves from
        // bleeding into the status bar and action bar areas.
        //
        // Column layout (2-pane):
        //   [pane0] [g0] [lm0] [g1] [pane1] [maps]
        // Column layout (3-pane):
        //   [pane0] [g0] [lm0] [g1] [pane1] [g2] [lm1] [g3] [pane2] [maps]
        //
        // Row 0: toolbars + dummy spacers
        // Row 1: content (msgarea + scrolled, gutters, linkmaps, maps) → vexpand
        // Row 2: statusbars + dummy spacers
        let content_grid = gtk::Grid::new();
        content_grid.set_vexpand(true);
        content_grid.set_hexpand(true);
        content_grid.set_row_spacing(0);
        content_grid.set_column_spacing(0);

        // Column indices
        let col_pane0: i32 = 0;
        let col_gutter0: i32 = 1;
        let col_linkmap0: i32 = 2;
        let col_gutter1: i32 = 3;
        let col_pane1: i32 = 4;
        let col_gutter2: i32 = 5;
        let col_linkmap1: i32 = 6;
        let col_gutter3: i32 = 7;
        let col_pane2: i32 = 8;
        let col_maps: i32 = if num_panes == 3 { 9 } else { 5 };

        let gutter_width: i32 = 20;
        let linkmap_width: i32 = 50;
        let sep_width: i32 = gutter_width * 2 + linkmap_width; // 90

        let mut panes: Vec<PaneData> = Vec::with_capacity(num_panes);
        let mut labels: Vec<String> = Vec::with_capacity(num_panes);

        for i in 0..num_panes {
            let pane = Self::build_pane_column(i, num_panes);
            labels.push(tr!("File {number}").replace("{number}", &(i + 1).to_string()));
            panes.push(pane);
        }

        // ── Per-pane toolbar widgets ──
        let pane_toolbars: Vec<gtk::Box> = panes
            .iter()
            .map(|p| {
                let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
                toolbar.add_css_class("toolbar");
                toolbar.add_css_class("meld-actionbar");
                toolbar.append(&p.save_button);
                let fl = p.file_label.widget();
                fl.set_hexpand(true);
                toolbar.append(fl);
                toolbar
            })
            .collect();

        // ── Per-pane content overlays (msgarea + scrolled, with insert_overlay on top) ──
        let pane_overlays: Vec<gtk::Overlay> = panes
            .iter()
            .map(|p| {
                let content_vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
                content_vbox.append(p.msgarea.widget());
                content_vbox.append(&p.scrolled);

                let overlay = gtk::Overlay::new();
                overlay.set_child(Some(&content_vbox));
                overlay.add_overlay(&p.insert_overlay);
                overlay
            })
            .collect();

        // ── Gutters and link maps ──
        let mut gutters: Vec<Rc<ActionGutter>> = Vec::new();
        let mut link_maps: Vec<Rc<LinkMap>> = Vec::new();

        // Between pane 0 and pane 1
        if num_panes >= 2 {
            let ag0 = Rc::new(ActionGutter::new(
                panes[0].view.clone().upcast::<gtk::TextView>(),
                panes[1].view.clone().upcast::<gtk::TextView>(),
                GutterDirection::LeftToRight,
            ));
            gutters.push(Rc::clone(&ag0));

            let lm0 = Rc::new(LinkMap::new(
                &[],
                panes[0].buffer.line_count().max(0) as usize,
                panes[1].buffer.line_count().max(0) as usize,
            ));
            lm0.associate(&panes[0].view, &panes[1].view);
            link_maps.push(Rc::clone(&lm0));

            let ag1 = Rc::new(ActionGutter::new(
                panes[1].view.clone().upcast::<gtk::TextView>(),
                panes[0].view.clone().upcast::<gtk::TextView>(),
                GutterDirection::RightToLeft,
            ));
            gutters.push(Rc::clone(&ag1));
        }

        // Between pane 1 and pane 2 (3-way merge)
        if num_panes >= 3 {
            let ag2 = Rc::new(ActionGutter::new(
                panes[1].view.clone().upcast::<gtk::TextView>(),
                panes[2].view.clone().upcast::<gtk::TextView>(),
                GutterDirection::LeftToRight,
            ));
            gutters.push(Rc::clone(&ag2));

            let lm1 = Rc::new(LinkMap::new(
                &[],
                panes[1].buffer.line_count().max(0) as usize,
                panes[2].buffer.line_count().max(0) as usize,
            ));
            lm1.associate(&panes[1].view, &panes[2].view);
            link_maps.push(Rc::clone(&lm1));

            let ag3 = Rc::new(ActionGutter::new(
                panes[2].view.clone().upcast::<gtk::TextView>(),
                panes[1].view.clone().upcast::<gtk::TextView>(),
                GutterDirection::RightToLeft,
            ));
            gutters.push(Rc::clone(&ag3));
        }

        // ── Diff overview maps ──
        let chunks: Rc<RefCell<Vec<Chunk>>> = Rc::new(RefCell::new(Vec::new()));
        let inline_progress = Rc::new(Cell::new(1.0f32));
        let map_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        map_box.add_css_class("sourcemap-container");
        let mut diff_maps: Vec<Rc<DiffMap>> = Vec::new();
        for (i, pane) in panes.iter().enumerate().take(num_panes.min(2)) {
            let dm = Rc::new(DiffMap::new(
                &pane.view,
                i,
                Rc::clone(&chunks),
                Rc::clone(&inline_progress),
            ));
            map_box.append(dm.widget());
            diff_maps.push(dm);
        }

        // ── Helper: make a spacer for non-content rows ──
        let make_row_spacer = |width: i32, css: &[&str]| -> gtk::Box {
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            b.set_width_request(width);
            for c in css {
                b.add_css_class(c);
            }
            b
        };

        // ── Row 0: Toolbars ──
        content_grid.attach(&pane_toolbars[0], col_pane0, 0, 1, 1);
        if num_panes >= 2 {
            content_grid.attach(
                &make_row_spacer(gutter_width, &["meld-actionbar"]),
                col_gutter0,
                0,
                1,
                1,
            );
            content_grid.attach(
                &make_row_spacer(linkmap_width, &["meld-actionbar"]),
                col_linkmap0,
                0,
                1,
                1,
            );
            content_grid.attach(
                &make_row_spacer(gutter_width, &["meld-actionbar"]),
                col_gutter1,
                0,
                1,
                1,
            );
            content_grid.attach(&pane_toolbars[1], col_pane1, 0, 1, 1);
        }
        if num_panes >= 3 {
            content_grid.attach(
                &make_row_spacer(gutter_width, &["meld-actionbar"]),
                col_gutter2,
                0,
                1,
                1,
            );
            content_grid.attach(
                &make_row_spacer(linkmap_width, &["meld-actionbar"]),
                col_linkmap1,
                0,
                1,
                1,
            );
            content_grid.attach(
                &make_row_spacer(gutter_width, &["meld-actionbar"]),
                col_gutter3,
                0,
                1,
                1,
            );
            content_grid.attach(&pane_toolbars[2], col_pane2, 0, 1, 1);
        }
        content_grid.attach(&make_row_spacer(0, &["meld-actionbar"]), col_maps, 0, 1, 1);

        // ── Row 1: Content (vexpand) ──
        content_grid.attach(&pane_overlays[0], col_pane0, 1, 1, 1);
        if num_panes >= 2 {
            content_grid.attach(gutters[0].widget(), col_gutter0, 1, 1, 1);
            content_grid.attach(link_maps[0].widget(), col_linkmap0, 1, 1, 1);
            content_grid.attach(gutters[1].widget(), col_gutter1, 1, 1, 1);
            content_grid.attach(&pane_overlays[1], col_pane1, 1, 1, 1);
        }
        if num_panes >= 3 {
            content_grid.attach(gutters[2].widget(), col_gutter2, 1, 1, 1);
            content_grid.attach(link_maps[1].widget(), col_linkmap1, 1, 1, 1);
            content_grid.attach(gutters[3].widget(), col_gutter3, 1, 1, 1);
            content_grid.attach(&pane_overlays[2], col_pane2, 1, 1, 1);
        }
        content_grid.attach(&map_box, col_maps, 1, 1, 1);

        // ── Row 2: Find bar (shared across all panes, hidden by default) ──
        let find_cols: i32 = col_maps + 1;
        let find_bar = Rc::new(FindBar::new());
        content_grid.attach(find_bar.widget(), col_pane0, 2, find_cols, 1);

        // ── Row 3: Status bars ──
        content_grid.attach(panes[0].statusbar.widget(), col_pane0, 3, 1, 1);
        if num_panes >= 2 {
            // Single spacer spanning the three separator columns
            let ss0 = make_row_spacer(sep_width, &["meld-status-bar"]);
            content_grid.attach(&ss0, col_gutter0, 3, 3, 1);
            content_grid.attach(panes[1].statusbar.widget(), col_pane1, 3, 1, 1);
        }
        if num_panes >= 3 {
            let ss1 = make_row_spacer(sep_width, &["meld-status-bar"]);
            content_grid.attach(&ss1, col_gutter2, 3, 3, 1);
            content_grid.attach(panes[2].statusbar.widget(), col_pane2, 3, 1, 1);
        }
        content_grid.attach(&make_row_spacer(0, &["meld-status-bar"]), col_maps, 3, 1, 1);

        container.append(&content_grid);

        let loading = Rc::new(Cell::new(false));
        let current_chunk_idx = Rc::new(Cell::new(None));
        let focused_pane = Rc::new(Cell::new(0usize));
        let line_cache = Rc::new(RefCell::new(LineCache::new(&[], 1)));
        let inline_cache = Rc::new(InlineDiffCache::new());
        let diff_state = Rc::new(RefCell::new(DiffState::new()));
        let ignore_blank_lines = Rc::new(Cell::new(false));
        let show_connectors = Rc::new(Cell::new(true));
        let inline_diff_mode = Rc::new(RefCell::new("tokens".to_string()));
        let text_filter_patterns = Rc::new(RefCell::new(Vec::new()));
        let file_monitors = Rc::new(RefCell::new(vec![None, None, None]));
        let file_paths = Rc::new(RefCell::new(vec![None, None, None]));
        let encodings = Rc::new(RefCell::new(vec![None, None, None]));
        let mtimes = Rc::new(RefCell::new(vec![None, None, None]));
        let undo_sequence = Rc::new(UndoSequence::new(&(0..num_panes).collect::<Vec<usize>>()));
        let suppress_undo = Rc::new(Cell::new(false));
        let change_action_watch = Rc::new(RefCell::new(None::<Box<dyn Fn() + 'static>>));
        let busy = Rc::new(Cell::new(false));
        let busy_watch = Rc::new(RefCell::new(None::<Box<dyn Fn() + 'static>>));
        let saved_cursors = Rc::new(RefCell::new(Vec::new()));
        let busy_clear_source = Rc::new(RefCell::new(None::<glib::SourceId>));
        let inline_job_source = Rc::new(RefCell::new(None::<glib::SourceId>));

        let highlighter = Rc::new(CurrentChunkHighlight {
            chunks: Rc::clone(&chunks),
            current_chunk_idx: Rc::clone(&current_chunk_idx),
            focused_pane: Rc::clone(&focused_pane),
            change_action_watch: Rc::clone(&change_action_watch),
            buffers: panes.iter().map(|p| p.buffer.clone()).collect(),
            line_gutters: panes.iter().map(|p| p.line_gutter.clone()).collect(),
            action_gutters: gutters.iter().take(2).cloned().collect(),
            link_maps: link_maps.clone(),
        });

        let fd = Self {
            container,
            panes,
            num_panes,
            chunks,
            merge_output: Rc::new(RefCell::new(None)),
            labels: Rc::new(RefCell::new(labels)),
            gutters,
            link_maps,
            diff_maps,
            overview_map_box: map_box,
            shared_msgarea,
            loading: Rc::clone(&loading),
            current_chunk_idx,
            focused_pane,
            highlighter,
            line_cache,
            inline_cache,
            diff_state,
            ignore_blank_lines,
            show_connectors,
            inline_diff_mode,
            text_filter_patterns,
            file_monitors,
            file_paths,
            encodings,
            mtimes,
            find_bar,
            lock_scrolling: Rc::new(Cell::new(false)),
            undo_sequence,
            suppress_undo,
            change_action_watch,
            busy,
            busy_watch,
            saved_cursors,
            busy_clear_source,
            inline_job_source,
            inline_progress,
            drops_enabled: Cell::new(false),
            drop_fallback: RefCell::new(None),
        };

        // Wire up everything
        fd.sync_scroll();
        fd.connect_save_buttons();
        fd.connect_save_button_sensitivity();
        fd.connect_save_shortcut();
        fd.connect_undo_signals();
        fd.connect_buffer_signals(loading);
        fd.connect_gutter_signals();
        fd.connect_focus_tracking();
        fd.connect_cursor_tracking();
        fd.connect_link_map_hover();
        fd.setup_insert_overlays();
        fd.connect_find_key_controllers();
        fd.compute_diff();

        fd
    }

    fn build_pane_column(index: usize, _num_panes: usize) -> PaneData {
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_vexpand(true);
        scrolled.set_hexpand(true);

        let buffer = gsv::Buffer::new(None::<&gtk::TextTagTable>);
        buffer.set_highlight_syntax(true);
        // Disable GtkTextView's built-in undo; FileDiff records its own
        // undo actions so the modified flag can track the saved checkpoint.
        buffer.set_enable_undo(false);

        // Apply Meld's style scheme so syntax highlighting matches the
        // original, preferring `meld-base`/`meld-dark` and falling back to
        // common built-ins.  Uses the *default* manager so the schemes
        // installed by `setup_style_schemes` are visible.
        let manager = gsv::StyleSchemeManager::default();
        let scheme = style::preferred_scheme_id(|id| manager.scheme(id).is_some())
            .and_then(|id| manager.scheme(id));
        if let Some(ref s) = scheme {
            buffer.set_style_scheme(Some(s));
        }

        let view = gsv::View::with_buffer(&buffer);
        view.set_monospace(true);
        // Disable the built-in line-number gutter; we install our own renderer
        // below so chunk backgrounds can be painted opaquely behind the
        // numbers (Meld's gutterrendererchunk behaviour).
        view.set_show_line_numbers(false);
        view.set_editable(true);
        view.set_wrap_mode(gtk::WrapMode::None);
        view.set_vexpand(true);
        view.set_hexpand(true);
        view.set_pixels_below_lines(2);
        view.set_pixels_above_lines(2);
        // The `paragraph-background` (chunk fill) starts at the text window's
        // left margin, so any left margin leaves an unpainted white strip
        // between the opaque line-number gutter and the highlighted text â€” a
        // visible seam on changed lines. Anchor the text at the gutter edge;
        // the visual gap before the text is provided by the gutter's own
        // right padding, which the chunk gutter paints in the chunk colour.
        view.set_left_margin(0);

        // Custom chunk-aware line-number gutter.
        let line_gutter = ChunkGutterRenderer::new(index);
        gsv::prelude::ViewExt::gutter(&view, gtk::TextWindowType::Left).insert(&line_gutter, 0);

        scrolled.set_child(Some(&view));

        let insert_overlay = gtk::DrawingArea::new();
        insert_overlay.set_css_classes(&["bezier-overlay"]);
        insert_overlay.set_can_target(false);
        insert_overlay.set_vexpand(true);
        insert_overlay.set_hexpand(true);

        let msgarea = Rc::new(MsgArea::new());
        let statusbar = Rc::new(StatusBar::new(&view, &line_gutter));

        let save_btn = gtk::Button::from_icon_name("document-save-symbolic");
        save_btn.set_tooltip_text(Some(
            &tr!("Save file in pane {pane}").replace("{pane}", &(index + 1).to_string()),
        ));
        save_btn.set_focus_on_click(false);

        let file_label = Rc::new(PathLabel::new());
        file_label.set_path(&tr!("File {number}").replace("{number}", &(index + 1).to_string()));

        PaneData {
            scrolled,
            view,
            buffer,
            msgarea,
            statusbar,
            save_button: save_btn,
            file_label,
            line_gutter,
            insert_overlay,
        }
    }

    /// Load files from disk into the panes.
    pub fn set_files(&self, gfiles: &[gio::File]) {
        self.loading.set(true);
        self.undo_sequence.clear();

        // Store file paths so Save / Discard can read and write them later.
        {
            let mut paths = self.file_paths.borrow_mut();
            for (i, gfile) in gfiles.iter().enumerate().take(self.num_panes) {
                if i < paths.len() {
                    paths[i] = Some(gfile.clone());
                }
            }
        }

        // Load files and detect languages using the content-type-aware
        // approach that mirrors Python Meld's LanguageManager.get_language_from_file().
        let mut detected_langs: Vec<Option<gsv::Language>> = Vec::with_capacity(self.num_panes);

        for (i, gfile) in gfiles.iter().enumerate().take(self.num_panes) {
            if let Some(path) = gfile.path() {
                let path_str = path.to_string_lossy().into_owned();
                let lang = self.load_file_sync(i, gfile, None);
                detected_langs.push(lang);
                if let Some(name) = path.file_name() {
                    let name_str = name.to_string_lossy().into_owned();
                    self.labels.borrow_mut()[i] = name_str;
                }
                self.panes[i].file_label.set_path(&path_str);
            } else {
                detected_langs.push(None);
            }
        }

        self.unify_languages(&detected_langs);

        self.loading.set(false);
        self.compute_diff();
    }

    /// Load explicit left/right pane slots for a 2-pane comparison.
    ///
    /// A `Some` file is loaded at its original pane index; a `None` slot is
    /// cleared to a blank pane. Existing `set_files` behavior is unchanged for
    /// other callers.
    pub fn set_pane_slots(&self, slots: &[Option<gio::File>; 2]) {
        if self.num_panes != 2 {
            return;
        }
        self.load_pane_slots(slots);
    }

    /// Clear pending work that could otherwise retain stale pane state.
    fn cancel_pending_work(&self) {
        if let Some(id) = self.busy_clear_source.borrow_mut().take() {
            id.remove();
        }
        if let Some(id) = self.inline_job_source.borrow_mut().take() {
            id.remove();
        }
        self.diff_state.borrow_mut().cancel_all();
    }

    /// Reset one pane to an empty, unassociated state.
    fn clear_pane_slot(&self, pane: usize) {
        if pane >= self.num_panes {
            return;
        }
        self.suppress_undo.set(true);
        let buffer = &self.panes[pane].buffer;
        buffer.set_text("");
        buffer.set_modified(false);
        buffer.set_language(None);
        self.suppress_undo.set(false);
        self.panes[pane].msgarea.hide();
        self.panes[pane].statusbar.set_encoding("UTF-8");
        self.panes[pane].statusbar.set_language(&tr!("Plain Text"));
        self.panes[pane].statusbar.set_position(1, 1);
        let default_label = tr!("File {number}").replace("{number}", &(pane + 1).to_string());
        if pane < self.labels.borrow().len() {
            self.labels.borrow_mut()[pane] = default_label.clone();
        }
        self.panes[pane].file_label.set_path(&default_label);
        if pane < self.file_paths.borrow().len() {
            self.file_paths.borrow_mut()[pane] = None;
        }
        if pane < self.encodings.borrow().len() {
            self.encodings.borrow_mut()[pane] = None;
        }
        if pane < self.mtimes.borrow().len() {
            self.mtimes.borrow_mut()[pane] = None;
        }
    }

    /// Load a full set of pane slots, clearing stale state and keeping
    /// per-pane metadata aligned.
    fn load_pane_slots(&self, slots: &[Option<gio::File>]) {
        let was_monitoring = self.file_monitors.borrow().iter().any(|m| m.is_some());
        self.stop_file_monitoring();
        self.cancel_pending_work();
        self.loading.set(true);
        self.undo_sequence.clear();

        let pane_count = slots.len().min(self.num_panes);
        let mut detected_langs: Vec<Option<gsv::Language>> = Vec::with_capacity(pane_count);
        for i in 0..pane_count {
            self.panes[i].msgarea.hide();
            let Some(gfile) = slots.get(i).and_then(|slot| slot.as_ref()) else {
                self.clear_pane_slot(i);
                detected_langs.push(None);
                continue;
            };
            let Some(path) = gfile.path() else {
                self.clear_pane_slot(i);
                detected_langs.push(None);
                continue;
            };
            let path_str = path.to_string_lossy().into_owned();
            let lang = self.load_file_sync(i, gfile, None);
            detected_langs.push(lang);
            if let Some(name) = path.file_name() {
                if i < self.labels.borrow().len() {
                    self.labels.borrow_mut()[i] = name.to_string_lossy().into_owned();
                }
            }
            self.panes[i].file_label.set_path(&path_str);
            if i < self.file_paths.borrow().len() {
                self.file_paths.borrow_mut()[i] = Some(gfile.clone());
            }
        }

        self.unify_languages(&detected_langs);
        self.loading.set(false);
        if was_monitoring {
            self.start_file_monitoring();
        }
        self.compute_diff();
    }

    /// Whether a pane's buffer is empty.
    fn pane_buffer_is_empty(&self, pane: usize) -> bool {
        if pane >= self.num_panes {
            return true;
        }
        let buffer = &self.panes[pane].buffer;
        let start = buffer.start_iter();
        let end = buffer.end_iter();
        buffer.text(&start, &end, true).is_empty()
    }

    /// Apply the same language to every pane when all detected languages agree.
    ///
    /// Mirrors Python Meld's logic: if all identified languages are the same,
    /// apply that language to every pane — even panes where detection failed
    /// (e.g. temp files without a recognisable extension). Comparison uses
    /// language IDs (e.g. "rust"), not display names.
    fn unify_languages(&self, detected_langs: &[Option<gsv::Language>]) {
        let real_langs: Vec<&gsv::Language> =
            detected_langs.iter().filter_map(|l| l.as_ref()).collect();
        if real_langs.is_empty() || !real_langs.windows(2).all(|w| w[0].id() == w[1].id()) {
            return;
        }

        let unified_id = real_langs[0].id();
        let lang_mgr = gsv::LanguageManager::default();
        let Some(lang) = lang_mgr.language(&unified_id) else {
            return;
        };
        for i in 0..self.num_panes {
            let matches = detected_langs
                .get(i)
                .and_then(|l| l.as_ref())
                .map(|l| l.id() == unified_id)
                .unwrap_or(false);
            if !matches {
                self.panes[i].buffer.set_language(Some(&lang));
                self.panes[i].statusbar.set_language(&lang.name());
            }
        }
    }

    /// Load a file into the given pane and detect its source language.
    ///
    /// Returns the detected language (if any) for unification across panes.
    fn load_file_sync(
        &self,
        pane_idx: usize,
        gfile: &gio::File,
        preferred: Option<&str>,
    ) -> Option<gsv::Language> {
        if pane_idx >= self.panes.len() {
            return None;
        }
        self.suppress_undo.set(true);
        let (lang, encoding) = load_file_into_buffer(
            &self.panes[pane_idx].buffer,
            &self.panes[pane_idx].statusbar,
            &self.panes[pane_idx].msgarea,
            gfile,
            preferred,
        );
        self.suppress_undo.set(false);
        self.undo_sequence.checkpoint(pane_idx);
        let mut encodings = self.encodings.borrow_mut();
        if pane_idx < encodings.len() {
            encodings[pane_idx] = Some(encoding);
        }
        drop(encodings);

        let mtime = gfile
            .path()
            .and_then(|p| std::fs::metadata(&p).and_then(|m| m.modified()).ok());
        let mut mtimes = self.mtimes.borrow_mut();
        if pane_idx < mtimes.len() {
            mtimes[pane_idx] = mtime;
        }

        lang
    }

    /// Checked variant of [`Self::load_file_sync`] for pane replacement.
    ///
    /// Does not update the tracked encoding or mtime when the load fails.
    fn load_file_sync_checked(
        &self,
        pane_idx: usize,
        gfile: &gio::File,
        preferred: Option<&str>,
    ) -> Result<Option<gsv::Language>, String> {
        if pane_idx >= self.panes.len() || pane_idx >= self.num_panes {
            return Err(tr!("Invalid pane index").into_owned());
        }

        self.suppress_undo.set(true);
        let result = load_file_into_buffer_checked(
            &self.panes[pane_idx].buffer,
            &self.panes[pane_idx].statusbar,
            gfile,
            preferred,
        );
        self.suppress_undo.set(false);

        let (lang, encoding) = result?;
        self.undo_sequence.checkpoint(pane_idx);
        if pane_idx < self.encodings.borrow().len() {
            self.encodings.borrow_mut()[pane_idx] = Some(encoding);
        }

        let mtime = gfile
            .path()
            .and_then(|p| std::fs::metadata(&p).and_then(|m| m.modified()).ok());
        if pane_idx < self.mtimes.borrow().len() {
            self.mtimes.borrow_mut()[pane_idx] = mtime;
        }

        Ok(lang)
    }

    /// Confirm discarding unsaved changes for the given pane indices.
    ///
    /// Returns `true` when there is nothing to discard or the user confirms.
    fn confirm_discard(&self, panes: &[usize]) -> bool {
        let modified: Vec<usize> = panes
            .iter()
            .copied()
            .filter(|&i| i < self.num_panes && self.panes[i].buffer.is_modified())
            .collect();

        if modified.is_empty() {
            return true;
        }

        let labels = self.labels.borrow();
        let file_list: Vec<String> = modified
            .iter()
            .map(|i| {
                labels.get(*i).cloned().unwrap_or_else(|| {
                    tr!("Pane {number}").replace("{number}", &(i + 1).to_string())
                })
            })
            .collect();
        drop(labels);

        let parent = self
            .container
            .root()
            .and_then(|r| r.downcast::<gtk::Window>().ok());

        let dialog = gtk::MessageDialog::new(
            parent.as_ref(),
            gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
            gtk::MessageType::Question,
            gtk::ButtonsType::None,
            tr!("Discard unsaved changes to documents?").as_ref(),
        );
        dialog.set_secondary_text(Some(&tr!(
            "Changes made to the following documents will be permanently lost:",
        )));
        dialog.add_button(&tr!("_Cancel"), gtk::ResponseType::Cancel);
        dialog.add_button(&tr!("_Discard"), gtk::ResponseType::Ok);

        let file_list_text = file_list
            .iter()
            .map(|name| format!("\t• {name}"))
            .collect::<Vec<_>>()
            .join("\n");
        let label = gtk::Label::new(Some(&file_list_text));
        label.set_xalign(0.0);
        label.set_halign(gtk::Align::Start);
        if let Some(message_area) = dialog.message_area().downcast::<gtk::Box>().ok() {
            message_area.append(&label);
        }

        let response = Rc::new(Cell::new(gtk::ResponseType::None));
        let resp_clone = Rc::clone(&response);
        dialog.connect_response(move |d, resp| {
            resp_clone.set(resp);
            d.destroy();
        });
        dialog.present();

        let ctx = glib::MainContext::default();
        while response.get() == gtk::ResponseType::None {
            ctx.iteration(true);
        }

        response.get() == gtk::ResponseType::Ok
    }

    /// Update the tracked path and display label for one pane.
    fn set_pane_file_metadata(&self, pane: usize, gfile: &gio::File) {
        if pane >= self.num_panes {
            return;
        }
        if pane < self.file_paths.borrow().len() {
            self.file_paths.borrow_mut()[pane] = Some(gfile.clone());
        }
        if let Some(path) = gfile.path() {
            let path_str = path.to_string_lossy().into_owned();
            if let Some(name) = path.file_name() {
                if pane < self.labels.borrow().len() {
                    self.labels.borrow_mut()[pane] = name.to_string_lossy().into_owned();
                }
            }
            self.panes[pane].file_label.set_path(&path_str);
        }
    }

    /// Check that a dropped path is a readable regular file.
    fn preflight_drop_file(gfile: &gio::File) -> Result<(), String> {
        if gfile.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
            != gio::FileType::Regular
        {
            return Err(tr!("Not a regular file").into_owned());
        }
        let path = gfile
            .path()
            .ok_or_else(|| tr!("File has no local path").into_owned())?;
        let path_str = path.to_string_lossy().into_owned();
        crate::utils::encoding::read_text_with_encoding(&path_str, None)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Replace the file shown in one pane.
    ///
    /// Returns `false` when the drop cannot be handled in place (detached page,
    /// merge output, invalid pane, directory/non-regular file), allowing the
    /// caller to fall back to the application-level drop handler. Returns
    /// `true` after a replacement, a cancelled confirmation, or a handled load
    /// error.
    pub fn replace_pane_file(&self, pane: usize, gfile: &gio::File) -> bool {
        if self.container.root().is_none()
            || self.merge_output.borrow().is_some()
            || pane >= self.num_panes
            || gfile.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
                != gio::FileType::Regular
        {
            return false;
        }

        if let Err(error) = Self::preflight_drop_file(gfile) {
            self.panes[pane]
                .msgarea
                .show_error(&tr!("Error loading file: {error}").replace("{error}", &error));
            return true;
        }

        if !self.confirm_discard(&[pane]) {
            return true;
        }

        // Re-check after the modal dialog in case the page was detached.
        if self.container.root().is_none() || self.merge_output.borrow().is_some() {
            return false;
        }

        self.loading.set(true);
        self.undo_sequence.clear();
        let result = self.load_file_sync_checked(pane, gfile, None);
        self.loading.set(false);

        match result {
            Ok(_) => {
                self.set_pane_file_metadata(pane, gfile);
                self.panes[pane].msgarea.hide();
                self.panes[pane].buffer.set_modified(false);
                self.compute_diff();
            }
            Err(error) => {
                self.panes[pane]
                    .msgarea
                    .show_error(&tr!("Error loading file: {error}").replace("{error}", &error));
            }
        }
        true
    }

    /// Replace every pane's file after confirming unsaved changes once.
    ///
    /// Returns `false` when the drop cannot be handled in place; see
    /// [`Self::replace_pane_file`] for the handled/not-handled contract.
    pub fn replace_all_files(&self, gfiles: &[gio::File]) -> bool {
        if self.container.root().is_none()
            || self.merge_output.borrow().is_some()
            || gfiles.len() != self.num_panes
        {
            return false;
        }
        if gfiles.iter().any(|gfile| {
            gfile.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
                != gio::FileType::Regular
        }) {
            return false;
        }

        for (i, gfile) in gfiles.iter().enumerate() {
            if let Err(error) = Self::preflight_drop_file(gfile) {
                self.panes[i]
                    .msgarea
                    .show_error(&tr!("Error loading file: {error}").replace("{error}", &error));
                return true;
            }
        }

        let all_panes: Vec<usize> = (0..self.num_panes).collect();
        if !self.confirm_discard(&all_panes) {
            return true;
        }
        if self.container.root().is_none() || self.merge_output.borrow().is_some() {
            return false;
        }

        self.loading.set(true);
        self.undo_sequence.clear();
        let mut detected_langs = Vec::with_capacity(self.num_panes);
        for (i, gfile) in gfiles.iter().enumerate() {
            match self.load_file_sync_checked(i, gfile, None) {
                Ok(lang) => {
                    detected_langs.push(lang);
                    self.set_pane_file_metadata(i, gfile);
                    self.panes[i].msgarea.hide();
                    self.panes[i].buffer.set_modified(false);
                }
                Err(error) => {
                    self.loading.set(false);
                    self.panes[i]
                        .msgarea
                        .show_error(&tr!("Error loading file: {error}").replace("{error}", &error));
                    self.compute_diff();
                    return true;
                }
            }
        }
        self.loading.set(false);
        self.unify_languages(&detected_langs);
        self.compute_diff();
        true
    }

    /// Install file drop targets on the panes, filename labels, overview maps,
    /// and page container.
    ///
    /// `fallback` opens a new comparison when a drop cannot be handled in place.
    pub fn install_drop_targets(self: &Rc<Self>, fallback: FileDropFallback) {
        if self.drops_enabled.get() || self.merge_output.borrow().is_some() {
            return;
        }

        *self.drop_fallback.borrow_mut() = Some(fallback);
        let weak = Rc::downgrade(self);

        let add_target = |widget: &gtk::Widget, area: FileDropArea| {
            let target = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
            target.set_types(&[gdk::FileList::static_type(), gio::File::static_type()]);
            let weak = weak.clone();
            target.connect_drop(move |_, value, _, _| {
                let Some(fd) = weak.upgrade() else {
                    return false;
                };
                let Some(files) = files_from_drop_value(value) else {
                    return false;
                };
                fd.drop_files(&files, area)
            });
            widget.add_controller(target);
        };

        for (i, pane) in self.panes.iter().enumerate().take(self.num_panes) {
            add_target(
                pane.scrolled.upcast_ref::<gtk::Widget>(),
                FileDropArea::Pane(i),
            );
            add_target(pane.view.upcast_ref::<gtk::Widget>(), FileDropArea::Pane(i));
            add_target(pane.file_label.widget(), FileDropArea::Pane(i));
        }
        for (i, map) in self.diff_maps.iter().enumerate() {
            add_target(
                map.widget().upcast_ref::<gtk::Widget>(),
                FileDropArea::Overview(i),
            );
        }
        add_target(
            self.container.upcast_ref::<gtk::Widget>(),
            FileDropArea::Common,
        );

        self.drops_enabled.set(true);
    }

    /// Handle a file drop landed on `area`.
    ///
    /// Returns `true` when the drop was handled (replacement, cancelled
    /// confirmation, handled load error, or successful app fallback). Returns
    /// `false` only when neither in-page replacement nor fallback accepted it.
    pub fn drop_files(&self, files: &[gio::File], area: FileDropArea) -> bool {
        if files.is_empty()
            || !self.drops_enabled.get()
            || self.container.root().is_none()
            || self.merge_output.borrow().is_some()
        {
            return false;
        }

        let has_non_regular = files.iter().any(|gfile| {
            gfile.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
                != gio::FileType::Regular
        });
        let action = if has_non_regular {
            FileDropAction::OpenNew
        } else {
            resolve_file_drop(area, files.len(), self.num_panes).unwrap_or(FileDropAction::OpenNew)
        };

        let handled = match action {
            FileDropAction::ReplacePane(pane) => files
                .first()
                .is_some_and(|gfile| self.replace_pane_file(pane, gfile)),
            FileDropAction::ReplaceAll => self.replace_all_files(files),
            FileDropAction::OpenNew => false,
        };

        if handled {
            return true;
        }
        self.invoke_fallback(files)
    }

    /// Invoke the application-level fallback without holding its `RefCell` borrow.
    fn invoke_fallback(&self, files: &[gio::File]) -> bool {
        let fallback = self.drop_fallback.borrow().as_ref().cloned();
        fallback.map(|cb| cb(files)).unwrap_or(false)
    }

    /// Set the output file path for merge operations.
    pub fn set_merge_output_file(&self, path: &str) {
        self.merge_output.replace(Some(path.to_owned()));
    }

    /// Set display labels for each pane.
    pub fn set_labels(&self, labels: &[String]) {
        let mut lbls = self.labels.borrow_mut();
        for (i, label) in labels.iter().enumerate() {
            if i < lbls.len() {
                lbls[i] = label.clone();
                self.panes[i].file_label.set_path(label);
            }
        }
    }

    /// Apply the configured font to all panes.
    ///
    /// When `use_system_font` is true the monospace font is read from the
    /// system (Windows: "Consolas 12", Linux: GSettings monospace-font-name).
    /// Otherwise the `custom_font` string (e.g. "Consolas 12") is applied.
    /// Font is applied via CSS provider since GTK4 removed `override_font`.
    pub fn set_font(&self, use_system: bool, custom: &str) {
        let font_str = if use_system {
            get_system_monospace_font()
        } else if !custom.is_empty() {
            custom.to_string()
        } else {
            "monospace 12".to_string()
        };
        // Parse with Pango to extract family and size, then build proper
        // CSS (Pango's `to_string()` format is NOT valid CSS).
        let desc = pango::FontDescription::from_string(&font_str);
        let family = desc.family().unwrap_or_else(|| "monospace".into());
        let size_pt = desc.size() / pango::SCALE;
        let font_css = if size_pt > 0 {
            format!("textview {{ font-family: {family}; font-size: {size_pt}pt; }}")
        } else {
            format!("textview {{ font-family: {family}; }}")
        };
        let provider = gtk::CssProvider::new();
        provider.load_from_data(&font_css);
        for pane in &self.panes {
            pane.view
                .style_context()
                .add_provider(&provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
    }

    /// Enable or disable blank-line ignoring during diff computation.
    pub fn set_ignore_blanks(&self, ignore: bool) {
        self.ignore_blank_lines.set(ignore);
    }

    /// Compile text filter patterns from user settings.
    ///
    /// Updates the cached patterns and refreshes visual dimming. This method
    /// does not recompute the diff; callers must invoke [`Self::compute_diff`]
    /// after changing the patterns (currently done by `apply_settings`).
    pub fn set_text_filter_patterns(&self, patterns: &[String]) {
        use regex::bytes::Regex;
        let mut compiled = Vec::new();
        for p in patterns {
            if let Ok(re) = Regex::new(p) {
                compiled.push(re);
            }
        }
        self.text_filter_patterns.replace(compiled);
        self.apply_text_dimming();
    }

    /// Apply dimming tags to matching text regions in all panes.
    ///
    /// Uses the cached compiled regex patterns to find matching byte ranges.
    /// The engine reports byte offsets, but GTK text iterators count
    /// characters, so the ranges are converted with
    /// `dim_ranges_to_char_offsets` before the `dimmed` tag is applied.
    fn apply_text_dimming(&self) {
        let patterns = self.text_filter_patterns.borrow();

        for pane in &self.panes {
            let buffer = &pane.buffer;
            let tag_table = buffer.tag_table();

            let start_iter = buffer.start_iter();
            let end_iter = buffer.end_iter();

            // Clear existing dimmed tags even when filters are disabled, so
            // stale highlighting does not survive a settings change.
            if let Some(tag) = tag_table.lookup("dimmed") {
                buffer.remove_tag(&tag, &start_iter, &end_iter);
            }

            if patterns.is_empty() {
                continue;
            }

            // Ensure the dimmed tag exists
            if tag_table.lookup("dimmed").is_none() {
                let tag = gtk::TextTag::builder()
                    .name("dimmed")
                    .foreground_rgba(&gdk::RGBA::new(0.5, 0.5, 0.5, 0.4))
                    .build();
                tag_table.add(&tag);
            }

            // Get full buffer content as bytes and compute dim ranges
            let text = buffer.text(&start_iter, &end_iter, false).to_string();
            let content = text.as_bytes();
            let (_filtered, byte_ranges) =
                crate::utils::text_filter::apply_text_filters(content, &patterns);
            let dim_ranges =
                crate::utils::text_filter::dim_ranges_to_char_offsets(&text, &byte_ranges);

            // Apply dimmed tags to matching ranges
            if let Some(tag) = tag_table.lookup("dimmed") {
                for range in &dim_ranges {
                    let s = buffer.iter_at_offset(range.start as i32);
                    let e = buffer.iter_at_offset(range.end as i32);
                    if s.offset() < e.offset() {
                        buffer.apply_tag(&tag, &s, &e);
                    }
                }
            }
        }
    }

    /// Show or hide the link-map bezier connectors between panes.
    pub fn set_show_connectors(&self, show: bool) {
        self.show_connectors.set(show);
        for lm in &self.link_maps {
            lm.widget().set_visible(show);
        }
    }

    /// Show or hide the right-hand overview (chunk) map.
    pub fn set_show_overview_map(&self, show: bool) {
        self.overview_map_box.set_visible(show);
    }

    /// Set the inline diff mode ("characters", "tokens", or "none").
    pub fn set_inline_diff_mode(&self, mode: &str) {
        self.inline_diff_mode.replace(mode.to_string());
    }

    /// Start monitoring files for external changes.
    ///
    /// When a monitored file changes on disk, shows a reload prompt
    /// in the corresponding pane's message area.
    pub fn start_file_monitoring(&self) {
        for (pi, path) in self.file_paths.borrow().iter().enumerate() {
            if let Some(gfile) = path {
                self.monitor_pane_file(pi, gfile);
            }
        }
    }

    /// Stop all active file monitors.
    pub fn stop_file_monitoring(&self) {
        for monitor_opt in self.file_monitors.borrow_mut().iter_mut() {
            if let Some(m) = monitor_opt.take() {
                m.cancel();
            }
        }
    }

    /// Write the content of a pane's buffer to disk and mark it unmodified.
    ///
    /// Preserves the pane's detected encoding (mirrors the original Meld's
    /// `GtkSource.FileSaver`, which writes back in the buffer's encoding
    /// rather than always UTF-8).
    fn write_buffer_to_disk(&self, pane_idx: usize, path: &std::path::Path) {
        if pane_idx >= self.num_panes {
            return;
        }
        let buffer = &self.panes[pane_idx].buffer;
        let text = buffer_text_lines(buffer).join("\n");
        let encoding = self.encodings.borrow().get(pane_idx).cloned().flatten();
        let path_str = path.to_string_lossy().into_owned();
        match crate::utils::encoding::write_with_encoding(&path_str, &text, encoding.as_deref()) {
            Ok(()) => {
                self.undo_sequence.checkpoint(pane_idx);
                // Refresh the cached mtime so a subsequent save doesn't warn
                // about the change we just made ourselves.
                let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
                let mut mtimes = self.mtimes.borrow_mut();
                if pane_idx < mtimes.len() {
                    mtimes[pane_idx] = mtime;
                }
                drop(mtimes);
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy())
                    .unwrap_or_else(|| path.to_string_lossy().into());
                self.panes[pane_idx]
                    .msgarea
                    .show_info(&tr!("Saved {file}").replace("{file}", &name));
            }
            Err(e) => {
                self.panes[pane_idx]
                    .msgarea
                    .show_error(&tr!("Save failed: {error}").replace("{error}", &e.to_string()));
            }
        }
    }

    /// Show the "Save As" dialog for a specific pane.
    ///
    /// `pane_idx` is an explicit index (rather than the focused pane) so
    /// `action_save_all` can prompt for a filename when a modified pane has
    /// no file associated with it.
    fn save_as_pane(&self, pane_idx: usize) {
        if pane_idx >= self.num_panes {
            return;
        }
        let buffer = self.panes[pane_idx].buffer.clone();
        let msgarea = Rc::clone(&self.panes[pane_idx].msgarea);
        let file_paths = Rc::clone(&self.file_paths);
        let labels = Rc::clone(&self.labels);
        let encoding = self.encodings.borrow().get(pane_idx).cloned().flatten();
        let undo = Rc::clone(&self.undo_sequence);

        // Determine a suggested name for the file chooser.
        let suggested_name = file_paths
            .borrow()
            .get(pane_idx)
            .and_then(|f| f.as_ref())
            .and_then(|f| f.basename())
            .map(|b| b.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("pane_{}.txt", pane_idx + 1));

        // Pane-specific title, matching the original Meld.
        let title = match pane_idx {
            0 => tr!("Save Left Pane As"),
            1 if self.num_panes == 3 => tr!("Save Middle Pane As"),
            _ => tr!("Save Right Pane As"),
        };

        let dialog = gtk::FileDialog::builder()
            .title(title.as_ref())
            .initial_name(&suggested_name)
            .accept_label(tr!("_Save").as_ref())
            .build();

        dialog.save(
            self.container
                .root()
                .and_then(|r| r.downcast::<gtk::Window>().ok())
                .as_ref(),
            gio::Cancellable::NONE,
            move |result| {
                if let Ok(gfile) = result {
                    if let Some(path) = gfile.path() {
                        // Associate this file with the pane so future
                        // saves go directly to disk.
                        {
                            let mut fps = file_paths.borrow_mut();
                            if pane_idx < fps.len() {
                                fps[pane_idx] = Some(gfile);
                            }
                            let mut lbls = labels.borrow_mut();
                            if pane_idx < lbls.len() {
                                if let Some(name) = path.file_name() {
                                    lbls[pane_idx] = name.to_string_lossy().into_owned();
                                }
                            }
                        }
                        let text = buffer_text_lines(&buffer).join("\n");
                        let path_str = path.to_string_lossy().into_owned();
                        match crate::utils::encoding::write_with_encoding(
                            &path_str,
                            &text,
                            encoding.as_deref(),
                        ) {
                            Ok(()) => {
                                undo.checkpoint(pane_idx);
                                msgarea.show_info(
                                    &tr!("Saved {file}").replace(
                                        "{file}",
                                        &path
                                            .file_name()
                                            .map(|n| n.to_string_lossy())
                                            .unwrap_or_else(|| path.to_string_lossy().into()),
                                    ),
                                );
                            }
                            Err(e) => {
                                msgarea.show_error(
                                    &tr!("Save failed: {error}").replace("{error}", &e.to_string()),
                                );
                            }
                        }
                    }
                }
            },
        );
    }

    /// Return `true` if the file at `path` can be written to.
    ///
    /// A missing file is considered writable (it can be created), mirroring
    /// the original Meld's `writable` property.
    fn is_writable(path: &std::path::Path) -> bool {
        match std::fs::metadata(path) {
            Ok(meta) => !meta.permissions().readonly(),
            Err(_) => true,
        }
    }

    /// Return `true` if the file on disk still matches the mtime recorded when
    /// the pane was loaded or last saved (i.e. it hasn't been modified
    /// externally since).
    fn current_on_disk(&self, pane_idx: usize, path: &std::path::Path) -> bool {
        let stored = self.mtimes.borrow().get(pane_idx).cloned().flatten();
        match stored {
            Some(s) => std::fs::metadata(path)
                .and_then(|m| m.modified())
                .map(|c| c == s)
                .unwrap_or(true),
            None => true,
        }
    }

    /// Show a blocking confirmation dialog warning that the file changed on
    /// disk, and return `true` if the user chose "Save Anyway".
    fn confirm_overwrite(&self, path: &std::path::Path) -> bool {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_else(|| path.to_string_lossy().into());
        let parent = self
            .container
            .root()
            .and_then(|r| r.downcast::<gtk::Window>().ok());

        let dialog = gtk::MessageDialog::new(
            parent.as_ref(),
            gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
            gtk::MessageType::Warning,
            gtk::ButtonsType::None,
            tr!("File {file} has changed on disk since it was opened").replace("{file}", &name),
        );
        dialog.set_secondary_text(Some(&tr!(
            "If you save it, any external changes will be lost."
        )));
        dialog.add_button(&tr!("Don’t Save"), gtk::ResponseType::Cancel);
        dialog.add_button(&tr!("Save Anyway"), gtk::ResponseType::Ok);

        let response = Rc::new(Cell::new(gtk::ResponseType::None));
        let resp_clone = Rc::clone(&response);
        dialog.connect_response(move |d, resp| {
            resp_clone.set(resp);
            d.destroy();
        });
        dialog.present();

        let ctx = glib::MainContext::default();
        while response.get() == gtk::ResponseType::None {
            ctx.iteration(true);
        }

        response.get() == gtk::ResponseType::Ok
    }

    /// Save a pane, falling back to "Save As" when it has no file or the file
    /// is read-only (mirrors the original Meld's `save_file`).
    fn save_pane(&self, pane_idx: usize) {
        if pane_idx >= self.num_panes {
            return;
        }
        let path_opt = self
            .file_paths
            .borrow()
            .get(pane_idx)
            .and_then(|f| f.as_ref())
            .and_then(|f| f.path());
        match path_opt {
            Some(path) if Self::is_writable(&path) => {
                self.do_save_file(pane_idx, &path, false);
            }
            _ => {
                // No file or read-only → Save As.
                self.save_as_pane(pane_idx);
            }
        }
    }

    /// Write a pane to disk, first warning if the file changed externally
    /// (mirrors the original Meld's `_do_save_file`).
    fn do_save_file(&self, pane_idx: usize, path: &std::path::Path, force_overwrite: bool) {
        if !force_overwrite && !self.current_on_disk(pane_idx, path) {
            if self.confirm_overwrite(path) {
                self.do_save_file(pane_idx, path, true);
            }
            return;
        }
        self.write_buffer_to_disk(pane_idx, path);
    }

    /// Set file paths and restart monitoring.
    pub fn set_monitored_files(&self, files: &[Option<gio::File>]) {
        self.stop_file_monitoring();
        let mut paths = self.file_paths.borrow_mut();
        for (i, f) in files.iter().enumerate() {
            if i < paths.len() {
                paths[i] = f.clone();
            }
        }
        drop(paths);
        self.start_file_monitoring();
    }

    fn monitor_pane_file(&self, pane: usize, gfile: &gio::File) {
        let Ok(monitor) = gfile.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
        else {
            return;
        };
        let msgarea = Rc::clone(&self.panes[pane].msgarea);
        let file_name = gfile
            .basename()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| tr!("Unknown").into_owned());

        self.file_monitors.borrow_mut()[pane] = Some(monitor.clone());

        // Reloading re-reads the file from disk into the buffer; the
        // buffer's `changed` handler then recomputes the diff (mirrors the
        // original Meld's "File has changed on disk" Reload action).
        let buffer = self.panes[pane].buffer.clone();
        let statusbar = Rc::clone(&self.panes[pane].statusbar);
        let pane_msgarea = Rc::clone(&self.panes[pane].msgarea);
        let gfile_reload = gfile.clone();

        let msgarea_weak = Rc::downgrade(&msgarea);
        monitor.connect_changed(move |_monitor, _f, _other, event| {
            if let Some(msgarea) = msgarea_weak.upgrade() {
                if event == gio::FileMonitorEvent::ChangesDoneHint {
                    let msg = tr!("File {file} has changed on disk").replace("{file}", &file_name);
                    let buffer_cb = buffer.clone();
                    let statusbar_cb = statusbar.clone();
                    let msgarea_cb = pane_msgarea.clone();
                    let gfile_cb = gfile_reload.clone();
                    msgarea.show_warning_action(&msg, &tr!("Reload"), move || {
                        let _ = load_file_into_buffer(
                            &buffer_cb,
                            &statusbar_cb,
                            &msgarea_cb,
                            &gfile_cb,
                            None,
                        );
                    });
                }
            }
        });
    }
}

/// Load `gfile` from disk into `buffer`, detecting the source language.
///
/// Mirrors Python Meld's `LanguageManager.get_language_from_file()` and the
/// load path of `FileDiff::set_files`; also used by the Reload action shown
/// when a file changes on disk.  Returns the detected language (if any).
///
/// The language is set on the buffer **before** the text is loaded so that
/// GtkSourceView applies syntax highlighting during text insertion.
fn load_file_into_buffer(
    buffer: &gsv::Buffer,
    statusbar: &StatusBar,
    msgarea: &MsgArea,
    gfile: &gio::File,
    preferred: Option<&str>,
) -> (Option<gsv::Language>, String) {
    // Step 1: detect the source language BEFORE loading text so
    // that GtkSourceView can apply syntax highlighting during
    // text insertion (mirrors the original Meld order).
    let (lang, _) = detect_pane_language(buffer, statusbar, gfile);

    // Step 2: load file content (language already set, so highlighting
    // is applied during text insertion).
    let path_str = gfile
        .path()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut encoding_name = String::from("UTF-8");
    match crate::utils::encoding::read_text_with_encoding(&path_str, preferred) {
        Ok((content, encoding)) => {
            buffer.set_text(&content);
            buffer.set_modified(false);
            statusbar.set_encoding(&encoding);
            buffer.place_cursor(&buffer.start_iter());
            encoding_name = encoding;
        }
        Err(e) => {
            msgarea
                .show_error(&tr!("Error loading file: {error}").replace("{error}", &e.to_string()));
        }
    }

    (lang, encoding_name)
}

/// Detect a file's GtkSourceView language and apply it to `buffer`/`statusbar`.
fn detect_pane_language(
    buffer: &gsv::Buffer,
    statusbar: &StatusBar,
    gfile: &gio::File,
) -> (Option<gsv::Language>, String) {
    let lang_mgr = gsv::LanguageManager::default();
    let content_type: Option<String> = gfile
        .query_info(
            "standard::content-type",
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        )
        .ok()
        .and_then(|info| info.content_type())
        .map(|ct| ct.to_string());

    let basename = gfile.basename().map(|b| b.to_string_lossy().into_owned());
    let basename_str: Option<&str> = basename.as_deref();

    // Two-stage detection (mirrors Python Meld's LanguageManager):
    // 1. Use basename + content type (most reliable)
    // 2. Fall back to filename-only guess.
    let detected = match content_type.as_deref() {
        Some(ct) => lang_mgr.guess_language(basename_str, Some(ct)),
        None => lang_mgr.guess_language(basename_str, None),
    };

    // `lang_name` stays untranslated: it is compared below to detect the
    // "no language detected" case. The status bar shows the translated form.
    let (lang_name, display_name) = match &detected {
        Some(lang) => {
            buffer.set_language(Some(lang));
            let name = lang.name().to_string();
            (name.clone(), name)
        }
        None => {
            buffer.set_language(None);
            ("Plain Text".to_string(), tr!("Plain Text").into_owned())
        }
    };
    statusbar.set_language(&display_name);

    let lang = if lang_name == "Plain Text" {
        None
    } else {
        detected
    };

    (lang, display_name)
}

/// Checked variant of [`load_file_into_buffer`] for pane replacement.
///
/// Reads the file before mutating the buffer/status bar, so a failed load
/// leaves the pane's existing content and path untouched.
fn load_file_into_buffer_checked(
    buffer: &gsv::Buffer,
    statusbar: &StatusBar,
    gfile: &gio::File,
    preferred: Option<&str>,
) -> Result<(Option<gsv::Language>, String), String> {
    let path = gfile
        .path()
        .ok_or_else(|| tr!("File has no local path").into_owned())?;
    let path_str = path.to_string_lossy().into_owned();
    let (content, encoding) = crate::utils::encoding::read_text_with_encoding(&path_str, preferred)
        .map_err(|e| e.to_string())?;

    let (lang, _) = detect_pane_language(buffer, statusbar, gfile);
    buffer.set_text(&content);
    buffer.set_modified(false);
    statusbar.set_encoding(&encoding);
    buffer.place_cursor(&buffer.start_iter());

    Ok((lang, encoding))
}

fn get_system_monospace_font() -> String {
    #[cfg(target_os = "windows")]
    {
        return "Consolas 12".to_string();
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(src) = gio::SettingsSchemaSource::default() {
            if src.lookup("org.gnome.desktop.interface", true).is_some() {
                let settings = gio::Settings::new("org.gnome.desktop.interface");
                let name = settings.string("monospace-font-name");
                if !name.is_empty() {
                    return name.to_string();
                }
            }
        }
        "monospace 12".to_string()
    }
}

impl FileDiff {
    /// (Re)compute the diff between panes 0 and 1 and update
    /// highlights, gutters, and link maps.
    pub fn compute_diff(&self) {
        if self.num_panes < 2 {
            return;
        }

        let patterns = self.text_filter_patterns.borrow().clone();
        let text_a = crate::utils::text_filter::filter_lines_preserving_count(
            buffer_text_lines(&self.panes[0].buffer),
            &patterns,
        );
        let text_b = crate::utils::text_filter::filter_lines_preserving_count(
            buffer_text_lines(&self.panes[1].buffer),
            &patterns,
        );

        let chunks = Rc::clone(&self.chunks);
        let line_cache = Rc::clone(&self.line_cache);
        let gutters = self.gutters.clone();
        let link_maps = self.link_maps.clone();
        let shared_msgarea = Rc::clone(&self.shared_msgarea);
        let inline_cache = Rc::clone(&self.inline_cache);
        let inline_diff_mode = Rc::clone(&self.inline_diff_mode);
        let large_file_notice: Rc<Cell<Option<u64>>> = Rc::new(Cell::new(None));
        let overlays: Vec<gtk::DrawingArea> = self
            .panes
            .iter()
            .map(|p| p.insert_overlay.clone())
            .collect();
        let diff_maps = self.diff_maps.clone();
        let line_gutters: Vec<ChunkGutterRenderer> =
            self.panes.iter().map(|p| p.line_gutter.clone()).collect();
        let panes: Vec<_> = (0..self.num_panes.min(2))
            .map(|i| {
                (
                    self.panes[i].buffer.clone(),
                    self.panes[i].buffer.tag_table(),
                )
            })
            .collect();

        // Large comparisons run on the background thread but can take a long
        // time; show a notice so the window does not look hung.  The banner is
        // a single slot, so only reveal it when nothing else is displayed; the
        // completion handler below replaces or hides it.
        let msg_token_at_start = self.shared_msgarea.notice_token();
        let had_message_at_start = self.shared_msgarea.is_revealed();
        if text_a.len().max(text_b.len()) > crate::diff::diff_state::LARGE_FILE_LINES
            && !had_message_at_start
        {
            self.shared_msgarea
                .show_info_dismissable(&tr!("Comparing a very large file, this may take a while."));
            large_file_notice.set(Some(self.shared_msgarea.notice_token()));
        }

        let large_file_notice = Rc::clone(&large_file_notice);

        // No callback fires when both sides are empty (schedule_diff returns
        // early), so a pending busy state must be cleared explicitly.
        self.set_busy(!(text_a.is_empty() && text_b.is_empty()));
        if text_a.is_empty() && text_b.is_empty() {
            self.highlighter.refresh(None);
        }

        let busy = Rc::clone(&self.busy);
        let busy_watch = Rc::clone(&self.busy_watch);
        let saved_cursors = Rc::clone(&self.saved_cursors);
        let busy_clear_source = Rc::clone(&self.busy_clear_source);
        let busy_views: Vec<gsv::View> = self.panes.iter().map(|p| p.view.clone()).collect();
        let busy_container = self.container.clone();

        let diff_state = Rc::clone(&self.diff_state);
        let scheduler = Rc::clone(&self.diff_state);
        let inline_job_source = Rc::clone(&self.inline_job_source);
        let inline_progress = Rc::clone(&self.inline_progress);

        let total_lines = text_a.len().max(text_b.len());
        inline_progress.set(if text_a.is_empty() && text_b.is_empty() {
            1.0
        } else {
            0.0
        });
        for dm in &self.diff_maps {
            dm.queue_draw();
        }

        let ignore_blank_lines_now = self.ignore_blank_lines.get();
        let highlighter = Rc::downgrade(&self.highlighter);
        scheduler.borrow_mut().schedule_diff(
            text_a,
            text_b,
            ignore_blank_lines_now,
            Box::new(move |result: DiffResult| {
                let DiffResult {
                    chunks: final_chunks,
                    text_a,
                    text_b,
                    is_empty,
                    is_identical,
                    line_cache: computed_line_cache,
                } = result;

                clear_diff_tags_single(&panes[0].0, &panes[0].1);
                clear_diff_tags_single(&panes[1].0, &panes[1].1);
                ensure_diff_tags(&panes[0].1);
                ensure_diff_tags(&panes[1].1);

                apply_diff_tags_to_buffer(&panes[0].0, &panes[0].1, 0, &final_chunks);
                apply_diff_tags_to_buffer(&panes[1].0, &panes[1].1, 1, &final_chunks);

                let generation = diff_state.borrow().generation();
                schedule_inline_highlights(
                    &final_chunks,
                    [panes[0].0.clone(), panes[1].0.clone()],
                    [panes[0].1.clone(), panes[1].1.clone()],
                    Rc::clone(&inline_cache),
                    inline_diff_mode.borrow().clone(),
                    generation,
                    Rc::clone(&diff_state),
                    Rc::clone(&inline_job_source),
                    Rc::clone(&inline_progress),
                    total_lines,
                    diff_maps.clone(),
                );

                for gutter in &gutters {
                    gutter.set_chunks(&final_chunks);
                }

                for lm in &link_maps {
                    lm.update_line_counts(text_a.len(), text_b.len());
                    lm.update_chunks(&final_chunks);
                }

                *line_cache.borrow_mut() = computed_line_cache;

                *chunks.borrow_mut() = final_chunks;

                for ov in &overlays {
                    ov.queue_draw();
                }
                for dm in &diff_maps {
                    dm.queue_draw();
                }
                for g in &line_gutters {
                    g.set_chunks(&chunks.borrow());
                }
                if let Some(highlighter) = highlighter.upgrade() {
                    highlighter.refresh_from_cursor();
                }

                if is_empty {
                    shared_msgarea.show_info(&tr!("Enter text to compare files"));
                } else if is_identical {
                    shared_msgarea.show_info_dismissable(&tr!("Files are identical"));
                } else if let Some(token) = large_file_notice.get() {
                    // Only clear the notice this diff put up; another message
                    // (encoding warning, saved, …) may have replaced it.
                    shared_msgarea.hide_if_current(token);
                } else if !had_message_at_start
                    && shared_msgarea.notice_token() == msg_token_at_start
                {
                    // Nothing was displayed when the diff started and nothing
                    // replaced it while it ran: safe to clear a stale banner
                    // (matches the previous behaviour).  If a message already
                    // existed or appeared meanwhile, leave it alone.
                    shared_msgarea.hide();
                }

                defer_busy_clear(
                    Rc::clone(&busy),
                    Rc::clone(&busy_watch),
                    busy_views.clone(),
                    busy_container.clone(),
                    Rc::clone(&saved_cursors),
                    Rc::clone(&busy_clear_source),
                    Rc::clone(&inline_progress),
                );
            }),
        );

        // Apply text filter dimming (runs immediately; doesn't block diff)
        self.apply_text_dimming();
    }

    /// Return a clone of the currently selected change chunk, if any.
    fn current_chunk(&self) -> Option<Chunk> {
        let idx = self.current_chunk_idx.get()?;
        self.chunks.borrow().get(idx).cloned()
    }

    /// Orient a 2-pane chunk so `start_a`/`end_a` refer to `src` and
    /// `start_b`/`end_b` refer to `dst`.
    fn orient_chunk(chunk: &Chunk, src: usize, dst: usize) -> Chunk {
        if src < dst {
            chunk.clone()
        } else {
            Chunk {
                start_a: chunk.start_b,
                end_a: chunk.end_b,
                start_b: chunk.start_a,
                end_b: chunk.end_a,
                op: chunk.op,
            }
        }
    }

    /// Resolve source/destination panes for a per-change push/copy action.
    ///
    /// `self.chunks` is always a 2-pane diff between panes 0 and 1 (see
    /// `compute_diff`), so per-change actions are only defined in 2-pane mode.
    fn resolve_action_panes(&self, push_left: bool) -> Option<(usize, usize)> {
        if self.num_panes != 2 {
            return None;
        }
        Some(if push_left { (1, 0) } else { (0, 1) })
    }

    /// Invoke the registered change-action watch, if any.
    fn notify_change_action_watch(&self) {
        if let Some(cb) = self.change_action_watch.borrow().as_ref() {
            cb();
        }
    }

    /// Update the page busy state, its pane cursors, and the busy watch.
    fn set_busy(&self, value: bool) {
        // Starting new work must cancel a pending "clear busy" timer so it
        // cannot hide the indicator mid-computation.
        if value {
            if let Some(id) = self.busy_clear_source.borrow_mut().take() {
                id.remove();
            }
        }
        let views: Vec<gsv::View> = self.panes.iter().map(|p| p.view.clone()).collect();
        set_busy_state(
            &self.busy,
            &self.busy_watch,
            &views,
            &self.container,
            &self.saved_cursors,
            value,
        );
    }

    /// Compute per-change action sensitivity for the focused pane/chunk.
    fn compute_change_action_sensitivity(&self) -> ChangeActionSensitivity {
        let mut states = ChangeActionSensitivity::default();
        if self.num_panes != 2 {
            return states;
        }
        let Some(chunk) = self.current_chunk() else {
            return states;
        };
        if chunk.op == DiffOp::Equal {
            return states;
        }

        let focused = self.focused_pane.get().min(self.num_panes - 1);
        let left_editable = self.panes[0].view.is_editable();
        let right_editable = self.panes[1].view.is_editable();

        // Meld 2-pane: push sensitivity is the destination pane's editability.
        states.push_left = left_editable;
        states.push_right = right_editable;

        if focused == 0 {
            states.delete = left_editable && matches!(chunk.op, DiffOp::Delete | DiffOp::Replace);
            states.copy_left_up = false;
            states.copy_left_down = false;
            states.copy_right_up = right_editable && chunk.op == DiffOp::Replace;
            states.copy_right_down = right_editable && chunk.op == DiffOp::Replace;
        } else {
            states.delete = right_editable && matches!(chunk.op, DiffOp::Insert | DiffOp::Replace);
            states.copy_left_up = left_editable && chunk.op == DiffOp::Replace;
            states.copy_left_down = left_editable && chunk.op == DiffOp::Replace;
            states.copy_right_up = false;
            states.copy_right_down = false;
        }

        states
    }

    /// Shared implementation for the four copy-chunk toolbar actions.
    fn copy_current_change(&self, push_left: bool, copy_up: bool) {
        let Some((src, dst)) = self.resolve_action_panes(push_left) else {
            return;
        };
        let Some(chunk) = self.current_chunk() else {
            return;
        };
        self.copy_chunk(src, dst, &Self::orient_chunk(&chunk, src, dst), copy_up);
        self.notify_change_action_watch();
    }

    /// Push the chunk at the given index from source to target pane.
    /// `push_left` determines direction: true = leftward, false = rightward.
    pub fn push_chunk(&self, chunk_idx: usize, push_left: bool) {
        let chunks = self.chunks.borrow();
        if chunk_idx >= chunks.len() {
            return;
        }
        let chunk = chunks[chunk_idx].clone();
        drop(chunks);

        let (src, dst) = if push_left { (1, 0) } else { (0, 1) };

        let chunk = if src > dst {
            Chunk {
                start_a: chunk.start_b,
                end_a: chunk.end_b,
                start_b: chunk.start_a,
                end_b: chunk.end_a,
                op: chunk.op,
            }
        } else {
            chunk
        };

        if matches!(chunk.op, DiffOp::Delete | DiffOp::Replace) {
            self.replace_chunk(src, dst, &chunk);
        } else if chunk.op == DiffOp::Insert && push_left {
            // "Push left" an insert = delete from right pane
            self.delete_chunk(1, &chunk);
        }
    }

    /// Merge all non-conflicting changes from one side.
    /// `push_left`: true = merge all from right to left.
    pub fn merge_all_non_conflicting(&self, push_left: bool) {
        let chunks = self.chunks.borrow().clone();
        let (src, dst) = if push_left { (1, 0) } else { (0, 1) };

        for (_i, chunk) in chunks.iter().enumerate() {
            let chunk = if src > dst {
                Chunk {
                    start_a: chunk.start_b,
                    end_a: chunk.end_b,
                    start_b: chunk.start_a,
                    end_b: chunk.end_a,
                    op: chunk.op,
                }
            } else {
                chunk.clone()
            };

            match chunk.op {
                DiffOp::Replace | DiffOp::Delete => {
                    self.replace_chunk(src, dst, &chunk);
                }
                DiffOp::Insert if push_left => {
                    self.delete_chunk(1, &chunk);
                }
                _ => {}
            }
        }
    }

    /// Delete the chunk at the given index from the specified pane.
    pub fn delete_chunk(&self, pane: usize, chunk: &Chunk) {
        if pane >= self.num_panes {
            return;
        }
        execute_delete(&self.panes[pane].buffer, chunk);
    }

    /// Replace the target pane's chunk content with the source pane's content.
    pub fn replace_chunk(&self, src: usize, dst: usize, chunk: &Chunk) {
        if src >= self.num_panes || dst >= self.num_panes {
            return;
        }
        execute_replace(&self.panes[src].buffer, &self.panes[dst].buffer, chunk);
    }

    /// Copy chunk content from source pane to destination pane.
    /// `copy_up`: if true, copy above the destination chunk; if false, copy below.
    pub fn copy_chunk(&self, src: usize, dst: usize, chunk: &Chunk, copy_up: bool) {
        if src >= self.num_panes || dst >= self.num_panes {
            return;
        }
        execute_copy(
            &self.panes[src].buffer,
            &self.panes[dst].buffer,
            chunk,
            copy_up,
        );
    }

    /// Navigate to the next or previous diff chunk (direction: +1 or -1).
    pub fn go_to_diff(&self, direction: i32) {
        let chunks = self.chunks.borrow();
        if chunks.is_empty() {
            return;
        }

        // Determine the cursor line in the focused pane.
        let fp = self.focused_pane.get().min(self.num_panes - 1);
        let buffer = &self.panes[fp].buffer;
        let cursor_line = {
            let cursor = buffer.cursor_position();
            let iter = buffer.iter_at_offset(cursor as i32);
            iter.line().max(0) as usize
        };

        // Resolve the adjacent non-Equal chunks using the focused pane's own
        // coordinate system. This mirrors Meld's per-pane line cache and avoids
        // the merged-coordinate ambiguity in `LineCache` that breaks navigation
        // when the two files have different line counts (inserts/deletes).
        let (prev, next) = adjacent_change_chunks(&chunks, fp, cursor_line);
        let target = if direction > 0 { next } else { prev };

        let Some(target) = target else {
            // No change in this direction; match Meld and stay put instead of
            // wrapping around.
            return;
        };

        let chunk = &chunks[target];
        self.current_chunk_idx.set(Some(target));

        // Propagate current chunk to link maps for visual highlight
        for lm in &self.link_maps {
            lm.set_current_chunk(Some(target));
        }

        // Scroll all panes to the chunk for synchronized context.
        let focused_pane = self.focused_pane.get().min(self.num_panes - 1);
        for pi in 0..self.num_panes {
            let target_line = if pi == 0 {
                chunk.start_a
            } else {
                chunk.start_b
            };
            self.scroll_to_line(pi, target_line);
        }

        // Paint the current chunk in all participating panes before the
        // fading orientation cue, so the fading tag keeps its priority.
        self.highlighter.refresh(Some(target));

        // Brief fading highlight for visual orientation. Use the focused pane's
        // coordinates so the highlight lands on the correct lines.
        {
            let buffer = &self.panes[focused_pane].buffer;
            let (hl_start_line, hl_end_line) = if focused_pane == 0 {
                (chunk.start_a, chunk.end_a)
            } else {
                (chunk.start_b, chunk.end_b)
            };
            let hl_start = iter_at_line_or_end(buffer, hl_start_line as i32);
            let hl_end = if hl_end_line > hl_start_line {
                iter_at_line_or_end(buffer, hl_end_line as i32)
            } else {
                iter_at_line_or_end(buffer, (hl_start_line + 1) as i32)
            };
            add_fading_highlight(buffer, &hl_start, &hl_end);
        }

        // `current_chunk_idx` changed, so refresh the toolbar action sensitivity
        // (push/copy/delete). Navigation does not rely on cursor-tracking's
        // watch, because `current_chunk_idx` was already set above and the
        // cursor move sees no index change.
        self.notify_change_action_watch();
    }

    /// Navigate to next/previous conflict (for merge views).
    pub fn go_to_conflict(&self, _direction: i32) {
        if self.num_panes < 3 {
            return;
        }
        // For 3-way merge, conflicts are marked as "replace" chunks
        // where both sides have changed.
        // This would require conflict detection from the 3-way merge engine.
        // For now, delegate to go_to_diff.
        self.go_to_diff(_direction);
    }

    /// Scroll the given pane to the specified line.
    fn scroll_to_line(&self, pane: usize, line: usize) {
        if pane >= self.num_panes {
            return;
        }
        let buffer = &self.panes[pane].buffer;
        // Clamp to the end iterator for zero-width changes at EOF (an Insert on
        // pane 0 or a Delete on pane 1), where the chunk's start equals the
        // buffer's line count. `iter_at_line_offset` returns `None` there and
        // would silently leave the cursor (and the next navigation) stuck.
        let iter = iter_at_line_or_end(buffer, line as i32);
        buffer.place_cursor(&iter);
        let mark = buffer.create_mark(Some("scroll_target"), &iter, true);
        self.panes[pane]
            .view
            .scroll_to_mark(&mark, 0.2, true, 0.0, 0.5);
    }

    /// Navigate to a specific line number in the focused pane.
    pub fn go_to_line(&self, line: u32) {
        let fp = self
            .focused_pane
            .get()
            .min(self.num_panes.saturating_sub(1));
        let line = line.saturating_sub(1) as usize; // Convert 1-based to 0-based
        self.scroll_to_line(fp, line);
    }

    /// Toggle read-only mode for a pane.
    pub fn set_pane_editable(&self, pane: usize, editable: bool) {
        if pane >= self.num_panes {
            return;
        }
        self.panes[pane].view.set_editable(editable);
    }

    fn apply_diff_tags(&self, pane: usize, chunks: &[Chunk]) {
        if pane >= self.panes.len() {
            return;
        }
        let buffer = &self.panes[pane].buffer;
        let tag_table = buffer.tag_table();

        // Clear existing diff tags
        clear_diff_tags_single(buffer, &tag_table);

        // Ensure tags exist
        ensure_diff_tags(&tag_table);

        // Get the other pane's buffer for inline diff
        let other_pane = if pane == 0 { 1 } else { 0 };
        let other_buffer = if other_pane < self.panes.len() {
            Some(&self.panes[other_pane].buffer)
        } else {
            None
        };

        // Apply tags for this pane
        let mut inline_budget = MAX_INLINE_LINE_PAIRS_PER_PASS;
        for chunk in chunks {
            let (start, end, tag_name) = match (&chunk.op, pane) {
                (DiffOp::Delete, 0) => (chunk.start_a, chunk.end_a, "diff-delete"),
                (DiffOp::Insert, 1) => (chunk.start_b, chunk.end_b, "diff-insert"),
                (DiffOp::Replace, 0) => (chunk.start_a, chunk.end_a, "diff-replace"),
                (DiffOp::Replace, 1) => (chunk.start_b, chunk.end_b, "diff-replace"),
                _ => continue,
            };

            log::debug!(
                "apply_tags: pane={}, op={:?}, tag={}, start={}, end={}",
                pane,
                chunk.op,
                tag_name,
                start,
                end
            );

            if start < end {
                // Apply line-level tag per-line.  For Replace chunks on import
                // lines we apply BOTH the line-level background (blue for
                // Replace) AND per-token inline tags (red/green for individual
                // identifiers) â€” matching Meld's original behaviour.  The
                // inline tags are applied after the loop by apply_inline_diff()
                // and their per-character backgrounds take visual precedence
                // over the line-level background for the changed identifiers.
                for line_num in start..end {
                    let ls = buffer.iter_at_line_offset(line_num as i32, 0);
                    let le = buffer.iter_at_line_offset((line_num + 1) as i32, 0);
                    if let (Some(ls), Some(le)) = (ls, le) {
                        if let Some(tag) = tag_table.lookup(tag_name) {
                            buffer.apply_tag(&tag, &ls, &le);
                        }
                    }
                }

                // For Replace chunks, also apply inline diff
                if chunk.op == DiffOp::Replace {
                    if let Some(other_buf) = other_buffer {
                        let mode = self.inline_diff_mode.borrow();
                        apply_inline_diff(
                            buffer,
                            other_buf,
                            &tag_table,
                            &chunk,
                            pane,
                            &self.inline_cache,
                            &mode,
                            &mut inline_budget,
                        );
                    }
                }
            }
        }
    }

    /// Apply inline diff tags for cross-line similarity matches.
    fn map_scroll_proportionally(
        master_view: &gsv::View,
        slave_view: &gsv::View,
        chunks: &[Chunk],
        master_value: f64,
        master_max: f64,
        from_pane: usize,
        to_pane: usize,
    ) -> f64 {
        let master_line_count = (master_view.buffer().line_count().max(1) - 1) as f64;
        let slave_line_count = (slave_view.buffer().line_count().max(1) - 1) as f64;
        let slave_scroll_max = slave_view
            .vadjustment()
            .map(|a| a.upper() - a.page_size())
            .unwrap_or(1.0)
            .max(1.0);

        crate::diff::scroll_map::proportional_scroll_target(
            master_value,
            master_max,
            master_line_count,
            slave_line_count,
            slave_scroll_max,
            chunks,
            from_pane,
            to_pane,
        )
    }

    fn sync_scroll(&self) {
        if self.panes.len() < 2 {
            return;
        }

        let scroll_lock: Rc<Cell<bool>> = Rc::new(Cell::new(false));
        // Honors the "Lock Scrolling" toggle: when locked, no pane follows
        // another on either axis.
        let lock_scrolling = Rc::clone(&self.lock_scrolling);

        // While a huge buffer is still being laid out, `vadjustment.upper()`
        // keeps growing. Mapping with a stale `upper` makes the slave pane
        // jump to a low line and then appear to jump back as it grows. Defer
        // synchronization until the upper values stop changing (issue #45).
        fn layout_is_growing(slot: &Rc<RefCell<(f64, f64)>>, u0: f64, u1: f64) -> bool {
            let mut last = slot.borrow_mut();
            let changed = (last.0 - u0).abs() > 1.0 || (last.1 - u1).abs() > 1.0;
            if changed {
                *last = (u0, u1);
            }
            changed
        }

        let adj0 = self.panes[0].view.vadjustment();
        let adj1 = self.panes[1].view.vadjustment();

        if let (Some(a0), Some(a1)) = (adj0, adj1) {
            let view0 = self.panes[0].view.clone();
            let view1 = self.panes[1].view.clone();
            let chunks = Rc::clone(&self.chunks);
            let lock = Rc::clone(&scroll_lock);
            let last_uppers = Rc::new(RefCell::new((a0.upper(), a1.upper())));

            // Pane 0 scroll → sync Pane 1 (master=0, slave=1)
            let a1_weak = a1.downgrade();
            let lock_0_to_1 = Rc::clone(&lock);
            let chunks_01 = Rc::clone(&chunks);
            let view0_01 = view0.clone();
            let view1_01 = view1.clone();
            let uppers_01 = Rc::clone(&last_uppers);
            let lock_scrolling_01 = Rc::clone(&lock_scrolling);
            a0.connect_value_changed(move |master_adj| {
                if lock_0_to_1.get() || lock_scrolling_01.get() {
                    return;
                }
                let Some(slave_adj) = a1_weak.upgrade() else {
                    return;
                };
                if layout_is_growing(&uppers_01, master_adj.upper(), slave_adj.upper()) {
                    return;
                }
                let new_val = FileDiff::map_scroll_proportionally(
                    &view0_01,
                    &view1_01,
                    &chunks_01.borrow(),
                    master_adj.value(),
                    master_adj.upper() - master_adj.page_size(),
                    0,
                    1,
                );
                if (slave_adj.value() - new_val).abs() > 0.5 {
                    lock_0_to_1.set(true);
                    slave_adj.set_value(new_val);
                    lock_0_to_1.set(false);
                }
            });

            // Pane 1 scroll → sync Pane 0 (master=1, slave=0)
            let a0_weak = a0.downgrade();
            let lock_1_to_0 = Rc::clone(&lock);
            let chunks_10 = Rc::clone(&chunks);
            let view0_10 = view0.clone();
            let view1_10 = view1.clone();
            let uppers_10 = Rc::clone(&last_uppers);
            let lock_scrolling_10 = Rc::clone(&lock_scrolling);
            a1.connect_value_changed(move |master_adj| {
                if lock_1_to_0.get() || lock_scrolling_10.get() {
                    return;
                }
                let Some(slave_adj) = a0_weak.upgrade() else {
                    return;
                };
                if layout_is_growing(&uppers_10, slave_adj.upper(), master_adj.upper()) {
                    return;
                }
                let new_val = FileDiff::map_scroll_proportionally(
                    &view1_10,
                    &view0_10,
                    &chunks_10.borrow(),
                    master_adj.value(),
                    master_adj.upper() - master_adj.page_size(),
                    1,
                    0,
                );
                if (slave_adj.value() - new_val).abs() > 0.5 {
                    lock_1_to_0.set(true);
                    slave_adj.set_value(new_val);
                    lock_1_to_0.set(false);
                }
            });
        }

        if self.panes.len() >= 3 {
            let adj1b = self.panes[1].view.vadjustment();
            let adj2 = self.panes[2].view.vadjustment();
            if let (Some(a1b), Some(a2)) = (adj1b, adj2) {
                let a1b_weak = a1b.downgrade();
                let lock3 = Rc::clone(&scroll_lock);
                let lock_scrolling_32 = Rc::clone(&lock_scrolling);
                a2.connect_value_changed(move |adj| {
                    if lock3.get() || lock_scrolling_32.get() {
                        return;
                    }
                    if let Some(target) = a1b_weak.upgrade() {
                        let v = adj.value();
                        if (target.value() - v).abs() > 0.5 {
                            lock3.set(true);
                            target.set_value(v);
                            lock3.set(false);
                        }
                    }
                });
                let a2_weak = a2.downgrade();
                let lock4 = Rc::clone(&scroll_lock);
                let lock_scrolling_12 = Rc::clone(&lock_scrolling);
                a1b.connect_value_changed(move |adj| {
                    if lock4.get() || lock_scrolling_12.get() {
                        return;
                    }
                    if let Some(target) = a2_weak.upgrade() {
                        let v = adj.value();
                        if (target.value() - v).abs() > 0.5 {
                            lock4.set(true);
                            target.set_value(v);
                            lock4.set(false);
                        }
                    }
                });
            }
        }

        // Horizontal scroll sync: copy the raw value across panes, mirroring
        // the original Meld's `_sync_hscroll`. Horizontal positions map 1:1 by
        // pixel, so no chunk-aware mapping is needed.
        let hscroll_lock: Rc<Cell<bool>> = Rc::new(Cell::new(false));
        let hadjustments: Vec<gtk::Adjustment> = self
            .panes
            .iter()
            .filter_map(|p| p.view.hadjustment())
            .collect();
        if hadjustments.len() >= 2 {
            for (i, master_adj) in hadjustments.iter().enumerate() {
                let slaves: Vec<_> = hadjustments
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .map(|(_, a)| a.downgrade())
                    .collect();
                let lock = Rc::clone(&hscroll_lock);
                let lock_scrolling_h = Rc::clone(&lock_scrolling);
                master_adj.connect_value_changed(move |adj| {
                    if lock.get() || lock_scrolling_h.get() {
                        return;
                    }
                    let value = crate::diff::scroll_map::horizontal_sync_value(
                        adj.value(),
                        adj.lower(),
                        adj.upper(),
                        adj.page_size(),
                    );
                    lock.set(true);
                    for slave_weak in &slaves {
                        if let Some(slave) = slave_weak.upgrade() {
                            let slave_value = crate::diff::scroll_map::horizontal_sync_value(
                                value,
                                slave.lower(),
                                slave.upper(),
                                slave.page_size(),
                            );
                            if (slave.value() - slave_value).abs() > 0.5 {
                                slave.set_value(slave_value);
                            }
                        }
                    }
                    lock.set(false);
                });
            }
        }
    }

    /// Update a save button's sensitivity from its buffer's modified flag.
    fn sync_save_button(buffer: &gsv::Buffer, button: &glib::WeakRef<gtk::Button>) {
        if let Some(button) = button.upgrade() {
            button.set_sensitive(buffer.is_modified());
        }
    }

    /// Keep each pane's save button enabled only while its buffer is modified.
    fn connect_save_button_sensitivity(&self) {
        for pane in &self.panes {
            let save_button = pane.save_button.downgrade();
            Self::sync_save_button(&pane.buffer, &save_button);
            pane.buffer.connect_modified_changed(move |buffer| {
                Self::sync_save_button(buffer, &save_button);
            });
        }
    }

    fn connect_save_buttons(&self) {
        for (i, pane) in self.panes.iter().enumerate() {
            let buffer = pane.buffer.clone();
            let msgarea = Rc::clone(&pane.msgarea);
            let file_paths = Rc::clone(&self.file_paths);
            let undo = Rc::clone(&self.undo_sequence);
            pane.save_button.connect_clicked(move |_| {
                if !buffer.is_modified() {
                    return;
                }
                let text = buffer_text_lines(&buffer).join("\n");
                if let Some(path) = file_paths
                    .borrow()
                    .get(i)
                    .and_then(|f| f.as_ref())
                    .and_then(|f| f.path())
                {
                    match std::fs::write(&path, &text) {
                        Ok(()) => {
                            undo.checkpoint(i);
                            msgarea.show_info(
                                &tr!("Saved {file}").replace(
                                    "{file}",
                                    &path
                                        .file_name()
                                        .map(|n| n.to_string_lossy())
                                        .unwrap_or_else(|| path.to_string_lossy().into()),
                                ),
                            );
                        }
                        Err(e) => {
                            msgarea.show_error(
                                &tr!("Save failed: {error}").replace("{error}", &e.to_string()),
                            );
                        }
                    }
                } else {
                    msgarea.show_info(&tr!("No file path to save to."));
                }
            });
        }
    }

    /// Wire Ctrl+S to save the currently focused pane.
    fn connect_save_shortcut(&self) {
        let focused = Rc::clone(&self.focused_pane);
        let file_paths = Rc::clone(&self.file_paths);
        let undo = Rc::clone(&self.undo_sequence);
        let panes: Vec<_> = self
            .panes
            .iter()
            .map(|p| (p.buffer.clone(), p.msgarea.clone()))
            .collect();

        let key_ctrl = gtk::EventControllerKey::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();

        key_ctrl.connect_key_pressed(move |_, keyval, _, modifier| {
            let is_ctrl = modifier.contains(gdk::ModifierType::CONTROL_MASK);
            let is_s =
                keyval.name().as_deref() == Some("s") || keyval.name().as_deref() == Some("S");

            if is_ctrl && is_s {
                let fp = focused.get().min(panes.len().saturating_sub(1));
                let (ref buffer, ref msgarea) = panes[fp];
                if buffer.is_modified() {
                    let text = buffer_text_lines(buffer).join("\n");
                    if let Some(path) = file_paths
                        .borrow()
                        .get(fp)
                        .and_then(|f| f.as_ref())
                        .and_then(|f| f.path())
                    {
                        match std::fs::write(&path, &text) {
                            Ok(()) => {
                                undo.checkpoint(fp);
                                let name = path
                                    .file_name()
                                    .map(|n| n.to_string_lossy())
                                    .unwrap_or_else(|| path.to_string_lossy().into());
                                msgarea.show_info(&tr!("Saved {file}").replace("{file}", &name));
                            }
                            Err(e) => {
                                msgarea.show_error(
                                    &tr!("Save failed: {error}").replace("{error}", &e.to_string()),
                                );
                            }
                        }
                    }
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });

        self.container.add_controller(key_ctrl);
    }

    /// Connect per-buffer signals that feed the shared undo sequence.
    ///
    /// `insert-text`/`delete-range` record reversible text edits, while
    /// `begin-user-action`/`end-user-action` group multi-step edits (e.g. the
    /// delete+insert performed by a chunk merge) into one undo step. Recording
    /// is suppressed while `suppress_undo` is set (file loading).
    fn connect_undo_signals(&self) {
        // Keep each pane's modified flag in sync with its checkpoint.
        let buffers: Vec<gsv::Buffer> = self.panes.iter().map(|p| p.buffer.clone()).collect();
        self.undo_sequence
            .connect_checkpointed(move |key, checkpointed| {
                if let Some(buffer) = buffers.get(key) {
                    buffer.set_modified(!checkpointed);
                }
            });

        for (i, pane) in self.panes.iter().enumerate() {
            let buffer = pane.buffer.clone();

            {
                let undo = Rc::clone(&self.undo_sequence);
                let suppress = Rc::clone(&self.suppress_undo);
                buffer.connect_insert_text(move |buf, pos, text| {
                    if suppress.get() {
                        return;
                    }
                    undo.record_insert(i, buf, pos.offset() as usize, text);
                });
            }

            {
                let undo = Rc::clone(&self.undo_sequence);
                let suppress = Rc::clone(&self.suppress_undo);
                buffer.connect_delete_range(move |buf, start, end| {
                    if suppress.get() {
                        return;
                    }
                    let text = buf.text(start, end, false).to_string();
                    undo.record_delete(i, buf, start.offset() as usize, &text);
                });
            }

            {
                let undo = Rc::clone(&self.undo_sequence);
                buffer.connect_begin_user_action(move |_| {
                    undo.begin_group();
                });
            }

            {
                let undo = Rc::clone(&self.undo_sequence);
                buffer.connect_end_user_action(move |_| {
                    undo.end_group();
                });
            }
        }
    }

    fn connect_buffer_signals(&self, loading: Rc<Cell<bool>>) {
        let diff_state = Rc::clone(&self.diff_state);
        let chunks = Rc::clone(&self.chunks);
        let highlighter = Rc::downgrade(&self.highlighter);
        let gutters = self.gutters.clone();
        let link_maps = self.link_maps.clone();
        let shared_msgarea = Rc::clone(&self.shared_msgarea);
        let inline_cache = Rc::clone(&self.inline_cache);
        let line_cache = Rc::clone(&self.line_cache);
        let ignore_blank_lines = Rc::clone(&self.ignore_blank_lines);
        let inline_diff_mode = Rc::clone(&self.inline_diff_mode);
        let text_filter_patterns = Rc::clone(&self.text_filter_patterns);
        let overlays: Vec<gtk::DrawingArea> = self
            .panes
            .iter()
            .map(|p| p.insert_overlay.clone())
            .collect();
        let diff_maps = self.diff_maps.clone();
        let line_gutters: Vec<ChunkGutterRenderer> =
            self.panes.iter().map(|p| p.line_gutter.clone()).collect();

        let buffers: Vec<gsv::Buffer> = self.panes.iter().map(|p| p.buffer.clone()).collect();
        let tag_tables: Vec<gtk::TextTagTable> =
            self.panes.iter().map(|p| p.buffer.tag_table()).collect();
        let busy = Rc::clone(&self.busy);
        let busy_watch = Rc::clone(&self.busy_watch);
        let saved_cursors = Rc::clone(&self.saved_cursors);
        let busy_clear_source = Rc::clone(&self.busy_clear_source);
        let inline_job_source = Rc::clone(&self.inline_job_source);
        let inline_progress = Rc::clone(&self.inline_progress);
        let busy_views: Vec<gsv::View> = self.panes.iter().map(|p| p.view.clone()).collect();
        let busy_container = self.container.clone();

        for pi in 0..self.num_panes {
            let buffers = buffers.clone();
            let tag_tables = tag_tables.clone();
            let diff_state = Rc::clone(&diff_state);
            let chunks = Rc::clone(&chunks);
            let gutters = gutters.clone();
            let link_maps = link_maps.clone();
            let loading = Rc::clone(&loading);
            let shared_msgarea = Rc::clone(&shared_msgarea);
            let inline_cache = Rc::clone(&inline_cache);
            let line_cache = Rc::clone(&line_cache);
            let ignore_blank_lines_f = Rc::clone(&ignore_blank_lines);
            let inline_diff_mode_f = Rc::clone(&inline_diff_mode);
            let text_filter_patterns_f = Rc::clone(&text_filter_patterns);
            let overlays_f = overlays.clone();
            let diff_maps_f = diff_maps.clone();
            let line_gutters_f = line_gutters.clone();
            let busy_f = Rc::clone(&busy);
            let busy_watch_f = Rc::clone(&busy_watch);
            let saved_cursors_f = Rc::clone(&saved_cursors);
            let busy_clear_source_f = Rc::clone(&busy_clear_source);
            let inline_job_source_f = Rc::clone(&inline_job_source);
            let inline_progress_f = Rc::clone(&inline_progress);
            let busy_views_f = busy_views.clone();
            let busy_container_f = busy_container.clone();
            let highlighter_f = highlighter.clone();

            self.panes[pi].buffer.connect_changed(move |_| {
                if loading.get() || buffers.len() < 2 {
                    return;
                }

                let patterns = text_filter_patterns_f.borrow().clone();
                let text_a = crate::utils::text_filter::filter_lines_preserving_count(
                    buffer_text_lines(&buffers[0]),
                    &patterns,
                );
                let text_b = crate::utils::text_filter::filter_lines_preserving_count(
                    buffer_text_lines(&buffers[1]),
                    &patterns,
                );

                if text_a.is_empty() && text_b.is_empty() {
                    if let Some(highlighter) = highlighter_f.upgrade() {
                        highlighter.refresh(None);
                    }
                }

                let chunks = Rc::clone(&chunks);
                let line_cache = Rc::clone(&line_cache);
                let gutters = gutters.clone();
                let link_maps = link_maps.clone();
                let shared_msgarea = Rc::clone(&shared_msgarea);
                let inline_cache = Rc::clone(&inline_cache);
                let buffers = buffers.clone();
                let tag_tables = tag_tables.clone();
                let ignore_bl = Rc::clone(&ignore_blank_lines_f);
                let inline_mode = Rc::clone(&inline_diff_mode_f);
                let overlays_inner = overlays_f.clone();
                let diff_maps_inner = diff_maps_f.clone();
                let line_gutters_inner = line_gutters_f.clone();
                let busy_inner = Rc::clone(&busy_f);
                let busy_watch_inner = Rc::clone(&busy_watch_f);
                let saved_cursors_inner = Rc::clone(&saved_cursors_f);
                let busy_clear_source_inner = Rc::clone(&busy_clear_source_f);
                let inline_job_source_inner = Rc::clone(&inline_job_source_f);
                let inline_progress_inner = Rc::clone(&inline_progress_f);
                let busy_views_inner = busy_views_f.clone();
                let busy_container_inner = busy_container_f.clone();
                let diff_state_inner = Rc::clone(&diff_state);
                let highlighter_inner = highlighter_f.clone();

                // No callback fires when both sides are empty
                // (schedule_diff returns early), so clear a pending state.
                set_busy_state(
                    &busy_f,
                    &busy_watch_f,
                    &busy_views_f,
                    &busy_container_f,
                    &saved_cursors_f,
                    !(text_a.is_empty() && text_b.is_empty()),
                );

                let total_lines = text_a.len().max(text_b.len());
                inline_progress_inner.set(if text_a.is_empty() && text_b.is_empty() {
                    1.0
                } else {
                    0.0
                });
                for dm in &diff_maps_inner {
                    dm.queue_draw();
                }

                let ignore_blank_lines_now = ignore_bl.get();
                diff_state.borrow_mut().schedule_diff(
                    text_a,
                    text_b,
                    ignore_blank_lines_now,
                    Box::new(move |result: DiffResult| {
                        let DiffResult {
                            chunks: final_chunks,
                            text_a,
                            text_b,
                            is_empty,
                            is_identical,
                            line_cache: computed_line_cache,
                        } = result;

                        for bi in 0..2.min(buffers.len()) {
                            clear_diff_tags_single(&buffers[bi], &tag_tables[bi]);
                            ensure_diff_tags(&tag_tables[bi]);
                        }

                        apply_diff_tags_to_buffer(&buffers[0], &tag_tables[0], 0, &final_chunks);
                        apply_diff_tags_to_buffer(&buffers[1], &tag_tables[1], 1, &final_chunks);

                        let generation = diff_state_inner.borrow().generation();
                        schedule_inline_highlights(
                            &final_chunks,
                            [buffers[0].clone(), buffers[1].clone()],
                            [tag_tables[0].clone(), tag_tables[1].clone()],
                            Rc::clone(&inline_cache),
                            inline_mode.borrow().clone(),
                            generation,
                            Rc::clone(&diff_state_inner),
                            Rc::clone(&inline_job_source_inner),
                            Rc::clone(&inline_progress_inner),
                            total_lines,
                            diff_maps_inner.clone(),
                        );

                        for gutter in &gutters {
                            gutter.set_chunks(&final_chunks);
                        }

                        for lm in &link_maps {
                            lm.update_line_counts(text_a.len(), text_b.len());
                            lm.update_chunks(&final_chunks);
                        }

                        *line_cache.borrow_mut() = computed_line_cache;

                        *chunks.borrow_mut() = final_chunks;

                        for ov in &overlays_inner {
                            ov.queue_draw();
                        }
                        for dm in &diff_maps_inner {
                            dm.queue_draw();
                        }
                        for g in &line_gutters_inner {
                            g.set_chunks(&chunks.borrow());
                        }
                        if let Some(highlighter) = highlighter_inner.upgrade() {
                            highlighter.refresh_from_cursor();
                        }

                        if is_empty {
                            shared_msgarea.show_info(&tr!("Enter text to compare files"));
                        } else if is_identical {
                            shared_msgarea.show_info_dismissable(&tr!("Files are identical"));
                        } else {
                            shared_msgarea.hide();
                        }

                        defer_busy_clear(
                            Rc::clone(&busy_inner),
                            Rc::clone(&busy_watch_inner),
                            busy_views_inner.clone(),
                            busy_container_inner.clone(),
                            Rc::clone(&saved_cursors_inner),
                            Rc::clone(&busy_clear_source_inner),
                            Rc::clone(&inline_progress_inner),
                        );
                    }),
                );
            });
        }
    }

    /// Attach a key controller to the window that updates gutter action modes.
    ///
    /// Uses the `modifiers` signal on `EventControllerKey` (GTK 4.14+)
    /// attached to the **window** â€” not individual source views â€” so
    /// Shift/Ctrl are detected globally regardless of which widget has focus.
    /// This matches the original Meld's `on_key_event` on the GtkWindow.
    pub fn connect_gutter_key_modes(&self, window: &impl gtk::prelude::IsA<gtk::Widget>) {
        let mode_cells: Vec<Rc<Cell<ActionMode>>> =
            self.gutters.iter().map(|g| g.action_mode_cell()).collect();
        let gutter_widgets: Vec<gtk::DrawingArea> =
            self.gutters.iter().map(|g| g.widget().clone()).collect();

        if mode_cells.is_empty() {
            return;
        }

        let held: Rc<Cell<u32>> = Rc::new(Cell::new(0u32));

        let key_ctrl = gtk::EventControllerKey::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();

        {
            let cells = mode_cells.clone();
            let widgets = gutter_widgets.clone();
            let held = Rc::clone(&held);
            key_ctrl.connect_key_pressed(move |_, keyval, _keycode, _state| {
                let pk = modifier_bit(keyval);
                if pk != 0 {
                    let old = held.get();
                    let new = old | pk;
                    if new != old {
                        held.set(new);
                        apply_mode(&cells, new);
                        for w in &widgets {
                            w.queue_draw();
                        }
                    }
                }
                glib::Propagation::Proceed
            });
        }
        {
            let cells = mode_cells.clone();
            let widgets = gutter_widgets.clone();
            let held = Rc::clone(&held);
            key_ctrl.connect_key_released(move |_, keyval, _keycode, _state| {
                let pk = modifier_bit(keyval);
                if pk != 0 {
                    let old = held.get();
                    let new = old & !pk;
                    if new != old {
                        held.set(new);
                        apply_mode(&cells, new);
                        for w in &widgets {
                            w.queue_draw();
                        }
                    }
                }
            });
        }

        window.add_controller(key_ctrl);
    }

    /// Wire up action gutter signals to the actual chunk operations.
    fn connect_gutter_signals(&self) {
        // Collect buffer pairs and chunk data for each gutter
        for (gi, gutter) in self.gutters.iter().enumerate() {
            let chunks = Rc::clone(&self.chunks);
            let loading = Rc::clone(&self.loading);

            // Determine source/target pane indices for this gutter.
            // Gutter layout: [0, 1] for pair (0,1), [2, 3] for pair (1,2)
            let pair_idx = gi / 2;
            let is_right_to_left = gi % 2 == 1;

            let (src_pane_idx, dst_pane_idx) = if is_right_to_left {
                (pair_idx + 1, pair_idx) // e.g., gutter 1: 1â†’0
            } else {
                (pair_idx, pair_idx + 1) // e.g., gutter 0: 0â†’1
            };

            // Clone the buffers for use in the closure
            let src_buffer = self.panes[src_pane_idx].buffer.clone();
            let dst_buffer = self.panes[dst_pane_idx].buffer.clone();

            gutter.connect_action(move |chunk_idx, action| {
                let chunks = chunks.borrow();
                if chunk_idx >= chunks.len() {
                    return;
                }
                let mut chunk: Chunk = chunks[chunk_idx].clone();
                drop(chunks);

                if is_right_to_left {
                    std::mem::swap(&mut chunk.start_a, &mut chunk.start_b);
                    std::mem::swap(&mut chunk.end_a, &mut chunk.end_b);
                }

                // Perform the chunk operation directly on the buffers
                match action {
                    GutterAction::Replace => {
                        // Push from source to target
                        execute_replace(&src_buffer, &dst_buffer, &chunk);
                    }
                    GutterAction::Delete => {
                        // Delete from source
                        execute_delete(&src_buffer, &chunk);
                    }
                    GutterAction::CopyUp => {
                        execute_copy(&src_buffer, &dst_buffer, &chunk, true);
                    }
                    GutterAction::CopyDown => {
                        execute_copy(&src_buffer, &dst_buffer, &chunk, false);
                    }
                }

                log::info!(
                    "Gutter action: idx={}, action={:?}, src={}, dst={}",
                    chunk_idx,
                    action,
                    src_pane_idx,
                    dst_pane_idx
                );
            });
        }
    }

    /// Track which pane has focus for action targeting.
    fn connect_focus_tracking(&self) {
        let focused = Rc::clone(&self.focused_pane);
        let watch = Rc::clone(&self.change_action_watch);
        for (pi, pane) in self.panes.iter().enumerate() {
            let fp = Rc::clone(&focused);
            let watch = Rc::clone(&watch);
            pane.view.connect_has_focus_notify(move |view| {
                if view.has_focus() {
                    fp.set(pi);
                    if let Some(cb) = watch.borrow().as_ref() {
                        cb();
                    }
                }
            });
        }
    }

    /// Link map hover: when the cursor hovers over a connector in the
    /// link map, highlight the corresponding lines in both panes.
    fn connect_link_map_hover(&self) {
        if self.link_maps.is_empty() || self.panes.len() < 2 {
            return;
        }

        let buffers: Vec<gsv::Buffer> = self.panes.iter().map(|p| p.buffer.clone()).collect();

        for lm in &self.link_maps {
            let b0 = buffers[0].clone();
            let b1 = buffers[1].clone();
            lm.connect_hover(move |info| {
                let tag_name = "meld-link-hover";
                for buf in [&b0, &b1] {
                    let tag_table = buf.tag_table();
                    if tag_table.lookup(tag_name).is_none() {
                        let tag = gsv::Tag::new(Some(tag_name));
                        tag.set_background(Some("rgba(255,200,0,0.25)"));
                        tag.set_draw_spaces(true);
                        tag_table.add(&tag);
                    }
                    let os = buf.start_iter();
                    let oe = buf.end_iter();
                    if let Some(tag) = tag_table.lookup(tag_name) {
                        buf.remove_tag(&tag, &os, &oe);
                    }
                }

                match info {
                    crate::ui::link_map::HoverInfo::None => {}
                    crate::ui::link_map::HoverInfo::Chunk {
                        start_a,
                        end_a,
                        start_b,
                        end_b,
                        ..
                    } => {
                        highlight_range(&b0, tag_name, *start_a, *end_a);
                        highlight_range(&b1, tag_name, *start_b, *end_b);
                    }
                }
            });
        }
    }

    /// Set up transparent DrawingArea overlays on each pane that draw
    /// 1px Insert boundary markers at the correct inter-line position.
    fn setup_insert_overlays(&self) {
        for pi in 0..self.panes.len() {
            let scrolled = self.panes[pi].scrolled.clone();
            let view = self.panes[pi].view.clone();
            let overlay = self.panes[pi].insert_overlay.clone();
            let chunks = Rc::clone(&self.chunks);

            // Redraw overlay when text view scrolls
            if let Some(vadj) = view.vadjustment() {
                let ov = overlay.clone();
                vadj.connect_value_changed(move |_| {
                    ov.queue_draw();
                });
            }

            overlay.set_draw_func(move |da, cr, width, height| {
                if width < 2 || height < 2 {
                    return;
                }

                let da_w: &gtk::Widget = da.upcast_ref();
                let scr_w: &gtk::Widget = scrolled.upcast_ref();
                let (_scr_x, scr_y) = scr_w
                    .translate_coordinates(da_w, 0.0, 0.0)
                    .unwrap_or((0.0, 0.0));
                // Span the full pane width (matching Meld's `do_draw_layer`,
                // which strokes across the whole clip width).  Using the
                // overlay's own width avoids the short marker that results
                // from the text view's `allocated_width()` excluding the
                // scrollbar gutter.
                let full_w = width as f64;
                let scr_h = scr_w.allocated_height() as f64;
                let scroll_val = view.vadjustment().map(|a| a.value()).unwrap_or(0.0);

                let buf = view.buffer();
                // Y position (in overlay coordinates) of the top of `line`,
                // or the bottom of the buffer when `line` is past the end
                // (so a chunk that runs to EOF gets a proper bottom border).
                let line_to_y = |line: usize| -> Option<f64> {
                    // Use the full line y-range (line top, including
                    // `pixels-above-lines`) so the chunk outline sits exactly
                    // on the paragraph-background band edges and lines up with
                    // the link-map connectors â€” `iter_location` returns the
                    // glyph top, a couple of pixels lower.
                    // Round to the pixel grid so the outline snaps to the same
                    // device row as the pixel-snapped paragraph background and
                    // the link-map connectors.
                    if line < buf.line_count() as usize {
                        let iter = buf.iter_at_line(line as i32)?;
                        let (y, _) = view.line_yrange(&iter);
                        Some((y as f64 - scroll_val + scr_y).round())
                    } else {
                        let end = buf.end_iter();
                        let (y, h) = view.line_yrange(&end);
                        Some(((y + h) as f64 - scroll_val + scr_y).round())
                    }
                };

                // Clip vertically to the text viewport so borders never bleed
                // into the action bar, message area or status bar above/below.
                cr.rectangle(0.0, scr_y, full_w, scr_h);
                cr.clip();

                cr.set_line_width(1.0);
                let visible = |y: f64| y >= scr_y - 1.0 && y <= scr_y + scr_h + 1.0;

                // Restrict the chunk walk to the visible line range. Without
                // this, every redraw resolved `line_to_y` (iter_at_line +
                // line_yrange) for every chunk, which is costly on huge diffs.
                let visible_rect = view.visible_rect();
                let first_line = view.line_at_y(visible_rect.y()).0.line().max(0) as usize;
                let last_line = view
                    .line_at_y(visible_rect.y() + visible_rect.height())
                    .0
                    .line()
                    .max(0) as usize;
                let v_start = first_line.saturating_sub(1);
                let v_end = last_line.saturating_add(1);

                let chunks = chunks.borrow();
                for chunk in chunks.iter() {
                    if chunk.op == DiffOp::Equal {
                        continue;
                    }
                    // Line range of this chunk *in this pane*.
                    let (cs, ce) = if pi == 0 {
                        (chunk.start_a, chunk.end_a)
                    } else {
                        (chunk.start_b, chunk.end_b)
                    };

                    // Skip chunks entirely outside the visible range before
                    // doing any layout work. A zero-span (cs == ce) chunk at
                    // the boundary is still drawn because its point is in
                    // range.
                    if ce < v_start || cs > v_end {
                        continue;
                    }

                    let (r, g, b) = match style::line_color(chunk.op) {
                        Some(c) => c,
                        None => continue,
                    };

                    // Resolve the chunk's top/bottom Y once and reuse.
                    let y_cs = line_to_y(cs);
                    let y_ce = line_to_y(ce);

                    cr.set_source_rgb(r, g, b);

                    if cs == ce {
                        // Zero-span: the change exists only on the other side.
                        // Draw a single full-width marker line at the
                        // insertion point. Use `y - 0.5` to match the
                        // line-map/action-gutter outlines, so the marker lines
                        // up across the pane boundary.
                        if let Some(y) = y_cs {
                            if visible(y) {
                                cr.move_to(0.0, y - 0.5);
                                cr.line_to(full_w, y - 0.5);
                                cr.stroke().ok();
                            }
                        }
                    } else {
                        // Top and bottom 1px outline of the chunk. Both edges
                        // use `y - 0.5` so they sit exactly where the link-map
                        // and action-gutter outlines do (those stroke at
                        // `line_top - 0.5`), keeping the chunk border
                        // continuous across the pane boundary.
                        if let Some(y) = y_cs {
                            if visible(y) {
                                cr.move_to(0.0, y - 0.5);
                                cr.line_to(full_w, y - 0.5);
                                cr.stroke().ok();
                            }
                        }
                        if let Some(y) = y_ce {
                            if visible(y) {
                                cr.move_to(0.0, y - 0.5);
                                cr.line_to(full_w, y - 0.5);
                                cr.stroke().ok();
                            }
                        }
                    }
                }
            });
        }
    }

    /// Update status bar with cursor position and refresh the current-chunk
    /// highlight through the shared highlighter.
    fn connect_cursor_tracking(&self) {
        let chunks = Rc::clone(&self.chunks);
        let current_chunk_idx = Rc::clone(&self.current_chunk_idx);
        let highlighter = Rc::downgrade(&self.highlighter);

        for (pi, pane) in self.panes.iter().enumerate() {
            let buffer = pane.buffer.clone();
            let view = pane.view.clone();
            let statusbar = Rc::clone(&pane.statusbar);
            let chunks = Rc::clone(&chunks);
            let current_chunk_idx = Rc::clone(&current_chunk_idx);
            let highlighter = highlighter.clone();

            buffer.connect_cursor_position_notify(move |buf| {
                let pos = buf.cursor_position() as u32;
                let iter = buf.iter_at_offset(pos as i32);
                let line = iter.line().max(0) as u32 + 1;
                let line_offset = iter.line_offset().max(0) as u32 + 1;
                statusbar.set_position(line, line_offset);

                let line_usize = (line - 1) as usize;
                // Resolve the change under the cursor using this pane's own
                // coordinates; the merged `LineCache` is ambiguous for
                // inserts/deletes.
                let new_idx = {
                    let chunks = chunks.borrow();
                    locate_change_chunk(&chunks, pi, line_usize)
                };

                if current_chunk_idx.get() != new_idx {
                    if let Some(highlighter) = highlighter.upgrade() {
                        highlighter.refresh(new_idx);
                    }
                }

                // GtkSourceView only redraws the text view on cursor movement
                // (`buffer_cursor_moved_cb`), so the gutter's current-line
                // background lags until the pointer enters the gutter. Redraw
                // the gutter here to keep it in sync, mirroring
                // `gtk_source_view_queue_draw()`.
                if view.is_highlight_current_line() {
                    gsv::prelude::ViewExt::gutter(&view, gtk::TextWindowType::Left).queue_draw();
                }
            });
        }
    }
    /// Connect Ctrl+F (find) and Escape (hide) key controllers to each
    /// pane's text view so the shared find bar activates on the focused pane.
    fn connect_find_key_controllers(&self) {
        let find_bar = Rc::clone(&self.find_bar);
        let key_f = gdk::Key::from_name("f").expect("GDK key 'f' not found");
        let key_escape = gdk::Key::from_name("Escape").expect("GDK key 'Escape' not found");
        for (_i, pane) in self.panes.iter().enumerate() {
            let fb = Rc::clone(&find_bar);
            let view = pane.view.clone();
            let key_ctrl = gtk::EventControllerKey::new();
            key_ctrl.connect_key_pressed(move |_ctrl, keyval, _keycode, state| {
                let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
                if ctrl && keyval == key_f {
                    fb.start_find(&view);
                    return glib::Propagation::Stop;
                }
                if keyval == key_escape && fb.is_visible() {
                    fb.hide();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            pane.view.add_controller(key_ctrl);
        }
    }
}

impl MeldPage for FileDiff {
    fn widget(&self) -> &gtk::Widget {
        self.container.upcast_ref()
    }

    fn accepts_file_drops(&self) -> bool {
        self.drops_enabled.get()
    }

    fn drop_files(&self, files: &[gio::File], area: FileDropArea) -> bool {
        FileDiff::drop_files(self, files, area)
    }

    fn close(&self) -> gtk::ResponseType {
        self.diff_state.borrow_mut().cancel_all();
        self.set_busy(false);

        // Check for unsaved changes before closing.
        let modified: Vec<(usize, &PaneData)> = self
            .panes
            .iter()
            .enumerate()
            .filter(|(_, p)| p.buffer.is_modified())
            .collect();

        if !modified.is_empty() {
            let file_names: Vec<String> = modified
                .iter()
                .map(|(i, _)| {
                    self.file_paths
                        .borrow()
                        .get(*i)
                        .and_then(|f| f.as_ref())
                        .and_then(|f| f.path())
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_else(|| {
                            tr!("Pane {number}").replace("{number}", &(i + 1).to_string())
                        })
                })
                .collect();

            let msg = if modified.len() == 1 {
                tr!("Save changes to \"{document}\" before closing?")
                    .replace("{document}", &file_names[0])
            } else {
                tr!("Save changes to {count} files before closing?")
                    .replace("{count}", &modified.len().to_string())
            };

            // Find the toplevel window so the dialog is centered on the app.
            let parent = self
                .container
                .root()
                .and_then(|r| r.downcast::<gtk::Window>().ok());

            let dialog = gtk::MessageDialog::new(
                parent.as_ref(),
                gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
                gtk::MessageType::Question,
                gtk::ButtonsType::None,
                &msg,
            );
            dialog.set_secondary_text(Some(&tr!(
                "If you don’t save, changes will be permanently lost."
            )));
            dialog.add_button(&tr!("_Cancel"), gtk::ResponseType::Cancel);
            dialog.add_button(&tr!("_Discard"), gtk::ResponseType::No);
            dialog.add_button(&tr!("_Save"), gtk::ResponseType::Yes);

            // GTK4 removed gtk_dialog_run(); run a nested event loop
            // via MainContext::iteration() to wait for the user response.
            // Use ResponseType::None (-1) as sentinel so that every button
            // (including Cancel, which also maps to ResponseType::Cancel)
            // breaks out of the loop.
            let response = Rc::new(Cell::new(gtk::ResponseType::None));
            let resp_clone = Rc::clone(&response);
            // Do NOT call d.close() or d.destroy() here: closing the
            // dialog emits a second "response" signal with DELETE_EVENT
            // which would overwrite the button's response ID.
            dialog.connect_response(move |_d, resp| {
                resp_clone.set(resp);
            });
            dialog.present();

            let ctx = glib::MainContext::default();
            while response.get() == gtk::ResponseType::None {
                ctx.iteration(true);
            }

            // Destroy the dialog now — unlike close(), destroy() does
            // NOT emit another response signal (GTK4 docs guarantee this).
            dialog.destroy();

            match response.get() {
                gtk::ResponseType::Yes => {
                    for (i, pane) in &modified {
                        let text = buffer_text_lines(&pane.buffer).join("\n");
                        if let Some(path) = self
                            .file_paths
                            .borrow()
                            .get(*i)
                            .and_then(|f| f.as_ref())
                            .and_then(|f| f.path())
                        {
                            if let Err(e) = std::fs::write(&path, &text) {
                                log::error!("Failed to save {}: {}", path.display(), e);
                                return gtk::ResponseType::Cancel;
                            }
                            pane.buffer.set_modified(false);
                        }
                    }
                    gtk::ResponseType::Ok
                }
                gtk::ResponseType::No => {
                    // Discard — reload original content from disk
                    // but keep the tab open so the user can verify.
                    self.loading.set(true);
                    self.undo_sequence.clear();
                    for (i, pane) in &modified {
                        let gfile = self
                            .file_paths
                            .borrow()
                            .get(*i)
                            .and_then(|f| f.as_ref().cloned());

                        let preferred = self.encodings.borrow().get(*i).and_then(|e| e.clone());
                        if let Some(ref gf) = gfile {
                            self.load_file_sync(*i, gf, preferred.as_deref());
                        } else {
                            log::warn!("Discard: no file path for pane {} — ", i + 1);
                        }
                        pane.buffer.set_modified(false);
                    }
                    self.loading.set(false);
                    self.compute_diff();
                    // Return Cancel so the tab stays open.
                    gtk::ResponseType::Cancel
                }
                _ => gtk::ResponseType::Cancel,
            }
        } else {
            // No unsaved changes in regular panes.
            // For 3-way merge, write the merged output if configured.
            if let Some(out) = self.merge_output.borrow().as_ref() {
                if self.num_panes >= 3 {
                    let text = buffer_text_lines(&self.panes[self.num_panes - 1].buffer).join("\n");
                    let _ = std::fs::write(out, &text);
                }
            }
            gtk::ResponseType::Ok
        }
    }

    fn show_filters(&self) -> (bool, bool, bool) {
        (false, false, true)
    }

    fn show_conflict_nav(&self) -> bool {
        self.num_panes >= 3
    }

    fn go_next_diff(&self) {
        self.go_to_diff(1);
    }

    fn go_prev_diff(&self) {
        self.go_to_diff(-1);
    }

    fn go_next_conflict(&self) {
        self.go_to_conflict(1);
    }

    fn go_prev_conflict(&self) {
        self.go_to_conflict(-1);
    }

    fn supports_change_toolbar(&self) -> bool {
        true
    }

    fn push_current_change_left(&self) {
        let Some((src, dst)) = self.resolve_action_panes(true) else {
            return;
        };
        let Some(chunk) = self.current_chunk() else {
            return;
        };
        self.replace_chunk(src, dst, &Self::orient_chunk(&chunk, src, dst));
        self.notify_change_action_watch();
    }

    fn push_current_change_right(&self) {
        let Some((src, dst)) = self.resolve_action_panes(false) else {
            return;
        };
        let Some(chunk) = self.current_chunk() else {
            return;
        };
        self.replace_chunk(src, dst, &Self::orient_chunk(&chunk, src, dst));
        self.notify_change_action_watch();
    }

    fn delete_current_change(&self) {
        if self.num_panes != 2 {
            return;
        }
        let Some(chunk) = self.current_chunk() else {
            return;
        };
        let src = self.focused_pane.get().min(self.num_panes - 1);
        let dst = 1usize.saturating_sub(src);
        self.delete_chunk(src, &Self::orient_chunk(&chunk, src, dst));
        self.notify_change_action_watch();
    }

    fn copy_current_change_left_up(&self) {
        self.copy_current_change(true, true);
    }

    fn copy_current_change_left_down(&self) {
        self.copy_current_change(true, false);
    }

    fn copy_current_change_right_up(&self) {
        self.copy_current_change(false, true);
    }

    fn copy_current_change_right_down(&self) {
        self.copy_current_change(false, false);
    }

    fn change_action_sensitivity(&self) -> ChangeActionSensitivity {
        self.compute_change_action_sensitivity()
    }

    fn set_change_action_watch(&self, cb: Box<dyn Fn() + 'static>) {
        *self.change_action_watch.borrow_mut() = Some(cb);
    }

    fn is_busy(&self) -> bool {
        self.busy.get()
    }

    fn set_busy_watch(&self, cb: Box<dyn Fn() + 'static>) {
        *self.busy_watch.borrow_mut() = Some(cb);
    }

    fn apply_settings(&self, settings: &MeldSettings) {
        // Install the diff-colour theme first so tag refreshes and
        // redraws below use the new colours.
        crate::ui::style::set_diff_theme(settings);

        // Editor properties — note: line numbers are rendered by the
        // ChunkGutterRenderer, not the built-in GtkSourceView gutter.
        // Calling set_show_line_numbers would create a duplicate column.
        for pane in &self.panes {
            pane.line_gutter.set_visible(settings.show_line_numbers);
            pane.buffer.set_highlight_syntax(settings.highlight_syntax);
            pane.view
                .set_highlight_current_line(settings.highlight_current_line);
            let wrap = match settings.wrap_mode.as_str() {
                "word" => gtk::WrapMode::Word,
                "char" => gtk::WrapMode::Char,
                _ => gtk::WrapMode::None,
            };
            pane.view.set_wrap_mode(wrap);

            // Whitespace markers (mirrors the original Meld's
            // enable-space-drawer handling).
            let drawer = pane.view.space_drawer();
            drawer.set_enable_matrix(settings.enable_space_drawer);
            drawer.set_types_for_locations(gsv::SpaceLocationFlags::ALL, gsv::SpaceTypeFlags::ALL);
        }

        // Re-apply the style scheme so interface-style switches (dark/
        // light) and explicitly chosen colour schemes update live, matching
        // the original Meld's behaviour.
        let manager = gsv::StyleSchemeManager::default();
        let scheme = style::resolve_style_scheme(&manager, &settings.style_scheme);
        for pane in &self.panes {
            if let Some(ref s) = scheme {
                pane.buffer.set_style_scheme(Some(s));
            }
            // The diff text tags cache their colours; refresh them for the
            // new appearance.
            refresh_diff_tags(&pane.buffer.tag_table());
        }
        self.highlighter.refresh(self.highlighter.current_idx());

        // Font
        self.set_font(settings.use_system_font, &settings.custom_font);

        // Diff behaviour
        self.set_ignore_blanks(settings.ignore_blank_lines);
        self.set_show_connectors(settings.show_connectors);
        self.set_show_overview_map(settings.show_overview_map);
        self.set_inline_diff_mode(&settings.inline_diff_mode);

        // Repaint the custom-drawn diff decorations, which re-read theme
        // colours on every draw.
        for gutter in &self.gutters {
            gutter.widget().queue_draw();
        }
        for link_map in &self.link_maps {
            link_map.widget().queue_draw();
        }
        for diff_map in &self.diff_maps {
            diff_map.widget().queue_draw();
        }
        for pane in &self.panes {
            pane.insert_overlay.queue_draw();
        }

        // Text filters
        let active_patterns: Vec<String> = settings.active_text_filter_regexes();
        self.set_text_filter_patterns(&active_patterns);

        // Recompute diff so that ignore_blank_lines and text filters take effect
        self.compute_diff();
    }

    // ── Gear-menu action handlers ──────────────────────────────────

    fn action_save(&self) {
        let fp = self
            .focused_pane
            .get()
            .min(self.num_panes.saturating_sub(1));
        if !self.panes[fp].buffer.is_modified() {
            return;
        }
        self.save_pane(fp);
    }

    fn action_save_as(&self) {
        let fp = self
            .focused_pane
            .get()
            .min(self.num_panes.saturating_sub(1));
        self.save_as_pane(fp);
    }

    fn action_save_all(&self) {
        for i in 0..self.num_panes {
            if self.panes[i].buffer.is_modified() {
                self.save_pane(i);
            }
        }
    }

    fn action_revert(&self) {
        let all_panes: Vec<usize> = (0..self.num_panes).collect();
        if !self.confirm_discard(&all_panes) {
            return;
        }

        // Reload all files from disk, preserving each pane's encoding.
        self.loading.set(true);
        self.undo_sequence.clear();
        for i in 0..self.num_panes {
            let gfile = self
                .file_paths
                .borrow()
                .get(i)
                .and_then(|f| f.as_ref().cloned());
            let preferred = self.encodings.borrow().get(i).and_then(|e| e.clone());
            if let Some(ref gf) = gfile {
                self.load_file_sync(i, gf, preferred.as_deref());
            }
            self.panes[i].buffer.set_modified(false);
        }
        self.loading.set(false);
        self.compute_diff();
    }

    fn action_open_external(&self) {
        let fp = self
            .focused_pane
            .get()
            .min(self.num_panes.saturating_sub(1));
        let gfile = self
            .file_paths
            .borrow()
            .get(fp)
            .and_then(|f| f.as_ref().cloned());

        let Some(gfile) = gfile else {
            return;
        };
        let Some(path) = gfile.path() else {
            return;
        };

        let path_str = path.to_string_lossy().into_owned();

        // Get the current line number for the external editor.
        let buffer = &self.panes[fp].buffer;
        let line = {
            let cursor = buffer.cursor_position();
            let iter = buffer.iter_at_offset(cursor);
            iter.line() + 1
        };

        // Launch the configured external editor (custom command or system
        // default), mirroring the original Meld's `open_files_external`.
        crate::utils::external::open_with_editor(&path_str, Some(line));
    }

    fn action_refresh(&self) {
        self.compute_diff();
    }

    fn supported_view_actions(&self) -> &'static [&'static str] {
        &[
            "save-as",
            "save-all",
            "revert",
            "open-external",
            "refresh",
            "find",
            "find-replace",
            "undo",
            "redo",
            "show-overview-map",
            "lock-scrolling",
            "swap-2-panes",
            "merge-all-left",
            "merge-all-right",
            "merge-all",
            "format-as-patch",
        ]
    }

    fn action_find(&self) {
        let fp = self
            .focused_pane
            .get()
            .min(self.num_panes.saturating_sub(1));
        self.find_bar.start_find(&self.panes[fp].view);
    }

    fn action_find_replace(&self) {
        let fp = self
            .focused_pane
            .get()
            .min(self.num_panes.saturating_sub(1));
        self.find_bar.start_find_replace(&self.panes[fp].view);
    }

    fn action_find_next(&self) {
        let fp = self
            .focused_pane
            .get()
            .min(self.num_panes.saturating_sub(1));
        self.find_bar.start_find_next(&self.panes[fp].view);
    }

    fn action_find_previous(&self) {
        let fp = self
            .focused_pane
            .get()
            .min(self.num_panes.saturating_sub(1));
        self.find_bar.start_find_previous(&self.panes[fp].view);
    }

    fn action_stop(&self) {
        self.diff_state.borrow_mut().cancel_all();
        self.set_busy(false);
    }

    fn action_undo(&self) {
        if self.undo_sequence.can_undo() {
            self.undo_sequence.undo().ok();
        }
    }

    fn action_redo(&self) {
        if self.undo_sequence.can_redo() {
            self.undo_sequence.redo().ok();
        }
    }

    fn action_merge_all_left(&self) {
        // "Merge all from left" = push changes from right to left.
        self.merge_all_non_conflicting(true);
    }

    fn action_merge_all_right(&self) {
        // "Merge all from right" = push changes from left to right.
        self.merge_all_non_conflicting(false);
    }

    fn action_merge_all(&self) {
        if self.num_panes < 3 {
            return;
        }
        // Panes are [local, base, remote]; merge non-conflicting changes from
        // both sides into the base pane, matching the original `merge_3_files`.
        let base = buffer_text_lines(&self.panes[1].buffer);
        let local = buffer_text_lines(&self.panes[0].buffer);
        let remote = buffer_text_lines(&self.panes[2].buffer);

        let differ = ThreeWayDiffer::new(base, local, remote);
        let result = differ.merge();

        let dst_buffer = &self.panes[1].buffer;
        dst_buffer.begin_user_action();
        dst_buffer.set_text(&result.merged.join("\n"));
        dst_buffer.end_user_action();

        self.compute_diff();
    }

    fn action_format_as_patch(&self) {
        // Generate patch from pane 0 → pane 1 diff.
        let fp = self
            .focused_pane
            .get()
            .min(self.num_panes.saturating_sub(1));
        let (left_idx, right_idx) = if fp == 0 || self.num_panes == 2 {
            (0, 1)
        } else {
            (1, fp.min(self.num_panes - 1))
        };

        let left_name = self
            .labels
            .borrow()
            .get(left_idx)
            .cloned()
            .unwrap_or_else(|| format!("pane_{}", left_idx + 1));
        let right_name = self
            .labels
            .borrow()
            .get(right_idx)
            .cloned()
            .unwrap_or_else(|| format!("pane_{}", right_idx + 1));

        let left_lines: Vec<String> = buffer_text_lines(&self.panes[left_idx].buffer);
        let right_lines: Vec<String> = buffer_text_lines(&self.panes[right_idx].buffer);

        let patch = crate::ui::patch_dialog::generate_patch(
            &left_name,
            &right_name,
            &left_lines,
            &right_lines,
        );

        let patch_dialog = crate::ui::patch_dialog::PatchDialog::new(&patch);
        patch_dialog.present();
    }

    fn action_swap_panes(&self) {
        if self.num_panes < 2 {
            return;
        }

        // Guard: check for unsaved or unnamed files (mirrors original Meld).
        let file_paths = self.file_paths.borrow();
        let gfiles: [Option<gio::File>; 2] = [
            file_paths.first().and_then(|f| f.as_ref().cloned()),
            file_paths.get(1).and_then(|f| f.as_ref().cloned()),
        ];
        drop(file_paths);
        let have_unnamed = gfiles.iter().any(|f| f.is_none());
        let have_modified =
            self.panes[0].buffer.is_modified() || self.panes[1].buffer.is_modified();
        let allow_blank_swap = self.num_panes == 2 && self.merge_output.borrow().is_none();
        let unnamed_has_text = (gfiles[0].is_none() && !self.pane_buffer_is_empty(0))
            || (gfiles[1].is_none() && !self.pane_buffer_is_empty(1));

        if have_modified || (have_unnamed && (!allow_blank_swap || unnamed_has_text)) {
            self.shared_msgarea.show_warning(&tr!(
                "Can't swap unsaved files. Save files to disk before swapping panes."
            ));
            return;
        }

        // Swap labels.
        {
            let mut labels = self.labels.borrow_mut();
            if labels.len() >= 2 {
                labels.swap(0, 1);
            }
        }

        // Swap file associations and reload, preserving blank slots.
        let swapped = [gfiles[1].clone(), gfiles[0].clone()];
        self.load_pane_slots(&swapped);
    }

    fn toggle_overview_map(&self) {
        let visible = self.overview_map_box.is_visible();
        let new_visible = !visible;
        self.overview_map_box.set_visible(new_visible);
        if let Ok(mut settings) = MeldSettings::load() {
            settings.show_overview_map = new_visible;
            let _ = settings.save();
        }
    }

    fn toggle_lock_scrolling(&self) {
        let locked = self.lock_scrolling.get();
        self.lock_scrolling.set(!locked);
        log::info!("Lock scrolling: {}", !locked);
    }
}

impl Drop for FileDiff {
    fn drop(&mut self) {
        if let Some(id) = self.busy_clear_source.borrow_mut().take() {
            id.remove();
        }
        if let Some(id) = self.inline_job_source.borrow_mut().take() {
            id.remove();
        }
        self.diff_state.borrow_mut().cancel_all();
        self.stop_file_monitoring();
        if let Some(out) = self.merge_output.borrow().as_ref() {
            if self.num_panes >= 3 {
                let text = buffer_text_lines(&self.panes[self.num_panes - 1].buffer).join("\n");
                let _ = std::fs::write(out, &text);
            }
        }
    }
}

fn highlight_range(buffer: &gsv::Buffer, tag_name: &str, start_line: usize, end_line: usize) {
    if start_line >= end_line {
        return;
    }
    let tag_table = buffer.tag_table();
    let s = iter_at_line_or_end(buffer, start_line as i32);
    let e = iter_at_line_or_end(buffer, end_line as i32);
    if let Some(tag) = tag_table.lookup(tag_name) {
        buffer.apply_tag(&tag, &s, &e);
    }
}

/// Apply a busy transition to the page state, pane cursors, and busy watch.
///
/// Cursors are captured on entry and restored on exit: the text views set
/// their own I-beam cursor, so clearing it with `None` would lose it.
fn set_busy_state(
    busy: &Rc<Cell<bool>>,
    busy_watch: &BusyWatch,
    views: &[gsv::View],
    container: &gtk::Box,
    saved_cursors: &Rc<RefCell<Vec<Option<gdk::Cursor>>>>,
    value: bool,
) {
    if busy.get() == value {
        return;
    }
    busy.set(value);

    if value {
        let mut saved = saved_cursors.borrow_mut();
        saved.clear();
        for view in views {
            let previous = view.cursor();
            view.set_cursor_from_name(Some("wait"));
            saved.push(previous);
        }
        container.set_cursor_from_name(Some("wait"));
    } else {
        let mut saved = saved_cursors.borrow_mut();
        for (view, previous) in views.iter().zip(saved.drain(..)) {
            view.set_cursor(previous.as_ref());
        }
        container.set_cursor(None);
    }

    if let Some(cb) = busy_watch.borrow().as_ref() {
        cb();
    }
}

/// Clear the busy state once the panes' layout stops growing, or after a hard
/// timeout so the wait cursor/banner can never get stuck.
fn defer_busy_clear(
    busy: Rc<Cell<bool>>,
    busy_watch: BusyWatch,
    views: Vec<gsv::View>,
    container: gtk::Box,
    saved_cursors: Rc<RefCell<Vec<Option<gdk::Cursor>>>>,
    source_slot: Rc<RefCell<Option<glib::SourceId>>>,
    progress: Rc<Cell<f32>>,
) {
    // Cancel a previous pending clear. A timer sets the slot to None before it
    // breaks, so a completed source is never removed twice.
    if let Some(id) = source_slot.borrow_mut().take() {
        id.remove();
    }

    fn upper_values(views: &[gsv::View]) -> Vec<f64> {
        views
            .iter()
            .map(|v| v.vadjustment().map(|a| a.upper()).unwrap_or(0.0))
            .collect()
    }

    let mut tracker = ProgressSettleTracker::new(upper_values(&views), 2, 10_000);
    let start = std::time::Instant::now();
    let slot = Rc::clone(&source_slot);

    let id = glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
        let current = upper_values(&views);
        let elapsed_ms = start.elapsed().as_millis() as u64;
        match tracker.observe(&current, progress.get(), elapsed_ms) {
            SettleOutcome::Waiting => glib::ControlFlow::Continue,
            SettleOutcome::Settled | SettleOutcome::TimedOut => {
                *slot.borrow_mut() = None;
                set_busy_state(
                    &busy,
                    &busy_watch,
                    &views,
                    &container,
                    &saved_cursors,
                    false,
                );
                glib::ControlFlow::Break
            }
        }
    });
    *source_slot.borrow_mut() = Some(id);
}

/// Extract text from a GtkSourceBuffer as a Vec of line strings.
pub fn buffer_text_lines(buffer: &gsv::Buffer) -> Vec<String> {
    let start = buffer.start_iter();
    let end = buffer.end_iter();
    let text = buffer.text(&start, &end, true);
    let mut lines: Vec<String> = text.as_str().lines().map(|l| l.to_owned()).collect();
    // GtkBuffer counts a trailing \n as an extra line.  str::lines()
    // drops it.  Pad to match the buffer's line count so diffs see
    // trailing-empty-line insertions/deletions.
    let expected = buffer.line_count().max(0) as usize;
    if lines.len() < expected {
        lines.push(String::new());
    }
    lines
}

/// Get an iterator at the given line, or the buffer end iterator if
/// the line equals `line_count()`.  `iter_at_line_offset` returns
/// `None` in gtk4-rs when the C call returns the end iter.
pub fn iter_at_line_or_end(buffer: &gsv::Buffer, line: i32) -> gtk::TextIter {
    buffer
        .iter_at_line_offset(line, 0)
        .unwrap_or_else(|| buffer.end_iter())
}

fn diff_tag_names() -> Vec<&'static str> {
    vec![
        "diff-delete",
        "diff-insert",
        "diff-insert-marker",
        "diff-replace",
        "diff-conflict",
        "diff-inline",
        "diff-inline-delete",
        "diff-inline-insert",
        "diff-inline-replace",
    ]
}

/// Returns 1 for Shift, 2 for Ctrl, 0 otherwise (keyval-based modifier bit).
fn modifier_bit(keyval: gdk::Key) -> u32 {
    let name = keyval.name();
    if name.as_deref() == Some("Shift_L") || name.as_deref() == Some("Shift_R") {
        1
    } else if name.as_deref() == Some("Control_L") || name.as_deref() == Some("Control_R") {
        2
    } else {
        0
    }
}

/// Apply the mode corresponding to the held-modifier bitmask.
fn apply_mode(cells: &[Rc<Cell<ActionMode>>], mask: u32) {
    let new_mode = if mask & 2 != 0 {
        ActionMode::Insert
    } else if mask & 1 != 0 {
        ActionMode::Delete
    } else {
        ActionMode::Replace
    };
    for cell in cells {
        if cell.get() != new_mode {
            cell.set(new_mode);
        }
    }
}

fn clear_diff_tags_single(buffer: &gsv::Buffer, tag_table: &gtk::TextTagTable) {
    for name in diff_tag_names() {
        if let Some(tag) = tag_table.lookup(name) {
            let s = buffer.start_iter();
            let e = buffer.end_iter();
            buffer.remove_tag(&tag, &s, &e);
        }
    }
}

fn ensure_diff_tags(tag_table: &gtk::TextTagTable) {
    // Match the original Meld base style scheme exactly.  The *fill* (light)
    // colour is used for the paragraph background; the more saturated *line*
    // colour is drawn as the 1px chunk outline by the per-pane overlay (see
    // `setup_insert_overlays`).  Centralised in `crate::ui::style`.
    //   meld:insert  fill=#d0ffa3  line=#a5ff4c
    //   meld:replace fill=#bdddff  line=#65b2ff
    //   meld:conflict fill=#ffa5a3 line=#ff4f4c
    // Only paragraph_background is set â€” no foreground override â€” so syntax
    // highlighting is preserved.
    // diff-insert: light-green full-line fill.
    if tag_table.lookup("diff-insert").is_none() {
        let tag = gtk::TextTag::builder()
            .name("diff-insert")
            .paragraph_background(
                style::fill_hex(DiffOp::Insert).unwrap_or_else(|| "#d0ffa3".to_string()),
            )
            .build();
        tag_table.add(&tag);
    }
    // diff-replace: uniform light-blue fill â€” the dark-blue accent is applied
    // per-word via diff-inline-replace tags on changed tokens only.
    if tag_table.lookup("diff-replace").is_none() {
        let tag = gtk::TextTag::builder()
            .name("diff-replace")
            .paragraph_background(
                style::fill_hex(DiffOp::Replace).unwrap_or_else(|| "#bdddff".to_string()),
            )
            .build();
        tag_table.add(&tag);
    }
    // diff-delete uses the same fill as diff-insert â€” matching Meld's
    // get_common_theme where delete â†’ insert colour lookup.
    if tag_table.lookup("diff-delete").is_none() {
        let tag = gtk::TextTag::builder()
            .name("diff-delete")
            .paragraph_background(
                style::fill_hex(DiffOp::Delete).unwrap_or_else(|| "#d0ffa3".to_string()),
            )
            .build();
        tag_table.add(&tag);
    }
    // diff-conflict: full-line conflict fill (3-way merge conflicts).
    if tag_table.lookup("diff-conflict").is_none() {
        let tag = gtk::TextTag::builder()
            .name("diff-conflict")
            .paragraph_background(style::conflict_fill_hex())
            .build();
        tag_table.add(&tag);
    }
    // Inline differences within a line â€” single intense blue for BOTH panes,
    // matching the original Meld "meld:inline" style (background only, so the
    // syntax foreground shows through in both light and dark themes).
    // Use GtkSource.Tag (not plain GtkTextTag) with draw_spaces = true so
    // that whitespace changes are visible, matching Python Meld behaviour.
    if tag_table.lookup("diff-inline").is_none() {
        let tag = gsv::Tag::new(Some("diff-inline"));
        tag.set_background(Some(&style::inline_hex()));
        tag.set_draw_spaces(true);
        tag_table.add(&tag);
    }
    // Differentiated inline tags for delete/insert/replace at token level.
    // These use GtkSource.Tag with draw_spaces=true for whitespace visibility.
    if tag_table.lookup("diff-inline-delete").is_none() {
        let tag = gsv::Tag::new(Some("diff-inline-delete"));
        tag.set_background(Some(&style::inline_delete_hex()));
        tag.set_draw_spaces(true);
        tag_table.add(&tag);
    }
    if tag_table.lookup("diff-inline-insert").is_none() {
        let tag = gsv::Tag::new(Some("diff-inline-insert"));
        tag.set_background(Some(&style::inline_insert_hex()));
        tag.set_draw_spaces(true);
        tag_table.add(&tag);
    }
    if tag_table.lookup("diff-inline-replace").is_none() {
        let tag = gsv::Tag::new(Some("diff-inline-replace"));
        tag.set_background(Some(&style::inline_replace_hex()));
        tag.set_draw_spaces(true);
        tag_table.add(&tag);
    }
    if tag_table.lookup("diff-insert-marker").is_none() {
        let tag = gtk::TextTag::builder()
            .name("diff-insert-marker")
            .paragraph_background(
                style::line_hex(DiffOp::Insert).unwrap_or_else(|| "#a5ff4c".to_string()),
            )
            .build();
        tag_table.add(&tag);
    }
    // Priority order: diff fills < current-chunk tint < fading highlight.
    // Creating all three here fixes their GtkTextTag priority deterministically,
    // independent of the order in which they are first applied.
    if tag_table.lookup(CURRENT_CHUNK_TAG).is_none() {
        let tag = gtk::TextTag::builder().name(CURRENT_CHUNK_TAG).build();
        tag_table.add(&tag);
    }
    if tag_table.lookup("meld-fading-highlight").is_none() {
        let tag = gtk::TextTag::builder()
            .name("meld-fading-highlight")
            .background("#ffff00")
            .paragraph_background("rgba(255,255,0,0.35)")
            .build();
        tag_table.add(&tag);
    }
}

/// Re-apply the current theme colours to the diff text tags in `tag_table`.
///
/// `ensure_diff_tags` creates each tag once with fixed colours; when the
/// appearance changes (interface style, dark/light switch) the tags must be
/// recoloured in place — the ranges already applied to the buffers
/// reference these same tag objects.
fn refresh_diff_tags(tag_table: &gtk::TextTagTable) {
    for (name, color) in [
        ("diff-insert", style::fill_hex(DiffOp::Insert)),
        ("diff-replace", style::fill_hex(DiffOp::Replace)),
        ("diff-delete", style::fill_hex(DiffOp::Delete)),
        ("diff-conflict", Some(style::conflict_fill_hex())),
        ("diff-insert-marker", style::line_hex(DiffOp::Insert)),
    ] {
        if let Some(tag) = tag_table.lookup(name) {
            if let Some(color) = color {
                tag.set_property("paragraph-background", color);
            }
        }
    }
    for (name, color) in [
        ("diff-inline", style::inline_hex()),
        ("diff-inline-delete", style::inline_delete_hex()),
        ("diff-inline-insert", style::inline_insert_hex()),
        ("diff-inline-replace", style::inline_replace_hex()),
    ] {
        if let Some(tag) = tag_table.lookup(name) {
            if let Some(tag) = tag.downcast_ref::<gsv::Tag>() {
                tag.set_background(Some(&color));
            }
        }
    }
}

fn apply_diff_tags_to_buffer(
    buffer: &gsv::Buffer,
    tag_table: &gtk::TextTagTable,
    pane: usize,
    chunks: &[Chunk],
) {
    // Line-level backgrounds are applied eagerly and unconditionally. Inline
    // (word-level) highlighting is scheduled separately in time-sliced idle
    // batches so it can cover the whole file without blocking the UI (issue
    // #45).
    for chunk in chunks {
        let (start, end, tag_name) = match (&chunk.op, pane) {
            (DiffOp::Delete, 0) => (chunk.start_a, chunk.end_a, "diff-delete"),
            (DiffOp::Insert, 1) => (chunk.start_b, chunk.end_b, "diff-insert"),
            (DiffOp::Replace, 0) => (chunk.start_a, chunk.end_a, "diff-replace"),
            (DiffOp::Replace, 1) => (chunk.start_b, chunk.end_b, "diff-replace"),
            _ => continue,
        };
        if start < end {
            let s = iter_at_line_or_end(buffer, start as i32);
            let e = iter_at_line_or_end(buffer, end as i32);
            if let Some(tag) = tag_table.lookup(tag_name) {
                buffer.apply_tag(&tag, &s, &e);
            }
        }
    }
}

/// One unit of deferred inline work: a `Replace` chunk on one pane.
struct InlineTask {
    pane: usize,
    chunk: Chunk,
    /// End line on pane A, used as the progress frontier.
    end_a: usize,
}

/// State for a time-sliced inline-highlighting pass.
struct InlineJob {
    tasks: Vec<InlineTask>,
    index: usize,
    frontier: usize,
    buffers: [gsv::Buffer; 2],
    tag_tables: [gtk::TextTagTable; 2],
    cache: Rc<InlineDiffCache>,
    mode: String,
    progress: Rc<Cell<f32>>,
    total_lines: usize,
    diff_maps: Vec<Rc<DiffMap>>,
    last_drawn_f: f32,
    last_draw: std::time::Instant,
}

/// Schedule inline (word-level) highlighting for all `Replace` chunks.
///
/// Work is processed in short time-sliced batches so a large comparison does
/// not block the GTK main loop and is not truncated at an arbitrary line
/// (issue #45). A newer diff bumps `DiffState`'s generation, which aborts a
/// stale job. Progress is written to `progress` and drives the overview map
/// and the busy indicator.
#[allow(clippy::too_many_arguments)]
fn schedule_inline_highlights(
    chunks: &[Chunk],
    buffers: [gsv::Buffer; 2],
    tag_tables: [gtk::TextTagTable; 2],
    cache: Rc<InlineDiffCache>,
    mode: String,
    generation: u64,
    diff_state: Rc<RefCell<DiffState>>,
    source_slot: Rc<RefCell<Option<glib::SourceId>>>,
    progress: Rc<Cell<f32>>,
    total_lines: usize,
    diff_maps: Vec<Rc<DiffMap>>,
) {
    fn redraw_maps(maps: &[Rc<DiffMap>]) {
        for dm in maps {
            if dm.widget().is_visible() {
                dm.queue_draw();
            }
        }
    }

    if mode == "none" {
        progress.set(1.0);
        redraw_maps(&diff_maps);
        return;
    }

    let planned = crate::diff::inline_plan::planned_tasks(chunks);
    if planned.is_empty() {
        progress.set(1.0);
        redraw_maps(&diff_maps);
        return;
    }

    let tasks: Vec<InlineTask> = planned
        .into_iter()
        .map(|t| InlineTask {
            pane: t.pane,
            chunk: chunks[t.chunk_index].clone(),
            end_a: t.end_a,
        })
        .collect();

    // Cancel any previous job. A completed job sets the slot to None before it
    // breaks, so a stale source is never removed twice.
    if let Some(id) = source_slot.borrow_mut().take() {
        id.remove();
    }

    let job = Rc::new(RefCell::new(InlineJob {
        tasks,
        index: 0,
        frontier: 0,
        buffers,
        tag_tables,
        cache,
        mode,
        progress,
        total_lines,
        diff_maps,
        last_drawn_f: 0.0,
        last_draw: std::time::Instant::now(),
    }));
    let job_handle = Rc::clone(&job);
    let slot = Rc::clone(&source_slot);

    let id = glib::timeout_add_local(std::time::Duration::from_millis(0), move || {
        if diff_state.borrow().generation() != generation {
            *slot.borrow_mut() = None;
            return glib::ControlFlow::Break;
        }

        let mut job = job_handle.borrow_mut();
        let start = std::time::Instant::now();
        while job.index < job.tasks.len() {
            if start.elapsed() >= std::time::Duration::from_millis(8) {
                break;
            }

            let pane = job.tasks[job.index].pane;
            let end_a = job.tasks[job.index].end_a;
            let chunk = job.tasks[job.index].chunk.clone();
            job.index += 1;

            let (buf_idx, other_idx) = if pane == 0 {
                (0usize, 1usize)
            } else {
                (1usize, 0usize)
            };
            let mut budget = usize::MAX;
            apply_inline_diff(
                &job.buffers[buf_idx],
                &job.buffers[other_idx],
                &job.tag_tables[buf_idx],
                &chunk,
                pane,
                job.cache.as_ref(),
                &job.mode,
                &mut budget,
            );
            job.frontier = job.frontier.max(end_a);
        }

        let done = job.index >= job.tasks.len();
        let fraction = if done {
            1.0
        } else {
            crate::diff::inline_plan::progress_fraction(job.frontier, job.total_lines)
        };
        job.progress.set(fraction);

        // The map draw is O(chunks); throttle redraws instead of doing one per
        // 8 ms batch.
        let now = std::time::Instant::now();
        if done
            || fraction - job.last_drawn_f >= 0.005
            || now.duration_since(job.last_draw) >= std::time::Duration::from_millis(100)
        {
            job.last_drawn_f = fraction;
            job.last_draw = now;
            redraw_maps(&job.diff_maps);
        }

        if done {
            *slot.borrow_mut() = None;
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
    *source_slot.borrow_mut() = Some(id);
}

/// Safety bound for inline work on a single `Replace` chunk / legacy pass.
///
/// The eager per-pass budget that stopped highlighting around line 40 000 was
/// removed in favour of time-sliced batches (issue #45). This value now only
/// caps the line span of one chunk that still receives inline highlights, and
/// is used by the legacy `apply_diff_tags` path.
const MAX_INLINE_LINE_PAIRS_PER_PASS: usize = 20_000;

/// Apply inline diff highlighting within a `Replace` chunk.
///
/// Inline diffs are always computed per line, matching Meld. When the two sides
/// have different line counts, the chunk is first re-aligned with a small
/// nested line diff so inserted/deleted lines do not shift every following
/// pair; this keeps the changed numbers highlighted inside large blocks.
/// `"none"` disables inline highlighting entirely.
fn apply_inline_diff(
    buffer: &gsv::Buffer,
    other_buffer: &gsv::Buffer,
    tag_table: &gtk::TextTagTable,
    chunk: &Chunk,
    pane: usize,
    cache: &InlineDiffCache,
    inline_diff_mode: &str,
    budget: &mut usize,
) {
    let (start_a, end_a, start_b, end_b) = (chunk.start_a, chunk.end_a, chunk.start_b, chunk.end_b);
    let count_a = end_a - start_a;
    let count_b = end_b - start_b;

    if inline_diff_mode == "none" || count_a == 0 || count_b == 0 || *budget == 0 {
        return;
    }

    // Do not start inline work on a single wholesale-replacement chunk that is
    // larger than the per-pass budget. Meld computes inline diffs lazily for
    // the visible range; here the work is eager, so such a chunk keeps only
    // the line-level background.
    const MAX_INLINE_CHUNK_LINES: usize = MAX_INLINE_LINE_PAIRS_PER_PASS;
    if count_a > MAX_INLINE_CHUNK_LINES || count_b > MAX_INLINE_CHUNK_LINES {
        return;
    }

    // Above this size, do not run the nested alignment diff: pair by offset so
    // the work stays O(chunk lines).
    const MAX_ALIGN_LINES: usize = 500;

    if count_a != count_b && count_a.max(count_b) <= MAX_ALIGN_LINES {
        // Charge the whole chunk up front: the nested alignment diff is
        // O(chunk²) in the worst case, and this bounds the total alignment
        // work per pass even when many chunks contain few changed pairs.
        let align_cost = count_a.max(count_b);
        if align_cost <= *budget {
            *budget -= align_cost;
            let (buf_a, buf_b) = if pane == 0 {
                (buffer, other_buffer)
            } else {
                (other_buffer, buffer)
            };

            let Some(lines_a) = buffer_lines(buf_a, start_a, end_a) else {
                return;
            };
            let Some(lines_b) = buffer_lines(buf_b, start_b, end_b) else {
                return;
            };

            // Re-align within the chunk; only paired `Replace` lines get an
            // inline highlight, so equal lines (e.g. the `},` after a changed
            // `favIconUrl`) and inserted/deleted lines stay unmarked.
            let aligned = Differ::new(lines_a, lines_b).compare();
            for sub in &aligned.chunks {
                if sub.op != DiffOp::Replace {
                    continue;
                }
                let pairs = (sub.end_a - sub.start_a).min(sub.end_b - sub.start_b);
                for offset in 0..pairs {
                    apply_inline_line_pair(
                        buffer,
                        other_buffer,
                        tag_table,
                        pane,
                        start_a + sub.start_a + offset,
                        start_b + sub.start_b + offset,
                        cache,
                        inline_diff_mode,
                    );
                }
            }
            return;
        }
        // Not enough budget for the nested alignment: fall through to offset
        // pairing with the remaining budget.
    }

    // Equal line counts (or a chunk too large to align): pair by offset.
    let pairs = count_a.min(count_b);
    for offset in 0..pairs {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        apply_inline_line_pair(
            buffer,
            other_buffer,
            tag_table,
            pane,
            start_a + offset,
            start_b + offset,
            cache,
            inline_diff_mode,
        );
    }
}

/// Extract `[start, end)` lines from `buffer` as owned strings.
fn buffer_lines(buffer: &gsv::Buffer, start: usize, end: usize) -> Option<Vec<String>> {
    let mut lines = Vec::with_capacity(end.saturating_sub(start));
    for line in start..end {
        lines.push(buffer_line_text(buffer, line)?);
    }
    Some(lines)
}

/// Read a single line, including hidden characters, as owned text.
fn buffer_line_text(buffer: &gsv::Buffer, line: usize) -> Option<String> {
    let start = buffer.iter_at_line_offset(line as i32, 0)?;
    let end = buffer
        .iter_at_line_offset((line + 1) as i32, 0)
        .unwrap_or_else(|| buffer.end_iter());
    Some(buffer.text(&start, &end, true).to_string())
}

/// Apply inline highlights for one aligned `(a, b)` line pair.
///
/// `line_a` is a line index in the left/A pane and `line_b` in the right/B
/// pane, regardless of which pane is currently being painted.
#[allow(clippy::too_many_arguments)]
fn apply_inline_line_pair(
    buffer: &gsv::Buffer,
    other_buffer: &gsv::Buffer,
    tag_table: &gtk::TextTagTable,
    pane: usize,
    line_a: usize,
    line_b: usize,
    cache: &InlineDiffCache,
    inline_diff_mode: &str,
) {
    let (text_a, text_b) = if pane == 0 {
        (
            buffer_line_text(buffer, line_a),
            buffer_line_text(other_buffer, line_b),
        )
    } else {
        (
            buffer_line_text(other_buffer, line_a),
            buffer_line_text(buffer, line_b),
        )
    };
    let (Some(text_a), Some(text_b)) = (text_a, text_b) else {
        return;
    };
    if text_a.is_empty() || text_b.is_empty() || text_a == text_b {
        return;
    }

    let ranges = match inline_diff_mode {
        "characters" => InlineDiffer::highlight_ranges(&text_a, &text_b),
        "tokens" => (*cache.compare_line_token_ranges(&text_a, &text_b)).clone(),
        _ => return,
    };
    if ranges.is_empty() {
        return;
    }

    let base_line = if pane == 0 { line_a } else { line_b };
    let Some(base_iter) = buffer.iter_at_line_offset(base_line as i32, 0) else {
        return;
    };
    let Some(tag) = tag_table.lookup("diff-inline-replace") else {
        return;
    };

    for range in ranges {
        let (start, end) = if pane == 0 {
            (range.start_a, range.end_a)
        } else {
            (range.start_b, range.end_b)
        };
        if start >= end {
            continue;
        }

        let start_offset = base_iter.offset() as usize + start;
        let end_offset = base_iter.offset() as usize + end;
        let mut s = buffer.iter_at_offset(start_offset as i32);
        let mut e = buffer.iter_at_offset(end_offset as i32);
        if !s.is_cursor_position() {
            s.backward_cursor_position();
        }
        if !e.is_cursor_position() {
            e.forward_cursor_position();
        }
        if s.offset() < e.offset() {
            buffer.apply_tag(&tag, &s, &e);
        }
    }
}

fn ensure_tag_full(
    tag_table: &gtk::TextTagTable,
    name: &str,
    bg: &str,
    fg: &str,
    paragraph_bg: &str,
) {
    if tag_table.lookup(name).is_none() {
        let tag = gtk::TextTag::builder()
            .name(name)
            .background(bg)
            .foreground(fg)
            .paragraph_background(paragraph_bg)
            .build();
        tag_table.add(&tag);
    }
}

fn ensure_tag(tag_table: &gtk::TextTagTable, name: &str, bg: &str, fg: &str) {
    if tag_table.lookup(name).is_none() {
        let tag = gtk::TextTag::builder()
            .name(name)
            .background(bg)
            .foreground(fg)
            .build();
        tag_table.add(&tag);
    }
}

/// Duration of the fading highlight animation for chunk actions (microseconds).
const FADE_DURATION_US: u32 = 500_000; // 500ms

/// Apply a temporary highlight to a range in the buffer, then remove it after
/// a delay. Uses a brief highlight similar to the original Meld's
/// `add_fading_highlight` for visual feedback after chunk operations.
fn add_fading_highlight(buffer: &gsv::Buffer, start: &gtk::TextIter, end: &gtk::TextIter) {
    let tag_table = buffer.tag_table();

    if tag_table.lookup("meld-fading-highlight").is_none() {
        let tag = gtk::TextTag::builder()
            .name("meld-fading-highlight")
            .background("#ffff00")
            .paragraph_background("rgba(255,255,0,0.35)")
            .build();
        tag_table.add(&tag);
    }

    if let Some(tag) = tag_table.lookup("meld-fading-highlight") {
        buffer.apply_tag(&tag, start, end);

        let buffer_clone = buffer.clone();
        let start_offset = start.offset();
        let end_offset = end.offset();
        glib::timeout_add_local(
            std::time::Duration::from_micros(FADE_DURATION_US as u64),
            move || {
                let s = buffer_clone.iter_at_offset(start_offset);
                let e = buffer_clone.iter_at_offset(end_offset);
                if s.offset() < e.offset() {
                    if let Some(t) = buffer_clone.tag_table().lookup("meld-fading-highlight") {
                        buffer_clone.remove_tag(&t, &s, &e);
                    }
                }
                glib::ControlFlow::Break
            },
        );
    }
}

/// Execute a replace operation: copy text from src to dst at the chunk position.
fn execute_replace(src_buffer: &gsv::Buffer, dst_buffer: &gsv::Buffer, chunk: &Chunk) {
    let src_start = iter_at_line_or_end(src_buffer, chunk.start_a as i32);
    let src_end = iter_at_line_or_end(src_buffer, chunk.end_a as i32);

    let mut src_text = if src_start.offset() < src_end.offset() {
        src_buffer.text(&src_start, &src_end, true).to_string()
    } else {
        String::new()
    };
    // Trailing empty lines produce zero visible text between the
    // chunk-start iter and the buffer-end iter â€” include the newline.
    if chunk.end_a == src_buffer.line_count() as usize && src_text.is_empty() {
        src_text.push('\n');
    }

    dst_buffer.begin_user_action();

    let dst_start = iter_at_line_or_end(dst_buffer, chunk.start_b as i32);
    let dst_end = iter_at_line_or_end(dst_buffer, chunk.end_b as i32);

    if dst_start.offset() < dst_end.offset() {
        dst_buffer.delete(&mut dst_start.clone(), &mut dst_end.clone());
    }
    let insert_pos = iter_at_line_or_end(dst_buffer, chunk.start_b as i32);
    dst_buffer.insert(&mut insert_pos.clone(), &src_text);

    // Place cursor at the start of the replaced content for immediate context
    let cursor_pos = iter_at_line_or_end(dst_buffer, chunk.start_b as i32);
    dst_buffer.place_cursor(&cursor_pos);

    dst_buffer.end_user_action();

    let ins = iter_at_line_or_end(dst_buffer, chunk.start_b as i32);
    let line_count = src_text.lines().count().max(1);
    let end = iter_at_line_or_end(dst_buffer, (chunk.start_b + line_count) as i32);
    add_fading_highlight(dst_buffer, &ins, &end);
}

/// Execute a delete operation: remove text from the source buffer.
fn execute_delete(buffer: &gsv::Buffer, chunk: &Chunk) {
    buffer.begin_user_action();

    let start_iter = iter_at_line_or_end(buffer, chunk.start_a.max(0) as i32);
    let end_iter = if chunk.end_a > chunk.start_a {
        iter_at_line_or_end(buffer, chunk.end_a as i32)
    } else {
        start_iter.clone()
    };

    if start_iter.offset() < end_iter.offset() {
        buffer.delete(&mut start_iter.clone(), &mut end_iter.clone());
    }

    buffer.end_user_action();

    // Fading highlight to indicate what was removed (mirrors Meld's visual feedback)
    let hl_start = iter_at_line_or_end(buffer, chunk.start_a.max(0) as i32);
    let hl_end = iter_at_line_or_end(buffer, chunk.start_a.max(0) as i32);
    add_fading_highlight(buffer, &hl_start, &hl_end);
}

/// Execute a copy operation: copy text from src to dst (up or down).
fn execute_copy(src_buffer: &gsv::Buffer, dst_buffer: &gsv::Buffer, chunk: &Chunk, copy_up: bool) {
    let src_start = src_buffer.iter_at_line_offset(chunk.start_a as i32, 0);
    let src_end = src_buffer.iter_at_line_offset(chunk.end_a as i32, 0);

    let mut src_text = if let (Some(s), Some(e)) = (src_start, src_end) {
        if s.offset() < e.offset() {
            src_buffer.text(&s, &e, true).to_string()
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    dst_buffer.begin_user_action();

    let line_count = src_text.lines().count().max(1);
    let insert_line = if copy_up { chunk.start_b } else { chunk.end_b };

    if copy_up {
        if chunk.end_a >= src_buffer.line_count().max(0) as usize
            && chunk.start_b < dst_buffer.line_count().max(0) as usize
        {
            src_text.push('\n');
        }
        let insert_pos = dst_buffer.iter_at_line_offset(chunk.start_b as i32, 0);
        if let Some(mut pos) = insert_pos {
            dst_buffer.insert(&mut pos, &src_text);
        }
    } else {
        let insert_pos = dst_buffer.iter_at_line_offset(chunk.end_b as i32, 0);
        if let Some(mut pos) = insert_pos {
            dst_buffer.insert(&mut pos, &src_text);
        }
    }

    dst_buffer.end_user_action();

    // Fading highlight to indicate the newly inserted content
    let hl_start = iter_at_line_or_end(dst_buffer, insert_line as i32);
    let hl_end = iter_at_line_or_end(dst_buffer, (insert_line + line_count) as i32);
    add_fading_highlight(dst_buffer, &hl_start, &hl_end);
}
