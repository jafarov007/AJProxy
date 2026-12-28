//! Keeps requests logged in.
//!
//! A session has the requests that log in, takes values out of their answers
//! and puts these into other requests. The page says which sessions there
//! are, and everything that sends requests asks here which one to use.

mod cookies;
mod linking;
mod live;
mod plan;
mod values;

pub use cookies::Cookies;
pub use linking::{value_in, Linked, StepId};
pub use live::{has_ended, Live, Note, Run, Shown};
pub use plan::{Origin, Session, Step};
pub use values::{names_in, Put, Spot};

use std::io;
use std::sync::{Arc, Mutex, PoisonError};

use crate::models::Target;
use crate::net::message::Request;
use crate::net::{Client, Response};

static SESSIONS: Mutex<Vec<Arc<Live>>> = Mutex::new(Vec::new());

/// Says which sessions there are now. Those that stay keep their login.
pub fn choose(sessions: &[Session]) {
    let mut all = SESSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    all.retain(|live| sessions.iter().any(|session| session.id == live.id));
    let chosen =
        sessions.iter().map(
            |session| match all.iter().find(|live| live.id == session.id) {
                Some(live) => {
                    live.change(session);
                    live.clone()
                }
                None => Arc::new(Live::new(session.clone())),
            },
        );
    *all = chosen.collect();
}

/// Ends all of them, for another project.
pub fn clear() {
    SESSIONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

pub fn find(id: u32) -> Option<Arc<Live>> {
    let all = SESSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    all.iter().find(|live| live.id == id).cloned()
}

/// The first session for this kind of request.
pub fn for_request(origin: Origin, target: &Target) -> Option<Arc<Live>> {
    let all = SESSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = all.iter();
    all.find(|live| live.session().fits(origin, target))
        .cloned()
}

/// Sends a request, with a session if there is one for it.
pub fn send(
    session: Option<&Live>,
    origin: Origin,
    client: &Client,
    target: &Target,
    request: &Request,
) -> (io::Result<Response>, Note) {
    let Some(session) = session else {
        return (client.send(target, request), Note::default());
    };
    let send = |request: &Request| client.send(target, request);
    let (result, _, note) = session.send(origin, target, request, send, has_ended);
    (result, note)
}
