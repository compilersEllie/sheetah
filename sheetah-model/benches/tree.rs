//! Benchmarks for the workspace tree and its incremental flattening cache.
//!
//! Run with `cargo bench -p sheetah-model --bench tree`.

use sheetah_model::frontend::{NodeId, TreeCommand, TreeView, WorkspaceTree};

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

fn main() {
    divan::main();
}

#[divan::bench]
fn tree_view_full_flatten(bencher: divan::Bencher) {
    let (tree, _, _) = populated_tree();
    bencher.bench(|| TreeView::new(divan::black_box(&tree)));
}

#[divan::bench]
fn tree_view_incremental_rename(bencher: divan::Bencher) {
    let (tree, _, directories) = populated_tree();
    // `Bencher::bench` takes a shareable `Fn`, so the measured state uses locks.
    let tree = std::sync::Mutex::new(tree);
    let view = std::sync::Mutex::new(TreeView::new(&tree.lock().expect("tree")));
    let cursor = std::sync::atomic::AtomicUsize::new(0);
    bencher.bench(|| {
        let mut tree = tree.lock().expect("tree");
        let mut view = view.lock().expect("view");
        let index = cursor.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let directory = directories[index % directories.len()].clone();
        let delta = TreeCommand::Rename {
            node: directory,
            name: format!("renamed-{index}"),
        }
        .apply(&mut tree)
        .expect("rename");
        view.apply(&tree, &delta);
    });
}
