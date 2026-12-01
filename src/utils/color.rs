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
}
