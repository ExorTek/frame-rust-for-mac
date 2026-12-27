//! Notification Center banners for the menu bar app, the macOS side of the Windows tray balloon.
//!
//! A click on a banner opens the manager window, like "Open Frame Rust" in the menu.

use std::cell::OnceCell;
use std::sync::atomic::{AtomicBool, Ordering};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, define_class, msg_send};
use objc2_foundation::{NSBundle, NSError, NSObject, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
    UNNotificationResponse, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};

use super::events::wake_main_loop;

/// One banner at a time: a newer announcement replaces the one still in Notification Center.
const REQUEST_ID: &str = "frame-rust.update";

/// Set by a click on a banner, taken by [`take_open_ui_click`]. Clicks arrive on any thread.
static OPEN_UI_CLICKED: AtomicBool = AtomicBool::new(false);

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements and `NotifyDelegate` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "FrameRustNotifyDelegate"]
    struct NotifyDelegate;

    unsafe impl NSObjectProtocol for NotifyDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for NotifyDelegate {
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive_response(
            &self,
            _center: &UNUserNotificationCenter,
            _response: &UNNotificationResponse,
            completion_handler: &block2::DynBlock<dyn Fn()>,
        ) {
            record_open_ui_click();
            completion_handler.call(());
        }
    }
);

impl NotifyDelegate {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        // SAFETY: `NSObject`'s designated initializer on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

thread_local! {
    /// The center holds its delegate weakly; this keeps it for the life of the main thread.
    static DELEGATE: OnceCell<Retained<NotifyDelegate>> = const { OnceCell::new() };
}

fn record_open_ui_click() {
    OPEN_UI_CLICKED.store(true, Ordering::Release);
    wake_main_loop();
}

/// Whether a banner was clicked since the last call.
pub(crate) fn take_open_ui_click() -> bool {
    OPEN_UI_CLICKED.swap(false, Ordering::AcqRel)
}

/// Notification Center serves only processes inside an app bundle; `currentNotificationCenter`
/// raises an exception in a bare binary such as `cargo run` or a test.
fn bundled() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
}

/// Shows a banner with `title` and `body`. Asks for permission the first time; nothing is shown
/// once the user has declined. Main thread only.
pub(crate) fn post(_mtm: MainThreadMarker, title: &str, body: &str) -> bool {
    if !bundled() {
        tracing::info!("not inside an app bundle: no notification");
        return false;
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    DELEGATE.with(|cell| {
        let delegate = cell.get_or_init(NotifyDelegate::new);
        center.setDelegate(Some(ProtocolObject::from_ref(&**delegate)));
    });

    let title = title.to_owned();
    let body = body.to_owned();
    // Asking again after the first answer returns that answer without a prompt.
    let on_answer = RcBlock::new(move |granted: Bool, error: *mut NSError| {
        if !granted.as_bool() {
            // SAFETY: the framework passes null or a valid `NSError` for the block's duration.
            let error = unsafe { error.as_ref() };
            tracing::info!(?error, "notifications not allowed");
            return;
        }
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&title));
        content.setBody(&NSString::from_str(&body));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(REQUEST_ID),
            &content,
            None,
        );
        let on_added = RcBlock::new(|error: *mut NSError| {
            // SAFETY: the framework passes null or a valid `NSError` for the block's duration.
            if let Some(error) = unsafe { error.as_ref() } {
                tracing::warn!(?error, "notification not shown");
            }
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, Some(&on_added));
    });
    center.requestAuthorizationWithOptions_completionHandler(
        UNAuthorizationOptions::Alert,
        &on_answer,
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_opens_the_ui_once() {
        assert!(!take_open_ui_click());
        record_open_ui_click();
        assert!(take_open_ui_click());
        assert!(!take_open_ui_click());
    }

    #[test]
    fn a_bare_binary_posts_nothing() {
        // The test binary is not inside an app bundle; posting must not reach the center.
        let Some(mtm) = MainThreadMarker::new() else {
            assert!(!bundled());
            return;
        };
        assert!(!post(mtm, "Frame Rust", "Update 9.9.9 is available"));
    }
}
