//! Thin helpers over the Core Audio object property API.

use std::ffi::c_void;
use std::mem::{MaybeUninit, size_of};
use std::ptr::NonNull;

use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID,
    AudioObjectPropertyAddress, AudioObjectPropertySelector, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal,
};

pub const SYSTEM_OBJECT: AudioObjectID = 1;

const fn address(selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    }
}

/// Reads a fixed-size plain-data property.
///
/// # Safety
/// `T` must be the C type of the property and valid for any bit pattern.
pub unsafe fn get<T: Copy>(
    object: AudioObjectID,
    selector: AudioObjectPropertySelector,
) -> Option<T> {
    let mut address = address(selector);
    let mut value = MaybeUninit::<T>::zeroed();
    let mut size = size_of::<T>() as u32;
    // SAFETY: all pointers are live locals and `size` is the capacity of `value`.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&mut address),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast::<c_void>(),
        )
    };
    // SAFETY: `value` was zeroed and the caller guarantees any bit pattern is a valid `T`.
    (status == 0 && size as usize == size_of::<T>()).then(|| unsafe { value.assume_init() })
}

/// Reads a list of object ids.
pub fn get_objects(
    object: AudioObjectID,
    selector: AudioObjectPropertySelector,
) -> Vec<AudioObjectID> {
    let mut address = address(selector);
    let mut size = 0u32;
    // SAFETY: both pointers are live locals.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            object,
            NonNull::from(&mut address),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
        )
    };
    if status != 0 || size == 0 {
        return Vec::new();
    }
    let mut ids = vec![0 as AudioObjectID; size as usize / size_of::<AudioObjectID>()];
    let Some(data) = NonNull::new(ids.as_mut_ptr()) else {
        return Vec::new();
    };
    // SAFETY: `ids` holds `size` bytes, the capacity passed in.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&mut address),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            data.cast::<c_void>(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    ids.truncate(size as usize / size_of::<AudioObjectID>());
    ids
}
