//! iPhone: keep the app's content out of screen recordings, AirPlay and
//! mirroring.
//!
//! iOS has no switch like the desktop's `contentProtected`. It does tell
//! the app when the screen is being recorded or mirrored, and the page then
//! hides its content. Screenshots cannot be blocked on iOS: Apple offers no
//! way to do it. (Moving the page into a password field's secure layer
//! hides it from screenshots too, but on a real iPhone it also stopped
//! every tap from reaching the page, so it is not used.)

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
