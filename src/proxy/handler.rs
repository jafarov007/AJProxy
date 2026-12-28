//! Reads requests from a client, forwards them and records both sides.

use std::io::{self, BufReader, Write};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::filters::{
    apply_header_injection_rules, apply_match_replace_rules, is_filtered_noise_request,
};
use super::store::*;
use super::{landing, websocket};
use crate::models::{origin_form, HttpEntry, Target};
use crate::net::body::{decode_content, write_chunk, BodyState, Framing};
use crate::net::client::Exchange;
use crate::net::connection::Stream;
use crate::net::message::*;
use crate::net::Client;

const CLIENT_IDLE: Duration = Duration::from_secs(120);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);
/// Event streams can stay silent for a long time.
const BODY_TIMEOUT: Duration = Duration::from_secs(600);
/// Bytes of a response kept for display. All of it reaches the client.
const MAX_CAPTURE: usize = 5 * 1024 * 1024;

/// Serves a client connection until it ends. `tunnel` is the server of a
/// decrypted CONNECT tunnel; otherwise each request names its own.
pub fn serve(mut client: BufReader<Stream>, tunnel: Option<Target>) {
    let _ = client.get_ref().tcp().set_read_timeout(Some(CLIENT_IDLE));
    let _ = client
        .get_ref()
        .tcp()
        .set_write_timeout(Some(Duration::from_secs(60)));
    let _ = client.get_ref().tcp().set_nodelay(true);
    let mut upstream = Client::new(RESPONSE_TIMEOUT);

    while let Ok(Some(request)) = read_request(&mut client) {
        let started = Instant::now();
        if tunnel.is_none() && landing::respond(client.get_mut(), &request.head) {
            return;
        }
        let Some(target) = target_of(&request.head, tunnel.as_ref()) else {
            let _ = reply(
                &mut client,
                "400 Bad Request",
                "The request does not name a host.",
            );
            return;
        };
        let request = apply_rules(request, &target.host);

        if websocket::is_websocket_upgrade(&request.head) {
            websocket::handle_upgrade(client, &target, &request, started);
            return;
        }
        if !matches!(
            forward(&mut client, &mut upstream, &target, request, started),
            Ok(true)
        ) {
            return;
        }
    }
}

/// Reads one request. Chunked bodies are decoded and sent on with a length.
pub fn read_request(client: &mut BufReader<Stream>) -> io::Result<Option<Request>> {
    let Some(mut head) = read_head(client)? else {
        return Ok(None);
    };
    if header_has_token(&head, "expect", "100-continue") {
        client
            .get_mut()
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        client.get_mut().flush()?;
        remove_header(&mut head, "Expect");
    }
    let framing = Framing::of_request(&head)?;
    let body = BodyState::new(framing).read_to_end(client)?;
    if framing == Framing::Chunked {
        remove_header(&mut head, "Transfer-Encoding");
        set_header(&mut head, "Content-Length", &body.len().to_string());
    }
    Ok(Some(Request { head, body }))
}

fn target_of(head: &str, tunnel: Option<&Target>) -> Option<Target> {
    if let Some(tunnel) = tunnel {
        return Some(tunnel.clone());
    }
    let target = head.split_whitespace().nth(1)?;
    if target.starts_with('/') {
        return Target::from_url(&format!("http://{}", header(head, "host")?));
    }
    Target::from_url(target)
}

fn apply_rules(request: Request, host: &str) -> Request {
    let length = request.body.len();
    let mut request = apply_match_replace_rules(request);
    if request.body.len() != length {
        request.fix_content_length();
    }
    let head = apply_header_injection_rules(host, request.head);
    request.head = head.trim_end_matches(['\r', '\n']).to_string();
    request
}

/// Handles one request. Returns whether the client connection stays open.
fn forward(
    client: &mut BufReader<Stream>,
    upstream: &mut Client,
    target: &Target,
    request: Request,
    started: Instant,
) -> io::Result<bool> {
    let mut entry = new_entry(target, &request);
    if is_intercept_enabled()
        && !is_filtered_noise_request(&entry.url, &entry.path, &request.head)
        && !hold(&entry, &request)
    {
        entry.error = "Dropped in Intercept".into();
        record(entry, started);
        reply(
            client,
            "502 Bad Gateway",
            "Request dropped by AJProxy Interceptor.",
        )?;
        return Ok(false);
    }

    let mut outgoing = request;
    outgoing.head = origin_form(&outgoing.head);
    remove_header(&mut outgoing.head, "Proxy-Connection");
    remove_header(&mut outgoing.head, "Proxy-Authorization");

    let mut exchange = match upstream.start(target, &outgoing) {
        Ok(exchange) => exchange,
        Err(error) => {
            entry.error = error.to_string();
            record(entry, started);
            reply(
                client,
                "502 Bad Gateway",
                &format!("AJProxy Upstream Error: {error}"),
            )?;
            return Ok(false);
        }
    };
    exchange.set_read_timeout(BODY_TIMEOUT);

    let keep_open = !header_has_token(&outgoing.head, "connection", "close");
    let delivered = deliver(client.get_mut(), &mut exchange, &outgoing.head, &mut entry);
    if let Err(error) = &delivered {
        entry.error = format!("The transfer stopped early: {error}");
    }
    record(entry, started);
    Ok(delivered? && keep_open)
}

fn record(mut entry: HttpEntry, started: Instant) {
    entry.duration_ms = started.elapsed().as_millis() as u64;
    push_captured_entry(entry);
}

/// Streams the response to the client while keeping a copy of its start.
/// Returns whether the client can tell where the response ended.
fn deliver(
    client: &mut Stream,
    exchange: &mut Exchange,
    request_head: &str,
    entry: &mut HttpEntry,
) -> io::Result<bool> {
    let mut head = exchange.head.clone();
    entry.status_code = status_of(&head);
    entry.content_type = header(&head, "content-type")
        .unwrap_or_default()
        .to_string();
    entry.protocol = head.split(' ').next().unwrap_or_default().to_string();
    entry.response_headers = head.clone();

    // HTTP/1.0 clients do not know chunked encoding.
    let old_client = request_head
        .lines()
        .next()
        .is_some_and(|l| l.ends_with("HTTP/1.0"));
    let mut framing = exchange.framing();
    if framing == Framing::Chunked && old_client {
        remove_header(&mut head, "Transfer-Encoding");
        framing = Framing::UntilClose;
    }
    if framing == Framing::UntilClose {
        set_header(&mut head, "Connection", "close");
    }

    let mut captured = Vec::new();
    let mut length = 0;
    let mut transfer = || -> io::Result<()> {
        client.write_all(format!("{head}\r\n\r\n").as_bytes())?;
        client.flush()?;
        let mut buf = [0; 16 * 1024];
        loop {
            let read = exchange.read(&mut buf)?;
            if read == 0 {
                break;
            }
            length += read;
            let keep = read.min(MAX_CAPTURE - captured.len());
            captured.extend_from_slice(&buf[..keep]);
            if framing == Framing::Chunked {
                write_chunk(client, &buf[..read])?;
            } else {
                client.write_all(&buf[..read])?;
            }
            client.flush()?;
        }
        if framing == Framing::Chunked {
            client.write_all(b"0\r\n\r\n")?;
            client.flush()?;
        }
        Ok(())
    };
    let result = transfer();
    entry.length = length;
    entry.response_body = decode_content(&entry.response_headers, &captured).unwrap_or(captured);
    result?;
    Ok(framing != Framing::UntilClose && !header_has_token(&head, "connection", "close"))
}

pub fn new_entry(target: &Target, request: &Request) -> HttpEntry {
    let sent = origin_form(&request.head);
    let path = sent.split_whitespace().nth(1).unwrap_or("/").to_string();
    HttpEntry {
        id: next_entry_id(),
        timestamp: chrono::Local::now().format("%H:%M:%S%.3f").to_string(),
        method: request.method().to_string(),
        host: target.host.clone(),
        url: format!("{}{path}", target.url()),
        path,
        request_headers: request.head.clone(),
        request_body: request.body.clone(),
        ..Default::default()
    }
}

/// Waits for the user's decision. Returns false when the request is dropped.
fn hold(entry: &HttpEntry, request: &Request) -> bool {
    let (sender, decision) = channel();
    let pending = PendingIntercept {
        id: entry.id,
        method: entry.method.clone(),
        host: entry.host.clone(),
        path: entry.path.clone(),
        url: entry.url.clone(),
        headers: request.head.clone(),
        body: request.body.clone(),
        responder: Arc::new(Mutex::new(Some(sender))),
    };
    if let Ok(mut queue) = PENDING_INTERCEPTS.lock() {
        queue.push(pending);
    }
    matches!(decision.recv(), Ok(InterceptDecision::Forward))
}

/// Answers the client directly and closes the connection.
pub fn reply(client: &mut BufReader<Stream>, status: &str, message: &str) -> io::Result<()> {
    let client = client.get_mut();
    write!(
        client,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{message}",
        message.len()
    )?;
    client.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::client::tests::serve as serve_origin;
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};

    /// A connected pair: the test's end and the end given to the proxy.
    fn client_pair(tunnel: Option<Target>) -> TcpStream {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (server, _) = listener.accept().unwrap();
        std::thread::spawn(move || serve(BufReader::new(Stream::Plain(server)), tunnel));
        client
    }

    fn exchange(client: &mut TcpStream, request: &[u8], end: &[u8]) -> Vec<u8> {
        client.write_all(request).unwrap();
        let mut answer = Vec::new();
        let mut buf = [0; 4096];
        while !answer.ends_with(end) {
            match client.read(&mut buf).unwrap() {
                0 => break,
                read => answer.extend_from_slice(&buf[..read]),
            }
        }
        answer
    }

    #[test]
    fn binary_bodies_and_odd_headers_pass_unchanged() {
        const REPLY: &[u8] = b"HTTP/1.1 299 Custom Reason\r\nSet-Cookie: a\r\nSet-Cookie: b\r\nContent-Length: 4\r\n\r\n\x00\xff\xfe\x80";
        let (target, received) = serve_origin(vec![vec![REPLY]]);
        let mut client = client_pair(Some(target));
        let request = b"POST /up?x=1 HTTP/1.1\r\nhoST: name:81\r\nX: 1\r\nX: 2\r\nContent-Length: 5\r\n\r\n\x00\x80\xff\r\n";
        assert_eq!(exchange(&mut client, request, b"\xfe\x80"), REPLY);
        assert_eq!(received.recv().unwrap(), request);
    }

    #[test]
    fn plain_requests_use_the_path_and_port_of_the_url() {
        let (target, received) = serve_origin(vec![vec![
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n0\r\n\r\n",
        ]]);
        let mut client = client_pair(None);
        let request = format!(
            "PUT http://127.0.0.1:{0}/a?b HTTP/1.1\r\nHost: 127.0.0.1:{0}\r\nProxy-Connection: keep-alive\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n",
            target.port
        );
        let answer = exchange(&mut client, request.as_bytes(), b"0\r\n\r\n");
        assert!(answer.ends_with(b"\r\n\r\n2\r\nhi\r\n0\r\n\r\n"));
        let sent = String::from_utf8(received.recv().unwrap()).unwrap();
        assert_eq!(
            sent,
            format!(
                "PUT /a?b HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 3\r\n\r\nabc",
                target.port
            )
        );
    }

    #[test]
    fn unreachable_servers_are_recorded() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut client = client_pair(None);
        let request = format!("GET http://127.0.0.1:{port}/gone HTTP/1.1\r\nHost: a\r\n\r\n");
        let answer = exchange(&mut client, request.as_bytes(), b"never");
        assert!(answer.starts_with(b"HTTP/1.1 502"));
        let url = format!("http://127.0.0.1:{port}/gone");
        let entry = get_captured_entries()
            .into_iter()
            .find(|e| e.url == url)
            .unwrap();
        assert_eq!(
            (entry.status_code, entry.status_label()),
            (0, "Failed".into())
        );
        assert!(!entry.error.is_empty());
    }

    #[test]
    fn head_and_unframed_responses() {
        let (target, _received) = serve_origin(vec![vec![
            b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 1\r\n\r\nx",
        ]]);
        let mut client = client_pair(Some(target));
        let head = exchange(
            &mut client,
            b"HEAD / HTTP/1.1\r\nHost: a\r\n\r\n",
            b"\r\n\r\n",
        );
        assert_eq!(head, b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n");
        let last = exchange(&mut client, b"GET / HTTP/1.1\r\nHost: a\r\n\r\n", b"never");
        assert!(last.ends_with(b"\r\n\r\nx"));
    }
}
