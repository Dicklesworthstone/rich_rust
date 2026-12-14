//! Renderable components for rich terminal output.
//!
//! This module provides high-level components for structured terminal output:
//!
//! - [`Table`]: Display data in rows and columns with borders
//! - [`Panel`]: Frame content with a title and border
//! - [`Tree`]: Hierarchical data with guide lines
//! - [`ProgressBar`] / [`Spinner`]: Visual progress indicators
//! - [`Rule`]: Horizontal divider lines
//! - [`Columns`]: Multi-column text layout
//! - [`Align`]: Text alignment utilities
//! - [`Emoji`]: Single emoji renderable (Rich-style)
//! - [`Group`]: Combine multiple renderables into one
//! - [`Styled`]: Inherited and overriding styles for arbitrary renderables
//!
//! # Examples
//!
//! ## Tables
//!
//! ```rust,ignore
//! use rich_rust::prelude::*;
//!
//! let table = Table::new()
//!     .title("Users")
//!     .add_column(Column::new("Name").style(Style::new().bold()))
//!     .add_column(Column::new("Email"))
//!     .add_row(Row::new().cell("Alice").cell("alice@example.com"))
//!     .add_row(Row::new().cell("Bob").cell("bob@example.com"));
//!
//! // Render to segments
//! for segment in table.render(80) {
//!     print!("{}", segment.text);
//! }
//! ```
//!
//! ## Panels
//!
//! ```rust,ignore
//! use rich_rust::prelude::*;
//!
//! let panel = Panel::new("Important message!")
//!     .title("Notice")
//!     .border_style(Style::new().color(Color::parse("yellow").unwrap()));
//!
//! for segment in panel.render(60) {
//!     print!("{}", segment.text);
//! }
//! ```
//!
//! ## Trees
//!
//! ```rust,ignore
//! use rich_rust::prelude::*;
//!
//! let tree = Tree::new(
//!     TreeNode::new("Root")
//!         .child(TreeNode::new("Branch A")
//!             .child(TreeNode::new("Leaf 1")))
//!         .child(TreeNode::new("Branch B")),
//! )
//! .guides(TreeGuides::Unicode);
//!
//! for segment in tree.render() {
//!     print!("{}", segment.text);
//! }
//! ```
//!
//! ## Rules (Dividers)
//!
//! ```rust,ignore
//! use rich_rust::prelude::*;
//!
//! let rule = Rule::new()
//!     .style(Style::new().color(Color::parse("blue").unwrap()));
//!
//! let titled_rule = Rule::with_title("Section Title");
//!
//! for segment in rule.render(80) {
//!     print!("{}", segment.text);
//! }
//! ```
//!
//! # Optional Features
//!
//! Additional renderables are available with feature flags:
//!
//! - **`syntax`**: [`Syntax`] - Syntax-highlighted source code
//! - **`markdown`**: [`Markdown`] - Markdown document rendering
//! - **`json`**: [`Json`] - JSON formatting with syntax highlighting

use crate::console::{Console, ConsoleOptions, PrintOptions};
use crate::segment::Segment;
use crate::text::Text;

/// Trait for objects that can be rendered to the console.
///
/// References, [`Box`], [`std::rc::Rc`], and [`std::sync::Arc`] forward
/// rendering without cloning the child or its segments. Unsized contents,
/// including strings and trait objects, retain their lifetimes and thread-safety
/// bounds.
pub trait Renderable {
    /// Render the object to a list of segments.
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>>;
}

/// Emit prepared text after layout, preserving the standalone style fallback.
fn render_prepared_text<'a>(text: &'a Text, console: Option<&Console>) -> Vec<Segment<'a>> {
    console.map_or_else(
        || text.render(""),
        |console| text.render_with_console(console, ""),
    )
}

pub mod align;
pub mod columns;
pub mod constrain;
pub mod control;
pub mod emoji;
pub mod group;
pub mod layout;
pub mod padding;
pub mod panel;
pub mod pretty;
pub mod progress;
pub mod rule;
pub mod screen;
pub mod styled;
pub mod table;
pub mod traceback;
pub mod tree;

// Re-export commonly used types
pub use align::{Align, AlignLines, AlignMethod, RenderableAlign, VerticalAlignMethod, align_text};
pub use columns::Columns;
pub use constrain::Constrain;
pub use control::Control;
pub use emoji::{Emoji, NoEmoji};
pub use group::{Group, group};
pub use layout::{Layout, LayoutMap, LayoutRegion, LayoutSplitter, Region, SharedLayout};
pub use padding::{Padding, PaddingDimensions, RenderablePadding};
pub use panel::Panel;
pub use pretty::{Inspect, InspectOptions, Pretty, PrettyOptions, inspect};
pub use progress::{
    BarColumn, BarStyle, ConfiguredColumn, DescriptionColumn, DownloadColumn, FileSizeColumn,
    MofNCompleteColumn, Progress, ProgressBar, ProgressColumn, ProgressError, ProgressIter,
    ProgressIterator, ProgressReader, ProgressWriter, Spinner, SpinnerColumn, SpinnerError,
    TaskFieldColumn, TaskId, TaskOptions, TaskProgressColumn, TaskSnapshot, TaskTotalUpdate,
    TaskUpdate, TextColumn, TextColumnError, TimeElapsedColumn, TimeRemainingColumn,
    TotalFileSizeColumn, TransferSpeedColumn,
};
pub use rule::Rule;
pub use screen::Screen;
pub use styled::Styled;
pub use table::{Cell, Column, Row, Table, TableEntry, VerticalAlign};
pub use traceback::{
    PanicHookOptions, PreviousPanicHook, Traceback, TracebackFrame, install_panic_hook,
    print_exception,
};
pub use tree::{Tree, TreeGuides, TreeNode};

impl Renderable for str {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let text = console.render_str(
            self,
            &PrintOptions {
                markup: options.markup,
                highlight: options.highlight,
                ..PrintOptions::default()
            },
        );
        <Text as Renderable>::render(&text, console, options)
            .into_iter()
            .map(Segment::into_owned)
            .collect()
    }
}

impl Renderable for String {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        self.as_str().render(console, options)
    }
}

impl<T: Renderable + ?Sized> Renderable for &T {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        (*self).render(console, options)
    }
}

impl<T: Renderable + ?Sized> Renderable for Box<T> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        T::render(self.as_ref(), console, options)
    }
}

impl<T: Renderable + ?Sized> Renderable for std::rc::Rc<T> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        T::render(self.as_ref(), console, options)
    }
}

impl<T: Renderable + ?Sized> Renderable for std::sync::Arc<T> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        T::render(self.as_ref(), console, options)
    }
}

// Phase 3+: Syntax highlighting (requires "syntax" feature)
#[cfg(feature = "syntax")]
pub mod syntax;

#[cfg(feature = "syntax")]
pub use syntax::{Syntax, SyntaxError};

#[cfg(feature = "syntax")]
impl Renderable for Syntax {
    fn render<'a>(&'a self, _console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let height = options.render_height();
        if options.max_width == 0 || height == 0 {
            return Vec::new();
        }
        let segments = if height == usize::MAX {
            self.render_for_console(options.max_width)
        } else {
            self.render_for_console_with_height(options.max_width, height)
        };
        truncate_rendered_prefix(segments, height, options.height_limit.is_some())
    }
}

// Phase 3+: Markdown rendering (requires "markdown" feature)
#[cfg(feature = "markdown")]
pub mod markdown;

#[cfg(feature = "markdown")]
pub use markdown::Markdown;

#[cfg(feature = "markdown")]
impl Renderable for Markdown {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let height = options.render_height();
        if options.max_width == 0 || height == 0 {
            return Vec::new();
        }
        truncate_rendered_prefix(
            self.render_with_theme(options.max_width, Some(console), height),
            height,
            options.height_limit.is_some(),
        )
    }
}

#[cfg(feature = "markdown")]
fn truncate_rendered_height(segments: Vec<Segment<'_>>, height: usize) -> Vec<Segment<'_>> {
    truncate_rendered_prefix(segments, height, false)
}

fn truncate_rendered_prefix(
    mut segments: Vec<Segment<'_>>,
    height: usize,
    keep_terminator: bool,
) -> Vec<Segment<'_>> {
    if height == usize::MAX {
        return segments;
    }
    let mut remaining = height;
    for (index, segment) in segments.iter_mut().enumerate() {
        if segment.is_control() {
            continue;
        }
        if let Some((end, _)) = segment.text.match_indices('\n').nth(remaining - 1) {
            let end = end + usize::from(keep_terminator);
            if end == 0 {
                segments.truncate(index);
            } else {
                segment.text = segment.text[..end].to_owned().into();
                segments.truncate(index + 1);
            }
            return segments;
        }
        remaining -= segment.text.bytes().filter(|byte| *byte == b'\n').count();
    }
    segments
}

// Phase 4: JSON rendering (requires "json" feature)
#[cfg(feature = "json")]
pub mod json;

#[cfg(feature = "json")]
pub use json::{Json, JsonError, JsonTheme};

#[cfg(feature = "json")]
impl Renderable for Json {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let width = options.max_width;
        let height = options.render_height();
        if width == 0 || height == 0 {
            return Vec::new();
        }

        let theme = JsonTheme {
            key: console.get_style("json.key"),
            string: console.get_style("json.str"),
            number: console.get_style("json.number"),
            bool_true: console.get_style("json.bool_true"),
            bool_false: console.get_style("json.bool_false"),
            null: console.get_style("json.null"),
            bracket: console.get_style("json.brace"),
            punctuation: console.get_style("json.punctuation"),
        };
        // Soft wrapping lets the terminal display a long physical line. Inserting
        // a newline here would change quoted strings and break redirected JSON.
        if options.no_wrap == Some(true)
            && options.overflow == Some(crate::text::OverflowMethod::Ignore)
        {
            let tokens = self.render_for_viewport_with_theme(
                console.tab_size(),
                usize::MAX,
                height,
                Some(&theme),
            );
            return truncate_rendered_prefix(tokens, height, false);
        }
        let tokens =
            self.render_for_viewport_with_theme(console.tab_size(), width, height, Some(&theme));
        let mut output = Vec::new();
        let mut rows = 0;
        for tokens in crate::segment::split_lines(tokens.into_iter()) {
            // Only spans from this logical line participate in folding. Keep
            // significant spaces inside quoted keys and values in their styles.
            let mut text = Text::new("");
            text.tab_size = console.tab_size();
            text.preserve_whitespace = true;
            for token in tokens {
                if let Some(style) = token.style {
                    text.append_styled(&token.text, style);
                } else {
                    text.append(&token.text);
                }
            }
            for line in text.wrap(width) {
                if rows != 0 {
                    output.push(Segment::line());
                }
                output.extend(
                    render_prepared_text(&line, Some(console))
                        .into_iter()
                        .map(Segment::into_owned),
                );
                rows += 1;
                if rows == height {
                    return output;
                }
            }
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use crate::color::ColorSystem;
    use crate::console::Console;
    use crate::renderables::Renderable;

    #[test]
    fn str_renderable_applies_console_highlighter_when_enabled() {
        let console = Console::builder()
            .force_terminal(true)
            .color_system(ColorSystem::TrueColor)
            .highlight(true)
            .build();
        let options = console.options();

        let segments = "True".render(&console, &options);
        assert!(segments.iter().any(|segment| segment.style.is_some()));

        let mut buf = Vec::new();
        console
            .print_segments_to(&mut buf, &segments)
            .expect("print_segments_to failed");
        let ansi = String::from_utf8(buf).expect("utf8");
        assert!(ansi.contains("\x1b["));
    }
}

#[cfg(test)]
mod viewport_tests {
    #[cfg(feature = "syntax")]
    mod syntax {
        use crate::color::Color;
        use crate::console::Console;
        use crate::renderables::{Renderable, Syntax};
        use crate::style::Style;

        #[test]
        fn syntax_renderable_rejects_empty_viewports_before_expanding_source() {
            let console = Console::builder().width(8).build();
            let syntax = Syntax::new("\tcontent", "rust")
                .tab_size(usize::MAX)
                .padding(usize::MAX, usize::MAX);
            for options in [
                console.options().update_width(0),
                console.options().update_height(0),
                console.options().update_dimensions(0, 0),
            ] {
                assert_eq!(Renderable::render(&syntax, &console, &options).len(), 0);
            }

            // The direct API still supports natural-width output for inline code.
            let inline = Syntax::new("x", "text");
            assert_eq!(
                inline.render(None).unwrap(),
                inline.render(Some(0)).unwrap()
            );
        }

        #[test]
        fn syntax_explicit_height_clips_rows_without_limiting_scrolling_output() {
            let console = Console::builder().width(8).build();
            let syntax = Syntax::new("first\nsecond\nthird", "rust");
            let mut options = console.options();
            options.max_height = 1;
            let scrolling: String = Renderable::render(&syntax, &console, &options)
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(scrolling, "first   \nsecond  \nthird   \n");

            let clipped: String = Renderable::render(&syntax, &console, &options.update_height(2))
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(clipped, "first   ");

            options.max_height = 3;
            let clipped: String = Renderable::render(&syntax, &console, &options.update_height(2))
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(clipped, "first   \nsecond  ");
        }

        #[test]
        fn bounded_syntax_handles_extreme_padding_and_tab_stops() {
            let console = Console::builder().width(5).build();
            let options = console.options().update_height(2);
            for (syntax, expected) in [
                (
                    Syntax::new("\tx\nnext", "text").tab_size(usize::MAX),
                    "     \nnext ",
                ),
                (
                    Syntax::new("\tx", "text")
                        .tab_size(usize::MAX)
                        .word_wrap(Some(5)),
                    "     \n     ",
                ),
                (
                    Syntax::new("hidden", "text").padding(usize::MAX, usize::MAX),
                    "     \n     ",
                ),
                (
                    Syntax::new("hidden", "text").padding(0, usize::MAX),
                    "     \n",
                ),
            ] {
                let actual: String = Renderable::render(&syntax, &console, &options)
                    .iter()
                    .map(|segment| segment.text.as_ref())
                    .collect();
                assert_eq!(actual, expected);
            }

            // A width alone is sufficient to bound a cropped tab expansion.
            let syntax = Syntax::new("\tx", "text").tab_size(usize::MAX);
            let actual: String = syntax
                .render(Some(5))
                .unwrap()
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(actual, "     \n");
        }

        #[test]
        fn bounded_syntax_preserves_wrap_boundaries_and_partial_unicode_cells() {
            let console = Console::builder().width(5).build();
            for (syntax, width, expected) in [
                (
                    Syntax::new("aa bbbbbbbbb", "text").word_wrap(Some(5)),
                    5,
                    "aa   ",
                ),
                (Syntax::new("界\tX", "text"), 3, "界 "),
                (Syntax::new("e\u{301}\tX", "text"), 2, "e\u{301} "),
                (Syntax::new("界", "text"), 1, " "),
                (Syntax::new("界x", "text").word_wrap(Some(1)), 1, " "),
                (Syntax::new("\tx", "text").indent_guides(true), 2, "│ "),
            ] {
                let options = console.options().update_dimensions(width, 1);
                let actual: String = Renderable::render(&syntax, &console, &options)
                    .iter()
                    .map(|segment| segment.text.as_ref())
                    .collect();
                assert_eq!(actual, expected);
            }
        }

        #[test]
        fn bounded_syntax_preserves_lexer_context_and_skips_hidden_expansions() {
            let console = Console::builder().width(24).build();
            let syntax = Syntax::new("/*\tcontinued\ncomment */ let x = 1;\n\thidden", "rust")
                .tab_size(usize::MAX);
            let rendered =
                Renderable::render(&syntax, &console, &console.options().update_height(2));
            let plain: String = rendered
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain, "/*                      \ncomment */ let x = 1;   ");
            for (token, expected_color) in [
                ("comment */", Color::from_rgb(117, 113, 94)),
                ("let", Color::from_rgb(102, 217, 239)),
                ("1", Color::from_rgb(174, 129, 255)),
            ] {
                let segment = rendered
                    .iter()
                    .find(|segment| segment.text == token)
                    .expect("visible tokens keep their source styles");
                assert_eq!(segment.style.as_ref().unwrap().color, Some(expected_color));
            }

            let hidden = Syntax::new("visible\n\thidden", "text")
                .tab_size(usize::MAX)
                .word_wrap(Some(24));
            let rendered =
                Renderable::render(&hidden, &console, &console.options().update_height(1));
            assert_eq!(
                rendered
                    .iter()
                    .map(|segment| segment.text.as_ref())
                    .collect::<String>(),
                "visible                 "
            );
        }

        #[test]
        fn bounded_source_ranges_remain_aligned_after_dedenting_and_expanding_tabs() {
            let console = Console::builder().width(6).build();
            let syntax = Syntax::new(
                "    omitted\r\n    界\talpha beta gamma\r\n    hidden",
                "text",
            )
            .dedent(true)
            .line_range(2..=3)
            .word_wrap(Some(6))
            .stylize_range(
                Style::new().underline().link("https://example.org/source"),
                (2, 1)..(2, 8),
            );
            let rendered =
                Renderable::render(&syntax, &console, &console.options().update_height(2));
            let plain: String = rendered
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain, "界    \nalpha ");
            let marked: String = rendered
                .iter()
                .filter(|segment| {
                    segment.style.as_ref().is_some_and(|style| {
                        style.link.as_deref() == Some("https://example.org/source")
                            && style
                                .attributes
                                .contains(crate::style::Attributes::UNDERLINE)
                    })
                })
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(marked, "  alpha");
        }
    }

    #[cfg(feature = "markdown")]
    mod markdown {
        use crate::console::Console;
        use crate::renderables::{Markdown, Renderable};
        use crate::style::Attributes;

        #[test]
        fn markdown_renderable_honors_explicit_viewports_and_preserves_styles() {
            let console = Console::builder().width(8).build();
            let markdown = Markdown::new("[first](https://example.org)  \n**second**  \nthird");
            for options in [
                console.options().update_width(0),
                console.options().update_height(0),
            ] {
                assert_eq!(Renderable::render(&markdown, &console, &options).len(), 0);
            }

            let rendered = Renderable::render(
                &markdown,
                &console,
                &console.options().update_dimensions(8, 2),
            );
            let plain: String = rendered
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain, "first   \nsecond  ");
            let first = rendered
                .iter()
                .find(|segment| segment.text == "first")
                .unwrap();
            assert_eq!(
                first.style.as_ref().unwrap().link.as_deref(),
                Some("https://example.org")
            );
            let second = rendered
                .iter()
                .find(|segment| segment.text == "second")
                .unwrap();
            assert!(
                second
                    .style
                    .as_ref()
                    .unwrap()
                    .attributes
                    .contains(Attributes::BOLD)
            );

            let mut options = console.options();
            options.max_height = 1;
            let scrolling: String = Renderable::render(&markdown, &console, &options)
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert!(scrolling.contains("third"));
            let clipped: String =
                Renderable::render(&markdown, &console, &options.update_height(3))
                    .iter()
                    .map(|segment| segment.text.as_ref())
                    .collect();
            assert_eq!(clipped, "first   ");
        }
    }
}
