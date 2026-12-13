//! PROTOTYPE — Android build smoke test for Loro (ADR gate 4 / research Q18).
//!
//! Exercises the core API surface a Sheetah integration would use
//! (doc creation with explicit peer id, map + text edits, commit,
//! incremental update export/import between two docs) so that a
//! successful cross-compile proves more than an empty crate linking.
//!
//! Host:    cargo run --manifest-path spikes/loro-android-smoke/Cargo.toml
//! Android: see docs/loro_collaboration_research.md § Spike results for
//!          the exact cross-build commands and NDK environment used.

use loro::{ExportMode, LoroDoc, ToJson};

fn main() {
    let a = LoroDoc::new();
    a.set_peer_id(7).expect("set peer id");
    let map = a.get_map("cells");
    map.insert("f-a", "i:1").expect("insert cell");
    let text = a.get_text("note");
    text.insert(0, "hello android").expect("insert text");
    a.commit();

    let b = LoroDoc::new();
    b.set_peer_id(8).expect("set peer id");
    let updates = a
        .export(ExportMode::updates(&b.oplog_vv()))
        .expect("export updates");
    b.import(&updates).expect("import updates");

    assert_eq!(
        a.get_deep_value().to_json_value(),
        b.get_deep_value().to_json_value(),
        "two docs converge after incremental sync"
    );
    println!(
        "loro-android-smoke ok on {}-{} (update {} bytes)",
        std::env::consts::OS,
        std::env::consts::ARCH,
        updates.len()
    );
}
