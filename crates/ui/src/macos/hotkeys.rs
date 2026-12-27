//! System-wide hotkeys through Carbon `RegisterEventHotKey`, which needs no permission.
//!
//! Ctrl+Option+P pauses or resumes, Ctrl+Option+M mutes, Ctrl+Option+N shows the next wallpaper.
//! Control-Option-R (or Control-Option-Shift-R) plays a stopped video again, while a wallpaper
//! has a play limit (#94). The user's own shortcuts (`AppSettings::shortcuts`) are registered
//! next to them.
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
    /// Play a video that stopped on its last picture again (#94).
    Replay,
    /// The user's own shortcut at this index of the keys given to [`GlobalHotkeys::set_custom`].
    Custom(usize),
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
const SHIFT_KEY: u32 = 0x0200;
const OPTION_KEY: u32 = 0x0800;
const CONTROL_KEY: u32 = 0x1000;
/// Virtual key code of R (`kVK_ANSI_R`).
const KEY_R: u32 = 15;
/// Hotkey id of the replay shortcuts, after [`BINDINGS`].
const REPLAY_ID: u32 = 10;
/// Hotkey id of the first of the user's own shortcuts.
const CUSTOM_ID_BASE: u32 = 100;
/// Virtual key codes of P, M and N.
const BINDINGS: [(u32, HotkeyAction); 3] = [
    (35, HotkeyAction::TogglePause),
    (46, HotkeyAction::ToggleMute),
    (45, HotkeyAction::NextWallpaper),
];

type Queue = RefCell<VecDeque<HotkeyAction>>;

fn action_for_id(id: u32) -> Option<HotkeyAction> {
    if let Some(at) = id.checked_sub(CUSTOM_ID_BASE) {
        return Some(HotkeyAction::Custom(at as usize));
    }
    if id == REPLAY_ID {
        return Some(HotkeyAction::Replay);
    }
    BINDINGS.get(id as usize).map(|(_, action)| *action)
}

/// The macOS virtual key code (`kVK_ANSI_*`, `kVK_F*` ...) of a key as `parse_shortcut` names it.
/// `Insert` has no key on a Mac keyboard and gives `None`.
fn mac_key_code(name: &str) -> Option<u32> {
    const LETTERS: [u32; 26] = [
        0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16,
        6,
    ];
    const DIGITS: [u32; 10] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
    const KEYPAD: [u32; 10] = [82, 83, 84, 85, 86, 87, 88, 89, 91, 92];
    const FUNCTION: [u32; 20] = [
        122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90,
    ];
    let index = |text: &str, len: usize, first: usize| {
        let number: usize = text.parse().ok()?;
        (first..first + len)
            .contains(&number)
            .then(|| number - first)
    };
    match name {
        "PageUp" => Some(116),
        "PageDown" => Some(121),
        "End" => Some(119),
        "Home" => Some(115),
        "Left" => Some(123),
        "Right" => Some(124),
        "Down" => Some(125),
        "Up" => Some(126),
        _ if name.len() == 1 => {
            let byte = name.as_bytes()[0];
            match byte {
                b'A'..=b'Z' => Some(LETTERS[usize::from(byte - b'A')]),
                b'0'..=b'9' => Some(DIGITS[usize::from(byte - b'0')]),
                _ => None,
            }
        }
        _ => {
            if let Some(number) = name.strip_prefix("Num") {
                return index(number, 10, 0).map(|at| KEYPAD[at]);
            }
            name.strip_prefix('F')
                .and_then(|number| index(number, 20, 1))
                .map(|at| FUNCTION[at])
        }
    }
}

/// Key code and Carbon modifiers of a shortcut such as `Ctrl+Alt+Down`, when `parse_shortcut`
/// accepts it and the key exists on a Mac keyboard. Alt is the Option key.
fn mac_shortcut(text: &str) -> Option<(u32, u32)> {
    let keys = frame_scene::parse_shortcut(text)?;
    let code = mac_key_code(text.rsplit('+').next()?)?;
    let modifiers = [
        (keys.ctrl, CONTROL_KEY),
        (keys.alt, OPTION_KEY),
        (keys.shift, SHIFT_KEY),
    ]
    .into_iter()
    .filter(|(wanted, _)| *wanted)
    .fold(0, |all, (_, modifier)| all | modifier);
    Some((code, modifiers))
}

/// Registers one hotkey; `None` when another app has it.
fn register(key_code: u32, modifiers: u32, id: u32) -> Option<*mut c_void> {
    let id = EventHotKeyId {
        signature: SIGNATURE,
        id,
    };
    let mut hotkey = ptr::null_mut();
    // SAFETY: plain registration; `hotkey` receives the reference the caller releases.
    let status = unsafe {
        RegisterEventHotKey(
            key_code,
            modifiers,
            id,
            GetApplicationEventTarget(),
            0,
            &raw mut hotkey,
        )
    };
    (status == 0).then_some(hotkey)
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
    /// The user's own shortcuts that are registered.
    custom_hotkeys: Vec<*mut c_void>,
    /// The replay shortcuts while held (see [`Self::set_replay`]); empty otherwise.
    replay_hotkeys: Vec<*mut c_void>,
    /// Whether the replay shortcuts were asked for.
    replay_wanted: bool,
    /// The keys last given to [`Self::set_custom`]; a [`HotkeyAction::Custom`] indexes them.
    custom: Vec<String>,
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
            match register(*key_code, CONTROL_KEY | OPTION_KEY, index as u32) {
                Some(hotkey) => hotkeys.push(hotkey),
                None => tracing::debug!("global hotkey for {action:?} is taken; skipping"),
            }
        }
        Ok(Self {
            handler,
            hotkeys,
            custom_hotkeys: Vec::new(),
            replay_hotkeys: Vec::new(),
            replay_wanted: false,
            custom: Vec::new(),
            queue,
        })
    }

    /// Registers the user's own shortcuts in place of the previous ones. Returns those another
    /// app has. Keys `parse_shortcut` refuses, or without a Mac key, are skipped.
    pub fn set_custom(&mut self, keys: &[String]) -> Vec<String> {
        self.release_custom();
        self.custom = keys.to_vec();
        let mut taken = Vec::new();
        for (id, text) in (CUSTOM_ID_BASE..).zip(keys) {
            let Some((code, modifiers)) = mac_shortcut(text) else {
                continue;
            };
            match register(code, modifiers, id) {
                Some(hotkey) => self.custom_hotkeys.push(hotkey),
                None => taken.push(text.clone()),
            }
        }
        taken
    }

    /// Takes or gives back the replay shortcuts, Control-Option-R and Control-Option-Shift-R.
    /// They are held only while some wallpaper needs them, so other apps keep them otherwise.
    pub fn set_replay(&mut self, wanted: bool) {
        if wanted == self.replay_wanted {
            return;
        }
        self.replay_wanted = wanted;
        if wanted {
            for (modifiers, label) in [
                (CONTROL_KEY | OPTION_KEY, "Control-Option-R"),
                (
                    CONTROL_KEY | OPTION_KEY | SHIFT_KEY,
                    "Control-Option-Shift-R",
                ),
            ] {
                match register(KEY_R, modifiers, REPLAY_ID) {
                    Some(hotkey) => self.replay_hotkeys.push(hotkey),
                    None => tracing::debug!("global hotkey {label} is taken; skipping"),
                }
            }
        } else {
            self.release_replay();
        }
    }

    fn release_replay(&mut self) {
        for hotkey in self.replay_hotkeys.drain(..) {
            // SAFETY: returned by `RegisterEventHotKey` and released only here.
            unsafe { UnregisterEventHotKey(hotkey) };
        }
    }

    /// The keys of the user's shortcut at `at`, as given to [`Self::set_custom`].
    pub fn custom_keys(&self, at: usize) -> Option<&str> {
        self.custom.get(at).map(String::as_str)
    }

    fn release_custom(&mut self) {
        for hotkey in self.custom_hotkeys.drain(..) {
            // SAFETY: returned by `RegisterEventHotKey` and released only here.
            unsafe { UnregisterEventHotKey(hotkey) };
        }
    }

    /// Drains the actions pressed since the last call.
    pub fn poll_actions(&mut self) -> Vec<HotkeyAction> {
        self.queue.borrow_mut().drain(..).collect()
    }
}

impl Drop for GlobalHotkeys {
    fn drop(&mut self) {
        self.release_custom();
        self.release_replay();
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
        assert_eq!(action_for_id(REPLAY_ID), Some(HotkeyAction::Replay));
        assert!(REPLAY_ID as usize >= BINDINGS.len() && REPLAY_ID < CUSTOM_ID_BASE);
        assert_eq!(mac_key_code("R"), Some(KEY_R));
        assert_eq!(action_for_id(100), Some(HotkeyAction::Custom(0)));
        assert_eq!(action_for_id(102), Some(HotkeyAction::Custom(2)));
    }

    #[test]
    fn key_names_map_to_mac_key_codes() {
        // The defaults use the same codes for P, M and N.
        assert_eq!(mac_key_code("P"), Some(35));
        assert_eq!(mac_key_code("M"), Some(46));
        assert_eq!(mac_key_code("N"), Some(45));
        assert_eq!(mac_key_code("A"), Some(0));
        assert_eq!(mac_key_code("Z"), Some(6));
        assert_eq!(mac_key_code("0"), Some(29));
        assert_eq!(mac_key_code("9"), Some(25));
        assert_eq!(mac_key_code("Num0"), Some(82));
        assert_eq!(mac_key_code("Num9"), Some(92));
        assert_eq!(mac_key_code("F1"), Some(122));
        assert_eq!(mac_key_code("F12"), Some(111));
        assert_eq!(mac_key_code("F20"), Some(90));
        assert_eq!(mac_key_code("Down"), Some(125));
        assert_eq!(mac_key_code("PageUp"), Some(116));
        for missing in ["Insert", "F21", "F0", "Num10", "a", "Enter"] {
            assert_eq!(mac_key_code(missing), None, "{missing}");
        }
    }

    #[test]
    fn shortcuts_map_alt_to_option() {
        assert_eq!(
            mac_shortcut("Ctrl+Alt+Down"),
            Some((125, CONTROL_KEY | OPTION_KEY))
        );
        assert_eq!(
            mac_shortcut("Alt+Shift+K"),
            Some((40, OPTION_KEY | SHIFT_KEY))
        );
        assert_eq!(mac_shortcut("Ctrl+F5"), Some((96, CONTROL_KEY)));
        // Refused by `parse_shortcut`: the app's own keys, and a letter with one modifier.
        assert_eq!(mac_shortcut("Ctrl+Alt+P"), None);
        assert_eq!(mac_shortcut("Ctrl+K"), None);
        // No Insert key on a Mac.
        assert_eq!(mac_shortcut("Ctrl+Insert"), None);
    }
}
