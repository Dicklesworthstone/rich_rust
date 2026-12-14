//! Panel captions retain one-row geometry, styled Unicode and bounded tab expansion.

use rich_rust::console::Console;
use rich_rust::measure::{Measurement, RichMeasure};
use rich_rust::renderables::{Layout, Panel, Renderable, Table, TableEntry};
use rich_rust::style::Style;
use rich_rust::text::{JustifyMethod, Text};

#[test]
fn captions_normalize_controls_and_expand_styled_unicode_tabs() {
    fn pixels(segments: Vec<rich_rust::segment::Segment<'_>>) -> Vec<(char, Option<Style>)> {
        let mut pixels = Vec::new();
        for segment in segments {
            pixels.extend(
                segment
                    .text
                    .chars()
                    .map(|character| (character, segment.style.clone())),
            );
        }
        pixels
    }

    let base = Style::parse("bold blue link https://example.com/caption").unwrap();
    let accent = Style::parse("not bold red").unwrap();
    let mut source = Text::styled("A\n界\tB\rC\u{0007}e\u{0301}", base.clone());
    source.tab_size = 4;
    source.stylize(2, 5, accent.clone());
    // Four terminal cells precede the tab, so it contributes four spaces.
    let mut normalized = Text::styled("A 界    B C e\u{0301}", base);
    normalized.stylize(2, 8, accent);
    let console = Console::builder().width(24).build();

    for alignment in [
        JustifyMethod::Left,
        JustifyMethod::Center,
        JustifyMethod::Right,
    ] {
        let frame = Panel::from_text("x")
            .ascii()
            .padding(0)
            .height(3)
            .title_align(alignment)
            .subtitle_align(alignment);
        let panel = frame.clone().title(source.clone()).subtitle(source.clone());
        let expected = frame.title(normalized.clone()).subtitle(normalized.clone());
        for width in [24, 12, 8, 5, 3, 2, 1, 24] {
            let options = console.options().update_width(width);
            let rendered = Renderable::render(&panel, &console, &options);
            let plain: String = rendered
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain.lines().count(), 3, "width {width}, {alignment:?}");
            assert!(
                plain
                    .lines()
                    .all(|line| rich_rust::cells::cell_len(line) == width),
                "width {width}, {alignment:?}: {plain:?}"
            );
            assert_eq!(
                pixels(rendered),
                pixels(Renderable::render(&expected, &console, &options)),
                "styled caption at width {width}, {alignment:?}"
            );
        }
    }
    assert_eq!(source.plain(), "A\n界\tB\rC\u{0007}e\u{0301}");
    assert_eq!(
        source.spans().len(),
        2,
        "rendering must not modify the caption"
    );
}

#[test]
fn caption_measurement_matches_fitting_and_nested_geometry() {
    let console = Console::builder().width(80).height(10).build();
    let mut title = Text::styled("界\tZ\nq", Style::new().link("https://example.com/title"));
    title.tab_size = 4;
    let frame = Panel::from_text("b")
        .ascii()
        .padding(0)
        .expand(false)
        .title(title)
        .subtitle("s\r\nx");
    let expected = "+- 界  Z q -+\n|b          |\n+-- s  x ---+\n";
    assert_eq!(
        frame.rich_measure(&console, &console.options()),
        Measurement::exact(13)
    );
    assert_eq!(frame.render_plain(80), expected);
    assert_eq!(console.export_renderable_text(&frame), expected);

    let responsive = frame.with_measurable(Text::new("b"));
    assert_eq!(
        responsive.rich_measure(&console, &console.options()),
        Measurement::exact(13)
    );
    assert_eq!(console.export_renderable_text(&responsive), expected);
    let table = Table::grid()
        .padding(0, 0)
        .with_row_cells([TableEntry::measurable(responsive)]);
    assert_eq!(
        table.rich_measure(&console, &console.options()),
        Measurement::exact(13)
    );
    assert_eq!(console.export_renderable_text(&table), expected);

    let layout = Layout::from_renderable(table);
    for width in [13, 5, 24, 13] {
        let options = console.options().update_width(width).update_height(3);
        let segments = Renderable::render(&layout, &console, &options);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain.lines().count(), 3);
        assert!(
            plain
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) == width)
        );
        assert!(!plain.contains(['\r', '\t']));
        if width == 13 {
            assert_eq!(
                plain.lines().collect::<Vec<_>>(),
                expected.lines().collect::<Vec<_>>()
            );
            let title = segments
                .iter()
                .find(|segment| segment.text.contains('界'))
                .unwrap();
            assert_eq!(
                title.style.as_ref().and_then(|style| style.link.as_deref()),
                Some("https://example.com/title")
            );
        }
    }
}

#[test]
fn caption_expansion_stays_bounded_by_visible_geometry() {
    let console = Console::builder().width(80).height(10).build();
    for (tab_size, natural_width) in [(0, 18), (1, 11), (usize::MAX, 80)] {
        let mut caption = Text::styled("\tX\n尾", Style::new().link("https://example.com/tabs"));
        caption.tab_size = tab_size;
        let panel = Panel::from_text("x")
            .ascii()
            .padding(0)
            .expand(false)
            .title(caption.clone())
            .subtitle(caption);
        assert_eq!(
            panel.rich_measure(&console, &console.options()),
            Measurement::exact(natural_width),
            "tab size {tab_size}"
        );
        for width in [0, 1, 2, 3, 5, 9, 17] {
            for height in [0, 1, 2, 3] {
                let options = console.options().update_width(width).update_height(height);
                let segments = Renderable::render(&panel, &console, &options);
                let plain: String = segments
                    .iter()
                    .map(|segment| segment.text.as_ref())
                    .collect();
                if width == 0 || height == 0 {
                    assert!(segments.is_empty());
                }
                assert!(plain.lines().count() <= height);
                assert!(
                    plain
                        .lines()
                        .all(|line| rich_rust::cells::cell_len(line) <= width)
                );
                assert!(
                    plain
                        .chars()
                        .all(|character| !character.is_control() || character == '\n')
                );
                assert!(plain.len() <= (width * 4 + 1) * height);
            }
        }
    }
}
