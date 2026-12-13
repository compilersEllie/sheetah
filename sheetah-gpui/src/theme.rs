//! Theme registry in the gpui-starter pattern.
//!
//! Themes are JSON files (see `assets/themes/catppuccin-mocha.json`): a name, a mode, and a
//! `colors` map of palette tokens. The embedded Catppuccin Mocha file is the default; at startup
//! any `*.json` in the workspace `assets/themes/` directory is preferred, so a palette can be
//! edited without a rebuild. Missing tokens inherit from the default palette.
//!
//! UI code reads colors through [`ActiveTheme`] instead of hardcoding values, so a theme swap
//! restyles every component.

use gpui::{rgb, rgba, App, Global, Hsla};
use sheetah_model::frontend::{AppearanceSettings, ColorMode, ThemePalette};
use std::path::Path;

/// The palette every component renders from.
#[derive(Clone, Debug)]
pub struct Theme {
    pub name: String,
    /// Whether this palette is meant for a light or dark UI.
    #[allow(dead_code)] // read by tests; kept for palette parity with the model
    pub mode: ColorMode,
    /// Window background (Catppuccin base).
    pub background: Hsla,
    /// Default text.
    pub foreground: Hsla,
    /// Sidebar background (crust).
    pub panel_background: Hsla,
    /// Editor and dialog background (mantle).
    pub editor_background: Hsla,
    /// Buttons, list items, inputs (surface 0).
    pub surface: Hsla,
    /// Hovered items and default borders (surface 1).
    pub surface_hover: Hsla,
    /// Borders between panels.
    pub border: Hsla,
    /// Selected list items (surface 2).
    pub selected: Hsla,
    /// Secondary labels (overlay 0).
    pub muted_foreground: Hsla,
    /// Delete-confirmation background.
    pub danger_background: Hsla,
    /// Destructive accents, e.g. the close-button hover.
    pub danger: Hsla,
    /// Markdown link underline.
    pub link: Hsla,
    /// Inline-code background.
    pub code_background: Hsla,
}

/// Six-digit hex to palette color (test assertions).
#[cfg(test)]
fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// A packed model token (`0xRRGGBBAA`) to palette color.
fn packed_color(packed: u32) -> Hsla {
    if packed & 0xff == 0xff {
        rgb(packed >> 8).into()
    } else {
        rgba(packed).into()
    }
}

impl Theme {
    /// Map the shared model palette onto GPUI colors.
    pub fn from_palette(palette: &ThemePalette) -> Self {
        Self {
            name: palette.name.clone(),
            mode: palette.mode,
            background: packed_color(palette.background),
            foreground: packed_color(palette.foreground),
            panel_background: packed_color(palette.panel_background),
            editor_background: packed_color(palette.editor_background),
            surface: packed_color(palette.surface),
            surface_hover: packed_color(palette.surface_hover),
            border: packed_color(palette.border),
            selected: packed_color(palette.selected),
            muted_foreground: packed_color(palette.muted_foreground),
            danger_background: packed_color(palette.danger_background),
            danger: packed_color(palette.danger),
            link: packed_color(palette.link),
            code_background: packed_color(palette.code_background),
        }
    }

    /// The hard-coded palette behind everything: used when the shipped JSON cannot be read and
    /// as the base every custom theme's missing tokens inherit from.
    #[cfg(test)]
    pub fn fallback() -> Self {
        Self::from_palette(&ThemePalette::fallback())
    }

    /// Parse a theme file. Unrecognized or malformed tokens are skipped, so a partial theme is
    /// still usable; only a broken document as a whole is an error.
    #[cfg(test)]
    pub fn from_json_str(source: &str) -> Result<Self, serde_json::Error> {
        ThemePalette::from_json_str(source).map(|palette| Self::from_palette(&palette))
    }

    /// The embedded default theme: the shipped Catppuccin Mocha JSON.
    pub fn default_theme() -> Self {
        Self::from_palette(&ThemePalette::catppuccin_mocha())
    }
}

/// Parse `#rrggbb` or `#rrggbbaa` into a color.
#[cfg(test)]
pub fn hex_color(value: &str) -> Option<Hsla> {
    sheetah_model::frontend::parse_hex_color(value).map(packed_color)
}

impl Global for Theme {}

/// Read the active palette from any context that derefs to [`App`].
pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

/// Install the active theme before the first window renders.
///
/// The embedded default is used as-is; when the workspace `assets/themes/` directory contains
/// JSON files, the palette requested by [`AppearanceSettings`] wins, falling back to the first
/// (alphabetically) theme matching the light/dark mode. Palettes can be swapped by dropping a
/// file in — the same directory-driven flow as the gpui-starter theme system.
pub fn init(cx: &mut App, appearance: &AppearanceSettings) {
    let active = theme_from_dir(theme_dir(), appearance).unwrap_or_else(Theme::default_theme);
    cx.set_global(active);
}

/// Workspace `assets/themes/` directory, resolved from the crate manifest at compile time.
fn theme_dir() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/themes"))
}

/// Pick a theme from `dir` for `appearance`: an explicitly requested theme name (or file stem)
/// wins, otherwise the first alphabetically sorted theme matching the light/dark mode, otherwise
/// the first parseable theme at all. Selection lives in the shared model palette.
fn theme_from_dir(dir: &Path, appearance: &AppearanceSettings) -> Option<Theme> {
    ThemePalette::from_dir(dir, appearance).map(|palette| Theme::from_palette(&palette))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_color_parses_six_and_eight_digit_forms() {
        assert_eq!(hex_color("#1e1e2e"), Some(color(0x1e1e2e)));
        assert_eq!(hex_color("#CDd6F4"), Some(color(0xcdd6f4)));
        let translucent = hex_color("#ffffff14").expect("rgba hex should parse");
        assert!((translucent.a - 20.0 / 255.0).abs() < 1e-4);
        assert_eq!(hex_color("1e1e2e"), None);
        assert_eq!(hex_color("#1e1e2"), None);
        assert_eq!(hex_color("#zzzzzz"), None);
    }

    #[test]
    fn default_theme_matches_the_shipped_json() {
        let theme = Theme::default_theme();
        assert_eq!(theme.name, "Catppuccin Mocha");
        assert_eq!(theme.mode, ColorMode::Dark);
        assert_eq!(theme.background, color(0x1e1e2e));
        assert_eq!(theme.foreground, color(0xcdd6f4));
        assert_eq!(theme.panel_background, color(0x11111b));
        assert_eq!(theme.editor_background, color(0x181825));
        assert_eq!(theme.surface, color(0x313244));
        assert_eq!(theme.surface_hover, color(0x45475a));
        assert_eq!(theme.border, color(0x45475a));
        assert_eq!(theme.selected, color(0x585b70));
        assert_eq!(theme.muted_foreground, color(0x9399b2));
        assert_eq!(theme.danger_background, color(0x6b1e2a));
        assert_eq!(theme.danger, color(0xe81123));
    }

    #[test]
    fn missing_tokens_inherit_from_the_default_palette() {
        let theme = Theme::from_json_str(
            r##"{ "name": "Tiny", "mode": "dark", "colors": { "background": "#000000" } }"##,
        )
        .expect("partial theme should parse");
        assert_eq!(theme.name, "Tiny");
        assert_eq!(theme.background, color(0x000000));
        // Every other token keeps the shipped palette.
        assert_eq!(theme.foreground, Theme::default_theme().foreground);
        assert_eq!(theme.selected, Theme::default_theme().selected);
    }

    #[test]
    fn invalid_tokens_are_skipped_and_invalid_documents_error() {
        let theme = Theme::from_json_str(
            r##"{ "name": "Broken", "mode": "dark", "colors": { "border": "nope", "link": "#4799eb" } }"##,
        )
        .expect("theme with one bad token should still parse");
        assert_eq!(theme.border, Theme::default_theme().border);
        assert_eq!(theme.link, color(0x4799eb));

        assert!(Theme::from_json_str("{ not json }").is_err());
    }

    #[test]
    fn theme_dir_prefers_the_first_parseable_json() {
        let root = std::env::temp_dir().join(format!(
            "sheetah-theme-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create theme dir");

        let appearance = AppearanceSettings::default();
        assert!(theme_from_dir(&root, &appearance).is_none());

        std::fs::write(root.join("b-theme.json"), "{ not json }").expect("write broken theme");
        std::fs::write(
            root.join("a-theme.json"),
            r##"{ "name": "A Theme", "mode": "dark", "colors": { "background": "#010203" } }"##,
        )
        .expect("write custom theme");

        let theme = theme_from_dir(&root, &appearance).expect("dir theme should load");
        assert_eq!(theme.name, "A Theme");
        assert_eq!(theme.background, color(0x010203));

        std::fs::remove_dir_all(&root).expect("clean theme dir");
    }

    #[test]
    fn theme_selection_follows_color_mode_then_explicit_name() {
        let root = std::env::temp_dir().join(format!(
            "sheetah-theme-select-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create theme dir");
        std::fs::write(
            root.join("a-dark.json"),
            r##"{ "name": "Dark One", "mode": "dark", "colors": {} }"##,
        )
        .expect("write dark theme");
        std::fs::write(
            root.join("b-light.json"),
            r##"{ "name": "Light One", "mode": "light", "colors": {} }"##,
        )
        .expect("write light theme");

        let dark = AppearanceSettings {
            theme: None,
            color_mode: ColorMode::Dark,
        };
        assert_eq!(
            theme_from_dir(&root, &dark).expect("dark theme").name,
            "Dark One"
        );

        let light = AppearanceSettings {
            theme: None,
            color_mode: ColorMode::Light,
        };
        assert_eq!(
            theme_from_dir(&root, &light).expect("light theme").name,
            "Light One"
        );

        // Auto has no OS detection on the desktop shell yet; it falls back to Dark
        // rather than matching no theme and landing on the first file alphabetically.
        let auto = AppearanceSettings {
            theme: None,
            color_mode: ColorMode::Auto,
        };
        assert_eq!(
            theme_from_dir(&root, &auto).expect("auto theme").name,
            "Dark One"
        );

        // An explicit name (theme name or file stem) wins over the mode.
        let named = AppearanceSettings {
            theme: Some("b-light".to_owned()),
            color_mode: ColorMode::Dark,
        };
        assert_eq!(
            theme_from_dir(&root, &named).expect("named theme").name,
            "Light One"
        );

        // An unknown mode falls back to the first parseable theme.
        let only_dark = std::fs::remove_file(root.join("b-light.json"));
        assert!(only_dark.is_ok());
        let missing_light = AppearanceSettings {
            theme: Some("nope".to_owned()),
            color_mode: ColorMode::Light,
        };
        assert_eq!(
            theme_from_dir(&root, &missing_light)
                .expect("fallback theme")
                .name,
            "Dark One"
        );

        std::fs::remove_dir_all(&root).expect("clean theme dir");
    }

    #[test]
    fn theme_mode_defaults_to_dark_when_absent() {
        let theme = Theme::from_json_str(r##"{ "name": "No Mode", "colors": {} }"##)
            .expect("theme without mode parses");
        assert_eq!(theme.mode, ColorMode::Dark);

        let light = Theme::from_json_str(r##"{ "name": "Light", "mode": "light", "colors": {} }"##)
            .expect("light theme parses");
        assert_eq!(light.mode, ColorMode::Light);
    }
}
