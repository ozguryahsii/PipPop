//! iPhone: keep the app's content out of screen recordings, AirPlay and
//! mirroring.
//!
//! iOS has no switch like the desktop's `contentProtected`. It does tell
//! the app when the screen is being recorded or mirrored, and the page then
//! hides its content. Screenshots are kept out by the guard below.

use objc2::runtime::AnyObject;
use objc2::{class, msg_send};

/// True while the screen is recorded, mirrored or sent over AirPlay.
/// Must run on the main thread (a non-async Tauri command does).
pub fn screen_captured() -> bool {
    // SAFETY: UIScreen getters on the main thread.
    unsafe {
        let screen: *mut AnyObject = msg_send![class!(UIScreen), mainScreen];
        match screen.as_ref() {
            Some(screen) => msg_send![screen, isCaptured],
            None => false,
        }
    }
}

// ───────────────────────── screenshot guard ─────────────────────────
//
// What WhatsApp and Instagram do for view-once media: iOS leaves the inside
// of a password field out of screenshots, recordings and mirroring. Here
// the whole app window's layer is moved into the secure layer of a hidden
// password field. (Moving only the web view's layer kept taps from reaching
// the page on a real iPhone; moving the window keeps the view tree and the
// layer tree in step.) Apple does not document this, so the page checks
// that taps still arrive and turns it off again if they do not.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2::rc::Retained;

struct Guard {
    field: Retained<AnyObject>,
    window_layer: Retained<AnyObject>,
    host: Retained<AnyObject>,
    index: u32,
}

thread_local! {
    static GUARD: RefCell<Option<Guard>> = const { RefCell::new(None) };
}

/// Turns the guard on or off; returns whether it is on afterwards.
pub fn set_screen_guard(window: &tauri::WebviewWindow, on: bool) -> bool {
    let result = Arc::new(AtomicBool::new(false));
    let out = result.clone();
    let _ = window.with_webview(move |w| {
        // SAFETY: Tauri runs this on the main thread with the live WKWebView.
        let now_on = unsafe {
            if on {
                enable(w.inner() as *mut AnyObject)
            } else {
                disable();
                false
            }
        };
        out.store(now_on, Ordering::SeqCst);
    });
    result.load(Ordering::SeqCst)
}

unsafe fn enable(webview: *mut AnyObject) -> bool {
    if GUARD.with(|g| g.borrow().is_some()) {
        return true;
    }
    unsafe {
        let Some(webview) = webview.as_ref() else {
            return false;
        };
        let window: *mut AnyObject = msg_send![webview, window];
        let Some(window) = window.as_ref() else {
            return false;
        };
        let window_layer: *mut AnyObject = msg_send![window, layer];
        let Some(window_layer) = window_layer.as_ref() else {
            return false;
        };
        let host: *mut AnyObject = msg_send![window_layer, superlayer];
        let Some(host) = host.as_ref() else {
            return false;
        };
        let siblings: *mut AnyObject = msg_send![host, sublayers];
        let Some(siblings) = siblings.as_ref() else {
            return false;
        };
        let index: usize = msg_send![siblings, indexOfObject: window_layer];
        let Ok(index) = u32::try_from(index) else {
            return false; // NSNotFound
        };

        let field: Retained<AnyObject> = msg_send![class!(UITextField), new];
        let _: () = msg_send![&*field, setSecureTextEntry: true];
        let _: () = msg_send![&*field, setUserInteractionEnabled: false];
        let _: () = msg_send![window, addSubview: &*field];
        let _: () = msg_send![&*field, layoutIfNeeded];
        let field_layer: *mut AnyObject = msg_send![&*field, layer];
        let Some(field_layer) = field_layer.as_ref() else {
            let _: () = msg_send![&*field, removeFromSuperview];
            return false;
        };
        let Some(secure) = secure_layer(field_layer) else {
            let _: () = msg_send![&*field, removeFromSuperview];
            return false;
        };
        // The field's layer takes the window's place among its siblings (so
        // the keyboard stays above), and the window goes inside it.
        let _: () = msg_send![host, insertSublayer: field_layer, atIndex: index];
        let _: () = msg_send![secure, addSublayer: window_layer];

        GUARD.with(|g| {
            *g.borrow_mut() = Some(Guard {
                field,
                window_layer: Retained::retain(window_layer as *const _ as *mut AnyObject).unwrap(),
                host: Retained::retain(host as *const _ as *mut AnyObject).unwrap(),
                index,
            })
        });
        true
    }
}

unsafe fn disable() {
    let Some(g) = GUARD.with(|g| g.borrow_mut().take()) else {
        return;
    };
    unsafe {
        let _: () = msg_send![&*g.host, insertSublayer: &*g.window_layer, atIndex: g.index];
        let field_layer: *mut AnyObject = msg_send![&*g.field, layer];
        if let Some(field_layer) = field_layer.as_ref() {
            let _: () = msg_send![field_layer, removeFromSuperlayer];
        }
        let _: () = msg_send![&*g.field, removeFromSuperview];
    }
}

/// The sublayer drawn by the field's text canvas view (the part iOS keeps
/// out of captures). Its place in the list changed between iOS versions,
/// so it is found by the class of the view that owns it.
fn secure_layer(field_layer: &AnyObject) -> Option<&AnyObject> {
    // SAFETY: plain CALayer getters on live objects.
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
            if let Some(owner) = owner.as_ref()
                && owner.class().name().to_string_lossy().contains("Canvas")
            {
                return Some(layer);
            }
        }
        first
    }
}

// ───────────────────────── app switcher cover ─────────────────────────
//
// iOS takes the picture shown in the app switcher right after the app
// stops being active, before the page has a chance to blur itself. So the
// app lays a native blur over its windows at that moment, and takes it
// away again when the app is active.

/// Marks our cover view, so it can be found and taken away again.
const COVER_TAG: isize = 0x5050_4f50;

/// Puts the blur over every window of the app, or takes it away. Must run
/// on the main thread (window events do).
pub fn cover(on: bool) {
    // SAFETY: UIKit calls on the main thread, on live objects.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(UIApplication), sharedApplication];
        let Some(app) = app.as_ref() else {
            return;
        };
        #[allow(deprecated)]
        let windows: *mut AnyObject = msg_send![app, windows];
        let Some(windows) = windows.as_ref() else {
            return;
        };
        let count: usize = msg_send![windows, count];
        for i in 0..count {
            let window: *mut AnyObject = msg_send![windows, objectAtIndex: i];
            let Some(window) = window.as_ref() else {
                continue;
            };
            let old: *mut AnyObject = msg_send![window, viewWithTag: COVER_TAG];
            if let Some(old) = old.as_ref() {
                if on {
                    continue;
                }
                let _: () = msg_send![old, removeFromSuperview];
            }
            if !on {
                continue;
            }
            // UIBlurEffectStyleSystemThickMaterial: text under it cannot be read.
            let effect: *mut AnyObject = msg_send![class!(UIBlurEffect), effectWithStyle: 9isize];
            let view: Retained<AnyObject> = msg_send![class!(UIVisualEffectView), new];
            let view = &*view;
            let _: () = msg_send![view, setEffect: effect];
            let bounds: CGRect = msg_send![window, bounds];
            let _: () = msg_send![view, setFrame: bounds];
            // Flexible width and height: follows rotation.
            let _: () = msg_send![view, setAutoresizingMask: 18usize];
            let _: () = msg_send![view, setTag: COVER_TAG];
            let _: () = msg_send![window, addSubview: view];
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

// SAFETY: the layouts match CoreGraphics' CGPoint/CGSize/CGRect (64-bit).
unsafe impl objc2::Encode for CGPoint {
    const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
        "CGPoint",
        &[
            <f64 as objc2::Encode>::ENCODING,
            <f64 as objc2::Encode>::ENCODING,
        ],
    );
}
unsafe impl objc2::Encode for CGSize {
    const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
        "CGSize",
        &[
            <f64 as objc2::Encode>::ENCODING,
            <f64 as objc2::Encode>::ENCODING,
        ],
    );
}
unsafe impl objc2::Encode for CGRect {
    const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
        "CGRect",
        &[
            <CGPoint as objc2::Encode>::ENCODING,
            <CGSize as objc2::Encode>::ENCODING,
        ],
    );
}
