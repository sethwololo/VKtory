//! The device's waves, for the translator and the pipelines: one look at the device at start (the Windows
//! port's NVIDIA card runs 32-lane subgroups only; the reference RX 9070 XT runs 32 and 64).
//!
//! On a device without 64-lane subgroups, [`set_from_device`] tells the translator through this process's
//! environment (victory-shader `set_vkback_host`: `VICTORY_HOST_MAX_WAVE`, `VICTORY_HOST_RDNA`; translate-dir,
//! a child of this process, inherits it, and the PE side reads it in the same process on Windows) and asks for
//! exact forms only (`VICTORY_WAVE_LOCAL=idiom`: no per-half-wave approximation of a console 64-lane wave, the
//! Windows port's decision of 2026-11-30, ROADMAP "Console wave64 on 32-lane hosts"). All three are part of
//! the translation cache's key. [`max_lanes`] tells the pipelines (pipejob.rs `stage_size`).

use ash::vk;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

static MAX_LANES: AtomicU32 = AtomicU32::new(64);

/// The widest subgroup the device runs (64 until [`set_from_device`] says otherwise).
pub fn max_lanes() -> u32 {
    MAX_LANES.load(Relaxed)
}

/// Reads the device's subgroup sizes and vendor and, on a device without 64-lane subgroups, sets the
/// translator's host and the pipelines' lanes (module doc). A value the environment already holds that
/// disagrees with the device is a loud error (the translations would not run there); one that agrees stays.
pub fn set_from_device(instance: &ash::Instance, pdev: vk::PhysicalDevice, log: &mut dyn FnMut(&str)) {
    let mut ssc = vk::PhysicalDeviceSubgroupSizeControlProperties::default();
    let mut p2 = vk::PhysicalDeviceProperties2::default().push_next(&mut ssc);
    // SAFETY: a property query of the device in use.
    unsafe { instance.get_physical_device_properties2(pdev, &mut p2) };
    let vendor = p2.properties.vendor_id;
    let max = ssc.max_subgroup_size;
    MAX_LANES.store(max, Relaxed);
    if max >= 64 {
        return;
    }
    let want = [("VICTORY_HOST_MAX_WAVE", max.to_string()), ("VICTORY_HOST_RDNA", u8::from(vendor == 0x1002).to_string()), ("VICTORY_WAVE_LOCAL", "idiom".to_string())];
    for (name, value) in want {
        match std::env::var(name) {
            Ok(v) if v.trim() == value => {}
            Ok(v) => {
                umem::loud::fail("the translator's host setting disagrees with the device", || format!("{name}={v} is set, the device needs {value} (subgroups up to {max} lanes)"));
            }
            Err(_) => {
                // SAFETY: at the device's start, before any translation reads it; on Windows the environment
                // block is the process's, changed under its own lock (SetEnvironmentVariableW).
                unsafe { std::env::set_var(name, &value) };
            }
        }
    }
    log(&format!("vkback: the device runs subgroups of up to {max} lanes (vendor {vendor:#06x}): translating for a {max}-lane host, exact forms only (VICTORY_WAVE_LOCAL=idiom)"));
}
