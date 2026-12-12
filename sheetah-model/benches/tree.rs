//! Benchmarks for the workspace tree and its incremental flattening cache.
//!
//! Run with `cargo bench -p sheetah-model --bench tree`.

use criterion::{Criterion, criterion_group, criterion_main};
use sheetah_model::frontend::{NodeId, TreeCommand, TreeView, WorkspaceTree};
use std::hint::black_box;

const NODES: u64 = 1_000;

fn populated_tree() -> (WorkspaceTree, NodeId, Vec<NodeId>) {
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
    let directories = tree.children(&backend).to_vec();
    (tree, backend, directories)
}

fn tree_view(c: &mut Criterion) {
    let (mut tree, _backend, directories) = populated_tree();

    c.bench_function("TreeView full flatten (1k nodes)", |b| {
        b.iter(|| TreeView::new(black_box(&tree)));
    });

    let mut view = TreeView::new(&tree);
    let mut cursor = 0usize;
    c.bench_function("TreeView incremental rename", |b| {
        b.iter(|| {
            let directory = directories[cursor % directories.len()].clone();
            cursor += 1;
            let delta = TreeCommand::Rename {
                node: directory,
                name: format!("renamed-{cursor}"),
            }
            .apply(&mut tree)
            .expect("rename");
            view.apply(&tree, &delta);
        });
    });
}

criterion_group!(benches, tree_view);
criterion_main!(benches);
