//! Highlighters (Python Rich `rich.highlighter` parity).
//!
//! In Python Rich, a "highlighter" post-processes a `Text` instance and adds style spans
//! based on regex matches. This is used by `Console` when `highlight=True`.

use std::sync::{Arc, LazyLock};

use crate::console::Console;
use crate::style::Style;
use crate::text::{Span, Text};

/// A highlighter modifies a [`Text`] in-place by adding style spans.
///
/// This mirrors Python Rich's `Highlighter.highlight(text)` contract.
pub trait Highlighter: Send + Sync {
    /// Apply highlighting to `text`.
    fn highlight(&self, console: &Console, text: &mut Text);
}

/// A no-op highlighter.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullHighlighter;

impl Highlighter for NullHighlighter {
    fn highlight(&self, _console: &Console, _text: &mut Text) {}
}

/// An error compiling or executing a highlighter regex.
#[derive(Debug, Clone)]
pub struct HighlighterRegexError {
    pattern: String,
    message: String,
}

impl std::fmt::Display for HighlighterRegexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "highlighter regex error for {:?}: {}",
            self.pattern, self.message
        )
    }
}

impl std::error::Error for HighlighterRegexError {}

/// Regex-based highlighter, compatible with Python Rich `RegexHighlighter`.
///
/// Each regex may contain multiple *named* capture groups. For every group match,
/// a style named `{base_style}{group_name}` is retained on that range. Rendering
/// with a console resolves the name against its current theme, including names
/// that were undefined when highlighting ran. Standalone [`Text::render`] uses
/// the style captured from the highlighting console as its fallback.
///
/// Example:
/// - `base_style = "repr."`
/// - capture group name `number` -> style name `repr.number`
#[derive(Clone)]
pub struct RegexHighlighter {
    base_style: String,
    highlights: Vec<Arc<fancy_regex::Regex>>,
}

impl std::fmt::Debug for RegexHighlighter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegexHighlighter")
            .field("base_style", &self.base_style)
            .field("highlights_len", &self.highlights.len())
            .finish()
    }
}

impl RegexHighlighter {
    /// Create a new `RegexHighlighter`.
    pub fn new(
        base_style: impl Into<String>,
        highlights: &[&str],
    ) -> Result<Self, HighlighterRegexError> {
        let mut compiled: Vec<Arc<fancy_regex::Regex>> = Vec::with_capacity(highlights.len());
        for pattern in highlights {
            let re = fancy_regex::Regex::new(pattern).map_err(|e| HighlighterRegexError {
                pattern: (*pattern).to_string(),
                message: e.to_string(),
            })?;
            compiled.push(Arc::new(re));
        }
        Ok(Self {
            base_style: base_style.into(),
            highlights: compiled,
        })
    }

    /// Add a highlight regex.
    pub fn push(&mut self, pattern: &str) -> Result<(), HighlighterRegexError> {
        let re = fancy_regex::Regex::new(pattern).map_err(|e| HighlighterRegexError {
            pattern: pattern.to_string(),
            message: e.to_string(),
        })?;
        self.highlights.push(Arc::new(re));
        Ok(())
    }

    fn apply_regex(&self, console: &Console, text: &mut Text, re: &fancy_regex::Regex) {
        // Collect all style operations first, then apply them.
        // This avoids holding an immutable borrow on `text` while mutating it.
        let ops = {
            let plain = text.plain();
            if plain.is_empty() {
                return;
            }

            // Map byte indices -> char indices once (O(n)), then convert matches with O(log n).
            let char_starts: Vec<usize> = plain.char_indices().map(|(i, _)| i).collect();
            let total_chars = char_starts.len();
            let total_bytes = plain.len();

            let mut ops: Vec<Span> = Vec::new();
            let iter = re.captures_iter(plain);
            for next in iter {
                let Ok(caps) = next else {
                    break; // runtime regex error; don't take down rendering
                };

                // Skip 0 = whole match; we only care about named groups.
                for (group_index, group_name) in re.capture_names().enumerate() {
                    let Some(name) = group_name else {
                        continue;
                    };
                    if group_index == 0 {
                        continue;
                    }
                    let Some(m) = caps.get(group_index) else {
                        continue;
                    };

                    let byte_start = m.start();
                    let byte_end = m.end();
                    if byte_start >= byte_end || byte_start > total_bytes || byte_end > total_bytes
                    {
                        continue;
                    }

                    let char_start = char_starts.binary_search(&byte_start).unwrap_or_else(|x| x);
                    let char_end = if byte_end == total_bytes {
                        total_chars
                    } else {
                        char_starts.binary_search(&byte_end).unwrap_or_else(|x| x)
                    };

                    if char_start >= char_end {
                        continue;
                    }

                    let style_name = format!("{}{}", self.base_style, name);
                    let fallback = console.get_style(&style_name);
                    ops.push(Span::with_deferred_style(
                        char_start,
                        char_end,
                        style_name,
                        fallback,
                        Style::null(),
                    ));
                }
            }
            ops
        }; // immutable borrow on `text` released here

        for span in ops {
            text.add_span(span);
        }
    }
}

impl Highlighter for RegexHighlighter {
    fn highlight(&self, console: &Console, text: &mut Text) {
        for re in &self.highlights {
            self.apply_regex(console, text, re);
        }
    }
}

// Patterns from Python Rich `rich.highlighter.ReprHighlighter` (as shipped with Rich 13.x).
// We intentionally compile them with fancy-regex to preserve look-around semantics.
const REPR_HIGHLIGHTS: &[&str] = &[
    r"(?P<tag_start><)(?P<tag_name>[-\w.:|]*)(?P<tag_contents>[\w\W]*)(?P<tag_end>>)",
    r#"(?P<attrib_name>[\w_]{1,50})=(?P<attrib_value>"?[\w_]+"?)?"#,
    // Rust regex character classes can nest: escape each literal bracket once.
    r"(?P<brace>[\[\]{}()])",
    concat!(
        r"(?P<ipv4>[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3})",
        r"|(?P<ipv6>([A-Fa-f0-9]{1,4}::?){1,7}[A-Fa-f0-9]{1,4})",
        r"|(?P<eui64>(?:[0-9A-Fa-f]{1,2}-){7}[0-9A-Fa-f]{1,2}|(?:[0-9A-Fa-f]{1,2}:){7}[0-9A-Fa-f]{1,2}|(?:[0-9A-Fa-f]{4}\.){3}[0-9A-Fa-f]{4})",
        r"|(?P<eui48>(?:[0-9A-Fa-f]{1,2}-){5}[0-9A-Fa-f]{1,2}|(?:[0-9A-Fa-f]{1,2}:){5}[0-9A-Fa-f]{1,2}|(?:[0-9A-Fa-f]{4}\.){2}[0-9A-Fa-f]{4})",
        r"|(?P<uuid>[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12})",
        r"|(?P<call>[\w.]*?)\(",
        r"|\b(?P<bool_true>True)\b|\b(?P<bool_false>False)\b|\b(?P<none>None)\b",
        r"|(?P<ellipsis>\.\.\.)",
        r"|(?P<number_complex>(?<!\w)(?:\-?[0-9]+\.?[0-9]*(?:e[-+]?\d+?)?)(?:[-+](?:[0-9]+\.?[0-9]*(?:e[-+]?\d+)?))?j)",
        r"|(?P<number>(?<!\w)\-?[0-9]+\.?[0-9]*(e[-+]?\d+?)?\b|0x[0-9a-fA-F]*)",
        r"|(?P<path>\B(/[-\w._+]+)*\/)(?P<filename>[-\w._+]*)?",
        // Exclude both a preceding literal backslash and a Unicode word character.
        r#"|(?<![\\\w])(?P<str>b?'''.*?(?<!\\)'''|b?'.*?(?<!\\)'|b?""".*?(?<!\\)"""|b?".*?(?<!\\)")"#,
        r"|(?P<url>(file|https|http|ws|wss)://[-0-9a-zA-Z$_+!`(),.?/;:&=%#~@]*)",
    ),
];

/// Default "repr" highlighter, mirroring Python Rich `ReprHighlighter`.
#[derive(Debug, Clone)]
pub struct ReprHighlighter {
    inner: RegexHighlighter,
}

impl Default for ReprHighlighter {
    fn default() -> Self {
        let inner =
            RegexHighlighter::new("repr.", REPR_HIGHLIGHTS).unwrap_or_else(|_| RegexHighlighter {
                base_style: "repr.".to_string(),
                highlights: Vec::new(),
            });
        Self { inner }
    }
}

impl Highlighter for ReprHighlighter {
    fn highlight(&self, console: &Console, text: &mut Text) {
        self.inner.highlight(console, text);
    }
}

// Consume each complete string in the same expression as all other tokens, so
// braces and keywords inside strings cannot acquire unrelated styles. The outer
// string capture precedes the key capture: json.key overlays json.str rather
// than losing the string style's explicit attribute resets.
const JSON_HIGHLIGHTS: &[&str] = &[concat!(
    r#"(?<![\\\w])(?P<str>(?P<key>"(?:\\[^\r\n]|[^"\\\x00-\x1F])*"(?=[ \t\r\n]*:))|"(?:\\[^\r\n]|[^"\\\x00-\x1F])*")"#,
    r"|(?P<brace>[\[\]{}])",
    r"|\b(?P<bool_true>true)\b|\b(?P<bool_false>false)\b|\b(?P<null>null)\b",
    r"|(?P<number>(?<![\w.+-])-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?(?![\w.+-]))",
)];

static JSON_HIGHLIGHTER: LazyLock<RegexHighlighter> = LazyLock::new(|| {
    RegexHighlighter::new("json.", JSON_HIGHLIGHTS)
        .expect("built-in JSON highlighter regex must be valid")
});

/// Highlight JSON text and log snippets without parsing or rewriting their source.
///
/// Strings, object keys, numbers, booleans, null, and object/array delimiters use
/// the theme's `json.*` styles. Keys are quoted strings followed by a colon,
/// optionally separated by JSON whitespace (space, tab, carriage return, newline).
/// Escaped quotes and backslashes remain part of their string, and token spans
/// use character offsets, including for Unicode text.
///
/// This is a lexical highlighter, not a JSON validator. It also works on snippets
/// and does not require the `json` feature. It preserves the input and existing
/// styles and links, adding token styles on top. When printing raw JSON through
/// a [`Console`], disable markup and emoji replacement to preserve its source:
///
/// ```rust
/// use rich_rust::{Console, JsonHighlighter};
///
/// let console = Console::builder()
///     .markup(false)
///     .emoji(false)
///     .highlighter(JsonHighlighter::new())
///     .build();
/// console.print(r#"{"message": "[info] :warning:", "ok": true, "count": 42}"#);
/// ```
#[derive(Debug, Default, Clone, Copy)]
pub struct JsonHighlighter;

impl JsonHighlighter {
    /// Create a JSON highlighter. Compiled token expressions are shared.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Highlighter for JsonHighlighter {
    fn highlight(&self, console: &Console, text: &mut Text) {
        JSON_HIGHLIGHTER.highlight(console, text);
    }
}

// Python Rich 13.9.4 rich/highlighter.py, ISO8601Highlighter. Keep the
// component captures in source order: date/time styles are applied before
// their more specific components. Python's `$` also accepts a final LF;
// consume that optional terminator outside every capture to preserve its
// behavior with Rust regex end anchors. The conditional separator expression
// is split into its two equivalent alternatives to avoid conditional groups.
const ISO8601_HIGHLIGHTS: &[&str] = &[
    // Calendar month, basic calendar date, and ordinal date.
    r"\A(?P<year>[0-9]{4})-(?P<month>1[0-2]|0[1-9])\n?\z",
    r"\A(?P<date>(?P<year>[0-9]{4})(?P<month>1[0-2]|0[1-9])(?P<day>3[01]|0[1-9]|[12][0-9]))\n?\z",
    r"\A(?P<date>(?P<year>[0-9]{4})-?(?P<day>36[0-6]|3[0-5][0-9]|[12][0-9]{2}|0[1-9][0-9]|00[1-9]))\n?\z",
    // Week and week-day dates retain upstream's independently optional hyphens.
    r"\A(?P<date>(?P<year>[0-9]{4})-?W(?P<week>5[0-3]|[1-4][0-9]|0[1-9]))\n?\z",
    r"\A(?P<date>(?P<year>[0-9]{4})-?W(?P<week>5[0-3]|[1-4][0-9]|0[1-9])-?(?P<day>[1-7]))\n?\z",
    // Hours/minutes, basic hours/minutes/seconds, and time-zone designators.
    r"\A(?P<time>(?P<hour>2[0-3]|[01][0-9]):?(?P<minute>[0-5][0-9]))\n?\z",
    r"\A(?P<time>(?P<hour>2[0-3]|[01][0-9])(?P<minute>[0-5][0-9])(?P<second>[0-5][0-9]))\n?\z",
    r"\A(?P<timezone>Z|[+-](?:2[0-3]|[01][0-9])(?::?[0-5][0-9])?)\n?\z",
    r"\A(?P<time>(?P<hour>2[0-3]|[01][0-9])(?P<minute>[0-5][0-9])(?P<second>[0-5][0-9]))(?P<timezone>Z|[+-](?:2[0-3]|[01][0-9])(?::?[0-5][0-9])?)\n?\z",
    // A space-separated date/time is either entirely basic or entirely extended.
    r"\A(?P<date>(?P<year>[0-9]{4})(?P<month>1[0-2]|0[1-9])(?P<day>3[01]|0[1-9]|[12][0-9])) (?P<time>(?P<hour>2[0-3]|[01][0-9])(?P<minute>[0-5][0-9])(?P<second>[0-5][0-9]))\n?\z",
    r"\A(?P<date>(?P<year>[0-9]{4})(?P<hyphen>-)(?P<month>1[0-2]|0[1-9])-(?P<day>3[01]|0[1-9]|[12][0-9])) (?P<time>(?P<hour>2[0-3]|[01][0-9]):(?P<minute>[0-5][0-9]):(?P<second>[0-5][0-9]))\n?\z",
    // XML Schema date, time, and dateTime forms. Fractions intentionally use
    // upstream's distinct `frac` (time) and `ms` (dateTime) theme names.
    r"\A(?P<date>(?P<year>-?(?:[1-9][0-9]*)?[0-9]{4})-(?P<month>1[0-2]|0[1-9])-(?P<day>3[01]|0[1-9]|[12][0-9]))(?P<timezone>Z|[+-](?:2[0-3]|[01][0-9]):[0-5][0-9])?\n?\z",
    r"\A(?P<time>(?P<hour>2[0-3]|[01][0-9]):(?P<minute>[0-5][0-9]):(?P<second>[0-5][0-9])(?P<frac>\.[0-9]+)?)(?P<timezone>Z|[+-](?:2[0-3]|[01][0-9]):[0-5][0-9])?\n?\z",
    r"\A(?P<date>(?P<year>-?(?:[1-9][0-9]*)?[0-9]{4})-(?P<month>1[0-2]|0[1-9])-(?P<day>3[01]|0[1-9]|[12][0-9]))T(?P<time>(?P<hour>2[0-3]|[01][0-9]):(?P<minute>[0-5][0-9]):(?P<second>[0-5][0-9])(?P<ms>\.[0-9]+)?)(?P<timezone>Z|[+-](?:2[0-3]|[01][0-9]):[0-5][0-9])?\n?\z",
];

static ISO8601_HIGHLIGHTER: LazyLock<RegexHighlighter> = LazyLock::new(|| {
    RegexHighlighter::new("iso8601.", ISO8601_HIGHLIGHTS)
        .expect("built-in ISO8601 highlighter regexes must be valid")
});

/// Highlight a complete date, time, or timestamp using Python Rich's ISO8601 forms.
///
/// The entire input must match one supported form, apart from an optional final
/// line feed. Embedded timestamps, surrounding spaces, and multiple lines do
/// not match. The original source, existing styles, and hyperlinks are preserved.
/// This highlighter is available with default features.
///
/// Supported forms match Python Rich 13.9.4:
///
/// - Calendar months (`2008-08`), basic dates (`20080830`), ordinal dates
///   (`2008-243`, `2008243`), and week/week-day dates (`2008-W35`, `2008W356`).
/// - Hours/minutes (`17:21`, `1721`), basic times (`172159`, `172159+07`), and
///   standalone zones (`Z`, `+07`, `-0700`, `+07:00`).
/// - Space-separated dates/times (`20080830 172159`, `2008-08-30 17:21:59`),
///   requiring consistent basic or extended separators and no time zone.
/// - Extended XML Schema dates, times, and `T`-separated timestamps
///   (`2008-08-30`, `01:45:36.123`, `2008-08-30T01:45:36.123Z`). These accept
///   optional `Z` or `+HH:MM`/`-HH:MM` zones; dates also accept negative or
///   expanded years. Fractions require a period and one or more ASCII digits.
///
/// Numeric ranges are checked, but calendar validity is not: `2023-02-31` and
/// `2023-366` still receive styles. Unsupported forms include leap seconds,
/// `24:00`, comma fractions, and basic `T`-separated timestamps. This is lexical
/// highlighting, not date parsing or complete ISO8601 validation.
///
/// The active theme's `iso8601.date`, `iso8601.time`, and `iso8601.timezone`
/// styles provide the default colors. Optional `year`, `month`, `week`, `day`,
/// `hour`, `minute`, `second`, `frac`, `ms`, and `hyphen` styles under the same
/// prefix override their containing date/time spans. `frac` styles fractions
/// in standalone times; `ms` styles fractions in timestamps. Calendar months
/// expose only `year` and `month`, so they need those optional styles to show
/// colors. Style names remain attached to the highlighted text and resolve
/// against the rendering console's active theme, including scoped themes.
///
/// ```rust
/// use rich_rust::{Console, ISO8601Highlighter};
///
/// let console = Console::builder()
///     .highlighter(ISO8601Highlighter::new())
///     .build();
/// console.print("2026-12-11T09:30:00.125-05:00");
/// ```
#[derive(Debug, Default, Clone, Copy)]
pub struct ISO8601Highlighter;

impl ISO8601Highlighter {
    /// Create an ISO8601 highlighter. Compiled expressions are shared.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Highlighter for ISO8601Highlighter {
    fn highlight(&self, console: &Console, text: &mut Text) {
        ISO8601_HIGHLIGHTER.highlight(console, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_repr_highlighter_patterns_compile() {
        for pattern in REPR_HIGHLIGHTS {
            fancy_regex::Regex::new(pattern).unwrap_or_else(|err| {
                std::panic::panic_any(format!(
                    "ReprHighlighter pattern failed to compile: {pattern:?}: {err}"
                ))
            });
        }
    }

    #[test]
    fn test_repr_highlighter_applies_named_styles() {
        let console = Console::new();
        let mut text = Text::new("True False None 123 0xFF 'hi' (x) ...");
        ReprHighlighter::default().highlight(&console, &mut text);

        let repr_true = console.get_style("repr.bool_true");
        let repr_false = console.get_style("repr.bool_false");
        let repr_none = console.get_style("repr.none");
        let repr_number = console.get_style("repr.number");
        let repr_str = console.get_style("repr.str");
        let repr_brace = console.get_style("repr.brace");
        let repr_ellipsis = console.get_style("repr.ellipsis");

        let styles: Vec<Style> = text.spans().iter().map(|s| s.style.clone()).collect();
        assert!(styles.contains(&repr_true));
        assert!(styles.contains(&repr_false));
        assert!(styles.contains(&repr_none));
        assert!(styles.contains(&repr_number));
        assert!(styles.contains(&repr_str));
        assert!(styles.contains(&repr_brace));
        assert!(styles.contains(&repr_ellipsis));
    }

    fn style_ranges(text: &Text, style: &Style) -> Vec<(usize, usize)> {
        text.spans()
            .iter()
            .filter(|span| &span.style == style)
            .map(|span| (span.start, span.end))
            .collect()
    }

    fn character_styles(segments: &[crate::segment::Segment<'_>]) -> Vec<Style> {
        segments
            .iter()
            .flat_map(|segment| {
                std::iter::repeat_n(
                    segment.style.clone().unwrap_or_default(),
                    segment.text.chars().count(),
                )
            })
            .collect()
    }

    #[test]
    fn test_regex_highlighter_reuses_names_without_changing_snapshot_fallbacks() {
        use crate::theme::Theme;

        let console = Console::builder()
            .theme(Theme::from_style_definitions([("custom.word", "bold red")], false).unwrap())
            .build();
        let base = Style::new().underline().link("https://example.com/source");
        let mut text = Text::new("é");
        text.set_style(base.clone());
        RegexHighlighter::new("custom.", &[r"(?P<word>é)"])
            .unwrap()
            .highlight(&console, &mut text);
        let original_spans = text.spans().to_vec();
        let snapshot = vec![base.combine(&console.get_style("custom.word"))];

        assert_eq!(text.spans().len(), 1);
        assert_eq!(text.spans()[0].style_definition(), Some("custom.word"));
        assert_eq!(character_styles(&text.render("")), snapshot);
        assert_eq!(
            character_styles(&text.render_with_console(&console, "")),
            snapshot
        );

        {
            let _theme = console.use_theme(
                Theme::from_style_definitions([("custom.word", "not bold blue")], false).unwrap(),
                true,
            );
            let themed = vec![base.combine(&console.get_style("custom.word"))];
            assert_eq!(
                character_styles(&text.render_with_console(&console, "")),
                themed
            );
            assert_eq!(character_styles(&text.render("")), snapshot);

            {
                let _replacement = console.use_theme(Theme::new(None, false), false);
                assert_eq!(
                    character_styles(&text.render_with_console(&console, "")).as_slice(),
                    std::slice::from_ref(&base)
                );
                assert_eq!(character_styles(&text.render("")), snapshot);
            }

            assert_eq!(
                character_styles(&text.render_with_console(&console, "")),
                themed
            );
        }

        let other_console = Console::builder()
            .theme(Theme::from_style_definitions([("custom.word", "italic green")], false).unwrap())
            .build();
        assert_eq!(
            character_styles(&text.render_with_console(&other_console, "")),
            [base.combine(&other_console.get_style("custom.word"))]
        );
        assert_eq!(
            character_styles(&text.render_with_console(&console, "")),
            snapshot
        );
        assert_eq!(character_styles(&text.render("")), snapshot);
        assert_eq!(text.spans(), original_spans.as_slice());
    }

    #[test]
    fn test_regex_highlighter_preserves_unicode_capture_and_regex_order() {
        use crate::theme::Theme;

        const SOURCE: &str = "🙂界éα 42";
        let console = Console::builder()
            .theme(
                Theme::from_style_definitions(
                    [
                        ("unicode.outer", "bold red"),
                        ("unicode.inner", "not bold green"),
                        ("unicode.later", "italic blue"),
                    ],
                    false,
                )
                .unwrap(),
            )
            .build();
        let base = Style::new().underline().link("https://example.com/source");
        let overlay = Style::new().dim().link("https://example.com/marked");
        let mut text = Text::new(SOURCE);
        text.set_style(base.clone());
        text.stylize(2, 4, overlay.clone());
        RegexHighlighter::new(
            "unicode.",
            &[r"(?P<outer>界(?P<inner>éα))", r"(?P<later>🙂界é)"],
        )
        .unwrap()
        .highlight(&console, &mut text);

        let captures: Vec<_> = text
            .spans()
            .iter()
            .filter_map(|span| {
                span.style_definition()
                    .map(|name| (name, span.start, span.end))
            })
            .collect();
        assert_eq!(
            captures,
            [
                ("unicode.outer", 1, 4),
                ("unicode.inner", 2, 4),
                ("unicode.later", 0, 3),
            ]
        );
        let expected = |console: &Console| {
            let outer = console.get_style("unicode.outer");
            let inner = console.get_style("unicode.inner");
            let later = console.get_style("unicode.later");
            let marked = base.combine(&overlay);
            vec![
                base.combine(&later),
                base.combine(&outer).combine(&later),
                marked.combine(&outer).combine(&inner).combine(&later),
                marked.combine(&outer).combine(&inner),
                base.clone(),
                base.clone(),
                base.clone(),
            ]
        };
        let snapshot = expected(&console);
        assert_eq!(character_styles(&text.render("")), snapshot);
        assert_eq!(
            character_styles(&text.render_with_console(&console, "")),
            snapshot
        );
        {
            let _theme = console.use_theme(
                Theme::from_style_definitions(
                    [
                        ("unicode.outer", "yellow"),
                        ("unicode.inner", "not italic cyan"),
                        ("unicode.later", "dim magenta"),
                    ],
                    false,
                )
                .unwrap(),
                false,
            );
            assert_eq!(
                character_styles(&text.render_with_console(&console, "")),
                expected(&console)
            );
            assert_eq!(character_styles(&text.render("")), snapshot);
        }
        assert_eq!(text.plain(), SOURCE);
        assert_eq!(text.spans()[0], Span::new(2, 4, overlay));
    }

    #[test]
    fn test_unknown_highlighter_capture_keeps_graphemes_until_its_name_is_defined() {
        use crate::theme::Theme;

        const SOURCE: &str = "👩‍💻";
        let console = Console::new();
        let base = Style::new().bold().link("https://example.com/grapheme");
        let mut text = Text::new(SOURCE);
        text.set_style(base.clone());
        RegexHighlighter::new("custom.", &[r"(?P<later>👩)"])
            .unwrap()
            .highlight(&console, &mut text);
        let original_spans = text.spans().to_vec();
        assert_eq!(text.spans().len(), 1);
        assert_eq!(text.spans()[0].style_definition(), Some("custom.later"));
        assert_eq!((text.spans()[0].start, text.spans()[0].end), (0, 1));
        assert_eq!(text.spans()[0].style, Style::default());

        let plain = Text::styled(SOURCE, base.clone());
        let assert_inert = || {
            for segments in [text.render(""), text.render_with_console(&console, "")] {
                assert_eq!(segments, plain.render(""));
                assert_eq!(segments.len(), 1);
                assert_eq!(segments[0].cell_length(), text.cell_len());
                assert_eq!(
                    console.encode_to_string(&segments),
                    console.encode_to_string(&plain.render(""))
                );
            }
        };
        assert_inert();
        {
            let _theme = console.use_theme(
                Theme::from_style_definitions([("custom.later", "blue")], false).unwrap(),
                false,
            );
            let segments = text.render_with_console(&console, "");
            assert_eq!(segments.len(), 2);
            assert_eq!(segments[0].text, "👩");
            assert_eq!(segments[1].text, "\u{200d}💻");
            assert_eq!(
                segments[0].style,
                Some(base.combine(&console.get_style("custom.later")))
            );
            assert_eq!(segments[1].style, Some(base.clone()));
            assert_eq!(text.render(""), plain.render(""));
        }
        assert_inert();
        assert_eq!(text.spans(), original_spans.as_slice());
    }

    #[test]
    fn test_builtin_highlighters_retheme_already_highlighted_text() {
        use crate::theme::Theme;

        let console = Console::new();
        let repr = ReprHighlighter::default();
        let json = JsonHighlighter::new();
        let iso = ISO8601Highlighter::new();
        let cases: [(&dyn Highlighter, &str, &str); 3] = [
            (&repr, "42", "repr.number"),
            (&json, "42", "json.number"),
            (&iso, "Z", "iso8601.timezone"),
        ];
        for (highlighter, source, name) in cases {
            let mut text = Text::new(source);
            highlighter.highlight(&console, &mut text);
            assert_eq!(text.spans().len(), 1);
            assert_eq!(text.spans()[0].style_definition(), Some(name));
            let snapshot = character_styles(&text.render(""));
            let _theme = console.use_theme(
                Theme::from_style_definitions([(name, "bold yellow")], false).unwrap(),
                false,
            );
            assert_eq!(
                character_styles(&text.render_with_console(&console, "")),
                vec![Style::parse("bold yellow").unwrap(); source.chars().count()]
            );
            assert_eq!(character_styles(&text.render("")), snapshot);
        }
    }

    #[test]
    fn test_iso8601_exact_component_spans_match_python_rich_13_9_4() {
        use crate::theme::Theme;

        type ExpectedSpans = &'static [(&'static str, usize, usize)];

        const NAMES: &[&str] = &[
            "date", "time", "timezone", "year", "month", "week", "day", "hour", "minute", "second",
            "frac", "ms", "hyphen",
        ];
        let theme = Theme::new(
            Some(
                NAMES
                    .iter()
                    .map(|name| {
                        (
                            format!("iso8601.{name}"),
                            Style::new().link(format!("https://example.com/iso/{name}")),
                        )
                    })
                    .collect(),
            ),
            false,
        );
        let console = Console::builder().theme(theme).build();
        // Independently extracted with Python re from the official Rich 13.9.4
        // ISO8601Highlighter patterns. Named captures are kept in group order,
        // including nested component captures and the first extended hyphen.
        let cases: &[(&str, ExpectedSpans)] = &[
            ("2008-08", &[("year", 0, 4), ("month", 5, 7)]),
            (
                "20080830",
                &[
                    ("date", 0, 8),
                    ("year", 0, 4),
                    ("month", 4, 6),
                    ("day", 6, 8),
                ],
            ),
            ("2008-243", &[("date", 0, 8), ("year", 0, 4), ("day", 5, 8)]),
            ("2008243", &[("date", 0, 7), ("year", 0, 4), ("day", 4, 7)]),
            (
                "2008-W35",
                &[("date", 0, 8), ("year", 0, 4), ("week", 6, 8)],
            ),
            ("2008W35", &[("date", 0, 7), ("year", 0, 4), ("week", 5, 7)]),
            (
                "2008-W35-6",
                &[
                    ("date", 0, 10),
                    ("year", 0, 4),
                    ("week", 6, 8),
                    ("day", 9, 10),
                ],
            ),
            (
                "2008W356",
                &[
                    ("date", 0, 8),
                    ("year", 0, 4),
                    ("week", 5, 7),
                    ("day", 7, 8),
                ],
            ),
            ("17:21", &[("time", 0, 5), ("hour", 0, 2), ("minute", 3, 5)]),
            ("1721", &[("time", 0, 4), ("hour", 0, 2), ("minute", 2, 4)]),
            (
                "172159",
                &[
                    ("time", 0, 6),
                    ("hour", 0, 2),
                    ("minute", 2, 4),
                    ("second", 4, 6),
                ],
            ),
            ("Z", &[("timezone", 0, 1)]),
            ("+07", &[("timezone", 0, 3)]),
            ("-0700", &[("timezone", 0, 5)]),
            ("+07:00", &[("timezone", 0, 6)]),
            (
                "172159+07",
                &[
                    ("time", 0, 6),
                    ("hour", 0, 2),
                    ("minute", 2, 4),
                    ("second", 4, 6),
                    ("timezone", 6, 9),
                ],
            ),
            (
                "172159Z",
                &[
                    ("time", 0, 6),
                    ("hour", 0, 2),
                    ("minute", 2, 4),
                    ("second", 4, 6),
                    ("timezone", 6, 7),
                ],
            ),
            (
                "20080830 172159",
                &[
                    ("date", 0, 8),
                    ("year", 0, 4),
                    ("month", 4, 6),
                    ("day", 6, 8),
                    ("time", 9, 15),
                    ("hour", 9, 11),
                    ("minute", 11, 13),
                    ("second", 13, 15),
                ],
            ),
            (
                "2008-08-30 17:21:59",
                &[
                    ("date", 0, 10),
                    ("year", 0, 4),
                    ("hyphen", 4, 5),
                    ("month", 5, 7),
                    ("day", 8, 10),
                    ("time", 11, 19),
                    ("hour", 11, 13),
                    ("minute", 14, 16),
                    ("second", 17, 19),
                ],
            ),
            (
                "2008-08-30",
                &[
                    ("date", 0, 10),
                    ("year", 0, 4),
                    ("month", 5, 7),
                    ("day", 8, 10),
                ],
            ),
            (
                "-12008-08-30+07:00",
                &[
                    ("date", 0, 12),
                    ("year", 0, 6),
                    ("month", 7, 9),
                    ("day", 10, 12),
                    ("timezone", 12, 18),
                ],
            ),
            (
                "01:45:36",
                &[
                    ("time", 0, 8),
                    ("hour", 0, 2),
                    ("minute", 3, 5),
                    ("second", 6, 8),
                ],
            ),
            (
                "01:45:36.123+07:00",
                &[
                    ("time", 0, 12),
                    ("hour", 0, 2),
                    ("minute", 3, 5),
                    ("second", 6, 8),
                    ("frac", 8, 12),
                    ("timezone", 12, 18),
                ],
            ),
            (
                "2008-08-30T01:45:36.123Z",
                &[
                    ("date", 0, 10),
                    ("year", 0, 4),
                    ("month", 5, 7),
                    ("day", 8, 10),
                    ("time", 11, 23),
                    ("hour", 11, 13),
                    ("minute", 14, 16),
                    ("second", 17, 19),
                    ("ms", 19, 23),
                    ("timezone", 23, 24),
                ],
            ),
        ];

        for &(source, expected) in cases {
            for ending in ["", "\n"] {
                let source = format!("{source}{ending}");
                let mut text = Text::new(&source);
                ISO8601Highlighter::new().highlight(&console, &mut text);
                let actual: Vec<_> = text
                    .spans()
                    .iter()
                    .map(|span| {
                        let definition = span.style_definition().unwrap();
                        assert_eq!(span.style, console.get_style(definition));
                        let name = definition.strip_prefix("iso8601.").unwrap();
                        (name, span.start, span.end)
                    })
                    .collect();
                assert_eq!(actual, expected, "{source:?}");
                assert_eq!(text.plain(), source);
            }
        }
    }

    #[test]
    fn test_iso8601_range_edges_and_lexical_not_calendar_validation() {
        let console = Console::new();
        for source in [
            "0000-01-01",
            "9999-12-31",
            "12345-12-31Z",
            "-0001-01-01",
            "2024-001",
            "2024-366",
            "2024W01",
            "2024-W53-7",
            "2024W53-7",
            "2024-W537",
            "00:00",
            "23:59",
            "2024",
            "000000",
            "235959",
            "+00",
            "-23:59",
            "+2359",
            "00:00:00.0Z",
            "23:59:59.1234567890123456789-23:59",
            "235959+2359",
            "2024-12-31T23:59:59.9+00:00",
            // These are intentionally lexical matches, not valid calendar dates.
            "2023-02-29",
            "2023-02-31",
            "2023-366",
            "2021-W53-7",
        ] {
            let mut text = Text::new(source);
            ISO8601Highlighter::new().highlight(&console, &mut text);
            assert!(!text.spans().is_empty(), "{source:?}");
            assert_eq!(text.plain(), source);
        }

        // Optional components remain semantic spans without adding a color
        // until a rendering console defines their names.
        let mut month = Text::new("2024-12");
        ISO8601Highlighter::new().highlight(&console, &mut month);
        let components: Vec<_> = month
            .spans()
            .iter()
            .map(|span| (span.style_definition(), span.start, span.end))
            .collect();
        assert_eq!(
            components,
            [(Some("iso8601.year"), 0, 4), (Some("iso8601.month"), 5, 7)]
        );
        assert!(
            month
                .spans()
                .iter()
                .all(|span| span.style == Style::default())
        );
        assert!(
            character_styles(&month.render(""))
                .iter()
                .all(|style| style == &Style::default())
        );
        assert!(
            character_styles(&month.render_with_console(&console, ""))
                .iter()
                .all(|style| style == &Style::default())
        );
    }

    #[test]
    fn test_iso8601_rejects_invalid_ranges_unsupported_forms_and_unicode_boundaries() {
        let console = Console::new();
        let inherited = Style::new().italic().link("https://example.com/original");
        for source in [
            "",
            "2024-00",
            "2024-13",
            "2024-00-01",
            "2024-13-01",
            "2024-01-00",
            "2024-01-32",
            "2024-000",
            "2024-367",
            "2024-W00",
            "2024-W54",
            "2024-W01-0",
            "2024-W01-8",
            "24:00",
            "23:60",
            "23:59:60",
            "+24",
            "+23:60",
            "23:59:59.",
            "23:59:59,123",
            "172159.1",
            "2008-08-30T24:00:00",
            "20080830 17:21:59",
            "2008-08-30 172159",
            "20080830T172159Z",
            "2008-08-30T17:21",
            "2008-08-30t17:21:59z",
            "2008-08-30 17:21:59Z",
            "2008-08-30T17:21:59+07",
            "23:59:59+07",
            "2008-8-30",
            "+12008-08-30",
            "02008-08-30",
            "2024-01-01+0000",
            "2008-08-30\r\n",
            "2008-08-30\n\n",
            " 2008-08-30",
            "2008-08-30 ",
            "at 2008-08-30T17:21:59Z",
            "2008-08-30\n17:21:59",
            "界2008-08-30",
            "2008-08-30🙂",
            "2008-08-30\u{301}",
            "٢٠٠٨-08-30",
            "２００８-08-30",
        ] {
            let mut text = Text::styled(source, inherited.clone());
            let original_spans = text.spans().to_vec();
            ISO8601Highlighter::new().highlight(&console, &mut text);
            assert_eq!(text.spans(), original_spans, "{source:?}");
            assert_eq!(text.plain(), source);
            assert_eq!(text.len(), source.chars().count());
            assert_eq!(text.style(), &inherited);
        }
    }

    #[test]
    fn test_iso8601_component_precedence_scoped_themes_and_existing_links() {
        use crate::style::Attributes;
        use crate::theme::Theme;

        const SOURCE: &str = "2024-12-31T23:59:58.123-05:30";
        let console = Console::new();
        let highlighter = ISO8601Highlighter::new();
        let inherited = Style::new()
            .bold()
            .italic()
            .underline()
            .link("https://example.com/timestamp");
        let mut text = Text::styled(SOURCE, inherited.clone());
        text.stylize(11, 13, Style::new().link("https://example.com/hour"));
        let original_spans = text.spans().to_vec();
        {
            let _theme = console.use_theme(
                Theme::from_style_definitions(
                    [
                        ("iso8601.year", "not bold green"),
                        ("iso8601.ms", "dim red"),
                    ],
                    false,
                )
                .unwrap(),
                true,
            );
            highlighter.highlight(&console, &mut text);
            assert_eq!(text.plain(), SOURCE);
            assert_eq!(text.style(), &inherited);
            assert_eq!(&text.spans()[..original_spans.len()], original_spans);

            let mut position = 0;
            for segment in text.render("") {
                let style = segment.style.as_ref().unwrap();
                for _ in segment.text.chars() {
                    assert!(style.attributes.contains(Attributes::ITALIC));
                    assert!(style.attributes.contains(Attributes::UNDERLINE));
                    assert_eq!(
                        style.link.as_deref(),
                        Some(if (11..13).contains(&position) {
                            "https://example.com/hour"
                        } else {
                            "https://example.com/timestamp"
                        })
                    );
                    if position < 4 {
                        assert_eq!(style.color, console.get_style("iso8601.year").color);
                        assert!(!style.attributes.contains(Attributes::BOLD));
                    } else if position < 10 {
                        assert_eq!(style.color, console.get_style("iso8601.date").color);
                    } else if (11..19).contains(&position) {
                        assert_eq!(style.color, console.get_style("iso8601.time").color);
                    } else if (19..23).contains(&position) {
                        assert_eq!(style.color, console.get_style("iso8601.ms").color);
                        assert!(style.attributes.contains(Attributes::DIM));
                    } else if position >= 23 {
                        assert_eq!(style.color, console.get_style("iso8601.timezone").color);
                    }
                    position += 1;
                }
            }
            assert_eq!(position, SOURCE.len());
        }

        // All components retain their names; the default snapshot supplies
        // concrete styles for only date, time, and timezone.
        let mut restored = Text::new(SOURCE);
        highlighter.highlight(&console, &mut restored);
        assert_eq!(restored.spans().len(), 10);
        assert_eq!(
            restored
                .spans()
                .iter()
                .filter(|span| span.style != Style::default())
                .count(),
            3
        );
        assert_eq!(
            style_ranges(&restored, &console.get_style("iso8601.date")),
            [(0, 10)]
        );
        assert_eq!(
            style_ranges(&restored, &console.get_style("iso8601.time")),
            [(11, 23)]
        );
        assert_eq!(
            style_ranges(&restored, &console.get_style("iso8601.timezone")),
            [(23, 29)]
        );
    }

    #[test]
    fn test_iso8601_console_print_options_and_logger_integration() {
        use crate::console::PrintOptions;
        use crate::logging::RichLogger;
        use crate::segment::Segment;

        const SOURCE: &str = "2026-12-11T09:30:00.125-05:00";
        let console = Console::builder()
            .width(80)
            .highlighter(crate::ISO8601Highlighter::new())
            .file(Box::new(std::io::sink()))
            .build()
            .shared();
        let assert_output = |segments: &[Segment<'_>]| {
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain.trim_end(), SOURCE);
            for (name, expected) in [
                ("iso8601.date", 0..10),
                ("iso8601.time", 11..23),
                ("iso8601.timezone", 23..29),
            ] {
                let color = console.get_style(name).color;
                let mut actual = Vec::new();
                let mut position = 0;
                for segment in segments {
                    let end = position + segment.text.chars().count();
                    if segment
                        .style
                        .as_ref()
                        .is_some_and(|style| style.color == color)
                    {
                        actual.extend(position..end);
                    }
                    position = end;
                }
                assert_eq!(actual, expected.collect::<Vec<_>>(), "{name}");
            }
        };
        assert_output(&console.capture_segments(|console| console.print(SOURCE)));

        let override_console = Console::new();
        let options =
            PrintOptions::new().with_highlighter(crate::prelude::ISO8601Highlighter::new());
        let rendered = override_console.render_str(SOURCE, &options);
        assert_eq!(rendered.plain(), SOURCE);
        assert_eq!(rendered.spans().len(), 10);
        assert_eq!(
            rendered
                .spans()
                .iter()
                .filter(|span| span.style != Style::default())
                .count(),
            3
        );
        assert_eq!(
            style_ranges(&rendered, &override_console.get_style("iso8601.date")),
            [(0, 10)]
        );
        assert_eq!(
            style_ranges(&rendered, &override_console.get_style("iso8601.time")),
            [(11, 23)]
        );
        assert_eq!(
            style_ranges(&rendered, &override_console.get_style("iso8601.timezone")),
            [(23, 29)]
        );
        let disabled = override_console.render_str(SOURCE, &options.with_highlight(false));
        assert_eq!(disabled.plain(), SOURCE);
        assert_eq!(disabled.spans(), []);

        let logger = RichLogger::new(Arc::clone(&console))
            .show_time(false)
            .show_level(false)
            .show_path(false)
            .keywords(Vec::new())
            .highlighter(ISO8601Highlighter::new());
        let record = log::Record::builder()
            .args(format_args!("2026-12-11T09:30:00.125-05:00"))
            .level(log::Level::Info)
            .build();
        assert_output(&console.capture_segments(|_| log::Log::log(&logger, &record)));
    }

    #[test]
    fn test_json_highlighter_patterns_compile() {
        RegexHighlighter::new("json.", JSON_HIGHLIGHTS).unwrap();
    }

    #[test]
    fn test_json_highlighter_exact_token_spans_and_unicode() {
        let console = Console::new();
        let source = "界🙂 {\"é\": [true, false, null, -1.25E+3, \"[true] 42\"]}";
        let mut text = Text::new(source);
        JsonHighlighter::new().highlight(&console, &mut text);

        assert_eq!(text.plain(), source);
        for (name, expected) in [
            ("json.brace", vec![(3, 4), (9, 10), (50, 51), (51, 52)]),
            ("json.str", vec![(4, 7), (39, 50)]),
            ("json.key", vec![(4, 7)]),
            ("json.bool_true", vec![(10, 14)]),
            ("json.bool_false", vec![(16, 21)]),
            ("json.null", vec![(23, 27)]),
            ("json.number", vec![(29, 37)]),
        ] {
            assert_eq!(
                style_ranges(&text, &console.get_style(name)),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn test_json_highlighter_escaped_strings_and_key_whitespace() {
        let console = Console::new();
        for source in [
            "\"\"",
            r#""a\"b""#,
            r#""ends\\""#,
            r#""\\\": true""#,
            r#""\u0041\n\t\/""#,
        ] {
            let mut text = Text::new(source);
            JsonHighlighter::new().highlight(&console, &mut text);
            assert_eq!(text.plain(), source);
            assert_eq!(
                style_ranges(&text, &console.get_style("json.str")),
                [(0, source.chars().count())],
                "{source:?}"
            );
            assert_eq!(style_ranges(&text, &console.get_style("json.key")), []);
            assert_eq!(
                style_ranges(&text, &console.get_style("json.bool_true")),
                []
            );
        }

        for whitespace in ["", " ", "\t", "\r", "\n", " \t\r\n"] {
            let source = format!("\"é\\\"key\"{whitespace}: false");
            let mut text = Text::new(&source);
            JsonHighlighter::new().highlight(&console, &mut text);
            assert_eq!(text.plain(), source);
            assert_eq!(
                style_ranges(&text, &console.get_style("json.str")),
                [(0, 8)]
            );
            assert_eq!(
                style_ranges(&text, &console.get_style("json.key")),
                [(0, 8)]
            );
        }

        for whitespace in ["\u{00a0}", "\u{000b}", "\u{000c}"] {
            let source = format!("\"key\"{whitespace}:");
            let mut text = Text::new(source);
            JsonHighlighter::new().highlight(&console, &mut text);
            assert_eq!(style_ranges(&text, &console.get_style("json.key")), []);
        }
    }

    #[test]
    fn test_json_highlighter_number_and_keyword_boundaries() {
        let console = Console::new();
        let highlighter = JsonHighlighter::new();
        for source in ["0", "-0", "42", "-12.5", "0.125", "1e9", "1E-9", "-2.5e+10"] {
            let mut text = Text::new(source);
            highlighter.highlight(&console, &mut text);
            assert_eq!(
                style_ranges(&text, &console.get_style("json.number")),
                [(0, source.len())],
                "{source:?}"
            );
        }
        for source in [
            "01",
            "-01",
            "+1",
            ".5",
            "1.",
            "1e",
            "1e+",
            "1e-",
            "0xFF",
            "1.2.3",
            "1-2",
            "item42",
            "42items",
            "界42",
            "42界",
            "٣3",
            "true0",
            "false1",
            "null0",
            "false_name",
            "nullish",
            "true界",
            "界false",
            "NULL",
            "True",
            "False",
        ] {
            let mut text = Text::new(source);
            highlighter.highlight(&console, &mut text);
            assert!(text.spans().is_empty(), "{source:?}: {:?}", text.spans());
        }
    }

    #[test]
    fn test_json_highlighter_preserves_existing_styles_and_links() {
        use crate::style::Attributes;

        let console = Console::new();
        let source = r#"{"é":"🙂"}"#;
        let inherited = Style::new()
            .bold()
            .italic()
            .underline()
            .link("https://example.com/source");
        let mut text = Text::styled(source, inherited.clone());
        text.stylize(5, 8, Style::new().dim().link("https://example.com/value"));
        let original_spans = text.spans().to_vec();
        JsonHighlighter::new().highlight(&console, &mut text);

        assert_eq!(text.plain(), source);
        assert_eq!(text.style(), &inherited);
        assert_eq!(
            &text.spans()[..original_spans.len()],
            original_spans.as_slice()
        );
        let mut position = 0;
        for segment in text.render("") {
            let style = segment.style.as_ref().unwrap();
            for _ in segment.text.chars() {
                assert!(style.attributes.contains(Attributes::UNDERLINE));
                if (5..8).contains(&position) {
                    assert_eq!(style.link.as_deref(), Some("https://example.com/value"));
                    assert_eq!(style.color, console.get_style("json.str").color);
                    assert!(style.attributes.contains(Attributes::DIM));
                    assert!(!style.attributes.contains(Attributes::BOLD));
                    assert!(!style.attributes.contains(Attributes::ITALIC));
                } else {
                    assert_eq!(style.link.as_deref(), Some("https://example.com/source"));
                }
                if (1..4).contains(&position) {
                    assert_eq!(style.color, console.get_style("json.key").color);
                    assert!(style.attributes.contains(Attributes::BOLD));
                    assert!(!style.attributes.contains(Attributes::ITALIC));
                }
                position += 1;
            }
        }
        assert_eq!(position, source.chars().count());
    }

    #[test]
    fn test_json_highlighter_console_options_and_logger_preserve_raw_source() {
        use crate::console::PrintOptions;
        use crate::logging::RichLogger;
        use crate::segment::Segment;
        use crate::theme::Theme;

        const SOURCE: &str = r#"界🙂 {"é": "[info] :warning:", "ok": true, "n": -2E3}"#;
        let console = Console::builder()
            .width(80)
            .markup(false)
            .emoji(false)
            .highlighter(crate::JsonHighlighter::new())
            .theme(
                Theme::from_style_definitions(
                    [
                        ("json.key", "blue"),
                        ("json.str", "green"),
                        ("json.number", "cyan"),
                        ("json.bool_true", "yellow"),
                        ("json.brace", "red"),
                    ],
                    false,
                )
                .unwrap(),
            )
            .file(Box::new(std::io::sink()))
            .build()
            .shared();
        let assert_output = |segments: &[Segment<'_>]| {
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain.trim_end(), SOURCE);
            for (name, ranges) in [
                ("json.key", vec![(4, 7), (29, 33), (41, 44)]),
                ("json.str", vec![(9, 27)]),
                ("json.bool_true", vec![(35, 39)]),
                ("json.number", vec![(46, 50)]),
                ("json.brace", vec![(3, 4), (50, 51)]),
            ] {
                let color = console.get_style(name).color;
                let mut actual = Vec::new();
                let mut position = 0;
                for segment in segments {
                    let end = position + segment.text.chars().count();
                    if segment
                        .style
                        .as_ref()
                        .is_some_and(|style| style.color == color)
                    {
                        actual.extend(position..end);
                    }
                    position = end;
                }
                let expected: Vec<usize> = ranges
                    .into_iter()
                    .flat_map(|(start, end)| start..end)
                    .collect();
                assert_eq!(actual, expected, "{name}");
            }
        };

        assert_output(&console.capture_segments(|console| console.print(SOURCE)));

        // Per-call highlighting also works on a console using its default repr
        // highlighter. This exercises the prelude export without the json feature.
        let override_console = Console::builder().emoji(false).build();
        let options = PrintOptions::new()
            .with_markup(false)
            .with_highlighter(crate::prelude::JsonHighlighter::new());
        let rendered = override_console.render_str(SOURCE, &options);
        assert_eq!(rendered.plain(), SOURCE);
        assert_eq!(
            style_ranges(&rendered, &override_console.get_style("json.key")),
            [(4, 7), (29, 33), (41, 44)]
        );

        let logger = RichLogger::new(Arc::clone(&console))
            .show_time(false)
            .show_level(false)
            .show_path(false)
            .keywords(Vec::new())
            .highlighter(JsonHighlighter::new());
        let record = log::Record::builder()
            .args(format_args!(
                "界🙂 {{\"é\": \"[info] :warning:\", \"ok\": true, \"n\": -2E3}}"
            ))
            .level(log::Level::Info)
            .build();
        assert_output(&console.capture_segments(|_| log::Log::log(&logger, &record)));
    }

    #[test]
    fn test_repr_highlighter_brackets_are_literals_not_nested_classes() {
        let console = Console::new();
        let mut text = Text::new("界🙂 \\[α] {β} (γ)");
        ReprHighlighter::default().highlight(&console, &mut text);

        // Character offsets, independently of UTF-8 bytes. The backslash is
        // ordinary text; all six delimiters receive the brace style.
        assert_eq!(
            style_ranges(&text, &console.get_style("repr.brace")),
            [(4, 5), (6, 7), (8, 9), (10, 11), (12, 13), (14, 15)]
        );
    }

    #[test]
    fn test_repr_highlighter_string_boundaries_and_unicode_offsets() {
        let console = Console::new();
        let highlighter = ReprHighlighter::default();
        let string_style = console.get_style("repr.str");
        // These ranges were checked against Python's Rich string expression.
        // Isolated cases prevent a false opening quote from consuming a later
        // example's closing quote and hiding the boundary error.
        let cases: &[(&str, &[(usize, usize)])] = &[
            ("'hi'", &[(0, 4)]),
            (r#""hi""#, &[(0, 4)]),
            ("b'hi'", &[(0, 5)]),
            (r#"b"hi""#, &[(0, 5)]),
            ("word'hi'", &[]),
            (r#"word"hi""#, &[]),
            ("w'hi'", &[]),
            ("_2'hi'", &[]),
            ("7'hi'", &[]),
            ("界'hi'", &[]),
            ("é'hi'", &[]),
            ("α'hi'", &[]),
            ("٣'hi'", &[]),
            (r"\'hi'", &[]),
            ("ab'hi'", &[]),
            ("界b'hi'", &[]),
            ("🙂'hi'", &[(1, 5)]),
            ("界🙂 'café'", &[(3, 9)]),
            ("='hi'", &[(1, 5)]),
            (r#""a\"b""#, &[(0, 6)]),
            ("'''a ' b'''", &[(0, 11)]),
            ("b'''hi'''", &[(0, 9)]),
            ("\"unterminated", &[]),
            ("'one' 'two'", &[(0, 5), (6, 11)]),
        ];
        for &(source, expected) in cases {
            let mut text = Text::new(source);
            highlighter.highlight(&console, &mut text);
            assert_eq!(text.plain(), source);
            assert_eq!(style_ranges(&text, &string_style), expected, "{source:?}");
        }
    }

    #[test]
    fn test_repr_highlighter_console_pretty_and_logger_use_corrected_styles() {
        use crate::logging::RichLogger;
        use crate::renderables::{Pretty, Renderable};
        use crate::segment::Segment;
        use crate::theme::Theme;

        const SOURCE: &str = "界🙂 \\[word'not'] 'ok'";
        struct LiteralDebug;
        impl std::fmt::Debug for LiteralDebug {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(SOURCE)
            }
        }

        let console = Console::builder()
            .width(40)
            .markup(false)
            .highlight(true)
            .theme(
                Theme::from_style_definitions(
                    [("repr.brace", "red"), ("repr.str", "green")],
                    false,
                )
                .unwrap(),
            )
            .file(Box::new(std::io::sink()))
            .build()
            .shared();
        let brace_style = console.get_style("repr.brace");
        let string_style = console.get_style("repr.str");
        let assert_output = |segments: &[Segment<'_>]| {
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain.trim_end(), SOURCE);
            let mut brace_positions = Vec::new();
            let mut string_positions = Vec::new();
            let mut position = 0;
            for segment in segments {
                let end = position + segment.text.chars().count();
                if let Some(style) = &segment.style {
                    if style.color == brace_style.color {
                        brace_positions.extend(position..end);
                    } else if style.color == string_style.color {
                        string_positions.extend(position..end);
                    }
                }
                position = end;
            }
            assert_eq!(brace_positions, [4, 14]);
            assert_eq!(string_positions, [16, 17, 18, 19]);
        };

        assert_output(&console.capture_segments(|console| console.print(SOURCE)));
        let value = LiteralDebug;
        let pretty = Pretty::new(&value).compact(true);
        assert_output(&pretty.render(&console, &console.options()));

        let logger = RichLogger::new(Arc::clone(&console))
            .show_time(false)
            .show_level(false)
            .show_path(false)
            .keywords(Vec::new());
        let record = log::Record::builder()
            .args(format_args!("界🙂 \\[word'not'] 'ok'"))
            .level(log::Level::Info)
            .build();
        assert_output(&console.capture_segments(|_| log::Log::log(&logger, &record)));
    }

    #[test]
    fn test_null_highlighter_noop() {
        let console = Console::new();
        let mut text = Text::new("123");
        NullHighlighter.highlight(&console, &mut text);
        assert_eq!(text.spans().len(), 0);
    }
}
