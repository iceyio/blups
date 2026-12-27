use std::iter::Peekable;
use std::str::Chars;

use serde::{Deserialize, Serialize};

use crate::Ms;

pub const MAX_LINE: usize = 16 * 1024;
/// room for docker's timestamp
const TIME_ROOM: usize = 64;
const HEADER: usize = 8;
const STDOUT: u8 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogLine {
    pub at: Ms,
    pub container: String,
    pub err: bool,
    pub text: String,
    pub cut: bool,
}

/// without a tty docker sends frames: `[type, 0, 0, 0, size as big-endian u32]` + data. with one, raw bytes
pub struct Decoder {
    container: String,
    tty: bool,
    header: Vec<u8>,
    left_in_frame: usize,
    /// stdout and stderr, can interleave mid-line
    partial: [Partial; 2],
    last_at: Ms,
}

#[derive(Default)]
struct Partial {
    bytes: Vec<u8>,
    cut: bool,
}

impl Decoder {
    pub fn new(container: String, tty: bool) -> Self {
        Self {
            container,
            tty,
            header: Vec::with_capacity(HEADER),
            left_in_frame: 0,
            partial: Default::default(),
            last_at: 0,
        }
    }

    pub fn feed(&mut self, mut bytes: &[u8]) -> Vec<LogLine> {
        let mut out = Vec::new();
        if self.tty {
            self.text(false, bytes, &mut out);
            return out;
        }
        while !bytes.is_empty() {
            if self.left_in_frame == 0 {
                let (head, rest) = bytes.split_at(bytes.len().min(HEADER - self.header.len()));
                self.header.extend(head);
                bytes = rest;
                if let [_, _, _, _, size @ ..] = self.header.as_slice()
                    && let Ok(size) = size.try_into()
                {
                    self.left_in_frame = u32::from_be_bytes(size) as usize;
                    if self.left_in_frame == 0 {
                        self.header.clear();
                    }
                }
                continue;
            }
            let (body, rest) = bytes.split_at(bytes.len().min(self.left_in_frame));
            self.text(self.header[0] != STDOUT, body, &mut out);
            self.left_in_frame -= body.len();
            if self.left_in_frame == 0 {
                self.header.clear();
            }
            bytes = rest;
        }
        out
    }

    pub fn finish(mut self) -> Vec<LogLine> {
        [false, true].into_iter().filter_map(|err| self.end_line(err)).collect()
    }

    fn text(&mut self, err: bool, bytes: &[u8], out: &mut Vec<LogLine>) {
        for piece in bytes.split_inclusive(|b| *b == b'\n') {
            let partial = &mut self.partial[err as usize];
            let room = MAX_LINE + TIME_ROOM - partial.bytes.len();
            partial.bytes.extend(&piece[..piece.len().min(room)]);
            let ended = piece.ends_with(b"\n");
            partial.cut |= piece.len() - ended as usize > room;
            if ended {
                out.extend(self.end_line(err));
            }
        }
    }

    fn end_line(&mut self, err: bool) -> Option<LogLine> {
        let Partial { bytes, mut cut } = std::mem::take(&mut self.partial[err as usize]);
        if bytes.is_empty() {
            return None;
        }
        let raw = String::from_utf8_lossy(&bytes);
        let timed = raw.split_once(' ').and_then(|(time, rest)| Some((time.parse::<jiff::Timestamp>().ok()?, rest)));
        let raw = match timed {
            Some((time, rest)) => {
                self.last_at = time.as_millisecond();
                rest
            }
            None => &raw,
        };
        let mut text = plain(raw);
        if text.len() > MAX_LINE {
            text.truncate(text.floor_char_boundary(MAX_LINE));
            cut = true;
        } else if cut && text.ends_with('\u{fffd}') {
            // might have cut a character in half
            text.pop();
        }
        text.shrink_to_fit();
        Some(LogLine { at: self.last_at, container: self.container.clone(), err, text, cut })
    }

    #[cfg(test)]
    fn held(&self) -> usize {
        self.header.capacity() + self.partial.iter().map(|p| p.bytes.capacity()).sum::<usize>()
    }
}

/// strips ansi codes and control characters, keeps tabs
fn plain(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            skip_escape(&mut chars);
        } else if c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

fn skip_escape(chars: &mut Peekable<Chars>) {
    match chars.next() {
        // csi: ends with a letter or one of @[\]^_`{|}~
        Some('[') => _ = chars.find(|c| matches!(c, '@'..='~')),
        // osc: ends with bell or esc \
        Some(']' | 'P' | 'X' | '^' | '_') => {
            while let Some(c) = chars.next() {
                if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                    break;
                }
            }
        }
        // charset, like esc ( b
        Some(' '..='/') => _ = chars.find(|c| !matches!(c, ' '..='/')),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T1: &str = "2026-12-27T08:16:01.109000000Z";
    const T2: &str = "2026-12-27T08:16:02.500000000Z";
    const T1_MS: i64 = 1_798_359_361_109;
    const T2_MS: i64 = 1_798_359_362_500;

    fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![kind, 0, 0, 0];
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
        out
    }

    fn line(at: Ms, err: bool, text: &str) -> LogLine {
        LogLine { at, container: "web".into(), err, text: text.into(), cut: false }
    }

    fn decode(tty: bool, bytes: &[u8]) -> Vec<LogLine> {
        let mut decoder = Decoder::new("web".into(), tty);
        let mut out = decoder.feed(bytes);
        out.extend(decoder.finish());
        out
    }

    #[test]
    fn frames_split_anywhere() {
        let mut bytes = frame(1, format!("{T1} héllo\n").as_bytes());
        bytes.extend(frame(2, format!("{T2} oh no\n").as_bytes()));
        let expected = [line(T1_MS, false, "héllo"), line(T2_MS, true, "oh no")];
        assert_eq!(decode(false, &bytes), expected);

        let mut decoder = Decoder::new("web".into(), false);
        let mut out = Vec::new();
        for byte in &bytes {
            out.extend(decoder.feed(std::slice::from_ref(byte)));
        }
        assert_eq!(out, expected);
    }

    #[test]
    fn one_line_over_two_frames() {
        let mut bytes = frame(1, format!("{T1} one ").as_bytes());
        bytes.extend(frame(1, b"line\n"));
        assert_eq!(decode(false, &bytes), [line(T1_MS, false, "one line")]);
    }

    #[test]
    fn stderr_does_not_break_into_a_stdout_line() {
        let mut bytes = frame(1, format!("{T1} one ").as_bytes());
        bytes.extend(frame(2, format!("{T2} oh no\n").as_bytes()));
        bytes.extend(frame(1, b"line\n"));
        assert_eq!(decode(false, &bytes), [line(T2_MS, true, "oh no"), line(T1_MS, false, "one line")]);
    }

    #[test]
    fn tty_is_raw() {
        let bytes = format!("{T1} hello\r\n{T2} last, without an end");
        assert_eq!(
            decode(true, bytes.as_bytes()),
            [line(T1_MS, false, "hello"), line(T2_MS, false, "last, without an end")]
        );
    }

    #[test]
    fn bad_utf8_is_replaced() {
        let mut body = format!("{T1} ").into_bytes();
        body.extend([0xff, b'a', b'\n']);
        assert_eq!(decode(false, &frame(1, &body)), [line(T1_MS, false, "\u{fffd}a")]);
    }

    #[test]
    fn long_line_is_cut() {
        // two-byte characters, so a bad cut lands inside one
        let mut body = format!("{T1} x").into_bytes();
        body.extend("é".repeat(500_000).as_bytes());
        body.push(b'\n');
        body.extend(format!("{T2} next\n").as_bytes());
        for tty in [true, false] {
            let bytes = if tty { body.clone() } else { frame(1, &body) };
            let mut decoder = Decoder::new("web".into(), tty);
            let mut out = Vec::new();
            for piece in bytes.chunks(8192) {
                out.extend(decoder.feed(piece));
                assert!(decoder.held() <= MAX_LINE + 64 * 1024, "holds {}", decoder.held());
            }
            assert_eq!(out.len(), 2);
            assert!(out[0].text.len() <= MAX_LINE && out[0].text.len() > MAX_LINE - 100);
            assert!(out[0].cut && !out[0].text.contains('\u{fffd}'));
            assert_eq!(out[1], line(T2_MS, false, "next"));
        }
    }

    #[test]
    fn bad_bytes_do_not_outgrow_the_limit() {
        // every bad byte turns into a 3-byte replacement character
        let mut body = format!("{T1} ").into_bytes();
        body.extend([0xff; 10_000]);
        body.push(b'\n');
        let out = decode(true, &body);
        assert!(out[0].text.len() <= MAX_LINE && out[0].cut);
    }

    #[test]
    fn colours_are_removed() {
        for (raw, expected) in [
            ("\x1b[31mred\x1b[0m", "red"),
            ("\x1b[1;38;5;200mpink\x1b[m\ttab", "pink\ttab"),
            ("\x1b]0;title\x07after", "after"),
            ("\x1b]8;;http://x\x1b\\link\x1b]8;;\x1b\\", "link"),
            ("\x1b(Bplain", "plain"),
            ("bell\x07 back\x08 null\0 del\x7f c1\u{9b}", "bell back null del c1"),
            ("ends in \x1b[3", "ends in "),
        ] {
            assert_eq!(decode(true, format!("{T1} {raw}\n").as_bytes()), [line(T1_MS, false, expected)], "{raw:?}");
        }
    }

    #[test]
    fn a_line_without_a_time_keeps_its_text() {
        let out = decode(true, format!("{T1} first\nno time here\n").as_bytes());
        assert_eq!(out, [line(T1_MS, false, "first"), line(T1_MS, false, "no time here")]);
    }
}
