//! Probe harness for the Sheetah capability contract.
//!
//! See `docs/frontend_backend_traits.md` section 8 and Phase 2 of
//! `docs/contract_plan.md`. The harness checks declarations in both
//! directions:
//!
//! - **Frontends** (`check_frontend`): a listed feature's `require()` must
//!   not panic; an unlisted feature's `require()` must panic with the
//!   standard `todo!("feat: …")` message. The trait is declaration-only for
//!   now (Phase 1b), so `require()` is the probeable surface.
//! - **Backends** (`check_backend`): a listed group must round-trip real
//!   data through its methods; an unlisted group must keep the graceful
//!   defaults from Phase 1a (empty reads, `Ok(())` writes that store
//!   nothing). Probes assume a backend the caller owns (they insert and
//!   remove one probe table).

use sheetah_model::frontend::{Frontend, FrontendFeature};
use sheetah_model::test_support::backend::{Backend, BackendFeature};
use sheetah_model::test_support::table::{Table, TableId, TableName};
use sheetah_model::test_support::tags::TaggedItem;
use sheetah_model::test_support::view::ViewDefinition;
use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Shells that have not yet migrated to a `Frontend` declaration type.
/// Shrinking only: a migration PR removes its shell's entry in the same
/// commit that adds the declaration (and flips its `feature_status.md`
/// column from ⏳).
pub const MIGRATION_ALLOWLIST: &[(&str, &str)] = &[
    (
        "tui",
        "no TuiFrontend declaration yet (sheetah-tui frontend.rs has CliFrontend only)",
    ),
    (
        "gpui",
        "no GpuiFrontend declaration yet; static-list check pending",
    ),
    (
        "parallax",
        "no ParallaxFrontend declaration yet; static-list check pending",
    ),
];

/// Contract double: a `Frontend` whose declaration is exactly the list it is
/// constructed with. Exercises the harness itself (contract section 8.4).
pub struct TestFrontend {
    pub name: &'static str,
    pub features: &'static [FrontendFeature],
}

impl Frontend for TestFrontend {
    fn name(&self) -> &'static str {
        self.name
    }

    fn supported_features(&self) -> &'static [FrontendFeature] {
        self.features
    }
}

/// Probe one frontend feature: succeeds iff `require()` does not panic.
pub fn probe_frontend(feature: FrontendFeature, frontend: &dyn Frontend) {
    frontend.require(feature);
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else {
        "<non-string panic payload>".to_owned()
    }
}

/// Bidirectional declaration check for one frontend.
///
/// Panics (via assertion) when a listed feature's probe panics, or when an
/// unlisted feature's probe succeeds or panics with the wrong message.
pub fn check_frontend(frontend: &dyn Frontend) {
    for feature in FrontendFeature::ALL {
        let outcome = catch_unwind(AssertUnwindSafe(|| probe_frontend(*feature, frontend)));
        if frontend.supports(*feature) {
            assert!(
                outcome.is_ok(),
                "{} lists {} but its probe panicked",
                frontend.name(),
                feature.id()
            );
        } else {
            let expected = format!(
                "feat: {} not implemented for {}",
                feature.id(),
                frontend.name()
            );
            match outcome {
                Err(payload) => {
                    let message = panic_message(&*payload);
                    assert!(
                        message.contains(&expected),
                        "{} does not list {} but panicked with {message:?} (expected {expected:?})",
                        frontend.name(),
                        feature.id()
                    );
                }
                Ok(()) => panic!(
                    "{} does not list {} but its probe succeeded",
                    frontend.name(),
                    feature.id()
                ),
            }
        }
    }
}

const PROBE_TABLE_ID: u128 = 910_001;
const PROBE_TAG: &str = "contract-probe";

async fn probe_tags(backend: &mut dyn Backend) -> Result<(), String> {
    let item = TaggedItem::Table(TableId::new(PROBE_TABLE_ID));
    if backend.supports(BackendFeature::Tags) {
        backend
            .set_tags(item, vec![PROBE_TAG.to_owned()])
            .await
            .map_err(|error| format!("listed Tags: set_tags failed: {error}"))?;
        backend
            .flush()
            .await
            .map_err(|error| format!("listed Tags: flush failed: {error}"))?;
        let tags = backend
            .tags_for(item)
            .await
            .map_err(|error| format!("listed Tags: tags_for failed: {error}"))?;
        if !tags.iter().any(|tag| tag.contains(PROBE_TAG)) {
            return Err(format!("listed Tags: tags_for returned {tags:?}"));
        }
        let summaries = backend
            .list_tags()
            .await
            .map_err(|error| format!("listed Tags: list_tags failed: {error}"))?;
        if !summaries
            .iter()
            .any(|summary| summary.item == item && summary.tag.contains(PROBE_TAG))
        {
            return Err(format!("listed Tags: list_tags returned {summaries:?}"));
        }
        let items = backend
            .items_with_tag(PROBE_TAG)
            .await
            .map_err(|error| format!("listed Tags: items_with_tag failed: {error}"))?;
        if !items.contains(&item) {
            return Err(format!("listed Tags: items_with_tag returned {items:?}"));
        }
        backend
            .set_tags(item, Vec::new())
            .await
            .map_err(|error| format!("listed Tags: cleanup set_tags failed: {error}"))?;
    } else {
        // Unlisted: graceful defaults store nothing (Phase 1a policy).
        backend
            .set_tags(item, vec![PROBE_TAG.to_owned()])
            .await
            .map_err(|error| format!("unlisted Tags: set_tags should stay graceful: {error}"))?;
        let tags = backend
            .tags_for(item)
            .await
            .map_err(|error| format!("unlisted Tags: tags_for failed: {error}"))?;
        if !tags.is_empty() {
            return Err(format!("unlisted Tags: tags_for returned {tags:?}"));
        }
        let summaries = backend
            .list_tags()
            .await
            .map_err(|error| format!("unlisted Tags: list_tags failed: {error}"))?;
        if summaries.iter().any(|summary| summary.item == item) {
            return Err(format!("unlisted Tags: list_tags returned {summaries:?}"));
        }
    }
    Ok(())
}

async fn probe_views(backend: &mut dyn Backend) -> Result<(), String> {
    let table_id = TableId::new(PROBE_TABLE_ID);
    if backend.supports(BackendFeature::Views) {
        let mut view = ViewDefinition::implicit(table_id);
        view.name = "contract-probe".to_owned();
        backend
            .set_view(&view)
            .await
            .map_err(|error| format!("listed Views: set_view failed: {error}"))?;
        backend
            .flush()
            .await
            .map_err(|error| format!("listed Views: flush failed: {error}"))?;
        let views = backend
            .list_views(table_id)
            .await
            .map_err(|error| format!("listed Views: list_views failed: {error}"))?;
        if !views.iter().any(|stored| stored.name == "contract-probe") {
            let names: Vec<&str> = views.iter().map(|stored| stored.name.as_str()).collect();
            return Err(format!("listed Views: list_views returned {names:?}"));
        }
    } else {
        let view = ViewDefinition::implicit(table_id);
        backend
            .set_view(&view)
            .await
            .map_err(|error| format!("unlisted Views: set_view should stay graceful: {error}"))?;
        let views = backend
            .list_views(table_id)
            .await
            .map_err(|error| format!("unlisted Views: list_views failed: {error}"))?;
        if !views.is_empty() {
            return Err(format!(
                "unlisted Views: list_views returned {} views",
                views.len()
            ));
        }
    }
    Ok(())
}

/// Probe one backend capability group against a backend the caller owns.
/// The probe table is inserted before probing and removed afterwards.
pub async fn probe_backend(
    feature: BackendFeature,
    backend: &mut dyn Backend,
) -> Result<(), String> {
    let table_id = TableId::new(PROBE_TABLE_ID);
    let table = Table::named(TableName {
        name: Some("contract-probe".to_owned()),
        clash: 0,
    });
    backend
        .insert(table_id, table)
        .await
        .map_err(|error| format!("probe setup insert failed: {error}"))?;
    backend
        .flush()
        .await
        .map_err(|error| format!("probe setup flush failed: {error}"))?;
    let outcome = match feature {
        BackendFeature::Tags => probe_tags(backend).await,
        BackendFeature::Views => probe_views(backend).await,
    };
    let _ = backend.remove_table(table_id).await;
    let _ = backend.flush().await;
    outcome
}

/// Bidirectional declaration check for one backend. Assumes an empty-ish
/// backend owned by the caller (see `probe_backend`).
pub async fn check_backend(backend: &mut dyn Backend) -> Result<(), String> {
    for feature in BackendFeature::ALL {
        probe_backend(*feature, backend).await?;
    }
    Ok(())
}
