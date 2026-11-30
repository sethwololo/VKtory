//! A loop that lanes outside EXEC run, in a branch the wave takes together
//! ([`super::lower::lane_loops`]): the distant-shadow walkers' LDS stack pop (a1b20bc4 0x16c0,
//! 0x2750, ...), where `v_readfirstlane_b32` behind a `vccz` loop took a stale stack pointer.

use std::collections::HashSet;

use super::lower::{self, Parts, lower};
use crate::native::{ComputeIo, HwStage, NativeProgram, StageIo};
use crate::{io, ir, resource, structure};

/// A 32-lane console wave. The lanes above s0 (lane 0 never) run
/// `v8 = s1; do { v8 -= 1 } while (no lane's v8 <= 0); s6 = readfirstlane(v8)`
/// (the pop loop's shape: `v_cmp`, `s_cbranch_vccz`, the exit taken on a lane's own bit); v8 of the lanes outside EXEC holds
/// `t + 100` from before. The console reads the first lane of EXEC: 0. The region holds a
/// `v_writelane_b32`, so `lower::scalar_splits` has its skip taken wave-wide, and the lanes
/// outside EXEC then run the loop too.
fn pop_loop() -> NativeProgram {
    let words = [
        0x4A10_00FFu32, // v_add_nc_u32 v8, 100, v0
        100,
        0x7D82_0000, // v_cmp_lt_u32 vcc_lo, s0, v0
        0xBE8D_3C6A, // s_and_saveexec_b32 s13, vcc_lo
        0xBF88_0007, // s_cbranch_execz over the region
        0xD761_0007, // v_writelane_b32 v7, s1, 31
        (128 + 31) << 9 | 1,
        0x7E10_0201, // v_mov_b32 v8, s1
        0x4A10_10C1, // L: v_add_nc_u32 v8, -1, v8
        0x7D08_1081, //    v_cmp_gt_i32 vcc_lo, 1, v8
        0xBF86_FFFD, //    s_cbranch_vccz L
        0x7E0C_0508, // v_readfirstlane_b32 s6, v8
        0xBEFE_030D, // s_mov_b32 exec_lo, s13
        0x7E0A_0206, // v_mov_b32 v5, s6
        0xBF81_0000, // s_endpgm
    ];
    NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 16,
        layout: vec![],
        used: vec![],
        io: StageIo::Cs(ComputeIo { rsrc2: 0, threads: [32, 1, 1] }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

/// Whether the first-lane read behind the loop keeps an EXEC guard.
fn first_lane_guard(p: &ir::Program, st: &structure::Structured) -> bool {
    let (b, i) = p
        .blocks
        .iter()
        .enumerate()
        .find_map(|(b, blk)| blk.insts.iter().position(|i| i.name() == "v_readfirstlane_b32").map(|i| (b, i)))
        .expect("the first-lane read");
    st.guards[b][i].is_some()
}

#[test]
fn a_loop_lanes_outside_exec_run_is_taken_wave_wide_with_the_skip_around_it() {
    let native = pop_loop();
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let skip = (0..p.blocks.len())
        .find(|&b| p.blocks[b].insts.last().is_some_and(|i| i.name() == "s_cbranch_execz"))
        .expect("the skip");
    // per lane the lanes outside EXEC skip the region: nothing to take
    assert_eq!(lower::scalar_splits(&p, &st), Some(vec![skip]));
    assert!(lower::lane_loops(&p, &st).is_empty());
    // wave-wide, every lane runs the loop; its closing branch decided by each lane's own bit sends
    // the lanes outside EXEC round to the loop limit, and the read behind it counts only the lanes
    // that left: lane 0's stale value
    let wide = HashSet::from([skip]);
    let st = structure::structure_wide(&p, &wide).expect("structure_wide");
    let loops = lower::lane_loops(&p, &st);
    assert_eq!(loops.len(), 1, "the loop's closing branch: {loops:?}");
    assert!(!first_lane_guard(&p, &st), "the read counts the lanes that reach it");
    // the whole wave leaves together, and the read is of the first lane in EXEC
    let wide: HashSet<usize> = wide.union(&loops).copied().collect();
    let st = structure::structure_wide(&p, &wide).expect("structure_wide");
    assert!(lower::lane_loops(&p, &st).is_empty(), "nothing left per lane");
    assert!(first_lane_guard(&p, &st), "the read is of the first lane in EXEC");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, &native).expect("io::raise");
    for host_wave in [32u32, 64] {
        let was = lower::TEST_HOST_WAVE.replace(Some(host_wave));
        let out = lower(&Parts {
            native: &native,
            p: &p,
            st: &st,
            io: &io,
            res: &res,
            inputs: vec![],
            outputs: vec![],
            prims: vec![],
            mesh_stride: 0,
        });
        lower::TEST_HOST_WAVE.set(was);
        out.unwrap_or_else(|e| panic!("host waves of {host_wave}: {e}"));
    }
}
