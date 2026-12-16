//! Application settings matching all keys from the original Meld gschema.
//!
//! Covers `org.gnome.meld` (33 keys) and `org.gnome.meld.WindowState` (3 keys).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Parse error: {0}")]
    Parse(#[from] serde_json::Error),
}

/// A single filter entry with a user-visible name, enabled state, and pattern.
///
/// Matches the `(name, enabled, pattern)` tuple format from the original
/// Meld GSchema (`a(sbs)` GVariant type).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FilterEntry {
    /// Human-readable label shown in the preferences UI.
    pub name: String,
    /// Whether this filter is currently active.
    pub enabled: bool,
    /// The glob or regex pattern for matching files/text.
    pub pattern: String,
    /// If true, the pattern is a shell glob; if false, it's a regex.
    #[serde(default)]
    pub is_shell: bool,
}

/// One appearance's worth of diff colours (the light or the dark variant).
///
/// The stored colours are the three state *base* colours — `new`
/// (inserted/deleted chunks, new files), `modified` (replaced chunks,
/// modified files) and `missing` (conflict chunks, missing files) —
/// plus the independent `inline` highlight colour.  Every other
/// concrete highlight colour (chunk fill, chunk edge, the
/// state-tinted inline tags, directory-row text) is *derived* from
/// these once, when the theme is installed (see `set_diff_theme` in
/// `crate::ui::style` and `crate::utils::color`), using the contrast
/// settings on [`MeldSettings`], and precomputed per appearance so
/// draw callbacks never re-derive them.  Keeping the stored model to
/// bases means there is exactly one place where each hue is defined,
/// and the derived colours automatically respect the light and dark
/// appearances.
///
/// Colours are stored as `#rrggbb` strings so the file stays hand-editable;
/// invalid values fall back to the Meld palette when used (see
/// `crate::ui::style`).  The field defaults exist for hand-edited or
/// partially migrated files.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiffColorPalette {
    /// Base colour for new/inserted content (green in the presets).
    #[serde(default = "default_new_color")]
    pub new_color: String,
    /// Base colour for modified/replaced content (blue in the presets).
    #[serde(default = "default_modified_color")]
    pub modified_color: String,
    /// Base colour for missing/conflict content (red in the presets).
    #[serde(default = "default_missing_color")]
    pub missing_color: String,
    /// Colour of the inline-change highlight itself (the generic and
    /// replace inline tags).  Unlike the three state colours above this
    /// one is used as-is rather than as a derivation base, and it is
    /// deliberately independent of `modified`: a preset's inline hue
    /// (traditionally a blue) need not follow the modified hue.
    /// Insert/delete inline tags blend their state's derived edge over
    /// this colour (see `crate::ui::style`).
    #[serde(default = "default_inline_color")]
    pub inline_color: String,
    /// White-overlay alpha (0.0..=1.0) marking the current chunk.
    #[serde(default = "default_current_chunk_alpha")]
    pub current_chunk_alpha: f64,
}

fn default_current_chunk_alpha() -> f64 {
    MELD_LIGHT_SPEC.current_chunk_alpha
}
fn default_new_color() -> String {
    MELD_LIGHT_SPEC.new_color.to_string()
}
fn default_modified_color() -> String {
    MELD_LIGHT_SPEC.modified_color.to_string()
}
fn default_missing_color() -> String {
    MELD_LIGHT_SPEC.missing_color.to_string()
}
fn default_inline_color() -> String {
    MELD_LIGHT_SPEC.inline_color.to_string()
}

/// Colour keys understood by [`DiffColorPalette::get_color`] /
/// [`DiffColorPalette::set_color`], in preferences-dialog order.
pub const DIFF_COLOR_KEYS: &[&str] = &["new", "modified", "missing", "inline"];

impl DiffColorPalette {
    /// The classic Meld light palette (`meld-base` colours).
    pub fn meld_light() -> Self {
        MELD_LIGHT_SPEC.to_palette()
    }

    /// The classic Meld dark palette (`meld-dark` colours).
    pub fn meld_dark() -> Self {
        MELD_DARK_SPEC.to_palette()
    }

    /// Colour value for `key` (one of [`DIFF_COLOR_KEYS`]), if recognised.
    pub fn get_color(&self, key: &str) -> Option<&str> {
        match key {
            "new" => Some(&self.new_color),
            "modified" => Some(&self.modified_color),
            "missing" => Some(&self.missing_color),
            "inline" => Some(&self.inline_color),
            _ => None,
        }
    }

    /// Set the colour for `key`; returns false for an unrecognised key.
    pub fn set_color(&mut self, key: &str, hex: String) -> bool {
        let field = match key {
            "new" => &mut self.new_color,
            "modified" => &mut self.modified_color,
            "missing" => &mut self.missing_color,
            "inline" => &mut self.inline_color,
            _ => return false,
        };
        *field = hex;
        true
    }

    /// `current_chunk_alpha`, clamped to `0.0..=1.0` (NaN counts as 0.0).
    pub fn current_chunk_alpha_clamped(&self) -> f64 {
        if self.current_chunk_alpha.is_finite() {
            self.current_chunk_alpha.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

impl Default for DiffColorPalette {
    /// Defaults to the Meld light palette.
    fn default() -> Self {
        Self::meld_light()
    }
}

/// A palette as static strings, for `const` preset definitions.
#[derive(Debug, Clone, Copy)]
pub struct DiffColorPaletteSpec {
    pub new_color: &'static str,
    pub modified_color: &'static str,
    pub missing_color: &'static str,
    pub inline_color: &'static str,
    pub current_chunk_alpha: f64,
}

impl DiffColorPaletteSpec {
    fn to_palette(self) -> DiffColorPalette {
        DiffColorPalette {
            new_color: self.new_color.to_string(),
            modified_color: self.modified_color.to_string(),
            missing_color: self.missing_color.to_string(),
            inline_color: self.inline_color.to_string(),
            current_chunk_alpha: self.current_chunk_alpha,
        }
    }
}

/// The Meld preset's base colours, solved so the colours *derived*
/// from them reproduce the classic (pre-settings) meld-base/meld-dark
/// palette for existing users: the fills `#d0ffa3` / `#bdddff` /
/// `#ffa5a3` (light) and `#123806` / `#003266` / `#7a2a28` (dark) land
/// within a few units per channel (dark fills within 22 of the classic
/// values, limited by the window-background floor in the blend and by
/// the dark-fill luminance cap in `fill_from_base`), and the
/// current-chunk alphas are the classic 0.5 / 0.06.  Edges, directory
/// text and the differentiated inline tags remain *derived* from the
/// bases at the configured contrasts, so they are close to — not
/// hex-identical with — the classic line/dir colours (which were
/// independent per role).  `meld_preset_reproduces_classic_palette`
/// in `utils::color` pins the fills and alphas.
const MELD_LIGHT_SPEC: DiffColorPaletteSpec = DiffColorPaletteSpec {
    new_color: "#77ff00",
    modified_color: "#3b9fff",
    missing_color: "#ff0000",
    inline_color: "#8ac2ff",
    current_chunk_alpha: 0.5,
};

const MELD_DARK_SPEC: DiffColorPaletteSpec = DiffColorPaletteSpec {
    new_color: "#005600",
    modified_color: "#0047c9",
    missing_color: "#fb332e",
    inline_color: "#24527e",
    current_chunk_alpha: 0.06,
};

/// A built-in diff-colour theme: a light/dark palette pair following the
/// Interface Style setting.
#[derive(Debug, Clone, Copy)]
pub struct DiffColorPresetSpec {
    /// Stable settings id (`"meld"`, `"github"`, …).
    pub id: &'static str,
    /// User-visible name (stored untranslated; callers translate).
    pub name: &'static str,
    pub light: DiffColorPaletteSpec,
    pub dark: DiffColorPaletteSpec,
}

/// Built-in diff-colour themes.  Selecting one snapshots its palettes
/// into the custom slots, so tweaking a colour afterwards (which marks
/// the theme `"custom"`) starts from the selected preset.
pub const DIFF_COLOR_PRESETS: &[DiffColorPresetSpec] = &[
    DiffColorPresetSpec {
        id: "meld",
        name: "Meld",
        light: MELD_LIGHT_SPEC,
        dark: MELD_DARK_SPEC,
    },
    DiffColorPresetSpec {
        id: "github",
        name: "GitHub",
        light: DiffColorPaletteSpec {
            new_color: "#1a7f37",
            modified_color: "#0969da",
            missing_color: "#d1242f",
            inline_color: "#a5d6ff",
            current_chunk_alpha: 0.35,
        },
        dark: DiffColorPaletteSpec {
            new_color: "#3fb950",
            modified_color: "#58a6ff",
            missing_color: "#f85149",
            inline_color: "#214a7a",
            current_chunk_alpha: 0.1,
        },
    },
    DiffColorPresetSpec {
        id: "solarized",
        name: "Solarized",
        light: DiffColorPaletteSpec {
            new_color: "#859900",
            modified_color: "#268bd2",
            missing_color: "#dc322f",
            inline_color: "#b9d7ea",
            current_chunk_alpha: 0.35,
        },
        dark: DiffColorPaletteSpec {
            new_color: "#a8bd3a",
            modified_color: "#4aa3df",
            missing_color: "#e05a4f",
            inline_color: "#16405e",
            current_chunk_alpha: 0.1,
        },
    },
    DiffColorPresetSpec {
        id: "high-contrast",
        name: "High Contrast",
        light: DiffColorPaletteSpec {
            new_color: "#066a00",
            modified_color: "#0033cc",
            missing_color: "#cc0000",
            inline_color: "#66a3ff",
            current_chunk_alpha: 0.3,
        },
        dark: DiffColorPaletteSpec {
            new_color: "#4ade80",
            modified_color: "#60a5fa",
            missing_color: "#f87171",
            inline_color: "#1d4ed8",
            current_chunk_alpha: 0.14,
        },
    },
];

/// Look up a built-in preset by id (`"custom"` is not a preset).
pub fn diff_color_preset(id: &str) -> Option<&'static DiffColorPresetSpec> {
    DIFF_COLOR_PRESETS.iter().find(|preset| preset.id == id)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeldSettings {
    // GtkSettings overrides
    /// Legacy key from older meld-rs versions.  On load it is migrated into
    /// `style_variant` (see `MeldSettings::load`); it is no longer serialised.
    #[serde(default, skip_serializing)]
    pub prefer_dark_theme: bool,
    /// Colour scheme override: `"default"`, `"force-light"`, or `"force-dark"`.
    #[serde(default = "default_style_variant")]
    pub style_variant: String,

    // File loading
    #[serde(default)]
    pub detect_encodings: Vec<String>,

    // Editor properties
    #[serde(default = "default_indent_width")]
    pub indent_width: i32,
    #[serde(default)]
    pub insert_spaces_instead_of_tabs: bool,
    #[serde(default)]
    pub show_line_numbers: bool,
    #[serde(default)]
    pub highlight_syntax: bool,
    #[serde(default = "default_style_scheme")]
    pub style_scheme: String,
    /// Diff colour theme: a preset id from [`DIFF_COLOR_PRESETS`]
    /// (`"meld"` by default) or `"custom"` when the user tweaked
    /// individual colours (see `diff_colors_light` / `diff_colors_dark`).
    #[serde(default = "default_diff_color_theme")]
    pub diff_color_theme: String,
    /// Customisable diff colours for the light appearance.  Holds a
    /// snapshot of the selected preset, edited in place once the theme
    /// becomes `"custom"`.
    #[serde(default = "default_diff_colors_light")]
    pub diff_colors_light: DiffColorPalette,
    /// Customisable diff colours for the dark appearance.
    #[serde(default = "default_diff_colors_dark")]
    pub diff_colors_dark: DiffColorPalette,
    /// WCAG contrast ratio (1.0–3.0) every chunk edge is derived to
    /// against its fill.  Deliberately low by default: edges are
    /// decoration, so they stay subtle while the fills carry the
    /// meaning.  Global (not per-appearance) because a contrast ratio
    /// is appearance-independent — the derivation adapts to each
    /// appearance's background.
    #[serde(default = "default_diff_edge_contrast")]
    pub diff_edge_contrast: f64,
    /// WCAG contrast ratio (1.0–7.0) directory-row text colours are
    /// derived to against the window background.  Defaults to the WCAG
    /// AA text threshold (4.5:1), independently of the edge contrast,
    /// so directory text stays legible even with very subtle edges.
    #[serde(default = "default_diff_directory_contrast")]
    pub diff_directory_contrast: f64,
    #[serde(default)]
    pub enable_space_drawer: bool,
    #[serde(default)]
    pub wrap_mode: String,
    #[serde(default)]
    pub highlight_current_line: bool,
    #[serde(default = "default_true")]
    pub use_system_font: bool,
    #[serde(default = "default_custom_font")]
    pub custom_font: String,

    // Overview map
    #[serde(default = "default_true")]
    pub show_overview_map: bool,
    #[serde(default = "default_map_style")]
    pub overview_map_style: String,

    // File comparison
    #[serde(default)]
    pub ignore_blank_lines: bool,

    // Diff visualization
    #[serde(default = "default_true")]
    pub show_connectors: bool,
    #[serde(default = "default_inline_mode")]
    pub inline_diff_mode: String,
    #[serde(default = "default_similarity_threshold")]
    pub similarity_threshold: f64,

    // External helpers
    #[serde(default = "default_true")]
    pub use_system_editor: bool,
    #[serde(default)]
    pub custom_editor_command: String,

    // Folder comparison
    #[serde(default = "default_folder_columns")]
    pub folder_columns: Vec<(String, bool)>,
    #[serde(default)]
    pub folder_ignore_symlinks: bool,
    #[serde(default)]
    pub folder_shallow_comparison: bool,
    #[serde(default = "default_time_resolution")]
    pub folder_time_resolution: i32,
    #[serde(default = "default_true")]
    pub folder_filter_text: bool,
    #[serde(default = "default_folder_status_filters")]
    pub folder_status_filters: Vec<String>,

    // VC properties
    #[serde(default)]
    pub vc_console_visible: bool,
    #[serde(default = "default_console_pane")]
    pub vc_console_pane_position: i32,
    #[serde(default)]
    pub vc_left_is_local: bool,
    #[serde(default = "default_merge_order")]
    pub vc_merge_file_order: String,
    #[serde(default = "default_true")]
    pub vc_show_commit_margin: bool,
    #[serde(default = "default_commit_margin")]
    pub vc_commit_margin: i32,
    #[serde(default)]
    pub vc_break_commit_message: bool,
    #[serde(default = "default_vc_status_filters")]
    pub vc_status_filters: Vec<String>,

    // Filters (predefined named filters with enabled state)
    #[serde(default = "default_filename_filters")]
    pub filename_filters: Vec<FilterEntry>,
    #[serde(default = "default_text_filters")]
    pub text_filters: Vec<FilterEntry>,

    // Window state
    #[serde(default = "default_neg1")]
    pub window_width: i32,
    #[serde(default = "default_neg1")]
    pub window_height: i32,
    #[serde(default)]
    pub window_is_maximized: bool,
}

fn default_indent_width() -> i32 {
    8
}
fn default_style_variant() -> String {
    "default".into()
}
fn default_style_scheme() -> String {
    "classic".into()
}
fn default_diff_color_theme() -> String {
    "meld".into()
}
fn default_diff_colors_light() -> DiffColorPalette {
    DiffColorPalette::meld_light()
}
fn default_diff_colors_dark() -> DiffColorPalette {
    DiffColorPalette::meld_dark()
}
fn default_diff_edge_contrast() -> f64 {
    1.5
}
fn default_diff_directory_contrast() -> f64 {
    4.5
}
fn default_true() -> bool {
    true
}
fn default_custom_font() -> String {
    "monospace, 14".into()
}
fn default_map_style() -> String {
    "chunkmap".into()
}
fn default_folder_columns() -> Vec<(String, bool)> {
    vec![
        ("size".into(), true),
        ("modification time".into(), true),
        ("permissions".into(), false),
    ]
}
fn default_time_resolution() -> i32 {
    100
}
fn default_folder_status_filters() -> Vec<String> {
    vec!["normal".into(), "modified".into(), "new".into()]
}
fn default_console_pane() -> i32 {
    300
}
fn default_merge_order() -> String {
    "remote-merge-local".into()
}
fn default_commit_margin() -> i32 {
    72
}
fn default_vc_status_filters() -> Vec<String> {
    vec!["flatten".into(), "modified".into()]
}
fn default_filename_filters() -> Vec<FilterEntry> {
    vec![
        FilterEntry {
            name: "Backups".into(),
            enabled: true,
            pattern: "#*# .#* ~* *~ *.{orig,bak,swp}".into(),
            is_shell: true,
        },
        FilterEntry {
            name: "OS-Specific Metadata".into(),
            enabled: true,
            pattern: ".DS_Store ._* .Spotlight-V100 .Trashes Thumbs.db Desktop.ini".into(),
            is_shell: true,
        },
        FilterEntry {
            name: "Version Control".into(),
            enabled: true,
            pattern: ".git .svn .hg CVS".into(),
            is_shell: true,
        },
        FilterEntry {
            name: "Binaries".into(),
            enabled: true,
            pattern: "*.{pyc,a,obj,o,so,la,lib,dll,exe}".into(),
            is_shell: true,
        },
        FilterEntry {
            name: "Media".into(),
            enabled: false,
            pattern: "*.{jpg,jpeg,gif,png,bmp,tif,tiff,wav,mp3,ogg,avi,mp4,mov,psd,xcf}".into(),
            is_shell: true,
        },
    ]
}
fn default_text_filters() -> Vec<FilterEntry> {
    vec![
        FilterEntry {
            name: "CVS/SVN Keywords".into(),
            enabled: false,
            pattern: r"\$\w+(:[^\n$]+)?\$".into(),
            is_shell: false,
        },
        FilterEntry {
            name: "C++ Comment".into(),
            enabled: false,
            pattern: "//.*".into(),
            is_shell: false,
        },
        FilterEntry {
            name: "C Comment".into(),
            enabled: false,
            pattern: r"/\*.*?\*/".into(),
            is_shell: false,
        },
        FilterEntry {
            name: "All Whitespace".into(),
            enabled: false,
            pattern: r"[ \t\r\f\v]*".into(),
            is_shell: false,
        },
        FilterEntry {
            name: "Leading Whitespace".into(),
            enabled: false,
            pattern: r"^[ \t\r\f\v]*".into(),
            is_shell: false,
        },
        FilterEntry {
            name: "Trailing Whitespace".into(),
            enabled: false,
            pattern: r"[ \t\r\f\v]*$".into(),
            is_shell: false,
        },
        FilterEntry {
            name: "Script Comment".into(),
            enabled: false,
            pattern: "#.*".into(),
            is_shell: false,
        },
    ]
}
fn default_neg1() -> i32 {
    -1
}

fn default_inline_mode() -> String {
    "characters".into()
}

fn default_similarity_threshold() -> f64 {
    0.6
}

impl Default for MeldSettings {
    fn default() -> Self {
        Self {
            prefer_dark_theme: false,
            style_variant: "default".into(),
            detect_encodings: Vec::new(),
            indent_width: 8,
            insert_spaces_instead_of_tabs: false,
            show_line_numbers: false,
            highlight_syntax: false,
            style_scheme: "classic".into(),
            diff_color_theme: "meld".into(),
            diff_colors_light: DiffColorPalette::meld_light(),
            diff_colors_dark: DiffColorPalette::meld_dark(),
            diff_edge_contrast: default_diff_edge_contrast(),
            diff_directory_contrast: default_diff_directory_contrast(),
            enable_space_drawer: false,
            wrap_mode: "none".into(),
            highlight_current_line: false,
            use_system_font: true,
            custom_font: "monospace, 14".into(),
            show_overview_map: true,
            overview_map_style: "chunkmap".into(),
            ignore_blank_lines: false,
            show_connectors: true,
            inline_diff_mode: "tokens".into(),
            similarity_threshold: 0.6,
            use_system_editor: true,
            custom_editor_command: String::new(),
            folder_columns: default_folder_columns(),
            folder_ignore_symlinks: false,
            folder_shallow_comparison: false,
            folder_time_resolution: 100,
            folder_filter_text: true,
            folder_status_filters: default_folder_status_filters(),
            vc_console_visible: false,
            vc_console_pane_position: 300,
            vc_left_is_local: false,
            vc_merge_file_order: "remote-merge-local".into(),
            vc_show_commit_margin: true,
            vc_commit_margin: 72,
            vc_break_commit_message: false,
            vc_status_filters: default_vc_status_filters(),
            filename_filters: default_filename_filters(),
            text_filters: default_text_filters(),
            window_width: -1,
            window_height: -1,
            window_is_maximized: false,
        }
    }
}

/// Result of resolving pane order from VC settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneOrder {
    /// 2-pane: left = local (working copy), right = remote (repository)
    LocalRemote,
    /// 2-pane: left = remote (repository), right = local (working copy)
    RemoteLocal,
    /// 3-pane: local, merge, remote
    LocalMergeRemote,
    /// 3-pane: remote, merge, local
    RemoteMergeLocal,
}

/// Migrate a settings file written with the former per-role colour
/// model (`insert_fill`/`insert_line`/… plus `inline`) to the
/// base-colour model: each state's former saturated *line* colour
/// becomes its base colour, since those were the hues every derived
/// colour came from, and the former `inline` colour carries over
/// unchanged.  Files already in the new format (or without diff
/// colours at all) are left untouched.
fn migrate_diff_colors(value: &mut serde_json::Value) {
    fn retitle(palette: &mut serde_json::Map<String, serde_json::Value>, from: &str, to: &str) {
        if let Some(v) = palette.remove(from) {
            palette.insert(to.to_string(), v);
        }
    }
    let Some(root) = value.as_object_mut() else {
        return;
    };
    for slot in ["diff_colors_light", "diff_colors_dark"] {
        let Some(palette) = root
            .get_mut(slot)
            .and_then(serde_json::Value::as_object_mut)
        else {
            continue;
        };
        if !palette.contains_key("insert_line") {
            continue;
        }
        retitle(palette, "insert_line", "new_color");
        retitle(palette, "replace_line", "modified_color");
        retitle(palette, "conflict_line", "missing_color");
        retitle(palette, "inline", "inline_color");
        for old in ["insert_fill", "replace_fill", "conflict_fill"] {
            palette.remove(old);
        }
    }
}

/// The diff-colour settings stored in a Save/Load file: the same JSON
/// field names (and shape) as those keys in the settings file
/// (`settings.json`), so a saved file is an excerpt of it — and a full
/// settings file can be loaded the same way (unknown keys are ignored).
/// Missing keys fall back to the Meld palettes and the default
/// contrasts.  The file stores concrete palettes (the *resolved*
/// colours at export time), not a preset id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiffColorsFile {
    #[serde(default = "default_diff_colors_light")]
    pub diff_colors_light: DiffColorPalette,
    #[serde(default = "default_diff_colors_dark")]
    pub diff_colors_dark: DiffColorPalette,
    #[serde(default = "default_diff_edge_contrast")]
    pub diff_edge_contrast: f64,
    #[serde(default = "default_diff_directory_contrast")]
    pub diff_directory_contrast: f64,
}

impl MeldSettings {
    /// Resolve the 2-pane order for VC file comparisons.
    ///
    /// Matches the original Meld `left_is_local` behaviour:
    /// - `true`  → left = local, right = remote
    /// - `false` (default) → left = remote, right = local
    pub fn resolve_two_pane_order(&self) -> PaneOrder {
        if self.vc_left_is_local {
            PaneOrder::LocalRemote
        } else {
            PaneOrder::RemoteLocal
        }
    }

    /// Resolve the 3-pane order for VC merge/conflict comparisons.
    ///
    /// Matches the original Meld `vc-merge-file-order` behaviour:
    /// - `"local-merge-remote"` → local, merge, remote
    /// - `"remote-merge-local"` (default) → remote, merge, local
    pub fn resolve_merge_order(&self) -> PaneOrder {
        match self.vc_merge_file_order.as_str() {
            "local-merge-remote" => PaneOrder::LocalMergeRemote,
            _ => PaneOrder::RemoteMergeLocal,
        }
    }

    /// The diff colours to actually use for the given appearance: the
    /// custom palettes when the theme is `"custom"`, otherwise the
    /// selected preset's light/dark variant.  An unknown theme id falls
    /// back to the Meld preset.
    pub fn resolved_diff_colors(&self, dark: bool) -> DiffColorPalette {
        if self.diff_color_theme == "custom" {
            return if dark {
                self.diff_colors_dark.clone()
            } else {
                self.diff_colors_light.clone()
            };
        }
        let preset = diff_color_preset(&self.diff_color_theme)
            .unwrap_or_else(|| diff_color_preset("meld").expect("meld preset exists"));
        (if dark { &preset.dark } else { &preset.light }).to_palette()
    }

    /// Select a diff colour theme by preset id, snapshotting the preset's
    /// palettes into the custom slots so later tweaks start from it.
    /// `"custom"` keeps the current custom palettes as-is; unknown ids
    /// are ignored.
    pub fn set_diff_color_theme(&mut self, id: &str) {
        if id == "custom" {
            self.diff_color_theme = "custom".to_string();
            return;
        }
        if let Some(preset) = diff_color_preset(id) {
            self.diff_color_theme = preset.id.to_string();
            self.diff_colors_light = preset.light.to_palette();
            self.diff_colors_dark = preset.dark.to_palette();
        }
    }

    /// Snapshot the currently selected preset (if any) into the custom
    /// slots, in preparation for switching the theme to `"custom"`.
    fn snapshot_preset_into_custom(&mut self) {
        if self.diff_color_theme != "custom" {
            if let Some(preset) = diff_color_preset(&self.diff_color_theme) {
                self.diff_colors_light = preset.light.to_palette();
                self.diff_colors_dark = preset.dark.to_palette();
            }
        }
    }

    /// Tune one colour of one appearance's palette.  Switching away from
    /// a preset marks the theme `"custom"`, preserving the preset's
    /// palettes for both appearances.  Unknown colour keys are ignored.
    pub fn customize_diff_color(&mut self, dark: bool, key: &str, hex: String) {
        if !DIFF_COLOR_KEYS.contains(&key) {
            return;
        }
        self.snapshot_preset_into_custom();
        let palette = if dark {
            &mut self.diff_colors_dark
        } else {
            &mut self.diff_colors_light
        };
        palette.set_color(key, hex);
        self.diff_color_theme = "custom".to_string();
    }

    /// Tune the current-chunk highlight alpha of one appearance; like
    /// [`Self::customize_diff_color`], this marks the theme `"custom"`.
    pub fn customize_current_chunk_alpha(&mut self, dark: bool, alpha: f64) {
        self.snapshot_preset_into_custom();
        let palette = if dark {
            &mut self.diff_colors_dark
        } else {
            &mut self.diff_colors_light
        };
        palette.current_chunk_alpha = alpha.clamp(0.0, 1.0);
        self.diff_color_theme = "custom".to_string();
    }

    /// Edge contrast clamped to `1.0..=3.0` (NaN counts as the default).
    pub fn diff_edge_contrast_clamped(&self) -> f64 {
        if self.diff_edge_contrast.is_finite() {
            self.diff_edge_contrast.clamp(1.0, 3.0)
        } else {
            default_diff_edge_contrast()
        }
    }

    /// Directory-text contrast clamped to `1.0..=7.0` (NaN counts as
    /// the default).
    pub fn diff_directory_contrast_clamped(&self) -> f64 {
        if self.diff_directory_contrast.is_finite() {
            self.diff_directory_contrast.clamp(1.0, 7.0)
        } else {
            default_diff_directory_contrast()
        }
    }

    /// Set the edge contrast (clamped).  Unlike colour tweaks this does
    /// not mark the theme `"custom"`: the contrasts are independent
    /// preferences, not part of any preset.
    pub fn set_diff_edge_contrast(&mut self, contrast: f64) {
        self.diff_edge_contrast = if contrast.is_finite() {
            contrast.clamp(1.0, 3.0)
        } else {
            default_diff_edge_contrast()
        };
    }

    /// Set the directory-text contrast (clamped); see
    /// [`Self::set_diff_edge_contrast`].
    pub fn set_diff_directory_contrast(&mut self, contrast: f64) {
        self.diff_directory_contrast = if contrast.is_finite() {
            contrast.clamp(1.0, 7.0)
        } else {
            default_diff_directory_contrast()
        };
    }

    /// Snapshot the currently effective diff colours (both appearances
    /// resolved, contrasts clamped) for saving to a file with
    /// [`DiffColorsFile`].  Switching presets overwrites the custom
    /// slots, so this is the way to keep a custom theme around.
    pub fn export_diff_colors(&self) -> DiffColorsFile {
        DiffColorsFile {
            diff_colors_light: self.resolved_diff_colors(false),
            diff_colors_dark: self.resolved_diff_colors(true),
            diff_edge_contrast: self.diff_edge_contrast_clamped(),
            diff_directory_contrast: self.diff_directory_contrast_clamped(),
        }
    }

    /// Install colours previously exported with [`Self::export_diff_colors`].
    /// The palettes become the custom theme (whatever preset they were
    /// exported from); the contrasts are clamped like the setters.
    pub fn import_diff_colors(&mut self, file: DiffColorsFile) {
        self.diff_colors_light = file.diff_colors_light;
        self.diff_colors_dark = file.diff_colors_dark;
        self.diff_color_theme = "custom".to_string();
        self.set_diff_edge_contrast(file.diff_edge_contrast);
        self.set_diff_directory_contrast(file.diff_directory_contrast);
    }

    /// Serialise the effective diff colours as pretty JSON (the same
    /// format as the settings file), for [`Self::load_diff_colors_from_json`].
    pub fn diff_colors_to_json(&self) -> Result<String, SettingsError> {
        Ok(serde_json::to_string_pretty(&self.export_diff_colors())?)
    }

    /// Load diff colours from JSON in the settings format (see
    /// [`DiffColorsFile`]).  The text is parsed completely before
    /// anything is applied, so a malformed file leaves the current
    /// colours untouched and returns the parse error.
    pub fn load_diff_colors_from_json(&mut self, json: &str) -> Result<(), SettingsError> {
        let file: DiffColorsFile = serde_json::from_str(json)?;
        self.import_diff_colors(file);
        Ok(())
    }

    /// Return only the enabled filename filter patterns as a `Vec<String>`.
    ///
    /// This is a convenience method for code that only needs the active
    /// patterns (e.g., the diff engine).
    pub fn active_filename_filters(&self) -> Vec<&str> {
        self.filename_filters
            .iter()
            .filter(|f| f.enabled)
            .map(|f| f.pattern.as_str())
            .collect()
    }

    /// Return only the enabled text filter patterns as a `Vec<String>`.
    ///
    /// This is a convenience method for code that only needs the active
    /// patterns (e.g., the diff engine).
    pub fn active_text_filters(&self) -> Vec<&str> {
        self.text_filters
            .iter()
            .filter(|f| f.enabled)
            .map(|f| f.pattern.as_str())
            .collect()
    }

    /// Convert shell glob patterns to regex and return all active patterns
    /// in a form suitable for `regex::bytes::Regex::new()`.
    pub fn active_text_filter_regexes(&self) -> Vec<String> {
        self.text_filters
            .iter()
            .filter(|f| f.enabled)
            .map(|f| {
                if f.is_shell {
                    glob_to_regex(&f.pattern)
                } else {
                    f.pattern.clone()
                }
            })
            .collect()
    }

    pub fn load() -> Result<Self, SettingsError> {
        let path = settings_path()?;
        if path.exists() {
            let mut value: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path)?)?;
            migrate_diff_colors(&mut value);
            let mut settings: Self = serde_json::from_value(value)?;
            // Migrate the legacy boolean dark-theme key to `style_variant`
            // (older meld-rs versions stored `prefer_dark_theme`).
            if settings.prefer_dark_theme && settings.style_variant == "default" {
                settings.style_variant = "force-dark".into();
                let _ = settings.save();
            }
            Ok(settings)
        } else {
            Ok(Self::default())
        }
    }

    pub fn save(&self) -> Result<(), SettingsError> {
        let path = settings_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

fn settings_path() -> Result<PathBuf, SettingsError> {
    let config_dir = dirs::config_dir().unwrap_or_else(|| PathBuf::from(".config"));
    Ok(config_dir.join("meld-rs").join("settings.json"))
}

/// Convert a shell glob pattern to a regex pattern.
///
/// Handles `*` (any chars), `?` (single char), `{a,b}` (alternation),
/// and escapes special regex chars.
fn glob_to_regex(glob: &str) -> String {
    let mut regex = String::with_capacity(glob.len() * 2);
    regex.push('^');
    let chars: Vec<char> = glob.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => regex.push_str(".*"),
            '?' => regex.push('.'),
            '{' => {
                // Find matching close brace
                let mut depth = 1;
                let start = i + 1;
                while i + 1 < chars.len() {
                    i += 1;
                    match chars[i] {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                let inner: String = glob[start..i].chars().collect();
                let alts: Vec<&str> = inner.split(',').collect();
                regex.push('(');
                for (j, alt) in alts.iter().enumerate() {
                    if j > 0 {
                        regex.push('|');
                    }
                    regex.push_str(&regex::escape(alt));
                }
                regex.push(')');
            }
            c if is_regex_meta(c) => {
                regex.push('\\');
                regex.push(c);
            }
            c => regex.push(c),
        }
        i += 1;
    }
    regex.push('$');
    regex
}

fn is_regex_meta(c: char) -> bool {
    matches!(
        c,
        '.' | '+' | '(' | ')' | '[' | ']' | '^' | '$' | '|' | '\\'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_defaults_match_gschema() {
        let s = MeldSettings::default();
        assert_eq!(s.indent_width, 8);
        assert!(s.use_system_font);
        assert!(s.show_overview_map);
        assert_eq!(s.vc_commit_margin, 72);
        assert_eq!(s.folder_time_resolution, 100);
    }

    #[test]
    fn test_filename_filters_defaults() {
        let s = MeldSettings::default();
        assert_eq!(s.filename_filters.len(), 5);
        assert_eq!(s.filename_filters[0].name, "Backups");
        assert!(s.filename_filters[0].enabled);
        assert_eq!(s.filename_filters[4].name, "Media");
        assert!(!s.filename_filters[4].enabled);
    }

    #[test]
    fn test_text_filters_defaults() {
        let s = MeldSettings::default();
        assert_eq!(s.text_filters.len(), 7);
        assert_eq!(s.text_filters[0].name, "CVS/SVN Keywords");
        assert!(!s.text_filters[0].enabled);
        assert_eq!(s.text_filters[1].name, "C++ Comment");
        assert!(!s.text_filters[1].enabled);
    }

    #[test]
    fn test_active_filters_only_return_enabled() {
        let s = MeldSettings::default();
        // Only the first 4 filename filters are enabled by default
        let active = s.active_filename_filters();
        assert_eq!(active.len(), 4);
        // All text filters are disabled by default
        let active_text = s.active_text_filters();
        assert_eq!(active_text.len(), 0);
    }

    #[test]
    fn test_toggle_text_filter_updates_active_regexes() {
        let mut s = MeldSettings::default();
        s.text_filters[1].enabled = true;
        assert_eq!(s.active_text_filter_regexes(), vec!["//.*".to_string()]);

        s.text_filters[1].enabled = false;
        assert!(s.active_text_filter_regexes().is_empty());
    }

    #[test]
    fn test_diff_color_defaults_are_meld() {
        let s = MeldSettings::default();
        assert_eq!(s.diff_color_theme, "meld");
        assert_eq!(
            s.resolved_diff_colors(false),
            DiffColorPalette::meld_light()
        );
        assert_eq!(s.resolved_diff_colors(true), DiffColorPalette::meld_dark());
        // Old settings files without the new keys still load (serde defaults).
        let s2: MeldSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s2.diff_color_theme, "meld");
        assert_eq!(s2.diff_colors_dark, DiffColorPalette::meld_dark());
    }

    #[test]
    fn test_diff_color_preset_selection_snapshots_custom_slots() {
        let mut s = MeldSettings::default();
        s.set_diff_color_theme("github");
        assert_eq!(s.diff_color_theme, "github");
        let github = diff_color_preset("github").unwrap();
        assert_eq!(s.diff_colors_light, github.light.to_palette());
        assert_eq!(s.resolved_diff_colors(true), github.dark.to_palette());
        // Unknown ids are ignored; "custom" keeps palettes untouched.
        s.set_diff_color_theme("nope");
        assert_eq!(s.diff_color_theme, "github");
        s.set_diff_color_theme("custom");
        assert_eq!(s.diff_color_theme, "custom");
        assert_eq!(s.diff_colors_light, github.light.to_palette());
        // Unknown theme ids in the file fall back to Meld when resolved.
        s.diff_color_theme = "nope".into();
        assert_eq!(
            s.resolved_diff_colors(false),
            DiffColorPalette::meld_light()
        );
    }

    #[test]
    fn test_customizing_a_colour_switches_to_custom_preserving_preset() {
        let mut s = MeldSettings::default();
        s.set_diff_color_theme("solarized");
        s.customize_diff_color(false, "new", "#123456".into());
        assert_eq!(s.diff_color_theme, "custom");
        let solarized = diff_color_preset("solarized").unwrap();
        let mut expected_light = solarized.light.to_palette();
        expected_light.new_color = "#123456".into();
        assert_eq!(s.diff_colors_light, expected_light);
        // The dark variant keeps the untouched preset snapshot.
        assert_eq!(s.diff_colors_dark, solarized.dark.to_palette());
        assert_eq!(s.resolved_diff_colors(false), expected_light);
        // Unknown keys do not switch themes or mutate anything.
        let before = s.clone();
        s.customize_diff_color(true, "bogus", "#000000".into());
        assert_eq!(s.diff_color_theme, before.diff_color_theme);
        assert_eq!(s.diff_colors_dark, before.diff_colors_dark);
    }

    #[test]
    fn test_customizing_from_default_snapshots_meld() {
        let mut s = MeldSettings::default();
        s.customize_current_chunk_alpha(true, 0.25);
        assert_eq!(s.diff_color_theme, "custom");
        assert_eq!(s.diff_colors_light, DiffColorPalette::meld_light());
        assert_eq!(s.diff_colors_dark.current_chunk_alpha, 0.25);
    }

    #[test]
    fn test_all_preset_palettes_have_valid_hex_colours() {
        for preset in DIFF_COLOR_PRESETS {
            for palette in [preset.light.to_palette(), preset.dark.to_palette()] {
                for key in DIFF_COLOR_KEYS {
                    let hex = palette.get_color(key).unwrap();
                    assert!(
                        crate::utils::color::parse_hex_rgb(hex).is_some(),
                        "{key}={hex} in preset {} is not a hex colour",
                        preset.id
                    );
                }
                assert!((0.0..=1.0).contains(&palette.current_chunk_alpha));
            }
        }
    }

    #[test]
    fn test_diff_contrast_defaults_and_clamping() {
        let mut s = MeldSettings::default();
        assert_eq!(s.diff_edge_contrast_clamped(), 1.5);
        assert_eq!(s.diff_directory_contrast_clamped(), 4.5);
        // Old files without the keys load with the defaults.
        let s2: MeldSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s2.diff_edge_contrast_clamped(), 1.5);
        assert_eq!(s2.diff_directory_contrast_clamped(), 4.5);
        // Setters clamp to their documented ranges.
        s.set_diff_edge_contrast(99.0);
        assert_eq!(s.diff_edge_contrast_clamped(), 3.0);
        s.set_diff_edge_contrast(0.2);
        assert_eq!(s.diff_edge_contrast_clamped(), 1.0);
        s.set_diff_directory_contrast(42.0);
        assert_eq!(s.diff_directory_contrast_clamped(), 7.0);
        s.set_diff_directory_contrast(0.0);
        assert_eq!(s.diff_directory_contrast_clamped(), 1.0);
        // NaN falls back to the defaults.
        s.set_diff_edge_contrast(f64::NAN);
        assert_eq!(s.diff_edge_contrast_clamped(), 1.5);
        s.set_diff_directory_contrast(f64::NAN);
        assert_eq!(s.diff_directory_contrast_clamped(), 4.5);
        // Hand-edited out-of-range values clamp on read.
        s.diff_edge_contrast = 7.0;
        assert_eq!(s.diff_edge_contrast_clamped(), 3.0);
    }

    #[test]
    fn test_changing_contrast_does_not_mark_theme_custom() {
        let mut s = MeldSettings::default();
        s.set_diff_color_theme("github");
        s.set_diff_edge_contrast(2.0);
        s.set_diff_directory_contrast(6.0);
        assert_eq!(s.diff_color_theme, "github");
        // Contrasts survive preset switches untouched (they are not
        // part of the presets).
        s.set_diff_color_theme("solarized");
        assert_eq!(s.diff_edge_contrast_clamped(), 2.0);
        assert_eq!(s.diff_directory_contrast_clamped(), 6.0);
    }

    #[test]
    fn test_diff_colors_save_load_roundtrip() {
        // Customise both appearances and the contrasts, export as JSON
        // (the Save side), and load it into a fresh settings object
        // (the Load side): the effective colours must come back as a
        // custom theme, contrasts included.
        let mut s = MeldSettings::default();
        s.customize_diff_color(false, "new", "#102030".into());
        s.customize_diff_color(true, "missing", "#405060".into());
        s.customize_current_chunk_alpha(false, 0.7);
        s.set_diff_edge_contrast(2.0);
        s.set_diff_directory_contrast(6.0);
        let json = s.diff_colors_to_json().unwrap();

        let mut loaded = MeldSettings::default();
        loaded.load_diff_colors_from_json(&json).unwrap();
        assert_eq!(loaded.diff_color_theme, "custom");
        assert_eq!(
            loaded.resolved_diff_colors(false),
            s.resolved_diff_colors(false)
        );
        assert_eq!(
            loaded.resolved_diff_colors(true),
            s.resolved_diff_colors(true)
        );
        assert_eq!(loaded.diff_edge_contrast_clamped(), 2.0);
        assert_eq!(loaded.diff_directory_contrast_clamped(), 6.0);
    }

    #[test]
    fn test_diff_colors_export_uses_resolved_preset() {
        // Saving while a preset is selected exports that preset's
        // concrete palettes; loading them installs a custom theme
        // with those colours (so a later preset change does not
        // silently alter the loaded colours).
        let mut s = MeldSettings::default();
        s.set_diff_color_theme("github");
        let exported = s.export_diff_colors();
        let github = diff_color_preset("github").unwrap();
        assert_eq!(exported.diff_colors_light, github.light.to_palette());
        assert_eq!(exported.diff_colors_dark, github.dark.to_palette());

        let mut loaded = MeldSettings::default();
        loaded.import_diff_colors(exported);
        assert_eq!(loaded.diff_color_theme, "custom");
        assert_eq!(
            loaded.resolved_diff_colors(false),
            github.light.to_palette()
        );
        assert_eq!(loaded.resolved_diff_colors(true), github.dark.to_palette());
    }

    #[test]
    fn test_diff_colors_load_accepts_full_settings_json_and_defaults() {
        // A full settings.json works as a load file (extra keys are
        // ignored), and missing keys fall back to the Meld defaults.
        let mut source = MeldSettings::default();
        source.customize_diff_color(false, "inline", "#0a0b0c".into());
        let full_json = serde_json::to_string_pretty(&source).unwrap();
        let mut loaded = MeldSettings::default();
        loaded.load_diff_colors_from_json(&full_json).unwrap();
        assert_eq!(loaded.resolved_diff_colors(false).inline_color, "#0a0b0c");

        let mut loaded = MeldSettings::default();
        loaded.load_diff_colors_from_json("{}").unwrap();
        assert_eq!(loaded.diff_color_theme, "custom");
        assert_eq!(
            loaded.resolved_diff_colors(false),
            DiffColorPalette::meld_light()
        );
        assert_eq!(
            loaded.resolved_diff_colors(true),
            DiffColorPalette::meld_dark()
        );
        assert_eq!(loaded.diff_edge_contrast_clamped(), 1.5);
        assert_eq!(loaded.diff_directory_contrast_clamped(), 4.5);
    }

    #[test]
    fn test_diff_colors_load_rejects_malformed_json_unchanged() {
        let mut s = MeldSettings::default();
        s.customize_diff_color(false, "new", "#102030".into());
        let before = s.export_diff_colors();
        let result = s.load_diff_colors_from_json("{ not json");
        assert!(result.is_err());
        assert_eq!(s.export_diff_colors(), before);
    }

    #[test]
    fn test_migrate_old_diff_color_format() {
        // A settings file in the former per-role format: the saturated
        // line colours become the base colours.
        let old = r##"{
            "diff_color_theme": "custom",
            "diff_colors_light": {
                "insert_fill": "#dafbe1", "insert_line": "#1a7f37",
                "replace_fill": "#ddf4ff", "replace_line": "#0969da",
                "conflict_fill": "#ffebe9", "conflict_line": "#d1242f",
                "inline": "#a5d6ff", "current_chunk_alpha": 0.45
            },
            "diff_colors_dark": {
                "insert_fill": "#14261a", "insert_line": "#3fb950",
                "replace_fill": "#102a43", "replace_line": "#58a6ff",
                "conflict_fill": "#2d1414", "conflict_line": "#f85149",
                "inline": "#214a7a", "current_chunk_alpha": 0.08
            }
        }"##;
        let mut value: serde_json::Value = serde_json::from_str(old).unwrap();
        migrate_diff_colors(&mut value);
        let s: MeldSettings = serde_json::from_value(value).unwrap();
        assert_eq!(s.diff_colors_light.new_color, "#1a7f37");
        assert_eq!(s.diff_colors_light.modified_color, "#0969da");
        assert_eq!(s.diff_colors_light.missing_color, "#d1242f");
        assert_eq!(s.diff_colors_light.inline_color, "#a5d6ff");
        assert_eq!(s.diff_colors_light.current_chunk_alpha, 0.45);
        assert_eq!(s.diff_colors_dark.new_color, "#3fb950");
        assert_eq!(s.diff_colors_dark.modified_color, "#58a6ff");
        assert_eq!(s.diff_colors_dark.missing_color, "#f85149");
        assert_eq!(s.diff_colors_dark.inline_color, "#214a7a");
        assert_eq!(s.diff_colors_dark.current_chunk_alpha, 0.08);
        // New-format and colour-less files pass through unchanged.
        let mut value: serde_json::Value =
            serde_json::from_str(r##"{"diff_colors_light": {"new_color": "#010203"}}"##).unwrap();
        migrate_diff_colors(&mut value);
        let s: MeldSettings = serde_json::from_value(value).unwrap();
        assert_eq!(s.diff_colors_light.new_color, "#010203");
        let mut value: serde_json::Value = serde_json::from_str("{}").unwrap();
        migrate_diff_colors(&mut value);
        let _ = serde_json::from_value::<MeldSettings>(value).unwrap();
    }

    #[test]
    fn test_serialize_roundtrip() {
        let s = MeldSettings::default();
        let json = serde_json::to_string(&s).unwrap();
        let s2: MeldSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(s.indent_width, s2.indent_width);
        assert_eq!(s.style_scheme, s2.style_scheme);
        assert_eq!(s.filename_filters, s2.filename_filters);
        assert_eq!(s.text_filters, s2.text_filters);
    }
}
