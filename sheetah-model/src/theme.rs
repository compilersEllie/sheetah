//! Shared theme palette: the platform-neutral form of the JSON themes in
//! `assets/themes/`. The shipped set is the Tokyo Night family (Night, the
//! dark default, plus Storm/Moon/Day), every Catppuccin flavor, a selection
//! of widely used themes (Dracula, One Dark, Gruvbox, Nord, Solarized,
//! Rosé Pine, Night Owl), the reds (Burgundy, Monokai Pro Ristretto), and
//! Rip and Tear, the purple Shades of Purple palette from
//! `erwstout/ripntear-vscode`. Every shipped theme is embedded
//! ([`ThemePalette::embedded_themes`]) so packaged shells work without the
//! workspace directory; user-supplied files dropped into `assets/themes/`
//! merge over the embedded set ([`ThemePalette::available_themes`]).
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
/// The embedded Tokyo Night Storm theme.
pub const TOKYO_NIGHT_STORM_JSON: &str = include_str!("../../assets/themes/tokyo-night-storm.json");
/// The embedded Tokyo Night Moon theme.
pub const TOKYO_NIGHT_MOON_JSON: &str = include_str!("../../assets/themes/tokyo-night-moon.json");
/// The embedded Tokyo Night Day theme (light).
pub const TOKYO_NIGHT_DAY_JSON: &str = include_str!("../../assets/themes/tokyo-night-day.json");
/// The embedded Catppuccin Mocha theme (alternate dark palette).
pub const CATPPUCCIN_MOCHA_JSON: &str = include_str!("../../assets/themes/catppuccin-mocha.json");
/// The embedded Catppuccin Frappé theme.
pub const CATPPUCCIN_FRAPPE_JSON: &str = include_str!("../../assets/themes/catppuccin-frappe.json");
/// The embedded Catppuccin Macchiato theme.
pub const CATPPUCCIN_MACCHIATO_JSON: &str =
    include_str!("../../assets/themes/catppuccin-macchiato.json");
/// The embedded Catppuccin Latte theme (light counterpart).
pub const CATPPUCCIN_LATTE_JSON: &str = include_str!("../../assets/themes/catppuccin-latte.json");
/// The embedded Dracula theme.
pub const DRACULA_JSON: &str = include_str!("../../assets/themes/dracula.json");
/// The embedded One Dark theme.
pub const ONE_DARK_JSON: &str = include_str!("../../assets/themes/one-dark.json");
/// The embedded Gruvbox Dark theme.
pub const GRUVBOX_DARK_JSON: &str = include_str!("../../assets/themes/gruvbox-dark.json");
/// The embedded Nord theme.
pub const NORD_JSON: &str = include_str!("../../assets/themes/nord.json");
/// The embedded Solarized Dark theme.
pub const SOLARIZED_DARK_JSON: &str = include_str!("../../assets/themes/solarized-dark.json");
/// The embedded Solarized Light theme.
pub const SOLARIZED_LIGHT_JSON: &str = include_str!("../../assets/themes/solarized-light.json");
/// The embedded Rosé Pine theme.
pub const ROSE_PINE_JSON: &str = include_str!("../../assets/themes/rose-pine.json");
/// The embedded Rosé Pine Moon theme.
pub const ROSE_PINE_MOON_JSON: &str = include_str!("../../assets/themes/rose-pine-moon.json");
/// The embedded Rosé Pine Dawn theme (light).
pub const ROSE_PINE_DAWN_JSON: &str = include_str!("../../assets/themes/rose-pine-dawn.json");
/// The embedded Night Owl theme.
pub const NIGHT_OWL_JSON: &str = include_str!("../../assets/themes/night-owl.json");
/// The embedded Burgundy theme (deep wine red).
pub const BURGUNDY_JSON: &str = include_str!("../../assets/themes/burgundy.json");
/// The embedded Monokai Pro Ristretto theme (warm burgundy-brown).
pub const MONOKAI_PRO_RISTRETTO_JSON: &str =
    include_str!("../../assets/themes/monokai-pro-ristretto.json");
/// The embedded Rip and Tear theme (purple Shades of Purple palette).
pub const RIP_AND_TEAR_JSON: &str = include_str!("../../assets/themes/rip-and-tear.json");

/// Every shipped theme as `(file stem, JSON)`, in settings-UI display order.
/// The stems are the stable identifiers persisted in `appearance.theme`;
/// display names live in each JSON file.
pub const EMBEDDED_THEMES: &[(&str, &str)] = &[
    ("tokyo-night", TOKYO_NIGHT_JSON),
    ("tokyo-night-storm", TOKYO_NIGHT_STORM_JSON),
    ("tokyo-night-moon", TOKYO_NIGHT_MOON_JSON),
    ("tokyo-night-day", TOKYO_NIGHT_DAY_JSON),
    ("catppuccin-mocha", CATPPUCCIN_MOCHA_JSON),
    ("catppuccin-frappe", CATPPUCCIN_FRAPPE_JSON),
    ("catppuccin-macchiato", CATPPUCCIN_MACCHIATO_JSON),
    ("catppuccin-latte", CATPPUCCIN_LATTE_JSON),
    ("dracula", DRACULA_JSON),
    ("one-dark", ONE_DARK_JSON),
    ("gruvbox-dark", GRUVBOX_DARK_JSON),
    ("nord", NORD_JSON),
    ("solarized-dark", SOLARIZED_DARK_JSON),
    ("solarized-light", SOLARIZED_LIGHT_JSON),
    ("rose-pine", ROSE_PINE_JSON),
    ("rose-pine-moon", ROSE_PINE_MOON_JSON),
    ("rose-pine-dawn", ROSE_PINE_DAWN_JSON),
    ("night-owl", NIGHT_OWL_JSON),
    ("burgundy", BURGUNDY_JSON),
    ("monokai-pro-ristretto", MONOKAI_PRO_RISTRETTO_JSON),
    ("rip-and-tear", RIP_AND_TEAR_JSON),
];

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

    /// Every embedded theme as `(stem, palette)`, in display order. The
    /// shipped set is immutable, so it is parsed once and cloned per call
    /// (settings UIs ask on every render).
    pub fn embedded_themes() -> Vec<(String, Self)> {
        static CACHE: std::sync::OnceLock<Vec<(String, ThemePalette)>> = std::sync::OnceLock::new();
        CACHE
            .get_or_init(|| {
                EMBEDDED_THEMES
                    .iter()
                    .map(|(stem, json)| {
                        (
                            (*stem).to_owned(),
                            Self::from_json_str(json).unwrap_or_else(|_| Self::fallback()),
                        )
                    })
                    .collect()
            })
            .clone()
    }

    /// The embedded palette named by a theme stem or display name
    /// (case-insensitive), if one ships under that name. Two common aliases
    /// resolve too: `tokyo-night-light` (the VS Code name for Tokyo Night
    /// Day) and `shades-of-purple`/`ripntear` (Rip and Tear's upstream).
    pub fn embedded_for_name(requested: &str) -> Option<Self> {
        let alias = match requested.to_ascii_lowercase().as_str() {
            "tokyo-night-light" => Some("tokyo-night-day"),
            "shades-of-purple" | "ripntear" => Some("rip-and-tear"),
            _ => None,
        };
        Self::embedded_themes()
            .into_iter()
            .find(|(stem, theme)| {
                stem.eq_ignore_ascii_case(requested)
                    || theme.name.eq_ignore_ascii_case(requested)
                    || alias == Some(stem.as_str())
            })
            .map(|(_, theme)| theme)
    }

    /// The embedded palette for an appearance when no theme directory
    /// yielded one: an explicitly named embedded theme wins, otherwise the
    /// requested mode (Auto falls back to Dark, matching [`Self::from_dir`]
    /// — frontends following this helper do no OS-appearance detection).
    pub fn embedded_for_appearance(appearance: &AppearanceSettings) -> Self {
        if let Some(requested) = &appearance.theme
            && let Some(theme) = Self::embedded_for_name(requested)
        {
            return theme;
        }
        match appearance.color_mode {
            ColorMode::Light => Self::catppuccin_latte(),
            ColorMode::Auto | ColorMode::Dark => Self::tokyo_night(),
        }
    }

    /// Every theme a settings UI should offer: the embedded themes in
    /// display order, with any parseable `*.json` file in `dir` replacing
    /// the embedded theme of the same stem in place, and directory-only
    /// themes appended in filename order. A missing/unreadable directory
    /// yields just the embedded set, so packaged shells still list — and
    /// load — every shipped theme.
    pub fn available_themes(dir: &Path) -> Vec<(String, Self)> {
        let mut themes = Self::embedded_themes();
        for (stem, theme) in Self::dir_themes(dir) {
            if let Some(existing) = themes
                .iter_mut()
                .find(|(known, _)| known.eq_ignore_ascii_case(&stem))
            {
                *existing = (stem, theme);
            } else {
                themes.push((stem, theme));
            }
        }
        themes
    }

    /// The palette for `appearance` across the directory and embedded
    /// sets: an explicitly requested theme (stem or display name) wins,
    /// then the preferred default for the mode (`tokyo-night` for Dark,
    /// `catppuccin-latte` for Light), then the first theme matching the
    /// mode, then the first theme at all. Auto resolves to Dark (no
    /// OS-appearance detection through this path).
    pub fn from_appearance(dir: &Path, appearance: &AppearanceSettings) -> Self {
        Self::select_theme(&Self::available_themes(dir), appearance).unwrap_or_else(Self::fallback)
    }

    /// The shared selection rule behind [`Self::from_dir`] and
    /// [`Self::from_appearance`].
    fn select_theme(themes: &[(String, Self)], appearance: &AppearanceSettings) -> Option<Self> {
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
        themes.first().map(|(_, theme)| theme.clone())
    }

    /// Every parseable `*.json` theme in `dir`, sorted by path.
    fn dir_themes(dir: &Path) -> Vec<(String, Self)> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map(|read| {
                read.filter_map(|entry| entry.ok())
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        entries.sort();
        entries
            .into_iter()
            .filter_map(|path| {
                let stem = path.file_stem()?.to_str()?.to_owned();
                let source = std::fs::read_to_string(&path).ok()?;
                let theme = Self::from_json_str(&source).ok()?;
                Some((stem, theme))
            })
            .collect()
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
        Self::select_theme(&Self::dir_themes(dir), appearance)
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
