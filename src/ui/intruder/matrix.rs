//! Every request of an attack as a cell, and answers that look the same.

use super::*;

/// Status and size. No size stands for several ones.
type Key = (u16, Option<usize>);

/// Results with the same status and size, the rare ones first.
pub(super) struct Groups {
    list: Vec<(Key, usize)>,
    /// Statuses whose sizes differ too much to tell them apart.
    mixed: Vec<u16>,
}

impl Groups {
    pub(super) fn new(results: &[AttackResult]) -> Self {
        const MAX_SIZES: usize = 6;
        let mut counts: BTreeMap<u16, BTreeMap<usize, usize>> = BTreeMap::new();
        for result in results {
            let sizes = counts.entry(result.status_code).or_default();
            *sizes.entry(result.length).or_default() += 1;
        }
        let mut list = vec![];
        let mut mixed = vec![];
        for (status, sizes) in counts {
            if sizes.len() > MAX_SIZES {
                mixed.push(status);
                list.push(((status, None), sizes.values().sum()));
            } else {
                list.extend(sizes.into_iter().map(|(size, n)| ((status, Some(size)), n)));
            }
        }
        list.sort_by_key(|(key, count)| (*count, *key));
        Self { list, mixed }
    }

    pub(super) fn key(&self, result: &AttackResult) -> Key {
        let is_mixed = self.mixed.contains(&result.status_code);
        (result.status_code, (!is_mixed).then_some(result.length))
    }

    pub(super) fn rank(&self, result: &AttackResult) -> usize {
        let key = self.key(result);
        self.list
            .iter()
            .position(|(other, _)| *other == key)
            .unwrap_or(0)
    }

    /// The usual answer is grey, so that the others stand out.
    fn color(&self, key: Key) -> egui::Color32 {
        let p = pal();
        let is_usual =
            self.list.len() > 1 && self.list.last().is_some_and(|(last, _)| *last == key);
        match status_class(key.0) {
            _ if is_usual => p.chart[0],
            0 => p.ok,
            class => p.chart[class],
        }
    }
}

/// Places of the requests in the matrix.
struct Grid {
    columns: usize,
    rows: usize,
}

impl Grid {
    pub(super) fn new(plan: &Plan) -> Self {
        let columns = match plan.kind {
            AttackType::ClusterBomb => plan.payloads.last().map_or(1, Vec::len),
            AttackType::Sniper => plan.payloads.iter().map(Vec::len).max().unwrap_or(1),
            _ => 30.min(plan.len()),
        };
        let columns = columns.max(1);
        let rows = match plan.kind {
            AttackType::Sniper => plan.payloads.len(),
            _ => plan.len().div_ceil(columns),
        };
        Self { columns, rows }
    }

    pub(super) fn place(&self, plan: &Plan, index: usize) -> (usize, usize) {
        if plan.kind != AttackType::Sniper {
            return (index % self.columns, index / self.columns);
        }
        let mut left = index;
        for (row, set) in plan.payloads.iter().enumerate() {
            if left < set.len() {
                return (left, row);
            }
            left -= set.len();
        }
        (0, 0)
    }

    pub(super) fn index(&self, plan: &Plan, column: usize, row: usize) -> Option<usize> {
        if plan.kind != AttackType::Sniper {
            return Some(row * self.columns + column).filter(|i| *i < plan.len());
        }
        let before: usize = plan.payloads.iter().take(row).map(Vec::len).sum();
        (column < plan.payloads.get(row)?.len()).then_some(before + column)
    }
}

pub(super) fn matrix(ui: &mut Ui, rect: Rect, state: &mut IntruderState, groups: &Groups) {
    let p = pal();
    let kind = state
        .plan
        .as_ref()
        .map_or(state.attack_type, |plan| plan.kind);
    let title = match kind {
        AttackType::ClusterBomb => "Every combination",
        _ => "Every request",
    };
    let rest = header(ui, rect, title, Tone::Plain, |ui| {
        muted(ui, "Each cell is a request");
    });
    let Some(plan) = state.plan.clone() else {
        let hint = "Mark positions in the request, add payloads and start the attack.";
        return empty(ui, rest, icon::CROSSHAIR, "No attack yet", hint);
    };
    let grid = Grid::new(&plan);
    let small = font(W::Medium, 11.5);
    let row_name = |row: usize| -> String {
        match plan.kind {
            AttackType::Sniper => state.columns.get(row).cloned().unwrap_or_default(),
            AttackType::ClusterBomb if plan.payloads.len() > 1 => {
                let payloads = plan.payloads_of(row * grid.columns);
                let names: Vec<_> = payloads[..payloads.len() - 1]
                    .iter()
                    .map(|p| p.unwrap_or_default())
                    .collect();
                names.join(" | ")
            }
            _ => (row * grid.columns + 1).to_string(),
        }
    };
    let widest = (0..grid.rows.min(200))
        .map(|row| layout(ui, row_name(row), small.clone(), p.t2).size().x)
        .fold(0.0, f32::max);
    let left = rect.left() + 14.0 + (widest + 13.0).clamp(62.0, 150.0);
    let top = rest.top() + 22.0;
    let room = vec2(rect.right() - 21.0 - left, rect.bottom() - 10.0 - top);
    let step = vec2(
        (room.x / grid.columns as f32).clamp(4.0, 17.0),
        (room.y / grid.rows as f32).clamp(if grid.rows > 40 { 5.0 } else { 9.0 }, 15.0),
    );
    let fit = (room.x / step.x) as usize;
    let title = match plan.kind {
        AttackType::ClusterBomb | AttackType::Sniper => {
            let name = match state.set_names.last() {
                Some(name) if plan.kind == AttackType::ClusterBomb => name.as_str(),
                _ => "Payloads",
            };
            let note = if fit < grid.columns {
                ", more to the right"
            } else {
                ""
            };
            format!("{name} 1 to {}{note}", thousands(grid.columns))
        }
        _ => format!(
            "{} in the order they are sent",
            plural(plan.len(), "request")
        ),
    };
    ui.painter().text(
        pos2(left, rest.top() + 9.0),
        Align2::LEFT_CENTER,
        title,
        small.clone(),
        p.t2,
    );

    let by_index: std::collections::HashMap<usize, &AttackResult> =
        state.results.iter().map(|r| (r.id - 1, r)).collect();
    let selected = state.selected.map(|id| grid.place(&plan, id - 1));
    let mut clicked = None;
    let mut hovered = None;
    let area = Rect::from_min_max(pos2(rect.left(), top - 2.0), rect.max - vec2(4.0, 6.0));
    place(ui, area, "cells", |ui| {
        let size = vec2(
            left - rect.left() + grid.columns as f32 * step.x,
            grid.rows as f32 * step.y + 4.0,
        );
        egui::ScrollArea::both()
            .id_source("cells")
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, view| {
                ui.set_min_size(size);
                let origin = ui.max_rect().min + vec2(left - rect.left(), 2.0);
                let start = pos2(left, top) + vec2(0.0, 0.0);
                let first = (view.top() / step.y).max(0.0) as usize;
                let last = ((view.bottom() / step.y).ceil() as usize).min(grid.rows);
                let first_column = (view.left() / step.x).max(0.0) as usize;
                let last_column = (((view.right()) / step.x).ceil() as usize).min(grid.columns);
                let space = Rect::from_min_size(origin, size);
                let response = ui.interact(space, ui.id().with("cell"), Sense::click());
                let at = response.hover_pos().map(|at| {
                    let at = (at - origin) / 1.0;
                    ((at.x / step.x) as usize, (at.y / step.y) as usize)
                });
                let painter = ui.painter().with_clip_rect(
                    ui.clip_rect()
                        .intersect(Rect::everything_right_of(start.x - 3.0)),
                );
                let cell_size = vec2(step.x - 2.0, step.y - 2.0).max(vec2(2.0, 2.0));
                let rounding = Rounding::same(if step.x > 8.0 { 1.5 } else { 0.0 });
                let mut rings = vec![];
                for row in first..last {
                    let y = origin.y + row as f32 * step.y;
                    if step.y >= 11.0 || row % 3 == 0 {
                        let is_on = selected.is_some_and(|(_, r)| r == row);
                        let (weight, color) = if is_on {
                            (W::Semi, p.t0)
                        } else {
                            (W::Medium, p.t2)
                        };
                        let name = layout_cut(ui, &row_name(row), font(weight, 11.5), color, 140.0);
                        let at = pos2(
                            left - 8.0 - name.size().x,
                            y + (step.y - 2.0) / 2.0 - name.size().y / 2.0,
                        );
                        ui.painter().galley(at, name, color);
                    }
                    for column in first_column..last_column {
                        let Some(index) = grid.index(&plan, column, row) else {
                            continue;
                        };
                        let place = Rect::from_min_size(
                            pos2(origin.x + column as f32 * step.x, y),
                            cell_size,
                        );
                        match by_index.get(&index) {
                            Some(result) => {
                                let key = groups.key(result);
                                let mut color = groups.color(key);
                                if groups.list.last().is_some_and(|(last, _)| *last == key) {
                                    color = mix(p.panel, color, 0.55);
                                }
                                if state.hidden.contains(&key) {
                                    color = mix(p.panel, color, 0.3);
                                }
                                painter.rect_filled(place, rounding, color);
                            }
                            None => {
                                let line = Stroke::new(1.0_f32, p.line);
                                painter.rect_stroke(place.shrink(0.5), rounding, line);
                            }
                        }
                        if selected == Some((column, row)) || at == Some((column, row)) {
                            rings.push(place.expand(2.0));
                        }
                        if at == Some((column, row)) {
                            hovered = Some((index, place));
                        }
                    }
                }
                for ring in rings {
                    painter.rect_stroke(ring, Rounding::same(3.0), Stroke::new(2.0_f32, p.t0));
                }
                if response.clicked() {
                    clicked = hovered.map(|(index, _)| index + 1);
                }
            });
    });
    if let Some((index, place)) = hovered {
        let payloads: Vec<_> = plan.payloads_of(index).into_iter().flatten().collect();
        // Stars mark strong text in tips.
        let names = payloads.join(", ").replace('*', "∗");
        let answer = match by_index.get(&index) {
            Some(r) => format!(
                "*{}*, {}, {}",
                status_label(r.status_code),
                format_size(r.length),
                short_duration(r.duration_ms)
            ),
            None => "not sent yet".to_string(),
        };
        let names: String = names.chars().take(80).collect();
        tip(
            ui,
            pos2(place.center().x, place.top() - 6.0),
            Align2::CENTER_BOTTOM,
            &[&format!("*{names}*"), &answer],
        );
    }
    if let Some(id) = clicked.filter(|id| by_index.contains_key(&(id - 1))) {
        state.selected = Some(id);
        state.is_open = true;
        state.scroll_to_selected = true;
    }
}

pub(super) fn groups_pane(ui: &mut Ui, rect: Rect, state: &mut IntruderState, groups: &Groups) {
    let p = pal();
    let rest = header(ui, rect, "Answers that look the same", Tone::Plain, |ui| {
        if ui.available_width() > 54.0 {
            muted(ui, "rare first");
        }
    });
    if groups.list.is_empty() {
        let line = Rect::from_min_size(rest.min + vec2(18.0, 0.0), vec2(rest.width() - 36.0, 40.0));
        let text = "Answers are grouped by status and size, so the odd ones stand out.";
        paragraph(ui, line.min, line.width(), text, 12.0, p.t2);
        return;
    }
    let most = groups.list.last().map_or(1, |(_, count)| *count) as f32;
    let list = Rect::from_min_max(rest.min, pos2(rest.right(), rest.bottom() - 6.0));
    scroll(ui, "answer_groups", list, |ui, space| {
        let mut y = space.top();
        for (i, (key, count)) in groups.list.iter().enumerate() {
            let line = Rect::from_min_size(pos2(space.left(), y), vec2(space.width(), 44.0));
            if i > 0 {
                hline(ui, line.x_range(), y);
            }
            y += 44.0;
            let inner = line.shrink2(vec2(18.0, 0.0));
            status(ui, inner, key.0);
            let size = key.1.map_or("mixed".to_string(), short_size);
            let place = inner.translate(vec2(34.0, 0.0));
            cell(ui, place, Align::Min, &size, font(W::Regular, 12.0), p.t2);
            let mut is_shown = !state.hidden.contains(key);
            let place = Rect::from_min_max(pos2(inner.right() - 15.0, line.top()), inner.max);
            if flow(ui, place, 0.0, |ui| check(ui, &mut is_shown, "")).changed() {
                match is_shown {
                    true => state.hidden.remove(key),
                    false => state.hidden.insert(*key),
                };
            }
            let mut place = inner;
            place.max.x -= 26.0;
            let number = cell(
                ui,
                place,
                Align::Max,
                &thousands(*count),
                font(W::Semi, 13.0),
                p.t0,
            );
            let left = inner.left() + 91.0;
            let room = (number.left().min(inner.right() - 48.0) - 11.0 - left).max(3.0);
            let width = (*count as f32 / most * room).max(3.0);
            let bar = Rect::from_min_size(pos2(left, line.center().y - 5.0), vec2(width, 10.0));
            ui.painter()
                .rect_filled(bar, Rounding::same(1.5), groups.color(*key));
        }
        let at = pos2(space.left() + 18.0, y + 8.0);
        let text = "Uncheck a group to hide it below.";
        y + 16.0 + paragraph(ui, at, space.width() - 36.0, text, 12.0, p.t2)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(id: usize, status_code: u16, length: usize) -> AttackResult {
        AttackResult {
            id,
            payloads: vec![],
            status_code,
            length,
            duration_ms: 1,
            request: Default::default(),
            response: Err(String::new()),
        }
    }

    #[test]
    fn rare_answers_come_first() {
        let mut results: Vec<_> = (1..=9).map(|id| result(id, 401, 198)).collect();
        results.push(result(10, 302, 640));
        let groups = Groups::new(&results);
        assert_eq!(groups.list, [((302, Some(640)), 1), ((401, Some(198)), 9)]);
        // Pages that contain the payload differ in size every time.
        let results: Vec<_> = (1..=20).map(|id| result(id, 200, id)).collect();
        assert_eq!(Groups::new(&results).list, [((200, None), 20)]);
    }

    #[test]
    fn requests_have_their_place_in_the_matrix() {
        let set = |n: usize| (0..n).map(|i| i.to_string()).collect::<Vec<_>>();
        for (kind, columns, rows) in [
            (AttackType::ClusterBomb, 5, 3),
            (AttackType::Sniper, 5, 2),
            (AttackType::Pitchfork, 3, 1),
        ] {
            let plan = Plan {
                kind,
                target: Target::from_url("http://a").unwrap(),
                template: Default::default(),
                payloads: vec![set(3), set(5)],
                url_encode: false,
            };
            let grid = Grid::new(&plan);
            assert_eq!((grid.columns, grid.rows), (columns, rows));
            for index in 0..plan.len() {
                let (column, row) = grid.place(&plan, index);
                assert_eq!(grid.index(&plan, column, row), Some(index));
            }
        }
    }
}
