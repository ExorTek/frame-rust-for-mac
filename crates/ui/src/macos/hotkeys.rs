//! System-wide hotkeys through Carbon `RegisterEventHotKey`, which needs no permission.
//!
//! Ctrl+Option+P pauses or resumes, Ctrl+Option+M mutes, Ctrl+Option+N shows the next wallpaper.
//! Events are delivered while the main thread dispatches `NSApplication` events.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr;

/// Action triggered by a global hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    /// Pause / resume the wallpaper.
    TogglePause,
    /// Mute / unmute wallpaper audio.
    ToggleMute,
    /// Advance to the next wallpaper.
    NextWallpaper,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EventTypeSpec {
    class: u32,
    kind: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyId {
    signature: u32,
    id: u32,
}

type Handler = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: Handler,
        count: usize,
        types: *const EventTypeSpec,
        user_data: *mut c_void,
        out: *mut *mut c_void,
    ) -> i32;
    fn RemoveEventHandler(handler: *mut c_void) -> i32;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyId,
        target: *mut c_void,
        options: u32,
        out: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(hotkey: *mut c_void) -> i32;
    fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        desired_type: u32,
        actual_type: *mut u32,
        buffer_size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> i32;
}

const EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const EVENT_HOTKEY_PRESSED: u32 = 5;
const PARAM_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const TYPE_HOTKEY_ID: u32 = u32::from_be_bytes(*b"hkid");
const SIGNATURE: u32 = u32::from_be_bytes(*b"FrRs");
const OPTION_KEY: u32 = 0x0800;
const CONTROL_KEY: u32 = 0x1000;
/// Virtual key codes of P, M and N.
const BINDINGS: [(u32, HotkeyAction); 3] = [
    (35, HotkeyAction::TogglePause),
    (46, HotkeyAction::ToggleMute),
    (45, HotkeyAction::NextWallpaper),
];

type Queue = RefCell<VecDeque<HotkeyAction>>;

fn action_for_id(id: u32) -> Option<HotkeyAction> {
    BINDINGS.get(id as usize).map(|(_, action)| *action)
}

/// # Safety
///
/// `user_data` must be the `Queue` passed to `InstallEventHandler`, still alive.
unsafe extern "C" fn on_hotkey(
    _call: *mut c_void,
    event: *mut c_void,
    user_data: *mut c_void,
) -> i32 {
    let mut id = EventHotKeyId {
        signature: 0,
        id: 0,
    };
    // SAFETY: `id` is a writable `EventHotKeyID` of exactly the size passed.
    let status = unsafe {
        GetEventParameter(
            event,
            PARAM_DIRECT_OBJECT,
            TYPE_HOTKEY_ID,
            ptr::null_mut(),
            size_of::<EventHotKeyId>(),
            ptr::null_mut(),
            (&raw mut id).cast(),
        )
    };
    if status == 0
        && id.signature == SIGNATURE
        && let Some(action) = action_for_id(id.id)
    {
        // SAFETY: by this function's contract; `Drop` removes the handler before the queue.
        let queue = unsafe { &*user_data.cast::<Queue>() };
        if let Ok(mut queue) = queue.try_borrow_mut() {
            queue.push_back(action);
        }
    }
    0
}

/// Registered hotkeys; dropping releases them. Main thread only.
pub struct GlobalHotkeys {
    handler: *mut c_void,
    hotkeys: Vec<*mut c_void>,
    queue: Box<Queue>,
}

impl GlobalHotkeys {
    /// Registers the three shortcuts. A shortcut taken by another app is skipped.
    pub fn register_default() -> Result<Self, String> {
        let queue: Box<Queue> = Box::default();
        let spec = EventTypeSpec {
            class: EVENT_CLASS_KEYBOARD,
            kind: EVENT_HOTKEY_PRESSED,
        };
        let mut handler = ptr::null_mut();
        // SAFETY: `queue` is boxed, so its address is stable until `Drop` removes the handler.
        let status = unsafe {
            InstallEventHandler(
                GetApplicationEventTarget(),
                on_hotkey,
                1,
                &raw const spec,
                ptr::from_ref::<Queue>(&queue).cast_mut().cast(),
                &raw mut handler,
            )
        };
        if status != 0 {
            return Err(format!("InstallEventHandler failed: {status}"));
        }
        let mut hotkeys = Vec::with_capacity(BINDINGS.len());
        for (index, (key_code, action)) in BINDINGS.iter().enumerate() {
            let id = EventHotKeyId {
                signature: SIGNATURE,
                id: index as u32,
            };
            let mut hotkey = ptr::null_mut();
            // SAFETY: plain registration; `hotkey` receives the reference released in `Drop`.
            let status = unsafe {
                RegisterEventHotKey(
                    *key_code,
                    CONTROL_KEY | OPTION_KEY,
                    id,
                    GetApplicationEventTarget(),
                    0,
                    &raw mut hotkey,
                )
            };
            if status == 0 {
                hotkeys.push(hotkey);
            } else {
                tracing::debug!("global hotkey for {action:?} is taken; skipping ({status})");
            }
        }
        Ok(Self {
            handler,
            hotkeys,
            queue,
        })
    }

    /// Drains the actions pressed since the last call.
    pub fn poll_actions(&mut self) -> Vec<HotkeyAction> {
        self.queue.borrow_mut().drain(..).collect()
    }
}

impl Drop for GlobalHotkeys {
    fn drop(&mut self) {
        for hotkey in self.hotkeys.drain(..) {
            // SAFETY: returned by `RegisterEventHotKey` and released only here.
            unsafe { UnregisterEventHotKey(hotkey) };
        }
        // SAFETY: returned by `InstallEventHandler`; runs before `queue` is dropped.
        unsafe { RemoveEventHandler(self.handler) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_ids_map_to_actions() {
        assert_eq!(action_for_id(0), Some(HotkeyAction::TogglePause));
        assert_eq!(action_for_id(2), Some(HotkeyAction::NextWallpaper));
        assert_eq!(action_for_id(3), None);
    }
}
