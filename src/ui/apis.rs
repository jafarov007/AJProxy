//! Requests from descriptions of APIs, next to the paths that were visited.

use egui::{pos2, vec2, Align, Rect, Ui};
use std::collections::BTreeSet;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

use super::dialog;
use super::kit::*;
use super::syntax::Language;
use super::target_map::{page_switch, Action, Part};
use crate::graphql::{socket, Kind};
use crate::grpc;
use crate::models::*;
use crate::net::message::Request;
use crate::net::Client;
use crate::openapi::{self, Api, Operation};
use crate::repeater::Outgoing;
use crate::session::{self, Origin};
use crate::targets::Targets;

const ROW: f32 = 33.0;
const COLUMNS: [f32; 5] = [30.0, 76.0, 0.0, 164.0, 68.0];
/// More tabs at once would be of no use.
const MOST_TABS: usize = 100;
/// How long a server has for each answer about its schema.
const ASKING: Duration = Duration::from_secs(20);

pub struct ApisState {
    pub list: Vec<Api>,
    chosen: usize,
    query: String,
    only_unseen: bool,
    with_optional: bool,
    ticked: BTreeSet<usize>,
    pub selected: Option<usize>,
    /// How often each operation was seen, with what this was made from.
    seen: (Vec<usize>, Option<(u64, String)>),
    reading: Option<Receiver<Result<Api, String>>>,
    /// Whether the list has to be saved.
    pub has_changed: bool,
}

impl ApisState {
    pub fn new(list: Vec<Api>) -> Self {
        publish(&list);
        Self {
            list,
            chosen: 0,
            query: String::new(),
            only_unseen: false,
            with_optional: true,
            ticked: BTreeSet::new(),
            selected: None,
            seen: Default::default(),
            reading: None,
            has_changed: false,
        }
    }

    /// Shows a description. The same one again takes the place of the old.
    pub fn add(&mut self, mut api: Api) {
        self.has_changed = true;
        let known = self.list.iter().position(|old| {
            old.title == api.title && (old.servers == api.servers || api.servers.is_empty())
        });
        match known {
            Some(at) => {
                api.server.clone_from(&self.list[at].server);
                self.list[at] = api;
                self.choose(at);
            }
            None => {
                self.list.push(api);
                self.choose(self.list.len() - 1);
            }
        }
        publish(&self.list);
    }

    fn choose(&mut self, at: usize) {
        self.chosen = at;
        self.ticked.clear();
        self.selected = None;
        self.seen.1 = None;
    }

    fn api(&self) -> Option<&Api> {
        self.list.get(self.chosen)
    }

    fn count_seen(&mut self, targets: &Targets, version: u64) {
        let Some(api) = self.list.get(self.chosen) else {
            return;
        };
        let made_from = Some((version, api.server.clone()));
        if self.seen.1 != made_from {
            self.seen = (api.seen(targets), made_from);
        }
    }

    fn request(&self, at: usize) -> Option<OutgoingRequest> {
        let api = self.api()?;
        api.request(api.operations.get(at)?, self.with_optional)
    }
}

/// Makes the types of the messages known to all pages.
fn publish(list: &[Api]) {
    let schemas = list.iter().filter_map(|api| api.grpc.clone());
    grpc::set_schemas(schemas.map(Arc::new).collect());
}

/// Asks a server of gRPC for its schema. `request` has the login.
pub fn ask(ctx: &egui::Context, state: &mut ApisState, request: Outgoing) {
    start(ctx, state, move || {
        let session = request.session();
        let client = Client::new(ASKING);
        let send = |own: Request| {
            let target = &request.target;
            session::send(session.as_deref(), Origin::Repeater, &client, target, &own).0
        };
        let schema = grpc::reflection::ask(&request.request.head, send)?;
        openapi::from_grpc(schema, Some(&request.target.url()))
    });
}

/// Reads a description in the background, as some have many megabytes.
pub fn open(ctx: &egui::Context, state: &mut ApisState, text: Vec<u8>, from: Option<String>) {
    start(ctx, state, move || openapi::read(&text, from.as_deref()));
}

fn start(
    ctx: &egui::Context,
    state: &mut ApisState,
    read: impl FnOnce() -> Result<Api, String> + Send + 'static,
) {
    let (sender, receiver) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = sender.send(read());
        ctx.request_repaint();
    });
    state.reading = Some(receiver);
}

/// Tells what became of a description that somebody opened.
pub fn receive(ctx: &egui::Context, state: &mut ApisState) {
    let result = match state.reading.as_ref().map(Receiver::try_recv) {
        None | Some(Err(TryRecvError::Empty)) => return,
        Some(Ok(result)) => result,
        Some(Err(TryRecvError::Disconnected)) => Err("it is too strange".into()),
    };
    state.reading = None;
    match result {
        Ok(api) => {
            let count = plural(api.operations.len(), "request");
            let text = match api.left_out {
                0 => say("{} opened", &[&count]),
                more => format!("{count} opened, {more} could not be read"),
            };
            match missing(&api) {
                Some(missing) => toast_error(ctx, say("{}, but {}", &[&text, &missing])),
                None => toast(ctx, text),
            }
            state.add(api);
        }
        Err(error) => toast_error(ctx, format!("Could not read the description: {error}")),
    }
}

/// Files that others need but that were not there.
fn missing(api: &Api) -> Option<String> {
    let missing = &api.grpc.as_ref()?.missing;
    let first = missing.first()?;
    Some(match missing.len() {
        1 => format!("{first} was not found. Its fields have only numbers"),
        count => format!(
            "{first} and {} more were not found. Their fields have only numbers",
            count - 1
        ),
    })
}

fn open_file(ctx: &egui::Context, state: &mut ApisState) {
    let kinds = &[
        "json", "yaml", "yml", "graphql", "graphqls", "gql", "proto", "pb", "binpb", "desc",
        "protoset",
    ];
    let kind: dialog::Kind = ("OpenAPI, Swagger, GraphQL or gRPC", kinds);
    let Some(path) = dialog::open("Open an API description", kind) else {
        return;
    };
    match std::fs::read(&path) {
        Ok(text) => start(ctx, state, move || openapi::read_file(&path, &text)),
        Err(error) => toast_error(ctx, format!("Could not open {}: {error}", path.display())),
    }
}

/// `version` changes with `targets`.
pub fn render(
    ui: &mut Ui,
    rect: Rect,
    part: &mut Part,
    state: &mut ApisState,
    targets: &Targets,
    version: u64,
) -> Option<Action> {
    if state.list.is_empty() {
        pane(ui, rect, "apis", |ui| {
            let (bar, rest) = rect.split_top_bottom_at_y(rect.top() + 46.0);
            flow(ui, bar.with_min_x(bar.left() + 10.0), 7.0, |ui| {
                page_switch(ui, part);
                file_button(ui, state);
            });
            let hint = "Open a file of OpenAPI, Swagger, GraphQL or gRPC to see everything that an API can do as ready requests. If you captured one, right-click it in History.";
            empty(ui, rest, icon::BRACKETS_CURLY, "No API description", hint);
        });
        return None;
    }
    state.chosen = state.chosen.min(state.list.len() - 1);
    state.count_seen(targets, version);

    let mut action = None;
    let [left, right] = draggable(ui, "apis", rect, false, -430.0, 320.0);
    pane(ui, left, "apis", |ui| {
        let parts = split_y(left, &[46.0, 40.0, 27.0, 0.0], 0.0);
        first_bar(ui, parts[0], part, state);
        action = second_bar(ui, parts[1], state);
        action = list(ui, parts[2], parts[3], state).or(action.take());
    });
    pane(ui, right, "operation", |ui| {
        action = details(ui, right, state).or(action.take());
    });
    action
}

fn file_button(ui: &mut Ui, state: &mut ApisState) {
    if state.reading.is_some() {
        muted(ui, "Reading…");
    } else if ui.add(btn("Open a file").icon(icon::FOLDER_OPEN)).clicked() {
        open_file(ui.ctx(), state);
    }
}

fn first_bar(ui: &mut Ui, rect: Rect, part: &mut Part, state: &mut ApisState) {
    let mut end = rect.right();
    let right = Rect::from_min_max(rect.min, rect.max - vec2(10.0, 0.0));
    flow_right(ui, right, 7.0, |ui| {
        file_button(ui, state);
        end = ui.min_rect().left();
    });
    let left = Rect::from_min_max(rect.min + vec2(10.0, 0.0), pos2(end - 10.0, rect.bottom()));
    flow(ui, left, 7.0, |ui| {
        page_switch(ui, part);
        let width = (left.width() - 330.0).clamp(120.0, 260.0);
        let field = field(width).search().hint("Search requests");
        field.show(ui, &mut state.query);
        let button = btn("Not seen yet").icon(icon::FUNNEL).on(state.only_unseen);
        let hint = "Only requests that nobody has captured so far";
        if ui.add(button).hint(hint).clicked() {
            state.only_unseen = !state.only_unseen;
        }
    });
}

/// Which API, and where it is.
fn second_bar(ui: &mut Ui, rect: Rect, state: &mut ApisState) -> Option<Action> {
    let mut action = None;
    let mut end = rect.right();
    let right = Rect::from_min_max(rect.min, rect.max - vec2(10.0, 0.0));
    let count = state.ticked.len();
    let has_server = state
        .api()
        .is_some_and(|api| Target::from_url(api.server.trim()).is_some());
    flow_right(ui, right, 9.0, |ui| {
        let title = match count {
            0 => "Open in Repeater".to_string(),
            count => format!("Open {count} in Repeater"),
        };
        let is_ready = has_server && (1..=MOST_TABS).contains(&count);
        let button = btn(title).icon(icon::REPEAT).primary().enabled(is_ready);
        let hint = match count {
            0 => "Tick requests first".to_string(),
            _ if !has_server => "Write the address of the server first".to_string(),
            1..=MOST_TABS => "Makes a tab for each one. Nothing is sent yet".to_string(),
            _ => format!("Tick at most {MOST_TABS}"),
        };
        if ui.add(button).hint(hint).clicked() {
            let requests = state.ticked.iter().filter_map(|at| state.request(*at));
            action = Some(Action::Open(Tool::Repeater, requests.collect()));
            state.ticked.clear();
        }
        let hint = "Also fills in what may be left out, which is often what nobody tested";
        check(ui, &mut state.with_optional, "Optional values").hint(hint);
        end = ui.min_rect().left();
    });

    let left = Rect::from_min_max(rect.min + vec2(18.0, 0.0), pos2(end - 12.0, rect.bottom()));
    let mut chosen = None;
    let mut is_removed = false;
    flow(ui, left, 7.0, |ui| {
        let api = &mut state.list[state.chosen];
        let title: String = match api.title.chars().count() {
            0..=22 => own(&api.title),
            _ => own(&api.title.chars().take(21).chain(['…']).collect::<String>()),
        };
        let titles: Vec<String> = state.list.iter().map(|api| own(&api.title)).collect();
        menu(ui, "api", btn(title).caret(), |ui| {
            for (at, title) in titles.iter().enumerate() {
                if item(ui, title, at == state.chosen) {
                    chosen = Some(at);
                }
            }
            if item_icon(ui, icon::TRASH, "Remove this description", "") {
                is_removed = true;
            }
        });
        let api = &mut state.list[state.chosen];
        let space = ui.available_width() - if api.servers.len() > 1 { 37.0 } else { 0.0 };
        let is_wrong = Target::from_url(api.server.trim()).is_none();
        let written = field(space.clamp(90.0, 340.0))
            .mono()
            .hint("https://api.example.com/v1")
            .wrong(is_wrong)
            .show(ui, &mut api.server)
            .hint("The address that all paths are below");
        state.has_changed |= written.changed();
        if api.servers.len() > 1 {
            let servers = api.servers.clone();
            menu(ui, "server", icon_btn(icon::CARET_DOWN), |ui| {
                for server in servers {
                    if item(ui, &server, server == api.server) {
                        api.server = server;
                        state.has_changed = true;
                    }
                }
            })
            .hint("Other servers of this API");
        }
    });
    if let Some(at) = chosen {
        state.choose(at);
    }
    if is_removed {
        state.list.remove(state.chosen);
        publish(&state.list);
        state.has_changed = true;
        state.choose(0);
    }
    action
}

fn list(ui: &mut Ui, head: Rect, rect: Rect, state: &mut ApisState) -> Option<Action> {
    let api = state.list.get(state.chosen)?;
    let p = pal();
    let mut action = None;
    let needle = state.query.trim().to_lowercase();
    let seen = |at: usize| state.seen.0.get(at).copied().unwrap_or(0);
    let is_shown = |(at, operation): &(usize, &Operation)| {
        let kind = operation.call.as_ref().map(|call| call.kind.word());
        let texts = [
            operation.name(),
            &operation.summary,
            kind.unwrap_or(&operation.method),
        ];
        let mut texts = texts.iter().map(|text| text.to_lowercase());
        (!state.only_unseen || seen(*at) == 0) && texts.any(|text| text.contains(&needle))
    };
    let shown: Vec<_> = api.operations.iter().enumerate().filter(is_shown).collect();

    let table = Table::new(head.x_range(), &COLUMNS);
    let count = (0..api.operations.len()).filter(|at| seen(*at) > 0).count();
    let title = say(
        "{}, {} seen",
        &[&plural(api.operations.len(), "request"), &count],
    );
    table.head(ui, head, &["", "Method", &title, "Needs", ">Seen"]);
    let mut all = !shown.is_empty() && shown.iter().all(|(at, _)| state.ticked.contains(at));
    let place = table.cell(head, 0);
    let choice = flow(ui, place, 0.0, |ui| check(ui, &mut all, ""));
    if choice.hint("Tick all in this list").changed() {
        for (at, _) in &shown {
            match all {
                true => state.ticked.insert(*at),
                false => state.ticked.remove(at),
            };
        }
    }
    if shown.is_empty() {
        let hint = "Remove a filter or try a shorter search text.";
        empty(ui, rect, icon::FUNNEL, "No request matches", hint);
        return None;
    }
    let mut toggled = None;
    let mut selected = None;
    rows(ui, "api_rows", rect, ROW, shown.len(), |ui, i, at| {
        let (index, operation) = shown[i];
        let is_on = state.selected == Some(index);
        let response = row(ui, ("operation", index), at, is_on);
        let mut is_ticked = state.ticked.contains(&index);
        let place = table.cell(at, 0);
        if flow(ui, place, 0.0, |ui| check(ui, &mut is_ticked, "")).changed() {
            toggled = Some(index);
        }
        match &operation.call {
            None => method(ui, table.cell(at, 1), &operation.method),
            Some(call) => {
                let (text, weight, color) = match call.kind {
                    Kind::Query => ("query", W::Mono, p.t1),
                    Kind::Mutation => ("mutation", W::MonoBold, p.t0),
                    Kind::Subscription => ("subscr.", W::Mono, p.t1),
                };
                cell(
                    ui,
                    table.cell(at, 1),
                    Align::Min,
                    text,
                    font(weight, 12.5),
                    color,
                );
            }
        }
        let place = table.cell(at, 2);
        let mono = font(W::Mono, 12.5);
        let path = cell(ui, place, Align::Min, operation.name(), mono, p.t0);
        let place = place.with_min_x(path.right() + 14.0);
        if place.width() > 40.0 {
            let small = font(W::Regular, 12.5);
            cell(ui, place, Align::Min, &own(&operation.summary), small, p.t2);
        }
        let small = font(W::Regular, 12.5);
        cell(
            ui,
            table.cell(at, 3),
            Align::Min,
            needs(operation),
            small,
            p.t1,
        );
        let (text, size, color) = match seen(index) {
            0 => ("not yet".to_string(), 12.0, p.t2),
            count => (thousands(count), 13.0, p.t0),
        };
        let place = table.cell(at, 4);
        cell(ui, place, Align::Max, &text, font(W::Regular, size), color);
        if response.clicked() {
            selected = Some(index);
        }
        response.context_menu(|ui| {
            for (glyph, text, tool) in TOOLS.into_iter().take(tools_for(operation)) {
                if item_icon(ui, glyph, text, "") {
                    let request = state.request(index);
                    action = request.map(|request| Action::Open(tool, vec![request]));
                }
            }
        });
    });
    if let Some(at) = toggled {
        if !state.ticked.remove(&at) {
            state.ticked.insert(at);
        }
    }
    state.selected = selected.or(state.selected);
    action
}

const TOOLS: [(&str, &str, Tool); 3] = [
    (icon::REPEAT, "Send to Repeater", Tool::Repeater),
    (icon::CROSSHAIR, "Send to Intruder", Tool::Intruder),
    (icon::USERS, "Test who can see it", Tool::Access),
];

const SOCKET: &str = "WebSocket";

/// Only Repeater has WebSockets.
fn tools_for(operation: &Operation) -> usize {
    match needs(operation) {
        SOCKET => 1,
        _ => TOOLS.len(),
    }
}

fn needs(operation: &Operation) -> &str {
    match &operation.call {
        Some(call) if call.kind == Kind::Subscription => SOCKET,
        _ => &operation.login,
    }
}

fn details(ui: &mut Ui, rect: Rect, state: &ApisState) -> Option<Action> {
    let p = pal();
    let operation = state
        .selected
        .and_then(|at| state.api()?.operations.get(at).map(|own| (at, own)));
    let Some((at, operation)) = operation else {
        let hint = "Click a request to see it as it would be sent.";
        empty(ui, rect, icon::CURSOR_CLICK, "Nothing selected", hint);
        return None;
    };
    let mut action = None;
    let is_socket = needs(operation) == SOCKET;
    let request = state.request(at);
    let left = rect.left() + 18.0;
    let width = rect.width() - 36.0;
    let mut y = rect.top() + 14.0;
    let place = Rect::from_min_size(pos2(left, y), vec2(width, 21.0));
    let title = match operation.summary.as_str() {
        "" => operation.name(),
        summary => summary,
    };
    cell(
        ui,
        place,
        Align::Min,
        &own(title),
        font(W::Semi, 15.0),
        p.t0,
    );
    y += 26.0;
    let seen = match state.seen.0.get(at).copied().unwrap_or(0) {
        0 => "Not seen in the captured traffic".to_string(),
        1 => "Seen once in the captured traffic".to_string(),
        count => format!("Seen {} times in the captured traffic", thousands(count)),
    };
    let needs = match operation.login.as_str() {
        _ if is_socket => {
            ". It goes over a WebSocket. If a page has one, Repeater connects in the same way"
                .to_string()
        }
        "" => String::new(),
        login => format!(". It needs a login: {login}. A session can put it in"),
    };
    let note = format!("{}.", t(&format!("{seen}{needs}")));
    y += paragraph(ui, pos2(left, y), width, &note, 12.5, p.t2) + 11.0;
    let bar = Rect::from_min_size(pos2(left, y), vec2(width, 26.0));
    flow(ui, bar, 7.0, |ui| {
        for ((glyph, hint, tool), title) in TOOLS
            .into_iter()
            .zip(["Repeater", "Intruder", "Access test"])
            .take(tools_for(operation))
        {
            let button = btn(title).icon(glyph).small().enabled(request.is_some());
            if ui.add(button).hint(hint).clicked() {
                action = request
                    .clone()
                    .map(|request| Action::Open(tool, vec![request]));
            }
        }
    });
    let rest = header(
        ui,
        rect.with_min_y(bar.bottom() + 14.0),
        if is_socket { "Message" } else { "Request" },
        Tone::Request,
        |_| {},
    );
    match &request {
        Some(request) if is_socket => {
            let message = socket::ask(request.body(), false);
            let text = socket::readable(&message).unwrap_or(message);
            let notes = Notes::default();
            code_view(ui, rest, "described", &text, Language::GraphQl, &notes);
        }
        Some(request) => {
            let text = super::grpc::comparable(ui, &request.draft);
            super::traffic::message(ui, rest, "described", &text);
        }
        None => {
            let hint =
                "The description does not say where the API is. Write its address above the list.";
            empty(ui, rest, icon::GLOBE, "No server", hint);
        }
    }
    action
}
