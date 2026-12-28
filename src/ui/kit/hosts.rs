use super::*;
use crate::net::hosts;

const WIDTH: f32 = 300.0;
/// The room for the sign at the end of a line.
const SIGN: f32 = 30.0;

/// Hosts that the user could want in the list, and why.
pub struct Offer {
    pub title: &'static str,
    pub hosts: Vec<String>,
}

/// What is in the list, short enough for a button.
pub fn hosts_title(hosts: &[String], none: &str) -> String {
    match hosts {
        [] => none.to_string(),
        [host] => hosts::short(host).to_string(),
        more => plural(more.len(), "host"),
    }
}

/// A button that opens a list of hosts, which is stored as text.
pub fn hosts_menu(
    ui: &mut Ui,
    id: &str,
    none: &str,
    list: &mut String,
    offer: Option<Offer>,
) -> Response {
    let mut own = hosts::split(list);
    let before = own.clone();
    let button = btn(hosts_title(&own, none)).caret();
    let response = menu(ui, id, button, |ui| hosts_list(ui, &mut own, offer));
    if own != before {
        *list = own.join(", ");
    }
    response
}

/// The list itself: a line for each host, and one for new ones.
pub fn hosts_list(ui: &mut Ui, list: &mut Vec<String>, offer: Option<Offer>) {
    let id = ui.id().with("new_host");
    let (mut input, mut problem): (String, String) =
        ui.data(|d| d.get_temp(id)).unwrap_or_default();
    ui.set_width(WIDTH);
    ui.add_space(3.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        ui.add_space(3.0);
        let response = field(WIDTH - 66.0)
            .mono()
            .hint("example.com")
            .wrong(!problem.is_empty())
            .show(ui, &mut input);
        if response.changed() {
            problem.clear();
        }
        let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.add(btn("Add")).clicked() || entered {
            // Whatever is wrong stays in the field.
            let mut wrong = vec![];
            for host in hosts::split(&input) {
                match hosts::check(&host, list) {
                    Ok(host) => list.push(host),
                    Err(reason) => {
                        problem = reason;
                        wrong.push(host);
                    }
                }
            }
            input = wrong.join(", ");
            response.request_focus();
        }
    });
    let text = match problem.is_empty() {
        true => "Each also stands for everything below it",
        false => &problem,
    };
    let color = if problem.is_empty() {
        pal().t2
    } else {
        pal().chart[3]
    };
    let at = ui.cursor().min + vec2(9.0, 4.0);
    let height = paragraph(ui, at, WIDTH - 18.0, text, 12.0, color);
    ui.allocate_space(vec2(WIDTH, height + 9.0));
    ui.data_mut(|d| d.insert_temp(id, (input, problem)));

    // Only the sign removes a host, as a slip would be easy to miss.
    list.retain(|host| {
        let row = host_row(ui, hosts::short(host), icon::X, Sense::hover());
        let sign = row.rect.with_min_x(row.rect.right() - SIGN);
        let sign = ui.interact(sign, row.id.with("sign"), Sense::click());
        !sign
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Remove")
            .clicked()
    });
    let Some(mut offer) = offer else { return };
    offer
        .hosts
        .retain(|host| !list.iter().any(|own| hosts::matches(own, host)));
    if offer.hosts.is_empty() {
        return;
    }
    let y = ui.cursor().top() + 5.0;
    hline(
        ui,
        Rangef::new(ui.min_rect().left(), ui.min_rect().left() + WIDTH),
        y,
    );
    ui.add_space(11.0);
    ui.horizontal(|ui| {
        ui.add_space(9.0);
        muted(ui, offer.title);
    });
    for host in offer.hosts.iter().take(8) {
        let row = host_row(ui, host, icon::PLUS, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if row.on_hover_text("Add").clicked() {
            list.push(host.clone());
        }
    }
}

/// A line with a host, and a sign for what can be done with it.
fn host_row(ui: &mut Ui, host: &str, sign: &'static str, sense: Sense) -> Response {
    let p = pal();
    let (rect, response) = ui.allocate_exact_size(vec2(WIDTH, 27.0), sense);
    if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect, Rounding::same(p.radius - 2.0), p.raise);
    }
    let text = Rect::from_min_max(
        pos2(rect.left() + 9.0, rect.top()),
        pos2(rect.right() - SIGN, rect.bottom()),
    );
    cell(ui, text, Align::Min, host, font(W::Mono, 12.5), p.t0);
    glyph(
        ui,
        pos2(rect.right() - 14.0, rect.center().y),
        sign,
        12.0,
        p.t1,
    );
    response
}
