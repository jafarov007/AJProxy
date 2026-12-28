//! Sends Repeater requests on a background thread.

use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::models::Target;
use crate::net::message::Request;
use crate::net::together::{self, Spread};
use crate::net::{Client, Draft, Response};
use crate::session::{self, Live, Note, Origin};

const TIMEOUT: Duration = Duration::from_secs(30);

pub struct Reply {
    /// Of the send in its tab.
    pub number: usize,
    pub result: Result<Response, String>,
    /// The name of the session that was used, and what it did.
    pub session: Option<(String, Note)>,
    pub duration: Duration,
    /// How it was sent together with others.
    pub spread: Option<Spread>,
}

/// Requests of one tab on their way. Dropping it ignores the answers.
pub struct InFlight {
    receiver: Receiver<Reply>,
    /// Numbers of the sends without an answer.
    waiting: Vec<usize>,
    pub started: Instant,
}

/// A request that is sent.
pub struct Outgoing {
    pub number: usize,
    pub target: Target,
    pub request: Request,
    /// Uses the session for this host, if there is one.
    pub with_session: bool,
}

impl Outgoing {
    pub fn session(&self) -> Option<Arc<Live>> {
        let session = || session::for_request(Origin::Repeater, &self.target);
        self.with_session.then(session).flatten()
    }
}

impl InFlight {
    pub fn waiting(&self) -> &[usize] {
        &self.waiting
    }

    /// `wake` runs when the answer is ready, so the screen can repaint.
    pub fn send(outgoing: Outgoing, wake: impl FnOnce() + Send + 'static) -> Self {
        let (sender, receiver) = channel();
        let started = Instant::now();
        let waiting = vec![outgoing.number];
        std::thread::spawn(move || {
            let session = outgoing.session();
            let client = Client::new(TIMEOUT);
            let (result, note) = session::send(
                session.as_deref(),
                Origin::Repeater,
                &client,
                &outgoing.target,
                &outgoing.request,
            );
            let _ = sender.send(Reply {
                number: outgoing.number,
                result: result.map_err(|e| e.to_string()),
                session: session.map(|session| (session.session().name.clone(), note)),
                duration: started.elapsed(),
                spread: None,
            });
            wake();
        });
        Self {
            receiver,
            waiting,
            started,
        }
    }

    /// Sends the requests of several tabs at once. Each tab gets its own.
    pub fn send_together(
        tabs: Vec<Vec<Outgoing>>,
        wake: impl Fn() + Clone + Send + 'static,
    ) -> Vec<Self> {
        let started = Instant::now();
        let mut flights = vec![];
        let mut all = vec![];
        for outgoing in tabs {
            let (sender, receiver) = channel();
            flights.push(Self {
                receiver,
                waiting: outgoing.iter().map(|one| one.number).collect(),
                started,
            });
            all.extend(outgoing.into_iter().map(|one| (one, sender.clone())));
        }
        std::thread::spawn(move || {
            let mut names = vec![];
            let mut requests = vec![];
            let mut problem = None;
            for (one, _) in &all {
                // Whatever the session needs to do comes first.
                let session = one.session();
                names.push(session.as_ref().map(|s| s.session().name.clone()));
                let filled = match &session {
                    Some(session) => session.fill(Origin::Repeater, &one.target, &one.request),
                    None => Ok(one.request.clone()),
                };
                match filled {
                    Ok(request) => requests.push((one.target.clone(), request)),
                    Err(error) => {
                        problem = Some(format!("nothing was sent. {error}"));
                        break;
                    }
                }
            }
            if let Some(problem) = problem {
                for (one, sender) in all {
                    let _ = sender.send(Reply {
                        number: one.number,
                        result: Err(problem.clone()),
                        session: None,
                        duration: Duration::ZERO,
                        spread: None,
                    });
                }
                return wake();
            }
            let (sender, replies) = channel();
            std::thread::spawn(move || together::send(&requests, TIMEOUT, &sender));
            for reply in replies {
                let (one, sender) = &all[reply.index];
                let name = names[reply.index].clone();
                let _ = sender.send(Reply {
                    number: one.number,
                    result: reply.result.map_err(|e| e.to_string()),
                    session: name.map(|name| (name, Note::default())),
                    duration: reply.duration,
                    spread: reply.spread,
                });
                wake();
            }
            // Tabs notice that nothing more comes.
            drop(all);
            wake();
        });
        flights
    }

    pub fn poll(&mut self) -> Option<Reply> {
        let reply = match self.receiver.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Reply {
                number: *self.waiting.first()?,
                result: Err("the request stopped unexpectedly".into()),
                session: None,
                duration: self.started.elapsed(),
                spread: None,
            },
        };
        self.waiting.retain(|number| *number != reply.number);
        Some(reply)
    }

    pub fn is_over(&self) -> bool {
        self.waiting.is_empty()
    }
}

/// The same request as a command for a POSIX shell.
pub fn as_curl(target: &Target, draft: &Draft) -> String {
    let request = draft.to_request();
    let method = request.method();
    let mut command = String::from("curl -i -s -k --path-as-is");
    match request.version() {
        "HTTP/2" => command += " --http2",
        "HTTP/3" => command += " --http3",
        _ => {}
    }
    match method {
        "HEAD" => command += " --head",
        _ => command += &format!(" -X {}", quote(method)),
    }
    for (name, value) in crate::net::message::headers(&request.head) {
        // curl works out the length and the framing itself.
        if name.eq_ignore_ascii_case("content-length")
            || name.eq_ignore_ascii_case("transfer-encoding")
        {
            continue;
        }
        let header = if value.is_empty() {
            format!("{name};")
        } else {
            format!("{name}: {value}")
        };
        command += &format!(" -H {}", quote(&header));
    }
    let url = quote(&format!("{}{}", target.url(), request.target()));
    match std::str::from_utf8(&request.body) {
        Ok("") => format!("{command} {url}"),
        Ok(body) if !body.contains('\0') => {
            format!("{command} --data-raw {} {url}", quote(body))
        }
        _ => {
            use base64::Engine;
            let encoded = base64::engine::general_purpose::STANDARD.encode(&request.body);
            format!("echo '{encoded}' | base64 -d | {command} --data-binary @- {url}")
        }
    }
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::client::tests::serve;

    fn draft(text: &str) -> Draft {
        Draft {
            text: text.into(),
            binary_body: None,
        }
    }

    #[test]
    fn answer_arrives_without_blocking() {
        let (target, requests) = serve(vec![vec![
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok",
        ]]);
        let (woken, wake) = channel();
        let request = draft("POST /x HTTP/1.1\nHost: custom\nContent-Length: 1\n\nhello");
        let mut request = request.to_request();
        request.fix_content_length();
        let outgoing = Outgoing {
            number: 1,
            target,
            request,
            with_session: false,
        };
        let mut flight = InFlight::send(outgoing, move || woken.send(()).unwrap());
        wake.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(flight.poll().unwrap().result.unwrap().body, b"ok");
        assert_eq!(
            String::from_utf8(requests.recv().unwrap()).unwrap(),
            "POST /x HTTP/1.1\r\nHost: custom\r\nContent-Length: 5\r\n\r\nhello"
        );
    }

    #[test]
    fn curl_command_matches_the_request() {
        let target = Target {
            host: "a.test".into(),
            port: "8443".into(),
            is_tls: true,
        };
        let request =
            draft("POST /x?y=1 HTTP/1.1\r\nHost: a.test\r\nContent-Length: 4\r\n\r\nit's");
        assert_eq!(
            as_curl(&target, &request),
            "curl -i -s -k --path-as-is -X 'POST' -H 'Host: a.test' --data-raw 'it'\\''s' 'https://a.test:8443/x?y=1'"
        );
    }
}
