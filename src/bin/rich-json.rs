//! Pretty-print a UTF-8 JSON document or a stream of JSON values.
use std::env;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use rich_rust::Console;
use rich_rust::renderables::json::{Json, JsonIndent, JsonOptions};

const HELP: &str = "\
Usage: rich-json [OPTIONS] <FILE|->

Pretty-print a JSON file. Use - for standard input.

  -i, --indent SPACES  Spaces per nesting level (default: 2)
      --compact        Format each value on one line
      --sort-keys      Sort object keys recursively
      --ensure-ascii   Escape non-ASCII characters
      --stream         Print successive JSON values as they arrive, including JSON Lines
      --stream-array   Print each element of one top-level array as it arrives
  -h, --help           Show this help
";

#[derive(Default, PartialEq, Eq)]
enum Input {
    #[default]
    Document,
    Stream,
    Array,
}

#[derive(Default)]
struct Options {
    path: PathBuf,
    json: JsonOptions,
    input: Input,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Option<Self>, String> {
        let mut options = Self::default();
        let mut path = None;
        let mut positional = false;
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
            match name {
                "-i" | "--indent" => {
                    let spaces = attached
                        .map(str::to_owned)
                        .or_else(|| args.next()?.into_string().ok())
                        .ok_or_else(|| format!("{name} requires a value"))?
                        .parse::<u16>()
                        .map_err(|_| "indent must be an integer from 0 to 65535".to_owned())?;
                    options.json.indent = JsonIndent::Spaces(usize::from(spaces));
                }
                _ if attached.is_some() => return Err(format!("unrecognized option {flag}")),
                "--compact" => options.json.indent = JsonIndent::None,
                "--sort-keys" => options.json.sort_keys = true,
                "--ensure-ascii" => options.json.ensure_ascii = true,
                "--stream" | "--stream-array" => {
                    let input = if name == "--stream" {
                        Input::Stream
                    } else {
                        Input::Array
                    };
                    if options.input != Input::Document && options.input != input {
                        return Err("--stream and --stream-array are mutually exclusive".to_owned());
                    }
                    options.input = input;
                }
                "-h" | "--help" => return Ok(None),
                _ => return Err(format!("unrecognized option {flag}")),
            }
        }
        options.path =
            path.ok_or_else(|| "expected a file path or - for standard input".to_owned())?;
        Ok(Some(options))
    }

    fn run(self) -> io::Result<()> {
        if self.path.as_os_str() == "-" {
            self.print_reader(io::stdin().lock(), "standard input")
        } else {
            let name = self.path.display().to_string();
            let file = File::open(&self.path)
                .map_err(|e| io::Error::new(e.kind(), format!("{name}: {e}")))?;
            self.print_reader(BufReader::new(file), &name)
        }
    }

    fn print_reader(self, reader: impl BufRead, name: &str) -> io::Result<()> {
        let console = Console::new();
        match self.input {
            Input::Document => {
                let doc = Json::from_reader_with_options(reader, self.json).map_err(|e| {
                    io::Error::new(io::ErrorKind::InvalidData, format!("{name}: {e}"))
                })?;
                console.try_print_json(&doc)?;
            }
            Input::Stream => {
                for (index, doc) in Json::stream(reader, self.json).enumerate() {
                    let doc = doc.map_err(|error| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("{name}, record {}: {error}", index + 1),
                        )
                    })?;
                    console.try_print_json(&doc)?;
                }
            }
            Input::Array => {
                Json::stream_array(reader, self.json, |doc| console.try_print_json(&doc))
                    .map_err(|error| io::Error::new(error.kind(), format!("{name}: {error}")))?;
            }
        }
        Ok(())
    }
}

fn main() -> ExitCode {
    let result = match Options::parse(env::args_os().skip(1)) {
        Ok(Some(options)) => options.run(),
        Ok(None) => io::stdout().lock().write_all(HELP.as_bytes()),
        Err(error) => {
            eprintln!("rich-json: {error}\nTry rich-json --help for usage.");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rich-json: {error}");
            ExitCode::FAILURE
        }
    }
}
