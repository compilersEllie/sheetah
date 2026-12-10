//! Phase 0 contract cross-checks (see `docs/contract_plan.md`).
//!
//! These tests keep the capability matrices in `docs/feature_status.md`, the
//! rosters in `docs/frontend_backend_traits.md`, and relative links in the
//! contract docs in agreement. They read only documentation under `docs/`;
//! when the `FrontendFeature`/`BackendFeature` enums land (Phase 1), the
//! expected rosters below must match their `id()` values exactly.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn docs_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs")
}

fn read_doc(name: &str) -> String {
    let path = docs_dir().join(name);
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

/// Lines under `heading` (exact heading line) up to the next level-2 heading.
fn section_lines<'a>(text: &'a str, heading: &str) -> Vec<&'a str> {
    let mut inside = false;
    let mut lines = Vec::new();
    for line in text.lines() {
        if line.trim() == heading {
            inside = true;
            continue;
        }
        if inside && line.starts_with("## ") {
            break;
        }
        if inside {
            lines.push(line);
        }
    }
    assert!(!lines.is_empty(), "section not found or empty: {heading}");
    lines
}

/// Table rows as trimmed cells (leading/trailing empty split artefacts kept).
fn matrix_rows(lines: &[&str]) -> Vec<Vec<String>> {
    lines
        .iter()
        .filter(|line| {
            line.starts_with('|') && !line.contains("---") && !line.contains("Capability")
        })
        .map(|line| line.split('|').map(|cell| cell.trim().to_owned()).collect())
        .collect()
}

fn feature_id(feature_cell: &str) -> String {
    feature_cell
        .split('`')
        .nth(1)
        .unwrap_or_else(|| panic!("no backticked id in feature cell: {feature_cell}"))
        .to_owned()
}

const FRONTEND_ROSTER: &[(&str, &str)] = &[
    ("grid", "Grid"),
    ("cell-editing", "CellEditing"),
    ("table-management", "TableManagement"),
    ("column-schema", "ColumnSchema"),
    ("column-editor", "ColumnEditor"),
    ("views", "Views"),
    ("table-tags", "TableTags"),
    ("csv", "Csv"),
    ("command-palette", "CommandPalette"),
    ("notes-browse", "NotesBrowse"),
    ("notes-edit", "NotesEdit"),
    ("notes-search", "NotesSearch"),
    ("clipboard", "Clipboard"),
    ("file-dialog", "FileDialog"),
    ("task-spawn", "TaskSpawn"),
    ("quit", "Quit"),
];

const BACKEND_ROSTER: &[(&str, &str)] = &[("tags", "Tags"), ("views", "Views")];

const DOCUMENTED_MARKERS: &[&str] = &["✅", "🚧", "⏳", "➖", "🌿"];

#[test]
fn contract_docs_cross_check() {
    let status = read_doc("feature_status.md");
    let contract = read_doc("frontend_backend_traits.md");
    let cross_surface = read_doc("cross_surface_notes_tables.md");

    // Frontend capability matrix: ids, in order, match the contract roster,
    // and every marker cell uses a documented marker.
    let frontend_rows = matrix_rows(&section_lines(&status, "## Frontend capability matrix"));
    let frontend_ids: Vec<String> = frontend_rows
        .iter()
        .map(|row| feature_id(&row[1]))
        .collect();
    let expected_frontend_ids: Vec<&str> = FRONTEND_ROSTER.iter().map(|(id, _)| *id).collect();
    assert_eq!(
        frontend_ids, expected_frontend_ids,
        "frontend capability ids in feature_status.md drifted from the contract roster"
    );
    for row in &frontend_rows {
        assert_eq!(row.len(), 7, "unexpected frontend matrix row: {row:?}");
        for marker in &row[2..6] {
            assert!(
                DOCUMENTED_MARKERS.contains(&marker.as_str()),
                "undocumented marker {marker:?} in frontend matrix row {row:?}"
            );
        }
    }

    // Backend capability matrix: same checks against BackendFeature.
    let backend_rows = matrix_rows(&section_lines(&status, "### Backend capability matrix"));
    let backend_ids: Vec<String> = backend_rows.iter().map(|row| feature_id(&row[1])).collect();
    let expected_backend_ids: Vec<&str> = BACKEND_ROSTER.iter().map(|(id, _)| *id).collect();
    assert_eq!(
        backend_ids, expected_backend_ids,
        "backend capability ids in feature_status.md drifted from the contract roster"
    );
    for row in &backend_rows {
        assert_eq!(row.len(), 6, "unexpected backend matrix row: {row:?}");
        for marker in &row[2..5] {
            assert!(
                DOCUMENTED_MARKERS.contains(&marker.as_str()),
                "undocumented marker {marker:?} in backend matrix row {row:?}"
            );
        }
    }

    // The trait contract names every roster variant (section 7.3 / 6.3 tables).
    for (_, variant) in FRONTEND_ROSTER.iter().chain(BACKEND_ROSTER.iter()) {
        let needle = format!("| `{variant}` |");
        assert!(
            contract.contains(&needle),
            "frontend_backend_traits.md does not list roster variant {variant}"
        );
    }

    // Cross-surface capability groups are named in the contract's extension note.
    for group in ["TableEmbed", "NoteEmbed", "NestedNavigation", "NoteColumn"] {
        assert!(
            cross_surface.contains(&format!("`{group}`")),
            "cross_surface_notes_tables.md does not define {group}"
        );
        assert!(
            contract.contains(&format!("`{group}`")),
            "frontend_backend_traits.md does not mention cross-surface group {group}"
        );
    }
}

fn github_slug(heading: &str) -> String {
    heading
        .trim_start_matches('#')
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-' || *c == '_')
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

fn heading_slugs(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter(|line| line.starts_with('#'))
        .map(github_slug)
        .collect()
}

fn extract_link_targets(line: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find("](") {
        let after = &rest[start + 2..];
        match after.find(')') {
            Some(end) => {
                targets.push(after[..end].trim().to_owned());
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    targets
}

#[test]
fn contract_doc_links_resolve() {
    let dir = docs_dir();
    for name in [
        "frontend_backend_traits.md",
        "cross_surface_notes_tables.md",
        "feature_status.md",
        "contract_plan.md",
    ] {
        let text = read_doc(name);
        let mut in_fence = false;
        for (index, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("```") {
                in_fence = !in_fence;
                continue;
            }
            if in_fence {
                continue;
            }
            for target in extract_link_targets(line) {
                if target.contains("://")
                    || target.starts_with("mailto:")
                    || target.starts_with('#')
                {
                    continue;
                }
                let (path_part, anchor) = match target.split_once('#') {
                    Some((path, anchor)) => (path, Some(anchor)),
                    None => (target.as_str(), None),
                };
                if path_part.is_empty() {
                    continue;
                }
                let resolved = dir.join(path_part);
                assert!(
                    resolved.exists(),
                    "{name}:{} links to missing {} ({} )",
                    index + 1,
                    target,
                    resolved.display()
                );
                if let (Some(anchor), true) =
                    (anchor, resolved.extension().is_some_and(|e| e == "md"))
                {
                    let target_text = fs::read_to_string(&resolved)
                        .unwrap_or_else(|error| panic!("read {}: {error}", resolved.display()));
                    assert!(
                        heading_slugs(&target_text).contains(anchor.to_lowercase().as_str()),
                        "{name}:{} anchor #{anchor} not found in {}",
                        index + 1,
                        resolved.display()
                    );
                }
            }
        }
    }
}
