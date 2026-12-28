pub mod export;
pub mod table;

use std::sync::Arc;

use egui::{Key, Margin, Modifiers, Ui};

use super::widgets::*;
use crate::capture::contains;
use crate::models::*;
use crate::theme::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DetailView {
    Request,
    Response,
    #[default]
    Both,
}

const METHODS: [&str; 8] = [
    "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "CONNECT",
];

pub fn render(
    ui: &mut Ui,
    entries: &[Arc<HttpEntry>],
    version: u64,
    hidden_as_noise: usize,
    selected: &mut Option<u32>,
    filter: &mut FilterState,
    view: &mut DetailView,
) -> TrafficAction {
    let mut action = TrafficAction::default();

    toolbar(ui, entries, filter, &mut action);
    active_filters(ui, filter);

    let shown = filter.update_shown(entries, version);
    keyboard(ui, &shown, selected, &mut action);

    let current = selected.and_then(|id| entries.iter().find(|e| e.id == id));
    if let Some(entry) = current {
        egui::TopBottomPanel::bottom("traffic_detail")
            .resizable(true)
            .show_separator_line(false)
            .default_height(ui.available_height() * 0.55)
            .height_range(160.0..=(ui.available_height() - 140.0).max(170.0))
            .frame(egui::Frame::none().inner_margin(Margin {
                top: 8.0,
                ..Margin::ZERO
            }))
            .show_inside(ui, |ui| detail(ui, entry, selected, view, &mut action));
    }

    egui::CentralPanel::default()
        .frame(egui::Frame::none())
        .show_inside(ui, |ui| {
            surface().show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                if !shown.is_empty() {
                    table_frame(ui, |ui| {
                        table::render(ui, &shown, selected, filter, &mut action)
                    });
                } else if entries.is_empty() {
                    let hint = if hidden_as_noise > 0 {
                        "Everything captured so far is hidden by the noise filters in Settings."
                    } else {
                        "Open the browser or point a client at the proxy to start capturing."
                    };
                    empty_state(ui, icon::LIST_BULLETS, "Nothing captured yet", hint);
                } else {
                    empty_state(
                        ui,
                        icon::FUNNEL,
                        "No request matches the filters",
                        "Remove a filter or change the search text.",
                    );
                }
            });
        });
    action
}

fn toolbar(
    ui: &mut Ui,
    entries: &[Arc<HttpEntry>],
    filter: &mut FilterState,
    action: &mut TrafficAction,
) {
    ui.horizontal(|ui| {
        let width = flexible_width(ui, 780.0, 300.0);
        let search_box = search(
            ui,
            &mut filter.search_query,
            "Search URL, headers and bodies",
            width,
        );
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            search_box.request_focus();
        }

        ui.menu_button(menu_title("Method", filter.method_filters.len()), |ui| {
            ui.set_min_width(180.0);
            for method in METHODS {
                let mut on = filter.method_filters.iter().any(|m| m == method);
                if checkbox(ui, &mut on, method).changed() {
                    toggle(&mut filter.method_filters, method.to_string());
                }
            }
            ui.separator();
            add_filter(
                ui,
                &mut filter.new_method_filter_input,
                &mut filter.method_filters,
                "Other method",
                |v| v.to_uppercase(),
            );
        });

        ui.menu_button(menu_title("Status", filter.status_classes.len()), |ui| {
            ui.set_min_width(160.0);
            for (class, label) in [
                (2, "2xx success"),
                (3, "3xx redirect"),
                (4, "4xx client error"),
                (5, "5xx server error"),
                (0, "No response"),
            ] {
                let mut on = filter.status_classes.contains(&class);
                if checkbox(ui, &mut on, label).changed() {
                    toggle(&mut filter.status_classes, class);
                }
            }
        });

        ui.menu_button(menu_title("Host", filter.host_filters.len()), |ui| {
            ui.set_min_width(240.0);
            ui.label(muted("Show hosts that contain:"));
            add_filter(
                ui,
                &mut filter.new_host_filter_input,
                &mut filter.host_filters,
                "api.example.com",
                |v| v.to_string(),
            );
        });

        ui.menu_button(menu_title("Path", filter.path_filters.len()), |ui| {
            ui.set_min_width(240.0);
            ui.label(muted("Show paths that contain:"));
            add_filter(
                ui,
                &mut filter.new_path_filter_input,
                &mut filter.path_filters,
                "/api/",
                |v| v.to_string(),
            );
        });

        checkbox(ui, &mut filter.hide_zero_size, "Hide empty responses");

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled_ui(!entries.is_empty(), |ui| {
                ui.menu_button(with_icon(icon::TRASH, "Clear"), |ui| {
                    ui.label(muted("This removes all captured requests."));
                    if ui.add(danger("Clear history")).clicked() {
                        action.clear_history = true;
                        ui.close_menu();
                    }
                });
                ui.menu_button(with_icon(icon::EXPORT, "Export"), |ui| {
                    export::menu(ui, entries);
                });
            });
        });
    });
}

fn menu_title(label: &str, active: usize) -> String {
    match active {
        0 => format!("{label}  {}", icon::CARET_DOWN),
        n => format!("{label} ({n})  {}", icon::CARET_DOWN),
    }
}

fn toggle<T: PartialEq>(list: &mut Vec<T>, value: T) {
    match list.iter().position(|v| *v == value) {
        Some(i) => {
            list.remove(i);
        }
        None => list.push(value),
    }
}

fn add_filter(
    ui: &mut Ui,
    input: &mut String,
    list: &mut Vec<String>,
    hint: &str,
    normalize: impl Fn(&str) -> String,
) {
    ui.horizontal(|ui| {
        let response = field(ui, input, hint, 170.0);
        let entered = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if ui.add(secondary("Add")).clicked() || entered {
            let value = normalize(input.trim());
            if !value.is_empty() && !list.contains(&value) {
                list.push(value);
            }
            input.clear();
        }
    });
}

fn active_filters(ui: &mut Ui, filter: &mut FilterState) {
    if filter.active_count() == 0 {
        ui.add_space(2.0);
        return;
    }
    ui.horizontal_wrapped(|ui| {
        filter.method_filters.retain(|m| !chip(ui, m));
        filter
            .status_classes
            .retain(|c| !chip(ui, &class_label(*c)));
        filter
            .host_filters
            .retain(|h| !chip(ui, &format!("Host: {h}")));
        filter
            .path_filters
            .retain(|p| !chip(ui, &format!("Path: {p}")));
        if ui.link("Clear filters").clicked() {
            filter.method_filters.clear();
            filter.status_classes.clear();
            filter.host_filters.clear();
            filter.path_filters.clear();
        }
    });
    ui.add_space(2.0);
}

/// Arrow keys move the selection, Ctrl+R and Ctrl+I hand it to a tool.
fn keyboard(
    ui: &Ui,
    shown: &[Arc<HttpEntry>],
    selected: &mut Option<u32>,
    action: &mut TrafficAction,
) {
    if let Some(id) = *selected {
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::R)) {
            action.send_to = Some((id, Tool::Repeater));
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::I)) {
            action.send_to = Some((id, Tool::Intruder));
        }
    }
    if shown.is_empty() || ui.memory(|m| m.focused().is_some()) {
        return;
    }
    let step =
        ui.input(|i| i.key_pressed(Key::ArrowDown) as isize - i.key_pressed(Key::ArrowUp) as isize);
    if step != 0 {
        let next = match selected.and_then(|id| shown.iter().position(|e| e.id == id)) {
            Some(at) => at.saturating_add_signed(step).min(shown.len() - 1),
            None => 0,
        };
        *selected = Some(shown[next].id);
    }
}

fn detail(
    ui: &mut Ui,
    entry: &HttpEntry,
    selected: &mut Option<u32>,
    view: &mut DetailView,
    action: &mut TrafficAction,
) {
    ui.horizontal(|ui| {
        segmented(
            ui,
            view,
            &[
                (DetailView::Both, "Both"),
                (DetailView::Request, "Request"),
                (DetailView::Response, "Response"),
            ],
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icon_button(ui, icon::X, "Close details").clicked() {
                *selected = None;
            }
            if ui
                .add(secondary(with_icon(icon::CROSSHAIR, "Intruder")))
                .on_hover_text("Send to Intruder (Ctrl+I)")
                .clicked()
            {
                action.send_to = Some((entry.id, Tool::Intruder));
            }
            if ui
                .add(secondary(with_icon(icon::REPEAT, "Repeater")))
                .on_hover_text("Send to Repeater (Ctrl+R)")
                .clicked()
            {
                action.send_to = Some((entry.id, Tool::Repeater));
            }
            if icon_button(ui, icon::COPY, "Copy URL").clicked() {
                copy(ui, entry.url.clone(), "URL");
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(mono(&entry.url).color(TEXT_1)).truncate(true))
                    .on_hover_text(&entry.url);
            });
        });
    });

    match view {
        DetailView::Request => request_pane(ui, entry),
        DetailView::Response => response_pane(ui, entry),
        DetailView::Both => split(
            ui,
            "traffic_split",
            |ui| request_pane(ui, entry),
            |ui| response_pane(ui, entry),
        ),
    }
}

fn request_pane(ui: &mut Ui, entry: &HttpEntry) {
    let raw = entry.raw_request();
    pane(
        ui,
        "Request",
        |ui| {
            if icon_button(ui, icon::COPY, "Copy request").clicked() {
                copy(ui, raw.clone(), "Request");
            }
        },
        |ui| {
            code_view(ui, "traffic_request", &raw);
        },
    );
}

fn class_label(class: u16) -> String {
    match class {
        0 => "No response".into(),
        class => format!("{class}xx"),
    }
}

fn response_pane(ui: &mut Ui, entry: &HttpEntry) {
    let raw = entry.raw_response();
    pane(
        ui,
        "Response",
        |ui| {
            if icon_button(ui, icon::COPY, "Copy response").clicked() {
                copy(ui, raw.clone(), "Response");
            }
            ui.label(muted(format!("{} ms", entry.duration_ms)));
            ui.label(muted(format_size(entry.length)));
            badge(ui, &entry.status_label(), status_color(entry.status_code));
        },
        |ui| {
            if !entry.error.is_empty() {
                notice(ui, icon::WARNING, &entry.error, ACCENT_RED);
            }
            if entry.status_code != 0 {
                code_view(ui, "traffic_response", &raw);
            }
        },
    );
}

impl FilterCriteria {
    pub fn matches(&self, e: &HttpEntry) -> bool {
        let any = |list: &[String], text: &str| {
            list.is_empty() || list.iter().any(|needle| contains(text.as_bytes(), needle))
        };

        !(self.hide_zero_size && e.length == 0)
            && any(&self.host_filters, &e.host)
            && any(&self.path_filters, &e.path)
            && (self.method_filters.is_empty()
                || self
                    .method_filters
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case(&e.method)))
            && (self.status_classes.is_empty()
                || self.status_classes.contains(&(e.status_code / 100)))
            && [
                e.url.as_bytes(),
                e.method.as_bytes(),
                e.request_headers.as_bytes(),
            ]
            .into_iter()
            .chain([
                e.response_headers.as_bytes(),
                &e.request_body,
                &e.response_body,
            ])
            .any(|part| contains(part, &self.search_query))
    }
}

impl FilterState {
    fn active_count(&self) -> usize {
        self.method_filters.len()
            + self.status_classes.len()
            + self.host_filters.len()
            + self.path_filters.len()
    }

    fn criteria(&self) -> FilterCriteria {
        FilterCriteria {
            search_query: self.search_query.clone(),
            status_classes: self.status_classes.clone(),
            hide_zero_size: self.hide_zero_size,
            host_filters: self.host_filters.clone(),
            method_filters: self.method_filters.clone(),
            path_filters: self.path_filters.clone(),
        }
    }

    fn update_shown(
        &mut self,
        entries: &[Arc<HttpEntry>],
        version: u64,
    ) -> Arc<Vec<Arc<HttpEntry>>> {
        let criteria = self.criteria();
        let mut cache = std::mem::take(&mut self.shown);
        let shown = cache.get(
            entries,
            version,
            criteria.clone(),
            (self.sort, self.sort_ascending),
            |entry| entry.id.into(),
            |entry| criteria.matches(entry),
            |shown| self.sort_entries(shown),
        );
        self.shown = cache;
        shown
    }

    /// Newest first unless a column header was clicked.
    pub fn sort_entries(&self, entries: &mut [Arc<HttpEntry>]) {
        entries.sort_by(|a, b| {
            let order = match self.sort {
                SortColumn::Id => a.id.cmp(&b.id),
                SortColumn::Method => a.method.cmp(&b.method),
                SortColumn::Host => a.host.cmp(&b.host),
                SortColumn::Path => a.path.cmp(&b.path),
                SortColumn::Status => a.status_code.cmp(&b.status_code),
                SortColumn::Type => a.content_type.cmp(&b.content_type),
                SortColumn::Size => a.length.cmp(&b.length),
                SortColumn::Time => a.duration_ms.cmp(&b.duration_ms),
            };
            let order = if self.sort_ascending {
                order
            } else {
                order.reverse()
            };
            order.then(b.id.cmp(&a.id))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        id: u32,
        method: &str,
        host: &str,
        path: &str,
        status: u16,
        length: usize,
    ) -> HttpEntry {
        HttpEntry {
            id,
            method: method.into(),
            host: host.into(),
            path: path.into(),
            url: format!("https://{host}{path}"),
            status_code: status,
            length,
            response_body: b"Token=ABC".to_vec(),
            ..Default::default()
        }
    }

    #[test]
    fn filters_combine() {
        let e = entry(1, "POST", "api.example.com", "/login", 401, 0);
        let mut f = FilterState::default();
        assert!(f.criteria().matches(&e));
        f.host_filters = vec!["EXAMPLE".into()];
        f.status_classes = vec![4];
        f.method_filters = vec!["post".into()];
        f.search_query = "token=abc".into();
        assert!(f.criteria().matches(&e));
        f.path_filters = vec!["/admin".into()];
        assert!(!f.criteria().matches(&e));
        f.path_filters.clear();
        f.hide_zero_size = true;
        assert!(!f.criteria().matches(&e));
    }

    #[test]
    fn newest_first_by_default_and_ties_stay_stable() {
        let (a, b, c) = (
            entry(1, "GET", "a", "/", 200, 5),
            entry(2, "GET", "a", "/", 500, 5),
            entry(3, "GET", "a", "/", 200, 1),
        );
        let ids = |f: &FilterState| {
            let mut list = [&a, &b, &c].map(|e| Arc::new(e.clone()));
            f.sort_entries(&mut list);
            list.iter().map(|e| e.id).collect::<Vec<_>>()
        };
        let mut f = FilterState::default();
        assert_eq!(ids(&f), [3, 2, 1]);
        f.sort = SortColumn::Size;
        assert_eq!(ids(&f), [2, 1, 3]);
        f.sort_ascending = true;
        assert_eq!(ids(&f), [3, 2, 1]);
    }
}
