//! Checkpoints (`VKB_CHECKPOINTS=1`): which op a device loss stopped at. Every op mark (`mark`, so every
//! draw, dispatch and copy and the descriptor sync before it) also sets an NVIDIA checkpoint
//! (VK_NV_device_diagnostic_checkpoints) whose marker is a running number; after a loss the driver says,
//! per pipeline stage, the last marker the queue passed, and `report` turns each into the op's label, the
//! title pipeline and its shaders (`pipeline_desc`).
//!
//! Owner: the Windows + NVIDIA port. Reason: the read faults of 2026-11-30 (learnings windows-nvidia.md
//! "The read fault") go to an address nothing was ever bound to; the address does not name the program
//! that read it, the last checkpoint does. Remove when that fault is explained. Off by default: a
//! checkpoint per op costs CPU time on the recording threads (not measured).
use crate::VulkanBackend;
use ash::vk;

/// Ops remembered (marker -> op), the most recent ones: a loss reports markers of the work in flight.
const RING: usize = 1 << 17;

/// `VKB_CHECKPOINTS=1`.
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::envc!("VKB_CHECKPOINTS").is_ok_and(|v| v == "1"))
}

/// The checkpoint functions, with `VKB_CHECKPOINTS=1` on a device that enabled them (umem `has_checkpoints`).
pub(crate) fn fns(d: &crate::dev::Dev) -> Option<ash::nv::device_diagnostic_checkpoints::Device> {
    (on() && d.keep.as_ref().is_some_and(|m| m.has_checkpoints())).then(|| ash::nv::device_diagnostic_checkpoints::Device::new(&d.instance, &d.dev))
}

/// One op behind a marker: the marker, its label, the title pipeline, the serial it was recorded for.
#[derive(Clone, Copy, Default)]
struct Op {
    marker: u64,
    label: &'static str,
    pipeline: u64,
    serial: u64,
}

/// The ops behind the markers (`VulkanBackend::checkpoints`).
#[derive(Default)]
pub(crate) struct Ring {
    next: u64,
    ops: Vec<Op>,
}

impl VulkanBackend {
    /// A checkpoint before the op `label` (with `VKB_CHECKPOINTS=1` on a device that has them).
    pub(crate) fn checkpoint(&mut self, cb: vk::CommandBuffer, label: &'static str) {
        if !self.vk.has_checkpoints() {
            return;
        }
        let r = &mut self.checkpoints;
        if r.ops.is_empty() {
            r.ops = vec![Op::default(); RING];
        }
        // Marker 0 would read as a null pointer: start at 1.
        r.next += 1;
        let marker = r.next;
        r.ops[marker as usize % RING] = Op { marker, label, pipeline: self.rec.cur_pipeline, serial: self.serial };
        unsafe { self.vk.cmd_set_checkpoint(cb, marker) };
    }

    /// A checkpoint before a setup job (`record_setup`: fills, detile, clears, uploads), named by the
    /// source file and line that asked for it (run 230918 faulted in work between the title's ops).
    #[track_caller]
    pub(crate) fn setup_checkpoint(&mut self, cb: vk::CommandBuffer) {
        let at = std::panic::Location::caller();
        let pipeline = self.rec.cur_pipeline;
        self.rec.cur_pipeline = u64::from(at.line());
        self.checkpoint(cb, at.file());
        self.rec.cur_pipeline = pipeline;
    }

    /// After a device loss: the last marker each pipeline stage passed on the queue, and the op behind it.
    pub fn report_checkpoints(&self, log: &mut dyn FnMut(&str)) {
        let Some(nv) = self.vk.checkpoint_fns() else { return };
        let data = unsafe {
            let n = nv.get_queue_checkpoint_data_len(self.d.queue);
            let mut out = vec![vk::CheckpointDataNV::default(); n];
            nv.get_queue_checkpoint_data(self.d.queue, &mut out);
            out
        };
        let r = &self.checkpoints;
        log(&format!("vkback: checkpoints after the loss: {} (the last marker set: {})", data.len(), r.next));
        for c in &data {
            let marker = c.p_checkpoint_marker as u64;
            let op = r.ops.get(marker as usize % RING).filter(|o| o.marker == marker && marker != 0);
            match op {
                Some(o) if o.label.ends_with(".rs") => log(&format!(
                    "vkback: checkpoint at {:?}: marker {marker} ({} before the last set) setup job from {}:{} serial {}",
                    c.stage, r.next - marker, o.label, o.pipeline, o.serial
                )),
                Some(o) => log(&format!(
                    "vkback: checkpoint at {:?}: marker {marker} ({} before the last set) {} pipeline {:#x} serial {} {}",
                    c.stage,
                    r.next - marker,
                    o.label,
                    o.pipeline,
                    o.serial,
                    self.pipeline_desc(o.pipeline)
                )),
                None => log(&format!("vkback: checkpoint at {:?}: marker {marker} (not in the last {RING} ops)", c.stage)),
            }
        }
    }
}
