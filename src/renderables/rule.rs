//! Rule - horizontal line with optional title.
//!
//! A Rule renders as a horizontal line that spans the console width,
//! optionally with a centered (or aligned) title.

use std::borrow::Cow;

use crate::cells;
use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::Renderable;
use crate::segment::Segment;
use crate::style::Style;
use crate::text::{JustifyMethod, OverflowMethod, Text};

/// A horizontal rule with optional title.
#[derive(Debug, Clone)]
pub struct Rule {
    /// Optional title text.
    title: Option<Text>,
    /// Character to use for the rule line.
    character: String,
    /// Explicit line style, replacing the active console's default when set.
    style: Option<Style>,
    /// Explicit title style, beneath the title's own styles.
    title_style: Option<Style>,
    /// Title alignment.
    align: JustifyMethod,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            title: None,
            character: String::from("\u{2500}"), // ─
            style: None,
            title_style: None,
            align: JustifyMethod::Center,
        }
    }
}

impl Rule {
    /// Create a new rule without a title.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a rule with a literal or styled title.
    ///
    /// Control characters become spaces, and tabs use the title's
    /// [`Text::tab_size`] (eight when zero). Styles and hyperlinks survive this
    /// single-line layout. Strings do not parse markup.
    #[must_use]
    pub fn with_title(title: impl Into<Text>) -> Self {
        Self {
            title: Some(title.into()),
            ..Self::default()
        }
    }

    /// Set the repeating pattern used to fill the rule's available cells.
    ///
    /// Control characters are ignored. An empty or zero-cell pattern falls
    /// back to `─`. Through a console with safe boxes enabled, non-ASCII
    /// patterns fall back to `-`.
    #[must_use]
    pub fn character(mut self, ch: impl Into<String>) -> Self {
        self.character = ch.into();
        self
    }

    /// Set the rule style, replacing the console's `rule.line` default.
    ///
    /// An explicitly empty style disables that default.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = Some(style);
        self
    }

    /// Set the title's base style, replacing the console's `rule.text` default.
    ///
    /// Styles and hyperlinks supplied by the title itself take precedence.
    /// An explicitly empty style disables the themed base.
    #[must_use]
    pub fn title_style(mut self, style: Style) -> Self {
        self.title_style = Some(style);
        self
    }

    /// Set title alignment.
    #[must_use]
    pub fn align(mut self, align: JustifyMethod) -> Self {
        self.align = align;
        self
    }

    /// Left-align the title.
    #[must_use]
    pub fn align_left(self) -> Self {
        self.align(JustifyMethod::Left)
    }

    /// Center the title.
    #[must_use]
    pub fn align_center(self) -> Self {
        self.align(JustifyMethod::Center)
    }

    /// Right-align the title.
    #[must_use]
    pub fn align_right(self) -> Self {
        self.align(JustifyMethod::Right)
    }

    /// Render the rule to segments for a given width.
    ///
    /// Standalone rendering retains bright-green lines and an unstyled title
    /// base. Printing through [`Renderable`] resolves the active console's
    /// `rule.line` and `rule.text` defaults on every draw.
    #[must_use]
    pub fn render(&self, width: usize) -> Vec<Segment<'static>> {
        self.render_with_console(width, None)
    }

    fn pattern(&self, safe: bool) -> Cow<'_, str> {
        let pattern = if self.character.chars().any(char::is_control) {
            Cow::Owned(
                self.character
                    .chars()
                    .filter(|character| !character.is_control())
                    .collect::<String>(),
            )
        } else {
            Cow::Borrowed(self.character.as_str())
        };
        if cells::cell_len(&pattern) == 0 {
            Cow::Borrowed(if safe { "-" } else { "─" })
        } else if safe && !pattern.is_ascii() {
            Cow::Borrowed("-")
        } else {
            pattern
        }
    }

    fn fill_pattern(pattern: &str, pattern_width: usize, width: usize) -> String {
        let mut result = pattern.repeat(width / pattern_width);
        let remainder = width % pattern_width;
        if remainder > 0 {
            // A partial double-width glyph becomes a space, matching the
            // shared cell-cropping contract. Do not allocate an extra full
            // pattern when an application supplies a very long pattern.
            result.push_str(&cells::set_cell_size(pattern, remainder));
        }
        result
    }

    fn prepare_title(title: &Text, base_style: &Style, width: usize) -> Text {
        let mut normalized = if title
            .plain()
            .chars()
            .any(|character| character.is_control() && character != '\t')
        {
            let mut normalized = title.blank_copy();
            normalized.append(
                &title
                    .plain()
                    .chars()
                    .map(|character| {
                        if character.is_control() && character != '\t' {
                            ' '
                        } else {
                            character
                        }
                    })
                    .collect::<String>(),
            );
            // Each replacement occupies one source character, retaining
            // Unicode span coordinates before tabs are expanded.
            for span in title.spans() {
                normalized.add_span(span.clone());
            }
            Cow::Owned(normalized)
        } else {
            Cow::Borrowed(title)
        };
        if normalized.tab_size == 0 {
            normalized.to_mut().tab_size = 8;
        }
        let style = base_style.combine(title.style());
        let mut visible = normalized
            .wrap_visible_with_remainder(
                width,
                1,
                JustifyMethod::Left,
                OverflowMethod::Crop,
                true,
                &style,
            )
            .0
            .into_iter()
            .next()
            .unwrap_or_else(|| normalized.blank_copy());
        // The bounded Text path retains one overflow character. Crop it while
        // preserving its styles on the visible half of a wide glyph. Large
        // tab stops never materialize more than the visible title prefix.
        visible.truncate(width, OverflowMethod::Crop, false);
        visible
    }

    fn render_with_console(
        &self,
        width: usize,
        console: Option<&Console>,
    ) -> Vec<Segment<'static>> {
        if width == 0 {
            return vec![Segment::line()];
        }
        let line_style = self.style.clone().unwrap_or_else(|| {
            console.map_or_else(
                || Style::parse("bright_green").unwrap_or_default(),
                |console| console.get_style("rule.line"),
            )
        });
        let title_style = self.title_style.clone().unwrap_or_else(|| {
            console.map_or_else(Style::new, |console| console.get_style("rule.text"))
        });
        let pattern = self.pattern(console.is_some_and(Console::safe_box));
        let pattern_width = cells::cell_len(&pattern);
        let mut segments = Vec::new();
        if let Some(title) = self.title.as_ref().filter(|title| !title.is_empty()) {
            let title = Self::prepare_title(title, &title_style, width);
            let title_width = title.cell_len();
            let (left_pad, right_pad) = match self.align {
                JustifyMethod::Left => (0, 1),
                JustifyMethod::Right => (1, 0),
                JustifyMethod::Center | JustifyMethod::Full | JustifyMethod::Default => (1, 1),
            };
            let title_total_width = title_width
                .saturating_add(left_pad)
                .saturating_add(right_pad);

            if title_total_width > width {
                segments.extend(
                    super::render_prepared_text(&title, console)
                        .into_iter()
                        .map(Segment::into_owned),
                );
                segments.push(Segment::line());
                return segments;
            }

            let available = width - title_total_width;
            let (left_width, right_width) = match self.align {
                JustifyMethod::Left => (0, available),
                JustifyMethod::Right => (available, 0),
                JustifyMethod::Center | JustifyMethod::Full | JustifyMethod::Default => {
                    (available / 2, available - available / 2)
                }
            };
            if left_width > 0 {
                segments.push(Segment::new(
                    Self::fill_pattern(&pattern, pattern_width, left_width),
                    Some(line_style.clone()),
                ));
            }
            if left_pad > 0 {
                segments.push(Segment::new(
                    " ".repeat(left_pad),
                    Some(title.style().clone()),
                ));
            }
            segments.extend(
                super::render_prepared_text(&title, console)
                    .into_iter()
                    .map(Segment::into_owned),
            );
            if right_pad > 0 {
                segments.push(Segment::new(
                    " ".repeat(right_pad),
                    Some(title.style().clone()),
                ));
            }
            if right_width > 0 {
                segments.push(Segment::new(
                    Self::fill_pattern(&pattern, pattern_width, right_width),
                    Some(line_style),
                ));
            }
        } else {
            segments.push(Segment::new(
                Self::fill_pattern(&pattern, pattern_width, width),
                Some(line_style),
            ));
        }

        segments.push(Segment::line());
        segments
    }

    /// Render the rule as a string (for simple output).
    #[must_use]
    pub fn render_plain(&self, width: usize) -> String {
        self.render(width)
            .into_iter()
            .map(|seg| seg.text.into_owned())
            .collect()
    }
}

impl Renderable for Rule {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        if options.render_height() == 0 {
            return Vec::new();
        }
        self.render_with_console(options.max_width, Some(console))
    }
}

/// A rule fills the width it is offered and can fit in a single terminal cell.
/// Its title does not force fitting containers to reserve a wider allocation.
impl RichMeasure for Rule {
    fn rich_measure(&self, _console: &Console, options: &ConsoleOptions) -> Measurement {
        Measurement::exact(1).with_maximum(options.max_width)
    }
}

/// Create an ASCII-safe rule.
#[must_use]
pub fn ascii_rule() -> Rule {
    Rule::new().character("-")
}

/// Create a double-line rule.
#[must_use]
pub fn double_rule() -> Rule {
    Rule::new().character("\u{2550}") // ═
}

/// Create a heavy (thick) rule.
#[must_use]
pub fn heavy_rule() -> Rule {
    Rule::new().character("\u{2501}") // ━
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rule_no_title() {
        let rule = Rule::new();
        let segments = rule.render(10);
        assert_ne!(segments.len(), 0);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains('\u{2500}')); // ─
    }

    #[test]
    fn test_rule_with_title() {
        let rule = Rule::with_title("Test");
        let segments = rule.render(20);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Test"));
        assert!(text.contains('\u{2500}')); // ─
    }

    #[test]
    fn test_rule_custom_char() {
        let rule = Rule::new().character("=");
        let segments = rule.render(10);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains('='));
    }

    #[test]
    fn test_rule_alignment() {
        let rule = Rule::with_title("X").align_left();
        let plain = rule.render_plain(20);
        // Left alignment: "X <rule chars>" - title at left edge with trailing space
        // Verify title is at the start (after trimming)
        let trimmed = plain.trim();
        assert!(
            trimmed.starts_with("X "),
            "Left-aligned title should start with 'X ', got: '{trimmed}'"
        );
        // Verify there are rule characters after the title
        assert!(trimmed.contains('─'), "Should contain rule characters");
    }

    #[test]
    fn test_ascii_rule() {
        let rule = ascii_rule();
        let segments = rule.render(10);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains('-'));
    }

    #[test]
    fn test_heavy_rule() {
        let rule = heavy_rule();
        let segments = rule.render(10);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains('\u{2501}')); // ━
    }

    #[test]
    fn test_double_rule() {
        let rule = double_rule();
        let segments = rule.render(10);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains('\u{2550}')); // ═
    }

    #[test]
    fn test_rule_width_zero() {
        let rule = Rule::new();
        let segments = rule.render(0);
        // Should handle zero width gracefully
        assert_ne!(segments.len(), 0); // At least a newline segment
    }

    #[test]
    fn test_rule_width_one() {
        let rule = Rule::new();
        let segments = rule.render(1);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        // Width 1 should produce at least one rule char
        assert!(text.contains('\u{2500}') || text.is_empty() || text == "\n");
    }

    #[test]
    fn test_rule_title_narrow_width() {
        let rule = Rule::with_title("Very Long Title Text");
        let segments = rule.render(10);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        // Should handle narrow width without panicking
        assert_ne!(text, "");
    }

    #[test]
    fn test_rule_title_insufficient_space() {
        let rule = Rule::with_title("Test");
        // Width too small for title + surrounding rules
        let segments = rule.render(5);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        // Should handle gracefully
        assert_ne!(text, "");
    }

    #[test]
    fn test_rule_right_align() {
        let rule = Rule::with_title("X").align_right();
        let plain = rule.render_plain(20);
        // Right alignment: "<rule chars> X" - title at right edge with leading space
        // Verify title is at the end (after trimming)
        let trimmed = plain.trim();
        assert!(
            trimmed.ends_with(" X"),
            "Right-aligned title should end with ' X', got: '{trimmed}'"
        );
        // Verify there are rule characters before the title
        assert!(trimmed.contains('─'), "Should contain rule characters");
    }

    #[test]
    fn test_rule_center_align() {
        let rule = Rule::with_title("Hi").align_center();
        let plain = rule.render_plain(20);
        // Title should be in center
        assert!(plain.contains(" Hi "));
    }

    #[test]
    fn test_rule_with_styled_title() {
        let title = Text::new("Styled");
        let rule = Rule::with_title(title);
        let segments = rule.render(20);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Styled"));
    }

    #[test]
    fn test_rule_multi_char() {
        // Multi-character rule string
        let rule = Rule::new().character("=-");
        let segments = rule.render(10);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("=-"));
    }

    #[test]
    fn test_rule_fills_width_no_title() {
        let rule = Rule::new();
        let segments = rule.render(10);
        // Count rule characters (excluding control segments like newline)
        let text: String = segments
            .iter()
            .filter(|s| !s.is_control())
            .map(|s| s.text.as_ref())
            .collect();
        // The rule chars are repeated to fill width, minus any trailing newline
        let rule_width = cells::cell_len(&text);
        assert!(rule_width >= 10, "Rule should fill width: got {rule_width}");
    }

    #[test]
    fn test_rule_patterns_fill_exact_cells_and_remain_on_one_row() {
        for (pattern, width, expected) in [
            ("=-", 5, "=-=-=\n"),
            ("界", 5, "界界 \n"),
            ("a界", 5, "a界a \n"),
            ("e\u{301}", 3, "e\u{301}e\u{301}e\u{301}\n"),
            ("", 3, "───\n"),
            ("\u{301}", 3, "───\n"),
            ("=\n-\t", 5, "=-=-=\n"),
            ("\r=\x1b-\x08", 5, "=-=-=\n"),
            ("\n\r\t", 3, "───\n"),
            ("界", 1, " \n"),
        ] {
            let rule = Rule::new().character(pattern);
            assert_eq!(rule.render_plain(width), expected, "pattern {pattern:?}");
            assert_eq!(cells::cell_len(expected.trim_end_matches('\n')), width);
            assert_eq!(
                Rule::with_title("").character(pattern).render_plain(width),
                expected,
            );
        }

        for (align, expected) in [
            (JustifyMethod::Left, "X =-=-=-\n"),
            (JustifyMethod::Center, "=- X =-=\n"),
            (JustifyMethod::Right, "=-=-=- X\n"),
        ] {
            assert_eq!(
                Rule::with_title("X")
                    .character("=-")
                    .align(align)
                    .render_plain(8),
                expected,
            );
        }
        assert_eq!(
            Rule::with_title("X").character("界").render_plain(8),
            "界 X 界 \n",
        );
        assert_eq!(
            Rule::with_title("X").character("").render_plain(5),
            "─ X ─\n",
        );
    }

    #[test]
    fn test_rule_single_line_titles_retain_spans_links_and_bounded_tabs() {
        let base = Style::parse("bold red link https://example.test/title").unwrap();
        let overlay = Style::parse("not bold blue link https://example.test/part").unwrap();
        let mut title = Text::styled("A\n界\tZ\rQ", base.clone());
        title.tab_size = 4;
        title.stylize(1, 4, overlay.clone());
        let original = title.clone();
        let rule = Rule::with_title(title);
        let rendered = rule.render(15);
        assert_eq!(
            rendered
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect::<String>(),
            "─ A 界    Z Q ─\n",
        );
        let replaced = rendered
            .iter()
            .find(|segment| segment.text.contains('界'))
            .unwrap();
        assert_eq!(replaced.text, " 界    ");
        assert_eq!(replaced.style, Some(base.combine(&overlay)));
        let suffix = rendered
            .iter()
            .find(|segment| segment.text == "Z Q")
            .unwrap();
        assert_eq!(suffix.style, Some(base));
        assert_eq!(rule.title.as_ref().unwrap().plain(), original.plain());
        assert_eq!(rule.title.as_ref().unwrap().spans(), original.spans());
        assert_eq!(rule.render(15), rendered);

        let mut extreme = Text::styled("x\tend", Style::new().underline());
        extreme.tab_size = usize::MAX;
        let rule = Rule::with_title(extreme);
        assert_eq!(rule.render_plain(7), "x      \n");
        assert!(
            rule.render(7)
                .iter()
                .filter(|segment| segment.text != "\n")
                .all(|segment| segment.style == Some(Style::new().underline()))
        );
        let mut zero_tab = Text::new("x\tend");
        zero_tab.tab_size = 0;
        assert_eq!(Rule::with_title(zero_tab).render_plain(9), "x       e\n");
        assert_eq!(Rule::with_title("a\x08b").render_plain(7), "─ a b ─\n");
    }

    #[test]
    fn test_rule_themes_resolve_on_each_render_and_explicit_styles_replace_defaults() {
        use crate::theme::Theme;

        let console = Console::builder()
            .width(8)
            .safe_box(false)
            .theme(
                Theme::from_style_definitions(
                    [("rule.line", "red"), ("rule.text", "bold blue")],
                    true,
                )
                .unwrap(),
            )
            .build();
        let mut title = Text::new("AB");
        title.stylize(
            0,
            1,
            Style::parse("not bold yellow link https://example.test/a").unwrap(),
        );
        let rule = Rule::with_title(title);
        let check = |line: &str, title: &str, letter: &str| {
            let rendered = Renderable::render(&rule, &console, &console.options());
            for (text, expected) in [("──", line), ("B", title), ("A", letter)] {
                let segment = rendered
                    .iter()
                    .find(|segment| segment.text == text)
                    .unwrap();
                assert_eq!(
                    segment.style,
                    Some(Style::parse(expected).unwrap()),
                    "{text}"
                );
            }
        };
        check(
            "red",
            "bold blue",
            "not bold yellow link https://example.test/a",
        );
        {
            let _theme = console.use_theme(
                Theme::from_style_definitions(
                    [("rule.line", "green"), ("rule.text", "italic cyan")],
                    true,
                )
                .unwrap(),
                true,
            );
            check(
                "green",
                "italic cyan",
                "not bold italic yellow link https://example.test/a",
            );
        }
        check(
            "red",
            "bold blue",
            "not bold yellow link https://example.test/a",
        );

        let explicit = rule.clone().style(Style::new()).title_style(Style::new());
        let rendered = Renderable::render(&explicit, &console, &console.options());
        for text in ["──", "B"] {
            let segment = rendered
                .iter()
                .find(|segment| segment.text == text)
                .unwrap();
            assert_eq!(segment.style, Some(Style::new()));
        }
        let standalone = rule.render(8);
        assert_eq!(
            standalone
                .iter()
                .find(|segment| segment.text == "──")
                .unwrap()
                .style,
            Some(Style::parse("bright_green").unwrap()),
        );
        assert_eq!(
            standalone
                .iter()
                .find(|segment| segment.text == "B")
                .unwrap()
                .style,
            Some(Style::new()),
        );

        let safe_console = Console::builder().width(5).safe_box(true).build();
        for (pattern, expected) in [("界", "-----\n"), ("", "-----\n"), ("=-", "=-=-=\n")] {
            let rule = Rule::new().character(pattern);
            let rendered = Renderable::render(&rule, &safe_console, &safe_console.options());
            assert_eq!(
                rendered
                    .iter()
                    .map(|segment| segment.text.as_ref())
                    .collect::<String>(),
                expected,
            );
        }
    }

    #[test]
    fn test_rule_measurement_and_narrow_title_contract() {
        let console = Console::builder().width(30).build();
        let rule = Rule::with_title("abcd").character("界");
        assert_eq!(console.measure(&rule, None), Measurement::exact(1));
        assert_eq!(
            console.measure(&rule, Some(console.options().update_width(0))),
            Measurement::zero(),
        );
        assert_eq!(
            console.measure(&rule, Some(console.options().update_height(0))),
            Measurement::exact(1),
        );
        assert_eq!(
            Renderable::render(&rule, &console, &console.options().update_height(0)),
            []
        );
        for (width, expected) in [
            (0, "\n"),
            (1, "a\n"),
            (4, "abcd\n"),
            (5, "abcd\n"),
            (6, " abcd \n"),
        ] {
            assert_eq!(rule.render_plain(width), expected);
        }
    }
}
