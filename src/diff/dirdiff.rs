#![cfg(feature = "gui")]
//! Full directory comparison with recursive scanning, multi-pane treeviews, and filters.
//!
//! Matches the layout of `dirdiff.ui` — each folder gets its own TreeView with
//! ActionBar, MsgArea, and overview map.

use gio::prelude::*;
use glib::prelude::*;
use gtk4 as gtk;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use crate::config::settings::MeldSettings;
use crate::diff::engine::DiffOp;
use crate::diff::file_compare::{options_from_settings, DirDiffCache, FileCompareOptions};
use crate::tr;
use crate::ui::style;
use crate::window::MeldPage;

use crate::diff::dir_state::{
    classify_file_pair, compute_visibility, resolve_compare_pair, should_show,
    should_strikethrough, side_meta, toggle_filter_state, EntryVisibility, ExpansionState,
    FilenameFilters,
};
pub use crate::diff::dir_state::{DirDiffEntry, DirDiffState, PaneSide};

/// Attach the state colour attributes to a tree column.
///
/// `GtkTreeViewColumn::add_attribute` is deprecated since GTK 4.10 along with
/// the rest of the `TreeView` API, so keep the allowance local to these two
/// calls instead of adding more crate-wide deprecation noise.
#[allow(deprecated)]
fn add_state_color_attributes(column: &gtk::TreeViewColumn, renderer: &gtk::CellRendererText) {
    column.add_attribute(renderer, "foreground", 5);
    column.add_attribute(renderer, "foreground-set", 6);
}

/// Attach the strikethrough attribute to the name column.
#[allow(deprecated)]
fn add_strikethrough_attribute(column: &gtk::TreeViewColumn, renderer: &gtk::CellRendererText) {
    column.add_attribute(renderer, "strikethrough", 8);
}

/// Full directory comparison with multi-pane layout.
pub struct DirDiff {
    container: gtk::Box,
    tree_views: Vec<gtk::TreeView>,
    tree_stores: Vec<gtk::TreeStore>,
    overview_map: gtk::DrawingArea,
    folders: Rc<RefCell<Vec<PathBuf>>>,
    entries: Rc<RefCell<Vec<DirDiffEntry>>>,
    state_filter: Rc<RefCell<HashSet<DirDiffState>>>,
    show_identical: Rc<RefCell<bool>>,
    /// Remembered per-path expand/collapse state for directory rows.
    expansion_state: Rc<RefCell<ExpansionState>>,
    /// Suppresses cross-pane scroll/expansion syncing during programmatic rebuilds.
    suppress_sync: Rc<Cell<bool>>,
    scan_cancel: Rc<RefCell<Option<std::sync::Arc<AtomicBool>>>>,
    scan_source: Rc<RefCell<Option<glib::SourceId>>>,
    /// Cached file-comparison results, avoiding repeated reads.
    cache: std::sync::Arc<DirDiffCache>,
    /// Options controlling how file contents are compared.
    compare_options: Rc<RefCell<FileCompareOptions>>,
    /// Fingerprint of the last applied options, used to avoid needless rescans.
    options_fingerprint: Cell<u64>,
    /// Compiled filename filters applied during scanning.
    filename_filters: Rc<RefCell<FilenameFilters>>,
    /// Fingerprint of the last applied filename filters.
    filename_filters_fingerprint: Cell<u64>,
    /// Callback invoked with the file paths to compare when a row is activated.
    on_open_diff: Rc<RefCell<Option<Box<dyn Fn(Vec<PathBuf>)>>>>,
}

/// Restores the sync-suppression flag when dropped, even on early return.
struct SyncSuppressGuard<'a> {
    cell: &'a Cell<bool>,
    previous: bool,
}

impl<'a> SyncSuppressGuard<'a> {
    fn new(cell: &'a Cell<bool>) -> Self {
        Self {
            cell,
            previous: cell.replace(true),
        }
    }
}

impl Drop for SyncSuppressGuard<'_> {
    fn drop(&mut self) {
        self.cell.set(self.previous);
    }
}

impl DirDiff {
    pub fn new(_num_folders: usize, settings: &MeldSettings) -> Self {
        let compare_options = options_from_settings(settings);
        let options_fingerprint = compare_options.fingerprint();
        let filename_filters = FilenameFilters::from_settings(settings);
        let filename_filters_fingerprint = filename_filters.fingerprint();
        let main_box = gtk::Box::new(gtk::Orientation::Vertical, 0);

        // Toolbar
        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        toolbar.add_css_class("toolbar");
        toolbar.add_css_class("meld-actionbar");

        let compare_btn = gtk::Button::with_label(&tr!("Compare"));
        let refresh_btn = gtk::Button::with_label(&tr!("Refresh"));
        let expand_btn = gtk::Button::with_label(&tr!("Expand All"));
        let collapse_btn = gtk::Button::with_label(&tr!("Collapse All"));
        let new_cb = gtk::CheckButton::with_label(&tr!("New"));
        let modified_cb = gtk::CheckButton::with_label(&tr!("Modified"));
        let missing_cb = gtk::CheckButton::with_label(&tr!("Missing"));
        let identical_cb = gtk::CheckButton::with_label(&tr!("Same"));
        new_cb.set_active(true);
        modified_cb.set_active(true);
        missing_cb.set_active(true);

        toolbar.append(&compare_btn);
        toolbar.append(&refresh_btn);
        toolbar.append(&expand_btn);
        toolbar.append(&collapse_btn);
        toolbar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        toolbar.append(&new_cb);
        toolbar.append(&modified_cb);
        toolbar.append(&missing_cb);
        toolbar.append(&identical_cb);
        main_box.append(&toolbar);

        // Multi-pane treeview container
        let panes_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        panes_hbox.set_vexpand(true);

        let column_types: [glib::Type; 9] = [
            String::static_type(), // 0: name
            String::static_type(), // 1: state
            String::static_type(), // 2: size
            String::static_type(), // 3: modified
            bool::static_type(),   // 4: is_dir
            String::static_type(), // 5: foreground colour
            bool::static_type(),   // 6: foreground-set
            bool::static_type(),   // 7: expand directory with changes
            bool::static_type(),   // 8: strikethrough
        ];

        let tree_views: Rc<RefCell<Vec<gtk::TreeView>>> =
            Rc::new(RefCell::new(Vec::with_capacity(2)));
        let tree_stores: Rc<RefCell<Vec<gtk::TreeStore>>> =
            Rc::new(RefCell::new(Vec::with_capacity(2)));
        let folders: Rc<RefCell<Vec<PathBuf>>> = Rc::new(RefCell::new(Vec::new()));
        let open_diff_cb: Rc<RefCell<Option<Box<dyn Fn(Vec<PathBuf>)>>>> =
            Rc::new(RefCell::new(None));

        for _i in 0..2 {
            let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);

            let scrolled = gtk::ScrolledWindow::new();
            scrolled.set_vexpand(true);
            scrolled.set_hexpand(true);

            let store = gtk::TreeStore::new(&column_types);
            let tree_view = gtk::TreeView::with_model(&store);
            tree_view.set_headers_visible(true);
            tree_view.set_enable_search(true);

            let cb_weak = Rc::downgrade(&open_diff_cb);
            let folders_row = Rc::clone(&folders);
            tree_view.connect_row_activated(move |tv, _path, _col| {
                let Some(rel) = selected_rel_path(tv) else {
                    return;
                };
                let cb = match cb_weak.upgrade() {
                    Some(cb) => cb,
                    None => return,
                };
                let guard = cb.borrow();
                let Some(handler) = guard.as_ref() else {
                    return;
                };

                // Resolve the same relative path on both panes; keep only
                // regular files (directories are ignored). The folder borrow
                // is released before the callback opens another tab.
                let paths: Vec<PathBuf> = {
                    let folders = folders_row.borrow();
                    folders
                        .iter()
                        .take(2)
                        .map(|root| root.join(&rel))
                        .filter(|candidate| candidate.is_file())
                        .collect()
                };
                if paths.is_empty() {
                    return;
                }
                handler(paths);
            });

            let columns = ["Name", "State", "Size", "Modified"];
            for (i, col_name) in columns.iter().enumerate() {
                let renderer = gtk::CellRendererText::new();
                let column = gtk::TreeViewColumn::new();
                column.set_title(&tr!(*col_name));
                column.pack_start(&renderer, true);
                column.add_attribute(&renderer, "text", i as i32);
                if i <= 1 {
                    // Colour the name and state cells by entry state.
                    add_state_color_attributes(&column, &renderer);
                }
                if i == 0 {
                    add_strikethrough_attribute(&column, &renderer);
                }
                column.set_resizable(true);
                column.set_min_width(80);
                tree_view.append_column(&column);
            }

            scrolled.set_child(Some(&tree_view));
            vbox.append(&scrolled);
            panes_hbox.append(&vbox);

            tree_views.borrow_mut().push(tree_view);
            tree_stores.borrow_mut().push(store);
        }

        main_box.append(&panes_hbox);

        let suppress_sync: Rc<Cell<bool>> = Rc::new(Cell::new(false));
        let expansion_state: Rc<RefCell<ExpansionState>> =
            Rc::new(RefCell::new(ExpansionState::new()));
        connect_scroll_sync(&tree_views.borrow(), Rc::clone(&suppress_sync));
        connect_expansion_sync(
            &tree_views.borrow(),
            Rc::clone(&suppress_sync),
            Rc::clone(&expansion_state),
        );

        let entries: Rc<RefCell<Vec<DirDiffEntry>>> = Rc::new(RefCell::new(Vec::new()));
        let state_filter: Rc<RefCell<HashSet<DirDiffState>>> = Rc::new(RefCell::new({
            let mut s = HashSet::new();
            s.insert(DirDiffState::New);
            s.insert(DirDiffState::Modified);
            s.insert(DirDiffState::Missing);
            s
        }));
        let show_identical: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));

        // Overview (chunk) map on the right edge.
        let overview_map = build_dir_overview_map(&entries, &tree_views);
        overview_map.set_visible(settings.show_overview_map);
        panes_hbox.append(&overview_map);

        // Button connections using Rc clones
        let tv_cmp = Rc::clone(&tree_views);
        let folders_cmp = Rc::clone(&folders);
        let cb_cmp = Rc::downgrade(&open_diff_cb);
        compare_btn.connect_clicked(move |_| {
            let paths = {
                let views = tv_cmp.borrow();
                let Some(left_tv) = views.first() else {
                    return;
                };
                let Some(right_tv) = views.get(1) else {
                    return;
                };
                let left_rel = selected_rel_path(left_tv);
                let right_rel = selected_rel_path(right_tv);
                let folders = folders_cmp.borrow();
                resolve_compare_pair(&folders, left_rel.as_deref(), right_rel.as_deref())
                    .map(|(left, right)| vec![left, right])
            };
            let Some(paths) = paths else {
                return;
            };
            let Some(cb) = cb_cmp.upgrade() else {
                return;
            };
            let guard = cb.borrow();
            let Some(handler) = guard.as_ref() else {
                return;
            };
            handler(paths);
        });

        let tv_expand = Rc::clone(&tree_views);
        let sup_expand = Rc::clone(&suppress_sync);
        let ex_expand = Rc::clone(&expansion_state);
        expand_btn.connect_clicked(move |_| {
            {
                let views = tv_expand.borrow();
                if let Some(tv) = views.first() {
                    if let Some(model) = tv.model() {
                        if let Ok(store) = model.downcast::<gtk::TreeStore>() {
                            let mut state = ex_expand.borrow_mut();
                            record_all_dir_state(&store, true, &mut state);
                        }
                    }
                }
            }
            let _guard = SyncSuppressGuard::new(&sup_expand);
            for tv in tv_expand.borrow().iter() {
                tv.expand_all();
            }
        });
        let tv_collapse = Rc::clone(&tree_views);
        let sup_collapse = Rc::clone(&suppress_sync);
        let ex_collapse = Rc::clone(&expansion_state);
        collapse_btn.connect_clicked(move |_| {
            {
                let views = tv_collapse.borrow();
                if let Some(tv) = views.first() {
                    if let Some(model) = tv.model() {
                        if let Ok(store) = model.downcast::<gtk::TreeStore>() {
                            let mut state = ex_collapse.borrow_mut();
                            record_all_dir_state(&store, false, &mut state);
                        }
                    }
                }
            }
            let _guard = SyncSuppressGuard::new(&sup_collapse);
            for tv in tv_collapse.borrow().iter() {
                tv.collapse_all();
            }
        });

        let tv_rf = Rc::clone(&tree_views);
        let e_rf = Rc::clone(&entries);
        let sf_rf = Rc::clone(&state_filter);
        let si_rf = Rc::clone(&show_identical);
        let sup_rf = Rc::clone(&suppress_sync);
        let ex_rf = Rc::clone(&expansion_state);
        refresh_btn.connect_clicked(move |_| {
            repopulate_all(&tv_rf, &e_rf, &sf_rf, &si_rf, &sup_rf, &ex_rf);
        });

        // Filter toggles
        let tv_new = Rc::clone(&tree_views);
        let e_new = Rc::clone(&entries);
        let sf_new = Rc::clone(&state_filter);
        let si_new = Rc::clone(&show_identical);
        let sup_new = Rc::clone(&suppress_sync);
        let ex_new = Rc::clone(&expansion_state);
        new_cb.connect_toggled(move |cb| {
            toggle_filter_state(&sf_new, DirDiffState::New, cb.is_active());
            repopulate_all(&tv_new, &e_new, &sf_new, &si_new, &sup_new, &ex_new);
        });

        let tv_mod = Rc::clone(&tree_views);
        let e_mod = Rc::clone(&entries);
        let sf_mod = Rc::clone(&state_filter);
        let si_mod = Rc::clone(&show_identical);
        let sup_mod = Rc::clone(&suppress_sync);
        let ex_mod = Rc::clone(&expansion_state);
        modified_cb.connect_toggled(move |cb| {
            toggle_filter_state(&sf_mod, DirDiffState::Modified, cb.is_active());
            repopulate_all(&tv_mod, &e_mod, &sf_mod, &si_mod, &sup_mod, &ex_mod);
        });

        let tv_miss = Rc::clone(&tree_views);
        let e_miss = Rc::clone(&entries);
        let sf_miss = Rc::clone(&state_filter);
        let si_miss = Rc::clone(&show_identical);
        let sup_miss = Rc::clone(&suppress_sync);
        let ex_miss = Rc::clone(&expansion_state);
        missing_cb.connect_toggled(move |cb| {
            toggle_filter_state(&sf_miss, DirDiffState::Missing, cb.is_active());
            repopulate_all(&tv_miss, &e_miss, &sf_miss, &si_miss, &sup_miss, &ex_miss);
        });

        let tv_ident = Rc::clone(&tree_views);
        let e_ident = Rc::clone(&entries);
        let sf_ident = Rc::clone(&state_filter);
        let si_ident = Rc::clone(&show_identical);
        let sup_ident = Rc::clone(&suppress_sync);
        let ex_ident = Rc::clone(&expansion_state);
        identical_cb.connect_toggled(move |cb| {
            *si_ident.borrow_mut() = cb.is_active();
            repopulate_all(
                &tv_ident, &e_ident, &sf_ident, &si_ident, &sup_ident, &ex_ident,
            );
        });

        // Collect TreeView/Store from Rc before moving into Self
        let collected_views: Vec<gtk::TreeView> = tree_views.borrow().clone();
        let collected_stores: Vec<gtk::TreeStore> = tree_stores.borrow().clone();

        Self {
            container: main_box,
            tree_views: collected_views,
            tree_stores: collected_stores,
            overview_map,
            folders,
            entries,
            state_filter,
            show_identical,
            expansion_state,
            suppress_sync,
            scan_cancel: Rc::new(RefCell::new(None)),
            scan_source: Rc::new(RefCell::new(None)),
            cache: std::sync::Arc::new(DirDiffCache::new()),
            compare_options: Rc::new(RefCell::new(compare_options)),
            options_fingerprint: Cell::new(options_fingerprint),
            filename_filters: Rc::new(RefCell::new(filename_filters)),
            filename_filters_fingerprint: Cell::new(filename_filters_fingerprint),
            on_open_diff: open_diff_cb,
        }
    }

    pub fn set_folders(&self, gfiles: &[gio::File]) {
        let mut folders = self.folders.borrow_mut();
        folders.clear();
        for f in gfiles {
            if let Some(path) = f.path() {
                folders.push(path.to_path_buf());
            }
        }
        drop(folders);
        self.expansion_state.borrow_mut().clear();
    }

    /// Set the callback invoked when a file row is activated (double-click or
    /// Enter). It receives the path of the same relative file on each side,
    /// keeping only the sides where a regular file exists.
    pub fn set_open_diff_callback<F: Fn(Vec<PathBuf>) + 'static>(&self, f: F) {
        *self.on_open_diff.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_locations(&self) {
        let folders = self.folders.borrow();
        if folders.len() < 2 {
            return;
        }
        let dir_a = folders[0].clone();
        let dir_b = folders[1].clone();
        drop(folders);

        self.cancel_scan();

        {
            let _guard = SyncSuppressGuard::new(&self.suppress_sync);
            self.entries.borrow_mut().clear();
            for tv in &self.tree_views {
                if let Some(model) = tv.model() {
                    if let Ok(store) = model.downcast::<gtk::TreeStore>() {
                        store.clear();
                    }
                }
            }
        }

        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        *self.scan_cancel.borrow_mut() = Some(std::sync::Arc::clone(&cancel));

        let (tx, rx) = mpsc::channel();
        let cancel_clone = std::sync::Arc::clone(&cancel);

        let cache = std::sync::Arc::clone(&self.cache);
        let opts = self.compare_options.borrow().clone();
        let filters = self.filename_filters.borrow().clone();

        std::thread::spawn(move || {
            let result = scan_recursive(&dir_a, &dir_b, &cache, &opts, &filters);
            if cancel_clone.load(Ordering::SeqCst) {
                return;
            }
            let _ = tx.send(result);
        });

        let entries_ref = Rc::clone(&self.entries);
        let tree_views = self.tree_views.clone();
        let state_filter = Rc::clone(&self.state_filter);
        let show_identical = Rc::clone(&self.show_identical);
        let expansion_state = Rc::clone(&self.expansion_state);
        let suppress_sync = Rc::clone(&self.suppress_sync);
        let scan_source = Rc::clone(&self.scan_source);

        let source_id =
            glib::timeout_add_local(Duration::from_millis(100), move || match rx.try_recv() {
                Ok(result) => {
                    // The source removes itself when we return Break. Clear the
                    // slot first so a later cancel_scan() cannot try to remove it.
                    *scan_source.borrow_mut() = None;
                    *entries_ref.borrow_mut() = result;
                    let expansion = expansion_state.borrow().clone();
                    for (i, tv) in tree_views.iter().enumerate() {
                        repopulate_tree(
                            tv,
                            PaneSide::from_index(i),
                            &entries_ref.borrow(),
                            &state_filter.borrow(),
                            *show_identical.borrow(),
                            &suppress_sync,
                            &expansion,
                        );
                    }
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => {
                    *scan_source.borrow_mut() = None;
                    glib::ControlFlow::Break
                }
            });
        *self.scan_source.borrow_mut() = Some(source_id);
    }

    fn cancel_scan(&self) {
        if let Some(cancel) = self.scan_cancel.borrow_mut().take() {
            cancel.store(true, Ordering::SeqCst);
        }
        if let Some(src) = self.scan_source.borrow_mut().take() {
            // A timeout source is destroyed as soon as its callback returns
            // Break. Be defensive about a stale ID so filter changes can never
            // turn that GLib critical into a panic across the GTK FFI boundary.
            if glib::MainContext::default()
                .find_source_by_id(&src)
                .is_some()
            {
                src.remove();
            }
        }
    }

    pub fn auto_compare(&self) {
        self.set_locations();
    }
}

impl MeldPage for DirDiff {
    fn widget(&self) -> &gtk::Widget {
        self.container.upcast_ref()
    }
    fn close(&self) -> gtk::ResponseType {
        self.cancel_scan();
        gtk::ResponseType::Ok
    }
    fn apply_settings(&self, settings: &MeldSettings) {
        // Install the diff-colour theme first so the repopulated rows
        // below use the new colours.
        crate::ui::style::set_diff_theme(settings);

        self.overview_map.set_visible(settings.show_overview_map);

        let next_options = options_from_settings(settings);
        let next_options_fingerprint = next_options.fingerprint();
        let next_filters = FilenameFilters::from_settings(settings);
        let next_filters_fingerprint = next_filters.fingerprint();

        let options_changed = next_options_fingerprint != self.options_fingerprint.get();
        let filters_changed = next_filters_fingerprint != self.filename_filters_fingerprint.get();
        if options_changed || filters_changed {
            *self.compare_options.borrow_mut() = next_options;
            self.options_fingerprint.set(next_options_fingerprint);
            *self.filename_filters.borrow_mut() = next_filters;
            self.filename_filters_fingerprint
                .set(next_filters_fingerprint);
            self.cache.clear();
            self.set_locations();
            return;
        }

        let expansion = self.expansion_state.borrow().clone();
        for (i, tv) in self.tree_views.iter().enumerate() {
            repopulate_tree(
                tv,
                PaneSide::from_index(i),
                &self.entries.borrow(),
                &self.state_filter.borrow(),
                *self.show_identical.borrow(),
                &self.suppress_sync,
                &expansion,
            );
        }
    }
    fn show_filters(&self) -> (bool, bool, bool) {
        (false, true, false)
    }

    fn action_refresh(&self) {
        self.auto_compare();
    }

    fn supported_view_actions(&self) -> &'static [&'static str] {
        &[
            "open-external",
            "refresh",
            "find",
            "show-overview-map",
            "swap-2-panes",
        ]
    }

    fn action_stop(&self) {
        self.cancel_scan();
    }

    fn action_open_external(&self) {
        let pane = self
            .tree_views
            .iter()
            .position(|tv| tv.is_focus())
            .unwrap_or(0);
        let Some(root) = self.folders.borrow().get(pane).cloned() else {
            return;
        };
        let Some(rel) = selected_rel_path(&self.tree_views[pane]) else {
            return;
        };
        let full = root.join(rel);
        let path_str = full.to_string_lossy().into_owned();
        crate::utils::external::open_files_external(&[path_str]);
    }

    fn action_swap_panes(&self) {
        self.folders.borrow_mut().reverse();
        self.set_locations();
    }

    fn action_find(&self) {
        let pane = self
            .tree_views
            .iter()
            .position(|tv| tv.is_focus())
            .unwrap_or(0);
        if let Some(tv) = self.tree_views.get(pane) {
            tv.emit_start_interactive_search();
        }
    }

    fn toggle_overview_map(&self) {
        let visible = !self.overview_map.is_visible();
        self.overview_map.set_visible(visible);
        if let Ok(mut settings) = MeldSettings::load() {
            settings.show_overview_map = visible;
            let _ = settings.save();
        }
    }
}

// Recursive scanning

fn scan_recursive(
    dir_a: &Path,
    dir_b: &Path,
    cache: &DirDiffCache,
    opts: &FileCompareOptions,
    filters: &FilenameFilters,
) -> Vec<DirDiffEntry> {
    let mut file_map: HashMap<String, (Option<std::fs::DirEntry>, Option<std::fs::DirEntry>)> =
        HashMap::new();
    collect_entries(dir_a, &mut file_map, true, filters);
    collect_entries(dir_b, &mut file_map, false, filters);

    let mut result = Vec::new();
    for (name, (entry_a, entry_b)) in &file_map {
        let meta_a = entry_a.as_ref().and_then(|e| e.metadata().ok());
        let meta_b = entry_b.as_ref().and_then(|e| e.metadata().ok());
        let (is_dir, presence_state) = detect_entry_state(meta_a.as_ref(), meta_b.as_ref());

        let entry = if let (Some(a), Some(b)) = (entry_a, entry_b) {
            if is_dir {
                let children = scan_recursive(&a.path(), &b.path(), cache, opts, filters);
                DirDiffEntry {
                    name: name.clone(),
                    state: presence_state.unwrap_or(DirDiffState::Same),
                    size_a: 0,
                    size_b: 0,
                    modified_a: 0,
                    modified_b: 0,
                    is_dir: true,
                    children,
                }
            } else {
                let size_a = meta_a.as_ref().map(|m| m.len()).unwrap_or(0);
                let size_b = meta_b.as_ref().map(|m| m.len()).unwrap_or(0);
                let mod_a = extract_ts(meta_a.as_ref());
                let mod_b = extract_ts(meta_b.as_ref());
                let final_state = match presence_state {
                    Some(state) => state,
                    None => classify_file_pair(
                        a.path().as_path(),
                        b.path().as_path(),
                        size_a,
                        size_b,
                        cache,
                        opts,
                    ),
                };
                DirDiffEntry {
                    name: name.clone(),
                    state: final_state,
                    size_a,
                    size_b,
                    modified_a: mod_a,
                    modified_b: mod_b,
                    is_dir: false,
                    children: Vec::new(),
                }
            }
        } else {
            let size_a = meta_a.as_ref().map(|m| m.len()).unwrap_or(0);
            let size_b = meta_b.as_ref().map(|m| m.len()).unwrap_or(0);
            DirDiffEntry {
                name: name.clone(),
                state: presence_state.unwrap_or(DirDiffState::Error),
                size_a,
                size_b,
                modified_a: extract_ts(meta_a.as_ref()),
                modified_b: extract_ts(meta_b.as_ref()),
                is_dir,
                children: Vec::new(),
            }
        };

        result.push(entry);
    }

    result.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    result
}

fn collect_entries(
    dir: &Path,
    map: &mut HashMap<String, (Option<std::fs::DirEntry>, Option<std::fs::DirEntry>)>,
    is_left: bool,
    filters: &FilenameFilters,
) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if filters.is_filtered(&name) {
                continue;
            }
            let slot = map.entry(name).or_insert((None, None));
            if is_left {
                slot.0 = Some(entry);
            } else {
                slot.1 = Some(entry);
            }
        }
    }
}

/// Detect whether an entry pair is a directory and, for one-sided entries or
/// directories, its state. Both-present regular files return `None` and are
/// classified by content in `scan_recursive`.
fn detect_entry_state(
    ma: Option<&std::fs::Metadata>,
    mb: Option<&std::fs::Metadata>,
) -> (bool, Option<DirDiffState>) {
    match (ma, mb) {
        (None, Some(_)) => (false, Some(DirDiffState::Missing)),
        (Some(_), None) => (false, Some(DirDiffState::New)),
        (Some(ma), Some(mb)) => {
            if ma.is_dir() || mb.is_dir() {
                (true, Some(DirDiffState::Same))
            } else {
                (false, None)
            }
        }
        (None, None) => (false, Some(DirDiffState::Error)),
    }
}

fn extract_ts(meta: Option<&std::fs::Metadata>) -> u64 {
    meta.and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Format an epoch-seconds timestamp as a local ISO 8601 date/time.
///
/// Returns an empty string for the "missing metadata" sentinel (`0`) or when
/// the timestamp cannot be represented.
fn format_mtime(secs: u64) -> String {
    if secs == 0 {
        return String::new();
    }
    let Ok(secs) = i64::try_from(secs) else {
        return String::new();
    };
    match glib::DateTime::from_unix_local(secs) {
        Ok(dt) => dt
            .format("%Y-%m-%d %H:%M")
            .map(|s| s.to_string())
            .unwrap_or_default(),
        Err(_) => String::new(),
    }
}

fn repopulate_all(
    tree_views: &Rc<RefCell<Vec<gtk::TreeView>>>,
    entries: &Rc<RefCell<Vec<DirDiffEntry>>>,
    filter: &Rc<RefCell<HashSet<DirDiffState>>>,
    show_identical: &Rc<RefCell<bool>>,
    suppress: &Rc<Cell<bool>>,
    expansion_state: &Rc<RefCell<ExpansionState>>,
) {
    let expansion = expansion_state.borrow().clone();
    for (i, tv) in tree_views.borrow().iter().enumerate() {
        repopulate_tree(
            tv,
            PaneSide::from_index(i),
            &entries.borrow(),
            &filter.borrow(),
            *show_identical.borrow(),
            suppress,
            &expansion,
        );
    }
}

fn repopulate_tree(
    tv: &gtk::TreeView,
    side: PaneSide,
    entries: &[DirDiffEntry],
    filter: &HashSet<DirDiffState>,
    show_identical: bool,
    suppress: &Rc<Cell<bool>>,
    expansion: &ExpansionState,
) {
    let Some(model) = tv.model() else { return };
    let Ok(store) = model.downcast::<gtk::TreeStore>() else {
        return;
    };
    let _guard = SyncSuppressGuard::new(suppress);
    store.clear();
    let visibility = compute_visibility(entries, filter, show_identical);
    populate_level(
        &store,
        None,
        side,
        entries,
        &visibility,
        filter,
        show_identical,
    );
    apply_remembered_expansion(tv, &store, expansion);
}

/// Synchronise the vertical and horizontal scroll adjustments of every pane.
fn connect_scroll_sync(tree_views: &[gtk::TreeView], suppress: Rc<Cell<bool>>) {
    if tree_views.len() < 2 {
        return;
    }

    for horizontal in [false, true] {
        let adjustments: Vec<gtk::Adjustment> = tree_views
            .iter()
            .filter_map(|tv| {
                if horizontal {
                    tv.hadjustment()
                } else {
                    tv.vadjustment()
                }
            })
            .collect();
        if adjustments.len() < 2 {
            continue;
        }

        for (i, master) in adjustments.iter().enumerate() {
            let slaves: Vec<_> = adjustments
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, adj)| adj.downgrade())
                .collect();
            let suppress = Rc::clone(&suppress);
            master.connect_value_changed(move |master_adj| {
                if suppress.get() {
                    return;
                }
                let _guard = SyncSuppressGuard::new(&suppress);
                for slave in &slaves {
                    let Some(slave) = slave.upgrade() else {
                        continue;
                    };
                    let new_value = crate::diff::scroll_map::horizontal_sync_value(
                        master_adj.value(),
                        slave.lower(),
                        slave.upper(),
                        slave.page_size(),
                    );
                    if (slave.value() - new_value).abs() > 0.5 {
                        slave.set_value(new_value);
                    }
                }
            });
        }
    }
}

/// Synchronise row expansion and collapse between panes and remember user
/// choices per relative path.
#[allow(deprecated)]
fn connect_expansion_sync(
    tree_views: &[gtk::TreeView],
    suppress: Rc<Cell<bool>>,
    expansion_state: Rc<RefCell<ExpansionState>>,
) {
    if tree_views.len() < 2 {
        return;
    }

    for (i, tree_view) in tree_views.iter().enumerate() {
        let others: Vec<_> = tree_views
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, tv)| tv.downgrade())
            .collect();

        let suppress_expanded = Rc::clone(&suppress);
        let others_expanded = others.clone();
        let state_expanded = Rc::clone(&expansion_state);
        tree_view.connect_row_expanded(move |tv, iter, path| {
            if suppress_expanded.get() {
                return;
            }
            let rel = tree_view_rel_path(tv, iter);
            let saved = {
                let mut state = state_expanded.borrow_mut();
                if let Some(rel) = &rel {
                    state.set(rel.clone(), true);
                }
                state.clone()
            };
            let _guard = SyncSuppressGuard::new(&suppress_expanded);
            for other in &others_expanded {
                let Some(other) = other.upgrade() else {
                    continue;
                };
                let Some(model) = other.model() else {
                    continue;
                };
                let Ok(store) = model.downcast::<gtk::TreeStore>() else {
                    continue;
                };
                if let Some(other_iter) = store.iter(path) {
                    if other.expand_row(path, false) {
                        if let Some(rel) = &rel {
                            apply_expansion_level(&other, &store, Some(&other_iter), rel, &saved);
                        }
                    }
                }
            }
            if let (Some(rel), Some(model)) = (&rel, tv.model()) {
                if let Ok(store) = model.downcast::<gtk::TreeStore>() {
                    apply_expansion_level(tv, &store, Some(iter), rel, &saved);
                }
            }
        });

        let suppress_collapsed = Rc::clone(&suppress);
        let state_collapsed = Rc::clone(&expansion_state);
        tree_view.connect_row_collapsed(move |tv, iter, path| {
            if suppress_collapsed.get() {
                return;
            }
            if let Some(rel) = tree_view_rel_path(tv, iter) {
                state_collapsed.borrow_mut().set(rel, false);
            }
            let _guard = SyncSuppressGuard::new(&suppress_collapsed);
            for other in &others {
                let Some(other) = other.upgrade() else {
                    continue;
                };
                let Some(model) = other.model() else {
                    continue;
                };
                let Ok(store) = model.downcast::<gtk::TreeStore>() else {
                    continue;
                };
                if store.iter(path).is_some() {
                    other.collapse_row(path);
                }
            }
        });
    }
}

/// Apply remembered/default expansion state for all top-level rows.
#[allow(deprecated)]
fn apply_remembered_expansion(tv: &gtk::TreeView, store: &gtk::TreeStore, state: &ExpansionState) {
    apply_expansion_level(tv, store, None, Path::new(""), state);
}

/// Apply expansion state top-down under `parent`, skipping descendants of
/// collapsed rows so lazy restore only happens once their parent is expanded.
#[allow(deprecated)]
fn apply_expansion_level(
    tv: &gtk::TreeView,
    store: &gtk::TreeStore,
    parent: Option<&gtk::TreeIter>,
    parent_path: &Path,
    state: &ExpansionState,
) {
    let mut index = 0;
    while let Some(child) = store.iter_nth_child(parent, index) {
        let is_dir = store.get_value(&child, 4).get::<bool>().unwrap_or(false);
        if is_dir {
            if let Some(name) = row_display_name(store, &child) {
                let path = parent_path.join(name);
                let default_expand = store.get_value(&child, 7).get::<bool>().unwrap_or(false);
                let tree_path = store.path(&child);
                if state.resolve(&path, default_expand) {
                    if tv.expand_row(&tree_path, false) {
                        apply_expansion_level(tv, store, Some(&child), &path, state);
                    }
                } else if tv.row_expanded(&tree_path) {
                    tv.collapse_row(&tree_path);
                }
            }
        }
        index += 1;
    }
}

/// Record the same state for every directory row currently in the store.
#[allow(deprecated)]
fn record_all_dir_state(store: &gtk::TreeStore, expanded: bool, state: &mut ExpansionState) {
    record_dir_state_level(store, None, Path::new(""), expanded, state);
}

#[allow(deprecated)]
fn record_dir_state_level(
    store: &gtk::TreeStore,
    parent: Option<&gtk::TreeIter>,
    parent_path: &Path,
    expanded: bool,
    state: &mut ExpansionState,
) {
    let mut index = 0;
    while let Some(child) = store.iter_nth_child(parent, index) {
        let is_dir = store.get_value(&child, 4).get::<bool>().unwrap_or(false);
        if is_dir {
            if let Some(name) = row_display_name(store, &child) {
                let path = parent_path.join(name);
                state.set(path.clone(), expanded);
                record_dir_state_level(store, Some(&child), &path, expanded, state);
            }
        }
        index += 1;
    }
}

#[allow(deprecated)]
fn row_display_name(store: &gtk::TreeStore, iter: &gtk::TreeIter) -> Option<String> {
    let value = store.get_value(iter, 0);
    let name = value.get::<String>().ok()?;
    Some(name.strip_suffix('/').unwrap_or(&name).to_string())
}

#[allow(deprecated)]
fn rel_path_from_iter(store: &gtk::TreeStore, iter: &gtk::TreeIter) -> Option<PathBuf> {
    let mut parts: Vec<String> = Vec::new();
    parts.push(row_display_name(store, iter)?);
    let mut current = store.iter_parent(iter);
    while let Some(parent) = current {
        parts.push(row_display_name(store, &parent)?);
        current = store.iter_parent(&parent);
    }
    parts.reverse();

    if parts.is_empty() {
        return None;
    }
    let mut path = PathBuf::new();
    for part in parts {
        path.push(part);
    }
    Some(path)
}

#[allow(deprecated)]
fn tree_view_rel_path(tv: &gtk::TreeView, iter: &gtk::TreeIter) -> Option<PathBuf> {
    let model = tv.model()?;
    let store = model.downcast::<gtk::TreeStore>().ok()?;
    rel_path_from_iter(&store, iter)
}

fn populate_level(
    store: &gtk::TreeStore,
    parent: Option<&gtk::TreeIter>,
    side: PaneSide,
    entries: &[DirDiffEntry],
    visibility: &[EntryVisibility],
    filter: &HashSet<DirDiffState>,
    show_identical: bool,
) {
    for (entry, vis) in entries.iter().zip(visibility.iter()) {
        if entry.is_dir && !vis.has_visible_file && !show_identical {
            continue;
        }
        if !should_show(
            entry.state,
            entry.is_dir,
            !entry.children.is_empty(),
            filter,
            show_identical,
        ) {
            continue;
        }
        let iter = store.append(parent);
        populate_row(store, &iter, entry, side, vis.has_visible_change);
        populate_level(
            store,
            Some(&iter),
            side,
            &entry.children,
            &vis.children,
            filter,
            show_identical,
        );
    }
}

#[allow(deprecated)]
fn populate_row(
    store: &gtk::TreeStore,
    iter: &gtk::TreeIter,
    entry: &DirDiffEntry,
    side: PaneSide,
    expand: bool,
) {
    let (size_str, mod_str) = match side_meta(entry, side) {
        Some((size, mtime)) => (size.to_string(), format_mtime(mtime)),
        None => (String::new(), String::new()),
    };
    let display = if entry.is_dir {
        format!("{}/", entry.name)
    } else {
        entry.name.clone()
    };
    store.set_value(iter, 0, &display.to_value());
    store.set_value(iter, 1, &tr!(entry.state.as_str()).to_value());
    store.set_value(iter, 2, &size_str.to_value());
    store.set_value(iter, 3, &mod_str.to_value());
    store.set_value(iter, 4, &entry.is_dir.to_value());
    let (color, color_set) = match style::dir_state_hex(entry.state) {
        Some(hex) => (hex.to_string(), true),
        None => (String::new(), false),
    };
    store.set_value(iter, 5, &color.to_value());
    store.set_value(iter, 6, &color_set.to_value());
    store.set_value(iter, 7, &expand.to_value());
    store.set_value(iter, 8, &should_strikethrough(entry, side).to_value());
}

/// Reconstruct the relative path of the selected tree row by walking from the
/// selected iter up to the root, joining each level's display name.
#[allow(deprecated)]
fn selected_rel_path(tv: &gtk::TreeView) -> Option<PathBuf> {
    let sel = tv.selection();
    let (model, iter) = sel.selected()?;
    let store = model.downcast::<gtk::TreeStore>().ok()?;
    rel_path_from_iter(&store, &iter)
}

/// Build a narrow overview map for the directory comparison, showing one
/// coloured block per top-level entry and scrolling the left tree view when
/// clicked. Mirrors the overview map of the original Meld's `DirDiff`.
fn build_dir_overview_map(
    entries: &Rc<RefCell<Vec<DirDiffEntry>>>,
    tree_views: &Rc<RefCell<Vec<gtk::TreeView>>>,
) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_width_request(16);
    area.set_vexpand(true);
    area.add_css_class("chunkmap");

    let draw_entries = Rc::clone(entries);
    let scroll_view = tree_views.borrow().first().cloned();
    let draw_scroll_view = scroll_view.clone();

    area.set_draw_func(move |_, cr, width, height| {
        let w = width as f64;
        let h = height as f64;
        if w < 2.0 || h < 2.0 {
            return;
        }
        let entries = draw_entries.borrow();
        let total = entries.len().max(1) as f64;
        let x0 = 2.5;
        let x1 = (w - 2.0 * x0).max(1.0);

        cr.set_line_width(1.0);

        for (i, entry) in entries.iter().enumerate() {
            let color = match entry.state {
                DirDiffState::New => style::fill_color(DiffOp::Insert),
                DirDiffState::Modified => style::fill_color(DiffOp::Replace),
                DirDiffState::Missing | DirDiffState::Error => Some(style::conflict_fill()),
                _ => None,
            };
            let Some(color) = color else {
                continue;
            };

            let y0 = ((i as f64 / total) * h).round() + 0.5;
            let y1 = (((i as f64 + 1.0) / total) * h).round() - 0.5;
            let y1 = y1.max(y0 + 1.0);

            cr.rectangle(x0, y0, x1, y1 - y0);
            cr.set_source_rgb(color.0, color.1, color.2);
            cr.fill().ok();
        }

        if let Some(view) = &draw_scroll_view {
            if let Some(adj) = view.vadjustment() {
                let upper = adj.upper();
                let page = adj.page_size();
                if upper > 0.0 {
                    let hy0 = (adj.value() / upper) * h;
                    let hy1 = ((adj.value() + page) / upper) * h;
                    let hh = (hy1 - hy0).max(1.0);
                    cr.rectangle(x0 - 0.5, hy0 + 0.5, x1 + 1.0, hh - 1.0);
                    cr.set_source_rgba(0.0, 0.0, 0.0, 0.2);
                    cr.fill_preserve().ok();
                    cr.set_source_rgba(0.0, 0.0, 0.0, 0.4);
                    cr.stroke().ok();
                }
            }
        }
    });

    if let Some(view) = &scroll_view {
        if let Some(adj) = view.vadjustment() {
            let da = area.clone();
            adj.connect_value_changed(move |_| da.queue_draw());
            let da = area.clone();
            adj.connect_changed(move |_| da.queue_draw());
        }
    }

    let pressed = Rc::new(RefCell::new(false));

    let scroll_to = {
        let scroll_view = scroll_view.clone();
        move |y: f64, height: f64| {
            if let Some(view) = &scroll_view {
                if let Some(adj) = view.vadjustment() {
                    let upper = adj.upper();
                    let page = adj.page_size();
                    if upper <= 0.0 || height <= 0.0 {
                        return;
                    }
                    let frac = (y / height).clamp(0.0, 1.0);
                    let target = (frac * upper - page / 2.0).clamp(0.0, (upper - page).max(0.0));
                    adj.set_value(target);
                }
            }
        }
    };

    let click = gtk::GestureClick::new();
    {
        let pressed = Rc::clone(&pressed);
        let scroll_to = scroll_to.clone();
        let da = area.clone();
        click.connect_pressed(move |_, _, _, y| {
            *pressed.borrow_mut() = true;
            scroll_to(y, da.height() as f64);
        });
    }
    {
        let pressed = Rc::clone(&pressed);
        click.connect_released(move |_, _, _, _| {
            *pressed.borrow_mut() = false;
        });
    }
    area.add_controller(click);

    let motion = gtk::EventControllerMotion::new();
    {
        let pressed = Rc::clone(&pressed);
        let scroll_to = scroll_to.clone();
        let da = area.clone();
        motion.connect_motion(move |_, _, y| {
            if *pressed.borrow() {
                scroll_to(y, da.height() as f64);
            }
        });
    }
    area.add_controller(motion);

    area
}

#[cfg(test)]
mod time_tests {
    use super::format_mtime;

    #[test]
    fn zero_timestamp_is_blank() {
        assert_eq!(format_mtime(0), "");
    }

    #[test]
    fn known_timestamp_is_non_empty() {
        assert!(!format_mtime(1_700_000_000).is_empty());
    }
}

#[cfg(test)]
mod scan_tests {
    use super::*;
    use crate::config::settings::FilterEntry;
    use crate::diff::file_compare::{DirDiffCache, FileCompareOptions};
    use std::fs;
    use std::path::PathBuf;

    fn temp_tree(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("meld_rs_dirdiff_scan_{test}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join(".git").join("config"), b"x").unwrap();
        fs::write(dir.join("normal.txt"), b"hello").unwrap();
        dir
    }

    fn filters_hiding_git() -> FilenameFilters {
        FilenameFilters::from_entries(&[FilterEntry {
            name: "vcs".to_string(),
            enabled: true,
            pattern: ".git".to_string(),
            is_shell: true,
        }])
    }

    fn names(entries: &[DirDiffEntry]) -> Vec<String> {
        entries.iter().map(|entry| entry.name.clone()).collect()
    }

    #[test]
    fn scan_skips_filtered_entries() {
        let root = temp_tree("filtered");
        let cache = DirDiffCache::new();
        let opts = FileCompareOptions::default();
        let filters = filters_hiding_git();

        let entries = scan_recursive(&root, &root, &cache, &opts, &filters);
        let names = names(&entries);
        assert!(names.iter().any(|name| name == "normal.txt"));
        assert!(
            !names.iter().any(|name| name == ".git"),
            "filtered dir leaked: {names:?}"
        );
    }

    #[test]
    fn scan_without_filters_includes_git() {
        let root = temp_tree("unfiltered");
        let cache = DirDiffCache::new();
        let opts = FileCompareOptions::default();
        let filters = FilenameFilters::default();

        let entries = scan_recursive(&root, &root, &cache, &opts, &filters);
        assert!(names(&entries).iter().any(|name| name == ".git"));
    }

    #[test]
    fn scan_hides_one_sided_filtered_dir() {
        let left = temp_tree("one_sided");
        let right = std::env::temp_dir().join("meld_rs_dirdiff_scan_one_sided_right");
        let _ = fs::remove_dir_all(&right);
        fs::create_dir_all(&right).unwrap();
        fs::write(right.join("normal.txt"), b"hello").unwrap();

        let cache = DirDiffCache::new();
        let opts = FileCompareOptions::default();
        let filters = filters_hiding_git();

        let entries = scan_recursive(&left, &right, &cache, &opts, &filters);
        let names = names(&entries);
        assert!(names.iter().any(|name| name == "normal.txt"));
        assert!(
            !names.iter().any(|name| name == ".git"),
            "one-sided .git leaked: {names:?}"
        );
    }
}
