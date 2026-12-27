//! Sends Repeater requests on a background thread.

use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use crate::models::Target;
use crate::net::{Client, Draft, Response};
use crate::session::{self, Note, Origin};

const TIMEOUT: Duration = Duration::from_secs(30);

pub struct Reply {
    pub result: Result<Response, String>,
    /// The name of the session that was used, and what it did.
    pub session: Option<(String, Note)>,
    pub duration: Duration,
}

/// A request on its way. Dropping it ignores the answer.
pub struct InFlight {
    receiver: Receiver<Reply>,
    pub started: Instant,
}

impl InFlight {
    /// Uses the session for this host, if there is one and it is wanted.
    /// `wake` runs when the answer is ready, so the screen can repaint.
    pub fn send(
        target: Target,
        draft: &Draft,
        fix_content_length: bool,
        with_session: bool,
        wake: impl FnOnce() + Send + 'static,
    ) -> Self {
        let mut request = draft.to_request();
        if fix_content_length {
            request.fix_content_length();
        }
        let (sender, receiver) = channel();
        let started = Instant::now();
        std::thread::spawn(move || {
            let session = with_session
                .then(|| session::for_request(Origin::Repeater, &target))
                .flatten();
            let client = Client::new(TIMEOUT);
            let (result, note) = session::send(
                session.as_deref(),
                Origin::Repeater,
                &client,
                &target,
                &request,
            );
            let _ = sender.send(Reply {
                result: result.map_err(|e| e.to_string()),
                session: session.map(|session| (session.session().name.clone(), note)),
                duration: started.elapsed(),
            });
            wake();
        });
        Self { receiver, started }
    }

    pub fn poll(&self) -> Option<Reply> {
        match self.receiver.try_recv() {
            Ok(reply) => Some(reply),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Reply {
                result: Err("the request stopped unexpectedly".into()),
                session: None,
                duration: self.started.elapsed(),
            }),
        }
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
        let flight = InFlight::send(target, &request, true, false, move || {
            woken.send(()).unwrap()
        });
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
