use crate::shape::SortOrder;
use crate::table::TableId;
use crate::view::{ViewDefinition, ViewId, ViewSpec};

#[test]
fn implicit_view_has_a_stable_default_identity() {
    let view = ViewDefinition::implicit(TableId::new(7));
    assert_eq!(view.id, ViewId::new(0));
    assert_eq!(view.table_id, TableId::new(7));
    assert_eq!(view.name, "default");
    assert_eq!(view.ordinal, 0);
    assert!(view.spec.sorts.is_empty());
}

#[test]
fn view_spec_round_trips_through_the_storage_format() {
    let spec = ViewSpec {
        sorts: vec![(1, SortOrder::Ascending), (2, SortOrder::Descending)],
    };
    let stored = serde_json::to_string(&spec).expect("serialize view spec");
    let restored: ViewSpec = serde_json::from_str(&stored).expect("deserialize view spec");
    assert_eq!(restored, spec);
}

#[test]
fn an_empty_view_spec_stores_compactly() {
    let stored = serde_json::to_string(&ViewSpec::default()).expect("serialize empty spec");
    assert_eq!(stored, r#"{"sorts":[]}"#);
}
