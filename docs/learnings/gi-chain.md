# gi-chain: where the structure builder's stray addresses come from (2026-11-28)

Branch greenfield/instance-node (worktree VIctory-gf-inode), the roadmap, continues instance-node.md.
Hand-off, runs, tools and disassembly: <scratch>/gi-chain/ (handoff.md, runs/t1 t2, tools/, disasm/).
No timing was read (PC load). The prison cell is still dark; no run here changed the picture.

## Current state

- **The pages builder stages reach by address without a directory entry are not title memory umem misses.**
  *Solid* (run t2, contents read in the process at the traced frame's present). They are bottom-level structure
  addresses and root-node offsets computed from structure headers that hold other data. The pages in ordinary
  (non-GPU) memory read as zeros or as a thread's stack; the rest lie on reserved streaming ranges with no pages
  mapped, below 4 GiB, or above 64 GiB.
- **About a third of the main top-level structure's instances name a bottom-level structure whose first 64 bytes
  are not a header.** *Solid* for the count in one frame (t2); the first writer is *not known*.
- **Structures and stages decoded** (below): enough to write a structure checker and to read the fault report.
- **`peek_small` lost every read after a few partly mapped ranges** (994f0d37): fixed, with a test.

## The stages (console GFX10 disassembly, <scratch>/gi-chain/disasm; all 32 lanes, 32 threads a group)

| program | what it is | inputs by address |
|---|---|---|
| c42a3195 | copy of a structure, source root 0 to destination root 1, `(header[+4] << 6) + 64` bytes; with constant 1 != 0 it also resets the header's box | both the same address for an update in place |
| 5062bc7a | triangle stage of a bottom-level build/update: reads index and vertex data, atomic min/max into the header's box (+16..+39) | root 4 = structure, root 5 = 32-byte geometry table (+0 vertex address, +8 index address, +28 vertex format, +30 index format 42 / 57 / 53 = a packed format decoded through offsets read from the data); constants slot 8 = structure address, primitive count |
| 5279ae36 | bottom-up refit: per node an atomic counter in scratch memory (`buffer_atomic_add ... glc`, compared with the child count), boxes written upward. Reads +0, +12, +52, +56 of its first table buffer and takes a 128-byte-node path at `[+52] + i * 128` when `[+0] >= 0` | first table buffer = structure (same address as its root 0), second = scratch counters |
| 190fbf0e | instance encode of a top-level build: constants slot 3 = structure, instance descriptions (with flag bit 4: an array of pointers to them), a third address, counts, flags. Per instance: the description's structure address (+56, 64 bit; 0 when the mask byte is 0), then **header[+48] & 0x3fffffff of that structure is copied into the node as root pointer** and `address >> 8` into node +60 (0x898) | the bottom level's header at +16, +28, +48, +60 |
| 35e51bb2 | per listed instance node (root 3 = index list, root 0 = nodes, read and written): reads the bottom level's root node and children at `(node[+60] << 8) + (pointer >> 3) * 64` | bottom-level nodes |
| 5552dac6 | writes the four-wide tree of a full build; header +4 and +48 at its end | |

Order in a frame at the cell: 16 bottom-level structures at a time (c42a3195 x16, 5062bc7a x16, sorting/clear stages,
5279ae36 x16), four such batches = 64 updates in place; then five top-level builds (190fbf0e, 35e51bb2 for the big one).

## Layouts read from code and data

- **Bottom-level header** (64 bytes at the structure's address; from data and from 190fbf0e/c42a3195): +0 0 or 2, +4 node
  count, +12 a count (3 on a freshly reset one, else about 0.65 x primitives), +16..+39 box (min, max as floats;
  FLT_MAX / -FLT_MAX = empty), +40 a byte size (count x 128 + 0x400), +48 root pointer = `(node count - 1) << 3 | 5`,
  +52 a 16-bit-float box. Example (872 primitives): `[0, 0x6cd, 0, 0x23f | empty box | 0x12380, 0, 0x3665, 7bff7bff
  fbff7bff fbfffbff]`.
- **Instance node** (128 bytes): transform at +0, +48 id/mask word, +56 root pointer, +60 address >> 8, +120 flags
  (bit 30: read the bottom level's box at +16/+28).
- **Node pointer**: `(index << 3) | kind`, node at `base + index * 64`; kinds as in instance-node.md.
- Root-view slots are not table positions in general; I read table dwords 2k, 2k+1 as root slot k. That fits
  c42a3195 (size from +4) and the data, but **not proven for 5062bc7a and 5279ae36**: read literally, both take a
  count at +12 and an offset at +52 of the structure, and a clean header has a 16-bit-float box at +52. Either the
  128-byte nodes they index are the leaves (+12 = leaf count fits: 575 for 872 triangles) and +52 should hold an
  offset on the console, or the buffer is not the header. Settle it from the translator's user-data map for these
  programs before building on either reading.

## What the runs showed

| run | what | result |
|---|---|---|
| t1 | prison, builder on, bin1, traced frame + root dumps | 79 pages, all below 4 GiB or the >= 128 GiB clamp; every dump "unreadable": the `peek_small` bug |
| t2 | same with the fix, plus `shot.dump` of the ordinary-memory pages | 1,343 pages; dumps good; the analysis below |

- **Ordinary memory at the reached pages** (t2, `shot.dump`): 0xe1ddc0000, 0xe1e1e0000, 0xe1d810000, 0xe1bc50000,
  0xfa92d0000 all zero; 0xe1dbf0000 a thread stack; 0xe1b800000 a heap's block headers. /proc/self/maps: 0xe1cc00000-
  0xe1f610000 is 42 one-MiB private mappings (first 4 KiB read-only): stacks. The title's plain `VirtualAlloc` goes to
  Wine unhooked, and umem takes only XMem requests with GPU bits (victory-hle umem.rs `commit_range`: ret 1,
  uncounted): true, but nothing was found that needs it for the builder. *Solid*.
- **One stray read end to end:** instance 102 of the main structure -> bottom level 0xd7d9ac300, whose first words are
  `be803fc0 0280429e 3f2a8005 be803fc0` -> root pointer 0x140214f4 in the node -> 35e51bb2 reads
  0xd7d9ac300 + (0x140214f4 >> 3) * 64 = 0xe1dab6a80, the stack page in that frame's fault list. *Solid*.
- **The main structure's instance nodes after the frame's encode** (first 1,146 of 4,394; the node array beyond held
  other data in the dump): 335 name streamed structures (regions 0x7, 0xb, 0xc) with small box root pointers; about
  430 name runtime-built ones (0xd7...) with pointers that look right; about 355 carry a float bit pattern or an
  offset of gigabytes as root pointer (140 of them 0x3f7fffff, all one structure 0xd6aacb500). The top-level header's
  box is -FLT_MAX..+FLT_MAX. *Solid* as counts; the streamed structures' contents were not read.
- **The 64 bottom-level structures updated in that frame, header as each stage sees it:** 22 clean; 32 with
  `root = (count - 1) << 3 | 5` holding but extra bits above the count's low 16 (0x3fe06d7 where a twin mesh has
  0x6cd; the +40 size carries the same excess), or words +0/+8 set; 7 not headers (box-node data or floats); 3
  empty. Same before the triangle stage and before the refit: the state is older than the frame. *Solid* as a
  census. *Inconclusive* whether the 32 are wrong or a variant of the format: do not cite them as garbage.
  *Superseded 2026-11-28:* struct-writer.md: they are headers the tree writer computed from a garbage count; a second
  valid form (`n << 3 | 4`) exists and was counted as bad here; the first bad write is the prim encode f6e47efa.
- **Unmapped pages differ a lot by frame:** 8 (instance-node t3), 79 (t1), 1,343 (t2: one refit dispatch of 714 groups
  on a structure whose count word was a float).
- **Buffer copies are not dropped** in these runs (no "memory copy over memory that is not committed", no "buffer copy
  of an unknown buffer"); stores by address opened 1 title buffer (0xd923bc300+0x1c00).

## Ruled out

- "umem omits title allocations without GPU bits, the structures lie there": contents say no (above).
- "5279ae36 walks a base of 0": its null check needs node +60 != 0; small addresses are small non-zero words.

## Open

- **The first writer of a non-header over a runtime structure's header.** *Answered 2026-11-28 (struct-writer.md): not an
  overwrite; builds do not finish, from the prim encode f6e47efa on.* Untested candidates then: the title's copies
  overwriting neighbours after a late or stale size read-back (fork 2c20d7a6: fits "another structure's node data
  at a header address"); the refit 5279ae36 storing boxes at offsets taken from a bad header (feeds itself); a
  16-bit field read or packed wide (the excess sits exactly above bit 16).
- Whether the streamed structures (the cell's walls) are sound: pointers look right, contents unread.
- Rays dead or probes dead (hit counter): not started.

## Tools

- `VKB_WATCH_SHADER=<hashes> VKB_WATCH_SAVE=<dir> [VKB_WATCH_ROOT_KB=640]` + `<shot>.trace`: root views and constant
  addresses of each watched op, before the op (2a7e5af2). <scratch>/gi-chain/trace.sh runs it; tools/memimg.py reads
  the dumps as a memory image; tools/faults.py groups the fault report by op and by the process map.
- `<shot>.dump` with `addr <hex> <bytes>` lines reads title memory at a present (already there; used for the pages).

## Findings on the way

- `peek_small` (selfread.rs) kept the bytes of a short write in its pipe; after ~64 KiB every peek of the run failed
  silently (994f0d37).
- `peek_small` failed a read that fits its 32 KiB limit when the process's pipe was smaller than the read: a
  short write means a full pipe as much as an unmapped range. With an 8 KiB pipe (`ulimit -p 8`), a 32 KiB read
  of fully mapped memory was called unreadable, and `selfread::tests::a_peek_that_ends_in_unmapped_memory_leaves_the_pipe_empty`
  failed on main. The peek now reads the short write and goes on, and drains the pipe on a failure.
- victory-hle umem.rs `commit_range` returns false for non-GPU attributes without a counter (rule 5).
- The trace frame's root-view map keeps slots of earlier pipelines (`rec.root_views` is per list, not per pipeline):
  a dump of "slot 3" of a stage that has no slot 3 is another stage's view.
