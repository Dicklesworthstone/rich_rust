//! Integration tests for terminal detection error/edge paths.
//!
//! Verifies that `Console` behaves correctly under degraded terminal
//! conditions: no color, forced non-TTY, explicit dumb terminals, color
//! system downgrades, and the `NO_COLOR` / `FORCE_COLOR` conventions.

use std::io::Write;
use std::sync::{Arc, Mutex};

use rich_rust::color::ColorSystem;
use rich_rust::prelude::*;
use rich_rust::sync::lock_recover;

// ============================================================================
// Shared helper: in-memory writer for capturing Console output
// ============================================================================

struct BufferWriter(Arc<Mutex<Vec<u8>>>);

impl Write for BufferWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.lock().unwrap().flush()
    }
}

fn make_console(
    color: Option<ColorSystem>,
    force_term: Option<bool>,
) -> (Console, Arc<Mutex<Vec<u8>>>) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let writer = BufferWriter(Arc::clone(&buf));
    let mut builder = Console::builder().width(80).file(Box::new(writer));
    if let Some(cs) = color {
        builder = builder.color_system(cs);
    }
    if let Some(ft) = force_term {
        builder = builder.force_terminal(ft);
    }
    (builder.build(), buf)
}

fn output(buf: &Arc<Mutex<Vec<u8>>>) -> String {
    let guard = lock_recover(buf);
    String::from_utf8_lossy(&guard).into_owned()
}

// ============================================================================
// 1. No-color mode: force_terminal(false) or no TTY suppresses ANSI
// ============================================================================

#[test]
fn non_tty_console_produces_plain_text() {
    // force_terminal(false) means non-TTY → color detection returns None
    let (console, buf) = make_console(None, Some(false));

    console.print("[bold red]Hello[/] world");

    let out = output(&buf);
    assert!(
        !out.contains("\x1b["),
        "non-TTY console should produce no ANSI escapes, got: {out:?}"
    );
    assert!(out.contains("Hello"), "output should still contain text");
    assert!(out.contains("world"), "output should still contain text");
}

#[test]
fn non_tty_console_reports_color_disabled() {
    let (console, _buf) = make_console(None, Some(false));

    assert!(!console.is_color_enabled(), "non-TTY should disable color");
    assert_eq!(
        console.color_system(),
        None,
        "non-TTY should yield None color system"
    );
}

#[test]
fn no_color_builder_clears_explicit_system() {
    // no_color() removes any previously set explicit color system
    let buf = Arc::new(Mutex::new(Vec::new()));
    let writer = BufferWriter(Arc::clone(&buf));
    let console = Console::builder()
        .color_system(ColorSystem::TrueColor)
        .no_color()
        .force_terminal(false)
        .width(80)
        .file(Box::new(writer))
        .build();

    // no_color + force_terminal(false) → no color at all
    assert!(!console.is_color_enabled());
    assert_eq!(console.color_system(), None);
}

// ============================================================================
// 2. Forced non-TTY: force_terminal(false) disables color detection
// ============================================================================

#[test]
fn force_terminal_false_disables_color() {
    let (console, buf) = make_console(None, Some(false));

    assert!(
        !console.is_terminal(),
        "force_terminal(false) should report non-terminal"
    );
    assert!(
        !console.is_color_enabled(),
        "forced non-TTY should have no color"
    );

    console.print_styled("styled text", Style::new().bold());

    let out = output(&buf);
    assert!(
        !out.contains("\x1b["),
        "forced non-TTY should produce no ANSI escapes, got: {out:?}"
    );
}

#[test]
fn force_terminal_true_enables_terminal_flag() {
    let (console, _buf) = make_console(Some(ColorSystem::Standard), Some(true));

    assert!(
        console.is_terminal(),
        "force_terminal(true) should report as terminal"
    );
    assert!(
        console.is_color_enabled(),
        "force_terminal(true) with explicit color system should enable color"
    );
}

// ============================================================================
// 3. Explicit color system overrides detection
// ============================================================================

#[test]
fn explicit_color_system_overrides_detection() {
    // Even with force_terminal(false), an explicit color_system should be used
    let (console, buf) = make_console(Some(ColorSystem::Standard), Some(false));

    assert_eq!(
        console.color_system(),
        Some(ColorSystem::Standard),
        "explicit color system should be returned"
    );

    console.print_styled("bold text", Style::new().bold());

    let out = output(&buf);
    assert!(
        out.contains("\x1b["),
        "explicit color system should produce ANSI escapes even on non-TTY, got: {out:?}"
    );
}

#[test]
fn truecolor_system_produces_rgb_escapes() {
    let (console, buf) = make_console(Some(ColorSystem::TrueColor), Some(true));

    // Print with an explicit RGB color
    let style = Style::parse("bold #ff0000").unwrap();
    console.print_styled("red text", style);

    let out = output(&buf);
    // TrueColor should use SGR 38;2;R;G;B sequences
    assert!(
        out.contains("38;2;255;0;0"),
        "TrueColor should produce RGB escape sequences, got: {out:?}"
    );
}

#[test]
fn standard_color_system_downgrades_rgb() {
    let (console, buf) = make_console(Some(ColorSystem::Standard), Some(true));

    // Print with an RGB color that must be downgraded to 16 colors
    let style = Style::parse("bold #ff0000").unwrap();
    console.print_styled("red text", style);

    let out = output(&buf);
    // Standard should NOT use 38;2 (RGB) sequences
    assert!(
        !out.contains("38;2;"),
        "Standard color should not produce RGB escapes, got: {out:?}"
    );
    // Should still have some ANSI escape (at minimum for bold)
    assert!(
        out.contains("\x1b["),
        "Standard color should still produce ANSI codes for bold, got: {out:?}"
    );
}

#[test]
fn eight_bit_color_system_uses_256_palette() {
    let (console, buf) = make_console(Some(ColorSystem::EightBit), Some(true));

    let style = Style::parse("#ff0000").unwrap();
    console.print_styled("red text", style);

    let out = output(&buf);
    // EightBit should NOT use 38;2 (RGB) sequences
    assert!(
        !out.contains("38;2;"),
        "EightBit color should not produce RGB escapes, got: {out:?}"
    );
    // Should use 38;5;N (256-color) or downgrade to 16-color codes
    assert!(
        out.contains("\x1b["),
        "EightBit should still produce ANSI codes, got: {out:?}"
    );
}

// ============================================================================
// 4. Console state queries under edge conditions
// ============================================================================

#[test]
fn default_console_color_system_is_auto_detected() {
    // A default console (no builder options) auto-detects color system.
    // In CI (non-TTY), this typically yields None.
    let console = Console::new();
    // We can't assert a specific value since it depends on environment,
    // but the accessors should not panic.
    let _ = console.color_system();
    let _ = console.is_terminal();
    let _ = console.is_color_enabled();
}

#[test]
fn console_width_defaults_when_not_tty() {
    let (console, _buf) = make_console(None, Some(false));
    let width = console.width();
    // We set width=80 in make_console, so it should be 80
    assert_eq!(width, 80, "console should use explicitly set width");
}

// ============================================================================
// 5. Print operations degrade gracefully without color
// ============================================================================

#[test]
fn print_with_markup_degrades_to_plain_text_without_color() {
    let (console, buf) = make_console(None, Some(false));

    console.print("[bold red]Error:[/] file not found");

    let out = output(&buf);
    assert!(
        !out.contains("\x1b["),
        "non-TTY console should strip ANSI escapes, got: {out:?}"
    );
    // The text content should still appear
    assert!(out.contains("Error:"), "text content should be preserved");
    assert!(
        out.contains("file not found"),
        "text content should be preserved"
    );
}

#[test]
fn print_styled_degrades_to_plain_text_without_color() {
    let (console, buf) = make_console(None, Some(false));

    let style = Style::parse("bold italic underline #ff00ff on #00ff00").unwrap();
    console.print_styled("decorated text", style);

    let out = output(&buf);
    assert!(
        !out.contains("\x1b["),
        "non-TTY console should produce no ANSI escapes, got: {out:?}"
    );
    assert!(
        out.contains("decorated text"),
        "text content should be preserved"
    );
}

// ============================================================================
// 6. Multiple color system levels: verify monotonic downgrade
// ============================================================================

#[test]
fn color_downgrade_chain_produces_valid_output() {
    let style = Style::parse("bold #abcdef on #123456").unwrap();

    for (system, label) in [
        (ColorSystem::TrueColor, "TrueColor"),
        (ColorSystem::EightBit, "EightBit"),
        (ColorSystem::Standard, "Standard"),
    ] {
        let (console, buf) = make_console(Some(system), Some(true));
        console.print_styled("test", style.clone());
        let out = output(&buf);
        assert!(
            out.contains("\x1b["),
            "{label} should produce ANSI escapes, got: {out:?}"
        );
        assert!(out.contains("test"), "{label} should contain text");
    }
}

// ============================================================================
// 7. is_dumb_terminal() public function
// ============================================================================

#[test]
fn is_dumb_terminal_returns_bool() {
    // We can't set TERM in tests safely (environment is shared), but we
    // can verify the function doesn't panic and returns a bool.
    let result = rich_rust::terminal::is_dumb_terminal();
    let _ = result; // just verify it compiles and doesn't panic
}

// ============================================================================
// 8. safe_box mode for restricted terminals
// ============================================================================

#[test]
fn safe_box_console_creation() {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let writer = BufferWriter(Arc::clone(&buf));
    let console = Console::builder()
        .no_color()
        .force_terminal(true)
        .safe_box(true)
        .width(80)
        .file(Box::new(writer))
        .build();

    // safe_box consoles should be usable without panicking
    console.print_plain("safe box output");
    let out = output(&buf);
    assert!(
        out.contains("safe box output"),
        "safe_box console should produce output"
    );
}

// ============================================================================
// 9. Combination edge cases
// ============================================================================

#[test]
fn no_color_plus_non_tty_suppresses_all_ansi() {
    // no_color() clears explicit color system; force_terminal(false) prevents
    // auto-detection from finding color support → no ANSI output at all.
    let buf = Arc::new(Mutex::new(Vec::new()));
    let writer = BufferWriter(Arc::clone(&buf));
    let console = Console::builder()
        .color_system(ColorSystem::TrueColor)
        .no_color()
        .force_terminal(false)
        .width(80)
        .file(Box::new(writer))
        .build();

    assert!(
        !console.is_color_enabled(),
        "no_color + non-TTY should disable color"
    );

    console.print_styled("no color", Style::new().bold());
    let out = output(&buf);
    assert!(
        !out.contains("\x1b["),
        "no_color + non-TTY should suppress all ANSI escapes, got: {out:?}"
    );
}

#[test]
fn color_system_after_no_color_restores_color() {
    // Calling color_system() after no_color() should restore color
    let buf = Arc::new(Mutex::new(Vec::new()));
    let writer = BufferWriter(Arc::clone(&buf));
    let console = Console::builder()
        .no_color()
        .color_system(ColorSystem::Standard)
        .force_terminal(true)
        .width(80)
        .file(Box::new(writer))
        .build();

    assert!(
        console.is_color_enabled(),
        "color_system should restore color after no_color"
    );
    assert_eq!(console.color_system(), Some(ColorSystem::Standard));
}

#[test]
fn multiple_print_calls_on_no_color_console() {
    let (console, buf) = make_console(None, Some(false));

    // Multiple prints should all degrade gracefully
    for i in 0..5 {
        console.print(&format!("[bold]line {i}[/]"));
    }

    let out = output(&buf);
    assert!(
        !out.contains("\x1b["),
        "all lines should be ANSI-free, got: {out:?}"
    );
    for i in 0..5 {
        assert!(
            out.contains(&format!("line {i}")),
            "missing line {i} in output"
        );
    }
}

#[test]
fn interactivity_override_is_independent_of_terminal_and_color_settings() {
    // Rich 13.9.4 Console.__init__ gives an explicit force_interactive value
    // precedence over its automatic TTY/non-dumb decision.
    for terminal in [false, true] {
        let automatic = Console::builder().force_terminal(terminal).build();
        assert_eq!(
            automatic.is_interactive(),
            terminal && !automatic.is_dumb_terminal()
        );
        for interactive in [false, true] {
            for color in [false, true] {
                let buf = Arc::new(Mutex::new(Vec::new()));
                let builder = Console::builder()
                    .force_interactive(!interactive)
                    .force_terminal(terminal)
                    .force_interactive(interactive)
                    .color_system(ColorSystem::Standard)
                    .highlight(false)
                    .file(Box::new(BufferWriter(Arc::clone(&buf))));
                let console = if color { builder } else { builder.no_color() }.build();
                assert_eq!(console.is_interactive(), interactive);
                assert_eq!(console.is_terminal(), terminal);
                assert_eq!(console.options().is_terminal, terminal);
                assert_eq!(console.is_color_enabled(), color);
                console.print_styled("styled", Style::new().bold());
                let rendered = output(&buf);
                assert_eq!(rendered.contains("\x1b[1m"), color, "{rendered:?}");
                assert!(rendered.contains("styled"));
            }
        }
    }
}

#[test]
fn noninteractive_terminal_keeps_styles_and_only_final_live_output() {
    use rich_rust::interactive::Status;
    use rich_rust::live::{Live, LiveOptions};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let buf = Arc::new(Mutex::new(Vec::new()));
    let console = Console::builder()
        .force_terminal(true)
        .force_interactive(false)
        .color_system(ColorSystem::Standard)
        .record(true)
        .highlight(false)
        .width(40)
        .file(Box::new(BufferWriter(Arc::clone(&buf))))
        .build()
        .shared();
    let renders = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&renders);
    let live = Live::with_options(
        Arc::clone(&console),
        LiveOptions {
            auto_refresh: true,
            redirect_stdout: false,
            redirect_stderr: false,
            ..LiveOptions::default()
        },
    )
    .get_renderable(move || {
        observed.fetch_add(1, Ordering::SeqCst);
        Box::new(Text::styled(
            "finished",
            Style::new().bold().link("https://example.com/result"),
        ))
    });
    live.start(true).unwrap();
    live.refresh().unwrap();
    console.try_print("[red]diagnostic[/]").unwrap();
    assert_eq!(renders.load(Ordering::SeqCst), 0);
    assert_eq!(console.export_recorded_text(false, false), "diagnostic\n");
    live.stop().unwrap();
    assert_eq!(renders.load(Ordering::SeqCst), 1);

    let status = Status::new(&console, Text::styled("working", Style::new().italic())).unwrap();
    status.update("next");
    status.refresh().unwrap();
    status.stop().unwrap();
    assert_eq!(
        console.export_recorded_text(false, false),
        "diagnostic\nfinished\nworking\n"
    );
    status.start().unwrap();
    status.stop().unwrap();
    assert_eq!(
        console.export_recorded_text(false, false),
        "diagnostic\nfinished\nworking\nnext\n"
    );
    let rendered = output(&buf);
    assert!(rendered.contains("\x1b[31m"), "{rendered:?}");
    assert!(rendered.contains("https://example.com/result"));
    for control in ["\x1b[?25", "\x1b[?1049", "\x1b[2K", "\r"] {
        assert!(!rendered.contains(control), "{rendered:?}");
    }
    assert_eq!(
        console.screen(true).err().unwrap().kind(),
        std::io::ErrorKind::Unsupported
    );
}

#[test]
fn noninteractive_terminal_prompts_use_defaults_without_reading() {
    use rich_rust::interactive::{Choice, Confirm, IntPrompt, Prompt, PromptError, Select};

    struct Unreadable;
    impl std::io::Read for Unreadable {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            panic!("a disabled prompt must not read input");
        }
    }
    impl std::io::BufRead for Unreadable {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            panic!("a disabled prompt must not inspect input");
        }
        fn consume(&mut self, _: usize) {
            panic!("a disabled prompt must not consume input");
        }
    }

    let buf = Arc::new(Mutex::new(Vec::new()));
    let console = Console::builder()
        .force_interactive(false)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .file(Box::new(BufferWriter(Arc::clone(&buf))))
        .build();
    let mut reader = Unreadable;
    assert_eq!(
        Prompt::new("Name")
            .choices(["Grace"])
            .default("Ada")
            .ask_from(&console, &mut reader)
            .unwrap(),
        "Ada"
    );
    assert_eq!(
        IntPrompt::new("Count")
            .choices(["1", "2"])
            .default(42)
            .ask_from(&console, &mut reader)
            .unwrap(),
        42
    );
    assert_eq!(
        Select::new("Mode")
            .choices([Choice::with_label("fast", "Quick"), Choice::new("safe")])
            .default("QUICK")
            .ask_from(&console, &mut reader)
            .unwrap(),
        "fast"
    );
    assert!(
        Confirm::new("Continue")
            .default(true)
            .ask_from(&console, &mut reader)
            .unwrap()
    );
    assert_eq!(
        Prompt::new("Password")
            .password(true)
            .default("configured")
            .ask(&console)
            .unwrap(),
        "configured"
    );
    assert!(matches!(
        Prompt::new("Validated default")
            .choices(["safe"])
            .default("configured")
            .validate(|_| Err("default rejected".to_string()))
            .ask_from(&console, &mut reader),
        Err(PromptError::Validation(message)) if message == "default rejected"
    ));
    assert!(matches!(
        Prompt::new("Name")
            .choices(["Ada"])
            .ask_from(&console, &mut reader),
        Err(PromptError::NotInteractive)
    ));
    assert!(matches!(
        IntPrompt::new("Count").ask_from(&console, &mut reader),
        Err(PromptError::NotInteractive)
    ));
    assert!(matches!(
        Select::new("Mode")
            .choices([Choice::new("safe")])
            .ask_from(&console, &mut reader),
        Err(PromptError::NotInteractive)
    ));
    assert!(matches!(
        Confirm::new("Continue").ask_from(&console, &mut reader),
        Err(PromptError::NotInteractive)
    ));
    assert!(output(&buf).is_empty());
}

#[test]
fn forced_interactive_nonterminal_prompts_accept_provided_readers() {
    use rich_rust::interactive::{Choice, Confirm, IntPrompt, Prompt, Select};
    use std::io::Cursor;

    let buf = Arc::new(Mutex::new(Vec::new()));
    let console = Console::builder()
        .force_terminal(false)
        .force_interactive(true)
        .no_color()
        .file(Box::new(BufferWriter(Arc::clone(&buf))))
        .build();
    assert!(console.is_interactive());
    assert!(!console.is_terminal());
    assert_eq!(
        Prompt::new("Name")
            .choices(["Ada", "Grace"])
            .case_sensitive(false)
            .ask_from(&console, &mut Cursor::new(b"invalid\n aDA \n"))
            .unwrap(),
        "Ada"
    );
    assert_eq!(
        IntPrompt::new("Count")
            .ask_from(&console, &mut Cursor::new(b"invalid\n7\n"))
            .unwrap(),
        7
    );
    assert_eq!(
        Select::new("Mode")
            .choices([Choice::new("fast"), Choice::new("safe")])
            .ask_from(&console, &mut Cursor::new(b"2\n"))
            .unwrap(),
        "safe"
    );
    assert!(
        !Confirm::new("Continue")
            .ask_from(&console, &mut Cursor::new(b"no\n"))
            .unwrap()
    );
    let rendered = output(&buf);
    assert!(rendered.contains("Name"));
    assert!(rendered.contains("Please select one of the available options."));
    assert!(rendered.contains("Please enter a valid value."));
    assert!(rendered.contains("2. safe"));
    assert!(!rendered.contains('\x1b'), "{rendered:?}");
}

#[test]
fn interactivity_override_preserves_terminal_capability_checks() {
    use rich_rust::interactive::{Prompt, PromptError};
    use std::io::{Cursor, IsTerminal};
    use std::process::{Command, Stdio};

    const PROBE: &str = "RICH_RUST_INTERACTIVITY_CAPABILITIES";
    if std::env::var_os(PROBE).is_some() {
        let dumb = rich_rust::terminal::is_dumb_terminal();
        for terminal in [false, true] {
            let buf = Arc::new(Mutex::new(Vec::new()));
            let console = Console::builder()
                .force_terminal(terminal)
                .force_interactive(true)
                .no_color()
                .file(Box::new(BufferWriter(Arc::clone(&buf))))
                .build();
            assert!(console.is_interactive());
            assert!(!console.is_color_enabled());
            console.clear();
            console.show_cursor(false).unwrap();
            console.show_cursor(true).unwrap();
            console.set_title("title");
            if terminal && !dumb {
                assert!(output(&buf).contains("\x1b[2J"));
                console.screen(true).unwrap().finish().unwrap();
            } else {
                assert!(output(&buf).is_empty(), "{:?}", output(&buf));
                assert_eq!(
                    console.screen(true).err().unwrap().kind(),
                    std::io::ErrorKind::Unsupported
                );
            }
        }

        // The default prompt behavior continues to support line input on dumb TTYs.
        let automatic = Console::builder()
            .force_terminal(true)
            .no_color()
            .file(Box::new(std::io::sink()))
            .build();
        assert_eq!(automatic.is_interactive(), !dumb);
        assert_eq!(
            Prompt::new("Name")
                .ask_from(&automatic, &mut Cursor::new(b"Ada\n"))
                .unwrap(),
            "Ada"
        );

        // Forcing either output flag never removes the real-stdin password check.
        assert!(!std::io::stdin().is_terminal());
        let buf = Arc::new(Mutex::new(Vec::new()));
        let console = Console::builder()
            .force_terminal(true)
            .force_interactive(true)
            .file(Box::new(BufferWriter(Arc::clone(&buf))))
            .build();
        assert!(matches!(
            Prompt::new("Password").password(true).ask(&console),
            Err(PromptError::NotInteractive)
        ));
        assert!(output(&buf).is_empty());
        return;
    }

    for term in ["xterm-256color", "dumb", "unknown"] {
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "interactivity_override_preserves_terminal_capability_checks",
                "--nocapture",
            ])
            .env(PROBE, "1")
            .env("TERM", term)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "TERM={term}: {}\n{}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
    }
}

#[cfg(unix)]
#[test]
fn noninteractive_terminal_paging_uses_console_output() {
    use rich_rust::interactive::Pager;
    use std::process::{Command, Stdio};

    const PROBE: &str = "RICH_RUST_INTERACTIVITY_PAGER";
    if std::env::var_os(PROBE).is_some() {
        let console = Console::builder()
            .force_terminal(true)
            .force_interactive(false)
            .color_system(ColorSystem::Standard)
            .highlight(false)
            .build();
        let pager = Pager::new().command("echo unexpected-pager-command");
        pager.show(&console, "raw fallback\n").unwrap();
        pager
            .page(&console, |console| {
                console.print("[bold]styled fallback[/]")
            })
            .unwrap();
        return;
    }

    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "noninteractive_terminal_paging_uses_console_output",
            "--nocapture",
        ])
        .env(PROBE, "1")
        .env("TERM", "xterm-256color")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(child.status.success(), "{child:?}");
    let rendered = String::from_utf8(child.stdout).unwrap();
    assert!(rendered.contains("raw fallback\n"), "{rendered:?}");
    assert!(rendered.contains("\x1b[1mstyled fallback"), "{rendered:?}");
    assert!(
        !rendered.contains("unexpected-pager-command"),
        "{rendered:?}"
    );
}
