//! Declarative, styled progress text assembled from one task snapshot.

use std::collections::HashSet;
use std::fmt;
use std::sync::{Arc, LazyLock};

use super::{ProgressColumn, TaskSnapshot};
use crate::console::Console;
use crate::highlighter::Highlighter;
use crate::markup::{self, MarkupError};
use crate::renderables::{Column, TableEntry};
use crate::style::Style;
use crate::text::{JustifyMethod, OverflowMethod, Text};

/// A malformed progress text template, rejected before rendering any tasks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextColumnError {
    /// Invalid braces, field names, or format specifications. The offset is a
    /// UTF-8 byte offset in the original template.
    InvalidTemplate { offset: usize, message: String },
    /// Invalid markup in a [`TextColumn::with_markup`] template.
    Markup(MarkupError),
    /// A replacement field occurred inside a markup tag. Fields must appear
    /// in visible text; use styled task values for dynamic hyperlinks.
    FieldInMarkup,
}

impl fmt::Display for TextColumnError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTemplate { offset, message } => {
                write!(
                    formatter,
                    "invalid progress text template at byte {offset}: {message}"
                )
            }
            Self::Markup(error) => error.fmt(formatter),
            Self::FieldInMarkup => formatter.write_str(
                "progress replacement fields must appear in text, not inside markup tags",
            ),
        }
    }
}

impl std::error::Error for TextColumnError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Markup(error) => Some(error),
            Self::InvalidTemplate { .. } | Self::FieldInMarkup => None,
        }
    }
}

/// A progress column that combines task values in a reusable format string.
///
/// [`Self::new`] treats the template as literal text. [`Self::with_markup`]
/// enables Rich markup in the template. Definitions stay live in the assembled
/// text and resolve through the console that eventually renders it. Descriptions
/// and custom fields retain their own styles and hyperlinks above the template
/// layers, and their contents are never parsed as markup.
///
/// Supported replacement fields are `task.description`, `task.id`,
/// `task.completed`, `task.total`, `task.remaining`, `task.percentage`,
/// `task.speed`, `task.elapsed`, `task.time_remaining`, `task.visible`,
/// `task.started`, `task.running`, `task.finished`, and `task.fields[name]`.
/// Field names may contain Unicode, spaces, and colons, but not brackets or
/// braces. Duration values are seconds; speed is units per second. Unknown
/// totals, estimates, and absent custom fields use [`Self::missing`], which
/// defaults to `?`. An unknown total also makes the percentage unavailable.
///
/// A field may have `:[align][width][.precision][type]`, where alignment is
/// `<`, `>`, or `^`. Width and text precision count terminal cells; numeric
/// precision counts fractional digits. Counts support `d`, text supports `s`,
/// and percentages, rates, and seconds support `f` (types are optional).
/// A leading zero in a numeric width pads with zeroes. Counts remain exact
/// `u64` values and do not accept fractional precision. Width is limited to
/// 4096 cells and precision to 64. Other Python format syntax is rejected.
/// Use `{{` and `}}` for literal braces.
///
/// ```rust
/// use std::sync::Arc;
/// use rich_rust::{Console, prelude::*};
///
/// let column = TextColumn::with_markup(
///     "[progress.description]{task.description}[/] \
///      {task.completed:>4d}/{task.total} {task.percentage:5.1f}% \
///      {task.fields[filename]}",
/// )?;
/// let progress = Progress::new(Console::new().shared())
///     .with_columns(vec![Arc::new(column)]);
/// let task = progress.add_task("Uploading", Some(100));
/// progress.set_field(task, "filename", "[draft].zip")?;
/// progress.advance(task, 25)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone)]
pub struct TextColumn {
    template: String,
    marker: char,
    fields: Vec<Replacement>,
    markup: bool,
    style: Style,
    justify: JustifyMethod,
    missing: Text,
    highlighter: Option<Arc<dyn Highlighter>>,
}

impl fmt::Debug for TextColumn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TextColumn")
            .field("template", &self.template)
            .field("marker", &self.marker)
            .field("fields", &self.fields)
            .field("markup", &self.markup)
            .field("style", &self.style)
            .field("justify", &self.justify)
            .field("missing", &self.missing)
            .field("highlighter", &self.highlighter.is_some())
            .finish()
    }
}

impl TextColumn {
    /// Compile a template with literal text and task replacement fields.
    pub fn new(template: impl AsRef<str>) -> Result<Self, TextColumnError> {
        Self::compile(template.as_ref(), false)
    }

    /// Compile a template containing Rich markup around replacement fields.
    /// Values are inserted after parsing markup, so their text cannot open or
    /// close tags. Interpolation inside tag definitions is rejected.
    pub fn with_markup(template: impl AsRef<str>) -> Result<Self, TextColumnError> {
        Self::compile(template.as_ref(), true)
    }

    fn compile(template: &str, markup: bool) -> Result<Self, TextColumnError> {
        // A single scalar makes source-to-rendered positions unambiguous even
        // beside combining characters or wide glyphs. Task values are inserted
        // after this scan, so they may contain the marker without ambiguity.
        let characters: HashSet<_> = template.chars().collect();
        let marker = (0xE000..=0xF8FF)
            .chain(0..=0x10_FFFF)
            .filter_map(char::from_u32)
            .find(|character| !characters.contains(character))
            .ok_or_else(|| invalid(0, "template contains every Unicode scalar"))?;
        let mut skeleton = String::with_capacity(template.len());
        let mut fields = Vec::new();
        let mut characters = template.char_indices().peekable();
        while let Some((offset, character)) = characters.next() {
            match character {
                '{' if characters.peek().is_some_and(|(_, next)| *next == '{') => {
                    characters.next();
                    skeleton.push('{');
                }
                '{' => {
                    let start = offset + 1;
                    let mut end = None;
                    for (position, next) in characters.by_ref() {
                        match next {
                            '}' => {
                                end = Some(position);
                                break;
                            }
                            '{' => {
                                return Err(invalid(
                                    position,
                                    "nested replacement fields are unsupported",
                                ));
                            }
                            _ => {}
                        }
                    }
                    let end = end.ok_or_else(|| invalid(offset, "unclosed replacement field"))?;
                    fields.push(Replacement::parse(&template[start..end], offset)?);
                    skeleton.push(marker);
                }
                '}' if characters.peek().is_some_and(|(_, next)| *next == '}') => {
                    characters.next();
                    skeleton.push('}');
                }
                '}' => {
                    return Err(invalid(
                        offset,
                        "unmatched closing brace; use }} for a literal brace",
                    ));
                }
                _ => skeleton.push(character),
            }
        }
        if markup {
            let parsed = markup::render_with_style_resolver(&skeleton, |_| Style::new())
                .map_err(TextColumnError::Markup)?;
            if parsed
                .plain()
                .chars()
                .filter(|&character| character == marker)
                .count()
                != fields.len()
            {
                return Err(TextColumnError::FieldInMarkup);
            }
        }
        Ok(Self {
            template: skeleton,
            marker,
            fields,
            markup,
            style: Style::new(),
            justify: JustifyMethod::Left,
            missing: Text::new("?"),
            highlighter: None,
        })
    }

    /// Base style underneath template markup and the task values' own styles.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Align the complete cell within its allocated table column.
    #[must_use]
    pub fn justify(mut self, justify: JustifyMethod) -> Self {
        self.justify = justify;
        self
    }

    /// Styled fallback for unavailable metrics and missing application fields.
    /// Field width still applies, but numeric precision never changes this text.
    #[must_use]
    pub fn missing(mut self, value: impl Into<Text>) -> Self {
        self.missing = value.into();
        self
    }

    /// Apply an optional highlighter to the assembled cell with its active theme.
    #[must_use]
    pub fn highlighter(mut self, highlighter: impl Highlighter + 'static) -> Self {
        self.highlighter = Some(Arc::new(highlighter));
        self
    }

    /// Assemble one snapshot without producing terminal output.
    ///
    /// Template definitions remain deferred in the returned `Text`. This console
    /// supplies their standalone fallbacks; rendering the text through another
    /// console resolves its current theme without rebuilding the task snapshot.
    #[must_use]
    pub fn render_text(&self, task: &TaskSnapshot, console: &Console) -> Text {
        let template = if self.markup {
            // Syntax was validated at construction. Theme lookup cannot change
            // the tag structure or the positions of our replacement markers.
            markup::render_markup_deferred(&self.template, false, |style| console.get_style(style))
                .expect("validated progress template markup")
        } else {
            Text::new(&self.template)
        };
        let mut text = Text::new("");
        text.set_style(self.style.clone());
        text.justify = self.justify;
        let mut start = 0;
        let mut fields = self.fields.iter();
        for (position, character) in template.plain().chars().enumerate() {
            if character != self.marker {
                continue;
            }
            text.append_text(&template.slice(start, position));
            let mut value = fields
                .next()
                .expect("validated replacement count")
                .render(task, &self.missing);
            // Template layers belong below the value's own base and spans.
            // Promote that concrete base in place so prepending named layers
            // does not freeze their current fallback or copy the value's text.
            let value_style = value.style().clone();
            if !value_style.is_null() && value_style != Style::default() {
                value.stylize_before(0, value.len(), value_style);
            }
            value.set_style(template.style().clone());
            for span in template.spans().iter().rev() {
                if span.start <= position && position < span.end {
                    value.add_span_before(span.with_range(0, value.len()));
                }
            }
            text.append_text(&value);
            start = position + 1;
        }
        text.append_text(&template.slice(start, template.len()));
        if let Some(highlighter) = &self.highlighter {
            highlighter.highlight(console, &mut text);
        }
        text
    }
}

impl ProgressColumn for TextColumn {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        // The standalone callback has the same defaults as a standalone
        // Console, without constructing a theme anew for every task row.
        static CONSOLE: LazyLock<Console> = LazyLock::new(|| {
            Console::builder()
                .force_terminal(false)
                .file(Box::new(std::io::sink()))
                .build()
        });
        self.render_text(task, &CONSOLE).into()
    }

    fn render_with_console(&self, task: &TaskSnapshot, console: &Console) -> TableEntry<'static> {
        self.render_text(task, console).into()
    }

    fn table_column(&self) -> Column {
        Column::default()
            .no_wrap()
            .overflow(OverflowMethod::Ellipsis)
            .justify(self.justify)
    }
}

fn invalid(offset: usize, message: impl Into<String>) -> TextColumnError {
    TextColumnError::InvalidTemplate {
        offset,
        message: message.into(),
    }
}

#[derive(Debug, Clone)]
struct Replacement {
    field: Field,
    format: FieldFormat,
}

#[derive(Debug, Clone)]
enum Field {
    Description,
    Id,
    Completed,
    Total,
    Remaining,
    Percentage,
    Speed,
    Elapsed,
    TimeRemaining,
    Visible,
    Started,
    Running,
    Finished,
    Custom(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValueKind {
    Text,
    Count,
    Number,
}

impl Field {
    const fn kind(&self) -> ValueKind {
        match self {
            Self::Id | Self::Completed | Self::Total | Self::Remaining => ValueKind::Count,
            Self::Percentage | Self::Speed | Self::Elapsed | Self::TimeRemaining => {
                ValueKind::Number
            }
            _ => ValueKind::Text,
        }
    }
}

impl Replacement {
    fn parse(source: &str, offset: usize) -> Result<Self, TextColumnError> {
        let (field, specification) = if let Some(custom) = source.strip_prefix("task.fields[") {
            let Some((name, tail)) = custom.split_once(']') else {
                return Err(invalid(offset, "custom field requires a closing ]"));
            };
            if name.is_empty() || name.contains(['[', '{', '}']) {
                return Err(invalid(
                    offset,
                    "custom field name must be nonempty and contain no brackets or braces",
                ));
            }
            let specification = if tail.is_empty() {
                ""
            } else {
                tail.strip_prefix(':')
                    .ok_or_else(|| invalid(offset, "unexpected text after custom field name"))?
            };
            (Field::Custom(name.to_string()), specification)
        } else {
            let (name, specification) = source.split_once(':').unwrap_or((source, ""));
            let field = match name {
                "task.description" => Field::Description,
                "task.id" => Field::Id,
                "task.completed" => Field::Completed,
                "task.total" => Field::Total,
                "task.remaining" => Field::Remaining,
                "task.percentage" => Field::Percentage,
                "task.speed" => Field::Speed,
                "task.elapsed" => Field::Elapsed,
                "task.time_remaining" => Field::TimeRemaining,
                "task.visible" => Field::Visible,
                "task.started" => Field::Started,
                "task.running" => Field::Running,
                "task.finished" => Field::Finished,
                _ => return Err(invalid(offset, format!("unknown task field {name:?}"))),
            };
            (field, specification)
        };
        let format = FieldFormat::parse(specification, field.kind(), offset)?;
        Ok(Self { field, format })
    }

    fn render(&self, task: &TaskSnapshot, missing: &Text) -> Text {
        let value = match &self.field {
            Field::Description => Value::Text(&task.description),
            Field::Id => Value::Count(task.id.value()),
            Field::Completed => Value::Count(task.completed),
            Field::Total => task.total.map_or(Value::Missing, Value::Count),
            Field::Remaining => task.remaining().map_or(Value::Missing, Value::Count),
            Field::Percentage => task
                .total
                .map_or(Value::Missing, |_| Value::Number(task.percentage())),
            Field::Speed => task
                .speed
                .filter(|value| value.is_finite())
                .map_or(Value::Missing, Value::Number),
            Field::Elapsed => task
                .elapsed
                .map_or(Value::Missing, |value| Value::Number(value.as_secs_f64())),
            Field::TimeRemaining => task
                .time_remaining
                .map_or(Value::Missing, |value| Value::Number(value.as_secs_f64())),
            Field::Visible => Value::Boolean(task.visible),
            Field::Started => Value::Boolean(task.started),
            Field::Running => Value::Boolean(task.running),
            Field::Finished => Value::Boolean(task.finished),
            Field::Custom(name) => task.fields.get(name).map_or(Value::Missing, Value::Text),
        };
        self.format.render(value, missing)
    }
}

#[derive(Clone, Copy)]
enum Value<'a> {
    Text(&'a Text),
    Count(u64),
    Number(f64),
    Boolean(bool),
    Missing,
}

#[derive(Debug, Clone)]
struct FieldFormat {
    align: JustifyMethod,
    width: usize,
    precision: Option<usize>,
    zero: bool,
}

impl FieldFormat {
    fn parse(source: &str, kind: ValueKind, offset: usize) -> Result<Self, TextColumnError> {
        let error = || {
            invalid(
                offset,
                format!("unsupported format {source:?} for this task field"),
            )
        };
        let mut chars = source.chars().peekable();
        let align = match chars.peek() {
            Some('<') => {
                chars.next();
                JustifyMethod::Left
            }
            Some('>') => {
                chars.next();
                JustifyMethod::Right
            }
            Some('^') => {
                chars.next();
                JustifyMethod::Center
            }
            _ if kind == ValueKind::Text => JustifyMethod::Left,
            _ => JustifyMethod::Right,
        };
        let zero = kind != ValueKind::Text && chars.peek() == Some(&'0');
        let width: String = std::iter::from_fn(|| chars.next_if(char::is_ascii_digit)).collect();
        let width = if width.is_empty() {
            0
        } else {
            width.parse::<usize>().map_err(|_| error())?
        };
        let precision = if chars.peek() == Some(&'.') {
            chars.next();
            let digits: String =
                std::iter::from_fn(|| chars.next_if(char::is_ascii_digit)).collect();
            Some(digits.parse::<usize>().map_err(|_| error())?)
        } else {
            None
        };
        let presentation = chars.next();
        let valid_type = match presentation {
            None => true,
            Some('s') => kind == ValueKind::Text,
            Some('d') => kind == ValueKind::Count,
            Some('f') => kind == ValueKind::Number,
            _ => false,
        };
        if !valid_type
            || chars.next().is_some()
            || width > 4096
            || precision.is_some_and(|precision| precision > 64)
            || (kind == ValueKind::Count && precision.is_some())
            || (zero && align != JustifyMethod::Right)
        {
            return Err(error());
        }
        let precision = precision.or_else(|| (presentation == Some('f')).then_some(6));
        Ok(Self {
            align,
            width,
            precision,
            zero,
        })
    }

    fn render(&self, value: Value<'_>, missing: &Text) -> Text {
        let numeric = matches!(value, Value::Count(_) | Value::Number(_));
        let textual = matches!(value, Value::Text(_) | Value::Boolean(_));
        let mut text = match value {
            Value::Text(text) => text.clone(),
            Value::Count(value) => Text::new(value.to_string()),
            Value::Number(value) => Text::new(self.precision.map_or_else(
                || value.to_string(),
                |precision| format!("{value:.precision$}"),
            )),
            Value::Boolean(value) => Text::new(value.to_string()),
            Value::Missing => missing.clone(),
        };
        if textual && let Some(precision) = self.precision {
            text.truncate(precision, OverflowMethod::Crop, false);
        }
        if numeric && self.zero && text.cell_len() < self.width {
            let zeros = "0".repeat(self.width - text.cell_len());
            // Preserve the sign before any zero padding, including a negative
            // rate supplied through a manually constructed public snapshot.
            if let Some(tail) = text.plain().strip_prefix('-') {
                text = Text::new(format!("-{zeros}{tail}"));
            } else {
                text = Text::new(format!("{zeros}{}", text.plain()));
            }
        } else {
            text.pad(self.width, self.align);
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::io::{self, Write};
    use std::sync::Mutex;
    use std::time::Duration;

    use crate::renderables::Renderable;
    use crate::renderables::progress::{Progress, TaskId};
    use crate::style::Attributes;
    use crate::theme::Theme;

    fn console() -> Console {
        Console::builder()
            .force_terminal(false)
            .width(100)
            .file(Box::new(io::sink()))
            .build()
    }

    fn snapshot() -> TaskSnapshot {
        TaskSnapshot {
            id: TaskId(7),
            description: Text::new("Build"),
            total: Some(40),
            completed: 10,
            visible: true,
            started: true,
            running: true,
            finished: false,
            fields: BTreeMap::new(),
            elapsed: Some(Duration::from_millis(2500)),
            speed: Some(4.0),
            time_remaining: Some(Duration::from_millis(7500)),
        }
    }

    fn style_at(text: &Text, position: usize) -> Style {
        text.spans()
            .iter()
            .filter(|span| span.start <= position && position < span.end)
            .fold(text.style().clone(), |style, span| {
                style.combine(&span.style)
            })
    }

    fn resolved_characters(text: &Text, console: &Console) -> Vec<(char, Style)> {
        let mut characters = Vec::new();
        for segment in text.render_with_console(console, "") {
            let style = segment.style.unwrap_or_default();
            characters.extend(
                segment
                    .text
                    .chars()
                    .map(|character| (character, style.clone())),
            );
        }
        characters
    }

    #[test]
    fn formats_counts_percentages_seconds_flags_and_literal_braces() {
        let column = TextColumn::new(
            "{{{task.id:03d}}}|{task.description:<8s}|{task.completed:>4d}/{task.total}|\
             {task.percentage:05.1f}%|{task.remaining}|{task.speed:.2f}/s|\
             {task.elapsed:.1f}s|{task.time_remaining:6.2f}s|\
             {task.visible}/{task.started}/{task.running}/{task.finished}",
        )
        .unwrap();
        let text = column.render_text(&snapshot(), &console());
        assert_eq!(
            text.plain(),
            "{007}|Build   |  10/40|025.0%|30|4.00/s|2.5s|  7.50s|true/true/true/false"
        );
        assert_eq!(
            TextColumn::new("{task.speed:f}|{task.speed}")
                .unwrap()
                .render_text(&snapshot(), &console())
                .plain(),
            "4.000000|4",
        );
    }

    #[test]
    fn preserves_exact_large_counts_and_distinguishes_unknown_from_empty_totals() {
        let console = console();
        let column = TextColumn::new(
            "{task.completed:d}/{task.total:d}|{task.remaining:d}|{task.percentage:.0f}",
        )
        .unwrap();
        let mut task = snapshot();
        task.completed = u64::MAX - 1;
        task.total = Some(u64::MAX);
        assert_eq!(
            column.render_text(&task, &console).plain(),
            "18446744073709551614/18446744073709551615|1|100"
        );
        task.completed = 0;
        task.total = None;
        assert_eq!(column.render_text(&task, &console).plain(), "0/?|?|?");
        task.total = Some(0);
        assert_eq!(column.render_text(&task, &console).plain(), "0/0|0|100");
        task.completed = 9;
        task.total = Some(3);
        assert_eq!(column.render_text(&task, &console).plain(), "9/3|0|100");
    }

    #[test]
    fn unavailable_numbers_keep_the_styled_fallback_despite_numeric_precision() {
        let console = console();
        let style = Style::new().italic().link("https://example.test/help");
        let column = TextColumn::new("{task.speed:>9.1f}|{task.elapsed:.0f}|{task.time_remaining:08.2f}|{task.fields[missing]}")
            .unwrap().missing(Text::styled("unknown", style.clone()));
        let mut task = snapshot();
        task.speed = None;
        task.elapsed = None;
        task.time_remaining = None;
        let text = column.render_text(&task, &console);
        assert_eq!(text.plain(), "  unknown|unknown| unknown|unknown");
        assert_eq!(style_at(&text, 2), style);
        for speed in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            task.speed = Some(speed);
            assert_eq!(column.render_text(&task, &console).plain(), text.plain());
        }
    }

    #[test]
    fn values_remain_literal_and_keep_styles_links_metadata_and_unicode_offsets() {
        let console = console();
        let mut task = snapshot();
        let style = Style::parse("not bold italic cyan link https://example.test/file").unwrap();
        let mut style = style;
        style.link_id = Some("original-id".into());
        style.meta = Some(b"task source metadata".to_vec());
        task.description = Text::styled("界[red]{task.id}\\\u{e000}", style.clone());
        task.description.stylize(0, 1, Style::new().underline());
        task.fields.insert(
            "disk:used".into(),
            Text::styled("[bold]data[/]", Style::new().dim()),
        );
        let column = TextColumn::with_markup(
            "前[bold yellow]{task.description}[/]|{task.fields[disk:used]}|",
        )
        .unwrap();
        let text = column.render_text(&task, &console);
        assert_eq!(text.plain(), "前界[red]{task.id}\\\u{e000}|[bold]data[/]|");
        let expected = Style::parse("bold yellow")
            .unwrap()
            .combine(&style)
            .combine(&Style::new().underline());
        assert_eq!(style_at(&text, 1), expected);
        assert!(!style_at(&text, 1).attributes.contains(Attributes::BOLD));
        assert_eq!(
            task.description.plain(),
            "界[red]{task.id}\\\u{e000}",
            "rendering must not mutate snapshots"
        );
        assert_eq!(task.description.style(), &style);
    }

    #[test]
    fn markup_uses_current_console_theme_while_plain_templates_stay_literal() {
        let console = console();
        let task = snapshot();
        let column =
            TextColumn::with_markup("[progress.description]{task.description}[/]").unwrap();
        let before = column.render_text(&task, &console);
        let theme =
            Theme::from_style_definitions([("progress.description", "bold magenta")], false)
                .unwrap();
        let guard = console.use_theme(theme, true);
        let during = column.render_text(&task, &console);
        assert_eq!(style_at(&during, 0), Style::parse("bold magenta").unwrap());
        drop(guard);
        let after = column.render_text(&task, &console);
        assert_eq!(after.plain(), before.plain());
        assert_eq!(after.spans(), before.spans());
        let plain = TextColumn::new("[/] [bold]{task.description} {{raw}}")
            .unwrap()
            .render_text(&task, &console);
        assert_eq!(plain.plain(), "[/] [bold]Build {raw}");
        assert_eq!(plain.spans(), []);
    }

    #[test]
    fn returned_template_text_rethemes_layers_and_keeps_value_precedence() {
        let palettes = [
            [
                ("outer", "bold red"),
                ("inner", "underline yellow"),
                ("field", "green"),
            ],
            [
                ("outer", "underline blue"),
                ("inner", "bold cyan"),
                ("field", "yellow"),
            ],
        ];
        let preparing_console = Console::builder()
            .theme(Theme::from_style_definitions(palettes[0], false).unwrap())
            .file(Box::new(io::sink()))
            .build();
        let mut task = snapshot();
        let value_style = Style::parse("not bold italic link https://example.test/value").unwrap();
        let value_overlay = Style::parse("not bold magenta").unwrap();
        task.description = Text::from_markup("[field]界x[/]").unwrap();
        task.description.set_style(value_style.clone());
        task.description.stylize(1, 2, value_overlay.clone());
        let column = TextColumn::with_markup(
            "[outer link=https://example.test/template]P \
             [inner]{task.description}[/] {task.completed}[/]",
        )
        .unwrap()
        .style(Style::new().dim());
        let prepared = column.render_text(&task, &preparing_console);
        let original = prepared.clone();
        assert_eq!(prepared.plain(), "P 界x 10");
        assert_eq!(
            style_at(&prepared, 0),
            Style::parse("dim bold red link https://example.test/template").unwrap(),
        );

        for palette in palettes {
            let console = Console::builder()
                .theme(Theme::from_style_definitions(palette, false).unwrap())
                .file(Box::new(io::sink()))
                .build();
            let characters = resolved_characters(&prepared, &console);
            assert_eq!(
                characters
                    .iter()
                    .map(|(character, _)| *character)
                    .collect::<String>(),
                "P 界x 10",
            );
            let outer = Style::new()
                .dim()
                .combine(&console.get_style("outer"))
                .link("https://example.test/template");
            let field = outer
                .combine(&console.get_style("inner"))
                .combine(&value_style)
                .combine(&console.get_style("field"));
            assert_eq!(characters[0].1, outer);
            assert_eq!(characters[5].1, outer);
            assert_eq!(characters[2].1, field);
            assert_eq!(characters[3].1, field.combine(&value_overlay));
        }
        assert_eq!(prepared, original);
    }

    #[test]
    fn returned_template_text_preserves_formatted_padding_precision_and_missing_styles() {
        let palettes = [
            [("outer", "red"), ("missing", "bold green")],
            [("outer", "blue"), ("missing", "underline cyan")],
        ];
        let preparing_console = Console::builder()
            .theme(Theme::from_style_definitions(palettes[0], false).unwrap())
            .file(Box::new(io::sink()))
            .build();
        let mut task = snapshot();
        let value_style = Style::new().bold().link("https://example.test/wide");
        task.description = Text::styled("界e\u{301}x", value_style.clone());
        let column = TextColumn::with_markup(
            "[outer]|{task.description:>6.3s}|{task.description:^5.1s}|\
             {task.fields[absent]:^5s}|[/]",
        )
        .unwrap()
        .missing(Text::from_markup("[missing]é[/]").unwrap())
        .justify(JustifyMethod::Right);
        let prepared = column.render_text(&task, &preparing_console);
        assert_eq!(prepared.plain(), "|   界e\u{301}|     |  é  |");
        assert_eq!(prepared.cell_len(), 20);
        assert_eq!(prepared.justify, JustifyMethod::Right);

        for palette in palettes {
            let console = Console::builder()
                .theme(Theme::from_style_definitions(palette, false).unwrap())
                .file(Box::new(io::sink()))
                .build();
            let characters = resolved_characters(&prepared, &console);
            let outer = console.get_style("outer");
            let value = outer.combine(&value_style);
            for position in [1, 4, 5, 6, 8, 12] {
                assert_eq!(characters[position].1, value);
            }
            for position in [0, 7, 13, 14, 15, 17, 18, 19] {
                assert_eq!(characters[position].1, outer);
            }
            assert_eq!(
                characters[16].1,
                outer.combine(&console.get_style("missing")),
            );
        }
    }

    #[test]
    fn cell_padding_and_precision_preserve_cjk_combining_marks_and_span_positions() {
        let console = console();
        let mut task = snapshot();
        task.description = Text::styled(
            "界e\u{301}x",
            Style::new().bold().link("https://example.test/wide"),
        );
        let text = TextColumn::new("|{task.description:>6.3s}|{task.description:^5.1s}|")
            .unwrap()
            .render_text(&task, &console);
        assert_eq!(text.plain(), "|   界e\u{301}|     |");
        assert_eq!(text.cell_len(), 14);
        assert!(style_at(&text, 4).attributes.contains(Attributes::BOLD));
        assert_eq!(
            style_at(&text, 5).link.as_deref(),
            Some("https://example.test/wide")
        );
    }

    #[test]
    fn adjacent_repeated_empty_fields_and_marker_collisions_are_unambiguous() {
        let console = console();
        let mut task = snapshot();
        task.fields.insert("empty".into(), Text::new(""));
        task.fields.insert("界 key".into(), Text::new("X\u{e001}"));
        let template =
            "\u{e000}[bold]{task.fields[empty]}{task.fields[界 key]}{task.fields[界 key]}[/]!";
        let text = TextColumn::with_markup(template)
            .unwrap()
            .render_text(&task, &console);
        assert_eq!(text.plain(), "\u{e000}X\u{e001}X\u{e001}!");
        assert!(style_at(&text, 1).attributes.contains(Attributes::BOLD));
        assert!(!style_at(&text, 5).attributes.contains(Attributes::BOLD));
        assert_eq!(
            TextColumn::new("")
                .unwrap()
                .render_text(&task, &console)
                .plain(),
            ""
        );
    }

    #[test]
    fn rejects_malformed_templates_before_any_progress_task_is_rendered() {
        for template in [
            "{",
            "}",
            "{}",
            "{description}",
            "{task.unknown}",
            "{task.description!r}",
            "{task.fields[]}",
            "{task.fields[unfinished}",
            "{task.fields[a[b]}",
            "{task.fields[name]tail}",
            "{task.fields[name]:.2f}",
            "{task.id:.2d}",
            "{task.description:d}",
            "{task.percentage:d}",
            "{task.completed:f}",
            "{task.speed:5000.2f}",
            "{task.speed:.65f}",
            "{task.speed:.f}",
            "{task.speed:>{task.total}}",
            "{task.speed:+f}",
            "{task.speed:<08.2f}",
            "{task.speed:999999999999999999999999999999f}",
            "{task.speed:.99999999999999999999f}",
        ] {
            assert!(TextColumn::new(template).is_err(), "accepted {template:?}");
        }
        assert!(matches!(
            TextColumn::with_markup("[link={task.fields[url]}]link[/]"),
            Err(TextColumnError::FieldInMarkup)
        ));
        assert!(matches!(
            TextColumn::with_markup("[/]{task.description}"),
            Err(TextColumnError::Markup(_))
        ));
        let error = TextColumn::new("界{nope}").unwrap_err();
        assert!(matches!(
            error,
            TextColumnError::InvalidTemplate { offset: 3, .. }
        ));
        assert!(error.to_string().contains("byte 3"));
    }

    #[test]
    fn highlighter_and_column_style_apply_to_the_assembled_cell() {
        let console = Console::builder()
            .theme(Theme::from_style_definitions([("repr.number", "red")], false).unwrap())
            .build();
        let column = TextColumn::new("{task.completed}")
            .unwrap()
            .style(Style::new().italic())
            .justify(JustifyMethod::Right)
            .highlighter(crate::highlighter::ReprHighlighter::default());
        let text = column.render_text(&snapshot(), &console);
        assert_eq!(text.plain(), "10");
        assert_eq!(text.justify, JustifyMethod::Right);
        assert_eq!(style_at(&text, 0), Style::parse("italic red").unwrap());
        let TableEntry::Text(standalone) = column.render(&snapshot()) else {
            panic!("expected text")
        };
        assert_eq!(standalone.content.plain(), "10");
        assert_eq!(standalone.content.style(), &Style::new().italic());
        // The default repr.number style explicitly clears italic; an optional
        // highlighter must retain that override above the column's base style.
        assert_eq!(
            style_at(&standalone.content, 0),
            Style::parse("bold not italic cyan").unwrap(),
        );
    }

    #[test]
    fn declarative_columns_compose_with_progress_updates_widths_and_final_pipe_output() {
        #[derive(Clone)]
        struct Output(Arc<Mutex<Vec<u8>>>);
        impl Write for Output {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().write(bytes)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let output = Output(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(false)
            .width(40)
            .file(Box::new(output.clone()))
            .build()
            .shared();
        let progress = Progress::new(Arc::clone(&console)).with_columns(vec![
            Arc::new(TextColumn::new("{task.description}: {task.completed}/{task.total}").unwrap()),
            Arc::new(TextColumn::new("{task.fields[file]}").unwrap()),
        ]);
        let first = progress.add_task("Compile", Some(10));
        let second = progress.add_task("Link", None);
        progress
            .set_field(first, "file", Text::styled("界.rs", Style::new().italic()))
            .unwrap();
        progress.set_field(second, "file", "[raw].o").unwrap();
        progress.start().unwrap();
        progress.advance(first, 10).unwrap();
        progress.update(second, 2).unwrap();
        for width in [0, 1, 7, 20, 40] {
            let rendered =
                Renderable::render(&progress, &console, &console.options().update_width(width));
            let plain: String = rendered
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert!(
                plain
                    .lines()
                    .all(|line| crate::cells::cell_len(line) <= width),
                "{width}: {plain:?}"
            );
        }
        progress.stop().unwrap();
        let bytes = output.0.lock().unwrap();
        let plain = std::str::from_utf8(&bytes).unwrap();
        assert!(plain.contains("Compile: 10/10"), "{plain:?}");
        assert!(plain.contains("Link: 2/?"), "{plain:?}");
        assert!(plain.contains("[raw].o"), "{plain:?}");
        assert!(
            !plain.contains('\u{1b}'),
            "pipe output should have no terminal controls"
        );
        assert_eq!(plain.matches("Compile").count(), 1);
    }
}
