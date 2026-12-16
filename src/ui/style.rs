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
//! is derived from the bases once, when [`set_diff_theme`] installs a
//! theme: the resolved colours are precomputed per appearance and
//! stored in `DiffThemeState`, so the per-line/per-chunk draw callbacks
//! that read them stay O(1) (one short lock, no hex parsing and no
//! contrast searches on the draw path; see `utils::color`):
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
    rgb_to_hex, INLINE_STATE_BLEND,
};

/// An RGB colour with components in the `0.0..=1.0` range.
pub type Rgb = (f64, f64, f64);

/// Concrete colours derived from one appearance's base palette.
///
/// Everything the draw callbacks need — chunk fills and edges, their
/// current-chunk tints, the inline tag backgrounds, and the
/// directory-row text colours — resolved once in [`set_diff_theme`]
/// (see [`resolve_palette`]), so reading them is a plain field copy.
#[derive(Debug, Clone, Copy)]
struct ResolvedPalette {
    fill_new: Rgb,
    fill_modified: Rgb,
    fill_missing: Rgb,
    edge_new: Rgb,
    edge_modified: Rgb,
    edge_missing: Rgb,
    current_fill_new: Rgb,
    current_fill_modified: Rgb,
    inline: Rgb,
    inline_insert: Rgb,
    inline_delete: Rgb,
    dir_new: Rgb,
    dir_modified: Rgb,
    dir_missing: Rgb,
    current_chunk_alpha: f64,
}

/// Resolved diff-colour palettes (one per appearance) currently in effect.
///
/// The palette definitions live in `config::settings` (presets plus the
/// user's customised colours); this module only holds the *resolved*
/// pair, installed via [`set_diff_theme`] at startup and whenever
/// settings are applied — the same global-state pattern as [`is_dark`],
/// so the many draw callbacks that read colours need no settings handle.
/// Until it is set, the resolved Meld palettes apply.
struct DiffThemeState {
    light: ResolvedPalette,
    dark: ResolvedPalette,
}

static DIFF_THEME: OnceLock<Mutex<DiffThemeState>> = OnceLock::new();

fn diff_theme_state() -> &'static Mutex<DiffThemeState> {
    DIFF_THEME.get_or_init(|| {
        Mutex::new(DiffThemeState {
            light: resolve_palette(
                &DiffColorPalette::meld_light(),
                false,
                1.5,
                4.5,
                &DiffColorPalette::meld_light(),
            ),
            dark: resolve_palette(
                &DiffColorPalette::meld_dark(),
                true,
                1.5,
                4.5,
                &DiffColorPalette::meld_dark(),
            ),
        })
    })
}

/// Window background for one appearance (see [`theme_background_rgb`]).
fn window_bg(dark: bool) -> Rgb {
    if dark {
        (0.1412, 0.1412, 0.1412)
    } else {
        (0.9804, 0.9804, 0.9804)
    }
}

/// One base colour from `palette`, parsed to RGB.  Unparseable values
/// (hand-edited settings) fall back to `fallback`'s base for the same
/// key (the Meld palette for this appearance), and ultimately to black.
fn resolve_base(palette: &DiffColorPalette, fallback: &DiffColorPalette, key: &str) -> Rgb {
    palette
        .get_color(key)
        .and_then(parse_hex_rgb)
        .or_else(|| fallback.get_color(key).and_then(parse_hex_rgb))
        .unwrap_or((0.0, 0.0, 0.0))
}

/// Derive every concrete colour for one appearance from its base
/// palette: fills, edges (at `edge_contrast`), current-chunk tints,
/// inline tags, and directory-row colours (at `directory_contrast`
/// against the window background).  This is the only place the parsing
/// and contrast searches run; the results are stored in
/// `DiffThemeState` so draw callbacks never repeat them.
fn resolve_palette(
    palette: &DiffColorPalette,
    dark: bool,
    edge_contrast: f64,
    directory_contrast: f64,
    fallback: &DiffColorPalette,
) -> ResolvedPalette {
    let bg = window_bg(dark);
    let new_base = resolve_base(palette, fallback, "new");
    let modified_base = resolve_base(palette, fallback, "modified");
    let missing_base = resolve_base(palette, fallback, "missing");
    let inline_base = resolve_base(palette, fallback, "inline");

    let fill_new = fill_from_base(new_base, bg, dark);
    let fill_modified = fill_from_base(modified_base, bg, dark);
    let fill_missing = fill_from_base(missing_base, bg, dark);

    let edge_new = edge_from_base(new_base, fill_new, edge_contrast);
    let edge_modified = edge_from_base(modified_base, fill_modified, edge_contrast);
    let edge_missing = edge_from_base(missing_base, fill_missing, edge_contrast);

    let current_chunk_alpha = palette.current_chunk_alpha_clamped();

    ResolvedPalette {
        fill_new,
        fill_modified,
        fill_missing,
        edge_new,
        edge_modified,
        edge_missing,
        current_fill_new: alpha_tint(fill_new, current_chunk_alpha),
        current_fill_modified: alpha_tint(fill_modified, current_chunk_alpha),
        inline: inline_base,
        inline_insert: blend_over(edge_new, INLINE_STATE_BLEND, inline_base),
        inline_delete: blend_over(edge_missing, INLINE_STATE_BLEND, inline_base),
        dir_new: ensure_contrast(new_base, bg, 1.0, directory_contrast),
        dir_modified: ensure_contrast(modified_base, bg, 1.0, directory_contrast),
        dir_missing: ensure_contrast(missing_base, bg, 1.0, directory_contrast),
        current_chunk_alpha,
    }
}

/// Install the diff colours resolved from `settings` (selected preset or
/// custom base colours, per appearance) together with the global edge
/// and directory contrast settings the derived colours are computed
/// from.  All derivation happens here, before the lock is taken, so
/// installing a theme never blocks draw callbacks on contrast searches.
///
/// Call at startup and from every settings-apply path, before the
/// `apply_settings` redraw so custom-drawn decorations and text tags
/// pick the new colours up.
pub fn set_diff_theme(settings: &MeldSettings) {
    let light_palette = settings.resolved_diff_colors(false);
    let dark_palette = settings.resolved_diff_colors(true);
    let edge_contrast = settings.diff_edge_contrast_clamped();
    let directory_contrast = settings.diff_directory_contrast_clamped();
    let resolved = DiffThemeState {
        light: resolve_palette(
            &light_palette,
            false,
            edge_contrast,
            directory_contrast,
            &DiffColorPalette::meld_light(),
        ),
        dark: resolve_palette(
            &dark_palette,
            true,
            edge_contrast,
            directory_contrast,
            &DiffColorPalette::meld_dark(),
        ),
    };
    let mut state = diff_theme_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *state = resolved;
}

/// Run `f` against the resolved palette for the current appearance.
/// One short lock and a field copy — no derivation on this path.
fn with_resolved<R>(f: impl FnOnce(&ResolvedPalette) -> R) -> R {
    let state = diff_theme_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(if is_dark() { &state.dark } else { &state.light })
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
    // Meld maps `delete` to the same colour as `insert` (see
    // `get_common_theme`), so deleted regions appear green too.
    with_resolved(|palette| match op {
        DiffOp::Insert | DiffOp::Delete => Some(palette.fill_new),
        DiffOp::Replace => Some(palette.fill_modified),
        DiffOp::Equal => None,
    })
}

/// Alpha of the white overlay used to mark the current chunk, from the
/// active palette (mirrors Meld's `meld:current-chunk-highlight`).
pub fn current_chunk_highlight_alpha() -> f64 {
    with_resolved(|palette| palette.current_chunk_alpha)
}

/// Theme-aware fill tinted with the current-chunk overlay, flattened to an
/// opaque RGB so it can be used as a `paragraph-background`.
pub fn current_chunk_fill_rgb(op: DiffOp) -> Option<Rgb> {
    with_resolved(|palette| match op {
        DiffOp::Insert | DiffOp::Delete => Some(palette.current_fill_new),
        DiffOp::Replace => Some(palette.current_fill_modified),
        DiffOp::Equal => None,
    })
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
    with_resolved(|palette| match op {
        DiffOp::Insert | DiffOp::Delete => Some(palette.edge_new),
        DiffOp::Replace => Some(palette.edge_modified),
        DiffOp::Equal => None,
    })
}

/// Approximate window-background colour of the current theme.
///
/// The action gutter is transparent, so a zero-span chunk (which paints no
/// fill of its own) shows this colour behind its icon.  The values mirror
/// libadwaita's window-background colours (`#fafafa` / `#242424`) and are
/// only used to keep such icons' contrast adequate; the exact shade is
/// not critical.
pub fn theme_background_rgb() -> Rgb {
    window_bg(is_dark())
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
    with_resolved(|palette| palette.fill_missing)
}

/// Conflict edge colour (3-way merge), derived from the `missing`
/// base colour.
pub fn conflict_line() -> Rgb {
    with_resolved(|palette| palette.edge_missing)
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
    let rgb = match state {
        DirDiffState::New => with_resolved(|palette| palette.dir_new),
        DirDiffState::Modified => with_resolved(|palette| palette.dir_modified),
        DirDiffState::Missing | DirDiffState::Error => with_resolved(|palette| palette.dir_missing),
        DirDiffState::Same | DirDiffState::Filtered => return None,
    };
    Some(rgb_to_hex(rgb))
}

/// Hex string for the `meld:inline` highlight (intra-line changes):
/// the configured inline colour, used as-is.  It is deliberately
/// independent of the `modified` base colour.
pub fn inline_hex() -> String {
    rgb_to_hex(with_resolved(|palette| palette.inline))
}

/// Inline highlight for inserted text: the `new` state's derived edge
/// blended over the inline colour, so it carries the insert hue while
/// staying close to the generic inline colour.
pub fn inline_insert_hex() -> String {
    rgb_to_hex(with_resolved(|palette| palette.inline_insert))
}

/// Inline highlight for deleted/conflicting text: the `missing`
/// state's derived edge blended over the inline colour.
pub fn inline_delete_hex() -> String {
    rgb_to_hex(with_resolved(|palette| palette.inline_delete))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_rgb_close(actual: Rgb, expected: Rgb, what: &str) {
        for (a, e) in [actual.0, actual.1, actual.2]
            .iter()
            .zip([expected.0, expected.1, expected.2].iter())
        {
            assert!((a - e).abs() < 1e-9, "{what}: {actual:?} != {expected:?}");
        }
    }

    #[test]
    fn resolve_palette_derives_every_colour_from_its_base() {
        // Wiring guard for the precomputed palette: every field must be
        // derived from its own base with the same formulas the accessors
        // used when derivation happened at access time.
        let palette = DiffColorPalette::meld_light();
        let resolved = resolve_palette(&palette, false, 1.5, 4.5, &palette);
        let bg = window_bg(false);
        let bases = [
            (
                palette.new_color.as_str(),
                resolved.fill_new,
                resolved.edge_new,
                resolved.dir_new,
            ),
            (
                palette.modified_color.as_str(),
                resolved.fill_modified,
                resolved.edge_modified,
                resolved.dir_modified,
            ),
            (
                palette.missing_color.as_str(),
                resolved.fill_missing,
                resolved.edge_missing,
                resolved.dir_missing,
            ),
        ];
        for (hex, fill, edge, dir) in bases {
            let base = parse_hex_rgb(hex).unwrap();
            let expected_fill = fill_from_base(base, bg, false);
            assert_rgb_close(fill, expected_fill, "fill");
            assert_rgb_close(edge, edge_from_base(base, expected_fill, 1.5), "edge");
            assert_rgb_close(dir, ensure_contrast(base, bg, 1.0, 4.5), "dir colour");
        }
        for (current_fill, fill) in [
            (resolved.current_fill_new, resolved.fill_new),
            (resolved.current_fill_modified, resolved.fill_modified),
        ] {
            assert_rgb_close(
                current_fill,
                alpha_tint(fill, palette.current_chunk_alpha_clamped()),
                "current fill",
            );
        }
        let inline = parse_hex_rgb(&palette.inline_color).unwrap();
        assert_rgb_close(resolved.inline, inline, "inline");
        assert_rgb_close(
            resolved.inline_insert,
            blend_over(resolved.edge_new, INLINE_STATE_BLEND, inline),
            "inline-insert",
        );
        assert_rgb_close(
            resolved.inline_delete,
            blend_over(resolved.edge_missing, INLINE_STATE_BLEND, inline),
            "inline-delete",
        );
        assert_eq!(
            resolved.current_chunk_alpha,
            palette.current_chunk_alpha_clamped()
        );
    }

    #[test]
    fn resolve_palette_falls_back_to_meld_for_invalid_hex() {
        // Hand-edited settings values that do not parse (including
        // non-ASCII) fall back to the Meld base for that appearance,
        // exactly as `active_base` did before precomputation.
        let fallback = DiffColorPalette::meld_dark();
        let mut palette = fallback.clone();
        palette.new_color = "not-a-colour".into();
        palette.inline_color = "€".into();
        let resolved = resolve_palette(&palette, true, 1.5, 4.5, &fallback);
        let expected_fill = fill_from_base(
            parse_hex_rgb(&fallback.new_color).unwrap(),
            window_bg(true),
            true,
        );
        assert_rgb_close(resolved.fill_new, expected_fill, "fallback fill");
        assert_rgb_close(
            resolved.inline,
            parse_hex_rgb(&fallback.inline_color).unwrap(),
            "fallback inline",
        );
    }
}
