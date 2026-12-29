use egui::{pos2, vec2, Align, Color32, CursorIcon, Rect, Rounding, Sense, Shape, Stroke, Ui};

use super::{dialog, kit::*, projects};
use crate::lang::Language;
use crate::models::*;
use crate::proxy::listener::{self, State};
use crate::proxy::{cert, cert_installer, filters, transparent::rules};
use crate::theme::Appearance;

pub(super) const PAD: f32 = 20.0;
pub(super) const ROW: f32 = 38.0;

/// `hidden` counts the requests that each noise filter hides. Returns the
/// project to open.
pub fn render(
    ui: &mut Ui,
    rect: Rect,
    settings: &mut AppSettings,
    hidden: [usize; 3],
) -> Option<String> {
    let mut project = None;
    let [left, right] = draggable(ui, "settings", rect, false, -512.0, 470.0);
    pane(ui, left, "traffic", |ui| {
        scroll(ui, "settings_left", left, |ui, space| {
            let mut y = listeners(ui, space, space.top(), settings);
            y = undecrypted(
                ui,
                space,
                line(ui, space, y),
                &mut settings.passthrough_hosts,
            );
            y = match_rules(ui, space, line(ui, space, y), &mut settings.match_rules);
            y = headers(
                ui,
                space,
                line(ui, space, y),
                &mut settings.header_injection_rules,
            );
            y = upstream_proxy(ui, space, line(ui, space, y), &mut settings.upstream_proxy);
            y = noise(ui, space, line(ui, space, y), settings, hidden);
            y = saved_data(ui, space, line(ui, space, y), settings);
            if settings.keep_traffic {
                y = projects::list(ui, space, y - 8.0, settings, &mut project);
            }
            y
        });
    });
    pane(ui, right, "computer", |ui| {
        scroll(ui, "settings_right", right, |ui, space| {
            let mut y = trust(ui, space, space.top(), settings);
            y = certificate(ui, space, line(ui, space, y), settings);
            y = devices(ui, space, line(ui, space, y), settings);
            y = client_certificates(
                ui,
                space,
                line(ui, space, y),
                &mut settings.client_certificates,
            );
            appearance(ui, space, line(ui, space, y), settings)
        });
    });
    project
}

fn line(ui: &Ui, space: Rect, y: f32) -> f32 {
    hline(ui, space.x_range(), y);
    y + 1.0
}

/// Title and explanation. Returns where the content starts, and whether the
/// button was clicked.
fn section(ui: &mut Ui, space: Rect, y: f32, title: &str, hint: &str, button: &str) -> (f32, bool) {
    let p = pal();
    let mut width = space.width() - 2.0 * PAD;
    let mut clicked = false;
    if !button.is_empty() {
        let place = Rect::from_min_size(
            pos2(space.left(), y + 21.0),
            vec2(space.width() - PAD, 26.0),
        );
        flow_right(ui, place, 0.0, |ui| {
            clicked = ui.add(btn(button).icon(icon::PLUS).small()).clicked();
            width = ui.min_rect().left() - space.left() - PAD - 12.0;
        });
    }
    let title_place = Rect::from_min_size(pos2(space.left() + PAD, y + 10.0), vec2(width, 18.0));
    cell(
        ui,
        title_place,
        Align::Min,
        title,
        font(W::Wide, 13.5),
        p.t0,
    );
    if hint.is_empty() {
        return (y + 38.0, clicked);
    }
    let at = pos2(space.left() + PAD, y + 30.4);
    let height = paragraph(ui, at, width, hint, 12.5, p.t2);
    (y + 30.4 + height + 8.0, clicked)
}

/// A row of controls with others at its right end. `right` is drawn first,
/// from the edge.
pub(super) fn controls(
    ui: &mut Ui,
    space: Rect,
    y: f32,
    right: impl FnOnce(&mut Ui),
    left: impl FnOnce(&mut Ui, f32),
) {
    let place = Rect::from_min_size(
        pos2(space.left() + PAD, y),
        vec2(space.width() - 2.0 * PAD, ROW),
    );
    let mut end = place.right();
    flow_right(ui, place, 9.0, |ui| {
        right(ui);
        end = ui.min_rect().left();
    });
    flow(ui, place, 9.0, |ui| left(ui, end - place.left() - 9.0));
}

fn trash(ui: &mut Ui, hint: &str) -> bool {
    ui.add(icon_btn(icon::TRASH).ghost()).hint(hint).clicked()
}

fn listeners(ui: &mut Ui, space: Rect, y: f32, settings: &mut AppSettings) -> f32 {
    let p = pal();
    let hint = "Clients send their traffic to these addresses. Use 0.0.0.0 to accept other devices on your network.";
    let (mut y, add) = section(ui, space, y, "Proxy listeners", hint, "Add listener");
    let mut changed = false;
    let is_only = settings.listeners.len() == 1;
    let mut remove = None;
    for (index, config) in settings.listeners.iter_mut().enumerate() {
        let state = listener::state(config);
        let is_wide = space.width() > 700.0;
        let has_word = space.width() > 820.0;
        controls(
            ui,
            space,
            y,
            |ui| {
                if is_only {
                    ui.add_space(30.0);
                } else if trash(ui, "Delete listener") {
                    remove = Some(index);
                }
                let (text, color) = match &state {
                    State::Running => ("Running", p.ok),
                    State::Failed(_) => ("Failed", p.chart[3]),
                    State::Off => ("Off", p.line2),
                };
                if has_word {
                    label(ui, text, W::Regular, 13.0, p.t0);
                    ui.add_space(-2.0);
                }
                dot(ui, color);
                let place = Rect::from_min_size(pos2(ui.min_rect().left(), y), vec2(14.0, ROW));
                ui.interact(place, ui.id().with(("state", index)), Sense::hover())
                    .hint(text);
            },
            |ui, _| {
                let switch = toggle(ui, &mut config.enabled, false);
                changed |= switch.hint("Listen on this address").changed();
                // Applied when done typing, a half-typed address would only fail.
                let address = field(if is_wide { 130.0 } else { 104.0 })
                    .mono()
                    .hint("127.0.0.1")
                    .show(ui, &mut config.bind_address);
                changed |= address.lost_focus();
                address.hint("The address that others connect to");
                if is_wide {
                    muted(ui, "Port");
                }
                changed |= port(ui, index, &mut config.bind_port);
                let name = Protocol::ALL[config.protocol as usize].1;
                pick(ui, ("protocol", index), name, None, false, |ui| {
                    for (protocol, name, _) in Protocol::ALL {
                        if item(ui, name, config.protocol == protocol) {
                            config.protocol = protocol;
                            changed = true;
                        }
                    }
                })
                .hint(Protocol::ALL[config.protocol as usize].2);
                if is_wide {
                    ui.add_space(6.0);
                    changed |= choices(ui, config);
                }
            },
        );
        y += ROW;
        if !is_wide {
            let below = |ui: &mut Ui, _| changed |= choices(ui, config);
            controls(ui, space, y - 6.0, |_| {}, below);
            y += ROW - 6.0;
        }
        if let State::Failed(error) = state {
            let text = format!("Not listening on {}: {error}", config.address());
            let at = pos2(space.left() + PAD, y + 2.0);
            let width = space.width() - 2.0 * PAD - 90.0;
            let height = notice(ui, at, width, icon::WARNING, &text, status_text(500));
            let place =
                Rect::from_min_size(pos2(at.x, at.y), vec2(space.width() - 2.0 * PAD, height));
            flow_right(ui, place, 0.0, |ui| {
                changed |= ui.add(btn("Try again").small()).clicked();
            });
            y += height + 8.0;
        }
        if config.transparent && crate::looks_like_linux() {
            let was_on = config.capture_http3;
            y = redirection(ui, space, y, index, config);
            changed |= config.capture_http3 != was_on;
        }
    }
    if let Some(index) = remove {
        settings.listeners.remove(index);
        changed = true;
    }
    if add {
        let used = settings
            .listeners
            .iter()
            .map(|l| l.bind_port)
            .max()
            .unwrap_or(8079);
        settings.listeners.push(ProxyListenerConfig {
            bind_port: used.checked_add(1).unwrap_or(8080),
            ..Default::default()
        });
    }
    if changed || add {
        listener::sync_listeners(&settings.listeners);
    }
    y + 13.0
}

/// Hosts whose TLS traffic is not read.
fn undecrypted(ui: &mut Ui, space: Rect, y: f32, hosts: &mut String) -> f32 {
    let hint = "Their traffic passes through unread. For apps that refuse the certificate, and for what is private.";
    let (y, _) = section(ui, space, y, "Never decrypt", hint, "");
    let mut refused: Vec<String> = crate::problems::list()
        .into_iter()
        .filter_map(|problem| problem.host)
        .collect();
    refused.dedup();
    let offer = Offer {
        title: "Refused the certificate",
        hosts: refused,
    };
    controls(
        ui,
        space,
        y,
        |_| {},
        |ui, _| {
            hosts_menu(ui, "undecrypted", "No hosts", hosts, Some(offer));
        },
    );
    y + ROW + 13.0
}

/// Returns whether something was changed.
fn choices(ui: &mut Ui, config: &mut ProxyListenerConfig) -> bool {
    let mut changed = check(ui, &mut config.tls_mitm, "Decrypt TLS")
        .hint("Without this HTTPS passes through unread")
        .changed();
    // Only Linux can say where a connection wanted to go.
    if crate::looks_like_linux() {
        let hint = "Also takes programs and devices that know nothing of a proxy. A rule of the system has to send them here";
        changed |= check(ui, &mut config.transparent, "Transparent")
            .hint(hint)
            .changed();
    }
    changed
}

/// The commands that send traffic to a transparent listener.
fn redirection(
    ui: &mut Ui,
    space: Rect,
    y: f32,
    index: usize,
    config: &mut ProxyListenerConfig,
) -> f32 {
    let p = pal();
    let id = ui.id().with(("source", index));
    let mut source = ui
        .data(|d| d.get_temp(id))
        .unwrap_or(rules::Source::Programs);
    let left = space.left() + PAD;
    let width = space.width() - 2.0 * PAD;
    let mut y = y + 2.0;
    let line = |y: f32| Rect::from_min_size(pos2(left, y), vec2(width, 30.0));
    flow(ui, line(y), 9.0, |ui| {
        muted(ui, "Take the traffic of");
        pick(ui, ("source", index), &source.title(), None, false, |ui| {
            for other in rules::sources() {
                if item(ui, &other.title(), source == other) {
                    source = other;
                }
            }
        });
        ui.add_space(6.0);
        let hint = "Reads HTTP/3 instead of refusing it. For programs that use nothing else, or behave differently with it";
        check(ui, &mut config.capture_http3, "HTTP/3").hint(hint);
    });
    y += 38.0;
    let commands = rules::commands(
        &source,
        &rules::Group::of_this_computer(),
        config.bind_port,
        config.capture_http3,
    );
    let is_program = source == rules::Source::Programs;
    let is_here = config
        .bind_address
        .trim()
        .parse()
        .is_ok_and(|ip: std::net::IpAddr| ip.is_loopback());
    if !is_program && is_here {
        let text =
            "Other devices cannot reach 127.0.0.1. Change the address of this listener to 0.0.0.0.";
        y += notice(ui, pos2(left, y), width, icon::WARNING, text, p.req) + 8.0;
    }
    let mut step = |ui: &mut Ui, text: &str, command: &str| {
        y += paragraph(ui, pos2(left, y), width, text, 12.5, p.t1) + 5.0;
        y += command_box(ui, pos2(left, y), width, command) + 11.0;
    };
    let begin = match is_program {
        true => "Run this in a terminal, and again when something changes here. The rule only catches programs of its own group, everything else stays as it is.",
        false => "Run this in a terminal, and again when something changes here. The rule only catches what comes through this interface and goes on to the internet. The devices have to use this computer as their gateway, as with a hotspot.",
    };
    step(ui, begin, &commands.begin);
    if let Some(start) = &commands.start {
        let text = "Then start the program like this. Close it first if it is open already, browsers would only open one more window.";
        step(ui, text, start);
    }
    let end = "This ends it. So does a restart of the computer.";
    step(ui, end, &commands.end);
    let text = match config.capture_http3 {
        true => "Whoever is caught has to trust the certificate. Only ports 80 and 443 are taken. HTTP/3 is read as well. Browsers do not use it with a certificate that was added, and go on with HTTP/2.",
        false => "Whoever is caught has to trust the certificate. Only ports 80 and 443 are taken. HTTP/3 is refused, so that programs use HTTP/2 instead.",
    };
    y += paragraph(ui, pos2(left, y), width, text, 12.5, p.t2) + 6.0;
    ui.data_mut(|d| d.insert_temp(id, source));
    y
}

/// Text for a terminal, with a button that copies it. Returns the height.
fn command_box(ui: &mut Ui, at: egui::Pos2, width: f32, text: &str) -> f32 {
    let p = pal();
    let room = width - 60.0;
    let job = egui::text::LayoutJob::simple(text.into(), font(W::Mono, 12.0), p.t0, room);
    let galley = ui.fonts(|f| f.layout_job(job));
    let height = galley.size().y.max(18.0) + 16.0;
    let place = Rect::from_min_size(at, vec2(width, height));
    let color = p.raise;
    ui.painter().rect_filled(place, Rounding::same(6.0), color);
    ui.painter().galley(at + vec2(12.0, 8.0), galley, p.t0);
    let corner = Rect::from_min_size(at, vec2(width - 5.0, 34.0));
    flow_right(ui, corner, 0.0, |ui| {
        let button = ui.add(icon_btn(icon::COPY).ghost());
        if button.hint("Copy").clicked() {
            copy(ui, text.to_string(), "Command");
        }
    });
    height
}

/// A port as text that is used once it is complete.
fn port(ui: &mut Ui, index: usize, port: &mut u16) -> bool {
    let id = ui.id().with(("port", index));
    let mut text: String = ui
        .data(|d| d.get_temp(id))
        .unwrap_or_else(|| port.to_string());
    let parsed = text.trim().parse::<u16>().ok().filter(|port| *port > 0);
    let response = field(62.0)
        .mono()
        .hint("8080")
        .wrong(parsed.is_none())
        .show(ui, &mut text);
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
        return false;
    }
    ui.data_mut(|d| d.remove::<String>(id));
    let parsed = text.trim().parse::<u16>().ok().filter(|port| *port > 0);
    match parsed {
        Some(new) if new != *port => {
            *port = new;
            true
        }
        _ => false,
    }
}

fn used(count: u64) -> String {
    match count {
        0 => "Never used".into(),
        1 => "Used once".into(),
        n => say("Used {} times", &[&thousands(n as usize)]),
    }
}

fn match_rules(ui: &mut Ui, space: Rect, y: f32, rules: &mut Vec<InterceptRule>) -> f32 {
    let p = pal();
    let hint = "Rewrites requests on their way to the server.";
    let (mut y, add) = section(ui, space, y, "Match and replace", hint, "Add rule");
    let mut changed = add;
    let mut remove = None;
    for (index, rule) in rules.iter_mut().enumerate() {
        let uses = used(filters::uses_of_rule(rule));
        controls(
            ui,
            space,
            y,
            |ui| {
                if trash(ui, "Delete rule") {
                    remove = Some(index);
                }
                muted(ui, uses).hint("Since AJProxy was started");
            },
            |ui, width| {
                let field_width = ((width - 212.0) / 2.0).clamp(90.0, 200.0);
                changed |= toggle(ui, &mut rule.enabled, false).changed();
                let kind = rule.match_type.clone();
                pick(ui, ("match_type", index), &kind, Some(112.0), false, |ui| {
                    for kind in ["Header", "Request Body", "URL / Path", "Anywhere"] {
                        if item(ui, kind, rule.match_type == kind) {
                            rule.match_type = kind.into();
                            changed = true;
                        }
                    }
                });
                let find = field(field_width).mono().hint("Find");
                changed |= find.show(ui, &mut rule.pattern).changed();
                glyph_label(ui, icon::ARROW_RIGHT, 13.0, p.t1);
                let replace = field(field_width).mono().hint("Replace with");
                changed |= replace.show(ui, &mut rule.action).changed();
            },
        );
        y += ROW;
    }
    if let Some(index) = remove {
        rules.remove(index);
        changed = true;
    }
    if add {
        rules.push(InterceptRule {
            enabled: true,
            match_type: "Header".into(),
            pattern: String::new(),
            action: String::new(),
        });
    }
    if changed {
        filters::update_match_rules(rules.clone());
    }
    y + 13.0
}

fn headers(ui: &mut Ui, space: Rect, y: f32, rules: &mut Vec<HeaderInjectionRule>) -> f32 {
    let p = pal();
    let hint =
        "Sets a header on every request to a host and everything below it. Use * for all hosts.";
    let (mut y, add) = section(ui, space, y, "Added headers", hint, "Add header");
    let mut changed = add;
    let mut remove = None;
    for (index, rule) in rules.iter_mut().enumerate() {
        let uses = used(filters::uses_of_header(rule));
        controls(
            ui,
            space,
            y,
            |ui| {
                if trash(ui, "Delete header") {
                    remove = Some(index);
                }
                muted(ui, uses).hint("Since AJProxy was started");
            },
            |ui, width| {
                let field_width = ((width - 212.0) / 2.0).clamp(90.0, 200.0);
                changed |= toggle(ui, &mut rule.enabled, false).changed();
                let host = field(112.0).mono().hint("* or host");
                let host = host
                    .show(ui, &mut rule.scope)
                    .hint("example.com also stands for everything below it, * for all hosts");
                changed |= host.changed();
                let name = field(field_width).mono().hint("Header");
                changed |= name.show(ui, &mut rule.header_name).changed();
                let (place, _) = ui.allocate_exact_size(vec2(13.0, 18.0), Sense::hover());
                cell(
                    ui,
                    place.translate(vec2(5.0, 0.0)),
                    Align::Min,
                    ":",
                    font(W::Regular, 13.0),
                    p.t1,
                );
                let value = field(field_width).mono().hint("Value");
                changed |= value.show(ui, &mut rule.header_value).changed();
            },
        );
        y += ROW;
    }
    if let Some(index) = remove {
        rules.remove(index);
        changed = true;
    }
    if add {
        rules.push(HeaderInjectionRule {
            enabled: true,
            scope: "*".into(),
            ..Default::default()
        });
    }
    if changed {
        filters::update_header_injection_rules(rules.clone());
    }
    y + 13.0
}

fn upstream_proxy(ui: &mut Ui, space: Rect, y: f32, proxy: &mut UpstreamProxy) -> f32 {
    let hint = "Reaches all servers through another proxy, which also looks up their names.";
    let (mut y, _) = section(ui, space, y, "Upstream proxy", hint, "");
    let problem = crate::net::upstream::problem().filter(|_| proxy.enabled);
    controls(
        ui,
        space,
        y,
        |_| {},
        |ui, width| {
            toggle(ui, &mut proxy.enabled, false);
            pick(
                ui,
                "upstream_kind",
                proxy.kind.name(),
                Some(92.0),
                false,
                |ui| {
                    for (kind, name) in ProxyKind::ALL {
                        if item(ui, name, proxy.kind == kind) {
                            proxy.kind = kind;
                            close_popup(ui);
                        }
                    }
                },
            );
            let rest = width - 40.0 - 92.0 - 4.0 * 9.0;
            let address = field((rest * 0.46).clamp(120.0, 260.0)).mono();
            let address = address.hint("proxy.example.com:8080");
            let address = address.wrong(problem.is_some());
            if address.show(ui, &mut proxy.address).lost_focus() {
                proxy.take_url_apart();
            }
            let login = (rest * 0.27).clamp(80.0, 150.0);
            field(login).hint("User").show(ui, &mut proxy.user);
            field(login)
                .hint("Password")
                .secret()
                .show(ui, &mut proxy.password);
        },
    );
    y += ROW;
    if let Some(problem) = problem {
        let at = pos2(space.left() + PAD, y);
        let width = space.width() - 2.0 * PAD;
        y += paragraph(ui, at, width, &problem, 12.5, pal().chart[3]) + 6.0;
    }
    controls(
        ui,
        space,
        y,
        |_| {},
        |ui, _| {
            muted(ui, "Not for");
            hosts_menu(ui, "direct", "no exceptions", &mut proxy.direct_hosts, None)
                .hint("These hosts are reached directly");
        },
    );
    y + ROW + 13.0
}

fn check_row(ui: &mut Ui, space: Rect, y: f32, add: impl FnOnce(&mut Ui)) -> f32 {
    let place = Rect::from_min_size(
        pos2(space.left() + PAD, y),
        vec2(space.width() - 2.0 * PAD, 27.0),
    );
    flow(ui, place, 9.0, add);
    y + 27.0
}

fn noise(ui: &mut Ui, space: Rect, y: f32, settings: &mut AppSettings, hidden: [usize; 3]) -> f32 {
    let hint = "Matching requests still pass through the proxy. They are hidden from the lists and never held.";
    let (mut y, _) = section(ui, space, y, "Noise filters", hint, "");
    let filters = [
        (
            &mut settings.filter_scripts_styles_fonts,
            "Scripts, styles and fonts",
        ),
        (&mut settings.filter_images_media, "Images and media"),
        (
            &mut settings.filter_noisy_domains,
            "Google, Yandex and Cloudflare challenge domains",
        ),
    ];
    for ((on, text), hidden) in filters.into_iter().zip(hidden) {
        y = check_row(ui, space, y, |ui| {
            check(ui, on, text);
            if *on && hidden > 0 {
                muted(ui, say("{} hidden", &[&thousands(hidden)]));
            }
        });
    }
    y + 13.0
}

fn saved_data(ui: &mut Ui, space: Rect, y: f32, settings: &mut AppSettings) -> f32 {
    let hint = "Traffic can contain passwords. Only your user account can read the files.";
    let (y, _) = section(ui, space, y, "Saved data", hint, "");
    let y = check_row(ui, space, y, |ui| {
        check(
            ui,
            &mut settings.keep_traffic,
            "Keep traffic and open tabs between starts",
        )
        .hint("Turning this off deletes the saved files of the open project");
        let place = Rect::from_min_size(pos2(space.left(), y), vec2(space.width() - PAD, 27.0));
        flow_right(ui, place, 0.0, |ui| {
            let folder = crate::storage::project_dir(&settings.project);
            let text = say(
                "{} saved",
                &[&(projects::saved_size(ui, &settings.project))],
            );
            let folder = folder.to_string_lossy().into_owned();
            if text_link(ui, &text)
                .hint(say("In {}\nClick to copy the path", &[&folder]))
                .clicked()
            {
                copy(ui, folder, "Path");
            }
        });
    });
    y + 13.0
}

/// `26 Dec 2026` with the name of the month in the language of the user.
fn in_this_language(date: &str) -> String {
    let words: Vec<_> = date.split(' ').map(|word| t(word)).collect();
    words.join(" ")
}

/// Who trusts the certificate already.
fn trust(ui: &mut Ui, space: Rect, y: f32, settings: &mut AppSettings) -> f32 {
    use cert_installer::Kind;

    let p = pal();
    if let Some(outcome) = cert_installer::take_outcome() {
        settings.cert_message = Some(outcome);
    }
    let hint = "HTTPS can only be read by clients that trust this certificate.";
    let (y, _) = section(ui, space, y, "CA certificate", hint, "");
    let mut y = y + 3.5;
    let inner = Rect::from_min_max(pos2(space.left() + PAD, y), pos2(space.right() - PAD, y));
    if let Err(error) = cert::authority() {
        let text = error.to_string();
        y += notice(
            ui,
            inner.min,
            inner.width(),
            icon::WARNING,
            &text,
            status_text(500),
        );
        return y + 17.0;
    }
    let is_busy = cert_installer::is_running();
    let Some(stores) = cert_installer::stores() else {
        muted_line(ui, inner, y, "Looking who trusts it…");
        return y + ROW;
    };
    for store in &stores {
        hline(ui, inner.x_range(), y);
        let line = Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), ROW));
        y += ROW;
        let (icon, color) = match store.is_trusted() {
            true => (icon_fill::CHECK_CIRCLE, p.ok),
            false => (icon_fill::WARNING, status_text(400)),
        };
        flow(ui, line, 9.0, |ui| {
            let (place, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            glyph_fill(ui, place.center(), icon, 18.0, color);
            strong(ui, store.name());
            muted(
                ui,
                match store.kind {
                    Kind::System => "system store".to_string(),
                    _ => plural(store.profiles, "profile"),
                },
            );
        });
        flow_right(ui, line, 9.0, |ui| {
            if store.is_trusted() {
                muted(ui, "Trusted");
            } else if ui
                .add(btn("Trust").small().primary().enabled(!is_busy))
                .clicked()
                && !is_busy
            {
                settings.cert_message = None;
                cert_installer::start(cert_installer::Action::Trust, Some(store.kind));
            }
        });
    }
    if is_busy {
        muted_line(ui, inner, y, "Your system may ask for a password.");
        y += 30.0;
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }
    let is_open = |store: &cert_installer::Store| store.kind != Kind::System && !store.is_trusted();
    let missing = cert_installer::missing_tool().filter(|_| stores.iter().any(is_open));
    if let Some(command) = &missing {
        let text = "certutil is not installed, so browsers cannot be made to trust the certificate. Run this in a terminal:";
        let at = pos2(inner.left(), y + 4.0);
        let color = status_text(400);
        y += notice(ui, at, inner.width(), icon::WARNING, text, color) + 10.0;
        y += command_box(ui, pos2(inner.left(), y), inner.width(), command) + 8.0;
    }
    // The same is not said twice.
    let is_said = |message: &&Result<String, String>| match (message, &missing) {
        (Err(text), Some(command)) => text.contains(command.as_str()),
        _ => false,
    };
    let message = settings.cert_message.as_ref();
    if let Some(message) = message.filter(|message| !is_said(message)) {
        let (icon, text, color) = match message {
            Ok(text) => (icon::CHECK_CIRCLE, text, p.ok),
            Err(text) => (icon::WARNING, text, status_text(500)),
        };
        y += notice(
            ui,
            pos2(inner.left(), y + 4.0),
            inner.width(),
            icon,
            text,
            color,
        ) + 4.0;
    }
    y + 17.0
}

fn muted_line(ui: &Ui, inner: Rect, y: f32, text: &str) {
    let place = Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), 30.0));
    cell(
        ui,
        place,
        Align::Min,
        text,
        font(W::Regular, 12.0),
        pal().t2,
    );
}

fn certificate(ui: &mut Ui, space: Rect, y: f32, settings: &mut AppSettings) -> f32 {
    let p = pal();
    let left = space.left() + PAD;
    let width = space.width() - 2.0 * PAD;
    let authority = cert::authority().ok();
    let place = |x: f32, center: f32| {
        Rect::from_min_size(pos2(left + x, y + center - 9.0), vec2(width - x, 18.0))
    };
    let mut top = 13.0;
    if let Some(authority) = authority {
        let small = font(W::Regular, 12.0);
        cell(
            ui,
            place(0.0, 22.0),
            Align::Min,
            "SHA-256 fingerprint",
            small.clone(),
            p.t2,
        );
        let print = authority.fingerprint().unwrap_or_default().replace(':', "");
        #[cfg(test)]
        let print = match crate::testing::draws_pages() {
            true => "4FA17C0E93D822B65D1FE078C439AA068B52F71D609E33CB1485DA47FE2A916C".into(),
            false => print,
        };
        let mut end = left;
        for i in 0..print.len() / 8 {
            let at = place((i % 4) as f32 * 76.5, 47.7 + (i / 4) as f32 * 23.5);
            let part = &print[i * 8..i * 8 + 8];
            end = end.max(cell(ui, at, Align::Min, part, font(W::Mono, 13.0), p.t0).right());
        }
        let all = Rect::from_min_max(pos2(left, y + 36.0), pos2(end, y + 82.0));
        let copied = ui
            .interact(all, ui.id().with("fingerprint"), Sense::click())
            .on_hover_cursor(CursorIcon::Copy)
            .hint("Click to copy");
        if copied.clicked() {
            copy(ui, print.to_string(), "Fingerprint");
        }
        let [created, until] = authority.validity();
        #[cfg(test)]
        let [created, until] = match crate::testing::draws_pages() {
            true => ["26 Dec 2026", "24 Dec 2036"].map(str::to_string),
            false => [created, until],
        };
        let mut x = 0.0;
        for (name, date) in [("Created", created), ("Valid until", until)] {
            let a = cell(ui, place(x, 101.5), Align::Min, name, small.clone(), p.t2);
            let b = cell(
                ui,
                place(x, 118.0),
                Align::Min,
                &in_this_language(&date),
                font(W::Regular, 13.0),
                p.t0,
            );
            x = a.right().max(b.right()) - left + 26.0;
        }
        top = 142.5;
    }

    let mut finish = |result: Result<(), Box<dyn std::error::Error>>, done: &str| {
        settings.cert_message = Some(result.map(|()| done.to_string()).map_err(|e| e.to_string()));
        cert_installer::check_again();
    };
    let line = Rect::from_min_size(pos2(left, y + top), vec2(width, 30.0));
    let mut distrust = false;
    flow(ui, line, 9.0, |ui| {
        if ui.add(btn("Export").icon(icon::DOWNLOAD_SIMPLE)).clicked() {
            if let Some(path) = dialog::save("ajproxy_ca.crt", ("Certificate", &["crt", "pem"])) {
                finish(cert::export(&path), "Certificate exported");
            }
        }
        let import = ui.add(btn("Import"));
        if import
            .hint("Select a CA certificate together with its private key")
            .clicked()
        {
            let title = "Select the certificate and its private key";
            let kind: dialog::Kind = ("Certificate and key", &["crt", "pem", "cer", "der", "key"]);
            if let Some(paths) = dialog::open_several(title, kind) {
                finish(
                    cert::import(&paths),
                    "Certificate imported. Clients have to trust it.",
                );
            }
        }
        menu(ui, "create", btn("Create new").caret(), |ui| {
            muted(ui, "Clients that trust the current certificate");
            muted(ui, "will have to trust the new one.");
            ui.add_space(6.0);
            if ui.add(btn("Replace certificate").danger()).clicked() {
                finish(
                    cert::create_new(),
                    "New certificate created. Clients have to trust it.",
                );
                close_popup(ui);
            }
        });
        let can_run = !cert_installer::is_running();
        let button = ui.add(btn("Remove trust").ghost().enabled(can_run));
        distrust = can_run
            && button
                .hint("Takes the certificate out of the stores above")
                .clicked();
    });
    if distrust {
        settings.cert_message = None;
        cert_installer::start(cert_installer::Action::Distrust, None);
    }
    y + top + 42.5
}

fn devices(ui: &mut Ui, space: Rect, y: f32, settings: &AppSettings) -> f32 {
    let is_open = |l: &&ProxyListenerConfig| {
        l.enabled
            && l.bind_address.trim() == "0.0.0.0"
            && matches!(listener::state(l), State::Running)
    };
    let hint = match settings.listeners.iter().find(is_open) {
        Some(open) => format!(
            "Set its proxy to {}:{} and open that address in its browser to get the certificate.",
            listener::get_local_ip(),
            open.bind_port
        ),
        None => "Set its proxy to the listener on 0.0.0.0 and open that address in its browser to get the certificate.".into(),
    };
    let (y, _) = section(ui, space, y, "Phone or another device", &hint, "");
    y + 14.0
}

fn client_certificates(
    ui: &mut Ui,
    space: Rect,
    y: f32,
    certificates: &mut Vec<ClientCertificate>,
) -> f32 {
    let p = pal();
    let hint =
        "For servers that ask who is there. Only the host that you name gets to see a certificate.";
    let (mut y, add) = section(ui, space, y, "Client certificates", hint, "Add");
    let found = crate::net::identity::describe();
    let mut remove = None;
    for (index, certificate) in certificates.iter_mut().enumerate() {
        controls(
            ui,
            space,
            y,
            |ui| {
                if trash(ui, "Delete client certificate") {
                    remove = Some(index);
                }
                field(110.0)
                    .hint("Password")
                    .secret()
                    .show(ui, &mut certificate.password);
            },
            |ui, width| {
                toggle(ui, &mut certificate.enabled, false);
                let host = field((width - 41.0).max(90.0)).mono();
                let host = host.hint("Host, such as api.example.com");
                host.wrong(certificate.host.trim().is_empty())
                    .show(ui, &mut certificate.host);
            },
        );
        y += ROW - 4.0;
        // The state follows in the next frame when one was added.
        if let Some(state) = found.get(index) {
            let (text, color) = match state {
                Ok(name) => (name, p.t1),
                Err(problem) => (problem, status_text(500)),
            };
            let left = space.left() + PAD + 41.0;
            let place = Rect::from_min_size(pos2(left, y), vec2(space.right() - PAD - left, 18.0));
            cell(ui, place, Align::Min, text, font(W::Regular, 12.5), color);
            ui.interact(place, ui.id().with(("client", index)), Sense::hover())
                .hint(certificate.files.join("\n"));
        }
        y += 25.0;
    }
    if let Some(index) = remove {
        certificates.remove(index);
    }
    if add {
        let kind: dialog::Kind = (
            "Certificate and key",
            &["p12", "pfx", "pem", "crt", "cer", "der", "key"],
        );
        let title = "Select the certificate, and its private key if that has its own file";
        if let Some(files) = dialog::open_several(title, kind) {
            certificates.push(ClientCertificate {
                files: files.iter().map(|f| f.to_string_lossy().into()).collect(),
                ..Default::default()
            });
        }
    }
    y + 13.0
}

fn appearance(ui: &mut Ui, space: Rect, y: f32, settings: &mut AppSettings) -> f32 {
    let p = pal();
    let (y, _) = section(ui, space, y, "Appearance", "", "");
    let (dark, light) = (Color32::from_rgb(7, 8, 10), Color32::WHITE);
    let hex = |rgb: u32| Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
    let choices = [
        (
            Appearance::Dark,
            "Dark",
            dark,
            None,
            [0xff7d1f, 0x35a9ff, 0xb3bcc9],
        ),
        (
            Appearance::Light,
            "Light",
            light,
            None,
            [0xd9440a, 0x0060df, 0x36425a],
        ),
        (
            Appearance::System,
            "Like the system",
            dark,
            Some(light),
            [0xff7d1f, 0x0060df, 0x828c9b],
        ),
    ];
    for (i, (value, name, left, right, [a, b, text])) in choices.into_iter().enumerate() {
        let at = pos2(space.left() + PAD + i as f32 * 164.0, y);
        let card = Rect::from_min_size(at, vec2(150.0, 62.0));
        let is_on = settings.appearance == value;
        let rounding = Rounding::same(p.radius);
        let painter = ui.painter();
        painter.rect_filled(card, rounding, right.unwrap_or(left));
        if right.is_some() {
            let round = Rounding {
                ne: 0.0,
                se: 0.0,
                ..rounding
            };
            painter.rect_filled(card.with_max_x(at.x + 58.0), round, left);
            let corner = [
                vec2(57.5, 0.0),
                vec2(80.0, 0.0),
                vec2(58.0, 62.0),
                vec2(57.5, 62.0),
            ];
            let points = corner.map(|c| at + c).to_vec();
            painter.add(Shape::convex_polygon(points, left, Stroke::NONE));
        }
        let half = |on: Color32| mix(on, hex(text), 0.5);
        for (x, y, width, height, color) in [
            (10.0, 12.0, 44.0, 5.0, hex(a)),
            (10.0, 24.0, 60.0, 4.0, half(left)),
            (10.0, 34.0, 50.0, 4.0, half(left)),
            (92.0, 12.0, 44.0, 5.0, hex(b)),
            (92.0, 24.0, 48.0, 4.0, half(right.unwrap_or(left))),
            (92.0, 34.0, 36.0, 4.0, half(right.unwrap_or(left))),
        ] {
            let bar = Rect::from_min_size(at + vec2(x, y), vec2(width, height));
            painter.rect_filled(bar, Rounding::ZERO, color);
        }
        if is_on {
            let ring = Rounding::same(p.radius + 3.0);
            painter.rect_stroke(card.expand(3.0), ring, Stroke::new(2.0_f32, p.t0));
        } else {
            painter.rect_stroke(card.expand(0.5), rounding, Stroke::new(1.0_f32, p.line2));
        }
        let response = ui
            .interact(card, ui.id().with(name), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let place = Rect::from_min_size(at + vec2(0.0, 69.0), vec2(150.0, 20.0));
        let choice = flow(ui, place, 0.0, |ui| radio(ui, is_on, name));
        if response.clicked() || choice.clicked() {
            settings.appearance = value;
        }
    }
    let y = check_row(ui, space, y + 104.0, |ui| {
        check(
            ui,
            &mut settings.sidebar_collapsed,
            "Only icons in the navigation",
        );
        muted(ui, "Ctrl+B");
    });
    let mut y = y;
    controls(
        ui,
        space,
        y,
        |_| {},
        |ui, _| {
            muted(ui, "Language");
            seg(ui, &mut settings.language, &Language::ALL, true);
        },
    );
    y += ROW;
    let version = format!("AJProxy {}", version());
    let inner = Rect::from_min_max(pos2(space.left() + PAD, y), pos2(space.right() - PAD, y));
    muted_line(ui, inner, y + 2.0, &version);
    y + 40.0
}

/// Pictures must not change with every version.
fn version() -> &'static str {
    #[cfg(test)]
    if crate::testing::draws_pages() {
        return "0.1.0";
    }
    env!("CARGO_PKG_VERSION")
}
