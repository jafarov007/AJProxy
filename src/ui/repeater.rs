use egui::{Key, Modifiers, Ui};

use super::widgets::*;
use crate::models::*;
use crate::repeater::{as_curl, InFlight};
use crate::theme::*;

/// Returns a request when the user sends it to Intruder.
pub fn render(
    ui: &mut Ui,
    tabs: &mut Vec<RepeaterTab>,
    active: &mut usize,
) -> Option<OutgoingRequest> {
    if tabs.is_empty() {
        tabs.push(RepeaterTab::blank(1));
    }
    *active = (*active).min(tabs.len() - 1);

    strip(ui, tabs, active);
    ui.add_space(4.0);

    for tab in tabs.iter_mut() {
        receive(tab);
    }

    let tab = &mut tabs[*active];
    let mut to_intruder = false;
    target_bar(ui, tab, &mut to_intruder);
    ui.add_space(2.0);

    let RepeaterTab {
        draft,
        fix_content_length,
        in_flight,
        answer,
        ..
    } = &mut *tab;
    split(
        ui,
        "repeater_split",
        |ui| {
            pane_with(
                ui,
                "Request",
                draft,
                |ui, draft| {
                    if icon_button(ui, icon::COPY, "Copy request").clicked() {
                        copy(ui, draft.text.clone(), "Request");
                    }
                    checkbox(ui, fix_content_length, "Update Content-Length");
                },
                |ui, draft| draft_edit(ui, "repeater_request", draft),
            );
        },
        |ui| response_pane(ui, in_flight, answer),
    );

    to_intruder.then(|| OutgoingRequest {
        target: tab.target(),
        draft: tab.draft.clone(),
    })
}

fn receive(tab: &mut RepeaterTab) {
    let Some(reply) = tab.in_flight.as_ref().and_then(|f| f.poll()) else {
        return;
    };
    tab.in_flight = None;
    let duration_ms = reply.duration.as_millis() as u64;
    tab.answer = Some(match reply.result {
        Ok(response) => RepeaterAnswer {
            text: message_text(&response.head, &response.body),
            status: response.status(),
            size: response.body.len(),
            duration_ms,
            is_error: false,
        },
        Err(error) => RepeaterAnswer {
            text: error,
            status: 0,
            size: 0,
            duration_ms,
            is_error: true,
        },
    });
}

fn response_pane(ui: &mut Ui, in_flight: &mut Option<InFlight>, answer: &Option<RepeaterAnswer>) {
    pane(
        ui,
        "Response",
        |ui| {
            let Some(answer) = answer
                .as_ref()
                .filter(|a| !a.is_error && in_flight.is_none())
            else {
                return;
            };
            if icon_button(ui, icon::COPY, "Copy response").clicked() {
                copy(ui, answer.text.clone(), "Response");
            }
            ui.label(muted(format!("{} ms", answer.duration_ms)));
            ui.label(muted(format_size(answer.size)));
            badge(ui, &answer.status.to_string(), status_color(answer.status));
        },
        |ui| match (&in_flight, answer) {
            (Some(flight), _) => {
                let waited = format!("{} s", flight.started.elapsed().as_secs());
                empty_state(ui, icon::HOURGLASS, "Waiting for the response", &waited);
            }
            (None, Some(answer)) if answer.is_error => {
                empty_state(ui, icon::WARNING, "The request failed", &answer.text);
            }
            (None, Some(answer)) => {
                code_view(ui, "repeater_response", &answer.text);
            }
            (None, None) => empty_state(
                ui,
                icon::PAPER_PLANE_TILT,
                "No response yet",
                "Set the target and press Send, or Ctrl+Enter.",
            ),
        },
    );
}

fn strip(ui: &mut Ui, tabs: &mut Vec<RepeaterTab>, active: &mut usize) {
    let names: Vec<String> = tabs.iter().map(|t| t.name.clone()).collect();
    let count = tabs.len();
    let mut swap = None;
    let mut close = None;
    let result = tab_strip(ui, "repeater_tabs", &names, *active, |ui, i| {
        ui.set_min_width(200.0);
        ui.horizontal(|ui| {
            ui.label("Name");
            field(ui, &mut tabs[i].name, "", 140.0);
        });
        ui.separator();
        if ui.button(with_icon(icon::COPY, "Copy request")).clicked() {
            copy(ui, tabs[i].draft.text.clone(), "Request");
            ui.close_menu();
        }
        if ui
            .button(with_icon(icon::TERMINAL_WINDOW, "Copy as cURL"))
            .clicked()
        {
            copy(
                ui,
                as_curl(&tabs[i].target(), &tabs[i].draft),
                "cURL command",
            );
            ui.close_menu();
        }
        ui.separator();
        if ui
            .add_enabled(i > 0, egui::Button::new("Move left"))
            .clicked()
        {
            swap = Some((i, i - 1));
            ui.close_menu();
        }
        if ui
            .add_enabled(i + 1 < count, egui::Button::new("Move right"))
            .clicked()
        {
            swap = Some((i, i + 1));
            ui.close_menu();
        }
        if ui.button("Close").clicked() {
            close = Some(i);
            ui.close_menu();
        }
    });

    if let Some(i) = result.select {
        *active = i;
    }
    if result.add {
        tabs.push(RepeaterTab::blank(tabs.len() + 1));
        *active = tabs.len() - 1;
    }
    if let Some((from, to)) = swap {
        tabs.swap(from, to);
        if *active == from {
            *active = to;
        } else if *active == to {
            *active = from;
        }
    }
    if let Some(i) = close.or(result.close) {
        tabs.remove(i);
        if tabs.is_empty() {
            tabs.push(RepeaterTab::blank(1));
        }
        if i < *active {
            *active -= 1;
        }
        *active = (*active).min(tabs.len() - 1);
    }
}

fn target_bar(ui: &mut Ui, tab: &mut RepeaterTab, to_intruder: &mut bool) {
    ui.horizontal(|ui| {
        if segmented(ui, &mut tab.is_tls, &[(true, "HTTPS"), (false, "HTTP")]) {
            tab.target_port = if tab.is_tls { "443" } else { "80" }.into();
        }
        mono_field(ui, &mut tab.target_host, "example.com", 280.0);
        ui.label(muted(":"));
        mono_field(ui, &mut tab.target_port, "443", 52.0);

        // The request line decides, so that both always say the same.
        let before = protocol(&tab.draft.text).to_string();
        let mut chosen = before.clone();
        egui::ComboBox::from_id_source("repeater_protocol")
            .width(92.0)
            .selected_text(&before)
            .show_ui(ui, |ui| {
                for version in ["HTTP/1.1", "HTTP/2", "HTTP/3"] {
                    ui.selectable_value(&mut chosen, version.to_string(), version);
                }
            });
        if chosen != before {
            set_protocol(&mut tab.draft.text, &chosen);
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if tab.in_flight.is_some() {
                if ui.add(danger(with_icon(icon::X, "Cancel"))).clicked() {
                    tab.in_flight = None;
                }
            } else {
                let ready = !tab.target_host.trim().is_empty();
                let send = ui
                    .add_enabled(ready, primary(with_icon(icon::PAPER_PLANE_RIGHT, "Send")))
                    .on_hover_text("Ctrl+Enter")
                    .on_disabled_hover_text("Enter a host first");
                let shortcut = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
                if send.clicked() || (shortcut && ready) {
                    let ctx = ui.ctx().clone();
                    tab.in_flight = Some(InFlight::send(
                        tab.target(),
                        &tab.draft,
                        tab.fix_content_length,
                        move || ctx.request_repaint(),
                    ));
                }
            }
            if ui
                .add(secondary(with_icon(icon::CROSSHAIR, "Intruder")))
                .clicked()
            {
                *to_intruder = true;
            }
        });
    });
}

/// The version at the end of the request line.
fn protocol(request: &str) -> &str {
    let line = request.lines().next().unwrap_or_default();
    line.rfind(" HTTP/")
        .map_or("HTTP/1.1", |start| line[start..].trim())
}

/// Replaces the version at the end of the request line and nothing else.
fn set_protocol(request: &mut String, protocol: &str) {
    let end = request.find(['\r', '\n']).unwrap_or(request.len());
    if let Some(start) = request[..end].rfind(" HTTP/") {
        request.replace_range(start + 1..end, protocol);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_change_only_touches_the_request_line() {
        let mut request = String::from("GET /a HTTP/1.1\r\nX: HTTP/1.1\r\n\r\nbody HTTP/1.1");
        set_protocol(&mut request, "HTTP/2");
        assert_eq!(request, "GET /a HTTP/2\r\nX: HTTP/1.1\r\n\r\nbody HTTP/1.1");
        assert_eq!(protocol(&request), "HTTP/2");
    }
}
