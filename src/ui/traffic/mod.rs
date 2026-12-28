//! The history of everything that was captured.

mod details;
pub mod export;
mod filter;
mod table;
mod time_strip;

use std::sync::Arc;

use egui::{
    pos2, vec2, Align, Align2, CursorIcon, Key, Modifiers, Rangef, Rect, Rounding, Sense, Ui,
};

use super::dashboard::kind_of;
use super::graphql::path_cell;
use super::kit::*;
use super::syntax::Language;
use crate::capture::contains;
use crate::codec::json;
use crate::graphql;
use crate::models::*;
use crate::net::message::split_text;

pub use details::*;
use filter::*;
use table::*;
use time_strip::*;

pub struct View<'a> {
    pub entries: &'a [Arc<HttpEntry>],
    pub version: u64,
    pub hidden_as_noise: usize,
    pub older_removed: usize,
}

#[allow(clippy::too_many_arguments)]
pub fn render(
    ui: &mut Ui,
    rect: Rect,
    data: &View,
    marks: &mut Marks,
    selected: &mut Option<u32>,
    filter: &mut FilterState,
    view: &mut DetailView,
) -> TrafficAction {
    let mut action = TrafficAction::default();
    let shown = filter.update_shown(data.entries, data.version, marks);
    let moved = keyboard(ui, &shown, selected, &mut action);
    let current = selected.and_then(|id| data.entries.iter().find(|e| e.id == id));
    let (list, detail) = match current {
        Some(_) => {
            let [list, detail] = draggable(ui, "history", rect, true, 456.0, 180.0);
            (list, Some(detail))
        }
        None => (rect, None),
    };
    pane(ui, list, "history", |ui| {
        let mut top = list.top();
        let bar = Rect::from_min_size(list.min, vec2(list.width(), 46.0));
        toolbar(ui, bar, data, marks, filter, &mut action);
        top += 46.0;
        if filter.active_count() > 0 {
            let bar = Rect::from_min_size(pos2(list.left(), top), vec2(list.width(), 32.0));
            active_filters(ui, bar, filter);
            top += 34.0;
        }
        if data.entries.is_empty() {
            let rest = Rect::from_min_max(pos2(list.left(), top), list.max);
            let hint = if data.hidden_as_noise > 0 {
                "Everything captured so far is hidden by the noise filters in Settings."
            } else {
                "Open the browser or point a client at the proxy to start capturing."
            };
            return empty(ui, rest, icon::LIST_BULLETS, "Nothing captured yet", hint);
        }
        let strip = Rect::from_min_size(pos2(list.left(), top), vec2(list.width(), 54.0));
        time_strip(ui, strip, data, filter);
        top += 54.0;
        let rest = Rect::from_min_max(pos2(list.left(), top), list.max);
        table(
            ui,
            rest,
            &shown,
            marks,
            selected,
            moved,
            filter,
            &mut action,
        );
    });
    if let (Some(entry), Some(rect)) = (current, detail) {
        details(ui, rect, entry, selected, view, &mut action);
    }
    action
}
