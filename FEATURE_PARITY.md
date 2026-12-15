# Feature Parity (Python Rich -> rich_rust)

> **Purpose:** Authoritative, self-contained parity matrix for the Rust port.
> **Scope:** Compare against core Python Rich behavior and document what is implemented, partial, missing, or explicitly out of scope.
> **Status categories:**
> - **Implemented**: feature exists in rich_rust and is covered by tests.
> - **Partial**: feature exists but is incomplete or has known gaps.
> - **Missing (planned)**: not implemented yet, but in scope.
> - **Out of scope**: intentionally not planned for this project.

This document is the source of truth. If code or docs change, update this file, `RICH_SPEC.md`, README, and `tests/conformance/README.md`.

---

## Status Legend

- **Implemented**: shipping in current codebase.
- **Partial**: some functionality present, but parity gaps remain.
- **Missing (planned)**: explicitly intended but not implemented yet.
- **Out of scope**: excluded by design; not planned.

---

## Related Docs

- `README.md` (public-facing feature overview + examples)
- `RICH_SPEC.md` (detailed behavioral spec)
- `tests/conformance/README.md` (fixture schema + update workflow)

---

## Core Systems

Prepared markup and named `Text` spans resolve against the rendering Console's
current theme, including through composed labels, cells, and captions. Unicode
transforms and markup round trips preserve definitions; explicit resolver parsing
and `Text::resolve_styles` provide fixed snapshots. Standalone `Text::render`
uses cached fallbacks, while concrete `Style` and ANSI spans stay concrete.
`RegexHighlighter` and built-in token highlighters retain semantic names on
already-highlighted text. Implementation: `src/text.rs`, `src/markup/mod.rs`,
`src/highlighter.rs`; regressions: `tests/deferred_theme_styles.rs` and inline tests.

The default ReprHighlighter treats square brackets as literal delimiters and
requires quoted strings to start outside a Unicode word or backslash escape.
Exact character-range regressions cover all six delimiters and 24 quoted-string
cases; a public-output regression exercises Console, Pretty and RichLogger with
distinct theme colors. These corrections preserve the existing Python fixtures.

`JsonHighlighter` is a reusable public Highlighter for raw JSON log messages and
fragments, available with default features. It preserves the source while adding
active `json.*` theme spans, consumes escaped strings as whole tokens, overlays
key styles after JSON whitespace, and recognizes decimal/exponent numbers,
booleans, null and braces. Existing unrelated styles and hyperlinks survive.
This lexical highlighter neither validates input nor enables the optional Json
pretty-printer. Exact-span and Console/RichLogger regressions specify this Rust
API; complete upstream built-in highlighter parity is not claimed.

`ISO8601Highlighter` matches Python Rich 13.9.4's complete-input date/time
patterns, including basic, ordinal, week, and extended XML Schema forms.
Shared expressions preserve exact ordered component spans, the optional final
LF, and source text. Active `iso8601.*` theme styles work through Console,
PrintOptions, and RichLogger. It performs lexical range matching rather than
calendar validation and does not extract embedded timestamps. Five Rust
regressions cover exact upstream-derived spans, boundaries, Unicode rejection,
style precedence, and public integration.

Runtime `Console::set_width`, `set_height`, and `set_size` update shared rendering
dimensions without replacing the Console. Optional overrides retain zero and
resume detection when cleared. Size/options reads use coherent pairs; callbacks
run without holding the dimensions lock. Active Live frames invalidate on changes,
and prepared region paints reject intervening resize revisions. Six public
`console_dimensions` regressions cover reset, concurrent pairs, SharedLayout/Live
reflow, render/writer reentry, repeated identical updates, and resize restoration.

Box, Rc, and Arc forward Renderable and RichMeasure for sized and unsized
contents. Four `smart_pointer_renderables` integration regressions cover borrowed
segments, one callback per operation, nested measured reports, scoped themes,
and worker updates to a shared Layout owned by Live. These specify Rust
ownership and composition behavior without changing Python fixtures.

Resolved `RichCastOutput` values implement Renderable and RichMeasure, so domain
presentations can be reused in Panels, Tables, Groups, Columns and Live.
`RichCastOutput::measurable` retains an erased child's natural width through the
combined RichRenderable trait. Unmeasured outputs reserve available width without
rendering; resolved snapshots do not repeat casting. Four public
`resolved_rich_casts` regressions cover scoped string behavior, measured composition,
borrowed segments, print options, cycle-break results and Live ownership.

| Area | Python Rich Feature | Status | Rust Location / Flags | Evidence / Notes |
|---|---|---|---|---|
| Console | Mixed log records | Implemented | `Console::log_items`, `LogOptions::with_caller` | Strings, styled text and blocks share one output operation. Tests cover the prefix, caller location, line boundaries, links, hooks, capture and fallible output. |
| Console | Console print/render pipeline | Implemented | `src/console.rs` | `print_items` joins adjacent strings and styled Text before wrapping, forwards per-call layout options to block renderables, and runs output hooks once per call. String and prepared Text printing share width-aware rendering. Default wrapping, narrower per-print widths, tab settings, terminators, soft-wrap overrides, final cropping, and hooks/capture have regression cases in `tests/e2e_text.rs` and inline Console tests. |
| Console | Fallible printing to the configured destination | Implemented | `Console::try_print*` | Strings, styled Text, renderables, segments, mixed items, rich casts, Rust error reports and tracebacks expose write/flush errors through the ordinary physical-output pipeline, including Live hooks and recording. Capture and batch retain deferred-delivery semantics. Renderable print/export methods accept unsized trait objects and strings directly. Failure injection and output regressions live in `tests/e2e_text.rs`, `tests/e2e_rendering.rs` and `tests/e2e_live.rs`; they cover partial-write recovery without replay and specify Rust error handling rather than new Python output parity. |
| Console | Capture and page printed output | Implemented | `Console::capture`, `capture_segments`, `Pager::page` | Scoped capture diverts formatted prints on the calling thread. The `scoped_capture` and `page_captures` regressions exercise nested scopes, unwinding, explicit writers, recording, hyperlinks, and paging fallback. `begin_capture/end_capture` records output sent to writers for export. |
| Console | Plain text and recorded transcript export | Implemented | `Console::export_text*`, `ConsoleBuilder::record`, `Console::export_recorded_text` | A recorded transcript can be exported as plain text or styled ANSI, including hyperlinks. See `tests/e2e_export.rs`. |
| Console | Explicit writers during Live output | Implemented | `Console::print_to`, `print_text_to`, `print_items_to`, `print_cast_to`, `print_segments_to` | Separate destinations receive formatted content and ordinary hooks without preparing Live frames, invoking their factories, or changing terminal cursor geometry. Recording, scoped capture/batch independence, and destination errors retain their existing behavior. Inline and E2E regressions cover all five entry points and the next physical redraw. |
| Style | Style attributes, combine | Implemented | `src/style.rs` | Unit tests + regression tests |
| Color | Named/ANSI/8-bit/truecolor | Implemented | `src/color.rs` | Unit tests + property tests |
| Color | Auto downgrade by terminal | Implemented | `src/color.rs`, `src/terminal.rs` | Regression tests |
| Markup | Rich markup parsing | Implemented | `src/markup/mod.rs` | E2E + regression tests |
| Console | Highlighters (`rich.highlighter`) | Implemented | `src/highlighter.rs`, `src/console.rs` | `NullHighlighter`, `RegexHighlighter`, `ReprHighlighter`, `JsonHighlighter`, and `ISO8601Highlighter` support Console and logger integration with active themes and default features. Exact-span regressions cover literal delimiters, Unicode string boundaries, escaped JSON strings/keys, complete-input ISO8601 forms, token/component precedence, inherited styles and hyperlinks. Python fixture conformance includes `text/highlighter_repr`; ISO8601 named spans are independently derived from Rich 13.9.4. Complete regex/runtime/output equivalence is not claimed. |
| Protocol | Protocol hooks (`rich.protocol` / `rich_cast`) | Implemented | `src/protocol.rs`, `src/console.rs`, `src/renderables/mod.rs` | Conformance fixtures: `protocol/rich_cast` (casts via `__rich__` to a string and highlights it), `protocol/measure` (uses `__rich_measure__` via `Console.measure`, output rendered through standard string pipeline). |
| ANSI | ANSI decode (`rich.ansi` / `Text.from_ansi`) | Implemented | `src/ansi.rs`, `src/text.rs`, `src/live.rs` | Conformance fixtures: `text/from_ansi_basic`, `text/from_ansi_osc8_link`. The decoder recognizes Python splitlines boundaries and both BEL- and ST-terminated OSC commands. Inline tests cover Unicode recovery, unprinted terminal titles, style carry, and OSC 8 link boundaries. The line-buffered Live proxy keeps last-carriage-return overwrite behavior. |
| Emoji | Emoji code replacement (`:smile:`) | Implemented | `src/emoji.rs`, `src/console.rs` | Unit tests + Python fixture conformance |
| Theme | Theme + named styles (`rule.line`, `[warning]`) | Implemented | `src/theme.rs`, `src/console.rs` | Scoped guards retire their own overlays after out-of-order destruction, manual pop, or a move to another thread. Surviving inherited layers are rebuilt while replacement barriers and the protected base retain their meaning. Console-wide visibility and constant-time named lookup are preserved. Five ownership regressions cover resolved and emitted styles, nesting, and unwind cleanup; the existing `text/theme_named_style` Python fixture remains unchanged. |
| Text | Styled spans, wrapping and full justification | Implemented | `src/text.rs` | Renderable text and strings honor allocated width, overflow, and justification; explicit heights clip while normal output scrolls. Crop and ellipsis wrap between words, preserve later words after oversized tokens, and retain the Rust three-dot ellipsis. Full justification expands nonfinal wrapped lines and preserves explicit paragraph boundaries, styles, and hyperlinks. Unicode tab stops use terminal cell widths. Appending and joining preserve child base styles and links under span overrides. Inline regressions include seven independently obtained Python Rich 13.9.4 wrapping cases; E2E and property tests cover the broader text pipeline. |
| Measurement | Min/max width protocol | Implemented | `src/measure.rs` | Built-in Text, str/String, Panel, and responsive measurable panels implement RichMeasure. Text distinguishes longest words from natural line widths; strings honor markup/emoji and console tabs. Regressions cover Unicode, empty/whitespace content, extreme tab/padding values, measured wrappers, and Columns reflow without speculative rendering. |
| Unicode width | CJK/emoji width | Implemented | `src/cells.rs`, `src/segment.rs` | Segment splits replace a bisected double-width character with a styled space in each half, retaining exact crop/division widths and hyperlinks. Regressions include independent Python Rich 13.9.4 split/crop/divide cases, combining marks across style boundaries, nested Layout cells, and Unicode geometry properties. |
| Terminal detection | Color + width detection | Implemented | `src/terminal.rs`, `ConsoleBuilder` | Explicit `no_color()` disables styling independently of terminal forcing; a later explicit color system re-enables it. Automatic detection retains nonempty `NO_COLOR` handling. Subprocess regressions cover builder ordering, forced terminals/nonterminals, colors, attributes, and hyperlinks. |
| Console | Independent interactive policy | Implemented | `ConsoleBuilder::force_interactive` | Disabling interaction retains styled terminal output while Live renders its final snapshot, Status prints once, prompts return validated defaults without input, and Pager uses Console output. Enabling interaction supports supplied prompt readers without changing terminal/color capabilities or password-stdin checks. Live capture independently requires terminal output, and explicitly disabled interaction emits no cleanup cursor controls. Public terminal-policy regressions cover flag combinations, styles/links, Live/Status lifecycle, defaults, readers, terminal capabilities and paging; validation is recorded in bead `bd-intr`. |
| Terminal controls | Capability-aware Console controls | Implemented | `Console::encode_segments`, Console helpers | Nonterminal output suppresses structured controls. Built-in helpers additionally respect dumb terminals and participate in capture/recording without invoking render hooks. Captured alternate-screen commands leave the physical session unchanged. Subprocess cases cover normal, pipe, dumb, and unknown terminals; raw writer helpers remain unconditional. |

---

## Renderables (Structured Output)

Panel titles and subtitles remain within one border row. Caption measurement and
rendering share control-character normalization and terminal-cell tab stops;
tab expansion is bounded by the available caption width. Styles and hyperlinks
survive normalization, Unicode clipping and ellipsis. Public `panel_captions`
regressions cover all alignments, repeated resizing, fitting Panel/Table/Layout
composition, zero dimensions and extreme tab sizes without changing Python
fixtures. These regressions await runtime validation after executor failures.

Table and column highlighter settings apply to visible text cells. The Table
unit tests exercise scoped theme changes, linked cells, header and footer
overrides, and propagation of layout and highlighting options to measured
and unmeasured children. Titles and captions share the table's row budget.

Fixed `Columns` grids honor measured minimums when possible. Inline regressions
cover linked CJK labels, mirrored padded columns, child callback counts,
rounding and extreme tab stops under bounded and scrolling output.

Automatic table sizing reserves each column's measured minimum when the
combined minimum fits. The Table tests cover linked wide glyphs, short status
labels, nested child measurements, headers, footers and hidden Markdown rows.

`Table<'a>` and `TableEntry<'a>` support borrowed children in body cells,
headers, and footers, including `Pretty::new(&value)` and borrowed nested panels.
Clones share renderables without eager formatting; natural measurement and the
active console remain effective. Four public table regressions cover borrowed
non-Clone data, headers/footers, live interior-mutable values, reflow, scoped
styles and hyperlinks, skipped zero-height callbacks, and owned tables in Live.
This extends Rust composition without changing Python fixtures.
Additional regressions cover erased measured children, shared-child drop behavior,
exact styled equivalence across viewports, and unsized Debug values.

Custom `ProgressColumn` callbacks can return `TableEntry<'_>` borrowing a reusable
renderable held by the column. The display retains its column snapshot until
cells are rendered; built-ins continue to produce owned cells. An inline
regression checks configured borrowed cells across tasks and viewport changes,
including styles and links.

`Text::split_with_options` supports literal separators, retained delimiters,
and trailing empty fields. Its regressions cover Unicode character offsets,
overlapping style spans, and hyperlinks. `split_lines` retains its trailing
empty line behavior.

For tasks with an unknown total, a configured `BarColumn` animates across its
allocated width and freezes when the task clock stops. A failed Progress
startup can be retried after a custom column panics. Dropping the last Progress
handle during an unwind skips the final user-rendered snapshot.

Markdown block-spacing regressions cover rules, paragraphs, headings, code
fences, lists, and blockquotes. Explicit heights bound prose and heading layout
through Text's visible-row path, including tabs, decoded line breaks, nested gutters,
footnotes and justification. Code fences also receive the remaining row budget.
Styled-prefix and oversized-tab regressions cover both public rendering and
layout before final clipping. Parsing/source storage remain document-wide.
Tables measure later rows to preserve natural column widths, retain at most
one body row per available display row, and limit drawing to the visible region.

JSON rendering into a fixed-height region stops traversing once its tokens
cover the visible prefix and wrapping lookahead. Unsorted objects retain
insertion order through a lazy iterator. Sorted objects still collect their
keys. Regression cases compare styled output with rows from a full render
across narrow widths, Unicode text, escapes, and custom indentation.

The shared Text folding path excludes discarded break whitespace from the next
line's width. Six independent Python Rich 13.9.4 expectations cover following
words, multiple spaces, CJK and combining marks. Public `tests/e2e_text.rs`
regressions also cover expanded tabs, explicit blank lines, repeated resizing,
hyperlinks and style overrides under a two-row height limit.

With an explicit finite height, Text's `Renderable` path expands tabs lazily and
materializes only visible folded rows plus required lookahead. Crop and ellipsis
preserve whole-word wrapping and later words after oversized tokens; they may
scan a complete visible or lookahead word while retaining only its needed prefix.
`Ignore` retains the full visible logical line. A viewport's `max_height` alone
does not clip scrolling output. Scrolling prose and whole-word wrapping skip
discarded tab spaces too, including in `Text::wrap`. Nonwrapping rendering
skips cropped spaces while the public nonwrapping `wrap` retains all text.
Public regressions in `tests/e2e_text.rs` compare styled prefixes across
overflow/justification modes and cover extreme tab stops, long paragraphs,
Unicode, overlapping spans and hyperlinks. These establish Rust rendering
behavior without changing Python fixtures.

| Renderable | Python Rich Feature | Status | Rust Location / Flags | Evidence / Notes |
|---|---|---|---|---|
| Table | Auto-sizing tables and borderless grids | Implemented | `src/renderables/table.rs` | Grid and row tests cover implicit columns, ragged rows, styled cells, collapsed gutters, expansion, multiline alignment, and no-wrap overflow. Nested renderables receive the column width and the active console. Infeasible fixed/minimum widths and padding are bounded before rendering. `RichMeasure` and `TableEntry::measurable` retain natural widths without speculative child rendering, including fitting Panel/Group/Columns composition. Expanded or explicitly sized tables allocate the whole positive-ratio budget, reserving nonratio columns and feasible explicit floors. Minimum-width-only expansion remains content weighted; zero-ratio columns retain Rust's content-sized behavior. All 73 Table unit tests, 107 table E2E tests, 71 width-algorithm tests, and 51 unchanged Python fixtures pass. |
| Panel | Panels with titles, subtitles, and nested renderables | Implemented | `src/renderables/panel.rs` | E2E coverage exercises allocated interior width/height and the active console. Natural measurements include content, padding and captions. `with_measurable` sizes expanding children before rendering fitting panels; regressions verify repeated narrow/wide reflow and that measurement never renders children. `with_renderable` still accepts unmeasured children. Panel and Table `box_style` builders accept owned or borrowed runtime `BoxChars`, retaining their own configuration independently of content lifetimes. Public regressions cover local configuration factories, subsequent source mutation, cloning, narrow reflow, caption links, header/body/footer border roles, safe-box overrides, and transfer through Layout into Live. |
| Rule | Horizontal rules | Implemented | `src/renderables/rule.rs` | Repeating patterns fill their allocated terminal cells, including odd widths, combining marks and partial wide glyphs. Control-only/zero-cell patterns have visible fallbacks; safe-box consoles use ASCII. Titles retain spans and links through single-row control normalization and bounded tab expansion. Reusable rules resolve active `rule.line` and `rule.text` themes on each draw, with explicit line/title overrides. `RichMeasure` permits a single-cell allocation for fitting Panel, Columns and Table compositions. Standalone colors, literal titles and narrow-title crop behavior remain unchanged. Unit and public composition regressions cover these contracts; Console rules and blank lines retain hooks and recording. |
| Tree | Hierarchical trees | Implemented | `src/renderables/tree.rs` | `TreeNode::from_renderable` and `Tree::from_renderable` accept owned or borrowed labels and forward the active console and allocated width. `RichMeasure` and `from_measurable` retain natural widths without speculative rendering. Inline regressions exercise multiline guides, styles, links, icons, collapse/depth limits, empty labels, height bounds, and Columns reflow. `test_tree_nested_renderables_match_python_reference_on_resize` includes Python Rich 13.9.4 expectations at widths 14, 18, and 24. Complete upstream Tree API parity is not claimed. |
| Progress | Progress bars + spinners | Implemented | `src/renderables/progress.rs` | Bars resolve active Console themes while preserving explicit styles and standalone palettes. Narrow allocations retain useful status, styled Unicode descriptions and links; labels expand only visible tab runs, and finished-message strings use Console tab settings. Zero totals start complete, count and byte updates share accounting, and changing a byte total immediately reconciles completion. Saturating counters, exact integer completion and checked ETA conversion handle numeric extremes. Unit and public viewport regressions exercise these behaviors, including shared/configured rows and nested Panels. Existing Python fixture expectations are retained. |
| Status | Configurable status animation | Implemented | `Status`, `StatusContent`, `StatusOptions`, `Spinner` | Styled Text messages retain spans and links; structured content can contain tables, panels, shared layouts or progress displays beside a stable spinner column. Measurable children retain their natural widths without speculative rendering. Configurable spinners use elapsed time, explicit intervals/speed, and the active `status.spinner` theme. `Spinner::named` and FromStr expose all 73 Rich 13.9.4 animations with exact original frames/intervals, sorted discovery and typed errors; `custom_owned` accepts runtime frames with shared clone storage and owned segment output. Status supports atomic content/spinner updates, manual refresh, explicit stop/restart and output errors. Files/pipes print once per start, with failed starts retryable. Public interactive and progress viewport regressions cover the entire catalog, ownership, composition, callback reentry, concurrent updates and lifecycle behavior. |
| Progress | Multi-task progress manager | Implemented | `src/renderables/progress.rs`, `src/renderables/progress/{column,text_column,tracking}.rs` | Shared task state, atomic counts, timing, visibility, Live lifecycle, configurable `ProgressColumn` cells, declarative `TextColumn` templates, styled `Text` fields, iterator tracking, and Read/Write adapters. Inline regressions exercise snapshot formatting, exact counts, scoped themes, Unicode fields, frozen snapshots, unlocked callbacks, shared widths, partial/error I/O, early iterator exits, unknown totals, task removal, counter overflow, and concurrent accounting. E2E/thread-safety tests cover lifecycle, custom-column reconfiguration, and final pipe output. These Rust APIs and the documented text format subset do not establish complete Python Progress API/output parity. |
| Columns | Multi-column layout | Implemented | `src/renderables/columns.rs` | Owned/borrowed renderables and measured children receive the active console and allocated widths. Multiline cells, styles, blank lines, alignment, column-first order, and right-to-left order are supported. Reference cases include Python Rich 13.9.4 multiline text, incomplete rows, and panels at widths 18 and 22. Packing regressions include regrouping unequal-width entries into a valid two-column fit. `push_measurable` uses `RichMeasure`; `column_width` supplies a preferred width for responsive grids, including unmeasured children, while `column_count` selects an explicit count. Equal-width expanded spacing retains Rust behavior and is not full Python layout parity. |
| Group | Vertical render groups and fitting measurement | Implemented | `src/renderables/group.rs` | `fit` controls measurement, and children retain vertical boundaries in both modes. `push_measurable` supports natural widths without speculative rendering; owned groups are Send + Sync for Live/Layout. New inline tests cover Python Rich 13.9.4 fitting-panel reference output, composition, links, active-console options, and combined height bounds. All 41 Group unit tests and 22 Panel unit tests pass, including Python fitting-panel expectations and the fix preserving measured width for short or empty output. |
| Emoji | Emoji renderable | Implemented | `src/renderables/emoji.rs` | Unit tests |
| Padding | Padding | Implemented | `src/renderables/padding.rs` | Golden tests and inline responsive-composition tests. `Padding::from_renderable` accepts owned/borrowed children, forwards the active console and reduced dimensions, and preserves styles and explicit blank rows. |
| Align | Alignment | Implemented | `src/renderables/align.rs` | `from_measurable` and `with_measurable` size children before rendering, so expanding Panels and Syntax blocks can be centered or right-aligned at their natural widths. Unmeasured constructors retain allocated-width rendering. Golden and inline regressions cover single-render measurement, nested borrowed wrappers, active-console styles/links, repeated reflow, blank rows, zero/extreme dimensions, vertical placement, and optional fill. |
| Constrain | Constrain renderable width (`rich.constrain`) | Implemented | `src/renderables/constrain.rs` | `Constrain<R>` accepts owned or borrowed children and retains their Send + Sync bounds. `new_measurable` preserves natural measurement; boxed local trait objects remain supported. All six inline tests pass, including styled borrowed composition, Live/Layout/Table use, exact passthrough, and consistent width options. Existing Python fixtures cover `constrain/rule_width_10` and `constrain/none_passthrough`. |
| Control | Terminal control renderable + control-code helpers (`rich.control`) | Implemented | `src/renderables/control.rs`, `src/segment.rs`, `src/console.rs` | Python fixture conformance: `control/clear`, `control/move_to_column_offset`, `control/title`. Includes `strip_control_codes` and `escape_control_codes`. |
| Pretty / Inspect | Debug-based pretty printing + type inspection | Implemented | `src/renderables/pretty.rs` | Adaptive Debug layout, active Console themes/highlighting, styled wrapping, and explicit compact/expanded modes. Pretty implements RichMeasure without invoking the highlighter; reference measurements cover Python Rich 13.9.4 nested lists. Inspect shares allocated width/height between its type header and body, renders fields with the active Console, supports `expand_fields(true)`, and retains ambiguous Debug output in full. Inline regressions cover borrowed measured panels, scoped themes, links, callback counts, quoted punctuation, and empty/header-only viewports. Rust field extraction remains a documented Debug heuristic. |
| Traceback | Traceback rendering + Rust error sources | Implemented | `src/renderables/traceback.rs`, `Console::print_error` | Explicit frames and Python `traceback/basic` fixtures remain supported. `Traceback::from_error` snapshots Rust Error source chains with cycle/depth bounds and visible omission notices. Messages, causes, and frame locations wrap within the allocated width; missing source files retain their locations. Inline regressions cover borrowed errors, distinct/recursive sources, nested panels, styling, height bounds, and extreme source indices. Automatic current-stack capture remains optional (`backtrace`); locals and origin frames require caller-supplied information. |
| Syntax | Syntax highlighting | Partial | `src/renderables/syntax.rs` (feature `syntax`) | Python fixture conformance (`syntax/basic`, `syntax/python_assign`, `syntax/no_terminal`) now checks ANSI directly and passes for covered Rust + non-Rust defaults via `python-rich-default` compatibility behavior. Custom syntect theme/syntax loading is implemented (`Syntax::theme_set`, `Syntax::syntax_set`, `load_themes_from_folder`, `load_syntaxes_from_folder`) and covered by `tests/e2e_syntax.rs`. `Syntax::line_range` selects a source excerpt and `highlight_lines` marks displayed line numbers. Unit tests exercise lexer state, CRLF, wrapping, and source-line bounds. Console falls back to plain text for an unknown lexer and to the built-in palette for an unknown theme. Direct rendering returns typed errors. File-backed highlighting uses the active syntax registry to detect filenames, extensions, and first-line declarations; callers can override the language. |
| Markdown | Markdown rendering | Partial | `src/renderables/markdown.rs` (feature `markdown`) | Python fixture conformance covers plain/emphasized text, links, images, and fenced Rust code. The narrow `markdown/fenced_code_wrap` case has one documented correction for upstream source loss: original output is retained, and corrected plain/ANSI output is checked exactly against an independent Python Syntax render with padding reserved before wrapping. Code blocks preserve source characters, literal spaces, blank rows, and expanded tabs inside nested gutters. GFM tables use the Table renderer for width allocation. Paragraph, list, blockquote, and table-cell regressions cover styled links, continuation prefixes, images, inline code, and link suffixes. |
| JSON | JSON pretty-print | Implemented | `src/renderables/json.rs` (feature `json`) | Python fixture conformance covers `json/basic`, `json/nested`, `json/compact_indent_none`, `json/indent_tab`, `json/bools_null`, `json/ensure_ascii`. Iterative traversal preserves complete deeply nested values. Source/map insertion order is retained unless `sort_keys(true)` requests recursive sorting. Supports Python Rich compatible options: `indent: None|int|str`, `sort_keys`, `ensure_ascii`, `highlight`, plus `from_data` constructor parity. All 62 tests in `tests/e2e_json_formatting.rs` pass, including deep round-trips, 512-level rendering on a 64 KiB thread stack, key order, sorting, and Unicode tab stops. |

---

The Syntax CLI loads local grammars and themes alongside bundled definitions.
Tests exercise extension overrides, explicit language selection, first-line
detection, streamed multiline excerpts and merged catalogs.

File-backed Markdown resolves local links against the source document for
OSC 8 and recorded HTML. Coverage includes reference links, query strings,
fragments, images, table cells, percent escapes and non-UTF-8 Unix paths.

`Layout::tree` and `SharedLayout::tree` show visible and hidden splits.
`tree_for_size` adds cell allocations for debugging resized dashboards.
Tests cover duplicated names, unallocated panes, scoped themes, narrow
viewports and ASCII fallback with independent measurement.

`Json::stream_array` and `rich-json --stream-array` deliver each element of
one top-level array separately. Tests cover an open pipe, early sink failure,
one-byte reads, high-precision numbers, nested objects, malformed delimiters
and the maximum nesting depth.

Default Rust highlighting recognizes complete radix/fraction/exponent literals,
numeric type suffixes, raw and Unicode identifiers, and generic declaration
names across comments and source lines. Seven `default_rust_` E2E regressions
cover full-token colors, ranges/member access, weak-keyword and primitive-name
contexts, malformed-source fidelity, strings/comments, Markdown code and linked
wrapped excerpts. These targeted lexer improvements retain the existing palette
and do not claim exhaustive Pygments or Rust parser parity.

`Traceback::from_panic` snapshots panic payloads and runtime source locations.
The opt-in `install_panic_hook` prints through a dedicated stderr Console and
returns the previous handler for explicit restoration. Its recursion guard and
I/O fallback preserve the previous hook; dropping that returned handler does
not replace a newer installation. Subprocess regressions in `e2e_rendering`
cover literal, owned and opaque payloads, ANSI/NO_COLOR, source ownership,
concurrent panics, explicit restoration and failed-output fallback. Optional
backtrace and syntax features add stack capture and source highlighting.

`Columns::column_width` supplies a preferred content width, enabling responsive
grids of unmeasured renderables without application-side column-count calculations.
Padding and gutters remain separate; explicit counts override automatic packing,
and expansion can fill spare space. Six inline regressions cover Python Rich
13.9.4 fixed-width references, resize, measurement without child rendering,
alignment, Unicode links, ordering, and extreme widths.

Tree and Columns render children with the enclosing console after allocating
guides, gutters, and padding. Explicit height limits clip the resulting flow;
labels and cells retain their natural heights. Their regression cases preserve
blank lines, styles, hyperlinks, and responsive nested panels/tables.

Nested flowing containers and Status forward `ConsoleOptions::height_limit` to
Text, Markdown, JSON, Syntax and other built-in renderers. It bounds the visible
prefix without stretching short children or changing viewport geometry; explicit
`height` retains its allocation semantics. Panels preserve real border positions,
Layout/Screen preserve their complete canvas, and fully hidden children are not
rendered. Status restores the independent prefix through its top-aligned table
cell without making flowing content fill a fixed height. Width measurement and
alignment-dependent natural geometry retain their full-content fallbacks. Public
and inline regressions compare exact styled
prefixes, links, Unicode, natural panels, table alignment, hidden callbacks,
zero-sized regions and extreme tab/padding values. This is a Rust composition
contract; it does not claim bounded parsing or full Python API parity.

Markdown implements `RichMeasure` for fitting Panels, Align, Columns, Groups,
Trees and Table cells. Its parsed-content pass measures visible inline runs,
container prefixes, heading frames, code padding and real Table geometry without
rendering or lexing. Seven public measurement/composition regressions cover exact
widths, hidden/printed URLs, images, code/tab feature modes, nested containers,
zero/extreme settings and styled/link-preserving reflow. This is a Rust
composition addition; the existing Python fixture corpus is unchanged.

`Markdown::html(true)` and `rich-markdown --html` display text in embedded HTML
blocks and support line breaks and balanced inline formatting. The Markdown
`html_` tests exercise raw text, nested lists, tables, malformed input, styles
and height limits. The feature is a terminal presentation subset.

`Markdown::autolinks(true)` and the viewer's `--autolinks` flag add opt-in
GFM-style bare HTTP(S), `www.` and ASCII email recognition over parsed text.
Existing links, image labels, code and HTML nodes are preserved. Escapes/entities
have already been decoded, so this is a Rust extension rather than a claim of
full GFM inline-parser parity. Shared cached events drive both measurement and
rendering. Regressions cover punctuation, invalid domains, adversarial repeated
prefixes, default/toggled behavior, exact explicit-link equivalence through
reflow, scoped styles, exports, and CLI printed/terminal link modes.

Intrinsic Markdown table measurement retains per-column bounds and one active
cell while scanning all rows. Shared native Table geometry preserves decoration
and width constraints. Regressions compare exact native measurements and check
a 3,000-row document whose widest cell is hidden by the allocated height, with
different tab stops and hyperlink modes. Parsing still covers the source.

Markdown measures tab stops without expanding them. Prose and headings use
width-aware Text layout in both scrolling and clipped output; table cells retain
tabs through column allocation. Hidden rows contribute measurements without
expanded spaces. Visible styles and hyperlinks survive while discarded tab runs
are skipped; natural-width rendering retains all spaces.
Console tab stops apply across style boundaries; zero uses the Rich default of
eight. Footnote labels share the parser's Unicode case-folding identity without
changing the original source or discarding definition bodies. Public regressions
exercise Unicode aliases, distinct labels, repeated resizing, exact row widths,
source retention, and styles/hyperlinks across expanded spaces.

Syntax's default palette honors scoped custom grammars named `Rust`, including
selection through `.rs` filenames and multiline parser state. Source styles in
`highlight_range` clip to the returned prefix when their endpoints exist in the
original source; hidden or nonexistent ranges do not leak into the excerpt.
Four E2E regressions cover custom rules, theme fallback, CRLF/tab normalization,
Unicode, source links, style precedence, wrapping and explicit height. The
bundled grammar's existing Python compatibility behavior remains unchanged.

The optional Syntax feature supplements Syntect's original registry with
two-face grammars, adding TypeScript/TSX, TOML, Dockerfiles, Kotlin, Swift and
PowerShell without replacing existing named/extension matches. Detected grammars
remain paired with their owning registry, including supplementary-only file
extensions whose grammar name also exists in the original bundle. Both
Syntax and Markdown offer isolated `syntax_set` or additive `extra_syntax_set`.
Their CLIs share local grammar and theme directories, validation and catalogs.
Public Syntax and Markdown regressions cover token
styles, embedded TSX, filename/extension/shebang detection, custom precedence,
multiline excerpts, source links, explicit heights, nested fences and inline
table code. Existing Python fixture expectations are unchanged; grammar coverage
does not claim complete Pygments classification parity.

Syntax retains only the highlighted source prefix required by a cropped or
height-limited display while advancing lexer state through the complete physical
line. The Rust scanner borrows tokens, and the RGB path avoids collecting an
additional Syntect token vector. Regression tests cover retained token storage and
style creation, cropped multiline state, UTF-8 boundaries, extreme tabs, CRLF,
excerpts, wrapping and source overlays across all palettes. Source normalization
and Syntect parser working storage are not bounded by this output budget.

Tables also honor explicit height across titles, borders, headers, body rows,
padding, leading, footers, and captions. Zero dimensions avoid child callbacks;
fully offscreen cells skip rendering while all rows still contribute width
measurements. Visible cells retain natural heights for vertical alignment.
Inline and E2E regressions check exact styled prefixes, Unicode, hyperlinks,
extreme padding/leading, and callback counts across Layout resizes. The direct
`Table::render(width)` API and unconstrained console output remain unbounded.
This is a Rust bounded-rendering contract, not Python's direct Table-hook behavior.

Table body styling composes column defaults, stripe styles, explicit row styles,
cell overrides, and text styles. Padding and vertical/ragged filler retain the
same effective style. `Table::footer_style` exposes the global footer style;
column header/footer styles override their respective global role styles without
inheriting body stripes. Independent Python Rich 13.9.4 expectations cover
negative attributes, explicit text spans, role isolation, and whitespace column
dividers that inherit row backgrounds while respecting border overrides.

Table header, footer, title, and caption defaults now resolve their `table.*`
styles from the active Console on every render. Explicit styles, including empty
ones, replace those defaults while column/cell/Text overrides remain effective.
Standalone rendering retains its palette. Three E2E regressions cover scoped
and replacement themes, negative attributes, hyperlinks, nested Layout/Panel/Table
composition, repeated resizing, and recursive padding clamping.

Progress columns render immutable `TaskSnapshot`s outside the task lock. Fields
are a `BTreeMap<String, Text>` and retain literal text, spans, and hyperlinks;
resetting a task preserves them. Built-in columns cover descriptions, bars,
spinners, percentages, counts, elapsed/remaining time, file sizes, and transfer
rates. `ProgressColumn::with_table_column` configures layout, and closures
`Fn(&TaskSnapshot) -> Text` can supply application-specific cells.

`TextColumn` formats multiple snapshot values and styled fields declaratively.
Literal and explicitly marked-up constructors validate template syntax before
rendering; task values are inserted afterward, preserving literal brackets,
Unicode spans, links, hyperlink IDs, and metadata. Alignment, cell widths/text
precision, exact decimal counts, floating precision, seconds, flags, escaped
braces, missing-value fallbacks, and optional highlighters are supported.
Template names remain deferred in returned `Text`, below each field's own base
and span styles; the same prepared cell can follow another Console's theme while
retaining formatted padding and precision. Normal shared table allocations apply.
This documented grammar is a subset of Python formatting, not arbitrary
attribute access or a complete Python format-language implementation.

Bars and built-in columns resolve applicable `bar.*` and `progress.*` defaults
against the rendering Console on each refresh. Explicit component styles,
including empty styles, replace their defaults; Text spans and hyperlinks remain
effective, and standalone rendering retains its palette. Custom columns can
override `render_with_console`; its default delegates to `render`, and configured
columns forward the hook. Default task bars and `BarColumn` use exact integer
counts to distinguish unfinished work from completion.

Default shared rows reserve complete numeric status before descriptions. They
fall back to a percentage when full counts cannot fit, to a small bar in one to
three cells, or to a spinner for an oversized unknown-total count. Description
normalization uses that final allocation and skips hidden tab expansion while
retaining Unicode spans and hyperlinks. The public viewport tests exercise these
fallbacks, extreme tab stops, exact styled prefixes across resizes, semantic
styles, and nested Panels without claiming additional Python parity.

Progress lifecycle callbacks and worker joins also run outside the lifecycle
lock. Uncontended start/stop calls finish synchronously. A request made during
another lifecycle operation publishes its desired state without waiting; the
current operation reconciles the latest request, and redundant refresh calls
coalesce. `is_started()` reports the requested state. Bounded regressions cover
callback shutdown/restart, concurrent requests, worker shutdown, startup I/O
errors, and pipe-mode recovery after a callback panic.

Tracking adapters count yielded iterator items and bytes actually read or
accepted by a writer. They do not measure successful item processing or durable
storage. `track` creates a fused `ProgressIterator` (also named `ProgressIter`):
on first exhaustion, its unknown total becomes the consumed count and the task
finishes. Exhausting `track_task` never finalizes a shared task. Unknown-total
I/O tasks remain open after EOF, flush, or drop; the application calls
`finish_task` when the complete operation succeeds. Buffered consumption counts
observed bytes, while peeks and seeks add no progress. Bookkeeping failures are
exposed through `tracking_error()` without discarding items or replacing
successful I/O results. These semantics are exercised in
`src/renderables/progress/tracking.rs`, separately from Python output conformance.

When printed through `Console`, Markdown resolves paragraph, heading, emphasis,
link, blockquote, marker, rule, and plain code styles against the active theme.
Explicit style builders override the corresponding theme entry. The standalone
`Markdown::render(width)` API retains its own palette. Syntax-highlighted fences
continue to use the syntax theme with an optional explicit block-style overlay.

`Markdown::style` supplies an inherited base across the complete document,
including fenced syntax, structural markers, frames, and final line padding.
Local styles retain precedence for colors, explicit negative attributes,
hyperlinks, IDs, and metadata. Public E2E regressions cover direct and Console
rendering, geometry, bounded Panel/Table composition, and recorded HTML/SVG
exports, with and without the `syntax` feature.

Markdown exposes fenced-code themes through `code_theme`, opt-in inline
highlighting through `inline_code_lexer`, and a separate `inline_code_theme`
override. Explicit `code_block_style` also applies to syntax-highlighted blocks
and padding. Configurations retain plain styled-code behavior without the
`syntax` feature. Seven new E2E regressions cover theme inheritance, independent
fallbacks, explicit styles, wrapped links/emphasis, table reflow, and the
Markdown-only build. Those code-theme changes passed 165 E2E tests with all
features and 160 with Markdown alone. The Python harness passes 50 unchanged references and
one documented, exact plain/ANSI correction for narrow fenced-code source loss.
All 51 original Python `expected` objects remain intact; full Pygments parity is
not claimed.

With `syntax` enabled, `Markdown::syntax_set` and `theme_set` share custom
registries with both fenced and inline code. Grammar replacement and theme
fallback follow standalone Syntax, including custom names overriding built-ins.
Three public E2E regressions cover a custom language, separate block/inline
palettes, nested and table reflow, emphasis, links and literal source fallbacks.

Code blocks reserve padding before wrapping, preserve significant spaces and
blank source rows, and expand tabs at four-cell stops. Plain/unlabeled/indented
blocks now use the same rectangular padding as highlighted blocks; very narrow
allocations reduce side padding so two-cell glyphs fit when possible. Empty
fences remain visible. Plain-code folding advances through the source without
rescanning prior rows. Public regressions reconstruct long source lines and
exercise nested gutters, Unicode, styles, links, empty blocks, and natural width.

Markdown exposes paragraph justification through `Markdown::justify`. Paragraphs,
lists, and blockquotes share Text's full-justification behavior; headings, code,
and table-cell alignments remain independent. Focused Markdown regressions cover
hard breaks, final lines, nested gutters, styling, hyperlinks, and narrow widths.

Syntax's default non-Rust palette selects styles from lexical scopes instead of
guessing token classes from RGB values or token spelling. Regression cases cover
quoted operators in Python/JavaScript/Bash/SQL, comments and source excerpts,
interpolation and escapes, declarations, literal plain-text fallbacks, Markdown
code, and Markdown-source emphasis. Explicit RGB/custom themes and the existing
Rust compatibility scanner retain their own paths. Syntect and Pygments can
still classify less common constructs differently; exhaustive lexer parity is
not claimed.

Syntax supports `ansi_dark` and `ansi_light` as terminal-native palettes with
transparent backgrounds, native standard/bright token colors, dim comments and
line numbers, and natural row widths when no padding is requested. Explicit
backgrounds, padding, and gutter styles remain supported. Scope parsing retains
multiline state through excerpts; source-range styles and links survive wrapping.
Markdown block and inline code use these palettes through their existing theme
builders. Custom theme registries take precedence for matching names. The public
E2E cases include independent Python Rich 13.9.4 token-style references; Syntect
and Pygments token classifications are not claimed to match for every language.

Wrapped Syntax reserves its actual horizontal padding and line-number gutter
before splitting source into visual rows. Automatic and fixed code columns use
the available interior, so subsequent cropping does not discard the ends of
source rows. Explicit wrap limits remain code-cell limits; Markdown's existing
interior limit is not reduced twice. Six public regressions cover exact source
preservation, styled Unicode and tabs across panel resizes, gutters, explicit
heights, narrow interiors, and unchanged disabled wrapping. Natural-width
rendering keeps the requested code width. This source-preserving behavior is
consistent with the documented Markdown correction; Python fixtures are unchanged.

Markdown's nested quote/list regressions in `tests/e2e_markdown.rs` cover restored
outer quote context, ordered marker widths, styled links, and available-width
accounting for contained code, tables, and rules. The tests check structure and
content preservation using this crate's established visual conventions.

Syntax's default Rust compatibility scanner preserves nested block-comment,
quoted-string, and raw-string state across source lines and seeds that state
before rendering an excerpt. Character literals cannot accidentally open a
multiline string. Inline regressions check source preservation, lexical styles,
CRLF, Unicode, raw delimiters, and repeated rendering. The established palette
and ANSI fixtures remain unchanged; this does not imply complete Pygments parity.

Syntax indentation guides extend through blank rows to the next statement in
the selected excerpt. Only complete indentation levels get a guide. Wrapped
source is divided at ordered character offsets so token styles and hyperlinks
survive row breaks without rescanning the whole source for each row.

Syntax also preserves original tabs and line endings for newline-aware Syntect
grammars before expanding styled tabs and adding indentation guides.
`Syntax::dedent(true)` removes common indentation while retaining source numbers
and the original `plain_text()` input. New unit and E2E regressions cover custom
whitespace-sensitive grammars, Unicode cell stops, guide styles, dedented
excerpts, and panel resizing. All 48 Syntax unit tests, 102 Syntax E2E tests,
and the unchanged Python fixture harness (51 cases, including three Syntax
cases) passed on the pinned nightly.

`Syntax::render_stream` emits complete lines from buffered readers. Syntax unit
tests cover multiline lexer state, source annotations, input boundaries and
callback failure. `tests/syntax_cli.rs` verifies `rich-syntax --stream` delivers
Unicode lines on an open pipe before reporting a later UTF-8 error.

`Syntax::stylize_range` and `stylize_range_before` apply source-coordinate styles
after dedenting and tab expansion, before wrapping or cropping. Physical line
numbers and Unicode character columns remain stable across excerpts; visible
overlays retain styles and links within bounded output.

Syntax and Markdown honor zero-sized viewports and explicit heights through
`Renderable`, with height capped by `ConsoleOptions::max_height`. Viewport height
alone still allows scrolling output. Syntax bounds padding and tab expansion
before building visible output while preserving lexer context, indentation
guides, and partial wide-character padding. Direct natural-width Syntax rendering
is unchanged. All seven viewport regression tests pass, covering extreme
dimensions, wrapping, source ranges, and retained Markdown styles/hyperlinks.
The combined Syntax/Markdown E2E and unchanged Python fixtures also pass.

Inspect opts into whitespace-preserving folding for Debug field values. The JSON
renderable also preserves whitespace within quoted keys and values, and uses JSON
escapes for wide glyphs in a one-cell allocation. Explicit JSON height bounds
clip physical rows. Markdown shares a parsed document across clones and retains
the outer hyperlink on linked image badges.

Pretty and Inspect provide opt-in `max_depth`, `max_length`, and `max_string`
presentation limits. Omission markers retain counts; string limits count decoded
Unicode scalars without splitting escape sequences or character literals. The
iterative parser validates the complete recognized Debug representation before
abbreviation and preserves unknown custom output. Pretty measurement shares the
rendering path without highlighting; Inspect retains all field rows and limits
each value independently. Inline regressions cover nesting, maps, tuple commas,
expanded layout, styles/links, malformed values, and a small-stack deep input.
These limits do not bound execution or allocation inside a user's Debug formatter.

Pretty and Inspect can borrow a value with `new`, retain it with `owned`, or
share it with `shared(Arc<T>)`. Owned values require no Clone implementation;
shared values support unsized slices and Debug trait objects. Formatting stays
lazy, so shared interior-mutable values reflect their current data. Inspect
retains the underlying type name. Public regressions compare all ownership forms
across widths, heights, styles and limits, check Pretty measurement, and retain
non-Clone values inside measured tables, SharedLayout and Live displays.

The pager waits for the child to exit, accepts a successful early quit, and
replays the original text through the console after a failed exit. Its fallback
preserves line endings and reports writer errors. Both raw and captured-document
paging direct the child to the Console's standard stream: stderr consoles keep
reports out of piped stdout. A subprocess regression verifies actual transformed
pager output and failed-child fallback independently on stdout and stderr.

An explicit Console writer has its own destination identity. It defaults to
nonterminal/no detected color before explicit rendering overrides are applied;
builder order and stderr selection cannot replace it. Live never reserves
process stdio for a custom writer, including forced-terminal custom output while
another Console owns capture. Pager routes raw and formatted documents through
the custom sink, preserving recording, scoped capture, controls filtering and
explicit color policy. Public subprocess and real-PTY regressions verify actual
destinations while retaining external-pager early-quit/failure coverage.

JSON formatting uses an explicit traversal stack instead of replacing deep
containers with `[...]` or `{...}`. The `serde_json` `preserve_order` feature keeps
parsed, constructed, and serialized key order; recursive sorting leaves the
stored value unchanged. Indentation tabs use Unicode cell stops, and a zero tab
size preserves the original tabs.

JSON implements `RichMeasure` using the same formatting tokens and escaping.
Natural widths include quoted words, punctuation, sorting, indentation, Unicode
and ASCII escapes, and active Console tab stops, independently of explicit height.
Measurement does not construct styled segments or expanded indentation strings.
Three public regressions cover exact bounds, extreme indentation/tab values and
styled fitting Panel/Group/Columns/Table composition. The existing 512-level
small-stack regression also measures the value. Python fixtures are unchanged.

Through `Console`, JSON resolves the active `json.*` theme styles. An explicit
`Json::theme` takes precedence, standalone rendering retains its own palette,
and `highlight(false)` suppresses token styles. Scoped-theme and override
regressions are in `tests/regression_tests.rs`. Validation passed all 117
regression, 114 interactive, and 62 JSON integration tests, plus the unchanged
Python Rich conformance fixture harness (51 cases).

## Output / Export

| Area | Python Rich Feature | Status | Rust Location / Flags | Evidence / Notes |
|---|---|---|---|---|
| ANSI output | Styled ANSI rendering | Implemented | `Style::render_ansi` + `Console::write_segments` | Unit/regression tests |
| HTML export | Console export to HTML | Implemented | `Console::export_html`, `Console::export_html_with_options` | Rich-style templates with stylesheet or inline styles. Template values remain literal; hyperlink targets are escaped as HTML attributes. Public `export_fidelity` regressions cover source tokens, custom templates, and quoted URLs in both modes. |
| SVG export | Console export to SVG | Implemented | `Console::export_svg`, `Console::export_svg_with_options` | Rich-style SVG primitives and optional terminal-window chrome. Text and background geometry use terminal cells, and every rendered row has a clip definition. Public export regressions cover CJK, emoji, combining marks, styled runs, literal source/title tokens, unterminated final rows, custom identifiers, zero-width output, and invalid font ratios. These correctness fixes intentionally differ from upstream scalar-count geometry and incomplete row clips; the original Python reference is retained. |

---

Tree rendering, cloning and subtree cleanup use explicit traversal stacks.
The `e2e_deep_tree_*` subprocess regressions exercise 4,096 levels on a 128 KiB
thread stack. Additional public tests cover cloned branch ownership, shared
renderable destruction, exact styled output after edits, and maximum-size tab
stops in measured and nonwrapping labels. Allocated views retain only visible
guides; natural-width output still retains its full geometry. Custom label
callbacks and Debug implementations remain outside these traversal bounds.

Tree node styles now inherit beneath explicit label and renderable styles, with
independent per-branch guides retained on ancestor and continuation prefixes.
`test_tree_inherited_styles_match_python_13_9_4` checks independently rendered
Python reference text, guide glyphs, colors, and stripped guide weight attributes.
Inline cases cover sibling isolation, hidden roots, negative attributes, links,
backgrounds, collapsed markers, and fixed guide alphabets.

## Live / Layout / Logging

`Console::screen` provides manual full-screen rendering with automatic
cleanup. The `screen_guard_` cases in `tests/e2e_live.rs` exercise clipped
repaints, resizing, Live exclusion, replacement screens, captures and pipes,
failed writes, and panic unwinding.

Nested Live starts honor an immediate refresh, and nested or out-of-order stops
redraw surviving displays without waiting for another tick. Recursive refreshes
from a Live callback join the enclosing frame after application locks are
released. A renderer stopping its last display cleans up the last written frame;
replacement displays retain their automatic refresh worker even if their first
redraw panics. Eight public lifecycle regressions cover visible rows, output
errors, generation-specific rollback, locked callbacks and independent Consoles.

When a Live frame write accepts no bytes, or a later output hook panics before
encoding, cursor bookkeeping returns to the previous physical frame while the
writer remains locked. Four inline regressions cover rejected starts, stops and
refreshes, WriteZero, flush failures, hook panics and replacement-worker recovery.
Accepted bytes and writer panics are treated conservatively: arbitrary partial
ANSI-frame delivery does not claim exact cursor recovery.

Layout panes support runtime `set_size`, `set_minimum_size`, `set_ratio`, and
`set_visible` updates through named mutable lookup. `set_size(None)` restores
flexible sizing; `is_visible` reports the pane's own flag. Hidden subtrees retain
their content and remain addressable without invoking hidden renderers.
`named_panes_reconfigure_without_replacing_content` and
`nested_panes_reflow_after_visibility_and_constraint_changes` exercise reflow,
restored content/styles/links, nested visibility, clamping, and extreme sizes.
Geometry changes require a full layout redraw before using named-pane refresh.

`Layout::shared()` creates a cloneable `SharedLayout` for ownership by Live while
application workers retain named-pane updates. Content and geometry changes are
individually atomic. Rendering snapshots the tree and releases its lock before
calling children; replaced renderables and removed subtrees are dropped outside
the lock. Public `layout_shared` regressions exercise Live updates, alternate-screen
pane refresh, resizing, snapshot isolation, concurrent writers, reentrant renderers,
and content destructors, including rejected updates to missing names.

`Layout<'a>` and `SharedLayout<'a>` carry borrowed pane contents through the
recursive tree, named updates, split mutations, transactions and snapshots.
Borrowed Pretty, Table and Panel compositions remain lazy; clones share
non-Clone child renderers while retaining independent geometry. Snapshots retain
the application's data lifetime independently of their originating handle.
Public regressions cover scoped worker updates, live data changes, reflow,
destructor ownership, themed Unicode pane refreshes and clearing previous
content. Owned `SharedLayout<'static>` remains usable across unscoped threads
and in Live. This is a Rust ownership contract; rendering and locking algorithms
are unchanged.

| Feature | Python Rich Feature | Status | Rust Location / Flags | Evidence / Notes |
|---|---|---|---|---|
| Live | Dynamic refresh (`Live`) | Implemented | `src/live.rs`, `src/console.rs` | Clones share public-handle ownership; only the last handle stops its registration. Nested displays can stop out of order while the original driver retains terminal settings until the last display finishes. Render factories run outside the writer lock; static renderables use unlocked Arc snapshots, and replaced content/factory captures are dropped outside their locks. Immediate static updates reject obsolete prepared content; deferred updates preserve in-flight snapshots. Failed startup rolls back its registration while preserving callback-started children or replacements. Explicit stop propagates I/O errors while attempting all cleanup controls under the writer lock. A shared Console serializes initialization, restores stdio before replacement startup, and publishes workers only while registrations remain active. User rendering and thread joins occur outside lifecycle locks; failed obsolete starts reconcile the worker for surviving displays. Process-wide capture has one exclusive owner: conflicting roots receive WouldBlock before terminal changes, while nested displays share capture. Ten real-PTY scenarios cover stream combinations, late-created Consoles, retries, nested retirement, failed setup, and callback stop/restart. Redirection remains interactive-terminal-only. |
| Layout | Layout engine | Implemented | `src/renderables/layout.rs` | Ratio-based row/column splits with named lookups. Integer allocation freezes binding minimums and carries fractional remainders without exceeding the viewport. Regression tests exercise four-pane narrow resizes, fixed sizes, and extreme ratios/minimums. Infeasible minimums are clipped to the available region. `Layout::refresh_screen` repaints a named alternate-screen pane or subtree. The `named_layout_refresh` tests check cursor positions, padding, isolation from sibling renderers, and screen-session changes. |
| Logging | Rich logging handler | Implemented | `src/logging.rs` | `RichLogger` renders time, level, message, and linked source columns through the active console. Standard `log` structured fields retain literal keys/values and source order through one source visit and one highlighter invocation; typed ERROR fields retain their actual bounded source chains. Wrapped messages retain their column; narrow consoles stack fields when needed. Semantic themes and configurable message highlighters apply per record. Reference regressions include Python Rich 13.9.4 output at three widths, Unicode timestamps, links, hooks, and optional tracing. `RichTracingLayer` includes root-to-leaf span context, updated fields, and explicit parents. With rich tracebacks enabled, typed ERROR event fields retain their real bounded source chains and field names. The message and reports share one print transaction. Regressions cover real log macros, partial field-source failures, callback reentry, cross-thread spans, multiple layers, literal fields/quotes, multiple errors, source cycles, filtering, and complete-record hooks. |

Unix override guards own their saved terminal descriptors and close them after
restoration, including failed installation cleanup. Saved copies are
close-on-exec. A Linux real-PTY regression compares descriptor counts across
18 stdout-only, stderr-only, and combined capture cycles.

Noninteractive Live sessions skip intermediate frame rendering and refresh
workers while ordinary console messages pass through. The final nontransient
snapshot uses the latest deferred content once, with its source line endings,
styles, links and full height retained. Transient sessions remain silent.
Regressions cover nested owner order, callback-created replacements, panic
cleanup, export recording, and final write/flush errors without replay. Progress
also propagates final snapshot failures on files and pipes. Noninteractive
consoles cannot acquire the process stdio capture lease.

Interactive non-screen Live refreshes propagate an independent prefix budget
before rendering each child in the active stack. Crop and Ellipsis request the
remaining rows plus one row to distinguish overflow from an exact fit, accounting
for separators between displays. Existing dimensions and height allocations are
preserved. Built-in flowing renderers can skip hidden work; custom renderers that
ignore the budget are still clipped by Live. Visible refreshes and final output
remain unrestricted. This bounds participating renderers, not arbitrary callback
work, parsing, or full-content width measurement.

Live proxies propagate output errors through `write_all` and `flush`, while
direct `write` preserves accepted-byte accounting and defers delivery errors
until before the next input. Failure-injection tests cover short writes,
rejected-buffer retries, interrupted flushes without replay, retained tails,
and scoped capture with an unusable physical sink. The capture pump drains both
streams after errors; ordinary stop reports its first delivery error after
restoring state and joining workers. Synthetic pump regressions verify first
error preservation, both tails, lock release, cleanup, and subsequent restart.

Explicit proxy flushes retain a whole logical line when its trailing UTF-8
character or ANSI sequence is incomplete. Probing completeness does not advance
decoder colors or hyperlinks. Complete partial lines retain the existing newline
behavior; `LiveWriter::finish` resolves actual EOF using established malformed
input recovery, and the capture pump finishes both tails. Seven inline regressions
cover Unicode byte boundaries, SGR/OSC8/designator splits, previous decoder state,
known malformed prefixes, deferred flush failures, and one-time EOF output.

Captured stdout/stderr use independent line buffers and ANSI decoder state.
Partial reads preserve line boundaries and split Unicode; malformed UTF-8 is
replaced within its own line so later output continues. Three additional real-PTY
regressions exercise fragmented lines, interleaved Unicode tails, and invalid
bytes, while inline pump tests cover per-stream styles and received-tail flushing.
The proxy output pipeline applies Console color policy to captured ANSI. Raw
stdio flushes do not notify the pump; explicit proxy flushing supports partial
output. Unix readers use nonblocking data pipes and explicit cancellation.
Windows readers inspect available bytes with `PeekNamedPipe` before reading.
When a pipe is idle they park for 10 ms between probes. Stop wakes parked
readers. After stdio restoration, each reader drains a single snapshot of
pending kernel bytes and closes its channel sender. The pump waits for all reader senders to
close, consumes their complete queued prefix, and flushes partial tails. This
avoids waiting for inherited or duplicated writer EOF and excludes later writes
from extending shutdown indefinitely. The pump retains capture ownership through
actual exit, including when a render callback stops its own session. Real-PTY
regressions check retained writers, a live inherited child, worker retirement,
subsequent capture, and 1,024 pending lines with Unicode tails while a callback
is paused. Inline tests cover quiet pipes, pending kernel bytes, continuing
producers, and late reader messages. User callbacks and output writers can
still block stop.

Capture startup allocates pipes before changing process streams and starts
readers before a redirected writer can block. It publishes Console's saved
stdout writer before the startup transition ends, preventing feedback into the
capture pipe. The pump waits for that transition to finish before replaying
captured output. Fallible worker creation restores partial stdio state and joins
any readers before returning its I/O error. Unix teardown restores process
descriptors before switching Console back to its original writer and reports
restoration errors after cleanup. Descriptor-count regressions cover normal
capture cycles and failed initial rendering.

With panic unwinding enabled, Live attempts terminal and stdio cleanup before
resuming a final-render or final-hook panic with its original payload. During an
existing unwind, dropping the last handle skips user rendering and hooks.
Regression tests cover prior-frame geometry, preceding log rows, child/restart
survival, and a bounded subprocess that would abort on a second renderer panic.
Aborting panics and panicking cleanup writers remain outside this contract.

---

## Interactive Input

`Console::input` and `input_from` support one-line reads from stdin and
buffered sources with literal whitespace and exact prompt endings.
`InputOptions` controls markup, the response byte limit and terminal-only
hidden input. Tests use real piped stdin, one-byte reads, failing writers
and a Unix pseudo-terminal.

Prompt, TypedPrompt, Select and Confirm use fallible Console output for questions,
choices and validation feedback. An output failure returns `PromptError::Io`
before the next response is consumed. The `prompt_output_failures` matrix covers
write, partial-write and flush failures, repaired writers without replay, scoped
capture and noninteractive defaults. Four real-PTY scenarios exercise failed
password output with library-owned and caller-owned raw mode.

`Confirm` composes its label with literal `[y/n]`, `[Y/n]`, or `[y/N]` choice and
default hints, so markup parsing cannot consume them. Public output regressions
cover all three defaults, styled and literal labels, selected Enter defaults, and
retry prompts. Prompt and Select retain their existing literal-default behavior.

| Feature | Python Rich Feature | Status | Rust Location / Flags | Evidence / Notes |
|---|---|---|---|---|
| Typed input | `IntPrompt` / `FloatPrompt` | Implemented | `TypedPrompt<T>`, `IntPrompt` (`i64`), and `FloatPrompt` (`f64`) in `src/interactive.rs` | Input parses once through `FromStr`; typed validation applies to entered values and exact cloned defaults. Invalid input retries, while EOF, I/O, and byte-limit failures return. Defaults require `Clone + Display`, but prompts without defaults impose no formatting or cloning bounds. Regressions cover integer overflow, float syntax and finite-value validation, custom parser types, literal/default/password handling, and noninteractive behavior. |
| Inline choices | `Prompt` / typed-prompt choices | Implemented | `Prompt::choices` and `TypedPrompt::choices`, with `case_sensitive` and `show_choices` | Candidate strings constrain entered answers before custom validation or a single typed parse. Matching is case-sensitive by default; Unicode lowercase matching returns the first configured spelling. Hints are literal and independently hideable. Selected defaults retain exact values and still run validators. Password choices preserve whitespace and conceal candidates/defaults. Twelve public regressions cover these contracts and input/output failures; this does not establish complete Python prompt-output parity. |
| Password input | Hidden `Prompt` input | Implemented | `Prompt::password(true)` in `src/interactive.rs` | Requires real terminal input, disables echo before showing the prompt, preserves password whitespace, hides defaults in prompts and Debug, bounds input, and releases only the raw mode it enables. Caller-provided `ask_from` readers do not change terminal modes. Integration regressions cover validation and reader boundaries; Unix PTY regressions exercise entry, editing, cancellation, overflow and terminal restoration. |
| Choice input | Validated selection defaults | Implemented | `Select` and `Choice` in `src/interactive.rs` | Defaults match values or labels case-insensitively and return canonical `Choice::value` on interactive and noninteractive paths. Unknown defaults fail before input/output. Labels and default suffixes remain literal while prompt-label markup is supported. All 13 focused Select tests and the complete 126-test interactive suite pass. |

Password validation passed 123 interactive tests and 81 input-limit tests.
`tests/password_prompt_terminal.rs` verifies seven Unix PTY scenarios and
refusal of piped stdin even when terminal output is forced. Ordinary prompts
validate the normalized value they return; required whitespace-only input
re-prompts instead of returning an empty value after validation.

---

## Conformance Testing Status

| Topic | Status | Notes |
|---|---|---|
| Internal correctness tests | Implemented | Extensive unit/e2e/golden/regression/property tests in `tests/` |
| Python Rich fixture comparison | Implemented | `tests/conformance/python_reference` + fixtures; gated behind `conformance_test` |

---

## Explicit Exclusions (Out of Scope)

These are intentionally not planned for the Rust port:

- Jupyter/IPython integration
- Legacy Windows cmd.exe (use VT sequences via modern terminals)

---

## Maintenance Notes

- Keep this file aligned with real code paths and tests, not intended scope.
- If fixtures are updated, record the Python Rich version and generator timestamp in the JSON.
- For any new feature, add at least one test reference or conformance note in the Evidence column.

---

## Update Checklist (Keep Docs in Sync)

1. Update **this file** (`FEATURE_PARITY.md`) status and notes.
2. Update `RICH_SPEC.md` exclusions and phase notes.
3. Update README **Feature Parity** section.
4. If conformance fixtures change, update conformance docs and fixture version notes.
