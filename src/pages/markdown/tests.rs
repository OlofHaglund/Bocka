//! Tests of the Markdown descriptions (TK005 "Markdown rendering tests", abuse
//! cases TK005-A8 and TK005-A9, `design/task-model.md` "Markdown (TK005)").
//!
//! The parser tests check the typed tree of [`parse`]; the render tests (server
//! build only) turn the [`Markdown`] component into HTML and check every tag and
//! attribute in it against the allowed list, so a payload can only ever be text.

use std::time::{Duration, Instant};

use super::*;

/// An element node.
fn el(tag: MdTag, children: Vec<MdNode>) -> MdNode {
    MdNode::Element { tag, children }
}

/// A text node.
fn t(text: &str) -> MdNode {
    MdNode::Text(text.to_owned())
}

/// A paragraph with one text node.
fn p(text: &str) -> MdNode {
    el(MdTag::Paragraph, vec![t(text)])
}

/// All text of a tree, in order.
fn text_of(nodes: &[MdNode]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            MdNode::Text(text) => out.push_str(text),
            MdNode::Element { children, .. } | MdNode::Link { children, .. } => {
                out.push_str(&text_of(children));
            }
            MdNode::Checkbox { .. } => {}
        }
    }
    out
}

/// Every link destination of a tree.
fn hrefs(nodes: &[MdNode]) -> Vec<String> {
    let mut out = Vec::new();
    for node in nodes {
        match node {
            MdNode::Link { href, children } => {
                out.push(href.clone());
                out.extend(hrefs(children));
            }
            MdNode::Element { children, .. } => out.extend(hrefs(children)),
            MdNode::Text(_) | MdNode::Checkbox { .. } => {}
        }
    }
    out
}

/// Checks the structural rules every tree must keep, whatever the source:
/// depth at most [`MAX_DEPTH`], links only to allowed destinations and never
/// nested, headings 3–6, rules and breaks empty, no empty text nodes and no two
/// text nodes side by side.
fn assert_tree_rules(source: &str, nodes: &[MdNode]) {
    assert!(
        depth(nodes) <= MAX_DEPTH,
        "depth {} for {source:?}",
        depth(nodes)
    );
    check_nodes(source, nodes, false);
}

/// The recursive part of [`assert_tree_rules`].
fn check_nodes(source: &str, nodes: &[MdNode], in_link: bool) {
    let mut previous_text = false;
    for node in nodes {
        match node {
            MdNode::Text(text) => {
                assert!(!text.is_empty(), "empty text node for {source:?}");
                assert!(!previous_text, "unmerged text nodes for {source:?}");
                previous_text = true;
                continue;
            }
            MdNode::Link { href, children } => {
                assert!(!in_link, "a link inside a link for {source:?}");
                assert_eq!(
                    allowed_href(href).as_deref(),
                    Some(href.as_str()),
                    "link to {href:?} for {source:?}"
                );
                check_nodes(source, children, true);
            }
            MdNode::Element { tag, children } => {
                match tag {
                    MdTag::Heading(level) => {
                        assert!((3..=6).contains(level), "h{level} for {source:?}");
                    }
                    MdTag::Rule | MdTag::Break => {
                        assert!(children.is_empty(), "{tag:?} with children for {source:?}");
                    }
                    _ => {}
                }
                check_nodes(source, children, in_link);
            }
            MdNode::Checkbox { .. } => {}
        }
        previous_text = false;
    }
}

// ---------------------------------------------------------------------------
// Elements
// ---------------------------------------------------------------------------

/// Paragraphs are split by a blank line; a soft break is a `\n` inside the text.
#[test]
fn paragraphs_and_soft_breaks() {
    assert_eq!(parse("a\n\nb"), vec![p("a"), p("b")]);
    assert_eq!(parse("a\nb"), vec![p("a\nb")]);
    assert_eq!(parse(""), Vec::<MdNode>::new());
    assert_eq!(parse("   \n\n  "), Vec::<MdNode>::new());
}

/// `#` is shown as level 3, `##` as 4, `###` as 5, deeper as 6; setext headings
/// follow the same shift.
#[test]
fn headings_are_shifted_to_levels_three_to_six() {
    for (source, level) in [
        ("# h", 3),
        ("## h", 4),
        ("### h", 5),
        ("#### h", 6),
        ("##### h", 6),
        ("###### h", 6),
        ("h\n===", 3),
        ("h\n---", 4),
    ] {
        assert_eq!(
            parse(source),
            vec![el(MdTag::Heading(level), vec![t("h")])],
            "{source:?}"
        );
    }
    // Seven `#` is not a heading.
    assert_eq!(parse("####### h"), vec![p("####### h")]);
}

/// Emphasis, strong and strikethrough (both `*` and `_` forms).
#[test]
fn emphasis_strong_and_strikethrough() {
    assert_eq!(
        parse("*a* **b** ~~c~~ _d_ __e__"),
        vec![el(
            MdTag::Paragraph,
            vec![
                el(MdTag::Emphasis, vec![t("a")]),
                t(" "),
                el(MdTag::Strong, vec![t("b")]),
                t(" "),
                el(MdTag::Strikethrough, vec![t("c")]),
                t(" "),
                el(MdTag::Emphasis, vec![t("d")]),
                t(" "),
                el(MdTag::Strong, vec![t("e")]),
            ]
        )]
    );
}

/// Inline code keeps its content as text, markup included.
#[test]
fn inline_code_is_text() {
    assert_eq!(
        parse("x `<b>*y*</b>` z"),
        vec![el(
            MdTag::Paragraph,
            vec![t("x "), el(MdTag::Code, vec![t("<b>*y*</b>")]), t(" z")]
        )]
    );
}

/// Fenced and indented code blocks; the info string is not used; the content
/// is text.
#[test]
fn code_blocks() {
    for source in [
        "```\n<script>x</script>\n*y*\n```",
        "```js onload=x\n<script>x</script>\n*y*\n```",
        "~~~\n<script>x</script>\n*y*\n~~~",
        "    <script>x</script>\n    *y*",
    ] {
        let nodes = parse(source);
        let [
            MdNode::Element {
                tag: MdTag::CodeBlock,
                children,
            },
        ] = nodes.as_slice()
        else {
            panic!("{source:?} gave {nodes:?}");
        };
        // The text, with or without the final line end.
        let [MdNode::Text(text)] = children.as_slice() else {
            panic!("{source:?} gave {nodes:?}");
        };
        assert_eq!(
            text.trim_end_matches('\n'),
            "<script>x</script>\n*y*",
            "{source:?}"
        );
    }
}

/// Block quotes, nested ones too.
#[test]
fn block_quotes() {
    assert_eq!(parse("> q"), vec![el(MdTag::BlockQuote, vec![p("q")])]);
    assert_eq!(
        parse("> > q"),
        vec![el(
            MdTag::BlockQuote,
            vec![el(MdTag::BlockQuote, vec![p("q")])]
        )]
    );
}

/// Unordered lists (`-`, `*`, `+`) and ordered lists with their start number.
#[test]
fn lists() {
    let unordered = vec![el(
        MdTag::UnorderedList,
        vec![
            el(MdTag::ListItem, vec![t("a")]),
            el(MdTag::ListItem, vec![t("b")]),
        ],
    )];
    assert_eq!(parse("- a\n- b"), unordered);
    assert_eq!(parse("* a\n* b"), unordered);
    assert_eq!(parse("+ a\n+ b"), unordered);
    assert_eq!(
        parse("3. a\n4. b"),
        vec![el(
            MdTag::OrderedList(3),
            vec![
                el(MdTag::ListItem, vec![t("a")]),
                el(MdTag::ListItem, vec![t("b")]),
            ]
        )]
    );
    assert_eq!(
        parse("1) a"),
        vec![el(
            MdTag::OrderedList(1),
            vec![el(MdTag::ListItem, vec![t("a")])]
        )]
    );
    // A loose list wraps its items in paragraphs.
    assert_eq!(
        parse("- a\n\n- b"),
        vec![el(
            MdTag::UnorderedList,
            vec![
                el(MdTag::ListItem, vec![p("a")]),
                el(MdTag::ListItem, vec![p("b")]),
            ]
        )]
    );
    // Nested list.
    assert_eq!(
        parse("- a\n  - b"),
        vec![el(
            MdTag::UnorderedList,
            vec![el(
                MdTag::ListItem,
                vec![
                    t("a"),
                    el(
                        MdTag::UnorderedList,
                        vec![el(MdTag::ListItem, vec![t("b")])]
                    ),
                ]
            )]
        )]
    );
}

/// Task-list markers become checkboxes in the item.
#[test]
fn task_list_markers_are_checkboxes() {
    let nodes = parse("- [ ] a\n- [x] b\n- [X] c");
    let MdNode::Element {
        tag: MdTag::UnorderedList,
        children: items,
    } = &nodes[0]
    else {
        panic!("not a list: {nodes:?}");
    };
    let expected = [(false, "a"), (true, "b"), (true, "c")];
    assert_eq!(items.len(), expected.len());
    for (item, (checked, text)) in items.iter().zip(expected) {
        let MdNode::Element {
            tag: MdTag::ListItem,
            children,
        } = item
        else {
            panic!("not an item: {item:?}");
        };
        assert_eq!(children[0], MdNode::Checkbox { checked });
        assert_eq!(text_of(children).trim(), text);
    }
    // Not in a list: no checkbox.
    assert_eq!(parse("[ ] a"), vec![p("[ ] a")]);
}

/// A table has a head with one row of header cells and a body with the rows.
#[test]
fn tables() {
    assert_eq!(
        parse("| a | b |\n|---|:-:|\n| 1 | *2* |\n| 3 | 4 |"),
        vec![el(
            MdTag::Table,
            vec![
                el(
                    MdTag::TableHead,
                    vec![el(
                        MdTag::TableRow,
                        vec![
                            el(MdTag::TableHeaderCell, vec![t("a")]),
                            el(MdTag::TableHeaderCell, vec![t("b")]),
                        ]
                    )]
                ),
                el(
                    MdTag::TableBody,
                    vec![
                        el(
                            MdTag::TableRow,
                            vec![
                                el(MdTag::TableCell, vec![t("1")]),
                                el(MdTag::TableCell, vec![el(MdTag::Emphasis, vec![t("2")])]),
                            ]
                        ),
                        el(
                            MdTag::TableRow,
                            vec![
                                el(MdTag::TableCell, vec![t("3")]),
                                el(MdTag::TableCell, vec![t("4")]),
                            ]
                        ),
                    ]
                ),
            ]
        )]
    );
    // A table without rows has no body.
    assert_eq!(
        parse("| a |\n|---|"),
        vec![el(
            MdTag::Table,
            vec![el(
                MdTag::TableHead,
                vec![el(
                    MdTag::TableRow,
                    vec![el(MdTag::TableHeaderCell, vec![t("a")])]
                )]
            )]
        )]
    );
}

/// Horizontal rules (`---`, `***`, `___`) and hard breaks (two spaces or a
/// backslash before the line end).
#[test]
fn rules_and_hard_breaks() {
    for rule in ["---", "***", "___", "- - -"] {
        assert_eq!(
            parse(&format!("a\n\n{rule}\n\nb")),
            vec![p("a"), el(MdTag::Rule, vec![]), p("b")],
            "{rule:?}"
        );
    }
    let broken = vec![el(
        MdTag::Paragraph,
        vec![t("a"), el(MdTag::Break, vec![]), t("b")],
    )];
    assert_eq!(parse("a  \nb"), broken);
    assert_eq!(parse("a\\\nb"), broken);
}

// ---------------------------------------------------------------------------
// Links (A8)
// ---------------------------------------------------------------------------

/// Allowed links: `http`, `https`, `mailto` (also as autolinks); the title is
/// dropped.
#[test]
fn allowed_links_become_links() {
    let link = |href: &str, text: &str| MdNode::Link {
        href: href.to_owned(),
        children: vec![t(text)],
    };
    for (source, href, text) in [
        ("[a](https://example.org)", "https://example.org", "a"),
        (
            "[a](http://example.org/x?y=1)",
            "http://example.org/x?y=1",
            "a",
        ),
        ("[a](HTTPS://example.org)", "HTTPS://example.org", "a"),
        (
            "[a](https://example.org \"title\")",
            "https://example.org",
            "a",
        ),
        ("[a](<https://example.org>)", "https://example.org", "a"),
        ("[a](mailto:a@b.c)", "mailto:a@b.c", "a"),
        ("<mailto:a@b.c>", "mailto:a@b.c", "mailto:a@b.c"),
        (
            "<https://example.org>",
            "https://example.org",
            "https://example.org",
        ),
        ("<a@b.c>", "mailto:a@b.c", "a@b.c"),
        (
            "[a][r]\n\n[r]: https://example.org",
            "https://example.org",
            "a",
        ),
    ] {
        assert_eq!(
            parse(source),
            vec![el(MdTag::Paragraph, vec![link(href, text)])],
            "{source:?}"
        );
    }
}

/// Dangerous, relative and empty destinations give the link text and no link.
#[test]
fn refused_links_are_their_text() {
    for source in [
        "[a](javascript:alert(1))",
        "[a](JAVASCRIPT:x)",
        "[a](JaVaScRiPt:alert(1))",
        "[a]( javascript:x)",
        "[a](<javascript:x>)",
        "[a](java%73cript:x)",
        "[a](&#106;avascript:x)",
        "[a](data:text/html,x)",
        "[a]( data:text/html,<script>alert(1)</script>)",
        "[a](vbscript:x)",
        "[a](file:///etc/passwd)",
        "[a](ftp://example.org)",
        "[a](/relative)",
        "[a](relative)",
        "[a](//example.org)",
        "[a](#top)",
        "[a](?q=1)",
        "[a]()",
        "[a](<>)",
        "[a][r]\n\n[r]: javascript:alert(1)",
    ] {
        let nodes = parse(source);
        assert!(hrefs(&nodes).is_empty(), "{source:?} gave {nodes:?}");
        assert_eq!(text_of(&nodes), "a", "{source:?}");
    }
    // An autolink with a dangerous scheme is not a link either.
    for source in [
        "<javascript:alert(1)>",
        "<data:text/html,x>",
        "<vbscript:x>",
    ] {
        let nodes = parse(source);
        assert!(hrefs(&nodes).is_empty(), "{source:?} gave {nodes:?}");
    }
}

/// [`allowed_href`] directly: only the three schemes, case-insensitive after
/// trimming whitespace and control characters.
#[test]
fn allowed_href_checks_the_scheme() {
    for (dest, expected) in [
        ("https://example.org", Some("https://example.org")),
        ("http://example.org", Some("http://example.org")),
        ("mailto:a@b.c", Some("mailto:a@b.c")),
        ("HtTpS://example.org", Some("HtTpS://example.org")),
        (" \t https://example.org \n", Some("https://example.org")),
        ("\u{0}https://example.org", Some("https://example.org")),
        ("\u{1f}mailto:a@b.c\u{7f}", Some("mailto:a@b.c")),
        ("javascript:alert(1)", None),
        (" JAVASCRIPT:x", None),
        ("\u{0}javascript:x", None),
        ("java\tscript:x", None),
        ("data:text/html,x", None),
        ("vbscript:x", None),
        ("/relative", None),
        ("//example.org", None),
        ("https", None),
        ("httpx://example.org", None),
        ("", None),
        ("   ", None),
        ("é", None),
        ("ht", None),
    ] {
        assert_eq!(allowed_href(dest).as_deref(), expected, "{dest:?}");
    }
}

/// A bare URL in text is not a link (no automatic links).
#[test]
fn bare_urls_are_not_links() {
    for source in [
        "https://example.org",
        "see https://example.org now",
        "www.example.org",
        "a@b.c",
    ] {
        assert_eq!(parse(source), vec![p(source)], "{source:?}");
    }
}

// ---------------------------------------------------------------------------
// Raw HTML and images (A8)
// ---------------------------------------------------------------------------

/// Raw HTML, block or inline, is literal text.
#[test]
fn raw_html_is_literal_text() {
    for source in [
        "<script>alert(1)</script>",
        "<img src=x onerror=alert(1)>",
        "<b>x</b>",
        "<a href=\"https://example.org\" onclick=\"alert(1)\">x</a>",
        "<iframe src=\"https://evil\"></iframe>",
        // Split so the inline-style source scan (auth::tests::headers) ignores it.
        concat!("<sty", "le>body{display:none}</sty", "le>"),
        "<!-- comment -->",
        "<svg onload=alert(1)>",
        "</textarea><script>alert(1)</script>",
    ] {
        let nodes = parse(source);
        assert_tree_rules(source, &nodes);
        assert!(hrefs(&nodes).is_empty(), "{source:?} gave {nodes:?}");
        assert_eq!(text_of(&nodes), source, "{source:?} gave {nodes:?}");
    }
    // Inline HTML inside a paragraph.
    assert_eq!(parse("y <b>x</b> z"), vec![p("y <b>x</b> z")]);
    assert_eq!(
        parse("a <img src=x onerror=alert(1)> b"),
        vec![p("a <img src=x onerror=alert(1)> b")]
    );
}

/// A raw HTML block of several lines keeps its lines, separated by breaks.
#[test]
fn raw_html_block_lines_are_kept() {
    assert_eq!(
        parse("<div>\n<script>alert(1)</script>\n</div>"),
        vec![el(
            MdTag::Paragraph,
            vec![
                t("<div>"),
                el(MdTag::Break, vec![]),
                t("<script>alert(1)</script>"),
                el(MdTag::Break, vec![]),
                t("</div>"),
            ]
        )]
    );
}

/// Images are never loaded: an image with an allowed URL is a link with its alt
/// text, otherwise just the alt text; an image inside a link is plain text.
#[test]
fn images_are_never_images() {
    assert_eq!(
        parse("![t](https://example.org/t.gif)"),
        vec![el(
            MdTag::Paragraph,
            vec![MdNode::Link {
                href: "https://example.org/t.gif".to_owned(),
                children: vec![t("t")],
            }]
        )]
    );
    for source in [
        "![t](javascript:alert(1))",
        "![t](data:image/gif;base64,R0lGOD)",
        "![t](/t.gif)",
        "![t]()",
    ] {
        assert_eq!(parse(source), vec![p("t")], "{source:?}");
    }
    assert_eq!(
        parse("[![t](https://evil/t.gif)](https://example.org)"),
        vec![el(
            MdTag::Paragraph,
            vec![MdNode::Link {
                href: "https://example.org".to_owned(),
                children: vec![t("t")],
            }]
        )]
    );
}

/// Every A8 payload of the story: no refused destination becomes a link, and the
/// tree keeps its rules.
#[test]
fn a8_payloads_never_produce_a_dangerous_link() {
    for source in A8_PAYLOADS {
        let nodes = parse(source);
        assert_tree_rules(source, &nodes);
        for href in hrefs(&nodes) {
            let lower = href.to_ascii_lowercase();
            assert!(
                lower.starts_with("http://")
                    || lower.starts_with("https://")
                    || lower.starts_with("mailto:"),
                "{source:?} gave a link to {href:?}"
            );
        }
    }
}

/// The payloads of TK005-A8 and the earlier plain-text payloads of TK005-A4.
const A8_PAYLOADS: &[&str] = &[
    "[x](javascript:alert(1))",
    "[x](JaVaScRiPt:alert(1))",
    "[x]( data:text/html,<script>alert(1)</script>)",
    "<script>alert(1)</script>",
    "<img src=https://evil/t.gif>",
    "![t](https://evil/t.gif)",
    "<a href=\"https://example.org\" onclick=\"alert(1)\">x</a>",
    "<a href=javascript:alert(1)>x</a>",
    "</textarea><script>alert(1)</script>",
    "<img src=x onerror=alert(1)>",
    "\" autofocus onfocus=alert(1) x=\"",
    "[a](javascript:alert(1))",
    "[a](https://example.org\" onmouseover=\"alert(1))",
    "[a](https://example.org 'x\" onmouseover=\"alert(1)')",
    "[a\" onclick=\"alert(1)](https://example.org)",
    "```\" onload=\"alert(1)\n</code></pre><script>alert(1)</script>\n```",
    "| <script>alert(1)</script> |\n|---|\n| <img src=x onerror=alert(1)> |",
    "- [x] <script>alert(1)</script>",
    "# <script>alert(1)</script>",
    "> <iframe src=javascript:alert(1)>",
    "`</code><script>alert(1)</script>`",
];

// ---------------------------------------------------------------------------
// Pathological inputs (A9)
// ---------------------------------------------------------------------------

/// The 2000-character inputs of A9 and other known slow cases for parsers.
fn pathological() -> Vec<(&'static str, String)> {
    let nested_list: String = {
        let mut s = String::new();
        let mut level = 0;
        while s.chars().count() + 2 * level + 4 <= 2000 {
            s.push_str(&"  ".repeat(level));
            s.push_str("- x\n");
            level += 1;
        }
        s
    };
    let inputs = vec![
        (">", ">".repeat(2000)),
        ("> space", "> ".repeat(1000)),
        ("- one line", format!("{}x", "- ".repeat(999))),
        ("1. one line", format!("{}x", "1. ".repeat(666))),
        ("- indented", nested_list),
        ("[", "[".repeat(2000)),
        ("[](", "[](".repeat(666)),
        ("[a](", "[a](".repeat(500)),
        ("![", "![".repeat(1000)),
        ("]", "]".repeat(2000)),
        ("*", "*".repeat(2000)),
        ("* a", "*a".repeat(1000)),
        ("*_", "*_".repeat(1000)),
        ("** a **", "**a ".repeat(500)),
        (
            "nested emphasis",
            format!("{}x{}", "*".repeat(999), "*".repeat(999)),
        ),
        (
            "nested strike",
            format!("{}x{}", "~~".repeat(499), "~~".repeat(499)),
        ),
        ("_", "_".repeat(2000)),
        ("~", "~".repeat(2000)),
        ("`", "`".repeat(2000)),
        ("` a", "`a".repeat(1000)),
        ("<", "<".repeat(2000)),
        ("<a", "<a".repeat(1000)),
        ("<!--", "<!--".repeat(500)),
        ("|", "|".repeat(2000)),
        ("table", format!("|a|\n|-|\n{}", "|x|\n".repeat(497))),
        (
            "wide table",
            format!("{}\n{}", "|a".repeat(499), "|-".repeat(499)),
        ),
        ("#", "#".repeat(2000)),
        ("\\", "\\".repeat(2000)),
        ("&", "&".repeat(2000)),
        ("&#", "&#1;".repeat(500)),
        ("newlines", "\n".repeat(2000)),
        ("spaces", " ".repeat(2000)),
        ("quote list", "> - ".repeat(500)),
        ("list quote", "- > ".repeat(500)),
        (
            "link in link",
            format!("{}x{}", "[".repeat(300), "](https://a)".repeat(136)),
        ),
        ("ref defs", "[a]: b\n".repeat(285)),
        ("mixed", "*[`<_~>|#!".repeat(200)),
    ];
    for (name, input) in &inputs {
        assert!(input.chars().count() <= 2000, "{name}: {}", input.len());
    }
    inputs
}

/// A9: every pathological input parses (and renders, on the server build) in
/// under 100 ms with at most [`MAX_DEPTH`] nested levels. In a debug build the
/// bound is the same: these inputs are linear for `pulldown-cmark`.
#[test]
fn a9_pathological_inputs_are_fast_and_shallow() {
    for (name, input) in pathological() {
        let started = Instant::now();
        let nodes = parse(&input);
        #[cfg(feature = "ssr")]
        let html = render_html(&input);
        let took = started.elapsed();
        assert!(took < Duration::from_millis(100), "{name}: took {took:?}");
        assert_tree_rules(name, &nodes);
        #[cfg(feature = "ssr")]
        assert_html_rules(name, &html);
    }
}

/// Deep nesting is capped at exactly [`MAX_DEPTH`] levels and the content below
/// it is kept as text.
#[test]
fn nesting_is_capped_and_content_kept() {
    let source = format!("{}deep", "> ".repeat(100));
    let nodes = parse(&source);
    assert_eq!(depth(&nodes), MAX_DEPTH);
    assert!(text_of(&nodes).contains("deep"), "{nodes:?}");

    let source = format!("{}deep", "- ".repeat(100));
    let nodes = parse(&source);
    assert_eq!(depth(&nodes), MAX_DEPTH);
    assert!(text_of(&nodes).contains("deep"), "{nodes:?}");

    let source = format!("{}deep{}", "*".repeat(200), "*".repeat(200));
    let nodes = parse(&source);
    assert!(depth(&nodes) <= MAX_DEPTH);
    assert!(text_of(&nodes).contains("deep"), "{nodes:?}");

    // A link below the cap is plain text, not a link.
    let source = format!("{}[a](https://example.org)", "> ".repeat(40));
    let nodes = parse(&source);
    assert_eq!(depth(&nodes), MAX_DEPTH);
    assert!(text_of(&nodes).contains('a'));
    assert!(hrefs(&nodes).is_empty(), "{nodes:?}");

    // Words of flattened elements stay apart.
    let source = format!("{}**a** *b* `c`", "> ".repeat(40));
    let text = text_of(&parse(&source));
    let words: Vec<_> = text.split_whitespace().collect();
    assert_eq!(words, ["a", "b", "c"], "{text:?}");

    // Just under the cap nothing is flattened.
    let source = format!("{}x", "> ".repeat(MAX_DEPTH - 1));
    let nodes = parse(&source);
    assert_eq!(depth(&nodes), MAX_DEPTH);
}

/// [`depth`] counts element and link levels.
#[test]
fn depth_counts_levels() {
    assert_eq!(depth(&[]), 0);
    assert_eq!(depth(&[t("x")]), 0);
    assert_eq!(depth(&[MdNode::Checkbox { checked: true }]), 0);
    assert_eq!(depth(&[p("x")]), 1);
    assert_eq!(
        depth(&[
            p("x"),
            el(
                MdTag::BlockQuote,
                vec![el(
                    MdTag::Paragraph,
                    vec![MdNode::Link {
                        href: "https://a".to_owned(),
                        children: vec![t("a")],
                    }]
                )]
            )
        ]),
        3
    );
}

// ---------------------------------------------------------------------------
// Fuzz-ish
// ---------------------------------------------------------------------------

/// Pieces the generated inputs are built from.
const PIECES: &[&str] = &[
    "a",
    " ",
    "\n",
    "\n\n",
    "> ",
    "- ",
    "1. ",
    "* ",
    "*",
    "**",
    "_",
    "~~",
    "`",
    "```\n",
    "#",
    "# ",
    "[",
    "]",
    "(",
    ")",
    "![",
    "<",
    ">",
    "</",
    "script",
    "img",
    " src=x",
    " onerror=alert(1)",
    "javascript:",
    "JaVaScRiPt:",
    "data:",
    "https://e.org",
    "mailto:a@b.c",
    "a@b.c",
    "|",
    "|-|",
    "---",
    "[ ] ",
    "[x] ",
    "\\",
    "&lt;",
    "&#106;",
    "\"",
    "'",
    "    ",
    "\t",
    "<b>",
    "<a href=",
    "-->",
    "<!--",
    "é",
    "\u{202e}",
];

/// A small deterministic generator (xorshift), so a failure is reproducible.
struct Rng(u64);

impl Rng {
    /// The next number.
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// 3000 generated inputs keep every tree rule (and, on the server build, give
/// only allowed tags and attributes).
#[test]
fn generated_inputs_keep_the_rules() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..3000 {
        let pieces = 1 + rng.next() % 60;
        let mut source = String::new();
        for _ in 0..pieces {
            source.push_str(PIECES[(rng.next() % PIECES.len() as u64) as usize]);
        }
        let nodes = parse(&source);
        assert_tree_rules(&source, &nodes);
        #[cfg(feature = "ssr")]
        assert_html_rules(&source, &render_html(&source));
    }
}

// ---------------------------------------------------------------------------
// Rendered HTML (server build)
// ---------------------------------------------------------------------------

/// The HTML the [`Markdown`] component renders for a source.
#[cfg(feature = "ssr")]
fn render_html(source: &str) -> String {
    let owner = Owner::new();
    owner.with(|| {
        let source = Signal::stored(source.to_owned());
        view! { <Markdown source=source/> }.to_html()
    })
}

/// The elements the renderer may produce.
#[cfg(feature = "ssr")]
const ALLOWED_TAGS: &[&str] = &[
    "p",
    "h3",
    "h4",
    "h5",
    "h6",
    "em",
    "strong",
    "del",
    "code",
    "pre",
    "blockquote",
    "ul",
    "ol",
    "li",
    "hr",
    "br",
    "div",
    "table",
    "thead",
    "tbody",
    "tr",
    "th",
    "td",
    "a",
    "input",
];

/// The attributes the renderer may produce.
#[cfg(feature = "ssr")]
const ALLOWED_ATTRIBUTES: &[&str] = &[
    "href",
    "target",
    "rel",
    "referrerpolicy",
    "start",
    "type",
    "class",
    "disabled",
    "checked",
    "aria-label",
];

/// One tag of the rendered HTML: name and attributes (name, value).
#[cfg(feature = "ssr")]
#[derive(Debug)]
struct HtmlTag {
    /// Lower-case element name.
    name: String,
    /// Attributes in order, values unescaped only for `&quot;` and `&amp;`.
    attributes: Vec<(String, Option<String>)>,
}

/// The start tags of an HTML string (end tags and comments skipped). Panics on
/// anything a well-formed render would not contain.
#[cfg(feature = "ssr")]
fn start_tags(html: &str) -> Vec<HtmlTag> {
    let mut tags = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if html[i..].starts_with("<!>") {
            // Leptos hydration marker.
            i += 3;
            continue;
        }
        if html[i..].starts_with("<!--") {
            let end = html[i..].find("-->").expect("closed comment");
            i += end + 3;
            continue;
        }
        if html[i..].starts_with("</") {
            let end = html[i..].find('>').expect("closed end tag");
            i += end + 1;
            continue;
        }
        i += 1;
        let name_end = html[i..]
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .map_or(html.len(), |n| i + n);
        let name = html[i..name_end].to_ascii_lowercase();
        i = name_end;
        let mut attributes = Vec::new();
        loop {
            while i < bytes.len() && (bytes[i] as char).is_whitespace() {
                i += 1;
            }
            assert!(i < bytes.len(), "unclosed tag in {html:?}");
            if bytes[i] == b'>' {
                i += 1;
                break;
            }
            if html[i..].starts_with("/>") {
                i += 2;
                break;
            }
            let attr_end = html[i..]
                .find(|c: char| c.is_whitespace() || c == '=' || c == '>' || c == '/')
                .map_or(html.len(), |n| i + n);
            let attr = html[i..attr_end].to_ascii_lowercase();
            i = attr_end;
            let value = if bytes.get(i) == Some(&b'=') {
                i += 1;
                assert_eq!(bytes.get(i), Some(&b'"'), "unquoted value in {html:?}");
                i += 1;
                let end = html[i..].find('"').expect("closed value") + i;
                let value = html[i..end].replace("&quot;", "\"").replace("&amp;", "&");
                i = end + 1;
                Some(value)
            } else {
                None
            };
            attributes.push((attr, value));
        }
        tags.push(HtmlTag { name, attributes });
    }
    tags
}

/// Checks a rendered description: only allowed tags and attributes, every link
/// with an allowed `href`, new tab, no opener, no referrer and no `title`; no
/// `<img>`, `<script>` or event handler; checkboxes disabled.
#[cfg(feature = "ssr")]
fn assert_html_rules(source: &str, html: &str) {
    for tag in start_tags(html) {
        assert!(
            ALLOWED_TAGS.contains(&tag.name.as_str()),
            "<{}> for {source:?}: {html}",
            tag.name
        );
        for (attr, _) in &tag.attributes {
            assert!(
                ALLOWED_ATTRIBUTES.contains(&attr.as_str()),
                "attribute {attr} on <{}> for {source:?}: {html}",
                tag.name
            );
        }
        let get = |name: &str| {
            tag.attributes
                .iter()
                .find(|(attr, _)| attr == name)
                .and_then(|(_, value)| value.clone())
        };
        match tag.name.as_str() {
            "a" => {
                let href = get("href").expect("a link has an href");
                assert_eq!(
                    allowed_href(&href).as_deref(),
                    Some(href.as_str()),
                    "href {href:?} for {source:?}"
                );
                assert_eq!(get("target").as_deref(), Some("_blank"), "{html}");
                assert_eq!(
                    get("rel").as_deref(),
                    Some("noopener noreferrer nofollow"),
                    "{html}"
                );
                assert_eq!(
                    get("referrerpolicy").as_deref(),
                    Some("no-referrer"),
                    "{html}"
                );
            }
            "input" => {
                assert_eq!(get("type").as_deref(), Some("checkbox"), "{html}");
                assert!(
                    tag.attributes.iter().any(|(attr, _)| attr == "disabled"),
                    "checkbox not disabled for {source:?}: {html}"
                );
            }
            "div" => assert_eq!(get("class").as_deref(), Some("md-table"), "{html}"),
            _ => {}
        }
    }
}

/// The link attributes of the story: new tab, no opener, no referrer, no title.
#[cfg(feature = "ssr")]
#[test]
fn rendered_links_have_the_safe_attributes() {
    let html = render_html("[a](https://example.org \"tip\") <mailto:a@b.c>");
    let links: Vec<_> = start_tags(&html)
        .into_iter()
        .filter(|tag| tag.name == "a")
        .collect();
    assert_eq!(links.len(), 2, "{html}");
    for link in &links {
        let names: Vec<_> = link.attributes.iter().map(|(a, _)| a.as_str()).collect();
        assert!(!names.contains(&"title"), "{html}");
    }
    assert!(html.contains("href=\"https://example.org\""), "{html}");
    assert!(html.contains("href=\"mailto:a@b.c\""), "{html}");
    assert!(!html.contains("tip"), "{html}");
    assert_html_rules("links", &html);
}

/// Script and HTML payloads come out as escaped text, never as elements.
#[cfg(feature = "ssr")]
#[test]
fn rendered_payloads_are_escaped_text() {
    for source in A8_PAYLOADS {
        let html = render_html(source);
        assert_html_rules(source, &html);
        let lower = html.to_ascii_lowercase();
        for forbidden in [
            "<script",
            "<img",
            "<iframe",
            "<svg",
            "<textarea",
            concat!("<sty", "le"),
            "javascript:\"",
        ] {
            assert!(
                !lower.contains(forbidden),
                "{forbidden} for {source:?}: {html}"
            );
        }
        assert!(!lower.contains("href=\"javascript"), "{source:?}: {html}");
        assert!(!lower.contains("href=\"data"), "{source:?}: {html}");
    }
    let html = render_html("<script>alert(1)</script>");
    assert!(
        html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
        "{html}"
    );
    let html = render_html("<b>x</b>");
    assert!(html.contains("&lt;b&gt;x&lt;/b&gt;"), "{html}");
}

/// The elements of the story render as the expected HTML elements.
#[cfg(feature = "ssr")]
#[test]
fn rendered_elements() {
    for (source, expected) in [
        ("# h", "<h3>"),
        ("#### h", "<h6>"),
        ("*a*", "<em>"),
        ("**a**", "<strong>"),
        ("~~a~~", "<del>"),
        ("`a`", "<code>"),
        ("```\na\n```", "<pre><code>"),
        ("> a", "<blockquote>"),
        ("- a", "<ul>"),
        ("3. a", "<ol start=\"3\">"),
        ("a\n\n---", "<hr"),
        ("a  \nb", "<br"),
        ("| a |\n|---|\n| b |", "<table>"),
        ("| a |\n|---|\n| b |", "<th>"),
        ("| a |\n|---|\n| b |", "<td>"),
    ] {
        let html = render_html(source);
        assert!(html.contains(expected), "{source:?}: {html}");
        assert_html_rules(source, &html);
    }
    let html = render_html("- [x] a\n- [ ] b");
    let boxes: Vec<_> = start_tags(&html)
        .into_iter()
        .filter(|tag| tag.name == "input")
        .collect();
    assert_eq!(boxes.len(), 2, "{html}");
    assert!(
        boxes[0].attributes.iter().any(|(a, _)| a == "checked"),
        "{html}"
    );
    assert!(
        !boxes[1].attributes.iter().any(|(a, _)| a == "checked"),
        "{html}"
    );
    // An image is never an <img>.
    let html = render_html("![t](https://example.org/t.gif)");
    assert!(!html.contains("<img"), "{html}");
    assert_html_rules("image", &html);
}

/// A deeply nested source renders without overflowing the stack.
#[cfg(feature = "ssr")]
#[test]
fn deep_sources_render() {
    for (name, input) in pathological() {
        let html = render_html(&input);
        assert_html_rules(name, &html);
    }
}

/// TK005-A8 detective control: no `inner_html` in the renderer or in the
/// description part of the dialog (comments aside).
#[test]
fn no_inner_html_in_the_renderer_or_dialog() {
    for (file, source) in [
        ("markdown.rs", include_str!("../markdown.rs")),
        ("task_dialog.rs", include_str!("../task_dialog.rs")),
    ] {
        for (n, line) in source.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            assert!(
                !code.contains("inner_html") && !code.contains("innerHTML"),
                "{file}:{}: {line}",
                n + 1
            );
        }
    }
}
