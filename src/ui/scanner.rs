//! Problems that the captured traffic shows.

use egui::{pos2, vec2, Align, Rect, Ui};
use std::collections::BTreeSet;
use std::sync::Arc;

use super::kit::*;
use super::syntax::Language;
use crate::models::*;
use crate::scanner::checks::{Side, CHECKS};
use crate::scanner::{excerpt, report, Issue, Issues, Wanted, SEVERITIES};

const ROW: f32 = 57.0;

/// Which page is shown.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Part {
    /// What the captured traffic shows, without sending anything.
    #[default]
    Traffic,
    /// The scan of a single request.
    Request,
}

pub fn page_switch(ui: &mut Ui, part: &mut Part) {
    let parts = [(Part::Traffic, "Traffic"), (Part::Request, "Active scan")];
    seg(ui, part, &parts, false);
}

#[derive(Default)]
pub struct ScannerState {
    pub part: Part,
    pub probe: super::probe::ProbeState,
    pub issues: Issues,
    /// Keys of issues that somebody has hidden in this project.
    pub hidden: BTreeSet<String>,
    shows_hidden: bool,
    query: String,
    severity: Option<&'static str>,
    pub selected: Option<String>,
}

pub enum Action {
    Show(u32),
    SendTo(u32, Tool),
    Open(Tool, OutgoingRequest),
}

impl ScannerState {
    pub fn new(hidden: BTreeSet<String>, findings: Vec<crate::probe::Finding>) -> Self {
        Self {
            hidden,
            probe: super::probe::ProbeState::new(findings),
            ..Default::default()
        }
    }

    pub fn update(&mut self, settings: &AppSettings) {
        self.issues.update(&Wanted {
            scope: settings.scope.clone(),
            off: settings.checks_off.clone(),
            hidden: self.hidden.clone(),
            shows_hidden: self.shows_hidden,
            without_noise: settings.filter_noisy_domains,
        });
    }
}

pub fn severity_color(severity: &str) -> egui::Color32 {
    let p = pal();
    match severity {
        "high" => p.chart[3],
        "medium" => p.chart[2],
        "low" => p.chart[0],
        _ => p.res,
    }
}

/// Lets the user choose one severity. `count` tells how many there are.
pub fn severity_menu(
    ui: &mut Ui,
    chosen: &mut Option<&'static str>,
    count: impl Fn(&str) -> usize,
) {
    let title = match chosen {
        Some(severity) => format!("Only {severity}"),
        None => "All severities".to_string(),
    };
    menu(ui, "severity", btn(title).caret(), |ui| {
        if item(ui, "All severities", chosen.is_none()) {
            *chosen = None;
        }
        for severity in SEVERITIES {
            let text = format!("Only {severity}, {}", count(severity));
            if item(ui, &text, *chosen == Some(severity)) {
                *chosen = Some(severity);
            }
        }
    });
}

/// What a row of a list of findings shows.
pub struct Line<'a> {
    pub severity: &'a str,
    pub title: &'a str,
    pub url: &'a str,
    pub count: usize,
    pub entry_id: u32,
    pub is_faint: bool,
}

/// Returns whether somebody wants to see the request.
pub fn line(ui: &mut Ui, at: Rect, finding: &Line) -> bool {
    let p = pal();
    let mut is_clicked = false;
    let color = severity_color(finding.severity);
    let strong = if finding.is_faint { p.t2 } else { p.t0 };
    ui.painter()
        .circle_filled(pos2(at.left() + 22.0, at.center().y), 4.0, color);
    let place = at.with_min_x(at.left() + 33.0);
    let severity = font(W::Regular, 13.0);
    cell(ui, place, Align::Min, finding.severity, severity, strong);
    let mut end = at.right() - 14.0;
    flow_right(ui, at.with_max_x(end), 11.0, |ui| {
        let button = ui.add(btn(finding.entry_id.to_string()).small());
        let button = button.on_hover_text("Show the request in History");
        is_clicked = button.clicked();
        let times = match finding.count {
            1 => "once".to_string(),
            n => format!("{} times", thousands(n)),
        };
        muted(ui, times);
        end = ui.min_rect().left();
    });
    let line = |top: f32| {
        Rect::from_min_max(
            at.min + vec2(99.0, top),
            pos2(end - 11.0, at.top() + top + 18.0),
        )
    };
    let title = font(W::Semi, 13.0);
    cell(ui, line(10.5), Align::Min, finding.title, title, strong);
    let url = finding.url.split_once("://");
    let url = url.map_or(finding.url, |(_, url)| url);
    let mono = font(W::Mono, 12.0);
    cell(ui, line(28.5), Align::Min, url, mono, p.t2);
    is_clicked
}

pub fn render(
    ui: &mut Ui,
    rect: Rect,
    state: &mut ScannerState,
    settings: &mut AppSettings,
    entries: &[Arc<HttpEntry>],
) -> Option<Action> {
    if state.part == Part::Request {
        let part = &mut state.part;
        return super::probe::render(ui, rect, part, &mut state.probe, &mut settings.scope);
    }
    let all = state.issues.list.clone();
    let needle = state.query.trim().to_lowercase();
    let matching: Vec<&Issue> = all
        .iter()
        .filter(|issue| {
            [&issue.title, &issue.url, &issue.detail]
                .iter()
                .any(|text| text.to_lowercase().contains(&needle))
        })
        .collect();
    let shown: Vec<&Issue> = matching
        .iter()
        .filter(|issue| state.severity.is_none_or(|only| issue.severity == only))
        .copied()
        .collect();

    let mut action = None;
    let [left, right] = draggable(ui, "scanner", rect, false, -470.0, 340.0);
    pane(ui, left, "issues", |ui| {
        let (bar, rest) = left.split_top_bottom_at_y(left.top() + 46.0);
        toolbar(ui, bar, state, settings, &matching, &shown);
        action = list(ui, rest, state, settings, &all, &shown);
    });
    pane(ui, right, "issue", |ui| {
        let chosen = state.selected.as_ref();
        let chosen = chosen.and_then(|key| all.iter().find(|issue| issue.key == *key));
        match chosen {
            Some(issue) => {
                let entry = entries.iter().find(|entry| entry.id == issue.entry_id);
                let entry = entry.map(Arc::as_ref);
                action = details(ui, right, state, issue, entry).or(action.take());
            }
            None => {
                let hint = "Click a finding to see where it is, why it matters and what helps.";
                empty(ui, right, icon::CURSOR_CLICK, "Nothing selected", hint);
            }
        }
    });
    action
}

fn toolbar(
    ui: &mut Ui,
    rect: Rect,
    state: &mut ScannerState,
    settings: &mut AppSettings,
    matching: &[&Issue],
    shown: &[&Issue],
) {
    let mut end = rect.right();
    let right = Rect::from_min_max(rect.min, rect.max - vec2(10.0, 0.0));
    flow_right(ui, right, 7.0, |ui| {
        let button = btn("Copy report").icon(icon::COPY);
        let button = ui.add(button.enabled(!shown.is_empty()));
        let hint = "Copies the findings of this list as Markdown";
        if button.on_hover_text(hint).clicked() {
            let issues: Vec<Issue> = shown.iter().map(|issue| (*issue).clone()).collect();
            copy(ui, report::all(&issues), "Report");
        }
        checks_menu(ui, settings);
        end = ui.min_rect().left();
    });
    let left = Rect::from_min_max(rect.min + vec2(10.0, 0.0), pos2(end - 10.0, rect.bottom()));
    flow(ui, left, 7.0, |ui| {
        page_switch(ui, &mut state.part);
        let width = (left.width() - 420.0).clamp(90.0, 260.0);
        let hint = match width {
            170.0.. => "Search findings",
            _ => "Search",
        };
        field(width).search().hint(hint).show(ui, &mut state.query);
        severity_menu(ui, &mut state.severity, |severity| {
            matching.iter().filter(|i| i.severity == severity).count()
        });
        if state.issues.hidden > 0 {
            let button = icon_btn(icon::EYE_SLASH).on(state.shows_hidden);
            let hint = match state.shows_hidden {
                true => "Leave out what you have hidden".to_string(),
                false => format!("Show {} that you have hidden", state.issues.hidden),
            };
            if ui.add(button).on_hover_text(hint).clicked() {
                state.shows_hidden = !state.shows_hidden;
            }
        }
    });
}

/// Which checks are on, for all projects.
fn checks_menu(ui: &mut Ui, settings: &mut AppSettings) {
    let off = settings.checks_off.len();
    let title = match off {
        0 => "Checks".to_string(),
        off => format!("Checks: {off} off"),
    };
    let button = btn(title).caret().on(off > 0);
    menu(ui, "checks", button, |ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        if off > 0 && item(ui, "Turn all on", false) {
            settings.checks_off.clear();
        }
        egui::ScrollArea::vertical()
            .max_height(440.0)
            .show(ui, |ui| {
                for check in CHECKS {
                    let mut is_on = !settings.checks_off.contains(check.id);
                    ui.horizontal(|ui| {
                        ui.add_space(9.0);
                        let choice = super::kit::check(ui, &mut is_on, check.title);
                        if choice.on_hover_text(check.why).changed() {
                            match is_on {
                                true => settings.checks_off.remove(check.id),
                                false => settings.checks_off.insert(check.id.to_string()),
                            };
                        }
                        ui.add_space(9.0);
                    });
                }
            });
    })
    .on_hover_text("What the scanner looks for. It only reads, and never sends anything");
}

fn list(
    ui: &mut Ui,
    rect: Rect,
    state: &mut ScannerState,
    settings: &mut AppSettings,
    all: &[Issue],
    shown: &[&Issue],
) -> Option<Action> {
    let mut action = None;
    let mut rect = rect;
    if state.issues.out_of_scope > 0 {
        let (rest, foot) = rect.split_top_bottom_at_y(rect.bottom() - 32.0);
        rect = rest;
        hline(ui, foot.x_range(), foot.top());
        let count = thousands(state.issues.out_of_scope);
        let text = format!("{count} more on hosts that are out of scope");
        flow(ui, foot.with_min_x(foot.left() + 18.0), 7.0, |ui| {
            muted(ui, text)
        });
    }
    if shown.is_empty() {
        let (title, hint) = match (all.is_empty(), state.issues.out_of_scope) {
            (true, 0) => ("No findings", "Browse through the proxy. The scanner reads what comes by and lists known problems here. It never sends anything."),
            (true, _) => ("No findings in scope", "You can change the scope in the target map."),
            _ => ("No finding matches", "Remove a filter or try a shorter search text."),
        };
        empty(ui, rect, icon::SCAN, title, hint);
        return None;
    }
    rows(ui, "issue_rows", rect, ROW, shown.len(), |ui, i, at| {
        let issue = shown[i];
        let is_selected = state.selected.as_ref() == Some(&issue.key);
        let response = row(ui, ("issue", &issue.key), at, is_selected);
        if i > 0 {
            hline(ui, at.x_range(), at.top());
        }
        let is_hidden = state.hidden.contains(&issue.key);
        // Two cookies of a host are two findings, so the name belongs here.
        let title = match issue.detail.as_str() {
            "" => issue.title.clone(),
            detail if detail.chars().count() > 60 => issue.title.clone(),
            detail => format!("{}: {detail}", issue.title),
        };
        let finding = Line {
            severity: &issue.severity,
            title: &title,
            url: &issue.url,
            count: issue.count,
            entry_id: issue.entry_id,
            is_faint: is_hidden,
        };
        if line(ui, at, &finding) {
            action = Some(Action::Show(issue.entry_id));
        }
        if response.clicked() {
            state.selected = Some(issue.key.clone());
        }
        response.context_menu(|ui| {
            if item_icon(ui, icon::LIST_BULLETS, "Show in History", "") {
                action = Some(Action::Show(issue.entry_id));
            }
            if item_icon(ui, icon::REPEAT, "Send to Repeater", "") {
                action = Some(Action::SendTo(issue.entry_id, Tool::Repeater));
            }
            if item_icon(ui, icon::COPY, "Copy as Markdown", "") {
                copy(ui, report::one(issue), "Finding");
            }
            let text = if is_hidden { "Do not hide" } else { "Hide" };
            if item_icon(ui, icon::EYE_SLASH, text, "") {
                hide(state, &issue.key);
            }
            if let Some(check) = issue.check {
                if item_icon(ui, icon::X, "Never look for this", "") {
                    settings.checks_off.insert(check.id.to_string());
                    toast(ui.ctx(), "Turned off. The Checks menu turns it on again");
                }
            }
        });
    });
    action
}

fn hide(state: &mut ScannerState, key: &str) {
    if !state.hidden.remove(key) {
        state.hidden.insert(key.to_string());
    }
}

fn details(
    ui: &mut Ui,
    rect: Rect,
    state: &mut ScannerState,
    issue: &Issue,
    entry: Option<&HttpEntry>,
) -> Option<Action> {
    let p = pal();
    let mut action = None;
    let left = rect.left() + 18.0;
    let width = rect.width() - 36.0;
    let mut y = rect.top() + 14.0;
    let heading = |ui: &Ui, y: f32, text: &str, size: f32| {
        let place = Rect::from_min_size(pos2(left, y), vec2(width, size * 1.4));
        cell(ui, place, Align::Min, text, font(W::Semi, size), p.t0);
        place.height()
    };
    y += heading(ui, y, &issue.title, 15.0) + 5.0;
    let place = match issue.count {
        1 => format!("{}, once", issue.severity),
        n => format!("{}, in {} messages", issue.severity, thousands(n)),
    };
    let dot = pos2(left + 4.0, y + 8.5);
    ui.painter()
        .circle_filled(dot, 4.0, severity_color(&issue.severity));
    y += paragraph(ui, pos2(left + 14.0, y), width - 14.0, &place, 12.5, p.t2) + 10.0;

    let bar = Rect::from_min_size(pos2(left, y), vec2(width, 26.0));
    flow(ui, bar, 7.0, |ui| {
        let is_there = entry.is_some();
        let button = btn("Repeater").icon(icon::REPEAT).small();
        let button = ui.add(button.enabled(is_there));
        if button.on_hover_text("Try the request yourself").clicked() {
            action = Some(Action::SendTo(issue.entry_id, Tool::Repeater));
        }
        let button = btn("History").icon(icon::LIST_BULLETS).small();
        let button = ui.add(button.enabled(is_there));
        if button
            .on_hover_text("Show the request in History")
            .clicked()
        {
            action = Some(Action::Show(issue.entry_id));
        }
        let button = ui.add(btn("Copy").icon(icon::COPY).small());
        let hint = "Copies the finding as Markdown for a report";
        if button.on_hover_text(hint).clicked() {
            copy(ui, report::one(issue), "Finding");
        }
        let is_hidden = state.hidden.contains(&issue.key);
        let title = if is_hidden { "Do not hide" } else { "Hide" };
        let button = ui.add(btn(title).icon(icon::EYE_SLASH).small());
        let hint = "For what is no problem here. Only in this project";
        if button.on_hover_text(hint).clicked() {
            hide(state, &issue.key);
        }
    });
    y = bar.bottom() + 14.0;

    let of_extension;
    let texts: &[(&str, &str)] = match issue.check {
        Some(check) => &[("Why it matters", check.why), ("What helps", check.fix)],
        None => {
            of_extension = format!("The extension {} reported it.", issue.extension);
            &[("Where it comes from", &of_extension)]
        }
    };
    for (title, text) in texts {
        y += heading(ui, y, title, 13.0) + 3.0;
        y += paragraph(ui, pos2(left, y), width, text, 13.0, p.t1) + 12.0;
    }

    let (title, tone) = match issue.side {
        Side::Request => ("In the request", Tone::Request),
        Side::Response => ("In the response", Tone::Response),
    };
    let rest = rect.with_min_y(y);
    let rest = header(ui, rest, title, tone, |ui| {
        muted(ui, format!("number {}", issue.entry_id));
    });
    let Some(entry) = entry else {
        let at = rest.min + vec2(18.0, 14.0);
        let text = "The request is no longer in History. This is what was found:";
        let height = paragraph(ui, at, width, text, 13.0, p.t2);
        let rest = rest.with_min_y(at.y + height + 6.0);
        let notes = Notes::default();
        code_view(
            ui,
            rest,
            "evidence",
            &issue.evidence,
            Language::Plain,
            &notes,
        );
        return action;
    };
    let (head, body) = match issue.side {
        Side::Request => (&entry.request_headers, &entry.request_body),
        Side::Response => (&entry.response_headers, &entry.response_body),
    };
    let key = ui.id().with("excerpt");
    type Kept = Option<(String, Arc<excerpt::Excerpt>)>;
    let kept: Kept = ui.data(|data| data.get_temp(key));
    let part = match kept.filter(|(of, _)| *of == issue.key) {
        Some((_, part)) => part,
        None => {
            // Bodies can be long, so not in every frame.
            let part = Arc::new(excerpt::of(head, body, &issue.evidence));
            ui.data_mut(|data| data.insert_temp(key, Some((issue.key.clone(), part.clone()))));
            part
        }
    };
    let mut notes = Notes::default();
    if let Some(line) = part.line {
        notes.0.insert(line, (tone, None));
    }
    code_view(ui, rest, "evidence", &part.text, Language::Http, &notes);
    action
}
