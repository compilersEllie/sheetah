use crate::backend::TableSummary;
use crate::command::{Command, CommandContext, PaletteEntry};
use crate::presentation::{
    close_tab, filtered_options, note_counts, open_or_activate_tab, ordered_entry_indexes,
    record_recent, table_title, toggle_pin,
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
