//! Markup parsing for Rich-style text.
//!
//! This module provides functionality to parse markup strings like
//! `[bold red]Hello[/]` into styled `Text` objects.

use regex::Regex;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::LazyLock;

use crate::style::Style;
use crate::text::{Span, Text};

/// Error type for markup parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkupError {
    /// Closing tag with nothing to close.
    UnmatchedClosingTag(Option<String>),
    /// Invalid tag syntax.
    InvalidTag(String),
}

impl fmt::Display for MarkupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnmatchedClosingTag(None) => {
                write!(f, "closing tag '[/]' has nothing to close")
            }
            Self::UnmatchedClosingTag(Some(tag)) => {
                write!(f, "closing tag '[/{tag}]' doesn't match any open tag")
            }
            Self::InvalidTag(msg) => write!(f, "invalid tag: {msg}"),
        }
    }
}

impl std::error::Error for MarkupError {}

/// A property of a rendered style that Rich markup cannot express verbatim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkupEncodeError {
    /// Application-specific style metadata.
    Metadata,
    /// An explicit OSC 8 hyperlink ID.
    HyperlinkId,
    /// A hyperlink containing a tag delimiter or leading/trailing whitespace.
    HyperlinkTarget,
    /// A color or attribute combination without an equivalent style definition.
    Style,
}

impl fmt::Display for MarkupEncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Metadata => "Rich markup cannot encode style metadata",
            Self::HyperlinkId => "Rich markup cannot encode an explicit hyperlink ID",
            Self::HyperlinkTarget => "Rich markup cannot preserve this hyperlink target",
            Self::Style => "Rich markup cannot represent this color or attribute combination",
        })
    }
}

impl std::error::Error for MarkupEncodeError {}

fn encode_style(mut style: Style) -> Result<String, MarkupEncodeError> {
    if style.meta.is_some() {
        return Err(MarkupEncodeError::Metadata);
    }
    if style.link_id.is_some() {
        return Err(MarkupEncodeError::HyperlinkId);
    }
    let link = style.link.take();
    let mut tag = if style.is_null() || style == Style::default() {
        String::new()
    } else {
        let definition = style.to_string();
        // Style and Color have public fields. Check the representation before
        // emitting it, including for colors downgraded to a Windows palette.
        if Style::parse(&definition).ok().as_ref() != Some(&style) {
            return Err(MarkupEncodeError::Style);
        }
        definition
    };
    if let Some(url) = link {
        if url.contains(['[', ']']) || url.trim() != url {
            return Err(MarkupEncodeError::HyperlinkTarget);
        }
        if !tag.is_empty() {
            tag.push(' ');
        }
        tag.push_str("link=");
        tag.push_str(&url);
    }
    Ok(tag)
}

pub(crate) fn encode(text: &Text) -> Result<String, MarkupEncodeError> {
    if text
        .spans()
        .iter()
        .any(|span| span.style_definition().is_some())
    {
        return encode_deferred(text);
    }
    let mut markup = String::with_capacity(text.plain().len());
    let mut active_tag = String::new();
    let mut run_start = 0;
    let mut pos = 0;
    for segment in text.render("") {
        let tag = encode_style(segment.style.unwrap_or_default())?;
        if tag != active_tag {
            markup.push_str(&escape_before_tag(&text.plain()[run_start..pos]));
            if !active_tag.is_empty() {
                markup.push_str("[/]");
            }
            if !tag.is_empty() {
                markup.push('[');
                markup.push_str(&tag);
                markup.push(']');
            }
            active_tag = tag;
            run_start = pos;
        }
        pos += segment.text.len();
    }
    let tail = &text.plain()[run_start..];
    if active_tag.is_empty() {
        markup.push_str(&escape(tail));
    } else {
        markup.push_str(&escape_before_tag(tail));
        markup.push_str("[/]");
    }
    Ok(markup)
}

fn encode_span(span: &Span) -> Result<String, MarkupEncodeError> {
    let Some(definition) = span.style_definition() else {
        return encode_style(span.style.clone());
    };
    if !definition.is_empty()
        && (!definition.starts_with(|ch: char| ch.is_ascii_alphabetic() || matches!(ch, '#' | '@'))
            || definition.contains(['[', ']'])
            || parse_tag(definition).parameters.is_some()
            || normalize_tag_name(definition) != definition)
    {
        return Err(MarkupEncodeError::Style);
    }
    let mut tag = definition.to_owned();
    let overlay = encode_style(span.style_overlay().cloned().unwrap_or_default())?;
    if !overlay.is_empty() {
        if !tag.is_empty() {
            tag.push(' ');
        }
        tag.push_str(&overlay);
    }
    Ok(tag)
}

/// Encode ordered layers rather than their concrete fallback. Reopening the
/// differing suffix of the tag stack preserves crossing spans and precedence.
fn encode_deferred(text: &Text) -> Result<String, MarkupEncodeError> {
    if text.is_empty() {
        return Ok(String::new());
    }
    let base = encode_style(text.style().clone())?;
    let mut events: BTreeMap<usize, Vec<(usize, bool)>> = BTreeMap::new();
    events.entry(0).or_default();
    events.entry(text.len()).or_default();
    for (index, span) in text.spans().iter().enumerate() {
        let end = span.end.min(text.len());
        if span.start < end {
            events.entry(span.start).or_default().push((index, true));
            events.entry(end).or_default().push((index, false));
        }
    }
    let mut markup = String::with_capacity(text.plain().len());
    let mut active: Vec<usize> = Vec::new();
    let mut tags: Vec<String> = Vec::new();
    let mut span_tags: Vec<Option<String>> = vec![None; text.spans().len()];
    let mut remaining = text.plain();
    let mut char_pos = 0;
    let mut byte_pos = 0;
    let mut run_start = 0;
    for (position, changes) in events {
        if position > char_pos {
            let bytes = if position == text.len() {
                remaining.len()
            } else {
                remaining
                    .char_indices()
                    .nth(position - char_pos)
                    .map_or(remaining.len(), |(offset, _)| offset)
            };
            remaining = &remaining[bytes..];
            byte_pos += bytes;
            char_pos = position;
        }
        for &(index, start) in &changes {
            if !start {
                active.retain(|&current| current != index);
            }
        }
        for (index, start) in changes {
            if start {
                let insertion = active.partition_point(|&current| current < index);
                active.insert(insertion, index);
            }
        }
        let mut next_tags = Vec::new();
        if position < text.len() {
            if !base.is_empty() {
                next_tags.push(base.clone());
            }
            for &index in &active {
                let tag = if let Some(tag) = &span_tags[index] {
                    tag.clone()
                } else {
                    let tag = encode_span(&text.spans()[index])?;
                    span_tags[index] = Some(tag.clone());
                    tag
                };
                if !tag.is_empty() {
                    next_tags.push(tag);
                }
            }
        }
        if tags != next_tags {
            markup.push_str(&escape_before_tag(&text.plain()[run_start..byte_pos]));
            let shared = tags
                .iter()
                .zip(&next_tags)
                .take_while(|(left, right)| left == right)
                .count();
            for _ in shared..tags.len() {
                markup.push_str("[/]");
            }
            for tag in &next_tags[shared..] {
                markup.push('[');
                markup.push_str(tag);
                markup.push(']');
            }
            tags = next_tags;
            run_start = byte_pos;
        }
    }
    markup.push_str(&escape(&text.plain()[run_start..]));
    Ok(markup)
}

/// A parsed tag from markup.
#[derive(Debug, Clone)]
pub struct Tag {
    /// The tag name (e.g., "bold", "red", "/", "/bold").
    pub name: String,
    /// Optional parameter (e.g., "link" tag might have a URL).
    pub parameters: Option<String>,
}

impl Tag {
    /// Create a new tag.
    pub fn new(name: impl Into<String>, parameters: Option<String>) -> Self {
        Self {
            name: name.into(),
            parameters,
        }
    }

    /// Check if this is a closing tag.
    #[must_use]
    pub fn is_closing(&self) -> bool {
        self.name.starts_with('/')
    }

    /// Get the tag name without the leading slash for closing tags.
    #[must_use]
    pub fn base_name(&self) -> &str {
        if self.is_closing() {
            &self.name[1..]
        } else {
            &self.name
        }
    }
}

/// Result of parsing a single element from markup.
#[derive(Debug, Clone)]
pub enum ParseElement {
    /// Plain text.
    Text(String),
    /// A tag (opening or closing).
    Tag(Tag),
}

// Regex for matching tags: ((\\*)\[([A-Za-z#/@][^[]*?)])
// Matches: optional backslashes, then [tag_content]
static TAG_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\\*)\[([A-Za-z#/@][^\[\]]*?)\]").expect("invalid regex"));

/// Return the style preceding a bare or compound hyperlink declaration.
fn link_prefix(name: &str) -> Option<&str> {
    let (prefix, word) = name.rsplit_once(char::is_whitespace).unwrap_or(("", name));
    word.eq_ignore_ascii_case("link").then(|| prefix.trim_end())
}

fn normalize_tag_name(name: &str) -> String {
    if let Some(prefix) = link_prefix(name)
        && !prefix.is_empty()
    {
        return format!("{} link", Style::normalize(prefix));
    }
    Style::normalize(name)
}

/// Parse tag content into a Tag struct.
fn parse_tag(content: &str) -> Tag {
    let trimmed = content.trim();

    // Check for parameter (e.g., "link=https://...")
    if let Some((name, value)) = trimmed.split_once('=') {
        let name = name.trim_end();
        // With the space-delimited "link URL" style syntax the first '='
        // can already be part of the URL, e.g. "link https://host/?id=A".
        if link_prefix(name).is_some()
            || !name
                .split_whitespace()
                .any(|word| word.eq_ignore_ascii_case("link"))
        {
            return Tag::new(name, Some(value.trim().to_owned()));
        }
    }

    // Check for handler syntax @handler(args)
    // Guard: paren_start < paren_end prevents panic on malformed input like "@)("
    if (trimmed.starts_with('@') || trimmed.starts_with("/@"))
        && let Some(paren_start) = trimmed.find('(')
        && let Some(paren_end) = trimmed.rfind(')')
        && paren_start < paren_end
    {
        let name = trimmed[..paren_start].to_string();
        let param = trimmed[paren_start + 1..paren_end].to_string();
        return Tag::new(name, Some(param));
    }

    Tag::new(trimmed, None)
}

/// Render markup string to a Text object.
///
/// Tag definitions are retained for resolution by the active console at render
/// time. Standalone text rendering uses the built-in style parser as a fallback.
///
/// # Examples
///
/// ```ignore
/// use rich_rust::markup::render;
///
/// let text = render("[bold]Hello[/] [red]World[/]").unwrap();
/// ```
pub fn render(markup: &str) -> Result<Text, MarkupError> {
    render_markup_deferred(markup, false, |definition| {
        Style::parse(definition).unwrap_or_else(|_| Style::new())
    })
}

/// Render markup string to a Text object using a custom style resolver.
///
/// The resolver is given the normalized tag name (see [`Style::normalize`]) and
/// must return the style to apply to that tag. Styles are fixed at parsing time;
/// later theme changes do not reinterpret the resulting spans.
pub fn render_with_style_resolver<F>(markup: &str, resolve_style: F) -> Result<Text, MarkupError>
where
    F: Fn(&str) -> Style,
{
    render_markup(markup, false, resolve_style)
}

fn expand_emoji(input: &str, emoji: bool) -> Cow<'_, str> {
    if emoji {
        crate::emoji::replace(input, None)
    } else {
        Cow::Borrowed(input)
    }
}

fn append_literal(text: &mut Text, literal: &str, emoji: bool) {
    if literal.contains("\\[") {
        text.append(&expand_emoji(&literal.replace("\\[", "["), emoji));
    } else if !literal.is_empty() {
        text.append(&expand_emoji(literal, emoji));
    }
}

pub(crate) fn render_markup(
    markup: &str,
    emoji: bool,
    resolve_style: impl Fn(&str) -> Style,
) -> Result<Text, MarkupError> {
    render_markup_impl(markup, emoji, resolve_style, false)
}

pub(crate) fn render_markup_deferred(
    markup: &str,
    emoji: bool,
    resolve_style: impl Fn(&str) -> Style,
) -> Result<Text, MarkupError> {
    render_markup_impl(markup, emoji, resolve_style, true)
}

fn render_markup_impl(
    markup: &str,
    emoji: bool,
    resolve_style: impl Fn(&str) -> Style,
    deferred: bool,
) -> Result<Text, MarkupError> {
    // Optimization: if no '[', return plain text
    if !markup.contains('[') {
        return Ok(Text::new(expand_emoji(markup, emoji)));
    }

    let mut text = Text::new("");
    // Keep spans in opening-tag order even for implicit closes and named
    // closes which cross another tag. Inner styles then take precedence.
    let mut tags: Vec<(usize, Option<usize>, Tag)> = Vec::new();
    let mut open: Vec<usize> = Vec::new();

    let mut last_end = 0;
    for captures in TAG_PATTERN.captures_iter(markup) {
        let whole = captures.get(0).expect("complete tag match");
        let backslashes = &captures[1];
        append_literal(&mut text, &markup[last_end..whole.start()], emoji);
        last_end = whole.end();
        text.append(&backslashes[..backslashes.len() / 2]);
        if backslashes.len() % 2 == 1 {
            append_literal(&mut text, &whole.as_str()[backslashes.len()..], emoji);
        } else {
            let tag = parse_tag(&captures[2]);
            if tag.is_closing() {
                // Closing tag
                let style_name = tag.base_name().trim();

                let index = if style_name.is_empty() {
                    open.pop().ok_or(MarkupError::UnmatchedClosingTag(None))?
                } else {
                    let name = normalize_tag_name(style_name);
                    let pos = open
                        .iter()
                        .rposition(|&i| tags[i].2.name == name)
                        .ok_or_else(|| {
                            MarkupError::UnmatchedClosingTag(Some(style_name.to_string()))
                        })?;
                    open.remove(pos)
                };
                tags[index].1 = Some(text.len());
            } else {
                // Opening tag - push to stack
                let normalized = Tag::new(normalize_tag_name(&tag.name), tag.parameters);
                open.push(tags.len());
                tags.push((text.len(), None, normalized));
            }
        }
    }
    append_literal(&mut text, &markup[last_end..], emoji);

    for (start, end, tag) in tags {
        let end = end.unwrap_or(text.len());
        if start < end {
            let style = tag_to_style_with_resolver(&tag, &resolve_style);
            if deferred {
                let (definition, overlay) = if let Some(url) = &tag.parameters
                    && let Some(prefix) = link_prefix(&tag.name)
                {
                    (prefix.to_owned(), Style::new().link(url))
                } else {
                    (tag.name, Style::null())
                };
                text.add_span(Span::with_deferred_style(
                    start, end, definition, style, overlay,
                ));
            } else {
                text.stylize(start, end, style);
            }
        }
    }

    Ok(text)
}

/// Convert a tag to a Style using a custom resolver.
fn tag_to_style_with_resolver<F>(tag: &Tag, resolve_style: &F) -> Style
where
    F: Fn(&str) -> Style,
{
    if let Some(url) = &tag.parameters
        && let Some(prefix) = link_prefix(&tag.name)
    {
        let base = if prefix.is_empty() {
            Style::new()
        } else {
            resolve_style(prefix)
        };
        return base.link(url);
    }

    resolve_style(&tag.name)
}

/// Escape text for use in markup.
///
/// This escapes any `[` characters so they are treated as literal text.
#[must_use]
pub fn escape(text: &str) -> String {
    if !text.contains('[') {
        return text.to_owned();
    }
    let mut escaped = String::with_capacity(text.len());
    let mut last_end = 0;
    for captures in TAG_PATTERN.captures_iter(text) {
        let whole = captures.get(0).expect("complete tag match");
        // Outside tags the parser strips exactly one escape before '['.
        escaped.push_str(&text[last_end..whole.start()].replace('[', "\\["));
        let backslashes = &captures[1];
        // Before a tag each pair decodes to one slash, and an odd slash
        // quotes the tag. This applies to closing tags and links too.
        escaped.push_str(backslashes);
        escaped.push_str(backslashes);
        escaped.push('\\');
        escaped.push_str(&whole.as_str()[backslashes.len()..]);
        last_end = whole.end();
    }
    escaped.push_str(&text[last_end..].replace('[', "\\["));
    escaped
}

/// Escape a literal that will be followed immediately by a markup tag.
///
/// Trailing backslashes pair up before a tag. Double them here to preserve
/// the entire literal and allow the following tag to take effect.
#[must_use]
pub fn escape_before_tag(text: &str) -> String {
    let mut escaped = escape(text);
    escaped.push_str(&text[text.trim_end_matches('\\').len()..]);
    escaped
}

/// Render markup to Text, returning plain text on error.
///
/// This is a convenience function that never fails - on parse error,
/// it returns the original markup as plain text.
#[must_use]
pub fn render_or_plain(markup: &str) -> Text {
    render(markup).unwrap_or_else(|_| Text::new(markup))
}

/// Render markup to Text using a custom style resolver, returning plain text on error.
#[must_use]
pub fn render_or_plain_with_style_resolver<F>(markup: &str, resolve_style: F) -> Text
where
    F: Fn(&str) -> Style,
{
    render_with_style_resolver(markup, resolve_style).unwrap_or_else(|_| Text::new(markup))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn themed_characters(text: &Text, console: &crate::console::Console) -> Vec<(char, Style)> {
        text.render_with_console(console, "")
            .into_iter()
            .flat_map(|segment| {
                let style = segment.style.unwrap_or_default();
                segment
                    .text
                    .chars()
                    .map(|ch| (ch, style.clone()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn markup_rejects_exact_highlighter_names_that_parsing_would_normalize() {
        use crate::console::Console;
        use crate::highlighter::{Highlighter, RegexHighlighter};
        use crate::theme::Theme;

        let console = Console::builder()
            .theme(
                Theme::from_style_definitions(
                    [("Custom.Match", "red"), ("custom.match", "green")],
                    true,
                )
                .unwrap(),
            )
            .build();
        let mut exact = Text::new("x");
        RegexHighlighter::new("Custom.", &[r"(?P<Match>x)"])
            .unwrap()
            .highlight(&console, &mut exact);
        assert_eq!(exact.spans()[0].style_definition(), Some("Custom.Match"));
        assert_eq!(
            themed_characters(&exact, &console),
            [('x', console.get_style("Custom.Match"))]
        );
        assert_eq!(exact.to_markup(), Err(MarkupEncodeError::Style));

        let mut canonical = Text::new("x");
        RegexHighlighter::new("custom.", &[r"(?P<match>x)"])
            .unwrap()
            .highlight(&console, &mut canonical);
        let encoded = canonical.to_markup().unwrap();
        let restored = render(&encoded).unwrap();
        assert_eq!(
            themed_characters(&restored, &console),
            themed_characters(&canonical, &console)
        );
    }

    #[test]
    fn deferred_markup_re_resolves_names_while_explicit_resolvers_are_snapshots() {
        use crate::console::Console;
        use crate::theme::Theme;
        use std::cell::Cell;

        let calls = Cell::new(0);
        let resolver = |_: &str| {
            calls.set(calls.get() + 1);
            Style::parse("bold red").unwrap()
        };
        let markup = "[notice link=https://Example.test/A?q=ABC]x[/]";
        let deferred = render_markup_deferred(markup, false, resolver).unwrap();
        let eager = render_with_style_resolver(markup, resolver).unwrap();
        assert_eq!(calls.get(), 2);
        let fallback = eager.render("")[0].style.clone();
        assert_eq!(deferred.render("")[0].style, fallback);
        let console = Console::new();
        let guard = console.use_theme(
            Theme::from_style_definitions([("notice", "green")], true).unwrap(),
            true,
        );
        let green = console.get_style("notice").color;
        assert_eq!(themed_characters(&deferred, &console)[0].1.color, green);
        assert_eq!(eager.render_with_console(&console, "")[0].style, fallback);
        let mut frozen = deferred.clone();
        frozen.resolve_styles(&console);
        drop(guard);

        let _replacement = console.use_theme(
            Theme::from_style_definitions([("other", "blue")], false).unwrap(),
            false,
        );
        let missing = &themed_characters(&deferred, &console)[0].1;
        assert!(missing.color.is_none());
        assert_eq!(
            missing.link.as_deref(),
            Some("https://Example.test/A?q=ABC")
        );
        assert_eq!(themed_characters(&frozen, &console)[0].1.color, green);
        assert_eq!(eager.render_with_console(&console, "")[0].style, fallback);
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn markup_round_trip_retains_crossing_names_links_and_concrete_overlays() {
        use crate::console::Console;
        use crate::style::Attributes;
        use crate::theme::Theme;

        let mut text = render(
            r"[outer link=https://Example.test/A?q=ABC]A\[x][inner]界[/outer link] B[/inner]",
        )
        .unwrap();
        text.set_style(Style::new().underline());
        text.stylize(1, 6, Style::new().not(Attributes::BOLD));
        let encoded = text.to_markup().unwrap();
        assert!(encoded.contains("outer link=https://Example.test/A?q=ABC"));
        assert!(encoded.contains("[inner]"));
        let decoded = render(&encoded).unwrap();
        assert_eq!(decoded.plain(), "A[x]界 B");
        let console = Console::new();
        for (outer, inner) in [("bold red", "green"), ("italic blue", "bold yellow")] {
            let _guard = console.use_theme(
                Theme::from_style_definitions([("outer", outer), ("inner", inner)], true).unwrap(),
                true,
            );
            assert_eq!(
                themed_characters(&decoded, &console),
                themed_characters(&text, &console),
                "{encoded}"
            );
        }
    }

    #[test]
    fn deferred_markup_encoding_preserves_literals_at_every_span_boundary() {
        use crate::console::Console;
        use crate::theme::Theme;

        let console = Console::new();
        let _guard = console.use_theme(
            Theme::from_style_definitions([("notice", "bold red")], true).unwrap(),
            true,
        );
        for plain in [r"\\[bold]", r"[/]\\", "界[🦀]\\"] {
            for start in 0..=plain.chars().count() {
                for end in start..=plain.chars().count() {
                    let mut source = Text::new(plain);
                    source.stylize_named(start, end, "notice");
                    let encoded = source.to_markup().unwrap();
                    let decoded = render(&encoded).unwrap();
                    assert_eq!(decoded.plain(), plain, "{encoded:?}");
                    assert_eq!(
                        themed_characters(&decoded, &console),
                        themed_characters(&source, &console),
                        "{encoded:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_render_plain() {
        let text = render("hello world").unwrap();
        assert_eq!(text.plain(), "hello world");
        assert_eq!(text.spans().len(), 0);
    }

    #[test]
    fn test_render_bold() {
        let text = render("[bold]hello[/bold]").unwrap();
        assert_eq!(text.plain(), "hello");
        assert_eq!(text.spans().len(), 1);
    }

    #[test]
    fn test_render_implicit_close() {
        let text = render("[bold]hello[/]").unwrap();
        assert_eq!(text.plain(), "hello");
        assert_eq!(text.spans().len(), 1);
    }

    #[test]
    fn test_render_nested() {
        let text = render("[bold][red]hello[/red][/bold]").unwrap();
        assert_eq!(text.plain(), "hello");
        assert_eq!(text.spans().len(), 2);
    }

    #[test]
    fn test_render_multiple_styles() {
        let text = render("[bold red]hello[/]").unwrap();
        assert_eq!(text.plain(), "hello");
        assert_eq!(text.spans().len(), 1);
    }

    #[test]
    fn test_render_normalizes_style_token_order() {
        let text = render("[red bold]hello[/bold red]").unwrap();
        assert_eq!(text.plain(), "hello");
        assert_eq!(text.spans().len(), 1);
    }

    #[test]
    fn test_render_explicit_close_with_different_token_order() {
        let text = render("[red bold]hello[/red bold]").unwrap();
        assert_eq!(text.plain(), "hello");
        assert_eq!(text.spans().len(), 1);
    }

    #[test]
    fn test_render_explicit_close_matches_full_style() {
        let text = render("[bold red]hello[/bold red]").unwrap();
        assert_eq!(text.plain(), "hello");
        assert_eq!(text.spans().len(), 1);
    }

    #[test]
    fn test_render_escaped_bracket() {
        let text = render("\\[not a tag]").unwrap();
        assert_eq!(text.plain(), "[not a tag]");
    }

    #[test]
    fn test_render_unclosed_tag() {
        let text = render("[bold]hello").unwrap();
        assert_eq!(text.plain(), "hello");
        assert_eq!(text.spans().len(), 1); // Auto-closed
    }

    #[test]
    fn test_render_mixed() {
        let text = render("hello [bold]world[/]!").unwrap();
        assert_eq!(text.plain(), "hello world!");
        assert_eq!(text.spans().len(), 1);
    }

    #[test]
    fn test_escape() {
        assert_eq!(escape("hello [world]"), "hello \\[world]");
    }

    #[test]
    fn escape_preserves_literal_tags_and_backslash_runs() {
        for count in 0..=6 {
            let slash = "\\".repeat(count);
            for tag in [
                "[bold]",
                "[/]",
                "[link=SomePath]",
                "[BOLD]",
                "[12]",
                "[",
                "[]",
            ] {
                let literal = format!("界{slash}{tag} {slash}");
                let escaped = render(&escape(&literal)).unwrap();
                assert_eq!(escaped.plain(), literal);
                assert_eq!(escaped.spans(), []);

                let markup = format!("[bold]{}[/bold]!", escape_before_tag(&literal));
                let enclosed = render(&markup).unwrap();
                assert_eq!(enclosed.plain(), format!("{literal}!"));
                assert_eq!(enclosed.spans().len(), 1);
                assert_eq!(enclosed.spans()[0].end, literal.chars().count());
            }
        }
    }

    #[test]
    fn console_expands_emoji_only_in_visible_markup_text() {
        use crate::console::{Console, PrintOptions};
        use crate::renderables::Renderable;

        let console = Console::builder().width(90).highlight(false).build();
        let options = PrintOptions::default();
        let source = "[link=https://example.test/Some/:rocket:]界:rocket:[/link]!";
        let prepared = console.render_str(source, &options);
        assert_eq!(prepared.plain(), "界🚀!");
        let span = &prepared.spans()[0];
        assert_eq!((span.start, span.end), (0, 2));
        assert_eq!(
            span.style.link.as_deref(),
            Some("https://example.test/Some/:rocket:")
        );

        // Strings rendered inside a layout use the same decoding path.
        assert_eq!(
            Renderable::render(source, &console, &console.options()),
            prepared.render("")
        );
        let plain = console.render_str(source, &options.with_markup(false));
        assert_eq!(
            plain.plain(),
            "[link=https://example.test/Some/🚀]界🚀[/link]!"
        );
        assert_eq!(plain.spans(), []);
        let raw = Console::builder()
            .emoji(false)
            .highlight(false)
            .build()
            .render_str(source, &PrintOptions::default());
        assert_eq!(raw.plain(), "界:rocket:!");
        assert_eq!(raw.spans()[0].end, 9);
    }

    #[test]
    fn test_unmatched_closing_tag() {
        let result = render("[/bold]");
        let err = result.expect_err("expected error for unmatched closing tag");
        assert_eq!(
            err.to_string(),
            "closing tag '[/bold]' doesn't match any open tag"
        );
    }

    #[test]
    fn test_explicit_close_requires_full_tag_match() {
        let result = render("[bold red]text[/bold]");
        let err = result.expect_err("expected error for mismatched closing tag");
        assert_eq!(
            err.to_string(),
            "closing tag '[/bold]' doesn't match any open tag"
        );
    }

    #[test]
    fn test_empty_close_nothing_to_close() {
        let result = render("hello[/]");
        let err = result.expect_err("expected error for empty close");
        assert_eq!(err.to_string(), "closing tag '[/]' has nothing to close");
    }

    #[test]
    fn test_no_brackets_optimization() {
        let text = render("plain text without any brackets").unwrap();
        assert_eq!(text.plain(), "plain text without any brackets");
    }

    #[test]
    fn compound_hyperlinks_preserve_styles_destinations_and_named_closes() {
        use crate::style::Attributes;

        let url = "https://example.test/Build?Token=A=B&C=YES#Ref";
        let markup = format!("[red b  LiNk = {url} ]界[/bold red link]!");
        let text = render(&markup).unwrap();
        assert_eq!(text.plain(), "界!");
        let span = &text.spans()[0];
        assert_eq!((span.start, span.end), (0, 1));
        assert!(span.style.attributes.contains(Attributes::BOLD));
        assert_eq!(
            span.style.color,
            Some(crate::color::Color::parse("red").unwrap())
        );
        assert_eq!(span.style.link.as_deref(), Some(url));

        let styled = render(&format!("[italic link {url}]one[/]")).unwrap();
        assert!(
            styled.spans()[0]
                .style
                .attributes
                .contains(Attributes::ITALIC)
        );
        assert_eq!(styled.spans()[0].style.link.as_deref(), Some(url));

        let alias =
            render_with_style_resolver("[action link=My File?q=ABC]go[/action link]", |s| {
                assert_eq!(s, "action");
                Style::new().underline()
            })
            .unwrap();
        assert!(
            alias.spans()[0]
                .style
                .attributes
                .contains(Attributes::UNDERLINE)
        );
        assert_eq!(
            alias.spans()[0].style.link.as_deref(),
            Some("My File?q=ABC")
        );
        assert!(render("[bold link=URL]go[/link]").is_err());
    }

    #[test]
    fn test_link_tag() {
        let text = render("[link=https://example.com]click here[/link]").unwrap();
        assert_eq!(text.plain(), "click here");
        assert_eq!(text.spans().len(), 1);
    }

    #[test]
    fn test_tag_parsing() {
        let tag = parse_tag("bold red");
        assert_eq!(tag.name, "bold red");
        assert!(tag.parameters.is_none());

        let tag = parse_tag("link=https://example.com");
        assert_eq!(tag.name, "link");
        assert_eq!(tag.parameters, Some("https://example.com".to_string()));
    }

    #[test]
    fn test_render_color() {
        let text = render("[red]error[/] [green]success[/]").unwrap();
        assert_eq!(text.plain(), "error success");
        assert_eq!(text.spans().len(), 2);
    }

    #[test]
    fn test_render_uppercase_tag() {
        let text = render("[BOLD]hello[/BOLD]").unwrap();
        assert_eq!(text.plain(), "hello");
        assert_eq!(text.spans().len(), 1);
    }

    // ============================================================
    // Additional tests for comprehensive coverage (rich_rust-xz9)
    // ============================================================

    // --- Deep Nesting Tests ---

    #[test]
    fn test_deep_nesting_3_levels() {
        let text = render("[bold][italic][underline]deep[/][/][/]").unwrap();
        assert_eq!(text.plain(), "deep");
        assert_eq!(text.spans().len(), 3);
    }

    #[test]
    fn test_deep_nesting_4_levels() {
        let text = render("[bold][red][italic][underline]very deep[/][/][/][/]").unwrap();
        assert_eq!(text.plain(), "very deep");
        assert_eq!(text.spans().len(), 4);
    }

    #[test]
    fn test_nested_with_explicit_close() {
        let text = render("[bold][italic]text[/italic][/bold]").unwrap();
        assert_eq!(text.plain(), "text");
        assert_eq!(text.spans().len(), 2);
    }

    #[test]
    fn nested_colors_use_opening_order_for_shared_starts_and_crossing_closes() {
        for (markup, expected) in [
            ("[red][blue]A[/]B[/]", [("A", "blue"), ("B", "red")]),
            ("[red]A[blue]B[/red][/blue]", [("A", "red"), ("B", "blue")]),
            ("[red]A[blue]B", [("A", "red"), ("B", "blue")]),
        ] {
            let text = render(markup).unwrap();
            let segments = text.render("");
            assert_eq!(segments.len(), expected.len());
            for (segment, (value, color)) in segments.iter().zip(expected) {
                assert_eq!(segment.text, value);
                assert_eq!(segment.style.as_ref(), Some(&Style::parse(color).unwrap()));
            }
        }
    }

    // --- Sibling Tags Tests ---

    #[test]
    fn test_sibling_tags() {
        let text = render("[bold]one[/][italic]two[/][underline]three[/]").unwrap();
        assert_eq!(text.plain(), "onetwothree");
        assert_eq!(text.spans().len(), 3);
    }

    #[test]
    fn test_sibling_tags_with_text_between() {
        let text = render("[bold]one[/] and [italic]two[/] and [red]three[/]").unwrap();
        assert_eq!(text.plain(), "one and two and three");
        assert_eq!(text.spans().len(), 3);
    }

    // --- Style Inheritance Tests ---

    #[test]
    fn test_style_combination_bold_red() {
        let text = render("[bold red]styled[/]").unwrap();
        assert_eq!(text.plain(), "styled");
        assert_eq!(text.spans().len(), 1);
        // Style should contain both bold and red
        let style = &text.spans()[0].style;
        assert!(style.attributes.contains(crate::style::Attributes::BOLD));
        assert!(style.color.is_some());
    }

    #[test]
    fn test_style_on_background() {
        let text = render("[red on blue]text[/]").unwrap();
        assert_eq!(text.plain(), "text");
        assert_eq!(text.spans().len(), 1);
        let style = &text.spans()[0].style;
        assert!(style.color.is_some());
        assert!(style.bgcolor.is_some());
    }

    // --- Escaping Tests ---

    #[test]
    fn test_double_backslash() {
        let text = render("\\\\[bold]text[/]").unwrap();
        // Double backslash becomes single backslash
        assert!(text.plain().contains('\\'));
        assert!(text.plain().contains("text"));
    }

    #[test]
    fn test_mixed_escaped_and_tags() {
        let text = render("\\[not tag] [bold]real tag[/]").unwrap();
        assert_eq!(text.plain(), "[not tag] real tag");
        assert_eq!(text.spans().len(), 1);
    }

    #[test]
    fn test_escaped_bracket_in_middle() {
        let text = render("[bold]hello\\[world[/]").unwrap();
        assert!(text.plain().contains("hello"));
    }

    // --- Edge Cases ---

    #[test]
    fn test_empty_string() {
        let text = render("").unwrap();
        assert_eq!(text.plain(), "");
        assert_eq!(text.spans().len(), 0);
    }

    #[test]
    fn test_only_whitespace() {
        let text = render("   ").unwrap();
        assert_eq!(text.plain(), "   ");
    }

    #[test]
    fn test_empty_tag_content() {
        // [] is not matched by the regex (requires [a-z#/@...])
        let text = render("[]").unwrap();
        assert_eq!(text.plain(), "[]");
    }

    #[test]
    fn test_unclosed_bracket() {
        // [bold without closing ] - not matched by regex
        let text = render("[bold without closing").unwrap();
        assert_eq!(text.plain(), "[bold without closing");
    }

    #[test]
    fn test_unopened_bracket() {
        // Just ] is plain text
        let text = render("text] more").unwrap();
        assert_eq!(text.plain(), "text] more");
    }

    #[test]
    fn test_invalid_style_graceful() {
        // Invalid style should not panic - tag_to_style returns default
        let text = render("[invalidstyle12345]text[/]").unwrap();
        assert_eq!(text.plain(), "text");
    }

    #[test]
    fn test_nested_brackets_in_content() {
        // Brackets inside styled text
        let text = render("[bold]hello \\[world\\][/]").unwrap();
        assert!(text.plain().contains("hello"));
    }

    // --- No Panic Tests ---

    #[test]
    fn test_no_panic_on_random_brackets() {
        // Should not panic on any input
        let inputs = [
            "[[[]]]",
            "[[[",
            "]]]",
            "[/][/][/]",
            "\\\\\\\\",
            "[bold[italic]text[/]",
            "[=value]text[/]",
            "[@handler]text[/]",
        ];

        for input in inputs {
            // Should not panic - may return Ok or Err
            let _ = render(input);
        }
    }

    #[test]
    fn test_no_panic_unicode() {
        let text = render("[bold]日本語テキスト[/]").unwrap();
        assert_eq!(text.plain(), "日本語テキスト");
    }

    #[test]
    fn test_no_panic_emoji() {
        let text = render("[red]🎉 celebration 🎉[/]").unwrap();
        assert_eq!(text.plain(), "🎉 celebration 🎉");
    }

    // --- Link and Parameter Tests ---

    #[test]
    fn test_link_with_special_chars() {
        let text = render("[link=https://example.com/path?a=1&b=2]url[/link]").unwrap();
        assert_eq!(text.plain(), "url");
    }

    #[test]
    fn test_handler_syntax() {
        // @handler(args) syntax
        let tag = parse_tag("@click(button1)");
        assert_eq!(tag.name, "@click");
        assert_eq!(tag.parameters, Some("button1".to_string()));
    }

    #[test]
    fn test_handler_syntax_malformed_parens() {
        // Malformed handler with reversed parens should not panic (bd-panic-fix)
        // Previously this caused a slice panic: paren_start + 1 > paren_end
        let tag = parse_tag("@)(");
        // Falls through to plain tag parsing since parens are reversed
        assert_eq!(tag.name, "@)(");
        assert!(tag.parameters.is_none());

        // Also test with content
        let tag2 = parse_tag("@handler)(args");
        assert_eq!(tag2.name, "@handler)(args");
        assert!(tag2.parameters.is_none());
    }

    // --- Multiple Tags Same Line ---

    #[test]
    fn test_adjacent_tags_no_space() {
        let text = render("[bold]A[/][italic]B[/][underline]C[/]").unwrap();
        assert_eq!(text.plain(), "ABC");
        assert_eq!(text.spans().len(), 3);
    }

    #[test]
    fn test_many_tags_single_line() {
        let markup = "[red]R[/][green]G[/][blue]B[/][yellow]Y[/][magenta]M[/][cyan]C[/]";
        let text = render(markup).unwrap();
        assert_eq!(text.plain(), "RGBYMC");
        assert_eq!(text.spans().len(), 6);
    }

    // --- Tag with Whitespace ---

    #[test]
    fn test_tag_with_internal_whitespace() {
        let text = render("[bold  red]styled[/]").unwrap();
        assert_eq!(text.plain(), "styled");
    }

    #[test]
    fn test_tag_trimming() {
        let tag = parse_tag("  bold  ");
        assert_eq!(tag.name, "bold");
    }

    // --- Complex Cases ---

    #[test]
    fn test_interleaved_text_and_tags() {
        let text = render("start [bold]middle[/] end").unwrap();
        assert_eq!(text.plain(), "start middle end");
    }

    #[test]
    fn test_color_hex() {
        let text = render("[#ff0000]red hex[/]").unwrap();
        assert_eq!(text.plain(), "red hex");
        // Should have a span with the color
        assert_eq!(text.spans().len(), 1);
    }

    #[test]
    fn test_render_or_plain_fallback() {
        // render_or_plain should not fail
        let text = render_or_plain("[/]");
        assert_eq!(text.plain(), "[/]"); // Falls back to plain text
    }

    #[test]
    fn test_tag_is_closing() {
        let open = Tag::new("bold", None);
        let close = Tag::new("/bold", None);
        assert!(!open.is_closing());
        assert!(close.is_closing());
    }

    #[test]
    fn test_tag_base_name() {
        let tag = Tag::new("/bold", None);
        assert_eq!(tag.base_name(), "bold");

        let tag = Tag::new("bold", None);
        assert_eq!(tag.base_name(), "bold");
    }
}
