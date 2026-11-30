//! Constrain - limit the width of a renderable (Python Rich `rich.constrain` parity).
//!
//! Python Rich reference (`rich/constrain.py`):
//! - render: if width is None -> yield child; else render with `options.update_width(min(width, options.max_width))`
//! - measure: if width is not None -> `options.update_width(width)` then `Measurement.get(console, options, child)`

use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::Renderable;
use crate::segment::Segment;

/// Constrain the width of an owned or borrowed renderable in terminal cells.
///
/// Concrete children retain their type, so this wrapper is `Send + Sync`
/// whenever the child is. It can then be placed inside Live, Layout, Group,
/// Columns, tables, and trees without losing its thread-safety guarantees.
pub struct Constrain<R: ?Sized = dyn Renderable> {
    child: Box<R>,
    width: Option<usize>,
    measure: Option<fn(&R, &Console, &ConsoleOptions) -> Measurement>,
}

impl<R: ?Sized> core::fmt::Debug for Constrain<R> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Constrain")
            .field("width", &self.width)
            .field("child_measurable", &self.measure.is_some())
            .finish_non_exhaustive()
    }
}

impl<R: Renderable> Constrain<R> {
    /// Create a wrapper around an owned or borrowed renderable.
    ///
    /// If `width` is `None`, rendering passes the original options to the child.
    /// Use [`Self::new_measurable`] to preserve the child's natural measurement.
    #[must_use]
    pub fn new(renderable: R, width: Option<usize>) -> Self {
        Self::new_boxed(Box::new(renderable), width)
    }

    /// Create a wrapper that preserves the child's natural width measurement.
    ///
    /// Measuring never renders the child. Both operations use the active console
    /// and the same constrained width, including for borrowed children.
    #[must_use]
    pub fn new_measurable(renderable: R, width: Option<usize>) -> Self
    where
        R: RichMeasure,
    {
        Self {
            child: Box::new(renderable),
            width,
            measure: Some(R::rich_measure),
        }
    }
}

impl<R: Renderable + ?Sized> Constrain<R> {
    /// Create a wrapper around a boxed renderable, retaining its lifetime and
    /// any `Send + Sync` bounds on the supplied trait object.
    #[must_use]
    pub fn new_boxed(renderable: Box<R>, width: Option<usize>) -> Self {
        Self {
            child: renderable,
            width,
            measure: None,
        }
    }

    /// Set / clear the constrain width.
    #[must_use]
    pub const fn width(mut self, width: Option<usize>) -> Self {
        self.width = width;
        self
    }

    fn child_options(&self, options: &ConsoleOptions) -> ConsoleOptions {
        let Some(width) = self.width else {
            return options.clone();
        };
        let mut child_options = options.update_width(width);
        child_options.min_width = child_options.min_width.min(child_options.max_width);
        child_options.size.width = child_options.max_width;
        child_options
    }
}

impl<R: Renderable + ?Sized> Renderable for Constrain<R> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        if self.width.is_none() {
            return self.child.render(console, options);
        }
        let child_options = self.child_options(options);
        if child_options.max_width == 0 {
            return Vec::new();
        }
        self.child.render(console, &child_options)
    }
}

impl<R: Renderable + ?Sized> RichMeasure for Constrain<R> {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        let options = self.child_options(options);
        if options.max_width == 0 {
            return Measurement::zero();
        }
        self.measure.map_or_else(
            || Measurement::get(console, &options, None),
            |measure| {
                measure(self.child.as_ref(), console, &options)
                    .normalize()
                    .with_maximum(options.max_width)
                    .normalize()
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::console::Console;
    use crate::renderables::{Renderable, Rule};

    use super::*;

    #[test]
    fn constrain_none_is_passthrough() {
        let console = Console::builder().width(30).build();
        let options = console.options();
        let rule = Rule::new().character("─").style(crate::style::Style::new());

        let constrained = Constrain::new(rule.clone(), None);
        assert_eq!(
            constrained.render(&console, &options),
            Renderable::render(&rule, &console, &options)
        );
    }

    #[test]
    fn constrain_limits_width_for_render() {
        let console = Console::builder().width(30).build();
        let options = console.options();
        let rule = Rule::new().character("─").style(crate::style::Style::new());

        let constrained = Constrain::new(rule, Some(10));
        let segments = constrained.render(&console, &options);
        let plain: String = segments
            .iter()
            .filter(|s| !s.is_control())
            .map(|s| s.text.as_ref())
            .collect();
        assert_eq!(plain, "──────────\n");
    }

    #[test]
    fn borrowed_measurable_children_pack_without_losing_styles_or_natural_widths() {
        use crate::renderables::{Columns, Group, Panel, Tree};
        use crate::segment::{line_length, split_lines};
        use crate::style::Style;
        use crate::text::Text;

        let console = Console::builder().width(20).build();
        let text = Text::styled(
            "first second",
            Style::new().bold().link("https://example.com/constrained"),
        );
        let constrained = Constrain::new_measurable(&text, Some(6));
        let measure =
            |value: &dyn RichMeasure| Measurement::get(&console, &console.options(), Some(value));
        assert_eq!(measure(&constrained), Measurement::exact(6));

        let panel = Panel::default().expand(false).with_measurable(&constrained);
        assert_eq!(measure(&panel), Measurement::exact(10));
        let segments = Renderable::render(&panel, &console, &console.options());
        assert!(segments.iter().any(|segment| {
            segment.text.contains("first")
                && segment
                    .style
                    .as_ref()
                    .and_then(|style| style.link.as_deref())
                    == Some("https://example.com/constrained")
        }));
        for line in split_lines(segments.into_iter())
            .into_iter()
            .filter(|line| !line.is_empty())
        {
            assert_eq!(line_length(&line), 10);
        }

        let columns = Columns::default()
            .expand(false)
            .gutter(1)
            .push_measurable(&constrained)
            .push_measurable(Text::new("ok"));
        let output = Renderable::render(&columns, &console, &console.options());
        let lines = split_lines(output.into_iter());
        assert_eq!(lines.len(), 2);
        let first: String = lines[0]
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        let second: String = lines[1]
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(first.contains("first") && first.contains("ok"));
        assert!(second.contains("second"));
        assert!(lines.iter().all(|line| line_length(line) == 9));

        let group = Group::new().push_measurable(&constrained);
        let tree = Tree::from_measurable(&constrained);
        assert_eq!(measure(&group), Measurement::exact(6));
        assert_eq!(measure(&tree), Measurement::exact(6));
    }

    #[test]
    fn safe_owned_and_boxed_children_compose_with_live_layout_and_tables() {
        use crate::live::Live;
        use crate::renderables::{Layout, Table, TableEntry};
        use crate::text::Text;
        use std::sync::Arc;

        fn assert_send_sync<T: Send + Sync + ?Sized>(_: &T) {}

        let console = Arc::new(Console::builder().width(12).force_terminal(false).build());
        let constrained = Constrain::new_measurable(Text::new("live"), Some(4));
        assert_send_sync(&constrained);
        let layout = Layout::from_renderable(constrained);
        let options = console.options().update_dimensions(12, 2);
        let output: String = Renderable::render(&layout, &console, &options)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(output, "live        \n            ");
        let _live = Live::new(Arc::clone(&console)).renderable(layout);

        let boxed: Box<dyn Renderable + Send + Sync> = Box::new(Text::new("box"));
        let constrained = Constrain::new_boxed(boxed, Some(3));
        assert_send_sync(&constrained);
        let table = Table::grid().with_row_cells([TableEntry::renderable(constrained)]);
        let output = table.render_plain(12);
        assert!(output.contains("box"));
        assert!(
            output
                .lines()
                .all(|line| crate::cells::cell_len(line) <= 12)
        );
    }

    #[test]
    fn borrowed_local_trait_objects_and_cleared_limits_remain_passthrough() {
        use std::rc::Rc;

        struct Local<'a> {
            value: Rc<String>,
            expected_options: &'a ConsoleOptions,
        }
        impl Renderable for Local<'_> {
            fn render<'a>(&'a self, _: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
                assert!(std::ptr::eq(options, self.expected_options));
                vec![Segment::plain(self.value.as_str())]
            }
        }

        let console = Console::builder().width(20).build();
        let options = console.options().update_dimensions(20, 4);
        let local = Local {
            value: Rc::new(String::from("local data")),
            expected_options: &options,
        };
        let child: Box<dyn Renderable + '_> = Box::new(&local);
        let constrained = Constrain::new_boxed(child, Some(4)).width(None);
        let segments = constrained.render(&console, &options);
        let output: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(output, "local data");
    }

    #[test]
    fn measurement_and_rendering_share_bounded_options_without_speculative_output() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Probe<'a> {
            console: &'a Console,
            renders: AtomicUsize,
            measures: AtomicUsize,
        }
        impl Probe<'_> {
            fn check_options(&self, console: &Console, options: &ConsoleOptions) {
                assert!(std::ptr::eq(console, self.console));
                assert_eq!(
                    (options.min_width, options.max_width, options.size.width),
                    (5, 5, 5)
                );
                assert_eq!(
                    (options.height, options.max_height, options.size.height),
                    (Some(4), 4, 4)
                );
                assert_eq!(options.markup, Some(false));
            }
        }
        impl Renderable for Probe<'_> {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                self.check_options(console, options);
                self.renders.fetch_add(1, Ordering::SeqCst);
                vec![Segment::plain("abc")]
            }
        }
        impl RichMeasure for Probe<'_> {
            fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
                self.check_options(console, options);
                self.measures.fetch_add(1, Ordering::SeqCst);
                Measurement::new(3, 30)
            }
        }

        let console = Console::builder().width(20).build();
        let probe = Probe {
            console: &console,
            renders: AtomicUsize::new(0),
            measures: AtomicUsize::new(0),
        };
        let mut options = console.options().update_dimensions(20, 4);
        options.min_width = 18;
        options.markup = Some(false);
        let constrained = Constrain::new_measurable(&probe, Some(5));
        assert_eq!(
            Measurement::get(&console, &options, Some(&constrained)),
            Measurement::new(3, 5)
        );
        assert_eq!(probe.measures.load(Ordering::SeqCst), 1);
        assert_eq!(probe.renders.load(Ordering::SeqCst), 0);
        assert_eq!(
            constrained.render(&console, &options),
            [Segment::plain("abc")]
        );
        assert_eq!(probe.renders.load(Ordering::SeqCst), 1);

        let unmeasured = Constrain::new(&probe, Some(5));
        assert_eq!(
            Measurement::get(&console, &options, Some(&unmeasured)),
            Measurement::new(0, 5)
        );
        let zero = Constrain::new_measurable(&probe, Some(0));
        assert_eq!(zero.rich_measure(&console, &options), Measurement::zero());
        assert_eq!(zero.render(&console, &options).len(), 0);
        assert_eq!(probe.measures.load(Ordering::SeqCst), 1);
        assert_eq!(probe.renders.load(Ordering::SeqCst), 1);
    }
}
