#![cfg(feature = "gui")]
//! Main application window with complete header bar, notebook with close-button tabs,
//! view toolbar, filter buttons, and spinner.
//!
//! Matches the exact layout of `appwindow.ui` (284 lines) and dispatches
//! `DiffRequest`s from the NewDiffTab into the appropriate comparison type.

use gio::prelude::*;
use gtk4 as gtk;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use crate::config::recent::RecentType;
use crate::config::settings::{MeldSettings, PaneOrder};
use crate::diff::dirdiff::DirDiff;
use crate::diff::drop_rules::FileDropArea;
use crate::diff::filediff::FileDiff;
use crate::tr;
use crate::ui::dnd::{files_from_drop_value, FileDropFallback};
use crate::ui::new_diff_tab::DiffType;
use crate::ui::tab_manager::TabLabel;
use crate::ui::vc_view::VcView;
use crate::utils::tab_title::{format_comparison_title, ComparisonKind};
use crate::vc::{ConflictKind, Vc, VcFileStatus};

/// The main application window.
pub struct MeldWindow {
    window: gtk::ApplicationWindow,
    notebook: gtk::Notebook,
    pages: Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
    /// Action group behind the gear menu's `view.*` entries.
    view_group: gio::SimpleActionGroup,
    view_toolbar: gtk::Box,
    spinner: gtk::Spinner,
    prev_change_btn: gtk::Button,
    next_change_btn: gtk::Button,
    vc_filter_btn: gtk::MenuButton,
    folder_filter_btn: gtk::MenuButton,
    text_filter_btn: gtk::MenuButton,
    prev_conflict_btn: gtk::Button,
    next_conflict_btn: gtk::Button,
    /// Persisted user settings (includes vc_left_is_local, vc_merge_file_order).
    ///
    /// Shared and reloadable so that changes made from the text-filter
    /// popover or preferences apply to comparisons opened afterwards.
    settings: Rc<RefCell<MeldSettings>>,
}

/// Sensitivity state for the header-bar change actions, mirroring Meld's
/// `on_current_diff_changed`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChangeActionSensitivity {
    pub push_left: bool,
    pub push_right: bool,
    pub delete: bool,
    pub copy_left_up: bool,
    pub copy_left_down: bool,
    pub copy_right_up: bool,
    pub copy_right_down: bool,
}

/// Common interface for all tab content types.
pub trait MeldPage {
    fn widget(&self) -> &gtk::Widget;
    fn close(&self) -> gtk::ResponseType;
    fn on_container_switch_in(&self) {}
    fn on_container_switch_out(&self) {}

    /// True for the "New comparison" placeholder tab, which the window removes
    /// once a real comparison has been created.
    ///
    /// This is the page-identity hook. It must not be derived from display text:
    /// those are localized, so comparing them against an English literal silently
    /// stops matching in every non-English locale (which is how the placeholder
    /// tab used to be leaked).
    fn is_new_comparison_placeholder(&self) -> bool {
        false
    }
    fn show_filters(&self) -> (bool, bool, bool) {
        (false, false, false)
    }
    fn show_conflict_nav(&self) -> bool {
        false
    }
    /// Navigate to the next diff chunk.
    fn go_next_diff(&self) {}
    /// Navigate to the previous diff chunk.
    fn go_prev_diff(&self) {}
    /// Navigate to the next merge conflict.
    fn go_next_conflict(&self) {}
    /// Navigate to the previous merge conflict.
    fn go_prev_conflict(&self) {}
    /// Called by the window to inject a callback for creating diffs.
    fn set_diff_created_callback(&self, _cb: DiffCreatedCallback) {}
    /// Re-apply settings after preferences dialog is closed.
    fn apply_settings(&self, _settings: &MeldSettings) {}

    // ── Gear-menu action handlers ──────────────────────────────────

    /// Save the currently focused pane to disk.
    fn action_save(&self) {}
    /// Save the focused pane with a new filename ("Save As…").
    fn action_save_as(&self) {}
    /// Save every modified pane.
    fn action_save_all(&self) {}
    /// Revert all panes to the last saved (or original) state.
    fn action_revert(&self) {}
    /// Open the focused file in the system's external editor.
    fn action_open_external(&self) {}
    /// Refresh / recompute the comparison from scratch.
    fn action_refresh(&self) {}
    /// Which `view.*` gear-menu actions this page actually handles.
    ///
    /// Actions not listed here are disabled while the page is active,
    /// mirroring the original Meld's per-document action registration.
    fn supported_view_actions(&self) -> &'static [&'static str] {
        &[]
    }
    /// Open the find bar.
    fn action_find(&self) {}
    /// Open the find-and-replace bar.
    fn action_find_replace(&self) {}
    /// Jump to the next search match.
    fn action_find_next(&self) {}
    /// Jump to the previous search match.
    fn action_find_previous(&self) {}
    /// Cancel the currently-running background task (diff, scan, etc.).
    fn action_stop(&self) {}
    /// Undo the most recent edit in the focused pane.
    fn action_undo(&self) {}
    /// Redo the most recently undone edit in the focused pane.
    fn action_redo(&self) {}
    /// Merge all non-conflicting changes from the right pane into the left.
    fn action_merge_all_left(&self) {}
    /// Merge all non-conflicting changes from the left pane into the right.
    fn action_merge_all_right(&self) {}
    /// Auto-merge all non-conflicting changes (3-way merge).
    fn action_merge_all(&self) {}
    /// Open the "Format as Patch" dialog.
    fn action_format_as_patch(&self) {}
    /// Swap the left and right panes.
    fn action_swap_panes(&self) {}
    /// Toggle the overview (chunk) map visibility.
    fn toggle_overview_map(&self) {}
    /// Toggle synchronized scrolling lock.
    fn toggle_lock_scrolling(&self) {}
    /// Toggle the version control console visibility.
    fn toggle_vc_console(&self) {}

    // ── Header-bar change actions ──────────────────────────────────

    /// Whether this page contributes the per-change toolbar buttons
    /// (push left/right, copy chunks, delete).
    fn supports_change_toolbar(&self) -> bool {
        false
    }
    /// Push the current change from the focused pane into the left pane.
    fn push_current_change_left(&self) {}
    /// Push the current change from the focused pane into the right pane.
    fn push_current_change_right(&self) {}
    /// Delete the current change from the focused pane.
    fn delete_current_change(&self) {}
    /// Copy the current change above the left destination chunk.
    fn copy_current_change_left_up(&self) {}
    /// Copy the current change below the left destination chunk.
    fn copy_current_change_left_down(&self) {}
    /// Copy the current change above the right destination chunk.
    fn copy_current_change_right_up(&self) {}
    /// Copy the current change below the right destination chunk.
    fn copy_current_change_right_down(&self) {}
    /// Report which change actions are currently available for the focused
    /// pane and chunk.
    fn change_action_sensitivity(&self) -> ChangeActionSensitivity {
        ChangeActionSensitivity::default()
    }
    /// Install a callback invoked whenever change-action sensitivity may have
    /// changed (cursor/focus movement, chunk edits).
    fn set_change_action_watch(&self, _cb: Box<dyn Fn() + 'static>) {}

    /// Whether this page has background work (diff, inline tagging) pending.
    fn is_busy(&self) -> bool {
        false
    }

    /// Install a callback invoked whenever the page's busy state changes.
    fn set_busy_watch(&self, _cb: Box<dyn Fn() + 'static>) {}

    /// Whether this page accepts in-page file drops.
    fn accepts_file_drops(&self) -> bool {
        false
    }

    /// Handle files dropped on this page.
    ///
    /// Returns `true` when the drop was handled; `false` lets the caller use
    /// the application-level drop behavior.
    fn drop_files(&self, _files: &[gio::File], _area: FileDropArea) -> bool {
        false
    }
}

/// Payload sent from `NewDiffTab` when the user requests a comparison.
pub struct DiffRequest {
    pub diff_type: DiffType,
    pub paths: Vec<Option<PathBuf>>,
}

/// Callback invoked when the user clicks Compare or Blank in the NewDiffTab.
pub type DiffCreatedCallback = Box<dyn Fn(DiffRequest)>;

/// Keyboard accelerators, mirroring `meld/meld/accelerators.py`.
///
/// Only actions that meld-rs actually registers are listed here. Accelerator
/// strings use `<Primary>` (Cmd on macOS, Ctrl elsewhere) and `<Control>`
/// exactly as the original Meld does.
const ACCELERATORS: &[(&str, &[&str])] = &[
    // Application actions
    ("app.quit", &["<Primary>Q"]),
    ("app.help", &["F1"]),
    ("app.preferences", &["<Primary>comma"]),
    // Window actions
    ("win.new-tab", &["<Primary>N"]),
    ("win.close", &["<Primary>W"]),
    ("win.fullscreen", &["F11"]),
    ("win.stop", &["Escape"]),
    // View actions
    ("view.save-as", &["<Primary><Shift>S"]),
    ("view.save-all", &["<Primary><Shift>L"]),
    ("view.open-external", &["<Primary><Shift>O"]),
    ("view.refresh", &["<Control>R", "F5"]),
    ("view.find", &["<Primary>F"]),
    ("view.find-replace", &["<Primary>H"]),
    ("view.undo", &["<Primary>Z"]),
    ("view.redo", &["<Primary><Shift>Z"]),
    ("view.show-overview-map", &["F9"]),
    ("view.swap-2-panes", &["<Alt>backslash"]),
    // Change navigation shortcuts (bound to the -shortcut actions so they stay
    // active even when the toolbar buttons are insensitive).
    (
        "view.previous-change-shortcut",
        &["<Alt>Up", "<Alt>KP_Up", "<Primary>E"],
    ),
    (
        "view.next-change-shortcut",
        &["<Alt>Down", "<Alt>KP_Down", "<Primary>D"],
    ),
    // File comparison change actions
    ("view.file-push-left", &["<Alt>Left"]),
    ("view.file-push-right", &["<Alt>Right"]),
    ("view.file-copy-left-up", &["<Alt>bracketleft"]),
    ("view.file-copy-right-up", &["<Alt>bracketright"]),
    ("view.file-copy-left-down", &["<Alt>semicolon"]),
    ("view.file-copy-right-down", &["<Alt>quoteright"]),
    ("view.file-delete", &["<Alt>Delete", "<Alt>KP_Delete"]),
];

/// Every `view.*` action registered in [`MeldWindow::setup_view_actions`].
/// Used to enable/disable the gear-menu entries for the active page.
const VIEW_ACTIONS: &[&str] = &[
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
    "vc-console-visible",
];

/// Register all keyboard accelerators once at application startup.
pub(crate) fn register_accels(app: &gtk::Application) {
    for (action, accels) in ACCELERATORS {
        app.set_accels_for_action(action, accels);
    }
}

/// A single entry in the shortcuts overlay: either an application action
/// (whose accelerator is looked up from [`ACCELERATORS`]) or a raw GTK
/// accelerator string.
enum ShortcutSource {
    Action(&'static str),
    Accel(&'static str),
}

/// Return the space-joined accelerator string registered for `action`, if any.
fn accelerator_for(action: &str) -> Option<String> {
    ACCELERATORS
        .iter()
        .find(|(name, _)| *name == action)
        .map(|(_, accels)| accels.join(" "))
}

/// Build and present the "Keyboard Shortcuts" overlay, mirroring the original
/// Meld `help-overlay.ui`.
fn show_help_overlay(parent: Option<&gtk::Window>) {
    let overlay = gtk::ShortcutsWindow::builder().build();
    overlay.set_modal(true);
    if let Some(win) = parent {
        overlay.set_transient_for(Some(win));
    }

    let section = gtk::ShortcutsSection::builder().build();
    section.set_section_name(Some("main"));
    section.set_visible(true);

    let groups: &[(&str, &[(ShortcutSource, &str)])] = &[
        (
            "Windows and Tabs",
            &[
                (ShortcutSource::Action("win.new-tab"), "New comparison"),
                (ShortcutSource::Action("win.close"), "Close a comparison"),
                (ShortcutSource::Action("app.quit"), "Quit Meld"),
            ],
        ),
        (
            "General",
            &[
                (ShortcutSource::Action("app.help"), "Show help"),
                (
                    ShortcutSource::Action("app.preferences"),
                    "Show preferences",
                ),
                (
                    ShortcutSource::Accel("<Primary>question"),
                    "Keyboard shortcuts",
                ),
                (ShortcutSource::Action("win.fullscreen"), "Fullscreen"),
            ],
        ),
        (
            "Common Actions",
            &[
                (
                    ShortcutSource::Action("win.stop"),
                    "Stop the current action",
                ),
                (ShortcutSource::Action("view.refresh"), "Refresh comparison"),
                (
                    ShortcutSource::Action("view.open-external"),
                    "Open externally",
                ),
            ],
        ),
        (
            "Panes",
            &[(
                ShortcutSource::Action("view.swap-2-panes"),
                "Swap left and right panes",
            )],
        ),
        (
            "Changes",
            &[
                (ShortcutSource::Accel("<Alt>Up"), "Go to previous change"),
                (ShortcutSource::Accel("<Alt>Down"), "Go to next change"),
            ],
        ),
        (
            "Tabs",
            &[
                (
                    ShortcutSource::Accel("<Primary><Alt>Page_Up"),
                    "Go to previous tab",
                ),
                (
                    ShortcutSource::Accel("<Primary><Alt>Page_Down"),
                    "Go to next tab",
                ),
                (ShortcutSource::Accel("<Alt>0...9"), "Switch to tab"),
                (
                    ShortcutSource::Accel("<Shift><Primary><Alt>Page_Up"),
                    "Move tab left",
                ),
                (
                    ShortcutSource::Accel("<Shift><Primary><Alt>Page_Down"),
                    "Move tab right",
                ),
            ],
        ),
        (
            "Editing",
            &[
                (ShortcutSource::Action("view.undo"), "Undo"),
                (ShortcutSource::Action("view.redo"), "Redo"),
                (ShortcutSource::Accel("<Primary>X"), "Cut"),
                (ShortcutSource::Accel("<Primary>C"), "Copy"),
                (ShortcutSource::Accel("<Primary>V"), "Paste"),
                (ShortcutSource::Action("view.find"), "Find"),
                (ShortcutSource::Accel("<Primary>G"), "Find Next"),
                (ShortcutSource::Accel("<Primary><Shift>G"), "Find Previous"),
                (ShortcutSource::Action("view.find-replace"), "Replace"),
            ],
        ),
        (
            "File comparison",
            &[
                (
                    ShortcutSource::Action("view.save-as"),
                    "Save current file to new path",
                ),
                (
                    ShortcutSource::Action("view.save-all"),
                    "Save all files in comparison",
                ),
                (
                    ShortcutSource::Action("view.show-overview-map"),
                    "Show overview map",
                ),
            ],
        ),
    ];

    for (group_title, shortcuts) in groups {
        let group = gtk::ShortcutsGroup::builder().build();
        group.set_title(Some(&tr!(group_title)));
        group.set_visible(true);
        for (source, title) in *shortcuts {
            let shortcut = gtk::ShortcutsShortcut::builder().build();
            shortcut.set_title(Some(&tr!(title)));
            // GTK only auto-resolves `action-name` when the shortcuts window
            // is associated via the private `gtk_shortcuts_window_set_window`,
            // which gtk-rs does not expose. Set the accelerator explicitly.
            match source {
                ShortcutSource::Action(action) => {
                    shortcut.set_action_name(Some(action));
                    if let Some(accel) = accelerator_for(action) {
                        shortcut.set_accelerator(Some(&accel));
                    }
                }
                ShortcutSource::Accel(accel) => {
                    shortcut.set_accelerator(Some(accel));
                }
            }
            shortcut.set_visible(true);
            group.add_shortcut(&shortcut);
        }
        section.add_group(&group);
    }

    overlay.add_section(&section);
    overlay.present();
}

/// Apply per-change action sensitivity from the current page's state.
fn refresh_change_action_sensitivity(
    view_group: &gio::SimpleActionGroup,
    pages: &Weak<RefCell<Vec<Rc<dyn MeldPage>>>>,
    notebook: &gtk::Notebook,
) {
    let states = pages
        .upgrade()
        .and_then(|pages| {
            notebook.current_page().and_then(|idx| {
                pages
                    .borrow()
                    .get(idx as usize)
                    .map(|page| page.change_action_sensitivity())
            })
        })
        .unwrap_or_default();

    for (name, enabled) in [
        ("file-push-left", states.push_left),
        ("file-push-right", states.push_right),
        ("file-delete", states.delete),
        ("file-copy-left-up", states.copy_left_up),
        ("file-copy-left-down", states.copy_left_down),
        ("file-copy-right-up", states.copy_right_up),
        ("file-copy-right-down", states.copy_right_down),
    ] {
        if let Some(action) = view_group.lookup_action(name) {
            if let Some(action) = action.downcast_ref::<gio::SimpleAction>() {
                // `g_simple_action_set_enabled` ignores no-op changes, so this
                // only notifies when the state actually flips.
                action.set_enabled(enabled);
            }
        }
    }
}

/// Apply the active page's busy state to the header spinner and window cursor.
///
/// Only immutable borrows of `pages` are taken: this can run from
/// `connect_switch_page` or from inside the nested dialog loops used by page
/// `close()` / `action_revert()`.
fn refresh_busy_indicator(
    spinner: &gtk::Spinner,
    window: &gtk::ApplicationWindow,
    pages: &Weak<RefCell<Vec<Rc<dyn MeldPage>>>>,
    notebook: &gtk::Notebook,
    page_idx: Option<u32>,
) {
    let idx = page_idx.or_else(|| notebook.current_page());
    let busy = match (idx, pages.upgrade()) {
        (Some(idx), Some(pages)) => pages
            .borrow()
            .get(idx as usize)
            .map(|page| page.is_busy())
            .unwrap_or(false),
        _ => false,
    };

    spinner.set_spinning(busy);
    spinner.set_visible(busy);
    window.set_cursor_from_name(if busy { Some("wait") } else { None });
}

impl MeldWindow {
    pub fn new(app: &gtk::Application) -> Self {
        let window = gtk::ApplicationWindow::new(app);
        window.set_title(Some("Meld-rs"));
        window.set_default_size(1280, 720);

        let settings = Rc::new(RefCell::new(MeldSettings::load().unwrap_or_default()));

        let header = gtk::HeaderBar::new();
        header.set_show_title_buttons(true);
        window.set_titlebar(Some(&header));

        let grp_left = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        grp_left.add_css_class("linked");

        let new_btn = gtk::Button::from_icon_name("tab-new-symbolic");
        new_btn.set_tooltip_text(Some(&tr!("Start a new comparison")));
        new_btn.set_focus_on_click(false);
        grp_left.append(&new_btn);

        let recent_btn = gtk::MenuButton::new();
        recent_btn.set_icon_name("document-open-recent-symbolic");
        recent_btn.set_tooltip_text(Some(&tr!("Open a recent comparison")));
        recent_btn.set_focus_on_click(false);
        grp_left.append(&recent_btn);
        header.pack_start(&grp_left);

        let grp_changes = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        grp_changes.add_css_class("linked");
        let prev_change_btn = gtk::Button::from_icon_name("go-up-symbolic");
        prev_change_btn.set_tooltip_text(Some(&tr!("Go to the previous change")));
        prev_change_btn.set_focus_on_click(false);
        prev_change_btn.add_css_class("image-button");
        grp_changes.append(&prev_change_btn);
        let next_change_btn = gtk::Button::from_icon_name("go-down-symbolic");
        next_change_btn.set_tooltip_text(Some(&tr!("Go to the next change")));
        next_change_btn.set_focus_on_click(false);
        next_change_btn.add_css_class("image-button");
        grp_changes.append(&next_change_btn);
        header.pack_start(&grp_changes);

        let grp_conflicts = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        grp_conflicts.add_css_class("linked");
        let prev_conflict_btn = gtk::Button::from_icon_name("go-top-symbolic");
        prev_conflict_btn.set_tooltip_text(Some(&tr!("Go to the previous conflict")));
        prev_conflict_btn.set_focus_on_click(false);
        prev_conflict_btn.add_css_class("image-button");
        prev_conflict_btn.set_visible(false);
        grp_conflicts.append(&prev_conflict_btn);
        let next_conflict_btn = gtk::Button::from_icon_name("go-bottom-symbolic");
        next_conflict_btn.set_tooltip_text(Some(&tr!("Go to the next conflict")));
        next_conflict_btn.set_focus_on_click(false);
        next_conflict_btn.add_css_class("image-button");
        next_conflict_btn.set_visible(false);
        grp_conflicts.append(&next_conflict_btn);
        header.pack_start(&grp_conflicts);

        let view_toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        view_toolbar.set_visible(false);

        let grp_push = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        grp_push.add_css_class("linked");
        let push_left_btn = gtk::Button::from_icon_name("go-previous-symbolic");
        push_left_btn.set_tooltip_text(Some(&tr!("Push current change to the left")));
        push_left_btn.set_focus_on_click(false);
        push_left_btn.add_css_class("image-button");
        push_left_btn.set_action_name(Some("view.file-push-left"));
        grp_push.append(&push_left_btn);
        let push_right_btn = gtk::Button::from_icon_name("go-next-symbolic");
        push_right_btn.set_tooltip_text(Some(&tr!("Push current change to the right")));
        push_right_btn.set_focus_on_click(false);
        push_right_btn.add_css_class("image-button");
        push_right_btn.set_action_name(Some("view.file-push-right"));
        grp_push.append(&push_right_btn);
        view_toolbar.append(&grp_push);

        let copy_btn = gtk::MenuButton::new();
        copy_btn.set_icon_name("edit-copy-symbolic");
        copy_btn.set_tooltip_text(Some(&tr!("Copy chunks")));
        copy_btn.set_focus_on_click(false);
        copy_btn.add_css_class("image-button");
        copy_btn.add_css_class("raised");

        // Build the copy-chunks popover with explicit buttons bound to the
        // `view.file-copy-*` actions via `action-name`. This uses the same
        // actionable sensitivity binding as the push/delete buttons, which is
        // more reliable than a `GMenuModel` for menu-item sensitivity.
        let copy_popover = gtk::Popover::new();
        let copy_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for (label, action_name) in [
            ("Copy change above the left chunk", "view.file-copy-left-up"),
            (
                "Copy change below the left chunk",
                "view.file-copy-left-down",
            ),
            (
                "Copy change above the right chunk",
                "view.file-copy-right-up",
            ),
            (
                "Copy change below the right chunk",
                "view.file-copy-right-down",
            ),
        ] {
            let item = gtk::Button::new();
            let item_label = gtk::Label::new(Some(&tr!(label)));
            item_label.set_xalign(0.0);
            item_label.set_hexpand(true);
            item.set_child(Some(&item_label));
            item.set_action_name(Some(action_name));
            item.add_css_class("flat");
            item.add_css_class("meld-menu-item");
            copy_box.append(&item);
        }
        copy_popover.set_child(Some(&copy_box));
        copy_btn.set_popover(Some(&copy_popover));
        view_toolbar.append(&copy_btn);

        let delete_btn = gtk::Button::from_icon_name("edit-delete-symbolic");
        delete_btn.set_tooltip_text(Some(&tr!("Delete change")));
        delete_btn.set_focus_on_click(false);
        delete_btn.add_css_class("image-button");
        delete_btn.add_css_class("raised");
        delete_btn.set_action_name(Some("view.file-delete"));
        view_toolbar.append(&delete_btn);

        header.pack_start(&view_toolbar);

        let gear_btn = gtk::MenuButton::new();
        gear_btn.set_icon_name("open-menu-symbolic");
        gear_btn.set_tooltip_text(Some(&tr!("Menu")));
        gear_btn.set_focus_on_click(false);
        header.pack_end(&gear_btn);

        let vc_filter_btn = gtk::MenuButton::new();
        vc_filter_btn.set_label(&tr!("Version Filters"));
        vc_filter_btn.set_visible(false);
        header.pack_end(&vc_filter_btn);

        let folder_filter_btn = gtk::MenuButton::new();
        folder_filter_btn.set_label(&tr!("File Filters"));
        folder_filter_btn.set_visible(false);
        header.pack_end(&folder_filter_btn);

        let text_filter_btn = gtk::MenuButton::new();
        text_filter_btn.set_label(&tr!("Text Filters"));
        text_filter_btn.set_visible(false);
        header.pack_end(&text_filter_btn);

        let spinner = gtk::Spinner::new();
        spinner.set_visible(false);
        header.pack_end(&spinner);

        let notebook = gtk::Notebook::new();
        notebook.set_scrollable(true);
        notebook.set_show_tabs(true);
        notebook.set_tab_pos(gtk::PositionType::Top);

        let main_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        main_box.append(&notebook);
        window.set_child(Some(&main_box));

        let pages: Rc<RefCell<Vec<Rc<dyn MeldPage>>>> = Rc::new(RefCell::new(Vec::new()));
        let menu = build_gear_menu();
        gear_btn.set_menu_model(Some(&menu));
        let view_group = gio::SimpleActionGroup::new();

        let w = Self {
            window,
            notebook,
            pages,
            view_group,
            view_toolbar,
            spinner,
            prev_change_btn: prev_change_btn.clone(),
            next_change_btn: next_change_btn.clone(),
            vc_filter_btn,
            folder_filter_btn,
            text_filter_btn,
            prev_conflict_btn,
            next_conflict_btn,
            settings,
        };

        w.setup_signals(&new_btn, &recent_btn);
        w.setup_accels();
        w.setup_drag_drop();
        w.setup_preferences_action();
        w.setup_theme_watcher();
        w.setup_gear_actions();
        w.setup_text_filter_popover();
        w.setup_folder_filter_popover();
        w
    }

    /// Show the window.
    pub fn present(&self) {
        self.window.present();
    }

    /// Append a "New Comparison" tab.
    pub fn append_new_comparison(&self) {
        let tab: Rc<dyn MeldPage> = Rc::new(crate::ui::new_diff_tab());
        let label = create_closeable_tab_label("New comparison", &self.notebook, &self.pages);
        wire_new_diff_tab_standalone(
            &*tab,
            &self.notebook,
            &self.pages,
            &self.settings,
            &self.window,
        );
        append_registered_page(&self.notebook, &self.pages, tab, &label.widget);
    }

    /// Open one or more file paths for comparison.
    pub fn open_paths(
        &self,
        gfiles: &[gio::File],
        auto_compare: bool,
        _auto_merge: bool,
        setup_cb: bool,
    ) {
        let settings = self.settings.borrow().clone();
        if setup_cb {
            open_comparison_in_notebook(
                &self.notebook,
                &self.pages,
                gfiles,
                auto_compare,
                _auto_merge,
                &settings,
                &self.window,
            );
        } else {
            let num_panes = gfiles.len().max(2);
            let Some(filediff) = create_file_diff(
                num_panes,
                &settings,
                &self.notebook,
                &self.pages,
                &self.window,
                true,
            ) else {
                return;
            };
            filediff.set_files(gfiles);
            let label = create_comparison_tab_label(
                gfiles,
                ComparisonKind::File,
                &tr!("File Comparison"),
                &self.notebook,
                &self.pages,
            );
            append_registered_page(&self.notebook, &self.pages, filediff, &label.widget);
        }
    }

    pub fn open_file_merge(&self, gfiles: &[gio::File], output: Option<&str>) {
        let num_panes = 3usize;
        let settings = self.settings.borrow().clone();
        let Some(filediff) = create_file_diff(
            num_panes,
            &settings,
            &self.notebook,
            &self.pages,
            &self.window,
            false,
        ) else {
            return;
        };
        filediff.set_files(gfiles);
        if let Some(out) = output {
            filediff.set_merge_output_file(out);
        }
        let label = create_comparison_tab_label(
            gfiles,
            ComparisonKind::Merge,
            &tr!("File Merge"),
            &self.notebook,
            &self.pages,
        );
        append_registered_page(&self.notebook, &self.pages, filediff, &label.widget);
    }

    pub fn open_vc_view(&self, location: &str, auto_compare: bool) {
        let vc = VcView::new();
        vc.set_location(location);
        let label = create_closeable_tab_label("Version Control", &self.notebook, &self.pages);
        append_registered_page(&self.notebook, &self.pages, Rc::new(vc), &label.widget);
        let _ = auto_compare;
    }

    pub fn set_labels(&self, _labels: &[String]) {
        // Per-page labels are set in FileDiff::set_labels.
    }

    pub fn has_pages(&self) -> bool {
        !self.pages.borrow().is_empty()
    }

    fn open_single_path(&self, path: &std::path::Path, auto_compare: bool, setup_cb: bool) {
        if path.is_dir() {
            self.open_vc_view(&path.to_string_lossy().into_owned(), auto_compare);
        } else {
            self.open_paths(&[gio::File::for_path(path)], auto_compare, false, setup_cb);
        }
    }

    fn create_and_append_new_diff_tab(&self) {
        let tab: Rc<dyn MeldPage> = Rc::new(crate::ui::new_diff_tab());
        let label = create_closeable_tab_label("New comparison", &self.notebook, &self.pages);
        self.notebook.append_page(tab.widget(), Some(&label.widget));
        self.pages.borrow_mut().push(tab);
    }

    fn wire_new_diff_tab(
        &self,
        tab: &dyn MeldPage,
        notebook: &gtk::Notebook,
        pages: &Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
    ) {
        let nb = notebook.clone();
        let p = Rc::clone(pages);
        let s = Rc::clone(&self.settings);
        let w = self.window.clone();
        tab.set_diff_created_callback(Box::new(move |req: DiffRequest| {
            let auto_compare = false;
            let auto_merge = false;
            let settings = s.borrow().clone();
            handle_diff_request(&nb, &p, &req, auto_compare, auto_merge, &settings, &w);

            let p_clone = Rc::clone(&p);
            let nb_clone = nb.clone();
            glib::idle_add_local(move || {
                let to_remove: Vec<usize> = {
                    let mut pages = p_clone.borrow_mut();
                    let mut indices = Vec::new();
                    for (i, page) in pages.iter().enumerate() {
                        if page.is_new_comparison_placeholder() {
                            indices.push(i);
                        }
                    }
                    for &idx in indices.iter().rev() {
                        pages.remove(idx);
                    }
                    indices
                };
                for idx in to_remove.iter().rev() {
                    nb_clone.remove_page(Some(*idx as u32));
                }
                glib::ControlFlow::Break
            });
        }));
    }

    fn setup_signals(&self, new_btn: &gtk::Button, recent_btn: &gtk::MenuButton) {
        let nb = self.notebook.clone();
        let pages = self.pages.clone();
        let settings = Rc::clone(&self.settings);
        let w = self.window.clone();
        new_btn.connect_clicked(move |_| {
            let tab: Rc<dyn MeldPage> = Rc::new(crate::ui::new_diff_tab());
            let label = create_closeable_tab_label("New comparison", &nb, &pages);
            wire_new_diff_tab_standalone(&*tab, &nb, &pages, &settings, &w);
            append_registered_page(&nb, &pages, tab, &label.widget);
        });

        let popover = gtk::Popover::new();
        let nb_sel = self.notebook.clone();
        let p_sel = Rc::clone(&self.pages);
        let s_sel = Rc::clone(&self.settings);
        let w_sel = self.window.clone();
        popover.connect_show(move |pop| {
            let selector = crate::ui::recent_selector::RecentSelector::new({
                let nb = nb_sel.clone();
                let p = Rc::clone(&p_sel);
                let s = Rc::clone(&s_sel);
                let w = w_sel.clone();
                move |paths| {
                    let gfiles: Vec<gio::File> =
                        paths.iter().map(|p| gio::File::for_path(p)).collect();
                    let settings = s.borrow().clone();
                    open_comparison_in_notebook(&nb, &p, &gfiles, false, false, &settings, &w);
                }
            });
            pop.set_child(Some(selector.widget()));
        });
        recent_btn.set_popover(Some(&popover));

        let pages_nav = self.pages.clone();
        let nb_nav = self.notebook.clone();
        self.prev_change_btn.connect_clicked(move |_| {
            let pages = pages_nav.borrow();
            if let Some(idx) = nb_nav.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.go_prev_diff();
                }
            }
        });

        let pages_nav2 = self.pages.clone();
        let nb_nav2 = self.notebook.clone();
        self.next_change_btn.connect_clicked(move |_| {
            let pages = pages_nav2.borrow();
            if let Some(idx) = nb_nav2.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.go_next_diff();
                }
            }
        });

        let pages_cnf = self.pages.clone();
        let nb_cnf = self.notebook.clone();
        self.prev_conflict_btn.connect_clicked(move |_| {
            let pages = pages_cnf.borrow();
            if let Some(idx) = nb_cnf.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.go_prev_conflict();
                }
            }
        });

        let pages_cnf2 = self.pages.clone();
        let nb_cnf2 = self.notebook.clone();
        self.next_conflict_btn.connect_clicked(move |_| {
            let pages = pages_cnf2.borrow();
            if let Some(idx) = nb_cnf2.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.go_next_conflict();
                }
            }
        });

        let vcf = self.vc_filter_btn.clone();
        let ff = self.folder_filter_btn.clone();
        let tf = self.text_filter_btn.clone();
        let pc = self.prev_conflict_btn.clone();
        let nc = self.next_conflict_btn.clone();
        let view_tb = self.view_toolbar.clone();
        let pages_switch = self.pages.clone();
        let view_group_sw = self.view_group.clone();
        let nb_switch = self.notebook.clone();
        let pages_weak = Rc::downgrade(&pages_switch);
        let spinner_busy = self.spinner.clone();
        let window_busy = self.window.downgrade();
        let nb_busy = self.notebook.downgrade();

        self.notebook.connect_switch_page(move |_, _, idx| {
            // Reflect the newly active page's busy state before anything else
            // can re-enter this handler.
            if let (Some(win), Some(nb)) = (window_busy.upgrade(), nb_busy.upgrade()) {
                refresh_busy_indicator(&spinner_busy, &win, &pages_weak, &nb, Some(idx));
            }

            let pages = pages_switch.borrow();
            if let Some(page) = pages.get(idx as usize) {
                let (vc, folder, text) = page.show_filters();
                vcf.set_visible(vc);
                ff.set_visible(folder);
                tf.set_visible(text);
                let show_conf = page.show_conflict_nav();
                pc.set_visible(show_conf);
                nc.set_visible(show_conf);
                page.on_container_switch_in();

                // Show the per-change toolbar only for pages that implement it.
                view_tb.set_visible(page.supports_change_toolbar());

                // Install a watch so the page can refresh sensitivity when the
                // cursor/focus moves or a chunk edit completes.  Rapid changes
                // are coalesced into one refresh per main-loop iteration, and
                // the refresh runs outside the frame's layout/snapshot phase:
                // toggling action sensitivity mid-frame can leave a bound
                // header widget unallocated when GTK snapshots it.
                let group_w = view_group_sw.clone();
                let pages_w = pages_weak.clone();
                let nb_w = nb_switch.clone();
                let pending = Rc::new(Cell::new(false));
                page.set_change_action_watch(Box::new(move || {
                    if pending.get() {
                        return;
                    }
                    pending.set(true);
                    let group_w = group_w.clone();
                    let pages_w = pages_w.clone();
                    let nb_w = nb_w.clone();
                    let pending = Rc::clone(&pending);
                    glib::idle_add_local_once(move || {
                        pending.set(false);
                        refresh_change_action_sensitivity(&group_w, &pages_w, &nb_w);
                    });
                }));

                // Install a watch so a busy transition can refresh the header
                // spinner, even when the final transition happens inside a
                // nested dialog loop. WeakRefs avoid a window/notebook cycle.
                let spinner_page = spinner_busy.clone();
                let window_page = window_busy.clone();
                let nb_page = nb_busy.clone();
                let pages_page = pages_weak.clone();
                page.set_busy_watch(Box::new(move || {
                    if let (Some(win), Some(nb)) = (window_page.upgrade(), nb_page.upgrade()) {
                        refresh_busy_indicator(&spinner_page, &win, &pages_page, &nb, None);
                    }
                }));

                // Enable only the `view.*` actions the active page handles,
                // mirroring the original Meld's per-document action groups.
                let supported = page.supported_view_actions();
                for name in VIEW_ACTIONS {
                    if let Some(action) = view_group_sw.lookup_action(name) {
                        if let Some(action) = action.downcast_ref::<gio::SimpleAction>() {
                            action.set_enabled(supported.contains(name));
                        }
                    }
                }
            } else {
                view_tb.set_visible(false);
            }

            refresh_change_action_sensitivity(&view_group_sw, &pages_weak, &nb_switch);
        });
    }

    fn setup_accels(&self) {
        let nb = self.notebook.clone();
        let pages = self.pages.clone();
        let settings = Rc::clone(&self.settings);
        let w = self.window.clone();
        let new_action = gio::SimpleAction::new("new-tab", None);
        new_action.connect_activate(move |_, _| {
            let tab: Rc<dyn MeldPage> = Rc::new(crate::ui::new_diff_tab());
            let label = create_closeable_tab_label("New comparison", &nb, &pages);
            wire_new_diff_tab_standalone(&*tab, &nb, &pages, &settings, &w);
            append_registered_page(&nb, &pages, tab, &label.widget);
        });
        self.window.add_action(&new_action);

        let nb2 = self.notebook.clone();
        let p2 = self.pages.clone();
        let close_action = gio::SimpleAction::new("close", None);
        close_action.connect_activate(move |_, _| {
            if let Some(idx) = nb2.current_page() {
                let resp = p2
                    .borrow()
                    .get(idx as usize)
                    .map(|pg| pg.close())
                    .unwrap_or(gtk::ResponseType::Cancel);
                if resp == gtk::ResponseType::Ok {
                    p2.borrow_mut().remove(idx as usize);
                    nb2.remove_page(Some(idx));
                }
            }
        });
        self.window.add_action(&close_action);
    }

    fn setup_drag_drop(&self) {
        let drop_target = gtk::DropTarget::new(glib::Type::INVALID, gdk4::DragAction::COPY);
        drop_target.set_types(&[gdk4::FileList::static_type(), gio::File::static_type()]);

        let nb = self.notebook.clone();
        let p = self.pages.clone();
        let settings = Rc::clone(&self.settings);
        let w = self.window.clone();
        drop_target.connect_drop(move |_, value, _x, _y| {
            let Some(files) = files_from_drop_value(value) else {
                return false;
            };
            let settings = settings.borrow().clone();
            open_dropped_files(&nb, &p, &settings, &w, &files)
        });
        self.window.add_controller(drop_target);
    }

    fn setup_preferences_action(&self) {
        let pages = self.pages.clone();
        let settings = Rc::clone(&self.settings);
        let window = self.window.clone();

        let prefs_action = gio::SimpleAction::new("preferences", None);
        let pages_cb = pages.clone();
        let settings_cb = Rc::clone(&settings);
        let w = window.clone();
        prefs_action.connect_activate(move |_, _| {
            let p = pages_cb.clone();
            let s = Rc::clone(&settings_cb);
            let parent = Some(w.upcast_ref::<gtk::Window>());
            let dialog = crate::ui::preferences::PreferencesDialog::new(
                Box::new(move || {
                    if let Ok(reloaded) = MeldSettings::load() {
                        {
                            let mut current = s.borrow_mut();
                            *current = reloaded.clone();
                        }
                        for page in p.borrow().iter() {
                            page.apply_settings(&reloaded);
                        }
                    }
                }),
                parent,
            );
            dialog.present();
        });
        self.window.add_action(&prefs_action);
    }

    /// Re-apply settings to open pages when the system appearance changes,
    /// mirroring the original Meld's `on_style_manager_setting_notify`.
    ///
    /// Uses weak references so the handler does not keep closed windows
    /// (and their documents) alive.
    fn setup_theme_watcher(&self) {
        let pages_weak = Rc::downgrade(&self.pages);
        let settings = Rc::clone(&self.settings);
        adw::StyleManager::default().connect_dark_notify(move |_| {
            let Some(pages) = pages_weak.upgrade() else {
                return;
            };
            if let Ok(reloaded) = MeldSettings::load() {
                {
                    let mut current = settings.borrow_mut();
                    *current = reloaded.clone();
                }
                for page in pages.borrow().iter() {
                    page.apply_settings(&reloaded);
                }
            }
        });
    }

    /// Register all actions referenced by the gear menu so they are enabled.
    ///
    /// Actions with a `win.` prefix are added to the window; those with a
    /// `view.` prefix dispatch to the current notebook page where applicable.
    fn setup_gear_actions(&self) {
        self.setup_win_actions();
        // The gear menu references `view.*` actions, so they must live in a
        // group registered with that prefix (GtkWindow's own action map is
        // addressed as `win.*`).
        self.window
            .insert_action_group("view", Some(&self.view_group));
        self.setup_view_actions();
    }

    /// Register window-level actions (`win.*` prefix).
    fn setup_win_actions(&self) {
        // Fullscreen toggle
        let w = self.window.clone();
        let fullscreen_action = gio::SimpleAction::new("fullscreen", None);
        fullscreen_action.connect_activate(move |_, _| {
            if w.is_fullscreen() {
                w.unfullscreen();
            } else {
                w.fullscreen();
            }
        });
        self.window.add_action(&fullscreen_action);

        // Stop: dispatch to the current page's action_stop(), matching
        // the original Meld pattern of delegating to current_doc().
        let pages_stop = self.pages.clone();
        let nb_stop = self.notebook.clone();
        let stop_action = gio::SimpleAction::new("stop", None);
        stop_action.connect_activate(move |_, _| {
            let pages = pages_stop.borrow();
            if let Some(idx) = nb_stop.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_stop();
                }
            }
        });
        self.window.add_action(&stop_action);

        // Keyboard shortcuts overlay
        let overlay_parent = self.window.clone();
        let help_overlay_action = gio::SimpleAction::new("show-help-overlay", None);
        help_overlay_action.connect_activate(move |_, _| {
            show_help_overlay(Some(overlay_parent.upcast_ref::<gtk::Window>()));
        });
        self.window.add_action(&help_overlay_action);
    }

    /// Register view-level actions (`view.*` prefix) that dispatch to the
    /// currently active notebook page via [`MeldPage`] trait methods.

    fn setup_view_actions(&self) {
        let pages = self.pages.clone();
        let nb = self.notebook.clone();

        // Each view.* action is registered explicitly below.
        // Pattern: clone Rc pointers, create action, connect_activate
        // dispatches to the current page's trait method.

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("save-as", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_save_as();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("save-all", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_save_all();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("revert", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_revert();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("open-external", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_open_external();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("refresh", None);
        action.set_enabled(false);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_refresh();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("find", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_find();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("find-replace", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_find_replace();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("undo", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_undo();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("redo", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_redo();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("show-overview-map", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.toggle_overview_map();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("lock-scrolling", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.toggle_lock_scrolling();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("swap-2-panes", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_swap_panes();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("merge-all-left", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_merge_all_left();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("merge-all-right", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_merge_all_right();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("merge-all", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_merge_all();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("format-as-patch", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.action_format_as_patch();
                }
            }
        });
        self.view_group.add_action(&action);

        // vc-console-visible: dispatch to the current page's VcView.
        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("vc-console-visible", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.toggle_vc_console();
                }
            }
        });
        self.view_group.add_action(&action);

        // Register the navigation shortcut actions. Meld binds these instead of
        // the sensitivity-managed `next-change`/`previous-change` actions so the
        // keyboard shortcuts stay active at the first/last change.
        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("previous-change-shortcut", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.go_prev_diff();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("next-change-shortcut", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.go_next_diff();
                }
            }
        });
        self.view_group.add_action(&action);

        self.setup_change_actions();
    }

    /// Register the per-change header-bar actions (`view.file-*`).
    ///
    /// These dispatch to the current notebook page's [`MeldPage`] change-action
    /// methods. Sensitivity is managed dynamically in
    /// [`MeldWindow::refresh_change_action_sensitivity`].
    fn setup_change_actions(&self) {
        let pages = self.pages.clone();
        let nb = self.notebook.clone();

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("file-push-left", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.push_current_change_left();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("file-push-right", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.push_current_change_right();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("file-delete", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.delete_current_change();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("file-copy-left-up", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.copy_current_change_left_up();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("file-copy-left-down", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.copy_current_change_left_down();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("file-copy-right-up", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.copy_current_change_right_up();
                }
            }
        });
        self.view_group.add_action(&action);

        let p = pages.clone();
        let n = nb.clone();
        let action = gio::SimpleAction::new("file-copy-right-down", None);
        action.connect_activate(move |_, _| {
            let pages = p.borrow();
            if let Some(idx) = n.current_page() {
                if let Some(page) = pages.get(idx as usize) {
                    page.copy_current_change_right_down();
                }
            }
        });
        self.view_group.add_action(&action);
    }

    /// Set up a popover for the text-filter dropdown button with checkboxes
    /// for every text filter defined in the current settings.
    fn setup_text_filter_popover(&self) {
        let settings = Rc::clone(&self.settings);
        let pages = Rc::clone(&self.pages);
        let btn = self.text_filter_btn.clone();

        let popover = gtk::Popover::new();
        popover.connect_show(move |pop| {
            // Clear any previous content so the popover is rebuilt fresh
            // every time it opens, reflecting the latest settings on disk.
            pop.set_child(gtk::Widget::NONE);

            let vbox = gtk::Box::new(gtk::Orientation::Vertical, 4);
            vbox.set_margin_top(8);
            vbox.set_margin_bottom(8);
            vbox.set_margin_start(12);
            vbox.set_margin_end(12);

            let header = gtk::Label::new(Some(&tr!("Text Filters")));
            header.add_css_class("heading");
            header.set_halign(gtk::Align::Start);
            vbox.append(&header);

            let filters = match MeldSettings::load() {
                Ok(current) => current.text_filters,
                Err(e) => {
                    log::error!("Failed to load text filter settings: {}", e);
                    settings.borrow().text_filters.clone()
                }
            };

            for (i, filter) in filters.iter().enumerate() {
                let cb = gtk::CheckButton::with_label(&filter.name);
                cb.set_active(filter.enabled);
                let settings_cb = Rc::clone(&settings);
                let pages_cb = Rc::clone(&pages);
                cb.connect_toggled(move |check| {
                    // Reload before mutating so we do not overwrite changes
                    // saved by another settings surface (e.g. preferences).
                    // Fall back to the in-memory copy if the file is unreadable.
                    let mut updated = match MeldSettings::load() {
                        Ok(current) => current,
                        Err(e) => {
                            log::error!("Failed to load text filter settings: {}", e);
                            settings_cb.borrow().clone()
                        }
                    };

                    let Some(filter) = updated.text_filters.get_mut(i) else {
                        return;
                    };
                    let enabled = check.is_active();
                    if filter.enabled == enabled {
                        return;
                    }
                    filter.enabled = enabled;

                    if let Err(e) = updated.save() {
                        log::error!("Failed to save text filter setting: {}", e);
                    }

                    // Keep the window's copy current without holding the
                    // borrow while pages re-apply settings.
                    {
                        let mut current = settings_cb.borrow_mut();
                        *current = updated.clone();
                    }

                    for page in pages_cb.borrow().iter() {
                        page.apply_settings(&updated);
                    }
                });
                vbox.append(&cb);
            }

            pop.set_child(Some(&vbox));
        });

        btn.set_popover(Some(&popover));
    }

    /// Set up a popover for the folder "File Filters" button with checkboxes
    /// for every filename filter defined in the current settings.
    fn setup_folder_filter_popover(&self) {
        let settings = Rc::clone(&self.settings);
        let pages = Rc::clone(&self.pages);
        let btn = self.folder_filter_btn.clone();

        let popover = gtk::Popover::new();
        popover.connect_show(move |pop| {
            // Rebuild on each open so the list reflects the latest settings.
            pop.set_child(gtk::Widget::NONE);

            let vbox = gtk::Box::new(gtk::Orientation::Vertical, 4);
            vbox.set_margin_top(8);
            vbox.set_margin_bottom(8);
            vbox.set_margin_start(12);
            vbox.set_margin_end(12);

            let header = gtk::Label::new(Some(&tr!("File Filters")));
            header.add_css_class("heading");
            header.set_halign(gtk::Align::Start);
            vbox.append(&header);

            let filters = match MeldSettings::load() {
                Ok(current) => current.filename_filters,
                Err(e) => {
                    log::error!("Failed to load filename filter settings: {}", e);
                    settings.borrow().filename_filters.clone()
                }
            };

            for (i, filter) in filters.iter().enumerate() {
                let cb = gtk::CheckButton::with_label(&filter.name);
                cb.set_active(filter.enabled);
                let settings_cb = Rc::clone(&settings);
                let pages_cb = Rc::clone(&pages);
                cb.connect_toggled(move |check| {
                    // Reload before mutating so we do not overwrite changes
                    // saved by another settings surface (e.g. preferences).
                    let mut updated = match MeldSettings::load() {
                        Ok(current) => current,
                        Err(e) => {
                            log::error!("Failed to load filename filter settings: {}", e);
                            settings_cb.borrow().clone()
                        }
                    };

                    let Some(filter) = updated.filename_filters.get_mut(i) else {
                        return;
                    };
                    let enabled = check.is_active();
                    if filter.enabled == enabled {
                        return;
                    }
                    filter.enabled = enabled;

                    if let Err(e) = updated.save() {
                        log::error!("Failed to save filename filter setting: {}", e);
                    }

                    // Keep the window's copy current without holding the
                    // borrow while pages re-apply settings.
                    {
                        let mut current = settings_cb.borrow_mut();
                        *current = updated.clone();
                    }

                    for page in pages_cb.borrow().iter() {
                        page.apply_settings(&updated);
                    }
                });
                vbox.append(&cb);
            }

            pop.set_child(Some(&vbox));
        });

        btn.set_popover(Some(&popover));
    }
}

/// Build and configure a `FileDiff`, optionally installing in-page drop targets.
fn create_file_diff(
    num_panes: usize,
    settings: &MeldSettings,
    notebook: &gtk::Notebook,
    pages: &Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
    window: &gtk::ApplicationWindow,
    enable_file_drops: bool,
) -> Option<Rc<FileDiff>> {
    if !(2..=3).contains(&num_panes) {
        log::error!("Unsupported FileDiff pane count: {num_panes}");
        return None;
    }

    let filediff = Rc::new(FileDiff::new(num_panes));
    filediff.set_font(settings.use_system_font, &settings.custom_font);
    filediff.set_ignore_blanks(settings.ignore_blank_lines);
    filediff.set_show_connectors(settings.show_connectors);
    filediff.set_inline_diff_mode(&settings.inline_diff_mode);
    filediff.apply_settings(settings);
    filediff.connect_gutter_key_modes(window);

    if enable_file_drops {
        let notebook_weak = notebook.downgrade();
        let pages_weak = Rc::downgrade(pages);
        let window_weak = window.downgrade();
        let settings_snapshot = settings.clone();
        let fallback: FileDropFallback = Rc::new(move |files| {
            let (Some(notebook), Some(pages), Some(window)) = (
                notebook_weak.upgrade(),
                pages_weak.upgrade(),
                window_weak.upgrade(),
            ) else {
                return false;
            };
            open_dropped_files(&notebook, &pages, &settings_snapshot, &window, files)
        });
        filediff.install_drop_targets(fallback);
    }

    Some(filediff)
}

/// Validate an application-level file drop and open one comparison.
fn open_dropped_files(
    notebook: &gtk::Notebook,
    pages: &Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
    settings: &MeldSettings,
    window: &gtk::ApplicationWindow,
    files: &[gio::File],
) -> bool {
    if files.is_empty() {
        return false;
    }

    let mut regular = 0usize;
    let mut directories = 0usize;
    for gfile in files {
        match gfile.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) {
            gio::FileType::Regular => regular += 1,
            gio::FileType::Directory => directories += 1,
            _ => {
                log::warn!("Rejected drop containing a non-regular, non-directory path");
                return false;
            }
        }
    }

    if regular > 0 && directories > 0 {
        log::warn!("Rejected mixed file/directory drop");
        return false;
    }
    if directories > 0 {
        if directories > 2 {
            log::warn!("Rejected drop with more than two directories");
            return false;
        }
    } else if regular > 3 {
        log::warn!("Rejected drop with more than three files");
        return false;
    }

    open_comparison_in_notebook(notebook, pages, files, false, false, settings, window);
    true
}

/// Wire a `DirDiff` row activation to open a file comparison in a new tab.
///
/// All GTK handles and the `pages` registry are captured weakly: `pages` owns
/// the `Rc<DirDiff>`, so a strong capture here would form a reference cycle and
/// leak the tab after it is closed.
fn attach_dir_open_callback(
    dirdiff: &DirDiff,
    notebook: &gtk::Notebook,
    pages: &Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
    settings: &MeldSettings,
    window: &gtk::ApplicationWindow,
) {
    let notebook = notebook.downgrade();
    let window = window.downgrade();
    let pages = Rc::downgrade(pages);
    let settings = settings.clone();
    dirdiff.set_open_diff_callback(move |slots: [Option<PathBuf>; 2]| {
        let (Some(notebook), Some(window), Some(pages)) =
            (notebook.upgrade(), window.upgrade(), pages.upgrade())
        else {
            return;
        };
        open_dir_row_slots(&notebook, &pages, &slots, &settings, &window);
    });
}

/// Open a file comparison from a directory row while preserving left/right
/// blank slots. This is intentionally separate from `handle_diff_request`,
/// whose callers (such as `NewDiffTab`) rely on blank slots being filtered.
fn open_dir_row_slots(
    notebook: &gtk::Notebook,
    pages: &Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
    slots: &[Option<PathBuf>; 2],
    settings: &MeldSettings,
    window: &gtk::ApplicationWindow,
) {
    let slot_files: [Option<gio::File>; 2] =
        slots.clone().map(|path| path.map(gio::File::for_path));
    let present: Vec<gio::File> = slot_files.iter().flatten().cloned().collect();
    if present.is_empty() {
        return;
    }
    let Some(filediff) = create_file_diff(2, settings, notebook, pages, window, true) else {
        return;
    };
    filediff.set_pane_slots(&slot_files);
    let label = create_comparison_tab_label(
        &present,
        ComparisonKind::File,
        &tr!("File Comparison"),
        notebook,
        pages,
    );
    append_registered_page(notebook, pages, filediff, &label.widget);
    let paths: Vec<String> = present
        .iter()
        .filter_map(|f| f.path().map(|p| p.to_string_lossy().into_owned()))
        .collect();
    save_recent_comparison(RecentType::File, &paths);
}

fn open_comparison_in_notebook(
    notebook: &gtk::Notebook,
    pages: &Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
    gfiles: &[gio::File],
    auto_compare: bool,
    _auto_merge: bool,
    settings: &MeldSettings,
    window: &gtk::ApplicationWindow,
) {
    if is_directory_comparison(gfiles) {
        let num_panes = gfiles.len().max(2);
        let dirdiff = DirDiff::new(num_panes, settings);
        attach_dir_open_callback(&dirdiff, notebook, pages, settings, window);
        dirdiff.set_folders(gfiles);
        dirdiff.set_locations();
        if auto_compare {
            dirdiff.auto_compare();
        }
        let label = create_comparison_tab_label(
            gfiles,
            ComparisonKind::Directory,
            &tr!("Directory Comparison"),
            notebook,
            pages,
        );
        append_registered_page(notebook, pages, Rc::new(dirdiff), &label.widget);

        // Save to recent history
        let paths: Vec<String> = gfiles
            .iter()
            .filter_map(|f| f.path().map(|p| p.to_string_lossy().into_owned()))
            .collect();
        save_recent_comparison(RecentType::Folder, &paths);
    } else {
        // For file comparisons, always use at least 2 panes.
        // A single file opens alongside a blank pane for editing.
        let num_panes = gfiles.len().max(2);
        let Some(filediff) = create_file_diff(num_panes, settings, notebook, pages, window, true)
        else {
            return;
        };
        filediff.set_files(gfiles);
        let label = create_comparison_tab_label(
            gfiles,
            ComparisonKind::File,
            &tr!("File Comparison"),
            notebook,
            pages,
        );
        append_registered_page(notebook, pages, filediff, &label.widget);

        // Save to recent history
        let paths: Vec<String> = gfiles
            .iter()
            .filter_map(|f| f.path().map(|p| p.to_string_lossy().into_owned()))
            .collect();
        save_recent_comparison(RecentType::File, &paths);
    }
}

fn is_directory_comparison(gfiles: &[gio::File]) -> bool {
    gfiles.iter().any(|f| {
        f.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
            == gio::FileType::Directory
    })
}

/// Open a VC file comparison respecting `vc_left_is_local` and
/// `vc_merge_file_order` settings.
///
/// For conflicted files (3-way merge) uses `resolve_merge_order()`.
/// For normal files (2-way diff) uses `resolve_two_pane_order()`.
fn open_vc_file_comparison(
    notebook: &gtk::Notebook,
    pages: &Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
    settings: &MeldSettings,
    repo_root: &str,
    relative_path: &str,
    status: VcFileStatus,
    window: &gtk::ApplicationWindow,
) {
    // Get the VCS backend for this repository
    let vc = match crate::vc::get_vc(repo_root) {
        Ok(v) => v,
        Err(e) => {
            log::error!("Failed to get VC backend for {}: {}", repo_root, e);
            return;
        }
    };

    let working_path = std::path::Path::new(repo_root).join(relative_path);

    if status == VcFileStatus::Conflicted {
        let local_content = vc.get_conflict_path(relative_path, repo_root, ConflictKind::Local);
        let base_content = vc.get_conflict_path(relative_path, repo_root, ConflictKind::Base);
        let remote_content = vc.get_conflict_path(relative_path, repo_root, ConflictKind::Remote);

        // Fall back gracefully if conflict paths aren't available
        let (local_content, base_content, remote_content) =
            match (local_content, base_content, remote_content) {
                (Ok(l), Ok(b), Ok(r)) => (l, b, r),
                _ => {
                    log::warn!(
                        "Could not resolve conflict paths for {}; \
                         falling back to plain file diff",
                        relative_path
                    );
                    // Fall through to 2-way comparison below
                    let files: Vec<gio::File> = vec![gio::File::for_path(&working_path)];
                    let Some(filediff) =
                        create_file_diff(2, settings, notebook, pages, window, false)
                    else {
                        return;
                    };
                    filediff.set_files(&files);
                    filediff.set_labels(&[format!("{} — local", relative_path), String::new()]);
                    let label = create_closeable_tab_label(
                        &format!("{} (working, repository)", relative_path),
                        notebook,
                        pages,
                    );
                    append_registered_page(notebook, pages, filediff, &label.widget);
                    return;
                }
            };

        // Write VCS content to temp files so FileDiff can read them.
        // Preserve the original file extension so that GtkSourceView's
        // language manager can detect the programming language.
        let ext = std::path::Path::new(relative_path)
            .extension()
            .and_then(|e| e.to_str());
        let tmp_local = write_temp_file(&local_content, "meld-local-", ext);
        let tmp_base = write_temp_file(&base_content, "meld-base-", ext);
        let tmp_remote = write_temp_file(&remote_content, "meld-remote-", ext);

        let (files, labels, tab_label) = match settings.resolve_merge_order() {
            PaneOrder::LocalMergeRemote => (
                vec![
                    gio::File::for_path(&tmp_local),
                    gio::File::for_path(&tmp_base),
                    gio::File::for_path(&tmp_remote),
                ],
                vec![
                    format!("{} — local", relative_path),
                    String::new(),
                    format!("{} — remote", relative_path),
                ],
                format!("{} (local, merge, remote)", relative_path),
            ),
            PaneOrder::RemoteMergeLocal => (
                vec![
                    gio::File::for_path(&tmp_remote),
                    gio::File::for_path(&tmp_base),
                    gio::File::for_path(&tmp_local),
                ],
                vec![
                    format!("{} — remote", relative_path),
                    String::new(),
                    format!("{} — local", relative_path),
                ],
                format!("{} (remote, merge, local)", relative_path),
            ),
            // `resolve_merge_order()` only returns 3-pane variants;
            // 2-pane variants are unreachable here.
            _ => unreachable!("resolve_merge_order returned a 2-pane order in 3-pane context"),
        };

        let Some(filediff) = create_file_diff(3, settings, notebook, pages, window, false) else {
            return;
        };
        filediff.set_files(&files);
        filediff.set_labels(&labels);
        filediff.set_merge_output_file(&working_path.to_string_lossy().into_owned());
        let lbl = create_closeable_tab_label(&tab_label, notebook, pages);
        append_registered_page(notebook, pages, filediff, &lbl.widget);
    } else {
        let repo_content = match vc.get_repo_file(relative_path, repo_root) {
            Ok(c) => c,
            Err(e) => {
                log::error!("Failed to get repo file for {}: {}", relative_path, e);
                return;
            }
        };

        let ext = std::path::Path::new(relative_path)
            .extension()
            .and_then(|e| e.to_str());
        let tmp_repo = write_temp_file(&repo_content, "meld-repo-", ext);
        let repo_label = format!("{} — repository", relative_path);

        let (files, labels, tab_label) = match settings.resolve_two_pane_order() {
            PaneOrder::LocalRemote => (
                vec![
                    gio::File::for_path(&working_path),
                    gio::File::for_path(&tmp_repo),
                ],
                vec![String::new(), repo_label],
                format!("{} (working, repository)", relative_path),
            ),
            PaneOrder::RemoteLocal => (
                vec![
                    gio::File::for_path(&tmp_repo),
                    gio::File::for_path(&working_path),
                ],
                vec![repo_label, String::new()],
                format!("{} (repository, working)", relative_path),
            ),
            // 3-pane orders don't apply to 2-way, default to RemoteLocal
            _ => (
                vec![
                    gio::File::for_path(&tmp_repo),
                    gio::File::for_path(&working_path),
                ],
                vec![repo_label, String::new()],
                format!("{} (repository, working)", relative_path),
            ),
        };

        let Some(filediff) = create_file_diff(2, settings, notebook, pages, window, false) else {
            return;
        };
        filediff.set_files(&files);
        filediff.set_labels(&labels);
        let lbl = create_closeable_tab_label(&tab_label, notebook, pages);
        append_registered_page(notebook, pages, filediff, &lbl.widget);
    }
}

/// Write `content` to a temporary file with the given prefix.
///
/// If `extension` is provided, it is appended to the temp file name so
/// that GtkSourceView's language manager can detect the programming
/// language from the file extension.
///
/// Returns the path to the temporary file.
fn write_temp_file(content: &str, prefix: &str, extension: Option<&str>) -> std::path::PathBuf {
    let mut tmp = std::env::temp_dir();
    let mut name = prefix.to_owned();
    name.push_str(&uuid::Uuid::new_v4().to_string());
    if let Some(ext) = extension {
        if !ext.is_empty() {
            name.push('.');
            name.push_str(ext);
        }
    }
    tmp.push(&name);
    if let Err(e) = std::fs::write(&tmp, content) {
        log::error!("Failed to write temp file {}: {}", tmp.display(), e);
    }
    // Make read-only to match original Meld behaviour
    if let Ok(meta) = std::fs::metadata(&tmp) {
        let mut perms = meta.permissions();
        perms.set_readonly(true);
        if let Err(e) = std::fs::set_permissions(&tmp, perms) {
            log::warn!("Failed to set read-only on {}: {}", tmp.display(), e);
        }
    }
    tmp
}

/// Central handler for all diff requests (from NewDiffTab, CLI, drag-drop).
/// Respects the `diff_type` chosen by the user rather than inferring from paths.
fn handle_diff_request(
    notebook: &gtk::Notebook,
    pages: &Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
    req: &DiffRequest,
    auto_compare: bool,
    auto_merge: bool,
    settings: &MeldSettings,
    window: &gtk::ApplicationWindow,
) {
    // Collect valid file paths, filtering out None entries (blank slots)
    let gfiles: Vec<gio::File> = req
        .paths
        .iter()
        .filter_map(|opt| opt.as_ref().map(|pb| gio::File::for_path(pb)))
        .collect();

    match req.diff_type {
        DiffType::File => {
            // File comparison: always create FileDiff, regardless of whether
            // paths happen to point to directories.
            let num_panes = if gfiles.is_empty() {
                2
            } else {
                gfiles.len().max(2)
            };
            let Some(fd) = create_file_diff(num_panes, settings, notebook, pages, window, true)
            else {
                return;
            };
            if !gfiles.is_empty() {
                fd.set_files(&gfiles);
            }
            let lbl = create_comparison_tab_label(
                &gfiles,
                ComparisonKind::File,
                &tr!("File Comparison"),
                notebook,
                pages,
            );
            append_registered_page(notebook, pages, fd, &lbl.widget);
            let paths: Vec<String> = gfiles
                .iter()
                .filter_map(|f| f.path().map(|p| p.to_string_lossy().into_owned()))
                .collect();
            save_recent_comparison(RecentType::File, &paths);
        }
        DiffType::Folder => {
            // Folder comparison: always create DirDiff, regardless of actual
            // file types.
            let num_panes = if gfiles.is_empty() {
                2
            } else {
                gfiles.len().max(2)
            };
            let dd = DirDiff::new(num_panes, settings);
            attach_dir_open_callback(&dd, notebook, pages, settings, window);
            if !gfiles.is_empty() {
                dd.set_folders(&gfiles);
                dd.set_locations();
                if auto_compare {
                    dd.auto_compare();
                }
            }
            let lbl = create_comparison_tab_label(
                &gfiles,
                ComparisonKind::Directory,
                &tr!("Directory Comparison"),
                notebook,
                pages,
            );
            append_registered_page(notebook, pages, Rc::new(dd), &lbl.widget);
            let paths: Vec<String> = gfiles
                .iter()
                .filter_map(|f| f.path().map(|p| p.to_string_lossy().into_owned()))
                .collect();
            save_recent_comparison(RecentType::Folder, &paths);
        }
        DiffType::VersionControl => {
            // Version control view: opens the first path as a VC location.
            if let Some(path) = req.paths.first().and_then(|o| o.as_ref()) {
                let vc = VcView::new();
                vc.set_location(&path.to_string_lossy().to_string());
                let lbl = create_closeable_tab_label("Version Control", notebook, pages);
                append_registered_page(notebook, pages, Rc::new(vc), &lbl.widget);
                save_recent_comparison(
                    RecentType::VersionControl,
                    &[path.to_string_lossy().to_string()],
                );
            }
        }
        DiffType::Unselected => {
            // User didn't select a comparison type — do nothing.
        }
    }
}

/// Standalone version of `wire_new_diff_tab` for use in closures
/// where `self` is not available.
fn wire_new_diff_tab_standalone(
    tab: &dyn MeldPage,
    notebook: &gtk::Notebook,
    pages: &Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
    settings: &Rc<RefCell<MeldSettings>>,
    window: &gtk::ApplicationWindow,
) {
    let nb = notebook.clone();
    let p = Rc::clone(pages);
    let s = Rc::clone(settings);
    let w = window.clone();
    tab.set_diff_created_callback(Box::new(move |req: DiffRequest| {
        let auto_compare = false;
        let auto_merge = false;
        let settings = s.borrow().clone();
        handle_diff_request(&nb, &p, &req, auto_compare, auto_merge, &settings, &w);

        // Remove NewDiffTab on the next idle cycle
        let p_clone = Rc::clone(&p);
        let nb_clone = nb.clone();
        glib::idle_add_local(move || {
            let to_remove: Vec<usize> = {
                let mut pages = p_clone.borrow_mut();
                let mut indices = Vec::new();
                for (i, page) in pages.iter().enumerate() {
                    if page.is_new_comparison_placeholder() {
                        indices.push(i);
                    }
                }
                for &idx in indices.iter().rev() {
                    pages.remove(idx);
                }
                indices
            };
            for idx in to_remove.iter().rev() {
                nb_clone.remove_page(Some(*idx as u32));
            }
            glib::ControlFlow::Break
        });
    }));
}

/// Append a page to the notebook and register it in `pages`.
///
/// The page is registered before `append_page` so the synchronous
/// `switch-page` emitted for the first page can resolve it. The appended page
/// is then made current, which also refreshes the header-bar filter buttons
/// for pages added while another tab is active.
fn append_registered_page(
    notebook: &gtk::Notebook,
    pages: &Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
    page: Rc<dyn MeldPage>,
    tab_label: &impl IsA<gtk::Widget>,
) {
    let widget = page.widget().clone();

    if page.accepts_file_drops() {
        let page_weak = Rc::downgrade(&page);
        let target = gtk::DropTarget::new(glib::Type::INVALID, gdk4::DragAction::COPY);
        target.set_types(&[gdk4::FileList::static_type(), gio::File::static_type()]);
        target.connect_drop(move |_, value, _, _| {
            let Some(page) = page_weak.upgrade() else {
                return false;
            };
            let Some(files) = files_from_drop_value(value) else {
                return false;
            };
            page.drop_files(&files, FileDropArea::Common)
        });
        tab_label.upcast_ref::<gtk::Widget>().add_controller(target);
    }

    pages.borrow_mut().push(page);

    let idx = notebook.append_page(&widget, Some(tab_label));
    if idx == u32::MAX {
        pages.borrow_mut().pop();
        return;
    }

    notebook.set_current_page(Some(idx));
    debug_assert_eq!(
        pages.borrow().len(),
        notebook.n_pages() as usize,
        "registered page count must match notebook page count"
    );
}

/// Create a tab label whose close button actually closes the tab.
///
/// The close button triggers [`MeldPage::close`] and, if the page agrees
/// (returns [`gtk::ResponseType::Ok`]), removes the tab from the notebook.
fn create_closeable_tab_label(
    text: &str,
    notebook: &gtk::Notebook,
    pages: &Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
) -> TabLabel {
    let label = TabLabel::new(text);
    wire_tab_label_close(&label, notebook, pages);
    label
}

/// Build a tab label for a comparison, falling back to a static translated
/// label when the paths cannot be formatted usefully.
fn create_comparison_tab_label(
    gfiles: &[gio::File],
    kind: ComparisonKind,
    fallback_text: &str,
    notebook: &gtk::Notebook,
    pages: &Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
) -> TabLabel {
    let paths: Vec<PathBuf> = gfiles.iter().filter_map(|file| file.path()).collect();
    let label = match format_comparison_title(&paths, kind) {
        Some(formatted) => {
            let label = TabLabel::new_dynamic(&formatted.title);
            let icon = match formatted.kind {
                ComparisonKind::Directory => "folder-symbolic",
                ComparisonKind::File | ComparisonKind::Merge => "text-x-generic-symbolic",
            };
            label.set_icon_name(Some(icon));
            label.set_tooltip(Some(&formatted.tooltip));
            label
        }
        None => TabLabel::new_dynamic(fallback_text),
    };
    wire_tab_label_close(&label, notebook, pages);
    label
}

fn wire_tab_label_close(
    label: &TabLabel,
    notebook: &gtk::Notebook,
    pages: &Rc<RefCell<Vec<Rc<dyn MeldPage>>>>,
) {
    let nb = notebook.clone();
    let p = Rc::clone(pages);
    let label_widget = label.widget.clone();

    label.connect_close(move || {
        // Find the page by matching our tab label widget against
        // each page's tab label.  `page_num()` looks up by child
        // widget, not by tab widget, so we iterate instead.
        let n = nb.n_pages() as i32;
        for i in 0..n {
            if let Some(child) = nb.nth_page(Some(i as u32)) {
                if let Some(tab) = nb.tab_label(&child) {
                    if tab == label_widget {
                        let resp = p
                            .borrow()
                            .get(i as usize)
                            .map(|pg| pg.close())
                            .unwrap_or(gtk::ResponseType::Cancel);
                        if resp == gtk::ResponseType::Ok {
                            p.borrow_mut().remove(i as usize);
                            nb.remove_page(Some(i as u32));
                        }
                        break;
                    }
                }
            }
        }
    });
}

/// Save a comparison to the recent history.
fn save_recent_comparison(comparison_type: RecentType, paths: &[String]) {
    if paths.is_empty() {
        return;
    }
    if let Ok(mut mgr) = crate::config::recent::RecentManager::load() {
        mgr.add(crate::config::recent::RecentEntry {
            comparison_type,
            paths: paths.to_vec(),
            label: None,
        });
        if let Err(e) = mgr.save() {
            log::warn!("Failed to save recent comparisons: {e}");
        } else {
            log::info!("Saved recent comparison: {paths:?}");
        }
    } else {
        log::warn!("Failed to load recent manager");
    }
}

/// Build the complete gear menu matching `menus.ui` from the original Meld.
fn build_gear_menu() -> gio::Menu {
    let menu = gio::Menu::new();

    // File section
    let file_section = gio::Menu::new();
    file_section.append(Some(&tr!("Save As…")), Some("view.save-as"));
    file_section.append(Some(&tr!("Save A_ll")), Some("view.save-all"));
    file_section.append(Some(&tr!("Revert Files…")), Some("view.revert"));
    file_section.append(Some(&tr!("_Open Externally")), Some("view.open-external"));
    menu.append_section(None, &file_section);

    // Refresh section
    let refresh_section = gio::Menu::new();
    refresh_section.append(Some(&tr!("Refresh Comparison")), Some("view.refresh"));
    menu.append_section(None, &refresh_section);

    // Find section
    let find_section = gio::Menu::new();
    find_section.append(Some(&tr!("_Find…")), Some("view.find"));
    find_section.append(Some(&tr!("_Replace…")), Some("view.find-replace"));
    menu.append_section(None, &find_section);

    // View submenu with sections matching the original menus.ui
    let view_sub = gio::Menu::new();
    let view_section = gio::Menu::new();
    view_section.append(Some(&tr!("Fullscreen")), Some("win.fullscreen"));
    view_section.append(Some(&tr!("Overview Map")), Some("view.show-overview-map"));
    view_section.append(
        Some(&tr!("Version Control Console")),
        Some("view.vc-console-visible"),
    );
    view_section.append(Some(&tr!("Lock Scrolling")), Some("view.lock-scrolling"));
    view_sub.append_section(None, &view_section);
    let swap_section = gio::Menu::new();
    swap_section.append(
        Some(&tr!("Swap Left and Right Panes")),
        Some("view.swap-2-panes"),
    );
    view_sub.append_section(None, &swap_section);
    menu.append_submenu(Some(&tr!("_View")), &view_sub);

    // Comparison submenu with sections matching the original menus.ui
    let cmp_sub = gio::Menu::new();
    cmp_sub.append(Some(&tr!("_Stop")), Some("win.stop"));
    let merge_section = gio::Menu::new();
    merge_section.append(
        Some(&tr!("Merge All from _Left")),
        Some("view.merge-all-left"),
    );
    merge_section.append(
        Some(&tr!("Merge All from _Right")),
        Some("view.merge-all-right"),
    );
    merge_section.append(Some(&tr!("Merge _All")), Some("view.merge-all"));
    cmp_sub.append_section(None, &merge_section);
    let tool_section = gio::Menu::new();
    tool_section.append(
        Some(&tr!("Format as _Patch…")),
        Some("view.format-as-patch"),
    );
    cmp_sub.append_section(None, &tool_section);
    menu.append_submenu(Some(&tr!("_Comparison")), &cmp_sub);

    // Application section
    let app_section = gio::Menu::new();
    app_section.append(Some(&tr!("_Preferences")), Some("win.preferences"));
    app_section.append(
        Some(&tr!("Keyboard Shortcuts")),
        Some("win.show-help-overlay"),
    );
    app_section.append(Some(&tr!("_Help")), Some("app.help"));
    // Brand name with a mnemonic (like the other menu items); intentionally left
    // untranslated, since no msgid exists and translating it would rename the
    // application.
    app_section.append(Some("_About Meld-rs"), Some("app.about"));
    menu.append_section(None, &app_section);

    menu
}
