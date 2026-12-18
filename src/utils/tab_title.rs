//! Pure formatting helpers for comparison tab titles and tooltips.
//!
//! Titles keep the first compared path intact and replace the maximal common
//! leading path components of subsequent paths with `⋯`. Tooltips always
//! contain every full path, one per line. No filesystem access or path
//! canonicalisation is performed.

use std::path::{Component, PathBuf};

/// The kind of comparison a tab represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparisonKind {
    File,
    Directory,
    Merge,
}

/// Generated title and tooltip for a comparison tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparisonTitle {
    pub title: String,
    pub tooltip: String,
    pub kind: ComparisonKind,
}

/// Build a comparison tab title and tooltip from the compared paths.
///
/// Returns `None` when fewer than two usable paths are supplied, when the
/// paths share no leading components, or when eliding would leave one of the
/// elided sides empty. Callers then keep their existing static tab label.
pub fn format_comparison_title(paths: &[PathBuf], kind: ComparisonKind) -> Option<ComparisonTitle> {
    if paths.len() < 2 || paths.iter().any(|path| path.components().next().is_none()) {
        return None;
    }

    let components: Vec<Vec<Component<'_>>> = paths
        .iter()
        .map(|path| path.components().collect())
        .collect();
    let common = common_prefix_len(&components);
    let root_components = components[0]
        .iter()
        .take_while(|component| matches!(component, Component::Prefix(_) | Component::RootDir))
        .count();

    // Require a meaningful shared prefix beyond the filesystem root, and
    // ensure every path retains at least one component after elision.
    if common <= root_components || components.iter().any(|path| common >= path.len()) {
        return None;
    }

    let mut rendered = Vec::with_capacity(paths.len());
    rendered.push(paths[0].to_string_lossy().into_owned());

    for path_components in components.iter().skip(1) {
        let mut display = PathBuf::from("⋯");
        for component in &path_components[common..] {
            display.push(component.as_os_str());
        }
        let suffix = display.to_string_lossy();
        if suffix.is_empty() {
            return None;
        }
        rendered.push(suffix.into_owned());
    }

    let tooltip = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("\n");

    Some(ComparisonTitle {
        title: rendered.join(" vs. "),
        tooltip,
        kind,
    })
}

fn common_prefix_len(components: &[Vec<Component<'_>>]) -> usize {
    let Some(first) = components.first() else {
        return 0;
    };
    let mut common = 0;
    for (index, candidate) in first.iter().enumerate() {
        if components
            .iter()
            .skip(1)
            .all(|path| path.get(index) == Some(candidate))
        {
            common += 1;
        } else {
            break;
        }
    }
    common
}

#[cfg(test)]
mod tests {
    use super::*;

    fn native(value: &str) -> String {
        value.replace('/', std::path::MAIN_SEPARATOR_STR)
    }

    fn paths(items: &[&str]) -> Vec<PathBuf> {
        items
            .iter()
            .map(|item| PathBuf::from(native(item)))
            .collect()
    }

    #[test]
    fn issue_example_keeps_first_path_and_elides_second() {
        let paths = paths(&[
            "/home/harald/Pictures/attachments/meld-rs/test-dir1",
            "/home/harald/Pictures/attachments/meld-rs/test-dir2",
        ]);
        let result = format_comparison_title(&paths, ComparisonKind::Directory).unwrap();
        assert_eq!(
            result.title,
            native("/home/harald/Pictures/attachments/meld-rs/test-dir1 vs. ⋯/test-dir2")
        );
        assert_eq!(
            result.tooltip,
            native(
                "/home/harald/Pictures/attachments/meld-rs/test-dir1\n\
                 /home/harald/Pictures/attachments/meld-rs/test-dir2"
            )
        );
        assert_eq!(result.kind, ComparisonKind::Directory);
    }

    #[test]
    fn identical_basenames_in_different_folders_are_distinguishable() {
        let paths = paths(&["/tmp/dir_a/file_x", "/tmp/dir_b/file_x"]);
        let result = format_comparison_title(&paths, ComparisonKind::File).unwrap();
        assert_eq!(result.title, native("/tmp/dir_a/file_x vs. ⋯/dir_b/file_x"));
    }

    #[test]
    fn no_common_prefix_returns_none() {
        let paths = paths(&["/tmp/a/file.txt", "/var/b/file.txt"]);
        assert!(format_comparison_title(&paths, ComparisonKind::File).is_none());
    }

    #[test]
    fn parent_child_and_identical_paths_return_none() {
        let parent_child = paths(&["/tmp/dir", "/tmp/dir/file.txt"]);
        assert!(format_comparison_title(&parent_child, ComparisonKind::File).is_none());

        let identical = paths(&["/tmp/same.txt", "/tmp/same.txt"]);
        assert!(format_comparison_title(&identical, ComparisonKind::File).is_none());
    }

    #[test]
    fn fewer_than_two_paths_returns_none() {
        assert!(format_comparison_title(&[], ComparisonKind::File).is_none());
        assert!(
            format_comparison_title(&paths(&["/tmp/only.txt"]), ComparisonKind::File).is_none()
        );
        assert!(
            format_comparison_title(&paths(&["/tmp/a.txt", ""]), ComparisonKind::File).is_none()
        );
    }

    #[test]
    fn relative_short_and_root_paths() {
        let relative = paths(&["a/dir1/x.txt", "a/dir2/x.txt"]);
        let result = format_comparison_title(&relative, ComparisonKind::File).unwrap();
        assert_eq!(result.title, native("a/dir1/x.txt vs. ⋯/dir2/x.txt"));

        let roots = paths(&["/", "/tmp"]);
        assert!(format_comparison_title(&roots, ComparisonKind::Directory).is_none());

        let short = paths(&["/a", "/b"]);
        assert!(format_comparison_title(&short, ComparisonKind::Directory).is_none());
    }

    #[test]
    fn three_way_paths_elide_each_side() {
        let paths = paths(&["/tmp/work/a.txt", "/tmp/base/a.txt", "/tmp/remote/a.txt"]);
        let result = format_comparison_title(&paths, ComparisonKind::Merge).unwrap();
        assert_eq!(
            result.title,
            native("/tmp/work/a.txt vs. ⋯/base/a.txt vs. ⋯/remote/a.txt")
        );
        assert_eq!(
            result.tooltip,
            native("/tmp/work/a.txt\n/tmp/base/a.txt\n/tmp/remote/a.txt")
        );
    }

    #[test]
    fn unicode_and_markup_characters_are_preserved_as_plain_text() {
        let paths = paths(&["/tmp/üñî/dir & <x>", "/tmp/üñî/dir & <y>"]);
        let result = format_comparison_title(&paths, ComparisonKind::Directory).unwrap();
        assert_eq!(result.title, native("/tmp/üñî/dir & <x> vs. ⋯/dir & <y>"));
        assert_eq!(
            result.tooltip,
            native("/tmp/üñî/dir & <x>\n/tmp/üñî/dir & <y>")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_drive_and_backslash_paths() {
        let paths = paths(&["C:\\work\\dir_a\\file.txt", "C:\\work\\dir_b\\file.txt"]);
        let result = format_comparison_title(&paths, ComparisonKind::File).unwrap();
        assert_eq!(
            result.title,
            "C:\\work\\dir_a\\file.txt vs. ⋯\\dir_b\\file.txt"
        );
        assert_eq!(
            result.tooltip,
            "C:\\work\\dir_a\\file.txt\nC:\\work\\dir_b\\file.txt"
        );
    }
}
