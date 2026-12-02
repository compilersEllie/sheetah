use crate::markdown::{InlineStyle, MarkdownLineKind, render_markdown};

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
    let text = doc.plain_text();
    assert!(text.contains("| Name | Qty |"), "head row renders: {text}");
    assert!(text.contains("| --- | --- |"), "divider renders: {text}");
    assert!(text.contains("| Tent | 2 |"), "body row renders: {text}");
    assert!(
        doc.lines
            .iter()
            .any(|line| line.kind == MarkdownLineKind::TableRow)
    );
    assert!(
        doc.lines
            .iter()
            .filter(|line| line.kind == MarkdownLineKind::TableRow)
            .count()
            >= 3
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
