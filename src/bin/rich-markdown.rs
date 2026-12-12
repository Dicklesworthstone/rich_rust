//! Render a Markdown document from a file or standard input.
use std::env;
use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use rich_rust::console::Console;
use rich_rust::interactive::Pager;
use rich_rust::renderables::Markdown;
use rich_rust::text::JustifyMethod;

#[cfg(feature = "syntax")]
mod highlighting;

const HELP: &str = "\
Usage: rich-markdown [OPTIONS] <FILE|->
       rich-markdown [--theme-dir DIR] --list-themes
       rich-markdown [--syntax-dir DIR] --list-languages

Render a UTF-8 Markdown file. Use - to read from standard input.
With --hyperlinks, relative links and images resolve against the input file.

  -w, --width COLUMNS          Set the output width (1 to 65535)
  -j, --justify                Fully justify paragraphs
  -y, --hyperlinks             Use terminal hyperlinks instead of printing URLs
      --autolinks              Recognize bare web and email addresses in prose
      --html                   Show text and simple formatting from embedded HTML
  -c, --force-color            Enable terminal styling when output is redirected
  -p, --page                   Open the document in the terminal pager
  -t, --code-theme NAME        Select a fenced-code theme (requires syntax)
  -i, --inline-code-lexer NAME Highlight inline code in this language (requires syntax)
      --inline-code-theme NAME Select an inline-code theme (requires syntax)
      --syntax-dir DIR         Add .sublime-syntax code grammars (requires syntax)
      --theme-dir DIR          Add .tmTheme files by filename stem (requires syntax)
      --list-themes            List available color themes (requires syntax)
      --list-languages         List available language names (requires syntax)
  -h, --help                   Show this help
";

enum Action {
    Render(Options),
    Print(String),
}

#[derive(Default)]
struct Options {
    path: PathBuf,
    width: Option<usize>,
    justify: bool,
    hyperlinks: bool,
    autolinks: bool,
    html: bool,
    force_color: bool,
    page: bool,
    code_theme: Option<String>,
    inline_lexer: Option<String>,
    inline_theme: Option<String>,
    #[cfg(feature = "syntax")]
    registries: highlighting::Registries,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Action, String> {
        let mut options = Self::default();
        let mut path = None;
        let mut positional = false;
        while let Some(arg) = args.next() {
            if !positional && arg == "--" {
                positional = true;
                continue;
            }
            let flag = arg
                .to_str()
                .filter(|s| !positional && s.starts_with('-') && *s != "-");
            let Some(flag) = flag else {
                if path.replace(PathBuf::from(arg)).is_some() {
                    return Err("expected one input file".into());
                }
                continue;
            };
            let (name, attached) = flag
                .split_once('=')
                .map_or((flag, None), |(k, v)| (k, Some(v)));
            #[cfg(feature = "syntax")]
            if options.registries.parse_option(name, attached, &mut args)? {
                continue;
            }
            let mut value = || {
                attached
                    .map(str::to_owned)
                    .or_else(|| args.next()?.into_string().ok())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| format!("{name} requires a value"))
            };
            match name {
                "-w" | "--width" => {
                    let width = value()?
                        .parse::<std::num::NonZeroU16>()
                        .map_err(|_| "width must be an integer from 1 to 65535".to_owned())?;
                    options.width = Some(usize::from(width.get()));
                }
                "-t" | "--code-theme" => options.code_theme = Some(value()?),
                "-i" | "--inline-code-lexer" => options.inline_lexer = Some(value()?),
                "--inline-code-theme" => options.inline_theme = Some(value()?),
                #[cfg(not(feature = "syntax"))]
                "--list-themes" | "--list-languages" | "--syntax-dir" | "--theme-dir" => {
                    return Err(format!("{name} requires a build with the syntax feature"));
                }
                "-h" | "--help" if attached.is_none() => return Ok(Action::Print(HELP.into())),
                "-j" | "--justify" if attached.is_none() => options.justify = true,
                "-y" | "--hyperlinks" if attached.is_none() => options.hyperlinks = true,
                "--autolinks" if attached.is_none() => options.autolinks = true,
                "--html" if attached.is_none() => options.html = true,
                "-c" | "--force-color" if attached.is_none() => options.force_color = true,
                "-p" | "--page" if attached.is_none() => options.page = true,
                _ => return Err(format!("unrecognized option {flag}")),
            }
        }
        #[cfg(feature = "syntax")]
        if let Some(listing) = options.registries.catalog() {
            return Ok(Action::Print(listing));
        }
        options.path =
            path.ok_or_else(|| "expected a file path or - for standard input".to_owned())?;
        if !cfg!(feature = "syntax")
            && (options.code_theme.is_some()
                || options.inline_lexer.is_some()
                || options.inline_theme.is_some())
        {
            return Err("code highlighting options require a build with the syntax feature".into());
        }
        #[cfg(feature = "syntax")]
        {
            options
                .registries
                .check_language("--inline-code-lexer", options.inline_lexer.as_deref())?;
            options
                .registries
                .check_theme("--code-theme", options.code_theme.as_deref())?;
            options
                .registries
                .check_theme("--inline-code-theme", options.inline_theme.as_deref())?;
        }
        Ok(Action::Render(options))
    }

    fn render(self) -> io::Result<()> {
        let document = if self.path.as_os_str() == "-" {
            let source = io::read_to_string(io::stdin().lock()).map_err(|error| {
                io::Error::new(error.kind(), format!("standard input: {error}"))
            })?;
            Markdown::new(source)
        } else {
            Markdown::from_path(&self.path).map_err(|error| {
                io::Error::new(error.kind(), format!("{}: {error}", self.path.display()))
            })?
        };
        let mut document = document
            .hyperlinks(self.hyperlinks)
            .autolinks(self.autolinks)
            .html(self.html);
        if self.justify {
            document = document.justify(JustifyMethod::Full);
        }
        #[cfg(feature = "syntax")]
        {
            if let Some(grammars) = self.registries.grammars {
                document = document.extra_syntax_set(grammars);
            }
            if let Some(themes) = self.registries.themes {
                document = document.theme_set(themes);
            }
        }
        if let Some(theme) = self.code_theme {
            document = document.code_theme(theme);
        }
        if let Some(lexer) = self.inline_lexer {
            document = document.inline_code_lexer(lexer);
        }
        if let Some(theme) = self.inline_theme {
            document = document.inline_code_theme(theme);
        }
        let mut builder = Console::builder();
        if let Some(width) = self.width {
            builder = builder.width(width);
        }
        if self.force_color {
            builder = builder.force_terminal(true);
        }
        let console = builder.build();
        // A forced color palette can be used in a redirected report. Only
        // a physical terminal should hand that report to an interactive pager.
        if self.page && io::stdout().is_terminal() {
            Pager::new().page(&console, |console| console.print_renderable(&document))
        } else {
            console.try_print_renderable(&document)
        }
    }
}

fn main() -> ExitCode {
    let result = match Options::parse(env::args_os().skip(1)) {
        Ok(Action::Render(options)) => options.render(),
        Ok(Action::Print(text)) => io::stdout().lock().write_all(text.as_bytes()),
        Err(message) => {
            eprintln!("rich-markdown: {message}\nTry rich-markdown --help for usage.");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rich-markdown: {error}");
            ExitCode::FAILURE
        }
    }
}
