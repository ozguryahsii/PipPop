//! iPhone: keep the app's content out of screenshots, screen recordings and
//! AirPlay mirroring.
//!
//! iOS has no switch for this (the desktop uses `contentProtected`). The
//! system does leave the inside of a password field out of every capture,
//! so the web view's layer is moved into the secure layer of a hidden
//! password field: captures then show an empty screen. Touches still go to
//! the web view, because only the layer moves, not the view.

use std::sync::atomic::{AtomicBool, Ordering};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};

static DONE: AtomicBool = AtomicBool::new(false);

pub fn protect(window: &tauri::WebviewWindow) {
    // Build with PIPPOP_NO_SCREEN_GUARD=1 to leave this out (for testing).
    if option_env!("PIPPOP_NO_SCREEN_GUARD").is_some() || DONE.load(Ordering::SeqCst) {
        return;
    }
    let _ = window.with_webview(|w| {
        // SAFETY: runs on the main thread with the live WKWebView.
        if unsafe { hide_from_capture(w.inner() as *mut AnyObject) } {
            DONE.store(true, Ordering::SeqCst);
        }
    });
}

/// # Safety
/// `webview` must be a live WKWebView, and this must run on the main thread.
unsafe fn hide_from_capture(webview: *mut AnyObject) -> bool {
    unsafe {
        let Some(webview) = webview.as_ref() else {
            return false;
        };
        let parent: *mut AnyObject = msg_send![webview, superview];
        let Some(parent) = parent.as_ref() else {
            return false;
        };

        let field: Retained<AnyObject> = msg_send![class!(UITextField), new];
        let _: () = msg_send![&*field, setSecureTextEntry: true];
        let _: () = msg_send![&*field, setUserInteractionEnabled: false];
        let _: () = msg_send![parent, addSubview: &*field];
        // Let iOS build the field's secure layer before using it.
        let _: () = msg_send![&*field, layoutIfNeeded];

        let field_layer: *mut AnyObject = msg_send![&*field, layer];
        let web_layer: *mut AnyObject = msg_send![webview, layer];
        let Some(field_layer) = field_layer.as_ref() else {
            return false;
        };
        let Some(web_layer) = web_layer.as_ref() else {
            return false;
        };
        let host: *mut AnyObject = msg_send![web_layer, superlayer];
        let Some(host) = host.as_ref() else {
            return false;
        };

        let Some(secure) = secure_layer(field_layer) else {
            let _: () = msg_send![&*field, removeFromSuperview];
            return false;
        };
        let _: () = msg_send![host, addSublayer: field_layer];
        let _: () = msg_send![secure, addSublayer: web_layer];
        true
    }
}

/// The sublayer drawn by the field's text canvas view (the part iOS keeps
/// out of captures). Its place in the list changed between iOS versions,
/// so it is found by the class of the view that owns it.
fn secure_layer(field_layer: &AnyObject) -> Option<&AnyObject> {
    // SAFETY: plain UIKit/CALayer getters on live objects.
    unsafe {
        let list: *mut AnyObject = msg_send![field_layer, sublayers];
        let list = list.as_ref()?;
        let count: usize = msg_send![list, count];
        let mut first = None;
        for i in 0..count {
            let layer: *mut AnyObject = msg_send![list, objectAtIndex: i];
            let Some(layer) = layer.as_ref() else {
                continue;
            };
            first.get_or_insert(layer);
            let owner: *mut AnyObject = msg_send![layer, delegate];
            if let Some(owner) = owner.as_ref() {
                if owner.class().name().to_string_lossy().contains("Canvas") {
                    return Some(layer);
                }
            }
        }
        first
    }
}
