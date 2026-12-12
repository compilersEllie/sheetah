//! Tests for cross-surface table reference parsing.

use crate::reference::{TableEmbedOptions, parse_table_embed_options, parse_table_references};
use crate::shape::SortOrder;

#[test]
fn parses_wiki_table_references_and_leaves_note_links_alone() {
    let references =
        parse_table_references("See ![[table:Budget]], [[table:Plan|Q3]] and the note ![[Inbox]].");
    assert_eq!(references.len(), 2);
    assert_eq!(references[0].target, "Budget");
    assert!(references[0].embed);
    assert_eq!(references[0].label, None);
    assert_eq!(references[0].raw, "![[table:Budget]]");
    assert_eq!(references[1].target, "Plan");
    assert!(!references[1].embed);
    assert_eq!(references[1].label.as_deref(), Some("Q3"));
}

#[test]
fn parses_sheetah_scheme_links() {
    let references =
        parse_table_references("[Budget](sheetah:table/1) and [Inbox](sheetah:note/inbox)");
    assert_eq!(references.len(), 1);
    assert_eq!(references[0].target, "1");
    assert_eq!(references[0].label.as_deref(), Some("Budget"));
    assert!(!references[0].embed);
}

#[test]
fn parses_configured_table_blocks() {
    let source = "\
```sheetah-table
table: Budget
view: active
sort: Amount desc, Item
columns: Item, Amount
filter: Amount > 10
filter: Item != rent
limit: 20
formula: Total = SUM(Amount)
```
";
    let references = parse_table_references(source);
    assert_eq!(references.len(), 1);
    let reference = &references[0];
    assert_eq!(reference.error, None);
    assert_eq!(
        reference.options,
        Some(TableEmbedOptions {
            table: "Budget".to_string(),
            view: Some("active".to_string()),
            sort: vec![
                ("Amount".to_string(), SortOrder::Descending),
                ("Item".to_string(), SortOrder::Ascending)
            ],
            columns: Some(vec!["Item".to_string(), "Amount".to_string()]),
            filter: vec!["Amount > 10".to_string(), "Item != rent".to_string()],
            limit: Some(20),
            formulas: vec!["Total = SUM(Amount)".to_string()],
        })
    );
}

#[test]
fn bad_blocks_are_reported_on_the_reference() {
    let source = "\
```sheetah-table
table: Budget
bogus: 1
```
```sheetah-table
view: active
```
";
    let references = parse_table_references(source);
    assert_eq!(references.len(), 2);
    assert!(references[0].options.is_none());
    assert!(
        references[0]
            .error
            .as_deref()
            .is_some_and(|error| error.contains("unknown key"))
    );
    assert!(
        references[1]
            .error
            .as_deref()
            .is_some_and(|error| error.contains("table: is required"))
    );
}

#[test]
fn ignores_inline_code_and_other_fences() {
    let source = "\
`[[table:Inline]]`

```rust
[[table:Code]]
```
";
    assert!(parse_table_references(source).is_empty());
}

#[test]
fn sort_entries_need_a_known_order() {
    assert!(parse_table_embed_options("table: Budget\nsort: Amount sideways").is_err());
    assert!(parse_table_embed_options("table: Budget\nsort: Amount desc extra").is_err());
}

#[test]
fn notes_expose_table_references_without_fake_note_links() {
    let note = crate::note::parse_note("Guide", "![[table:Budget]]").expect("parse note");
    assert_eq!(note.table_references.len(), 1);
    assert_eq!(note.table_references[0].target, "Budget");
    assert!(
        note.links.is_empty(),
        "a table reference must not become a note link: {:?}",
        note.links
    );
}
