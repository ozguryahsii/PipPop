//! Application state shared by the UI commands and the network tasks.
//!
//! Everything secret lives in [`Node`], which only exists while the app is
//! unlocked. On disk there are only encrypted files:
//!
//! ```text
//! <data dir>/vault.pipvault   engine state (keys, contacts, messages)
//! <data dir>/mesh.pipvault    packets we carry for others
//! <data dir>/settings.pipvault  settings that would give something away
//!                               (Tor bridges)
//! <data dir>/files/<id>.bin   attachments
//! <data dir>/guard.pipvault   panic password check (random if none is set)
//! <data dir>/config.json      non-secret switches (LAN on/off, Tor on/off)
//! <data dir>/tor/             Tor state (onion service key, directory cache)
//! ```
//!
//! `guard.pipvault` always exists and always costs one Argon2 run to check,
//! so whether a panic password is set cannot be told from the files or from
//! how long unlocking takes.

use crate::i18n::t;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use pippop_core::envelope::Packet;
use pippop_core::mesh::{MeshMessage, PeerId, Router, RouterConfig};
use pippop_core::util::unix_now;
use pippop_core::vault::{KdfParams, VaultKey};
use pippop_core::{Engine, Event, Outcome, RemovedMessage};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, mpsc};

/// What `settings.pipvault` holds.
#[derive(Serialize, Deserialize, Default)]
struct SecretSettings {
    #[serde(default)]
    bridges: Vec<String>,
}

/// What `mesh.pipvault` holds: carried packets and the ids already seen.
#[derive(Serialize, Deserialize)]
struct MeshFile {
    packets: Vec<Packet>,
    #[serde(default)]
    seen: Vec<([u8; 16], u64)>,
}

/// The mesh file is binary (postcard) since 0.7.1; before that it was JSON,
/// several times larger.
const MESH_MAGIC: &[u8] = b"PIPMESH1";
/// Other people's packets are saved at most this often (our own state is
/// saved at once; the packets are a cache that the mesh refills).
const MESH_SAVE_EVERY: u64 = 60;
/// Bytes that may wait in one link's outgoing queue; beyond that, frames
/// are dropped (the Have/Want exchange repairs it on the next contact).
const MAX_QUEUED_BYTES: usize = 8 * 1024 * 1024;

fn encode_mesh(file: &MeshFile) -> Vec<u8> {
    let mut out = MESH_MAGIC.to_vec();
    out.extend(postcard::to_stdvec(file).unwrap_or_default());
    out
}

fn decode_mesh(plain: &[u8]) -> Option<MeshFile> {
    if let Some(rest) = plain.strip_prefix(MESH_MAGIC) {
        return postcard::from_bytes(rest).ok();
    }
    // Before 0.5.0 the file held only the packets.
    serde_json::from_slice::<MeshFile>(plain)
        .or_else(|_| {
            serde_json::from_slice::<Vec<Packet>>(plain).map(|packets| MeshFile {
                packets,
                seen: Vec::new(),
            })
        })
        .ok()
}

pub const EVENT_CHANNEL: &str = "pippop://event";
pub const STATUS_CHANNEL: &str = "pippop://status";
pub const REMOVED_CHANNEL: &str = "pippop://removed";
/// The screen locked itself after being idle.
pub const LOCKED_CHANNEL: &str = "pippop://locked";

/// Written when "delete everything" ran while Tor was running and its folder
/// (with the old onion key) could not be removed yet.
/// Lives inside the Tor folder, which is removed with it.
pub const TOR_WIPE_MARKER: &str = "tor/reset";
/// What the panic guard file holds when a panic password is set.
const PANIC_MARK: &[u8; 16] = b"pippop-panic-v1\0";
/// Shorter than `PRESENCE_TTL_SECS`, so a dot stays green while we are on.
const PRESENCE_EVERY_SECS: u64 = 240;
const BACKUP_FORMAT: &str = "pippop-backup";
const BACKUP_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Backup {
    format: String,
    version: u32,
    created_at: u64,
    /// Engine state (keys, contacts, groups, messages), base64.
    engine: String,
    /// Attachment id → contents, base64. Empty when files were left out.
    #[serde(default)]
    files: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub lan: bool,
    pub tor: bool,
    /// Tor bridge lines (WebTunnel or obfs4) for networks that block Tor.
    /// Empty = connect to Tor directly. Kept in `settings.pipvault`, never
    /// in `config.json` (before 0.5.0 they were; read once to move them).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bridges: Vec<String>,
    /// Lock the screen after this many idle minutes (0 = never).
    #[serde(default = "default_auto_lock")]
    pub auto_lock_mins: u32,
    /// Delete everything after this many wrong passwords in a row (0 = off).
    #[serde(default)]
    pub wipe_after: u32,
    /// Blur the window while it is in the background.
    #[serde(default)]
    pub blur: bool,
    /// "dark" (default), "light" or "system". Kept outside the vault so the
    /// lock screen uses it too.
    #[serde(default = "default_theme")]
    pub theme: String,
    /// "tr" or "en"; empty until chosen (the window then follows the
    /// system language).
    #[serde(default)]
    pub lang: String,
    /// New-message notifications: "off", "generic" (only "New message",
    /// the default) or "sender" (who wrote it). The text itself is never
    /// shown: a notification can be read on a locked screen.
    #[serde(default = "default_notify")]
    pub notify: String,
    /// "Hide my voice": voice messages are sent as a robot voice.
    #[serde(default = "default_true")]
    pub voice_mask: bool,
}

fn default_true() -> bool {
    true
}

fn default_notify() -> String {
    "generic".into()
}

fn default_theme() -> String {
    "dark".into()
}

fn default_auto_lock() -> u32 {
    5
}

impl Default for Config {
    fn default() -> Self {
        Self {
            lan: true,
            tor: true,
            bridges: Vec::new(),
            auto_lock_mins: default_auto_lock(),
            wipe_after: 0,
            blur: false,
            theme: default_theme(),
            lang: String::new(),
            notify: default_notify(),
            voice_mask: true,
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
    /// When the mesh packets were last written to disk.
    pub mesh_saved_at: u64,
}

struct PeerHandle {
    tx: mpsc::Sender<Vec<u8>>,
    /// Bytes waiting in `tx` (the writer subtracts what it sent).
    queued: Arc<AtomicUsize>,
    kind: PeerKind,
    label: String,
    /// Where the link comes from, for the router's spam budgets.
    source: String,
    /// They connected to us (rather than we to them).
    inbound: bool,
}

pub struct Shared {
    pub app: AppHandle,
    pub data_dir: PathBuf,
    pub node: Mutex<Option<Node>>,
    peers: std::sync::Mutex<HashMap<PeerId, PeerHandle>>,
    lan_haves: std::sync::Mutex<HashMap<PeerId, Vec<[u8; 16]>>>,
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
    /// Backup file chosen in the restore dialog (paths never come from the
    /// window).
    pub picked_backup: std::sync::Mutex<Option<PathBuf>>,
    /// Password checks run one at a time, so parallel guesses cannot slip
    /// past the wrong-password counter.
    attempt_lock: Mutex<()>,
    /// When we last told our contacts our status (0 = announce soon).
    pub presence_sent: AtomicU64,
    /// Screen lock: the app keeps running (receiving and relaying messages)
    /// but shows nothing and accepts no command until the password is
    /// entered again. The full lock (🔒) forgets the keys instead.
    pub screen_locked: AtomicBool,
    /// Last user activity, for the automatic screen lock.
    pub last_active: AtomicU64,
    /// The window is in front (desktop: focused; iPhone: on screen).
    /// Notifications are shown only while it is not.
    pub in_front: AtomicBool,
    /// A contact card from a pippop:// link (QR code read with the camera
    /// app), waiting for the user to confirm adding it.
    pub pending_card: std::sync::Mutex<Option<String>>,
    /// The account was just made: its recovery words may be screenshotted
    /// once (see `allow_capture`).
    pub fresh_account: AtomicBool,
}

/// Result of a password check.
enum Checked {
    Account(VaultKey, zeroize::Zeroizing<Vec<u8>>),
    Panic,
}

pub type Sends = Vec<(PeerId, MeshMessage)>;

/// Fisher–Yates shuffle with the operating system's randomness.
fn shuffle<T>(items: &mut [T]) {
    for i in (1..items.len()).rev() {
        let mut b = [0u8; 8];
        let _ = getrandom::fill(&mut b);
        let j = (u64::from_le_bytes(b) % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}

impl Shared {
    pub fn new(app: AppHandle, data_dir: PathBuf) -> Arc<Self> {
        let config: Config = std::fs::read(data_dir.join("config.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        crate::i18n::set(&config.lang);
        let shared = Arc::new(Self {
            app,
            data_dir,
            node: Mutex::new(None),
            peers: Default::default(),
            lan_haves: Default::default(),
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
            picked_backup: std::sync::Mutex::new(None),
            attempt_lock: Mutex::new(()),
            presence_sent: AtomicU64::new(0),
            screen_locked: AtomicBool::new(false),
            last_active: AtomicU64::new(unix_now()),
            in_front: AtomicBool::new(true),
            pending_card: std::sync::Mutex::new(None),
            fresh_account: AtomicBool::new(false),
        });
        if !shared.guard_path().exists() {
            let _ = shared.write_decoy_guard();
        }
        shared
    }

    fn guard_path(&self) -> PathBuf {
        self.data_dir.join("guard.pipvault")
    }

    fn write_decoy_guard(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.data_dir).map_err(|e| e.to_string())?;
        let blob = pippop_core::vault::decoy(PANIC_MARK.len(), KdfParams::DEFAULT)
            .map_err(|e| e.to_string())?;
        write_in_place(&self.guard_path(), &blob).map_err(|e| e.to_string())
    }

    /// Rewrite the guard file with its own bytes, so its dates move with
    /// the vault's and do not show when a panic password was set.
    fn touch_guard(&self) {
        if let Ok(bytes) = std::fs::read(self.guard_path()) {
            let _ = write_in_place(&self.guard_path(), &bytes);
        }
    }

    pub fn vault_path(&self) -> PathBuf {
        self.data_dir.join("vault.pipvault")
    }

    fn mesh_path(&self) -> PathBuf {
        self.data_dir.join("mesh.pipvault")
    }

    fn settings_path(&self) -> PathBuf {
        self.data_dir.join("settings.pipvault")
    }

    pub fn files_dir(&self) -> PathBuf {
        self.data_dir.join("files")
    }

    pub fn save_config(&self) {
        let mut cfg = self.config.lock().unwrap().clone();
        cfg.bridges.clear();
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
            return Err(t(
                "Bu cihazda zaten bir hesap var.",
                "There is already an account on this device.",
            ));
        }
        self.install(Engine::new(), passphrase).await
    }

    async fn install(&self, engine: Engine, passphrase: &str) -> Result<(), String> {
        let key = VaultKey::create(passphrase, KdfParams::DEFAULT).map_err(|e| e.to_string())?;
        let node = Node {
            engine,
            router: Router::new(RouterConfig::default()),
            key,
            dirty: true,
            mesh_saved_at: 0,
        };
        self.save(&node)?;
        *self.node.lock().await = Some(node);
        self.screen_locked.store(false, Ordering::Relaxed);
        self.touch();
        Ok(())
    }

    /// Seconds before the next password may be tried (0 = now).
    pub fn wait_secs(&self) -> u64 {
        crate::security::Attempts::load(&self.data_dir).wait_secs(unix_now())
    }

    /// Every password entry goes through here: the wait after wrong
    /// passwords, the optional wipe after too many, and (at the lock screen
    /// only) the panic password.
    async fn attempt(&self, passphrase: &str, allow_panic: bool) -> Result<Checked, String> {
        use crate::security::{Attempts, wait_text};
        let _one_at_a_time = self.attempt_lock.lock().await;
        let now = unix_now();
        let mut attempts = Attempts::load(&self.data_dir);
        let wait = attempts.wait_secs(now);
        if wait > 0 {
            return Err(wait_text(wait));
        }
        // Count the try as wrong before checking it: closing the app while
        // Argon2 runs must not give a free guess. A right password clears it.
        let before = attempts.clone();
        attempts.record_failure(now);
        attempts.save(&self.data_dir);
        let vault = std::fs::read(self.vault_path()).map_err(|e| e.to_string())?;
        let guard = std::fs::read(self.guard_path()).unwrap_or_default();
        // Both checks always run, side by side, so the time is the same
        // whether or not a panic password is set.
        let (p1, p2) = (passphrase.to_owned(), passphrase.to_owned());
        let real = tokio::task::spawn_blocking(move || VaultKey::unlock(&p1, &vault));
        let panic = tokio::task::spawn_blocking(move || {
            VaultKey::unlock(&p2, &guard).is_ok_and(|(_, plain)| plain.as_slice() == PANIC_MARK)
        });
        let real = real.await.map_err(|e| e.to_string())?;
        let panic = panic.await.map_err(|e| e.to_string())?;
        match real {
            Ok((key, plain)) => {
                Attempts::clear(&self.data_dir);
                Ok(Checked::Account(key, plain))
            }
            Err(_) if panic && allow_panic => {
                before.save(&self.data_dir);
                Ok(Checked::Panic)
            }
            Err(_) => {
                let wipe_after = self.config.lock().unwrap().wipe_after;
                if wipe_after > 0 && attempts.failures >= wipe_after {
                    self.wipe().await;
                    return Err(t("Parola yanlış.", "Wrong password."));
                }
                attempts.save(&self.data_dir);
                let wait = attempts.wait_secs(now);
                let mut msg = if wait > 0 {
                    wait_text(wait)
                } else {
                    t("Parola yanlış.", "Wrong password.")
                };
                if wipe_after > 0 {
                    let left = wipe_after - attempts.failures;
                    if left <= 3 {
                        msg.push_str(&if crate::i18n::en() {
                            format!(
                                " Warning: after {left} more wrong password(s), all PipPop data on this device will be deleted."
                            )
                        } else {
                            format!(
                                " Dikkat: {left} yanlış denemeden sonra bu cihazdaki tüm PipPop verileri silinecek."
                            )
                        });
                    }
                }
                Err(msg)
            }
        }
    }

    /// Checks the account password (for settings that ask for it).
    pub async fn check_password(&self, passphrase: &str) -> Result<(), String> {
        match self.attempt(passphrase, false).await? {
            Checked::Account(..) => Ok(()),
            Checked::Panic => Err(t("Parola yanlış.", "Wrong password.")),
        }
    }

    /// Checks the password that opens the archived chats. Returns `true`
    /// when the panic password was given instead (the archive is then
    /// emptied by the caller, without a word).
    pub async fn check_archive_password(&self, passphrase: &str) -> Result<bool, String> {
        Ok(matches!(
            self.attempt(passphrase, true).await?,
            Checked::Panic
        ))
    }

    /// Unlock with the account password (from the full lock or the screen
    /// lock). The panic password instead wipes everything and opens a new,
    /// empty account with it, without a word. Returns whether networking
    /// must be started (it keeps running under the screen lock).
    pub async fn unlock(&self, passphrase: &str) -> Result<bool, String> {
        let (key, plain) = match self.attempt(passphrase, true).await? {
            Checked::Account(key, plain) => (key, plain),
            Checked::Panic => {
                // The new, empty account keeps how the app looked and was
                // set up: a changed theme or language would give the wipe
                // away.
                let mut keep = self.config.lock().unwrap().clone();
                keep.bridges.clear();
                self.wipe().await;
                let lang = keep.lang.clone();
                *self.config.lock().unwrap() = keep;
                crate::i18n::set(&lang);
                self.save_config();
                self.create_account(passphrase).await?;
                return Ok(true);
            }
        };
        self.touch();
        if self.node.lock().await.is_some() {
            self.screen_locked.store(false, Ordering::Relaxed);
            return Ok(false);
        }
        let engine = Engine::import_state(&plain).map_err(|e| e.to_string())?;
        let mut router = Router::new(RouterConfig::default());
        // Our own undelivered messages must survive the import even if the
        // app was closed for longer than packets live.
        router.set_pinned(engine.undelivered_packets());
        if let Ok(mesh) = std::fs::read(self.mesh_path())
            && let Ok(plain) = key.open(&mesh)
            && let Some(file) = decode_mesh(&plain)
        {
            router.import_seen(file.seen, unix_now());
            router.import_packets(file.packets, unix_now());
        }
        let mut dirty = false;
        match std::fs::read(self.settings_path()) {
            Ok(sealed) => {
                if let Ok(plain) = key.open(&sealed)
                    && let Ok(secret) = serde_json::from_slice::<SecretSettings>(&plain)
                {
                    self.config.lock().unwrap().bridges = secret.bridges;
                }
            }
            // First start after 0.5.0: move the bridges out of config.json.
            Err(_) => {
                dirty = true;
                self.save_config();
            }
        }
        *self.node.lock().await = Some(Node {
            engine,
            router,
            key,
            dirty,
            mesh_saved_at: unix_now(),
        });
        Ok(true)
    }

    pub fn touch(&self) {
        self.last_active.store(unix_now(), Ordering::Relaxed);
    }

    pub fn is_screen_locked(&self) -> bool {
        self.screen_locked.load(Ordering::Relaxed)
    }

    pub fn save(&self, node: &Node) -> Result<(), String> {
        self.save_parts(node, true)
    }

    fn save_parts(&self, node: &Node, with_mesh: bool) -> Result<(), String> {
        std::fs::create_dir_all(&self.data_dir).map_err(|e| e.to_string())?;
        let state = node.engine.export_state();
        let sealed = node.key.seal(&state).map_err(|e| e.to_string())?;
        write_atomic(&self.vault_path(), &sealed).map_err(|e| e.to_string())?;
        self.touch_guard();
        if with_mesh {
            let packets = zeroize::Zeroizing::new(encode_mesh(&MeshFile {
                packets: node.router.export_packets(),
                seen: node.router.export_seen(),
            }));
            let sealed = node.key.seal(&packets).map_err(|e| e.to_string())?;
            write_atomic(&self.mesh_path(), &sealed).map_err(|e| e.to_string())?;
        }
        let secret = serde_json::to_vec(&SecretSettings {
            bridges: self.config.lock().unwrap().bridges.clone(),
        })
        .unwrap();
        let sealed = node.key.seal(&secret).map_err(|e| e.to_string())?;
        write_atomic(&self.settings_path(), &sealed).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn save_if_dirty(&self) {
        let mut guard = self.node.lock().await;
        if let Some(node) = guard.as_mut()
            && node.dirty
        {
            let now = unix_now();
            let with_mesh = now.saturating_sub(node.mesh_saved_at) >= MESH_SAVE_EVERY;
            if self.save_parts(node, with_mesh).is_ok() {
                node.dirty = false;
                if with_mesh {
                    node.mesh_saved_at = now;
                }
            }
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
        self.screen_locked.store(false, Ordering::Relaxed);
        self.stop_network();
        let mut guard = self.node.lock().await;
        if let Some(node) = guard.as_ref() {
            let _ = self.save(node);
        }
        *guard = None;
        // The bridges come back from the vault at the next unlock.
        self.config.lock().unwrap().bridges.clear();
        let mut st = self.status.lock().unwrap();
        *st = NetStatus {
            tor: "off".into(),
            seq: st.seq + 1,
            ..Default::default()
        };
    }

    // ───────────────────────── panic & wipe ─────────────────────────

    /// Set the panic password (`Some`) or remove it (`None`).
    pub fn set_panic(&self, panic: Option<&str>) -> Result<(), String> {
        match panic {
            Some(p) => {
                let key = VaultKey::create(p, KdfParams::DEFAULT).map_err(|e| e.to_string())?;
                let blob = key.seal(PANIC_MARK).map_err(|e| e.to_string())?;
                write_in_place(&self.guard_path(), &blob).map_err(|e| e.to_string())
            }
            None => self.write_decoy_guard(),
        }
    }

    /// Delete every trace of the account on this device. Afterwards the
    /// device looks like PipPop was just installed.
    pub async fn wipe(&self) {
        self.stop_network();
        *self.node.lock().await = None;
        for path in [self.vault_path(), self.mesh_path(), self.settings_path()] {
            // Overwrite before deleting (best effort; SSDs may keep copies).
            if let Ok(meta) = std::fs::metadata(&path) {
                let mut noise = vec![0u8; meta.len() as usize];
                let _ = pippop_core::util::fill_random(&mut noise);
                let _ = std::fs::write(&path, &noise);
            }
            let _ = std::fs::remove_file(&path);
        }
        let _ = std::fs::remove_dir_all(self.files_dir());
        // On iPhone, saved files and backups go to Documents/PipPop (seen in
        // the Files app): they go too.
        #[cfg(target_os = "ios")]
        {
            use tauri::Manager;
            if let Ok(docs) = self.app.path().document_dir() {
                let _ = std::fs::remove_dir_all(docs.join("PipPop"));
            }
        }
        let _ = std::fs::remove_file(self.data_dir.join("config.json"));
        *self.config.lock().unwrap() = Config::default();
        crate::i18n::set("");
        if self.tor.lock().await.is_some() {
            // Tor is running in this process and holds its folder; it is
            // removed on the next start, and Tor stays off until then.
            // The onion key can go right away.
            let _ = std::fs::remove_dir_all(self.data_dir.join("tor/state/keystore"));
            let _ = std::fs::write(self.data_dir.join(TOR_WIPE_MARKER), b"");
        } else {
            let _ = std::fs::remove_dir_all(self.data_dir.join("tor"));
        }
        let _ = self.write_decoy_guard();
        crate::security::Attempts::clear(&self.data_dir);
        self.screen_locked.store(false, Ordering::Relaxed);
        let mut st = self.status.lock().unwrap();
        *st = NetStatus {
            tor: "off".into(),
            seq: st.seq + 1,
            ..Default::default()
        };
    }

    /// Tor must not start again in this process after a wipe: it would
    /// still use the old onion address.
    pub fn tor_blocked_until_restart(&self) -> bool {
        // In a fresh process the marker only means "clean up first", which
        // starting Tor does.
        let running = self.tor.try_lock().map(|t| t.is_some()).unwrap_or(true);
        running && self.data_dir.join(TOR_WIPE_MARKER).exists()
    }

    // ─────────────────────── backup & restore ───────────────────────

    /// The whole account, sealed with a separate backup password.
    pub fn export_backup(
        &self,
        node: &Node,
        backup_password: &str,
        include_files: bool,
    ) -> Result<Vec<u8>, String> {
        let mut files = std::collections::BTreeMap::new();
        if include_files && let Ok(dir) = std::fs::read_dir(self.files_dir()) {
            for entry in dir.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if let Some(id) = name.strip_suffix(".bin")
                    && !node.engine.is_view_once_file(id)
                    && let Some(data) = self.load_file(node, id)
                {
                    files.insert(id.to_owned(), pippop_core::util::b64_encode(&data));
                }
            }
        }
        let state = node.engine.export_state();
        let mut plain = Backup {
            format: BACKUP_FORMAT.into(),
            version: BACKUP_VERSION,
            created_at: unix_now(),
            engine: pippop_core::util::b64_encode(&state),
            files,
        };
        // No uncleared copy of the keys may stay behind in memory.
        let mut out = pippop_core::util::ZeroizingWriter(zeroize::Zeroizing::new(
            Vec::with_capacity(plain.engine.len() + 4096),
        ));
        let written = serde_json::to_writer(&mut out, &plain).map_err(|e| e.to_string());
        {
            use zeroize::Zeroize;
            plain.engine.zeroize();
            plain.files.values_mut().for_each(|f| f.zeroize());
        }
        written?;
        let backup = out.0;
        let key =
            VaultKey::create(backup_password, KdfParams::DEFAULT).map_err(|e| e.to_string())?;
        key.seal(&backup).map_err(|e| e.to_string())
    }

    /// Restore a backup on a device without an account. Old encrypted
    /// sessions are replaced with new ones (reusing them would be unsafe),
    /// and contacts and groups are told so automatically.
    pub async fn restore_backup(
        &self,
        file: Vec<u8>,
        backup_password: &str,
        passphrase: &str,
    ) -> Result<(), String> {
        if self.has_account() {
            return Err(t(
                "Bu cihazda zaten bir hesap var.",
                "There is already an account on this device.",
            ));
        }
        let pw = backup_password.to_owned();
        let (_, plain) = tokio::task::spawn_blocking(move || VaultKey::unlock(&pw, &file))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|_| {
                t(
                    "Yedek parolası yanlış veya dosya bir PipPop yedeği değil.",
                    "Wrong backup password, or the file isn't a PipPop backup.",
                )
            })?;
        let backup: Backup = serde_json::from_slice(&plain)
            .ok()
            .filter(|b: &Backup| b.format == BACKUP_FORMAT && b.version == BACKUP_VERSION)
            .ok_or(t(
                "Yedek dosyası okunamadı.",
                "Couldn't read the backup file.",
            ))?;
        let state = zeroize::Zeroizing::new(
            pippop_core::util::b64_decode(&backup.engine)
                .map_err(|_| t("Yedek dosyası bozuk.", "The backup file is damaged."))?,
        );
        let mut engine = Engine::import_state(&state)
            .map_err(|_| t("Yedek dosyası bozuk.", "The backup file is damaged."))?;
        let now = unix_now();
        let packets = engine.restore_reset(now);
        let key = VaultKey::create(passphrase, KdfParams::DEFAULT).map_err(|e| e.to_string())?;
        let mut node = Node {
            engine,
            router: Router::new(RouterConfig::default()),
            key,
            dirty: true,
            mesh_saved_at: 0,
        };
        for (id, data) in &backup.files {
            if let Ok(data) = pippop_core::util::b64_decode(data) {
                self.store_file(&node, id, &data);
            }
        }
        // Queued until the first neighbour connects.
        Self::originate(&mut node, packets, &mut Vec::new());
        self.save(&node)?;
        *self.node.lock().await = Some(node);
        self.touch();
        Ok(())
    }

    /// The same identity from the 24 recovery words: same token, same Tor
    /// address. Contacts and messages are not in the words.
    pub async fn restore_words(&self, words: &str, passphrase: &str) -> Result<(), String> {
        if self.has_account() {
            return Err(t(
                "Bu cihazda zaten bir hesap var.",
                "There is already an account on this device.",
            ));
        }
        let engine = Engine::from_recovery_words(words).map_err(|_| {
            t(
                "Kurtarma kelimeleri geçersiz. 24 kelimeyi sırasıyla yaz.",
                "Invalid recovery words. Type all 24 words in order.",
            )
        })?;
        self.install(engine, passphrase).await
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
        node.router.set_pinned(node.engine.undelivered_packets());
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

    /// A pippop:// link opened the app: keep the card until the window asks
    /// for it (after unlocking), and tell the window if it is open.
    pub fn offer_link(&self, url: &str) {
        if let Some(card) = crate::commands::card_from_link(url) {
            *self.pending_card.lock().unwrap() = Some(card);
            if !self.is_screen_locked() {
                let _ = self.app.emit("pippop://add-card", ());
            }
        }
    }

    pub fn emit_events(&self, events: &[Event]) {
        // Nothing reaches the window while the screen is locked; it reloads
        // everything after unlocking.
        if self.is_screen_locked() {
            return;
        }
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
                // On the local network, announcements wait for the next
                // batch (see `flush_lan_haves`), so nobody on the same Wi-Fi
                // can tell our own new messages from ones we only pass on.
                if h.kind == PeerKind::Lan
                    && let MeshMessage::Have(ids) = &msg
                {
                    self.lan_haves
                        .lock()
                        .unwrap()
                        .entry(peer)
                        .or_default()
                        .extend(ids.iter().copied());
                    continue;
                }
                // A full queue means a slow link; the Have/Want exchange
                // repairs anything dropped here on the next contact.
                Self::enqueue(h, msg.to_bytes());
            }
        }
    }

    /// Queue a frame unless the link already has too many bytes waiting.
    fn enqueue(h: &PeerHandle, frame: Vec<u8>) {
        let len = frame.len();
        if h.queued.load(Ordering::Relaxed) + len > MAX_QUEUED_BYTES {
            return;
        }
        h.queued.fetch_add(len, Ordering::Relaxed);
        if h.tx.try_send(frame).is_err() {
            h.queued.fetch_sub(len, Ordering::Relaxed);
        }
    }

    /// Send the announcements collected for local-network neighbours, in
    /// shuffled order.
    pub fn flush_lan_haves(&self) {
        let batches = std::mem::take(&mut *self.lan_haves.lock().unwrap());
        let peers = self.peers.lock().unwrap();
        for (peer, mut ids) in batches {
            let Some(h) = peers.get(&peer) else { continue };
            ids.sort_unstable();
            ids.dedup();
            shuffle(&mut ids);
            for chunk in ids.chunks(1024) {
                Self::enqueue(h, MeshMessage::Have(chunk.to_vec()).to_bytes());
            }
        }
    }

    /// Register a fresh connection unless there are already `limit` links of
    /// this kind and direction, or a link with the same label. Returns its id
    /// and outgoing queue.
    pub fn try_add_peer(
        &self,
        kind: PeerKind,
        label: String,
        source: String,
        inbound: bool,
        limit: usize,
    ) -> Option<(PeerId, mpsc::Receiver<Vec<u8>>, Arc<AtomicUsize>)> {
        let mut peers = self.peers.lock().unwrap();
        let same = peers
            .values()
            .filter(|p| p.kind == kind && p.inbound == inbound)
            .count();
        if same >= limit || peers.values().any(|p| p.kind == kind && p.label == label) {
            return None;
        }
        let id = self.next_peer.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(512);
        let queued = Arc::new(AtomicUsize::new(0));
        peers.insert(
            id,
            PeerHandle {
                tx,
                queued: queued.clone(),
                kind,
                label,
                source,
                inbound,
            },
        );
        Some((id, rx, queued))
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
        let source = self
            .peers
            .lock()
            .unwrap()
            .get(&peer)
            .map(|h| h.source.clone());
        let Some(source) = source else { return };
        if let Some(node) = self.node.lock().await.as_mut() {
            sends = node.router.connect_from(peer, &source, unix_now()).send;
        }
        self.dispatch(sends);
        self.emit_status();
    }

    pub async fn peer_disconnected(&self, peer: PeerId) {
        self.peers.lock().unwrap().remove(&peer);
        self.lan_haves.lock().unwrap().remove(&peer);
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
        let notes;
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
            notes = self.notifications(node, &events);
        }
        self.dispatch(sends);
        self.emit_events(&events);
        self.show_notifications(notes);
    }

    /// What to tell the user about new events while the window is not in
    /// front: (title, body) pairs. Never the message text itself.
    fn notifications(&self, node: &Node, events: &[Event]) -> Vec<(String, String)> {
        let mode = self.config.lock().unwrap().notify.clone();
        if mode == "off" || self.in_front.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let mut titles: Option<Vec<pippop_core::engine::ConversationSummary>> = None;
        let mut out = Vec::new();
        for e in events {
            match e {
                // Archived and muted conversations never notify.
                Event::Message(m) if m.from.is_some() && !node.engine.is_quiet(&m.conversation) => {
                    let title = if mode == "sender" && !self.is_screen_locked() {
                        let list = titles.get_or_insert_with(|| node.engine.conversations());
                        list.iter()
                            .find(|c| c.conversation == m.conversation)
                            .map(|c| c.title.clone())
                            .unwrap_or_else(|| "PipPop".into())
                    } else {
                        "PipPop".into()
                    };
                    out.push((title, t("Yeni mesaj", "New message")));
                }
                Event::ContactRequest { .. } => {
                    out.push((
                        "PipPop".into(),
                        t("Yeni bağlantı isteği", "New contact request"),
                    ));
                }
                Event::GroupInvite(_) => {
                    out.push((
                        "PipPop".into(),
                        t("Yeni grup daveti", "New group invitation"),
                    ));
                }
                _ => {}
            }
        }
        // Many messages at once (e.g. after being offline): one notification.
        if out.len() > 1 {
            let n = out.len();
            let title = if out.iter().all(|o| o.0 == out[0].0) {
                out[0].0.clone()
            } else {
                "PipPop".into()
            };
            out = vec![(
                title,
                t(&format!("{n} yeni mesaj"), &format!("{n} new messages")),
            )];
        }
        out
    }

    fn show_notifications(&self, notes: Vec<(String, String)>) {
        use tauri_plugin_notification::NotificationExt;
        for (title, body) in notes {
            let _ = self
                .app
                .notification()
                .builder()
                .title(title)
                .body(body)
                .show();
        }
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
            // Keep (and renew) our messages until they are confirmed.
            node.router.set_pinned(node.engine.undelivered_packets());
            if now.is_multiple_of(60) {
                if node.router.renew_pinned(now) > 0 {
                    node.dirty = true;
                }
                node.router.expire(now);
            }
            removed
        };
        self.auto_lock(now);
        if !removed.is_empty() {
            self.remove_files(&removed);
            let _ = self.app.emit(REMOVED_CHANNEL, &removed);
        }
        // Status dots: announce ours a bit more often than they expire.
        let last = self.presence_sent.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= PRESENCE_EVERY_SECS {
            let mut sends = Vec::new();
            if let Some(node) = self.node.lock().await.as_mut() {
                let packets = node.engine.presence_packets(now);
                Self::originate(node, packets, &mut sends);
                self.presence_sent.store(now, Ordering::Relaxed);
            }
            self.dispatch(sends);
        }
        self.save_if_dirty().await;
    }

    fn auto_lock(&self, now: u64) {
        let mins = self.config.lock().unwrap().auto_lock_mins as u64;
        if mins == 0 || self.is_screen_locked() {
            return;
        }
        let idle = now.saturating_sub(self.last_active.load(Ordering::Relaxed));
        if idle >= mins * 60 {
            self.screen_locked.store(true, Ordering::Relaxed);
            let _ = self.app.emit(LOCKED_CHANNEL, ());
        }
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

/// Overwrite a file where it is (no rename), so its old content does not
/// stay behind in freed disk space.
fn write_in_place(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    f.write_all(data)?;
    f.set_len(data.len() as u64)?;
    f.sync_all()
}

pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}
