//! Markdown rendering for the terminal.
//!
//! This module provides markdown rendering using pulldown-cmark for parsing
//! and converting to styled terminal output. It supports the full `CommonMark`
//! specification plus GitHub Flavored Markdown extensions.
//!
//! # Feature Flag
//!
//! This module requires the `markdown` feature to be enabled:
//!
//! ```toml
//! [dependencies]
//! rich_rust = { version = "0.1", features = ["markdown"] }
//! ```
//!
//! Or enable all optional features with:
//!
//! ```toml
//! rich_rust = { version = "0.1", features = ["full"] }
//! ```
//!
//! # Dependencies
//!
//! Enabling this feature adds the [`pulldown-cmark`](https://docs.rs/pulldown-cmark) crate
//! as a dependency for Markdown parsing.
//!
//! # Basic Usage
//!
//! ```rust,ignore
//! use rich_rust::renderables::markdown::Markdown;
//!
//! let md = Markdown::new("# Hello\n\nThis is **bold** and *italic*.");
//! let segments = md.render(80);
//! ```
//!
//! # Supported Markdown Features
//!
//! - **Headings**: Centered H1-H6 with a heavy frame around the document title
//! - **Emphasis**: *italic*, **bold**, ~~strikethrough~~
//! - **Code**: `inline code` and fenced code blocks
//! - **Lists**: Ordered (1. 2. 3.) and unordered (- * +)
//! - **Task lists**: GitHub-style `- [ ]` and `- [x]` with checkbox rendering
//! - **Links**: `[text](url)` with optional URL display
//! - **Blockquotes**: `> quoted text` and GitHub alerts such as `> [!WARNING]`
//!   with a labeled heading and colored gutter. Themes may set
//!   `markdown.alert.note`, `markdown.alert.tip`, `markdown.alert.important`,
//!   `markdown.alert.warning`, and `markdown.alert.caution`.
//! - **Tables**: GitHub Flavored Markdown tables with alignment
//! - **Horizontal rules**: `---` or `***`
//!
//! # Customizing Styles
//!
//! Printing through a console resolves named styles from its active theme,
//! including `markdown.paragraph`, `markdown.h1` through `markdown.h6`,
//! `markdown.h1.border`, `markdown.em`, `markdown.strong`, `markdown.link_url`,
//! and `markdown.item.bullet`. Table headers use `table.header`. Changing the
//! console theme also affects previously constructed Markdown documents.
//! Standalone rendering with `render(width)` uses the built-in standalone
//! palette. Explicit builder styles take precedence on either rendering path.
//!
//! ```rust,ignore
//! use rich_rust::renderables::markdown::Markdown;
//! use rich_rust::style::Style;
//!
//! let md = Markdown::new("# Custom Styled Heading")
//!     .h1_style(Style::new().bold().color_str("bright_magenta").unwrap())
//!     .h2_style(Style::new().bold().color_str("magenta").unwrap())
//!     .emphasis_style(Style::new().italic().color_str("yellow").unwrap())
//!     .strong_style(Style::new().bold().color_str("red").unwrap())
//!     .code_style(Style::new().bgcolor_str("bright_black").unwrap())
//!     .link_style(Style::new().underline().color_str("blue").unwrap())
//!     .quote_style(Style::new().italic().color_str("bright_black").unwrap());
//!
//! let segments = md.render(80);
//! ```
//!
//! # List Customization
//!
//! ```rust,ignore
//! use rich_rust::renderables::markdown::Markdown;
//!
//! let md = Markdown::new("- Item 1\n- Item 2")
//!     .bullet_char('→')  // Custom bullet character
//!     .list_indent(4);   // 4-space indent for nested lists
//! ```
//!
//! # Link Display
//!
//! ```rust,ignore
//! use rich_rust::renderables::markdown::Markdown;
//!
//! // Python Rich behavior:
//! // - `hyperlinks=true` (default): render the link text only, with an OSC8 hyperlink.
//! // - `hyperlinks=false`: render `text (url)` with a styled URL suffix (no OSC8).
//! let md = Markdown::new("[Click here](https://example.com)")
//!     .hyperlinks(true);
//! ```
//!
//! [`Markdown::from_path`] resolves relative links and images against the
//! source document for terminal hyperlinks and recorded exports. Use
//! [`Markdown::source_path`] to supply a filename for in-memory content.
//! Printed URL suffixes keep their original relative form.
//!
//! # Code Highlighting
//!
//! With the `syntax` feature, fenced blocks and inline code can use the same
//! syntax themes as `Syntax`. Inline highlighting is opt-in; its theme follows
//! the code-block theme unless an inline theme is selected explicitly.
//!
//! ```rust,ignore
//! let md = Markdown::new("Use `let count = 3;`:\n\n```rust\nlet count = 3;\n```")
//!     .code_theme("InspiredGitHub")
//!     .inline_code_lexer("rust")
//!     .inline_code_theme("base16-ocean.dark");
//! ```
//!
//! Custom syntect registries can be shared with `Syntax` through `syntax_set`,
//! `extra_syntax_set` and `theme_set`. They apply to both code blocks and inline
//! code, including code inside lists, blockquotes, and tables.
//!
//! Without `syntax`, lexer and theme-name settings retain ordinary styled code.
//! Unknown languages render as plain code; unknown themes use the built-in
//! default palette. Neither fallback discards the source text.
//!
//! # Known Limitations
//!
//! - **Images**: Rendered as an emoji and alt text, falling back to the filename.
//!   A linked image opens its enclosing link; a standalone image opens its source.
//! - **HTML**: Ignored by default. [`Markdown::html`] enables a text-oriented subset.
//! - **Footnotes**: References and definitions are numbered in first-reference order, with hanging indents
//! - **Task lists**: GitHub-style task lists (`- [ ]` / `- [x]`) render as checkboxes
//! - **Fenced code blocks**: Rendered as styled text unless the `syntax` feature is enabled
//!   and either a language hint or a code theme is supplied (then they render via `Syntax`).
//! - **Hyperlinks**: Use `.hyperlinks(false)` to disable OSC8 and show a URL suffix (Python Rich-compatible).

use crate::r#box::{HEAVY, SQUARE};
use crate::cells;
use crate::console::{Console, ConsoleOptions};
use crate::logging::native_file_uri;
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::{Column, Panel, Table};
use crate::segment::{Segment, adjust_line_length, line_length, split_lines};
use crate::style::{Style, StyleStack};
use crate::text::{JustifyMethod, Text};
use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag,
    TagEnd,
};
use unicase::UniCase;

#[cfg(feature = "syntax")]
use crate::renderables::{Syntax, syntax::Grammars};
#[cfg(feature = "syntax")]
use syntect::{highlighting::ThemeSet, parsing::SyntaxSet};

/// A markdown document that can be rendered to the terminal.
#[derive(Debug, Clone)]
pub struct Markdown {
    document: Arc<MarkdownDocument>,
    /// Kept outside the shared parse so different copies can have different origins.
    file_links: Option<Arc<FileLinks>>,
    /// Base style inherited by Markdown text.
    style: Style,
    /// Style for H1 headings.
    h1_style: Option<Style>,
    /// Style for H2 headings.
    h2_style: Option<Style>,
    /// Style for H3 headings.
    h3_style: Option<Style>,
    /// Style for H4-H6 headings.
    h4_style: Option<Style>,
    /// Style for emphasis (italic).
    emphasis_style: Option<Style>,
    /// Style for strong emphasis (bold).
    strong_style: Option<Style>,
    /// Style for inline code.
    code_style: Option<Style>,
    /// Explicit style applied over code-block token styles, when supplied.
    code_block_style: Option<Style>,
    /// Syntax theme for code blocks; None retains the default block rendering.
    code_theme: Option<String>,
    /// Optional language used to highlight inline code.
    #[cfg(feature = "syntax")]
    inline_code_lexer: Option<String>,
    /// Inline-code theme override; None follows the code-block theme.
    #[cfg(feature = "syntax")]
    inline_code_theme: Option<String>,
    /// Custom grammars shared by fenced blocks and inline code.
    #[cfg(feature = "syntax")]
    grammars: Grammars,
    /// Custom syntax themes shared by fenced blocks and inline code.
    #[cfg(feature = "syntax")]
    custom_theme_set: Option<Arc<ThemeSet>>,
    /// Style for links.
    link_style: Option<Style>,
    /// Style for blockquotes.
    quote_style: Option<Style>,
    /// Style for table headers.
    table_header_style: Option<Style>,
    /// Style for table borders.
    table_border_style: Style,
    /// Character for bullet points.
    bullet_char: char,
    /// Indent for nested lists.
    list_indent: usize,
    /// Whether to emit OSC8 hyperlinks for links and images.
    hyperlinks: bool,
    /// Whether to recognize bare web addresses and email in parsed text.
    autolinks: bool,
    /// Whether to render the text and simple formatting of embedded HTML.
    html: bool,
    /// Justification for paragraphs and prose inside lists and blockquotes.
    justify: JustifyMethod,
}

/// Parsed content is independent of the theme and viewport. Cloning or
/// resizing a Markdown renderable reuses the same immutable document.
#[derive(Debug)]
struct MarkdownDocument {
    source: String,
    events: Vec<Event<'static>>,
    footnotes: BTreeMap<String, usize>,
    /// Immediate item counts in list-opening order, shared across reflows.
    list_lengths: Vec<u64>,
    /// Optional normalized events share unchanged nodes with the original parse.
    autolink_events: OnceLock<Vec<AutolinkEvent>>,
    /// Sparse replacements indexed by position in the ordinary or autolinked view.
    html_events: [OnceLock<HtmlReplacements>; 2],
}

#[derive(Debug)]
enum AutolinkEvent {
    Original(usize),
    Generated(Event<'static>),
}

impl MarkdownDocument {
    fn parse(source: String) -> Self {
        let options = Options::ENABLE_GFM
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TABLES
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_TASKLISTS;
        let mut events = Vec::new();
        let mut footnotes = BTreeMap::new();
        let mut definitions = Vec::new();
        let mut list_lengths = Vec::new();
        let mut open_lists = Vec::new();
        for event in Parser::new_ext(&source, options) {
            let mut event = event.into_static();
            // Normalize parsed identities once, independently of viewport or theme.
            match &mut event {
                Event::FootnoteReference(label) | Event::Start(Tag::FootnoteDefinition(label)) => {
                    *label = UniCase::new(label.as_ref()).to_folded_case().into();
                }
                Event::Start(
                    Tag::Link {
                        link_type,
                        dest_url,
                        ..
                    }
                    | Tag::Image {
                        link_type,
                        dest_url,
                        ..
                    },
                ) => {
                    if let Some(target) =
                        encode_link_destination(dest_url, *link_type == LinkType::Email)
                    {
                        *dest_url = target.into();
                    }
                }
                _ => {}
            }
            match &event {
                Event::Start(Tag::List(_)) => {
                    open_lists.push(list_lengths.len());
                    list_lengths.push(0);
                }
                Event::Start(Tag::Item) => {
                    if let Some(&index) = open_lists.last() {
                        list_lengths[index] += 1;
                    }
                }
                Event::End(TagEnd::List(_)) => {
                    open_lists.pop();
                }
                Event::FootnoteReference(label) => {
                    let next = footnotes.len() + 1;
                    footnotes.entry(label.to_string()).or_insert(next);
                }
                Event::Start(Tag::FootnoteDefinition(label)) => definitions.push(label.to_string()),
                _ => {}
            }
            events.push(event);
        }
        // A definition may precede its first reference. Unreferenced notes
        // take the remaining numbers in definition order.
        for label in definitions {
            let next = footnotes.len() + 1;
            footnotes.entry(label).or_insert(next);
        }
        Self {
            source,
            events,
            footnotes,
            list_lengths,
            autolink_events: OnceLock::new(),
            html_events: Default::default(),
        }
    }

    fn source_events(&self, autolinks: bool) -> impl Iterator<Item = &Event<'static>> {
        self.events
            .iter()
            .take(if autolinks { 0 } else { self.events.len() })
            .chain(
                self.autolink_events
                    .get()
                    .into_iter()
                    .flatten()
                    .take(if autolinks { usize::MAX } else { 0 })
                    .map(|event| match event {
                        AutolinkEvent::Original(index) => &self.events[*index],
                        AutolinkEvent::Generated(event) => event,
                    }),
            )
    }

    fn events(&self, autolinks: bool, html: bool) -> impl Iterator<Item = &Event<'static>> {
        let replacements = html.then(|| {
            self.html_events[usize::from(autolinks)]
                .get_or_init(|| html_replacements(self.source_events(autolinks)))
        });
        self.source_events(autolinks)
            .enumerate()
            .flat_map(move |(index, event)| {
                replacements
                    .and_then(|nodes| nodes.get(&index))
                    .map_or_else(|| std::slice::from_ref(event), Vec::as_slice)
            })
    }
}

type HtmlReplacements = BTreeMap<usize, Vec<Event<'static>>>;

/// Keep the enclosing Markdown stack balanced even for malformed or crossing
/// HTML tags. A pair must begin and end in the same Markdown parent.
fn html_replacements<'a>(events: impl Iterator<Item = &'a Event<'static>>) -> HtmlReplacements {
    let mut changes = BTreeMap::new();
    let mut block = String::new();
    let mut open: Vec<(String, usize, usize)> = Vec::new();
    let mut depth = 0usize;
    let mut hidden: Option<(String, usize)> = None;
    for (index, event) in events.enumerate() {
        if let Some((name, level)) = &hidden {
            if matches!(event, Event::End(_)) && depth == *level {
                // An unclosed script ends at the parent's boundary. Never
                // suppress that parent's end event or a following paragraph.
                hidden = None;
            } else {
                match event {
                    Event::Start(_) => depth += 1,
                    Event::End(_) => depth -= 1,
                    Event::InlineHtml(tag)
                        if depth == *level
                            && html_tag(tag).is_some_and(|(end, closing)| {
                                end && closing.eq_ignore_ascii_case(name)
                            }) =>
                    {
                        hidden = None;
                    }
                    _ => {}
                }
                changes.insert(index, Vec::new());
                continue;
            }
        }
        match event {
            Event::Html(line) => block.push_str(line),
            Event::End(TagEnd::HtmlBlock) => {
                changes.insert(index, html_block(&block));
                block.clear();
                depth -= 1;
            }
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                while open.last().is_some_and(|(_, level, _)| *level == depth) {
                    open.pop();
                }
                depth -= 1;
            }
            Event::InlineHtml(tag) => {
                let Some((closing, name)) = html_tag(tag) else {
                    continue;
                };
                let name = name.to_ascii_lowercase();
                let kind = match name.as_str() {
                    "br" if !closing => {
                        changes.insert(index, vec![Event::HardBreak]);
                        continue;
                    }
                    "script" | "style" if !closing => {
                        hidden = Some((name, depth));
                        continue;
                    }
                    "b" | "strong" => Tag::Strong,
                    "i" | "em" => Tag::Emphasis,
                    "s" | "del" | "strike" => Tag::Strikethrough,
                    _ => continue,
                };
                if !closing {
                    if !tag.ends_with("/>") {
                        open.push((name, depth, index));
                    }
                } else if let Some((last, level, start)) = open.last()
                    && *level == depth
                    && *last == name
                {
                    changes.insert(index, vec![Event::End(kind.to_end())]);
                    changes.insert(*start, vec![Event::Start(kind)]);
                    open.pop();
                }
            }
            _ => {}
        }
    }
    changes
}

/// Pulldown has already recognized the complete tag, including any quoted
/// attributes. Only the name and direction matter for terminal output.
fn html_tag(tag: &str) -> Option<(bool, &str)> {
    if tag.starts_with("<!") || tag.starts_with("<?") {
        return None;
    }
    let closing = tag.starts_with("</");
    let name = tag[1 + usize::from(closing)..]
        .split([' ', '\t', '\r', '\n', '\x0c', '/', '>'])
        .next()
        .unwrap_or_default();
    Some((closing, name))
}

/// Raw blocks arrive one line at a time. Reuse the `CommonMark` inline HTML
/// tokenizer on a single paragraph so a quoted '>' or a multiline comment
/// cannot accidentally introduce text. Read ordinary text by its offsets:
/// links, asterisks and other Markdown inside a raw block stay literal.
fn html_block(block: &str) -> Vec<Event<'static>> {
    // A non-markup prefix forces inline parsing. Mask code spans, escape
    // delimiters and link syntax so they cannot hide an HTML tag from the
    // tokenizer. Every substitution keeps the source byte offsets intact.
    let input: String = std::iter::once('.')
        .chain(block.chars().map(|ch| match ch {
            '\r' | '\n' => ' ',
            '`' | '\\' | '[' | ']' => '.',
            _ => ch,
        }))
        .collect();
    let mut nodes = Vec::new();
    let mut start = 0;
    for (event, range) in Parser::new(&input).into_offset_iter() {
        if range.start == 0 {
            continue;
        }
        let original = range.start - 1..range.end - 1;
        let node = match event {
            Event::InlineHtml(tag) => Event::InlineHtml(tag.into_static()),
            Event::Text(decoded)
                if block[original.clone()].starts_with('&')
                    && block[original.clone()].ends_with(';') =>
            {
                Event::Text(decoded.into_static())
            }
            _ => continue,
        };
        if start < original.start {
            nodes.push(Event::Text(block[start..original.start].to_owned().into()));
        }
        start = original.end;
        nodes.push(node);
    }
    if start < block.len() {
        nodes.push(Event::Text(block[start..].to_owned().into()));
    }

    let mut changes = html_replacements(nodes.iter());
    let mut output = vec![Event::Start(Tag::Paragraph)];
    let mut pending_break = false;
    let mut has_text = false;
    for (index, event) in nodes.into_iter().enumerate() {
        if let Some(replacement) = changes.remove(&index) {
            output.extend(replacement);
        } else if let Event::InlineHtml(tag) = event {
            if let Some((_, name)) = html_tag(&tag)
                && matches!(
                    name.to_ascii_lowercase().as_str(),
                    "address"
                        | "article"
                        | "aside"
                        | "blockquote"
                        | "dd"
                        | "details"
                        | "div"
                        | "dl"
                        | "dt"
                        | "footer"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "header"
                        | "hr"
                        | "li"
                        | "main"
                        | "nav"
                        | "ol"
                        | "p"
                        | "pre"
                        | "section"
                        | "summary"
                        | "table"
                        | "td"
                        | "th"
                        | "tr"
                        | "ul"
                )
            {
                pending_break = has_text;
            }
        } else if let Event::Text(text) = event {
            let text = if pending_break || !has_text {
                text.trim_start()
            } else {
                &text
            };
            if text.is_empty() {
                continue;
            }
            if pending_break {
                output.push(Event::HardBreak);
                pending_break = false;
            }
            has_text = true;
            output.push(Event::Text(text.replace(['\r', '\n'], " ").into()));
        }
    }
    if !has_text {
        return Vec::new();
    }
    output.push(Event::End(TagEnd::Paragraph));
    output
}

/// Linkify text nodes after Markdown has resolved links, code and emphasis.
/// Preserve those structures rather than reparsing their rendered text, and
/// share large excluded nodes (especially fenced source) with the original.
fn autolink_events(events: &[Event<'static>]) -> Vec<AutolinkEvent> {
    let mut linked = Vec::new();
    let mut input = events.iter().enumerate().peekable();
    let mut excluded = 0usize;
    let mut previous = None;
    while let Some((index, event)) = input.next() {
        if let Event::Text(text) = event
            && excluded == 0
        {
            // Escapes and entities may split ordinary text into adjacent nodes.
            // Scan them together so a parser boundary cannot manufacture a URL
            // boundary or cut a destination in half.
            let mut text = std::borrow::Cow::Borrowed(text.as_ref());
            let mut last = index;
            while let Some((next, Event::Text(part))) = input.peek() {
                last = *next;
                text.to_mut().push_str(part);
                input.next();
            }
            let start = linked.len();
            append_autolink_text(&text, previous, &mut linked);
            if linked.len() == start {
                linked.extend((index..=last).map(AutolinkEvent::Original));
            }
            previous = text.chars().next_back().or(previous);
            continue;
        }
        match event {
            Event::Start(
                Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_) | Tag::HtmlBlock,
            ) => {
                excluded += 1;
            }
            Event::End(TagEnd::Link | TagEnd::Image | TagEnd::CodeBlock | TagEnd::HtmlBlock) => {
                excluded = excluded.saturating_sub(1);
                previous = Some(']');
            }
            Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough)
            | Event::End(TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough) => {
                previous = Some('*');
            }
            Event::Text(text) | Event::Code(text) | Event::InlineHtml(text) | Event::Html(text) => {
                previous = text.chars().next_back();
                if matches!(
                    event,
                    Event::Code(_) | Event::InlineHtml(_) | Event::Html(_)
                ) {
                    previous = Some(']');
                }
            }
            Event::SoftBreak | Event::HardBreak => previous = Some('\n'),
            _ => previous = None,
        }
        linked.push(AutolinkEvent::Original(index));
    }
    linked
}

/// Append generated events only when the run contains at least one link.
fn append_autolink_text(text: &str, mut previous: Option<char>, output: &mut Vec<AutolinkEvent>) {
    let mut offset = 0;
    let mut plain_start = 0;
    let mut domain = None;
    while offset < text.len() {
        let rest = &text[offset..];
        let c = rest.chars().next().expect("nonempty text suffix");
        let web_boundary = previous.is_none_or(|c| c.is_whitespace() || "*_~(".contains(c));
        let web = web_boundary
            .then(|| web_autolink(text, offset, &mut domain))
            .flatten();
        let email = || {
            previous
                .is_none_or(|c| !email_local_character(c) && c != '@')
                .then(|| email_autolink(rest))
                .flatten()
                .map(|len| (len, LinkType::Email, "mailto:"))
        };
        if let Some((len, link_type, prefix)) = web.or_else(email) {
            if plain_start < offset {
                output.push(AutolinkEvent::Generated(Event::Text(
                    text[plain_start..offset].to_owned().into(),
                )));
            }
            let label = &rest[..len];
            let destination = format!("{prefix}{label}");
            let destination = encode_link_destination(&destination, false).unwrap_or(destination);
            output.push(AutolinkEvent::Generated(Event::Start(Tag::Link {
                link_type,
                dest_url: destination.into(),
                title: "".into(),
                id: "".into(),
            })));
            output.push(AutolinkEvent::Generated(Event::Text(
                label.to_owned().into(),
            )));
            output.push(AutolinkEvent::Generated(Event::End(TagEnd::Link)));
            offset += len;
            plain_start = offset;
            previous = label.chars().next_back();
        } else {
            previous = Some(c);
            offset += c.len_utf8();
        }
    }
    if plain_start != 0 && plain_start < text.len() {
        output.push(AutolinkEvent::Generated(Event::Text(
            text[plain_start..].to_owned().into(),
        )));
    }
}

fn domain_character(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | '.')
}

fn email_local_character(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+')
}

fn valid_email_domain(domain: &str) -> bool {
    let mut labels = domain.rsplit('.');
    if labels.next().is_none_or(str::is_empty) {
        return false;
    }
    if labels.next().is_none_or(str::is_empty) {
        return false;
    }
    labels.all(|label| !label.is_empty())
}

/// A failed URL may contain another allowed prefix in the same domain run.
/// Cache its rightmost separators so validating each such suffix is constant
/// time instead of rescanning inputs such as `_www.` repeated many times.
#[derive(Clone, Copy)]
struct AutolinkDomain {
    start: usize,
    end: usize,
    content_end: usize,
    last_dot: Option<usize>,
    previous_dot: Option<usize>,
    last_empty: Option<usize>,
    last_underscore: Option<usize>,
    trailing_valid: bool,
}

impl AutolinkDomain {
    fn scan(text: &str, start: usize) -> Self {
        let end = start
            + text[start..]
                .char_indices()
                .find_map(|(index, c)| (!domain_character(c)).then_some(index))
                .unwrap_or(text.len() - start);
        let content_end = start + text[start..end].trim_end_matches(['.', '_']).len();
        let mut domain = Self {
            start,
            end,
            content_end,
            last_dot: None,
            previous_dot: None,
            last_empty: None,
            last_underscore: None,
            // A terminal '_' is punctuation only if no real path follows it.
            // Check this once per shared run, before any path-wide scan.
            trailing_valid: !text[content_end..end].contains('_')
                || autolink_punctuation_suffix(&text[end..]),
        };
        for (offset, byte) in text.as_bytes()[start..content_end].iter().enumerate() {
            let index = start + offset;
            match byte {
                b'.' => {
                    if domain.last_dot == index.checked_sub(1) {
                        domain.last_empty = Some(index);
                    }
                    domain.previous_dot = domain.last_dot;
                    domain.last_dot = Some(index);
                }
                b'_' => domain.last_underscore = Some(index),
                _ => {}
            }
        }
        domain
    }

    fn valid_from(self, text: &str, start: usize) -> bool {
        self.trailing_valid
            && start < self.content_end
            && text.as_bytes()[start] != b'.'
            && self.last_dot.is_some_and(|dot| dot > start)
            && self.last_empty.is_none_or(|empty| empty <= start)
            && self.last_underscore.is_none_or(|underscore| {
                underscore < start.max(self.previous_dot.map_or(self.start, |dot| dot + 1))
            })
    }
}

fn autolink_punctuation_suffix(mut suffix: &str) -> bool {
    while let Some(c) = suffix.chars().next() {
        if c.is_whitespace() || c.is_control() || c == '<' {
            return true;
        }
        if "?!.,:*_~)".contains(c) {
            suffix = &suffix[c.len_utf8()..];
        } else if let Some(entity) = suffix.strip_prefix('&') {
            let name_end = entity
                .bytes()
                .position(|byte| !byte.is_ascii_alphanumeric())
                .unwrap_or(entity.len());
            if name_end == 0 || entity.as_bytes().get(name_end) != Some(&b';') {
                return false;
            }
            suffix = &entity[name_end + 1..];
        } else {
            return false;
        }
    }
    true
}

fn web_autolink(
    text: &str,
    offset: usize,
    cached_domain: &mut Option<AutolinkDomain>,
) -> Option<(usize, LinkType, &'static str)> {
    let rest = &text[offset..];
    let (scheme_len, prefix) = if rest.starts_with("https://") {
        (8, "")
    } else if rest.starts_with("http://") {
        (7, "")
    } else if rest.starts_with("www.") {
        (0, "http://")
    } else {
        return None;
    };
    let host_start = offset + scheme_len;
    let domain = match *cached_domain {
        Some(domain) if domain.start <= host_start && host_start < domain.end => domain,
        _ => {
            let domain = AutolinkDomain::scan(text, host_start);
            *cached_domain = Some(domain);
            domain
        }
    };
    if !domain.valid_from(text, host_start) {
        return None;
    }
    // Invalid domains never scan the path. A successful candidate consumes
    // the complete path, so later candidates cannot repeatedly rescan it.
    let end = rest
        .char_indices()
        .find_map(|(index, c)| (c.is_whitespace() || c.is_control() || c == '<').then_some(index))
        .unwrap_or(rest.len());
    let candidate = trim_autolink_path(&rest[..end]);
    Some((candidate.len(), LinkType::Autolink, prefix))
}

fn trim_autolink_path(mut candidate: &str) -> &str {
    let mut excess_closing = candidate
        .bytes()
        .filter(|&b| b == b')')
        .count()
        .saturating_sub(candidate.bytes().filter(|&b| b == b'(').count());
    loop {
        let shortened = candidate.trim_end_matches(['?', '!', '.', ',', ':', '*', '_', '~']);
        if shortened.len() != candidate.len() {
            candidate = shortened;
        } else if excess_closing > 0 && candidate.ends_with(')') {
            candidate = &candidate[..candidate.len() - 1];
            excess_closing -= 1;
        } else if let Some(entity) = candidate.strip_suffix(';')
            && let Some((before, name)) = entity.rsplit_once('&')
            && !name.is_empty()
            && name.bytes().all(|byte| byte.is_ascii_alphanumeric())
        {
            candidate = before;
        } else {
            return candidate;
        }
    }
}

fn email_autolink(text: &str) -> Option<usize> {
    let local_end = text
        .char_indices()
        .find_map(|(index, c)| (!email_local_character(c)).then_some(index))?;
    if local_end == 0 || text.as_bytes()[local_end] != b'@' {
        return None;
    }
    let domain = &text[local_end + 1..];
    let end = domain
        .char_indices()
        .find_map(|(index, c)| {
            (!(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))).then_some(index)
        })
        .unwrap_or(domain.len());
    let domain = domain[..end].trim_end_matches('.');
    if domain.ends_with(['-', '_']) || !valid_email_domain(domain) {
        return None;
    }
    Some(local_end + 1 + domain.len())
}

/// Format Markdown destinations for OSC 8, printed suffixes and recorded exports.
/// Preserve URI delimiters and existing percent escapes. The parser supplies the
/// address of an email autolink without the scheme, separately from its label.
fn encode_link_destination(destination: &str, email: bool) -> Option<String> {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let bytes = destination.as_bytes();
    let mut output = email.then(|| String::from("mailto:"));
    for (index, &byte) in bytes.iter().enumerate() {
        if byte.is_ascii_alphanumeric()
            || b"-._~:/?#[]@!$&'()*+,;=".contains(&byte)
            || (byte == b'%'
                && bytes
                    .get(index + 1..index + 3)
                    .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit)))
        {
            if let Some(target) = &mut output {
                target.push(char::from(byte));
            }
            continue;
        }
        // The first encoded byte follows an ASCII-only prefix.
        let target = output.get_or_insert_with(|| destination[..index].to_owned());
        target.push('%');
        target.push(char::from(HEX[usize::from(byte >> 4)]));
        target.push(char::from(HEX[usize::from(byte & 15)]));
    }
    output
}

/// The source path is a native filename, while Markdown destinations are URI
/// references. Encode the former once and join the latter without interpreting
/// escaped slashes as path separators or double-encoding percent escapes.
#[derive(Debug)]
struct FileLinks {
    document: String,
    root_len: usize,
    directory_len: usize,
}

impl FileLinks {
    fn new(path: &Path) -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "expected a document path");
        if path.file_name().is_none() {
            return Err(invalid());
        }
        // Use the path as authored, including symlink names. Resolving links
        // must not require access to the destination or resolve a symlink.
        let mut normalized = PathBuf::new();
        for component in std::path::absolute(path)?.components() {
            if component == Component::ParentDir {
                normalized.pop();
            } else {
                normalized.push(component);
            }
        }
        // Keep the native root (including a Windows drive or UNC share) even
        // when resolving root-relative paths or excessive parent components.
        let mut root = normalized
            .ancestors()
            .last()
            .and_then(native_file_uri)
            .ok_or_else(invalid)?;
        if !root.ends_with('/') {
            root.push('/');
        }
        let document = native_file_uri(&normalized).ok_or_else(invalid)?;
        if !document.starts_with(&root) {
            return Err(invalid());
        }
        let directory_len = document.rfind('/').ok_or_else(invalid)? + 1;
        Ok(Self {
            document,
            root_len: root.len(),
            directory_len,
        })
    }

    fn resolve(&self, destination: &str) -> String {
        let has_scheme = destination.split_once(':').is_some_and(|(scheme, _)| {
            scheme
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
                && scheme
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
        });
        if destination.is_empty() || has_scheme || destination.starts_with("//") {
            return destination.to_owned();
        }
        let (path, suffix) =
            destination.split_at(destination.find(['?', '#']).unwrap_or(destination.len()));
        if path.is_empty() {
            return format!("{}{suffix}", self.document);
        }
        let start = if path.starts_with('/') {
            self.root_len
        } else {
            self.directory_len
        };
        let mut target = self.document[..start].to_owned();
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            match part {
                "" | "." => {}
                ".." => {
                    if target.len() > self.root_len {
                        target.pop();
                        target.truncate(target.rfind('/').map_or(self.root_len, |end| end + 1));
                    }
                }
                _ => {
                    target.push_str(part);
                    if parts.peek().is_some() {
                        target.push('/');
                    }
                }
            }
        }
        target.push_str(suffix);
        target
    }
}

impl Default for Markdown {
    fn default() -> Self {
        Self::new(String::new())
    }
}

impl Markdown {
    /// Parse a document once for reuse across console themes and viewport sizes.
    #[must_use]
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            document: Arc::new(MarkdownDocument::parse(source.into())),
            file_links: None,
            style: Style::default(),
            h1_style: None,
            h2_style: None,
            h3_style: None,
            h4_style: None,
            emphasis_style: None,
            strong_style: None,
            code_style: None,
            code_block_style: None,
            code_theme: None,
            #[cfg(feature = "syntax")]
            inline_code_lexer: None,
            #[cfg(feature = "syntax")]
            inline_code_theme: None,
            #[cfg(feature = "syntax")]
            grammars: Grammars::Bundled,
            #[cfg(feature = "syntax")]
            custom_theme_set: None,
            link_style: None,
            quote_style: None,
            table_header_style: None,
            table_border_style: Style::new().color_str("bright_black").unwrap_or_default(),
            bullet_char: '•',
            list_indent: 2,
            hyperlinks: true,
            autolinks: false,
            html: false,
            justify: JustifyMethod::Left,
        }
    }

    /// Read a UTF-8 Markdown file and use its path to resolve terminal hyperlinks.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read or its path cannot be
    /// represented as a file URI.
    pub fn from_path(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        Self::new(std::fs::read_to_string(&path)?).source_path(path)
    }

    /// Resolve relative hyperlinks and images against a document filename.
    ///
    /// This captures the absolute location now, without opening the document
    /// or any linked files. A fragment like `#usage` points at the document.
    /// Existing URI schemes and network references (`//host/path`) are preserved.
    /// [`Self::hyperlinks`] set to `false` keeps printed URLs relative.
    ///
    /// # Errors
    ///
    /// Returns an error if the path has no filename or cannot be made absolute
    /// and represented as a file URI.
    pub fn source_path(mut self, path: impl AsRef<Path>) -> io::Result<Self> {
        self.file_links = Some(Arc::new(FileLinks::new(path.as_ref())?));
        Ok(self)
    }

    fn link_target(&self, destination: &str) -> String {
        self.file_links.as_ref().map_or_else(
            || destination.to_owned(),
            |links| links.resolve(destination),
        )
    }

    /// Set an inherited style for the entire document, including code blocks,
    /// structural markers, borders, and line padding. Element and syntax-token
    /// styles take precedence, including disabled attributes, metadata, and
    /// local hyperlink destinations. Terminal controls remain unchanged.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set the style for H1 headings.
    #[must_use]
    pub fn h1_style(mut self, style: Style) -> Self {
        self.h1_style = Some(style);
        self
    }

    /// Set the style for H2 headings.
    #[must_use]
    pub fn h2_style(mut self, style: Style) -> Self {
        self.h2_style = Some(style);
        self
    }

    /// Set the style for H3 headings.
    #[must_use]
    pub fn h3_style(mut self, style: Style) -> Self {
        self.h3_style = Some(style);
        self
    }

    /// Set the style for H4-H6 headings.
    #[must_use]
    pub fn h4_style(mut self, style: Style) -> Self {
        self.h4_style = Some(style);
        self
    }

    /// Set the style for emphasis (italic).
    #[must_use]
    pub fn emphasis_style(mut self, style: Style) -> Self {
        self.emphasis_style = Some(style);
        self
    }

    /// Set the style for strong emphasis (bold).
    #[must_use]
    pub fn strong_style(mut self, style: Style) -> Self {
        self.strong_style = Some(style);
        self
    }

    /// Set the base style for inline code.
    ///
    /// When an inline lexer is selected, token colors take precedence over this
    /// style's foreground and background. Other attributes combine with token
    /// styles and surrounding emphasis or hyperlinks.
    #[must_use]
    pub fn code_style(mut self, style: Style) -> Self {
        self.code_style = Some(style);
        self
    }

    /// Set the style for code blocks, including syntax-highlighted blocks.
    ///
    /// Only explicitly specified attributes override the syntax theme. For
    /// example, an italic style retains the token colors, while a background
    /// color replaces the theme's background for both code and padding.
    #[must_use]
    pub fn code_block_style(mut self, style: Style) -> Self {
        self.code_block_style = Some(style);
        self
    }

    /// Select the syntax theme for code blocks and, by default, inline code.
    ///
    /// Requires the `syntax` feature to affect rendering. A configured theme
    /// also applies to unlabelled fenced and indented code blocks. Theme names
    /// are those accepted by `Syntax::theme`, including `InspiredGitHub` and
    /// `python-rich-default`; an unknown theme uses the built-in default.
    #[must_use]
    pub fn code_theme(mut self, theme: impl Into<String>) -> Self {
        self.code_theme = Some(theme.into());
        self
    }

    /// Share custom syntect grammars with code blocks and inline code.
    ///
    /// Definitions can be loaded with [`Syntax::load_syntaxes_from_folder`].
    /// Fenced language hints and [`Self::inline_code_lexer`] resolve against
    /// this set. Unknown languages render as plain code. Use
    /// [`Self::extra_syntax_set`] to keep the bundled languages available. Load
    /// definitions with `lines_include_newline = true` for multiline parsing.
    #[cfg(feature = "syntax")]
    #[must_use]
    pub fn syntax_set(mut self, syntax_set: Arc<SyntaxSet>) -> Self {
        self.grammars = Grammars::Isolated(syntax_set);
        self
    }

    /// Use local grammars for selected languages while retaining the bundled
    /// language catalog for other blocks and inline code in the same document.
    /// The last call to this method or [`Self::syntax_set`] selects the registry.
    /// See [`Syntax::extra_syntax_set`] for grammar loading and precedence.
    #[cfg(feature = "syntax")]
    #[must_use]
    pub fn extra_syntax_set(mut self, syntax_set: Arc<SyntaxSet>) -> Self {
        self.grammars = Grammars::Extended(syntax_set);
        self
    }

    /// Share custom syntect themes with code blocks and inline code.
    ///
    /// Themes can be loaded with [`Syntax::load_themes_from_folder`]. Select a
    /// registered theme with [`Self::code_theme`] or [`Self::inline_code_theme`].
    /// A registered name overrides the built-in theme with the same name;
    /// other built-in themes remain available. Cloning Markdown shares the
    /// registries without reloading them or reparsing the document.
    #[cfg(feature = "syntax")]
    #[must_use]
    pub fn theme_set(mut self, theme_set: Arc<ThemeSet>) -> Self {
        self.custom_theme_set = Some(theme_set);
        self
    }

    /// Enable syntax highlighting for inline code using the given language.
    ///
    /// Requires the `syntax` feature. Unknown languages fall back to plain
    /// code, retaining surrounding emphasis, hyperlinks, and source text.
    #[cfg(feature = "syntax")]
    #[must_use]
    pub fn inline_code_lexer(mut self, language: impl Into<String>) -> Self {
        self.inline_code_lexer = Some(language.into());
        self
    }

    /// Accept an inline lexer setting when syntax highlighting is disabled.
    ///
    /// Enable the `syntax` feature to highlight inline code.
    #[cfg(not(feature = "syntax"))]
    #[must_use]
    pub fn inline_code_lexer(self, _: impl Into<String>) -> Self {
        self
    }

    /// Select a theme for highlighted inline code independently of code blocks.
    ///
    /// Highlighting also requires [`Self::inline_code_lexer`] and the `syntax`
    /// feature. Without this override, inline code follows [`Self::code_theme`].
    #[cfg(feature = "syntax")]
    #[must_use]
    pub fn inline_code_theme(mut self, theme: impl Into<String>) -> Self {
        self.inline_code_theme = Some(theme.into());
        self
    }

    /// Accept an inline theme setting when syntax highlighting is disabled.
    ///
    /// Enable the `syntax` feature to highlight inline code.
    #[cfg(not(feature = "syntax"))]
    #[must_use]
    pub fn inline_code_theme(self, _: impl Into<String>) -> Self {
        self
    }

    /// Set the style for links.
    #[must_use]
    pub fn link_style(mut self, style: Style) -> Self {
        self.link_style = Some(style);
        self
    }

    /// Set the style for blockquotes.
    #[must_use]
    pub fn quote_style(mut self, style: Style) -> Self {
        self.quote_style = Some(style);
        self
    }

    /// Set the style for table headers.
    #[must_use]
    pub fn table_header_style(mut self, style: Style) -> Self {
        self.table_header_style = Some(style);
        self
    }

    /// Set the style for table borders.
    #[must_use]
    pub fn table_border_style(mut self, style: Style) -> Self {
        self.table_border_style = style;
        self
    }

    /// Set the bullet character for unordered lists.
    #[must_use]
    pub fn bullet_char(mut self, c: char) -> Self {
        self.bullet_char = c;
        self
    }

    /// Set the indent for nested lists.
    #[must_use]
    pub fn list_indent(mut self, indent: usize) -> Self {
        self.list_indent = indent;
        self
    }

    /// Enable or disable OSC8 hyperlinks.
    ///
    /// Matches Python Rich's `Markdown(..., hyperlinks=...)` behavior:
    /// - `true` (default): emit OSC8 hyperlinks and do not append ` (url)` for links.
    /// - `false`: do not emit OSC8; render `text (url)` for links.
    #[must_use]
    pub fn hyperlinks(mut self, enabled: bool) -> Self {
        self.hyperlinks = enabled;
        self
    }

    /// Recognize bare HTTP(S) URLs, `www.` addresses, and email in parsed text.
    ///
    /// Disabled by default to preserve Python Rich's Markdown behavior. The
    /// GFM-style domain, boundary and trailing-punctuation rules apply within
    /// text runs; existing Markdown links, image descriptions, code and HTML nodes
    /// are preserved. Emphasis and other parsed formatting keep their meaning.
    /// Escapes and entities have already been decoded; this is not a separate
    /// GFM inline parser. Email addresses use ASCII letters, digits, `.`, `-`,
    /// `_` and `+` (the plus sign is permitted only before `@`).
    /// Destinations use the same encoding, themes, measurement and `hyperlinks`
    /// setting as explicit links. Normalized events are cached on the shared
    /// document, so cloning, reflow and toggling this option do not reparse it.
    #[must_use]
    pub fn autolinks(mut self, enabled: bool) -> Self {
        if enabled {
            self.document
                .autolink_events
                .get_or_init(|| autolink_events(&self.document.events));
        }
        self.autolinks = enabled;
        self
    }

    /// Show readable text from embedded HTML. Disabled by default.
    ///
    /// This recognizes block boundaries, `<br>`, and balanced bold, italic and
    /// strike tags. Attributes, comments, script and style bodies are ignored.
    /// Markdown inside raw blocks stays literal. Block boundaries start new lines,
    /// and ordinary source line endings within a block become spaces. Formatting
    /// that crosses Markdown parents is discarded. Unclosed script or style tags
    /// hide the rest of the current Markdown parent or raw block. Malformed tags
    /// may remain visible. This is a terminal presentation option, not a browser
    /// HTML parser or a sanitizer for untrusted data.
    ///
    /// ```
    /// use rich_rust::renderables::Markdown;
    ///
    /// let md = Markdown::new("<div>Pass<br><strong>42 tests</strong></div>").html(true);
    /// let text: String = md.render(0).iter().map(|s| s.text.as_ref()).collect();
    /// assert_eq!(text, "Pass\n42 tests");
    /// ```
    #[must_use]
    pub fn html(mut self, enabled: bool) -> Self {
        self.html = enabled;
        self
    }

    /// Set paragraph justification, including prose in lists and blockquotes.
    ///
    /// Full justification expands spaces only on nonfinal wrapped lines.
    /// Headings, code blocks, and table cells keep their own layout rules.
    /// A width of zero retains natural, unaligned output.
    ///
    /// ```
    /// use rich_rust::renderables::Markdown;
    /// use rich_rust::text::JustifyMethod;
    ///
    /// let markdown = Markdown::new("A paragraph with justified text.")
    ///     .justify(JustifyMethod::Full);
    /// # let _ = markdown.render(20);
    /// ```
    #[must_use]
    pub fn justify(mut self, justify: JustifyMethod) -> Self {
        self.justify = justify;
        self
    }

    /// Render with the standalone palette. Printing through a console uses
    /// its active theme. Explicit style builders take precedence in both cases.
    #[must_use]
    pub fn render(&self, max_width: usize) -> Vec<Segment<'_>> {
        self.render_with_theme(max_width, None, usize::MAX)
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn render_with_theme(
        &self,
        max_width: usize,
        console: Option<&Console>,
        max_height: usize,
    ) -> Vec<Segment<'_>> {
        let resolve = |name: &str, explicit: Option<&Style>, fallback: &str| {
            explicit
                .cloned()
                .or_else(|| console.and_then(|console| console.try_get_style(name).ok()))
                .unwrap_or_else(|| Style::parse(fallback).expect("valid built-in Markdown style"))
        };
        let quote_style = resolve(
            "markdown.block_quote",
            self.quote_style.as_ref(),
            "italic bright_black",
        );
        let link_style = resolve(
            "markdown.link_url",
            self.link_style.as_ref(),
            "underline blue",
        );
        let mut segments = Vec::new();
        let tab_size = markdown_tab_size(console);
        let mut style_stack = StyleStack::new(self.style.clone());
        let mut list_lengths = self.document.list_lengths.iter();
        let mut list_stack = Vec::new();
        let list_indent = if max_width == 0 {
            self.list_indent
        } else {
            self.list_indent.min(max_width.saturating_sub(1))
        };
        let mut containers: Vec<MarkdownContainer> = Vec::new();
        let mut in_code_block = false;
        let mut code_block_text = String::new();
        let mut code_block_language = String::new();
        let mut code_block_use_syntax = false;
        let mut code_block_style_pushed = false;
        let mut current_link_url = None;
        let mut images = Vec::new();
        let mut prose_start = None;
        let mut heading_start = None;
        let mut separate_next_block = false;
        let mut remaining_rows = max_height;
        let mut counted_segments = 0;

        // Table state
        let mut table: Option<Table<'static>> = None;
        let mut table_rows_left = 0;
        let mut omitted_row_widths: Vec<Measurement> = Vec::new();
        let mut table_alignments: &[Alignment] = &[];
        let mut current_row: Vec<Text> = Vec::new();
        let mut cell_start = 0;

        let combined_style = |stack: &StyleStack| -> Option<Style> {
            (!stack.current().is_null()).then(|| stack.current().clone())
        };

        macro_rules! ensure_prefix {
            ($segs:expr) => {
                if table.is_none() && heading_start.is_none() {
                    ensure_container_prefix(&mut $segs, &mut containers, max_width);
                }
            };
        }

        for event in self.document.events(self.autolinks, self.html) {
            let inline = !in_code_block
                && heading_start.is_none()
                && table.is_none()
                && is_prose_event(event);
            let starts_inline_run = inline && prose_start.is_none();
            if starts_inline_run {
                ensure_prefix!(segments);
                prose_start = Some(segments.len());
            } else if !inline
                && let Some(start) = prose_start.take()
                && wrap_prose(
                    &mut segments,
                    start,
                    max_width,
                    &container_prefix(&containers, false),
                    self.justify,
                    tab_size,
                    remaining_rows,
                )
            {
                break;
            }
            // Paragraphs, lists, tables, and fences each terminate differently.
            // Let their parent own the space between blocks. A document inserts
            // a blank row except after a rule; nested blocks share a gutter and
            // simply begin on the next physical line.
            let starts_block = matches!(
                event,
                Event::Rule
                    | Event::Start(
                        Tag::Paragraph
                            | Tag::Heading { .. }
                            | Tag::CodeBlock(_)
                            | Tag::BlockQuote(_)
                            | Tag::List(_)
                            | Tag::Table(_)
                            | Tag::FootnoteDefinition(_)
                    )
            );
            if starts_block {
                if matches!(event, Event::Start(Tag::List(_)))
                    && containers
                        .last()
                        .is_some_and(MarkdownContainer::marker_pending)
                {
                    ensure_prefix!(segments);
                }
                finish_line(&mut segments);
                if containers.is_empty() {
                    if separate_next_block && !segments.is_empty() {
                        segments.push(Segment::line());
                    }
                    separate_next_block = !matches!(event, Event::Rule);
                }
            }
            if max_height != usize::MAX
                && (starts_block || starts_inline_run || matches!(event, Event::Start(Tag::Item)))
            {
                // Up to this boundary all rows have their final geometry.
                // Inline runs and table cells may still resize or remove their
                // temporary segments during other events. Starting another
                // inline run also accounts for hard breaks inside a paragraph.
                for segment in &segments[counted_segments..] {
                    remaining_rows =
                        remaining_rows.saturating_sub(segment.text.matches('\n').count());
                    if remaining_rows == 0 {
                        break;
                    }
                }
                if remaining_rows == 0 {
                    break;
                }
                counted_segments = segments.len();
            }
            match event {
                Event::Start(tag) => {
                    match tag {
                        Tag::FootnoteDefinition(label) => {
                            // Use an item container to retain a hanging indent for
                            // long definitions and preserve inline formatting.
                            let number = self.document.footnotes[label.as_ref()];
                            containers.push(MarkdownContainer::Item {
                                marker: format!("[{number}] "),
                                marker_style: None,
                                marker_pending: true,
                            });
                        }
                        Tag::Heading { level, .. } => {
                            heading_start = Some(segments.len());
                            let style = match level {
                                HeadingLevel::H1 => resolve(
                                    "markdown.h1",
                                    self.h1_style.as_ref(),
                                    "bold underline bright_cyan",
                                ),
                                HeadingLevel::H2 => {
                                    resolve("markdown.h2", self.h2_style.as_ref(), "bold cyan")
                                }
                                HeadingLevel::H3 => {
                                    resolve("markdown.h3", self.h3_style.as_ref(), "bold blue")
                                }
                                HeadingLevel::H4 => resolve(
                                    "markdown.h4",
                                    self.h4_style.as_ref(),
                                    "bold bright_blue",
                                ),
                                HeadingLevel::H5 => resolve(
                                    "markdown.h5",
                                    self.h4_style.as_ref(),
                                    "bold bright_blue",
                                ),
                                HeadingLevel::H6 => resolve(
                                    "markdown.h6",
                                    self.h4_style.as_ref(),
                                    "bold bright_blue",
                                ),
                            };
                            style_stack.push(style);
                        }
                        Tag::Paragraph => {
                            style_stack.push(resolve("markdown.paragraph", None, "none"));
                        }
                        Tag::Emphasis => {
                            style_stack.push(resolve(
                                "markdown.em",
                                self.emphasis_style.as_ref(),
                                "italic",
                            ));
                        }
                        Tag::Strong => {
                            style_stack.push(resolve(
                                "markdown.strong",
                                self.strong_style.as_ref(),
                                "bold",
                            ));
                        }
                        Tag::Strikethrough => {
                            style_stack.push(resolve("markdown.s", None, "strike"));
                        }
                        Tag::CodeBlock(kind) => {
                            in_code_block = true;
                            code_block_text.clear();
                            code_block_language.clear();
                            code_block_style_pushed = false;

                            // If this is a fenced code block with a language info string, and the
                            // `syntax` feature is enabled, render through `Syntax` for parity with
                            // Python Rich Markdown.
                            if let CodeBlockKind::Fenced(info) = kind {
                                fence_language(info).clone_into(&mut code_block_language);
                            }
                            code_block_use_syntax = cfg!(feature = "syntax")
                                && (!code_block_language.is_empty() || self.code_theme.is_some());

                            if !code_block_use_syntax {
                                style_stack.push(resolve(
                                    "markdown.code_block",
                                    self.code_block_style.as_ref(),
                                    "white on bright_black",
                                ));
                                code_block_style_pushed = true;
                            }
                        }
                        Tag::Link { dest_url, .. } if images.is_empty() => {
                            current_link_url = Some(dest_url.as_ref());
                            if self.hyperlinks {
                                style_stack
                                    .push(link_style.clone().link(self.link_target(dest_url)));
                            } else {
                                style_stack.push(resolve("markdown.link", None, "bright_blue"));
                            }
                        }
                        Tag::Image { dest_url, .. } => {
                            ensure_prefix!(segments);
                            if images.is_empty() {
                                segments.push(Segment::new("🌆 ", None));
                            }
                            // A linked badge opens its enclosing page. Nested markup
                            // contributes alt text without replacing that destination.
                            let push_link = self.hyperlinks
                                && images.is_empty()
                                && current_link_url.is_none()
                                && !dest_url.is_empty();
                            if push_link {
                                style_stack.push(Style::new().link(self.link_target(dest_url)));
                            }
                            images.push((segments.len(), dest_url, push_link));
                        }
                        Tag::BlockQuote(kind) => {
                            if let Some(kind) = kind {
                                let (title, theme_name, fallback) = alert_heading(*kind);
                                let accent = style_stack
                                    .current()
                                    .combine(&resolve(theme_name, None, fallback));
                                containers.push(MarkdownContainer::Quote(accent.clone()));
                                ensure_prefix!(segments);
                                let start = segments.len();
                                segments.push(Segment::styled(title, accent));
                                if wrap_prose(
                                    &mut segments,
                                    start,
                                    max_width,
                                    &container_prefix(&containers, false),
                                    JustifyMethod::Left,
                                    tab_size,
                                    remaining_rows,
                                ) {
                                    break;
                                }
                                finish_line(&mut segments);
                                // The accent belongs to the heading and gutter. Preserve
                                // the surrounding document's styles on the alert body.
                                style_stack.push(self.quote_style.clone().unwrap_or_default());
                            } else {
                                containers.push(MarkdownContainer::Quote(quote_style.clone()));
                                style_stack.push(quote_style.clone());
                            }
                        }
                        Tag::List(start_num) => {
                            let count = *list_lengths.next().expect("one count per parsed list");
                            list_stack.push(list_numbering(*start_num, count));
                        }
                        Tag::Item => {
                            style_stack.push(resolve("markdown.item", None, "none"));
                            if let Some(numbering) = list_stack.last_mut() {
                                let (marker, style_name) = if let Some((number, digits)) = numbering
                                {
                                    let width = list_indent.saturating_add(*digits);
                                    let marker = format!("{number:>width$}. ");
                                    *number = number.saturating_add(1);
                                    (marker, "markdown.item.number")
                                } else {
                                    (
                                        format!("{:list_indent$}{} ", "", self.bullet_char),
                                        "markdown.item.bullet",
                                    )
                                };
                                containers.push(MarkdownContainer::Item {
                                    marker,
                                    marker_style: console
                                        .and_then(|console| console.try_get_style(style_name).ok()),
                                    marker_pending: true,
                                });
                            }
                        }
                        Tag::Table(alignments) => {
                            // Every body row needs at least one display row. Rows past
                            // this conservative bound can influence widths, never pixels.
                            table_rows_left = remaining_rows;
                            omitted_row_widths.clear();
                            table = Some(
                                Table::new()
                                    .box_style(&SQUARE)
                                    .border_style(self.table_border_style.clone())
                                    .header_style(resolve(
                                        "table.header",
                                        self.table_header_style.as_ref(),
                                        "bold bright_white",
                                    )),
                            );
                            table_alignments = alignments;
                        }
                        Tag::TableCell => {
                            // Inline events use the same rendering path as prose. Capture
                            // their segments up to the matching end tag, preserving styles.
                            cell_start = segments.len();
                        }
                        _ => {}
                    }
                }
                Event::End(tag_end) => {
                    match tag_end {
                        TagEnd::FootnoteDefinition => {
                            if containers
                                .last()
                                .is_some_and(MarkdownContainer::marker_pending)
                            {
                                ensure_prefix!(segments);
                            }
                            finish_line(&mut segments);
                            containers.pop();
                        }
                        TagEnd::Heading(level) => {
                            style_stack.pop();
                            if let Some(start) = heading_start.take() {
                                let heading = segments.split_off(start);
                                let width = container_content_width(max_width, &containers);
                                append_container_block(
                                    &mut segments,
                                    render_heading(heading, *level, width, console, remaining_rows),
                                    &mut containers,
                                    max_width,
                                );
                            }
                        }
                        TagEnd::Paragraph
                        | TagEnd::Emphasis
                        | TagEnd::Strong
                        | TagEnd::Strikethrough => {
                            style_stack.pop();
                        }
                        TagEnd::CodeBlock => {
                            in_code_block = false;
                            let content_width = container_content_width(max_width, &containers);

                            if code_block_use_syntax {
                                #[cfg(feature = "syntax")]
                                {
                                    let lang = if code_block_language.is_empty() {
                                        String::from("text")
                                    } else {
                                        std::mem::take(&mut code_block_language)
                                    };

                                    // Containers own their gutters; code owns its padding.
                                    // Python Rich 13.9.4 wraps before reserving that padding,
                                    // which can crop source characters. Reserve it first so
                                    // top-level and nested blocks retain the complete source.
                                    let horizontal_padding =
                                        code_block_horizontal_padding(content_width);
                                    let wrap_width = if content_width == 0 {
                                        0
                                    } else {
                                        content_width - horizontal_padding * 2
                                    };
                                    let code = if code_block_text.is_empty() {
                                        "\n"
                                    } else {
                                        code_block_text.as_str()
                                    };
                                    let syntax = self
                                        .code_syntax(code, &lang)
                                        .word_wrap(Some(wrap_width))
                                        .padding(1, horizontal_padding);

                                    // Console rendering resolves an unknown lexer to plain text
                                    // and an unknown theme to the built-in palette independently.
                                    let mut syntax_segments = syntax
                                        .render_for_console_with_height(
                                            content_width,
                                            remaining_rows,
                                        );
                                    if let Some(style) = &self.code_block_style {
                                        for segment in &mut syntax_segments {
                                            if !segment.is_control() {
                                                segment.style =
                                                    Some(segment.style.as_ref().map_or_else(
                                                        || style.clone(),
                                                        |base| base.combine(style),
                                                    ));
                                            }
                                        }
                                    }

                                    append_container_block(
                                        &mut segments,
                                        syntax_segments,
                                        &mut containers,
                                        max_width,
                                    );
                                }
                                #[cfg(not(feature = "syntax"))]
                                {
                                    // Unreachable due to `code_block_use_syntax` gating above.
                                }
                            } else {
                                let current_style = combined_style(&style_stack);
                                append_container_block(
                                    &mut segments,
                                    render_plain_code_block(
                                        &code_block_text,
                                        current_style,
                                        content_width,
                                        remaining_rows,
                                    ),
                                    &mut containers,
                                    max_width,
                                );
                                if code_block_style_pushed {
                                    style_stack.pop();
                                }
                                code_block_language.clear();
                            }
                        }
                        TagEnd::Link if images.is_empty() => {
                            style_stack.pop();
                            if let Some(url) = current_link_url.take()
                                && !self.hyperlinks
                                && !url.is_empty()
                            {
                                let outer_style = combined_style(&style_stack);
                                segments.push(Segment::new(" (", outer_style.clone()));
                                segments.push(Segment::new(
                                    url,
                                    Some(style_stack.current().combine(&link_style)),
                                ));
                                segments.push(Segment::new(")", outer_style));
                            }
                        }
                        TagEnd::Image => {
                            if let Some((start, destination, pushed)) = images.pop() {
                                if start == segments.len()
                                    && let Some(filename) = image_filename(destination)
                                {
                                    segments.push(Segment::new(
                                        filename.to_owned(),
                                        combined_style(&style_stack),
                                    ));
                                }
                                if pushed {
                                    style_stack.pop();
                                }
                            }
                        }
                        TagEnd::BlockQuote(_) => {
                            containers.pop();
                            style_stack.pop();
                        }
                        TagEnd::List(_) => {
                            list_stack.pop();
                        }
                        TagEnd::Item => {
                            style_stack.pop();
                            if containers
                                .last()
                                .is_some_and(MarkdownContainer::marker_pending)
                            {
                                ensure_prefix!(segments);
                            }
                            finish_line(&mut segments);
                            containers.pop();
                        }
                        TagEnd::Table => {
                            if let Some(table) = table.take() {
                                // render(0) requests natural, unpadded Markdown output.
                                let content_width = container_content_width(max_width, &containers);
                                let width = if content_width == 0 {
                                    usize::MAX
                                } else {
                                    content_width
                                };
                                append_container_block(
                                    &mut segments,
                                    table.render_prefix(
                                        console,
                                        width,
                                        (remaining_rows != usize::MAX).then_some(remaining_rows),
                                        &omitted_row_widths,
                                    ),
                                    &mut containers,
                                    max_width,
                                );
                            }
                        }
                        TagEnd::TableHead => {
                            if let Some(table) = &mut table {
                                for (header, alignment) in
                                    current_row.drain(..).zip(table_alignments)
                                {
                                    let justify = match alignment {
                                        Alignment::Center => JustifyMethod::Center,
                                        Alignment::Right => JustifyMethod::Right,
                                        Alignment::Left | Alignment::None => JustifyMethod::Left,
                                    };
                                    table.add_column(Column::new(header).justify(justify));
                                }
                            }
                        }
                        TagEnd::TableRow => {
                            if let Some(table) = &mut table {
                                if table_rows_left == 0 {
                                    omitted_row_widths
                                        .resize(table_alignments.len(), Measurement::zero());
                                    for (width, cell) in
                                        omitted_row_widths.iter_mut().zip(current_row.drain(..))
                                    {
                                        *width = width.union(&cell.natural_measurement());
                                    }
                                } else {
                                    table.add_row_cells(current_row.drain(..));
                                    table_rows_left -= 1;
                                }
                            }
                        }
                        TagEnd::TableCell => {
                            let mut cell = take_styled_text(&mut segments, cell_start);
                            cell.tab_size = tab_size;
                            // Table measures tab stops without expanding them and
                            // materializes spaces only after allocating this cell.
                            // Keep that lazy path for headers and hidden rows too.
                            current_row.push(cell);
                        }
                        _ => {}
                    }
                }
                Event::FootnoteReference(label) => {
                    ensure_prefix!(segments);
                    let number = self.document.footnotes[label.as_ref()];
                    let style = style_stack.current().combine(&link_style);
                    segments.push(Segment::new(format!("[{number}]"), Some(style)));
                }
                Event::Text(text) => {
                    if in_code_block {
                        code_block_text.push_str(text);
                    } else {
                        ensure_prefix!(segments);
                        segments.push(Segment::new(text.as_ref(), combined_style(&style_stack)));
                    }
                }
                Event::Code(code) => {
                    ensure_prefix!(segments);
                    segments.extend(self.render_inline_code(
                        code,
                        style_stack.current().combine(&resolve(
                            "markdown.code",
                            self.code_style.as_ref(),
                            "bright_magenta on bright_black",
                        )),
                        table.is_none(),
                    ));
                }
                Event::SoftBreak => {
                    segments.push(Segment::new(" ", combined_style(&style_stack)));
                }
                Event::HardBreak => {
                    if table.is_some() && !self.html {
                        segments.push(Segment::new(" ", None));
                    } else {
                        segments.push(Segment::new("\n", None));
                    }
                }
                Event::Rule => {
                    let rule_width = if max_width > 0 {
                        container_content_width(max_width, &containers)
                    } else {
                        40
                    };
                    let rule_width = rule_width.max(1);
                    ensure_prefix!(segments);
                    segments.push(Segment::new(
                        "─".repeat(rule_width),
                        Some(resolve("markdown.hr", None, "bright_black")),
                    ));
                    segments.push(Segment::new("\n", None));
                }
                Event::TaskListMarker(checked) => {
                    // Render checkbox for task list items
                    // This event comes right after Start(Tag::Item), so the bullet is already rendered
                    let checkbox = if *checked { "☑ " } else { "☐ " };
                    let style = if *checked {
                        Style::new().color_str("green").unwrap_or_default()
                    } else {
                        Style::new().color_str("bright_black").unwrap_or_default()
                    };
                    ensure_prefix!(segments);
                    segments.push(Segment::new(checkbox.to_string(), Some(style)));
                }
                _ => {}
            }
        }

        let mut segments = if max_width > 0 {
            pad_segments_to_width(segments, max_width)
        } else {
            segments
        };
        // Child renderers and final padding create segments outside the inline
        // style stack. Apply the document base beneath their own styles too.
        // Empty defaults keep the existing segment stream without extra work.
        if !self.style.is_null() && self.style != Style::default() {
            for segment in &mut segments {
                if !segment.is_control() {
                    segment.style = Some(match &segment.style {
                        Some(style) => self.style.combine(style),
                        None => self.style.clone(),
                    });
                }
            }
        }
        segments
    }

    #[cfg(feature = "syntax")]
    fn code_syntax(&self, code: &str, language: &str) -> Syntax {
        let mut syntax = Syntax::new(code, language).with_grammars(self.grammars.clone());
        if let Some(theme_set) = &self.custom_theme_set {
            syntax = syntax.theme_set(Arc::clone(theme_set));
        }
        if let Some(theme) = &self.code_theme {
            syntax = syntax.theme(theme);
        }
        syntax
    }

    fn render_inline_code(&self, code: &str, style: Style, padded: bool) -> Vec<Segment<'static>> {
        #[cfg(feature = "syntax")]
        if let Some(language) = &self.inline_code_lexer {
            let mut syntax = self.code_syntax(code, language);
            if let Some(theme) = &self.inline_code_theme {
                syntax = syntax.theme(theme);
            }
            // Code-span newlines are normalized to spaces by the Markdown
            // parser. Render at natural width, without a block's padding or
            // gutter; prose and table cells own subsequent wrapping.
            let mut highlighted = syntax.render_for_console(0);
            for segment in &mut highlighted {
                segment.style = Some(
                    segment
                        .style
                        .as_ref()
                        .map_or_else(|| style.clone(), |token| style.combine(token)),
                );
            }
            if padded {
                let left_style = highlighted
                    .first()
                    .and_then(|segment| segment.style.clone())
                    .unwrap_or_else(|| style.clone());
                let right_style = highlighted
                    .last()
                    .and_then(|segment| segment.style.clone())
                    .unwrap_or(style);
                highlighted.insert(0, Segment::styled(" ", left_style));
                highlighted.push(Segment::styled(" ", right_style));
            }
            return highlighted;
        }

        let label = if padded {
            format!(" {code} ")
        } else {
            code.to_string()
        };
        vec![Segment::styled(label, style)]
    }

    /// Get the source markdown text.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.document.source
    }
}

impl RichMeasure for Markdown {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        if options.max_width == 0 {
            return Measurement::zero();
        }

        // Measure parsed, visible content rather than Markdown source or a
        // speculative render. Styling and syntax parsing cannot change these
        // widths, and natural measurement is independent of the height limit.
        let mut measured = MarkdownMeasurement::new(markdown_tab_size(Some(console)));
        let list_indent = self.list_indent.min(options.max_width.saturating_sub(1));
        let mut list_lengths = self.document.list_lengths.iter();
        let mut lists = Vec::new();
        let mut images = Vec::new();
        let mut link = None;
        let mut code = None;
        let mut code_uses_syntax = false;
        let mut table: Option<Table<'static>> = None;
        let mut table_widths = Vec::new();
        let mut table_column = 0;

        for event in self.document.events(self.autolinks, self.html) {
            if !is_prose_event(event)
                && !matches!(event, Event::HardBreak)
                && code.is_none()
                && table.is_none()
            {
                measured.finish_text(console, options);
            }
            match event {
                Event::Start(Tag::Heading { level, .. }) => measured.heading = Some(*level),
                Event::End(TagEnd::Heading(_)) => measured.heading = None,
                Event::Start(Tag::BlockQuote(kind)) => {
                    measured.gutters.push(2);
                    if let Some(kind) = kind {
                        measured.text.append(alert_heading(*kind).0);
                        measured.finish_text(console, options);
                    }
                }
                Event::Start(Tag::List(first)) => {
                    let count = *list_lengths.next().expect("one count per parsed list");
                    lists.push(list_numbering(*first, count));
                }
                Event::End(TagEnd::List(_)) => {
                    lists.pop();
                }
                Event::Start(Tag::Item) => {
                    if let Some(numbering) = lists.last() {
                        let width = numbering.map_or_else(
                            || {
                                list_indent
                                    .saturating_add(cells::get_character_cell_size(
                                        self.bullet_char,
                                    ))
                                    .saturating_add(1)
                            },
                            |(_, digits)| list_indent.saturating_add(digits).saturating_add(2),
                        );
                        measured.gutters.push(width);
                        // Even an empty list item displays its marker.
                        measured.include(Measurement::zero(), options);
                    }
                }
                Event::Start(Tag::FootnoteDefinition(label)) => {
                    let number = self.document.footnotes[label.as_ref()];
                    measured
                        .gutters
                        .push(number.to_string().len().saturating_add(3));
                    measured.include(Measurement::zero(), options);
                }
                Event::End(TagEnd::Item | TagEnd::FootnoteDefinition | TagEnd::BlockQuote(_)) => {
                    measured.gutters.pop();
                }
                Event::Start(Tag::CodeBlock(kind)) => {
                    code = Some(String::new());
                    code_uses_syntax = cfg!(feature = "syntax")
                        && (self.code_theme.is_some()
                            || matches!(kind, CodeBlockKind::Fenced(info) if !fence_language(info).is_empty()));
                }
                Event::End(TagEnd::CodeBlock) => {
                    if let Some(code) = code.take() {
                        let width = measured.content_width(options);
                        let natural = code_natural_width(
                            code,
                            code_uses_syntax,
                            console,
                            &options.update_width(width),
                        );
                        let padding = code_block_horizontal_padding(width);
                        let maximum = natural.saturating_add(padding * 2).max(if padding == 0 {
                            1
                        } else {
                            4
                        });
                        // Code folds within the allocation, as Syntax does;
                        // its preferred width retains normal block padding.
                        measured.include(Measurement::new(0, maximum), options);
                    }
                }
                Event::Start(Tag::Table(alignments)) => {
                    table = Some(
                        Table::new()
                            .box_style(&SQUARE)
                            .with_columns((0..alignments.len()).map(|_| Column::default())),
                    );
                    table_widths.clear();
                    table_widths.resize(alignments.len(), Measurement::zero());
                    table_column = 0;
                }
                Event::End(TagEnd::TableCell) => {
                    // Every row contributes its natural width, including rows
                    // hidden by the viewport. Keep only column bounds and the
                    // active cell, rather than reconstructing the whole table.
                    let child_options = options.update_width(measured.content_width(options));
                    let cell = measured.take_text().rich_measure(console, &child_options);
                    if let Some(column) = table_widths.get_mut(table_column) {
                        *column = column.union(&cell);
                    }
                    table_column += 1;
                }
                Event::End(TagEnd::TableHead | TagEnd::TableRow) => table_column = 0,
                Event::End(TagEnd::Table) => {
                    if let Some(table) = table.take() {
                        let child_options = options.update_width(measured.content_width(options));
                        measured.include(
                            table.measure_with_column_widths(
                                console,
                                &child_options,
                                &table_widths,
                            ),
                            options,
                        );
                    }
                }
                Event::Start(Tag::Link { dest_url, .. }) if images.is_empty() => {
                    link = Some(dest_url.as_ref());
                }
                Event::End(TagEnd::Link) if images.is_empty() => {
                    if let Some(destination) = link.take()
                        && !self.hyperlinks
                        && !destination.is_empty()
                    {
                        measured.text.append(" (");
                        measured.text.append(destination);
                        measured.text.append(")");
                    }
                }
                Event::Start(Tag::Image { dest_url, .. }) => {
                    if images.is_empty() {
                        measured.text.append("🌆 ");
                    }
                    images.push((measured.text.len(), dest_url));
                }
                Event::End(TagEnd::Image) => {
                    if let Some((start, destination)) = images.pop()
                        && start == measured.text.len()
                        && let Some(filename) = image_filename(destination)
                    {
                        measured.text.append(filename);
                    }
                }
                Event::Text(text) => {
                    if let Some(code) = &mut code {
                        code.push_str(text);
                    } else {
                        measured.text.append(text);
                    }
                }
                Event::Code(code) => {
                    let padded = table.is_none();
                    if padded {
                        measured.text.append(" ");
                    }
                    #[cfg(feature = "syntax")]
                    if self.inline_code_lexer.is_some() {
                        // CommonMark has already converted code-span line
                        // endings to spaces. Syntax removes a leading BOM and
                        // expands tabs at its own four-cell stops before prose
                        // joins the highlighted code with surrounding text.
                        let code =
                            Text::new(code.strip_prefix('\u{feff}').unwrap_or(code)).expand_tabs(4);
                        measured.text.append(code.plain());
                    } else {
                        measured.text.append(code);
                    }
                    #[cfg(not(feature = "syntax"))]
                    measured.text.append(code);
                    if padded {
                        measured.text.append(" ");
                    }
                }
                Event::SoftBreak => measured.text.append(" "),
                Event::HardBreak => measured.text.append(if table.is_some() && !self.html {
                    " "
                } else {
                    "\n"
                }),
                Event::FootnoteReference(label) => {
                    measured
                        .text
                        .append(&format!("[{}]", self.document.footnotes[label.as_ref()]));
                }
                Event::TaskListMarker(checked) => {
                    measured.text.append(if *checked { "☑ " } else { "☐ " });
                }
                Event::Rule => {
                    measured.include(
                        Measurement::new(1, measured.content_width(options)),
                        options,
                    );
                }
                _ => {}
            }
        }
        measured.finish_text(console, options);
        measured.total.with_maximum(options.max_width)
    }
}

/// Geometry shared by all inline kinds: formatting boundaries do not split
/// words, and the console's tab stops reset at the content gutter.
struct MarkdownMeasurement {
    text: Text,
    gutters: Vec<usize>,
    heading: Option<HeadingLevel>,
    total: Measurement,
}

impl MarkdownMeasurement {
    fn new(tab_size: usize) -> Self {
        let mut text = Text::new("");
        text.tab_size = tab_size;
        Self {
            text,
            gutters: Vec::new(),
            heading: None,
            total: Measurement::zero(),
        }
    }

    fn gutter_width(&self) -> usize {
        self.gutters
            .iter()
            .fold(0usize, |sum, width| sum.saturating_add(*width))
    }

    fn content_width(&self, options: &ConsoleOptions) -> usize {
        content_width_after_gutter(options.max_width, self.gutter_width())
    }

    fn include(&mut self, content: Measurement, options: &ConsoleOptions) {
        let gutter = self.gutter_width().min(options.max_width.saturating_sub(1));
        self.total = self
            .total
            .union(&content.add(gutter).with_maximum(options.max_width));
    }

    fn take_text(&mut self) -> Text {
        let text = std::mem::take(&mut self.text);
        self.text.tab_size = text.tab_size;
        text
    }

    fn finish_text(&mut self, console: &Console, options: &ConsoleOptions) {
        if self.text.is_empty() && self.heading.is_none() {
            return;
        }
        let text = self.take_text();
        let mut content = text.rich_measure(console, options);
        if self
            .heading
            .is_some_and(|level| heading_frame_width(level, self.content_width(options)) > 0)
        {
            content = content.add(4);
            // Keep H1's frame when a short title fits: below six cells the
            // render path intentionally switches to an unframed heading.
            content.maximum = content.maximum.max(6);
        }
        self.include(content, options);
    }
}

fn alert_heading(kind: BlockQuoteKind) -> (&'static str, &'static str, &'static str) {
    match kind {
        BlockQuoteKind::Note => ("Note", "markdown.alert.note", "bold blue"),
        BlockQuoteKind::Tip => ("Tip", "markdown.alert.tip", "bold green"),
        BlockQuoteKind::Important => ("Important", "markdown.alert.important", "bold magenta"),
        BlockQuoteKind::Warning => ("Warning", "markdown.alert.warning", "bold yellow"),
        BlockQuoteKind::Caution => ("Caution", "markdown.alert.caution", "bold red"),
    }
}

fn fence_language(info: &str) -> &str {
    info.split_whitespace().next().unwrap_or("")
}

fn list_numbering(first: Option<u64>, count: u64) -> Option<(u64, usize)> {
    first.map(|first| {
        let last = first.saturating_add(count.saturating_sub(1));
        (first, last.to_string().len())
    })
}

fn image_filename(destination: &str) -> Option<&str> {
    destination
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|filename| !filename.is_empty())
}

fn code_natural_width(
    code: String,
    use_syntax: bool,
    console: &Console,
    options: &ConsoleOptions,
) -> usize {
    #[cfg(feature = "syntax")]
    if use_syntax {
        // Syntax measurement normalizes physical source lines without lexing.
        return Syntax::new(code, "text")
            .rich_measure(console, options)
            .maximum;
    }
    #[cfg(not(feature = "syntax"))]
    let _ = (use_syntax, console, options);
    let mut text = Text::new(code);
    text.tab_size = 4;
    text.natural_width()
}

/// Prefixes follow the nesting order in the document. A quote inside a list
/// therefore has a different gutter from a list inside a quote.
enum MarkdownContainer {
    Quote(Style),
    Item {
        marker: String,
        marker_style: Option<Style>,
        marker_pending: bool,
    },
}

impl MarkdownContainer {
    const fn marker_pending(&self) -> bool {
        matches!(
            self,
            Self::Item {
                marker_pending: true,
                ..
            }
        )
    }

    fn width(&self) -> usize {
        match self {
            Self::Quote(_) => 2,
            Self::Item { marker, .. } => cells::cell_len(marker),
        }
    }
}

fn container_content_width(width: usize, containers: &[MarkdownContainer]) -> usize {
    let gutter = containers.iter().fold(0usize, |sum, container| {
        sum.saturating_add(container.width())
    });
    content_width_after_gutter(width, gutter)
}

fn content_width_after_gutter(width: usize, gutter: usize) -> usize {
    if width == 0 {
        0
    } else {
        width.saturating_sub(gutter).max(1)
    }
}

fn container_prefix(
    containers: &[MarkdownContainer],
    include_markers: bool,
) -> Vec<Segment<'static>> {
    containers
        .iter()
        .map(|container| match container {
            MarkdownContainer::Quote(style) => Segment::styled("│ ", style.clone()),
            MarkdownContainer::Item {
                marker,
                marker_pending,
                marker_style,
                ..
            } => Segment::new(
                if include_markers && *marker_pending {
                    marker.clone()
                } else {
                    " ".repeat(cells::cell_len(marker))
                },
                marker_style.clone(),
            ),
        })
        .collect()
}

fn at_line_start(segments: &[Segment<'_>]) -> bool {
    segments
        .iter()
        .rev()
        .find(|segment| !segment.text.is_empty())
        .is_none_or(|segment| segment.text.ends_with('\n'))
}

fn finish_line(segments: &mut Vec<Segment<'_>>) {
    if !at_line_start(segments) {
        segments.push(Segment::line());
    }
}

fn ensure_container_prefix(
    segments: &mut Vec<Segment<'_>>,
    containers: &mut [MarkdownContainer],
    width: usize,
) {
    if !at_line_start(segments) {
        return;
    }
    let mut prefix = container_prefix(containers, true);
    if width > 0 {
        // Always leave a cell for content on terminals narrower than the gutter.
        prefix = adjust_line_length(prefix, width.saturating_sub(1), None, false);
    }
    segments.extend(prefix);
    for container in containers {
        if let MarkdownContainer::Item { marker_pending, .. } = container {
            *marker_pending = false;
        }
    }
}

fn append_container_block<'a>(
    segments: &mut Vec<Segment<'a>>,
    block: Vec<Segment<'a>>,
    containers: &mut [MarkdownContainer],
    width: usize,
) {
    if containers.is_empty() {
        segments.extend(block);
        return;
    }
    let content_width = container_content_width(width, containers);
    let lines = split_lines(block.into_iter());
    let last = lines.len().saturating_sub(1);
    for (index, mut line) in lines.into_iter().enumerate() {
        // split_lines keeps an empty final line for a trailing newline. Its
        // prefix belongs to the next block and must not be emitted twice.
        if index == last && line.is_empty() {
            break;
        }
        ensure_container_prefix(segments, containers, width);
        if width > 0 {
            line = adjust_line_length(line, content_width, None, false);
        }
        segments.extend(line);
        if index < last {
            segments.push(Segment::line());
        }
    }
}

fn heading_frame_width(level: HeadingLevel, width: usize) -> usize {
    // A frame needs two borders, two padding cells, and room for a wide
    // character. On smaller viewports keep the heading text readable.
    if level == HeadingLevel::H1 && (width == 0 || width >= 6) {
        4
    } else {
        0
    }
}

fn render_heading<'a>(
    mut heading: Vec<Segment<'a>>,
    level: HeadingLevel,
    width: usize,
    console: Option<&Console>,
    max_height: usize,
) -> Vec<Segment<'a>> {
    let tab_size = markdown_tab_size(console);
    if width == 0 {
        // Natural rendering needs the complete title width to size its frame.
        // Allocated headings can leave tabs for width-aware prose layout.
        expand_prose_tabs(&mut heading, 0, tab_size);
    }
    let frame_width = heading_frame_width(level, width);
    let framed = frame_width > 0;
    let inner_width = if width == 0 {
        line_length(&heading).max(1)
    } else {
        width - frame_width
    };
    let content_height = if max_height == usize::MAX {
        usize::MAX
    } else {
        // The top frame row and H2's leading blank precede the heading text.
        // A clipped H1 must not reserve a bottom frame within the visible body.
        max_height.saturating_sub(usize::from(framed || level == HeadingLevel::H2))
    };
    wrap_prose(
        &mut heading,
        0,
        inner_width,
        &[],
        JustifyMethod::Center,
        tab_size,
        content_height,
    );
    let mut block = if framed {
        let mut panel = Panel::new(split_lines(heading.into_iter()))
            .box_style(&HEAVY)
            .safe_box(console.is_some_and(Console::safe_box));
        if let Some(style) =
            console.and_then(|console| console.try_get_style("markdown.h1.border").ok())
        {
            panel = panel.border_style(style);
        }
        let mut block = panel.render(inner_width + frame_width);
        // Markdown owns the separator before the following block.
        block.pop();
        block
    } else {
        if level == HeadingLevel::H2 {
            heading.insert(0, Segment::line());
        }
        heading
    };
    if max_height != usize::MAX {
        let clipped_at_newline = block
            .iter()
            .map(|segment| segment.text.matches('\n').count())
            .sum::<usize>()
            >= max_height;
        block = super::truncate_rendered_height(block, max_height);
        // Keep the row terminator until Markdown accounts for this block's
        // height, including an H2's empty leading row. The Renderable adapter
        // removes the final visible newline after that row has been padded.
        if clipped_at_newline {
            block.push(Segment::line());
        } else {
            finish_line(&mut block);
        }
    }
    block
}

fn code_block_horizontal_padding(width: usize) -> usize {
    if width == 0 {
        1
    } else {
        // Keep room for a wide character whenever the viewport can display it.
        width.saturating_sub(2).min(2) / 2
    }
}

fn render_plain_code_block(
    code: &str,
    style: Option<Style>,
    width: usize,
    max_height: usize,
) -> Vec<Segment<'static>> {
    let horizontal_padding = code_block_horizontal_padding(width);
    let content_width = width.saturating_sub(horizontal_padding * 2);
    let mut result = vec![
        Segment::new(" ".repeat(width), style.clone()),
        Segment::line(),
    ];
    let mut rows_left = max_height - 1;
    if rows_left == 0 {
        return result;
    }

    for source_line in code.lines().chain(code.is_empty().then_some("")) {
        // Code uses four-cell tab stops, matching Syntax and Python Rich.
        // Expand before measuring so tabs cannot escape a nested allocation.
        let text = Text::new(source_line).expand_tabs(4);
        let mut remaining = text.plain();
        loop {
            // Advance a UTF-8 tail rather than slicing Text by character index:
            // rescanning from the original line for every row is quadratic.
            let (part, rest) = if width == 0 {
                (remaining, "")
            } else {
                cells::chop_cells(remaining, content_width)
            };
            let content = if part.is_empty() && !rest.is_empty() {
                // A two-cell scalar cannot fit a one-cell viewport. Keep its
                // combining marks on the replacement cell and consume both.
                let first_bytes = rest.chars().next().map_or(0, char::len_utf8);
                let (combining, tail) = cells::chop_cells(&rest[first_bytes..], 0);
                remaining = tail;
                format!(" {combining}")
            } else {
                remaining = rest;
                part.to_owned()
            };
            result.push(Segment::new(" ".repeat(horizontal_padding), style.clone()));
            let content = vec![Segment::new(content, style.clone())];
            if width == 0 {
                result.extend(content);
            } else {
                result.extend(adjust_line_length(
                    content,
                    content_width,
                    style.clone(),
                    true,
                ));
            }
            result.push(Segment::new(" ".repeat(horizontal_padding), style.clone()));
            result.push(Segment::line());
            rows_left -= 1;
            if rows_left == 0 {
                return result;
            }
            if remaining.is_empty() {
                break;
            }
        }
    }
    result.push(Segment::new(" ".repeat(width), style));
    result.push(Segment::line());
    result
}

/// Inline tokens form one word-wrapping unit, even when a word changes style midway.
fn is_prose_event(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::Text(_)
            | Event::Code(_)
            | Event::SoftBreak
            | Event::InlineHtml(_)
            | Event::FootnoteReference(_)
            | Event::TaskListMarker(_)
            | Event::Start(
                Tag::Emphasis
                    | Tag::Strong
                    | Tag::Strikethrough
                    | Tag::Link { .. }
                    | Tag::Image { .. }
            )
            | Event::End(
                TagEnd::Emphasis
                    | TagEnd::Strong
                    | TagEnd::Strikethrough
                    | TagEnd::Link
                    | TagEnd::Image
            )
    )
}

fn take_styled_text(segments: &mut Vec<Segment<'_>>, start: usize) -> Text {
    let mut text = Text::new("");
    for segment in segments.drain(start..) {
        if let Some(style) = segment.style {
            text.append_styled(&segment.text, style);
        } else {
            text.append(&segment.text);
        }
    }
    text
}

fn markdown_tab_size(console: Option<&Console>) -> usize {
    // Rich's Text console renderer treats zero as the default tab stop.
    match console.map(Console::tab_size) {
        None | Some(0) => 8,
        Some(size) => size,
    }
}

/// Expand a whole inline run so tab stops cross style and hyperlink boundaries.
fn expand_prose_tabs(segments: &mut Vec<Segment<'_>>, start: usize, tab_size: usize) {
    if tab_size == 0
        || !segments[start..]
            .iter()
            .any(|segment| segment.text.contains('\t'))
    {
        return;
    }
    let text = take_styled_text(segments, start).expand_tabs(tab_size);
    let expanded: Vec<Segment<'static>> = text
        .render("")
        .into_iter()
        .map(Segment::into_owned)
        .collect();
    segments.extend(expanded);
}

/// Check the short-line path without allocating a tab's expanded spaces or
/// measuring the rest of a paragraph after it already exceeds the allocation.
fn prose_fits_width(segments: &[Segment<'_>], width: usize, tab_size: usize) -> bool {
    let mut total_width = 0usize;
    let mut column = 0usize;
    for segment in segments.iter().filter(|segment| !segment.is_control()) {
        for character in segment.text.chars() {
            // Character references can insert literal newlines into one text
            // event without a HardBreak. Let Text layout count them.
            if character == '\n' {
                return false;
            }
            let size = if character == '\t' && tab_size > 0 {
                tab_size - column % tab_size
            } else {
                cells::get_character_cell_size(character)
            };
            total_width = total_width.saturating_add(size);
            if total_width > width {
                return false;
            }
            column = column.saturating_add(size);
        }
    }
    true
}

/// Reflow one inline run, returning whether it continues below the viewport.
fn wrap_prose(
    segments: &mut Vec<Segment<'_>>,
    start: usize,
    width: usize,
    prefix: &[Segment<'_>],
    justify: JustifyMethod,
    tab_size: usize,
    max_height: usize,
) -> bool {
    if max_height == 0 {
        segments.truncate(start);
        return true;
    }
    if width == 0 {
        // Natural-width output retains all spaces. With an allocated width,
        // Text can skip discarded tab runs even for ordinary scrolling output.
        expand_prose_tabs(segments, start, tab_size);
        return false;
    }
    let gutter_width = line_length(prefix);
    let content_width = width.saturating_sub(gutter_width).max(1);
    if matches!(justify, JustifyMethod::Default | JustifyMethod::Left)
        && gutter_width < width
        && prose_fits_width(&segments[start..], content_width, tab_size)
    {
        // This run fits one visible row. Expansion is bounded by its allocation
        // and retains the existing short-line segment boundaries and styles.
        expand_prose_tabs(segments, start, tab_size);
        return false;
    }

    let mut text = take_styled_text(segments, start);
    text.justify = justify;
    text.tab_size = tab_size;
    let mut lines = if max_height == usize::MAX {
        text.wrap(content_width)
    } else {
        // Text keeps logical-final-line information for full justification.
        // One extra row tells the event loop when the viewport ends inside a
        // paragraph, without rendering that paragraph's hidden suffix.
        text.wrap_visible(
            content_width,
            max_height.saturating_add(1),
            justify,
            text.overflow,
            text.no_wrap,
        )
    };
    let truncated = lines.len() > max_height;
    lines.truncate(max_height);
    let gutter_limit = width - content_width;
    for (index, mut line) in lines.into_iter().enumerate() {
        if index > 0 {
            segments.push(Segment::line());
            segments.extend(adjust_line_length(
                prefix.iter().cloned().map(Segment::into_owned).collect(),
                gutter_limit,
                None,
                false,
            ));
        }
        if matches!(justify, JustifyMethod::Center | JustifyMethod::Right) {
            // Break whitespace belongs to wrapping, not to the visible word
            // being aligned. Retain leading content and its style spans.
            let end = line.plain().trim_end().chars().count();
            line = line.slice(0, end);
            line.pad(content_width, justify);
        }
        let rendered = line
            .render("")
            .into_iter()
            .map(Segment::into_owned)
            .collect();
        segments.extend(adjust_line_length(rendered, content_width, None, false));
    }
    if truncated {
        // A visible empty final row still needs a terminator so padding does
        // not mistake it for the cursor position after the preceding row.
        segments.push(Segment::line());
    }
    truncated
}

fn pad_segments_to_width(segments: Vec<Segment<'_>>, width: usize) -> Vec<Segment<'_>> {
    let mut padded = Vec::new();
    let mut line_width = 0usize;

    for segment in segments {
        if segment.is_control() {
            padded.push(segment);
            continue;
        }

        let style = segment.style.clone();
        let text = segment.text;
        let text_ref = text.as_ref();
        let mut start = 0usize;

        for (idx, ch) in text_ref.char_indices() {
            if ch == '\n' {
                let part = &text_ref[start..idx];
                if !part.is_empty() {
                    padded.push(Segment::new(part.to_string(), style.clone()));
                    line_width += cells::cell_len(part);
                }
                if line_width < width {
                    padded.push(Segment::new(" ".repeat(width - line_width), None));
                }
                padded.push(Segment::line());
                line_width = 0;
                start = idx + 1;
            }
        }

        let tail = &text_ref[start..];
        if !tail.is_empty() {
            padded.push(Segment::new(tail.to_string(), style));
            line_width += cells::cell_len(tail);
        }
    }

    if line_width > 0 {
        if line_width < width {
            padded.push(Segment::new(" ".repeat(width - line_width), None));
        }
        padded.push(Segment::line());
    }

    padded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Attributes;

    #[test]
    fn test_markdown_new() {
        let md = Markdown::new("# Hello");
        assert_eq!(md.source(), "# Hello");
    }

    #[test]
    fn html_blocks_preserve_readable_text_and_leave_the_default_parse_intact() {
        let source = "<details>\n<summary title='a > b'><B>Results &amp; status</B></summary>\n<div>**literal**<br/>[label](link) 界</div>\n</details>";
        let original = Markdown::new(source);
        let md = original.clone().html(true);
        assert_eq!(md.source(), source);
        assert_eq!(original.render(0), Vec::<Segment<'_>>::new());
        assert_eq!(md.clone().html(false).render(0), original.render(0));
        let rendered = md.render(0);
        let text: String = rendered.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "Results & status\n**literal**\n[label](link) 界");
        let bold: String = rendered
            .iter()
            .filter(|s| {
                s.style
                    .as_ref()
                    .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
            })
            .map(|s| s.text.as_ref())
            .collect();
        assert_eq!(bold, "Results & status");
        assert!(
            rendered
                .iter()
                .all(|s| s.style.as_ref().is_none_or(|style| style.link.is_none()))
        );
        let console = Console::builder().width(80).build();
        assert_eq!(md.rich_measure(&console, &console.options()).maximum, 16);
    }

    #[test]
    fn html_inline_styles_compose_with_markdown_and_do_not_escape_their_parent() {
        let md = Markdown::new("[<strong>*bold*</strong><BR />next](page) <del>gone</del> after\n\n*<b>unclosed* still plain\n\nfinal").html(true);
        let rendered = md.render(0);
        let text: String = rendered.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(
            text,
            "bold\nnext gone after\n\nunclosed still plain\n\nfinal"
        );
        let style = |label: &str| {
            rendered
                .iter()
                .find(|s| s.text == label)
                .unwrap()
                .style
                .as_ref()
        };
        let bold = style("bold").unwrap();
        assert!(
            bold.attributes
                .contains(Attributes::BOLD | Attributes::ITALIC)
        );
        assert_eq!(bold.link.as_deref(), Some("page"));
        assert_eq!(style("next").unwrap().link.as_deref(), Some("page"));
        assert!(
            style("gone")
                .unwrap()
                .attributes
                .contains(Attributes::STRIKE)
        );
        assert!(
            !style("unclosed")
                .unwrap()
                .attributes
                .contains(Attributes::BOLD)
        );
        assert_eq!(
            style("final"),
            Markdown::new("final").render(0)[0].style.as_ref()
        );
    }

    #[test]
    fn html_hidden_text_does_not_leak_into_autolinks_or_affect_following_paragraphs() {
        let source = "<div>yes<!--\n not this --> <style>.off {display: none}</style><script>f('never')</script>works</div>\n\nwww.valid.test <script>www.hidden.test **code**</script>end";
        let original = Markdown::new(source);
        for autolinks in [false, true, false] {
            let md = original.clone().html(true).autolinks(autolinks);
            let rendered = md.render(0);
            let text: String = rendered.iter().map(|s| s.text.as_ref()).collect();
            assert_eq!(text, "yes works\n\nwww.valid.test end");
            let targets: Vec<_> = rendered
                .iter()
                .filter_map(|s| s.style.as_ref()?.link.as_deref())
                .collect();
            assert_eq!(
                targets,
                if autolinks {
                    vec!["http://www.valid.test"]
                } else {
                    vec![]
                }
            );
            assert_eq!(
                md.clone().html(false).render(0),
                original.clone().autolinks(autolinks).render(0)
            );
        }
        for hidden in [
            "<!-- comment -->",
            "<script>no</script>",
            "<style>no</style>",
        ] {
            let md = Markdown::new(hidden).html(true);
            assert_eq!(md.render(12), Vec::<Segment<'_>>::new());
        }
    }

    #[test]
    fn html_raw_block_markdown_delimiters_cannot_hide_tags_or_linkify_the_body() {
        let source = "<div>`<script>hidden</script>` [text](<style>hidden</style>) \\<i>ok</i> www.raw.test</div>";
        let md = Markdown::new(source).autolinks(true).html(true);
        let output = md.render(0);
        let text: String = output.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "`` [text]() \\ok www.raw.test");
        assert!(
            output
                .iter()
                .all(|s| s.style.as_ref().is_none_or(|style| style.link.is_none()))
        );
        assert!(output.iter().any(|s| {
            s.text == "ok"
                && s.style
                    .as_ref()
                    .is_some_and(|style| style.attributes.contains(Attributes::ITALIC))
        }));
    }

    #[test]
    fn html_malformed_tags_stop_at_markdown_parent_boundaries() {
        for source in [
            "- <b>one\n- two</b>",
            "| A | B |\n| - | - |\n| <b>one | two</b> |",
            "*<b>one* two</b>",
        ] {
            let md = Markdown::new(source).html(true);
            let full = md.render(36);
            for word in ["one", "two"] {
                let segment = full.iter().find(|s| s.text.contains(word)).unwrap();
                assert!(
                    segment
                        .style
                        .as_ref()
                        .is_none_or(|style| !style.attributes.contains(Attributes::BOLD)),
                    "{source:?} {word:?}"
                );
            }
        }
        let md = Markdown::new("visible<script>secret\n\nnext").html(true);
        let text: String = md.render(0).iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "visible\n\nnext");
    }

    #[test]
    fn html_breaks_reflow_inside_gutters_and_table_cells_with_bounded_height() {
        use crate::renderables::{Renderable, truncate_rendered_height};

        let console = Console::builder().width(20).build();
        let md = Markdown::new(
            "> - [one<br>two](link)\n\n| Name | N |\n| --- | --- |\n| 界<br/>next | x |",
        )
        .html(true);
        let full = Renderable::render(&md, &console, &console.options());
        let text: String = full.iter().map(|s| s.text.as_ref()).collect();
        let rows: Vec<_> = text.lines().map(str::trim_end).collect();
        assert_eq!(&rows[..2], ["│   • one", "│     two"]);
        assert!(rows.contains(&"│ 界   │ x │"), "{text:?}");
        assert!(rows.contains(&"│ next │   │"), "{text:?}");
        for height in 1..=rows.len() {
            let bounded =
                Renderable::render(&md, &console, &console.options().update_height(height));
            assert_eq!(bounded, truncate_rendered_height(full.clone(), height));
        }
    }

    #[test]
    fn document_block_separators_follow_python_rich() {
        // Plain output from Rich 13.9.4 at twelve columns. Only right-hand
        // padding is omitted so empty rows, including code padding, stay visible.
        for (source, expected) in [
            ("---", vec!["────────────"]),
            ("---\n\n---", vec!["────────────", "────────────"]),
            (
                "first\n\n---\n\nsecond",
                vec!["first", "", "────────────", "second"],
            ),
            (
                "first\n\n### h\n\nafter",
                vec!["first", "", "     h", "", "after"],
            ),
            (
                "before\n\n```\nx\n```\n\nafter",
                vec!["before", "", "", " x", "", "", "after"],
            ),
        ] {
            let md = Markdown::new(source);
            let output: String = md.render(12).iter().map(|s| s.text.as_ref()).collect();
            let rows: Vec<_> = output.lines().map(str::trim_end).collect();
            assert_eq!(rows, expected, "{source:?}");
        }
    }

    #[test]
    fn nested_blocks_keep_separators_outside_their_gutters() {
        let md = Markdown::new(
            "before\n\n> first\n>\n> ---\n>\n> last\n\n- item\n\n  continued\n\n- next\n\nafter",
        );
        let output: String = md.render(14).iter().map(|s| s.text.as_ref()).collect();
        let rows: Vec<_> = output.lines().map(str::trim_end).collect();
        assert_eq!(
            rows,
            [
                "before",
                "",
                "│ first",
                "│ ────────────",
                "│ last",
                "",
                "  • item",
                "    continued",
                "  • next",
                "",
                "after"
            ]
        );
        assert!(output.lines().all(|row| cells::cell_len(row) == 14));
    }

    #[test]
    fn bounded_markdown_reflow_is_the_same_styled_prefix_at_every_height() {
        use crate::renderables::{Renderable, truncate_rendered_height};

        let console = Console::builder().width(80).build();
        let md = Markdown::new(
            "# Heading\n\n> - [linked words](page)\n>\n>   ```rust\n>   let code = 1;\n>   let more = 2;\n>   ```\n>\n> - another item\n\n| x | y |\n| - | - |\n| a | b |\n\n---\n\nafter",
        );
        for width in [3, 8, 24] {
            let options = console.options().update_width(width);
            let full = Renderable::render(&md, &console, &options);
            let rows = full
                .iter()
                .map(|s| s.text.matches('\n').count())
                .sum::<usize>();
            for height in 1..=rows + 1 {
                let visible =
                    Renderable::render(&md, &console, &options.update_dimensions(width, height));
                assert_eq!(
                    visible,
                    truncate_rendered_height(full.clone(), height),
                    "width {width}, height {height}"
                );
            }
        }
    }

    #[test]
    fn height_budget_stops_offscreen_items_and_wrapped_fence_rows_before_padding() {
        // Inspect the layout directly, before Renderable crops its last row.
        let list = Markdown::new("- one\n- two\n\n> offscreen");
        let segments = list.render_with_theme(12, None, 1);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(
            text.lines().map(str::trim_end).collect::<Vec<_>>(),
            ["  • one"]
        );

        for language in ["", "rust"] {
            let source = format!("> ```{language}\n> abcdefghijklmnop\n> x\n> ```\n\nafter");
            let fence = Markdown::new(source);
            let segments = fence.render_with_theme(6, None, 3);
            let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
            // A following block may have queued its own separator. The fence
            // itself builds exactly the two visible code rows and top padding.
            assert_eq!(text.lines().filter(|row| row.starts_with('│')).count(), 3);
            assert!(!text.contains("after"));
            assert!(!text.contains('x'));
        }
    }

    #[test]
    fn height_budget_stops_within_wrapped_prose_before_padding() {
        for source in [
            format!(
                "> - {}hidden end\n\nAfter",
                "alpha **beta** [gamma delta](page) ".repeat(2_000)
            ),
            format!("> - **a{}hidden**\n\nAfter", "&#10;".repeat(2_000)),
            format!("**a{}hidden**\n\nAfter", "&#10;".repeat(2_000)),
        ] {
            let markdown = Markdown::new(source);
            for height in [1, 2, 5] {
                // Inspect layout before the Renderable adapter can hide excess rows.
                let segments = markdown.render_with_theme(18, None, height);
                let plain: String = segments
                    .iter()
                    .map(|segment| segment.text.as_ref())
                    .collect();
                assert_eq!(plain.lines().count(), height);
                assert!(plain.lines().all(|line| cells::cell_len(line) == 18));
                assert!(!plain.contains("hidden"));
                assert!(!plain.contains("After"));
            }
        }
    }

    #[test]
    fn decoded_newlines_keep_empty_rows_and_container_prefixes() {
        use crate::renderables::{Renderable, truncate_rendered_height};

        let console = Console::builder().width(18).build();
        for source in [
            "**a&#10;&#10;b**",
            "**a&#10;&#10;**",
            "&#10;&#10;",
            "> - **a&#10;&#10;b**",
            "> [a&#10;&#10;](page)",
        ] {
            for justify in [
                JustifyMethod::Default,
                JustifyMethod::Center,
                JustifyMethod::Right,
                JustifyMethod::Full,
            ] {
                let markdown = Markdown::new(source).justify(justify);
                let options = console.options();
                let full = Renderable::render(&markdown, &console, &options);
                for height in 1..=5 {
                    let visible =
                        Renderable::render(&markdown, &console, &options.update_height(height));
                    assert_eq!(
                        visible,
                        truncate_rendered_height(full.clone(), height),
                        "source={source:?}, height={height}, justify={justify:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn bounded_tables_use_offscreen_widths_without_emitting_offscreen_rows() {
        use crate::renderables::{Renderable, truncate_rendered_height};

        let mut source = String::from("> | Name | Value |\n> | :--- | ---: |\n");
        for _ in 0..30 {
            source.push_str("> | [show](page) | *x* |\n");
        }
        // Both columns get their natural width from well below the viewport.
        source.push_str("> | 界界界界界界界界界界 | `long code cell` |");
        let markdown = Markdown::new(source);
        let console = Console::builder().width(80).build();
        for width in [3, 15, 32, 60] {
            let options = console.options().update_width(width);
            let full = Renderable::render(&markdown, &console, &options);
            for height in [1, 4, 8, 20] {
                let visible = Renderable::render(
                    &markdown,
                    &console,
                    &options.update_dimensions(width, height),
                );
                assert_eq!(visible, truncate_rendered_height(full.clone(), height));
                // Check before the final Renderable crop: table layout itself
                // must stop, including nested blockquote gutters and padding.
                let prefix = markdown.render_with_theme(width, Some(&console), height);
                let lines: String = prefix.iter().map(|s| s.text.as_ref()).collect();
                assert!(lines.lines().count() <= height);
                assert!(!lines.contains("long code cell"));
            }
        }
    }

    #[test]
    fn active_console_selects_the_boxes_for_headings_and_tables() {
        use crate::renderables::Renderable;

        let md = Markdown::new("# title\n\n| left | right |\n| --- | --- |\n| 界 | [here](page) |");
        let render = |safe| {
            let console = Console::builder().width(30).safe_box(safe).build();
            Renderable::render(&md, &console, &console.options())
        };
        let safe = render(true);
        let plain: String = safe.iter().map(|s| s.text.as_ref()).collect();
        assert!(plain.starts_with("+-"));
        assert!(plain.lines().any(|line| line.starts_with("| left")));
        assert!(plain.contains('界'));
        assert!(!plain.contains(['┏', '┃', '┌', '│']));
        assert!(safe.iter().any(|s| s.text.contains("here")
            && s.style.as_ref().and_then(|style| style.link.as_deref()) == Some("page")));
        let unicode: String = render(false).iter().map(|s| s.text.as_ref()).collect();
        assert!(unicode.starts_with('┏'));
        assert!(unicode.contains('┌'));
    }

    #[test]
    fn test_markdown_builder() {
        let md = Markdown::new("test")
            .bullet_char('*')
            .list_indent(4)
            .hyperlinks(false);
        assert_eq!(md.bullet_char, '*');
        assert_eq!(md.list_indent, 4);
        assert!(!md.hyperlinks);
    }

    #[test]
    fn test_render_heading() {
        let md = Markdown::new("# Title");
        let segments = md.render(80);
        assert_ne!(segments.len(), 0);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Title"));
    }

    #[test]
    fn headings_use_the_viewport_and_preserve_link_styles() {
        let md = Markdown::new("# [界](https://example.com)\n\n## Next");
        let segments = md.render(10);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(
            text,
            "┏━━━━━━━━┓\n┃   界   ┃\n┗━━━━━━━━┛\n          \n          \n   Next   \n"
        );
        let title = segments.iter().find(|s| s.text == "界").unwrap();
        let style = title.style.as_ref().unwrap();
        assert_eq!(style.link.as_deref(), Some("https://example.com"));
        assert!(style.attributes.contains(Attributes::BOLD));
        assert!(
            segments
                .iter()
                .filter(|s| s.text != "界")
                .all(|s| { s.style.as_ref().is_none_or(|style| style.link.is_none()) })
        );
    }

    #[test]
    fn nested_heading_wraps_inside_the_quote_and_falls_back_at_tiny_widths() {
        let md = Markdown::new("> # one two");
        let text = |width| {
            md.render(width)
                .iter()
                .map(|s| s.text.as_ref())
                .collect::<String>()
        };
        assert_eq!(text(10), "│ ┏━━━━━━┓\n│ ┃ one  ┃\n│ ┃ two  ┃\n│ ┗━━━━━━┛\n");
        assert_eq!(text(5), "│ one\n│ two\n");
        assert_eq!(text(0), "│ ┏━━━━━━━━━┓\n│ ┃ one two ┃\n│ ┗━━━━━━━━━┛");
    }

    #[test]
    fn test_render_multiple_headings() {
        let md = Markdown::new("# H1\n## H2\n### H3");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("H1"));
        assert!(text.contains("H2"));
        assert!(text.contains("H3"));
    }

    #[test]
    fn test_render_emphasis() {
        let md = Markdown::new("This is *italic* and **bold**.");
        let segments = md.render(80);
        assert_ne!(segments.len(), 0);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("italic"));
        assert!(text.contains("bold"));
    }

    #[test]
    fn test_render_nested_emphasis_combines_styles() {
        let md = Markdown::new("**bold *italic***");
        let segments = md.render(80);
        let italic_segment = segments
            .iter()
            .find(|seg| seg.text.contains("italic"))
            .expect("missing italic segment");
        let style = italic_segment
            .style
            .as_ref()
            .expect("missing style for italic segment");
        assert!(style.attributes.contains(Attributes::BOLD));
        assert!(style.attributes.contains(Attributes::ITALIC));
    }

    #[test]
    fn test_render_code() {
        let md = Markdown::new("Use `inline code` here.");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("inline code"));
    }

    #[test]
    fn test_render_code_block() {
        let md = Markdown::new("```rust\nfn main() {}\n```");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("fn main"));
    }

    #[test]
    fn test_render_unordered_list() {
        let md = Markdown::new("- Item 1\n- Item 2\n- Item 3");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Item 1"));
        assert!(text.contains("Item 2"));
        assert!(text.contains("•")); // Default bullet
    }

    #[test]
    fn test_render_ordered_list() {
        let md = Markdown::new("1. First\n2. Second\n3. Third");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("First"));
        assert!(text.contains("1."));
        assert!(text.contains("2."));
    }

    #[test]
    fn test_render_list_item_multiple_paragraphs_indent() {
        let md = Markdown::new("- First\n\n  Second");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();

        assert!(lines.len() >= 2, "expected list item to render two lines");
        assert!(lines[0].contains("First"));
        assert!(lines[1].contains("Second"));
        assert!(
            !lines[1].contains('•'),
            "continuation line should not repeat bullet"
        );
        let leading_spaces = lines[1].chars().take_while(|c| *c == ' ').count();
        assert!(leading_spaces >= 2, "continuation line should be indented");
    }

    #[test]
    fn test_render_list_item_continuation_respects_marker_width() {
        let bullet = '🦀';
        let indent = 2;
        let md = Markdown::new("- First\n\n  Second")
            .bullet_char(bullet)
            .list_indent(indent);
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();

        assert!(lines.len() >= 2, "expected list item to render two lines");
        let marker = format!("{bullet} ");
        let expected = indent + cells::cell_len(&marker);
        let leading_spaces = lines[1].chars().take_while(|c| *c == ' ').count();
        assert_eq!(
            leading_spaces, expected,
            "continuation line should align to marker width"
        );
    }

    #[test]
    fn test_render_link() {
        let md = Markdown::new("[Click here](https://example.com)");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Click here"));
        assert!(!text.contains("example.com"));
    }

    #[test]
    fn test_render_link_hyperlinks_disabled_shows_url_suffix() {
        let md = Markdown::new("[Click here](https://example.com)").hyperlinks(false);
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Click here"));
        assert!(text.contains("example.com"));
        assert!(text.contains(" (https://example.com)"));
    }

    #[test]
    fn test_render_blockquote() {
        let md = Markdown::new("> This is a quote");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("This is a quote"));
        assert!(text.contains("│")); // Quote prefix
    }

    #[test]
    fn test_render_blockquote_multiple_paragraphs_prefix() {
        let md = Markdown::new("> First\n>\n> Second");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();

        assert!(lines.len() >= 2, "expected multiple blockquote lines");
        assert!(lines[0].starts_with("│ "));
        assert!(lines[1].starts_with("│ "));
        assert!(lines[0].contains("First"));
        assert!(lines[1].contains("Second"));
    }

    #[test]
    fn test_render_horizontal_rule() {
        let md = Markdown::new("Above\n\n---\n\nBelow");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Above"));
        assert!(text.contains("Below"));
        assert!(text.contains("─")); // Rule character
    }

    #[test]
    fn test_render_strikethrough() {
        let md = Markdown::new("This is ~~deleted~~ text.");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("deleted"));
    }

    #[test]
    fn test_custom_bullet() {
        let md = Markdown::new("- Item").bullet_char('→');
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("→"));
    }

    #[test]
    fn test_render_table() {
        let md = Markdown::new("| Name | Age |\n|------|-----|\n| Alice | 30 |\n| Bob | 25 |");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Name"));
        assert!(text.contains("Age"));
        assert!(text.contains("Alice"));
        assert!(text.contains("Bob"));
        assert!(text.contains("30"));
        assert!(text.contains("25"));
        // Check for table border characters
        assert!(text.contains("┌")); // Top left corner
        assert!(text.contains("│")); // Vertical border
        assert!(text.contains("─")); // Horizontal border
    }

    #[test]
    fn test_render_table_unicode_width_alignment() {
        let md = Markdown::new("| A | B |\n| --- | --- |\n| 日本 | x |");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();

        assert!(lines.len() >= 3, "expected table output lines");
        let expected_width = cells::cell_len(lines[0]);
        for line in lines {
            assert_eq!(
                cells::cell_len(line),
                expected_width,
                "table lines should have consistent cell width"
            );
        }
    }

    #[test]
    fn table_wraps_linked_unicode_without_losing_text_or_style() {
        let md = Markdown::new("| H |\n|:---:|\n| [**界界界界界**](https://example.org) |");
        let segments = md.render(10);
        let plain: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(plain.lines().all(|line| cells::cell_len(line) == 10));
        let linked: Vec<_> = segments
            .iter()
            .filter(|s| {
                s.style.as_ref().and_then(|st| st.link.as_deref()) == Some("https://example.org")
            })
            .collect();
        assert!(linked.len() > 1, "the hyperlink should span physical rows");
        assert!(linked.iter().all(|s| {
            s.style
                .as_ref()
                .unwrap()
                .attributes
                .contains(Attributes::BOLD)
        }));
        let label: String = linked.iter().map(|s| s.text.trim()).collect();
        assert_eq!(label, "界界界界界");
    }

    #[test]
    fn table_inline_images_code_and_link_suffixes_stay_in_their_cells() {
        let md = Markdown::new(
            "| Asset | Documentation |\n|---|---|\n| ![Map](map.png) | [`cmd`](help) |",
        )
        .hyperlinks(false)
        .code_style(Style::new().italic());
        let segments = md.render(0);
        let plain: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(plain.starts_with('┌'));
        let row = plain.lines().find(|line| line.contains("Map")).unwrap();
        let fields: Vec<_> = row.trim_matches('│').split('│').map(str::trim).collect();
        assert_eq!(fields, ["🌆 Map", "cmd (help)"]);
        let code = segments.iter().find(|s| s.text == "cmd").unwrap();
        assert!(
            code.style
                .as_ref()
                .unwrap()
                .attributes
                .contains(Attributes::ITALIC)
        );
        assert!(
            segments
                .iter()
                .all(|s| s.style.as_ref().is_none_or(|st| st.link.is_none()))
        );
    }

    #[test]
    fn linked_badges_use_the_page_destination_and_fallback_filename() {
        let md = Markdown::new(
            "| Build | Icon |\n|---|---|\n| [![](img/passing.svg)](builds) | ![](img/logo.svg/) |",
        );
        let segments = md.render(40);
        for (label, url) in [("passing.svg", "builds"), ("logo.svg", "img/logo.svg/")] {
            let linked: String = segments
                .iter()
                .filter(|s| s.style.as_ref().and_then(|style| style.link.as_deref()) == Some(url))
                .map(|s| s.text.trim())
                .collect();
            assert_eq!(linked, label);
        }

        let plain = md.hyperlinks(false);
        let segments = plain.render(0);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("🌆 passing.svg (builds)"));
        assert!(text.contains("🌆 logo.svg"));
        assert!(
            segments
                .iter()
                .all(|s| s.style.as_ref().is_none_or(|style| style.link.is_none()))
        );
    }

    #[test]
    fn linked_image_respects_an_empty_enclosing_destination() {
        let md = Markdown::new("[![badge](image.png)]() ![next](next.png)");
        let segments = md.render(0);
        for (label, url) in [("badge", ""), ("next", "next.png")] {
            let segment = segments
                .iter()
                .find(|segment| segment.text == label)
                .unwrap();
            assert_eq!(segment.style.as_ref().unwrap().link.as_deref(), Some(url));
        }
    }

    #[test]
    fn file_documents_resolve_inline_table_and_image_links_without_changing_text() {
        let original = Markdown::new(
            "[**manual**][doc] [here](#start) [search](?x=1&y=2#top)\n\n\
             | Map | Status |\n|---|---|\n| ![chart](images/./plot.png) | [![](img/pass.svg)](../builds/) |\n\n\
             [doc]: <../Book №2/%20%z.md?x=%2F#part 1>",
        );
        let (filename, root) = if cfg!(windows) {
            ("C:/my #guide/old/../docs/100%20.md", "file:///C:/")
        } else {
            ("/my #guide/old/../docs/100%20.md", "file:///")
        };
        let document = original.clone().source_path(filename).unwrap();
        let rendered = document.render(0);
        for (label, relative) in [
            ("manual", "Book%20%E2%84%962/%20%25z.md?x=%2F#part%201"),
            ("here", "docs/100%2520.md#start"),
            ("search", "docs/100%2520.md?x=1&y=2#top"),
            ("chart", "docs/images/plot.png"),
            ("pass.svg", "builds/"),
        ] {
            let expected = format!("{root}my%20%23guide/{relative}");
            let linked: String = rendered
                .iter()
                .filter(|s| s.style.as_ref().and_then(|st| st.link.as_deref()) == Some(&expected))
                .map(|s| s.text.trim())
                .collect();
            assert_eq!(linked, label, "{expected}");
        }
        assert_eq!(original.source(), document.source());
        for width in [12, 80] {
            let plain = |doc: &Markdown| {
                doc.render(width)
                    .iter()
                    .map(|s| s.text.as_ref())
                    .collect::<String>()
            };
            assert_eq!(plain(&document), plain(&original));
            assert_eq!(
                document.clone().hyperlinks(false).render(width),
                original.clone().hyperlinks(false).render(width)
            );
        }
        let console = Console::builder()
            .width(80)
            .record(true)
            .file(Box::new(io::sink()))
            .build();
        console.print_renderable(&document);
        assert!(console.export_html(true).contains(&format!(
            "href=\"{root}my%20%23guide/docs/100%2520.md?x=1&amp;y=2#top\""
        )));
    }

    #[test]
    fn file_links_preserve_schemes_and_cannot_traverse_above_the_root() {
        let base = FileLinks::new(Path::new("book/chapter.md")).unwrap();
        for link in [
            "",
            "//host/path",
            "https://host/path",
            "MAILTO:john@example.org",
            "file:///etc/log",
            "custom+app.ext-2:value",
        ] {
            assert_eq!(base.resolve(link), link);
        }
        assert_eq!(
            base.resolve("/image.svg"),
            base.resolve(&format!("{}image.svg", "../".repeat(1024)))
        );
        assert!(
            base.resolve("./notes:2026?x=../y#end")
                .ends_with("/book/notes:2026?x=../y#end")
        );
        for invalid in ["", "bad\0name.md"] {
            assert_eq!(
                Markdown::new("doc")
                    .source_path(invalid)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn native_source_path_keeps_non_utf8_bytes_and_escapes_controls() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/\xFF\x1b/\x07.md"));
        let doc = Markdown::new("[top](#title)").source_path(path).unwrap();
        let rendered = doc.render(0);
        let top = rendered.iter().find(|s| s.text == "top").unwrap();
        assert_eq!(
            top.style.as_ref().unwrap().link.as_deref(),
            Some("file:///%FF%1B/%07.md#title")
        );
    }

    #[test]
    fn markdown_targets_preserve_email_schemes_and_uri_escapes_across_modes() {
        // Targets and suffixes from independently rendering these Markdown inputs
        // with Python Rich 13.9.4. Only the destination changes, never its label.
        for (source, label, target) in [
            (
                "<dev+team@example.org>",
                "dev+team@example.org",
                "mailto:dev+team@example.org",
            ),
            (
                "<mailto:dev@example.org>",
                "mailto:dev@example.org",
                "mailto:dev@example.org",
            ),
            (
                "[doc](<docs/Read this №2.md?x=1&y=3#here>)",
                "doc",
                "docs/Read%20this%20%E2%84%962.md?x=1&y=3#here",
            ),
            ("[doc][ref]\n\n[ref]: <x%2Fy%a0z%2>", "doc", "x%2Fy%a0z%252"),
        ] {
            let md = Markdown::new(source);
            let output = md.render(0);
            let token = output.iter().find(|s| s.text == label).unwrap();
            assert_eq!(token.style.as_ref().unwrap().link.as_deref(), Some(target));
            let plain = md.hyperlinks(false);
            let output: String = plain.render(0).iter().map(|s| s.text.as_ref()).collect();
            assert_eq!(output, format!("{label} ({target})"));
        }
        let md = Markdown::new("| badge |\n| - |\n| ![map](<图 1.png>) |");
        let output = md.render(12);
        assert!(output.iter().any(|s| s.text == "map"
            && s.style.as_ref().and_then(|style| style.link.as_deref())
                == Some("%E5%9B%BE%201.png")));
    }

    #[test]
    fn autolinks_follow_gfm_domains_and_suffix_rules() {
        // GFM section 6.9, with independent labels and domains. Test emitted
        // links, not just the matcher's internal offsets.
        for (source, label, destination) in [
            ("www.docs.test", "www.docs.test", "http://www.docs.test"),
            ("www.docs.test_", "www.docs.test", "http://www.docs.test"),
            (
                "https://docs.test_?",
                "https://docs.test",
                "https://docs.test",
            ),
            (
                "(https://docs.test_)&hl;",
                "https://docs.test",
                "https://docs.test",
            ),
            (
                "Visit www.docs.test/manual.",
                "www.docs.test/manual",
                "http://www.docs.test/manual",
            ),
            (
                "www.docs.test/a.b?!.,:*_~",
                "www.docs.test/a.b",
                "http://www.docs.test/a.b",
            ),
            (
                "(https://docs.test/search?q=Rust+(language)))",
                "https://docs.test/search?q=Rust+(language)",
                "https://docs.test/search?q=Rust+(language)",
            ),
            (
                "www.docs.test/search?q=(Rust))+more",
                "www.docs.test/search?q=(Rust))+more",
                "http://www.docs.test/search?q=(Rust))+more",
            ),
            (
                "www.docs.test/search?q=Rust&hl;",
                "www.docs.test/search?q=Rust",
                "http://www.docs.test/search?q=Rust",
            ),
            (
                "www.docs.test/search?q=Rust&hl=en",
                "www.docs.test/search?q=Rust&hl=en",
                "http://www.docs.test/search?q=Rust&hl=en",
            ),
            (
                "www.docs.test/a<tail",
                "www.docs.test/a",
                "http://www.docs.test/a",
            ),
            (
                "https://docs.test/界%2F%z",
                "https://docs.test/界%2F%z",
                "https://docs.test/%E7%95%8C%2F%25z",
            ),
            (
                "https://sub_domain.docs.test/path",
                "https://sub_domain.docs.test/path",
                "https://sub_domain.docs.test/path",
            ),
            ("dev@team.test", "dev@team.test", "mailto:dev@team.test"),
            (
                "hello+team@mail.test.",
                "hello+team@mail.test",
                "mailto:hello+team@mail.test",
            ),
            (
                "a.b-c_d@team.docs.",
                "a.b-c_d@team.docs",
                "mailto:a.b-c_d@team.docs",
            ),
        ] {
            let md = Markdown::new(source).autolinks(true);
            let output = md.render(0);
            let links: Vec<_> = output
                .iter()
                .filter_map(|segment| {
                    segment
                        .style
                        .as_ref()?
                        .link
                        .as_deref()
                        .map(|target| (segment.text.as_ref(), target))
                })
                .collect();
            assert_eq!(links, [(label, destination)], "{source}");
        }

        for source in [
            "xhttps://docs.test",
            "xwww.docs.test",
            "https://localhost",
            "http://docs..test/path",
            "http://bad_host.test/path",
            "http://docs.bad_host/path",
            "www.docs.test_/path",
            "www.docs.test_?query=yes",
            "www.",
            "name@localhost",
            "hello@mail+other.test",
            "a@docs.test-",
            "a@docs.test_",
            "a@docs..test",
            "ftp://docs.test/path",
        ] {
            let md = Markdown::new(source).autolinks(true);
            assert!(
                md.render(0).iter().all(|segment| segment
                    .style
                    .as_ref()
                    .is_none_or(|style| style.link.is_none())),
                "unexpected link in {source}"
            );
        }
    }

    #[test]
    fn autolinks_preserve_parsed_links_images_code_and_original_source() {
        let source = "[https://label.test](outer) ![www.photo.test](image.png) `www.code.test`\n\n~~~text\nhttps://fence.test\n~~~\n\n<span title=\"www.attribute.test\"></span>\n\nwww.visible.test";
        let original = Markdown::new(source);
        let linked = original.clone().autolinks(true);
        assert_eq!(original.source(), source);
        assert_eq!(linked.source(), source);
        let output = linked.render(0);
        let links: Vec<_> = output
            .iter()
            .filter_map(|segment| {
                segment
                    .style
                    .as_ref()?
                    .link
                    .as_deref()
                    .map(|target| (segment.text.as_ref(), target))
            })
            .collect();
        assert_eq!(
            links,
            [
                ("https://label.test", "outer"),
                ("www.photo.test", "image.png"),
                ("www.visible.test", "http://www.visible.test"),
            ]
        );
        for width in [0, 8, 80] {
            assert_eq!(
                linked.clone().autolinks(false).render(width),
                original.render(width),
                "disabling must retain the original parse at width {width}"
            );
            assert_eq!(
                linked.clone().autolinks(true).render(width),
                linked.render(width),
            );
        }
    }

    #[test]
    fn autolinks_merge_decoded_text_without_losing_boundaries() {
        let md = Markdown::new(
            "**www.docs.test/a\\*b**\nhttps://docs.test/?a=1&amp;b=2 dev+team@docs.test",
        )
        .autolinks(true);
        let output = md.render(0);
        let links: Vec<_> = output
            .iter()
            .filter_map(|segment| {
                segment
                    .style
                    .as_ref()?
                    .link
                    .as_deref()
                    .map(|target| (segment.text.as_ref(), target))
            })
            .collect();
        assert_eq!(
            links,
            [
                ("www.docs.test/a*b", "http://www.docs.test/a*b"),
                ("https://docs.test/?a=1&b=2", "https://docs.test/?a=1&b=2"),
                ("dev+team@docs.test", "mailto:dev+team@docs.test"),
            ]
        );
        assert!(output.iter().any(|segment| {
            segment.text == "www.docs.test/a*b"
                && segment
                    .style
                    .as_ref()
                    .unwrap()
                    .attributes
                    .contains(Attributes::BOLD)
        }));
        let invalid = Markdown::new("x&#104;ttps://docs.test").autolinks(true);
        assert!(invalid.render(0).iter().all(|segment| {
            segment
                .style
                .as_ref()
                .is_none_or(|style| style.link.is_none())
        }));
    }

    #[test]
    fn failed_autolinks_keep_large_text_runs_literal_and_find_valid_suffixes() {
        // Repeated invalid prefixes share one non-whitespace token. Rejecting
        // them must not rescan the whole remaining path/domain at every prefix.
        let source = format!("{} {}", "http://(".repeat(20_000), "_www.".repeat(20_000));
        let md = Markdown::new(&source).autolinks(true);
        let output = md.render(0);
        let text: String = output.iter().map(|segment| segment.text.as_ref()).collect();
        assert_eq!(text, source);
        assert!(output.iter().all(|segment| {
            segment
                .style
                .as_ref()
                .is_none_or(|style| style.link.is_none())
        }));

        let md = Markdown::new("www.bad_www.example").autolinks(true);
        let output = md.render(0);
        let linked: Vec<_> = output
            .iter()
            .filter(|segment| {
                segment
                    .style
                    .as_ref()
                    .and_then(|style| style.link.as_deref())
                    == Some("http://www.example")
            })
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(linked, ["www.example"]);
    }

    #[test]
    fn autolinks_use_decoded_text_instead_of_reparsing_markdown_source() {
        // This extension deliberately preserves pulldown-cmark's decisions:
        // it operates on visible text, including already-decoded entities.
        let md = Markdown::new("http&colon;//docs.test user&#64;docs.test www.docs.test/&copy;")
            .autolinks(true);
        let output = md.render(0);
        let links: Vec<_> = output
            .iter()
            .filter_map(|segment| {
                segment
                    .style
                    .as_ref()?
                    .link
                    .as_deref()
                    .map(|target| (segment.text.as_ref(), target))
            })
            .collect();
        assert_eq!(
            links,
            [
                ("http://docs.test", "http://docs.test"),
                ("user@docs.test", "mailto:user@docs.test"),
                ("www.docs.test/©", "http://www.docs.test/%C2%A9"),
            ]
        );
    }

    #[test]
    fn nested_image_descriptions_preserve_the_outer_link_and_restore_styles() {
        let md = Markdown::new(
            "![**start** ![inner](i) [label](other) end](outer) after [next](next-url)",
        );
        let segments = md.render(0);
        let plain: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(plain, "🌆 start inner label end after next");
        let linked: String = segments
            .iter()
            .filter(|s| s.style.as_ref().and_then(|style| style.link.as_deref()) == Some("outer"))
            .map(|s| s.text.as_ref())
            .collect();
        assert_eq!(linked, "start inner label end");
        let start = segments.iter().find(|s| s.text == "start").unwrap();
        assert!(
            start
                .style
                .as_ref()
                .unwrap()
                .attributes
                .contains(Attributes::BOLD)
        );
        let after = segments.iter().find(|s| s.text.contains("after")).unwrap();
        assert!(
            after
                .style
                .as_ref()
                .is_none_or(|style| style.link.is_none())
        );
        let next = segments.iter().find(|s| s.text == "next").unwrap();
        assert_eq!(
            next.style.as_ref().unwrap().link.as_deref(),
            Some("next-url")
        );
    }

    #[test]
    fn prose_wraps_at_words_across_inline_styles_and_preserves_links() {
        let md = Markdown::new("alpha [**beta gamma**](https://example.org)  \ndelta");
        let segments = md.render(10);
        let plain: String = segments.iter().map(|s| s.text.as_ref()).collect();
        let lines: Vec<_> = plain.lines().map(str::trim_end).collect();
        assert_eq!(lines, ["alpha beta", "gamma", "delta"]);
        for word in ["beta", "gamma"] {
            let style = segments
                .iter()
                .find(|s| s.text.trim() == word)
                .and_then(|s| s.style.as_ref())
                .unwrap();
            assert_eq!(style.link.as_deref(), Some("https://example.org"));
            assert!(style.attributes.contains(Attributes::BOLD));
        }
    }

    #[test]
    fn linked_inline_code_preserves_both_styles_across_lines() {
        let md =
            Markdown::new("[`abcdefgh`](https://example.org)").code_style(Style::new().italic());
        let segments = md.render(5);
        let mut label = String::new();
        for segment in &segments {
            if segment.text.chars().any(|c| c.is_ascii_alphabetic()) {
                let style = segment.style.as_ref().unwrap();
                assert_eq!(style.link.as_deref(), Some("https://example.org"));
                assert!(style.attributes.contains(Attributes::ITALIC));
                label.push_str(segment.text.trim());
            }
        }
        assert_eq!(label, "abcdefgh");
    }

    #[test]
    fn wrapped_list_items_and_quotes_repeat_the_hanging_indent() {
        let md = Markdown::new("- one two three\n\n> 四五六七八");
        let plain: String = md.render(10).iter().map(|s| s.text.as_ref()).collect();
        assert!(plain.lines().all(|line| cells::cell_len(line) == 10));
        let lines: Vec<_> = plain
            .lines()
            .map(str::trim_end)
            .filter(|s| !s.is_empty())
            .collect();
        assert_eq!(
            lines,
            ["  • one", "    two", "    three", "│ 四五六七", "│ 八"]
        );
    }

    #[test]
    fn test_render_nested_list() {
        let md = Markdown::new("- Item 1\n  - Nested 1\n  - Nested 2\n- Item 2");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Item 1"));
        assert!(text.contains("Nested 1"));
        assert!(text.contains("Nested 2"));
        assert!(text.contains("Item 2"));
    }

    #[test]
    fn test_render_task_list() {
        let md = Markdown::new("- [ ] Unchecked\n- [x] Checked\n- [ ] Another");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        // Check for task text
        assert!(text.contains("Unchecked"));
        assert!(text.contains("Checked"));
        assert!(text.contains("Another"));
        // Check for checkbox symbols
        assert!(text.contains("☐"), "unchecked box should appear");
        assert!(text.contains("☑"), "checked box should appear");
    }

    #[test]
    fn test_render_task_list_checkbox_styles() {
        let md = Markdown::new("- [x] Done task");
        let segments = md.render(80);
        // Find the checked checkbox segment
        let checkbox_segment = segments
            .iter()
            .find(|seg| seg.text.contains('☑'))
            .expect("missing checkbox segment");
        let style = checkbox_segment
            .style
            .as_ref()
            .expect("checkbox should have a style");
        // Checked boxes should be green
        assert!(style.color.is_some(), "checkbox should have a color");
    }

    #[test]
    fn footnotes_render_forward_references_repeats_and_definitions() {
        let md = Markdown::new(
            "First[^later] then[^other] and again[^later].\n\n[^other]: Second note.\n[^later]: First **bold** note.",
        );
        let segments = md.render(0);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(
            plain.contains("First[1] then[2] and again[1]."),
            "{plain:?}"
        );
        assert!(plain.contains("[2] Second note."), "{plain:?}");
        assert!(plain.contains("[1] First bold note."), "{plain:?}");
        let bold = segments
            .iter()
            .find(|segment| segment.text == "bold")
            .unwrap();
        assert!(
            bold.style
                .as_ref()
                .unwrap()
                .attributes
                .contains(Attributes::BOLD)
        );
        assert!(
            segments
                .iter()
                .filter(|segment| segment.text == "[1]")
                .count()
                >= 2
        );
    }

    #[test]
    fn cloned_document_reflows_and_restyles_the_same_parsed_content() {
        let source = "[details](docs) about a footnote[^n].\n\n[^n]: a note";
        let md = Markdown::new(source);
        let printable = md.clone().hyperlinks(false);
        assert!(Arc::ptr_eq(&md.document, &printable.document));
        assert_eq!(printable.source(), source);

        let narrow = md.render(14);
        let label = narrow.iter().find(|seg| seg.text == "details").unwrap();
        assert_eq!(label.style.as_ref().unwrap().link.as_deref(), Some("docs"));
        let narrow_text: String = narrow.iter().map(|s| s.text.as_ref()).collect();
        assert!(narrow_text.lines().all(|line| cells::cell_len(line) == 14));
        assert!(narrow_text.contains("[1] a note"));
        let wide = printable.render(60);
        let wide_text: String = wide.iter().map(|s| s.text.as_ref()).collect();
        assert!(wide_text.contains("details (docs) about a footnote[1]."));
        assert!(
            wide.iter()
                .all(|seg| seg.style.as_ref().is_none_or(|style| style.link.is_none()))
        );
        assert_eq!(md.render(14), narrow);
    }

    #[test]
    fn footnote_definitions_wrap_with_a_hanging_indent() {
        let md = Markdown::new("Mention[^note].\n\n[^note]: alpha beta gamma delta");
        let rendered: String = md.render(12).iter().map(|s| s.text.as_ref()).collect();
        let lines: Vec<_> = rendered.lines().map(str::trim_end).collect();
        assert!(rendered.contains("Mention[1]"), "{rendered:?}");
        assert!(
            lines.iter().any(|line| line.starts_with("[1] alpha")),
            "{rendered:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("    ") && line.contains("beta")),
            "{rendered:?}"
        );
        assert!(rendered.lines().all(|line| cells::cell_len(line) == 12));
    }

    #[test]
    fn unreferenced_footnotes_are_numbered_and_empty_definitions_remain_visible() {
        let md = Markdown::new("[^unused]: orphan\n\n[^empty]:\n\nA[^named].\n\n[^named]: known");
        let rendered: String = md.render(0).iter().map(|s| s.text.as_ref()).collect();
        assert!(rendered.contains("A[1]"), "{rendered:?}");
        assert!(rendered.contains("[1] known"), "{rendered:?}");
        assert!(rendered.contains("[2] orphan"), "{rendered:?}");
        assert!(rendered.contains("[3] "), "{rendered:?}");
    }

    #[test]
    fn test_render_task_list_mixed_with_regular() {
        let md = Markdown::new("- Regular item\n- [ ] Task item\n- Another regular");
        let segments = md.render(80);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Regular item"));
        assert!(text.contains("Task item"));
        assert!(text.contains("☐"), "task item should have checkbox");
    }
}
