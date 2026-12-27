//! The request and response below the list.

use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DetailView {
    Request,
    Response,
    #[default]
    Both,
}

pub(super) fn details(
    ui: &mut Ui,
    rect: Rect,
    entry: &HttpEntry,
    selected: &mut Option<u32>,
    view: &mut DetailView,
    action: &mut TrafficAction,
) {
    let (left, right) = match view {
        DetailView::Request => (Some(rect), None),
        DetailView::Response => (None, Some(rect)),
        DetailView::Both => {
            let [left, right] = draggable(ui, "history_detail", rect, false, 0.5, 340.0);
            (Some(left), Some(right))
        }
    };
    let has_both = *view == DetailView::Both;
    if let Some(rect) = left {
        pane(ui, rect, "request", |ui| {
            let raw = entry.raw_request();
            let rest = header(ui, rect, "Request", Tone::Request, |ui| {
                if !has_both {
                    close_button(ui, selected);
                }
                resize_button(ui, view, DetailView::Request);
                copy_menu(ui, entry, &raw, "Request");
                if ui
                    .add(btn("Intruder").icon(icon::CROSSHAIR).small())
                    .on_hover_text("Send to Intruder (Ctrl+I)")
                    .clicked()
                {
                    action.send_to = Some((entry.id, Tool::Intruder));
                }
                if ui
                    .add(btn("Repeater").icon(icon::REPEAT).small())
                    .on_hover_text("Send to Repeater (Ctrl+R)")
                    .clicked()
                {
                    action.send_to = Some((entry.id, Tool::Repeater));
                }
            });
            message(ui, rest, "history_request", &raw);
        });
    }
    if let Some(rect) = right {
        pane(ui, rect, "response", |ui| {
            let raw = entry.raw_response();
            let rest = header(ui, rect, "Response", Tone::Response, |ui| {
                close_button(ui, selected);
                resize_button(ui, view, DetailView::Response);
                if ui
                    .add(icon_btn(icon::COPY).small().ghost())
                    .on_hover_text("Copy response")
                    .clicked()
                {
                    copy(ui, raw.clone(), "Response");
                }
                if ui
                    .add(btn("Compare").icon(icon::GIT_DIFF).small())
                    .on_hover_text("Compare this response with another one")
                    .clicked()
                {
                    action.compare = Some(entry.id);
                }
                muted(ui, short_duration(entry.duration_ms));
                muted(ui, format_size(entry.length));
                status_in_row(ui, entry.status_code);
            });
            let mut rest = rest;
            if !entry.error.is_empty() {
                let at = rest.min + vec2(12.0, 10.0);
                let height = notice(
                    ui,
                    at,
                    rest.width() - 24.0,
                    icon::WARNING,
                    &entry.error,
                    pal().chart[3],
                );
                rest.min.y += height + 10.0;
            }
            if entry.status_code != 0 {
                message(ui, rest, "history_response", &raw);
            }
        });
    }
}

fn close_button(ui: &mut Ui, selected: &mut Option<u32>) {
    let close = ui.add(icon_btn(icon::X).small().ghost());
    if close.on_hover_text("Close").clicked() {
        *selected = None;
    }
}

fn resize_button(ui: &mut Ui, view: &mut DetailView, own: DetailView) {
    let (glyph, hint, next) = match view {
        DetailView::Both => (icon::ARROWS_OUT_SIMPLE, "Show only this", own),
        _ => (
            icon::ARROWS_IN_SIMPLE,
            "Show request and response",
            DetailView::Both,
        ),
    };
    let button = ui.add(icon_btn(glyph).small().ghost());
    if button.on_hover_text(hint).clicked() {
        *view = next;
    }
}

fn copy_menu(ui: &mut Ui, entry: &HttpEntry, raw: &str, what: &str) {
    menu(ui, "copy", icon_btn(icon::COPY).small().ghost(), |ui| {
        if item(ui, &format!("Copy {}", what.to_lowercase()), false) {
            copy(ui, raw.to_string(), what);
        }
        if item(ui, "Copy URL", false) {
            copy(ui, entry.url.clone(), "URL");
        }
    })
    .on_hover_text("Copy");
}

/// What somebody marked in a message.
pub struct Marked {
    /// The message as it is shown.
    pub text: String,
    pub range: std::ops::Range<usize>,
}

impl Marked {
    fn new(ui: &Ui, response: &egui::Response, text: &str) -> Option<Self> {
        let state = egui::TextEdit::load_state(ui.ctx(), response.id)?;
        let [start, end] = state.cursor.char_range()?.sorted();
        if start == end {
            return None;
        }
        let mut places = text.char_indices().map(|(at, _)| at);
        let start_at = places.nth(start.index)?;
        let end_at = places
            .nth(end.index - start.index - 1)
            .unwrap_or(text.len());
        Some(Self {
            text: text.to_string(),
            range: start_at..end_at,
        })
    }
}

/// A captured message. JSON on a single line and GraphQL are shown as people
/// write them, with a button to see what was sent.
pub fn message(ui: &mut Ui, rect: Rect, id: &str, raw: &str) -> Option<Marked> {
    let key = ui.id().with((id, "indented"));
    let better = better(ui, key, raw);
    let is_plain = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    let notes = Notes::default();
    let (shown, language) = match &better {
        Some((text, language)) if !is_plain => (text.as_ref(), *language),
        _ => (raw, Language::Http),
    };
    let response = code_view(ui, rect, id, shown, language, &notes);
    let marked = Marked::new(ui, &response, shown);
    if let Some((_, language)) = better {
        let place = Rect::from_min_size(
            pos2(rect.left(), rect.top() + 6.0),
            vec2(rect.width() - 10.0, 25.0),
        );
        flow_right(ui, place, 0.0, |ui| {
            let button = ui.add(icon_btn(icon::BRACKETS_CURLY).small().on(!is_plain));
            let hint = match language {
                Language::HttpGraphQl => {
                    "Show the query as people write it. Copies always contain the original."
                }
                _ => "Indent JSON. Copies always contain the original.",
            };
            if button.on_hover_text(hint).clicked() {
                ui.data_mut(|d| d.insert_temp(key, !is_plain));
            }
        });
    }
    marked
}

type Better = Option<(Arc<str>, Language)>;

fn better(ui: &Ui, key: egui::Id, raw: &str) -> Better {
    let hash = egui::util::hash(raw);
    let cached: Option<(u64, Better)> = ui.data(|d| d.get_temp(key.with("text")));
    if let Some((_, better)) = cached.filter(|cached| cached.0 == hash) {
        return better;
    }
    let (head, body) = split_text(raw);
    let query = || match raw.starts_with("HTTP/") {
        true => None,
        false => graphql::readable(raw),
    };
    let better = match () {
        _ if raw.len() > 512 * 1024 => None,
        _ => match query() {
            Some(text) => Some((text.into(), Language::HttpGraphQl)),
            None if body.len() <= 40 || body.trim().contains('\n') => None,
            None => json::indent(body)
                .map(|body| (format!("{head}\r\n\r\n{body}").into(), Language::Http)),
        },
    };
    ui.data_mut(|d| d.insert_temp(key.with("text"), (hash, better.clone())));
    better
}
