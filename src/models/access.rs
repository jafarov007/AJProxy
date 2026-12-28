//! The page that tests who may see what.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use super::{origin_form, HttpEntry, Scope, SessionsState, Target};
use crate::access::{Case, Person, Plan, Row, Run};
use crate::graphql::places;
use crate::net::Draft;
use crate::session::{self, Live};

/// Sessions by id, or nobody.
pub type Who = Option<u32>;

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AccessState {
    pub cases: Vec<Case>,
    /// Whose requests these are.
    pub owner: u32,
    pub left_out: BTreeSet<Who>,
    #[serde(skip)]
    pub run: Option<Run>,
    #[serde(skip)]
    pub rows: HashMap<u32, Row>,
    /// Who took part in the last run, the owner first.
    #[serde(skip)]
    pub people: Vec<Who>,
    #[serde(skip)]
    pub names: Vec<String>,
    /// A request, and whose answer to show.
    #[serde(skip)]
    pub chosen: Option<(u32, usize)>,
    #[serde(skip)]
    pub only_open: bool,
}

impl AccessState {
    /// Returns whether it was not there yet.
    pub fn add(&mut self, target: Target, draft: Draft, answer: Option<String>) -> bool {
        let is_known = |case: &Case| case.target == target && case.draft == draft;
        if self.cases.iter().any(is_known) {
            return false;
        }
        let id = self.cases.iter().map(|case| case.id).max().unwrap_or(0) + 1;
        self.cases.push(Case::new(id, target, draft, answer));
        true
    }

    /// Adds the newest good request for every method and path. Returns how
    /// many are new.
    pub fn add_from_history(
        &mut self,
        entries: &[Arc<HttpEntry>],
        sessions: &SessionsState,
        scope: &Scope,
    ) -> usize {
        const FILES: [&str; 5] = ["image/", "font/", "video/", "css", "javascript"];

        let owner = sessions.list.iter().find(|s| s.id == self.owner);
        let mut seen: HashSet<_> = self
            .cases
            .iter()
            .map(|case| {
                let places = places(case.path(), case.operations());
                (case.method().to_string(), case.target.url(), places)
            })
            .collect();
        let mut new = vec![];
        for entry in entries.iter().rev() {
            let Some(target) = Target::from_url(&entry.url) else {
                continue;
            };
            let is_good = (200..400).contains(&entry.status_code);
            let is_file = FILES.iter().any(|kind| entry.content_type.contains(kind));
            let is_wanted =
                owner.is_some_and(|owner| owner.fits_host(&target)) && scope.allows(&target);
            if !is_good || is_file || !is_wanted {
                continue;
            }
            let places = places(&entry.path, entry.operations());
            let key = (entry.method.clone(), target.url(), places);
            if seen.insert(key) {
                new.push((target, entry));
            }
        }
        let mut count = 0;
        for (target, entry) in new.into_iter().rev() {
            let draft = Draft::new(&origin_form(&entry.request_head()), &entry.request_body);
            count += usize::from(self.add(target, draft, Some(entry.raw_response())));
        }
        count
    }

    /// Everybody who takes part now, the owner first.
    pub fn everybody(&self, sessions: &SessionsState) -> Vec<Who> {
        let others = sessions.list.iter().map(|session| Some(session.id));
        let others = others.chain([None]);
        let others = others.filter(|who| *who != Some(self.owner) && !self.left_out.contains(who));
        std::iter::once(Some(self.owner)).chain(others).collect()
    }

    pub fn start(
        &mut self,
        sessions: &SessionsState,
        scope: &Scope,
        wake: impl Fn() + Clone + Send + 'static,
    ) {
        let people = self.everybody(sessions);
        let cases: Vec<Case> = self
            .cases
            .iter()
            .filter(|case| case.is_on)
            .cloned()
            .collect();
        if people.len() < 2 || cases.is_empty() {
            return;
        }
        let name = |who: &Who| {
            let session = sessions.list.iter().find(|s| Some(s.id) == *who);
            session.map_or("No session".to_string(), |s| s.name.clone())
        };
        self.names = people.iter().map(name).collect();
        self.rows.clear();
        let person = |who: &Who| {
            let session = sessions.list.iter().find(|s| Some(s.id) == *who);
            match session {
                Some(session) => Person::Session(
                    session::find(session.id)
                        .unwrap_or_else(|| Arc::new(Live::new(session.clone()))),
                ),
                None => Person::Nobody,
            }
        };
        let plan = Plan {
            cases,
            people: people.iter().map(person).collect(),
            scope: scope.clone(),
        };
        self.people = people;
        self.run = Some(Run::start(plan, wake));
    }

    /// Takes over what has come in. Returns the new ones.
    pub fn receive(&mut self) -> Vec<u32> {
        let Some((rows, more)) = self.run.as_ref().map(Run::poll) else {
            return vec![];
        };
        if !more {
            self.run = None;
        }
        let ids = rows.iter().map(|row| row.case).collect();
        self.rows
            .extend(rows.into_iter().map(|row| (row.case, row)));
        ids
    }

    /// Requests that give others what only the owner should get.
    pub fn count_open(&self) -> usize {
        let is_open = |row: &&Row| row.is_open(&self.people);
        self.rows.values().filter(is_open).count()
    }
}
