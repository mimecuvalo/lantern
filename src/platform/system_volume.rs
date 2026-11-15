//! The system's output volume — what the Sound menu and the volume keys
//! set — so Lantern's volume slider is that, as Winamp's drove the Windows
//! wave-out mixer.
//!
//! The level read and written is the default output device's virtual main
//! volume (`vmvc`, once AudioHardwareService's, now served by the HAL
//! itself): it spans devices that only have per-channel volumes. A device with no volume at all (some HDMI and USB
//! outputs) answers `None`, and the caller falls back to its own gain.
//!
//! Listeners run on a CoreAudio thread; they only raise a flag and wake the
//! event loop, which reads the new level on the main thread.

// C calls into CoreAudio, each with its SAFETY note, as macos.rs's into AppKit.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use objc2_core_audio::{
    AudioObjectAddPropertyListener, AudioObjectGetPropertyData, AudioObjectHasProperty,
    AudioObjectID, AudioObjectIsPropertySettable, AudioObjectPropertyAddress,
    AudioObjectPropertySelector, AudioObjectRemovePropertyListener, AudioObjectSetPropertyData,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
};

/// `kAudioHardwareServiceDeviceProperty_VirtualMainVolume`, which lives in
/// AudioToolbox's headers though the HAL answers it.
const VIRTUAL_MAIN_VOLUME: AudioObjectPropertySelector = u32::from_be_bytes(*b"vmvc");

/// Set by the listeners, taken by [`changed`].
static CHANGED: AtomicBool = AtomicBool::new(false);
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
/// The device whose volume is being listened to; 0 for none.
static WATCHED: AtomicU32 = AtomicU32::new(0);

const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

/// A property address as the CoreAudio calls take it.
fn addr(a: &AudioObjectPropertyAddress) -> NonNull<AudioObjectPropertyAddress> {
    NonNull::from(a)
}

const DEFAULT_DEVICE: AudioObjectPropertyAddress = AudioObjectPropertyAddress {
    mSelector: kAudioHardwarePropertyDefaultOutputDevice,
    mScope: kAudioObjectPropertyScopeGlobal,
    mElement: kAudioObjectPropertyElementMain,
};

const VOLUME: AudioObjectPropertyAddress = AudioObjectPropertyAddress {
    mSelector: VIRTUAL_MAIN_VOLUME,
    mScope: kAudioObjectPropertyScopeOutput,
    mElement: kAudioObjectPropertyElementMain,
};

unsafe extern "C-unwind" fn on_change(
    _: AudioObjectID,
    _: u32,
    _: NonNull<AudioObjectPropertyAddress>,
    _: *mut c_void,
) -> i32 {
    CHANGED.store(true, Ordering::Relaxed);
    if let Some(wake) = WAKE.get() {
        wake();
    }
    0
}

/// Read property `address` of `object` into a `T`.
fn get<T: Default>(object: AudioObjectID, address: &AudioObjectPropertyAddress) -> Option<T> {
    let mut value = T::default();
    let mut size = size_of::<T>() as u32;
    // SAFETY: `value` is a `T` of `size` bytes, which is what the property
    // holds (an AudioObjectID or a Float32).
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            addr(address),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    (status == 0 && size as usize == size_of::<T>()).then_some(value)
}

fn default_device() -> Option<AudioObjectID> {
    get::<AudioObjectID>(SYSTEM, &DEFAULT_DEVICE).filter(|&d| d != 0)
}

/// The default output device, if its volume can be both read and set.
fn device() -> Option<AudioObjectID> {
    let device = default_device()?;
    let mut settable = 0u8;
    // SAFETY: documented AudioObject queries on a live device id.
    let ok = unsafe {
        AudioObjectHasProperty(device, addr(&VOLUME))
            && AudioObjectIsPropertySettable(device, addr(&VOLUME), NonNull::from(&mut settable))
                == 0
    };
    (ok && settable != 0).then_some(device)
}

/// Start listening for the system volume changing, or the output device
/// changing under it. `wake` nudges the event loop.
pub fn watch(wake: impl Fn() + Send + Sync + 'static) {
    if WAKE.set(Box::new(wake)).is_err() {
        return;
    }
    // SAFETY: `on_change` is a plain function, valid for the process.
    unsafe {
        AudioObjectAddPropertyListener(
            SYSTEM,
            addr(&DEFAULT_DEVICE),
            Some(on_change),
            std::ptr::null_mut(),
        );
    }
    follow_default_device();
}

/// Move the volume listener to the current default output device.
fn follow_default_device() {
    let now = device().unwrap_or(0);
    let before = WATCHED.swap(now, Ordering::Relaxed);
    if before == now {
        return;
    }
    // SAFETY: as in `watch`; removing a listener from a device that has
    // gone away fails harmlessly.
    unsafe {
        if before != 0 {
            AudioObjectRemovePropertyListener(
                before,
                addr(&VOLUME),
                Some(on_change),
                std::ptr::null_mut(),
            );
        }
        if now != 0 {
            AudioObjectAddPropertyListener(
                now,
                addr(&VOLUME),
                Some(on_change),
                std::ptr::null_mut(),
            );
        }
    }
}

/// Whether the volume or the device changed since last asked.
pub fn changed() -> bool {
    let changed = CHANGED.swap(false, Ordering::Relaxed);
    if changed {
        follow_default_device();
    }
    changed
}

/// The system volume, 0.0..=1.0, or `None` if the output has none.
pub fn get_volume() -> Option<f32> {
    get::<f32>(device()?, &VOLUME).map(|v| v.clamp(0.0, 1.0))
}

/// Set the system volume. Returns false if the output has none.
pub fn set_volume(volume: f32) -> bool {
    let Some(device) = device() else {
        return false;
    };
    let value = volume.clamp(0.0, 1.0);
    // SAFETY: a Float32 for a Float32 property.
    let status = unsafe {
        AudioObjectSetPropertyData(
            device,
            addr(&VOLUME),
            0,
            std::ptr::null(),
            size_of::<f32>() as u32,
            NonNull::from(&value).cast(),
        )
    };
    status == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads only; CI machines may have no output device at all.
    #[test]
    fn system_volume_reads_in_range() {
        match get_volume() {
            Some(v) => {
                println!("system volume {v:.3} on device {:?}", default_device());
                assert!((0.0..=1.0).contains(&v));
            }
            None => println!("SKIPPED: no output device with a volume"),
        }
    }
}
