//! Connections that a rule of the system has sent here, although their program
//! wanted to go somewhere else and knows nothing of a proxy.
//!
//! AJProxy never changes such rules itself. It shows the commands, see
//! `rules`.

#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(not(target_os = "linux"))]
pub use others::*;

use std::net::SocketAddr;

pub mod rules;

/// Whoever caught everything has caught AJProxy as well. Each connection would
/// lead to the next one, so the first is the last.
pub fn tell_about_loop(address: SocketAddr) {
    crate::problems::tell(
        "The rule of the system also catches what AJProxy sends itself",
        format!("A connection to {address} came back and was closed. Limit the rule to a program or an interface, as the commands in Settings do."),
    );
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::fs;
    use std::io;
    use std::net::{IpAddr, Ipv6Addr, TcpListener, TcpStream, UdpSocket};
    use std::path::Path;

    use socket2::{Domain, SockRef, Socket, Type};

    /// Programs use IPv6 where they can, and rules send each kind of address
    /// to its own socket. Without IPv6 on this computer nobody misses it.
    pub fn other_socket(ip: IpAddr, port: u16) -> Option<TcpListener> {
        let other = match ip {
            IpAddr::V4(ip) if ip.is_loopback() => Ipv6Addr::LOCALHOST,
            IpAddr::V4(ip) if ip.is_unspecified() => Ipv6Addr::UNSPECIFIED,
            _ => return None,
        };
        let open = || {
            let socket = Socket::new(Domain::IPV6, Type::STREAM, None)?;
            socket.set_only_v6(true)?;
            socket.set_reuse_address(true)?;
            socket.bind(&SocketAddr::from((other, port)).into())?;
            socket.listen(128)?;
            Ok::<_, io::Error>(socket.into())
        };
        open().ok()
    }

    /// For HTTP/3. Leaves IPv4 to the other socket at the same port.
    pub fn packet_socket(address: SocketAddr) -> io::Result<UdpSocket> {
        let socket = Socket::new(Domain::for_address(address), Type::DGRAM, None)?;
        if address.is_ipv6() {
            socket.set_only_v6(true)?;
        }
        socket.bind(&address.into())?;
        Ok(socket.into())
    }

    /// Where a connection wanted to go, `None` if it wanted to come here.
    pub fn destination(client: &TcpStream) -> Option<SocketAddr> {
        let here = client.local_addr().ok()?;
        let socket = SockRef::from(client);
        let wanted = match here {
            SocketAddr::V4(_) => socket.original_dst_v4(),
            SocketAddr::V6(_) => socket.original_dst_v6(),
        };
        let wanted = wanted.ok()?.as_socket()?;
        ((wanted.ip(), wanted.port()) != (here.ip(), here.port())).then_some(wanted)
    }

    /// Whether AJProxy itself is at the other end.
    pub fn is_own(client: &TcpStream) -> bool {
        let Ok(peer) = client.peer_addr() else {
            return false;
        };
        socket_at("tcp", peer).is_some_and(is_open_here)
    }

    /// The same for a packet of UDP.
    pub fn is_own_packet(sender: SocketAddr) -> bool {
        // Senders usually have no address of their own, but a port.
        let anywhere = match sender {
            SocketAddr::V4(_) => IpAddr::from([0; 4]),
            SocketAddr::V6(_) => IpAddr::from([0; 16]),
        };
        [sender.ip(), anywhere]
            .into_iter()
            .any(|ip| socket_at("udp", (ip, sender.port()).into()).is_some_and(is_open_here))
    }

    fn is_open_here(inode: u64) -> bool {
        let name = format!("socket:[{inode}]");
        let files = fs::read_dir("/proc/self/fd")
            .into_iter()
            .flatten()
            .flatten();
        files
            .filter_map(|file| fs::read_link(file.path()).ok())
            .any(|link| link == Path::new(&name))
    }

    /// The number of the socket of this computer that has this address.
    fn socket_at(protocol: &str, address: SocketAddr) -> Option<u64> {
        let (table, ip) = match address.ip() {
            IpAddr::V4(ip) => (protocol.to_string(), ip.octets().to_vec()),
            IpAddr::V6(ip) => (format!("{protocol}6"), ip.octets().to_vec()),
        };
        // Every four bytes are a number of this computer.
        let ip: String = ip
            .as_chunks::<4>()
            .0
            .iter()
            .map(|part| format!("{:08X}", u32::from_ne_bytes(*part)))
            .collect();
        let own = format!("{ip}:{:04X}", address.port());
        let table = fs::read_to_string(format!("/proc/self/net/{table}")).ok()?;
        let line = table
            .lines()
            .find(|line| line.split_whitespace().nth(1) == Some(&own))?;
        line.split_whitespace().nth(9)?.parse().ok()
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::net::Ipv4Addr;

        #[test]
        fn own_connections_are_known_and_go_nowhere_else() {
            for ip in [
                IpAddr::from(Ipv4Addr::LOCALHOST),
                Ipv6Addr::LOCALHOST.into(),
            ] {
                let Ok(listener) = TcpListener::bind((ip, 0)) else {
                    continue;
                };
                let address = listener.local_addr().unwrap();
                let own = TcpStream::connect(address).unwrap();
                let client = listener.accept().unwrap().0;
                assert!(is_own(&client));
                assert_eq!(destination(&client), None);
                drop(own);
            }
        }

        #[test]
        fn own_packets_are_known() {
            let own = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
            let port = own.local_addr().unwrap().port();
            assert!(is_own_packet(([127, 0, 0, 1], port).into()));
            drop(own);
            assert!(!is_own_packet(([127, 0, 0, 1], port).into()));
        }

        #[test]
        fn both_kinds_of_addresses_share_a_port() {
            let first = TcpListener::bind("0.0.0.0:0").unwrap();
            let port = first.local_addr().unwrap().port();
            if TcpListener::bind("[::1]:0").is_ok() {
                let other = other_socket(Ipv4Addr::UNSPECIFIED.into(), port).unwrap();
                assert_eq!(other.local_addr().unwrap().port(), port);
            }
            assert!(other_socket("10.1.2.3".parse().unwrap(), port).is_none());
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod others {
    use super::*;
    use std::io;
    use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};

    pub fn other_socket(_: IpAddr, _: u16) -> Option<TcpListener> {
        None
    }

    pub fn packet_socket(address: SocketAddr) -> io::Result<UdpSocket> {
        UdpSocket::bind(address)
    }

    pub fn destination(_: &TcpStream) -> Option<SocketAddr> {
        None
    }

    pub fn is_own(_: &TcpStream) -> bool {
        false
    }

    pub fn is_own_packet(_: SocketAddr) -> bool {
        false
    }
}
