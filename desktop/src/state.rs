//! Application state shared by the UI commands and the network tasks.
//!
//! Everything secret lives in [`Node`], which only exists while the app is
//! unlocked. On disk there are only encrypted files:
//!
//! ```text
//! <data dir>/vault.pipvault   engine state (keys, contacts, messages)
//! <data dir>/mesh.pipvault    packets we carry for others
//! <data dir>/files/<id>.bin   attachments
//! <data dir>/config.json      non-secret switches (LAN on/off, Tor on/off)
//! <data dir>/tor/             Tor state (onion service key, directory cache)
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use pippop_core::envelope::Packet;
use pippop_core::mesh::{MeshMessage, PeerId, Router, RouterConfig};
use pippop_core::util::unix_now;
use pippop_core::vault::{KdfParams, VaultKey};
use pippop_core::{Engine, Event, Outcome, RemovedMessage};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, mpsc};

pub const EVENT_CHANNEL: &str = "pippop://event";
pub const STATUS_CHANNEL: &str = "pippop://status";
pub const REMOVED_CHANNEL: &str = "pippop://removed";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub lan: bool,
    pub tor: bool,
    /// Tor bridge lines (WebTunnel or obfs4) for networks that block Tor.
    /// Empty = connect to Tor directly.
    #[serde(default)]
    pub bridges: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            lan: true,
            tor: true,
            bridges: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerKind {
    Lan,
    Tor,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct NetStatus {
    pub lan_peers: usize,
    pub tor_peers: usize,
    /// off | starting | bootstrapping | blocked | ready | error
    pub tor: String,
    pub tor_detail: String,
    pub onion: Option<String>,
    /// Increases with every change, so the UI can drop stale snapshots.
    pub seq: u64,
}

pub struct Node {
    pub engine: Engine,
    pub router: Router,
    pub key: VaultKey,
    pub dirty: bool,
}

struct PeerHandle {
    tx: mpsc::Sender<Vec<u8>>,
    kind: PeerKind,
    label: String,
}

pub struct Shared {
    pub app: AppHandle,
    pub data_dir: PathBuf,
    pub node: Mutex<Option<Node>>,
    peers: std::sync::Mutex<HashMap<PeerId, PeerHandle>>,
    next_peer: AtomicU64,
    pub status: std::sync::Mutex<NetStatus>,
    pub config: std::sync::Mutex<Config>,
    pub tasks: std::sync::Mutex<Vec<tauri::async_runtime::JoinHandle<()>>>,
    /// Bumped to close every open connection (lock, settings change).
    pub shutdown: tokio::sync::watch::Sender<u64>,
    /// The session's Tor client and onion service, once started.
    pub tor: Mutex<Option<Arc<crate::net::tor::TorInstance>>>,
    /// Our link nonce while Tor links are allowed; `None` turns incoming
    /// onion connections away (Tor switched off or app locked).
    pub tor_accepting: std::sync::Mutex<Option<crate::net::Nonce>>,
}

pub type Sends = Vec<(PeerId, MeshMessage)>;

impl Shared {
    pub fn new(app: AppHandle, data_dir: PathBuf) -> Arc<Self> {
        let config = std::fs::read(data_dir.join("config.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Arc::new(Self {
            app,
            data_dir,
            node: Mutex::new(None),
            peers: Default::default(),
            next_peer: AtomicU64::new(1),
            status: std::sync::Mutex::new(NetStatus {
                tor: "off".into(),
                ..Default::default()
            }),
            config: std::sync::Mutex::new(config),
            tasks: Default::default(),
            shutdown: tokio::sync::watch::channel(0).0,
            tor: Mutex::new(None),
            tor_accepting: std::sync::Mutex::new(None),
        })
    }

    pub fn vault_path(&self) -> PathBuf {
        self.data_dir.join("vault.pipvault")
    }

    fn mesh_path(&self) -> PathBuf {
        self.data_dir.join("mesh.pipvault")
    }

    pub fn files_dir(&self) -> PathBuf {
        self.data_dir.join("files")
    }

    pub fn save_config(&self) {
        let cfg = self.config.lock().unwrap().clone();
        let _ = write_atomic(
            &self.data_dir.join("config.json"),
            &serde_json::to_vec_pretty(&cfg).unwrap(),
        );
    }

    // ───────────────────────────── account ─────────────────────────────

    pub fn has_account(&self) -> bool {
        self.vault_path().exists()
    }

    pub async fn create_account(&self, passphrase: &str) -> Result<(), String> {
        if self.has_account() {
            return Err("Bu cihazda zaten bir hesap var.".into());
        }
        let key = VaultKey::create(passphrase, KdfParams::DEFAULT).map_err(|e| e.to_string())?;
        let node = Node {
            engine: Engine::new(),
            router: Router::new(RouterConfig::default()),
            key,
            dirty: true,
        };
        self.save(&node)?;
        *self.node.lock().await = Some(node);
        Ok(())
    }

    pub async fn unlock(&self, passphrase: &str) -> Result<(), String> {
        let file = std::fs::read(self.vault_path()).map_err(|e| e.to_string())?;
        let passphrase = passphrase.to_owned();
        // Argon2 is deliberately slow; keep it off the async workers.
        let (key, plain) =
            tokio::task::spawn_blocking(move || VaultKey::unlock(&passphrase, &file))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|_| "Parola yanlış.".to_string())?;
        let engine = Engine::import_state(&plain).map_err(|e| e.to_string())?;
        let mut router = Router::new(RouterConfig::default());
        if let Ok(mesh) = std::fs::read(self.mesh_path())
            && let Ok(plain) = key.open(&mesh)
            && let Ok(packets) = serde_json::from_slice::<Vec<Packet>>(&plain)
        {
            router.import_packets(packets, unix_now());
        }
        *self.node.lock().await = Some(Node {
            engine,
            router,
            key,
            dirty: false,
        });
        Ok(())
    }

    pub fn save(&self, node: &Node) -> Result<(), String> {
        std::fs::create_dir_all(&self.data_dir).map_err(|e| e.to_string())?;
        let state = node.engine.export_state();
        let sealed = node.key.seal(&state).map_err(|e| e.to_string())?;
        write_atomic(&self.vault_path(), &sealed).map_err(|e| e.to_string())?;
        let packets = serde_json::to_vec(&node.router.export_packets()).unwrap();
        let sealed = node.key.seal(&packets).map_err(|e| e.to_string())?;
        write_atomic(&self.mesh_path(), &sealed).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn save_if_dirty(&self) {
        let mut guard = self.node.lock().await;
        if let Some(node) = guard.as_mut()
            && node.dirty
            && self.save(node).is_ok()
        {
            node.dirty = false;
        }
    }

    /// Stop discovery, Tor and every open connection.
    pub fn stop_network(&self) {
        *self.tor_accepting.lock().unwrap() = None;
        for t in self.tasks.lock().unwrap().drain(..) {
            t.abort();
        }
        self.shutdown.send_modify(|v| *v += 1);
        self.peers.lock().unwrap().clear();
    }

    /// Save, forget all keys, drop every connection.
    pub async fn lock(&self) {
        self.stop_network();
        let mut guard = self.node.lock().await;
        if let Some(node) = guard.as_ref() {
            let _ = self.save(node);
        }
        *guard = None;
        let mut st = self.status.lock().unwrap();
        *st = NetStatus {
            tor: "off".into(),
            seq: st.seq + 1,
            ..Default::default()
        };
    }

    // ─────────────────────────── attachments ───────────────────────────

    pub fn file_path(&self, attachment_id: &str) -> Option<PathBuf> {
        // Never trust an id as a path: exactly 32 hex characters.
        (attachment_id.len() == 32 && attachment_id.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| self.files_dir().join(format!("{attachment_id}.bin")))
    }

    pub fn store_file(&self, node: &Node, attachment_id: &str, data: &[u8]) {
        if let Some(path) = self.file_path(attachment_id)
            && let Ok(sealed) = node.key.seal(data)
        {
            let _ = std::fs::create_dir_all(self.files_dir());
            let _ = write_atomic(&path, &sealed);
        }
    }

    pub fn load_file(&self, node: &Node, attachment_id: &str) -> Option<Vec<u8>> {
        let sealed = std::fs::read(self.file_path(attachment_id)?).ok()?;
        node.key.open(&sealed).ok().map(|z| z.to_vec())
    }

    pub fn remove_files(&self, removed: &[RemovedMessage]) {
        for r in removed {
            if let Some(id) = &r.attachment_id
                && let Some(path) = self.file_path(id)
            {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    // ─────────────────────────── mesh plumbing ───────────────────────────

    /// Hand packets created by the engine to the router; returns what to send.
    pub fn originate(node: &mut Node, packets: Vec<Packet>, sends: &mut Sends) {
        let now = unix_now();
        for p in packets {
            sends.extend(node.router.originate(p, now).send);
        }
        node.dirty = true;
    }

    /// Apply an engine outcome: store finished files, forward replies,
    /// collect UI events.
    pub fn apply_outcome(
        &self,
        node: &mut Node,
        outcome: Outcome,
        sends: &mut Sends,
    ) -> Vec<Event> {
        for e in &outcome.events {
            if let Event::AttachmentComplete {
                attachment_id,
                data,
                ..
            } = e
            {
                self.store_file(node, attachment_id, data);
            }
        }
        Self::originate(node, outcome.outgoing, sends);
        node.dirty = true;
        outcome.events
    }

    pub fn emit_events(&self, events: &[Event]) {
        for e in events {
            let _ = self.app.emit(EVENT_CHANNEL, e);
        }
    }

    pub fn emit_status(&self) {
        let peers = self.peers.lock().unwrap();
        let mut st = self.status.lock().unwrap();
        st.lan_peers = peers.values().filter(|p| p.kind == PeerKind::Lan).count();
        st.tor_peers = peers.values().filter(|p| p.kind == PeerKind::Tor).count();
        st.seq += 1;
        // Emit while still holding the lock so updates leave in order.
        let _ = self.app.emit(STATUS_CHANNEL, st.clone());
    }

    pub fn dispatch(&self, sends: Sends) {
        let peers = self.peers.lock().unwrap();
        for (peer, msg) in sends {
            if let Some(h) = peers.get(&peer) {
                // A full queue means a slow link; the Have/Want exchange
                // repairs anything dropped here on the next contact.
                let _ = h.tx.try_send(msg.to_bytes());
            }
        }
    }

    /// Register a fresh connection; returns its id and outgoing queue.
    pub fn add_peer(&self, kind: PeerKind, label: String) -> (PeerId, mpsc::Receiver<Vec<u8>>) {
        let id = self.next_peer.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(512);
        self.peers
            .lock()
            .unwrap()
            .insert(id, PeerHandle { tx, kind, label });
        (id, rx)
    }

    pub fn peer_count(&self) -> usize {
        self.peers.lock().unwrap().len()
    }

    pub fn has_peer_label(&self, kind: PeerKind, label: &str) -> bool {
        self.peers
            .lock()
            .unwrap()
            .values()
            .any(|p| p.kind == kind && p.label == label)
    }

    pub async fn peer_connected(&self, peer: PeerId) {
        let mut sends = Vec::new();
        if let Some(node) = self.node.lock().await.as_mut() {
            sends = node.router.connect(peer, unix_now()).send;
        }
        self.dispatch(sends);
        self.emit_status();
    }

    pub async fn peer_disconnected(&self, peer: PeerId) {
        self.peers.lock().unwrap().remove(&peer);
        if let Some(node) = self.node.lock().await.as_mut() {
            node.router.disconnect(peer);
        }
        self.emit_status();
    }

    /// A mesh message arrived from a neighbour.
    pub async fn handle_mesh(&self, peer: PeerId, msg: MeshMessage) {
        let now = unix_now();
        let mut sends = Vec::new();
        let mut events = Vec::new();
        {
            let mut guard = self.node.lock().await;
            let Some(node) = guard.as_mut() else { return };
            let out = node.router.handle(peer, msg, now);
            sends.extend(out.send);
            if !out.new_packets.is_empty() {
                node.dirty = true;
            }
            for p in out.new_packets {
                if let Some(outcome) = node.engine.receive(&p, now) {
                    events.extend(self.apply_outcome(node, outcome, &mut sends));
                }
            }
        }
        self.dispatch(sends);
        self.emit_events(&events);
    }

    /// Every couple of seconds: expire messages and packets, save.
    pub async fn housekeeping(&self) {
        let now = unix_now();
        let removed = {
            let mut guard = self.node.lock().await;
            let Some(node) = guard.as_mut() else { return };
            let removed = node.engine.purge_expired(now);
            if !removed.is_empty() {
                node.dirty = true;
            }
            if now.is_multiple_of(60) {
                node.router.expire(now);
            }
            removed
        };
        if !removed.is_empty() {
            self.remove_files(&removed);
            let _ = self.app.emit(REMOVED_CHANNEL, &removed);
        }
        self.save_if_dirty().await;
    }

    pub fn set_tor_status(&self, state: &str, detail: impl Into<String>) {
        {
            let mut st = self.status.lock().unwrap();
            st.tor = state.into();
            st.tor_detail = detail.into();
        }
        self.emit_status();
    }
}

pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}
