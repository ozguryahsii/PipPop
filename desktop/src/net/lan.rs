//! Local network transport: computers on the same Wi-Fi / LAN find each other
//! with a UDP broadcast beacon and connect over TCP.
//!
//! The beacon carries no identity: only a random per-run nonce and the TCP
//! port. To avoid two links between the same pair, only the side with the
//! smaller nonce dials.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

use super::{Nonce, hex, run_connection};
use crate::state::{PeerKind, Shared};

pub const BEACON_PORT: u16 = 47474;
const BEACON_MAGIC: &[u8; 8] = b"PIPBEAC1";
const BEACON_INTERVAL: Duration = Duration::from_secs(5);
/// Links one address on the local network may hold open to us.
const MAX_LINKS_PER_IP: usize = 3;

/// Addresses that belong to a local network (private ranges, link-local,
/// this computer). Anything else is not our Wi-Fi or cable network.
fn is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

/// Counts open links per address; the guard gives the place back.
struct PerIp {
    counts: Mutex<std::collections::HashMap<IpAddr, usize>>,
}

struct IpGuard<'a> {
    owner: &'a PerIp,
    ip: IpAddr,
}

impl PerIp {
    fn take(&self, ip: IpAddr) -> Option<IpGuard<'_>> {
        let mut c = self.counts.lock().unwrap();
        let n = c.entry(ip).or_default();
        if *n >= MAX_LINKS_PER_IP {
            return None;
        }
        *n += 1;
        Some(IpGuard { owner: self, ip })
    }
}

impl Drop for IpGuard<'_> {
    fn drop(&mut self) {
        let mut c = self.owner.counts.lock().unwrap();
        if let Some(n) = c.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                c.remove(&self.ip);
            }
        }
    }
}

static PER_IP: std::sync::LazyLock<PerIp> = std::sync::LazyLock::new(|| PerIp {
    counts: Mutex::new(std::collections::HashMap::new()),
});

/// Random pause between 2 and 6 seconds.
fn batch_pause() -> Duration {
    let mut b = [0u8; 2];
    let _ = getrandom::fill(&mut b);
    Duration::from_millis(2000 + u64::from(u16::from_le_bytes(b)) % 4000)
}

fn beacon_socket() -> std::io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    #[cfg(unix)]
    s.set_reuse_port(true)?;
    s.set_broadcast(true)?;
    s.set_nonblocking(true)?;
    s.bind(&SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, BEACON_PORT)).into())?;
    UdpSocket::from_std(s.into())
}

fn broadcast_targets() -> Vec<SocketAddr> {
    let mut out: Vec<SocketAddr> = vec![SocketAddr::new(
        IpAddr::V4(Ipv4Addr::BROADCAST),
        BEACON_PORT,
    )];
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for i in ifaces {
            if let if_addrs::IfAddr::V4(v4) = i.addr
                && !v4.ip.is_loopback()
                && let Some(b) = v4.broadcast
            {
                out.push(SocketAddr::new(IpAddr::V4(b), BEACON_PORT));
            }
        }
    }
    // Also reach other instances on this very computer (useful for testing
    // two profiles side by side).
    out.push(SocketAddr::new(
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        BEACON_PORT,
    ));
    out.sort();
    out.dedup();
    out
}

pub async fn run(shared: Arc<Shared>, my_nonce: Nonce) {
    let listener = match TcpListener::bind("0.0.0.0:0").await {
        Ok(l) => l,
        Err(_) => return,
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);

    // Accept incoming LAN connections.
    let acc_shared = shared.clone();
    let accept = async move {
        while let Ok((stream, addr)) = listener.accept().await {
            // Only neighbours on the local network, and a few links each.
            if !is_local(addr.ip()) {
                continue;
            }
            let Some(guard) = PER_IP.take(addr.ip()) else {
                continue;
            };
            let _ = stream.set_nodelay(true);
            let shared = acc_shared.clone();
            tokio::spawn(async move {
                run_connection(shared, stream, PeerKind::Lan, my_nonce, None).await;
                drop(guard);
            });
        }
    };

    let Ok(socket) = beacon_socket() else {
        accept.await;
        return;
    };
    let socket = Arc::new(socket);

    let mut beacon = Vec::with_capacity(26);
    beacon.extend_from_slice(BEACON_MAGIC);
    beacon.extend_from_slice(&my_nonce);
    beacon.extend_from_slice(&port.to_be_bytes());

    let send_socket = socket.clone();
    let sender = async move {
        loop {
            for target in broadcast_targets() {
                let _ = send_socket.send_to(&beacon, target).await;
            }
            tokio::time::sleep(BEACON_INTERVAL).await;
        }
    };

    // Announcements to neighbours go out in batches at random moments.
    let flush_shared = shared.clone();
    let flusher = async move {
        loop {
            tokio::time::sleep(batch_pause()).await;
            flush_shared.flush_lan_haves();
        }
    };

    // All four loops live in this one task, so aborting it stops them all.
    tokio::select! {
        _ = accept => {}
        _ = sender => {}
        _ = flusher => {}
        _ = listen(shared, socket, my_nonce) => {}
    }
}

async fn listen(shared: Arc<Shared>, socket: Arc<UdpSocket>, my_nonce: Nonce) {
    let dialing: Arc<Mutex<HashSet<Nonce>>> = Default::default();
    let mut buf = [0u8; 64];
    loop {
        let Ok((n, from)) = socket.recv_from(&mut buf).await else {
            break;
        };
        if n != 26 || &buf[..8] != BEACON_MAGIC {
            continue;
        }
        let their: Nonce = buf[8..24].try_into().unwrap();
        let their_port = u16::from_be_bytes([buf[24], buf[25]]);
        // A beacon only makes us dial a PipPop port on the local network.
        if their == my_nonce || my_nonce > their || their_port < 1024 || !is_local(from.ip()) {
            continue;
        }
        if shared.has_peer_label(PeerKind::Lan, &hex(&their))
            || !dialing.lock().unwrap().insert(their)
        {
            continue;
        }
        let shared = shared.clone();
        let dialing = dialing.clone();
        let addr = SocketAddr::new(from.ip(), their_port);
        tokio::spawn(async move {
            if let Ok(Ok(stream)) =
                tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(addr)).await
            {
                let _ = stream.set_nodelay(true);
                run_connection(shared, stream, PeerKind::Lan, my_nonce, Some(hex(&their))).await;
            }
            dialing.lock().unwrap().remove(&their);
        });
    }
}
