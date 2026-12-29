use std::sync::Arc;

use egui::text::LayoutJob;
use egui::{
    pos2, vec2, Align, CursorIcon, Rect, Rounding, ScrollArea, Sense, Stroke, TextFormat, Ui,
};

use super::kit::*;
use super::syntax::Language;
use crate::codec::json;
use crate::comparer::{self, Diff, Side};
use crate::models::*;

const ROW: f32 = 27.0;
const LINE: f32 = 19.5;
/// Where the text starts in a pane.
const TEXT_LEFT: f32 = 50.0;

pub fn render(ui: &mut Ui, rect: Rect, state: &mut ComparerState, entries: &[Arc<HttpEntry>]) {
    let is_empty = state.left_text.is_empty() && state.right_text.is_empty();
    let diff = difference(state);
    let gap = pal().gap;
    let parts = split_y(rect, &[52.0, 0.0], gap);
    pane(ui, parts[0], "summary", |ui| {
        summary(ui, parts[0], state, &diff, is_empty)
    });

    if state.is_editing || state.left_text.is_empty() || state.right_text.is_empty() {
        let panes = split_x(parts[1], &[0.0, 0.0], gap_x());
        let was_missing = state.left_text.is_empty() || state.right_text.is_empty();
        let before = state.left_text.len() + state.right_text.len();
        for (side, at) in panes[..2].iter().copied().enumerate() {
            pane(ui, at, ("side", side), |ui| {
                let rest = side_header(ui, at, state, entries, side);
                let text = [&mut state.left_text, &mut state.right_text];
                let id = ["comparer_left", "comparer_right"][side];
                let is_blank = text[side].is_empty();
                let [left, right] = text;
                let text = if side == 0 { left } else { right };
                code_edit(ui, rest, id, text, Language::Plain, &Notes::default());
                if is_blank {
                    let at = rest.min + vec2(54.0, 9.0);
                    let hint = "Paste a text here or choose a message above.";
                    paragraph(ui, at, rest.width() - 70.0, hint, 12.5, pal().t2);
                }
            });
        }
        // Both texts are there after pasting, so show what differs.
        let pasted = state.left_text.len() + state.right_text.len() > before + 1;
        let is_complete = !state.left_text.is_empty() && !state.right_text.is_empty();
        if was_missing && pasted && is_complete {
            state.is_editing = false;
        }
        return;
    }

    let panes = split_x(parts[1], &[0.0, 0.0, 26.0], gap_x());
    let view = View::new(ui, &diff, state.show_diff_only, panes[0].width());
    let id = ui.id().with("comparer_offset");
    let mut offset: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
    let height = panes[0].height() - 40.0;
    if std::mem::take(&mut state.jump) {
        if let Some(place) = diff.places.get(state.place) {
            let row = view.rows.partition_point(|row| row < place);
            let last = (view.height() - height).max(0.0);
            offset = (view.tops[row] - height / 3.0).clamp(0.0, last);
        }
    }
    let before = offset;
    for (side, at) in panes[..2].iter().copied().enumerate() {
        pane(ui, at, ("side", side), |ui| {
            let rest = side_header(ui, at, state, entries, side);
            let is_hex = state.diff_mode == DiffMode::Bytes;
            let current = diff.places.get(state.place).copied();
            let new = lines(ui, rest, side, &diff, &view, before, is_hex, current);
            if new != before {
                offset = new;
            }
        });
    }
    pane(ui, panes[2], "minimap", |ui| {
        if let Some(new) = minimap(ui, panes[2], &diff, &view, offset, height) {
            offset = new;
        }
    });
    if offset != before {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(id, offset));
}

fn difference(state: &mut ComparerState) -> Arc<Diff> {
    let key = egui::util::hash((
        &state.left_text,
        &state.right_text,
        state.diff_mode,
        state.ignore_case,
        state.ignore_whitespace,
    ));
    match &state.cache {
        Some((old, diff)) if *old == key => diff.clone(),
        _ => {
            let diff = Arc::new(comparer::compute_diff(state));
            state.cache = Some((key, diff.clone()));
            state.place = 0;
            diff
        }
    }
}

fn summary(ui: &mut Ui, rect: Rect, state: &mut ComparerState, diff: &Diff, is_empty: bool) {
    let p = pal();
    let left = Rect::from_min_max(rect.min + vec2(18.0, 0.0), rect.max);
    flow(ui, left, 7.0, |ui| {
        if is_empty {
            muted(ui, "Two texts, side by side");
            return;
        }
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut job = LayoutJob::simple_singleline(
            format!("{:.1}", diff.similarity),
            font(W::Number, 25.0),
            p.t0,
        );
        job.sections[0].format.extra_letter_spacing = -0.5;
        let number = ui.fonts(|f| f.layout_job(job));
        let ascent = number.rows[0].glyphs.first().map_or(0.0, |g| g.ascent);
        let unit = layout(ui, "% similar", font(W::Wide, 14.0), p.t1);
        let unit_ascent = unit.rows[0].glyphs.first().map_or(0.0, |g| g.ascent);
        let size = vec2(number.size().x + 3.0 + unit.size().x, number.size().y);
        let (at, _) = ui.allocate_exact_size(size, Sense::hover());
        let x = at.left() + number.size().x + 3.0;
        ui.painter().galley(at.min, number, p.t0);
        ui.painter()
            .galley(pos2(x, at.top() + ascent - unit_ascent), unit, p.t1);
        ui.add_space(21.0);
        let count = diff.places.len();
        let text = if count == 1 {
            "{} differs"
        } else {
            "{} differ"
        };
        muted(ui, say(text, &[&plural(count, "place")]));
        if count == 0 || state.is_editing {
            return;
        }
        ui.add_space(11.0);
        ui.spacing_mut().item_spacing.x = 7.0;
        let place = state.place.min(count - 1);
        let up = ui.add(icon_btn(icon::ARROW_UP).small());
        if up.hint("Previous difference").clicked() {
            (state.place, state.jump) = ((place + count - 1) % count, true);
        }
        strong(ui, say("{} of {}", &[&(place + 1), &count]));
        let down = ui.add(icon_btn(icon::ARROW_DOWN).small());
        if down.hint("Next difference").clicked() {
            (state.place, state.jump) = ((place + 1) % count, true);
        }
    });
    let right = Rect::from_min_max(rect.min, rect.max - vec2(10.0, 0.0));
    flow_right(ui, right, 7.0, |ui| {
        let clear = ui.add(icon_btn(icon::ERASER).ghost());
        if clear.hint("Clear both sides").clicked() {
            let new = ComparerState::default();
            (state.left_text, state.right_text) = (new.left_text, new.right_text);
            (state.left_label, state.right_label) = (new.left_label, new.right_label);
            state.is_editing = true;
        }
        let swap = ui.add(icon_btn(icon::ARROWS_LEFT_RIGHT).ghost());
        if swap.hint("Swap sides").clicked() {
            std::mem::swap(&mut state.left_text, &mut state.right_text);
            std::mem::swap(&mut state.left_label, &mut state.right_label);
        }
        let modes = [
            (DiffMode::Words, "Words"),
            (DiffMode::Lines, "Lines"),
            (DiffMode::Bytes, "Bytes"),
        ];
        seg(ui, &mut state.diff_mode, &modes, false);
        ui.add_space(8.0);
        check(ui, &mut state.ignore_whitespace, "Ignore whitespace");
        ui.add_space(8.0);
        check(ui, &mut state.ignore_case, "Ignore case");
        ui.add_space(8.0);
        check(ui, &mut state.show_diff_only, "Only differences");
    });
}

fn side_header(
    ui: &mut Ui,
    rect: Rect,
    state: &mut ComparerState,
    entries: &[Arc<HttpEntry>],
    side: usize,
) -> Rect {
    let (title, tone) = [("Original", Tone::Request), ("Changed", Tone::Response)][side];
    header(ui, rect, title, tone, |ui| {
        let ComparerState {
            left_text,
            right_text,
            left_label,
            right_label,
            search,
            is_editing,
            ..
        } = state;
        let has_both = !left_text.is_empty() && !right_text.is_empty();
        let (text, label) = match side {
            0 => (left_text, left_label),
            _ => (right_text, right_label),
        };
        let title = label.clone();
        pick(ui, ("source", side), &title, None, true, |ui| {
            field(300.0)
                .search()
                .small()
                .hint("Number, host or path")
                .show(ui, search);
            ui.add_space(4.0);
            let query = search.trim().to_lowercase();
            let fits = |e: &&Arc<HttpEntry>| {
                query.is_empty()
                    || e.id.to_string().starts_with(&query)
                    || format!("{}{}", e.host, e.path)
                        .to_lowercase()
                        .contains(&query)
            };
            let mut chosen = None;
            // The number that was typed comes before paths that contain it.
            let mut found: Vec<_> = entries.iter().rev().filter(fits).take(200).collect();
            found.sort_by_key(|e| e.id.to_string() != query);
            for entry in found.into_iter().take(7) {
                for (kind, is_response) in [("Response", true), ("Request", false)] {
                    if is_response && entry.status_code == 0 {
                        continue;
                    }
                    let name = format!("{kind} {}", entry.id);
                    let path: String = entry.path.chars().take(40).collect();
                    if item(ui, &format!("{}   {path}", t(&name)), *label == name) {
                        chosen = Some((name, entry.clone(), is_response));
                    }
                }
            }
            if let Some((name, entry, is_response)) = chosen {
                let raw = match is_response {
                    true => entry.raw_response(),
                    false => entry.raw_request(),
                };
                *text = json::indent_message(&raw).unwrap_or(raw);
                *label = name;
                search.clear();
            }
        });
        muted(
            ui,
            format!("{} characters", thousands(text.chars().count())),
        );
        if has_both {
            let button = ui.add(
                icon_btn(icon::PENCIL_SIMPLE)
                    .small()
                    .ghost()
                    .on(*is_editing),
            );
            let hint = if *is_editing {
                "Show the differences"
            } else {
                "Edit the texts"
            };
            if button.hint(hint).clicked() {
                *is_editing = !*is_editing;
            }
        }
    })
}

/// The visible rows and where they stand. Long lines take several.
struct View {
    rows: Vec<usize>,
    tops: Vec<f32>,
    columns: usize,
}

impl View {
    fn new(ui: &Ui, diff: &Diff, only_changed: bool, width: f32) -> Self {
        let char_width = ui.fonts(|f| f.glyph_width(&font(W::Mono, 12.5), '0'));
        let columns = (((width - TEXT_LEFT - 20.0) / char_width) as usize).max(10);
        let mut view = Self {
            rows: vec![],
            tops: vec![0.0],
            columns,
        };
        let mut top = 0.0;
        for (index, row) in diff.rows.iter().enumerate() {
            if only_changed && row.is_same {
                continue;
            }
            // Bytes are a good measure, and exact for almost every message.
            let longest = row.sides.iter().flatten().map(|s| s.text.len()).max();
            let extra = longest.unwrap_or(0).saturating_sub(1) / columns;
            top += ROW + extra as f32 * LINE;
            view.rows.push(index);
            view.tops.push(top);
        }
        view
    }

    fn height(&self) -> f32 {
        self.tops[self.rows.len()] + 16.0
    }
}

/// Paints one side and returns how far it is scrolled.
#[allow(clippy::too_many_arguments)]
fn lines(
    ui: &mut Ui,
    rect: Rect,
    side: usize,
    diff: &Diff,
    view: &View,
    offset: f32,
    is_hex: bool,
    current: Option<usize>,
) -> f32 {
    let p = pal();
    let tone = [Tone::Request, Tone::Response][side];
    place(ui, rect, ("lines", side), |ui| {
        ScrollArea::vertical()
            .id_source(("lines", side))
            .auto_shrink([false, false])
            .vertical_scroll_offset(offset)
            .show_viewport(ui, |ui, visible| {
                ui.set_height(view.height());
                let origin = ui.max_rect().top() + 8.0;
                let first = view.tops.partition_point(|top| *top < visible.top() - 8.0);
                for i in first.saturating_sub(1)..view.rows.len() {
                    if view.tops[i] > visible.bottom() {
                        break;
                    }
                    let row = &diff.rows[view.rows[i]];
                    let at = Rect::from_min_max(
                        pos2(rect.left(), origin + view.tops[i]),
                        pos2(rect.right(), origin + view.tops[i + 1]),
                    );
                    let Some(text) = &row.sides[side] else {
                        gap(ui, at);
                        continue;
                    };
                    if !row.is_same {
                        ui.painter().rect_filled(at, Rounding::ZERO, tone.fill());
                    }
                    if current == Some(view.rows[i]) {
                        let bar = Rect::from_min_size(at.min, vec2(3.0, at.height()));
                        ui.painter().rect_filled(bar, Rounding::ZERO, tone.color());
                    }
                    let number = Rect::from_min_size(at.min + vec2(4.0, 0.0), vec2(32.0, ROW));
                    let name = match is_hex {
                        true => format!("{:04x}", text.number),
                        false => text.number.to_string(),
                    };
                    cell(ui, number, Align::Max, &name, font(W::Mono, 11.0), p.t2);
                    let galley = ui.fonts(|f| {
                        f.layout_job(job(text, row.is_same, tone, view.columns, is_hex))
                    });
                    let y = at.top() + (ROW - LINE) / 2.0;
                    ui.painter()
                        .galley(pos2(at.left() + TEXT_LEFT, y), galley, p.t1);
                }
            })
            .state
            .offset
            .y
    })
}

fn job(side: &Side, is_same: bool, tone: Tone, columns: usize, is_hex: bool) -> LayoutJob {
    let p = pal();
    // Bytes have to stay in their columns.
    let room = if is_hex { 0.0 } else { 2.0 };
    let color = if is_same { p.t1 } else { p.t0 };
    let mut job = LayoutJob::default();
    let mut put = |text: &str, space: f32, marked: bool| {
        let mut format = TextFormat::simple(font(W::Mono, 12.5), if marked { p.on } else { color });
        format.line_height = Some(LINE);
        if marked {
            format.background = tone.color();
        }
        job.append(text, space, format);
    };
    let mut at = 0;
    for mark in &side.marks {
        put(
            &side.text[at..mark.start],
            if at > 0 { room } else { 0.0 },
            false,
        );
        put(&side.text[mark.clone()], room, true);
        at = mark.end;
    }
    put(&side.text[at..], if at > 0 { room } else { 0.0 }, false);
    // A little more than the columns, for the space around marks.
    job.wrap.max_width = columns as f32 * 7.5 + 14.0;
    job.wrap.break_anywhere = true;
    job
}

/// The other side has a line here that this one lacks.
fn gap(ui: &Ui, rect: Rect) {
    const STEP: f32 = 9.9;
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let line = Stroke::new(1.0_f32, pal().line);
    let height = rect.height();
    let first = ((rect.left() + rect.top()) / STEP).floor() * STEP - rect.top();
    let count = ((rect.width() + height) / STEP) as usize + 2;
    for i in 0..count {
        let x = first + i as f32 * STEP;
        painter.line_segment([pos2(x, rect.top()), pos2(x - height, rect.bottom())], line);
    }
}

/// All rows at a glance. Returns where a click wants to go.
fn minimap(
    ui: &mut Ui,
    rect: Rect,
    diff: &Diff,
    view: &View,
    offset: f32,
    height: f32,
) -> Option<f32> {
    let p = pal();
    let count = view.rows.len();
    let top = rect.top() + 50.0;
    let step = ((rect.bottom() - 14.0 - top) / count.max(1) as f32).min(9.0);
    let size = (step - 2.0).clamp(1.5, 7.0);
    for (i, row) in view.rows.iter().enumerate() {
        let row = &diff.rows[*row];
        let y = top + i as f32 * step;
        if row.is_same {
            if step > 3.0 {
                let line = Rect::from_min_size(pos2(rect.left() + 7.0, y + 2.0), vec2(12.0, 2.0));
                ui.painter().rect_filled(line, Rounding::ZERO, p.line2);
            }
            continue;
        }
        for (side, x, color) in [(0, 5.0, p.req), (1, 14.0, p.res)] {
            if row.sides[side].is_some() {
                let block = Rect::from_min_size(pos2(rect.left() + x, y), vec2(7.0, size));
                ui.painter().rect_filled(block, Rounding::ZERO, color);
            }
        }
    }
    let row_at = |y: f32| view.tops.partition_point(|top| *top < y).min(count) as f32;
    let first = row_at(offset);
    let last = row_at(offset + height).max(first + 1.0);
    let frame = Rect::from_min_max(
        pos2(rect.left() + 1.5, top + first * step - 6.0),
        pos2(rect.right() - 1.5, top + last * step + 4.0),
    );
    let line = Stroke::new(1.0_f32, p.line2);
    ui.painter().rect_stroke(frame, Rounding::same(3.0), line);

    let response = ui
        .interact(rect, ui.id().with("map"), Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::PointingHand);
    let at = response.interact_pointer_pos()?;
    let row = (((at.y - top) / step).max(0.0) as usize).min(count);
    let end = (view.height() - height).max(0.0);
    Some((view.tops[row] - height / 2.0).clamp(0.0, end))
}
