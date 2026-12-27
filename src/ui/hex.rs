//! Shows and changes bytes. Click a byte and type its two digits, or click
//! its letter on the right and type text.

use super::kit::*;
use egui::{pos2, vec2, Align, Event, Key, Pos2, Rect, Rounding, Sense, Ui};

const ROW: f32 = 19.5;

#[derive(Clone, Copy, Default, PartialEq)]
struct Cursor {
    at: usize,
    /// The first of two digits was typed.
    half: bool,
    in_text: bool,
}

/// As many bytes as fit with their offset, two digits and a letter each, and
/// the gaps between them.
fn bytes_per_row(digit: f32, width: f32) -> usize {
    let fits = |n: &usize| digit * (9 + n * 4 + n / 8) as f32 <= width - 28.0;
    [16, 8].into_iter().find(fits).unwrap_or(4)
}

/// The room that all bytes need.
pub fn hex_height(ui: &Ui, width: f32, count: usize) -> f32 {
    let digit = ui.fonts(|f| f.glyph_width(&font(W::Mono, 12.5), '0'));
    count.div_ceil(bytes_per_row(digit, width)).max(1) as f32 * ROW + 16.0
}

/// Returns whether the bytes changed.
pub fn hex_edit(ui: &mut Ui, rect: Rect, id: &str, bytes: &mut Vec<u8>, editable: bool) -> bool {
    let p = pal();
    let id = ui.id().with(id);
    let focus = ui.interact(rect, id, Sense::click());
    let has_focus = editable && focus.has_focus();
    let mut cursor: Cursor = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    cursor.at = cursor.at.min(bytes.len());
    let before = cursor;
    let mono = font(W::Mono, 12.5);
    let digit = ui.fonts(|f| f.glyph_width(&mono, '0'));
    let left = rect.left() + 18.0;
    let hex_x = left + digit * 8.0;
    let per_row = bytes_per_row(digit, rect.width());
    let changed = has_focus && keys(ui, bytes, &mut cursor, per_row);
    let hex_at = |i: usize| hex_x + (i * 3 + i / 8) as f32 * digit;
    let text_x = hex_at(per_row) + digit;
    let area = Rect::from_min_max(pos2(rect.left(), rect.top() + 8.0), rect.max);
    // One more place at the end to add bytes.
    let count = (bytes.len() + usize::from(editable))
        .div_ceil(per_row)
        .max(1);
    let show = (cursor != before).then_some(cursor.at / per_row);
    let offset = rows_to(
        ui,
        &format!("{id:?}"),
        area,
        ROW,
        count,
        show,
        |ui, row, line| {
            let start = row * per_row;
            let part = &bytes[start.min(bytes.len())..(start + per_row).min(bytes.len())];
            let painter = ui.painter().clone();
            let draw = |x: f32, text: String, color| {
                let galley = painter.layout_no_wrap(text, mono.clone(), color);
                painter.galley(
                    pos2(x, line.center().y - galley.size().y / 2.0),
                    galley,
                    color,
                );
            };
            if has_focus && cursor.at / per_row == row {
                let i = cursor.at % per_row;
                let mark = |x: f32, width: f32| {
                    Rect::from_min_size(
                        pos2(x - 1.0, line.top() + 1.0),
                        vec2(width + 2.0, ROW - 2.0),
                    )
                };
                let (own, other) = (
                    mark(hex_at(i), digit * 2.0),
                    mark(text_x + i as f32 * digit, digit),
                );
                let (own, other) = if cursor.in_text {
                    (other, own)
                } else {
                    (own, other)
                };
                painter.rect_filled(other, Rounding::same(2.0), p.raise);
                painter.rect_filled(own, Rounding::same(2.0), p.sel);
                let line = egui::Stroke::new(1.0_f32, p.res);
                painter.rect_stroke(own, Rounding::same(2.0), line);
            }
            draw(left, format!("{start:06x}"), p.t2);
            for (i, byte) in part.iter().enumerate() {
                let color = if *byte == 0 { p.t2 } else { p.t0 };
                draw(hex_at(i), format!("{byte:02x}"), color);
                let is_text = byte.is_ascii_graphic() || *byte == b' ';
                let (letter, color) = if is_text {
                    (*byte as char, p.t1)
                } else {
                    ('.', p.t2)
                };
                draw(text_x + i as f32 * digit, letter.to_string(), color);
            }
        },
    );
    if focus.clicked() && editable {
        focus.request_focus();
        let clicked = |at: Pos2| {
            let row = ((at.y - area.top() + offset) / ROW).max(0.0) as usize;
            let in_text = at.x >= text_x - digit;
            let column = match in_text {
                true => ((at.x - text_x) / digit).max(0.0) as usize,
                false => (0..per_row)
                    .rev()
                    .find(|i| at.x >= hex_at(*i) - digit / 2.0)
                    .unwrap_or(0),
            };
            Cursor {
                at: (row * per_row + column.min(per_row - 1)).min(bytes.len()),
                half: false,
                in_text,
            }
        };
        if let Some(at) = focus.interact_pointer_pos() {
            cursor = clicked(at);
        }
    }
    if bytes.is_empty() && !has_focus {
        let hint = if editable {
            "No bytes. Click here and type."
        } else {
            "No bytes."
        };
        let line = Rect::from_min_size(pos2(hex_x, area.top()), vec2(300.0, ROW));
        cell(ui, line, Align::Min, hint, font(W::Regular, 13.0), p.t2);
    }
    ui.data_mut(|d| d.insert_temp(id, cursor));
    changed
}

fn keys(ui: &mut Ui, bytes: &mut Vec<u8>, cursor: &mut Cursor, per_row: usize) -> bool {
    let id = ui.memory(|m| m.focused());
    if let Some(id) = id {
        // Tab still leaves, everything else belongs to the bytes.
        let filter = egui::EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
    }
    let mut changed = false;
    for event in ui.input(|i| i.events.clone()) {
        changed |= match event {
            Event::Text(text) => type_text(bytes, cursor, &text),
            Event::Paste(text) => paste(bytes, cursor, &text),
            Event::Copy => {
                ui.output_mut(|o| o.copied_text = hex::encode(&bytes));
                false
            }
            Event::Key {
                key, pressed: true, ..
            } => press(bytes, cursor, key, per_row),
            _ => false,
        };
    }
    changed
}

fn type_text(bytes: &mut Vec<u8>, cursor: &mut Cursor, text: &str) -> bool {
    let mut changed = false;
    for letter in text.chars() {
        if cursor.in_text {
            let mut buffer = [0; 4];
            for byte in letter.encode_utf8(&mut buffer).bytes() {
                set(bytes, cursor.at, byte);
                cursor.at += 1;
            }
            changed = true;
        } else if let Some(digit) = letter.to_digit(16) {
            let digit = digit as u8;
            let old = bytes.get(cursor.at).copied().unwrap_or(0);
            if cursor.half {
                set(bytes, cursor.at, old & 0xf0 | digit);
                cursor.at += 1;
            } else {
                set(bytes, cursor.at, digit << 4 | old & 0x0f);
            }
            cursor.half = !cursor.half;
            changed = true;
        }
    }
    changed
}

fn set(bytes: &mut Vec<u8>, at: usize, byte: u8) {
    match bytes.get_mut(at) {
        Some(old) => *old = byte,
        None => bytes.push(byte),
    }
}

/// Inserts hex digits, or the text itself if it is something else.
fn paste(bytes: &mut Vec<u8>, cursor: &mut Cursor, text: &str) -> bool {
    let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let new = match hex::decode(&digits) {
        Ok(new) if !cursor.in_text => new,
        _ => text.as_bytes().to_vec(),
    };
    let at = cursor.at;
    cursor.at += new.len();
    cursor.half = false;
    bytes.splice(at..at, new);
    true
}

fn press(bytes: &mut Vec<u8>, cursor: &mut Cursor, key: Key, per_row: usize) -> bool {
    let at = cursor.at;
    match key {
        Key::ArrowLeft => cursor.at = at.saturating_sub(1),
        Key::ArrowRight => cursor.at = (at + 1).min(bytes.len()),
        Key::ArrowUp => cursor.at = at.checked_sub(per_row).unwrap_or(at),
        Key::ArrowDown => cursor.at = (at + per_row).min(bytes.len()),
        Key::Home => cursor.at = at / per_row * per_row,
        Key::End => cursor.at = (at / per_row * per_row + per_row - 1).min(bytes.len()),
        Key::Insert => {
            bytes.insert(at, 0);
            cursor.half = false;
            return true;
        }
        Key::Delete if at < bytes.len() => {
            bytes.remove(at);
            cursor.half = false;
            return true;
        }
        Key::Backspace if at > 0 => {
            cursor.at -= 1;
            bytes.remove(at - 1);
            cursor.half = false;
            return true;
        }
        // Typed digits arrive as a key, too, and must not end a byte.
        _ => return false,
    }
    cursor.half = false;
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_replace_and_append() {
        let mut bytes = vec![0x11, 0x22];
        let mut cursor = Cursor {
            at: 1,
            ..Default::default()
        };
        assert!(type_text(&mut bytes, &mut cursor, "f"));
        assert_eq!(bytes, [0x11, 0xf2]);
        type_text(&mut bytes, &mut cursor, "0aB");
        assert_eq!(bytes, [0x11, 0xf0, 0xab]);
        assert_eq!(cursor.at, 3);
        assert!(!type_text(&mut bytes, &mut cursor, "xyz"));
        // Every digit arrives as a key as well.
        press(&mut bytes, &mut cursor, Key::A, 16);
        type_text(&mut bytes, &mut cursor, "a");
        press(&mut bytes, &mut cursor, Key::Num1, 16);
        type_text(&mut bytes, &mut cursor, "1");
        assert_eq!(bytes, [0x11, 0xf0, 0xab, 0xa1]);
    }

    #[test]
    fn bytes_can_be_inserted_and_removed() {
        let mut bytes = b"abc".to_vec();
        let mut cursor = Cursor {
            at: 1,
            ..Default::default()
        };
        press(&mut bytes, &mut cursor, Key::Delete, 16);
        assert_eq!(bytes, b"ac");
        press(&mut bytes, &mut cursor, Key::Backspace, 16);
        assert_eq!((bytes.as_slice(), cursor.at), (&b"c"[..], 0));
        paste(&mut bytes, &mut cursor, "61 62");
        assert_eq!(bytes, b"abc");
        cursor.in_text = true;
        paste(&mut bytes, &mut cursor, "61");
        assert_eq!(bytes, b"ab61c");
    }
}
