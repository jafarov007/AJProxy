//! Which hosts may be tested.

use std::collections::BTreeSet;

use super::Target;
use crate::net::hosts;

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Scope {
    /// Whether only hosts that somebody has allowed are in scope. Otherwise
    /// all are that nobody has taken out.
    pub only_allowed: bool,
    /// Allowed hosts such as `*.example.com`, with commas between them.
    pub allowed_hosts: String,
    /// Origins that were ticked.
    pub allowed_origins: BTreeSet<String>,
    /// Origins that were unticked. These are never in scope.
    pub out_of_scope: BTreeSet<String>,
}

/// The origin, however somebody has typed it.
fn name(target: &Target) -> String {
    let clean = Target {
        host: target.host.trim().trim_end_matches('.').to_lowercase(),
        port: target.port.trim().to_string(),
        is_tls: target.is_tls,
    };
    clean.url()
}

impl Scope {
    pub fn allows(&self, target: &Target) -> bool {
        let origin = name(target);
        !self.out_of_scope.contains(&origin)
            && (!self.only_allowed
                || self.allowed_origins.contains(&origin)
                || self.has_rule_for(target))
    }

    fn has_rule_for(&self, target: &Target) -> bool {
        let host = target.host_and_port();
        let mut rules = self.allowed_hosts.split([',', ' ']);
        rules.any(|rule| hosts::matches(rule, &host))
    }

    /// Whether every host is in scope.
    pub fn is_everything(&self) -> bool {
        !self.only_allowed && self.out_of_scope.is_empty()
    }

    /// Whether nothing is, as nobody has said yet what may be tested.
    pub fn is_nothing(&self) -> bool {
        self.only_allowed
            && self.allowed_origins.is_empty()
            && self.allowed_hosts.trim_matches([',', ' ']).is_empty()
    }

    /// Takes a host in or out.
    pub fn set(&mut self, target: &Target, is_in: bool) {
        let origin = name(target);
        if is_in {
            self.out_of_scope.remove(&origin);
            if !self.allows(target) {
                self.allowed_origins.insert(origin);
            }
        } else {
            self.allowed_origins.remove(&origin);
            if self.allows(target) {
                self.out_of_scope.insert(origin);
            }
        }
    }

    /// Why nothing may be sent there, if that is so.
    pub fn refusal(&self, target: &Target) -> Option<String> {
        let is_out = !self.allows(target);
        is_out.then(|| {
            let origin = target.url();
            format!("{origin} is out of scope. You can change that in the target map")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(url: &str) -> Target {
        Target::from_url(url).unwrap()
    }

    #[test]
    fn everything_is_in_scope_but_what_was_taken_out() {
        let mut scope = Scope::default();
        assert!(scope.is_everything() && scope.allows(&at("https://a.test")));
        scope.set(&at("https://a.test"), false);
        assert!(!scope.is_everything() && !scope.allows(&at("https://a.test")));
        // However it is written.
        let mut typed = at("https://a.test");
        for host in ["A.Test", " a.test ", "a.test."] {
            typed.host = host.into();
            assert!(!scope.allows(&typed), "{host}");
        }
        assert!(scope.allows(&at("https://b.test")) && scope.allows(&at("https://a.test:8443")));
        scope.set(&at("https://a.test"), true);
        assert_eq!(scope, Scope::default());
    }

    #[test]
    fn only_what_was_allowed_is_in_scope() {
        let mut scope = Scope {
            only_allowed: true,
            ..Default::default()
        };
        assert!(scope.is_nothing() && !scope.allows(&at("https://shop.test")));
        scope.set(&at("https://shop.test"), true);
        assert!(!scope.is_nothing() && scope.allows(&at("https://shop.test")));
        // One tick is for one host, and a rule also for those below it.
        assert!(!scope.allows(&at("https://api.shop.test")));
        scope.allowed_hosts = "*.shop.test, pay-*.test".into();
        assert!(
            scope.allows(&at("https://api.shop.test")) && scope.allows(&at("http://pay-eu.test"))
        );
        assert!(!scope.allows(&at("https://shop.test.evil.net")));
        assert!(!scope.allows(&at("https://notshop.test")));
        // An exception stays one, also when the kind changes.
        scope.set(&at("https://api.shop.test"), false);
        assert!(!scope.allows(&at("https://api.shop.test")));
        scope.only_allowed = false;
        assert!(!scope.allows(&at("https://api.shop.test")));
        assert!(scope.allows(&at("https://elsewhere.test")));
    }

    #[test]
    fn hosts_that_were_taken_out_before_stay_out() {
        let old = r#"{"out_of_scope":["https://a.test"]}"#;
        let settings: crate::models::AppSettings = serde_json::from_str(old).unwrap();
        assert!(!settings.scope.allows(&at("https://a.test")));
        assert!(settings.scope.allows(&at("https://b.test")));
        let again = serde_json::to_string(&settings).unwrap();
        let again: crate::models::AppSettings = serde_json::from_str(&again).unwrap();
        assert_eq!(again.scope, settings.scope);
    }
}
