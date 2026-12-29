//! Bars, notices and what stands on empty pages.

use super::*;

/// A rectangle with sharp edges. egui softens them, which blurs thin bars.
pub fn block(ui: &Ui, rect: Rect, color: Color32) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let scale = ui.ctx().pixels_per_point();
    let snap = |v: f32| (v * scale).round() / scale;
    let min = pos2(snap(rect.left()), snap(rect.top()));
    let max = pos2(
        snap(rect.right()).max(min.x + 1.0 / scale),
        snap(rect.bottom()).max(min.y + 1.0 / scale),
    );
    let mut mesh = Mesh::default();
    mesh.add_colored_rect(Rect::from_min_max(min, max), color);
    ui.painter().add(Shape::mesh(mesh));
}

/// Bars of answers by class, one above the other.
pub fn stacked(ui: &Ui, rect: Rect, bins: &[Counts], max: f32, gap: f32, opacity: f32) {
    let width = rect.width() / bins.len().max(1) as f32;
    for (i, bin) in bins.iter().enumerate() {
        let x = rect.left() + i as f32 * width;
        let mut y = rect.bottom();
        for (class, count) in bin.iter().enumerate().filter(|(_, count)| **count > 0) {
            let least: f32 = if class > 1 { 2.0 } else { 0.6 };
            let height = (*count as f32 / max * rect.height()).max(least);
            let bar = Rect::from_min_max(pos2(x, y - height), pos2(x + width - gap, y));
            let color = pal().chart[class];
            block(ui, bar, mix(pal().panel, color, opacity));
            y -= height;
        }
    }
}

/// One bar divided by class. Returns the part of each class.
pub fn shares(ui: &Ui, rect: Rect, counts: &Counts) -> Vec<(usize, Rect)> {
    let total: u32 = counts.iter().sum();
    let mut x = rect.left();
    let mut parts = vec![];
    for (class, count) in counts.iter().enumerate().filter(|(_, count)| **count > 0) {
        let width = (*count as f32 / total as f32 * rect.width()).max(3.0);
        let part = Rect::from_min_size(
            pos2(x, rect.top()),
            vec2((width - 1.0).max(2.0), rect.height()),
        );
        block(ui, part, pal().chart[class]);
        parts.push((class, part));
        x += width;
    }
    parts
}

/// The dark box with an explanation next to the pointer.
pub fn tip(ui: &Ui, at: Pos2, pivot: Align2, lines: &[&str]) {
    let p = pal();
    let mut job = egui::text::LayoutJob::default();
    let last = lines.len() - 1;
    for (i, line) in lines.iter().enumerate() {
        let line = t(line);
        // Text between stars is strong.
        for (part, text) in line.split('*').enumerate() {
            let weight = if part % 2 == 1 { W::Bold } else { W::Regular };
            let color = if i == last && i > 0 {
                mix(p.on, p.t0, 0.3)
            } else {
                p.on
            };
            let mut format = egui::TextFormat::simple(font(weight, 12.5), color);
            format.line_height = Some(17.5);
            job.append(text, 0.0, format.clone());
            if i < last && part == line.matches('*').count() {
                job.append("\n", 0.0, format);
            }
        }
    }
    let galley = ui.fonts(|f| f.layout_job(job));
    let size = galley.size() + vec2(22.0, 14.0);
    let mut rect = pivot.anchor_size(at, size);
    let screen = ui.ctx().screen_rect().shrink(4.0);
    rect = rect.translate(vec2(
        (screen.left() - rect.left()).max(0.0) + (screen.right() - rect.right()).min(0.0),
        (screen.top() - rect.top()).max(0.0) + (screen.bottom() - rect.bottom()).min(0.0),
    ));
    let painter = ui
        .ctx()
        .layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::new("tip")));
    let shadow = egui::epaint::Shadow {
        offset: vec2(0.0, 8.0),
        blur: 24.0,
        spread: 0.0,
        color: Color32::from_black_alpha(80),
    };
    painter.add(Shape::mesh(
        shadow.tessellate(rect, Rounding::same(p.radius)),
    ));
    painter.rect_filled(rect, Rounding::same(p.radius), p.t0);
    painter.galley(rect.min + vec2(11.0, 7.0), galley, p.on);
}

/// Says what is missing and what to do next.
pub fn empty(ui: &mut Ui, rect: Rect, glyph_name: &str, title: &str, hint: &str) {
    let p = pal();
    let width = (rect.width() - 40.0).clamp(80.0, 380.0);
    let mut job =
        egui::text::LayoutJob::simple(t(hint).into(), font(W::Regular, 13.0), p.t2, width);
    job.halign = Align::Center;
    job.sections
        .iter_mut()
        .for_each(|s| s.format.line_height = Some(18.0));
    let hint = ui.fonts(|f| f.layout_job(job));
    let height = 30.0 + 12.0 + 18.0 + 6.0 + hint.size().y;
    let top = rect.center().y - (height / 2.0).min(rect.height() / 2.0 - 4.0) - 6.0;
    let x = rect.center().x;
    glyph(ui, pos2(x, top + 15.0), glyph_name, 28.0, p.line2);
    let title = layout(ui, title, font(W::Wide, 14.0), p.t0);
    let at = pos2(x - title.size().x / 2.0, top + 42.0);
    ui.painter().galley(at, title, p.t0);
    ui.painter().galley(pos2(x, top + 66.0), hint, p.t2);
}

/// A message across the width of a pane. Returns its height.
pub fn notice(
    ui: &mut Ui,
    at: Pos2,
    width: f32,
    glyph_name: &str,
    text: &str,
    color: Color32,
) -> f32 {
    let p = pal();
    let mut job =
        egui::text::LayoutJob::simple(t(text).into(), font(W::Regular, 13.0), p.t0, width - 50.0);
    job.sections
        .iter_mut()
        .for_each(|s| s.format.line_height = Some(17.5));
    let galley = ui.fonts(|f| f.layout_job(job));
    let rect = Rect::from_min_size(at, vec2(width, galley.size().y + 16.0));
    ui.painter()
        .rect_filled(rect, Rounding::same(p.radius), mix(p.panel, color, 0.12));
    glyph(
        ui,
        pos2(rect.left() + 19.0, rect.top() + 17.0),
        glyph_name,
        16.0,
        color,
    );
    ui.painter()
        .galley(rect.min + vec2(38.0, 8.0), galley, p.t0);
    rect.height()
}
