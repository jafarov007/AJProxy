//! Requests of gRPC with their messages as people can read and change them.

use egui::{pos2, util::hash, vec2, Align, Color32, Rect, Ui};
use std::sync::Arc;

use super::graphql;
use super::kit::*;
use super::syntax::Language;
use crate::grpc::{self, text, Editable};
use crate::models::{HttpEntry, MessageView};
use crate::net::message::split_text;
use crate::net::Draft;

/// What a message belongs to.
#[derive(Clone, Copy)]
pub enum Side<'a> {
    Request,
    /// The answer to a request with this path.
    Answer(&'a str),
}

impl Side<'_> {
    fn path(self, head: &str) -> String {
        match self {
            Self::Request => head.split_whitespace().nth(1).unwrap_or("/").to_string(),
            Self::Answer(path) => path.to_string(),
        }
    }

    fn is_request(self) -> bool {
        matches!(self, Self::Request)
    }
}

/// How to show a message that can be edited.
pub fn view_switch(ui: &mut Ui, view: &mut MessageView, draft: &Draft) {
    if !can_edit(draft) {
        return graphql::view_switch(ui, view, &draft.text, graphql::Source::Request);
    }
    let options = [
        (MessageView::Text, "Text"),
        (MessageView::Grpc, "gRPC"),
        (MessageView::Hex, "Hex"),
    ];
    let mut shown = match *view {
        MessageView::GraphQl => MessageView::Text,
        view => view,
    };
    if seg(ui, &mut shown, &options, true) {
        *view = shown;
    }
}

/// Whether there are messages in it.
pub fn can_edit(draft: &Draft) -> bool {
    let (head, body) = split_text(&draft.text);
    let is_empty = draft
        .binary_body
        .as_ref()
        .map_or(body.is_empty(), Vec::is_empty);
    !is_empty && grpc::is_one(head)
}

/// What is written in the field. The request always has the same, unless there
/// is a mistake in it.
#[derive(Clone, Default)]
struct Fields {
    /// The message and the schemas that this belongs to.
    made_from: u64,
    at: usize,
    all: Arc<Editable>,
    text: String,
    error: Option<String>,
    /// Where the cursor is, counted from 1.
    line: usize,
}

fn mark_of(draft: &Draft) -> u64 {
    hash((&draft.text, &draft.binary_body, grpc::version()))
}

impl Fields {
    fn new(draft: &Draft, side: Side<'_>, at: usize) -> Option<Self> {
        let request = draft.to_request();
        let path = side.path(&request.head);
        let is_request = side.is_request();
        let all = grpc::editable(&path, is_request, &request.head, &request.body)?;
        let at = at.min(all.messages.len().checked_sub(1)?);
        Some(Self {
            made_from: mark_of(draft),
            at,
            text: all.messages[at].clone().unwrap_or_default(),
            all: Arc::new(all),
            error: None,
            line: 1,
        })
    }

    /// Puts what was written into the message.
    fn apply(&mut self, draft: &mut Draft, side: Side<'_>) {
        let request = draft.to_request();
        let path = side.path(&request.head);
        match grpc::change(&path, side.is_request(), &request, self.at, &self.text) {
            Ok(body) => {
                let head = split_text(&draft.text).0.to_string();
                *draft = Draft::new(&head, &body);
                self.made_from = mark_of(draft);
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }
}

/// Edits the messages one by one. Returns `false` without doing anything if
/// there are none.
pub fn edit(ui: &mut Ui, rect: Rect, id: &str, draft: &mut Draft, side: Side<'_>) -> bool {
    if !can_edit(draft) {
        return false;
    }
    let key = ui.id().with((id, "grpc"));
    let fields: Option<Fields> = ui.data_mut(|d| d.remove_temp(key));
    let fields = match fields {
        Some(fields) if fields.made_from == mark_of(draft) => Some(fields),
        old => Fields::new(draft, side, old.map_or(0, |old| old.at)),
    };
    let Some(mut fields) = fields else {
        return false;
    };

    let (bar, rest) = rect.split_top_bottom_at_y(rect.top() + 34.0);
    let mut chosen = None;
    let mut read_as = None;
    let mut end = bar.right();
    flow_right(ui, bar.with_max_x(bar.right() - 10.0), 8.0, |ui| {
        if let Some(error) = &fields.error {
            let space = bar.width() * 0.62;
            let text = format!("Not taken over. {error}");
            let text = layout_cut(ui, &text, font(W::Semi, 12.5), status_text(500), space);
            let hint = format!("{error}. The request keeps the last message that was right.");
            galley_label(ui, text).on_hover_text(hint);
        } else if let Some(ways) = text::other_ways(&fields.text, fields.line) {
            let title = format!("Field {}", ways.number);
            menu(ui, "read_as", btn(title).caret().small(), |ui| {
                for (way, text) in &ways.ways {
                    if item(ui, way.title(), *text == fields.text) {
                        read_as = Some(text.clone());
                    }
                }
            })
            .on_hover_text(
                "Without a schema, nobody knows what a field means. Read it in another way",
            );
        }
        end = ui.min_rect().left();
    });
    let left = Rect::from_min_max(bar.min + vec2(18.0, 0.0), pos2(end - 10.0, bar.bottom()));
    flow(ui, left, 8.0, |ui| {
        let count = fields.all.messages.len();
        if count > 1 {
            let title = format!("{} of {count}", fields.at + 1);
            menu(ui, "message", btn(title).caret().small(), |ui| {
                for at in 0..count {
                    if item(ui, &format!("Message {}", at + 1), at == fields.at) {
                        chosen = Some(at);
                    }
                }
            })
            .on_hover_text("Several messages are sent one after the other");
        }
        let (title, family) = match &fields.all.name {
            Some(name) => (name.as_str(), W::Mono),
            None => ("No schema for this", W::Regular),
        };
        let space = ui.available_width();
        let text = layout_cut(ui, title, font(family, 12.5), pal().t2, space);
        let label = galley_label(ui, text);
        if fields.all.name.is_none() {
            let hint = "Fields have only their numbers. Open the .proto files in the target map, or ask the server with Get schema in Repeater.";
            label.on_hover_text(hint);
        }
    });

    if let Some(Err(problem)) = fields.all.messages.get(fields.at) {
        let hint = format!("This message cannot be shown, because {problem}. Hex always works.");
        empty(ui, rest, icon::FILE, "Only bytes", &hint);
    } else {
        let id = format!("{id}_message");
        let notes = Notes::default();
        let output = code_edit(ui, rest, &id, &mut fields.text, Language::Proto, &notes);
        if let Some(cursor) = output.cursor_range {
            let before = fields.text.chars().take(cursor.primary.ccursor.index);
            fields.line = 1 + before.filter(|c| *c == '\n').count();
        }
        if output.response.changed() {
            fields.apply(draft, side);
        }
    }
    if let Some(text) = read_as {
        fields.text = text;
        fields.apply(draft, side);
    }
    if let Some(new) = chosen.and_then(|at| Fields::new(draft, side, at)) {
        fields = new;
    }
    ui.data_mut(|d| d.insert_temp(key, fields));
    true
}

/// The text of a request with its messages, to compare it with others.
pub fn comparable(ui: &Ui, draft: &Draft) -> Arc<str> {
    #[derive(Default)]
    struct Reader;
    impl egui::util::cache::ComputerMut<(&Draft, u64), Arc<str>> for Reader {
        fn compute(&mut self, (draft, _): (&Draft, u64)) -> Arc<str> {
            let own = draft.to_request();
            let messages = grpc::readable(own.target(), true, &own.head, &own.body);
            match (messages, &draft.binary_body) {
                (Some(text), _) => format!("{}\r\n\r\n{text}", own.head).into(),
                (None, _) => draft.text.as_str().into(),
            }
        }
    }
    type Cache = egui::util::cache::FrameCache<Arc<str>, Reader>;
    if !can_edit(draft) {
        return draft.text.as_str().into();
    }
    ui.memory_mut(|m| m.caches.cache::<Cache>().get((draft, grpc::version())))
}

/// The path of a request, followed by what it asks for in GraphQL or by the
/// error of gRPC, which has nothing to do with the status of HTTP.
pub fn path_cell(ui: &Ui, place: Rect, entry: &HttpEntry, color: Color32) {
    let status = grpc::status(&entry.response_headers, &entry.response_body);
    let Some(status) = status.filter(|status| !status.is_ok()) else {
        return graphql::path_cell(ui, place, &entry.path, entry.operations(), color);
    };
    let name = font(W::Semi, 12.0);
    let text = layout_cut(
        ui,
        &status.name(),
        name.clone(),
        pal().t0,
        place.width() * 0.6,
    );
    let space = place.with_max_x(place.right() - text.size().x - 10.0);
    let end = cell(
        ui,
        space,
        Align::Min,
        &entry.path,
        font(W::Mono, 12.5),
        color,
    )
    .right();
    let rest = place.with_min_x(end + 10.0);
    let color = status_text(status.like_http());
    cell(ui, rest, Align::Min, &status.name(), name, color);
}
