//! Transports. Every link – LAN TCP or a Tor stream – speaks the same tiny
//! protocol:
//!
//! ```text
//! hello  = "PIPPOP\0\x02" || instance nonce (16 bytes, random per app run)
//! frame  = length (u32, big endian) || MeshMessage bytes
//! ```
//!
//! The payloads are already sealed end-to-end, so transports only move
//! opaque bytes. Tor additionally hides both ends' IP addresses.

pub mod lan;
pub mod tor;

use std::sync::Arc;
use std::time::Duration;

use pippop_core::mesh::MeshMessage;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::state::{PeerKind, Shared};

const MAGIC: &[u8; 8] = b"PIPPOP\0\x02";
const MAX_FRAME: usize = 256 * 1024;
/// The hello is 24 bytes: a real peer answers at once (Tor adds a few
/// seconds). Short, so silent connections cannot hold the queue.
const HANDSHAKE_TIMEOUT_LAN: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT_TOR: Duration = Duration::from_secs(20);
/// Close a link that has been silent this long (the other side sends
/// nothing when it has nothing new, so this is generous).
const IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Upper bounds on simultaneous links, separately for the local network and
/// Tor and for links others opened to us and ones we opened. Each link gets
/// its own spam budget in the router, so without a cap one machine could
/// open thousands of links and multiply its share; and with one shared cap,
/// strangers could fill it and keep our contacts out.
const MAX_INBOUND: usize = 16;
const MAX_OUTBOUND: usize = 32;
/// Connections still in the hello exchange, per transport; stops a flood of
/// half-open connections from piling up (and one transport's flood from
/// blocking the other).
static LAN_HANDSHAKES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
static TOR_HANDSHAKES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
/// Links we dial, separately per transport, so beacons on the local network
/// cannot use up the places our Tor dials to contacts need. A LAN dial takes
/// its place before it connects (see `lan::listen`).
pub static LAN_DIALS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
pub static TOR_DIALS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);
/// The rest of a frame must arrive within this time once its length came.
const FRAME_TIMEOUT: Duration = Duration::from_secs(60);
/// A frame that cannot be written out within this time means the other side
/// stopped reading: the link is closed.
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);

/// Everything a connection needs to know about where it came from.
pub struct Link {
    pub kind: PeerKind,
    /// LAN: the address and the nonce from the beacon; Tor: the contact
    /// token. `None` for connections others opened to us.
    pub label: Option<String>,
    /// The router's spam budgets are kept per source (see
    /// `Router::connect_from`).
    pub source: String,
    /// The nonce the other side must say in its hello (LAN dials).
    pub expect_nonce: Option<Nonce>,
    /// The network generation the link was started in; a link that only
    /// gets through after the network was stopped is closed at once.
    pub generation: u64,
    /// A place in the dial queue, taken before connecting.
    pub permit: Option<tokio::sync::SemaphorePermit<'static>>,
}

pub type Nonce = [u8; 16];

pub fn random_nonce() -> Nonce {
    let mut n = [0u8; 16];
    getrandom::fill(&mut n).expect("os rng");
    n
}

pub fn hex(n: &[u8]) -> String {
    n.iter().map(|b| format!("{b:02x}")).collect()
}

/// Exchange hellos; returns the other side's instance nonce.
async fn handshake<S>(stream: &mut S, my_nonce: &Nonce) -> std::io::Result<Nonce>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut hello = Vec::with_capacity(24);
    hello.extend_from_slice(MAGIC);
    hello.extend_from_slice(my_nonce);
    stream.write_all(&hello).await?;
    stream.flush().await?;
    let mut theirs = [0u8; 24];
    stream.read_exact(&mut theirs).await?;
    if &theirs[..8] != MAGIC {
        return Err(std::io::Error::other("not a PipPop peer"));
    }
    Ok(theirs[8..].try_into().unwrap())
}

/// Drive one connection until it closes. The label lets callers avoid
/// duplicate links (LAN: address and instance nonce; Tor: the contact token).
pub async fn run_connection<S>(shared: Arc<Shared>, mut stream: S, my_nonce: Nonce, link: Link)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let Link {
        kind,
        label,
        source,
        expect_nonce,
        generation,
        permit,
    } = link;
    let mut shutdown = shared.shutdown.subscribe();
    if *shutdown.borrow_and_update() != generation {
        return;
    }
    // Links we dial (to a known contact or a beacon) have a label already.
    let inbound = label.is_none();
    let permit = match permit {
        Some(p) => p,
        None => {
            let queue = match (inbound, kind) {
                (false, PeerKind::Lan) => &LAN_DIALS,
                (false, PeerKind::Tor) => &TOR_DIALS,
                (true, PeerKind::Lan) => &LAN_HANDSHAKES,
                (true, PeerKind::Tor) => &TOR_HANDSHAKES,
            };
            let Ok(p) = queue.try_acquire() else {
                return;
            };
            p
        }
    };
    let timeout = match kind {
        PeerKind::Lan => HANDSHAKE_TIMEOUT_LAN,
        PeerKind::Tor => HANDSHAKE_TIMEOUT_TOR,
    };
    let their_nonce = match tokio::time::timeout(timeout, handshake(&mut stream, &my_nonce)).await {
        Ok(Ok(n)) => n,
        _ => return,
    };
    drop(permit);
    if their_nonce == my_nonce {
        return; // talking to ourselves
    }
    // A beacon names the nonce; the one who answers must be that instance.
    if expect_nonce.is_some_and(|n| n != their_nonce) {
        return;
    }
    if *shutdown.borrow_and_update() != generation {
        return;
    }
    let label = label.unwrap_or_else(|| format!("{source}/{}", hex(&their_nonce)));
    let limit = if inbound { MAX_INBOUND } else { MAX_OUTBOUND };
    let Some((peer, mut rx, queued)) = shared.try_add_peer(kind, label, source, inbound, limit)
    else {
        return;
    };
    let (mut reader, mut writer) = tokio::io::split(stream);

    let mut writer_task = tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            let len = (frame.len() as u32).to_be_bytes();
            let write = async {
                writer.write_all(&len).await?;
                writer.write_all(&frame).await?;
                writer.flush().await
            };
            let ok = matches!(tokio::time::timeout(WRITE_TIMEOUT, write).await, Ok(Ok(())));
            queued.fetch_sub(frame.len(), std::sync::atomic::Ordering::Relaxed);
            if !ok {
                break;
            }
        }
    });

    shared.peer_connected(peer).await;

    let mut buf = Vec::new();
    loop {
        let mut len = [0u8; 4];
        tokio::select! {
            r = tokio::time::timeout(IDLE_TIMEOUT, reader.read_exact(&mut len)) => {
                if !matches!(r, Ok(Ok(_))) {
                    break;
                }
            }
            _ = shutdown.changed() => break,
            // The other side stopped reading what we send.
            _ = &mut writer_task => break,
        }
        let len = u32::from_be_bytes(len) as usize;
        if len == 0 || len > MAX_FRAME {
            break;
        }
        buf.resize(len, 0);
        tokio::select! {
            r = tokio::time::timeout(FRAME_TIMEOUT, reader.read_exact(&mut buf)) => {
                if !matches!(r, Ok(Ok(_))) {
                    break;
                }
            }
            _ = shutdown.changed() => break,
        }
        let Ok(msg) = MeshMessage::from_bytes(&buf) else {
            break;
        };
        shared.handle_mesh(peer, msg).await;
    }
    writer_task.abort();
    shared.peer_disconnected(peer).await;
}
