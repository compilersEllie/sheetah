use crate::error::SheetahError;
use crate::note::{
    FrontmatterKey, LinkKind, NoteId, NoteUid, ensure_note_uid, extract_headings,
    normalize_note_id, parse_note, retitle_source, rewrite_note_links, set_frontmatter_property,
};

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

/// Deterministic identity for fixtures: the same name always yields the same uid.
fn note_id(name: &str) -> NoteId {
    let mut hash: u128 = 0xcbf2_9ce4_8422_2325;
    let slug = name.trim().to_lowercase();

    let slug = slug.strip_suffix(".md").unwrap_or(&slug).replace(' ', "-");

    for byte in slug.bytes() {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    NoteId::new(NoteUid::from_u128(hash | 1), name).expect("test note name should be valid")
}

#[test]
fn ignores_external_links_and_code_examples() {
    let source = "\
[site](https://example.com)
`[[inline-code]]`
```text
[[fenced-code]]
```
See [[Trip]].
";

    let note = parse_note("Links", source).expect("note should parse");

    assert_eq!(note.links.len(), 1);
    assert_eq!(note.links[0].kind, LinkKind::Note);
    assert_eq!(note.links[0].target, "trip");
}

#[test]
fn parses_standard_images_and_wiki_embeds() {
    let source = "![map](assets/map.png)\n![[Trip]]\n![[diagram.svg]]";
    let note = parse_note("Assets", source).expect("note should parse");

    assert_eq!(note.links.len(), 3);
    assert_eq!(note.links[0].kind, LinkKind::Media);
    assert_eq!(note.links[0].target, "assets/map.png");
    assert!(note.links[0].embed);

    assert_eq!(note.links[1].kind, LinkKind::Note);
    assert_eq!(note.links[1].target, "trip");
    assert!(note.links[1].embed);

    assert_eq!(note.links[2].kind, LinkKind::Media);
    assert_eq!(note.links[2].target, "diagram.svg");
}

#[test]
fn rewrites_frontmatter_properties_and_keeps_unrelated_keys() {
    let source = "---\ntitle: Trip\nstatus: draft\ntags: [travel, photo]\n---\n\nBody.\n";

    let updated = set_frontmatter_property(
        &note_id("Trip"),
        source,
        FrontmatterKey::Title,
        "Spring Trip",
    )
    .expect("title should update");
    assert!(updated.contains("status: draft"));
    assert!(updated.ends_with("Body.\n"));
    let note = parse_note("Trip", &updated).expect("note should parse");
    assert_eq!(note.frontmatter.title.as_deref(), Some("Spring Trip"));
    assert_eq!(note.frontmatter.tags, vec!["travel", "photo"]);

    let updated = set_frontmatter_property(
        &note_id("Trip"),
        &updated,
        FrontmatterKey::Tags,
        "travel, hiking",
    )
    .expect("tags should update");
    let note = parse_note("Trip", &updated).expect("note should parse");
    assert_eq!(note.frontmatter.tags, vec!["travel", "hiking"]);

    let cleared = set_frontmatter_property(&note_id("Trip"), &updated, FrontmatterKey::Title, "  ")
        .expect("blank title should clear");
    assert_eq!(
        parse_note("Trip", &cleared)
            .expect("note should parse")
            .frontmatter
            .title,
        None
    );
}

#[test]
fn adds_frontmatter_to_a_note_without_one() {
    let updated = set_frontmatter_property(
        &note_id("Trip"),
        "# Body\n",
        FrontmatterKey::Aliases,
        "Trip, Getaway",
    )
    .expect("aliases should insert");

    let note = parse_note("Trip", &updated).expect("note should parse");
    assert_eq!(note.frontmatter.aliases, vec!["Trip", "Getaway"]);
    assert_eq!(note.body, "# Body\n");
}

#[test]
fn note_ids_are_normalized_and_reject_paths() {
    assert_eq!(note_id("  Spring Trip.MD  ").as_str(), "spring-trip");
    assert_eq!(normalize_note_id("../escape"), None);
    assert_eq!(normalize_note_id("nested/note"), None);
    assert_eq!(normalize_note_id(""), None);
    assert!(NoteId::new(NoteUid::new(), "../escape").is_err());
}

#[test]
fn rewrite_note_links_updates_every_link_form() {
    let source = "See [[Trip]], [[trip.md]], [[Trip|the trip]], ![[Trip]] and [budget](Trip.md).\n";
    let rewritten = rewrite_note_links(source, "trip", "Journey");
    assert_eq!(
        rewritten,
        "See [[Journey]], [[Journey.md]], [[Journey|the trip]], ![[Journey]] and [budget](Journey.md).\n"
    );
}

#[test]
fn rewrite_note_links_leaves_other_targets_and_code_fences_alone() {
    let source = "\
[[Trip Report]] is a different note.
`[[Trip]]` stays inline.
```text
[[Trip]]
```
";
    let rewritten = rewrite_note_links(source, "trip", "Journey");
    assert_eq!(
        rewritten,
        "\
[[Trip Report]] is a different note.
`[[Journey]]` stays inline.
```text
[[Trip]]
```
"
    );
}

#[test]
fn retitle_source_updates_the_frontmatter_title() {
    assert_eq!(
        retitle_source(
            "---\ntitle: Trip\ntags: [travel]\n---\n\nBody.\n",
            "Journey"
        ),
        "---\ntitle: Journey\ntags: [travel]\n---\n\nBody.\n"
    );
    assert_eq!(
        retitle_source("---\ntags: [travel]\n---\n\nBody.\n", "Journey"),
        "---\ntitle: Journey\ntags: [travel]\n---\n\nBody.\n"
    );
    assert_eq!(
        retitle_source("Just a body.\n", "Journey"),
        "---\ntitle: Journey\n---\n\nJust a body.\n"
    );
}

#[test]
fn extract_headings_returns_source_line_numbers() {
    let source = "---\ntitle: Demo\n---\n\n# Top\n\nText\n\n## Sub section\n";
    let headings = extract_headings(source);
    assert_eq!(headings.len(), 2);
    assert_eq!(headings[0].level, 1);
    assert_eq!(headings[0].text, "Top");
    assert_eq!(headings[0].line, 4);
    assert_eq!(headings[1].level, 2);
    assert_eq!(headings[1].text, "Sub section");
    assert_eq!(headings[1].line, 8);
}

#[test]
fn parse_note_includes_headings() {
    let note = parse_note("demo", "# One\n\n## Two\n").expect("parse");
    assert_eq!(note.headings.len(), 2);
    assert_eq!(note.headings[0].text, "One");
    assert_eq!(note.headings[1].text, "Two");
}
