//! Sends requests so that a server gets the ends of all of them at the same
//! moment. It cannot start with any of them before, so it works on all of
//! them at once, however different their ways through the network are.

use std::io::{self, BufReader, Write};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use super::client::{explain, finish_http1, receive_head, streamed};
use super::connection::{connect_by, Offer, Stream};
use super::http2::{self, Gate, Started};
use super::message::{Request, Response};
use super::upstream::{self, Route};
use crate::models::Target;

/// For the first parts to arrive where the server does not say so.
const SETTLE: Duration = Duration::from_millis(100);
/// What fits into one packet on nearly every way.
const PACKET: usize = 1300;

/// How close together the ends of the requests left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spread {
    pub count: usize,
    pub packets: usize,
    /// From the first to the last one.
    pub took: Duration,
}

/// The answer to the request with this number.
pub struct Reply {
    pub index: usize,
    pub result: io::Result<Response>,
    /// Since the end of the request was sent.
    pub duration: Duration,
    /// None if nothing was completed.
    pub spread: Option<Spread>,
}

/// Requests whose last part is still missing.
enum Waiting {
    Http1 {
        index: usize,
        connection: BufReader<Stream>,
        last: u8,
    },
    /// Many on the same connection.
    Http2 {
        connection: http2::Connection,
        gate: Gate,
        started: Vec<(usize, Started)>,
    },
}

fn is_http2(request: &Request) -> bool {
    matches!(request.version(), "HTTP/2" | "HTTP/2.0")
}

/// Sends all of the requests, or none if one of them cannot be prepared, as
/// some chances come only once. Returns when all answers are there.
pub fn send(requests: &[(Target, Request)], timeout: Duration, replies: &Sender<Reply>) {
    let waiting = match prepare(requests, timeout) {
        Ok(waiting) => waiting,
        Err((failed, error)) => {
            let kind = error.kind();
            for index in 0..requests.len() {
                let text = match index == failed {
                    true => error.to_string(),
                    false => format!("nothing was sent, as another request failed: {error}"),
                };
                let _ = replies.send(Reply {
                    index,
                    result: Err(io::Error::new(kind, text)),
                    duration: Duration::ZERO,
                    spread: None,
                });
            }
            return;
        }
    };
    if waiting.iter().any(|w| matches!(w, Waiting::Http1 { .. })) {
        std::thread::sleep(SETTLE);
    }
    release(requests, waiting, timeout, replies);
}

/// Sends everything but the last part of each request.
fn prepare(
    requests: &[(Target, Request)],
    timeout: Duration,
) -> Result<Vec<Waiting>, (usize, io::Error)> {
    let mut targets: Vec<(&Target, Vec<usize>)> = vec![];
    let mut single = vec![];
    for (index, (target, request)) in requests.iter().enumerate() {
        if request.version() == "HTTP/3" {
            let text = "requests with HTTP/3 cannot be sent at once, HTTP/2 is best for that";
            return Err((index, io::Error::new(io::ErrorKind::Unsupported, text)));
        }
        if !is_http2(request) {
            single.push(index);
            continue;
        }
        match targets.iter_mut().find(|(known, _)| *known == target) {
            Some((_, indices)) => indices.push(index),
            None => targets.push((target, vec![index])),
        }
    }
    let explained = |index: usize, error| (index, explain(&requests[index].0, error));
    std::thread::scope(|scope| {
        // Connecting takes a while, so this happens side by side.
        let shared: Vec<_> = targets
            .into_iter()
            .map(|(target, indices)| {
                scope.spawn(move || prepare_http2(requests, target, &indices, timeout))
            })
            .collect();
        let single: Vec<_> = single
            .into_iter()
            .map(|index| {
                let (target, request) = &requests[index];
                scope.spawn(move || {
                    prepare_http1(index, target, request, timeout).map_err(|e| (index, e))
                })
            })
            .collect();
        let stopped = |_| (0, io::Error::other("the request stopped unexpectedly"));
        let mut all = vec![];
        for thread in shared {
            let ready = thread.join().unwrap_or_else(|e| Err(stopped(e)));
            all.extend(ready.map_err(|(index, error)| explained(index, error))?);
        }
        for thread in single {
            let ready = thread.join().unwrap_or_else(|e| Err(stopped(e)));
            all.push(ready.map_err(|(index, error)| explained(index, error))?);
        }
        Ok(all)
    })
}

fn prepare_http1(
    index: usize,
    target: &Target,
    request: &Request,
    timeout: Duration,
) -> io::Result<Waiting> {
    let route = upstream::route_of_request(target, request)?;
    let mut bytes = match &route {
        Route::Forward(proxy) => proxy.address_request(target, request),
        _ => request.to_bytes(),
    };
    let last = bytes.pop().unwrap_or(b'\n');
    let mut connection = connect_by(&route, target, None, timeout, Offer::Http1)?;
    connection.get_mut().write_all(&bytes)?;
    connection.get_mut().flush()?;
    Ok(Waiting::Http1 {
        index,
        connection,
        last,
    })
}

fn prepare_http2(
    requests: &[(Target, Request)],
    target: &Target,
    indices: &[usize],
    timeout: Duration,
) -> Result<Vec<Waiting>, (usize, io::Error)> {
    let first = |error| (indices[0], error);
    let route = upstream::route(target).map_err(first)?;
    let mut all = vec![];
    let mut rest = indices;
    while !rest.is_empty() {
        let stream = connect_by(&route, target, None, timeout, Offer::Http2).map_err(first)?;
        let stream = stream.into_inner();
        if target.is_tls && !stream.is_http2() {
            let text = "the server does not support HTTP/2";
            return Err(first(io::Error::new(io::ErrorKind::Unsupported, text)));
        }
        let (connection, gate, mut ping) =
            http2::Connection::open_gated(stream, timeout).map_err(first)?;
        // After the answer, it is also known how many requests may be open.
        ping.wait(timeout).map_err(first)?;
        let (now, later) = rest.split_at(connection.most_streams().clamp(1, rest.len()));
        let mut started = vec![];
        for index in now {
            let request = &requests[*index].1;
            let begun = connection.begin(target, request, timeout);
            started.push((*index, begun.map_err(|error| (*index, error))?));
        }
        // The answer comes after everything before it has arrived.
        ping.wait(timeout).map_err(first)?;
        all.push(Waiting::Http2 {
            connection,
            gate,
            started,
        });
        rest = later;
    }
    Ok(all)
}

fn release(
    requests: &[(Target, Request)],
    mut waiting: Vec<Waiting>,
    timeout: Duration,
    replies: &Sender<Reply>,
) {
    // Whatever takes time comes before the first end is sent.
    let mut packets = 0;
    let mut failed: Vec<(usize, io::Error)> = vec![];
    for one in &mut waiting {
        if let Waiting::Http2 { gate, started, .. } = one {
            gate.close();
            for (index, request) in started.iter_mut() {
                if let Err(error) = request.end() {
                    failed.push((*index, error));
                }
            }
            gate.pack(timeout);
            packets += (started.len() * http2::END_LEN).div_ceil(PACKET);
        }
    }
    let begin = Instant::now();
    for one in &mut waiting {
        match one {
            Waiting::Http2 { gate, .. } => gate.open(),
            Waiting::Http1 {
                index,
                connection,
                last,
            } => {
                let out = connection.get_mut();
                if let Err(error) = out.write_all(&[*last]).and_then(|()| out.flush()) {
                    failed.push((*index, error));
                }
                packets += 1;
            }
        }
    }
    let mut end = Instant::now();
    for one in &waiting {
        if let Waiting::Http2 { gate, .. } = one {
            // Another thread writes them.
            end = end.max(gate.written(timeout).unwrap_or(end));
        }
    }
    let is_one = packets == 1;
    let spread = Spread {
        count: requests.len(),
        packets,
        took: if is_one { Duration::ZERO } else { end - begin },
    };
    let reply = |index: usize, result: io::Result<Response>| {
        let _ = replies.send(Reply {
            index,
            result: result.map_err(|error| explain(&requests[index].0, error)),
            duration: begin.elapsed(),
            spread: Some(spread),
        });
    };
    let mut is_failed = vec![false; requests.len()];
    for (index, error) in failed {
        is_failed[index] = true;
        reply(index, Err(error));
    }
    let reply = &reply;
    std::thread::scope(|scope| {
        let mut open = vec![];
        for one in waiting {
            match one {
                Waiting::Http1 {
                    index,
                    mut connection,
                    ..
                } if !is_failed[index] => {
                    let request = &requests[index].1;
                    scope.spawn(move || {
                        let response = receive_head(&mut connection)
                            .and_then(|head| finish_http1(request, head, connection, timeout));
                        reply(index, response);
                    });
                }
                Waiting::Http1 { .. } => {}
                Waiting::Http2 {
                    connection,
                    started,
                    ..
                } => {
                    // Closes when the last answer is there.
                    open.push(connection);
                    for (index, one) in started {
                        if is_failed[index] {
                            continue;
                        }
                        let request = &requests[index].1;
                        scope.spawn(move || {
                            let response = one
                                .response(timeout)
                                .and_then(|(head, body)| streamed(request, head, body, timeout));
                            reply(index, response);
                        });
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Site;
    use std::pin::Pin;
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};
    use std::task::{ready, Context, Poll};
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    fn request(site: &Site, line: &str, body: &str) -> (Target, Request) {
        let length = match body.len() {
            0 => String::new(),
            length => format!("Content-Length: {length}\r\n"),
        };
        let head = format!("{line}\r\nHost: {}\r\n{length}", site.host());
        let target = Target::from_url(&site.url("")).unwrap();
        let draft = super::super::Draft::new(head.trim_end(), body.as_bytes());
        (target, draft.to_request())
    }

    fn send_all(requests: &[(Target, Request)]) -> Vec<Reply> {
        let (sender, replies) = channel();
        send(requests, Duration::from_secs(10), &sender);
        drop(sender);
        let mut replies: Vec<_> = replies.iter().collect();
        replies.sort_by_key(|reply| reply.index);
        replies
    }

    #[test]
    fn every_answer_belongs_to_its_request() {
        for (site, version) in [
            (Site::http(), "HTTP/1.1"),
            (Site::https(), "HTTP/1.1"),
            (Site::http2(), "HTTP/2"),
        ] {
            let requests: Vec<_> = (0..12)
                .map(|i| match i % 3 {
                    0 => request(&site, &format!("GET /echo/{i} {version}"), ""),
                    1 => request(&site, &format!("POST /echo/{i} {version}"), "x"),
                    _ => request(
                        &site,
                        &format!("POST /echo/{i} {version}"),
                        &"y".repeat(70_000),
                    ),
                })
                .collect();
            let replies = send_all(&requests);
            assert_eq!(replies.len(), 12);
            for (i, reply) in replies.iter().enumerate() {
                let response = reply.result.as_ref().unwrap();
                let text = String::from_utf8_lossy(&response.body);
                assert!(text.contains(&format!(" /echo/{i} ")), "{i}: {text}");
                assert!(text.ends_with(&*String::from_utf8_lossy(&requests[i].1.body)));
                let spread = reply.spread.unwrap();
                let packets = if version == "HTTP/2" { 1 } else { 12 };
                assert_eq!((spread.count, spread.packets), (12, packets));
            }
        }
    }

    #[test]
    fn nothing_is_completed_if_one_cannot_be_prepared() {
        let site = Site::http();
        let mut closed = request(&site, "GET /b HTTP/1.1", "");
        // Nobody listens there.
        closed.0.port = "1".into();
        let replies = send_all(&[request(&site, "GET /a HTTP/1.1", ""), closed]);
        let text = |i: usize| replies[i].result.as_ref().err().unwrap().to_string();
        assert!(text(0).starts_with("nothing was sent"), "{}", text(0));
        assert!(!text(1).starts_with("nothing was sent"), "{}", text(1));
        assert!(replies[0].spread.is_none());
        std::thread::sleep(Duration::from_millis(50));
        assert!(site.received().is_empty());
    }

    /// The three kinds of servers, with the version that each one speaks.
    fn sites() -> [(Site, &'static str); 3] {
        [
            (Site::http(), "HTTP/1.1"),
            (Site::https(), "HTTP/1.1"),
            (Site::http2(), "HTTP/2"),
        ]
    }

    /// From the first to the last end that the server received.
    fn arrived_within(site: &Site, path: &str) -> Duration {
        let arrivals = site.arrivals(path);
        let first = arrivals.iter().min().unwrap();
        arrivals.iter().max().unwrap().duration_since(*first)
    }

    /// The ends of HTTP/1.1 requests leave one after the other, on
    /// connections of their own. However far apart they come, it has to stay
    /// short enough to find races, which are open for a few milliseconds. On
    /// a busy computer, the server itself needs some of that time.
    #[test]
    fn the_ends_reach_the_server_close_together() {
        const LIMIT: Duration = Duration::from_millis(20);
        for (site, version) in sites() {
            let requests: Vec<_> = (0..20)
                .map(|i| {
                    let line = format!("POST /together/{i} {version}");
                    request(&site, &line, &"z".repeat(1 + i * 4_000))
                })
                .collect();
            let replies = send_all(&requests);
            assert!(replies.iter().all(|reply| reply.result.is_ok()));
            assert_eq!(site.arrivals("/together/").len(), 20);
            assert!(LIMIT < site.card.window);
            let within = arrived_within(&site, "/together/");
            eprintln!("{version} over {}: {within:?}", site.url(""));
            assert!(
                within < LIMIT,
                "{version} over {}: {within:?}",
                site.url("")
            );
        }
    }

    /// A gift card on the test site may be redeemed once, but the site only
    /// notes that a moment after it looked. One by one, as a normal client
    /// sends them, only the first request gets the money. At once, all of
    /// them come within that moment, and every one does.
    #[test]
    fn a_race_is_found_at_once_but_not_one_by_one() {
        for (site, version) in sites() {
            let redeem = request(&site, &format!("POST /gift-card {version}"), "code=GIFT-50");
            let statuses: Vec<u16> = (0..10)
                .map(|_| {
                    let reply = send_all(std::slice::from_ref(&redeem)).remove(0);
                    reply.result.unwrap().status()
                })
                .collect();
            assert_eq!(statuses, [&[200][..], &[409; 9]].concat(), "{version}");
            assert_eq!(site.card.redeemed(), 1);
        }
        for (site, version) in sites() {
            let redeem = request(&site, &format!("POST /gift-card {version}"), "code=GIFT-50");
            let replies = send_all(&vec![redeem; 10]);
            let paid = replies.iter().filter(|reply| {
                let response = reply.result.as_ref().unwrap();
                response.status() == 200 && response.body.ends_with(b"\"50.00\"}")
            });
            let paid = paid.count();
            eprintln!("{version} over {}: paid {paid} times", site.url(""));
            assert_eq!(paid, 10, "{version} over {}", site.url(""));
            assert_eq!(site.card.redeemed(), paid);
        }
    }

    /// Notes what arrives at once.
    struct Noted {
        stream: tokio::net::TcpStream,
        reads: Arc<Mutex<Vec<Vec<u8>>>>,
        /// The last read had no room for more, so the next one belongs to it.
        was_full: bool,
    }

    impl AsyncRead for Noted {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            let before = buf.filled().len();
            ready!(Pin::new(&mut self.stream).poll_read(cx, buf))?;
            let new = &buf.filled()[before..];
            let is_full = buf.remaining() == 0;
            let mut reads = self.reads.lock().unwrap();
            match reads.last_mut().filter(|_| self.was_full) {
                Some(last) => last.extend_from_slice(new),
                None => reads.push(new.to_vec()),
            }
            drop(reads);
            self.was_full = is_full;
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncWrite for Noted {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Pin::new(&mut self.stream).poll_write(cx, buf)
        }
        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.stream).poll_flush(cx)
        }
        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.stream).poll_shutdown(cx)
        }
    }

    #[test]
    fn the_ends_of_all_requests_arrive_in_one_piece() {
        let (address, addresses) = channel();
        let reads = Arc::new(Mutex::new(vec![]));
        let noted = reads.clone();
        http2::runtime().spawn(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            address.send(listener.local_addr().unwrap()).unwrap();
            let stream = Noted {
                stream: listener.accept().await.unwrap().0,
                reads: noted,
                was_full: false,
            };
            let mut connection = h2::server::handshake(stream).await.unwrap();
            while let Some(Ok((request, mut response))) = connection.accept().await {
                tokio::spawn(async move {
                    let mut body = request.into_body();
                    while let Some(Ok(_)) = body.data().await {}
                    let _ = response.send_response(http::Response::new(()), true);
                });
            }
        });
        let port = addresses.recv().unwrap().port();
        let target = Target::from_url(&format!("http://127.0.0.1:{port}")).unwrap();
        let requests: Vec<_> = (0..40)
            .map(|i| {
                let head = "POST /x HTTP/2\r\nHost: x\r\nContent-Length: 5";
                let body: &[u8] = if i % 2 == 0 { b"" } else { b"money" };
                let head = if i % 2 == 0 {
                    "GET /x HTTP/2\r\nHost: x"
                } else {
                    head
                };
                let draft = super::super::Draft::new(head, body);
                (target.clone(), draft.to_request())
            })
            .collect();
        let replies = send_all(&requests);
        assert!(replies.iter().all(|reply| reply.result.is_ok()));
        assert_eq!(replies[0].spread.unwrap().packets, 1);

        // DATA frames that end a stream: type 0 with flag 1.
        let ends = |bytes: &[u8]| {
            let (mut at, mut count) = (0, 0);
            while at + 9 <= bytes.len() {
                let length = u32::from_be_bytes([0, bytes[at], bytes[at + 1], bytes[at + 2]]);
                count += usize::from(bytes[at + 3] == 0 && bytes[at + 4] & 1 == 1);
                at += 9 + length as usize;
            }
            count
        };
        let reads = reads.lock().unwrap();
        // The first read has the greeting of the connection in front.
        let counts: Vec<usize> = reads[1..].iter().map(|read| ends(read)).collect();
        assert_eq!(counts.iter().max(), Some(&40), "{counts:?}");
    }
}
