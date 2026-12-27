//! The surfaces that a page consists of.

use super::*;

/// A white card, or in the dark look a part of the window behind a line.
pub fn pane<R>(
    ui: &mut Ui,
    rect: Rect,
    id: impl std::hash::Hash,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let p = pal();
    card(ui, rect);
    if p.gap == 0.0 {
        let edge = ui.clip_rect();
        // The line on the left has its own space, see `gap_x`.
        if rect.left() > edge.left() + 1.0 {
            vline(ui, rect.left() - 1.0, rect.y_range());
        }
        if rect.top() > edge.top() + 1.0 {
            hline(ui, rect.x_range(), rect.top());
        }
    }
    place(ui, rect, id, add)
}

pub fn card(ui: &Ui, rect: Rect) {
    let p = pal();
    let rounding = Rounding::same(p.pane_radius);
    if p.is_light {
        shadow(ui, rect, p.pane_radius);
    }
    ui.painter().rect_filled(rect, rounding, p.panel);
}

/// The shadow of the design: one close to the edge and a wide one below.
pub fn shadow(ui: &Ui, rect: Rect, radius: f32) {
    let tone = |alpha: u8| Color32::from_rgba_unmultiplied(0x1a, 0x2a, 0x44, alpha);
    let near = egui::epaint::Shadow {
        offset: vec2(0.0, 1.0),
        blur: 3.4,
        spread: 0.0,
        color: tone(0x14),
    };
    let painter = ui.painter();
    painter.add(Shape::mesh(near.tessellate(rect, Rounding::same(radius))));
    let below = rect.translate(vec2(0.0, 6.0)).expand(-8.0);
    painter.add(Shape::mesh(blurred(below, 18.0, tone(0x2e))));
}

/// A filled box behind a Gaussian blur, as browsers draw it. The shadows of
/// egui fade in a straight line, which looks harder.
fn blurred(rect: Rect, blur: f32, color: Color32) -> Mesh {
    const STEPS: usize = 6;
    let sigma = blur / 2.0;
    // Integral of the normal distribution, close enough for eight bits.
    let filled = |x: f32| 1.0 / (1.0 + (-1.702 * x / sigma).exp());
    let axis = |from: f32, to: f32| -> Vec<(f32, f32)> {
        let reach = (2.4 * sigma).min((to - from) / 2.0);
        let offsets = |from: f32, to: f32| {
            (0..=STEPS).map(move |i| egui::lerp(from..=to, i as f32 / STEPS as f32))
        };
        offsets(from - 2.4 * sigma, from + reach)
            .chain(offsets(to - reach, to + 2.4 * sigma))
            .map(|at| (at, filled(at - from) * filled(to - at)))
            .collect()
    };
    let xs = axis(rect.left(), rect.right());
    let ys = axis(rect.top(), rect.bottom());
    let mut mesh = Mesh::default();
    for (y, fill_y) in &ys {
        for (x, fill_x) in &xs {
            mesh.colored_vertex(pos2(*x, *y), color.gamma_multiply(fill_x * fill_y));
        }
    }
    let width = xs.len() as u32;
    for row in 0..ys.len() as u32 - 1 {
        for column in 0..width - 1 {
            let at = row * width + column;
            mesh.add_triangle(at, at + 1, at + width);
            mesh.add_triangle(at + 1, at + width, at + width + 1);
        }
    }
    mesh
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Plain,
    Request,
    Response,
}

impl Tone {
    pub fn color(self) -> Color32 {
        match self {
            Tone::Plain => pal().t0,
            Tone::Request => pal().req,
            Tone::Response => pal().res,
        }
    }

    pub fn fill(self) -> Color32 {
        match self {
            Tone::Plain => pal().raise,
            Tone::Request => pal().req_bg,
            Tone::Response => pal().res_bg,
        }
    }
}

/// The title of a pane with controls on the right. Requests and responses
/// are told apart by the line around their title. Returns what is below.
pub fn header(
    ui: &mut Ui,
    rect: Rect,
    title: &str,
    tone: Tone,
    right: impl FnOnce(&mut Ui),
) -> Rect {
    let (bar, rest) = rect.split_top_bottom_at_y(rect.top() + 40.0);
    let galley = layout(ui, title, font(W::Wide, 13.5), pal().t0);
    let shift = if tone == Tone::Plain { 0.0 } else { 2.0 };
    let width = galley.size().x;
    let at = pos2(
        bar.left() + 18.0,
        bar.center().y + shift - galley.size().y / 2.0,
    );
    ui.painter().galley(at, galley, pal().t0);
    if tone != Tone::Plain {
        let turn = bar.left() + 18.0 + width + 24.0 - 12.0;
        let line = vec![
            pos2(bar.left(), bar.top() + 7.0),
            pos2(turn, bar.top() + 7.0),
            pos2(turn + 32.0, bar.top() + 39.0),
            pos2(bar.right(), bar.top() + 39.0),
        ];
        ui.painter()
            .add(Shape::line(line, Stroke::new(1.6_f32, tone.color())));
    }
    let space = Rect::from_min_max(
        pos2(bar.left() + 18.0 + width + 24.0, bar.top()),
        pos2(bar.right() - 10.0, bar.bottom()),
    );
    let mut child = ui.child_ui(space, Layout::right_to_left(Align::Center));
    // In a narrow pane the last ones are cut, rather than drawn on the title.
    child.set_clip_rect(space.expand2(vec2(3.0, 0.0)).intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing = vec2(8.0, 0.0);
    right(&mut child);
    rest
}

pub fn hline(ui: &Ui, x: Rangef, y: f32) {
    let y = ui.painter().round_to_pixel(y);
    ui.painter().rect_filled(
        Rect::from_x_y_ranges(x, y..=y + line_width(ui)),
        Rounding::ZERO,
        pal().line,
    );
}

pub fn vline(ui: &Ui, x: f32, y: Rangef) {
    let x = ui.painter().round_to_pixel(x);
    ui.painter().rect_filled(
        Rect::from_x_y_ranges(x..=x + line_width(ui), y),
        Rounding::ZERO,
        pal().line,
    );
}

/// One point in whole pixels, as lines between two pixels look blurred.
fn line_width(ui: &Ui) -> f32 {
    let scale = ui.ctx().pixels_per_point();
    scale.round().max(1.0) / scale
}
