//! Accepts client connections on the configured addresses.

use std::collections::HashMap;
use std::io::{self, BufReader};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::models::{Protocol, ProxyListenerConfig};
use crate::net::{connection::Stream, message::read_head};
pub use crate::proxy::store::*;
use crate::proxy::{handler, tunnel};

lazy_static::lazy_static! {
    /// The outcome for every enabled address.
    static ref LISTENERS: Mutex<HashMap<String, Result<Listener, String>>> = Mutex::default();
}

struct Listener {
    options: Arc<Options>,
    thread: Option<JoinHandle<()>>,
    address: SocketAddr,
}

/// Changed while the listener is running.
struct Options {
    running: AtomicBool,
    decrypt_tls: AtomicBool,
    protocol: Mutex<Protocol>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Off,
    Running,
    Failed(String),
}

/// Lets the screenshot tests show listeners that do not exist.
#[cfg(test)]
pub static PRETEND: AtomicBool = AtomicBool::new(false);

pub fn state(config: &ProxyListenerConfig) -> State {
    #[cfg(test)]
    if PRETEND.load(Ordering::Relaxed) {
        return if config.enabled { State::Running } else { State::Off };
    }
    let Ok(listeners) = LISTENERS.lock() else {
        return State::Off;
    };
    match listeners.get(&config.address()) {
        None => State::Off,
        Some(Ok(_)) => State::Running,
        Some(Err(error)) => State::Failed(error.clone()),
    }
}

/// Starts and stops listeners so that they match the settings. Addresses
/// that failed are tried again.
pub fn sync_listeners(configs: &[ProxyListenerConfig]) {
    let Ok(mut listeners) = LISTENERS.lock() else {
        return;
    };
    let enabled: Vec<_> = configs.iter().filter(|config| config.enabled).collect();
    // Free ports first, since a new listener may need one of them.
    listeners.retain(|address, listener| {
        listener.is_ok() && enabled.iter().any(|config| config.address() == *address)
    });
    for config in enabled {
        match listeners.get(&config.address()) {
            Some(Ok(listener)) => {
                let options = &listener.options;
                options
                    .decrypt_tls
                    .store(config.tls_mitm, Ordering::Relaxed);
                if let Ok(mut protocol) = options.protocol.lock() {
                    *protocol = config.protocol;
                }
            }
            _ => {
                let listener = Listener::start(config).map_err(|error| match error.kind() {
                    io::ErrorKind::AddrInUse => "another program uses this port".to_string(),
                    io::ErrorKind::PermissionDenied => {
                        "ports below 1024 need administrator rights".to_string()
                    }
                    io::ErrorKind::AddrNotAvailable => {
                        "this computer does not have this address".to_string()
                    }
                    _ => error.to_string(),
                });
                listeners.insert(config.address(), listener);
            }
        }
    }
}

impl Listener {
    fn start(config: &ProxyListenerConfig) -> io::Result<Self> {
        let ip: IpAddr = config.bind_address.trim().parse().map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "this is not an IP address")
        })?;
        let socket = TcpListener::bind((ip, config.bind_port))?;
        let address = socket.local_addr()?;
        let options = Arc::new(Options {
            running: AtomicBool::new(true),
            decrypt_tls: AtomicBool::new(config.tls_mitm),
            protocol: Mutex::new(config.protocol),
        });
        let shared = options.clone();
        let thread = thread::spawn(move || accept(&socket, &shared));
        Ok(Self {
            options,
            thread: Some(thread),
            address,
        })
    }
}

impl Drop for Listener {
    /// Returns when the port is free again.
    fn drop(&mut self) {
        self.options.running.store(false, Ordering::Relaxed);
        // The thread waits for a connection, so give it one.
        let mut address = self.address;
        if address.ip().is_unspecified() {
            address.set_ip(match address {
                SocketAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
                SocketAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
            });
        }
        let woken = TcpStream::connect_timeout(&address, Duration::from_millis(500)).is_ok();
        if let (true, Some(thread)) = (woken, self.thread.take()) {
            let _ = thread.join();
        }
    }
}

fn accept(socket: &TcpListener, options: &Arc<Options>) {
    for client in socket.incoming() {
        if !options.running.load(Ordering::Relaxed) {
            return;
        }
        match client {
            Ok(client) => {
                let options = options.clone();
                thread::spawn(move || handle_client(client, &options));
            }
            Err(error) => {
                eprintln!("[AJProxy] Could not accept a connection: {error}");
                // Happens when no more files can be opened. Do not spin.
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn handle_client(client: TcpStream, options: &Options) {
    let _ = client.set_read_timeout(Some(Duration::from_secs(120)));
    if !starts_with(&client, b"CONNECT ") {
        handler::serve(BufReader::new(Stream::Plain(client)), None);
        return;
    }
    // Without a buffer, so that nothing sent after the head gets lost.
    let mut reader = BufReader::with_capacity(1, client);
    if let Ok(Some(head)) = read_head(&mut reader) {
        let authority = head.split_whitespace().nth(1).unwrap_or_default();
        let decrypt = options.decrypt_tls.load(Ordering::Relaxed);
        let protocol = options
            .protocol
            .lock()
            .map(|protocol| *protocol)
            .unwrap_or_default();
        tunnel::handle_connect(reader.into_inner(), authority, decrypt, protocol);
    }
}

/// Checks the first bytes of a connection without consuming them.
fn starts_with(stream: &TcpStream, prefix: &[u8]) -> bool {
    let mut buf = vec![0; prefix.len()];
    loop {
        match stream.peek(&mut buf) {
            Ok(read) if read > 0 && prefix.starts_with(&buf[..read]) => {
                if read == prefix.len() {
                    return true;
                }
                // The rest is still on its way.
                thread::sleep(Duration::from_millis(5));
            }
            _ => return false,
        }
    }
}

/// The address other devices reach this computer at. Nothing is sent, the
/// system only picks a route.
pub fn get_local_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect("8.8.8.8:80")?;
            socket.local_addr()
        })
        .map_or_else(|_| "127.0.0.1".into(), |address| address.ip().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taken_ports_are_reported_and_freed_ones_reusable() {
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut config = ProxyListenerConfig {
            bind_port: other.local_addr().unwrap().port(),
            ..Default::default()
        };
        assert_eq!(state(&config), State::Off);
        sync_listeners(std::slice::from_ref(&config));
        assert_eq!(
            state(&config),
            State::Failed("another program uses this port".into())
        );

        drop(other);
        sync_listeners(std::slice::from_ref(&config));
        assert_eq!(state(&config), State::Running);
        // Not even with address reuse may a second program share the port.
        assert!(TcpListener::bind(config.address()).is_err());

        config.enabled = false;
        sync_listeners(std::slice::from_ref(&config));
        assert_eq!(state(&config), State::Off);
        // A program that another test starts can hold the port for a moment.
        let is_free = (0..50).any(|_| {
            thread::sleep(Duration::from_millis(10));
            TcpListener::bind(config.address()).is_ok()
        });
        assert!(is_free);

        config.enabled = true;
        config.bind_address = "256.1.1.1".into();
        sync_listeners(std::slice::from_ref(&config));
        assert_eq!(
            state(&config),
            State::Failed("this is not an IP address".into())
        );
        sync_listeners(&[]);
    }
}
