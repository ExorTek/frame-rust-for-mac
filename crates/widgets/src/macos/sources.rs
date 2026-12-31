//! What the widgets show. A source is read only while a shown widget asks for it.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString, c_char, c_int, c_uchar, c_uint, c_void};
use std::mem::size_of;
use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use frame_audio::{
    MediaPlaybackState, MediaTransportCommand, SmtcMediaMonitor, WasapiLoopbackCapture,
};
use objc2::rc::{Retained, autoreleasepool};
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFNumberType, CFRetained, CFString, CFType,
};
use objc2_foundation::{
    NSArray, NSDate, NSDateFormatter, NSLocale, NSProcessInfo, NSString, NSTimeZone,
};

use super::weather::Weather;
use crate::library;
use crate::value::{Clock, Names, Value, Values};

/// The day and time `seconds` after 1970 in a zone `offset` seconds east of Greenwich.
#[must_use]
pub fn clock_at(seconds: i64, offset: i64) -> Clock {
    let local = seconds + offset;
    let days = local.div_euclid(86_400);
    let of_day = local.rem_euclid(86_400);
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    // 1970-01-01 was a Thursday; 0 is Monday.
    let weekday = (days + 3).rem_euclid(7);
    Clock {
        year: year.clamp(0, i64::from(u16::MAX)) as u16,
        month: month as u8,
        day: day as u8,
        weekday: weekday as u8,
        hour: (of_day / 3600) as u8,
        minute: (of_day / 60 % 60) as u8,
        second: (of_day % 60) as u8,
    }
}

fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn clock_in(zone: &NSTimeZone) -> Clock {
    let seconds = now_seconds();
    let date = NSDate::dateWithTimeIntervalSince1970(seconds as f64);
    clock_at(seconds, zone.secondsFromGMTForDate(&date) as i64)
}

/// The time here.
#[must_use]
pub fn local_time() -> Clock {
    clock_in(&NSTimeZone::localTimeZone())
}

/// The time in one of `crate::cities`.
#[must_use]
pub fn city_time(city: &str) -> Option<Clock> {
    let name = super::zones::iana(crate::cities::zone(city)?)?;
    let zone = NSTimeZone::timeZoneWithName(&NSString::from_str(name))?;
    Some(clock_in(&zone))
}

/// The language the user reads, as a tag such as `tr-TR`.
#[must_use]
pub fn user_language() -> String {
    NSLocale::preferredLanguages()
        .firstObject()
        .map(|lang| lang.to_string())
        .filter(|lang| !lang.is_empty())
        .unwrap_or_else(|| "en".into())
}

/// Names of months and days in `language`.
#[must_use]
pub fn names(language: &str) -> Names {
    let first = |tag: &str| tag.split(['-', '_']).next().unwrap_or("").to_lowercase();
    let user = user_language();
    // The user's own region of the same language stays: British days are not American ones.
    let own = language.is_empty() || first(&user) == first(language);
    let locale_id = if language.eq_ignore_ascii_case("zh-TW") {
        // Traditional characters, whatever the user's own region is.
        "zh_TW"
    } else if own {
        user.as_str()
    } else {
        match first(language).as_str() {
            "tr" => "tr_TR",
            "es" => "es_ES",
            "fr" => "fr_FR",
            "pt" => "pt_BR",
            "vi" => "vi_VN",
            "ru" => "ru_RU",
            "zh" => "zh_CN",
            "ar" => "ar_SA",
            "fa" => "fa_IR",
            // As the words are for a language the app does not have.
            _ => "en_US",
        }
    };
    let locale = NSLocale::localeWithLocaleIdentifier(&NSString::from_str(locale_id));
    let formatter = NSDateFormatter::new();
    formatter.setLocale(Some(&locale));

    let mut names = Names::default();
    let copy_months = |dst: &mut [String; 12], arr: Retained<NSArray<NSString>>| {
        if arr.count() == 12 {
            for (i, slot) in dst.iter_mut().enumerate() {
                let text = arr.objectAtIndex(i).to_string();
                if !text.is_empty() {
                    *slot = text;
                }
            }
        }
    };
    // Stand-alone forms are nominative where a language has cases (for example Russian).
    let months = formatter.standaloneMonthSymbols();
    if months.count() == 12 {
        copy_months(&mut names.months, months);
    } else {
        copy_months(&mut names.months, formatter.monthSymbols());
    }
    // Format forms, for a month next to a day number: genitive in Russian ("31 декабря").
    names.months_in_dates = names.months.clone();
    copy_months(&mut names.months_in_dates, formatter.monthSymbols());
    let short_months = formatter.shortStandaloneMonthSymbols();
    if short_months.count() == 12 {
        copy_months(&mut names.short_months, short_months);
    } else {
        copy_months(&mut names.short_months, formatter.shortMonthSymbols());
    }

    // Foundation puts Sunday at index 0; rotate to Monday first.
    let copy_days = |dst: &mut [String; 7], arr: Retained<NSArray<NSString>>| {
        if arr.count() == 7 {
            for (i, slot) in dst.iter_mut().enumerate() {
                let text = arr.objectAtIndex((i + 1) % 7).to_string();
                if !text.is_empty() {
                    *slot = text;
                }
            }
        }
    };
    let weekdays = formatter.standaloneWeekdaySymbols();
    if weekdays.count() == 7 {
        copy_days(&mut names.days, weekdays);
    } else {
        copy_days(&mut names.days, formatter.weekdaySymbols());
    }
    let short_days = formatter.shortStandaloneWeekdaySymbols();
    if short_days.count() == 7 {
        copy_days(&mut names.short_days, short_days);
    } else {
        copy_days(&mut names.short_days, formatter.shortWeekdaySymbols());
    }
    let very_short_days = formatter.veryShortStandaloneWeekdaySymbols();
    if very_short_days.count() == 7 {
        copy_days(&mut names.shortest_days, very_short_days);
    } else {
        copy_days(
            &mut names.shortest_days,
            formatter.veryShortWeekdaySymbols(),
        );
    }

    let am = formatter.AMSymbol().to_string();
    if !am.is_empty() {
        names.am = am;
    }
    let pm = formatter.PMSymbol().to_string();
    if !pm.is_empty() {
        names.pm = pm;
    }
    names
}

/// The clocks of the cities a widget's settings name.
pub fn set_cities(widget: &crate::format::Widget, values: &mut Values) {
    for setting in &widget.settings {
        if !matches!(setting.kind, crate::format::SettingKind::City { .. }) {
            continue;
        }
        let Some(Value::Text(city)) = values.get(&format!("settings.{}", setting.key)) else {
            continue;
        };
        if let Some(clock) = city_time(&city) {
            values.clocks.insert(setting.key.clone(), clock);
        }
    }
}

// --- macOS C / Mach / IOKit / SystemConfiguration FFI ---

const PROCESSOR_CPU_LOAD_INFO: c_int = 2;
const CPU_STATE_USER: usize = 0;
const CPU_STATE_SYSTEM: usize = 1;
const CPU_STATE_IDLE: usize = 2;
const CPU_STATE_NICE: usize = 3;
const CPU_STATE_MAX: usize = 4;

const HOST_VM_INFO64: c_int = 4;
const HOST_VM_INFO64_COUNT: u32 = (size_of::<VmStatistics64>() / size_of::<u32>()) as u32;

const CTL_KERN: c_int = 1;
const KERN_BOOTTIME: c_int = 21;
const CTL_HW: c_int = 6;
const HW_MEMSIZE: c_int = 24;

const AF_LINK: u8 = 18;
const IFF_UP: c_uint = 0x1;
const IFF_LOOPBACK: c_uint = 0x8;

#[repr(C)]
struct VmStatistics64 {
    free_count: u32,
    active_count: u32,
    inactive_count: u32,
    wire_count: u32,
    zero_fill_count: u64,
    reactivations: u64,
    pageins: u64,
    pageouts: u64,
    faults: u64,
    cow_faults: u64,
    lookups: u64,
    hits: u64,
    purges: u64,
    purgeable_count: u32,
    speculative_count: u32,
    decompressions: u64,
    compressions: u64,
    swapins: u64,
    swapouts: u64,
    compressor_page_count: u32,
    throttled_count: u32,
    external_page_count: u32,
    internal_page_count: u32,
    total_uncompressed_pages_in_compressor: u64,
    swapped_count: u64,
    total_tag_storage_pages: u64,
    nontag_pageable_tag_storage_pages: u64,
    nontag_wired_tag_storage_pages: u64,
    _rest: [u8; 232],
}

#[repr(C)]
struct StatFs {
    f_bsize: u32,
    f_iosize: i32,
    f_blocks: u64,
    f_bfree: u64,
    f_bavail: u64,
    f_files: u64,
    f_ffree: u64,
    f_fsid: [i32; 2],
    f_owner: u32,
    f_type: u32,
    f_flags: u32,
    f_fssubtype: u32,
    f_fstypename: [c_char; 16],
    f_mntonname: [c_char; 1024],
    f_mntfromname: [c_char; 1024],
    f_flags_ext: u32,
    f_reserved: [u32; 7],
}

#[repr(C)]
struct SockAddr {
    sa_len: u8,
    sa_family: u8,
    sa_data: [c_char; 14],
}

#[repr(C)]
struct IfAddrs {
    ifa_next: *mut IfAddrs,
    ifa_name: *mut c_char,
    ifa_flags: c_uint,
    ifa_addr: *mut SockAddr,
    ifa_netmask: *mut SockAddr,
    ifa_dstaddr: *mut SockAddr,
    ifa_data: *mut c_void,
}

#[repr(C)]
struct IfData {
    ifi_type: c_uchar,
    ifi_typelen: c_uchar,
    ifi_physical: c_uchar,
    ifi_addrlen: c_uchar,
    ifi_hdrlen: c_uchar,
    ifi_recvquota: c_uchar,
    ifi_xmitquota: c_uchar,
    ifi_unused1: c_uchar,
    ifi_mtu: u32,
    ifi_metric: u32,
    ifi_baudrate: u32,
    ifi_ipackets: u32,
    ifi_ierrors: u32,
    ifi_opackets: u32,
    ifi_oerrors: u32,
    ifi_collisions: u32,
    ifi_ibytes: u32,
    ifi_obytes: u32,
    ifi_imcasts: u32,
    ifi_omcasts: u32,
    ifi_iqdrops: u32,
    ifi_noproto: u32,
    ifi_recvtiming: u32,
    ifi_xmittiming: u32,
    ifi_lastchange: [i32; 2],
    ifi_unused2: u32,
    ifi_hwassist: u32,
    ifi_reserved1: u32,
    ifi_reserved2: u32,
}

#[repr(C)]
#[derive(Default)]
struct TimeVal {
    tv_sec: i64,
    tv_usec: i32,
    _pad: i32,
}

const _: () = {
    assert!(size_of::<VmStatistics64>() == 416);
    assert!(std::mem::offset_of!(VmStatistics64, active_count) == 4);
    assert!(std::mem::offset_of!(VmStatistics64, wire_count) == 12);
    assert!(std::mem::offset_of!(VmStatistics64, compressor_page_count) == 128);
    assert!(size_of::<StatFs>() == 2168);
    assert!(size_of::<IfAddrs>() == 56);
    assert!(size_of::<IfData>() == 96);
    assert!(size_of::<TimeVal>() == 16);
};

// SAFETY: signatures match macOS libSystem headers (`mach/*`, `sys/*`, `ifaddrs.h`).
unsafe extern "C" {
    static mach_task_self_: u32;
    fn mach_host_self() -> u32;
    fn mach_port_deallocate(task: u32, name: u32) -> c_int;
    fn host_processor_info(
        host: u32,
        flavor: c_int,
        out_processor_count: *mut u32,
        out_processor_info: *mut *mut i32,
        out_processor_info_cnt: *mut u32,
    ) -> c_int;
    fn host_statistics64(
        host: u32,
        flavor: c_int,
        host_info_out: *mut i32,
        host_info_out_cnt: *mut u32,
    ) -> c_int;
    fn host_page_size(host: u32, out_page_size: *mut usize) -> c_int;
    fn vm_deallocate(target_task: u32, address: usize, size: usize) -> c_int;
    fn sysctl(
        name: *const c_int,
        namelen: c_uint,
        oldp: *mut c_void,
        oldlenp: *mut usize,
        newp: *const c_void,
        newlen: usize,
    ) -> c_int;
    #[cfg_attr(target_arch = "x86_64", link_name = "statfs$INODE64")]
    fn statfs(path: *const c_char, buf: *mut StatFs) -> c_int;
    fn getifaddrs(ifap: *mut *mut IfAddrs) -> c_int;
    fn freeifaddrs(ifa: *mut IfAddrs);
}

// SAFETY: signatures match `IOKit/ps/IOPowerSources.h`.
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> Option<NonNull<CFType>>;
    fn IOPSCopyPowerSourcesList(blob: &CFType) -> Option<NonNull<CFArray>>;
    fn IOPSGetPowerSourceDescription(blob: &CFType, ps: &CFType) -> Option<NonNull<CFDictionary>>;
}

// SAFETY: signatures match `CoreFoundation/CFBase.h` and `CFNumber.h` / `CFString.h`.
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: *const c_void) -> bool;
    fn CFNumberGetTypeID() -> usize;
    fn CFStringGetTypeID() -> usize;
}

// SAFETY: signature matches `SystemConfiguration/SCDynamicStoreCopySpecific.h`.
#[link(name = "SystemConfiguration", kind = "framework")]
unsafe extern "C" {
    fn SCDynamicStoreCopyComputerName(
        store: *const c_void,
        name_encoding: *mut u32,
    ) -> Option<NonNull<CFString>>;
}

// SAFETY: signature matches `Foundation/NSPathUtilities.h`.
#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {
    fn NSUserName() -> Option<NonNull<NSString>>;
}

/// Owned Mach host send right, released on drop.
struct HostPort(u32);

impl HostPort {
    fn current() -> Self {
        // SAFETY: `mach_host_self` returns a new send right to the host port.
        Self(unsafe { mach_host_self() })
    }
}

impl Drop for HostPort {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: releases the send right acquired by `mach_host_self`.
            unsafe {
                mach_port_deallocate(mach_task_self_, self.0);
            }
        }
    }
}

/// Busy and total processor ticks across all cores.
fn processor_times() -> Option<(u64, u64)> {
    let host = HostPort::current();
    let mut count = 0u32;
    let mut info: *mut i32 = ptr::null_mut();
    let mut info_cnt = 0u32;
    // SAFETY: out parameters match `host_processor_info`; returned array is freed with `vm_deallocate`.
    let kr = unsafe {
        host_processor_info(
            host.0,
            PROCESSOR_CPU_LOAD_INFO,
            &mut count,
            &mut info,
            &mut info_cnt,
        )
    };
    if kr != 0 || info.is_null() {
        return None;
    }
    let slots = (count as usize)
        .saturating_mul(CPU_STATE_MAX)
        .min(info_cnt as usize);
    // SAFETY: kernel allocated `info_cnt` `i32` entries at `info`.
    let slice = unsafe { std::slice::from_raw_parts(info, slots) };
    let (mut busy, mut total) = (0u64, 0u64);
    for cpu in slice.as_chunks::<CPU_STATE_MAX>().0 {
        let user = u64::from(cpu[CPU_STATE_USER] as u32);
        let sys = u64::from(cpu[CPU_STATE_SYSTEM] as u32);
        let idle = u64::from(cpu[CPU_STATE_IDLE] as u32);
        let nice = u64::from(cpu[CPU_STATE_NICE] as u32);
        busy = busy.wrapping_add(user).wrapping_add(sys).wrapping_add(nice);
        total = total
            .wrapping_add(user)
            .wrapping_add(sys)
            .wrapping_add(idle)
            .wrapping_add(nice);
    }
    // SAFETY: `info` was allocated by `host_processor_info` with length `info_cnt * size_of::<i32>()`.
    unsafe {
        vm_deallocate(
            mach_task_self_,
            info as usize,
            info_cnt as usize * size_of::<i32>(),
        );
    }
    Some((busy, total))
}

fn total_memory_bytes() -> Option<u64> {
    let mib = [CTL_HW, HW_MEMSIZE];
    let mut total = 0u64;
    let mut size = size_of::<u64>();
    // SAFETY: `mib` has 2 elements and `total` holds `size` bytes.
    let rc = unsafe {
        sysctl(
            mib.as_ptr(),
            mib.len() as c_uint,
            ptr::from_mut(&mut total).cast(),
            &mut size,
            ptr::null(),
            0,
        )
    };
    (rc == 0 && total > 0).then_some(total)
}

/// Memory used and total in bytes, matching Activity Monitor's "Memory Used".
fn read_memory() -> Option<(u64, u64)> {
    let total = total_memory_bytes()?;
    let host = HostPort::current();
    let mut page_size = 0usize;
    // SAFETY: `page_size` is a valid out parameter.
    if unsafe { host_page_size(host.0, &mut page_size) } != 0 || page_size == 0 {
        return None;
    }
    // SAFETY: `VmStatistics64` is plain C data zero-initialized before the kernel fills it.
    let mut stat: VmStatistics64 = unsafe { std::mem::zeroed() };
    let mut count = HOST_VM_INFO64_COUNT;
    // SAFETY: `stat` matches `vm_statistics64_data_t` and `count` is its size in `u32` words.
    let kr = unsafe {
        host_statistics64(
            host.0,
            HOST_VM_INFO64,
            ptr::from_mut(&mut stat).cast::<i32>(),
            &mut count,
        )
    };
    if kr != 0 {
        return None;
    }
    let pages = u64::from(stat.active_count)
        + u64::from(stat.wire_count)
        + u64::from(stat.compressor_page_count);
    let used = pages.saturating_mul(page_size as u64).min(total);
    Some((used, total))
}

fn read_disk(values: &mut Values) {
    let path = if Path::new("/System/Volumes/Data").exists() {
        "/System/Volumes/Data"
    } else {
        "/"
    };
    let Ok(c_path) = CString::new(path) else {
        return;
    };
    // SAFETY: `StatFs` is plain C data zero-initialized before `statfs` fills it.
    let mut buf: StatFs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is NUL-terminated and `buf` matches macOS 64-bit `struct statfs`.
    if unsafe { statfs(c_path.as_ptr(), &mut buf) } != 0 {
        return;
    }
    let block = u64::from(buf.f_bsize);
    let total = buf.f_blocks.saturating_mul(block);
    if total == 0 {
        return;
    }
    let free = buf.f_bavail.saturating_mul(block).min(total);
    let used = total.saturating_sub(free);
    values.number("disk.usage", used as f64 / total as f64 * 100.0);
    values.number("disk.used", used as f64);
    values.number("disk.free", free as f64);
    values.number("disk.total", total as f64);
}

type NetCounters = BTreeMap<String, (u32, u32)>;

/// Per-interface `(ibytes, obytes)` over up, non-loopback `AF_LINK` interfaces.
fn network_counters() -> Option<NetCounters> {
    let mut list: *mut IfAddrs = ptr::null_mut();
    // SAFETY: `getifaddrs` allocates a linked list freed by `freeifaddrs`.
    if unsafe { getifaddrs(&mut list) } != 0 || list.is_null() {
        return None;
    }
    let mut out = BTreeMap::new();
    let mut cur = list;
    while !cur.is_null() {
        // SAFETY: `cur` walks the valid linked list returned by `getifaddrs`.
        let ifa = unsafe { &*cur };
        cur = ifa.ifa_next;
        let up = ifa.ifa_flags & IFF_UP != 0;
        let loopback = ifa.ifa_flags & IFF_LOOPBACK != 0;
        if !up
            || loopback
            || ifa.ifa_addr.is_null()
            || ifa.ifa_data.is_null()
            || ifa.ifa_name.is_null()
        {
            continue;
        }
        // SAFETY: `ifa_addr` is non-null and points to a `sockaddr`.
        let family = unsafe { (*ifa.ifa_addr).sa_family };
        if family != AF_LINK {
            continue;
        }
        // SAFETY: `ifa_name` is a NUL-terminated interface name; `ifa_data` for `AF_LINK` is `if_data`.
        let (name, data) = unsafe {
            (
                CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned(),
                &*ifa.ifa_data.cast::<IfData>(),
            )
        };
        out.insert(name, (data.ifi_ibytes, data.ifi_obytes));
    }
    // SAFETY: frees the list allocated by `getifaddrs`.
    unsafe { freeifaddrs(list) };
    Some(out)
}

fn dict_value(dict: &CFDictionary, key: &str) -> *const c_void {
    let key = CFString::from_str(key);
    let key_ptr: *const c_void = CFRetained::as_ptr(&key).as_ptr().cast();
    // SAFETY: `key_ptr` is a valid `CFStringRef` for the duration of the lookup.
    unsafe { dict.value(key_ptr) }
}

fn dict_bool(dict: &CFDictionary, key: &str) -> Option<bool> {
    let raw = dict_value(dict, key);
    if raw.is_null() {
        return None;
    }
    // SAFETY: `raw` is a non-null CFType from the dictionary; check its type before reading.
    unsafe { (CFGetTypeID(raw) == CFBooleanGetTypeID()).then(|| CFBooleanGetValue(raw)) }
}

pub(super) fn dict_number(dict: &CFDictionary, key: &str) -> Option<f64> {
    let raw = dict_value(dict, key);
    if raw.is_null() {
        return None;
    }
    // SAFETY: `raw` is a non-null CFType from the dictionary; check its type before reading.
    unsafe {
        if CFGetTypeID(raw) != CFNumberGetTypeID() {
            return None;
        }
        let num = &*raw.cast::<CFNumber>();
        let mut out = 0.0f64;
        num.value(CFNumberType::Float64Type, ptr::from_mut(&mut out).cast())
            .then_some(out)
    }
}

fn dict_string(dict: &CFDictionary, key: &str) -> Option<String> {
    let raw = dict_value(dict, key);
    if raw.is_null() {
        return None;
    }
    // SAFETY: `raw` is a non-null CFType from the dictionary; check its type before reading.
    unsafe {
        if CFGetTypeID(raw) != CFStringGetTypeID() {
            return None;
        }
        Some((&*raw.cast::<CFString>()).to_string())
    }
}

/// `(present, level_percent, charging)` for the internal battery.
/// A Mac without a battery reports `(false, 0.0, true)` like upstream.
fn read_battery() -> (bool, f64, bool) {
    // SAFETY: `IOPSCopyPowerSourcesInfo` returns a +1 retained CFType owned by the caller.
    let Some(blob) = (unsafe { IOPSCopyPowerSourcesInfo().map(|p| CFRetained::from_raw(p)) })
    else {
        return (false, 0.0, true);
    };
    // SAFETY: `IOPSCopyPowerSourcesList` returns a +1 retained CFArray owned by the caller.
    let Some(list) = (unsafe { IOPSCopyPowerSourcesList(&blob).map(|p| CFRetained::from_raw(p)) })
    else {
        return (false, 0.0, true);
    };
    let count = list.count();
    for i in 0..count {
        // SAFETY: `i` is in `0..count`; element is a borrowed CFType inside `list`.
        let item = unsafe { list.value_at_index(i) };
        if item.is_null() {
            continue;
        }
        // SAFETY: `item` is a valid power source handle from `list`; returned dict is borrowed from `blob`.
        let Some(desc_ptr) =
            (unsafe { IOPSGetPowerSourceDescription(&blob, &*item.cast::<CFType>()) })
        else {
            continue;
        };
        // SAFETY: `desc_ptr` is borrowed from `blob`, which stays alive for this scope.
        let desc = unsafe { desc_ptr.as_ref() };
        if dict_string(desc, "Type").as_deref() != Some("InternalBattery") {
            continue;
        }
        let present = dict_bool(desc, "Is Present").unwrap_or(true);
        if !present {
            continue;
        }
        let current = dict_number(desc, "Current Capacity").unwrap_or(0.0);
        let max = dict_number(desc, "Max Capacity").unwrap_or(100.0);
        let level = if max > 0.0 {
            (current / max * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        let charging = dict_bool(desc, "Is Charging").unwrap_or(false)
            || dict_string(desc, "Power Source State").as_deref() == Some("AC Power");
        return (true, level, charging);
    }
    (false, 0.0, true)
}

fn read_uptime() -> Option<f64> {
    let mib = [CTL_KERN, KERN_BOOTTIME];
    let mut boot = TimeVal::default();
    let mut size = size_of::<TimeVal>();
    // SAFETY: `mib` has 2 elements and `boot` holds `size` bytes.
    let rc = unsafe {
        sysctl(
            mib.as_ptr(),
            mib.len() as c_uint,
            ptr::from_mut(&mut boot).cast(),
            &mut size,
            ptr::null(),
            0,
        )
    };
    if rc != 0 || boot.tv_sec <= 0 {
        return None;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs_f64();
    let boot_secs = boot.tv_sec as f64 + f64::from(boot.tv_usec) / 1_000_000.0;
    Some((now - boot_secs).max(0.0))
}

fn read_user_name() -> String {
    autoreleasepool(|_| {
        // SAFETY: `NSUserName` returns an autoreleased `NSString` valid within this pool.
        let name = unsafe { NSUserName().map(|s| s.as_ref().to_string()) };
        name.filter(|s| !s.is_empty())
            .or_else(|| std::env::var("USER").ok())
            .unwrap_or_default()
    })
}

fn read_computer_name() -> String {
    // SAFETY: `SCDynamicStoreCopyComputerName` returns a +1 retained `CFString` owned by the caller.
    let sc = unsafe {
        SCDynamicStoreCopyComputerName(ptr::null(), ptr::null_mut())
            .map(|p| CFRetained::from_raw(p).to_string())
    };
    sc.filter(|s| !s.is_empty())
        .unwrap_or_else(|| NSProcessInfo::processInfo().hostName().to_string())
}

struct Media {
    monitor: SmtcMediaMonitor,
    revision: u64,
    cover_revision: u64,
}

/// How long after the last sound bars are still followed closely.
const QUIET_AFTER: Duration = Duration::from_secs(2);

/// What a read brought.
#[derive(Debug, Clone, Copy, Default)]
pub struct Changed {
    /// Time, readings or the player: any widget may show something new.
    pub readings: bool,
    /// The sound's bars only.
    pub sound: bool,
}

/// Every source, with what it needs running.
pub struct Sources {
    needed: BTreeSet<String>,
    language: String,
    processor: Option<(u64, u64)>,
    network: Option<(NetCounters, Instant)>,
    media: Option<Media>,
    audio: Option<WasapiLoopbackCapture>,
    pub weather: Weather,
    last_second: Option<Instant>,
    last_disk: Option<Instant>,
    last_gpu: Option<Instant>,
    heard: Option<Instant>,
    /// Loudness left and right, as shown.
    needles: [f32; 2],
    user_name: String,
    computer_name: String,
}

impl Default for Sources {
    fn default() -> Self {
        Self {
            needed: BTreeSet::new(),
            language: user_language(),
            processor: None,
            network: None,
            media: None,
            audio: None,
            weather: Weather::default(),
            last_second: None,
            last_disk: None,
            last_gpu: None,
            heard: None,
            needles: [0.0; 2],
            user_name: String::new(),
            computer_name: String::new(),
        }
    }
}

/// Which groups of sources a set of paths reads.
fn groups(paths: &BTreeSet<String>) -> BTreeSet<String> {
    paths
        .iter()
        .filter_map(|path| path.split('.').next())
        .map(str::to_string)
        .collect()
}

impl Sources {
    #[must_use]
    pub fn language(&self) -> &str {
        &self.language
    }

    /// Starts what the paths ask for and stops the rest.
    pub fn require(&mut self, paths: &BTreeSet<String>) {
        self.needed = groups(paths);
        if self.needed.contains("media") {
            if self.media.is_none() {
                let monitor = SmtcMediaMonitor::start_with_options(
                    frame_audio::media::MediaSourceFilter::All,
                    true,
                    false,
                );
                self.media = Some(Media {
                    monitor,
                    revision: u64::MAX,
                    cover_revision: u64::MAX,
                });
            }
        } else {
            self.media = None;
        }
        if self.needed.contains("audio") {
            if self.audio.is_none() {
                self.audio = Some(WasapiLoopbackCapture::start());
            }
        } else {
            self.audio = None;
        }
        // A newly asked source is read at once.
        self.last_second = None;
        self.last_disk = None;
        self.last_gpu = None;
    }

    /// Whether bars are moving with sound, which wants drawing many times a second. In silence
    /// they are looked at as often as everything else.
    #[must_use]
    pub fn animates(&self) -> bool {
        self.audio.is_some() && self.heard.is_some_and(|at| at.elapsed() < QUIET_AFTER)
    }

    /// Pauses capturing while nothing is shown.
    pub fn pause(&self, paused: bool) {
        if let Some(audio) = &self.audio {
            audio.set_paused(paused);
        }
        if let Some(media) = &self.media {
            media.monitor.set_paused(paused);
        }
    }

    pub fn media_command(&self, command: MediaTransportCommand) {
        if let Some(media) = &self.media {
            media.monitor.send_transport(command);
        }
    }

    /// Reads what is due into `values`.
    pub fn read(&mut self, values: &mut Values) -> Changed {
        let mut changed = false;
        let mut sound = false;
        let now = Instant::now();
        let clock = local_time();
        if clock != values.clock {
            values.clock = clock;
            changed = true;
        }
        if let Some(audio) = &self.audio {
            let snapshot = audio.snapshot();
            let spectrum: Vec<f32> = snapshot
                .left_64
                .iter()
                .zip(&snapshot.right_64)
                .map(|(l, r)| (l + r) / 2.0)
                .collect();
            if spectrum.iter().any(|v| *v > 0.005) {
                self.heard = Some(now);
            }
            sound = spectrum.len() != values.spectrum.len()
                || spectrum
                    .iter()
                    .zip(&values.spectrum)
                    .any(|(a, b)| (a - b).abs() > 0.004);
            // As a needle moves: up at once, down slowly.
            let loud = |bands: &[f32]| {
                let sum: f32 = bands.iter().map(|v| v.min(1.0)).sum();
                (sum / bands.len().max(1) as f32 * 260.0).min(100.0)
            };
            let sides = [
                ("audio.left", loud(&snapshot.left_64)),
                ("audio.right", loud(&snapshot.right_64)),
            ];
            for ((key, level), held) in sides.into_iter().zip(&mut self.needles) {
                let before = *held;
                *held = if level > *held {
                    level
                } else {
                    *held * 0.86 + level * 0.14
                };
                if *held < 0.2 {
                    *held = 0.0;
                }
                sound |= (before - *held).abs() > 0.3;
                values.number(key, f64::from(held.round()));
            }
            values.number(
                "audio.level",
                f64::from(((self.needles[0] + self.needles[1]) / 2.0).round()),
            );
            if sound {
                values.spectrum = spectrum;
            }
        }
        changed |= self.read_media(values);
        if self
            .last_second
            .is_none_or(|at| now - at >= Duration::from_millis(990))
        {
            self.last_second = Some(now);
            self.read_system(values, now);
            changed = true;
        }
        Changed {
            readings: changed,
            sound,
        }
    }

    fn read_media(&mut self, values: &mut Values) -> bool {
        let Some(media) = &mut self.media else {
            return false;
        };
        let changed = media.monitor.snapshot_if_changed(&mut media.revision);
        let playing = changed.is_some();
        let snapshot = changed.unwrap_or_else(|| media.monitor.latest());
        let present = snapshot.state != MediaPlaybackState::Stopped || !snapshot.title.is_empty();
        values.flag("media.present", present);
        values.flag(
            "media.playing",
            snapshot.state == MediaPlaybackState::Playing,
        );
        values.text("media.title", snapshot.title.clone());
        values.text("media.artist", snapshot.artist.clone());
        values.text("media.album", snapshot.album_title.clone());
        values.number("media.position", snapshot.position_sec);
        values.number("media.duration", snapshot.duration_sec);
        let progress = if snapshot.duration_sec > 0.0 {
            snapshot.position_sec / snapshot.duration_sec * 100.0
        } else {
            0.0
        };
        values.number("media.progress", progress.clamp(0.0, 100.0));
        if snapshot.thumbnail_rev != media.cover_revision {
            media.cover_revision = snapshot.thumbnail_rev;
            values.cover = snapshot
                .thumbnail_bytes
                .as_deref()
                .and_then(|bytes| library::decode_picture(bytes).ok())
                .map(Arc::new);
            return true;
        }
        playing
    }

    fn read_system(&mut self, values: &mut Values, now: Instant) {
        let needs = |group: &str| self.needed.contains(group);
        // Every other second, as on Windows.
        if needs("gpu")
            && self
                .last_gpu
                .is_none_or(|at| now - at >= Duration::from_millis(1900))
        {
            self.last_gpu = Some(now);
            if let Some(load) = super::gpu::load() {
                values.sample("gpu.usage", load);
            }
        }
        if needs("cpu")
            && let Some((busy, total)) = processor_times()
        {
            if let Some((last_busy, last_total)) = self.processor {
                let span = total.wrapping_sub(last_total);
                if span > 0 {
                    let share = busy.wrapping_sub(last_busy) as f64 / span as f64;
                    values.sample("cpu.usage", (share * 100.0).clamp(0.0, 100.0));
                }
            } else {
                values.number("cpu.usage", 0.0);
            }
            self.processor = Some((busy, total));
        }
        if needs("memory")
            && let Some((used, total)) = read_memory()
        {
            let free = total.saturating_sub(used);
            let usage = if total > 0 {
                (used as f64 / total as f64 * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            values.sample("memory.usage", usage);
            values.number("memory.used", used as f64);
            values.number("memory.total", total as f64);
            values.number("memory.free", free as f64);
        }
        if needs("network")
            && let Some(counters) = network_counters()
        {
            if let Some((prev, then)) = &self.network {
                let seconds = (now - *then).as_secs_f64().max(0.001);
                let (mut down, mut up) = (0u64, 0u64);
                for (name, &(rx, tx)) in &counters {
                    if let Some(&(prev_rx, prev_tx)) = prev.get(name) {
                        down = down.saturating_add(u64::from(rx.wrapping_sub(prev_rx)));
                        up = up.saturating_add(u64::from(tx.wrapping_sub(prev_tx)));
                    }
                }
                values.sample("network.down", down as f64 / seconds);
                values.sample("network.up", up as f64 / seconds);
            } else {
                values.number("network.down", 0.0);
                values.number("network.up", 0.0);
            }
            self.network = Some((counters, now));
        }
        if needs("disk")
            && self
                .last_disk
                .is_none_or(|at| now - at >= Duration::from_secs(30))
        {
            self.last_disk = Some(now);
            read_disk(values);
        }
        if needs("battery") {
            let (present, level, charging) = read_battery();
            values.flag("battery.present", present);
            values.number("battery.level", if present { level } else { 0.0 });
            values.flag("battery.charging", charging);
        }
        if needs("system") {
            if let Some(uptime) = read_uptime() {
                values.number("system.uptime", uptime);
            }
            if self.user_name.is_empty() {
                self.user_name = read_user_name();
            }
            if self.computer_name.is_empty() {
                self.computer_name = read_computer_name();
            }
            values.set("system.user", Value::Text(self.user_name.clone()));
            values.set("system.computer", Value::Text(self.computer_name.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates() {
        let c = clock_at(0, 0);
        assert_eq!((c.year, c.month, c.day, c.weekday), (1970, 1, 1, 3));
        // 2026-12-28 13:45:07 UTC, a Monday; three hours east.
        let c = clock_at(1_798_465_507, 3 * 3600);
        assert_eq!((c.year, c.month, c.day, c.weekday), (2026, 12, 28, 0));
        assert_eq!((c.hour, c.minute, c.second), (16, 45, 7));
        // A leap day, and a time before 1970.
        let c = clock_at(951_782_400, 0);
        assert_eq!((c.year, c.month, c.day), (2000, 2, 29));
        let c = clock_at(-1, 0);
        assert_eq!((c.year, c.month, c.day, c.hour), (1969, 12, 31, 23));
    }

    #[test]
    fn every_city_has_a_time() {
        for (city, _) in crate::cities::CITIES {
            assert!(city_time(city).is_some(), "{city}");
        }
    }

    #[test]
    fn this_machine_is_read() {
        let mut sources = Sources::default();
        let paths = [
            "cpu.usage",
            "memory.usage",
            "network.down",
            "disk.usage",
            "battery.level",
            "system.uptime",
        ]
        .map(String::from)
        .into();
        sources.require(&paths);
        let mut values = Values::default();
        assert!(sources.read(&mut values).readings);
        let number = |key: &str| match values.get(key) {
            Some(Value::Number(n)) => n,
            other => panic!("{key}: {other:?}"),
        };
        assert!(number("memory.usage") > 1.0);
        assert!(number("disk.usage") > 0.0);
        assert!(number("system.uptime") > 1.0);
        assert!(matches!(
            values.get("battery.present"),
            Some(Value::Bool(_))
        ));
        assert!(matches!(
            values.get("system.user"),
            Some(Value::Text(ref s)) if !s.is_empty()
        ));
        assert!(matches!(
            values.get("system.computer"),
            Some(Value::Text(ref s)) if !s.is_empty()
        ));
        assert!(values.clock.year >= 2026);
        for (language, monday, december, in_date) in [
            ("en", "Monday", "December", "December"),
            ("tr", "Pazartesi", "Aralık", "Aralık"),
            ("es", "lunes", "diciembre", "diciembre"),
            ("ru", "понедельник", "декабрь", "декабря"),
            ("zh-CN", "星期一", "十二月", "十二月"),
        ] {
            let names = names(language);
            assert_eq!(names.days[0].to_lowercase(), monday.to_lowercase());
            assert_eq!(names.months[11].to_lowercase(), december.to_lowercase());
            assert_eq!(
                names.months_in_dates[11].to_lowercase(),
                in_date.to_lowercase()
            );
        }
        for language in ["ar", "fa"] {
            assert!(!names(language).days[0].is_ascii(), "{language}");
        }
        assert!(!user_language().is_empty());
    }

    /// Reads the live sources for a while and prints what they give: run by hand with a player
    /// playing and sound coming out, `cargo test -p frame-widgets live_sources -- --ignored
    /// --nocapture`.
    #[test]
    #[ignore = "needs a player, sound and the network"]
    fn live_sources() {
        let mut sources = Sources::default();
        let paths: BTreeSet<String> = ["media.title", "audio.level", "gpu.usage", "weather.city"]
            .iter()
            .map(|p| (*p).to_string())
            .collect();
        sources.require(&paths);
        let mut values = Values::default();
        let city = "Istanbul";
        let mut loudest = 0.0f64;
        for second in 0..12 {
            for _ in 0..10 {
                sources.read(&mut values);
                if let Some(Value::Number(level)) = values.get("audio.level") {
                    loudest = loudest.max(level);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let text = |key: &str| format!("{:?}", values.get(key));
            println!(
                "{second:>2}s media: {} / {} playing {} at {} of {} | sound {} (loudest {loudest}) | gpu {}",
                text("media.title"),
                text("media.artist"),
                text("media.playing"),
                text("media.position"),
                text("media.duration"),
                text("audio.level"),
                text("gpu.usage"),
            );
            if let Some(reading) = sources.weather.reading(city, sources.language()) {
                println!("    weather {city}: {reading:?}");
            }
        }
    }
}
