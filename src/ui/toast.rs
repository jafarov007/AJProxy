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

impl Toast {
    /// Problems take longer to read than "Copied".
    fn time(&self) -> Duration {
        Duration::from_secs(if self.is_error { 10 } else { 4 })
    }
}

/// More would cover the page.
const MOST: usize = 4;

pub fn toast(ctx: &Context, text: impl Into<String>) {
    push(ctx, text.into(), false);
}

pub fn toast_error(ctx: &Context, text: impl Into<String>) {
    push(ctx, text.into(), true);
}

/// A confirmation takes the place of the last one, problems stay until their
/// time is over.
fn push(ctx: &Context, text: String, is_error: bool) {
    let toast = Toast {
        text,
        is_error,
        shown_at: Instant::now(),
    };
    ctx.data_mut(|d| {
        let toasts = d.get_temp_mut_or_default::<Vec<Toast>>(Id::new("toasts"));
        toasts.retain(|old| old.text != toast.text && (old.is_error || is_error));
        toasts.push(toast);
        let extra = toasts.len().saturating_sub(MOST);
        toasts.drain(..extra);
    });
}

/// Pictures do not show what an earlier click said.
#[cfg(test)]
pub fn clear(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<Vec<Toast>>(Id::new("toasts")));
}

pub fn copy(ui: &Ui, text: String, what: &str) {
    ui.output_mut(|o| o.copied_text = text);
    toast(ui.ctx(), say("{} copied", &[&what]));
}

pub fn show_toasts(ctx: &Context) {
    let toasts = ctx.data_mut(|d| {
        let toasts = d.get_temp_mut_or_default::<Vec<Toast>>(Id::new("toasts"));
        toasts.retain(|toast| toast.shown_at.elapsed() < toast.time());
        toasts.clone()
    });
    let left = |toast: &Toast| toast.time().saturating_sub(toast.shown_at.elapsed());
    let Some(next) = toasts.iter().map(left).min() else {
        return;
    };
    ctx.request_repaint_after(next);
    let mut bottom = 20.0;
    let mut is_read = false;
    for (index, toast) in toasts.iter().rev().enumerate() {
        let area = egui::Area::new(Id::new(("toast_area", index)))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -bottom))
            .show(ctx, |ui| draw(ui, toast));
        bottom += area.response.rect.height() + 10.0;
        is_read |= area.response.contains_pointer();
    }
    if is_read {
        // Nothing goes away meanwhile.
        ctx.data_mut(|d| {
            for toast in d.get_temp_mut_or_default::<Vec<Toast>>(Id::new("toasts")) {
                toast.shown_at = Instant::now();
            }
        });
    }
}

fn draw(ui: &mut Ui, toast: &Toast) {
    let p = pal();
    let (glyph, color) = match toast.is_error {
        true => (icon_fill::WARNING, status_text(500)),
        false => (icon_fill::CHECK_CIRCLE, p.ok),
    };
    popup_frame().show(ui, |ui| {
        let font = font(W::Regular, 13.0);
        let text = ui.fonts(|f| f.layout(t(&toast.text).into(), font, p.t0, 400.0));
        let size = vec2(text.size().x + 41.0, text.size().y.max(18.0) + 10.0);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        glyph_fill(
            ui,
            pos2(rect.left() + 14.0, rect.top() + 14.0),
            glyph,
            18.0,
            color,
        );
        let place = Rect::from_min_size(rect.min + vec2(31.0, 0.0), size);
        let y = place.center().y - text.size().y / 2.0;
        ui.painter().galley(pos2(place.left(), y), text, p.t0);
    });
}
