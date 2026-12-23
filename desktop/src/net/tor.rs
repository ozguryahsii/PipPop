//! Tor transport (embedded Arti – no separate Tor install needed).
//!
//! Each user runs an onion service; its address is published on their
//! contact card. We keep links open to every contact whose card has an
//! onion address. Neither side learns the other's IP address, and our own
//! "server" is just Tor's anonymous rendezvous – nothing else exists.

use crate::i18n::t;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arti_client::config::pt::TransportConfigBuilder;
use arti_client::config::{BridgeConfigBuilder, CfgPath, TorClientConfigBuilder};
use arti_client::{TorClient, TorClientConfig};
use futures::StreamExt;
use pippop_core::MyPresence;
use pippop_core::util::unix_now;
use safelog::DisplayRedacted;
use tor_cell::relaycell::msg::{Connected, End};
use tor_hsservice::config::OnionServiceConfigBuilder;
use tor_proto::stream::IncomingStreamRequest;
use tor_rtcompat::PreferredRuntime;

use super::{Link, Nonce, TOR_DIALS, run_connection};
use crate::state::{PeerKind, Shared};

/// Virtual port on our onion service.
pub const ONION_PORT: u16 = 7474;
const DIAL_INTERVAL: Duration = Duration::from_secs(45);
/// Connecting normally takes well under a minute.
const SLOW_BOOTSTRAP: Duration = Duration::from_secs(120);

/// Transports the bundled `lyrebird` helper speaks.
const PT_PROTOCOLS: [&str; 2] = ["webtunnel", "obfs4"];

/// Checks and normalises bridge lines pasted by the user (one per line, with
/// or without the leading `Bridge` word, as Tor's website and bot give them).
pub fn parse_bridges(text: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        let line = line.strip_prefix("Bridge ").unwrap_or(line).trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let transport = line.split_whitespace().next().unwrap_or_default();
        if !PT_PROTOCOLS.contains(&transport) {
            return Err(if crate::i18n::en() {
                format!(
                    "Unsupported bridge type: \"{transport}\". Use a WebTunnel or obfs4 bridge."
                )
            } else {
                format!(
                    "Desteklenmeyen köprü türü: \"{transport}\". WebTunnel veya obfs4 köprüsü kullan."
                )
            });
        }
        line.parse::<BridgeConfigBuilder>().map_err(|e| {
            format!(
                "{}: {e}",
                t("Köprü satırı okunamadı", "Couldn't read the bridge line")
            )
        })?;
        out.push(line.to_owned());
    }
    Ok(out)
}

/// The pluggable-transport helper shipped next to the app's executable.
fn lyrebird_path() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let name = if cfg!(windows) {
        "lyrebird.exe"
    } else {
        "lyrebird"
    };
    let path = exe.parent()?.join(name);
    path.is_file().then_some(path)
}

fn config(shared: &Shared) -> Result<TorClientConfig, String> {
    let dir = shared.data_dir.join("tor");
    let mut b = TorClientConfigBuilder::from_directories(dir.join("state"), dir.join("cache"));
    // The directories live inside the user's private app-data folder; the
    // default permission checks reject some perfectly normal setups.
    b.storage().permissions().dangerously_trust_everyone();
    b.address_filter().allow_onion_addrs(true);

    let bridges = shared.config.lock().unwrap().bridges.clone();
    // iOS apps may not start helper programs, and the bridge helper is one.
    if cfg!(target_os = "ios") && !bridges.is_empty() {
        return Err(t(
            "iPhone'da Tor köprüleri henüz desteklenmiyor. Ayarlar → Ağ'dan köprüleri sil.",
            "Tor bridges aren't supported on iPhone yet. Remove them in Settings → Network.",
        ));
    }
    if !bridges.is_empty() {
        let helper = lyrebird_path().ok_or_else(|| {
            t(
                "Köprü yardımcı programı (lyrebird) bulunamadı",
                "Bridge helper (lyrebird) not found",
            )
        })?;
        for line in &bridges {
            let bridge: BridgeConfigBuilder = line.parse().map_err(|e| format!("{e}"))?;
            b.bridges().bridges().push(bridge);
        }
        let mut transport = TransportConfigBuilder::default();
        transport
            .protocols(
                PT_PROTOCOLS
                    .iter()
                    .map(|p| p.parse().expect("valid transport name"))
                    .collect(),
            )
            .path(CfgPath::new_literal(helper))
            .run_on_startup(false);
        b.bridges().transports().push(transport);
    }
    b.build().map_err(|e| e.to_string())
}

/// The Tor client and our onion service live for the whole app session.
///
/// Arti keeps background tasks (and the lock on its state folder) alive after
/// a client is dropped, so a second client in the same process could never
/// launch the onion service again. Settings changes therefore reconfigure
/// this one instance instead of replacing it.
pub struct TorInstance {
    client: Arc<TorClient<PreferredRuntime>>,
    onion: Option<String>,
    _service: Arc<tor_hsservice::RunningOnionService>,
}

type Launched = Option<(
    Arc<tor_hsservice::RunningOnionService>,
    futures::stream::BoxStream<'static, tor_hsservice::RendRequest>,
)>;

/// The two launch calls return different stream types; box them.
fn boxed<S>(o: Option<(Arc<tor_hsservice::RunningOnionService>, S)>) -> Launched
where
    S: futures::Stream<Item = tor_hsservice::RendRequest> + Send + 'static,
{
    o.map(|(s, r)| (s, futures::StreamExt::boxed(r)))
}

/// Creates the Tor instance on first use, or applies the current settings
/// (bridges) to the running one.
async fn instance(shared: &Arc<Shared>) -> Result<Arc<TorInstance>, String> {
    let cfg = config(shared)?;
    let mut slot = shared.tor.lock().await;
    if let Some(existing) = slot.as_ref() {
        existing
            .client
            .reconfigure(&cfg, arti_client::config::Reconfigure::AllOrNothing)
            .map_err(|e| {
                format!(
                    "{} ({e})",
                    t(
                        "Yeni Tor ayarı uygulanamadı, uygulamayı yeniden başlat",
                        "Couldn't apply the new Tor setting; restart the app"
                    )
                )
            })?;
        return Ok(existing.clone());
    }

    // After "delete everything" the old Tor folder (with the old onion key)
    // could not be removed while Tor was running; remove it now.
    let marker = shared.data_dir.join(crate::state::TOR_WIPE_MARKER);
    if marker.exists() {
        let _ = std::fs::remove_dir_all(shared.data_dir.join("tor"));
        let _ = std::fs::remove_file(&marker);
    }

    let runtime = PreferredRuntime::current().map_err(|e| e.to_string())?;
    let client = TorClient::with_runtime(runtime)
        .config(cfg)
        .create_unbootstrapped()
        .map_err(|e| e.to_string())?;

    // Our onion service. Its key is created on first run and kept in the Tor
    // state folder, so the address stays the same.
    let svc_cfg = OnionServiceConfigBuilder::default()
        .nickname("pippop".parse().expect("valid nickname"))
        // One caller cannot open many streams on one circuit to hold our
        // handshake places.
        .max_concurrent_streams_per_circuit(4)
        .build()
        .map_err(|e| e.to_string())?;
    // Accounts made (or restored) from recovery words derive the onion key
    // from the same seed, so restoring brings back the same address. Arti
    // refuses to overwrite a stored key; then the stored one is used.
    let seed_key = match shared.node.lock().await.as_ref() {
        Some(node) => node.engine.onion_secret(),
        None => None,
    };
    let launched = match seed_key {
        Some(secret) => {
            let kp = tor_llcrypto::pk::ed25519::Keypair::from(&*secret);
            let expanded = tor_llcrypto::pk::ed25519::ExpandedKeypair::from(&kp);
            match client.launch_onion_service_with_hsid(
                svc_cfg.clone(),
                tor_hscrypto::pk::HsIdKeypair::from(expanded),
            ) {
                Ok(s) => Ok(boxed(s)),
                Err(_) => client.launch_onion_service(svc_cfg).map(boxed),
            }
        }
        None => client.launch_onion_service(svc_cfg).map(boxed),
    };
    let (service, requests) = launched
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "onion service disabled".to_string())?;
    let onion = service
        .onion_address()
        .map(|h| h.display_unredacted().to_string());

    // Incoming: contacts connecting to our onion service. This loop lives as
    // long as the service; while Tor is switched off (or the app is locked)
    // it turns every request away.
    let in_shared = shared.clone();
    tauri::async_runtime::spawn(async move {
        let mut streams = tor_hsservice::handle_rend_requests(requests);
        while let Some(req) = streams.next().await {
            let nonce = *in_shared.tor_accepting.lock().unwrap();
            let port_ok = matches!(req.request(),
                IncomingStreamRequest::Begin(b) if b.port().get() == ONION_PORT);
            // While invisible, nobody may knock: an answered connection
            // would show that the app is running.
            let invisible = in_shared
                .node
                .lock()
                .await
                .as_ref()
                .is_some_and(|n| n.engine.settings.presence == MyPresence::Invisible);
            let Some(nonce) = nonce.filter(|_| port_ok && !invisible) else {
                let _ = req.reject(End::new_misc()).await;
                continue;
            };
            let shared = in_shared.clone();
            let generation = *shared.shutdown.borrow();
            tokio::spawn(async move {
                if let Ok(stream) = req.accept(Connected::new_empty()).await {
                    // Callers are anonymous: they share one spam budget.
                    let link = Link {
                        kind: PeerKind::Tor,
                        label: None,
                        source: "tor-in".into(),
                        expect_nonce: None,
                        generation,
                        permit: None,
                    };
                    run_connection(shared, stream, nonce, link).await;
                }
            });
        }
    });

    // Connect to the Tor network once, in the background, for the whole
    // session (a cancelled bootstrap cannot be restarted in Arti).
    let boot_client = client.clone();
    let boot_shared = shared.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = boot_client.bootstrap().await {
            boot_shared.set_tor_status(
                "error",
                format!(
                    "{} ({e})",
                    t(
                        "Tor ağına bağlanılamadı; uygulamayı yeniden başlat",
                        "Couldn't connect to Tor; restart the app"
                    )
                ),
            );
        }
    });

    let inst = Arc::new(TorInstance {
        client,
        onion,
        _service: service,
    });
    *slot = Some(inst.clone());
    Ok(inst)
}

pub async fn run(shared: Arc<Shared>, my_nonce: Nonce) {
    shared.set_tor_status("starting", t("Tor başlatılıyor", "Starting Tor"));
    let tor = match instance(&shared).await {
        Ok(t) => t,
        Err(e) => return shared.set_tor_status("error", e),
    };
    let onion = tor.onion.clone();

    // Put the address on our card and tell our contacts.
    {
        let mut sends = Vec::new();
        if let Some(node) = shared.node.lock().await.as_mut()
            && let Ok(packets) = node.engine.set_onion(onion.clone(), unix_now())
        {
            Shared::originate(node, packets, &mut sends);
        }
        shared.dispatch(sends);
        shared.status.lock().unwrap().onion = onion.clone();
    }

    let via_bridge = !shared.config.lock().unwrap().bridges.is_empty();
    let label = if via_bridge {
        t(
            "Tor ağına köprü üzerinden bağlanılıyor",
            "Connecting to Tor through a bridge",
        )
    } else {
        t("Tor ağına bağlanılıyor", "Connecting to Tor")
    };
    // Follow Arti's own progress reports until it can carry traffic.
    let mut events = tor.client.bootstrap_events();
    let started = std::time::Instant::now();
    loop {
        let progress = tor.client.bootstrap_status();
        if progress.ready_for_traffic() {
            break;
        }
        let pct = progress.as_frac() * 100.0;
        let mut detail = if crate::i18n::en() {
            format!("{label} ({pct:.0}%)")
        } else {
            format!("{label} (%{pct:.0})")
        };
        // Arti does not always notice a censored network (dropped packets
        // just look slow), so a long wait counts as "probably blocked" too.
        let blocked = progress.blocked().is_some() || started.elapsed() > SLOW_BOOTSTRAP;
        if blocked {
            detail.push_str(&if via_bridge {
                t(
                    " – köprüye ulaşılamıyor, Ayarlar'dan başka bir köprü dene",
                    " – the bridge can't be reached; try another bridge in Settings",
                )
            } else {
                t(
                    " – Tor bu ağda engelleniyor olabilir, Ayarlar'dan WebTunnel köprüsü ekle",
                    " – Tor may be blocked on this network; add a WebTunnel bridge in Settings",
                )
            });
        }
        shared.set_tor_status(if blocked { "blocked" } else { "bootstrapping" }, detail);
        // Wake on progress, or every 15 s to re-check the "slow" rule.
        let next = tokio::time::timeout(Duration::from_secs(15), events.next()).await;
        if let Ok(None) = next {
            return shared.set_tor_status("error", t("Tor durdu", "Tor stopped"));
        }
    }
    *shared.tor_accepting.lock().unwrap() = Some(my_nonce);
    shared.set_tor_status("ready", t("Tor hazır", "Tor ready"));

    // Outgoing: keep a link to every contact that has an onion address.
    dial_loop(shared, tor.client.clone(), onion, my_nonce).await;
}

async fn dial_loop(
    shared: Arc<Shared>,
    client: Arc<TorClient<PreferredRuntime>>,
    onion: Option<String>,
    my_nonce: Nonce,
) {
    let dialing: Arc<Mutex<HashSet<String>>> = Default::default();
    loop {
        // While invisible we dial nobody either: a call to a contact's
        // address would show the moment we are online.
        let targets = match shared.node.lock().await.as_ref() {
            Some(node) if node.engine.settings.presence != MyPresence::Invisible => {
                node.engine.reachable_onions()
            }
            _ => Vec::new(),
        };
        for (token, addr) in targets {
            let label = token.to_string();
            if Some(&addr) == onion.as_ref()
                || shared.has_peer_label(PeerKind::Tor, &label)
                || !dialing.lock().unwrap().insert(label.clone())
            {
                continue;
            }
            // A few dials at once; the rest wait for the next round.
            let Ok(permit) = TOR_DIALS.try_acquire() else {
                dialing.lock().unwrap().remove(&label);
                break;
            };
            let client = client.clone();
            let shared = shared.clone();
            let dialing = dialing.clone();
            let generation = *shared.shutdown.borrow();
            tokio::spawn(async move {
                let attempt = tokio::time::timeout(
                    Duration::from_secs(120),
                    client.connect((addr.as_str(), ONION_PORT)),
                )
                .await;
                if let Ok(Ok(stream)) = attempt {
                    let link = Link {
                        kind: PeerKind::Tor,
                        label: Some(label.clone()),
                        source: format!("tor:{label}"),
                        expect_nonce: None,
                        generation,
                        permit: Some(permit),
                    };
                    run_connection(shared, stream, my_nonce, link).await;
                }
                dialing.lock().unwrap().remove(&label);
            });
        }
        tokio::time::sleep(DIAL_INTERVAL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::parse_bridges;

    const WEBTUNNEL: &str = "webtunnel [2001:db8:3a5d:cbb5:b0bb:a7f3:c9ea:58e7]:443 \
        9F8AB6ABDD1C5E0B33DE16F0F4B41E1B9BC3D2C8 url=https://example.com/abcdef ver=0.0.1";
    const OBFS4: &str = "obfs4 192.0.2.55:38114 316E643333645F6D79216558614D3931657A5F5F \
        cert=YXJlIGZyZXF1ZW50bHkgZnVsbCBvZiBsaXR0bGUgbWVzc2FnZXMgeW91IGNhbiBmaW5kLg iat-mode=0";

    #[test]
    fn accepts_webtunnel_and_obfs4_lines() {
        let text = format!("Bridge {WEBTUNNEL}\n\n  {OBFS4}  \n# comment\n");
        let parsed = parse_bridges(&text).unwrap();
        assert_eq!(parsed, vec![WEBTUNNEL.to_string(), OBFS4.to_string()]);
    }

    #[test]
    fn empty_means_no_bridges() {
        assert!(parse_bridges("  \n").unwrap().is_empty());
    }

    #[test]
    fn rejects_unsupported_or_broken_lines() {
        assert!(
            parse_bridges("snowflake 192.0.2.3:80 2B280B23E1107BB62ABFC40DDCC8824814F80A72")
                .is_err()
        );
        assert!(parse_bridges("webtunnel not-an-address").is_err());
        assert!(parse_bridges("merhaba").is_err());
    }
}
