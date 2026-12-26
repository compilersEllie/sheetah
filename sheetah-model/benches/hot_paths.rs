//! Regression benches for the hot paths in `docs/performance.md`.
//!
//! Run with:
//! `cargo bench -p sheetah-model --features test-support --bench hot_paths`
//!
//! Formula/fuzzy helpers are reached through the `test-support` re-exports
//! so the shipped frontend contract stays unchanged.

use criterion::async_executor::FuturesExecutor;
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use sheetah_model::frontend::{
    Command, FileNoteStore, NodeId, NoteId, NoteStore, NoteUid, SpreadsheetState, TextSearchIndex,
    TreeCommand, WorkspaceSession, memory, memory_notes, parse_search_query,
    render_markdown_cached,
};
use sheetah_model::notes_command::NotesCommand;
use sheetah_model::test_support::backend::{Backend as _, BackendOptions};
use sheetah_model::test_support::backends::in_memory::InMemoryBackend;
use sheetah_model::test_support::backends::sqlite::SqliteBackend;
use sheetah_model::test_support::editor::{Index, Pos};
use sheetah_model::test_support::formula::{FormulaCell, dependency_order, parse_formula};
use sheetah_model::test_support::note_search::fuzzy_score;
use sheetah_model::test_support::shape::FieldInfo;
use sheetah_model::test_support::table::{Table, TableId, TableName};
use sheetah_model::test_support::value::{Value, ValueInfo, Values2D};
use std::hint::black_box;

const FORMULAS: u32 = 1_000;
const ROWS: u32 = 1_000;
const COLUMNS: usize = 8;
const DOCS: u64 = 500;

fn formula_cells() -> Vec<FormulaCell> {
    (0..FORMULAS)
        .map(|row| {
            let text = if row == 0 {
                "=1".to_string()
            } else {
                // A{row} is the 1-based number of the previous row (0-based row-1).
                format!("=A{row}+1")
            };
            FormulaCell {
                pos: (0, row),
                formula: parse_formula(&text).expect("parseable formula"),
            }
        })
        .collect()
}

fn wide_state() -> SpreadsheetState {
    let cells: Vec<Vec<String>> = (0..ROWS)
        .map(|row| {
            (0..COLUMNS)
                .map(|column| format!("row-{row}-column-{column}-some-longer-cell-text"))
                .collect()
        })
        .collect();
    SpreadsheetState {
        row_order: (0..ROWS).collect(),
        cells,
        ..Default::default()
    }
}

fn search_index() -> TextSearchIndex {
    let mut index = TextSearchIndex::new();
    for id in 0..DOCS {
        index.add(
            id,
            format!(
                "the quick brown fox {id} jumps over the lazy dog {id} repeated repeated needle"
            ),
        );
    }
    index
}

fn bench_table(name: &str, columns: u32, rows: u32) -> Table {
    let mut table = Table::named(TableName {
        name: Some(name.to_string()),
        clash: 0,
    });
    let mut field_id = 1;
    for _ in 0..columns {
        table
            .shape
            .add_field(FieldInfo::new(field_id, None, ValueInfo::default()))
            .expect("column field");
        table
            .shape
            .columns
            .add(None, field_id)
            .expect("column dimension");
        field_id += 1;
    }
    for _ in 0..rows {
        table
            .shape
            .add_field(FieldInfo::new(field_id, None, ValueInfo::default()))
            .expect("row field");
        table.shape.rows.add(None, field_id).expect("row dimension");
        field_id += 1;
    }
    table
}

/// Seed a SQLite bench database with `tables` sheets of `ROWS` rows and
/// flush once, returning the backend and the first table's id.
fn seed_flush_backend(path: &std::path::Path, tables: u32) -> (SqliteBackend, TableId) {
    let _ = std::fs::remove_file(path);
    let mut backend = SqliteBackend::new(BackendOptions {
        name: "bench".to_string(),
        version: "0".to_string(),
        relative_path: path.to_path_buf(),
        connection: None,
    });
    let first_id = futures::executor::block_on(async {
        backend.setup().await.expect("bench backend setup");
        let mut first = None;
        for index in 0..tables {
            let table = bench_table(&format!("Sheet{index}"), 4, ROWS);
            let id = table.id();
            backend.insert(id, table).await.expect("bench insert");
            let values: Vec<_> = (0..4 * ROWS)
                .map(|cell| Box::new(format!("row-{}-cell-{cell}", cell / 4)) as Box<_>)
                .collect();
            backend
                .set_data(
                    id,
                    &Pos {
                        column: Index::new(0),
                        row: Index::new(0),
                    },
                    Values2D::new(Index::new(4), Index::new(ROWS), values).expect("seed grid"),
                )
                .await
                .expect("seed data");
            if first.is_none() {
                first = Some(id);
            }
        }
        backend.flush().await.expect("seed flush");
        first.expect("seeded tables")
    });
    (backend, first_id)
}

/// Bench one-cell-touch + flush against a seeded backend. Comparing the
/// 4-table and 1-table variants is the dirty-flush regression guard: the
/// 4-table flush must stay within a small factor of the 1-table flush
/// because only the touched table is rewritten either way.
fn register_flush_bench(
    c: &mut Criterion,
    backend: &mut SqliteBackend,
    first_id: TableId,
    name: &'static str,
) {
    c.bench_function(name, |b| {
        b.iter(|| {
            futures::executor::block_on(async {
                backend
                    .set_data(
                        first_id,
                        &Pos {
                            column: Index::new(0),
                            row: Index::new(0),
                        },
                        Values2D::new(
                            Index::new(1),
                            Index::new(1),
                            vec![Box::new("changed".to_string())],
                        )
                        .expect("one cell"),
                    )
                    .await
                    .expect("bench set_data");
                backend.flush().await.expect("bench flush");
            });
        });
    });
}

fn hot_paths(c: &mut Criterion) {
    let cells = formula_cells();
    c.bench_function("dependency_order (1k chain)", |b| {
        b.iter(|| dependency_order(black_box(&cells), (1, FORMULAS)));
    });

    let state = wide_state();
    c.bench_function("desired_column_widths (1k x 8)", |b| {
        b.iter(|| state.desired_column_widths());
    });
    c.bench_function("SpreadsheetState owned clone (1k x 8)", |b| {
        b.iter(|| black_box(state.clone()));
    });

    // session.state() is an owned clone of the one open table's session
    // state (the Arc copy-on-write snapshot was removed with it): guard
    // its cost against accidental deepening beyond that one table.
    let session = futures::executor::block_on(async {
        let session = memory();
        session.open().await.expect("memory session opens");
        for _ in 0..ROWS {
            session.dispatch(Command::AddRow).await.expect("add row");
        }
        session
    });
    c.bench_function("session.state() owned clone (1k rows)", |b| {
        b.iter(|| black_box(session.state()));
    });

    let index = search_index();
    c.bench_function("TextSearchIndex find_literal (500 docs)", |b| {
        b.iter(|| index.find_literal(black_box("repeated")));
    });
    let mut replace_index = search_index();
    c.bench_function("TextSearchIndex replace one doc (500 docs)", |b| {
        b.iter(|| {
            replace_index.add(250, "replacement body with repeated repeated words");
        });
    });
    c.bench_function("TextSearchIndex find regex (500 docs)", |b| {
        let query = parse_search_query("/quick brown fox [0-9]+/");
        b.iter(|| index.find(black_box(&query)));
    });

    let source = "# Heading\n\nSome **bold** prose with a [link](https://example.com) \
                  and enough text to make the clone measurable on every hit.\n"
        .repeat(20);
    // Warm the cache so this measures the hit path (hash + lock + clone).
    let _ = render_markdown_cached(&source);
    c.bench_function("render_markdown_cached hit", |b| {
        b.iter(|| render_markdown_cached(black_box(&source)));
    });

    c.bench_function("fuzzy_score (title match)", |b| {
        b.iter(|| fuzzy_score(black_box("quickbrown"), black_box("The Quick Brown Fox")));
    });

    // --- perf review candidates (baseline) ---

    // F: Values2D structural ops
    {
        let make = |rows: u32, cols: u32| {
            let values: Vec<Box<dyn Value>> = (0..rows * cols)
                .map(|i| Box::new(i as i32) as Box<dyn Value>)
                .collect();
            Values2D::new(Index::new(cols), Index::new(rows), values).expect("grid")
        };
        c.bench_function("Values2D remove_row (1k x 20)", |b| {
            b.iter_batched(
                || make(1000, 20),
                |mut grid| {
                    grid.remove_row(Index::new(500)).expect("remove");
                    black_box(grid)
                },
                BatchSize::SmallInput,
            );
        });
        c.bench_function("Values2D remove_column (1k x 20)", |b| {
            b.iter_batched(
                || make(1000, 20),
                |mut grid| {
                    grid.remove_column(Index::new(10)).expect("remove");
                    black_box(grid)
                },
                BatchSize::SmallInput,
            );
        });
        c.bench_function("Values2D move_column (1k x 20)", |b| {
            b.iter_batched(
                || make(1000, 20),
                |mut grid| {
                    grid.move_column(Index::new(2), Index::new(18))
                        .expect("move");
                    black_box(grid)
                },
                BatchSize::SmallInput,
            );
        });
    }

    // B: per-cell set triggers full-column schema refresh
    {
        let mut backend = InMemoryBackend::new(BackendOptions {
            name: "bench".to_string(),
            version: "0".to_string(),
            relative_path: std::path::PathBuf::from(":memory:"),
            connection: None,
        });
        let table = bench_table("Bench", 4, ROWS);
        let id = table.id();
        futures::executor::block_on(async {
            backend.setup().await.expect("setup");
            backend.insert(id, table).await.expect("insert");
            let values: Vec<Box<dyn Value>> = (0..4 * ROWS)
                .map(|i| Box::new(i as i32) as Box<dyn Value>)
                .collect();
            backend
                .set_data(
                    id,
                    &Pos {
                        column: Index::new(0),
                        row: Index::new(0),
                    },
                    Values2D::new(Index::new(4), Index::new(ROWS), values).expect("grid"),
                )
                .await
                .expect("seed");
        });
        let mut n: i32 = 0;
        c.bench_function(
            "InMemoryBackend set_data 1 cell (1k rows, schema refresh)",
            |b| {
                b.iter(|| {
                    n = n.wrapping_add(1);
                    futures::executor::block_on(async {
                        backend
                            .set_data(
                                id,
                                &Pos {
                                    column: Index::new(0),
                                    row: Index::new(500),
                                },
                                Values2D::new(Index::new(1), Index::new(1), vec![Box::new(n)])
                                    .expect("cell"),
                            )
                            .await
                            .expect("set");
                    });
                });
            },
        );
    }

    // A/D: state snapshot/cell clone cost
    {
        let session = futures::executor::block_on(async {
            let session = memory();
            session.open().await.expect("memory session opens");
            for _ in 0..ROWS {
                session.dispatch(Command::AddRow).await.expect("add row");
            }
            session
        });
        c.bench_function("session.cells() clone (1k rows)", |b| {
            b.iter(|| black_box(session.cells()));
        });
        c.bench_function("session.with_state read selected (1k rows)", |b| {
            b.iter(|| session.with_state(|s| black_box(s.selected)));
        });
    }

    // C: recalc on formula-heavy table (independent formulas)
    {
        let session = futures::executor::block_on(async {
            let session = memory();
            session.open().await.expect("memory session opens");
            session.dispatch(Command::AddColumn).await.expect("add col");
            for row in 0..200u32 {
                session.dispatch(Command::AddRow).await.expect("add row");
                session.select_cell(0, row);
                session.start_edit();
                session.set_edit_draft((row as i64).to_string());
                session.dispatch(Command::Commit).await.expect("commit A");
                session.select_cell(1, row);
                session.start_edit();
                session.set_edit_draft(format!("=A{}*2", row + 1));
                session.dispatch(Command::Commit).await.expect("commit B");
            }
            session
        });
        c.bench_function("formula recalc edit (200 rows, 200 formulas)", |b| {
            b.to_async(FuturesExecutor).iter(|| {
                let session = &session;
                async move {
                    session.select_cell(0, 0);
                    session.start_edit();
                    session.set_edit_draft("99");
                    session.dispatch(Command::Commit).await.expect("commit");
                }
            });
        });
    }

    // E: value overhead microbenches
    {
        let v: Box<dyn Value> = Box::new(12345i32);
        c.bench_function("Value name() i32", |b| b.iter(|| black_box(v.name())));
        c.bench_function("Value bytes() i32", |b| b.iter(|| black_box(v.bytes())));
        c.bench_function("Value cloned() i32", |b| b.iter(|| black_box(v.cloned())));
        let s: Box<dyn Value> = Box::new(String::from("hello world this is a cell"));
        c.bench_function("Value bytes() String", |b| b.iter(|| black_box(s.bytes())));
        c.bench_function("Value to_text() String", |b| {
            b.iter(|| black_box(s.to_text()))
        });
    }

    // Slice 3c measure: a cell commit on a 1k-row memory-backed table.
    // Undo recording used to capture the whole grid twice per commit.
    {
        let session = futures::executor::block_on(async {
            let session = memory();
            session.open().await.expect("memory session opens");
            for _ in 0..ROWS {
                session.dispatch(Command::AddRow).await.expect("seed row");
            }
            session
        });
        c.bench_function("memory cell commit (1k rows, undo capture)", |b| {
            b.to_async(FuturesExecutor).iter(|| {
                let session = &session;
                async move {
                    session.start_edit();
                    session.set_edit_draft("42");
                    session.dispatch(Command::Commit).await.expect("commit");
                }
            });
        });
    }

    // Perf slice 3 measure: flush after touching one cell of one table.
    // Whole-database rewrites scale with every table; dirty-tracked flush
    // should only rewrite the touched one, so the 4-table variant must stay
    // within a small factor of the 1-table variant (see the regression
    // script's ratio checks).
    let dir = std::env::temp_dir();
    let pid = std::process::id();
    let (mut four, four_first) =
        seed_flush_backend(&dir.join(format!("sheetah-flush-bench-4-{pid}.sqlite")), 4);
    register_flush_bench(
        c,
        &mut four,
        four_first,
        "sqlite flush after set_data one cell (4 tables x 1k rows)",
    );
    let _ = futures::executor::block_on(four.destroy());

    let (mut one, one_first) =
        seed_flush_backend(&dir.join(format!("sheetah-flush-bench-1-{pid}.sqlite")), 1);
    register_flush_bench(
        c,
        &mut one,
        one_first,
        "sqlite flush after set_data one cell (1 table x 1k rows)",
    );
    let _ = futures::executor::block_on(one.destroy());

    // Perf slice 4 measure: listing a 200-note vault after one own write.
    // Full rescans re-read and re-parse every file; updating the one cache
    // entry should keep this close to the warm-cache listing.
    let vault_dir =
        std::env::temp_dir().join(format!("sheetah-vault-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&vault_dir);
    std::fs::create_dir_all(&vault_dir).expect("vault dir");
    let mut seed_id = None;
    let mut seed_source = String::new();
    for index in 0..200 {
        let uid = NoteUid::from_u128(10_000 + index as u128);
        let source = format!(
            "---\nuid: {uid}\ntitle: Note {index}\ntags: [bench]\n---\n# Note {index}\nBody with a link to [[note-001]] and searchable needle {index}.\n"
        );
        std::fs::write(vault_dir.join(format!("note-{index:03}.md")), &source).expect("seed note");
        if index == 0 {
            seed_id = Some(NoteId::new(uid, "note-000").expect("seed id"));
            seed_source = source;
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("bench runtime");
    let mut store = FileNoteStore::new(&vault_dir);
    let seed_id = seed_id.expect("seeded");
    runtime.block_on(async {
        let listed = store.list_notes().await.expect("warm vault cache");
        assert_eq!(listed.len(), 200);
    });
    c.bench_function("vault list_notes (200 notes, warm cache)", |b| {
        b.iter(|| {
            runtime.block_on(async { black_box(store.list_notes().await.expect("list notes")) })
        });
    });
    c.bench_function("vault list_notes after one put_note (200 notes)", |b| {
        b.iter(|| {
            runtime.block_on(async {
                store
                    .put_note(&seed_id, seed_source.clone())
                    .await
                    .expect("bench put_note");
                black_box(store.list_notes().await.expect("list notes"))
            })
        });
    });
    // External-edit path: one file changes behind the store's back (the
    // watcher-refresh case). Per-file reuse should re-read only that file.
    let mut edit_counter = 0usize;
    c.bench_function("vault list_notes after one external edit (200 notes)", |b| {
        b.iter(|| {
            edit_counter += 1;
            let edited = format!(
                "---\nuid: {}\ntitle: Note 0\ntags: [bench]\n---\n# Note 0\nExternally edited {}. {}\n",
                seed_id.uid,
                edit_counter,
                "x".repeat(edit_counter % 64)
            );
            std::fs::write(vault_dir.join("note-000.md"), &edited).expect("external edit");
            runtime.block_on(async {
                black_box(store.list_notes().await.expect("list notes"))
            })
        });
    });
    let _ = std::fs::remove_dir_all(&vault_dir);

    // Command dispatch to ready-state (docs/performance.md: command->ready).
    // These measure end-to-end dispatch on a seeded session: key-equivalent
    // command in, session settled out.
    let dispatch_session = runtime.block_on(async {
        let session = memory();
        session.open().await.expect("memory session opens");
        for _ in 0..ROWS {
            session.dispatch(Command::AddRow).await.expect("add row");
        }
        session
    });
    let mut down = true;
    c.bench_function("command dispatch MoveSelection (1k rows)", |b| {
        b.iter(|| {
            runtime.block_on(async {
                let cmd = if down {
                    Command::MoveSelection {
                        columns: 0,
                        rows: 1,
                    }
                } else {
                    Command::MoveSelection {
                        columns: 0,
                        rows: -1,
                    }
                };
                down = !down;
                dispatch_session.dispatch(cmd).await.expect("move");
            });
        });
    });
    c.bench_function("command dispatch edit cycle to ready (1k rows)", |b| {
        b.iter(|| {
            runtime.block_on(async {
                dispatch_session
                    .dispatch(Command::SelectCell { column: 0, row: 0 })
                    .await
                    .expect("select");
                dispatch_session
                    .dispatch(Command::StartEdit)
                    .await
                    .expect("start edit");
                dispatch_session
                    .dispatch(Command::SetDraftText("42".to_string()))
                    .await
                    .expect("set draft");
                dispatch_session
                    .dispatch(Command::Commit)
                    .await
                    .expect("commit");
            });
        });
    });
    c.bench_function("command dispatch StartEdit (1k rows)", |b| {
        b.iter(|| {
            runtime.block_on(async {
                dispatch_session
                    .dispatch(Command::SelectCell { column: 0, row: 0 })
                    .await
                    .expect("select");
                dispatch_session
                    .dispatch(Command::StartEdit)
                    .await
                    .expect("start edit");
                dispatch_session
                    .dispatch(Command::Cancel)
                    .await
                    .expect("cancel");
            });
        });
    });
    c.bench_function("command dispatch AddRow (1k rows)", |b| {
        b.iter_batched(
            || {
                runtime.block_on(async {
                    let session = memory();
                    session.open().await.expect("memory session opens");
                    for _ in 0..ROWS {
                        session.dispatch(Command::AddRow).await.expect("add row");
                    }
                    session
                })
            },
            |session| {
                runtime.block_on(async {
                    session.dispatch(Command::AddRow).await.expect("add row");
                });
            },
            BatchSize::SmallInput,
        );
    });
    c.bench_function("command dispatch palette open+type+cancel (1k rows)", |b| {
        b.iter(|| {
            runtime.block_on(async {
                dispatch_session
                    .dispatch(Command::BeginCommandPalette)
                    .await
                    .expect("open palette");
                dispatch_session
                    .dispatch(Command::InsertText("save".to_string()))
                    .await
                    .expect("query");
                dispatch_session
                    .dispatch(Command::Cancel)
                    .await
                    .expect("cancel");
            });
        });
    });
    c.bench_function("command dispatch Undo/Redo (1k rows)", |b| {
        b.iter(|| {
            runtime.block_on(async {
                dispatch_session
                    .dispatch(Command::SelectCell { column: 0, row: 0 })
                    .await
                    .expect("select");
                dispatch_session
                    .dispatch(Command::StartEdit)
                    .await
                    .expect("start");
                dispatch_session
                    .dispatch(Command::SetDraftText("99".to_string()))
                    .await
                    .expect("draft");
                dispatch_session
                    .dispatch(Command::Commit)
                    .await
                    .expect("commit");
                dispatch_session
                    .dispatch(Command::Undo)
                    .await
                    .expect("undo");
                dispatch_session
                    .dispatch(Command::Redo)
                    .await
                    .expect("redo");
            });
        });
    });
    // Notes command dispatch to ready-state.
    let notes_session = runtime.block_on(async {
        let session = memory_notes();
        session.open().await.expect("memory notes session opens");
        session
            .dispatch(NotesCommand::NewNote)
            .await
            .expect("seed note");
        session
    });
    c.bench_function("notes command dispatch edit+commit to ready", |b| {
        b.iter(|| {
            runtime.block_on(async {
                notes_session
                    .dispatch(NotesCommand::StartEdit)
                    .await
                    .expect("start edit");
                notes_session
                    .dispatch(NotesCommand::InsertText("hi".to_string()))
                    .await
                    .expect("insert");
                notes_session
                    .dispatch(NotesCommand::CommitEdit)
                    .await
                    .expect("commit");
            });
        });
    });
    c.bench_function("notes command dispatch search open+cancel to ready", |b| {
        b.iter(|| {
            runtime.block_on(async {
                notes_session
                    .dispatch(NotesCommand::BeginQuickSwitch)
                    .await
                    .expect("open search");
                notes_session
                    .dispatch(NotesCommand::SetSearchQuery("trip".to_string()))
                    .await
                    .expect("query");
                notes_session
                    .dispatch(NotesCommand::CancelSearch)
                    .await
                    .expect("cancel");
            });
        });
    });

    // Workspace/tree command dispatch (docs/performance.md §10.5 command->ready).
    c.bench_function(
        "command dispatch TreeCommand CreateDirectory (workspace)",
        |b| {
            b.iter_batched(
                || {
                    let mut ws = WorkspaceSession::new(memory(), memory_notes());
                    runtime.block_on(async {
                        ws.dispatch(Command::Tree(TreeCommand::AddBackend {
                            name: "main".to_string(),
                        }))
                        .await
                        .expect("seed backend");
                    });
                    ws
                },
                |mut ws| {
                    runtime.block_on(async {
                        ws.dispatch(Command::Tree(TreeCommand::CreateDirectory {
                            parent: NodeId::Backend("main".to_string()),
                            name: "docs".to_string(),
                        }))
                        .await
                        .expect("create directory");
                        black_box(ws.take_tree_deltas());
                    });
                },
                BatchSize::SmallInput,
            );
        },
    );

    // Representative small/medium start states for command->ready budgets.
    for (label, rows) in [("small 10 rows", 10usize), ("medium 200 rows", 200usize)] {
        let session = runtime.block_on(async {
            let session = memory();
            session.open().await.expect("memory session opens");
            for _ in 0..rows {
                session.dispatch(Command::AddRow).await.expect("add row");
            }
            session
        });
        let mut down = true;
        c.bench_function(&format!("command dispatch MoveSelection ({label})"), |b| {
            b.iter(|| {
                runtime.block_on(async {
                    let cmd = if down {
                        Command::MoveSelection {
                            columns: 0,
                            rows: 1,
                        }
                    } else {
                        Command::MoveSelection {
                            columns: 0,
                            rows: -1,
                        }
                    };
                    down = !down;
                    session.dispatch(cmd).await.expect("move");
                });
            });
        });
        c.bench_function(
            &format!("command dispatch edit cycle to ready ({label})"),
            |b| {
                b.iter(|| {
                    runtime.block_on(async {
                        session
                            .dispatch(Command::SelectCell { column: 0, row: 0 })
                            .await
                            .expect("select");
                        session
                            .dispatch(Command::StartEdit)
                            .await
                            .expect("start edit");
                        session
                            .dispatch(Command::SetDraftText("42".to_string()))
                            .await
                            .expect("set draft");
                        session.dispatch(Command::Commit).await.expect("commit");
                    });
                });
            },
        );
    }

    // Mixed command sequence on a representative seeded state (deterministic).
    let mixed_session = runtime.block_on(async {
        let session = memory();
        session.open().await.expect("memory session opens");
        for _ in 0..200 {
            session.dispatch(Command::AddRow).await.expect("add row");
        }
        session
    });
    c.bench_function("command dispatch mixed sequence to ready (200 rows)", |b| {
        b.iter(|| {
            runtime.block_on(async {
                mixed_session
                    .dispatch(Command::MoveSelection {
                        columns: 0,
                        rows: 1,
                    })
                    .await
                    .expect("move");
                mixed_session
                    .dispatch(Command::StartEdit)
                    .await
                    .expect("edit");
                mixed_session
                    .dispatch(Command::SetDraftText("x".to_string()))
                    .await
                    .expect("draft");
                mixed_session
                    .dispatch(Command::Commit)
                    .await
                    .expect("commit");
                mixed_session
                    .dispatch(Command::BeginCommandPalette)
                    .await
                    .expect("palette");
                mixed_session
                    .dispatch(Command::Cancel)
                    .await
                    .expect("cancel");
                mixed_session.dispatch(Command::Undo).await.expect("undo");
                mixed_session.dispatch(Command::Redo).await.expect("redo");
            });
        });
    });

    // Seeded-random command sequence (deterministic) representing random start states.
    let random_session = runtime.block_on(async {
        let session = memory();
        session.open().await.expect("memory session opens");
        for _ in 0..200 {
            session.dispatch(Command::AddRow).await.expect("add row");
        }
        session
    });
    c.bench_function(
        "command dispatch seeded-random sequence to ready (200 rows)",
        |b| {
            let mut rng: u64 = 0xC0FFEE;
            b.iter(|| {
                runtime.block_on(async {
                    for _ in 0..8 {
                        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                        let cmd = match (rng >> 32) as u8 % 6 {
                            0 => Command::MoveSelection {
                                columns: 0,
                                rows: 1,
                            },
                            1 => Command::MoveSelection {
                                columns: 0,
                                rows: -1,
                            },
                            2 => Command::StartEdit,
                            3 => Command::SetDraftText("z".to_string()),
                            4 => Command::Commit,
                            _ => Command::Cancel,
                        };
                        let _ = random_session.dispatch(cmd).await;
                    }
                    // Ensure ready-state for next iteration.
                    let _ = random_session.dispatch(Command::Cancel).await;
                    let _ = random_session.dispatch(Command::Cancel).await;
                });
            });
        },
    );
}

fn bench_startup_paths(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    // Notes open/list with a moderate vault.
    c.bench_function("notes open/list (500 notes)", |b| {
        b.iter(|| {
            runtime.block_on(async {
                let store = std::sync::Arc::new(tokio::sync::RwLock::new(
                    sheetah_model::frontend::InMemoryNoteStore::new(),
                ));
                {
                    let mut s = store.write().await;
                    for i in 0..500 {
                        let id = NoteId::new(NoteUid::new(), &format!("note-{i}")).unwrap();
                        let body = format!("# Note {i}\n\nBody text {i} with some searchable content.");
                        s.put_note(&id, body).await.unwrap();
                    }
                }
                let session = sheetah_model::frontend::NotesSession::opened(store).await.unwrap();
                black_box(session.state().notes.len());
            });
        });
    });

    // Warm index: cold (no disk cache) vs hot (disk cache present).
    let store = std::sync::Arc::new(tokio::sync::RwLock::new(
        sheetah_model::frontend::InMemoryNoteStore::new(),
    ));
    runtime.block_on(async {
        let mut s = store.write().await;
        for i in 0..500 {
            let id = NoteId::new(NoteUid::new(), &format!("note-{i}")).unwrap();
            let body = format!("# Note {i}\n\nBody text {i} with some searchable content.");
            s.put_note(&id, body).await.unwrap();
        }
    });
    let dir = std::env::temp_dir().join("sheetah-bench-search-cache");
    std::fs::create_dir_all(&dir).unwrap();
    let cache = dir.join("cache.json");

    c.bench_function("search warm index cold disk cache (500 notes)", |b| {
        b.iter(|| {
            runtime.block_on(async {
                let _ = std::fs::remove_file(&cache);
                let session = sheetah_model::frontend::NotesSession::opened(store.clone()).await.unwrap();
                session.warm_search_index_with_disk_cache(&|_, _| {}, Some(cache.clone())).await.unwrap();
            });
        });
    });
    // warm once to create cache
    runtime.block_on(async {
        let session = sheetah_model::frontend::NotesSession::opened(store.clone()).await.unwrap();
        session.warm_search_index_with_disk_cache(&|_, _| {}, Some(cache.clone())).await.unwrap();
    });
    c.bench_function("search warm index hot disk cache (500 notes)", |b| {
        b.iter(|| {
            runtime.block_on(async {
                let session = sheetah_model::frontend::NotesSession::opened(store.clone()).await.unwrap();
                session.warm_search_index_with_disk_cache(&|_, _| {}, Some(cache.clone())).await.unwrap();
            });
        });
    });
}

criterion_group!(benches, hot_paths, bench_startup_paths);
criterion_main!(benches);
