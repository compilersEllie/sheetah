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
        &[FrontendFeature::TableManagement, FrontendFeature::Quit]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_declares_exactly_its_matrix_capabilities() {
        let frontend = CliFrontend;
        let ids: Vec<&str> = frontend
            .supported_features()
            .iter()
            .map(|feature| feature.id())
            .collect();
        // `table-management` and `quit` are the CLI's ✅ cells in the
        // frontend capability matrix (`grid` is ➖, `command-palette` is 🚧
        // partial — neither counts as supported).
        assert_eq!(ids, ["table-management", "quit"]);
        assert!(frontend.supports(FrontendFeature::TableManagement));
        assert!(frontend.supports(FrontendFeature::Quit));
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
        sheetah_conformance::check_frontend(&CliFrontend);
    }
}
