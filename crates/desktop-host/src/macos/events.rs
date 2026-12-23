//! Main run loop wake-ups: display changes, pause signal changes and requests from other threads.
//!
//! The worker loop waits in the main run loop between polls. A display change, a system event
//! that can change a pause state, or a call to [`wake_main_loop`] ends that wait early, so a
//! worker can wait long while nothing happens.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplicationDidChangeScreenParametersNotification,
    NSWindowDidChangeOcclusionStateNotification, NSWorkspace,
    NSWorkspaceActiveSpaceDidChangeNotification, NSWorkspaceDidActivateApplicationNotification,
    NSWorkspaceScreensDidSleepNotification, NSWorkspaceScreensDidWakeNotification,
};
use objc2_core_foundation::{
    CFDictionary, CFNotificationCenter, CFNotificationName, CFNotificationSuspensionBehavior,
    CFRetained, CFRunLoop, CFRunLoopSource, CFString, kCFRunLoopCommonModes,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSNotificationName, NSObject,
    NSProcessInfoPowerStateDidChangeNotification,
};

/// Distributed notifications posted when the screen locks and unlocks.
const LOCK_NAMES: [&str; 2] = ["com.apple.screenIsLocked", "com.apple.screenIsUnlocked"];

// SAFETY: the signature matches `IOKit/ps/IOPowerSources.h`; the callback type is
// `void (*)(void *context)`.
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    /// A run loop source that calls `callback` when a power source changes, owned by the caller.
    fn IOPSNotificationCreateRunLoopSource(
        callback: unsafe extern "C-unwind" fn(context: *mut c_void),
        context: *mut c_void,
    ) -> Option<NonNull<CFRunLoopSource>>;
}

/// Set to end the current wait; taken by [`take_wake`].
static WAKE: AtomicBool = AtomicBool::new(false);
/// Set when the display configuration changed; taken by [`take_screens_changed`].
static SCREENS_CHANGED: AtomicBool = AtomicBool::new(false);
/// Set when a pause signal may have changed; taken by [`take_pause_event`].
static PAUSE_EVENT: AtomicBool = AtomicBool::new(false);
/// Its address identifies this process's distributed notification observer.
static LOCK_OBSERVER: u8 = 0;

/// Ends the main thread's current [`crate::DesktopHost::wait_for_events`] early, or the next one
/// if it is not waiting. Callable from any thread.
pub fn wake_main_loop() {
    WAKE.store(true, Ordering::Release);
    if let Some(main) = CFRunLoop::main() {
        main.stop();
    }
}

/// Marks the pause signals as changed and ends the current wait. Callable from any thread.
fn signal_pause() {
    PAUSE_EVENT.store(true, Ordering::Release);
    wake_main_loop();
}

/// Whether a wake was requested since the last call.
pub(crate) fn take_wake() -> bool {
    WAKE.swap(false, Ordering::AcqRel)
}

/// Whether the displays changed since the last call.
pub(crate) fn take_screens_changed() -> bool {
    SCREENS_CHANGED.swap(false, Ordering::AcqRel)
}

/// Whether a pause signal may have changed since the last call: the front app, the Space, the
/// lock state, Low Power Mode, the power source, display sleep or a wallpaper window's visibility.
pub(crate) fn take_pause_event() -> bool {
    PAUSE_EVENT.swap(false, Ordering::AcqRel)
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements and `SystemObserver` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "FrameRustSystemObserver"]
    struct SystemObserver;

    impl SystemObserver {
        #[unsafe(method(screensChanged:))]
        fn screens_changed(&self, _notification: &NSNotification) {
            SCREENS_CHANGED.store(true, Ordering::Release);
            WAKE.store(true, Ordering::Release);
        }

        /// May run on any thread: Low Power Mode changes are posted on a background queue.
        #[unsafe(method(pauseSignal:))]
        fn pause_signal(&self, _notification: &NSNotification) {
            signal_pause();
        }
    }
);

unsafe extern "C-unwind" fn on_lock_change(
    _center: *mut CFNotificationCenter,
    _observer: *mut c_void,
    _name: *const CFNotificationName,
    _object: *const c_void,
    _info: *const CFDictionary,
) {
    signal_pause();
}

unsafe extern "C-unwind" fn on_power_source_change(_context: *mut c_void) {
    signal_pause();
}

/// Observes display changes and the system events behind the pause signals while alive.
pub(crate) struct SystemEvents {
    observer: Retained<SystemObserver>,
    workspace: Retained<NSNotificationCenter>,
    power_source: Option<CFRetained<CFRunLoopSource>>,
}

impl std::fmt::Debug for SystemEvents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemEvents").finish_non_exhaustive()
    }
}

fn observe(
    center: &NSNotificationCenter,
    observer: &SystemObserver,
    selector: objc2::runtime::Sel,
    name: &NSNotificationName,
) {
    // SAFETY: both selectors take one `NSNotification`, as the methods of `SystemObserver` do;
    // the observer is removed in `SystemEvents::drop`, before it is freed.
    unsafe { center.addObserver_selector_name_object(observer, selector, Some(name), None) };
}

impl SystemEvents {
    /// Starts observing. Call on the main thread, whose run loop delivers the notifications.
    pub(crate) fn start() -> Self {
        let observer: Retained<SystemObserver> = {
            let this = SystemObserver::alloc().set_ivars(());
            // SAFETY: `NSObject`'s designated initializer on a freshly allocated instance.
            unsafe { msg_send![super(this), init] }
        };
        let default = NSNotificationCenter::defaultCenter();
        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: the names are immutable constants exported by AppKit and Foundation.
        unsafe {
            observe(
                &default,
                &observer,
                sel!(screensChanged:),
                NSApplicationDidChangeScreenParametersNotification,
            );
            for name in [
                NSProcessInfoPowerStateDidChangeNotification,
                NSWindowDidChangeOcclusionStateNotification,
            ] {
                observe(&default, &observer, sel!(pauseSignal:), name);
            }
            for name in [
                NSWorkspaceDidActivateApplicationNotification,
                NSWorkspaceActiveSpaceDidChangeNotification,
                NSWorkspaceScreensDidSleepNotification,
                NSWorkspaceScreensDidWakeNotification,
            ] {
                observe(&workspace, &observer, sel!(pauseSignal:), name);
            }
        }
        if let Some(center) = CFNotificationCenter::distributed_center() {
            for name in LOCK_NAMES {
                let name = CFString::from_static_str(name);
                // SAFETY: the observer is a static address and the callback reads nothing through
                // it; `on_lock_change` matches `CFNotificationCallback`. Delivered at once: an
                // accessory app is never active, so the default behaviour would hold them back.
                unsafe {
                    center.add_observer(
                        (&raw const LOCK_OBSERVER).cast(),
                        Some(on_lock_change),
                        Some(&name),
                        std::ptr::null(),
                        CFNotificationSuspensionBehavior::DeliverImmediately,
                    );
                }
            }
        }
        // SAFETY: the callback ignores its context; a "Create" function returns a reference the
        // caller releases.
        let power_source = unsafe {
            IOPSNotificationCreateRunLoopSource(on_power_source_change, std::ptr::null_mut())
                .map(|source| CFRetained::from_raw(source))
        };
        if let (Some(main), Some(source)) = (CFRunLoop::main(), &power_source) {
            // SAFETY: `kCFRunLoopCommonModes` is an immutable constant exported by CoreFoundation.
            main.add_source(Some(source), unsafe { kCFRunLoopCommonModes });
        }
        Self {
            observer,
            workspace,
            power_source,
        }
    }
}

impl Drop for SystemEvents {
    fn drop(&mut self) {
        if let (Some(main), Some(source)) = (CFRunLoop::main(), &self.power_source) {
            // SAFETY: as in `start`.
            main.remove_source(Some(source), unsafe { kCFRunLoopCommonModes });
        }
        if let Some(center) = CFNotificationCenter::distributed_center() {
            // SAFETY: removes the registrations made in `start`.
            unsafe { center.remove_every_observer((&raw const LOCK_OBSERVER).cast()) };
        }
        let observer: &AnyObject = &self.observer;
        // SAFETY: removes the registrations made in `start`.
        unsafe {
            NSNotificationCenter::defaultCenter().removeObserver(observer);
            self.workspace.removeObserver(observer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wake_is_taken_once() {
        wake_main_loop();
        assert!(take_wake());
        assert!(!take_wake());
    }

    #[test]
    fn observing_starts_and_stops() {
        drop(SystemEvents::start());
    }
}
