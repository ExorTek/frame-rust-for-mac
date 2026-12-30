//! The widgets on the desktop: one non-activating panel each, under one timer.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_int, c_void};
use std::fs::{File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::time::{Duration, Instant, SystemTime};

use frame_audio::MediaTransportCommand;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy,
    NSApplicationDidChangeScreenParametersNotification, NSBackingStoreType, NSColor, NSEvent,
    NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem, NSPanel, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
    NSWorkspaceScreensDidSleepNotification, NSWorkspaceScreensDidWakeNotification,
    NSWorkspaceSessionDidBecomeActiveNotification, NSWorkspaceSessionDidResignActiveNotification,
};
use objc2_core_foundation::{CFDictionary, CFRetained, CFString};
use objc2_core_graphics::{CGWindowLevelForKey, CGWindowLevelKey};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSNotificationName, NSObject, NSPoint, NSRect, NSRunLoop,
    NSRunLoopCommonModes, NSSize, NSString, NSTimer,
};
use objc2_quartz_core::{CALayer, CATransaction};

use super::edges;
use super::glass::{self, GlassRegion, GlassViews};
use super::placement::{self, Area};
use super::preview::pictures;
use super::render::{Pictures, Renderer, ViewState};
use super::scenery::{self, Scenery};
use super::sources::{Sources, names, set_cities};
use super::surface::Surface;
use super::weather;
use crate::backdrop::Backdrop;
use crate::bind;
use crate::config::{self, Config, Hover, Instance, MAX_SCALE, MIN_SCALE, Paths, Place};
use crate::format::{Action, Kind};
use crate::library::{Entry, Library};
use crate::value::Values;

/// How often sources are read, and how often while bars move or nothing is seen.
const TICK: u32 = 200;
const ANIMATED_TICK: u32 = 33;
const HIDDEN_TICK: u32 = 1000;
/// How often the pointer is looked for when a widget gives way to it.
const HOVER_TICK: u32 = 80;

/// Snap distance in points.
const SNAP_WITHIN: i32 = 12;

/// `flock` flags.
const LOCK_EX: c_int = 2;
const LOCK_NB: c_int = 4;
const LOCK_UN: c_int = 8;

/// `NSMenuItem` states (`NSControlStateValueOn` / `Off`).
const STATE_ON: isize = 1;
const STATE_OFF: isize = 0;

// SAFETY: signatures match POSIX `<sys/file.h>` and `<unistd.h>` on macOS.
unsafe extern "C" {
    fn flock(fd: c_int, operation: c_int) -> c_int;
    fn getppid() -> c_int;
}

// SAFETY: signatures match `CoreGraphics/CGSession.h` and `CoreFoundation/CFBase.h`.
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> Option<NonNull<CFDictionary>>;
}

// SAFETY: signatures match `CoreFoundation/CFBase.h` and `CFNumber.h`.
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: *const c_void) -> bool;
}

/// How the host is started.
#[derive(Debug, Clone)]
pub struct Options {
    pub paths: Paths,
    /// Language of the right-click menu, such as `tr`.
    pub language: String,
    /// Stop after this long, for tests.
    pub max_seconds: Option<u64>,
}

/// One display in global top-down points (origin at the primary display's top-left).
#[derive(Debug, Clone, PartialEq)]
struct MonitorArea {
    name: String,
    work: Area,
    bounds: Area,
    /// Backing scale factor (pixels per point: 2.0 on Retina, 1.0 on standard).
    scale: f32,
    primary: bool,
}

/// Each display's work-area size in points, for `edges::load_places`.
fn work_sizes(screens: &[MonitorArea]) -> Vec<(String, [f32; 2])> {
    screens
        .iter()
        .map(|m| {
            (
                m.name.clone(),
                [m.work.width() as f32, m.work.height() as f32],
            )
        })
        .collect()
}

/// Converts a `MonitorInfo` rectangle (top-left in points, size in physical pixels) to top-down
/// global points.
fn monitor_rect_points(r: frame_desktop_host::PixelRect, scale: f32) -> Area {
    let scale = f64::from(scale.max(0.1));
    let width = (f64::from(r.right - r.left) / scale).round() as i32;
    let height = (f64::from(r.bottom - r.top) / scale).round() as i32;
    Area {
        left: r.left,
        top: r.top,
        right: r.left + width,
        bottom: r.top + height,
    }
}

fn monitors() -> Vec<MonitorArea> {
    frame_desktop_host::enumerate_monitors()
        .map(|list| {
            list.into_iter()
                .map(|m| {
                    let scale = m.scale_factor().max(0.1);
                    MonitorArea {
                        work: monitor_rect_points(m.work_area, scale),
                        bounds: monitor_rect_points(m.bounds, scale),
                        scale,
                        primary: m.is_primary,
                        name: m.device_name,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Height of the primary display in points; AppKit measures Y upward from its bottom edge.
fn primary_height_points(screens: &[MonitorArea]) -> f64 {
    screens
        .iter()
        .find(|m| m.primary)
        .or_else(|| screens.first())
        .map_or(0.0, |m| f64::from(m.bounds.height()))
}

/// Converts a top-down global point rectangle to an AppKit `NSRect` (origin bottom-left of primary).
fn area_to_appkit(rect: Area, primary_height: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(
            f64::from(rect.left),
            primary_height - f64::from(rect.bottom),
        ),
        NSSize::new(
            f64::from(rect.width().max(0)),
            f64::from(rect.height().max(0)),
        ),
    )
}

/// Converts an AppKit `NSRect` (origin bottom-left of primary) to a top-down global point rectangle.
fn appkit_to_area(rect: NSRect, primary_height: f64) -> Area {
    let left = rect.origin.x.round() as i32;
    let top = (primary_height - (rect.origin.y + rect.size.height)).round() as i32;
    let width = rect.size.width.round() as i32;
    let height = rect.size.height.round() as i32;
    Area {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

/// Widget size in points for a design size and user scale.
fn widget_points(size: [f32; 2], instance_scale: f32) -> (i32, i32) {
    let scale = instance_scale.clamp(MIN_SCALE, MAX_SCALE);
    (
        (size[0] * scale).ceil().max(1.0) as i32,
        (size[1] * scale).ceil().max(1.0) as i32,
    )
}

/// Converts `(monitor work area, design units, instance scale)` to top-down global points.
fn widget_frame_points(
    work: Area,
    place_x: f32,
    place_y: f32,
    widget_size: [f32; 2],
    instance_scale: f32,
) -> Area {
    let (width, height) = widget_points(widget_size, instance_scale);
    let left = work.left + place_x.round() as i32;
    let top = work.top + place_y.round() as i32;
    Area {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

/// Converts `(monitor work area, design units, instance scale)` directly to an AppKit window frame.
#[cfg(test)]
fn place_to_appkit_frame(
    work: Area,
    place_x: f32,
    place_y: f32,
    widget_size: [f32; 2],
    instance_scale: f32,
    primary_height: f64,
) -> NSRect {
    let area = widget_frame_points(work, place_x, place_y, widget_size, instance_scale);
    area_to_appkit(area, primary_height)
}

/// Converts a top-down global point frame back to a `Place` in design units from `monitor.work`.
fn frame_to_place(frame: Area, monitor: &MonitorArea) -> Place {
    Place {
        monitor: monitor.name.clone(),
        x: (frame.left - monitor.work.left) as f32,
        y: (frame.top - monitor.work.top) as f32,
    }
}

/// Resolves a saved `place` against `screens`, returning `(monitor_index, area, used_free_spot)`.
/// A missing place, a disconnected monitor, or a place outside every screen moves to the primary
/// screen via `placement::free_spot`.
fn resolve_place(
    screens: &[MonitorArea],
    place: Option<&Place>,
    widget_size: [f32; 2],
    instance_scale: f32,
    taken: &[Area],
) -> Option<(usize, Area, bool)> {
    let primary = screens
        .iter()
        .position(|m| m.primary)
        .or_else(|| (!screens.is_empty()).then_some(0))?;
    let (width, height) = widget_points(widget_size, instance_scale);
    if let Some(p) = place
        && p.x.is_finite()
        && p.y.is_finite()
        && let Some(mi) = screens.iter().position(|m| m.name == p.monitor)
    {
        let work = screens[mi].work;
        let raw = widget_frame_points(work, p.x, p.y, widget_size, instance_scale);
        if screens.iter().any(|s| s.bounds.overlaps(&raw)) {
            let x = raw
                .left
                .clamp(work.left, (work.right - width).max(work.left));
            let y = raw
                .top
                .clamp(work.top, (work.bottom - height).max(work.top));
            return Some((
                mi,
                Area {
                    left: x,
                    top: y,
                    right: x + width,
                    bottom: y + height,
                },
                false,
            ));
        }
    }
    let work = screens[primary].work;
    let (x, y) = placement::free_spot(work, width, height, taken);
    let x = x.clamp(work.left, (work.right - width).max(work.left));
    let y = y.clamp(work.top, (work.bottom - height).max(work.top));
    Some((
        primary,
        Area {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        },
        true,
    ))
}

/// Whether some of the widget shows the wallpaper through glass.
fn has_glass(widget: &Widget) -> bool {
    widget.entry.widget.elements.iter().any(bind::has_glass)
}

/// The monitor holding the centre of `at`, else the primary one.
fn monitor_of(monitors: &[MonitorArea], at: Area) -> Option<&MonitorArea> {
    let (x, y) = (at.left + at.width() / 2, at.top + at.height() / 2);
    monitors
        .iter()
        .find(|m| {
            x >= m.bounds.left && x < m.bounds.right && y >= m.bounds.top && y < m.bounds.bottom
        })
        .or_else(|| monitors.iter().find(|m| m.primary))
        .or_else(|| monitors.first())
}

/// Whether the macOS login session is currently locked.
fn session_locked() -> bool {
    // SAFETY: `CGSessionCopyCurrentDictionary` returns a +1 retained `CFDictionary`.
    let Some(dict) = (unsafe { CGSessionCopyCurrentDictionary().map(|p| CFRetained::from_raw(p)) })
    else {
        return false;
    };
    let key = CFString::from_static_str("CGSSessionScreenIsLocked");
    let key_ptr: *const c_void = CFRetained::as_ptr(&key).as_ptr().cast();
    // SAFETY: `key_ptr` is a valid `CFStringRef`.
    let raw = unsafe { dict.value(key_ptr) };
    if raw.is_null() {
        return false;
    }
    // SAFETY: checks CFTypeID before reading `CFBooleanGetValue`.
    unsafe { CFGetTypeID(raw) == CFBooleanGetTypeID() && CFBooleanGetValue(raw) }
}

/// What a view callback needs without borrowing `Host`.
#[derive(Default, Clone)]
struct Shared {
    /// Visible buttons, in the view's top-down points.
    buttons: Vec<Area>,
    locked: bool,
    /// Other widgets' rectangles in top-down global points, for snapping.
    others: Vec<Area>,
}

#[derive(Clone, Copy)]
struct DragState {
    grab_dx: f64,
    grab_dy: f64,
    width: f64,
    height: f64,
    moved: bool,
}

thread_local! {
    static NEXT_ID: Cell<u64> = const { Cell::new(1) };
    static SHARED: RefCell<BTreeMap<u64, Shared>> = const { RefCell::new(BTreeMap::new()) };
    static SCREENS: RefCell<Vec<MonitorArea>> = const { RefCell::new(Vec::new()) };
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

fn next_window_id() -> u64 {
    NEXT_ID.with(|cell| {
        let id = cell.get();
        cell.set(id.wrapping_add(1));
        id
    })
}

struct WidgetViewIvars {
    window_id: u64,
    clicking_button: Cell<bool>,
    drag: Cell<Option<DragState>>,
}

define_class!(
    // SAFETY: `NSView` subclass used only on the main thread; no custom `Drop`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "FrameRustWidgetView"]
    #[ivars = WidgetViewIvars]
    struct WidgetView;

    impl WidgetView {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if event
                .modifierFlags()
                .contains(NSEventModifierFlags::Control)
            {
                self.open_context_menu(event);
                return;
            }
            let (x, y) = view_point(self, event);
            let id = self.ivars().window_id;
            let (hit_button, locked) = SHARED.with_borrow(|shared| {
                shared.get(&id).map_or((false, true), |s| {
                    let hit = s
                        .buttons
                        .iter()
                        .any(|b| x >= b.left && x < b.right && y >= b.top && y < b.bottom);
                    (hit, s.locked)
                })
            });
            if hit_button {
                self.ivars().clicking_button.set(true);
                self.ivars().drag.set(None);
                return;
            }
            self.ivars().clicking_button.set(false);
            if locked {
                return;
            }
            let Some(window) = self.window() else {
                return;
            };
            let mouse = NSEvent::mouseLocation();
            let frame = window.frame();
            self.ivars().drag.set(Some(DragState {
                grab_dx: mouse.x - frame.origin.x,
                grab_dy: mouse.y - frame.origin.y,
                width: frame.size.width,
                height: frame.size.height,
                moved: false,
            }));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, _event: &NSEvent) {
            let Some(mut drag) = self.ivars().drag.get() else {
                return;
            };
            let Some(window) = self.window() else {
                return;
            };
            let id = self.ivars().window_id;
            let mouse = NSEvent::mouseLocation();
            let wanted_ns = NSRect::new(
                NSPoint::new(mouse.x - drag.grab_dx, mouse.y - drag.grab_dy),
                NSSize::new(drag.width, drag.height),
            );
            let origin = SCREENS.with_borrow(|screens| {
                let primary_h = primary_height_points(screens);
                if primary_h <= 0.0 {
                    return wanted_ns.origin;
                }
                let wanted = appkit_to_area(wanted_ns, primary_h);
                let Some(mon) = monitor_of(screens, wanted) else {
                    return wanted_ns.origin;
                };
                let snapped = SHARED.with_borrow(|shared| {
                    let others = shared.get(&id).map_or(&[][..], |s| s.others.as_slice());
                    placement::snap(wanted, mon.work, others, SNAP_WITHIN)
                });
                area_to_appkit(snapped, primary_h).origin
            });
            window.setFrameOrigin(origin);
            drag.moved = true;
            self.ivars().drag.set(Some(drag));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let id = self.ivars().window_id;
            if let Some(drag) = self.ivars().drag.take() {
                if drag.moved {
                    with_host(|host| host.moved_id(id));
                }
                return;
            }
            if self.ivars().clicking_button.replace(false) {
                let (x, y) = view_point(self, event);
                with_host(|host| host.click_id(id, x, y));
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            self.open_context_menu(event);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            let id = self.ivars().window_id;
            let (x, y) = view_point(self, event);
            with_host(|host| host.hover_id(id, x, y));
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            let id = self.ivars().window_id;
            let (x, y) = view_point(self, event);
            with_host(|host| host.hover_id(id, x, y));
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            let id = self.ivars().window_id;
            with_host(|host| host.leave_id(id));
        }
    }
);

impl WidgetView {
    fn new(mtm: MainThreadMarker, window_id: u64, frame: NSRect) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(WidgetViewIvars {
            window_id,
            clicking_button: Cell::new(false),
            drag: Cell::new(None),
        });
        // SAFETY: `initWithFrame:` is the designated initializer of `NSView`.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    fn open_context_menu(&self, event: &NSEvent) {
        let id = self.ivars().window_id;
        let opened = HOST.with(|slot| {
            let Ok(borrow) = slot.try_borrow() else {
                return None;
            };
            let host = borrow.as_ref()?;
            let i = host.find(id)?;
            Some((host.widgets[i].instance.clone(), host.language.clone()))
        });
        let Some((instance, language)) = opened else {
            return;
        };
        let loc = self.convertPoint_fromView(event.locationInWindow(), None);
        let chosen = choose(self.mtm(), self, loc, &instance, &language);
        if chosen == MENU_OPEN {
            open_app();
            return;
        }
        if chosen == 0 {
            return;
        }
        with_host(|host| {
            let Some(i) = host.find(id) else { return };
            match chosen {
                MENU_LOCK => host.change(i, |x| x.locked = !x.locked),
                MENU_TOP => host.change(i, |x| x.topmost = !x.topmost),
                MENU_REMOVE => host.remove(i),
                size if size > MENU_SIZE => {
                    host.change(i, |x| x.scale = (size - MENU_SIZE) as f32 / 100.0);
                }
                _ => {}
            }
        });
    }
}

/// Converts an event's window point to top-down points inside `view`.
fn view_point(view: &WidgetView, event: &NSEvent) -> (i32, i32) {
    let p = view.convertPoint_fromView(event.locationInWindow(), None);
    let height = view.bounds().size.height;
    (p.x.round() as i32, (height - p.y).round() as i32)
}

/// Runs `f` on the global `Host` if it is present and not currently borrowed.
fn with_host(f: impl FnOnce(&mut Host)) {
    HOST.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut()
            && let Some(host) = guard.as_mut()
        {
            f(host);
        }
    });
}

/// RAII owner for one widget's `NSPanel`, `WidgetView` and `NSTrackingArea`.
struct WidgetWindow {
    id: u64,
    panel: Retained<NSPanel>,
    /// Holds the glass views and, over them, the picture.
    container: Retained<NSView>,
    view: Retained<WidgetView>,
    tracking: Retained<NSTrackingArea>,
    glass: GlassViews,
}

impl WidgetWindow {
    fn new(mtm: MainThreadMarker, topmost: bool) -> Self {
        let id = next_window_id();
        let initial = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        let panel: Retained<NSPanel> = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            initial,
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: `Retained` owns the panel; AppKit must not release it again on close.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setHidesOnDeactivate(false);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setAcceptsMouseMovedEvents(true);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        let level = if topmost {
            CGWindowLevelForKey(CGWindowLevelKey::FloatingWindowLevelKey) as isize
        } else {
            CGWindowLevelForKey(CGWindowLevelKey::DesktopIconWindowLevelKey) as isize + 1
        };
        panel.setLevel(level);
        // Frames are drawn in sRGB; a window in the same space takes them as they are, where one in
        // the display's space had Core Animation convert each frame on the CPU.
        if let Some(class) = AnyClass::get(c"NSColorSpace") {
            // SAFETY: `+[NSColorSpace sRGBColorSpace]` returns a shared, autoreleased colour
            // space, and `-[NSWindow setColorSpace:]` takes one and keeps it.
            unsafe {
                let space: *mut AnyObject = msg_send![class, sRGBColorSpace];
                let _: () = msg_send![&*panel, setColorSpace: space];
            }
        }

        let view = WidgetView::new(mtm, id, initial);
        // Layer-hosting view: we own `layer.contents` so AppKit never clears it on expose/resize.
        let layer = CALayer::new();
        view.setLayer(Some(&layer));
        view.setWantsLayer(true);
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: `view` owns the tracking area and removes it in `WidgetWindow::drop`.
        let tracking = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                mtm.alloc(),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)),
                options,
                Some(&view),
                None,
            )
        };
        view.addTrackingArea(&tracking);
        let container = NSView::initWithFrame(mtm.alloc(), initial);
        container.addSubview(&view);
        panel.setContentView(Some(&container));
        Self {
            id,
            panel,
            container,
            view,
            tracking,
            glass: GlassViews::default(),
        }
    }

    fn area(&self, primary_height: f64) -> Area {
        appkit_to_area(self.panel.frame(), primary_height)
    }

    fn set_area(&self, rect: Area, primary_height: f64) {
        let frame = area_to_appkit(rect, primary_height);
        self.panel.setFrame_display(frame, false);
        let inside = NSRect::new(NSPoint::new(0.0, 0.0), frame.size);
        self.container.setFrame(inside);
        self.view.setFrame(inside);
    }

    fn set_image(&self, surface: &Surface, backing_scale: f32) -> bool {
        let Some(image) = surface.image() else {
            return false;
        };
        let Some(layer) = self.view.layer() else {
            return false;
        };
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        layer.setContentsScale(f64::from(backing_scale));
        // SAFETY: `CGImage` is toll-free accepted by `CALayer.setContents:`.
        unsafe {
            let obj: &AnyObject = &*(CFRetained::as_ptr(&image).as_ptr().cast::<AnyObject>());
            layer.setContents(Some(obj));
        }
        CATransaction::commit();
        true
    }
}

impl Drop for WidgetWindow {
    fn drop(&mut self) {
        self.glass.clear();
        SHARED.with_borrow_mut(|shared| shared.remove(&self.id));
        self.view.removeTrackingArea(&self.tracking);
        self.panel.orderOut(None);
        self.panel.close();
    }
}

define_class!(
    // SAFETY: `NSObject` subclass used only on the main thread; no custom `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FrameRustWidgetMenuTarget"]
    #[ivars = Cell<isize>]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(pick:))]
        fn pick(&self, item: &NSMenuItem) {
            self.ivars().set(item.tag());
        }
    }
);

impl MenuTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(Cell::new(0));
        // SAFETY: `NSObject`'s designated initializer on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    // SAFETY: `NSObject` subclass used only on the main thread; no custom `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FrameRustWidgetHostTarget"]
    struct HostTarget;

    impl HostTarget {
        #[unsafe(method(onTick:))]
        fn on_tick(&self, _timer: &NSTimer) {
            autoreleasepool(|_| {
                with_host(Host::tick);
            });
        }

        #[unsafe(method(onScreensChanged:))]
        fn on_screens_changed(&self, _notification: &NSNotification) {
            with_host(Host::place_all);
        }

        #[unsafe(method(onScreensDidSleep:))]
        fn on_screens_did_sleep(&self, _notification: &NSNotification) {
            with_host(|host| host.set_screens_asleep(true));
        }

        #[unsafe(method(onScreensDidWake:))]
        fn on_screens_did_wake(&self, _notification: &NSNotification) {
            with_host(|host| host.set_screens_asleep(false));
        }

        #[unsafe(method(onSessionResign:))]
        fn on_session_resign(&self, _notification: &NSNotification) {
            with_host(|host| host.set_session_inactive(true));
        }

        #[unsafe(method(onSessionBecome:))]
        fn on_session_become(&self, _notification: &NSNotification) {
            with_host(|host| host.set_session_inactive(false));
        }
    }
);

impl HostTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(());
        // SAFETY: `NSObject`'s designated initializer on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// RAII owner of the timer and AppKit/Workspace notification observers.
struct HostRuntime {
    target: Retained<HostTarget>,
    workspace_center: Retained<NSNotificationCenter>,
    timer: RefCell<Option<Retained<NSTimer>>>,
}

fn observe(
    center: &NSNotificationCenter,
    target: &HostTarget,
    selector: objc2::runtime::Sel,
    name: &NSNotificationName,
) {
    // SAFETY: all selectors take one `NSNotification`; observers are removed in `HostRuntime::drop`.
    unsafe { center.addObserver_selector_name_object(target, selector, Some(name), None) };
}

impl HostRuntime {
    fn new(mtm: MainThreadMarker) -> Self {
        let target = HostTarget::new(mtm);
        let default = NSNotificationCenter::defaultCenter();
        let workspace_center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: notification name statics are immutable constants exported by AppKit.
        unsafe {
            observe(
                &default,
                &target,
                sel!(onScreensChanged:),
                NSApplicationDidChangeScreenParametersNotification,
            );
            observe(
                &workspace_center,
                &target,
                sel!(onScreensDidSleep:),
                NSWorkspaceScreensDidSleepNotification,
            );
            observe(
                &workspace_center,
                &target,
                sel!(onScreensDidWake:),
                NSWorkspaceScreensDidWakeNotification,
            );
            observe(
                &workspace_center,
                &target,
                sel!(onSessionResign:),
                NSWorkspaceSessionDidResignActiveNotification,
            );
            observe(
                &workspace_center,
                &target,
                sel!(onSessionBecome:),
                NSWorkspaceSessionDidBecomeActiveNotification,
            );
        }
        Self {
            target,
            workspace_center,
            timer: RefCell::new(None),
        }
    }

    fn set_interval(&self, interval_ms: u32) {
        if let Some(old) = self.timer.borrow_mut().take() {
            old.invalidate();
        }
        let secs = f64::from(interval_ms) / 1000.0;
        // SAFETY: `onTick:` takes an `NSTimer` as `HostTarget` implements; timer is invalidated on drop.
        let timer = unsafe {
            NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                secs,
                &self.target,
                sel!(onTick:),
                None,
                true,
            )
        };
        // SAFETY: `NSRunLoopCommonModes` is an immutable Foundation constant.
        unsafe {
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        }
        *self.timer.borrow_mut() = Some(timer);
    }

    fn stop_timer(&self) {
        if let Some(old) = self.timer.borrow_mut().take() {
            old.invalidate();
        }
    }
}

impl Drop for HostRuntime {
    fn drop(&mut self) {
        self.stop_timer();
        let observer: &AnyObject = &self.target;
        // SAFETY: removes the registrations added in `HostRuntime::new`.
        unsafe {
            NSNotificationCenter::defaultCenter().removeObserver(observer);
            self.workspace_center.removeObserver(observer);
        }
    }
}

fn stop_app(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    app.stop(None);
    // Post a dummy event so `NSApplication::run` exits immediately.
    // SAFETY: `otherEventWithType:...` is a documented `NSEvent` class method; `context` may be nil.
    let event: Option<Retained<NSEvent>> = unsafe {
        msg_send![
            NSEvent::class(),
            otherEventWithType: NSEventType::ApplicationDefined,
            location: NSPoint::new(0.0, 0.0),
            modifierFlags: NSEventModifierFlags::empty(),
            timestamp: 0.0f64,
            windowNumber: 0isize,
            context: ptr::null::<AnyObject>(),
            subtype: 0i16,
            data1: 0isize,
            data2: 0isize
        ]
    };
    if let Some(event) = event {
        app.postEvent_atStart(&event, true);
    }
}

struct Menu {
    lock: &'static str,
    unlock: &'static str,
    top: &'static str,
    size: &'static str,
    remove: &'static str,
    open: &'static str,
}

fn menu_texts(language: &str) -> Menu {
    let (lock, unlock, top, size, remove, open) =
        match language.split(['-', '_']).next().unwrap_or("en") {
            "tr" => (
                "Kilitle",
                "Kilidi aç",
                "Hep üstte",
                "Boyut",
                "Widget'ı kaldır",
                "Frame Rust'ı aç",
            ),
            "zh" if language.eq_ignore_ascii_case("zh-TW") => (
                "鎖定",
                "解除鎖定",
                "永遠在最上層",
                "大小",
                "移除小工具",
                "開啟 Frame Rust",
            ),
            "zh" => (
                "锁定",
                "解锁",
                "总在最前",
                "大小",
                "移除小组件",
                "打开 Frame Rust",
            ),
            "es" => (
                "Bloquear",
                "Desbloquear",
                "Siempre visible",
                "Tamaño",
                "Quitar widget",
                "Abrir Frame Rust",
            ),
            "fr" => (
                "Verrouiller",
                "Déverrouiller",
                "Garder au premier plan",
                "Taille",
                "Retirer le widget",
                "Ouvrir Frame Rust",
            ),
            "pt" => (
                "Bloquear",
                "Desbloquear",
                "Manter à frente",
                "Tamanho",
                "Remover widget",
                "Abrir Frame Rust",
            ),
            "vi" => (
                "Khóa",
                "Mở khóa",
                "Luôn ở trên cùng",
                "Kích thước",
                "Gỡ widget",
                "Mở Frame Rust",
            ),
            "ru" => (
                "Закрепить",
                "Открепить",
                "Поверх окон",
                "Размер",
                "Убрать виджет",
                "Открыть Frame Rust",
            ),
            "ar" => (
                "قفل",
                "إلغاء القفل",
                "دائمًا في المقدمة",
                "الحجم",
                "إزالة الأداة",
                "افتح Frame Rust",
            ),
            "fa" => (
                "قفل کردن",
                "باز کردن قفل",
                "همیشه رو",
                "اندازه",
                "حذف ابزارک",
                "باز کردن Frame Rust",
            ),
            _ => (
                "Lock",
                "Unlock",
                "Keep on top",
                "Size",
                "Remove widget",
                "Open Frame Rust",
            ),
        };
    Menu {
        lock,
        unlock,
        top,
        size,
        remove,
        open,
    }
}

const MENU_LOCK: usize = 1;
const MENU_TOP: usize = 2;
const MENU_REMOVE: usize = 3;
const MENU_OPEN: usize = 4;
/// Ids from here on are sizes in percent.
const MENU_SIZE: usize = 100;
const SIZES: [usize; 6] = [75, 100, 125, 150, 175, 200];

/// Shows the right-click menu and returns what was chosen.
fn choose(
    mtm: MainThreadMarker,
    view: &WidgetView,
    location: NSPoint,
    instance: &Instance,
    language: &str,
) -> usize {
    let texts = menu_texts(language);
    let target = MenuTarget::new(mtm);
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let empty = NSString::from_str("");

    let add_item = |dst: &NSMenu, title: &str, tag: usize, checked: bool| {
        // SAFETY: `pick:` takes one `NSMenuItem` as implemented on `MenuTarget`.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(title),
                Some(sel!(pick:)),
                &empty,
            )
        };
        // SAFETY: `target` stays alive until after `popUpMenuPositioningItem_atLocation_inView`.
        unsafe { item.setTarget(Some(&target)) };
        item.setTag(tag as isize);
        item.setState(if checked { STATE_ON } else { STATE_OFF });
        dst.addItem(&item);
    };

    add_item(
        &menu,
        if instance.locked {
            texts.unlock
        } else {
            texts.lock
        },
        MENU_LOCK,
        false,
    );
    add_item(&menu, texts.top, MENU_TOP, instance.topmost);

    let sizes_menu = NSMenu::new(mtm);
    sizes_menu.setAutoenablesItems(false);
    let now_pct = (instance.scale * 100.0).round() as usize;
    for percent in SIZES {
        add_item(
            &sizes_menu,
            &format!("{percent}%"),
            MENU_SIZE + percent,
            now_pct == percent,
        );
    }
    // SAFETY: plain menu item holding a submenu.
    let size_parent = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            mtm.alloc(),
            &NSString::from_str(texts.size),
            None,
            &empty,
        )
    };
    size_parent.setSubmenu(Some(&sizes_menu));
    menu.addItem(&size_parent);

    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item(&menu, texts.open, MENU_OPEN, false);
    add_item(&menu, texts.remove, MENU_REMOVE, false);

    let _ = menu.popUpMenuPositioningItem_atLocation_inView(None, location, Some(view));
    usize::try_from(target.ivars().get()).unwrap_or(0)
}

/// Opens the app, which the host stands next to (either the `.app` bundle or a sibling binary).
fn open_app() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(folder) = exe.parent() else { return };
    // Inside `Frame Rust.app/Contents/Helpers/frame-tools` (or `Contents/MacOS/`): open the bundle.
    if let Some(contents) = folder.parent()
        && contents.file_name().is_some_and(|n| n == "Contents")
        && let Some(bundle) = contents.parent()
        && bundle.extension().is_some_and(|e| e == "app")
    {
        if let Err(err) = std::process::Command::new("/usr/bin/open")
            .arg(bundle)
            .spawn()
        {
            tracing::warn!("could not open the app bundle: {err}");
        }
        return;
    }
    let above = folder.parent().unwrap_or(folder);
    let found: Option<PathBuf> = [
        above.join("MacOS").join("frame-rust"),
        folder.join("frame-ui"),
        folder.join("frame-rust"),
    ]
    .into_iter()
    .find(|path| path.is_file());
    if let Some(app) = found
        && let Err(err) = std::process::Command::new(app).spawn()
    {
        tracing::warn!("could not open the app: {err}");
    }
}

/// When the list of widgets and the user's own widget files were last written.
type Stamp = [Option<SystemTime>; 3];

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

struct Widget {
    instance: Instance,
    entry: Entry,
    pictures: Pictures,
    paths: BTreeSet<String>,
    window: WidgetWindow,
    surface: Option<Surface>,
    drawn: Option<u64>,
    /// For one that moves with the sound: what stands before the first part that does, with the
    /// signature it was drawn for.
    still: Option<(u64, Vec<u8>)>,
    /// Glass the system draws under the picture (macOS 26 and later).
    glass: Vec<GlassRegion>,
    state: ViewState,
    /// User scale clamped to `[MIN_SCALE, MAX_SCALE]`.
    user_scale: f32,
    /// Backing scale of the monitor this widget sits on (1.0 or 2.0).
    backing_scale: f32,
    /// Pixels per design unit: `user_scale * backing_scale`.
    draw_scale: f32,
    /// How much of its opacity is shown, less while the pointer is on one that gives way.
    shown: f32,
}

impl Widget {
    /// What `shown` is on its way to, given the pointer in AppKit global points.
    fn goal(&self, pointer: NSPoint) -> f32 {
        if self.instance.hover == Hover::Stay {
            return 1.0;
        }
        let f = self.window.panel.frame();
        let over = pointer.x >= f.origin.x
            && pointer.x < f.origin.x + f.size.width
            && pointer.y >= f.origin.y
            && pointer.y < f.origin.y + f.size.height;
        match self.instance.hover {
            Hover::Fade if over => 0.2,
            Hover::Hide if over => 0.0,
            _ => 1.0,
        }
    }

    fn apply_alpha(&self) {
        self.window.panel.setAlphaValue(f64::from(
            (self.instance.opacity * self.shown).clamp(0.0, 1.0),
        ));
    }

    /// Lets the pointer through to what is behind, or not.
    fn pass_clicks(&self) {
        let pass =
            self.instance.click_through || (self.instance.hover == Hover::Hide && self.shown < 0.5);
        self.window.panel.setIgnoresMouseEvents(pass);
    }
}

struct Host {
    mtm: MainThreadMarker,
    paths: Paths,
    language: String,
    runtime: HostRuntime,
    renderer: Renderer,
    sources: Sources,
    /// The wallpaper behind glass the system does not draw.
    scenery: Scenery,
    values: Values,
    widgets: Vec<Widget>,
    screens: Vec<MonitorArea>,
    primary_height: f64,
    seen: Stamp,
    checked: Instant,
    interval: u32,
    deadline: Option<Instant>,
    parent_pid: c_int,
    screens_asleep: bool,
    session_inactive: bool,
    session_locked: bool,
    was_paused: bool,
    quitting: bool,
}

impl Host {
    fn stamp(&self) -> Stamp {
        let newest = std::fs::read_dir(&self.paths.folder)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|folder| modified(&folder.path().join("widget.json")))
            .max();
        [
            modified(&self.paths.config),
            modified(&self.paths.places),
            newest,
        ]
    }

    fn config(&self) -> Config {
        let mut config: Config = config::load(&self.paths.config);
        config.sanitize();
        config
    }

    fn is_paused(&self) -> bool {
        self.screens_asleep || self.session_inactive || self.session_locked
    }

    fn quit(&mut self) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        self.runtime.stop_timer();
        stop_app(self.mtm);
    }

    fn set_screens_asleep(&mut self, asleep: bool) {
        self.screens_asleep = asleep;
        self.apply_pause();
    }

    fn set_session_inactive(&mut self, inactive: bool) {
        self.session_inactive = inactive;
        self.apply_pause();
    }

    fn apply_pause(&mut self) {
        let paused = self.is_paused();
        if paused == self.was_paused {
            return;
        }
        self.was_paused = paused;
        self.sources.pause(paused);
        if !paused {
            self.sources.read(&mut self.values);
            self.draw_due();
        }
    }

    /// Makes the panels match the list of shown widgets.
    fn reload(&mut self) {
        self.seen = self.stamp();
        self.renderer.type_.forget_folders();
        let config = self.config();
        let shown: Vec<Instance> = config.instances.into_iter().filter(|i| i.enabled).collect();
        let ids = shown.iter().map(|i| i.widget.clone()).collect();
        let library = Library::only(&self.paths.folder, &ids);
        for broken in &library.broken {
            tracing::warn!("widget {}: {}", broken.id, broken.error);
        }
        if shown.is_empty() {
            self.widgets.clear();
            self.quit();
            return;
        }
        let mut old: BTreeMap<String, Widget> = std::mem::take(&mut self.widgets)
            .into_iter()
            .map(|w| (w.instance.id.clone(), w))
            .collect();
        for instance in shown {
            let before = old.remove(&instance.id);
            let entry = library.entries.get(&instance.widget).cloned().or_else(|| {
                // A file with a mistake while it is being edited keeps what it showed before.
                let broken = library.broken.iter().any(|b| b.id == instance.widget);
                before.as_ref().filter(|_| broken).map(|w| w.entry.clone())
            });
            let widget = match (before, entry) {
                (Some(mut widget), Some(entry))
                    if widget.entry.id == entry.id
                        && widget.instance.topmost == instance.topmost =>
                {
                    widget.instance = instance;
                    widget.pictures = pictures(&entry);
                    widget.paths = bind::paths(&entry.widget);
                    widget.entry = entry;
                    widget.drawn = None;
                    widget.still = None;
                    Some(widget)
                }
                (_before, entry) => entry.map(|entry| self.create(instance, entry)),
            };
            self.widgets.extend(widget);
        }
        // Any remaining entries in `old` drop and close their panels here.
        drop(old);

        let paths: BTreeSet<String> = self
            .widgets
            .iter()
            .flat_map(|w| w.paths.iter().cloned())
            .collect();
        self.sources.require(&paths);
        self.sources.read(&mut self.values);
        self.place_all();
    }

    fn create(&self, instance: Instance, entry: Entry) -> Widget {
        let window = WidgetWindow::new(self.mtm, instance.topmost);
        let user_scale = instance.scale.clamp(MIN_SCALE, MAX_SCALE);
        Widget {
            pictures: pictures(&entry),
            paths: bind::paths(&entry.widget),
            instance,
            entry,
            window,
            surface: None,
            drawn: None,
            still: None,
            glass: Vec::new(),
            state: ViewState::default(),
            user_scale,
            backing_scale: 1.0,
            draw_scale: user_scale,
            shown: 1.0,
        }
    }

    /// Puts every panel where it was left, or in a free spot, and draws it.
    fn place_all(&mut self) {
        self.screens = monitors();
        self.primary_height = primary_height_points(&self.screens);
        SCREENS.with_borrow_mut(|slot| slot.clone_from(&self.screens));

        let mut places = edges::load_places(&self.paths, &work_sizes(&self.screens));
        let mut added = false;
        let mut taken: Vec<Area> = Vec::new();
        // Those with a place first, so that new ones keep clear of them.
        let mut order: Vec<usize> = (0..self.widgets.len()).collect();
        order.sort_by_key(|&i| !places.places.contains_key(&self.widgets[i].instance.id));

        for i in order {
            let widget = &mut self.widgets[i];
            let saved = places.places.get(&widget.instance.id);
            let Some((mi, area, used_free_spot)) = resolve_place(
                &self.screens,
                saved,
                widget.entry.widget.size,
                widget.instance.scale,
                &taken,
            ) else {
                continue;
            };
            let monitor = &self.screens[mi];
            widget.user_scale = widget.instance.scale.clamp(MIN_SCALE, MAX_SCALE);
            widget.backing_scale = monitor.scale;
            widget.draw_scale = widget.user_scale * widget.backing_scale;
            if saved.is_none() && used_free_spot {
                added = true;
                places
                    .places
                    .insert(widget.instance.id.clone(), frame_to_place(area, monitor));
            }
            taken.push(area);
            widget.drawn = None;
            widget.still = None;
            widget.window.set_area(area, self.primary_height);
            widget.apply_alpha();
            widget.pass_clicks();
        }
        if added && let Err(err) = config::save(&self.paths.places, &places) {
            tracing::warn!("saving widget places: {err}");
        }
        self.seen = self.stamp();
        for i in 0..self.widgets.len() {
            self.share(i);
        }
        self.draw_due();
        for widget in &self.widgets {
            widget.window.panel.orderFrontRegardless();
        }
    }

    /// Records what the view callbacks of widget `i` need.
    fn share(&self, i: usize) {
        let widget = &self.widgets[i];
        let buttons = buttons(widget, &self.values_for(widget));
        let others = self
            .widgets
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, w)| w.window.area(self.primary_height))
            .collect();
        SHARED.with_borrow_mut(|shared| {
            shared.insert(
                widget.window.id,
                Shared {
                    buttons,
                    locked: widget.instance.locked,
                    others,
                },
            );
        });
    }

    fn values_for(&self, widget: &Widget) -> Values {
        let mut values = self.values.clone();
        widget
            .instance
            .apply_settings(&widget.entry.widget, &mut values);
        set_cities(&widget.entry.widget, &mut values);
        values.show_month(widget.state.month_offset);
        if has_glass(widget) {
            values.backdrop = self.behind(widget);
        }
        if widget.paths.iter().any(|p| p.starts_with("countdown.")) {
            let target = match values.get("settings.date") {
                Some(crate::value::Value::Text(text)) => text,
                _ => String::new(),
            };
            values.count_down(&target);
        }
        if widget.paths.iter().any(|p| p.starts_with("weather.")) {
            let text = |key: &str| match values.get(key) {
                Some(crate::value::Value::Text(text)) => text,
                _ => String::new(),
            };
            let city = text("settings.city");
            let imperial = text("settings.units") == "imperial";
            let reading = self.sources.weather.reading(&city, self.sources.language());
            weather::write(reading.as_ref(), imperial, &mut values);
        }
        values
    }

    /// The wallpaper where the widget is.
    fn behind(&self, widget: &Widget) -> Option<Backdrop> {
        let here = widget.window.area(self.primary_height);
        let screen = monitor_of(&self.screens, here)?;
        let scene = self.scenery.of(&screen.name)?;
        let share = scene.width as f32 / screen.bounds.width().max(1) as f32;
        Some(Backdrop {
            scene: std::sync::Arc::clone(scene),
            at: [
                (here.left - screen.bounds.left) as f32 * share,
                (here.top - screen.bounds.top) as f32 * share,
            ],
            scale: widget.user_scale * share,
        })
    }

    /// Keeps the pictures behind glass up to date; `true` when one changed.
    fn follow_wallpaper(&mut self) -> bool {
        if !self.scenery.due() || !self.widgets.iter().any(has_glass) {
            return false;
        }
        self.scenery.follow(&scenery::displays(self.mtm))
    }

    fn draw_due(&mut self) {
        self.draw(|_| true);
    }

    fn draw(&mut self, which: impl Fn(&Widget) -> bool) {
        for i in 0..self.widgets.len() {
            if !which(&self.widgets[i]) {
                continue;
            }
            let values = self.values_for(&self.widgets[i]);
            let sig = signature(&self.widgets[i], &values);
            if self.widgets[i].drawn == Some(sig) {
                continue;
            }
            if self.paint(i, &values) {
                self.widgets[i].drawn = Some(sig);
            }
        }
    }

    fn paint(&mut self, i: usize, values: &Values) -> bool {
        let widget = &mut self.widgets[i];
        let (pt_w, pt_h) = widget_points(widget.entry.widget.size, widget.user_scale);
        let width = (f64::from(pt_w) * f64::from(widget.backing_scale))
            .round()
            .max(1.0) as u32;
        let height = (f64::from(pt_h) * f64::from(widget.backing_scale))
            .round()
            .max(1.0) as u32;
        if widget
            .surface
            .as_ref()
            .is_none_or(|s| s.width() != width || s.height() != height)
        {
            widget.surface = Surface::new(width, height).ok();
            widget.still = None;
        }
        self.renderer
            .type_
            .use_folder(widget.entry.folder.as_deref(), &widget.entry.widget.fonts);
        let Some(surface) = widget.surface.take() else {
            return false;
        };
        let shown = self.paint_on(i, values, &surface);
        self.widgets[i].surface = Some(surface);
        shown
    }

    fn paint_on(&mut self, i: usize, values: &Values, surface: &Surface) -> bool {
        let widget = &mut self.widgets[i];
        // An instrument's case is drawn once; with every sound only its needles and lamps are.
        let count = widget.entry.widget.elements.len();
        let still = first_loud(&widget.entry.widget).filter(|first| *first > 0);
        let mut from = 0;
        // Elements drawn now, whose glass is reported again.
        let mut redrawn = 0..count;
        self.renderer.collect_glass(glass::native());
        self.renderer.take_glass();
        if let Some(first) = still {
            let now = signature_of(widget, values, 0..first);
            match &widget.still {
                Some((then, pixels)) if *then == now => {
                    surface.restore(pixels);
                    from = first;
                    redrawn = first..count;
                }
                _ => {
                    let drawn = self.renderer.draw_part(
                        surface,
                        &widget.entry.widget,
                        0..first,
                        values,
                        &widget.pictures,
                        widget.draw_scale,
                        widget.state,
                    );
                    if drawn.is_ok() {
                        widget.still = Some((now, surface.pixels().to_vec()));
                        from = first;
                    }
                }
            }
        }
        if let Err(err) = self.renderer.draw_part(
            surface,
            &widget.entry.widget,
            from..count,
            values,
            &widget.pictures,
            widget.draw_scale,
            widget.state,
        ) {
            tracing::warn!("drawing {}: {err}", widget.entry.id);
            if let Ok(renderer) = Renderer::new() {
                self.renderer = renderer;
            }
            return false;
        }
        let fresh = self.renderer.take_glass();
        widget.glass.retain(|g| !redrawn.contains(&g.element));
        widget.glass.extend(fresh);
        widget.glass.sort_by_key(|g| g.element);
        let mtm = MainThreadMarker::from(&*widget.window.view);
        let window = &mut widget.window;
        window.glass.sync(
            mtm,
            &window.container,
            &window.view,
            &widget.glass,
            widget.user_scale,
        );
        // Which buttons are there can change with what is drawn.
        let shown_buttons = buttons(widget, values);
        SHARED.with_borrow_mut(|shared| {
            if let Some(entry) = shared.get_mut(&widget.window.id) {
                entry.buttons = shown_buttons;
            }
        });
        widget.window.set_image(surface, widget.backing_scale)
    }

    /// Fades widgets that give way to the pointer; true while one is on its way.
    fn give_way(&mut self) -> bool {
        let pointer = NSEvent::mouseLocation();
        let mut moving = false;
        for widget in &mut self.widgets {
            let goal = widget.goal(pointer);
            if (widget.shown - goal).abs() < 0.01 {
                continue;
            }
            let step = (goal - widget.shown).clamp(-0.2, 0.2);
            widget.shown += step;
            moving = true;
            widget.apply_alpha();
            widget.pass_clicks();
        }
        moving
    }

    fn tick(&mut self) {
        if self.quitting {
            return;
        }
        if self.deadline.is_some_and(|at| Instant::now() >= at) {
            self.quit();
            return;
        }
        // SAFETY: `getppid` is always safe and read-only.
        if unsafe { getppid() } != self.parent_pid {
            tracing::info!("parent process exited; stopping widgets");
            self.quit();
            return;
        }
        if self.checked.elapsed() >= Duration::from_millis(900) {
            self.checked = Instant::now();
            self.session_locked = session_locked();
            self.apply_pause();
            if self.stamp() != self.seen {
                self.reload();
                if self.quitting {
                    return;
                }
            }
        }
        let paused = self.is_paused();
        if !paused {
            let changed = self.sources.read(&mut self.values);
            if self.follow_wallpaper() || changed.readings {
                self.draw_due();
            } else if changed.sound {
                self.draw(|widget| widget.paths.iter().any(|p| p.starts_with("audio.")));
            }
        }
        let gives_way = !paused && self.widgets.iter().any(|w| w.instance.hover != Hover::Stay);
        let fading = gives_way && self.give_way();
        let interval = if paused {
            HIDDEN_TICK
        } else if self.sources.animates() || fading {
            ANIMATED_TICK
        } else if gives_way {
            HOVER_TICK
        } else {
            TICK
        };
        if interval != self.interval {
            self.interval = interval;
            self.runtime.set_interval(interval);
        }
    }

    fn find(&self, window_id: u64) -> Option<usize> {
        self.widgets.iter().position(|w| w.window.id == window_id)
    }

    /// The button of widget `i` under a point of its view (top-down points).
    fn button_at(&self, i: usize, x: i32, y: i32) -> Option<(usize, Action)> {
        let widget = &self.widgets[i];
        let values = self.values_for(widget);
        let (x, y) = (x as f32 / widget.user_scale, y as f32 / widget.user_scale);
        widget
            .entry
            .widget
            .elements
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, e)| {
                let Kind::Button { action, .. } = e.kind else {
                    return None;
                };
                let (x, y) = turned(e, (x, y), &values, true);
                let inside = x >= e.x && x < e.x + e.w && y >= e.y && y < e.y + e.h;
                (inside && e.visible.as_ref().is_none_or(|c| bind::holds(c, &values)))
                    .then_some((index, action))
            })
    }

    fn click_id(&mut self, window_id: u64, x: i32, y: i32) {
        let Some(i) = self.find(window_id) else {
            return;
        };
        let Some((_, action)) = self.button_at(i, x, y) else {
            return;
        };
        match action {
            Action::MediaPrevious => self.sources.media_command(MediaTransportCommand::Previous),
            Action::MediaToggle => self.sources.media_command(MediaTransportCommand::PlayPause),
            Action::MediaNext => self.sources.media_command(MediaTransportCommand::Next),
            Action::CalendarPrevious => self.widgets[i].state.month_offset -= 1,
            Action::CalendarNext => self.widgets[i].state.month_offset += 1,
            Action::CalendarToday => self.widgets[i].state.month_offset = 0,
        }
        self.widgets[i].drawn = None;
        self.draw_due();
    }

    fn hover_id(&mut self, window_id: u64, x: i32, y: i32) {
        let Some(i) = self.find(window_id) else {
            return;
        };
        let hovered = self.button_at(i, x, y).map(|(index, _)| index);
        if self.widgets[i].state.hovered != hovered {
            self.widgets[i].state.hovered = hovered;
            self.widgets[i].drawn = None;
            self.draw_due();
        }
    }

    fn leave_id(&mut self, window_id: u64) {
        if let Some(i) = self.find(window_id)
            && self.widgets[i].state.hovered.take().is_some()
        {
            self.widgets[i].drawn = None;
            self.draw_due();
        }
    }

    fn change(&mut self, i: usize, change: impl FnOnce(&mut Instance)) {
        let id = self.widgets[i].instance.id.clone();
        let mut config = self.config();
        if let Some(instance) = config.instances.iter_mut().find(|x| x.id == id) {
            change(instance);
        }
        self.save_config(&config);
    }

    fn save_config(&mut self, config: &Config) {
        if let Err(err) = config::save(&self.paths.config, config) {
            tracing::warn!("saving widgets: {err}");
        }
        self.reload();
    }

    fn remove(&mut self, i: usize) {
        let id = self.widgets[i].instance.id.clone();
        let mut config = self.config();
        config.instances.retain(|x| x.id != id);
        self.save_config(&config);
    }

    /// Records where a dragged widget was left.
    fn moved_id(&mut self, window_id: u64) {
        let Some(i) = self.find(window_id) else {
            return;
        };
        let screens = monitors();
        let primary_h = primary_height_points(&screens);
        let here = self.widgets[i].window.area(primary_h);
        let Some(monitor) = monitor_of(&screens, here) else {
            return;
        };
        let mut places = edges::load_places(&self.paths, &work_sizes(&screens));
        places.places.insert(
            self.widgets[i].instance.id.clone(),
            frame_to_place(here, monitor),
        );
        if let Err(err) = config::save(&self.paths.places, &places) {
            tracing::warn!("saving widget places: {err}");
        }
        self.seen = self.stamp();
        let new_backing = monitor.scale;
        self.screens = screens;
        self.primary_height = primary_h;
        SCREENS.with_borrow_mut(|slot| slot.clone_from(&self.screens));
        // Moved to a monitor of another backing scale, it is redrawn at the new density.
        if (new_backing - self.widgets[i].backing_scale).abs() > f32::EPSILON {
            self.place_all();
        } else {
            for j in 0..self.widgets.len() {
                self.share(j);
            }
        }
    }
}

/// What a widget would show now, so that it is drawn only when that changes.
fn signature(widget: &Widget, values: &Values) -> u64 {
    signature_of(widget, values, 0..widget.entry.widget.elements.len())
}

/// The first element that moves with the sound.
fn first_loud(widget: &crate::format::Widget) -> Option<usize> {
    widget.elements.iter().position(|e| {
        matches!(e.kind, Kind::Spectrum { .. })
            || bind::templates(e).iter().any(|t| t.contains("{audio."))
            || e.visible.as_ref().is_some_and(|c| c.contains("{audio."))
    })
}

fn signature_of(widget: &Widget, values: &Values, part: std::ops::Range<usize>) -> u64 {
    let mut hash = DefaultHasher::new();
    widget.state.month_offset.hash(&mut hash);
    widget.state.hovered.hash(&mut hash);
    widget.draw_scale.to_bits().hash(&mut hash);
    for element in &widget.entry.widget.elements[part] {
        // What is hidden changes nothing until it shows.
        let shown = element
            .visible
            .as_ref()
            .is_none_or(|condition| bind::holds(condition, values));
        shown.hash(&mut hash);
        if !shown {
            continue;
        }
        let gauge_value = match &element.kind {
            Kind::Ring { value, .. } | Kind::Bar { value, .. } => Some(value.as_str()),
            _ => None,
        };
        for template in bind::templates(element) {
            // A gauge's value is taken below.
            let moves = element.rotate.as_deref() == Some(template)
                || element.shift.iter().flatten().any(|by| by == template);
            if template.contains('{') && Some(template) != gauge_value && !moves {
                bind::text(template, values).hash(&mut hash);
            }
        }
        // What is drawn from numbers, finer than they are written.
        match &element.kind {
            // To the pixel: a song's progress creeps far more finely than can be seen.
            Kind::Bar {
                value,
                max,
                vertical,
                ..
            } => {
                let length = if *vertical { element.h } else { element.w } * widget.draw_scale;
                gauge(value, *max, length, values).hash(&mut hash);
            }
            Kind::Ring {
                value, max, sweep, ..
            } => {
                let around = element.w.min(element.h) * widget.draw_scale * std::f32::consts::PI;
                gauge(value, *max, around * *sweep / 360.0, values).hash(&mut hash);
            }
            Kind::Graph { source, .. } => {
                if let Some(history) = values.history(source) {
                    for v in history {
                        v.to_bits().hash(&mut hash);
                    }
                }
            }
            Kind::Spectrum { .. } => {
                // In steps finer than a pixel of any widget.
                for v in &values.spectrum {
                    ((v * 200.0) as i32).hash(&mut hash);
                }
            }
            Kind::Image { source, .. } if source.trim() == "{media.cover}" => {
                values
                    .cover
                    .as_ref()
                    .map(|c| std::sync::Arc::as_ptr(c) as usize)
                    .hash(&mut hash);
            }
            Kind::Calendar { .. } => {
                (values.clock.year, values.clock.month, values.clock.day).hash(&mut hash);
            }
            Kind::Button { .. } => {
                bind::holds("{media.playing}", values).hash(&mut hash);
            }
            _ => {}
        }
        if let Some(behind) = values
            .backdrop
            .as_ref()
            .filter(|_| bind::has_glass(element))
        {
            behind.scene.id.hash(&mut hash);
            behind
                .at
                .map(|at| (at * 2.0).round() as i32)
                .hash(&mut hash);
        }
        // To half a degree and half a pixel: a minute hand creeps too slowly to follow closer.
        if let Some(rotate) = &element.rotate {
            ((bind::value(rotate, values) * 2.0).round() as i64).hash(&mut hash);
        }
        for by in element.shift.iter().flatten() {
            let pixels = bind::value(by, values) * f64::from(widget.draw_scale);
            ((pixels * 2.0).round() as i64).hash(&mut hash);
        }
    }
    hash.finish()
}

/// How many pixels of a gauge `length` long are filled.
fn gauge(value: &str, max: f32, length: f32, values: &Values) -> u32 {
    let share = (bind::value(value, values) as f32 / max.max(f32::EPSILON)).clamp(0.0, 1.0);
    (share * length).round() as u32
}

/// Where a point of an element is drawn, given how it is turned and moved; `back` goes from what
/// is seen to the element.
fn turned(
    e: &crate::format::Element,
    (x, y): (f32, f32),
    values: &Values,
    back: bool,
) -> (f32, f32) {
    let [px, py] = e.pivot.unwrap_or([e.x + e.w / 2.0, e.y + e.h / 2.0]);
    let angle = e
        .rotate
        .as_ref()
        .map_or(0.0, |a| bind::value(a, values) as f32)
        .to_radians();
    let [mx, my] = e.shift.as_ref().map_or([0.0; 2], |by| {
        [&by[0], &by[1]].map(|v| bind::value(v, values) as f32)
    });
    let around = |x: f32, y: f32, angle: f32| {
        let (sin, cos) = angle.sin_cos();
        let (dx, dy) = (x - px, y - py);
        (px + dx * cos - dy * sin, py + dx * sin + dy * cos)
    };
    if back {
        around(x - mx, y - my, -angle)
    } else {
        let (x, y) = around(x, y, angle);
        (x + mx, y + my)
    }
}

/// The buttons that are shown, in the view's top-down points.
fn buttons(widget: &Widget, values: &Values) -> Vec<Area> {
    widget
        .entry
        .widget
        .elements
        .iter()
        .filter(|e| matches!(e.kind, Kind::Button { .. }))
        .filter(|e| e.visible.as_ref().is_none_or(|c| bind::holds(c, values)))
        .map(|e| {
            let corners = [
                (e.x, e.y),
                (e.x + e.w, e.y),
                (e.x, e.y + e.h),
                (e.x + e.w, e.y + e.h),
            ]
            .map(|corner| turned(e, corner, values, false));
            let of = |pick: fn(&(f32, f32)) -> f32| {
                let all = corners.iter().map(pick);
                (
                    all.clone().fold(f32::MAX, f32::min),
                    all.fold(f32::MIN, f32::max),
                )
            };
            let ((left, right), (top, bottom)) = (of(|c| c.0), of(|c| c.1));
            Area {
                left: (left * widget.user_scale) as i32,
                top: (top * widget.user_scale) as i32,
                right: (right * widget.user_scale).ceil() as i32,
                bottom: (bottom * widget.user_scale).ceil() as i32,
            }
        })
        .collect()
}

/// Held while a host runs, so that only one runs per data folder.
struct Single(File);

impl Drop for Single {
    fn drop(&mut self) {
        // SAFETY: `self.0` holds a valid open descriptor locked in `single`.
        unsafe {
            let _ = flock(self.0.as_raw_fd(), LOCK_UN);
        }
    }
}

fn single(paths: &Paths) -> Option<Single> {
    let dir = paths.config.parent().unwrap_or_else(|| Path::new("."));
    let _ = std::fs::create_dir_all(dir);
    let lock_path = dir.join("widgets.lock");
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .ok()?;
    // SAFETY: `file.as_raw_fd()` is a valid open descriptor owned by `file`.
    let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
    (rc == 0).then_some(Single(file))
}

/// Shows the widgets until there are none enabled, `max_seconds` passes, or the parent process exits.
///
/// # Errors
/// When not on the main thread or when Core Graphics cannot be initialized.
pub fn run(options: Options) -> Result<(), String> {
    let Some(_single) = single(&options.paths) else {
        tracing::info!("widgets are already shown by another process");
        return Ok(());
    };
    let mtm = MainThreadMarker::new()
        .ok_or_else(|| "widgets host must run on the main thread".to_string())?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();

    // SAFETY: `getppid` is always safe and read-only.
    let parent_pid = unsafe { getppid() };
    let runtime = HostRuntime::new(mtm);
    let mut host = Host {
        mtm,
        scenery: Scenery::new(options.paths.config.parent().unwrap_or(Path::new("."))),
        paths: options.paths,
        language: options.language,
        runtime,
        renderer: Renderer::new().map_err(|e| e.to_string())?,
        sources: Sources::default(),
        values: Values::default(),
        widgets: Vec::new(),
        screens: Vec::new(),
        primary_height: 0.0,
        seen: [None; 3],
        checked: Instant::now(),
        interval: 0,
        deadline: options
            .max_seconds
            .map(|s| Instant::now() + Duration::from_secs(s)),
        parent_pid,
        screens_asleep: false,
        session_inactive: false,
        session_locked: session_locked(),
        was_paused: false,
        quitting: false,
    };
    host.values.names = names(&host.language);
    host.values.language.clone_from(&host.language);
    host.reload();
    if host.quitting {
        return Ok(());
    }
    host.interval = TICK;
    host.runtime.set_interval(TICK);
    HOST.with_borrow_mut(|slot| *slot = Some(host));

    app.run();

    HOST.with_borrow_mut(|slot| {
        let _ = slot.take();
    });
    SHARED.with_borrow_mut(BTreeMap::clear);
    SCREENS.with_borrow_mut(Vec::clear);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use frame_desktop_host::PixelRect;

    fn sample_screens() -> Vec<MonitorArea> {
        vec![
            // Primary Retina MacBook Pro: 1512x982 pt, menu bar 37 pt, Dock 70 pt at bottom.
            MonitorArea {
                name: "1".into(),
                bounds: Area {
                    left: 0,
                    top: 0,
                    right: 1512,
                    bottom: 982,
                },
                work: Area {
                    left: 0,
                    top: 37,
                    right: 1512,
                    bottom: 912,
                },
                scale: 2.0,
                primary: true,
            },
            // External 1920x1080 @ 1x to the right of primary, bottom aligned (top = -98).
            MonitorArea {
                name: "2".into(),
                bounds: Area {
                    left: 1512,
                    top: -98,
                    right: 3432,
                    bottom: 982,
                },
                work: Area {
                    left: 1512,
                    top: -73,
                    right: 3432,
                    bottom: 982,
                },
                scale: 1.0,
                primary: false,
            },
        ]
    }

    #[test]
    fn monitor_info_converts_to_top_down_points() {
        // Matches `desktop-host/src/macos/monitor.rs`: corner in points, size in pixels.
        let retina_work = PixelRect::new(0, 37, 3024, 37 + 1750);
        assert_eq!(
            monitor_rect_points(retina_work, 2.0),
            Area {
                left: 0,
                top: 37,
                right: 1512,
                bottom: 912,
            }
        );
        let right_retina = PixelRect::new(1512, 360, 1512 + 2560, 360 + 1440);
        assert_eq!(
            monitor_rect_points(right_retina, 2.0),
            Area {
                left: 1512,
                top: 360,
                right: 2792,
                bottom: 1080,
            }
        );
    }

    #[test]
    fn design_units_and_scale_convert_to_appkit_frame_and_back() {
        let screens = sample_screens();
        let primary_h = primary_height_points(&screens);
        assert_eq!(primary_h, 982.0);

        // Primary display: work top = 37, place = (100, 20), widget 200x100 at 1.5x => 300x150 pt.
        // Top-down rect: left=100, top=57, right=400, bottom=207.
        // AppKit origin.y = 982 - 207 = 775.
        let frame =
            place_to_appkit_frame(screens[0].work, 100.0, 20.0, [200.0, 100.0], 1.5, primary_h);
        assert_eq!(frame.origin.x, 100.0);
        assert_eq!(frame.origin.y, 775.0);
        assert_eq!(frame.size.width, 300.0);
        assert_eq!(frame.size.height, 150.0);

        let back = appkit_to_area(frame, primary_h);
        assert_eq!(
            frame_to_place(back, &screens[0]),
            Place {
                monitor: "1".into(),
                x: 100.0,
                y: 20.0,
            }
        );

        // Secondary display to the right: work = (1512, -73)..(3432, 982).
        // Place = (50, 10), widget 280x120 at 1.0x => top-down (1562, -63)..(1842, 57).
        // AppKit origin.y = 982 - 57 = 925.
        let right =
            place_to_appkit_frame(screens[1].work, 50.0, 10.0, [280.0, 120.0], 1.0, primary_h);
        assert_eq!(right.origin.x, 1562.0);
        assert_eq!(right.origin.y, 925.0);
        assert_eq!(right.size.width, 280.0);
        assert_eq!(right.size.height, 120.0);

        let right_back = appkit_to_area(right, primary_h);
        assert_eq!(
            frame_to_place(right_back, &screens[1]),
            Place {
                monitor: "2".into(),
                x: 50.0,
                y: 10.0,
            }
        );
    }

    #[test]
    fn place_outside_every_screen_moves_to_primary_via_free_spot() {
        let screens = sample_screens();
        let existing = Area {
            left: 1512 - placement::GAP - 280,
            top: 37 + placement::GAP,
            right: 1512 - placement::GAP,
            bottom: 37 + placement::GAP + 120,
        };
        let expected_spot = placement::free_spot(screens[0].work, 280, 120, &[existing]);

        // Coordinates far outside every display.
        let far = Place {
            monitor: "1".into(),
            x: 9000.0,
            y: 9000.0,
        };
        let (mi, area, used_free) =
            resolve_place(&screens, Some(&far), [280.0, 120.0], 1.0, &[existing]).unwrap();
        assert_eq!(mi, 0);
        assert!(used_free);
        assert_eq!((area.left, area.top), expected_spot);

        // Disconnected monitor id.
        let gone = Place {
            monitor: "999".into(),
            x: 40.0,
            y: 40.0,
        };
        let (mi, area, used_free) =
            resolve_place(&screens, Some(&gone), [280.0, 120.0], 1.0, &[existing]).unwrap();
        assert_eq!(mi, 0);
        assert!(used_free);
        assert_eq!((area.left, area.top), expected_spot);
    }

    #[test]
    fn single_lock_blocks_second_instance() {
        let dir =
            std::env::temp_dir().join(format!("frame-widgets-lock-test-{}", std::process::id()));
        let paths = Paths::in_data_folder(&dir);
        let first = single(&paths);
        assert!(first.is_some());
        assert!(single(&paths).is_none());
        drop(first);
        assert!(single(&paths).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
