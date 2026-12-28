//! Accepts client connections on the configured addresses.

use std::collections::HashMap;
use std::io::{self, BufReader};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::models::{Protocol, ProxyListenerConfig};
use crate::net::{connection::Stream, message::read_head};
use crate::proxy::{handler, http3, landing, transparent, tunnel};

/// The outcome for every enabled address.
static LISTENERS: LazyLock<Mutex<HashMap<String, Result<Listener, String>>>> =
    LazyLock::new(Mutex::default);

struct Listener {
    options: Arc<Options>,
    /// One for each socket.
    threads: Vec<(SocketAddr, JoinHandle<()>)>,
    /// The same for HTTP/3, if that is wanted.
    http3: Vec<http3::Listener>,
}

/// Changed while the listener is running.
struct Options {
    running: AtomicBool,
    decrypt_tls: Arc<AtomicBool>,
    protocol: Mutex<Protocol>,
    transparent: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Off,
    Running,
    Failed(String),
}

pub fn state(config: &ProxyListenerConfig) -> State {
    #[cfg(test)]
    if crate::testing::draws_pages() {
        return if config.enabled {
            State::Running
        } else {
            State::Off
        };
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
        let is_same = |config: &&&ProxyListenerConfig| config.address() == *address;
        let config = enabled.iter().find(is_same);
        let running = listener.as_ref().ok().zip(config);
        running.is_some_and(|(own, config)| {
            own.options.transparent == config.transparent
                && own.http3.is_empty() != takes_http3(config)
        })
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

fn takes_http3(config: &ProxyListenerConfig) -> bool {
    config.transparent && config.capture_http3
}

impl Listener {
    fn start(config: &ProxyListenerConfig) -> io::Result<Self> {
        let ip: IpAddr = config.bind_address.trim().parse().map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "this is not an IP address")
        })?;
        let socket = TcpListener::bind((ip, config.bind_port))?;
        let mut sockets = vec![socket];
        if config.transparent {
            sockets.extend(transparent::other_socket(ip, config.bind_port));
        }
        let options = Arc::new(Options {
            running: AtomicBool::new(true),
            decrypt_tls: Arc::new(AtomicBool::new(config.tls_mitm)),
            protocol: Mutex::new(config.protocol),
            transparent: config.transparent,
        });
        let mut http3 = vec![];
        for socket in sockets.iter().filter(|_| takes_http3(config)) {
            let own = http3::Options {
                decrypt: options.decrypt_tls.clone(),
                place: None,
                refuses_own: true,
            };
            let socket = transparent::packet_socket(socket.local_addr()?)?;
            http3.push(http3::Listener::start(socket, own)?);
        }
        let mut threads = vec![];
        for socket in sockets {
            let shared = options.clone();
            threads.push((
                socket.local_addr()?,
                thread::spawn(move || accept(&socket, &shared)),
            ));
        }
        Ok(Self {
            options,
            threads,
            http3,
        })
    }
}

impl Drop for Listener {
    /// Returns when the port is free again.
    fn drop(&mut self) {
        self.options.running.store(false, Ordering::Relaxed);
        for (mut address, thread) in self.threads.drain(..) {
            // The thread waits for a connection, so give it one.
            if address.ip().is_unspecified() {
                address.set_ip(match address {
                    SocketAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
                    SocketAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
                });
            }
            let timeout = Duration::from_millis(500);
            if TcpStream::connect_timeout(&address, timeout).is_ok() {
                let _ = thread.join();
            }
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
                crate::problems::tell("A connection could not be accepted", error);
                // Happens when no more files can be opened. Do not spin.
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn handle_client(client: TcpStream, options: &Options) {
    let _ = client.set_read_timeout(Some(Duration::from_secs(120)));
    let decrypt = options.decrypt_tls.load(Ordering::Relaxed);
    let protocol = options
        .protocol
        .lock()
        .map(|protocol| *protocol)
        .unwrap_or_default();
    if options.transparent {
        if let Some(address) = transparent::destination(&client) {
            if transparent::is_own(&client) {
                transparent::tell_about_loop(address);
                return;
            }
            tunnel::handle_redirected(client, address, decrypt, protocol);
            return;
        }
    }
    // Nobody speaks TLS to a proxy, but its page asks whether that would work.
    if starts_with(&client, &[0x16]) {
        match client.local_addr() {
            Ok(local) if decrypt => landing::serve_tls(client, &local.ip().to_string()),
            _ => {}
        }
        return;
    }
    if !starts_with(&client, b"CONNECT ") {
        handler::serve(BufReader::new(Stream::Plain(client)), None);
        return;
    }
    // Without a buffer, so that nothing sent after the head gets lost.
    let mut reader = BufReader::with_capacity(1, client);
    if let Ok(Some(head)) = read_head(&mut reader) {
        let authority = head.split_whitespace().nth(1).unwrap_or_default();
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
