//! Public screen viewport and style behavior.

use rich_rust::console::ConsoleOptions;
use rich_rust::measure::{Measurement, RichMeasure};
use rich_rust::renderables::Renderable;
use rich_rust::{Console, Screen, Segment, Style};

struct Raw;

impl Renderable for Raw {
    fn render(&self, _console: &Console, _options: &ConsoleOptions) -> Vec<Segment<'_>> {
        vec![Segment::new(
            "ab界z\nq\n\nnext",
            Some(Style::new().bold().link("https://example.com")),
        )]
    }
}

#[test]
fn crops_and_pads_in_terminal_cells_under_child_styles() {
    let console = Console::new();
    let base = Style::parse("on blue").unwrap();
    let raw = Raw;
    let screen = Screen::new(&raw).style(base.clone());
    for (width, height, expected) in [
        (3, 2, "ab \nq  "),
        (5, 3, "ab界z\nq    \n     "),
        (6, 5, "ab界z \nq     \n      \nnext  \n      "),
    ] {
        let options = console.options().update_dimensions(width, height);
        let frame = screen.render(&console, &options);
        assert_eq!(
            frame.iter().map(|s| s.text.as_ref()).collect::<String>(),
            expected
        );
        assert_eq!(
            frame[0].style.as_ref(),
            Some(&base.combine(&Style::new().bold().link("https://example.com")))
        );
        assert!(
            frame
                .iter()
                .any(|segment| segment.text.trim().is_empty()
                    && segment.style.as_ref() == Some(&base))
        );
        assert_eq!(
            screen.rich_measure(&console, &options),
            Measurement::exact(width)
        );
    }
}

#[test]
fn passes_allocated_dimensions_and_skips_empty_viewports() {
    struct Size;
    impl Renderable for Size {
        fn render(&self, _console: &Console, options: &ConsoleOptions) -> Vec<Segment<'_>> {
            assert_eq!(options.min_width, 4);
            assert_eq!(options.max_width, 4);
            assert_eq!(options.height, Some(2));
            assert_eq!(options.max_height, 2);
            assert_eq!((options.size.width, options.size.height), (4, 2));
            vec![Segment::plain("a")]
        }
    }
    let console = Console::builder().width(20).height(10).build();
    let screen = Screen::new(Size).application_mode(true);
    let mut options = console.options().update_width(4).update_height(3);
    options.max_height = 2;
    let frame: String = screen
        .render(&console, &options)
        .iter()
        .map(|s| s.text.as_ref())
        .collect();
    assert_eq!(frame, "a   \n\r    ");
    for (width, height) in [(0, 3), (4, 0)] {
        assert!(
            screen
                .render(&console, &options.update_dimensions(width, height))
                .is_empty()
        );
    }
}
