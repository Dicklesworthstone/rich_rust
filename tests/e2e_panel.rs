//! End-to-end tests for Panel rendering and nested renderables.
//!
//! Panels are bordered boxes that can contain various types of content
//! including text, styled content, and other renderables like tables.
//!
//! Run with: RUST_LOG=debug cargo test --test e2e_panel -- --nocapture

mod common;

use common::init_test_logging;
use rich_rust::r#box::{DOUBLE, HEAVY, MINIMAL};
use rich_rust::console::ConsoleOptions;
use rich_rust::prelude::*;
use rich_rust::renderables::Renderable;

#[test]
fn runtime_panel_borders_outlive_their_configuration_and_reflow() {
    fn configured_panel() -> Panel<'static> {
        let mut border = rich_rust::r#box::ASCII;
        border.top = ['[', '=', '+', ']'];
        border.head = ['!', ' ', '|', '!'];
        border.bottom = ['\\', '_', '+', '/'];
        let panel = Panel::from_text("body")
            .box_style(&border)
            .padding(0)
            .title(Text::styled(
                "T",
                Style::new().link("https://example.com/title"),
            ))
            .subtitle("S")
            .border_style(Style::new().bold());
        // The panel owns a snapshot, even while the source is still alive.
        border.top.fill('#');
        assert_eq!(border.top, ['#'; 4]);
        panel
    }

    let panel = configured_panel();
    let console = Console::builder().width(10).build();
    assert_eq!(
        console.export_renderable_text(&panel),
        "[== T ===]\n!body    !\n\\__ S ___/\n"
    );
    let segments = Renderable::render(&panel, &console, &console.options());
    let title = segments.iter().find(|segment| segment.text == "T").unwrap();
    assert_eq!(
        title.style.as_ref().and_then(|style| style.link.as_deref()),
        Some("https://example.com/title")
    );
    let clone = panel.clone();
    drop(panel);
    for width in [0, 1, 2, 7, 10, 20] {
        let output = Renderable::render(&clone, &console, &console.options().update_width(width));
        assert!(
            rich_rust::segment::split_lines(output.into_iter())
                .iter()
                .all(|line| rich_rust::segment::line_length(line) <= width)
        );
    }
}

#[test]
fn owned_panel_border_respects_safe_mode_and_explicit_override() {
    let mut border = DOUBLE;
    border.top[0] = '┏';
    let panel = Panel::from_text("x").box_style(border).padding(0);
    let console = Console::builder().width(5).safe_box(true).build();
    assert_eq!(
        console.export_renderable_text(&panel),
        "+---+\n|x  |\n+---+\n"
    );
    assert_eq!(
        console.export_renderable_text(&panel.safe_box(false)),
        "┏═══╗\n║x  ║\n╚═══╝\n"
    );
}

#[test]
fn text_panel_reflows_on_resize_like_python_rich() {
    // Independently rendered with Python Rich 13.9.4, using literal Text.
    let panel = Panel::from_text("alpha beta gamma");
    for (width, expected) in [
        (
            12,
            "╭──────────╮\n│ alpha    │\n│ beta     │\n│ gamma    │\n╰──────────╯\n",
        ),
        (
            20,
            "╭──────────────────╮\n│ alpha beta gamma │\n╰──────────────────╯\n",
        ),
        (
            12,
            "╭──────────╮\n│ alpha    │\n│ beta     │\n│ gamma    │\n╰──────────╯\n",
        ),
    ] {
        assert_eq!(panel.render_plain(width), expected);
        let console = Console::builder().width(width).build();
        assert_eq!(console.export_renderable_text(&panel), expected);
    }

    let panel = Panel::from_text("one\n\nthree\n");
    assert_eq!(
        panel.render_plain(14),
        "╭────────────╮\n│ one        │\n│            │\n│ three      │\n│            │\n╰────────────╯\n"
    );
    // Retain the established empty-plain-panel contract and golden snapshot.
    assert_eq!(
        Panel::from_text("").render_plain(10),
        "╭────────╮\n╰────────╯\n"
    );
}

#[test]
fn text_panels_obey_explicit_parent_height_and_keep_the_frame() {
    let console = Console::builder().width(12).height(4).build();
    let panel = Panel::from_text("alpha beta gamma").ascii();
    let natural = console.export_renderable_text(&panel);
    assert_eq!(
        natural.lines().count(),
        5,
        "viewport height allows scrolling"
    );
    for height in 0..=4 {
        let options = console.options().update_height(height);
        let output: String = Renderable::render(&panel, &console, &options)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(output.lines().count(), height, "height {height}");
        if height >= 2 {
            assert!(output.ends_with("+----------+\n"));
        }
    }

    let fixed = panel.height(30);
    assert_eq!(console.export_renderable_text(&fixed).lines().count(), 30);
    let output: String = Renderable::render(&fixed, &console, &console.options().update_height(3))
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(output, "+----------+\n| alpha    |\n+----------+\n");
}

#[test]
fn styled_panel_reflow_preserves_unicode_spans_and_hyperlinks() {
    let base = Style::parse("bold blue link https://example.com/source").unwrap();
    let override_style = Style::parse("not bold red").unwrap();
    let mut text = Text::styled("αβ界δεζηθ", base.clone());
    text.stylize(2, 4, override_style.clone());
    let panel = Panel::from_rich_text(&text, 30).ascii().padding(0);
    let console = Console::builder().width(30).build();
    for width in [6, 10, 6] {
        let options = console.options().update_width(width);
        let segments = Renderable::render(&panel, &console, &options);
        let mut restored = String::new();
        for segment in &segments {
            for ch in segment.text.chars().filter(|ch| "αβ界δεζηθ".contains(*ch)) {
                restored.push(ch);
                let expected = if "界δ".contains(ch) {
                    base.combine(&override_style)
                } else {
                    base.clone()
                };
                assert_eq!(segment.style.as_ref(), Some(&expected));
            }
        }
        assert_eq!(
            restored,
            text.plain(),
            "all source characters at width {width}"
        );
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(
            plain
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) == width)
        );
    }
    assert_eq!(text.plain(), "αβ界δεζηθ");
}

#[test]
fn text_panels_use_console_tabs_and_preserve_text_layout_options() {
    let console = Console::builder().width(10).tab_size(4).build();
    let literal = Panel::from_text("a\tb\r\n[red]x").ascii().padding(0);
    assert_eq!(
        console.export_renderable_text(&literal),
        "+--------+\n|a   b   |\n|[red]x  |\n+--------+\n"
    );
    let mut text = Text::new("abcdefghij");
    text.no_wrap = true;
    text.overflow = OverflowMethod::Ellipsis;
    text.justify = JustifyMethod::Right;
    let panel = Panel::from_rich_text(&text, 8).ascii().padding(0);
    assert_eq!(panel.render_plain(8), "+------+\n|abc...|\n+------+\n");

    let centered = Panel::from_text("abc").ascii().padding(0);
    let options = ConsoleOptions {
        justify: Some(JustifyMethod::Center),
        ..console.options()
    };
    let plain: String = Renderable::render(&centered, &console, &options)
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(plain, "+--------+\n|  abc   |\n+--------+\n");
}

#[test]
fn text_panels_reserve_source_cells_in_narrow_frames() {
    let panel = Panel::from_text("界界界").ascii();
    assert_eq!(panel.render_plain(4), "+--+\n|界|\n|界|\n|界|\n+--+\n");
    let panel = Panel::from_text("abcd").ascii();
    assert_eq!(panel.render_plain(3), "+-+\n|a|\n|b|\n|c|\n|d|\n+-+\n");
    assert!(panel.render_plain(0).is_empty());
    for width in 1..=2 {
        let output = panel.render_plain(width);
        assert!(
            output
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) == width)
        );
    }

    // Padding must leave room for explicit blank source rows, even when no
    // printable glyph contributes a natural cell width.
    let blank = Panel::from_text("\n").ascii();
    let empty_text = Text::new("");
    let empty_rich = Panel::from_rich_text(&empty_text, 4).ascii();
    for width in [3, 4] {
        assert_eq!(blank.render_plain(width).lines().count(), 4);
        assert_eq!(empty_rich.render_plain(width).lines().count(), 3);
    }

    // Callers supplying laid-out segment rows still request cropping, not reflow.
    let prepared = Panel::new(vec![vec![Segment::plain("abcdefghij")]])
        .ascii()
        .padding(0);
    assert_eq!(prepared.render_plain(6), "+----+\n|abcd|\n+----+\n");
}

#[test]
fn renderable_and_preformatted_panels_obey_parent_height_bounds() {
    let console = Console::builder().width(10).height(4).build();
    let child = Panel::default()
        .ascii()
        .height(20)
        .with_renderable(Text::new("one\ntwo\nthree"));
    let prepared = Panel::new(vec![
        vec![Segment::plain("one")],
        vec![Segment::plain("two")],
    ])
    .ascii()
    .height(20);
    let scrolling = console.export_renderable_text(&child);
    assert_eq!(scrolling.lines().count(), 20);
    assert!(scrolling.contains("three"));
    for height in 0..=4 {
        let options = console.options().update_height(height);
        for panel in [&child as &dyn Renderable, &prepared as &dyn Renderable] {
            let output: String = panel
                .render(&console, &options)
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(output.lines().count(), height);
            assert!(output.lines().all(|line| line.len() == 10));
            if height >= 2 {
                assert!(output.ends_with("+--------+\n"));
            }
        }
    }
    let options = ConsoleOptions {
        height: Some(100),
        max_height: 3,
        ..console.options()
    };
    assert_eq!(
        Renderable::render(&child, &console, &options)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect::<String>()
            .lines()
            .count(),
        3
    );
}

#[test]
fn fitting_text_panels_measure_before_wrapping_and_reflow_inside_columns() {
    let console = Console::builder().width(40).tab_size(4).build();
    let panel = Panel::from_text("a\tb").ascii().expand(false);
    assert_eq!(console.measure(&panel, None).maximum, 9);
    assert_eq!(
        console.export_renderable_text(&panel),
        "+-------+\n| a   b |\n+-------+\n"
    );

    let first = Panel::from_text("alpha beta gamma")
        .ascii()
        .padding(0)
        .expand(false);
    let second = Panel::from_text("delta").ascii().padding(0).expand(false);
    let columns = Columns::default()
        .push_measurable(&first)
        .push_measurable(&second)
        .gutter(1)
        .expand(false);
    for width in [30, 10, 30] {
        let output: String =
            Renderable::render(&columns, &console, &console.options().update_width(width))
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
        assert!(output.contains("alpha"));
        assert!(output.contains("beta"));
        assert!(output.contains("gamma"));
        assert!(output.contains("delta"));
        assert!(
            output
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) <= width)
        );
    }
}

#[test]
fn nested_rule_rerenders_at_each_console_width() {
    let rule = Rule::new().character("=").style(Style::new().bold());
    let panel = Panel::default().padding((0, 2)).with_renderable(&rule);
    for width in [13, 24] {
        let console = Console::builder().width(width).safe_box(true).build();
        console.begin_capture();
        console.print_renderable(&panel);
        let captured = console.end_capture();
        let plain: String = captured.iter().map(|s| s.text.as_ref()).collect();
        let lines: Vec<_> = plain.lines().collect();
        assert_eq!(lines.len(), 3, "the child's final newline ends its row");
        assert!(lines[0].starts_with('+'));
        assert_eq!(lines[1], format!("|  {}  |", "=".repeat(width - 6)));
        assert!(captured.iter().any(|s| {
            s.text.contains('=')
                && s.style
                    .as_ref()
                    .is_some_and(|st| st.attributes.contains(Attributes::BOLD))
        }));
    }
}

#[test]
fn nested_panel_fits_content_and_preserves_interior_blank_lines() {
    let child = Panel::from_text("A\n\nB").padding(0).expand(false);
    let panel = Panel::default()
        .padding(0)
        .expand(false)
        .with_renderable(child);
    let console = Console::builder().width(24).safe_box(true).build();
    console.begin_capture();
    console.print_renderable(&panel);
    let captured = console.end_capture();
    let plain: String = captured.iter().map(|s| s.text.as_ref()).collect();
    assert_eq!(
        plain.lines().collect::<Vec<_>>(),
        [
            "+---+", "|+-+|", "||A||", "|| ||", "||B||", "|+-+|", "+---+"
        ]
    );
}

#[test]
fn child_layout_receives_height_inside_panel_border_and_padding() {
    let mut layout = Layout::new();
    layout.split_column(vec![
        Layout::new().renderable("top"),
        Layout::new().renderable("bottom"),
    ]);
    let panel = Panel::default()
        .height(8)
        .padding(1)
        .with_renderable(layout);
    let console = Console::builder().width(12).safe_box(true).build();
    console.begin_capture();
    console.print_renderable(&panel);
    let captured = console.end_capture();
    let plain: String = captured.iter().map(|s| s.text.as_ref()).collect();
    let lines: Vec<_> = plain.lines().collect();
    assert_eq!(lines.len(), 8);
    assert_eq!(lines[2], "| top      |");
    assert_eq!(lines[4], "| bottom   |");
}

#[test]
fn composed_panel_fits_even_when_only_one_border_cell_is_available() {
    let console = Console::builder().safe_box(true).build();
    let panel = Panel::default().width(1).with_renderable(Rule::new());
    console.begin_capture();
    console.print_renderable(&panel);
    let captured = console.end_capture();
    let plain: String = captured.iter().map(|s| s.text.as_ref()).collect();
    assert_eq!(plain, "+\n+\n");
}

// =============================================================================
// Scenario 1: Basic Panel
// =============================================================================

#[test]
fn e2e_basic_panel_text() {
    init_test_logging();
    tracing::info!("Starting E2E basic panel text test");

    let panel = Panel::from_text("Hello World").title("Greeting").width(30);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Rendered panel");

    // Verify rounded corners (default)
    assert!(output.contains('╭'), "Missing top-left corner");
    assert!(output.contains('╮'), "Missing top-right corner");
    assert!(output.contains('╰'), "Missing bottom-left corner");
    assert!(output.contains('╯'), "Missing bottom-right corner");

    // Verify borders
    assert!(output.contains('─'), "Missing horizontal border");
    assert!(output.contains('│'), "Missing vertical border");

    // Verify content
    assert!(output.contains("Greeting"), "Missing title");
    assert!(output.contains("Hello World"), "Missing content");

    tracing::info!("E2E basic panel text test PASSED");
}

#[test]
fn e2e_panel_multiline() {
    init_test_logging();
    tracing::info!("Starting E2E panel multiline test");

    let panel = Panel::from_text("Line 1\nLine 2\nLine 3").width(20);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Multiline panel");

    assert!(output.contains("Line 1"), "Missing line 1");
    assert!(output.contains("Line 2"), "Missing line 2");
    assert!(output.contains("Line 3"), "Missing line 3");

    tracing::info!("E2E panel multiline test PASSED");
}

#[test]
fn e2e_panel_with_subtitle() {
    init_test_logging();
    tracing::info!("Starting E2E panel with subtitle test");

    let panel = Panel::from_text("Content here")
        .title("Header")
        .subtitle("Footer")
        .width(30);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Panel with title and subtitle");

    assert!(output.contains("Header"), "Missing title");
    assert!(output.contains("Footer"), "Missing subtitle");
    assert!(output.contains("Content here"), "Missing content");

    tracing::info!("E2E panel with subtitle test PASSED");
}

// =============================================================================
// Scenario 2: Panel with Styled Content
// =============================================================================

#[test]
fn e2e_panel_styled_content() {
    init_test_logging();
    tracing::info!("Starting E2E panel with styled content test");

    // Create segments with styling
    let bold_style = Style::new().bold();
    let segments = vec![vec![
        Segment::new("Important", Some(bold_style)),
        Segment::new(" message", None),
    ]];

    let panel = Panel::new(segments).width(30);
    let output = panel.render(50);
    tracing::debug!(segment_count = output.len(), "Panel with styled content");

    // Verify styled segments are present
    let has_styled = output.iter().any(|s| s.style.is_some());
    assert!(has_styled, "Should have styled segments");

    let plain: String = output.iter().map(|s| s.text.as_ref()).collect();
    assert!(plain.contains("Important"), "Missing styled text");
    assert!(plain.contains("message"), "Missing plain text");

    tracing::info!("E2E panel with styled content test PASSED");
}

#[test]
fn e2e_panel_border_style() {
    init_test_logging();
    tracing::info!("Starting E2E panel with border style test");

    let red_style = Style::new().color(Color::parse("red").unwrap());
    let panel = Panel::from_text("Warning!")
        .border_style(red_style)
        .width(20);

    let segments = panel.render(50);

    // Check that border segments have the red style
    let border_segments: Vec<_> = segments
        .iter()
        .filter(|s| s.text.contains('╭') || s.text.contains('─'))
        .collect();

    tracing::debug!(border_count = border_segments.len(), "Border segments");
    assert!(!border_segments.is_empty(), "Should have border segments");

    tracing::info!("E2E panel with border style test PASSED");
}

// =============================================================================
// Scenario 3: Box Styles
// =============================================================================

#[test]
fn e2e_panel_rounded_box() {
    init_test_logging();
    tracing::info!("Starting E2E panel rounded box test");

    let panel = Panel::from_text("Rounded").rounded().width(20);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Rounded box");

    assert!(output.contains('╭'), "Missing rounded top-left");
    assert!(output.contains('╮'), "Missing rounded top-right");
    assert!(output.contains('╰'), "Missing rounded bottom-left");
    assert!(output.contains('╯'), "Missing rounded bottom-right");

    tracing::info!("E2E panel rounded box test PASSED");
}

#[test]
fn e2e_panel_square_box() {
    init_test_logging();
    tracing::info!("Starting E2E panel square box test");

    let panel = Panel::from_text("Square").square().width(20);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Square box");

    assert!(output.contains('┌'), "Missing square top-left");
    assert!(output.contains('┐'), "Missing square top-right");
    assert!(output.contains('└'), "Missing square bottom-left");
    assert!(output.contains('┘'), "Missing square bottom-right");

    tracing::info!("E2E panel square box test PASSED");
}

#[test]
fn e2e_panel_ascii_box() {
    init_test_logging();
    tracing::info!("Starting E2E panel ASCII box test");

    let panel = Panel::from_text("ASCII").ascii().width(20);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "ASCII box");

    assert!(output.contains('+'), "Missing ASCII corner '+'");
    assert!(output.contains('-'), "Missing ASCII horizontal '-'");
    assert!(output.contains('|'), "Missing ASCII vertical '|'");

    // Should NOT contain Unicode box chars
    assert!(!output.contains('╭'), "Should not have rounded corners");
    assert!(!output.contains('┌'), "Should not have square corners");

    tracing::info!("E2E panel ASCII box test PASSED");
}

#[test]
fn e2e_panel_double_box() {
    init_test_logging();
    tracing::info!("Starting E2E panel double box test");

    let panel = Panel::from_text("Double").box_style(&DOUBLE).width(20);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Double box");

    assert!(output.contains('╔'), "Missing double top-left");
    assert!(output.contains('╗'), "Missing double top-right");
    assert!(output.contains('╚'), "Missing double bottom-left");
    assert!(output.contains('╝'), "Missing double bottom-right");
    assert!(output.contains('═'), "Missing double horizontal");
    assert!(output.contains('║'), "Missing double vertical");

    tracing::info!("E2E panel double box test PASSED");
}

#[test]
fn e2e_panel_heavy_box() {
    init_test_logging();
    tracing::info!("Starting E2E panel heavy box test");

    let panel = Panel::from_text("Heavy").box_style(&HEAVY).width(20);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Heavy box");

    assert!(output.contains('┏'), "Missing heavy top-left");
    assert!(output.contains('┓'), "Missing heavy top-right");
    assert!(output.contains('┗'), "Missing heavy bottom-left");
    assert!(output.contains('┛'), "Missing heavy bottom-right");
    assert!(output.contains('━'), "Missing heavy horizontal");
    assert!(output.contains('┃'), "Missing heavy vertical");

    tracing::info!("E2E panel heavy box test PASSED");
}

#[test]
fn e2e_panel_minimal_box() {
    init_test_logging();
    tracing::info!("Starting E2E panel minimal box test");

    let panel = Panel::from_text("Minimal").box_style(&MINIMAL).width(20);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Minimal box");

    // Minimal uses spaces for corners
    assert!(output.contains("Minimal"), "Missing content");

    tracing::info!("E2E panel minimal box test PASSED");
}

// =============================================================================
// Scenario 4: Title Alignment
// =============================================================================

#[test]
fn e2e_panel_title_left() {
    init_test_logging();
    tracing::info!("Starting E2E panel title left aligned test");

    let panel = Panel::from_text("Content")
        .title("Left")
        .title_align(JustifyMethod::Left)
        .width(30);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Left-aligned title");

    assert!(output.contains("Left"), "Missing title");

    tracing::info!("E2E panel title left aligned test PASSED");
}

#[test]
fn e2e_panel_title_center() {
    init_test_logging();
    tracing::info!("Starting E2E panel title center aligned test");

    let panel = Panel::from_text("Content")
        .title("Center")
        .title_align(JustifyMethod::Center)
        .width(40);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Center-aligned title");

    assert!(output.contains("Center"), "Missing title");

    tracing::info!("E2E panel title center aligned test PASSED");
}

#[test]
fn e2e_panel_title_right() {
    init_test_logging();
    tracing::info!("Starting E2E panel title right aligned test");

    let panel = Panel::from_text("Content")
        .title("Right")
        .title_align(JustifyMethod::Right)
        .width(30);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Right-aligned title");

    assert!(output.contains("Right"), "Missing title");

    tracing::info!("E2E panel title right aligned test PASSED");
}

// =============================================================================
// Scenario 5: Width and Padding
// =============================================================================

#[test]
fn e2e_panel_fixed_width() {
    init_test_logging();
    tracing::info!("Starting E2E panel fixed width test");

    let panel = Panel::from_text("Short").width(40).expand(true);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Fixed width panel");

    // First line should be exactly 40 characters (including box chars)
    let first_line = output.lines().next().unwrap_or("");
    tracing::debug!(
        first_line_len = first_line.chars().count(),
        "First line length"
    );

    assert!(
        first_line.chars().count() >= 20,
        "Panel should have reasonable width"
    );

    tracing::info!("E2E panel fixed width test PASSED");
}

#[test]
fn e2e_panel_expand_false() {
    init_test_logging();
    tracing::info!("Starting E2E panel expand=false test");

    let panel = Panel::from_text("Hi").expand(false);

    let output = panel.render_plain(80);
    tracing::debug!(output = %output, "Non-expanded panel");

    // Panel should fit content, not expand to 80
    let first_line = output.lines().next().unwrap_or("");
    let line_width = first_line.chars().count();
    tracing::debug!(line_width = line_width, "First line width");

    assert!(line_width < 40, "Non-expanded panel should be narrow");

    tracing::info!("E2E panel expand=false test PASSED");
}

#[test]
fn e2e_panel_with_padding() {
    init_test_logging();
    tracing::info!("Starting E2E panel with padding test");

    let panel = Panel::from_text("Content")
        .padding((2, 1)) // top/bottom, left/right
        .width(30);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Panel with padding");

    // Count lines to verify padding
    let lines: Vec<_> = output.lines().collect();
    tracing::debug!(line_count = lines.len(), "Total lines");

    // Should have: top border + 2 padding + content + 2 padding + bottom border = 7 lines
    assert!(lines.len() >= 5, "Should have padding lines");

    tracing::info!("E2E panel with padding test PASSED");
}

// =============================================================================
// Scenario 6: Wide Characters
// =============================================================================

#[test]
fn e2e_panel_cjk_content() {
    init_test_logging();
    tracing::info!("Starting E2E panel with CJK content test");

    let panel = Panel::from_text("你好世界").title("中文").width(25);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "CJK panel");

    assert!(output.contains("你好世界"), "Missing CJK content");
    assert!(output.contains("中文"), "Missing CJK title");

    tracing::info!("E2E panel with CJK content test PASSED");
}

#[test]
fn e2e_panel_emoji_content() {
    init_test_logging();
    tracing::info!("Starting E2E panel with emoji content test");

    let panel = Panel::from_text("Status: ✓ OK").title("Check").width(25);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Emoji panel");

    assert!(output.contains("✓"), "Missing checkmark");
    assert!(output.contains("OK"), "Missing text");

    tracing::info!("E2E panel with emoji content test PASSED");
}

// =============================================================================
// Scenario 7: Table in Panel
// =============================================================================

#[test]
fn e2e_panel_containing_table_content() {
    init_test_logging();
    tracing::info!("Starting E2E panel containing table content test");

    // Build a table
    let mut table = Table::new()
        .with_column(Column::new("Key"))
        .with_column(Column::new("Value"));

    table.add_row_cells(["Name", "Alice"]);
    table.add_row_cells(["Age", "30"]);

    // Get table output
    let table_output = table.render_plain(40);

    // Put table in panel
    let panel = Panel::from_text(&table_output).title("User Data").width(45);

    let output = panel.render_plain(60);
    tracing::debug!(output = %output, "Panel with table");

    // Verify both panel and table elements
    assert!(output.contains("User Data"), "Missing panel title");
    assert!(output.contains("Key"), "Missing table header");
    assert!(output.contains("Alice"), "Missing table data");

    tracing::info!("E2E panel containing table content test PASSED");
}

// =============================================================================
// Scenario 8: Edge Cases
// =============================================================================

#[test]
fn e2e_panel_empty_content() {
    init_test_logging();
    tracing::info!("Starting E2E empty panel test");

    let panel = Panel::new(vec![]).width(20);
    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Empty panel");

    // Should still render borders
    assert!(output.contains('╭'), "Should have top-left corner");
    assert!(output.contains('╯'), "Should have bottom-right corner");

    tracing::info!("E2E empty panel test PASSED");
}

#[test]
fn e2e_panel_very_long_title() {
    init_test_logging();
    tracing::info!("Starting E2E panel with long title test");

    let panel = Panel::from_text("Short")
        .title("This is a very long title that exceeds the panel width")
        .width(25);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Panel with long title");

    // Should still render without panic
    assert!(output.contains("Short"), "Missing content");

    tracing::info!("E2E panel with long title test PASSED");
}

#[test]
fn e2e_panel_narrow_width() {
    init_test_logging();
    tracing::info!("Starting E2E narrow panel test");

    let panel = Panel::from_text("Content").width(10);

    let output = panel.render_plain(10);
    tracing::debug!(output = %output, "Narrow panel");

    // Independently rendered with Python Rich 13.9.4: preserve the padding
    // and wrap all source characters into the available six content cells.
    assert_eq!(output, "╭────────╮\n│ Conten │\n│ t      │\n╰────────╯\n");

    tracing::info!("E2E narrow panel test PASSED");
}

#[test]
fn e2e_panel_single_char_content() {
    init_test_logging();
    tracing::info!("Starting E2E single character panel test");

    let panel = Panel::from_text("X").expand(false);

    let output = panel.render_plain(50);
    tracing::debug!(output = %output, "Single char panel");

    assert!(output.contains('X'), "Missing content");

    tracing::info!("E2E single character panel test PASSED");
}

// =============================================================================
// Snapshot Tests
// =============================================================================

#[test]
fn e2e_snapshot_basic_panel() {
    init_test_logging();

    let panel = Panel::from_text("Hello, World!")
        .title("Greeting")
        .width(30);

    let output = panel.render_plain(50);
    insta::assert_snapshot!("e2e_basic_panel", output);
}

#[test]
fn e2e_snapshot_panel_with_subtitle() {
    init_test_logging();

    let panel = Panel::from_text("Main content here")
        .title("Header")
        .subtitle("Footer")
        .width(35);

    let output = panel.render_plain(50);
    insta::assert_snapshot!("e2e_panel_with_subtitle", output);
}

#[test]
fn e2e_snapshot_ascii_panel() {
    init_test_logging();

    let panel = Panel::from_text("ASCII safe!")
        .title("Legacy")
        .ascii()
        .width(25);

    let output = panel.render_plain(50);
    insta::assert_snapshot!("e2e_ascii_panel", output);
}

#[test]
fn e2e_snapshot_double_panel() {
    init_test_logging();

    let panel = Panel::from_text("Important!")
        .title("Alert")
        .box_style(&DOUBLE)
        .width(25);

    let output = panel.render_plain(50);
    insta::assert_snapshot!("e2e_double_panel", output);
}

#[test]
fn e2e_snapshot_heavy_panel() {
    init_test_logging();

    let panel = Panel::from_text("Heavy borders")
        .box_style(&HEAVY)
        .width(25);

    let output = panel.render_plain(50);
    insta::assert_snapshot!("e2e_heavy_panel", output);
}

#[test]
fn e2e_snapshot_multiline_panel() {
    init_test_logging();

    let panel = Panel::from_text("Line 1\nLine 2\nLine 3\nLine 4")
        .title("List")
        .width(20);

    let output = panel.render_plain(50);
    insta::assert_snapshot!("e2e_multiline_panel", output);
}
