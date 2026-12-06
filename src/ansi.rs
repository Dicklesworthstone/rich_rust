//! ANSI decoding utilities (Python Rich `rich.ansi` parity).
//!
//! Python Rich supports decoding terminal output containing ANSI escape sequences into
//! structured [`Text`] with styles. This module implements the subset required for
//! parity with Rich 13.9.4:
//! - SGR (`ESC[...m`) for attributes and colors
//! - OSC 8 hyperlinks to set/clear links (ST or BEL termination)
//!
//! The implementation is intentionally lenient: invalid / incomplete sequences are ignored.

use crate::color::Color;
use crate::style::{Attributes, Style};
use crate::text::Text;

/// Stateful ANSI decoder (Python Rich `rich.ansi.AnsiDecoder` parity).
#[derive(Debug, Clone)]
pub struct AnsiDecoder {
    style: Style,
}

impl Default for AnsiDecoder {
    fn default() -> Self {
        Self {
            style: Style::null(),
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
        let mut lines = Vec::new();
        let mut start = 0;
        for (end, sep) in terminal_text.match_indices([
            '\r', '\n', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}',
            '\u{2029}',
        ]) {
            if end < start {
                continue;
            }
            lines.push(self.decode_line(&terminal_text[start..end]));
            start = end + sep.len();
            if sep == "\r" && terminal_text[start..].starts_with('\n') {
                start += 1;
            }
        }
        if start < terminal_text.len() {
            lines.push(self.decode_line(&terminal_text[start..]));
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
        let line = match line.rsplit_once('\r') {
            Some((_, after)) => after,
            None => line,
        };

        let mut text = Text::new("");
        // Python's decoder uses `Style.null()` as the "no style" baseline.
        text.set_style(Style::null());

        let mut rest = line;
        while let Some((plain, after_esc)) = rest.split_once('\x1b') {
            self.append_plain(&mut text, plain);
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
        self.append_plain(&mut text, rest);

        text
    }

    /// Decode a buffered line only when its final escape sequence is complete.
    /// An incomplete line leaves all style and hyperlink state untouched.
    pub(crate) fn decode_line_if_complete(&mut self, line: &str) -> Option<Text> {
        let mut rest = line.rsplit_once('\r').map_or(line, |(_, after)| after);
        while let Some((_, after_esc)) = rest.split_once('\x1b') {
            rest = match scan_escape(after_esc) {
                EscapeSequence::Sgr(_, tail)
                | EscapeSequence::Osc(_, tail)
                | EscapeSequence::Ignored(tail) => tail,
                EscapeSequence::Incomplete => return None,
            };
        }
        Some(self.decode_line(line))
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
        let mut codes: Vec<u8> = Vec::new();
        if params.is_empty() {
            codes.push(0);
        } else {
            for part in params.split(';') {
                if part.is_empty() {
                    codes.push(0);
                    continue;
                }
                let Ok(value) = part.parse::<u16>() else {
                    continue;
                };
                codes.push(value.min(255) as u8);
            }
            if codes.is_empty() {
                return;
            }
        }

        let mut iter = codes.into_iter();
        while let Some(code) = iter.next() {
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
                38 => {
                    // Foreground extended color.
                    let Some(color_type) = iter.next() else {
                        break;
                    };
                    match color_type {
                        5 => {
                            if let Some(n) = iter.next() {
                                self.style = self
                                    .style
                                    .clone()
                                    .combine(&style_with_fg(Color::from_ansi(n)));
                            }
                        }
                        2 => {
                            let (Some(r), Some(g), Some(b)) =
                                (iter.next(), iter.next(), iter.next())
                            else {
                                break;
                            };
                            self.style = self
                                .style
                                .clone()
                                .combine(&style_with_fg(Color::from_rgb(r, g, b)));
                        }
                        _ => {}
                    }
                }
                48 => {
                    // Background extended color.
                    let Some(color_type) = iter.next() else {
                        break;
                    };
                    match color_type {
                        5 => {
                            if let Some(n) = iter.next() {
                                self.style = self
                                    .style
                                    .clone()
                                    .combine(&style_with_bg(Color::from_ansi(n)));
                            }
                        }
                        2 => {
                            let (Some(r), Some(g), Some(b)) =
                                (iter.next(), iter.next(), iter.next())
                            else {
                                break;
                            };
                            self.style = self
                                .style
                                .clone()
                                .combine(&style_with_bg(Color::from_rgb(r, g, b)));
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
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
