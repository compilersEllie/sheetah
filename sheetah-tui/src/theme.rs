//! Truecolor palette for the terminal UI, derived from the shared model
//! theme (`assets/themes/*.json`, selected by `AppearanceSettings`) — the
//! same source the GPUI shell renders from, so both shells match.
//!
//! Tokens may be translucent (e.g. `code.background`); those are blended
//! over the theme background, which is the only compositing a terminal
//! cell can do.

use ratatui::style::Color;
use sheetah_model::frontend::{AppearanceSettings, ThemePalette};
use std::path::Path;

/// Ratatui colors for every token the TUI draws with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub background: Color,
    pub foreground: Color,
    pub panel_background: Color,
    pub editor_background: Color,
    pub surface: Color,
    pub surface_hover: Color,
    pub border: Color,
    pub selected: Color,
    /// The owned accent: transient selection/focus and primary actions.
    pub accent: Color,
    /// Text drawn on top of `accent`.
    pub accent_foreground: Color,
    pub muted_foreground: Color,
    pub danger: Color,
    pub link: Color,
    /// Inline-code background, blended over `background`.
    pub code_background: Color,
}

impl Default for Palette {
    /// Tokyo Night, the shipped dark default GPUI also falls back to.
    fn default() -> Self {
        Self::from_theme(&ThemePalette::tokyo_night())
    }
}

impl Palette {
    /// Load the palette for `appearance`: the workspace `assets/themes/`
    /// directory merged over the embedded theme set (the same selection
    /// GPUI uses), so every shipped theme resolves even when the
    /// compile-time directory does not exist in a packaged install.
    pub fn load(appearance: &AppearanceSettings) -> Self {
        let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/themes"));
        Self::from_theme(&ThemePalette::from_appearance(dir, appearance))
    }

    /// The preview swatch for a candidate theme: its `(background,
    /// foreground, accent)` as truecolor, for the `Aa` chips in the
    /// theme picker dropdown. Translucent tokens blend over the
    /// candidate background, same rule as [`Self::from_theme`].
    pub fn swatch(theme: &ThemePalette) -> (Color, Color, Color) {
        let background = channels(theme.background);
        (
            Color::Rgb(background.0, background.1, background.2),
            blended(theme.foreground, background),
            blended(theme.accent, background),
        )
    }

    /// Convert a shared model palette, blending translucent tokens over
    /// the palette background.
    pub fn from_theme(theme: &ThemePalette) -> Self {
        let background = channels(theme.background);
        let on_background = |packed: u32| blended(packed, background);
        Self {
            background: Color::Rgb(background.0, background.1, background.2),
            foreground: on_background(theme.foreground),
            panel_background: on_background(theme.panel_background),
            editor_background: on_background(theme.editor_background),
            surface: on_background(theme.surface),
            surface_hover: on_background(theme.surface_hover),
            border: on_background(theme.border),
            selected: on_background(theme.selected),
            accent: on_background(theme.accent),
            accent_foreground: on_background(theme.accent_foreground),
            muted_foreground: on_background(theme.muted_foreground),
            danger: on_background(theme.danger),
            link: on_background(theme.link),
            code_background: on_background(theme.code_background),
        }
    }
}

/// Packed `0xRRGGBBAA` as `(r, g, b, a)` channels.
fn channels(packed: u32) -> (u8, u8, u8, u8) {
    (
        (packed >> 24) as u8,
        (packed >> 16) as u8,
        (packed >> 8) as u8,
        packed as u8,
    )
}

/// A packed token composited over an opaque RGB background.
fn blended(packed: u32, over: (u8, u8, u8, u8)) -> Color {
    let (r, g, b, a) = channels(packed);
    if a == 0xff {
        return Color::Rgb(r, g, b);
    }
    let a = a as u32;
    let mix = |fg: u8, bg: u8| ((fg as u32 * a + bg as u32 * (255 - a)) / 255) as u8;
    Color::Rgb(mix(r, over.0), mix(g, over.1), mix(b, over.2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sheetah_model::frontend::ColorMode;

    #[test]
    fn default_palette_is_tokyo_night() {
        let palette = Palette::default();
        assert_eq!(palette.background, Color::Rgb(0x1a, 0x1b, 0x26));
        assert_eq!(palette.foreground, Color::Rgb(0xc0, 0xca, 0xf5));
        assert_eq!(palette.muted_foreground, Color::Rgb(0x73, 0x7a, 0xa2));
        assert_eq!(palette.border, Color::Rgb(0x41, 0x48, 0x68));
        assert_eq!(palette.selected, Color::Rgb(0x28, 0x34, 0x57));
        assert_eq!(palette.accent, Color::Rgb(0x7a, 0xa2, 0xf7));
        assert_eq!(palette.accent_foreground, Color::Rgb(0x1a, 0x1b, 0x26));
        assert_eq!(palette.danger, Color::Rgb(0xf7, 0x76, 0x8e));
        assert_eq!(palette.link, Color::Rgb(0x7a, 0xa2, 0xf7));
    }

    #[test]
    fn translucent_code_background_blends_over_the_background() {
        // #ffffff14 (alpha 20) over Tokyo Night base #1a1b26.
        assert_eq!(Palette::default().code_background, Color::Rgb(43, 44, 55));
    }

    #[test]
    fn load_resolves_named_shipped_themes() {
        let rip = Palette::load(&AppearanceSettings {
            theme: Some("rip-and-tear".to_owned()),
            color_mode: ColorMode::Dark,
        });
        assert_eq!(rip.background, Color::Rgb(0x2d, 0x2b, 0x55));
        assert_eq!(rip.accent, Color::Rgb(0xfa, 0xd0, 0x00));

        let storm = Palette::load(&AppearanceSettings {
            theme: Some("Tokyo Night Storm".to_owned()),
            color_mode: ColorMode::Dark,
        });
        assert_eq!(storm.background, Color::Rgb(0x24, 0x28, 0x3b));
    }

    #[test]
    fn swatch_carries_the_candidate_colors() {
        let rip = ThemePalette::embedded_for_name("rip-and-tear").expect("rip theme");
        assert_eq!(
            Palette::swatch(&rip),
            (
                Color::Rgb(0x2d, 0x2b, 0x55),
                Color::Rgb(0xb8, 0xb2, 0xf2),
                Color::Rgb(0xfa, 0xd0, 0x00),
            )
        );
    }

    #[test]
    fn load_follows_the_appearance_mode() {
        let dark = Palette::load(&AppearanceSettings::default());
        assert_eq!(dark, Palette::default());

        let light = Palette::load(&AppearanceSettings {
            theme: None,
            color_mode: ColorMode::Light,
        });
        assert_eq!(light.background, Color::Rgb(0xef, 0xf1, 0xf5));
        assert_eq!(light.foreground, Color::Rgb(0x4c, 0x4f, 0x69));
    }
}
