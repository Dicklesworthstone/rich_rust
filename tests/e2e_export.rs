//! End-to-end tests for HTML and SVG export.
//!
//! Verifies that Console::export_html() and Console::export_svg() produce
//! valid, styled output documents with correct structure, color preservation,
//! and content fidelity.

mod common;

use common::init_test_logging;
use rich_rust::prelude::*;

#[test]
fn html_segment_merging_reuses_owned_text_and_preserves_controls() {
    use rich_rust::segment::{ControlCode, ControlType, simplify};
    use std::borrow::Cow;

    let mut prefix = String::with_capacity(256);
    prefix.push_str("start ");
    let original_allocation = prefix.as_ptr();
    let bell = Segment::control(vec![ControlCode::new(ControlType::Bell)]);
    let input = vec![
        Segment::plain(prefix),
        Segment::plain("界"),
        Segment::plain(""),
        Segment::plain(" done"),
        bell.clone(),
        Segment::plain("untouched"),
        Segment::styled("split ", Style::new().bold()),
        Segment::styled("style", Style::new().bold()),
    ];
    let result = simplify(input.into_iter());
    assert_eq!(result.len(), 4);
    assert_eq!(result[0].text, "start 界 done");
    assert_eq!(result[0].text.as_ptr(), original_allocation);
    assert_eq!(result[1], bell);
    assert!(matches!(result[2].text, Cow::Borrowed("untouched")));
    assert_eq!(
        result[3],
        Segment::styled("split style", Style::new().bold())
    );
    assert!(matches!(result[3].text, Cow::Owned(_)));
}

#[test]
fn recorded_writers_match_exports_and_only_clear_flushed_output() {
    use std::io::{self, Write};
    struct Sink<F>(Vec<u8>, F);
    impl<F: FnMut() -> io::Result<()>> Write for Sink<F> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.1()
        }
    }
    let console = Console::builder()
        .record(true)
        .file(Box::new(io::sink()))
        .build();
    console.print("[bold]ready[/]");
    let html = console.export_html(false);
    let mut failing = Sink(Vec::new(), || {
        console.print_plain("during flush");
        Err(io::Error::other("flush failed"))
    });
    assert!(
        console
            .write_recorded_html(&mut failing, &ExportHtmlOptions::default())
            .is_err()
    );
    assert_eq!(failing.0, html.as_bytes());
    assert_eq!(
        console.export_recorded_text(false, false),
        "ready\nduring flush\n"
    );

    let svg = console.export_svg(false);
    let mut output = Sink(Vec::new(), || {
        console.print_plain("next");
        Ok(())
    });
    console
        .write_recorded_svg(
            &mut output,
            &ExportSvgOptions {
                clear: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(output.0, svg.as_bytes());
    assert_eq!(console.export_recorded_text(false, false), "next\n");

    let mut nested = Sink(Vec::new(), || {
        assert_eq!(console.export_recorded_text(true, false), "next\n");
        console.begin_capture();
        console.print_plain("new session");
        Ok(())
    });
    let expected = console.export_recorded_text(false, true);
    console
        .write_recorded_text(&mut nested, true, true)
        .unwrap();
    assert_eq!(nested.0, expected.as_bytes());
    assert_eq!(console.export_recorded_text(false, false), "new session\n");
    console.end_capture();
    assert_eq!(
        console
            .write_recorded_text(&mut io::sink(), false, false)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
}

#[test]
fn html_export_preserves_literal_template_fields_and_escapes_link_attributes() {
    let console = Console::builder()
        .record(true)
        .file(Box::new(std::io::sink()))
        .build();
    let content = "<tag> {stylesheet} {foreground} {background} {code}";
    let link = "https://example.test/?q=\"quoted\"&literal=&copy;#{background}";
    console.print_segments(&[Segment::styled(content, Style::new().bold().link(link))]);

    for inline_styles in [false, true] {
        let html = console.export_html_with_options(&ExportHtmlOptions {
            clear: false,
            inline_styles,
            code_format: Some("<main>{code}</main><style>{stylesheet}</style>".into()),
            ..ExportHtmlOptions::default()
        });
        assert!(html.contains("&lt;tag&gt; {stylesheet} {foreground} {background} {code}"));
        assert!(html.contains(
            "href=\"https://example.test/?q=&quot;quoted&quot;&amp;literal=&amp;copy;#{background}\""
        ));
        assert!(html.contains("font-weight: bold"));
        assert!(!html.contains("href=\"https://example.test/?q=\"quoted\""));
    }
}

#[test]
fn svg_remains_valid_xml_for_raw_recordings_and_titles() {
    let console = Console::builder()
        .record(true)
        .width(80)
        .file(Box::new(std::io::sink()))
        .build();
    let forbidden: String = (0..32u8)
        .filter(|byte| !matches!(*byte, 9 | 10 | 13))
        .map(char::from)
        .collect();
    let payload = format!("A{forbidden}界 &<\u{fffe}X\u{ffff}");
    console.print_segments(&[Segment::styled(payload.clone(), Style::new().bold())]);
    let options = ExportSvgOptions {
        clear: false,
        title: format!("Title{forbidden}\t🐱"),
        ..Default::default()
    };
    let svg = console.export_svg_with_options(&options);
    assert!(svg.contains(">A界&#160;&amp;&lt;�X�</text>"));
    assert!(svg.contains(">Title\t🐱</text>"));
    assert!(
        !svg.contains(|ch: char| forbidden.contains(ch) || matches!(ch, '\u{fffe}' | '\u{ffff}'))
    );
    let mut written = Vec::new();
    console.write_recorded_svg(&mut written, &options).unwrap();
    assert_eq!(written, svg.as_bytes());
    assert_eq!(console.export_recorded_text(false, false), payload);
}

#[test]
fn svg_export_preserves_template_fields_in_titles_and_recorded_text() {
    let console = Console::builder()
        .record(true)
        .width(80)
        .file(Box::new(std::io::sink()))
        .build();
    console.print_segments(&[Segment::plain("{lines} {matrix} {styles}")]);
    let svg = console.export_svg_with_options(&ExportSvgOptions {
        title: "{matrix} {lines} {backgrounds}".into(),
        unique_id: Some("literal-fields".into()),
        ..ExportSvgOptions::default()
    });
    assert!(svg.contains(">{matrix}&#160;{lines}&#160;{backgrounds}</text>"));
    assert!(svg.contains(">{lines}&#160;{matrix}&#160;{styles}</text>"));
}

#[test]
fn svg_export_uses_terminal_cells_for_unicode_geometry() {
    let console = Console::builder()
        .record(true)
        .width(10)
        .file(Box::new(std::io::sink()))
        .build();
    console.print_segments(&[
        Segment::styled(
            "界",
            Style::new().bold().bgcolor(Color::parse("blue").unwrap()),
        ),
        Segment::styled("e\u{301}", Style::new().italic()),
        Segment::plain("Z"),
    ]);
    let svg = console.export_svg_with_options(&ExportSvgOptions {
        unique_id: Some("geometry".into()),
        font_aspect_ratio: 0.5,
        code_format: Some("{matrix}|{backgrounds}".into()),
        ..ExportSvgOptions::default()
    });
    assert!(svg.contains(
        "x=\"0\" y=\"20\" textLength=\"20\" clip-path=\"url(#geometry-line-0)\">界</text>"
    ));
    assert!(svg.contains(
        "x=\"20\" y=\"20\" textLength=\"10\" clip-path=\"url(#geometry-line-0)\">e\u{301}</text>"
    ));
    assert!(svg.contains(
        "x=\"30\" y=\"20\" textLength=\"10\" clip-path=\"url(#geometry-line-0)\">Z</text>"
    ));
    assert!(svg.contains("x=\"0\" y=\"1.5\" width=\"20\""));
}

#[test]
fn svg_export_defines_every_referenced_clip_path_without_a_final_newline() {
    let references = regex::Regex::new(r#"clip-path="url\(#([^)]*)\)""#).unwrap();
    for content in ["", "one", "one\ntwo", "one\n\ntwo", "one\n", "\n\n"] {
        let console = Console::builder()
            .record(true)
            .file(Box::new(std::io::sink()))
            .build();
        console.print_segments(&[Segment::plain(content)]);
        let svg = console.export_svg_with_options(&ExportSvgOptions {
            unique_id: Some("clips".into()),
            ..ExportSvgOptions::default()
        });
        for reference in references.captures_iter(&svg) {
            assert!(
                svg.contains(&format!("<clipPath id=\"{}\">", &reference[1])),
                "undefined clip path {} for {content:?}",
                &reference[1]
            );
        }
    }
}

#[test]
fn svg_export_encodes_identifiers_for_xml_css_and_fragment_references() {
    let console = Console::builder()
        .record(true)
        .file(Box::new(std::io::sink()))
        .build();
    console.print_segments(&[Segment::plain("identifier test")]);
    let ids =
        regex::Regex::new(r#"<clipPath id="([A-Za-z_][A-Za-z0-9_-]*)-clip-terminal">"#).unwrap();
    for id in [
        "",
        "9 terminal",
        "quote\"&<tag>",
        "a} .injected {",
        "日本語",
    ] {
        let svg = console.export_svg_with_options(&ExportSvgOptions {
            clear: false,
            unique_id: Some(id.into()),
            ..ExportSvgOptions::default()
        });
        let safe_id = ids
            .captures(&svg)
            .expect("export must use an identifier valid in both XML and CSS")[1]
            .to_owned();
        assert!(svg.contains(&format!(".{safe_id}-matrix {{")));
        assert!(svg.contains(&format!("class=\"{safe_id}-matrix\"")));
        assert!(svg.contains(&format!("clip-path=\"url(#{safe_id}-line-0)\"")));
        assert!(svg.contains(&format!("<clipPath id=\"{safe_id}-line-0\">")));
    }
}

#[test]
fn svg_export_normalizes_invalid_geometry_options() {
    let console = Console::builder()
        .record(true)
        .width(0)
        .file(Box::new(std::io::sink()))
        .build();
    let options = ExportSvgOptions {
        clear: false,
        unique_id: Some("empty-width".into()),
        code_format: Some("{terminal_width}|{char_width}|{width}".into()),
        ..ExportSvgOptions::default()
    };
    let expected = console.export_svg_with_options(&options);
    assert_eq!(expected, "0|12.2|18");
    for ratio in [
        0.0,
        -1.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MAX,
    ] {
        let actual = console.export_svg_with_options(&ExportSvgOptions {
            font_aspect_ratio: ratio,
            ..options.clone()
        });
        assert_eq!(actual, expected, "invalid font aspect ratio: {ratio}");
    }
}

#[test]
fn recorded_transcript_exports_plain_and_styled_output_even_to_a_pipe() {
    let console = Console::builder()
        .record(true)
        .force_terminal(false)
        .file(Box::new(std::io::sink()))
        .build();
    let style = Style::new().bold().link("https://example.test/Report");
    console.print_segments(&[
        Segment::styled("界", style.clone()),
        Segment::control(vec![ControlCode::new(ControlType::Home)]),
        Segment::plain("\n"),
    ]);
    assert_eq!(console.export_recorded_text(false, false), "界\n");
    assert!(console.export_html(false).contains("Report"));
    assert_eq!(
        console.export_recorded_text(true, true),
        format!("{}\n", style.render("界", ColorSystem::TrueColor))
    );
    assert_eq!(console.export_recorded_text(false, false), "");
    console.print_plain("next page");
    assert_eq!(console.export_recorded_text(true, false), "next page\n");
}

fn export_html_inline(console: &Console, clear: bool) -> String {
    console.export_html_with_options(&ExportHtmlOptions {
        clear,
        inline_styles: true,
        ..ExportHtmlOptions::default()
    })
}

fn export_html_stylesheet(console: &Console, clear: bool) -> String {
    console.export_html_with_options(&ExportHtmlOptions {
        clear,
        inline_styles: false,
        ..ExportHtmlOptions::default()
    })
}

#[test]
fn export_fidelity_html_templates_preserve_literal_tokens_in_recorded_text() {
    let console = Console::builder()
        .record(true)
        .force_terminal(false)
        .file(Box::new(std::io::sink()))
        .build();
    let source = "{code}|{stylesheet}|{foreground}|{background}|{unknown}";
    console.print_segments(&[Segment::plain(source)]);

    for inline_styles in [false, true] {
        let html = console.export_html_with_options(&ExportHtmlOptions {
            clear: false,
            inline_styles,
            code_format: Some(
                "<style>.example { color: {foreground}; }</style><pre>{code}</pre>|{code}|{unknown}|{"
                    .to_owned(),
            ),
            ..ExportHtmlOptions::default()
        });
        assert_eq!(
            html,
            format!(
                "<style>.example {{ color: #000000; }}</style><pre>{source}</pre>|{source}|{{unknown}}|{{"
            ),
            "template values must not be parsed as another template"
        );
        assert!(console.export_html(false).contains(source));
    }
}

#[test]
fn export_fidelity_html_hyperlinks_escape_attributes_without_changing_targets() {
    let console = Console::builder()
        .record(true)
        .force_terminal(false)
        .file(Box::new(std::io::sink()))
        .build();
    console.print_segments(&[Segment::styled(
        "<Open & inspect>",
        Style::new()
            .bold()
            .link("https://example.test/?q=\"quoted\"&raw=<value>&template={background}"),
    )]);

    for inline_styles in [false, true] {
        let html = console.export_html_with_options(&ExportHtmlOptions {
            clear: false,
            inline_styles,
            code_format: Some("{code}".to_owned()),
            ..ExportHtmlOptions::default()
        });
        assert!(html.contains(
            "href=\"https://example.test/?q=&quot;quoted&quot;&amp;raw=&lt;value&gt;&amp;template={background}\""
        ));
        assert!(html.contains("&lt;Open &amp; inspect&gt;"));
        assert_eq!(html.matches("<a ").count(), 1);
        assert_eq!(html.matches("</a>").count(), 1);
    }
}

#[test]
fn export_fidelity_svg_templates_preserve_literal_tokens_in_text_and_titles() {
    let console = Console::builder()
        .width(160)
        .record(true)
        .force_terminal(false)
        .file(Box::new(std::io::sink()))
        .build();
    let source = "{lines}|{matrix}|{backgrounds}|{styles}|{width}|{unknown}";
    console.print_segments(&[Segment::plain(source)]);
    let svg = console.export_svg_with_options(&ExportSvgOptions {
        clear: false,
        title: "{lines}{matrix}&<title>".to_owned(),
        unique_id: Some("literal-tokens".to_owned()),
        ..ExportSvgOptions::default()
    });
    assert!(svg.contains(&format!(">{source}</text>")));
    assert!(svg.contains(">{lines}{matrix}&amp;&lt;title&gt;</text>"));
    assert!(svg.contains("viewBox=\"0 0 "));

    let custom = console.export_svg_with_options(&ExportSvgOptions {
        code_format: Some("{char_width}|{matrix}|{matrix}|{unknown}".to_owned()),
        font_aspect_ratio: 1.0,
        ..ExportSvgOptions::default()
    });
    assert!(custom.starts_with("20|<text "));
    assert_eq!(custom.matches(&format!(">{source}</text>")).count(), 2);
    assert!(custom.ends_with("|{unknown}"));
}

#[test]
fn export_fidelity_svg_text_geometry_uses_terminal_cells() {
    for (source, expected_length) in [
        ("界", 40),
        ("e\u{301}", 20),
        ("a界e\u{301}", 80),
        ("😀", 40),
    ] {
        let console = Console::builder()
            .width(20)
            .record(true)
            .force_terminal(false)
            .file(Box::new(std::io::sink()))
            .build();
        console.print_segments(&[Segment::styled(
            source,
            Style::new().bgcolor(Color::parse("red").unwrap()),
        )]);
        let svg = console.export_svg_with_options(&ExportSvgOptions {
            font_aspect_ratio: 1.0,
            code_format: Some("{matrix}{backgrounds}".to_owned()),
            ..ExportSvgOptions::default()
        });
        assert!(
            svg.contains(&format!(
                "x=\"0\" y=\"20\" textLength=\"{expected_length}\""
            )),
            "wrong terminal-cell geometry for {source:?}: {svg}"
        );
        assert!(svg.contains(&format!("x=\"0\" y=\"1.5\" width=\"{expected_length}\"")));
    }
}

#[test]
fn export_fidelity_svg_styled_runs_share_cell_geometry() {
    let console = Console::builder()
        .width(20)
        .record(true)
        .force_terminal(false)
        .file(Box::new(std::io::sink()))
        .build();
    console.print_segments(&[
        Segment::styled("界", Style::new().bold()),
        Segment::styled("e\u{301}", Style::new().italic()),
        Segment::plain("X"),
    ]);
    let svg = console.export_svg_with_options(&ExportSvgOptions {
        font_aspect_ratio: 1.0,
        code_format: Some("{matrix}".to_owned()),
        ..ExportSvgOptions::default()
    });
    assert!(svg.contains("x=\"0\" y=\"20\" textLength=\"40\""));
    assert!(svg.contains("x=\"40\" y=\"20\" textLength=\"20\""));
    assert!(svg.contains("x=\"60\" y=\"20\" textLength=\"20\""));
}

#[test]
fn export_fidelity_svg_defines_clipping_for_every_referenced_line() {
    let clip_reference = regex::Regex::new(r#"clip-path="url\(#([^)]*)\)""#).unwrap();
    for source in ["one", "one\ntwo", "one\ntwo\n", ""] {
        let console = Console::builder()
            .width(20)
            .record(true)
            .force_terminal(false)
            .file(Box::new(std::io::sink()))
            .build();
        console.print_segments(&[Segment::plain(source)]);
        let svg = console.export_svg_with_options(&ExportSvgOptions {
            unique_id: Some("complete-lines".to_owned()),
            ..ExportSvgOptions::default()
        });
        for (line_no, line) in source.lines().enumerate() {
            assert!(svg.contains(&format!(
                "clip-path=\"url(#complete-lines-line-{line_no})\">{line}</text>"
            )));
        }
        for reference in clip_reference.captures_iter(&svg) {
            let id = &reference[1];
            assert!(
                svg.contains(&format!("<clipPath id=\"{id}\">")),
                "undefined clip {id:?} when exporting {source:?}"
            );
        }
    }
}

// =============================================================================
// HTML Export: Basic Structure
// =============================================================================

/// Test: export_html produces valid HTML5 document structure.
#[test]
fn test_export_html_document_structure() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("Hello, World!");
    let html = export_html_stylesheet(&console, true);

    assert!(
        html.starts_with("<!DOCTYPE html>"),
        "Should start with DOCTYPE"
    );
    assert!(html.contains("<html>"), "Should contain <html> tag");
    assert!(html.contains("<head>"), "Should contain <head> tag");
    assert!(
        html.contains("<meta charset=\"UTF-8\">"),
        "Should have UTF-8 charset"
    );
    assert!(html.contains("<body>"), "Should contain <body> tag");
    assert!(html.contains("</body>"), "Should close body");
    assert!(html.contains("</html>"), "Should close html");
}

/// Test: export_html wraps content in monospace pre block.
#[test]
fn test_export_html_pre_wrapper() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(false)
        // Keep this test focused on HTML escaping (not ReprHighlighter behavior).
        .highlight(false)
        .build();

    console.begin_capture();
    console.print("test content");
    let html = export_html_stylesheet(&console, false);

    assert!(
        html.contains("<pre style=\"font-family:Menlo"),
        "Should have Rich monospace pre wrapper"
    );
    assert!(html.contains("<code style=\"font-family:inherit\">"));
}

/// Test: export_html contains plain text content.
#[test]
fn test_export_html_text_content() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(false)
        .highlight(false)
        .build();

    console.begin_capture();
    console.print("Simple plain text");
    let html = export_html_stylesheet(&console, true);

    assert!(
        html.contains("Simple plain text"),
        "HTML should contain the text content"
    );
}

// =============================================================================
// HTML Export: Styled Content
// =============================================================================

/// Test: bold text generates font-weight CSS in HTML.
#[test]
fn test_export_html_bold_style() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[bold]Bold text[/]");
    let html = export_html_inline(&console, true);

    assert!(
        html.contains("font-weight: bold"),
        "Bold text should produce font-weight: bold CSS, got: {html}"
    );
    assert!(html.contains("Bold text"), "Should contain the text");
}

/// Test: italic text generates font-style CSS.
#[test]
fn test_export_html_italic_style() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[italic]Italic text[/]");
    let html = export_html_inline(&console, true);

    assert!(
        html.contains("font-style: italic"),
        "Italic text should produce font-style: italic CSS"
    );
}

/// Test: underline text generates text-decoration CSS.
#[test]
fn test_export_html_underline_style() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[underline]Underlined[/]");
    let html = export_html_inline(&console, true);

    assert!(
        html.contains("text-decoration: underline"),
        "Underlined text should produce text-decoration: underline CSS"
    );
}

/// Test: strikethrough text generates line-through CSS.
#[test]
fn test_export_html_strike_style() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[strike]Struck out[/]");
    let html = export_html_inline(&console, true);

    assert!(
        html.contains("text-decoration: line-through"),
        "Strikethrough text should produce text-decoration: line-through CSS"
    );
}

/// Test: dim text blends toward background (Rich parity), not opacity hacks.
#[test]
fn test_export_html_dim_style() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[dim]Dimmed text[/]");
    let html = export_html_inline(&console, true);

    assert!(
        html.contains("color: #7f7f7f"),
        "Dim text should blend toward background (black on white -> #7f7f7f)"
    );
}

// =============================================================================
// HTML Export: Color Preservation
// =============================================================================

/// Test: colored text produces CSS color property with hex value.
#[test]
fn test_export_html_foreground_color() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[red]Red text[/]");
    let html = export_html_inline(&console, true);

    assert!(
        html.contains("color: #800000"),
        "Named ANSI red should map via DEFAULT_TERMINAL_THEME (#800000)"
    );
    assert!(html.contains("Red text"), "Should contain the text content");
}

/// Test: background color produces CSS background-color property.
#[test]
fn test_export_html_background_color() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[on red]Highlighted[/]");
    let html = export_html_inline(&console, true);

    assert!(
        html.contains("background-color: #800000"),
        "Named ANSI red background should map via DEFAULT_TERMINAL_THEME (#800000)"
    );
}

/// Test: combined foreground and background colors are preserved.
#[test]
fn test_export_html_fg_and_bg_colors() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[white on blue]Colored box[/]");
    let html = export_html_inline(&console, true);

    assert!(html.contains("color: #c0c0c0"), "Should have themed white");
    assert!(
        html.contains("background-color: #000080"),
        "Should have themed blue background"
    );
    assert!(html.contains("Colored box"));
}

/// Test: reverse style swaps foreground and background in CSS.
#[test]
fn test_export_html_reverse_style() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[reverse red]Reversed[/]");
    let html = export_html_inline(&console, true);

    // When reversed, the foreground color (red) should become background-color
    assert!(
        html.contains("background-color: #800000"),
        "Reverse should swap colors, producing themed background-color"
    );
}

// =============================================================================
// HTML Export: Inline CSS (span elements)
// =============================================================================

/// Test: styled text wraps in span with inline CSS.
#[test]
fn test_export_html_span_with_inline_css() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[bold italic]Styled[/]");
    let html = export_html_inline(&console, true);

    assert!(
        html.contains("<span style=\""),
        "Styled text should be wrapped in <span> with inline style"
    );
    assert!(html.contains("font-weight: bold"));
    assert!(html.contains("font-style: italic"));
}

/// Test: unstyled text is not wrapped in span.
#[test]
fn test_export_html_no_span_for_unstyled() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(false)
        .highlight(false)
        .build();

    console.begin_capture();
    console.print("Plain text only");
    let html = export_html_stylesheet(&console, true);

    // Plain text should be present, and stylesheet-mode export should not inline styles.
    assert!(html.contains("Plain text only"));
    assert!(
        !html.contains("<span style=\""),
        "Stylesheet-mode export should not generate inline styles"
    );
}

// =============================================================================
// HTML Export: Hyperlinks
// =============================================================================

/// Test: hyperlink produces <a> tag in HTML export.
#[test]
fn test_export_html_hyperlink() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    let style = Style::new().bold().link("https://example.com");
    let mut text = Text::new("Click here");
    text.stylize_all(style);

    console.begin_capture();
    console.print_text(&text);
    let html = export_html_inline(&console, true);

    assert!(
        html.contains("<a href=\"https://example.com\""),
        "Hyperlink should produce <a> tag with href"
    );
    assert!(html.contains("Click here"), "Should contain link text");
}

// =============================================================================
// HTML Export: Entity Escaping
// =============================================================================

/// Test: HTML special characters are escaped.
#[test]
fn test_export_html_entity_escaping() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(false)
        .highlight(false)
        .build();

    console.begin_capture();
    console.print("<script>alert('xss')</script>");
    let html = export_html_inline(&console, true);

    assert!(
        !html.contains("<script>"),
        "Raw <script> tags should be escaped"
    );
    assert!(
        html.contains("&lt;script&gt;"),
        "< and > should be escaped to &lt; and &gt;"
    );
    assert!(
        html.contains("alert('xss')"),
        "Single quotes are preserved (Rich parity)"
    );
}

/// Test: ampersands are properly escaped.
#[test]
fn test_export_html_ampersand_escaping() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(false)
        .build();

    console.begin_capture();
    console.print("AT&T Corporation");
    let html = export_html_inline(&console, true);

    assert!(
        html.contains("AT&amp;T Corporation"),
        "Ampersands should be escaped to &amp;"
    );
}

// =============================================================================
// HTML Export: Complex Content
// =============================================================================

/// Test: Text renderable with spans exports correctly.
#[test]
fn test_export_html_text_renderable() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(true)
        .build();

    let mut text = Text::new("Hello World");
    text.stylize(0, 5, Style::new().bold());

    console.begin_capture();
    console.print_text(&text);
    let html = export_html_inline(&console, true);

    assert!(html.contains("Hello"), "Should contain 'Hello'");
    assert!(html.contains("World"), "Should contain 'World'");
    assert!(
        html.contains("font-weight: bold"),
        "Bold span should be in HTML"
    );
}

/// Test: multiple print calls accumulate in export buffer.
#[test]
fn test_export_html_multiple_prints() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(false)
        .build();

    console.begin_capture();
    console.print("First line");
    console.print("Second line");
    console.print("Third line");
    let html = export_html_inline(&console, true);

    assert!(html.contains("First line"));
    assert!(html.contains("Second line"));
    assert!(html.contains("Third line"));
}

// =============================================================================
// HTML Export: Clear Parameter
// =============================================================================

/// Test: export_html(true) clears the buffer.
#[test]
fn test_export_html_clear_true() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(false)
        .build();

    console.begin_capture();
    console.print("Content to clear");
    let html1 = export_html_inline(&console, true); // clear=true

    // After clearing, next export should not contain the previous content
    let html2 = export_html_inline(&console, false);

    assert!(html1.contains("Content to clear"));
    assert!(
        !html2.contains("Content to clear"),
        "After clear=true, buffer should be empty"
    );
}

/// Test: export_html(false) preserves the buffer.
#[test]
fn test_export_html_clear_false() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(false)
        .build();

    console.begin_capture();
    console.print("Persistent content");
    let html1 = export_html_inline(&console, false); // clear=false
    let html2 = export_html_inline(&console, false); // clear=false again

    assert!(html1.contains("Persistent content"));
    assert!(
        html2.contains("Persistent content"),
        "Without clear, buffer should be preserved"
    );
}

// =============================================================================
// SVG Export: Basic Structure
// =============================================================================

/// Test: export_svg produces valid SVG document.
#[test]
fn test_export_svg_document_structure() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(false)
        .build();

    console.begin_capture();
    console.print("SVG content");
    let svg = console.export_svg(true);

    assert!(
        svg.starts_with("<svg class=\"rich-terminal\""),
        "Should start with Rich SVG wrapper"
    );
    assert!(
        svg.contains("xmlns=\"http://www.w3.org/2000/svg\""),
        "Should have SVG namespace"
    );
    assert!(
        svg.contains("Generated with Rich"),
        "Should include Rich generator comment"
    );
    assert!(svg.contains("</svg>"), "Should close SVG tag");
}

/// Test: SVG uses a viewBox (Rich parity).
#[test]
fn test_export_svg_dimensions() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(false)
        .build();

    console.begin_capture();
    console.print("Test");
    let svg = console.export_svg(true);

    assert!(
        svg.contains("viewBox=\"0 0 "),
        "SVG should include a viewBox"
    );
}

// =============================================================================
// SVG Export: Content and Styles
// =============================================================================

/// Test: SVG contains styled content via `<text>` nodes + CSS classes.
#[test]
fn test_export_svg_styled_content() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[bold]Bold in SVG[/]");
    let svg = console.export_svg(true);

    assert!(
        svg.contains("Bold") && svg.contains("SVG"),
        "SVG should contain text content"
    );
    assert!(
        svg.contains("font-weight: bold"),
        "Bold should be represented in generated CSS"
    );
    assert!(svg.contains("<text "), "Should render text nodes");
}

/// Test: SVG preserves colors from styled content.
#[test]
fn test_export_svg_color_preservation() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[red on blue]Colorful[/]");
    let svg = console.export_svg(true);

    assert!(svg.contains("fill: #"), "SVG should include fill CSS rules");
    assert!(
        svg.contains("<rect fill=\""),
        "SVG should draw background rects"
    );
    assert!(svg.contains("Colorful"), "SVG should contain text content");
}

// =============================================================================
// SVG Export: Clear Parameter
// =============================================================================

/// Test: export_svg(true) clears the buffer.
#[test]
fn test_export_svg_clear_true() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(false)
        .build();

    console.begin_capture();
    console.print("SVG clear test");
    let svg1 = console.export_svg(true);
    let svg2 = console.export_svg(false);

    assert!(svg1.contains("SVG clear test") || svg1.contains("SVG&#160;clear&#160;test"));
    assert!(
        !svg2.contains("SVG clear test") && !svg2.contains("SVG&#160;clear&#160;test"),
        "Buffer should be cleared after export_svg(true)"
    );
}

// =============================================================================
// Export Text (Plain)
// =============================================================================

/// Test: export_text strips ANSI codes and returns plain text.
#[test]
fn test_export_text_plain() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    let text = console.export_text("[bold]Hello[/] World");

    // Should contain the text without markup tags
    assert!(text.contains("Hello"), "Should contain 'Hello'");
    assert!(text.contains("World"), "Should contain 'World'");
    assert!(!text.contains("[bold]"), "Should not contain markup tags");
    assert!(!text.contains("[/]"), "Should not contain closing tags");
}

/// Test: export_renderable_text works with Text object.
#[test]
fn test_export_renderable_text() {
    init_test_logging();

    let console = Console::builder().width(80).force_terminal(true).build();

    let text = Text::new("Renderable export test");
    let exported = console.export_renderable_text(&text);

    assert!(
        exported.contains("Renderable export test"),
        "Should contain the text content"
    );
}

// =============================================================================
// Round-trip Validation
// =============================================================================

/// Test: HTML export → parse → verify content preserved.
#[test]
fn test_export_html_roundtrip_content_preserved() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("Line 1: [bold]Bold text[/]");
    console.print("Line 2: [italic]Italic text[/]");
    console.print("Line 3: Plain text");

    let html = export_html_inline(&console, true);

    // Verify all content is present
    assert!(html.contains("Bold text"));
    assert!(html.contains("Italic text"));
    assert!(html.contains("Plain text"));

    // Verify styles are preserved
    assert!(html.contains("font-weight: bold"));
    assert!(html.contains("font-style: italic"));

    // Verify document is well-formed
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("</body>"));
    assert!(html.contains("</html>"));
}

/// Test: HTML and SVG from same session have consistent content.
#[test]
fn test_export_html_svg_consistency() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[bold red]Important message[/]");

    let html = export_html_inline(&console, false);
    let svg = console.export_svg(false);

    // Both should contain the same text
    assert!(html.contains("Important message"));
    assert!(svg.contains("Important message") || svg.contains("Important&#160;message"));

    // Both should have the same styling
    assert!(html.contains("font-weight: bold"));
    assert!(svg.contains("font-weight: bold"));
}

// =============================================================================
// Complex Content Export
// =============================================================================

/// Test: Table renderable can be exported to HTML.
#[test]
fn test_export_html_table() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(true)
        .build();

    use rich_rust::renderables::table::{Cell, Column, Row};

    let mut table = Table::new();
    table.add_column(Column::new("Name"));
    table.add_column(Column::new("Value"));
    table.add_row(Row::new(vec![Cell::new("Alpha"), Cell::new("100")]));
    table.add_row(Row::new(vec![Cell::new("Beta"), Cell::new("200")]));

    console.begin_capture();
    console.print_renderable(&table);
    let html = export_html_inline(&console, true);

    assert!(html.contains("Alpha"), "Table data should be in HTML");
    assert!(html.contains("Beta"), "Table data should be in HTML");
    assert!(html.contains("100"), "Table values should be in HTML");
    assert!(html.contains("200"), "Table values should be in HTML");
}

/// Test: Panel renderable can be exported to HTML.
#[test]
fn test_export_html_panel() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    let panel = Panel::from_text("Panel content").title("My Panel");

    console.begin_capture();
    console.print_renderable(&panel);
    let html = export_html_inline(&console, true);

    assert!(
        html.contains("Panel content"),
        "Panel body should be in HTML"
    );
    assert!(html.contains("My Panel"), "Panel title should be in HTML");
}

/// Test: Rule renderable can be exported to HTML.
#[test]
fn test_export_html_rule() {
    init_test_logging();

    let console = Console::builder()
        .width(40)
        .force_terminal(true)
        .markup(false)
        .build();

    let rule = Rule::new();

    console.begin_capture();
    console.print_renderable(&rule);
    let html = export_html_inline(&console, true);

    // Rule should produce some content (horizontal line characters)
    assert!(
        html.len() > 100,
        "Rule export should produce substantial HTML, got {} bytes",
        html.len()
    );
}

/// Test: Mixed styled content combined in one export.
#[test]
fn test_export_html_combined_styles() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[bold]Bold[/] [italic]Italic[/] [underline]Underline[/] [dim]Dim[/]");
    let html = export_html_inline(&console, true);

    assert!(html.contains("font-weight: bold"));
    assert!(html.contains("font-style: italic"));
    assert!(html.contains("text-decoration: underline"));
    assert!(html.contains("color: #7f7f7f"));
}

// =============================================================================
// Empty / Edge Cases
// =============================================================================

/// Test: export_html with no content produces minimal document.
#[test]
fn test_export_html_empty_content() {
    init_test_logging();

    let console = Console::builder().width(80).force_terminal(true).build();

    console.begin_capture();
    // Don't print anything
    let html = export_html_stylesheet(&console, true);

    // Should still produce valid HTML structure
    assert!(html.contains("<!DOCTYPE html>"));
    assert!(html.contains("<pre style=\"font-family:Menlo"));
    assert!(html.contains("</html>"));
}

/// Test: export_svg with no content produces minimal SVG.
#[test]
fn test_export_svg_empty_content() {
    init_test_logging();

    let console = Console::builder().width(80).force_terminal(true).build();

    console.begin_capture();
    let svg = console.export_svg(true);

    assert!(svg.starts_with("<svg"));
    assert!(svg.contains("</svg>"));
}

/// Test: begin_capture / end_capture lifecycle.
#[test]
fn test_capture_lifecycle() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(false)
        .build();

    // Before capture, export should be empty
    console.begin_capture();
    let html_before = export_html_inline(&console, false);
    assert!(!html_before.contains("should not appear"));

    // Print during capture
    console.print("Captured content");
    let html_during = export_html_inline(&console, false);
    assert!(html_during.contains("Captured content"));

    // End capture returns segments
    let segments = console.end_capture();
    assert!(!segments.is_empty(), "end_capture should return segments");
}

/// Test: export_text without markup does not insert tags.
#[test]
fn test_export_text_no_markup() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(false)
        .build();

    let text = console.export_text("Hello <World> & Friends");
    assert!(
        text.contains("Hello <World> & Friends"),
        "Plain export should preserve special chars as-is"
    );
}

// =============================================================================
// File Output Verification
// =============================================================================

/// Test: export_html output can be written to a file and read back.
#[test]
fn test_export_html_file_roundtrip() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[bold]File export test[/]");
    let html = console.export_html(true);

    // Write to temp file and read back
    let temp_path = std::env::temp_dir().join("rich_rust_export_test.html");
    std::fs::write(&temp_path, &html).expect("write HTML file");
    let read_back = std::fs::read_to_string(&temp_path).expect("read HTML file");

    assert_eq!(html, read_back, "File content should match export output");
    assert!(read_back.contains("File export test"));
    assert!(read_back.starts_with("<!DOCTYPE html>"));

    let _ = std::fs::remove_file(&temp_path);
}

/// Test: export_svg output can be written to a file and read back.
#[test]
fn test_export_svg_file_roundtrip() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .markup(true)
        .build();

    console.begin_capture();
    console.print("[italic]SVG file test[/]");
    let svg = console.export_svg(true);

    let temp_path = std::env::temp_dir().join("rich_rust_export_test.svg");
    std::fs::write(&temp_path, &svg).expect("write SVG file");
    let read_back = std::fs::read_to_string(&temp_path).expect("read SVG file");

    assert_eq!(svg, read_back, "File content should match export output");
    assert!(read_back.contains("SVG file test") || read_back.contains("SVG&#160;file&#160;test"));
    assert!(read_back.contains("<svg"));

    let _ = std::fs::remove_file(&temp_path);
}
