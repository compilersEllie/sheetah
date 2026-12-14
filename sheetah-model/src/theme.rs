//! Shared theme palette: the platform-neutral form of the JSON themes in
//! `assets/themes/` (Tokyo Night, the dark default; Catppuccin Mocha/Latte
//! and any user-supplied files).
//!
//! GPUI maps these tokens to `Hsla`, the TUI to truecolor `Rgb`; parsing,
//! fallback inheritance, and directory selection live here once so every
//! shell renders from the same palette. Tokens are packed RGBA
//! (`0xRRGGBBAA`); opaque tokens carry alpha `0xFF`. The one translucent
//! shipped token is `code.background` (`#ffffff14` on Mocha).

use crate::settings::{AppearanceSettings, ColorMode};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;

/// The embedded Tokyo Night theme (the shipped dark default).
pub const TOKYO_NIGHT_JSON: &str = include_str!("../../assets/themes/tokyo-night.json");
/// The embedded Catppuccin Mocha theme (alternate dark palette).
pub const CATPPUCCIN_MOCHA_JSON: &str = include_str!("../../assets/themes/catppuccin-mocha.json");
/// The embedded Catppuccin Latte theme (light counterpart).
pub const CATPPUCCIN_LATTE_JSON: &str = include_str!("../../assets/themes/catppuccin-latte.json");

/// One palette token: packed RGBA (`0xRRGGBBAA`).
pub type ThemeColor = u32;

const fn rgba(rgb: u32, alpha: u8) -> ThemeColor {
    (rgb << 8) | alpha as u32
}

/// The palette every frontend renders from. Field names mirror the JSON
/// token keys in `assets/themes/*.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemePalette {
    pub name: String,
    pub mode: ColorMode,
    /// Window background (Catppuccin base).
    pub background: ThemeColor,
    /// Default text.
    pub foreground: ThemeColor,
    /// Sidebar background (crust).
    pub panel_background: ThemeColor,
    /// Editor and dialog background (mantle).
    pub editor_background: ThemeColor,
    /// Buttons, list items, inputs (surface 0).
    pub surface: ThemeColor,
    /// Hovered items and default borders (surface 1).
    pub surface_hover: ThemeColor,
    /// Borders between panels.
    pub border: ThemeColor,
    /// Selected list items (surface 2).
    pub selected: ThemeColor,
    /// The owned accent (Catppuccin orange/peach): transient selection and focus —
    /// the selected cell, palette/search highlights, primary actions — as opposed
    /// to `selected`, which marks persistent places (active tab, drawer rows).
    /// See `docs/branding.md`.
    pub accent: ThemeColor,
    /// Text drawn on top of [`Self::accent`].
    pub accent_foreground: ThemeColor,
    /// Secondary labels (overlay 0).
    pub muted_foreground: ThemeColor,
    /// Delete-confirmation background.
    pub danger_background: ThemeColor,
    /// Destructive accents, e.g. the close-button hover.
    pub danger: ThemeColor,
    /// Markdown link underline.
    pub link: ThemeColor,
    /// Inline-code background.
    pub code_background: ThemeColor,
}

impl ThemePalette {
    /// The hard-coded palette behind everything: used when an embedded JSON
    /// cannot be read and as the base every custom theme's missing tokens
    /// inherit from. Values match the shipped Tokyo Night JSON.
    pub fn fallback() -> Self {
        Self {
            name: "Tokyo Night".to_owned(),
            mode: ColorMode::Dark,
            background: rgba(0x1a1b26, 0xff),
            foreground: rgba(0xc0caf5, 0xff),
            panel_background: rgba(0x16161e, 0xff),
            editor_background: rgba(0x1f2335, 0xff),
            surface: rgba(0x24283b, 0xff),
            surface_hover: rgba(0x292e42, 0xff),
            border: rgba(0x414868, 0xff),
            selected: rgba(0x283457, 0xff),
            accent: rgba(0x7aa2f7, 0xff),
            accent_foreground: rgba(0x1a1b26, 0xff),
            muted_foreground: rgba(0x737aa2, 0xff),
            danger_background: rgba(0x4d2a33, 0xff),
            danger: rgba(0xf7768e, 0xff),
            link: rgba(0x7aa2f7, 0xff),
            code_background: rgba(0xffffff, 0x14),
        }
    }

    /// The embedded default dark theme, Tokyo Night.
    pub fn tokyo_night() -> Self {
        Self::from_json_str(TOKYO_NIGHT_JSON).unwrap_or_else(|_| Self::fallback())
    }

    /// The embedded alternate dark theme, Catppuccin Mocha.
    pub fn catppuccin_mocha() -> Self {
        Self::from_json_str(CATPPUCCIN_MOCHA_JSON).unwrap_or_else(|_| Self::fallback())
    }

    /// The embedded light theme, Catppuccin Latte.
    pub fn catppuccin_latte() -> Self {
        Self::from_json_str(CATPPUCCIN_LATTE_JSON).unwrap_or_else(|_| Self::fallback())
    }

    /// The embedded palette for an appearance when no theme directory
    /// yielded one: an explicitly named embedded theme wins, otherwise the
    /// requested mode (Auto falls back to Dark, matching [`Self::from_dir`]
    /// — frontends following this helper do no OS-appearance detection).
    pub fn embedded_for_appearance(appearance: &AppearanceSettings) -> Self {
        if let Some(requested) = &appearance.theme {
            let tokyo = Self::tokyo_night();
            if requested.eq_ignore_ascii_case("tokyo-night")
                || requested.eq_ignore_ascii_case(&tokyo.name)
            {
                return tokyo;
            }
            let mocha = Self::catppuccin_mocha();
            if requested.eq_ignore_ascii_case("catppuccin-mocha")
                || requested.eq_ignore_ascii_case(&mocha.name)
            {
                return mocha;
            }
            let latte = Self::catppuccin_latte();
            if requested.eq_ignore_ascii_case("catppuccin-latte")
                || requested.eq_ignore_ascii_case(&latte.name)
            {
                return latte;
            }
        }
        match appearance.color_mode {
            ColorMode::Light => Self::catppuccin_latte(),
            ColorMode::Auto | ColorMode::Dark => Self::tokyo_night(),
        }
    }

    /// Parse a theme file. Unrecognized or malformed tokens are skipped, so
    /// a partial theme is still usable; only a broken document as a whole
    /// is an error. Missing tokens inherit from [`Self::fallback`].
    pub fn from_json_str(source: &str) -> Result<Self, serde_json::Error> {
        let file: ThemeFile = serde_json::from_str(source)?;
        let mut theme = Self::fallback();
        theme.name = file.name;
        theme.mode = file.mode;
        for (key, value) in &file.colors {
            let Some(parsed) = parse_hex_color(value) else {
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
                "accent" => theme.accent = parsed,
                "accent.foreground" => theme.accent_foreground = parsed,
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

    /// Pick a theme from `dir` for `appearance`: an explicitly requested
    /// theme name (or file stem) wins, otherwise the preferred default for
    /// the mode (`tokyo-night` for Dark, `catppuccin-latte` for Light),
    /// otherwise the first alphabetically sorted theme matching the mode,
    /// otherwise the first parseable theme at all. Auto resolves to Dark
    /// (no OS-appearance detection is available through this path).
    pub fn from_dir(dir: &Path, appearance: &AppearanceSettings) -> Option<Self> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect();
        entries.sort();
        let themes: Vec<(String, Self)> = entries
            .into_iter()
            .filter_map(|path| {
                let stem = path.file_stem()?.to_str()?.to_owned();
                let source = std::fs::read_to_string(&path).ok()?;
                let theme = Self::from_json_str(&source).ok()?;
                Some((stem, theme))
            })
            .collect();

        if let Some(requested) = &appearance.theme
            && let Some((_, theme)) = themes.iter().find(|(stem, theme)| {
                stem.eq_ignore_ascii_case(requested) || theme.name.eq_ignore_ascii_case(requested)
            })
        {
            return Some(theme.clone());
        }
        let wanted = match appearance.color_mode {
            ColorMode::Auto => ColorMode::Dark,
            mode => mode,
        };
        let preferred_stem = match wanted {
            ColorMode::Light => "catppuccin-latte",
            _ => "tokyo-night",
        };
        if let Some((_, theme)) = themes
            .iter()
            .find(|(stem, _)| stem.eq_ignore_ascii_case(preferred_stem))
        {
            return Some(theme.clone());
        }
        if let Some((_, theme)) = themes.iter().find(|(_, theme)| theme.mode == wanted) {
            return Some(theme.clone());
        }
        themes.into_iter().next().map(|(_, theme)| theme)
    }
}

#[derive(Deserialize)]
struct ThemeFile {
    name: String,
    #[serde(default)]
    mode: ColorMode,
    colors: HashMap<String, String>,
}

/// Parse `#rrggbb` or `#rrggbbaa` into packed RGBA (`0xRRGGBBAA`).
pub fn parse_hex_color(value: &str) -> Option<ThemeColor> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 && hex.len() != 8 {
        return None;
    }
    let parsed = u32::from_str_radix(hex, 16).ok()?;
    Some(if hex.len() == 6 {
        rgba(parsed, 0xff)
    } else {
        parsed
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_tokens_parse_from_json() {
        let theme = ThemePalette::from_json_str(
            r##"{ "name": "T", "mode": "dark", "colors": { "accent": "#f9e2af", "accent.foreground": "#1e1e2e" } }"##,
        )
        .expect("theme should parse");
        assert_eq!(theme.accent, rgba(0xf9e2af, 0xff));
        assert_eq!(theme.accent_foreground, rgba(0x1e1e2e, 0xff));
    }

    #[test]
    fn missing_accent_tokens_inherit_from_fallback() {
        let theme = ThemePalette::from_json_str(
            r##"{ "name": "T", "mode": "dark", "colors": { "background": "#000000" } }"##,
        )
        .expect("theme should parse");
        assert_eq!(theme.accent, ThemePalette::fallback().accent);
        assert_eq!(
            theme.accent_foreground,
            ThemePalette::fallback().accent_foreground
        );
    }

    #[test]
    fn embedded_themes_carry_their_accent() {
        assert_eq!(ThemePalette::tokyo_night().accent, rgba(0x7aa2f7, 0xff));
        assert_eq!(
            ThemePalette::catppuccin_mocha().accent,
            rgba(0xf9e2af, 0xff)
        );
        assert_eq!(
            ThemePalette::catppuccin_latte().accent,
            rgba(0xfe640b, 0xff)
        );
    }
}
