use crate::backend::BackendOptions;
use crate::backends::in_memory::InMemoryBackend;
use crate::command::{Command, CommandOutcome};
use crate::error::Result;
use crate::note::NoteUid;
use crate::note_store::InMemoryNoteStore;
use crate::notes_session::NotesSession;
use crate::session::SpreadsheetSession;
use crate::table::TableId;
use crate::tree::{NodeId, NodeLinkKind, TreeCommand, WorkspaceTree};
use crate::workspace_session::WorkspaceSession;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;

fn backend(name: &str) -> Arc<RwLock<InMemoryBackend>> {
    Arc::new(RwLock::new(InMemoryBackend::new(BackendOptions {
        name: name.to_string(),
        version: "1".to_string(),
        relative_path: PathBuf::from("memory"),
        connection: None,
    })))
}

async fn workspace() -> Result<WorkspaceSession<InMemoryNoteStore>> {
    let spreadsheet = SpreadsheetSession::opened(backend("ws")).await?;
    let notes = NotesSession::opened(Arc::new(RwLock::new(InMemoryNoteStore::new()))).await?;
    Ok(WorkspaceSession::new(spreadsheet, notes))
}

fn assert_tree_invariants(tree: &WorkspaceTree) {
    // Root nodes exist and have no parent cycles by walking upward.
    for root in tree.roots() {
        assert!(tree.node(&root).is_some());
    }
    // BFS over reachable nodes.
    let mut seen = std::collections::BTreeSet::new();
    let mut queue = std::collections::VecDeque::new();
    for root in tree.roots() {
        queue.push_back(root.clone());
    }
    while let Some(id) = queue.pop_front() {
        assert!(seen.insert(id.clone()), "duplicate reachable node {id:?}");
        let node = tree.node(&id).expect("reachable node exists");
        // children must exist and point back
        for child in &node.children {
            let child_node = tree.node(child).expect("child exists");
            assert_eq!(child_node.parent.as_ref(), Some(&id));
            queue.push_back(child.clone());
        }
        // links targets must exist
        for link in &node.links {
            assert!(tree.node(&link.target).is_some(), "link target exists");
        }
    }
}

#[tokio::test]
async fn tree_commands_dispatch_and_produce_deltas() -> Result<()> {
    let mut ws = workspace().await?;

    let cmds = vec![
        TreeCommand::AddBackend {
            name: "local".into(),
        },
        TreeCommand::AddVault {
            name: "notes".into(),
        },
        TreeCommand::CreateDirectory {
            parent: NodeId::Backend("local".into()),
            name: "Projects".into(),
        },
    ];
    for cmd in cmds {
        let out = ws.dispatch(Command::Tree(cmd)).await?;
        assert_eq!(out, CommandOutcome::Continue);
    }
    let deltas = ws.take_tree_deltas();
    assert_eq!(deltas.len(), 3);
    assert!(deltas.iter().all(|d| !d.events.is_empty()));
    assert_tree_invariants(ws.tree());
    Ok(())
}

#[tokio::test]
async fn invalid_tree_commands_are_clean_errors() -> Result<()> {
    let mut ws = workspace().await?;

    // remove missing node
    let err = ws
        .dispatch(Command::Tree(TreeCommand::Remove {
            node: NodeId::Backend("missing".into()),
        }))
        .await;
    assert!(err.is_err());
    assert_tree_invariants(ws.tree());

    // duplicate backend
    ws.dispatch(Command::Tree(TreeCommand::AddBackend {
        name: "local".into(),
    }))
    .await?;
    let err = ws
        .dispatch(Command::Tree(TreeCommand::AddBackend {
            name: "local".into(),
        }))
        .await;
    assert!(err.is_err());
    assert_tree_invariants(ws.tree());

    // invalid name
    let err = ws
        .dispatch(Command::Tree(TreeCommand::CreateDirectory {
            parent: NodeId::Backend("local".into()),
            name: "".into(),
        }))
        .await;
    assert!(err.is_err());
    assert_tree_invariants(ws.tree());

    // move to missing parent
    ws.dispatch(Command::Tree(TreeCommand::CreateDirectory {
        parent: NodeId::Backend("local".into()),
        name: "A".into(),
    }))
    .await?;
    // find directory id
    let dir = ws
        .tree()
        .roots()
        .iter()
        .find_map(|r| {
            let n = ws.tree().node(r)?;
            n.children
                .iter()
                .find(|c| matches!(c, NodeId::Directory(_)))
                .cloned()
        })
        .expect("dir");
    let err = ws
        .dispatch(Command::Tree(TreeCommand::Move {
            node: dir.clone(),
            parent: NodeId::Backend("nope".into()),
        }))
        .await;
    assert!(err.is_err());
    assert_tree_invariants(ws.tree());

    // link to missing
    let err = ws
        .dispatch(Command::Tree(TreeCommand::Link {
            from: dir.clone(),
            to: NodeId::Backend("nope".into()),
            kind: NodeLinkKind::Link,
        }))
        .await;
    assert!(err.is_err());
    assert_tree_invariants(ws.tree());
    Ok(())
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(24))]

    #[test]
    fn random_tree_command_sequences_preserve_invariants(seed in 0u64..1000) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");
        rt.block_on(async move {
            let mut ws = workspace().await.unwrap();
            // Seed some known nodes.
            let _ = ws.dispatch(Command::Tree(TreeCommand::AddBackend { name: "local".into() })).await;
            let _ = ws.dispatch(Command::Tree(TreeCommand::AddVault { name: "notes".into() })).await;
            let _ = ws.dispatch(Command::Tree(TreeCommand::CreateDirectory { parent: NodeId::Backend("local".into()), name: "dir".into() })).await;
            let mut known: Vec<NodeId> = vec![NodeId::Backend("local".into()), NodeId::Vault("notes".into())];
            // collect directory ids
            for root in ws.tree().roots() {
                known.push(root.clone());
                if let Some(n) = ws.tree().node(&root) {
                    for c in &n.children { known.push(c.clone()); }
                }
            }
            // Deterministic pseudo-random sequence from seed.
            let mut x = seed.wrapping_add(1);
            for _ in 0..40 {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
                let pick = |x: u64, len: usize| (x as usize) % len.max(1);
                let a = known[pick(x, known.len())].clone();
                let b = known[pick(x >> 8, known.len())].clone();
                let cmd = match (x >> 32) % 9 {
                    0 => TreeCommand::AddBackend { name: format!("b{}", x % 5) },
                    1 => TreeCommand::CreateDirectory { parent: a.clone(), name: format!("d{}", x % 7) },
                    2 => TreeCommand::Rename { node: a.clone(), name: format!("r{}", x % 7) },
                    3 => TreeCommand::Move { node: a.clone(), parent: b.clone() },
                    4 => TreeCommand::Remove { node: a.clone() },
                    5 => TreeCommand::Link { from: a.clone(), to: b.clone(), kind: NodeLinkKind::Link },
                    6 => TreeCommand::Unlink { from: a.clone(), to: b.clone() },
                    7 => TreeCommand::AttachTable { parent: a.clone(), table: TableId::new(((x % 3) + 1) as u128), name: format!("t{}", x % 5) },
                    _ => TreeCommand::AttachNote { parent: a.clone(), note: NoteUid::from_u128((x % 3) as u128 + 1), name: format!("n{}", x % 5) },
                };
                let _ = ws.dispatch(Command::Tree(cmd)).await;
                // refresh known ids
                known.clear();
                let mut q = std::collections::VecDeque::new();
                for r in ws.tree().roots() { q.push_back(r.clone()); }
                while let Some(id) = q.pop_front() {
                    if let Some(n) = ws.tree().node(&id) {
                        for c in &n.children { q.push_back(c.clone()); }
                        known.push(id);
                    }
                }
                if known.is_empty() { known.push(NodeId::Backend("local".into())); }
                assert_tree_invariants(ws.tree());
                let _ = ws.take_tree_deltas();
            }
        });
    }
}

#[cfg(feature = "backend-sqlite")]
#[test]
fn random_tree_command_sequences_preserve_invariants_sqlite() {
    use crate::backends::sqlite::SqliteBackend;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    rt.block_on(async move {
        let dir = std::env::temp_dir();
        let path = dir.join(format!(
            "sheetah-ws-fuzz-{}-{}.sqlite",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let backend = Arc::new(RwLock::new(SqliteBackend::new(BackendOptions {
            name: "ws-sqlite".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
            connection: None,
        })));
        let spreadsheet = SpreadsheetSession::opened(backend.clone())
            .await
            .expect("open sqlite spreadsheet");
        let notes = NotesSession::opened(Arc::new(RwLock::new(InMemoryNoteStore::new())))
            .await
            .expect("open notes");
        let mut ws = WorkspaceSession::persisted(spreadsheet, notes, backend.clone());
        ws.open_tree().await.expect("open tree");

        let _ = ws
            .dispatch(Command::Tree(TreeCommand::AddBackend {
                name: "local".into(),
            }))
            .await;
        let _ = ws
            .dispatch(Command::Tree(TreeCommand::AddVault {
                name: "notes".into(),
            }))
            .await;
        let _ = ws
            .dispatch(Command::Tree(TreeCommand::CreateDirectory {
                parent: NodeId::Backend("local".into()),
                name: "dir".into(),
            }))
            .await;

        let mut known: Vec<NodeId> = vec![
            NodeId::Backend("local".into()),
            NodeId::Vault("notes".into()),
        ];
        let mut x: u64 = 0xC0FFEE;
        for _ in 0..60 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            let pick = |x: u64, len: usize| (x as usize) % len.max(1);
            let a = known[pick(x, known.len())].clone();
            let b = known[pick(x >> 8, known.len())].clone();
            let cmd = match (x >> 32) % 11 {
                0 => Command::Tree(TreeCommand::AddBackend {
                    name: format!("b{}", x % 5),
                }),
                1 => Command::Tree(TreeCommand::CreateDirectory {
                    parent: a.clone(),
                    name: format!("d{}", x % 7),
                }),
                2 => Command::Tree(TreeCommand::Rename {
                    node: a.clone(),
                    name: format!("r{}", x % 7),
                }),
                3 => Command::Tree(TreeCommand::Move {
                    node: a.clone(),
                    parent: b.clone(),
                }),
                4 => Command::Tree(TreeCommand::Remove { node: a.clone() }),
                5 => Command::Tree(TreeCommand::Link {
                    from: a.clone(),
                    to: b.clone(),
                    kind: NodeLinkKind::Link,
                }),
                6 => Command::Tree(TreeCommand::Unlink {
                    from: a.clone(),
                    to: b.clone(),
                }),
                7 => Command::Tree(TreeCommand::AttachTable {
                    parent: a.clone(),
                    table: TableId::new(((x % 3) + 1) as u128),
                    name: format!("t{}", x % 5),
                }),
                8 => Command::Tree(TreeCommand::AttachNote {
                    parent: a.clone(),
                    note: NoteUid::from_u128((x % 3) as u128 + 1),
                    name: format!("n{}", x % 5),
                }),
                // Mix in spreadsheet commands through WorkspaceSession dispatch.
                9 => Command::AddRow,
                _ => Command::MoveSelection {
                    rows: (x % 3) as i32 - 1,
                    columns: (x % 3) as i32 - 1,
                },
            };
            let _ = ws.dispatch(cmd).await;

            // refresh known ids
            known.clear();
            let mut q = std::collections::VecDeque::new();
            for r in ws.tree().roots() {
                q.push_back(r.clone());
            }
            while let Some(id) = q.pop_front() {
                if let Some(n) = ws.tree().node(&id) {
                    for c in &n.children {
                        q.push_back(c.clone());
                    }
                    known.push(id);
                }
            }
            if known.is_empty() {
                known.push(NodeId::Backend("local".into()));
            }
            assert_tree_invariants(ws.tree());
            let _ = ws.take_tree_deltas();
        }

        // Reload from persisted tree and confirm invariants hold.
        // Links to non-persisted nodes (tables/notes not yet re-synced) may be
        // skipped with warnings; structural invariants must still hold.
        let spreadsheet2 = SpreadsheetSession::opened(backend.clone())
            .await
            .expect("reopen sqlite spreadsheet");
        let notes2 = NotesSession::opened(Arc::new(RwLock::new(InMemoryNoteStore::new())))
            .await
            .expect("reopen notes");
        let mut ws2 = WorkspaceSession::persisted(spreadsheet2, notes2, backend.clone());
        let warnings = ws2.open_tree().await.expect("reload tree");
        for w in &warnings {
            assert!(
                w.contains("endpoint is missing") || w.contains("missing"),
                "unexpected reload warning: {w}"
            );
        }
        assert_tree_invariants(ws2.tree());

        let _ = std::fs::remove_file(path);
    });
}
