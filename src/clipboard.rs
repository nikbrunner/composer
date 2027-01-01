use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, html};

pub fn formatted(markdown: &str) -> String {
    let single_line = !markdown.contains(['\n', '\r']);
    let mut link = false;
    let events = Parser::new_ext(markdown, Options::ENABLE_STRIKETHROUGH).filter_map(|event| {
        match &event {
            // A paragraph wrapper can add a trailing line break in rich text fields.
            Event::Start(Tag::Paragraph) | Event::End(TagEnd::Paragraph) if single_line => {
                return None;
            }
            // Keep the text, including image descriptions, but never embed a resource.
            Event::Start(Tag::Image { .. }) | Event::End(TagEnd::Image) => return None,
            Event::Html(text) | Event::InlineHtml(text) => return Some(Event::Text(text.clone())),
            Event::Start(Tag::Link { dest_url, .. }) => {
                link = ["https://", "http://", "mailto:"]
                    .iter()
                    .any(|scheme| dest_url.starts_with(scheme));
                if !link {
                    return None;
                }
            }
            Event::End(TagEnd::Link) if !link => return None,
            Event::SoftBreak => return Some(Event::HardBreak),
            _ => {}
        }
        Some(event)
    });
    let mut output = String::new();
    html::push_html(&mut output, events);
    // Electron can replace adjacent spaces with nonbreaking spaces when plain text has a meta tag.
    if !markdown.is_ascii() || output != markdown {
        output.insert_str(0, "<meta charset=\"utf-8\">");
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatted_omits_charset_only_for_unchanged_ascii_text() {
        assert_eq!(formatted("test"), "test");
        assert_eq!(formatted("Café"), "<meta charset=\"utf-8\">Café");
        assert_eq!(formatted("a & b"), "<meta charset=\"utf-8\">a &amp; b");
        assert_eq!(
            formatted("**test**"),
            "<meta charset=\"utf-8\"><strong>test</strong>"
        );
    }

    #[test]
    fn formatted_single_line_is_inline_without_a_trailing_paragraph() {
        assert_eq!(
            formatted("Hello **there**!"),
            "<meta charset=\"utf-8\">Hello <strong>there</strong>!"
        );
        assert!(formatted("first\n\nsecond").contains("<p>second</p>"));
    }

    #[test]
    fn formatted_keeps_markdown_structure_and_line_breaks() {
        let html =
            formatted("# Café\n\nHi **Max**\n[route](https://example.org)\n\n- `go`\n- *stop*");
        assert!(html.contains("<h1>Café</h1>"));
        assert!(html.contains("<strong>Max</strong><br"));
        assert!(html.contains("<a href=\"https://example.org\">route</a>"));
        assert!(html.contains("<li><code>go</code></li>"));
        assert!(html.contains("<li><em>stop</em></li>"));
    }

    #[test]
    fn formatted_never_emits_raw_markup_images_or_unsafe_links() {
        let html = formatted(
            "<script>alert(1)</script>\n\n![photo](https://example.org/track) <img src=x> [bad](java&#x73;cript:evil) [file](file:///tmp/x) [data](data:text/html,x)",
        );
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("photo &lt;img"));
        for forbidden in ["<script", "<img", "href=", "/track"] {
            assert!(!html.contains(forbidden), "{html}");
        }
    }
}
