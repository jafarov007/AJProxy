use std::sync::Arc;

use egui::{pos2, vec2, Align, Rect, Rounding, Ui};

use super::kit::*;
use super::syntax::Language;
use crate::extensions::{self, Extension, Finding};

const SEVERITIES: [&str; 4] = ["high", "medium", "low", "info"];

pub struct ExtensionsState {
    list: Vec<Arc<Extension>>,
    pub selected: Option<String>,
    /// The source of the selected extension while it is edited.
    draft: String,
    shows_log: bool,
    severity: Option<&'static str>,
    /// The selected one was just created and may be out of view.
    is_new: bool,
}

impl ExtensionsState {
    pub fn new(enabled: &[String]) -> Self {
        let mut state = Self::with(vec![]);
        state.reload(enabled);
        state
    }

    pub fn with(list: Vec<Arc<Extension>>) -> Self {
        Self {
            list,
            selected: None,
            draft: String::new(),
            shows_log: false,
            severity: None,
            is_new: false,
        }
    }

    fn reload(&mut self, enabled: &[String]) {
        self.list = extensions::load();
        extensions::set_active(&self.list, enabled);
        let selected = self
            .selected
            .take()
            .or(self.list.first().map(|e| e.id.clone()));
        self.select(selected);
    }

    pub fn select(&mut self, id: Option<String>) {
        let found = self.list.iter().find(|e| Some(&e.id) == id.as_ref());
        self.draft = found.map(|e| e.source.clone()).unwrap_or_default();
        self.selected = found.map(|e| e.id.clone());
    }

    /// Edits that a click elsewhere would throw away.
    fn has_edits(&self) -> bool {
        let found = self
            .list
            .iter()
            .find(|e| Some(&e.id) == self.selected.as_ref());
        found.is_some_and(|e| !e.is_built_in && e.source != self.draft)
    }
}

/// Returns the request that the user wants to see.
pub fn render(
    ui: &mut Ui,
    rect: Rect,
    state: &mut ExtensionsState,
    enabled: &mut Vec<String>,
) -> Option<u32> {
    let [left, right] = draggable(ui, "extensions", rect, false, -520.0, 360.0);
    let [top, bottom] = draggable(ui, "extensions_left", left, true, 234.0, 130.0);
    pane(ui, top, "installed", |ui| {
        installed(ui, top, state, enabled)
    });
    pane(ui, bottom, "extension", |ui| {
        source(ui, bottom, state, enabled)
    });
    pane(ui, right, "findings", |ui| findings(ui, right, state))
}

fn bar(rect: Rect, height: f32) -> [Rect; 3] {
    let (bar, rest) = rect.split_top_bottom_at_y(rect.top() + height);
    let left = Rect::from_min_max(bar.min + vec2(18.0, 0.0), bar.max);
    let right = Rect::from_min_max(bar.min, bar.max - vec2(10.0, 0.0));
    [left, right, rest]
}

fn installed(ui: &mut Ui, rect: Rect, state: &mut ExtensionsState, enabled: &mut Vec<String>) {
    let p = pal();
    let [left, right, rest] = bar(rect, 46.0);
    flow(ui, left, 7.0, |ui| {
        label(ui, "Installed", W::Wide, 13.5, p.t0)
    });
    flow_right(ui, right, 7.0, |ui| {
        if ui
            .add(btn("New extension").icon(icon::PLUS).primary())
            .clicked()
        {
            match extensions::create("extension", None) {
                Ok(id) => {
                    state.selected = Some(id);
                    state.is_new = true;
                    state.reload(enabled);
                }
                Err(error) => toast_error(ui.ctx(), format!("Could not create a file: {error}")),
            }
        }
        let reload = ui.add(btn("Reload").icon(icon::ARROW_CLOCKWISE));
        if reload.on_hover_text("Read the files again").clicked() {
            state.reload(enabled);
            toast(ui.ctx(), "Extensions reloaded");
        }
        let folder = extensions::dir().to_string_lossy().into_owned();
        let button = ui.add(icon_btn(icon::FOLDER_OPEN).ghost());
        if button
            .on_hover_text(format!(
                "Your extensions are in {folder}\nClick to copy the path"
            ))
            .clicked()
        {
            copy(ui, folder, "Path");
        }
    });

    let (head, body) = rest.split_top_bottom_at_y(rest.top() + 27.0);
    let is_narrow = rect.width() < 700.0;
    let widths = match is_narrow {
        true => [0.0, 124.0, 70.0, 80.0, 72.0, 64.0],
        false => [0.0, 150.0, 78.0, 190.0, 82.0, 64.0],
    };
    let table = Table::new(rect.x_range(), &widths);
    let time = if is_narrow {
        "Time"
    } else {
        "Time per message"
    };
    table.head(
        ui,
        head,
        &[
            "They run in this order",
            "Traffic",
            ">Messages",
            time,
            ">Findings",
            ">On",
        ],
    );

    let output = extensions::output();
    let per_message = |extension: &Extension| {
        output
            .usage
            .get(&extension.id)
            .filter(|usage| usage.messages > 0)
            .map(|usage| usage.time.as_secs_f64() * 1000.0 / usage.messages as f64)
    };
    let slowest = state
        .list
        .iter()
        .filter_map(|e| per_message(e))
        .fold(1.0, f64::max);
    let mut change = None;
    let mut selected = None;
    let position = |state: &ExtensionsState| {
        state
            .list
            .iter()
            .position(|e| Some(&e.id) == state.selected.as_ref())
    };
    let show = std::mem::take(&mut state.is_new)
        .then(|| position(state))
        .flatten();
    rows_to(
        ui,
        "extension_rows",
        body,
        39.0,
        state.list.len(),
        show,
        |ui, i, at| {
            let extension = &state.list[i];
            let is_on = enabled.contains(&extension.id);
            let is_selected = state.selected.as_ref() == Some(&extension.id);
            if row(ui, ("extension", &extension.id), at, is_selected).clicked() {
                selected = Some(extension.id.clone());
            }
            let place = table.cell(at, 0);
            let number = (i + 1).to_string();
            let end = cell(ui, place, Align::Min, &number, font(W::Mono, 12.0), p.t2).right();
            let mut place = Rect::from_min_max(pos2(end + 12.0, place.top()), place.max);
            let color = if is_on || is_selected { p.t0 } else { p.t1 };
            let end = cell(
                ui,
                place,
                Align::Min,
                &extension.name,
                font(W::Semi, 13.0),
                color,
            )
            .right();
            place.min.x = end + 8.0;
            let error = extension
                .error()
                .or(output.errors.get(&extension.id).map(String::as_str));
            if let Some(error) = error {
                let center = pos2(place.left() + 7.0, place.center().y);
                glyph_fill(ui, center, icon_fill::WARNING, 15.0, status_text(500));
                let spot = Rect::from_center_size(center, vec2(18.0, 18.0));
                ui.interact(spot, ui.id().with(("error", i)), egui::Sense::hover())
                    .on_hover_text(error);
                place.min.x += 21.0;
            }
            if place.width() > 30.0 {
                cell(
                    ui,
                    place,
                    Align::Min,
                    &about(extension),
                    font(W::Regular, 12.0),
                    p.t2,
                );
            }
            let hooks = extension.hooks;
            let (does, color) = match (hooks.request, hooks.response) {
                (true, true) => ("Changes traffic", p.req),
                (true, false) => ("Changes requests", p.req),
                (false, true) => ("Changes responses", p.res),
                _ if hooks.captured => ("Watches", if is_selected { p.t0 } else { p.t1 }),
                _ => ("", p.t1),
            };
            cell(
                ui,
                table.cell(at, 1),
                Align::Min,
                does,
                font(W::Regular, 13.0),
                color,
            );
            if let Some(usage) = output.usage.get(&extension.id) {
                let text = thousands(usage.messages);
                cell(
                    ui,
                    table.cell(at, 2),
                    Align::Max,
                    &text,
                    font(W::Regular, 13.0),
                    color_of(is_selected),
                );
            }
            if let Some(time) = per_message(extension) {
                let mut place = table.cell(at, 3);
                let is_slow = time > 1.0;
                if !is_narrow {
                    let width = (time / slowest * 90.0).max(2.0) as f32;
                    let size = vec2(width, 8.0);
                    let bar = Rect::from_min_size(pos2(place.left(), at.center().y - 4.0), size);
                    let color = if is_slow { p.chart[2] } else { p.chart[0] };
                    ui.painter().rect_filled(bar, Rounding::same(1.5), color);
                    place.min.x += 99.0;
                }
                let text = match time {
                    t if t < 0.1 => format!("{t:.2} ms"),
                    t if t < 10.0 => format!("{t:.1} ms"),
                    t => format!("{t:.0} ms"),
                };
                let (font, color) = match is_slow {
                    true => (font(W::Semi, 13.0), p.t0),
                    false => (font(W::Regular, 12.0), p.t2),
                };
                cell(ui, place, Align::Min, &text, font, color);
            }
            let found = output
                .findings
                .iter()
                .filter(|f| f.extension == extension.name)
                .count();
            if found > 0 {
                let text = thousands(found);
                cell(
                    ui,
                    table.cell(at, 4),
                    Align::Max,
                    &text,
                    font(W::Regular, 13.0),
                    p.t0,
                );
            }
            flow_right(ui, table.cell(at, 5), 0.0, |ui| {
                let mut on = is_on;
                let can_run = extension.error().is_none();
                ui.add_enabled_ui(can_run, |ui| {
                    if toggle(ui, &mut on, false).changed() {
                        change = Some((extension.id.clone(), on));
                    }
                });
            });
        },
    );
    drop(output);

    if let Some((id, on)) = change {
        enabled.retain(|other| *other != id);
        if on {
            enabled.push(id);
        }
        extensions::set_active(&state.list, enabled);
    } else if selected.is_some() && selected != state.selected {
        if state.has_edits() {
            toast_error(ui.ctx(), "Save or undo your changes first");
        } else {
            state.select(selected);
        }
    }
}

fn color_of(is_selected: bool) -> egui::Color32 {
    if is_selected {
        pal().t0
    } else {
        pal().t1
    }
}

fn about(extension: &Extension) -> String {
    [&extension.version, &extension.author]
        .into_iter()
        .filter(|text| !text.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(" by ")
}

fn source(ui: &mut Ui, rect: Rect, state: &mut ExtensionsState, enabled: &[String]) {
    let p = pal();
    let found = state
        .list
        .iter()
        .find(|e| Some(&e.id) == state.selected.as_ref());
    let Some(extension) = found.cloned() else {
        let hint = "Select one above to see what it does.";
        return empty(ui, rect, icon::PUZZLE_PIECE, "No extension selected", hint);
    };
    let [left, right, rest] = bar(rect, 52.0);
    let mut end = right.right();
    let mut reload = false;
    flow_right(ui, right, 7.0, |ui| {
        if state.shows_log {
            if ui.add(btn("Clear").icon(icon::TRASH).ghost()).clicked() {
                extensions::output().log.clear();
            }
        } else if extension.is_built_in {
            let button = ui.add(btn("Edit a copy").icon(icon::COPY));
            if button
                .on_hover_text("Included extensions cannot be changed")
                .clicked()
            {
                match extensions::create(&extension.id, Some(&extension.source)) {
                    Ok(id) => {
                        state.selected = Some(id);
                        state.is_new = true;
                        reload = true;
                    }
                    Err(error) => toast_error(ui.ctx(), format!("Could not copy it: {error}")),
                }
            }
        } else {
            let is_edited = state.draft != extension.source;
            let button = btn("Save")
                .icon(icon::FLOPPY_DISK)
                .primary()
                .enabled(is_edited);
            if ui.add(button).clicked() && is_edited {
                match extensions::save(&extension.id, &state.draft) {
                    Ok(()) => reload = true,
                    Err(error) => toast_error(ui.ctx(), format!("Could not save it: {error}")),
                }
            }
            if is_edited && ui.add(btn("Undo").ghost()).clicked() {
                state.draft.clone_from(&extension.source);
            }
        }
        seg(
            ui,
            &mut state.shows_log,
            &[(false, "Source"), (true, "Log")],
            false,
        );
        end = ui.min_rect().left();
    });
    let line = |top: f32| {
        Rect::from_min_max(
            pos2(left.left(), rect.top() + top),
            pos2(end - 12.0, rect.top() + top + 18.0),
        )
    };
    cell(
        ui,
        line(8.0),
        Align::Min,
        &extension.name,
        font(W::Semi, 13.0),
        p.t0,
    );
    let description = match extension.description.as_str() {
        "" => "No description",
        text => text,
    };
    cell(
        ui,
        line(26.0),
        Align::Min,
        description,
        font(W::Regular, 12.0),
        p.t2,
    );
    if reload {
        state.reload(enabled);
        return;
    }

    if state.shows_log {
        let text = extensions::output()
            .log
            .iter()
            .filter(|(name, _)| *name == extension.name || name == "AJProxy")
            .map(|(_, text)| format!("{text}\n"))
            .collect::<String>();
        if text.is_empty() {
            let hint = "Texts that the extension gives to log() appear here.";
            return empty(ui, rest, icon::LIST_BULLETS, "Nothing yet", hint);
        }
        code_view(
            ui,
            rest,
            "extension_log",
            &text,
            Language::Plain,
            &Notes::default(),
        );
        return;
    }
    let mut rest = rest;
    let running_error = extensions::output().errors.get(&extension.id).cloned();
    if let Some(error) = extension.error().map(str::to_string).or(running_error) {
        let at = rest.min + vec2(12.0, 4.0);
        let height = notice(
            ui,
            at,
            rest.width() - 24.0,
            icon::WARNING,
            &error,
            status_text(500),
        );
        rest.min.y += height + 8.0;
    }
    if extension.is_built_in {
        let text = &extension.source;
        code_view(
            ui,
            rest,
            "extension_source",
            text,
            Language::Script,
            &Notes::default(),
        );
    } else {
        let text = &mut state.draft;
        code_edit(
            ui,
            rest,
            "extension_source",
            text,
            Language::Script,
            &Notes::default(),
        );
    }
}

fn findings(ui: &mut Ui, rect: Rect, state: &mut ExtensionsState) -> Option<u32> {
    let p = pal();
    let all: Vec<Finding> = {
        let mut findings = extensions::output().findings.clone();
        findings.sort_by_key(|f| SEVERITIES.iter().position(|s| *s == f.severity));
        findings
    };
    let count = |severity: &str| all.iter().filter(|f| f.severity == severity).count();
    let [left, right, rest] = bar(rect, 46.0);
    flow(ui, left, 9.0, |ui| {
        label(ui, "Findings", W::Wide, 13.5, p.t0);
        if !all.is_empty() {
            strong(ui, thousands(all.len()));
        }
    });
    flow_right(ui, right, 7.0, |ui| {
        if !all.is_empty() && ui.add(btn("Clear").icon(icon::TRASH).ghost()).clicked() {
            extensions::output().findings.clear();
        }
        let title = match state.severity {
            Some(severity) => format!("Only {severity}"),
            None => "All severities".to_string(),
        };
        menu(ui, "severity", btn(title).caret(), |ui| {
            if item(ui, "All severities", state.severity.is_none()) {
                state.severity = None;
            }
            for severity in SEVERITIES {
                let text = format!("Only {severity}, {}", count(severity));
                if item(ui, &text, state.severity == Some(severity)) {
                    state.severity = Some(severity);
                }
            }
        });
    });
    let shown: Vec<_> = all
        .iter()
        .filter(|f| state.severity.is_none_or(|severity| f.severity == severity))
        .collect();
    if shown.is_empty() {
        let (title, hint) = match all.is_empty() {
            true => (
                "No findings",
                "Extensions list here what they find in new traffic.",
            ),
            false => ("None of this severity", "Choose another severity above."),
        };
        empty(ui, rest, icon::PUZZLE_PIECE, title, hint);
        return None;
    }
    let mut clicked = None;
    rows(ui, "findings", rest, 57.0, shown.len(), |ui, i, at| {
        let finding = shown[i];
        let response = row(ui, ("finding", i), at, false);
        if i > 0 {
            hline(ui, at.x_range(), at.top());
        }
        let color = match finding.severity.as_str() {
            "high" => p.chart[3],
            "medium" => p.chart[2],
            "low" => p.chart[0],
            _ => p.res,
        };
        ui.painter()
            .circle_filled(pos2(at.left() + 22.0, at.center().y), 4.0, color);
        let place = at.with_min_x(at.left() + 33.0);
        cell(
            ui,
            place,
            Align::Min,
            &finding.severity,
            font(W::Regular, 13.0),
            p.t0,
        );
        let mut end = at.right() - 14.0;
        flow_right(ui, at.with_max_x(end), 11.0, |ui| {
            let number = finding.entry_id.to_string();
            let button = ui.add(btn(number).small());
            if button
                .on_hover_text("Show the request in History")
                .clicked()
            {
                clicked = Some(finding.entry_id);
            }
            muted(
                ui,
                match finding.count {
                    1 => "once".to_string(),
                    n => format!("{} times", thousands(n)),
                },
            );
            end = ui.min_rect().left();
        });
        let line = |top: f32| {
            Rect::from_min_max(
                at.min + vec2(99.0, top),
                pos2(end - 11.0, at.top() + top + 18.0),
            )
        };
        cell(
            ui,
            line(10.5),
            Align::Min,
            &finding.title,
            font(W::Semi, 13.0),
            p.t0,
        );
        let url = finding
            .url
            .split_once("://")
            .map_or(finding.url.as_str(), |(_, url)| url);
        cell(ui, line(28.5), Align::Min, url, font(W::Mono, 12.0), p.t2);

        let detail = match finding.detail.as_str() {
            "" => format!("Found by {}", finding.extension),
            detail => format!("{detail}\nFound by {}", finding.extension),
        };
        let response = response.on_hover_text(detail);
        if response.clicked() {
            clicked = Some(finding.entry_id);
        }
        response.context_menu(|ui| {
            if item_icon(ui, icon::LIST_BULLETS, "Show in History", "") {
                clicked = Some(finding.entry_id);
            }
            if !finding.detail.is_empty() && item_icon(ui, icon::COPY, "Copy what was found", "") {
                copy(ui, finding.detail.clone(), "Finding");
            }
            if item_icon(ui, icon::COPY, "Copy URL", "") {
                copy(ui, finding.url.clone(), "URL");
            }
        });
    });
    clicked
}
