//! Columns rendered from consistent progress task snapshots.

use super::{
    BarStyle, DownloadColumn, FileSizeColumn, ProgressBar, Spinner, TaskSnapshot,
    TotalFileSizeColumn, TransferSpeedColumn, progress_style,
};
use crate::console::{Console, ConsoleOptions};
use crate::renderables::{Column, Renderable, TableEntry};
use crate::segment::Segment;
use crate::style::Style;
use crate::text::{JustifyMethod, OverflowMethod, Text};
use std::time::Duration;

/// A configurable column in a [`super::Progress`] display.
///
/// Each refresh calls columns with a consistent snapshot, without holding the
/// task mutex. Return text for natural width measurement or a
/// [`TableEntry::renderable`] for content that needs the allocated width and
/// active console. All visible tasks share the same table column widths.
/// Rendering should be free of side effects: a display may refresh repeatedly
/// without any task updates. A closure `Fn(&TaskSnapshot) -> Text` can also be a
/// column. Plain strings and task fields never implicitly parse markup.
/// Lifecycle calls from a column publish their requested state without waiting
/// for the current render. The active operation applies the latest start/stop
/// request before returning; redundant refresh requests coalesce.
///
/// ```rust
/// use std::sync::Arc;
/// use rich_rust::{Console, prelude::*};
/// use rich_rust::renderables::progress::{
///     BarColumn, DescriptionColumn, ProgressColumn, TaskFieldColumn,
/// };
///
/// let progress = Progress::new(Console::new().shared()).with_columns(vec![
///     Arc::new(DescriptionColumn),
///     Arc::new(BarColumn::new()),
///     Arc::new(TaskFieldColumn::new("filename")),
///     Arc::new(|task: &TaskSnapshot| Text::new(format!("{} items", task.completed))),
/// ]);
/// let task = progress.add_task("Uploading", Some(100));
/// progress.set_field(task, "filename", "archive.tar")?;
/// progress.advance(task, 25)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub trait ProgressColumn: Send + Sync {
    /// Render one task cell from an immutable snapshot. The returned cell may
    /// borrow a reusable renderable stored in this column.
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'_>;

    /// Render using the Console that owns the current output, including its
    /// active theme. Built-in columns resolve their semantic defaults here.
    /// Custom columns retain their existing callback unless they override this
    /// hook. Like [`Self::render`], this runs without holding the task mutex.
    fn render_with_console(&self, task: &TaskSnapshot, _console: &Console) -> TableEntry<'_> {
        self.render(task)
    }

    /// Configure this column's width, ratio, style, alignment, and overflow.
    fn table_column(&self) -> Column {
        Column::default()
            .no_wrap()
            .overflow(OverflowMethod::Ellipsis)
    }

    /// Override table layout without implementing a new column type.
    #[must_use]
    fn with_table_column(self, column: Column) -> ConfiguredColumn<Self>
    where
        Self: Sized,
    {
        ConfiguredColumn {
            inner: self,
            column,
        }
    }
}

impl<F> ProgressColumn for F
where
    F: Fn(&TaskSnapshot) -> Text + Send + Sync,
{
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        self(task).into()
    }
}

/// A progress column with an explicit table layout configuration.
#[derive(Debug, Clone)]
pub struct ConfiguredColumn<C> {
    inner: C,
    column: Column,
}

impl<C: ProgressColumn> ProgressColumn for ConfiguredColumn<C> {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'_> {
        self.inner.render(task)
    }

    fn render_with_console(&self, task: &TaskSnapshot, console: &Console) -> TableEntry<'_> {
        self.inner.render_with_console(task, console)
    }

    fn table_column(&self) -> Column {
        self.column.clone()
    }
}

/// The task's plain or styled description.
#[derive(Debug, Clone, Copy, Default)]
pub struct DescriptionColumn;

fn themed_cell<'a>(mut entry: TableEntry<'a>, console: &Console, name: &str) -> TableEntry<'a> {
    if let TableEntry::Text(cell) = &mut entry {
        cell.content.set_style(
            progress_style(None, Some(console), name, "none").combine(cell.content.style()),
        );
    }
    entry
}

impl ProgressColumn for DescriptionColumn {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        task.description.clone().into()
    }

    fn render_with_console(&self, task: &TaskSnapshot, console: &Console) -> TableEntry<'_> {
        themed_cell(self.render(task), console, "progress.description")
    }
}

/// A task percentage, or `--%` when the total is unknown.
#[derive(Debug, Clone, Copy, Default)]
pub struct TaskProgressColumn;

impl ProgressColumn for TaskProgressColumn {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        task.total
            .map_or_else(
                || "--%".to_string(),
                |_| format!("{:3.0}%", task.percentage()),
            )
            .into()
    }

    fn render_with_console(&self, task: &TaskSnapshot, console: &Console) -> TableEntry<'_> {
        themed_cell(self.render(task), console, "progress.percentage")
    }

    fn table_column(&self) -> Column {
        Column::default()
            .width(4)
            .no_wrap()
            .justify(JustifyMethod::Right)
    }
}

/// Completed and total work as `completed/total`, or `completed/?`.
#[derive(Debug, Clone, Copy, Default)]
pub struct MofNCompleteColumn;

impl ProgressColumn for MofNCompleteColumn {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        let total = task
            .total
            .map_or_else(|| "?".to_string(), |total| total.to_string());
        format!("{}/{total}", task.completed).into()
    }

    fn table_column(&self) -> Column {
        Column::default().no_wrap().justify(JustifyMethod::Right)
    }
}

/// An application-supplied task field, retaining its styles and hyperlinks.
#[derive(Debug, Clone)]
pub struct TaskFieldColumn {
    name: String,
    fallback: Text,
}

impl TaskFieldColumn {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            fallback: Text::new(""),
        }
    }

    /// Content to show when the task has no value for this field.
    #[must_use]
    pub fn fallback(mut self, value: impl Into<Text>) -> Self {
        self.fallback = value.into();
        self
    }
}

impl ProgressColumn for TaskFieldColumn {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        task.fields
            .get(&self.name)
            .unwrap_or(&self.fallback)
            .clone()
            .into()
    }
}

/// A progress bar that uses the width allocated by the enclosing table.
/// Unknown totals show a moving pulse across the same column. Its position uses
/// the task's active clock, so paused tasks retain their last frame.
#[derive(Debug, Clone)]
pub struct BarColumn {
    bar: ProgressBar,
}

impl Default for BarColumn {
    fn default() -> Self {
        Self::new()
    }
}

impl BarColumn {
    #[must_use]
    pub fn new() -> Self {
        Self {
            bar: ProgressBar::new()
                .show_brackets(false)
                .show_percentage(false),
        }
    }

    #[must_use]
    pub fn bar_style(mut self, style: BarStyle) -> Self {
        self.bar = self.bar.bar_style(style);
        self
    }

    #[must_use]
    pub fn completed_style(mut self, style: Style) -> Self {
        self.bar = self.bar.completed_style(style);
        self
    }

    #[must_use]
    pub fn remaining_style(mut self, style: Style) -> Self {
        self.bar = self.bar.remaining_style(style);
        self
    }

    /// Style of the moving pulse and the leading edge of determinate progress.
    #[must_use]
    pub fn pulse_style(mut self, style: Style) -> Self {
        self.bar = self.bar.pulse_style(style);
        self
    }
}

struct TaskBar {
    bar: ProgressBar,
    pulse_time: Option<Duration>,
}

impl Renderable for TaskBar {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let width = options.max_width;
        let Some(elapsed) = self.pulse_time else {
            return self
                .bar
                .clone()
                .width(width)
                .render_with_theme(width, Some(console));
        };
        if width == 0 {
            return Vec::new();
        }

        // Keep the pulse visible at both ends, including in a one-cell pane.
        let pulse_width = width.div_ceil(4);
        let travel = width - pulse_width;
        let offset = if travel == 0 {
            0
        } else {
            let period = 2 * travel as u128;
            let tick = elapsed.as_millis() / 80 % period;
            usize::try_from(tick.min(period - tick)).expect("pulse offset fits its column")
        };
        let bar_style = self.bar.bar_style;
        let remaining_style = progress_style(
            self.bar.remaining_style.as_ref(),
            Some(console),
            "bar.back",
            "bright_black",
        );
        let pulse_style = progress_style(
            self.bar.pulse_style.as_ref(),
            Some(console),
            "bar.pulse",
            "cyan",
        );
        let mut segments = Vec::with_capacity(4);
        for (length, glyph, style) in [
            (offset, bar_style.remaining_char(), &remaining_style),
            (pulse_width, bar_style.pulse_char(), &pulse_style),
            (
                travel - offset,
                bar_style.remaining_char(),
                &remaining_style,
            ),
        ] {
            if length > 0 {
                segments.push(Segment::new(glyph.repeat(length), Some(style.clone())));
            }
        }
        segments.push(Segment::line());
        segments
    }
}

impl ProgressColumn for BarColumn {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        let mut bar = self.bar.clone();
        task.configure_bar(&mut bar);
        TableEntry::renderable(TaskBar {
            bar,
            pulse_time: task
                .total
                .is_none()
                .then(|| task.elapsed.unwrap_or_default()),
        })
    }

    fn table_column(&self) -> Column {
        Column::default().min_width(0).ratio(1).no_wrap()
    }
}

/// A spinner animated from elapsed task time. Pausing freezes its frame.
#[derive(Debug, Clone)]
pub struct SpinnerColumn {
    spinner: Spinner,
    finished_text: Text,
}

impl Default for SpinnerColumn {
    fn default() -> Self {
        Self::new(Spinner::dots())
    }
}

impl SpinnerColumn {
    #[must_use]
    pub fn new(spinner: Spinner) -> Self {
        Self {
            spinner,
            finished_text: Text::new("✓"),
        }
    }

    #[must_use]
    pub fn finished_text(mut self, text: impl Into<Text>) -> Self {
        self.finished_text = text.into();
        self
    }

    fn render_task_cell(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        if task.finished {
            return self.finished_text.clone().into();
        }
        let frame = self.spinner.render_at(task.elapsed.unwrap_or_default());
        Text::styled(frame.text.as_ref(), frame.style.unwrap_or_default()).into()
    }
}

impl ProgressColumn for SpinnerColumn {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        self.render_task_cell(task)
    }

    fn render_with_console(&self, task: &TaskSnapshot, console: &Console) -> TableEntry<'static> {
        if task.finished {
            return themed_cell(
                self.finished_text.clone().into(),
                console,
                "progress.spinner",
            );
        }
        let mut column = self.clone();
        column.spinner.style = Some(progress_style(
            self.spinner.style.as_ref(),
            Some(console),
            "progress.spinner",
            "none",
        ));
        column.render_task_cell(task)
    }
}

/// Active elapsed time. Pauses and completion follow the task's snapshot clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct TimeElapsedColumn;

impl ProgressColumn for TimeElapsedColumn {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        task.elapsed
            .map_or_else(|| "--".to_string(), ProgressBar::format_duration)
            .into()
    }

    fn render_with_console(&self, task: &TaskSnapshot, console: &Console) -> TableEntry<'_> {
        themed_cell(self.render(task), console, "progress.elapsed")
    }
}

/// Estimated time remaining, rounded up to the next second, or `--`.
#[derive(Debug, Clone, Copy, Default)]
pub struct TimeRemainingColumn;

impl ProgressColumn for TimeRemainingColumn {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        task.time_remaining
            .map_or_else(
                || "--".to_string(),
                |remaining| {
                    let seconds = remaining
                        .as_secs()
                        .saturating_add(u64::from(remaining.subsec_nanos() > 0));
                    ProgressBar::format_duration(Duration::from_secs(seconds))
                },
            )
            .into()
    }

    fn render_with_console(&self, task: &TaskSnapshot, console: &Console) -> TableEntry<'_> {
        themed_cell(self.render(task), console, "progress.remaining")
    }
}

fn as_text(segments: Vec<Segment<'static>>) -> TableEntry<'static> {
    let mut text = Text::new("");
    for segment in segments {
        text.append_styled(&segment.text, segment.style.unwrap_or_default());
    }
    text.into()
}

impl ProgressColumn for FileSizeColumn {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        let mut column = self.clone();
        column.set_size(task.completed);
        as_text(column.render())
    }

    fn render_with_console(&self, task: &TaskSnapshot, console: &Console) -> TableEntry<'static> {
        let mut column = self.clone();
        column.set_size(task.completed);
        column.style = Some(progress_style(
            self.style.as_ref(),
            Some(console),
            "progress.filesize",
            "green",
        ));
        as_text(column.render())
    }
}

impl TotalFileSizeColumn {
    fn render_task_cell(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        let Some(total) = task.total else {
            return Text::styled(
                "?",
                progress_style(
                    self.inner.style.as_ref(),
                    None,
                    "progress.filesize.total",
                    "green",
                ),
            )
            .into();
        };
        let mut column = self.clone();
        column.inner.set_size(total);
        as_text(column.render())
    }
}

impl ProgressColumn for TotalFileSizeColumn {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        self.render_task_cell(task)
    }

    fn render_with_console(&self, task: &TaskSnapshot, console: &Console) -> TableEntry<'static> {
        let mut column = self.clone();
        column.inner.style = Some(progress_style(
            self.inner.style.as_ref(),
            Some(console),
            "progress.filesize.total",
            "green",
        ));
        column.render_task_cell(task)
    }
}

impl ProgressColumn for DownloadColumn {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        let mut column = self.clone();
        column.set_current(task.completed);
        as_text(column.render_with_total(task.total))
    }

    fn render_with_console(&self, task: &TaskSnapshot, console: &Console) -> TableEntry<'static> {
        let mut column = self.clone();
        column.set_current(task.completed);
        let theme = progress_style(None, Some(console), "progress.download", "green");
        column.current_style = Some(self.current_style.clone().unwrap_or_else(|| theme.clone()));
        column.total_style = Some(self.total_style.clone().unwrap_or_else(|| theme.clone()));
        column.separator_style = theme.combine(&self.separator_style);
        as_text(column.render_with_total(task.total))
    }
}

impl TransferSpeedColumn {
    fn render_task_cell(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        let Some(speed) = task.speed else {
            return Text::styled(
                "?",
                progress_style(self.style.as_ref(), None, "progress.data.speed", "red"),
            )
            .into();
        };
        let mut column = self.clone();
        column.set_speed(speed);
        as_text(column.render())
    }
}

impl ProgressColumn for TransferSpeedColumn {
    fn render(&self, task: &TaskSnapshot) -> TableEntry<'static> {
        self.render_task_cell(task)
    }

    fn render_with_console(&self, task: &TaskSnapshot, console: &Console) -> TableEntry<'static> {
        let mut column = self.clone();
        column.style = Some(progress_style(
            self.style.as_ref(),
            Some(console),
            "progress.data.speed",
            "red",
        ));
        column.render_task_cell(task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::cell_len;
    use crate::renderables::progress::{
        Progress, ProgressError, ProgressTask, TaskId, TaskOptions,
    };
    use crate::style::Attributes;
    use crate::theme::Theme;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    fn plain(segments: &[Segment<'_>]) -> String {
        segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect()
    }

    fn text_cell(column: &dyn ProgressColumn, task: &TaskSnapshot) -> Text {
        let TableEntry::Text(cell) = column.render(task) else {
            panic!("expected a measured text cell");
        };
        cell.content
    }

    fn themed_text_cell(
        column: &dyn ProgressColumn,
        task: &TaskSnapshot,
        console: &Console,
    ) -> Text {
        let TableEntry::Text(cell) = column.render_with_console(task, console) else {
            panic!("expected a measured text cell");
        };
        cell.content
    }

    #[test]
    fn configured_column_can_borrow_its_renderable_across_task_rows() {
        struct Badge(Text);
        impl ProgressColumn for Badge {
            fn render(&self, _task: &TaskSnapshot) -> TableEntry<'_> {
                TableEntry::measurable(&self.0)
            }
        }

        let style = Style::parse("italic cyan link https://example.com/build").unwrap();
        let console = Console::builder().width(18).build().shared();
        let progress = Progress::new(Arc::clone(&console)).with_columns(vec![
            Arc::new(
                Badge(Text::styled("CI", style.clone()))
                    .with_table_column(Column::default().width(2)),
            ),
            Arc::new(DescriptionColumn),
        ]);
        progress.add_task("compile", Some(10));
        progress.add_task("test", Some(20));

        for width in [12, 18, 12] {
            let output =
                Renderable::render(&progress, &console, &console.options().update_width(width));
            let badges: Vec<_> = output
                .iter()
                .filter(|segment| segment.text == "CI")
                .collect();
            assert_eq!(badges.len(), 2);
            assert!(
                badges
                    .iter()
                    .all(|segment| segment.style.as_ref() == Some(&style))
            );
            assert!(plain(&output).contains("compile"));
            assert!(plain(&output).contains("test"));
        }
    }

    #[test]
    fn builtins_resolve_semantic_styles_for_known_and_unknown_values() {
        let console = Console::builder()
            .theme(
                Theme::from_style_definitions(
                    [
                        ("progress.description", "bold cyan"),
                        ("progress.percentage", "underline red"),
                        ("progress.elapsed", "italic blue"),
                        ("progress.remaining", "dim green"),
                        ("progress.spinner", "bold yellow"),
                        ("progress.filesize", "underline magenta"),
                        ("progress.filesize.total", "italic white"),
                        ("progress.download", "blue on yellow"),
                        ("progress.data.speed", "red on white"),
                    ],
                    true,
                )
                .unwrap(),
            )
            .build();
        let now = Instant::now();
        let mut task = ProgressTask::new(
            TaskId(0),
            Text::new("work"),
            TaskOptions {
                total: Some(10_000),
                ..TaskOptions::default()
            },
            now,
        );
        task.set_completed(2_000, now + Duration::from_secs(2));
        let known = task.snapshot_at(now + Duration::from_secs(2));
        let mut unknown = known.clone();
        unknown.total = None;
        unknown.elapsed = None;
        unknown.speed = None;
        unknown.time_remaining = None;
        let columns: Vec<(Box<dyn ProgressColumn>, &str)> = vec![
            (Box::new(DescriptionColumn), "progress.description"),
            (Box::new(TaskProgressColumn), "progress.percentage"),
            (Box::new(TimeElapsedColumn), "progress.elapsed"),
            (Box::new(TimeRemainingColumn), "progress.remaining"),
            (Box::new(SpinnerColumn::default()), "progress.spinner"),
            (Box::new(FileSizeColumn::default()), "progress.filesize"),
            (
                Box::new(TotalFileSizeColumn::default()),
                "progress.filesize.total",
            ),
            (Box::new(DownloadColumn::default()), "progress.download"),
            (
                Box::new(TransferSpeedColumn::default()),
                "progress.data.speed",
            ),
        ];
        for (column, role) in columns {
            for snapshot in [&known, &unknown] {
                let text = themed_text_cell(column.as_ref(), snapshot, &console);
                assert!(!text.is_empty());
                for segment in text.render("") {
                    assert_eq!(
                        segment.style,
                        Some(console.get_style(role)),
                        "{role}: {segment:?}"
                    );
                }
                assert_eq!(text.plain(), text_cell(column.as_ref(), snapshot).plain());
            }
        }
        assert_eq!(
            FileSizeColumn::default().render()[0].style,
            Some(Style::parse("green").unwrap())
        );
        assert_eq!(
            TransferSpeedColumn::default().render()[0].style,
            Some(Style::parse("red").unwrap())
        );
        assert_eq!(Spinner::dots().render().style, Some(Style::new()));
    }

    #[test]
    fn explicit_column_styles_replace_semantic_defaults_including_empty_styles() {
        let console = Console::builder()
            .theme(
                Theme::from_style_definitions(
                    [
                        ("progress.spinner", "bold red"),
                        ("progress.filesize", "bold red"),
                        ("progress.filesize.total", "bold red"),
                        ("progress.download", "bold red"),
                        ("progress.data.speed", "bold red"),
                    ],
                    true,
                )
                .unwrap(),
            )
            .build();
        let now = Instant::now();
        let task = ProgressTask::new(
            TaskId(0),
            Text::new("work"),
            TaskOptions {
                total: Some(10),
                completed: 4,
                ..TaskOptions::default()
            },
            now,
        )
        .snapshot_at(now);
        let explicit = Style::parse("not bold blue link https://example.org/transfer").unwrap();
        for style in [Style::new(), explicit.clone()] {
            let columns: Vec<Box<dyn ProgressColumn>> = vec![
                Box::new(FileSizeColumn::default().style(style.clone())),
                Box::new(TotalFileSizeColumn::default().style(style.clone())),
                Box::new(TransferSpeedColumn::default().style(style.clone())),
                Box::new(SpinnerColumn::new(Spinner::simple().style(style.clone()))),
            ];
            for column in columns {
                let text = themed_text_cell(column.as_ref(), &task, &console);
                assert!(
                    text.render("")
                        .iter()
                        .all(|segment| segment.style.as_ref() == Some(&style))
                );
            }
        }
        let download = DownloadColumn::default()
            .current_style(Style::new())
            .total_style(explicit.clone());
        let text = themed_text_cell(&download, &task, &console);
        let runs = text.render("");
        assert_eq!(runs[0].text, "4");
        assert_eq!(runs[0].style, Some(Style::new()));
        assert_eq!(runs[1].text, "/");
        assert_eq!(runs[1].style, Some(console.get_style("progress.download")));
        assert_eq!(runs[2].text, "10 bytes");
        assert_eq!(runs[2].style, Some(explicit.clone()));
        let mut finished = task;
        finished.finished = true;
        let marker = SpinnerColumn::default().finished_text(Text::styled("done", explicit.clone()));
        let text = themed_text_cell(&marker, &finished, &console);
        assert_eq!(text.plain(), "done");
        assert_eq!(text.render("")[0].style, Some(explicit));
    }

    #[test]
    fn configured_columns_follow_scoped_themes_and_call_custom_hooks_unlocked() {
        struct ConsoleColumn {
            state: Arc<Mutex<super::super::ProgressState>>,
        }
        impl ProgressColumn for ConsoleColumn {
            fn render(&self, _: &TaskSnapshot) -> TableEntry<'static> {
                Text::new("standalone").into()
            }
            fn render_with_console(
                &self,
                task: &TaskSnapshot,
                console: &Console,
            ) -> TableEntry<'static> {
                let state = self
                    .state
                    .try_lock()
                    .expect("column callbacks must not hold the task mutex");
                assert_eq!(state.tasks[&task.id].completed, task.completed);
                Text::styled("aware", console.get_style("progress.description")).into()
            }
        }
        let owner = Console::builder().force_terminal(false).build().shared();
        let progress = Progress::new(owner);
        let mut label = Text::styled("job", Style::new().italic().link("https://example.org/job"));
        label.stylize(0, 1, Style::parse("not bold yellow").unwrap());
        let id = progress.add_task(label.clone(), Some(10));
        progress.update(id, 4).unwrap();
        progress.set_columns(vec![
            Arc::new(DescriptionColumn.with_table_column(Column::default().width(4))),
            Arc::new(TaskProgressColumn.with_table_column(Column::default().width(4))),
            Arc::new(
                ConsoleColumn {
                    state: Arc::clone(&progress.inner.state),
                }
                .with_table_column(Column::default().width(5)),
            ),
            Arc::new(|_: &TaskSnapshot| Text::styled("legacy", Style::new().underline())),
        ]);
        let console = Console::builder()
            .width(35)
            .theme(
                Theme::from_style_definitions(
                    [
                        ("progress.description", "bold red"),
                        ("progress.percentage", "blue"),
                    ],
                    true,
                )
                .unwrap(),
            )
            .build();
        let verify = |description: &str, percentage: &str| {
            let segments = Renderable::render(&progress, &console, &console.options());
            assert!(plain(&segments).contains("aware"));
            assert!(
                segments
                    .iter()
                    .any(|segment| segment.text.contains("legacy")
                        && segment.style == Some(Style::new().underline()))
            );
            assert!(segments.iter().any(|segment| {
                segment.text == "j"
                    && segment.style
                        == Some(
                            Style::parse("not bold italic yellow link https://example.org/job")
                                .unwrap(),
                        )
            }));
            assert!(segments.iter().any(|segment| segment.text == "ob"
                && segment.style == Some(Style::parse(description).unwrap())));
            assert!(segments.iter().any(|segment| segment.text.contains('%')
                && segment.style == Some(Style::parse(percentage).unwrap())));
        };
        verify("bold italic red link https://example.org/job", "blue");
        {
            let _guard = console.use_theme(
                Theme::from_style_definitions(
                    [
                        ("progress.description", "bold green"),
                        ("progress.percentage", "magenta"),
                    ],
                    true,
                )
                .unwrap(),
                true,
            );
            verify("bold italic green link https://example.org/job", "magenta");
        }
        verify("bold italic red link https://example.org/job", "blue");
        assert_eq!(progress.task(id).unwrap().description, label);
    }

    #[test]
    fn task_bar_themes_preserve_pulses_and_distinguish_integer_completion() {
        let console = Console::builder()
            .width(8)
            .theme(
                Theme::from_style_definitions(
                    [
                        ("bar.complete", "red"),
                        ("bar.finished", "green"),
                        ("bar.pulse", "yellow"),
                        ("bar.back", "blue"),
                    ],
                    true,
                )
                .unwrap(),
            )
            .build();
        let now = Instant::now();
        let mut task = ProgressTask::new(
            TaskId(0),
            Text::new("work"),
            TaskOptions {
                total: Some(u64::MAX),
                completed: u64::MAX - 1,
                ..TaskOptions::default()
            },
            now,
        );
        let column = BarColumn::new().bar_style(BarStyle::Ascii);
        let render = |column: &BarColumn, task: &TaskSnapshot| {
            let TableEntry::Renderable(child) = column.render_with_console(task, &console) else {
                panic!("bar must remain responsive");
            };
            child
                .render(&console, &console.options())
                .into_iter()
                .map(Segment::into_owned)
                .collect::<Vec<_>>()
        };
        let incomplete = render(&column, &task.snapshot_at(now));
        assert_eq!(plain(&incomplete), "#######>\n");
        assert_eq!(incomplete[0].style, Some(console.get_style("bar.complete")));
        assert_eq!(incomplete[1].style, Some(console.get_style("bar.pulse")));
        task.set_completed(u64::MAX, now + Duration::from_secs(1));
        let finished = render(&column, &task.snapshot_at(now + Duration::from_secs(1)));
        assert_eq!(plain(&finished), "########\n");
        assert_eq!(finished[0].style, Some(console.get_style("bar.finished")));
        task.set_counts(None, 0, now + Duration::from_secs(1));
        let unknown = task.snapshot_at(now + Duration::from_secs(1));
        let pulse = render(&column, &unknown);
        assert!(pulse.iter().any(|segment| segment.text.contains('>')
            && segment.style == Some(console.get_style("bar.pulse"))));
        assert!(pulse.iter().any(|segment| segment.text.contains('-')
            && segment.style == Some(console.get_style("bar.back"))));
        let explicit = column
            .completed_style(Style::new())
            .pulse_style(Style::new())
            .remaining_style(Style::new());
        assert!(
            render(&explicit, &unknown)
                .iter()
                .filter(|segment| segment.text != "\n")
                .all(|segment| segment.style == Some(Style::new()))
        );
        task.set_counts(Some(0), 0, now + Duration::from_secs(1));
        let empty = render(&explicit, &task.snapshot_at(now + Duration::from_secs(1)));
        assert_eq!(plain(&empty), "########\n");
        assert_eq!(empty[0].style, Some(Style::new()));
    }

    #[test]
    fn fields_are_isolated_atomic_and_retained_on_reset() {
        let progress = Progress::new(Console::new().shared());
        let id = progress.add_task("download", Some(10));
        let filename = Text::styled(
            "archive.zip",
            Style::new().bold().link("https://example.com"),
        );
        progress
            .set_field(id, "filename", filename.clone())
            .unwrap();
        progress
            .update_fields(
                id,
                [
                    ("phase".to_string(), Text::new("queued")),
                    ("host".to_string(), Text::new("localhost")),
                ],
            )
            .unwrap();
        let mut snapshot = progress.task(id).unwrap();
        snapshot
            .fields
            .get_mut("filename")
            .unwrap()
            .append(" changed");
        assert_eq!(
            progress.task(id).unwrap().fields["filename"].plain(),
            "archive.zip"
        );
        progress.advance(id, 3).unwrap();
        progress.reset(id).unwrap();
        let reset = progress.task(id).unwrap();
        assert_eq!(reset.completed, 0);
        assert_eq!(reset.fields.len(), 3);
        assert_eq!(reset.fields["filename"].style(), filename.style());
        progress
            .reset_with_options(
                id,
                TaskOptions {
                    start: false,
                    ..TaskOptions::default()
                },
            )
            .unwrap();
        assert_eq!(progress.task(id).unwrap().fields["phase"].plain(), "queued");
        assert_eq!(
            progress.remove_field(id, "host").unwrap().unwrap().plain(),
            "localhost"
        );
        assert!(progress.remove_field(id, "missing").unwrap().is_none());
        progress.remove_task(id).unwrap();
        assert_eq!(
            progress.set_field(id, "phase", "done"),
            Err(ProgressError::UnknownTask(id))
        );
    }

    #[test]
    fn custom_columns_share_widths_preserve_styles_and_resize() {
        let console = Console::builder()
            .width(60)
            .force_terminal(false)
            .build()
            .shared();
        let progress = Progress::new(Arc::clone(&console)).with_columns(vec![
            Arc::new(DescriptionColumn.with_table_column(Column::default().width(8).no_wrap())),
            Arc::new(BarColumn::new().bar_style(BarStyle::Ascii)),
            Arc::new(MofNCompleteColumn),
            Arc::new(TaskFieldColumn::new("file")),
        ]);
        let first = progress.add_task("下载", Some(100));
        let second = progress.add_task("worker", Some(100));
        progress.update(first, 9).unwrap();
        progress.update(second, 75).unwrap();
        progress
            .set_field(
                first,
                "file",
                Text::styled(
                    "alpha",
                    Style::new().bold().link("https://example.com/alpha"),
                ),
            )
            .unwrap();
        progress.set_field(second, "file", "[literal]").unwrap();
        for width in [40, 60, 32, 48] {
            let segments =
                Renderable::render(&progress, &console, &console.options().update_width(width));
            let output = plain(&segments);
            let lines: Vec<_> = output.lines().collect();
            assert_eq!(lines.len(), 2, "{output:?}");
            assert!(
                lines.iter().all(|line| cell_len(line) <= width),
                "{output:?}"
            );
            assert!(
                lines[0].contains("9/100") && lines[1].contains("75/100"),
                "{output:?}"
            );
            let first_suffix = &lines[0][..lines[0].find("9/100").unwrap()];
            let second_suffix = &lines[1][..lines[1].find("75/100").unwrap()];
            assert_eq!(cell_len(first_suffix) + 5, cell_len(second_suffix) + 6);
            assert!(segments.iter().any(|segment| {
                segment.text.contains("alpha")
                    && segment.style.as_ref().is_some_and(|style| {
                        style.attributes.contains(Attributes::BOLD)
                            && style.link.as_deref() == Some("https://example.com/alpha")
                    })
            }));
            assert!(output.contains("[literal]"), "fields must not parse markup");
        }
        assert_eq!(
            progress.task(first).unwrap().completed,
            9,
            "rendering cannot advance work"
        );
        progress.set_visible(second, false).unwrap();
        let output = plain(&Renderable::render(&progress, &console, &console.options()));
        assert_eq!(output.lines().count(), 1);
        progress.set_columns(Vec::new());
        assert_eq!(
            Renderable::render(&progress, &console, &console.options()),
            Vec::<Segment<'_>>::new()
        );
        progress.reset_columns();
        assert!(
            plain(&Renderable::render(&progress, &console, &console.options())).contains("9/100")
        );
    }

    #[test]
    fn custom_columns_obey_tiny_widths_and_explicit_heights() {
        let console = Console::builder()
            .width(40)
            .force_terminal(false)
            .build()
            .shared();
        let progress = Progress::new(Arc::clone(&console)).with_columns(vec![
            Arc::new(DescriptionColumn),
            Arc::new(BarColumn::new()),
            Arc::new(TaskProgressColumn),
        ]);
        progress.add_task("界界 long work\nsecond line", Some(10));
        progress.add_task("waiting", None);
        for width in 0..=40 {
            let options = console.options().update_width(width);
            let output = plain(&Renderable::render(&progress, &console, &options));
            assert!(
                output.lines().all(|line| cell_len(line) <= width),
                "width={width}: {output:?}"
            );
        }
        let mut options = console.options();
        options.height = Some(1);
        assert_eq!(
            plain(&Renderable::render(&progress, &console, &options))
                .lines()
                .count(),
            1
        );
        options.height = Some(20);
        options.max_height = 1;
        assert_eq!(
            plain(&Renderable::render(&progress, &console, &options))
                .lines()
                .count(),
            1
        );
        options.height = None;
        assert!(
            plain(&Renderable::render(&progress, &console, &options))
                .lines()
                .count()
                > 1,
            "viewport height alone must not clip scrolling output"
        );
        options.height = Some(0);
        assert_eq!(
            Renderable::render(&progress, &console, &options),
            Vec::<Segment<'_>>::new()
        );
    }

    #[test]
    fn callbacks_run_unlocked_against_a_frozen_snapshot() {
        let progress = Progress::new(Console::new().shared());
        let id = progress.add_task("work", Some(100));
        progress.set_field(id, "phase", "before").unwrap();
        let weak = Arc::downgrade(&progress.inner);
        progress.set_columns(vec![
            Arc::new(move |snapshot: &TaskSnapshot| {
                // A lock regression here deadlocks: column callbacks may read
                // live state even though their output uses the frozen snapshot.
                let handle = Progress {
                    inner: weak.upgrade().unwrap(),
                };
                handle.set_field(snapshot.id, "phase", "after").unwrap();
                snapshot.fields["phase"].clone()
            }),
            Arc::new(TaskFieldColumn::new("phase")),
        ]);
        let output = plain(&Renderable::render(
            &progress,
            progress.console(),
            &progress.console().options(),
        ));
        assert_eq!(
            output.split_whitespace().collect::<Vec<_>>(),
            ["before", "before"]
        );
        assert_eq!(progress.task(id).unwrap().fields["phase"].plain(), "after");
    }

    #[test]
    fn renderable_cells_receive_active_console_and_allocated_width() {
        struct Probe {
            console: Arc<Console>,
            seen: Arc<Mutex<Vec<usize>>>,
        }
        impl Renderable for Probe {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert!(std::ptr::eq(console, self.console.as_ref()));
                self.seen.lock().unwrap().push(options.max_width);
                vec![Segment::new("content", Some(Style::new().italic()))]
            }
        }
        struct ProbeColumn {
            console: Arc<Console>,
            seen: Arc<Mutex<Vec<usize>>>,
        }
        impl ProgressColumn for ProbeColumn {
            fn render(&self, _task: &TaskSnapshot) -> TableEntry<'static> {
                TableEntry::renderable(Probe {
                    console: Arc::clone(&self.console),
                    seen: Arc::clone(&self.seen),
                })
            }
            fn table_column(&self) -> Column {
                Column::default().width(7)
            }
        }
        let console = Console::builder().width(30).build().shared();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let progress = Progress::new(Arc::clone(&console)).with_columns(vec![
            Arc::new(ProbeColumn {
                console: Arc::clone(&console),
                seen: Arc::clone(&seen),
            }),
            Arc::new(BarColumn::new()),
        ]);
        progress.add_task("work", Some(10));
        let segments = Renderable::render(&progress, &console, &console.options());
        assert_eq!(*seen.lock().unwrap(), vec![7]);
        assert!(segments.iter().any(|segment| {
            segment.text.contains("content")
                && segment
                    .style
                    .as_ref()
                    .is_some_and(|style| style.attributes.contains(Attributes::ITALIC))
        }));
    }

    #[test]
    fn builtins_use_live_snapshot_counts_clocks_and_unknown_values() {
        let now = Instant::now();
        let mut task = ProgressTask::new(
            TaskId(0),
            Text::new("work"),
            TaskOptions {
                total: Some(10_000),
                ..TaskOptions::default()
            },
            now,
        );
        task.set_completed(2_000, now + Duration::from_secs(2));
        let snapshot = task.snapshot_at(now + Duration::from_secs(2));
        assert_eq!(text_cell(&TaskProgressColumn, &snapshot).plain(), " 20%");
        assert_eq!(
            text_cell(&MofNCompleteColumn, &snapshot).plain(),
            "2000/10000"
        );
        assert_eq!(text_cell(&TimeElapsedColumn, &snapshot).plain(), "2s");
        assert_eq!(text_cell(&TimeRemainingColumn, &snapshot).plain(), "8s");
        assert_eq!(
            text_cell(&FileSizeColumn::default(), &snapshot).plain(),
            "2.0 kB"
        );
        assert_eq!(
            text_cell(&TotalFileSizeColumn::default(), &snapshot).plain(),
            "10.0 kB"
        );
        assert_eq!(
            text_cell(&DownloadColumn::default(), &snapshot).plain(),
            "2.0/10.0 kB"
        );
        assert_eq!(
            text_cell(&TransferSpeedColumn::default(), &snapshot).plain(),
            "1.0 kB/s"
        );
        let mut unknown = snapshot.clone();
        unknown.total = None;
        unknown.speed = None;
        unknown.time_remaining = None;
        assert_eq!(text_cell(&TaskProgressColumn, &unknown).plain(), "--%");
        assert_eq!(
            text_cell(&DownloadColumn::default(), &unknown).plain(),
            "2.0/? kB"
        );
        assert_eq!(
            text_cell(&TotalFileSizeColumn::default(), &unknown).plain(),
            "?"
        );
        assert_eq!(
            text_cell(&TransferSpeedColumn::default(), &unknown).plain(),
            "?"
        );
        assert_eq!(text_cell(&TimeRemainingColumn, &unknown).plain(), "--");
        assert_eq!(
            text_cell(
                &TaskFieldColumn::new("missing").fallback("pending"),
                &unknown
            )
            .plain(),
            "pending"
        );
        unknown.time_remaining = Some(Duration::from_millis(1_001));
        assert_eq!(text_cell(&TimeRemainingColumn, &unknown).plain(), "2s");
    }

    #[test]
    fn spinner_uses_elapsed_clock_and_completion_marker() {
        let now = Instant::now();
        let mut task = ProgressTask::new(
            TaskId(0),
            Text::new("work"),
            TaskOptions {
                total: None,
                ..TaskOptions::default()
            },
            now,
        );
        let column = SpinnerColumn::new(Spinner::simple().style(Style::new().bold()));
        let first = text_cell(&column, &task.snapshot_at(now));
        let next = text_cell(&column, &task.snapshot_at(now + Duration::from_millis(80)));
        assert_eq!(first.plain(), "|");
        assert_eq!(next.plain(), "/");
        assert!(next.style().attributes.contains(Attributes::BOLD));
        task.paused = true;
        task.reconcile_clock(now + Duration::from_millis(80));
        assert_eq!(
            text_cell(&column, &task.snapshot_at(now + Duration::from_secs(10))).plain(),
            "/"
        );
        task.total = Some(0);
        assert_eq!(text_cell(&column, &task.snapshot_at(now)).plain(), "✓");
        assert_eq!(
            text_cell(
                &SpinnerColumn::new(Spinner::custom(Vec::new())),
                &ProgressTask::new(TaskId(1), Text::new("empty"), TaskOptions::default(), now)
                    .snapshot_at(now)
            )
            .plain(),
            " "
        );
    }

    #[test]
    fn unknown_total_bar_pulses_at_allocated_width_then_becomes_determinate() {
        let console = Console::new();
        let now = Instant::now();
        let mut task = ProgressTask::new(
            TaskId(0),
            Text::new("stream"),
            TaskOptions {
                total: None,
                ..TaskOptions::default()
            },
            now,
        );
        let pulse = Style::new().bold().link("https://example.com/transfer");
        let track = Style::new().dim();
        let column = BarColumn::new()
            .bar_style(BarStyle::Ascii)
            .pulse_style(pulse.clone())
            .remaining_style(track.clone());
        let render = |snapshot: TaskSnapshot, width: usize| {
            let TableEntry::Renderable(child) = column.render(&snapshot) else {
                panic!("bar must reflow inside its allocated column");
            };
            child
                .render(&console, &console.options().update_width(width))
                .into_iter()
                .map(Segment::into_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            render(task.snapshot_at(now), 0),
            Vec::<Segment<'static>>::new()
        );
        assert_eq!(plain(&render(task.snapshot_at(now), 1)), ">\n");
        assert_eq!(plain(&render(task.snapshot_at(now), 8)), ">>------\n");
        let moved = now + Duration::from_millis(480);
        let frame = render(task.snapshot_at(moved), 8);
        assert_eq!(plain(&frame), "------>>\n");
        assert_eq!(frame[0].style.as_ref(), Some(&track));
        assert_eq!(frame[1].style.as_ref(), Some(&pulse));
        task.paused = true;
        task.reconcile_clock(moved);
        assert_eq!(
            render(task.snapshot_at(moved + Duration::from_secs(9)), 8),
            frame
        );
        task.set_counts(Some(8), 2, moved);
        assert_eq!(plain(&render(task.snapshot_at(moved), 8)), "##>-----\n");
    }
}
