//! A display link that wakes the worker loop on the display's refresh (REPORT PERF-04).
//!
//! `NSView.displayLink(target:selector:)` (macOS 14) fires on the refresh of the display the
//! view is on, at a rate near `preferredFrameRateRange`, and stops by itself while that display
//! sleeps. Each firing marks a tick and ends the main run loop's wait, so frames start on a
//! refresh boundary instead of on the loop's own clock.

use std::sync::atomic::{AtomicBool, Ordering};

use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{AllocAnyThread, define_class, msg_send, sel};
use objc2_app_kit::NSView;
use objc2_foundation::{NSObject, NSRunLoop, NSRunLoopCommonModes};

use super::events::wake_main_loop;

/// Set by the link and taken by [`FrameLink::take_tick`]. One link per worker process.
static TICK: AtomicBool = AtomicBool::new(false);

/// `CAFrameRateRange` from `QuartzCore/CAFrameRateRange.h`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct CAFrameRateRange {
    minimum: f32,
    maximum: f32,
    preferred: f32,
}

// SAFETY: the layout matches the C struct: three `float` fields, in this order.
unsafe impl Encode for CAFrameRateRange {
    const ENCODING: Encoding = Encoding::Struct(
        "CAFrameRateRange",
        &[Encoding::Float, Encoding::Float, Encoding::Float],
    );
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements and `LinkTarget` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "FrameRustFrameLinkTarget"]
    struct LinkTarget;

    impl LinkTarget {
        /// Called on the main run loop, once per refresh the link is set to.
        #[unsafe(method(tick:))]
        fn tick(&self, _link: &AnyObject) {
            TICK.store(true, Ordering::Release);
            wake_main_loop();
        }
    }
);

/// A running `CADisplayLink` on the main run loop; invalidated on drop. Main thread only.
pub struct FrameLink {
    link: Retained<AnyObject>,
    _target: Retained<LinkTarget>,
    paused: bool,
}

impl std::fmt::Debug for FrameLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameLink")
            .field("paused", &self.paused)
            .finish_non_exhaustive()
    }
}

impl FrameLink {
    /// A link on the display `view` is on, asking for `fps` firings a second; `None` where
    /// `NSView` has no `displayLinkWithTarget:selector:` (before macOS 14).
    pub(crate) fn new(view: &NSView, fps: u32) -> Option<Self> {
        let selector = sel!(displayLinkWithTarget:selector:);
        // SAFETY: `respondsToSelector:` takes a selector and returns `BOOL`.
        let available: Bool = unsafe { msg_send![view, respondsToSelector: selector] };
        if !available.as_bool() {
            return None;
        }
        // SAFETY: a plain `init` on a freshly allocated `NSObject` subclass without ivars.
        let target: Retained<LinkTarget> = unsafe { msg_send![LinkTarget::alloc(), init] };
        // SAFETY: the method takes an object and a selector and returns an autoreleased
        // `CADisplayLink`, which `Retained` retains. `tick:` takes one object, as
        // `LinkTarget::tick` does; the link retains its target.
        let link: Option<Retained<AnyObject>> =
            unsafe { msg_send![view, displayLinkWithTarget: &*target, selector: sel!(tick:)] };
        let link = link?;
        // SAFETY: `addToRunLoop:forMode:` takes a run loop and a mode string. The common modes
        // include the default mode the worker loop waits in.
        unsafe {
            let _: () = msg_send![
                &*link,
                addToRunLoop: &*NSRunLoop::mainRunLoop(),
                forMode: NSRunLoopCommonModes
            ];
        }
        TICK.store(false, Ordering::Release);
        let this = Self {
            link,
            _target: target,
            paused: false,
        };
        this.set_rate(fps);
        Some(this)
    }

    /// Asks for `fps` firings a second. The display picks a rate it can show, which may be lower
    /// (25 on a 120 Hz display fires at 24), so a caller that sees slow ticks asks for more.
    pub fn set_rate(&self, fps: u32) {
        let fps = fps.max(1) as f32;
        let range = CAFrameRateRange {
            minimum: fps,
            maximum: fps,
            preferred: fps,
        };
        // SAFETY: `preferredFrameRateRange` is a `CAFrameRateRange` property of `CADisplayLink`.
        unsafe {
            let _: () = msg_send![&*self.link, setPreferredFrameRateRange: range];
        }
    }

    /// Stops or restarts the firings; a paused link does not wake the loop.
    pub fn set_paused(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        // SAFETY: `paused` is a `BOOL` property of `CADisplayLink`.
        unsafe {
            let _: () = msg_send![&*self.link, setPaused: Bool::new(paused)];
        }
        self.paused = paused;
        if paused {
            TICK.store(false, Ordering::Release);
        }
    }

    /// Whether the link fired since the last call.
    pub fn take_tick(&self) -> bool {
        TICK.swap(false, Ordering::AcqRel)
    }
}

impl Drop for FrameLink {
    fn drop(&mut self) {
        // SAFETY: `invalidate` removes the link from every run loop and releases its target.
        unsafe {
            let _: () = msg_send![&*self.link, invalidate];
        }
        TICK.store(false, Ordering::Release);
    }
}
