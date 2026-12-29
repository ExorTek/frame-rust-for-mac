//! Graphics load as Activity Monitor's GPU History shows it: `Device Utilization %` from the
//! `PerformanceStatistics` of each `IOAccelerator`, the busiest one. Needs no extra rights. An Intel
//! Mac whose driver does not report it gives `None`.

use std::ffi::{c_char, c_void};
use std::ptr::{self, NonNull};

use objc2_core_foundation::{CFDictionary, CFRetained, CFString, CFType};

use super::sources::dict_number;

/// The key the Apple and AMD drivers report the load under.
const UTILIZATION: &str = "Device Utilization %";

#[allow(non_camel_case_types)]
type io_object_t = u32;

// SAFETY: signatures match `IOKit/IOKitLib.h`.
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingServices(
        main_port: u32,
        matching: *mut c_void,
        existing: *mut io_object_t,
    ) -> i32;
    fn IOIteratorNext(iterator: io_object_t) -> io_object_t;
    fn IOObjectRelease(object: io_object_t) -> i32;
    fn IORegistryEntryCreateCFProperty(
        entry: io_object_t,
        key: &CFString,
        allocator: *const c_void,
        options: u32,
    ) -> Option<NonNull<CFType>>;
}

// SAFETY: signature matches `CoreFoundation/CFDictionary.h`.
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFDictionaryGetTypeID() -> usize;
}

/// An IOKit object, released on drop.
struct IoObject(io_object_t);

impl Drop for IoObject {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: `self.0` is an object this value owns one reference to.
            unsafe { IOObjectRelease(self.0) };
        }
    }
}

/// The load in `statistics`, 0 to 100.
#[must_use]
pub fn load_in(statistics: &CFDictionary) -> Option<f64> {
    dict_number(statistics, UTILIZATION).map(|v| v.clamp(0.0, 100.0))
}

/// The busiest graphics processor's load now, 0 to 100.
#[must_use]
pub fn load() -> Option<f64> {
    // SAFETY: a NUL-terminated class name; the matching dictionary is consumed below.
    let matching = unsafe { IOServiceMatching(c"IOAccelerator".as_ptr()) };
    if matching.is_null() {
        return None;
    }
    let mut iterator: io_object_t = 0;
    // SAFETY: `matching` is consumed by this call; `iterator` receives a new reference. Port 0 is
    // `kIOMainPortDefault`.
    if unsafe { IOServiceGetMatchingServices(0, matching, &raw mut iterator) } != 0 {
        return None;
    }
    let iterator = IoObject(iterator);
    let key = CFString::from_static_str("PerformanceStatistics");
    let mut busiest: Option<f64> = None;
    loop {
        // SAFETY: `iterator` is a valid iterator; each service returned is owned by us.
        let service = IoObject(unsafe { IOIteratorNext(iterator.0) });
        if service.0 == 0 {
            break;
        }
        // SAFETY: `service` is valid; the property is returned at +1 or null.
        let Some(raw) =
            (unsafe { IORegistryEntryCreateCFProperty(service.0, &key, ptr::null(), 0) })
        else {
            continue;
        };
        // SAFETY: `raw` is a +1 CF object this value now owns.
        let value: CFRetained<CFType> = unsafe { CFRetained::from_raw(raw) };
        let ptr: *const c_void = CFRetained::as_ptr(&value).as_ptr().cast();
        // SAFETY: `ptr` is a valid CF object; its type is checked before the cast.
        if unsafe { CFGetTypeID(ptr) != CFDictionaryGetTypeID() } {
            continue;
        }
        // SAFETY: checked above to be a CFDictionary.
        let statistics = unsafe { &*ptr.cast::<CFDictionary>() };
        if let Some(load) = load_in(statistics) {
            busiest = Some(busiest.map_or(load, |b| b.max(load)));
        }
    }
    busiest
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CFDictionary, CFNumber, CFString};

    use super::*;

    #[test]
    fn load_comes_from_device_utilization() {
        let key = CFString::from_static_str(UTILIZATION);
        let other = CFString::from_static_str("Renderer Utilization %");
        let value = CFNumber::new_i32(31);
        let renderer = CFNumber::new_i32(80);
        let dict = CFDictionary::from_slices(&[&*key, &*other], &[&*value, &*renderer]);
        assert_eq!(load_in(dict.as_opaque()), Some(31.0));
        let empty = CFDictionary::<CFString, CFNumber>::from_slices(&[], &[]);
        assert_eq!(load_in(empty.as_opaque()), None);
    }

    #[test]
    fn this_mac_reports_a_load_on_apple_silicon() {
        if cfg!(target_arch = "aarch64") {
            let load = load().expect("Apple GPUs report Device Utilization %");
            assert!((0.0..=100.0).contains(&load));
        }
    }
}
