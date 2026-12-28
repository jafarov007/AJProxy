//! Shared building blocks so every screen looks and behaves the same.

use egui::{
    Align, Align2, Button, Color32, FontId, Frame, Id, Layout, Margin, Response, RichText,
    Rounding, ScrollArea, Sense, Stroke, TextEdit, TextStyle, Ui, Vec2, WidgetText,
};
use std::time::{Duration, Instant};

use crate::net::{body::decode_content, Draft};
use crate::theme::*;
use crate::ui::syntax;

pub use egui_phosphor::regular as icon;

// ── Text ──────────────────────────────────────────────────────────

pub fn strong(text: impl Into<String>) -> RichText {
    RichText::new(text).family(semibold()).color(TEXT_0)
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).size(12.0).color(TEXT_2)
}

pub fn mono(text: impl Into<String>) -> RichText {
    RichText::new(text).monospace().color(TEXT_1)
}

/// Prefixes a label with an icon.
pub fn with_icon(glyph: &str, label: &str) -> String {
    format!("{glyph}  {label}")
}

// ── Buttons ───────────────────────────────────────────────────────

pub fn primary(label: impl Into<String>) -> Button<'static> {
    Button::new(
        RichText::new(label)
            .family(semibold())
            .color(Color32::WHITE),
    )
    .fill(ACCENT_BLUE_FILL)
    .stroke(Stroke::new(1.0_f32, ACCENT_BLUE_FILL))
    .min_size(Vec2::new(0.0, CONTROL_HEIGHT))
}

pub fn danger(label: impl Into<String>) -> Button<'static> {
    Button::new(RichText::new(label).color(ACCENT_RED))
        .fill(tint(ACCENT_RED))
        .stroke(Stroke::new(1.0_f32, tint(ACCENT_RED)))
        .min_size(Vec2::new(0.0, CONTROL_HEIGHT))
}

pub fn secondary(label: impl Into<String>) -> Button<'static> {
    Button::new(label.into()).min_size(Vec2::new(0.0, CONTROL_HEIGHT))
}

pub fn icon_button(ui: &mut Ui, glyph: &str, tooltip: &str) -> Response {
    ui.scope(|ui| {
        ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::NONE;
        ui.add(Button::new(RichText::new(glyph).size(16.0)).min_size(Vec2::splat(CONTROL_HEIGHT)))
    })
    .inner
    .on_hover_text(tooltip)
}

/// On/off switch with a label that is part of the click target.
pub fn switch(ui: &mut Ui, on: &mut bool, label: &str, on_color: Color32) -> Response {
    let galley = WidgetText::from(RichText::new(label).color(if *on { TEXT_0 } else { TEXT_1 }))
        .into_galley(ui, Some(false), f32::INFINITY, TextStyle::Body);
    let track = Vec2::new(30.0, 16.0);
    let size = Vec2::new(track.x + 8.0 + galley.size().x, CONTROL_HEIGHT);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool(response.id, *on);
    let track_rect = Align2::LEFT_CENTER.align_size_within_rect(track, rect);
    let painter = ui.painter();
    painter.rect(
        track_rect,
        Rounding::same(8.0),
        if *on { on_color } else { BG_HOVER },
        Stroke::new(
            1.0_f32,
            if response.has_focus() {
                TEXT_0
            } else {
                BORDER_STRONG
            },
        ),
    );
    let x = egui::lerp(track_rect.left() + 8.0..=track_rect.right() - 8.0, t);
    painter.circle_filled(egui::pos2(x, track_rect.center().y), 5.5, Color32::WHITE);
    painter.galley(
        egui::pos2(
            track_rect.right() + 8.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        TEXT_1,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn checkbox(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let color = if *on { TEXT_0 } else { TEXT_1 };
    let galley = WidgetText::from(RichText::new(label).color(color)).into_galley(
        ui,
        Some(false),
        f32::INFINITY,
        TextStyle::Body,
    );
    let gap = if label.is_empty() { 0.0 } else { 8.0 };
    let size = Vec2::new(16.0 + gap + galley.size().x, 24.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let square = Align2::LEFT_CENTER.align_size_within_rect(Vec2::splat(16.0), rect);
    let border = match (response.has_focus(), *on, response.hovered()) {
        (true, ..) => TEXT_0,
        (_, true, _) => ACCENT_BLUE_FILL,
        (_, _, true) => TEXT_2,
        _ => BORDER_STRONG,
    };
    let fill = if *on { ACCENT_BLUE_FILL } else { BG_INPUT };
    let painter = ui.painter();
    painter.rect(
        square,
        Rounding::same(4.0),
        fill,
        Stroke::new(1.0_f32, border),
    );
    if *on {
        painter.text(
            square.center(),
            Align2::CENTER_CENTER,
            icon::CHECK,
            FontId::proportional(12.0),
            Color32::WHITE,
        );
    }
    let text_at = egui::pos2(
        square.right() + gap,
        rect.center().y - galley.size().y / 2.0,
    );
    painter.galley(text_at, galley, color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Clickable column title. `direction` is set for the sorted column, true
/// when ascending. Returns true when it is clicked.
pub fn sort_header(ui: &mut Ui, label: &str, direction: Option<bool>) -> bool {
    let (text, color) = match direction {
        Some(true) => (format!("{label} {}", icon::CARET_UP), TEXT_0),
        Some(false) => (format!("{label} {}", icon::CARET_DOWN), TEXT_0),
        None => (label.to_string(), TEXT_2),
    };
    ui.add(egui::Label::new(muted(text).color(color)).sense(Sense::click()))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Shared spacing for data tables. Column lines only show while resizing.
pub fn table_frame(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    Frame::none()
        .inner_margin(Margin {
            left: 5.0,
            right: 1.0,
            top: 0.0,
            bottom: 1.0,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.visuals_mut().widgets.noninteractive.bg_stroke = Stroke::NONE;
            // Tables remember their column widths, so measure again when the
            // space changes.
            ui.push_id(ui.available_width() as i32, body);
        });
}

/// Mutually exclusive choices shown side by side.
pub fn segmented<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    Frame::none()
        .fill(BG_INPUT)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .rounding(Rounding::same(RADIUS))
        .inner_margin(Margin::same(2.0))
        .show(ui, |ui| {
            // Keep the order even inside right-to-left toolbars.
            let reversed = ui.layout().prefer_right_to_left();
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().button_padding = Vec2::new(10.0, 3.0);
            ui.spacing_mut().interact_size.y = 24.0;
            ui.horizontal(|ui| {
                for at in 0..options.len() {
                    let index = if reversed { options.len() - 1 - at } else { at };
                    let (option, label) = &options[index];
                    let active = value == option;
                    let button = Button::new(RichText::new(*label).color(if active {
                        TEXT_0
                    } else {
                        TEXT_2
                    }))
                    .fill(if active {
                        BG_HOVER
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(Stroke::NONE)
                    .rounding(Rounding::same(4.0));
                    if ui.add(button).clicked() && !active {
                        *value = option.clone();
                        changed = true;
                    }
                }
            });
        });
    changed
}

pub struct TabStrip {
    pub select: Option<usize>,
    pub close: Option<usize>,
    pub add: bool,
}

/// Closable document tabs. `menu` fills the context menu of each tab.
pub fn tab_strip(
    ui: &mut Ui,
    id: &str,
    names: &[String],
    active: usize,
    mut menu: impl FnMut(&mut Ui, usize),
) -> TabStrip {
    let mut out = TabStrip {
        select: None,
        close: None,
        add: false,
    };
    ScrollArea::horizontal().id_source(id).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (i, name) in names.iter().enumerate() {
                let is_active = i == active;
                let color = if is_active { TEXT_0 } else { TEXT_2 };
                let galley = WidgetText::from(RichText::new(name).color(color)).into_galley(
                    ui,
                    Some(false),
                    200.0,
                    TextStyle::Body,
                );
                let size = Vec2::new(galley.size().x + 42.0, 30.0);
                let (rect, tab) = ui.allocate_exact_size(size, Sense::click());
                let close_rect = egui::Rect::from_center_size(
                    egui::pos2(rect.right() - 14.0, rect.center().y),
                    Vec2::splat(18.0),
                );
                let close = ui
                    .interact(close_rect, ui.id().with((id, "close", i)), Sense::click())
                    .on_hover_text("Close tab");
                let top = Rounding {
                    nw: RADIUS,
                    ne: RADIUS,
                    sw: 0.0,
                    se: 0.0,
                };
                if is_active {
                    ui.painter().rect_filled(rect, top, BG_RAISED);
                    ui.painter().hline(
                        rect.x_range(),
                        rect.bottom() - 1.0,
                        Stroke::new(2.0_f32, ACCENT_BLUE),
                    );
                } else if tab.hovered() {
                    ui.painter().rect_filled(rect, top, BG_SURFACE);
                }
                ui.painter().galley(
                    egui::pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0),
                    galley,
                    color,
                );
                if close.hovered() {
                    ui.painter()
                        .rect_filled(close_rect, Rounding::same(4.0), BG_HOVER);
                }
                ui.painter().text(
                    close_rect.center(),
                    Align2::CENTER_CENTER,
                    icon::X,
                    FontId::proportional(12.0),
                    if close.hovered() { TEXT_0 } else { TEXT_2 },
                );
                if close.clicked() || tab.middle_clicked() {
                    out.close = Some(i);
                } else if tab.clicked() {
                    out.select = Some(i);
                }
                tab.context_menu(|ui| menu(ui, i));
            }
            out.add = icon_button(ui, icon::PLUS, "New tab").clicked();
        });
    });
    out
}

// ── Inputs ────────────────────────────────────────────────────────

pub fn field(ui: &mut Ui, value: &mut String, hint: &str, width: f32) -> Response {
    ui.add(
        TextEdit::singleline(value)
            .hint_text(RichText::new(hint).color(TEXT_2))
            .margin(Margin::symmetric(8.0, 6.0))
            .desired_width(width),
    )
}

pub fn mono_field(ui: &mut Ui, value: &mut String, hint: &str, width: f32) -> Response {
    ui.add(
        TextEdit::singleline(value)
            .font(TextStyle::Monospace)
            .hint_text(RichText::new(hint).color(TEXT_2))
            .margin(Margin::symmetric(8.0, 6.0))
            .desired_width(width),
    )
}

/// Search box with a leading icon and a clear button.
pub fn search(ui: &mut Ui, value: &mut String, hint: &str, width: f32) -> Response {
    let response = ui.add(
        TextEdit::singleline(value)
            .hint_text(RichText::new(hint).color(TEXT_2))
            .margin(Margin {
                left: 28.0,
                right: 24.0,
                top: 6.0,
                bottom: 6.0,
            })
            .desired_width(width),
    );
    let rect = response.rect;
    ui.painter().text(
        egui::pos2(rect.left() + 9.0, rect.center().y),
        Align2::LEFT_CENTER,
        icon::MAGNIFYING_GLASS,
        FontId::proportional(14.0),
        TEXT_2,
    );
    if !value.is_empty() {
        let hit = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 13.0, rect.center().y),
            Vec2::splat(18.0),
        );
        let clear = ui
            .interact(hit, response.id.with("clear"), Sense::click())
            .on_hover_text("Clear");
        ui.painter().text(
            hit.center(),
            Align2::CENTER_CENTER,
            icon::X,
            FontId::proportional(12.0),
            if clear.hovered() { TEXT_0 } else { TEXT_2 },
        );
        if clear.clicked() {
            value.clear();
        }
    }
    response
}

// ── Badges, notices and empty states ──────────────────────────────

pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.into(), FontId::proportional(12.0), color);
    let size = Vec2::new(galley.size().x + 14.0, 20.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .rect_filled(rect, Rounding::same(4.0), tint(color));
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    response
}

/// A removable filter chip. Returns true when it is dismissed.
pub fn chip(ui: &mut Ui, text: &str) -> bool {
    let label = format!("{text}  {}", icon::X);
    ui.add(
        Button::new(RichText::new(label).size(12.0).color(ACCENT_BLUE))
            .fill(tint(ACCENT_BLUE))
            .stroke(Stroke::NONE)
            .rounding(Rounding::same(12.0)),
    )
    .on_hover_text("Remove filter")
    .clicked()
}

pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(8.0, 12.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
}

pub fn notice(ui: &mut Ui, glyph: &str, text: &str, color: Color32) {
    Frame::none()
        .fill(tint(color))
        .rounding(Rounding::same(RADIUS))
        .inner_margin(Margin::symmetric(10.0, 7.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(glyph).size(15.0).color(color));
                ui.add(egui::Label::new(RichText::new(text).color(TEXT_0)).wrap(true));
            });
        });
}

/// Centred placeholder that says what is missing and what to do next.
pub fn empty_state(ui: &mut Ui, glyph: &str, title: &str, hint: &str) {
    let height = ui.available_height();
    ui.vertical_centered(|ui| {
        ui.add_space((height * 0.5 - 56.0).max(12.0));
        ui.label(RichText::new(glyph).size(30.0).color(BORDER_STRONG));
        ui.add_space(4.0);
        ui.label(strong(title).size(14.0));
        ui.add(egui::Label::new(RichText::new(hint).color(TEXT_2)).wrap(true));
    });
}

// ── Layout ────────────────────────────────────────────────────────

pub fn surface() -> Frame {
    Frame::none()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .rounding(Rounding::same(8.0))
}

/// A titled panel that fills the space it is given. `actions` are laid out
/// right to left in the header.
pub fn pane(ui: &mut Ui, title: &str, actions: impl FnOnce(&mut Ui), body: impl FnOnce(&mut Ui)) {
    pane_with(ui, title, &mut (), |ui, _| actions(ui), |ui, _| body(ui));
}

/// Like [`pane`], for panels whose header and body edit the same state.
pub fn pane_with<S: ?Sized>(
    ui: &mut Ui,
    title: &str,
    state: &mut S,
    actions: impl FnOnce(&mut Ui, &mut S),
    body: impl FnOnce(&mut Ui, &mut S),
) {
    surface().show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ui.spacing_mut().item_spacing.y = 0.0;
        let (header, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::hover());
        let mut bar = ui.child_ui(
            header.shrink2(Vec2::new(12.0, 4.0)),
            Layout::left_to_right(Align::Center),
        );
        bar.label(strong(title));
        bar.with_layout(Layout::right_to_left(Align::Center), |ui| {
            actions(ui, state)
        });
        ui.painter().hline(
            header.x_range(),
            header.bottom(),
            Stroke::new(1.0_f32, BORDER),
        );
        ui.add_space(1.0);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            body(ui, state);
        });
    });
}

/// Two panels side by side with a draggable divider. The position is kept as
/// a share of the width, so both sides shrink together with the window.
pub fn split(ui: &mut Ui, id: &str, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    let id = Id::new(id);
    let (area, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    let mut share: f32 = ui.data_mut(|d| d.get_temp(id)).unwrap_or(0.5);

    let divider = |share: f32| {
        let x = area.left() + area.width() * share;
        egui::Rect::from_x_y_ranges(x - 4.0..=x + 4.0, area.y_range())
    };
    let handle = ui
        .interact(divider(share), id, Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    if handle.double_clicked() {
        share = 0.5;
    } else if let (true, Some(pointer)) = (handle.dragged(), handle.interact_pointer_pos()) {
        share = ((pointer.x - area.left()) / area.width()).clamp(0.2, 0.8);
    }
    ui.data_mut(|d| d.insert_temp(id, share));

    let gap = divider(share);
    if handle.hovered() || handle.dragged() {
        let line = egui::Rect::from_center_size(gap.center(), Vec2::new(2.0, area.height()));
        ui.painter()
            .rect_filled(line, Rounding::same(1.0), ACCENT_BLUE);
    }
    let layout = Layout::top_down(Align::Min);
    let left_rect = egui::Rect::from_min_max(area.min, gap.left_bottom());
    let right_rect = egui::Rect::from_min_max(gap.right_top(), area.max);
    left(&mut ui.child_ui_with_id_source(left_rect, layout, id.with("left")));
    right(&mut ui.child_ui_with_id_source(right_rect, layout, id.with("right")));
}

/// Width for a field that shares its row with `others` points of controls.
pub fn flexible_width(ui: &Ui, others: f32, max: f32) -> f32 {
    (ui.available_width() - others).clamp(120.0, max)
}

// ── Code ──────────────────────────────────────────────────────────

const GUTTER: f32 = 44.0;

fn code(
    ui: &mut Ui,
    id: &str,
    buffer: &mut dyn egui::TextBuffer,
) -> egui::text_edit::TextEditOutput {
    ScrollArea::vertical()
        .id_source(id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let height = ui.available_height();
            Frame::none()
                .inner_margin(Margin {
                    left: GUTTER,
                    right: 8.0,
                    top: 8.0,
                    bottom: 8.0,
                })
                .show(ui, |ui| {
                    let mut layouter =
                        |ui: &Ui, text: &str, width: f32| syntax::http_layouter(ui, text, width);
                    let output = TextEdit::multiline(buffer)
                        .font(TextStyle::Monospace)
                        .frame(false)
                        .margin(Margin::ZERO)
                        .layouter(&mut layouter)
                        .desired_width(f32::INFINITY)
                        .min_size(Vec2::new(0.0, height - 20.0))
                        .show(ui);
                    paint_line_numbers(ui, &output);
                    output
                })
                .inner
        })
        .inner
}

fn paint_line_numbers(ui: &Ui, output: &egui::text_edit::TextEditOutput) {
    let clip = ui.clip_rect();
    let mut line = 1;
    let mut starts_line = true;
    for row in &output.galley.rows {
        let y = output.galley_pos.y + row.rect.center().y;
        if starts_line && y > clip.top() - 10.0 && y < clip.bottom() + 10.0 {
            ui.painter().text(
                egui::pos2(output.galley_pos.x - 12.0, y),
                Align2::RIGHT_CENTER,
                line,
                FontId::monospace(11.0),
                Color32::from_rgb(84, 92, 106),
            );
        }
        starts_line = row.ends_with_newline;
        if starts_line {
            line += 1;
        }
    }
}

/// Read-only highlighted text that can still be selected and copied.
pub fn code_view(ui: &mut Ui, id: &str, mut text: &str) -> Response {
    code(ui, id, &mut text).response
}

/// Editable highlighted text.
pub fn code_edit(ui: &mut Ui, id: &str, text: &mut String) -> egui::text_edit::TextEditOutput {
    code(ui, id, text)
}

/// Plain monospace editor that fills the remaining space.
pub fn plain_edit(ui: &mut Ui, id: &str, text: &mut dyn egui::TextBuffer) -> Response {
    ScrollArea::vertical()
        .id_source(id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let height = ui.available_height();
            Frame::none()
                .inner_margin(Margin::symmetric(12.0, 8.0))
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(text)
                            .font(TextStyle::Monospace)
                            .text_color(TEXT_0)
                            .frame(false)
                            .margin(Margin::ZERO)
                            .desired_width(f32::INFINITY)
                            .min_size(Vec2::new(0.0, height - 20.0)),
                    )
                })
                .inner
        })
        .inner
}

/// Editor for a request. A binary body is announced instead of shown.
pub fn draft_edit(ui: &mut Ui, id: &str, draft: &mut Draft) {
    if let Some(body) = &draft.binary_body {
        let text = format!(
            "Binary body, {}. It is sent unchanged.",
            format_size(body.len())
        );
        Frame::none()
            .inner_margin(Margin::same(8.0))
            .show(ui, |ui| {
                notice(ui, icon::FILE, &text, ACCENT_VIOLET);
            });
    }
    code_edit(ui, id, &mut draft.text);
}

/// A message ready to be shown: content encodings undone, binary as hex.
pub fn message_text(head: &str, body: &[u8]) -> String {
    let decoded = decode_content(head, body);
    let body = decoded.as_deref().unwrap_or(body);
    match std::str::from_utf8(body) {
        Ok(text) => format!("{head}\r\n\r\n{text}"),
        Err(_) => format!(
            "{head}\r\n\r\n{}",
            hex_dump(&body[..body.len().min(64 * 1024)])
        ),
    }
}

pub fn hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02X}")).collect();
        let text: String = chunk
            .iter()
            .map(|&b| {
                if b.is_ascii_graphic() || b == b' ' {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        out += &format!("{:04X}  {:<47}  {}\n", row * 16, hex.join(" "), text);
    }
    out
}

// ── Toasts ────────────────────────────────────────────────────────

#[derive(Clone)]
struct Toast {
    text: String,
    is_error: bool,
    shown_at: Instant,
}

const TOAST_TIME: Duration = Duration::from_secs(4);

pub fn toast(ctx: &egui::Context, text: impl Into<String>) {
    push_toast(ctx, text.into(), false);
}

pub fn toast_error(ctx: &egui::Context, text: impl Into<String>) {
    push_toast(ctx, text.into(), true);
}

fn push_toast(ctx: &egui::Context, text: String, is_error: bool) {
    let toast = Toast {
        text,
        is_error,
        shown_at: Instant::now(),
    };
    ctx.data_mut(|d| d.insert_temp(Id::new("toast"), toast));
}

pub fn copy(ui: &Ui, text: String, what: &str) {
    ui.output_mut(|o| o.copied_text = text);
    toast(ui.ctx(), format!("{what} copied"));
}

pub fn show_toast(ctx: &egui::Context) {
    let Some(toast) = ctx.data(|d| d.get_temp::<Toast>(Id::new("toast"))) else {
        return;
    };
    let age = toast.shown_at.elapsed();
    if age >= TOAST_TIME {
        ctx.data_mut(|d| d.remove::<Toast>(Id::new("toast")));
        return;
    }
    ctx.request_repaint_after(TOAST_TIME - age);
    let (glyph, color) = if toast.is_error {
        (icon::WARNING, ACCENT_RED)
    } else {
        (icon::CHECK, ACCENT_GREEN)
    };
    egui::Area::new(Id::new("toast_area"))
        .order(egui::Order::Foreground)
        .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -44.0))
        .show(ctx, |ui| {
            surface()
                .fill(BG_RAISED)
                .inner_margin(Margin::symmetric(14.0, 10.0))
                .show(ui, |ui| {
                    ui.set_max_width(420.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(glyph).size(16.0).color(color));
                        ui.label(RichText::new(&toast.text).color(TEXT_0));
                    });
                });
        });
}

pub fn format_size(bytes: usize) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_use_the_largest_fitting_unit() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(3 * 1_048_576), "3.0 MB");
    }

    #[test]
    fn hex_dump_aligns_short_rows() {
        let dump = hex_dump(b"0123456789abcdef\x00Z");
        let rows: Vec<&str> = dump.lines().collect();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].ends_with("0123456789abcdef"));
        assert!(rows[1].starts_with("0010  00 5A"));
        assert_eq!(rows[1].find(".Z"), rows[0].find("0123456789abcdef"));
    }
}
