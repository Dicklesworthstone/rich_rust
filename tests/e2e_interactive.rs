//! End-to-end tests for interactive prompts, select, confirm, pager, and status.
//!
//! Tests use simulated input via `BufRead` readers and non-terminal consoles
//! to verify prompt logic, validation, defaults, and error handling.

mod common;

use common::init_test_logging;
use rich_rust::interactive::{Choice, Confirm, FloatPrompt, IntPrompt, Select, TypedPrompt};
use rich_rust::prelude::*;
use std::io::{self, Cursor};
use std::sync::Arc;

/// Helper: create a console configured as interactive (terminal).
fn interactive_console() -> Console {
    Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build()
}

/// Helper: create a console configured as non-interactive (pipe/redirect).
fn non_interactive_console() -> Console {
    Console::builder()
        .width(80)
        .force_terminal(false)
        .markup(true)
        .build()
}

/// Helper: create a BufRead reader from a string.
fn input(s: &str) -> Cursor<Vec<u8>> {
    Cursor::new(s.as_bytes().to_vec())
}

fn finish_recording(console: &Console) -> String {
    console
        .end_capture()
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect()
}

#[test]
fn console_input_reads_one_literal_line_at_a_time_on_a_redirected_console() {
    let console = non_interactive_console();
    let mut stream = io::BufReader::with_capacity(1, input("  界\t \r\n\ntext\r\r\nend  "));
    let segments = console.capture_segments(|c| {
        assert_eq!(
            c.input_from("[bold]Value[/] > ", &mut stream).unwrap(),
            "  界\t "
        );
        let options = InputOptions {
            markup: Some(false),
            ..InputOptions::default()
        };
        assert_eq!(
            c.input_from_with_options("[label]", &mut stream, &options)
                .unwrap(),
            ""
        );
        assert_eq!(c.input_from("", &mut stream).unwrap(), "text\r");
        assert_eq!(c.input_from("", &mut stream).unwrap(), "end  ");
        assert!(matches!(
            c.input_from("", &mut stream),
            Err(PromptError::Eof)
        ));
    });
    let label: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert_eq!(label, "Value > [label]");
    assert!(segments.iter().any(|s| {
        s.text == "Value"
            && s.style
                .as_ref()
                .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
    }));
}

#[test]
fn console_input_counts_utf8_payload_bytes_and_rejects_unprotected_password_readers() {
    let console = non_interactive_console();
    let options = InputOptions {
        max_length: 3,
        ..InputOptions::default()
    };
    for line in ["界", "界\n", "界\r\n"] {
        assert_eq!(
            console
                .input_from_with_options("", &mut input(line), &options)
                .unwrap(),
            "界"
        );
    }
    for line in ["界!", "界!\r\n", "abcdefgh"] {
        let error = console
            .input_from_with_options("", &mut input(line), &options)
            .unwrap_err();
        assert_eq!(error.input_limit(), Some(3));
    }
    assert!(matches!(
        console.input_from("", &mut &b"\xff\n"[..]),
        Err(PromptError::Validation(_))
    ));
    let mut reader = input("secret\n");
    let options = InputOptions {
        password: true,
        ..options
    };
    let output = console.capture(|c| {
        assert!(matches!(
            c.input_from_with_options("password", &mut reader, &options),
            Err(PromptError::NotInteractive)
        ));
    });
    assert!(output.is_empty());
    assert_eq!(reader.position(), 0);
}

// =============================================================================
// Text Prompt: Basic Input
// =============================================================================

/// Test: Prompt accepts simple text input.
#[test]
fn test_prompt_basic_text_input() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Name");
    let mut reader = input("Alice\n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "Alice");
}

#[test]
fn stdin_prompts_release_input_before_validation_and_skip_it_for_defaults() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    const CHILD: &str = "RICH_RUST_TEST_NESTED_STDIN_PROMPTS";
    if std::env::var_os(CHILD).is_some() {
        // Bound a regression that recursively locks the nonreentrant stdin.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(10));
            std::process::exit(124);
        });
        let console = Arc::new(interactive_console());
        let followup = Arc::clone(&console);
        let count = IntPrompt::new("Count")
            .validate(move |&count| {
                assert_eq!(count, 42);
                let label = Prompt::new("Label")
                    .validate({
                        let console = Arc::clone(&followup);
                        move |_| {
                            assert!(Confirm::new("Keep?").ask(&console).unwrap());
                            Ok(())
                        }
                    })
                    .ask(&followup)
                    .unwrap();
                assert_eq!(label, "blue");
                Ok(())
            })
            .ask(&console)
            .unwrap();
        assert_eq!(count, 42);

        // No default lookup should need a lock or consume the sentinel line.
        let stdin = io::stdin();
        let mut locked = stdin.lock();
        let pipe = non_interactive_console();
        assert_eq!(
            Prompt::new("Name").default("Alex").ask(&pipe).unwrap(),
            "Alex"
        );
        assert_eq!(IntPrompt::new("Count").default(7).ask(&pipe).unwrap(), 7);
        assert_eq!(
            Select::new("Size")
                .choice("S")
                .default("s")
                .ask(&pipe)
                .unwrap(),
            "S"
        );
        assert!(Confirm::new("Ready?").default(true).ask(&pipe).unwrap());
        let mut sentinel = String::new();
        io::BufRead::read_line(&mut locked, &mut sentinel).unwrap();
        assert_eq!(sentinel, "untouched\n");
        drop(locked);
        assert_eq!(pipe.input("").unwrap(), "  from pipe  ");
        assert!(matches!(pipe.input(""), Err(PromptError::Eof)));
        return;
    }

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "stdin_prompts_release_input_before_validation_and_skip_it_for_defaults",
        ])
        .env(CHILD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"42\nblue\ny\nuntouched\n  from pipe  \r\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// Test: Prompt with default returns default on empty input.
#[test]
fn test_prompt_default_on_empty_input() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Name").default("Bob");
    let mut reader = input("\n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "Bob");
}

/// Test: Prompt returns user input even when default is set.
#[test]
fn test_prompt_user_input_overrides_default() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Name").default("Bob");
    let mut reader = input("Charlie\n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "Charlie");
}

/// Test: Prompt with allow_empty accepts empty input.
#[test]
fn test_prompt_allow_empty() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Optional").allow_empty(true);
    let mut reader = input("\n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "");
}

/// Test: Prompt strips trailing whitespace from input.
#[test]
fn test_prompt_trims_trailing_whitespace() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Input");
    let mut reader = input("hello   \n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "hello");
}

#[test]
fn test_prompt_validates_the_normalized_value_it_returns() {
    let console = interactive_console();
    let prompt = Prompt::new("Count").validate(|value| {
        value
            .parse::<u32>()
            .map(|_| ())
            .map_err(|_| "Enter a number".to_string())
    });
    let mut reader = input("42 \t\n");
    assert_eq!(prompt.ask_from(&console, &mut reader).unwrap(), "42");
}

#[test]
fn test_prompt_does_not_return_empty_after_trimming_required_input() {
    let console = interactive_console();
    let prompt = Prompt::new("Required");
    let mut reader = input(" \t\naccepted\n");
    assert_eq!(prompt.ask_from(&console, &mut reader).unwrap(), "accepted");
}

#[test]
fn test_prompt_validates_normalized_defaults_without_changing_default_selection() {
    let console = interactive_console();
    let prompt = Prompt::new("Count").default("42  ").validate(|value| {
        value
            .parse::<u32>()
            .map(|_| ())
            .map_err(|_| "Enter a number".to_string())
    });
    let mut reader = input("\n");
    assert_eq!(prompt.ask_from(&console, &mut reader).unwrap(), "42");
}

// =============================================================================
// Password Prompt: Injected Input
// =============================================================================

#[test]
fn test_password_reader_preserves_exact_whitespace_through_validation() {
    let console = interactive_console();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let validated = Arc::clone(&seen);
    let secret = "  界😀\t\u{2003}  ";
    let prompt = Prompt::new("Password")
        .password(true)
        .validate(move |value| {
            validated.lock().unwrap().push(value.to_string());
            if value == secret {
                Ok(())
            } else {
                Err("Try again".to_string())
            }
        });
    let mut reader = input(&format!("wrong\n{secret}\n"));
    console.begin_capture();
    assert_eq!(prompt.ask_from(&console, &mut reader).unwrap(), secret);
    let output: String = console
        .end_capture()
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(&*seen.lock().unwrap(), &["wrong", secret]);
    assert!(output.contains("Try again"));
    assert!(!output.contains(secret));
    assert!(!output.contains("wrong"));
}

#[test]
fn test_password_defaults_are_literal_and_hidden_from_prompt_and_debug() {
    let console = interactive_console();
    let secret = "  hidden-default-731\t ";
    let prompt = Prompt::new("Password")
        .password(true)
        .default(secret)
        .show_default(true);
    assert!(!format!("{prompt:?}").contains(secret));
    assert!(format!("{prompt:?}").contains("<redacted>"));

    console.begin_capture();
    let mut reader = input("\n");
    assert_eq!(prompt.ask_from(&console, &mut reader).unwrap(), secret);
    let output: String = console
        .end_capture()
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(output, "Password: ");

    let ordinary = prompt.password(false);
    assert!(format!("{ordinary:?}").contains("hidden-default-731"));
}

#[test]
fn test_password_reader_counts_utf8_bytes_without_line_terminators() {
    let console = interactive_console();
    let secret = "界😀";
    for terminator in ["\n", "\r\n", ""] {
        let prompt = Prompt::new("Password")
            .password(true)
            .max_length(secret.len());
        let mut reader = input(&format!("{secret}{terminator}"));
        assert_eq!(prompt.ask_from(&console, &mut reader).unwrap(), secret);

        let prompt = prompt.max_length(secret.len() - 1);
        let mut reader = input(&format!("{secret}{terminator}"));
        let error = prompt.ask_from(&console, &mut reader).unwrap_err();
        assert_eq!(error.input_limit(), Some(secret.len() - 1));
        assert!(matches!(
            error,
            rich_rust::interactive::PromptError::InputTooLong { received, .. }
                if received >= secret.len()
        ));
    }

    // The ordinary prompt's established newline-inclusive limit is unchanged.
    let mut reader = input("a\n");
    assert!(
        Prompt::new("Ordinary")
            .max_length(1)
            .ask_from(&console, &mut reader)
            .unwrap_err()
            .is_input_too_long()
    );
    let mut reader = input("a\r\n");
    assert_eq!(
        Prompt::new("Password")
            .password(true)
            .max_length(1)
            .ask_from(&console, &mut reader)
            .unwrap(),
        "a"
    );
}

#[test]
fn test_password_reader_removes_one_line_ending_only() {
    let console = interactive_console();
    let prompt = Prompt::new("Password").password(true);
    let mut reader = input("secret\r\r\n");
    assert_eq!(prompt.ask_from(&console, &mut reader).unwrap(), "secret\r");
    let mut reader = input("secret\r");
    assert_eq!(prompt.ask_from(&console, &mut reader).unwrap(), "secret\r");
}

#[test]
fn test_password_reader_accepts_whitespace_and_optional_empty_values() {
    let console = interactive_console();
    let prompt = Prompt::new("Password").password(true);
    let mut reader = input(" \t \n");
    assert_eq!(prompt.ask_from(&console, &mut reader).unwrap(), " \t ");
    let mut reader = input("\n");
    assert_eq!(
        prompt
            .allow_empty(true)
            .ask_from(&console, &mut reader)
            .unwrap(),
        ""
    );
}

#[test]
fn test_password_non_terminal_default_never_reads_or_prints_input() {
    let console = non_interactive_console();
    let prompt = Prompt::new("Password").password(true).default(" secret \t");
    let mut reader = input("unused input\n");
    console.begin_capture();
    assert_eq!(
        prompt.ask_from(&console, &mut reader).unwrap(),
        " secret \t"
    );
    assert_eq!(reader.position(), 0);
    assert!(console.end_capture().is_empty());
}

// =============================================================================
// Text Prompt: Validation
// =============================================================================

/// Test: Prompt with validator retries on invalid input.
#[test]
fn test_prompt_validation_retry() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Age").validate(|s: &str| {
        s.parse::<u32>()
            .map(|_| ())
            .map_err(|_| "Enter a number".to_string())
    });

    // First input is invalid "abc", second is valid "25"
    let mut reader = input("abc\n25\n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "25");
}

/// Test: Prompt validator accepts valid input on first try.
#[test]
fn test_prompt_validation_passes() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Email").validate(|s: &str| {
        if s.contains('@') {
            Ok(())
        } else {
            Err("Must contain @".to_string())
        }
    });
    let mut reader = input("user@example.com\n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "user@example.com");
}

// =============================================================================
// Text Prompt: Non-Interactive Mode
// =============================================================================

/// Test: Non-interactive console returns default without reading input.
#[test]
fn test_prompt_non_interactive_returns_default() {
    init_test_logging();

    let console = non_interactive_console();
    let prompt = Prompt::new("Name").default("DefaultUser");

    let result = prompt.ask(&console).unwrap();
    assert_eq!(result, "DefaultUser");
}

/// Test: Non-interactive console without default returns NotInteractive error.
#[test]
fn test_prompt_non_interactive_no_default_errors() {
    init_test_logging();

    let console = non_interactive_console();
    let prompt = Prompt::new("Name");

    let result = prompt.ask(&console);
    assert!(result.is_err());
    assert_eq!(
        result.unwrap_err().to_string(),
        "prompt requires an interactive console"
    );
}

// =============================================================================
// Text Prompt: EOF Handling
// =============================================================================

/// Test: Prompt returns Eof error when input stream is empty.
#[test]
fn test_prompt_eof_on_empty_stream() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Input");
    let mut reader = input(""); // empty = EOF

    let result = prompt.ask_from(&console, &mut reader);
    assert!(result.is_err());
    assert_eq!(result.unwrap_err().to_string(), "prompt input reached EOF");
}

// =============================================================================
// Text Prompt: Max Length
// =============================================================================

/// Test: Prompt with max_length rejects oversized input.
#[test]
fn test_prompt_max_length_exceeded() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Input").max_length(10);
    // Input exceeds 10 bytes
    let mut reader = input("This is way too long\n");

    let result = prompt.ask_from(&console, &mut reader);
    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(err.is_input_too_long());
    assert_eq!(err.input_limit(), Some(10));
}

/// Test: Prompt with max_length accepts input within limit.
#[test]
fn test_prompt_max_length_within_limit() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Input").max_length(100);
    let mut reader = input("Short\n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "Short");
}

// =============================================================================
// Integer Prompt (via Validation)
// =============================================================================

/// Test: Integer validation accepts valid integer input.
#[test]
fn test_integer_prompt_valid() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Count").validate(|s: &str| {
        s.parse::<i64>()
            .map(|_| ())
            .map_err(|_| "Enter a valid integer".to_string())
    });
    let mut reader = input("42\n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "42");
}

/// Test: Integer validation rejects non-numeric input, then accepts.
#[test]
fn test_integer_prompt_retry_then_valid() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Count").validate(|s: &str| {
        s.parse::<i64>()
            .map(|_| ())
            .map_err(|_| "Enter a valid integer".to_string())
    });
    let mut reader = input("abc\n3.14\n99\n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "99");
}

/// Test: Negative integer accepted by integer validator.
#[test]
fn test_integer_prompt_negative() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Temperature").validate(|s: &str| {
        s.parse::<i64>()
            .map(|_| ())
            .map_err(|_| "Enter a valid integer".to_string())
    });
    let mut reader = input("-10\n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "-10");
}

// =============================================================================
// Float Prompt (via Validation)
// =============================================================================

/// Test: Float validation accepts valid float input.
#[test]
fn test_float_prompt_valid() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Price").validate(|s: &str| {
        s.parse::<f64>()
            .map(|_| ())
            .map_err(|_| "Enter a valid number".to_string())
    });
    let mut reader = input("3.14\n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "3.14");
}

/// Test: Float validation rejects text, then accepts.
#[test]
fn test_float_prompt_retry() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Weight").validate(|s: &str| {
        s.parse::<f64>()
            .map(|_| ())
            .map_err(|_| "Enter a valid number".to_string())
    });
    let mut reader = input("heavy\n72.5\n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "72.5");
}

// =============================================================================
// Typed Prompts
// =============================================================================

#[test]
fn test_typed_integer_prompt_retries_invalid_and_overflowing_input() {
    let console = interactive_console();
    let prompt = IntPrompt::new("Count").default(7);
    let mut reader = input("not a number\n9223372036854775808\n-9223372036854775809\n  -42 \t\r\n");
    console.begin_capture();
    let value: i64 = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(value, -42);
    let output = finish_recording(&console);
    assert_eq!(output.matches("Please enter a valid value.").count(), 3);

    let mut reader = input("-1\n65536\n65535\n");
    let port: u16 = TypedPrompt::new("Port")
        .ask_from(&console, &mut reader)
        .unwrap();
    assert_eq!(port, u16::MAX);
}

#[test]
fn test_typed_float_prompt_handles_scientific_values_and_signed_zero() {
    let console = interactive_console();
    let prompt = FloatPrompt::new("Value");
    for (response, expected) in [
        (" +6.25e1 \n", 62.5_f64),
        ("-2.5E-2\r\n", -0.025),
        ("\u{2003}-0.0 \t\n", -0.0),
    ] {
        let mut reader = input(response);
        let value = prompt.ask_from(&console, &mut reader).unwrap();
        assert_eq!(value.to_bits(), expected.to_bits());
    }
    let mut reader = input("NaN\n");
    assert!(prompt.ask_from(&console, &mut reader).unwrap().is_nan());
    let mut reader = input("inf\n");
    assert_eq!(
        prompt.ask_from(&console, &mut reader).unwrap().to_bits(),
        f64::INFINITY.to_bits()
    );
}

#[test]
fn test_typed_float_validator_controls_finite_values_and_numeric_range() {
    let console = interactive_console();
    let prompt = FloatPrompt::new("Ratio").validate(|value| {
        if value.is_finite() && (0.0..=1.0).contains(value) {
            Ok(())
        } else {
            Err("Choose a finite ratio between zero and one.".to_string())
        }
    });
    let mut reader = input("NaN\ninf\n-0.5\n0.25\n");
    console.begin_capture();
    let value = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(value.to_bits(), 0.25_f64.to_bits());
    assert_eq!(
        finish_recording(&console)
            .matches("Choose a finite ratio between zero and one.")
            .count(),
        3
    );
}

#[test]
fn test_typed_prompt_parses_each_attempt_once_without_extra_trait_bounds() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static PARSE_CALLS: AtomicUsize = AtomicUsize::new(0);
    struct ParsedOnce {
        value: i64,
        attempt: usize,
    }
    struct ParseFailure;
    impl std::str::FromStr for ParsedOnce {
        type Err = ParseFailure;

        fn from_str(value: &str) -> Result<Self, Self::Err> {
            let attempt = PARSE_CALLS.fetch_add(1, Ordering::Relaxed) + 1;
            value
                .parse::<i64>()
                .map(|value| Self { value, attempt })
                .map_err(|_| ParseFailure)
        }
    }

    PARSE_CALLS.store(0, Ordering::Relaxed);
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let validated = Arc::clone(&seen);
    // ParsedOnce has no Clone, Debug, or Display implementation. Its parser
    // error has neither Debug nor Display, and is never formatted.
    let prompt = TypedPrompt::<ParsedOnce>::new("Count")
        .clone()
        .validate(move |value| {
            validated.lock().unwrap().push((value.attempt, value.value));
            if value.value >= 10 {
                Ok(())
            } else {
                Err("Choose at least ten.".to_string())
            }
        });
    let console = interactive_console();
    let mut reader = input("bad\n2\n42\n");
    let value = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!((value.attempt, value.value), (3, 42));
    assert_eq!(PARSE_CALLS.load(Ordering::Relaxed), 3);
    assert_eq!(&*seen.lock().unwrap(), &[(2, 2), (3, 42)]);
}

#[test]
fn test_typed_defaults_do_not_round_trip_through_display_and_stay_literal() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static PARSE_CALLS: AtomicUsize = AtomicUsize::new(0);
    #[derive(Clone)]
    struct OpaqueDefault(u32);
    impl std::fmt::Display for OpaqueDefault {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str(r"[red]opaque[/] :warning:\")
        }
    }
    impl std::str::FromStr for OpaqueDefault {
        type Err = ();

        fn from_str(_: &str) -> Result<Self, Self::Err> {
            PARSE_CALLS.fetch_add(1, Ordering::Relaxed);
            Err(())
        }
    }

    PARSE_CALLS.store(0, Ordering::Relaxed);
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let validated = Arc::clone(&seen);
    let prompt = TypedPrompt::new("[bold]Value[/]\\")
        .default(OpaqueDefault(42))
        .validate(move |value| {
            validated.lock().unwrap().push(value.0);
            Ok(())
        });
    for (terminal, markup) in [(true, true), (true, false), (false, true)] {
        let console = Console::builder()
            .force_terminal(terminal)
            .width(120)
            .file(Box::new(io::sink()))
            .build();
        let mut reader = input("\nunused\n");
        console.begin_capture();
        let value = prompt
            .clone()
            .markup(markup)
            .ask_from(&console, &mut reader)
            .unwrap();
        assert_eq!(value.0, 42);
        let output = finish_recording(&console);
        if terminal {
            let label = if markup {
                "Value\\"
            } else {
                "[bold]Value[/]\\"
            };
            assert_eq!(output, format!(r"{label} [[red]opaque[/] :warning:\]: "));
            assert_eq!(reader.position(), 1);
        } else {
            assert!(output.is_empty());
            assert_eq!(reader.position(), 0);
        }
    }
    assert_eq!(PARSE_CALLS.load(Ordering::Relaxed), 0);
    assert_eq!(&*seen.lock().unwrap(), &[42, 42, 42]);
}

#[test]
fn test_typed_prompt_validates_defaults_and_retries_rejected_values() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let validated = Arc::clone(&seen);
    let prompt = IntPrompt::new("Count").default(0).validate(move |value| {
        validated.lock().unwrap().push(*value);
        if (1..=10).contains(value) {
            Ok(())
        } else {
            Err("Choose one through ten.".to_string())
        }
    });
    let console = interactive_console();
    let mut reader = input("\n11\n5\n");
    console.begin_capture();
    assert_eq!(prompt.ask_from(&console, &mut reader).unwrap(), 5);
    assert_eq!(
        finish_recording(&console)
            .matches("Choose one through ten.")
            .count(),
        2
    );

    let console = non_interactive_console();
    let mut reader = input("unused\n");
    console.begin_capture();
    assert!(matches!(prompt.ask_from(&console, &mut reader),
            Err(PromptError::Validation(message)) if message == "Choose one through ten."));
    assert_eq!(reader.position(), 0);
    assert!(finish_recording(&console).is_empty());
    assert_eq!(&*seen.lock().unwrap(), &[0, 11, 5, 0]);
}

#[test]
fn test_typed_prompt_noninteractive_requires_a_default_without_io() {
    let console = non_interactive_console();
    let mut reader = input("42\n");
    console.begin_capture();
    assert!(matches!(
        IntPrompt::new("Count").ask_from(&console, &mut reader),
        Err(PromptError::NotInteractive)
    ));
    assert_eq!(reader.position(), 0);
    assert!(finish_recording(&console).is_empty());

    let value: i64 = IntPrompt::new("Count").default(-9).ask(&console).unwrap();
    assert_eq!(value, -9);
}

#[test]
fn test_typed_prompt_propagates_eof_and_io_failures() {
    struct ReadFailure;
    impl io::Read for ReadFailure {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "reader failed"))
        }
    }

    let console = interactive_console();
    let prompt = IntPrompt::new("Count").default(10);
    for response in ["", "invalid\n"] {
        let mut reader = input(response);
        assert!(matches!(
            prompt.ask_from(&console, &mut reader),
            Err(PromptError::Eof)
        ));
    }
    let mut reader = io::BufReader::new(ReadFailure);
    assert!(matches!(prompt.ask_from(&console, &mut reader),
            Err(PromptError::Io(error)) if error.kind() == io::ErrorKind::BrokenPipe));
}

#[test]
fn test_typed_prompt_keeps_bounded_utf8_reads_and_password_byte_limits() {
    let console = interactive_console();
    let prompt = IntPrompt::new("Count").max_length(3);
    let mut reader = input("12\n");
    assert_eq!(prompt.ask_from(&console, &mut reader).unwrap(), 12);
    let mut reader = input("123\n");
    assert!(matches!(
        prompt.ask_from(&console, &mut reader),
        Err(PromptError::InputTooLong {
            limit: 3,
            received: 4
        })
    ));
    let mut reader = input("\n");
    assert_eq!(
        IntPrompt::new("Count")
            .max_length(0)
            .default(42)
            .ask_from(&console, &mut reader)
            .unwrap(),
        42
    );

    let mut reader = input("界\n");
    assert_eq!(
        TypedPrompt::<String>::new("Text")
            .max_length(4)
            .ask_from(&console, &mut reader)
            .unwrap(),
        "界"
    );
    let mut reader = input("界\n");
    assert!(matches!(
        TypedPrompt::<String>::new("Text")
            .max_length(3)
            .ask_from(&console, &mut reader),
        Err(PromptError::InputTooLong { limit: 3, .. })
    ));
    let mut reader = input("界😀\r\n");
    assert_eq!(
        TypedPrompt::<String>::new("Secret")
            .password(true)
            .max_length(7)
            .ask_from(&console, &mut reader)
            .unwrap(),
        "界😀"
    );
    let mut reader = input("界😀\r\n");
    assert!(matches!(
        TypedPrompt::<String>::new("Secret")
            .password(true)
            .max_length(6)
            .ask_from(&console, &mut reader),
        Err(PromptError::InputTooLong { limit: 6, .. })
    ));
}

#[test]
fn test_typed_password_values_defaults_and_debug_keep_secrets_literal_and_hidden() {
    let default = "  typed-default-secret-731 \t";
    let entered = "  typed-entered-secret-731 \t\u{2003}  ";
    let entered_line = format!("{entered}\r\n");
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let validated = Arc::clone(&seen);
    let prompt = TypedPrompt::<String>::new("Password")
        .password(true)
        .default(default.to_string())
        .show_default(true)
        .validate(move |value| {
            validated.lock().unwrap().push(value.clone());
            Ok(())
        });
    let debug = format!("{prompt:?}");
    assert!(!debug.contains("typed-default-secret-731"));
    assert!(debug.contains("<redacted>"));

    for (terminal, response, expected) in [
        (true, "\n", default),
        (true, entered_line.as_str(), entered),
        (false, "unused\n", default),
    ] {
        let console = Console::builder().force_terminal(terminal).build();
        let mut reader = input(response);
        console.begin_capture();
        let value = prompt.ask_from(&console, &mut reader).unwrap();
        assert!(value == expected, "password whitespace changed");
        let output = finish_recording(&console);
        assert!(!output.contains("typed-default-secret-731"));
        assert!(!output.contains("typed-entered-secret-731"));
        if !terminal {
            assert!(output.is_empty());
            assert_eq!(reader.position(), 0);
        }
    }
    assert!(
        *seen.lock().unwrap() == [default, entered, default],
        "typed validator did not receive exact password values"
    );
}

#[test]
fn test_typed_password_parse_failures_never_display_input_or_parser_errors() {
    struct SecretNumber(u8);
    impl std::str::FromStr for SecretNumber {
        type Err = String;

        fn from_str(value: &str) -> Result<Self, Self::Err> {
            value
                .parse()
                .map(Self)
                .map_err(|_| format!("parser included secret: {value}"))
        }
    }

    let console = interactive_console();
    let prompt = TypedPrompt::<SecretNumber>::new("Secret").password(true);
    let mut reader = input("typed-invalid-secret-731\n 42 \n42\n");
    console.begin_capture();
    let value = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(value.0, 42);
    let output = finish_recording(&console);
    assert_eq!(output.matches("Please enter a valid value.").count(), 2);
    assert!(!output.contains("typed-invalid-secret-731"));
    assert!(!output.contains("parser included secret"));
    assert!(!output.contains("42"));
}

#[test]
fn test_prompt_noninteractive_defaults_are_normalized_and_validated_without_io() {
    for password in [false, true] {
        let expected = if password { "  value \t" } else { "  value" };
        let console = non_interactive_console();
        let prompt = Prompt::new("Value")
            .password(password)
            .default("  value \t")
            .validate(move |value| {
                if value == expected {
                    Ok(())
                } else {
                    Err("Unexpected normalization.".to_string())
                }
            });
        let mut reader = input("unused\n");
        console.begin_capture();
        assert_eq!(prompt.ask_from(&console, &mut reader).unwrap(), expected);
        assert_eq!(reader.position(), 0);
        assert!(finish_recording(&console).is_empty());
    }

    let console = non_interactive_console();
    let mut reader = input("unused\n");
    let prompt = Prompt::new("Count")
        .default("invalid")
        .validate(|_| Err("Invalid configured default.".to_string()));
    console.begin_capture();
    assert!(matches!(prompt.ask_from(&console, &mut reader),
            Err(PromptError::Validation(message)) if message == "Invalid configured default."));
    assert_eq!(reader.position(), 0);
    assert!(finish_recording(&console).is_empty());
}

#[test]
fn test_prompt_whitespace_does_not_bypass_required_input_when_default_exists() {
    let console = interactive_console();
    let prompt = Prompt::new("Required").default("fallback");
    let mut reader = input(" \t\naccepted\n");
    console.begin_capture();
    assert_eq!(prompt.ask_from(&console, &mut reader).unwrap(), "accepted");
    assert_eq!(
        finish_recording(&console)
            .matches("Input required.")
            .count(),
        1
    );
}

// =============================================================================
// Confirm Prompt
// =============================================================================

/// Test: Confirm accepts "y" as true.
#[test]
fn test_confirm_yes() {
    init_test_logging();

    let console = interactive_console();
    let confirm = Confirm::new("Proceed?");
    let mut reader = input("y\n");

    let result = confirm.ask_from(&console, &mut reader).unwrap();
    assert!(result);
}

/// Test: Confirm accepts "n" as false.
#[test]
fn test_confirm_no() {
    init_test_logging();

    let console = interactive_console();
    let confirm = Confirm::new("Proceed?");
    let mut reader = input("n\n");

    let result = confirm.ask_from(&console, &mut reader).unwrap();
    assert!(!result);
}

#[test]
fn test_confirm_prints_literal_choices_and_defaults_with_styled_labels() {
    for markup in [true, false] {
        for (default, choices, response, expected) in [
            (None, "[y/n]", "y\n", true),
            (Some(true), "[Y/n]", "\n", true),
            (Some(false), "[y/N]", "\n", false),
        ] {
            let console = Console::builder()
                .force_terminal(true)
                .no_color()
                .width(80)
                .file(Box::new(io::sink()))
                .build();
            let mut confirm = Confirm::new("[bold]Continue?[/]").markup(markup);
            if let Some(default) = default {
                confirm = confirm.default(default);
            }
            let mut reader = input(response);
            let printed = console.capture_segments(|console| {
                assert_eq!(confirm.ask_from(console, &mut reader).unwrap(), expected);
            });
            let output: String = printed
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            let label = if markup {
                "Continue?"
            } else {
                "[bold]Continue?[/]"
            };
            assert_eq!(output, format!("{label} {choices}: "));
            if markup {
                let label = printed
                    .iter()
                    .find(|segment| segment.text == "Continue?")
                    .unwrap();
                assert!(
                    label
                        .style
                        .as_ref()
                        .unwrap()
                        .attributes
                        .contains(Attributes::BOLD)
                );
            }
        }
    }
}

#[test]
fn test_confirm_retries_keep_choice_and_default_hints_visible() {
    let console = Console::builder()
        .force_terminal(true)
        .no_color()
        .width(80)
        .file(Box::new(io::sink()))
        .build();
    let mut reader = input("maybe\n\n");
    let printed = console.capture(|console| {
        assert!(
            !Confirm::new("Continue?")
                .default(false)
                .ask_from(console, &mut reader)
                .unwrap()
        );
    });
    assert_eq!(
        printed,
        "Continue? [y/N]: Please enter y or n.\nContinue? [y/N]: "
    );
}

/// Test: Confirm accepts "yes" (full word) as true.
#[test]
fn test_confirm_yes_full() {
    init_test_logging();

    let console = interactive_console();
    let confirm = Confirm::new("Continue?");
    let mut reader = input("yes\n");

    let result = confirm.ask_from(&console, &mut reader).unwrap();
    assert!(result);
}

/// Test: Confirm accepts "no" (full word) as false.
#[test]
fn test_confirm_no_full() {
    init_test_logging();

    let console = interactive_console();
    let confirm = Confirm::new("Continue?");
    let mut reader = input("no\n");

    let result = confirm.ask_from(&console, &mut reader).unwrap();
    assert!(!result);
}

/// Test: Confirm accepts "true" and "1" as true.
#[test]
fn test_confirm_true_and_one() {
    init_test_logging();

    let console = interactive_console();

    let confirm = Confirm::new("Q?");
    let mut reader = input("true\n");
    assert!(confirm.ask_from(&console, &mut reader).unwrap());

    let confirm = Confirm::new("Q?");
    let mut reader = input("1\n");
    assert!(confirm.ask_from(&console, &mut reader).unwrap());
}

/// Test: Confirm accepts "false" and "0" as false.
#[test]
fn test_confirm_false_and_zero() {
    init_test_logging();

    let console = interactive_console();

    let confirm = Confirm::new("Q?");
    let mut reader = input("false\n");
    assert!(!confirm.ask_from(&console, &mut reader).unwrap());

    let confirm = Confirm::new("Q?");
    let mut reader = input("0\n");
    assert!(!confirm.ask_from(&console, &mut reader).unwrap());
}

/// Test: Confirm with default returns default on empty input.
#[test]
fn test_confirm_default_on_empty() {
    init_test_logging();

    let console = interactive_console();
    let confirm = Confirm::new("Proceed?").default(true);
    let mut reader = input("\n");

    let result = confirm.ask_from(&console, &mut reader).unwrap();
    assert!(result);
}

/// Test: Confirm with default(false) returns false on empty input.
#[test]
fn test_confirm_default_false_on_empty() {
    init_test_logging();

    let console = interactive_console();
    let confirm = Confirm::new("Delete?").default(false);
    let mut reader = input("\n");

    let result = confirm.ask_from(&console, &mut reader).unwrap();
    assert!(!result);
}

/// Test: Confirm retries on invalid input, then accepts valid.
#[test]
fn test_confirm_invalid_then_valid() {
    init_test_logging();

    let console = interactive_console();
    let confirm = Confirm::new("Proceed?");
    let mut reader = input("maybe\ny\n");

    let result = confirm.ask_from(&console, &mut reader).unwrap();
    assert!(result);
}

/// Test: Confirm case-insensitive ("Y", "N").
#[test]
fn test_confirm_case_insensitive() {
    init_test_logging();

    let console = interactive_console();

    let confirm = Confirm::new("Q?");
    let mut reader = input("Y\n");
    assert!(confirm.ask_from(&console, &mut reader).unwrap());

    let confirm = Confirm::new("Q?");
    let mut reader = input("N\n");
    assert!(!confirm.ask_from(&console, &mut reader).unwrap());

    let confirm = Confirm::new("Q?");
    let mut reader = input("YES\n");
    assert!(confirm.ask_from(&console, &mut reader).unwrap());
}

/// Test: Confirm non-interactive returns default.
#[test]
fn test_confirm_non_interactive_returns_default() {
    init_test_logging();

    let console = non_interactive_console();
    let confirm = Confirm::new("Q?").default(true);

    let result = confirm.ask(&console).unwrap();
    assert!(result);
}

/// Test: Confirm non-interactive without default returns NotInteractive.
#[test]
fn test_confirm_non_interactive_no_default_errors() {
    init_test_logging();

    let console = non_interactive_console();
    let confirm = Confirm::new("Q?");

    let result = confirm.ask(&console);
    assert!(result.is_err());
}

// =============================================================================
// Select Prompt
// =============================================================================

/// Test: Select by exact text match.
#[test]
fn test_select_by_text() {
    init_test_logging();

    let console = interactive_console();
    let select = Select::new("Color").choices(["red", "green", "blue"]);
    let mut reader = input("green\n");

    let result = select.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "green");
}

/// Test: Select by number.
#[test]
fn test_select_by_number() {
    init_test_logging();

    let console = interactive_console();
    let select = Select::new("Fruit").choices(["apple", "banana", "cherry"]);
    let mut reader = input("2\n");

    let result = select.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "banana");
}

/// Test: Select uses default on empty input.
#[test]
fn test_select_default_on_empty() {
    init_test_logging();

    let console = interactive_console();
    let select = Select::new("Size")
        .choices(["small", "medium", "large"])
        .default("medium");
    let mut reader = input("\n");

    let result = select.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "medium");
}

#[test]
fn test_select_defaults_resolve_labels_and_case_to_canonical_values() {
    for terminal in [true, false] {
        for default in ["prod", "PROD", "Production", "pRoDuCtIoN"] {
            let console = Console::builder().force_terminal(terminal).build();
            let select = Select::new("Deploy")
                .choice(Choice::with_label("prod", "Production"))
                .choice(Choice::with_label("stage", "Staging"))
                .default(default)
                .markup(false);
            let mut reader = input("\n");
            console.begin_capture();

            assert_eq!(select.ask_from(&console, &mut reader).unwrap(), "prod");
            let output: String = console
                .end_capture()
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            if terminal {
                assert_eq!(
                    output,
                    "  1. Production (default)\n  2. Staging\nDeploy [Production]: "
                );
            } else {
                assert!(output.is_empty());
                assert_eq!(reader.position(), 0);
            }
        }
    }
}

#[test]
fn test_select_rejects_invalid_defaults_before_output_or_input() {
    for terminal in [true, false] {
        let console = Console::builder().force_terminal(terminal).build();
        let select = Select::new("Deploy")
            .choice(Choice::with_label("prod", "Production"))
            .default("typo")
            .show_default(false);
        let mut reader = input("\n1\n");
        console.begin_capture();

        let result = select.ask_from(&console, &mut reader);
        assert!(
            matches!(result, Err(PromptError::Validation(message)) if message == "Invalid default choice: typo")
        );
        assert_eq!(reader.position(), 0);
        assert!(console.end_capture().is_empty());
    }
}

#[test]
fn test_select_choice_labels_and_default_suffix_are_literal() {
    for markup in [true, false] {
        for display in ["red", r"[link=x]Prod[/] \[red] :warning:"] {
            let console = interactive_console();
            let select = Select::new("[bold]Deploy[/]")
                .choice(Choice::with_label("prod", display))
                .choice(Choice::new("[green]"))
                .default("PROD")
                .markup(markup);
            let mut reader = input("\n");
            console.begin_capture();

            assert_eq!(select.ask_from(&console, &mut reader).unwrap(), "prod");
            let captured = console.end_capture();
            let output: String = captured
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            let label = if markup { "Deploy" } else { "[bold]Deploy[/]" };
            assert_eq!(
                output,
                format!("  1. {display} (default)\n  2. [green]\n{label} [{display}]: ")
            );
            assert!(captured.iter().all(|segment| {
                segment
                    .style
                    .as_ref()
                    .is_none_or(|style| style.link.is_none())
            }));
        }
    }
}

/// Test: Select retries on invalid input.
#[test]
fn test_select_invalid_then_valid() {
    init_test_logging();

    let console = interactive_console();
    let select = Select::new("Color").choices(["red", "green", "blue"]);
    // "purple" is not a valid choice, "1" selects "red"
    let mut reader = input("purple\n1\n");

    let result = select.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "red");
}

/// Test: Select case-insensitive match.
#[test]
fn test_select_case_insensitive() {
    init_test_logging();

    let console = interactive_console();
    let select = Select::new("Pick").choices(["Red", "Green", "Blue"]);
    let mut reader = input("red\n");

    let result = select.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "Red");
}

/// Test: Select with no choices returns validation error.
#[test]
fn test_select_no_choices_error() {
    init_test_logging();

    let console = interactive_console();
    let select = Select::new("Pick");
    let mut reader = input("anything\n");

    let result = select.ask_from(&console, &mut reader);
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("No choices"));
}

/// Test: Select non-interactive returns default.
#[test]
fn test_select_non_interactive_returns_default() {
    init_test_logging();

    let console = non_interactive_console();
    let select = Select::new("Pick").choices(["a", "b", "c"]).default("b");

    let result = select.ask(&console).unwrap();
    assert_eq!(result, "b");
}

/// Test: Select non-interactive without default returns NotInteractive.
#[test]
fn test_select_non_interactive_no_default_errors() {
    init_test_logging();

    let console = non_interactive_console();
    let select = Select::new("Pick").choices(["a", "b", "c"]);

    let result = select.ask(&console);
    assert!(result.is_err());
}

/// Test: Select by boundary numbers (first and last).
#[test]
fn test_select_boundary_numbers() {
    init_test_logging();

    let console = interactive_console();
    let select = Select::new("Pick").choices(["first", "middle", "last"]);

    let mut reader = input("1\n");
    let result = select.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "first");

    let select = Select::new("Pick").choices(["first", "middle", "last"]);
    let mut reader = input("3\n");
    let result = select.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "last");
}

/// Test: Select with out-of-range number retries.
#[test]
fn test_select_out_of_range_number() {
    init_test_logging();

    let console = interactive_console();
    let select = Select::new("Pick").choices(["a", "b"]);
    // 5 is out of range, then "a" is valid
    let mut reader = input("5\na\n");

    let result = select.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "a");
}

// =============================================================================
// Pager
// =============================================================================

/// Test: Pager can be constructed with defaults.
#[test]
fn test_pager_default_construction() {
    init_test_logging();

    let pager = Pager::default();
    // Pager should exist; further behavior depends on terminal
    let _ = pager;
}

/// Test: Pager with custom command.
#[test]
fn test_pager_custom_command() {
    init_test_logging();

    let pager = Pager::default().command("less");
    let _ = pager;
}

/// Test: Pager with color toggle.
#[test]
fn test_pager_allow_color() {
    init_test_logging();

    let pager = Pager::default().allow_color(true);
    let _ = pager;

    let pager2 = Pager::default().allow_color(false);
    let _ = pager2;
}

#[cfg(unix)]
#[test]
fn pager_preserves_console_output_stream_in_pipelines() {
    use std::io::Write;
    use std::process::Command;

    const MODE: &str = "RICH_RUST_TEST_PAGER_OUTPUT_STREAM";
    if let Ok(mode) = std::env::var(MODE) {
        let console = Console::builder()
            .stderr(mode.starts_with("stderr"))
            .force_terminal(true)
            .no_color()
            .highlight(false)
            .width(40)
            .build();
        // Transform the input so success cannot be confused with fallback.
        let pager = Pager::new().command(if mode.ends_with("quit") {
            "true"
        } else if mode.ends_with("consumed_failure") {
            "grep -q missing"
        } else if mode.ends_with("failure") {
            "false"
        } else {
            "sed s/PAGER/PAGED/g"
        });
        let raw = if mode.ends_with("quit") {
            // A successful early dismissal must also succeed when the input
            // exceeds pipe capacity and the parent encounters BrokenPipe.
            "PAGER_RAW 界\t\n\n".repeat(65_536)
        } else {
            "PAGER_RAW 界\t\n\n".to_string()
        };
        io::stdout().write_all(b"DATA_BEGIN\n").unwrap();
        pager.show(&console, &raw).unwrap();
        pager
            .page(&console, |console| {
                console.print("[bold]PAGER_FORMATTED[/]");
                console.bell();
            })
            .unwrap();
        io::stdout().write_all(b"DATA_END\n").unwrap();
        return;
    }

    for mode in [
        "stdout",
        "stderr",
        "stdout_failure",
        "stderr_failure",
        "stdout_consumed_failure",
        "stderr_consumed_failure",
        "stdout_quit",
        "stderr_quit",
    ] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "pager_preserves_console_output_stream_in_pipelines",
                "--nocapture",
            ])
            .env(MODE, mode)
            .output()
            .unwrap();
        assert!(output.status.success(), "{mode}: {output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        let data = stdout
            .split_once("DATA_BEGIN\n")
            .unwrap()
            .1
            .split_once("DATA_END\n")
            .unwrap()
            .0;
        let prefix = if mode.ends_with("failure") {
            "PAGER"
        } else {
            "PAGED"
        };
        let expected = if mode.ends_with("quit") {
            String::new()
        } else {
            format!("{prefix}_RAW 界\t\n\n{prefix}_FORMATTED\n")
        };
        if mode.starts_with("stderr") {
            assert_eq!(data, "", "pager contaminated stdout in {mode}");
            assert_eq!(stderr, expected, "{mode}");
        } else {
            assert_eq!(data, expected, "{mode}");
            assert_eq!(stderr, "", "{mode}");
        }
    }
}

#[cfg(unix)]
#[test]
fn pager_custom_writer_preserves_documents_recording_and_explicit_color() {
    use rich_rust::color::ColorSystem;
    use std::io::Write;
    use std::sync::Mutex;

    struct Buffer(Arc<Mutex<Vec<u8>>>);

    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    for allow_color in [false, true] {
        let buffer = Arc::new(Mutex::new(Vec::new()));
        let console = Console::builder()
            .force_terminal(true)
            .color_system(ColorSystem::Standard)
            .highlight(true)
            .markup(true)
            .width(16)
            .file(Box::new(Buffer(Arc::clone(&buffer))))
            .build();
        // This command succeeds and transforms its input, so a child process
        // bypassing the custom writer cannot masquerade as a fallback.
        let pager = Pager::new()
            .command("sed s/PAGER/PAGED/g")
            .allow_color(allow_color);
        let raw = "[bold]PAGER_RAW 界 true 123[/]\t\r\n\nlast  ";
        console.begin_capture();
        pager.show(&console, raw).unwrap();
        pager
            .page(&console, |console| {
                console.print("[bold red link=https://example.test]PAGER_FORMATTED[/]");
                console.bell();
            })
            .unwrap();
        let recorded = console.end_capture();
        let recorded_plain: String = recorded.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(recorded_plain, format!("{raw}PAGER_FORMATTED\n"));
        assert!(recorded.iter().all(|segment| !segment.is_control()));
        let formatted_style = recorded
            .iter()
            .find(|segment| segment.text.contains("PAGER_FORMATTED"))
            .unwrap()
            .style
            .as_ref();
        if allow_color {
            let style = formatted_style.unwrap();
            assert_eq!(style.color, Some(Color::parse("red").unwrap()));
            assert!(style.attributes.contains(Attributes::BOLD));
            assert_eq!(style.link.as_deref(), Some("https://example.test"));
        } else {
            assert!(formatted_style.is_none());
        }
        let output = String::from_utf8(buffer.lock().unwrap().clone()).unwrap();
        let formatted = output.strip_prefix(raw).unwrap();
        assert_eq!(Text::from_ansi(formatted).plain(), "PAGER_FORMATTED");
        assert!(formatted.ends_with('\n'));
        assert_eq!(formatted.contains("\x1b["), allow_color);
        assert_eq!(formatted.contains("\x1b]8;"), allow_color);

        // An enclosing capture owns both raw and formatted pager output and
        // must not send another copy to either the custom sink or recording.
        console.begin_capture();
        let captured = console.capture(|console| {
            pager.show(console, "PAGER_CAPTURE\n").unwrap();
            pager
                .page(console, |console| console.print("[bold]PAGER_SCOPED[/]"))
                .unwrap();
        });
        assert_eq!(
            Text::from_ansi(&captured).plain(),
            "PAGER_CAPTURE\nPAGER_SCOPED"
        );
        assert_eq!(captured.contains("\x1b["), allow_color);
        assert!(console.end_capture().is_empty());
        assert_eq!(*buffer.lock().unwrap(), output.as_bytes());
    }
}

// =============================================================================
// Status Display
// =============================================================================

/// Test: Status can be created in non-interactive mode.
#[test]
fn test_status_non_interactive() {
    init_test_logging();

    let console = Arc::new(non_interactive_console());
    let status = Status::new(&console, "Loading...").unwrap();

    // Status should be created successfully
    status.update("Still loading...");
    drop(status);
}

/// Test: Status update changes message.
#[test]
fn test_status_update_message() {
    init_test_logging();

    let console = Arc::new(non_interactive_console());
    let status = Status::new(&console, "First message").unwrap();

    status.update("Second message");
    status.update("Third message");
    // No crash; update succeeds silently in non-interactive mode
    drop(status);
}

/// Test: Status can be dropped safely.
#[test]
fn test_status_drop_safety() {
    init_test_logging();

    let console = Arc::new(non_interactive_console());

    // Create and immediately drop
    {
        let status = Status::new(&console, "Temporary").unwrap();
        let _ = status;
    }
    // No panic or resource leak
}

mod status_runtime {
    use super::*;
    use rich_rust::interactive::StatusContent;
    use rich_rust::measure::RichMeasure;
    use rich_rust::renderables::Renderable;
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Barrier, Mutex, Weak, mpsc};
    use std::thread;
    use std::time::Duration;

    #[derive(Clone, Default)]
    struct Sink {
        bytes: Arc<Mutex<Vec<u8>>>,
        fail: Arc<AtomicBool>,
    }

    impl Sink {
        fn output(&self) -> String {
            String::from_utf8(self.bytes.lock().unwrap().clone()).unwrap()
        }

        fn clear(&self) {
            self.bytes.lock().unwrap().clear();
        }

        fn check(&self) -> io::Result<()> {
            if self.fail.load(Ordering::SeqCst) {
                Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "status sink failed",
                ))
            } else {
                Ok(())
            }
        }
    }

    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.check()?;
            self.bytes.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.check()
        }
    }

    fn options(frame: &'static str) -> StatusOptions {
        StatusOptions {
            spinner: Spinner::custom(vec![frame]).speed(0.0),
            live_options: LiveOptions {
                auto_refresh: false,
                transient: true,
                redirect_stdout: false,
                redirect_stderr: false,
                ..LiveOptions::default()
            },
        }
    }

    fn snapshot(status: &Status, console: &Console) -> Vec<Segment<'static>> {
        status
            .render(console, &console.options())
            .into_iter()
            .map(Segment::into_owned)
            .collect()
    }

    fn plain(segments: &[Segment<'_>]) -> String {
        segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect()
    }

    #[test]
    fn named_and_runtime_owned_spinners_work_across_status_updates() {
        let sink = Sink::default();
        let console = Arc::new(
            Console::builder()
                .force_terminal(false)
                .width(30)
                .theme(
                    Theme::from_style_definitions([("status.spinner", "bold cyan")], true).unwrap(),
                )
                .file(Box::new(sink.clone()))
                .build(),
        );
        let status = Arc::new(
            Status::with_options(
                &console,
                "Loading",
                StatusOptions {
                    spinner: Spinner::named("earth").unwrap().speed(0.0),
                    ..options("unused")
                },
            )
            .unwrap(),
        );
        let rendered = snapshot(&status, &console);
        assert_eq!(plain(&rendered), "🌍  Loading");
        assert_eq!(rendered[0].style, Some(console.get_style("status.spinner")));

        let worker_status = Arc::clone(&status);
        thread::spawn(move || {
            let configured_frames = ["👩‍💻 ", "done"];
            let mut spinner =
                Spinner::custom_owned(configured_frames.into_iter().map(str::to_owned).collect())
                    .speed(0.0);
            assert_eq!(spinner.next_frame(), "👩‍💻 ");
            worker_status.update_with_spinner("Uploaded", spinner);
        })
        .join()
        .unwrap();
        let rendered = snapshot(&status, &console);
        assert_eq!(plain(&rendered), "done Uploaded");
        assert_eq!(rendered[0].style, Some(console.get_style("status.spinner")));
        // Inline text can wrap at the separator, so its minimum is the eight
        // cells in "Uploaded". Maximum width reserves the widest frame: the
        // library's scalar-width policy gives "👩‍💻 " five cells, then one
        // separator and the eight-cell message, even while "done" is visible.
        assert_eq!(
            status.rich_measure(&console, &console.options()),
            Measurement::new(8, 14)
        );

        status.stop().unwrap();
        assert_eq!(sink.output(), "Loading\n");
        assert_eq!(
            plain(&rendered),
            "done Uploaded",
            "saved output owns its frame"
        );
    }

    #[test]
    fn messages_preserve_styles_links_and_active_spinner_theme() {
        let sink = Sink::default();
        let console = Arc::new(
            Console::builder()
                .force_terminal(false)
                .width(40)
                .theme(
                    Theme::from_style_definitions([("status.spinner", "underline yellow")], true)
                        .unwrap(),
                )
                .file(Box::new(sink.clone()))
                .build(),
        );
        let message_style = Style::new().bold().link("https://example.test/status");
        let status = Status::with_options(
            &console,
            Text::styled("Loading 界", message_style.clone()),
            options("A"),
        )
        .unwrap();
        assert!(status.is_started());
        assert!(Arc::ptr_eq(status.console(), &console));
        assert_eq!(sink.output(), "Loading 界\n");

        let rendered = snapshot(&status, &console);
        assert_eq!(plain(&rendered), "A Loading 界");
        assert_eq!(rendered[0].style, Some(console.get_style("status.spinner")));
        assert_eq!(
            rendered
                .iter()
                .find(|segment| segment.text == "Loading 界")
                .unwrap()
                .style,
            Some(message_style.clone())
        );
        {
            let _theme = console.use_theme(
                Theme::from_style_definitions([("status.spinner", "magenta")], true).unwrap(),
                true,
            );
            assert_eq!(
                snapshot(&status, &console)[0].style,
                Some(Style::parse("magenta").unwrap())
            );
        }
        assert_eq!(
            snapshot(&status, &console)[0].style,
            Some(Style::parse("underline yellow").unwrap())
        );

        status.set_spinner(Spinner::custom(vec!["B"]).style(Style::new()));
        let rendered = snapshot(&status, &console);
        assert_eq!(plain(&rendered), "B Loading 界");
        assert_eq!(rendered[0].style.clone().unwrap_or_default(), Style::new());
        assert_eq!(
            rendered
                .iter()
                .find(|segment| segment.text == "Loading 界")
                .unwrap()
                .style,
            Some(message_style)
        );

        status.update("[bold]literal[/]");
        assert_eq!(plain(&snapshot(&status, &console)), "B [bold]literal[/]");
        status.update_with_spinner(
            Text::styled("Finished", Style::parse("bold blue").unwrap()),
            Spinner::custom(vec!["✓"]).style(Style::parse("green").unwrap()),
        );
        let rendered = snapshot(&status, &console);
        assert_eq!(plain(&rendered), "✓ Finished");
        assert_eq!(rendered[0].style, Some(Style::parse("green").unwrap()));
        assert_eq!(
            rendered.last().unwrap().style,
            Some(Style::parse("bold blue").unwrap())
        );
        status.update("");
        assert_eq!(plain(&snapshot(&status, &console)), "✓");
        assert_eq!(
            sink.output(),
            "Loading 界\n",
            "updates must not print in fallback mode"
        );
    }

    #[test]
    fn structured_status_reserves_spinner_width_and_preserves_multiline_styles() {
        let sink = Sink::default();
        let console = Arc::new(
            Console::builder()
                .force_terminal(false)
                .width(20)
                .theme(Theme::from_style_definitions([("status.spinner", "red")], true).unwrap())
                .file(Box::new(sink.clone()))
                .build(),
        );
        let status = Status::with_options(&console, "initial", options(".")).unwrap();
        let message_style = Style::new().bold().link("https://example.test/report");
        let mut spinner = Spinner::custom(vec![".", "界"]).speed(0.0);
        status.update_with_spinner(
            StatusContent::measurable(Text::styled("One\nTwo", message_style.clone())),
            spinner.clone(),
        );
        let rendered = snapshot(&status, &console);
        assert_eq!(plain(&rendered), ".  One\n   Two\n");
        assert_eq!(rendered[0].style, Some(Style::parse("red").unwrap()));
        for word in ["One", "Two"] {
            assert_eq!(
                rendered
                    .iter()
                    .find(|segment| segment.text == word)
                    .unwrap()
                    .style,
                Some(message_style.clone())
            );
        }
        assert_eq!(
            status.rich_measure(&console, &console.options()),
            Measurement::exact(6)
        );
        spinner.next_frame();
        status.set_spinner(spinner);
        assert_eq!(plain(&snapshot(&status, &console)), "界 One\n   Two\n");
        assert_eq!(
            status.rich_measure(&console, &console.options()),
            Measurement::exact(6)
        );

        // Text retains its established inline continuation behavior, while its
        // measurement reserves every possible frame's width.
        status.update("alpha beta");
        assert_eq!(
            status.rich_measure(&console, &console.options()),
            Measurement::new(5, 13)
        );
        assert_eq!(plain(&snapshot(&status, &console)), "界 alpha beta");
        assert_eq!(sink.output(), "initial\n");
    }

    #[test]
    fn structured_status_measures_without_rendering_and_forwards_the_viewport() {
        struct Report {
            renders: AtomicUsize,
            measures: AtomicUsize,
            options: Mutex<Vec<ConsoleOptions>>,
        }
        impl Renderable for Report {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                self.renders.fetch_add(1, Ordering::SeqCst);
                self.options.lock().unwrap().push(options.clone());
                let text = Text::styled("abcdefg\nhijklmn\nlast", console.get_style("report.body"));
                Renderable::render(&text, console, options)
                    .into_iter()
                    .map(Segment::into_owned)
                    .collect()
            }
        }
        impl RichMeasure for Report {
            fn rich_measure(&self, _console: &Console, options: &ConsoleOptions) -> Measurement {
                self.measures.fetch_add(1, Ordering::SeqCst);
                assert_eq!(options.min_width, 0);
                assert_eq!(options.size.width, options.max_width);
                assert!(options.height.is_none());
                Measurement::new(3, 7).with_maximum(options.max_width)
            }
        }

        let sink = Sink::default();
        let console = Arc::new(
            Console::builder()
                .force_terminal(false)
                .width(30)
                .theme(Theme::from_style_definitions([("report.body", "cyan")], true).unwrap())
                .file(Box::new(sink))
                .build(),
        );
        let report = Arc::new(Report {
            renders: AtomicUsize::new(0),
            measures: AtomicUsize::new(0),
            options: Mutex::new(Vec::new()),
        });
        let status = Status::with_options(&console, "initial", options("界")).unwrap();
        status.update(StatusContent::measurable(Arc::clone(&report)));
        assert_eq!(
            status.rich_measure(&console, &console.options()),
            Measurement::new(6, 10)
        );
        assert_eq!(report.measures.load(Ordering::SeqCst), 1);
        assert_eq!(report.renders.load(Ordering::SeqCst), 0);

        let mut viewport = console.options().update_height(2);
        viewport.max_height = 1;
        viewport.markup = Some(false);
        viewport.highlight = Some(false);
        let rendered = status.render(&console, &viewport);
        assert_eq!(plain(&rendered).lines().collect::<Vec<_>>(), ["界 abcdefg"]);
        assert!(rendered.iter().any(|segment| segment.text == "abcdefg"
            && segment.style == Some(Style::parse("cyan").unwrap())));
        let observed = report.options.lock().unwrap().last().unwrap().clone();
        assert_eq!(
            (observed.min_width, observed.max_width, observed.size.width),
            (7, 7, 7)
        );
        assert_eq!((observed.height, observed.max_height), (Some(1), 1));
        assert_eq!(observed.markup, Some(false));
        assert_eq!(observed.highlight, Some(false));

        let panel = Panel::default()
            .expand(false)
            .padding(0)
            .with_measurable(&status);
        let before = report.renders.load(Ordering::SeqCst);
        let rendered = Renderable::render(&panel, &console, &console.options());
        assert_eq!(report.renders.load(Ordering::SeqCst), before + 1);
        assert_eq!(
            plain(&rendered)
                .lines()
                .map(rich_rust::cells::cell_len)
                .max(),
            Some(12)
        );

        // Passing an unmeasured child deliberately reserves the remaining width
        // and never invokes an accidentally available measurement implementation.
        status.update(StatusContent::renderable(Arc::clone(&report)));
        let before_measures = report.measures.load(Ordering::SeqCst);
        assert_eq!(
            status.rich_measure(&console, &console.options()).maximum,
            30
        );
        assert_eq!(report.measures.load(Ordering::SeqCst), before_measures);
        let _ = status.render(&console, &viewport);
        assert_eq!(report.options.lock().unwrap().last().unwrap().max_width, 27);

        let before_renders = report.renders.load(Ordering::SeqCst);
        for width in 0..=3 {
            let narrow = viewport.update_width(width);
            let rendered = status.render(&console, &narrow);
            assert!(
                plain(&rendered)
                    .lines()
                    .all(|line| rich_rust::cells::cell_len(line) <= width)
            );
        }
        assert!(
            status
                .render(&console, &viewport.update_height(0))
                .is_empty()
        );
        assert_eq!(report.renders.load(Ordering::SeqCst), before_renders);

        let other = Console::builder()
            .force_terminal(false)
            .theme(Theme::from_style_definitions([("report.body", "yellow")], true).unwrap())
            .build();
        let rendered = status.render(&other, &viewport);
        assert!(rendered.iter().any(|segment| segment.text == "abcdefg"
            && segment.style == Some(Style::parse("yellow").unwrap())));
    }

    #[test]
    fn structured_status_can_show_shared_dashboards_tables_and_progress() {
        let console = Arc::new(
            Console::builder()
                .force_terminal(false)
                .width(24)
                .file(Box::new(Sink::default()))
                .build(),
        );
        let status = Status::with_options(&console, "initial", options("+")).unwrap();
        let dashboard = Layout::from_renderable(Text::styled("waiting", Style::new().bold()))
            .name("body")
            .shared();
        status.update(StatusContent::measurable(dashboard.clone()));
        let viewport = console.options().update_height(2);
        assert!(plain(&status.render(&console, &viewport)).contains("waiting"));
        dashboard
            .update("body", Text::new("download complete"))
            .unwrap();
        assert!(plain(&status.render(&console, &viewport)).contains("download complete"));

        let mut table = Table::grid().padding(1, 0);
        table.add_row_cells(["files", "12"]);
        table.add_row_cells(["bytes", "4096"]);
        status.update(StatusContent::measurable(table));
        assert_eq!(
            plain(&snapshot(&status, &console)),
            "+ files 12  \n  bytes 4096\n"
        );

        let panel = Panel::default()
            .expand(false)
            .padding(0)
            .with_measurable(Text::styled("done", Style::new().bold()));
        status.update(StatusContent::measurable(panel));
        let rendered = snapshot(&status, &console);
        assert_eq!(plain(&rendered).lines().count(), 3);
        assert!(rendered.iter().any(|segment| {
            segment.text.contains("done")
                && segment
                    .style
                    .as_ref()
                    .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
        }));

        let progress = ProgressBar::new().width(8).show_percentage(false);
        status.update(StatusContent::renderable(progress));
        for width in [24, 12, 6] {
            let rendered = status.render(&console, &viewport.update_width(width));
            assert!(!rendered.is_empty());
            assert!(
                plain(&rendered)
                    .lines()
                    .all(|line| rich_rust::cells::cell_len(line) <= width)
            );
        }
        status.update_with_spinner("finished", Spinner::custom(vec!["✓"]));
        assert_eq!(plain(&snapshot(&status, &console)), "✓ finished");
    }

    #[test]
    fn structured_fallback_prints_once_and_recovers_from_errors_and_panics() {
        struct Report {
            renders: AtomicUsize,
            panic_once: AtomicBool,
        }
        impl Renderable for Report {
            fn render<'a>(
                &'a self,
                _console: &Console,
                _options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                self.renders.fetch_add(1, Ordering::SeqCst);
                assert!(
                    !self.panic_once.swap(false, Ordering::SeqCst),
                    "report panicked"
                );
                vec![Segment::plain("report\nsecond row\n")]
            }
        }

        let sink = Sink::default();
        let console = Arc::new(
            Console::builder()
                .force_terminal(false)
                .file(Box::new(sink.clone()))
                .build(),
        );
        let report = Arc::new(Report {
            renders: AtomicUsize::new(0),
            panic_once: AtomicBool::new(false),
        });
        let status = Status::with_options(
            &console,
            StatusContent::renderable(Arc::clone(&report)),
            options("A"),
        )
        .unwrap();
        assert_eq!(sink.output(), "report\nsecond row\n");
        status.start().unwrap();
        status.refresh().unwrap();
        assert_eq!(report.renders.load(Ordering::SeqCst), 1);
        status.stop().unwrap();
        sink.fail.store(true, Ordering::SeqCst);
        assert_eq!(
            status.start().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert!(!status.is_started());
        sink.fail.store(false, Ordering::SeqCst);
        report.panic_once.store(true, Ordering::SeqCst);
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| status.start())).is_err());
        assert!(!status.is_started());
        status.start().unwrap();
        assert!(status.is_started());
        assert_eq!(sink.output(), "report\nsecond row\nreport\nsecond row\n");
        assert_eq!(report.renders.load(Ordering::SeqCst), 4);
        status.stop().unwrap();
    }

    #[test]
    fn content_render_measure_and_drop_callbacks_can_reenter_status() {
        #[derive(Clone, Copy)]
        enum Hook {
            Render,
            Measure,
            Drop,
            DropWithSpinner,
        }
        struct Reentrant {
            status: Weak<Status>,
            hook: Hook,
            calls: Arc<AtomicUsize>,
        }
        impl Reentrant {
            fn callback(&self) {
                let status = self.status.upgrade().unwrap();
                status.update("reentered");
                self.calls.fetch_add(1, Ordering::SeqCst);
            }
        }
        impl Renderable for Reentrant {
            fn render<'a>(
                &'a self,
                _console: &Console,
                _options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                if matches!(self.hook, Hook::Render) {
                    self.callback();
                }
                vec![Segment::plain("snapshot")]
            }
        }
        impl RichMeasure for Reentrant {
            fn rich_measure(&self, _console: &Console, _options: &ConsoleOptions) -> Measurement {
                if matches!(self.hook, Hook::Measure) {
                    self.callback();
                }
                Measurement::exact(8)
            }
        }
        impl Drop for Reentrant {
            fn drop(&mut self) {
                if matches!(self.hook, Hook::Drop | Hook::DropWithSpinner) {
                    self.callback();
                }
            }
        }

        for hook in [
            Hook::Render,
            Hook::Measure,
            Hook::Drop,
            Hook::DropWithSpinner,
        ] {
            let console = Arc::new(
                Console::builder()
                    .force_terminal(false)
                    .file(Box::new(Sink::default()))
                    .build(),
            );
            let status = Arc::new(Status::with_options(&console, "initial", options(".")).unwrap());
            let calls = Arc::new(AtomicUsize::new(0));
            status.update(StatusContent::measurable(Reentrant {
                status: Arc::downgrade(&status),
                hook,
                calls: Arc::clone(&calls),
            }));
            let worker_status = Arc::clone(&status);
            let worker_console = Arc::clone(&console);
            let (sender, receiver) = mpsc::channel();
            let worker = thread::spawn(move || {
                match hook {
                    Hook::Render => assert_eq!(
                        plain(&snapshot(&worker_status, &worker_console)),
                        ". snapshot\n"
                    ),
                    Hook::Measure => assert_eq!(
                        worker_status.rich_measure(&worker_console, &worker_console.options()),
                        Measurement::exact(10)
                    ),
                    Hook::Drop => worker_status.update("replacement"),
                    Hook::DropWithSpinner => {
                        worker_status.update_with_spinner("replacement", Spinner::custom(vec!["B"]))
                    }
                }
                sender.send(()).unwrap();
            });
            receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("Status held its mutex during a content callback");
            worker.join().unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            let expected = if matches!(hook, Hook::DropWithSpinner) {
                "B reentered"
            } else {
                ". reentered"
            };
            assert_eq!(plain(&snapshot(&status, &console)), expected);
        }
    }

    #[test]
    fn fallback_starts_once_per_cycle_and_retries_failed_output() {
        let sink = Sink::default();
        let console = Arc::new(
            Console::builder()
                .force_terminal(false)
                .file(Box::new(sink.clone()))
                .build(),
        );
        let status = Status::with_options(&console, "first", options("A")).unwrap();
        status.start().unwrap();
        status.update("second");
        status.refresh().unwrap();
        assert_eq!(sink.output(), "first\n");

        status.stop().unwrap();
        status.stop().unwrap();
        assert!(!status.is_started());
        status.refresh().unwrap();
        sink.fail.store(true, Ordering::SeqCst);
        assert_eq!(
            status.start().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert!(!status.is_started(), "a failed start must remain retriable");
        sink.fail.store(false, Ordering::SeqCst);
        status.start().unwrap();
        status.start().unwrap();
        assert!(status.is_started());
        assert_eq!(sink.output(), "first\nsecond\n");
        status.stop().unwrap();
        drop(status);
        assert_eq!(sink.output(), "first\nsecond\n");

        sink.fail.store(true, Ordering::SeqCst);
        let error = Status::with_options(&console, "startup failure", options("A"))
            .err()
            .expect("the constructor must return its startup write error");
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn invalid_refresh_rates_return_input_errors_without_output() {
        let sink = Sink::default();
        let console = Arc::new(
            Console::builder()
                .force_terminal(false)
                .file(Box::new(sink.clone()))
                .build(),
        );
        for rate in [
            0.0,
            -1.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MIN_POSITIVE,
            f64::MAX,
        ] {
            let mut settings = options("A");
            settings.live_options.refresh_per_second = rate;
            let error = Status::with_options(&console, "invalid", settings)
                .err()
                .expect("invalid refresh rate should be rejected");
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "rate={rate}");
        }
        assert!(sink.output().is_empty());
    }

    #[test]
    fn concurrent_phase_updates_render_coherent_snapshots() {
        let sink = Sink::default();
        let console = Arc::new(
            Console::builder()
                .force_terminal(false)
                .file(Box::new(sink.clone()))
                .build(),
        );
        let status = Status::with_options(&console, "phase 0", options("0")).unwrap();
        let phases = [
            ("0", "phase 0"),
            ("1", "phase 1"),
            ("2", "phase 2"),
            ("3", "phase 3"),
        ];
        let barrier = Barrier::new(phases.len() + 1);
        thread::scope(|scope| {
            for (frame, message) in phases {
                let status = &status;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    for _ in 0..200 {
                        status.update_with_spinner(message, Spinner::custom(vec![frame]));
                    }
                });
            }
            barrier.wait();
            for _ in 0..500 {
                let rendered = plain(&snapshot(&status, &console));
                assert!(
                    phases
                        .iter()
                        .any(|(frame, message)| rendered == format!("{frame} {message}")),
                    "a frame mixed two phases: {rendered:?}"
                );
            }
        });
        status.update_with_spinner("ready", Spinner::custom(vec!["✓"]));
        assert_eq!(plain(&snapshot(&status, &console)), "✓ ready");
        assert_eq!(sink.output(), "phase 0\n");
    }

    #[test]
    fn concurrent_updates_can_switch_between_text_and_structured_phases() {
        let sink = Sink::default();
        let console = Arc::new(
            Console::builder()
                .force_terminal(false)
                .file(Box::new(sink.clone()))
                .build(),
        );
        let status = Status::with_options(&console, "text phase", options("T")).unwrap();
        let barrier = Barrier::new(3);
        thread::scope(|scope| {
            for structured in [false, true] {
                let status = &status;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    for _ in 0..200 {
                        let (content, frame) = if structured {
                            (
                                StatusContent::measurable(Text::new("row one\nrow two")),
                                "R",
                            )
                        } else {
                            (StatusContent::from("text phase"), "T")
                        };
                        status.update_with_spinner(content, Spinner::custom(vec![frame]));
                    }
                });
            }
            barrier.wait();
            for _ in 0..500 {
                let rendered = plain(&snapshot(&status, &console));
                assert!(
                    rendered == "T text phase" || rendered == "R row one\n  row two\n",
                    "mixed status snapshot: {rendered:?}"
                );
            }
        });
        assert_eq!(sink.output(), "text phase\n");
    }

    #[test]
    fn fallback_writer_can_update_status_without_holding_its_state_lock() {
        type Callback = Arc<dyn Fn() + Send + Sync>;
        struct CallbackWriter {
            sink: Sink,
            callback: Arc<Mutex<Option<Callback>>>,
        }
        impl Write for CallbackWriter {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let callback = self.callback.lock().unwrap().clone();
                if let Some(callback) = callback {
                    callback();
                }
                self.sink.write(bytes)
            }

            fn flush(&mut self) -> io::Result<()> {
                self.sink.flush()
            }
        }

        let sink = Sink::default();
        let callback = Arc::new(Mutex::new(None::<Callback>));
        let console = Arc::new(
            Console::builder()
                .force_terminal(false)
                .file(Box::new(CallbackWriter {
                    sink: sink.clone(),
                    callback: Arc::clone(&callback),
                }))
                .build(),
        );
        let status =
            Arc::new(Status::with_options(&console, "before callback", options("A")).unwrap());
        let weak_status = Arc::downgrade(&status);
        *callback.lock().unwrap() = Some(Arc::new(move || {
            let status = weak_status.upgrade().unwrap();
            assert!(status.is_started());
            status.update("from writer callback");
        }));
        status.stop().unwrap();
        sink.clear();
        let (sender, receiver) = mpsc::channel();
        let worker_status = Arc::clone(&status);
        let worker = thread::spawn(move || {
            sender.send(worker_status.start()).unwrap();
        });
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("Status held its state lock while invoking a writer")
            .unwrap();
        worker.join().unwrap();
        assert_eq!(sink.output(), "before callback\n");
        assert_eq!(
            plain(&snapshot(&status, &console)),
            "A from writer callback"
        );
        status.stop().unwrap();
    }

    #[test]
    fn live_lifecycle_refresh_and_cleanup_are_observable() {
        const CHILD: &str = "RICH_RUST_STATUS_LIVE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            // TERM is process-wide. Isolate terminal capability selection so the
            // test exercises Live even when the host test runner uses TERM=dumb.
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "status_runtime::live_lifecycle_refresh_and_cleanup_are_observable",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD, "1")
                .env("TERM", "xterm-256color")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "interactive status child failed:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
            return;
        }

        let sink = Sink::default();
        let console = Arc::new(
            Console::builder()
                .force_terminal(true)
                .color_system(ColorSystem::TrueColor)
                .width(40)
                .file(Box::new(sink.clone()))
                .build(),
        );
        assert!(console.is_interactive());
        let status = Status::with_options(&console, "first", options("A")).unwrap();
        assert!(status.is_started());
        assert!(sink.output().contains("first"));
        assert!(sink.output().contains("\x1b[?25l"));
        sink.clear();
        status.start().unwrap();
        status.update(Text::styled(
            "second",
            Style::new().bold().link("https://example.test/next"),
        ));
        assert!(
            sink.output().is_empty(),
            "manual mode must defer updates until refresh"
        );
        status.refresh().unwrap();
        assert!(sink.output().contains("second"));
        sink.clear();
        status.stop().unwrap();
        assert!(!status.is_started());
        assert!(sink.output().contains("\x1b[?25h"));
        sink.clear();
        status.stop().unwrap();
        status.update("restarted");
        status.refresh().unwrap();
        assert!(sink.output().is_empty());
        status.start().unwrap();
        assert!(sink.output().contains("restarted"));

        sink.fail.store(true, Ordering::SeqCst);
        assert_eq!(
            status.refresh().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert!(status.is_started());
        assert_eq!(status.stop().unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        assert!(
            !status.is_started(),
            "cleanup errors must still retire the session"
        );
        sink.fail.store(false, Ordering::SeqCst);
        status.start().unwrap();
        assert!(status.is_started());
        status.stop().unwrap();

        let parent = Live::with_options(Arc::clone(&console), options("A").live_options)
            .renderable(Text::new("parent content"));
        parent.start(true).unwrap();
        let child = Status::with_options(&console, "child content", options("B")).unwrap();
        sink.clear();
        child.refresh().unwrap();
        assert!(sink.output().contains("parent content"));
        assert!(sink.output().contains("child content"));
        child.update("child updated");
        sink.clear();
        child.refresh().unwrap();
        assert!(sink.output().contains("child updated"));
        sink.clear();
        child.stop().unwrap();
        assert!(parent.is_started());
        assert!(!child.is_started());
        assert!(
            !sink.output().contains("\x1b[?25h"),
            "a nested status must not restore its parent's cursor"
        );
        sink.clear();
        parent.stop().unwrap();
        assert!(sink.output().contains("\x1b[?25h"));
        child.start().unwrap();
        assert!(child.is_started());
        let dashboard = Layout::from_renderable(Text::new("structured live content"))
            .name("body")
            .size(2)
            .shared();
        child.update(StatusContent::measurable(dashboard.clone()));
        sink.clear();
        child.refresh().unwrap();
        assert!(sink.output().contains("structured live content"));
        dashboard
            .update(
                "body",
                Text::styled("worker published", Style::new().bold()),
            )
            .unwrap();
        sink.clear();
        child.refresh().unwrap();
        assert!(sink.output().contains("worker published"));
        child.update_with_spinner("text again", Spinner::custom(vec!["✓"]));
        sink.clear();
        child.refresh().unwrap();
        assert!(sink.output().contains("text again"));
        child.stop().unwrap();
    }
}

// =============================================================================
// PromptError
// =============================================================================

/// Test: PromptError display messages.
#[test]
fn test_prompt_error_display() {
    init_test_logging();

    assert_eq!(
        PromptError::NotInteractive.to_string(),
        "prompt requires an interactive console"
    );
    assert_eq!(PromptError::Eof.to_string(), "prompt input reached EOF");
    assert_eq!(
        PromptError::Validation("bad input".into()).to_string(),
        "bad input"
    );

    let io_err = PromptError::Io(io::Error::new(io::ErrorKind::BrokenPipe, "pipe broke"));
    assert!(io_err.to_string().contains("pipe broke"));
}

/// Test: PromptError::InputTooLong display and helpers.
#[test]
fn test_prompt_error_input_too_long() {
    init_test_logging();

    let err = PromptError::InputTooLong {
        limit: 100,
        received: 200,
    };
    assert!(err.is_input_too_long());
    assert_eq!(err.input_limit(), Some(100));
    assert!(err.to_string().contains("200"));
    assert!(err.to_string().contains("100"));
}

/// Test: PromptError implements std::error::Error.
#[test]
fn test_prompt_error_std_error_trait() {
    init_test_logging();

    use std::error::Error;

    let err = PromptError::NotInteractive;
    assert!(err.source().is_none());

    let io_err = PromptError::Io(io::Error::other("test"));
    assert!(io_err.source().is_some());
}

/// Test: PromptError From<io::Error>.
#[test]
fn test_prompt_error_from_io() {
    init_test_logging();

    let io_err = io::Error::new(io::ErrorKind::UnexpectedEof, "eof");
    let prompt_err: PromptError = io_err.into();
    assert!(prompt_err.to_string().contains("eof"));
}

// =============================================================================
// Prompt with Markup
// =============================================================================

/// Test: Prompt with markup disabled.
#[test]
fn test_prompt_no_markup() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Input").markup(false);
    let mut reader = input("test\n");

    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "test");
}

/// Test: Prompt with show_default disabled.
#[test]
fn test_prompt_hide_default() {
    init_test_logging();

    let console = interactive_console();
    let prompt = Prompt::new("Name").default("Bob").show_default(false);
    let mut reader = input("\n");

    // Still uses default, just doesn't show it
    let result = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(result, "Bob");
}

// =============================================================================
// Combined Workflows
// =============================================================================

/// Test: Full interactive workflow: prompt → validate → select → confirm.
#[test]
fn test_full_interactive_workflow() {
    init_test_logging();

    let console = interactive_console();

    // Step 1: Get a name
    let prompt = Prompt::new("Name");
    let mut reader = input("Alice\n");
    let name = prompt.ask_from(&console, &mut reader).unwrap();
    assert_eq!(name, "Alice");

    // Step 2: Select a role
    let select = Select::new("Role").choices(["admin", "user", "guest"]);
    let mut reader = input("2\n");
    let role = select.ask_from(&console, &mut reader).unwrap();
    assert_eq!(role, "user");

    // Step 3: Confirm
    let confirm = Confirm::new("Create account?").default(true);
    let mut reader = input("y\n");
    let confirmed = confirm.ask_from(&console, &mut reader).unwrap();
    assert!(confirmed);
}

/// Test: Non-interactive workflow uses all defaults.
#[test]
fn test_non_interactive_all_defaults() {
    init_test_logging();

    let console = non_interactive_console();

    let name = Prompt::new("Name").default("System").ask(&console).unwrap();
    assert_eq!(name, "System");

    let role = Select::new("Role")
        .choices(["admin", "user"])
        .default("user")
        .ask(&console)
        .unwrap();
    assert_eq!(role, "user");

    let confirmed = Confirm::new("Proceed?")
        .default(true)
        .ask(&console)
        .unwrap();
    assert!(confirmed);
}

mod prompt_output_failures {
    use super::*;
    use std::io::Write;
    use std::sync::Mutex;

    #[derive(Clone, Copy, Debug)]
    enum Failure {
        Write {
            after_flushes: usize,
            after_bytes: usize,
        },
        Flush {
            after_flushes: usize,
        },
    }

    #[derive(Default)]
    struct OutputState {
        bytes: Vec<u8>,
        completed_flushes: usize,
        bytes_since_flush: usize,
        failure: Option<Failure>,
    }

    #[derive(Clone, Default)]
    struct Output(Arc<Mutex<OutputState>>);

    impl Output {
        fn failing(failure: Failure) -> Self {
            Self(Arc::new(Mutex::new(OutputState {
                failure: Some(failure),
                ..OutputState::default()
            })))
        }

        fn repair(&self) {
            self.0.lock().unwrap().failure = None;
        }

        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().bytes.clone()).unwrap()
        }

        fn console(&self, terminal: bool) -> Console {
            Console::builder()
                .width(80)
                .force_terminal(terminal)
                .no_color()
                .markup(false)
                .highlight(false)
                .emoji(false)
                .file(Box::new(self.clone()))
                .build()
        }
    }

    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let mut state = self.0.lock().unwrap();
            // Exercise legitimate short writes even when the sink is healthy.
            let mut accepted = bytes.len().min(3);
            if let Some(Failure::Write {
                after_flushes,
                after_bytes,
            }) = state.failure
                && state.completed_flushes >= after_flushes
            {
                if state.bytes_since_flush >= after_bytes {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "prompt output failed",
                    ));
                }
                accepted = accepted.min(after_bytes - state.bytes_since_flush);
            }
            state.bytes.extend_from_slice(&bytes[..accepted]);
            state.bytes_since_flush += accepted;
            Ok(accepted)
        }

        fn flush(&mut self) -> io::Result<()> {
            let mut state = self.0.lock().unwrap();
            if let Some(Failure::Flush { after_flushes }) = state.failure
                && state.completed_flushes >= after_flushes
            {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "prompt output failed",
                ));
            }
            state.completed_flushes += 1;
            state.bytes_since_flush = 0;
            Ok(())
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Question {
        Text,
        Password,
        Integer,
        Float,
        Select,
        Confirm,
    }

    const QUESTIONS: [Question; 6] = [
        Question::Text,
        Question::Password,
        Question::Integer,
        Question::Float,
        Question::Select,
        Question::Confirm,
    ];

    impl Question {
        fn ask(
            self,
            console: &Console,
            reader: &mut Cursor<Vec<u8>>,
        ) -> Result<String, PromptError> {
            match self {
                Self::Text => Prompt::new("Name").markup(false).ask_from(console, reader),
                Self::Password => Prompt::new("Secret")
                    .markup(false)
                    .password(true)
                    .ask_from(console, reader),
                Self::Integer => IntPrompt::new("Count")
                    .markup(false)
                    .ask_from(console, reader)
                    .map(|value| value.to_string()),
                Self::Float => FloatPrompt::new("Rate")
                    .markup(false)
                    .ask_from(console, reader)
                    .map(|value| value.to_string()),
                Self::Select => Select::new("Choice")
                    .markup(false)
                    .choices(["first", "second"])
                    .ask_from(console, reader),
                Self::Confirm => Confirm::new("Proceed")
                    .markup(false)
                    .ask_from(console, reader)
                    .map(|value| value.to_string()),
            }
        }

        fn prompt(self) -> &'static str {
            match self {
                Self::Text => "Name: ",
                Self::Password => "Secret: ",
                Self::Integer => "Count: ",
                Self::Float => "Rate: ",
                Self::Select => "  1. first\n  2. second\nChoice: ",
                Self::Confirm => "Proceed [y/n]: ",
            }
        }

        fn accepted(self) -> (&'static str, &'static str) {
            match self {
                Self::Text => ("Ada\n", "Ada"),
                Self::Password => ("  secret  \n", "  secret  "),
                Self::Integer => ("42\n", "42"),
                Self::Float => ("1.5\n", "1.5"),
                Self::Select => ("2\n", "second"),
                Self::Confirm => ("yes\n", "true"),
            }
        }

        fn rejected(self) -> &'static str {
            match self {
                Self::Text | Self::Password => "\n",
                _ => "invalid\n",
            }
        }

        fn initial_outputs(self) -> usize {
            if matches!(self, Self::Select) { 3 } else { 1 }
        }
    }

    fn assert_output_error(error: PromptError) {
        let PromptError::Io(error) = error else {
            panic!("expected the destination error, got {error:?}");
        };
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(error.to_string(), "prompt output failed");
    }

    #[test]
    fn console_input_waits_for_successful_prompt_delivery_before_reading() {
        for failure in [
            Failure::Write {
                after_flushes: 0,
                after_bytes: 2,
            },
            Failure::Flush { after_flushes: 0 },
        ] {
            let output = Output::failing(failure);
            let console = output.console(false);
            let mut reader = input("reply\n");
            assert_output_error(console.input_from("value> ", &mut reader).unwrap_err());
            assert_eq!(reader.position(), 0);
            let prefix = output.text();
            output.repair();
            assert_eq!(console.input_from("value> ", &mut reader).unwrap(), "reply");
            assert_eq!(output.text(), format!("{prefix}value> "));
        }
    }

    #[test]
    fn questions_stop_before_input_on_output_failure_and_recover_without_replay() {
        for question in QUESTIONS {
            // For Select, independently fail each choice and the question itself.
            for after_flushes in 0..question.initial_outputs() {
                for failure in [
                    Failure::Write {
                        after_flushes,
                        after_bytes: 0,
                    },
                    Failure::Write {
                        after_flushes,
                        after_bytes: 2,
                    },
                    Failure::Flush { after_flushes },
                ] {
                    let output = Output::failing(failure);
                    let console = output.console(true);
                    let (response, expected) = question.accepted();
                    let mut reader = input(response);
                    assert_output_error(question.ask(&console, &mut reader).unwrap_err());
                    assert_eq!(reader.position(), 0, "{question:?}: {failure:?}");
                    let prefix = output.text();
                    output.repair();
                    assert_eq!(question.ask(&console, &mut reader).unwrap(), expected);
                    assert_eq!(
                        output.text(),
                        format!("{prefix}{}", question.prompt()),
                        "{question:?}: {failure:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn failed_validation_output_leaves_the_next_response_unread() {
        for question in QUESTIONS {
            let after_flushes = question.initial_outputs();
            for failure in [
                Failure::Write {
                    after_flushes,
                    after_bytes: 0,
                },
                Failure::Write {
                    after_flushes,
                    after_bytes: 2,
                },
                Failure::Flush { after_flushes },
            ] {
                let output = Output::failing(failure);
                let console = output.console(true);
                let (response, expected) = question.accepted();
                let rejected = question.rejected();
                let mut reader = input(&format!("{rejected}{response}"));
                assert_output_error(question.ask(&console, &mut reader).unwrap_err());
                assert_eq!(
                    reader.position(),
                    u64::try_from(rejected.len()).unwrap(),
                    "{question:?}: {failure:?}"
                );
                let prefix = output.text();
                output.repair();
                assert_eq!(question.ask(&console, &mut reader).unwrap(), expected);
                assert_eq!(
                    output.text(),
                    format!("{prefix}{}", question.prompt()),
                    "{question:?}: {failure:?}"
                );
            }
        }
    }

    #[test]
    fn captures_and_noninteractive_defaults_do_not_use_the_failed_destination() {
        let output = Output::failing(Failure::Write {
            after_flushes: 0,
            after_bytes: 0,
        });
        let console = output.console(true);
        for question in QUESTIONS {
            let (response, expected) = question.accepted();
            let mut reader = input(response);
            let captured = console.capture(|console| {
                assert_eq!(question.ask(console, &mut reader).unwrap(), expected);
            });
            assert_eq!(captured, question.prompt());
            assert!(output.text().is_empty());
        }

        let console = output.console(false);
        let mut reader = input("must stay unread\n");
        assert_eq!(
            Prompt::new("Name")
                .default("Ada")
                .ask_from(&console, &mut reader)
                .unwrap(),
            "Ada"
        );
        assert_eq!(
            IntPrompt::new("Count")
                .default(42)
                .ask_from(&console, &mut reader)
                .unwrap(),
            42
        );
        assert_eq!(
            Select::new("Choice")
                .choices(["first", "second"])
                .default("second")
                .ask_from(&console, &mut reader)
                .unwrap(),
            "second"
        );
        assert!(
            Confirm::new("Proceed")
                .default(true)
                .ask_from(&console, &mut reader)
                .unwrap()
        );
        assert_eq!(reader.position(), 0);
        assert!(output.text().is_empty());
    }
}
