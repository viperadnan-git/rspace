//! Quit from the Dock (or another app) on macOS. It arrives as an Apple event
//! that ends the app without gpui asking, so it is refused here and sent
//! through [`crate::background::quit`], which asks when there is work to lose.

use std::sync::OnceLock;

use gpui::App;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{class, ffi, msg_send, sel};

/// `kAEQuitApplication`, `kAEQuitReason` and `kAEQuitAll` in AppleEvents.h and
/// AERegistry.h.
const QUIT: u32 = u32::from_be_bytes(*b"quit");
const REASON: u32 = u32::from_be_bytes(*b"why?");
const QUIT_ALL: u32 = u32::from_be_bytes(*b"quia");

/// `NSApplicationTerminateReply`.
const CANCEL: usize = 0;
const NOW: usize = 1;

static REQUESTS: OnceLock<async_channel::Sender<()>> = OnceLock::new();

/// Add `applicationShouldTerminate:` to gpui's app delegate, which has none.
/// Call before the app runs: AppKit looks at the delegate once it is set.
pub(crate) fn install() {
    let added = AnyClass::get(c"GPUIApplicationDelegate").is_some_and(|delegate| {
        let imp: extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize = should_terminate;
        // SAFETY: `imp` has the signature the type encoding gives: it returns an
        // NSUInteger and takes self, _cmd and the application.
        unsafe {
            ffi::class_addMethod(
                std::ptr::from_ref(delegate).cast_mut(),
                sel!(applicationShouldTerminate:),
                std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize, Imp>(imp),
                c"Q@:@".as_ptr(),
            )
        }
        .as_bool()
    });
    if !added {
        tracing::warn!("Quit from the Dock won't ask first");
    }
}

/// Answer the refused quits.
pub(crate) fn listen(cx: &mut App) {
    let (tx, rx) = async_channel::unbounded();
    if REQUESTS.set(tx).is_err() {
        return;
    }
    cx.spawn(async move |cx| {
        while rx.recv().await.is_ok() {
            cx.update(crate::background::quit);
        }
    })
    .detach();
}

/// rspace's own quit also ends up here, but outside any Apple event.
extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> usize {
    let refused = current_event().is_some_and(|(id, reason)| asked_by_user(id, reason))
        && REQUESTS.get().is_some_and(|tx| tx.try_send(()).is_ok());
    if refused { CANCEL } else { NOW }
}

/// Logging out and shutting down also quit, but give a reason; holding them up
/// is not wanted.
fn asked_by_user(event: u32, reason: Option<u32>) -> bool {
    event == QUIT && reason.is_none_or(|r| r == QUIT_ALL)
}

/// The Apple event being handled: its ID and quit reason.
fn current_event() -> Option<(u32, Option<u32>)> {
    // SAFETY: documented NSAppleEventManager and NSAppleEventDescriptor methods,
    // called on the main thread with their declared types.
    unsafe {
        let manager: Retained<AnyObject> = msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
        let event: Option<Retained<AnyObject>> = msg_send![&manager, currentAppleEvent];
        let event = event?;
        let id: u32 = msg_send![&event, eventID];
        let reason: Option<Retained<AnyObject>> = msg_send![&event, attributeDescriptorForKeyword: REASON];
        Some((id, reason.map(|r| msg_send![&r, enumCodeValue])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_quit_the_user_asked_for_is_held() {
        assert!(asked_by_user(QUIT, None), "Dock");
        assert!(asked_by_user(QUIT, Some(QUIT_ALL)));
        for reason in [b"logo", b"rlgo", b"rrst", b"rsdn", b"rest", b"shut"] {
            assert!(!asked_by_user(QUIT, Some(u32::from_be_bytes(*reason))));
        }
        assert!(!asked_by_user(u32::from_be_bytes(*b"oapp"), None));
    }

    #[test]
    fn gpui_delegate_takes_the_hook() {
        install();
        let delegate = AnyClass::get(c"GPUIApplicationDelegate").expect("gpui's delegate class");
        assert!(delegate.responds_to(sel!(applicationShouldTerminate:)));
        assert!(current_event().is_none(), "rspace's own quit isn't an Apple event");
    }
}
