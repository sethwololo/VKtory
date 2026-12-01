"""faultwho.py <bindlog> <fault address hex> [window]: what was at a GPU fault address, from a UMEM_BINDLOG file.

Prints every `va bind/unbind` range holding the address (last ones last), and for arena blocks the
`arena place` images whose block-relative range holds it or ends within `window` bytes below it,
with their `retire` and `arena free` lines.
"""
import sys
from collections import defaultdict

path, addr = sys.argv[1], int(sys.argv[2], 16)
window = int(sys.argv[3], 16) if len(sys.argv) > 3 else 0x100000

va = []                     # (ns, kind, base, size, type, handle)
mem_base = {}               # memory handle -> list of (ns, base) binds
places = []                 # (ns, img, mem, off, size, serial)
life = defaultdict(list)    # img -> lines
last_ns = 0
for line in open(path, encoding="utf-8", errors="replace"):
    p = line.split()
    if len(p) < 3:
        continue
    try:
        ns = int(p[0])
    except ValueError:
        continue
    last_ns = ns
    if p[1] == "va" and len(p) >= 7:
        base, size = int(p[3], 16), int(p[4], 16)
        va.append((ns, p[2], base, size, p[5], p[6]))
        if p[5] == "DEVICE_MEMORY" and p[2] == "bind":
            mem_base.setdefault(p[6], []).append((ns, base))
    elif p[1] == "arena" and p[2] == "place":
        kv = dict(x.split("=", 1) for x in p[3:] if "=" in x)
        places.append((ns, kv["img"], kv["mem"], int(kv["off"], 16), int(kv["size"], 16), kv.get("serial")))
    elif (p[1] == "arena" and p[2] == "free") or p[1] == "retire":
        kv = dict(x.split("=", 1) for x in p[2:] if "=" in x)
        life[kv.get("img")].append(line.strip())

end = last_ns
print(f"log ends at {end}; times below are seconds before the end")
print(f"== va ranges holding {addr:#x}")
hits = [v for v in va if v[2] <= addr < v[2] + v[3]]
for v in hits[-12:]:
    print(f"  -{(end - v[0]) / 1e9:8.3f} s  {v[1]:6} {v[2]:#x}+{v[3]:#x} {v[4]} {v[5]}")
print(f"  ({len(hits)} in all)")
print(f"== arena images at or just below {addr:#x} (window {window:#x})")
n = 0
for ns, img, mem, off, size, serial in places:
    for bns, base in mem_base.get(mem, []):
        lo, hi = base + off, base + off + size
        if lo <= addr < hi or (hi <= addr < hi + window):
            n += 1
            where = "holds it" if lo <= addr < hi else f"ends {addr - hi:#x} below"
            print(f"  -{(end - ns) / 1e9:8.3f} s  img={img} {lo:#x}..{hi:#x} ({where}) placed serial={serial}")
            for l in life.get(img, []):
                lns = int(l.split()[0])
                print(f"        -{(end - lns) / 1e9:8.3f} s  {' '.join(l.split()[1:])}")
print(f"  ({n} in all)")
