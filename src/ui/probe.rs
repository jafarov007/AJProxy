//! The scan of one request that somebody has chosen.

use egui::{pos2, vec2, Align, DragValue, Rect, Ui};
use std::time::Duration;

use super::kit::*;
use super::scanner::{page_switch, severity_color, Action, Part};
use super::syntax::Language;
use crate::crawler::is_allowed;
use crate::models::*;
use crate::probe::{Check, End, Finding, Plan, Scan, State};
use crate::scanner::SEVERITIES;

const ROW: f32 = 50.0;

#[derive(Default)]
pub struct ProbeState {
    pub plan: Option<Plan>,
    pub scan: Option<Scan>,
    /// Of all scans in this project.
    pub findings: Vec<Finding>,
    pub selected: Option<String>,
    /// So many findings of the scan are in the list.
    seen: usize,
    /// Whether somebody still has to be told that it is over.
    is_watched: bool,
    is_refused: bool,
}

impl ProbeState {
    pub fn new(findings: Vec<Finding>) -> Self {
        Self {
            findings,
            ..Default::default()
        }
    }

    fn is_running(&self) -> bool {
        self.scan.as_ref().is_some_and(Scan::is_running)
    }

    /// Takes over a request, without sending anything.
    pub fn choose(&mut self, request: OutgoingRequest) {
        if self.is_running() {
            self.is_refused = true;
            return;
        }
        self.plan = Some(Plan::new(request.target, request.draft));
        self.scan = None;
        self.selected = None;
    }

    fn start(&mut self, scope: &Scope) {
        if let Some(plan) = self.plan.clone() {
            self.scan = Some(Scan::start(plan, scope));
            self.is_watched = true;
            self.seen = 0;
        }
    }

    pub fn add(&mut self, finding: Finding) {
        let key = finding.key();
        match self.findings.iter_mut().find(|own| own.key() == key) {
            Some(own) => *own = finding,
            None => self.findings.push(finding),
        }
        // The worst is first.
        let rank = |own: &Finding| SEVERITIES.iter().position(|s| *s == own.check.severity());
        self.findings.sort_by_key(rank);
        self.selected.get_or_insert(key);
    }
}

/// Called for every frame, whatever page is open.
pub fn follow(ctx: &egui::Context, state: &mut ProbeState, scope: &Scope) {
    if std::mem::take(&mut state.is_refused) {
        toast_error(ctx, "Another scan is running. Stop it first");
    }
    let Some(scan) = state.scan.as_ref().filter(|_| state.is_watched) else {
        return;
    };
    scan.follow(scope);
    let (new, count, end) = {
        let own = scan.state();
        let new = own.findings[state.seen..].to_vec();
        (new, own.findings.len(), own.end.clone())
    };
    state.seen = count;
    new.into_iter().for_each(|finding| state.add(finding));
    let Some(end) = end else {
        return;
    };
    state.is_watched = false;
    match (&end, count) {
        (End::Stopped, _) => {}
        (End::Finished, 0) => toast(ctx, "The scan found nothing"),
        (End::Finished, _) => toast(ctx, format!("The scan found {}", plural(count, "problem"))),
        _ => toast_error(ctx, say("Scan: {}", &[&end.text()])),
    }
}

pub fn render(
    ui: &mut Ui,
    rect: Rect,
    part: &mut Part,
    state: &mut ProbeState,
    scope: &mut Scope,
) -> Option<Action> {
    let mut action = None;
    let width = if rect.width() < 1150.0 {
        -330.0
    } else {
        -390.0
    };
    let [left, right] = draggable(ui, "probe", rect, false, width, 300.0);
    let key = state.selected.clone();
    let chosen = key.and_then(|key| state.findings.iter().position(|own| own.key() == key));
    let (list, below) = match chosen {
        Some(_) => {
            let [list, below] = draggable(ui, "probe_finding", left, true, 0.36, 150.0);
            (list, Some(below))
        }
        None => (left, None),
    };
    pane(ui, list, "probe_findings", |ui| {
        action = findings(ui, list, part, state);
    });
    if let (Some(below), Some(i)) = (below, chosen.filter(|i| *i < state.findings.len())) {
        pane(ui, below, "probe_details", |ui| {
            action = details(ui, below, state, i).or(action.take());
        });
    }
    pane(ui, right, "probe_plan", |ui| plan(ui, right, state, scope));
    action
}

fn open(finding: &Finding) -> Action {
    let request = OutgoingRequest {
        target: finding.target.clone(),
        draft: finding.draft.clone(),
        entry: None,
        answer: None,
    };
    Action::Open(Tool::Repeater, request)
}

fn findings(ui: &mut Ui, rect: Rect, part: &mut Part, state: &mut ProbeState) -> Option<Action> {
    let p = pal();
    let mut action = None;
    let parts = split_y(rect, &[46.0, 0.0], 0.0);
    let bar = parts[0];
    flow(ui, bar.with_min_x(bar.left() + 10.0), 7.0, |ui| {
        page_switch(ui, part);
    });
    let has_some = !state.findings.is_empty();
    flow_right(ui, bar.with_max_x(bar.right() - 10.0), 7.0, |ui| {
        let button = btn("Copy report").icon(icon::COPY);
        let button = ui.add(button.enabled(has_some));
        if button
            .hint("Copies all of these findings as Markdown")
            .clicked()
        {
            let texts: Vec<_> = state.findings.iter().map(Finding::as_markdown).collect();
            copy(ui, texts.join("\n"), "Report");
        }
        let button = ui.add(btn("Clear").icon(icon::ERASER).enabled(has_some));
        if button.hint("Removes all of these findings").clicked() {
            state.findings.clear();
            state.selected = None;
        }
    });
    let mut rest = parts[1];
    if let Some(scan) = &state.scan {
        rest = rest.with_min_y(rest.top() + progress(ui, rest, &scan.plan, &scan.state()));
    }
    if !has_some {
        let is_finished = state.scan.is_some() && !state.is_running();
        let (title, hint) = match (&state.plan, state.is_running(), is_finished) {
            (None, ..) => ("No request chosen", "Click a request in History with the right mouse button and choose “Scan this request”, or use the scan button in Repeater."),
            (_, true, _) => ("No findings so far", "Whatever is found is asked for a second time before it is listed here."),
            (_, _, true) => ("No findings", "That does not mean that the request is safe. Only a few problems are looked for."),
            _ => ("Nothing was sent yet", "Look at the plan on the right, then start the scan."),
        };
        empty(ui, rest, icon::SCAN, title, hint);
        return None;
    }
    let count = state.findings.len();
    let mut removed = None;
    rows(ui, "probe_rows", rest, ROW, count, |ui, i, at| {
        let own = &state.findings[i];
        let key = own.key();
        let is_selected = state.selected.as_ref() == Some(&key);
        let response = row(ui, ("probe", &key), at, is_selected);
        if i > 0 {
            hline(ui, at.x_range(), at.top());
        }
        let severity = own.check.severity();
        let dot = pos2(at.left() + 22.0, at.center().y);
        ui.painter()
            .circle_filled(dot, 4.0, severity_color(severity));
        let place = at.with_min_x(at.left() + 33.0);
        let regular = font(W::Regular, 13.0);
        cell(ui, place, Align::Min, severity, regular.clone(), p.t0);
        let mut end = at.right() - 14.0;
        if !own.is_sure {
            let place = at.with_max_x(end);
            end = cell(ui, place, Align::Max, "Check by hand", regular, p.t2).left() - 11.0;
        }
        let line = |top: f32| {
            let start = at.min + vec2(99.0, top);
            Rect::from_min_max(start, pos2(end, start.y + 18.0))
        };
        let title = format!("{}: {}", t(own.check.title()), own.place);
        let semi = font(W::Semi, 13.0);
        cell(ui, line(7.0), Align::Min, &title, semi, p.t0);
        let url = own.url.split_once("://").map_or("", |(_, url)| url);
        let text = say("{} {}", &[&own.method, &url]);
        cell(ui, line(25.0), Align::Min, &text, font(W::Mono, 12.0), p.t2);
        if response.clicked() {
            state.selected = Some(key);
        }
        response.context_menu(|ui| {
            if item_icon(ui, icon::REPEAT, "Send to Repeater", "") {
                action = Some(open(own));
            }
            if item_icon(ui, icon::COPY, "Copy as Markdown", "") {
                copy(ui, own.as_markdown(), "Finding");
            }
            if item_icon(ui, icon::TRASH, "Remove", "") {
                removed = Some(i);
            }
        });
    });
    if let Some(i) = removed {
        state.findings.remove(i);
    }
    action
}

/// What it does now. Returns the height.
fn progress(ui: &mut Ui, rect: Rect, plan: &Plan, state: &State) -> f32 {
    let p = pal();
    let line = Rect::from_min_max(
        rect.min + vec2(18.0, 0.0),
        pos2(rect.right() - 18.0, rect.top() + 28.0),
    );
    let most = plan.most();
    let sent = plural(state.sent, "request");
    let (text, color) = match &state.end {
        Some(end) if end.is_problem() => {
            (say("{}, after {}", &[&end.text(), &sent]), status_text(500))
        }
        Some(end) => {
            let end = end.text();
            let text = match state.without_answer {
                0 => say("{} after {}", &[&end, &sent]),
                count => say(
                    "{} after {}. {} had no useful answer",
                    &[&end, &sent, &plural(count, "request")],
                ),
            };
            (text, p.t1)
        }
        None => {
            let now = match state.now.rsplit_once(": ") {
                Some((place, check)) => format!("{place}: {}", t(check)),
                None => state.now.clone(),
            };
            let text = format!("Sent {} of at most {}. {now}", state.sent, most);
            (text, p.t0)
        }
    };
    cell(ui, line, Align::Min, &text, font(W::Regular, 13.0), color);
    let track = Rect::from_min_size(line.left_bottom(), vec2(line.width(), 4.0));
    block(ui, track, p.raise);
    // Most checks need fewer requests than announced, so values are counted.
    let places = plan.places.iter().filter(|place| place.is_on).count();
    let share = match &state.end {
        Some(End::Finished) => 1.0,
        _ => state.done as f32 / places.max(1) as f32,
    };
    let done = track.with_max_x(track.left() + track.width() * share);
    block(ui, done, p.t0);
    44.0
}

fn details(ui: &mut Ui, rect: Rect, state: &mut ProbeState, i: usize) -> Option<Action> {
    let p = pal();
    let mut action = None;
    let own = &state.findings[i];
    let mut is_removed = false;
    let rest = header(ui, rect, own.check.title(), Tone::Plain, |ui| {
        let button = btn("Repeater").icon(icon::REPEAT).small();
        let hint = "Opens the request with the changed value";
        if ui.add(button).hint(hint).clicked() {
            action = Some(open(own));
        }
        let button = ui.add(btn("Copy").icon(icon::COPY).small());
        let hint = "Copies the finding as Markdown for a report";
        if button.hint(hint).clicked() {
            copy(ui, own.as_markdown(), "Finding");
        }
        is_removed = ui.add(btn("Remove").icon(icon::TRASH).small()).clicked();
    });
    let at = rest.min + vec2(18.0, 0.0);
    let width = rest.width() - 36.0;
    let sure = match own.check {
        _ if !own.is_sure => "Check this by hand.",
        Check::Database | Check::File => "Seen twice.",
        Check::Condition => "Seen three times with different numbers.",
        _ => "Seen twice with different values.",
    };
    let text = format!("{} {} {}", t(own.check.why()), t(&own.note), t(sure));
    let mut y = at.y;
    y += paragraph(ui, pos2(at.x, y), width, &text, 13.0, p.t1) + 6.0;
    let text = format!("What helps: {}", own.check.fix());
    y += paragraph(ui, pos2(at.x, y), width, &text, 13.0, p.t2) + 8.0;

    let rest = rest.with_min_y(y);
    let (left, right) = rest.split_left_right_at_fraction(0.5);
    hline(ui, rest.x_range(), rest.top());
    let marked = |line: Option<usize>, tone: Tone| {
        let mut notes = Notes::default();
        if let Some(line) = line {
            notes.0.insert(line, (tone, None));
        }
        notes
    };
    let key = own.key();
    let title = say("{} was changed", &[&own.place]);
    let below = header(ui, left, &title, Tone::Request, |ui| {
        muted(ui, own.kind.title());
    });
    let notes = marked(Some(own.sent_line), Tone::Request);
    let text = own.draft.text.replace("\r\n", "\n");
    let id = format!("probe_request {key}");
    code_view(ui, below, &id, &text, Language::Http, &notes);
    let below = header(ui, right, "Answer", Tone::Response, |ui| {
        muted(ui, own.status.to_string());
    });
    let notes = marked(own.line, Tone::Response);
    let id = format!("probe_answer {key}");
    code_view(ui, below, &id, &own.answer, Language::Http, &notes);
    if is_removed {
        state.findings.remove(i);
        state.selected = None;
    }
    action
}

fn plan(ui: &mut Ui, rect: Rect, state: &mut ProbeState, scope: &mut Scope) {
    let is_running = state.is_running();
    let Some(plan) = &mut state.plan else {
        header(ui, rect, "Plan", Tone::Plain, |_| {});
        let hint = "The plan shows what would be sent, before anything is.";
        empty(ui, rect, icon::LIST_BULLETS, "Nothing planned", hint);
        return;
    };
    let refusal = plan.refusal(scope);
    let may_change = plan.may_change();
    let mut starts = false;
    let rest = header(ui, rect, "Plan", Tone::Plain, |ui| {
        if is_running {
            let stop = btn("Stop").icon(icon::STOP).danger().small();
            if let (true, Some(scan)) = (ui.add(stop).clicked(), &state.scan) {
                scan.stop();
            }
            return;
        }
        let start = btn("Start").icon(icon::PLAY).primary().small();
        let button = ui.add(start.enabled(refusal.is_none()));
        let hint = refusal.unwrap_or("Sends the requests of this plan");
        starts = button.hint(hint).clicked();
    });
    // The numbers of a scan at work must stay as they are.
    let was = is_running.then(|| plan.clone());
    scroll(ui, "probe_plan", rest, |ui, space| {
        let p = pal();
        let (left, right) = (space.left() + 18.0, space.right() - 18.0);
        let width = right - left;
        let mut y = space.top();
        let line = |y: f32, height: f32| Rect::from_min_max(pos2(left, y), pos2(right, y + height));
        let title = |ui: &mut Ui, y: f32, text: &str| {
            let font = font(W::Medium, 12.5);
            cell(ui, line(y, 18.0), Align::Min, text, font, pal().t1);
        };

        let request = plan.draft.to_request();
        let host = plan.target.authority();
        let text = format!("{} {host}{}", request.method(), request.target());
        let mono = font(W::Mono, 12.5);
        cell(ui, line(y, 18.0), Align::Min, &text, mono, p.t0);
        y += 26.0;
        let most = plan.most();
        let seconds = Duration::from_secs_f64(most as f64 / plan.per_second.max(0.05)).as_secs();
        let time = match seconds {
            0..=90 => plural(seconds.max(1) as usize, "second"),
            _ => plural(seconds.div_ceil(60) as usize, "minute"),
        };
        let text = match most {
            0 => "No request would be sent".to_string(),
            1.. => format!("At most {}, in about {time}", plural(most, "request")),
        };
        let semi = font(W::Semi, 15.0);
        cell(ui, line(y, 22.0), Align::Min, &text, semi, p.t0);
        y += 26.0;
        if let Some(session) = plan.session() {
            let name = &session.session().name;
            let text = format!("Sent as “{name}”. What the session sends to log in comes on top.");
            y += paragraph(ui, pos2(left, y), width, &text, 12.5, p.t2) + 4.0;
        }
        y += 6.0;

        if !is_allowed(scope, &plan.target) {
            let text = "A scan only goes to sites that you have allowed by name.";
            y += notice(ui, pos2(left, y), width, icon::HAND_PALM, text, p.req) + 8.0;
            flow(ui, line(y, 30.0), 0.0, |ui| {
                let button = btn(say("Allow {}", &[&host])).icon(icon::CHECK);
                let hint = "From then on, all tools send requests to allowed hosts only. The scope is in Target map.";
                if ui.add(button).hint(hint).clicked() {
                    scope.only_allowed = true;
                    scope.set(&plan.target, true);
                }
            });
            y += 40.0;
        }
        if may_change {
            let text = format!("This request may change something at the server, and it would be sent up to {most} times: many orders, messages or changed entries, with strange values in them.");
            y += notice(ui, pos2(left, y), width, icon::WARNING, &text, p.req) + 6.0;
            flow(ui, line(y, 26.0), 0.0, |ui| {
                check(ui, &mut plan.allows_change, "Send it anyway");
            });
            y += 34.0;
        }

        title(ui, y, "Look for");
        y += 22.0;
        for own in Check::ALL {
            let mut is_on = plan.checks.contains(&own);
            flow(ui, line(y, 24.0), 0.0, |ui| {
                if check(ui, &mut is_on, own.title()).changed() {
                    let is_wanted = |other: &Check| match *other == own {
                        true => is_on,
                        false => plan.checks.contains(other),
                    };
                    plan.checks = Check::ALL.into_iter().filter(is_wanted).collect();
                }
            });
            y += 24.0;
            let at = pos2(left + 24.0, y);
            y += paragraph(ui, at, width - 24.0, own.sends(), 12.0, p.t2) + 6.0;
        }
        y += 4.0;
        flow(ui, line(y, 30.0), 7.0, |ui| {
            let speed = DragValue::new(&mut plan.per_second)
                .speed(0.1)
                .max_decimals(1)
                .clamp_range(0.1..=10.0);
            number(ui, 58.0, speed);
            muted(ui, "requests per second at most");
        });
        y += 42.0;

        let chosen = plan.places.iter().filter(|place| place.is_on).count();
        let count = plan.places.len();
        title(ui, y, &format!("Values to change, {chosen} of {count}"));
        y += 22.0;
        if plan.places.is_empty() {
            let text = "The request has no values that could be changed.";
            y += paragraph(ui, pos2(left, y), width, text, 12.5, p.t2) + 6.0;
        }
        for place in &mut plan.places {
            let at = line(y, 26.0);
            y += 26.0;
            if !ui.is_rect_visible(at) {
                continue;
            }
            let value = place.value(&plan.draft.text);
            let half = at.left() + width * 0.5;
            flow(ui, at.with_max_x(half), 0.0, |ui| {
                let name: String = place.name.chars().take(18).collect();
                check(ui, &mut place.is_on, &own(&name)).hint(own(&place.name));
            });
            let kind = place.kind.title();
            let regular = font(W::Regular, 12.5);
            let own = at.with_min_x(half).with_max_x(half + 62.0);
            cell(ui, own, Align::Min, kind, regular, p.t2);
            let value: String = value.chars().take(80).collect();
            let own = at.with_min_x(half + 66.0);
            cell(ui, own, Align::Min, &value, font(W::Mono, 12.0), p.t1);
        }
        y += 10.0;
        let text = "Only scan what you may test. Findings are signs, not proofs, so check each one yourself.";
        y += notice(ui, pos2(left, y), width, icon::INFO, text, p.res);
        y + 14.0
    });
    if let Some(was) = was {
        state.plan = Some(was);
    }
    if starts {
        state.start(scope);
    }
}
