use crate::note::{
    FrontmatterKey, LinkKind, NoteId, NoteUid, normalize_note_id, parse_note, retitle_source,
    rewrite_note_links, set_frontmatter_property,
};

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
