//! Syntax highlighting renderable.
//!
//! This module provides syntax highlighting for code using the syntect library.
//! It supports numerous programming languages and themes out of the box.
//!
//! # Feature Flag
//!
//! This module requires the `syntax` feature to be enabled:
//!
//! ```toml
//! [dependencies]
//! rich_rust = { version = "0.1", features = ["syntax"] }
//! ```
//!
//! Or enable all optional features with:
//!
//! ```toml
//! rich_rust = { version = "0.1", features = ["full"] }
//! ```
//!
//! # Dependencies
//!
//! Enabling this feature adds the [`syntect`](https://docs.rs/syntect) crate as a dependency,
//! which provides the underlying syntax definitions and theme support.
//!
//! # Basic Usage
//!
//! ```rust,ignore
//! use rich_rust::renderables::syntax::Syntax;
//!
//! // Create a syntax-highlighted code block
//! let code = r#"fn main() { println!("Hello"); }"#;
//! let syntax = Syntax::new(code, "rust");
//! let segments = syntax.render(None)?;
//! ```
//!
//! # Line Numbers and Themes
//!
//! ```rust,ignore
//! use rich_rust::renderables::syntax::Syntax;
//!
//! let code = "def hello():\n    print('world')";
//! let syntax = Syntax::new(code, "python")
//!     .line_numbers(true)
//!     .start_line(10)  // Start numbering from line 10
//!     .theme("python-rich-default");
//!
//! let segments = syntax.render(None)?;
//! ```
//!
//! # Loading from Files
//!
//! ```rust,ignore
//! use rich_rust::renderables::syntax::Syntax;
//!
//! // Auto-detect language from file extension
//! let syntax = Syntax::from_path("src/main.rs")?
//!     .line_numbers(true)
//!     .theme("InspiredGitHub");
//! ```
//!
//! # Available Themes
//!
//! Call [`Syntax::available_themes()`] to list all built-in themes. Common themes include:
//! - `python-rich-default` (default compatibility mode)
//! - `monokai` (alias for the default compatibility palette)
//! - `Dracula`, `Nord`, and `Catppuccin Mocha` from the supplementary pack
//! - `base16-ocean.light`
//! - `InspiredGitHub`
//! - `Solarized (dark)`
//! - `Solarized (light)`
//!
//! # Supported Languages
//!
//! Call [`Syntax::available_languages()`] to list all supported languages. The bundled
//! Syntect definitions and supplementary two-face grammars cover Rust, Python,
//! JavaScript, TypeScript/TSX, TOML, Dockerfile, Go, Java, and many more.
//! Use [`Syntax::syntax_set`] to replace the bundled registries or
//! [`Syntax::extra_syntax_set`] to extend them with local grammars.
//!
//! # Known Limitations
//!
//! - **Theme loading**: Custom `.tmTheme` loading is opt-in and requires reading and parsing theme
//!   files from disk. Prefer reusing loaded theme sets to avoid repeated parsing.
//! - **Syntax definitions**: Custom `.sublime-syntax` loading is opt-in and requires reading and
//!   parsing syntax definitions from disk. Prefer reusing loaded syntax sets to avoid repeated parsing.
//! - **Large files**: Use [`Syntax::render_stream`] to display source one physical line at a time.
//! - **Word wrap**: Wrap is supported (use `word_wrap(Some(width))`), and is whitespace-preserving
//!   (tuned for code rather than prose reflow).

use crate::cells;
use crate::color::{Color, ColorTriplet, blend_rgb};
use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::segment::Segment;
use crate::style::Style;
use crate::text::Text;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, BufRead};
use std::ops::{Bound, Range, RangeBounds};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::LazyLock;

use syntect::highlighting::{
    HighlightIterator, HighlightState, Highlighter, ScopeSelectors, Theme, ThemeSet,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet, SyntaxSetBuilder};
use syntect::util::LinesWithEndings;
use two_face::theme::EmbeddedLazyThemeSet;

static SYNTAX_SET: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static EXTRA_SYNTAX_SET: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);
static THEME_SET: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);
static EXTRA_THEME_SET: LazyLock<EmbeddedLazyThemeSet> = LazyLock::new(two_face::theme::extra);

const PYTHON_RICH_THEME: &str = "python-rich-default";
const PYTHON_RICH_FALLBACK_THEME: &str = "base16-ocean.dark";

static ANSI_DARK_THEME: LazyLock<ScopeSyntaxTheme> = LazyLock::new(|| ScopeSyntaxTheme::ansi(true));
static ANSI_LIGHT_THEME: LazyLock<ScopeSyntaxTheme> =
    LazyLock::new(|| ScopeSyntaxTheme::ansi(false));
static PYTHON_RICH_SCOPE_THEME: LazyLock<ScopeSyntaxTheme> =
    LazyLock::new(ScopeSyntaxTheme::python_rich);
static RUST_IDENTIFIER: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"\A[_\p{XID_Start}]\p{XID_Continue}*")
        .expect("valid Rust Unicode identifier pattern")
});

/// Palettes mapped to lexical scopes rather than another theme's RGB colors
/// or the spelling of individual tokens. String contents, comments and plain
/// text must retain their lexical identity even when they resemble operators.
struct ScopeSyntaxTheme {
    default_style: Style,
    styles: Vec<(ScopeSelectors, Style)>,
}

impl ScopeSyntaxTheme {
    fn ansi(dark: bool) -> Self {
        let brightness = u8::from(dark) * 8;
        let color = |index: u8| Style::new().color(Color::from_ansi(index + brightness));
        let styles = [
            (
                "text.whitespace",
                Style::new().color(Color::from_ansi(if dark { 8 } else { 7 })),
            ),
            ("comment", Style::new().dim()),
            ("comment.line.preprocessor, meta.preprocessor", color(6)),
            ("keyword, storage", color(4)),
            ("keyword.operator", Style::new()),
            (
                "keyword.operator.word, keyword.operator.logical.python",
                color(5),
            ),
            ("storage.type, support.type, entity.name.type", color(6)),
            (
                "storage.type.function, storage.type.class, storage.type.struct, storage.type.enum, storage.type.trait",
                color(4),
            ),
            ("support.function, support.constant", color(6)),
            ("entity.name.function", color(2)),
            (
                "entity.name.namespace, entity.name.module",
                color(6).underline(),
            ),
            (
                "entity.name.class, entity.name.type.class",
                color(2).underline(),
            ),
            ("entity.name.exception", color(6)),
            (
                "entity.name.function.decorator, entity.name.tag.decorator, meta.function.decorator",
                color(5).bold(),
            ),
            ("variable, constant.other", color(1)),
            ("variable.parameter", Style::new()),
            ("variable.other.member", color(6)),
            ("constant.language", color(4)),
            ("entity.name.tag", Style::new().color(Color::from_ansi(12))),
            (
                // Syntect classifies Python docstrings as documentation
                // comments; Rich's Python lexer keeps them in String.Doc.
                "string, constant.character, comment.block.documentation.python",
                Style::new().color(Color::from_ansi(3)),
            ),
            ("constant.numeric", color(4)),
            ("markup.deleted", Style::new().color(Color::from_ansi(9))),
            ("markup.inserted", color(2)),
            ("markup.heading", Style::new().bold()),
            ("markup.heading.2", color(5).bold()),
            ("markup.prompt", Style::new().bold()),
            (
                "invalid",
                Style::new().color(Color::from_ansi(1)).underline(),
            ),
        ];
        Self::new(Style::new(), styles)
    }

    fn python_rich() -> Self {
        // Match the default Monokai families used by Python Rich. Syntect and
        // Pygments still differ in some language-specific classifications;
        // never infer a class from token text or an unrelated theme's color.
        let plain = Style::new().color(Color::from_rgb(248, 248, 242));
        let keyword = Style::new().color(Color::from_rgb(102, 217, 239));
        let function = Style::new().color(Color::from_rgb(166, 226, 46));
        let operator = Style::new().color(Color::from_rgb(255, 70, 137));
        let number = Style::new().color(Color::from_rgb(174, 129, 255));
        let string = Style::new().color(Color::from_rgb(230, 219, 116));
        Self::new(
            plain.clone(),
            [
                (
                    "comment",
                    Style::new().color(Color::from_rgb(149, 144, 119)),
                ),
                ("keyword, storage, constant.language", keyword),
                (
                    "keyword.operator, keyword.control.import, keyword.control.from",
                    operator.clone(),
                ),
                (
                    "entity.name.function, entity.name.type, entity.name.class",
                    function.clone(),
                ),
                ("entity.name.tag", operator.clone()),
                ("entity.other.attribute-name", function.clone()),
                ("meta.interpolation", plain.clone()),
                ("markup.bold", plain.clone().bold()),
                ("markup.italic", plain.clone().italic()),
                (
                    "markup.bold markup.italic, markup.italic markup.bold",
                    plain.bold().italic(),
                ),
                (
                    "string, constant.character, punctuation.definition.string, comment.block.documentation.python",
                    string,
                ),
                (
                    "constant.numeric, constant.character.escape, constant.other.placeholder",
                    number,
                ),
                ("markup.deleted", operator),
                ("markup.inserted", function),
            ],
        )
    }

    fn new<const N: usize>(default_style: Style, styles: [(&str, Style); N]) -> Self {
        let styles = styles
            .into_iter()
            .map(|(selector, style)| {
                (
                    selector
                        .parse()
                        .expect("valid built-in syntax scope selector"),
                    style,
                )
            })
            .collect();
        Self {
            default_style,
            styles,
        }
    }

    fn style_for(&self, scopes: &ScopeStack) -> Style {
        self.styles
            .iter()
            .filter_map(|(selector, style)| {
                selector
                    .does_match(scopes.as_slice())
                    .map(|power| (power, style))
            })
            .max_by(|(left, _), (right, _)| left.cmp(right))
            .map_or_else(|| self.default_style.clone(), |(_, style)| style.clone())
    }
}

// Parsers see the entire line to carry lexical state across clipped text.
// Build styled spans only for source bytes that can reach the caller.
struct TokenOutput<'a> {
    text: &'a mut Text,
    remaining: usize,
}

impl TokenOutput<'_> {
    fn append(&mut self, token: &str, style: impl FnOnce() -> Style) {
        // The limit and every token boundary are source UTF-8 boundaries.
        let count = self.remaining.min(token.len());
        if count > 0 {
            self.text.append_styled(&token[..count], style());
            self.remaining -= count;
        }
    }
}

/// A scope parser has to outlive each physical line and seed source excerpts,
/// just like the RGB highlighter. No color quantization is involved.
struct ScopeSyntaxHighlighter<'a> {
    theme: &'static ScopeSyntaxTheme,
    state: ParseState,
    scopes: ScopeStack,
    background: Option<&'a Color>,
    keep_newlines: bool,
}

impl<'a> ScopeSyntaxHighlighter<'a> {
    fn new(
        syntax: &SyntaxReference,
        theme: &'static ScopeSyntaxTheme,
        background: Option<&'a Color>,
        keep_newlines: bool,
    ) -> Self {
        Self {
            theme,
            state: ParseState::new(syntax),
            scopes: ScopeStack::new(),
            background,
            keep_newlines,
        }
    }

    fn append_token(&self, token: &str, output: &mut TokenOutput<'_>) {
        let token = if self.keep_newlines {
            token
        } else {
            token.strip_suffix('\n').unwrap_or(token)
        };
        output.append(token, || {
            let style = self.theme.style_for(&self.scopes);
            match self.background {
                Some(background) => style.bgcolor(background.clone()),
                None => style,
            }
        });
    }

    fn highlight_line(
        &mut self,
        line: &str,
        syntax_set: &SyntaxSet,
        mut output: Option<TokenOutput<'_>>,
    ) {
        let Ok(operations) = self.state.parse_line(line, syntax_set) else {
            if let Some(mut output) = output {
                self.append_token(line, &mut output);
            }
            return;
        };
        let mut start = 0;
        for (end, operation) in operations {
            if start < end
                && let Some(output) = output.as_mut()
            {
                self.append_token(&line[start..end], output);
            }
            // Parser-generated scope operations are normally valid. A malformed
            // custom grammar must not discard the source or panic rendering.
            let _ = self.scopes.apply(&operation);
            start = end;
        }
        if start < line.len()
            && let Some(mut output) = output
        {
            self.append_token(&line[start..], &mut output);
        }
    }
}

/// Error type for syntax highlighting operations.
#[derive(Debug, Clone)]
pub enum SyntaxError {
    /// The specified language is not supported.
    UnknownLanguage(String),
    /// The specified theme is not found.
    UnknownTheme(String),
    /// Failed to read the file.
    IoError(String),
    /// Failed to load syntect assets from disk.
    LoadError(String),
}

impl std::fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownLanguage(lang) => write!(f, "Unknown language: {lang}"),
            Self::UnknownTheme(theme) => write!(f, "Unknown theme: {theme}"),
            Self::IoError(msg) => write!(f, "IO error: {msg}"),
            Self::LoadError(msg) => write!(f, "Load error: {msg}"),
        }
    }
}

impl std::error::Error for SyntaxError {}

/// A syntax-highlighted code block renderable.
///
/// Uses syntect for syntax highlighting with support for themes,
/// line numbers, and background colors.
#[derive(Debug, Clone)]
pub struct Syntax {
    /// The source code to highlight.
    code: String,
    /// The language for syntax highlighting.
    language: String,
    /// Retained to repeat detection if a custom grammar set is supplied.
    source_path: Option<PathBuf>,
    /// Remove indentation shared by all nonblank source lines.
    dedent: bool,
    /// Whether to show line numbers.
    line_numbers: bool,
    /// The starting line number (for excerpts).
    start_line: usize,
    /// Zero-based, half-open physical source lines to display.
    source_lines: Option<Range<usize>>,
    /// Displayed line numbers to mark in the gutter.
    highlight_lines: BTreeSet<usize>,
    /// Additional styles for selected portions of the highlighted source.
    stylized_ranges: Vec<SyntaxStyleRange>,
    /// The theme name to use.
    theme_name: String,
    /// Optional background color override.
    background_color: Option<Color>,
    /// Whether to show indentation guides.
    indent_guides: bool,
    /// Tab size for rendering.
    tab_size: usize,
    /// Optional word wrap width.
    word_wrap: Option<usize>,
    /// Width of the code column, excluding line numbers and outer padding.
    code_width: Option<usize>,
    /// Style for the line number column.
    line_number_style: Option<Style>,
    /// Padding around the code block.
    padding: (usize, usize),
    grammars: Grammars,
    /// Optional custom theme set (loaded from user paths).
    custom_theme_set: Option<Arc<ThemeSet>>,
}

impl Default for Syntax {
    fn default() -> Self {
        Self {
            code: String::new(),
            language: String::from("text"),
            source_path: None,
            dedent: false,
            line_numbers: false,
            start_line: 1,
            source_lines: None,
            highlight_lines: BTreeSet::new(),
            stylized_ranges: Vec::new(),
            theme_name: String::from(PYTHON_RICH_THEME),
            background_color: None,
            indent_guides: false,
            tab_size: 4,
            word_wrap: None,
            code_width: None,
            line_number_style: None,
            padding: (0, 0),
            grammars: Grammars::Bundled,
            custom_theme_set: None,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) enum Grammars {
    Bundled,
    Isolated(Arc<SyntaxSet>),
    Extended(Arc<SyntaxSet>),
}

impl Grammars {
    /// Keep each grammar with the registry that owns its linked context IDs.
    /// Only initialize the supplementary pack if a lookup reaches it.
    fn iter(&self) -> impl Iterator<Item = &SyntaxSet> {
        let (custom, bundled) = match self {
            Self::Bundled => (None, true),
            Self::Isolated(set) => (Some(set.as_ref()), false),
            Self::Extended(set) => (Some(set.as_ref()), true),
        };
        custom.into_iter().chain(
            [&SYNTAX_SET, &EXTRA_SYNTAX_SET]
                .into_iter()
                .take(if bundled { 2 } else { 0 })
                .map(LazyLock::force),
        )
    }
}

impl Syntax {
    /// Create a new syntax highlighted code block.
    ///
    /// # Arguments
    ///
    /// * `code` - The source code to highlight
    /// * `language` - The programming language (e.g., "rust", "python", "javascript")
    #[must_use]
    pub fn new(code: impl Into<String>, language: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            language: language.into(),
            ..Default::default()
        }
    }

    /// Read a UTF-8 file and detect its grammar by filename, extension, or first
    /// line (such as a shebang). Unrecognized files render as plain text.
    /// Use [`Self::language`] to override detection.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, SyntaxError> {
        let path = path.as_ref();
        let code = fs::read_to_string(path).map_err(|e| SyntaxError::IoError(e.to_string()))?;
        Ok(Self::from_source_path(code, path))
    }

    /// Read a source excerpt from a buffered stream, using the path as a hint
    /// for language detection. Lines are one-based as in [`Self::line_range`].
    ///
    /// A finite end stops at that line's first terminating CR or LF, or at EOF.
    /// CRLF counts as one break. If the final delimiter is CRLF and the caller
    /// reuses the reader, its LF remains available.
    /// This lets a pipe remain open and avoids loading or validating the rest
    /// of a large file. The prefix before the excerpt is retained for multiline
    /// lexer context. Line-number padding is based on the loaded source.
    /// An open-ended range reads to EOF. Invalid UTF-8 in the consumed source
    /// returns [`io::ErrorKind::InvalidData`].
    pub fn from_reader_range(
        mut reader: impl BufRead,
        path: impl AsRef<Path>,
        lines: impl RangeBounds<usize>,
    ) -> io::Result<Self> {
        let range = source_line_range(lines);
        let source = if range.is_empty() {
            String::new()
        } else if range.end == usize::MAX {
            io::read_to_string(reader)?
        } else {
            let mut bytes = Vec::new();
            let mut remaining = range.end;
            let mut previous_cr = false;
            while remaining > 0 {
                let chunk = match reader.fill_buf() {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => result?,
                };
                if chunk.is_empty() {
                    break;
                }
                let mut len = chunk.len();
                for (index, &byte) in chunk.iter().enumerate() {
                    if byte == b'\r' || (byte == b'\n' && !previous_cr) {
                        remaining -= 1;
                        if remaining == 0 {
                            len = index + 1;
                            break;
                        }
                    }
                    previous_cr = byte == b'\r';
                }
                bytes.extend_from_slice(&chunk[..len]);
                reader.consume(len);
            }
            String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
        };
        let mut syntax = Self::from_source_path(source, path);
        syntax.source_lines = Some(range);
        Ok(syntax)
    }

    /// Highlight in-memory source using its filename and first line for
    /// language detection. The path is used as metadata and is never opened.
    #[must_use]
    pub fn from_source_path(code: impl Into<String>, path: impl AsRef<Path>) -> Self {
        let code = code.into();
        let path = path.as_ref();
        let language = Self::detect_syntax(&Grammars::Bundled, path, &code)
            .map_or("Plain Text", |(_, syntax)| syntax.name.as_str());
        Self {
            source_path: Some(path.to_owned()),
            ..Self::new(code, language)
        }
    }

    fn detect_syntax<'a>(
        grammars: &'a Grammars,
        path: &Path,
        code: &str,
    ) -> Option<(&'a SyntaxSet, &'a SyntaxReference)> {
        let filename = path.file_name().and_then(|name| name.to_str());
        let extension = path.extension().and_then(|ext| ext.to_str());
        filename
            .and_then(|name| {
                grammars.iter().find_map(|set| {
                    set.find_syntax_by_extension(name)
                        .map(|syntax| (set, syntax))
                })
            })
            .or_else(|| {
                extension.and_then(|ext| {
                    grammars.iter().find_map(|set| {
                        set.find_syntax_by_extension(ext)
                            .map(|syntax| (set, syntax))
                    })
                })
            })
            .or_else(|| {
                extension.and_then(|ext| {
                    let language = Self::extension_to_language(ext);
                    grammars.iter().find_map(|set| {
                        set.find_syntax_by_token(&language)
                            .map(|syntax| (set, syntax))
                    })
                })
            })
            .or_else(|| {
                code.strip_prefix('\u{feff}')
                    .unwrap_or(code)
                    .split(['\n', '\r'])
                    .next()
                    .and_then(|line| {
                        grammars.iter().find_map(|set| {
                            set.find_syntax_by_first_line(line)
                                .map(|syntax| (set, syntax))
                        })
                    })
            })
    }

    /// Select an explicit language, including for files with ambiguous names.
    #[must_use]
    pub fn language(mut self, language: impl Into<String>) -> Self {
        self.language = language.into();
        self.source_path = None;
        self
    }

    /// Load a syntect syntax set from a folder of `.sublime-syntax` definitions.
    ///
    /// Use this to opt-in to custom / user-provided syntax definitions.
    ///
    /// # Errors
    ///
    /// Returns an error if the folder can't be read or the definitions can't be parsed.
    pub fn load_syntaxes_from_folder(
        folder: impl AsRef<Path>,
    ) -> Result<Arc<SyntaxSet>, SyntaxError> {
        let mut builder = SyntaxSetBuilder::new();
        builder
            .add_from_folder(folder, true)
            .map_err(|e| SyntaxError::LoadError(e.to_string()))?;
        Ok(Arc::new(builder.build()))
    }

    /// Load a syntect theme set from a folder of `.tmTheme` files.
    ///
    /// Use this to opt-in to custom / user-provided themes.
    ///
    /// # Errors
    ///
    /// Returns an error if the folder can't be read or the themes can't be parsed.
    pub fn load_themes_from_folder(folder: impl AsRef<Path>) -> Result<Arc<ThemeSet>, SyntaxError> {
        ThemeSet::load_from_folder(folder)
            .map(Arc::new)
            .map_err(|e| SyntaxError::LoadError(e.to_string()))
    }

    /// Replace the bundled grammars with a custom set. Use [`Self::extra_syntax_set`]
    /// to keep the bundled grammars available for fallback.
    /// Definitions should be loaded with `lines_include_newline = true` because
    /// highlighting preserves physical line endings.
    #[must_use]
    pub fn syntax_set(self, syntax_set: Arc<SyntaxSet>) -> Self {
        self.with_grammars(Grammars::Isolated(syntax_set))
    }

    /// Search a custom registry first and keep the bundled languages available.
    ///
    /// File detection looks up the full filename, extension, language alias,
    /// then first line. The custom set has priority at each step. Each grammar
    /// runs with its own registry, so load interdependent definitions together
    /// with [`Self::load_syntaxes_from_folder`]. Replaces any previous custom set.
    #[must_use]
    pub fn extra_syntax_set(self, syntax_set: Arc<SyntaxSet>) -> Self {
        self.with_grammars(Grammars::Extended(syntax_set))
    }

    pub(super) fn with_grammars(mut self, grammars: Grammars) -> Self {
        if let Some(path) = &self.source_path {
            self.language = Self::detect_syntax(&grammars, path, &self.code)
                .map_or("Plain Text", |(_, syntax)| syntax.name.as_str())
                .to_owned();
        }
        self.grammars = grammars;
        self
    }

    /// Add syntect themes (e.g. loaded via [`Self::load_themes_from_folder`]).
    /// A registered name overrides the built-in theme with the same name.
    #[must_use]
    pub fn theme_set(mut self, theme_set: Arc<ThemeSet>) -> Self {
        self.custom_theme_set = Some(theme_set);
        self
    }

    /// Map file extension to language name.
    fn extension_to_language(ext: &str) -> String {
        match ext.to_lowercase().as_str() {
            "rs" => "rust",
            "py" => "python",
            "js" => "javascript",
            "ts" => "typescript",
            "jsx" => "javascript",
            "tsx" => "typescript",
            "rb" => "ruby",
            "go" => "go",
            "java" => "java",
            "c" => "c",
            "cpp" | "cxx" | "cc" => "c++",
            "h" | "hpp" => "c++",
            "cs" => "c#",
            "php" => "php",
            "swift" => "swift",
            "kt" | "kts" => "kotlin",
            "scala" => "scala",
            "sh" | "bash" => "bash",
            "zsh" => "zsh",
            "fish" => "fish",
            "ps1" => "powershell",
            "sql" => "sql",
            "html" | "htm" => "html",
            "css" => "css",
            "scss" => "scss",
            "less" => "less",
            "json" => "json",
            "yaml" | "yml" => "yaml",
            "toml" => "toml",
            "xml" => "xml",
            "md" | "markdown" => "markdown",
            "r" => "r",
            "lua" => "lua",
            "perl" | "pl" => "perl",
            "vim" => "vim",
            "dockerfile" => "dockerfile",
            "makefile" => "makefile",
            _ => ext,
        }
        .to_string()
    }

    /// Enable or disable line numbers.
    #[must_use]
    pub fn line_numbers(mut self, enabled: bool) -> Self {
        self.line_numbers = enabled;
        self
    }

    /// Remove whitespace shared by all nonblank lines before highlighting.
    ///
    /// Spaces and tabs are distinct when finding the common prefix; tabs are
    /// expanded afterwards for display. Blank lines retain their line breaks,
    /// and [`Self::line_range`] still refers to the original source line numbers.
    #[must_use]
    pub fn dedent(mut self, enabled: bool) -> Self {
        self.dedent = enabled;
        self
    }

    /// Set the starting line number (useful for code excerpts).
    #[must_use]
    pub fn start_line(mut self, line: usize) -> Self {
        self.start_line = line.max(1);
        self
    }

    /// Show a range of one-based source lines, preserving their syntax context.
    ///
    /// For example, `line_range(3..=5)` shows three lines, `line_range(..=5)`
    /// shows the first five, and `line_range(3..)` continues to the end.
    /// [`Self::start_line`] changes displayed numbers only.
    #[must_use]
    pub fn line_range(mut self, lines: impl RangeBounds<usize>) -> Self {
        self.source_lines = Some(source_line_range(lines));
        self
    }

    /// Mark the supplied displayed line numbers with a pointer in the number gutter.
    /// Wrapped continuations are left unmarked. Enable the gutter with [`Self::line_numbers`].
    #[must_use]
    pub fn highlight_lines(mut self, lines: impl IntoIterator<Item = usize>) -> Self {
        self.highlight_lines = lines.into_iter().collect();
        self
    }

    /// Overlay a style on a half-open range of code, for example to underline
    /// an error while keeping the colors supplied by the lexer.
    ///
    /// Coordinates are (one-based physical line, zero-based Unicode character
    /// index) after dedenting and expanding tabs, before wrapping or cropping.
    /// Displayed line numbers and gutters do not affect these coordinates.
    /// Columns beyond the line clamp to its end. A range referencing a missing
    /// line is ignored. Later overlays take precedence where styles conflict.
    #[must_use]
    pub fn stylize_range(mut self, style: Style, range: Range<(usize, usize)>) -> Self {
        self.stylized_ranges.push(SyntaxStyleRange {
            range,
            style,
            before: false,
        });
        self
    }

    /// Apply a range style underneath existing styles, using the same
    /// coordinates as [`Self::stylize_range`].
    #[must_use]
    pub fn stylize_range_before(mut self, style: Style, range: Range<(usize, usize)>) -> Self {
        self.stylized_ranges.push(SyntaxStyleRange {
            range,
            style,
            before: true,
        });
        self
    }

    /// Set the theme for syntax highlighting.
    ///
    /// Common themes: "python-rich-default", "base16-ocean.dark", "base16-ocean.light",
    /// `InspiredGitHub`, `Solarized (dark)`, `Solarized (light)`.
    ///
    /// `ansi_dark` and `ansi_light` use the terminal's native colors and leave
    /// the background unset. Their token styles follow Syntect lexical scopes.
    /// An explicit background override still applies to tokens and padding.
    /// A supplied theme registry containing the same name takes precedence.
    #[must_use]
    pub fn theme(mut self, theme_name: impl Into<String>) -> Self {
        self.theme_name = theme_name.into();
        self
    }

    /// Override the background color.
    #[must_use]
    pub fn background_color(mut self, color: Color) -> Self {
        self.background_color = Some(color);
        self
    }

    /// Enable or disable indentation guides.
    #[must_use]
    pub fn indent_guides(mut self, enabled: bool) -> Self {
        self.indent_guides = enabled;
        self
    }

    /// Set the tab size.
    #[must_use]
    pub fn tab_size(mut self, size: usize) -> Self {
        self.tab_size = size.max(1);
        self
    }

    /// Set word wrap width.
    #[must_use]
    pub fn word_wrap(mut self, width: Option<usize>) -> Self {
        self.word_wrap = width;
        self
    }

    /// Set a fixed code-column width in terminal cells, excluding the number
    /// gutter and horizontal padding. A narrower parent shrinks the column.
    /// Long lines are cropped unless [`Self::word_wrap`] is enabled.
    #[must_use]
    pub fn code_width(mut self, width: impl Into<Option<usize>>) -> Self {
        self.code_width = width.into();
        self
    }

    /// Set the style for line numbers.
    #[must_use]
    pub fn line_number_style(mut self, style: Style) -> Self {
        self.line_number_style = Some(style);
        self
    }

    /// Set padding around the code block (top/bottom, left/right).
    #[must_use]
    pub fn padding(mut self, vertical: usize, horizontal: usize) -> Self {
        self.padding = (vertical, horizontal);
        self
    }

    /// List the bundled theme names, including the lazily loaded supplementary themes.
    #[must_use]
    pub fn available_themes() -> Vec<String> {
        let mut themes: Vec<String> = THEME_SET.themes.keys().cloned().collect();
        themes.extend(
            EmbeddedLazyThemeSet::theme_names()
                .iter()
                .map(|name| name.as_name().to_owned()),
        );
        themes
            .extend([PYTHON_RICH_THEME, "monokai", "ansi_dark", "ansi_light"].map(str::to_string));
        themes.sort();
        themes.dedup();
        themes
    }

    /// Get the sorted, deduplicated list of built-in and supplementary languages.
    #[must_use]
    pub fn available_languages() -> Vec<String> {
        Grammars::Bundled
            .iter()
            .flat_map(SyntaxSet::syntaxes)
            .map(|syntax| syntax.name.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// Check whether a name, extension, or plain-text alias resolves in the
    /// bundled language registries, without rendering any source.
    #[must_use]
    pub fn supports_language(language: &str) -> bool {
        Self::new("", language).resolve_syntax().is_some()
    }

    /// Check whether a bundled theme or compatibility alias resolves.
    #[must_use]
    pub fn supports_theme(name: &str) -> bool {
        Self::default().theme(name).resolve_theme().is_some()
    }

    fn plain_text_syntax(&self) -> (&SyntaxSet, &SyntaxReference) {
        self.grammars
            .iter()
            .find_map(|set| {
                set.find_syntax_by_name("Plain Text")
                    .map(|plain| (set, plain))
            })
            .unwrap_or_else(|| (&SYNTAX_SET, SYNTAX_SET.find_syntax_plain_text()))
    }

    fn resolve_syntax(&self) -> Option<(&SyntaxSet, &SyntaxReference)> {
        self.resolve_source_syntax(&self.code)
    }

    fn resolve_source_syntax(&self, code: &str) -> Option<(&SyntaxSet, &SyntaxReference)> {
        if let Some(path) = &self.source_path {
            // A supplementary grammar may add extensions to an existing name
            // (e.g. Clojure's .edn). Retain the registry selected by detection
            // instead of looking the name up again in the primary registry.
            return Some(
                Self::detect_syntax(&self.grammars, path, code)
                    .unwrap_or_else(|| self.plain_text_syntax()),
            );
        }
        let mut sets = self.grammars.iter();
        if let Some(syntax) = sets.find_map(|set| {
            set.find_syntax_by_token(&self.language)
                .or_else(|| set.find_syntax_by_extension(&self.language))
                .map(|syntax| (set, syntax))
        }) {
            return Some(syntax);
        }
        // User-loaded sets need not contain the built-in plain text definition.
        matches!(
            self.language.to_ascii_lowercase().as_str(),
            "text" | "plaintext" | "plain" | "txt"
        )
        .then(|| self.plain_text_syntax())
    }

    fn resolve_theme(&self) -> Option<&Theme> {
        if let Some(theme) = self.custom_theme() {
            return Some(theme);
        }
        // The compatibility palettes read lexical scopes directly. A backing
        // Syntect theme keeps their lexer initialization shared.
        let name = match self.theme_name.as_str() {
            PYTHON_RICH_THEME | "monokai" | "ansi_dark" | "ansi_light" => {
                PYTHON_RICH_FALLBACK_THEME
            }
            name => name,
        };
        THEME_SET.themes.get(name).or_else(|| {
            EmbeddedLazyThemeSet::theme_names()
                .iter()
                .find(|theme| theme.as_name() == name)
                .map(|&theme| EXTRA_THEME_SET.get(theme))
        })
    }

    /// Render the syntax-highlighted code to segments.
    ///
    /// # Errors
    ///
    /// Returns an error if the theme or language is not found. Printing through
    /// [`Console`](crate::console::Console) falls back to plain text for an
    /// unknown language and the built-in default theme for an unknown theme.
    pub fn render(&self, max_width: Option<usize>) -> Result<Vec<Segment<'_>>, SyntaxError> {
        let syntax = self
            .resolve_syntax()
            .ok_or_else(|| SyntaxError::UnknownLanguage(self.language.clone()))?;
        let theme = self
            .resolve_theme()
            .ok_or_else(|| SyntaxError::UnknownTheme(self.theme_name.clone()))?;
        Ok(self.render_resolved(
            max_width,
            usize::MAX,
            syntax,
            theme,
            self.uses_python_rich_theme(),
        ))
    }

    /// Render a UTF-8 reader incrementally with this block's settings, replacing
    /// its stored source. A path hint is rechecked against the first input line.
    /// Each completed physical line (CR, LF or CRLF) goes to `emit` before
    /// reading the next one. An unterminated final line is emitted with a
    /// newline at EOF, even at natural width.
    /// A finite [`Self::line_range`] stops at its final delimiter as in
    /// [`Self::from_reader_range`]. Earlier lines still seed the lexer.
    ///
    /// Only the current physical line, its rendered rows and lexer state are
    /// retained. The number gutter grows with the displayed line number, blank
    /// rows don't borrow indentation from future input, and range styles clip
    /// at EOF. Outer vertical padding is emitted separately, once per side.
    ///
    /// # Errors
    ///
    /// Returns `InvalidInput` for an unknown lexer or theme or for `dedent`,
    /// which requires inspecting the entire document. Read errors, invalid
    /// UTF-8 and callback errors stop the stream without replaying prior rows.
    ///
    /// ```
    /// use rich_rust::{Console, renderables::Syntax};
    /// let console = Console::new();
    /// Syntax::new("", "rust").line_numbers(true).render_stream(
    ///     &b"/* multi\nline */\n"[..], Some(console.width()),
    ///     |row| console.try_print_segments(row),
    /// )?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn render_stream(
        &self,
        mut reader: impl BufRead,
        max_width: Option<usize>,
        mut emit: impl FnMut(&[Segment<'static>]) -> io::Result<()>,
    ) -> io::Result<()> {
        if self.dedent {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "dedent requires the entire source and cannot be streamed",
            ));
        }
        let theme = self.resolve_theme().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                SyntaxError::UnknownTheme(self.theme_name.clone()),
            )
        })?;
        let range = if self.code_width == Some(0) && !self.line_numbers {
            0..0
        } else {
            self.source_lines.clone().unwrap_or(0..usize::MAX)
        };
        let mut buffer = Vec::new();
        let mut after_cr = false;
        let detect = self.source_path.is_some() && !range.is_empty();
        let first = if detect {
            read_source_line(&mut reader, &mut buffer, &mut after_cr)?
        } else {
            ""
        };
        let syntax = self.resolve_source_syntax(first).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                SyntaxError::UnknownLanguage(self.language.clone()),
            )
        })?;
        let rich_theme = self.uses_python_rich_theme();
        let background = self.theme_background(theme, rich_theme);
        let mut tokenize = self.line_tokenizer(syntax, theme, rich_theme, &background, false);
        let base_style = self.base_style(theme, rich_theme);
        let padding = |index: usize| {
            let width = max_width.filter(|&w| w > 0).or_else(|| {
                self.code_width.map(|width| {
                    width
                        .saturating_add(self.gutter_width_at(index))
                        .saturating_add(self.padding.1.saturating_mul(2))
                })
            });
            let mut row = Vec::new();
            if let Some(width) = width.filter(|&w| w != 0) {
                row.push(Segment::styled(" ".repeat(width), base_style.clone()));
            }
            row.push(Segment::line());
            row
        };
        if self.padding.0 > 0 {
            let row = padding(0);
            for _ in 0..self.padding.0 {
                emit(&row)?;
            }
        }
        let mut index = 0;
        while !range.is_empty() && index < range.end {
            let source = if index == 0 && detect {
                std::str::from_utf8(&buffer).expect("validated during language detection")
            } else {
                read_source_line(&mut reader, &mut buffer, &mut after_cr)?
            };
            let source = if index == 0 {
                source.strip_prefix('\u{feff}').unwrap_or(source)
            } else {
                source
            };
            if source.is_empty() && self.source_lines.is_none() {
                break;
            }
            if index < range.start {
                tokenize(source, None);
            } else {
                let rows = self.render_chunk(
                    source,
                    Some(index),
                    max_width,
                    usize::MAX,
                    &base_style,
                    &mut tokenize,
                );
                emit(&rows)?;
            }
            index += 1;
            if !source.ends_with('\n') {
                break;
            }
        }
        if self.padding.0 > 0 {
            let row = padding(index.saturating_sub(1));
            for _ in 0..self.padding.0 {
                emit(&row)?;
            }
        }
        Ok(())
    }

    pub(super) fn render_for_console(&self, width: usize) -> Vec<Segment<'static>> {
        self.render_for_console_with_height(width, usize::MAX)
    }

    pub(super) fn render_for_console_with_height(
        &self,
        width: usize,
        height: usize,
    ) -> Vec<Segment<'static>> {
        if height == 0 {
            return Vec::new();
        }
        let (syntax, theme, use_python_rich_theme) = self.console_highlight_settings();
        self.render_resolved(Some(width), height, syntax, theme, use_python_rich_theme)
    }

    fn console_highlight_settings(&self) -> ((&SyntaxSet, &SyntaxReference), &Theme, bool) {
        let syntax = self
            .resolve_syntax()
            .unwrap_or_else(|| self.plain_text_syntax());
        let (theme, use_python_rich_theme) = match self.resolve_theme() {
            Some(theme) => (theme, self.uses_python_rich_theme()),
            None => (&THEME_SET.themes[PYTHON_RICH_FALLBACK_THEME], true),
        };
        (syntax, theme, use_python_rich_theme)
    }

    /// Highlight arbitrary source as styled text, using this block's lexer, theme,
    /// tab stops, background and source-coordinate styles. The result can be
    /// appended to another [`Text`] without a number gutter, wrapping or padding.
    /// Line endings are normalized to LF and a final newline is ensured.
    /// An unknown lexer falls back to plain text, and an unknown theme uses
    /// the built-in palette.
    ///
    /// ```
    /// use rich_rust::prelude::Text;
    /// use rich_rust::renderables::Syntax;
    ///
    /// let lexer = Syntax::new("", "rust");
    /// let mut report = Text::new("Declaration\n");
    /// report.append_text(&lexer.highlight("let count = 3;"));
    /// assert_eq!(report.plain(), "Declaration\nlet count = 3;\n");
    /// ```
    #[must_use]
    pub fn highlight(&self, code: &str) -> Text {
        self.highlight_range(code, ..)
    }

    /// Tokenize a one-based range of source lines. The result includes earlier
    /// lines so their text offsets and multiline lexer context are preserved.
    /// Only the requested lines receive token styles. Source-coordinate styles
    /// apply to the entire returned text. Text ends after the last requested
    /// line. Open ranges such as `3..` and `..=5` are supported.
    #[must_use]
    pub fn highlight_range(&self, code: &str, lines: impl RangeBounds<usize>) -> Text {
        let range = source_line_range(lines);
        let (syntax, theme, rich_theme) = self.console_highlight_settings();
        let background = self.theme_background(theme, rich_theme);
        let mut tokenize = self.line_tokenizer(syntax, theme, rich_theme, &background, true);
        let mut text = Text::new("");
        let base_style = self.base_style(theme, rich_theme);
        let transparent = base_style.bgcolor.as_ref().is_none_or(Color::is_default);
        text.set_style(base_style);
        text.justify = if transparent {
            crate::text::JustifyMethod::Default
        } else {
            crate::text::JustifyMethod::Left
        };
        text.no_wrap = self.word_wrap.unwrap_or(0) == 0;
        text.tab_size = self.tab_size;

        let code = normalized_source(code);
        for (index, line) in code
            .split_inclusive('\n')
            .chain(code.is_empty().then_some(""))
            .take(range.end)
            .enumerate()
        {
            let line = if line.ends_with('\n') {
                Cow::Borrowed(line)
            } else {
                Cow::Owned(format!("{line}\n"))
            };
            if index < range.start {
                tokenize(&line, None);
                text.append(&line);
            } else {
                tokenize(
                    &line,
                    Some(TokenOutput {
                        text: &mut text,
                        remaining: usize::MAX,
                    }),
                );
            }
        }
        if text.plain().contains('\t') {
            text = text.expand_tabs(self.tab_size);
        }
        if !self.stylized_ranges.is_empty() {
            let source_line_count = code.split('\n').count();
            let mut starts = vec![0];
            starts.extend(
                text.plain()
                    .chars()
                    .enumerate()
                    .filter_map(|(i, c)| (c == '\n').then_some(i + 1)),
            );
            let end = text.len();
            let position = |(line, column): (usize, usize)| -> Option<usize> {
                let index = line.checked_sub(1)?;
                if index >= source_line_count {
                    return None;
                }
                // Validate coordinates against the original source. A valid
                // endpoint beyond the returned prefix clips to its end; the
                // final newline added above does not create a source line.
                let Some(&start) = starts.get(index) else {
                    return Some(end);
                };
                let limit = starts.get(line).map_or(end, |next| next - 1);
                Some(start.saturating_add(column).min(limit))
            };
            for mark in &self.stylized_ranges {
                if mark.range.is_empty() {
                    continue;
                }
                if let (Some(start), Some(end)) =
                    (position(mark.range.start), position(mark.range.end))
                {
                    if mark.before {
                        text.stylize_before(start, end, mark.style.clone());
                    } else {
                        text.stylize(start, end, mark.style.clone());
                    }
                }
            }
        }
        text
    }

    fn render_resolved(
        &self,
        max_width: Option<usize>,
        max_height: usize,
        (ps, syntax): (&SyntaxSet, &SyntaxReference),
        theme: &Theme,
        use_python_rich_theme: bool,
    ) -> Vec<Segment<'static>> {
        let mut code = normalized_source(&self.code);
        if self.dedent {
            code = Cow::Owned(dedent_code(&code));
        }

        // Background used for padding/fill and for styling indent guides.
        let bg = self.theme_background(theme, use_python_rich_theme);
        let tokenize = self.line_tokenizer((ps, syntax), theme, use_python_rich_theme, &bg, false);
        let base_bg_style = self.base_style(theme, use_python_rich_theme);
        self.render_chunk(&code, None, max_width, max_height, &base_bg_style, tokenize)
    }

    // Both paths use identical cell accounting and source overlays. A streamed
    // chunk contains one normalized physical line at its original source index.
    fn render_chunk(
        &self,
        code: &str,
        stream_index: Option<usize>,
        max_width: Option<usize>,
        max_height: usize,
        base_bg_style: &Style,
        mut tokenize: impl FnMut(&str, Option<TokenOutput<'_>>),
    ) -> Vec<Segment<'static>> {
        let mut segments: Vec<Segment<'static>> = Vec::new();
        let transparent_background = base_bg_style.bgcolor.as_ref().is_none_or(Color::is_default);
        let guide_style = base_bg_style.combine(&Style::new().dim());
        // Direct rendering retains width zero as the natural-width mode used
        // by inline code. Console adapters reject empty viewports separately.
        let wrapping_cap = max_width.unwrap_or(usize::MAX);
        let viewport_width = max_width.filter(|width| *width > 0);

        // A zero-width code column without a gutter emits only outer padding.
        let source_lines = if let Some(index) = stream_index {
            index..index + 1
        } else if self.code_width == Some(0) && !self.line_numbers {
            0..0
        } else {
            self.source_lines.clone().unwrap_or(0..usize::MAX)
        };
        let trailing_blank = self.source_lines.is_some()
            && (code.is_empty() || (stream_index.is_none() && code.ends_with('\n')));
        let ranges = if self.stylized_ranges.is_empty() {
            Vec::new()
        } else {
            let last_line = stream_index.map_or_else(|| code.split('\n').count(), |_| usize::MAX);
            self.stylized_ranges
                .iter()
                .filter(|mark| {
                    mark.range.start.0 > 0
                        && !mark.range.is_empty()
                        && mark.range.end.0 <= last_line
                        && mark.range.end.0 > source_lines.start
                        && mark.range.start.0 <= source_lines.end
                })
                .collect()
        };
        let line_prefix_width = stream_index.map_or_else(
            || self.gutter_width(code),
            |index| self.gutter_width_at(index),
        );
        let line_num_width = line_prefix_width.saturating_sub(3);
        let ansi_theme = self.ansi_theme().is_some();
        let number_style = self.line_number_style.clone().unwrap_or_else(|| {
            if ansi_theme {
                if transparent_background {
                    Style::new().dim()
                } else {
                    Style::new().color(Color::parse("default").expect("valid default color"))
                }
            } else {
                Style::new().color_str("bright_black").unwrap_or_default()
            }
        });
        let line_number_style = base_bg_style.combine(&number_style);
        let highlight_number_style =
            if ansi_theme && transparent_background && self.line_number_style.is_none() {
                base_bg_style.clone()
            } else {
                line_number_style.clone().bold()
            };
        let side_padding = self.padding.1.saturating_mul(2);
        let frame_width = self.code_width.map(|width| {
            width
                .saturating_add(line_prefix_width)
                .saturating_add(side_padding)
        });
        let max_width = match (viewport_width, frame_width) {
            (Some(viewport), Some(frame)) => Some(viewport.min(frame)),
            (viewport, frame) => viewport.or(frame),
        };
        let horizontal_padding =
            max_width.map_or(self.padding.1, |width| self.padding.1.min(width));

        // If enabled, wrap the *code content* to this cell width (excluding gutter).
        //
        // Reserve the frame before splitting source into visual rows. Wrapping
        // to the outer width and cropping after adding padding silently loses
        // the rightmost source characters on every row. The requested wrap
        // width is already a code-cell limit, including when Markdown supplies
        // it, so cap it by the available interior rather than subtracting the
        // frame from the requested limit a second time.
        //
        // Wrapping is whitespace-preserving (tuned for code rather than prose reflow).
        let wrap_width = self.word_wrap.and_then(|w| {
            if w == 0 {
                return None;
            }
            let available = if let Some(frame) = max_width {
                frame
                    .saturating_sub(horizontal_padding.saturating_mul(2))
                    .saturating_sub(line_prefix_width)
            } else {
                wrapping_cap.saturating_sub(line_prefix_width)
            };
            if available == 0 {
                None
            } else {
                Some(w.min(available))
            }
        });

        // Count completed visual rows before constructing padding or wrapping
        // source. An explicit height must bound allocations as well as output.
        let vertical_padding = if stream_index.is_some() {
            0
        } else {
            self.padding.0
        };
        let mut completed_rows = vertical_padding.min(max_height);
        for _ in 0..completed_rows {
            segments.push(Segment::line());
        }

        // Process each physical line (including an optional trailing newline per line).
        let mut lines = code
            .split_inclusive('\n')
            .chain(trailing_blank.then_some(""))
            .take(source_lines.end - stream_index.unwrap_or_default())
            .enumerate();
        let mut blank_run_indent = None;
        while completed_rows < max_height {
            let Some((idx, line)) = lines.next() else {
                break;
            };
            let idx = idx + stream_index.unwrap_or_default();
            let line_num = self.start_line.saturating_add(idx);

            let had_newline = line.ends_with('\n');
            if idx < source_lines.start {
                // Multiline tokens may begin before the visible excerpt.
                tokenize(line, None);
                continue;
            }

            let remaining_rows = max_height - completed_rows;
            let display_cells = match wrap_width {
                Some(width) if max_height < usize::MAX => {
                    // Include lookahead so a clipped last row still wraps at
                    // the same word boundary as the full source line. A wide
                    // character can consume two cells even in a one-cell row.
                    Some(
                        width
                            .max(2)
                            .saturating_mul(remaining_rows)
                            .saturating_add(2),
                    )
                }
                Some(_) => None,
                None => max_width.map(|width| {
                    width
                        .saturating_sub(horizontal_padding.saturating_mul(2))
                        .saturating_sub(line_prefix_width)
                }),
            };
            let indent = if self.indent_guides {
                source_indent(line, self.tab_size)
            } else {
                Some(0)
            };
            let (text, guide_width) = if let Some(width) = indent {
                blank_run_indent = None;
                let mut text = Text::new("");
                let remaining = display_cells.map_or(line.len(), |cap| {
                    display_prefix_len(line, cap, self.tab_size)
                });
                tokenize(
                    line,
                    Some(TokenOutput {
                        text: &mut text,
                        remaining,
                    }),
                );
                (
                    expand_tabs_for_display(&text, self.tab_size, display_cells),
                    width,
                )
            } else {
                // Blank rows continue the next statement's guides within the
                // excerpt. Feed the original line to the lexer, and scan ahead
                // only once per blank run, even when the viewport ends in it.
                tokenize(line, None);
                let width = *blank_run_indent.get_or_insert_with(|| {
                    lines
                        .clone()
                        .find_map(|(_, next)| source_indent(next, self.tab_size))
                        .unwrap_or(0)
                });
                let visible = display_cells.map_or(width, |cap| cap.min(width));
                (
                    Text::styled(" ".repeat(visible), guide_style.clone()),
                    width,
                )
            };
            let mut line_text = apply_indent_guides(text, self.tab_size, guide_width, &guide_style);
            for mark in &ranges {
                mark.apply(idx + 1, &mut line_text);
            }

            let visual_lines: Vec<Text> = if let Some(wrap_width) = wrap_width {
                wrap_text_preserving_whitespace(line_text, wrap_width, remaining_rows)
            } else {
                vec![line_text]
            };

            for (visual_idx, visual_line) in visual_lines.iter().enumerate() {
                // Left padding (styled with background so the block background is continuous).
                if horizontal_padding > 0 {
                    segments.push(Segment::new(
                        " ".repeat(horizontal_padding),
                        Some(base_bg_style.clone()),
                    ));
                }

                // In Python Rich, horizontal padding is applied by an outer `Padding` renderable
                // that crops/pads the *inner* content to `width - left - right`, and then appends
                // the left/right pad segments. To match that behavior, we:
                // 1) render the line content (gutter + code),
                // 2) crop/pad it to the inner width (when a max width is known),
                // 3) append right padding afterwards.
                let mut content_line: Vec<Segment<'static>> = Vec::new();

                // Line number gutter (Rich-style: two-space gutter, number, trailing space).
                if self.line_numbers {
                    if visual_idx == 0 && self.highlight_lines.contains(&line_num) {
                        content_line.push(Segment::styled(
                            "❱ ",
                            Style::new().color(Color::from_ansi(1)),
                        ));
                        content_line.push(Segment::styled(
                            format!("{line_num:>line_num_width$} "),
                            highlight_number_style.clone(),
                        ));
                    } else {
                        let gutter = if visual_idx == 0 {
                            format!("  {line_num:>line_num_width$} ")
                        } else {
                            " ".repeat(line_prefix_width)
                        };
                        content_line.push(Segment::styled(gutter, line_number_style.clone()));
                    }
                }

                // Highlighted code for this visual line.
                content_line.extend(visual_line.render("").into_iter().map(Segment::into_owned));

                if let Some(cap) = max_width
                    && (horizontal_padding > 0 || self.code_width.is_some())
                {
                    let inner_width = cap.saturating_sub(horizontal_padding.saturating_mul(2));
                    content_line = crate::segment::adjust_line_length(
                        content_line,
                        inner_width,
                        Some(base_bg_style.clone()),
                        !transparent_background,
                    );
                }

                segments.extend(content_line);

                // Right padding
                if horizontal_padding > 0 {
                    segments.push(Segment::new(
                        " ".repeat(horizontal_padding),
                        Some(base_bg_style.clone()),
                    ));
                }

                // A final source row must end before bottom padding starts.
                // Natural-width rendering without vertical padding still keeps
                // the source's original trailing-newline behavior.
                let is_last_visual = visual_idx + 1 == visual_lines.len();
                if !is_last_visual
                    || had_newline
                    || stream_index.is_some()
                    || self.source_lines.is_some()
                    || self.padding.0 > 0
                    || (indent.is_none() && viewport_width.is_some())
                {
                    segments.push(Segment::line());
                }
                completed_rows += 1;
            }
        }

        // Add bottom padding
        for _ in 0..vertical_padding.min(max_height - completed_rows) {
            segments.push(Segment::line());
        }

        // Rich's outer Padding fills the parent allocation; the fixed code
        // column inside it has already been cropped to its own width.
        let output_width = if self.padding == (0, 0) {
            max_width
        } else {
            viewport_width.or(max_width)
        };
        if let Some(width) = output_width {
            fit_segments_to_width(
                segments,
                width,
                Some(base_bg_style),
                !transparent_background || self.padding != (0, 0),
            )
        } else {
            segments
        }
    }

    fn ansi_theme(&self) -> Option<&'static ScopeSyntaxTheme> {
        if self.custom_theme().is_some() {
            return None;
        }
        match self.theme_name.as_str() {
            "ansi_dark" => Some(&ANSI_DARK_THEME),
            "ansi_light" => Some(&ANSI_LIGHT_THEME),
            _ => None,
        }
    }

    fn base_style(&self, theme: &Theme, use_python_rich_theme: bool) -> Style {
        let background = if self.ansi_theme().is_some() {
            self.background_color.clone()
        } else if self.uses_indexed_theme() {
            self.background_color
                .clone()
                .or_else(|| theme.settings.background.and_then(embedded_terminal_color))
        } else {
            Some(self.theme_background(theme, use_python_rich_theme))
        };
        background.map_or_else(Style::new, |color| Style::new().bgcolor(color))
    }

    fn theme_background(&self, theme: &Theme, use_python_rich_theme: bool) -> Color {
        if let Some(ref override_bg) = self.background_color {
            override_bg.clone()
        } else if use_python_rich_theme {
            Color::from_rgb(39, 40, 34)
        } else {
            let bg_color = theme
                .settings
                .background
                .unwrap_or(syntect::highlighting::Color::WHITE);
            Color::from_rgb(bg_color.r, bg_color.g, bg_color.b)
        }
    }

    // Feed each physical line to the same stateful lexer, including lines
    // before an excerpt. Only build spans when the caller needs them.
    fn line_tokenizer<'a>(
        &'a self,
        (ps, syntax): (&'a SyntaxSet, &'a SyntaxReference),
        theme: &'a Theme,
        use_python_rich_theme: bool,
        background: &'a Color,
        keep_newlines: bool,
    ) -> impl FnMut(&str, Option<TokenOutput<'_>>) + 'a {
        // The compatibility scanner describes the bundled Rust grammar only.
        // A scoped registry may replace Rust's rules while retaining its name;
        // honor that parser just as we do for every other custom language.
        let use_python_rich_rust = use_python_rich_theme
            && std::ptr::eq(ps, &raw const *SYNTAX_SET)
            && Self::is_rust_language(&syntax.name);
        let highlighter = Highlighter::new(theme);
        let mut parse_state = ParseState::new(syntax);
        let mut highlight_state = HighlightState::new(&highlighter, ScopeStack::new());
        let ansi_theme = self.ansi_theme();
        let scope_theme = ansi_theme.or_else(|| {
            (use_python_rich_theme && !use_python_rich_rust).then_some(&*PYTHON_RICH_SCOPE_THEME)
        });
        let scope_background = if ansi_theme.is_some() {
            self.background_color.as_ref()
        } else {
            Some(background)
        };
        let mut scope_highlighter = scope_theme.map(|theme| {
            ScopeSyntaxHighlighter::new(syntax, theme, scope_background, keep_newlines)
        });
        let mut rust_state = RustLexState::default();
        let indexed_colors = self.uses_indexed_theme();
        move |line, mut output| {
            if let Some(highlighter) = &mut scope_highlighter {
                highlighter.highlight_line(line, ps, output);
            } else if use_python_rich_rust {
                let source = if keep_newlines {
                    line
                } else {
                    line.strip_suffix('\n').unwrap_or(line)
                };
                Self::python_rich_rust_highlight(source, &mut rust_state, |token, kind| {
                    if let Some(output) = &mut output {
                        output.append(token, || Self::python_rich_style(kind, background));
                    }
                });
            } else {
                let mut append = |style, token: &str| {
                    if let Some(output) = &mut output {
                        let text = if keep_newlines {
                            token
                        } else {
                            token.strip_suffix('\n').unwrap_or(token)
                        };
                        output.append(text, || {
                            self.syntect_style_to_rich(style, theme, indexed_colors)
                        });
                    }
                };
                // Consume all scope changes, including ones after the crop.
                // HighlightLines::highlight_line would collect every token first.
                match parse_state.parse_line(line, ps) {
                    Ok(ops) => {
                        for (style, token) in
                            HighlightIterator::new(&mut highlight_state, &ops, line, &highlighter)
                        {
                            append(style, token);
                        }
                    }
                    Err(_) => append(syntect::highlighting::Style::default(), line),
                }
            }
        }
    }

    /// Convert syntect style to rich Style.
    fn syntect_style_to_rich(
        &self,
        style: syntect::highlighting::Style,
        theme: &Theme,
        indexed_colors: bool,
    ) -> Style {
        let foreground = if indexed_colors {
            embedded_terminal_color(style.foreground)
        } else {
            Some(Color::from_rgb(
                style.foreground.r,
                style.foreground.g,
                style.foreground.b,
            ))
        };
        let background = self.background_color.clone().or_else(|| {
            let token = style.background;
            if indexed_colors {
                return embedded_terminal_color(token);
            }
            let rgb = ColorTriplet::new(token.r, token.g, token.b);
            Some(if token.a == 255 {
                Color::from_triplet(rgb)
            } else {
                // TextMate scopes can use translucent fills for diagnostics
                // and diffs. Terminals need their effective opaque RGB color.
                let base = theme
                    .settings
                    .background
                    .unwrap_or(syntect::highlighting::Color::WHITE);
                Color::from_triplet(blend_rgb(
                    ColorTriplet::new(base.r, base.g, base.b),
                    rgb,
                    f64::from(token.a) / 255.0,
                ))
            })
        });
        let mut rich_style = foreground.map_or_else(Style::new, |color| Style::new().color(color));
        if let Some(color) = background {
            rich_style = rich_style.bgcolor(color);
        }

        // Apply font style modifiers
        if style
            .font_style
            .contains(syntect::highlighting::FontStyle::BOLD)
        {
            rich_style = rich_style.bold();
        }
        if style
            .font_style
            .contains(syntect::highlighting::FontStyle::ITALIC)
        {
            rich_style = rich_style.italic();
        }
        if style
            .font_style
            .contains(syntect::highlighting::FontStyle::UNDERLINE)
        {
            rich_style = rich_style.underline();
        }

        rich_style
    }

    fn uses_python_rich_theme(&self) -> bool {
        matches!(self.theme_name.as_str(), PYTHON_RICH_THEME | "monokai")
            && self.custom_theme().is_none()
    }

    fn uses_indexed_theme(&self) -> bool {
        matches!(self.theme_name.as_str(), "ansi" | "base16" | "base16-256")
            && self.custom_theme().is_none()
    }

    fn custom_theme(&self) -> Option<&Theme> {
        self.custom_theme_set.as_ref()?.themes.get(&self.theme_name)
    }

    fn is_rust_language(language: &str) -> bool {
        matches!(language.to_ascii_lowercase().as_str(), "rust" | "rs")
    }

    fn python_rich_style(token_kind: RustTokenKind, background: &Color) -> Style {
        let fg = match token_kind {
            RustTokenKind::Keyword => Color::from_rgb(102, 217, 239),
            RustTokenKind::Function => Color::from_rgb(166, 226, 46),
            RustTokenKind::Operator => Color::from_rgb(255, 70, 137),
            RustTokenKind::Number => Color::from_rgb(174, 129, 255),
            RustTokenKind::String => Color::from_rgb(230, 219, 116),
            RustTokenKind::Comment => Color::from_rgb(117, 113, 94),
            RustTokenKind::Plain => Color::from_rgb(248, 248, 242),
        };

        let mut style = Style::new().color(fg).bgcolor(background.clone());
        if matches!(token_kind, RustTokenKind::Comment) {
            style = style.italic();
        }
        style
    }

    fn python_rich_rust_highlight(
        line: &str,
        state: &mut RustLexState,
        mut emit: impl FnMut(&str, RustTokenKind),
    ) {
        let bytes = line.as_bytes();
        let mut i = 0usize;

        while i < bytes.len() {
            match state.mode {
                RustLexMode::BlockComment { mut depth } => {
                    let start = i;
                    while i < bytes.len() {
                        if bytes[i..].starts_with(b"/*") {
                            depth += 1;
                            i += 2;
                        } else if bytes[i..].starts_with(b"*/") {
                            depth -= 1;
                            i += 2;
                            if depth == 0 {
                                break;
                            }
                        } else {
                            i += 1;
                        }
                    }
                    state.mode = if depth == 0 {
                        RustLexMode::Normal
                    } else {
                        RustLexMode::BlockComment { depth }
                    };
                    emit(&line[start..i], RustTokenKind::Comment);
                    continue;
                }
                RustLexMode::QuotedString => {
                    let start = i;
                    // A backslash at a physical line's end escapes that newline,
                    // not the first character on the following source line.
                    let mut escaped = false;
                    while i < bytes.len() {
                        if escaped {
                            escaped = false;
                        } else if bytes[i] == b'\\' {
                            escaped = true;
                        } else if bytes[i] == b'"' {
                            break;
                        }
                        i += 1;
                    }
                    if start < i {
                        emit(&line[start..i], RustTokenKind::String);
                    }
                    if i < bytes.len() {
                        emit("\"", RustTokenKind::String);
                        i += 1;
                        state.mode = RustLexMode::Normal;
                    }
                    continue;
                }
                RustLexMode::RawString { hashes } => {
                    let start = i;
                    while i < bytes.len() {
                        if let Some(end) = rust_raw_string_end(bytes, i, hashes) {
                            i = end;
                            state.mode = RustLexMode::Normal;
                            break;
                        }
                        i += 1;
                    }
                    emit(&line[start..i], RustTokenKind::String);
                    continue;
                }
                RustLexMode::Normal => {}
            }

            let b = bytes[i];

            let rest = &line[i..];
            let whitespace_bytes = rest.len() - rest.trim_start_matches(is_rust_whitespace).len();
            if whitespace_bytes > 0 {
                let start = i;
                i += whitespace_bytes;
                emit(&line[start..i], RustTokenKind::Plain);
                continue;
            }

            if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                emit(&line[i..], RustTokenKind::Comment);
                break;
            }

            if bytes[i..].starts_with(b"/*") {
                emit("/*", RustTokenKind::Comment);
                i += 2;
                state.mode = RustLexMode::BlockComment { depth: 1 };
                continue;
            }

            // A declaration name can follow whitespace, line breaks or
            // comments, including ones before a visible source excerpt.
            // Any other token consumes that context (e.g. `fn()` is a type).
            let declaration_name = std::mem::take(&mut state.declaration_name);

            if let Some((end, hashes)) = rust_raw_string_start(bytes, i) {
                emit(&line[i..end], RustTokenKind::String);
                i = end;
                state.mode = RustLexMode::RawString { hashes };
                continue;
            }

            // A quote inside a complete character literal (including '\"')
            // must not open a string that consumes subsequent source lines.
            if let Some(end) = rust_character_end(line, i) {
                emit(&line[i..end], RustTokenKind::String);
                i = end;
                continue;
            }

            if b == b'"' {
                emit("\"", RustTokenKind::String);
                i += 1;
                state.mode = RustLexMode::QuotedString;
                continue;
            }

            if b.is_ascii_digit() {
                let start = i;
                i = rust_number_end(line, i);
                emit(&line[start..i], RustTokenKind::Number);
                if let Some(end) = rust_identifier_end(line, i) {
                    let suffix = &line[i..end];
                    let kind = if is_rust_number_suffix(suffix) {
                        RustTokenKind::Keyword
                    } else {
                        // Arbitrary literal suffixes are valid macro input.
                        // Do not split a longer name into a known type prefix.
                        RustTokenKind::Plain
                    };
                    emit(suffix, kind);
                    i = end;
                }
                continue;
            }

            let raw_identifier = bytes[i..].starts_with(b"r#");
            let name_start = if raw_identifier { i + 2 } else { i };
            if let Some(name_end) = rust_identifier_end(line, name_start) {
                let start = i;
                let name = &line[name_start..name_end];
                i = name_end;
                let macro_bang = bytes.get(i) == Some(&b'!') && bytes.get(i + 1) != Some(&b'=');
                if macro_bang {
                    i += 1;
                }
                let next_non_whitespace = next_non_whitespace_byte(line, i);
                let keyword = !raw_identifier && is_rust_keyword(name);
                let kind = if keyword
                    || (!declaration_name
                        && !macro_bang
                        && next_non_whitespace != Some(b'(')
                        && !raw_identifier
                        && is_rust_primitive_type(name))
                {
                    RustTokenKind::Keyword
                } else if declaration_name || macro_bang || next_non_whitespace == Some(b'(') {
                    RustTokenKind::Function
                } else {
                    RustTokenKind::Plain
                };
                state.declaration_name = (keyword
                    && matches!(name, "fn" | "struct" | "enum" | "type" | "trait"))
                    // `union` is a weak keyword and is also a valid variable,
                    // function or macro name. Preserve its identifier style
                    // while recognizing the following declared type name.
                    || (!raw_identifier
                        && !declaration_name
                        && !macro_bang
                        && next_non_whitespace != Some(b'(')
                        && name == "union");
                emit(&line[start..i], kind);
                continue;
            }

            if bytes[i..].starts_with(b"..") {
                let start = i;
                i += 2;
                if bytes.get(i) == Some(&b'=') {
                    i += 1;
                }
                emit(&line[start..i], RustTokenKind::Operator);
                continue;
            }

            if is_operator_byte(b) {
                let start = i;
                i += 1;
                while i < bytes.len() && is_operator_byte(bytes[i]) {
                    if bytes[i..].starts_with(b"//") || bytes[i..].starts_with(b"/*") {
                        break;
                    }
                    i += 1;
                }
                emit(&line[start..i], RustTokenKind::Operator);
                continue;
            }

            let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
            emit(&line[i..i + ch_len], RustTokenKind::Plain);
            i += ch_len;
        }
    }

    /// Get the highlighted code as a concatenated string (for testing/preview).
    #[must_use]
    pub fn plain_text(&self) -> String {
        self.code.clone()
    }

    fn gutter_width(&self, code: &str) -> usize {
        if !self.line_numbers {
            return 0;
        }
        // Dedenting drops a final whitespace-only line without a newline.
        // A selected excerpt explicitly retains the resulting trailing blank.
        let source = if self.dedent {
            code.trim_end_matches([' ', '\t'])
        } else {
            code
        };
        let trailing_blank =
            self.source_lines.is_some() && (source.is_empty() || source.ends_with('\n'));
        let line_count = source
            .lines()
            .count()
            .saturating_add(usize::from(trailing_blank));
        self.gutter_width_at(line_count.saturating_sub(1))
    }

    fn gutter_width_at(&self, index: usize) -> usize {
        if !self.line_numbers {
            return 0;
        }
        // Pointer (two cells), right-aligned number, then a separating space.
        let last_line = self.start_line.saturating_add(index);
        let digits = last_line.ilog10() as usize + 1;
        digits + 3
    }
}

impl RichMeasure for Syntax {
    fn rich_measure(&self, _console: &Console, options: &ConsoleOptions) -> Measurement {
        let code = normalized_source(&self.code);
        let gutter = self.gutter_width(&code);
        let code_width = self.code_width.unwrap_or_else(|| {
            let prefix = self.dedent.then(|| common_indent(&code));
            let range = self.source_lines.clone().unwrap_or(0..usize::MAX);
            let natural = code
                .lines()
                .take(range.end)
                .skip(range.start)
                .map(|line| {
                    let line = prefix.map_or(line, |prefix| strip_indent(line, prefix));
                    line.chars().fold(0usize, |column, ch| {
                        column.saturating_add(if ch == '\t' {
                            self.tab_size - column % self.tab_size
                        } else {
                            cells::get_character_cell_size(ch)
                        })
                    })
                })
                .max()
                .unwrap_or(0);
            self.word_wrap
                .filter(|&width| width > 0)
                .map_or(natural, |width| width.min(natural))
        });
        let width = code_width
            .saturating_add(gutter)
            .saturating_add(self.padding.1.saturating_mul(2));
        Measurement::new(gutter.saturating_sub(1), width).with_maximum(options.max_width)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct RustLexState {
    mode: RustLexMode,
    declaration_name: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum RustLexMode {
    #[default]
    Normal,
    BlockComment {
        depth: usize,
    },
    QuotedString,
    RawString {
        hashes: usize,
    },
}

fn rust_raw_string_start(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    let mut index = start;
    if matches!(bytes.get(index), Some(b'b' | b'c')) {
        index += 1;
    }
    if bytes.get(index) != Some(&b'r') {
        return None;
    }
    index += 1;
    let hash_start = index;
    while bytes.get(index) == Some(&b'#') {
        index += 1;
    }
    (bytes.get(index) == Some(&b'"')).then_some((index + 1, index - hash_start))
}

fn rust_raw_string_end(bytes: &[u8], start: usize, hashes: usize) -> Option<usize> {
    if bytes[start] != b'"' {
        return None;
    }
    let end = start.checked_add(1)?.checked_add(hashes)?;
    bytes
        .get(start + 1..end)?
        .iter()
        .all(|byte| *byte == b'#')
        .then_some(end)
}

fn rust_character_end(line: &str, start: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let quote = if bytes[start] == b'b' {
        start + 1
    } else {
        start
    };
    if bytes.get(quote) != Some(&b'\'') {
        return None;
    }
    let mut end = quote + 1;
    let character = line.get(end..)?.chars().next()?;
    if character == '\\' {
        end += 1;
        match bytes.get(end)? {
            b'u' if bytes.get(end + 1) == Some(&b'{') => {
                end += 2;
                while bytes
                    .get(end)
                    .is_some_and(|byte| byte.is_ascii_hexdigit() || *byte == b'_')
                {
                    end += 1;
                }
                if bytes.get(end) != Some(&b'}') {
                    return None;
                }
                end += 1;
            }
            b'x' => {
                if !bytes
                    .get(end + 1..end + 3)?
                    .iter()
                    .all(u8::is_ascii_hexdigit)
                {
                    return None;
                }
                end += 3;
            }
            _ => end += 1,
        }
    } else if character == '\'' {
        return None;
    } else {
        end += character.len_utf8();
    }
    (bytes.get(end) == Some(&b'\'')).then_some(end + 1)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RustTokenKind {
    Keyword,
    Function,
    Operator,
    Number,
    String,
    Comment,
    Plain,
}

/// Three embedded bat themes encode terminal palette entries in the red
/// channel at alpha 0 and terminal defaults at alpha 1.
fn embedded_terminal_color(color: syntect::highlighting::Color) -> Option<Color> {
    match color.a {
        0 => Some(Color::from_ansi(color.r)),
        1 => None,
        _ => Some(Color::from_rgb(color.r, color.g, color.b)),
    }
}

fn is_identifier_start(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphabetic()
}

fn is_identifier_continue(byte: u8) -> bool {
    is_identifier_start(byte) || byte.is_ascii_digit()
}

fn rust_identifier_end(line: &str, start: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let first = *bytes.get(start)?;
    if !first.is_ascii() {
        return RUST_IDENTIFIER
            .find(&line[start..])
            .map(|name| start + name.end());
    }
    if !is_identifier_start(first) {
        return None;
    }
    let mut end = start + 1;
    while let Some(&byte) = bytes.get(end) {
        if !byte.is_ascii() {
            // Unicode XID continuations include combining marks, not only
            // alphabetic characters. Keep the common ASCII path allocation-free.
            return RUST_IDENTIFIER
                .find(&line[start..])
                .map(|name| start + name.end());
        }
        if !is_identifier_continue(byte) {
            break;
        }
        end += 1;
    }
    Some(end)
}

fn rust_number_end(line: &str, start: usize) -> usize {
    let bytes = line.as_bytes();
    if bytes[start] == b'0' {
        let radix = match bytes.get(start + 1) {
            Some(b'b') => Some(2),
            Some(b'o') => Some(8),
            Some(b'x') => Some(16),
            _ => None,
        };
        if let Some(radix) = radix {
            let mut end = start + 2;
            let mut has_digit = false;
            while let Some(&byte) = bytes.get(end) {
                if char::from(byte).is_digit(radix) {
                    has_digit = true;
                } else if byte != b'_' {
                    break;
                }
                end += 1;
            }
            return if has_digit { end } else { start + 1 };
        }
    }

    let mut end = start + 1;
    while bytes
        .get(end)
        .is_some_and(|byte| byte.is_ascii_digit() || *byte == b'_')
    {
        end += 1;
    }
    // A range or field access begins a new token. A floating literal's dot
    // cannot precede another dot, an underscore, or a Unicode identifier.
    if bytes.get(end) == Some(&b'.')
        && bytes.get(end + 1) != Some(&b'.')
        && rust_identifier_end(line, end + 1).is_none()
    {
        end += 1;
        while bytes
            .get(end)
            .is_some_and(|byte| byte.is_ascii_digit() || *byte == b'_')
        {
            end += 1;
        }
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let mut exponent_end = end + 1;
        if matches!(bytes.get(exponent_end), Some(b'+' | b'-')) {
            exponent_end += 1;
        }
        let mut has_digit = false;
        while let Some(&byte) = bytes.get(exponent_end) {
            if byte.is_ascii_digit() {
                has_digit = true;
            } else if byte != b'_' {
                break;
            }
            exponent_end += 1;
        }
        if has_digit {
            end = exponent_end;
        }
    }
    end
}

fn is_rust_number_suffix(token: &str) -> bool {
    matches!(
        token,
        "u8" | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "f32"
            | "f64"
    )
}

fn is_rust_primitive_type(token: &str) -> bool {
    is_rust_number_suffix(token) || matches!(token, "bool" | "char" | "str")
}

fn is_operator_byte(byte: u8) -> bool {
    matches!(
        byte,
        b'=' | b'+' | b'-' | b'*' | b'/' | b'%' | b'!' | b'<' | b'>' | b'&' | b'|' | b'^'
    )
}

fn is_rust_whitespace(ch: char) -> bool {
    // Rust uses Unicode Pattern_White_Space, which differs from the broader
    // White_Space property used by `char::is_whitespace` (for example, NBSP).
    matches!(
        ch,
        '\t'..='\r' | ' ' | '\u{0085}' | '\u{200E}' | '\u{200F}' | '\u{2028}' | '\u{2029}'
    )
}

fn next_non_whitespace_byte(line: &str, index: usize) -> Option<u8> {
    line[index..]
        .trim_start_matches(is_rust_whitespace)
        .as_bytes()
        .first()
        .copied()
}

fn is_rust_keyword(token: &str) -> bool {
    matches!(
        token,
        "as" | "async"
            | "await"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
    )
}

#[derive(Debug, Clone)]
struct SyntaxStyleRange {
    range: Range<(usize, usize)>,
    style: Style,
    before: bool,
}

impl SyntaxStyleRange {
    fn apply(&self, line: usize, text: &mut Text) {
        let (first_line, first_column) = self.range.start;
        let (last_line, last_column) = self.range.end;
        if !(first_line..=last_line).contains(&line) {
            return;
        }
        let start = if line == first_line { first_column } else { 0 };
        let end = if line == last_line {
            last_column
        } else {
            text.len()
        };
        if self.before {
            text.stylize_before(start, end, self.style.clone());
        } else {
            text.stylize(start, end, self.style.clone());
        }
    }
}

fn source_line_range(lines: impl RangeBounds<usize>) -> Range<usize> {
    let start = match lines.start_bound() {
        Bound::Included(&line) => line.saturating_sub(1),
        Bound::Excluded(&line) => line,
        Bound::Unbounded => 0,
    };
    let end = match lines.end_bound() {
        Bound::Included(&line) => line,
        Bound::Excluded(&line) => line.saturating_sub(1),
        Bound::Unbounded => usize::MAX,
    };
    start..end
}

// Return immediately on CR even if the reader is a pipe and the LF of a
// potential CRLF has not arrived. Only inspect that LF on the next call.
fn read_source_line<'a>(
    reader: &mut impl BufRead,
    buffer: &'a mut Vec<u8>,
    after_cr: &mut bool,
) -> io::Result<&'a str> {
    buffer.clear();
    loop {
        let bytes = match reader.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if bytes.is_empty() {
            break;
        }
        if std::mem::take(after_cr) && bytes[0] == b'\n' {
            reader.consume(1);
            continue;
        }
        if let Some(end) = bytes.iter().position(|&b| matches!(b, b'\r' | b'\n')) {
            *after_cr = bytes[end] == b'\r';
            buffer.extend_from_slice(&bytes[..end]);
            buffer.push(b'\n');
            reader.consume(end + 1);
            break;
        }
        buffer.extend_from_slice(bytes);
        let len = bytes.len();
        reader.consume(len);
    }
    std::str::from_utf8(buffer).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

// Pygments removes a leading BOM and normalizes CRLF and lone CR before
// lexing. Measurement and rendering must use the same physical line numbers.
fn normalized_source(code: &str) -> Cow<'_, str> {
    let code = code.strip_prefix('\u{feff}').unwrap_or(code);
    if !code.contains('\r') {
        return Cow::Borrowed(code);
    }
    let mut normalized = String::with_capacity(code.len());
    let mut parts = code.split('\r');
    normalized.push_str(parts.next().unwrap_or_default());
    for part in parts {
        normalized.push('\n');
        normalized.push_str(part.strip_prefix('\n').unwrap_or(part));
    }
    Cow::Owned(normalized)
}

fn common_indent(code: &str) -> &str {
    let mut common_indent: Option<&str> = None;
    for line in code.lines() {
        let indent_len = line
            .bytes()
            .take_while(|c| matches!(c, b' ' | b'\t'))
            .count();
        if indent_len == line.len() {
            continue;
        }
        let indent = &line[..indent_len];
        common_indent = Some(match common_indent {
            None => indent,
            Some(common) => {
                let shared = common
                    .bytes()
                    .zip(indent.bytes())
                    .take_while(|(left, right)| left == right)
                    .count();
                &common[..shared]
            }
        });
    }

    common_indent.unwrap_or("")
}

fn strip_indent<'a>(line: &'a str, prefix: &str) -> &'a str {
    if line.bytes().all(|c| matches!(c, b' ' | b'\t')) {
        ""
    } else {
        line.strip_prefix(prefix).unwrap_or(line)
    }
}

fn dedent_code(code: &str) -> String {
    let prefix = common_indent(code);
    let mut out = String::with_capacity(code.len());
    for line in LinesWithEndings::from(code) {
        let body = line.strip_suffix('\n').unwrap_or(line);
        out.push_str(strip_indent(body, prefix));
        if line.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

// Include the character crossing the viewport edge, as the final cell
// cropper replaces a partially visible wide glyph with spaces. Zero-width
// marks following a full final cell must still reach it.
fn display_prefix_len(line: &str, cap: usize, tab_size: usize) -> usize {
    let mut column = 0usize;
    for (index, ch) in line.char_indices() {
        let width = if ch == '\t' {
            tab_size - column % tab_size
        } else {
            cells::get_character_cell_size(ch)
        };
        if width > cap - column {
            return index + ch.len_utf8();
        }
        column += width;
    }
    line.len()
}

fn expand_tabs_for_display(line: &Text, tab_size: usize, max_cells: Option<usize>) -> Text {
    let Some(max_cells) = max_cells else {
        return line.expand_tabs(tab_size);
    };

    // A tab stop may be much larger than the viewport. Expand only the prefix
    // that can affect visible rows, retaining the original character index of
    // each displayed space so token styles survive partial tab expansion.
    let mut plain = String::new();
    let mut source_indices = Vec::new();
    let mut column = 0usize;
    for (source_index, character) in line.plain().chars().enumerate() {
        let available = max_cells - column;
        if character == '\t' {
            let spaces = tab_size - column % tab_size;
            let visible = spaces.min(available);
            plain.extend(std::iter::repeat_n(' ', visible));
            source_indices.extend(std::iter::repeat_n(source_index, visible));
            column += visible;
            if visible < spaces {
                break;
            }
        } else {
            let cells = cells::get_character_cell_size(character);
            if cells > available {
                // Keep the character that crosses the edge for the segment
                // cropper: a partially visible wide character occupies blank
                // cells rather than making an otherwise empty row disappear.
                plain.push(character);
                source_indices.push(source_index);
                break;
            }
            plain.push(character);
            source_indices.push(source_index);
            column += cells;
        }
    }

    let mut expanded = Text::new(plain);
    expanded.set_style(line.style().clone());
    for span in line.spans() {
        let start = source_indices.partition_point(|index| *index < span.start);
        let end = source_indices.partition_point(|index| *index < span.end);
        if start < end {
            expanded.stylize(start, end, span.style.clone());
        }
    }
    expanded
}

// None denotes a whitespace-only physical line, including an empty EOF row.
fn source_indent(line: &str, tab_size: usize) -> Option<usize> {
    let mut width = 0usize;
    for byte in line.strip_suffix('\n').unwrap_or(line).bytes() {
        width = width.saturating_add(match byte {
            b' ' => 1,
            b'\t' => tab_size - width % tab_size,
            _ => return Some(width),
        });
    }
    None
}

fn apply_indent_guides(
    line: Text,
    tab_size: usize,
    source_indent: usize,
    guide_style: &Style,
) -> Text {
    if tab_size == 0 || source_indent < tab_size {
        return line;
    }
    let leading_spaces = line.plain().bytes().take_while(|c| *c == b' ').count();
    let guide_cells = leading_spaces.min(source_indent - source_indent % tab_size);

    // Guides replace one space with one character, so every syntax span keeps
    // its original character indices. Never feed guide glyphs to the lexer.
    let plain: String = line
        .plain()
        .chars()
        .enumerate()
        .map(|(col, ch)| {
            if col < guide_cells && col.is_multiple_of(tab_size) {
                '│'
            } else {
                ch
            }
        })
        .collect();
    let mut out = Text::new(plain);
    out.set_style(line.style().clone());
    for span in line.spans() {
        out.stylize(span.start, span.end, span.style.clone());
    }
    for col in (0..guide_cells).step_by(tab_size) {
        out.stylize(col, col + 1, guide_style.clone());
    }
    out
}

fn wrap_text_preserving_whitespace(line: Text, width: usize, max_lines: usize) -> Vec<Text> {
    if max_lines == 0 {
        return Vec::new();
    }
    if width == 0 {
        return vec![Text::new("")];
    }

    if line.cell_len() <= width {
        return vec![line];
    }

    let chars: Vec<char> = line.plain().chars().collect();
    let mut ranges = Vec::new();
    let mut start = 0usize;

    while start < chars.len() && ranges.len() < max_lines {
        let mut cell_width = 0usize;
        let mut i = start;
        let mut word_break = None;

        while i < chars.len() {
            let w = cells::get_character_cell_size(chars[i]);
            if w > width - cell_width {
                break;
            }
            cell_width += w;
            if chars[i].is_whitespace() || (w == 0 && word_break == Some(i)) {
                word_break = Some(i + 1);
            }
            i += 1;
        }

        let end = if i == chars.len() {
            i
        } else if i == start {
            // Even a glyph wider than the viewport gets a row, along with its
            // combining marks. The final cell cropper handles its width.
            i += 1;
            while i < chars.len() && cells::get_character_cell_size(chars[i]) == 0 {
                i += 1;
            }
            i
        } else {
            word_break.unwrap_or(i)
        };
        ranges.push(start..end);
        start = end;
    }

    // Slice the visible character ranges together. Row-by-row Text::slice
    // would walk each preceding UTF-8 prefix and revisit every token span.
    line.slice_rows(ranges)
}

fn fit_syntax_line(
    line: Vec<Segment<'static>>,
    width: usize,
    fill_style: Option<Style>,
    pad: bool,
) -> Vec<Segment<'static>> {
    let mut line = crate::segment::adjust_line_length(line, width, fill_style.clone(), pad);
    // Cropping a wide character can leave a cell unused. When padding is
    // requested, fill that gap so a one-cell viewport retains its background.
    let used = line.iter().map(Segment::cell_length).sum::<usize>();
    if pad && used < width {
        line.push(Segment::new(" ".repeat(width - used), fill_style));
    }
    line
}

fn fit_segments_to_width(
    segments: Vec<Segment<'static>>,
    width: usize,
    fill_style: Option<&Style>,
    pad: bool,
) -> Vec<Segment<'static>> {
    let fill_style = fill_style.cloned();
    let mut out: Vec<Segment<'static>> = Vec::new();
    let mut line: Vec<Segment<'static>> = Vec::new();

    for segment in segments {
        if segment.is_control() {
            line.push(segment);
            continue;
        }

        let style = segment.style.clone();
        let text = segment.text;
        let text_ref = text.as_ref();
        let mut start = 0usize;

        for (idx, ch) in text_ref.char_indices() {
            if ch == '\n' {
                let part = &text_ref[start..idx];
                if !part.is_empty() {
                    line.push(Segment::new(part.to_string(), style.clone()));
                }

                // Python Rich uses `Segment.split_and_crop_lines(...)` downstream of padding; that
                // has the effect of cropping any characters that no longer fit once padding is
                // applied. We replicate that here by truncating/padding each final line to width.
                let adjusted =
                    fit_syntax_line(std::mem::take(&mut line), width, fill_style.clone(), pad);
                out.extend(adjusted);
                out.push(Segment::line());
                start = idx + 1;
            }
        }

        let tail = &text_ref[start..];
        if !tail.is_empty() {
            line.push(Segment::new(tail.to_string(), style));
        }
    }

    // If there's a trailing partial line (no newline), match prior behavior by padding/truncating
    // it to width and emitting a final newline.
    if !line.is_empty() {
        let adjusted = fit_syntax_line(line, width, fill_style, pad);
        out.extend(adjusted);
        out.push(Segment::line());
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn streamed(syntax: &Syntax, source: &str, width: Option<usize>) -> Vec<Segment<'static>> {
        let mut rendered = Vec::new();
        // Split both multibyte UTF-8 and CRLF across buffer boundaries.
        let input = io::BufReader::with_capacity(1, source.as_bytes());
        syntax
            .render_stream(input, width, |rows| {
                rendered.extend_from_slice(rows);
                Ok(())
            })
            .unwrap();
        rendered
    }

    #[test]
    fn streaming_preserves_multiline_tokens_source_marks_and_wrapped_rows() {
        let source = "\u{feff}/* open\r\n\tinside 界 */ let x = 4;\rlet flag = true;\nend";
        for theme in ["python-rich-default", "ansi_dark", "Nord"] {
            let syntax = Syntax::new(source, "rust")
                .theme(theme)
                .start_line(41)
                .line_range(2..=4)
                .line_numbers(true)
                .highlight_lines([43])
                .indent_guides(true)
                .stylize_range(Style::new().underline(), (2, 5)..(3, 8))
                .padding(1, 1)
                .word_wrap(Some(12));
            for width in [Some(9), Some(18), None] {
                let expected = syntax.render(width).unwrap();
                assert_eq!(
                    streamed(&syntax, source, width),
                    expected,
                    "{theme} {width:?}"
                );
            }
        }
    }

    #[test]
    fn streaming_detects_the_actual_first_line_and_uses_the_new_lexer() {
        let syntax = Syntax::from_source_path("#!/bin/bash\n", "script");
        let source = "#!/usr/bin/env python3\nprint('ok')\n";
        let python = Syntax::from_source_path(source, "script");
        assert_eq!(python.language, "Python");
        assert_eq!(
            streamed(&syntax, source, Some(20)),
            python.render(Some(20)).unwrap()
        );
    }

    #[test]
    fn streaming_grows_gutters_and_handles_empty_crlf_and_unterminated_rows() {
        let syntax = Syntax::new("ignored", "text")
            .theme("ansi_dark")
            .start_line(9)
            .line_numbers(true)
            .highlight_lines([10]);
        let output = |source: &str| -> String {
            streamed(&syntax, source, None)
                .iter()
                .map(|s| s.text.as_ref())
                .collect()
        };
        assert_eq!(output(""), "");
        assert_eq!(output("a\r\nb\rc"), "  9 a\n❱ 10 b\n  11 c\n");
        assert_eq!(output("\r\r\n\n"), "  9 \n❱ 10 \n  11 \n");
    }

    #[test]
    fn streaming_stops_before_invalid_trailing_bytes_or_a_failed_consumer() {
        let syntax = Syntax::new("", "text").theme("ansi_dark");
        let mut input = &b"first\r\nsecond\n\xff"[..];
        let mut received = String::new();
        syntax
            .clone()
            .line_range(2..=2)
            .render_stream(&mut input, None, |row| {
                received.extend(row.iter().map(|s| s.text.as_ref()));
                Ok(())
            })
            .unwrap();
        assert_eq!(received, "second\n");
        assert_eq!(input, b"\xff");

        let mut input = &b"first\r\nsecond\n\xff"[..];
        let error = syntax
            .render_stream(&mut input, None, |_| Err(io::ErrorKind::BrokenPipe.into()))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(input, b"\nsecond\n\xff");
        let mut emitted = 0;
        let error = syntax
            .render_stream(&mut input, None, |_| {
                emitted += 1;
                Ok(())
            })
            .unwrap_err();
        assert_eq!(emitted, 2);
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn invalid_stream_settings_do_not_consume_input() {
        for syntax in [
            Syntax::new("", "text").dedent(true),
            Syntax::new("", "unknown syntax"),
            Syntax::new("", "text").theme("missing theme"),
        ] {
            let mut input = &b"first\n"[..];
            let error = syntax
                .render_stream(&mut input, None, |_| panic!("unexpected output"))
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(input, b"first\n");
        }
    }

    #[test]
    fn file_detection_keeps_supplementary_grammars_with_duplicate_names() {
        for (filename, name) in [("config.edn", "Clojure"), ("Jenkinsfile", "Groovy")] {
            let detected = Syntax::from_source_path("value", filename);
            let (set, grammar) = detected.resolve_syntax().unwrap();
            assert!(std::ptr::eq(set, &raw const *EXTRA_SYNTAX_SET));
            assert!(std::ptr::eq(
                grammar,
                EXTRA_SYNTAX_SET.find_syntax_by_name(name).unwrap()
            ));

            // Explicit names still select the original grammar, and a caller's
            // language override clears filename-based detection.
            let overridden = detected.language(name);
            let (set, grammar) = overridden.resolve_syntax().unwrap();
            assert!(std::ptr::eq(set, &raw const *SYNTAX_SET));
            assert_eq!(grammar.name, name);
        }
        let original = Syntax::from_source_path("value", "config.clj");
        let (set, _) = original.resolve_syntax().unwrap();
        assert!(std::ptr::eq(set, &raw const *SYNTAX_SET));
    }

    #[test]
    fn cropped_tokens_retain_full_source_styles_and_multiline_state() {
        let source = "界e\u{301}\tlet prefix = 1; /* open\ncomment */ let end = 2;\n";
        for theme_name in [PYTHON_RICH_THEME, "ansi_dark", "base16-ocean.dark"] {
            let syntax = Syntax::new(source, "rust").theme(theme_name);
            let (_, theme, rich_theme) = syntax.console_highlight_settings();
            let base = syntax.base_style(theme, rich_theme);
            let fill = base
                .bgcolor
                .as_ref()
                .is_some_and(|color| !color.is_default());
            let complete = syntax
                .render(None)
                .unwrap()
                .into_iter()
                .map(Segment::into_owned)
                .collect::<Vec<_>>();
            for width in [1, 2, 3, 4, 7, 16] {
                let expected = fit_segments_to_width(complete.clone(), width, Some(&base), fill);
                let actual = syntax.render(Some(width)).unwrap();
                assert_eq!(
                    crate::segment::simplify(actual.into_iter()),
                    crate::segment::simplify(expected.into_iter()),
                    "{theme_name} at width {width}"
                );
            }
        }
    }

    #[test]
    fn clipped_rust_token_output_bounds_spans_before_tab_expansion() {
        let line = format!(
            "let value = 1; {}/* open\n",
            "let value = 1; ".repeat(30_000)
        );
        let syntax = Syntax::new("", "rust");
        let (lexer, theme, rich_theme) = syntax.console_highlight_settings();
        let bg = syntax.theme_background(theme, rich_theme);
        let mut tokenize = syntax.line_tokenizer(lexer, theme, rich_theme, &bg, false);
        let mut prefix = Text::new("");
        tokenize(
            &line,
            Some(TokenOutput {
                text: &mut prefix,
                remaining: display_prefix_len(&line, 3, 4),
            }),
        );
        assert_eq!(prefix.plain(), "let ");
        assert!(prefix.spans().len() <= 2);
        let mut next = Text::new("");
        tokenize(
            "continued */ code",
            Some(TokenOutput {
                text: &mut next,
                remaining: 9,
            }),
        );
        assert_eq!(next.plain(), "continued");
        assert_eq!(
            next.spans()[0].style,
            Syntax::python_rich_style(RustTokenKind::Comment, &bg)
        );
    }

    #[test]
    fn test_syntax_new() {
        let syntax = Syntax::new("let x = 1;", "rust");
        assert_eq!(syntax.code, "let x = 1;");
        assert_eq!(syntax.language, "rust");
        assert!(!syntax.line_numbers);
    }

    #[test]
    fn tokenizers_retain_visible_prefixes_and_advance_through_cropped_suffixes() {
        let source = format!(
            "{}/* opened outside the viewport\n",
            "let x = 1; ".repeat(4096)
        );
        let continuation = "inside */ let next = 2;\n";
        for theme_name in [PYTHON_RICH_THEME, "ansi_dark", "base16-ocean.dark"] {
            let syntax = Syntax::new("", "rust").theme(theme_name);
            let (settings, theme, rich_theme) = syntax.console_highlight_settings();
            let background = syntax.theme_background(theme, rich_theme);
            let mut tokenize =
                syntax.line_tokenizer(settings, theme, rich_theme, &background, false);
            let mut visible = Text::new("");
            tokenize(
                &source,
                Some(TokenOutput {
                    text: &mut visible,
                    remaining: display_prefix_len(&source, 10, 4),
                }),
            );
            assert_eq!(visible.plain(), "let x = 1; ");
            assert!(visible.spans().len() <= 11);
            let mut actual = Text::new("");
            tokenize(
                continuation,
                Some(TokenOutput {
                    text: &mut actual,
                    remaining: usize::MAX,
                }),
            );

            let mut reference =
                syntax.line_tokenizer(settings, theme, rich_theme, &background, false);
            reference("/*\n", None);
            let mut expected = Text::new("");
            reference(
                continuation,
                Some(TokenOutput {
                    text: &mut expected,
                    remaining: usize::MAX,
                }),
            );
            assert_eq!(actual.render(""), expected.render(""), "{theme_name}");

            let mut excerpt =
                syntax.line_tokenizer(settings, theme, rich_theme, &background, false);
            excerpt(&source, None);
            let mut after_hidden_line = Text::new("");
            excerpt(
                continuation,
                Some(TokenOutput {
                    text: &mut after_hidden_line,
                    remaining: usize::MAX,
                }),
            );
            assert_eq!(
                after_hidden_line.render(""),
                expected.render(""),
                "{theme_name} hidden prelude"
            );
        }
    }

    #[test]
    fn retained_source_prefixes_preserve_utf8_tabs_and_boundary_styles() {
        let sources = [
            "let 界 = \"e\u{301}🙂\";\t// hidden\n",
            "\t界\u{301}end\n",
            "x \u{301}y\tend\n",
            "界\u{301}\u{200d}🙂suffix\n",
        ];
        for theme_name in [PYTHON_RICH_THEME, "ansi_dark", "base16-ocean.dark"] {
            let syntax = Syntax::new("", "rust").theme(theme_name);
            let (settings, theme, rich_theme) = syntax.console_highlight_settings();
            let background = syntax.theme_background(theme, rich_theme);
            for source in sources {
                for tab_size in [4, usize::MAX] {
                    for width in [0, 1, 2, 4, 11, 80] {
                        let mut full_tokenizer =
                            syntax.line_tokenizer(settings, theme, rich_theme, &background, false);
                        let mut full = Text::new("");
                        full_tokenizer(
                            source,
                            Some(TokenOutput {
                                text: &mut full,
                                remaining: usize::MAX,
                            }),
                        );
                        let expected = expand_tabs_for_display(&full, tab_size, Some(width));

                        let mut bounded_tokenizer =
                            syntax.line_tokenizer(settings, theme, rich_theme, &background, false);
                        let mut bounded = Text::new("");
                        bounded_tokenizer(
                            source,
                            Some(TokenOutput {
                                text: &mut bounded,
                                remaining: display_prefix_len(source, width, tab_size),
                            }),
                        );
                        let actual = expand_tabs_for_display(&bounded, tab_size, Some(width));
                        assert_eq!(
                            actual.render(""),
                            expected.render(""),
                            "{theme_name}, source={source:?}, tab_size={tab_size}, width={width}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn cropped_tokens_do_not_construct_styles_for_hidden_source() {
        let source = "let x = 42; ".repeat(4096);
        let mut text = Text::new("");
        let mut output = TokenOutput {
            text: &mut text,
            remaining: 3,
        };
        let mut styled_tokens = 0;
        let mut visited_bytes = 0;
        Syntax::python_rich_rust_highlight(
            &source,
            &mut RustLexState::default(),
            |token, _kind| {
                visited_bytes += token.len();
                output.append(token, || {
                    styled_tokens += 1;
                    Style::new().bold()
                });
            },
        );
        assert_eq!(visited_bytes, source.len());
        assert_eq!(styled_tokens, 1);
        assert_eq!(text.plain(), "let");
        assert_eq!(text.spans().len(), 1);
    }

    #[test]
    fn padded_wrap_at_natural_width_keeps_the_requested_code_width() {
        let syntax = Syntax::new("abcdefghij", "text")
            .word_wrap(Some(4))
            .padding(0, 1);
        let segments = syntax.render(None).unwrap();
        let output: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(output, " abcd \n efgh \n ij ");
        assert_eq!(
            syntax.rich_measure(&Console::new(), &ConsoleOptions::default()),
            Measurement::new(0, 6)
        );
    }

    #[test]
    fn source_ranges_follow_characters_across_excerpt_wrapping_and_tab_stops() {
        use crate::style::Attributes;

        let syntax = Syntax::new("    omitted\r\n    界\tabcd\r\n    e\u{301}nd", "text")
            .line_numbers(true)
            .start_line(50)
            .line_range(2..=3)
            .word_wrap(Some(4))
            .dedent(true)
            .stylize_range(Style::new().underline(), (2, 1)..(3, 2));
        let segments = syntax.render(None).unwrap();
        let underlined: String = segments
            .iter()
            .filter(|seg| {
                seg.style
                    .as_ref()
                    .is_some_and(|s| s.attributes.contains(Attributes::UNDERLINE))
            })
            .map(|seg| seg.text.as_ref())
            .collect();
        // The wide character consumes two cells before the tab stop. The
        // combining accent is its own Unicode scalar and remains in range.
        assert_eq!(underlined, "  abcde\u{301}");
        let plain: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(plain.contains("51 界  \n"));
        assert!(plain.contains("52 e\u{301}nd"));
    }

    #[test]
    fn range_styles_combine_below_tokens_and_above_them_in_application_order() {
        let syntax = Syntax::new("let answer = 42;", "rust")
            .stylize_range_before(Style::parse("bold red").unwrap(), (1, 0)..(1, 100))
            .stylize_range(Style::parse("green").unwrap(), (1, 3)..(1, 15))
            .stylize_range(Style::parse("blue").unwrap(), (1, 0)..(1, 7));
        let segments = syntax.render(None).unwrap();
        let styles: Vec<_> = segments
            .iter()
            .flat_map(|seg| {
                let style = seg.style.as_ref().unwrap();
                assert!(style.attributes.contains(crate::style::Attributes::BOLD));
                seg.text.chars().map(move |_| style.color.clone())
            })
            .collect();
        let blue = Color::parse("blue").unwrap();
        let green = Color::parse("green").unwrap();
        assert!(styles[..7].iter().all(|c| c.as_ref() == Some(&blue)));
        assert!(styles[7..15].iter().all(|c| c.as_ref() == Some(&green)));
        assert_ne!(styles[15], Some(Color::parse("red").unwrap()));
    }

    #[test]
    fn range_endpoints_clamp_columns_and_ignore_missing_lines() {
        let style = Style::new().underline();
        let source = Syntax::new("first\nlast", "text");
        let invalid = source
            .clone()
            .stylize_range(style.clone(), (0, 1)..(1, 3))
            .stylize_range(style.clone(), (1, 0)..(3, 0))
            .stylize_range(style.clone(), (2, 2)..(1, 1))
            .stylize_range(style.clone(), (1, 7)..(1, 30));
        assert_eq!(invalid.render(None).unwrap(), source.render(None).unwrap());
        let bounded = source.stylize_range(style, (1, 3)..(2, usize::MAX));
        let rendered = bounded.render(None).unwrap();
        let marked: String = rendered
            .iter()
            .filter(|seg| {
                seg.style
                    .as_ref()
                    .is_some_and(|s| s.attributes.contains(crate::style::Attributes::UNDERLINE))
            })
            .map(|seg| seg.text.as_ref())
            .collect();
        assert_eq!(marked, "stlast");
    }

    #[test]
    fn test_syntax_builder() {
        let syntax = Syntax::new("print('hello')", "python")
            .line_numbers(true)
            .start_line(10)
            .theme("base16-ocean.dark")
            .indent_guides(true)
            .tab_size(2)
            .padding(1, 2);

        assert!(syntax.line_numbers);
        assert_eq!(syntax.start_line, 10);
        assert_eq!(syntax.theme_name, "base16-ocean.dark");
        assert!(syntax.indent_guides);
        assert_eq!(syntax.tab_size, 2);
        assert_eq!(syntax.padding, (1, 2));
    }

    #[test]
    fn test_extension_to_language() {
        assert_eq!(Syntax::extension_to_language("rs"), "rust");
        assert_eq!(Syntax::extension_to_language("py"), "python");
        assert_eq!(Syntax::extension_to_language("js"), "javascript");
        assert_eq!(Syntax::extension_to_language("ts"), "typescript");
        assert_eq!(Syntax::extension_to_language("go"), "go");
        assert_eq!(Syntax::extension_to_language("unknown"), "unknown");
    }

    #[test]
    fn test_available_themes() {
        let themes = Syntax::available_themes();
        assert_ne!(themes.len(), 0);
        assert!(themes.iter().any(|t| t.contains("base16")));
    }

    #[test]
    fn test_available_languages() {
        let langs = Syntax::available_languages();
        assert_ne!(langs.len(), 0);
    }

    #[test]
    fn test_render_simple() {
        let code = r#"fn main() {
    println!("Hello, world!");
}"#;
        let syntax = Syntax::new(code, "rust");
        let result = syntax.render(None);
        assert!(result.is_ok());
        let segments = result.unwrap();
        assert_ne!(segments.len(), 0);
    }

    #[test]
    fn test_render_with_line_numbers() {
        let code = "x = 1\ny = 2";
        let syntax = Syntax::new(code, "python").line_numbers(true);
        let result = syntax.render(None);
        assert!(result.is_ok());
        let segments = result.unwrap();
        // Should contain line number segments
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains('1'));
        assert!(text.contains('2'));
    }

    #[test]
    fn excerpt_marks_displayed_line_once_across_wrapping() {
        let syntax = Syntax::new("one\nabcdef\nend\nlast", "text")
            .line_numbers(true)
            .start_line(10)
            .line_range(2..=3)
            .highlight_lines([11])
            .word_wrap(Some(3));
        let segments = syntax.render(Some(8)).unwrap();
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "❱ 11 abc\n     def\n  12 end\n");
        let pointer = segments
            .iter()
            .find(|segment| segment.text == "❱ ")
            .unwrap();
        assert_eq!(
            pointer.style.as_ref().unwrap().color,
            Some(Color::from_ansi(1))
        );
    }

    #[test]
    fn excerpt_supports_open_and_empty_ranges_without_line_numbers() {
        let syntax = Syntax::new("one\r\n\r\nthree\r\nfour", "text").highlight_lines([3]);
        for (excerpt, expected) in [
            (syntax.clone().line_range(..=2), "one\n\n"),
            (syntax.clone().line_range(3..), "three\nfour\n"),
            (syntax.clone().line_range(2..3), "\n"),
            (syntax.clone().line_range(..1), ""),
            (syntax.clone().line_range(5..), ""),
            (syntax.line_range(..=usize::MAX), "one\n\nthree\nfour\n"),
        ] {
            let segments = excerpt.render(None).unwrap();
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain, expected);
        }
    }

    #[test]
    fn excerpt_can_select_the_empty_line_at_eof() {
        for (source, line) in [("one\n", 2), ("", 1)] {
            let syntax = Syntax::new(source, "text").line_range(line..=line);
            assert_eq!(syntax.render(None).unwrap(), vec![Segment::line()]);
        }
    }

    #[test]
    fn excerpt_starts_inside_a_multiline_token() {
        let syntax = Syntax::new("s = \"\"\"\nreturn\n\"\"\"\nreturn\n", "python");
        let return_style = |source: &Syntax| {
            source
                .render(None)
                .unwrap()
                .into_iter()
                .find(|segment| segment.text == "return")
                .and_then(|segment| segment.style)
                .unwrap()
        };
        let string_style = return_style(&syntax.clone().line_range(2..=2));
        assert_eq!(string_style, return_style(&syntax));
        assert_ne!(string_style, return_style(&syntax.line_range(4..)));
    }

    fn assert_rust_marker_color(segments: &[Segment<'_>], marker: &str, expected: &Color) {
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        let start = plain.find(marker).expect("marker must be retained");
        let end = start + marker.len();
        let mut offset = 0;
        for segment in segments {
            let next = offset + segment.text.len();
            if offset < end && next > start {
                assert_eq!(
                    segment
                        .style
                        .as_ref()
                        .and_then(|style| style.color.as_ref()),
                    Some(expected),
                    "incorrect lexical color for {marker:?} in {:?}",
                    segment.text
                );
            }
            offset = next;
        }
    }

    #[test]
    fn rust_nested_block_comments_preserve_context_and_resume_code() {
        // Classifications checked independently with Rich 13.9.4's Rust lexer.
        // Keep this crate's established compatibility palette unchanged.
        let code = "let a=/* outer\n /* nested */ still outer\n*/42; // line\nlet b = 7;\n";
        let syntax = Syntax::new(code, "rust");
        let segments = syntax.render(None).unwrap();
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, code);
        for marker in ["/* outer", "/* nested */ still outer", "// line"] {
            assert_rust_marker_color(&segments, marker, &Color::from_rgb(117, 113, 94));
        }
        for marker in ["42", "7"] {
            assert_rust_marker_color(&segments, marker, &Color::from_rgb(174, 129, 255));
        }
        let excerpt_syntax = syntax.line_range(2..=3);
        let excerpt = excerpt_syntax.render(None).unwrap();
        let plain: String = excerpt
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, " /* nested */ still outer\n*/42; // line\n");
        assert_rust_marker_color(&excerpt, "still outer", &Color::from_rgb(117, 113, 94));
        assert_rust_marker_color(&excerpt, "42", &Color::from_rgb(174, 129, 255));
    }

    #[test]
    fn rust_multiline_quoted_strings_keep_comment_delimiters_literal() {
        let code = concat!(
            "let s = \"alpha\n",
            "// not a comment \\\"quoted\\\" /* neither */\n",
            "omega\"; let n = 42;\n",
        );
        let syntax = Syntax::new(code, "rust");
        let segments = syntax.render(None).unwrap();
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, code);
        for marker in [
            "alpha",
            "// not a comment",
            "quoted",
            "/* neither */",
            "omega",
        ] {
            assert_rust_marker_color(&segments, marker, &Color::from_rgb(230, 219, 116));
        }
        assert_rust_marker_color(&segments, "42", &Color::from_rgb(174, 129, 255));
        let excerpt_syntax = syntax.line_range(2..=3);
        let excerpt = excerpt_syntax.render(None).unwrap();
        assert_rust_marker_color(
            &excerpt,
            "// not a comment",
            &Color::from_rgb(230, 219, 116),
        );
        assert_rust_marker_color(&excerpt, "omega", &Color::from_rgb(230, 219, 116));
        assert_rust_marker_color(&excerpt, "42", &Color::from_rgb(174, 129, 255));
    }

    #[test]
    fn rust_raw_strings_match_hash_counts_across_lines_and_excerpts() {
        for (prefix, hash_count) in [("r", 0), ("r", 1), ("r", 3), ("br", 2), ("cr", 2)] {
            let hashes = "#".repeat(hash_count);
            let incomplete_delimiter = if hash_count == 0 {
                "no quote".to_string()
            } else {
                format!("\"{}", "#".repeat(hash_count - 1))
            };
            let code = format!(
                "let s = {prefix}{hashes}\"alpha\n/* not comment */ {incomplete_delimiter} still raw\nomega\"{hashes};42;\n"
            );
            let syntax = Syntax::new(&code, "rust");
            let segments = syntax.render(None).unwrap();
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain, code);
            for marker in ["alpha", "/* not comment */", "still raw", "omega"] {
                assert_rust_marker_color(&segments, marker, &Color::from_rgb(230, 219, 116));
            }
            assert_rust_marker_color(&segments, "42", &Color::from_rgb(174, 129, 255));
            let excerpt_syntax = syntax.line_range(2..=3);
            let excerpt = excerpt_syntax.render(None).unwrap();
            assert_rust_marker_color(&excerpt, "still raw", &Color::from_rgb(230, 219, 116));
            assert_rust_marker_color(&excerpt, "omega", &Color::from_rgb(230, 219, 116));
            assert_rust_marker_color(&excerpt, "42", &Color::from_rgb(174, 129, 255));
        }
    }

    #[test]
    fn rust_character_literals_and_lifetimes_do_not_open_multiline_strings() {
        let code = r#"fn identity<'a>(value: &'a str) -> &'a str { value }
let quote = '"'; let byte = b'"'; let apostrophe = '\'';
let unicode = '\u{22}'; let scalar = '界'; let hex = '\x22';
let after = 42;
"#;
        let syntax = Syntax::new(code, "rust");
        let segments = syntax.render(None).unwrap();
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, code);
        for marker in ["'\"'", "b'\"'", "'\\''", "'\\u{22}'", "'界'", "'\\x22'"] {
            assert_rust_marker_color(&segments, marker, &Color::from_rgb(230, 219, 116));
        }
        assert_rust_marker_color(&segments, "42", &Color::from_rgb(174, 129, 255));
    }

    #[test]
    fn rust_escaped_newline_does_not_escape_next_lines_closing_quote() {
        let code = "let s = \"first\\\r\n\"; let n = 42;\r\n";
        let syntax = Syntax::new(code, "rust");
        let segments = syntax.render(None).unwrap();
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, code.replace("\r\n", "\n"));
        assert_rust_marker_color(&segments, "42", &Color::from_rgb(174, 129, 255));
        let excerpt_syntax = syntax.line_range(2..);
        let excerpt = excerpt_syntax.render(None).unwrap();
        assert_rust_marker_color(&excerpt, "42", &Color::from_rgb(174, 129, 255));
    }

    #[test]
    fn rust_unterminated_tokens_preserve_utf8_and_reset_for_each_render() {
        for (source, color) in [
            ("/* open\n世界 \" tail", Color::from_rgb(117, 113, 94)),
            (
                "let s = \"open\n世界 /* tail",
                Color::from_rgb(230, 219, 116),
            ),
            (
                "let s = br##\"open\n世界 \"# tail",
                Color::from_rgb(230, 219, 116),
            ),
        ] {
            let syntax = Syntax::new(source, "rust");
            for _ in 0..2 {
                let segments = syntax.render(None).unwrap();
                let plain: String = segments
                    .iter()
                    .map(|segment| segment.text.as_ref())
                    .collect();
                assert_eq!(plain, source);
                assert_rust_marker_color(&segments, "世界", &color);
                assert_rust_marker_color(&segments, "tail", &color);
            }
        }
    }

    #[test]
    fn test_render_unknown_language() {
        let syntax = Syntax::new("code", "nonexistent_lang_xyz");
        let result = syntax.render(None);
        assert!(
            matches!(result, Err(SyntaxError::UnknownLanguage(ref lang)) if lang == "nonexistent_lang_xyz")
        );
    }

    #[test]
    fn test_render_plain_text_aliases() {
        for alias in ["text", "plaintext", "plain", "txt", "TEXT"] {
            let syntax = Syntax::new("hello = 1\nworld = 2", alias);
            let segments = syntax
                .render(None)
                .unwrap_or_else(|e| panic!("plain-text alias {alias:?} should render: {e}"));
            let rendered: String = segments.iter().map(|s| s.text.as_ref()).collect();
            assert!(
                rendered.contains("hello = 1") && rendered.contains("world = 2"),
                "alias {alias:?} lost content: {rendered:?}"
            );
        }
    }

    #[test]
    fn test_render_unknown_theme() {
        let syntax = Syntax::new("let x = 1", "rust").theme("nonexistent_theme_xyz");
        let result = syntax.render(None);
        assert!(
            matches!(result, Err(SyntaxError::UnknownTheme(ref theme)) if theme == "nonexistent_theme_xyz")
        );
    }

    #[test]
    fn test_plain_text() {
        let code = "fn main() {}";
        let syntax = Syntax::new(code, "rust");
        assert_eq!(syntax.plain_text(), code);
    }

    #[test]
    fn test_background_color_override() {
        let syntax = Syntax::new("code", "text").background_color(Color::parse("red").unwrap());
        assert!(syntax.background_color.is_some());
    }

    #[test]
    fn test_start_line_minimum() {
        let syntax = Syntax::new("code", "text").start_line(0);
        assert_eq!(syntax.start_line, 1); // Should be at minimum 1
    }

    #[test]
    fn test_tab_size_minimum() {
        let syntax = Syntax::new("code", "text").tab_size(0);
        assert_eq!(syntax.tab_size, 1); // Should be at minimum 1
    }

    #[test]
    fn tabs_use_cell_stops_and_retain_syntax_styles() {
        for (source, expected) in [
            ("a\tb\tend", "a   b   end"),
            ("界\tx", "界  x"),
            ("e\u{301}\tx", "e\u{301}   x"),
            ("ab\t\tend\nq\tr", "ab      end\nq   r"),
        ] {
            let syntax = Syntax::new(source, "text").tab_size(4);
            let rendered: String = syntax
                .render(None)
                .unwrap()
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(rendered, expected);
        }

        let syntax = Syntax::new("let s = \"界\tX\";", "rust").tab_size(4);
        let segments = syntax.render(None).unwrap();
        assert_rust_marker_color(&segments, "界 X", &Color::from_rgb(230, 219, 116));
    }

    #[test]
    fn source_newlines_and_tabs_reach_custom_grammars_before_display_changes() {
        // A newline-terminated comment and a tab-sensitive recipe exercise the
        // same inputs required by real shell/Makefile/continuation grammars.
        let definition = syntect::parsing::SyntaxDefinition::load_from_str(
            r"%YAML 1.2
---
name: WhitespaceSensitive
file_extensions: [wsensitive]
scope: source.wsensitive
contexts:
  main:
    - match: '#'
      push:
        - meta_scope: comment.line.wsensitive
        - match: '\n'
          pop: true
    - match: '^\t(return)'
      captures:
        1: keyword.control.wsensitive
    - match: '^return'
      scope: keyword.control.wsensitive
...
",
            true,
            None,
        )
        .unwrap();
        let mut builder = SyntaxSetBuilder::new();
        builder.add(definition);
        let syntax_set = Arc::new(builder.build());
        let source = Syntax::new("# comment\r\n\treturn\r\nreturn", "wsensitive")
            .syntax_set(syntax_set)
            .theme("base16-ocean.dark")
            .indent_guides(true);
        let segments = source.render(None).unwrap();
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "# comment\n│   return\nreturn");
        let returns: Vec<_> = segments
            .iter()
            .filter(|segment| segment.text == "return")
            .map(|segment| segment.style.clone().unwrap())
            .collect();
        assert_eq!(returns.len(), 2);
        assert_eq!(returns[0], returns[1]);
        let comment = segments
            .iter()
            .find(|segment| segment.text.contains("comment"))
            .unwrap();
        assert_ne!(comment.style.as_ref().unwrap().color, returns[0].color);
        let excerpt = source.line_range(2..=2);
        let excerpt_segments = excerpt.render(None).unwrap();
        let keyword = excerpt_segments
            .iter()
            .find(|segment| segment.text == "return")
            .unwrap();
        assert_eq!(keyword.style.as_ref(), Some(&returns[0]));
    }

    #[test]
    fn guides_preserve_multiline_rust_styles_and_are_dimmed() {
        let syntax = Syntax::new("let s = r#\"first\n    // literal\n    last\"#;\n", "rust")
            .indent_guides(true)
            .line_range(2..=3);
        let segments = syntax.render(None).unwrap();
        assert_rust_marker_color(&segments, "// literal", &Color::from_rgb(230, 219, 116));
        assert_rust_marker_color(&segments, "last", &Color::from_rgb(230, 219, 116));
        let guides: Vec<_> = segments
            .iter()
            .filter(|segment| segment.text == "│")
            .collect();
        assert_eq!(guides.len(), 2);
        for guide in guides {
            assert_eq!(
                guide.style.as_ref().unwrap().attributes,
                crate::style::Attributes::DIM
            );
        }
    }

    #[test]
    fn dedent_preserves_relative_indents_blank_lines_and_original_source() {
        for (source, expected) in [
            ("    a\n      b\n    c", "a\n  b\nc"),
            ("\n    a\n \t \n    b\n", "\na\n\nb\n"),
            ("\tfirst\n\t\tsecond\n", "first\n    second\n"),
            ("\tfirst\n    second", "    first\n    second"),
            ("    界\r\n      e\u{301}\r\n", "界\n  e\u{301}\n"),
            ("   \n\t \n", "\n\n"),
            ("", ""),
        ] {
            let syntax = Syntax::new(source, "text").dedent(true);
            let rendered: String = syntax
                .render(None)
                .unwrap()
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(rendered, expected, "source: {source:?}");
            assert_eq!(syntax.plain_text(), source);
        }
    }

    #[test]
    fn dedented_excerpts_keep_physical_line_numbers_and_lexer_context() {
        let syntax = Syntax::new("    /* open\n        body\n    */42;\n", "rust")
            .dedent(true)
            .line_numbers(true)
            .start_line(40)
            .line_range(2..=3)
            .highlight_lines([41]);
        let segments = syntax.render(None).unwrap();
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "❱ 41     body\n  42 */42;\n");
        assert_rust_marker_color(&segments, "body", &Color::from_rgb(117, 113, 94));
        let last_number = segments
            .iter()
            .rfind(|segment| segment.text == "42")
            .unwrap();
        assert_eq!(
            last_number.style.as_ref().unwrap().color,
            Some(Color::from_rgb(174, 129, 255))
        );
    }

    #[test]
    fn test_padding_does_not_shift_lines() {
        // Use "rust" as a valid language (syntect doesn't have a "text" syntax)
        let syntax = Syntax::new("a\nb", "rust").padding(0, 2);
        let text = syntax
            .render(None)
            .expect("render should succeed")
            .iter()
            .map(|s| s.text.as_ref())
            .collect::<String>();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines, vec!["  a  ", "  b  "]);
    }

    #[test]
    fn test_render_crlf_strips_carriage_returns() {
        let code = "let x = 1;\r\nlet y = 2;\r\n";
        let syntax = Syntax::new(code, "rust");
        let text = syntax
            .render(None)
            .expect("render should succeed")
            .iter()
            .map(|s| s.text.as_ref())
            .collect::<String>();
        assert!(!text.contains('\r'));
        assert!(text.contains("let x = 1;"));
        assert!(text.contains("let y = 2;"));
    }

    // =========================================================================
    // Runtime Theme Switching Tests (bd-hf2k)
    // =========================================================================

    #[test]
    fn test_theme_switching_via_builder() {
        // Test that calling theme() multiple times correctly updates the theme
        let syntax = Syntax::new("fn main() {}", "rust")
            .theme("base16-ocean.dark")
            .theme("InspiredGitHub"); // Switch to a different theme

        assert_eq!(syntax.theme_name, "InspiredGitHub");
    }

    #[test]
    fn test_different_themes_produce_different_styles() {
        let code = "fn main() { println!(\"hello\"); }";

        // Render with two different themes
        let syntax_dark = Syntax::new(code, "rust").theme("base16-ocean.dark");
        let syntax_light = Syntax::new(code, "rust").theme("InspiredGitHub");

        let segments_dark = syntax_dark.render(None).expect("dark theme render");
        let segments_light = syntax_light.render(None).expect("light theme render");

        // Collect styles from each render
        let styles_dark: Vec<_> = segments_dark
            .iter()
            .filter_map(|s| s.style.as_ref())
            .collect();
        let styles_light: Vec<_> = segments_light
            .iter()
            .filter_map(|s| s.style.as_ref())
            .collect();

        // Both should have styles (non-empty)
        assert!(
            !styles_dark.is_empty(),
            "dark theme should produce styled segments"
        );
        assert!(
            !styles_light.is_empty(),
            "light theme should produce styled segments"
        );

        // The themes should produce different background colors
        // (dark themes have dark backgrounds, light themes have light backgrounds)
        // This is a soft check - we just verify they're not identical
        let dark_first = styles_dark.first().unwrap();
        let light_first = styles_light.first().unwrap();
        assert_ne!(
            dark_first.to_string(),
            light_first.to_string(),
            "different themes should produce different styles"
        );
    }

    #[test]
    fn test_render_with_all_available_themes() {
        let code = "let x = 42;";
        let themes = Syntax::available_themes();

        // Ensure we have multiple themes to test
        assert!(
            themes.len() >= 2,
            "expected multiple themes, got {}",
            themes.len()
        );

        // Render with each available theme - all should succeed
        for theme_name in &themes {
            let syntax = Syntax::new(code, "rust").theme(theme_name);
            let result = syntax.render(None);
            assert!(
                result.is_ok(),
                "rendering with theme '{theme_name}' should succeed",
            );
        }
    }

    #[test]
    fn test_clone_and_change_theme() {
        let original = Syntax::new("x = 1", "python").theme("base16-ocean.dark");

        // Clone and change theme
        let modified = original.clone().theme("InspiredGitHub");

        // Original should be unchanged
        assert_eq!(original.theme_name, "base16-ocean.dark");
        assert_eq!(modified.theme_name, "InspiredGitHub");

        // Both should render successfully
        assert!(original.render(None).is_ok());
        assert!(modified.render(None).is_ok());
    }

    #[test]
    fn test_background_color_override_takes_precedence_over_theme() {
        let code = "fn main() {}";
        let custom_bg = Color::parse("#ff0000").expect("parse red");

        let syntax = Syntax::new(code, "rust")
            .theme("base16-ocean.dark")
            .background_color(custom_bg.clone());

        let segments = syntax.render(None).expect("render");

        // Find a segment with a style and check its background
        let styled_segment = segments.iter().find(|s| s.style.is_some());
        assert!(styled_segment.is_some(), "should have styled segments");

        // The background should be our custom color, not the theme's background
        if let Some(seg) = styled_segment {
            let style = seg.style.as_ref().unwrap();
            // The style should contain our custom background
            // Note: exact comparison depends on internal representation
            let style_str = style.to_string();
            assert!(
                style_str.contains("on #ff0000")
                    || style_str.contains("on rgb(255,0,0)")
                    || style_str.contains("on color("),
                "expected custom background in style, got: {style_str}",
            );
        }
    }

    #[test]
    fn test_default_theme_is_python_rich_default() {
        let syntax = Syntax::new("code", "rust");
        assert_eq!(syntax.theme_name, "python-rich-default");
    }

    #[test]
    fn test_python_rich_default_theme_is_available() {
        let themes = Syntax::available_themes();
        assert!(themes.iter().any(|name| name == "python-rich-default"));
    }

    #[test]
    fn test_python_rich_rust_token_styles() {
        let background = Color::from_rgb(39, 40, 34);
        let mut highlighted = Vec::new();
        Syntax::python_rich_rust_highlight(
            "let x = 1234;",
            &mut RustLexState::default(),
            |token, kind| {
                highlighted.push((
                    token.to_owned(),
                    Syntax::python_rich_style(kind, &background),
                ));
            },
        );

        let eq_style = highlighted
            .iter()
            .find(|(text, _)| text == "=")
            .map(|(_, style)| style.clone())
            .expect("operator token should exist");
        assert_eq!(eq_style.color, Some(Color::from_rgb(255, 70, 137)));
        assert_eq!(eq_style.bgcolor, Some(background.clone()));

        let number_style = highlighted
            .iter()
            .find(|(text, _)| text == "1234")
            .map(|(_, style)| style.clone())
            .expect("number token should exist");
        assert_eq!(number_style.color, Some(Color::from_rgb(174, 129, 255)));
        assert_eq!(number_style.bgcolor, Some(background));
    }

    #[test]
    fn test_python_rich_non_rust_operator_and_quote_styles() {
        let syntax = Syntax::new("x = \"hi\"", "python");
        let segments = syntax.render(Some(40)).expect("render should succeed");

        let eq_style = segments
            .iter()
            .find(|segment| segment.text == "=")
            .and_then(|segment| segment.style.clone())
            .expect("operator segment style should exist");
        assert_eq!(eq_style.color, Some(Color::from_rgb(255, 70, 137)));
        assert_eq!(eq_style.bgcolor, Some(Color::from_rgb(39, 40, 34)));

        let quote_style = segments
            .iter()
            .find(|segment| segment.text == "\"")
            .and_then(|segment| segment.style.clone())
            .expect("quote segment style should exist");
        assert_eq!(quote_style.color, Some(Color::from_rgb(230, 219, 116)));
        assert_eq!(quote_style.bgcolor, Some(Color::from_rgb(39, 40, 34)));
    }

    #[test]
    fn test_word_wrap_builder() {
        let syntax = Syntax::new("code", "rust").word_wrap(Some(80));
        assert_eq!(syntax.word_wrap, Some(80));

        let syntax2 = Syntax::new("code", "rust").word_wrap(None);
        assert_eq!(syntax2.word_wrap, None);
    }

    #[test]
    fn test_indent_guides_place_guide_at_indent_start() {
        let syntax = Syntax::new("    x\n", "python")
            .line_numbers(true)
            .indent_guides(true)
            .tab_size(4);

        let text: String = syntax
            .render(None)
            .expect("render should succeed")
            .iter()
            .map(|s| s.text.as_ref())
            .collect();

        // Rich-style: 4 spaces of indent become "│   ".
        assert!(
            text.contains("│   x"),
            "expected indent guide to render as '│   x', got: {text:?}"
        );
    }

    #[test]
    fn test_word_wrap_preserves_whitespace_and_continuation_gutter() {
        let code = "def long():\n    x = 'this is a very long string that should wrap'\n";
        let syntax = Syntax::new(code, "python")
            .line_numbers(true)
            .indent_guides(true)
            .tab_size(4)
            // Wrap to a narrow width so the string literal is forced to wrap.
            .word_wrap(Some(36))
            .padding(0, 0);

        let text: String = syntax
            .render(None)
            .expect("render should succeed")
            .iter()
            .map(|s| s.text.as_ref())
            .collect();

        // Ensure we wrapped across a whitespace boundary without deleting the whitespace:
        // we should see a space immediately before a newline.
        assert!(
            text.contains("string \n"),
            "expected trailing whitespace to be preserved before wrap, got: {text:?}"
        );

        // Wrapped continuation lines should be aligned under the code column (spaces where the
        // line number gutter was).
        assert!(
            text.contains("\n    that should"),
            "expected wrapped continuation line to start with the gutter width, got: {text:?}"
        );
    }

    #[test]
    fn test_line_number_style_builder() {
        use crate::style::Attributes;

        let custom_style = Style::new()
            .bold()
            .color_str("cyan")
            .expect("cyan should be a valid color");
        let syntax = Syntax::new("code", "rust").line_number_style(custom_style);

        // The line number style should be set with bold attribute
        assert!(
            syntax
                .line_number_style
                .as_ref()
                .expect("explicit style")
                .attributes
                .contains(Attributes::BOLD)
        );
    }

    #[test]
    fn test_custom_theme_and_syntax_loading_from_folder() {
        // Create a unique temp folder (we don't delete it; this avoids any ambiguity
        // about destructive filesystem operations in agent environments).
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rich_rust_syntect_custom_{nonce}"));
        std::fs::create_dir_all(&root).expect("create temp dir");

        // Minimal tmTheme (plist) that syntect can parse.
        let theme_path = root.join("TestTheme.tmTheme");
        let theme = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>name</key>
  <string>TestTheme</string>
  <key>settings</key>
  <array>
    <dict>
      <key>settings</key>
      <dict>
        <key>background</key><string>#ffffff</string>
        <key>foreground</key><string>#000000</string>
      </dict>
    </dict>
  </array>
</dict>
</plist>
"#;
        std::fs::write(&theme_path, theme).expect("write theme");

        // Minimal sublime-syntax definition.
        let syntax_path = root.join("TestLang.sublime-syntax");
        let syntax_def = r"%YAML 1.2
---
name: TestLang
file_extensions:
  - testlang
scope: source.testlang
contexts:
  main:
    - match: '.+'
      scope: text.plain
...
";
        std::fs::write(&syntax_path, syntax_def).expect("write syntax");

        let theme_set = Syntax::load_themes_from_folder(&root).expect("load themes");
        assert!(
            theme_set.themes.contains_key("TestTheme"),
            "expected TestTheme in loaded theme set"
        );
        let syntax_set = Syntax::load_syntaxes_from_folder(&root).expect("load syntaxes");

        let code = "hello\n";
        let input = root.join("sample.testlang");
        std::fs::write(&input, code).unwrap();
        let file = Syntax::from_path(&input).unwrap();
        assert_eq!(file.language, "Plain Text");
        let detected = file.clone().syntax_set(Arc::clone(&syntax_set));
        assert_eq!(detected.language, "TestLang");
        assert_eq!(
            file.language("text")
                .syntax_set(Arc::clone(&syntax_set))
                .language,
            "text"
        );
        let syntax = Syntax::new(code, "testlang")
            .syntax_set(syntax_set)
            .theme_set(theme_set)
            .theme("TestTheme");

        let rendered = syntax.render(Some(40)).expect("render with custom assets");
        let plain: String = rendered.iter().map(|s| s.text.as_ref()).collect();
        assert!(plain.contains("hello"));
    }
}
