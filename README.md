# rich_rust

<div align="center">
  <img src="rich_rust_illustration.webp" alt="rich_rust - Beautiful terminal output for Rust">
</div>

<div align="center">

[![codecov](https://codecov.io/gh/Dicklesworthstone/rich_rust/graph/badge.svg)](https://codecov.io/gh/Dicklesworthstone/rich_rust)
[![Crates.io](https://img.shields.io/crates/v/rich_rust.svg)](https://crates.io/crates/rich_rust)
[![Documentation](https://docs.rs/rich_rust/badge.svg)](https://docs.rs/rich_rust)
[![License: MIT](https://img.shields.io/badge/License-MIT%2BOpenAI%2FAnthropic%20Rider-blue.svg)](https://github.com/Dicklesworthstone/rich_rust/blob/main/LICENSE)

</div>

Beautiful terminal output for Rust, inspired by Python's Rich.

<div align="center">
<h3>Quick Install</h3>

```bash
cargo add rich_rust
```

<p><em>Or with all features: <code>cargo add rich_rust --features full</code></em></p>
</div>

---

## Run the Demo

See rich_rust in action with the **Nebula Deploy** demo — a complete showcase of terminal UI capabilities wrapped in a fictional deployment narrative.

```bash
# Full demo with all features (recommended)
cargo run --bin demo_showcase --features showcase

# Quick mode for faster run
cargo run --bin demo_showcase --features showcase -- --quick

# CI-safe mode (non-blocking, deterministic output)
cargo run --bin demo_showcase --features showcase -- --quick --no-live --no-interactive

# List available scenes
cargo run --bin demo_showcase --features showcase -- --list-scenes

# Run a specific scene
cargo run --bin demo_showcase --features showcase -- --scene hero
```

**What the demo showcases:**
- **Typography** — styled text, colors, bold/italic/underline, themes
- **Tables** — alignment, borders, headers, badges, ASCII fallback
- **Panels** — box styles, titles, padding, nested layouts
- **Trees** — hierarchical data, custom guides, icons
- **Progress** — bars, spinners, live updates
- **Syntax** — code highlighting for 100+ languages (Rust, YAML, TOML, etc.)
- **Markdown** — CommonMark + GFM rendering
- **JSON** — pretty-printed, theme-aware output
- **Tracing** — structured logging integration
- **Export** — HTML/SVG capture of terminal output

---

## TL;DR

### The Problem

Building beautiful terminal UIs in Rust is tedious. You either:
- Write raw ANSI escape codes (error-prone, unreadable)
- Use low-level crates that require boilerplate for simple things
- Miss features like automatic terminal capability detection, tables, progress bars

### The Solution

**rich_rust** brings Python Rich's ergonomic API to Rust: styled text, tables, panels, progress bars, syntax highlighting, and more. Zero `unsafe` code, automatic terminal detection.

### Why Use rich_rust?

| Feature | rich_rust | Raw ANSI | colored | termion |
|---------|-----------|----------|---------|---------|
| Markup syntax (`[bold red]text[/]`) | Yes | No | No | No |
| Tables with auto-sizing | Yes | No | No | No |
| Panels and boxes | Yes | No | No | No |
| Progress bars & spinners | Yes | No | No | No |
| Syntax highlighting | Yes | No | No | No |
| Markdown rendering | Yes | No | No | No |
| Auto color downgrade | Yes | No | Partial | No |
| Unicode width handling | Yes | No | No | Partial |

---

## Quick Example

```rust
use rich_rust::prelude::*;

fn main() {
    let console = Console::new();

    // Styled text with markup
    console.print("[bold green]Success![/] Operation completed.");
    console.print("[red on white]Error:[/] [italic]File not found[/]");

    // Horizontal rule
    console.rule(Some("Configuration"));

    // Tables
    let mut table = Table::new()
        .title("Users")
        .with_column(Column::new("Name"))
        .with_column(Column::new("Role").justify(JustifyMethod::Right));

    table.add_row_cells(["Alice", "Admin"]);
    table.add_row_cells(["Bob", "User"]);

    console.print_renderable(&table);

    // Panels
    let panel = Panel::from_text("Hello, World!")
        .title("Greeting")
        .width(40);

    console.print_renderable(&panel);
}
```

**Output:**

```
Success! Operation completed.
Error: File not found
─────────────────── Configuration ───────────────────
┌─────────────────────── Users ───────────────────────┐
│ Name   │   Role │
├────────┼────────┤
│ Alice  │  Admin │
│ Bob    │   User │
└────────────────────────────────────────────────────┘
┌─────────── Greeting ───────────┐
│ Hello, World!                  │
└────────────────────────────────┘
```

---

## Design Philosophy

### 1. Zero Unsafe Code

```rust
#![forbid(unsafe_code)]
```

The entire codebase uses safe Rust. No segfaults, no data races, no undefined behavior.

### 2. Python Rich Compatibility

API and behavior closely follow Python Rich. If you know Rich, you know rich_rust. The [RICH_SPEC.md](RICH_SPEC.md) documents every behavioral detail.

### 3. Renderable Extensibility

Instead of Python's duck typing, rich_rust uses explicit render methods and an
optional measurement trait:

```rust
use rich_rust::console::{Console, ConsoleOptions};
use rich_rust::measure::{Measurement, RichMeasure};
use rich_rust::segment::Segment;

struct MyRenderable;

impl MyRenderable {
    fn render(&self, width: usize) -> Vec<Segment> {
        vec![Segment::plain(format!("width={width}"))]
    }
}

impl RichMeasure for MyRenderable {
    fn rich_measure(&self, _console: &Console, _options: &ConsoleOptions) -> Measurement {
        Measurement::exact(10)
    }
}
```

Renderables expose `render(...) -> Vec<Segment>`. Implement `RichMeasure` to
participate in layout width calculations.

`Box<T>`, `Rc<T>`, and `Arc<T>` forward both protocols, including for unsized
strings and trait objects. Shared children can be used directly in measured
containers and Live layouts without adapter renderables. Forwarding retains
borrowed segments, styles, and the active Console/options without cloning the
child or adding thread-safety or lifetime requirements.

Built-in `Text`, strings, tables, and panels provide natural width measurements, so they
work with `Columns::push_measurable` and measured Align, Padding, and Constrain
wrappers. Measurement accounts for visible text, markup/emoji settings, tab
stops, panel padding, and captions without drawing children.

`Constrain::new_measurable(child, Some(width))` accepts owned or borrowed
children and preserves their natural measurements. It retains the child's
thread-safety bounds, so owned thread-safe children can also be used in Live
and Layout. `Constrain::new_boxed` retains the lifetime and bounds of an
explicit trait object; a `None` width passes the original rendering options
through unchanged.

For a fitting panel containing a child that normally expands, use
`Panel::with_measurable` to allocate the child's natural width before rendering:

```rust
let panel = Panel::default()
    .expand(false)
    .with_measurable(Panel::from_text("Ready"));
let columns = Columns::default()
    .push_measurable(panel)
    .push_measurable(Text::new("Queue: 3"))
    .gutter(1)
    .expand(false);
console.print_renderable(&columns);
```

The existing `with_renderable` constructor continues to accept children without a
measurement; use the measured variant when fitting an expanding child.

Domain objects can implement `RichCast` to return a reusable presentation. Resolve
the cast once with `rich_cast(&value)`, then place the owned result in any container
or Live display. `RichCastOutput::measurable` retains the child's natural width:

```rust
use rich_rust::prelude::*;

struct BuildReport;
impl RichCast for BuildReport {
    fn rich_cast(&self) -> RichCastOutput {
        RichCastOutput::measurable(Text::new("Build complete"))
    }
}

let report = rich_cast(&BuildReport);
let panel = Panel::default().expand(false).with_measurable(report);
Console::new().print_renderable(&panel);
```

Rendering or measuring the resolved result does not run the casting hook again.
String results follow the active Console's markup, theme and highlighting policy.
Unmeasured results reserve the available width without speculative rendering;
`RichRenderable` combines the rendering and measurement traits for erased values.

### 4. Automatic Terminal Detection

rich_rust detects terminal capabilities at runtime:
- Color support (4-bit, 8-bit, 24-bit truecolor)
- Terminal dimensions
- Unicode support
- Legacy Windows console

Colors automatically downgrade to what the terminal supports.

### 5. Minimal Dependencies

Core functionality has few dependencies. Optional features (syntax highlighting, markdown, JSON, tracing) are behind feature flags to keep compile times fast.

---

## Comparison vs Alternatives

| Feature | rich_rust | Python Rich | colored | termcolor | owo-colors |
|---------|-----------|-------------|---------|-----------|------------|
| **Language** | Rust | Python | Rust | Rust | Rust |
| **Markup parsing** | `[bold]text[/]` | `[bold]text[/]` | No | No | No |
| **Tables** | Yes | Yes | No | No | No |
| **Panels/Boxes** | Yes | Yes | No | No | No |
| **Progress bars** | Yes | Yes | No | No | No |
| **Trees** | Yes | Yes | No | No | No |
| **Syntax highlighting** | Yes (syntect) | Yes (Pygments) | No | No | No |
| **Markdown** | Yes | Yes | Yes | No | No |
| **JSON pretty-print** | Yes | Yes | No | No | No |
| **Color downgrade** | Auto | Auto | Partial | Yes | No |
| **Zero unsafe** | Yes | N/A | Yes | Yes | Yes |
| **No runtime** | Yes | No (Python) | Yes | Yes | Yes |
| **Single binary** | Yes | No | Yes | Yes | Yes |

**When to use rich_rust:**
- You want Python Rich's features in Rust
- You need tables, panels, or progress bars
- You want markup syntax for styling
- You're building CLI tools that need beautiful output

**When to use alternatives:**
- `colored`: Simple color-only needs, minimal dependencies
- `termcolor`: Cross-platform color with Windows support
- `owo-colors`: Zero-allocation, const colors
- Python Rich: You're writing Python

---

## Installation

### From crates.io

```bash
cargo add rich_rust
```

### With Optional Features

```bash
# Syntax highlighting
cargo add rich_rust --features syntax

# Markdown rendering
cargo add rich_rust --features markdown

# JSON pretty-printing
cargo add rich_rust --features json

# Tracing integration
cargo add rich_rust --features tracing

# All features
cargo add rich_rust --features full
```

### From Source

```bash
git clone https://github.com/Dicklesworthstone/rich_rust
cd rich_rust
cargo build --release
```

### Cargo.toml

```toml
[dependencies]
rich_rust = "0.1"

# Or with features:
rich_rust = { version = "0.1", features = ["full"] }
```

---

## Quick Start

### 1. Create a Console

```rust
use rich_rust::prelude::*;

let console = Console::new();
```

For a CLI that writes data to stdout, send diagnostics to stderr.

```rust
let diagnostics = Console::builder().stderr(true).build();
diagnostics.print("[yellow]Skipped a row with a missing date[/]");
```

The diagnostic console checks stderr for terminal and color support. Its
Live displays leave piped stdout available for data even with the default
redirection settings. An explicit `.file(...)` takes precedence over `.stderr(true)`.
Setting `FORCE_COLOR=1` allows styled output on a standard stream connected to
a pipe. Live still prints its final snapshot there, and prompts honor their
noninteractive defaults. Use `.force_terminal(true)` to request terminal controls.

Custom writers default to nonterminal output without automatic ANSI styling.
Use `.force_terminal(true)` or an explicit `.color_system(...)` when the writer
should receive terminal formatting. These options preserve its destination:
Live never captures process stdout/stderr for a custom writer, and paged reports
go through that writer with normal recording and capture behavior.

Use `.force_interactive(false)` to keep terminal styling while disabling live
animation and input. This is useful for unattended commands that still write to
a terminal:

```rust
let console = Console::builder()
    .force_terminal(true)
    .force_interactive(false)
    .build();
```

Live emits its final nontransient snapshot, Status prints once per start,
prompts return validated defaults without reading, and Pager writes through the
Console. Prompts without defaults return `PromptError::NotInteractive`.
`.force_interactive(true)` explicitly enables interactive updates and supplied
prompt readers. It does not change terminal or color detection, enable terminal
controls on a nonterminal writer, or bypass the real-stdin password check.
Without an override, automatic behavior is unchanged.

### 2. Print Styled Text

```rust
// Using markup syntax
console.print("[bold]Bold[/] and [italic red]italic red[/]");

// Using explicit style
console.print_styled("Styled text", Style::new().bold().underline());

// Plain text (no markup parsing)
console.print_plain("[brackets] are literal here");
```

Ordinary string printing and prepared `Text` wrap at the console's configured
width. A per-print width may narrow that allocation. String tabs use the
console's tab size; prepared `Text` keeps its own formatting, tab size, and
terminator. `PrintOptions::with_soft_wrap(true)` lets the terminal wrap instead;
explicit overflow and no-wrap options still take precedence. Capture and exports
retain the formatted output. Crop and ellipsis wrap between words. To limit
each logical line to one row, also select `with_no_wrap(true)`.

Use `print_items` to wrap adjacent strings and prepared text together. A
renderable such as a panel or table can appear between text runs.

```rust
use rich_rust::prelude::*;

let console = Console::new();
let result = Text::styled("passed", Style::new().bold());
console.print_items_with_options(
    &["Build".into(), (&result).into()],
    &PrintOptions::new().with_sep(" · "),
);
```

### 3. Create a Table

```rust
let mut table = Table::new()
    .title("Data")
    .with_column(Column::new("Key"))
    .with_column(Column::new("Value").justify(JustifyMethod::Right));

table.add_row_cells(["version", "1.0.0"]);
table.add_row_cells(["status", "active"]);

console.print_renderable(&table);
```

For a borderless label/value layout, use a grid. Both table constructors create
unnamed columns when a row supplies more cells than the table currently has.

```rust
let grid = Table::grid()
    .padding(1, 0)
    .with_row_cells(["Version", "1.0.0"])
    .with_row_cells(["Status", "active"]);
console.print_renderable(&grid);
```

Cells can also hold renderables. The table lays them out at the column width
each time it renders, so the same table can be printed at different widths.

```rust
use rich_rust::prelude::*;

let mut dashboard = Table::grid().padding(1, 0);
let status = Panel::from_text("Online").title("Service");
dashboard.add_row_cells([TableEntry::from("API"), TableEntry::measurable(status)]);
Console::new().print_renderable(&dashboard);
```

`TableEntry::measurable` retains a child's natural width, so nested tables and
panels fit their content before wrapping to the available space. Measurement
never renders the child. `TableEntry::renderable` accepts children without that
protocol and shares the space left by the other columns. Tables implement
`RichMeasure` themselves and can be used with fitting panels, measured Groups,
and automatic Columns packing. Measurements include visible headers and footers,
text tab stops, column constraints, and the same bounded padding used when
rendering.

Use `Table::highlight(true)` to apply the active console's highlighter to text
cells. Override individual columns with `Column::highlight(false)` to keep
identifiers literal. Nested renderables receive the column's alignment,
overflow, no-wrap and highlighting options and retain their own styles.

```rust
let report = Table::new()
    .highlight(true)
    .with_column(Column::new("Job ID").highlight(false))
    .with_column(Column::new("Result"))
    .with_row_cells(["403", "True"]);
console.print_renderable(&report);
```

Cells, headers, and footers can also borrow renderables or application data:

```rust
let jobs = vec!["queued", "running"];
let table = Table::grid().with_row_cells([
    TableEntry::from("Jobs"),
    TableEntry::measurable(Pretty::new(&jobs)),
]);
Console::new().print_renderable(&table);
```

`Table<'a>` and `TableEntry<'a>` retain those borrows without cloning the child
or eagerly formatting it. Table clones share renderable children, and each
render uses their current data and the active console. Owned table factories
can return `Table<'static>` for use in Live, Layout, or another thread.
Custom `ProgressColumn` callbacks may return `TableEntry<'_>` to borrow a reusable
renderable stored in the column. Built-in columns keep their owned snapshots;
the Progress display retains the column while rendering borrowed cells.

For expanded tables, positive column ratios divide the entire flexible width
after reserving the other columns. Equal ratios therefore stay balanced even
when the initial text lengths differ. An explicit table width enables the same
allocation. A zero ratio keeps that column sized from its content; a table
minimum width alone adds space in proportion to content widths.

Inside a layout or another explicitly height-limited container, tables render
only the allocated physical rows. Titles, borders, headers, padding, multiline
cells, footers, and captions share that budget. Cells wholly below the viewport
are not rendered; measurement still considers all rows to keep column widths
stable. Visible cells retain their natural height for vertical alignment.
Ordinary console output and `table.render(width)` still render the full table.

Body cell styles combine column defaults, alternating row stripes, explicit
`Row::style`, cell overrides, and text styles in that order. Explicit row styles
therefore remain effective in striped tables, including negative attributes such
as `not dim`. Multiline filler and padding follow the same precedence. Global
`header_style` and `footer_style` remain separate from body stripes, with each
column's header/footer style taking precedence. Whitespace column dividers retain
the row background unless the border style supplies its own background.

When printed through a Console, table headers, footers, titles, and captions
resolve `table.header`, `table.footer`, `table.title`, and `table.caption` from
the active theme on each render. Explicit style builders replace those defaults,
including an empty style; column, cell, and Text styles retain their precedence.
The standalone `table.render(width)` API keeps its own palette.

### 4. Create a Panel

```rust
let panel = Panel::from_text("Important message here")
    .title("Notice")
    .subtitle("v1.0")
    .width(50);

console.print_renderable(&panel);
```

Panel titles and subtitles stay within a single border row. Newlines and other
control characters become spaces, and tabs use terminal cell stops while
preserving styled spans and hyperlinks. Fitting panels measure that same caption
geometry; narrow panels clip it with an ellipsis. Even very large tab settings
expand only the visible prefix.

### 5. Print a Rule

```rust
// Simple rule
console.rule(None);

// Rule with title
console.rule(Some("Section"));

// Styled rule
let rule = Rule::with_title("Custom")
    .style(Style::parse("cyan bold").unwrap_or_default())
    .align_left();
console.print_renderable(&rule);
```

---

## Feature Reference

### Markup Syntax

| Markup | Effect |
|--------|--------|
| `[bold]text[/]` | Bold text |
| `[italic]text[/]` | Italic text |
| `[underline]text[/]` | Underlined text |
| `[red]text[/]` | Red foreground |
| `[on blue]text[/]` | Blue background |
| `[bold red on white]text[/]` | Combined styles |
| `[#ff0000]text[/]` | Hex color |
| `[rgb(255,0,0)]text[/]` | RGB color |
| `[color(196)]text[/]` | 256-color palette |

### Text Wrapping and Justification

Normal Console printing wraps text at the active width. Set a prepared Text's
justification for full spacing between words:

```rust
let mut text = Text::new("A paragraph with enough words to wrap across several lines.");
text.justify = JustifyMethod::Full;
console.print_text(&text);
```

Only nonfinal wrapped lines are stretched. Explicit line breaks end the
paragraph, and final lines retain natural spacing. Styles and hyperlinks survive
inserted spaces. Tab stops use terminal cell widths for wide characters and
combining marks. Table columns also accept `JustifyMethod::Full`.

Spaces discarded at a line break do not reduce the width of the next line.
This also applies to expanded tabs, so following words and styled Unicode text
can use the full available width inside bounded layouts.

When `Text` receives an explicit finite height through `Renderable`, folding
builds only the visible rows and required lookahead. Hidden tabs are not expanded
into strings, including very large tab stops; visible spans, links, paragraph
boundaries and justification are preserved. Crop and ellipsis retain whole-word
wrapping and may scan a complete visible or lookahead word, keeping only its
needed prefix. `Ignore` retains each complete visible logical line. Ordinary
scrolling output and the public `Text::wrap` method retain their full output.

### Runtime Console Dimensions

The dimensions used for rendering can change through a shared Console:

```rust
use rich_rust::{Console, console::ConsoleDimensions};

let console = Console::builder().width(80).height(24).build().shared();
console.set_size(Some(ConsoleDimensions { width: 100, height: 30 }));
console.set_width(None); // Detect width while retaining the fixed height.
console.set_size(None); // Resume detection for both axes.
```

`set_width`, `set_height`, and `set_size` preserve zero dimensions. Setting both
axes through `set_size` is atomic, so rendering options see a complete pair.
These methods work through `Arc<Console>` and from render or writer callbacks.
Active Live displays use the updated dimensions on subsequent refreshes; call
`live.refresh()` when automatic refresh is disabled. After resizing, redraw the
full layout before refreshing individual panes. A resize during region rendering
returns `io::ErrorKind::Interrupted` before writing the prepared region.

When the OS cannot report a terminal size, set `COLUMNS` and `LINES` to
control layout in a pipe or CI job. Each accepts a value from 1 to 65535
and falls back independently to 80 columns or 24 lines. On Unix, repeated
size checks no longer start external commands.

### Themes (Named Styles)

Python Rich defines many named styles (e.g. `rule.line`, `table.header`). `rich_rust`
ports this theme system and lets you add custom names:

```rust
use rich_rust::prelude::*;

let theme = Theme::from_style_definitions([("warning", "bold red")], true).unwrap();
let console = Console::builder().theme(theme).build();
console.print("[warning]Danger[/]");
```

Prepared markup `Text` keeps its style names: the same text follows the theme of
each console that renders it, including after scoped theme changes. Named spans
survive wrapping, slicing, composition, and markup round trips. `RegexHighlighter`
and the built-in token highlighters retain their semantic names too, so already
highlighted text can be reused with a different theme without highlighting again.

`Text::render_with_console` resolves these names; standalone `Text::render` uses
their cached concrete fallbacks. Use `markup::render_with_style_resolver` to parse
a fixed style snapshot, or `Text::resolve_styles` to freeze existing named spans.
Concrete `Style` values and ANSI-decoded styles remain concrete. Construct spans
with `Span::new` or `Span::named` instead of struct literals, since spans now hold
private definition metadata; `Span::with_range` preserves it when copying ranges.

`Console::use_theme` returns a guard for a temporary overlay. Dropping the guard
removes that overlay even when newer themes remain active, and surviving inherited
themes are rebuilt from the remaining stack. If a manual `pop_theme` already
removed the overlay, dropping its old guard leaves any replacement untouched.
Themes are shared by all threads using the console; moving a guard to another
thread preserves its ownership and cleanup behavior.

### Style Attributes

```rust
Style::new()
    .bold()
    .italic()
    .underline()
    .strikethrough()
    .dim()
    .reverse()
    .foreground(Color::parse("red").unwrap())
    .background(Color::parse("white").unwrap())
```

### Color Systems

| System | Colors | Detection |
|--------|--------|-----------|
| Standard | 16 | Basic terminals |
| 256-color | 256 | Most modern terminals |
| Truecolor | 16M | iTerm2, Windows Terminal, etc. |

`Console::builder().no_color()` explicitly disables ANSI styling, including
attributes and hyperlinks, even when terminal detection or
`force_terminal(true)` would otherwise enable it. A later
`color_system(...)` call re-enables styling; the last explicit color choice
wins. Automatic detection respects a nonempty `NO_COLOR` environment variable.
An explicit color system overrides automatic detection.

Terminal controls follow the Console's terminal capabilities independently of
color. Nonterminal output omits structured cursor and screen commands. Built-in
clear, title, bell, cursor, and alternate-screen helpers also omit commands on
dumb terminals. The helpers participate in scoped capture and recording;
capturing an alternate-screen command does not change the physical screen.
Use the raw `terminal::control` writer functions when unconditional control
sequences are required.

### Box Styles

```rust
Panel::from_text("content").rounded()  // ╭─╮ (default)
Panel::from_text("content").square()   // ┌─┐
Panel::from_text("content").heavy()    // ┏━┓
Panel::from_text("content").double()   // ╔═╗
Panel::from_text("content").ascii()    // +-+
```

### Progress Bars

```rust
let mut bar = ProgressBar::with_total(100).width(40);
bar.update(75);
console.print_renderable(&bar);
```

Standalone bars adapt to their allocated width, including inside narrow panels.
They keep the percentage or a visible bar ahead of long descriptions and optional
transfer metrics. Styled Unicode descriptions and links survive cropping; line
breaks flatten to one row, and tab expansion materializes only the visible prefix
and overflow lookahead. Finished-message strings use the rendering Console's tab
settings; description Text retains its configured tab size.

Known zero totals start complete. `update` and `update_bytes` maintain the same
count, so ordinary and byte-specific advances can be mixed. `total_bytes` retains
that count and immediately recalculates the percentage and completion state;
increasing the total can reopen a completed transfer. Count advances saturate,
unrepresentable ETA estimates return `None`, and completion uses exact integers,
even when adjacent large counts have the same floating-point representation.

Through `Console`, bars and built-in progress columns resolve their `bar.*` and
`progress.*` defaults from the active theme on every render. Explicit component
style builders, including an empty `Style`, replace the corresponding defaults;
styled descriptions retain their spans and hyperlinks. Standalone rendering
retains its original palettes.

Spinners support time-based animation independently of the display refresh rate:
`Spinner::dots().interval(Duration::from_millis(80)).speed(2.0)` runs at twice
normal speed, and `speed(0.0)` freezes its starting frame. `frame_at` and
`render_at` accept an explicit elapsed `Duration` for application-controlled
clocks. `SpinnerColumn` uses the task's active clock, so task pauses still freeze
the animation. A Spinner also implements `Renderable` and `RichMeasure` for
direct use in Live displays and measured containers; measurement reserves its
widest frame to keep layout stable.

Use `Spinner::named("earth")?` or `"earth".parse::<Spinner>()?` to select any of
Python Rich 13.9.4's 73 named animations with their original frames and timing.
`Spinner::names()` lists the catalog in sorted order; unknown or incorrectly
cased names return `SpinnerError`. Existing convenience constructors keep their
original behavior, so `Spinner::line()` and `Spinner::named("line")?` are distinct.

`Spinner::custom_owned(Vec<String>)` accepts frames built at runtime or read from
configuration. Clones share frame storage. Frame accessors return strings
borrowing the spinner; `render()` and `render_at()` still return owned/static
segments that remain valid after the spinner is dropped. Named and custom
spinners work with Status, Progress columns, and measured containers.

### Multiple Progress Tasks

`Progress` manages independent tasks in one live display. Cloned handles can be
passed to worker threads; `advance` updates counts atomically. Unknown totals use
an animated spinner until `set_total` or `finish_task` is called.

```rust
use rich_rust::prelude::*;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let progress = Progress::new(Console::new().shared());
    let download = progress.add_task("Downloading", Some(100));
    let scan = progress.add_task("Scanning", None);
    progress.start()?;

    let worker = progress.clone();
    worker.advance(download, 40)?;
    worker.advance(scan, 12)?;
    progress.update(download, 100)?;
    progress.finish_task(scan)?;
    progress.stop()?;
    Ok(())
}
```

Task snapshots expose counts, active elapsed time, speed, and estimated remaining
time. Tasks can be paused, resumed, hidden, reset, or removed. Dropping a worker
handle leaves the shared display running; dropping the last handle stops it.
By default, files and pipes receive one final snapshot on stop. Custom progress
columns use the same immutable task snapshot and share column widths across all
visible tasks. Built-in columns include descriptions, bars, spinners,
percentages, counts, elapsed/remaining time, file sizes, and transfer rates.

Default rows reserve complete counts and percentages before allocating space to
the description. If the counts cannot fit, they show a complete percentage;
rows one to three cells wide use a small bar. Unknown totals show the complete
count or a spinner when that count cannot fit. Narrow panels therefore keep
useful status without cropping digits into a different count. Description
normalization uses its final allocation, including for extreme tab stops.

### Custom Columns and Tracking

Use `with_columns` to choose a display, `set_field` for plain or styled task
metadata, and `track` to count iterator items automatically:

```rust
use std::sync::Arc;
use rich_rust::prelude::*;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let progress = Progress::new(Console::new().shared()).with_columns(vec![
        Arc::new(DescriptionColumn),
        Arc::new(BarColumn::new()),
        Arc::new(MofNCompleteColumn),
        Arc::new(TaskFieldColumn::new("file")),
    ]);
    let mut items = progress.track(["main.rs", "lib.rs"], "Reading entries");
    let task = items.task_id();
    progress.start()?;
    for name in items.by_ref() {
        progress.set_field(task, "file", Text::styled(name, Style::new().bold()))?;
    }
    if let Some(error) = items.tracking_error() {
        return Err(error.into());
    }
    progress.stop()?;
    Ok(())
}
```

`ProgressColumn::with_table_column` sets width, alignment, and wrapping. Implement
`ProgressColumn` or pass a `Fn(&TaskSnapshot) -> Text` closure for custom cells.
Custom columns can override `render_with_console` to use the active Console's
theme; its default implementation calls the existing `render` method.
Use `set_columns` to replace a running display's column configuration.
Callbacks run outside the task and lifecycle locks, so a custom column may stop
or restart its own display. Uncontended lifecycle calls finish synchronously.
A call made during another lifecycle operation publishes its desired state and
returns; the current operation applies the latest request before it finishes.
Redundant refresh calls coalesce, and `is_started()` reports the requested state.
Fields retain styles and hyperlinks, remain literal text, and survive task reset.

`TextColumn` combines several snapshot values without a custom callback:

```rust
use rich_rust::prelude::*;

let column = TextColumn::with_markup(
    "[progress.description]{task.description}[/] \
     {task.completed:>4d}/{task.total} {task.percentage:5.1f}% \
     {task.fields[filename]}",
).expect("valid progress template");
```

`TextColumn::new` keeps template text literal; `with_markup` enables template
markup whose names remain live in the returned `Text`, including when it is
rendered later through another Console. Task descriptions and fields are inserted
afterward, preserving their spans and hyperlinks above template styles even
when their text contains brackets or braces. Formatting supports alignment,
cell widths, text precision, exact integer counts, and fractional percentages,
rates, and durations in seconds. Use `{{` and `}}` for literal braces.
Unknown metrics and missing fields show `?`, customizable with `.missing(...)`.
Invalid fields or format specifications return `TextColumnError` at construction.
The documented format grammar is a useful subset of Python's formatting syntax.

### Iterator and I/O Tracking

```rust
use rich_rust::prelude::*;
use std::io::{self, Cursor};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let progress = Progress::new(Console::new().shared());
    progress.start()?;

    let mut items = progress.track(1..=3, "Processing");
    let sum: u32 = items.by_ref().sum();
    assert_eq!(sum, 6);
    assert!(items.tracking_error().is_none());

    let read_task = progress.add_task("Reading", Some(7));
    let write_task = progress.add_task("Writing", Some(7));
    let mut reader = progress.wrap_read(Cursor::new(b"payload"), read_task)?;
    let mut writer = progress.wrap_write(Vec::new(), write_task)?;
    io::copy(&mut reader, &mut writer)?;
    assert!(reader.tracking_error().is_none());
    assert!(writer.tracking_error().is_none());
    assert_eq!(writer.into_inner(), b"payload");

    progress.stop()?;
    Ok(())
}
```

`track` infers a total only from an exact size hint. It counts items as they are
consumed, before the loop body processes them; dropping it early preserves
partial progress. Its `ProgressIterator` adapter (also named `ProgressIter`) is
fused: the first exhaustion stops further polling, and a task created with an
unknown total is finished using the consumed count. `track_task` attaches to an
existing task without resetting its total, count, or timing configuration.
Exhausting one attached iterator does not finalize that shared task; call
`finish_task` when all producers have completed an unknown-total task.

`track_read` and `track_write` create byte-counting tasks; `wrap_read` and
`wrap_write` attach to existing tasks. They count bytes read or accepted by the
writer, including successful partial transfers before a later error. These
counts do not imply durable storage. Empty operations, errors, and flushes add
no bytes. Readers also support `BufRead` when the source does: `fill_buf` peeks
without counting, and `consume` counts the observed bytes. Readers and writers
forward `Seek` without counting changes of position.

Unknown-total I/O tasks remain open after EOF, flush, or drop; call `finish_task`
when the application knows the complete operation succeeded. Task removal or
counter overflow is exposed by `tracking_error()` without discarding iterator
items or changing underlying I/O results. Adapters do not start or stop the display.

### Trees

```rust
let details = Panel::from_text("Ready\nWaiting for work");
let tree = Tree::with_label("Root")
    .child(TreeNode::new("A long label that wraps at the console width"))
    .child(TreeNode::from_renderable(&details));
console.print_renderable(&tree);
```

Text labels wrap within their allotted width, retaining styles, hyperlinks, and
ancestor guides on continuation lines. `TreeNode::from_renderable` and
`Tree::from_renderable` accept owned or borrowed renderables, including panels
and tables, and render them using the enclosing console and available width.
`tree.render_with_width(width)` provides bounded rendering with a default console
when working directly with segments.

Rendering, cloning, and dropping a deeply nested tree use explicit traversal
stacks. Narrow views retain only visible guide segments. Text-label measurement
does not expand tab spaces, and cropped nonwrapping labels materialize only their
visible prefix. Clones keep independent branch structure while sharing owned or
borrowed renderable labels.

`Tree::style` and `TreeNode::style` set an inherited base style for labels;
explicit label spans and child-renderable styles take precedence. Each node's
`guide_style` controls the branches leading to its children, including their
continuation lines. Ancestor guides keep their own styles across nested branches.
For example, a colored subtree can use a different guide weight:

```rust
let tree = Tree::with_label("Jobs")
    .style(Style::parse("cyan")?)
    .guide_style(Style::parse("dim")?)
    .child(TreeNode::new("Active")
        .style(Style::parse("green")?)
        .guide_style(Style::parse("bold green")?)
        .child(TreeNode::new("Building")))
    .child(TreeNode::new("Queued"));
```

With the default Unicode guides, bold selects heavy branches and `underline2`
selects double branches. Explicit `TreeGuides` choices retain their selected
alphabet. Guide weight flags select glyphs without adding bold or double
underline terminal attributes to the guides. Hidden roots still pass their
styles to descendants; sibling overrides remain independent.

`TreeNode::from_measurable` and `Tree::from_measurable` also retain a child's
`RichMeasure` implementation. Tree measurement accounts for visible guides,
icons, and labels without rendering children. Use `Columns::push_measurable(&tree)`
to preserve that natural width and reflow the tree as the terminal narrows.

`TreeNode::label()` now returns `Option<&Text>`: text labels return `Some`, and
renderable labels return `None`. Callers inspecting a label should handle both.

### Columns of Renderables

```rust
let cards = Columns::from_renderables([
    Panel::from_text("Build\nready"),
    Panel::from_text("Upload\nwaiting"),
])
.column_width(24)
.expand(false)
.gutter(2);
console.print_renderable(&cards);
```

Columns preserve multiline cells and render owned or borrowed children at their
allocated width. Use `push` to mix renderable types, `column_first(true)` to fill
down columns, or `right_to_left(true)` to reverse their visual order. Unmeasured
renderables conservatively use the available width. Set `column_width` to give
each card a preferred content width and automatically reflow the grid on resize,
or set `column_count` to choose the count explicitly. Padding and gutters are
additional to the content width; `expand(false)` retains that width when it fits,
and narrower viewports shrink the columns. `column_count` takes precedence over
automatic packing. Use `push_measurable` with a `RichMeasure` implementation for
packing based on natural content widths. Packing reevaluates groups as the available
width changes. Fixed grids reserve each column's minimum width when possible,
so a long paragraph can wrap beside a short label or a wide character.
The existing `equal_width(true).expand(true)` spacing follows this
crate's established behavior; complete Python Rich layout parity is not claimed.

### Render Groups

```rust
use rich_rust::renderables::{Group, Panel};
use rich_rust::Text;

let body = Group::new()
    .push_measurable(Text::new("Download complete"))
    .push_measurable(Text::new("Ready to install"));
let panel = Panel::default().expand(false).with_measurable(body);
console.print_renderable(&panel);
```

Groups stack children vertically, preserve styles and hyperlinks, and avoid
adding a blank row after an already terminated panel or table. Explicit height
limits apply to the combined flow. Owned groups support Live and Layout;
borrowed children work when their lifetimes permit them.

Finite row budgets pass through nested Group, Columns, Tree and Status content,
including Text, Markdown, JSON and Syntax. `ConsoleOptions::height_limit` bounds
the visible prefix without making a short child fill that space. Use
`options.update_height_limit(rows)` to clip an existing allocation and
`options.render_height_limit()` when implementing a custom renderable. An explicit
`height` still allocates space and is capped by `max_height`; a prefix-only limit
leaves viewport dimensions unchanged and can exceed the terminal's height.

Clipped panels keep their original borders and padding, and Layout/Screen retain
their split positions and alignment. Children entirely below the prefix are
skipped. Width measurement, unmeasured fitting blocks, centered/right-aligned
blocks and vertically aligned table cells may still need hidden content to
determine their natural geometry. These fallbacks preserve the same styled prefix
as a full render.

`fit(true)` is now the default and controls natural-width measurement, matching
Python Rich's meaning of the option. It no longer concatenates children inline.
Use `push_measurable` for natural widths and `push` for unmeasured children,
which conservatively use the available width. `fit(false)` reports the full
available width. Boxed children must implement `Send + Sync`, as with Columns.

### Responsive Padding and Alignment

```rust
let content = Panel::from_text("Ready\nWaiting for work");
let padded = Padding::from_renderable(content, (1, 2)).expand(false);
let centered = Align::from_measurable(padded)
    .center()
    .vertical(VerticalAlignMethod::Middle)
    .height(10);
console.print_renderable(&centered);
```

These wrappers accept owned or borrowed renderables and render the child again
at the available dimensions on every draw. Explicit heights constrain output;
ordinary text can scroll beyond the terminal's current height.

`Align::from_measurable` measures the child before rendering it once at its
natural width, then positions that block inside the available canvas. This
allows expanding panels, Syntax, and measured compositions to center or align
right without filling the canvas first. `Align::with_measurable` applies the
same behavior to a configured alignment frame. The `from_renderable` and
`with_renderable` constructors continue to render children at the allocated width.

### Live Updates

```rust
use rich_rust::prelude::*;

fn main() -> std::io::Result<()> {
    let console = Console::new().shared();
    let live = Live::new(console.clone()).renderable(Text::new("Loading..."));

    live.start(true)?;
    live.update(Text::new("Done!"), true);
    live.stop()?;

    Ok(())
}
```

For external writers, use `live.stdout_proxy()` / `live.stderr_proxy()` to route output
through the Live display.

The Console's explicit-writer methods, such as `print_to` and `print_text_to`,
format into the supplied destination independently of an active Live display.
They retain styling, ordinary render hooks, recording, and I/O errors without
rendering the dashboard or changing its cursor position. This lets a program
write a report or a log file while its terminal dashboard continues refreshing.

When output goes to a file or pipe, Live keeps refreshes silent and prints the
latest content once on stop. Ordinary console messages still appear immediately.
Transient and alternate-screen displays leave no final snapshot. Noninteractive
sessions do not start a refresh worker or capture process stdout/stderr. Explicit
`Live::stop` and `Progress::stop` report final-output write and flush failures.

Interactive refreshes with `VerticalOverflowMethod::Crop` or `Ellipsis` pass
the remaining visible rows plus one overflow-detection row to child renderers.
Long groups, tables, and documents can stop rendering hidden content. This
prefix limit preserves the terminal dimensions and allocated pane geometry;
panels and layouts keep their border and split positions. `Visible` refreshes
and final snapshots retain their full output. Custom renderers can use
`ConsoleOptions::render_height_limit()` to participate in bounded rendering.

Proxy `write_all`, formatted writes, and `flush` now report destination I/O
errors. Direct `write` reports the source bytes it accepted; an output error
after acceptance is deferred to the next write or flush, before any new input
is accepted. Call `LiveWriter::finish()` at end of input to emit its final tail and observe
pending failures. Attempted output is consumed even if the destination failed
partway through, so retries do not automatically replay a partially printed
line. A buffered tail that has not been attempted remains available.

`flush()` prints a complete partial line with a newline. If that line ends inside
a Unicode character or ANSI command, it retains the whole line until the next
fragment arrives, preserving text, colors, and hyperlinks. `finish()` resolves
actual end of input: malformed Unicode uses replacement characters and unfinished
ANSI commands are discarded. Captured process streams are finished automatically
when their readers close.

Cloned `Live` handles share the display. Dropping a worker's clone leaves the
other handles active; the last public handle stops its registration. Nested
displays may stop in any order. The first display retains responsibility for
cursor, screen, redirection, and refresh settings until the last nested display
stops, even if the first display's content has already been removed.

`start(true)` draws a nested display immediately, including when automatic
refresh is disabled. Stopping a nested display redraws the surviving displays
to erase its rows. If the initial nested redraw fails, only that new registration
is rolled back; a failed stop redraw still leaves the stopped registration removed.
Refresh requests made inside a Live renderer join its enclosing render operation,
which reports delivery errors after callbacks have released their application
locks. Stopping the last display from its own renderer cleans up the last written
frame without calling that renderer again.

If a redraw fails before the writer accepts any bytes, the next redraw retains
the previous frame's cursor geometry. This prevents a rejected larger frame from
causing later cursor movement to erase earlier log lines. Bytes already accepted
by a writer, including a frame whose final flush fails, retain the attempted
frame's geometry.

Live render factories run outside the console writer lock. A factory can stop
its display without deadlocking ordinary printing; a frame prepared for an
obsolete registration is discarded before output. Final rendering and terminal
cleanup are serialized with console output, so concurrent log messages stay
above the display while its final frame is being prepared.

For a full-screen dashboard, enable `LiveOptions::screen`. Each refresh repaints
the entire viewport, clearing old rows and line endings when the content
shrinks. Use `Screen::new(child)` directly to render a child into a filled
rectangle with an optional background style.

Static renderables also render from a snapshot outside the content lock, so a
render callback can replace its own content. Replaced renderables and factory
captures are dropped outside their locks. `update(content, true)` refreshes
immediately and prevents older prepared content from overwriting that refresh.
With `update(content, false)`, an in-flight frame may finish its existing
snapshot; the next render uses the replacement. A configured render factory
continues to take precedence over static content.

If `start` fails during terminal setup or the initial refresh, it removes that
registration and attempts cursor/screen restoration before returning the error.
A later start can retry. A child or replacement display started by a callback
keeps its own registration. `stop` now returns the first final-output or cleanup
I/O error while still attempting all terminal cleanup controls; dropping the
last handle performs the same cleanup on a best-effort basis.

Starts on a shared Console serialize terminal initialization. Teardown restores
the Console writer and stdio overrides before a new root can start, then joins
reader/pump threads after releasing lifecycle locks. Stopping from a pump
callback does not join that calling thread. A new capture request returns
`WouldBlock` until the retiring pump actually exits.

Process-wide stdout/stderr capture has one owner at a time, including when
different Consoles request different streams. A conflicting `start` returns
`io::ErrorKind::WouldBlock` before registering the display or changing cursor
and screen state. Reuse the active Console for nested displays, disable both
redirection options, or retry after the existing capture finishes shutdown.
Ownership is retained through failed setup, terminal restoration, and thread
retirement. Redirection checks the current stdout descriptor, so a Console
created during capture can retry after the original terminal is restored.

On Unix, each capture owns its saved terminal descriptors and closes them after
restoring stdout/stderr. Repeated capture cycles therefore do not accumulate
saved handles, and those private copies are not inherited by child processes.

Captured stdout and stderr are buffered by line, with separate Unicode and ANSI
state for each stream. Partial reads do not add newlines or mix fragments from
different streams. Invalid UTF-8 becomes replacement characters within its own
line, and decoded ANSI follows the Console's color policy. On Unix and Windows,
stopping restores the process streams and wakes the capture readers. Each reader
drains a finite snapshot of the bytes pending in its pipe. The pump processes
all reader messages and flushes partial lines before releasing capture ownership. Quiet inherited or
duplicated writers cannot keep those readers alive. Writes through retained
pipe handles after shutdown may fail with `BrokenPipe`; they are not redirected
to the restored terminal.

A stop called from the pump's own render callback returns before that pump
finishes its pending output. Rendering callbacks and output writers can still
take arbitrary time. Use a proxy writer and its `flush()` method to display
partial output immediately. A process stdout/stderr flush has no corresponding
event in the pipe.

The capture pump continues draining both streams after a delivery error and
attempts both buffered tails. An ordinary `stop` reports its first delivery
error after restoring terminal state and joining the workers, unless an earlier
cleanup error takes precedence. A stop called from the pump itself cannot
report errors that occur after that callback returns.

When panic unwinding is enabled, a panic in the final renderer or a final render
hook resumes after Live attempts the required terminal and stdio cleanup.
Dropping the last handle during an existing unwind skips final user rendering
and hooks. Cleanup preserves earlier log rows and keeps any child or replacement
display started by the callback active. This does not apply to `panic = "abort"`
builds, which terminate without unwinding.

### Status Displays

`Status` combines a configurable spinner with text or a rich renderable. Its
default remains the simple spinner, a 10Hz refresh, and transient output.
Use `StatusOptions` to select another spinner, animation speed, or Live options:

```rust
use rich_rust::prelude::*;

fn connect() -> std::io::Result<()> {
    let console = Console::new().shared();
    let status = Status::with_options(
        &console,
        Text::styled("Connecting", Style::new().bold()),
        StatusOptions {
            spinner: Spinner::dots().speed(1.5),
            ..StatusOptions::default()
        },
    )?;
    status.update(Text::styled("Downloading", Style::new().italic()));
    status.stop()?;
    Ok(())
}
```

Messages retain their spans and hyperlinks, and strings remain literal. The
spinner uses the active Console's `status.spinner` theme unless an explicit
spinner style is supplied. `update_with_spinner` changes both message and
animation atomically; ordinary updates become visible at the next refresh.
Use `refresh` for manual refresh, `is_started` to inspect the lifecycle, and
`start` to restart after stopping. Explicit lifecycle calls return output errors;
dropping Status still attempts cleanup. Status itself is renderable for composition.

Wrap a table, panel, shared layout, or progress display in
`StatusContent::renderable(child)`. Use `StatusContent::measurable(child)` to
retain a child's natural-width measurement, including inside fitting Panels:

```rust
let summary = Panel::default()
    .expand(false)
    .with_measurable(Pretty::owned(vec!["downloaded", "verified"]));
let status = Status::new(&console, StatusContent::measurable(summary))?;
status.update("Installing");
status.stop()?;
```

Structured content sits beside a stable column sized for the widest spinner
frame. Multiline children align with their first row, and receive the active
Console, remaining width, and explicit height. Status and StatusContent both
implement `RichMeasure`; measurement never renders the child. When the allocation
cannot fit both columns, only the spinner is rendered. Updates can switch between
text and structured content, and shared children can update in place.

On files and pipes, starting prints the current content once without animation.
Updates, refreshes, and stopping stay silent; restarting prints the latest
content once. State is shared safely across threads; rendering, measurement,
output and destruction of replaced children happen outside the status lock.
Failed writes and unwinding renderers leave noninteractive starts retryable.

### Layouts

```rust
use rich_rust::prelude::*;

let mut layout = Layout::new().name("root");
layout.split_column(vec![
    Layout::new()
        .name("header")
        .size(3)
        .renderable(Panel::from_text("Header")),
    Layout::new().name("body").ratio(1),
]);

if let Some(body) = layout.get_mut("body") {
    body.split_row(vec![
        Layout::new().name("left").ratio(1).renderable(Panel::from_text("Left")),
        Layout::new().name("right").ratio(2).renderable(Panel::from_text("Right")),
    ]);
}

console.print_renderable(&layout);
```

Named panes can be reconfigured in place, preserving their content and subtrees:

```rust
layout["header"].set_size(Some(2));
layout["left"].set_visible(false);
layout["right"].set_ratio(3);
layout["right"].set_minimum_size(20);
layout["header"].set_size(None); // Restore flexible sizing.
console.print_renderable(&layout);
```

Hidden panes remain accessible by name. `is_visible()` reports the pane's own
flag, and showing it again restores its content and children. Ratios and minimum
sizes clamp zero to one; infeasible minimums are clipped to the available region.

Print `layout.tree()` to inspect the split hierarchy and hidden branches.
To see why a pane disappeared at a given terminal size, include the actual
allocations. This works on both `Layout` and `SharedLayout`, without invoking
the panes' renderers.

```rust
let snapshot = layout.tree_for_size(80, 24);
console.print_renderable(&snapshot);
```

Each visible pane shows its width and height followed by its zero-based
origin. The snapshot retains those measurements after later layout edits.

`Layout<'a>` can hold renderables that borrow application data, including
`Pretty`, Table cells, and Panels. Construction and cloning retain the child
renderers, so later renders still observe the borrowed data:

```rust
let jobs = vec!["queued", "running"];
let borrowed = Layout::from_renderable(Pretty::new(&jobs)).name("jobs");
console.print_renderable(&borrowed);
```

`SharedLayout<'a>` retains the same data lifetime through named updates,
transactional edits, and snapshots. Borrowed dashboards can be shared with
scoped worker threads; a snapshot can outlive its originating handle while the
application data remains alive. Owned factories can return `Layout<'static>`
or `SharedLayout<'static>` for Live displays and ordinary worker threads.

For a running dashboard, turn the configured layout into a `SharedLayout` and
pass a clone to `Live`. Application threads retain handles to the same panes:

```rust
let dashboard = layout.shared();
let live = Live::new(Console::new().shared()).renderable(dashboard.clone());
live.start(true)?;
dashboard.update("right", Panel::from_text("Download complete"))?;
dashboard.set_visible("left", false)?;
live.refresh()?;
live.stop()?;
```

Shared handles support named content, size, ratio, visibility, and split updates.
Each operation changes the current tree atomically; an unknown name returns
`io::ErrorKind::NotFound`. Each render uses one snapshot, with child rendering
and disposal of replaced content outside the layout lock. Updates made during a
render appear in later snapshots. `snapshot()` returns an independently editable
layout that shares the pane renderables.

For a dashboard you repaint manually, keep the alternate screen open with
a guard. Dropping it restores the terminal on an early return or unwind.
Call `finish()` to check for cleanup errors.

```rust
let screen = console.screen(true)?;
screen.update(&layout, None)?;
layout["right"].update(Text::new("Download complete"));
layout.refresh_screen(&console, "right")?;
screen.finish()?;
```

On the alternate screen, `layout.refresh_screen(&console, "right")?` redraws
the named pane after a content update. Redraw the full layout when the terminal
size, visibility, or split constraints change. To repaint another renderable,
call `console.update_screen(&widget, Some(Region::new(x, y, width, height)))?`.
Pass `None` for the whole alternate screen. Each repaint fills the allocated
rectangle, clearing cells left by the previous frame.

### Prompts and Password Input

Use `Console::input` for a single line from stdin, including a pipe.
The label is printed exactly as supplied, with the Console's markup settings.
An empty label keeps pipeline output clean. Spaces and tabs are preserved.

```rust
use rich_rust::prelude::*;

fn read_query(console: &Console) -> Result<String, PromptError> {
    let label = if console.is_terminal() { "[bold]Search[/] > " } else { "" };
    console.input(label)
}
```

`input_from` accepts a buffered reader. The `_with_options` variants take
`InputOptions` to configure markup and the byte limit (64 KiB by default,
excluding LF or CRLF). Hidden input requires terminal stdin through
`input_with_options`. For defaults, validation and retries, use `Prompt`.

```rust
use rich_rust::console::Console;
use rich_rust::interactive::{Prompt, PromptError};

fn read_password(console: &Console) -> Result<String, PromptError> {
    Prompt::new("Password")
        .password(true)
        .max_length(1024)
        .ask(console)
}
```

Password mode reads from an actual terminal with echo disabled, preserves
leading and trailing spaces, and never displays configured defaults. Input
limits apply during entry. Raw mode enabled by the prompt is released after
submission, cancellation, or an error; a raw mode already owned by the caller
remains active.
`ask_from` accepts a caller-provided buffered reader without changing terminal
settings, so the caller owns that reader's echo behavior.

Use `IntPrompt` for `i64`, `FloatPrompt` for `f64`, or `TypedPrompt<T>` for any
type that implements `FromStr`:

```rust
use rich_rust::prelude::*;

fn read_port(console: &Console) -> Result<u16, PromptError> {
    TypedPrompt::<u16>::new("Port")
        .default(8080)
        .validate(|port| {
            if *port == 0 {
                Err("Choose a port between 1 and 65535.".to_owned())
            } else {
                Ok(())
            }
        })
        .ask(console)
}
```

String and typed prompts can also accept a fixed set of inline choices:

```rust
use rich_rust::prelude::*;

fn read_environment(console: &Console) -> Result<String, PromptError> {
    Prompt::new("Environment")
        .choices(["Development", "Production"])
        .case_sensitive(false)
        .default("Development")
        .ask(console)
}

fn read_service_port(console: &Console) -> Result<i64, PromptError> {
    IntPrompt::new("Port").choices(["80", "443"]).default(443).ask(console)
}
```

Choices are input strings, even for typed prompts, and match case-sensitively by
default. Case-insensitive matching uses Unicode lowercase forms and returns the
first matching choice's configured spelling before validation or typed parsing.
Typed answers still parse once. Repeated `.choices(...)` calls append candidates;
an explicitly empty choice set rejects entered answers. `.show_choices(false)`
hides the literal `[Development/Production]` hint without removing validation.
Selecting a default bypasses choice matching and preserves the configured value,
while custom validators still apply. Password prompts preserve exact whitespace
and hide candidate/default hints and their Debug values.

All prompt families return `PromptError::Io` if displaying a question, choice,
or validation message fails. They stop before consuming the next response;
partial output may already be visible. Password prompts also restore any raw
mode they enabled before returning. Scoped capture retains Console's deferred
delivery behavior, and noninteractive defaults do not require output.

Typed prompts retry parsing and validation failures, while EOF, input/output
errors, and input-limit errors return immediately. Ordinary typed input is trimmed at both
ends; password input retains its exact whitespace. Parser errors use a generic
message that does not expose the input or the parser's error text. Float parsing
accepts Rust's `f64` syntax, including infinities and NaN; use a validator when
only finite values or a particular range are meaningful.

Typed defaults are cloned directly and validated when selected, without parsing
their display text. Only `.default(value)` requires `Clone + Display`; prompts
without defaults need only `FromStr`. Noninteractive prompts require a default
and validate it without reading or printing. Ordinary string defaults also pass
through normalization and validation. Displayed defaults remain literal when
prompt-label markup is enabled, and password defaults are always hidden.

`Select` resolves default values and display labels case-insensitively and always
returns the selected `Choice::value`. An unknown configured default is a validation
error before any input or output. Choice labels and displayed defaults remain
literal, even when markup is enabled for the prompt label.

`Confirm` displays literal yes/no hints: `[y/n]` without a default, `[Y/n]` for a
true default, and `[y/N]` for a false default. The uppercase choice is selected by
Enter. These hints remain visible on retries while markup in the prompt label
continues to work; `.markup(false)` also preserves the label literally.

### Highlighting Raw JSON

`JsonHighlighter` adds JSON token styles to existing text, including log messages
and incomplete snippets. It preserves source spacing and escape sequences and
does not parse, validate, or reformat the document. It is available with default
features; the optional `json` feature is needed for the separate `Json` renderer.

```rust
use rich_rust::prelude::*;

let console = Console::builder()
    .markup(false)
    .emoji(false)
    .highlighter(JsonHighlighter::new())
    .build();
console.print(r#"{"ready":true,"count":12,"message":"[literal]"}"#);
```

Token colors come from the active `json.*` theme styles. Keys receive `json.key`
over their string style, and existing unrelated styles and hyperlinks survive.
Use `Highlighter::highlight` on a `Text` to reuse the result in other renderables.

### Highlighting Dates and Timestamps

`ISO8601Highlighter` highlights a complete date, time, or timestamp with the
active theme's `iso8601.date`, `iso8601.time`, and `iso8601.timezone` styles.
It is available with default features and works with Console, per-print
options, and RichLogger:

```rust
use rich_rust::{Console, ISO8601Highlighter};

let console = Console::builder()
    .highlighter(ISO8601Highlighter::new())
    .build();
console.print("2026-12-11T09:30:00.125-05:00");
```

The supported forms match Python Rich 13.9.4, including basic, ordinal, and
week dates and extended timestamps. Matching covers the entire input, with
an optional final line feed; it does not extract timestamps embedded in a
larger message. This is lexical highlighting, not calendar validation.
Component styles such as `iso8601.year` and `iso8601.second` can override the
date/time colors while existing text styles and hyperlinks survive.

### Logging

To include a table, a panel or a Rust value in a diagnostic, pass it alongside
the message. The entire record shares one output operation with Live displays.

```rust
use rich_rust::prelude::*;

let console = Console::new();
let durations = [42, 19, 37];
let details = Pretty::new(&durations);
console.try_log_items_with_options(
    &["[bold]Build times (ms)[/]".into(), PrintItem::Renderable(&details)],
    LogLevel::Info,
    &LogOptions::new().with_caller(),
).expect("write build report");
```

`try_log` and `try_log_items` report output errors. Use `log` or `log_items`
when the caller can ignore them. For application-wide logging, install
`RichLogger` through the `log` crate.

```rust
use rich_rust::prelude::*;
use log::LevelFilter;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let console = Console::new().shared();
    RichLogger::new(console)
        .level(LevelFilter::Info)
        .show_path(true)
        .init()?;

    log::info!("Server started");
    Ok(())
}
```

Note: `log` macros come from the `log` crate; add `log = "0.4"` to your `Cargo.toml`.

Log records use separate time, level, message, and source columns. Wrapped and
multiline messages stay aligned, and source basenames link to the original paths
and line numbers. Narrow consoles stack fields when the metadata would otherwise
leave no room for the message. Styles such as `log.message`, `log.path`, and
`logging.level.warning` follow the active console theme.

Messages use `ReprHighlighter` by default. Configure `.highlighter(custom)` to
supply a highlighter, or `.highlighter(rich_rust::highlighter::NullHighlighter)`
to disable representation highlighting. Keyword highlighting remains controlled
separately by `.keywords(...)`.

For raw JSON messages, `.highlighter(JsonHighlighter::new())` uses the same
token styles without requiring the optional JSON renderer or changing the
message's source text.

The standard `log` API can attach structured fields directly:

```rust
log::info!(request_id = 42, ready = true, target = "[cache]"; "loaded");
```

`RichLogger` retains these fields as literal `key=value` text after the message.
Their source order and duplicate keys are preserved; only the message is parsed
as optional markup. Fields are visited once, and the combined message is
highlighted once. A failing custom field source retains the data already read
and appends a literal unavailable-fields notice.

With `.rich_tracebacks(true)`, a typed error field on an ERROR record renders
the real source chain instead of relying on the logging callsite:

```rust
let error = std::io::Error::other("could not read configuration");
log::error!(error:err = error, attempts = 3; "request failed");
```

Each typed error gets a report labeled with its field name. Source cycles and
depth are bounded, and the message plus all reports use one Console/Live print
transaction. Filtered records do not visit their fields; disabled tracebacks and
non-ERROR records do not traverse error sources. Display/Debug-only fields retain
their formatted text and the existing callsite traceback fallback. Structured
`log` support is available without the optional `tracing` feature.

Tracing: enable `rich_rust` feature `tracing` and install `RichTracingLayer` if you use
the `tracing` ecosystem.

The layer includes parent spans from root to leaf, with current field values,
so a request log can read `request{id=42}: query{table=users}: completed`.
Fields recorded after span creation replace their earlier values, and explicit
event parents (including `parent: None`) are respected. Only the event message
is parsed as optional Rich markup; span names and structured fields stay literal.
Use the layer with a subscriber supporting span lookup, such as
`tracing_subscriber::registry()`.

With `RichLogger::rich_tracebacks(true)`, the tracing layer renders the actual
source chain of each typed error on an `ERROR` event, labeled with its field name:

```rust
let error = std::io::Error::other("could not read configuration");
tracing::error!(error = &error as &dyn std::error::Error, "request failed");
```

Error messages and causes remain literal, including markup-looking text. Source
cycles and excessive chain depth are bounded. The event and its reports pass
through console hooks and output together, so concurrent logs cannot split them.
`%error` and `?error` provide formatted text only and retain the existing callsite
traceback behavior. Error fields on spans remain contextual field text.

### Handling output failures

Use the `try_print` family when a CLI must detect a closed pipe, failed file
write, or flush error on its configured Console destination. These calls keep
the normal formatting, hooks, recording, capture, and active Live behavior.

```rust
use rich_rust::{Console, Text};

fn report(console: &Console) -> std::io::Result<()> {
    console.try_print("[green]Build complete[/]")?;
    console.try_print_text(&Text::new("3 targets passed"))?;
    Ok(())
}
```

The same fallible path is available for renderables, segments, mixed print
items, rich casts, tracebacks, and Rust error reports, including the existing
per-call options. `try_print_error(&error)` formats the error and its source
chain; `try_print_exception(&traceback)` prints an existing report. Ordinary
`print` methods retain their convenience behavior. A scoped capture accepts
output without writing it; a batch reports delivery errors when the outermost
`batch` call writes the complete report. The `*_to` methods remain useful for
writing to an independently supplied destination.

`print_renderable`, `try_print_renderable`, and `export_renderable_text` also
accept unsized values such as `str` and `dyn Renderable` directly. Each call
renders the child once and preserves its styled output through the Console
pipeline.

### Printing a report as a batch

Use `Console::batch` to keep a group of prints together when multiple threads
share a console. Live refreshes once for the combined output. The result
reports write or flush failures from the underlying writer.

```rust
use rich_rust::Console;

let console = Console::new();
console.batch(|c| {
    c.rule(Some("Build"));
    c.print("[green]3 targets passed[/]");
}).expect("could not write the report");
```

### Capturing and paging a report

`Console::capture` returns the formatted output from a group of print calls.
It uses the console's width, colors, and theme. `capture_segments` returns
the individual styled segments. Other threads can keep writing to the same
console during either capture.

```rust
use rich_rust::prelude::*;

let console = Console::new();
let summary = console.capture(|c| {
    c.print("[bold]Build complete[/]");
    c.print_plain("3 targets passed");
});
let paged = Pager::new().allow_color(false).page(&console, |c| {
    c.print_renderable(&Rule::with_title("Results"));
    c.print_plain("3 targets passed");
});
paged.expect("could not display the report");
```

Pagers follow the console's output stream. With `.stderr(true)`, both the
external pager and its fallback keep the report on stderr, leaving stdout
available for application data. A failed pager replays the original report;
a successful early quit finishes without replaying it.

### Text, HTML and SVG export

Export terminal output to shareable files:

```rust
use rich_rust::prelude::*;

let console = Console::builder().record(true).build();
console.print("[bold green]Hello[/]");

let text = console.export_recorded_text(false, false);
assert_eq!(text, "Hello\n");
let ansi = console.export_recorded_text(false, true);
let html = console.export_html(false);  // false = don't clear buffer
let svg = console.export_svg(true);     // true = clear buffer after
```

**Note:** The HTML/SVG exports follow Python Rich's export templates (including optional
terminal-window chrome). SVG is rendered with SVG primitives (`<text>`, `<rect>`, clip paths),
so it works in browsers and in many SVG-capable viewers (no `<foreignObject>` required).

Recorded text and titles remain literal even when they contain template tokens
such as `{foreground}` or `{lines}`. HTML escapes hyperlink attributes. SVG text,
backgrounds, and styled runs share terminal-cell geometry for CJK, emoji, and
combining marks, and clipping includes the final row without a trailing newline.
Custom SVG identifiers are encoded when necessary for valid XML/CSS references;
invalid font ratios fall back to the default geometry.

For a quick demo of export capabilities, run:
```bash
cargo run --bin demo_showcase --features showcase -- --export
```

### Syntax Highlighting (requires `syntax` feature)

Use `rich-syntax` to inspect a source file or piped input. A line range keeps
the original source numbers, and `--wrap` carries long lines onto the next row.
A range with a finite end finishes as soon as that line arrives, even if stdin
stays open. Earlier lines supply lexer context for multiline strings and
comments. Rust callers can use `Syntax::from_reader_range` with a buffered
file or pipe for the same behavior.

Use `--stream` to display a running producer's output as each line arrives.
`Syntax::render_stream` passes the resulting rows to a fallible callback and
keeps lexer state between lines. Line-number gutters grow as needed. Streaming
leaves blank lines without indentation guides and rejects whole-file dedenting.

```bash
cargo run --features syntax --bin rich-syntax -- --line-numbers --line-range 10:30 --highlight-line 18 src/lib.rs
git show HEAD:src/lib.rs | cargo run --features syntax --bin rich-syntax -- --lexer rust --wrap -
tail -f build.log | cargo run --features syntax --bin rich-syntax -- --stream --lexer text -
```

```rust
use rich_rust::prelude::*;

let code = "fn main() {\n    run();\n}\n";
let syntax = Syntax::new(code, "rust")
    .line_range(1..=3)
    .line_numbers(true)
    .highlight_lines([2])
    .theme("Solarized (dark)");

console.print_renderable(&syntax);
```

The `syntax` feature includes supplementary grammars for TypeScript, TSX, TOML,
Dockerfiles, Kotlin, Swift, PowerShell, and other languages beyond Syntect's
default bundle. Existing bundled grammars retain priority; the supplementary
registry supplies missing names, filename matches, extensions and shebangs.
This also applies to Console code printing and Markdown fenced/inline code.
`Syntax::available_languages()` returns the sorted, deduplicated language list.
Custom `syntax_set(...)` registries remain authoritative and do not silently
fall back to the supplementary pack.

Use `Syntax::extra_syntax_set(grammars)` to search local grammars first and
keep bundled languages available. Load interdependent grammars together.
The CLI accepts one directory of `.sublime-syntax` grammars and one directory
of `.tmTheme` themes, including for streamed input and catalog listings.
Select a local theme by its filename without the extension.

```bash
rich-syntax --syntax-dir ./syntaxes --list-languages
rich-syntax --theme-dir ./themes --list-themes
rich-syntax --syntax-dir ./syntaxes --theme-dir ./themes --theme Ocean example.custom
```

The default non-Rust palette follows the lexer's scopes: quoted operators stay
strings, comments retain their classification across excerpts, and embedded
expressions and escapes receive their own styles. Plain-text fallbacks retain
literal punctuation without guessing code tokens. Markdown code uses the same
path, and highlighting Markdown source preserves bold and italic emphasis.
Explicit RGB/custom themes retain their native colors and attributes.

Choose `.theme("ansi_dark")` or `.theme("ansi_light")` to use the terminal's
native standard/bright colors with a transparent background. Comments are dim,
unclassified text keeps the terminal's foreground, and unpadded rows retain their
natural width. Explicit padding creates a rectangular block, and
`background_color(...)` supplies a background when desired. Both themes work
with `highlight`, source excerpts, line numbers, and Markdown's block/inline
theme builders. A custom theme registry containing the same name takes
precedence. Token colors follow Syntect's lexical scopes, so classifications can
differ from Pygments for some languages.

Rust highlighting preserves nested block comments, quoted strings, and raw
strings across lines, including when `line_range` starts inside a token. Syntect
receives the source tabs and line endings before display formatting, preserving
newline-sensitive and tab-sensitive grammar rules. Tabs expand at terminal cell
stops, including after wide Unicode characters; indentation guides are drawn
after highlighting.

The default Rust palette recognizes complete radix, fractional and exponential
literals, with numeric type suffixes styled separately. Range operators and
member-access dots retain their own token boundaries. Raw identifiers such as
`r#type` and Unicode identifiers keep their identity, and generic declaration
names remain highlighted across intervening comments or line breaks. The same
behavior applies to Rust code in Markdown and source excerpts with links or
style overlays.

Cropped or height-limited code retains only the highlighted source prefix needed
for display, including partial tabs and boundary characters. Hidden excerpt lines
and cropped suffixes still advance lexical state, so later comments and strings
keep their correct styles. The Rust scanner borrows source tokens; Syntect tokens
are consumed without an extra collected token vector. The source and Syntect's
own parsing operations remain complete.

Use `Syntax::dedent(true)` for indented snippets embedded in Rust source. It
removes the whitespace prefix shared by nonblank lines while preserving relative
indentation and physical source line numbers. `plain_text()` retains the
original input. Custom syntax sets should be loaded with newline support;
`load_syntaxes_from_folder` now does this automatically.

Custom syntax registries control tokenization even when a replacement grammar
uses the name `Rust` or the `.rs` extension. Its rules and multiline state apply
with the default palette, explicit themes, and the Console's theme fallback.

`stylize_range` overlays a source range using one-based physical line numbers
and zero-based Unicode character columns after dedenting and tab expansion.
Ranges retain their alignment through excerpts, wrapping, and cropping;
`stylize_range_before` places a range style beneath existing styles.
`highlight_range` preserves the visible part of a marked range that continues
past the returned excerpt, including hyperlinks and overlapping style layers.
Endpoints must still refer to lines that exist in the original source.

In layouts and other containers, Syntax respects allocated width and explicit
height, including empty viewports. Tab expansion and padding are bounded by the
visible area, while horizontal cropping preserves lexer context for following
lines. Direct `Syntax::render(None)` and `render(Some(0))` retain natural-width
output.

Enable `.word_wrap(Some(usize::MAX))` to wrap code to the available interior.
Syntax reserves horizontal padding and the line-number gutter before wrapping,
preserving source characters as a panel narrows. A smaller explicit wrap limit
still caps the code width. Disabling wrapping keeps horizontal cropping.

### Markdown Rendering (requires `markdown` feature)

Render a local file or a UTF-8 stream from the checkout:

```bash
cargo run --features markdown --bin rich-markdown -- README.md
printf '**Build passed**\n' | cargo run --features markdown --bin rich-markdown -- --width 60 -
```

`--page` opens the terminal pager, and `--hyperlinks` makes links clickable in supported terminals. The default prints link destinations alongside their labels. Add the `syntax` feature to highlight fenced code and to select an inline lexer or code theme. Use `rich-markdown --list-themes` to see the exact bundled names accepted by `--code-theme` and `--inline-code-theme`, including names with spaces such as `Catppuccin Mocha`. Run `rich-markdown --help` for the full option list.

```rust
use rich_rust::prelude::*;

let md = Markdown::new("# Header\n\nParagraph with **bold**.");
console.print_renderable(&md);
```

Use `Markdown::style` to set an inherited style for the complete document.
For example, `.style(Style::parse("on #18202a")?)` supplies a background for
prose, structural markers, table and heading borders, code blocks, and line
padding. Element styles, syntax token colors, and local link destinations keep
their precedence; explicitly disabled attributes also override the document
base. The same inheritance applies inside Panels and Tables and in recorded
HTML/SVG exports.

For `rich-markdown --hyperlinks FILE`, a link such as `../docs/api.md#types`
opens relative to the Markdown file. Images and links in tables follow the
same rule. `Markdown::from_path(path)` reads the file, and
`Markdown::new(source).source_path(path)` supplies a location for preloaded
content. Both can produce absolute local file URLs in recorded exports.
Use `Markdown::new(source)` alone to keep relative targets when sharing a
document. Plain URL suffixes and stdin keep their original behavior.

Use `Markdown::html(true)` or `rich-markdown --html` to read embedded HTML
blocks in Markdown documents. The renderer preserves text, block boundaries,
`<br>` breaks and paired bold, italic and strike tags. It ignores attributes
and keeps Markdown inside raw blocks literal. The option is off by default
and does not sanitize untrusted input.

Enable bare web and email links with `Markdown::autolinks(true)` or the viewer's
`--autolinks` flag:

```rust
let md = Markdown::new("Visit www.example.com or email team@example.com.")
    .autolinks(true);
console.print_renderable(&md);
```

This opt-in extension recognizes HTTP(S), `www.` addresses and ASCII email
addresses using GFM-style boundaries and trailing-punctuation rules. It works on
parsed text, after Markdown escapes and entities have been decoded, and preserves
existing links, images, code, and HTML nodes. Link styling, URL encoding, wrapping,
measurement and `hyperlinks(false)` follow the existing explicit-link behavior.
The original source stays available through `source()`, and clones share the
cached link events. The default remains unchanged.

Use `Markdown::justify(JustifyMethod::Full)` for justified paragraphs, or choose
`Center` or `Right`. Prose inside lists and blockquotes honors the remaining width
after its indentation. Headings, code blocks, and table cells retain their own
layout rules.

Markdown implements `RichMeasure`, so fitting containers can use the document's
natural width instead of reserving the entire console:

```rust
let card = Panel::default()
    .expand(false)
    .with_measurable(Markdown::new("**Ready** — [details](https://example.com)"));
console.print_renderable(&card);
```

Use the same Markdown value with `Align::from_measurable`,
`Columns::push_measurable`, or `TableEntry::measurable`. Measurement uses parsed
visible text, actual list/quote/footnote prefixes, heading frames, code padding
and table geometry. Hidden link destinations and formatting markers do not
inflate widths; disabling hyperlinks includes printed destinations. It honors
tab settings without rendering the document or running syntax highlighting.
Natural width remains independent of an explicit height limit, and rules retain
their available-width behavior. These are Rust composition APIs; full Python
Markdown parity remains tracked separately.

Tab stops participate in width measurement without allocating their spaces.
Prose, headings and table cells skip discarded tab runs within allocated widths,
including ordinary scrolling output. They use the active console's tab stops
(eight by default); styles and hyperlinks extend across retained spaces.
A zero console tab size uses eight, and natural-width rendering retains all spaces.

Footnote references share one number across Unicode case variants, so `[^NOTE]`
and `[^note]` resolve to the same definition. Source text and definition bodies
remain intact across rendering and resizing.

With both `markdown` and `syntax` enabled, `code_theme("InspiredGitHub")`
selects a palette for fenced and indented code blocks. Enable highlighted inline
code with `inline_code_lexer("rust")`; it follows the block palette unless
`inline_code_theme("base16-ocean.dark")` selects a separate one. Inline token
styles survive paragraph wrapping, links, emphasis, and table layout.
Explicitly highlighted code retains the Syntax renderer's tab policy.

`code_block_style` now also applies to highlighted blocks and their padding.
Explicit attributes override the syntax theme, while unspecified token colors
remain intact. Unknown languages and themes fall back independently and retain
literal source text. With only `markdown` enabled, these syntax configuration
methods keep the ordinary styled-code output.

With `syntax` enabled, Markdown can also share the custom grammar and theme
registries used by standalone Syntax:

```rust
let grammars = Syntax::load_syntaxes_from_folder("./syntaxes")?;
let themes = Syntax::load_themes_from_folder("./themes")?;
let document = Markdown::new("```custom\nexample code\n```")
    .syntax_set(grammars)
    .theme_set(themes)
    .code_theme("document")
    .inline_code_lexer("custom");
console.print_renderable(&document);
```

Both fenced blocks and highlighted inline code use these registries through
list, blockquote, and table reflow. Use `.syntax_set(grammars)` to load only
your own grammars. Use `.extra_syntax_set(grammars)` to highlight a custom
language alongside bundled languages such as Python and TOML. Custom theme
names override matching built-ins while other built-in themes remain available.
Clones share the registries and parsed document, and `inline_code_theme` still
overrides the document palette for inline code.

With both features enabled, `rich-markdown` also accepts the same local
grammar and theme directories as `rich-syntax`. The catalogs include your
local names and all bundled alternatives.

```bash
rich-markdown --syntax-dir ./syntaxes --list-languages
rich-markdown --theme-dir ./themes --list-themes
rich-markdown --syntax-dir ./syntaxes --theme-dir ./themes --code-theme Ocean guide.md
```

Code blocks reserve their padding before wrapping, so narrow layouts retain the
complete source instead of cropping characters at row boundaries. Literal spaces,
blank source rows, and four-cell tab stops are preserved. Plain, unlabeled, and
indented blocks use rectangular padding like highlighted blocks; side padding
shrinks in very small allocations to leave room for wide characters. Empty fences
produce a padded blank block.

This fixes a data-loss behavior also present in Python Rich 13.9.4: its narrow
fenced-code reference drops both semicolons from a two-statement example. The
conformance corpus retains that original output and an independently generated,
strictly compared correction. See [the conformance notes](tests/conformance/README.md#documented-upstream-correction).

Through `Renderable`, Markdown honors explicit height limits while retaining
styles and hyperlinks in visible rows. Zero-width or zero-height allocations
produce no output. For both Markdown and Syntax, terminal `max_height` alone
allows ordinary scrolling output; an explicit `height` is capped by `max_height`.
Paragraphs and heading bodies use the bounded Text layout path, including
nested lists, blockquotes, and footnotes. Hidden rows do not expand their tabs
or materialize their wrapped output. Alignment, full justification, and heading
frames retain the same visible rows as a complete render. Parsing and source
storage still cover the document, and tables still measure offscreen cells to
allocate stable column widths.
Intrinsic table measurement retains per-column width bounds and one cell at a
time, including when a height limit hides most of a large table.
Decoded line breaks preserve empty rows and repeat nested container prefixes.

### JSON

Use `rich-json` to pretty-print one file or to format a stream of JSON
documents. With `--stream --compact`, each complete input value produces one
output line while the producer is still running.

For a single large array, `--stream-array` emits one document per element.
Only the current element needs to fit in memory. Nested arrays stay intact.

```bash
cargo run --features json --bin rich-json -- --indent 4 data.json
printf '%s' '[{"id":1},{"id":2}]' | cargo run --features json --bin rich-json -- --stream-array --compact -
printf '%s\n' '{"stage":"build"}' '{"stage":"test"}' | cargo run --features json --bin rich-json -- --stream --compact -
```

Rust callers can read one document with `Json::from_reader` or iterate over
records with `Json::stream`. Pass each value to `console.try_print_json(&value)`
to keep long strings intact at any terminal width. Parsed integers can exceed
64 bits, and decimal values retain their precision.

`Json::stream_array(reader, options, |doc| console.try_print_json(&doc))`
returns the number of delivered elements after validating the closing bracket
and trailing input. A read, parse or output failure stops processing. Previously
delivered elements remain available even when the document ends prematurely.

With the `json` feature, `Json` formats parsed or serialized values with the
active Console's token styles. It also implements `RichMeasure`, so JSON can
keep its natural width inside fitting panels, Groups, Columns, and table cells:

```rust
use rich_rust::prelude::*;
use rich_rust::renderables::Json;

let console = Console::new();
let payload = Json::from_str(r#"{"status":"ready","count":3}"#).unwrap();
let card = Panel::default().expand(false).with_measurable(payload);
console.print_renderable(&card);
```

Measurement follows the formatted JSON, including quotes, escapes, punctuation,
sorted keys, indentation, and the Console's Unicode-aware tab stops. It reports
the longest word and natural line within the available width, even when the
visible height is limited. The iterative pass shares formatting tokens with
rendering without creating styled segments or expanding huge indentation strings.

### Pretty / Inspect

Rust doesn't have Python-style runtime reflection, so rich_rust's equivalents are
`Debug`-based and deterministic.

```rust
use rich_rust::prelude::*;

#[derive(Debug)]
struct Config {
    mode: String,
    retries: usize,
}

let console = Console::new();
let cfg = Config {
    mode: "safe".to_string(),
    retries: 3,
};

console.print_renderable(&Pretty::new(&cfg));
inspect(&console, &cfg);
```

`Pretty` collapses standard Debug groups when they fit the available width.
Use `.compact(true)` for compact output or `.compact(false)` for fully expanded
Debug output. It uses the console's `pretty` theme and configured highlighter;
`.highlight(false)` disables token highlighting for one value, and `.style(...)`
overlays an explicit style. Styles and hyperlinks survive wrapping.

`Pretty` also implements `RichMeasure`, so `Panel::with_measurable(Pretty::new(&cfg))`
can fit a borrowed value without speculative rendering. Measurement invokes
Debug once and does not invoke the highlighter. `Inspect` wraps its literal type
name, uses the active console for field tables, and shares any explicit height
limit between the header and body. Empty allocations do not format the value.

Use `Pretty::owned(value)` or `Inspect::owned(value)` when the display must keep
its data, such as a table cell, `SharedLayout`, or `Live` renderable. Values do
not need `Clone`, and formatting remains lazy. `Pretty::shared(arc)` and
`Inspect::shared(arc)` retain an `Arc<T>` and read its current Debug output on
each render; shared slices and `dyn Debug` values are supported too. Inspection
shows the underlying value's type, without adding an `Arc` or storage wrapper
to the type name. All three ownership forms use the same layout, styles, limits,
and Pretty measurement behavior.

For large diagnostics, opt into presentation limits:

```rust
let bounded = Pretty::new(&cfg).max_depth(2).max_length(8).max_string(80);
console.print_renderable(&bounded);
```

Depth is counted from zero at the root. Container limits show `... +N` for
omitted entries, and string limits show a quoted prefix followed by `+N` for
omitted Unicode scalars. Escapes and character literals remain intact.
`Inspect` offers the same builders; with `.expand_fields(true)`, it applies the
limits to each field value while retaining every field row. Unrecognized custom
Debug output remains unchanged. These options limit the displayed result: the
value's `Debug` implementation still runs and is captured in full.

### Tracebacks

`Traceback` is a renderable inspired by Python Rich's `rich.traceback`.

You can construct it from explicit frames (deterministic, great for tests/fixtures),
or capture a real runtime backtrace when the `backtrace` feature is enabled.

```rust
use rich_rust::prelude::*;

let console = Console::new();
let traceback = Traceback::new(
    vec![
        TracebackFrame::new("<module>", 14),
        TracebackFrame::new("level1", 11),
        TracebackFrame::new("level2", 8),
        TracebackFrame::new("level3", 5),
    ],
    "ZeroDivisionError",
    "division by zero",
);

console.print_exception(&traceback);
```

Long tracebacks show the oldest 50 and newest 50 frames with an omission count
between them. Use `.max_frames(20)` for a shorter stack, or `.max_frames(0)`
to display every frame. Use `.suppress_path("vendor")` to keep dependency
locations visible while omitting their source excerpts and locals.
`RichLogger` exposes these settings as `tracebacks_max_frames` and
`tracebacks_suppress_path`.

For a normal Rust error, `Console::print_error` renders the message and its
`Error::source()` chain without requiring the backtrace feature:

```rust
use rich_rust::Console;

let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "settings.toml");
Console::new().print_error(&error);
```

Use `try_print_error` or `try_print_exception` when the caller needs to handle
writer or flush failures while reporting a diagnostic. They share the same
capture, batch, recording, and active Live behavior as other fallible prints.

`Traceback::from_error(&error)` creates an owned report that can outlive the error.
Use `.exception_type("ConfigError")` to supply a known application type name, or
`push_frame` to attach known stack frames. Cause traversal detects cycles and
caps chains at 64 sources, with a visible notice when it stops. Messages retain
literal text and wrap at the allocated width; frame filenames remain visible
when source files are unavailable.

Automatic capture (requires `backtrace` feature):

```rust
use rich_rust::prelude::*;

let console = Console::new();
let traceback = Traceback::capture("MyError", "something went wrong");
console.print_exception(&traceback);
```

For automatic panic reports, explicitly install a handler:

```rust
use rich_rust::prelude::*;

let previous = install_panic_hook(
    PanicHookOptions::new().extra_lines(2).max_frames(30),
);
// Run the application with rich panic reports on stderr.
std::panic::set_hook(previous); // Restore the previous handler when appropriate.
```

The handler preserves literal string payloads and runtime source locations;
other payload types receive a non-string-payload label. It uses a dedicated
stderr Console and falls back to the previous hook if output fails. Configure
report width, source context, suppressed paths, frame limits, stack capture,
and the source syntax theme through `PanicHookOptions`. Stack capture requires
`backtrace`; source highlighting requires `syntax`. Location and payload reports
work without either feature.

Hooks affect the whole process, including caught panics. Coordinate installation
and restoration with other hook users. Dropping the returned handler does not
restore it. Applications that manage their own hook can use
`Traceback::from_panic(info)` to create an owned report for later rendering.

---

## Architecture

```
┌─────────────────────────────────────────────────────────────┐
│                         Console                              │
│  (Central coordinator: options, rendering, I/O)             │
└─────────────────────────┬───────────────────────────────────┘
                          │
                          ▼
┌─────────────────────────────────────────────────────────────┐
│                      Renderables                             │
│  (Text, Table, Panel, Rule, Tree, Progress, Syntax, etc.)   │
│  Expose render() + optional RichMeasure for sizing           │
└─────────────────────────┬───────────────────────────────────┘
                          │
                          ▼
┌─────────────────────────────────────────────────────────────┐
│                        Segments                              │
│  (Atomic unit: text + optional style + control codes)       │
└─────────────────────────┬───────────────────────────────────┘
                          │
                          ▼
┌─────────────────────────────────────────────────────────────┐
│                     ANSI Codes + Output                      │
│  (Style diffing, escape sequences, terminal write)          │
└─────────────────────────────────────────────────────────────┘
```

### Render Pipeline (Step-by-Step)

1. **Input** — A string (optionally with markup) or a renderable (Table, Panel, Tree, etc.).
2. **Markup parsing** — `[bold red]text[/]` is parsed into `Text` + styled spans.
3. **Renderable layout** — Each renderable converts itself into `Vec<Segment>`.
4. **Segment stream** — Segments carry plain text + optional `Style` + control codes.
5. **ANSI generation** — Styles are diffed and rendered to ANSI SGR (or skipped if disabled).
6. **Output** — `Console` writes the final stream to the configured `Write`.

### Module Structure

```
src/
├── lib.rs           # Crate root, prelude
├── color.rs         # Color system (4/8/24-bit)
├── style.rs         # Style attributes (bold, italic, etc.)
├── segment.rs       # Atomic rendering unit
├── text.rs          # Rich text with spans
├── markup/          # Markup parser ([bold]...[/])
├── measure.rs       # Width measurement protocol
├── console.rs       # Console I/O coordinator
├── terminal.rs      # Terminal detection
├── cells.rs         # Unicode cell width
├── box.rs           # Box drawing characters
└── renderables/
    ├── align.rs     # Alignment
    ├── columns.rs   # Multi-column layout
    ├── padding.rs   # Padding
    ├── panel.rs     # Boxed panels
    ├── progress.rs  # Progress bars, spinners
    ├── rule.rs      # Horizontal rules
    ├── table.rs     # Tables with auto-sizing
    ├── tree.rs      # Hierarchical trees
    ├── syntax.rs    # Syntax highlighting (optional)
    ├── markdown.rs  # Markdown rendering (optional)
    └── json.rs      # JSON pretty-print (optional)
```

## Feature Parity (Python Rich)

See `FEATURE_PARITY.md` for the authoritative matrix and `RICH_SPEC.md` for detailed behavior notes.

**Implemented**

- Markup (`[bold red]text[/]`), styles, colors, hyperlinks, and ANSI decoding
- Styled `Text` composition and literal-separator splitting that preserve spans and hyperlinks
- Tables with optional per-column highlighting, panels, rules, trees, columns, padding, alignment
- Tables preserve whole words, wide glyphs and measured child minimums whenever they fit
- Owned and borrowed Tree labels and Columns entries, with measured fixed grids and multiline layout
- Terminal control renderable (`Control`) + control-code helpers
- Progress bars with an animated pulse for unknown totals in `BarColumn`, spinners, shared tasks, custom columns/fields, and iterator/I/O tracking
- Live updating / dynamic refresh (`Live`)
- Layout engine (`Layout`), scoped alternate screens (`Console::screen`) and named pane refresh
- Logging handler integration (`RichLogger`)
- HTML/SVG export (`Console::export_html` / `Console::export_svg`)
- Syntax highlighting for documents, source excerpts and streaming input (feature `syntax`)
- Markdown with active console themes, explicit style overrides and optional embedded HTML text (feature `markdown`)
- JSON pretty-print (feature `json`) (see `FEATURE_PARITY.md` for remaining parity gaps)
- Traceback rendering (`Traceback`, `Console::print_exception`) (explicit frames for deterministic tests; optional `Traceback::capture` via feature `backtrace`)
- Unicode width handling + auto color downgrade

**Notes**

- rich_rust is output-focused, but it also includes small, pragmatic interactive helpers (prompts, pager, status) for common CLI workflows.
- These capabilities do not imply complete Python Rich API or output parity. The matrix records covered reference cases and remaining limitations, including Columns measurement and spacing differences.

---

## Demo Showcase: `demo_showcase`

We’re building a standalone `demo_showcase` binary that shows off rich_rust end-to-end in a single cohesive narrative (product-grade visuals, not just a grab bag of examples).

### Narrative

**Nebula Deploy** — a fictional deployment/release assistant. It naturally justifies a live dashboard, progress, structured data views, and a deliberate failure for traceback/debug tooling.

### Scene Flow

`--list-scenes` must output stable names (used by `--scene <name>`), in this order (with a one-line purpose + any feature-gate notes):

| Scene | Purpose | Exercises |
|------|---------|----------|
| `hero` | Introduce Nebula Deploy and the visual "brand". | markup, Style/Theme, Emoji, Rule/Panel |
| `dashboard` | Show the live split-screen dashboard (services + pipeline + logs). | Layout, Live, Progress, logging |
| `markdown` | Show a runbook / release notes view. | Markdown (feature `markdown`) |
| `syntax` | Show a config/code snippet view. | Syntax (feature `syntax`) |
| `json` | Show an API payload view. | Json (feature `json`) |
| `table` | Show data tables with various styles. | Table with sorting, alignment |
| `panels` | Show boxed content with titles. | Panel with borders, padding |
| `tree` | Show hierarchical data structures. | Tree with nested nodes |
| `layout` | Show split-screen layouts. | Layout with columns/rows |
| `emoji_links` | Show emoji and hyperlink support. | Emoji, OSC8 links |
| `debug_tools` | Walk through a failure and recovery workflow. | Pretty/Inspect, Traceback |
| `tracing` | Show tracing integration. | RichTracingLayer (feature `tracing`) |
| `traceback` | Show error tracebacks. | Traceback rendering |
| `export` | Export the run to artifacts for sharing. | `Console::export_html`, `Console::export_svg` |
| `outro` | Wrap up with a crisp summary and next steps. | Table, Tree, Rule |

Feature-gated scenes must self-report clearly when disabled (and how to enable the required `--features ...`).

### CLI Contract (Explicit + Stable)

The goal is (a) safe in CI/pipes and (b) tunable for maximum “wow” in a real terminal.

`demo_showcase --help` should read like a real CLI:

```text
demo_showcase — Nebula Deploy (rich_rust showcase)

USAGE:
    demo_showcase [OPTIONS]

OPTIONS:
    --list-scenes               List available scenes and exit
    --scene <name>              Run a single scene (see --list-scenes)
    --seed <u64>                Seed deterministic demo data (default: 0)
    --quick                     Reduce sleeps/runtime (CI-friendly)
    --speed <multiplier>        Animation speed multiplier (default: 1.0)

    --interactive               Force interactive mode
    --no-interactive            Disable prompts/pager/etc
    --live                      Force live refresh
    --no-live                   Disable live refresh; print snapshots
    --screen                    Use alternate screen (requires live)
    --no-screen                 Disable alternate screen

    --force-terminal            Treat stdout as a TTY (even when piped)
    --width <cols>              Override console width
    --height <rows>             Override console height
    --color-system <mode>       auto|none|standard|eight_bit|truecolor
    --emoji                     Enable emoji (default)
    --no-emoji                  Disable emoji
    --safe-box                  Use ASCII-safe box characters
    --no-safe-box               Use Unicode box characters (default)
    --links                     Enable OSC8 hyperlinks
    --no-links                  Disable OSC8 hyperlinks

    --export                    Write an HTML/SVG bundle to a temp dir
    --export-dir <path>         Write an HTML/SVG bundle to a directory

    -h, --help                  Print help and exit
```

**Export Usage**

Export captures the full demo output and writes two files:
- `demo_showcase.html` — Standalone HTML with inline CSS. Opens in any browser.
- `demo_showcase.svg` — Scalable vector graphic rendered with SVG text and shapes.

```bash
# Quick export to temp directory (prints path)
cargo run --bin demo_showcase --features showcase -- --export

# Export to specific directory
cargo run --bin demo_showcase --features showcase -- --export-dir ./output

# Recommended flags for clean export
cargo run --bin demo_showcase --features showcase -- \
    --export-dir ./output \
    --no-interactive \
    --color-system truecolor \
    --width 100 \
    --quick
```

**Viewing exported files:**
- **HTML:** Open directly in any browser. Colors and styles are preserved.
- **SVG:** Open in any modern browser (Chrome, Firefox, Safari). The SVG uses only standard
  SVG primitives (text, rects, clip paths), so it is broadly compatible.

**Defaults ("auto")**

- `interactive=auto` means: interactive only when stdout is a TTY and `TERM` is not `dumb`/`unknown`.
- `live=auto` means: `live = interactive`.
- `screen=auto` means: `screen = live && interactive` (TTY-only).
- `links=auto` means: hyperlinks only when `interactive`; override with `--links` / `--no-links`.
- `FORCE_COLOR` may force color output, but must **not** enable interactive/live behavior; use `--force-terminal` to intentionally override TTY checks.

**Safety requirements**

- If stdout is not a TTY and `--force-terminal` is not set:
  - disable live refresh and alternate screen
  - disable prompt/pager helpers
  - print static snapshots only
- No scene may require user input to terminate.
- No infinite loops; any animation must be time-bounded and/or gated on TTY.
- Unknown flags must yield a concise error plus a `--help` hint.
- `--scene` must validate known names and print an “available scenes” list on error.

**Implementation note:** keep CLI parsing dependency-light (hand-rolled; no large CLI frameworks).

---

## Troubleshooting

### Colors not showing

**Symptom:** Text prints without colors in terminal.

**Causes & Fixes:**
1. **Piped output:** Colors disabled when stdout isn't a TTY. Use `FORCE_COLOR=1` env var.
2. **Terminal doesn't support colors:** Try a modern terminal (iTerm2, Windows Terminal).
3. **TERM variable:** Ensure `TERM` is set correctly (`xterm-256color`, etc.).

### Unicode characters garbled

**Symptom:** Box characters display as `?` or mojibake.

**Fixes:**
1. Use `.ascii()` variant: `Panel::from_text("...").ascii()`
2. Set terminal encoding to UTF-8
3. Use a font with box-drawing characters (most monospace fonts have them)

### Table columns too wide/narrow

**Symptom:** Table layout doesn't fit terminal.

**Fixes:**
1. Get terminal width: `console.width()`
2. Set explicit column widths: `Column::new("...").width(20)`
3. Set min/max widths: `Column::new("...").min_width(10).max_width(40)`

### Markup not parsing

**Symptom:** `[bold]text[/]` prints literally.

**Fixes:**
1. Use `console.print()` not `console.print_plain()`
2. Check for unbalanced brackets
3. Escape literal brackets: `\[not markup\]`

### Windows console issues

**Symptom:** Escape codes visible or wrong colors on Windows.

**Fixes:**
1. Use Windows Terminal (modern) instead of cmd.exe
2. Enable virtual terminal processing: `SetConsoleMode` with `ENABLE_VIRTUAL_TERMINAL_PROCESSING`
3. rich_rust auto-detects this, but old cmd.exe may not support it

---

## Limitations

- **Input** includes single-line reads, prompts, choices and confirmation. For line editing or input history, consider crates such as `rustyline`.
- **No async:** Rendering is synchronous; wrap in `spawn_blocking` if needed
- **Live redirection:** `Live` can redirect process-wide stdout/stderr in interactive terminals (TTY-only). In piped/non-interactive contexts it stays disabled; use `live.stdout_proxy()` / `live.stderr_proxy()` for external writers. Capture has one process-wide owner; another root requesting capture receives `WouldBlock` until that owner finishes shutdown. Nested displays on the same Console share its existing capture.
- **HTML/SVG export:** Exports use Rich-style templates with corrections for literal content, Unicode cell geometry, and final-row clipping; exact byte-for-byte parity is not claimed.

---

## FAQ

**Q: How does this compare to Python Rich?**

A: rich_rust targets feature-for-feature parity with Python Rich. When behavior differs, treat it as a bug (or an explicitly documented, test-covered deviation) and track it until resolved.

**Q: Is this production-ready?**

A: It's in active development (v0.1.x). Core features work well, but the API may change. Pin your version in Cargo.toml.

**Q: Can I use this in a TUI application?**

A: rich_rust is for styled output, not interactive TUIs. For interactive apps, use `ratatui`, `cursive`, or `tui-rs` (which can potentially use rich_rust for styled text rendering).

**Q: Why not just use Python Rich via PyO3?**

A: Native Rust has no Python runtime dependency, compiles to a single binary, and avoids FFI overhead. If you're already in Rust, stay in Rust.

**Q: How do I contribute?**

A: See the "About Contributions" section below.

**Q: What's the minimum Rust version?**

A: Rust 2024 edition (nightly required currently). Check `rust-toolchain.toml` for specifics.

---

## About Contributions

Please don't take this the wrong way, but I do not accept outside contributions for any of my projects. I simply don't have the mental bandwidth to review anything, and it's my name on the thing, so I'm responsible for any problems it causes; thus, the risk-reward is highly asymmetric from my perspective. I'd also have to worry about other "stakeholders," which seems unwise for tools I mostly make for myself for free. Feel free to submit issues, and even PRs if you want to illustrate a proposed fix, but know I won't merge them directly. Instead, I'll have Claude or Codex review submissions via `gh` and independently decide whether and how to address them. Bug reports in particular are welcome. Sorry if this offends, but I want to avoid wasted time and hurt feelings. I understand this isn't in sync with the prevailing open-source ethos that seeks community contributions, but it's the only way I can move at this velocity and keep my sanity.

---

## License

MIT License (with OpenAI/Anthropic Rider). See [LICENSE](LICENSE) for details.

---

<p align="center">
  <sub>Made with Rust by <a href="https://github.com/Dicklesworthstone">Jeffrey Emanuel</a></sub>
</p>
