//! The crawler, next to the paths that were visited by hand.

use egui::{pos2, vec2, Align, DragValue, Rect, Ui};
use std::time::{Duration, Instant};
use url::Url;

use super::kit::*;
use super::target_map::{page_switch, Action, Part};
use crate::crawler::{is_allowed, Crawl, End, Kind, Plan, State};
use crate::models::*;
use crate::session::Session;

const ROW: f32 = 30.0;

#[derive(Clone, Copy, Default, PartialEq)]
enum List {
    #[default]
    Visited,
    Waiting,
    Skipped,
}

pub struct CrawlState {
    pub start: String,
    pub session: Option<u32>,
    pub most_pages: usize,
    pub per_second: f64,
    pub deepest: usize,
    pub minutes: u64,
    pub crawl: Option<Crawl>,
    list: List,
    /// Whether somebody still has to be told that it is over.
    is_watched: bool,
    was_suggested: bool,
}

impl Default for CrawlState {
    fn default() -> Self {
        Self {
            start: String::new(),
            session: None,
            most_pages: 500,
            per_second: 2.0,
            deepest: 10,
            minutes: 60,
            crawl: None,
            list: List::Visited,
            is_watched: false,
            was_suggested: false,
        }
    }
}

/// Called for every frame, whatever page is open.
pub fn follow(ctx: &egui::Context, state: &mut CrawlState, scope: &Scope) {
    let Some(crawl) = &state.crawl else {
        return;
    };
    crawl.follow(scope);
    if !state.is_watched {
        return;
    }
    let (end, count) = {
        let state = crawl.state();
        (state.end.clone(), state.visited.len())
    };
    let Some(end) = end else {
        return;
    };
    state.is_watched = false;
    if end.is_problem() {
        toast_error(ctx, format!("Crawler: {}", end.text()));
    } else if end != End::Stopped {
        toast(
            ctx,
            format!("The crawler visited {}", plural(count, "page")),
        );
    }
}

fn start_of(text: &str) -> Option<Url> {
    let text = text.trim();
    let url = match text.contains("://") {
        true => Url::parse(text),
        false => Url::parse(&format!("https://{text}")),
    };
    url.ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

pub fn render(
    ui: &mut Ui,
    rect: Rect,
    part: &mut Part,
    state: &mut CrawlState,
    scope: &mut Scope,
    sessions: &[Session],
    suggestion: Option<&str>,
) -> Option<Action> {
    if !state.was_suggested {
        state.was_suggested = true;
        if let (true, Some(origin)) = (state.start.is_empty(), suggestion) {
            state.start = format!("{origin}/");
        }
    }
    let mut action = None;
    let width = if rect.width() < 1150.0 {
        -300.0
    } else {
        -340.0
    };
    let [left, right] = draggable(ui, "crawl", rect, false, width, 290.0);
    pane(ui, left, "crawl", |ui| {
        action = results(ui, left, part, state);
    });
    pane(ui, right, "crawl_plan", |ui| {
        plan(ui, right, state, scope, sessions);
    });
    action
}

fn plan(ui: &mut Ui, rect: Rect, state: &mut CrawlState, scope: &mut Scope, sessions: &[Session]) {
    let url = start_of(&state.start);
    let target = url.as_ref().and_then(|url| Target::from_url(url.as_str()));
    let may_start = target.as_ref().is_some_and(|own| is_allowed(scope, own));
    let is_running = state.crawl.as_ref().is_some_and(Crawl::is_running);
    let rest = header(ui, rect, "Crawler", Tone::Plain, |ui| {
        if is_running {
            let stop = btn("Stop").icon(icon::STOP).danger().small();
            if let (true, Some(crawl)) = (ui.add(stop).clicked(), &state.crawl) {
                crawl.stop();
            }
            return;
        }
        let start = btn("Start").icon(icon::PLAY).primary().small();
        let hint = match (&url, may_start) {
            (None, _) => "Write the address of a site first",
            (_, false) => "Allow the site first",
            _ => "Visits the site from this address on",
        };
        let clicked = ui
            .add(start.enabled(may_start))
            .on_hover_text(hint)
            .clicked();
        if let (true, Some(url)) = (clicked, &url) {
            let plan = Plan {
                start: url.clone(),
                session: state.session,
                most_pages: state.most_pages,
                per_second: state.per_second,
                deepest: state.deepest,
                longest: Duration::from_secs(60 * state.minutes),
            };
            state.crawl = Some(Crawl::start(plan, scope));
            state.is_watched = true;
            state.list = List::Visited;
        }
    });
    scroll(ui, "crawl_plan", rest, |ui, space| {
        let (left, right) = (space.left() + 18.0, space.right() - 18.0);
        let width = right - left;
        let mut y = space.top() + 2.0;
        let line = |y: f32, height: f32| Rect::from_min_max(pos2(left, y), pos2(right, y + height));
        let title = |ui: &mut Ui, y: f32, text: &str| {
            cell(
                ui,
                line(y, 18.0),
                Align::Min,
                text,
                font(W::Medium, 12.5),
                pal().t1,
            );
        };

        title(ui, y, "Start at");
        flow(ui, line(y + 20.0, 30.0), 0.0, |ui| {
            let is_wrong = !state.start.trim().is_empty() && url.is_none();
            let field = field(width)
                .mono()
                .hint("https://shop.com/")
                .wrong(is_wrong);
            field.show(ui, &mut state.start);
        });
        y += 62.0;

        title(ui, y, "Visit as");
        flow(ui, line(y + 20.0, 30.0), 0.0, |ui| {
            let chosen = sessions.iter().find(|own| Some(own.id) == state.session);
            if chosen.is_none() {
                state.session = None;
            }
            let name = chosen.map_or("Nobody, without a session", |own| own.name.as_str());
            pick(ui, "crawl_session", name, Some(width), false, |ui| {
                if item(ui, "Nobody, without a session", state.session.is_none()) {
                    state.session = None;
                }
                for own in sessions {
                    let fits = target.as_ref().is_some_and(|target| own.fits_host(target));
                    let name = match fits {
                        true => own.name.clone(),
                        false => format!("{} (not for this host)", own.name),
                    };
                    if item(ui, &name, state.session == Some(own.id)) && fits {
                        state.session = Some(own.id);
                    }
                }
            });
        });
        y += 62.0;

        title(ui, y, "Limits");
        let half = width / 2.0;
        let limit = |ui: &mut Ui, (column, row): (f32, f32), name: &str, value: DragValue| {
            let at = pos2(left + column * half, y + 20.0 + row * 36.0);
            let place = Rect::from_min_size(at, vec2(half, 30.0));
            flow(ui, place, 7.0, |ui| {
                number(ui, 58.0, value);
                muted(ui, name);
            });
        };
        let pages = DragValue::new(&mut state.most_pages).clamp_range(1..=20_000);
        limit(ui, (0.0, 0.0), "pages", pages);
        let speed = DragValue::new(&mut state.per_second)
            .speed(0.1)
            .max_decimals(1)
            .clamp_range(0.1..=20.0);
        limit(ui, (1.0, 0.0), "per second", speed);
        let depth = DragValue::new(&mut state.deepest).clamp_range(1..=50);
        limit(ui, (0.0, 1.0), "links deep", depth);
        let time = DragValue::new(&mut state.minutes).clamp_range(1..=1440);
        limit(ui, (1.0, 1.0), "minutes", time);
        y += 104.0;

        if let Some(target) = target.filter(|_| !may_start) {
            let text = "The crawler follows every link, so it only visits sites that you have allowed by name.";
            y += notice(ui, pos2(left, y), width, icon::HAND_PALM, text, pal().req) + 8.0;
            flow(ui, line(y, 30.0), 0.0, |ui| {
                let button = btn(format!("Allow {}", target.authority())).icon(icon::CHECK);
                let hint = "From then on, all tools send requests to allowed hosts only. The scope is in Target map.";
                if ui.add(button).on_hover_text(hint).clicked() {
                    scope.only_allowed = true;
                    scope.set(&target, true);
                }
            });
            y += 44.0;
        }
        let text = "Only visit sites that you may test. The crawler sends nothing but GET, fills in no forms, and leaves out links that look like “delete” or “log out”. Still, some sites change something with a harmless looking link.";
        y += notice(ui, pos2(left, y), width, icon::WARNING, text, pal().req);
        y + 14.0
    });
}

fn results(ui: &mut Ui, rect: Rect, part: &mut Part, state: &mut CrawlState) -> Option<Action> {
    let mut action = None;
    let parts = split_y(rect, &[46.0, 0.0], 0.0);
    let bar = parts[0].with_min_x(rect.left() + 10.0);
    let Some(crawl) = &state.crawl else {
        flow(ui, bar, 7.0, |ui| page_switch(ui, part));
        let hint = "Finds the pages of a site by following its links. They come into the target map and into History, where the scanner looks at them.";
        empty(
            ui,
            parts[1],
            icon::TREE_STRUCTURE,
            "Nothing visited yet",
            hint,
        );
        return None;
    };
    let shown = crawl.state();
    flow(ui, bar, 10.0, |ui| {
        page_switch(ui, part);
        let name = |name: &str, count: usize| format!("{name} {}", thousands(count));
        let names = [
            name("Pages", shown.visited.len()),
            name("Waiting", shown.frontier.waiting()),
            name("Skipped", shown.frontier.skipped_count),
        ];
        let lists = [
            (List::Visited, names[0].as_str()),
            (List::Waiting, names[1].as_str()),
            (List::Skipped, names[2].as_str()),
        ];
        seg(ui, &mut state.list, &lists, false);
    });
    let mut y = parts[1].top();
    y += progress(ui, parts[1], &crawl.plan, &shown);
    if shown.needs_scripts {
        let at = pos2(rect.left() + 10.0, y);
        let text = "The first page is drawn by scripts, which the crawler does not run, so it may find little. Browse the site through the proxy to see the rest.";
        y += notice(ui, at, rect.width() - 20.0, icon::INFO, text, pal().res) + 8.0;
    }
    let rest = rect.with_min_y(y);
    match state.list {
        List::Visited => visited(ui, rest, &crawl.plan, &shown),
        List::Waiting => {
            waiting(ui, rest, &crawl.plan, &shown);
            None
        }
        List::Skipped => skipped(ui, rest, &crawl.plan, &shown),
    }
    .into_iter()
    .for_each(|own| action = Some(own));
    action
}

/// What it does now. Returns the height.
fn progress(ui: &mut Ui, rect: Rect, plan: &Plan, state: &State) -> f32 {
    let p = pal();
    let line = Rect::from_min_max(
        rect.min + vec2(18.0, 0.0),
        pos2(rect.right() - 18.0, rect.top() + 28.0),
    );
    let count = state.visited.len();
    let left = state
        .pause
        .map(|end| end.saturating_duration_since(Instant::now()));
    let (text, color) = match (&state.end, left) {
        (Some(end), _) if end.is_problem() => (end.text(), status_text(500)),
        (Some(end), _) => (end.text(), p.t1),
        (None, Some(left)) => {
            let text = format!(
                "The server asked for a pause, {} s left",
                left.as_secs() + 1
            );
            (text, p.t1)
        }
        (None, None) => {
            let text = format!("Visiting page {} of at most {}", count + 1, plan.most_pages);
            (text, p.t0)
        }
    };
    cell(ui, line, Align::Min, &text, font(W::Regular, 13.0), color);
    let track = Rect::from_min_size(line.left_bottom(), vec2(line.width(), 4.0));
    block(ui, track, p.raise);
    // Of what is known so far, which grows.
    let known = (count + state.frontier.waiting()).clamp(1, plan.most_pages.max(1));
    let share = match &state.end {
        Some(End::Finished) => 1.0,
        _ => (count as f32 / known as f32).min(1.0),
    };
    block(
        ui,
        track.with_max_x(track.left() + track.width() * share),
        p.t0,
    );
    44.0
}

/// Without the host if it is the one of the start.
fn short(plan: &Plan, url: &Url) -> String {
    match url.origin() == plan.start.origin() {
        true => url[url::Position::BeforePath..].to_string(),
        false => url.to_string(),
    }
}

fn head(ui: &mut Ui, rect: Rect, widths: &[f32], titles: &[&str]) -> (Table, Rect) {
    let (head, body) = rect.split_top_bottom_at_y(rect.top() + 27.0);
    let table = Table::new(head.x_range(), widths);
    table.head(ui, head, titles);
    (table, body)
}

fn visited(ui: &mut Ui, rect: Rect, plan: &Plan, state: &State) -> Option<Action> {
    let p = pal();
    let mut action = None;
    let titles = ["Status", "Address", ">New links"];
    let (table, body) = head(ui, rect, &[74.0, 0.0, 96.0], &titles);
    let count = state.visited.len();
    rows_growing(ui, "crawl_visited", body, ROW, count, None, |ui, i, at| {
        let own = &state.visited[i];
        let response = row(ui, ("visited", i), at, false);
        status(ui, table.cell(at, 0), own.status);
        let place = table.cell(at, 1);
        cell(
            ui,
            place,
            Align::Min,
            &short(plan, &own.url),
            font(W::Mono, 12.5),
            p.t0,
        );
        if own.found > 0 {
            let text = thousands(own.found);
            cell(
                ui,
                table.cell(at, 2),
                Align::Max,
                &text,
                font(W::Regular, 13.0),
                p.t1,
            );
        }
        let hint = match own.error.as_str() {
            "" => "Show it in History",
            error => error,
        };
        if response.on_hover_text(hint).clicked() {
            action = Some(Action::Show(own.entry));
        }
    });
    action
}

fn waiting(ui: &mut Ui, rect: Rect, plan: &Plan, state: &State) {
    let p = pal();
    if state.frontier.waiting() == 0 {
        let hint = "Every link that was found is visited or skipped.";
        return empty(ui, rect, icon::HOURGLASS, "Nothing is waiting", hint);
    }
    let titles = ["Address", "Link", ">Links deep"];
    let (table, body) = head(ui, rect, &[0.0, 200.0, 96.0], &titles);
    let count = state.frontier.waiting();
    let id = "crawl_waiting";
    rows(ui, id, body, ROW, count, |ui, i, at| {
        let Some(step) = state.frontier.steps().nth(i) else {
            return;
        };
        let url = short(plan, &step.link.url);
        cell(
            ui,
            table.cell(at, 0),
            Align::Min,
            &url,
            font(W::Mono, 12.5),
            p.t0,
        );
        let text = label_of(&step.link.kind, &step.link.text);
        cell(
            ui,
            table.cell(at, 1),
            Align::Min,
            text,
            font(W::Regular, 12.5),
            p.t2,
        );
        let depth = step.depth.to_string();
        cell(
            ui,
            table.cell(at, 2),
            Align::Max,
            &depth,
            font(W::Regular, 13.0),
            p.t1,
        );
    });
}

fn label_of<'a>(kind: &Kind, text: &'a str) -> &'a str {
    match kind {
        Kind::Mention if text.is_empty() => "Found in a script or in data",
        _ => text,
    }
}

fn skipped(ui: &mut Ui, rect: Rect, plan: &Plan, state: &State) -> Option<Action> {
    let p = pal();
    let mut action = None;
    let count = state.frontier.listed();
    if count == 0 {
        let hint =
            "Links that could change something, forms, and links to other hosts are listed here.";
        empty(ui, rect, icon::HAND_PALM, "Nothing was skipped", hint);
        return None;
    }
    let is_narrow = rect.width() < 760.0;
    let widths = match is_narrow {
        true => [68.0, 0.0, 104.0, 200.0, 40.0],
        false => [76.0, 0.0, 180.0, 232.0, 40.0],
    };
    let titles = ["Method", "Address", "Link", "Why", ""];
    let (table, body) = head(ui, rect, &widths, &titles);
    rows(ui, "crawl_skipped", body, ROW, count, |ui, i, at| {
        let Some(own) = state.frontier.listed_at(i) else {
            return;
        };
        let name = match &own.link.kind {
            Kind::Form(form) => form.method.as_str(),
            _ => "GET",
        };
        method(ui, table.cell(at, 0), name);
        let url = short(plan, &own.link.url);
        cell(
            ui,
            table.cell(at, 1),
            Align::Min,
            &url,
            font(W::Mono, 12.5),
            p.t0,
        );
        let text = label_of(&own.link.kind, &own.link.text);
        cell(
            ui,
            table.cell(at, 2),
            Align::Min,
            text,
            font(W::Regular, 12.5),
            p.t2,
        );
        let why = own.reason.text();
        cell(
            ui,
            table.cell(at, 3),
            Align::Min,
            &why,
            font(W::Regular, 12.5),
            p.t1,
        );
        flow(ui, table.cell(at, 4), 0.0, |ui| {
            let button = icon_btn(icon::REPEAT).small().ghost();
            let hint = "Open it in Repeater, without sending it";
            if ui.add(button).on_hover_text(hint).clicked() {
                let request = own.request().into_iter().collect();
                action = Some(Action::Open(Tool::Repeater, request));
            }
        });
    });
    action
}
