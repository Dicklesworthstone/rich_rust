//! Render UTF-8 files and streams with bundled or local grammars and themes.
use std::env;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::num::NonZeroUsize;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use rich_rust::Color;
use rich_rust::Console;
use rich_rust::renderables::Syntax;
use syntect::highlighting::ThemeSet;
use syntect::parsing::SyntaxSet;

const HELP: &str = "\
Usage: rich-syntax [OPTIONS] <FILE|->
       rich-syntax [--theme-dir DIR] --list-themes
       rich-syntax [--syntax-dir DIR] --list-languages

Highlight a UTF-8 file. Use - for standard input. The filename and first
line select the language automatically. Unknown files are shown as plain text.

  -x, --lexer NAME         Select a language by name or extension
  -t, --theme NAME         Select a color theme
      --syntax-dir DIR     Load .sublime-syntax grammars before bundled grammars
      --theme-dir DIR      Load .tmTheme files by filename without extension
  -b, --background-color COLOR  Override the theme background
  -l, --line-numbers       Show original source line numbers
      --stream             Display each complete line as it arrives; grow number
                           gutters as needed and leave blank rows unguided
      --line-range A:B     Show inclusive lines; a finite end stops reading early
      --highlight-line N   Mark a line in the number gutter (repeatable)
  -i, --indent-guides      Show indentation guides
  -w, --width COLUMNS      Set the viewport width (default: detected width)
  -r, --wrap               Wrap long lines to the viewport
  -s, --soft-wrap          Leave long lines intact for the terminal to wrap
  -p, --padding CELLS      Add padding on all four sides
  -c, --force-color        Include terminal styles even when output is redirected
      --list-themes        List available color themes
      --list-languages     List available language names
  -h, --help               Show this help
";

enum Command {
    Render(Options),
    Print(String),
}

enum Catalog {
    Languages,
    Themes,
}

#[derive(Default)]
struct Options {
    path: PathBuf,
    lexer: Option<String>,
    theme: Option<String>,
    grammars: Option<Arc<SyntaxSet>>,
    themes: Option<Arc<ThemeSet>>,
    background: Option<Color>,
    line_numbers: bool,
    stream: bool,
    lines: Option<RangeInclusive<usize>>,
    highlights: Vec<usize>,
    indent_guides: bool,
    width: Option<usize>,
    wrap: bool,
    soft_wrap: bool,
    padding: usize,
    force_color: bool,
}

fn line_number(value: &str) -> Result<usize, String> {
    value
        .parse::<NonZeroUsize>()
        .map(NonZeroUsize::get)
        .map_err(|_| format!("expected a positive line number, got {value:?}"))
}

fn line_range(value: &str) -> Result<RangeInclusive<usize>, String> {
    let Some((start, end)) = value.split_once(':') else {
        let n = line_number(value)?;
        return Ok(n..=n);
    };
    if start.is_empty() && end.is_empty() {
        return Err("a line range needs a start or end".to_owned());
    }
    let start = if start.is_empty() {
        1
    } else {
        line_number(start)?
    };
    let end = if end.is_empty() {
        usize::MAX
    } else {
        line_number(end)?
    };
    if end < start {
        return Err("the end of a line range must follow its start".to_owned());
    }
    Ok(start..=end)
}

impl Options {
    fn catalog(&self, catalog: Catalog) -> String {
        let mut names = match catalog {
            Catalog::Languages => {
                let mut names = Syntax::available_languages();
                if let Some(set) = &self.grammars {
                    names.extend(set.syntaxes().iter().map(|syntax| syntax.name.clone()));
                }
                names
            }
            Catalog::Themes => {
                let mut names = Syntax::available_themes();
                if let Some(set) = &self.themes {
                    names.extend(set.themes.keys().cloned());
                }
                names
            }
        };
        names.sort();
        names.dedup();
        names.join("\n") + "\n"
    }

    fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Command, String> {
        let mut options = Self::default();
        let mut path = None;
        let mut positional = false;
        let mut catalog = None;
        while let Some(arg) = args.next() {
            if !positional && arg == "--" {
                positional = true;
                continue;
            }
            let Some(flag) = arg
                .to_str()
                .filter(|s| !positional && s.starts_with('-') && *s != "-")
            else {
                if path.replace(PathBuf::from(arg)).is_some() {
                    return Err("expected one input file".to_owned());
                }
                continue;
            };
            let (name, attached) = flag
                .split_once('=')
                .map_or((flag, None), |(k, v)| (k, Some(v)));
            let mut raw_value = || {
                attached
                    .map(OsString::from)
                    .or_else(|| args.next())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| format!("{name} requires a value"))
            };
            let mut value = || {
                raw_value()?
                    .into_string()
                    .map_err(|_| format!("{name} requires UTF-8"))
            };
            match name {
                "-x" | "--lexer" => options.lexer = Some(value()?),
                "-t" | "--theme" => options.theme = Some(value()?),
                "--syntax-dir" | "--theme-dir" => {
                    let folder = PathBuf::from(raw_value()?);
                    if !folder.is_dir() {
                        return Err(format!(
                            "{name} requires a directory, got {}",
                            folder.display()
                        ));
                    }
                    let context = |error| format!("{name} {}: {error}", folder.display());
                    if name == "--syntax-dir" {
                        if options.grammars.is_some() {
                            return Err(format!("specify {name} only once"));
                        }
                        options.grammars =
                            Some(Syntax::load_syntaxes_from_folder(&folder).map_err(context)?);
                    } else {
                        if options.themes.is_some() {
                            return Err(format!("specify {name} only once"));
                        }
                        options.themes =
                            Some(Syntax::load_themes_from_folder(&folder).map_err(context)?);
                    }
                }
                "-b" | "--background-color" => {
                    let color = value()?;
                    options.background = Some(Color::parse(&color).map_err(|e| e.to_string())?);
                }
                "-w" | "--width" => {
                    let width = value()?
                        .parse::<std::num::NonZeroU16>()
                        .map_err(|_| "width must be an integer from 1 to 65535".to_owned())?;
                    options.width = Some(usize::from(width.get()));
                }
                "-p" | "--padding" => {
                    options.padding =
                        usize::from(value()?.parse::<u16>().map_err(|_| {
                            "padding must be an integer from 0 to 65535".to_owned()
                        })?);
                }
                "--line-range" => options.lines = Some(line_range(&value()?)?),
                "--highlight-line" => options.highlights.push(line_number(&value()?)?),
                _ if attached.is_some() => return Err(format!("unrecognized option {flag}")),
                "-c" | "--force-color" => options.force_color = true,
                "-l" | "--line-numbers" => options.line_numbers = true,
                "--stream" => options.stream = true,
                "-i" | "--indent-guides" => options.indent_guides = true,
                "-r" | "--wrap" => options.wrap = true,
                "-s" | "--soft-wrap" => options.soft_wrap = true,
                "--list-languages" => catalog = Some(Catalog::Languages),
                "--list-themes" => catalog = Some(Catalog::Themes),
                "-h" | "--help" => return Ok(Command::Print(HELP.to_owned())),
                _ => return Err(format!("unrecognized option {flag}")),
            }
        }
        if let Some(catalog) = catalog {
            return Ok(Command::Print(options.catalog(catalog)));
        }
        options.path =
            path.ok_or_else(|| "expected a file path or - for standard input".to_owned())?;
        if let Some(lexer) = &options.lexer
            && !options
                .grammars
                .as_ref()
                .is_some_and(|set| set.find_syntax_by_token(lexer).is_some())
            && !Syntax::supports_language(lexer)
        {
            return Err(format!(
                "unknown language {lexer:?} for --lexer. Run rich-syntax --list-languages to see available names."
            ));
        }
        if let Some(theme) = &options.theme
            && !options
                .themes
                .as_ref()
                .is_some_and(|set| set.themes.contains_key(theme))
            && !Syntax::supports_theme(theme)
        {
            return Err(format!(
                "unknown theme {theme:?} for --theme. Run rich-syntax --list-themes to see available names."
            ));
        }
        Ok(Command::Render(options))
    }

    fn render(self) -> io::Result<()> {
        if self.path.as_os_str() == "-" {
            self.render_reader(io::stdin().lock(), "standard input")
        } else {
            let name = self.path.display().to_string();
            let file = File::open(&self.path)
                .map_err(|e| io::Error::new(e.kind(), format!("{name}: {e}")))?;
            self.render_reader(BufReader::new(file), &name)
        }
    }

    fn render_reader(self, mut reader: impl BufRead, name: &str) -> io::Result<()> {
        let context = |e: io::Error| io::Error::new(e.kind(), format!("{name}: {e}"));
        let mut syntax = if !self.stream
            && let Some(range) = &self.lines
        {
            let mut syntax = Syntax::from_reader_range(&mut reader, &self.path, range.clone())
                .map_err(context)?;
            if let Some(lexer) = self.lexer {
                syntax = syntax.language(lexer);
            }
            syntax
        } else {
            let source = if self.stream {
                String::new()
            } else {
                io::read_to_string(&mut reader).map_err(context)?
            };
            let mut syntax = match self.lexer {
                Some(lexer) => Syntax::new(source, lexer),
                None => Syntax::from_source_path(source, &self.path),
            };
            if let Some(range) = self.lines {
                syntax = syntax.line_range(range);
            }
            syntax
        };
        let mut builder = Console::builder();
        if self.force_color {
            builder = builder.force_terminal(true);
        }
        if let Some(width) = self.width {
            builder = builder.width(width);
        }
        let console = builder.build();
        let width = console.width();
        if let Some(grammars) = self.grammars {
            syntax = syntax.extra_syntax_set(grammars);
        }
        if let Some(themes) = self.themes {
            syntax = syntax.theme_set(themes);
        }
        if let Some(theme) = self.theme {
            syntax = syntax.theme(theme);
        }
        if let Some(background) = self.background {
            syntax = syntax.background_color(background);
        }
        syntax = syntax
            .line_numbers(self.line_numbers || !self.highlights.is_empty())
            .highlight_lines(self.highlights)
            .indent_guides(self.indent_guides)
            .padding(self.padding, self.padding)
            .word_wrap(self.wrap.then_some(width));
        // Only physical soft wrapping can exceed the viewport. The highlighter
        // reserves room for the gutter and padding when it builds wrapped rows.
        let max_width = (!self.soft_wrap || self.wrap).then_some(width);
        if self.stream {
            return syntax
                .render_stream(reader, max_width, |rows| console.try_print_segments(rows))
                .map_err(context);
        }
        let mut segments = syntax
            .render(max_width)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        // Natural-width rendering also serves inline library callers. A displayed
        // document should finish its last line before the shell prompt returns.
        if segments
            .last()
            .is_some_and(|segment| !segment.text.ends_with('\n'))
        {
            segments.push(rich_rust::Segment::line());
        }
        console.try_print_segments(&segments)
    }
}

fn main() -> ExitCode {
    let result = match Options::parse(env::args_os().skip(1)) {
        Ok(Command::Render(options)) => options.render(),
        Ok(Command::Print(text)) => io::stdout().lock().write_all(text.as_bytes()),
        Err(error) => {
            eprintln!("rich-syntax: {error}\nTry rich-syntax --help for usage.");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rich-syntax: {error}");
            if error.kind() == io::ErrorKind::InvalidInput {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
