use super::theme::{ThemePalette, parse_hex_color};
use crate::settings::{AppearanceSettings, ColorMode};

fn rgba(rgb: u32, alpha: u8) -> u32 {
    (rgb << 8) | alpha as u32
}

#[test]
fn parse_hex_color_parses_six_and_eight_digit_forms() {
    assert_eq!(parse_hex_color("#1e1e2e"), Some(rgba(0x1e1e2e, 0xff)));
    assert_eq!(parse_hex_color("#CDd6F4"), Some(rgba(0xcdd6f4, 0xff)));
    assert_eq!(parse_hex_color("#ffffff14"), Some(0xffffff14));
    assert_eq!(parse_hex_color("1e1e2e"), None);
    assert_eq!(parse_hex_color("#1e1e2"), None);
    assert_eq!(parse_hex_color("#zzzzzz"), None);
}

#[test]
fn fallback_matches_the_embedded_tokyo_night_tokens() {
    let theme = ThemePalette::tokyo_night();
    let fallback = ThemePalette::fallback();
    assert_eq!(theme, fallback);
    assert_eq!(theme.name, "Tokyo Night");
    assert_eq!(theme.mode, ColorMode::Dark);
    assert_eq!(theme.background, rgba(0x1a1b26, 0xff));
    assert_eq!(theme.foreground, rgba(0xc0caf5, 0xff));
    assert_eq!(theme.panel_background, rgba(0x16161e, 0xff));
    assert_eq!(theme.editor_background, rgba(0x1f2335, 0xff));
    assert_eq!(theme.surface, rgba(0x24283b, 0xff));
    assert_eq!(theme.surface_hover, rgba(0x292e42, 0xff));
    assert_eq!(theme.border, rgba(0x414868, 0xff));
    assert_eq!(theme.selected, rgba(0x283457, 0xff));
    assert_eq!(theme.accent, rgba(0x7aa2f7, 0xff));
    assert_eq!(theme.accent_foreground, rgba(0x1a1b26, 0xff));
    assert_eq!(theme.muted_foreground, rgba(0x737aa2, 0xff));
    assert_eq!(theme.danger_background, rgba(0x4d2a33, 0xff));
    assert_eq!(theme.danger, rgba(0xf7768e, 0xff));
    assert_eq!(theme.link, rgba(0x7aa2f7, 0xff));
    assert_eq!(theme.code_background, 0xffffff14);
}

#[test]
fn embedded_latte_is_the_light_counterpart() {
    let theme = ThemePalette::catppuccin_latte();
    assert_eq!(theme.name, "Catppuccin Latte");
    assert_eq!(theme.mode, ColorMode::Light);
    assert_eq!(theme.background, rgba(0xeff1f5, 0xff));
    assert_eq!(theme.foreground, rgba(0x4c4f69, 0xff));
}

#[test]
fn embedded_for_appearance_prefers_the_named_theme_then_the_mode() {
    let named = AppearanceSettings {
        theme: Some("catppuccin-latte".to_owned()),
        color_mode: ColorMode::Dark,
    };
    assert_eq!(
        ThemePalette::embedded_for_appearance(&named).name,
        "Catppuccin Latte"
    );

    let light = AppearanceSettings {
        theme: None,
        color_mode: ColorMode::Light,
    };
    assert_eq!(
        ThemePalette::embedded_for_appearance(&light).mode,
        ColorMode::Light
    );

    // Auto has no OS detection through this path; it falls back to Dark,
    // whose embedded default is Tokyo Night.
    let auto = AppearanceSettings {
        theme: None,
        color_mode: ColorMode::Auto,
    };
    assert_eq!(
        ThemePalette::embedded_for_appearance(&auto).name,
        "Tokyo Night"
    );

    // An explicitly named alternate dark palette wins over the dark default.
    let mocha = AppearanceSettings {
        theme: Some("catppuccin-mocha".to_owned()),
        color_mode: ColorMode::Dark,
    };
    assert_eq!(
        ThemePalette::embedded_for_appearance(&mocha).name,
        "Catppuccin Mocha"
    );
}

#[test]
fn missing_tokens_inherit_from_the_default_palette() {
    let theme = ThemePalette::from_json_str(
        r##"{ "name": "Tiny", "mode": "dark", "colors": { "background": "#000000" } }"##,
    )
    .expect("partial theme should parse");
    assert_eq!(theme.name, "Tiny");
    assert_eq!(theme.background, rgba(0x000000, 0xff));
    assert_eq!(theme.foreground, ThemePalette::fallback().foreground);
    assert_eq!(theme.selected, ThemePalette::fallback().selected);
}

#[test]
fn invalid_tokens_are_skipped_and_invalid_documents_error() {
    let theme = ThemePalette::from_json_str(
        r##"{ "name": "Broken", "mode": "dark", "colors": { "border": "nope", "link": "#4799eb" } }"##,
    )
    .expect("theme with one bad token should still parse");
    assert_eq!(theme.border, ThemePalette::fallback().border);
    assert_eq!(theme.link, rgba(0x4799eb, 0xff));

    assert!(ThemePalette::from_json_str("{ not json }").is_err());
}

#[test]
fn theme_mode_defaults_to_dark_when_absent() {
    let theme = ThemePalette::from_json_str(r##"{ "name": "No Mode", "colors": {} }"##)
        .expect("theme without mode parses");
    assert_eq!(theme.mode, ColorMode::Dark);
}

fn temp_theme_dir(test: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!(
        "sheetah-{test}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).expect("create theme dir");
    root
}

#[test]
fn from_dir_prefers_the_first_parseable_json() {
    let root = temp_theme_dir("theme-test");
    let appearance = AppearanceSettings::default();
    assert!(ThemePalette::from_dir(&root, &appearance).is_none());

    std::fs::write(root.join("b-theme.json"), "{ not json }").expect("write broken theme");
    std::fs::write(
        root.join("a-theme.json"),
        r##"{ "name": "A Theme", "mode": "dark", "colors": { "background": "#010203" } }"##,
    )
    .expect("write custom theme");

    let theme = ThemePalette::from_dir(&root, &appearance).expect("dir theme should load");
    assert_eq!(theme.name, "A Theme");
    assert_eq!(theme.background, rgba(0x010203, 0xff));

    std::fs::remove_dir_all(&root).expect("clean theme dir");
}

#[test]
fn from_dir_selection_follows_color_mode_then_explicit_name() {
    let root = temp_theme_dir("theme-select");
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
        ThemePalette::from_dir(&root, &dark)
            .expect("dark theme")
            .name,
        "Dark One"
    );

    let light = AppearanceSettings {
        theme: None,
        color_mode: ColorMode::Light,
    };
    assert_eq!(
        ThemePalette::from_dir(&root, &light)
            .expect("light theme")
            .name,
        "Light One"
    );

    // Auto has no OS detection through this path; it falls back to Dark
    // rather than matching no theme and landing on the first file alphabetically.
    let auto = AppearanceSettings {
        theme: None,
        color_mode: ColorMode::Auto,
    };
    assert_eq!(
        ThemePalette::from_dir(&root, &auto)
            .expect("auto theme")
            .name,
        "Dark One"
    );

    // An explicit name (theme name or file stem) wins over the mode.
    let named = AppearanceSettings {
        theme: Some("b-light".to_owned()),
        color_mode: ColorMode::Dark,
    };
    assert_eq!(
        ThemePalette::from_dir(&root, &named)
            .expect("named theme")
            .name,
        "Light One"
    );

    // An unknown mode falls back to the first parseable theme.
    std::fs::remove_file(root.join("b-light.json")).expect("remove light theme");
    let missing_light = AppearanceSettings {
        theme: Some("nope".to_owned()),
        color_mode: ColorMode::Light,
    };
    assert_eq!(
        ThemePalette::from_dir(&root, &missing_light)
            .expect("fallback theme")
            .name,
        "Dark One"
    );

    std::fs::remove_dir_all(&root).expect("clean theme dir");
}

#[test]
fn from_dir_prefers_tokyo_night_for_dark_over_alphabetical() {
    let root = temp_theme_dir("theme-preferred");
    // Alphabetically first, but not the preferred dark default.
    std::fs::write(
        root.join("aaa-dark.json"),
        r##"{ "name": "Dark One", "mode": "dark", "colors": {} }"##,
    )
    .expect("write dark theme");
    std::fs::write(
        root.join("tokyo-night.json"),
        r##"{ "name": "Tokyo Night", "mode": "dark", "colors": {} }"##,
    )
    .expect("write preferred theme");

    let dark = AppearanceSettings {
        theme: None,
        color_mode: ColorMode::Dark,
    };
    assert_eq!(
        ThemePalette::from_dir(&root, &dark)
            .expect("dark theme")
            .name,
        "Tokyo Night"
    );

    std::fs::remove_dir_all(&root).expect("clean theme dir");
}
