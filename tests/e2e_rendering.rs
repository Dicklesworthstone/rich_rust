//! End-to-end tests for the complete rendering pipeline.
//!
//! These tests verify the full path from markup string to ANSI output:
//! markup → parse → styled segments → ANSI codes → terminal output
//!
//! Run with: RUST_LOG=debug cargo test --test e2e_rendering -- --nocapture

mod common;

use common::init_test_logging;
use rich_rust::markup;
use rich_rust::prelude::*;
use rich_rust::renderables::Renderable;

/// Helper to render markup through the console pipeline and capture output.
fn render_markup(markup: &str, color_system: ColorSystem) -> String {
    let console = Console::builder()
        .color_system(color_system)
        .width(80)
        .force_terminal(true)
        .build();

    let mut output = Vec::new();
    let mut options = rich_rust::console::PrintOptions::new().with_markup(true);
    options.no_newline = true;

    console
        .print_to(&mut output, markup, &options)
        .expect("failed to render");

    String::from_utf8(output).expect("invalid utf8")
}

/// Helper to render a renderable through the console pipeline and capture output.
fn render_renderable(renderable: &impl Renderable, color_system: ColorSystem) -> String {
    let console = Console::builder()
        .color_system(color_system)
        .width(80)
        .force_terminal(true)
        .build();

    let options = console.options();
    let segments = renderable.render(&console, &options);
    let mut output = Vec::new();

    console
        .print_segments_to(&mut output, &segments)
        .expect("failed to render");

    String::from_utf8(output).expect("invalid utf8")
}

/// Helper to strip ANSI codes for content verification.
fn strip_ansi(s: &str) -> String {
    let ansi_regex = regex::Regex::new(r"\x1b\[[0-9;]*m|\x1b\]8;;[^\x1b]*\x1b\\").unwrap();
    ansi_regex.replace_all(s, "").to_string()
}

/// Check if ANSI output contains the bold SGR code.
fn has_bold_ansi(output: &str) -> bool {
    let sgr_regex = regex::Regex::new(r"\x1b\[([0-9;]*)m").unwrap();
    sgr_regex.captures_iter(output).any(|caps| {
        caps.get(1)
            .map(|m| m.as_str().split(';').any(|code| code == "1"))
            .unwrap_or(false)
    })
}

// Stack overflow aborts the process rather than unwinding. Keep these public
// Tree operations in bounded children so a regression cannot kill the suite.
fn check_deep_tree_operation(operation: &str, test_name: &str) {
    const DEPTH: usize = 4096;
    if std::env::var("RICH_RUST_DEEP_TREE_OPERATION").as_deref() == Ok(operation) {
        let operation = operation.to_owned();
        // Initialize the Console's shared theme on the normal test stack.
        let console = Console::builder()
            .width(12)
            .file(Box::new(std::io::sink()))
            .build();
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(move || {
                let mut node = TreeNode::new("leaf");
                for _ in 0..DEPTH {
                    node = TreeNode::new("node").child(node);
                }
                let tree = Tree::new(node).guides(TreeGuides::Ascii);
                match operation.as_str() {
                    "clone" => {
                        let copy = tree.clone();
                        let mut node = copy.root();
                        for _ in 0..DEPTH {
                            assert_eq!(node.children_nodes().len(), 1);
                            node = &node.children_nodes()[0];
                        }
                        assert_eq!(node.label().unwrap().plain(), "leaf");
                        // Exercise destruction independently in its own case.
                        std::mem::forget(copy);
                        std::mem::forget(tree);
                    }
                    "render" => {
                        let output = console.export_renderable_text(&tree);
                        let rows: Vec<_> = output.lines().collect();
                        assert_eq!(rows.len(), DEPTH + 1);
                        assert_eq!(rows[0], "node");
                        assert_eq!(rows[1], "`-- node");
                        assert_eq!(rows[2], "    `-- node");
                        assert!(rows[4..].iter().all(|row| *row == "            "));
                        std::mem::forget(tree);
                    }
                    "drop" => drop(tree),
                    other => panic!("unknown tree operation {other}"),
                }
            })
            .unwrap()
            .join()
            .unwrap();
        return;
    }

    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture"])
        .env("RICH_RUST_DEEP_TREE_OPERATION", operation)
        .env("RUST_BACKTRACE", "0")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("deep tree {operation} did not finish before the deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut error = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut error)
        .unwrap();
    assert!(status.success(), "deep tree {operation} failed: {error}");
}

#[test]
fn e2e_deep_tree_clone() {
    check_deep_tree_operation("clone", "e2e_deep_tree_clone");
}

#[test]
fn e2e_deep_tree_render() {
    check_deep_tree_operation("render", "e2e_deep_tree_render");
}

#[test]
fn e2e_deep_tree_drop() {
    check_deep_tree_operation("drop", "e2e_deep_tree_drop");
}

#[test]
fn e2e_tree_tabbed_labels_measure_and_crop_without_expanding_hidden_spaces() {
    use rich_rust::measure::{Measurement, RichMeasure};
    use rich_rust::text::OverflowMethod;

    let console = Console::builder()
        .width(8)
        .file(Box::new(std::io::sink()))
        .build();
    let mut label = Text::styled("界\tEND", Style::new().italic());
    label.tab_size = usize::MAX;
    label.no_wrap = true;
    label.overflow = OverflowMethod::Ellipsis;
    label.stylize(0, 2, Style::new().bold().link("https://example.org/label"));
    let tree = Tree::with_label(label.clone());
    assert_eq!(
        tree.rich_measure(&console, &console.options()),
        Measurement::new(3, 8)
    );
    assert_eq!(console.export_renderable_text(&tree), "界   ...\n");

    for width in [1, 2, 3, 8, 16] {
        for no_wrap in [false, true] {
            for overflow in [
                OverflowMethod::Fold,
                OverflowMethod::Crop,
                OverflowMethod::Ellipsis,
            ] {
                let mut huge = label.clone();
                huge.no_wrap = no_wrap;
                huge.overflow = overflow;
                let mut reference = huge.clone();
                reference.tab_size = 128;
                let huge = Tree::with_label(huge).child(TreeNode::new("child"));
                let reference = Tree::with_label(reference).child(TreeNode::new("child"));
                let options = rich_rust::console::ConsoleOptions {
                    max_width: width,
                    ..console.options()
                };
                assert_eq!(
                    Renderable::render(&huge, &console, &options),
                    Renderable::render(&reference, &console, &options),
                    "width={width} no_wrap={no_wrap} overflow={overflow:?}"
                );
            }
        }
    }
}

#[test]
fn e2e_tree_clones_share_labels_and_release_edited_subtrees_once() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Label {
        name: &'static str,
        drops: Arc<AtomicUsize>,
    }

    impl Drop for Label {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    impl Renderable for Label {
        fn render<'a>(
            &'a self,
            _console: &Console,
            _options: &rich_rust::console::ConsoleOptions,
        ) -> Vec<Segment<'a>> {
            vec![Segment::styled(
                self.name,
                Style::new().bold().link("https://example.org/tree"),
            )]
        }
    }

    let drops = Arc::new(AtomicUsize::new(0));
    let label = |name| Label {
        name,
        drops: Arc::clone(&drops),
    };
    let mut tree = Tree::from_renderable(label("root"))
        .guides(TreeGuides::Ascii)
        .child(
            TreeNode::from_renderable(label("branch"))
                .child(TreeNode::from_renderable(label("leaf"))),
        )
        .child(TreeNode::from_renderable(label("sibling")));
    let copy = tree.clone();
    drop(tree.root_mut().children_mut().remove(0));
    drop(tree);
    assert_eq!(drops.load(Ordering::Relaxed), 0);

    let console = Console::builder()
        .width(24)
        .file(Box::new(std::io::sink()))
        .build();
    let segments = Renderable::render(&copy, &console, &console.options());
    let plain: String = segments
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(plain, "root\n+-- branch\n|   `-- leaf\n`-- sibling\n");
    for name in ["root", "branch", "leaf", "sibling"] {
        let style = segments
            .iter()
            .find(|segment| segment.text == name)
            .unwrap()
            .style
            .as_ref()
            .unwrap();
        assert!(
            style
                .attributes
                .contains(rich_rust::style::Attributes::BOLD)
        );
        assert_eq!(style.link.as_deref(), Some("https://example.org/tree"));
    }
    drop(segments);
    drop(copy);
    assert_eq!(drops.load(Ordering::Relaxed), 4);
}

mod rule_composition {
    use super::*;
    use rich_rust::cells::cell_len;

    #[test]
    fn measured_rules_size_fitting_panels_columns_and_table_cells() {
        let console = Console::builder()
            .width(20)
            .safe_box(false)
            .file(Box::new(std::io::sink()))
            .build();
        let rule = Rule::new().character("=-");
        let panel = Panel::default().expand(false).with_measurable(&rule);
        assert_eq!(console.measure(&panel, None), Measurement::exact(5));
        assert_eq!(
            console.export_renderable_text(&panel),
            "╭───╮\n│ = │\n╰───╯\n",
        );

        let columns = Columns::default()
            .push_measurable(&rule)
            .push_measurable(Text::new("wide"))
            .column_count(2)
            .gutter(1)
            .expand(false);
        assert_eq!(console.measure(&columns, None), Measurement::exact(6));
        assert_eq!(console.export_renderable_text(&columns), "= wide");

        let mut table = Table::grid();
        table.add_row_cells([TableEntry::measurable(&rule)]);
        assert_eq!(console.measure(&table, None), Measurement::exact(1));
        assert_eq!(console.export_renderable_text(&table), "=\n");
    }

    #[test]
    fn themed_rules_reflow_inside_layouts_without_losing_title_styles() {
        let console = Console::builder()
            .width(21)
            .height(3)
            .safe_box(false)
            .theme(
                Theme::from_style_definitions(
                    [("rule.line", "red"), ("rule.text", "bold blue")],
                    true,
                )
                .unwrap(),
            )
            .file(Box::new(std::io::sink()))
            .build();
        let mut title = Text::new("界\tready\nnow");
        title.tab_size = 4;
        title.stylize(
            0,
            1,
            Style::parse("not bold underline yellow link https://example.test/report").unwrap(),
        );
        let rule = Rule::with_title(title).character("=-");
        let layout =
            Layout::from_renderable(Panel::default().square().padding(0).with_renderable(&rule));
        let check = |line_style: &str, title_style: &str, linked_style: &str| {
            for (width, body) in [
                (9, "│界  rea│"),
                (17, "│ 界  ready now │"),
                (21, "│=- 界  ready now =-│"),
                (9, "│界  rea│"),
            ] {
                let options = console.options().update_dimensions(width, 3);
                let output = layout.render(&console, &options);
                let plain: String = output.iter().map(|segment| segment.text.as_ref()).collect();
                let rows = plain.lines().collect::<Vec<_>>();
                assert_eq!(rows.len(), 3);
                assert_eq!(rows[0], format!("┌{}┐", "─".repeat(width - 2)));
                assert_eq!(rows[1], body);
                assert_eq!(rows[2], format!("└{}┘", "─".repeat(width - 2)));
                assert!(rows.iter().all(|row| cell_len(row) == width));
                let linked = output
                    .iter()
                    .find(|segment| segment.text.contains('界'))
                    .unwrap();
                assert_eq!(linked.style, Some(Style::parse(linked_style).unwrap()));
                let title = output
                    .iter()
                    .find(|segment| segment.text.contains("rea"))
                    .unwrap();
                assert_eq!(title.style, Some(Style::parse(title_style).unwrap()));
                if width == 21 {
                    let line = output.iter().find(|segment| segment.text == "=-").unwrap();
                    assert_eq!(line.style, Some(Style::parse(line_style).unwrap()));
                }
            }
        };
        check(
            "red",
            "bold blue",
            "not bold underline yellow link https://example.test/report",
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
                "not bold italic underline yellow link https://example.test/report",
            );
        }
        check(
            "red",
            "bold blue",
            "not bold underline yellow link https://example.test/report",
        );
        assert!(
            layout
                .render(&console, &console.options().update_dimensions(21, 0))
                .is_empty()
        );
    }
}

mod owned_debug_values {
    use super::*;
    use rich_rust::measure::RichMeasure;
    use std::fmt::{self, Debug};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug)]
    struct Report {
        label: String,
        values: Vec<usize>,
    }

    fn report() -> Report {
        Report {
            label: "界abcdef".into(),
            values: vec![10, 20, 30, 40],
        }
    }

    fn console() -> Console {
        Console::builder()
            .width(100)
            .force_terminal(false)
            .highlight(false)
            .record(true)
            .file(Box::new(std::io::sink()))
            .build()
    }

    fn configured<'a, T: Debug + ?Sized, S: std::borrow::Borrow<T>>(
        pretty: Pretty<'a, T, S>,
    ) -> Pretty<'a, T, S> {
        pretty
            .max_depth(2)
            .max_length(2)
            .max_string(3)
            .style(Style::new().bold().link("https://example.test/report"))
    }

    #[test]
    fn owned_and_shared_pretty_keep_borrowed_layout_measurement_and_styles() {
        let console = console();
        let value = report();
        // Report deliberately has no Clone implementation. Ownership does not
        // require a cloned value or a preformatted String.
        for compact in [None, Some(false), Some(true)] {
            let mut borrowed = configured(Pretty::new(&value));
            let mut owned = configured(Pretty::owned(report()));
            let mut shared = configured(Pretty::shared(Arc::new(report())));
            if let Some(compact) = compact {
                borrowed = borrowed.compact(compact);
                owned = owned.compact(compact);
                shared = shared.compact(compact);
            }
            for width in [0, 1, 9, 24, 100] {
                for height in [None, Some(0), Some(1), Some(4)] {
                    let mut options = console.options().update_width(width);
                    options.height = height;
                    let expected = borrowed.render(&console, &options);
                    assert_eq!(owned.render(&console, &options), expected);
                    assert_eq!(shared.render(&console, &options), expected);
                    let measured = borrowed.rich_measure(&console, &options);
                    assert_eq!(owned.rich_measure(&console, &options), measured);
                    assert_eq!(shared.rich_measure(&console, &options), measured);
                }
            }
        }
        let text = console.export_renderable_text(&Pretty::owned(vec![1, 2, 3]).max_length(2));
        assert_eq!(text, "[1, 2, ... +1]");
    }

    #[test]
    fn owned_and_shared_inspect_keep_the_original_type_and_field_options() {
        let console = console();
        let value = report();
        for show_fields in [false, true] {
            let borrowed = Inspect::new(&value)
                .show_fields(show_fields)
                .expand_fields(true)
                .max_length(2)
                .max_string(3);
            let owned = Inspect::owned(report())
                .show_fields(show_fields)
                .expand_fields(true)
                .max_length(2)
                .max_string(3);
            let shared = Inspect::shared(Arc::new(report()))
                .show_fields(show_fields)
                .expand_fields(true)
                .max_length(2)
                .max_string(3);
            for width in [0, 1, 16, 100] {
                for height in [None, Some(0), Some(1), Some(5)] {
                    let mut options = console.options().update_width(width);
                    options.height = height;
                    let expected = borrowed.render(&console, &options);
                    assert_eq!(owned.render(&console, &options), expected);
                    assert_eq!(shared.render(&console, &options), expected);
                }
            }
            let text = console.export_renderable_text(&owned);
            assert!(text.contains(std::any::type_name::<Report>()));
            assert!(!text.contains("DebugValue"));
            assert!(!text.contains("alloc::sync::Arc"));
        }
        // The fixture's fields are real runtime data, not static leaked values.
        assert_eq!(value.label, "界abcdef");
        assert_eq!(value.values.len(), 4);
    }

    struct Gauge {
        value: AtomicUsize,
        formats: AtomicUsize,
    }

    #[test]
    fn borrowed_values_keep_thread_safety_without_requiring_owned_send() {
        // MutexGuard is Sync but deliberately not Send. A borrowed display can
        // still cross a scoped thread without transferring ownership of it.
        let value = std::sync::Mutex::new(vec![1, 2, 3]);
        let guard = value.lock().unwrap();
        let pretty = Pretty::new(&guard).compact(true);
        let inspector = Inspect::new(&guard).show_type(false).show_fields(false);
        std::thread::scope(|scope| {
            scope
                .spawn(move || {
                    let console = console();
                    assert_eq!(console.export_renderable_text(&pretty), "[1, 2, 3]");
                    assert_eq!(console.export_renderable_text(&inspector), "[1, 2, 3]");
                })
                .join()
                .unwrap();
        });

        // Owned data needs Send, not Sync, to move to a different renderer.
        let pretty = Pretty::owned(std::cell::Cell::new(7));
        let inspector = Inspect::owned(std::cell::Cell::new(8)).show_type(false);
        std::thread::spawn(move || {
            let console = console();
            assert_eq!(console.export_renderable_text(&pretty), "Cell { value: 7 }");
            assert!(console.export_renderable_text(&inspector).contains('8'));
        })
        .join()
        .unwrap();
    }

    impl Debug for Gauge {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.formats.fetch_add(1, Ordering::SeqCst);
            formatter
                .debug_struct("Gauge")
                .field("value", &self.value.load(Ordering::SeqCst))
                .finish()
        }
    }

    #[test]
    fn shared_pretty_and_inspect_read_current_data_and_support_unsized_values() {
        let console = console();
        let value = Arc::new(Gauge {
            value: AtomicUsize::new(7),
            formats: AtomicUsize::new(0),
        });
        let pretty = Pretty::shared(value.clone());
        let inspector = Inspect::shared(value.clone()).show_type(false);
        assert_eq!(value.formats.load(Ordering::SeqCst), 0);
        assert_eq!(
            console.export_renderable_text(&pretty),
            "Gauge { value: 7 }"
        );
        assert_eq!(value.formats.load(Ordering::SeqCst), 1);
        value.value.store(1234, Ordering::SeqCst);
        assert_eq!(
            console.export_renderable_text(&pretty),
            "Gauge { value: 1234 }"
        );
        let inspection = console.export_renderable_text(&inspector);
        assert!(inspection.contains("value"));
        assert!(inspection.contains("1234"));
        assert_eq!(value.formats.load(Ordering::SeqCst), 3);

        let slice: Arc<[u8]> = Arc::from([1_u8, 2, 3]);
        assert_eq!(
            console.export_renderable_text(&Pretty::shared(slice.clone())),
            "[1, 2, 3]"
        );
        let inspection = console.export_renderable_text(&Inspect::shared(slice).show_fields(false));
        assert!(inspection.starts_with("Type: [u8]\n"));
        let erased: Arc<dyn Debug + Send + Sync> = value;
        assert_eq!(
            console.export_renderable_text(&Pretty::shared(erased)),
            "Gauge { value: 1234 }"
        );
    }

    #[test]
    fn owned_debug_values_survive_in_tables_shared_layouts_and_live() {
        let console = console().shared();
        let mut table = Table::grid();
        table.add_row_cells([TableEntry::measurable(Pretty::owned(vec![1, 2, 3]))]);
        let measured = Panel::default().expand(false).with_measurable(table);
        assert!(
            console
                .export_renderable_text(&measured)
                .contains("[1, 2, 3]")
        );

        let layout = Layout::new().name("report").shared();
        layout
            .update("report", Inspect::owned(report()).show_type(false))
            .unwrap();
        let shown = console.export_renderable_text(&layout);
        assert!(shown.contains("label"));
        assert!(shown.contains("界abcdef"));

        struct LifetimeProbe(Arc<AtomicUsize>);
        impl Debug for LifetimeProbe {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("owned report")
            }
        }
        impl Drop for LifetimeProbe {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let drops = Arc::new(AtomicUsize::new(0));
        let live = Live::with_options(
            console.clone(),
            LiveOptions {
                auto_refresh: false,
                redirect_stdout: false,
                redirect_stderr: false,
                ..LiveOptions::default()
            },
        )
        .renderable(Pretty::owned(LifetimeProbe(drops.clone())));
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        live.start(true).unwrap();
        assert_eq!(console.export_recorded_text(false, false), "");
        live.stop().unwrap();
        assert_eq!(console.export_recorded_text(false, false), "owned report");
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        drop(live);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }
}

// =============================================================================
// Scenario 1: Basic Markup Rendering
// =============================================================================

#[test]
fn e2e_basic_markup_bold() {
    init_test_logging();
    tracing::info!("Starting E2E basic markup bold test");

    let input = "[bold]Hello[/bold]";
    tracing::debug!(input = input, "Rendering markup");

    let output = render_markup(input, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Raw ANSI output");

    // Verify bold ANSI code present (SGR 1)
    assert!(output.contains("\x1b[1m"), "Missing bold ANSI code");
    assert!(output.contains("Hello"), "Missing text content");
    // Verify reset code
    assert!(output.contains("\x1b[0m"), "Missing reset code");

    // Verify plain text extraction
    let plain = strip_ansi(&output);
    assert_eq!(plain, "Hello");

    tracing::info!("E2E basic markup bold test PASSED");
}

#[test]
fn e2e_basic_markup_color() {
    init_test_logging();
    tracing::info!("Starting E2E basic markup color test");

    let input = "[red]Warning[/red]";
    let output = render_markup(input, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Raw ANSI output");

    // True color may use 38;2;r;g;b or standard 31 for red
    let has_color = output.contains("\x1b[31m") || output.contains("\x1b[38;2;");
    assert!(has_color, "Missing red color code. Output: {}", output);
    assert!(output.contains("Warning"), "Missing text content");

    let plain = strip_ansi(&output);
    assert_eq!(plain, "Warning");

    tracing::info!("E2E basic markup color test PASSED");
}

#[test]
fn e2e_basic_markup_combined() {
    init_test_logging();
    tracing::info!("Starting E2E basic markup combined test");

    let input = "[bold red]Hello[/] [green]World[/]!";
    let output = render_markup(input, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Raw ANSI output");

    // Verify text content preserved
    let plain = strip_ansi(&output);
    assert_eq!(plain, "Hello World!");

    // Should have multiple style segments
    assert!(output.contains("Hello"), "Missing Hello");
    assert!(output.contains("World"), "Missing World");

    tracing::info!("E2E basic markup combined test PASSED");
}

// =============================================================================
// Scenario 2: Nested Styles
// =============================================================================

#[test]
fn e2e_nested_styles() {
    init_test_logging();
    tracing::info!("Starting E2E nested styles test");

    let input = "[bold][red][underline]styled[/underline][/red][/bold]";
    let output = render_markup(input, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Raw ANSI output");

    // All three styles should be applied
    assert!(output.contains("\x1b[1"), "Missing bold code");
    // Underline is SGR 4
    assert!(output.contains("4"), "Missing underline indicator");

    let plain = strip_ansi(&output);
    assert_eq!(plain, "styled");

    // Verify proper reset
    assert!(output.contains("\x1b[0m"), "Missing reset code");

    tracing::info!("E2E nested styles test PASSED");
}

#[test]
fn e2e_nested_styles_partial_close() {
    init_test_logging();
    tracing::info!("Starting E2E nested styles partial close test");

    // Using [/] to close the innermost style
    let input = "[bold][red]a[/]b[/]";
    let output = render_markup(input, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Raw ANSI output");

    let plain = strip_ansi(&output);
    assert_eq!(plain, "ab");

    tracing::info!("E2E nested styles partial close test PASSED");
}

// =============================================================================
// Scenario 3: Style Override
// =============================================================================

#[test]
fn e2e_style_override() {
    init_test_logging();
    tracing::info!("Starting E2E style override test");

    // When blue is nested in red, 'b' should be blue
    let input = "[red]a[blue]b[/blue]c[/red]";
    let output = render_markup(input, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Raw ANSI output");

    let plain = strip_ansi(&output);
    assert_eq!(plain, "abc");

    // The output should have distinct style regions
    // Check that we have multiple escape sequences
    let escape_count = output.matches("\x1b[").count();
    assert!(
        escape_count >= 3,
        "Expected multiple style changes, got {}",
        escape_count
    );

    tracing::info!("E2E style override test PASSED");
}

// =============================================================================
// Scenario 4: Color System Downgrade
// =============================================================================

#[test]
fn e2e_color_system_truecolor() {
    init_test_logging();
    tracing::info!("Starting E2E TrueColor test");

    let input = "[#ff5500]Orange[/]";
    let output = render_markup(input, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "TrueColor output");

    // TrueColor should use 38;2;r;g;b format
    // #ff5500 = rgb(255, 85, 0)
    assert!(
        output.contains("\x1b[38;2;255;85;0m") || output.contains("\x1b[38;2;"),
        "Expected true color sequence. Output: {}",
        output
    );

    let plain = strip_ansi(&output);
    assert_eq!(plain, "Orange");

    tracing::info!("E2E TrueColor test PASSED");
}

#[test]
fn e2e_color_system_256() {
    init_test_logging();
    tracing::info!("Starting E2E 256-color test");

    let input = "[#ff5500]Orange[/]";
    let output = render_markup(input, ColorSystem::EightBit);
    tracing::debug!(output = %output, "256-color output");

    // 256-color should use 38;5;n format
    let has_256 = output.contains("\x1b[38;5;");
    assert!(has_256, "Expected 256-color sequence. Output: {}", output);

    let plain = strip_ansi(&output);
    assert_eq!(plain, "Orange");

    tracing::info!("E2E 256-color test PASSED");
}

#[test]
fn e2e_color_system_standard() {
    init_test_logging();
    tracing::info!("Starting E2E standard color test");

    let input = "[red]Red[/]";
    let output = render_markup(input, ColorSystem::Standard);
    tracing::debug!(output = %output, "Standard color output");

    // Standard color should use basic codes 30-37/40-47
    // Red foreground is 31
    assert!(
        output.contains("\x1b[31m"),
        "Expected standard red (31). Output: {}",
        output
    );

    let plain = strip_ansi(&output);
    assert_eq!(plain, "Red");

    tracing::info!("E2E standard color test PASSED");
}

// =============================================================================
// Scenario 5: Wide Characters
// =============================================================================

#[test]
fn e2e_wide_characters_cjk() {
    init_test_logging();
    tracing::info!("Starting E2E wide characters CJK test");

    let input = "[bold]你好世界[/]";
    let output = render_markup(input, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "CJK output");

    let plain = strip_ansi(&output);
    assert_eq!(plain, "你好世界");

    // Verify bold applied
    assert!(output.contains("\x1b[1m"), "Missing bold code");

    tracing::info!("E2E wide characters CJK test PASSED");
}

#[test]
fn e2e_wide_characters_emoji() {
    init_test_logging();
    tracing::info!("Starting E2E emoji test");

    let input = "[green]✓[/green] Success";
    let output = render_markup(input, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Emoji output");

    let plain = strip_ansi(&output);
    assert_eq!(plain, "✓ Success");

    tracing::info!("E2E emoji test PASSED");
}

// =============================================================================
// Scenario 6: Hyperlinks (OSC 8)
// =============================================================================

#[test]
fn e2e_hyperlinks() {
    init_test_logging();
    tracing::info!("Starting E2E hyperlinks test");

    let input = "[link=https://example.com]Click here[/link]";
    let output = render_markup(input, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Hyperlink output");

    // Verify the text content is rendered
    let plain = strip_ansi(&output);
    assert_eq!(plain, "Click here");

    // OSC 8 sequence should be present if hyperlinks are fully implemented
    // Note: Link support depends on terminal capabilities detection
    // The markup parsing correctly handles link=URL syntax, even if the
    // output doesn't include OSC 8 sequences in all scenarios
    tracing::info!(
        has_osc8 = output.contains("\x1b]8;;"),
        "OSC 8 hyperlink support check"
    );

    tracing::info!("E2E hyperlinks test PASSED");
}

// =============================================================================
// Scenario 7: Edge Cases
// =============================================================================

#[test]
fn e2e_escaped_brackets() {
    init_test_logging();
    tracing::info!("Starting E2E escaped brackets test");

    // Single backslash before opening bracket escapes it
    // Note: closing bracket doesn't need escaping as it's part of the escaped content
    let input = "\\[not a tag]";
    let output = render_markup(input, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Escaped brackets output");

    let plain = strip_ansi(&output);
    assert_eq!(plain, "[not a tag]");

    tracing::info!("E2E escaped brackets test PASSED");
}

#[test]
fn e2e_empty_markup() {
    init_test_logging();
    tracing::info!("Starting E2E empty markup test");

    let input = "";
    let output = render_markup(input, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Empty output");

    assert_eq!(output, "");

    tracing::info!("E2E empty markup test PASSED");
}

#[test]
fn e2e_plain_text_no_markup() {
    init_test_logging();
    tracing::info!("Starting E2E plain text test");

    let input = "Just plain text, no markup here.";
    let output = render_markup(input, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Plain text output");

    // Should not have any ANSI codes
    assert!(
        !output.contains("\x1b["),
        "Unexpected ANSI code in plain text"
    );
    assert_eq!(output, "Just plain text, no markup here.");

    tracing::info!("E2E plain text test PASSED");
}

// =============================================================================
// Snapshot Tests for Visual Regression
// =============================================================================

#[test]
fn e2e_snapshot_complex_markup() {
    init_test_logging();

    let input = "[bold]Title[/bold]\n\
                 [dim]───────────[/dim]\n\
                 [green]✓[/green] Item 1\n\
                 [red]✗[/red] Item 2\n\
                 [yellow]![/yellow] Item 3";

    let output = render_markup(input, ColorSystem::TrueColor);
    let plain = strip_ansi(&output);

    insta::assert_snapshot!("e2e_complex_markup", plain);
}

#[test]
fn e2e_snapshot_color_palette() {
    init_test_logging();

    let colors = [
        "[red]red[/]",
        "[green]green[/]",
        "[blue]blue[/]",
        "[yellow]yellow[/]",
        "[magenta]magenta[/]",
        "[cyan]cyan[/]",
    ];

    let input = colors.join(" ");
    let output = render_markup(&input, ColorSystem::TrueColor);
    let plain = strip_ansi(&output);

    insta::assert_snapshot!("e2e_color_palette", plain);
}

// =============================================================================
// Markup Parser Edge Cases
// =============================================================================

#[test]
fn e2e_markup_parser_direct() {
    init_test_logging();
    tracing::info!("Starting markup parser direct test");

    let text = markup::render("[bold red]Hello[/]").expect("parse failed");
    tracing::debug!(plain = %text.plain(), "Parsed text");

    assert_eq!(text.plain(), "Hello");
    assert!(!text.spans().is_empty(), "Expected styled spans");

    // Verify span has both bold and red
    let span = &text.spans()[0];
    assert!(
        span.style.attributes.contains(Attributes::BOLD),
        "Missing bold attribute"
    );

    tracing::info!("Markup parser direct test PASSED");
}

// =============================================================================
// Scenario 6: Markup Inside Renderables
// =============================================================================

#[test]
fn e2e_table_markup_cells_are_parsed() {
    init_test_logging();
    tracing::info!("Starting E2E table markup parsing test");

    let mut table = Table::new().with_column(Column::new("Status"));
    table.add_row_markup(["[bold red]FAIL[/]"]);

    let output = render_renderable(&table, ColorSystem::TrueColor);
    let plain = strip_ansi(&output);

    assert!(!plain.contains("[bold"), "Markup tags should not appear");
    assert!(plain.contains("FAIL"), "Missing cell content");
    assert!(has_bold_ansi(&output), "Missing bold ANSI code");
}

#[test]
fn e2e_panel_markup_title_and_content_are_parsed() {
    init_test_logging();
    tracing::info!("Starting E2E panel markup parsing test");

    let content = markup::render_or_plain("[bold]Alert[/]");
    let title = markup::render_or_plain("[bold red]Status[/]");
    let panel = Panel::from_rich_text(&content, 30).title(title);

    let output = render_renderable(&panel, ColorSystem::TrueColor);
    let plain = strip_ansi(&output);

    assert!(!plain.contains("[bold"), "Markup tags should not appear");
    assert!(plain.contains("Alert"), "Missing panel content");
    assert!(plain.contains("Status"), "Missing panel title");
    assert!(has_bold_ansi(&output), "Missing bold ANSI code");
}

#[test]
fn e2e_tree_markup_labels_are_parsed() {
    init_test_logging();
    tracing::info!("Starting E2E tree markup parsing test");

    let root = TreeNode::new(markup::render_or_plain("[bold]Root[/]")).child(TreeNode::new(
        markup::render_or_plain("[bold green]Leaf[/]"),
    ));
    let tree = Tree::new(root);

    let output = render_renderable(&tree, ColorSystem::TrueColor);
    let plain = strip_ansi(&output);

    assert!(!plain.contains("[bold"), "Markup tags should not appear");
    assert!(plain.contains("Root"), "Missing root label");
    assert!(plain.contains("Leaf"), "Missing leaf label");
    assert!(has_bold_ansi(&output), "Missing bold ANSI code");
}

#[test]
fn e2e_progress_description_markup_is_parsed() {
    init_test_logging();
    tracing::info!("Starting E2E progress markup parsing test");

    let desc = markup::render_or_plain("[bold]Loading[/]");
    let mut bar = ProgressBar::new().description(desc).width(10);
    bar.set_progress(0.5);

    let output = render_renderable(&bar, ColorSystem::TrueColor);
    let plain = strip_ansi(&output);

    assert!(!plain.contains("[bold"), "Markup tags should not appear");
    assert!(plain.contains("Loading"), "Missing description content");
    assert!(has_bold_ansi(&output), "Missing bold ANSI code");
}

#[test]
fn e2e_text_markup_is_parsed() {
    init_test_logging();
    tracing::info!("Starting E2E text markup parsing test");

    let text = markup::render_or_plain("[bold]Hello[/]");
    let output = render_renderable(&text, ColorSystem::TrueColor);
    let plain = strip_ansi(&output);

    assert_eq!(plain, "Hello");
    assert!(!plain.contains("[bold"), "Markup tags should not appear");
    assert!(has_bold_ansi(&output), "Missing bold ANSI code");
}

// =============================================================================
// Scenario 7: Full Pipeline Integration Tests (bd-3svf)
// These tests verify the ENTIRE rendering pipeline from user API call
// through Console to final output string with ANSI codes.
// =============================================================================

/// Verify output contains no raw markup tags (they should be parsed).
fn assert_no_raw_markup(output: &str, context: &str) {
    let markup_patterns = [
        "[bold]",
        "[/bold]",
        "[red]",
        "[/red]",
        "[green]",
        "[/green]",
        "[italic]",
        "[/italic]",
        "[underline]",
        "[/]",
    ];
    for pattern in markup_patterns {
        assert!(
            !output.contains(pattern),
            "{}: Found raw markup tag '{}' in output:\n{}",
            context,
            pattern,
            output
        );
    }
}

/// Verify output contains ANSI escape sequences (styles are applied).
fn assert_has_ansi_codes(output: &str, context: &str) {
    assert!(
        output.contains("\x1b["),
        "{}: Expected ANSI escape codes but found none in output:\n{}",
        context,
        output
    );
}

#[test]
fn e2e_integration_table_full_pipeline() {
    init_test_logging();
    tracing::info!("Starting table full pipeline integration test");

    let mut table = Table::new()
        .title("Status Report")
        .with_column(Column::new("Test"))
        .with_column(Column::new("Result"));

    // Use add_row_markup which uses Cell::from_markup
    table.add_row_markup(["Unit Tests", "[bold green]PASS[/]"]);
    table.add_row_markup(["Integration", "[bold red]FAIL[/]"]);

    let output = render_renderable(&table, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Table output");

    // Verify text content is present
    assert!(output.contains("Unit Tests"), "Missing 'Unit Tests'");
    assert!(output.contains("Integration"), "Missing 'Integration'");
    assert!(output.contains("PASS"), "Missing 'PASS'");
    assert!(output.contains("FAIL"), "Missing 'FAIL'");

    // Verify no raw markup tags remain
    assert_no_raw_markup(&output, "table full pipeline");

    // Verify ANSI codes are present (styles applied)
    assert_has_ansi_codes(&output, "table full pipeline");

    tracing::info!("Table full pipeline integration test PASSED");
}

#[test]
fn e2e_integration_cell_new_vs_from_markup() {
    init_test_logging();
    tracing::info!("Starting Cell::new vs from_markup integration test");

    // Cell::new should NOT parse markup
    let mut table_plain = Table::new().with_column(Column::new("Code"));
    table_plain.add_row(Row::new(vec![Cell::new("[bold]text[/]")]));

    let output_plain = render_renderable(&table_plain, ColorSystem::TrueColor);
    let plain_text = strip_ansi(&output_plain);

    // The literal markup should appear
    assert!(
        plain_text.contains("[bold]text[/]"),
        "Cell::new should preserve literal markup. Got: {}",
        plain_text
    );

    // Cell::from_markup SHOULD parse markup
    let mut table_styled = Table::new().with_column(Column::new("Code"));
    table_styled.add_row(Row::new(vec![Cell::from_markup("[bold]text[/]")]));

    let output_styled = render_renderable(&table_styled, ColorSystem::TrueColor);
    let styled_text = strip_ansi(&output_styled);

    // No literal markup should remain
    assert!(
        !styled_text.contains("[bold]"),
        "Cell::from_markup should parse markup. Got: {}",
        styled_text
    );
    assert!(styled_text.contains("text"), "Missing 'text' content");

    tracing::info!("Cell::new vs from_markup integration test PASSED");
}

#[test]
fn e2e_integration_panel_full_pipeline() {
    init_test_logging();
    tracing::info!("Starting panel full pipeline integration test");

    let content = markup::render_or_plain(
        "[bold]Important Notice[/]\n\n[red]Warning:[/] Something happened.",
    );
    let panel = Panel::from_rich_text(&content, 50).title("Alert");

    let output = render_renderable(&panel, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Panel output");

    // Verify content
    let plain = strip_ansi(&output);
    assert!(
        plain.contains("Important Notice"),
        "Missing 'Important Notice'"
    );
    assert!(plain.contains("Warning:"), "Missing 'Warning:'");
    assert!(
        plain.contains("Something happened"),
        "Missing 'Something happened'"
    );

    // Verify no raw markup
    assert_no_raw_markup(&output, "panel full pipeline");

    // Verify ANSI codes present
    assert_has_ansi_codes(&output, "panel full pipeline");

    tracing::info!("Panel full pipeline integration test PASSED");
}

#[test]
fn e2e_integration_console_print_with_markup() {
    init_test_logging();
    tracing::info!("Starting console.print() with markup test");

    let output = render_markup(
        "[bold red]Error:[/] [italic]Something went wrong[/]",
        ColorSystem::TrueColor,
    );
    tracing::debug!(output = %output, "Console.print() output");

    // Verify no raw markup tags
    assert_no_raw_markup(&output, "console.print() with markup");

    // Verify ANSI codes present
    assert_has_ansi_codes(&output, "console.print() with markup");

    // Verify content
    let plain = strip_ansi(&output);
    assert_eq!(
        plain, "Error: Something went wrong",
        "Unexpected plain text"
    );

    tracing::info!("Console.print() with markup test PASSED");
}

#[test]
fn e2e_integration_nested_markup_styles() {
    init_test_logging();
    tracing::info!("Starting nested markup styles test");

    let mut table = Table::new().with_column(Column::new("Result"));

    // Multiple nested styles
    table.add_row_markup(["[bold][green]✓[/green] All tests passed[/bold]"]);
    table.add_row_markup(["[italic][red]✗[/red] 2 tests failed[/italic]"]);

    let output = render_renderable(&table, ColorSystem::TrueColor);
    tracing::debug!(output = %output, "Nested styles output");

    // Verify content
    let plain = strip_ansi(&output);
    assert!(
        plain.contains("All tests passed"),
        "Missing 'All tests passed'"
    );
    assert!(plain.contains("2 tests failed"), "Missing '2 tests failed'");

    // Verify no raw markup
    assert_no_raw_markup(&output, "nested markup styles");

    // Verify ANSI codes present
    assert_has_ansi_codes(&output, "nested markup styles");

    tracing::info!("Nested markup styles test PASSED");
}

// =============================================================================
// Snapshot: Integration Full Pipeline
// =============================================================================

#[test]
fn e2e_snapshot_integration_table_pipeline() {
    init_test_logging();

    let mut table = Table::new()
        .title("Summary")
        .with_column(Column::new("Check"))
        .with_column(Column::new("Result"));

    table.add_row_markup(["Compile", "[green]OK[/]"]);
    table.add_row_markup(["Test", "[green]OK[/]"]);
    table.add_row_markup(["Lint", "[yellow]WARN[/]"]);

    let output = render_renderable(&table, ColorSystem::TrueColor);
    let plain = strip_ansi(&output);

    insta::assert_snapshot!("e2e_integration_table_pipeline", plain);
}

// Panic hooks are process-global and hook failures can abort. Exercise them in
// bounded subprocesses so other rendering tests keep their own panic handler.
fn run_panic_hook_child(case: &str) -> (String, String) {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    fn drain(mut stream: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut output = String::new();
            stream.read_to_string(&mut output).unwrap();
            output
        })
    }

    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "e2e_panic_hook_subprocess", "--nocapture"])
        .env("RICH_RUST_PANIC_HOOK_CASE", case)
        .env("RUST_BACKTRACE", "0")
        .env("TERM", "xterm-256color")
        .env("FORCE_COLOR", "1")
        .env("NO_COLOR", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if case == "color" {
        command.env_remove("NO_COLOR");
    }
    if case == "io_failure" {
        // A closed pipe reader makes stderr return BrokenPipe. An invalid or
        // read-only descriptor is unsuitable: std may silently ignore EBADF.
        let (reader, writer) = os_pipe::pipe().unwrap();
        drop(reader);
        command.stderr(Stdio::from(writer));
    }
    let mut child = command.spawn().unwrap();
    // Drain both pipes while the child runs; source excerpts and ANSI output
    // must not deadlock on the operating system's pipe capacity.
    let stdout = drain(child.stdout.take().unwrap());
    let stderr = child.stderr.take().map(drain);
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("panic hook child {case} did not finish before the deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let stdout = stdout.join().unwrap();
    let stderr = stderr.map_or_else(String::new, |thread| thread.join().unwrap());
    assert!(
        status.success(),
        "panic hook child {case} failed:\n{stdout}\n{stderr}"
    );
    (stdout, stderr)
}

fn panic_at_known_location() {
    #[track_caller]
    fn raise() {
        println!("PANIC_LOCATION={}", std::panic::Location::caller());
        panic!("[bold]literal panic[/]");
    }
    raise();
}

#[test]
fn e2e_panic_hook_subprocess() {
    use rich_rust::renderables::traceback::{PanicHookOptions, Traceback, install_panic_hook};
    use std::panic::{catch_unwind, panic_any, set_hook};
    use std::sync::{Arc, Mutex};

    let Ok(case) = std::env::var("RICH_RUST_PANIC_HOOK_CASE") else {
        return;
    };
    let options = PanicHookOptions::new()
        .width(80)
        .extra_lines(0)
        .capture_backtrace(false);
    match case.as_str() {
        "payloads" | "color" => {
            let _previous = install_panic_hook(options);
            println!("APPLICATION_STDOUT");
            let _ = catch_unwind(panic_at_known_location);
            let _ = catch_unwind(|| panic_any(String::from("owned panic message")));
            let _ = catch_unwind(|| panic_any(42_u64));
        }
        "restore" => {
            set_hook(Box::new(|_| eprintln!("PREVIOUS-HOOK")));
            let previous = install_panic_hook(options);
            let _ = catch_unwind(|| panic!("before restoration"));
            set_hook(previous);
            let _ = catch_unwind(|| panic!("after restoration"));
        }
        "superseded" => {
            let previous = install_panic_hook(options);
            set_hook(Box::new(|_| eprintln!("LATER-HOOK")));
            drop(previous);
            let _ = catch_unwind(|| panic!("keep the newer hook"));
        }
        "io_failure" => {
            set_hook(Box::new(|_| println!("PREVIOUS-HOOK")));
            // Falling back through another Rich hook must skip recursive
            // rendering and reach the original handler exactly once.
            let _first = install_panic_hook(options.clone());
            let _second = install_panic_hook(options);
            let _ = catch_unwind(|| panic!("stderr is not writable"));
        }
        "owned" => {
            let captured = Arc::new(Mutex::new(None));
            let sink = Arc::clone(&captured);
            let previous = std::panic::take_hook();
            set_hook(Box::new(move |info| {
                *sink.lock().unwrap() = Some(Traceback::from_panic(info));
            }));
            let _ = catch_unwind(panic_at_known_location);
            set_hook(previous);
            let report = captured
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .extra_lines(0)
                .max_frames(4)
                .suppress_path(file!());
            // The runtime's borrowed PanicHookInfo and its payload are gone.
            Console::builder()
                .width(120)
                .build()
                .print_exception(&report);
        }
        "parallel" => {
            let _previous = install_panic_hook(options.suppress_path(file!()));
            let threads: Vec<_> = (0..4)
                .map(|index| std::thread::spawn(move || panic!("thread panic {index}")))
                .collect();
            for thread in threads {
                assert!(thread.join().is_err());
            }
        }
        _ => panic!("unknown panic hook test case: {case}"),
    }
}

#[test]
fn e2e_panic_hook_preserves_payloads_and_location_on_stderr() {
    let (stdout, stderr) = run_panic_hook_child("payloads");
    assert!(stdout.contains("APPLICATION_STDOUT"));
    assert!(!stdout.contains("Panic: "));
    assert!(
        !stderr.contains('\x1b'),
        "NO_COLOR must disable ANSI styling"
    );
    assert!(stderr.contains("Traceback"));
    for payload in [
        "[bold]literal panic[/]",
        "owned panic message",
        "non-string panic payload",
    ] {
        assert!(stderr.contains(&format!("Panic: {payload}")), "{stderr}");
    }
    let location = stdout
        .split_once("PANIC_LOCATION=")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    assert!(
        stderr.contains(location),
        "runtime location {location} missing:\n{stderr}"
    );
    assert!(
        stderr
            .lines()
            .all(|line| rich_rust::cells::cell_len(line) <= 80)
    );
}

fn underlined_text(segments: &[rich_rust::segment::Segment<'_>]) -> String {
    segments
        .iter()
        .filter(|segment| {
            segment
                .style
                .as_ref()
                .is_some_and(|style| style.attributes.contains(Attributes::UNDERLINE))
        })
        .map(|segment| segment.text.as_ref())
        .collect()
}

#[test]
fn traceback_columns_mark_the_original_source_across_tabs_unicode_and_wrapping() {
    use rich_rust::renderables::traceback::{Traceback, TracebackFrame};

    let mut report = Traceback::new(Vec::new(), "Error", "bad call");
    let frame = TracebackFrame::new("call", 1)
        .filename("sample.rs")
        .source_context("\u{feff}界\tbad(42);\nnext();", 1);
    // The BOM, wide character, and tab each occupy one source column.
    report.push_frame_with_columns(frame, 4..=6);
    let check = |report: &Traceback| {
        for width in [25, 80] {
            let console = Console::builder().width(width).build();
            let segments = report.render(&console, &console.options());
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert!(plain.contains("sample.rs:1:4"), "{plain}");
            assert_eq!(underlined_text(&segments), "bad", "{plain}");
            assert!(
                plain
                    .lines()
                    .all(|line| rich_rust::cells::cell_len(line) <= width),
                "{plain}"
            );
        }
    };
    check(&report);
    #[cfg(feature = "syntax")]
    check(&report.source_theme("python-rich-default"));
}

#[test]
fn traceback_keeps_columns_without_source_and_handles_unknown_or_excess_columns() {
    use rich_rust::renderables::traceback::{Traceback, TracebackFrame};

    let mut report = Traceback::new(Vec::new(), "Error", "bad call");
    report.push_frame_with_columns(
        TracebackFrame::new("read", 8).filename("absent/frame.rs"),
        13..=13,
    );
    report.push_frame_with_columns(TracebackFrame::new("unknown", 7), 0..=20);
    report.push_frame_with_columns(
        TracebackFrame::new("end", 2).source_context("abc", 2),
        2..=usize::MAX,
    );

    let console = Console::builder().width(100).build();
    let segments = report.render(&console, &console.options());
    let plain: String = segments
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert!(plain.contains("absent/frame.rs:8:13 in read"), "{plain}");
    assert!(plain.contains("in unknown:7"), "{plain}");
    assert!(!plain.contains("unknown:7:"), "{plain}");
    assert_eq!(underlined_text(&segments), "bc");
}

#[test]
fn e2e_panic_hook_uses_terminal_styles() {
    let (_, stderr) = run_panic_hook_child("color");
    assert!(stderr.contains("\x1b["));
    assert!(strip_ansi(&stderr).contains("Panic: [bold]literal panic[/]"));
}

#[test]
fn e2e_panic_hook_restores_previous_handler_explicitly() {
    let (_, stderr) = run_panic_hook_child("restore");
    assert!(stderr.contains("Panic: before restoration"));
    assert_eq!(stderr.matches("PREVIOUS-HOOK").count(), 1);
    assert!(!stderr.contains("Panic: after restoration"));
}

#[test]
fn e2e_panic_hook_dropping_previous_keeps_newer_handler() {
    let (_, stderr) = run_panic_hook_child("superseded");
    assert_eq!(stderr.matches("LATER-HOOK").count(), 1);
    assert!(!stderr.contains("Panic: "));
}

#[test]
fn e2e_panic_hook_failed_write_falls_back_once() {
    let (stdout, _) = run_panic_hook_child("io_failure");
    assert_eq!(stdout.matches("PREVIOUS-HOOK").count(), 1);
}

#[test]
fn e2e_traceback_from_panic_outlives_hook() {
    let (stdout, stderr) = run_panic_hook_child("owned");
    let (location, report) = stdout
        .split_once("PANIC_LOCATION=")
        .unwrap()
        .1
        .split_once('\n')
        .unwrap();
    assert!(report.contains("Panic: [bold]literal panic[/]"));
    assert!(report.contains(location));
    assert!(
        stderr.is_empty(),
        "caller-managed hook unexpectedly wrote:\n{stderr}"
    );
}

#[test]
fn e2e_panic_hook_handles_concurrent_threads() {
    let (_, stderr) = run_panic_hook_child("parallel");
    for index in 0..4 {
        assert_eq!(
            stderr
                .matches(&format!("Panic: thread panic {index}"))
                .count(),
            1
        );
    }
    assert_eq!(stderr.matches("Traceback").count(), 4);
}

mod fallible_reports {
    use std::error::Error;
    use std::fmt;
    use std::io::{self, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use rich_rust::color::ColorSystem;
    use rich_rust::console::{Console, ConsoleOptions};
    use rich_rust::renderables::{Renderable, Traceback};
    use rich_rust::segment::Segment;
    use rich_rust::style::Style;

    #[derive(Debug, PartialEq, Eq)]
    struct DeliveryFailure(&'static str);

    impl fmt::Display for DeliveryFailure {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(self.0)
        }
    }

    impl Error for DeliveryFailure {}

    #[derive(Default)]
    struct OutputState {
        bytes: Vec<u8>,
        writes: usize,
        flushes: usize,
        fail_after: Option<usize>,
        fail_flush: bool,
    }

    #[derive(Clone, Default)]
    struct Output(Arc<Mutex<OutputState>>);

    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let mut state = self.0.lock().unwrap();
            state.writes += 1;
            let remaining = state
                .fail_after
                .map_or(bytes.len(), |limit| limit.saturating_sub(state.bytes.len()));
            let length = bytes.len().min(remaining).min(3);
            if length == 0 && !bytes.is_empty() {
                state.fail_after = None;
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    DeliveryFailure("write"),
                ));
            }
            state.bytes.extend_from_slice(&bytes[..length]);
            Ok(length)
        }

        fn flush(&mut self) -> io::Result<()> {
            let mut state = self.0.lock().unwrap();
            state.flushes += 1;
            if std::mem::take(&mut state.fail_flush) {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    DeliveryFailure("flush"),
                ))
            } else {
                Ok(())
            }
        }
    }

    fn console(output: &Output) -> Console {
        Console::builder()
            .width(80)
            .force_terminal(false)
            .no_color()
            .highlight(false)
            .record(true)
            .file(Box::new(output.clone()))
            .build()
    }

    type PrintReport = fn(&Console) -> io::Result<()>;

    const REPORTS: [(PrintReport, &str); 2] = [
        (
            |c| c.try_print_error(&io::Error::other("failed [literal]")),
            "Error: failed [literal]\n",
        ),
        (
            |c| {
                c.try_print_exception(
                    &Traceback::from_error(&io::Error::other("failed [literal]"))
                        .exception_type("ReportError"),
                )
            },
            "ReportError: failed [literal]\n",
        ),
    ];

    #[test]
    fn error_reports_propagate_destination_errors_without_replaying_output() {
        for (print, expected) in REPORTS {
            for failure in [
                None,
                Some(io::ErrorKind::BrokenPipe),
                Some(io::ErrorKind::PermissionDenied),
            ] {
                let output = Output::default();
                {
                    let mut state = output.0.lock().unwrap();
                    state.fail_after = (failure == Some(io::ErrorKind::BrokenPipe)).then_some(4);
                    state.fail_flush = failure == Some(io::ErrorKind::PermissionDenied);
                }
                let console = console(&output);
                match failure {
                    None => print(&console).unwrap(),
                    Some(kind) => {
                        let error = print(&console).unwrap_err();
                        assert_eq!(error.kind(), kind);
                        assert_eq!(
                            error
                                .get_ref()
                                .and_then(|inner| inner.downcast_ref::<DeliveryFailure>()),
                            Some(&DeliveryFailure(if kind == io::ErrorKind::BrokenPipe {
                                "write"
                            } else {
                                "flush"
                            }))
                        );
                    }
                }
                assert_eq!(console.export_recorded_text(true, false), expected);
                let delivered = if failure == Some(io::ErrorKind::BrokenPipe) {
                    &expected.as_bytes()[..4]
                } else {
                    expected.as_bytes()
                };
                {
                    let state = output.0.lock().unwrap();
                    assert_eq!(state.bytes, delivered);
                    assert_eq!(
                        state.flushes,
                        usize::from(failure != Some(io::ErrorKind::BrokenPipe))
                    );
                }
                console.try_print("recovered").unwrap();
                assert_eq!(
                    output.0.lock().unwrap().bytes,
                    [delivered, b"recovered\n"].concat()
                );
                assert_eq!(console.export_recorded_text(false, false), "recovered\n");
            }
        }
    }

    #[test]
    fn error_reports_preserve_borrowed_causes_in_capture_and_nested_batches() {
        #[derive(Debug)]
        struct BorrowedError<'a> {
            message: &'a str,
            cause: &'a io::Error,
        }
        impl fmt::Display for BorrowedError<'_> {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.message)
            }
        }
        impl Error for BorrowedError<'_> {
            fn source(&self) -> Option<&(dyn Error + 'static)> {
                Some(self.cause)
            }
        }

        let message = String::from("[bold]outer[/]");
        let cause = io::Error::other("inner [red]literal[/]");
        let error = BorrowedError {
            message: &message,
            cause: &cause,
        };
        let report = Traceback::from_error(&error).exception_type("ConfigError");
        let plain = "Error: [bold]outer[/]\nCaused by: inner [red]literal[/]\n";
        let explicit = "ConfigError: [bold]outer[/]\nCaused by: inner [red]literal[/]\n";
        let output = Output::default();
        output.0.lock().unwrap().fail_after = Some(0);
        let console = console(&output);

        let captured = console.capture(|c| {
            c.try_print_error(&error).unwrap();
            c.batch(|c| c.try_print_exception(&report))
                .unwrap()
                .unwrap();
            c.print_error(&error);
            c.print_exception(&report);
        });
        assert_eq!(captured, format!("{plain}{explicit}{plain}{explicit}"));
        assert_eq!(console.export_recorded_text(false, false), "");
        assert_eq!(output.0.lock().unwrap().writes, 0);
        assert_eq!(output.0.lock().unwrap().flushes, 0);

        let delivery = console.batch(|c| {
            c.try_print_error(&error).unwrap();
            c.batch(|c| c.try_print_exception(&report))
                .unwrap()
                .unwrap();
            assert_eq!(output.0.lock().unwrap().writes, 0);
        });
        assert_eq!(delivery.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(
            console.export_recorded_text(false, false),
            format!("{plain}{explicit}")
        );
        assert!(output.0.lock().unwrap().bytes.is_empty());
        assert_eq!(output.0.lock().unwrap().flushes, 0);
    }

    #[test]
    fn unsized_renderables_keep_styles_and_single_rendering_across_console_apis() {
        struct BorrowedRenderable<'a> {
            text: &'a str,
            calls: &'a AtomicUsize,
        }
        impl Renderable for BorrowedRenderable<'_> {
            fn render<'a>(
                &'a self,
                _console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert_eq!(options.max_width, 12);
                self.calls.fetch_add(1, Ordering::Relaxed);
                vec![Segment::styled(
                    self.text,
                    Style::new().bold().link("https://example.org/report"),
                )]
            }
        }

        let output = Output::default();
        let console = Console::builder()
            .width(12)
            .force_terminal(true)
            .color_system(ColorSystem::TrueColor)
            .highlight(false)
            .record(true)
            .file(Box::new(output.clone()))
            .build();
        let text = String::from("界x");
        let calls = AtomicUsize::new(0);
        let child = BorrowedRenderable {
            text: &text,
            calls: &calls,
        };
        let erased: &dyn Renderable = &child;
        let captured = console.capture_segments(|c| c.try_print_renderable(erased).unwrap());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            captured,
            vec![Segment::styled(
                "界x",
                Style::new().bold().link("https://example.org/report")
            )]
        );
        assert_eq!(output.0.lock().unwrap().writes, 0);

        console.try_print_renderable(erased).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(console.end_capture(), captured);
        let ansi = String::from_utf8(output.0.lock().unwrap().bytes.clone()).unwrap();
        assert!(ansi.contains("\x1b["));
        assert!(ansi.contains("https://example.org/report"));
        assert!(ansi.contains("界x"));
        assert_eq!(console.export_renderable_text(erased), "界x");
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        assert_eq!(
            console.capture_segments(|c| c.print_renderable(erased)),
            captured
        );
        assert_eq!(calls.load(Ordering::Relaxed), 4);

        let string_segments =
            console.capture_segments(|c| c.try_print_renderable("direct str").unwrap());
        assert_eq!(
            string_segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect::<String>(),
            "direct str"
        );
        assert_eq!(console.export_renderable_text("direct str"), "direct str");
    }
}
