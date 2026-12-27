//! Runs inside `/usr/bin/perl`: asks `MediaRemote` on every change and writes [`NowPlaying`]
//! lines to stdout.

use std::ffi::{CStr, c_char, c_void};
use std::io::{BufRead, Write};
use std::ptr::NonNull;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use block2::{Block, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_app_kit::NSRunningApplication;
use objc2_foundation::{
    NSData, NSDate, NSDictionary, NSNotification, NSNotificationCenter, NSNumber, NSObjectProtocol,
    NSString,
};

use crate::protocol::{Command, MAX_ARTWORK_BYTES, NowPlaying, State};

const FRAMEWORK: &CStr = c"/System/Library/PrivateFrameworks/MediaRemote.framework/MediaRemote";
/// Lines go out at least this often, so the worker can tell the helper still runs.
const REFRESH: Duration = Duration::from_secs(30);
/// Notifications come in bursts on a track change; they are answered once.
const SETTLE: Duration = Duration::from_millis(150);
/// The longest wait for one `MediaRemote` answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(2);

/// Exit codes the worker logs.
const EXIT_EOF: i32 = 0;
const EXIT_NO_FRAMEWORK: i32 = 3;
const EXIT_STDOUT: i32 = 4;

const INFO_KEY_PREFIX: &str = "kMRMediaRemoteNowPlayingInfo";

/// `MRMediaRemoteCommand` values.
fn command_code(command: Command) -> u32 {
    match command {
        Command::Play => 0,
        Command::Pause => 1,
        Command::Toggle => 2,
        Command::Next => 4,
        Command::Previous => 5,
    }
}

type Queue = *mut c_void;
type RegisterFn = unsafe extern "C" fn(Queue);
type ObjectReplyFn = unsafe extern "C" fn(Queue, &Block<dyn Fn(*mut AnyObject)>);
type BoolReplyFn = unsafe extern "C" fn(Queue, &Block<dyn Fn(u8)>);
type PidReplyFn = unsafe extern "C" fn(Queue, &Block<dyn Fn(i32)>);
type ClientStringFn = unsafe extern "C" fn(*mut AnyObject) -> *mut NSString;
type SendCommandFn = unsafe extern "C" fn(u32, *mut c_void) -> u8;

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dispatch_get_global_queue(identifier: isize, flags: usize) -> Queue;
    fn dispatch_queue_create(label: *const c_char, attr: *mut c_void) -> Queue;
}

const RTLD_NOW: i32 = 0x2;

/// The `MediaRemote` calls used here. The framework stays loaded until the process exits: its
/// callbacks may still run on its queues, so it is never closed.
struct MediaRemote {
    register: RegisterFn,
    info: ObjectReplyFn,
    is_playing: Option<BoolReplyFn>,
    client: Option<ObjectReplyFn>,
    client_bundle_id: Option<ClientStringFn>,
    client_parent_bundle_id: Option<ClientStringFn>,
    pid: Option<PidReplyFn>,
    send_command: Option<SendCommandFn>,
    notifications: Vec<Retained<NSString>>,
}

impl MediaRemote {
    fn load() -> Option<Self> {
        // SAFETY: a fixed path to a system framework; `dlopen` has no other preconditions.
        let handle = unsafe { dlopen(FRAMEWORK.as_ptr(), RTLD_NOW) };
        if handle.is_null() {
            return None;
        }
        let symbol = |name: &CStr| {
            // SAFETY: `handle` is a live `dlopen` handle and `name` is NUL-terminated.
            let ptr = unsafe { dlsym(handle, name.as_ptr()) };
            (!ptr.is_null()).then_some(ptr)
        };
        let notifications = [
            c"kMRMediaRemoteNowPlayingInfoDidChangeNotification",
            c"kMRMediaRemoteNowPlayingApplicationIsPlayingDidChangeNotification",
            c"kMRMediaRemoteNowPlayingApplicationDidChangeNotification",
        ]
        .into_iter()
        .filter_map(|name| {
            let var = symbol(name)?.cast::<*mut NSString>();
            // SAFETY: each symbol is an exported `CFStringRef` constant; the string is
            // toll-free bridged to `NSString` and lives as long as the framework.
            unsafe { Retained::retain(*var) }
        })
        .collect();
        // SAFETY: each transmute turns a `MediaRemote` function symbol into its C signature;
        // a missing optional one stays `None`.
        unsafe {
            Some(Self {
                register: std::mem::transmute::<*mut c_void, RegisterFn>(symbol(
                    c"MRMediaRemoteRegisterForNowPlayingNotifications",
                )?),
                info: std::mem::transmute::<*mut c_void, ObjectReplyFn>(symbol(
                    c"MRMediaRemoteGetNowPlayingInfo",
                )?),
                is_playing: symbol(c"MRMediaRemoteGetNowPlayingApplicationIsPlaying")
                    .map(|p| std::mem::transmute::<*mut c_void, BoolReplyFn>(p)),
                client: symbol(c"MRMediaRemoteGetNowPlayingClient")
                    .map(|p| std::mem::transmute::<*mut c_void, ObjectReplyFn>(p)),
                client_bundle_id: symbol(c"MRNowPlayingClientGetBundleIdentifier")
                    .map(|p| std::mem::transmute::<*mut c_void, ClientStringFn>(p)),
                client_parent_bundle_id: symbol(c"MRNowPlayingClientGetParentAppBundleIdentifier")
                    .map(|p| std::mem::transmute::<*mut c_void, ClientStringFn>(p)),
                pid: symbol(c"MRMediaRemoteGetNowPlayingApplicationPID")
                    .map(|p| std::mem::transmute::<*mut c_void, PidReplyFn>(p)),
                send_command: symbol(c"MRMediaRemoteSendCommand")
                    .map(|p| std::mem::transmute::<*mut c_void, SendCommandFn>(p)),
                notifications,
            })
        }
    }

    /// The info dictionary of the now playing item, read into plain values on the reply queue.
    fn now_playing(&self) -> Option<Info> {
        let info = self.info;
        reply(
            move |queue, block: &Block<dyn Fn(*mut AnyObject)>| {
                // SAFETY: `info` is `MRMediaRemoteGetNowPlayingInfo`; queue and block are valid.
                unsafe { info(queue, block) }
            },
            |dict: *mut AnyObject| Info::read(dict),
        )
    }

    fn is_playing(&self) -> Option<bool> {
        let call = self.is_playing?;
        reply(
            move |queue, block: &Block<dyn Fn(u8)>| {
                // SAFETY: `call` is `MRMediaRemoteGetNowPlayingApplicationIsPlaying`.
                unsafe { call(queue, block) }
            },
            |playing: u8| playing != 0,
        )
    }

    /// The bundle id of the now playing client and of its parent app.
    fn client(&self) -> Option<(String, String)> {
        let call = self.client?;
        let bundle_id = self.client_bundle_id;
        let parent = self.client_parent_bundle_id;
        reply(
            move |queue, block: &Block<dyn Fn(*mut AnyObject)>| {
                // SAFETY: `call` is `MRMediaRemoteGetNowPlayingClient`.
                unsafe { call(queue, block) }
            },
            move |client: *mut AnyObject| {
                if client.is_null() {
                    return (String::new(), String::new());
                }
                let read = |getter: Option<ClientStringFn>| {
                    getter
                        .and_then(|getter| {
                            // SAFETY: `client` is the live client the reply passed in; the getters
                            // follow the Get rule, so the string is retained before use.
                            unsafe { Retained::retain(getter(client)) }
                        })
                        .map(|s| s.to_string())
                        .unwrap_or_default()
                };
                (read(bundle_id), read(parent))
            },
        )
    }

    fn pid(&self) -> Option<i32> {
        let call = self.pid?;
        reply(
            move |queue, block: &Block<dyn Fn(i32)>| {
                // SAFETY: `call` is `MRMediaRemoteGetNowPlayingApplicationPID`.
                unsafe { call(queue, block) }
            },
            |pid: i32| pid,
        )
    }

    fn send(&self, command: Command) {
        if let Some(send) = self.send_command {
            // SAFETY: `send` is `MRMediaRemoteSendCommand`; no options dictionary.
            unsafe { send(command_code(command), std::ptr::null_mut()) };
        }
    }

    /// The current state, with the cover only when its id differs from `sent_artwork`.
    fn snapshot(&self, sent_artwork: &mut String) -> NowPlaying {
        let Some(info) = self.now_playing() else {
            return NowPlaying::default();
        };
        let (bundle_id, parent_bundle_id) = self.client().unwrap_or_default();
        if info.title.is_empty() && bundle_id.is_empty() {
            return NowPlaying::default();
        }
        let playing = self.is_playing().unwrap_or(info.rate > 0.0);
        let pid = self.pid().unwrap_or(0);
        let app_name = if pid > 0 {
            NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
                .and_then(|app| app.localizedName())
                .map(|name| name.to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let artwork_id = if info.artwork_id.is_empty() {
            info.artwork
                .as_ref()
                .map(|a| format!("len:{}", a.len()))
                .unwrap_or_default()
        } else {
            info.artwork_id.clone()
        };
        let artwork = info
            .artwork
            .filter(|bytes| *sent_artwork != artwork_id && bytes.len() <= MAX_ARTWORK_BYTES);
        if artwork.is_some() {
            sent_artwork.clone_from(&artwork_id);
        }
        NowPlaying {
            state: if playing {
                State::Playing
            } else {
                State::Paused
            },
            title: info.title,
            artist: info.artist,
            album: info.album,
            duration: info.duration,
            position: info.position,
            bundle_id,
            parent_bundle_id,
            pid,
            app_name,
            artwork_id,
            artwork,
        }
    }
}

/// Calls `call` with a block on a global queue and waits up to [`ANSWER_TIMEOUT`] for the value
/// `map` makes of its argument, inside the block.
fn reply<A, T: Send + 'static>(
    call: impl FnOnce(Queue, &Block<dyn Fn(A)>),
    map: impl Fn(A) -> T + 'static,
) -> Option<T>
where
    A: objc2::encode::EncodeArgument + Copy + 'static,
{
    let (tx, rx) = mpsc::sync_channel(1);
    let block = RcBlock::new(move |arg: A| {
        let _ = tx.try_send(map(arg));
    });
    // SAFETY: no preconditions; QOS_CLASS_UTILITY.
    let queue = unsafe { dispatch_get_global_queue(0x11, 0) };
    call(queue, &block);
    rx.recv_timeout(ANSWER_TIMEOUT).ok()
}

/// The now playing info, read from the dictionary inside the reply.
#[derive(Debug, Default)]
struct Info {
    title: String,
    artist: String,
    album: String,
    duration: f64,
    position: f64,
    rate: f64,
    artwork_id: String,
    artwork: Option<Vec<u8>>,
}

impl Info {
    fn read(dict: *mut AnyObject) -> Self {
        // SAFETY: the reply passes a `CFDictionaryRef` (toll-free bridged to `NSDictionary`)
        // or null; it is retained before use.
        let Some(dict) =
            (unsafe { Retained::retain(dict.cast::<NSDictionary<NSString, AnyObject>>()) })
        else {
            return Self::default();
        };
        let get =
            |key: &str| dict.objectForKey(&NSString::from_str(&format!("{INFO_KEY_PREFIX}{key}")));
        let text = |key: &str| {
            get(key)
                .and_then(|v| v.downcast::<NSString>().ok())
                .map(|s| s.to_string())
                .unwrap_or_default()
        };
        let number = |key: &str| {
            get(key)
                .and_then(|v| v.downcast::<NSNumber>().ok())
                .map(|n| n.doubleValue())
                .filter(|v| v.is_finite())
                .unwrap_or(0.0)
        };
        let rate = number("PlaybackRate");
        let mut position = number("ElapsedTime");
        // The elapsed time is as of the timestamp; move it to now while playing.
        if let Some(stamp) = get("Timestamp").and_then(|v| v.downcast::<NSDate>().ok()) {
            position += rate * (-stamp.timeIntervalSinceNow()).max(0.0);
        }
        let duration = number("Duration");
        if duration > 0.0 {
            position = position.min(duration);
        }
        Self {
            title: text("Title"),
            artist: text("Artist"),
            album: text("Album"),
            duration,
            position: position.max(0.0),
            rate,
            artwork_id: text("ArtworkIdentifier"),
            artwork: get("ArtworkData")
                .and_then(|v| v.downcast::<NSData>().ok())
                .map(|data| data.to_vec())
                .filter(|bytes| !bytes.is_empty()),
        }
    }
}

enum Event {
    Changed,
    Command(Command),
    Eof,
}

/// Keeps the notification observers registered while it lives.
struct Observers {
    tokens: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

impl Observers {
    fn add(names: &[Retained<NSString>], tx: &Sender<Event>) -> Self {
        let center = NSNotificationCenter::defaultCenter();
        let tokens = names
            .iter()
            .map(|name| {
                let tx = tx.clone();
                let block = RcBlock::new(move |_: NonNull<NSNotification>| {
                    let _ = tx.send(Event::Changed);
                });
                // SAFETY: no object filter and no queue: the block runs on the posting thread
                // and only sends on a channel.
                unsafe {
                    center.addObserverForName_object_queue_usingBlock(
                        Some(name),
                        None,
                        None,
                        &block,
                    )
                }
            })
            .collect();
        Self { tokens }
    }
}

impl Drop for Observers {
    fn drop(&mut self) {
        let center = NSNotificationCenter::defaultCenter();
        for token in self.tokens.drain(..) {
            // SAFETY: `token` came from `addObserverForName…` on the same center.
            unsafe { center.removeObserver(token.as_ref()) };
        }
    }
}

/// Runs until stdin closes; returns the exit code.
pub(crate) fn run() -> i32 {
    let Some(remote) = MediaRemote::load() else {
        return EXIT_NO_FRAMEWORK;
    };
    let (tx, rx) = mpsc::channel();
    let stdin_tx = tx.clone();
    let _ = thread::Builder::new()
        .name("frame-mediaremote-stdin".to_string())
        .spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if let Some(command) = Command::parse(&line) {
                    let _ = stdin_tx.send(Event::Command(command));
                }
            }
            let _ = stdin_tx.send(Event::Eof);
        });
    let _observers = Observers::add(&remote.notifications, &tx);
    // SAFETY: a static label and a serial queue; the queue lives as long as the process.
    let queue =
        unsafe { dispatch_queue_create(c"frame.mediaremote".as_ptr(), std::ptr::null_mut()) };
    // SAFETY: `register` is `MRMediaRemoteRegisterForNowPlayingNotifications`; the queue is valid.
    unsafe { (remote.register)(queue) };
    let _ = tx.send(Event::Changed);

    let mut out = std::io::stdout().lock();
    let mut sent_artwork = String::new();
    loop {
        match rx.recv_timeout(REFRESH) {
            Ok(Event::Changed) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Event::Command(command)) => {
                remote.send(command);
                continue;
            }
            Ok(Event::Eof) | Err(RecvTimeoutError::Disconnected) => return EXIT_EOF,
        }
        // Let a burst of notifications settle; commands in between still go out at once.
        loop {
            match rx.recv_timeout(SETTLE) {
                Ok(Event::Changed) => {}
                Ok(Event::Command(command)) => remote.send(command),
                Ok(Event::Eof) | Err(RecvTimeoutError::Disconnected) => return EXIT_EOF,
                Err(RecvTimeoutError::Timeout) => break,
            }
        }
        let line = remote.snapshot(&mut sent_artwork).to_line();
        if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
            return EXIT_STDOUT;
        }
    }
}
