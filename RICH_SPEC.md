# Rich Specification for Rust Port

> **Purpose:** Complete behavioral specification extracted from Python Rich source.
> **Rule:** After reading this spec, you should NOT need the legacy Python code.
> **Status:** COMPLETE - All sections extracted

---

## Table of Contents

1. [Color System](#1-color-system)
2. [Style System](#2-style-system)
3. [Segment (Rendering Atom)](#3-segment-rendering-atom)
4. [Markup Parser](#4-markup-parser)
5. [Measurement Protocol](#5-measurement-protocol)
6. [Text Object](#6-text-object)
7. [Console](#7-console)
8. [Box Characters](#8-box-characters)
9. [Table Layout](#9-table-layout)
10. [Panel & Padding](#10-panel--padding)
11. [Alignment System](#11-alignment-system)
12. [Unicode Cell Width](#12-unicode-cell-width)
13. [Text Wrapping](#13-text-wrapping)
14. [Ratio Distribution](#14-ratio-distribution)
15. [Exclusions](#15-exclusions)
16. [Live Display System](#16-live-display-system)
17. [Layout System](#17-layout-system)
18. [Logging Handler Integration](#18-logging-handler-integration)
19. [HTML/SVG Export](#19-htmlsvg-export)

---

## 1. Color System

> Source: `rich/color.py` (621 lines), `rich/color_triplet.py`, `rich/_palettes.py`

### 1.1 Data Structures

#### ColorTriplet

NamedTuple representing RGB color components.

```rust
struct ColorTriplet {
    red: u8,        // Red component in 0-255 range
    green: u8,      // Green component in 0-255 range
    blue: u8,       // Blue component in 0-255 range
}
```

**Properties:**
- `hex()` -> String: Returns CSS-style hex format `#rrggbb` (e.g., `#FF0000`)
- `rgb()` -> String: Returns CSS-style rgb format `rgb(r,g,b)` (e.g., `rgb(255,0,0)`)
- `normalized()` -> (f64, f64, f64): Returns (red, green, blue) as floats in range 0.0-1.0

#### ColorSystem (IntEnum)

Represents the color system capability of terminals.

```rust
enum ColorSystem {
    STANDARD = 1,    // 4-bit ANSI colors (16 colors)
    EIGHT_BIT = 2,   // 8-bit colors (256 colors)
    TRUECOLOR = 3,   // 24-bit RGB colors (16 million colors)
    WINDOWS = 4,     // Windows 10+ console palette (16 colors)
}
```

#### ColorType (IntEnum)

Type of color stored in Color structure.

```rust
enum ColorType {
    DEFAULT = 0,     // Default terminal color (no RGB/number)
    STANDARD = 1,    // 4-bit ANSI standard color (0-15)
    EIGHT_BIT = 2,   // 8-bit color (0-255)
    TRUECOLOR = 3,   // 24-bit RGB color
    WINDOWS = 4,     // Windows console color (0-15)
}
```

#### Color Structure

```rust
struct Color {
    name: String,                    // Name of the color (input that was parsed)
    color_type: ColorType,           // Type of color
    number: Option<u8>,             // Color number (for STANDARD, EIGHT_BIT, WINDOWS)
    triplet: Option<ColorTriplet>,  // RGB components (for TRUECOLOR)
}
```

**Methods:**
- `system()` -> ColorSystem: Returns the native color system for this color
- `is_system_defined()` -> bool: Returns true if system is STANDARD or WINDOWS
- `is_default()` -> bool: Returns true if color_type == DEFAULT
- `get_truecolor(theme, foreground)` -> ColorTriplet: Converts color to RGB triplet
- `from_ansi(number: u8)` -> Color: Create from 8-bit ANSI number
- `from_triplet(triplet)` -> Color: Create from RGB triplet as TRUECOLOR
- `from_rgb(red, green, blue)` -> Color: Create from RGB components
- `default()` -> Color: Create default color
- `parse(color: &str)` -> Result<Color, ColorParseError>: Parse color string (cached, LRU 1024)
- `get_ansi_codes(foreground: bool)` -> Vec<String>: Get ANSI escape codes
- `downgrade(system: ColorSystem)` -> Color: Convert to lower-capability color system

### 1.2 Color Parsing

The `Color::parse()` method accepts these formats (case-insensitive):

| Format | Example | Result |
|--------|---------|--------|
| Named colors | `red`, `bright_blue` | STANDARD (0-15) or EIGHT_BIT (16-255) |
| Hex format | `#FF0000` | TRUECOLOR with RGB triplet |
| Color number | `color(196)` | STANDARD if 0-15, EIGHT_BIT if 16-255 |
| RGB format | `rgb(255,0,0)` | TRUECOLOR with RGB triplet |
| Default | `default` | ColorType::DEFAULT |

**Regex Pattern:**
```
^#([0-9a-f]{6})$|color\(([0-9]{1,3})\)$|rgb\(([\d\s,]+)\)$
```

**Parsing Rules:**
- Input is lowercased and trimmed
- Whitespace allowed in rgb() format
- Color numbers must be <= 255
- RGB components must be <= 255
- Results cached with LRU cache (max 1024 entries)

### 1.3 Color Palettes

#### STANDARD_PALETTE (16 colors)

```
Index  RGB
0      (0,     0,     0)      # Black
1      (170,   0,     0)      # Red
2      (0,     170,   0)      # Green
3      (170,   85,    0)      # Yellow
4      (0,     0,     170)    # Blue
5      (170,   0,     170)    # Magenta
6      (0,     170,   170)    # Cyan
7      (170,   170,   170)    # White
8      (85,    85,    85)     # Bright Black (Gray)
9      (255,   85,    85)     # Bright Red
10     (85,    255,   85)     # Bright Green
11     (255,   255,   85)     # Bright Yellow
12     (85,    85,    255)    # Bright Blue
13     (255,   85,    255)    # Bright Magenta
14     (85,    255,   255)    # Bright Cyan
15     (255,   255,   255)    # Bright White
```

#### EIGHT_BIT_PALETTE (256 colors)

- Indices 0-15: Same as STANDARD_PALETTE
- Indices 16-231: 6x6x6 RGB color cube (216 colors)
  - Grid: 6 levels per component (0, 95, 135, 175, 215, 255)
  - Index formula: `16 + 36 * red_index + 6 * green_index + blue_index`
- Indices 232-255: Grayscale ramp (24 shades)
  - Index 232: (8, 8, 8) ... Index 255: (238, 238, 238)

#### WINDOWS_PALETTE (16 colors)

```
Index  RGB
0      (12,    12,    12)     # Black
1      (197,   15,    31)     # Red
2      (19,    161,   14)     # Green
3      (193,   156,   0)      # Yellow
4      (0,     55,    218)    # Blue
5      (136,   23,    152)    # Magenta
6      (58,    150,   221)    # Cyan
7      (204,   204,   204)    # White
8      (118,   118,   118)    # Bright Black
9      (231,   72,    86)     # Bright Red
10     (22,    198,   12)     # Bright Green
11     (249,   241,   165)    # Bright Yellow
12     (59,    120,   255)    # Bright Blue
13     (180,   0,     158)    # Bright Magenta
14     (97,    214,   214)    # Bright Cyan
15     (242,   242,   242)    # Bright White
```

### 1.4 Color Conversion Algorithms

#### RGB to 8-bit (TRUECOLOR -> EIGHT_BIT)

**Grayscale Detection:** Convert RGB to HLS, check if saturation < 0.15:
- If grayscale, use luminance-based mapping to indices 232-255

**Color Cube Mapping:** For non-grayscale:
```
for each component in [red, green, blue]:
    if component < 95:
        quantized = component / 95
    else:
        quantized = 1 + (component - 95) / 40
    quantized_index = round(quantized)  // 0-5

color_number = 16 + 36 * red_idx + 6 * green_idx + blue_idx
```

#### RGB to Standard (-> STANDARD)

Use weighted CIE76 color distance formula:
```
red_mean = (r1 + r2) / 2
distance = sqrt(
    (((512 + red_mean) * red_diff^2) >> 8)
    + 4 * green_diff^2
    + (((767 - red_mean) * blue_diff^2) >> 8)
)
```

### 1.5 ANSI Code Generation

| ColorType | Foreground | Background |
|-----------|-----------|-----------|
| DEFAULT | ["39"] | ["49"] |
| STANDARD (0-7) | ["30"+n] | ["40"+n] |
| STANDARD (8-15) | ["82"+n] | ["92"+n] |
| EIGHT_BIT | ["38", "5", "N"] | ["48", "5", "N"] |
| TRUECOLOR | ["38", "2", "R", "G", "B"] | ["48", "2", "R", "G", "B"] |

---

## 2. Style System

> Source: `rich/style.py` (792 lines)

### 2.1 Style Data Structure

```rust
struct Style {
    color: Option<Color>,           // Foreground color
    bgcolor: Option<Color>,         // Background color
    attributes: u16,                // Bit flags for enabled attributes (13 bits)
    set_attributes: u16,            // Bit flags for which attributes are explicitly set
    link: Option<String>,           // URL for hyperlinks
    link_id: String,                // Random ID for hyperlink tracking
    meta: Option<Vec<u8>>,          // Serialized metadata
    null: bool,                     // True if this is an empty/null style
}
```

### 2.2 Style Attributes (Bitflags)

| Bit | Attribute    | SGR Code | Meaning |
|-----|--------------|----------|---------|
| 0   | bold         | 1        | Bold/bright text |
| 1   | dim          | 2        | Dim/faint text |
| 2   | italic       | 3        | Italic text |
| 3   | underline    | 4        | Single underline |
| 4   | blink        | 5        | Blinking text (slow) |
| 5   | blink2       | 6        | Fast blinking text |
| 6   | reverse      | 7        | Reverse video |
| 7   | conceal      | 8        | Concealed/hidden text |
| 8   | strike       | 9        | Strikethrough text |
| 9   | underline2   | 21       | Double underline |
| 10  | frame        | 51       | Framed text |
| 11  | encircle     | 52       | Encircled text |
| 12  | overline     | 53       | Overlined text |

**Attribute Aliases for Parsing:**
```
bold -> "bold", "b"
dim -> "dim", "d"
italic -> "italic", "i"
underline -> "underline", "u"
reverse -> "reverse", "r"
conceal -> "conceal", "c"
strike -> "strike", "s"
underline2 -> "underline2", "uu"
overline -> "overline", "o"
```

### 2.3 Style Parsing

Supported style string formats:

| Format | Example | Result |
|--------|---------|--------|
| Empty/Null | `""` or `"none"` | NULL_STYLE |
| Attribute | `"bold"`, `"italic"` | Enable attribute |
| Negative | `"not bold"` | Disable attribute |
| Color | `"red"`, `"#ff0000"` | Set foreground |
| Background | `"on red"`, `"on #ff0000"` | Set background |
| Link | `"link https://..."` | Set hyperlink |
| Combined | `"bold red on white"` | Multiple properties |

### 2.4 Style Combination Logic (`style1 + style2`)

```rust
fn combine(self, other: Style) -> Style {
    if other.is_null() { return self; }
    if self.is_null() { return other; }

    Style {
        color: other.color.or(self.color),
        bgcolor: other.bgcolor.or(self.bgcolor),
        attributes: (self.attributes & !other.set_attributes)
                  | (other.attributes & other.set_attributes),
        set_attributes: self.set_attributes | other.set_attributes,
        link: other.link.or(self.link),
        meta: merge(self.meta, other.meta),  // other overwrites
    }
}
```

**Rules:**
1. `style2.color` overrides if set, else keep `style1.color`
2. `style2.bgcolor` overrides if set, else keep `style1.bgcolor`
3. For attributes: if `style2.set_attributes[bit] == 1`, use `style2.attributes[bit]`
4. `style2.link` overrides if set

### 2.5 ANSI Code Generation

```rust
fn make_ansi_codes(&self, color_system: ColorSystem) -> String {
    let mut codes = Vec::new();

    // Enabled attributes
    for (bit, sgr) in STYLE_MAP {
        if self.attributes & self.set_attributes & (1 << bit) != 0 {
            codes.push(sgr);
        }
    }

    // Foreground color
    if let Some(color) = &self.color {
        codes.extend(color.downgrade(color_system).get_ansi_codes(true));
    }

    // Background color
    if let Some(bgcolor) = &self.bgcolor {
        codes.extend(bgcolor.downgrade(color_system).get_ansi_codes(false));
    }

    codes.join(";")
}
```

Final ANSI sequence: `"\x1b[" + codes + "m" + text + "\x1b[0m"`

### 2.6 Hyperlink Support

OSC 8 hyperlink protocol:
```
"\x1b]8;id={link_id};{url}\x1b\\{text}\x1b]8;;\x1b\\"
```

### 2.7 StyleStack

```rust
struct StyleStack {
    stack: Vec<Style>,
}

impl StyleStack {
    fn new(default: Style) -> Self { Self { stack: vec![default] } }
    fn current(&self) -> &Style { self.stack.last().unwrap() }
    fn push(&mut self, style: Style) {
        self.stack.push(self.current().clone() + style);
    }
    fn pop(&mut self) -> &Style {
        self.stack.pop();
        self.current()
    }
}
```

---

## 3. Segment (Rendering Atom)

> Source: `rich/segment.py` (752 lines)

### 3.1 ControlType Enum

```rust
enum ControlType {
    BELL = 1,
    CARRIAGE_RETURN = 2,
    HOME = 3,
    CLEAR = 4,
    SHOW_CURSOR = 5,
    HIDE_CURSOR = 6,
    ENABLE_ALT_SCREEN = 7,
    DISABLE_ALT_SCREEN = 8,
    CURSOR_UP = 9,
    CURSOR_DOWN = 10,
    CURSOR_FORWARD = 11,
    CURSOR_BACKWARD = 12,
    CURSOR_MOVE_TO_COLUMN = 13,
    CURSOR_MOVE_TO = 14,
    ERASE_IN_LINE = 15,
    SET_WINDOW_TITLE = 16,
}
```

### 3.2 Segment Structure

```rust
struct Segment {
    text: String,
    style: Option<Style>,
    control: Option<Vec<ControlCode>>,
}

impl Segment {
    fn cell_length(&self) -> usize {
        if self.control.is_some() { 0 } else { cell_len(&self.text) }
    }

    fn is_control(&self) -> bool {
        self.control.is_some()
    }
}
```

### 3.3 Segment Operations

#### Line Creation
```rust
fn line() -> Segment { Segment { text: "\n".into(), style: None, control: None } }
```

#### Style Application
```rust
fn apply_style(segments: impl Iterator<Item=Segment>, style: Option<Style>, post_style: Option<Style>) -> impl Iterator<Item=Segment>
```
- If style provided: applies `style + segment.style`
- If post_style provided: applies `segment.style + post_style`

#### Line Splitting
```rust
fn split_lines(segments: impl Iterator<Item=Segment>) -> impl Iterator<Item=Vec<Segment>>
```
Splits at newline characters. Each yielded Vec is one line (excluding newline).

#### Line Length Adjustment
```rust
fn adjust_line_length(line: Vec<Segment>, length: usize, style: Option<Style>, pad: bool) -> Vec<Segment>
```
- If line shorter than length and pad=true: appends padding
- If line longer: truncates (may split segments)
- Control segments never truncated
- A cell split through a double-width character replaces each half with a space
  carrying the original style and hyperlink. This keeps cropped and divided
  regions at their exact requested widths.
- Combining marks stay attached to the last visible cell across style boundaries;
  marks belonging to discarded visible text are excluded.

#### Simplification
```rust
fn simplify(segments: impl Iterator<Item=Segment>) -> impl Iterator<Item=Segment>
```
Merges contiguous segments with identical styles.

#### Division
```rust
fn divide(segments: impl Iterator<Item=Segment>, cuts: impl Iterator<Item=usize>) -> impl Iterator<Item=Vec<Segment>>
```
Divides segments at specified cell positions.

#### Alignment Methods
```rust
fn align_top(lines: Vec<Vec<Segment>>, width: usize, height: usize, style: Style) -> Vec<Vec<Segment>>
fn align_bottom(lines: Vec<Vec<Segment>>, width: usize, height: usize, style: Style) -> Vec<Vec<Segment>>
fn align_middle(lines: Vec<Vec<Segment>>, width: usize, height: usize, style: Style) -> Vec<Vec<Segment>>
```

---

## 4. Markup Parser

> Source: `rich/markup.py` (251 lines)

### 4.1 Markup Syntax

```
[tag_name]text[/tag_name]     # Basic tag
[/]                            # Close most recent tag
[tag=parameter]text[/tag]      # Tag with parameter
[bold red]text[/]              # Multiple styles
[@handler(args)]text[/@handler] # Metadata tag
```

**Tag Name Rules:**
- Must start with: `a-z`, `#`, `@`, or `/`
- Cannot contain `[` or `]`

### 4.2 Regex Patterns

**Main tag pattern:**
```regex
((\\*)\[([a-z#/@][^[]*?)])
```
- Group 1: Full match including escapes
- Group 2: Leading backslashes
- Group 3: Tag content

**Handler pattern:**
```regex
^([\w.]*?)(\(.*?\))?$
```

### 4.3 Parsing Algorithm

```rust
fn render(markup: &str) -> Text {
    // Optimization: if no '[', return plain text
    if !markup.contains('[') {
        return Text::new(markup);
    }

    let mut text = Text::new();
    let mut style_stack: Vec<(usize, Tag)> = Vec::new();

    for (position, plain_text, tag) in parse(markup) {
        if let Some(plain) = plain_text {
            // Replace escaped brackets
            let unescaped = plain.replace("\\[", "[");
            text.append(&unescaped);
        }

        if let Some(tag) = tag {
            if !tag.name.starts_with('/') {
                // Opening tag
                style_stack.push((text.len(), tag));
            } else {
                // Closing tag
                let style_name = &tag.name[1..].trim();
                let (start, open_tag) = if style_name.is_empty() {
                    // Implicit close [/]
                    style_stack.pop().ok_or(MarkupError)?
                } else {
                    // Explicit close [/name]
                    pop_matching(&mut style_stack, style_name)?
                };
                text.add_span(start, text.len(), &open_tag);
            }
        }
    }

    // Auto-close unclosed tags
    while let Some((start, tag)) = style_stack.pop() {
        text.add_span(start, text.len(), &tag);
    }

    text
}
```

### 4.4 Escape Sequences

| Input | Output |
|-------|--------|
| `\[` | Literal `[` |
| `\\[tag]` | Literal `\` + tag applied |
| `\\\[tag]` | Literal `\[tag]` (escaped) |

### 4.5 Tag Nesting

- Tags can nest arbitrarily deep
- `[/]` closes most recent tag (LIFO)
- `[/name]` closes specific tag (searches stack)
- Unclosed tags auto-close at end

### 4.6 Error Conditions

| Error | Message |
|-------|---------|
| `[/]` with empty stack | "closing tag '[/]' has nothing to close" |
| `[/name]` not found | "closing tag '[/name]' doesn't match any open tag" |

---

## 5. Measurement Protocol

> Source: `rich/measure.py` (151 lines)

### 5.1 Measurement Structure

```rust
struct Measurement {
    minimum: usize,  // Minimum cells required
    maximum: usize,  // Maximum cells required
}

impl Measurement {
    fn span(&self) -> usize { self.maximum - self.minimum }

    fn normalize(&self) -> Self {
        let min = self.minimum.min(self.maximum).max(0);
        let max = self.maximum.max(self.minimum).max(0);
        Measurement { minimum: min, maximum: max }
    }

    fn with_maximum(&self, width: usize) -> Self {
        Measurement {
            minimum: self.minimum.min(width),
            maximum: self.maximum.min(width),
        }
    }

    fn with_minimum(&self, width: usize) -> Self {
        let width = width.max(0);
        Measurement {
            minimum: self.minimum.max(width),
            maximum: self.maximum.max(width),
        }
    }

    fn clamp(&self, min_width: Option<usize>, max_width: Option<usize>) -> Self {
        let mut m = *self;
        if let Some(min) = min_width { m = m.with_minimum(min); }
        if let Some(max) = max_width { m = m.with_maximum(max); }
        m
    }
}
```

### 5.2 Measurement.get()

```rust
fn get(console: &Console, options: &ConsoleOptions, renderable: &dyn Renderable) -> Measurement {
    let max_width = options.max_width;
    if max_width < 1 { return Measurement { minimum: 0, maximum: 0 }; }

    if let Some(measure_fn) = renderable.rich_measure() {
        measure_fn(console, options)
            .normalize()
            .with_maximum(max_width)
            .normalize()
    } else {
        Measurement { minimum: 0, maximum: max_width }
    }
}
```

### 5.3 measure_renderables()

```rust
fn measure_renderables(console: &Console, options: &ConsoleOptions, renderables: &[&dyn Renderable]) -> Measurement {
    if renderables.is_empty() {
        return Measurement { minimum: 0, maximum: 0 };
    }

    let measurements: Vec<_> = renderables.iter()
        .map(|r| Measurement::get(console, options, *r))
        .collect();

    Measurement {
        minimum: measurements.iter().map(|m| m.minimum).max().unwrap(),
        maximum: measurements.iter().map(|m| m.maximum).max().unwrap(),
    }
}
```

**Aggregation Rules:**
- Combined minimum = max of all minimums (tightest constraint)
- Combined maximum = max of all maximums (most flexible)

---

Rust provides built-in RichMeasure implementations for Text, str/String, Table,
Panel, and responsive panels with measurable children. Text reports longest-word and
natural-line widths using terminal cell positions, including tabs. String
measurement follows the active markup and emoji settings without invoking
highlighters. Panel measurements account for padding, border captions, explicit
widths, and the parent allocation. `Panel::with_measurable` also uses the child
measurement before drawing a nonexpanding panel, allowing nested expanding
widgets to fit naturally without speculative rendering. Existing measured
Padding, Align, Constrain, Tree, and Columns paths can consume these built-ins.

References, Box, Rc, and Arc forward Renderable and RichMeasure to their
contents, including unsized strings and trait objects. Rendering preserves
borrowed segments and forwards the active Console/options exactly once;
measurement never renders the child. These implementations require no extra
Clone, Send, Sync, or static lifetime bounds. Shared layouts can therefore
retain worker-updatable ownership while being held by Live.

`Constrain<R>` keeps its concrete or borrowed child type and is Send + Sync
whenever that child is. `new_measurable` retains natural width measurements;
`new_boxed` preserves trait-object lifetime and thread-safety bounds. Narrowed
render and measurement options agree on maximum width, clamp the minimum, and
update the reported region width. A `None` limit passes rendering options
through unchanged. Regression coverage includes borrowed styled text, local
non-Send objects, Panels/Columns/Groups/Trees, and owned Live/Layout/Table use.

## 6. Text Object

> Source: `rich/text.py` (1361 lines)

The Rust implementation in `src/text.rs` and `src/markup/mod.rs` retains style
definitions from ordinary markup and `Span::named` until Console rendering.
Later spans still override earlier ones; explicit hyperlink overlays remain
above their named definitions. Missing names do not reuse another console's
cached style. `Text::render` uses the standalone fallback, whereas
`render_with_console` resolves current names without mutating the text.
`markup::render_with_style_resolver` parses a fixed snapshot, and
`Text::resolve_styles` explicitly freezes existing names. Concrete `Style` values
and ANSI-decoded spans are never reinterpreted as theme names.

Named metadata survives slicing, wrapping, case conversion, padding, joining and
markup encoding. `RegexHighlighter` and its built-in token highlighters retain
semantic names, including currently undefined captures, with the highlighting
console's style as a standalone fallback. Construct public spans with `Span::new`
or `Span::named`, and copy ranges with `Span::with_range`; the structural sketches
below omit private deferred metadata and are not public struct-literal APIs.

### 6.1 Text Data Structure

```rust
/// Justify method for text alignment
enum JustifyMethod {
    Default,  // Use console default
    Left,
    Center,
    Right,
    Full,     // Justify to fill width
}

/// Overflow handling method
enum OverflowMethod {
    Fold,     // Fold onto next line (default)
    Crop,     // Crop at boundary
    Ellipsis, // Show "..." at truncation
    Ignore,   // No overflow handling
}

/// A span of styled text (indices are CHARACTER offsets, not byte offsets)
struct Span {
    start: usize,   // Start character index (inclusive)
    end: usize,     // End character index (exclusive)
    style: Style,   // Style to apply
}

/// Rich text with spans
struct Text {
    plain: String,           // Plain text content (String of text pieces joined)
    spans: Vec<Span>,        // List of style spans
    length: usize,           // Cached character length
    style: Style,            // Base style for entire text
    justify: JustifyMethod,
    overflow: OverflowMethod,
    no_wrap: bool,           // Disable wrapping
    end: String,             // String to append after text (default "\n")
    tab_size: usize,         // Tab expansion size (default 8)
}
```

### 6.2 Span Management

**Span Invariants:**
- `start <= end`
- Spans can overlap (later spans take precedence in rendering)
- Indices are character positions, NOT byte positions

**Key Methods:**

```rust
impl Span {
    /// Right-adjust span by offset
    fn move_right(&self, offset: usize, max: usize) -> Span {
        Span {
            start: (self.start + offset).min(max),
            end: (self.end + offset).min(max),
            style: self.style.clone(),
        }
    }

    /// Split span at position
    fn split(&self, offset: usize) -> (Span, Span) {
        (
            Span { start: self.start, end: self.start + offset, style: self.style.clone() },
            Span { start: self.start + offset, end: self.end, style: self.style.clone() },
        )
    }
}
```

### 6.3 Text Manipulation Methods

```rust
impl Text {
    /// Create from plain string
    fn new(text: &str) -> Self;

    /// Create from markup string (parses [tags])
    fn from_markup(markup: &str) -> Self;

    /// Append plain text
    fn append(&mut self, text: &str);

    /// Append another Text object (merges spans)
    fn append_text(&mut self, text: &Text);

    /// Apply style to range
    fn stylize(&mut self, start: usize, end: usize, style: Style);

    /// Highlight text matching regex with style
    fn highlight_regex(&mut self, pattern: &str, style: Style);

    /// Highlight text matching string with style
    fn highlight_words(&mut self, words: &[&str], style: Style, case_sensitive: bool);

    /// Truncate to max width, adding suffix if needed
    fn truncate(&mut self, max_width: usize, overflow: OverflowMethod, pad: bool);

    /// Pad text to width
    fn pad(&mut self, width: usize, align: JustifyMethod);

    /// Split styled text at nonoverlapping literal separators
    fn split(&self, separator: &str) -> Vec<Text>;
    fn split_with_options(&self, separator: &str, options: SplitOptions) -> Vec<Text>;

    /// Split at newlines and retain a final empty line
    fn split_lines(&self) -> Vec<Text>;

    /// Get substring as new Text (preserves styles)
    fn slice(&self, start: usize, end: usize) -> Text;
}
```

### 6.4 Text Division Algorithm (CRITICAL)

The `divide()` method splits Text at specified cut points while preserving spans.

```rust
/// Divide text into parts at specified character offsets
fn divide(&self, offsets: &[usize]) -> Vec<Text> {
    if offsets.is_empty() {
        return vec![self.clone()];
    }

    let text_length = self.length;
    let mut result = Vec::with_capacity(offsets.len());

    // For each span, distribute to appropriate output divisions
    for span in &self.spans {
        // Use binary search to find which divisions this span overlaps
        let lower = match offsets.binary_search(&span.start) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let upper = match offsets.binary_search(&span.end) {
            Ok(i) => i,
            Err(i) => i,
        };

        // Span may appear in multiple divisions
        for div_idx in lower..=upper {
            let div_start = if div_idx == 0 { 0 } else { offsets[div_idx - 1] };
            let div_end = offsets.get(div_idx).copied().unwrap_or(text_length);

            // Calculate span position relative to division
            let rel_start = span.start.saturating_sub(div_start);
            let rel_end = span.end.min(div_end).saturating_sub(div_start);

            if rel_start < rel_end {
                // Add adjusted span to this division
                result[div_idx].spans.push(Span {
                    start: rel_start,
                    end: rel_end,
                    style: span.style.clone(),
                });
            }
        }
    }

    result
}
```

### 6.5 Text Rendering to Segments

```rust
/// Render Text to iterator of Segments
fn render(&self, console: &Console, end: &str) -> Vec<Segment> {
    // Style combination cache for performance
    let mut style_cache: HashMap<usize, Style> = HashMap::new();

    let null_style = Style::null();
    let enumerated_spans: Vec<(usize, &Span)> = self.spans.iter().enumerate().collect();

    let mut result = Vec::new();

    // Build a map: character position -> list of (span_index, is_start)
    let mut events: BTreeMap<usize, Vec<(usize, bool)>> = BTreeMap::new();
    for (idx, span) in &enumerated_spans {
        events.entry(span.start).or_default().push((*idx, true));  // start
        events.entry(span.end).or_default().push((*idx, false));   // end
    }

    // Walk through text, tracking active spans via stack
    let mut active_spans: Vec<usize> = Vec::new();  // Stack of span indices
    let mut pos = 0;
    let chars: Vec<char> = self.plain.chars().collect();

    for (event_pos, span_events) in events {
        // Emit text before this event
        if event_pos > pos {
            let text: String = chars[pos..event_pos].iter().collect();
            let style = compute_combined_style(&active_spans, &enumerated_spans, &self.style, &mut style_cache);
            result.push(Segment { text, style: Some(style), control: None });
            pos = event_pos;
        }

        // Process events (ends before starts for correct nesting)
        for (span_idx, is_start) in span_events {
            if is_start {
                active_spans.push(span_idx);
            } else {
                active_spans.retain(|&x| x != span_idx);
            }
        }
    }

    // Emit remaining text
    if pos < chars.len() {
        let text: String = chars[pos..].iter().collect();
        let style = compute_combined_style(&active_spans, &enumerated_spans, &self.style, &mut style_cache);
        result.push(Segment { text, style: Some(style), control: None });
    }

    // Append end string
    if !end.is_empty() {
        result.push(Segment { text: end.to_string(), style: None, control: None });
    }

    result
}

/// Combine styles from active spans (stack-based, later spans override)
fn compute_combined_style(
    active_spans: &[usize],
    spans: &[(usize, &Span)],
    base_style: &Style,
    cache: &mut HashMap<usize, Style>,
) -> Style {
    // Create cache key from active span indices
    let cache_key = hash(active_spans);
    if let Some(cached) = cache.get(&cache_key) {
        return cached.clone();
    }

    let mut combined = base_style.clone();
    for &span_idx in active_spans {
        combined = combined + spans[span_idx].1.style.clone();
    }

    cache.insert(cache_key, combined.clone());
    combined
}
```

### 6.6 Text Wrapping

Prose folding may discard excess whitespace at a line break. Discarded characters
must not consume cells or establish break points on the following line. For
example, `a   bc` at width 2 wraps to `a ` and `bc`, including when the spaces
come from tab expansion. Styles and source span positions remain attached to
the retained characters; literal whitespace-preserving folding is separate.

```rust
/// Wrap text to fit within width
fn wrap(
    &self,
    console: &Console,
    width: usize,
    justify: JustifyMethod,
    overflow: OverflowMethod,
    tab_size: usize,
    no_wrap: bool,
) -> Vec<Text> {
    // Expand tabs first
    let expanded = self.expand_tabs(tab_size);

    // If no_wrap or width is huge, return as single line
    if no_wrap || width >= expanded.cell_len() {
        return vec![expanded];
    }

    let mut lines = Vec::new();

    for line in expanded.split_lines(false) {
        if line.cell_len() <= width {
            lines.push(line);
        } else {
            // Need to wrap this line
            match overflow {
                OverflowMethod::Fold => {
                    lines.extend(wrap_fold(&line, width));
                }
                OverflowMethod::Crop | OverflowMethod::Ellipsis => {
                    // Keep fitting words and move each oversized word onto
                    // its own row before applying the overflow policy.
                    lines.extend(line.wrap_without_folding_words(width));
                }
                OverflowMethod::Ignore => {
                    lines.push(line);
                }
            }
        }
    }

    // Apply justification
    for line in &mut lines {
        line.apply_justify(justify, width);
    }

    lines
}
```

---

Rust Text full justification expands interword spaces only on nonfinal
soft-wrapped lines. Explicit newlines reset the paragraph; final lines retain
natural spacing. Remainder cells are assigned from the rightmost gap. Word spans
survive the rewrite; a gap inherits a shared adjacent style, including links,
when both neighboring words agree, otherwise it uses the base style. Tab
expansion uses terminal cell positions and remaps character-indexed spans.
Table columns forward their justification before wrapping. Markdown's
`justify` setting applies to paragraphs and prose inside lists and blockquotes,
while headings, code blocks, and table cells retain their separate layout rules.

The Rust `Renderable` adapter bounds Text layout when `ConsoleOptions::height`
and `max_height` yield a finite explicit height. It expands source characters and
tabs on demand, preserving source span coordinates, overlapping style precedence,
hyperlinks and paragraph-aware justification. Ordinary and whitespace-preserving
folding retain only visible rows and required lookahead; discarded tab runs do
not require allocating their spaces. Crop and ellipsis keep whole-word wrapping,
crop insignificant trailing whitespace before justification, and preserve later
words after a truncated token. They may scan a complete visible or lookahead word
while retaining only its needed prefix. `Ignore` emits complete visible logical
lines. `max_height` without an explicit height leaves output scrollable, and
public `Text::wrap` retains its full-input behavior. The public bounded Text
regressions in `tests/e2e_text.rs` exercise these contracts.

## 7. Console

> Source: `rich/console.py` (2680 lines)

Rust highlighters add style spans to an existing `Text` using character offsets;
they preserve its source text and unrelated styles and hyperlinks. The default
`ReprHighlighter` recognizes literal square brackets, braces and parentheses,
and quoted-string starts exclude preceding Unicode word characters and
backslashes. `JsonHighlighter`, available without optional features, consumes
strings as whole tokens, applies `json.key` over strings followed by JSON
whitespace and a colon, and recognizes braces, booleans, null, and JSON decimal
and exponent numbers. It highlights raw snippets without parsing or validating
them. Console and RichLogger can select it independently; theme lookup occurs
through the active Console on each highlighting call.

`ISO8601Highlighter` also works without optional features. Its shared expressions
match the complete input against Python Rich 13.9.4's supported date, time,
zone, and timestamp forms, including an optional final LF. It preserves
`iso8601.date`, `time`, and `timezone` captures followed by more specific
component styles. Basic/extended separator rules, ordinal/week dates, expanded
years, fractions, and upstream component names (`frac`, `ms`, `hyphen`) are
retained. Numeric ranges are lexical checks: invalid calendar dates can still
highlight. Embedded timestamps, leap seconds, `24:00`, comma fractions, and
basic T-separated timestamps are not supported. Existing styles and links
survive; scoped Console themes are resolved on each call.

### 7.1 ConsoleDimensions

Rust exposes runtime width and height overrides through `Console::set_width`,
`set_height`, and `set_size`, all callable through a shared Console. An unset
axis uses current terminal detection or the existing default; zero stays zero.
`set_size(Some(ConsoleDimensions))` changes both axes atomically and `None`
clears both. `size` and `options` copy one coherent override pair before terminal
queries or rendering. Changes invalidate an active Live driver's prepared frames
after releasing the dimensions lock. Region paints also capture a dimension
revision and return `Interrupted` after an intervening change, even if the size
has since been restored. Setters do not write output or refresh automatically.
Callers redraw the full layout after a viewport change before repainting panes.

An OS query failure falls back to positive 16-bit `COLUMNS` and `LINES`
values independently, with the usual 80 and 24 defaults. A successful
terminal query retains precedence, including a partially sized PTY.
Unix uses the native window query to avoid starting subprocesses per record.

```rust
struct ConsoleDimensions {
    width: usize,   // Console width in cells
    height: usize,  // Console height in rows
}
```

### 7.2 ConsoleOptions Data Structure

```rust
/// Options passed to renderables during rendering
struct ConsoleOptions {
    size: ConsoleDimensions,          // Terminal dimensions
    legacy_windows: bool,             // Using legacy Windows console
    min_width: usize,                 // Minimum width constraint
    max_width: usize,                 // Maximum width constraint
    is_terminal: bool,                // Output is a terminal (vs file/pipe)
    encoding: String,                 // Output encoding (e.g., "utf-8")
    max_height: usize,                // Viewport height; caps explicit allocation
    justify: Option<JustifyMethod>,   // Default justification
    overflow: Option<OverflowMethod>, // Default overflow handling
    no_wrap: Option<bool>,            // Default no_wrap setting
    highlight: Option<bool>,          // Enable highlighting
    markup: Option<bool>,             // Parse markup in strings
    height: Option<usize>,            // Explicit height override
    height_limit: Option<usize>,      // Visible prefix without filling a box
}

impl ConsoleOptions {
    /// Create new options with different max_width
    fn update_width(&self, width: usize) -> Self {
        ConsoleOptions {
            max_width: width.min(self.max_width),
            ..self.clone()
        }
    }

    /// Create options for rendering within container (reduces width)
    fn update_dimensions(&self, width: usize, height: usize) -> Self {
        ConsoleOptions {
            max_width: width.min(self.max_width),
            height: Some(height),
            ..self.clone()
        }
    }
}
```

### 7.3 Console Structure

The Rust adapter distinguishes allocation from a visible prefix. An explicit
`height` allocates up to `max_height` rows. Independent `height_limit` clips output
without changing `size`, `max_height`, natural child height or layout split
positions. `render_height_limit()` combines both constraints when present and
returns `None` when output may scroll; `render_height()` uses `usize::MAX` for that
unbounded case. `update_height_limit` preserves the existing allocation.

Group, Columns and Tree clear the child's exact allocation while forwarding the
remaining prefix. Text and the Markdown, Syntax and JSON adapters consume this
budget before retaining rows. Panel and Padding reserve only preceding decoration
when passing a prefix inward; a hidden bottom border is not inserted early.
Console row composition fills only explicit allocations. Layout divides its
complete canvas before rendering intersecting child regions, and Screen retains
its alignment canvas. Zero budgets return before child rendering.

Width measurement remains independent of the visible prefix. Unmeasured fitting
wrappers, horizontal/vertical alignment and Table cell alignment retain the
natural geometry they need before cropping. Hidden source parsing, Debug
formatting and those geometry passes are not bounded by the output budget.

```rust
struct Console {
    // Configuration
    color_system: Option<ColorSystem>,  // None = auto-detect
    force_terminal: Option<bool>,       // Force terminal mode
    force_interactive: Option<bool>,    // Override animation and prompt policy
    tab_size: usize,                    // Tab expansion (default 8)
    record: bool,                       // Buffer output for export
    markup: bool,                       // Parse markup by default
    emoji: bool,                        // Enable emoji rendering
    highlight: bool,                    // Enable syntax highlighting
    width: Option<usize>,               // Override width
    height: Option<usize>,              // Override height
    safe_box: bool,                     // Use ASCII-safe box chars

    // State
    file: Box<dyn Write>,               // Output stream
    buffer: Vec<Segment>,               // Recording buffer
    is_terminal: bool,                  // Cached terminal detection
    encoding: String,                   // Output encoding
}
```

### 7.4 Color System Detection

```rust
fn detect_color_system() -> Option<ColorSystem> {
    // Check NO_COLOR env var (https://no-color.org/)
    if std::env::var("NO_COLOR").is_ok_and(|value| !value.is_empty()) {
        return None;
    }

    // Check COLORTERM for truecolor
    if let Ok(colorterm) = std::env::var("COLORTERM") {
        if colorterm == "truecolor" || colorterm == "24bit" {
            return Some(ColorSystem::TRUECOLOR);
        }
    }

    // Check TERM for 256 color support
    if let Ok(term) = std::env::var("TERM") {
        if term.contains("256color") || term.contains("256") {
            return Some(ColorSystem::EIGHT_BIT);
        }
        if term == "dumb" {
            return None;
        }
    }

    // Default to standard colors if terminal
    Some(ColorSystem::STANDARD)
}
```

The Rust Console builder distinguishes automatic color detection, explicit
disabled styling, and an explicit color system. `no_color()` disables ANSI
colors, attributes, and hyperlinks; it does not change terminal status.
The last explicit `no_color()` or `color_system(...)` choice wins, regardless
of `force_terminal(...)` call ordering. Automatic detection respects a nonempty
`NO_COLOR`; explicit color systems retain precedence over detection.

`ConsoleBuilder::force_interactive(bool)` overrides animation and prompt policy
independently of terminal/color detection. With `false`, Live skips intermediate
frames and workers, nontransient final output retains styling, Status prints once
per start, prompts validate defaults without reading, and Pager uses ordinary
Console output. Missing prompt defaults return `NotInteractive`. Explicitly
disabled interaction emits no Live cursor cleanup commands. With `true`, supplied
prompt readers and interactive updates are enabled; terminal controls and Live
stdio capture still require terminal output, and hidden password input still
requires real terminal stdin. Without an override, animations require a non-dumb
terminal while existing line-oriented prompts continue to accept dumb terminals.

Structured control segments are encoded only for terminal Consoles. Built-in
clear, clear-line, title, bell, cursor, and alternate-screen helpers additionally
require an interactive (non-dumb) terminal. They share scoped capture and
recording behavior with formatted output, while bypassing user render hooks.
Title output strips control characters. Captured screen commands do not update
the physical alternate-screen generation; raw `terminal::control` writer
functions still emit their commands unconditionally.

### 7.5 Rendering Pipeline

```rust
impl Console {
    /// Main print method
    fn print(&mut self, renderable: impl Renderable, options: PrintOptions) {
        // 1. Collect all renderables
        let renderables = self.collect_renderables(renderable);

        // 2. Create console options
        let console_options = self.make_options();

        // 3. Render to segments
        let segments = self.render(renderables, &console_options);

        // 4. Write or buffer
        if self.record {
            self.buffer.extend(segments);
        } else {
            self.write_segments(segments);
        }
    }

    /// Collect renderables, handling strings and conversions
    fn collect_renderables(&self, obj: impl Renderable) -> Vec<Box<dyn Renderable>> {
        // If object implements __rich_console__, use it
        // If object implements __rich__, convert to Text
        // If string, convert to Text (with optional markup parsing)
    }

    /// Render all objects to flat segment list
    fn render(&self, renderables: Vec<Box<dyn Renderable>>, options: &ConsoleOptions) -> Vec<Segment> {
        let mut result = Vec::new();

        for renderable in renderables {
            // Call rich_console to get segments/nested renderables
            for item in renderable.rich_console(self, options) {
                match item {
                    RenderItem::Segment(seg) => result.push(seg),
                    RenderItem::Renderable(nested) => {
                        // Recursive render
                        result.extend(self.render(vec![nested], options));
                    }
                }
            }
        }

        result
    }

    /// Write segments to output with ANSI codes
    fn write_segments(&mut self, segments: Vec<Segment>) {
        let mut current_style = Style::null();
        let color_system = self.color_system.unwrap_or(ColorSystem::STANDARD);

        for segment in segments {
            if segment.is_control() {
                // Handle control codes
                self.write_control(&segment);
                continue;
            }

            let style = segment.style.unwrap_or_default();

            // Generate style transition
            if style != current_style {
                // Reset then apply new style
                if !current_style.is_null() {
                    write!(self.file, "\x1b[0m").ok();
                }
                if !style.is_null() {
                    let codes = style.make_ansi_codes(color_system);
                    write!(self.file, "\x1b[{}m", codes).ok();
                }
                current_style = style;
            }

            // Write text
            write!(self.file, "{}", segment.text).ok();
        }

        // Reset at end
        if !current_style.is_null() {
            write!(self.file, "\x1b[0m").ok();
        }
    }
}
```

### 7.6 render_lines Helper

```rust
/// Render to list of lines, each line being a list of segments
fn render_lines(
    &self,
    renderable: &dyn Renderable,
    options: &ConsoleOptions,
    style: Option<&Style>,
    pad: bool,
    new_lines: bool,
) -> Vec<Vec<Segment>> {
    let segments = self.render(vec![renderable], options);

    // Split into lines
    let mut lines = Segment::split_lines(segments.into_iter());

    // Adjust each line to width
    if pad || options.max_width > 0 {
        for line in &mut lines {
            *line = Segment::adjust_line_length(
                std::mem::take(line),
                options.max_width,
                style.cloned(),
                pad,
            );
        }
    }

    // Add newlines if requested
    if new_lines {
        for line in &mut lines {
            line.push(Segment::line());
        }
    }

    lines
}
```

---

The Rust string and prepared-Text print paths use the same width-aware Text
renderer. Ordinary output wraps at the active console width and may scroll
vertically. A per-print width can narrow the viewport. String tabs use the
console setting; prepared Text retains its own formatting, tab size, and end
string. The end string is appended once after rendering. Soft-wrap mode defaults
to no synthetic wrapping and ignored overflow, while explicit no-wrap/overflow
options take precedence. Outside soft-wrap mode, explicit cropping clips completed
lines. Render hooks
run after formatting, and capture records the segments that are written.

`Console::print_items` collects adjacent strings and prepared Text into one
run before wrapping. Each string is parsed and highlighted independently.
The separator is literal, and each run receives one terminator. A renderable
ends the current run, receives the per-call layout options, and supplies its
own segments and line endings. Cropping and base style apply to the assembled
output, which passes through the hooks and writer once.

`Console::log_items` uses the same inline layout with the timestamp, literal
source location and level joined to the first text run. A leading block puts
the header on its own line. Each nonempty text block without a final newline
gets one so adjacent blocks and later records stay separate. The whole record
is routed once. `LogOptions::with_caller` captures the file and line at the
builder call. The `try_log` and `try_log_items` families return write and
flush failures with the same capture and batch behavior as `try_print`.

Explicit-writer print methods apply ordinary render hooks and recording to the
supplied destination. They do not prepare active Live frames, invoke Live render
factories, or update the physical display's cursor geometry. Scoped captures and
batches continue to route only the Console's own output; explicit destinations
remain independent and propagate their own write/flush failures. The next Live
refresh uses the shape of the frame actually written to the Console's writer.

`Console::try_print`, `try_print_with_options`, `try_print_text`,
`try_print_segments`, `try_print_renderable`, `try_print_items`,
`try_print_items_with_options`, `try_print_cast`, `try_print_cast_with_options`,
`try_print_exception`, and `try_print_error` return `io::Result<()>` for the Console's own
destination. They use the same formatting and physical-output path as the
infallible convenience methods, which delegate to them. Writer and flush failures
propagate after the existing hook, recording and Live handling. Scoped captures
return success after accepting segments without touching the physical writer;
batched prints return success after buffering, while the outermost `batch`
reports delivery failure. These methods do not change explicit-writer routing.

Error reports preserve the normal literal-text and source-chain behavior,
including borrowed error values. A failed print is not automatically replayed
by a later call, even if a writer accepted a prefix before failing. Renderable
printing and plain-text export accept unsized `Renderable` implementations,
including trait objects. Printing moves owned rendered segments into the output
pipeline and makes borrowed segments owned once, without rerendering the child.

`Pager::show` and `Pager::page` preserve a standard-stream console's destination
when launching the external pager. A stderr console duplicates that output handle
for the child's stdout without replacing the parent's descriptors. Failed pager
startup or exit falls back through the console writer; successful early dismissal
does not replay the document. Scoped capture continues to bypass the pager.

Console retains the identity of its configured destination separately from
terminal-formatting overrides and Live's temporary bypass writer. An arbitrary
`.file(...)` writer defaults to nonterminal output with no detected color;
explicit force/color/no-color settings are then applied normally. It takes
precedence over stderr selection in either builder order. Such writers cannot
reserve process stdio capture or launch a pager onto inherited standard streams.
Live renders to the supplied writer, and Pager uses the normal Console sink so
recording and scoped capture retain the document. Standard-stream consoles keep
their existing terminal detection, external paging and capture behavior.

## 8. Box Characters

> Source: `rich/box.py` (474 lines)

### 8.1 Box Data Structure

Box characters are defined as an 8-line string, one character per position:

```rust
/// Box drawing definition
/// Format: 8 lines of 4 characters each
///   Line 0: top (left, middle, divider, right)
///   Line 1: head (left, center, vertical, right)
///   Line 2: head_row (left, middle, cross, right)
///   Line 3: mid (left, middle, cross, right)
///   Line 4: row (left, middle, cross, right)
///   Line 5: foot_row (left, middle, cross, right)
///   Line 6: foot (left, center, vertical, right)
///   Line 7: bottom (left, middle, divider, right)
struct Box {
    top: [char; 4],
    head: [char; 4],
    head_row: [char; 4],
    mid: [char; 4],
    row: [char; 4],
    foot_row: [char; 4],
    foot: [char; 4],
    bottom: [char; 4],
    ascii: bool,  // Whether this is ASCII-safe
}

impl Box {
    /// Parse from 8-line string format
    fn from_str(s: &str) -> Self;

    /// Get top row string for given widths
    fn get_top(&self, widths: &[usize]) -> String;

    /// Get bottom row string for given widths
    fn get_bottom(&self, widths: &[usize]) -> String;

    /// Get separator row string for given widths
    fn get_row(
        &self,
        widths: &[usize],
        level: RowLevel,  // Head, Mid, Foot, Row
        edge: bool,       // Include edge characters
    ) -> String;
}
```

### 8.2 Built-in Box Styles

```
ASCII:
+--+
| ||
|--+
|--+
|-+|
|--+
| ||
+--+

ASCII2:
+-++
| ||
+-++
+-++
+-++
+-++
| ||
+-++

ASCII_DOUBLE_HEAD:
+-++
| ||
+=++
|-+|
|-+|
|-+|
| ||
+-++

SQUARE:
+--+
| ||
+--+
+--+
+-++
+--+
| ||
+--+

SQUARE_DOUBLE_HEAD:
+--+
| ||
+==+
+--+
+-++
+--+
| ||
+--+

MINIMAL:
    (spaces)
| ||
+--+



| ||


MINIMAL_HEAVY_HEAD:

| ||
+==+



| ||


MINIMAL_DOUBLE_HEAD:

| ||
+==+



| ||


SIMPLE:


+--+


+--+



SIMPLE_HEAD:


+--+






SIMPLE_HEAVY:


+==+


+==+



HORIZONTALS:
+--+

+--+
+--+
+--+
+--+

+--+

ROUNDED:
(Uses Unicode rounded corners: ., ', etc.)
.--,
| ||
|--+
|--+
|-+|
|--+
| ||
`--'

HEAVY:
+==+
# ##
+=++
+=++
+=++
+=++
# ##
+==+

HEAVY_EDGE:
+==+
| ||
+--+
+--+
+-++
+--+
| ||
+==+

HEAVY_HEAD:
+--+
| ||
+==+
+--+
+-++
+--+
| ||
+--+

DOUBLE:
+==+
| ||
+=++
+=++
+=++
+=++
| ||
+==+

DOUBLE_EDGE:
+==+
| ||
+--+
+--+
+-++
+--+
| ||
+==+

MARKDOWN:

| ||
|-||



| ||

```

**Note:** The above uses ASCII placeholders. Actual Unicode characters:
- `+` variants: `+`, `+`, `+`, `+` (corners)
- `-` variants: `-`, `=`, `_` (horizontal)
- `|` variants: `|`, `||`, `#` (vertical)
- Rounded: `.-,/` corner variants

### 8.3 Box Substitution Maps

**LEGACY_WINDOWS_SUBSTITUTIONS:**
Maps Unicode box characters to ASCII equivalents for legacy Windows console:

```rust
const LEGACY_WINDOWS_SUBSTITUTIONS: &[(&str, &str)] = &[
    ("-", "-"),    // Heavy horizontal to light
    ("|", "|"),    // Heavy vertical to light
    // ... more mappings for double-line and rounded characters
];
```

**PLAIN_HEADED_SUBSTITUTIONS:**
Maps SQUARE boxes to SQUARE_DOUBLE_HEAD when header style is needed.

### 8.4 Row Generation Methods

```rust
impl Box {
    /// Generate a row with given column widths
    fn get_row(&self, widths: &[usize], level: RowLevel, edge: bool) -> String {
        let (left, mid, cross, right) = match level {
            RowLevel::Top => self.top,
            RowLevel::Head => self.head_row,
            RowLevel::Mid => self.mid,
            RowLevel::Row => self.row,
            RowLevel::Foot => self.foot_row,
            RowLevel::Bottom => self.bottom,
        };

        let mut result = String::new();

        if edge {
            result.push(left);
        }

        for (i, &width) in widths.iter().enumerate() {
            // Add horizontal chars to fill width
            for _ in 0..width {
                result.push(mid);
            }
            // Add cross or right edge
            if i < widths.len() - 1 {
                result.push(cross);
            }
        }

        if edge {
            result.push(right);
        }

        result
    }
}
```

---

## 9. Table Layout

> Source: `rich/table.py` (1006 lines)

Rows can introduce unnamed columns. Missing cells in shorter rows render as
empty cells. `Table::grid()` starts with no box, header, footer, or padding.
With symmetric horizontal padding, a grid leaves one gutter between adjacent
columns and no space at either outer edge by default.

The Rust `Table` implements `RichMeasure`, combining column minima and maxima
with borders and bounded horizontal padding. Text, headers, and footers retain
their own tab stops. `TableEntry::measurable` retains a nested child's width
protocol; measurement uses the active console and never renders the child.
`TableEntry::renderable` keeps the existing unmeasured path, sharing remaining
space during rendering and reporting a conservative maximum during measurement.
Unmeasured children respect column maximums. An explicit table width sets its
maximum while preserving its content minimum. Table and column bounds yield to
the available viewport, and measurement uses the same bounded padding as
rendering. Fitting Panels, Groups, and automatic Columns layouts can measure a
Table directly. Natural sizing does not claim complete parity with Python's
column-collapse algorithm.

`Table::highlight` opts text cells into the active Console highlighter.
`Column::highlight` takes precedence regardless of builder order. Headers,
body cells and footers share this policy. Measurement does not run a
highlighter. Nested renderables receive the effective options during both
measurement and rendering, including column justification, overflow and
no-wrap. Their rendered segments keep their original styles. A finite
viewport limits title and caption wrapping to the remaining rows, and tab
expansion respects the cell boundary even for unwrapped output.

`Table<'a>` and `TableEntry<'a>` accept owned or borrowed renderables in body
cells, headers, and footers. Their shared child storage carries `'a`; cloning a
table does not clone or eagerly render a child. Measurement and rendering retain
the active console, natural width, styles, hyperlinks, and viewport behavior.
Owned factories may return `Table<'static>` for Live and Layout. The thread-safety
bounds remain `Send + Sync`. Custom Progress callbacks may borrow a renderable
from the column through `TableEntry<'_>`; the display retains its shared column
snapshot until all borrowed cells are rendered. Built-in columns produce owned
snapshots. This is a Rust ownership/composition contract.

The Rust `Renderable` adapter honors an explicit `ConsoleOptions::height`, capped
by `max_height`, across the complete table flow. Its output is the styled prefix
of the unbounded table, including titles, borders, header/footer rows, padding,
leading, and captions. Zero width or height returns before child measurement or
rendering. Width measurement still considers all rows, but wholly offscreen
cells do not invoke their renderers. Visible cells retain their natural heights
before vertical alignment and clipping. An absent explicit height preserves
scrolling output, and `Table::render(width)` remains unbounded. This strengthens
the Rust adapter's bounded-output contract; Python's direct Table hook clears
height and relies on its enclosing Console/Layout to crop.

Body style precedence is column defaults, alternating stripe, explicit row,
cell override, then text base styles and spans. Explicit row styles remain
effective when stripes are configured, and padding plus vertical/ragged filler
use the same resolved cell style. Header/footer roles combine the table's global
role style with the corresponding column role style instead of body stripes;
`Table::footer_style` configures the global footer style. Whitespace column
dividers inherit only the resolved row background, then apply border style.
Glyph dividers and outer edges retain border styling.

The Console adapter resolves unset global header, footer, title, and caption
styles from `table.header`, `table.footer`, `table.title`, and `table.caption`
once per render. Explicit builders replace the corresponding theme style, even
when supplied an empty style. Column, cell, and Text overrides still apply above
it. Scoped changes affect existing Table values; a replacement theme's missing
entries follow Console's empty-style fallback. Standalone `Table::render(width)`
keeps its historical palette, and sizing does not depend on semantic styles.

### 9.1 Table Data Structures

```rust
/// Single table column definition
struct Column {
    header: Text,                   // Column header text
    footer: Text,                   // Column footer text
    header_style: Style,            // Style for header
    footer_style: Style,            // Style for footer
    style: Style,                   // Style for cell content
    justify: JustifyMethod,         // Cell content justification
    vertical: VerticalAlignMethod,  // Vertical alignment
    overflow: OverflowMethod,       // Overflow handling
    width: Option<usize>,           // Fixed width (cells)
    min_width: Option<usize>,       // Minimum width
    max_width: Option<usize>,       // Maximum width
    ratio: Option<usize>,           // Ratio for flexible sizing
    no_wrap: bool,                  // Disable text wrapping
    // Internal state
    _index: usize,                  // Column index
    _cells: Vec<Box<dyn Renderable>>, // Cells in this column
}

/// Single table row
struct Row {
    style: Style,     // Row-level style
    end_section: bool, // Draw separator after this row
}

/// Single table cell (internal)
struct Cell {
    style: Style,               // Cell-specific style
    renderable: Box<dyn Renderable>,
    vertical: VerticalAlignMethod,
}

/// Table configuration
struct Table {
    columns: Vec<Column>,
    rows: Vec<Row>,
    cells: Vec<Vec<Cell>>,     // cells[row_idx][col_idx]

    // Configuration
    title: Option<Text>,
    caption: Option<Text>,
    width: Option<usize>,       // Fixed table width
    min_width: Option<usize>,
    box_style: Box,             // Box drawing style
    safe_box: Option<bool>,     // Force ASCII boxes
    padding: (usize, usize),    // (horizontal, vertical) cell padding
    collapse_padding: bool,     // Remove padding between cells
    pad_edge: bool,             // Pad outer edges
    expand: bool,               // Expand to fill console width
    show_header: bool,
    show_footer: bool,
    show_edge: bool,            // Show left/right edges
    show_lines: bool,           // Show lines between rows
    leading: usize,             // Extra lines between rows
    style: Style,               // Table-level style
    row_styles: Vec<Style>,     // Alternating row styles
    header_style: Style,
    footer_style: Style,
    border_style: Style,
    title_style: Style,
    caption_style: Style,
    title_justify: JustifyMethod,
    caption_justify: JustifyMethod,
    highlight: bool,
}
```

### 9.2 Column Width Calculation (CRITICAL ALGORITHM)

When automatic columns shrink, the renderer first reserves their natural
minimum widths if all fit. Text contributes its longest word, unwrapped text
its longest line, and measured children their stated minimum. Hidden rows of a
height-limited Markdown table contribute the same bounds as visible rows.
In tighter viewports the existing fixed-width and no-wrap priorities apply.

This is the most complex algorithm in Rich. It determines how to distribute available width among columns.

The Rust implementation allocates positive-ratio columns before content-driven
collapse whenever the table expands or has an explicit width. It reserves
nonratio columns, freezes binding explicit width/minimum constraints, and
distributes the entire remaining budget with bounded integer arithmetic.
Independent Python Rich 13.9.4 cases include intrinsic widths 40 and 4 with
equal ratios at width 60 producing 30 and 30; ratios 1:2:1 at width 100 produce
25, 50, and 25. A table minimum width alone uses content-weighted padding.
Rust deliberately keeps zero-ratio columns content-sized, preserving its
existing behavior rather than Python's order-sensitive zero-weight behavior.

```rust
fn calculate_column_widths(&self, console: &Console, max_width: usize) -> Vec<usize> {
    // Step 1: Get measurement for each column
    let measurements: Vec<Measurement> = self.columns.iter()
        .map(|col| self.measure_column(console, col, max_width))
        .collect();

    // Step 2: Calculate space needed for borders and padding
    let border_width = if self.show_edge { 2 } else { 0 };
    let padding_width = self.padding.0 * 2 * self.columns.len();
    let separator_width = if self.collapse_padding {
        self.columns.len() - 1
    } else {
        (self.columns.len() - 1) * (1 + self.padding.0 * 2)
    };

    let overhead = border_width + padding_width + separator_width;
    let available = max_width.saturating_sub(overhead);

    // Step 3: Get initial widths from measurements
    let mut widths: Vec<usize> = measurements.iter()
        .map(|m| m.maximum)
        .collect();

    // Step 4: Apply fixed widths
    for (i, col) in self.columns.iter().enumerate() {
        if let Some(fixed) = col.width {
            widths[i] = fixed;
        }
    }

    // Step 5: Allocate the full flexible budget, then collapse if necessary.
    if self.expand || self.width.is_some() {
        self.allocate_ratio_widths(&mut widths, available);
    }
    let total: usize = widths.iter().sum();
    if total > available {
        widths = self.collapse_widths(
            &widths,
            &measurements.iter().map(|m| m.minimum).collect::<Vec<_>>(),
            available,
        );
    }

    // Step 6: Fill any remaining space in proportion to content widths.
    if self.expand {
        let total: usize = widths.iter().sum();
        if total < available {
            Self::distribute_extra_width(&mut widths, available - total);
        }
    }

    widths
}
```

### 9.3 Column Collapse Algorithm

When total width exceeds available space, shrink columns proportionally:

```rust
fn collapse_widths(
    &self,
    widths: &[usize],
    minimums: &[usize],
    available: usize,
) -> Vec<usize> {
    let mut result = widths.to_vec();
    let total: usize = result.iter().sum();
    let mut excess = total.saturating_sub(available);

    // Calculate how much each column can shrink
    let shrinkable: Vec<usize> = result.iter()
        .zip(minimums.iter())
        .map(|(w, m)| w.saturating_sub(*m))
        .collect();

    let total_shrinkable: usize = shrinkable.iter().sum();
    if total_shrinkable == 0 {
        return result;
    }

    // Shrink proportionally
    for (i, shrink) in shrinkable.iter().enumerate() {
        if *shrink > 0 {
            let reduction = (*shrink * excess) / total_shrinkable;
            result[i] = result[i].saturating_sub(reduction);
        }
    }

    // Handle rounding errors
    let new_total: usize = result.iter().sum();
    if new_total > available {
        let diff = new_total - available;
        // Remove from largest shrinkable column
        for i in (0..result.len()).rev() {
            if result[i] > minimums[i] {
                let can_remove = (result[i] - minimums[i]).min(diff);
                result[i] -= can_remove;
                if result.iter().sum::<usize>() <= available {
                    break;
                }
            }
        }
    }

    result
}
```

### 9.4 Column Measurement

```rust
fn measure_column(&self, console: &Console, column: &Column, max_width: usize) -> Measurement {
    let mut cells_to_measure: Vec<&dyn Renderable> = Vec::new();

    // Include header if shown
    if self.show_header && !column.header.is_empty() {
        cells_to_measure.push(&column.header);
    }

    // Include all data cells
    for cell in &column._cells {
        cells_to_measure.push(&*cell.renderable);
    }

    // Include footer if shown
    if self.show_footer && !column.footer.is_empty() {
        cells_to_measure.push(&column.footer);
    }

    // Measure all cells
    let options = ConsoleOptions {
        max_width,
        ..console.options()
    };

    let measurement = measure_renderables(console, &options, &cells_to_measure);

    // Apply column constraints
    measurement
        .clamp(column.min_width, column.max_width)
        .with_maximum(max_width)
}
```

### 9.5 Table Rendering

```rust
impl Renderable for Table {
    fn rich_console(&self, console: &Console, options: &ConsoleOptions) -> Vec<RenderItem> {
        let max_width = options.max_width;

        // Calculate column widths
        let widths = self.calculate_column_widths(console, max_width);

        let mut segments = Vec::new();

        // Render title
        if let Some(title) = &self.title {
            segments.extend(self.render_title(console, title, &widths));
        }

        // Top border
        if self.show_edge {
            let top_line = self.box_style.get_row(&widths, RowLevel::Top, true);
            segments.push(Segment::new(&top_line, Some(self.border_style.clone())));
            segments.push(Segment::line());
        }

        // Header
        if self.show_header && !self.columns.is_empty() {
            let header_cells: Vec<_> = self.columns.iter()
                .map(|c| &c.header)
                .collect();
            segments.extend(self.render_row(console, &header_cells, &widths, &self.header_style));

            // Header separator
            let head_sep = self.box_style.get_row(&widths, RowLevel::Head, self.show_edge);
            segments.push(Segment::new(&head_sep, Some(self.border_style.clone())));
            segments.push(Segment::line());
        }

        // Data rows
        for (row_idx, row) in self.rows.iter().enumerate() {
            let row_cells: Vec<_> = self.cells[row_idx].iter()
                .map(|c| &*c.renderable)
                .collect();

            // Get row style (may alternate)
            let row_style = if !self.row_styles.is_empty() {
                &self.row_styles[row_idx % self.row_styles.len()]
            } else {
                &row.style
            };

            segments.extend(self.render_row(console, &row_cells, &widths, row_style));

            // Row separator (if show_lines or end_section)
            if self.show_lines || row.end_section {
                let sep = self.box_style.get_row(&widths, RowLevel::Row, self.show_edge);
                segments.push(Segment::new(&sep, Some(self.border_style.clone())));
                segments.push(Segment::line());
            }
        }

        // Footer
        if self.show_footer && !self.columns.is_empty() {
            // Footer separator
            let foot_sep = self.box_style.get_row(&widths, RowLevel::Foot, self.show_edge);
            segments.push(Segment::new(&foot_sep, Some(self.border_style.clone())));
            segments.push(Segment::line());

            let footer_cells: Vec<_> = self.columns.iter()
                .map(|c| &c.footer)
                .collect();
            segments.extend(self.render_row(console, &footer_cells, &widths, &self.footer_style));
        }

        // Bottom border
        if self.show_edge {
            let bottom_line = self.box_style.get_row(&widths, RowLevel::Bottom, true);
            segments.push(Segment::new(&bottom_line, Some(self.border_style.clone())));
            segments.push(Segment::line());
        }

        // Caption
        if let Some(caption) = &self.caption {
            segments.extend(self.render_caption(console, caption, &widths));
        }

        segments.into_iter().map(RenderItem::Segment).collect()
    }
}
```

### 9.6 Row Rendering (Vertical Alignment)

```rust
fn render_row(
    &self,
    console: &Console,
    cells: &[&dyn Renderable],
    widths: &[usize],
    row_style: &Style,
) -> Vec<Segment> {
    // Render each cell to lines
    let mut cell_lines: Vec<Vec<Vec<Segment>>> = Vec::new();
    let mut max_height = 0;

    for (i, (cell, &width)) in cells.iter().zip(widths.iter()).enumerate() {
        let col = &self.columns[i];
        let cell_options = ConsoleOptions {
            max_width: width,
            justify: Some(col.justify),
            overflow: Some(col.overflow),
            no_wrap: Some(col.no_wrap),
            ..console.options()
        };

        let lines = console.render_lines(*cell, &cell_options, Some(&col.style), true, false);
        max_height = max_height.max(lines.len());
        cell_lines.push(lines);
    }

    // Apply vertical alignment to each cell
    for (i, lines) in cell_lines.iter_mut().enumerate() {
        let col = &self.columns[i];
        let width = widths[i];

        *lines = match col.vertical {
            VerticalAlignMethod::Top => {
                Segment::align_top(std::mem::take(lines), width, max_height, col.style.clone())
            }
            VerticalAlignMethod::Middle => {
                Segment::align_middle(std::mem::take(lines), width, max_height, col.style.clone())
            }
            VerticalAlignMethod::Bottom => {
                Segment::align_bottom(std::mem::take(lines), width, max_height, col.style.clone())
            }
        };
    }

    // Combine cells into row output
    let mut result = Vec::new();
    let (h_pad, v_pad) = self.padding;
    let pad_str = " ".repeat(h_pad);

    for line_idx in 0..max_height {
        // Left edge
        if self.show_edge {
            result.push(Segment::new(&self.box_style.head[0].to_string(), Some(self.border_style.clone())));
        }
        if self.pad_edge {
            result.push(Segment::new(&pad_str, Some(row_style.clone())));
        }

        // Cells
        for (col_idx, cell) in cell_lines.iter().enumerate() {
            result.extend(cell[line_idx].clone());

            // Cell separator
            if col_idx < cell_lines.len() - 1 {
                if self.pad_edge || !self.collapse_padding {
                    result.push(Segment::new(&pad_str, Some(row_style.clone())));
                }
                result.push(Segment::new(&self.box_style.head[2].to_string(), Some(self.border_style.clone())));
                if self.pad_edge || !self.collapse_padding {
                    result.push(Segment::new(&pad_str, Some(row_style.clone())));
                }
            }
        }

        // Right edge
        if self.pad_edge {
            result.push(Segment::new(&pad_str, Some(row_style.clone())));
        }
        if self.show_edge {
            result.push(Segment::new(&self.box_style.head[3].to_string(), Some(self.border_style.clone())));
        }

        result.push(Segment::line());
    }

    result
}
```

---

## 10. Panel & Padding

> Source: `rich/panel.py` (317 lines), `rich/padding.py` (141 lines)

### 10.1 Padding Data Structure

```rust
/// CSS-style padding values
struct PaddingDimensions {
    top: usize,
    right: usize,
    bottom: usize,
    left: usize,
}

impl PaddingDimensions {
    /// Parse CSS-style padding specification
    /// 1 value:  (all,)        -> all sides equal
    /// 2 values: (vert, horiz) -> top/bottom, left/right
    /// 4 values: (top, right, bottom, left) -> individual sides
    fn unpack(pad: impl Into<PaddingInput>) -> Self {
        match pad.into() {
            PaddingInput::Single(n) =>
                PaddingDimensions { top: n, right: n, bottom: n, left: n },
            PaddingInput::Two(v, h) =>
                PaddingDimensions { top: v, right: h, bottom: v, left: h },
            PaddingInput::Four(t, r, b, l) =>
                PaddingDimensions { top: t, right: r, bottom: b, left: l },
        }
    }
}
```

### 10.2 Padding Renderable

```rust
struct Padding {
    renderable: Box<dyn Renderable>,
    pad: PaddingDimensions,
    style: Style,
    expand: bool,
}

impl Padding {
    /// Create indented padding (left indent only)
    fn indent(renderable: impl Renderable, level: usize) -> Self {
        Padding {
            renderable: Box::new(renderable),
            pad: PaddingDimensions { top: 0, right: 0, bottom: 0, left: level },
            style: Style::null(),
            expand: true,
        }
    }
}

impl Renderable for Padding {
    fn rich_console(&self, console: &Console, options: &ConsoleOptions) -> Vec<RenderItem> {
        let mut segments = Vec::new();
        let width = options.max_width;

        // Calculate inner width
        let inner_width = width
            .saturating_sub(self.pad.left)
            .saturating_sub(self.pad.right);

        // Create inner options
        let inner_options = options.update_width(inner_width);

        // Create padding strings
        let left_pad = " ".repeat(self.pad.left);
        let right_pad = " ".repeat(self.pad.right);
        let blank_line = " ".repeat(width);

        // Top padding
        for _ in 0..self.pad.top {
            segments.push(Segment::new(&blank_line, Some(self.style.clone())));
            segments.push(Segment::line());
        }

        // Render inner content
        let inner_lines = console.render_lines(
            &*self.renderable,
            &inner_options,
            Some(&self.style),
            self.expand,
            false,
        );

        for line in inner_lines {
            // Left padding
            segments.push(Segment::new(&left_pad, Some(self.style.clone())));

            // Content
            segments.extend(line);

            // Right padding
            segments.push(Segment::new(&right_pad, Some(self.style.clone())));
            segments.push(Segment::line());
        }

        // Bottom padding
        for _ in 0..self.pad.bottom {
            segments.push(Segment::new(&blank_line, Some(self.style.clone())));
            segments.push(Segment::line());
        }

        segments.into_iter().map(RenderItem::Segment).collect()
    }
}
```

### 10.3 Panel Data Structure

Rust Panel titles and subtitles occupy a single border row. Non-tab control
characters become spaces without changing their source character coordinates.
Tabs expand at terminal-cell stops, using the caption's tab size (zero selects
eight). Natural width measurement applies the same rules with saturating
arithmetic. Rendering materializes only the available caption prefix and its
clipping lookahead, preserving styles and hyperlinks through the existing
ellipsis behavior. Caption controls cannot create extra panel rows or invalidate
the enclosing Layout/Live geometry. Content rows retain their ordinary layout.

```rust
struct Panel {
    renderable: Box<dyn Renderable>,
    box_style: Box,
    safe_box: Option<bool>,
    expand: bool,
    style: Style,
    border_style: Style,
    width: Option<usize>,
    height: Option<usize>,
    padding: PaddingDimensions,
    highlight: bool,

    // Title/subtitle
    title: Option<Text>,
    title_align: JustifyMethod,
    subtitle: Option<Text>,
    subtitle_align: JustifyMethod,
}

impl Panel {
    /// Create panel that fits content width
    fn fit(
        renderable: impl Renderable,
        box_style: Box,
        padding: impl Into<PaddingInput>,
    ) -> Self {
        Panel {
            renderable: Box::new(renderable),
            box_style,
            padding: PaddingDimensions::unpack(padding),
            expand: false,  // Key difference: don't expand
            ..Default::default()
        }
    }

    /// Process title text
    fn make_title(&self, text: &Text, width: usize) -> Text {
        let mut title = text.clone();
        title.truncate(width.saturating_sub(4), OverflowMethod::Ellipsis, false);
        title.plain = format!(" {} ", title.plain);  // Add surrounding spaces
        title
    }
}
```

### 10.4 Panel Rendering

```rust
impl Renderable for Panel {
    fn rich_console(&self, console: &Console, options: &ConsoleOptions) -> Vec<RenderItem> {
        let safe_box = self.safe_box.unwrap_or(console.safe_box);
        let box_style = if safe_box {
            self.box_style.substitute_ascii()
        } else {
            self.box_style.clone()
        };

        // Calculate dimensions
        let width = if self.expand {
            options.max_width
        } else if let Some(w) = self.width {
            w
        } else {
            // Measure content
            let inner_options = options.update_width(options.max_width.saturating_sub(4)); // 2 borders + 2 min padding
            let measurement = Measurement::get(console, &inner_options, &*self.renderable);
            measurement.maximum + 4
        };

        let inner_width = width.saturating_sub(2); // Minus border characters
        let content_width = inner_width
            .saturating_sub(self.padding.left)
            .saturating_sub(self.padding.right);

        // Render content
        let content_options = options.update_dimensions(content_width, self.height.unwrap_or(usize::MAX));
        let content_lines = console.render_lines(
            &*self.renderable,
            &content_options,
            None,
            true,
            false,
        );

        let mut segments = Vec::new();

        // Top border with optional title
        let top_border = box_style.get_row(&[inner_width], RowLevel::Top, true);
        if let Some(title) = &self.title {
            let title_text = self.make_title(title, inner_width);
            let title_segments = title_text.render(console, "");

            // Insert title into top border at appropriate position
            segments.extend(self.insert_title_into_border(&top_border, &title_segments, self.title_align, &self.border_style));
        } else {
            segments.push(Segment::new(&top_border, Some(self.border_style.clone())));
        }
        segments.push(Segment::line());

        // Content lines with borders
        let left_pad = " ".repeat(self.padding.left);
        let right_pad = " ".repeat(self.padding.right);

        // Top inner padding
        for _ in 0..self.padding.top {
            segments.push(Segment::new(&box_style.head[0].to_string(), Some(self.border_style.clone())));
            segments.push(Segment::new(&" ".repeat(inner_width), Some(self.style.clone())));
            segments.push(Segment::new(&box_style.head[3].to_string(), Some(self.border_style.clone())));
            segments.push(Segment::line());
        }

        // Content
        for line in content_lines {
            segments.push(Segment::new(&box_style.head[0].to_string(), Some(self.border_style.clone())));
            segments.push(Segment::new(&left_pad, Some(self.style.clone())));
            segments.extend(line);
            segments.push(Segment::new(&right_pad, Some(self.style.clone())));
            segments.push(Segment::new(&box_style.head[3].to_string(), Some(self.border_style.clone())));
            segments.push(Segment::line());
        }

        // Bottom inner padding
        for _ in 0..self.padding.bottom {
            segments.push(Segment::new(&box_style.head[0].to_string(), Some(self.border_style.clone())));
            segments.push(Segment::new(&" ".repeat(inner_width), Some(self.style.clone())));
            segments.push(Segment::new(&box_style.head[3].to_string(), Some(self.border_style.clone())));
            segments.push(Segment::line());
        }

        // Bottom border with optional subtitle
        let bottom_border = box_style.get_row(&[inner_width], RowLevel::Bottom, true);
        if let Some(subtitle) = &self.subtitle {
            let subtitle_text = self.make_title(subtitle, inner_width);
            let subtitle_segments = subtitle_text.render(console, "");
            segments.extend(self.insert_title_into_border(&bottom_border, &subtitle_segments, self.subtitle_align, &self.border_style));
        } else {
            segments.push(Segment::new(&bottom_border, Some(self.border_style.clone())));
        }
        segments.push(Segment::line());

        segments.into_iter().map(RenderItem::Segment).collect()
    }
}
```

---

## 11. Alignment System

> Source: `rich/align.py` (307 lines)

### 11.1 Alignment Types

```rust
/// Horizontal alignment methods
enum AlignMethod {
    Left,
    Center,
    Right,
}

/// Vertical alignment methods
enum VerticalAlignMethod {
    Top,
    Middle,
    Bottom,
}
```

### 11.2 Align Renderable

**Implementation note (Rust):** `Align::from_measurable` and
`Align::with_measurable` retain a child's `RichMeasure` implementation. Each draw
measures with the active console, bounds the natural maximum by the canvas,
renders the child once, and then adds horizontal/vertical padding. Unmeasured
constructors continue to render at the allocated width. Explicit blank rows
retain their height even when their measured cell width is zero; zero-sized
parent viewports invoke neither measurement nor rendering.

```rust
struct Align {
    renderable: Box<dyn Renderable>,
    align: AlignMethod,           // Horizontal alignment
    style: Style,                 // Background/fill style
    vertical: VerticalAlignMethod,
    pad: bool,                    // Pad lines to width
    width: Option<usize>,         // Override width
    height: Option<usize>,        // Override height
}

impl Align {
    fn left(renderable: impl Renderable) -> Self {
        Align { align: AlignMethod::Left, ..Self::new(renderable) }
    }

    fn center(renderable: impl Renderable) -> Self {
        Align { align: AlignMethod::Center, ..Self::new(renderable) }
    }

    fn right(renderable: impl Renderable) -> Self {
        Align { align: AlignMethod::Right, ..Self::new(renderable) }
    }
}
```

### 11.3 Alignment Rendering

```rust
impl Renderable for Align {
    fn rich_console(&self, console: &Console, options: &ConsoleOptions) -> Vec<RenderItem> {
        let width = self.width.unwrap_or(options.max_width);
        let height = self.height;

        // Render inner content
        let inner_options = options.update_width(width);
        let lines = console.render_lines(
            &*self.renderable,
            &inner_options,
            None,
            false,
            false,
        );

        let mut result_lines = Vec::new();

        for mut line in lines {
            let line_width: usize = line.iter().map(|s| s.cell_length()).sum();
            let excess = width.saturating_sub(line_width);

            match self.align {
                AlignMethod::Left => {
                    // Content on left, padding on right
                    if self.pad && excess > 0 {
                        line.push(Segment::new(&" ".repeat(excess), Some(self.style.clone())));
                    }
                }
                AlignMethod::Center => {
                    // Split padding between left and right
                    let left_pad = excess / 2;
                    let right_pad = excess - left_pad;
                    let mut new_line = Vec::new();
                    if left_pad > 0 {
                        new_line.push(Segment::new(&" ".repeat(left_pad), Some(self.style.clone())));
                    }
                    new_line.extend(line);
                    if self.pad && right_pad > 0 {
                        new_line.push(Segment::new(&" ".repeat(right_pad), Some(self.style.clone())));
                    }
                    line = new_line;
                }
                AlignMethod::Right => {
                    // Padding on left, content on right
                    let mut new_line = Vec::new();
                    if excess > 0 {
                        new_line.push(Segment::new(&" ".repeat(excess), Some(self.style.clone())));
                    }
                    new_line.extend(line);
                    line = new_line;
                }
            }

            result_lines.push(line);
        }

        // Apply vertical alignment if height specified
        if let Some(h) = height {
            if result_lines.len() < h {
                result_lines = match self.vertical {
                    VerticalAlignMethod::Top => {
                        Segment::align_top(result_lines, width, h, self.style.clone())
                    }
                    VerticalAlignMethod::Middle => {
                        Segment::align_middle(result_lines, width, h, self.style.clone())
                    }
                    VerticalAlignMethod::Bottom => {
                        Segment::align_bottom(result_lines, width, h, self.style.clone())
                    }
                };
            }
        }

        // Convert to segments with newlines
        let mut segments = Vec::new();
        for line in result_lines {
            segments.extend(line);
            segments.push(Segment::line());
        }

        segments.into_iter().map(RenderItem::Segment).collect()
    }
}
```

---

## 12. Unicode Cell Width

> Source: `rich/cells.py` (175 lines), `rich/_cell_widths.py` (454 entries)

### 12.1 Cell Width Concept

Terminal cells have fixed width. Most characters occupy 1 cell, but some (CJK, emoji) occupy 2 cells. Rich must calculate cell width accurately for layout.

### 12.2 Cell Width Table

The `CELL_WIDTHS` table contains 454 entries of (start, end, width) tuples that define Unicode ranges with non-standard width:

```rust
/// Cell width lookup table
/// Each entry: (codepoint_start, codepoint_end, cell_width)
const CELL_WIDTHS: &[(u32, u32, usize)] = &[
    (0, 0, 0),           // NULL
    (1, 31, -1),         // C0 control (ignored)
    (127, 159, -1),      // C1 control (ignored)
    (768, 879, 0),       // Combining diacritical marks
    (1155, 1161, 0),     // Combining Cyrillic
    // ... 450+ more entries
    (4352, 4447, 2),     // Hangul Jamo
    (8986, 8987, 2),     // Watch, Hourglass
    (9193, 9203, 2),     // Various symbols
    (9725, 9726, 2),     // Medium squares
    // ... CJK ranges
    (12288, 12288, 2),   // Ideographic space
    (12289, 12350, 2),   // CJK punctuation
    (19968, 40956, 2),   // CJK Unified Ideographs
    // ... Emoji ranges
    (127744, 128591, 2), // Misc symbols/pictographs
    (128640, 128767, 2), // Transport/map symbols
    (129280, 129535, 2), // More emoji
];
```

### 12.3 Fast-Path Detection

For efficiency, single-cell ASCII is detected without table lookup:

```rust
/// Ranges known to be single-cell width
const SINGLE_CELL_RANGES: &[(u32, u32)] = &[
    (0x20, 0x7E),      // Basic ASCII printable
    (0xA0, 0x02FF),    // Latin Extended + IPA
    (0x0370, 0x0482),  // Greek
    // ... more known single-cell ranges
];

fn is_single_cell_fast(c: char) -> bool {
    let cp = c as u32;
    SINGLE_CELL_RANGES.iter().any(|(start, end)| cp >= *start && cp <= *end)
}
```

### 12.4 Cell Width Algorithm

```rust
/// Get cell width of a single character
fn get_character_cell_size(c: char) -> isize {
    let codepoint = c as u32;

    // Binary search in CELL_WIDTHS table
    let idx = CELL_WIDTHS.partition_point(|(start, _, _)| *start <= codepoint);

    if idx > 0 {
        let (start, end, width) = CELL_WIDTHS[idx - 1];
        if codepoint >= start && codepoint <= end {
            return width as isize;
        }
    }

    // Default: 1 cell
    1
}

/// Get total cell width of a string (cached)
fn cell_len(text: &str) -> usize {
    // Use thread-local cache
    CELL_LEN_CACHE.with(|cache| {
        if let Some(&cached) = cache.borrow().get(text) {
            return cached;
        }

        let width: usize = text.chars()
            .map(|c| get_character_cell_size(c).max(0) as usize)
            .sum();

        cache.borrow_mut().insert(text.to_string(), width);
        width
    })
}
```

### 12.5 Cell-Based String Operations

```rust
/// Truncate string to fit within cell width
fn set_cell_size(text: &str, total: usize) -> String {
    let current = cell_len(text);
    if current == total {
        return text.to_string();
    }
    if current < total {
        // Pad with spaces
        return format!("{}{}", text, " ".repeat(total - current));
    }

    // Need to truncate - use binary search
    let chars: Vec<char> = text.chars().collect();
    let mut pos = 0;
    let mut width = 0;

    // Find position where we exceed target
    while pos < chars.len() {
        let char_width = get_character_cell_size(chars[pos]).max(0) as usize;
        if width + char_width > total {
            break;
        }
        width += char_width;
        pos += 1;
    }

    let truncated: String = chars[..pos].iter().collect();

    // Pad if needed (due to wide character not fitting)
    if width < total {
        format!("{}{}", truncated, " ".repeat(total - width))
    } else {
        truncated
    }
}

/// Split string at cell position
fn chop_cells(text: &str, max_size: usize) -> (&str, &str) {
    let mut width = 0;
    let mut byte_pos = 0;

    for (i, c) in text.char_indices() {
        let char_width = get_character_cell_size(c).max(0) as usize;
        if width + char_width > max_size {
            break;
        }
        width += char_width;
        byte_pos = i + c.len_utf8();
    }

    (&text[..byte_pos], &text[byte_pos..])
}
```

---

## 13. Text Wrapping

> Source: `rich/_wrap.py` (94 lines)

### 13.1 Word Tokenizer

```rust
/// Regex pattern for word extraction
/// Matches: optional leading whitespace + non-whitespace + optional trailing whitespace
const RE_WORD: &str = r"\s*\S+\s*";

/// Split text into words (preserving whitespace)
fn words(text: &str) -> Vec<&str> {
    let re = Regex::new(RE_WORD).unwrap();
    re.find_iter(text).map(|m| m.as_str()).collect()
}
```

### 13.2 Line Division Algorithm

```rust
/// Divide a single line of text at specified width
/// Returns: (line_content, remaining_text, has_more)
fn divide_line(text: &str, width: usize, fold: bool) -> Vec<(usize, usize)> {
    let mut breaks = Vec::new();
    let mut line_start = 0;
    let mut line_width = 0;

    for word in words(text) {
        let word_start = word.as_ptr() as usize - text.as_ptr() as usize;
        let word_width = cell_len(word.trim_end());  // Don't count trailing space

        if line_width > 0 && line_width + word_width > width {
            // Word doesn't fit, break here
            breaks.push((line_start, word_start));
            line_start = word_start;
            line_width = 0;
        }

        if fold && word_width > width {
            // Word itself is too wide, must fold within word
            let mut remaining = word;
            while cell_len(remaining) > width {
                let (chunk, rest) = chop_cells(remaining, width);
                let chunk_end = line_start + (chunk.as_ptr() as usize - text.as_ptr() as usize) + chunk.len();
                breaks.push((line_start, chunk_end));
                line_start = chunk_end;
                remaining = rest;
            }
            line_width = cell_len(remaining);
        } else {
            line_width += word_width;
        }
    }

    // Final segment
    if line_start < text.len() {
        breaks.push((line_start, text.len()));
    }

    breaks
}
```

### 13.3 Full Text Wrapping

Scrolling Text rendering and explicit viewports skip discarded tab spaces
in folded prose and cropped or ellipsized output. The retained spaces
inherit the tab's original spans. Full-width output, literal whitespace
folding and nonwrapping `Text::wrap` still preserve every requested space.
When a break frees a single cell and a two-cell glyph would overflow the
carried word, that glyph begins another row with its styles intact.

```rust
/// Wrap text to fit within width
fn wrap_text(text: &str, width: usize, fold: bool) -> Vec<String> {
    let mut lines = Vec::new();

    // Process each existing line
    for line in text.split('\n') {
        if line.is_empty() {
            lines.push(String::new());
            continue;
        }

        let breaks = divide_line(line, width, fold);
        for (start, end) in breaks {
            let segment = &line[start..end];
            // Trim trailing whitespace from wrapped lines
            lines.push(segment.trim_end().to_string());
        }
    }

    lines
}
```

---

## 14. Ratio Distribution

> Source: `rich/_ratio.py` (154 lines)

### 14.1 Edge Protocol

```rust
/// Trait for items that participate in ratio-based distribution
trait Edge {
    fn size(&self) -> Option<usize>;       // Fixed size (None = flexible)
    fn ratio(&self) -> usize;              // Ratio weight (default 1)
    fn minimum_size(&self) -> usize;       // Minimum allowed size (default 1)
}
```

### 14.2 Ratio Resolution Algorithm

This algorithm distributes a total amount among edges based on their ratios:

```rust
use num_rational::Ratio;  // For exact fraction arithmetic

/// Resolve sizes for edges with no fixed size
fn ratio_resolve(total: usize, edges: &[impl Edge]) -> Vec<usize> {
    // Separate fixed and flexible edges
    let mut sizes = vec![0usize; edges.len()];
    let mut flexible_indices = Vec::new();
    let mut fixed_total = 0;
    let mut total_ratio = 0;

    for (i, edge) in edges.iter().enumerate() {
        if let Some(size) = edge.size() {
            sizes[i] = size;
            fixed_total += size;
        } else {
            flexible_indices.push(i);
            total_ratio += edge.ratio();
        }
    }

    // Calculate remaining space for flexible edges
    let remaining = total.saturating_sub(fixed_total);

    if total_ratio == 0 || remaining == 0 {
        // No flexible edges or no space
        for i in flexible_indices {
            sizes[i] = edges[i].minimum_size();
        }
        return sizes;
    }

    // Distribute using exact fractions to avoid rounding errors
    let mut distributed = 0;
    for (idx, &i) in flexible_indices.iter().enumerate() {
        let ratio = Ratio::new(edges[i].ratio(), total_ratio);
        let ideal = ratio * remaining;

        // Round (using nearest integer)
        let size = if idx == flexible_indices.len() - 1 {
            // Last flexible edge gets remainder (avoids accumulation error)
            remaining - distributed
        } else {
            ideal.round().to_integer()
        };

        sizes[i] = size.max(edges[i].minimum_size());
        distributed += sizes[i];
    }

    sizes
}
```

### 14.3 Ratio Reduction Algorithm

When total required exceeds available, reduce proportionally:

```rust
/// Reduce sizes proportionally to fit within total
fn ratio_reduce(
    total: usize,
    ratios: &[usize],
    maximums: &[usize],
    values: &[usize],
) -> Vec<usize> {
    let current_total: usize = values.iter().sum();
    if current_total <= total {
        return values.to_vec();
    }

    let excess = current_total - total;

    // Calculate how much each can shrink (value - 1, weighted by ratio)
    let shrinkable: Vec<usize> = values.iter()
        .zip(ratios.iter())
        .map(|(&v, &r)| (v.saturating_sub(1)) * r)
        .collect();

    let total_shrinkable: usize = shrinkable.iter().sum();
    if total_shrinkable == 0 {
        return values.to_vec();
    }

    // Reduce proportionally
    let mut result = values.to_vec();
    let mut reduced = 0;

    for i in 0..values.len() {
        if shrinkable[i] > 0 {
            let share = Ratio::new(shrinkable[i], total_shrinkable);
            let reduction = (share * excess).round().to_integer().min(values[i] - 1);
            result[i] = values[i] - reduction;
            reduced += reduction;
        }
    }

    // Handle rounding errors by reducing largest values
    while result.iter().sum::<usize>() > total {
        // Find largest value that can still be reduced
        if let Some(i) = result.iter().enumerate()
            .filter(|(_, &v)| v > 1)
            .max_by_key(|(_, &v)| v)
            .map(|(i, _)| i)
        {
            result[i] -= 1;
        } else {
            break;
        }
    }

    result
}
```

### 14.4 Ratio Distribution Algorithm

Distribute extra space among ratio-enabled edges:

```rust
/// Distribute remaining space among edges based on ratio
fn ratio_distribute(
    total: usize,
    edges: &[impl Edge],
    minimums: &[usize],
) -> Vec<usize> {
    let mut sizes = minimums.to_vec();
    let current: usize = sizes.iter().sum();

    if current >= total {
        return sizes;
    }

    let remaining = total - current;

    // Get ratio for flexible edges (ratio > 0)
    let ratios: Vec<usize> = edges.iter()
        .zip(sizes.iter())
        .map(|(e, &s)| if e.ratio() > 0 && s < total { e.ratio() } else { 0 })
        .collect();

    let total_ratio: usize = ratios.iter().sum();
    if total_ratio == 0 {
        return sizes;
    }

    // Distribute using fractions
    let mut distributed = 0;
    let flexible_count = ratios.iter().filter(|&&r| r > 0).count();
    let mut flex_idx = 0;

    for (i, &ratio) in ratios.iter().enumerate() {
        if ratio > 0 {
            flex_idx += 1;
            let share = Ratio::new(ratio, total_ratio);
            let extra = if flex_idx == flexible_count {
                remaining - distributed
            } else {
                (share * remaining).round().to_integer()
            };
            sizes[i] += extra;
            distributed += extra;
        }
    }

    sizes
}
```

---

## 15. Exclusions and Not-Yet-Implemented Features

This section is the authoritative scope boundary. It separates **out-of-scope**
features (not planned) from **planned-but-not-yet-implemented** features.

### 15.1 Out of Scope (Not Planned)

| Feature | Reason |
|---------|--------|
| Jupyter/IPython integration | Python-specific |
| Legacy Windows (cmd.exe) | Use modern VT sequences via crossterm |

### 15.2 Implemented (With Notes)

| Feature | Status |
|---------|--------|
| Theme + named styles | Implemented (`Theme`, `Console::get_style`, `.ini` loading via `Theme::read`) |
| Pretty / Inspect | Implemented (`renderables::Pretty`, `renderables::Inspect`, `renderables::inspect`; adaptive Debug layout, active-console themes/highlighting, Pretty measurement, and shared Inspect header/body viewport bounds). Field extraction remains an explicit, documented Debug heuristic. |
| Traceback rendering | Implemented (`renderables::Traceback`, `Console::print_exception`; explicit frames for deterministic fixtures; optional `Traceback::capture()` via `backtrace` feature; code context via `extra_lines` + `source_context` or filesystem source) |
| Live display (`Live`) | Implemented (process-wide stdout/stderr redirection in interactive terminals; no Jupyter integration) |
| Layout engine (`Layout`) | Implemented (ratio splits, named lookup, alternate-screen region refresh) |
| Multi-task progress (`Progress`) | Implemented (shared task state, atomic counts, timing snapshots, configurable `ProgressColumn` cells, styled fields, iterator and Read/Write adapters, and Live lifecycle). Lifecycle callbacks and joins run outside the lifecycle lock; reentrant/concurrent requests publish the latest desired state for the active operation to reconcile. Complete Python API/output parity is not established. |
| Responsive padding/alignment | Implemented (`Padding::from_renderable`, `Align::from_renderable`; owned/borrowed child rendering using the active console and allocated dimensions) |
| Tree label layout | Implemented (text and owned/borrowed renderable labels, active-console rendering, multiline guides, styles, links, icons, collapse/depth limits, width/height bounds, and natural measurement through `from_measurable`) |
| Group composition | Implemented (`Group::push_measurable`, natural-width union, vertical boundaries, combined height clipping, and Send + Sync children); `fit(true)` controls measurement; Group and fitting-Panel regressions pass, including measured short/empty child output |
| Columns composition | Implemented (responsive renderables, multiline cells, measured children, automatic packing, column-first ordering, and right-to-left layouts); unmeasured entries need an explicit column count for side-by-side placement, and equal-width expanded spacing retains Rust conventions |
| Logging handler integration | Implemented (`RichLogger` for `log` crate; optional Rich-style tracebacks for error logs) |
| Console export (HTML/SVG) | Implemented (Rich-style templates + optional window chrome; `export_html_with_options` / `export_svg_with_options` for advanced knobs) |
| Password prompts | Implemented (`Prompt::password(true)`; terminal echo suppression, bounded input, exact password whitespace, hidden defaults, and release of owned raw mode). `ask_from` accepts caller-controlled buffered input and does not manage its terminal echo. |
| Typed prompts | Implemented (`TypedPrompt<T: FromStr>`, `IntPrompt` for `i64`, and `FloatPrompt` for `f64`). Each entered value parses once; typed validation also checks exact cloned defaults. Parsing failures retry without exposing input or parser errors. Noninteractive defaults are validated without I/O; only setting a default requires `Clone + Display`. |
| Choice prompts | Implemented. `Prompt` and `TypedPrompt` accept inline candidate strings with configurable case sensitivity and hint visibility. `Select` and `Choice` provide numbered choices; defaults resolve to canonical values, unknown defaults fail before input/output, and displayed choice/default text remains literal. `Confirm` renders literal `[y/n]`, `[Y/n]`, and `[y/N]` hints alongside its optionally styled label, preserving the visible Enter default through retries. |

Inline choices constrain entered answers before validation and typed parsing.
Matching is case-sensitive by default; optional Unicode lowercase matching
selects the first configured spelling. Repeated `choices` calls append candidates,
and explicitly empty choices reject entered answers. Ordinary input is trimmed;
password input retains exact whitespace. Selected defaults bypass choice matching
and preserve their configured identity, while custom validators still apply.
Choice hints are literal, and hiding them does not disable validation. Password
mode conceals candidates and defaults in hints and Debug output; built-in choice
errors do not include the submitted value or candidate strings.

`Console::input` and `input_from` read one UTF-8 line even with redirected
output. They preserve whitespace except for one LF or CRLF and accept an
unterminated final line. EOF before any data is distinct from an empty
line. The configurable byte limit excludes the terminator. Password mode
uses the same terminal echo guard as Prompt and rejects redirected stdin
or an arbitrary reader before printing a label or consuming bytes.

Prompt, TypedPrompt, Select and Confirm propagate question, choice-list and
validation-output failures as `PromptError::Io` before reading the next response.
Accepted output prefixes are not replayed on a later call. Password failures
release raw mode only when the prompt enabled it; caller-owned raw mode remains
active. Scoped capture and noninteractive defaults retain their ordinary Console
semantics. The public failure matrix covers write, partial-write and flush errors;
real-PTY cases verify restoration without supplying a response to the failed prompt.

### 15.3 Implemented (No Longer Excluded)

`Markdown::from_path` and `Markdown::source_path` capture the absolute
document location once. Relative hyperlink and image destinations resolve
lexically against that location, including query and fragment references.
Existing schemes and network references are preserved. Rendering never
opens linked files. Disabling hyperlinks keeps the existing URL suffixes
and measurement. The `rich-markdown` command supplies this base for files.

With the `json` feature, `Json::stream_array` reads one top-level array and
passes each element to a fallible callback. Nested containers, number
precision, key ordering and depth limits match the ordinary reader. The
outer array contributes one level of nesting. A callback failure stops
input immediately and returns its original error. Success requires a
complete array followed only by whitespace through EOF. The `rich-json`
command exposes this mode through `--stream-array`.

Fixed `Columns` grids aggregate each visual column's minimum and maximum
widths after ordering and padding. When the minima fit, only the remaining
space is divided proportionally. Otherwise the grid falls back to proportional
shrinking. Segment cells measure tabs arithmetically and use lazy expansion
when rendered, including in a scrolling grid.

`Syntax::extra_syntax_set` consults a local registry before bundled grammars
at each detection step (filename, extension, alias, first line). The original
`syntax_set` option keeps a replacement registry isolated. The CLI's
`--syntax-dir` and `--theme-dir` extend the catalogs, file rendering and
streaming, with each grammar using its own registry's context identifiers.

`Syntax::render_stream` and `rich-syntax --stream` emit complete UTF-8 physical
lines before EOF. CR, LF and CRLF delimit lines. A final unterminated line gets
one newline. An explicit line range retains source numbering and lexer context
from the preceding input and can stop at a finite upper bound. Processing
keeps the current line, its rendered rows and tokenizer state. Errors stop
delivery without replaying rows. Gutter width grows with the source number,
blank rows omit guide lookahead and whole-document dedenting is unavailable.

`Console::use_theme` associates its guard with one specific overlay. Guard
destruction removes that overlay, not the current top of the stack. Surviving
inherited overlays are rebuilt from their original definitions against the
remaining themes; an `inherit=false` overlay remains independent of lower ones.
Manual removal makes later guard destruction a no-op, protecting replacement
themes. The base theme cannot be popped. Theme visibility remains Console-wide,
including across threads, and guards may move between threads without changing
which overlay they own. Named-style lookup still uses the current merged map.
These ownership guarantees are Rust behavior, not a claim of per-thread themes
or exact Python scoped-lifetime parity.

The following were previously listed as Phase 2+ items and are **now implemented**
in `rich_rust` (some behind feature flags):

- Progress bars & spinners (`renderables::progress`): standalone bars prioritize visible progress within allocated cells, preserve styled descriptions and links, and bound optional fields and finished messages. Known zero totals start complete. Count and byte updates share accounting; changing a byte total retains the count and immediately recomputes completion, reopening work when appropriate. Counters saturate, count-based completion uses exact integer comparisons, and ETA conversion handles out-of-range estimates without panicking.
- Emoji code replacement (`:name:`) and `Emoji` renderable (`emoji`, `renderables::emoji`)
- Syntax highlighting (feature `syntax`, `renderables::syntax`): source tabs/newlines reach the lexer before display formatting; common indentation can be removed with `dedent(true)` without renumbering excerpts. Unit, E2E, and unchanged Python reference cases cover these behaviors.
- Markdown rendering (feature `markdown`, `renderables::markdown`): configurable block/inline code themes and an inline lexer when `syntax` is also enabled; explicit block styles overlay highlighted code and padding. Code blocks reserve padding before wrapping and preserve source characters, literal spaces, blank rows, and four-cell tab stops. Markdown-only builds retain styled-text fallback with the same block geometry. All-feature and Markdown-only E2E suites pass. Narrow fenced-code wrapping intentionally corrects Python Rich 13.9.4 source loss; the original fixture is retained alongside an independently generated strict plain/ANSI reference.
- JSON pretty-printing (feature `json`, `renderables::json`): `RichMeasure` uses the same iterative token traversal and escaping as formatting. Minimum width is the longest formatted word, including adjacent punctuation; maximum is the longest natural logical line. Measurements honor key sorting, ASCII escapes, custom indentation and active Console tab stops, clamp to available width, and remain independent of explicit height. Measurement does not render styled segments or expand indentation strings; saturated arithmetic bounds extreme indentation and tab values.
- Traceback rendering (`renderables::traceback`)

`Spinner` provides configurable `interval(Duration)` and `speed(f64)` plus
deterministic `frame_at`/`render_at` access to an elapsed-time clock. The default
frame interval is 80ms; zero intervals use 1ms. Zero speed freezes the manually
selected starting frame, while negative and non-finite speeds select 1.0.
Normal-speed indexing uses integer nanoseconds. Direct Renderable output uses
time since construction, retained by clones, and respects allocated dimensions.
RichMeasure reserves the widest animation frame. Progress spinner columns use
the same frame selection with task active elapsed time, retaining paused and
finished-task behavior.

`Spinner::named` and FromStr expose all 73 Python Rich 13.9.4 animations,
retaining all 928 exact frames and source intervals. Discovery is sorted and
case-sensitive; unknown names return `SpinnerError::UnknownName` without
silently selecting another animation. Convenience constructors keep their
existing frames and timing independently of the named catalog.
`custom_owned(Vec<String>)` accepts runtime-defined frame strings; static and
owned animations share their storage across clones. Borrowed frame accessors
are tied to the spinner's lifetime, while segment rendering keeps its existing
static output lifetime by owning a selected runtime frame. Empty-frame and
invalid-speed behavior is unchanged. Public tests compare every catalog frame
and interval with independently extracted upstream fingerprints and exercise
owned output, Unicode measurement, Progress columns, and threaded Status updates.

`StatusOptions` combines a Spinner with LiveOptions. `Status::new` and
`with_options` start immediately and accept `Into<StatusContent>`, preserving
styles, links and literal strings. Defaults retain the simple 100ms spinner,
10Hz refresh and transient display. `update` replaces the message without I/O;
`set_spinner` replaces the animation; `update_with_spinner` changes both under
one state lock. Rendering snapshots the state before resolving the active
`status.spinner` theme or performing output. An explicit spinner style, including
an empty style, takes precedence. Status implements Renderable and RichMeasure
for composition. Text-compatible inputs retain the existing inline layout.
`StatusContent::renderable` stores an owned or shared child;
`StatusContent::measurable` also preserves its RichMeasure implementation.
Structured children use a borderless grid with a fixed widest-frame spinner
column and a one-cell gap, retaining active Console styling and child width/height
allocations. Too-narrow viewports show only the spinner and do not invoke the
child. Measurement never renders content; unmeasured children reserve the
available width. Child render, measure and replacement-drop callbacks execute
after the state lock is released, allowing reentrant updates.
`start`, `stop` and `refresh` are fallible, `is_started` reports active state,
and `console` exposes the owning Console. Invalid refresh rates return
InvalidInput. Noninteractive start writes the current content once per
start cycle through the fallible Console path; updates, refresh and stop produce
no additional output. Drop attempts cleanup, while explicit stop exposes errors.
Writer failure or an unwinding child renderer rolls back the failed start for
retry without cancelling a newer reentrant start.
`Live::is_started` reports its shared registration state without changing it.

Pretty and Inspect support opt-in presentation limits through `max_depth`,
`max_length`, and `max_string`. Depth starts at zero for the root value. Nonempty
groups at the depth limit display `...`; container limits retain the first
entries and show `... +N`; quoted-string limits retain complete escape sequences
and show the omitted Unicode scalar count after the closing quote. Character
literals remain intact. Unknown or malformed custom Debug output is preserved.
Validation and abbreviation use iterative traversal, including hidden children.
Pretty measurement and rendering use the same abbreviated representation.
Inspect applies limits independently to extracted field values, retaining all
rows; its fallback applies them to the whole value. These options do not limit
the execution or memory usage of the user's Debug implementation.

`Pretty::new` and `Inspect::new` borrow their input. Their `owned` constructors
retain a value without requiring Clone; `shared` retains an `Arc<T>`, including
unsized slices and Debug trait objects. All forms delegate Debug formatting to
the underlying value at measurement/render time, preserving alternate Debug
formatting, presentation options and Inspect's original type name. Ownership
enables stored compositions such as table entries, SharedLayout and Live without
leaking values or eagerly reducing them to strings. Shared values may use their
own interior mutability to publish new data between renders.

Syntax source-range styles use one-based physical line numbers and zero-based
Unicode character columns after dedenting and expanding tabs, before wrapping
or cropping. `stylize_range` overlays existing styles; `stylize_range_before`
applies underneath them. Excerpts retain source coordinates, and visible range
styles and links survive wrapping and viewport clipping.

`Syntax::highlight_range` clips valid source-coordinate styles to the returned
text when the marked range continues beyond the requested excerpt. Coordinates
are validated against the original normalized source, so a synthesized final
newline does not make a missing endpoint valid. Unicode columns, expanded tabs,
underlay/overlay ordering and hyperlinks retain their usual meaning.

Scoped syntax registries remain authoritative under the default palette. A
custom grammar named Rust uses its own parser and lexical scopes, including
multiline state and filename detection. The Rust compatibility scanner applies
only to the bundled registry.

The `syntax` feature adds a lazy supplementary two-face grammar registry.
Explicit language lookup tries the original Syntect registry first. File
detection searches filenames, extensions, aliases and first lines in that order,
preserving original-registry priority within each step. This supplies common
missing languages such as TypeScript/TSX, TOML, Dockerfiles, Kotlin, Swift and
PowerShell. A detected grammar retains its owning SyntaxSet through parsing;
resolving a shared grammar name again must not discard supplementary filename
matches. `Syntax::syntax_set` and `Markdown::syntax_set` keep custom registries
isolated. Both renderers support `extra_syntax_set` for a local registry
with bundled fallback. The two viewers share the directory flags, catalog
listing and validation before reading input. `available_languages` lists sorted unique names from both default
registries. Console, direct Syntax and Markdown block/inline highlighting share
this selection behavior, including embedded-language contexts.

When Syntax wrapping is enabled, the effective code width is the smaller of
the requested wrap limit and the allocated frame minus actual horizontal
padding and the line-number gutter. Reserving that space before wrapping keeps
source characters from being discarded by a later crop. Explicit `code_width`
still bounds the code column, and natural-width rendering adds padding outside
the requested wrap width. Disabled wrapping retains the existing crop behavior;
an allocation too narrow for its padding and gutter has no visible code cells.

The Syntax and Markdown `Renderable` adapters return no segments for zero-width
or zero-height allocations. An explicit `ConsoleOptions::height` clips output
to `min(height, max_height)`; `max_height` alone does not truncate ordinary
scrolling output. Syntax bounds padding and cropped tab expansion to the
available width, and limits wrapped expansion to the explicit row budget.
Source lines still reach the lexer before display cropping, preserving context
for subsequent visible lines. Direct `Syntax::render(None)` and
`Syntax::render(Some(0))` retain natural-width output. Clipping preserves styles
and hyperlinks on retained segments in both renderables.

Syntax selects the UTF-8 source prefix needed for the visible code cells before
retaining highlighted Text. The prefix includes a boundary-crossing character
for the existing tab/wide-character cropper and keeps boundary combining marks.
The Rust compatibility scanner emits borrowed slices into a bounded sink;
scope and RGB palettes share that sink and create Rich styles only for retained
tokens. RGB highlighting consumes Syntect's iterator directly. All tokenizers
continue through hidden suffixes and excerpt preludes to preserve the following
line's lexical state. This bounds retained styled output, not source normalization
or Syntect's physical-line parsing operations.

Markdown implements `RichMeasure` using its shared parsed events. Adjacent
inline formatting runs remain one measurement run, with Text's longest-word
minimum and natural-line maximum. Visible image labels, footnote references,
checkboxes and printed URL suffixes count; Markdown delimiters and hidden link
destinations do not. Measurements include nested list, quote and footnote
prefixes, H1 frame/padding thresholds, code side padding, and GFM Table geometry.
Code retains a flexible minimum like Syntax; rules retain the allocated maximum.
The result is clamped to available width and independent of explicit height.
Measurement does not render, invoke highlighters or expand prose tabs; highlighted
code follows Syntax source normalization and its four-cell tab policy. Shared
helpers keep list numbering, gutter bounds, fence languages, image fallback
labels and heading frame decisions aligned with rendering. Measured Panels,
Align, Columns and Table cells can therefore allocate natural Markdown widths
before rendering the document through the active Console.

`Markdown::style` is inherited by every non-control segment of the document,
including syntax fences, structural markers, frames, and line padding. Child
styles override its colors, explicit enabled or disabled attributes, links,
link IDs, and metadata. The final inheritance pass preserves text and geometry,
does not style an enclosing container, and is skipped for an empty base style.

Embedded HTML remains disabled by default. With `Markdown::html(true)` the
renderer and measurement use the same view of text from HTML blocks, block
boundaries, explicit breaks and paired bold, italic and strike tags. Markdown
syntax in raw blocks remains literal. Formatting pairs stay within one
Markdown parent. Attributes, comments and recognized script/style bodies are
ignored. Malformed markup may remain visible. This option does not sanitize
untrusted documents.

The Rust-only `Markdown::autolinks(true)` extension recognizes bare HTTP(S),
`www.` and ASCII email addresses inside parsed text runs. It uses GFM-style
domain, boundary and trailing-punctuation rules, after Markdown escapes and
entities have been decoded. Existing link/image structures and code/HTML nodes
are excluded. Generated destinations share the explicit-link encoder, styles,
printed-URL mode and width/height behavior. Normalized events are initialized
once on the shared document; toggling off reuses the original events and leaves
`source()` intact. This option defaults to false and is exposed by the Markdown
viewer as `--autolinks`; it does not replace the Markdown inline parser.

Markdown's intrinsic table measurement accumulates one minimum/maximum pair per
column and releases each measured cell. The native Table constraint and
decoration calculation consumes these accumulated bounds, retaining the same
padding, borders, fixed-width and available-width behavior. Later hidden rows
still contribute natural widths without retaining another full table body;
parsing and the cached source events continue to cover the whole document.

Markdown measures tab stops without expanding them. Allocated prose and headings
defer expansion to width-aware Text layout in scrolling and clipped output.
Table cells retain tabs through column allocation, and hidden rows contribute
measurements without expanded spaces. Discarded tab runs are skipped while
visible styles and hyperlinks remain intact. Natural-width output retains all
spaces. The active console's tab size applies to prose, headings and table cells;
standalone rendering and a zero console setting use eight-cell stops. Container
prefixes retain their own width.
Code blocks and explicitly syntax-highlighted inline code retain their Syntax
tab policy. Footnote labels use the parser's Unicode case folding once during
document parsing, so references and definitions share stable numbers through
reflow. Original source and every definition body remain available.

When `syntax` is enabled, Markdown's `syntax_set` and `theme_set` builders
accept the same shared syntect registries as Syntax. Both fenced blocks and
highlighted inline code receive them, including code in nested containers and
table cells. The grammar set replaces the built-in set; registered themes take
precedence over matching built-ins without hiding other built-in themes.
`inline_code_theme` overrides `code_theme` only for inline code. Cloning a
document shares its parsed source and registries. Unknown grammars and themes
retain the established independent, source-preserving fallbacks.

With an explicit height, Markdown prose and heading bodies reuse bounded Text
layout instead of expanding every tab and wrapping all hidden rows. Remaining
rows account for container gutters, hard/decoded line breaks, the H1 top border and the H2
leading blank row. Clipped heading frames do not move their bottom border into
the visible body. Center/right alignment, paragraph-final full justification,
styles and hyperlinks preserve the complete render's visible prefix. This
bounds layout and tab expansion; parsing/source storage and table width
measurement retain their existing whole-document behavior.
Decoded line breaks retain empty rows and repeat nested container prefixes in
both full and bounded output.

The default Rust compatibility scanner recognizes binary, octal and hexadecimal
integers, decimal fractions/exponents, and complete numeric suffix identifiers.
Numeric type suffixes use the existing type color; arbitrary macro suffixes stay
plain. Floating literals stop before range or member-access dots. Raw and Unicode
XID identifiers remain whole, and declaration-name state survives Rust whitespace,
comments and physical lines, including the hidden prelude of an excerpt. Other
tokens consume that state, so function-pointer types cannot mark unrelated later
names as declarations. Declaration/macro/call context takes precedence over
primitive-type spelling. The weak keyword `union` retains its existing identifier
color while permitting a following declaration name. Strings and comments retain
their independent lexical states. Source-coordinate styles and Markdown code use
the same token stream; these rules do not constitute a complete Rust parser.

The default non-Rust `python-rich-default` Syntax theme maps lexical scopes to
its compatibility palette. Strings, comments, escapes, interpolation expressions,
imports and declarations keep their semantic styles through excerpts, wrapping,
and Markdown code. Plain-text fallbacks do not infer token classes from literal
punctuation. Markdown source retains bold/italic attributes, including nested
emphasis. Explicit RGB/custom themes and the default Rust scanner retain their
existing paths. Scope classification is provided by Syntect and does not claim
exhaustive Pygments lexer parity.

Syntax's `ansi_dark` and `ansi_light` themes preserve terminal-native color
indices and absent backgrounds rather than converting an RGB theme. Unpadded
transparent rows retain their natural width. Explicit padding, background
overrides, custom gutter styles, and custom registries remain available. The
scope parser retains multiline lexical state through source excerpts, and
Markdown's block/inline theme builders use the same palettes. Token families
follow Syntect scopes; full Pygments classification parity is not established.

`Progress` separates display lifetime from task timing. Starting or stopping the
display does not start or stop task clocks. Pausing a task excludes the paused
interval from its active elapsed time; completion freezes that time. Changing a
total can reopen a completed task and clears stale rate samples. Counts use
checked `u64` arithmetic, and task identifiers are never reused. Noninteractive
output receives one final snapshot when the display stops, unless transient
output was requested.

Default shared rows reserve complete `completed/total` and percentage fields
before assigning description width. If the full status cannot fit, the row uses
a complete percentage; widths of one to three cells use a determinate bar.
Unknown-total rows retain the complete count or replace it with a spinner when
the count cannot fit. Descriptions flatten CR/LF and tabs, retain styled Unicode
spans and hyperlinks, and stay within the allocated cell width. Standalone bars
and default shared rows normalize only the needed source prefix, then expand
tabs through Text's visible-row cursor. One overflowing character is retained
for final cropping or ellipsis. Explicit description tab sizes remain effective;
zero uses one-cell stops. Plain finished-message strings use the rendering
Console's tab setting, with the same zero fallback. Stored task descriptions
and snapshots retain their complete source Text.

Console-rendered bars resolve `bar.complete`, `bar.finished`, `bar.back`, and
`bar.pulse` at render time. Built-in text, spinner, time, file-size, download, and
transfer-speed columns resolve their applicable `progress.*` styles from that
same active Console. Explicit component style builders, including empty styles,
replace the corresponding defaults; Text styles and spans remain effective.
Standalone rendering keeps its original palettes. Default task bars and
`BarColumn` use exact integer counts for completion, so `u64::MAX - 1` remains
unfinished when the total is `u64::MAX`, even if floating-point display values
round to completion.

`Progress::with_columns` and `set_columns` select shared column configurations;
`reset_columns` restores the compact default display. `ProgressColumn` receives
an immutable `TaskSnapshot` outside the task mutex and returns a text or renderable
table entry. Visible tasks share the table's column allocations; renderable cells
receive the active console. `with_table_column` controls width, ratio, alignment,
and wrapping. `render_with_console` lets custom columns inspect the rendering
Console and its current theme; its default calls `render`, and configured column
wrappers forward the hook. Closures `Fn(&TaskSnapshot) -> Text` are also columns.
Callbacks run outside the lifecycle lock and may stop or restart their display.
Requests made during an active lifecycle operation return after publishing the
desired state; the active operation reconciles the latest request before finishing.

Snapshots include `fields: BTreeMap<String, Text>`. `set_field`, `update_fields`,
and `remove_field` change metadata without altering counts or timing; multi-field
updates are atomic. Strings remain literal text, styled fields retain spans and
hyperlinks, and task resets retain fields. Built-in columns provide descriptions,
bars, spinners, percentages, counts, elapsed/remaining time, file sizes, and
transfer rates. These are Rust interfaces, not a claim of full Python API parity.

`TextColumn` compiles declarative templates from snapshot descriptions, custom
fields, identifiers, counts, percentages, rates, elapsed/remaining seconds, and
task flags. `new` keeps literal template text; `with_markup` validates markup at
construction and retains names in `render_text` output for the eventual rendering
Console. The preparing Console supplies standalone fallbacks. Replacement values
are inserted after markup parsing, retaining source text, base/span styles,
hyperlink IDs, and metadata. Template layers sit above the column base and below
each field's base and spans, including after padding and precision. Dynamic
markup tag attributes are rejected; a styled field can supply a dynamic hyperlink
directly.
The supported format grammar is `:[align][width][.precision][type]` with
`<`, `>`, or `^` alignment, terminal-cell text width/precision, optional `s`,
exact `u64` decimal counts with optional `d`, and decimal floating values with
optional `f`. An explicit `f` defaults to six fractional digits. Numeric zero
padding retains a leading minus sign. Width is bounded at 4096 and precision
at 64. Nested fields, unsupported conversions, and invalid specifications fail
with a typed error before rendering. Unavailable metrics and absent keys use
a styled configurable fallback (`?` by default); unknown totals also make the
percentage unavailable. Zero totals remain 100 percent. The column supports
base styling, alignment, optional highlighters, and standard table-column
configuration without reading a new clock or holding the task mutex.

`Progress::track` creates an iterator task, deriving its total only from an exact
size hint. Counts advance for consumed items, including yielded errors and items
skipped by iterator methods, before application processing. `ProgressIterator`
(also named `ProgressIter`) is fused: after either end first returns `None`,
neither end is polled again. For a task created by `track`, first exhaustion sets
a still-unknown total to the consumed count and completes the task. `track_task`
attaches to an existing task without resetting its count, total, or timing
configuration; exhaustion never finalizes an attached task. The application
calls `finish_task` when all producers of an unknown-total shared task are done.
Early drop and panic retain partial progress without inventing completed work.

`track_read`/`track_write` create byte tasks, while `wrap_read`/`wrap_write` attach
to existing tasks without resetting them. Readers count successful reads or
consumed buffered bytes; writers count accepted bytes, including short writes.
Convenience methods such as `read_exact`, `read_to_end`, and `write_all` preserve
successful partial transfers before a later error. The counts describe transfer,
not durable storage. Unknown-total I/O stays open after EOF, flush, and drop;
the application calls `finish_task` after the complete operation succeeds.

Readers forward `BufRead` when supported by the source. `fill_buf` only peeks;
`consume` counts bytes observed through the adapter and clamps to that available
buffer. Readers and writers forward `Seek` without adding progress; rereading
bytes counts another transfer. `get_ref`, `get_mut`, and `into_inner` expose the
underlying source. Direct operations through `get_mut` bypass accounting, and
buffered readers need a new `fill_buf` after mutable access, a seek, or a read
error before consuming buffered bytes again. Failed operations and flushes add
no bytes. Extracting the source does not flush it or finish its task.

The first bookkeeping failure is retained by `tracking_error()` and stops further
accounting without discarding items or changing the underlying I/O result. In
particular, a task-update failure never turns accepted I/O into an error that
could cause a damaging retry. Adapters do not manage the display lifetime.
These semantics live in `src/renderables/progress/tracking.rs` and do not imply
complete Python API or output parity.

Renderable text and strings wrap at the parent's available width. Explicit
height allocations constrain their output; the terminal's current viewport
height alone does not truncate ordinary scrolling text. Responsive padding and
alignment pass width and explicit height constraints to their children on each
render. Tree text wraps after accounting for guide widths, with continuation
guides on every physical line. `TreeNode::from_renderable` and
`Tree::from_renderable` retain an owned or borrowed child and subtract guides and
icons from its available width. Explicit height limits constrain the complete
tree flow; labels keep natural heights. An empty renderable contributes no label
row, while explicit blank rows retain their guides. Collapsed renderable labels
put `[...]` on a separate row. `TreeNode::label()` returns `Option<&Text>` because
a renderable label is not flattened into text.

`Tree::style` and `TreeNode::style` provide an inherited label base, beneath
explicit text spans and renderable segment styles. A node's `guide_style`
overrides the inherited guide style for connectors to its children; the
connector entering that node still belongs to its parent. Each ancestor prefix
retains its own style on wrapped and multiline labels. Hidden-root styles are
inherited, and sibling overrides do not leak. Existing `highlight_style` is a
final label overlay. Node backgrounds extend under guides unless a guide
background explicitly overrides them.

Automatic Unicode guides select heavy glyphs for bold and double glyphs for
`underline2`, with bold taking precedence. Explicit ASCII, bold, double, or
rounded guide selections stay fixed. Bold and double-underline attributes are
removed from guide output after selecting glyphs. Label attributes remain
unchanged. These style rules do not change the established hidden-root geometry
or collapsed-marker layout.

`TreeNode::from_measurable` and `Tree::from_measurable` retain a child's
`RichMeasure` implementation. Tree measurement visits only visible nodes,
accounts for guide/icon/collapse widths, and forwards the active console and
reduced width without rendering children. Unmeasured labels use a conservative
available-width bound. A tree passed to `Columns::push_measurable` can therefore
pack at its natural width and reflow when the available width changes.

`Columns::from_renderables` and `push` retain owned or borrowed entries and render
them only after width allocation. Multiline cells retain their blank rows and
styles; shorter neighbors are padded to the row height. `push_measurable` uses
`RichMeasure` to pack entries automatically without speculative rendering.
Unmeasured renderables use the available width unless `column_width` supplies
a preferred content width. This width excludes padding and gutters and drives
automatic column-count selection on every resize. `expand(false)` retains the
preference when it fits; constrained widths shrink columns and expansion may grow
them. Zero selects one cell. An explicit `column_count` overrides automatic
packing. `column_first` and `right_to_left`
control item order. Packing reevaluates candidate groupings so unequal-width
entries can fit into fewer columns when a wider grouping fails. The existing
`equal_width(true).expand(true)` spacing is preserved; the implementation is not
complete Python Rich layout parity.

---

Tables resolve infeasible fixed and minimum column widths before rendering their
children. Feasible constraints retain their existing proportional allocation;
infeasible constraints cap the widest columns first, preserving short fixed-width
status columns when space permits. Horizontal padding is also bounded before generating
separators, row padding, titles, or captions, including extreme integer inputs.
Unavoidable border cells are cropped when the viewport is narrower than the
decoration itself. Custom Progress rows use the renderable-entry table API.

## 16. Live Display System

> Source: `rich/live.py` (401 lines), `rich/live_render.py` (107 lines)

The `Live` class provides auto-updating display of renderables with cursor manipulation
and screen refresh. It's the foundation for progress bars, status spinners, and any
dynamic terminal UI.

For active non-screen frames, Rust Live passes a visible-prefix budget into
renderers before collecting their segments. Crop and Ellipsis allow one row
beyond the remaining viewport space to detect overflow without replacing an
exact-fit final row with an ellipsis. Separators between stacked displays count
against that space. The independent `height_limit` retains the original terminal
size and explicit height allocation, so panel borders and layout splits do not
move. Built-in flowing renderers stop at this prefix; arbitrary custom renderers
remain subject to final segment clipping. Visible refreshes and final snapshots
continue to render their full output.

Rust `Live` counts public handles separately from internal hook and worker
references. Dropping a clone only stops its registration when it is the last
public handle. Console registrations are removed by identity, so nested lives
can stop out of order. The original session driver retains its cursor, alternate
screen, redirection and refresh settings until all registrations stop; it no
longer contributes content once its own registration ends. Final output comes
from the last active display, and cleanup removes only the session's own hook.

Console prepares Live content outside the writer lock, including user render
factories. Before writing, it checks the driver and registration generation;
obsolete frames are prepared again without duplicating the pending ordinary
record. Stopping from a render callback therefore does not reenter the writer
mutex. Each refresh worker has its own stop token, and cleanup never joins the
calling refresh or redirected-output thread.

Static content is held in an `Arc` snapshot and rendered after releasing the
content lock. Replaced content and factory captures are dropped outside their
locks, allowing user rendering and destruction to update the display. An active
static `update(content, true)` invalidates older prepared frames before its
immediate refresh. Deferred updates and builder replacements preserve in-flight
snapshots, so rendering one display can update a later sibling without forcing
the whole frame to retry. Inactive static content and content overridden by a
render factory do not invalidate the session. Independent displays do not share
an atomic content snapshot.

The final registration keeps the session hook and cursor state until its final
content has been prepared. Console then checks the registration list and writes
the final frame and terminal cleanup under the writer lock. Concurrent ordinary
output remains above the display during preparation. If another display joins
before teardown completes, the session and its refresh driver remain active.
Stdio overrides are released after unlocking the writer.

Initialization and final retirement/restoration on one Console are serialized
by a separate transition lock. User rendering, captured Rust buffer flushes,
and worker/reader/pump joins stay outside that lock. The stdio slot is taken and
unlocked before restoration;
the saved Console writer and OS overrides are restored before another root may
start. Worker publication checks the current driver and a nonempty registration
list while holding the transition lock, preventing a late start from leaving an
orphan refresh thread. Rollback of an obsolete startup still reconciles the
worker for surviving registrations.

Process-wide stdout/stderr capture has an exclusive shared lease across
Consoles. A new root reserves it before registration or terminal writes; an
active or retiring capture causes `WouldBlock` without changing the refused
display. Nested displays reuse their Console's driver and capture policy. The
registry mutex protects only the ownership check, actual stdout terminal probe,
and reservation. The lease, rather than a mutex guard, survives initialization,
rollback, restoration, and worker retirement. The startup guard releases its
extra lease reference before initial user rendering so a callback can stop and
restart the session. Actual descriptor checks also handle Consoles constructed
while the previous owner redirected stdout to a pipe. Cached rendering
capabilities remain unchanged. No capture is installed for nonterminal stdout.
Unix overrides save their original descriptors in owned, close-on-exec Files.
Installation flushes buffered Rust output while holding the corresponding
standard-stream lock. Normal teardown flushes only captured streams while their
readers are active, before taking lifecycle, override, or Console writer locks.
It releases the stdio slot lock before those flushes, so a standard-stream lock
holder can still print through Console or stop an already retiring handle.
Descriptor restoration never waits for a standard-stream lock; it reinstates
the original flags and drops the saved File. Capture cycles do not retain those
copies. Writes concurrent with stop may cross the restoration boundary; the
drain guarantee covers bytes already accepted by the capture pipes. Failed
installation restores without flushing into a pipe that may not have a reader.
The non-Unix override implementation remains platform-specific.
The pump itself retains a lease reference through its final output. When a pump
callback stops its own session, teardown skips joining that calling thread;
capture remains reserved until the callback, queued output, and tail flushes
finish. A capture restart from that callback receives `WouldBlock` and can retry
after the pump exits. This does not affect restart from the initial caller-side
render callback, which has no retiring pump output to finish.

Capture readers tag chunks with their source stream. The pump routes them to
independent line-buffered `LiveWriter`s, preserving split Unicode scalars, ANSI
state, and incomplete lines without combining stdout and stderr bytes. Complete
lines use the existing proxy decoder and Console output pipeline, including
CRLF normalization and color policy; malformed UTF-8 is replaced within that
line rather than delaying later output. The pump receives until every reader
sender disconnects, then each writer flushes its received partial tail. An empty
queue between reader chunks is not treated as completion. Ordering follows
received complete lines, not a shared byte order across the two streams.

Proxy delivery uses the fallible Console text pipeline, preserving wrapping,
styles, links, hooks, and scoped captures. A direct `Write::write` accepts all
source bytes or returns an error before accepting any new input. If rendering
the accepted complete lines fails, their source bytes stay consumed and the
error is deferred to the next write or flush. `write_all` collects that delivery
error before returning; its input may already have been accepted. Empty
`write_all` leaves pending errors untouched. An unattempted partial tail remains
buffered. Explicit `flush` reports pending errors before emitting the tail, or
flushes the physical writer when no tail exists. Scoped captures do not flush
the physical sink. Interrupted sink flushes retry only the flush, never the
rendered bytes.

The pump retains its first delivery error but continues consuming all messages
and attempts both nonempty tails. Completed lines already flush their output;
empty streams are not flushed again after stdio restoration. Ordinary teardown
returns the pump's first error after restoration and worker joins, unless an
earlier error takes precedence. A pump worker panic becomes an I/O error. A
stop invoked by the pump itself cannot join that thread or report its later
delivery errors.

On Unix, capture readers use nonblocking pipes and poll a separate cancellation
pipe. Stop restores stdio before signaling cancellation. Each reader takes one
snapshot of the unread kernel byte count when it observes shutdown and drains
that finite prefix; already queued chunks remain included. Quiet inherited or
duplicated writers do not hold reader joins open, and continuing writers cannot
extend the snapshot. Writes after the snapshot are outside this delivery
guarantee and may fail once the reader closes. Reader and pump handles are
joined, except that a pump stopping itself finishes after its callback returns.
This bounds reader retirement, not arbitrary user callbacks or output writes.
The non-Unix reader implementation still uses blocking reads, so its inherited
writer and unread-pipe limitations remain tracked in `bd-lvdr`.

All pipes are prepared before stdout/stderr replacement. Readers start before
either override can receive concurrent output; the saved Console writer is
published before the initialization transition finishes. The pump waits for
that transition before replaying captured output. Fallible worker creation
restores partial state and cancels and joins existing readers before returning
the startup error.
No pump callback survives a failed startup. Concurrent output during such a
failure has no replay guarantee.

Unix overrides own close-on-exec saved descriptors and restore idempotently.
Teardown restores the process descriptors while Console still writes through
its saved File, then switches the Console writer back; this avoids replaying
pump output into its own pipe. Override mutexes are released before acquiring
the Console writer lock. Failed startup and normal teardown release saved
descriptors; explicit stop reports a captured-stream flush or Unix restoration
error after attempting both streams and joining workers, unless an earlier
final-output error or panic takes precedence.

A process stdio `flush()` does not transmit a flush event through an OS pipe;
callers requiring immediate partial output can use and flush a `LiveWriter`
proxy.

Proxy flush prints a complete partial line with its established newline. If
trailing bytes can still complete a UTF-8 character, or a final escape command
is unfinished, the complete raw logical line remains buffered. ANSI completeness
probing leaves decoder style and hyperlink state untouched. The underlying
console is still flushed, and a failure does not consume the deferred line.
`LiveWriter::finish` supplies an actual EOF boundary: malformed UTF-8 is replaced,
unfinished ANSI commands use the decoder's existing discard/recovery behavior,
and attempted output is consumed once even if delivery fails. It reports a
previously deferred output error before consuming a remaining tail, allowing
the caller to handle the error and finish again. The process capture pump uses
this finalizer for both stream tails after its readers have completed.

Startup owns a registration generation. Failed terminal setup or initial
refresh removes only that registration and attempts cleanup without rendering
the failed content again. A callback-started child retains the original driver;
a callback restart of the same Live has a newer generation and survives rollback
of the earlier attempt. Explicit stopping returns the first I/O error from final
output or cleanup. Each cleanup control is attempted even when an earlier write
fails, with the writer held throughout to preserve terminal output ordering.
`Drop` remains best-effort because it cannot return an I/O result.

With panic unwinding enabled, a final renderable or final render hook panic is
retained while terminal and stdio cleanup is attempted, then resumed with its
original payload. Dropping the last handle during an existing unwind skips
final user rendering and hooks. When no final frame was written, cleanup uses
the previously displayed shape: transient output erases only its own rows,
while persistent output receives a hook-free newline before ordinary output
resumes. A callback-created child or replacement retains its active session.
This guarantee does not cover `panic = "abort"` or a writer that itself panics
during cleanup; ordinary writer I/O errors still attempt all cleanup operations.

**Implementation note (Rust):** `src/live.rs` implements Live with nested Live stacking,
alternate screen support, overflow handling, and an auto-refresh thread. Stdout/stderr
redirection is supported via process-wide stdio overrides in interactive terminals
(`LiveOptions.redirect_stdout` / `redirect_stderr`), and proxy writers are also available
(`Live::stdout_proxy()` / `Live::stderr_proxy()`). Jupyter-specific behavior is not supported.

Noninteractive Live refreshes do not prepare frames or start a refresh worker.
They also do not reserve process stdout/stderr capture, even if those process
streams happen to be terminals. Ordinary console prints retain their ordering.
Stopping the final active handle emits its latest content once when the driver
is nontransient, preserving source newlines and bypassing viewport-height
clipping. Transient sessions produce no final snapshot. Final writes and flushes
remain fallible for both Live and Progress, with registration cleanup completed
before the error is returned and no automatic replay of attempted output.

Nested `start(true)` refreshes the shared frame immediately; a failed initial
refresh rolls back only that registration's lifecycle generation. Nested and
out-of-order stops redraw survivors even without an automatic refresh worker,
and output failure does not resurrect a stopped registration. Same-thread
refresh requests made during Live preparation on the same Console join the
outer frame. Registration changes invalidate that preparation, so the outer
operation retries after callbacks release their application locks. Independent
Consoles and threads retain their own preparation scopes. Final self-stop skips
recursive final rendering; a final callback's replacement is rendered after the
callback returns, with its surviving worker reconciled before that redraw.

The installed Live hook checkpoints the prior physical frame geometry under
the Console writer lock. An attempt that writes zero bytes, including a later
hook panic before encoding, restores that checkpoint before releasing the lock.
Accepted bytes, writer panics with unknown output, and flush failures retain the
attempted geometry. Exact recovery from partially delivered ANSI sequences is
not guaranteed. Application callbacks and writers can still block across threads.

### 16.1 Data Structures

#### VerticalOverflowMethod

```rust
enum VerticalOverflowMethod {
    Crop,      // Truncate lines that exceed terminal height
    Ellipsis,  // Show "..." indicator for overflow
    Visible,   // Allow content to overflow (used on final render)
}
```

#### Live Configuration

```rust
struct Live {
    // Core state
    renderable: Option<Box<dyn Renderable>>,
    console: Console,
    started: bool,
    nested: bool,                              // True if nested inside another Live

    // Display options
    screen: bool,                              // Use alternate screen buffer
    alt_screen: bool,                          // Alternate screen is currently active
    transient: bool,                           // Clear output on exit (auto-true if screen=true)
    vertical_overflow: VerticalOverflowMethod, // Default: Ellipsis

    // Refresh control
    auto_refresh: bool,                        // Default: true
    refresh_per_second: f64,                   // Default: 4.0
    refresh_thread: Option<RefreshThread>,

    // I/O redirection
    redirect_stdout: bool,                     // Default: true
    redirect_stderr: bool,                     // Default: true
    restore_stdout: Option<Box<dyn Write>>,
    restore_stderr: Option<Box<dyn Write>>,

    // Internal
    lock: RwLock<()>,                          // Thread-safe refresh
    live_render: LiveRender,
    get_renderable: Option<Box<dyn Fn() -> Box<dyn Renderable>>>,
}
```

### 16.2 Constructor Parameters

| Parameter | Type | Default | Description |
|-----------|------|---------|-------------|
| `renderable` | `Option<RenderableType>` | `None` | Initial content to display |
| `console` | `Option<Console>` | Global console | Target console for output |
| `screen` | `bool` | `false` | Use alternate screen mode |
| `auto_refresh` | `bool` | `true` | Enable automatic refresh thread |
| `refresh_per_second` | `f64` | `4.0` | Refresh rate (must be > 0) |
| `transient` | `bool` | `false` | Clear display on exit |
| `redirect_stdout` | `bool` | `true` | Redirect stdout through console |
| `redirect_stderr` | `bool` | `true` | Redirect stderr through console |
| `vertical_overflow` | `VerticalOverflowMethod` | `Ellipsis` | Overflow handling |
| `get_renderable` | `Option<Fn() -> Renderable>` | `None` | Dynamic content callback |

**Validation:**
- `refresh_per_second` must be > 0 (assertion in Python)
- If `screen=true`, `transient` is forced to `true`

### 16.3 Refresh Thread

When `auto_refresh=true`, a daemon thread periodically calls `refresh()`:

```rust
struct RefreshThread {
    live: Arc<Live>,
    refresh_per_second: f64,
    done: AtomicBool,
}

impl RefreshThread {
    fn run(&self) {
        let interval = Duration::from_secs_f64(1.0 / self.refresh_per_second);
        while !self.done.load(Ordering::Relaxed) {
            thread::sleep(interval);
            if !self.done.load(Ordering::Relaxed) {
                self.live.refresh();
            }
        }
    }

    fn stop(&self) {
        self.done.store(true, Ordering::Relaxed);
    }
}
```

### 16.4 Lifecycle: start() and stop()

#### start() Sequence

```rust
fn start(&mut self, refresh: bool) {
    if self.started { return; }
    self.started = true;

    // 1. Register with console (returns false if already has active Live)
    if !self.console.set_live(self) {
        self.nested = true;
        return;  // Nested Live delegates to parent
    }

    // 2. Enable alternate screen if requested
    if self.screen {
        self.alt_screen = self.console.set_alt_screen(true);
    }

    // 3. Hide cursor
    self.console.show_cursor(false);

    // 4. Enable I/O redirection
    self.enable_redirect_io();

    // 5. Push render hook for output interception
    self.console.push_render_hook(self);

    // 6. Initial refresh (optional, if renderable provided)
    if refresh {
        if let Err(e) = self.refresh() {
            self.stop();  // Clean up on error
            return Err(e);
        }
    }

    // 7. Start refresh thread
    if self.auto_refresh {
        self.refresh_thread = Some(RefreshThread::new(self, self.refresh_per_second));
        self.refresh_thread.as_ref().unwrap().start();
    }
}
```

#### stop() Sequence

```rust
fn stop(&mut self) {
    if !self.started { return; }
    self.started = false;

    // 1. Clear console's live reference
    self.console.clear_live();

    // 2. Handle nested case
    if self.nested {
        if !self.transient {
            self.console.print(&self.renderable);
        }
        return;
    }

    // 3. Stop refresh thread
    if self.auto_refresh {
        if let Some(thread) = self.refresh_thread.take() {
            thread.stop();
        }
    }

    // 4. Final render with full overflow visibility
    self.vertical_overflow = VerticalOverflowMethod::Visible;

    // 5. Clean up
    if !self.alt_screen && !self.console.is_jupyter() {
        self.refresh();
    }

    self.disable_redirect_io();
    self.console.pop_render_hook();

    if !self.alt_screen && self.console.is_terminal() {
        self.console.line();  // Add final newline
    }

    self.console.show_cursor(true);

    if self.alt_screen {
        self.console.set_alt_screen(false);
    }

    // 6. Clear transient output
    if self.transient && !self.alt_screen {
        self.console.control(self.live_render.restore_cursor());
    }
}
```

### 16.5 Context Manager Usage

```rust
impl Live {
    fn enter(&mut self) -> &mut Self {
        self.start(self.renderable.is_some());
        self
    }

    fn exit(&mut self) {
        self.stop();
    }
}

// Usage:
// with Live(table) as live:
//     live.update(new_table)
```

### 16.6 LiveRender: Cursor Positioning

`LiveRender` tracks the rendered shape for cursor restoration:

```rust
struct LiveRender {
    renderable: Box<dyn Renderable>,
    style: Style,
    vertical_overflow: VerticalOverflowMethod,
    shape: Option<(usize, usize)>,  // (width, height) of last render
}

impl LiveRender {
    /// Generate control codes to position cursor at render start
    fn position_cursor(&self) -> Control {
        if let Some((_, height)) = self.shape {
            Control::new(vec![
                ControlCode::CarriageReturn,
                ControlCode::EraseInLine(2),
                // Move up and erase for each line
                ...(0..height-1).flat_map(|_| vec![
                    ControlCode::CursorUp(1),
                    ControlCode::EraseInLine(2),
                ])
            ])
        } else {
            Control::new(vec![])
        }
    }

    /// Generate control codes to clear render and restore cursor
    fn restore_cursor(&self) -> Control {
        if let Some((_, height)) = self.shape {
            Control::new(vec![
                ControlCode::CarriageReturn,
                ...(0..height).flat_map(|_| vec![
                    ControlCode::CursorUp(1),
                    ControlCode::EraseInLine(2),
                ])
            ])
        } else {
            Control::new(vec![])
        }
    }
}
```

### 16.7 Rendering with Overflow Handling

```rust
impl Renderable for LiveRender {
    fn rich_console(&self, console: &Console, options: &ConsoleOptions) -> Vec<RenderItem> {
        let lines = console.render_lines(&*self.renderable, options, Some(&self.style), false);
        let shape = Segment::get_shape(&lines);
        let (_, height) = shape;

        let mut result_lines = lines;

        // Handle overflow
        if height > options.size.height {
            match self.vertical_overflow {
                VerticalOverflowMethod::Crop => {
                    result_lines = result_lines[..options.size.height].to_vec();
                }
                VerticalOverflowMethod::Ellipsis => {
                    result_lines = result_lines[..options.size.height - 1].to_vec();
                    let ellipsis = Text::new("...")
                        .overflow(OverflowMethod::Crop)
                        .justify(JustifyMethod::Center)
                        .style_name("live.ellipsis");
                    result_lines.push(console.render(&ellipsis));
                }
                VerticalOverflowMethod::Visible => {
                    // Allow overflow (used for final render)
                }
            }
        }

        // Update shape for cursor positioning
        self.shape = Some(Segment::get_shape(&result_lines));

        // Yield lines with newlines
        let mut segments = Vec::new();
        for (idx, line) in result_lines.iter().enumerate() {
            segments.extend(line.clone());
            if idx < result_lines.len() - 1 {
                segments.push(Segment::line());
            }
        }
        segments
    }
}
```

### 16.8 Console Integration: RenderHook

Live implements `RenderHook` to intercept all console output:

```rust
trait RenderHook {
    fn process_renderables(&self, renderables: Vec<ConsoleRenderable>) -> Vec<ConsoleRenderable>;
}

impl RenderHook for Live {
    fn process_renderables(&self, renderables: Vec<ConsoleRenderable>) -> Vec<ConsoleRenderable> {
        self.live_render.vertical_overflow = self.vertical_overflow;

        if self.console.is_interactive() {
            // Active terminal: prepend cursor reset, append live render
            let reset = if self.alt_screen {
                Control::home()
            } else {
                self.live_render.position_cursor()
            };
            vec![reset, ...renderables, self.live_render.clone()]
        } else if !self.started && !self.transient {
            // Non-TTY final output
            vec![...renderables, self.live_render.clone()]
        } else {
            renderables
        }
    }
}
```

### 16.9 Nested Live Handling

Multiple Live instances can be active simultaneously via the Console's `_live_stack`:

```rust
// In Console:
struct Console {
    live_stack: Vec<Arc<Live>>,
    // ...
}

impl Console {
    fn set_live(&mut self, live: &Live) -> bool {
        if self.live_stack.is_empty() {
            self.live_stack.push(Arc::new(live.clone()));
            true  // First Live, proceed normally
        } else {
            self.live_stack.push(Arc::new(live.clone()));
            false // Nested Live
        }
    }

    fn clear_live(&mut self) {
        self.live_stack.pop();
    }
}

// In Live.renderable property:
fn renderable(&self) -> Box<dyn Renderable> {
    let live_stack = &self.console.live_stack;
    if !live_stack.is_empty() && Arc::ptr_eq(&live_stack[0], &Arc::new(self)) {
        // First Live renders entire stack as Group
        Group::new(live_stack.iter().map(|l| l.get_renderable()).collect())
    } else {
        self.get_renderable()
    }
}
```

### 16.10 I/O Redirection

When active, Live intercepts stdout/stderr to prevent output from disrupting the display:

```rust
struct FileProxy {
    console: Console,
    original: Box<dyn Write>,
}

impl Write for FileProxy {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // Route through console which handles cursor positioning
        let text = String::from_utf8_lossy(buf);
        self.console.print(&text);
        Ok(buf.len())
    }
}

impl Live {
    fn enable_redirect_io(&mut self) {
        if self.console.is_terminal() || self.console.is_jupyter() {
            if self.redirect_stdout {
                self.restore_stdout = Some(io::stdout());
                // Redirect stdout to FileProxy
            }
            if self.redirect_stderr {
                self.restore_stderr = Some(io::stderr());
                // Redirect stderr to FileProxy
            }
        }
    }

    fn disable_redirect_io(&mut self) {
        if let Some(stdout) = self.restore_stdout.take() {
            // Restore original stdout
        }
        if let Some(stderr) = self.restore_stderr.take() {
            // Restore original stderr
        }
    }
}
```

### 16.11 update() and refresh()

```rust
impl Live {
    /// Update the renderable content
    fn update(&mut self, renderable: impl Into<RenderableType>, refresh: bool) {
        let renderable = renderable.into();

        // Convert string to Text if needed
        let renderable = if let RenderableType::String(s) = renderable {
            self.console.render_str(&s)
        } else {
            renderable
        };

        let _guard = self.lock.write();
        self.renderable = Some(Box::new(renderable));

        if refresh {
            self.refresh();
        }
    }

    /// Refresh the display
    fn refresh(&self) {
        let _guard = self.lock.read();
        self.live_render.set_renderable(self.renderable());

        if self.nested {
            // Delegate to parent Live
            if let Some(parent) = self.console.live_stack.first() {
                parent.refresh();
            }
            return;
        }

        if self.console.is_terminal() && !self.console.is_dumb_terminal() {
            self.console.print(Control::new(vec![]));  // Triggers render hook
        } else if !self.started && !self.transient {
            // Non-TTY or dumb terminal: allow final output
            self.console.print(Control::new(vec![]));
        }
    }
}
```

### 16.12 Non-TTY and Dumb Terminal Behavior

| Scenario | Behavior |
|----------|----------|
| Interactive TTY | Full live updating with cursor positioning |
| Non-interactive (piped) | No live updates; final render only if `transient=false` |
| Dumb terminal | No live updates; final render only if `transient=false` |
| Jupyter | IPython widget display with `clear_output(wait=True)` |

### 16.13 Alternate Screen Mode

`Screen::new(child)` renders a complete terminal rectangle. The child receives
the allocated width and height. Rows are cropped in display cells, then padded
to the viewport, including blank rows below the child. The last row has no
trailing newline. An alternate-screen Live refresh uses this same geometry so a
smaller replacement frame clears text left by its predecessor.

When `screen=true`, Live uses the alternate screen buffer:

- On start: `set_alt_screen(true)` switches to alternate buffer
- Cursor positioning uses `Control::home()` instead of `position_cursor()`
- On stop: `set_alt_screen(false)` restores primary buffer
- `transient` is forced to `true` (alternate screen is always cleared)

### 16.14 Default Styles

| Style Name | Purpose |
|------------|---------|
| `live.ellipsis` | Style for the "..." overflow indicator |

### 16.15 Thread Safety

- `_lock` (RLock in Python, RwLock in Rust) protects all state modifications
- Refresh thread acquires lock before calling refresh()
- User code calling update()/refresh() also acquires lock
- Nested Live instances delegate refreshes atomically

### 16.16 Edge Cases

1. **Exception during refresh:** If initial refresh fails, `stop()` is called to clean up
2. **Zero-height terminal:** Overflow handling still applies; content may be fully cropped
3. **Rapid updates:** Lock ensures only one refresh at a time; missed updates are fine
4. **Nested Live with transient parent:** Each Live tracks its own transient flag
5. **Already started:** Calling `start()` when already started is a no-op
6. **Already stopped:** Calling `stop()` when not started is a no-op

---

## 17. Layout System

> Source: `rich/layout.py` (443 lines), `rich/region.py` (11 lines)

The `Layout` class divides a fixed-height terminal area into rows and columns,
enabling dashboard-style interfaces with multiple panes. It uses ratio-based
distribution for flexible sizing.

**Implementation note (Rust):** `src/renderables/layout.rs` provides ratio-based
row/column splitting, named lookup, and placeholder rendering. It does not maintain
an internal render-map cache or debug tree view.

Rust `Layout<'a>` and `SharedLayout<'a>` retain pane renderables that own or
borrow application data for `'a`. The lifetime propagates through children,
named replacement, split operations and transactional edits. Cloning copies
the geometry and shares renderable objects without formatting or cloning their
underlying values. A shared snapshot returns `Layout<'a>` and can outlive the
handle that created it while the borrowed application data remains alive.
Borrowed shared layouts support scoped workers; owned `'static` layouts remain
appropriate for Live and unscoped threads. These lifetime bounds do not change
the rendering, measurement or locking algorithms.

`Layout::shared()` moves a configured tree into a `SharedLayout`. Cloning the
handle retains the same tree, so application workers can update named panes
after a clone has been moved into Live. Named content, geometry and split
mutations apply atomically and return `NotFound` for unknown names. A render or
named screen refresh copies the tree geometry and shared renderable references,
then releases the mutation lock before invoking children. Concurrent changes
appear in subsequent snapshots. Replaced contents, removed subtrees and rejected
arguments are dropped outside the lock. `snapshot()` returns an independent
layout tree whose renderable objects remain shared. Geometry changes still
require a complete redraw before a named-pane refresh.

### 17.1 Data Structures

#### Region

```rust
/// Rectangular region of the screen
struct Region {
    x: usize,      // Horizontal position (0 = left edge)
    y: usize,      // Vertical position (0 = top edge)
    width: usize,  // Width in cells
    height: usize, // Height in lines
}
```

#### LayoutRender

```rust
/// Result of rendering a single layout region
struct LayoutRender {
    region: Region,
    render: Vec<Vec<Segment>>,  // Lines of segments
}

type RegionMap = HashMap<Layout, Region>;
type RenderMap = HashMap<Layout, LayoutRender>;
```

#### Layout Configuration

```rust
struct Layout {
    // Content
    renderable: Box<dyn Renderable>,  // Content or placeholder
    name: Option<String>,             // Identifier for lookup

    // Size constraints
    size: Option<usize>,              // Fixed size (None = flexible)
    minimum_size: usize,              // Default: 1
    ratio: usize,                     // Flex ratio, default: 1

    // State
    visible: bool,                    // Default: true
    splitter: Box<dyn Splitter>,      // Row or Column, default: Column
    children: Vec<Layout>,            // Sub-layouts

    // Internal
    render_map: RenderMap,            // Last render result
    lock: RwLock<()>,                 // Thread safety
}
```

### 17.2 Constructor Parameters

| Parameter | Type | Default | Description |
|-----------|------|---------|-------------|
| `renderable` | `Option<RenderableType>` | Placeholder | Content to display |
| `name` | `Option<String>` | `None` | Identifier for `layout["name"]` lookup |
| `size` | `Option<usize>` | `None` | Fixed size in cells/lines |
| `minimum_size` | `usize` | `1` | Minimum allowed size |
| `ratio` | `usize` | `1` | Flex ratio for size distribution |
| `visible` | `bool` | `true` | Whether to render this layout |

### 17.3 Splitter Abstraction

```rust
trait Splitter {
    fn name(&self) -> &str;
    fn get_tree_icon(&self) -> &str;
    fn divide(&self, children: &[Layout], region: Region) -> Vec<(Layout, Region)>;
}
```

#### RowSplitter (Horizontal)

Divides region horizontally (children side by side):

```rust
struct RowSplitter;

impl Splitter for RowSplitter {
    fn name(&self) -> &str { "row" }
    fn get_tree_icon(&self) -> &str { "[layout.tree.row]⬌" }

    fn divide(&self, children: &[Layout], region: Region) -> Vec<(Layout, Region)> {
        let Region { x, y, width, height } = region;
        let render_widths = ratio_resolve(width, children);  // Uses ratio algorithm

        let mut result = Vec::new();
        let mut offset = 0;

        for (child, child_width) in children.iter().zip(render_widths) {
            result.push((child.clone(), Region {
                x: x + offset,
                y,
                width: child_width,
                height,
            }));
            offset += child_width;
        }
        result
    }
}
```

#### ColumnSplitter (Vertical)

Divides region vertically (children stacked):

```rust
struct ColumnSplitter;

impl Splitter for ColumnSplitter {
    fn name(&self) -> &str { "column" }
    fn get_tree_icon(&self) -> &str { "[layout.tree.column]⬍" }

    fn divide(&self, children: &[Layout], region: Region) -> Vec<(Layout, Region)> {
        let Region { x, y, width, height } = region;
        let render_heights = ratio_resolve(height, children);

        let mut result = Vec::new();
        let mut offset = 0;

        for (child, child_height) in children.iter().zip(render_heights) {
            result.push((child.clone(), Region {
                x,
                y: y + offset,
                width,
                height: child_height,
            }));
            offset += child_height;
        }
        result
    }
}
```

### 17.4 Edge Protocol for Ratio Resolution

Layout implements the Edge protocol for ratio_resolve():

```rust
impl Edge for Layout {
    fn size(&self) -> Option<usize> {
        self.size  // Fixed size if set
    }

    fn ratio(&self) -> usize {
        self.ratio  // Flex ratio
    }

    fn minimum_size(&self) -> usize {
        self.minimum_size
    }
}
```

Rust's allocator treats minimum sizes as constraints on proportional shares,
freezing a binding minimum before recalculating the remaining ratios. Fractional
cells carry forward in child order. Fixed-size children remain fixed when they
leave unused space. Unlike the upstream allocator's overflow result when all
minimums cannot fit, the Rust renderer clips impossible allocations to the
available region. Wide intermediate arithmetic and batched clipping keep extreme
sizes bounded and avoid work proportional to the number of discarded cells.

### 17.5 Split Operations

```rust
impl Layout {
    /// Split into multiple sub-layouts
    fn split(&mut self, layouts: Vec<impl Into<Layout>>, splitter: impl Into<Splitter>) {
        let layouts: Vec<Layout> = layouts.into_iter()
            .map(|l| l.into())  // Convert RenderableType to Layout if needed
            .collect();

        self.splitter = splitter.into();
        self.children = layouts;
    }

    /// Convenience: split horizontally (row)
    fn split_row(&mut self, layouts: Vec<impl Into<Layout>>) {
        self.split(layouts, RowSplitter);
    }

    /// Convenience: split vertically (column)
    fn split_column(&mut self, layouts: Vec<impl Into<Layout>>) {
        self.split(layouts, ColumnSplitter);
    }

    /// Add to existing split
    fn add_split(&mut self, layouts: Vec<impl Into<Layout>>) {
        self.children.extend(layouts.into_iter().map(|l| l.into()));
    }

    /// Remove all children
    fn unsplit(&mut self) {
        self.children.clear();
    }
}
```

### 17.6 Named Layout Lookup

```rust
impl Layout {
    /// Get layout by name (recursive search)
    fn get(&self, name: &str) -> Option<&Layout> {
        if self.name.as_deref() == Some(name) {
            return Some(self);
        }
        for child in &self.children {
            if let Some(found) = child.get(name) {
                return Some(found);
            }
        }
        None
    }

    /// Get layout by name, panic if not found
    fn index(&self, name: &str) -> &Layout {
        self.get(name).unwrap_or_else(|| panic!("No layout with name {name:?}"))
    }

    /// Mutable access by name
    fn get_mut(&mut self, name: &str) -> Option<&mut Layout> {
        if self.name.as_deref() == Some(name) {
            return Some(self);
        }
        for child in &mut self.children {
            if let Some(found) = child.get_mut(name) {
                return Some(found);
            }
        }
        None
    }
}

// Usage: layout["header"].update(content)
impl Index<&str> for Layout {
    type Output = Layout;
    fn index(&self, name: &str) -> &Self::Output {
        self.get(name).expect("Layout not found")
    }
}
```

### 17.7 Visibility Filtering

The `children` property returns only visible children:

```rust
impl Layout {
    fn children(&self) -> Vec<&Layout> {
        self.children.iter()
            .filter(|c| c.visible)
            .collect()
    }
}
```

Hidden layouts are skipped during splitting but still exist in the tree.

### 17.8 Placeholder Rendering

When no renderable is set, Layout shows a placeholder panel:

```rust
struct Placeholder {
    layout: Layout,
    style: Style,
}

impl Renderable for Placeholder {
    fn rich_console(&self, console: &Console, options: &ConsoleOptions) -> Vec<RenderItem> {
        let width = options.max_width;
        let height = options.height.unwrap_or(options.size.height);

        let title = match &self.layout.name {
            Some(name) => format!("{name:?} ({width} x {height})"),
            None => format!("({width} x {height})"),
        };

        Panel::new(
            Align::center(Pretty::new(&self.layout)).vertical_middle()
        )
        .style(self.style.clone())
        .title(ReprHighlighter::highlight(&title))
        .border_style(Style::parse("blue").unwrap())
        .height(height)
        .rich_console(console, options)
    }
}
```

### 17.9 Region Map Generation

The `_make_region_map` method recursively assigns regions to all layouts:

```rust
impl Layout {
    fn make_region_map(&self, width: usize, height: usize) -> RegionMap {
        let mut stack = vec![(self, Region { x: 0, y: 0, width, height })];
        let mut layout_regions = Vec::new();

        // Depth-first traversal
        while let Some((layout, region)) = stack.pop() {
            layout_regions.push((layout, region));

            let children = layout.children();
            if !children.is_empty() {
                // Divide region among children
                for (child, child_region) in layout.splitter.divide(&children, region) {
                    stack.push((child, child_region));
                }
            }
        }

        // Sort by region (top-to-bottom, left-to-right)
        layout_regions.sort_by_key(|(_, r)| (r.y, r.x));
        layout_regions.into_iter().collect()
    }
}
```

### 17.10 Rendering Algorithm

```rust
impl Layout {
    fn render(&self, console: &Console, options: &ConsoleOptions) -> RenderMap {
        let render_width = options.max_width;
        let render_height = options.height.unwrap_or(console.height());

        // Build region map
        let region_map = self.make_region_map(render_width, render_height);

        // Render only leaf layouts (no children)
        let leaf_layouts: Vec<_> = region_map.iter()
            .filter(|(layout, _)| layout.children().is_empty())
            .collect();

        let mut render_map = RenderMap::new();

        for (layout, region) in leaf_layouts {
            let lines = console.render_lines(
                layout.renderable(),
                &options.update_dimensions(region.width, region.height),
            );
            render_map.insert(layout.clone(), LayoutRender {
                region: *region,
                render: lines,
            });
        }

        render_map
    }
}

impl Renderable for Layout {
    fn rich_console(&self, console: &Console, options: &ConsoleOptions) -> Vec<RenderItem> {
        let _guard = self.lock.read();

        let width = options.max_width.unwrap_or(console.width());
        let height = options.height.unwrap_or(console.height());

        let render_map = self.render(console, &options.update_dimensions(width, height));
        self.render_map = render_map.clone();

        // Build output buffer (height lines)
        let mut layout_lines: Vec<Vec<Segment>> = (0..height).map(|_| Vec::new()).collect();

        // Place each rendered region into the buffer
        for LayoutRender { region, render } in render_map.values() {
            for (row_idx, line) in render.iter().enumerate() {
                let y = region.y + row_idx;
                if y < height {
                    layout_lines[y].extend(line.clone());
                }
            }
        }

        // Yield lines with newlines
        let mut segments = Vec::new();
        for line in layout_lines {
            segments.extend(line);
            segments.push(Segment::line());
        }
        segments
    }
}
```

### 17.11 Partial Screen Refresh

After drawing a full-screen layout, a caller can repaint a named leaf or subtree.
The root computes the rectangle with the same splitter used for a full render.
Only the requested subtree renders. Each row receives an absolute cursor position
and enough padding to erase the previous contents. Frame output holds the console
writer lock, while rendering user content happens outside the lock.

```rust
layout["status"].update(Text::new("complete"));
let painted = layout.refresh_screen(&console, "status")?;
```

The alternate screen must be active on this console. A screen switch or resize
during preparation invalidates the update. After a change to split geometry or
terminal dimensions, repaint the full layout so all panes move together.

`Console::screen(hide_cursor)` opens a scoped interactive screen and returns
a `ScreenGuard`. A Live session or a second screen on the same Console returns
`WouldBlock`. Pipes and scoped captures return `Unsupported`. Guard updates
accept a new viewport between frames and reject a replaced screen. Cleanup
attempts each owned control independently and preserves subsequent explicit
cursor or screen changes. `finish()` reports the first delivery error.

### 17.12 Update Content and Pane Constraints

The Rust API supports changing existing named panes without replacing their
renderables or child layouts:

```rust
layout["side"].set_size(Some(24));
layout["side"].set_minimum_size(8);
layout["body"].set_ratio(3);
layout["side"].set_visible(false);
layout["side"].set_visible(true);
layout["side"].set_size(None);
```

`set_size(None)` restores flexible allocation. Fixed sizes take precedence over
ratios and respect minimums when space permits; zero ratios and minimums clamp
to one. Infeasible minimums are clipped to the available region. Hidden panes
retain their content and children, remain accessible through named lookup, and
do not invoke their content renderers. Visible siblings reflow into the available
space. `is_visible()` returns the pane's own flag, which does not imply that an
ancestor is visible or that the pane receives a nonempty region. Redraw the full
layout after changing visibility or constraints so every affected pane moves.

```rust
impl Layout {
    fn update(&mut self, renderable: impl Into<RenderableType>) {
        let _guard = self.lock.write();
        self.renderable = Box::new(renderable.into());
    }

    /// Get the renderable (self if has children, otherwise content)
    fn renderable(&self) -> &dyn Renderable {
        if self.children.is_empty() {
            &*self.renderable
        } else {
            self
        }
    }
}
```

### 17.13 Tree Visualization

`Layout::tree` and `SharedLayout::tree` produce an owned snapshot of the
entire split hierarchy. Hidden branches remain visible with dimmed labels.
`tree_for_size(width, height)` also annotates each visible node with its
allocated width, height and zero-based origin. Pairing panes by position
keeps repeated names and unnamed siblings distinct. Neither view renders
pane content. Guides and icons resolve the current console theme and
support ASCII fallbacks at render time.

The following pseudocode outlines the original reference design.

```rust
impl Layout {
    fn tree(&self) -> Tree {
        fn summary(layout: &Layout) -> Table {
            let icon = layout.splitter.get_tree_icon();
            let text = if layout.visible {
                Pretty::new(layout)
            } else {
                Styled::new(Pretty::new(layout), "dim")
            };

            Table::grid().padding((0, 1, 0, 0))
                .add_row(vec![icon, text])
        }

        fn recurse(tree: &mut Tree, layout: &Layout) {
            for child in &layout.children {
                let child_tree = tree.add(
                    summary(child),
                    format!("layout.tree.{}", child.splitter.name()),
                );
                recurse(child_tree, child);
            }
        }

        let mut tree = Tree::new(summary(self))
            .guide_style(format!("layout.tree.{}", self.splitter.name()))
            .highlight(true);

        recurse(&mut tree, self);
        tree
    }
}
```

### 17.14 Default Styles

| Style Name | Purpose |
|------------|---------|
| `layout.tree.row` | Guide style for row splits in tree view |
| `layout.tree.column` | Guide style for column splits in tree view |

### 17.15 Error Types

```rust
/// Layout-related errors
enum LayoutError {
    /// Requested splitter does not exist
    NoSplitter(String),
    /// Named layout not found
    NotFound(String),
}
```

### 17.16 Usage Example

```rust
// Create root layout
let mut layout = Layout::new();

// Split into header, main, footer
layout.split_column(vec![
    Layout::new().name("header").size(3),
    Layout::new().name("main").ratio(1),
    Layout::new().name("footer").size(10),
]);

// Split main into sidebar and body
layout["main"].split_row(vec![
    Layout::new().name("side"),
    Layout::new().name("body").ratio(2),
]);

// Update content
layout["header"].update(Clock::new());
layout["body"].update(some_content);

// Render with Live
with Live(layout, screen=true) {
    // Updates happen automatically
}
```

### 17.17 Edge Cases

1. **Zero-size region:** minimum_size ensures at least 1 cell/line
2. **More children than space:** ratio_resolve handles gracefully
3. **Hidden children:** Excluded from division, remaining children get more space
4. **Deeply nested:** Stack-based traversal avoids recursion limits
5. **Thread safety:** Lock protects all mutations and render_map updates
6. **Empty layout:** Shows placeholder with dimensions

---

## 18. Logging Handler Integration

**Implementation note (Rust):** `src/logging.rs` provides `RichLogger`, a `log`-crate
logger using an active-console grid for time, level, message, and linked source.
Wrapped and explicit multiline messages retain their message column. When fixed
metadata cannot leave a message cell, fields stack at the available width.
Semantic styles are resolved from the current console theme for each record.
Messages use a configurable `Highlighter` (default `ReprHighlighter`), followed
by independent keyword highlighting. Source labels use basenames while links
retain the recorded path and optional line number; repeated timestamp padding
uses terminal cells. Optional Rich-style tracebacks remain available for `ERROR`
logs. `RichTracingLayer`, behind the `tracing` feature, shares this formatting
and traceback behavior. Parent spans appear from root to leaf with their latest
recorded fields; explicit event parents and root events are respected. Span
names and structured fields remain literal while event-message markup uses the
active theme. Prepared messages pass through the configured highlighter once.
The subscriber must implement span lookup, as the standard tracing registry does.

Standard `log::Record` key/value sources are visited once, after level filtering,
before logger or Console output locks. Values are formatted once and appended
as literal `key=value` text in source order, including duplicate keys. Message
markup does not apply to keys or values. A source/formatting error preserves the
message and complete fields already obtained, then adds a literal unavailable-
fields notice. The resulting message is highlighted once. Enabling `log`'s
`kv_std` feature supplies this functionality independently of optional tracing.

When rich tracebacks are enabled for an ERROR record, typed `:err` fields become
owned `Traceback::from_error` reports labeled by field name. The reports retain
real bounded source chains and share the log grid's single output transaction.
Filtered records do not visit fields; non-ERROR records and disabled tracebacks
do not traverse error sources. Records with no typed errors retain the existing
callsite traceback fallback, including Display/Debug-only error values.

For enabled `ERROR` reports, typed tracing event errors retain their actual
`std::error::Error::source` chains. Each report is labeled by field name; multiple
error fields produce separate reports, and source cycles/depth are bounded by
the existing `Traceback::from_error` traversal. Error text is always literal,
including a typed error stored in the reserved `message` field. Disabled,
filtered, and non-ERROR events do not traverse error sources. Span errors remain
contextual field text. Display/debug-only fields (`%error`, `?error`) lack typed
source information and keep the existing callsite traceback fallback. The log
grid and all reports are emitted in one console print transaction.

> Source: `rich/logging.py` (298 lines), `rich/_log_render.py` (95 lines)

### 18.1 Overview

Rich provides `RichHandler`, a Python logging handler that renders log records with syntax highlighting, colored log levels, and optional rich tracebacks. In Rust, this integrates with the `log` or `tracing` ecosystems.

### 18.2 RichHandler Constructor

```rust
struct RichHandler {
    // Display configuration
    console: Console,                    // Output console (default: global console)
    show_time: bool,                     // Show time column (default: true)
    omit_repeated_times: bool,           // Skip duplicate times (default: true)
    show_level: bool,                    // Show level column (default: true)
    show_path: bool,                     // Show file:line column (default: true)
    enable_link_path: bool,              // Enable terminal hyperlinks (default: true)

    // Message rendering
    highlighter: Option<Box<dyn Highlighter>>,  // Message highlighter (default: ReprHighlighter)
    markup: bool,                        // Parse Rich markup in messages (default: false)
    keywords: Option<Vec<String>>,       // Words to highlight (default: HTTP methods)
    log_time_format: TimeFormat,         // strftime or callable (default: "[%x %X]")

    // Traceback configuration
    rich_tracebacks: bool,               // Enable rich tracebacks (default: false)
    tracebacks_width: Option<usize>,     // Traceback width (default: None = full)
    tracebacks_code_width: Option<usize>, // Code width (default: 88)
    tracebacks_extra_lines: usize,       // Context lines (default: 3)
    tracebacks_theme: Option<String>,    // Pygments theme override
    tracebacks_word_wrap: bool,          // Wrap long lines (default: true)
    tracebacks_show_locals: bool,        // Show local variables (default: false)
    tracebacks_suppress: Vec<PathBuf>,   // Modules/paths to exclude
    tracebacks_max_frames: usize,        // Max stack frames (default: 100)
    locals_max_length: usize,            // Container abbreviation limit (default: 10)
    locals_max_string: usize,            // String truncation limit (default: 80)
}
```

### 18.3 Default Keywords

Class variable `KEYWORDS` contains HTTP method names for automatic highlighting:

```rust
const KEYWORDS: &[&str] = &[
    "GET", "POST", "HEAD", "PUT", "DELETE", "OPTIONS", "TRACE", "PATCH"
];
```

These are highlighted with style `logging.keyword`.

### 18.4 Level Styling

Log levels are styled using semantic style names:

| Level    | Style Name               | Typical Rendering    |
|----------|--------------------------|----------------------|
| DEBUG    | `logging.level.debug`    | Blue, dim            |
| INFO     | `logging.level.info`     | Green                |
| WARNING  | `logging.level.warning`  | Yellow               |
| ERROR    | `logging.level.error`    | Red, bold            |
| CRITICAL | `logging.level.critical` | Red background, bold |

**Implementation:**

```rust
fn get_level_text(&self, level: Level) -> Text {
    let name = level.as_str();
    // Left-justify to 8 characters for alignment
    let padded = format!("{:<8}", name);
    let style_name = format!("logging.level.{}", name.to_lowercase());
    Text::styled(padded, style_name)
}
```

### 18.5 LogRender: Columnar Output

The `LogRender` helper formats log records as a grid table with columns:

```
| TIME       | LEVEL    | MESSAGE                  | PATH:LINE |
|------------|----------|--------------------------|-----------|
| [12:34:56] | INFO     | Server starting...       | main.rs:42|
```

**Column Styles:**
- Time column: `log.time`
- Level column: `log.level` (fixed width 8)
- Message column: `log.message` (ratio=1, overflow=fold)
- Path column: `log.path`

**Grid Construction:**

```rust
fn render_log(
    &self,
    console: &Console,
    renderables: Vec<Box<dyn Renderable>>,
    log_time: Option<DateTime>,
    level: Text,
    path: Option<&str>,
    line_no: Option<u32>,
    link_path: Option<&Path>,
) -> Table {
    let mut grid = Table::grid().padding((0, 1));
    grid.expand = true;

    if self.show_time {
        grid.add_column(Column::new().style("log.time"));
    }
    if self.show_level {
        grid.add_column(Column::new().style("log.level").width(self.level_width));
    }
    grid.add_column(Column::new().ratio(1).style("log.message").overflow(Overflow::Fold));
    if self.show_path && path.is_some() {
        grid.add_column(Column::new().style("log.path"));
    }

    // Build row...
    grid
}
```

### 18.6 Time Format

**Time Display Options:**

1. **strftime string** (default `"[%x %X]"`):
   - `%x` = locale-appropriate date
   - `%X` = locale-appropriate time

2. **Callable**: `fn(DateTime) -> Text` for custom formatting

**Repeated Time Omission:**

When `omit_repeated_times` is true, consecutive identical times are replaced with spaces:

```rust
if log_time_display == self.last_time && self.omit_repeated_times {
    row.push(Text::new(" ".repeat(log_time_display.len())));
} else {
    row.push(log_time_display.clone());
    self.last_time = Some(log_time_display);
}
```

### 18.7 Path Column with Hyperlinks

The path column shows `filename:line` with optional terminal hyperlinks:

```rust
fn render_path(&self, path: &str, line_no: u32, link_path: Option<&Path>) -> Text {
    let mut text = Text::new();

    if let Some(link) = link_path {
        // Terminal hyperlink to file
        text.append(path, Style::new().link(format!("file://{}", link.display())));
    } else {
        text.append(path, Style::default());
    }

    text.append(":", Style::default());

    if let Some(link) = link_path {
        // Hyperlink to specific line
        text.append(
            &line_no.to_string(),
            Style::new().link(format!("file://{}#{}", link.display(), line_no))
        );
    } else {
        text.append(&line_no.to_string(), Style::default());
    }

    text
}
```

### 18.8 Message Rendering Pipeline

1. **Format message** using standard logging formatter
2. **Parse markup** if enabled (per-record override via `record.markup`)
3. **Apply highlighter** (per-record override via `record.highlighter`)
4. **Highlight keywords** from the keywords list

```rust
fn render_message(&self, record: &LogRecord, message: &str) -> Box<dyn Renderable> {
    // Check for per-record markup override
    let use_markup = record.extras.get("markup")
        .and_then(|v| v.as_bool())
        .unwrap_or(self.markup);

    let mut text = if use_markup {
        Text::from_markup(message)
    } else {
        Text::new(message)
    };

    // Apply highlighter (may be overridden per-record)
    let highlighter = record.extras.get("highlighter")
        .and_then(|v| v.as_highlighter())
        .or(self.highlighter.as_ref());

    if let Some(h) = highlighter {
        text = h.highlight(text);
    }

    // Highlight keywords
    if let Some(keywords) = &self.keywords {
        text.highlight_words(keywords, "logging.keyword");
    }

    Box::new(text)
}
```

### 18.9 Rich Tracebacks

**Implementation note (Rust):** `renderables::Traceback` supports deterministic rendering
from explicit frames for conformance/tests, and optional automatic capture via
`Traceback::capture()` when the `backtrace` feature is enabled. Locals rendering is
supported when locals are provided explicitly (`TracebackFrame::locals` +
`Traceback::show_locals(true)`); automatic locals capture is not available in Rust.

For ordinary Rust errors, `Traceback::from_error(&dyn Error)` owns the outer
message and successive `source()` messages. It prints them in outer-to-inner
order, detects repeated sources, and stops after 64 sources with a visible
notice. The default label is `Error`; applications may supply a known type using
`exception_type`. This path does not invent frames or capture an unrelated
current stack. `Console::print_error` is the direct-print convenience method.
Reports wrap styled messages and frame locations after their parent allocates
width, retain filenames without available source, and honor explicit height
limits. Ordinary output remains scrollable.

`Traceback::from_panic` owns a panic hook's literal string payload and runtime
source location; opaque payloads receive a descriptive label without invoking
application formatting. The optional backtrace feature adds current-stack
frames while retaining the runtime location. `install_panic_hook` is explicitly
opt-in and uses a dedicated stderr Console, avoiding application render hooks,
highlighters and custom writers. `PanicHookOptions` controls width, source context,
frame limits, capture, suppression and the syntax theme. A thread-local guard
prevents recursive Rich rendering, and failed writes invoke the previous hook.
The returned `PreviousPanicHook` can be passed to `std::panic::set_hook`; dropping
it has no global side effect. Installation/restoration remain process-wide
operations that applications coordinate. Reports are produced for caught panics
as well as uncaught panics; stderr can block and a panic inside a hook can abort.

When `rich_tracebacks` is enabled and an exception is attached to the record:

```rust
fn emit(&mut self, record: &LogRecord) {
    let traceback = if self.rich_tracebacks && record.exc_info.is_some() {
        let (exc_type, exc_value, exc_tb) = record.exc_info.unwrap();
        Some(Traceback::from_exception(
            exc_type,
            exc_value,
            exc_tb,
            TracebackConfig {
                width: self.tracebacks_width,
                code_width: self.tracebacks_code_width,
                extra_lines: self.tracebacks_extra_lines,
                theme: self.tracebacks_theme.clone(),
                word_wrap: self.tracebacks_word_wrap,
                show_locals: self.tracebacks_show_locals,
                locals_max_length: self.locals_max_length,
                locals_max_string: self.locals_max_string,
                suppress: self.tracebacks_suppress.clone(),
                max_frames: self.tracebacks_max_frames,
            }
        ))
    } else {
        None
    };

    // When traceback exists, message content changes
    let message = if traceback.is_some() {
        record.get_message()  // Raw message without formatter processing
    } else {
        self.format(record)   // Full formatted message
    };

    // Combine message and optional traceback
    let renderables: Vec<Box<dyn Renderable>> = if let Some(tb) = traceback {
        vec![Box::new(message_text), Box::new(tb)]
    } else {
        vec![Box::new(message_text)]
    };

    // Render and output
    let log_output = self.render(record, &renderables);
    self.console.print(log_output);
}
```

### 18.10 NullFile Handling

For environments where stdout/stderr are null (e.g., `pythonw` on Windows):

```rust
fn emit(&mut self, record: &LogRecord) {
    // ... render log_output ...

    if self.console.file().is_null() {
        // Still create the record for compatibility, but don't output
        self.handle_error(record);
    } else {
        if let Err(e) = self.console.print(log_output) {
            self.handle_error(record);
        }
    }
}
```

### 18.11 Per-Record Overrides

Individual log records can override handler settings via extras:

```python
# Python example
log.info("Message with [bold]markup[/bold]", extra={"markup": True})
log.info("Custom highlighting", extra={"highlighter": my_highlighter})
```

**Supported Overrides:**
- `markup: bool` - Enable/disable Rich markup parsing
- `highlighter: Highlighter` - Custom highlighter instance

### 18.12 Rust Integration Considerations

**For `log` crate:**
```rust
use log::{Log, Record, Level, Metadata};

impl Log for RichHandler {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= self.level
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            self.emit(record);
        }
    }

    fn flush(&self) {
        // Console handles buffering
    }
}
```

**For `tracing` crate:**
```rust
use tracing_subscriber::Layer;

impl<S> Layer<S> for RichLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        // Convert tracing event to Rich log output
    }
}
```

### 18.13 Output Format Example

```
[01/24/26 14:30:45] INFO     Server starting...                          main.rs:42
                    INFO     Listening on http://127.0.0.1:8080           main.rs:43
                    WARNING  GET /favicon.ico 404 242                     server.rs:128
                    ERROR    Unable to find 'pomelo' in database!         db.rs:256
```

Note how:
- Time is omitted when repeated (replaced with spaces)
- Level names are left-padded to 8 chars
- HTTP methods (GET) are highlighted with `logging.keyword`
- Each level has distinct styling

### 18.14 Edge Cases

1. **Null console file:** Log record created but no output written
2. **Markup in untrusted logs:** Disable `markup` for third-party libraries
3. **Very long paths:** Use only filename, not full path
4. **Concurrent logging:** Console mutex protects output
5. **Exception without traceback:** Normal message formatting used
6. **Custom time formats:** Callable allows arbitrary Text return
7. **Empty keywords list:** No keyword highlighting applied

---

## 19. HTML/SVG Export

> Source: `rich/console.py` (export_html, export_svg, save_html, save_svg methods), `rich/_export_format.py`, `rich/terminal_theme.py`, `rich/style.py` (get_html_style)

### 19.1 Overview

Rich can export recorded console output to HTML and SVG formats, preserving colors, styles, and formatting. This enables sharing Rich output as static documents, embedding in web pages, or generating terminal screenshots.

**Implementation note (Rust):** `Console::export_html` / `Console::export_svg` use Rich-style
HTML/SVG template formats and optional terminal-window chrome.
Advanced knobs are exposed via `Console::export_html_with_options(...)` and
`Console::export_svg_with_options(...)`.
Template substitution scans only the original template, preserving literal tokens
inside inserted source text, titles, and links. HTML hyperlink targets escape
attribute delimiters. SVG text lengths, background widths, and run positions use
terminal-cell widths; every rendered row receives a clip definition, including
the last unterminated row. These intentional correctness fixes are tested through
the public export APIs; the original Python sample is retained unchanged.

**Requirements:**
- Console must be created with `record=True` to capture output
- Export reads from internal `_record_buffer` which stores all printed segments
- Buffer can optionally be cleared after export

### 19.2 TerminalTheme

Color themes define how ANSI colors map to RGB values for export:

```rust
struct TerminalTheme {
    background_color: ColorTriplet,   // Default background
    foreground_color: ColorTriplet,   // Default text color
    ansi_colors: Palette,             // 16 ANSI colors (8 normal + 8 bright)
}
```

**Constructor:**
```rust
impl TerminalTheme {
    fn new(
        background: (u8, u8, u8),
        foreground: (u8, u8, u8),
        normal: [(u8, u8, u8); 8],    // Colors 0-7 (black, red, green, yellow, blue, magenta, cyan, white)
        bright: Option<[(u8, u8, u8); 8]>,  // Colors 8-15, defaults to normal if None
    ) -> Self;
}
```

**Built-in Themes:**

| Theme                    | Background     | Foreground     | Use Case                  |
|-------------------------|----------------|----------------|---------------------------|
| `DEFAULT_TERMINAL_THEME`| White          | Black          | Light HTML export         |
| `MONOKAI`               | Dark (#0C0C0C) | Light (#D9D9D9)| Dark theme export         |
| `DIMMED_MONOKAI`        | Dark (#191919) | Muted          | Subdued dark export       |
| `NIGHT_OWLISH`          | White          | Dark           | Night Owl-inspired        |
| `SVG_EXPORT_THEME`      | Dark (#292929) | Light (#C5C8C6)| Default for SVG export    |

### 19.3 HTML Export

#### 19.3.1 API

```rust
impl Console {
    fn export_html(
        &self,
        theme: Option<&TerminalTheme>,  // Default: DEFAULT_TERMINAL_THEME
        clear: bool,                     // Clear buffer after export (default: true)
        code_format: Option<&str>,       // Custom template (default: CONSOLE_HTML_FORMAT)
        inline_styles: bool,             // Inline vs stylesheet styles (default: false)
    ) -> String;

    fn save_html(
        &self,
        path: &Path,
        theme: Option<&TerminalTheme>,
        clear: bool,
        code_format: &str,
        inline_styles: bool,
    ) -> io::Result<()>;
}
```

#### 19.3.2 HTML Template

Default `CONSOLE_HTML_FORMAT`:

```html
<!DOCTYPE html>
<html>
<head>
<meta charset="UTF-8">
<style>
{stylesheet}
body {
    color: {foreground};
    background-color: {background};
}
</style>
</head>
<body>
    <pre style="font-family:Menlo,'DejaVu Sans Mono',consolas,'Courier New',monospace">
        <code style="font-family:inherit">{code}</code>
    </pre>
</body>
</html>
```

**Template Variables:**
- `{stylesheet}` - CSS rules (when `inline_styles=false`)
- `{foreground}` - Theme foreground hex color
- `{background}` - Theme background hex color
- `{code}` - Rendered HTML content

#### 19.3.3 Style Modes

**Inline Styles (`inline_styles=true`):**
```html
<span style="color: #ff0000; font-weight: bold">text</span>
```
- Larger file size
- Easier to copy/paste fragments
- Each styled segment gets inline CSS

**Stylesheet Mode (`inline_styles=false`):**
```html
<style>
.r1 {color: #ff0000; font-weight: bold}
.r2 {color: #00ff00}
</style>
...
<span class="r1">text</span>
```
- Smaller file size
- Classes named `.r1`, `.r2`, etc.
- Styles deduplicated in stylesheet

#### 19.3.4 Style to CSS Conversion

The `get_html_style` method converts Rich styles to CSS:

```rust
impl Style {
    fn get_html_style(&self, theme: &TerminalTheme) -> String {
        let mut css = Vec::new();

        // Handle reverse (swap fg/bg)
        let (color, bgcolor) = if self.reverse {
            (self.bgcolor, self.color)
        } else {
            (self.color, self.bgcolor)
        };

        // Dim: blend foreground toward background
        let color = if self.dim {
            let fg = color.unwrap_or(theme.foreground_color);
            Some(blend_rgb(fg, theme.background_color, 0.5))
        } else {
            color
        };

        // Foreground color
        if let Some(c) = color {
            let hex = c.get_truecolor(theme).hex();
            css.push(format!("color: {}", hex));
            css.push(format!("text-decoration-color: {}", hex));
        }

        // Background color
        if let Some(c) = bgcolor {
            let hex = c.get_truecolor(theme).hex();
            css.push(format!("background-color: {}", hex));
        }

        // Text attributes
        if self.bold { css.push("font-weight: bold".into()); }
        if self.italic { css.push("font-style: italic".into()); }
        if self.underline { css.push("text-decoration: underline".into()); }
        if self.strike { css.push("text-decoration: line-through".into()); }
        if self.overline { css.push("text-decoration: overline".into()); }

        css.join("; ")
    }
}
```

#### 19.3.5 Link Handling

Hyperlinks are preserved as HTML `<a>` tags:

```rust
if let Some(link) = &style.link {
    if inline_styles {
        format!(r#"<a href="{}">{}</a>"#, link, text)
    } else {
        format!(r#"<a class="r{}" href="{}">{}</a>"#, class_num, link, text)
    }
}
```

### 19.4 SVG Export

#### 19.4.1 API

```rust
impl Console {
    fn export_svg(
        &self,
        title: &str,                     // Tab title (default: "Rich")
        theme: Option<&TerminalTheme>,   // Default: SVG_EXPORT_THEME
        clear: bool,                     // Clear buffer (default: true)
        code_format: &str,               // SVG template (default: CONSOLE_SVG_FORMAT)
        font_aspect_ratio: f64,          // Width/height ratio (default: 0.61 for Fira Code)
        unique_id: Option<&str>,         // CSS/element ID prefix (default: computed)
    ) -> String;

    fn save_svg(
        &self,
        path: &Path,
        title: &str,
        theme: Option<&TerminalTheme>,
        clear: bool,
        code_format: &str,
        font_aspect_ratio: f64,
        unique_id: Option<&str>,
    ) -> io::Result<()>;
}
```

#### 19.4.2 SVG Structure

The SVG output creates a terminal-style window with:

1. **Window Chrome:** Rounded rectangle with macOS-style traffic lights (red/yellow/green circles)
2. **Title Bar:** Centered title text
3. **Content Area:** Clipped region containing text
4. **Text Matrix:** Positioned `<text>` elements for each styled segment
5. **Backgrounds:** `<rect>` elements behind text with background colors

```
┌──────────────────────────────────────┐
│ 🔴 🟡 🟢        Rich                 │  ← Chrome + Title
├──────────────────────────────────────┤
│                                      │
│  [Rendered terminal content here]    │  ← Matrix (clipped)
│                                      │
└──────────────────────────────────────┘
```

#### 19.4.3 SVG Template Variables

```rust
struct SvgTemplateVars {
    unique_id: String,          // Prefix for CSS classes and IDs
    char_width: f64,            // Character width in pixels
    char_height: f64,           // Character height (default: 20)
    line_height: f64,           // Line height (char_height * 1.22)
    terminal_width: f64,        // Content area width
    terminal_height: f64,       // Content area height
    width: f64,                 // Total SVG width
    height: f64,                // Total SVG height
    terminal_x: f64,            // Content X offset
    terminal_y: f64,            // Content Y offset
    styles: String,             // Generated CSS rules
    chrome: String,             // Window decoration SVG
    backgrounds: String,        // Background rects
    matrix: String,             // Text elements
    lines: String,              // ClipPath definitions
}
```

#### 19.4.4 Font Configuration

Default uses Fira Code with web font fallback:

```css
@font-face {
    font-family: "Fira Code";
    src: local("FiraCode-Regular"),
         url("https://cdnjs.cloudflare.com/...") format("woff2");
    font-weight: 400;
}
@font-face {
    font-family: "Fira Code";
    src: local("FiraCode-Bold"),
         url("https://cdnjs.cloudflare.com/...") format("woff2");
    font-weight: 700;
}
```

**Font Aspect Ratio:** The `font_aspect_ratio` (default 0.61) determines character positioning:
```rust
let char_width = char_height * font_aspect_ratio;  // 20 * 0.61 = 12.2px
```

#### 19.4.5 Text Positioning

Each text segment is positioned precisely:

```rust
fn render_text_element(
    text: &str,
    style: &Style,
    x: usize,      // Character column
    y: usize,      // Line number
    unique_id: &str,
    class_name: &str,
    char_width: f64,
    char_height: f64,
    line_height: f64,
) -> String {
    format!(
        r#"<text class="{}-{}" x="{}" y="{}" textLength="{}" clip-path="url(#{}-line-{})">{}</text>"#,
        unique_id,
        class_name,
        x as f64 * char_width,
        y as f64 * line_height + char_height,
        char_width * text.len() as f64,
        unique_id,
        y,
        escape_text(text)
    )
}
```

#### 19.4.6 Background Rectangles

Styled backgrounds are rendered as `<rect>` elements:

```rust
fn render_background(
    x: usize,
    y: usize,
    width: usize,
    color: &str,
    char_width: f64,
    line_height: f64,
) -> String {
    format!(
        r#"<rect fill="{}" x="{}" y="{}" width="{}" height="{}" shape-rendering="crispEdges"/>"#,
        color,
        x as f64 * char_width,
        y as f64 * line_height + 1.5,
        char_width * width as f64,
        line_height + 0.25
    )
}
```

#### 19.4.7 Unique ID Generation

When not provided, `unique_id` is computed from content hash:

```rust
fn compute_unique_id(segments: &[Segment], title: &str) -> String {
    let content = segments.iter()
        .map(|s| format!("{:?}", s))
        .collect::<String>();
    let hash = adler32(&[content.as_bytes(), title.as_bytes()].concat());
    format!("terminal-{}", hash)
}
```

#### 19.4.8 Style to SVG CSS

SVG uses `fill` instead of `color`:

```rust
fn get_svg_style(&self, theme: &TerminalTheme) -> String {
    let mut css = Vec::new();

    let (color, bgcolor) = if self.reverse {
        (self.bgcolor, self.color)
    } else {
        (self.color, self.bgcolor)
    };

    // Dim: blend toward background
    let color = if self.dim {
        blend_rgb(color, bgcolor, 0.4)
    } else {
        color
    };

    css.push(format!("fill: {}", color.hex()));

    if self.bold { css.push("font-weight: bold".into()); }
    if self.italic { css.push("font-style: italic".into()); }
    if self.underline { css.push("text-decoration: underline".into()); }
    if self.strike { css.push("text-decoration: line-through".into()); }

    css.join(";")
}
```

### 19.5 Segment Processing

Both export methods process segments similarly:

1. **Filter Control:** Remove control segments (cursor movement, etc.)
2. **Simplify:** Merge adjacent segments with identical styles
3. **Split Lines:** Break into lines for SVG row positioning
4. **Escape Text:** Convert special chars (`<`, `>`, `&`, spaces → `&#160;`)

```rust
fn process_for_export(buffer: &[Segment]) -> Vec<Segment> {
    Segment::simplify(
        Segment::filter_control(buffer.iter().cloned())
    ).collect()
}
```

### 19.6 Layout Constants (SVG)

```rust
// Character dimensions
const CHAR_HEIGHT: f64 = 20.0;
const LINE_HEIGHT_FACTOR: f64 = 1.22;

// Margins (around entire SVG)
const MARGIN_TOP: f64 = 1.0;
const MARGIN_RIGHT: f64 = 1.0;
const MARGIN_BOTTOM: f64 = 1.0;
const MARGIN_LEFT: f64 = 1.0;

// Padding (inside terminal window)
const PADDING_TOP: f64 = 40.0;    // Space for title bar
const PADDING_RIGHT: f64 = 8.0;
const PADDING_BOTTOM: f64 = 8.0;
const PADDING_LEFT: f64 = 8.0;

// Window chrome
const CORNER_RADIUS: f64 = 8.0;
const TRAFFIC_LIGHT_RADIUS: f64 = 7.0;
const TRAFFIC_LIGHT_SPACING: f64 = 22.0;
```

### 19.7 Edge Cases

1. **Empty buffer:** Exports minimal valid HTML/SVG with just theme colors
2. **Control characters:** Filtered out before export
3. **Very long lines:** Clipped to console width in SVG
4. **Unicode width:** `cell_len()` used for proper character positioning
5. **Missing theme:** Falls back to `DEFAULT_TERMINAL_THEME` (HTML) or `SVG_EXPORT_THEME` (SVG)
6. **Concurrent access:** `_record_buffer_lock` protects buffer during export
7. **Whitespace-only text:** Skipped in SVG matrix (backgrounds still rendered)
8. **HTML special chars:** Properly escaped (`<` → `&lt;`, etc.)

### 19.8 Rust Implementation Notes

The Rust exporters substitute fields only in the original template. Placeholder
names inside recorded text, hyperlink URLs, or titles are literal data. HTML
hyperlink attributes escape quotes, ampersands, and angle brackets in both inline
and stylesheet modes.

SVG text lengths and horizontal positions use the same terminal-cell widths as
the rendering pipeline. Clipping definitions include the final physical row,
even when it has no terminating newline. A zero-width console produces a
zero-width clip rectangle. Nonpositive font ratios and ratios that produce
nonfinite geometry fall back to 0.61. Custom identifiers retain ASCII letters,
digits, underscores, and hyphens when they start with a letter or underscore;
other values receive a deterministic ASCII encoding shared by IDs, CSS classes,
and fragment references. These behaviors are covered by `tests/e2e_export.rs`.

```rust
// Re-export format templates
pub const CONSOLE_HTML_FORMAT: &str = include_str!("html_template.html");
pub const CONSOLE_SVG_FORMAT: &str = include_str!("svg_template.svg");

// Theme presets
pub static DEFAULT_TERMINAL_THEME: Lazy<TerminalTheme> = Lazy::new(|| {
    TerminalTheme::new(
        (255, 255, 255),  // white background
        (0, 0, 0),        // black foreground
        STANDARD_NORMAL_COLORS,
        Some(STANDARD_BRIGHT_COLORS),
    )
});

pub static SVG_EXPORT_THEME: Lazy<TerminalTheme> = Lazy::new(|| {
    TerminalTheme::new(
        (41, 41, 41),      // dark background
        (197, 200, 198),   // light foreground
        SVG_NORMAL_COLORS,
        Some(SVG_BRIGHT_COLORS),
    )
});
```

---

## Appendix A: Rust Trait Summary

```rust
/// Primary rendering trait (equivalent to Python Rich `__rich_console__`).
trait Renderable {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>>;
}

/// Measurement trait (equivalent to Python Rich `__rich_measure__`).
trait RichMeasure {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement;
}

/// Both protocols retained by dynamically selected measured content.
trait RichRenderable: Renderable + RichMeasure {}

/// Casting trait (equivalent to Python Rich `__rich__`).
trait RichCast {
    fn rich_cast(&self) -> RichCastOutput;
}

/// Helper that mirrors Python Rich `rich.protocol.rich_cast` recursion.
fn rich_cast(value: &dyn RichCast) -> RichCastOutput;
```

`RichCastOutput` is an owned, reusable renderable and measurement snapshot of
the casting chain. `rich_cast` retains its type-cycle breaker; a remaining
Castable result renders directly without restarting the chain. String results
use the active Console/options, including markup, theme and highlighting.
`RichCastOutput::measurable` preserves both protocols through an owned erased
child; unmeasured results return conservative `(0, max_width)` bounds without
rendering. Repeated container measurement and drawing do not invoke the original
cast again. Direct `Console::print_cast` retains its string PrintOptions behavior,
including custom highlighters, styles and terminators.

---

## Appendix B: Recommended Crate Mappings

| Python | Rust Crate | Purpose |
|--------|------------|---------|
| `colorsys` | `palette` | Color conversion (RGB/HLS) |
| `wcwidth` | `unicode-width` | Character cell width |
| `re` | `regex` | Regular expressions |
| `sys.stdout` | `crossterm` | Terminal detection/manipulation |
| `functools.lru_cache` | `lru` or `cached` | Memoization |
| `dataclasses` | Native structs | Data modeling |
| `typing` | Native types | Type annotations |
| `enum.IntEnum` | `num_enum` | Integer enums |
| `fractions.Fraction` | `num-rational` | Exact ratio arithmetic |

---

## Appendix C: Rust Rendering Bounds

### Tree traversal and ownership

Tree rendering, cloning and descendant cleanup traverse iteratively rather than
recursing on the thread stack. Clone preserves display order and independent
child vectors while retaining shared ownership of renderable labels. Rendering
keeps one traversal frame per active level, schedules siblings on demand, and
materializes only guide segments that intersect an allocated width. Height and
depth limits still suppress hidden label callbacks. Text-label measurement uses
tab-stop arithmetic without constructing spaces, and cropped nonwrapping labels
use the visible-row Text path. Natural-width output and user label/Debug callbacks
retain their existing allocation and execution behavior.

---

*Specification extracted from Python Rich v13.x source code, 2026-01-17*
