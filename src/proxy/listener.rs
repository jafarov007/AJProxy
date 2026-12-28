use std::collections::HashMap;
use std::io::{BufReader};
use std::net::{TcpListener, TcpStream, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::models::ProxyListenerConfig;
use crate::net::{connection::Stream, message::read_head};
use crate::proxy::{handler, tunnel};
pub use crate::proxy::store::*;

lazy_static::lazy_static! {
    static ref ACTIVE_LISTENERS: Mutex<HashMap<String, Arc<AtomicBool>>> = Mutex::new(HashMap::new());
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
        if let Some(flag) = listeners.get(&addr) {
            return flag.load(Ordering::Relaxed);
        }
    }
    false
}

#[allow(dead_code)]
pub fn start_proxy_server(host: String, port: u16) {
    let addr = format!("{}:{}", host, port);
    let _ = start_single_listener(&addr);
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
            desired_map.insert(addr.clone(), true);
            used_ports.insert(cfg.bind_port, addr);
        }
    }

    // Second pass: register other valid IP addresses if port not already taken by 0.0.0.0
    for cfg in configs {
        let trimmed_ip = cfg.bind_address.trim();
        if cfg.enabled && trimmed_ip != "0.0.0.0" && trimmed_ip.parse::<std::net::IpAddr>().is_ok() {
            let addr = format!("{}:{}", trimmed_ip, cfg.bind_port);
            if !used_ports.contains_key(&cfg.bind_port) {
                desired_map.insert(addr.clone(), true);
                used_ports.insert(cfg.bind_port, addr);
            }
        }
    }

    // 2. Stop listeners that are no longer desired and wake up thread to free socket immediately
    let current_keys: Vec<String> = listeners.keys().cloned().collect();
    for addr in current_keys {
        if !desired_map.contains_key(&addr) {
            if let Some(flag) = listeners.remove(&addr) {
                flag.store(false, Ordering::Relaxed);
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
    for addr in desired_map.keys() {
        if !listeners.contains_key(addr) {
            let running_flag = Arc::new(AtomicBool::new(true));
            match start_listener_thread(addr.clone(), running_flag.clone()) {
                Ok(_) => {
                    listeners.insert(addr.clone(), running_flag);
                    println!("[AJProxy Engine] Dynamically started proxy listener on http://{}", addr);
                }
                Err(e) => {
                    eprintln!("[AJProxy Engine] Failed to bind proxy listener on {}: {}", addr, e);
                }
            }
        }
    }
}

#[allow(dead_code)]
pub fn start_single_listener(addr: &str) -> std::io::Result<()> {
    let mut listeners = ACTIVE_LISTENERS.lock().unwrap();
    if listeners.contains_key(addr) {
        return Ok(());
    }

    let running_flag = Arc::new(AtomicBool::new(true));
    start_listener_thread(addr.to_string(), running_flag.clone())?;
    listeners.insert(addr.to_string(), running_flag);
    Ok(())
}

fn create_reuse_listener(addr_str: &str) -> std::io::Result<TcpListener> {
    use socket2::{Socket, Domain, Type, Protocol};
    let addr: SocketAddr = addr_str.parse().map_err(|e| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("Invalid address {}: {}", addr_str, e))
    })?;

    let domain = if addr.is_ipv4() { Domain::IPV4 } else { Domain::IPV6 };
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

fn start_listener_thread(addr: String, running_flag: Arc<AtomicBool>) -> std::io::Result<()> {
    let listener = create_reuse_listener(&addr)?;
    println!("[AJProxy Engine] Listening socket active on http://{}", addr);

    thread::spawn(move || {
        for stream in listener.incoming() {
            if !running_flag.load(Ordering::Relaxed) {
                break;
            }
            match stream {
                Ok(client_stream) => {
                    if !running_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    thread::spawn(move || {
                        handle_client(client_stream);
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

fn handle_client(client: TcpStream) {
    let _ = client.set_read_timeout(Some(Duration::from_secs(120)));
    if !starts_with(&client, b"CONNECT ") {
        handler::serve(BufReader::new(Stream::Plain(client)), None);
        return;
    }
    // Without a buffer, so that nothing sent after the head gets lost.
    let mut reader = BufReader::with_capacity(1, client);
    if let Ok(Some(head)) = read_head(&mut reader) {
        let authority = head.split_whitespace().nth(1).unwrap_or_default();
        tunnel::handle_connect(reader.into_inner(), authority);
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
