//! Dependency-free baseline benchmarks for the workspace tree and its
//! incremental flattening cache.
//!
//! Run with `cargo bench -p sheetah-model --bench tree`.

use sheetah_model::frontend::{NodeId, TreeCommand, TreeView, WorkspaceTree};
use std::time::Instant;

const NODES: u64 = 1_000;

fn report(name: &str, elapsed: std::time::Duration, iterations: u32) {
    println!(
        "{name:<36} {:>10.0} ns/iter",
        elapsed.as_nanos() as f64 / f64::from(iterations)
    );
}

fn main() {
    let mut tree = WorkspaceTree::new();
    TreeCommand::AddBackend {
        name: "Finance".to_string(),
    }
    .apply(&mut tree)
    .expect("backend");
    let backend = NodeId::Backend("Finance".to_string());
    for index in 0..NODES {
        TreeCommand::CreateDirectory {
            parent: backend.clone(),
            name: format!("dir-{index}"),
        }
        .apply(&mut tree)
        .expect("directory");
    }

    let iterations = 200;
    let start = Instant::now();
    for _ in 0..iterations {
        TreeView::new(&tree);
    }
    report("TreeView full flatten", start.elapsed(), iterations);

    let mut view = TreeView::new(&tree);
    let directories: Vec<NodeId> = tree.children(&backend).to_vec();
    let start = Instant::now();
    for directory in &directories {
        let delta = TreeCommand::Rename {
            node: directory.clone(),
            name: format!("{}-renamed", tree.node(directory).expect("node").name),
        }
        .apply(&mut tree)
        .expect("rename");
        view.apply(&tree, &delta);
    }
    report(
        "TreeView incremental rename",
        start.elapsed(),
        directories.len() as u32,
    );
}
