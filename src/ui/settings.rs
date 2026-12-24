use egui::{Margin, RichText, ScrollArea, Ui};

use super::status_bar::is_listening;
use super::widgets::*;
use crate::models::*;
use crate::proxy::{cert, listener};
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
    // The engine supports several listeners, the screen edits a single one.
    let count_before = settings.listeners.len();
    settings.listeners.truncate(1);
    if settings.listeners.is_empty() {
        settings.listeners.push(ProxyListenerConfig::default());
    }
    let mut changed = settings.listeners.len() != count_before;
    let running = is_listening(settings);

    section(
        ui,
        "Proxy listener",
        "Use 0.0.0.0 to accept connections from other devices on your network.",
        |ui| {
            if running {
                badge(ui, "Running", ACCENT_GREEN);
            } else {
                badge(ui, "Stopped", ACCENT_RED);
            }
        },
        |ui| {
            let config = &mut settings.listeners[0];
            ui.horizontal(|ui| {
                changed |= switch(ui, &mut config.enabled, "Enabled", ACCENT_BLUE_FILL).changed();
                ui.add_space(10.0);
                ui.label("Address");
                changed |= mono_field(ui, &mut config.bind_address, "127.0.0.1", 130.0).changed();
                ui.label("Port");
                let port = egui::DragValue::new(&mut config.bind_port).clamp_range(1..=65535);
                changed |= ui.add(port).changed();
                ui.add_space(10.0);
                ui.label("Protocol");
                egui::ComboBox::from_id_source("listener_protocol")
                    .selected_text(&config.protocol)
                    .show_ui(ui, |ui| {
                        for name in ["Auto", "HTTP/1.1", "HTTP/2"] {
                            ui.selectable_value(&mut config.protocol, name.to_string(), name);
                        }
                    });
                checkbox(ui, &mut config.tls_mitm, "Decrypt TLS");
            });
            if config.bind_address.trim() == "0.0.0.0" {
                let address = format!("{}:{}", listener::get_local_ip(), config.bind_port);
                ui.label(muted(format!("Other devices can use {address}")));
            }
        },
    );

    settings.sync_active_listener();
    if changed {
        listener::sync_listeners(&settings.listeners);
    }
}

fn certificate_section(ui: &mut Ui, settings: &mut AppSettings) {
    let path = cert::get_cert_path();
    let exists = path.exists();
    section(
        ui,
        "CA certificate",
        "Clients must trust this certificate before AJProxy can show their HTTPS traffic.",
        |ui| {
            if exists {
                badge(ui, "Ready", ACCENT_GREEN);
            } else {
                badge(ui, "Missing", ACCENT_RED);
            }
        },
        |ui| {
            ui.label(mono(path.to_string_lossy()).color(TEXT_2));
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(primary(with_icon(
                        icon::SHIELD_CHECK,
                        "Trust on this computer",
                    )))
                    .clicked()
                {
                    settings.cert_status_msg = match cert::install_ca_system_wide() {
                        Ok(message) => message,
                        Err(e) => format!("❌ {e}"),
                    };
                }
                if ui
                    .add(secondary(with_icon(icon::DOWNLOAD_SIMPLE, "Export")))
                    .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_file_name("ajproxy_ca.crt")
                        .add_filter("Certificate", &["crt", "pem"])
                        .save_file()
                    {
                        report(
                            settings,
                            cert::export_ca_cert(&path),
                            "Certificate exported",
                        );
                    }
                }
                if ui.add(secondary("Import")).clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Certificate", &["crt", "pem", "cer", "key"])
                        .pick_file()
                    {
                        report(
                            settings,
                            cert::import_ca_cert(&path),
                            "Certificate imported",
                        );
                    }
                }
                ui.menu_button("Create new", |ui| {
                    ui.label(muted("Clients that trust the current certificate"));
                    ui.label(muted("will have to trust the new one."));
                    if ui.add(danger("Replace certificate")).clicked() {
                        report(
                            settings,
                            cert::generate_and_save_ca(),
                            "New certificate created",
                        );
                        ui.close_menu();
                    }
                });
            });
            if !settings.cert_status_msg.is_empty() {
                let failed = settings.cert_status_msg.starts_with('❌');
                let text = settings
                    .cert_status_msg
                    .trim_start_matches(['❌', '✅', ' ']);
                if failed {
                    notice(ui, icon::WARNING, text, ACCENT_RED);
                } else {
                    notice(ui, icon::CHECK, text, ACCENT_GREEN);
                }
            }
        },
    );
}

fn report(settings: &mut AppSettings, result: Result<(), Box<dyn std::error::Error>>, done: &str) {
    settings.cert_status_msg = match result {
        Ok(()) => done.to_string(),
        Err(e) => format!("❌ {e}"),
    };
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
