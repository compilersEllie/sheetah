use crate::note::{LinkKind, NoteId, parse_note, retitle_source, rewrite_note_links};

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
fn note_ids_are_normalized_and_reject_paths() {
    assert_eq!(
        NoteId::new("  Spring Trip.MD  ").unwrap().as_str(),
        "spring-trip"
    );
    assert!(NoteId::new("../escape").is_err());
    assert!(NoteId::new("nested/note").is_err());
    assert!(NoteId::new("").is_err());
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
