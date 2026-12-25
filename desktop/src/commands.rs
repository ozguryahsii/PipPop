//! Commands the UI can invoke. Every command returns a user-facing Turkish
//! error string on failure.

use crate::i18n::t;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pippop_core::engine::{ContactInfo, GroupInfo};
use pippop_core::util::unix_now;
use pippop_core::{Conversation, ConversationSummary, Error, MyPresence, StoredMessage, Token};
use qrcode::render::svg;
use qrcode::{EcLevel, QrCode};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::{DialogExt, FilePath};

use crate::state::{Config, NetStatus, Node, Sends, Shared};

type S<'a> = State<'a, Arc<Shared>>;
type R<T> = Result<T, String>;

// Files are always chosen in a dialog opened here, never named by the
// window: even a bug in the page could then not read or overwrite files.

fn into_path(p: Option<FilePath>) -> Option<std::path::PathBuf> {
    p.and_then(|p| p.into_path().ok())
}

async fn open_dialog(
    app: &AppHandle,
    filter: Option<(String, &[&str])>,
) -> Option<std::path::PathBuf> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut d = app.dialog().file();
    if let Some((name, ext)) = filter {
        d = d.add_filter(name, ext);
    }
    d.pick_file(move |p| {
        let _ = tx.send(into_path(p));
    });
    rx.await.ok().flatten()
}

/// iOS has no "save as" window that hands back a writable path. Files go
/// to the app's Documents folder instead, which the Files app shows as
/// "On My iPhone → PipPop" (see Info.ios.plist).
#[cfg(target_os = "ios")]
async fn save_dialog(
    app: &AppHandle,
    file_name: &str,
    _filter: Option<(String, &[&str])>,
) -> Option<std::path::PathBuf> {
    use tauri::Manager;
    // A folder of our own, so "delete everything" can remove what we saved.
    let dir = app.path().document_dir().ok()?.join("PipPop");
    std::fs::create_dir_all(&dir).ok()?;
    let path = std::path::Path::new(file_name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = path.extension().and_then(|s| s.to_str());
    (1..1000)
        .map(|n| {
            let name = match (n, ext) {
                (1, _) => file_name.to_owned(),
                (n, Some(e)) => format!("{stem} ({n}).{e}"),
                (n, None) => format!("{stem} ({n})"),
            };
            dir.join(name)
        })
        .find(|p| !p.exists())
}

#[cfg(not(target_os = "ios"))]
async fn save_dialog(
    app: &AppHandle,
    file_name: &str,
    filter: Option<(String, &[&str])>,
) -> Option<std::path::PathBuf> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut d = app.dialog().file().set_file_name(file_name);
    if let Some((name, ext)) = filter {
        d = d.add_filter(name, ext);
    }
    d.save_file(move |p| {
        let _ = tx.send(into_path(p));
    });
    rx.await.ok().flatten()
}

/// What a command returns when the user said no in a question it asked;
/// the page shows nothing for it.
pub const CANCELLED: &str = "cancelled";

/// Pictures we cannot decode, so cannot clean of their location data.
fn may_carry_location(mime: &str) -> bool {
    mime.starts_with("image/")
        && !matches!(
            mime,
            "image/jpeg"
                | "image/png"
                | "image/webp"
                | "image/tiff"
                | "image/gif"
                | "image/bmp"
                | "image/x-icon"
                | "image/vnd.microsoft.icon"
        )
}

async fn confirm_uncleaned_photo(app: &AppHandle) -> bool {
    use tauri_plugin_dialog::MessageDialogButtons;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .message(t(
            "Bu fotoğrafta konum bilgisi (çekildiği yer) olabilir ve PipPop bu biçimi temizleyemiyor. Yine de gönderilsin mi?",
            "This photo may contain location data (where it was taken), and PipPop can't clean this format. Send it anyway?",
        ))
        .title(t("Konum bilgisi", "Location data"))
        .buttons(MessageDialogButtons::OkCancelCustom(
            t("Yine de gönder", "Send anyway"),
            t("Vazgeç", "Cancel"),
        ))
        .show(move |ok| {
            let _ = tx.send(ok);
        });
    rx.await.unwrap_or(false)
}

/// Only the last part of a name someone else chose for their file.
fn safe_file_name(name: &str) -> String {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim()
        .trim_start_matches('.');
    // Also no invisible format characters: a right-to-left override can
    // make "photo\u{202E}gpj.exe" look like "photoexe.jpg".
    let clean: String = base
        .chars()
        .filter(|c| !c.is_control() && !is_format_char(*c))
        .take(120)
        .collect();
    if clean.trim().is_empty() {
        t("dosya", "file")
    } else {
        clean
    }
}

/// Unicode "format" characters (bidi controls, zero-width marks).
fn is_format_char(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{061C}' | '\u{180E}'
        | '\u{200B}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{206F}'
        | '\u{FEFF}'
        | '\u{FFF9}'..='\u{FFFB}')
}

/// The name to save a received file under. The sender chooses name and
/// type; when the bytes show what the file really is, that decides the
/// extension, so a program cannot be saved as "photo.jpg"'s look-alike.
fn save_name(name: &str, data: &[u8]) -> String {
    let name = safe_file_name(name);
    let Some(kind) = infer::get(data) else {
        return name;
    };
    let path = std::path::Path::new(&name);
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(kind.extension()))
    {
        return name;
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    format!("{stem}.{}", kind.extension())
}

fn backup_filter() -> Option<(String, &'static [&'static str])> {
    Some((t("PipPop yedeği", "PipPop backup"), &["pipbackup"]))
}

fn tr(e: Error) -> String {
    match e {
        Error::InvalidCard | Error::BadSignature => t(
            "Kişi kartı geçersiz. Kartın tamamını kopyaladığından emin ol.",
            "Invalid contact card. Make sure you copied the whole card.",
        ),
        Error::OldCard => t(
            "Bu kart eski bir PipPop sürümünden. Kişinin uygulamayı güncelleyip kartını yeniden paylaşması gerekiyor.",
            "This card is from an older PipPop version. The contact needs to update the app and share their card again.",
        ),
        Error::SelfContact => t(
            "Kendi kartını ekleyemezsin.",
            "You can't add your own card.",
        ),
        Error::UnknownContact => t(
            "Kişi bulunamadı veya engellenmiş.",
            "Contact not found or blocked.",
        ),
        Error::UnknownGroup => t("Grup bulunamadı.", "Group not found."),
        Error::NotGroupAdmin => t(
            "Bunu sadece grup yöneticisi yapabilir.",
            "Only the group admin can do this.",
        ),
        Error::TooLarge => t(
            "Mesaj boş veya çok uzun (en fazla 8000 karakter, dosyalar en fazla 25 MB).",
            "The message is empty or too long (up to 8000 characters; files up to 25 MB).",
        ),
        Error::Image => t("Fotoğraf okunamadı.", "Couldn't read the photo."),
        other => other.to_string(),
    }
}

/// Run `f` on the unlocked node, then send whatever it produced.
async fn with_node<T>(
    shared: &Arc<Shared>,
    f: impl FnOnce(&Shared, &mut Node, &mut Sends) -> R<T>,
) -> R<T> {
    let mut sends = Vec::new();
    let result = {
        if shared.is_screen_locked() {
            return Err(t("Uygulama kilitli.", "The app is locked."));
        }
        let mut guard = shared.node.lock().await;
        let node = guard
            .as_mut()
            .ok_or(t("Uygulama kilitli.", "The app is locked."))?;
        let r = f(shared, node, &mut sends);
        node.dirty = true;
        r
    };
    shared.dispatch(sends);
    result
}

#[derive(Serialize)]
pub struct Status {
    has_account: bool,
    unlocked: bool,
    token: Option<String>,
    presence: Option<MyPresence>,
    net: NetStatus,
    config: Config,
    /// Locked by the idle timer: the network keeps running.
    screen_locked: bool,
    /// Seconds before the next password may be tried.
    wait_secs: u64,
    version: String,
}

#[tauri::command]
pub async fn status(state: S<'_>) -> R<Status> {
    let guard = state.node.lock().await;
    let screen_locked = state.is_screen_locked();
    Ok(Status {
        has_account: state.has_account(),
        unlocked: guard.is_some() && !screen_locked,
        screen_locked: guard.is_some() && screen_locked,
        wait_secs: state.wait_secs(),
        version: match env!("PIPPOP_BUILD") {
            "1" => env!("CARGO_PKG_VERSION").into(),
            b => format!("{}-b{b}", env!("CARGO_PKG_VERSION")),
        },
        token: guard.as_ref().map(|n| n.engine.my_token().to_string()),
        presence: guard.as_ref().map(|n| n.engine.settings.presence),
        net: state.status.lock().unwrap().clone(),
        config: state.config.lock().unwrap().clone(),
    })
}

#[tauri::command]
pub async fn create_account(state: S<'_>, passphrase: String) -> R<()> {
    require_strong(&passphrase)?;
    state.create_account(&passphrase).await?;
    state
        .fresh_account
        .store(true, std::sync::atomic::Ordering::Relaxed);
    crate::start_network(state.inner().clone());
    Ok(())
}

#[tauri::command]
pub async fn unlock(state: S<'_>, passphrase: String) -> R<()> {
    if state.unlock(&passphrase).await? {
        crate::start_network(state.inner().clone());
    }
    Ok(())
}

/// How strong a new password is (for the bar under password fields).
#[tauri::command]
pub fn password_strength(password: String) -> crate::security::Strength {
    crate::security::strength(&password)
}

/// True while the screen is recorded or mirrored (iPhone; the page then
/// hides its content). The desktop blocks capture with `contentProtected`
/// in tauri.conf.json instead, so there this is always false. Not async:
/// iOS answers this only on the main thread, where such commands run.
#[tauri::command]
pub fn screen_captured() -> bool {
    #[cfg(target_os = "ios")]
    return crate::ios_privacy::screen_captured();
    #[cfg(not(target_os = "ios"))]
    false
}

/// iPhone: keeps the app out of screenshots (see ios_privacy.rs). Returns
/// whether the guard is on afterwards; always false elsewhere (the desktop
/// uses `contentProtected` in tauri.conf.json). Not async: UIKit must be
/// called on the main thread, where such commands run.
#[tauri::command]
pub fn set_screen_guard(window: tauri::WebviewWindow, on: bool) -> bool {
    #[cfg(target_os = "ios")]
    return crate::ios_privacy::set_screen_guard(&window, on);
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (window, on);
        false
    }
}

/// Screenshots are allowed only while the recovery words are shown for the
/// first time, right after the account is made. Desktop: switches the
/// window's capture protection; iPhone: the screenshot guard.
/// Allowing works only once, right after the account was made; turning the
/// protection back on always works.
#[tauri::command]
pub fn allow_capture(window: tauri::WebviewWindow, state: S<'_>, allowed: bool) {
    use std::sync::atomic::Ordering;
    if allowed && !state.fresh_account.swap(false, Ordering::Relaxed) {
        return;
    }
    #[cfg(target_os = "ios")]
    {
        let _ = crate::ios_privacy::set_screen_guard(&window, !allowed);
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = window.set_content_protected(!allowed);
    }
}

/// The window was used: restarts the idle timer of the automatic lock.
#[tauri::command]
pub fn touch(state: S<'_>) {
    if !state.is_screen_locked() {
        state.touch();
    }
}

#[tauri::command]
pub async fn set_security(state: S<'_>, auto_lock_mins: u32, wipe_after: u32) -> R<()> {
    if state.is_screen_locked() {
        return Err(t("Uygulama kilitli.", "The app is locked."));
    }
    if !matches!(auto_lock_mins, 0 | 5 | 15 | 60) || !matches!(wipe_after, 0 | 5 | 10 | 20) {
        return Err(t("Geçersiz ayar.", "Invalid setting."));
    }
    {
        let mut c = state.config.lock().unwrap();
        c.auto_lock_mins = auto_lock_mins;
        c.wipe_after = wipe_after;
    }
    state.touch();
    state.save_config();
    Ok(())
}

/// New-message notifications: "off", "generic" or "sender".
#[tauri::command]
pub async fn set_notify(app: tauri::AppHandle, state: S<'_>, mode: String) -> R<bool> {
    if state.is_screen_locked() {
        return Err(t("Uygulama kilitli.", "The app is locked."));
    }
    if !matches!(mode.as_str(), "off" | "generic" | "sender") {
        return Err(t("Geçersiz ayar.", "Invalid setting."));
    }
    let on = mode != "off";
    state.config.lock().unwrap().notify = mode;
    state.save_config();
    Ok(!on || notify_permission(app).await)
}

/// Asks the system for permission to show notifications (once; iPhone and
/// macOS ask the user). True when they may be shown.
#[tauri::command]
pub async fn notify_permission(app: tauri::AppHandle) -> bool {
    use tauri_plugin_notification::{NotificationExt, PermissionState};
    let n = app.notification();
    match n.permission_state() {
        Ok(PermissionState::Granted) => true,
        Ok(PermissionState::Denied) => false,
        _ => matches!(n.request_permission(), Ok(PermissionState::Granted)),
    }
}

/// One reading of where this device is, for "Send location".
#[tauri::command]
pub async fn current_location(app: tauri::AppHandle, state: S<'_>) -> R<crate::location::Position> {
    if state.is_screen_locked() {
        return Err(t("Uygulama kilitli.", "The app is locked."));
    }
    crate::location::current(&app).await
}

/// Opens a received location in the system's map (Apple Maps on Apple
/// devices, OpenStreetMap elsewhere). Only numbers come from the window:
/// the address is built here.
#[tauri::command]
pub fn open_map(app: tauri::AppHandle, lat: f64, lon: f64) -> R<()> {
    use tauri_plugin_opener::OpenerExt;
    if !(lat.is_finite() && lon.is_finite() && lat.abs() <= 90.0 && lon.abs() <= 180.0) {
        return Err(t("Geçersiz konum.", "Invalid location."));
    }
    let url = if cfg!(any(target_os = "macos", target_os = "ios")) {
        format!("https://maps.apple.com/?ll={lat:.7},{lon:.7}&q={lat:.7},{lon:.7}")
    } else {
        format!(
            "https://www.openstreetmap.org/?mlat={lat:.7}&mlon={lon:.7}#map=18/{lat:.7}/{lon:.7}"
        )
    };
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|_| t("Harita açılamadı.", "The map could not be opened."))
}

/// Where abuse reports go (Settings → About shows it too). There is no
/// server: a report is an e-mail the user sends from their own mail app.
pub const SUPPORT_EMAIL: &str = "destek@vibetag.net";

/// The address for reports, or nothing while none is set.
#[tauri::command]
pub fn support_email() -> Option<&'static str> {
    (!SUPPORT_EMAIL.is_empty()).then_some(SUPPORT_EMAIL)
}

/// Opens a ready report e-mail about a contact. It names only their token
/// and the reason picked from a fixed list: no message content goes out.
#[tauri::command]
pub fn report_contact(app: tauri::AppHandle, token_str: String, reason: String) -> R<()> {
    use tauri_plugin_opener::OpenerExt;
    let reason = match reason.as_str() {
        "spam" => "Spam",
        "harassment" => "Taciz / Harassment",
        "illegal" => "Yasa dışı içerik / Illegal content",
        "other" => "Diğer / Other",
        _ => return Err(t("Geçersiz seçim.", "Invalid choice.")),
    };
    // Only a real token gets into the address (it is letters, digits, '-').
    let tok = token_str.trim();
    if tok.is_empty()
        || tok.len() > 64
        || !tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(t("Geçersiz kişi.", "Invalid contact."));
    }
    if SUPPORT_EMAIL.is_empty() {
        return Err(t(
            "Şikayet adresi ayarlı değil.",
            "No report address is set.",
        ));
    }
    let body = format!(
        "PipPop şikayet / report\n\nKişi / Contact: {tok}\nNeden / Reason: {reason}\n\nAçıklama / Details:\n"
    );
    let url = format!(
        "mailto:{SUPPORT_EMAIL}?subject={}&body={}",
        mail_escape(&format!("PipPop report: {tok}")),
        mail_escape(&body)
    );
    app.opener().open_url(url, None::<&str>).map_err(|_| {
        t(
            "E-posta uygulaması açılamadı.",
            "The mail app could not be opened.",
        )
    })
}

/// Percent-encodes text for a mailto: address.
fn mail_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Dark / light / follow the system. Works on the lock screen too.
#[tauri::command]
pub fn set_theme(state: S<'_>, theme: String) -> R<()> {
    if !matches!(theme.as_str(), "dark" | "light" | "system") {
        return Err(t("Geçersiz ayar.", "Invalid setting."));
    }
    state.config.lock().unwrap().theme = theme;
    state.save_config();
    Ok(())
}

/// Language of the whole app: "tr" or "en". Works on the lock screen too.
#[tauri::command]
pub fn set_lang(state: S<'_>, lang: String) -> R<()> {
    if !matches!(lang.as_str(), "tr" | "en") {
        return Err(t("Geçersiz ayar.", "Invalid setting."));
    }
    crate::i18n::set(&lang);
    state.config.lock().unwrap().lang = lang;
    state.save_config();
    Ok(())
}

#[tauri::command]
pub async fn set_receipts(state: S<'_>, on: bool) -> R<()> {
    with_node(&state, |_, node, _| {
        node.engine.settings.send_receipts = on;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn lock(state: S<'_>) -> R<()> {
    state.lock().await;
    Ok(())
}

#[derive(Serialize)]
pub struct Profile {
    token: String,
    card: String,
    qr_svg: String,
    onion: Option<String>,
}

#[tauri::command]
pub async fn profile(state: S<'_>) -> R<Profile> {
    with_node(&state, |_, node, _| {
        let card = node.engine.my_card();
        let link = format!("{LINK_PREFIX}{card}");
        let qr = QrCode::with_error_correction_level(link.as_bytes(), EcLevel::L)
            .map(|c| {
                c.render::<svg::Color<'_>>()
                    .min_dimensions(320, 320)
                    .quiet_zone(true)
                    .build()
            })
            .unwrap_or_default();
        Ok(Profile {
            token: node.engine.my_token().to_string(),
            card,
            qr_svg: qr,
            onion: node.engine.my_onion().map(str::to_owned),
        })
    })
    .await
}

#[tauri::command]
pub async fn contacts(state: S<'_>) -> R<Vec<ContactInfo>> {
    with_node(&state, |_, node, _| Ok(node.engine.contacts(unix_now()))).await
}

/// What a contact QR code holds: `pippop://add/<card>`, so the camera app
/// opens PipPop. The card alone (copied text) works too.
pub const LINK_PREFIX: &str = "pippop://add/";

/// The card inside a pippop:// link (or a bare card); `None` for anything
/// else. Only the characters a card can contain are kept.
pub fn card_from_link(text: &str) -> Option<String> {
    let t = text.trim();
    let card = t.strip_prefix(LINK_PREFIX).unwrap_or(t);
    let ok = card.starts_with("pippop")
        && card.len() <= 8 * 1024
        && card
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '='));
    ok.then(|| card.to_owned())
}

/// The card a pippop:// link brought, once (the window then asks the user).
#[tauri::command]
pub fn take_pending_card(state: S<'_>) -> Option<String> {
    if state.is_screen_locked() {
        return None;
    }
    state.pending_card.lock().unwrap().take()
}

#[tauri::command]
pub async fn add_contact(state: S<'_>, card: String, nickname: String) -> R<String> {
    let card = card_from_link(&card).unwrap_or(card);
    let token = with_node(&state, |_, node, sends| {
        let now = unix_now();
        let t = node.engine.add_contact(&card, &nickname, now).map_err(tr)?;
        // The other side sees a contact request right away.
        if let Ok(Some(p)) = node.engine.hello_packet(&t, now) {
            Shared::originate(node, vec![p], sends);
        }
        Ok(t.to_string())
    })
    .await?;
    announce_soon(&state);
    Ok(token)
}

/// A new accepted contact should see our status dot without waiting for
/// the next round.
fn announce_soon(state: &Shared) {
    state
        .presence_sent
        .store(0, std::sync::atomic::Ordering::Relaxed);
}

fn token(s: &str) -> Token {
    serde_json::from_value(serde_json::Value::String(s.to_owned())).expect("token is a string")
}

#[tauri::command]
pub async fn contact_action(
    state: S<'_>,
    token_str: String,
    action: String,
    nickname: Option<String>,
) -> R<()> {
    let t = token(&token_str);
    let removed = with_node(&state, |_, node, sends| {
        let e = &mut node.engine;
        match action.as_str() {
            "accept" => {
                // Confirms the messages they sent with the request.
                let packets = e.accept_contact(&t, unix_now()).map_err(tr)?;
                Shared::originate(node, packets, sends);
            }
            "verify" => e.set_verified(&t, true).map_err(tr)?,
            "unverify" => e.set_verified(&t, false).map_err(tr)?,
            "block" => e.block_contact(&t).map_err(tr)?,
            "rename" => e
                .rename_contact(&t, nickname.as_deref().unwrap_or(""))
                .map_err(tr)?,
            "remove" => {
                let removed = e.clear_conversation(&Conversation::Direct(t.clone()));
                e.remove_contact(&t).map_err(tr)?;
                return Ok(removed);
            }
            _ => return Err(crate::i18n::t("Bilinmeyen işlem.", "Unknown action.")),
        }
        Ok(Vec::new())
    })
    .await?;
    state.remove_files(&removed);
    if action == "accept" {
        announce_soon(&state);
    }
    Ok(())
}

#[tauri::command]
pub async fn conversations(state: S<'_>) -> R<Vec<ConversationSummary>> {
    with_node(&state, |_, node, _| Ok(node.engine.conversations())).await
}

#[tauri::command]
pub async fn messages(state: S<'_>, conversation: Conversation) -> R<Vec<StoredMessage>> {
    with_node(&state, |_, node, _| {
        Ok(node.engine.messages(&conversation).to_vec())
    })
    .await
}

#[tauri::command]
pub async fn send_text(state: S<'_>, conversation: Conversation, text: String) -> R<StoredMessage> {
    with_node(&state, |_, node, sends| {
        let now = unix_now();
        let (msg, packets) = match &conversation {
            Conversation::Direct(t) => node.engine.send_text(t, &text, now),
            Conversation::Group(g) => node.engine.send_group_text(g, &text, now),
        }
        .map_err(tr)?;
        Shared::originate(node, packets, sends);
        Ok(msg)
    })
    .await
}

#[tauri::command]
pub async fn send_file(
    app: AppHandle,
    state: S<'_>,
    conversation: Conversation,
    caption: String,
) -> R<Option<StoredMessage>> {
    let Some(path) = open_dialog(&app, None).await else {
        return Ok(None);
    };
    let data = tokio::fs::read(&path)
        .await
        .map_err(|_| t("Dosya okunamadı.", "Couldn't read the file."))?;
    if data.len() > pippop_core::attachment::MAX_ATTACHMENT_SIZE {
        return Err(t(
            "Dosya en fazla 25 MB olabilir.",
            "Files can be at most 25 MB.",
        ));
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "dosya".into());
    send_bytes(&state, Some(&app), conversation, data, name, caption)
        .await
        .map(Some)
}

/// A photo picked in the window (gallery or camera; iOS shows its own
/// picker for these). Only the bytes come from the page, never a path.
#[tauri::command]
pub async fn send_picked(
    app: AppHandle,
    state: S<'_>,
    conversation: Conversation,
    name: String,
    data: String,
    view_once: bool,
) -> R<StoredMessage> {
    let data = STANDARD
        .decode(data.as_bytes())
        .map_err(|_| t("Dosya okunamadı.", "Couldn't read the file."))?;
    if data.len() > pippop_core::attachment::MAX_ATTACHMENT_SIZE {
        return Err(t(
            "Dosya en fazla 25 MB olabilir.",
            "Files can be at most 25 MB.",
        ));
    }
    if !view_once {
        return send_bytes(
            &state,
            Some(&app),
            conversation,
            data,
            safe_file_name(&name),
            String::new(),
        )
        .await;
    }
    let photo = tokio::task::spawn_blocking(move || pippop_core::media::prepare_photo(&data))
        .await
        .map_err(|e| e.to_string())?
        .map_err(tr)?;
    // Our own copy is not kept: the sender cannot open it either.
    with_node(&state, move |_, node, sends| {
        let (msg, packets) = node
            .engine
            .send_view_once(&conversation, &photo.jpeg, "image/jpeg", unix_now())
            .map_err(tr)?;
        Shared::originate(node, packets, sends);
        Ok(msg)
    })
    .await
}

/// Open a received view-once photo: returns it once (base64) and deletes
/// the file. The page shows it for ten seconds.
#[tauri::command]
pub async fn open_view_once(state: S<'_>, conversation: Conversation, id: String) -> R<String> {
    let data = with_node(&state, |shared, node, sends| {
        let (attachment_id, packets) = node
            .engine
            .open_view_once(&conversation, &id, unix_now())
            .map_err(|_| {
            t(
                "Bu fotoğraf zaten açıldı.",
                "This photo was already opened.",
            )
        })?;
        Shared::originate(node, packets, sends);
        let data = shared.load_file(node, &attachment_id);
        shared.remove_files(&[pippop_core::engine::RemovedMessage {
            conversation: conversation.clone(),
            id: id.clone(),
            attachment_id: Some(attachment_id),
            mine: false,
        }]);
        data.ok_or_else(|| t("Fotoğraf bulunamadı.", "Photo not found."))
    })
    .await?;
    Ok(STANDARD.encode(data))
}

/// A voice message: 16 kHz mono 16-bit samples (base64) recorded in the
/// window. With "Hide my voice" on (the default) it leaves as a robot
/// voice; the original recording is never stored or sent.
#[tauri::command]
pub async fn send_voice(state: S<'_>, conversation: Conversation, pcm: String) -> R<StoredMessage> {
    use pippop_core::voice;
    let bytes = zeroize::Zeroizing::new(
        STANDARD
            .decode(pcm.as_bytes())
            .map_err(|_| t("Ses kaydı okunamadı.", "Couldn't read the recording."))?,
    );
    let samples: zeroize::Zeroizing<Vec<i16>> = zeroize::Zeroizing::new(
        bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect(),
    );
    if samples.len() < voice::RATE as usize / 2 {
        return Err(t("Ses kaydı çok kısa.", "The recording is too short."));
    }
    if samples.len() > voice::MAX_SAMPLES {
        return Err(t(
            "Ses kaydı en fazla 5 dakika olabilir.",
            "Voice messages can be at most 5 minutes.",
        ));
    }
    let masked = state.config.lock().unwrap().voice_mask;
    let wav = tokio::task::spawn_blocking(move || -> R<Vec<u8>> {
        if masked {
            let p = voice::MaskParams::random().map_err(tr)?;
            Ok(voice::wav(&voice::mask(&samples, p), voice::RATE))
        } else {
            Ok(voice::wav(&samples, voice::RATE))
        }
    })
    .await
    .map_err(|e| e.to_string())??;
    send_bytes(
        &state,
        None,
        conversation,
        wav,
        t("ses.wav", "voice.wav"),
        String::new(),
    )
    .await
}

/// "Hide my voice" on or off.
#[tauri::command]
pub fn set_voice_mask(state: S<'_>, on: bool) -> R<()> {
    if state.is_screen_locked() {
        return Err(t("Uygulama kilitli.", "The app is locked."));
    }
    state.config.lock().unwrap().voice_mask = on;
    state.save_config();
    Ok(())
}

/// Archive, mute or mark a conversation (read / unread).
#[tauri::command]
pub async fn conversation_action(
    state: S<'_>,
    conversation: Conversation,
    action: String,
) -> R<()> {
    with_node(&state, |_, node, _| {
        let e = &mut node.engine;
        match action.as_str() {
            "archive" => e.set_archived(&conversation, true),
            "unarchive" => e.set_archived(&conversation, false),
            "mute" => e.set_muted(&conversation, true),
            "unmute" => e.set_muted(&conversation, false),
            "unread" => e.mark_unread(&conversation),
            "read" => e.mark_read(&conversation, unix_now()),
            _ => return Err(t("Bilinmeyen işlem.", "Unknown action.")),
        }
        Ok(())
    })
    .await
}

/// Opens the archived chats: asks for the account password. The panic
/// password instead deletes every archived chat's messages and moves them
/// back to the list, so the archive opens empty, as if it had never held
/// anything. The answer is the same either way.
#[tauri::command]
pub async fn unlock_archive(state: S<'_>, passphrase: String) -> R<()> {
    if !state.check_archive_password(&passphrase).await? {
        return Ok(());
    }
    let removed = with_node(&state, |_, node, _| {
        let e = &mut node.engine;
        let archived: Vec<Conversation> = e
            .conversations()
            .into_iter()
            .filter(|s| s.archived)
            .map(|s| s.conversation)
            .collect();
        let mut removed = Vec::new();
        for c in &archived {
            removed.extend(e.clear_conversation(c));
            e.set_archived(c, false);
        }
        Ok(removed)
    })
    .await?;
    state.remove_files(&removed);
    Ok(())
}

/// Photos are cleaned (EXIF/GPS removed, downscaled); then the file is
/// sent and our copy kept.
async fn send_bytes(
    state: &Arc<Shared>,
    app: Option<&AppHandle>,
    conversation: Conversation,
    data: Vec<u8>,
    name: String,
    caption: String,
) -> R<StoredMessage> {
    let mime = infer::get(&data)
        .map(|k| k.mime_type().to_owned())
        .unwrap_or_else(|| "application/octet-stream".into());
    // HEIC (iPhone), AVIF, RAW…: we cannot open these to remove the
    // location they may carry, so the user decides.
    if may_carry_location(&mime)
        && let Some(app) = app
        && !confirm_uncleaned_photo(app).await
    {
        return Err(CANCELLED.into());
    }
    // Photos: strip EXIF/GPS and downscale before anything leaves the device.
    let prepared = if matches!(
        mime.as_str(),
        "image/jpeg" | "image/png" | "image/webp" | "image/tiff"
    ) {
        let photo = tokio::task::spawn_blocking(move || pippop_core::media::prepare_photo(&data))
            .await
            .map_err(|e| e.to_string())?
            .map_err(tr)?;
        (
            photo.jpeg,
            "image/jpeg".to_owned(),
            t("foto.jpg", "photo.jpg"),
            Some(photo.thumbnail),
        )
    } else {
        (data, mime, name, None)
    };
    let (bytes, mime, name, thumb) = prepared;
    with_node(state, move |shared, node, sends| {
        let (msg, packets) = node
            .engine
            .send_attachment(
                &conversation,
                &bytes,
                &mime,
                &name,
                &caption,
                thumb,
                unix_now(),
            )
            .map_err(tr)?;
        if let pippop_core::MessageContent::Attachment { attachment_id, .. } = &msg.content {
            shared.store_file(node, attachment_id, &bytes);
        }
        Shared::originate(node, packets, sends);
        Ok(msg)
    })
    .await
}

/// File contents as base64 (for showing pictures).
#[tauri::command]
pub async fn attachment_data(state: S<'_>, attachment_id: String) -> R<Option<String>> {
    with_node(&state, |shared, node, _| {
        if node.engine.is_view_once_file(&attachment_id) {
            return Ok(None);
        }
        Ok(shared
            .load_file(node, &attachment_id)
            .map(|d| STANDARD.encode(d)))
    })
    .await
}

#[tauri::command]
pub async fn save_attachment(
    app: AppHandle,
    state: S<'_>,
    attachment_id: String,
    name: String,
) -> R<bool> {
    let data = with_node(&state, |shared, node, _| {
        if node.engine.is_view_once_file(&attachment_id) {
            return Err(t(
                "Tek gösterimlik fotoğraflar kaydedilemez.",
                "View-once photos can't be saved.",
            ));
        }
        shared.load_file(node, &attachment_id).ok_or_else(|| {
            t(
                "Dosya henüz tamamlanmadı.",
                "The file hasn't finished downloading yet.",
            )
        })
    })
    .await?;
    let Some(dest) = save_dialog(&app, &save_name(&name, &data), None).await else {
        return Ok(false);
    };
    tokio::fs::write(dest, data)
        .await
        .map_err(|e| e.to_string())?;
    Ok(true)
}

#[tauri::command]
pub async fn groups(state: S<'_>) -> R<Vec<GroupInfo>> {
    with_node(&state, |_, node, _| Ok(node.engine.groups())).await
}

/// Group invitations from people we have not accepted, waiting for an
/// answer.
#[tauri::command]
pub async fn group_invites(state: S<'_>) -> R<Vec<pippop_core::engine::GroupInviteInfo>> {
    with_node(&state, |_, node, _| Ok(node.engine.group_invites())).await
}

/// Join (`accept`) or turn down a group invitation.
#[tauri::command]
pub async fn answer_group_invite(state: S<'_>, group_id: String, accept: bool) -> R<()> {
    let events = with_node(&state, |shared, node, sends| {
        if !accept {
            node.engine.decline_group_invite(&group_id).map_err(tr)?;
            return Ok(Vec::new());
        }
        let out = node
            .engine
            .accept_group_invite(&group_id, unix_now())
            .map_err(tr)?;
        Ok(shared.apply_outcome(node, out, sends))
    })
    .await?;
    state.emit_events(&events);
    Ok(())
}

#[tauri::command]
pub async fn create_group(state: S<'_>, name: String, members: Vec<String>) -> R<GroupInfo> {
    if name.trim().is_empty() {
        return Err(t("Grup adı boş olamaz.", "The group name can't be empty."));
    }
    with_node(&state, |_, node, sends| {
        let members: Vec<Token> = members.iter().map(|m| token(m)).collect();
        let (info, packets) = node
            .engine
            .create_group(&name, &members, unix_now())
            .map_err(tr)?;
        Shared::originate(node, packets, sends);
        Ok(info)
    })
    .await
}

#[tauri::command]
pub async fn update_group(
    state: S<'_>,
    group_id: String,
    add: Vec<String>,
    remove: Vec<String>,
) -> R<GroupInfo> {
    with_node(&state, |_, node, sends| {
        let add: Vec<Token> = add.iter().map(|m| token(m)).collect();
        let remove: Vec<Token> = remove.iter().map(|m| token(m)).collect();
        let (info, packets) = node
            .engine
            .update_group_members(&group_id, &add, &remove, unix_now())
            .map_err(tr)?;
        Shared::originate(node, packets, sends);
        Ok(info)
    })
    .await
}

#[tauri::command]
pub async fn leave_group(state: S<'_>, group_id: String) -> R<()> {
    let removed = with_node(&state, |_, node, sends| {
        let packets = node.engine.leave_group(&group_id, unix_now()).map_err(tr)?;
        Shared::originate(node, packets, sends);
        Ok(node
            .engine
            .clear_conversation(&Conversation::Group(group_id.clone())))
    })
    .await?;
    state.remove_files(&removed);
    Ok(())
}

#[tauri::command]
pub async fn set_timer(state: S<'_>, conversation: Conversation, secs: u32) -> R<StoredMessage> {
    with_node(&state, |_, node, sends| {
        let (msg, packets) = node
            .engine
            .set_timer(&conversation, secs, unix_now())
            .map_err(tr)?;
        Shared::originate(node, packets, sends);
        Ok(msg)
    })
    .await
}

#[tauri::command]
pub async fn delete_message(state: S<'_>, conversation: Conversation, id: String) -> R<()> {
    let removed = with_node(&state, |_, node, _| {
        Ok(node.engine.delete_message(&conversation, &id))
    })
    .await?;
    if let Some(r) = removed {
        state.remove_files(&[r]);
    }
    Ok(())
}

#[tauri::command]
pub async fn clear_conversation(state: S<'_>, conversation: Conversation) -> R<()> {
    let removed = with_node(&state, |_, node, _| {
        Ok(node.engine.clear_conversation(&conversation))
    })
    .await?;
    state.remove_files(&removed);
    Ok(())
}

#[tauri::command]
pub async fn set_config(
    state: S<'_>,
    lan: bool,
    tor: bool,
    receipts: bool,
    bridges: String,
) -> R<()> {
    let bridges = crate::net::tor::parse_bridges(&bridges)?;
    {
        let mut c = state.config.lock().unwrap();
        c.lan = lan;
        c.tor = tor;
        c.bridges = bridges;
    }
    state.save_config();
    with_node(&state, |_, node, _| {
        node.engine.settings.send_receipts = receipts;
        Ok(())
    })
    .await?;
    // Restart networking with the new switches.
    state.stop_network();
    state.set_tor_status("off", "");
    crate::start_network(state.inner().clone());
    Ok(())
}

#[tauri::command]
pub async fn receipts_enabled(state: S<'_>) -> R<bool> {
    with_node(&state, |_, node, _| Ok(node.engine.settings.send_receipts)).await
}

#[tauri::command]
pub async fn set_presence(state: S<'_>, presence: MyPresence) -> R<()> {
    with_node(&state, |_, node, sends| {
        let packets = node.engine.set_presence(presence, unix_now());
        Shared::originate(node, packets, sends);
        Ok(())
    })
    .await?;
    state
        .presence_sent
        .store(unix_now(), std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

use crate::security::require_strong as check_new_password;
use crate::security::require_strong;

/// Write an encrypted backup of the whole account to `dest`.
#[tauri::command]
pub async fn export_backup(
    app: AppHandle,
    state: S<'_>,
    passphrase: String,
    file_name: String,
    backup_password: String,
    include_files: bool,
) -> R<bool> {
    // The backup holds the whole identity: like the recovery words, only
    // whoever knows the account password may take it.
    state.check_password(&passphrase).await?;
    check_new_password(&backup_password)?;
    let Some(dest) = save_dialog(&app, &safe_file_name(&file_name), backup_filter()).await else {
        return Ok(false);
    };
    // Argon2 runs inside; fine to hold the node briefly while saving.
    if state.is_screen_locked() {
        return Err(t("Uygulama kilitli.", "The app is locked."));
    }
    let blob = {
        let guard = state.node.lock().await;
        let node = guard
            .as_ref()
            .ok_or(t("Uygulama kilitli.", "The app is locked."))?;
        state.export_backup(node, &backup_password, include_files)?
    };
    tokio::fs::write(dest, blob).await.map_err(|_| {
        t(
            "Yedek dosyası yazılamadı.",
            "Couldn't write the backup file.",
        )
    })?;
    Ok(true)
}

/// Choose the backup file to restore; returns its name for display.
#[tauri::command]
pub async fn pick_backup(app: AppHandle, state: S<'_>) -> R<Option<String>> {
    let path = open_dialog(&app, backup_filter()).await;
    let name = path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned());
    *state.picked_backup.lock().unwrap() = path;
    Ok(name)
}

#[tauri::command]
pub async fn restore_backup(state: S<'_>, backup_password: String, passphrase: String) -> R<()> {
    check_new_password(&passphrase)?;
    let path = state
        .picked_backup
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| t("Önce yedek dosyasını seç.", "Choose the backup file first."))?;
    let file = tokio::fs::read(path)
        .await
        .map_err(|_| t("Yedek dosyası okunamadı.", "Couldn't read the backup file."))?;
    state
        .restore_backup(file, &backup_password, &passphrase)
        .await?;
    crate::start_network(state.inner().clone());
    Ok(())
}

#[tauri::command]
pub async fn restore_words(state: S<'_>, words: String, passphrase: String) -> R<()> {
    check_new_password(&passphrase)?;
    state.restore_words(&words, &passphrase).await?;
    crate::start_network(state.inner().clone());
    Ok(())
}

/// The 24 recovery words; asks for the account password first.
#[tauri::command]
pub async fn recovery_words(state: S<'_>, passphrase: String) -> R<String> {
    state.check_password(&passphrase).await?;
    with_node(&state, |_, node, _| {
        node.engine
            .recovery_words()
            .map(|w| w.to_string())
            .ok_or_else(|| {
                "Bu hesap kurtarma kelimeleri çıkmadan önce oluşturuldu. Şifreli yedek kullan."
                    .into()
            })
    })
    .await
}

#[tauri::command]
pub async fn set_panic_password(state: S<'_>, passphrase: String, panic: String) -> R<()> {
    check_new_password(&panic)?;
    if panic == passphrase {
        return Err(t(
            "Panik parolası hesap parolasından farklı olmalı.",
            "The panic password must be different from your account password.",
        ));
    }
    state.check_password(&passphrase).await?;
    let shared = state.inner().clone();
    tokio::task::spawn_blocking(move || shared.set_panic(Some(&panic)))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn clear_panic_password(state: S<'_>, passphrase: String) -> R<()> {
    state.check_password(&passphrase).await?;
    state.set_panic(None)
}

/// "Delete everything": asks for the account password, wipes, restarts.
#[tauri::command]
pub async fn wipe_everything(app: tauri::AppHandle, state: S<'_>, passphrase: String) -> R<()> {
    state.check_password(&passphrase).await?;
    state.wipe().await;
    app.restart();
}

#[cfg(test)]
mod file_name_tests {
    use super::{safe_file_name, save_name};

    #[test]
    fn bidi_and_zero_width_characters_are_removed() {
        assert_eq!(safe_file_name("photo\u{202E}gpj.exe"), "photogpj.exe");
        assert_eq!(safe_file_name("../a\u{200B}b.txt"), "ab.txt");
    }

    #[test]
    fn the_content_decides_the_extension() {
        let png = [
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, b'I', b'H', b'D', b'R',
        ];
        assert_eq!(save_name("picture.exe", &png), "picture.png");
        assert_eq!(save_name("picture.PNG", &png), "picture.PNG");
        assert_eq!(save_name("notes.txt", b"just text"), "notes.txt");
    }

    #[test]
    fn photos_we_cannot_clean_are_recognised() {
        use super::may_carry_location;
        assert!(may_carry_location("image/heif"));
        assert!(may_carry_location("image/avif"));
        assert!(may_carry_location("image/x-canon-cr2"));
        assert!(!may_carry_location("image/jpeg"));
        assert!(!may_carry_location("image/gif"));
        assert!(!may_carry_location("application/pdf"));
    }
}
