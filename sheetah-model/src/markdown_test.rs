use crate::markdown::{
    ColumnAlignment, InlineStyle, MarkdownLine, MarkdownLineKind, TaskMarker, render_markdown,
    render_markdown_cached, toggle_task_marker,
};

#[test]
fn renders_basic_inline_markdown() {
    let doc = render_markdown("Hello **bold** and *em* and `code`");
    assert_eq!(doc.lines.len(), 1);
    let line = &doc.lines[0];
    assert_eq!(line.kind, MarkdownLineKind::Paragraph);
    assert_eq!(line.plain_text(), "Hello bold and em and code");
    assert!(
        line.spans
            .iter()
            .any(|span| span.text == "bold" && span.style.contains(InlineStyle::BOLD))
    );
    assert!(
        line.spans
            .iter()
            .any(|span| span.text == "em" && span.style.contains(InlineStyle::ITALIC))
    );
    assert!(
        line.spans
            .iter()
            .any(|span| span.text == "code" && span.style.contains(InlineStyle::CODE))
    );
}

#[test]
fn renders_headings_lists_and_quotes() {
    let doc = render_markdown("# Title\n\n- item\n\n> quote");
    assert_eq!(doc.lines[0].kind, MarkdownLineKind::Heading(1));
    assert_eq!(doc.lines[0].plain_text(), "Title");
    assert!(
        doc.lines
            .iter()
            .any(|line| line.kind == MarkdownLineKind::ListItem && line.plain_text() == "item")
    );
    assert!(
        doc.lines
            .iter()
            .any(|line| line.kind == MarkdownLineKind::BlockQuote && line.plain_text() == "quote")
    );
}

#[test]
fn renders_strikethrough() {
    let doc = render_markdown("Plan ~~cancelled~~ confirmed");
    assert_eq!(doc.plain_text(), "Plan cancelled confirmed");
    assert!(
        doc.lines[0]
            .spans
            .iter()
            .any(|span| span.text == "cancelled" && span.style.contains(InlineStyle::STRIKETHROUGH))
    );
}

#[test]
fn renders_tables_as_rows_and_dividers() {
    let source = "\
| Name | Qty |
| --- | --- |
| Tent | 2 |
| Stove | 1 |
";
    let doc = render_markdown(source);
    let rows: Vec<String> = doc
        .lines
        .iter()
        .filter(|line| line.kind == MarkdownLineKind::TableRow)
        .map(MarkdownLine::plain_text)
        .collect();
    assert_eq!(
        rows,
        vec![
            "| Name  | Qty |".to_owned(),
            "| ----- | --- |".to_owned(),
            "| Tent  | 2   |".to_owned(),
            "| Stove | 1   |".to_owned(),
        ]
    );
}

#[test]
fn renders_wikilinks_as_links() {
    let doc = render_markdown("See [[Trip|the trip]] and [[Packing]].");
    assert_eq!(doc.plain_text(), "See the trip and Packing.");
    assert!(
        doc.lines[0]
            .spans
            .iter()
            .any(|span| span.text == "the trip" && span.style.contains(InlineStyle::LINK))
    );
    assert!(
        doc.lines[0]
            .spans
            .iter()
            .any(|span| span.text == "Packing" && span.style.contains(InlineStyle::LINK))
    );
}

#[test]
fn wikilinks_stay_raw_inside_code_blocks() {
    let doc = render_markdown("```\n[[not a link]]\n```");
    let code = doc
        .lines
        .iter()
        .find(|line| line.kind == MarkdownLineKind::CodeBlock)
        .expect("code block line");
    assert_eq!(code.plain_text(), "[[not a link]]");
}

#[test]
fn aligns_table_columns_from_the_divider() {
    let source = "\
| Item | Qty |
| :-- | --: |
| Tent | 2 |
| Stove | 10 |
";
    let doc = render_markdown(source);
    let rows: Vec<String> = doc
        .lines
        .iter()
        .filter(|line| line.kind == MarkdownLineKind::TableRow)
        .map(MarkdownLine::plain_text)
        .collect();
    assert_eq!(
        rows,
        vec![
            "| Item  | Qty |".to_owned(),
            "| :---- | --: |".to_owned(),
            "| Tent  |   2 |".to_owned(),
            "| Stove |  10 |".to_owned(),
        ]
    );
}

#[test]
fn renders_images_as_marked_spans() {
    let doc = render_markdown("Packed ![a map](assets/map.png) and ![[map.png]].");
    assert_eq!(doc.plain_text(), "Packed a map and map.png.");
    assert!(
        doc.lines[0]
            .spans
            .iter()
            .any(|span| span.text == "a map" && span.style.contains(InlineStyle::IMAGE))
    );
    assert!(
        doc.lines[0]
            .spans
            .iter()
            .any(|span| span.text == "map.png" && span.style.contains(InlineStyle::IMAGE))
    );
    assert!(
        doc.lines[0]
            .spans
            .iter()
            .all(|span| !span.style.contains(InlineStyle::LINK))
    );
}

#[test]
fn cached_rendering_matches_uncached_and_returns_cloned_documents() {
    let source =
        "# Heading\n\n**bold** and `code`, [[Note|Label]]\n\n| a | b |\n| - | - |\n| 1 | 2 |";
    let uncached = render_markdown(source);
    let first = render_markdown_cached(source);
    let mut second = render_markdown_cached(source);
    assert_eq!(first, uncached);
    assert_eq!(second, uncached);
    second.lines.clear();
    assert_eq!(render_markdown_cached(source), uncached);
}

#[test]
fn image_spans_carry_their_destination() {
    let doc = render_markdown("Packed ![a map](assets/map.png) and ![[map.png]].");
    let images: Vec<_> = doc.lines[0]
        .spans
        .iter()
        .filter(|span| span.style.contains(InlineStyle::IMAGE))
        .collect();
    assert_eq!(images.len(), 2);
    assert_eq!(images[0].image.as_deref(), Some("assets/map.png"));
    assert_eq!(images[1].image.as_deref(), Some("map.png"));
    assert!(
        doc.lines[0]
            .spans
            .iter()
            .filter(|span| !span.style.contains(InlineStyle::IMAGE))
            .all(|span| span.image.is_none())
    );
}

#[test]
fn task_lines_carry_their_ordinal_and_checked_state() {
    let doc = render_markdown("- [ ] one\n- [x] two\n- plain\n");
    let tasks: Vec<_> = doc.lines.iter().filter_map(|line| line.task).collect();
    assert_eq!(
        tasks,
        vec![
            TaskMarker {
                index: 0,
                checked: false,
            },
            TaskMarker {
                index: 1,
                checked: true,
            },
        ]
    );
}

#[test]
fn toggles_the_nth_task_marker_outside_fences() {
    let source = "- [ ] one\n\n```\n- [ ] not a task\n```\n\n  * [x] two\n> 1. [ ] three\n";

    let toggled = toggle_task_marker(source, 1).expect("second task");
    assert_eq!(
        toggled,
        "- [ ] one\n\n```\n- [ ] not a task\n```\n\n  * [ ] two\n> 1. [ ] three\n"
    );

    let toggled = toggle_task_marker(&toggled, 0).expect("first task");
    assert!(toggled.starts_with("- [x] one"));

    let toggled = toggle_task_marker(&toggled, 2).expect("third task");
    assert!(toggled.contains("> 1. [x] three"));

    assert_eq!(toggle_task_marker(source, 3), None);
}

#[test]
fn renders_headings_without_source_prefixes() {
    let doc = render_markdown("# Title\n\n## Section\n");
    let headings: Vec<_> = doc
        .lines
        .iter()
        .filter(|line| matches!(line.kind, MarkdownLineKind::Heading(_)))
        .collect();
    assert_eq!(headings.len(), 2);
    assert_eq!(headings[0].prefix, "");
    assert_eq!(headings[0].plain_text(), "Title");
    assert_eq!(headings[1].prefix, "");
}

#[test]
fn renders_unordered_lists_with_bullets() {
    let doc = render_markdown("- item\n  - nested\n\n1. first\n");
    let prefixes: Vec<String> = doc
        .lines
        .iter()
        .filter(|line| line.kind == MarkdownLineKind::ListItem)
        .map(|line| line.prefix.clone())
        .collect();
    assert_eq!(
        prefixes,
        vec!["• ".to_owned(), "  • ".to_owned(), "1. ".to_owned()]
    );
}

#[test]
fn exposes_structured_table_rows_for_frontends() {
    let doc = render_markdown("| Item | Qty |\n| :-- | --: |\n| Tent | 2 |\n");
    let tables: Vec<_> = doc
        .lines
        .iter()
        .filter_map(|line| line.table.clone())
        .collect();
    assert_eq!(tables.len(), 3);

    let header = &tables[0];
    assert!(header.header);
    assert!(!header.divider);
    assert_eq!(header.widths, vec![4, 3]);
    assert_eq!(
        header.alignment,
        vec![ColumnAlignment::Left, ColumnAlignment::Right]
    );
    let cells: Vec<String> = header
        .cells
        .iter()
        .map(|cell| cell.iter().map(|span| span.text.as_str()).collect())
        .collect();
    assert_eq!(cells, vec!["Item".to_owned(), "Qty".to_owned()]);

    assert!(tables[1].divider);
    assert_eq!(tables[1].plain_text(), "| :--- | --: |");

    assert!(!tables[2].header);
    assert_eq!(tables[2].plain_text(), "| Tent |   2 |");
}
