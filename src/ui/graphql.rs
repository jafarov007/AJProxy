//! Requests in GraphQL with the query and its variables as people write them.

use egui::{pos2, util::hash, vec2, Align, Rect, Ui};
use std::sync::Arc;

use super::kit::*;
use super::syntax::Language;
use crate::codec::json;
use crate::graphql::{self, document, Change, Part};
use crate::models::MessageView;
use crate::net::Draft;

/// What is written in the two fields. The request always has the same, unless
/// the variables are no JSON at the moment.
#[derive(Clone, Default)]
struct Fields {
    /// The text of the request that this belongs to.
    made_from: u64,
    at: usize,
    parts: Arc<Vec<Part>>,
    query: String,
    variables: String,
    is_broken: bool,
}

impl Fields {
    fn new(text: &str, at: usize) -> Self {
        let parts = Arc::new(graphql::read_draft(text));
        let at = at.min(parts.len().saturating_sub(1));
        let part = parts.get(at);
        let variables = part.and_then(|part| part.variables.as_deref());
        let variables = variables.unwrap_or_default();
        Self {
            made_from: hash(text),
            at,
            query: part.and_then(|part| part.query.clone()).unwrap_or_default(),
            variables: json::indent(variables).unwrap_or_else(|| variables.to_string()),
            parts: parts.clone(),
            is_broken: false,
        }
    }

    /// Puts what was written into the request.
    fn apply(&mut self, draft: &mut Draft, query: bool, variables: bool) {
        let written = match self.variables.trim() {
            "" => Some("{}".to_string()),
            text => json::compact(text),
        };
        self.is_broken = written.is_none();
        let change = Change {
            query: query.then_some(self.query.as_str()),
            variables: written.as_deref().filter(|_| variables),
        };
        if let Some(text) = graphql::change(&draft.text, self.at, &change) {
            draft.text = text;
            self.parts = Arc::new(graphql::read_draft(&draft.text));
            self.made_from = hash(&draft.text);
        }
    }
}

/// Whether a message asks in GraphQL. A query that is being written counts,
/// too, so that the fields do not go away.
fn is_graphql(ui: &Ui, view: MessageView, text: &str) -> bool {
    let key = ui.id().with("is_graphql");
    let made_from = hash((view == MessageView::GraphQl, text));
    let known: Option<(u64, bool)> = ui.data(|d| d.get_temp(key));
    if let Some((_, known)) = known.filter(|known| known.0 == made_from) {
        return known;
    }
    let (head, body) = crate::net::message::split_text(text);
    let is_one = match view {
        MessageView::GraphQl => !graphql::read_draft(text).is_empty(),
        _ => !graphql::read(head, body.as_bytes()).is_empty(),
    };
    ui.data_mut(|d| d.insert_temp(key, (made_from, is_one)));
    is_one
}

/// How to show a message that can be edited.
pub fn view_switch(ui: &mut Ui, view: &mut MessageView, draft: &Draft) {
    let mut options = vec![(MessageView::Text, "Text"), (MessageView::Hex, "Hex")];
    let mut shown = *view;
    if is_graphql(ui, *view, &draft.text) {
        options.insert(1, (MessageView::GraphQl, "GraphQL"));
    } else if shown == MessageView::GraphQl {
        // The choice stays for the next message.
        shown = MessageView::Text;
    }
    if seg(ui, &mut shown, &options, true) {
        *view = shown;
    }
}

/// Edits the query and the variables. Returns `false` without doing anything
/// if this is no such request.
pub fn edit(ui: &mut Ui, rect: Rect, id: &str, draft: &mut Draft) -> bool {
    let key = ui.id().with((id, "graphql"));
    let fields: Option<Fields> = ui.data_mut(|d| d.remove_temp(key));
    let mut fields = match fields {
        Some(fields) if fields.made_from == hash(&draft.text) => fields,
        Some(old) => Fields::new(&draft.text, old.at),
        None => Fields::new(&draft.text, 0),
    };
    let Some(part) = fields.parts.get(fields.at).cloned() else {
        return false;
    };
    let mut rest = rect;
    let bar = Rect::from_min_size(rect.min, vec2(rect.width(), 34.0));
    rest.min.y = bar.bottom();
    let mut chosen = None;
    let mut indented = None;
    let mut end = bar.right();
    flow_right(ui, bar.with_max_x(bar.right() - 10.0), 8.0, |ui| {
        let spread = document::indent(&fields.query);
        if spread.is_some() {
            let button = btn("Indent").icon(icon::BRACKETS_CURLY).small();
            if ui
                .add(button)
                .on_hover_text("Spread the query over several lines")
                .clicked()
            {
                indented = spread;
            }
        }
        if part.query.is_some() && part.operation.kind.is_none() {
            let hint = "It is sent as it is, but the server will not understand it";
            label(ui, "Not complete", W::Semi, 12.5, status_text(400)).on_hover_text(hint);
        }
        end = ui.min_rect().left();
    });
    let left = Rect::from_min_max(bar.min + vec2(18.0, 0.0), pos2(end - 10.0, bar.bottom()));
    flow(ui, left, 8.0, |ui| {
        let title = part.operation.label();
        let count = fields.parts.len();
        if count == 1 {
            let title = if part.operation.kind.is_none() && part.query.is_some() {
                "query"
            } else {
                &title
            };
            let space = ui.available_width();
            let text = layout_cut(ui, title, font(W::Mono, 12.5), pal().t2, space);
            galley_label(ui, text);
            return;
        }
        let title = format!("{} of {count}", fields.at + 1);
        menu(ui, "operation", btn(title).caret().small(), |ui| {
            for (i, part) in fields.parts.iter().enumerate() {
                if item(ui, &part.operation.label(), i == fields.at) {
                    chosen = Some(i);
                }
            }
        })
        .on_hover_text("This request asks for several things at once");
        let space = ui.available_width();
        let text = part.operation.label();
        let text = layout_cut(ui, &text, font(W::Mono, 12.5), pal().t2, space);
        galley_label(ui, text);
    });

    let mut has_new_query = false;
    let mut has_new_variables = false;
    let mut top = rest;
    if part.takes_variables {
        let [above, below] = draggable(ui, "graphql", rest, true, 0.62, 80.0);
        top = above;
        hline(ui, below.x_range(), below.top());
        let field = header(ui, below, "Variables", Tone::Plain, |ui| {
            if fields.is_broken {
                let hint = "The request keeps the last ones that were right. To send something else, write it under Text.";
                label(
                    ui,
                    "Not JSON, so not taken over",
                    W::Semi,
                    12.5,
                    status_text(500),
                )
                .on_hover_text(hint);
            }
        });
        let id = format!("{id}_variables");
        let notes = Notes::default();
        let output = code_edit(
            ui,
            field,
            &id,
            &mut fields.variables,
            Language::Body,
            &notes,
        );
        has_new_variables = output.response.changed();
    }
    if part.query.is_some() {
        let id = format!("{id}_query");
        let notes = Notes::default();
        let output = code_edit(ui, top, &id, &mut fields.query, Language::GraphQl, &notes);
        has_new_query = output.response.changed();
    } else {
        let hint = "The client only sent the hash of a query that the server knows. The variables can still be changed.";
        empty(ui, top, icon::FINGERPRINT, "The query was not sent", hint);
    }
    if let Some(query) = indented {
        fields.query = query;
        has_new_query = true;
    }
    if has_new_query || has_new_variables {
        fields.apply(draft, has_new_query, has_new_variables);
    }
    if let Some(at) = chosen {
        fields = Fields::new(&draft.text, at);
    }
    ui.data_mut(|d| d.insert_temp(key, fields));
    true
}

/// The path of a request, followed by what it asks for in GraphQL.
pub fn path_cell(
    ui: &Ui,
    place: Rect,
    path: &str,
    operations: &[graphql::Operation],
    color: egui::Color32,
) {
    let mono = font(W::Mono, 12.5);
    let Some(summary) = graphql::summary(operations) else {
        cell(ui, place, Align::Min, path, mono, color);
        return;
    };
    // The query of the address only says the same once more.
    let path = path.split('?').next().unwrap_or_default();
    let space = place.with_max_x(place.left() + place.width() * 0.5);
    let end = cell(ui, space, Align::Min, path, mono, color).right();
    let rest = place.with_min_x(end + 10.0);
    cell(
        ui,
        rest,
        Align::Min,
        &summary,
        font(W::Regular, 12.5),
        pal().t0,
    );
}
