//! Highlighting for raw HTTP messages.
//!
//! The produced layout must contain exactly the input text: the editor maps
//! cursor positions through it, so dropping or merging characters would move
//! the caret.

use egui::text::LayoutJob;
use egui::util::cache::{ComputerMut, FrameCache};
use egui::{Color32, FontId, TextFormat};
use std::sync::Arc;

use crate::theme::*;

/// Larger texts are shown without colours to keep typing and scrolling smooth.
const MAX_HIGHLIGHT_BYTES: usize = 256 * 1024;
const FONT_SIZE: f32 = 12.5;

#[derive(Default)]
struct Highlighter;

impl ComputerMut<&str, LayoutJob> for Highlighter {
    fn compute(&mut self, text: &str) -> LayoutJob {
        highlight(text)
    }
}

pub fn http_layouter(ui: &egui::Ui, text: &str, wrap_width: f32) -> Arc<egui::Galley> {
    let mut job = ui.memory_mut(|m| {
        m.caches
            .cache::<FrameCache<LayoutJob, Highlighter>>()
            .get(text)
    });
    job.wrap.max_width = wrap_width;
    job.wrap.break_anywhere = true;
    ui.fonts(|f| f.layout_job(job))
}

fn put(job: &mut LayoutJob, text: &str, color: Color32) {
    if text.is_empty() {
        return;
    }
    // Intruder position markers stand out wherever they appear.
    for (i, part) in text.split('§').enumerate() {
        if i > 0 {
            let mut marker = TextFormat::simple(FontId::monospace(FONT_SIZE), ACCENT_ORANGE);
            marker.background = tint(ACCENT_ORANGE);
            job.append("§", 0.0, marker);
        }
        if !part.is_empty() {
            job.append(
                part,
                0.0,
                TextFormat::simple(FontId::monospace(FONT_SIZE), color),
            );
        }
    }
}

fn highlight(text: &str) -> LayoutJob {
    let mut job = LayoutJob::default();
    if text.len() > MAX_HIGHLIGHT_BYTES {
        put(&mut job, text, TEXT_1);
        return job;
    }

    let mut in_body = false;
    for (index, raw) in text.split_inclusive('\n').enumerate() {
        let line = raw.trim_end_matches(['\r', '\n']);
        if in_body {
            body_line(&mut job, line);
        } else if line.is_empty() {
            in_body = true;
        } else if index == 0 && is_start_line(line) {
            start_line(&mut job, line);
        } else if let Some((name, value)) = line.split_once(':') {
            put(&mut job, name, SYNTAX_KEY);
            put(&mut job, ":", TEXT_2);
            put(&mut job, value, SYNTAX_VAL);
        } else {
            body_line(&mut job, line);
        }
        put(&mut job, &raw[line.len()..], TEXT_2);
    }
    job
}

fn is_start_line(line: &str) -> bool {
    line.starts_with("HTTP/")
        || line
            .split_once(' ')
            .is_some_and(|(method, _)| method.chars().all(|c| c.is_ascii_uppercase()))
}

fn start_line(job: &mut LayoutJob, line: &str) {
    let is_response = line.starts_with("HTTP/");
    for (i, part) in line.split_inclusive(' ').enumerate() {
        let word = part.trim_end();
        let color = match (is_response, i) {
            (true, 0) => TEXT_2,
            (true, 1) => status_color(word.parse().unwrap_or(0)),
            (false, 0) => method_color(word),
            (false, _) if word.starts_with("HTTP/") => TEXT_2,
            _ => TEXT_0,
        };
        put(job, part, color);
    }
}

fn body_line(job: &mut LayoutJob, line: &str) {
    let trimmed = line.trim_start();
    if trimmed.starts_with('<') {
        markup_line(job, line);
    } else if trimmed.starts_with(['{', '[', '"', '}', ']']) || line.contains("\":") {
        json_line(job, line);
    } else if line.contains('=') && !line.contains(' ') {
        form_line(job, line);
    } else {
        put(job, line, TEXT_1);
    }
}

fn form_line(job: &mut LayoutJob, line: &str) {
    for (i, pair) in line.split('&').enumerate() {
        if i > 0 {
            put(job, "&", TEXT_2);
        }
        match pair.split_once('=') {
            Some((key, value)) => {
                put(job, key, SYNTAX_KEY);
                put(job, "=", TEXT_2);
                put(job, value, SYNTAX_VAL);
            }
            None => put(job, pair, SYNTAX_VAL),
        }
    }
}

fn markup_line(job: &mut LayoutJob, line: &str) {
    for part in line.split_inclusive('>') {
        match part.find('<') {
            Some(at) => {
                put(job, &part[..at], TEXT_1);
                put(job, &part[at..], SYNTAX_KEY);
            }
            None => put(job, part, TEXT_1),
        }
    }
}

fn json_line(job: &mut LayoutJob, line: &str) {
    let mut rest = line;
    while let Some(first) = rest.chars().next() {
        let (len, color) = if first == '"' {
            let len = string_end(rest);
            let is_key = rest[len..].trim_start().starts_with(':');
            (len, if is_key { SYNTAX_KEY } else { SYNTAX_STRING })
        } else {
            let len = rest.find('"').unwrap_or(rest.len());
            let token = rest[..len].trim_matches(|c: char| " \t:,[]{}".contains(c));
            (
                len,
                if token.is_empty() {
                    TEXT_2
                } else {
                    SYNTAX_NUMBER
                },
            )
        };
        put(job, &rest[..len], color);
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
        ] {
            assert_eq!(highlight(text).text, text);
        }
    }

    #[test]
    fn json_keys_and_values_differ() {
        let job = highlight("HTTP/1.1 200 OK\n\n{\"id\": \"x\"}");
        let color_of = |needle: &str| {
            job.sections
                .iter()
                .find(|s| &job.text[s.byte_range.clone()] == needle)
                .map(|s| s.format.color)
        };
        assert_eq!(color_of("\"id\""), Some(SYNTAX_KEY));
        assert_eq!(color_of("\"x\""), Some(SYNTAX_STRING));
    }
}
