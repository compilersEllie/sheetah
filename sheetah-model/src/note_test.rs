use crate::error::SheetahError;
use crate::note::{LinkKind, NoteId, NoteUid, ensure_note_uid, parse_note};

#[test]
fn parses_frontmatter_and_internal_links() {
    let source = "\
---
title: Spring Trip
tags: [travel, photo]
aliases: [Trip]
---

See [[Meeting Notes|the meeting]] and [budget](Budget.md) with ![[img.png]].
";

    let note = parse_note("Spring Trip", source).expect("note should parse");

    assert_eq!(note.id.as_str(), "spring-trip");
    assert_eq!(note.frontmatter.title.as_deref(), Some("Spring Trip"));
    assert_eq!(note.frontmatter.tags, vec!["travel", "photo"]);
    assert_eq!(note.frontmatter.aliases, vec!["Trip"]);
    assert_eq!(
        note.body,
        "See [[Meeting Notes|the meeting]] and [budget](Budget.md) with ![[img.png]].\n"
    );

    assert_eq!(note.links.len(), 3);
    assert_eq!(note.links[0].kind, LinkKind::Note);
    assert_eq!(note.links[0].target, "meeting-notes");
    assert_eq!(note.links[0].label.as_deref(), Some("the meeting"));
    assert!(!note.links[0].embed);

    assert_eq!(note.links[1].kind, LinkKind::Note);
    assert_eq!(note.links[1].target, "budget");
    assert_eq!(note.links[1].label.as_deref(), Some("budget"));
    assert!(!note.links[1].embed);

    assert_eq!(note.links[2].kind, LinkKind::Media);
    assert_eq!(note.links[2].target, "img.png");
    assert!(note.links[2].embed);
}

#[test]
fn accepts_scalar_tags_and_aliases() {
    let source = "---\ntags: travel\naliases: Trip\n---\n";

    let note = parse_note("Scalar", source).expect("note should parse");

    assert_eq!(note.frontmatter.tags, vec!["travel"]);
    assert_eq!(note.frontmatter.aliases, vec!["Trip"]);
}

#[test]
fn rejects_frontmatter_that_is_not_a_mapping() {
    let source = "---\n- travel\n- photo\n---\n";

    let error = parse_note("Broken", source).expect_err("a YAML list is not frontmatter");

    assert!(matches!(error, SheetahError::InvalidNoteFrontmatter { .. }));
}

#[test]
fn rejects_malformed_frontmatter() {
    let source = "---\ntitle: [unclosed\n---\n";

    let error = parse_note("Broken", source).expect_err("malformed YAML is rejected");

    assert!(matches!(error, SheetahError::InvalidNoteFrontmatter { .. }));
}

#[test]
fn parses_persisted_uid_from_frontmatter() {
    let uid = NoteUid::parse("11111111-2222-3333-4444-555555555555").unwrap();
    let source = format!("---\nuid: {uid}\ntitle: Trip\n---\n\nBody.\n");

    let note = parse_note("Trip", &source).expect("note should parse");

    assert_eq!(note.frontmatter.uid, Some(uid));
    assert_eq!(note.id.uid, uid);
    assert_eq!(note.id.as_str(), "trip");
}

#[test]
fn missing_or_invalid_uid_parses_as_none() {
    let note = parse_note("Trip", "---\ntitle: Trip\n---\n\nBody.\n").unwrap();
    assert_eq!(note.frontmatter.uid, None);
    // The parsed id still carries a (ephemeral) uid and the cached name label.
    assert_eq!(note.id.as_str(), "trip");

    let broken = parse_note("Trip", "---\nuid: not-a-uuid\ntitle: Trip\n---\n\nBody.\n").unwrap();
    assert_eq!(broken.frontmatter.uid, None);
}

#[test]
fn ensure_note_uid_inserts_replaces_and_preserves() {
    let uid = NoteUid::parse("11111111-2222-3333-4444-555555555555").unwrap();
    let other = NoteUid::parse("99999999-8888-7777-6666-555555555555").unwrap();

    let inserted = ensure_note_uid("---\ntitle: Trip\ntags: [travel]\n---\n\nBody.\n", &uid);
    assert!(inserted.contains("title: Trip"));
    assert!(inserted.contains("tags: [travel]"));
    assert_eq!(frontmatter_uid_of(&inserted), Some(uid));
    assert!(inserted.ends_with("Body.\n"));

    let created = ensure_note_uid("Just a body.\n", &uid);
    assert_eq!(frontmatter_uid_of(&created), Some(uid));
    assert!(created.ends_with("Just a body.\n"));

    let replaced = ensure_note_uid(
        &inserted.replace(&uid.to_string(), &other.to_string()),
        &uid,
    );
    assert_eq!(frontmatter_uid_of(&replaced), Some(uid));

    // Already carrying the uid: unchanged.
    assert_eq!(ensure_note_uid(&inserted, &uid), inserted);
}

fn frontmatter_uid_of(source: &str) -> Option<NoteUid> {
    parse_note("Probe", source)
        .expect("probe note should parse")
        .frontmatter
        .uid
}

#[test]
fn note_id_identity_is_the_uid_not_the_label() {
    let uid = NoteUid::parse("11111111-2222-3333-4444-555555555555").unwrap();
    let before = NoteId::new(uid, "Trip").unwrap();
    let renamed = before.with_name("Journey").unwrap();

    assert_eq!(before, renamed);
    assert_eq!(before.uid, renamed.uid);
    assert_eq!(renamed.as_str(), "journey");

    let mut ids = std::collections::BTreeSet::new();
    ids.insert(before.clone());
    assert!(ids.contains(&renamed));

    let other = NoteId::new(NoteUid::new(), "Trip").unwrap();
    assert_ne!(before, other);
}

#[test]
fn note_uid_parse_rejects_garbage() {
    let error = NoteUid::parse("trip").expect_err("a name is not a uid");
    assert!(matches!(error, SheetahError::InvalidNoteUid(_)));
    assert_eq!(
        NoteUid::parse("11111111-2222-3333-4444-555555555555")
            .unwrap()
            .to_string(),
        "11111111-2222-3333-4444-555555555555"
    );
}
