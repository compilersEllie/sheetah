use crate::markdown::{
    ColumnAlignment, InlineStyle, MarkdownDocument, MarkdownLine, MarkdownLineKind, NoteHeading,
    TaskMarker, extract_headings, looks_like_markdown, render_markdown, render_markdown_cached,
    rendered_source_lines, toggle_task_marker,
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
    assert!(doc.lines[0]
        .spans
        .iter()
        .any(|span| span.text == "cancelled" && span.style.contains(InlineStyle::STRIKETHROUGH)));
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
fn cached_rendering_matches_uncached_and_returns_shared_documents() {
    let source =
        "# Heading\n\n**bold** and `code`, [[Note|Label]]\n\n| a | b |\n| - | - |\n| 1 | 2 |";
    let uncached = render_markdown(source);
    let first = render_markdown_cached(source);
    let mut second = render_markdown_cached(source);
    assert_eq!(*first, uncached);
    assert_eq!(*second, uncached);
    // Mutating one caller's handle (copy-on-write) leaves the cache intact.
    std::sync::Arc::make_mut(&mut second).lines.clear();
    assert_eq!(*render_markdown_cached(source), uncached);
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

#[test]
fn plain_documents_keep_each_source_line() {
    let empty = MarkdownDocument::plain("");
    assert_eq!(empty.lines.len(), 1);
    assert_eq!(empty.lines[0].kind, MarkdownLineKind::Paragraph);

    let doc = MarkdownDocument::plain("first\nsecond");
    assert_eq!(
        doc.lines
            .iter()
            .map(MarkdownLine::plain_text)
            .collect::<Vec<_>>(),
        vec!["first", "second"]
    );
    assert!(
        doc.lines
            .iter()
            .all(|line| line.kind == MarkdownLineKind::Paragraph)
    );
}

#[test]
fn detects_markdown_only_when_markers_appear() {
    assert!(!looks_like_markdown(""));
    assert!(!looks_like_markdown("   "));
    assert!(!looks_like_markdown("plain words"));
    for source in [
        "# heading",
        "## heading",
        "- item",
        "* item",
        "> quote",
        "```code```",
        "`code`",
        "**bold**",
        "__bold__",
        "*em*",
        "_em_",
        "[link](target)",
    ] {
        assert!(looks_like_markdown(source), "{source}");
    }
}

#[test]
fn renders_every_heading_level() {
    let doc = render_markdown("### three\n\n#### four\n\n##### five\n\n###### six");
    let levels: Vec<_> = doc
        .lines
        .iter()
        .filter_map(|line| match line.kind {
            MarkdownLineKind::Heading(level) => Some(level),
            _ => None,
        })
        .collect();
    assert_eq!(levels, vec![3, 4, 5, 6]);
}

#[test]
fn centered_and_right_aligned_table_columns_pad_correctly() {
    let doc = render_markdown("| head | wide |\n| :---: | --: |\n| x | y |");
    let rows: Vec<String> = doc
        .lines
        .iter()
        .filter(|line| line.kind == MarkdownLineKind::TableRow)
        .map(MarkdownLine::plain_text)
        .collect();
    assert_eq!(
        rows,
        vec![
            "| head | wide |".to_owned(),
            "| :--: | ---: |".to_owned(),
            "|  x   |    y |".to_owned(),
        ]
    );
}

#[test]
fn renders_horizontal_rules_as_divider_lines() {
    let doc = render_markdown("before\n\n---\n\nafter");
    assert!(doc.lines.iter().any(|line| line.plain_text() == "---"));
    assert!(doc.lines.iter().any(|line| line.plain_text() == "after"));
}

#[test]
fn keeps_soft_and_hard_breaks_as_line_splits() {
    let doc = render_markdown("first\nsecond  \nthird");
    assert_eq!(
        doc.lines
            .iter()
            .map(MarkdownLine::plain_text)
            .collect::<Vec<_>>(),
        vec!["first", "second", "third"]
    );
}

#[test]
fn renders_inline_code_inside_table_cells() {
    let doc = render_markdown("| a `code` | b |\n| --- | --- |\n| c | d |");
    let spans: Vec<_> = doc
        .lines
        .iter()
        .filter_map(|line| line.table.as_ref())
        .flat_map(|table| table.cells.iter().flatten())
        .collect();
    assert!(
        spans
            .iter()
            .any(|span| span.text == "code" && span.style.contains(InlineStyle::CODE))
    );
}

#[test]
fn empty_source_renders_one_default_line() {
    let doc = render_markdown("");
    assert_eq!(doc.lines.len(), 1);
    assert_eq!(doc.lines[0].kind, MarkdownLineKind::Paragraph);
    assert!(doc.lines[0].plain_text().is_empty());
}

#[test]
fn malformed_wikilinks_keep_their_source_text() {
    assert_eq!(
        render_markdown("open [[unclosed").plain_text(),
        "open [[unclosed"
    );
    assert_eq!(render_markdown("see [[]]").plain_text(), "see [[]]");
}

#[test]
fn toggling_ignores_lines_that_are_not_checkboxes() {
    assert_eq!(toggle_task_marker("1[x] no delimiter", 0), None);
    assert_eq!(toggle_task_marker("- x no bracket", 0), None);
    assert_eq!(toggle_task_marker("- [?] unknown state", 0), None);
    assert_eq!(toggle_task_marker("- [x no close", 0), None);
}

#[test]
fn cached_rendering_evicts_oldest_entries_when_full() {
    for index in 0..=256 {
        let _ = render_markdown_cached(&format!("cache entry {index}"));
    }
    let doc = render_markdown_cached("# after clear");
    assert_eq!(doc.lines[0].kind, MarkdownLineKind::Heading(1));
    // The oldest entries were evicted (not the whole cache): re-rendering
    // entry 256 is still correct, and entry 0 was recomputed identically.
    assert_eq!(
        render_markdown_cached("cache entry 256").lines,
        render_markdown("cache entry 256").lines
    );
    assert_eq!(
        render_markdown_cached("cache entry 0").lines,
        render_markdown("cache entry 0").lines
    );
}

#[test]
fn unhandled_events_and_leading_code_blocks_are_tolerated() {
    let html = render_markdown("<div>block</div>\n\ninline <b>bold</b>\n");
    assert!(html.plain_text().contains("bold"));

    let code = render_markdown("```\nlet x = 1;\n```");
    assert!(
        code.lines
            .iter()
            .any(|line| line.kind == MarkdownLineKind::CodeBlock
                && line.plain_text() == "let x = 1;")
    );
}

#[test]
fn wrapped_quote_lines_keep_the_prefix() {
    let doc = render_markdown("> first\n> second");
    let quoted: Vec<_> = doc
        .lines
        .iter()
        .filter(|line| line.kind == MarkdownLineKind::BlockQuote)
        .collect();
    assert_eq!(quoted.len(), 2);
    assert!(quoted.iter().all(|line| !line.prefix.is_empty()));
}

#[test]
fn table_references_render_as_labelled_table_spans() {
    let doc = render_markdown("![[table:Budget]] and [[table:Plan|Q3]]");
    let spans: Vec<_> = doc.lines.iter().flat_map(|line| &line.spans).collect();
    assert!(
        spans
            .iter()
            .any(|span| span.style.contains(InlineStyle::TABLE_REF) && span.text.contains("Budget")),
        "{spans:?}"
    );
    assert!(
        spans.iter().any(|span| span.text.contains("Q3")),
        "{spans:?}"
    );
    assert!(
        !doc.lines
            .iter()
            .any(|line| line.plain_text().contains("table:")),
        "the raw table: target must not leak: {:?}",
        doc.lines
    );
}

#[test]
fn sheetah_table_links_are_styled_as_table_references() {
    let doc = render_markdown("[Budget](sheetah:table/1)");
    let span = &doc.lines[0].spans[0];
    assert_eq!(span.text, "Budget");
    assert!(span.style.contains(InlineStyle::TABLE_REF));
}

#[test]
fn sheetah_table_fences_render_a_compact_summary() {
    let doc = render_markdown(
        "```sheetah-table\ntable: Budget\nview: active\nsort: Amount desc\nlimit: 5\n```",
    );
    let line = doc
        .lines
        .iter()
        .find(|line| line.kind == MarkdownLineKind::TableEmbed)
        .expect("table embed line");
    let text = line.plain_text();
    assert!(text.contains("Budget"), "{text}");
    assert!(text.contains("view active"), "{text}");
    assert!(text.contains("sort Amount desc"), "{text}");
    assert!(text.contains("limit 5"), "{text}");
    assert!(
        line.spans
            .iter()
            .any(|span| span.style.contains(InlineStyle::TABLE_REF))
    );
}

#[test]
fn link_spans_carry_their_destination() {
    let doc = render_markdown("See [the trip](<Trip Plan>) and [[Budget]] now.");
    let links: Vec<(&str, Option<&str>)> = doc
        .lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .filter(|span| span.style.contains(InlineStyle::LINK))
        .map(|span| (span.text.as_str(), span.link.as_deref()))
        .collect();
    assert_eq!(
        links,
        [("the trip", Some("Trip Plan")), ("Budget", Some("Budget")),]
    );

    let doc = render_markdown("[Budget](sheetah:table/1)");
    assert_eq!(
        doc.lines[0].spans[0].link.as_deref(),
        Some("sheetah:table/1")
    );
}

#[test]
fn rendered_source_lines_map_plain_prose_one_to_one() {
    let body = "# Title\n\nSome text here.\n- one\n- two\n\nAfter.";
    let map = rendered_source_lines(body);
    let document = render_markdown_cached(body);
    assert_eq!(map.len(), document.lines.len(), "{map:?}");
    assert_eq!(map.first(), Some(&0));
    // Source indices never go backwards, and content lines land on their own
    // source lines (inserted blank separators may share the next line).
    assert!(map.windows(2).all(|pair| pair[0] <= pair[1]), "{map:?}");
    let source_of = |needle: &str| {
        let line = document
            .lines
            .iter()
            .find(|line| line.plain_text().contains(needle))
            .expect("rendered line");
        Some(map[line_source_index(&document, line)])
    };
    assert_eq!(source_of("Some text"), Some(2));
    assert_eq!(source_of("one"), Some(3));
    assert_eq!(source_of("After"), Some(6));

    fn line_source_index(document: &MarkdownDocument, target: &MarkdownLine) -> usize {
        document
            .lines
            .iter()
            .position(|line| std::ptr::eq(line, target))
            .expect("line in document")
    }
}

#[test]
fn rendered_source_lines_skip_table_dividers_and_fences() {
    let body = "Before\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```rust\nlet x = 1;\n```\n\nAfter";
    let map = rendered_source_lines(body);
    let document = render_markdown_cached(body);
    assert_eq!(
        map.len(),
        document.lines.len(),
        "{map:?} vs {:?}",
        document.lines
    );

    let source: Vec<&str> = body.split('\n').collect();
    let mapped: Vec<&str> = map.iter().map(|index| source[*index]).collect();
    // The divider and both fences are consumed without rendered lines; the
    // code content and the final paragraph still map to their own lines.
    assert!(mapped.contains(&"let x = 1;"), "{mapped:?}");
    assert_eq!(mapped.last(), Some(&"After"));
}

#[test]
fn rendered_source_lines_collapse_table_embed_fences() {
    let body = "Before\n\n```sheetah-table\ntable: Budget\nlimit: 5\n```\n\nAfter";
    let map = rendered_source_lines(body);
    let document = render_markdown_cached(body);
    assert_eq!(map.len(), document.lines.len(), "{map:?}");
    let source: Vec<&str> = body.split('\n').collect();
    let embed = document
        .lines
        .iter()
        .position(|line| line.kind == MarkdownLineKind::TableEmbed)
        .expect("embed line");
    assert_eq!(
        source[map[embed]], "```sheetah-table",
        "embed maps to its opening fence"
    );
    assert_eq!(source[*map.last().expect("non-empty map")], "After");
}

#[test]
fn bad_sheetah_table_fences_keep_the_error_visible() {
    let doc = render_markdown("```sheetah-table\nview: active\n```");
    let line = doc
        .lines
        .iter()
        .find(|line| line.kind == MarkdownLineKind::TableEmbed)
        .expect("table embed line");
    let text = line.plain_text();
    assert!(text.contains("table embed error"), "{text}");
    assert!(text.contains("table: is required"), "{text}");
}

#[test]
fn extract_headings_finds_atx_headings_and_ignores_fences() {
    let source = "# Title\n\ntext\n\n## Section\n```\n# not a heading\n```\n### Sub *em*\n";
    let headings = extract_headings(source);
    assert_eq!(
        headings,
        vec![
            NoteHeading {
                level: 1,
                text: "Title".to_owned(),
                line: 0,
            },
            NoteHeading {
                level: 2,
                text: "Section".to_owned(),
                line: 4,
            },
            NoteHeading {
                level: 3,
                text: "Sub *em*".to_owned(),
                line: 8,
            },
        ]
    );
}

#[test]
fn extract_headings_ignores_closing_hashes_and_requires_space() {
    let source = "## Heading ##\n#NoSpace\n####### TooDeep\n####    \n";
    let headings = extract_headings(source);
    assert_eq!(
        headings,
        vec![NoteHeading {
            level: 2,
            text: "Heading".to_owned(),
            line: 0,
        }]
    );
}
