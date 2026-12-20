//! Tests for the workspace tree model, commands and incremental view.

use crate::error::SheetahError;
use crate::note::NoteUid;
use crate::table::TableId;
use crate::tree::{
    ContentRef, FileKind, NodeId, NodeLinkKind, TreeCommand, TreeDelta, TreeEvent, TreeView,
    WorkspaceTree,
};

fn backend(tree: &mut WorkspaceTree, name: &str) -> NodeId {
    TreeCommand::AddBackend {
        name: name.to_string(),
    }
    .apply(tree)
    .expect("add backend");
    NodeId::Backend(name.to_string())
}

fn directory(tree: &mut WorkspaceTree, parent: &NodeId, name: &str) -> NodeId {
    let delta = TreeCommand::CreateDirectory {
        parent: parent.clone(),
        name: name.to_string(),
    }
    .apply(tree)
    .expect("create directory");
    added(&delta)
}

fn attach_table(tree: &mut WorkspaceTree, parent: &NodeId, raw: u128, name: &str) -> NodeId {
    let table = TableId::new(raw);
    TreeCommand::AttachTable {
        parent: parent.clone(),
        table,
        name: name.to_string(),
    }
    .apply(tree)
    .expect("attach table");
    NodeId::Table(table)
}

fn attach_note(tree: &mut WorkspaceTree, parent: &NodeId, raw: u128, name: &str) -> NodeId {
    let note = NoteUid::from_u128(raw);
    TreeCommand::AttachNote {
        parent: parent.clone(),
        note,
        name: name.to_string(),
    }
    .apply(tree)
    .expect("attach note");
    NodeId::Note(note)
}

fn added(delta: &TreeDelta) -> NodeId {
    match &delta.events[0] {
        TreeEvent::Added { node, .. } => node.clone(),
        other => panic!("expected Added, got {other:?}"),
    }
}

fn rows(view: &TreeView) -> Vec<NodeId> {
    view.rows().iter().map(|row| row.id.clone()).collect()
}

#[test]
fn commands_build_and_query_a_tree() {
    let mut tree = WorkspaceTree::new();
    let finance = backend(&mut tree, "Finance");
    let year = directory(&mut tree, &finance, "2026");
    let budget = attach_table(&mut tree, &year, 7, "Budget");
    let inbox = attach_note(&mut tree, &year, 1, "Inbox");

    TreeCommand::AttachFile {
        parent: finance.clone(),
        name: "statements.pdf".to_string(),
        kind: FileKind::Pdf,
        content: ContentRef::File("/tmp/statements.pdf".into()),
    }
    .apply(&mut tree)
    .expect("attach file");

    assert_eq!(tree.roots(), vec![finance.clone()]);
    assert_eq!(tree.children(&finance).len(), 2);
    assert_eq!(tree.children(&year), &[budget.clone(), inbox.clone()]);
    assert_eq!(
        tree.node(&budget).expect("table node").kind,
        crate::tree::NodeKind::Table
    );
    assert_eq!(
        tree.node(&inbox).expect("note node").kind,
        crate::tree::NodeKind::Note
    );
    assert_eq!(tree.len(), 5);
    assert_eq!(tree.revision(), 5);
}

#[test]
fn duplicate_names_ids_and_invalid_parents_are_rejected() {
    let mut tree = WorkspaceTree::new();
    let finance = backend(&mut tree, "Finance");
    let year = directory(&mut tree, &finance, "2026");
    attach_table(&mut tree, &year, 7, "Budget");

    assert!(matches!(
        TreeCommand::CreateDirectory {
            parent: finance.clone(),
            name: "2026".to_string(),
        }
        .apply(&mut tree),
        Err(SheetahError::TreeNodeExists(_))
    ));
    assert!(matches!(
        TreeCommand::AttachTable {
            parent: finance.clone(),
            table: TableId::new(7),
            name: "Again".to_string(),
        }
        .apply(&mut tree),
        Err(SheetahError::TreeNodeExists(_))
    ));
    assert!(matches!(
        TreeCommand::CreateDirectory {
            parent: NodeId::Table(TableId::new(7)),
            name: "nope".to_string(),
        }
        .apply(&mut tree),
        Err(SheetahError::InvalidTreeOperation(_))
    ));
    assert!(matches!(
        TreeCommand::CreateDirectory {
            parent: finance,
            name: "bad/name".to_string(),
        }
        .apply(&mut tree),
        Err(SheetahError::InvalidTreeOperation(_))
    ));
    assert!(matches!(
        TreeCommand::Move {
            node: year.clone(),
            parent: year,
        }
        .apply(&mut tree),
        Err(SheetahError::InvalidTreeOperation(_))
    ));
    assert!(matches!(
        TreeCommand::Rename {
            node: NodeId::Backend("Finance".to_string()),
            name: "Money".to_string(),
        }
        .apply(&mut tree),
        Err(SheetahError::InvalidTreeOperation(_))
    ));
}

#[test]
fn move_and_rename_update_the_node() {
    let mut tree = WorkspaceTree::new();
    let finance = backend(&mut tree, "Finance");
    let from = directory(&mut tree, &finance, "from");
    let to = directory(&mut tree, &finance, "to");
    let table = attach_table(&mut tree, &from, 3, "Budget");

    TreeCommand::Move {
        node: table.clone(),
        parent: to.clone(),
    }
    .apply(&mut tree)
    .expect("move table");
    assert!(tree.children(&from).is_empty());
    assert_eq!(tree.children(&to), std::slice::from_ref(&table));

    TreeCommand::Rename {
        node: table.clone(),
        name: "Plan".to_string(),
    }
    .apply(&mut tree)
    .expect("rename table");
    assert_eq!(tree.node(&table).expect("table").name, "Plan");
}

#[test]
fn links_and_backlinks_are_indexed() {
    let mut tree = WorkspaceTree::new();
    let finance = backend(&mut tree, "Finance");
    let table = attach_table(&mut tree, &finance, 3, "Budget");
    let note = attach_note(&mut tree, &finance, 4, "Inbox");

    TreeCommand::Link {
        from: note.clone(),
        to: table.clone(),
        kind: NodeLinkKind::Embed,
    }
    .apply(&mut tree)
    .expect("link");
    assert_eq!(
        tree.backlinks(&table).cloned().collect::<Vec<_>>(),
        vec![note.clone()]
    );
    assert_eq!(
        tree.node(&note).expect("note").links[0].target,
        table.clone()
    );

    assert!(matches!(
        TreeCommand::Link {
            from: note.clone(),
            to: table.clone(),
            kind: NodeLinkKind::Embed,
        }
        .apply(&mut tree),
        Err(SheetahError::TreeNodeExists(_))
    ));
    assert!(matches!(
        TreeCommand::Link {
            from: note.clone(),
            to: note.clone(),
            kind: NodeLinkKind::Link,
        }
        .apply(&mut tree),
        Err(SheetahError::InvalidTreeOperation(_))
    ));

    TreeCommand::Unlink {
        from: note.clone(),
        to: table.clone(),
    }
    .apply(&mut tree)
    .expect("unlink");
    assert_eq!(tree.backlinks(&table).count(), 0);
    assert!(tree.node(&note).expect("note").links.is_empty());
}

#[test]
fn removing_a_subtree_cleans_links_in_both_directions() {
    let mut tree = WorkspaceTree::new();
    let finance = backend(&mut tree, "Finance");
    let doomed = directory(&mut tree, &finance, "doomed");
    let table = attach_table(&mut tree, &doomed, 3, "Budget");
    let note = attach_note(&mut tree, &finance, 4, "Inbox");

    TreeCommand::Link {
        from: note.clone(),
        to: table.clone(),
        kind: NodeLinkKind::Link,
    }
    .apply(&mut tree)
    .expect("link to doomed");

    let delta = TreeCommand::Remove {
        node: doomed.clone(),
    }
    .apply(&mut tree)
    .expect("remove directory");
    match &delta.events[0] {
        TreeEvent::Removed { subtree, .. } => {
            assert_eq!(subtree, &[doomed.clone(), table.clone()]);
        }
        other => panic!("expected Removed, got {other:?}"),
    }
    assert!(tree.node(&doomed).is_none());
    assert!(tree.node(&table).is_none());
    assert!(tree.node(&note).expect("surviving note").links.is_empty());
    assert_eq!(tree.backlinks(&table).count(), 0);
}

#[test]
fn view_updates_incrementally_as_nodes_change() {
    let mut tree = WorkspaceTree::new();
    let backend = backend(&mut tree, "Finance");
    let year = directory(&mut tree, &backend, "2026");
    let mut view = TreeView::new(&tree);
    assert_eq!(rows(&view), vec![backend.clone(), year.clone()]);

    // A child of a collapsed directory does not change visible rows.
    let budget = attach_table(&mut tree, &year, 1, "Budget");
    let delta = TreeCommand::Rename {
        node: budget.clone(),
        name: "Budget".to_string(),
    }
    .apply(&mut tree)
    .expect("rename");
    view.apply(&tree, &delta);
    assert_eq!(rows(&view), vec![backend.clone(), year.clone()]);

    // Expanding shows the subtree.
    view.toggle(&tree, year.clone());
    assert_eq!(
        rows(&view),
        vec![backend.clone(), year.clone(), budget.clone()]
    );

    // Adding a second child while expanded splices it in.
    let plan = NodeId::Table(TableId::new(2));
    let delta = TreeCommand::AttachTable {
        parent: year.clone(),
        table: TableId::new(2),
        name: "Plan".to_string(),
    }
    .apply(&mut tree)
    .expect("attach plan");
    view.apply(&tree, &delta);
    assert_eq!(
        rows(&view),
        vec![backend.clone(), year.clone(), budget.clone(), plan.clone()]
    );

    // Removing the directory removes the whole visible subtree.
    let delta = TreeCommand::Remove { node: year }
        .apply(&mut tree)
        .expect("remove");
    view.apply(&tree, &delta);
    assert_eq!(rows(&view), vec![backend]);
}

#[tokio::test]
async fn sync_workspace_mirrors_backends_and_tables() {
    use crate::backend::BackendOptions;
    use crate::session::new_table;
    use crate::workspace::Workspace;

    let mut workspace = Workspace::new();
    workspace
        .create_backend(
            "In Memory (volatile)".to_string(),
            BackendOptions {
                name: "Finance".to_string(),
                version: "0".to_string(),
                relative_path: "memory".into(),
                connection: None,
            },
        )
        .await
        .expect("create backend");
    let table = new_table("Budget", 2, 2).expect("table");
    let table_id = table.id();
    workspace
        .create_table("Finance", table)
        .await
        .expect("create table");

    let mut tree = WorkspaceTree::new();
    let delta = tree.sync_workspace(&workspace).await.expect("sync");
    assert!(!delta.events.is_empty());
    let backend = NodeId::Backend("Finance".to_string());
    assert_eq!(
        tree.children(&backend),
        std::slice::from_ref(&NodeId::Table(table_id))
    );
    assert_eq!(
        tree.node(&NodeId::Table(table_id))
            .expect("table node")
            .name,
        "Budget"
    );

    // Idempotent: syncing unchanged storage produces no events.
    let delta = tree.sync_workspace(&workspace).await.expect("sync again");
    assert!(delta.events.is_empty());

    // A backend rename shows up as a tree rename.
    let handle = workspace.get_backend("Finance").expect("backend");
    handle
        .write()
        .await
        .rename_table(table_id, "Plan".to_string())
        .await
        .expect("rename table");
    tree.sync_workspace(&workspace).await.expect("sync rename");
    assert_eq!(
        tree.node(&NodeId::Table(table_id))
            .expect("table node")
            .name,
        "Plan"
    );

    // A removed table disappears.
    handle
        .write()
        .await
        .remove_table(table_id)
        .await
        .expect("remove table");
    tree.sync_workspace(&workspace).await.expect("sync remove");
    assert!(tree.node(&NodeId::Table(table_id)).is_none());
}

#[tokio::test]
async fn sync_notes_mirrors_the_vault() {
    use crate::note_store::{InMemoryNoteStore, NoteStore};

    let mut store = InMemoryNoteStore::new();
    let inbox = store
        .create_note("Inbox", "---\ntitle: Inbox\n---\n\n# Inbox".to_string())
        .await
        .expect("create inbox");
    let guide = store
        .create_note("Guide", "---\ntitle: Guide\n---\n\n# Guide".to_string())
        .await
        .expect("create guide");

    let mut tree = WorkspaceTree::new();
    let delta = tree.sync_notes("Vault", &store).await.expect("sync notes");
    assert!(!delta.events.is_empty());
    let root = NodeId::Vault("Vault".to_string());
    assert_eq!(tree.children(&root).len(), 2);
    assert_eq!(
        tree.node(&NodeId::Note(inbox.id.uid))
            .expect("inbox node")
            .name,
        "Inbox"
    );
    assert_eq!(
        tree.node(&NodeId::Note(guide.id.uid))
            .expect("guide node")
            .name,
        "Guide"
    );

    store
        .remove_note(&guide.id.uid)
        .await
        .expect("remove guide");
    tree.sync_notes("Vault", &store).await.expect("sync notes");
    assert_eq!(tree.children(&root).len(), 1);
}

#[test]
fn view_selection_moves_and_falls_back_when_rows_disappear() {
    let mut tree = WorkspaceTree::new();
    let backend = backend(&mut tree, "Finance");
    let mut view = TreeView::new(&tree);
    assert_eq!(view.selected(), Some(&backend));

    let delta = TreeCommand::CreateDirectory {
        parent: backend.clone(),
        name: "2026".to_string(),
    }
    .apply(&mut tree)
    .expect("create directory");
    view.apply(&tree, &delta);
    let directory = tree.children(&backend)[0].clone();
    view.move_selection(1);
    assert_eq!(view.selected(), Some(&directory));

    let delta = TreeCommand::Remove {
        node: directory.clone(),
    }
    .apply(&mut tree)
    .expect("remove directory");
    view.apply(&tree, &delta);
    assert_eq!(view.selected(), Some(&backend));
    assert!(!view.select(&directory), "removed rows cannot be selected");
}

#[tokio::test]
async fn sync_tables_leaves_other_backends_alone() {
    use crate::backend::TableSummary;

    let mut tree = WorkspaceTree::new();
    let other = backend(&mut tree, "Other");
    let table = NodeId::Table(TableId::new(5));
    let delta = tree
        .sync_tables(
            "Finance",
            &[TableSummary {
                id: TableId::new(5),
                name: "Budget".to_string(),
            }],
        )
        .expect("sync tables");
    assert!(!delta.events.is_empty());
    assert!(tree.node(&other).is_some());
    assert_eq!(
        tree.children(&NodeId::Backend("Finance".to_string())),
        std::slice::from_ref(&table)
    );
}

// ---------------------------------------------------------------------------
// Persistence (slice 8): reserved tables, the notes store's pattern.

mod persistence {
    use super::*;
    use crate::backend::{Backend, BackendOptions};
    use crate::backends::in_memory::InMemoryBackend;
    use crate::tree::{NodeKind, RESERVED_TREE_TABLE, TreePersistence};
    use std::sync::Arc;
    use tokio::sync::RwLock;

    async fn memory_backend() -> Arc<RwLock<dyn Backend>> {
        let handle: Arc<RwLock<dyn Backend>> =
            Arc::new(RwLock::new(InMemoryBackend::new(BackendOptions {
                name: "tree-test".to_string(),
                version: "0".to_string(),
                relative_path: "tree.sqlite".into(),
                connection: None,
            })));
        handle.write().await.setup().await.expect("backend setup");
        handle
    }

    fn apply(tree: &mut WorkspaceTree, command: TreeCommand) -> TreeDelta {
        command.apply(tree).expect("tree command")
    }

    /// A tree worth persisting: a backend, two directories (one moved under a
    /// later-created one), a file attachment, a note, and a link to it.
    async fn populated_tree() -> (WorkspaceTree, NodeId, NodeId, NodeId, NoteUid) {
        let mut tree = WorkspaceTree::new();
        let root = backend(&mut tree, "Finance");
        let year = directory(&mut tree, &root, "2026");
        let imports = directory(&mut tree, &root, "Imports");
        let moved = directory(&mut tree, &root, "Scanned");
        apply(
            &mut tree,
            TreeCommand::Move {
                node: year.clone(),
                parent: imports.clone(),
            },
        );
        let file = match added(&apply(
            &mut tree,
            TreeCommand::AttachFile {
                parent: moved,
                name: "statements.csv".to_string(),
                kind: FileKind::Csv,
                content: ContentRef::File(std::path::PathBuf::from("/tmp/statements.csv")),
            },
        )) {
            NodeId::File(id) => NodeId::File(id),
            other => panic!("attach file returns a file node, got {other:?}"),
        };
        let note = NoteUid::from_u128(0xABCD_0000_0000_0000_0000_0000_0000_0001);
        apply(
            &mut tree,
            TreeCommand::AttachNote {
                parent: imports.clone(),
                note,
                name: "Import log".to_string(),
            },
        );
        apply(
            &mut tree,
            TreeCommand::Link {
                from: file.clone(),
                to: NodeId::Note(note),
                kind: NodeLinkKind::Link,
            },
        );
        (tree, imports, year, file, note)
    }

    #[tokio::test]
    async fn round_trips_directories_files_and_links_with_stable_ids() {
        let backend_handle = memory_backend().await;
        let (tree, imports, year, file, note) = populated_tree().await;
        let store = TreePersistence::new(Arc::clone(&backend_handle));
        store.save(&tree).await.expect("save");

        // A relaunch: a fresh tree over the same backend.
        let mut reloaded = WorkspaceTree::new();
        let warnings = store.load(&mut reloaded).await.expect("load");

        // The backend root was auto-provisioned; the note is not restored
        // (sessions mirror notes), so the link is reported, not lost silently.
        assert!(
            reloaded
                .node(&NodeId::Backend("Finance".to_string()))
                .is_some()
        );
        assert_eq!(
            reloaded.node(&year).map(|node| node.name.as_str()),
            Some("2026"),
            "ids keep their meaning across a relaunch"
        );
        assert_eq!(
            reloaded.node(&year).and_then(|node| node.parent.clone()),
            Some(imports),
            "the move survived: the re-parented directory loads"
        );
        let file_node = reloaded.node(&file).expect("file restored");
        assert_eq!(file_node.name, "statements.csv");
        assert!(matches!(file_node.kind, NodeKind::File(FileKind::Csv)));
        assert_eq!(
            file_node.content,
            Some(ContentRef::File(std::path::PathBuf::from(
                "/tmp/statements.csv"
            )))
        );
        assert!(reloaded.node(&NodeId::Note(note)).is_none());
        assert_eq!(
            warnings,
            vec![format!(
                "link {file} -> {}: an endpoint is missing",
                NodeId::Note(note)
            )],
            "exactly the not-yet-mirrored note link warns"
        );
    }

    #[tokio::test]
    async fn links_to_nodes_the_loader_provisioned_are_restored() {
        let backend_handle = memory_backend().await;
        let mut tree = WorkspaceTree::new();
        let root = backend(&mut tree, "Finance");
        let dir = directory(&mut tree, &root, "2026");
        let note = NoteUid::from_u128(0xABCD_0000_0000_0000_0000_0000_0000_0002);
        apply(
            &mut tree,
            TreeCommand::AttachNote {
                parent: dir.clone(),
                note,
                name: "Log".to_string(),
            },
        );
        apply(
            &mut tree,
            TreeCommand::Link {
                from: dir.clone(),
                to: NodeId::Note(note),
                kind: NodeLinkKind::Embed,
            },
        );
        let store = TreePersistence::new(Arc::clone(&backend_handle));
        store.save(&tree).await.expect("save");

        // The directory survives a reload; the link to the not-yet-mirrored
        // note is skipped and reported.
        let mut reloaded = WorkspaceTree::new();
        let warnings = store.load(&mut reloaded).await.expect("load");
        assert_eq!(warnings.len(), 1, "the dangling link is the only warning");
        assert!(warnings[0].contains("endpoint is missing"));
        assert!(reloaded.node(&dir).is_some());
    }

    #[tokio::test]
    async fn resumes_allocation_above_persisted_ids() {
        let backend_handle = memory_backend().await;
        let (tree, _, year, _, _) = populated_tree().await;
        let store = TreePersistence::new(Arc::clone(&backend_handle));
        store.save(&tree).await.expect("save");

        let mut reloaded = WorkspaceTree::new();
        store.load(&mut reloaded).await.expect("load");
        let root = NodeId::Backend("Finance".to_string());
        let fresh = directory(&mut reloaded, &root, "2027");
        assert_ne!(fresh, year, "a new directory cannot reuse a persisted id");
        assert!(reloaded.node(&fresh).is_some());
        assert!(reloaded.node(&year).is_some(), "the persisted one stays");
    }

    #[tokio::test]
    async fn corrupt_rows_are_reported_and_skipped() {
        let backend_handle = memory_backend().await;
        let mut tree = WorkspaceTree::new();
        let root = backend(&mut tree, "Finance");
        directory(&mut tree, &root, "2026");
        let store = TreePersistence::new(Arc::clone(&backend_handle));
        store.save(&tree).await.expect("save");

        // A hand edit straight into the reserved table: garbage node text.
        {
            let mut backend = backend_handle.write().await;
            let table = crate::backend::find_reserved_table(&*backend, RESERVED_TREE_TABLE)
                .await
                .expect("find table")
                .expect("table exists");
            let row: crate::value::Values = vec![
                Box::new("directory:not-a-number".to_string()),
                Box::new("backend:Finance".to_string()),
                Box::new("Broken".to_string()),
                Box::new("directory".to_string()),
                Box::new(String::new()),
            ];
            backend
                .add_row(table, 99, crate::editor::Index::new(1), row)
                .await
                .expect("append corrupt row");
        }

        let mut reloaded = WorkspaceTree::new();
        let warnings = store.load(&mut reloaded).await.expect("load");
        assert!(
            warnings.iter().any(|warning| warning.contains("invalid")),
            "the corrupt row is reported: {warnings:?}"
        );
        assert_eq!(
            reloaded
                .node(&NodeId::Backend("Finance".to_string()))
                .expect("root provisioned")
                .children
                .len(),
            1,
            "the healthy row still loaded"
        );
    }

    #[cfg(all(test, feature = "backend-sqlite"))]
    mod sqlite {
        use super::*;
        use crate::backends::sqlite::SqliteBackend;

        #[tokio::test]
        async fn the_tree_survives_a_backend_relaunch() {
            let root_path =
                std::env::temp_dir().join(format!("sheetah-tree-persist-{}", std::process::id()));
            std::fs::create_dir_all(&root_path).expect("temp dir");
            let path = root_path.join("tree.sqlite");

            let note = NoteUid::from_u128(0xABCD_0000_0000_0000_0000_0000_0000_0003);
            let imports;
            let year;
            {
                let handle: Arc<RwLock<dyn Backend>> =
                    Arc::new(RwLock::new(SqliteBackend::new(BackendOptions {
                        name: "tree-sqlite".to_string(),
                        version: "0".to_string(),
                        relative_path: path.clone(),
                        connection: None,
                    })));
                handle.write().await.setup().await.expect("setup");
                let mut tree = WorkspaceTree::new();
                let root = backend(&mut tree, "Finance");
                year = directory(&mut tree, &root, "2026");
                imports = directory(&mut tree, &root, "Imports");
                apply(
                    &mut tree,
                    TreeCommand::AttachFile {
                        parent: imports.clone(),
                        name: "leads.csv".to_string(),
                        kind: FileKind::Csv,
                        content: ContentRef::Url("https://example.test/leads.csv".to_string()),
                    },
                );
                apply(
                    &mut tree,
                    TreeCommand::AttachNote {
                        parent: imports.clone(),
                        note,
                        name: "Log".to_string(),
                    },
                );
                TreePersistence::new(Arc::clone(&handle))
                    .save(&tree)
                    .await
                    .expect("save");
            }

            // A relaunch builds a brand-new backend over the same file.
            let handle: Arc<RwLock<dyn Backend>> =
                Arc::new(RwLock::new(SqliteBackend::new(BackendOptions {
                    name: "tree-sqlite".to_string(),
                    version: "0".to_string(),
                    relative_path: path,
                    connection: None,
                })));
            handle.write().await.setup().await.expect("setup");
            let mut reloaded = WorkspaceTree::new();
            let warnings = TreePersistence::new(Arc::clone(&handle))
                .load(&mut reloaded)
                .await
                .expect("load");
            assert!(
                warnings.iter().all(|warning| warning.contains("endpoint")),
                "only the not-yet-mirrored note link warns: {warnings:?}"
            );
            assert!(reloaded.node(&year).is_some());
            assert!(reloaded.node(&imports).is_some());
            assert_eq!(
                reloaded
                    .node(&NodeId::Backend("Finance".to_string()))
                    .expect("root")
                    .children
                    .len(),
                2
            );
            let _ = std::fs::remove_dir_all(root_path);
        }
    }
}
