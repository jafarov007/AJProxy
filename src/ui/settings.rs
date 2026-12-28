use egui::{Margin, RichText, ScrollArea, Ui};

use super::widgets::*;
use crate::models::*;
use crate::proxy::listener::{self, State};
use crate::proxy::{cert, cert_installer};
use crate::theme::*;

pub fn render(ui: &mut Ui, settings: &mut AppSettings) {
    ScrollArea::vertical()
        .id_source("settings")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(920.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            listener_section(ui, settings);
            certificate_section(ui, settings);
            storage_section(ui, settings);
            noise_section(ui, settings);
            match_section(ui, &mut settings.match_rules);
            header_section(ui, &mut settings.header_injection_rules);
        });
}

fn section(
    ui: &mut Ui,
    title: &str,
    hint: &str,
    action: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui),
) {
    surface().inner_margin(Margin::same(16.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            ui.label(strong(title).size(14.5));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), action);
        });
        ui.add(egui::Label::new(muted(hint)).wrap(true));
        ui.add_space(6.0);
        body(ui);
    });
}

fn listener_section(ui: &mut Ui, settings: &mut AppSettings) {
    let mut changed = false;
    let mut add = false;
    let mut retry = false;
    section(
        ui,
        "Proxy listeners",
        "Clients send their traffic to these addresses. Use 0.0.0.0 to accept other devices on your network.",
        |ui| {
            let button = secondary(with_icon(icon::PLUS, "Add listener"));
            add = ui.add(button).clicked();
        },
        |ui| {
            let mut index = 0;
            let is_only = settings.listeners.len() == 1;
            settings.listeners.retain_mut(|config| {
                index += 1;
                let (row_changed, keep) = listener_row(ui, index, config, is_only);
                changed |= row_changed || !keep;
                keep
            });
            for config in settings.listeners.iter().filter(|l| l.enabled) {
                let address = config.address();
                if let State::Failed(error) = listener::state(config) {
                    ui.horizontal(|ui| {
                        let text = format!("Not listening on {address}: {error}");
                        notice(ui, icon::WARNING, &text, ACCENT_RED);
                        retry |= ui.add(secondary("Try again")).clicked();
                    });
                } else if config.bind_address.trim() == "0.0.0.0" {
                    let own = format!("{}:{}", listener::get_local_ip(), config.bind_port);
                    ui.label(muted(format!(
                        "Other devices can use {own}. Opening it in their browser offers the certificate."
                    )));
                }
            }
        },
    );
    if add {
        let port = settings
            .listeners
            .iter()
            .map(|l| l.bind_port)
            .max()
            .unwrap_or(8079);
        let bind_port = port.checked_add(1).unwrap_or(8080);
        settings.listeners.push(ProxyListenerConfig {
            bind_port,
            ..Default::default()
        });
    }
    if changed || add || retry {
        listener::sync_listeners(&settings.listeners);
    }
}

/// Returns whether the listener changed and whether to keep it.
fn listener_row(
    ui: &mut Ui,
    index: usize,
    config: &mut ProxyListenerConfig,
    is_only: bool,
) -> (bool, bool) {
    let mut changed = false;
    let mut keep = true;
    ui.horizontal(|ui| {
        changed |= switch(ui, &mut config.enabled, "", ACCENT_BLUE_FILL)
            .on_hover_text("Enabled")
            .changed();
        ui.label("Address");
        // Applied when done typing, a half-typed address would only fail.
        let address = mono_field(ui, &mut config.bind_address, "127.0.0.1", 130.0);
        changed |= address.lost_focus();
        ui.label("Port");
        let port = egui::DragValue::new(&mut config.bind_port).clamp_range(1..=65535);
        let port = ui.add(port.update_while_editing(false));
        changed |= port.changed();
        ui.add_space(10.0);
        ui.label("Protocol");
        egui::ComboBox::from_id_source(("listener_protocol", index))
            .selected_text(Protocol::ALL[config.protocol as usize].1)
            .show_ui(ui, |ui| {
                for (protocol, name, hint) in Protocol::ALL {
                    changed |= ui
                        .selectable_value(&mut config.protocol, protocol, name)
                        .on_hover_text(hint)
                        .changed();
                }
            });
        changed |= checkbox(ui, &mut config.tls_mitm, "Decrypt TLS").changed();
        ui.add_space(10.0);
        match listener::state(config) {
            State::Running => badge(ui, "Running", ACCENT_GREEN),
            State::Failed(_) => badge(ui, "Failed", ACCENT_RED),
            State::Off => badge(ui, "Off", TEXT_2),
        };
        if !is_only {
            keep = !icon_button(ui, icon::TRASH, "Delete listener").clicked();
        }
    });
    (changed, keep)
}

fn certificate_section(ui: &mut Ui, settings: &mut AppSettings) {
    if let Some(outcome) = cert_installer::take_outcome() {
        settings.cert_message = Some(outcome);
    }
    let is_busy = cert_installer::is_running();
    let authority = cert::authority();
    section(
        ui,
        "CA certificate",
        "Clients must trust this certificate before AJProxy can show their HTTPS traffic. \
         The browser opened by AJProxy already does.",
        |ui| {
            if authority.is_ok() {
                badge(ui, "Ready", ACCENT_GREEN);
            } else {
                badge(ui, "Not usable", ACCENT_RED);
            }
        },
        |ui| {
            match &authority {
                Ok(authority) => {
                    ui.label(mono(cert::get_cert_path().to_string_lossy()).color(TEXT_2));
                    let fingerprint = authority.fingerprint().unwrap_or_default();
                    ui.label(
                        mono(format!("SHA-256 {fingerprint}"))
                            .color(TEXT_2)
                            .size(11.0),
                    );
                }
                Err(error) => {
                    notice(ui, icon::WARNING, &error.to_string(), ACCENT_RED);
                }
            }
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!is_busy, |ui| {
                    let trust = primary(with_icon(icon::SHIELD_CHECK, "Trust on this computer"));
                    if ui.add(trust).clicked() {
                        settings.cert_message = None;
                        cert_installer::start(cert_installer::Action::Trust);
                    }
                    if ui.add(secondary("Remove trust")).clicked() {
                        settings.cert_message = None;
                        cert_installer::start(cert_installer::Action::Distrust);
                    }
                });
                certificate_files(ui, settings);
            });
            if is_busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Your system may ask for a password.");
                });
            }
            match &settings.cert_message {
                Some(Ok(message)) => notice(ui, icon::CHECK, message, ACCENT_GREEN),
                Some(Err(message)) => notice(ui, icon::WARNING, message, ACCENT_RED),
                None => {}
            }
        },
    );
}

fn certificate_files(ui: &mut Ui, settings: &mut AppSettings) {
    let mut finish = |result: Result<(), Box<dyn std::error::Error>>, done: &str| {
        settings.cert_message = Some(result.map(|_| done.to_string()).map_err(|e| e.to_string()));
    };
    if ui
        .add(secondary(with_icon(icon::DOWNLOAD_SIMPLE, "Export")))
        .clicked()
    {
        let dialog = rfd::FileDialog::new()
            .set_file_name("ajproxy_ca.crt")
            .add_filter("Certificate", &["crt", "pem"]);
        if let Some(path) = dialog.save_file() {
            finish(cert::export(&path), "Certificate exported");
        }
    }
    let import = ui
        .add(secondary("Import"))
        .on_hover_text("Select a CA certificate together with its private key");
    if import.clicked() {
        let dialog = rfd::FileDialog::new()
            .set_title("Select the certificate and its private key")
            .add_filter("Certificate and key", &["crt", "pem", "cer", "der", "key"]);
        if let Some(paths) = dialog.pick_files() {
            finish(
                cert::import(&paths),
                "Certificate imported. Clients have to trust it.",
            );
        }
    }
    ui.menu_button("Create new", |ui| {
        ui.label(muted("Clients that trust the current certificate"));
        ui.label(muted("will have to trust the new one."));
        if ui.add(danger("Replace certificate")).clicked() {
            finish(
                cert::create_new(),
                "New certificate created. Clients have to trust it.",
            );
            ui.close_menu();
        }
    });
}

fn storage_section(ui: &mut Ui, settings: &mut AppSettings) {
    section(
        ui,
        "Saved data",
        "Settings are always saved. Traffic can contain passwords, only your user account can read the files.",
        |_| {},
        |ui| {
            checkbox(ui, &mut settings.keep_traffic, "Keep traffic and open tabs between starts")
                .on_hover_text("Turning this off deletes the saved files");
            ui.label(mono(crate::storage::dir().to_string_lossy()).color(TEXT_2));
        },
    );
}

fn noise_section(ui: &mut Ui, settings: &mut AppSettings) {
    section(
        ui,
        "Noise filters",
        "Matching requests still pass through the proxy. They are hidden from the lists and never held.",
        |_| {},
        |ui| {
            checkbox(ui, &mut settings.filter_scripts_styles_fonts, "Scripts, styles and fonts");
            checkbox(ui, &mut settings.filter_images_media, "Images and media");
            checkbox(ui, &mut settings.filter_noisy_domains,
                "Google, Yandex and Cloudflare challenge domains",
            );
        },
    );
}

fn match_section(ui: &mut Ui, rules: &mut Vec<InterceptRule>) {
    let before = rules.len();
    let mut add = false;
    let mut changed = false;
    section(
        ui,
        "Match and replace",
        "Rewrites requests on their way to the server.",
        |ui| {
            add = ui
                .add(secondary(with_icon(icon::PLUS, "Add rule")))
                .clicked()
        },
        |ui| {
            if rules.is_empty() {
                ui.label(RichText::new("No rules yet.").color(TEXT_2));
            }
            let mut index = 0;
            rules.retain_mut(|rule| {
                index += 1;
                let mut keep = true;
                ui.horizontal(|ui| {
                    changed |= checkbox(ui, &mut rule.enabled, "")
                        .on_hover_text("Enabled")
                        .changed();
                    egui::ComboBox::from_id_source(("match_type", index))
                        .width(120.0)
                        .selected_text(&rule.match_type)
                        .show_ui(ui, |ui| {
                            for kind in ["Header", "Request Body", "URL / Path", "Anywhere"] {
                                changed |= ui
                                    .selectable_value(&mut rule.match_type, kind.to_string(), kind)
                                    .changed();
                            }
                        });
                    changed |= mono_field(ui, &mut rule.pattern, "Find", 250.0).changed();
                    ui.label(muted(icon::ARROW_RIGHT));
                    changed |= mono_field(ui, &mut rule.action, "Replace with", 250.0).changed();
                    keep = !icon_button(ui, icon::TRASH, "Delete rule").clicked();
                });
                keep
            });
        },
    );
    if add {
        rules.push(InterceptRule {
            enabled: true,
            match_type: "Header".into(),
            pattern: String::new(),
            action: String::new(),
        });
    }
    if changed || rules.len() != before {
        listener::update_match_rules(rules.clone());
    }
}

fn header_section(ui: &mut Ui, rules: &mut Vec<HeaderInjectionRule>) {
    let before = rules.len();
    let mut add = false;
    let mut changed = false;
    section(
        ui,
        "Added headers",
        "Sets a header on every request whose host contains the given text. Use * for all hosts.",
        |ui| {
            add = ui
                .add(secondary(with_icon(icon::PLUS, "Add header")))
                .clicked()
        },
        |ui| {
            if rules.is_empty() {
                ui.label(RichText::new("No headers yet.").color(TEXT_2));
            }
            rules.retain_mut(|rule| {
                let mut keep = true;
                ui.horizontal(|ui| {
                    changed |= checkbox(ui, &mut rule.enabled, "")
                        .on_hover_text("Enabled")
                        .changed();
                    changed |= mono_field(ui, &mut rule.scope, "* or host", 150.0).changed();
                    changed |= mono_field(ui, &mut rule.header_name, "Header", 190.0).changed();
                    ui.label(muted(":"));
                    changed |= mono_field(ui, &mut rule.header_value, "Value", 270.0).changed();
                    keep = !icon_button(ui, icon::TRASH, "Delete header").clicked();
                });
                keep
            });
        },
    );
    if add {
        rules.push(HeaderInjectionRule {
            enabled: true,
            scope: "*".into(),
            ..Default::default()
        });
    }
    if changed || rules.len() != before {
        listener::update_header_injection_rules(rules.clone());
    }
}
