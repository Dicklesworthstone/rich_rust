//! Apply styles to a renderable without changing its layout or measurement.
//!
//! [`Styled`] supplies an inherited style beneath the child's own styles. This
//! makes it possible to style an entire nested panel, table, or layout while
//! retaining its explicit colors, attributes, and hyperlinks. An optional
//! [`Styled::post_style`] overrides the child instead.

use std::borrow::Cow;

use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::Renderable;
use crate::segment::Segment;
use crate::style::Style;

#[derive(Debug, Clone)]
enum BaseStyle {
    Explicit(Style),
    Named(String),
}

/// Apply a base style to an owned or borrowed renderable.
///
/// The child receives the active console and the original rendering options.
/// Explicit child styles take precedence over the base, including attributes
/// disabled with `not bold` and child-specific hyperlinks. Terminal controls
/// pass through unchanged. Natural width measurement is available whenever the
/// child implements [`RichMeasure`], and never renders the child speculatively.
///
/// `Styled<R>` retains the child's `Send + Sync` bounds for Live and Layout.
///
/// ```
/// use rich_rust::prelude::*;
///
/// let panel = Panel::from_text("Ready").expand(false);
/// let styled = Styled::new(&panel, Style::parse("on blue").unwrap());
/// Console::new().print_renderable(&styled);
/// ```
#[derive(Debug, Clone)]
pub struct Styled<R> {
    child: R,
    style: BaseStyle,
    post_style: Option<Style>,
}

impl<R> Styled<R> {
    /// Apply an inherited style beneath the child's own styles.
    #[must_use]
    pub const fn new(child: R, style: Style) -> Self {
        Self {
            child,
            style: BaseStyle::Explicit(style),
            post_style: None,
        }
    }

    /// Resolve an inherited style through the active console on every render.
    ///
    /// `name` may be a theme entry or a style definition, matching
    /// [`Console::get_style`]. Scoped theme changes affect an existing wrapper;
    /// an unknown name falls back to an empty style.
    #[must_use]
    pub fn from_style_name(child: R, name: impl Into<String>) -> Self {
        Self {
            child,
            style: BaseStyle::Named(name.into()),
            post_style: None,
        }
    }

    /// Apply an overriding style after both the base and child styles.
    ///
    /// Only attributes present in this style are overridden. Unspecified
    /// colors, attributes, and hyperlinks retain their previous values.
    #[must_use]
    pub fn post_style(mut self, style: Style) -> Self {
        self.post_style = Some(style);
        self
    }
}

impl<R: Renderable> Renderable for Styled<R> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let base = match &self.style {
            BaseStyle::Explicit(style) => Cow::Borrowed(style),
            BaseStyle::Named(name) => Cow::Owned(console.get_style(name)),
        };
        let empty = Style::new();
        let has_base = !base.is_null() && base.as_ref() != &empty;
        let post = self
            .post_style
            .as_ref()
            .filter(|style| !style.is_null() && **style != empty);
        let mut segments = self.child.render(console, options);
        for segment in &mut segments {
            if segment.is_control() {
                continue;
            }
            if has_base {
                segment.style = Some(match &segment.style {
                    Some(style) => base.combine(style),
                    None => base.as_ref().clone(),
                });
            }
            if let Some(post) = post {
                segment.style = Some(match &segment.style {
                    Some(style) => style.combine(post),
                    None => post.clone(),
                });
            }
        }
        segments
    }
}

impl<R: RichMeasure> RichMeasure for Styled<R> {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        Measurement::get(console, options, Some(&self.child))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::renderables::{Columns, Layout, Panel, Table, TableEntry};
    use crate::segment::{ControlCode, ControlType, line_length, split_lines};
    use crate::style::Attributes;
    use crate::text::Text;
    use crate::theme::Theme;

    #[test]
    fn inherited_styles_match_python_rich_13_9_4() {
        // Independently rendered with Python Rich 13.9.4 Styled(Text(...)).
        let mut text = Text::styled("ok!", Style::parse("red").unwrap());
        text.stylize(
            1,
            2,
            Style::parse("not bold link https://example.org/x").unwrap(),
        );
        let styled = Styled::new(&text, Style::parse("bold blue on black").unwrap());
        let console = Console::builder().width(12).build();
        let actual = styled.render(&console, &console.options());
        let expected = [
            ("o", "bold red on black"),
            ("k", "not bold red on black link https://example.org/x"),
            ("!", "bold red on black"),
        ];
        assert_eq!(actual.len(), expected.len());
        for (actual, (text, definition)) in actual.iter().zip(expected) {
            assert_eq!(actual.text, text);
            assert_eq!(actual.style, Some(Style::parse(definition).unwrap()));
        }
        assert_eq!(text.style(), &Style::parse("red").unwrap());
    }

    #[test]
    fn post_style_overrides_only_its_own_attributes() {
        let text = Text::styled(
            "linked",
            Style::parse("bold red link https://example.org/child").unwrap(),
        );
        let styled = Styled::new(&text, Style::parse("italic on black").unwrap())
            .post_style(Style::parse("not bold green").unwrap());
        let console = Console::new();
        let actual = styled.render(&console, &console.options());
        assert_eq!(
            actual[0].style,
            Some(
                Style::parse("not bold italic green on black link https://example.org/child")
                    .unwrap()
            )
        );

        let overriding_link = styled.post_style(Style::new().link("https://example.org/override"));
        assert_eq!(
            overriding_link.render(&console, &console.options())[0]
                .style
                .as_ref()
                .unwrap()
                .link
                .as_deref(),
            Some("https://example.org/override")
        );
    }

    #[test]
    fn named_base_styles_follow_the_active_console_theme() {
        let console = Console::builder()
            .theme(Theme::from_style_definitions([("widget", "red")], true).unwrap())
            .build();
        let text = Text::styled("active", Style::new().italic());
        let styled = Styled::from_style_name(&text, "widget");
        let color = |definition: &str| {
            assert_eq!(
                styled.render(&console, &console.options())[0].style,
                Some(Style::parse(definition).unwrap())
            );
        };
        color("italic red");
        {
            let _theme = console.use_theme(
                Theme::from_style_definitions([("widget", "bold green")], true).unwrap(),
                true,
            );
            color("bold italic green");
        }
        color("italic red");

        let missing = Styled::from_style_name(&text, "missing-widget-style");
        assert_eq!(
            missing.render(&console, &console.options()),
            Renderable::render(&text, &console, &console.options())
        );
    }

    #[test]
    fn controls_and_borrowed_text_remain_intact() {
        struct Content;
        impl Renderable for Content {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                vec![
                    Segment::control(vec![ControlCode::new(ControlType::CarriageReturn)]),
                    Segment::plain("界e\u{301}"),
                    Segment::line(),
                    Segment::plain(""),
                ]
            }
        }
        let console = Console::new();
        let content = Content;
        let original = content.render(&console, &console.options());
        let styled = Styled::new(Content, Style::new().bold()).post_style(Style::new().underline());
        let output = styled.render(&console, &console.options());
        assert_eq!(output[0], original[0]);
        for (actual, original) in output.iter().zip(&original) {
            assert_eq!(actual.text, original.text);
            assert_eq!(actual.cell_length(), original.cell_length());
            assert!(matches!(actual.text, Cow::Borrowed(_)));
        }
        for segment in &output[1..] {
            let attributes = segment.style.as_ref().unwrap().attributes;
            assert!(attributes.contains(Attributes::BOLD | Attributes::UNDERLINE));
        }
        let identity = Styled::new(Content, Style::new()).post_style(Style::new());
        assert_eq!(identity.render(&console, &console.options()), original);
    }

    #[test]
    fn measurement_never_renders_and_rendering_forwards_original_options() {
        struct Probe<'a>(&'a AtomicUsize, &'a Cell<(usize, usize, Option<usize>)>);
        impl Renderable for Probe<'_> {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                self.0.fetch_add(1, Ordering::Relaxed);
                self.1
                    .set((options.max_width, options.max_height, options.height));
                assert_eq!(console.width(), 10);
                assert_eq!(options.markup, Some(false));
                vec![
                    Segment::control(vec![ControlCode::new(ControlType::CarriageReturn)]),
                    Segment::plain("probe"),
                ]
            }
        }
        impl RichMeasure for Probe<'_> {
            fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
                assert_eq!(console.width(), 10);
                assert_eq!(options.max_width, 10);
                assert_eq!(options.markup, Some(false));
                Measurement::new(3, 12)
            }
        }
        let renders = AtomicUsize::new(0);
        let seen = Cell::new((usize::MAX, usize::MAX, None));
        let styled = Styled::new(Probe(&renders, &seen), Style::new().bold());
        let console = Console::builder().width(10).markup(false).build();
        assert_eq!(console.measure(&styled, None), Measurement::new(3, 10));
        assert_eq!(renders.load(Ordering::Relaxed), 0);
        assert_eq!(
            console.measure(&styled, Some(console.options().update_width(0))),
            Measurement::zero()
        );
        assert_eq!(renders.load(Ordering::Relaxed), 0);
        // Styled must not discard controls or alter the child's viewport policy.
        for options in [
            console.options().update_width(0),
            console.options().update_height(0),
            ConsoleOptions {
                height: Some(1),
                max_height: 0,
                ..console.options()
            },
            ConsoleOptions {
                max_height: 0,
                ..console.options()
            },
        ] {
            let output = styled.render(&console, &options);
            assert_eq!(
                seen.get(),
                (options.max_width, options.max_height, options.height)
            );
            assert_eq!(output.len(), 2);
            assert_eq!(
                output[0],
                Segment::control(vec![ControlCode::new(ControlType::CarriageReturn)])
            );
            assert_eq!(output[1].text, "probe");
        }
        assert_eq!(renders.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn borrowed_styled_children_keep_natural_measurements_in_panels_and_columns() {
        let text = Text::styled("alpha beta", Style::new().link("https://example.org/item"));
        let styled = Styled::new(&text, Style::new().bold());
        let panel = Panel::default()
            .ascii()
            .expand(false)
            .with_measurable(&styled);
        let console = Console::builder().width(30).build();
        // Independent Python Rich 13.9.4 Styled and fitting Panel results.
        assert_eq!(console.measure(&styled, None), Measurement::new(5, 10));
        assert_eq!(console.measure(&panel, None), Measurement::exact(14));
        let panel_text: String = Renderable::render(&panel, &console, &console.options())
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(
            panel_text,
            "+------------+\n| alpha beta |\n+------------+\n"
        );
        let columns = Columns::default()
            .expand(false)
            .gutter(1)
            .push_measurable(&panel)
            .push_measurable(Text::new("ok"));
        let output = Renderable::render(&columns, &console, &console.options());
        let lines = split_lines(output.into_iter());
        assert!(lines.iter().all(|line| line_length(line) == 17));
        let body: String = lines[1]
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(body, "| alpha beta |   ");
        let content = lines[1]
            .iter()
            .find(|segment| segment.text.contains("alpha"))
            .unwrap();
        let style = content.style.as_ref().unwrap();
        assert!(style.attributes.contains(Attributes::BOLD));
        assert_eq!(style.link.as_deref(), Some("https://example.org/item"));
    }

    #[test]
    fn owned_styled_renderables_compose_in_tables_and_layouts() {
        fn assert_send_sync<T: Send + Sync>(_: &T) {}
        let child = Styled::new(Text::new("value"), Style::parse("bold red").unwrap());
        assert_send_sync(&child);
        let table = Table::grid().with_row_cells([TableEntry::measurable(child)]);
        let styled_table = Styled::new(table, Style::parse("on blue").unwrap());
        assert_send_sync(&styled_table);
        let layout = Layout::from_renderable(styled_table);
        let console = Console::builder().width(12).height(3).build();
        let output = layout.render(&console, &console.options());
        let lines = split_lines(output.into_iter());
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|line| line_length(line) == 12));
        let content = lines[0]
            .iter()
            .find(|segment| segment.text.contains("value"))
            .unwrap();
        assert_eq!(
            content.style,
            Some(Style::parse("bold red on blue").unwrap())
        );
    }
}
