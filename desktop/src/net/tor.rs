//! Tor transport (embedded Arti – no separate Tor install needed).
//!
//! Each user runs an onion service; its address is published on their
//! contact card. We keep links open to every contact whose card has an
//! onion address. Neither side learns the other's IP address, and our own
//! "server" is just Tor's anonymous rendezvous – nothing else exists.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arti_client::config::TorClientConfigBuilder;
use arti_client::{TorClient, TorClientConfig};
use futures::StreamExt;
use pippop_core::util::unix_now;
use safelog::DisplayRedacted;
use tor_cell::relaycell::msg::{Connected, End};
use tor_hsservice::config::OnionServiceConfigBuilder;
use tor_proto::stream::IncomingStreamRequest;
use tor_rtcompat::PreferredRuntime;

use super::{Nonce, run_connection};
use crate::state::{PeerKind, Shared};

/// Virtual port on our onion service.
pub const ONION_PORT: u16 = 7474;
const DIAL_INTERVAL: Duration = Duration::from_secs(45);

fn config(shared: &Shared) -> Result<TorClientConfig, String> {
    let dir = shared.data_dir.join("tor");
    let mut b = TorClientConfigBuilder::from_directories(dir.join("state"), dir.join("cache"));
    // The directories live inside the user's private app-data folder; the
    // default permission checks reject some perfectly normal setups.
    b.storage().permissions().dangerously_trust_everyone();
    b.address_filter().allow_onion_addrs(true);
    b.build().map_err(|e| e.to_string())
}

pub async fn run(shared: Arc<Shared>, my_nonce: Nonce) {
    shared.set_tor_status("starting", "Tor başlatılıyor");
    let cfg = match config(&shared) {
        Ok(c) => c,
        Err(e) => return shared.set_tor_status("error", e),
    };
    let runtime = match PreferredRuntime::current() {
        Ok(r) => r,
        Err(e) => return shared.set_tor_status("error", e.to_string()),
    };
    let client = match TorClient::with_runtime(runtime)
        .config(cfg)
        .create_unbootstrapped()
    {
        Ok(c) => c,
        Err(e) => return shared.set_tor_status("error", e.to_string()),
    };

    // Launch our onion service. Its key is created on first run and kept in
    // the Tor state folder, so the address stays the same.
    let svc_cfg = match OnionServiceConfigBuilder::default()
        .nickname("pippop".parse().expect("valid nickname"))
        .build()
    {
        Ok(c) => c,
        Err(e) => return shared.set_tor_status("error", e.to_string()),
    };
    let (service, requests) = match client.launch_onion_service(svc_cfg) {
        Ok(Some(x)) => x,
        Ok(None) => return shared.set_tor_status("error", "onion service disabled"),
        Err(e) => return shared.set_tor_status("error", e.to_string()),
    };
    let onion = service
        .onion_address()
        .map(|h| h.display_unredacted().to_string());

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

    shared.set_tor_status("bootstrapping", "Tor ağına bağlanılıyor");
    if let Err(e) = client.bootstrap().await {
        return shared.set_tor_status("error", e.to_string());
    }
    shared.set_tor_status("ready", "Tor hazır");

    // Incoming: contacts connecting to our onion service.
    let in_shared = shared.clone();
    let incoming = async move {
        let mut streams = tor_hsservice::handle_rend_requests(requests);
        while let Some(req) = streams.next().await {
            let ok = matches!(req.request(), IncomingStreamRequest::Begin(b) if b.port().get() == ONION_PORT);
            if !ok {
                let _ = req.reject(End::new_misc()).await;
                continue;
            }
            let shared = in_shared.clone();
            tokio::spawn(async move {
                if let Ok(stream) = req.accept(Connected::new_empty()).await {
                    run_connection(shared, stream, PeerKind::Tor, my_nonce, None).await;
                }
            });
        }
    };

    // Outgoing: keep a link to every contact that has an onion address.
    let dial_shared = shared.clone();
    let outgoing = dial_loop(dial_shared, client, onion, my_nonce);

    tokio::select! {
        _ = incoming => {}
        _ = outgoing => {}
    }
    drop(service);
    shared.set_tor_status("error", "Tor durdu");
}

async fn dial_loop(
    shared: Arc<Shared>,
    client: Arc<TorClient<PreferredRuntime>>,
    onion: Option<String>,
    my_nonce: Nonce,
) {
    let dialing: Arc<Mutex<HashSet<String>>> = Default::default();
    loop {
        let targets = match shared.node.lock().await.as_ref() {
            Some(node) => node.engine.reachable_onions(),
            None => Vec::new(),
        };
        for (token, addr) in targets {
            let label = token.to_string();
            if Some(&addr) == onion.as_ref()
                || shared.has_peer_label(PeerKind::Tor, &label)
                || !dialing.lock().unwrap().insert(label.clone())
            {
                continue;
            }
            let client = client.clone();
            let shared = shared.clone();
            let dialing = dialing.clone();
            tokio::spawn(async move {
                let attempt = tokio::time::timeout(
                    Duration::from_secs(120),
                    client.connect((addr.as_str(), ONION_PORT)),
                )
                .await;
                if let Ok(Ok(stream)) = attempt {
                    run_connection(shared, stream, PeerKind::Tor, my_nonce, Some(label.clone()))
                        .await;
                }
                dialing.lock().unwrap().remove(&label);
            });
        }
        tokio::time::sleep(DIAL_INTERVAL).await;
    }
}
