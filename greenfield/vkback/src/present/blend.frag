#version 450
// The overlay panel's pixels (present/overlay.rs `panel`): premultiplied RGBA8, rows packed, read
// through their buffer's device address; blended ONE, ONE_MINUS_SRC_ALPHA over the held frame.
#extension GL_EXT_buffer_reference : require
#extension GL_EXT_buffer_reference_uvec2 : require
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Px { uint v[]; };
layout(push_constant) uniform P { vec4 rect; uvec2 addr; ivec2 origin; uint width; uint height; } p;
layout(location = 0) out vec4 o;
void main() {
    ivec2 q = ivec2(gl_FragCoord.xy) - p.origin;
    // Helper lanes of the 2x2 quads on the panel's edges lie outside it (q of -1 when the panel starts on an odd
    // row or column): their index wrapped to 2^32 - 1 and NVIDIA faulted on the read 4 GiB past the buffer
    // (device losses at world entry, 2026-11-30/12-01; learnings windows-nvidia.md). Nothing is read there.
    if (q.x < 0 || q.y < 0 || uint(q.x) >= p.width || uint(q.y) >= p.height) {
        o = vec4(0.0);
        return;
    }
    o = unpackUnorm4x8(Px(p.addr).v[uint(q.y) * p.width + uint(q.x)]);
}
