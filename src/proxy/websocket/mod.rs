pub mod handshake;
pub mod intercept;
pub mod protocol;
pub mod reassembly;
pub mod repeater_client;
pub mod tunnel;

pub use handshake::*;
#[allow(unused_imports)]
pub use tunnel::*;

use std::io::BufReader;
use std::time::Instant;

use crate::models::{origin_form, Target};
use crate::net::connection::Stream;
use crate::net::message::Request;

/// Takes over a client connection that asks for a WebSocket.
pub fn handle_upgrade(
    client: BufReader<Stream>,
    target: &Target,
    request: &Request,
    started: Instant,
) {
    let address = format!("{}:{}", target.host, target.port);
    let head = origin_form(&request.head);
    let path = head.split_whitespace().nth(1).unwrap_or("/");
    let url = format!("{}{path}", target.url());
    match client.into_inner() {
        Stream::Tls(stream) => {
            handle_tls_websocket_tunnel(
                *stream,
                &address,
                path,
                &url,
                request.method(),
                &head,
                started,
            );
        }
        Stream::Plain(mut stream) => {
            handle_plain_websocket_tunnel(
                &mut stream,
                &address,
                path,
                &url,
                request.method(),
                &head,
                started,
            );
        }
    }
}
