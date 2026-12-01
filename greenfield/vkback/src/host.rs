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
/// Whether the device offers D16_UNORM_S8_UINT as a depth/stencil attachment (RADV does; NVIDIA does not, and
/// its driver divides by zero inside vkCreateImage when asked for one: Windows run 20261130-180637).
static D16S8: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Whether the console's D16_UNORM_S8_UINT can be the device's own format (fmt.rs).
pub fn d16s8() -> bool {
    D16S8.load(Relaxed)
}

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
    // SAFETY: as above.
    let ds = unsafe { instance.get_physical_device_format_properties(pdev, vk::Format::D16_UNORM_S8_UINT) };
    let d16s8 = ds.optimal_tiling_features.contains(vk::FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT);
    D16S8.store(d16s8, Relaxed);
    if !d16s8 {
        log("vkback: the device has no D16_UNORM_S8_UINT: the console's D16S8 images are D32_SFLOAT_S8_UINT here (as D24S8 on RADV, fmt.rs): depth kept with more precision than the console's 16 bits");
    }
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

/// [`set_from_device`] for a tool with no device of its own (vk-store's warm step translates before the run,
/// and must key its translations as the run will): the device umem picks by default, the first discrete GPU
/// (umem `Memory::new`). An error when there is none or Vulkan cannot be loaded.
pub fn set_from_default_device(log: &mut dyn FnMut(&str)) -> Result<(), String> {
    // SAFETY: the system's Vulkan loader; the instance lives for this call only and makes nothing.
    unsafe {
        let entry = ash::Entry::load().map_err(|e| format!("vulkan loader: {e}"))?;
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
        let instance = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None).map_err(|e| format!("instance: {e}"))?;
        let found = instance
            .enumerate_physical_devices()
            .map_err(|e| format!("devices: {e}"))
            .and_then(|v| v.into_iter().find(|p| instance.get_physical_device_properties(*p).device_type == vk::PhysicalDeviceType::DISCRETE_GPU).ok_or_else(|| "no discrete GPU".to_string()));
        if let Ok(pdev) = found {
            set_from_device(&instance, pdev, log);
        }
        instance.destroy_instance(None);
        found.map(|_| ())
    }
}

/// `VKB_CHECKPOINTS=1` (checkpoint.rs): checkpoints per op, and NVIDIA's crash diagnostics on the device
/// (umem `Config::gpu_crash_info`), so a loss's vendor binary (`devfault.bin`) names the shader.
pub fn checkpoints_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::envc!("VKB_CHECKPOINTS").is_ok_and(|v| v == "1"))
}

/// After a device loss: what the device says of it (`VK_EXT_device_fault`, where the device offers it): each
/// fault's kind and address, and the driver's description, one line each through `log`. Once per process.
pub fn report_fault(instance: &ash::Instance, dev: &ash::Device, log: &mut dyn FnMut(&str)) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.swap(true, Relaxed) {
        return;
    }
    let f = ash::ext::device_fault::Device::new(instance, dev);
    let mut counts = vk::DeviceFaultCountsEXT::default();
    // SAFETY: a query on a lost device, which this extension is for; the first call only counts.
    let r = unsafe { (f.fp().get_device_fault_info_ext)(dev.handle(), &mut counts, std::ptr::null_mut()) };
    if r != vk::Result::SUCCESS && r != vk::Result::INCOMPLETE {
        log(&format!("vkback: device fault info: {r} (VK_EXT_device_fault not enabled, or nothing to say)"));
        return;
    }
    let mut addresses = vec![vk::DeviceFaultAddressInfoEXT::default(); counts.address_info_count as usize];
    let mut vendors = vec![vk::DeviceFaultVendorInfoEXT::default(); counts.vendor_info_count as usize];
    let mut info = vk::DeviceFaultInfoEXT::default();
    info.p_address_infos = addresses.as_mut_ptr();
    info.p_vendor_infos = vendors.as_mut_ptr();
    // The vendor binary (NVIDIA: a GPU crash dump, read with Nsight Graphics) goes next to vk.log as devfault.bin.
    let mut binary = vec![0u8; counts.vendor_binary_size as usize];
    info.p_vendor_binary_data = binary.as_mut_ptr().cast();
    // SAFETY: arrays as long as the counts say.
    let r = unsafe { (f.fp().get_device_fault_info_ext)(dev.handle(), &mut counts, &mut info) };
    let text = |b: &[std::ffi::c_char]| unsafe { std::ffi::CStr::from_ptr(b.as_ptr()) }.to_string_lossy().into_owned();
    log(&format!("vkback: DEVICE FAULT ({r}): {}; {} address infos, {} vendor infos", text(&info.description), counts.address_info_count, counts.vendor_info_count));
    for a in addresses.iter().take(counts.address_info_count as usize) {
        let lo = a.reported_address & !(a.address_precision.saturating_sub(1));
        log(&format!(
            "vkback: device fault address {:?} at {:#x} (precision {:#x}: {lo:#x}..{:#x}); minus the title bias {:#x}: {:#x}",
            a.address_type,
            a.reported_address,
            a.address_precision,
            lo + a.address_precision,
            umem::BIAS_REQUEST,
            a.reported_address.wrapping_sub(umem::BIAS_REQUEST)
        ));
    }
    if counts.vendor_binary_size > 0 {
        let to = crate::envc!("VKB_LIVE_LOG").ok().map(std::path::PathBuf::from).and_then(|p| p.parent().map(|d| d.join("devfault.bin")));
        match to.map(|p| (std::fs::write(&p, &binary[..counts.vendor_binary_size as usize]), p)) {
            Some((Ok(()), p)) => log(&format!("vkback: device fault vendor binary: {} bytes in {}", counts.vendor_binary_size, p.display())),
            Some((Err(e), p)) => log(&format!("vkback: device fault vendor binary not written to {}: {e}", p.display())),
            None => log(&format!("vkback: device fault vendor binary of {} bytes not written (VKB_LIVE_LOG not set)", counts.vendor_binary_size)),
        }
    }
    for v in vendors.iter().take(counts.vendor_info_count as usize) {
        log(&format!("vkback: device fault vendor info: {} (code {:#x}, data {:#x})", text(&v.description), v.vendor_fault_code, v.vendor_fault_data));
    }
}
