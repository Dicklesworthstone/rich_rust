//! Integration tests for the logging infrastructure.
//!
//! Run with: RUST_LOG=debug cargo test --test logging_test -- --nocapture

mod common;

use common::{
    assertions::{
        assert_contains_logged, assert_eq_logged, assert_len_logged, assert_none_logged,
        assert_ok_logged, assert_some_logged, assert_true_logged,
    },
    init_test_logging, log_test_context, test_phase,
};

#[test]
fn test_logging_infrastructure_works() {
    init_test_logging();
    log_test_context(
        "test_logging_infrastructure_works",
        "Verifies tracing setup",
    );

    {
        let _setup = test_phase("setup");
        tracing::debug!("Setting up test");
    }

    {
        let _execute = test_phase("execute");
        tracing::info!("Executing test logic");
    }

    {
        let _verify = test_phase("verify");
        tracing::debug!("Verification complete");
    }
}

#[test]
fn test_logged_assertions_basic() {
    init_test_logging();
    log_test_context(
        "test_logged_assertions_basic",
        "Tests basic assertion logging",
    );

    assert_eq_logged("integer equality", 42, 42);
    assert_eq_logged("string equality", "hello", "hello");
    assert_true_logged("simple boolean", true);
}

#[test]
fn test_logged_assertions_result() {
    init_test_logging();
    log_test_context(
        "test_logged_assertions_result",
        "Tests Result assertion logging",
    );

    let ok_result: Result<i32, &str> = Ok(100);
    let value = assert_ok_logged("successful result", ok_result);
    assert_eq_logged("ok value", value, 100);
}

#[test]
fn test_logged_assertions_option() {
    init_test_logging();
    log_test_context(
        "test_logged_assertions_option",
        "Tests Option assertion logging",
    );

    let some_value: Option<&str> = Some("present");
    let value = assert_some_logged("some option", some_value);
    assert_eq_logged("some value", value, "present");

    let none_value: Option<i32> = None;
    assert_none_logged("none option", none_value);
}

#[test]
fn test_logged_assertions_collection() {
    init_test_logging();
    log_test_context(
        "test_logged_assertions_collection",
        "Tests collection assertion logging",
    );

    let vec = vec![1, 2, 3, 4, 5];
    assert_len_logged("vector length", &vec, 5);

    let s = "hello world";
    assert_contains_logged("substring check", s, "world");
}

#[test]
fn test_with_rich_rust_types() {
    init_test_logging();
    log_test_context(
        "test_with_rich_rust_types",
        "Tests logging with rich_rust library types",
    );

    // Test with color parsing from rich_rust
    use rich_rust::Color;

    {
        let _parse = test_phase("color_parsing");

        // Parse a named color
        let red_result = Color::parse("red");
        let red = assert_ok_logged("parse red", red_result);
        tracing::debug!(color = ?red, "Parsed red color");

        // Parse a hex color
        let hex_result = Color::parse("#00ff00");
        let green = assert_ok_logged("parse hex green", hex_result);
        tracing::debug!(color = ?green, "Parsed hex green color");
    }

    {
        let _style = test_phase("style_testing");

        use rich_rust::{Attributes, Style};

        let style = Style::parse("bold red").unwrap();
        tracing::debug!(style = ?style, "Created bold red style");

        // Verify the style has the expected attributes
        assert_true_logged("style is bold", style.attributes.contains(Attributes::BOLD));
    }
}

#[cfg(feature = "tracing")]
mod rich_tracing {
    use std::fmt;
    use std::sync::Arc;

    use log::LevelFilter;
    use rich_rust::highlighter::NullHighlighter;
    use rich_rust::{Attributes, Console, RichLogger, RichTracingLayer, Segment};
    use tracing_subscriber::prelude::*;

    fn capture_console() -> Arc<Console> {
        let console = Console::builder()
            .width(512)
            .force_terminal(false)
            .markup(false)
            .highlight(false)
            .file(Box::new(std::io::sink()))
            .build()
            .shared();
        console.begin_capture();
        console
    }

    fn layer(console: Arc<Console>, level: LevelFilter, markup: bool) -> RichTracingLayer {
        RichTracingLayer::with_logger(
            RichLogger::new(console)
                .level(level)
                .show_time(false)
                .show_level(false)
                .show_path(false)
                .markup(markup)
                .highlighter(NullHighlighter)
                .keywords(Vec::new()),
        )
    }

    fn capture(level: LevelFilter, markup: bool, run: impl FnOnce()) -> Vec<Segment<'static>> {
        let console = capture_console();
        let subscriber = tracing_subscriber::registry().with(layer(console.clone(), level, markup));
        tracing::subscriber::with_default(subscriber, run);
        console.end_capture()
    }

    fn plain(segments: &[Segment<'_>]) -> String {
        let rendered: String = segments
            .iter()
            .filter(|segment| !segment.is_control())
            .map(|segment| segment.text.as_ref())
            .collect();
        let mut output = String::new();
        for line in rendered.lines() {
            output.push_str(line.trim_end());
            output.push('\n');
        }
        output
    }

    fn bold_text(segments: &[Segment<'_>]) -> String {
        segments
            .iter()
            .filter(|segment| {
                segment
                    .style
                    .as_ref()
                    .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
            })
            .map(|segment| segment.text.as_ref())
            .collect()
    }

    #[test]
    fn nested_spans_include_initial_fields_from_root_to_leaf() {
        let segments = capture(LevelFilter::Trace, false, || {
            let request = tracing::info_span!(
                "http_request",
                method = "POST",
                path = "/api/deploy",
                request_id = 41_u64
            );
            let _request = request.enter();
            let phase = tracing::debug_span!("deploy_phase", stage = "rollout");
            let _phase = phase.enter();
            tracing::info!(replicas = 3_u64, healthy = true, "deployed");
        });

        assert_eq!(
            plain(&segments),
            "http_request{method=POST path=/api/deploy request_id=41}: \
             deploy_phase{stage=rollout}: deployed replicas=3 healthy=true\n"
        );
    }

    #[test]
    fn late_fields_replace_values_without_duplicates() {
        let segments = capture(LevelFilter::Trace, false, || {
            let request = tracing::info_span!(
                "request",
                attempts = 0_u64,
                message = "span data",
                user = tracing::field::Empty
            );
            request.record("user", "alice");
            request.record("attempts", 1_u64);
            request.record("attempts", 2_u64);
            request.in_scope(|| tracing::info!("done"));
        });

        assert_eq!(
            plain(&segments),
            "request{attempts=2 message=span data user=alice}: done\n"
        );
    }

    #[test]
    fn explicit_parents_override_the_current_span() {
        let segments = capture(LevelFilter::Trace, false, || {
            let root = tracing::info_span!("root", id = 1_u64);
            let saved = tracing::info_span!(parent: &root, "saved", id = 2_u64);
            let unrelated = tracing::info_span!("unrelated", id = 3_u64);
            unrelated.in_scope(|| {
                tracing::info!(parent: &saved, "explicit");
                tracing::info!(parent: None, "root event");
                tracing::info!("contextual");
                let detached = tracing::info_span!(parent: None, "detached", id = 4_u64);
                detached.in_scope(|| tracing::info!("detached context"));
            });
        });

        assert_eq!(
            plain(&segments),
            "root{id=1}: saved{id=2}: explicit\n\
             root event\n\
             unrelated{id=3}: contextual\n\
             detached{id=4}: detached context\n"
        );
    }

    #[test]
    fn cloned_spans_keep_fields_across_threads_without_context_leaks() {
        let console = capture_console();
        let subscriber =
            tracing_subscriber::registry().with(layer(console.clone(), LevelFilter::Trace, false));
        let dispatch = tracing::Dispatch::new(subscriber);
        tracing::dispatcher::with_default(&dispatch, || {
            let request =
                tracing::info_span!("request", id = 7_u64, worker = tracing::field::Empty);
            let worker_span = request.clone();
            let worker_dispatch = dispatch.clone();
            std::thread::spawn(move || {
                tracing::dispatcher::with_default(&worker_dispatch, || {
                    worker_span.record("worker", "io");
                    worker_span.in_scope(|| tracing::info!("worker event"));
                    tracing::info!("outside worker");
                });
            })
            .join()
            .expect("worker logging should succeed");
            tracing::info!(parent: &request, "parent event");
            tracing::info!("outside main");
        });

        assert_eq!(
            plain(&console.end_capture()),
            "request{id=7 worker=io}: worker event\n\
             outside worker\n\
             request{id=7 worker=io}: parent event\n\
             outside main\n"
        );
    }

    #[test]
    fn multiple_rich_layers_share_span_storage_safely() {
        let first = capture_console();
        let second = capture_console();
        let subscriber = tracing_subscriber::registry()
            .with(layer(first.clone(), LevelFilter::Trace, false))
            .with(layer(second.clone(), LevelFilter::Trace, false));
        tracing::subscriber::with_default(subscriber, || {
            let request = tracing::info_span!("request", id = 11_u64);
            request.record("id", 12_u64);
            request.in_scope(|| tracing::info!("shared"));
        });

        let expected = "request{id=12}: shared\n";
        assert_eq!(plain(&first.end_capture()), expected);
        assert_eq!(plain(&second.end_capture()), expected);
    }

    #[test]
    fn markup_applies_only_to_the_message_and_preserves_literal_fields() {
        let literal = r#"C:\[red]\quoted "text" 東京"#;
        let segments = capture(LevelFilter::Trace, true, || {
            let request = tracing::info_span!("request[green]", payload = literal);
            request.in_scope(|| {
                tracing::info!(
                    value = literal,
                    tag = "[red]literal[/]",
                    "[bold]formatted[/]"
                );
            });
        });

        assert_eq!(
            plain(&segments),
            format!(
                "request[green]{{payload={literal}}}: formatted \
                 value={literal} tag=[red]literal[/]\n"
            )
        );
        assert_eq!(bold_text(&segments), "formatted");
    }

    #[test]
    fn display_and_debug_values_keep_their_requested_format() {
        let quoted = "\"literal\"";
        let segments = capture(LevelFilter::Trace, false, || {
            let request = tracing::info_span!("request", display = %quoted, debug = ?quoted);
            request.in_scope(|| {
                tracing::info!(display = %quoted, debug = ?quoted, "\"message\"");
            });
        });

        assert_eq!(
            plain(&segments),
            format!(
                "request{{display={quoted} debug={quoted:?}}}: \"message\" \
                 display={quoted} debug={quoted:?}\n"
            )
        );
    }

    #[test]
    fn prepared_span_messages_use_theme_and_highlighter_once() {
        use rich_rust::highlighter::Highlighter;
        use rich_rust::{Text, Theme};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingHighlighter(Arc<AtomicUsize>);

        impl Highlighter for CountingHighlighter {
            fn highlight(&self, console: &Console, text: &mut Text) {
                self.0.fetch_add(1, Ordering::SeqCst);
                text.highlight_words(&["request"], &console.get_style("underline"), false);
            }
        }

        let console = capture_console();
        console.push_theme(
            Theme::from_style_definitions([("notice", "italic magenta")], true).unwrap(),
            true,
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let logger = RichLogger::new(console.clone())
            .show_time(false)
            .show_level(false)
            .show_path(false)
            .markup(true)
            .keywords(Vec::new())
            .highlighter(CountingHighlighter(Arc::clone(&calls)));
        let subscriber = tracing_subscriber::registry().with(RichTracingLayer::with_logger(logger));
        let literal = " \"C:\\[red]\"  ";
        tracing::subscriber::with_default(subscriber, || {
            let request = tracing::info_span!("request", value = literal);
            request.in_scope(|| {
                tracing::info!(value = literal, marker = "end", "[notice]styled[/]");
            });
        });

        let segments = console.end_capture();
        let raw: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        // A following marker keeps all meaningful field whitespace before
        // the table's padding, so this assertion compares the raw values.
        let expected = format!("request{{value={literal}}}: styled value={literal} marker=end");
        assert!(raw.starts_with(&expected), "{raw:?}");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let styled = segments
            .iter()
            .find(|segment| segment.text.contains("styled"))
            .and_then(|segment| segment.style.as_ref())
            .unwrap();
        assert!(styled.attributes.contains(Attributes::ITALIC));
        assert_eq!(styled.color, console.get_style("notice").color);
        assert!(segments.iter().any(|segment| {
            segment.text.contains("request")
                && segment
                    .style
                    .as_ref()
                    .is_some_and(|style| style.attributes.contains(Attributes::UNDERLINE))
        }));
    }

    #[test]
    fn filtering_events_keeps_lower_level_span_context() {
        struct UnexpectedFormat;

        impl fmt::Debug for UnexpectedFormat {
            fn fmt(&self, _formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                panic!("filtered events must not format fields");
            }
        }

        let segments = capture(LevelFilter::Info, false, || {
            let worker = tracing::debug_span!("worker", id = 7_u64);
            worker.in_scope(|| {
                tracing::debug!(value = ?UnexpectedFormat, "ignored");
                tracing::info!("visible");
            });
        });

        assert_eq!(plain(&segments), "worker{id=7}: visible\n");
    }

    #[test]
    fn field_only_events_and_plain_messages_keep_their_format() {
        let segments = capture(LevelFilter::Trace, false, || {
            tracing::info!(count = 2_u64, ready = true);
            tracing::info!("[bold]literal[/]");
            let phase = tracing::info_span!("phase");
            phase.in_scope(|| tracing::info!(bytes = 42_u64));
        });

        assert_eq!(
            plain(&segments),
            "count=2 ready=true\n[bold]literal[/]\nphase: bytes=42\n"
        );
    }

    #[test]
    fn span_context_preserves_level_path_and_keyword_formatting() {
        let console = capture_console();
        let logger = RichLogger::new(console.clone())
            .show_time(false)
            .enable_link_path(false)
            .highlighter(NullHighlighter)
            .keywords(vec!["GET".to_string()]);
        let subscriber = tracing_subscriber::registry().with(RichTracingLayer::with_logger(logger));
        tracing::subscriber::with_default(subscriber, || {
            let request = tracing::info_span!("request", id = 3_u64);
            request.in_scope(|| tracing::info!(status = 200_u64, "GET completed"));
        });

        let segments = console.end_capture();
        let output = plain(&segments);
        assert!(output.starts_with("INFO     request{id=3}: GET completed status=200 "));
        assert!(output.contains("logging_test.rs:"));
        assert!(output.ends_with('\n'));
        assert_eq!(bold_text(&segments), "GET");
    }
}
