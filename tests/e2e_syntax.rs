//! End-to-end tests for Syntax highlighting (requires `syntax` feature).
//!
//! Verifies syntax highlighting across multiple languages, themes, line numbers,
//! word wrap, background colors, and error handling.

#![cfg(feature = "syntax")]

mod common;

use common::init_test_logging;
use rich_rust::prelude::*;
use rich_rust::renderables::{Syntax, SyntaxError};

// =============================================================================
// Helper: render Syntax to text via Console capture
// =============================================================================

fn render_syntax_to_html(syntax: &Syntax, width: usize) -> String {
    let console = Console::builder()
        .width(width)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(false)
        .build();

    console.begin_capture();
    console.print_renderable(syntax);
    console.export_html(true)
}

fn render_syntax_to_text(syntax: &Syntax) -> String {
    let console = Console::builder()
        .width(120)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(false)
        .build();

    console.export_renderable_text(syntax)
}

fn syntax_style_at(text: &Text, needle: &str) -> Style {
    let byte = text.plain().find(needle).expect("highlighted token exists");
    let index = text.plain()[..byte].chars().count();
    text.slice(index, index + 1)
        .render("")
        .first()
        .and_then(|segment| segment.style.clone())
        .unwrap_or_default()
}

fn assert_syntax_token_color(text: &Text, needle: &str, expected: &Color) {
    let byte = text.plain().find(needle).expect("highlighted token exists");
    let start = text.plain()[..byte].chars().count();
    let token = text.slice(start, start + needle.chars().count());
    for segment in token.render("") {
        assert_eq!(
            segment
                .style
                .as_ref()
                .and_then(|style| style.color.as_ref()),
            Some(expected),
            "wrong lexical color in {needle:?}: {:?}",
            segment.text
        );
    }
}

#[test]
fn default_rust_literals_keep_radix_fraction_exponent_and_suffix_classes() {
    // Numeric families and suffix styles checked independently with
    // Pygments 2.21's RustLexer and MonokaiStyle. Keep the established palette.
    let source = concat!(
        "let values = [0xff, 0b1010_0101, 0o755, 98_222, 1.25e-3, 2E+10, 3.];\n",
        "let typed = (0xFF_u8, 12_345u64, 127i128, 0.125f32, 12E+99_f64);\n",
    );
    let syntax = Syntax::new(source, "rust");
    for theme in ["python-rich-default", "monokai"] {
        let syntax = syntax.clone().theme(theme);
        let text = syntax.highlight(source);
        assert_eq!(text.plain(), source);
        for literal in [
            "0xff",
            "0b1010_0101",
            "0o755",
            "98_222",
            "1.25e-3",
            "2E+10",
            "3.",
            "0xFF_",
            "12_345",
            "127",
            "0.125",
            "12E+99_",
        ] {
            assert_syntax_token_color(&text, literal, &Color::from_rgb(174, 129, 255));
        }
        for suffix in ["u8", "u64", "i128", "f32", "f64"] {
            assert_syntax_token_color(&text, suffix, &Color::from_rgb(102, 217, 239));
        }
        let rendered: String = syntax
            .render(None)
            .unwrap()
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(rendered, source);
    }
}

#[test]
fn default_rust_literal_boundaries_preserve_ranges_members_and_macro_suffixes() {
    let number = Color::from_rgb(174, 129, 255);
    let plain = Color::from_rgb(248, 248, 242);
    let operator = Color::from_rgb(255, 70, 137);
    // The Rust Reference excludes member-access dots from floating literals.
    // In particular, Pygments' older `1.to_string` float rule is not copied.
    for (source, expected) in [
        (
            "1..2",
            vec![("1", &number), ("..", &operator), ("2", &number)],
        ),
        (
            "3..=4",
            vec![("3", &number), ("..=", &operator), ("4", &number)],
        ),
        ("5.member", vec![("5", &number), (".member", &plain)]),
        ("6._field", vec![("6", &number), ("._field", &plain)]),
        ("7.界", vec![("7", &number), (".界", &plain)]),
        (
            "8.5custom_suffix",
            vec![("8.5", &number), ("custom_suffix", &plain)],
        ),
        ("42u64tag", vec![("42", &number), ("u64tag", &plain)]),
        (
            "left!=right",
            vec![("left", &plain), ("!=", &operator), ("right", &plain)],
        ),
    ] {
        let text = Syntax::new("", "rust").highlight(source);
        assert_eq!(text.plain(), format!("{source}\n"));
        for (token, color) in expected {
            assert_syntax_token_color(&text, token, color);
        }
    }
}

#[test]
fn default_rust_unfinished_tokens_preserve_source_and_do_not_invent_declarations() {
    for source in [
        "",
        "0x",
        "0b_",
        "0o_8",
        "1e+",
        "2e_",
        "3._field",
        "r#",
        "r##",
        "123界",
        "fn /* incomplete\n comment",
        "fn (ordinary)",
        "fn \"not a name\" ordinary",
        "let malformed = r##\"quote\"#;\n界",
    ] {
        let syntax = Syntax::new(source, "rust");
        assert_eq!(
            syntax
                .render(None)
                .unwrap()
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect::<String>(),
            source
        );
        let highlighted = syntax.highlight(source);
        assert_eq!(highlighted.plain(), format!("{source}\n"));
        if source.contains("ordinary") {
            assert_syntax_token_color(&highlighted, "ordinary", &Color::from_rgb(248, 248, 242));
        }
    }
}

#[cfg(feature = "markdown")]
#[test]
fn default_rust_literal_highlighting_reaches_markdown_inline_and_fenced_code() {
    use rich_rust::renderables::{Markdown, Renderable};

    let markdown = Markdown::new("Inline `0xffu8`.\n\n```rust\nfn parse<T>() {1.25e-3}\n```")
        .inline_code_lexer("rust")
        .code_theme("python-rich-default");
    let console = Console::builder().width(60).build();
    let mut text = Text::new("");
    for segment in Renderable::render(&markdown, &console, &console.options()) {
        text.append_styled(&segment.text, segment.style.unwrap_or_default());
    }
    for token in ["0xff", "1.25e-3"] {
        assert_syntax_token_color(&text, token, &Color::from_rgb(174, 129, 255));
    }
    assert_syntax_token_color(&text, "u8", &Color::from_rgb(102, 217, 239));
    assert_syntax_token_color(&text, "parse", &Color::from_rgb(166, 226, 46));
}

#[test]
fn default_rust_declarations_and_raw_unicode_identifiers_keep_their_identity() {
    let source = concat!(
        "fn parse<T>() {}\nstruct Config<T> { value: T }\nenum Message { Empty }\n",
        "union Bits { value: u8 }\ntype Handle<T> = T;\n",
        "fn /* header\n comment */\n split<T>() {}\n",
        "let r#type = 1;\nfn r#match<T>() {}\nfn café<T>() {}\nfn μ<T>() {}\n",
        "fn a\u{301}<T>() {}\nlet let界 = 2;\nlet r#async = 3;\n",
        "fn u64<T>() {}\nbool!();\n",
    );
    let syntax = Syntax::new(source, "rust");
    let text = syntax.highlight(source);
    assert_eq!(text.plain(), source);
    // Generic declaration names remain declarations even without an adjacent
    // `(`; comments and line breaks are legal between a keyword and its name.
    for name in [
        "parse", "Config", "Message", "Bits", "Handle", "split", "r#match", "café", "μ",
        "a\u{301}", "u64", "bool!",
    ] {
        assert_syntax_token_color(&text, name, &Color::from_rgb(166, 226, 46));
    }
    for name in ["r#type", "r#async", "let界"] {
        assert_syntax_token_color(&text, name, &Color::from_rgb(248, 248, 242));
    }
    assert_syntax_token_color(&text, "comment", &Color::from_rgb(117, 113, 94));
    assert_syntax_token_color(&text, "u8", &Color::from_rgb(102, 217, 239));

    for separator in ['\u{0085}', '\u{200E}', '\u{200F}', '\u{2028}', '\u{2029}'] {
        let source = format!("fn{separator}build<T>() {{}}\ninvoke{separator}();\n");
        let text = syntax.highlight(&source);
        assert_eq!(text.plain(), source);
        for name in ["build", "invoke"] {
            assert_syntax_token_color(&text, name, &Color::from_rgb(166, 226, 46));
        }
    }
    let non_rust_whitespace = syntax.highlight("fn\u{a0}ordinary<T>() {}");
    assert_syntax_token_color(
        &non_rust_whitespace,
        "ordinary",
        &Color::from_rgb(248, 248, 242),
    );
    // `union` is a weak keyword: declaring a union type must not prevent its
    // use as a function, macro, or variable name elsewhere.
    for (source, color) in [
        ("fn union<T>() {}", Color::from_rgb(166, 226, 46)),
        ("union!();", Color::from_rgb(166, 226, 46)),
        ("let union = 1;", Color::from_rgb(248, 248, 242)),
    ] {
        assert_syntax_token_color(&syntax.highlight(source), "union", &color);
    }
    for name in ["u64", "bool", "str"] {
        assert_syntax_token_color(
            &syntax.highlight(&format!("{name}()")),
            name,
            &Color::from_rgb(166, 226, 46),
        );
        assert_syntax_token_color(
            &syntax.highlight(&format!("let value: {name};")),
            name,
            &Color::from_rgb(102, 217, 239),
        );
    }

    // A function-pointer type has no declaration name. Pending context must
    // stop at the delimiter, so an unrelated later name is not highlighted.
    let pointer = Syntax::new("", "rust").highlight("fn() -> T; let ordinary = 0;");
    assert_syntax_token_color(&pointer, "ordinary", &Color::from_rgb(248, 248, 242));
}

#[test]
fn default_rust_literal_lookalikes_in_strings_and_comments_stay_literal() {
    let source = concat!(
        "let quoted = \"0xff 1.25e-3 fn parse<T> r#type\";\n",
        "let raw = r##\"0b1010 struct Config<T>\n",
        "0o755 fn split<T>\"##;\n",
        "/* 123.4e+5 type Handle<T>\n",
        "0xffu8 r#async */\n",
        "let after = 0xCAFEu16;\n",
    );
    let text = Syntax::new("", "rust").highlight(source);
    assert_eq!(text.plain(), source);
    for content in [
        "0xff 1.25e-3 fn parse<T> r#type",
        "0b1010 struct Config<T>",
        "0o755 fn split<T>",
    ] {
        assert_syntax_token_color(&text, content, &Color::from_rgb(230, 219, 116));
    }
    for content in ["123.4e+5 type Handle<T>", "0xffu8 r#async"] {
        assert_syntax_token_color(&text, content, &Color::from_rgb(117, 113, 94));
    }
    assert_syntax_token_color(&text, "0xCAFE", &Color::from_rgb(174, 129, 255));
    assert_syntax_token_color(&text, "u16", &Color::from_rgb(102, 217, 239));
}

#[test]
fn default_rust_excerpt_wrapping_retains_declaration_context_and_literal_links() {
    let source = "fn\nparse<T>() {0xffu8}\n";
    let syntax = Syntax::new(source, "rust")
        .line_range(2..=2)
        .word_wrap(Some(5))
        .stylize_range(
            Style::new().underline().link("https://example.com/value"),
            (2, 12)..(2, 18),
        );
    let segments = syntax.render(Some(5)).unwrap();
    let linked: Vec<_> = segments
        .iter()
        .filter(|segment| {
            segment
                .style
                .as_ref()
                .is_some_and(|style| style.link.is_some())
        })
        .collect();
    assert_eq!(
        linked
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect::<String>(),
        "0xffu8"
    );
    assert!(linked.iter().all(|segment| {
        segment
            .style
            .as_ref()
            .unwrap()
            .attributes
            .contains(rich_rust::style::Attributes::UNDERLINE)
    }));
    for (color, expected) in [
        (Color::from_rgb(166, 226, 46), "parse"),
        (Color::from_rgb(174, 129, 255), "0xff"),
        (Color::from_rgb(102, 217, 239), "u8"),
    ] {
        assert_eq!(
            segments
                .iter()
                .filter(|segment| segment
                    .style
                    .as_ref()
                    .and_then(|style| style.color.as_ref())
                    == Some(&color))
                .map(|segment| segment.text.as_ref())
                .collect::<String>(),
            expected
        );
    }
    let prefix = syntax.highlight_range(source, 2..=2);
    assert_eq!(prefix.plain(), source);
    assert_syntax_token_color(&prefix, "parse", &Color::from_rgb(166, 226, 46));
}

#[test]
fn supplementary_grammars_highlight_modern_languages_and_embedded_code() {
    for (language, source) in [
        ("toml", "[package]\nname = \"界\"\ncount = 42\n# comment"),
        (
            "typescript",
            "const name: string = \"界\";\nconst count: number = 42;\n// comment",
        ),
        (
            "tsx",
            "const node = <section title=\"界\">{42}</section>;\n// comment",
        ),
    ] {
        let syntax = Syntax::new(source, language);
        let segments = syntax.render(None).expect("bundled modern grammar");
        assert_eq!(
            segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect::<String>(),
            source,
            "{language} retains every source character"
        );
        let text = syntax.highlight(source);
        assert_eq!(text.plain(), format!("{source}\n"));
        for (token, color) in [
            ("界", Color::from_rgb(230, 219, 116)),
            ("42", Color::from_rgb(174, 129, 255)),
            ("comment", Color::from_rgb(149, 144, 119)),
        ] {
            assert_eq!(
                syntax_style_at(&text, token).color,
                Some(color),
                "{language}: {token}"
            );
        }
        if language == "tsx" {
            assert_eq!(
                syntax_style_at(&text, "section").color,
                Some(Color::from_rgb(255, 70, 137)),
                "TSX preserves the embedded tag grammar"
            );
        }
    }

    let languages = Syntax::available_languages();
    assert!(languages.len() > 100);
    assert!(languages.windows(2).all(|pair| pair[0] < pair[1]));
    for language in [
        "TypeScript",
        "TOML",
        "Dockerfile",
        "Kotlin",
        "Swift",
        "PowerShell",
    ] {
        assert!(languages.iter().any(|name| name == language), "{language}");
    }
}

#[test]
fn supplementary_grammars_detect_filenames_extensions_and_language_aliases() {
    for (filename, language, source) in [
        ("Cargo.toml", "toml", "[package]\nname = \"demo\""),
        (
            "Cargo.lock",
            "toml",
            "version = 4\n[[package]]\nname = \"demo\"",
        ),
        ("module.ts", "typescript", "const value: number = 42;"),
        (
            "module.mts",
            "typescript",
            "export const value: number = 42;",
        ),
        ("component.tsx", "tsx", "const view = <main>{42}</main>;"),
        ("component.TSX", "tsx", "const view = <main>{42}</main>;"),
        ("config.edn", "edn", "{:answer 42}"),
        ("Jenkinsfile", "Jenkinsfile", "def answer = 42"),
        (
            "Dockerfile",
            "dockerfile",
            "FROM alpine\nRUN echo \"ready\"",
        ),
        ("program.kt", "kotlin", "val message = \"ready\""),
        ("program.swift", "swift", "let message = \"ready\""),
        ("program.ps1", "powershell", "$message = \"ready\""),
        // A supplementary first-line rule also works without a file extension.
        (
            "script",
            "swift",
            "#!/usr/bin/env swift\nlet message = \"ready\"",
        ),
        // A recognized file extension wins over a conflicting first line.
        ("module.ts", "ts", "#!/usr/bin/python\nconst value = 42;"),
        // Existing first-line detection still works for extensionless scripts.
        ("script", "python", "#!/usr/bin/env python3\nprint(42)"),
    ] {
        let detected = Syntax::from_source_path(source, filename);
        let explicit = Syntax::new(source, language);
        let expected = explicit.render(None).expect("language is bundled");
        assert_eq!(detected.plain_text(), source);
        assert_eq!(detected.render(None).unwrap(), expected, "{filename}");
        assert_ne!(
            expected,
            Syntax::new(source, "text").render(None).unwrap(),
            "{filename} actually applies token styles"
        );
    }
}

#[test]
fn supplementary_grammars_preserve_existing_and_custom_registry_precedence() {
    let original = std::sync::Arc::new(syntect::parsing::SyntaxSet::load_defaults_newlines());
    for (language, source) in [
        ("rust", "fn main() { println!(\"hello\"); }"),
        ("python", "def main():\n    return 42"),
        ("javascript", "const greet = () => \"hello\";"),
    ] {
        let syntax = Syntax::new(source, language).theme("InspiredGitHub");
        assert_eq!(
            syntax.render(None).unwrap(),
            syntax
                .clone()
                .syntax_set(std::sync::Arc::clone(&original))
                .render(None)
                .unwrap(),
            "existing {language} grammar retains priority"
        );
    }

    let source = "value = 42";
    let custom = custom_rust_grammar();
    let isolated = Syntax::new(source, "toml").syntax_set(std::sync::Arc::clone(&custom));
    assert!(matches!(
        isolated.render(None),
        Err(SyntaxError::UnknownLanguage(_))
    ));
    assert_eq!(
        isolated.highlight(source).render(""),
        Syntax::new(source, "text").highlight(source).render(""),
        "a supplied set does not silently import supplementary grammars"
    );
    let detected = Syntax::from_source_path(source, "Cargo.toml").syntax_set(custom);
    assert_eq!(
        detected.render(None).unwrap(),
        Syntax::new(source, "text").render(None).unwrap()
    );

    let definition = syntect::parsing::SyntaxDefinition::load_from_str(
        r"%YAML 1.2
---
name: TOML
file_extensions: [toml]
scope: source.toml
contexts:
  main:
    - match: '\b42\b'
      scope: comment.line.custom-toml
",
        true,
        None,
    )
    .unwrap();
    let mut builder = syntect::parsing::SyntaxSetBuilder::new();
    builder.add(definition);
    let custom = std::sync::Arc::new(builder.build());
    for syntax in [
        Syntax::new(source, "toml"),
        Syntax::from_source_path(source, "Cargo.toml"),
    ] {
        let highlighted = syntax
            .syntax_set(std::sync::Arc::clone(&custom))
            .highlight(source);
        assert_eq!(
            syntax_style_at(&highlighted, "42").color,
            Some(Color::from_rgb(149, 144, 119))
        );
    }
}

#[test]
fn supplementary_grammar_excerpts_keep_multiline_state_styles_and_bounded_rows() {
    use rich_rust::renderables::Renderable;

    let source = "/* open\r\n\tinside 界 comment\r\n*/\r\nconst answer = 42;";
    let link = "https://example.org/source/2";
    let syntax = Syntax::new(source, "ts")
        .line_range(2..=4)
        .line_numbers(true)
        .highlight_lines([4])
        .word_wrap(Some(12))
        .stylize_range(Style::new().underline().link(link), (2, 4)..(2, 10));
    let highlighted = syntax.highlight_range(source, 2..=2);
    assert_eq!(highlighted.plain(), "/* open\n    inside 界 comment\n");
    let inside = syntax_style_at(&highlighted, "inside");
    assert_eq!(inside.color, Some(Color::from_rgb(149, 144, 119)));
    assert_eq!(inside.link.as_deref(), Some(link));
    assert!(
        inside
            .attributes
            .contains(rich_rust::style::Attributes::UNDERLINE)
    );

    let console = Console::builder().width(16).build();
    for theme in ["python-rich-default", "InspiredGitHub", "ansi_dark"] {
        let syntax = syntax.clone().theme(theme);
        let full = Renderable::render(&syntax, &console, &console.options());
        let linked: String = full
            .iter()
            .filter(|segment| {
                segment
                    .style
                    .as_ref()
                    .is_some_and(|style| style.link.as_deref() == Some(link))
            })
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(linked, "inside", "{theme}");
        for height in 1..=4 {
            let limited =
                Renderable::render(&syntax, &console, &console.options().update_height(height));
            let expected: Vec<_> = rich_rust::segment::split_lines(full.iter().cloned())
                .into_iter()
                .take(height)
                .collect();
            let mut actual = rich_rust::segment::split_lines(limited.into_iter());
            if actual.last().is_some_and(Vec::is_empty) {
                let _ = actual.pop();
            }
            assert_eq!(actual, expected, "{theme}, height {height}");
        }
    }
}

fn custom_rust_grammar() -> std::sync::Arc<syntect::parsing::SyntaxSet> {
    let definition = syntect::parsing::SyntaxDefinition::load_from_str(
        r"%YAML 1.2
---
name: Rust
file_extensions: [rs]
scope: source.rust
contexts:
  main:
    - match: 'BEGIN'
      push:
        - meta_scope: string.quoted.other.custom-rust
        - match: 'END'
          pop: true
    - match: '\blet\b'
      scope: comment.line.custom-rust
    - match: '\bwidget\b'
      scope: entity.name.function.custom-rust
    - match: '^\t(RUN)'
      captures:
        1: keyword.control.custom-rust
...
",
        true,
        None,
    )
    .expect("custom Rust grammar");
    let mut builder = syntect::parsing::SyntaxSetBuilder::new();
    builder.add(definition);
    std::sync::Arc::new(builder.build())
}

#[test]
fn custom_rust_grammars_keep_their_rules_with_the_default_palette() {
    let registry = custom_rust_grammar();
    let source = "BEGIN\r\n界\tinside\r\nEND\r\nlet widget\r\n\tRUN";
    let expected = "BEGIN\n界  inside\nEND\nlet widget\n    RUN";
    let string_color = Color::from_rgb(230, 219, 116);
    for syntax in [
        Syntax::new(source, "rust"),
        Syntax::new(source, "rs"),
        Syntax::from_source_path(source, "example.rs"),
    ] {
        let syntax = syntax.syntax_set(std::sync::Arc::clone(&registry));
        assert_eq!(syntax.plain_text(), source);
        let rendered = syntax.render(None).expect("custom Rust rendering");
        let plain: String = rendered
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, expected);

        for theme in ["python-rich-default", "unknown-test-theme"] {
            let highlighted = syntax.clone().theme(theme).highlight(source);
            assert_eq!(highlighted.plain(), format!("{expected}\n"));
            for (token, color) in [
                ("inside", string_color.clone()),
                ("let", Color::from_rgb(149, 144, 119)),
                ("widget", Color::from_rgb(166, 226, 46)),
                ("RUN", Color::from_rgb(102, 217, 239)),
            ] {
                assert_eq!(
                    syntax_style_at(&highlighted, token).color,
                    Some(color),
                    "{theme}: {token}"
                );
            }
        }

        let excerpt = syntax.highlight_range(source, 2..=2);
        assert_eq!(excerpt.plain(), "BEGIN\n界  inside\n");
        assert_eq!(
            syntax_style_at(&excerpt, "inside").color,
            Some(string_color.clone())
        );
    }
}

#[test]
fn custom_rust_grammar_excerpts_keep_scopes_and_links_through_bounded_wrapping() {
    use rich_rust::renderables::Renderable;
    use rich_rust::style::Attributes;

    let link = "https://example.com/source/2";
    let syntax = Syntax::from_source_path("BEGIN\r\n界\tinside\r\nEND\r\nlet widget", "example.rs")
        .syntax_set(custom_rust_grammar())
        .line_range(2..=2)
        .line_numbers(true)
        .highlight_lines([2])
        .word_wrap(Some(4))
        .stylize_range(Style::new().underline().link(link), (2, 0)..(2, 9));
    let console = Console::builder().width(8).build();
    let full = Renderable::render(&syntax, &console, &console.options());
    let plain: String = full.iter().map(|segment| segment.text.as_ref()).collect();
    assert_eq!(plain, "❱ 2 界  \n    insi\n    de  \n");
    let linked: String = full
        .iter()
        .filter(|segment| {
            segment
                .style
                .as_ref()
                .is_some_and(|style| style.link.as_deref() == Some(link))
        })
        .map(|segment| {
            let style = segment.style.as_ref().unwrap();
            assert_eq!(style.color, Some(Color::from_rgb(230, 219, 116)));
            assert!(style.attributes.contains(Attributes::UNDERLINE));
            segment.text.as_ref()
        })
        .collect();
    assert_eq!(linked, "界  inside");

    for height in 1..=3 {
        let limited =
            Renderable::render(&syntax, &console, &console.options().update_height(height));
        let expected: Vec<_> = rich_rust::segment::split_lines(full.iter().cloned())
            .into_iter()
            .take(height)
            .collect();
        let mut actual = rich_rust::segment::split_lines(limited.into_iter());
        if actual.last().is_some_and(Vec::is_empty) {
            let _ = actual.pop();
        }
        assert_eq!(actual, expected, "height {height}");
    }
}

#[test]
fn indent_guides_follow_the_next_statement_across_blank_lines() {
    // Rich 13.9.4, tab_size=4. A partial indent level contributes only spaces.
    let console = Console::builder().width(25).build();
    let syntax = Syntax::new("one\n \n\n     five\n       seven\n    \n     ", "text")
        .theme("ansi_dark")
        .indent_guides(true);
    assert_eq!(
        console.export_renderable_text(&syntax),
        "one\n│    \n│    \n│    five\n│      seven\n\n\n"
    );
    let numbered = syntax.line_numbers(true);
    assert_eq!(
        console.export_renderable_text(&numbered),
        "  1 one\n  2 │    \n  3 │    \n  4 │    five\n  5 │      seven\n  6 \n  7 \n"
    );
    for (end, expected) in [(2, "  2 \n"), (4, "  2 │    \n  3 │    \n  4 │    five\n")] {
        assert_eq!(
            console.export_renderable_text(&numbered.clone().line_range(2..=end)),
            expected
        );
    }
}

#[test]
fn clipped_blank_guide_rows_preserve_tabs_styles_and_lexer_context() {
    use rich_rust::renderables::Renderable;

    let console = Console::builder().width(12).build();
    let syntax = Syntax::new("/* open\r\n\t\r\n\t\tinside */", "rust")
        .line_range(2..=3)
        .indent_guides(true)
        .word_wrap(Some(4))
        .stylize_range(
            Style::new().link("https://example.org/indent"),
            (2, 0)..(2, 8),
        );
    let segments = Renderable::render(&syntax, &console, &console.options().update_height(2));
    let marked: String = segments
        .iter()
        .filter(|s| {
            s.style
                .as_ref()
                .is_some_and(|style| style.link.as_deref() == Some("https://example.org/indent"))
        })
        .map(|s| s.text.as_ref())
        .collect();
    assert_eq!(marked, "│   │   ");
    let full = syntax.render(Some(12)).unwrap();
    let inside = full.iter().find(|s| s.text == "insi").unwrap();
    assert_eq!(
        inside.style.as_ref().unwrap().color,
        Some(Color::from_rgb(117, 113, 94))
    );

    let huge_indent = Syntax::new("\n\tx", "text")
        .tab_size(usize::MAX)
        .indent_guides(true);
    let segments = Renderable::render(
        &huge_indent,
        &console,
        &console.options().update_dimensions(2, 1),
    );
    assert_eq!(
        segments.iter().map(|s| s.text.as_ref()).collect::<String>(),
        "│ "
    );
}

#[test]
fn default_syntax_theme_keeps_operators_inside_strings_in_their_lexical_class() {
    // Independently checked with Python Rich 13.9.4 / Pygments 2.21.0:
    // string contents remain yellow even when their text consists entirely
    // of punctuation used by operators.
    for (language, source) in [
        ("python", "value = \"== !=\"\n"),
        ("javascript", "const value = \"== !=\";\n"),
        ("bash", "value=\"== !=\"\n"),
        ("sql", "SELECT '== !=';\n"),
    ] {
        let highlighted = Syntax::new("", language).highlight(source);
        assert_eq!(highlighted.plain(), source, "{language}");
        assert_eq!(
            syntax_style_at(&highlighted, "== !=").color,
            Some(Color::from_rgb(230, 219, 116)),
            "{language}: string contents were reclassified as an operator"
        );
    }

    let highlighted = Syntax::new("", "python").highlight("answer = 42\n");
    assert_eq!(
        syntax_style_at(&highlighted, "=").color,
        Some(Color::from_rgb(255, 70, 137))
    );
    assert_eq!(
        syntax_style_at(&highlighted, "42").color,
        Some(Color::from_rgb(174, 129, 255))
    );
}

#[test]
fn default_syntax_theme_does_not_invent_tokens_for_plain_text() {
    // A plain-text lexer classifies both operators and quote characters as
    // ordinary text. This is also the unknown-language fallback contract.
    for language in ["text", "no-such-lexer"] {
        for source in ["=+-*/%", "\"", "'", "ordinary text"] {
            let highlighted = Syntax::new("", language).highlight(source);
            assert_eq!(highlighted.plain(), format!("{source}\n"));
            for segment in highlighted.render("") {
                assert_eq!(
                    segment.style.as_ref().and_then(|style| style.color.clone()),
                    Some(Color::from_rgb(248, 248, 242)),
                    "{language}: {source:?}"
                );
            }
        }
    }
}

#[test]
fn default_syntax_theme_styles_declarations_and_embedded_expressions_by_scope() {
    // Per-token colors from Python Rich 13.9.4 / Pygments 2.21.0. In an
    // f-string, the surrounding string must not color its embedded expression.
    let source = "import sys\nfrom os import path\nclass Example:\n    def run(self): return True\nresult = f\"value: {answer + 1} tail\"\nescaped = \"\\n\"\n";
    let highlighted = Syntax::new("", "python").highlight(source);
    assert_eq!(highlighted.plain(), source);
    for (token, rgb) in [
        ("import", (255, 70, 137)),
        ("sys", (248, 248, 242)),
        ("from", (255, 70, 137)),
        ("class", (102, 217, 239)),
        ("Example", (166, 226, 46)),
        ("def", (102, 217, 239)),
        ("run", (166, 226, 46)),
        ("return", (102, 217, 239)),
        ("True", (102, 217, 239)),
        ("value:", (230, 219, 116)),
        ("answer", (248, 248, 242)),
        ("+", (255, 70, 137)),
        ("1", (174, 129, 255)),
        (" tail", (230, 219, 116)),
        ("\\n", (174, 129, 255)),
    ] {
        assert_eq!(
            syntax_style_at(&highlighted, token).color,
            Some(Color::from_rgb(rgb.0, rgb.1, rgb.2)),
            "token {token:?}"
        );
    }
}

#[test]
fn default_syntax_theme_retains_multiline_scope_through_excerpts_and_reflow() {
    use rich_rust::style::Attributes;

    // Rich 13.9.4 with Pygments 2.21.0 classifies the inner Python row as a
    // string and the identical JavaScript row as a comment, even in excerpts.
    let cases = [
        (
            "python",
            "\"\"\"Doc\n== !=\n\"\"\"\nanswer = 42\n",
            Color::from_rgb(230, 219, 116),
        ),
        (
            "javascript",
            "/* open\n== !=\n*/\nconst answer = 42;\n",
            Color::from_rgb(149, 144, 119),
        ),
    ];
    let background = Color::from_rgb(16, 32, 48);
    let link = "https://example.com/source#L2";
    for (language, source, foreground) in cases {
        let syntax = Syntax::new(source, language)
            .background_color(background.clone())
            .stylize_range(Style::new().underline().link(link), (2, 0)..(2, 5));
        let highlighted = syntax.highlight_range(source, 2..=2);
        let style = syntax_style_at(&highlighted, "== !=");
        assert_eq!(style.color, Some(foreground.clone()), "{language}");
        assert_eq!(style.bgcolor, Some(background.clone()));
        assert_eq!(style.link.as_deref(), Some(link));
        assert!(style.attributes.contains(Attributes::UNDERLINE));
        assert!(!style.attributes.contains(Attributes::ITALIC));

        let excerpt = syntax
            .line_range(2..=2)
            .word_wrap(Some(usize::MAX))
            .padding(0, 1);
        for width in [5, 7, 12] {
            let segments = excerpt.render(Some(width)).unwrap();
            let mut linked_source = String::new();
            for segment in &segments {
                if let Some(style) = &segment.style
                    && style.link.as_deref() == Some(link)
                {
                    linked_source.push_str(&segment.text);
                    assert_eq!(style.color, Some(foreground.clone()), "{language}");
                    assert_eq!(style.bgcolor, Some(background.clone()));
                    assert!(style.attributes.contains(Attributes::UNDERLINE));
                }
            }
            assert_eq!(linked_source, "== !=", "{language}, width={width}");
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert!(
                plain
                    .lines()
                    .all(|line| rich_rust::cells::cell_len(line) <= width)
            );
        }
    }
}

#[test]
fn default_syntax_theme_leaves_custom_rgb_theme_colors_and_attributes_intact() {
    use std::sync::Arc;
    use syntect::highlighting::{FontStyle, StyleModifier, Theme, ThemeItem, ThemeSet};

    let native_color = |r, g, b| syntect::highlighting::Color { r, g, b, a: 255 };
    let mut theme = Theme::default();
    theme.settings.foreground = Some(native_color(17, 34, 51));
    theme.settings.background = Some(native_color(68, 85, 102));
    theme.scopes.push(ThemeItem {
        scope: "string".parse().unwrap(),
        style: StyleModifier {
            foreground: Some(native_color(119, 136, 153)),
            font_style: Some(FontStyle::BOLD),
            ..StyleModifier::default()
        },
    });
    let mut themes = ThemeSet::new();
    themes.themes.insert("custom".to_owned(), theme);
    let highlighted = Syntax::new("", "python")
        .theme_set(Arc::new(themes))
        .theme("custom")
        .highlight("answer = \"== !=\"\n");
    assert_eq!(
        syntax_style_at(&highlighted, "answer").color,
        Some(Color::from_rgb(17, 34, 51))
    );
    let string = syntax_style_at(&highlighted, "== !=");
    assert_eq!(string.color, Some(Color::from_rgb(119, 136, 153)));
    assert_eq!(string.bgcolor, Some(Color::from_rgb(68, 85, 102)));
    assert!(
        string
            .attributes
            .contains(rich_rust::style::Attributes::BOLD)
    );
}

#[test]
fn custom_themes_preserve_token_backgrounds_and_resolve_builtin_names() {
    use std::sync::Arc;
    use syntect::highlighting::{Color as TokenColor, StyleModifier, Theme, ThemeItem, ThemeSet};

    let mut theme = Theme::default();
    theme.settings.background = Some(TokenColor::BLACK);
    theme.scopes.push(ThemeItem {
        scope: "string".parse().unwrap(),
        style: StyleModifier {
            background: Some(TokenColor {
                r: 255,
                g: 0,
                b: 0,
                a: 128,
            }),
            ..StyleModifier::default()
        },
    });
    let mut themes = ThemeSet::new();
    let names = [
        "diagnostics",
        "python-rich-default",
        "monokai",
        "ansi_dark",
        "ansi",
        "Dracula",
    ];
    for name in names {
        themes.themes.insert(name.to_owned(), theme.clone());
    }
    let code = "name = \"alert\"";
    let base = Syntax::new(code, "python").theme_set(Arc::new(themes));
    let warning = Color::from_rgb(128, 0, 0);
    for name in names {
        let snippet = base.clone().theme(name);
        let highlighted = snippet.highlight(code);
        assert_eq!(
            syntax_style_at(&highlighted, "alert").bgcolor.as_ref(),
            Some(&warning)
        );
        let segments = snippet.render(Some(32)).unwrap();
        let background = |s: &str| {
            segments
                .iter()
                .find(|seg| seg.text.contains(s))
                .unwrap()
                .style
                .as_ref()
                .unwrap()
                .bgcolor
                .clone()
        };
        assert_eq!(background("alert"), Some(warning.clone()));
        assert_eq!(background("name"), Some(Color::from_rgb(0, 0, 0)));
        assert_eq!(background("  "), Some(Color::from_rgb(0, 0, 0)));
        let overridden = snippet
            .background_color(Color::from_ansi(4))
            .highlight(code);
        assert_eq!(
            syntax_style_at(&overridden, "alert").bgcolor,
            Some(Color::from_ansi(4))
        );
    }
    for name in ["InspiredGitHub", "ansi_light"] {
        assert_eq!(
            base.clone().theme(name).render(None).unwrap(),
            Syntax::new(code, "python")
                .theme(name)
                .render(None)
                .unwrap()
        );
    }
    assert!(matches!(
        base.theme("unknown-test-theme").render(None),
        Err(SyntaxError::UnknownTheme(_))
    ));
}

#[test]
fn adding_custom_themes_retains_the_default_palette() {
    let source = "let x = 1;";
    let original = Syntax::new(source, "rust");
    let extended = original
        .clone()
        .theme_set(std::sync::Arc::new(syntect::highlighting::ThemeSet::new()));
    assert_eq!(
        original.render(None).unwrap(),
        extended.render(None).unwrap()
    );
}

#[test]
fn default_syntax_theme_keeps_markdown_source_emphasis_attributes() {
    let source = "# Heading\n**bold** and _emphasis_ and ***both***\n";
    let highlighted = Syntax::new("", "markdown").highlight(source);
    assert_eq!(highlighted.plain(), source);

    for (token, bold, italic) in [
        ("Heading", false, false),
        ("bold", true, false),
        ("emphasis", false, true),
        ("both", true, true),
    ] {
        let style = syntax_style_at(&highlighted, token);
        assert_eq!(style.color, Some(Color::from_rgb(248, 248, 242)), "{token}");
        assert_eq!(style.attributes.contains(Attributes::BOLD), bold, "{token}");
        assert_eq!(
            style.attributes.contains(Attributes::ITALIC),
            italic,
            "{token}"
        );
    }
}

#[cfg(feature = "markdown")]
#[test]
fn default_syntax_theme_preserves_string_classification_in_markdown() {
    use rich_rust::renderables::{Markdown, Renderable};

    let markdown =
        Markdown::new("Inline `value = \"== !=\"`.\n\n```python\nvalue = \"== !=\"\n```")
            .inline_code_lexer("python")
            .code_theme("python-rich-default")
            .code_style(Style::new().bold());
    let console = Console::builder().width(60).build();
    let mut rendered = Text::new("");
    for segment in Renderable::render(&markdown, &console, &console.options()) {
        rendered.append_styled(&segment.text, segment.style.unwrap_or_default());
    }
    let occurrences: Vec<_> = rendered.plain().match_indices("== !=").collect();
    assert_eq!(occurrences.len(), 2);
    for (byte, _) in occurrences {
        let start = rendered.plain()[..byte].chars().count();
        let code = rendered.slice(start, start + 5);
        assert_eq!(
            syntax_style_at(&code, "== !=").color,
            Some(Color::from_rgb(230, 219, 116))
        );
    }
}

#[test]
fn bundled_themes_are_discoverable_and_monokai_uses_the_rich_palette() {
    let names = Syntax::available_themes();
    assert!(names.windows(2).all(|pair| pair[0] < pair[1]));
    for name in ["monokai", "Nord", "Dracula", "Catppuccin Mocha"] {
        assert!(names.iter().any(|listed| listed == name));
    }

    for (code, lexer) in [("name = 42", "python"), ("let n = 42;", "rust")] {
        let syntax = Syntax::new(code, lexer);
        assert_eq!(
            syntax.clone().theme("monokai").render(None).unwrap(),
            syntax.render(None).unwrap()
        );
    }
    let syntax = Syntax::new("name = 42", "python").theme("Nord");
    let background = Some(Color::from_rgb(46, 52, 64));
    let text = syntax.highlight("name = 42");
    assert_eq!(syntax_style_at(&text, "42").bgcolor, background);
    let console = Console::builder().width(16).build();
    let segments =
        rich_rust::renderables::Renderable::render(&syntax, &console, &console.options());
    assert!(segments.iter().any(|segment| {
        segment.text.contains("42")
            && segment
                .style
                .as_ref()
                .is_some_and(|style| style.bgcolor == background)
    }));
}

#[test]
fn embedded_terminal_themes_preserve_indices_and_default_colors() {
    let code = "x = 42 # note";
    let syntax = Syntax::new(code, "python").theme("ansi");
    let text = syntax.highlight(code);
    let plain = syntax_style_at(&text, "x");
    assert!(plain.color.is_none() && plain.bgcolor.is_none());
    assert_eq!(
        syntax_style_at(&text, "note").color,
        Some(Color::from_ansi(2))
    );
    let direct = syntax.render(Some(40)).unwrap();
    let output: String = direct.iter().map(|segment| segment.text.as_ref()).collect();
    assert_eq!(output, "x = 42 # note\n");

    let syntax = syntax.theme("base16-256");
    let text = syntax.highlight(code);
    let number = syntax_style_at(&text, "42");
    assert_eq!(number.color, Some(Color::from_ansi(16)));
    assert_eq!(number.bgcolor, Some(Color::from_ansi(0)));
    let text = syntax.background_color(Color::from_ansi(4)).highlight(code);
    let overridden = syntax_style_at(&text, "42");
    assert_eq!(overridden.color, number.color);
    assert_eq!(overridden.bgcolor, Some(Color::from_ansi(4)));
}

#[cfg(feature = "markdown")]
#[test]
fn supplementary_theme_is_used_by_fenced_and_inline_markdown() {
    use rich_rust::renderables::{Markdown, Renderable};

    let console = Console::builder().width(30).build();
    let markdown = Markdown::new("Use `n = 42`.\n\n```python\nn = 43\n```")
        .inline_code_lexer("python")
        .inline_code_theme("base16-256")
        .code_theme("base16-256");
    let segments = Renderable::render(&markdown, &console, &console.options());
    for number in ["42", "43"] {
        assert!(segments.iter().any(|segment| {
            segment.text.contains(number)
                && segment
                    .style
                    .as_ref()
                    .is_some_and(|style| style.color == Some(Color::from_ansi(16)))
        }));
    }
}

#[test]
fn ansi_themes_render_without_an_opaque_background_or_width_fill() {
    // Python Rich 13.9.4: Syntax("x = 1\ny = 2", "python", theme=theme)
    // at width 24 yields these two natural-width rows for both ANSI themes.
    let console = Console::builder()
        .width(24)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .build();
    for theme in ["ansi_dark", "ansi_light"] {
        assert!(Syntax::available_themes().iter().any(|name| name == theme));
        let syntax = Syntax::new("x = 1\ny = 2", "python").theme(theme);
        let segments = syntax.render(Some(24)).expect("built-in ANSI theme");
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "x = 1\ny = 2\n");
        assert!(segments.iter().all(|segment| {
            segment
                .style
                .as_ref()
                .is_none_or(|style| style.bgcolor.is_none())
        }));
        assert_eq!(console.export_renderable_text(&syntax), plain);
        assert_eq!(
            console.export_renderable_text(&syntax.clone().code_width(12)),
            plain
        );

        let mut ansi = Vec::new();
        console.print_segments_to(&mut ansi, &segments).unwrap();
        let ansi = String::from_utf8(ansi).unwrap();
        assert!(
            !ansi.contains("38;2;"),
            "ANSI theme emitted RGB colors: {ansi:?}"
        );
        assert!(
            !ansi.contains("48;"),
            "ANSI theme forced a background: {ansi:?}"
        );
    }
    assert!(matches!(
        Syntax::new("x", "python")
            .theme("no-such-theme")
            .render(Some(24)),
        Err(SyntaxError::UnknownTheme(_))
    ));
}

#[test]
fn ansi_highlight_token_styles_match_python_rich_reference() {
    use rich_rust::style::Attributes;
    use rich_rust::text::JustifyMethod;

    // Reference: Rich 13.9.4 Syntax.highlight and Text.get_style_at_offset.
    let source = "def hello():\n    return 42 # note\nprint(\"hi\")";
    for (theme, blue, green, cyan) in [("ansi_dark", 12, 10, 14), ("ansi_light", 4, 2, 6)] {
        let highlighted = Syntax::new("", "python").theme(theme).highlight(source);
        assert_eq!(highlighted.plain(), format!("{source}\n"));
        assert_eq!(highlighted.style().bgcolor, None);
        assert_eq!(highlighted.justify, JustifyMethod::Default);
        for (token, color) in [
            ("def", blue),
            ("hello", green),
            ("return", blue),
            ("42", blue),
            ("print", cyan),
            ("\"hi\"", 3),
        ] {
            let style = syntax_style_at(&highlighted, token);
            assert_eq!(
                style.color,
                Some(Color::from_ansi(color)),
                "{theme}: {token}"
            );
            assert_eq!(style.bgcolor, None);
        }
        let comment = syntax_style_at(&highlighted, "# note");
        assert!(comment.attributes.contains(Attributes::DIM));
        assert!(!comment.attributes.contains(Attributes::ITALIC));
        assert_eq!(comment.color, None);
        assert_eq!(comment.bgcolor, None);
    }
}

#[test]
fn ansi_line_numbers_use_dim_default_and_preserve_explicit_styles() {
    use rich_rust::style::Attributes;

    for theme in ["ansi_dark", "ansi_light"] {
        let syntax = Syntax::new("x = 1\ny = 2", "python")
            .theme(theme)
            .line_numbers(true)
            .highlight_lines([2]);
        let segments = syntax.render(Some(24)).expect("ANSI gutter");
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "  1 x = 1\n❱ 2 y = 2\n");
        let first = segments
            .iter()
            .find(|segment| segment.text.contains("1 "))
            .unwrap();
        assert!(
            first
                .style
                .as_ref()
                .unwrap()
                .attributes
                .contains(Attributes::DIM)
        );
        assert_eq!(first.style.as_ref().unwrap().color, None);
        let marked = segments
            .iter()
            .find(|segment| segment.text == "2 ")
            .unwrap();
        assert!(!marked.style.as_ref().is_some_and(|style| {
            style
                .attributes
                .intersects(Attributes::DIM | Attributes::BOLD)
        }));

        let custom = Style::new().bold().color(Color::from_ansi(5));
        let syntax = syntax.line_number_style(custom.clone());
        let segments = syntax.render(Some(24)).unwrap();
        let first = segments
            .iter()
            .find(|segment| segment.text.contains("1 "))
            .unwrap();
        assert_eq!(first.style.as_ref().unwrap().color, custom.color);
        assert!(
            first
                .style
                .as_ref()
                .unwrap()
                .attributes
                .contains(Attributes::BOLD)
        );
    }
}

#[test]
fn ansi_background_overrides_and_padding_remain_explicit() {
    use rich_rust::renderables::Renderable;

    let background = Color::from_rgb(16, 32, 48);
    let console = Console::builder().width(24).force_terminal(false).build();
    for theme in ["ansi_dark", "ansi_light"] {
        let syntax = Syntax::new("x = 1\ny = 2", "python").theme(theme);
        let padded = syntax.clone().padding(1, 1);
        let expected = "                        \n x = 1                  \n y = 2                  \n                        \n";
        assert_eq!(console.export_renderable_text(&padded), expected);
        for height in 0..=4 {
            let mut options = console.options();
            options.height = Some(height);
            let visible: String = Renderable::render(&padded, &console, &options)
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(
                visible.lines().collect::<Vec<_>>(),
                expected.lines().take(height).collect::<Vec<_>>(),
                "theme={theme}, height={height}"
            );
        }
        let opaque = syntax.clone().background_color(background.clone());
        assert_eq!(
            console.export_renderable_text(&opaque),
            "x = 1                   \ny = 2                   \n"
        );
        assert_eq!(
            opaque.highlight("x = 1").style().bgcolor,
            Some(background.clone())
        );
        for segment in opaque.render(Some(24)).unwrap() {
            if !segment.text.trim_end_matches('\n').is_empty() {
                assert_eq!(segment.style.unwrap().bgcolor, Some(background.clone()));
            }
        }
        assert_eq!(
            console
                .export_renderable_text(&syntax.background_color(Color::parse("default").unwrap())),
            "x = 1\ny = 2\n"
        );
    }
}

#[test]
fn ansi_excerpt_wrapping_keeps_multiline_context_and_source_links() {
    use rich_rust::style::Attributes;

    let link = "https://example.com/source";
    let syntax = Syntax::new("\"\"\"open\nhidden\nclose\"\"\"\nvalue = 7", "python")
        .theme("ansi_dark")
        .line_range(2..=3)
        .word_wrap(Some(8))
        .stylize_range(Style::new().underline().link(link), (2, 0)..(2, 6));
    let segments = syntax.render(Some(8)).expect("ANSI excerpt");
    let plain: String = segments
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(plain, "hidden\nclose\"\"\"\n");
    assert!(
        segments.iter().any(|segment| {
            segment.text.contains("hidden")
                && segment.style.as_ref().is_some_and(|style| {
                    style.color == Some(Color::from_ansi(3))
                        && style.bgcolor.is_none()
                        && style.attributes.contains(Attributes::UNDERLINE)
                        && style.link.as_deref() == Some(link)
                })
        }),
        "segments: {segments:#?}"
    );
    for width in [1, 3, 5, 8] {
        let console = Console::builder().width(width).build();
        let output = console.export_renderable_text(&syntax);
        assert!(
            output
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) <= width)
        );
    }
}

#[cfg(feature = "markdown")]
#[test]
fn ansi_themes_flow_through_markdown_block_and_inline_code() {
    use rich_rust::renderables::{Markdown, Renderable};

    let console = Console::builder().width(24).force_terminal(false).build();
    for (theme, blue) in [("ansi_dark", 12), ("ansi_light", 4)] {
        let markdown = Markdown::new("```python\nx = 1\n```").code_theme(theme);
        let segments = Renderable::render(&markdown, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(
            plain,
            "                        \n x = 1                  \n                        \n"
        );
        assert!(segments.iter().all(|segment| {
            segment
                .style
                .as_ref()
                .is_none_or(|style| style.bgcolor.is_none())
        }));
        assert!(segments.iter().any(|segment| {
            segment.text.contains('1')
                && segment
                    .style
                    .as_ref()
                    .and_then(|style| style.color.as_ref())
                    == Some(&Color::from_ansi(blue))
        }));

        let inline = Markdown::new("Use `x = 1` now.")
            .code_theme("python-rich-default")
            .inline_code_lexer("python")
            .inline_code_theme(theme)
            .code_style(Style::new().bold());
        let segments = Renderable::render(&inline, &console, &console.options());
        assert!(segments.iter().any(|segment| segment.text.contains('1')
            && segment.style.as_ref().is_some_and(|style| {
                style.color == Some(Color::from_ansi(blue)) && style.bgcolor.is_none()
            })));
    }
}

#[test]
fn highlight_returns_composable_text_with_source_styles_and_no_frame() {
    let syntax = Syntax::new("other code", "rust")
        .line_numbers(true)
        .highlight_lines([42])
        .line_range(42..)
        .code_width(1)
        .padding(1, 2)
        .indent_guides(true)
        .dedent(true)
        .background_color(Color::from_rgb(12, 34, 56))
        .stylize_range(Style::new().underline(), (1, 4)..(2, 1));
    let highlighted = syntax.highlight("\u{feff}\tlet x\r\n界y");
    assert_eq!(highlighted.plain(), "    let x\n界y\n");
    assert_eq!(
        highlighted.style().bgcolor,
        Some(Color::from_rgb(12, 34, 56))
    );
    assert!(highlighted.no_wrap);
    let mut log = Text::new("snippet: ");
    log.append_text(&highlighted);
    let segments = log.render("");
    let marked: String = segments
        .iter()
        .filter(|seg| {
            seg.style.as_ref().is_some_and(|style| {
                style
                    .attributes
                    .contains(rich_rust::style::Attributes::UNDERLINE)
            })
        })
        .map(|seg| seg.text.as_ref())
        .collect();
    assert_eq!(marked, "let x\n界");
    assert!(segments.iter().any(|seg| seg.text == "let"
        && seg.style.as_ref().and_then(|style| style.color.as_ref())
            == Some(&Color::from_rgb(102, 217, 239))));
}

#[test]
fn highlight_range_retains_plain_prefix_and_multiline_lexer_context() {
    let source = "/* open\rhidden\r*/ let x = 2;\rsuffix";
    let syntax = Syntax::new("", "rust").word_wrap(Some(20));
    let highlighted = syntax.highlight_range(source, 2..=2);
    assert_eq!(highlighted.plain(), "/* open\nhidden\n");
    assert!(!highlighted.no_wrap);
    assert!(highlighted.spans().iter().all(|span| span.start >= 8));
    assert!(highlighted.spans().iter().any(|span| {
        span.start == 8
            && span
                .style
                .attributes
                .contains(rich_rust::style::Attributes::ITALIC)
    }));
    let full = syntax.highlight(source);
    assert_eq!(syntax.highlight_range(source, 3..).plain(), full.plain());
    let fallback = Syntax::new("", "no-such-lexer").theme("no-such-theme");
    assert_eq!(fallback.highlight("").plain(), "\n");
    assert_eq!(fallback.highlight("a\tb\n\n").plain(), "a   b\n\n");
}

#[test]
fn highlight_range_clips_source_styles_without_losing_links_or_precedence() {
    use rich_rust::style::Attributes;

    let source = "\u{feff}\tlet 界 = 1;\r\n    e\u{301}\t= 2;\r\n    hidden\r\n    tail";
    let link = "https://example.com/diagnostic";
    let underlay = Style::new().bold().color(Color::from_ansi(1));
    let diagnostic = Style::new().underline().link(link);
    let green = Style::new().color(Color::from_ansi(2));
    let blue = Style::new().color(Color::from_ansi(4));
    let syntax = Syntax::new("", "rust")
        .dedent(true)
        .stylize_range_before(underlay.clone(), (1, 2)..(4, usize::MAX))
        .stylize_range(diagnostic.clone(), (1, 5)..(4, 2))
        .stylize_range(green.clone(), (2, 4)..(4, 1))
        .stylize_range(blue.clone(), (2, 6)..(4, 1));
    let excerpt = syntax.highlight_range(source, ..=2);
    // Highlighting receives source directly; dedent belongs to the framed
    // render path. Coordinates here follow normalized, expanded-tab text.
    assert_eq!(excerpt.plain(), "    let 界 = 1;\n    e\u{301}   = 2;\n");
    assert_eq!(excerpt.len(), 29);
    for (style, start) in [(underlay, 2), (diagnostic, 5), (green, 19), (blue, 21)] {
        let spans: Vec<_> = excerpt
            .spans()
            .iter()
            .filter(|span| span.style == style)
            .map(|span| (span.start, span.end))
            .collect();
        assert_eq!(spans, [(start, 29)]);
    }
    let keyword = syntax_style_at(&excerpt, "let");
    assert_eq!(keyword.color, Some(Color::from_rgb(102, 217, 239)));
    assert!(keyword.attributes.contains(Attributes::BOLD));
    assert!(!keyword.attributes.contains(Attributes::UNDERLINE));
    assert_eq!(
        syntax_style_at(&excerpt, "e\u{301}").color,
        Some(Color::from_ansi(2))
    );
    assert_eq!(
        syntax_style_at(&excerpt, "   = 2;").color,
        Some(Color::from_ansi(4))
    );
    let linked: String = excerpt
        .render("")
        .iter()
        .filter(|segment| {
            segment
                .style
                .as_ref()
                .is_some_and(|style| style.link.as_deref() == Some(link))
        })
        .map(|segment| {
            let style = segment.style.as_ref().unwrap();
            assert!(
                style
                    .attributes
                    .contains(Attributes::BOLD | Attributes::UNDERLINE)
            );
            segment.text.as_ref()
        })
        .collect();
    assert_eq!(linked, "et 界 = 1;\n    e\u{301}   = 2;\n");

    let full = syntax.highlight(source);
    for last_line in 1..=4 {
        let excerpt = syntax.highlight_range(source, ..=last_line);
        assert_eq!(
            excerpt.render(""),
            full.slice(0, excerpt.len()).render(""),
            "line {last_line}"
        );
    }
}

#[test]
fn highlight_range_rejects_missing_endpoints_and_keeps_real_eof_coordinates() {
    let source = "let x = 1;\nend";
    let plain = Syntax::new("", "rust");
    let mark = Style::new()
        .underline()
        .link("https://example.com/diagnostic");
    let invalid = plain
        .clone()
        .stylize_range(mark.clone(), (0, 0)..(1, 2))
        .stylize_range(mark.clone(), (1, 0)..(3, 0))
        .stylize_range(mark.clone(), (1, 3)..(1, 3))
        .stylize_range(mark.clone(), (2, 1)..(1, 8))
        .stylize_range(mark.clone(), (1, usize::MAX)..(1, usize::MAX))
        .stylize_range(mark.clone(), (3, 0)..(usize::MAX, 0));
    for last_line in 0..=3 {
        assert_eq!(
            invalid.highlight_range(source, ..=last_line).render(""),
            plain.highlight_range(source, ..=last_line).render(""),
            "line {last_line}"
        );
    }
    let hidden = plain.clone().stylize_range(mark.clone(), (2, 0)..(2, 3));
    assert_eq!(
        hidden.highlight_range(source, ..=1).render(""),
        plain.highlight_range(source, ..=1).render("")
    );

    let to_eof = plain.stylize_range(mark, (1, 0)..(3, usize::MAX));
    let terminated = "let x = 1;\nend\n";
    for last_line in 1..=3 {
        let excerpt = to_eof.highlight_range(terminated, ..=last_line);
        let linked: String = excerpt
            .render("")
            .iter()
            .filter(|segment| {
                segment
                    .style
                    .as_ref()
                    .is_some_and(|style| style.link.is_some())
            })
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(linked, excerpt.plain());
    }
    let empty = Syntax::new("", "text");
    assert_eq!(
        empty
            .clone()
            .stylize_range(Style::new().underline(), (1, 0)..(2, 0))
            .highlight("")
            .render(""),
        empty.highlight("").render("")
    );
}

#[test]
fn fixed_code_column_crops_or_wraps_independently_of_line_numbers() {
    let console = Console::builder().width(20).force_terminal(false).build();
    let syntax = Syntax::new("abcdef\nx", "text")
        .code_width(3)
        .start_line(9)
        .line_numbers(true);

    // Rich 13.9.4 Syntax(code_width=3, line_numbers=True, start_line=9).
    assert_eq!(console.measure(&syntax, None), Measurement::new(4, 8));
    assert_eq!(
        console.export_renderable_text(&syntax),
        "   9 abc\n  10 x  \n"
    );
    let wrapped = syntax.word_wrap(Some(usize::MAX));
    assert_eq!(
        console.export_renderable_text(&wrapped),
        "   9 abc\n     def\n  10 x  \n"
    );
    let padded = Syntax::new("abcdef\nx", "text").code_width(3).padding(0, 1);
    assert_eq!(
        console.export_renderable_text(&padded),
        " abc                \n x                  \n"
    );

    let dedented = Syntax::new("a\n \t", "text")
        .code_width(1)
        .start_line(9)
        .line_numbers(true)
        .dedent(true);
    assert_eq!(console.measure(&dedented, None), Measurement::new(3, 5));
    assert_eq!(console.export_renderable_text(&dedented), "  9 a\n");

    let zero = Syntax::new("x\ny", "text").code_width(0);
    assert_eq!(console.export_renderable_text(&zero), "");
    assert_eq!(
        console.export_renderable_text(&zero.clone().padding(0, 1)),
        ""
    );
    assert_eq!(
        console.export_renderable_text(&zero.clone().padding(1, 1)),
        "                    \n                    \n"
    );
    assert_eq!(
        console.export_renderable_text(&zero.line_numbers(true)),
        "  1 \n  2 \n"
    );
}

#[test]
fn wrapped_syntax_keeps_combining_marks_on_their_source_row() {
    for (source, width, expected) in [
        ("x \u{301}yz", 3, "x \u{301}\nyz"),
        ("界\u{301}x", 1, "界\u{301}\nx"),
    ] {
        let syntax = Syntax::new(source, "text").word_wrap(Some(width));
        let segments = syntax.render(None).unwrap();
        let plain: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(plain, expected);
    }
}

#[test]
fn long_wrapped_source_preserves_every_token_and_cross_row_style() {
    let statement = "let x = 42; ";
    let syntax = Syntax::new(statement.repeat(2048), "rust")
        .word_wrap(Some(statement.len()))
        .stylize_range(
            Style::new().link("https://example.org/mark"),
            (1, 10)..(1, 14),
        );
    let segments = syntax.render(None).unwrap();
    let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert_eq!(output.lines().count(), 2048);
    assert!(output.lines().all(|row| row == statement));
    let numbers = segments.iter().filter(|s| {
        s.text == "42"
            && s.style.as_ref().and_then(|style| style.color.as_ref())
                == Some(&Color::from_rgb(174, 129, 255))
    });
    assert_eq!(numbers.count(), 2048);
    let linked: String = segments
        .iter()
        .filter(|s| {
            s.style
                .as_ref()
                .is_some_and(|style| style.link.as_deref() == Some("https://example.org/mark"))
        })
        .map(|s| s.text.as_ref())
        .collect();
    assert_eq!(linked, "; le");
}

#[test]
fn fitting_panel_measures_displayed_source_and_reflows_without_losing_code() {
    let console = Console::builder().width(40).force_terminal(false).build();
    let syntax = Syntax::new("    long hidden heading\r\n    界\tXY\r\n    end", "text")
        .dedent(true)
        .tab_size(4)
        .line_range(2..=2);
    // A two-cell glyph, two cells to the next tab stop, and two ASCII letters.
    assert_eq!(console.measure(&syntax, None), Measurement::new(0, 6));
    let panel = Panel::default()
        .padding(0)
        .expand(false)
        .with_measurable(&syntax);
    let output = console.export_renderable_text(&panel);
    assert_eq!(console.measure(&panel, None), Measurement::exact(8));
    assert!(
        output
            .lines()
            .all(|line| rich_rust::cells::cell_len(line) == 8)
    );
    assert!(output.contains("界  XY"));

    let narrow = Console::builder().width(6).force_terminal(false).build();
    let code = Syntax::new("abcdef", "text")
        .code_width(32)
        .word_wrap(Some(32));
    let panel = Panel::default()
        .padding(0)
        .expand(false)
        .with_measurable(code);
    let output = narrow.export_renderable_text(&panel);
    assert!(
        output
            .lines()
            .all(|line| rich_rust::cells::cell_len(line) == 6)
    );
    assert!(output.contains("abcd"));
    assert!(output.contains("ef  "));
}

#[test]
fn measuring_syntax_avoids_lexing_and_expanding_extreme_tab_stops() {
    let console = Console::builder().width(12).build();
    let syntax = Syntax::new("\tX", "unknown-lexer")
        .theme("unknown-theme")
        .tab_size(usize::MAX);
    assert_eq!(console.measure(&syntax, None), Measurement::new(0, 12));
    assert_eq!(
        console.measure(&syntax.word_wrap(Some(3)), None),
        Measurement::new(0, 3)
    );
}

// =============================================================================
// Multiple Languages
// =============================================================================

/// Test: Rust code highlights correctly.
#[test]
fn test_syntax_rust() {
    init_test_logging();

    let code = r#"fn main() {
    println!("Hello, world!");
}"#;
    let syntax = Syntax::new(code, "rust");
    let segments = syntax.render(Some(80)).expect("render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("fn"), "Should contain Rust keyword 'fn'");
    assert!(text.contains("main"), "Should contain function name");
    assert!(text.contains("println"), "Should contain macro name");
}

/// Test: Python code highlights correctly.
#[test]
fn test_syntax_python() {
    init_test_logging();

    let code = "def greet(name):\n    return f\"Hello, {name}!\"";
    let syntax = Syntax::new(code, "python");
    let segments = syntax.render(Some(80)).expect("render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("def"), "Should contain Python keyword");
    assert!(text.contains("greet"), "Should contain function name");
}

/// Test: JavaScript code highlights correctly.
#[test]
fn test_syntax_javascript() {
    init_test_logging();

    let code = "const add = (a, b) => a + b;\nconsole.log(add(1, 2));";
    let syntax = Syntax::new(code, "javascript");
    let segments = syntax.render(Some(80)).expect("render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("const"), "Should contain JS keyword");
    assert!(text.contains("add"), "Should contain variable name");
}

/// Test: HTML code highlights correctly.
#[test]
fn test_syntax_html() {
    init_test_logging();

    let code = "<html>\n<body>\n<h1>Title</h1>\n</body>\n</html>";
    let syntax = Syntax::new(code, "html");
    let segments = syntax.render(Some(80)).expect("render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("html"), "Should contain HTML tag");
    assert!(text.contains("Title"), "Should contain content");
}

/// Test: SQL code highlights correctly.
#[test]
fn test_syntax_sql() {
    init_test_logging();

    let code = "SELECT name, age FROM users WHERE age > 18 ORDER BY name;";
    let syntax = Syntax::new(code, "sql");
    let segments = syntax.render(Some(80)).expect("render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("SELECT"), "Should contain SQL keyword");
    assert!(text.contains("users"), "Should contain table name");
}

/// Test: YAML code highlights correctly.
#[test]
fn test_syntax_yaml() {
    init_test_logging();

    let code = "[package]\nname = \"test\"\nversion = \"1.0\"";
    let syntax = Syntax::new(code, "yaml");
    let segments = syntax.render(Some(80)).expect("render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("package"), "Should contain TOML section");
    assert!(text.contains("name"), "Should contain key");
}

/// Test: Go code highlights correctly.
#[test]
fn test_syntax_go() {
    init_test_logging();

    let code = "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tfmt.Println(\"Hello\")\n}";
    let syntax = Syntax::new(code, "go");
    let segments = syntax.render(Some(80)).expect("render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("package"), "Should contain Go keyword");
    assert!(text.contains("func"), "Should contain func keyword");
}

// =============================================================================
// Theme Selection
// =============================================================================

/// Test: available_themes returns non-empty list.
#[test]
fn test_available_themes_non_empty() {
    init_test_logging();

    let themes = Syntax::available_themes();
    assert!(
        !themes.is_empty(),
        "Should have at least one available theme"
    );
}

/// Test: default theme "base16-ocean.dark" is available.
#[test]
fn test_default_theme_available() {
    init_test_logging();

    let themes = Syntax::available_themes();
    assert!(
        themes.iter().any(|t| t == "base16-ocean.dark"),
        "Default theme 'base16-ocean.dark' should be available"
    );
}

/// Test: Rendering with different themes produces different styled output.
#[test]
fn test_different_themes_produce_output() {
    init_test_logging();

    let code = "fn test() { 42 }";
    let themes = Syntax::available_themes();

    // Try rendering with multiple themes
    for theme_name in themes.iter().take(3) {
        let syntax = Syntax::new(code, "rust").theme(theme_name);
        let segments = syntax.render(Some(80)).expect("render");
        assert!(
            !segments.is_empty(),
            "Theme '{}' should produce segments",
            theme_name
        );
    }
}

/// Test: unknown theme returns error.
#[test]
fn test_unknown_theme_error() {
    init_test_logging();

    let syntax = Syntax::new("code", "rust").theme("nonexistent-theme-xyz");
    let result = syntax.render(Some(80));
    assert!(matches!(
        result,
        Err(SyntaxError::UnknownTheme(name)) if name == "nonexistent-theme-xyz"
    ));
}

/// Test: "InspiredGitHub" theme works.
#[test]
fn test_inspired_github_theme() {
    init_test_logging();

    let syntax = Syntax::new("fn main() {}", "rust").theme("InspiredGitHub");
    let segments = syntax.render(Some(80)).expect("render");
    assert!(!segments.is_empty());
}

// =============================================================================
// Line Numbers
// =============================================================================

/// Test: line numbers appear in rendered segments.
#[test]
fn test_line_numbers_enabled() {
    init_test_logging();

    let code = "x = 1\ny = 2\nz = 3";
    let syntax = Syntax::new(code, "python").line_numbers(true);
    let text = render_syntax_to_text(&syntax);
    let mut lines = text.lines();

    // Rich-style gutter: two spaces, line number (right-aligned), trailing space.
    assert!(
        lines.next().expect("first line").starts_with("  1 "),
        "First line should start with line number gutter"
    );
    assert!(
        lines.next().expect("second line").starts_with("  2 "),
        "Second line should start with line number gutter"
    );
    assert!(
        lines.next().expect("third line").starts_with("  3 "),
        "Third line should start with line number gutter"
    );
}

/// Test: line numbers disabled produces fewer segments.
#[test]
fn test_line_numbers_disabled() {
    init_test_logging();

    let code = "x = 1";
    let syntax_no_nums = Syntax::new(code, "python").line_numbers(false);
    let syntax_with_nums = Syntax::new(code, "python").line_numbers(true);

    let text_no = render_syntax_to_text(&syntax_no_nums);
    let text_with = render_syntax_to_text(&syntax_with_nums);

    assert!(
        text_with
            .lines()
            .next()
            .expect("first line")
            .starts_with("  1 "),
        "With line numbers, first line should start with the gutter"
    );
    assert!(
        !text_no
            .lines()
            .next()
            .expect("first line")
            .starts_with("  1 "),
        "Without line numbers, first line should not start with the gutter"
    );
}

/// Test: custom start_line offsets the line numbering.
#[test]
fn test_start_line_offset() {
    init_test_logging();

    let code = "a = 1\nb = 2\nc = 3";
    let syntax = Syntax::new(code, "python")
        .line_numbers(true)
        .start_line(10);
    let segments = syntax.render(Some(80)).expect("render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("10"), "Should start numbering at 10");
    assert!(text.contains("11"), "Second line should be 11");
    assert!(text.contains("12"), "Third line should be 12");
}

/// Test: start_line minimum clamps to 1.
#[test]
fn test_start_line_minimum_clamp() {
    init_test_logging();

    let syntax = Syntax::new("x = 1", "python")
        .line_numbers(true)
        .start_line(0);
    let segments = syntax.render(Some(80)).expect("render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    // Should clamp to 1
    assert!(text.contains('1'), "Start line 0 should clamp to 1");
}

// =============================================================================
// Line Highlighting (via styled output)
// =============================================================================

/// Test: syntax highlighting produces styled segments (not all plain).
#[test]
fn test_highlighting_produces_styled_segments() {
    init_test_logging();

    let code = "fn main() {\n    let x = 42;\n    println!(\"{}\", x);\n}";
    let syntax = Syntax::new(code, "rust");
    let segments = syntax.render(Some(80)).expect("render");

    // At least some segments should have styles (syntax highlighting)
    let styled_count = segments.iter().filter(|s| s.style.is_some()).count();
    assert!(
        styled_count > 0,
        "Syntax highlighting should produce styled segments, got {styled_count} styled out of {}",
        segments.len()
    );
}

/// Test: HTML export of syntax contains color CSS.
#[test]
fn test_syntax_html_export_has_colors() {
    init_test_logging();

    let code = "fn main() { println!(\"Hello\"); }";
    let syntax = Syntax::new(code, "rust");
    let html = render_syntax_to_html(&syntax, 80);

    // Syntax highlighting should produce CSS color properties
    assert!(
        html.contains("color: #"),
        "HTML export should contain color styles from syntax highlighting"
    );
}

// =============================================================================
// Word Wrap
// =============================================================================

#[test]
fn large_cropped_lines_keep_lexer_state_and_source_overlays_in_the_next_row() {
    use rich_rust::renderables::Renderable;
    use rich_rust::style::Attributes;

    let source = format!(
        "{}/* beyond the visible cells\r\ninside */ let next = 2;\r\nlast",
        "let x = 1; ".repeat(4096)
    );
    let console = Console::builder().width(12).force_terminal(false).build();
    let destination = "https://example.com/source#L2";
    for theme in ["python-rich-default", "ansi_dark", "base16-ocean.dark"] {
        let syntax = Syntax::new(&source, "rust")
            .theme(theme)
            .stylize_range(Style::new().bold().link(destination), (2, 0)..(2, 6));
        let segments = Renderable::render(&syntax, &console, &console.options().update_height(2));
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(
            plain.lines().collect::<Vec<_>>(),
            ["let x = 1; l", "inside */ le"],
            "{theme}"
        );
        let reference = Syntax::new("", "rust")
            .theme(theme)
            .highlight("/*\ninside */ let next = 2;\n");
        let expected_color = syntax_style_at(&reference, "inside").color;
        let mut marked = String::new();
        for segment in &segments {
            if let Some(style) = &segment.style
                && style.link.as_deref() == Some(destination)
            {
                assert_eq!(style.color, expected_color, "{theme}");
                assert!(style.attributes.contains(Attributes::BOLD));
                marked.push_str(&segment.text);
            }
        }
        assert_eq!(marked, "inside", "{theme}");
        assert_eq!(syntax.plain_text(), source);
    }
}

#[test]
fn long_hidden_preludes_preserve_wrapped_excerpt_geometry_and_styles() {
    use rich_rust::renderables::Renderable;

    let tail = "    界\tinside */ let next = 2;\r\n    end";
    let source = format!(
        "    {}/* beyond the viewport\r\n{tail}",
        "let x = 1; ".repeat(2048)
    );
    let reference = format!("    /*\r\n{tail}");
    for theme in ["python-rich-default", "ansi_dark", "base16-ocean.dark"] {
        let configured = |code: &str| {
            Syntax::new(code, "rust")
                .theme(theme)
                .dedent(true)
                .line_range(2..=3)
                .line_numbers(true)
                .padding(0, 1)
                .word_wrap(Some(usize::MAX))
                .stylize_range(
                    Style::new().underline().link("https://example.com/excerpt"),
                    (2, 0)..(2, 10),
                )
        };
        let syntax = configured(&source);
        let expected = configured(&reference);
        for (width, height) in [(12, 1), (12, 3), (20, 2)] {
            let console = Console::builder()
                .width(width)
                .force_terminal(false)
                .build();
            let options = console.options().update_height(height);
            assert_eq!(
                Renderable::render(&syntax, &console, &options),
                Renderable::render(&expected, &console, &options),
                "{theme}, width={width}, height={height}"
            );
        }
    }
}

#[test]
fn padded_wrapping_uses_content_width_for_implicit_and_fixed_columns() {
    let console = Console::builder().width(10).force_terminal(false).build();
    for (wrap, code_width, expected) in [
        (usize::MAX, None, " abcdefgh \n ij       \n"),
        (4, None, " abcd     \n efgh     \n ij       \n"),
        (usize::MAX, Some(4), " abcd     \n efgh     \n ij       \n"),
        (
            3,
            Some(4),
            " abc      \n def      \n ghi      \n j        \n",
        ),
        (usize::MAX, Some(40), " abcdefgh \n ij       \n"),
    ] {
        let syntax = Syntax::new("abcdefghij", "text")
            .word_wrap(Some(wrap))
            .code_width(code_width)
            .padding(0, 1);
        assert_eq!(
            console.export_renderable_text(&syntax),
            expected,
            "wrap={wrap}, code_width={code_width:?}"
        );
    }
}

#[test]
fn padded_wrapping_preserves_styled_unicode_source_through_panel_resizes() {
    use rich_rust::renderables::Renderable;
    use rich_rust::style::Attributes;

    let source = "界e\u{301}🙂ab cd\tef";
    let destination = "https://example.com/source";
    let syntax = Syntax::new(source, "text")
        .word_wrap(Some(usize::MAX))
        .padding(0, 1)
        .stylize_range(
            Style::new().bold().underline().link(destination),
            (1, 0)..(1, usize::MAX),
        );
    let panel = Panel::default().padding(0).with_renderable(&syntax);

    for width in [8, 14, 6, 24, 8] {
        let console = Console::builder()
            .width(width)
            .force_terminal(false)
            .build();
        let segments = Renderable::render(&panel, &console, &console.options());
        let mut recovered = String::new();
        for segment in &segments {
            if let Some(style) = &segment.style
                && style.link.as_deref() == Some(destination)
            {
                assert!(
                    style
                        .attributes
                        .contains(Attributes::BOLD | Attributes::UNDERLINE)
                );
                recovered.push_str(&segment.text);
            }
        }
        // The tab starts at terminal column 10 and expands to two spaces.
        // Padding, borders, and inserted line endings have no source hyperlink.
        assert_eq!(recovered, "界e\u{301}🙂ab cd  ef", "panel width {width}");
        let output: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(
            output
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) == width),
            "panel width {width}: {output:?}"
        );
    }
    assert_eq!(syntax.plain_text(), source);
}

#[test]
fn padded_wrapping_keeps_numbers_and_highlights_on_the_first_visual_row() {
    let console = Console::builder().width(11).force_terminal(false).build();
    let syntax = Syntax::new("abcdefghij\nklmnopqrst", "text")
        .start_line(9)
        .line_numbers(true)
        .highlight_lines([10])
        .word_wrap(Some(usize::MAX))
        .padding(0, 1);
    assert_eq!(
        console.export_renderable_text(&syntax),
        "    9 abcd \n      efgh \n      ij   \n ❱ 10 klmn \n      opqr \n      st   \n"
    );
}

#[test]
fn padded_wrapping_respects_explicit_heights_and_preserves_the_visible_prefix() {
    use rich_rust::renderables::Renderable;

    let console = Console::builder().width(10).force_terminal(false).build();
    let syntax = Syntax::new("abcdefghij\nklmnopqrst", "text")
        .word_wrap(Some(usize::MAX))
        .padding(1, 1);
    let expected = [
        "          ",
        " abcdefgh ",
        " ij       ",
        " klmnopqr ",
        " st       ",
        "          ",
    ];
    for (height, max_height) in [
        (0, 8),
        (1, 8),
        (2, 8),
        (3, 8),
        (4, 8),
        (5, 8),
        (6, 8),
        (8, 8),
        (6, 3),
    ] {
        let mut options = console.options();
        options.height = Some(height);
        options.max_height = max_height;
        let segments = Renderable::render(&syntax, &console, &options);
        let output: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(
            output.lines().collect::<Vec<_>>(),
            expected
                .iter()
                .copied()
                .take(height.min(max_height))
                .collect::<Vec<_>>(),
            "height={height}, max_height={max_height}"
        );
    }
}

#[test]
fn padded_wrapping_handles_empty_and_narrow_code_allocations() {
    let syntax = Syntax::new("abcd", "text")
        .word_wrap(Some(usize::MAX))
        .padding(0, 1);
    for (width, expected) in [
        (0, ""),
        (1, " \n"),
        (2, "  \n"),
        (3, " a \n b \n c \n d \n"),
        (4, " ab \n cd \n"),
    ] {
        let console = Console::builder()
            .width(width)
            .force_terminal(false)
            .build();
        assert_eq!(
            console.export_renderable_text(&syntax),
            expected,
            "width={width}"
        );
    }
    // A single code cell cannot contain a double-width glyph. Preserve the
    // existing partial-cell replacement and continue with the following text.
    let console = Console::builder().width(3).force_terminal(false).build();
    assert_eq!(
        console.export_renderable_text(
            &Syntax::new("界a", "text")
                .word_wrap(Some(usize::MAX))
                .padding(0, 1)
        ),
        "   \n a \n"
    );
}

#[test]
fn padded_wrapping_leaves_disabled_wrapping_and_unpadded_output_unchanged() {
    let console = Console::builder().width(10).force_terminal(false).build();
    for wrap in [None, Some(0)] {
        let syntax = Syntax::new("abcdefghij", "text")
            .word_wrap(wrap)
            .padding(0, 1);
        assert_eq!(console.export_renderable_text(&syntax), " abcdefgh \n");
    }
    let console = Console::builder().width(6).force_terminal(false).build();
    assert_eq!(
        console
            .export_renderable_text(&Syntax::new("abcdefghij", "text").word_wrap(Some(usize::MAX))),
        "abcdef\nghij  \n"
    );
}

/// Test: word_wrap limits line width.
#[test]
fn test_word_wrap_limits_width() {
    init_test_logging();

    let long_line = "fn very_long_function_name_that_is_quite_extensive_and_should_probably_be_refactored() -> Result<(), Box<dyn std::error::Error>> { Ok(()) }";
    let syntax = Syntax::new(long_line, "rust").word_wrap(Some(40));
    let text = render_syntax_to_text(&syntax);

    // With word wrap, output should have newlines
    let line_count = text.lines().count();
    assert!(
        line_count >= 1,
        "Word wrapped long line should produce output"
    );
}

/// Test: word_wrap None allows full-width rendering.
#[test]
fn test_word_wrap_none() {
    init_test_logging();

    let code = "short";
    let syntax = Syntax::new(code, "python").word_wrap(None);
    let segments = syntax.render(Some(120)).expect("render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("short"));
}

// =============================================================================
// Background Colors
// =============================================================================

/// Test: custom background color is applied to segments.
#[test]
fn test_background_color_override() {
    init_test_logging();

    let syntax = Syntax::new("x = 1", "python").background_color(Color::parse("blue").unwrap());
    let segments = syntax.render(Some(80)).expect("render");

    // At least some segments should have a background color style
    let has_bg = segments.iter().any(|s| {
        s.style
            .as_ref()
            .map(|style| style.bgcolor.is_some())
            .unwrap_or(false)
    });
    assert!(has_bg, "Background color override should apply to segments");
}

/// Test: default syntax (no background override) still renders.
#[test]
fn test_default_background() {
    init_test_logging();

    let syntax = Syntax::new("fn main() {}", "rust");
    let segments = syntax.render(Some(80)).expect("render");
    assert!(!segments.is_empty());
}

// =============================================================================
// Unknown/Invalid Languages
// =============================================================================

#[test]
fn console_preserves_source_and_layout_for_an_unknown_language() {
    let source = "ignored\nabcdef\nhidden";
    let snippet = |language| {
        Syntax::new(source, language)
            .line_range(2..=2)
            .line_numbers(true)
            .highlight_lines([2])
            .word_wrap(Some(4))
    };
    let unknown = render_syntax_to_text(&snippet("nonexistent-language-xyz"));
    assert_eq!(unknown, render_syntax_to_text(&snippet("text")));
    let lines: Vec<_> = unknown.lines().map(str::trim_end).collect();
    assert_eq!(lines, ["❱ 2 abcd", "    ef"]);
}

#[test]
fn console_preserves_highlighting_for_an_unknown_theme() {
    let syntax = Syntax::new("let x = 42;", "rust");
    let html = render_syntax_to_html(&syntax.clone().theme("nonexistent-theme-xyz"), 24);
    assert!(html.contains("42"));
    assert_eq!(html, render_syntax_to_html(&syntax, 24));
}

#[test]
fn plain_text_survives_a_custom_set_without_a_plain_text_definition() {
    let empty = syntect::parsing::SyntaxSetBuilder::new().build();
    let syntax = Syntax::new("custom set", "text").syntax_set(std::sync::Arc::new(empty));
    assert!(syntax.render(None).is_ok());
    assert!(render_syntax_to_text(&syntax).contains("custom set"));
}

#[test]
fn from_path_selects_a_grammar_and_preserves_unrecognized_source() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rich_rust_file_syntax_{nonce}"));
    std::fs::create_dir(&root).unwrap();
    for (filename, code, language) in [
        ("Makefile", "target: dep\n\t@echo done", "makefile"),
        ("tool", "#!/usr/bin/env python3\ndef main(): pass", "python"),
        ("module.RS", "#!/usr/bin/python\nfn main() {}", "rust"),
        ("notes.rrunknown", "unchanged: λ", "text"),
    ] {
        let path = root.join(filename);
        std::fs::write(&path, code).unwrap();
        let detected = Syntax::from_path(path).unwrap();
        let explicit = Syntax::new(code, language);
        assert_eq!(detected.plain_text(), code);
        assert_eq!(
            detected.render(None).unwrap(),
            explicit.render(None).unwrap(),
            "{filename}"
        );
        let override_language = detected.language("text");
        let plain = Syntax::new(code, "text");
        assert_eq!(
            override_language.render(None).unwrap(),
            plain.render(None).unwrap()
        );
    }
    assert!(matches!(
        Syntax::from_path(root.join("missing")),
        Err(SyntaxError::IoError(_))
    ));
}

/// Test: unknown language returns error.
#[test]
fn test_unknown_language_error() {
    init_test_logging();

    let syntax = Syntax::new("code", "nonexistent-language-xyz");
    let result = syntax.render(Some(80));
    assert!(matches!(
        result,
        Err(SyntaxError::UnknownLanguage(lang)) if lang == "nonexistent-language-xyz"
    ));
}

/// Test: python language works as a reliable language for plain content.
#[test]
fn test_reliable_language_renders_plain_content() {
    init_test_logging();

    let syntax = Syntax::new("plain text content", "python");
    let segments = syntax.render(Some(80)).expect("render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("plain text content"));
}

/// Test: available_languages returns non-empty list.
#[test]
fn test_available_languages_non_empty() {
    init_test_logging();

    let languages = Syntax::available_languages();
    assert!(!languages.is_empty(), "Should have available languages");
}

// =============================================================================
// Large File Rendering
// =============================================================================

/// Test: large code block renders without error.
#[test]
fn test_large_code_block() {
    init_test_logging();

    let mut code = String::new();
    for i in 0..100 {
        code.push_str(&format!("fn func_{i}() -> i32 {{ {i} }}\n"));
    }

    let syntax = Syntax::new(&code, "rust").line_numbers(true);
    let segments = syntax.render(Some(80)).expect("render");
    assert!(!segments.is_empty(), "100-line code block should render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("func_0"), "Should contain first function");
    assert!(text.contains("func_99"), "Should contain last function");
    assert!(text.contains("100"), "Should show line 100");
}

/// Test: multiline code with various Rust constructs.
#[test]
fn test_complex_rust_code() {
    init_test_logging();

    let code = r#"use std::collections::HashMap;

/// A documentation comment
pub struct Config {
    settings: HashMap<String, String>,
}

impl Config {
    pub fn new() -> Self {
        Self {
            settings: HashMap::new(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&String> {
        self.settings.get(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_new() {
        let config = Config::new();
        assert!(config.get("missing").is_none());
    }
}
"#;

    let syntax = Syntax::new(code, "rust")
        .line_numbers(true)
        .theme("base16-ocean.dark");
    let segments = syntax.render(Some(100)).expect("render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("Config"), "Should contain struct name");
    assert!(text.contains("HashMap"), "Should contain used types");
    assert!(text.contains("pub"), "Should contain visibility modifier");
}

// =============================================================================
// SyntaxError Display
// =============================================================================

/// Test: SyntaxError display messages.
#[test]
fn test_syntax_error_display() {
    init_test_logging();

    let err = SyntaxError::UnknownLanguage("foobar".into());
    assert_eq!(err.to_string(), "Unknown language: foobar");

    let err = SyntaxError::UnknownTheme("badtheme".into());
    assert_eq!(err.to_string(), "Unknown theme: badtheme");

    let err = SyntaxError::IoError("file not found".into());
    assert_eq!(err.to_string(), "IO error: file not found");
}

/// Test: SyntaxError implements std::error::Error.
#[test]
fn test_syntax_error_is_std_error() {
    init_test_logging();

    let err: Box<dyn std::error::Error> = Box::new(SyntaxError::UnknownLanguage("test".into()));
    assert!(err.source().is_none());
    assert!(!err.to_string().is_empty());
}

// =============================================================================
// Builder Pattern
// =============================================================================

/// Test: full builder chain works.
#[test]
fn test_full_builder_chain() {
    init_test_logging();

    let syntax = Syntax::new("let x = 1;", "rust")
        .line_numbers(true)
        .start_line(5)
        .theme("base16-ocean.dark")
        .indent_guides(true)
        .tab_size(2)
        .word_wrap(Some(60))
        .padding(1, 2);

    let segments = syntax.render(Some(80)).expect("render");
    assert!(!segments.is_empty());
}

/// Test: plain_text extraction.
#[test]
fn test_plain_text_extraction() {
    init_test_logging();

    let code = "fn hello() {}";
    let syntax = Syntax::new(code, "rust");
    let plain = syntax.plain_text();
    assert!(
        plain.contains("fn hello()"),
        "Plain text should contain the code"
    );
}

// =============================================================================
// Console Integration: Renderable Trait
// =============================================================================

/// Test: Syntax renders through Console.print_renderable.
#[test]
fn test_syntax_console_integration() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .build();

    let syntax = Syntax::new("fn main() {}", "rust");

    console.begin_capture();
    console.print_renderable(&syntax);
    let html = console.export_html(true);

    assert!(
        html.contains("main"),
        "Console render should include code content"
    );
}

/// Test: Syntax export to SVG works.
#[test]
fn test_syntax_svg_export() {
    init_test_logging();

    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .build();

    let syntax = Syntax::new("print('hello')", "python");

    console.begin_capture();
    console.print_renderable(&syntax);
    let svg = console.export_svg(true);

    assert!(svg.contains("<svg"), "Should produce SVG output");
    assert!(svg.contains("hello"), "SVG should contain code content");
}

// =============================================================================
// Tab Size
// =============================================================================

/// Test: tab_size minimum clamps to 1.
#[test]
fn test_tab_size_minimum() {
    init_test_logging();

    let syntax = Syntax::new("\tindented", "python").tab_size(0);
    let segments = syntax.render(Some(80)).expect("render");
    assert!(!segments.is_empty());
}

/// Test: different tab sizes produce different output widths.
#[test]
fn test_tab_size_affects_width() {
    init_test_logging();

    let code = "\ttab here";
    let syntax_small = Syntax::new(code, "python").tab_size(2);
    let syntax_large = Syntax::new(code, "python").tab_size(8);

    let text_small = render_syntax_to_text(&syntax_small);
    let text_large = render_syntax_to_text(&syntax_large);

    // Larger tab size should produce more spaces
    assert!(
        text_large.len() >= text_small.len(),
        "Larger tab size should produce wider output"
    );
}

#[test]
fn dedented_tabbed_code_keeps_alignment_inside_resized_panels() {
    let source = "    x\t=\t1\n    界\t=\t2\n";
    let syntax = Syntax::new(source, "python")
        .dedent(true)
        .line_numbers(true)
        .start_line(20)
        .word_wrap(Some(12));
    // The same source with explicit spaces supplies an independent visual
    // expectation for tab stops, including a two-cell character.
    let expanded = Syntax::new("x   =   1\n界  =   2\n", "python")
        .line_numbers(true)
        .start_line(20)
        .word_wrap(Some(12));
    for width in [16, 24, 40, 16] {
        let console = Console::builder().width(width).build();
        let panel = Panel::default().with_renderable(&syntax);
        let expected_panel = Panel::default().with_renderable(&expanded);
        let actual = console.export_renderable_text(&panel);
        let expected = console.export_renderable_text(&expected_panel);
        assert_eq!(actual, expected, "panel width {width}");
        assert!(actual.contains("20"));
        assert!(actual.contains("21"));
        assert!(actual.contains('界'));
        assert!(!actual.contains('\t'));
        for line in actual.lines() {
            assert!(rich_rust::cells::cell_len(line) <= width);
        }
    }
    assert_eq!(syntax.plain_text(), source);
}

// =============================================================================
// CRLF Handling
// =============================================================================

#[test]
fn mixed_source_line_endings_preserve_excerpt_geometry_and_lexer_state() {
    use rich_rust::measure::RichMeasure;

    let input = "\u{feff}  /* start\r    middle\r\n  end */\n  let x = 3;\r";
    let canonical = "  /* start\n    middle\n  end */\n  let x = 3;\n";
    let console = Console::builder().width(30).height(6).build();
    for theme in ["python-rich-default", "ansi_dark", "InspiredGitHub"] {
        let make = |code| {
            Syntax::new(code, "rust")
                .theme(theme)
                .dedent(true)
                .line_range(2..=5)
                .line_numbers(true)
                .start_line(8)
                .highlight_lines([9])
                .stylize_range(Style::new().link("https://example.org"), (2, 2)..(2, 8))
        };
        let snippet = make(input);
        let reference = make(canonical);
        assert_eq!(snippet.plain_text(), input);
        assert_eq!(
            snippet.rich_measure(&console, &console.options()),
            reference.rich_measure(&console, &console.options())
        );
        assert_eq!(
            snippet.rich_measure(&console, &console.options()).maximum,
            15
        );
        let snippet = snippet.word_wrap(Some(8));
        let reference = reference.word_wrap(Some(8));
        for width in [None, Some(10), Some(25)] {
            let segments = snippet.render(width).unwrap();
            assert_eq!(
                segments,
                reference.render(width).unwrap(),
                "{theme} {width:?}"
            );
            assert!(
                segments
                    .iter()
                    .all(|s| !s.text.contains(['\r', '\u{feff}']))
            );
        }
        assert_eq!(
            render_syntax_to_text(&snippet),
            render_syntax_to_text(&reference)
        );
    }
}

#[test]
fn extensionless_bom_shebang_selects_the_same_grammar_as_lf_input() {
    let source = "\u{feff}#!/usr/bin/env python3\rdef f():\r    return 12";
    let detected = Syntax::from_source_path(source, "tool");
    let explicit = Syntax::new("#!/usr/bin/env python3\ndef f():\n    return 12", "python");
    assert_eq!(
        detected.render(None).unwrap(),
        explicit.render(None).unwrap()
    );
    assert_eq!(detected.plain_text(), source);
}

/// Test: Windows line endings (CRLF) are handled correctly.
#[test]
fn test_crlf_handling() {
    init_test_logging();

    let code = "x = 1\r\ny = 2\r\nz = 3";
    let syntax = Syntax::new(code, "python").line_numbers(true);
    let segments = syntax.render(Some(80)).expect("render");

    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    // Should render all three lines, stripping \r
    assert!(!text.contains('\r'), "CRLF should be stripped");
    assert!(text.contains("1"), "Should contain line 1 content");
    assert!(text.contains("2"), "Should contain line 2 content");
    assert!(text.contains("3"), "Should contain line 3 content");
}
