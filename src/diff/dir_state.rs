//! Pure directory-comparison data model and predicates.
//!
//! This module is intentionally free of GTK so the logic can be unit-tested by
//! `cargo test --no-default-features` in CI. The GTK widget lives in
//! [`crate::diff::dirdiff`] (behind the `gui` feature).

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;

use crate::diff::file_compare::{DirDiffCache, FileCompareOptions, FileCompareResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DirDiffState {
    Same,
    New,
    Modified,
    Missing,
    Error,
    Filtered,
}

impl DirDiffState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Same => "Same",
            Self::New => "New",
            Self::Modified => "Modified",
            Self::Missing => "Missing",
            Self::Error => "Error",
            Self::Filtered => "Filtered",
        }
    }

    /// Map a [`FileCompareResult`] to a directory-comparison state.
    ///
    /// `DodgySame`/`DodgyDifferent` come from shallow comparison and are
    /// displayed as `Same`/`Modified`, matching Meld's `_update_item_state`.
    pub fn from_compare_result(result: FileCompareResult) -> Self {
        match result {
            FileCompareResult::Same | FileCompareResult::DodgySame => Self::Same,
            FileCompareResult::SameFiltered => Self::Filtered,
            FileCompareResult::FileError => Self::Error,
            FileCompareResult::Different | FileCompareResult::DodgyDifferent => Self::Modified,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DirDiffEntry {
    pub name: String,
    pub state: DirDiffState,
    pub size_a: u64,
    pub size_b: u64,
    pub modified_a: u64,
    pub modified_b: u64,
    pub is_dir: bool,
    pub children: Vec<DirDiffEntry>,
}

/// Which side of the comparison a tree pane represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneSide {
    Left,
    Right,
}

impl PaneSide {
    /// Index of this side in the `tree_views`/`folders` vectors.
    pub fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Right => 1,
        }
    }

    /// Map a pane index to its side (index 0 is the left pane).
    pub fn from_index(index: usize) -> Self {
        if index == 0 {
            Self::Left
        } else {
            Self::Right
        }
    }
}

/// Size and modification time (seconds since the Unix epoch) for one side of a
/// file entry.
///
/// Returns `None` for directories and for the side where the entry is absent
/// (`New` exists only on the left; `Missing` only on the right).
pub fn side_meta(entry: &DirDiffEntry, side: PaneSide) -> Option<(u64, u64)> {
    if entry.is_dir {
        return None;
    }
    match side {
        PaneSide::Left => match entry.state {
            DirDiffState::Missing => None,
            _ => Some((entry.size_a, entry.modified_a)),
        },
        PaneSide::Right => match entry.state {
            DirDiffState::New => None,
            _ => Some((entry.size_b, entry.modified_b)),
        },
    }
}

/// Whether a file row should be struck through on `side` because the file does
/// not exist there. Directories are never struck.
pub fn should_strikethrough(entry: &DirDiffEntry, side: PaneSide) -> bool {
    !entry.is_dir && side_meta(entry, side).is_none()
}

/// Whether a row should be visible under the current filters.
///
/// Identical entries are controlled exclusively by `show_identical`: when it is
/// off they are hidden except for directories with children (so differing
/// descendants remain reachable); when it is on they are always shown,
/// regardless of the state filter. Non-identical file rows require their state
/// to be present in `filter`; directories are always kept.
pub fn should_show(
    state: DirDiffState,
    is_dir: bool,
    has_children: bool,
    filter: &HashSet<DirDiffState>,
    show_identical: bool,
) -> bool {
    if matches!(state, DirDiffState::Same | DirDiffState::Filtered) {
        if show_identical {
            return true;
        }
        return is_dir && has_children;
    }
    if state == DirDiffState::Error {
        // Upstream treats FileError as Modified for filtering purposes.
        return is_dir
            || filter.contains(&DirDiffState::Error)
            || filter.contains(&DirDiffState::Modified);
    }
    if !filter.contains(&state) && !is_dir {
        return false;
    }
    true
}

/// Whether an entry's subtree contains any changed entry.
///
/// Leaf entries count as changed when their state is neither `Same` nor
/// `Filtered`; directories are changed when any descendant is changed.
pub fn has_changes(entry: &DirDiffEntry) -> bool {
    if entry.children.is_empty() {
        !matches!(entry.state, DirDiffState::Same | DirDiffState::Filtered)
    } else {
        entry.children.iter().any(has_changes)
    }
}

/// Visibility flags for one directory entry and its descendants.
///
/// Computed in a single post-order pass so populating a tree stays linear.
#[derive(Debug, Clone)]
pub struct EntryVisibility {
    /// At least one descendant file row passes `should_show`.
    pub has_visible_file: bool,
    /// At least one visible descendant file row is a change (not Same/Filtered).
    pub has_visible_change: bool,
    /// Visibility flags for `DirDiffEntry::children`, in the same order.
    pub children: Vec<EntryVisibility>,
}

/// Compute [`EntryVisibility`] for a slice of entries.
pub fn compute_visibility(
    entries: &[DirDiffEntry],
    filter: &HashSet<DirDiffState>,
    show_identical: bool,
) -> Vec<EntryVisibility> {
    entries
        .iter()
        .map(|entry| compute_entry_visibility(entry, filter, show_identical))
        .collect()
}

fn compute_entry_visibility(
    entry: &DirDiffEntry,
    filter: &HashSet<DirDiffState>,
    show_identical: bool,
) -> EntryVisibility {
    if entry.is_dir {
        let children: Vec<EntryVisibility> = entry
            .children
            .iter()
            .map(|child| compute_entry_visibility(child, filter, show_identical))
            .collect();
        let has_visible_file = children.iter().any(|child| child.has_visible_file);
        let has_visible_change = children.iter().any(|child| child.has_visible_change);
        EntryVisibility {
            has_visible_file,
            has_visible_change,
            children,
        }
    } else {
        let visible = should_show(entry.state, false, false, filter, show_identical);
        EntryVisibility {
            has_visible_file: visible,
            has_visible_change: visible
                && !matches!(entry.state, DirDiffState::Same | DirDiffState::Filtered),
            children: Vec::new(),
        }
    }
}

/// Whether `entry` has at least one descendant file row visible under the
/// current filters. Directories do not count as visible leaves.
pub fn has_visible_file(
    entry: &DirDiffEntry,
    filter: &HashSet<DirDiffState>,
    show_identical: bool,
) -> bool {
    compute_entry_visibility(entry, filter, show_identical).has_visible_file
}

/// Whether `entry` has at least one visible descendant file row that is a
/// change (not Same/Filtered).
pub fn has_visible_change(
    entry: &DirDiffEntry,
    filter: &HashSet<DirDiffState>,
    show_identical: bool,
) -> bool {
    compute_entry_visibility(entry, filter, show_identical).has_visible_change
}

/// Classify a pair of existing regular files.
///
/// Different sizes are only content-compared when text filters are active; this
/// preserves the previous folder-comparison behaviour and avoids reading large
/// files unnecessarily.
pub fn classify_file_pair(
    path_a: &Path,
    path_b: &Path,
    size_a: u64,
    size_b: u64,
    cache: &DirDiffCache,
    options: &FileCompareOptions,
) -> DirDiffState {
    let text_filters_active =
        options.apply_text_filters && !options.text_filter_patterns.is_empty();
    if size_a != size_b && !text_filters_active {
        return DirDiffState::Modified;
    }
    DirDiffState::from_compare_result(cache.files_same(path_a, path_b, options))
}

/// Add or remove a state from the filter set.
pub fn toggle_filter_state(
    filter: &RefCell<HashSet<DirDiffState>>,
    state: DirDiffState,
    active: bool,
) {
    let mut f = filter.borrow_mut();
    if active {
        f.insert(state);
    } else {
        f.remove(&state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    fn file(name: &str, state: DirDiffState) -> DirDiffEntry {
        DirDiffEntry {
            name: name.to_string(),
            state,
            size_a: 11,
            size_b: 22,
            modified_a: 111,
            modified_b: 222,
            is_dir: false,
            children: Vec::new(),
        }
    }

    fn dir(name: &str, children: Vec<DirDiffEntry>) -> DirDiffEntry {
        DirDiffEntry {
            name: name.to_string(),
            state: DirDiffState::Same,
            size_a: 0,
            size_b: 0,
            modified_a: 0,
            modified_b: 0,
            is_dir: true,
            children,
        }
    }

    fn filter(states: &[DirDiffState]) -> HashSet<DirDiffState> {
        states.iter().copied().collect()
    }

    fn temp_file(test: &str, name: &str, content: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("meld_rs_dir_state_{test}"));
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    fn set_mtime(path: &Path, secs: u64) {
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(time).unwrap();
    }

    #[test]
    fn side_meta_skips_directories() {
        assert_eq!(side_meta(&dir("sub", vec![]), PaneSide::Left), None);
        assert_eq!(side_meta(&dir("sub", vec![]), PaneSide::Right), None);
    }

    #[test]
    fn side_meta_reports_the_existing_side_only() {
        let left_only = file("a", DirDiffState::New);
        assert_eq!(side_meta(&left_only, PaneSide::Left), Some((11, 111)));
        assert_eq!(side_meta(&left_only, PaneSide::Right), None);

        let right_only = file("b", DirDiffState::Missing);
        assert_eq!(side_meta(&right_only, PaneSide::Left), None);
        assert_eq!(side_meta(&right_only, PaneSide::Right), Some((22, 222)));
    }

    #[test]
    fn side_meta_reports_both_sides_when_present() {
        let changed = file("c", DirDiffState::Modified);
        assert_eq!(side_meta(&changed, PaneSide::Left), Some((11, 111)));
        assert_eq!(side_meta(&changed, PaneSide::Right), Some((22, 222)));
    }

    #[test]
    fn identical_leaves_are_hidden_unless_requested() {
        let f = filter(&[]);
        assert!(!should_show(DirDiffState::Same, false, false, &f, false));
        assert!(should_show(DirDiffState::Same, false, false, &f, true));
        assert!(!should_show(
            DirDiffState::Filtered,
            false,
            false,
            &f,
            false
        ));
    }

    #[test]
    fn non_directory_rows_obey_the_state_filter() {
        let shown = filter(&[DirDiffState::Modified]);
        assert!(should_show(
            DirDiffState::Modified,
            false,
            false,
            &shown,
            false
        ));
        assert!(!should_show(DirDiffState::New, false, false, &shown, false));
    }

    #[test]
    fn directories_are_always_shown() {
        let empty = filter(&[]);
        assert!(should_show(DirDiffState::Same, true, true, &empty, false));
    }

    #[test]
    fn has_changes_detects_changed_leaves_and_descendants() {
        assert!(!has_changes(&file("same", DirDiffState::Same)));
        assert!(!has_changes(&file("filtered", DirDiffState::Filtered)));
        assert!(has_changes(&file("new", DirDiffState::New)));
        assert!(has_changes(&dir(
            "sub",
            vec![file("changed", DirDiffState::Modified)]
        )));
        assert!(!has_changes(&dir(
            "sub",
            vec![file("same", DirDiffState::Same)]
        )));
    }

    #[test]
    fn pane_side_index_round_trips() {
        assert_eq!(PaneSide::from_index(0), PaneSide::Left);
        assert_eq!(PaneSide::from_index(1), PaneSide::Right);
        assert_eq!(PaneSide::Left.index(), 0);
        assert_eq!(PaneSide::Right.index(), 1);
    }

    #[test]
    fn toggle_filter_state_inserts_and_removes() {
        let cell = RefCell::new(HashSet::new());
        toggle_filter_state(&cell, DirDiffState::Modified, true);
        assert!(cell.borrow().contains(&DirDiffState::Modified));
        toggle_filter_state(&cell, DirDiffState::Modified, false);
        assert!(!cell.borrow().contains(&DirDiffState::Modified));
    }

    #[test]
    fn compare_results_map_to_states() {
        assert_eq!(
            DirDiffState::from_compare_result(FileCompareResult::Same),
            DirDiffState::Same
        );
        assert_eq!(
            DirDiffState::from_compare_result(FileCompareResult::SameFiltered),
            DirDiffState::Filtered
        );
        assert_eq!(
            DirDiffState::from_compare_result(FileCompareResult::DodgySame),
            DirDiffState::Same
        );
        assert_eq!(
            DirDiffState::from_compare_result(FileCompareResult::DodgyDifferent),
            DirDiffState::Modified
        );
        assert_eq!(
            DirDiffState::from_compare_result(FileCompareResult::Different),
            DirDiffState::Modified
        );
        assert_eq!(
            DirDiffState::from_compare_result(FileCompareResult::FileError),
            DirDiffState::Error
        );
    }

    #[test]
    fn error_rows_follow_modified_filter() {
        let modified_only = filter(&[DirDiffState::Modified]);
        assert!(should_show(
            DirDiffState::Error,
            false,
            false,
            &modified_only,
            false
        ));
        let empty = filter(&[]);
        assert!(!should_show(
            DirDiffState::Error,
            false,
            false,
            &empty,
            false
        ));
        assert!(should_show(DirDiffState::Error, true, false, &empty, false));
    }

    #[test]
    fn visible_file_predicate_ignores_directories() {
        let nested = dir("a", vec![dir("b", vec![file("same", DirDiffState::Same)])]);
        let empty = filter(&[]);
        assert!(!has_visible_file(&nested, &empty, false));
        assert!(has_visible_file(&nested, &empty, true));
    }

    #[test]
    fn visible_change_predicate_respects_filters() {
        let changed = dir("a", vec![dir("b", vec![file("new", DirDiffState::New)])]);
        let new_only = filter(&[DirDiffState::New]);
        assert!(has_visible_file(&changed, &new_only, false));
        assert!(has_visible_change(&changed, &new_only, false));

        let empty = filter(&[]);
        assert!(!has_visible_file(&changed, &empty, false));
        assert!(!has_visible_change(&changed, &empty, false));
    }

    #[test]
    fn identical_visible_files_do_not_trigger_expansion() {
        let same_only = dir("a", vec![file("same", DirDiffState::Same)]);
        let empty = filter(&[]);
        assert!(has_visible_file(&same_only, &empty, true));
        assert!(!has_visible_change(&same_only, &empty, true));
    }

    #[test]
    fn strikethrough_only_on_absent_side() {
        let left_only = file("a", DirDiffState::New);
        assert!(!should_strikethrough(&left_only, PaneSide::Left));
        assert!(should_strikethrough(&left_only, PaneSide::Right));

        let right_only = file("b", DirDiffState::Missing);
        assert!(should_strikethrough(&right_only, PaneSide::Left));
        assert!(!should_strikethrough(&right_only, PaneSide::Right));

        let modified = file("c", DirDiffState::Modified);
        assert!(!should_strikethrough(&modified, PaneSide::Left));
        assert!(!should_strikethrough(&modified, PaneSide::Right));

        let directory = dir("sub", Vec::new());
        assert!(!should_strikethrough(&directory, PaneSide::Left));
    }

    #[test]
    fn classify_identical_content_with_different_mtimes() {
        let a = temp_file("classify_mtime", "a.txt", b"hello");
        let b = temp_file("classify_mtime", "b.txt", b"hello");
        set_mtime(&a, 1_700_000_000);
        set_mtime(&b, 1_700_000_010);

        let cache = DirDiffCache::new();
        let opts = FileCompareOptions::default();

        assert_eq!(
            classify_file_pair(&a, &b, 5, 5, &cache, &opts),
            DirDiffState::Same
        );
    }

    #[test]
    fn classify_shallow_ignore_timestamp() {
        let a = temp_file("classify_shallow", "a.txt", b"hello");
        let b = temp_file("classify_shallow", "b.txt", b"hello");
        set_mtime(&a, 1_700_000_000);
        set_mtime(&b, 1_700_000_010);

        let cache = DirDiffCache::new();
        let opts = FileCompareOptions {
            shallow_comparison: true,
            time_resolution_ns: -1,
            ..Default::default()
        };

        assert_eq!(
            classify_file_pair(&a, &b, 5, 5, &cache, &opts),
            DirDiffState::Same
        );
    }

    #[test]
    fn classify_different_content_same_size() {
        let a = temp_file("classify_diff", "a.txt", b"AAAA");
        let b = temp_file("classify_diff", "b.txt", b"BBBB");

        let cache = DirDiffCache::new();
        let opts = FileCompareOptions::default();

        assert_eq!(
            classify_file_pair(&a, &b, 4, 4, &cache, &opts),
            DirDiffState::Modified
        );
    }

    #[test]
    fn classify_different_size_without_filters() {
        let a = temp_file("classify_size", "a.txt", b"AAAA");
        let b = temp_file("classify_size", "b.txt", b"BBBBBB");

        let cache = DirDiffCache::new();
        let opts = FileCompareOptions {
            apply_text_filters: false,
            ..Default::default()
        };

        assert_eq!(
            classify_file_pair(&a, &b, 4, 6, &cache, &opts),
            DirDiffState::Modified
        );
    }
}
