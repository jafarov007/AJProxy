//! Messages with colors, line numbers and marked changes.

use super::*;
use crate::changes::Change;
use crate::ui::syntax::{self, Language, LINE_HEIGHT};

const GUTTER: f32 = 36.0;

/// Lines with a colour behind them, by number from one. The text says what
/// was there before.
#[derive(Clone, Default, PartialEq)]
pub struct Notes(pub std::collections::BTreeMap<usize, (Tone, Option<String>)>);

impl Notes {
    pub fn of(changes: &[Change], tone: Tone) -> Self {
        let mut notes = Self::default();
        for change in changes {
            let note = notes.0.entry(change.line).or_insert((tone, None));
            if !change.old.is_empty() {
                let old = note.1.get_or_insert_with(String::new);
                if !old.is_empty() {
                    old.push_str(", ");
                }
                old.push_str(&change.old);
            }
        }
        notes
    }
}

#[derive(Default)]
struct Differ;

/// What two compared texts are.
#[derive(Clone, Copy, Hash)]
pub enum Compared {
    Request,
    Response,
    Body,
}

impl egui::util::cache::ComputerMut<(&str, &str, Compared), Arc<Vec<Change>>> for Differ {
    fn compute(&mut self, (old, new, what): (&str, &str, Compared)) -> Arc<Vec<Change>> {
        Arc::new(match what {
            Compared::Request => crate::changes::of_request(old, new),
            Compared::Response => crate::changes::of_message(old, new),
            Compared::Body => crate::changes::of_body(old, new, 1),
        })
    }
}

/// Differences between two messages, worked out only when they change.
pub fn changes_between(ui: &Ui, old: &str, new: &str, what: Compared) -> Arc<Vec<Change>> {
    type Cache = egui::util::cache::FrameCache<Arc<Vec<Change>>, Differ>;
    ui.memory_mut(|m| m.caches.cache::<Cache>().get((old, new, what)))
}

/// Number of differing values as a text.
pub fn count_changes(changes: &[Change]) -> String {
    say("{} changed", &[&plural(changes.len(), "value")])
}

pub fn code_view(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    text: &str,
    language: Language,
    notes: &Notes,
) -> Response {
    const LIMIT: usize = 256 * 1024;

    // Laying out megabytes would stall the window.
    let mut shown = text;
    let mut rect = rect;
    if text.len() > LIMIT {
        let end = (0..=LIMIT)
            .rev()
            .find(|i| text.is_char_boundary(*i))
            .unwrap_or(0);
        shown = &text[..end];
        let note = format!(
            "Showing the first {} of {}. Copy and export contain all of it.",
            format_size(LIMIT),
            format_size(text.len())
        );
        let at = rect.min + vec2(12.0, 10.0);
        let height = notice(ui, at, rect.width() - 24.0, icon::INFO, &note, pal().res);
        rect.min.y += height + 12.0;
    }
    code(ui, rect, id, &mut shown, language, notes).response
}

pub fn code_edit(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    text: &mut dyn egui::TextBuffer,
    language: Language,
    notes: &Notes,
) -> egui::text_edit::TextEditOutput {
    code(ui, rect, id, text, language, notes)
}

fn code(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    buffer: &mut dyn egui::TextBuffer,
    language: Language,
    notes: &Notes,
) -> egui::text_edit::TextEditOutput {
    place(ui, rect, id, |ui| {
        ScrollArea::vertical()
            .id_source(id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let inner = Rect::from_min_max(
                    ui.max_rect().min + vec2(18.0 + GUTTER, 8.0),
                    pos2(ui.max_rect().right() - 14.0, f32::INFINITY),
                );
                let behind = ui.painter().add(Shape::Noop);
                let mut child = ui.child_ui(inner, Layout::top_down(Align::Min));
                let mut layouter =
                    |ui: &Ui, text: &str, width: f32| syntax::layouter(ui, text, language, width);
                let output = TextEdit::multiline(buffer)
                    .id_source(id)
                    .font(font(W::Mono, 12.5))
                    .frame(false)
                    .margin(egui::Margin::ZERO)
                    .layouter(&mut layouter)
                    .desired_width(inner.width())
                    .min_size(vec2(0.0, rect.height() - 16.0))
                    .show(&mut child);
                let marks = lines(ui, rect, &output, notes);
                ui.painter().set(behind, Shape::Vec(marks));
                let used = Rect::from_min_max(
                    ui.max_rect().min,
                    pos2(rect.right(), child.min_rect().bottom() + 8.0),
                );
                ui.allocate_rect(used, Sense::hover());
                output
            })
            .inner
    })
}

/// Paints the line numbers and notes, and returns what belongs behind.
fn lines(
    ui: &Ui,
    rect: Rect,
    output: &egui::text_edit::TextEditOutput,
    notes: &Notes,
) -> Vec<Shape> {
    let p = pal();
    let clip = ui.clip_rect().expand(LINE_HEIGHT);
    let mut behind = vec![];
    let mut line = 1;
    let mut starts = true;
    let last = output.galley.rows.len() - 1;
    for (index, row) in output.galley.rows.iter().enumerate() {
        let y = Rangef::new(row.rect.top(), row.rect.bottom());
        // Without any text the row is lower than a line.
        let height = y.span().max(LINE_HEIGHT);
        let y = Rangef::new(
            y.min + output.galley_pos.y,
            y.min + output.galley_pos.y + height,
        );
        let is_visible = y.max > clip.top() && y.min < clip.bottom();
        let note = notes.0.get(&line);
        if let (true, Some((tone, was))) = (is_visible, note) {
            let band = Rect::from_x_y_ranges(rect.x_range(), y);
            behind.push(Shape::rect_filled(band, Rounding::ZERO, tone.fill()));
            if let (true, Some(was)) = (row.ends_with_newline || index == last, was) {
                was_note(
                    ui,
                    pos2(output.galley_pos.x + row.rect.right() + 18.0, y.center()),
                    was,
                );
            }
        }
        if starts && is_visible {
            ui.painter().text(
                pos2(output.galley_pos.x - 14.0, y.center()),
                Align2::RIGHT_CENTER,
                line,
                font(W::Mono, 11.0),
                p.t2,
            );
        }
        starts = row.ends_with_newline;
        if starts {
            line += 1;
        }
    }
    behind
}

/// `was` with the old value crossed out.
fn was_note(ui: &Ui, at: Pos2, old: &str) {
    let p = pal();
    if old.is_empty() {
        return;
    }
    let mut job = egui::text::LayoutJob::default();
    let plain = egui::TextFormat::simple(font(W::Regular, 12.0), p.t2);
    job.append(&say("was {}", &[&""]), 0.0, plain);
    let mut crossed = egui::TextFormat::simple(font(W::Mono, 12.0), p.t2);
    crossed.strikethrough = Stroke::new(1.0_f32, p.t2);
    let old: String = old.chars().take(60).collect();
    job.append(&old, 0.0, crossed);
    let galley = ui.fonts(|f| f.layout_job(job));
    ui.painter()
        .galley(pos2(at.x, at.y - galley.size().y / 2.0), galley, p.t2);
}
