//! The state one command list's recording owns: what D3D12's `Reset` returns to its defaults.
//!
//! First step toward recording an Execute's lists on several threads (perf-10, design in the learnings
//! `perf-spikes.md` hand-off 10): a recording thread will own one `ListRec` per list, while the caches
//! and the cross-list state stay with the backend. Today it is one field of `VulkanBackend`, reset at
//! every `begin_list`, with the same semantics as the separate fields it replaces.
//!
//! Reference (rule 9): victory-gpu `State::reset` (draw.rs:960, `*self = State::default(); self.pipeline
//! = pipeline`) and D3D12's `ID3D12GraphicsCommandList::Reset`: no heaps, roots, buffers or targets,
//! the default viewports, topology, stencil reference and blend factor, and the list's initial pipeline.

use crate::pipestate;
use frame::backend::{Stage, TargetRef};

/// The topology a list starts with: D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST (4). victory-gpu's default
/// state has the same.
pub const DEFAULT_TOPOLOGY: u32 = 4;

/// Root parameter slots per stage, and root constant words per slot: D3D12's limits (a root signature
/// is at most 64 DWORDs, so it has at most 64 parameters, and one constants parameter at most 64
/// words). Deliberately no second path past them: the title cannot pass more, so a higher slot or
/// word is broken input and fails loudly (`beyond_d3d12`, AGENTS.md rule 32), never a guess.
pub const ROOT_SLOTS: usize = 64;

/// Vertex buffer slots kept per pipeline and per list (`vertex_views`). D3D12 allows 32
/// (D3D12_IA_VERTEX_INPUT_RESOURCE_SLOT_COUNT); this backend keeps 16 and reports a pipeline that
/// uses more (`VbSlots::from_iter`), so the cap is never silent.
pub const VB_SLOTS: usize = 16;

/// Reports input past a limit that is handled on purpose by refusing it (rule 32): the text names
/// the limit and says the missing path is a decision, so the log does not read as a forgotten case.
#[track_caller]
pub fn beyond_d3d12(what: &str, detail: impl FnOnce() -> String) {
    umem::loud::fail(what, || format!("{} (deliberately unhandled: past the D3D12 limit, see listrec.rs ROOT_SLOTS / VB_SLOTS)", detail()));
}

/// Compact `Copy` list of vertex buffer slot indices (`0..VB_SLOTS`) a graphics pipeline binds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VbSlots {
    slots: [u8; VB_SLOTS],
    len: u8,
}

impl VbSlots {
    /// A slot at or past `VB_SLOTS` fails loudly and is left out (the draw reads 0 there, robustness2).
    pub fn from_iter(iter: impl IntoIterator<Item = u32>) -> Self {
        let mut out = Self::default();
        for s in iter {
            if (s as usize) < VB_SLOTS && (out.len as usize) < VB_SLOTS {
                out.slots[out.len as usize] = s as u8;
                out.len += 1;
            } else {
                beyond_d3d12("vertex buffer slot past the 16 this backend keeps", || format!("slot {s}, {} kept", out.len));
            }
        }
        out
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len as usize
    }

    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.slots[..self.len as usize].iter().map(|&s| u32::from(s))
    }

    #[inline]
    pub fn is_slot_zero_only(&self) -> bool {
        self.len == 1 && self.slots[0] == 0
    }
}

#[inline]
fn stage_idx(s: Stage) -> usize {
    match s {
        Stage::Graphics => 0,
        Stage::Compute => 1,
    }
}

#[inline]
fn stage_of(i: usize) -> Stage {
    if i == 0 { Stage::Graphics } else { Stage::Compute }
}

/// `slot` as an index into the per-stage arrays; a slot past D3D12's 64 fails loudly.
#[inline]
#[track_caller]
fn root_slot(what: &str, stage: Stage, slot: u32) -> Option<usize> {
    if (slot as usize) < ROOT_SLOTS {
        Some(slot as usize)
    } else {
        beyond_d3d12(what, || format!("{stage:?} slot {slot}"));
        None
    }
}

/// Each set bit of `mask`, lowest first.
fn bits(mut mask: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        (mask != 0).then(|| {
            let i = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            i
        })
    })
}


pub struct ListRec {
    /// The pipeline draws and dispatches use (the list's initial pipeline after a reset).
    pub cur_pipeline: u64,
    pub bound_heaps: Vec<u64>,
    /// Cached CBV/SRV/UAV heap start from `set_heaps` (`kind == 0`).
    pub cbv_heap_start: u64,
    /// Root constants per stage and slot. Each list is kept across resets (cleared, its memory
    /// kept), so recording allocates nothing once the slots have been used; `root_consts_set` says
    /// which slots this list set.
    root_consts: [[Vec<u32>; ROOT_SLOTS]; 2],
    root_consts_set: [u64; 2],
    root_tables: [[u64; ROOT_SLOTS]; 2],
    root_tables_set: [u64; 2],
    root_views: [[u64; ROOT_SLOTS]; 2],
    root_views_set: [u64; 2],
    pub targets: Vec<TargetRef>,
    pub depth_target: Option<TargetRef>,
    pub viewports: Vec<frame::d3d::Viewport>,
    pub scissors: Vec<frame::d3d::Rect>,
    pub topology: u32,
    /// Stencil reference, blend constants, depth bounds, and the dynamic state set on the list's cb.
    pub list_state: pipestate::ListState,
    /// Live: vertex and index buffers as the title set them.
    pub vertex_views: [Option<frame::d3d::VertexView>; 16],
    pub index_view: Option<frame::d3d::IndexView>,
    /// The next dispatch is counted in threads (`DispatchX` flag 0x20): those threads.
    pub counted_threads: Option<[u32; 3]>,
}

impl ListRec {
    pub fn new() -> Self {
        Self {
            cur_pipeline: 0,
            bound_heaps: vec![],
            cbv_heap_start: 0,
            root_consts: std::array::from_fn(|_| std::array::from_fn(|_| Vec::new())),
            root_consts_set: [0; 2],
            root_tables: [[0; ROOT_SLOTS]; 2],
            root_tables_set: [0; 2],
            root_views: [[0; ROOT_SLOTS]; 2],
            root_views_set: [0; 2],
            targets: vec![],
            depth_target: None,
            viewports: vec![],
            scissors: vec![],
            topology: DEFAULT_TOPOLOGY,
            list_state: Default::default(),
            vertex_views: [None; 16],
            index_view: None,
            counted_threads: None,
        }
    }

    pub fn set_root_constants(&mut self, stage: Stage, slot: u32, offset: u32, values: &[u32]) {
        let Some(i) = root_slot("root constants slot past D3D12's 64", stage, slot) else { return };
        let end = offset as usize + values.len();
        if end > ROOT_SLOTS {
            beyond_d3d12("root constants past D3D12's 64 words", || format!("{stage:?} slot {slot} words {offset}..{end}"));
            return;
        }
        let s = stage_idx(stage);
        let c = &mut self.root_consts[s][i];
        if self.root_consts_set[s] & (1 << i) == 0 {
            self.root_consts_set[s] |= 1 << i;
            c.clear();
        }
        if c.len() < end {
            c.resize(end, 0);
        }
        c[offset as usize..end].copy_from_slice(values);
    }

    #[inline]
    pub fn root_const(&self, stage: Stage, slot: u32, dword: u32) -> u32 {
        let s = stage_idx(stage);
        let set = (slot as usize) < ROOT_SLOTS && self.root_consts_set[s] & (1 << slot) != 0;
        if set { self.root_consts[s][slot as usize].get(dword as usize).copied().unwrap_or(0) } else { 0 }
    }

    #[inline]
    pub fn set_root_table(&mut self, stage: Stage, slot: u32, handle: u64) {
        let Some(i) = root_slot("root table slot past D3D12's 64", stage, slot) else { return };
        let s = stage_idx(stage);
        self.root_tables_set[s] |= 1 << i;
        self.root_tables[s][i] = handle;
    }

    #[inline]
    pub fn root_table(&self, stage: Stage, slot: u32) -> u64 {
        let s = stage_idx(stage);
        let set = (slot as usize) < ROOT_SLOTS && self.root_tables_set[s] & (1 << slot) != 0;
        if set { self.root_tables[s][slot as usize] } else { 0 }
    }

    #[inline]
    pub fn set_root_view(&mut self, stage: Stage, slot: u32, address: u64) {
        let Some(i) = root_slot("root view slot past D3D12's 64", stage, slot) else { return };
        let s = stage_idx(stage);
        self.root_views_set[s] |= 1 << i;
        self.root_views[s][i] = address;
    }

    /// Distinguishes an explicitly bound address `0` (`Some(0)`) from an unset slot (`None`).
    #[inline]
    pub fn root_view(&self, stage: Stage, slot: u32) -> Option<u64> {
        let s = stage_idx(stage);
        ((slot as usize) < ROOT_SLOTS && self.root_views_set[s] & (1 << slot) != 0).then(|| self.root_views[s][slot as usize])
    }

    pub fn all_root_views(&self) -> Vec<((Stage, u32), u64)> {
        (0..2).flat_map(|s| bits(self.root_views_set[s]).map(move |i| ((stage_of(s), i as u32), self.root_views[s][i]))).collect()
    }

    pub fn all_root_tables(&self) -> Vec<((Stage, u32), u64)> {
        (0..2).flat_map(|s| bits(self.root_tables_set[s]).map(move |i| ((stage_of(s), i as u32), self.root_tables[s][i]))).collect()
    }

    pub fn all_root_consts(&self) -> Vec<((Stage, u32), Vec<u32>)> {
        (0..2).flat_map(|s| bits(self.root_consts_set[s]).map(move |i| ((stage_of(s), i as u32), self.root_consts[s][i].clone()))).collect()
    }

    #[cfg(test)]
    pub fn has_no_roots(&self) -> bool {
        self.root_consts_set == [0; 2] && self.root_tables_set == [0; 2] && self.root_views_set == [0; 2]
    }

    /// Back to the state a list starts with, keeping the allocations (~200 lists a present).
    pub fn reset(&mut self, pipeline: u64) {
        self.index_view = None;
        self.vertex_views = Default::default();
        self.bound_heaps.clear();
        self.cbv_heap_start = 0;
        // Only the bits are cleared: a slot's constants are emptied when it is next set, keeping its memory.
        self.root_consts_set = [0; 2];
        self.root_tables_set = [0; 2];
        self.root_views_set = [0; 2];
        self.targets.clear();
        self.depth_target = None;
        self.viewports.clear();
        self.scissors.clear();
        self.topology = DEFAULT_TOPOLOGY;
        self.list_state = Default::default();
        self.counted_threads = None;
        self.cur_pipeline = pipeline;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reset list holds what a new one does, apart from its initial pipeline: nothing of the
    /// previous list leaks (an indexed draw before the list's own IASetIndexBuffer once used the
    /// previous list's buffer).
    #[test]
    fn reset_is_a_fresh_list() {
        let mut r = ListRec::new();
        r.cur_pipeline = 7;
        r.bound_heaps.push(1);
        r.cbv_heap_start = 0x5000;
        r.set_root_constants(Stage::Graphics, 0, 0, &[1, 2]);
        r.set_root_table(Stage::Compute, 1, 3);
        r.set_root_view(Stage::Graphics, 2, 4);
        let t = TargetRef { handle: 1, resource: 5, desc: None, depth: false };
        r.targets.push(t);
        r.depth_target = Some(TargetRef { depth: true, ..t });
        r.viewports.push(frame::d3d::Viewport { x: 0.0, y: 0.0, w: 8.0, h: 8.0, min_depth: 0.0, max_depth: 1.0 });
        r.scissors.push(frame::d3d::Rect { left: 0, top: 0, right: 8, bottom: 8 });
        r.topology = 17;
        r.vertex_views[3] = Some(frame::d3d::VertexView { address: 0x1000, size: 64, stride: 16 });
        r.index_view = Some(frame::d3d::IndexView { address: 0x2000, size: 64, format: 57 });
        r.counted_threads = Some([1, 2, 3]);
        r.reset(9);
        let f = ListRec::new();
        assert_eq!(r.cur_pipeline, 9);
        assert_eq!(r.cbv_heap_start, 0);
        assert!(r.bound_heaps.is_empty() && r.has_no_roots());
        assert!(r.targets.is_empty() && r.depth_target.is_none() && r.viewports.is_empty() && r.scissors.is_empty());
        assert_eq!(r.topology, f.topology);
        assert!(r.vertex_views.iter().all(Option::is_none) && r.index_view.is_none() && r.counted_threads.is_none());
        assert_eq!(format!("{:?}", r.list_state), format!("{:?}", f.list_state));
    }

    #[test]
    fn roots_keep_gaps_zero_views_and_refuse_past_d3d12() {
        let mut r = ListRec::new();
        assert_eq!(r.root_view(Stage::Graphics, 0), None);
        r.set_root_view(Stage::Graphics, 0, 0);
        assert_eq!(r.root_view(Stage::Graphics, 0), Some(0));

        // A gap before the offset reads 0; a later write past the end grows the slot.
        r.set_root_constants(Stage::Graphics, 1, 2, &[10, 20]);
        assert_eq!(r.root_const(Stage::Graphics, 1, 0), 0);
        assert_eq!((r.root_const(Stage::Graphics, 1, 2), r.root_const(Stage::Graphics, 1, 3)), (10, 20));
        r.set_root_constants(Stage::Graphics, 1, 62, &[77, 88]);
        assert_eq!((r.root_const(Stage::Graphics, 1, 2), r.root_const(Stage::Graphics, 1, 61)), (10, 0));
        assert_eq!((r.root_const(Stage::Graphics, 1, 62), r.root_const(Stage::Graphics, 1, 63)), (77, 88));

        // Past D3D12's limits: refused (loudly), nothing stored.
        r.set_root_view(Stage::Compute, 64, 0xdead);
        assert_eq!(r.root_view(Stage::Compute, 64), None);
        r.set_root_constants(Stage::Graphics, 2, 63, &[1, 2]);
        assert_eq!(r.root_const(Stage::Graphics, 2, 63), 0);
        assert!(umem::loud::count("root view slot past D3D12's 64") >= 1);
        assert!(umem::loud::count("root constants past D3D12's 64 words") >= 1);

        // A reset forgets the old values even when the same slot is written again at an offset.
        r.reset(0);
        assert_eq!(r.root_view(Stage::Graphics, 0), None);
        r.set_root_constants(Stage::Graphics, 1, 5, &[99]);
        assert_eq!((r.root_const(Stage::Graphics, 1, 2), r.root_const(Stage::Graphics, 1, 5)), (0, 99));
        assert_eq!(r.root_const(Stage::Graphics, 1, 62), 0);
    }

    #[test]
    fn vb_slots_compact_and_slot_zero() {
        let empty = VbSlots::from_iter([]);
        assert!(empty.is_empty() && !empty.is_slot_zero_only());
        let zero = VbSlots::from_iter([0]);
        assert!(zero.is_slot_zero_only() && zero.len() == 1);
        let multi = VbSlots::from_iter([0, 2, 5]);
        assert!(!multi.is_slot_zero_only());
        assert_eq!(multi.iter().collect::<Vec<_>>(), vec![0, 2, 5]);
        // A slot this backend does not keep is left out loudly, never silently.
        let past = VbSlots::from_iter([1, 16, 3]);
        assert_eq!(past.iter().collect::<Vec<_>>(), vec![1, 3]);
        assert!(umem::loud::count("vertex buffer slot past the 16 this backend keeps") >= 1);
    }
}
