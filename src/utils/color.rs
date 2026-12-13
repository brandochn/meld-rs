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
    fn gutter_icon_colours_pass_on_every_theme_fill() {
        // Every fill a gutter icon can sit on: both chunk fills in both
        // themes, their current-chunk tints, the transparent gutter's
        // theme background (zero-span chunks), and each of those with the
        // pressed-state overlays (white wash, then black button wash)
        // already painted underneath the icon.
        let insert_light = (0.8157, 1.0, 0.6392);
        let replace_light = (0.7412, 0.8667, 1.0);
        let insert_dark = (0.0706, 0.2196, 0.0235);
        let replace_dark = (0.0, 0.1961, 0.4);
        let mut backgrounds = vec![
            insert_light,
            replace_light,
            insert_dark,
            replace_dark,
            alpha_tint(insert_light, 0.5),
            alpha_tint(replace_light, 0.5),
            alpha_tint(insert_dark, 0.06),
            alpha_tint(replace_dark, 0.06),
            (0.98, 0.98, 0.98), // light window background
            (
                0x24 as f64 / 255.0,
                0x24 as f64 / 255.0,
                0x24 as f64 / 255.0,
            ), // dark
        ];
        let pressed_backgrounds: Vec<_> = backgrounds
            .iter()
            .map(|&bg| blend_over((0.0, 0.0, 0.0), 0.12, blend_over((1.0, 1.0, 1.0), 0.25, bg)))
            .collect();
        backgrounds.extend(pressed_backgrounds);

        // Desired gutter icon colours: arrow, delete (×), insert (+).
        let desired = [(0.2, 0.2, 0.2), (0.55, 0.15, 0.15), (0.15, 0.45, 0.15)];
        for bg in backgrounds {
            for fg in desired {
                // Idle, hovered and pressed icon alphas used by the gutter.
                for alpha in [0.55, 0.85, 0.95] {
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
}
