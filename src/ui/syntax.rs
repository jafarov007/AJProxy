//! Highlighting for raw HTTP messages.
//!
//! The produced layout must contain exactly the input text: the editor maps
//! cursor positions through it, so dropping or merging characters would move
//! the caret.

use egui::text::LayoutJob;
use egui::util::cache::{ComputerMut, FrameCache};
use egui::{Color32, TextFormat};
use std::sync::Arc;

use crate::graphql::document::{self, TokenKind};
use crate::grpc;
use crate::theme::*;

/// Larger texts are shown without colours to keep typing and scrolling smooth.
const MAX_HIGHLIGHT_BYTES: usize = 256 * 1024;
const FONT_SIZE: f32 = 12.5;
pub const LINE_HEIGHT: f32 = 19.5;

/// What a text is taken for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Language {
    /// A request or response with its headers.
    #[default]
    Http,
    /// Only a body.
    Body,
    Script,
    GraphQl,
    /// A request with GraphQL below its headers.
    HttpGraphQl,
    /// Messages of Protobuf.
    Proto,
    Plain,
}

#[derive(Default)]
struct Highlighter;

/// The colours are part of the result, so they are part of the key, too.
type Key<'a> = (&'a str, Language, bool);

impl ComputerMut<Key<'_>, LayoutJob> for Highlighter {
    fn compute(&mut self, (text, language, _): Key<'_>) -> LayoutJob {
        highlight(text, language)
    }
}

pub fn layouter(
    ui: &egui::Ui,
    text: &str,
    language: Language,
    wrap_width: f32,
) -> Arc<egui::Galley> {
    let key = (text, language, pal().is_light);
    let mut job = ui.memory_mut(|m| {
        m.caches
            .cache::<FrameCache<LayoutJob, Highlighter>>()
            .get(key)
    });
    job.wrap.max_width = wrap_width;
    job.wrap.break_anywhere = true;
    ui.fonts(|f| f.layout_job(job))
}

struct Writer {
    job: LayoutJob,
    /// Between two § signs, which mark the positions of Intruder.
    in_marker: bool,
    /// The last text was the end of a mark.
    ended: bool,
}

impl Writer {
    fn put(&mut self, text: &str, color: Color32) {
        self.put_with(text, color, W::Mono);
    }

    fn put_with(&mut self, text: &str, color: Color32, weight: W) {
        let p = pal();
        for part in text.split_inclusive('§') {
            let (plain, sign) = match part.strip_suffix('§') {
                Some(plain) => (plain, "§"),
                None => (part, ""),
            };
            // The closing sign belongs to the marked part, the opening one
            // starts it.
            for (text, is_sign) in [(plain, false), (sign, true)] {
                if text.is_empty() {
                    continue;
                }
                let marked = self.in_marker || is_sign;
                let mut format = TextFormat::simple(font(weight, FONT_SIZE), color);
                format.line_height = Some(LINE_HEIGHT);
                if marked {
                    format.color = p.on;
                    format.background = p.req;
                }
                // Room for the ends of the mark behind the text.
                let starts = is_sign && !self.in_marker;
                let space = if starts || std::mem::take(&mut self.ended) {
                    2.0
                } else {
                    0.0
                };
                self.job.append(text, space, format);
                self.ended = is_sign && self.in_marker;
                self.in_marker ^= is_sign;
            }
        }
    }
}

fn highlight(text: &str, language: Language) -> LayoutJob {
    let p = pal();
    let mut out = Writer {
        job: LayoutJob::default(),
        in_marker: false,
        ended: false,
    };
    if text.len() > MAX_HIGHLIGHT_BYTES || language == Language::Plain {
        out.put(
            text,
            if language == Language::Plain {
                p.t0
            } else {
                p.t1
            },
        );
        return out.job;
    }

    if language == Language::GraphQl {
        graphql_text(&mut out, text);
        return out.job;
    }
    if language == Language::Proto {
        proto_text(&mut out, text);
        return out.job;
    }
    let mut in_body = language == Language::Body;
    let mut at = 0;
    for (index, raw) in text.split_inclusive('\n').enumerate() {
        let line = raw.trim_end_matches(['\r', '\n']);
        at += raw.len();
        if language == Language::HttpGraphQl && line.is_empty() {
            out.put(raw, p.t2);
            graphql_text(&mut out, &text[at..]);
            break;
        }
        // Bytes that could not be read are shown with their places.
        let is_dump = || text[at..].starts_with("0000  ");
        let ends_head = !in_body && line.is_empty() && index > 0 && language == Language::Http;
        if ends_head && grpc::is_protobuf(&text[..at]) && !is_dump() {
            out.put(raw, p.t2);
            proto_text(&mut out, &text[at..]);
            break;
        }
        if language == Language::Script {
            script_line(&mut out, line);
        } else if in_body {
            body_line(&mut out, line);
        } else if line.is_empty() {
            in_body = true;
        } else if index == 0 && is_start_line(line) {
            start_line(&mut out, line);
        } else if let Some((name, value)) = line.split_once(':') {
            out.put(name, p.key);
            out.put(":", p.t2);
            out.put(value, p.t1);
        } else {
            body_line(&mut out, line);
        }
        out.put(&raw[line.len()..], p.t2);
    }
    out.job
}

fn is_start_line(line: &str) -> bool {
    line.starts_with("HTTP/")
        || line
            .split_once(' ')
            .is_some_and(|(method, _)| method.chars().all(|c| c.is_ascii_uppercase()))
}

fn start_line(out: &mut Writer, line: &str) {
    let p = pal();
    let is_response = line.starts_with("HTTP/");
    for (i, part) in line.split_inclusive(' ').enumerate() {
        let is_version = part.starts_with("HTTP/") && (is_response == (i == 0));
        match (is_version, is_response || i == 0) {
            (true, _) => out.put(part, p.t2),
            (_, true) => out.put_with(part, p.t0, W::MonoBold),
            _ => out.put(part, p.t1),
        }
    }
}

fn body_line(out: &mut Writer, line: &str) {
    let trimmed = line.trim_start();
    if trimmed.starts_with('<') {
        markup_line(out, line);
    } else if trimmed.starts_with(['{', '[', '"', '}', ']']) || line.contains("\":") {
        json_line(out, line);
    } else if line.contains('=') && !line.contains(' ') {
        form_line(out, line);
    } else {
        out.put(line, pal().t1);
    }
}

fn form_line(out: &mut Writer, line: &str) {
    let p = pal();
    for (i, pair) in line.split('&').enumerate() {
        if i > 0 {
            out.put("&", p.t2);
        }
        match pair.split_once('=') {
            Some((key, value)) => {
                out.put(key, p.key);
                out.put("=", p.t2);
                out.put(value, p.t1);
            }
            None => out.put(pair, p.t1),
        }
    }
}

fn markup_line(out: &mut Writer, line: &str) {
    let p = pal();
    for part in line.split_inclusive('>') {
        match part.find('<') {
            Some(at) => {
                out.put(&part[..at], p.t1);
                out.put(&part[at..], p.key);
            }
            None => out.put(part, p.t1),
        }
    }
}

fn json_line(out: &mut Writer, line: &str) {
    let p = pal();
    let mut rest = line;
    while let Some(first) = rest.chars().next() {
        let is_word = |c: char| c.is_alphanumeric() || "+-._".contains(c);
        let (len, color) = if first == '"' {
            let len = string_end(rest);
            let is_key = rest[len..].trim_start().starts_with(':');
            (len, if is_key { p.key } else { p.string })
        } else if is_word(first) {
            let len = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
            (len, p.number)
        } else {
            let len = rest.find(|c| c == '"' || is_word(c)).unwrap_or(rest.len());
            (len, p.t1)
        };
        out.put(&rest[..len], color);
        rest = &rest[len..];
    }
}

fn graphql_text(out: &mut Writer, text: &str) {
    const WORDS: [&str; 6] = [
        "query",
        "mutation",
        "subscription",
        "fragment",
        "on",
        "null",
    ];
    let p = pal();
    let mut depth = 0;
    for token in document::tokens(text) {
        let is_key = || {
            let next = text[token.at + token.text.len()..].trim_start();
            next.starts_with(':')
        };
        match token.text {
            "{" => depth += 1,
            "}" => depth -= 1,
            _ => {}
        }
        let color = match token.kind {
            TokenKind::Comment | TokenKind::Space => p.t2,
            TokenKind::Sign => p.t1,
            // The variables of a request follow its query.
            TokenKind::Text if depth > 0 && is_key() => p.key,
            TokenKind::Text => p.string,
            TokenKind::Number => p.number,
            TokenKind::Variable => p.key,
            TokenKind::Name if matches!(token.text, "true" | "false") => p.number,
            TokenKind::Name if WORDS.contains(&token.text) && !is_key() => p.key,
            TokenKind::Name => p.t0,
        };
        out.put(token.text, color);
    }
}

fn proto_text(out: &mut Writer, text: &str) {
    let p = pal();
    for raw in text.split_inclusive('\n') {
        let mut rest = raw;
        // The name or the number comes first.
        let mut is_value = false;
        while let Some(first) = rest.chars().next() {
            let is_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '-' | '+');
            let (end, color) = match first {
                '#' => (rest.len(), p.t2),
                '"' | '\'' => {
                    let mut is_escaped = false;
                    let end = rest[1..].find(|c| {
                        let is_end = c == first && !is_escaped;
                        is_escaped = c == '\\' && !is_escaped;
                        is_end
                    });
                    (end.map_or(rest.len(), |end| end + 2), p.string)
                }
                c if is_word(c) => {
                    let end = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
                    let is_number = first.is_ascii_digit() || matches!(first, '-' | '+');
                    let is_known = matches!(&rest[..end], "true" | "false" | "inf" | "nan");
                    let color = match is_value {
                        false if raw.len() - rest.len() == raw.len() - raw.trim_start().len() => {
                            p.key
                        }
                        false => p.t2,
                        true if is_number || is_known => p.number,
                        true => p.t0,
                    };
                    (end, color)
                }
                c => {
                    is_value |= c == ':';
                    (c.len_utf8(), p.t2)
                }
            };
            out.put(&rest[..end], color);
            rest = &rest[end..];
        }
    }
}

/// Lines of extensions: comments, strings and the words of the language.
fn script_line(out: &mut Writer, line: &str) {
    const WORDS: [&str; 17] = [
        "let", "const", "fn", "for", "in", "if", "else", "while", "loop", "return", "break",
        "continue", "switch", "throw", "try", "catch", "import",
    ];
    let p = pal();
    let mut rest = line;
    while let Some(first) = rest.chars().next() {
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let (len, color) = if rest.starts_with("//") {
            (rest.len(), p.t2)
        } else if first == '"' {
            (string_end(rest), p.string)
        } else if is_word(first) {
            let len = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
            let color = match &rest[..len] {
                word if WORDS.contains(&word) => p.key,
                "true" | "false" => p.number,
                _ if first.is_ascii_digit() => p.number,
                _ => p.t1,
            };
            (len, color)
        } else {
            let mut end = rest.len();
            for (at, c) in rest.char_indices().skip(1) {
                if c == '"' || is_word(c) || rest[at..].starts_with("//") {
                    end = at;
                    break;
                }
            }
            (end, p.t1)
        };
        out.put(&rest[..len], color);
        rest = &rest[len..];
    }
}

/// Byte length of the string literal at the start of `text`, quotes included.
fn string_end(text: &str) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return i + 1,
            _ => {}
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_keeps_every_character() {
        for text in [
            "",
            "\r\n",
            "GET  /a  HTTP/1.1\r\nHost: x\r\n\r\n",
            "HTTP/1.1 200 OK\nX: y:z\n\n{\"a\\\"b\": [1, true, \"ü\"], \"k\":null}\n",
            "POST / HTTP/1.1\r\n\r\na=1&b=§2§&c",
            "HTTP/1.1 200 OK\r\n\r\n<p class=\"x\">merhaba</p> son",
            "HTTP/1.1 200\r\n\r\n{\"unterminated",
            "yalnızca metin\n\n\nson",
            "fn f() { // not \"text\"\n  let x = \"a // b\"; §x§ + 1.5 }",
        ] {
            for language in [
                Language::Http,
                Language::Body,
                Language::Script,
                Language::Plain,
            ] {
                assert_eq!(highlight(text, language).text, text);
            }
        }
    }

    #[test]
    fn markers_cover_what_is_between_them() {
        let job = highlight("GET /?a=§1§&b=2 HTTP/1.1\n\n", Language::Http);
        let marked: String = job
            .sections
            .iter()
            .filter(|s| s.format.background == pal().req)
            .map(|s| &job.text[s.byte_range.clone()])
            .collect();
        assert_eq!(marked, "§1§");
    }

    #[test]
    fn json_keys_and_values_differ() {
        let job = highlight(
            "HTTP/1.1 200 OK\n\n{\"id\": \"x\", \"n\": 12}",
            Language::Http,
        );
        let color_of = |needle: &str| {
            job.sections
                .iter()
                .find(|s| &job.text[s.byte_range.clone()] == needle)
                .map(|s| s.format.color)
        };
        assert_eq!(color_of("\"id\""), Some(pal().key));
        assert_eq!(color_of("\"x\""), Some(pal().string));
        assert_eq!(color_of("12"), Some(pal().number));
        // Lines in the middle of a value count as JSON, too.
        for line in ["[\"x\"]", "}, \"x\"", "  1, \"x\": 2"] {
            let job = highlight(&format!("HTTP/1.1 200 OK\n\n{line}"), Language::Http);
            let is_colored =
                |s: &egui::text::LayoutSection| &job.text[s.byte_range.clone()] == "\"x\"";
            assert!(job.sections.iter().any(is_colored), "{line}");
        }
    }
}
