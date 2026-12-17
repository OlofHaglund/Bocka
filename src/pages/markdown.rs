//! Markdown descriptions (TK005, `design/task-model.md` "Markdown (TK005)", AS-66).
//!
//! Two steps, so the safety rules are tested without a browser:
//!
//! 1. [`parse`] (pure, no Leptos, both targets) turns the source into a small typed
//!    tree of [`MdNode`]s. Every rule is applied here: only the elements of the
//!    closed enum [`MdTag`] exist; raw HTML becomes literal text; headings are
//!    shifted to levels 3–6; links keep only `http`, `https` and `mailto`
//!    destinations ([`allowed_href`]) and drop their title; images become their
//!    alt text; task-list markers become [`MdNode::Checkbox`]; nesting is capped
//!    at [`MAX_DEPTH`] levels.
//! 2. [`Markdown`] (a component) turns that tree into Leptos elements built in
//!    code. Text is always a text node; the only attribute taken from the source
//!    is a checked link `href`. There is no `inner_html` in this module.

use leptos::prelude::*;
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};

/// The most element levels the tree may nest. Content below this depth is kept
/// as text in the deepest element, so a crafted list or quote cannot overflow
/// the browser's stack (TK005-A9).
pub const MAX_DEPTH: usize = 20;

/// The elements a description may produce. Anything not listed here is never
/// rendered as an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdTag {
    /// `<p>`.
    Paragraph,
    /// `<h3>`–`<h6>`: the level shown, always between 3 and 6 (Markdown `#` is 3,
    /// `##` is 4, `###` is 5, deeper ones are 6).
    Heading(u8),
    /// `<em>`.
    Emphasis,
    /// `<strong>`.
    Strong,
    /// `<del>` (strikethrough, `~~x~~`).
    Strikethrough,
    /// Inline `<code>`.
    Code,
    /// A code block: `<pre><code>`.
    CodeBlock,
    /// `<blockquote>`.
    BlockQuote,
    /// `<ul>`.
    UnorderedList,
    /// `<ol start>` with this start number.
    OrderedList(u64),
    /// `<li>`.
    ListItem,
    /// `<hr>` (no children).
    Rule,
    /// `<br>` (a hard line break, no children).
    Break,
    /// `<table>`; its children are one [`MdTag::TableHead`] and one
    /// [`MdTag::TableBody`] (the body only when there are rows).
    Table,
    /// `<thead>` with one [`MdTag::TableRow`] of [`MdTag::TableHeaderCell`]s.
    TableHead,
    /// `<tbody>` with [`MdTag::TableRow`]s of [`MdTag::TableCell`]s.
    TableBody,
    /// `<tr>`.
    TableRow,
    /// `<th>`.
    TableHeaderCell,
    /// `<td>`.
    TableCell,
}

/// One node of a rendered description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdNode {
    /// An allowed element and its children.
    Element {
        /// Which element.
        tag: MdTag,
        /// Its content.
        children: Vec<MdNode>,
    },
    /// Text, shown as a text node (never parsed as HTML). Adjacent text is merged.
    Text(String),
    /// A link to an allowed destination ([`allowed_href`]); shown as `<a>` opening
    /// in a new tab without opener or referrer.
    Link {
        /// The checked destination.
        href: String,
        /// The link text.
        children: Vec<MdNode>,
    },
    /// A task-list marker (`- [ ]`, `- [x]`): a disabled checkbox.
    Checkbox {
        /// Whether the marker is ticked.
        checked: bool,
    },
}

/// The link destination to use, or `None` when it must not become a link.
///
/// Only `http:`, `https:` and `mailto:` are allowed, compared without regard to
/// case after trimming whitespace and control characters; the trimmed value is
/// returned. Everything else (`javascript:`, `data:`, `vbscript:`, relative,
/// empty) is refused.
pub fn allowed_href(dest: &str) -> Option<String> {
    let dest = dest.trim_matches(|c: char| c.is_whitespace() || c.is_control());
    let allowed = ["http:", "https:", "mailto:"].iter().any(|scheme| {
        dest.get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    });
    allowed.then(|| dest.to_owned())
}

/// The parser options: strikethrough, task lists and tables on; everything else
/// (footnotes, math, heading attributes, smart punctuation, metadata) off.
fn options() -> Options {
    Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES
}

/// What an open start event became.
enum Kind {
    /// An element of the tree.
    Element(MdTag),
    /// A link with a checked destination.
    Link(String),
    /// Nothing of its own: its children go to the parent (a refused link, an
    /// image, a raw HTML block or anything not allowed).
    Transparent,
    /// Below [`MAX_DEPTH`]: its content goes to the parent as text.
    Flat,
}

/// An open start event and the children collected so far.
struct Frame {
    /// What it becomes when it ends.
    kind: Kind,
    /// Its children.
    children: Vec<MdNode>,
}

/// Builds the tree from the parser's events.
struct Builder {
    /// The root frame first, then every open start event.
    stack: Vec<Frame>,
    /// How many [`Kind::Element`] and [`Kind::Link`] frames are open.
    depth: usize,
    /// How many raw HTML blocks are open (their line breaks are kept).
    html_blocks: usize,
    /// A line of a raw HTML block ended: the next line starts after a break.
    html_break: bool,
}

impl Builder {
    /// An empty tree.
    fn new() -> Self {
        Self {
            stack: vec![Frame {
                kind: Kind::Transparent,
                children: Vec::new(),
            }],
            depth: 0,
            html_blocks: 0,
            html_break: false,
        }
    }

    /// The children of the innermost open frame.
    fn current(&mut self) -> &mut Vec<MdNode> {
        &mut self
            .stack
            .last_mut()
            .expect("the root frame is never popped")
            .children
    }

    /// True when a link is open (an image inside a link must not nest another).
    fn in_link(&self) -> bool {
        self.stack.iter().any(|f| matches!(f.kind, Kind::Link(_)))
    }

    /// Adds text, merged with text just before it.
    fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let children = self.current();
        if let Some(MdNode::Text(last)) = children.last_mut() {
            last.push_str(text);
        } else {
            children.push(MdNode::Text(text.to_owned()));
        }
    }

    /// Adds one space after text that does not end in whitespace, so the words of
    /// flattened elements stay apart without piling up spaces.
    fn separate(&mut self) {
        if let Some(MdNode::Text(last)) = self.current().last_mut()
            && !last.ends_with(char::is_whitespace)
        {
            last.push(' ');
        }
    }

    /// Adds a node without children. Below [`MAX_DEPTH`] a break or rule becomes
    /// a space and a checkbox is left out.
    fn leaf(&mut self, node: MdNode) {
        if self.depth >= MAX_DEPTH {
            if !matches!(node, MdNode::Checkbox { .. }) {
                self.separate();
            }
            return;
        }
        self.current().push(node);
    }

    /// Inline code; below [`MAX_DEPTH`] just its text.
    fn code(&mut self, code: &str) {
        if self.depth >= MAX_DEPTH {
            self.text(code);
            return;
        }
        let node = element(MdTag::Code, vec![MdNode::Text(code.to_owned())]);
        self.current().push(node);
    }

    /// Raw HTML, shown as literal text. In an HTML block the line breaks are kept.
    fn html(&mut self, raw: &str) {
        if self.html_blocks == 0 {
            self.text(raw);
            return;
        }
        for (i, line) in raw.split('\n').enumerate() {
            if i > 0 {
                self.html_break = true;
            }
            if line.is_empty() {
                continue;
            }
            if std::mem::take(&mut self.html_break) {
                self.leaf(element(MdTag::Break, Vec::new()));
            }
            self.text(line);
        }
    }

    /// Opens a start event.
    fn start(&mut self, tag: Tag<'_>) {
        let kind = match tag {
            Tag::Paragraph => Kind::Element(MdTag::Paragraph),
            Tag::Heading { level, .. } => Kind::Element(MdTag::Heading((level as u8 + 2).min(6))),
            Tag::BlockQuote(_) => Kind::Element(MdTag::BlockQuote),
            Tag::CodeBlock(_) => Kind::Element(MdTag::CodeBlock),
            Tag::HtmlBlock => {
                self.html_blocks += 1;
                Kind::Element(MdTag::Paragraph)
            }
            Tag::List(None) => Kind::Element(MdTag::UnorderedList),
            Tag::List(Some(start)) => Kind::Element(MdTag::OrderedList(start)),
            Tag::Item => Kind::Element(MdTag::ListItem),
            Tag::Table(_) => Kind::Element(MdTag::Table),
            Tag::TableHead => Kind::Element(MdTag::TableHead),
            Tag::TableRow => Kind::Element(MdTag::TableRow),
            Tag::TableCell => Kind::Element(MdTag::TableCell),
            Tag::Emphasis => Kind::Element(MdTag::Emphasis),
            Tag::Strong => Kind::Element(MdTag::Strong),
            Tag::Strikethrough => Kind::Element(MdTag::Strikethrough),
            Tag::Link {
                link_type,
                dest_url,
                ..
            } => link_kind(link_type, &dest_url),
            Tag::Image {
                link_type,
                dest_url,
                ..
            } if !self.in_link() => link_kind(link_type, &dest_url),
            _ => Kind::Transparent,
        };
        let kind = match kind {
            Kind::Element(_) | Kind::Link(_) if self.depth >= MAX_DEPTH => Kind::Flat,
            Kind::Element(_) | Kind::Link(_) => {
                self.depth += 1;
                kind
            }
            other => other,
        };
        self.stack.push(Frame {
            kind,
            children: Vec::new(),
        });
    }

    /// Closes the innermost start event.
    fn end(&mut self, html_block: bool) {
        if html_block {
            self.html_blocks = self.html_blocks.saturating_sub(1);
            self.html_break = false;
        }
        if self.stack.len() < 2 {
            return;
        }
        let Frame { kind, children } = self.stack.pop().expect("checked above");
        let node = match kind {
            Kind::Element(tag) => {
                self.depth -= 1;
                let children = match tag {
                    MdTag::Table => table_children(children),
                    _ => children,
                };
                element(tag, children)
            }
            Kind::Link(href) => {
                self.depth -= 1;
                MdNode::Link { href, children }
            }
            Kind::Transparent => {
                for child in children {
                    match child {
                        MdNode::Text(text) => self.text(&text),
                        other => self.current().push(other),
                    }
                }
                return;
            }
            Kind::Flat => {
                for child in children {
                    match child {
                        MdNode::Text(text) => self.text(&text),
                        other => self.current().push(other),
                    }
                }
                self.separate();
                return;
            }
        };
        self.current().push(node);
    }

    /// The finished tree.
    fn finish(mut self) -> Vec<MdNode> {
        while self.stack.len() > 1 {
            self.end(false);
        }
        self.stack.pop().map(|f| f.children).unwrap_or_default()
    }
}

/// An element node.
fn element(tag: MdTag, children: Vec<MdNode>) -> MdNode {
    MdNode::Element { tag, children }
}

/// A link or image start: a link when the destination is allowed, otherwise just
/// its text. Email autolinks (`<a@b.c>`) carry no scheme and get `mailto:`.
fn link_kind(link_type: LinkType, dest: &str) -> Kind {
    let dest = match link_type {
        LinkType::Email => format!("mailto:{dest}"),
        _ => dest.to_owned(),
    };
    allowed_href(&dest).map_or(Kind::Transparent, Kind::Link)
}

/// Rearranges a table's children as the HTML needs them: the parser gives the
/// header cells directly in the head and the rows after it; the tree has a head
/// with one row of header cells and a body with the rows.
fn table_children(children: Vec<MdNode>) -> Vec<MdNode> {
    let mut head = Vec::new();
    let mut rows = Vec::new();
    for child in children {
        match child {
            MdNode::Element {
                tag: MdTag::TableHead,
                children: cells,
            } => {
                let cells = cells
                    .into_iter()
                    .map(|cell| match cell {
                        MdNode::Element {
                            tag: MdTag::TableCell,
                            children,
                        } => element(MdTag::TableHeaderCell, children),
                        other => other,
                    })
                    .collect();
                head.push(element(MdTag::TableRow, cells));
            }
            other => rows.push(other),
        }
    }
    let mut out = Vec::new();
    if !head.is_empty() {
        out.push(element(MdTag::TableHead, head));
    }
    if !rows.is_empty() {
        out.push(element(MdTag::TableBody, rows));
    }
    out
}

/// Parses a description into the tree, applying every rule of the module docs.
/// The description is at most 2000 characters; the parser is linear-time.
pub fn parse(source: &str) -> Vec<MdNode> {
    let mut builder = Builder::new();
    for event in Parser::new_ext(source, options()) {
        match event {
            Event::Start(tag) => builder.start(tag),
            Event::End(end) => {
                builder.end(matches!(end, pulldown_cmark::TagEnd::HtmlBlock));
            }
            Event::Text(text) => builder.text(&text),
            Event::Code(code) => builder.code(&code),
            Event::Html(raw) | Event::InlineHtml(raw) => builder.html(&raw),
            Event::InlineMath(text) | Event::DisplayMath(text) | Event::FootnoteReference(text) => {
                builder.text(&text);
            }
            Event::SoftBreak => builder.text("\n"),
            Event::HardBreak => builder.leaf(element(MdTag::Break, Vec::new())),
            Event::Rule => builder.leaf(element(MdTag::Rule, Vec::new())),
            Event::TaskListMarker(checked) => builder.leaf(MdNode::Checkbox { checked }),
        }
    }
    builder.finish()
}

/// How many element and link levels the tree nests at its deepest point.
pub fn depth(nodes: &[MdNode]) -> usize {
    nodes
        .iter()
        .map(|node| match node {
            MdNode::Element { children, .. } | MdNode::Link { children, .. } => 1 + depth(children),
            MdNode::Text(_) | MdNode::Checkbox { .. } => 0,
        })
        .max()
        .unwrap_or(0)
}

/// Leptos elements for a list of nodes.
fn render_all(nodes: Vec<MdNode>) -> AnyView {
    nodes.into_iter().map(render).collect_view().into_any()
}

/// The Leptos element for one node, built in code; text is a text node.
fn render(node: MdNode) -> AnyView {
    match node {
        MdNode::Text(text) => text.into_any(),
        MdNode::Checkbox { checked } => view! {
            <input type="checkbox" class="md-task" disabled=true checked=checked aria-label="Done"/>
        }
        .into_any(),
        MdNode::Link { href, children } => view! {
            <a href=href target="_blank" rel="noopener noreferrer nofollow"
                referrerpolicy="no-referrer">{render_all(children)}</a>
        }
        .into_any(),
        MdNode::Element { tag, children } => {
            let inner = render_all(children);
            match tag {
                MdTag::Paragraph => view! { <p>{inner}</p> }.into_any(),
                MdTag::Heading(3) => view! { <h3>{inner}</h3> }.into_any(),
                MdTag::Heading(4) => view! { <h4>{inner}</h4> }.into_any(),
                MdTag::Heading(5) => view! { <h5>{inner}</h5> }.into_any(),
                MdTag::Heading(_) => view! { <h6>{inner}</h6> }.into_any(),
                MdTag::Emphasis => view! { <em>{inner}</em> }.into_any(),
                MdTag::Strong => view! { <strong>{inner}</strong> }.into_any(),
                MdTag::Strikethrough => view! { <del>{inner}</del> }.into_any(),
                MdTag::Code => view! { <code>{inner}</code> }.into_any(),
                MdTag::CodeBlock => view! { <pre><code>{inner}</code></pre> }.into_any(),
                MdTag::BlockQuote => view! { <blockquote>{inner}</blockquote> }.into_any(),
                MdTag::UnorderedList => view! { <ul>{inner}</ul> }.into_any(),
                MdTag::OrderedList(start) => {
                    view! { <ol start=start.to_string()>{inner}</ol> }.into_any()
                }
                MdTag::ListItem => view! { <li>{inner}</li> }.into_any(),
                MdTag::Rule => view! { <hr/> }.into_any(),
                MdTag::Break => view! { <br/> }.into_any(),
                MdTag::Table => view! {
                    <div class="md-table"><table>{inner}</table></div>
                }
                .into_any(),
                MdTag::TableHead => view! { <thead>{inner}</thead> }.into_any(),
                MdTag::TableBody => view! { <tbody>{inner}</tbody> }.into_any(),
                MdTag::TableRow => view! { <tr>{inner}</tr> }.into_any(),
                MdTag::TableHeaderCell => view! { <th>{inner}</th> }.into_any(),
                MdTag::TableCell => view! { <td>{inner}</td> }.into_any(),
            }
        }
    }
}

/// A rendered description: the tree of [`parse`] as Leptos elements (the caller
/// supplies the surrounding block).
#[component]
pub fn Markdown(
    /// The Markdown source.
    #[prop(into)]
    source: Signal<String>,
) -> impl IntoView {
    move || render_all(parse(&source.get()))
}

#[cfg(test)]
mod tests;
