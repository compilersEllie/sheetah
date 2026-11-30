use crate::table::TableId;
use crate::tags::{TaggedItem, normalize_tag, parse_tag_query};

#[test]
fn normalize_tag_accepts_hash_and_case_variants() {
    assert_eq!(normalize_tag("#Sales"), Some("sales".to_string()));
    assert_eq!(normalize_tag("  FINANCE "), Some("finance".to_string()));
    assert_eq!(normalize_tag("#Q3-review"), Some("q3-review".to_string()));
    assert_eq!(normalize_tag("#area/sub"), Some("area/sub".to_string()));
    assert_eq!(normalize_tag("#scope:core"), Some("scope:core".to_string()));
}

#[test]
fn normalize_tag_rejects_empty_and_unsupported_tags() {
    assert_eq!(normalize_tag(""), None);
    assert_eq!(normalize_tag("#"), None);
    assert_eq!(normalize_tag("#bad tag"), None);
    assert_eq!(normalize_tag("#bad\ttag"), None);
}

#[test]
fn parse_tag_query_requires_a_hash_prefix() {
    assert_eq!(parse_tag_query("#sales"), Some("sales".to_string()));
    assert_eq!(parse_tag_query("  #Finance  "), Some("finance".to_string()));
    assert_eq!(parse_tag_query("sales"), None);
    assert_eq!(parse_tag_query("#"), None);
    assert_eq!(parse_tag_query("tag:sales"), None);
}

#[test]
fn tagged_table_has_a_stable_owner_key() {
    let item = TaggedItem::Table(TableId::new(42));
    assert_eq!(item.owner_kind(), "table");
    assert_eq!(
        item.owner_id(),
        "0000000000000000000000000000002a".to_string()
    );
}
