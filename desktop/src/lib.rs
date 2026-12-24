//! PipPop – Secure Messenger: the app (Windows, macOS, Linux and iOS).
//!
//! The same code runs on the desktop (`main.rs` calls [`run`]) and on iOS,
//! where Xcode starts it through `mobile_entry_point`.

mod commands;
mod i18n;
#[cfg(target_os = "ios")]
mod ios_privacy;
mod location;
mod net;
mod security;
mod state;

use std::sync::Arc;
use std::time::Duration;

use tauri::Manager;

use state::Shared;

/// Start LAN discovery and Tor (as configured) for an unlocked account.
pub fn start_network(shared: Arc<Shared>) {
    let cfg = shared.config.lock().unwrap().clone();
    // Separate nonces: the LAN one is broadcast, so a Tor caller must not
    // learn it (it would tie our onion address to an IP on some Wi-Fi).
    let lan_nonce = net::random_nonce();
    let nonce = net::random_nonce();
    let mut tasks = shared.tasks.lock().unwrap();
    if cfg.lan {
        tasks.push(tauri::async_runtime::spawn(net::lan::run(
            shared.clone(),
            lan_nonce,
        )));
    }
    shared
        .presence_sent
        .store(0, std::sync::atomic::Ordering::Relaxed);
    if cfg.tor && !shared.tor_blocked_until_restart() {
        tasks.push(tauri::async_runtime::spawn(net::tor::run(
            shared.clone(),
            nonce,
        )));
    }
    drop(tasks);
    shared.emit_status();
}

fn data_dir(app: &tauri::App) -> std::path::PathBuf {
    let base = app
        .path()
        .app_data_dir()
        .expect("an application data directory");
    // PIPPOP_PROFILE=name runs a second, separate account on the same
    // computer (handy for trying PipPop out alone).
    match std::env::var("PIPPOP_PROFILE") {
        Ok(p)
            if !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') =>
        {
            base.join("profiles").join(p)
        }
        _ => base,
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Tor (Arti) uses rustls; pick its crypto backend explicitly.
    // (Tor relays speak TLS 1.2/1.3 without post-quantum groups anyway; our
    // own post-quantum protection lives in the message envelope.)
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init());
    // iPhone: Core Location through Tauri's plugin (see location.rs).
    #[cfg(mobile)]
    let builder = builder
        .plugin(tauri_plugin_geolocation::init())
        // "Add contact → Scan QR code" (the page drives it).
        .plugin(tauri_plugin_barcode_scanner::init())
        // pippop://add/… links: a contact's QR code read with the Camera app.
        .plugin(tauri_plugin_deep_link::init());
    builder
        .setup(|app| {
            let dir = data_dir(app);
            std::fs::create_dir_all(&dir)?;
            let shared = Shared::new(app.handle().clone(), dir);
            app.manage(shared.clone());
            #[cfg(mobile)]
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                let links = shared.clone();
                app.deep_link().on_open_url(move |event| {
                    for url in event.urls() {
                        links.offer_link(url.as_str());
                    }
                });
                if let Ok(Some(urls)) = app.deep_link().get_current() {
                    for url in urls {
                        shared.offer_link(url.as_str());
                    }
                }
            }
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    shared.housekeeping().await;
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            let shared = window.state::<Arc<Shared>>().inner().clone();
            match event {
                tauri::WindowEvent::Focused(focused) => {
                    shared
                        .in_front
                        .store(*focused, std::sync::atomic::Ordering::Relaxed);
                    // iPhone: the app is active again, take the blur away.
                    #[cfg(target_os = "ios")]
                    if *focused {
                        ios_privacy::cover(false);
                    }
                }
                tauri::WindowEvent::CloseRequested { .. } => {
                    tauri::async_runtime::block_on(shared.save_if_dirty());
                }
                // iOS: the app may be stopped any time once it leaves the
                // screen, so save now. Coming back, its connections are
                // usually dead: open them again.
                #[cfg(mobile)]
                tauri::WindowEvent::Suspended => {
                    // iPhone: blur the app before iOS takes the app
                    // switcher's picture of it.
                    #[cfg(target_os = "ios")]
                    ios_privacy::cover(true);
                    shared
                        .in_front
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                    tauri::async_runtime::block_on(shared.save_if_dirty());
                }
                #[cfg(mobile)]
                tauri::WindowEvent::Resumed => {
                    #[cfg(target_os = "ios")]
                    ios_privacy::cover(false);
                    shared
                        .in_front
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                    tauri::async_runtime::spawn(async move {
                        if shared.node.lock().await.is_some() {
                            shared.stop_network();
                            shared.set_tor_status("off", "");
                            start_network(shared);
                        }
                    });
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::status,
            commands::create_account,
            commands::unlock,
            commands::lock,
            commands::profile,
            commands::contacts,
            commands::add_contact,
            commands::contact_action,
            commands::conversations,
            commands::messages,
            commands::send_text,
            commands::send_file,
            commands::attachment_data,
            commands::save_attachment,
            commands::groups,
            commands::group_invites,
            commands::answer_group_invite,
            commands::create_group,
            commands::update_group,
            commands::leave_group,
            commands::set_timer,
            commands::delete_message,
            commands::clear_conversation,
            commands::unlock_archive,
            commands::set_config,
            commands::receipts_enabled,
            commands::set_presence,
            commands::export_backup,
            commands::pick_backup,
            commands::restore_backup,
            commands::restore_words,
            commands::recovery_words,
            commands::set_panic_password,
            commands::clear_panic_password,
            commands::wipe_everything,
            commands::password_strength,
            commands::touch,
            commands::screen_captured,
            commands::set_screen_guard,
            commands::set_notify,
            commands::notify_permission,
            commands::current_location,
            commands::open_map,
            commands::report_contact,
            commands::support_email,
            commands::set_security,
            commands::set_theme,
            commands::set_receipts,
            commands::set_lang,
            commands::send_picked,
            commands::open_view_once,
            commands::send_voice,
            commands::set_voice_mask,
            commands::conversation_action,
            commands::take_pending_card,
            commands::allow_capture,
        ])
        .run(tauri::generate_context!())
        .expect("error while running PipPop");
}
