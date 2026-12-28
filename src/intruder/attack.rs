use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::markers::fill;
use super::payloads::Payloads;
use crate::extract::{find_all, Finder};
use crate::models::Target;
use crate::net::message::{header, split_text, Request};
use crate::net::{Client, Draft, Response};
use crate::session::{self, Origin};

const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AttackType {
    /// One position at a time, the others keep their value.
    #[default]
    Sniper,
    /// The same payload in every position.
    BatteringRam,
    /// The first payloads of all sets together, then the second ones.
    Pitchfork,
    /// Every combination of all sets.
    ClusterBomb,
}

/// Everything needed to build the requests of an attack.
pub struct Plan {
    pub kind: AttackType,
    pub target: Target,
    pub template: Draft,
    /// The payloads of each position.
    pub payloads: Vec<Payloads>,
    pub url_encode: bool,
    /// What to take out of the answers.
    pub finders: Vec<Option<Finder>>,
}

impl Plan {
    pub fn len(&self) -> usize {
        if self.payloads.is_empty() {
            return 0;
        }
        let mut sizes = self.payloads.iter().map(Payloads::len);
        match self.kind {
            AttackType::Sniper => sizes.fold(0, usize::saturating_add),
            AttackType::BatteringRam => sizes.next().unwrap_or(0),
            AttackType::Pitchfork => sizes.min().unwrap_or(0),
            AttackType::ClusterBomb => sizes.fold(1, usize::saturating_mul),
        }
    }

    /// The payload of each position in request number `index`, as it is in the
    /// list. Requests are
    /// computed one by one, since combinations quickly run into millions.
    pub fn payloads_of(&self, index: usize) -> Vec<Option<String>> {
        let at = |position: usize, i: usize| self.payloads[position].get(i);
        let positions = 0..self.payloads.len();
        match self.kind {
            AttackType::Sniper => {
                let mut left = index;
                let mut chosen = None;
                for position in positions.clone() {
                    let size = self.payloads[position].len();
                    if left < size {
                        chosen = Some(position);
                        break;
                    }
                    left -= size;
                }
                positions
                    .map(|p| if Some(p) == chosen { at(p, left) } else { None })
                    .collect()
            }
            AttackType::BatteringRam => positions.map(|_| at(0, index)).collect(),
            AttackType::Pitchfork => positions.map(|p| at(p, index)).collect(),
            AttackType::ClusterBomb => {
                // The last position changes fastest, like the digits of a number.
                let mut left = index;
                let mut chosen: Vec<_> = positions
                    .rev()
                    .map(|p| {
                        let size = self.payloads[p].len();
                        let payload = at(p, left % size);
                        left /= size;
                        payload
                    })
                    .collect();
                chosen.reverse();
                chosen
            }
        }
    }

    /// Request number `index` as it is sent.
    pub fn request(&self, index: usize) -> Request {
        let mut request = self.draft(index).to_request();
        request.fix_content_length();
        request
    }

    fn draft(&self, index: usize) -> Draft {
        let selection = self.payloads_of(index);
        let (head, _) = split_text(&self.template.text);
        let form = header(head, "content-type")
            .is_some_and(|t| t.to_lowercase().contains("x-www-form-urlencoded"));
        let line_end = head.find('\n').unwrap_or(head.len());
        let text = fill(&self.template.text, |position, original, before| {
            let Some(payload) = selection.get(position).and_then(Option::as_ref) else {
                return original.to_string();
            };
            let encoded = before.len() < line_end || (form && before.len() > head.len());
            let payload = self.payloads[position].changed(payload.clone());
            if self.url_encode && encoded {
                url_encode(&payload)
            } else {
                payload
            }
        });
        Draft {
            text,
            ..self.template.clone()
        }
    }
}

/// Encodes what would break a URL or form value and leaves the rest readable.
fn url_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'%' | b'&' | b'=' | b'+' | b'#' | b'?' | b'"' | b'<' | b'>' | b'\\' | b';' => {
                out.push_str(&format!("%{byte:02X}"))
            }
            0x21..=0x7E => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// By rule. Without a place for each if there was no response.
pub type Values = Box<[Option<Box<str>>]>;

pub struct Outcome {
    pub index: usize,
    /// The path that was asked for.
    pub path: String,
    /// What the rules found in the response.
    pub values: Values,
    pub result: Result<Response, String>,
    pub duration: Duration,
}

/// A running attack. Dropping it stops the workers.
pub struct Attack {
    pub total: usize,
    outcomes: Receiver<Outcome>,
    stop: Arc<AtomicBool>,
}

impl Attack {
    pub fn start(
        plan: Arc<Plan>,
        workers: usize,
        delay: Duration,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let total = plan.len();
        let stop = Arc::new(AtomicBool::new(false));
        let next = Arc::new(AtomicUsize::new(0));
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let (sender, outcomes) = channel();
        for _ in 0..workers.clamp(1, 64).min(total) {
            let (plan, stop, next) = (plan.clone(), stop.clone(), next.clone());
            let (sender, wake) = (sender.clone(), wake.clone());
            std::thread::spawn(move || {
                work(&plan, &next, &stop, delay, &sender, &*wake);
                drop(sender);
                wake();
            });
        }
        Self {
            total,
            outcomes,
            stop,
        }
    }

    /// One that never sends anything, for the screenshot tests.
    #[cfg(test)]
    pub fn idle(total: usize) -> Self {
        let (sender, outcomes) = channel();
        std::mem::forget(sender);
        Self {
            total,
            outcomes,
            stop: Default::default(),
        }
    }

    /// Finished requests since the last call, and whether more will follow.
    /// Fast servers answer quicker than a slow computer can list the answers,
    /// so some may be left for the next call.
    pub fn poll(&self) -> (Vec<Outcome>, bool) {
        const PATIENCE: Duration = Duration::from_millis(8);

        let started = Instant::now();
        let mut finished = Vec::new();
        loop {
            if started.elapsed() > PATIENCE {
                return (finished, true);
            }
            match self.outcomes.try_recv() {
                Ok(outcome) => finished.push(outcome),
                Err(std::sync::mpsc::TryRecvError::Empty) => return (finished, true),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return (finished, false),
            }
        }
    }
}

impl Drop for Attack {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn work(
    plan: &Plan,
    next: &AtomicUsize,
    stop: &AtomicBool,
    delay: Duration,
    sender: &Sender<Outcome>,
    wake: &dyn Fn(),
) {
    let client = Client::new(TIMEOUT);
    while !stop.load(Ordering::Relaxed) {
        let index = next.fetch_add(1, Ordering::Relaxed);
        if index >= plan.len() {
            return;
        }
        let request = plan.request(index);
        let started = Instant::now();
        let session = session::for_request(Origin::Intruder, &plan.target);
        let (result, _) = session::send(
            session.as_deref(),
            Origin::Intruder,
            &client,
            &plan.target,
            &request,
        );
        let result = result.map_err(|e| e.to_string());
        let outcome = Outcome {
            index,
            path: request.target().to_string(),
            values: match &result {
                Ok(response) => find_all(&plan.finders, response),
                Err(_) => Values::default(),
            },
            result,
            duration: started.elapsed(),
        };
        if sender.send(outcome).is_err() {
            return;
        }
        wake();
        // Sleep in short steps so that Stop takes effect at once.
        let until = Instant::now() + delay;
        while !stop.load(Ordering::Relaxed) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(Duration::from_millis(50)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::client::tests::serve;

    fn plan(kind: AttackType, sets: &[&[&str]]) -> Plan {
        Plan {
            kind,
            target: Target {
                host: "a".into(),
                port: "80".into(),
                is_tls: false,
            },
            template: Draft {
                text: "GET /?a=§1§&b=§2§ HTTP/1.1\r\n\r\n".into(),
                binary_body: None,
            },
            payloads: sets
                .iter()
                .map(|set| Payloads::from_text(&set.join("\n")))
                .collect(),
            url_encode: true,
            finders: vec![],
        }
    }

    fn lines(plan: &Plan) -> Vec<String> {
        (0..plan.len())
            .map(|i| plan.draft(i).text.split(' ').nth(1).unwrap().to_string())
            .collect()
    }

    #[test]
    fn every_attack_type_fills_the_right_positions() {
        let sets: &[&[&str]] = &[&["x", "y"], &["p", "q", "r"]];
        assert_eq!(
            lines(&plan(AttackType::Sniper, sets)),
            [
                "/?a=x&b=2",
                "/?a=y&b=2",
                "/?a=1&b=p",
                "/?a=1&b=q",
                "/?a=1&b=r"
            ]
        );
        assert_eq!(
            lines(&plan(AttackType::BatteringRam, sets)),
            ["/?a=x&b=x", "/?a=y&b=y"]
        );
        assert_eq!(
            lines(&plan(AttackType::Pitchfork, sets)),
            ["/?a=x&b=p", "/?a=y&b=q"]
        );
        let bomb = plan(AttackType::ClusterBomb, sets);
        assert_eq!(
            lines(&bomb),
            [
                "/?a=x&b=p",
                "/?a=x&b=q",
                "/?a=x&b=r",
                "/?a=y&b=p",
                "/?a=y&b=q",
                "/?a=y&b=r"
            ]
        );
        assert_eq!(bomb.payloads_of(4), [Some("y".into()), Some("q".into())]);
        assert_eq!(plan(AttackType::ClusterBomb, &[&["x"], &[]]).len(), 0);
    }

    #[test]
    fn payloads_are_encoded_only_in_urls_and_forms() {
        let mut plan = plan(AttackType::BatteringRam, &[&["a b&c'"], &["-"], &["-"]]);
        plan.template.text = "POST /§x§ HTTP/1.1\nX: §x§\n\n{\"a\":\"§x§\"}".into();
        assert_eq!(
            plan.draft(0).text,
            "POST /a%20b%26c' HTTP/1.1\nX: a b&c'\n\n{\"a\":\"a b&c'\"}"
        );
        plan.template.text =
            "POST / HTTP/1.1\nContent-Type: application/x-www-form-urlencoded\n\na=§x§".into();
        assert!(plan.draft(0).text.ends_with("a=a%20b%26c'"));
        plan.url_encode = false;
        assert!(plan.draft(0).text.ends_with("a=a b&c'"));
    }

    #[test]
    fn attack_sends_every_request_and_ends() {
        const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
        let (target, requests) = serve(vec![vec![OK; 4]]);
        let mut plan = plan(AttackType::ClusterBomb, &[&["x", "y"], &["p", "q"]]);
        plan.target = target;
        let attack = Attack::start(Arc::new(plan), 1, Duration::ZERO, || {});
        let mut done = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (finished, more) = attack.poll();
            done.extend(finished);
            if !more {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(done.len(), 4);
        assert!(done
            .iter()
            .all(|o| o.result.as_ref().unwrap().status() == 200));
        let first = String::from_utf8(requests.recv().unwrap()).unwrap();
        assert!(first.starts_with("GET /?a=x&b=p HTTP/1.1\r\n"));
    }
}
