use crate::backend::TableSummary;
use crate::command::{Command, CommandContext, PaletteEntry};
use crate::note::{NoteId, NoteSummary};
use crate::presentation::{
    close_tab, column_editor_heading, column_type_dropdown_label, command_step_signature,
    csv_file_name_for_table, filter_draft_line, filtered_options, frontmatter_panel_value,
    next_note_name, note_counts, note_link_label, note_title, notes_status_line,
    open_or_activate_tab, ordered_entry_indexes, record_recent, resolve_table_id,
    search_empty_message, search_hit_detail, search_placeholder, selected_cell_address,
    spreadsheet_status_line, table_title, toggle_pin,
};
use crate::table::TableId;

#[test]
fn opening_a_tab_twice_activates_its_existing_tab() {
    let mut tabs = vec!["inbox"];
    let mut active = 0;
    assert_eq!(open_or_activate_tab(&mut tabs, &mut active, "settings"), 1);
    assert_eq!(open_or_activate_tab(&mut tabs, &mut active, "inbox"), 0);
    assert_eq!(tabs.len(), 2, "no duplicate tab for an open document");
    assert_eq!(active, 0);
}

#[test]
fn closing_a_tab_keeps_active_pointing_at_a_sensible_tab() {
    let mut tabs = vec!["inbox", "settings", "ideas"];
    let mut active = 2;
    // Closing a tab before the active one shifts the active index left.
    close_tab(&mut tabs, &mut active, 0);
    assert_eq!(active, 1);
    assert_eq!(tabs[active], "ideas");
    // Closing the active tab clamps to the tab that takes its place.
    close_tab(&mut tabs, &mut active, 1);
    assert_eq!(active, 0);
    assert_eq!(tabs[active], "settings");
    // Closing out of range is a no-op; closing the last tab empties the list.
    close_tab(&mut tabs, &mut active, 9);
    assert_eq!(tabs.len(), 1);
    close_tab(&mut tabs, &mut active, 0);
    assert!(tabs.is_empty());
    assert_eq!(active, 0);
}

#[test]
fn note_counts_counts_chars_and_lines() {
    // "héllo\nworld" is 12 bytes but 11 chars, on 2 lines.
    assert_eq!(note_counts("héllo\nworld"), (11, 2));
    assert_eq!(note_counts(""), (0, 0));
}

#[test]
fn table_title_names_the_table_with_a_generic_fallback() {
    let tables = vec![TableSummary {
        id: TableId::new(1),
        name: "Sheet1".to_string(),
    }];
    assert_eq!(table_title(&tables, TableId::new(1)), "Sheet1");
    assert_eq!(table_title(&tables, TableId::new(9)), "Sheet");
    assert_eq!(table_title(&[], TableId::new(1)), "Sheet");
}

fn entry(id: &'static str, label: &'static str, command: Command) -> PaletteEntry {
    PaletteEntry {
        id,
        label,
        command,
        context: CommandContext::Always,
    }
}

#[test]
fn palette_ordering_puts_pinned_then_recent_first() {
    let entries = vec![
        entry("table.new", "New table", Command::CreateTable),
        entry("row.add", "Add row", Command::AddRow),
        entry("table.save", "Save", Command::Save),
        entry("table.rename", "Rename table", Command::BeginRename),
    ];
    let ordered = ordered_entry_indexes(&entries, &["table.save"], &["row.add", "table.new"]);
    assert_eq!(
        ordered,
        [2, 1, 0, 3],
        "pinned, then recent MRU, then the rest"
    );
    // Unknown ids are ignored and every entry still appears exactly once.
    let ordered = ordered_entry_indexes(&entries, &["nope"], &["table.save", "nope"]);
    assert_eq!(ordered, [2, 0, 1, 3]);
}

#[test]
fn recent_commands_are_lru_capped_and_pinning_toggles() {
    let mut recent: Vec<&'static str> = Vec::new();
    for id in ["a", "b", "c", "d", "e", "f"] {
        record_recent(&mut recent, id);
    }
    assert_eq!(
        recent,
        ["f", "e", "d", "c", "b"],
        "oldest evicted at the cap"
    );
    record_recent(&mut recent, "c");
    assert_eq!(recent.first(), Some(&"c"), "reused command moves to front");

    let mut pinned: Vec<&'static str> = Vec::new();
    toggle_pin(&mut pinned, "row.add");
    toggle_pin(&mut pinned, "table.new");
    assert_eq!(pinned, ["row.add", "table.new"]);
    toggle_pin(&mut pinned, "row.add");
    assert_eq!(pinned, ["table.new"], "toggling a pinned command unpins it");
}

#[test]
fn filtered_options_matches_label_or_value_case_insensitively() {
    #[derive(Clone)]
    struct Opt {
        label: String,
        value: String,
    }
    let options = [
        Opt {
            label: "notes/sub".to_string(),
            value: "notes/sub".to_string(),
        },
        Opt {
            label: "archive".to_string(),
            value: "archive".to_string(),
        },
        Opt {
            label: "Folder".to_string(),
            value: "settings/dark".to_string(),
        },
    ];
    fn label_of(option: &Opt) -> &str {
        option.label.as_str()
    }
    fn value_of(option: &Opt) -> &str {
        option.value.as_str()
    }
    let labels = label_of;
    let values = value_of;
    assert_eq!(filtered_options(&options, "SUB", labels, values).len(), 1);
    assert_eq!(filtered_options(&options, "", labels, values).len(), 3);
    assert_eq!(
        filtered_options(&options, " dark ", labels, values).len(),
        1
    );
    assert!(filtered_options(&options, "zzz", labels, values).is_empty());
}

#[test]
fn status_lines_join_table_status_tag_and_notice() {
    use crate::session::{PathPrompt, SpreadsheetState};

    let mut state = SpreadsheetState {
        tables: vec![TableSummary {
            id: TableId::new(1),
            name: "Sheet1".to_string(),
        }],
        table_id: Some(TableId::new(1)),
        column_names: vec!["Amount".to_string(), "Note".to_string()],
        status: "ready".to_string(),
        ..SpreadsheetState::default()
    };
    assert_eq!(spreadsheet_status_line(&state, None), "Sheet1 — ready");
    assert_eq!(
        spreadsheet_status_line(&state, Some("Imported leads.csv")),
        "Sheet1 — ready — Imported leads.csv"
    );
    state.tag_filter = Some("work".to_string());
    assert_eq!(
        spreadsheet_status_line(&state, None),
        "Sheet1 — ready — #work"
    );

    // Pending-delete names and the path-prompt label are state methods.
    assert_eq!(state.pending_delete_name(), None);
    state.pending_delete = Some(TableId::new(1));
    assert_eq!(state.pending_delete_name().as_deref(), Some("Sheet1"));
    state.pending_delete = Some(TableId::new(999));
    assert_eq!(state.pending_delete_name().as_deref(), Some("this table"));

    state.column_field_ids = vec![2, 3];
    assert_eq!(state.pending_column_delete_name(), None);
    state.pending_column_delete = Some(2);
    assert_eq!(
        state.pending_column_delete_name().as_deref(),
        Some("Amount")
    );
    state.pending_column_delete = Some(99);
    assert_eq!(
        state.pending_column_delete_name().as_deref(),
        Some("this column")
    );

    assert_eq!(state.path_prompt_label(), None);
    state.path_prompt = Some(PathPrompt::ImportCsv);
    state.path_draft = "leads.csv".to_string();
    assert_eq!(
        state.path_prompt_label().as_deref(),
        Some("Import CSV from: leads.csv")
    );
    state.path_prompt = Some(PathPrompt::ExportCsv);
    assert_eq!(
        state.path_prompt_label().as_deref(),
        Some("Export CSV to: leads.csv")
    );
}

#[test]
fn notes_status_line_counts_and_marks_dirty_and_tag() {
    use crate::notes_session::NotesState;

    let mut state = NotesState {
        source: "---\ntitle: Trip\n---\n\nBody.\n".to_string(),
        ..NotesState::default()
    };
    assert_eq!(notes_status_line(&state), "27 chars · 5 lines");
    state.editing = true;
    state.draft = "changed".to_string();
    assert_eq!(notes_status_line(&state), "7 chars · 1 lines · edited");
    state.tag_filter = Some("travel".to_string());
    assert_eq!(
        notes_status_line(&state),
        "7 chars · 1 lines · edited · #travel"
    );
}

#[test]
fn shell_chrome_strings_are_shared() {
    use crate::command::CommandStep;
    use crate::note::{Frontmatter, FrontmatterKey, NoteLink, NoteUid};
    use crate::notes_session::NotesState;
    use crate::session::{ColumnEditor, SpreadsheetState};

    // Command-step signature + column editor wording.
    let mut state = SpreadsheetState {
        column_names: vec!["Amount".to_string(), "Note".to_string()],
        ..SpreadsheetState::default()
    };
    assert_eq!(command_step_signature(&state), None);
    state.command_step = Some(CommandStep {
        flow_id: "table.export",
        title: "Export",
        prompt: "Path".to_string(),
        draft: String::new(),
        answers: vec!["Sheet1".to_string()],
        options: Vec::new(),
        selected: 0,
        free_text: true,
        allow_blank: false,
    });
    assert_eq!(
        command_step_signature(&state),
        Some(("table.export".to_string(), 1, "Path".to_string()))
    );
    let editor = ColumnEditor {
        column: 1,
        name: "Note".to_string(),
        kind_index: 0,
    };
    assert_eq!(column_editor_heading(&state, &editor), "Edit column Note");
    assert!(column_type_dropdown_label(&editor, false).ends_with("▾"));
    assert!(column_type_dropdown_label(&editor, true).ends_with("▴"));

    // Selected-cell address + CSV file name + filter draft line.
    let fresh = SpreadsheetState::default();
    assert_eq!(selected_cell_address(&fresh), "A1");
    assert_eq!(csv_file_name_for_table("a/b"), "a-b.csv");
    assert_eq!(csv_file_name_for_table("Sheet1"), "Sheet1.csv");
    assert_eq!(filter_draft_line(&state), None);
    state.filter_draft = Some(crate::session::ColumnFilterDraft {
        column: 1,
        text: "ell".to_string(),
    });
    assert_eq!(
        filter_draft_line(&state).as_deref(),
        Some("Filter Note — ell (Enter apply, Esc cancel, empty clears)")
    );

    // Note titles, link labels, frontmatter panel values, next-note naming.
    let trip_id = NoteId::new(NoteUid::from_u128(1), "Trip").expect("valid note id");
    let notes = vec![NoteSummary {
        id: trip_id.clone(),
        title: "Trip".to_string(),
        tags: Vec::new(),
        aliases: Vec::new(),
    }];
    assert_eq!(note_title(&notes, &trip_id), "Trip");
    let missing = NoteId::new(NoteUid::from_u128(9), "Missing").expect("valid note id");
    assert_eq!(note_title(&notes, &missing), "missing");
    assert_eq!(next_note_name(&[]), "Note");
    let taken = vec![NoteSummary {
        id: NoteId::new(NoteUid::from_u128(3), "Note").expect("valid note id"),
        title: "Note".to_string(),
        tags: Vec::new(),
        aliases: Vec::new(),
    }];
    assert_eq!(next_note_name(&taken), "Note 2");
    let taken2 = vec![
        taken[0].clone(),
        NoteSummary {
            id: NoteId::new(NoteUid::from_u128(4), "Note 2").expect("valid note id"),
            title: "Note 2".to_string(),
            tags: Vec::new(),
            aliases: Vec::new(),
        },
    ];
    assert_eq!(next_note_name(&taken2), "Note 3");

    let link = NoteLink {
        kind: crate::note::LinkKind::Note,
        target: "trip".to_string(),
        label: Some("the trip".to_string()),
        embed: false,
        raw: "[[Trip|the trip]]".to_string(),
    };
    assert_eq!(link.display_text(), "the trip");
    assert_eq!(note_link_label(&link), "the trip");
    let embed = NoteLink {
        embed: true,
        ..link.clone()
    };
    assert_eq!(note_link_label(&embed), "! the trip");

    let frontmatter = Frontmatter::default();
    assert_eq!(
        frontmatter_panel_value(FrontmatterKey::Title, &frontmatter),
        "empty"
    );
    let frontmatter = Frontmatter {
        title: Some("Trip".to_string()),
        ..Frontmatter::default()
    };
    assert_eq!(
        frontmatter_panel_value(FrontmatterKey::Title, &frontmatter),
        "Trip"
    );

    // Search placeholder/detail/empty-message vocabulary.
    let mut notes_state = NotesState::default();
    assert_eq!(search_placeholder(&notes_state), "");
    assert_eq!(search_empty_message(&notes_state), "Type to filter notes");
    notes_state.search_mode = Some(crate::notes_session::NotesSearchMode::QuickSwitch);
    assert_eq!(search_placeholder(&notes_state), "Quick switch to a note…");
    notes_state.search_mode = Some(crate::notes_session::NotesSearchMode::FullText);
    assert_eq!(search_placeholder(&notes_state), "Search note bodies…");
    assert_eq!(
        search_empty_message(&notes_state),
        "Type to search note bodies"
    );
    notes_state.search_query = "tent".to_string();
    assert_eq!(search_empty_message(&notes_state), "No matches");
    let hit = crate::note_search::SearchHit {
        id: trip_id,
        title: "Trip".to_string(),
        detail: "the tent is packed".to_string(),
        line: 7,
    };
    assert_eq!(search_hit_detail(&hit), "L7 · the tent is packed");
    let hit0 = crate::note_search::SearchHit {
        line: 0,
        ..hit.clone()
    };
    assert_eq!(search_hit_detail(&hit0), "the tent is packed");
}

#[test]
fn resolve_table_id_prefers_numeric_id_then_name() {
    let tables = vec![
        TableSummary {
            id: TableId::new(1),
            name: "Sheet1".to_string(),
        },
        TableSummary {
            id: TableId::new(2),
            name: "Budget".to_string(),
        },
    ];
    assert_eq!(resolve_table_id(&tables, "1"), Some(TableId::new(1)));
    assert_eq!(resolve_table_id(&tables, "Budget"), Some(TableId::new(2)));
    assert_eq!(resolve_table_id(&tables, "9"), None);
    assert_eq!(resolve_table_id(&tables, "nope"), None);
}

#[test]
fn task_line_transforms_preserve_indent_and_strip_markers() {
    use crate::markdown::{
        MarkdownLine, MarkdownLineKind, MarkdownSpan, strip_task_marker, task_indent,
    };

    assert_eq!(task_indent("  "), "  ");
    assert_eq!(task_indent("- [ ] "), "");
    for (raw, expected) in [
        ("[ ] Tent", "Tent"),
        ("[x] Camera", "Camera"),
        ("[X] Camera", "Camera"),
        ("[ ]", ""),
        ("plain", "plain"),
    ] {
        let mut line = MarkdownLine {
            kind: MarkdownLineKind::Paragraph,
            prefix: String::new(),
            spans: vec![MarkdownSpan::plain(raw)],
            task: None,
            table: None,
        };
        strip_task_marker(&mut line);
        assert_eq!(line.spans[0].text, expected, "raw: {raw}");
    }
    // No spans: no panic.
    let mut empty = MarkdownLine::default();
    strip_task_marker(&mut empty);
}
