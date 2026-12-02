//! Theme registry in the gpui-starter pattern.
//!
//! Themes are JSON files (see `assets/themes/catppuccin-mocha.json`): a name, a mode, and a
//! `colors` map of palette tokens. The embedded Catppuccin Mocha file is the default; at startup
//! any `*.json` in the workspace `assets/themes/` directory is preferred, so a palette can be
//! edited without a rebuild. Missing tokens inherit from the default palette.
//!
//! UI code reads colors through [`ActiveTheme`] instead of hardcoding values, so a theme swap
//! restyles every component.

use gpui::{hsla, rgb, rgba, App, Global, Hsla};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;

/// The palette every component renders from.
#[derive(Clone, Debug)]
pub struct Theme {
    pub name: String,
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

/// The shipped theme, also the fallback for every missing token.
pub const CATPPUCCIN_MOCHA_JSON: &str = include_str!("../../assets/themes/catppuccin-mocha.json");

/// Six-digit hex to palette color.
fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

impl Theme {
    /// The hard-coded palette behind everything: used when the shipped JSON cannot be read and
    /// as the base every custom theme's missing tokens inherit from.
    pub fn fallback() -> Self {
        Self {
            name: "Catppuccin Mocha".to_owned(),
            background: color(0x1e1e2e),
            foreground: color(0xcdd6f4),
            panel_background: color(0x11111b),
            editor_background: color(0x181825),
            surface: color(0x313244),
            surface_hover: color(0x45475a),
            border: color(0x45475a),
            selected: color(0x585b70),
            muted_foreground: color(0x9399b2),
            danger_background: color(0x6b1e2a),
            danger: color(0xe81123),
            link: hsla(210.0 / 360.0, 0.8, 0.6, 1.0),
            code_background: hsla(0.0, 0.0, 1.0, 0.08),
        }
    }

    /// Parse a theme file. Unrecognized or malformed tokens are skipped, so a partial theme is
    /// still usable; only a broken document as a whole is an error.
    pub fn from_json_str(source: &str) -> Result<Self, serde_json::Error> {
        let file: ThemeFile = serde_json::from_str(source)?;
        let mut theme = Self::fallback();
        theme.name = file.name;
        for (key, value) in &file.colors {
            let Some(parsed) = hex_color(value) else {
                continue;
            };
            match key.as_str() {
                "background" => theme.background = parsed,
                "foreground" => theme.foreground = parsed,
                "panel.background" => theme.panel_background = parsed,
                "editor.background" => theme.editor_background = parsed,
                "surface.background" => theme.surface = parsed,
                "surface.hover" => theme.surface_hover = parsed,
                "border" => theme.border = parsed,
                "selected.background" => theme.selected = parsed,
                "muted.foreground" => theme.muted_foreground = parsed,
                "danger.background" => theme.danger_background = parsed,
                "base.red" => theme.danger = parsed,
                "link" => theme.link = parsed,
                "code.background" => theme.code_background = parsed,
                _ => {}
            }
        }
        Ok(theme)
    }

    /// The embedded default theme: the shipped Catppuccin Mocha JSON.
    pub fn default_theme() -> Self {
        Self::from_json_str(CATPPUCCIN_MOCHA_JSON).unwrap_or_else(|_| Self::fallback())
    }
}

#[derive(Deserialize)]
struct ThemeFile {
    name: String,
    #[serde(default)]
    #[allow(dead_code)] // Mode is documented in the JSON schema; the app itself is dark-only.
    mode: String,
    colors: HashMap<String, String>,
}

/// Parse `#rrggbb` or `#rrggbbaa` into a color.
pub fn hex_color(value: &str) -> Option<Hsla> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 && hex.len() != 8 {
        return None;
    }
    let parsed = u32::from_str_radix(hex, 16).ok()?;
    if hex.len() == 6 {
        Some(rgb(parsed).into())
    } else {
        // gpui's rgba() reads the bytes big-endian: red, green, blue, then alpha last.
        Some(rgba(parsed).into())
    }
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
/// JSON files, the first (alphabetically) that parses wins, so palettes can be swapped by
/// dropping a file in — the same directory-driven flow as the gpui-starter theme system.
pub fn init(cx: &mut App) {
    let active = theme_from_dir(theme_dir()).unwrap_or_else(Theme::default_theme);
    cx.set_global(active);
}

/// Workspace `assets/themes/` directory, resolved from the crate manifest at compile time.
fn theme_dir() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/themes"))
}

/// Pick the first alphabetically sorted parseable `*.json` theme in `dir`.
fn theme_from_dir(dir: &Path) -> Option<Theme> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    entries.sort();
    for path in entries {
        if let Ok(source) = std::fs::read_to_string(&path) {
            if let Ok(theme) = Theme::from_json_str(&source) {
                return Some(theme);
            }
        }
    }
    None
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

        assert!(theme_from_dir(&root).is_none());

        std::fs::write(root.join("b-theme.json"), "{ not json }").expect("write broken theme");
        std::fs::write(
            root.join("a-theme.json"),
            r##"{ "name": "A Theme", "mode": "dark", "colors": { "background": "#010203" } }"##,
        )
        .expect("write custom theme");

        let theme = theme_from_dir(&root).expect("dir theme should load");
        assert_eq!(theme.name, "A Theme");
        assert_eq!(theme.background, color(0x010203));

        std::fs::remove_dir_all(&root).expect("clean theme dir");
    }
}
