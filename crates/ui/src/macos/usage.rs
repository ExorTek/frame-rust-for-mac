//! Resource use of the app and its helper processes for the menu bar menu: CPU time and memory
//! from `proc_pid_rusage`, GPU time per process from the Apple GPU driver's user clients
//! (`AGXDeviceUserClient` `AppUsage`), read through IOKit without elevated rights.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{CStr, c_char, c_void};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::macos_worker::phys_footprint_bytes;

type CFTypeRef = *const c_void;
type CFIndex = isize;
type IoObject = u32;

/// `kCFStringEncodingUTF8`.
const UTF8: u32 = 0x0800_0100;
/// `kCFNumberSInt64Type`.
const SINT64: isize = 4;

// SAFETY: the signatures match `CoreFoundation/CFBase.h`, `CFString.h`, `CFArray.h`,
// `CFDictionary.h` and `CFNumber.h`.
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    safe fn CFStringGetTypeID() -> usize;
    safe fn CFArrayGetTypeID() -> usize;
    safe fn CFDictionaryGetTypeID() -> usize;
    safe fn CFNumberGetTypeID() -> usize;
    fn CFStringCreateWithCString(alloc: CFTypeRef, s: *const c_char, encoding: u32) -> CFTypeRef;
    fn CFStringGetCString(s: CFTypeRef, buf: *mut c_char, size: CFIndex, encoding: u32) -> u8;
    fn CFArrayGetCount(array: CFTypeRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: CFIndex) -> CFTypeRef;
    fn CFDictionaryGetValue(dict: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    fn CFNumberGetValue(number: CFTypeRef, kind: isize, out: *mut c_void) -> u8;
}

// SAFETY: the signatures match `IOKit/IOKitLib.h`; `mach_port_t` and `io_object_t` are 32-bit.
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> CFTypeRef;
    fn IOServiceGetMatchingServices(main: u32, matching: CFTypeRef, out: *mut IoObject) -> i32;
    fn IOIteratorNext(iterator: IoObject) -> IoObject;
    fn IORegistryEntryGetChildIterator(
        entry: IoObject,
        plane: *const c_char,
        out: *mut IoObject,
    ) -> i32;
    fn IOObjectConformsTo(object: IoObject, class: *const c_char) -> u32;
    fn IOObjectRelease(object: IoObject) -> i32;
    fn IORegistryEntryCreateCFProperty(
        entry: IoObject,
        key: CFTypeRef,
        alloc: CFTypeRef,
        options: u32,
    ) -> CFTypeRef;
}

/// An owned IOKit object, released on drop.
struct IoHandle(IoObject);

impl Drop for IoHandle {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: `self.0` is a live object this handle owns.
            unsafe { IOObjectRelease(self.0) };
        }
    }
}

/// An owned (+1) Core Foundation object, released on drop.
struct Cf(CFTypeRef);

impl Cf {
    fn new(raw: CFTypeRef) -> Option<Self> {
        (!raw.is_null()).then_some(Self(raw))
    }

    fn string(s: &CStr) -> Option<Self> {
        // SAFETY: `s` is NUL-terminated; a null allocator means the default one.
        Self::new(unsafe { CFStringCreateWithCString(std::ptr::null(), s.as_ptr(), UTF8) })
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a non-null object this wrapper owns.
        unsafe { CFRelease(self.0) };
    }
}

/// Whether `cf` (non-null) has the type `type_id`.
fn has_type(cf: CFTypeRef, type_id: usize) -> bool {
    // SAFETY: callers pass a live, non-null CF object.
    !cf.is_null() && unsafe { CFGetTypeID(cf) } == type_id
}

fn cf_string(cf: CFTypeRef) -> Option<String> {
    if !has_type(cf, CFStringGetTypeID()) {
        return None;
    }
    let mut buf = [0 as c_char; 256];
    // SAFETY: `cf` is a CFString; `buf` is writable for its full length.
    let ok = unsafe { CFStringGetCString(cf, buf.as_mut_ptr(), buf.len() as CFIndex, UTF8) };
    if ok == 0 {
        return None;
    }
    // SAFETY: on success the buffer holds a NUL-terminated string.
    let text = unsafe { CStr::from_ptr(buf.as_ptr()) };
    Some(text.to_string_lossy().into_owned())
}

fn cf_i64(cf: CFTypeRef) -> Option<i64> {
    if !has_type(cf, CFNumberGetTypeID()) {
        return None;
    }
    let mut value = 0_i64;
    // SAFETY: `cf` is a CFNumber; `value` is a writable `i64` for `kCFNumberSInt64Type`.
    let ok = unsafe { CFNumberGetValue(cf, SINT64, (&raw mut value).cast()) };
    (ok != 0).then_some(value)
}

/// Pid of an `IOUserClientCreator` value such as `"pid 417, WindowServer"`.
fn creator_pid(creator: &str) -> Option<u32> {
    creator
        .strip_prefix("pid ")?
        .split(',')
        .next()?
        .trim()
        .parse()
        .ok()
}

/// Sum of `accumulatedGPUTime` over an `AppUsage` array of dictionaries.
fn app_usage_ns(usage: CFTypeRef, key: &Cf) -> u64 {
    if !has_type(usage, CFArrayGetTypeID()) {
        return 0;
    }
    // SAFETY: `usage` is a CFArray.
    let count = unsafe { CFArrayGetCount(usage) };
    (0..count)
        .filter_map(|i| {
            // SAFETY: `i` is within the array; the value is borrowed from it.
            let entry = unsafe { CFArrayGetValueAtIndex(usage, i) };
            if !has_type(entry, CFDictionaryGetTypeID()) {
                return None;
            }
            // SAFETY: `entry` is a CFDictionary and `key` a CFString; the value is borrowed.
            cf_i64(unsafe { CFDictionaryGetValue(entry, key.0) })
        })
        .map(|ns| u64::try_from(ns).unwrap_or(0))
        .sum()
}

/// Iterates an IOKit iterator, owning each object it yields.
fn io_iter(iterator: &IoHandle) -> impl Iterator<Item = IoHandle> + '_ {
    std::iter::from_fn(|| {
        // SAFETY: `iterator` is a live iterator; the result is owned by the returned handle.
        let next = unsafe { IOIteratorNext(iterator.0) };
        (next != 0).then_some(IoHandle(next))
    })
}

/// GPU time in nanoseconds used so far by each of the processes `pids` that opened an Apple GPU
/// client, summed over its clients. `None` when there is no Apple GPU driver (Intel Macs) or
/// IOKit fails.
///
/// User clients are not registered services, so they are found as children of the
/// `IOAccelerator` services rather than by matching their class.
pub(crate) fn gpu_times_ns(pids: &[u32]) -> Option<BTreeMap<u32, u64>> {
    let creator_key = Cf::string(c"IOUserClientCreator")?;
    let usage_key = Cf::string(c"AppUsage")?;
    let time_key = Cf::string(c"accumulatedGPUTime")?;
    // SAFETY: a NUL-terminated class name; the matching dictionary is consumed below.
    let matching = unsafe { IOServiceMatching(c"IOAccelerator".as_ptr()) };
    if matching.is_null() {
        return None;
    }
    let mut accelerators = 0;
    // SAFETY: port 0 is `kIOMainPortDefault`; the call consumes `matching` and writes the
    // iterator.
    if unsafe { IOServiceGetMatchingServices(0, matching, &raw mut accelerators) } != 0 {
        return None;
    }
    let accelerators = IoHandle(accelerators);
    let mut found = false;
    let mut times = BTreeMap::new();
    for accelerator in io_iter(&accelerators) {
        let mut children = 0;
        // SAFETY: `accelerator` is live; the plane name is NUL-terminated; the iterator is
        // written on success.
        let rc = unsafe {
            IORegistryEntryGetChildIterator(accelerator.0, c"IOService".as_ptr(), &raw mut children)
        };
        if rc != 0 {
            continue;
        }
        let children = IoHandle(children);
        for client in io_iter(&children) {
            // SAFETY: `client` is live; the class name is NUL-terminated.
            if unsafe { IOObjectConformsTo(client.0, c"AGXDeviceUserClient".as_ptr()) } == 0 {
                continue;
            }
            found = true;
            // SAFETY: `client` is live; `creator_key` is a CFString; the result is owned (+1).
            let creator = Cf::new(unsafe {
                IORegistryEntryCreateCFProperty(client.0, creator_key.0, std::ptr::null(), 0)
            });
            let pid = creator
                .and_then(|c| cf_string(c.0))
                .and_then(|c| creator_pid(&c));
            let Some(pid) = pid.filter(|pid| pids.contains(pid)) else {
                continue;
            };
            // SAFETY: as above, for the `AppUsage` key.
            if let Some(usage) = Cf::new(unsafe {
                IORegistryEntryCreateCFProperty(client.0, usage_key.0, std::ptr::null(), 0)
            }) {
                let time: &mut u64 = times.entry(pid).or_default();
                *time = time.saturating_add(app_usage_ns(usage.0, &time_key));
            }
        }
    }
    found.then_some(times)
}

/// `RUSAGE_INFO_V0` of `<libproc.h>`.
const RUSAGE_INFO_V0: i32 = 0;
/// Indices of `ri_user_time` and `ri_system_time` (Mach time units) in `rusage_info_v0` read as
/// `u64` words.
const RI_USER_TIME: usize = 2;
const RI_SYSTEM_TIME: usize = 3;
/// `RTLD_DEFAULT` of `<dlfcn.h>`: search every loaded image.
const RTLD_DEFAULT: *mut c_void = -2_isize as *mut c_void;
/// A sample older than this is not used for a rate.
const STALE_AFTER: Duration = Duration::from_secs(5);

#[repr(C)]
#[derive(Default)]
struct MachTimebase {
    numer: u32,
    denom: u32,
}

// Same signature as in `worker.rs` and `steam.rs`, so the declarations do not clash.
// SAFETY: the signatures match `<libproc.h>`, `<mach/mach_time.h>` and `<dlfcn.h>`.
unsafe extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    fn proc_listallpids(buffer: *mut i32, size: i32) -> i32;
    fn mach_timebase_info(info: *mut MachTimebase) -> i32;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// Mach time units to nanoseconds.
fn mach_to_ns(ticks: u64) -> u64 {
    static TIMEBASE: OnceLock<(u64, u64)> = OnceLock::new();
    let (numer, denom) = *TIMEBASE.get_or_init(|| {
        let mut info = MachTimebase::default();
        // SAFETY: `info` is a writable `mach_timebase_info_data_t`.
        let rc = unsafe { mach_timebase_info(&raw mut info) };
        if rc == 0 && info.denom != 0 {
            (u64::from(info.numer), u64::from(info.denom))
        } else {
            (1, 1)
        }
    });
    u64::try_from(u128::from(ticks) * u128::from(numer) / u128::from(denom)).unwrap_or(u64::MAX)
}

/// CPU time (user + system) in nanoseconds used so far by process `pid`.
fn cpu_time_ns(pid: u32) -> Option<u64> {
    let pid = i32::try_from(pid).ok()?;
    let mut info = [0_u64; 16];
    // SAFETY: `info` is a writable, 8-byte aligned buffer larger than `rusage_info_v0`.
    let rc = unsafe { proc_pid_rusage(pid, RUSAGE_INFO_V0, info.as_mut_ptr()) };
    (rc == 0).then(|| mach_to_ns(info[RI_USER_TIME].saturating_add(info[RI_SYSTEM_TIME])))
}

/// `responsibility_get_pid_responsible_for_pid`: the app a process is counted under in Activity
/// Monitor. Private but stable since macOS 10.14; looked up at run time, so a missing symbol
/// only leaves the helpers out.
type ResponsibleFor = unsafe extern "C" fn(pid: i32) -> i32;

fn responsible_for() -> Option<ResponsibleFor> {
    static SYMBOL: OnceLock<Option<ResponsibleFor>> = OnceLock::new();
    *SYMBOL.get_or_init(|| {
        // SAFETY: a NUL-terminated symbol name; `RTLD_DEFAULT` searches every loaded image.
        let raw = unsafe {
            dlsym(
                RTLD_DEFAULT,
                c"responsibility_get_pid_responsible_for_pid".as_ptr(),
            )
        };
        // SAFETY: the symbol, when present, has this signature (`pid_t` in, `pid_t` out).
        (!raw.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, ResponsibleFor>(raw) })
    })
}

/// Processes counted under the app `own`, such as the WebKit helpers of its window. When the
/// app runs from a terminal the terminal is responsible, and the helpers are not found.
fn helper_pids(own: u32) -> Vec<u32> {
    let (Some(responsible), Ok(own_pid)) = (responsible_for(), i32::try_from(own)) else {
        return Vec::new();
    };
    // SAFETY: a null buffer asks for the number of processes.
    let count = unsafe { proc_listallpids(std::ptr::null_mut(), 0) };
    let Ok(count) = usize::try_from(count) else {
        return Vec::new();
    };
    let mut pids = vec![0_i32; count + 64];
    let bytes = i32::try_from(pids.len() * std::mem::size_of::<i32>()).unwrap_or(i32::MAX);
    // SAFETY: `pids` is writable for `bytes` bytes.
    let filled = unsafe { proc_listallpids(pids.as_mut_ptr(), bytes) };
    pids.truncate(usize::try_from(filled).unwrap_or(0).min(pids.len()));
    pids.into_iter()
        // SAFETY: `responsible` takes any pid and returns -1 for an unknown one.
        .filter(|&pid| pid > 0 && pid != own_pid && unsafe { responsible(pid) } == own_pid)
        .filter_map(|pid| u32::try_from(pid).ok())
        .collect()
}

/// Busy time over `wall_ns` as a percentage of one core, from two snapshots of per-process
/// counters. Only processes in both count, so one that started or ended in between adds
/// nothing; a counter that went back adds nothing.
fn busy_percent(
    before: &BTreeMap<u32, u64>,
    after: &BTreeMap<u32, u64>,
    wall_ns: u64,
) -> Option<f64> {
    if wall_ns == 0 {
        return None;
    }
    let busy: u64 = after
        .iter()
        .filter_map(|(pid, now)| before.get(pid).map(|then| now.saturating_sub(*then)))
        .sum();
    Some(busy as f64 * 100.0 / wall_ns as f64)
}

/// A busy share of one core as a share of the whole machine with `cores` logical cores, as
/// Activity Monitor's CPU load reads: 45.5% of one core on 14 cores is 3.25%.
fn machine_percent(one_core: f64, cores: usize) -> f64 {
    (one_core / cores.max(1) as f64).min(100.0)
}

/// Logical cores of this Mac, read once.
fn logical_cores() -> usize {
    static CORES: OnceLock<usize> = OnceLock::new();
    *CORES.get_or_init(|| std::thread::available_parallelism().map_or(1, std::num::NonZero::get))
}

/// `412 MB` or `1.2 GB`.
fn format_bytes(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    let mib = bytes as f64 / MIB;
    if mib >= 1024.0 {
        format!("{:.1} GB", mib / 1024.0)
    } else {
        format!("{mib:.0} MB")
    }
}

/// The resource values in the order of [`UsageSampler::labels`]: `3.2%`, `412 MB`, `1.1%`. A
/// rate not known yet shows a dash; `gpu` is `None` without an Apple GPU, which leaves it out.
/// A rate above zero shows at least `0.1%`, so a busy process never reads as idle.
fn usage_values(cpu: Option<f64>, ram_bytes: u64, gpu: Option<Option<f64>>) -> Vec<String> {
    let percent = |value: Option<f64>| {
        value.map_or_else(
            || "–".to_string(),
            |v| format!("{:.1}%", if v > 0.0 { v.max(0.1) } else { v }),
        )
    };
    let mut values = vec![percent(cpu), format_bytes(ram_bytes)];
    if let Some(gpu) = gpu {
        values.push(percent(gpu.map(|v| v.min(100.0))));
    }
    values
}

/// Counters at one moment.
struct Sample {
    at: Instant,
    cpu: BTreeMap<u32, u64>,
    gpu: Option<BTreeMap<u32, u64>>,
}

/// Measures the app, its wallpaper workers and its window's helpers between calls.
pub(crate) struct UsageSampler {
    workers: Rc<RefCell<Vec<u32>>>,
    last: Option<Sample>,
}

impl UsageSampler {
    /// `workers` holds the pids of the running wallpaper workers; the app keeps it current.
    pub(crate) fn new(workers: Rc<RefCell<Vec<u32>>>) -> Self {
        Self {
            workers,
            last: None,
        }
    }

    /// Names of the rows [`Self::values`] fills: GPU only with an Apple GPU.
    pub(crate) fn labels() -> Vec<String> {
        let mut labels = vec!["CPU".to_string(), "RAM".to_string()];
        if gpu_times_ns(&[std::process::id()]).is_some() {
            labels.push("GPU".to_string());
        }
        labels
    }

    fn pids(&self) -> Vec<u32> {
        let own = std::process::id();
        let mut pids = vec![own];
        pids.extend(self.workers.borrow().iter().copied());
        pids.extend(helper_pids(own));
        pids.sort_unstable();
        pids.dedup();
        pids
    }

    /// The resource values since the last call; rates show once two samples are at most a few
    /// seconds apart.
    pub(crate) fn values(&mut self) -> Vec<String> {
        let pids = self.pids();
        let now = Sample {
            at: Instant::now(),
            cpu: pids
                .iter()
                .filter_map(|&pid| Some((pid, cpu_time_ns(pid)?)))
                .collect(),
            gpu: gpu_times_ns(&pids),
        };
        let ram = pids
            .iter()
            .filter_map(|&pid| phys_footprint_bytes(pid))
            .sum();
        let before = self
            .last
            .take()
            .filter(|last| now.at.duration_since(last.at) <= STALE_AFTER);
        let wall_ns = before.as_ref().map_or(0, |last| {
            u64::try_from(now.at.duration_since(last.at).as_nanos()).unwrap_or(u64::MAX)
        });
        let cpu = before
            .as_ref()
            .and_then(|last| busy_percent(&last.cpu, &now.cpu, wall_ns))
            .map(|one_core| machine_percent(one_core, logical_cores()));
        let gpu = now.gpu.as_ref().map(|after| {
            before
                .as_ref()
                .and_then(|last| last.gpu.as_ref())
                .and_then(|then| busy_percent(then, after, wall_ns))
        });
        self.last = Some(now);
        usage_values(cpu, ram, gpu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(entries: &[(u32, u64)]) -> BTreeMap<u32, u64> {
        entries.iter().copied().collect()
    }

    #[test]
    fn busy_time_is_a_share_of_the_wall_time() {
        let before = map(&[(1, 100), (2, 1_000)]);
        let after = map(&[(1, 600), (2, 1_500)]);
        assert_eq!(busy_percent(&before, &after, 1_000), Some(100.0));
        assert_eq!(busy_percent(&before, &after, 4_000), Some(25.0));
    }

    #[test]
    fn cpu_reads_as_a_share_of_the_whole_machine() {
        assert_eq!(machine_percent(45.5, 14), 45.5 / 14.0);
        assert_eq!(machine_percent(45.5, 1), 45.5);
        assert_eq!(machine_percent(2_000.0, 14), 100.0);
        assert_eq!(machine_percent(0.0, 14), 0.0);
        assert_eq!(machine_percent(10.0, 0), 10.0);
    }

    #[test]
    fn a_busy_machine_never_reads_as_zero() {
        assert_eq!(usage_values(Some(0.01), 0, None)[0], "0.1%");
        assert_eq!(usage_values(Some(0.0), 0, None)[0], "0.0%");
        assert_eq!(usage_values(Some(46.2 / 14.0), 0, None)[0], "3.3%");
    }

    #[test]
    fn busy_time_needs_wall_time() {
        assert_eq!(busy_percent(&map(&[]), &map(&[]), 0), None);
    }

    #[test]
    fn processes_that_came_or_went_add_nothing() {
        let before = map(&[(1, 100), (2, 500)]);
        let after = map(&[(1, 300), (3, 9_000)]);
        assert_eq!(busy_percent(&before, &after, 1_000), Some(20.0));
    }

    #[test]
    fn a_counter_that_went_back_adds_nothing() {
        let before = map(&[(1, 900)]);
        let after = map(&[(1, 100)]);
        assert_eq!(busy_percent(&before, &after, 1_000), Some(0.0));
    }

    #[test]
    fn bytes_read_as_megabytes_then_gigabytes() {
        assert_eq!(format_bytes(0), "0 MB");
        assert_eq!(format_bytes(412 * 1024 * 1024), "412 MB");
        assert_eq!(format_bytes(1024 * 1024 * 1024), "1.0 GB");
        assert_eq!(format_bytes(1_288_490_189), "1.2 GB");
    }

    #[test]
    fn values_show_dashes_until_rates_are_known() {
        let ram = 412 * 1024 * 1024;
        assert_eq!(usage_values(None, ram, None), ["–", "412 MB"]);
        assert_eq!(usage_values(None, ram, Some(None)), ["–", "412 MB", "–"]);
        assert_eq!(
            usage_values(Some(3.25), ram, Some(Some(250.0))),
            ["3.2%", "412 MB", "100.0%"]
        );
    }

    #[test]
    fn the_sampler_measures_its_own_process() {
        let mut sampler = UsageSampler::new(Rc::default());
        let first = sampler.values();
        assert_eq!(first[0], "–");
        assert!(first[1].ends_with(" MB") || first[1].ends_with(" GB"));
        std::thread::sleep(Duration::from_millis(20));
        assert!(sampler.values()[0].ends_with('%'));
    }

    #[test]
    fn mach_time_converts_to_nanoseconds() {
        assert_eq!(mach_to_ns(0), 0);
        assert!(mach_to_ns(1_000_000) >= 1_000_000);
    }

    #[test]
    fn creator_pids_parse() {
        assert_eq!(creator_pid("pid 417, WindowServer"), Some(417));
        assert_eq!(creator_pid("pid 9,x"), Some(9));
        assert_eq!(creator_pid("WindowServer"), None);
        assert_eq!(creator_pid("pid , x"), None);
    }

    /// `accumulatedGPUTime` values of `pid` in `ioreg -l` output, where `AppUsage` precedes the
    /// `IOUserClientCreator` line of the same client.
    fn ioreg_gpu_ns(pid: u32) -> u64 {
        let out = std::process::Command::new("/usr/sbin/ioreg")
            .args(["-r", "-c", "AGXDeviceUserClient", "-l", "-w0"])
            .output()
            .expect("ioreg");
        let text = String::from_utf8_lossy(&out.stdout);
        let mut last_usage = 0_u64;
        let mut total = 0;
        for line in text.lines() {
            if line.contains("\"AppUsage\"") {
                last_usage = line
                    .split("\"accumulatedGPUTime\"=")
                    .skip(1)
                    .filter_map(|s| {
                        s.split(|c: char| !c.is_ascii_digit())
                            .next()?
                            .parse::<u64>()
                            .ok()
                    })
                    .sum();
            } else if let Some(i) = line.find("\"IOUserClientCreator\" = \"") {
                let creator = &line[i + 25..];
                if creator_pid(creator) == Some(pid) {
                    total += last_usage;
                }
                last_usage = 0;
            }
        }
        total
    }

    fn window_server_pid() -> u32 {
        let out = std::process::Command::new("/usr/bin/pgrep")
            .args(["-x", "WindowServer"])
            .output()
            .expect("pgrep");
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .expect("WindowServer pid")
    }

    /// Phase A spike: the IOKit read agrees with `ioreg` and costs under 1 ms.
    #[test]
    #[ignore = "needs an Apple GPU; run by hand"]
    fn gpu_spike() {
        let pid = window_server_pid();
        let gpu_time_ns = |pids: &[u32]| gpu_times_ns(pids).map(|t| t.values().sum::<u64>());
        let a = gpu_time_ns(&[pid]).expect("Apple GPU clients");
        let b = ioreg_gpu_ns(pid);
        let c = gpu_time_ns(&[pid]).expect("Apple GPU clients");
        println!("WindowServer pid {pid}: iokit {a} <= ioreg {b} <= iokit {c} ns");
        assert!(a <= b && b <= c, "IOKit and ioreg disagree");

        let own = gpu_time_ns(&[std::process::id()]);
        println!("own process: {own:?} ns");

        const READS: u32 = 200;
        let start = std::time::Instant::now();
        for _ in 0..READS {
            std::hint::black_box(gpu_time_ns(&[pid]));
        }
        let per_read = start.elapsed() / READS;
        println!("{READS} reads, {per_read:?} per read");
        assert!(
            per_read < std::time::Duration::from_millis(1),
            "read too slow"
        );
    }
}
