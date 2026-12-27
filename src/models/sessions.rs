//! The page with the sessions of a project.

use crate::session::{Linked, Session, Step, StepId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionsPart {
    #[default]
    Logins,
    Access,
}

#[derive(Default)]
pub struct SessionsState {
    pub part: SessionsPart,
    pub list: Vec<Session>,
    pub active: usize,
    pub chosen: Option<StepId>,
    pub view: super::MessageView,
    /// The address of a step while somebody writes it.
    pub address: Option<(StepId, String)>,
}

impl SessionsState {
    pub fn new(list: Vec<Session>) -> Self {
        Self {
            list,
            ..Default::default()
        }
    }

    pub fn add_session(&mut self) -> &mut Session {
        let id = self.list.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        let is_free = |name: &String| self.list.iter().all(|s| s.name != *name);
        let mut names = (1..).map(|number| format!("Session {number}"));
        let name = names.find(is_free).unwrap();
        self.list.push(Session {
            id,
            name,
            ..Default::default()
        });
        self.active = self.list.len() - 1;
        self.chosen = None;
        &mut self.list[self.active]
    }

    /// Adds a request to the session on the page, or to a new one.
    pub fn add_step(&mut self, step: Step) {
        if self.list.is_empty() {
            self.add_session();
        }
        self.part = SessionsPart::Logins;
        self.active = self.active.min(self.list.len() - 1);
        let session = &mut self.list[self.active];
        if !session.fits_host(&step.target) && !step.target.host.is_empty() {
            let host = &step.target.host;
            session.hosts = match session.hosts.trim() {
                "" => host.clone(),
                hosts => format!("{hosts}, {host}"),
            };
        }
        session.steps.push(step);
        self.chosen = Some(StepId {
            is_fresh: false,
            index: session.steps.len() - 1,
        });
    }
}

impl Linked {
    /// Says what happened with the value of this name.
    pub fn tell(&self, name: &str) -> String {
        match self {
            Self::Nowhere => format!("Requests can use it as {{{{{name}}}}}"),
            Self::Steps(1) => format!("{name} is used in a later step now"),
            Self::Steps(count) => format!("{name} is used in {count} later steps now"),
            Self::Put(put) => format!("Requests get {name} in “{}” now", put.name),
        }
    }
}
