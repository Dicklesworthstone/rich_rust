//! Group renderable for combining multiple renderables.
//!
//! A `Group` combines multiple renderables into a single unit that can be
//! passed to containers like Panel or Layout.
//!
//! # Example
//!
//! ```
//! use rich_rust::{Console, Text};
//! use rich_rust::renderables::{Group, Panel};
//!
//! let group = Group::new()
//!     .push_measurable(Text::new("First paragraph of text"))
//!     .push_measurable(Text::new("Second paragraph"));
//! let panel = Panel::default()
//!     .title("Grouped Content")
//!     .expand(false)
//!     .with_measurable(group);
//! Console::new().print_renderable(&panel);
//! ```
//!
//! # Fit Option
//!
//! Children always occupy successive lines. `fit(true)` (the default) measures
//! the group from its children; `fit(false)` reports the full available width.
//! Use [`Group::push_measurable`] to retain a child's natural width without
//! rendering it during measurement. Unmeasured children use the available width.

use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::segment::Segment;

use super::Renderable;

trait MeasurableRenderable: Renderable + RichMeasure {}
impl<T: Renderable + RichMeasure> MeasurableRenderable for T {}

enum GroupChild<'a> {
    Renderable(Box<dyn Renderable + Send + Sync + 'a>),
    Measurable(Box<dyn MeasurableRenderable + Send + Sync + 'a>),
}

impl GroupChild<'_> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        match self {
            Self::Renderable(child) => child.render(console, options),
            Self::Measurable(child) => child.render(console, options),
        }
    }

    fn measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        match self {
            Self::Renderable(_) => Measurement::get(console, options, None),
            Self::Measurable(child) => Measurement::get(console, options, Some(&**child)),
        }
    }
}

/// A container that groups multiple renderables together.
///
/// Group implements the Renderable trait, allowing you to combine
/// multiple renderables into a single unit. Children are rendered vertically
/// using the active console and width. Owned groups can be used in Live and
/// Layout; borrowed children are supported when their lifetimes permit it.
pub struct Group<'a> {
    /// The renderables in this group.
    children: Vec<GroupChild<'a>>,
    /// Whether measurement fits the children instead of the available width.
    fit: bool,
}

impl Default for Group<'_> {
    fn default() -> Self {
        Self {
            children: Vec::new(),
            fit: true,
        }
    }
}

impl<'a> Group<'a> {
    /// Create a new empty group.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a renderable to the group.
    ///
    /// The renderable is boxed and stored. You can add any type that
    /// implements the Renderable trait and is safe to share across threads.
    /// Use [`Self::push_measurable`] when the child's natural width is known.
    #[must_use]
    pub fn push<R: Renderable + Send + Sync + 'a>(mut self, renderable: R) -> Self {
        self.children
            .push(GroupChild::Renderable(Box::new(renderable)));
        self
    }

    /// Add an owned or borrowed child with a natural width measurement.
    ///
    /// Measurement uses the active console and never renders the child. This
    /// allows fitting panels and automatic Columns layouts to size the group.
    #[must_use]
    pub fn push_measurable<R: Renderable + RichMeasure + Send + Sync + 'a>(
        mut self,
        renderable: R,
    ) -> Self {
        self.children
            .push(GroupChild::Measurable(Box::new(renderable)));
        self
    }

    /// Add a boxed renderable to the group.
    #[must_use]
    pub fn push_boxed(mut self, renderable: Box<dyn Renderable + Send + Sync + 'a>) -> Self {
        self.children.push(GroupChild::Renderable(renderable));
        self
    }

    /// Fit the measured width to the children (default: true).
    ///
    /// With false, the group measures as the entire available width. This does
    /// not change line breaks: children are always rendered vertically.
    #[must_use]
    pub fn fit(mut self, fit: bool) -> Self {
        self.fit = fit;
        self
    }

    /// Check if the group is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.children.is_empty()
    }

    /// Return the number of items in the group.
    #[must_use]
    pub fn len(&self) -> usize {
        self.children.len()
    }
}

impl Renderable for Group<'_> {
    fn render(&self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'_>> {
        let height = options.render_height();
        if options.max_width == 0 || height == 0 {
            return Vec::new();
        }

        let mut segments = Vec::new();
        let mut row = 0usize;
        let mut needs_separator = false;

        for child in &self.children {
            let remaining = height - row;
            if remaining <= usize::from(needs_separator) {
                break;
            }
            // Flow children retain their natural height; a panel must not
            // stretch to consume the entire group's allocation.
            let child_options = options.for_flow(remaining - usize::from(needs_separator));
            let child_segments = child.render(console, &child_options);

            let has_text = child_segments
                .iter()
                .any(|segment| !segment.is_control() && !segment.text.is_empty());
            if has_text && needs_separator {
                segments.push(Segment::line());
                row += 1;
            }

            for mut segment in child_segments {
                if !segment.is_control() && !segment.text.is_empty() {
                    // Clip the combined flow, not every child independently.
                    // Keep spans and hyperlinks intact when the last visible
                    // row ends part-way through a styled multiline segment.
                    if let Some((end, _)) = segment.text.match_indices('\n').nth(height - row - 1) {
                        // Flow consumers discard a final newline sentinel.
                        // Retain this actual row terminator so an empty last
                        // visible row survives another enclosing container.
                        let end = end + usize::from(options.height_limit.is_some());
                        if end > 0 {
                            segment.text = segment.text[..end].to_owned().into();
                            segments.push(segment.into_owned());
                        }
                        return segments;
                    }
                    row += segment.text.bytes().filter(|&byte| byte == b'\n').count();
                    needs_separator = !segment.text.ends_with('\n');
                }
                segments.push(segment.into_owned());
            }
        }

        segments
    }
}

impl RichMeasure for Group<'_> {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        if !self.fit {
            return Measurement::exact(options.max_width);
        }
        self.children
            .iter()
            .fold(Measurement::zero(), |width, child| {
                width.union(&child.measure(console, options))
            })
    }
}

/// Create a group from an iterator of renderables.
///
/// This is a convenience function for creating groups from iterators.
///
/// # Example
///
/// ```
/// use rich_rust::renderables::group::group;
///
/// let items = vec!["Item 1", "Item 2", "Item 3"];
/// let g = group(items);
/// assert_eq!(g.len(), 3);
/// ```
pub fn group<'a, I, R>(iter: I) -> Group<'a>
where
    I: IntoIterator<Item = R>,
    R: Renderable + Send + Sync + 'a,
{
    let mut g = Group::new();
    for item in iter {
        g = g.push(item);
    }
    g
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Console;

    #[test]
    fn test_group_new() {
        let g: Group = Group::new();
        assert!(g.is_empty());
        assert_eq!(g.len(), 0);
    }

    #[test]
    fn test_group_add_strings() {
        let g = Group::new().push("First").push("Second").push("Third");
        assert_eq!(g.len(), 3);
    }

    #[test]
    fn test_group_render() {
        let g = Group::new().push("Line 1").push("Line 2");

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();

        assert!(text.contains("Line 1"));
        assert!(text.contains("Line 2"));
        assert!(text.contains('\n'), "should have newline between items");
    }

    #[test]
    fn test_group_render_fit_mode() {
        let g = Group::new().push("Part1").push("Part2").fit(true);

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();

        assert!(text.contains("Part1"));
        assert!(text.contains("Part2"));
        // Fit controls measurement; it never joins independent renderables.
        assert_eq!(text, "Part1\nPart2");
    }

    #[test]
    fn test_group_function() {
        let items = vec!["A", "B", "C"];
        let g = group(items);
        assert_eq!(g.len(), 3);
    }

    #[test]
    fn test_group_single_item() {
        let g = Group::new().push("Solo");
        assert_eq!(g.len(), 1);
        assert!(!g.is_empty());

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Solo"));
        // Single item should have no newlines
        assert!(!text.contains('\n'));
    }

    #[test]
    fn test_group_empty_render() {
        let g: Group = Group::new();

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        assert_eq!(segments.len(), 0);
    }

    #[test]
    fn test_group_nested() {
        let inner = Group::new().push("Inner 1").push("Inner 2");
        let outer = Group::new().push("Outer").push(inner);

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = outer.render(&console, &options);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();

        assert!(text.contains("Outer"));
        assert!(text.contains("Inner 1"));
        assert!(text.contains("Inner 2"));
    }

    #[test]
    fn test_group_push_boxed() {
        let boxed: Box<dyn Renderable + Send + Sync> = Box::new("Boxed content");
        let g = Group::new().push_boxed(boxed);
        assert_eq!(g.len(), 1);

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Boxed content"));
    }

    #[test]
    fn test_group_is_empty_after_push() {
        let g = Group::new();
        assert!(g.is_empty());

        let g2 = g.push("Item");
        assert!(!g2.is_empty());
    }

    #[test]
    fn test_group_default() {
        let g: Group = Group::default();
        assert!(g.is_empty());
        assert_eq!(g.len(), 0);
        assert!(g.fit);
    }

    #[test]
    fn test_group_fit_toggle() {
        let g = Group::new().fit(false);
        assert!(!g.fit);

        let g2 = g.fit(true);
        assert!(g2.fit);
    }

    #[test]
    fn test_group_many_items() {
        let mut g = Group::new();
        for i in 0..10 {
            g = g.push(format!("Item {i}"));
        }
        assert_eq!(g.len(), 10);

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();

        for i in 0..10 {
            assert!(text.contains(&format!("Item {i}")));
        }
    }

    #[test]
    fn test_group_fit_with_multiple() {
        // Test that fit mode works with many items
        let g = Group::new()
            .push("A")
            .push("B")
            .push("C")
            .push("D")
            .fit(true);

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();

        assert_eq!(text, "A\nB\nC\nD");
    }

    #[test]
    fn test_group_empty_items() {
        // Group with empty strings should still work
        let g = Group::new().push("").push("Middle").push("");

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Middle"));
        assert_eq!(g.len(), 3);
    }

    // =========================================================================
    // Mixed Renderable Types
    // =========================================================================

    #[test]
    fn test_group_mixed_text_and_str() {
        use crate::text::Text;

        let text_obj = Text::new("Styled text");
        let g = Group::new()
            .push("Plain string")
            .push(text_obj)
            .push("Another string");

        assert_eq!(g.len(), 3);

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(output.contains("Plain string"));
        assert!(output.contains("Styled text"));
        assert!(output.contains("Another string"));
    }

    #[test]
    fn test_group_mixed_str_and_rule() {
        use crate::renderables::Rule;

        let g = Group::new()
            .push("Header text")
            .push(Rule::new())
            .push("Footer text");

        assert_eq!(g.len(), 3);

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(output.contains("Header text"));
        assert!(output.contains("Footer text"));
        // Rule renders some characters (typically ─)
        assert!(segments.len() >= 3);
    }

    #[test]
    fn test_group_mixed_text_rule_string() {
        use crate::renderables::Rule;
        use crate::text::Text;

        let g = Group::new()
            .push(Text::new("Rich text"))
            .push(Rule::new())
            .push("Plain str".to_string());

        assert_eq!(g.len(), 3);

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(output.contains("Rich text"));
        assert!(output.contains("Plain str"));
    }

    #[test]
    fn test_group_boxed_mixed_types() {
        use crate::text::Text;

        let boxed_str: Box<dyn Renderable + Send + Sync> = Box::new("boxed str");
        let boxed_text: Box<dyn Renderable + Send + Sync> = Box::new(Text::new("boxed text"));

        let g = Group::new().push_boxed(boxed_str).push_boxed(boxed_text);
        assert_eq!(g.len(), 2);

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(output.contains("boxed str"));
        assert!(output.contains("boxed text"));
    }

    // =========================================================================
    // Width Propagation
    // =========================================================================

    #[test]
    fn test_group_width_propagation_narrow() {
        use crate::renderables::Rule;

        let g = Group::new().push(Rule::new());

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .width(20)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        // Rule should render to fit within the narrow width
        let total_width: usize = segments.iter().map(Segment::cell_length).sum();
        assert!(
            total_width <= 20,
            "Rule should fit in 20 columns, got {total_width}"
        );
    }

    #[test]
    fn test_group_width_propagation_wide() {
        use crate::renderables::Rule;

        let g = Group::new().push(Rule::new());

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .width(120)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let total_width: usize = segments.iter().map(Segment::cell_length).sum();
        // Rule should expand to fill the wider width
        assert!(
            total_width > 20,
            "Rule at width 120 should be wider than 20 chars, got {total_width}"
        );
    }

    #[test]
    fn test_group_width_update() {
        let g = Group::new().push("Short").push("Also short");

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .width(40)
            .build();
        let options = console.options();
        let narrowed = options.update_width(10);

        // Both option sets should produce valid renders
        let segs_normal = g.render(&console, &options);
        let segs_narrow = g.render(&console, &narrowed);

        assert_ne!(segs_normal.len(), 0);
        assert_ne!(segs_narrow.len(), 0);
    }

    // =========================================================================
    // Segment Joining Behavior
    // =========================================================================

    #[test]
    fn test_group_newline_segments_between_items() {
        let g = Group::new().push("A").push("B").push("C");

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);

        // Count newline segments - should have 2 (between A-B and B-C)
        let newline_count = segments.iter().filter(|s| s.text.as_ref() == "\n").count();
        assert_eq!(
            newline_count, 2,
            "Should have 2 newlines between 3 items, got {newline_count}"
        );
    }

    #[test]
    fn test_group_fit_preserves_line_boundaries() {
        let g = Group::new().push("A").push("B").push("C").fit(true);

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);

        let newline_count = segments.iter().filter(|s| s.text.as_ref() == "\n").count();
        assert_eq!(
            newline_count, 2,
            "Fit mode must preserve both child boundaries, got {newline_count}"
        );
    }

    #[test]
    fn test_group_segments_are_owned() {
        // Group's render uses into_owned() on child segments,
        // so the returned segments should have 'static-compatible lifetimes
        let g = Group::new().push("test content");

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        // Verify segments contain expected content
        let any_match = segments
            .iter()
            .any(|s| s.text.as_ref().contains("test content"));
        assert!(any_match);
    }

    #[test]
    fn test_group_segment_count_no_fit() {
        // Each push adds child segments + newline separator (except before first)
        let g = Group::new().push("X").push("Y");

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        // "X" renders to >=1 segment, then newline, then "Y" >=1 segment
        assert!(
            segments.len() >= 3,
            "Should have at least 3 segments (X + newline + Y), got {}",
            segments.len()
        );
    }

    // =========================================================================
    // Nested Groups (Extended)
    // =========================================================================

    #[test]
    fn test_group_deeply_nested() {
        let level3 = Group::new().push("L3");
        let level2 = Group::new().push("L2").push(level3);
        let level1 = Group::new().push("L1").push(level2);

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = level1.render(&console, &options);
        let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(output.contains("L1"));
        assert!(output.contains("L2"));
        assert!(output.contains("L3"));
    }

    #[test]
    fn test_group_nested_fit_modes() {
        // Both sizing modes preserve the children's vertical composition.
        let inner = Group::new().push("A").push("B").fit(true);
        let outer = Group::new().push("Before").push(inner).push("After");

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = outer.render(&console, &options);
        let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(output.contains("Before"));
        assert!(output.contains('A'));
        assert!(output.contains('B'));
        assert!(output.contains("After"));

        assert_eq!(output, "Before\nA\nB\nAfter");
        let newlines_in_outer = segments.iter().filter(|s| s.text.as_ref() == "\n").count();
        assert_eq!(newlines_in_outer, 3);
    }

    #[test]
    fn test_group_nested_empty_inner() {
        let inner: Group = Group::new(); // empty
        let outer = Group::new().push("Before").push(inner).push("After");

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = outer.render(&console, &options);
        let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(output.contains("Before"));
        assert!(output.contains("After"));
    }

    // =========================================================================
    // group() Helper Function (Extended)
    // =========================================================================

    #[test]
    fn test_group_function_empty_iter() {
        let g = group(std::iter::empty::<&str>());
        assert!(g.is_empty());
        assert_eq!(g.len(), 0);
    }

    #[test]
    fn test_group_function_single_item() {
        let g = group(std::iter::once("only"));
        assert_eq!(g.len(), 1);

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(output.contains("only"));
    }

    #[test]
    fn test_group_function_from_vec() {
        let items = vec!["one", "two", "three"];
        let g = group(items);
        assert_eq!(g.len(), 3);
    }

    #[test]
    fn test_group_function_from_owned_strings() {
        let items: Vec<String> = vec!["owned1".into(), "owned2".into()];
        let g = group(items);
        assert_eq!(g.len(), 2);

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(output.contains("owned1"));
        assert!(output.contains("owned2"));
    }

    // =========================================================================
    // Builder Chaining
    // =========================================================================

    #[test]
    fn test_group_builder_chain_returns_self() {
        // Verify that push and fit return Self for chaining
        let g = Group::new()
            .fit(false)
            .push("A")
            .push("B")
            .fit(true)
            .push("C");

        assert_eq!(g.len(), 3);
        assert!(g.fit);
    }

    #[test]
    fn test_group_push_after_fit_toggle() {
        let g = Group::new().push("Before fit").fit(true).push("After fit");

        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .build();
        let options = console.options();

        let segments = g.render(&console, &options);
        let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(output, "Before fit\nAfter fit");
    }

    #[test]
    fn fitting_groups_match_python_reference_inside_panels() {
        use crate::renderables::Panel;

        // Independently obtained from Python Rich 13.9.4:
        // Console(width=20).print(Panel(Group("small", "much longer", fit=fit),
        //                              expand=False)).
        let console = Console::builder().width(20).highlight(false).build();
        for (fit, measurement, expected) in [
            (
                true,
                Measurement::new(6, 11),
                "╭─────────────╮\n│ small       │\n│ much longer │\n╰─────────────╯\n",
            ),
            (
                false,
                Measurement::exact(20),
                "╭──────────────────╮\n│ small            │\n│ much longer      │\n╰──────────────────╯\n",
            ),
        ] {
            let group = Group::new()
                .push_measurable("small")
                .push_measurable("much longer")
                .fit(fit);
            assert_eq!(
                group.rich_measure(&console, &console.options()),
                measurement
            );
            let panel = Panel::default().expand(false).with_measurable(group);
            let output: String = Renderable::render(&panel, &console, &console.options())
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(output, expected, "fit={fit}");
        }
    }

    #[test]
    fn group_measurement_never_renders_and_respects_console_settings() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Probe(AtomicUsize);
        impl Renderable for Probe {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                panic!("measurement must not render children");
            }
        }
        impl RichMeasure for Probe {
            fn rich_measure(&self, _: &Console, options: &ConsoleOptions) -> Measurement {
                self.0.fetch_add(1, Ordering::SeqCst);
                assert!(!options.markup.unwrap());
                Measurement::new(3, 5)
            }
        }

        let probe = Probe(AtomicUsize::new(0));
        let console = Console::builder()
            .width(12)
            .markup(false)
            .tab_size(4)
            .build();
        let text = String::from("界\tx");
        let group = Group::new().push_measurable(&probe).push_measurable(&text);
        assert_eq!(
            group.rich_measure(&console, &console.options()),
            Measurement::new(3, 5)
        );
        assert_eq!(probe.0.load(Ordering::SeqCst), 1);

        let expanded = group.fit(false);
        assert_eq!(
            expanded.rich_measure(&console, &console.options()),
            Measurement::exact(12)
        );
        assert_eq!(probe.0.load(Ordering::SeqCst), 1);

        let mixed = Group::new().push_measurable("ab").push("unmeasured");
        assert_eq!(
            mixed.rich_measure(&console, &console.options()),
            Measurement::new(2, 12)
        );
        assert_eq!(
            Measurement::get(&console, &console.options().update_width(0), Some(&mixed)),
            Measurement::zero()
        );
        assert_eq!(
            Group::new().rich_measure(&console, &console.options()),
            Measurement::zero()
        );
    }

    #[test]
    fn groups_preserve_panel_boundaries_blank_rows_and_links() {
        use crate::renderables::Panel;
        use crate::style::Style;
        use crate::text::Text;

        let console = Console::builder().width(12).highlight(false).build();
        let linked = Text::styled("a\n\nb", Style::new().bold().link("https://example.com"));
        let first = Panel::default().with_renderable(&linked);
        let second = Panel::from_text("next");
        let expected: String = [&first as &dyn Renderable, &second]
            .into_iter()
            .flat_map(|child| child.render(&console, &console.options()))
            .map(|segment| segment.text.into_owned())
            .collect();
        let group = Group::new().push(&first).push(Group::new()).push(&second);
        let rendered = group.render(&console, &console.options());
        let plain: String = rendered
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, expected);
        assert_eq!(plain.lines().count(), 8);
        for character in ["a", "b"] {
            let segment = rendered
                .iter()
                .find(|segment| segment.text == character)
                .expect("styled text remains in the composed panels");
            assert_eq!(
                segment.style.as_ref().unwrap().link.as_deref(),
                Some("https://example.com")
            );
        }
    }

    #[test]
    fn groups_clip_the_combined_flow_before_rendering_hidden_children() {
        use crate::style::Style;
        use crate::text::Text;

        struct Hidden;
        impl Renderable for Hidden {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                panic!("hidden children should not be rendered");
            }
        }

        let console = Console::builder().width(20).build();
        let group = Group::new()
            .push(Text::styled(
                "first\nsecond\nthird",
                Style::new().italic().link("https://example.com"),
            ))
            .push(Hidden);
        let rendered = group.render(&console, &console.options().update_height(2));
        let plain: String = rendered
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "first\nsecond");
        for segment in rendered
            .iter()
            .filter(|segment| !segment.text.contains('\n'))
        {
            assert_eq!(
                segment.style.as_ref().unwrap().link.as_deref(),
                Some("https://example.com")
            );
        }
        assert_eq!(
            group.render(&console, &console.options().update_height(0)),
            Vec::<Segment<'_>>::new()
        );
        assert_eq!(
            group.render(&console, &console.options().update_width(0)),
            Vec::<Segment<'_>>::new()
        );

        let last_row = Group::new().push("one").push("two").push(Hidden);
        let output: String = last_row
            .render(&console, &console.options().update_height(2))
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(output, "one\ntwo");
    }

    #[test]
    fn group_children_receive_the_active_console_and_remaining_flow_height() {
        struct Probe {
            remaining: usize,
            content: &'static str,
        }
        impl Renderable for Probe {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert_eq!(console.tab_size(), 3);
                assert_eq!(options.max_width, 8);
                assert_eq!(options.max_height, 3);
                assert_eq!(options.size.height, 3);
                assert_eq!(options.height_limit, Some(self.remaining));
                assert_eq!(options.height, None);
                assert_eq!(options.markup, Some(false));
                vec![Segment::new(self.content, None)]
            }
        }
        let console = Console::builder()
            .width(8)
            .height(3)
            .tab_size(3)
            .markup(false)
            .build();
        let group = Group::new()
            .push(Probe {
                remaining: 3,
                content: "a\nb",
            })
            .push(Probe {
                remaining: 1,
                content: "c\nd",
            });
        let rendered = group.render(&console, &console.options().update_height(3));
        assert_eq!(
            rendered
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect::<String>(),
            "a\nb\nc"
        );

        let mut scrolling_options = console.options();
        scrolling_options.max_height = 1;
        let scrolling = Group::new().push("one").push("two").push("three");
        assert_eq!(
            scrolling
                .render(&console, &scrolling_options)
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect::<String>(),
            "one\ntwo\nthree"
        );
    }

    #[test]
    fn groups_compose_in_layouts_and_live_displays() {
        use crate::live::Live;
        use crate::renderables::Layout;
        use std::sync::Arc;

        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Group<'static>>();
        let console = Arc::new(
            Console::builder()
                .width(8)
                .height(3)
                .highlight(false)
                .build(),
        );
        let layout = Layout::from_renderable(Group::new().push("first").push("second"));
        let rendered = layout.render(&console, &console.options());
        assert_eq!(
            rendered
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect::<String>(),
            "first   \nsecond  \n        "
        );
        let _live = Live::new(console).renderable(Group::new().push(layout).push("status"));
    }
}
