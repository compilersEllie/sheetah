//! Capability declaration for the headless CLI frontend (contract Phase 1b;
//! see `docs/contract_plan.md`).
//!
//! The CLI logic itself stays in `cli.rs`; this type only declares which
//! capability groups the CLI implements, matching its column in the frontend
//! capability matrix in `docs/feature_status.md` (✅ cells only — 🚧 partial
//! and ➖ do not count as supported). The Phase 2 probe harness consumes
//! declarations like this one.

use sheetah_model::frontend::{Frontend, FrontendFeature};

/// Declaration for the headless `sheetah-tui` CLI commands.
#[allow(dead_code)] // consumed by tests now and the Phase 2 probe harness
pub struct CliFrontend;

impl Frontend for CliFrontend {
    fn name(&self) -> &'static str {
        "cli"
    }

    fn supported_features(&self) -> &'static [FrontendFeature] {
        &[
            FrontendFeature::TableManagement,
            FrontendFeature::NotesBrowse,
            FrontendFeature::Quit,
        ]
    }
}

/// Declaration for the interactive terminal shell.
#[allow(dead_code)] // consumed by tests now and the Phase 2 probe harness
pub struct TuiFrontend;

/// The TUI's ✅ cells in the frontend capability matrix, in matrix order.
/// Partial (🚧) and not-applicable (➖) cells are not supported.
#[allow(dead_code)] // consumed through TuiFrontend by tests and the probe harness
const TUI_FEATURES: &[FrontendFeature] = &[
    FrontendFeature::Grid,
    FrontendFeature::CellEditing,
    FrontendFeature::TableManagement,
    FrontendFeature::ColumnSchema,
    FrontendFeature::ColumnEditor,
    FrontendFeature::Views,
    FrontendFeature::TableTags,
    FrontendFeature::Csv,
    FrontendFeature::CommandPalette,
    FrontendFeature::NotesBrowse,
    FrontendFeature::NotesEdit,
    FrontendFeature::NotesSearch,
    FrontendFeature::Quit,
    FrontendFeature::WorkspaceTree,
];

impl Frontend for TuiFrontend {
    fn name(&self) -> &'static str {
        "tui"
    }

    fn supported_features(&self) -> &'static [FrontendFeature] {
        TUI_FEATURES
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
    fn cli_declares_exactly_its_matrix_capabilities() {
        let frontend = CliFrontend;
        let ids: Vec<&str> = frontend
            .supported_features()
            .iter()
            .map(|feature| feature.id())
            .collect();
        // `table-management`, `notes-browse` (list/show/links/backlinks), and
        // `quit` are the CLI's ✅ cells in the frontend capability matrix
        // (`grid` is ➖, `command-palette` and `notes-search` are 🚧 partial —
        // neither counts as supported).
        assert_eq!(ids, ["table-management", "notes-browse", "quit"]);
        assert!(frontend.supports(FrontendFeature::TableManagement));
        assert!(frontend.supports(FrontendFeature::NotesBrowse));
        assert!(frontend.supports(FrontendFeature::Quit));
        assert!(
            !frontend.supports(FrontendFeature::NotesSearch),
            "CLI has full-text search but no quick switcher"
        );
        assert!(!frontend.supports(FrontendFeature::Grid));
        assert!(!frontend.supports(FrontendFeature::CommandPalette));
    }

    #[test]
    #[should_panic(expected = "feat: grid not implemented for cli")]
    fn cli_require_panics_for_unlisted_feature() {
        CliFrontend.require(FrontendFeature::Grid);
    }

    #[test]
    fn cli_declaration_passes_conformance_check() {
        let frontend = CliFrontend;
        sheetah_conformance::check_frontend(&frontend);
        sheetah_conformance::check_frontend_matches_matrix(&frontend, &feature_status_md());
    }

    #[test]
    fn tui_declares_exactly_its_matrix_capabilities() {
        let frontend = TuiFrontend;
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
                "table-management",
                "column-schema",
                "column-editor",
                "views",
                "table-tags",
                "csv",
                "command-palette",
                "notes-browse",
                "notes-edit",
                "notes-search",
                "quit",
                "workspace-tree",
            ]
        );
        assert!(frontend.supports(FrontendFeature::Grid));
        assert!(frontend.supports(FrontendFeature::WorkspaceTree));
        assert!(!frontend.supports(FrontendFeature::Clipboard));
        assert!(!frontend.supports(FrontendFeature::NodeLinks));
    }

    #[test]
    #[should_panic(expected = "feat: clipboard not implemented for tui")]
    fn tui_require_panics_for_unlisted_feature() {
        TuiFrontend.require(FrontendFeature::Clipboard);
    }

    #[test]
    fn tui_declaration_passes_conformance_check() {
        let frontend = TuiFrontend;
        sheetah_conformance::check_frontend(&frontend);
        sheetah_conformance::check_frontend_matches_matrix(&frontend, &feature_status_md());
    }
}
