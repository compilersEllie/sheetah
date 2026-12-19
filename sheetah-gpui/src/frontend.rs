//! Capability declaration for the GPUI desktop shell (contract Phase 1b;
//! see `docs/contract_plan.md`).
//!
//! This type only declares which capability groups the shell implements,
//! matching the GPUI column of the frontend capability matrix in
//! `docs/feature_status.md` (✅ cells only — 🚧 partial and ⏳ unmigrated
//! cells are not supported). The Phase 2 probe harness consumes
//! declarations like this one. Excluded despite partial presence: clipboard
//! (notes paste only, no copy path), task spawning (Tokio `handle.spawn`
//! pending convergence onto `SessionWorker`), quit (OS window close, no
//! in-app quit command), and workspace-tree (slice 6 polish outstanding).

use sheetah_model::frontend::{Frontend, FrontendFeature};

/// Declaration for the interactive GPUI desktop shell.
#[allow(dead_code)] // consumed by tests now and the Phase 2 probe harness
pub struct GpuiFrontend;

/// GPUI's ✅ cells in the frontend capability matrix, in matrix order.
#[allow(dead_code)] // consumed through GpuiFrontend by tests and the probe harness
const GPUI_FEATURES: &[FrontendFeature] = &[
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
    FrontendFeature::FileDialog,
];

impl Frontend for GpuiFrontend {
    fn name(&self) -> &'static str {
        "gpui"
    }

    fn supported_features(&self) -> &'static [FrontendFeature] {
        GPUI_FEATURES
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
    fn gpui_declares_exactly_its_matrix_capabilities() {
        let frontend = GpuiFrontend;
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
                "file-dialog",
            ]
        );
        assert!(frontend.supports(FrontendFeature::Grid));
        assert!(frontend.supports(FrontendFeature::FileDialog));
        assert!(
            !frontend.supports(FrontendFeature::Clipboard),
            "GPUI notes paste from the clipboard but has no copy path"
        );
        assert!(!frontend.supports(FrontendFeature::WorkspaceTree));
    }

    #[test]
    #[should_panic(expected = "feat: clipboard not implemented for gpui")]
    fn gpui_require_panics_for_unlisted_feature() {
        GpuiFrontend.require(FrontendFeature::Clipboard);
    }

    #[test]
    fn gpui_declaration_passes_conformance_check() {
        let frontend = GpuiFrontend;
        sheetah_conformance::check_frontend(&frontend);
        sheetah_conformance::check_frontend_matches_matrix(&frontend, &feature_status_md());
    }
}
