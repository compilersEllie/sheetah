//! PROTOTYPE — throwaway Loro collaboration spike, not production code.
//!
//! Run from the repo root with:
//!   cargo run --manifest-path spikes/loro-spike/Cargo.toml
//!
//! Questions it answers (see docs/loro_collaboration_research.md):
//! concurrent cell edits, peer-local undo after sync, transaction grouping,
//! row-delete-vs-edit, concurrent moves/renames, the deleted-map-child undo
//! pitfall (regular vs mergeable children), and whether a fresh UndoManager
//! can undo after importing a snapshot / shallow snapshot. Every scenario
//! prints the full resulting state; assertions pin the semantics the
//! research doc relies on.

use loro::{
    ContainerTrait, ExportMode, LoroDoc, LoroMap, LoroValue, ToJson, UndoManager, ValueOrContainer,
};
use std::collections::BTreeMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

const TABLE: &str = "t-1";

fn peer(peer_id: u64) -> LoroDoc {
    let doc = LoroDoc::new();
    doc.set_peer_id(peer_id).expect("set peer id");
    doc
}

/// Exchange incremental updates both ways (the transport a P2P layer would
/// provide; here it is just function calls).
fn sync(a: &LoroDoc, b: &LoroDoc) {
    let from_a = a
        .export(ExportMode::updates(&b.oplog_vv()))
        .expect("export a");
    b.import(&from_a).expect("import into b");
    let from_b = b
        .export(ExportMode::updates(&a.oplog_vv()))
        .expect("export b");
    a.import(&from_b).expect("import into a");
}

fn table_map(doc: &LoroDoc) -> LoroMap {
    doc.get_map("tables")
        .ensure_mergeable_map(TABLE)
        .expect("table map")
}

fn cell_map(doc: &LoroDoc, row: &str) -> LoroMap {
    table_map(doc)
        .ensure_mergeable_map("cells")
        .expect("cells map")
        .ensure_mergeable_map(row)
        .expect("row cells")
}

fn set_cell(doc: &LoroDoc, row: &str, column: &str, value: &str) {
    cell_map(doc, row).insert(column, value).expect("set cell");
    doc.commit();
}

fn display(value: &LoroValue) -> String {
    match value {
        LoroValue::Null => "null".to_string(),
        LoroValue::Bool(b) => b.to_string(),
        LoroValue::Double(d) => d.to_string(),
        LoroValue::I64(i) => i.to_string(),
        LoroValue::String(s) => s.to_string(),
        LoroValue::Binary(bytes) => format!("<binary {} bytes>", bytes.len()),
        LoroValue::List(_) => "<list>".to_string(),
        LoroValue::Map(_) => "<map>".to_string(),
        LoroValue::Container(_) => "<container>".to_string(),
    }
}

fn cell_text(doc: &LoroDoc, row: &str, column: &str) -> String {
    match cell_map(doc, row).get(column) {
        Some(ValueOrContainer::Value(value)) => display(&value),
        Some(ValueOrContainer::Container(_)) => "<container>".to_string(),
        None => "<absent>".to_string(),
    }
}

fn order_text(doc: &LoroDoc, key: &str) -> String {
    let list = table_map(doc)
        .ensure_mergeable_movable_list(key)
        .expect("order list");
    list.to_vec()
        .iter()
        .map(display)
        .collect::<Vec<_>>()
        .join(",")
}

fn name_text(doc: &LoroDoc) -> String {
    match table_map(doc).get("name") {
        Some(ValueOrContainer::Value(value)) => display(&value),
        _ => "<absent>".to_string(),
    }
}

fn show(label: &str, doc: &LoroDoc) {
    println!(
        "{label}: rows=[{}] cols=[{}] name={} deep={}",
        order_text(doc, "rows"),
        order_text(doc, "columns"),
        name_text(doc),
        doc.get_deep_value().to_json_value()
    );
}

/// Seed peer A (id 11) with a 2x3 table mirroring a Sheetah seed table,
/// then clone it to peer B (id 22) over the sync path. Undo managers are
/// created after seeding, so seed ops are the baseline, not undoable.
fn seeded_pair() -> (LoroDoc, LoroDoc, UndoManager, UndoManager) {
    let a = peer(11);
    {
        let table = table_map(&a);
        table.insert("name", "Sheet1").expect("name");
        let columns = table
            .ensure_mergeable_movable_list("columns")
            .expect("columns");
        for column in ["f-a", "f-b", "f-c"] {
            columns.push(column).expect("push column");
        }
        let rows = table.ensure_mergeable_movable_list("rows").expect("rows");
        for row in ["r-1", "r-2"] {
            rows.push(row).expect("push row");
        }
    }
    set_cell(&a, "r-1", "f-a", "i:1");
    set_cell(&a, "r-1", "f-b", "s:hello");
    set_cell(&a, "r-1", "f-c", "blank");
    set_cell(&a, "r-2", "f-a", "i:2");
    set_cell(&a, "r-2", "f-b", "i:20");
    set_cell(&a, "r-2", "f-c", "i:3");

    let b = peer(22);
    sync(&a, &b);
    let undo_a = UndoManager::new(&a);
    let undo_b = UndoManager::new(&b);
    (a, b, undo_a, undo_b)
}

fn concurrent_same_cell() {
    println!("\n== concurrent same-cell edits ==");
    let (a, b, _ua, _ub) = seeded_pair();
    set_cell(&a, "r-1", "f-a", "i:100");
    set_cell(&b, "r-1", "f-a", "i:200");
    sync(&a, &b);
    show("a", &a);
    show("b", &b);
    assert_eq!(
        cell_text(&a, "r-1", "f-a"),
        cell_text(&b, "r-1", "f-a"),
        "peers converge on one winner"
    );
    assert_eq!(
        a.get_deep_value().to_json_value(),
        b.get_deep_value().to_json_value(),
        "deep values converge"
    );
}

fn peer_undo_retains_remote_edit() {
    println!("\n== peer-local undo retains remote edit ==");
    let (a, b, mut ua, _ub) = seeded_pair();
    set_cell(&a, "r-1", "f-a", "i:100");
    set_cell(&b, "r-2", "f-b", "i:200");
    sync(&a, &b);

    assert!(ua.undo().expect("undo a"));
    a.commit();
    show("a after undo", &a);
    assert_eq!(cell_text(&a, "r-1", "f-a"), "i:1", "a's edit is undone");
    assert_eq!(cell_text(&a, "r-2", "f-b"), "i:200", "b's edit survives");

    sync(&a, &b);
    assert_eq!(cell_text(&b, "r-1", "f-a"), "i:1");
    assert_eq!(cell_text(&b, "r-2", "f-b"), "i:200");
    show("b after sync", &b);
}

fn grouping_is_one_undo_step() {
    println!("\n== UndoManager grouping ==");
    let (a, _b, mut ua, _ub) = seeded_pair();
    ua.group_start().expect("group start");
    set_cell(&a, "r-1", "f-a", "i:100");
    set_cell(&a, "r-2", "f-b", "i:200");
    ua.group_end();
    a.commit();

    assert!(ua.undo().expect("undo group"));
    a.commit();
    show("a after group undo", &a);
    assert_eq!(cell_text(&a, "r-1", "f-a"), "i:1");
    assert_eq!(cell_text(&a, "r-2", "f-b"), "i:20");
}

fn row_delete_vs_edit() {
    println!("\n== row delete (list removal) vs concurrent edit in that row ==");
    let (a, b, mut ua, _ub) = seeded_pair();
    // A deletes r-1 by removing it from the rows movable list. Its cell
    // map (keyed by stable row id) is retained, only hidden.
    table_map(&a)
        .ensure_mergeable_movable_list("rows")
        .expect("rows")
        .delete(0, 1)
        .expect("delete row r-1");
    a.commit();
    // B, offline, edits a cell in r-1.
    set_cell(&b, "r-1", "f-a", "i:99");
    sync(&a, &b);
    show("a merged", &a);
    assert_eq!(order_text(&a, "rows"), "r-2", "row hidden after merge");
    assert_eq!(
        cell_text(&a, "r-1", "f-a"),
        "i:99",
        "the concurrent edit is retained in the hidden row map"
    );

    assert!(ua.undo().expect("undo row delete"));
    a.commit();
    sync(&a, &b);
    show("a after undo+sync", &a);
    assert_eq!(order_text(&a, "rows"), "r-1,r-2", "undo restores the row");
    assert_eq!(
        cell_text(&a, "r-1", "f-a"),
        "i:99",
        "remote edit visible again with the row"
    );
}

fn concurrent_moves_and_rename() {
    println!("\n== concurrent column moves + concurrent rename ==");
    let (a, b, _ua, _ub) = seeded_pair();
    table_map(&a)
        .ensure_mergeable_movable_list("columns")
        .expect("columns")
        .mov(0, 2)
        .expect("a moves f-a to the end");
    a.commit();
    table_map(&b)
        .ensure_mergeable_movable_list("columns")
        .expect("columns")
        .mov(2, 0)
        .expect("b moves f-c to the front");
    b.commit();
    table_map(&a).insert("name", "Budget").expect("a rename");
    a.commit();
    table_map(&b).insert("name", "Ledger").expect("b rename");
    b.commit();
    sync(&a, &b);
    show("a merged", &a);
    show("b merged", &b);
    assert_eq!(order_text(&a, "columns"), order_text(&b, "columns"));
    assert_eq!(
        name_text(&a),
        name_text(&b),
        "rename converges to one winner"
    );
    assert_eq!(order_text(&a, "columns").split(',').count(), 3);
}

fn formula_text_travels() {
    println!("\n== formula text syncs, value recomputed locally ==");
    let (a, b, _ua, _ub) = seeded_pair();
    set_cell(&a, "r-1", "f-c", "f:=SUM(f-a1:f-a2)");
    set_cell(&b, "r-2", "f-a", "i:5");
    sync(&a, &b);
    show("b merged", &b);
    assert_eq!(cell_text(&b, "r-1", "f-c"), "f:=SUM(f-a1:f-a2)");
    assert_eq!(cell_text(&b, "r-2", "f-a"), "i:5");
}

fn child_container(doc: &LoroDoc, table: &LoroMap, key: &str) -> LoroMap {
    let _ = doc;
    match table.get(key) {
        Some(ValueOrContainer::Container(container)) => {
            LoroMap::try_from_container(container).expect("map child")
        }
        other => panic!("expected container at {key}, got {other:?}"),
    }
}

fn deleted_child_pitfall() {
    println!("\n== undoing a deleted map child: regular vs mergeable ==");
    // Regular child: undo reconstructs a NEW container; concurrent remote
    // edits to the original child stay hidden with it (documented pitfall).
    let (a, b, mut ua, _ub) = seeded_pair();
    let reg_a = table_map(&a)
        .insert_container("scratch-reg", LoroMap::new())
        .expect("regular child");
    reg_a.insert("x", "base").expect("seed regular child");
    a.commit();
    sync(&a, &b);
    let reg_b = child_container(&b, &table_map(&b), "scratch-reg");
    table_map(&a).delete("scratch-reg").expect("a deletes key");
    a.commit();
    reg_b.insert("y", "remote").expect("b edits original child");
    b.commit();
    sync(&a, &b);
    assert!(ua.undo().expect("undo regular delete"));
    a.commit();
    let restored = a.get_deep_value().to_json_value();
    println!(
        "regular restored scratch-reg: {}",
        restored["tables"][TABLE]["scratch-reg"]
    );
    assert_eq!(
        restored["tables"][TABLE]["scratch-reg"]["x"],
        serde_json::json!("base")
    );
    assert!(
        restored["tables"][TABLE]["scratch-reg"].get("y").is_none(),
        "remote edit to the original regular child is NOT resurrected"
    );

    // Mergeable child: same parent/key/type identity is resurfaced by
    // undo, including retained concurrent remote edits.
    let (a, b, mut ua, _ub) = seeded_pair();
    let merge_a = table_map(&a)
        .ensure_mergeable_map("scratch-merge")
        .expect("mergeable child");
    merge_a.insert("x", "base").expect("seed mergeable child");
    a.commit();
    sync(&a, &b);
    let merge_b = table_map(&b)
        .ensure_mergeable_map("scratch-merge")
        .expect("same mergeable child on b");
    table_map(&a)
        .delete("scratch-merge")
        .expect("a deletes key");
    a.commit();
    merge_b
        .insert("y", "remote")
        .expect("b edits mergeable child");
    b.commit();
    sync(&a, &b);
    assert!(ua.undo().expect("undo mergeable delete"));
    a.commit();
    let restored = a.get_deep_value().to_json_value();
    println!(
        "mergeable restored scratch-merge: {}",
        restored["tables"][TABLE]["scratch-merge"]
    );
    assert_eq!(
        restored["tables"][TABLE]["scratch-merge"]["y"],
        serde_json::json!("remote"),
        "remote edit resurfaces with the mergeable child"
    );
}

fn map_delta_deletion_encoding() {
    println!("\n== MapDelta deletion encoding (research Q13) ==");
    let doc = peer(44);
    let map = doc.get_map("m");
    map.insert("k", "v1").expect("insert");
    doc.commit();

    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&log);
    let _sub = map.subscribe(Arc::new(move |event: loro::event::DiffEvent<'_>| {
        for container_diff in &event.events {
            let rendered = match &container_diff.diff {
                loro::event::Diff::Map(delta) => delta
                    .updated
                    .iter()
                    .map(|(key, value)| format!("{key}={value:?}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                other => format!("{other:?}"),
            };
            sink.lock()
                .expect("log lock")
                .push(format!("trigger={} {rendered}", event.triggered_by));
        }
    }));
    log.lock().expect("log lock").clear();

    map.delete("k").expect("delete k");
    doc.commit();
    let recorded = log.lock().expect("log lock").clone();
    for line in &recorded {
        println!("map delta on delete: {line}");
    }
    assert!(!recorded.is_empty(), "deletion produced a map diff event");
    assert!(map.get("k").is_none());
}

fn local_update_streaming() {
    println!("\n== subscribe_local_update: local edit vs undo vs import (research Q14) ==");
    let a = peer(55);
    let calls = Arc::new(AtomicUsize::new(0));
    let bytes_total = Arc::new(AtomicUsize::new(0));
    let (calls_sink, bytes_sink) = (Arc::clone(&calls), Arc::clone(&bytes_total));
    let _sub = a.subscribe_local_update(Box::new(move |bytes: &Vec<u8>| {
        calls_sink.fetch_add(1, Ordering::SeqCst);
        bytes_sink.fetch_add(bytes.len(), Ordering::SeqCst);
        true
    }));
    let mut ua = UndoManager::new(&a);

    set_cell(&a, "r-1", "f-a", "i:1");
    let after_edit = calls.load(Ordering::SeqCst);
    println!(
        "after local edit: calls={after_edit} bytes_total={}",
        bytes_total.load(Ordering::SeqCst)
    );
    assert!(after_edit > 0, "local edit streams update bytes");

    assert!(ua.undo().expect("undo own edit"));
    a.commit();
    let after_undo = calls.load(Ordering::SeqCst);
    println!("undo streamed {} call(s)", after_undo - after_edit);

    let b = peer(66);
    set_cell(&b, "r-1", "f-a", "i:2");
    let updates = b
        .export(ExportMode::updates(&a.oplog_vv()))
        .expect("export b");
    a.import(&updates).expect("import b into a");
    let after_import = calls.load(Ordering::SeqCst);
    println!("import streamed {} call(s)", after_import - after_undo);
}

/// A rebuild-on-diff projection of the spike table, the simplest shape a
/// `Backend` projection could take: read the whole table subtree whenever
/// a root diff says it changed.
#[derive(Debug, PartialEq)]
struct ProjectedGrid {
    name: String,
    columns: Vec<String>,
    rows: Vec<String>,
    cells: BTreeMap<(String, String), String>,
}

fn project(doc: &LoroDoc) -> ProjectedGrid {
    let columns = order_text(doc, "columns")
        .split(',')
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    let rows = order_text(doc, "rows")
        .split(',')
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    let mut cells = BTreeMap::new();
    for row in &rows {
        for column in &columns {
            cells.insert((row.clone(), column.clone()), cell_text(doc, row, column));
        }
    }
    ProjectedGrid {
        name: name_text(doc),
        columns,
        rows,
        cells,
    }
}

fn projection_rebuild_on_diff() {
    println!("\n== rebuild-on-diff projection convergence ==");
    let (a, b, _ua, _ub) = seeded_pair();
    let dirty = Arc::new(AtomicBool::new(false));
    let events = Arc::new(AtomicUsize::new(0));
    let (dirty_sink, events_sink) = (Arc::clone(&dirty), Arc::clone(&events));
    let _sub = a.subscribe_root(Arc::new(move |event: loro::event::DiffEvent<'_>| {
        let _ = event;
        events_sink.fetch_add(1, Ordering::SeqCst);
        dirty_sink.store(true, Ordering::SeqCst);
    }));

    set_cell(&a, "r-1", "f-a", "i:100");
    set_cell(&b, "r-2", "f-b", "i:200");
    sync(&a, &b);
    println!(
        "root events on a: {}, dirty={}",
        events.load(Ordering::SeqCst),
        dirty.load(Ordering::SeqCst)
    );
    assert!(dirty.load(Ordering::SeqCst), "root diff fired");

    let projected_a = project(&a);
    let projected_b = project(&b);
    println!("projected a: {projected_a:?}");
    assert_eq!(projected_a, projected_b, "projections converge after sync");
    assert_eq!(
        projected_a.cells[&("r-1".to_string(), "f-a".to_string())],
        "i:100"
    );
    assert_eq!(
        projected_a.cells[&("r-2".to_string(), "f-b".to_string())],
        "i:200"
    );
}

/// Incremental projection state: the grid plus a flag set when a diff shape
/// cannot be applied incrementally and a full rebuild is required instead.
struct IncrementalProjector {
    grid: ProjectedGrid,
    needs_rebuild: bool,
}

fn index_key(index: &loro::Index) -> Option<String> {
    match index {
        loro::Index::Key(key) => Some(key.to_string()),
        _ => None,
    }
}

/// Apply a list retain/delete/insert script to an order list. Returns false
/// when the script does not consume the old list exactly.
fn apply_list_script(old: &[String], items: &[loro::event::ListDiffItem]) -> Option<Vec<String>> {
    let mut next = Vec::with_capacity(old.len());
    let mut cursor = old.iter();
    for item in items {
        match item {
            loro::event::ListDiffItem::Retain { retain } => {
                for _ in 0..*retain {
                    next.push(cursor.next()?.clone());
                }
            }
            loro::event::ListDiffItem::Delete { delete } => {
                for _ in 0..*delete {
                    cursor.next()?;
                }
            }
            loro::event::ListDiffItem::Insert { insert, .. } => {
                for value in insert {
                    match value {
                        ValueOrContainer::Value(value) => next.push(display(value)),
                        ValueOrContainer::Container(_) => return None,
                    }
                }
            }
        }
    }
    (cursor.next().is_none()).then_some(next)
}

/// Apply one root diff event to the projector, incrementally. Path keys are
/// matched by their logical segment names (`cells`, the row id, `rows`,
/// `columns`, the table id), so the router is the container path, not
/// container identity — mirroring how a real projector would route by
/// walking `ContainerDiff.path`.
fn apply_diff_event(projector: &mut IncrementalProjector, event: &loro::event::DiffEvent<'_>) {
    for container_diff in &event.events {
        let keys: Vec<String> = container_diff
            .path
            .iter()
            .filter_map(|(_, index)| index_key(index))
            .collect();
        match &container_diff.diff {
            loro::event::Diff::Map(delta) => {
                if keys.iter().any(|key| key == "cells") && keys.len() >= 2 {
                    // Row cell map: last path key is the row id.
                    let row = keys.last().expect("cells path has a row");
                    if row == "cells" {
                        continue; // the cells map itself; row diffs arrive separately
                    }
                    for (field, value) in &delta.updated {
                        match value {
                            Some(ValueOrContainer::Value(value)) => {
                                projector
                                    .grid
                                    .cells
                                    .insert((row.clone(), field.to_string()), display(value));
                            }
                            Some(ValueOrContainer::Container(_)) => {}
                            None => {
                                projector
                                    .grid
                                    .cells
                                    .remove(&(row.clone(), field.to_string()));
                            }
                        }
                    }
                } else if keys.last().map(String::as_str) == Some(TABLE) {
                    if let Some(Some(ValueOrContainer::Value(value))) = delta.updated.get("name") {
                        projector.grid.name = display(value);
                    }
                }
            }
            loro::event::Diff::List(items) => {
                let apply = |old: &Vec<String>| apply_list_script(old, items);
                match keys.last().map(String::as_str) {
                    Some("rows") => match apply(&projector.grid.rows) {
                        Some(rows) => projector.grid.rows = rows,
                        None => projector.needs_rebuild = true,
                    },
                    Some("columns") => match apply(&projector.grid.columns) {
                        Some(columns) => projector.grid.columns = columns,
                        None => projector.needs_rebuild = true,
                    },
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// The cells a renderer would show: only rows/columns currently in the
/// order lists. The incremental projector deliberately retains hidden
/// rows' cells (like the doc does), so comparisons go through this filter.
fn visible_cells(grid: &ProjectedGrid) -> ProjectedGrid {
    let rows: std::collections::HashSet<&String> = grid.rows.iter().collect();
    let columns: std::collections::HashSet<&String> = grid.columns.iter().collect();
    ProjectedGrid {
        name: grid.name.clone(),
        columns: grid.columns.clone(),
        rows: grid.rows.clone(),
        cells: grid
            .cells
            .iter()
            .filter(|((row, column), _)| rows.contains(row) && columns.contains(column))
            .map(|((row, column), value)| ((row.clone(), column.clone()), value.clone()))
            .collect(),
    }
}

fn incremental_projection() {
    println!("\n== incremental projection from root diffs (research Q13) ==");
    let (a, b, _ua, _ub) = seeded_pair();
    let projector = Arc::new(Mutex::new(IncrementalProjector {
        grid: project(&a),
        needs_rebuild: false,
    }));
    let sink = Arc::clone(&projector);
    let _sub = a.subscribe_root(Arc::new(move |event: loro::event::DiffEvent<'_>| {
        apply_diff_event(&mut sink.lock().expect("projector lock"), &event);
    }));

    set_cell(&a, "r-1", "f-a", "i:100");
    set_cell(&b, "r-2", "f-b", "i:200");
    table_map(&b).insert("name", "Ledger").expect("b rename");
    b.commit();
    sync(&a, &b);

    // A moves a column; B deletes r-2 from the order list (its cells stay
    // in the doc, hidden). Both must land in the incremental grid.
    table_map(&a)
        .ensure_mergeable_movable_list("columns")
        .expect("columns")
        .mov(0, 2)
        .expect("a moves f-a");
    a.commit();
    table_map(&b)
        .ensure_mergeable_movable_list("rows")
        .expect("rows")
        .delete(1, 1)
        .expect("b deletes r-2");
    b.commit();
    sync(&a, &b);

    let projector = projector.lock().expect("projector lock");
    println!(
        "incremental: needs_rebuild={} rows={:?} cols={:?} name={}",
        projector.needs_rebuild, projector.grid.rows, projector.grid.columns, projector.grid.name
    );
    assert!(!projector.needs_rebuild, "every diff applied incrementally");
    assert_eq!(
        visible_cells(&projector.grid),
        project(&a),
        "incremental projection matches a full rebuild on a"
    );
    assert_eq!(
        visible_cells(&projector.grid),
        project(&b),
        "incremental projection matches a full rebuild on b"
    );
}

fn scale_projection() {
    println!("\n== scale probe: 1,000-row rebuild vs incremental edit (debug build) ==");
    let doc = peer(77);
    {
        let table = table_map(&doc);
        table.insert("name", "Big").expect("name");
        let columns = table
            .ensure_mergeable_movable_list("columns")
            .expect("columns");
        columns.push("f-a").expect("push f-a");
        columns.push("f-b").expect("push f-b");
        let rows = table.ensure_mergeable_movable_list("rows").expect("rows");
        for index in 0..1000 {
            rows.push(format!("r-{index}")).expect("push row");
        }
    }
    for index in 0..1000 {
        let row = format!("r-{index}");
        let cells = cell_map(&doc, &row);
        cells.insert("f-a", format!("i:{index}")).expect("cell a");
        cells.insert("f-b", "s:x").expect("cell b");
    }
    doc.commit();

    let rebuild_start = std::time::Instant::now();
    for _ in 0..20 {
        let _ = project(&doc);
    }
    let rebuild_avg = rebuild_start.elapsed() / 20;

    let projector = Arc::new(Mutex::new(IncrementalProjector {
        grid: project(&doc),
        needs_rebuild: false,
    }));
    let sink = Arc::clone(&projector);
    let _sub = doc.subscribe_root(Arc::new(move |event: loro::event::DiffEvent<'_>| {
        apply_diff_event(&mut sink.lock().expect("projector lock"), &event);
    }));
    let edit_start = std::time::Instant::now();
    set_cell(&doc, "r-500", "f-a", "i:424242");
    let edit_elapsed = edit_start.elapsed();

    let projector = projector.lock().expect("projector lock");
    assert!(!projector.needs_rebuild);
    assert_eq!(visible_cells(&projector.grid), project(&doc));
    let snapshot_len = doc.export(ExportMode::Snapshot).expect("snapshot").len();
    println!(
        "1,000x2 table: full rebuild avg {:?}, single-cell edit+incremental apply {:?}, snapshot {} bytes",
        rebuild_avg, edit_elapsed, snapshot_len
    );
}

/// Scheme-level typed round-trip for the ADR's kind+payload cell encoding.
/// This mirrors Sheetah's `Value` families with local sample enums; pinning
/// it against the real `Value` trait (byte-identical name()/bytes()) is
/// question 7's remaining half.
fn typed_roundtrip_scheme() {
    println!("\n== typed value kind+payload round-trip (scheme level, Q7) ==");
    #[derive(Debug, PartialEq)]
    enum Sample {
        I8(i8),
        I128(i128),
        F32(f32),
        F64(f64),
        Bool(bool),
        Text(String),
        Date(String),
        Blank,
        Formula(String),
    }
    fn encode(sample: &Sample) -> (&'static str, LoroValue) {
        match sample {
            Sample::I8(v) => ("i8", LoroValue::I64(i64::from(*v))),
            Sample::I128(v) => ("i128", LoroValue::String(v.to_string().into())),
            Sample::F32(v) => ("f32", LoroValue::Double(f64::from(*v))),
            Sample::F64(v) => ("f64", LoroValue::Double(*v)),
            Sample::Bool(v) => ("bool", LoroValue::Bool(*v)),
            Sample::Text(v) => ("text", LoroValue::String(v.clone().into())),
            Sample::Date(v) => ("date", LoroValue::String(v.clone().into())),
            Sample::Blank => ("blank", LoroValue::Null),
            Sample::Formula(v) => ("formula", LoroValue::String(v.clone().into())),
        }
    }
    fn decode(kind: &str, value: &LoroValue) -> Sample {
        match (kind, value) {
            ("i8", LoroValue::I64(v)) => Sample::I8(*v as i8),
            ("i128", LoroValue::String(v)) => Sample::I128(v.parse().expect("i128")),
            ("f32", LoroValue::Double(v)) => Sample::F32(*v as f32),
            ("f64", LoroValue::Double(v)) => Sample::F64(*v),
            ("bool", LoroValue::Bool(v)) => Sample::Bool(*v),
            ("text", LoroValue::String(v)) => Sample::Text(v.to_string()),
            ("date", LoroValue::String(v)) => Sample::Date(v.to_string()),
            ("blank", LoroValue::Null) => Sample::Blank,
            ("formula", LoroValue::String(v)) => Sample::Formula(v.to_string()),
            _ => panic!("undecodable kind={kind} value={value:?}"),
        }
    }
    for sample in [
        Sample::I8(-7),
        Sample::I128(i128::MAX),
        Sample::F32(1.25),
        Sample::F64(-0.5),
        Sample::Bool(true),
        Sample::Text("héllo".to_string()),
        Sample::Date("2026-12-12".to_string()),
        Sample::Blank,
        Sample::Formula("=SUM(A1:A2)".to_string()),
    ] {
        let (kind, payload) = encode(&sample);
        assert_eq!(decode(kind, &payload), sample, "round-trip {sample:?}");
        println!("{sample:?} -> ({kind}, {}) -> ok", display(&payload));
    }
}

/// Write one persistence checkpoint: snapshot + pending-import sidecar +
/// version vector, exported first and then stored in a single SQLite
/// transaction (the pattern the Loro persistence tutorial prescribes).
fn save_checkpoint(path: &std::path::Path, generation: i64, peer_id: u64, doc: &LoroDoc) {
    let snapshot = doc.export(ExportMode::Snapshot).expect("snapshot");
    let pending = doc.export_pending_updates().expect("pending sidecar");
    let vv = doc.oplog_vv().encode();

    let mut conn = rusqlite::Connection::open(path).expect("open checkpoint db");
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS checkpoints (
             generation INTEGER PRIMARY KEY,
             peer_id INTEGER NOT NULL,
             snapshot BLOB NOT NULL,
             pending BLOB,
             vv BLOB NOT NULL
         );",
    )
    .expect("create checkpoint table");
    let tx = conn.transaction().expect("checkpoint tx");
    tx.execute(
        "INSERT OR REPLACE INTO checkpoints (generation, peer_id, snapshot, pending, vv)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![generation, peer_id as i64, snapshot, pending, vv],
    )
    .expect("insert checkpoint");
    tx.commit().expect("commit checkpoint");
}

/// Load the newest checkpoint. The stored peer id is restored *before* any
/// bytes are imported, per the peer-id management rules: importing first
/// and setting the id afterwards risks counter reuse for the restored peer.
fn load_checkpoint(path: &std::path::Path) -> (LoroDoc, Vec<u8>) {
    let conn = rusqlite::Connection::open(path).expect("open checkpoint db");
    let (peer_id, snapshot, pending, vv): (i64, Vec<u8>, Option<Vec<u8>>, Vec<u8>) = conn
        .query_row(
            "SELECT peer_id, snapshot, pending, vv FROM checkpoints \
             ORDER BY generation DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("read checkpoint");
    let doc = peer(peer_id as u64);
    doc.import(&snapshot).expect("import checkpoint snapshot");
    if let Some(sidecar) = &pending {
        doc.import(sidecar).expect("import pending sidecar");
    }
    (doc, vv)
}

fn persistence_checkpoint_probe() {
    println!("\n== persistence checkpoint: pending import survives restart (ADR gate 3) ==");
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "loro-spike-checkpoint-{}-{unique}.sqlite",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);

    // A makes change 1; B syncs it and builds change 2 on top of it.
    let a = peer(101);
    set_cell(&a, "r-1", "f-a", "i:1");
    let b = peer(202);
    sync(&a, &b);
    let vv_after_change1 = a.oplog_vv();
    set_cell(&b, "r-1", "f-a", "i:2");

    // C receives ONLY change 2 (its parent change 1 is missing): the
    // import must park it as pending rather than applying or losing it.
    let change2_only = b
        .export(ExportMode::updates(&vv_after_change1))
        .expect("export change2 only");
    let c = peer(303);
    let status = c.import(&change2_only).expect("import change2 into c");
    println!("c import of change2 alone: {status:?}");
    println!(
        "c state before change1 arrives: {}",
        c.get_deep_value().to_json_value()
    );

    // Checkpoint C (snapshot + sidecar + VV), "restart" it with the peer
    // id restored first, and confirm the pending change survived intact.
    save_checkpoint(&path, 1, 303, &c);
    let (c_restarted, stored_vv) = load_checkpoint(&path);
    assert_eq!(
        c_restarted.oplog_vv().encode(),
        stored_vv,
        "version vector round-trips through the checkpoint"
    );
    println!(
        "c after restart (still pending): {}",
        c_restarted.get_deep_value().to_json_value()
    );

    // Delivering change 1 resolves the parked change 2 — nothing lost,
    // nothing applied twice.
    let change1 = a.export(ExportMode::all_updates()).expect("export change1");
    c_restarted.import(&change1).expect("deliver change1");
    assert_eq!(cell_text(&c_restarted, "r-1", "f-a"), "i:2");

    // The restarted peer can keep writing under its restored identity and
    // sync onwards without op-id collisions.
    set_cell(&c_restarted, "r-1", "f-a", "i:3");
    let onward = c_restarted
        .export(ExportMode::updates(&a.oplog_vv()))
        .expect("export onward");
    a.import(&onward).expect("a imports restarted peer's edit");
    assert_eq!(cell_text(&a, "r-1", "f-a"), "i:3");

    // A second checkpoint generation supersedes the first on load.
    save_checkpoint(&path, 2, 303, &c_restarted);
    let (c_final, _) = load_checkpoint(&path);
    assert_eq!(cell_text(&c_final, "r-1", "f-a"), "i:3");
    println!("checkpoint generations 1 (pending) and 2 (resolved) both round-trip");

    let _ = std::fs::remove_file(&path);
}

fn snapshot_restart_undo_probe() {
    println!("\n== snapshot/shallow import + fresh UndoManager probe ==");
    let a = peer(11);
    {
        let table = table_map(&a);
        table.insert("name", "Sheet1").expect("name");
        table
            .ensure_mergeable_movable_list("rows")
            .expect("rows")
            .push("r-1")
            .expect("push row");
    }
    set_cell(&a, "r-1", "f-a", "i:1");
    let ua = UndoManager::new(&a);
    set_cell(&a, "r-1", "f-a", "i:777");
    assert!(ua.can_undo());
    println!("live manager can_undo={}", ua.can_undo());

    let snapshot = a.export(ExportMode::Snapshot).expect("snapshot");
    let shallow = a
        .export(ExportMode::shallow_snapshot(&a.state_frontiers()))
        .expect("shallow snapshot");
    let updates = a
        .export(ExportMode::updates(&LoroDoc::new().oplog_vv()))
        .expect("all updates");
    println!(
        "sizes: snapshot={} shallow={} all_updates={}",
        snapshot.len(),
        shallow.len(),
        updates.len()
    );

    for (label, bytes) in [
        ("snapshot", &snapshot),
        ("shallow", &shallow),
        ("updates", &updates),
    ] {
        // Restart as the SAME peer (stable peer id persisted by the app),
        // then attach a brand-new UndoManager. Deliberately NOT probed here:
        // creating the manager before import (an obvious startup ordering)
        // destructively "undid" the imported snapshot ops, and panicked
        // inside loro-internal on the shallow-snapshot variant. See the
        // research doc's spike-results section for that observation.
        let c = peer(11);
        c.import(bytes).expect("import restart bytes");
        let mut mgr = UndoManager::new(&c);
        let can_before = mgr.can_undo();
        let undone = mgr.undo().expect("probe undo");
        c.commit();
        println!(
            "{label}: imported cell={} fresh-manager can_undo_before={can_before} undo_returned={undone} cell_after={}",
            cell_text(&c, "r-1", "f-a"),
            cell_text(&c, "r-1", "f-a")
        );
    }
}

/// Seed a Loro doc from a live Sheetah session snapshot (the existing-table
/// import seam). Production conversion inside the model would read typed
/// values and the shape's row order via the Backend; through the frontend
/// facade we have display strings and column field ids, which is enough to
/// prove the seeding path.
async fn seeded_from_sheetah_session() {
    println!("\n== seed Loro doc from a live Sheetah session ==");
    let session = sheetah_model::frontend::memory();
    session.open().await.expect("open sheetah session");
    session
        .dispatch(sheetah_model::frontend::Command::StartEdit)
        .await
        .expect("start edit");
    session
        .dispatch(sheetah_model::frontend::Command::Backspace)
        .await
        .expect("clear draft");
    session
        .dispatch(sheetah_model::frontend::Command::InsertText(
            "42".to_string(),
        ))
        .await
        .expect("type 42");
    session
        .dispatch(sheetah_model::frontend::Command::Commit)
        .await
        .expect("commit edit");

    let state = session.state();
    let doc = peer(33);
    let table = table_map(&doc);
    table
        .insert("name", state.active_table_name())
        .expect("name");
    let columns = table
        .ensure_mergeable_movable_list("columns")
        .expect("columns");
    for field_id in &state.column_field_ids {
        columns
            .push(format!("f-{}", field_id))
            .expect("push column");
    }
    let rows = table.ensure_mergeable_movable_list("rows").expect("rows");
    for index in 0..state.cells.len() {
        rows.push(format!("r-{index}")).expect("push row");
    }
    doc.commit();
    for (row, cells) in state.cells.iter().enumerate() {
        for (column, field_id) in state.column_field_ids.iter().enumerate() {
            set_cell(
                &doc,
                &format!("r-{row}"),
                &format!("f-{field_id}"),
                &format!("s:{}", cells[column]),
            );
        }
    }
    show("imported", &doc);
    assert_eq!(cell_text(&doc, "r-0", "f-1"), "s:42");
    assert_eq!(order_text(&doc, "columns").split(',').count(), 4);
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    seeded_from_sheetah_session().await;
    concurrent_same_cell();
    peer_undo_retains_remote_edit();
    grouping_is_one_undo_step();
    row_delete_vs_edit();
    concurrent_moves_and_rename();
    formula_text_travels();
    map_delta_deletion_encoding();
    local_update_streaming();
    projection_rebuild_on_diff();
    incremental_projection();
    scale_projection();
    typed_roundtrip_scheme();
    persistence_checkpoint_probe();
    deleted_child_pitfall();
    snapshot_restart_undo_probe();
    println!("\nspike finished: all scenario assertions held");
}
