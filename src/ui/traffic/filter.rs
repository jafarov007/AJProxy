//! What is shown, and the bar above the list to choose it.

use super::*;

const METHODS: [&str; 8] = [
    "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "CONNECT",
];

pub(super) fn toolbar(
    ui: &mut Ui,
    rect: Rect,
    data: &View,
    marks: &Marks,
    filter: &mut FilterState,
    action: &mut TrafficAction,
) {
    let mut right = rect.right();
    let has_entries = !data.entries.is_empty();
    let place = Rect::from_min_max(rect.min, pos2(rect.right() - 10.0, rect.bottom()));
    flow_right(ui, place, 7.0, |ui| {
        let clear = btn("Clear").icon(icon::TRASH).ghost().enabled(has_entries);
        menu(ui, "clear", clear, |ui| {
            muted(ui, "This removes all captured requests.");
            ui.add_space(4.0);
            if ui.add(btn("Clear history").danger()).clicked() {
                action.clear_history = true;
                close_popup(ui);
            }
        });
        let export = btn("Export").icon(icon::EXPORT).enabled(has_entries);
        menu(ui, "export", export, |ui| {
            export::menu(ui, data.entries, marks);
            ui.add_space(3.0);
            hline(ui, ui.min_rect().x_range(), ui.cursor().top());
            ui.add_space(4.0);
            action.open_file = item(ui, "Open a file\u{2026}", false);
        });
        ui.add_space(6.0);
        if data.hidden_as_noise > 0 {
            let text = format!("{} hidden as noise", thousands(data.hidden_as_noise));
            let hint = "The noise filters are in Settings";
            if text_link(ui, &text).on_hover_text(hint).clicked() {
                action.open_settings = true;
            }
        }
        if data.older_removed > 0 {
            muted(
                ui,
                format!("{} older removed", thousands(data.older_removed)),
            )
            .on_hover_text("The oldest requests are removed to limit the memory use.");
        }
        right = ui.min_rect().left();
    });

    let place = Rect::from_min_max(
        pos2(rect.left() + 18.0, rect.top()),
        pos2(right - 8.0, rect.bottom()),
    );
    flow(ui, place, 7.0, |ui| {
        // Nobody needs to filter by marks that do not exist.
        let has_marks = !marks.is_empty() || filter.mark_count() > 0;
        let has_crawled = crate::proxy::history::has_crawled() || filter.crawled.is_some();
        let others = 500.0 + 85.0 * f32::from(has_marks) + 90.0 * f32::from(has_crawled);
        let width = (place.width() - others).clamp(140.0, 270.0);
        let search = field(width)
            .search()
            .hint("Search URL, headers and bodies")
            .show(ui, &mut filter.search_query);
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            search.request_focus();
        }
        menu(
            ui,
            "method",
            title("Method", filter.method_filters.len()),
            |ui| {
                for method in METHODS {
                    let mut on = filter.method_filters.iter().any(|m| m == method);
                    if check(ui, &mut on, method).changed() {
                        switch(&mut filter.method_filters, method.to_string());
                    }
                }
                let input = &mut filter.new_method_filter_input;
                add_filter(ui, input, &mut filter.method_filters, "Other method", |v| {
                    v.to_uppercase()
                });
            },
        );
        menu(
            ui,
            "status",
            title("Status", filter.status_classes.len()),
            |ui| {
                for (class, label) in [
                    (2, "2xx success"),
                    (3, "3xx redirect"),
                    (4, "4xx client error"),
                    (5, "5xx server error"),
                    (0, "No response"),
                ] {
                    let mut on = filter.status_classes.contains(&class);
                    if check(ui, &mut on, label).changed() {
                        switch(&mut filter.status_classes, class);
                    }
                }
            },
        );
        menu(ui, "host", title("Host", filter.host_filters.len()), |ui| {
            muted(ui, "Show hosts that contain:");
            let input = &mut filter.new_host_filter_input;
            add_filter(
                ui,
                input,
                &mut filter.host_filters,
                "api.example.com",
                str::to_string,
            );
            ui.add_space(6.0);
            check(ui, &mut filter.only_in_scope, "Only hosts in scope")
                .on_hover_text("The scope is set in Target map");
        });
        menu(ui, "path", title("Path", filter.path_filters.len()), |ui| {
            muted(ui, "Show paths that contain:");
            let input = &mut filter.new_path_filter_input;
            add_filter(ui, input, &mut filter.path_filters, "/api/", str::to_string);
        });
        if has_marks {
            menu(ui, "marks", title("Marks", filter.mark_count()), |ui| {
                for (color, name) in MarkColor::ALL {
                    let mut on = filter.mark_filters.contains(&color);
                    if check(ui, &mut on, name).changed() {
                        switch(&mut filter.mark_filters, color);
                    }
                }
                check(ui, &mut filter.only_with_note, "With a note");
            });
        }
        if has_crawled {
            let count = usize::from(filter.crawled.is_some());
            menu(ui, "source", title("Source", count), |ui| {
                for (value, name) in [
                    (None, "Everything"),
                    (Some(true), "Only the crawler"),
                    (Some(false), "All but the crawler"),
                ] {
                    if item(ui, name, filter.crawled == value) {
                        filter.crawled = value;
                    }
                }
            });
        }
        ui.add_space(6.0);
        check(ui, &mut filter.hide_zero_size, "Hide empty responses");
    });
}

fn title(label: &str, active: usize) -> Btn {
    let text = match active {
        0 => label.to_string(),
        n => format!("{label} ({n})"),
    };
    btn(text).caret()
}

fn switch<T: PartialEq>(list: &mut Vec<T>, value: T) {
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
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let response = field(170.0).hint(hint).show(ui, input);
        let entered = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if ui.add(btn("Add")).clicked() || entered {
            let value = normalize(input.trim());
            if !value.is_empty() && !list.contains(&value) {
                list.push(value);
            }
            input.clear();
        }
    });
}

pub(super) fn active_filters(ui: &mut Ui, rect: Rect, filter: &mut FilterState) {
    let place = Rect::from_min_max(pos2(rect.left() + 18.0, rect.top()), rect.max);
    flow(ui, place, 7.0, |ui| {
        filter.method_filters.retain(|m| !filter_chip(ui, m));
        filter
            .status_classes
            .retain(|c| !filter_chip(ui, &class_label(*c)));
        filter
            .host_filters
            .retain(|h| !filter_chip(ui, &format!("Host: {h}")));
        filter
            .path_filters
            .retain(|p| !filter_chip(ui, &format!("Path: {p}")));
        if let Some((name, _)) = &filter.only {
            if filter_chip(ui, name) {
                filter.only = None;
            }
        }
        filter
            .mark_filters
            .retain(|color| !filter_chip(ui, color.name()));
        if filter.only_with_note && filter_chip(ui, "With a note") {
            filter.only_with_note = false;
        }
        let crawled = filter.crawled.map(|only| match only {
            true => "Only the crawler",
            false => "All but the crawler",
        });
        if crawled.is_some_and(|name| filter_chip(ui, name)) {
            filter.crawled = None;
        }
        if filter.only_in_scope && filter_chip(ui, "In scope") {
            filter.only_in_scope = false;
        }
        if ui.add(btn("Clear filters").small().ghost()).clicked() {
            filter.only_in_scope = false;
            filter.method_filters.clear();
            filter.status_classes.clear();
            filter.host_filters.clear();
            filter.path_filters.clear();
            filter.only = None;
            filter.mark_filters.clear();
            filter.only_with_note = false;
            filter.crawled = None;
        }
    });
}

fn class_label(class: u16) -> String {
    match class {
        0 => "No response".into(),
        class => format!("{class}xx"),
    }
}

impl FilterCriteria {
    pub fn matches(&self, e: &HttpEntry) -> bool {
        let any = |list: &[String], text: &str| {
            list.is_empty() || list.iter().any(|needle| contains(text.as_bytes(), needle))
        };

        !(self.hide_zero_size && e.length == 0)
            && self.crawled.is_none_or(|only| only == e.is_crawled())
            && self.scope.as_ref().is_none_or(|scope| {
                scope.is_everything()
                    || Target::from_url(&e.url).is_none_or(|target| scope.allows(&target))
            })
            && self
                .only
                .as_ref()
                .is_none_or(|(_, ids)| ids.contains(&e.id))
            && self.marked.as_ref().is_none_or(|ids| ids.contains(&e.id))
            && self.time.is_none_or(|(from, to)| {
                millis(&e.timestamp).is_some_and(|at| (from..to).contains(&at))
            })
            && any(&self.host_filters, &e.host)
            && (any(&self.path_filters, &e.path) || any(&self.path_filters, &e.place()))
            && (self.method_filters.is_empty()
                || self
                    .method_filters
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case(&e.method)))
            && (self.status_classes.is_empty()
                || self.status_classes.contains(&(e.status_code / 100))
                // A connection that changed to another protocol went well.
                || (e.status_code / 100 == 1 && self.status_classes.contains(&2)))
            && (self.noted.contains(&e.id)
                || [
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
                .any(|part| contains(part, &self.search_query)))
    }
}

impl FilterState {
    pub(super) fn active_count(&self) -> usize {
        self.method_filters.len()
            + self.status_classes.len()
            + self.host_filters.len()
            + self.path_filters.len()
            + usize::from(self.only.is_some())
            + usize::from(self.only_in_scope)
            + usize::from(self.crawled.is_some())
            + self.mark_count()
    }

    fn mark_count(&self) -> usize {
        self.mark_filters.len() + usize::from(self.only_with_note)
    }

    fn criteria(&self, marks: &Marks) -> FilterCriteria {
        FilterCriteria {
            search_query: self.search_query.clone(),
            status_classes: self.status_classes.clone(),
            hide_zero_size: self.hide_zero_size,
            host_filters: self.host_filters.clone(),
            method_filters: self.method_filters.clone(),
            path_filters: self.path_filters.clone(),
            time: self.time,
            scope: self.only_in_scope.then(|| self.scope.clone()),
            only: self.only.clone(),
            crawled: self.crawled,
            marked: (self.mark_count() > 0).then(|| {
                marks.find(|mark| {
                    let has_color = mark.color.is_some_and(|c| self.mark_filters.contains(&c));
                    (self.mark_filters.is_empty() || has_color)
                        && (!self.only_with_note || !mark.note.trim().is_empty())
                })
            }),
            noted: match self.search_query.is_empty() {
                true => Default::default(),
                false => marks.find(|mark| contains(mark.note.as_bytes(), &self.search_query)),
            },
        }
    }

    pub(super) fn update_shown(
        &mut self,
        entries: &[Arc<HttpEntry>],
        version: u64,
        marks: &Marks,
    ) -> Arc<Vec<Arc<HttpEntry>>> {
        let criteria = self.criteria(marks);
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
                SortColumn::Id | SortColumn::Rarity | SortColumn::Value(_) => a.id.cmp(&b.id),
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
        assert!(f.criteria(&Marks::default()).matches(&e));
        f.host_filters = vec!["EXAMPLE".into()];
        f.status_classes = vec![4];
        f.method_filters = vec!["post".into()];
        f.search_query = "token=abc".into();
        assert!(f.criteria(&Marks::default()).matches(&e));
        f.path_filters = vec!["/admin".into()];
        assert!(!f.criteria(&Marks::default()).matches(&e));
        f.path_filters.clear();
        f.hide_zero_size = true;
        assert!(!f.criteria(&Marks::default()).matches(&e));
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
