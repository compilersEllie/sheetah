use crate::i18n::{self, Catalog};

#[test]
fn english_catalog_parses_and_contains_all_declared_keys() {
    let en = i18n::english_catalog();
    assert_eq!(en.locale(), "en");
    assert!(!en.is_empty());
    for key in i18n::keys::ALL {
        assert!(en.get(key).is_some(), "missing English i18n key: {key}");
        assert!(
            !en.get(key).unwrap().is_empty(),
            "empty English i18n key: {key}"
        );
    }
}

#[test]
fn lookup_falls_back_to_english_then_key() {
    assert_eq!(
        i18n::t("en", i18n::keys::TUI_STATUS_HELP),
        "Press ? for help, q to quit"
    );
    assert_eq!(
        i18n::t("pt-BR", i18n::keys::TUI_STATUS_HELP),
        "Press ? for help, q to quit"
    );
    assert_eq!(i18n::t("pt-BR", "missing.key"), "missing.key");
}

#[test]
fn interpolation_replaces_named_args() {
    let out = i18n::tf("en", i18n::keys::TUI_PROMPT_RENAME, &[("value", "budget")]);
    assert_eq!(out, "Rename to: budget_");
}

#[test]
fn catalog_rejects_non_object_and_non_string_values() {
    assert!(Catalog::from_json("bad", "[]").is_err());
    assert!(Catalog::from_json("bad", "{\"a\":1}").is_err());
}

#[test]
fn locale_resolution_uses_detected_for_auto() {
    use crate::settings::LocalePreference;
    assert_eq!(i18n::resolve_locale(&LocalePreference::Auto, None), "en");
    assert_eq!(
        i18n::resolve_locale(&LocalePreference::Auto, Some("pt-BR")),
        "pt-BR"
    );
    assert_eq!(
        i18n::resolve_locale(&LocalePreference::Tag("fr".to_owned()), Some("pt-BR")),
        "fr"
    );
}
