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
