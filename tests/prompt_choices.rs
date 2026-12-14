//! Public behavior for inline choices shared by text and typed prompts.

use std::fmt;
use std::io::{self, BufRead, Cursor, Write};
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rich_rust::Console;
use rich_rust::interactive::{FloatPrompt, IntPrompt, Prompt, PromptError, TypedPrompt};
use rich_rust::style::Attributes;

fn console(terminal: bool) -> Console {
    Console::builder()
        .width(160)
        .force_terminal(terminal)
        .no_color()
        .highlight(false)
        .file(Box::new(io::sink()))
        .build()
}

fn input(value: &str) -> Cursor<Vec<u8>> {
    Cursor::new(value.as_bytes().to_vec())
}

#[test]
fn choices_are_case_sensitive_by_default_and_retries_keep_the_inline_hint() {
    let console = console(true);
    let prompt = Prompt::new("[bold]Color[/]")
        .choices(["Red", "Blue"])
        .default("Blue");
    let mut reader = input("red\nRed\nunused\n");
    let output = console.capture(|console| {
        assert_eq!(prompt.ask_from(console, &mut reader).unwrap(), "Red");
    });
    assert_eq!(
        output,
        "Color [Red/Blue] [Blue]: Please select one of the available options.\n\
         Color [Red/Blue] [Blue]: "
    );
    assert_eq!(reader.position(), 8);
}

#[test]
fn insensitive_choices_preserve_unicode_spelling_before_custom_validation() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let validated = Arc::clone(&seen);
    let prompt = Prompt::new("Fruit")
        .choices(["Äpfel", "ÄPFEL"])
        .choices(["Birne"])
        .case_sensitive(false)
        .validate(move |value| {
            validated.lock().unwrap().push(value.to_string());
            if value == "Birne" {
                Ok(())
            } else {
                Err("Choose a pear.".to_string())
            }
        });
    let output = console(true).capture(|console| {
        assert_eq!(
            prompt
                .ask_from(console, &mut input("unknown\n  äPFEL  \nBIRNE\n"))
                .unwrap(),
            "Birne"
        );
    });
    assert_eq!(&*seen.lock().unwrap(), &["Äpfel", "Birne"]);
    assert_eq!(output.matches("[Äpfel/ÄPFEL/Birne]").count(), 3);
    assert_eq!(output.matches("Choose a pear.").count(), 1);
    assert_eq!(
        output
            .matches("Please select one of the available options.")
            .count(),
        1
    );
}

#[test]
fn choice_hints_are_literal_and_independent_of_default_visibility() {
    let console = console(true);
    let literal = r"[red]literal[/] :warning:\";
    let prompt = Prompt::new("[bold]Value[/]")
        .choices([literal, "界"])
        .default("fallback");
    let segments = console.capture_segments(|console| {
        assert_eq!(
            prompt
                .ask_from(console, &mut input(&format!("{literal}\n")))
                .unwrap(),
            literal
        );
    });
    let output: String = segments
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(output, format!("Value [{literal}/界] [fallback]: "));
    assert!(segments.iter().any(|segment| {
        segment.text == "Value"
            && segment
                .style
                .as_ref()
                .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
    }));

    let hidden = prompt.clone().show_choices(false);
    let output = console.capture(|console| {
        assert_eq!(hidden.ask_from(console, &mut input("界\n")).unwrap(), "界");
    });
    assert_eq!(output, "Value [fallback]: ");
    let output = console.capture(|console| {
        assert_eq!(
            prompt
                .clone()
                .show_default(false)
                .ask_from(console, &mut input("\n"))
                .unwrap(),
            "fallback"
        );
    });
    assert_eq!(output, format!("Value [{literal}/界]: "));
}

#[test]
fn typed_choices_parse_canonical_answers_once_without_extra_trait_bounds() {
    static PARSES: AtomicUsize = AtomicUsize::new(0);

    struct Parsed {
        token: String,
        attempt: usize,
    }
    struct ParseFailure;
    impl FromStr for Parsed {
        type Err = ParseFailure;

        fn from_str(value: &str) -> Result<Self, Self::Err> {
            let attempt = PARSES.fetch_add(1, Ordering::Relaxed) + 1;
            if matches!(value, "First" | "Second") {
                Ok(Self {
                    token: value.to_string(),
                    attempt,
                })
            } else {
                Err(ParseFailure)
            }
        }
    }

    let seen = Arc::new(Mutex::new(Vec::new()));
    let validated = Arc::clone(&seen);
    // Neither the parsed value nor its error implements Clone, Display or Debug.
    let prompt = TypedPrompt::<Parsed>::new("Token")
        .choices(["First", "Second"])
        .case_sensitive(false)
        .show_choices(false)
        .clone()
        .validate(move |value| {
            validated
                .lock()
                .unwrap()
                .push((value.token.clone(), value.attempt));
            if value.token == "Second" {
                Ok(())
            } else {
                Err("Choose the second token.".to_string())
            }
        });
    let output = console(true).capture(|console| {
        let value = prompt
            .ask_from(console, &mut input("unknown\nfirst\nsEcOnD\n"))
            .unwrap();
        assert_eq!((value.token.as_str(), value.attempt), ("Second", 2));
    });
    assert_eq!(PARSES.load(Ordering::Relaxed), 2);
    assert_eq!(
        &*seen.lock().unwrap(),
        &[("First".to_string(), 1), ("Second".to_string(), 2)]
    );
    assert_eq!(
        output,
        "Token: Please select one of the available options.\n\
         Token: Choose the second token.\nToken: "
    );
}

#[test]
fn numeric_choices_match_source_tokens_and_keep_typed_validation() {
    let console = console(true);
    let integers = IntPrompt::new("Count")
        .choices(["1", "2"])
        .validate(|value| {
            if *value == 2 {
                Ok(())
            } else {
                Err("Choose two.".to_string())
            }
        });
    let output = console.capture(|console| {
        assert_eq!(
            integers
                .ask_from(console, &mut input("01\n1\n2\n"))
                .unwrap(),
            2
        );
    });
    assert!(output.contains("Please select one of the available options."));
    assert!(output.contains("Choose two."));

    let output = console.capture(|console| {
        assert_eq!(
            FloatPrompt::new("Ratio")
                .choices(["1e2", "0.5"])
                .ask_from(console, &mut input("100\n0.5\n"))
                .unwrap()
                .to_bits(),
            0.5_f64.to_bits()
        );
    });
    assert_eq!(
        output,
        "Ratio [1e2/0.5]: Please select one of the available options.\n\
         Ratio [1e2/0.5]: "
    );
}

#[test]
fn selected_defaults_bypass_choices_and_preserve_exact_typed_values() {
    #[derive(Clone)]
    struct OpaqueDefault(Arc<u32>);
    impl fmt::Display for OpaqueDefault {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("[red]unparseable default[/]")
        }
    }
    impl FromStr for OpaqueDefault {
        type Err = ();

        fn from_str(_: &str) -> Result<Self, Self::Err> {
            panic!("a selected typed default must never be parsed")
        }
    }

    let identity = Arc::new(42);
    let expected = Arc::clone(&identity);
    let validated = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&validated);
    let typed = TypedPrompt::new("Value")
        .choices(["allowed"])
        .case_sensitive(false)
        .default(OpaqueDefault(Arc::clone(&identity)))
        .validate(move |value| {
            assert!(Arc::ptr_eq(&value.0, &expected));
            calls.fetch_add(1, Ordering::Relaxed);
            Ok(())
        });
    let ordinary = Prompt::new("Choice")
        .choices(["Allowed"])
        .case_sensitive(false)
        .default("FALLBACK");

    for terminal in [true, false] {
        let console = console(terminal);
        let mut reader = input("\nuntouched\n");
        let output = console.capture(|console| {
            let value = typed.ask_from(console, &mut reader).unwrap();
            assert!(Arc::ptr_eq(&value.0, &identity));
        });
        assert_eq!(reader.position(), u64::from(terminal));
        if terminal {
            assert_eq!(output, "Value [allowed] [[red]unparseable default[/]]: ");
        } else {
            assert!(output.is_empty());
        }
        let output = console.capture(|console| {
            assert_eq!(
                ordinary.ask_from(console, &mut input("\n")).unwrap(),
                "FALLBACK"
            );
        });
        assert_eq!(
            output,
            if terminal {
                "Choice [Allowed] [FALLBACK]: "
            } else {
                ""
            }
        );
    }
    assert_eq!(validated.load(Ordering::Relaxed), 2);
}

#[test]
fn typed_default_validation_still_retries_or_returns_without_io() {
    let prompt = IntPrompt::new("Count")
        .choices(["2"])
        .default(0)
        .validate(|value| {
            if *value == 2 {
                Ok(())
            } else {
                Err("Choose two.".to_string())
            }
        });
    let output = console(true).capture(|console| {
        assert_eq!(prompt.ask_from(console, &mut input("\n2\n")).unwrap(), 2);
    });
    assert_eq!(output, "Count [2] [0]: Choose two.\nCount [2] [0]: ");
    let mut reader = input("2\n");
    let output = console(false).capture(|console| {
        assert!(matches!(
            prompt.ask_from(console, &mut reader),
            Err(PromptError::Validation(message)) if message == "Choose two."
        ));
    });
    assert_eq!(reader.position(), 0);
    assert!(output.is_empty());
}

#[test]
fn password_choices_keep_exact_whitespace_and_hide_candidates_answers_and_defaults() {
    let candidate = "  SecretCandidate-731\t ";
    let default = "SecretDefault-732";
    let rejected = "SecretSubmission-733";
    let prompt = Prompt::new("Secret")
        .choices([candidate])
        .default(default)
        .password(true)
        .show_choices(true)
        .show_default(true);
    let typed = TypedPrompt::<String>::new("Secret")
        .password(true)
        .choices([candidate])
        .default(default.to_string())
        .show_choices(true)
        .show_default(true);
    for debug in [format!("{prompt:?}"), format!("{typed:?}")] {
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains(candidate));
        assert!(!debug.contains(default));
    }
    let console = console(true);
    for typed_input in [false, true] {
        let mut reader = input(&format!("{rejected}\n{}\n{candidate}\n", candidate.trim()));
        let output = console.capture(|console| {
            let value = if typed_input {
                typed.ask_from(console, &mut reader)
            } else {
                prompt.ask_from(console, &mut reader)
            };
            assert_eq!(value.unwrap(), candidate);
        });
        assert_eq!(
            output,
            "Secret: Please select one of the available options.\n\
             Secret: Please select one of the available options.\nSecret: "
        );
        for secret in [candidate.trim(), default, rejected] {
            assert!(!output.contains(secret));
        }
    }
}

#[test]
fn typed_password_choice_parse_failures_do_not_disclose_the_candidate() {
    let prompt = IntPrompt::new("Secret")
        .password(true)
        .choices(["private-unparseable-candidate", "42"]);
    let output = console(true).capture(|console| {
        assert_eq!(
            prompt
                .ask_from(
                    console,
                    &mut input("private-submission\nprivate-unparseable-candidate\n42\n")
                )
                .unwrap(),
            42
        );
    });
    assert_eq!(
        output,
        "Secret: Please select one of the available options.\n\
         Secret: Please enter a valid value.\nSecret: "
    );
    assert!(!format!("{prompt:?}").contains("private-unparseable-candidate"));
}

#[test]
fn explicit_empty_choices_restrict_input_without_affecting_defaults_or_empty_values() {
    let console = console(true);
    let choices = Prompt::new("Value").choices(std::iter::empty::<String>());
    let output = console.capture(|console| {
        assert!(matches!(
            choices.ask_from(console, &mut input("anything\n")),
            Err(PromptError::Eof)
        ));
    });
    assert_eq!(
        output,
        "Value: Please select one of the available options.\nValue: "
    );
    console.capture(|console| {
        assert_eq!(
            choices
                .clone()
                .default("fallback")
                .ask_from(console, &mut input("\n"))
                .unwrap(),
            "fallback"
        );
        assert_eq!(
            Prompt::new("Value")
                .ask_from(console, &mut input("anything\n"))
                .unwrap(),
            "anything"
        );
        assert_eq!(
            Prompt::new("Value")
                .choices([""])
                .allow_empty(true)
                .ask_from(console, &mut input("\n"))
                .unwrap(),
            ""
        );
    });
}

fn ask_number_choice(
    console: &Console,
    reader: &mut impl BufRead,
    typed: bool,
    password: bool,
) -> Result<String, PromptError> {
    if typed {
        IntPrompt::new("Number")
            .choices(["1", "2"])
            .password(password)
            .max_length(8)
            .ask_from(console, reader)
            .map(|value| value.to_string())
    } else {
        Prompt::new("Number")
            .choices(["1", "2"])
            .password(password)
            .max_length(8)
            .ask_from(console, reader)
    }
}

struct FailingWriter {
    completed_flushes: usize,
    fail_after_flushes: usize,
    fail_on_flush: bool,
}

impl Write for FailingWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.fail_on_flush && self.completed_flushes >= self.fail_after_flushes {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "output failed"))
        } else {
            Ok(bytes.len())
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.fail_on_flush && self.completed_flushes >= self.fail_after_flushes {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "output failed"))
        } else {
            self.completed_flushes += 1;
            Ok(())
        }
    }
}

#[test]
fn choice_question_and_feedback_failures_leave_the_next_response_unread() {
    for typed in [false, true] {
        for password in [false, true] {
            for fail_on_flush in [false, true] {
                for fail_after_flushes in [0, 1] {
                    let console = Console::builder()
                        .force_terminal(true)
                        .no_color()
                        .file(Box::new(FailingWriter {
                            completed_flushes: 0,
                            fail_after_flushes,
                            fail_on_flush,
                        }))
                        .build();
                    let mut reader = input("bad\n2\n");
                    assert!(matches!(
                        ask_number_choice(&console, &mut reader, typed, password),
                        Err(PromptError::Io(error)) if error.kind() == io::ErrorKind::BrokenPipe
                    ));
                    assert_eq!(
                        reader.position(),
                        if fail_after_flushes == 0 { 0 } else { 4 }
                    );
                }
            }
        }
    }
}

#[test]
fn choices_preserve_eof_read_errors_byte_limits_and_noninteractive_behavior() {
    struct ReadFailure;
    impl io::Read for ReadFailure {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "input failed",
            ))
        }
    }

    for typed in [false, true] {
        for password in [false, true] {
            let console = console(true);
            console.capture(|console| {
                assert!(matches!(
                    ask_number_choice(console, &mut input(""), typed, password),
                    Err(PromptError::Eof)
                ));
                assert!(matches!(
                    ask_number_choice(console, &mut input("1234567890\n"), typed, password),
                    Err(PromptError::InputTooLong { limit: 8, .. })
                ));
                assert!(matches!(
                    ask_number_choice(
                        console,
                        &mut io::BufReader::new(ReadFailure),
                        typed,
                        password
                    ),
                    Err(PromptError::Io(error)) if error.kind() == io::ErrorKind::ConnectionReset
                ));
            });
            let noninteractive = self::console(false);
            let mut reader = input("2\n");
            let output = noninteractive.capture(|console| {
                assert!(matches!(
                    ask_number_choice(console, &mut reader, typed, password),
                    Err(PromptError::NotInteractive)
                ));
            });
            assert_eq!(reader.position(), 0);
            assert!(output.is_empty());
        }
    }
}
