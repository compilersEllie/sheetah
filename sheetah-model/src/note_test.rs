use crate::error::SheetahError;
use crate::note::{LinkKind, parse_note};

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
