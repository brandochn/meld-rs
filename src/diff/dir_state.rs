//! Pure directory-comparison data model and predicates.
//!
//! This module is intentionally free of GTK so the logic can be unit-tested by
//! `cargo test --no-default-features` in CI. The GTK widget lives in
//! [`crate::diff::dirdiff`] (behind the `gui` feature).

use std::cell::RefCell;
use std::collections::HashSet;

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
}
