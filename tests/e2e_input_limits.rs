//! End-to-end tests for input length limiting in interactive prompts.
//!
//! These tests verify that:
//! 1. Normal input within limits works
//! 2. Input at exact limit works
//! 3. Input exceeding limit fails with proper error
//! 4. UTF-8 boundary cases are handled correctly
//! 5. All prompt types (Prompt, Select, Confirm) respect limits
//! 6. Error messages are clear and informative
//!
//! Run with: cargo test --test e2e_input_limits -- --nocapture

mod common;

use common::init_test_logging;
use rich_rust::interactive::{Confirm, PromptError, Select};
use rich_rust::prelude::*;
use std::io::Cursor;
use tracing::info;

/// Helper: create a console configured as interactive (terminal).
fn interactive_console() -> Console {
    Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build()
}

/// Helper: create a BufRead reader from a string.
fn input(s: &str) -> Cursor<Vec<u8>> {
    Cursor::new(s.as_bytes().to_vec())
}

/// Helper: create a BufRead reader from raw bytes.
fn input_bytes(bytes: Vec<u8>) -> Cursor<Vec<u8>> {
    Cursor::new(bytes)
}

/// Helper: create a separator line for logging.
fn separator() -> &'static str {
    "--------------------------------------------------"
}

// =============================================================================
// TEST SECTION 1: Basic Input Length Limits
// =============================================================================

/// Test: Input well under the limit is accepted.
#[test]
fn test_input_well_under_limit() {
    init_test_logging();
    info!("TEST: Input well under limit");
    info!("{}", separator());

    let console = interactive_console();
    let limit = 1024;
    let short_input = "hello\n"; // 6 bytes

    info!(
        input_len = short_input.len(),
        limit = limit,
        "Testing short input"
    );

    let prompt = Prompt::new("Name").max_length(limit);
    let mut reader = input(short_input);
    let result = prompt.ask_from(&console, &mut reader);

    assert!(result.is_ok(), "Short input should be accepted");
    assert_eq!(result.unwrap(), "hello");
    info!("Short input accepted correctly");
}

/// Test: Input exactly at the limit is accepted.
#[test]
fn test_input_exactly_at_limit() {
    init_test_logging();
    info!("TEST: Input exactly at limit");
    info!("{}", separator());

    let console = interactive_console();
    let limit = 6; // "ab\n" is 3 bytes, "hello\n" is 6 bytes
    let exact_input = "hello\n"; // exactly 6 bytes

    info!(
        input_len = exact_input.len(),
        limit = limit,
        "Testing exact-limit input"
    );

    let prompt = Prompt::new("Input").max_length(limit);
    let mut reader = input(exact_input);
    let result = prompt.ask_from(&console, &mut reader);

    assert!(result.is_ok(), "Exact-limit input should be accepted");
    assert_eq!(result.unwrap(), "hello");
    info!("[PASS] Exact-limit input accepted correctly");
}

/// Test: Input one byte over the limit is rejected.
#[test]
fn test_input_one_byte_over_limit() {
    init_test_logging();
    info!("TEST: Input one byte over limit");
    info!("{}", separator());

    let console = interactive_console();
    let limit = 5; // "hello\n" is 6 bytes, limit is 5
    let over_input = "hello\n";

    info!(
        input_len = over_input.len(),
        limit = limit,
        "Testing over-limit input"
    );

    let prompt = Prompt::new("Input").max_length(limit);
    let mut reader = input(over_input);
    let result = prompt.ask_from(&console, &mut reader);

    assert!(result.is_err(), "Over-limit input should be rejected");
    let err = result.unwrap_err();
    assert!(err.is_input_too_long());
    assert_eq!(err.input_limit(), Some(limit));
    info!("[PASS] Over-limit input rejected with InputTooLong error");
}

/// Test: Very long input is rejected without excessive memory allocation.
#[test]
fn test_very_long_input_rejected() {
    init_test_logging();
    info!("TEST: Very long input (simulate attack)");
    info!("{}", separator());

    let console = interactive_console();
    let limit = 1024;
    // Create 100KB of input (should fail fast, not allocate all of it)
    let long_input: String = "x".repeat(100_000) + "\n";

    info!(
        input_len = long_input.len(),
        limit = limit,
        "Testing very long input"
    );

    let prompt = Prompt::new("Input").max_length(limit);
    let mut reader = input(&long_input);
    let result = prompt.ask_from(&console, &mut reader);

    assert!(result.is_err(), "Very long input should be rejected");
    let err = result.unwrap_err();
    assert!(err.is_input_too_long());
    info!("[PASS] Very long input rejected (memory protected)");
}

// =============================================================================
// TEST SECTION 2: UTF-8 Boundary Cases
// =============================================================================

/// Test: Multi-byte UTF-8 characters within limit.
#[test]
fn test_utf8_multibyte_within_limit() {
    init_test_logging();
    info!("TEST: Multi-byte UTF-8 within limit");
    info!("{}", separator());

    let console = interactive_console();
    // "世界\n" = 3 + 3 + 1 = 7 bytes
    let utf8_input = "世界\n";
    let limit = 10;

    info!(
        input = utf8_input.trim(),
        byte_len = utf8_input.len(),
        char_count = utf8_input.chars().count(),
        limit = limit,
        "Testing UTF-8 input"
    );

    let prompt = Prompt::new("City").max_length(limit);
    let mut reader = input(utf8_input);
    let result = prompt.ask_from(&console, &mut reader);

    assert!(
        result.is_ok(),
        "UTF-8 input within limit should be accepted"
    );
    assert_eq!(result.unwrap(), "世界");
    info!("[PASS] Multi-byte UTF-8 accepted correctly");
}

/// Test: Multi-byte UTF-8 crossing limit fails cleanly.
#[test]
fn test_utf8_crossing_limit() {
    init_test_logging();
    info!("TEST: UTF-8 crossing byte limit");
    info!("{}", separator());

    let console = interactive_console();
    // "世界\n" = 7 bytes, limit at 6 cuts into a character
    let utf8_input = "世界\n";
    let limit = 6;

    info!(
        input = utf8_input.trim(),
        byte_len = utf8_input.len(),
        limit = limit,
        "Testing UTF-8 at byte boundary"
    );

    let prompt = Prompt::new("City").max_length(limit);
    let mut reader = input(utf8_input);
    let result = prompt.ask_from(&console, &mut reader);

    assert!(result.is_err(), "UTF-8 crossing limit should be rejected");
    let err = result.unwrap_err();
    assert!(err.is_input_too_long());
    info!("[PASS] UTF-8 boundary handled correctly - rejected before invalid split");
}

/// Test: Emoji input near limit.
#[test]
fn test_emoji_input_within_limit() {
    init_test_logging();
    info!("TEST: Emoji input near limit");
    info!("{}", separator());

    let console = interactive_console();
    // "👋🌍\n" = 4 + 4 + 1 = 9 bytes
    let emoji_input = "👋🌍\n";
    let limit = 10;

    info!(
        input = emoji_input.trim(),
        byte_len = emoji_input.len(),
        limit = limit,
        "Testing emoji input"
    );

    let prompt = Prompt::new("Greeting").max_length(limit);
    let mut reader = input(emoji_input);
    let result = prompt.ask_from(&console, &mut reader);

    assert!(result.is_ok(), "Emoji within limit should be accepted");
    assert_eq!(result.unwrap(), "👋🌍");
    info!("[PASS] Emoji input handled correctly");
}

/// Test: Mixed ASCII and UTF-8.
#[test]
fn test_mixed_ascii_utf8() {
    init_test_logging();
    info!("TEST: Mixed ASCII and UTF-8");
    info!("{}", separator());

    let console = interactive_console();
    // "Hi 世界!\n" = 2 + 1 + 6 + 1 + 1 = 11 bytes
    let mixed_input = "Hi 世界!\n";
    let limit = 15;

    info!(
        input = mixed_input.trim(),
        byte_len = mixed_input.len(),
        limit = limit,
        "Testing mixed encoding"
    );

    let prompt = Prompt::new("Message").max_length(limit);
    let mut reader = input(mixed_input);
    let result = prompt.ask_from(&console, &mut reader);

    assert!(
        result.is_ok(),
        "Mixed input within limit should be accepted"
    );
    assert_eq!(result.unwrap(), "Hi 世界!");
    info!("[PASS] Mixed ASCII/UTF-8 handled correctly");
}

/// Test: Invalid UTF-8 returns validation error.
#[test]
fn test_invalid_utf8_rejected() {
    init_test_logging();
    info!("TEST: Invalid UTF-8 handling");
    info!("{}", separator());

    let console = interactive_console();
    // Invalid UTF-8 sequence followed by newline
    let invalid_bytes = vec![0xff, 0xfe, b'\n'];
    let limit = 100;

    info!(
        byte_len = invalid_bytes.len(),
        limit = limit,
        "Testing invalid UTF-8 bytes"
    );

    let prompt = Prompt::new("Data").max_length(limit);
    let mut reader = input_bytes(invalid_bytes);
    let result = prompt.ask_from(&console, &mut reader);

    assert!(result.is_err(), "Invalid UTF-8 should be rejected");
    // Should be a Validation error, not InputTooLong
    let err = result.unwrap_err();
    assert!(
        !err.is_input_too_long(),
        "Invalid UTF-8 should not be InputTooLong error"
    );
    info!("[PASS] Invalid UTF-8 rejected with validation error");
}

// =============================================================================
// TEST SECTION 3: Select and Confirm Prompts
// =============================================================================

/// Test: Select prompt respects max_length.
#[test]
fn test_select_max_length_exceeded() {
    init_test_logging();
    info!("TEST: Select prompt max_length exceeded");
    info!("{}", separator());

    let console = interactive_console();
    let limit = 5;
    // Very long input for a selection
    let long_input = "this is way too long for a selection\n";

    info!(
        input_len = long_input.len(),
        limit = limit,
        "Testing Select with long input"
    );

    let select = Select::new("Choose")
        .choices(["Option A", "Option B", "Option C"])
        .max_length(limit);
    let mut reader = input(long_input);
    let result = select.ask_from(&console, &mut reader);

    assert!(result.is_err(), "Long Select input should be rejected");
    let err = result.unwrap_err();
    assert!(err.is_input_too_long());
    info!("[PASS] Select rejects oversized input");
}

/// Test: Select prompt accepts valid short input.
#[test]
fn test_select_max_length_valid() {
    init_test_logging();
    info!("TEST: Select prompt valid input");
    info!("{}", separator());

    let console = interactive_console();
    let limit = 100;
    let short_input = "1\n"; // Select option 1

    info!(
        input_len = short_input.len(),
        limit = limit,
        "Testing Select with short input"
    );

    let select = Select::new("Choose")
        .choices(["Option A", "Option B", "Option C"])
        .max_length(limit);
    let mut reader = input(short_input);
    let result = select.ask_from(&console, &mut reader);

    assert!(result.is_ok(), "Short Select input should be accepted");
    assert_eq!(result.unwrap(), "Option A"); // "1" selects first option
    info!("[PASS] Select accepts valid input");
}

/// Test: Confirm prompt respects max_length with absurd input.
#[test]
fn test_confirm_max_length_exceeded() {
    init_test_logging();
    info!("TEST: Confirm prompt max_length exceeded");
    info!("{}", separator());

    let console = interactive_console();
    let limit = 10;
    // Absurd input for a yes/no confirmation
    let absurd_input = "yesyesyesyesyesyes\n";

    info!(
        input_len = absurd_input.len(),
        limit = limit,
        "Testing Confirm with absurd input"
    );

    let confirm = Confirm::new("Continue?").max_length(limit);
    let mut reader = input(absurd_input);
    let result = confirm.ask_from(&console, &mut reader);

    assert!(result.is_err(), "Absurd Confirm input should be rejected");
    let err = result.unwrap_err();
    assert!(err.is_input_too_long());
    info!("[PASS] Confirm rejects absurd input");
}

/// Test: Confirm prompt accepts valid yes/no.
#[test]
fn test_confirm_max_length_valid() {
    init_test_logging();
    info!("TEST: Confirm prompt valid input");
    info!("{}", separator());

    let console = interactive_console();
    let limit = 100;

    for (inp, expected) in [
        ("y\n", true),
        ("n\n", false),
        ("yes\n", true),
        ("no\n", false),
    ] {
        info!(input = inp.trim(), expected = expected, "Testing Confirm");

        let confirm = Confirm::new("Continue?").max_length(limit);
        let mut reader = input(inp);
        let result = confirm.ask_from(&console, &mut reader);

        assert!(result.is_ok(), "Valid Confirm input should be accepted");
        assert_eq!(result.unwrap(), expected);
    }
    info!("[PASS] Confirm accepts valid yes/no inputs");
}

// =============================================================================
// TEST SECTION 4: Error Message Clarity
// =============================================================================

/// Test: InputTooLong error contains limit and received values.
#[test]
fn test_error_contains_both_values() {
    init_test_logging();
    info!("TEST: Error message contains limit and received");
    info!("{}", separator());

    let err = PromptError::InputTooLong {
        limit: 100,
        received: 250,
    };

    let msg = err.to_string();
    info!(error_message = %msg, "Checking error message content");

    assert!(msg.contains("100"), "Error should mention limit");
    assert!(msg.contains("250"), "Error should mention received bytes");
    assert!(
        msg.contains("limit") || msg.contains("bytes"),
        "Error should be descriptive"
    );
    info!("[PASS] Error message is clear and informative");
}

/// Test: Error helper methods work correctly.
#[test]
fn test_error_helper_methods() {
    init_test_logging();
    info!("TEST: Error helper methods");
    info!("{}", separator());

    // InputTooLong case
    let too_long = PromptError::InputTooLong {
        limit: 64,
        received: 128,
    };
    assert!(too_long.is_input_too_long());
    assert_eq!(too_long.input_limit(), Some(64));
    info!("[PASS] InputTooLong helpers work");

    // Other error types should return false/None
    let eof = PromptError::Eof;
    assert!(!eof.is_input_too_long());
    assert_eq!(eof.input_limit(), None);

    let not_interactive = PromptError::NotInteractive;
    assert!(!not_interactive.is_input_too_long());
    assert_eq!(not_interactive.input_limit(), None);

    info!("[PASS] Non-InputTooLong errors return correct values");
}

/// Test: Error is Debug-printable for logging.
#[test]
fn test_error_debug_format() {
    init_test_logging();
    info!("TEST: Error Debug format");
    info!("{}", separator());

    let err = PromptError::InputTooLong {
        limit: 512,
        received: 1024,
    };

    let debug_str = format!("{:?}", err);
    info!(debug_output = %debug_str, "Debug format output");

    assert!(
        debug_str.contains("InputTooLong"),
        "Debug should show variant name"
    );
    assert!(debug_str.contains("512"), "Debug should show limit");
    assert!(debug_str.contains("1024"), "Debug should show received");
    info!("[PASS] Error Debug format is useful for logging");
}

// =============================================================================
// TEST SECTION 5: Default Limit Behavior
// =============================================================================

/// Test: Prompt without explicit max_length uses default (64 KiB).
#[test]
fn test_default_limit_used() {
    init_test_logging();
    info!("TEST: Default limit behavior");
    info!("{}", separator());

    let console = interactive_console();
    // Input under 64 KiB should work with default limit
    let normal_input = "This is a normal sized input\n";

    info!(
        input_len = normal_input.len(),
        "Testing with default limit (64 KiB)"
    );

    let prompt = Prompt::new("Message"); // No explicit max_length
    let mut reader = input(normal_input);
    let result = prompt.ask_from(&console, &mut reader);

    assert!(
        result.is_ok(),
        "Normal input should work with default 64 KiB limit"
    );
    info!("[PASS] Default limit allows normal input");
}

// =============================================================================
// TEST SECTION 6: Edge Cases
// =============================================================================

/// Test: Empty input with allow_empty under limit.
#[test]
fn test_empty_input_with_limit() {
    init_test_logging();
    info!("TEST: Empty input with limit");
    info!("{}", separator());

    let console = interactive_console();
    let limit = 100;

    let prompt = Prompt::new("Optional").allow_empty(true).max_length(limit);
    let mut reader = input("\n");
    let result = prompt.ask_from(&console, &mut reader);

    assert!(result.is_ok(), "Empty input should be allowed");
    assert_eq!(result.unwrap(), "");
    info!("[PASS] Empty input works with limit");
}

/// Test: Input with only whitespace under limit.
#[test]
fn test_whitespace_input_with_limit() {
    init_test_logging();
    info!("TEST: Whitespace input with limit");
    info!("{}", separator());

    let console = interactive_console();
    let limit = 100;

    let prompt = Prompt::new("Input").allow_empty(true).max_length(limit);
    let mut reader = input("   \n");
    let result = prompt.ask_from(&console, &mut reader);

    assert!(result.is_ok(), "Whitespace input should be accepted");
    // Trailing whitespace is trimmed
    assert_eq!(result.unwrap(), "");
    info!("[PASS] Whitespace input handled correctly");
}

/// Test: Multiple lines (only first line read).
#[test]
fn test_multiline_input_first_line_only() {
    init_test_logging();
    info!("TEST: Multiline input reads first line only");
    info!("{}", separator());

    let console = interactive_console();
    let limit = 100;
    let multiline = "first\nsecond\nthird\n";

    let prompt = Prompt::new("Line").max_length(limit);
    let mut reader = input(multiline);
    let result = prompt.ask_from(&console, &mut reader);

    assert!(result.is_ok());
    assert_eq!(result.unwrap(), "first");
    info!("[PASS] Only first line is read");
}

/// A finite dashboard prefix must survive every flowing container without
/// turning a short child into a full-height box.
mod bounded_flow {
    use rich_rust::console::ConsoleOptions;
    use rich_rust::renderables::{
        Align, Columns, Group, Layout, Padding, Panel, Renderable, Screen, TableEntry, Tree,
        TreeNode, VerticalAlign, VerticalAlignMethod,
    };
    use rich_rust::{Console, Segment, Style, Text};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    type StyledRows = Vec<Vec<(char, Style)>>;

    fn rows(segments: Vec<Segment<'_>>) -> StyledRows {
        let mut rows = vec![Vec::new()];
        for segment in segments {
            if segment.is_control() {
                continue;
            }
            for character in segment.text.chars() {
                if character == '\n' {
                    rows.push(Vec::new());
                } else {
                    rows.last_mut()
                        .unwrap()
                        .push((character, segment.style.clone().unwrap_or_default()));
                }
            }
        }
        if rows.last().is_some_and(Vec::is_empty) {
            rows.pop();
        }
        rows
    }

    fn assert_prefix(renderable: &dyn Renderable, console: &Console, options: &ConsoleOptions) {
        let full = rows(renderable.render(console, options));
        for height in 0..=full.len().saturating_add(1) {
            let actual = rows(renderable.render(console, &options.update_height_limit(height)));
            assert_eq!(actual, full[..height.min(full.len())], "prefix {height}");
        }
    }

    struct Hidden;

    impl Renderable for Hidden {
        fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
            panic!("content below the visible prefix must not render");
        }
    }

    #[test]
    fn nested_group_columns_and_tree_forward_a_nonstretching_budget() {
        type SeenBudget = (Option<usize>, Option<usize>, usize);
        struct Probe(Mutex<Vec<SeenBudget>>);
        impl Renderable for Probe {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                self.0.lock().unwrap().push((
                    options.height,
                    options.height_limit,
                    options.render_height(),
                ));
                Renderable::render("one\ntwo\nthree\nfour", console, options)
            }
        }
        let probe = Probe(Mutex::new(Vec::new()));
        let tree = Tree::from_renderable(&probe).child(TreeNode::from_renderable(Hidden));
        let columns = Columns::from_renderables([tree]).column_count(1);
        let group = Group::new().push("heading").push(columns).push(Hidden);
        let console = Console::builder().width(12).height(5).markup(false).build();
        let output = rows(group.render(&console, &console.options().update_height(3)));
        assert_eq!(output.len(), 3);
        assert_eq!(*probe.0.lock().unwrap(), [(None, Some(2), 2)]);
        assert_eq!(
            group.render(&console, &console.options().update_height_limit(0)),
            []
        );
        assert_eq!(probe.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn structured_status_keeps_flow_budgets_and_exact_child_geometry() {
        use rich_rust::interactive::{Status, StatusContent, StatusOptions};
        use rich_rust::measure::{Measurement, RichMeasure};
        use rich_rust::renderables::Spinner;
        use std::sync::Arc;

        struct Report {
            calls: AtomicUsize,
            seen: Mutex<Vec<ConsoleOptions>>,
        }
        impl Renderable for Report {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                self.calls.fetch_add(1, Ordering::Relaxed);
                self.seen.lock().unwrap().push(options.clone());
                Renderable::render("one\n\nthree\nfour\nfive", console, options)
            }
        }
        impl RichMeasure for Report {
            fn rich_measure(&self, _: &Console, options: &ConsoleOptions) -> Measurement {
                assert_eq!(options.height, None);
                assert_eq!(options.height_limit, None);
                Measurement::exact(7).with_maximum(options.max_width)
            }
        }

        let console = Arc::new(
            Console::builder()
                .width(14)
                .height(10)
                .force_terminal(false)
                .file(Box::new(std::io::sink()))
                .build(),
        );
        let status = Status::with_options(
            &console,
            "initial",
            StatusOptions {
                spinner: Spinner::custom(vec!["*"]),
                ..StatusOptions::default()
            },
        )
        .unwrap();
        let report = Arc::new(Report {
            calls: AtomicUsize::new(0),
            seen: Mutex::new(Vec::new()),
        });
        status.update(StatusContent::measurable(Arc::clone(&report)));
        assert_eq!(
            status.render(&console, &console.options().update_height_limit(0)),
            []
        );
        assert_eq!(report.calls.load(Ordering::Relaxed), 0);
        let group = Group::new()
            .push("heading")
            .push(Columns::default().push_measurable(&status).column_count(1));
        assert_eq!(
            rows(group.render(&console, &console.options().update_height(3))).len(),
            3
        );
        assert_eq!(report.calls.load(Ordering::Relaxed), 1);
        let seen = report.seen.lock().unwrap().last().unwrap().clone();
        assert_eq!(seen.height, None);
        assert_eq!(seen.height_limit, Some(2));
        assert_eq!(seen.max_height, 10);
        assert_prefix(&group, &console, &console.options());

        status.update(StatusContent::renderable(
            Align::from_renderable(Text::new("last")).vertical(VerticalAlignMethod::Bottom),
        ));
        assert_prefix(
            &status,
            &console,
            &console.options().update_dimensions(14, 6),
        );
    }

    #[test]
    fn short_measured_and_unmeasured_panels_leave_room_for_siblings() {
        let console = Console::builder().width(18).height(20).build();
        let measured = Panel::default()
            .square()
            .padding(0)
            .expand(false)
            .with_measurable(Text::new("short"));
        let unmeasured = Panel::default()
            .square()
            .padding(0)
            .expand(false)
            .with_renderable(Text::new("short"));
        for panel in [measured, unmeasured] {
            let group = Group::new().push(panel).push("next");
            let output = rows(group.render(&console, &console.options().update_height(10)));
            assert_eq!(output.len(), 4);
            assert_eq!(
                output[3].iter().map(|(ch, _)| ch).collect::<String>(),
                "next"
            );
            assert_prefix(&group, &console, &console.options());
        }
    }

    #[test]
    fn blank_rows_at_a_clipped_boundary_survive_nested_containers() {
        let console = Console::builder().width(12).height(20).build();
        for source in ["a\n\nhidden", "\n\nhidden", "a\nb\n\n", "a\n\n", "a\n", ""] {
            let group = Group::new().push(Text::new(source));
            assert_prefix(&group, &console, &console.options());
            let columns = Columns::from_renderables([group]).column_count(1);
            assert_prefix(&columns, &console, &console.options());
            let panel = Panel::default()
                .square()
                .padding(0)
                .with_renderable(columns);
            assert_prefix(&panel, &console, &console.options());
        }
    }

    #[test]
    fn nested_frames_preserve_unicode_tabs_links_and_full_justification() {
        let console = Console::builder().width(26).height(30).build();
        let mut text = Text::new("界\talpha beta gamma delta\ne\u{301}🙂 second line\nlast");
        text.tab_size = 4;
        text.justify = rich_rust::text::JustifyMethod::Full;
        text.stylize(
            0,
            text.len(),
            Style::new().bold().link("https://example.com/flow"),
        );
        let content = Padding::from_measurable(text, (1, 1));
        let panel = Panel::default()
            .square()
            .padding(0)
            .with_measurable(content);
        let tree = Tree::with_label("heading").child(TreeNode::from_measurable(panel));
        let group = Group::new().push(Columns::from_renderables([tree]).column_count(1));
        assert_prefix(&group, &console, &console.options());

        // Exhausted guide width still gives each text label one empty row.
        // Wrapping hidden characters into more empty rows would hide siblings.
        let narrow = Console::builder().width(4).height(10).build();
        let tree = Tree::with_label("r")
            .child(TreeNode::new("alpha"))
            .child(TreeNode::new("beta"));
        assert_prefix(&tree, &narrow, &narrow.options());
    }

    #[test]
    fn table_prefix_keeps_middle_and_bottom_cells_at_their_natural_rows() {
        use rich_rust::renderables::{Column, Table};

        let console = Console::builder().width(22).height(30).build();
        for vertical in [VerticalAlign::Middle, VerticalAlign::Bottom] {
            let table = Table::grid()
                .padding(1, 0)
                .with_column(Column::default().width(8))
                .with_column(Column::default().width(8).vertical(vertical))
                .with_row_cells([
                    TableEntry::measurable(Text::new("one\ntwo\nthree\nfour\nfive")),
                    TableEntry::measurable(Text::styled(
                        "marker",
                        Style::new().link("https://example.com/cell"),
                    )),
                ]);
            let group = Group::new().push(table);
            assert_prefix(&group, &console, &console.options());
            let first = rows(group.render(&console, &console.options().update_height_limit(1)));
            assert!(!first[0].iter().any(|(_, style)| style.link.is_some()));
        }
    }

    #[test]
    fn allocated_layout_and_screen_prefixes_keep_alignment_and_skip_hidden_panes() {
        struct Counted<'a>(&'a AtomicUsize);
        impl Renderable for Counted<'_> {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Renderable::render("later", console, options)
            }
        }

        let console = Console::builder().width(12).height(8).build();
        for vertical in [VerticalAlignMethod::Middle, VerticalAlignMethod::Bottom] {
            let calls = std::sync::Arc::new(AtomicUsize::new(0));
            // Layout owns its children; retain a shared counter for the hidden pane.
            struct OwnedCounted(std::sync::Arc<AtomicUsize>);
            impl Renderable for OwnedCounted {
                fn render<'a>(
                    &'a self,
                    console: &Console,
                    options: &ConsoleOptions,
                ) -> Vec<Segment<'a>> {
                    Counted(&self.0)
                        .render(console, options)
                        .into_iter()
                        .map(Segment::into_owned)
                        .collect()
                }
            }
            let mut layout = Layout::new();
            layout.split_column(vec![
                Layout::from_renderable(
                    Align::from_renderable(Text::new("top")).vertical(vertical),
                )
                .size(4),
                Layout::from_renderable(OwnedCounted(std::sync::Arc::clone(&calls))),
            ]);
            let options = console.options().update_dimensions(12, 8);
            let full = rows(layout.render(&console, &options));
            calls.store(0, Ordering::Relaxed);
            let limited = options.update_height_limit(2);
            assert_eq!(rows(layout.render(&console, &limited)), full[..2]);
            assert_eq!(calls.load(Ordering::Relaxed), 0);
            {
                let group = Group::new().push("start").push(&layout);
                let full = rows(group.render(&console, &options));
                calls.store(0, Ordering::Relaxed);
                assert_eq!(
                    rows(group.render(&console, &options.update_height_limit(3))),
                    full[..3],
                );
                assert_eq!(calls.load(Ordering::Relaxed), 0);
            }
            let screen = Screen::new(layout);
            assert_eq!(rows(screen.render(&console, &limited)), full[..2]);
            assert_eq!(calls.load(Ordering::Relaxed), 0);
            let group = Group::new().push("start").push(screen);
            let full = rows(group.render(&console, &options));
            calls.store(0, Ordering::Relaxed);
            assert_eq!(
                rows(group.render(&console, &options.update_height_limit(3))),
                full[..3],
            );
            assert_eq!(calls.load(Ordering::Relaxed), 0);
        }
    }

    #[test]
    fn viewport_height_does_not_clip_scrolling_and_prefix_limits_do_not_fill() {
        let console = Console::builder().width(10).height(1).build();
        let mut options = console.options();
        options.max_height = 0;
        let tree = Tree::from_renderable(Text::new("one\ntwo\nthree"));
        let group = Group::new()
            .push(Columns::from_renderables([tree]).column_count(1))
            .push("last");
        assert_eq!(rows(group.render(&console, &options)).len(), 4);
        assert_eq!(options.render_height_limit(), None);
        assert_eq!(
            rows(group.render(&console, &options.update_height_limit(3))).len(),
            3
        );
        assert_eq!(group.render(&console, &options.update_height(3)), []);

        let options = console.options().update_dimensions(10, 8);
        let prefix = options.update_height_limit(2);
        assert_eq!(prefix.height, Some(8));
        assert_eq!(
            console
                .render_lines(&Text::new("x"), &prefix, None, false, false)
                .len(),
            2
        );
        let flowing = ConsoleOptions {
            height: None,
            ..prefix
        };
        assert_eq!(
            console
                .render_lines(&Text::new("x"), &flowing, None, false, false)
                .len(),
            1
        );
    }

    #[cfg(feature = "json")]
    #[test]
    fn json_prefix_survives_nested_flowing_containers() {
        use rich_rust::renderables::Json;

        let value = serde_json::json!({"values": (0..500).collect::<Vec<_>>()});
        let json = Json::from_data(&value).unwrap();
        let tree = Tree::from_renderable(json);
        let group = Group::new()
            .push("JSON")
            .push(Columns::from_renderables([tree]).column_count(1));
        let console = Console::builder().width(24).height(600).build();
        let full = rows(group.render(&console, &console.options()));
        let clipped = rows(group.render(&console, &console.options().update_height(4)));
        assert_eq!(clipped, full[..4]);
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn markdown_prefix_preserves_nested_blocks_and_inline_links() {
        use rich_rust::renderables::Markdown;

        let source = format!(
            "# Document\n\n{}",
            "> - [界 **item**](https://example.com/item)\n>   continuation\n\n".repeat(30)
        );
        let markdown = Markdown::new(&source);
        let group = Group::new()
            .push(Columns::from_renderables([Tree::from_renderable(markdown)]).column_count(1));
        let console = Console::builder().width(24).height(400).build();
        let full = rows(group.render(&console, &console.options()));
        let clipped = rows(group.render(&console, &console.options().update_height(7)));
        assert_eq!(clipped, full[..7]);
    }

    #[cfg(feature = "syntax")]
    #[test]
    fn syntax_with_an_extreme_tab_stop_is_bounded_inside_flow() {
        use rich_rust::renderables::Syntax;

        let syntax = Syntax::new("\tlet value = 1;\nhidden", "rust")
            .tab_size(usize::MAX)
            .word_wrap(Some(usize::MAX));
        let tree = Tree::from_renderable(syntax).child(TreeNode::from_renderable(Hidden));
        let group = Group::new()
            .push("code")
            .push(Columns::from_renderables([tree]).column_count(1));
        let console = Console::builder().width(12).height(10).build();
        let visible = rows(group.render(&console, &console.options().update_height(3)));
        assert_eq!(visible.len(), 3);
        assert!(visible[1..].iter().flatten().all(|(ch, _)| *ch == ' '));

        // ANSI themes leave blank code rows unpadded, so their terminators
        // must survive clipping before an enclosing frame splits the rows.
        let syntax = Syntax::new("a\n\nhidden", "rust").theme("ansi_dark");
        let group = Group::new().push(syntax);
        let panel = Panel::default().square().padding(0).with_renderable(group);
        assert_prefix(&panel, &console, &console.options());
    }
}
