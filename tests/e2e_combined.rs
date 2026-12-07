//! End-to-end tests for combined feature integration.
//!
//! These tests verify that multiple renderables compose correctly when
//! nested, mixed, and rendered together through the Console. Each test
//! exercises real rendering paths, not just API surface.
//!
//! Run with: RUST_LOG=debug cargo test --test e2e_combined -- --nocapture

mod common;

use common::e2e_harness::AnsiParser;
use common::init_test_logging;
use rich_rust::r#box::{DOUBLE, HEAVY};
use rich_rust::prelude::*;

// =============================================================================
// Helper: render via Console to a String buffer
// =============================================================================

fn console_render(f: impl FnOnce(&Console)) -> String {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    struct BufWriter(Arc<Mutex<Vec<u8>>>);
    impl Write for BufWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0.lock().unwrap().flush()
        }
    }

    let buf = Arc::new(Mutex::new(Vec::new()));
    let console = Console::builder()
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .width(80)
        .file(Box::new(BufWriter(Arc::clone(&buf))))
        .build();

    f(&console);

    let guard = buf.lock().unwrap();
    String::from_utf8_lossy(&guard).into_owned()
}

fn console_render_plain(f: impl FnOnce(&Console)) -> String {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    struct BufWriter(Arc<Mutex<Vec<u8>>>);
    impl Write for BufWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0.lock().unwrap().flush()
        }
    }

    let buf = Arc::new(Mutex::new(Vec::new()));
    let console = Console::builder()
        .force_terminal(false)
        .width(80)
        .file(Box::new(BufWriter(Arc::clone(&buf))))
        .build();

    f(&console);

    let guard = buf.lock().unwrap();
    String::from_utf8_lossy(&guard).into_owned()
}

// =============================================================================
// Scenario 1: Table with styled cells
// =============================================================================

#[test]
fn e2e_table_with_styled_cells() {
    init_test_logging();
    tracing::info!("Starting E2E table with styled cells test");

    let mut table = Table::new()
        .title("User Report")
        .with_column(Column::new("Name").style(Style::new().bold()))
        .with_column(Column::new("Status").justify(JustifyMethod::Center))
        .with_column(Column::new("Score").justify(JustifyMethod::Right));

    table.add_row_cells(["Alice", "Active", "98"]);
    table.add_row_cells(["Bob", "Inactive", "72"]);
    table.add_row_cells(["Charlie", "Active", "85"]);

    // Render with ANSI via Console
    let output = console_render(|c| {
        let plain = table.render_plain(80);
        c.print_plain(&plain);
    });

    let plain = AnsiParser::strip_ansi(&output);
    assert!(plain.contains("User Report"), "Missing table title");
    assert!(plain.contains("Name"), "Missing header 'Name'");
    assert!(plain.contains("Alice"), "Missing cell 'Alice'");
    assert!(plain.contains("Bob"), "Missing cell 'Bob'");
    assert!(plain.contains("98"), "Missing score '98'");

    // Validate ANSI is well-formed
    let errors = AnsiParser::validate(&output);
    assert!(errors.is_empty(), "ANSI validation errors: {errors:?}");

    tracing::info!("E2E table with styled cells test PASSED");
}

// =============================================================================
// Scenario 2: Panel containing a table
// =============================================================================

#[test]
fn e2e_panel_containing_table() {
    init_test_logging();
    tracing::info!("Starting E2E panel containing table test");

    // Build a small table
    let mut table = Table::new()
        .with_column(Column::new("Key"))
        .with_column(Column::new("Value"));
    table.add_row_cells(["host", "localhost"]);
    table.add_row_cells(["port", "8080"]);

    // Render table to plain text, then wrap in a panel
    let table_output = table.render_plain(60);
    let panel = Panel::from_text(&table_output)
        .title("Configuration")
        .width(70);

    let output = panel.render_plain(80);

    // Panel structure checks
    assert!(output.contains("Configuration"), "Missing panel title");
    assert!(output.contains("host"), "Missing table key 'host'");
    assert!(
        output.contains("localhost"),
        "Missing table value 'localhost'"
    );
    assert!(output.contains("8080"), "Missing table value '8080'");

    // Panel borders should be present
    assert!(output.contains('╭'), "Missing top-left rounded corner");
    assert!(output.contains('╯'), "Missing bottom-right rounded corner");

    tracing::info!("E2E panel containing table test PASSED");
}

// =============================================================================
// Scenario 3: Tree in a panel
// =============================================================================

#[test]
fn e2e_tree_in_panel() {
    init_test_logging();
    tracing::info!("Starting E2E tree in panel test");

    let tree = Tree::new(
        TreeNode::new("Project")
            .child(
                TreeNode::new("src")
                    .child(TreeNode::new("main.rs"))
                    .child(TreeNode::new("lib.rs")),
            )
            .child(TreeNode::new("tests").child(TreeNode::new("integration.rs")))
            .child(TreeNode::new("Cargo.toml")),
    );

    let tree_output = tree.render_plain();
    let panel = Panel::from_text(&tree_output)
        .title("File Tree")
        .box_style(&DOUBLE)
        .width(40);

    let output = panel.render_plain(80);

    // Verify tree content inside panel
    assert!(output.contains("File Tree"), "Missing panel title");
    assert!(output.contains("Project"), "Missing root node");
    assert!(output.contains("src"), "Missing 'src' node");
    assert!(output.contains("main.rs"), "Missing 'main.rs' leaf");
    assert!(output.contains("lib.rs"), "Missing 'lib.rs' leaf");
    assert!(output.contains("Cargo.toml"), "Missing 'Cargo.toml' leaf");

    // Double-line border chars
    assert!(output.contains('╔'), "Missing double-line top-left corner");
    assert!(
        output.contains('╝'),
        "Missing double-line bottom-right corner"
    );

    tracing::info!("E2E tree in panel test PASSED");
}

// =============================================================================
// Scenario 4: Progress bar rendering
// =============================================================================

#[test]
fn e2e_progress_bar_states() {
    init_test_logging();
    tracing::info!("Starting E2E progress bar states test");

    // 0% progress
    let bar_empty = ProgressBar::with_total(100);
    let out_empty = bar_empty.render_plain(40);
    assert!(
        !out_empty.is_empty(),
        "Empty progress bar should produce output"
    );

    // 50% progress
    let mut bar_half = ProgressBar::with_total(100);
    bar_half.update(50);
    let out_half = bar_half.render_plain(40);
    assert!(
        !out_half.is_empty(),
        "Half progress bar should produce output"
    );

    // 100% progress
    let mut bar_full = ProgressBar::with_total(100);
    bar_full.update(100);
    let out_full = bar_full.render_plain(40);
    assert!(
        !out_full.is_empty(),
        "Full progress bar should produce output"
    );

    // All three should produce different output
    assert_ne!(out_empty, out_full, "0% and 100% should differ");

    tracing::info!("E2E progress bar states test PASSED");
}

// =============================================================================
// Scenario 5: Layout with mixed content (columns)
// =============================================================================

#[test]
fn e2e_layout_with_columns() {
    init_test_logging();
    tracing::info!("Starting E2E layout with columns test");

    // Create a layout with two columns
    let left = Text::new("Left pane content\nwith multiple lines\nof text.");
    let right = Text::new("Right pane content\nalso multiple lines\nfor testing.");

    let mut layout = Layout::new();
    layout.split_row(vec![
        Layout::from_renderable(left).name("left").ratio(1),
        Layout::from_renderable(right).name("right").ratio(1),
    ]);

    // Render via Console
    let output = console_render_plain(|c| {
        c.print_renderable(&layout);
    });

    let plain = AnsiParser::strip_ansi(&output);
    assert!(
        plain.contains("Left pane") || plain.contains("Left"),
        "Missing left pane content, got: {plain:?}"
    );
    assert!(
        plain.contains("Right pane") || plain.contains("Right"),
        "Missing right pane content, got: {plain:?}"
    );

    tracing::info!("E2E layout with columns test PASSED");
}

// =============================================================================
// Scenario 6: Rule as section divider between content
// =============================================================================

#[test]
fn e2e_rule_as_divider() {
    init_test_logging();
    tracing::info!("Starting E2E rule as divider test");

    let rule = Rule::with_title("Section Break");
    let output = rule.render_plain(60);

    assert!(output.contains("Section Break"), "Missing rule title");
    assert!(output.contains('─'), "Missing horizontal line character");

    // Rule without title
    let plain_rule = Rule::new();
    let plain_output = plain_rule.render_plain(60);
    assert!(
        plain_output.contains('─'),
        "Plain rule should have line chars"
    );

    tracing::info!("E2E rule as divider test PASSED");
}

// =============================================================================
// Scenario 7: Complex composition — table + rule + panel via Console
// =============================================================================

#[test]
fn e2e_complex_composition_via_console() {
    init_test_logging();
    tracing::info!("Starting E2E complex composition test");

    let output = console_render_plain(|c| {
        // Print a title
        c.print_plain("=== Dashboard ===");

        // Print a rule
        let rule = Rule::with_title("Status");
        let rule_output = rule.render_plain(80);
        c.print_plain(&rule_output);

        // Print a table
        let mut table = Table::new()
            .with_column(Column::new("Service"))
            .with_column(Column::new("Status"));
        table.add_row_cells(["API", "Running"]);
        table.add_row_cells(["DB", "Connected"]);
        let table_output = table.render_plain(80);
        c.print_plain(&table_output);

        // Print another rule
        let rule2 = Rule::with_title("Details");
        let rule2_output = rule2.render_plain(80);
        c.print_plain(&rule2_output);

        // Print a panel
        let panel = Panel::from_text("All systems operational")
            .title("Health")
            .width(40);
        let panel_output = panel.render_plain(80);
        c.print_plain(&panel_output);
    });

    let plain = AnsiParser::strip_ansi(&output);
    assert!(plain.contains("Dashboard"), "Missing dashboard title");
    assert!(plain.contains("Status"), "Missing Status rule");
    assert!(plain.contains("API"), "Missing API row");
    assert!(plain.contains("Running"), "Missing Running status");
    assert!(plain.contains("DB"), "Missing DB row");
    assert!(plain.contains("Health"), "Missing Health panel title");
    assert!(
        plain.contains("All systems operational"),
        "Missing panel content"
    );

    tracing::info!("E2E complex composition test PASSED");
}

// =============================================================================
// Scenario 8: Full dashboard — styled Console output with ANSI validation
// =============================================================================

#[test]
fn e2e_full_dashboard_styled() {
    init_test_logging();
    tracing::info!("Starting E2E full dashboard styled test");

    let output = console_render(|c| {
        // Header
        c.print("[bold]System Dashboard[/]");

        // Status table with styled content
        let mut table = Table::new()
            .title("Services")
            .with_column(Column::new("Name"))
            .with_column(Column::new("State"))
            .with_column(Column::new("Uptime"));
        table.add_row_cells(["web-server", "healthy", "99.9%"]);
        table.add_row_cells(["database", "healthy", "99.5%"]);
        table.add_row_cells(["cache", "degraded", "98.0%"]);
        let table_plain = table.render_plain(76);
        c.print_plain(&table_plain);

        // Tree of subsystems
        let tree = Tree::new(
            TreeNode::new("Infrastructure")
                .child(
                    TreeNode::new("Compute")
                        .child(TreeNode::new("us-east-1"))
                        .child(TreeNode::new("eu-west-1")),
                )
                .child(TreeNode::new("Storage").child(TreeNode::new("s3-primary"))),
        );
        let tree_output = tree.render_plain();
        c.print_plain(&tree_output);

        // Footer panel
        let panel = Panel::from_text("Last updated: 2026-01-28 21:00 UTC")
            .title("Info")
            .box_style(&HEAVY)
            .width(50);
        let panel_output = panel.render_plain(80);
        c.print_plain(&panel_output);
    });

    // Verify all sections are present
    let plain = AnsiParser::strip_ansi(&output);
    assert!(plain.contains("System Dashboard"), "Missing header");
    assert!(plain.contains("Services"), "Missing table title");
    assert!(plain.contains("web-server"), "Missing service row");
    assert!(plain.contains("cache"), "Missing cache row");
    assert!(plain.contains("Infrastructure"), "Missing tree root");
    assert!(plain.contains("us-east-1"), "Missing tree leaf");
    assert!(plain.contains("Info"), "Missing info panel");

    // The styled Console output should contain ANSI codes (bold at minimum)
    assert!(
        output.contains("\x1b["),
        "Styled dashboard should contain ANSI escapes"
    );

    // Validate ANSI sequences are well-formed
    let errors = AnsiParser::validate(&output);
    assert!(
        errors.is_empty(),
        "ANSI validation errors in dashboard: {errors:?}"
    );

    tracing::info!("E2E full dashboard styled test PASSED");
}

// =============================================================================
// Scenario 9: Nested panels
// =============================================================================

#[test]
fn e2e_nested_panels() {
    init_test_logging();
    tracing::info!("Starting E2E nested panels test");

    // Inner panel
    let inner = Panel::from_text("Inner content here")
        .title("Inner")
        .width(30);
    let inner_output = inner.render_plain(40);

    // Outer panel wrapping the inner
    let outer = Panel::from_text(&inner_output).title("Outer").width(50);
    let output = outer.render_plain(60);

    assert!(output.contains("Outer"), "Missing outer panel title");
    assert!(output.contains("Inner"), "Missing inner panel title");
    assert!(
        output.contains("Inner content here"),
        "Missing inner panel content"
    );

    // Should have multiple sets of box chars (nested borders)
    let corner_count = output.matches('╭').count();
    assert!(
        corner_count >= 2,
        "Expected at least 2 top-left corners for nested panels, got {corner_count}"
    );

    tracing::info!("E2E nested panels test PASSED");
}

// =============================================================================
// Scenario 10: Tree with different guide styles
// =============================================================================

#[test]
fn e2e_tree_guide_styles() {
    init_test_logging();
    tracing::info!("Starting E2E tree guide styles test");

    let make_tree = || {
        Tree::new(
            TreeNode::new("root")
                .child(TreeNode::new("child-a").child(TreeNode::new("leaf")))
                .child(TreeNode::new("child-b")),
        )
    };

    // Unicode (default)
    let unicode_output = make_tree().render_plain();
    assert!(unicode_output.contains("├"), "Unicode should use ├ branch");
    assert!(unicode_output.contains("└"), "Unicode should use └ last");

    // ASCII
    let ascii_output = make_tree().guides(TreeGuides::Ascii).render_plain();
    assert!(ascii_output.contains("+--"), "ASCII should use +-- branch");

    // Bold
    let bold_output = make_tree().guides(TreeGuides::Bold).render_plain();
    assert!(bold_output.contains("┣"), "Bold should use ┣ branch");

    // Double
    let double_output = make_tree().guides(TreeGuides::Double).render_plain();
    assert!(double_output.contains("╠"), "Double should use ╠ branch");

    // All should contain the same node labels
    for (name, out) in [
        ("unicode", &unicode_output),
        ("ascii", &ascii_output),
        ("bold", &bold_output),
        ("double", &double_output),
    ] {
        assert!(out.contains("root"), "{name} missing root");
        assert!(out.contains("child-a"), "{name} missing child-a");
        assert!(out.contains("leaf"), "{name} missing leaf");
        assert!(out.contains("child-b"), "{name} missing child-b");
    }

    tracing::info!("E2E tree guide styles test PASSED");
}

// =============================================================================
// Scenario 11: Table with various column widths and alignment
// =============================================================================

#[test]
fn e2e_table_column_alignment_and_widths() {
    init_test_logging();
    tracing::info!("Starting E2E table column alignment test");

    let mut table = Table::new()
        .with_column(
            Column::new("Left")
                .justify(JustifyMethod::Left)
                .min_width(10),
        )
        .with_column(
            Column::new("Center")
                .justify(JustifyMethod::Center)
                .min_width(12),
        )
        .with_column(
            Column::new("Right")
                .justify(JustifyMethod::Right)
                .min_width(10),
        );

    table.add_row_cells(["a", "b", "c"]);
    table.add_row_cells(["longer text", "medium", "x"]);

    let output = table.render_plain(60);

    assert!(output.contains("Left"), "Missing Left header");
    assert!(output.contains("Center"), "Missing Center header");
    assert!(output.contains("Right"), "Missing Right header");
    assert!(output.contains("longer text"), "Missing 'longer text' cell");
    assert!(output.contains("medium"), "Missing 'medium' cell");

    // Verify the table has proper box drawing
    assert!(output.contains('│'), "Missing vertical borders");
    assert!(output.contains('─'), "Missing horizontal borders");

    tracing::info!("E2E table column alignment test PASSED");
}

// =============================================================================
// Scenario 12: Console rendering with ANSI color validation
// =============================================================================

#[test]
fn e2e_styled_text_ansi_roundtrip() {
    init_test_logging();
    tracing::info!("Starting E2E styled text ANSI roundtrip test");

    let output = console_render(|c| {
        c.print("[bold]Bold text[/]");
        c.print("[italic]Italic text[/]");
        c.print("[red]Red text[/]");
        c.print("[bold italic underline]All styles[/]");
    });

    // Parse ANSI sequences
    let mut parser = AnsiParser::new();
    let segments = parser.parse(&output);
    assert!(!segments.is_empty(), "Should have parsed segments");

    // There should be at least some SGR sequences (styling)
    let has_sgr = segments.iter().any(|s| {
        s.sequences
            .iter()
            .any(|seq| matches!(seq, common::e2e_harness::AnsiSequence::Sgr(_)))
    });
    assert!(has_sgr, "Should contain SGR sequences for styling");

    // Plain text should contain all content
    let plain = AnsiParser::strip_ansi(&output);
    assert!(plain.contains("Bold text"), "Missing bold text");
    assert!(plain.contains("Italic text"), "Missing italic text");
    assert!(plain.contains("Red text"), "Missing red text");
    assert!(plain.contains("All styles"), "Missing combined style text");

    // ANSI sequences should be well-formed
    let errors = AnsiParser::validate(&output);
    assert!(errors.is_empty(), "ANSI errors: {errors:?}");

    tracing::info!("E2E styled text ANSI roundtrip test PASSED");
}

mod resolved_rich_casts {
    use std::borrow::Cow;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rich_rust::r#box::ASCII;
    use rich_rust::measure::{Measurement, RichMeasure};
    use rich_rust::prelude::*;
    use rich_rust::renderables::{Group, Renderable};

    fn plain(segments: &[Segment<'_>]) -> String {
        segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect()
    }

    struct MeasuredContent {
        text: String,
        renders: Arc<AtomicUsize>,
    }

    impl Renderable for MeasuredContent {
        fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
            self.renders.fetch_add(1, Ordering::Relaxed);
            vec![Segment::new(
                self.text.as_str(),
                Some(Style::new().bold().link("https://example.org/cast")),
            )]
        }
    }

    impl RichMeasure for MeasuredContent {
        fn rich_measure(&self, _: &Console, _: &ConsoleOptions) -> Measurement {
            Measurement::exact(3)
        }
    }

    struct Document {
        casts: Arc<AtomicUsize>,
        content: Arc<dyn RichRenderable + Send + Sync>,
    }

    impl RichCast for Document {
        fn rich_cast(&self) -> RichCastOutput {
            self.casts.fetch_add(1, Ordering::Relaxed);
            RichCastOutput::measurable(Arc::clone(&self.content))
        }
    }

    #[test]
    fn measured_snapshots_compose_without_recasting_or_speculative_rendering() {
        let console = Console::builder().width(20).highlight(false).build();
        let casts = Arc::new(AtomicUsize::new(0));
        let renders = Arc::new(AtomicUsize::new(0));
        let source = Arc::new(MeasuredContent {
            text: String::from("界x"),
            renders: Arc::clone(&renders),
        });
        let document = Document {
            casts: Arc::clone(&casts),
            content: source.clone(),
        };
        let resolved = rich_cast(&document);
        assert_eq!(casts.load(Ordering::Relaxed), 1);
        assert_eq!(console.measure(&resolved, None), Measurement::exact(3));
        assert_eq!(renders.load(Ordering::Relaxed), 0);
        let segments = resolved.render(&console, &console.options());
        assert!(matches!(segments[0].text, Cow::Borrowed(_)));
        assert_eq!(segments[0].text.as_ptr(), source.text.as_ptr());
        drop(segments);

        let table = Table::grid().with_row_cells([TableEntry::measurable(resolved)]);
        let panel = Panel::default()
            .box_style(&ASCII)
            .padding(0)
            .expand(false)
            .with_measurable(table);
        let report = Group::new()
            .push_measurable(panel)
            .push_measurable(Text::new("end"));
        assert_eq!(console.measure(&report, None), Measurement::exact(5));
        assert_eq!(renders.load(Ordering::Relaxed), 1);
        for width in [20, 5, 20] {
            let segments = report.render(&console, &console.options().update_width(width));
            assert_eq!(plain(&segments), "+---+\n|界x|\n+---+\nend");
            let linked = segments
                .iter()
                .find(|segment| segment.text == "界x")
                .unwrap();
            let style = linked.style.as_ref().unwrap();
            assert!(style.attributes.contains(Attributes::BOLD));
            assert_eq!(style.link.as_deref(), Some("https://example.org/cast"));
        }
        assert_eq!(renders.load(Ordering::Relaxed), 4);
        assert_eq!(casts.load(Ordering::Relaxed), 1);
    }

    struct CountHighlight(Arc<AtomicUsize>);

    impl Highlighter for CountHighlight {
        fn highlight(&self, _: &Console, text: &mut Text) {
            self.0.fetch_add(1, Ordering::Relaxed);
            text.stylize_all(Style::new().underline());
        }
    }

    struct StringCast(&'static str);

    impl RichCast for StringCast {
        fn rich_cast(&self) -> RichCastOutput {
            self.0.into()
        }
    }

    #[test]
    fn resolved_markup_uses_current_theme_and_highlighter_only_when_rendered() {
        let highlights = Arc::new(AtomicUsize::new(0));
        let console = Console::builder()
            .width(80)
            .highlighter(CountHighlight(Arc::clone(&highlights)))
            .build();
        let resolved = rich_cast(&StringCast(
            "[accent][link=https://example.org/cast]界x[/][/]",
        ));
        for definition in ["bold red", "italic green"] {
            let _theme = console.use_theme(
                Theme::from_style_definitions([("accent", definition)], true).unwrap(),
                true,
            );
            let panel = Panel::default()
                .box_style(&ASCII)
                .padding(0)
                .expand(false)
                .with_measurable(&resolved);
            let before = highlights.load(Ordering::Relaxed);
            assert_eq!(console.measure(&panel, None), Measurement::exact(5));
            assert_eq!(highlights.load(Ordering::Relaxed), before);
            let segments = panel.render(&console, &console.options());
            assert_eq!(plain(&segments), "+---+\n|界x|\n+---+\n");
            let style = segments
                .iter()
                .find(|segment| segment.text == "界x")
                .unwrap()
                .style
                .as_ref()
                .unwrap();
            let expected = Style::parse(definition).unwrap();
            assert_eq!(style.color, expected.color);
            assert!(style.attributes.contains(expected.attributes));
            assert!(style.attributes.contains(Attributes::UNDERLINE));
            assert_eq!(style.link.as_deref(), Some("https://example.org/cast"));
            assert_eq!(highlights.load(Ordering::Relaxed), before + 1);
        }
        let mut literal_options = console.options();
        literal_options.markup = Some(false);
        literal_options.highlight = Some(false);
        let segments = resolved.render(&console, &literal_options);
        assert_eq!(
            plain(&segments),
            "[accent][link=https://example.org/cast]界x[/][/]"
        );
        assert_eq!(highlights.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn cast_printing_retains_string_and_block_print_options() {
        struct MeasuredCast;
        impl RichCast for MeasuredCast {
            fn rich_cast(&self) -> RichCastOutput {
                RichCastOutput::measurable(Text::new("x"))
            }
        }
        let highlights = Arc::new(AtomicUsize::new(0));
        let console = Console::builder().width(40).highlight(false).build();
        let options = PrintOptions::new()
            .with_width(3)
            .with_end("!")
            .with_crop(false)
            .with_highlight(true)
            .with_highlighter(CountHighlight(Arc::clone(&highlights)));
        let segments = console.capture_segments(|console| {
            console.print_cast_with_options(&StringCast("one two"), &options);
        });
        assert_eq!(plain(&segments), "one\ntwo!");
        assert_eq!(highlights.load(Ordering::Relaxed), 1);
        assert!(segments.iter().any(|segment| {
            segment
                .style
                .as_ref()
                .is_some_and(|style| style.attributes.contains(Attributes::UNDERLINE))
        }));

        let options = PrintOptions::new()
            .with_width(5)
            .with_justify(JustifyMethod::Right)
            .with_style(Style::new().italic())
            .with_end("!");
        let segments = console.capture_segments(|console| {
            console.print_cast_with_options(&MeasuredCast, &options);
        });
        // A block keeps its own terminator, just like PrintItem::Renderable.
        assert_eq!(plain(&segments), "    x");
        assert!(segments.iter().all(|segment| {
            segment
                .style
                .as_ref()
                .is_some_and(|style| style.attributes.contains(Attributes::ITALIC))
        }));
    }

    #[test]
    fn cycle_break_results_render_directly_and_can_be_owned_by_live() {
        struct Loop(Arc<AtomicUsize>);
        impl RichCast for Loop {
            fn rich_cast(&self) -> RichCastOutput {
                self.0.fetch_add(1, Ordering::Relaxed);
                RichCastOutput::Castable(Box::new(Self(Arc::clone(&self.0))))
            }
        }
        impl Renderable for Loop {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                vec![Segment::plain("loop")]
            }
        }
        let casts = Arc::new(AtomicUsize::new(0));
        let resolved = rich_cast(&Loop(Arc::clone(&casts)));
        assert_eq!(casts.load(Ordering::Relaxed), 2);
        let console = Arc::new(
            Console::builder()
                .width(12)
                .force_terminal(false)
                .record(true)
                .file(Box::new(std::io::sink()))
                .build(),
        );
        assert_eq!(console.measure(&resolved, None), Measurement::new(0, 12));
        assert_eq!(
            plain(&resolved.render(&console, &console.options())),
            "loop"
        );
        let live = Live::new(Arc::clone(&console)).renderable(resolved);
        live.start(true).unwrap();
        live.stop().unwrap();
        assert_eq!(console.export_recorded_text(false, false), "loop");
        assert_eq!(casts.load(Ordering::Relaxed), 2);
    }
}

mod smart_pointer_renderables {
    use std::borrow::Cow;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rich_rust::r#box::ASCII;
    use rich_rust::console::{Console, ConsoleOptions};
    use rich_rust::live::Live;
    use rich_rust::measure::{Measurement, RichMeasure};
    use rich_rust::renderables::{
        Columns, Layout, Panel, Renderable, Styled, Table, TableEntry, Tree,
    };
    use rich_rust::segment::Segment;
    use rich_rust::style::{Attributes, Style};
    use rich_rust::text::Text;
    use rich_rust::theme::Theme;

    trait MeasuredRenderable: Renderable + RichMeasure {}
    impl<T: Renderable + RichMeasure> MeasuredRenderable for T {}

    #[test]
    fn erased_pointers_preserve_borrows_options_and_single_callback_dispatch() {
        struct Borrowed<'a> {
            source: &'a str,
            console: &'a Console,
            options: &'a ConsoleOptions,
            renders: &'a AtomicUsize,
            measures: &'a AtomicUsize,
        }
        impl Renderable for Borrowed<'_> {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert!(std::ptr::eq(console, self.console));
                assert!(std::ptr::eq(options, self.options));
                self.renders.fetch_add(1, Ordering::Relaxed);
                vec![Segment::new(
                    self.source,
                    Some(Style::new().link("https://example.org/shared")),
                )]
            }
        }
        impl RichMeasure for Borrowed<'_> {
            fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
                assert!(std::ptr::eq(console, self.console));
                assert!(std::ptr::eq(options, self.options));
                self.measures.fetch_add(1, Ordering::Relaxed);
                Measurement::exact(3)
            }
        }

        let source = String::from("界x");
        let console = Console::builder().width(10).build();
        let options = console.options().update_height(2);
        let renders = AtomicUsize::new(0);
        let measures = AtomicUsize::new(0);
        let child = || Borrowed {
            source: &source,
            console: &console,
            options: &options,
            renders: &renders,
            measures: &measures,
        };
        let boxed: Box<dyn MeasuredRenderable + '_> = Box::new(child());
        let local: Rc<dyn MeasuredRenderable + '_> = Rc::new(child());
        let shared: Arc<dyn MeasuredRenderable + Send + Sync + '_> = Arc::new(child());

        for (index, pointer) in [&boxed as &dyn MeasuredRenderable, &local, &shared]
            .into_iter()
            .enumerate()
        {
            let styled = Styled::new(pointer, Style::new().bold());
            assert_eq!(
                styled.rich_measure(&console, &options),
                Measurement::exact(3)
            );
            assert_eq!(measures.load(Ordering::Relaxed), index + 1);
            assert_eq!(renders.load(Ordering::Relaxed), index);

            let segments = styled.render(&console, &options);
            assert_eq!(renders.load(Ordering::Relaxed), index + 1);
            assert_eq!(segments.len(), 1);
            assert_eq!(segments[0].text, "界x");
            assert!(matches!(segments[0].text, Cow::Borrowed(_)));
            assert_eq!(segments[0].text.as_ptr(), source.as_ptr());
            let style = segments[0].style.as_ref().unwrap();
            assert!(style.attributes.contains(Attributes::BOLD));
            assert_eq!(style.link.as_deref(), Some("https://example.org/shared"));
        }
        assert_eq!(Rc::strong_count(&local), 1);
        assert_eq!(Arc::strong_count(&shared), 1);
    }

    #[test]
    fn shared_erased_children_keep_natural_widths_in_nested_composites() {
        let console = Console::builder().width(20).build();
        let child: Arc<dyn MeasuredRenderable + Send + Sync> = Arc::new(Text::styled(
            "界x",
            Style::new().bold().link("https://example.org/shared"),
        ));
        let cell: Box<dyn MeasuredRenderable + Send + Sync> = Box::new(Arc::clone(&child));
        let table = Table::grid().with_row_cells([TableEntry::measurable(cell)]);
        let panel = Panel::default()
            .box_style(&ASCII)
            .padding(0)
            .expand(false)
            .with_measurable(Box::new(table));
        assert_eq!(console.measure(&panel, None), Measurement::exact(5));
        let columns = Columns::default()
            .expand(false)
            .gutter(1)
            .push_measurable(Arc::new(panel))
            .push_measurable(Tree::from_measurable(Arc::clone(&child)));

        for width in [20, 9, 20] {
            let segments =
                Renderable::render(&columns, &console, &console.options().update_width(width));
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain, "+---+ 界x\n|界x|    \n+---+    ");
            let linked: String = segments
                .iter()
                .filter(|segment| {
                    segment.style.as_ref().is_some_and(|style| {
                        style.link.as_deref() == Some("https://example.org/shared")
                            && style.attributes.contains(Attributes::BOLD)
                    })
                })
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(linked, "界x界x");
        }
        assert_eq!(Arc::strong_count(&child), 3);
    }

    #[test]
    fn unsized_strings_follow_active_themes_in_local_measured_wrappers() {
        let console = Console::builder().width(10).highlight(false).build();
        let boxed: Box<str> = "[accent]界x[/]".into();
        let local: Rc<str> = Rc::from("[accent]界x[/]");
        let shared: Arc<str> = Arc::from("[accent]界x[/]");

        for definition in ["bold red", "italic green"] {
            let _theme = console.use_theme(
                Theme::from_style_definitions([("accent", definition)], true).unwrap(),
                true,
            );
            for pointer in [&boxed as &dyn MeasuredRenderable, &local, &shared] {
                // Rc remains a local type. No Send, Sync, Clone, or 'static
                // requirement is introduced by pointer protocol forwarding.
                let panel = Panel::default()
                    .box_style(&ASCII)
                    .padding(0)
                    .expand(false)
                    .with_measurable(Rc::new(pointer));
                assert_eq!(console.measure(&panel, None), Measurement::exact(5));
                let segments = panel.render(&console, &console.options());
                let content = segments
                    .iter()
                    .find(|segment| segment.text == "界x")
                    .unwrap();
                assert_eq!(content.style, Some(Style::parse(definition).unwrap()));
            }
        }
    }

    #[test]
    fn shared_pointer_layouts_accept_worker_updates_while_owned_by_live() {
        let console = Arc::new(
            Console::builder()
                .width(8)
                .height(1)
                .force_terminal(false)
                .record(true)
                .file(Box::new(std::io::sink()))
                .build(),
        );
        let layout = Arc::new(
            Layout::from_renderable(Box::new(Text::new("before")))
                .name("status")
                .shared(),
        );
        let live = Live::new(Arc::clone(&console)).renderable(Arc::clone(&layout));
        live.start(true).unwrap();
        let worker = Arc::clone(&layout);
        std::thread::spawn(move || {
            let child: Box<dyn Renderable + Send + Sync> = Box::new(Text::new("after"));
            worker
                .update("status", Styled::new(child, Style::new().bold()))
                .unwrap();
        })
        .join()
        .unwrap();
        live.stop().unwrap();
        assert_eq!(console.export_recorded_text(false, false), "after   ");
    }
}
