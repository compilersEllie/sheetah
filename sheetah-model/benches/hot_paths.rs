//! Regression benches for the hot paths in `docs/performance.md`.
//!
//! Run with:
//! `cargo bench -p sheetah-model --features test-support --bench hot_paths`
//!
//! Formula/fuzzy helpers are reached through the `test-support` re-exports
//! so the shipped frontend contract stays unchanged.

#[cfg(feature = "backend-sqlite")]
use criterion::async_executor::FuturesExecutor;
use criterion::{Criterion, criterion_group, criterion_main};
#[cfg(feature = "backend-sqlite")]
use sheetah_model::frontend::local_at;
use sheetah_model::frontend::{
    Command, SpreadsheetState, TextSearchIndex, memory, parse_search_query, render_markdown_cached,
};
use sheetah_model::test_support::formula::{FormulaCell, dependency_order, parse_formula};
use sheetah_model::test_support::note_search::fuzzy_score;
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

    // The 2b measure: session.state() is an Arc refcount bump since the
    // copy-on-write snapshot landed (was a full deep clone, ~367µs).
    let session = futures::executor::block_on(async {
        let session = memory();
        session.open().await.expect("memory session opens");
        for _ in 0..ROWS {
            session.dispatch(Command::AddRow).await.expect("add row");
        }
        session
    });
    c.bench_function("session.state() Arc snapshot (1k rows)", |b| {
        b.iter(|| black_box(session.state()));
    });

    let index = search_index();
    c.bench_function("TextSearchIndex find_literal (500 docs)", |b| {
        b.iter(|| index.find_literal(black_box("repeated")));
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

    // Slice 3 measures: full-database flush on Save, and a plain cell
    // commit (set_cell + recalc) on a 4-table SQLite database whose first
    // table has ~500 rows. Seeding happens once, outside the timed loops.
    #[cfg(feature = "backend-sqlite")]
    {
        let dir = std::env::temp_dir().join(format!("sheetah-hot-bench-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("bench.sqlite");
        let _ = std::fs::remove_file(&path);
        let session = futures::executor::block_on(async {
            let session = local_at(&path);
            session.open().await.expect("sqlite session opens");
            for _ in 0..500 {
                session.dispatch(Command::AddRow).await.expect("seed row");
            }
            for _ in 0..3 {
                session
                    .dispatch(Command::CreateTable)
                    .await
                    .expect("seed table");
            }
            session
        });
        c.bench_function("sqlite Save (flush, 4 tables, ~500 rows)", |b| {
            b.to_async(FuturesExecutor).iter(|| {
                let session = &session;
                async move {
                    session.dispatch(Command::Save).await.expect("save");
                }
            });
        });
        c.bench_function("sqlite cell commit (no formulas)", |b| {
            b.to_async(FuturesExecutor).iter(|| {
                let session = &session;
                async move {
                    session.start_edit();
                    // Numeric: the seeded columns infer a Number kind, and
                    // an invalid draft would bail before set_cell/flush.
                    session.set_edit_draft("123");
                    session.dispatch(Command::Commit).await.expect("commit");
                }
            });
        });
    }
}

criterion_group!(benches, hot_paths);
criterion_main!(benches);
