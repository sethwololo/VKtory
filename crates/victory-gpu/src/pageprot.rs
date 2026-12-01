//! The one owner of the CPU protection of title data pages (docs/TASKS.md 6a, "VRAM replicas"; grillings of
//! 2026-12-01).
//!
//! Three parties change the protection of title memory: the guards of the texture write watch (`watch.rs`,
//! `watch/live.rs`: read-only blocks, write access back on a fault), the title itself (`VirtualProtect`, victory-hle
//! `hostmem.rs`) and the runtime when it shows a view (victory-hle `xmem.rs`). A VRAM replica adds a fourth wish: a
//! page whose GPU copy lives in VRAM must not be touched by the CPU at all (`PAGE_NOACCESS`), or the CPU reads and
//! writes a stale master. With each party calling `VirtualProtect` itself, any of them would undo that silently (a
//! guard's re-arm makes the page read-only again, a write fault's open makes it writable).
//!
//! So every protection change of title data goes through [`protect`]. For a 64 KiB block without a replica it is the
//! same `VirtualProtect` call as before, with the same answer. For a block with a replica the CPU's access stays
//! `PAGE_NOACCESS`: what was asked is kept as the block's *shadow* (and is what the caller is told was there next
//! time), and comes into force when the replica goes ([`replica_off`]). The parties keep combining their wishes as
//! they did before this module; the replica is the layer on top.
//!
//! Granularity: 64 KiB, umem's view grid on Windows (one `VirtualProtect` covers one view; the callers already split
//! at the grid, victory-hle `hostmem.rs`) and the guards' block.
use std::collections::BTreeMap;
use std::sync::Mutex;

use windows_sys::Win32::System::Memory::{PAGE_NOACCESS, PAGE_PROTECTION_FLAGS, VirtualProtect};

/// A replica block's unit (umem's view grid, the guards' block, the console's page).
pub(crate) const BLOCK: usize = 64 << 10;

/// Blocks (address / [`BLOCK`]) with a replica, and their shadow: the protection the other parties last asked for,
/// in force once the replica goes.
static REPLICAS: Mutex<BTreeMap<usize, PAGE_PROTECTION_FLAGS>> = Mutex::new(BTreeMap::new());
/// Whether [`REPLICAS`] has ever held a block: until then [`protect`] takes no lock.
static ANY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn replicas() -> std::sync::MutexGuard<'static, BTreeMap<usize, PAGE_PROTECTION_FLAGS>> {
    REPLICAS.lock().unwrap_or_else(|e| e.into_inner())
}

/// `VirtualProtect(at, len, prot, old)` for title data. Blocks with a replica keep `PAGE_NOACCESS`: `prot` becomes
/// their shadow, and `old` is their shadow before (the first block's, as `VirtualProtect` answers for the first
/// page). Returns what `VirtualProtect` returns (nonzero: done).
pub fn protect(at: usize, len: usize, prot: PAGE_PROTECTION_FLAGS, old: &mut PAGE_PROTECTION_FLAGS) -> i32 {
    if !ANY.load(std::sync::atomic::Ordering::Acquire) || len == 0 {
        // SAFETY: the caller's range of title memory; protection only.
        return unsafe { VirtualProtect(at as *const _, len, prot, old) };
    }
    let mut r = replicas();
    let (first, end) = (at / BLOCK, (at + len).div_ceil(BLOCK));
    if r.range(first..end).next().is_none() {
        drop(r);
        // SAFETY: as above.
        return unsafe { VirtualProtect(at as *const _, len, prot, old) };
    }
    // Block by block: the replica blocks' shadow, the others' protection. Under the lock, so a replica cannot come
    // or go between the look and the call.
    let mut a = at;
    let mut answered = false;
    while a < at + len {
        let next = ((a / BLOCK + 1) * BLOCK).min(at + len);
        let mut was = 0;
        match r.get_mut(&(a / BLOCK)) {
            Some(shadow) => {
                was = *shadow;
                *shadow = prot;
            }
            None => {
                // SAFETY: as above.
                if unsafe { VirtualProtect(a as *const _, next - a, prot, &mut was) } == 0 {
                    return 0;
                }
            }
        }
        if !answered {
            *old = was;
            answered = true;
        }
        a = next;
    }
    1
}

/// Block `block` gets a replica: its CPU access goes (`PAGE_NOACCESS`), what was there becomes its shadow. False if
/// the protection could not be changed (then nothing changed).
pub fn replica_on(block: usize) -> bool {
    let mut r = replicas();
    if r.contains_key(&block) {
        return true;
    }
    let mut was = 0;
    // SAFETY: a block of title memory umem maps; protection only.
    if unsafe { VirtualProtect((block * BLOCK) as *const _, BLOCK, PAGE_NOACCESS, &mut was) } == 0 {
        return false;
    }
    r.insert(block, was);
    ANY.store(true, std::sync::atomic::Ordering::Release);
    true
}

/// Block `block`'s replica went (its bytes are in the master again): the shadow comes into force.
pub fn replica_off(block: usize) -> bool {
    let mut r = replicas();
    let Some(shadow) = r.remove(&block) else { return true };
    let mut was = 0;
    // SAFETY: as in `replica_on`.
    unsafe { VirtualProtect((block * BLOCK) as *const _, BLOCK, shadow, &mut was) != 0 }
}

/// Whether `at` lies in a block with a replica.
pub fn has_replica(at: usize) -> bool {
    ANY.load(std::sync::atomic::Ordering::Acquire) && replicas().contains_key(&(at / BLOCK))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_READONLY, PAGE_READWRITE, VirtualAlloc,
        VirtualFree, VirtualQuery,
    };

    fn now(at: usize) -> PAGE_PROTECTION_FLAGS {
        // SAFETY: plain data filled in by the query.
        let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of the right size.
        unsafe { VirtualQuery(at as *const _, &mut m, size_of_val(&m)) };
        m.Protect
    }

    /// Three blocks; the middle one gets a replica. A guard's read-only over all three and an open back to
    /// read-write leave the middle one without access, its shadow following; the replica going brings the shadow.
    #[test]
    fn a_replica_block_keeps_no_access_and_its_shadow_follows_the_others() {
        // SAFETY: a fresh allocation of our own.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 4 * BLOCK, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let at = base.next_multiple_of(BLOCK);
        let mid = at / BLOCK + 1;
        assert!(replica_on(mid));
        assert_eq!(now(mid * BLOCK), PAGE_NOACCESS);
        let mut old = 0;
        assert_ne!(protect(at, 3 * BLOCK, PAGE_READONLY, &mut old), 0);
        assert_eq!(old, PAGE_READWRITE, "the first block's protection before");
        assert_eq!(now(at), PAGE_READONLY);
        assert_eq!(now(mid * BLOCK), PAGE_NOACCESS, "the replica block keeps no access");
        assert_eq!(now(at + 2 * BLOCK), PAGE_READONLY);
        assert_ne!(protect(mid * BLOCK, BLOCK, PAGE_READWRITE, &mut old), 0);
        assert_eq!(old, PAGE_READONLY, "the shadow is what was asked last");
        assert_eq!(now(mid * BLOCK), PAGE_NOACCESS);
        assert!(has_replica(mid * BLOCK + 5));
        assert!(replica_off(mid));
        assert_eq!(now(mid * BLOCK), PAGE_READWRITE, "the shadow in force");
        assert!(!has_replica(mid * BLOCK));
        // SAFETY: our own allocation.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }

    /// Without a replica in the range, `protect` is `VirtualProtect`: the same answer for a range it refuses.
    #[test]
    fn without_a_replica_it_is_virtual_protect() {
        let mut old = 0;
        // Not committed: refused by both.
        let free = 0x7ff0_0000_0000usize;
        // SAFETY: a query of the system's answer for the same range.
        let direct = unsafe { VirtualProtect(free as *const _, BLOCK, PAGE_READONLY, &mut old) };
        assert_eq!(protect(free, BLOCK, PAGE_READONLY, &mut old), direct);
    }
}
