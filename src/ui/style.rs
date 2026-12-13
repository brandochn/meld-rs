#![cfg(feature = "gui")]
//! Centralised diff colour theme.
//!
//! Single source of truth for the diff highlighting colours used across the
//! link map, action gutter, chunk overview map and the per-pane chunk
//! overlays: the chunk **fills** (paragraph backgrounds), the **edges**
//! (1px outlines at chunk boundaries, also the link-map strokes),
//! inline-change highlights, and the directory-comparison row colours.
//!
//! Only three *base* colours per appearance are configured — `new`
//! (inserted/deleted chunks and new files), `modified` (replaced chunks
//! and modified files) and `missing` (conflict chunks and missing
//! files); see `config::settings::DiffColorPalette`.  Everything else
//! is derived from the bases at access time (see `utils::color`):
//!
//! - the **fill** is the base blended over the window background
//!   (dark fills are additionally luminance-capped so mid-grey pane
//!   text such as Solarized Dark's stays readable — see
//!   `utils::color::fill_from_base`);
//! - the **edge** is the base attenuated (or pushed) to the configured
//!   edge contrast against its fill — deliberately subtle by default,
//!   so edges can stay quiet while fills carry the meaning;
//! - the **inline highlight** is its own configured colour
//!   (independent of `modified`); the insert/delete inline tags blend
//!   their state's derived edge over it;
//! - **directory-row text** is the base ensured to the configured
//!   directory contrast against the window background — independent of
//!   the edge contrast, so directory text stays legible (WCAG AA 4.5:1
//!   by default) even with very low-contrast edges.
//!
//! Because the window background differs between appearances, the same
//! derivation respects light and dark automatically.
//!
//! Which bases are active is user-configurable (Preferences → Diff
//! Colours): a built-in preset (Meld, GitHub, Solarized, High Contrast —
//! defined in `config::settings`) or customised colours, plus the two
//! contrast settings.  The resolved values are installed with
//! [`set_diff_theme`]; the Meld preset remains the default and the
//! fallback for invalid custom values.

use std::sync::{Mutex, OnceLock};

use libadwaita as adw;
use sourceview5 as gsv;

use crate::config::settings::{DiffColorPalette, MeldSettings};
use crate::diff::dir_state::DirDiffState;
use crate::diff::engine::DiffOp;
use crate::utils::color::{
    alpha_tint, blend_over, edge_from_base, ensure_contrast, fill_from_base, parse_hex_rgb,
    rgb_to_hex,
};

/// An RGB colour with components in the `0.0..=1.0` range.
pub type Rgb = (f64, f64, f64);

/// Resolved diff-colour palettes (one per appearance) currently in effect.
///
/// The palette definitions live in `config::settings` (presets plus the
/// user's customised colours); this module only holds the *resolved*
/// pair, installed via [`set_diff_theme`] at startup and whenever
/// settings are applied — the same global-state pattern as [`is_dark`],
/// so the many draw callbacks that read colours need no settings handle.
/// Until it is set, the Meld palettes apply.
struct DiffThemeState {
    light: DiffColorPalette,
    dark: DiffColorPalette,
    edge_contrast: f64,
    directory_contrast: f64,
}

static DIFF_THEME: OnceLock<Mutex<DiffThemeState>> = OnceLock::new();

fn diff_theme_state() -> &'static Mutex<DiffThemeState> {
    DIFF_THEME.get_or_init(|| {
        Mutex::new(DiffThemeState {
            light: DiffColorPalette::meld_light(),
            dark: DiffColorPalette::meld_dark(),
            edge_contrast: 1.5,
            directory_contrast: 4.5,
        })
    })
}

/// Install the diff colours resolved from `settings` (selected preset or
/// custom base colours, per appearance) together with the global edge
/// and directory contrast settings the derived colours are computed
/// from.
///
/// Call at startup and from every settings-apply path, before the
/// `apply_settings` redraw so custom-drawn decorations and text tags
/// pick the new colours up.
pub fn set_diff_theme(settings: &MeldSettings) {
    let light = settings.resolved_diff_colors(false);
    let dark = settings.resolved_diff_colors(true);
    let mut state = diff_theme_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.light = light;
    state.dark = dark;
    state.edge_contrast = settings.diff_edge_contrast_clamped();
    state.directory_contrast = settings.diff_directory_contrast_clamped();
}

/// Run `f` against the palette for the current appearance.
fn with_current_palette<R>(f: impl FnOnce(&DiffColorPalette) -> R) -> R {
    let state = diff_theme_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(if is_dark() { &state.dark } else { &state.light })
}

/// Run `f` against the whole installed theme state (both palettes and
/// the contrast settings).
fn with_theme_state<R>(f: impl FnOnce(&DiffThemeState) -> R) -> R {
    let state = diff_theme_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&state)
}

/// The active *base* colour for `key` (`"new"`, `"modified"` or
/// `"missing"`), parsed to RGB.  Unparseable values (hand-edited
/// settings) fall back to the Meld palette's base for the current
/// appearance.
fn active_base(key: &str) -> Rgb {
    let dark = is_dark();
    let hex =
        with_current_palette(|palette| palette.get_color(key).unwrap_or_default().to_string());
    if let Some(rgb) = parse_hex_rgb(&hex) {
        return rgb;
    }
    let meld = if dark {
        DiffColorPalette::meld_dark()
    } else {
        DiffColorPalette::meld_light()
    };
    parse_hex_rgb(meld.get_color(key).unwrap_or_default()).unwrap_or((0.0, 0.0, 0.0))
}

/// Derived chunk fill for a base colour in the current appearance.
fn derived_fill(base: Rgb) -> Rgb {
    fill_from_base(base, theme_background_rgb(), is_dark())
}

/// Derived chunk edge for a base colour: the base attenuated (or
/// pushed) to the configured edge contrast against its fill.
fn derived_edge(base: Rgb) -> Rgb {
    let fill = derived_fill(base);
    let target = with_theme_state(|state| state.edge_contrast);
    edge_from_base(base, fill, target)
}

/// Whether the application is currently using a dark appearance.
///
/// Consults the Adwaita style manager so that forced colour schemes from the
/// `style-variant` setting (`force-light` / `force-dark`) are honoured;
/// otherwise the system preference applies.
pub fn is_dark() -> bool {
    let manager = adw::StyleManager::default();
    match manager.color_scheme() {
        adw::ColorScheme::ForceDark => true,
        adw::ColorScheme::ForceLight => false,
        // Follow the system (also covers PreferLight / PreferDark).
        _ => manager.is_dark(),
    }
}

/// Apply the `style-variant` setting to the Adwaita style manager.
///
/// Mirrors the original Meld's `MeldSettings.on_setting_changed` handling of
/// `style-variant`: `"force-light"` / `"force-dark"` override the system
/// colour scheme, anything else (including `"default"`) follows the system.
pub fn apply_style_variant(variant: &str) {
    let manager = adw::StyleManager::default();
    let scheme = match variant {
        "force-light" => adw::ColorScheme::ForceLight,
        "force-dark" => adw::ColorScheme::ForceDark,
        _ => adw::ColorScheme::Default,
    };
    manager.set_color_scheme(scheme);
}

/// Fill (paragraph-background) colour for a chunk of the given op,
/// derived from the state's base colour.
///
/// Returns `None` for [`DiffOp::Equal`], which has no highlight.
pub fn fill_color(op: DiffOp) -> Option<Rgb> {
    match op {
        // Meld maps `delete` to the same colour as `insert` (see
        // `get_common_theme`), so deleted regions appear green too.
        DiffOp::Insert | DiffOp::Delete => Some(derived_fill(active_base("new"))),
        DiffOp::Replace => Some(derived_fill(active_base("modified"))),
        DiffOp::Equal => None,
    }
}

/// Alpha of the white overlay used to mark the current chunk, from the
/// active palette (mirrors Meld's `meld:current-chunk-highlight`).
pub fn current_chunk_highlight_alpha() -> f64 {
    with_current_palette(|palette| palette.current_chunk_alpha_clamped())
}

/// Theme-aware fill tinted with the current-chunk overlay, flattened to an
/// opaque RGB so it can be used as a `paragraph-background`.
pub fn current_chunk_fill_rgb(op: DiffOp) -> Option<Rgb> {
    fill_color(op).map(|base| alpha_tint(base, current_chunk_highlight_alpha()))
}

/// Hex string for [`current_chunk_fill_rgb`].
pub fn current_chunk_fill_hex(op: DiffOp) -> Option<String> {
    current_chunk_fill_rgb(op).map(rgb_to_hex)
}

/// Edge (chunk-outline) colour for a chunk of the given op, derived
/// from the state's base colour at the configured edge contrast.
///
/// Returns `None` for [`DiffOp::Equal`].
pub fn line_color(op: DiffOp) -> Option<Rgb> {
    match op {
        DiffOp::Insert | DiffOp::Delete => Some(derived_edge(active_base("new"))),
        DiffOp::Replace => Some(derived_edge(active_base("modified"))),
        DiffOp::Equal => None,
    }
}

/// Approximate window-background colour of the current theme.
///
/// The action gutter is transparent, so a zero-span chunk (which paints no
/// fill of its own) shows this colour behind its icon.  The values mirror
/// libadwaita's window-background colours (`#fafafa` / `#242424`) and are
/// only used to keep such icons' contrast adequate; the exact shade is
/// not critical.
pub fn theme_background_rgb() -> Rgb {
    if is_dark() {
        (0.1412, 0.1412, 0.1412)
    } else {
        (0.9804, 0.9804, 0.9804)
    }
}

/// Muted fill for the not-yet-processed part of the overview map.
pub fn overview_track_rgba() -> (f64, f64, f64, f64) {
    if is_dark() {
        (0.70, 0.70, 0.70, 0.16)
    } else {
        (0.35, 0.35, 0.35, 0.16)
    }
}

/// Subtle fill for the processed-but-equal part of the overview map.
pub fn overview_processed_rgba() -> (f64, f64, f64, f64) {
    if is_dark() {
        (0.22, 0.22, 0.22, 0.55)
    } else {
        (1.0, 1.0, 1.0, 0.65)
    }
}

/// Conflict fill colour (3-way merge), derived from the `missing`
/// base colour.
pub fn conflict_fill() -> Rgb {
    derived_fill(active_base("missing"))
}

/// Conflict edge colour (3-way merge), derived from the `missing`
/// base colour.
pub fn conflict_line() -> Rgb {
    derived_edge(active_base("missing"))
}

/// Hex string for the fill colour, suitable for a `GtkTextTag`
/// `paragraph-background` property.  Returns `None` for [`DiffOp::Equal`].
pub fn fill_hex(op: DiffOp) -> Option<String> {
    fill_color(op).map(rgb_to_hex)
}

/// Edge (chunk-outline) colour as a CSS hex string.
pub fn line_hex(op: DiffOp) -> Option<String> {
    line_color(op).map(rgb_to_hex)
}

/// Hex string for the conflict fill colour.
pub fn conflict_fill_hex() -> String {
    rgb_to_hex(conflict_fill())
}

/// Foreground colour for a directory-comparison row state.
///
/// `None` means "use the theme's default text colour" (identical/filtered
/// rows).  Derived from the state's base colour, adjusted with
/// [`ensure_contrast`] to the configured directory contrast (4.5:1 by
/// default) against the window background — independently of the edge
/// contrast, so row text stays legible even when chunk edges are very
/// subtle.
pub fn dir_state_hex(state: DirDiffState) -> Option<String> {
    let base = match state {
        DirDiffState::New => active_base("new"),
        DirDiffState::Modified => active_base("modified"),
        DirDiffState::Missing | DirDiffState::Error => active_base("missing"),
        DirDiffState::Same | DirDiffState::Filtered => return None,
    };
    let target = with_theme_state(|state| state.directory_contrast);
    Some(rgb_to_hex(ensure_contrast(
        base,
        theme_background_rgb(),
        1.0,
        target,
    )))
}

/// Blend strength of a state's derived edge over the inline colour
/// for the differentiated inline tags.  Tuned so text on the result
/// stays at WCAG AA contrast for every preset in both appearances
/// (0.75 let the brightest dark bases drop to ~4.2:1; 0.6 keeps the
/// worst case above 4.5:1).
const INLINE_STATE_BLEND: f64 = 0.6;

/// Hex string for the `meld:inline` highlight (intra-line changes):
/// the configured inline colour, used as-is.  It is deliberately
/// independent of the `modified` base colour.
pub fn inline_hex() -> String {
    rgb_to_hex(active_base("inline"))
}

/// Inline highlight for inserted text: the `new` state's derived edge
/// blended over the inline colour, so it carries the insert hue while
/// staying close to the generic inline colour.
pub fn inline_insert_hex() -> String {
    rgb_to_hex(blend_over(
        derived_edge(active_base("new")),
        INLINE_STATE_BLEND,
        active_base("inline"),
    ))
}

/// Inline highlight for deleted/conflicting text: the `missing`
/// state's derived edge blended over the inline colour.
pub fn inline_delete_hex() -> String {
    rgb_to_hex(blend_over(
        derived_edge(active_base("missing")),
        INLINE_STATE_BLEND,
        active_base("inline"),
    ))
}

/// Hex string for the inline-replace tag.
///
/// Meld uses a single `meld:inline` colour for replaced text too, so
/// this intentionally matches [`inline_hex`].
pub fn inline_replace_hex() -> String {
    inline_hex()
}

/// Select the GtkSourceView style scheme to use, tied to the current
/// appearance so the source view always follows the Interface Style
/// setting (mirrors the original Meld's `set_base_style_scheme` +
/// `adapt_style_scheme`).
///
/// - Meld's own base schemes (`meld-base` / `meld-dark`) and the gschema
///   default (`classic`) map directly onto the appearance: `meld-dark`
///   when dark, `meld-base` otherwise (preserving meld-rs's default look).
/// - Any other explicitly chosen scheme is adapted to the current
///   appearance via GtkSourceView's `variant` / `dark-variant` /
///   `light-variant` metadata: e.g. `Adwaita-dark` becomes `Adwaita` in
///   light mode, so switching Interface Style always re-themes the view.
///
/// Called both at pane creation and from `FileDiff::apply_settings` so
/// interface-style switches apply live.
pub fn resolve_style_scheme(
    manager: &gsv::StyleSchemeManager,
    chosen: &str,
) -> Option<gsv::StyleScheme> {
    let scheme = match chosen {
        "classic" | "meld-base" | "meld-dark" => {
            preferred_scheme_id(|id| manager.scheme(id).is_some()).and_then(|id| manager.scheme(id))
        }
        other => manager.scheme(other),
    };
    scheme.map(|scheme| adapt_style_scheme(manager, &scheme))
}

/// Swap `scheme` for its light/dark counterpart when its variant metadata
/// does not match the current appearance.
///
/// Mirrors the original Meld's `adapt_style_scheme`: GtkSourceView schemes
/// declare a `variant` (light/dark) plus a `dark-variant` / `light-variant`
/// metadata entry naming the paired scheme.
fn adapt_style_scheme(
    manager: &gsv::StyleSchemeManager,
    scheme: &gsv::StyleScheme,
) -> gsv::StyleScheme {
    let desired = if is_dark() { "dark" } else { "light" };
    let Some(variant) = scheme.metadata("variant") else {
        // No variant metadata — trust the scheme as-is.
        return scheme.clone();
    };
    if variant.as_str() == desired {
        return scheme.clone();
    }
    if let Some(other) = scheme.metadata(&format!("{desired}-variant")) {
        if let Some(alt) = manager.scheme(other.as_str()) {
            return alt;
        }
    }
    scheme.clone()
}

/// Select the GtkSourceView style-scheme id to use for syntax highlighting,
/// preferring Meld's own schemes and falling back to common built-ins.
///
/// `available` should test whether a scheme id is known to the manager.
pub fn preferred_scheme_id(available: impl Fn(&str) -> bool) -> Option<&'static str> {
    let candidates: &[&str] = if is_dark() {
        &["meld-dark", "Adwaita-dark", "solarized-dark", "classic"]
    } else {
        &["meld-base", "Adwaita", "classic"]
    };
    candidates.iter().copied().find(|id| available(id))
}
