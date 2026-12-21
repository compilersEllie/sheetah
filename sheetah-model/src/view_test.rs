use crate::shape::SortOrder;
use crate::table::TableId;
use crate::view::{Predicate, ViewDefinition, ViewFilter, ViewId, ViewSpec, parse_filter_text};
use proptest::prelude::*;

#[test]
fn implicit_view_has_a_stable_default_identity() {
    let view = ViewDefinition::implicit(TableId::new(7));
    assert_eq!(view.id, ViewId::new(0));
    assert_eq!(view.table_id, TableId::new(7));
    assert_eq!(view.name, "default");
    assert_eq!(view.ordinal, 0);
    assert!(view.spec.sorts.is_empty());
    assert!(view.spec.filters.is_empty());
}

#[test]
fn view_spec_round_trips_sorts_and_filters() {
    let spec = ViewSpec {
        sorts: vec![(1, SortOrder::Ascending), (2, SortOrder::Descending)],
        filters: vec![
            ViewFilter {
                field: 1,
                predicate: Predicate::Contains("sale".to_string()),
            },
            ViewFilter {
                field: 2,
                predicate: Predicate::Equals("done".to_string()),
            },
            ViewFilter {
                field: 3,
                predicate: Predicate::NonBlank,
            },
        ],
        column_widths: vec![(1, 24), (2, 10)],
    };
    let stored = serde_json::to_string(&spec).expect("serialize view spec");
    let restored: ViewSpec = serde_json::from_str(&stored).expect("deserialize view spec");
    assert_eq!(restored, spec);
}

#[test]
fn an_empty_view_spec_stores_compactly() {
    let stored = serde_json::to_string(&ViewSpec::default()).expect("serialize empty spec");
    assert_eq!(stored, r#"{"sorts":[],"filters":[]}"#);
}

/// Definitions written before filters existed have no `filters` key; they must keep loading.
#[test]
fn a_view_spec_without_a_filters_key_still_loads() {
    let stored = r#"{"sorts":[[1,"Ascending"]]}"#;
    let spec: ViewSpec = serde_json::from_str(stored).expect("deserialize legacy view spec");
    assert_eq!(spec.sorts, vec![(1, SortOrder::Ascending)]);
    assert!(spec.filters.is_empty());
}

#[test]
fn predicates_match_displayed_values_case_and_blanks() {
    let contains = Predicate::Contains("SALE".to_string());
    assert!(contains.matches("yard sale"));
    assert!(contains.matches("Sale Price"));
    assert!(!contains.matches("sold"));
    assert!(!contains.matches(""));

    let equals = Predicate::Equals("done".to_string());
    assert!(equals.matches(" done "));
    assert!(equals.matches("DONE"));
    assert!(!equals.matches("undone"));
    assert!(!equals.matches(""));

    let non_blank = Predicate::NonBlank;
    assert!(non_blank.matches("x"));
    assert!(!non_blank.matches(" "));
    assert!(!non_blank.matches(""));
}

#[test]
fn filter_draft_text_parses_each_predicate() {
    assert_eq!(parse_filter_text(""), None);
    assert_eq!(parse_filter_text("   "), None);
    assert_eq!(
        parse_filter_text("  sale  "),
        Some(Predicate::Contains("sale".to_string()))
    );
    assert_eq!(
        parse_filter_text("=DONE"),
        Some(Predicate::Equals("DONE".to_string()))
    );
    assert_eq!(
        parse_filter_text(" = done "),
        Some(Predicate::Equals("done".to_string()))
    );
    assert_eq!(parse_filter_text("*"), Some(Predicate::NonBlank));
    // A bare `=` is a substring search for `=`, not a blank exact match.
    assert_eq!(
        parse_filter_text("="),
        Some(Predicate::Contains("=".to_string()))
    );
}

#[test]
fn predicates_render_back_to_draft_text() {
    assert_eq!(
        Predicate::Contains("sale".to_string()).to_draft_text(),
        "sale"
    );
    assert_eq!(
        Predicate::Equals("done".to_string()).to_draft_text(),
        "=done"
    );
    assert_eq!(Predicate::NonBlank.to_draft_text(), "*");
}

#[test]
fn parsed_predicates_round_trip_through_draft_text() {
    for predicate in [
        Predicate::Contains("sale".to_string()),
        Predicate::Equals("done".to_string()),
        Predicate::NonBlank,
    ] {
        assert_eq!(
            parse_filter_text(&predicate.to_draft_text()),
            Some(predicate)
        );
    }
}

proptest! {
    #[test]
    fn plain_filter_draft_text_round_trips(text in "[a-z0-9]{1,12}") {
        let predicate = parse_filter_text(&text).expect("non-blank text parses");
        prop_assert_eq!(parse_filter_text(&predicate.to_draft_text()), Some(predicate));
    }
}
