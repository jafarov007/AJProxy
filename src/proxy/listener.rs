use std::collections::HashMap;
use std::io::BufReader;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::models::ProxyListenerConfig;
use crate::net::{connection::Stream, message::read_head};
pub use crate::proxy::store::*;
use crate::proxy::{handler, tunnel};

lazy_static::lazy_static! {
    static ref ACTIVE_LISTENERS: Mutex<HashMap<String, Arc<Listener>>> = Mutex::new(HashMap::new());
}

/// State shared with the thread of a listener.
struct Listener {
    running: AtomicBool,
    decrypt_tls: AtomicBool,
}

pub fn get_local_ip() -> String {
    if let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = socket.local_addr() {
                return addr.ip().to_string();
            }
        }
    }
    "127.0.0.1".into()
}

pub fn is_listener_running(bind_address: &str, port: u16) -> bool {
    let addr = format!("{}:{}", bind_address, port);
    if let Ok(listeners) = ACTIVE_LISTENERS.lock() {
        if let Some(listener) = listeners.get(&addr) {
            return listener.running.load(Ordering::Relaxed);
        }
    }
    false
}

pub fn sync_listeners(configs: &[ProxyListenerConfig]) {
    let mut listeners = ACTIVE_LISTENERS.lock().unwrap();

    // 1. Identify which addresses should be running, deduplicating ports (prefer 0.0.0.0 over 127.0.0.1 on same port)
    let mut desired_map: HashMap<String, bool> = HashMap::new();
    let mut used_ports: HashMap<u16, String> = HashMap::new();

    // First pass: register valid 0.0.0.0 addresses
    for cfg in configs {
        let trimmed_ip = cfg.bind_address.trim();
        if cfg.enabled && trimmed_ip == "0.0.0.0" {
            let addr = format!("{}:{}", trimmed_ip, cfg.bind_port);
            desired_map.insert(addr.clone(), cfg.tls_mitm);
            used_ports.insert(cfg.bind_port, addr);
        }
    }

    // Second pass: register other valid IP addresses if port not already taken by 0.0.0.0
    for cfg in configs {
        let trimmed_ip = cfg.bind_address.trim();
        if cfg.enabled && trimmed_ip != "0.0.0.0" && trimmed_ip.parse::<std::net::IpAddr>().is_ok()
        {
            let addr = format!("{}:{}", trimmed_ip, cfg.bind_port);
            if !used_ports.contains_key(&cfg.bind_port) {
                desired_map.insert(addr.clone(), cfg.tls_mitm);
                used_ports.insert(cfg.bind_port, addr);
            }
        }
    }

    // 2. Stop listeners that are no longer desired and wake up thread to free socket immediately
    let current_keys: Vec<String> = listeners.keys().cloned().collect();
    for addr in current_keys {
        if !desired_map.contains_key(&addr) {
            if let Some(listener) = listeners.remove(&addr) {
                listener.running.store(false, Ordering::Relaxed);
                println!("[AJProxy Engine] Stopping proxy listener on {}", addr);

                // Send a quick dummy loopback connection to unblock listener.incoming() so OS frees the port immediately
                let target = if addr.starts_with("0.0.0.0") {
                    format!("127.0.0.1{}", &addr[7..])
                } else {
                    addr.clone()
                };

                if let Ok(target_sa) = target.parse::<SocketAddr>() {
                    let _ = TcpStream::connect_timeout(&target_sa, Duration::from_millis(50));
                }
            }
        }
    }

    // Give OS a tiny 30ms window to release port
    thread::sleep(Duration::from_millis(30));

    // 3. Start newly desired listeners
    for (addr, decrypt_tls) in &desired_map {
        if let Some(listener) = listeners.get(addr) {
            listener.decrypt_tls.store(*decrypt_tls, Ordering::Relaxed);
        } else {
            let state = Arc::new(Listener {
                running: AtomicBool::new(true),
                decrypt_tls: AtomicBool::new(*decrypt_tls),
            });
            match start_listener_thread(addr.clone(), state.clone()) {
                Ok(_) => {
                    listeners.insert(addr.clone(), state);
                    println!(
                        "[AJProxy Engine] Dynamically started proxy listener on http://{}",
                        addr
                    );
                }
                Err(e) => {
                    eprintln!(
                        "[AJProxy Engine] Failed to bind proxy listener on {}: {}",
                        addr, e
                    );
                }
            }
        }
    }
}

fn create_reuse_listener(addr_str: &str) -> std::io::Result<TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let addr: SocketAddr = addr_str.parse().map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("Invalid address {}: {}", addr_str, e),
        )
    })?;

    let domain = if addr.is_ipv4() {
        Domain::IPV4
    } else {
        Domain::IPV6
    };
    let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;

    let _ = socket.set_reuse_address(true);

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::io::AsRawFd;
        let optval: libc::c_int = 1;
        unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_REUSEPORT,
                &optval as *const _ as *const libc::c_void,
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }

    let _ = socket.set_nonblocking(false);

    socket.bind(&addr.into())?;
    socket.listen(128)?;

    Ok(socket.into())
}

fn start_listener_thread(addr: String, state: Arc<Listener>) -> std::io::Result<()> {
    let listener = create_reuse_listener(&addr)?;
    println!(
        "[AJProxy Engine] Listening socket active on http://{}",
        addr
    );

    thread::spawn(move || {
        for stream in listener.incoming() {
            if !state.running.load(Ordering::Relaxed) {
                break;
            }
            match stream {
                Ok(client_stream) => {
                    if !state.running.load(Ordering::Relaxed) {
                        break;
                    }
                    let state = state.clone();
                    thread::spawn(move || {
                        handle_client(client_stream, &state);
                    });
                }
                Err(e) => {
                    eprintln!("[AJProxy Engine] Accept error on {}: {}", addr, e);
                }
            }
        }
    });

    Ok(())
}

fn handle_client(client: TcpStream, state: &Listener) {
    let _ = client.set_read_timeout(Some(Duration::from_secs(120)));
    if !starts_with(&client, b"CONNECT ") {
        handler::serve(BufReader::new(Stream::Plain(client)), None);
        return;
    }
    // Without a buffer, so that nothing sent after the head gets lost.
    let mut reader = BufReader::with_capacity(1, client);
    if let Ok(Some(head)) = read_head(&mut reader) {
        let authority = head.split_whitespace().nth(1).unwrap_or_default();
        let decrypt = state.decrypt_tls.load(Ordering::Relaxed);
        tunnel::handle_connect(reader.into_inner(), authority, decrypt);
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
