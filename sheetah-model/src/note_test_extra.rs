use crate::note::{LinkKind, NoteId, parse_note};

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
