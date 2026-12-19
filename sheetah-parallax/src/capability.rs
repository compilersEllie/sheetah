//! Capability declaration for the Parallax (Android) shell (contract
//! Phase 1b; see `docs/contract_plan.md`).
//!
//! This type only declares which capability groups the shell implements,
//! matching the Parallax column of the frontend capability matrix in
//! `docs/feature_status.md` (✅ cells only — 🚧 partial and ⏳ gaps tracked
//! in `docs/tasks.md` §1.1 are not supported). The Phase 2 probe harness
//! consumes declarations like this one. Notably unclaimed despite partial
//! presence: table management (no dedicated switcher chrome), column
//! schema (manual override only), views (named views ship; sort/filter
//! chrome does not), CSV (document picker ships; workspace browsing is
//! limited), command palette, file dialog (document picker only, no
//! folder picker), and the workspace tree (shell-local synthetic model).

use sheetah_model::frontend::{Frontend, FrontendFeature};

/// Declaration for the Parallax shell.
#[allow(dead_code)] // consumed by tests now and the Phase 2 probe harness
pub struct ParallaxFrontend;

/// Parallax's ✅ cells in the frontend capability matrix, in matrix order.
#[allow(dead_code)] // consumed through ParallaxFrontend by tests and the probe harness
const PARALLAX_FEATURES: &[FrontendFeature] = &[
    FrontendFeature::Grid,
    FrontendFeature::CellEditing,
    FrontendFeature::ColumnEditor,
    FrontendFeature::TableTags,
    FrontendFeature::NotesBrowse,
    FrontendFeature::NotesEdit,
    FrontendFeature::NotesSearch,
];

impl Frontend for ParallaxFrontend {
    fn name(&self) -> &'static str {
        "parallax"
    }

    fn supported_features(&self) -> &'static [FrontendFeature] {
        PARALLAX_FEATURES
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feature_status_md() -> String {
        std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../docs/feature_status.md"
        ))
        .expect("read docs/feature_status.md")
    }

    #[test]
    fn parallax_declares_exactly_its_matrix_capabilities() {
        let frontend = ParallaxFrontend;
        let ids: Vec<&str> = frontend
            .supported_features()
            .iter()
            .map(|feature| feature.id())
            .collect();
        assert_eq!(
            ids,
            [
                "grid",
                "cell-editing",
                "column-editor",
                "table-tags",
                "notes-browse",
                "notes-edit",
                "notes-search",
            ]
        );
        assert!(frontend.supports(FrontendFeature::ColumnEditor));
        assert!(frontend.supports(FrontendFeature::TableTags));
        assert!(frontend.supports(FrontendFeature::NotesSearch));
        assert!(
            !frontend.supports(FrontendFeature::TableManagement),
            "Parallax has no dedicated table switcher chrome yet"
        );
        assert!(!frontend.supports(FrontendFeature::Views));
    }

    #[test]
    #[should_panic(expected = "feat: views not implemented for parallax")]
    fn parallax_require_panics_for_unlisted_feature() {
        ParallaxFrontend.require(FrontendFeature::Views);
    }

    #[test]
    fn parallax_declaration_passes_conformance_check() {
        let frontend = ParallaxFrontend;
        sheetah_conformance::check_frontend(&frontend);
        sheetah_conformance::check_frontend_matches_matrix(&frontend, &feature_status_md());
    }
}
