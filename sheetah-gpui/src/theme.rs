//! Theme registry in the gpui-starter pattern.
//!
//! Themes are JSON files (see `assets/themes/tokyo-night.json`): a name, a mode, and a
//! `colors` map of palette tokens. The embedded Tokyo Night file is the dark default; at startup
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
    /// The owned accent: transient selection/focus and primary actions.
    pub accent: Hsla,
    /// Text drawn on top of `accent`.
    pub accent_foreground: Hsla,
    /// Secondary labels (overlay 0).
    pub muted_foreground: Hsla,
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
            accent: packed_color(palette.accent),
            accent_foreground: packed_color(palette.accent_foreground),
            muted_foreground: packed_color(palette.muted_foreground),
            danger: packed_color(palette.danger),
            link: packed_color(palette.link),
            code_background: packed_color(palette.code_background),
        }
    }

    /// Parse a theme file. Unrecognized or malformed tokens are skipped, so a partial theme is
    /// still usable; only a broken document as a whole is an error.
    #[cfg(test)]
    pub fn from_json_str(source: &str) -> Result<Self, serde_json::Error> {
        ThemePalette::from_json_str(source).map(|palette| Self::from_palette(&palette))
    }

    /// The embedded default theme: the shipped Tokyo Night JSON.
    #[cfg(test)]
    pub fn default_theme() -> Self {
        Self::from_palette(&ThemePalette::tokyo_night())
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
/// Selection merges the workspace `assets/themes/` directory over the
/// embedded set (see `ThemePalette::from_appearance`): an explicitly
/// requested theme wins, then the preferred default for the mode. The
/// embedded half keeps every shipped theme working in packaged installs
/// where the compile-time directory does not exist.
pub fn init(cx: &mut App, appearance: &AppearanceSettings) {
    let active = Theme::from_palette(&ThemePalette::from_appearance(theme_dir(), appearance));
    cx.set_global(active);
}

/// Every theme the Settings picker offers, as `(stem, palette)` in display
/// order: the embedded themes, with workspace `assets/themes/` files merged
/// over them (see `ThemePalette::available_themes`). Resolved once and
/// cloned per call — the picker asks on every render, and picking a theme
/// still re-resolves through `init`, so a palette edited on disk applies
/// on the next pick/restart like the startup load always has.
pub fn available_themes() -> Vec<(String, Theme)> {
    static CACHE: std::sync::OnceLock<Vec<(String, Theme)>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            ThemePalette::available_themes(theme_dir())
                .into_iter()
                .map(|(stem, palette)| (stem, Theme::from_palette(&palette)))
                .collect()
        })
        .clone()
}

/// Workspace `assets/themes/` directory, resolved from the crate manifest at compile time.
fn theme_dir() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/themes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pick a theme from `dir` for `appearance` through the shared model
    /// directory selection (the production picker uses `from_appearance`,
    /// which merges the embedded set under the directory).
    fn theme_from_dir(dir: &Path, appearance: &AppearanceSettings) -> Option<Theme> {
        ThemePalette::from_dir(dir, appearance).map(|palette| Theme::from_palette(&palette))
    }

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
        assert_eq!(theme.name, "Tokyo Night");
        assert_eq!(theme.mode, ColorMode::Dark);
        assert_eq!(theme.background, color(0x1a1b26));
        assert_eq!(theme.foreground, color(0xc0caf5));
        assert_eq!(theme.panel_background, color(0x16161e));
        assert_eq!(theme.editor_background, color(0x1f2335));
        assert_eq!(theme.surface, color(0x24283b));
        assert_eq!(theme.surface_hover, color(0x292e42));
        assert_eq!(theme.border, color(0x414868));
        assert_eq!(theme.selected, color(0x283457));
        assert_eq!(theme.accent, color(0x7aa2f7));
        assert_eq!(theme.accent_foreground, color(0x1a1b26));
        assert_eq!(theme.muted_foreground, color(0x737aa2));
        assert_eq!(theme.danger, color(0xf7768e));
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
    fn available_themes_lists_the_shipped_set() {
        let themes = available_themes();
        let stems: Vec<&str> = themes.iter().map(|(stem, _)| stem.as_str()).collect();
        for expected in [
            "tokyo-night-day",
            "dracula",
            "burgundy",
            "monokai-pro-ristretto",
            "rip-and-tear",
            "rose-pine-dawn",
        ] {
            assert!(stems.contains(&expected), "missing theme {expected}");
        }
        // The Rip and Tear palette round-trips into GPUI colors.
        let rip = themes
            .iter()
            .find(|(stem, _)| stem == "rip-and-tear")
            .expect("rip and tear listed")
            .1
            .clone();
        assert_eq!(rip.name, "Rip and Tear");
        assert_eq!(rip.background, color(0x2d2b55));
        assert_eq!(rip.accent, color(0xfad000));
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
