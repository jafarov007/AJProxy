//! When the traffic came, to pick a part of the time.

use super::*;

/// Requests over time. Dragging over it limits the list to that time.
pub(super) fn time_strip(ui: &mut Ui, rect: Rect, data: &View, filter: &mut FilterState) {
    let p = pal();
    let id = ui.id().with("time_strip");
    let chart = Rect::from_min_max(
        pos2(rect.left() + 18.0, rect.top()),
        pos2(rect.right() - 10.0, rect.top() + 36.0),
    );
    let count = (chart.width() / 8.0) as usize;
    let key = (data.version, count);
    let cached: Option<Arc<Strip>> = ui.data(|d| d.get_temp(id));
    let strip = match cached.filter(|strip| strip.key == key) {
        Some(strip) => strip,
        None => {
            let strip = Arc::new(Strip::new(data.entries, key));
            ui.data_mut(|d| d.insert_temp(id, strip.clone()));
            strip
        }
    };
    let most = strip.bins.iter().map(|b| b.iter().sum::<u32>()).max();
    let most = most.unwrap_or(0).max(4) as f32;
    let opacity = if p.is_light { 0.6 } else { 0.62 };
    stacked(ui, chart, &strip.bins, most, 1.5, opacity);

    let span = (strip.end - strip.start) as f32;
    let to_x = |at: i64| chart.left() + (at - strip.start) as f32 / span * chart.width();
    let to_time = |x: f32| strip.start + ((x - chart.left()) / chart.width() * span) as i64;
    let response = ui
        .interact(chart.expand2(vec2(0.0, 2.0)), id, Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::Text);
    let from = ui.data(|d| d.get_temp::<i64>(id.with("from")));
    if response.drag_started() {
        let at = ui
            .input(|i| i.pointer.press_origin())
            .map_or(0.0, |at| at.x);
        ui.data_mut(|d| d.insert_temp(id.with("from"), to_time(at)));
    } else if let (true, Some(from), Some(at)) =
        (response.dragged(), from, response.interact_pointer_pos())
    {
        let to = to_time(at.x).clamp(strip.start, strip.end);
        // At least one second, so that a click by hand still selects something.
        filter.time = Some((from.min(to), from.max(to).max(from.min(to) + 1000)));
    } else if response.clicked() {
        filter.time = None;
    }

    let label = font(W::Medium, 11.5);
    let y = chart.top() + 45.5;
    let mut right = (clock(strip.end, false), W::Medium, p.t2);
    if let Some((from, to)) = filter.time {
        let (a, b) = (
            to_x(from).clamp(chart.left(), chart.right()),
            to_x(to).clamp(chart.left(), chart.right()),
        );
        let frame =
            Rect::from_x_y_ranges(a..=b.max(a + 2.0), chart.top() - 1.0..=chart.bottom() + 1.0);
        ui.painter()
            .rect_filled(frame, Rounding::ZERO, p.t0.gamma_multiply(0.16));
        for x in [frame.left(), frame.right() - 2.0] {
            block(
                ui,
                Rect::from_min_size(pos2(x, frame.top()), vec2(2.0, frame.height())),
                p.t0,
            );
        }
        right = (
            format!("{} {} {}", clock(from, true), t("to"), clock(to, true)),
            W::Semi,
            p.t0,
        );
    }
    let painter = ui.painter();
    painter.text(
        pos2(chart.left(), y),
        Align2::LEFT_CENTER,
        clock(strip.start, false),
        label.clone(),
        p.t2,
    );
    let hint = match filter.time {
        Some(_) => "Click to show all times again",
        None => "Drag to show only a part of the time",
    };
    painter.text(
        pos2(chart.left() + 332.0, y),
        Align2::CENTER_CENTER,
        t(hint),
        label,
        p.t2,
    );
    painter.text(
        pos2(chart.right(), y),
        Align2::RIGHT_CENTER,
        right.0,
        font(right.1, 11.5),
        right.2,
    );
}

#[derive(Default)]
struct Strip {
    key: (u64, usize),
    start: i64,
    end: i64,
    bins: Vec<Counts>,
}

impl Strip {
    /// Shows the time since the last long pause, as traffic of other days
    /// would leave no room for that of today.
    pub(super) fn new(entries: &[Arc<HttpEntry>], key: (u64, usize)) -> Self {
        const PAUSE: i64 = 30 * 60 * 1000;
        const LEAST: i64 = 5 * 60 * 1000;

        let mut times: Vec<_> = entries
            .iter()
            .filter_map(|e| Some((millis(&e.timestamp)?, status_class(e.status_code))))
            .collect();
        times.sort_unstable();
        let end = times.last().map_or(0, |last| last.0) + 1000;
        let first = (1..times.len())
            .rev()
            .find(|i| times[*i].0 - times[i - 1].0 > PAUSE)
            .unwrap_or(0);
        let start = times
            .get(first)
            .map_or(end, |first| first.0)
            .min(end - LEAST);
        let mut bins = vec![[0; 5]; key.1.max(1)];
        let count = bins.len();
        for (at, class) in &times[first..] {
            let bin = (at - start) * count as i64 / (end - start);
            bins[(bin as usize).min(count - 1)][*class] += 1;
        }
        Self {
            key,
            start,
            end,
            bins,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(time: &str, duration_ms: u64) -> Arc<HttpEntry> {
        Arc::new(HttpEntry {
            timestamp: format!("2026-12-27 {time}"),
            duration_ms,
            status_code: 200,
            ..Default::default()
        })
    }

    #[test]
    fn the_strip_starts_after_the_last_long_pause() {
        let entries = [
            at("08:00:00.000", 1),
            at("10:00:00.000", 1),
            at("10:20:00.000", 1),
        ];
        let strip = Strip::new(&entries, (1, 100));
        assert_eq!(clock(strip.start, true), "10:00:00");
        assert_eq!(strip.bins.iter().map(|b| b[0]).sum::<u32>(), 2);
        assert_eq!(strip.bins[0][0], 1);
        // Little traffic is not stretched over the whole width.
        let strip = Strip::new(&entries[2..], (1, 100));
        assert_eq!(strip.end - strip.start, 5 * 60 * 1000);
    }
}
