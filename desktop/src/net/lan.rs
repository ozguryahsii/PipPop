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
        while let Ok((stream, _)) = listener.accept().await {
            let _ = stream.set_nodelay(true);
            tokio::spawn(run_connection(
                acc_shared.clone(),
                stream,
                PeerKind::Lan,
                my_nonce,
                None,
            ));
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

    // All three loops live in this one task, so aborting it stops them all.
    tokio::select! {
        _ = accept => {}
        _ = sender => {}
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
        if their == my_nonce || my_nonce > their || their_port == 0 {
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
