//! Somebody else's proxy for the tests. It finds all names on this computer,
//! which AJProxy itself could not do.

use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use base64::Engine;

use crate::net::message::{header, read_head, remove_header, set_header};

pub struct OtherProxy {
    pub port: u16,
    asked: Arc<Mutex<Vec<String>>>,
}

impl OtherProxy {
    /// `login` is `name:password`.
    pub fn http(login: &'static str) -> Self {
        Self::start(move |client, asked| serve_http(client, asked, login))
    }

    pub fn socks(login: &'static str) -> Self {
        Self::start(move |client, asked| serve_socks(client, asked, login))
    }

    fn start(
        serve: impl Fn(TcpStream, &Mutex<Vec<String>>) -> io::Result<()> + Copy + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::<Mutex<Vec<String>>>::default();
        let seen = asked.clone();
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let seen = seen.clone();
                std::thread::spawn(move || serve(client, &seen));
            }
        });
        Self { port, asked }
    }

    /// What it was asked for since the last call.
    pub fn take_asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

fn copy_both_ways(client: TcpStream, server: TcpStream) -> io::Result<()> {
    let (mut up_from, mut up_to) = (client.try_clone()?, server.try_clone()?);
    let upload = std::thread::spawn(move || {
        let _ = io::copy(&mut up_from, &mut up_to);
        let _ = up_to.shutdown(Shutdown::Write);
    });
    let (mut from, mut to) = (server, client);
    let _ = io::copy(&mut from, &mut to);
    let _ = to.shutdown(Shutdown::Write);
    let _ = upload.join();
    Ok(())
}

fn find(address: &str) -> io::Result<TcpStream> {
    let port = address
        .rsplit(':')
        .next()
        .and_then(|port| port.parse().ok());
    TcpStream::connect(("127.0.0.1", port.unwrap_or(80)))
}

fn serve_http(mut client: TcpStream, asked: &Mutex<Vec<String>>, login: &str) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(1, client.try_clone()?);
    while let Some(mut head) = read_head(&mut reader)? {
        let line = head.lines().next().unwrap().to_string();
        asked.lock().unwrap().push(line.clone());
        let expected = base64::engine::general_purpose::STANDARD.encode(login);
        let expected = format!("Basic {expected}");
        if !login.is_empty() && header(&head, "proxy-authorization") != Some(&expected) {
            client.write_all(b"HTTP/1.1 407 Who are you\r\nContent-Length: 0\r\n\r\n")?;
            continue;
        }
        let (method, address) = line.split_once(' ').unwrap();
        let address = address.split(' ').next().unwrap();
        if method == "CONNECT" {
            let server = find(address)?;
            client.write_all(b"HTTP/1.1 200 Go on\r\n\r\n")?;
            return copy_both_ways(client, server);
        }
        let rest = address.strip_prefix("http://").expect("the whole address");
        let (authority, _) = rest.split_once('/').unwrap();
        let length = header(&head, "content-length").and_then(|text| text.parse().ok());
        let mut body = vec![0; length.unwrap_or(0)];
        reader.read_exact(&mut body)?;
        head = head.replacen(&format!("http://{authority}"), "", 1);
        remove_header(&mut head, "Proxy-Authorization");
        set_header(&mut head, "Connection", "close");
        let mut server = find(authority)?;
        server.write_all(format!("{head}\r\n\r\n").as_bytes())?;
        server.write_all(&body)?;
        io::copy(&mut server, &mut client)?;
        return Ok(());
    }
    Ok(())
}

fn serve_socks(mut client: TcpStream, asked: &Mutex<Vec<String>>, login: &str) -> io::Result<()> {
    let next = |count: usize| {
        let mut bytes = vec![0; count];
        (&client).read_exact(&mut bytes).map(|()| bytes)
    };
    let hello = next(2)?;
    let ways = next(hello[1] as usize)?;
    let way = if login.is_empty() { 0 } else { 2 };
    if hello[0] != 5 || !ways.contains(&way) {
        return (&client).write_all(&[5, 255]);
    }
    (&client).write_all(&[5, way])?;
    if way == 2 {
        let length = next(2)?[1];
        let user = next(length as usize)?;
        let length = next(1)?[0];
        let password = next(length as usize)?;
        let is_right = [user, password].join(&b':') == login.as_bytes();
        (&client).write_all(&[1, u8::from(!is_right)])?;
        if !is_right {
            return Ok(());
        }
    }
    let host = match next(4)?[3] {
        1 => {
            let ip: [u8; 4] = next(4)?.try_into().unwrap();
            std::net::Ipv4Addr::from(ip).to_string()
        }
        3 => {
            let length = next(1)?[0];
            String::from_utf8(next(length as usize)?).unwrap()
        }
        kind => panic!("address of kind {kind}"),
    };
    let port = next(2)?;
    let address = format!("{host}:{}", u16::from_be_bytes([port[0], port[1]]));
    asked.lock().unwrap().push(format!("SOCKS {address}"));
    let server = find(&address)?;
    client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
    copy_both_ways(client, server)
}
