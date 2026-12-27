//! Short messages in the corner that go away by themselves.

use egui::{pos2, vec2, Align2, Context, Id, Rect, Ui};
use std::time::{Duration, Instant};

use super::kit::*;

#[derive(Clone)]
struct Toast {
    text: String,
    is_error: bool,
    shown_at: Instant,
}

const TOAST_TIME: Duration = Duration::from_secs(4);

pub fn toast(ctx: &Context, text: impl Into<String>) {
    push(ctx, text.into(), false);
}

pub fn toast_error(ctx: &Context, text: impl Into<String>) {
    push(ctx, text.into(), true);
}

fn push(ctx: &Context, text: String, is_error: bool) {
    let toast = Toast {
        text,
        is_error,
        shown_at: Instant::now(),
    };
    ctx.data_mut(|d| d.insert_temp(Id::new("toast"), toast));
}

/// Pictures do not show what an earlier click said.
#[cfg(test)]
pub fn clear(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<Toast>(Id::new("toast")));
}

pub fn copy(ui: &Ui, text: String, what: &str) {
    ui.output_mut(|o| o.copied_text = text);
    toast(ui.ctx(), format!("{what} copied"));
}

pub fn show_toast(ctx: &Context) {
    let Some(toast) = ctx.data(|d| d.get_temp::<Toast>(Id::new("toast"))) else {
        return;
    };
    let age = toast.shown_at.elapsed();
    if age >= TOAST_TIME {
        ctx.data_mut(|d| d.remove::<Toast>(Id::new("toast")));
        return;
    }
    ctx.request_repaint_after(TOAST_TIME - age);
    let p = pal();
    let (glyph, color) = match toast.is_error {
        true => (icon_fill::WARNING, status_text(500)),
        false => (icon_fill::CHECK_CIRCLE, p.ok),
    };
    egui::Area::new(Id::new("toast_area"))
        .order(egui::Order::Foreground)
        .anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -20.0))
        .show(ctx, |ui| {
            popup_frame().show(ui, |ui| {
                let font = font(W::Regular, 13.0);
                let text = ui.fonts(|f| f.layout(toast.text.clone(), font, p.t0, 400.0));
                let size = vec2(text.size().x + 41.0, text.size().y.max(18.0) + 10.0);
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                glyph_fill(ui, pos2(rect.left() + 14.0, rect.top() + 14.0), glyph, 18.0, color);
                let place = Rect::from_min_size(rect.min + vec2(31.0, 0.0), size);
                let y = place.center().y - text.size().y / 2.0;
                ui.painter().galley(pos2(place.left(), y), text, p.t0);
            });
        });
}
