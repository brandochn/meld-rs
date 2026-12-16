//! Colour helpers for tinting diff-chunk fills.
//!
//! Mirrors `meld/ui/gtkutil.py::alpha_tint`: a translucent white overlay is
//! flattened against an opaque base colour so the result can be used as an
//! opaque paragraph background.

/// Tint `base` with white at `alpha` (0.0 = unchanged, 1.0 = white).
pub fn alpha_tint(base: (f64, f64, f64), alpha: f64) -> (f64, f64, f64) {
    let a = alpha.clamp(0.0, 1.0);
    (
        (a + base.0 * (1.0 - a)).clamp(0.0, 1.0),
        (a + base.1 * (1.0 - a)).clamp(0.0, 1.0),
        (a + base.2 * (1.0 - a)).clamp(0.0, 1.0),
    )
}

fn clamp_rgb(rgb: (f64, f64, f64)) -> (f64, f64, f64) {
    (
        rgb.0.clamp(0.0, 1.0),
        rgb.1.clamp(0.0, 1.0),
        rgb.2.clamp(0.0, 1.0),
    )
}

/// WCAG 2.x relative luminance of an sRGB colour (0.0 = black, 1.0 = white).
pub fn relative_luminance(rgb: (f64, f64, f64)) -> f64 {
    let linearize = |value: f64| {
        let value = value.clamp(0.0, 1.0);
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = clamp_rgb(rgb);
    0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0722 * linearize(b)
}

/// WCAG contrast ratio between two colours, in the range 1.0 (identical)
/// to 21.0 (black against white).  Symmetric in its arguments.
pub fn contrast_ratio(a: (f64, f64, f64), b: (f64, f64, f64)) -> f64 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Composite `fg` at `alpha` over an opaque `bg`, per channel — the same
/// source-over result Cairo produces for a translucent stroke over `bg`.
pub fn blend_over(fg: (f64, f64, f64), alpha: f64, bg: (f64, f64, f64)) -> (f64, f64, f64) {
    let a = alpha.clamp(0.0, 1.0);
    let fg = clamp_rgb(fg);
    let bg = clamp_rgb(bg);
    (
        fg.0 * a + bg.0 * (1.0 - a),
        fg.1 * a + bg.1 * (1.0 - a),
        fg.2 * a + bg.2 * (1.0 - a),
    )
}

/// Adjust `fg` (drawn at `alpha` over `bg`) so that the resulting blended
/// colour reaches at least `min_ratio` contrast against `bg`.
///
/// The colour is returned unchanged when it already passes.  Otherwise it
/// is moved the least amount toward black or white — whichever direction
/// can achieve the higher contrast against `bg` — preserving its hue as
/// far as the move allows.  When even pure black/white cannot reach
/// `min_ratio` (for example a very faint `alpha` over a mid-luminance
/// background), the better endpoint is returned as a best effort.
pub fn ensure_contrast(
    fg: (f64, f64, f64),
    bg: (f64, f64, f64),
    alpha: f64,
    min_ratio: f64,
) -> (f64, f64, f64) {
    let fg = clamp_rgb(fg);
    let bg = clamp_rgb(bg);
    if alpha <= 0.0 || min_ratio <= 1.0 {
        return fg;
    }
    let meets = |candidate: (f64, f64, f64)| {
        contrast_ratio(blend_over(candidate, alpha, bg), bg) >= min_ratio
    };
    if meets(fg) {
        return fg;
    }
    // Pick the endpoint (pure black or pure white) whose blended result
    // contrasts most strongly with the background.
    let endpoint = [(0.0, 0.0, 0.0), (1.0, 1.0, 1.0)]
        .into_iter()
        .max_by(|&a, &b| {
            contrast_ratio(blend_over(a, alpha, bg), bg)
                .partial_cmp(&contrast_ratio(blend_over(b, alpha, bg), bg))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(fg);
    if !meets(endpoint) {
        return endpoint;
    }
    // Binary search for the smallest move toward `endpoint` that passes.
    // Contrast grows monotonically along that move once it passes, so the
    // invariant is: `lo` does not pass, `hi` passes.
    let mix = |t: f64| {
        (
            fg.0 + (endpoint.0 - fg.0) * t,
            fg.1 + (endpoint.1 - fg.1) * t,
            fg.2 + (endpoint.2 - fg.2) * t,
        )
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..40 {
        let mid = (lo + hi) / 2.0;
        if meets(mix(mid)) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    mix(hi)
}

/// Adjust `fg` toward or away from `bg` so the contrast between them
/// becomes approximately `target`.
///
/// When `fg` already contrasts more strongly than `target`, it is
/// blended *toward* `bg` until the contrast reaches `target` — this is
/// how a saturated base colour becomes a subtle edge colour.  When it
/// contrasts less, [`ensure_contrast`] pushes it away from `bg` instead.
/// A `target` of 1.0 or below leaves `fg` unchanged.
pub fn attenuate_to_contrast(
    fg: (f64, f64, f64),
    bg: (f64, f64, f64),
    target: f64,
) -> (f64, f64, f64) {
    let fg = clamp_rgb(fg);
    let bg = clamp_rgb(bg);
    if target <= 1.0 {
        return fg;
    }
    if contrast_ratio(fg, bg) < target {
        return ensure_contrast(fg, bg, 1.0, target);
    }
    // Binary search: `lo` still passes, `hi` does not.  mix(t) moves
    // from `fg` (t=0) toward `bg` (t=1), so contrast decreases with t.
    let mix = |t: f64| blend_over(fg, 1.0 - t, bg);
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..40 {
        let mid = (lo + hi) / 2.0;
        if contrast_ratio(mix(mid), bg) >= target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    mix(lo)
}

/// Blend strength of a base colour in its derived chunk fill, per
/// appearance.  The dark value is stronger because the dark window
/// background is much closer in luminance to a typical base colour, so
/// a light-appearance blend would be nearly invisible there.
pub const FILL_ALPHA_LIGHT: f64 = 0.32;
pub const FILL_ALPHA_DARK: f64 = 0.40;

/// Maximum WCAG relative luminance of a derived *dark* fill.
///
/// Dark pane text is not near-white: the meld-dark scheme inherits
/// Solarized Dark, whose text (`#839496`, luminance ≈ 0.28) reaches
/// only ~1.9:1 on the brightest fills a plain 0.40 blend produces.
/// Capping fill luminance at 0.05 keeps such text at ≥ 3.3:1 — at
/// least as readable as the hand-tuned fills this replaces (3.0:1 for
/// the old conflict fill) — while the fill stays clearly visible
/// against the background (≥ 1.4:1, plus the hue difference).  Light
/// fills need no cap: their text is dark, so a brighter fill only
/// helps.
pub const FILL_MAX_LUMINANCE_DARK: f64 = 0.05;

/// Blend strength of a state's derived edge over the inline colour for
/// the differentiated inline tags (`inline_insert_hex` /
/// `inline_delete_hex` in `ui::style`).  Against black text on light
/// backgrounds and white text on dark backgrounds, the blended tags
/// stay above WCAG AA contrast (4.5:1) for every preset in both
/// appearances; `inline_tag_text_stays_at_wcag_aa` in the tests below
/// asserts that guarantee.  Schemes whose dark text is mid-grey instead
/// of near-white (meld-dark's Solarized `#93a1a1`) reach only ~2.7:1 on
/// the darkest dark-appearance tags — a pre-existing limitation of the
/// meld-dark inline colours, not specific to this blend.
pub const INLINE_STATE_BLEND: f64 = 0.6;

/// Derive the chunk fill (paragraph background) from a base colour by
/// blending it over the window background.  In dark appearances the
/// result is additionally darkened toward the background until its
/// luminance reaches [`FILL_MAX_LUMINANCE_DARK`] (see there).
pub fn fill_from_base(
    base: (f64, f64, f64),
    window_bg: (f64, f64, f64),
    dark: bool,
) -> (f64, f64, f64) {
    let alpha = if dark {
        FILL_ALPHA_DARK
    } else {
        FILL_ALPHA_LIGHT
    };
    let fill = blend_over(base, alpha, window_bg);
    if !dark || relative_luminance(fill) <= FILL_MAX_LUMINANCE_DARK {
        return fill;
    }
    // Binary search: `lo` is still too bright, `hi` is dark enough.
    // mix(t) moves from `fill` (t=0) toward `window_bg` (t=1), so
    // luminance decreases with t (unless the background itself is
    // brighter than the cap, in which case this returns the
    // background as a best effort).
    let mix = |t: f64| blend_over(fill, 1.0 - t, window_bg);
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..40 {
        let mid = (lo + hi) / 2.0;
        if relative_luminance(mix(mid)) > FILL_MAX_LUMINANCE_DARK {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    mix(hi)
}

/// Derive the chunk edge (outline) colour from a base colour: the base
/// attenuated (or pushed) to `target_contrast` against its own fill, so
/// edges stay deliberately subtle while the base hue stays recognisable.
pub fn edge_from_base(
    base: (f64, f64, f64),
    fill: (f64, f64, f64),
    target_contrast: f64,
) -> (f64, f64, f64) {
    attenuate_to_contrast(base, fill, target_contrast)
}

/// Parse a hex colour such as `#rrggbb` (the leading `#` is optional, as
/// is the shorthand `#rgb` form) into sRGB components in `0.0..=1.0`.
/// Returns `None` for anything that is not valid hex of those shapes,
/// including non-ASCII input (e.g. a hand-edited settings value), so
/// callers can fall back instead of panicking on a bad settings file.
pub fn parse_hex_rgb(hex: &str) -> Option<(f64, f64, f64)> {
    let hex = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    // The 3/6-byte slicing below assumes every byte index is a char
    // boundary, which only holds for ASCII — reject anything else up
    // front.  (A 6-byte string like "aébcd" or a 3-byte "€" reaching
    // the shorthand expansion would otherwise panic mid-slice.)
    if !hex.is_ascii() {
        return None;
    }
    let channel = |pair: &str| u8::from_str_radix(pair, 16).ok().map(|v| v as f64 / 255.0);
    match hex.len() {
        6 => Some((
            channel(&hex[0..2])?,
            channel(&hex[2..4])?,
            channel(&hex[4..6])?,
        )),
        3 => {
            // Shorthand: each digit is doubled (#abc == #aabbcc).
            let expanded: String = hex.chars().flat_map(|c| [c, c]).collect();
            parse_hex_rgb(&expanded)
        }
        _ => None,
    }
}

/// Convert an HSL colour to sRGB.  `hue_degrees` wraps around the
/// colour wheel, `saturation` and `lightness` are clamped to `0.0..=1.0`.
/// Lightness 0.0 is black and 1.0 is white for every hue, which makes
/// HSL handy for generating scaled colour ramps.
pub fn hsl_to_rgb(hue_degrees: f64, saturation: f64, lightness: f64) -> (f64, f64, f64) {
    let saturation = saturation.clamp(0.0, 1.0);
    let lightness = lightness.clamp(0.0, 1.0);
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let hue = hue_degrees.rem_euclid(360.0) / 60.0;
    let x = chroma * (1.0 - (hue % 2.0 - 1.0).abs());
    let (r, g, b) = if hue < 1.0 {
        (chroma, x, 0.0)
    } else if hue < 2.0 {
        (x, chroma, 0.0)
    } else if hue < 3.0 {
        (0.0, chroma, x)
    } else if hue < 4.0 {
        (0.0, x, chroma)
    } else if hue < 5.0 {
        (x, 0.0, chroma)
    } else {
        (chroma, 0.0, x)
    };
    let m = lightness - chroma / 2.0;
    (r + m, g + m, b + m)
}

/// Number of columns in [`extended_palette`]'s grid (8 hues + greys).
pub const EXTENDED_PALETTE_COLUMNS: usize = 9;

/// An extended colour-palette ramp for the colour picker grid.
///
/// GTK's built-in dialog palette stops at fairly bright colours — its
/// darkest chromatic row is still far lighter than the dark theme's
/// background fills (e.g. `#123806`, `#003266`).  This ramp instead
/// walks eight hues plus a grey column through nine lightness steps
/// from near-white down to near-black, so every row stays usable as a
/// subtle dark fill and the picker never runs out of dark range.
/// Returned row-major: row 0 is the lightest, the last row the darkest.
pub fn extended_palette() -> Vec<(f64, f64, f64)> {
    const HUES: [f64; 8] = [0.0, 35.0, 60.0, 120.0, 180.0, 215.0, 275.0, 320.0];
    const LIGHTNESS: [f64; 9] = [0.95, 0.85, 0.70, 0.55, 0.40, 0.27, 0.16, 0.08, 0.03];
    let mut colors = Vec::with_capacity(HUES.len() * LIGHTNESS.len() + LIGHTNESS.len());
    for &lightness in &LIGHTNESS {
        // Darker steps get more saturation so the hue stays recognisable
        // instead of collapsing to undifferentiated near-black.
        let saturation = if lightness <= 0.27 { 0.80 } else { 0.65 };
        for &hue in &HUES {
            colors.push(hsl_to_rgb(hue, saturation, lightness));
        }
        // Grey column, anchored at pure white/black.
        let grey = if lightness >= LIGHTNESS[0] {
            1.0
        } else if lightness <= *LIGHTNESS.last().unwrap() {
            0.0
        } else {
            lightness
        };
        colors.push((grey, grey, grey));
    }
    colors
}

/// Format an RGB colour as `#rrggbb`, clamping and rounding each channel.
pub fn rgb_to_hex(rgb: (f64, f64, f64)) -> String {
    let channel = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        channel(rgb.0),
        channel(rgb.1),
        channel(rgb.2)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::settings::{diff_color_preset, DIFF_COLOR_PRESETS};

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn half_white_over_replace_light_keeps_the_blue_hue() {
        let base = (189.0 / 255.0, 221.0 / 255.0, 1.0);
        let tinted = alpha_tint(base, 0.5);
        assert!(close(tinted.0, 222.0 / 255.0));
        assert!(close(tinted.1, 238.0 / 255.0));
        assert!(close(tinted.2, 1.0));
        assert_eq!(rgb_to_hex(tinted), "#deeeff");
    }

    #[test]
    fn dark_tint_is_subtle() {
        let base = (
            0x12 as f64 / 255.0,
            0x38 as f64 / 255.0,
            0x06 as f64 / 255.0,
        );
        assert_eq!(rgb_to_hex(alpha_tint(base, 0.06)), "#204415");
    }

    #[test]
    fn rgb_to_hex_clamps_and_rounds() {
        assert_eq!(rgb_to_hex((-1.0, 2.0, 0.5)), "#00ff80");
    }

    #[test]
    fn parse_hex_rgb_roundtrips_and_validates() {
        assert_eq!(
            parse_hex_rgb("#d0ffa3"),
            Some((208.0 / 255.0, 1.0, 163.0 / 255.0))
        );
        assert_eq!(
            parse_hex_rgb("003266"),
            Some((0.0, 50.0 / 255.0, 102.0 / 255.0))
        );
        assert_eq!(parse_hex_rgb("#abc"), parse_hex_rgb("#aabbcc"));
        assert_eq!(parse_hex_rgb("#xyzxyz"), None);
        assert_eq!(parse_hex_rgb("#1234"), None);
        assert_eq!(parse_hex_rgb(""), None);
        // Non-ASCII input must be rejected, not panic on a byte-index
        // slice: "aébcd" is 6 bytes, "€" is 3 bytes (the shorthand
        // length, whose expansion used to slice inside the character).
        assert_eq!(parse_hex_rgb("aébcd"), None);
        assert_eq!(parse_hex_rgb("#aébcd"), None);
        assert_eq!(parse_hex_rgb("€"), None);
        assert_eq!(parse_hex_rgb("ééé"), None);
        // Round-trip through rgb_to_hex.
        let rgb = parse_hex_rgb("#7a2a28").unwrap();
        assert_eq!(rgb_to_hex(rgb), "#7a2a28");
    }

    #[test]
    fn hsl_primaries_greys_and_dark_shades() {
        assert_eq!(hsl_to_rgb(0.0, 1.0, 0.5), (1.0, 0.0, 0.0));
        assert_eq!(hsl_to_rgb(120.0, 1.0, 0.5), (0.0, 1.0, 0.0));
        assert_eq!(hsl_to_rgb(240.0, 1.0, 0.5), (0.0, 0.0, 1.0));
        assert_eq!(hsl_to_rgb(200.0, 0.0, 0.4), (0.4, 0.4, 0.4));
        assert_eq!(hsl_to_rgb(120.0, 1.0, 0.25), (0.0, 0.5, 0.0));
        // Hue wraps, lightness endpoints are hue-independent.
        assert_eq!(hsl_to_rgb(360.0, 1.0, 0.5), hsl_to_rgb(0.0, 1.0, 0.5));
        assert_eq!(hsl_to_rgb(120.0, 0.8, 0.0), (0.0, 0.0, 0.0));
        assert_eq!(hsl_to_rgb(120.0, 0.8, 1.0), (1.0, 1.0, 1.0));
    }

    #[test]
    fn extended_palette_reaches_dark_chromatic_colours() {
        let palette = extended_palette();
        assert_eq!(palette.len(), 81);
        assert_eq!(palette.len() % EXTENDED_PALETTE_COLUMNS, 0);
        // All distinct, in range, and round-tripping through hex.
        let hexes: std::collections::HashSet<String> =
            palette.iter().map(|&rgb| rgb_to_hex(rgb)).collect();
        assert_eq!(hexes.len(), palette.len());
        for &rgb in &palette {
            for channel in [rgb.0, rgb.1, rgb.2] {
                assert!((0.0..=1.0).contains(&channel), "{rgb:?}");
            }
        }
        // Anchors: pure white and pure black are present (grey column).
        assert!(palette.contains(&(1.0, 1.0, 1.0)));
        assert!(palette.contains(&(0.0, 0.0, 0.0)));
        // The grey column darkens monotonically down the rows.
        let greys: Vec<f64> = palette
            .chunks(EXTENDED_PALETTE_COLUMNS)
            .map(|row| row[EXTENDED_PALETTE_COLUMNS - 1].0)
            .collect();
        assert!(
            greys.windows(2).all(|pair| pair[0] > pair[1]),
            "grey column not darkening: {greys:?}"
        );
        // Dark extension: the last two rows are chromatic colours much
        // darker than GTK's stock palette bottom row — near-black, but
        // with the hue still visible (channel spread stays above 0.03).
        let dark_rows = &palette[palette.len() - 2 * EXTENDED_PALETTE_COLUMNS..];
        for &rgb in dark_rows.iter().take(EXTENDED_PALETTE_COLUMNS - 1) {
            let spread = rgb.0.max(rgb.1).max(rgb.2) - rgb.0.min(rgb.1).min(rgb.2);
            assert!(spread > 0.03, "dark row colour {rgb:?} lost its hue");
            assert!(
                relative_luminance(rgb) < 0.02,
                "dark row colour {rgb:?} is not actually dark"
            );
        }
        // And the ramp as a whole gets darker row by row (mean luminance).
        let row_means: Vec<f64> = palette
            .chunks(EXTENDED_PALETTE_COLUMNS)
            .map(|row| {
                row.iter().map(|&rgb| relative_luminance(rgb)).sum::<f64>() / row.len() as f64
            })
            .collect();
        assert!(
            row_means.windows(2).all(|pair| pair[0] > pair[1]),
            "palette rows not darkening: {row_means:?}"
        );
    }

    #[test]
    fn luminance_and_contrast_of_black_and_white() {
        assert!(close(relative_luminance((0.0, 0.0, 0.0)), 0.0));
        assert!(close(relative_luminance((1.0, 1.0, 1.0)), 1.0));
        assert!((contrast_ratio((0.0, 0.0, 0.0), (1.0, 1.0, 1.0)) - 21.0).abs() < 1e-9);
        assert!(close(contrast_ratio((0.2, 0.4, 0.6), (0.2, 0.4, 0.6)), 1.0));
        // Contrast is symmetric.
        assert!(close(
            contrast_ratio((0.1, 0.2, 0.3), (0.9, 0.8, 0.7)),
            contrast_ratio((0.9, 0.8, 0.7), (0.1, 0.2, 0.3))
        ));
    }

    #[test]
    fn blend_over_endpoints_and_midpoint() {
        let fg = (0.2, 0.4, 0.6);
        let bg = (0.8, 0.6, 0.4);
        assert_eq!(blend_over(fg, 0.0, bg), bg);
        assert_eq!(blend_over(fg, 1.0, bg), fg);
        assert_eq!(blend_over(fg, 0.5, bg), (0.5, 0.5, 0.5));
    }

    #[test]
    fn ensure_contrast_keeps_a_colour_that_already_passes() {
        // The dark arrow colour on a light-theme chunk fill already passes.
        let fg = (0.2, 0.2, 0.2);
        let bg = (0.8157, 1.0, 0.6392); // insert fill, light theme
        assert_eq!(ensure_contrast(fg, bg, 0.85, 3.0), fg);
    }

    #[test]
    fn ensure_contrast_makes_dark_arrow_visible_on_dark_fill() {
        // Regression: the gutter arrow was drawn in a fixed dark grey,
        // giving ~1:1 contrast (invisible) on the dark-theme fills.
        let fg = (0.2, 0.2, 0.2);
        for bg in [(0.0706, 0.2196, 0.0235), (0.0, 0.1961, 0.4)] {
            // insert / replace fills of the dark theme
            let before = contrast_ratio(blend_over(fg, 0.55, bg), bg);
            assert!(before < 1.1, "fixture should start invisible, got {before}");
            let adjusted = ensure_contrast(fg, bg, 0.55, 3.0);
            let after = contrast_ratio(blend_over(adjusted, 0.55, bg), bg);
            assert!(after >= 2.99, "adjusted contrast {after} for {adjusted:?}");
            // On a dark background the fix must move toward white.
            assert!(adjusted.0 > fg.0 && adjusted.1 > fg.1 && adjusted.2 > fg.2);
        }
    }

    #[test]
    fn ensure_contrast_darkens_a_pale_colour_on_a_light_background() {
        let fg = (0.9, 0.9, 0.9);
        let bg = (0.98, 0.98, 0.98);
        let adjusted = ensure_contrast(fg, bg, 0.95, 3.0);
        assert!(
            contrast_ratio(blend_over(adjusted, 0.95, bg), bg) >= 2.99,
            "adjusted {adjusted:?}"
        );
        assert!(adjusted.0 < fg.0 && adjusted.1 < fg.1 && adjusted.2 < fg.2);
    }

    #[test]
    fn attenuate_lowers_contrast_to_target_when_above() {
        // Saturated green base on its pastel fill contrasts ~4:1; the
        // edge derivation must soften it to the 1.5 target, staying
        // between base and fill channel-wise.
        let base = parse_hex_rgb("#1b7f3b").unwrap();
        let fill = parse_hex_rgb("#b3d3bd").unwrap();
        assert!(contrast_ratio(base, fill) > 2.0);
        let edge = attenuate_to_contrast(base, fill, 1.5);
        let ratio = contrast_ratio(edge, fill);
        assert!((ratio - 1.5).abs() < 0.02, "edge contrast {ratio}");
        for (e, b, f) in [
            (edge.0, base.0, fill.0),
            (edge.1, base.1, fill.1),
            (edge.2, base.2, fill.2),
        ] {
            assert!(
                e >= f.min(b) - 1e-9 && e <= f.max(b) + 1e-9,
                "edge {e} outside base/fill range"
            );
        }
    }

    #[test]
    fn attenuate_raises_contrast_to_target_when_below() {
        // A base almost identical to its fill must be pushed away.
        let fill = (0.5, 0.5, 0.5);
        let base = (0.52, 0.52, 0.52);
        let edge = attenuate_to_contrast(base, fill, 1.5);
        assert!(
            contrast_ratio(edge, fill) >= 1.49,
            "edge {edge:?} only reaches {}",
            contrast_ratio(edge, fill)
        );
        // Target 1.0 (or below) is a no-op.
        assert_eq!(attenuate_to_contrast(base, fill, 1.0), base);
        assert_eq!(attenuate_to_contrast(base, fill, 0.5), base);
    }

    #[test]
    fn derived_fill_edge_and_directory_keep_text_readable() {
        // For every preset base colour (light and dark), text on the
        // derived fill must stay readable and the edge must sit at the
        // requested contrast.  The dark text colour is Solarized
        // Dark's `#839496` (inherited by meld-dark), *not* near-white:
        // it is the binding constraint on dark fill brightness, hence
        // the luminance cap in `fill_from_base`.
        let light_bg = (0.9804, 0.9804, 0.9804);
        let dark_bg = (0.1412, 0.1412, 0.1412);
        let light_text = (0.0, 0.0, 0.0);
        let dark_text = parse_hex_rgb("#839496").unwrap();
        for preset in DIFF_COLOR_PRESETS {
            for dark in [false, true] {
                let spec = if dark { &preset.dark } else { &preset.light };
                for hex in [spec.new_color, spec.modified_color, spec.missing_color] {
                    let base = parse_hex_rgb(hex).unwrap();
                    let bg = if dark { dark_bg } else { light_bg };
                    let text = if dark { dark_text } else { light_text };
                    let fill = fill_from_base(base, bg, dark);
                    if dark {
                        assert!(
                            relative_luminance(fill) <= FILL_MAX_LUMINANCE_DARK + 1e-9,
                            "{hex} dark fill {fill:?} exceeds the luminance cap"
                        );
                    }
                    let text_ratio = contrast_ratio(text, fill);
                    // Light fills sit under near-black text (WCAG AA).  Dark
                    // fills sit under Solarized's mid-grey text, whose best
                    // possible contrast against the dark background is ~4.9;
                    // 3.0 matches the old hand-tuned conflict fill.
                    let min_text = if dark { 3.0 } else { 4.5 };
                    assert!(
                        text_ratio >= min_text,
                        "{hex} fill {fill:?} gives text contrast {text_ratio:.2} (< {min_text})"
                    );
                    let realised = contrast_ratio(fill, bg);
                    // Hue does most of the work here.  The Meld preset's fills
                    // reproduce the classic hand-tuned fills, whose luminance
                    // contrast against the background is as low as ~1.09 (light
                    // new) — they are delineated by hue and by the edges.  Every
                    // other preset's derived fills must clear 1.3 by luminance
                    // alone.
                    let min_visible = if preset.id == "meld" { 1.05 } else { 1.3 };
                    assert!(
                realised >= min_visible,
                "{} {hex} fill {fill:?} barely visible against bg ({realised:.2} < {min_visible})",
                preset.id
            );
                    let edge = edge_from_base(base, fill, 1.5);
                    let edge_ratio = contrast_ratio(edge, fill);
                    assert!(
                        (edge_ratio - 1.5).abs() < 0.05,
                        "{hex} edge contrast {edge_ratio:.2}, want ~1.5"
                    );
                    // Directory text derivation: base ensured to 4.5 against bg.
                    let dir = ensure_contrast(base, bg, 1.0, 4.5);
                    assert!(
                        contrast_ratio(dir, bg) >= 4.49,
                        "{hex} directory colour only reaches {:.2}",
                        contrast_ratio(dir, bg)
                    );
                }
            }
        }
    }

    #[test]
    fn meld_preset_reproduces_classic_palette() {
        // Compatibility pin: the default Meld preset must reproduce the
        // classic (pre-settings) meld-base/meld-dark fills and
        // current-chunk alphas, so existing users see no appearance
        // change on upgrade.  The bases in `MELD_LIGHT_SPEC` /
        // `MELD_DARK_SPEC` are solved for exactly this; if a derivation
        // constant changes, this test fails instead of the palette
        // silently drifting again.  Tolerance is 24/255 per channel:
        // the light fills land within 7 of the classic values, the
        // dark fills within 22 (the blend cannot take a channel below
        // the window background's share, and the luminance cap darkens
        // the classic conflict fill, whose luminance exceeds the cap).
        let meld = diff_color_preset("meld").expect("meld preset exists");
        let classic: [(bool, [&str; 3], f64); 2] = [
            (false, ["#d0ffa3", "#bdddff", "#ffa5a3"], 0.5),
            (true, ["#123806", "#003266", "#7a2a28"], 0.06),
        ];
        for (dark, classic_fills, classic_alpha) in classic {
            let spec = if dark { &meld.dark } else { &meld.light };
            assert_eq!(
                spec.current_chunk_alpha,
                classic_alpha,
                "{} current-chunk alpha drifted from the classic value",
                if dark { "dark" } else { "light" }
            );
            let window_bg = if dark {
                parse_hex_rgb("#242424").unwrap()
            } else {
                parse_hex_rgb("#fafafa").unwrap()
            };
            for (base_hex, classic_hex) in [spec.new_color, spec.modified_color, spec.missing_color]
                .iter()
                .zip(classic_fills.iter())
            {
                let fill = fill_from_base(parse_hex_rgb(base_hex).unwrap(), window_bg, dark);
                let classic_rgb = parse_hex_rgb(classic_hex).unwrap();
                for (got, expected) in [fill.0, fill.1, fill.2]
                    .iter()
                    .zip([classic_rgb.0, classic_rgb.1, classic_rgb.2].iter())
                {
                    assert!(
                        (got - expected).abs() * 255.0 <= 24.0,
                        "{} fill from {base_hex} is {fill:?}, classic {classic_hex} ({classic_rgb:?})",
                        if dark { "dark" } else { "light" }
                    );
                }
            }
        }
    }

    #[test]
    fn gutter_icon_colours_pass_on_every_theme_fill() {
        // Every fill a gutter icon can sit on, derived from the default
        // (Meld) preset exactly as `ui::style` derives it: the chunk
        // fills (new / modified / missing) in both appearances, their
        // current-chunk tints at the preset's alpha (the classic 0.5
        // light / 0.06 dark), and the transparent gutter's theme
        // background (zero-span chunks).  The fixtures are computed
        // from the preset via `fill_from_base` rather than hard-coded,
        // so they cannot drift from the shipped derived palette;
        // `meld_preset_reproduces_classic_palette` above pins that
        // palette to the classic fills/alphas.
        let meld = diff_color_preset("meld").expect("meld preset exists");
        let mut backgrounds = Vec::new();
        for dark in [false, true] {
            let spec = if dark { &meld.dark } else { &meld.light };
            // libadwaita window backgrounds, as in
            // `style::theme_background_rgb`.
            let window_bg = if dark {
                parse_hex_rgb("#242424").unwrap()
            } else {
                parse_hex_rgb("#fafafa").unwrap()
            };
            for base_hex in [spec.new_color, spec.modified_color, spec.missing_color] {
                let fill = fill_from_base(parse_hex_rgb(base_hex).unwrap(), window_bg, dark);
                backgrounds.push(fill);
                backgrounds.push(alpha_tint(fill, spec.current_chunk_alpha));
            }
            backgrounds.push(window_bg);
        }

        // Desired gutter icon colours: arrow, delete (×), insert (+).
        let desired = [(0.2, 0.2, 0.2), (0.55, 0.15, 0.15), (0.15, 0.45, 0.15)];
        for &raw_bg in &backgrounds {
            // Icon alpha and button washes are paired exactly as in
            // `draw_chunk_action`: idle draws at 0.55 with no wash, hover
            // at 0.85 over a black 0.06 wash, and pressed at 0.95 over a
            // white 0.25 wash under a black 0.12 wash.  Pairing matters:
            // a mid-luminance washed background cannot reach 3:1 at the
            // idle alpha at all (`ensure_contrast`'s best effort there
            // is ~2.7:1), but that combination never occurs — pressed
            // icons draw at 0.95.
            let states = [
                (0.55, raw_bg),
                (0.85, blend_over((0.0, 0.0, 0.0), 0.06, raw_bg)),
                (
                    0.95,
                    blend_over(
                        (0.0, 0.0, 0.0),
                        0.12,
                        blend_over((1.0, 1.0, 1.0), 0.25, raw_bg),
                    ),
                ),
            ];
            for (alpha, bg) in states {
                for fg in desired {
                    let adjusted = ensure_contrast(fg, bg, alpha, 3.0);
                    let ratio = contrast_ratio(blend_over(adjusted, alpha, bg), bg);
                    assert!(
                        ratio >= 2.99,
                        "fg {fg:?} at alpha {alpha} on bg {bg:?} only reaches {ratio} (adjusted {adjusted:?})"
                    );
                }
            }
        }
    }

    #[test]
    fn inline_tag_text_stays_at_wcag_aa() {
        // Backs the WCAG AA claim on `INLINE_STATE_BLEND`: for every
        // preset in both appearances, text on the inline tag backgrounds
        // must reach 4.5:1.  The backgrounds replicate `ui::style`: the
        // raw inline colour, plus the insert/delete tags — the state's
        // derived edge (at the default edge contrast of 1.5) blended
        // over the inline colour at `INLINE_STATE_BLEND`.  Text is
        // black on light backgrounds and white on dark ones, as
        // documented on the constant.  (meld-dark's Solarized mid-grey
        // text `#93a1a1` reaches only ~2.7:1 on the darkest dark tags;
        // that limitation is pre-existing — see the constant.)
        for preset in DIFF_COLOR_PRESETS {
            for dark in [false, true] {
                let spec = if dark { &preset.dark } else { &preset.light };
                let window_bg = if dark {
                    parse_hex_rgb("#242424").unwrap()
                } else {
                    parse_hex_rgb("#fafafa").unwrap()
                };
                let text = if dark {
                    (1.0, 1.0, 1.0)
                } else {
                    (0.0, 0.0, 0.0)
                };
                let inline = parse_hex_rgb(spec.inline_color).unwrap();
                let mut tags = vec![("inline", inline)];
                for (name, base_hex) in [
                    ("inline-insert", spec.new_color),
                    ("inline-delete", spec.missing_color),
                ] {
                    let base = parse_hex_rgb(base_hex).unwrap();
                    let fill = fill_from_base(base, window_bg, dark);
                    let edge = edge_from_base(base, fill, 1.5);
                    tags.push((name, blend_over(edge, INLINE_STATE_BLEND, inline)));
                }
                for (name, tag_bg) in tags {
                    let ratio = contrast_ratio(text, tag_bg);
                    assert!(
                        ratio >= 4.5,
                        "{} {} {name} tag {tag_bg:?} gives text contrast {ratio:.2} (< 4.5)",
                        preset.id,
                        if dark { "dark" } else { "light" },
                    );
                }
            }
        }
    }
}
