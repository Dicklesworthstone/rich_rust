#![cfg(feature = "markdown")]

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn viewer() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rich-markdown"));
    command
        .env_remove("NO_COLOR")
        .env_remove("FORCE_COLOR")
        .env_remove("CLICOLOR_FORCE")
        .env("TERM", "xterm-256color");
    command
}

fn pipe(args: &[&str], input: &[u8]) -> Output {
    let mut child = viewer()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn renders_file_and_stdin_with_the_same_layout() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance/README.md");
    let source = std::fs::read(&path).unwrap();
    let stdin = pipe(&["--width=51", "-"], &source);
    let file = viewer()
        .args(["-w", "51", "--"])
        .arg(path)
        .output()
        .unwrap();
    assert!(stdin.status.success() && file.status.success());
    assert!(!stdin.stdout.is_empty());
    assert_eq!(stdin.stdout, file.stdout);
    assert!(stdin.stderr.is_empty() && file.stderr.is_empty());
    assert!(!stdin.stdout.contains(&0x1b));

    let small = pipe(&["--width", "8", "-"], b"**one** two three");
    assert_eq!(small.stdout, b"one two \nthree   \n");
}

#[test]
fn redirected_output_and_paging_preserve_link_modes() {
    let input = b"[docs](https://example.org)";
    let plain = pipe(&["--width", "40", "--page", "-"], input);
    assert!(plain.status.success());
    let plain = String::from_utf8(plain.stdout).unwrap();
    assert_eq!(plain.trim_end(), "docs (https://example.org)");

    let mut child = viewer()
        .args(["-w", "40", "-p", "-c", "-y", "-"])
        .env("PAGER", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let color = child.wait_with_output().unwrap();
    assert!(color.status.success());
    let color = String::from_utf8(color.stdout).unwrap();
    assert!(color.contains("\x1b]8;") && color.contains("https://example.org"));
    assert!(color.contains("docs") && !color.contains("(https://example.org)"));
}

#[test]
fn bare_autolinks_are_opt_in_and_follow_printed_or_terminal_link_modes() {
    let input = b"www.docs.test dev@docs.test `www.code.test`";
    let original = pipe(&["--width", "120", "-"], input);
    assert!(original.status.success() && original.stderr.is_empty());
    assert_eq!(
        String::from_utf8(original.stdout).unwrap().trim_end(),
        "www.docs.test dev@docs.test  www.code.test"
    );

    let plain = pipe(&["--width", "120", "--autolinks", "-"], input);
    assert!(plain.status.success() && plain.stderr.is_empty());
    assert_eq!(
        String::from_utf8(plain.stdout).unwrap().trim_end(),
        "www.docs.test (http://www.docs.test) dev@docs.test (mailto:dev@docs.test)  www.code.test"
    );

    let terminal = pipe(&["-w", "120", "--autolinks", "-c", "-y", "-"], input);
    assert!(terminal.status.success() && terminal.stderr.is_empty());
    let terminal = String::from_utf8(terminal.stdout).unwrap();
    assert!(terminal.contains("\x1b]8;") && terminal.contains("http://www.docs.test"));
    assert!(terminal.contains("mailto:dev@docs.test"));
    assert!(!terminal.contains("(http://www.docs.test)"));
    assert!(!terminal.contains("http://www.code.test"));

    let invalid = viewer().args(["--autolinks=true", "-"]).output().unwrap();
    assert_eq!(invalid.status.code(), Some(2));
}

#[test]
fn embedded_html_is_opt_in_and_composes_with_markdown_links() {
    let input = b"<div>One<br><b>Two</b><!-- secret --></div>\n\nwww.docs.test";
    let original = pipe(&["-w", "48", "-"], input);
    assert!(original.status.success() && original.stderr.is_empty());
    assert_eq!(
        String::from_utf8(original.stdout).unwrap().trim_end(),
        "www.docs.test"
    );
    let visible = pipe(&["--html", "--autolinks", "-w", "48", "-"], input);
    assert!(visible.status.success() && visible.stderr.is_empty());
    let text = String::from_utf8(visible.stdout).unwrap();
    assert_eq!(
        text.lines().map(str::trim_end).collect::<Vec<_>>(),
        ["One", "Two", "", "www.docs.test (http://www.docs.test)"]
    );
    assert!(!text.contains('\x1b'));
    let invalid = viewer().args(["--html=yes", "-"]).output().unwrap();
    assert_eq!(invalid.status.code(), Some(2));
}

#[test]
fn reports_help_usage_and_input_failures_to_the_correct_streams() {
    let help = viewer().arg("--help").output().unwrap();
    assert!(help.status.success() && help.stderr.is_empty());
    assert!(String::from_utf8(help.stdout).unwrap().contains("<FILE|->"));
    for args in [
        &[][..],
        &["-w", "0", "-"],
        &["-w", "bad", "-"],
        &["one", "two"],
        &["--wrong"],
    ] {
        let output = viewer().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty() && !output.stderr.is_empty());
    }
    let absent = viewer()
        .arg("missing-rich-markdown-file/not-here.md")
        .output()
        .unwrap();
    assert_eq!(absent.status.code(), Some(1));
    assert!(absent.stdout.is_empty());
    assert!(
        String::from_utf8(absent.stderr)
            .unwrap()
            .contains("not-here.md")
    );
    let invalid = pipe(&["-"], &[0xff]);
    assert_eq!(invalid.status.code(), Some(1));
    assert!(invalid.stdout.is_empty());
    assert!(
        String::from_utf8(invalid.stderr)
            .unwrap()
            .contains("standard input")
    );
}

#[test]
fn syntax_options_match_the_compiled_features() {
    let args = [
        "--code-theme",
        "ansi_dark",
        "--inline-code-lexer",
        "rust",
        "--inline-code-theme",
        "ansi_light",
        "-",
    ];
    let result = if cfg!(feature = "syntax") {
        pipe(&args, b"Use `let n = 1;`")
    } else {
        viewer().args(args).output().unwrap()
    };
    if cfg!(feature = "syntax") {
        assert!(result.status.success());
        assert!(
            String::from_utf8(result.stdout)
                .unwrap()
                .contains("let n = 1;")
        );
    } else {
        assert_eq!(result.status.code(), Some(2));
        assert!(result.stdout.is_empty());
        assert!(
            String::from_utf8(result.stderr)
                .unwrap()
                .contains("syntax feature")
        );
    }
}

#[test]
fn lists_the_bundled_catalog_without_input() {
    let result = viewer().arg("--list-themes").output().unwrap();
    #[cfg(feature = "syntax")]
    {
        assert!(result.status.success() && result.stderr.is_empty());
        let listing = String::from_utf8(result.stdout).unwrap();
        assert_eq!(
            listing.lines().collect::<Vec<_>>(),
            rich_rust::renderables::Syntax::available_themes()
        );
        assert!(listing.lines().any(|name| name == "Catppuccin Mocha"));
        let accepted = pipe(
            &[
                "--code-theme",
                "Catppuccin Mocha",
                "--inline-code-theme",
                "Dracula",
                "--inline-code-lexer",
                "rs",
                "-",
            ],
            b"Use `let n = 7;`.",
        );
        assert!(accepted.status.success() && accepted.stderr.is_empty());
    }
    #[cfg(not(feature = "syntax"))]
    {
        assert_eq!(result.status.code(), Some(2));
        assert!(result.stdout.is_empty());
        assert!(
            String::from_utf8(result.stderr)
                .unwrap()
                .contains("syntax feature")
        );
    }
}

#[test]
#[cfg(feature = "syntax")]
fn unknown_highlighting_options_are_usage_errors_before_reading_input() {
    for (flag, bad_name, hint) in [
        ("--code-theme", "Draculla", "--list-themes"),
        ("--inline-code-theme", "Draculla", "--list-themes"),
        ("--inline-code-lexer", "not-a-lexer", "language"),
    ] {
        for input in ["-", "missing-rich-markdown-file/not-here.md"] {
            let result = viewer().args([flag, bad_name, input]).output().unwrap();
            assert_eq!(result.status.code(), Some(2));
            assert!(result.stdout.is_empty());
            let diagnostic = String::from_utf8(result.stderr).unwrap();
            for expected in [flag, bad_name, hint] {
                assert!(diagnostic.contains(expected), "{diagnostic}");
            }
        }
    }
}
