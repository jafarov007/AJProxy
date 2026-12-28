//! What a session consists of, as it is saved with the project.

use super::values::Put;
use crate::extract::Rule;
use crate::models::Target;
use crate::net::message::{header, remove_header, status_of};
use crate::net::{hosts, Draft};

/// Which part of AJProxy sends a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Repeater,
    Intruder,
    Proxy,
    /// The test of who may see what, which chooses its sessions itself.
    Access,
}

impl Origin {
    /// Whether people write `{{name}}` there. Pages may contain such text
    /// themselves.
    pub fn writes_values(self) -> bool {
        matches!(self, Self::Repeater | Self::Intruder)
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Session {
    /// Stays the same when the name changes. Different in each project.
    pub id: u32,
    pub name: String,
    pub is_on: bool,
    /// Which servers get the values, as patterns.
    pub hosts: String,
    pub in_repeater: bool,
    pub in_intruder: bool,
    pub in_proxy: bool,
    /// Sent one after the other to log in.
    pub steps: Vec<Step>,
    /// Sent before every request that needs one of their values.
    pub fresh: Vec<Step>,
    pub keeps_cookies: bool,
    pub puts: Vec<Put>,
    pub ended: Ended,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            id: 1,
            name: "Session 1".into(),
            is_on: true,
            hosts: String::new(),
            in_repeater: true,
            in_intruder: true,
            in_proxy: false,
            steps: vec![],
            fresh: vec![],
            keeps_cookies: true,
            puts: vec![],
            ended: Ended::default(),
        }
    }
}

impl Session {
    pub fn fits(&self, origin: Origin, target: &Target) -> bool {
        let is_chosen = match origin {
            Origin::Repeater => self.in_repeater,
            Origin::Intruder => self.in_intruder,
            Origin::Proxy => self.in_proxy,
            Origin::Access => true,
        };
        self.is_on && is_chosen && self.fits_host(target)
    }

    pub fn fits_host(&self, target: &Target) -> bool {
        let host = format!("{}:{}", target.host, target.port);
        self.hosts
            .split([',', ' ', '\n'])
            .any(|pattern| hosts::matches(pattern, &host))
    }
}

/// A request whose answer is needed.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Step {
    pub target: Target,
    pub draft: Draft,
    /// The values to take out of the answer.
    pub rules: Vec<Rule>,
    /// The recorded answer, to see where the values are before anything was
    /// sent.
    pub answer: Option<String>,
}

impl Step {
    /// Cookies of the traffic it comes from would mix two sessions.
    pub fn new(target: Target, draft: Draft, answer: Option<String>) -> Self {
        const LONGEST: usize = 256 * 1024;

        let mut request = draft.to_request();
        remove_header(&mut request.head, "Cookie");
        Self {
            target,
            draft: Draft::new(&request.head, &request.body),
            rules: vec![],
            answer: answer.filter(|text| text.len() <= LONGEST),
        }
    }
}

/// How to notice that a session is over. Empty fields are not looked at.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Ended {
    /// Such as `401, 419`.
    pub statuses: String,
    /// A part of the address that the answer leads to, such as `/login`.
    pub location: String,
    pub text: String,
}

impl Default for Ended {
    fn default() -> Self {
        Self {
            statuses: "401".into(),
            location: String::new(),
            text: String::new(),
        }
    }
}

impl Ended {
    pub fn statuses(&self) -> impl Iterator<Item = Option<u16>> + '_ {
        self.statuses
            .split([',', ' '])
            .filter(|part| !part.is_empty())
            .map(|part| part.parse().ok().filter(|code| (100..600).contains(code)))
    }

    /// Without the body, which may still be on its way.
    pub fn fits_head(&self, head: &str) -> bool {
        let status = status_of(head);
        let location = self.location.trim();
        let leads_there = (300..400).contains(&status)
            && !location.is_empty()
            && header(head, "location").is_some_and(|address| address.contains(location));
        leads_there || self.statuses().flatten().any(|code| code == status)
    }

    pub fn needs_body(&self) -> bool {
        !self.text.trim().is_empty()
    }

    pub fn fits_body(&self, body: &str) -> bool {
        self.needs_body() && body.contains(self.text.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_only_go_to_their_hosts_and_tools() {
        let mut session = Session {
            hosts: "a.test, *.b.test:8443".into(),
            ..Default::default()
        };
        let target = |url: &str| Target::from_url(url).unwrap();
        assert!(session.fits(Origin::Repeater, &target("https://a.test")));
        assert!(session.fits(Origin::Intruder, &target("https://x.b.test:8443")));
        assert!(!session.fits(Origin::Intruder, &target("https://x.b.test")));
        assert!(!session.fits(Origin::Repeater, &target("https://nota.test")));
        assert!(!session.fits(Origin::Proxy, &target("https://a.test")));
        session.is_on = false;
        assert!(!session.fits(Origin::Repeater, &target("https://a.test")));
        assert!(!Session::default().fits_host(&target("https://a.test")));
    }

    #[test]
    fn the_end_of_a_session_is_noticed() {
        let ended = Ended {
            statuses: "401, x 419".into(),
            location: "/login".into(),
            text: "Please sign in".into(),
        };
        assert!(ended.fits_head("HTTP/1.1 401 Unauthorized"));
        assert!(ended.fits_head("HTTP/2 419"));
        assert!(ended.fits_head("HTTP/2 302\r\nlocation: https://a.test/login?next=/"));
        assert!(!ended.fits_head("HTTP/2 302\r\nlocation: /home"));
        assert!(!ended.fits_head("HTTP/2 200\r\nlocation: /login"));
        assert!(ended.fits_body("<p>Please sign in</p>"));
        let nothing = Ended {
            statuses: String::new(),
            ..Default::default()
        };
        assert!(!nothing.fits_head("HTTP/1.1 401 X") && !nothing.fits_body("anything"));
    }

    #[test]
    fn steps_leave_old_cookies_behind() {
        let draft = Draft::new("GET / HTTP/1.1\r\nCookie: old=1\r\nA: b", b"x");
        let step = Step::new(Target::default(), draft, None);
        assert_eq!(step.draft.text, "GET / HTTP/1.1\r\nA: b\r\n\r\nx");
    }
}
