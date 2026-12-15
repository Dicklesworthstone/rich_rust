# Conformance Fixtures (Python Rich)

This directory contains **fixture-based conformance tests** that compare `rich_rust` output against Python Rich output.

## Fixture Schema

Behavioral regressions also live alongside the implementation and in the E2E
tests. The layout allocator, wrapped tree guides, and responsive padding/alignment
include expectations checked against Python Rich 13.9.4. Additional composition
reference cases use [Python Rich 13.9.4, commit `43d3b047`](https://github.com/Textualize/rich/tree/43d3b04725ab9731727fb1126e35980c62f32377):

- `src/renderables/tree.rs`: `test_tree_nested_renderables_match_python_reference_on_resize`
  records Tree → Panel → Table output at widths 14, 18, and 24;
  `test_tree_distinguishes_empty_renderables_from_blank_rows` records empty and
  explicit blank-label behavior.
- `src/renderables/columns.rs`: `multiline_cells_match_python_rich_reference`,
  `column_order_matches_python_rich_for_incomplete_final_rows`, and
  `panels_match_python_rich_when_resized_and_can_be_borrowed` provide exact
  expectations for multiline entries, ordering, and panels at widths 18 and 22.
  Other regressions exercise active-console forwarding, styles, width/height
  bounds, and measured packing. Unmeasured entries require an explicit column
  count for side-by-side placement; `equal_width(true).expand(true)` spacing
  retains the established Rust behavior.

Tree lifecycle regressions in `tests/e2e_rendering.rs` run rendering, cloning and
cleanup of a 4,096-level tree on a small thread stack in bounded subprocesses.
Public cases also check shared-label destruction after branch edits and exact
styled output with maximum-size tab stops. These specify Rust traversal and
resource behavior; the existing Tree Python fixtures are unchanged.

The ReprHighlighter regressions in `src/highlighter.rs` specify literal delimiter
ranges, Unicode string boundaries, and themed Console/Pretty/RichLogger output.
JsonHighlighter cases specify complete-string tokenization, escaped key endings,
JSON whitespace, decimal/exponent tokens, Unicode character spans, inherited
styles and hyperlinks, and public Console/RichLogger integration. The JSON
highlighter accepts raw fragments and is available without optional features;
it does not validate or reformat input. These cases supplement the existing
`text/highlighter_repr` and parsed-JSON fixtures without replacing them or
claiming complete upstream highlighter parity.

`tests/deferred_theme_styles.rs` and inline Text/markup regressions specify reuse
of prepared names across consoles, scoped themes, composed renderables, Unicode
transforms, markup round trips, recording, and explicit fixed snapshots. Inline
highlighter cases specify retheming previously highlighted text and preserving
undefined semantic captures until a later theme supplies them. Concrete styles
and ANSI styles remain fixed; standalone text uses cached fallbacks. These Rust
contracts supplement the existing named-theme fixtures without replacing them.

ISO8601Highlighter regressions compare exact ordered named spans against
independently extracted Python Rich 13.9.4 expectations for 24 supported forms,
both with and without the optional final LF. Additional cases cover numeric
range boundaries, lexical/calendar differences, Unicode and whole-input
rejection, scoped themes, component precedence, inherited links, and public
Console/PrintOptions/RichLogger integration. These are default-feature Rust
tests, not additional serialized conformance fixtures.

Text overflow cases in `src/text.rs` and `tests/e2e_text.rs` check wrapping
around oversized words, trailing whitespace, styled continuations and explicit
no-wrap printing. The ellipsis uses this crate's existing three-dot spelling.

The `smart_pointer_renderables` cases in `tests/e2e_combined.rs` exercise Rust
ownership and trait composition: borrowed or erased Box/Rc/Arc contents, natural
measurement, scoped themes, and worker updates to a shared Layout inside Live.
They do not add Python fixtures or claim new Python output parity.

The `resolved_rich_casts` cases in the same file verify reusable resolved domain
presentations: active markup/themes/highlighters, preserved measurements in
Panel/Table/Group composition, borrowed segments, print options, direct rendering
after a cast-cycle break, and owned Live use. An inline protocol regression checks
that unknown measurements do not render the child. These extend Rust composition
without altering the existing `protocol/rich_cast` fixture.

Four bounded Text regressions in `tests/e2e_text.rs` compare explicit-height output
with styled prefixes of full renders and check extreme hidden/visible tab stops,
long paragraphs, later words, Unicode, overlapping spans, hyperlinks and full
justification. Folding retains visible rows plus lookahead; whole-word Crop and
Ellipsis may scan a complete visible or lookahead word while keeping its needed
prefix. Ignore preserves complete visible logical lines. These are public Rust
rendering regressions; the Python fixture corpus and expectations are unchanged.

The `bounded_flow` tests in `tests/e2e_input_limits.rs` carry finite output budgets
through Group, Columns and Tree into text, JSON, Markdown and Syntax. Status
content also retains the independent prefix through its table cell. The tests
compare styled prefixes, natural short panels, table middle/bottom alignment and nested
Layout/Screen placement; verify hidden callbacks are skipped; and exercise extreme
tab stops without allocating their hidden expansion. Inline Panel, Padding and
Align tests cover borders, padding, fitting width, Unicode, links and large
allocations. Viewport metadata remains independent of the emitted prefix, and
geometry-dependent measurement/rendering fallbacks are tested explicitly.

Layout runtime-mutation regressions in `src/renderables/layout.rs` exercise named
panes, hide/show reflow, fixed/flexible sizing, minimums, ratios, nested subtrees,
styles, links, and skipped hidden callbacks. These specify the public Rust API;
the existing Python allocation fixtures and expected output remain unchanged.

Tree measurement regressions in `src/renderables/tree.rs` exercise borrowed
labels, visible guide/icon widths, hidden nodes, and measurement without rendering.
`test_measured_trees_pack_automatically_in_columns_and_reflow` checks narrow
reflow. `column_first_packing_reconsiders_wide_items_grouped_into_one_column` in
`src/renderables/columns.rs` checks that unequal-width entries regroup into a
valid two-column fit after a wider grouping fails.

`test_tree_inherited_styles_match_python_13_9_4` in `tree_tests.rs` compares
independently executed Python output and segment styles for nested label and
guide inheritance. Inline Tree regressions cover hidden roots, sibling
isolation, explicit span overrides, negative attributes, links, backgrounds,
collapsed markers, fixed guide alphabets, and styled borrowed renderables.

Nested Markdown tests exercise container order, hanging indents, width bounds,
and styled content using the Rust renderer's existing visual conventions.

Syntax retained-prefix regressions in `src/renderables/syntax.rs` check borrowed
tokens, lazy style construction, UTF-8/tab boundary equivalence and lexer-state
continuation after cropped suffixes or hidden preludes. Public tests in
`tests/e2e_syntax.rs` cover large source lines, CRLF, source links and overlays,
dedenting, line-number gutters, wrapping and explicit heights with compatibility,
ANSI and RGB palettes. They bound retained highlighted output, not Syntect's
parsing operations, and preserve the existing Python fixtures.

Markdown measurement tests in `tests/e2e_markdown.rs` assert visible-text minimum
and maximum widths, container/heading/code/table geometry, link visibility,
image fallbacks, custom tab stops and syntax-feature differences. Composition
cases render measured Panels, Align, Columns and Table cells with exact output
and retained styles/links after theme and width changes. These specify Rust
natural-width composition without speculative rendering or changes to Python
fixture expectations.

Opt-in bare-autolink regressions in `src/renderables/markdown.rs`,
`tests/e2e_markdown.rs` and `tests/markdown_cli.rs` cover GFM-style matching over
decoded parsed text, excluded nodes, malformed domains, long repeated invalid
prefixes, URL encoding, shared clones and toggling. Public composition cases
compare exact segments and measurements against equivalent explicit links across
widths, heights, themes and hyperlink modes. Process tests exercise the viewer's
default, printed-URL and terminal-hyperlink behavior. This Rust extension keeps
the original Python fixtures and default Markdown behavior unchanged.

The borrowed-table cases in `tests/e2e_table.rs` exercise Rust lifetimes and
composition: borrowed header/body/footer renderers, measurement without rendering,
non-Clone values, live data across table clones, nested panels, scoped themes,
width/height allocation, and retained owned Live use. These do not modify or
extend the Python fixture corpus.
Additional cases cover erased measured children, shared-child destruction,
exact styled equivalence with owned cells, and unsized Debug reports.

The inline configured-column regression in `src/renderables/progress/column.rs`
checks cells borrowing a reusable column-owned renderable across multiple tasks
and changing widths, retaining the child's styles and hyperlinks.

`markdown_table_measurement_accumulates_native_cell_bounds` compares intrinsic
widths with native Table geometry across available widths, quote gutters and
ragged rows. The hidden-row regression checks later wide content in a large
table, tabs, printed links and independent height limits. The Table unit
regression `accumulated_cell_widths_keep_native_table_decoration_budgets` covers
fixed widths, padding, grids and hidden edges. Measurement keeps per-column
bounds and one cell at a time; the parser's source storage is unchanged.

Markdown table tests exercise the active Console's box choice, widths measured
from offscreen cells, and the allotted height inside a blockquote. Markdown
link tests cover email autolinks, UTF-8 percent encoding and existing escapes in
clickable targets and printed destinations.

Markdown footnote regressions exercise the parser's Unicode case-folding rules,
including multi-scalar folds, distinct labels and retained definition bodies.
Prose-tab regressions verify literal spaces, exact allocated row widths, nested
gutters, headings, table measurement, and styles/links across expansions. They
also cover Console tab stops, the zero-to-eight fallback, natural-width rendering
and ordinary inline code without requiring Syntax. Python Rich 13.9.4 Text
rendering independently established the tab-stop expectations; fixture files
are unchanged.

Bounded Markdown regressions in `tests/e2e_markdown.rs` compare exact styled
rows with the prefix of full output across paragraph alignments, nested lists,
quotes, footnotes, all heading levels, themes, Unicode tabs and links. Oversized
visible/hidden tabs, hard breaks and decoded empty rows exercise bounded expansion.
An inline test verifies that prose layout stops before the final clipping
adapter. These establish the Rust viewport contract without regenerating
Python fixtures or claiming bounded parsing and table measurement.

Additional Markdown regressions cover maximum tab stops in scrolling prose,
all heading levels, nested gutters, table headers and body cells. Cases include
widths of one to four cells, explicit height limits, hidden table rows that affect
measurement, and retained styles and hyperlinks. The Python fixtures are unchanged.

Document-style E2E regressions cover inheritance through code fences, structural
markers, frames, and padding, with element/syntax overrides and local links.
They also check unchanged geometry, bounded Panel/Table composition, and recorded
HTML/SVG exports. These validate the expanded Rust document-style contract;
the default rendering and Python fixture corpus remain unchanged.

ThemeGuard regressions in `src/console.rs` exercise out-of-order destruction,
manual pop followed by replacement, inherited layers and replacement barriers,
cross-thread guard movement, normal nesting, and unwind cleanup. They verify
resolved and emitted styles while preserving Console-wide visibility. These are
Rust guard-ownership contracts, not Python thread-local-theme conformance.

Confirm output regressions in `tests/e2e_interactive.rs` check literal choice and
Enter-default hints with styled or literal labels, all three default modes, and
retry output. They exercise the Rust input/printing API without altering Python
fixture expectations.

The `prompt_output_failures` module in the same file checks write, partial-write
and flush failures across string, typed, password, choice and confirmation prompts.
Input remains unread after failed initial output, and validation-output failure
leaves the next response available. Recovery, capture and noninteractive defaults
are covered. Four `password_prompt_terminal` PTY scenarios supply no response and
verify terminal restoration after failed output, including caller-owned raw mode.
These are Rust I/O and terminal-lifecycle contracts; Python fixtures are unchanged.

The twelve tests in `tests/prompt_choices.rs` exercise inline choices on string
and typed prompts: Unicode case matching and canonical spellings, literal and
hidden hints, one typed parse per accepted candidate, minimal generic bounds,
exact selected defaults, custom validation, password whitespace and concealment,
empty candidates, and input/output failures without consuming the next response.
They establish the public Rust behavior without changing Python fixtures or
claiming complete Python prompt-output parity.

Status regressions in `tests/e2e_interactive.rs` check styled and literal
messages, links, semantic spinner themes, explicit styles, manual refresh,
stop/restart, concurrent updates and output failures. Spinner regressions in
`tests/progress_bar_viewport.rs` check deterministic elapsed-time frames,
intervals/speed, direct measured composition, viewport bounds and progress
completion markers. Named-spinner tests check all 73 Rich 13.9.4 animations and
928 frames against independently extracted upstream fingerprints, including
complete cycles and the instant before each frame boundary. Other regressions
cover sorted discovery, typed lookup errors, retained convenience constructors,
runtime-owned frame storage/output, Unicode measurement, Progress columns, and
Status updates across threads. These retain the existing Python fixture files.

The same Status suite covers owned/shared renderable content, widest-frame
multiline alignment, measured fitting Panels, active Console themes and
explicit child allocations. Table, Panel, SharedLayout and Progress children
exercise public composition; callback counters verify measurement does not
render. Further cases check reentrant rendering/measurement/destruction,
concurrent changes between content types, interactive Live refreshes, and
noninteractive retry after a failed writer or panicking renderer.

`pager_preserves_console_output_stream_in_pipelines` runs isolated subprocesses
with independently captured stdout and stderr. A successful test pager transforms
its input, proving that the external-child path ran; failed pagers must replay
the original raw and formatted documents on the same console stream. These are
Rust process-routing regressions, with no Python fixture changes.

Custom-writer regressions verify conservative capability defaults, explicit
force/color/no-color overrides, and file/stderr builder precedence. The public
Pager test checks raw and formatted sink content, recording, style/link policy,
filtered controls and nested capture. The real-PTY custom-output case verifies
that both default and forced-terminal custom writers retain their own output,
leave raw process streams untouched, and coexist with a standard Console's
capture. External child-status tests still launch actual pagers; the public
pipeline matrix includes successful early dismissal and consumed-input failure.
The Windows retained-writer test uses a real standard-stream Console and checks
physical writer restoration; native execution is still required independently.

`wrap_does_not_charge_skipped_whitespace_to_the_next_line` in `src/text.rs`
records six independently executed Python Rich 13.9.4 wrapping expectations.
The related public Text tests exercise expanded tabs, styled Unicode, hyperlinks,
blank lines and height bounds without changing the existing Python fixtures.

Progress regressions in `src/renderables/progress/column.rs` exercise frozen
snapshots, unlocked callbacks, styled fields, and shared column allocations;
`tests/e2e_live.rs` covers custom-column reconfiguration and final pipe output.
Other Progress tests cover clock behavior and concurrent updates.

`src/renderables/progress/text_column.rs` exercises declarative snapshot
formatting with exact large integer counts, fractional metrics, elapsed/remaining
seconds, flags, escaped braces, missing styled values, and malformed templates.
Composition cases retain literal task data, metadata, links, scoped themes,
component style overrides, and Unicode cell padding/cropping. Repeated and empty
fields, internal marker collisions, optional highlighters, multiple live task
updates, narrow widths, and final noninteractive output are also covered.
The `returned_template_text_*` cases reuse one prepared cell with different
themes, retaining nested template names beneath field base/spans, explicit
negative attributes, hyperlinks, Unicode precision/padding and missing values.
These tests specify the documented Rust format subset without claiming a
complete implementation of Python's format language.

Semantic-style regressions in `src/renderables/progress.rs` and `column.rs`
specify active and scoped Console themes, explicit empty style overrides,
standalone palettes, metadata retention, the custom `render_with_console` hook,
unlocked callbacks, and exact integer completion for task bars.

The public API cases in `tests/progress_bar_viewport.rs` cover standalone
viewport/numeric behavior and shared rows that retain complete counts or use a
percentage, tiny bar, or unknown-total spinner. They also check wide-format
stability, semantic styles, Unicode descriptions and links, narrow Panels,
maximum-size tab stops, exact styled CRLF/tab normalization across resizes, and
Console tab settings for finished messages. Completion regressions exercise
empty totals, changing denominators, mixed count/byte updates, builder ordering,
and exact integer completion near `u64::MAX`. The inline
`progress_labels_bound_tab_materialization_to_the_viewport` case checks the
intermediate label size using a moderate tab stop. These Rust regressions do not
alter Python fixture expectations.

`src/renderables/progress/tracking.rs` exercises consumed items, short transfers,
buffered/vectored I/O, seeks, errors, interruptions, task removal, counter overflow,
and concurrent accounting. Tracking counts consumed items or transferred bytes,
not processed items or durable writes. Unknown-total tasks created by `track`
finish at first exhaustion and the iterator stays fused; exhausting `track_task`
does not finalize a shared task. Unknown-total tasks used for I/O or attached
iteration require an explicit `finish_task`. The regressions
`unknown_iterator_becomes_fused_after_first_exhaustion`,
`exhausting_one_attached_iterator_does_not_finish_other_producers`, and
`unknown_reader_stays_open_after_eof_and_empty_buffers` distinguish these cases.
These tests specify the Rust task API and do not establish complete Python Rich
API/output parity.

Export regressions in `tests/e2e_export.rs` check literal template fields, escaped
HTML link attributes, terminal-cell SVG geometry, complete clip-path references,
custom identifiers, and invalid geometry options. They exercise the public Rust
export APIs; they do not change or regenerate any Python fixture expectations.

Pretty/Inspect limit regressions in `src/renderables/pretty.rs` specify the Rust
Debug presentation API: depth and entry elision, decoded string scalar counts,
escape preservation, unchanged custom output, measurement, and per-field Inspect
behavior. They are separate from Python output conformance.

The `owned_debug_values` public regressions in `tests/e2e_rendering.rs` compare
borrowed, owned and Arc-backed Pretty/Inspect values across compact/expanded
layouts, viewport limits, styles, links and presentation limits. They check
Pretty measurement, unchanged Inspect type names, lazy reads of mutable shared
data, unsized slices/trait objects, and non-Clone values retained by tables,
SharedLayout and Live. These specify Rust ownership and composition behavior;
the Python fixtures remain unchanged.

JSON measurement regressions in `tests/e2e_json_formatting.rs` cover exact
formatted-word and natural-line widths, Unicode and ASCII escaping, sorted key
punctuation, custom indentation, extreme tab stops, explicit-height independence,
and measured Panel/Group/Columns/Table composition with token styles and links.
The existing 512-level small-stack case also measures the document. These are
Rust composition regressions; the Python JSON fixtures remain unchanged.

Live failure-injection regressions in `tests/e2e_live.rs` exercise setup flush
errors, failed final writes, cursor/screen cleanup, retries, callback-created
children, and callback restarts. These test the Rust writer/lifecycle contracts
without changing the Python fixture corpus.

Explicit-writer regressions exercise all five Console `*_to` print APIs during
an active Live session. They verify destination content, ordinary hooks,
recording, capture/batch independence, writer errors, and cursor geometry on the
next physical redraw. Separate writers must not evaluate Live render factories.
These are Rust output-routing contracts, not additional Python fixtures.

Fallible Console regressions in `tests/e2e_text.rs`, `tests/e2e_rendering.rs`
and `tests/e2e_live.rs`
exercise the `try_print` family against failing writes and flushes, styled and
mixed output, casts, renderables, recording, capture, batch delivery and active
Live displays. Captured/buffered calls succeed until actual delivery is required.
These define Rust error-propagation behavior; Python fixture expectations stay
unchanged.

The `fallible_reports` regressions and
`fallible_error_reports_refresh_live_once_and_recover_without_replay` extend
that contract to Rust error reports and explicit tracebacks. They check original
I/O error payloads, short/partial writes, flush failures, borrowed source chains,
nested batches, styled trait objects, single child rendering, and one Live
refresh per diagnostic without replaying failed output.

Proxy failure cases also cover accepted-byte accounting on direct writes,
retrying an unaccepted buffer, immediate `write_all` failures, partial writes,
retained tails, empty writes, and interrupted flushes without duplicate output.
Scoped-capture cases check wrapped Unicode, styles, and links while bypassing
a failing physical sink. Inline pump tests retain the first error while
draining both streams, attempt both tails, and avoid redundant empty flushes.
A bounded stop test verifies terminal/writer restoration and restart after
a captured-output failure. These are Rust I/O contracts, not Python fixtures.

Live callback regressions also cover self-replacing static renderables, reentrant
destructors, deferred updates to active siblings, and inactive or factory-hidden
static content. They distinguish immediate refresh invalidation from deferred
snapshot replacement and use bounded waits to detect lock or retry regressions.

Additional Live regressions exercise concurrent startup failure, retry, callback
replacement, and propagation of stop errors. Synthetic stdio resources in the
inline Live tests verify writer restoration before a new root starts and release
of both lifecycle locks before joining a reentrant pump. They do not establish
real-PTY or cross-Console process-global redirection behavior.
Two further coordinated unit cases verify retained-driver refresh after an
obsolete startup fails and prevent worker publication during final retirement.

Nested lifecycle regressions in `tests/e2e_live.rs` check immediate start/stop
visibility and generation-specific rollback. Bounded callback cases hold real
application mutexes while starting or stopping displays, including replacement
creation and independent Consoles. Inline Live cases cover worker retention
after a replacement-render panic, zero-byte write failures, pre-write hook
panics, and post-write flush failures. Fake-terminal assertions check prior log
lines and erased rows as well as the newest text. These specify Rust lifecycle
and I/O behavior; they do not add Python fixtures or claim arbitrary cross-thread
callback deadlock prevention.

The `test_live_pipe_*` regressions in `tests/e2e_live.rs` check silent refreshes,
the latest final snapshot, source line endings, styled recording, nested handle
order, reentrant replacement, panic cleanup, and final sink errors. Their quiet
refresh/final-only expectations were independently checked against Python Rich
13.9.4. The Progress failure regression checks write and flush error propagation
without replay. An inline test also verifies that pipe output never publishes
a refresh worker or evaluates a frame factory before final stopping.

The separate `tests/live_stdio_terminal.rs` harness uses Python's standard-library
PTY support to execute ten isolated Unix scenarios with real stdout/stderr
descriptors. It reproduces overlapping capture and owner-first teardown hanging
before the lease fix, then checks `WouldBlock` before terminal changes, descriptor
ownership, mixed streams, nested lifetime, retry, setup rollback, initial unwind,
and callback stop/restart. Each checkpoint writes a complete marker in one call
to isolate ownership from arbitrary read-chunk framing. These cases do not claim
that immediate stop drains all bytes still queued in the underlying pipes.

An additional Linux PTY regression checks `/proc/self/fd` after each of 18
stdout-only, stderr-only, and combined capture cycles. Every stopped cycle must
return to the original descriptor count and restore both terminal streams. This
targets saved descriptor ownership independently of the reader shutdown policy.

Three further PTY scenarios reproduce arbitrary read-chunk framing, cross-stream
Unicode corruption, and invalid UTF-8 blocking later output. They coordinate
short writes and redraw checkpoints to check complete lines, CRLF normalization,
Console color policy, and independent split scalars without relying on sleeps.
Inline Live tests exercise the same pump with tagged chunks and check independent
ANSI styles, malformed input recovery, and flushing only received partial tails.
These are Rust capture regressions, not new Python fixtures or proof that stop
drains unread pipes.

The ANSI and LiveWriter fragment regressions exercise every interior byte split
of representative Unicode characters, SGR commands, OSC8 open/close sequences
with BEL and ST terminators, and character-set designators. Flush must defer
incomplete source without altering prior styles or links; complete-line behavior
remains unchanged. Separate tests check failed underlying flushes and explicit
EOF recovery via `LiveWriter::finish`, including both capture-pump tails. These
tests reproduce lost Unicode and leaked ANSI fragments without changing the
Python fixture corpus or claiming complete terminal-emulation parity.

A further real-PTY scenario stops Live inside its redirected-output callback,
pauses that callback, and verifies that another Console receives `WouldBlock`
without terminal side effects. The old line and partial tail must appear before
the next capture starts successfully. An inline pump regression starts with
mixed-stream messages already queued, keeps a reader sender open across an empty
queue, then supplies its delayed final chunk and closes the sender. It checks
complete output after true reader completion instead of assuming an empty queue
means EOF. These cases establish lease retention through actual pump exit.

Two Unix PTY shutdown scenarios retain duplicated or inherited pipe writers
through stop and a subsequent capture. Each checks all 512 numbered lines from
each stream, both incomplete Unicode tails, restored terminal descriptors, and
closed readers (`BrokenPipe` for later writes). A Linux PTY case also checks
exact descriptor counts after failed initial rendering for all three stream
combinations.

Five additional Unix PTY scenarios cover duplicated stdout/stderr writers,
combined capture, a child retaining inherited streams, and a paused pump with
1,024 complete pending lines plus independent Unicode tails. Stop must restore
the terminal and admit a later capture while the retained writers are still
alive. Linux checks that worker thread counts also return to their baseline.
The original retained-writer implementation hangs at the stop checkpoint; the
harness bounds that failure. Inline reader tests independently cover data still
in the kernel at shutdown, quiet retained cancellation handles, and a continuing
producer. The guarantee is a finite Unix snapshot after stdio restoration;
non-Unix blocking readers and arbitrary blocked user callbacks remain outside it.

Live unwind regressions preserve the original final-render or hook panic while
checking terminal cleanup, preceding log rows, and callback-created sessions.
A bounded subprocess verifies that dropping during an existing unwind skips
final user rendering instead of causing a second panic. These cases require
panic unwinding; they do not change the aborting release profile.

The panic-hook subprocess cases in `tests/e2e_rendering.rs` validate the Rust
runtime integration independently of Python exception fixtures. They retain
literal/owned/opaque payloads and source locations, check ANSI/NO_COLOR, explicit
restoration and a newer hook surviving handler destruction, and render an owned
report after its panic payload expires. Concurrent panics remain complete. A
closed pipe verifies exactly one fallback through two installed Rich hooks.

Measured Align regressions in `src/renderables/align.rs` exercise expanding
panels and Syntax, nested borrowed Padding/Group/Panel compositions, active
console options, and one render per draw. They also check empty/blank content
and zero/extreme dimensions. These Rust API cases extend the existing alignment
fixtures without changing any Python expectations.

Default-palette Syntax regressions in `tests/e2e_syntax.rs` use independently
checked Python Rich 13.9.4/Pygments 2.21.0 token styles for quoted operators,
plain-text fallback, comments, declarations, interpolation, escapes, and nested
Markdown-source emphasis. Additional cases preserve custom RGB themes, excerpts,
source links, wrapping, and Markdown code. These scope-based tests supplement
the unchanged exact Syntax/Markdown fixtures without claiming that every Syntect
grammar classifies tokens identically to Pygments.

Seven `default_rust_` public Syntax regressions check entire token colors for
radix/fraction/exponent literals and suffixes, using independently checked
Pygments 2.21.0 Rust colors. Rust token boundaries govern range/member access and
arbitrary macro suffixes. Further cases cover raw/Unicode identifiers, declaration
names across comments and exact Rust whitespace, primitive/weak-keyword name
contexts, malformed-source fidelity, strings/comments, Markdown inline/fenced
code, and linked wrapped excerpts. Existing Python fixture expectations and the
compatibility palette remain unchanged; exhaustive lexer parity is not claimed.

The `test_md_custom_registries_*` and `test_md_custom_themes_*` public regressions
exercise custom syntect assets through block and inline Markdown. They check
token colors, theme precedence and fallback, nested/table reflow, emphasis,
hyperlinks and literal unknown-language source. Existing Python fixtures remain
unchanged; these tests specify the Rust registry composition API.

Supplementary-grammar regressions in `tests/e2e_syntax.rs` check explicit TOML,
TypeScript and embedded TSX styles, source fidelity, aliases, filename/extension
and shebang detection, and original/custom registry precedence. Excerpt cases
retain multiline state, source links and bounded row styles across default, RGB
and ANSI themes. An inline Syntax regression checks that supplementary-only
extensions with duplicate grammar names keep their owning registry. Two Markdown
cases exercise nested fences and linked inline table code, plus custom registry
isolation. These specify Rust grammar coverage without changing Python fixtures.

Four further Syntax E2E regressions check custom Rust grammar selection and
source-range styling in clipped highlights. They assert independent custom
scope colors, exact visible span bounds, Unicode/tab coordinates, hyperlink and
style precedence, and bounded wrapped rows. Missing source endpoints remain
invalid even when highlighting adds a final newline. These tests specify Rust
registry and composition behavior; no Python fixtures were regenerated.

Padded Syntax regressions in `tests/e2e_syntax.rs` reserve padding and gutters
before wrapping, then reconstruct styled Unicode source across panel resizes.
Exact output cases cover automatic/fixed columns, line numbering, height limits,
narrow interiors, and disabled wrapping. These source-preservation checks follow
the documented Markdown correction without changing existing Python fixtures.

The fixture corpus and its expected ANSI output remain unchanged by these
rendering-composition additions.

`tests/layout_shared.rs` checks the Rust shared-dashboard API through Live and
alternate-screen pane updates. It covers exact resized output, retained styles
and hyperlinks, independent snapshots, concurrent named mutations, and reentrant
renderers/destructors. These ownership and concurrency checks supplement the
Python fixtures without changing their expected output.

`tests/console_dimensions.rs` checks shared runtime dimensions, coherent pair
snapshots, automatic reset, zero overrides, Live reflow and callback resizing.
Prepared region updates reject intervening changes even when the original size
is restored. These Rust ownership/concurrency cases leave Python fixtures intact.

The `preferred_column_width_*` inline Columns tests include independently
captured Python Rich 13.9.4 output at three widths. Additional cases exercise
responsive unmeasured children, spacing, fitting measurement, Unicode links,
ordering and narrow/extreme allocations. Existing fixtures remain unchanged.

`table_natural_measurements_match_python_rich_reference` in
`src/renderables/table.rs` records independent Rich 13.9.4 natural, expanded,
minimum-width, and explicit-width measurements. Additional tests cover fitting
panels, Columns reflow, capped unknown children, and oversized padding.
Table height regressions compare exact styled physical-line prefixes and verify
that fully offscreen cell renderers are skipped across Layout resizes. They cover
Unicode, hyperlinks, vertical alignment, zero dimensions, and extreme padding
and leading. These specify the Rust bounded-rendering contract; Python's direct
Table hook clears height and delegates cropping to its enclosing Console/Layout.
Table style regressions record independently executed Python Rich 13.9.4
expectations for column/stripe/explicit-row/cell precedence, negative attributes,
text spans, filler, header/footer role isolation, and whitespace-divider
backgrounds with explicit border overrides. They leave existing fixtures intact.
The `table_semantic_styles_*` regressions in `tests/e2e_table.rs` check active and
scoped Console themes, explicit empty styles, role precedence, hyperlink retention,
and nested/clamped rendering. They specify the theme integration without
regenerating Python references or changing standalone Table output.
`logger_columns_match_python_rich_13_9_4` in `src/logging.rs` records independent
log-grid output at widths 28, 32, and 40. Logger tests also exercise themes,
highlighters, links, capture/hooks, and narrow console behavior. These behavioral
cases supplement the existing fixture corpus; they do not redefine its output.

Typed tracing-error regressions in `tests/logging_test.rs` exercise real source
chains, multiple named errors, literal messages, cycles, and disabled/filtered
events. An inline logger test checks that hooks receive the message and reports
together. These specify the Rust error API without changing Python fixtures.

The `rich_log` regressions in the same public suite exercise actual structured
`log` macros, scalar and Debug fields, literal markup-looking keys/values,
duplicate keys, empty messages, and one source visit/format/highlighter pass.
Custom formatting reenters Console output without deadlock; failing sources
retain already obtained data. Typed `:err` tests cover real causes, multiple
errors, cycles, filtering and disabled traversal. A Live hook receives the
complete record and its reports in one transaction. Existing no-field output
and Python logging expectations remain unchanged.

Fixtures are stored in `tests/conformance/fixtures/python_rich.json` with this structure:

```json
{
  "rich_version": "<python rich version or legacy snapshot>",
  "generated_at": "<ISO-8601>",
  "defaults": {
    "width": 40,
    "color_system": "truecolor",
    "force_terminal": true
  },
  "cases": [
    {
      "id": "table/basic",
      "kind": "table",
      "compare_ansi": true,
      "render_options": {
        "width": 40,
        "color_system": "truecolor",
        "force_terminal": true
      },
      "env": {
        "NO_COLOR": null,
        "FORCE_COLOR": "1",
        "TERM": "xterm-256color",
        "COLORTERM": null
      },
      "theme": {
        "styles": { "warning": "bold red" },
        "inherit": true
      },
      "input": {
        "columns": ["Name", "Age"],
        "rows": [["Alice", "30"], ["Bob", "25"]],
        "show_header": true,
        "show_lines": false,
        "title": null,
        "caption": null,
        "column_justifies": ["left", "right"]
      },
      "expected": {
        "plain": "...",
        "ansi": "..."
      },
      "notes": "optional"
    }
  ]
}
```

### Environment Overrides

Cases may specify an `env` object with per-case environment overrides. Values are:

- string: set the environment variable to that string
- null: remove the variable for the duration of the case

The conformance runner clears the standard Rich-related variables (`NO_COLOR`,
`FORCE_COLOR`, `TERM`, `COLORTERM`) before applying per-case overrides to avoid
leaking host environment into fixtures.

### Theme Overrides

Cases may specify a `theme` object to initialize the console theme:

- `styles`: mapping of style name → style definition (e.g. `"bold red"`)
- `inherit`: if true, inherit Python Rich default styles and overlay `styles`

### Normalization Rules

To ensure deterministic comparisons:

- Normalize line endings to `\n` in both Python and Rust outputs.
- Do **not** strip trailing spaces (tables and panels rely on them).
- Preserve ANSI sequences as emitted; only normalize line endings.
- Strip OSC 8 hyperlink IDs (`id=...`) to keep fixtures deterministic.
- `compare_ansi: false` skips ANSI comparison for cases where styling sources differ
  (e.g., syntax highlighting between Pygments and syntect).
- `color_system: "auto"` in `render_options` will use terminal detection rather than
  forcing a specific color system.

### Documented Upstream Correction

`markdown/fenced_code_wrap` is the only case with a `rust_correction` object.
Python Rich 13.9.4 wraps the code before reserving horizontal padding, then crops
both semicolons from the source in the 20-cell viewport. The original `expected`
plain and ANSI output remains intact as evidence of this upstream behavior.

The Rust renderer reserves the 18-cell code column before wrapping. Its exact
plain and ANSI expectations are generated independently with Python Rich
`Syntax(code, "rust", theme="monokai", code_width=18, word_wrap=True, padding=1)`.
The generator produces both references from the same source. The Rust harness
allows this correction only for the named case, requires a reason, requires ANSI
comparison, and compares the corrected output exactly. The other 50 cases use
their original expectations without changes.

This exception admits the complete source with both semicolons and rejects the
previous cropped output. It does not add normalization, skip a comparison, or
claim Markdown output parity for this upstream bug. Separate E2E regressions
reconstruct wrapped source across narrow widths and cover whitespace, tabs,
Unicode, nested containers, and the Markdown-only build.

## Generating Fixtures

Fixtures are produced by the Python reference runner:

```bash
python tests/conformance/python_reference/generate_fixtures.py
```

The script prefers the bundled `legacy_rich/` snapshot if present; otherwise it falls back to an installed `rich` package. The fixture file records the detected Rich version.

## Running Conformance Tests

```bash
cargo test --test conformance_python --features conformance_test
```

To include feature-flagged renderables:

```bash
cargo test --test conformance_python --features "conformance_test,syntax,markdown,json"
```

## CI Integration

- CI runs fixture-based conformance via:
  `cargo test --test conformance_python --features "conformance_test,syntax,markdown,json"`
- Regenerate fixtures only when behavior changes, and commit the updated JSON.

This test loads fixtures and compares rich_rust output to Python Rich output for each case.

## Update Checklist

When parity changes:

1. Update fixture cases in `generate_fixtures.py`.
2. Re-run the generator.
3. Run `cargo test --test conformance_python`.
4. Update `FEATURE_PARITY.md`, `RICH_SPEC.md`, and README if needed.

## Export Fixtures (HTML/SVG)

HTML/SVG export output is intended to match Python Rich's export templates (including optional
window chrome). For a small, human-readable reference sample, see:

- `tests/conformance/fixtures/python_rich_export.md`

The manual sample is retained unchanged, including its incomplete final-row SVG
clip definitions. The public `export_fidelity` tests in `tests/e2e_export.rs`
independently check complete clip coverage and terminal-cell geometry, which
intentionally correct that upstream behavior and scalar-count text lengths.
They also verify that inserted text, titles, and URLs cannot be reinterpreted as
template placeholders, and that HTML links retain properly escaped attributes.
Additional export regressions cover valid shared SVG identifiers, zero-width
clipping, and invalid font-ratio fallback without altering the Python sample.
