//! ANSI decoding utilities (Python Rich `rich.ansi` parity).
//!
//! Python Rich supports decoding terminal output containing ANSI escape sequences into
//! structured [`Text`] with styles. This module implements the subset required for
//! parity with Rich 13.9.4:
//! - SGR (`ESC[...m`) for attributes and colors
//! - OSC 8 hyperlinks to set/clear links (ST or BEL termination)
//! - Streaming removal of non-text OSC commands, including titles, images and clipboards
//! - Opaque 7-bit DCS, SOS, PM and APC strings (graphics and device messages)
//!
//! The implementation is intentionally lenient: invalid / incomplete sequences are ignored.

use std::borrow::Cow;

use crate::color::Color;
use crate::style::{Attributes, Style};
use crate::text::Text;

/// Decode arbitrarily fragmented bytes from a terminal or subprocess into styled lines.
///
/// Each LF (including CRLF) emits one [`Text`] with its separator removed. Other
/// carriage returns select the most recent progress update on the same line.
/// Styles and hyperlinks from overwritten updates still apply to later text,
/// including subsequent lines. A trailing CR retains the current update.
/// Give stdout and stderr their own decoder when reading independent streams.
///
/// [`Self::push`] calls the consumer as each line completes, retaining at most
/// one unfinished line. Image, clipboard and other opaque control payloads are
/// discarded as they arrive. A long visible line still needs space for its text.
///
/// ```
/// use rich_rust::ansi::AnsiStreamDecoder;
///
/// let mut decoder = AnsiStreamDecoder::new();
/// let mut lines = Vec::new();
/// decoder.push(b"\x1b[3", |line| lines.push(line));
/// decoder.push(b"1merror\x1b[0m\r\ndone", |line| lines.push(line));
/// lines.extend(decoder.finish());
/// assert_eq!(lines[0].plain(), "error");
/// assert_eq!(lines[1].plain(), "done");
/// ```
#[derive(Clone, Debug, Default)]
pub struct AnsiStreamDecoder {
    buffer: Vec<u8>,
    decoder: AnsiDecoder,
    control_strings: ControlStringFilter,
}

impl AnsiStreamDecoder {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Consume a chunk and emit each completed line, including empty lines, in order.
    /// UTF-8 code points and ANSI sequences may cross any number of chunk boundaries.
    pub fn push(&mut self, bytes: &[u8], mut emit: impl FnMut(Text)) {
        for part in bytes.split_inclusive(|&byte| byte == b'\n') {
            self.control_strings.extend(part, &mut self.buffer);
            if let Some(line) = self.buffer.strip_suffix(b"\n") {
                let text = self.decoder.decode_progress_line(&stream_line(line));
                self.buffer.clear();
                emit(text);
            }
        }
    }

    /// Take an unterminated line if its trailing character and escape sequence
    /// are complete. An incomplete tail remains pending, including its visible prefix.
    #[must_use]
    pub fn flush(&mut self) -> Option<Text> {
        if self.buffer.is_empty()
            || self.control_strings.pending()
            || incomplete_utf8_tail(&self.buffer)
        {
            return None;
        }
        let text = self
            .decoder
            .decode_line_if_complete(&stream_line(&self.buffer))?;
        self.buffer.clear();
        Some(text)
    }

    /// Resolve end of input and take the last line once. Malformed UTF-8 becomes
    /// U+FFFD and incomplete terminal commands are discarded. A stream ending
    /// with LF has already emitted its last line. Subsequent input keeps the
    /// current style, as it does after a flush.
    #[must_use]
    pub fn finish(&mut self) -> Option<Text> {
        self.control_strings.finish(&mut self.buffer);
        if self.buffer.is_empty() {
            return None;
        }
        let text = self
            .decoder
            .decode_progress_line(&stream_line(&self.buffer));
        self.buffer.clear();
        Some(text)
    }

    pub(crate) fn has_buffered_line(&self) -> bool {
        !self.buffer.is_empty()
    }
}

fn stream_line(line: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line))
}

fn incomplete_utf8_tail(bytes: &[u8]) -> bool {
    // A truncated UTF-8 sequence has at most three bytes. A continuation
    // byte from an earlier complete character is skipped just like any other
    // known invalid prefix in this suffix.
    let mut bytes = &bytes[bytes.len().saturating_sub(3)..];
    loop {
        match std::str::from_utf8(bytes) {
            Ok(_) => return false,
            Err(error) => {
                let Some(invalid_length) = error.error_len() else {
                    return true;
                };
                bytes = &bytes[error.valid_up_to() + invalid_length..];
            }
        }
    }
}

/// Filter non-text terminal protocols before interpreting line separators, UTF-8,
/// or ANSI styles. The stream may receive either end of a string across writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ControlStringFilter {
    #[default]
    Text,
    Escape,
    OscCommand,
    OscEight,
    Payload {
        osc: bool,
    },
    PayloadEscape {
        osc: bool,
    },
}

impl ControlStringFilter {
    fn pending(self) -> bool {
        self != Self::Text
    }

    fn extend(&mut self, mut bytes: &[u8], output: &mut Vec<u8>) {
        while let Some(&byte) = bytes.first() {
            match *self {
                Self::Text => {
                    let Some(index) = bytes.iter().position(|&b| b == 0x1b) else {
                        output.extend_from_slice(bytes);
                        return;
                    };
                    output.extend_from_slice(&bytes[..index]);
                    bytes = &bytes[index + 1..];
                    *self = Self::Escape;
                }
                Self::Escape if matches!(byte, b'P' | b'X' | b'^' | b'_') => {
                    Self::separate_fragments(output);
                    bytes = &bytes[1..];
                    *self = Self::Payload { osc: false };
                }
                Self::Escape if byte == b']' => {
                    bytes = &bytes[1..];
                    *self = Self::OscCommand;
                }
                Self::Escape => {
                    output.push(0x1b);
                    *self = Self::Text;
                }
                Self::OscCommand if byte == b'8' => {
                    bytes = &bytes[1..];
                    *self = Self::OscEight;
                }
                Self::OscEight if byte == b';' => {
                    // OSC 8 is the one OSC whose payload is needed by Text.
                    output.extend_from_slice(b"\x1b]8;");
                    bytes = &bytes[1..];
                    *self = Self::Text;
                }
                Self::OscCommand | Self::OscEight => {
                    Self::separate_fragments(output);
                    *self = Self::Payload { osc: true };
                }
                Self::Payload { osc } => {
                    let Some(index) = bytes
                        .iter()
                        .position(|&b| matches!(b, 0x1b | 0x18 | 0x1a) || (osc && b == 0x07))
                    else {
                        return;
                    };
                    // ST ends a string. CAN and SUB cancel it.
                    *self = if bytes[index] == 0x1b {
                        Self::PayloadEscape { osc }
                    } else {
                        Self::Text
                    };
                    bytes = &bytes[index + 1..];
                }
                Self::PayloadEscape { osc } => {
                    if osc && !matches!(byte, b'\\' | 0x07 | 0x18 | 0x1a) {
                        // As in scan_escape, a new ESC aborts a damaged OSC.
                        // Reprocess this byte as the start of its next command.
                        *self = Self::Escape;
                        continue;
                    }
                    // A quoted ESC pair in a multiplexer payload is data.
                    *self = if matches!(byte, b'\\' | 0x18 | 0x1a) || osc {
                        Self::Text
                    } else {
                        Self::Payload { osc }
                    };
                    bytes = &bytes[1..];
                }
            }
        }
    }

    fn separate_fragments(output: &mut Vec<u8>) {
        // Dropping a payload outright could join a damaged CSI prefix to
        // following text and synthesize a color or link. ESC = is ignored.
        if !output.is_empty() && !output.ends_with(b"\n") && !output.ends_with(b"\x1b=") {
            output.extend_from_slice(b"\x1b=");
        }
    }

    fn finish(&mut self, output: &mut Vec<u8>) {
        if *self == Self::Escape {
            output.push(0x1b);
        }
        *self = Self::Text;
    }

    fn strip<'a>(&mut self, input: &'a str) -> (Cow<'a, str>, bool) {
        if !self.pending()
            && !input.match_indices('\x1b').any(|(i, _)| {
                let tail = &input.as_bytes()[i + 1..];
                matches!(tail.first(), Some(b'P' | b'X' | b'^' | b'_'))
                    || (tail.starts_with(b"]") && !tail.starts_with(b"]8;"))
            })
        {
            return (Cow::Borrowed(input), true);
        }
        let mut visible = Vec::new();
        self.extend(input.as_bytes(), &mut visible);
        let complete = !self.pending();
        if *self == Self::Escape {
            // A bare ESC at a line boundary follows the normal malformed-ANSI
            // rules. Only an established opaque string continues into later lines.
            self.finish(&mut visible);
        }
        // The only cuts are made at ASCII escape and terminator boundaries.
        (
            Cow::Owned(String::from_utf8(visible).expect("UTF-8 outside control strings")),
            complete,
        )
    }
}

/// Stateful ANSI decoder. Styles, hyperlinks and opaque terminal strings
/// continue across successive `decode` and `decode_line` calls.
#[derive(Debug, Clone)]
pub struct AnsiDecoder {
    style: Style,
    control_strings: ControlStringFilter,
}

impl Default for AnsiDecoder {
    fn default() -> Self {
        Self {
            style: Style::null(),
            control_strings: ControlStringFilter::default(),
        }
    }
}

impl AnsiDecoder {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Decode a string containing ANSI escapes into a list of [`Text`] lines.
    ///
    /// Mirrors Python Rich's `AnsiDecoder.decode`, which splits with `splitlines()`.
    #[must_use]
    pub fn decode(&mut self, terminal_text: &str) -> Vec<Text> {
        // Python str.splitlines() recognizes standalone CR and Unicode line
        // boundaries. Treat CRLF as one separator and omit the final empty line.
        let (terminal_text, _) = self.control_strings.strip(terminal_text);
        let mut lines = Vec::new();
        let mut start = 0;
        for (end, sep) in terminal_text.match_indices([
            '\r', '\n', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}',
            '\u{2029}',
        ]) {
            if end < start {
                continue;
            }
            lines.push(self.decode_visible_line(&terminal_text[start..end]));
            start = end + sep.len();
            if sep == "\r" && terminal_text[start..].starts_with('\n') {
                start += 1;
            }
        }
        if start < terminal_text.len() {
            lines.push(self.decode_visible_line(&terminal_text[start..]));
        }
        lines
    }

    /// Decode a single line containing ANSI escapes into [`Text`].
    ///
    /// Mirrors Python Rich's `AnsiDecoder.decode_line` behavior:
    /// - Drops everything before the last `\r` (carriage return), if present.
    /// - Applies escape sequences to update the current style state.
    /// - Appends plain text spans with the current style (or unstyled when style is null).
    #[must_use]
    pub fn decode_line(&mut self, line: &str) -> Text {
        let (visible, _) = self.control_strings.strip(line);
        self.decode_visible_line(&visible)
    }

    fn decode_visible_line(&mut self, line: &str) -> Text {
        let line = match line.rsplit_once('\r') {
            Some((_, after)) => after,
            None => line,
        };

        let mut text = Text::new("");
        // Python's decoder uses `Style.null()` as the "no style" baseline.
        text.set_style(Style::null());

        self.decode_fragment(line, Some(&mut text));
        text
    }

    // A progress update replaces text, not the terminal's current SGR or OSC 8
    // state. Consume overwritten fragments without allocating their Text spans.
    // Keep decode_line's Python-compatible prefix-dropping behavior separate.
    fn decode_progress_line(&mut self, line: &str) -> Text {
        let line = if let Some((prefix, visible)) = line.rsplit_once('\r') {
            for overwritten in prefix.split('\r') {
                self.decode_fragment(overwritten, None);
            }
            visible
        } else {
            line
        };
        self.decode_visible_line(line)
    }

    fn decode_fragment(&mut self, line: &str, mut text: Option<&mut Text>) {
        let mut rest = line;
        while let Some((plain, after_esc)) = rest.split_once('\x1b') {
            if let Some(text) = text.as_deref_mut() {
                self.append_plain(text, plain);
            }
            rest = match scan_escape(after_esc) {
                EscapeSequence::Sgr(params, tail) => {
                    self.apply_sgr(params);
                    tail
                }
                EscapeSequence::Osc(content, tail) => {
                    self.apply_osc(content);
                    tail
                }
                EscapeSequence::Ignored(tail) => tail,
                EscapeSequence::Incomplete => "",
            };
        }
        if let Some(text) = text {
            self.append_plain(text, rest);
        }
    }

    /// Decode a buffered line only when its final escape sequence is complete.
    /// An incomplete line leaves all style and hyperlink state untouched.
    fn decode_line_if_complete(&mut self, line: &str) -> Option<Text> {
        let mut control_strings = self.control_strings;
        let (visible, complete) = control_strings.strip(line);
        if !complete {
            return None;
        }
        let line = visible.as_ref();
        let mut rest = line.rsplit_once('\r').map_or(line, |(_, after)| after);
        while let Some((_, after_esc)) = rest.split_once('\x1b') {
            rest = match scan_escape(after_esc) {
                EscapeSequence::Sgr(_, tail)
                | EscapeSequence::Osc(_, tail)
                | EscapeSequence::Ignored(tail) => tail,
                EscapeSequence::Incomplete => return None,
            };
        }
        self.control_strings = control_strings;
        Some(self.decode_progress_line(line))
    }

    fn append_plain(&self, text: &mut Text, plain: &str) {
        if plain.is_empty() {
            return;
        }
        if self.style.is_null() {
            text.append(plain);
        } else {
            text.append_styled(plain, self.style.clone());
        }
    }

    fn apply_osc(&mut self, content: &str) {
        // OSC 8 hyperlink support: "8;<params>;<url>" where url may be empty to clear.
        let Some(rest) = content.strip_prefix("8;") else {
            return;
        };
        let Some((_params, link)) = rest.split_once(';') else {
            return;
        };

        if link.is_empty() {
            self.style.link = None;
            self.style.link_id = None;
            self.normalize_style_nullness();
        } else {
            // Python ignores params; we do as well.
            self.style = self.style.clone().link(link.to_string());
        }
    }

    fn apply_sgr(&mut self, params: &str) {
        // Private CSI functions and sequences with intermediate bytes may also
        // end in 'm'. None of their parameters are SGR attributes.
        if !params
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b';' | b':'))
        {
            return;
        }
        let mut fields = params.split(';').peekable();
        while let Some(field) = fields.next() {
            if let Some((channel, subparams)) = field.split_once(':') {
                if matches!(channel, "38" | "48")
                    && let Some(color) = colon_color(subparams)
                {
                    self.set_extended_color(channel == "38", color);
                }
                continue;
            }
            let Some(code) = sgr_number(field) else {
                continue;
            };
            match code {
                0 => self.style = Style::null(),
                1 => {
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_attr(Attributes::BOLD));
                }
                2 => {
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_attr(Attributes::DIM));
                }
                3 => {
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_attr(Attributes::ITALIC));
                }
                4 => {
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_attr(Attributes::UNDERLINE));
                }
                5 => {
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_attr(Attributes::BLINK));
                }
                6 => {
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_attr(Attributes::BLINK2));
                }
                7 => {
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_attr(Attributes::REVERSE));
                }
                8 => {
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_attr(Attributes::CONCEAL));
                }
                9 => {
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_attr(Attributes::STRIKE));
                }
                21 => {
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_attr(Attributes::UNDERLINE2));
                }
                22 => {
                    self.style = self
                        .style
                        .clone()
                        .not(Attributes::DIM)
                        .not(Attributes::BOLD);
                }
                23 => self.style = self.style.clone().not(Attributes::ITALIC),
                24 => {
                    self.style = self
                        .style
                        .clone()
                        .not(Attributes::UNDERLINE)
                        .not(Attributes::UNDERLINE2);
                }
                25 => self.style = self.style.clone().not(Attributes::BLINK),
                26 => self.style = self.style.clone().not(Attributes::BLINK2),
                27 => self.style = self.style.clone().not(Attributes::REVERSE),
                28 => self.style = self.style.clone().not(Attributes::CONCEAL),
                29 => self.style = self.style.clone().not(Attributes::STRIKE),
                30..=37 => {
                    let n = code - 30;
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_fg(Color::from_ansi(n)));
                }
                39 => {
                    self.style = self.style.clone().combine(&style_with_fg(Color::default()));
                }
                40..=47 => {
                    let n = code - 40;
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_bg(Color::from_ansi(n)));
                }
                49 => {
                    self.style = self.style.clone().combine(&style_with_bg(Color::default()));
                }
                51 => {
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_attr(Attributes::FRAME));
                }
                52 => {
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_attr(Attributes::ENCIRCLE));
                }
                53 => {
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_attr(Attributes::OVERLINE));
                }
                54 => {
                    self.style = self
                        .style
                        .clone()
                        .not(Attributes::FRAME)
                        .not(Attributes::ENCIRCLE);
                }
                55 => self.style = self.style.clone().not(Attributes::OVERLINE),
                90..=97 => {
                    let n = code - 90 + 8;
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_fg(Color::from_ansi(n)));
                }
                100..=107 => {
                    let n = code - 100 + 8;
                    self.style = self
                        .style
                        .clone()
                        .combine(&style_with_bg(Color::from_ansi(n)));
                }
                38 | 48 => {
                    // A colon group starts a distinct attribute, even when a
                    // preceding semicolon color was truncated.
                    let mut next = || fields.next_if(|s| !s.contains(':')).and_then(sgr_number);
                    let color = match next() {
                        Some(5) => next().map(Color::from_ansi),
                        Some(2) => match (next(), next(), next()) {
                            (Some(r), Some(g), Some(b)) => Some(Color::from_rgb(r, g, b)),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(color) = color {
                        self.set_extended_color(code == 38, color);
                    }
                }
                _ => {}
            }
        }
    }

    fn set_extended_color(&mut self, foreground: bool, color: Color) {
        let overlay = if foreground {
            style_with_fg(color)
        } else {
            style_with_bg(color)
        };
        self.style = self.style.clone().combine(&overlay);
    }

    fn normalize_style_nullness(&mut self) {
        if self.style.attributes.is_empty()
            && self.style.set_attributes.is_empty()
            && self.style.color.is_none()
            && self.style.bgcolor.is_none()
            && self.style.link.is_none()
            && self.style.link_id.is_none()
            && self.style.meta.is_none()
        {
            self.style = Style::null();
        }
    }
}

fn sgr_number(field: &str) -> Option<u8> {
    if field.is_empty() {
        Some(0)
    } else {
        field.parse::<u16>().ok().map(|value| value.min(255) as u8)
    }
}

/// Parse a single colon-delimited color attribute. Accept RGB with an
/// omitted, empty, or zero color-space identifier and indexed palette colors.
fn colon_color(params: &str) -> Option<Color> {
    let mut fields = params.split(':');
    match fields.next()? {
        "5" => {
            let index = fields.next()?.parse().ok()?;
            fields.next().is_none().then(|| Color::from_ansi(index))
        }
        "2" => {
            let first = fields.next()?;
            let second = fields.next()?;
            let third = fields.next()?;
            let (r, g, b) = match fields.next() {
                None => (first, second, third),
                Some(last) if matches!(first, "" | "0") && fields.next().is_none() => {
                    (second, third, last)
                }
                _ => return None,
            };
            Some(Color::from_rgb(
                r.parse().ok()?,
                g.parse().ok()?,
                b.parse().ok()?,
            ))
        }
        _ => None,
    }
}

enum EscapeSequence<'a> {
    Sgr(&'a str, &'a str),
    Osc(&'a str, &'a str),
    Ignored(&'a str),
    Incomplete,
}

/// Read the bytes following ESC without changing decoder state. Complete-input
/// decoding discards an incomplete sequence; streaming callers can retain it.
fn scan_escape(after_esc: &str) -> EscapeSequence<'_> {
    match after_esc.as_bytes().first() {
        Some(b'[') => {
            let csi = &after_esc[1..];
            // Parameters and intermediates are ASCII. A malformed CSI must
            // recover at Unicode or another ESC without swallowing either.
            let end = csi
                .bytes()
                .position(|byte| !(0x20..=0x3f).contains(&byte))
                .unwrap_or(csi.len());
            match csi.as_bytes().get(end) {
                Some(b'm') => EscapeSequence::Sgr(&csi[..end], &csi[end + 1..]),
                Some(0x40..=0x7e) => EscapeSequence::Ignored(&csi[end + 1..]),
                Some(_) => EscapeSequence::Ignored(&csi[end..]),
                None => EscapeSequence::Incomplete,
            }
        }
        Some(b']') => {
            let osc = &after_esc[1..];
            let Some(end) = osc.find(['\x07', '\x1b']) else {
                return EscapeSequence::Incomplete;
            };
            let tail = &osc[end..];
            if let Some(after) = tail
                .strip_prefix('\x07')
                .or_else(|| tail.strip_prefix("\x1b\\"))
            {
                EscapeSequence::Osc(&osc[..end], after)
            } else {
                // A new escape aborts a malformed OSC. A lone trailing ESC
                // remains incomplete until its possible ST terminator arrives.
                EscapeSequence::Ignored(tail)
            }
        }
        Some(0x20..=0x2f) => {
            let end = after_esc
                .bytes()
                .take_while(|byte| (0x20..=0x2f).contains(byte))
                .count();
            match after_esc.as_bytes().get(end) {
                Some(0x30..=0x7e) => EscapeSequence::Ignored(&after_esc[end + 1..]),
                Some(_) => EscapeSequence::Ignored(&after_esc[end..]),
                None => EscapeSequence::Incomplete,
            }
        }
        Some(0x30..=0x7e) => EscapeSequence::Ignored(&after_esc[1..]),
        Some(_) => EscapeSequence::Ignored(after_esc),
        None => EscapeSequence::Incomplete,
    }
}

fn style_with_attr(attr: Attributes) -> Style {
    let mut style = Style::new();
    style.attributes.insert(attr);
    style.set_attributes.insert(attr);
    style
}

fn style_with_fg(color: Color) -> Style {
    let mut style = Style::new();
    style.color = Some(color);
    style
}

fn style_with_bg(color: Color) -> Style {
    let mut style = Style::new();
    style.bgcolor = Some(color);
    style
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_chunks_emit_styled_subprocess_lines_at_any_byte_boundary() {
        let source = "progress\r\x1b[34m界\x1b]8;;https://example.org\x07link\r\n\n\
                      \x1b]1337;File=inline:image\npayload\x1b\\tail\x1b]8;;\x07\x1b[0m!";
        for chunk_size in 1..=source.len() {
            let mut decoder = AnsiStreamDecoder::new();
            let mut lines = Vec::new();
            for chunk in source.as_bytes().chunks(chunk_size) {
                decoder.push(chunk, |line| lines.push(line));
            }
            assert_eq!(lines.len(), 2);
            assert_eq!(lines[0].plain(), "界link");
            assert!(lines[1].is_empty());
            let spans = lines[0].spans();
            assert_eq!(spans[0].style.color, Some(Color::from_ansi(4)));
            assert!(spans[0].style.link.is_none());
            assert_eq!(spans[1].style.link.as_deref(), Some("https://example.org"));
            let tail = decoder.finish().unwrap();
            assert_eq!(tail.plain(), "tail!");
            assert_eq!(tail.spans()[0].style, spans[1].style);
            assert_eq!(tail.spans()[0].end, 4);
            assert!(decoder.finish().is_none());
        }
    }

    #[test]
    fn stream_flush_preserves_incomplete_input_and_releases_finished_lines_once() {
        let mut decoder = AnsiStreamDecoder::new();
        let mut lines = Vec::new();
        decoder.push(b"complete\nutf8 \xe7\x95", |line| lines.push(line));
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].plain(), "complete");
        assert!(decoder.flush().is_none());
        decoder.push(b"\x8c\x1b[3", |_| panic!("incomplete ANSI"));
        assert!(decoder.flush().is_none());
        decoder.push(b"1mred", |_| panic!("no newline"));
        let line = decoder.flush().unwrap();
        assert_eq!(line.plain(), "utf8 界red");
        assert_eq!(line.spans()[0].style.color, Some(Color::from_ansi(1)));
        assert!(decoder.flush().is_none());
        decoder.push(b"tail\xff\xf0", |_| panic!("no newline"));
        assert!(decoder.flush().is_none());
        let tail = decoder.finish().unwrap();
        assert_eq!(tail.plain(), "tail��");
        assert_eq!(tail.spans()[0].style.color, Some(Color::from_ansi(1)));
        assert!(decoder.finish().is_none());
    }

    #[test]
    fn stream_progress_keeps_style_and_link_changes_from_overwritten_updates() {
        let link = "https://example.org/progress";
        let cases = [
            ("\x1b[31m0%\r100%\nnext\n", Some(1), None),
            ("\x1b[34m\n\x1b[0m0%\r100%\nnext\n", None, None),
            (
                "\x1b]8;;https://example.org/progress\x070%\r100%\nnext\n",
                None,
                Some(link),
            ),
            (
                "\x1b]8;;https://example.org/progress\x07\n\x1b]8;;\x070%\r100%\nnext\n",
                None,
                None,
            ),
            (
                "\x1b[31m\x1b]8;;https://example.org/progress\x1b\\0%\r\x1b[32m50%\r100%\r\nnext\n",
                Some(2),
                Some(link),
            ),
        ];
        for (source, color, link) in cases {
            for chunk_size in 1..=source.len() {
                let mut decoder = AnsiStreamDecoder::new();
                let mut lines = Vec::new();
                for chunk in source.as_bytes().chunks(chunk_size) {
                    decoder.push(chunk, |line| lines.push(line));
                }
                let lines = &lines[lines.len() - 2..];
                assert_eq!(lines[0].plain(), "100%");
                assert_eq!(lines[1].plain(), "next");
                for line in lines {
                    for segment in line.render("") {
                        let style = segment.style.as_ref();
                        assert_eq!(
                            style.and_then(|style| style.color.clone()),
                            color.map(Color::from_ansi),
                            "{source:?} split into {chunk_size}-byte chunks"
                        );
                        assert_eq!(style.and_then(|style| style.link.as_deref()), link);
                    }
                }
                assert!(decoder.finish().is_none());
            }
        }
    }

    #[test]
    fn stream_progress_flush_is_transactional_and_finish_resolves_the_last_update() {
        let mut decoder = AnsiStreamDecoder::new();
        decoder.push(b"\x1b[34mprior\n", |_| {});
        let original = decoder.decoder.style.clone();
        decoder.push(b"\x1b[0mold\r\x1b[31mcurrent\x1b[", |_| {
            panic!("unterminated update")
        });
        assert!(decoder.flush().is_none());
        assert_eq!(decoder.decoder.style, original);
        decoder.push(b"1m bold", |_| panic!("unterminated update"));
        let text = decoder.flush().unwrap();
        assert_eq!(text.plain(), "current bold");
        assert_eq!(text.spans()[0].style.color, Some(Color::from_ansi(1)));
        assert!(!text.spans()[0].style.attributes.contains(Attributes::BOLD));
        assert!(text.spans()[1].style.attributes.contains(Attributes::BOLD));
        assert!(decoder.flush().is_none());

        decoder.push(
            b"\x1b[0mold\r\x1b]8;;https://example.org\x07middle\rfinal\x1b[",
            |_| panic!("unterminated update"),
        );
        assert!(decoder.flush().is_none());
        let final_line = decoder.finish().unwrap();
        assert_eq!(final_line.plain(), "final");
        assert_eq!(
            final_line.spans()[0].style.link.as_deref(),
            Some("https://example.org")
        );
        assert!(final_line.spans()[0].style.color.is_none());
        assert!(decoder.finish().is_none());

        // The complete-input decoder retains its documented Rich behavior.
        let legacy = AnsiDecoder::new().decode_line("\x1b[31mold\rfinal");
        assert_eq!(legacy.plain(), "final");
        assert!(legacy.spans().is_empty());
    }

    #[test]
    fn a_bulk_read_buffers_only_its_longest_line() {
        let records = 4096;
        let mut input = b"record\n".repeat(records);
        input.extend_from_slice(b"tail");
        let mut decoder = AnsiStreamDecoder::new();
        let mut count = 0;
        decoder.push(&input, |line| {
            assert_eq!(line.plain(), "record");
            count += 1;
        });
        assert_eq!(count, records);
        assert_eq!(decoder.buffer, b"tail");
        // A completed bulk read should never leave a chunk-sized allocation.
        assert!(decoder.buffer.capacity() < 1024);
        assert_eq!(decoder.finish().unwrap().plain(), "tail");
    }

    #[test]
    fn device_payloads_do_not_become_text_lines_colors_or_links() {
        for prefix in ["\x1bP", "\x1bX", "\x1b^", "\x1b_"] {
            let input = format!(
                "\x1b[34mfirst{prefix}image\r\n\u{2028}\x1b[31m\x1b]8;;wrong\x07more\x1b\\last\nnext",
            );
            let text = Text::from_ansi(&input);
            assert_eq!(text.plain(), "firstlast\nnext");
            assert!(
                text.spans().iter().all(|s| {
                    s.style.color == Some(Color::from_ansi(4)) && s.style.link.is_none()
                })
            );
            assert_eq!(
                AnsiDecoder::new().decode_line(&input).plain(),
                "firstlast\nnext"
            );
        }

        // Doubled ESC in a DCS passthrough quotes the inner terminator.
        let tmux = "start\x1bPtmux;\x1b\x1b]0;title\x1b\x1b\\still hidden\x1b\\end";
        assert_eq!(Text::from_ansi(tmux).plain(), "startend");
        // An interrupted CSI cannot be completed by the suffix after an image.
        let aborted = Text::from_ansi("\x1b[3\x1b_Gpayload\x1b\\1mplain");
        assert_eq!(aborted.plain(), "1mplain");
        assert_eq!(aborted.spans(), []);
        for cancel in ['\u{18}', '\u{1a}'] {
            assert_eq!(
                Text::from_ansi(&format!("a\x1bPdata{cancel}b")).plain(),
                "ab"
            );
        }
        assert_eq!(
            Text::from_ansi("visible\x1b_Gunterminated\nhidden").plain(),
            "visible"
        );
    }

    #[test]
    fn opaque_control_state_survives_consecutive_decoder_calls() {
        let mut decoder = AnsiDecoder::new();
        let first = decoder.decode_line("\x1b[34mleft\x1bPqdata");
        assert_eq!(first.plain(), "left");
        assert_eq!(decoder.decode("hidden\n\x1b[31mhidden too"), []);
        assert!(decoder.decode_line("\x1b]8;;wrong\x07\x1b").is_empty());

        // A rejected probe must not commit an ST or change the blue style.
        assert!(
            decoder
                .decode_line_if_complete("\\skipped\x1b[31")
                .is_none()
        );
        let right = decoder.decode_line_if_complete("\\right").unwrap();
        assert_eq!(right.plain(), "right");
        assert_eq!(right.spans()[0].style.color, Some(Color::from_ansi(4)));
        assert!(right.spans()[0].style.link.is_none());

        let last = decoder.decode("next\x1b_Gpending");
        assert_eq!(last[0].plain(), "next");
        assert_eq!(decoder.decode_line("unprinted\x1b\\done").plain(), "done");
    }

    #[test]
    fn osc_metadata_is_removed_before_unicode_line_splitting_and_style_decoding() {
        for command in ["0;title", "52;c;base64", "1337;File=data", "88;extension"] {
            for end in ["\x07", "\x1b\\", "\u{18}", "\u{1a}"] {
                let source = format!(
                    "\x1b[34m\x1b]8;;https://example.org\x07left\x1b]{command}\r\n\u{2028}hidden{end}right\x1b]8;;\x07\ntail"
                );
                let text = Text::from_ansi(&source);
                assert_eq!(text.plain(), "leftright\ntail");
                for segment in text.render("").iter().filter(|s| !s.text.trim().is_empty()) {
                    let style = segment.style.as_ref().unwrap();
                    assert_eq!(style.color, Some(Color::from_ansi(4)));
                    assert_eq!(
                        style.link.as_deref(),
                        (segment.text != "tail").then_some("https://example.org")
                    );
                }
            }
        }

        let mut decoder = AnsiDecoder::new();
        assert_eq!(decoder.decode_line("seen\x1b]52;c;hidden").plain(), "seen");
        assert_eq!(decoder.decode("more\nhidden\x1b"), Vec::<Text>::new());
        assert_eq!(decoder.decode_line("\\again").plain(), "again");
        let aborted = decoder.decode_line("\x1b]0;broken\x1b[31mred");
        assert_eq!(aborted.plain(), "red");
        assert_eq!(aborted.spans()[0].style.color, Some(Color::from_ansi(1)));
    }

    #[test]
    fn decode_line_plain_text() {
        let mut decoder = AnsiDecoder::new();
        let text = decoder.decode_line("hello");
        assert_eq!(text.plain(), "hello");
    }

    #[test]
    fn decode_line_sgr_bold_red_reset() {
        let mut decoder = AnsiDecoder::new();
        let text = decoder.decode_line("\u{1b}[1;31mHi\u{1b}[0m!");
        let rendered = text.render("");
        // There should be at least one styled segment (the "Hi").
        assert!(rendered.iter().any(|seg| seg.text.as_ref().contains("Hi")));
        assert_eq!(text.plain(), "Hi!");
    }

    #[test]
    fn extended_colors_decode_with_either_parameter_separator() {
        for fg in [
            "38;2;12;34;56",
            "38:2:12:34:56",
            "38:2::12:34:56",
            "38:2:0:12:34:56",
        ] {
            for bg in ["48;5;201", "48:5:201"] {
                let text = Text::from_ansi(&format!("\x1b[1;{fg};{bg}mA\nB\x1b[0m!"));
                assert_eq!(text.plain(), "A\nB!");
                assert_eq!(text.spans().len(), 2);
                for span in text.spans() {
                    assert_eq!(span.style.color, Some(Color::from_rgb(12, 34, 56)));
                    assert_eq!(span.style.bgcolor, Some(Color::from_ansi(201)));
                    assert!(span.style.attributes.contains(Attributes::BOLD));
                }
            }
        }
    }

    #[test]
    fn colon_groups_preserve_other_attributes_and_decoder_state() {
        let mut decoder = AnsiDecoder::new();
        let _ = decoder.decode_line("\x1b[34m\x1b]8;;https://example.org\x07");
        assert!(decoder.decode_line_if_complete("\x1b[48:2::1:2").is_none());
        let text = decoder
            .decode_line_if_complete(
                "\x1b[48:2::1:2:3;38:5:222mX\x1b[38:2:1:2;48:5:260;3mY\x1b[?1;31mZ",
            )
            .unwrap();
        assert_eq!(text.plain(), "XYZ");
        assert_eq!(text.spans().len(), 3);
        for span in text.spans() {
            assert_eq!(span.style.bgcolor, Some(Color::from_rgb(1, 2, 3)));
            assert_eq!(span.style.color, Some(Color::from_ansi(222)));
            assert_eq!(span.style.link.as_deref(), Some("https://example.org"));
        }
        assert!(
            text.spans()[1]
                .style
                .attributes
                .contains(Attributes::ITALIC)
        );
        assert_eq!(text.spans()[1].style, text.spans()[2].style);
    }

    #[test]
    fn decode_line_osc8_link_set_and_clear() {
        let mut decoder = AnsiDecoder::new();
        let s = "\u{1b}]8;;https://example.com\u{1b}\\link\u{1b}]8;;\u{1b}\\";
        let text = decoder.decode_line(s);
        assert_eq!(text.plain(), "link");
        let segments = text.render("");
        assert!(
            segments
                .iter()
                .filter_map(|seg| seg.style.as_ref())
                .any(|style| style.link.as_deref() == Some("https://example.com")),
            "expected a segment style with OSC8 link"
        );
    }

    #[test]
    fn from_ansi_preserves_line_boundaries_and_style_state() {
        let text = Text::from_ansi("\x1b[31m赤\rred\r\n\r\n\x1b[0mplain\u{2028}last\n");
        assert_eq!(text.plain(), "赤\nred\n\nplain\nlast");
        let spans = text.spans();
        assert_eq!(spans.len(), 2);
        assert_eq!((spans[0].start, spans[0].end), (0, 1));
        assert_eq!((spans[1].start, spans[1].end), (2, 5));
        assert!(
            spans
                .iter()
                .all(|s| s.style.color == Some(Color::from_ansi(1)))
        );

        for separator in [
            "\n", "\r", "\r\n", "\u{b}", "\u{c}", "\u{1c}", "\u{1d}", "\u{1e}", "\u{85}",
            "\u{2028}", "\u{2029}",
        ] {
            let input = format!("{separator}a{separator}{separator}");
            assert_eq!(Text::from_ansi(&input).plain(), "\na\n");
        }
        assert_eq!(AnsiDecoder::new().decode(""), Vec::<Text>::new());
        // Line-buffered streaming clients still get the last carriage-return update.
        assert_eq!(AnsiDecoder::new().decode_line("old\rnew").plain(), "new");
    }

    #[test]
    fn bell_and_st_terminated_commands_preserve_displayed_content() {
        for (open, close) in [("\x07", "\x1b\\"), ("\x1b\\", "\x07")] {
            let text = Text::from_ansi(&format!(
                "\x1b]0;unprinted title\x07pre \x1b[1m\x1b]8;id=1;https://example.org/a;b{open}文\x1b]8;;{close}x\x1b[0m!"
            ));
            assert_eq!(text.plain(), "pre 文x!");
            let spans = text.spans();
            assert_eq!(spans.len(), 2);
            assert_eq!((spans[0].start, spans[0].end), (4, 5));
            assert_eq!(
                spans[0].style.link.as_deref(),
                Some("https://example.org/a;b")
            );
            assert_eq!((spans[1].start, spans[1].end), (5, 6));
            assert!(spans[1].style.link.is_none());
            assert!(
                spans
                    .iter()
                    .all(|s| s.style.attributes.contains(Attributes::BOLD))
            );
        }
    }

    #[test]
    fn damaged_escapes_recover_at_unicode_or_the_next_sequence() {
        let text = Text::from_ansi("a\x1b界\x1b(🐱\x1b[12;ε\x1b]8;;aborted\x1b[34mblue\x1b");
        assert_eq!(text.plain(), "a界🐱εblue");
        assert_eq!(text.spans().len(), 1);
        assert_eq!(text.spans()[0].style.color, Some(Color::from_ansi(4)));
        assert!(text.spans()[0].style.link.is_none());
        assert_eq!(Text::from_ansi("once\x1b").plain(), "once");
        assert_eq!(Text::from_ansi("x\x1b[12;\x1b[2Ky\x1b(Bz").plain(), "xyz");
    }

    #[test]
    fn incomplete_line_probe_preserves_style_and_hyperlink_state() {
        let mut decoder = AnsiDecoder::new();
        let _ = decoder.decode_line("\x1b[34m\x1b]8;;https://old.example\x07");
        let original = decoder.style.clone();

        for tail in [
            "\x1b",
            "\x1b[",
            "\x1b[31",
            "\x1b]0;title",
            "\x1b]8;;https://pending.example",
            "\x1b]8;;https://pending.example\x1b",
            "\x1b(",
            "\x1b#",
        ] {
            let input = format!("before \x1b[31m\x1b]8;;https://new.example\x07after{tail}");
            assert!(
                decoder.decode_line_if_complete(&input).is_none(),
                "incomplete tail {tail:?} must remain buffered"
            );
            assert_eq!(
                decoder.style, original,
                "probing {tail:?} changed the previously accepted style"
            );
        }

        let text = decoder
            .decode_line_if_complete(
                "before \x1b[31m\x1b]8;;https://new.example\x07after\x1b[0mend",
            )
            .unwrap();
        assert_eq!(text.plain(), "before afterend");
        assert_eq!(text.spans().len(), 2);
        assert_eq!(text.spans()[0].style, original);
        assert_eq!(text.spans()[1].style.color, Some(Color::from_ansi(1)));
        assert_eq!(
            text.spans()[1].style.link.as_deref(),
            Some("https://new.example")
        );
        assert!(decoder.style.is_null());
    }

    #[test]
    fn complete_line_probe_keeps_malformed_escape_and_carriage_return_recovery() {
        let mut decoder = AnsiDecoder::new();
        let text = decoder
            .decode_line_if_complete("\x1b[12;界 \x1b]8;;aborted\x1b[31mred")
            .unwrap();
        assert_eq!(text.plain(), "界 red");
        assert_eq!(text.spans().len(), 1);
        assert_eq!(text.spans()[0].style.color, Some(Color::from_ansi(1)));
        assert!(text.spans()[0].style.link.is_none());

        let text = decoder
            .decode_line_if_complete("\x1b]8;;unfinished\rvisible \x1b[34mblue\x1b[0m")
            .unwrap();
        assert_eq!(text.plain(), "visible blue");
        assert_eq!(text.spans()[0].style.color, Some(Color::from_ansi(1)));
        assert_eq!(text.spans()[1].style.color, Some(Color::from_ansi(4)));
        assert!(decoder.style.is_null());
    }
}
