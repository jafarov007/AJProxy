//! Measures how much AJProxy slows requests down. Only needs `rustc`, and is
//! used by `tools/live/checks.py`.
//!
//!     speed serve PORT
//!     speed ask SERVER-PORT PROXY-PORT|direct CLIENTS SECONDS
//!
//! `ask` prints requests per second, and the median and slowest hundredth of
//! the times in microseconds.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

const BODY: usize = 2000;

fn serve(port: u16) {
    let answer = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {BODY}\r\n\r\n{}",
        "x".repeat(BODY)
    );
    for client in TcpListener::bind(("127.0.0.1", port)).unwrap().incoming() {
        let (mut client, answer) = (client.unwrap(), answer.clone());
        client.set_nodelay(true).unwrap();
        std::thread::spawn(move || {
            let mut input = BufReader::new(client.try_clone().unwrap());
            while read_head(&mut input).is_some() {
                if client.write_all(answer.as_bytes()).is_err() {
                    break;
                }
            }
        });
    }
}

/// The first line, once the empty line after the headers is there.
fn read_head(input: &mut impl BufRead) -> Option<String> {
    let mut first = String::new();
    input.read_line(&mut first).ok().filter(|size| *size > 0)?;
    let mut line = String::new();
    while line != "\r\n" {
        line.clear();
        input.read_line(&mut line).ok().filter(|size| *size > 0)?;
    }
    Some(first)
}

fn ask(server: u16, port: u16, until: Instant) -> Vec<u128> {
    let mut out = TcpStream::connect(("127.0.0.1", port)).unwrap();
    out.set_nodelay(true).unwrap();
    out.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut input = BufReader::new(out.try_clone().unwrap());
    let request = format!(
        "GET http://127.0.0.1:{server}/api/items?page=1 HTTP/1.1\r\nHost: 127.0.0.1:{server}\r\n\
         User-Agent: speed\r\nAccept: */*\r\n\r\n"
    );
    let mut times = vec![];
    let mut body = [0; BODY];
    while Instant::now() < until {
        let started = Instant::now();
        out.write_all(request.as_bytes()).unwrap();
        let first = read_head(&mut input).expect("the connection ended");
        assert!(first.contains(" 200 "), "{first}");
        input.read_exact(&mut body).unwrap();
        times.push(started.elapsed().as_micros());
    }
    times
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |index: usize| args[index].parse::<u16>().unwrap();
    if args[0] == "serve" {
        return serve(number(1));
    }
    let (server, clients, seconds) = (number(1), number(3), number(4));
    let port = if args[2] == "direct" {
        server
    } else {
        number(2)
    };
    let until = Instant::now() + Duration::from_secs(seconds.into());
    let clients: Vec<_> = (0..clients)
        .map(|_| std::thread::spawn(move || ask(server, port, until)))
        .collect();
    let mut times: Vec<u128> = clients
        .into_iter()
        .flat_map(|c| c.join().unwrap())
        .collect();
    times.sort_unstable();
    let rate = times.len() / usize::from(seconds);
    println!(
        "{rate} {} {}",
        times[times.len() / 2],
        times[times.len() * 99 / 100]
    );
}
