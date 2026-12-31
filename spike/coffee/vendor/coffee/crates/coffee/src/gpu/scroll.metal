#include <metal_stdlib>
using namespace metal;

struct Moved {
    float4 position [[position]];
    int up [[flat]];
};

vertex Moved moved_vs(uint vid [[vertex_id]], constant int &up [[buffer(0)]]) {
    return { float4(vid == 1 ? 3.0 : -1.0, vid == 2 ? 3.0 : -1.0, 0.0, 1.0), up };
}

fragment half4 moved_fs(Moved in [[stage_in]], texture2d<half, access::read> shown [[texture(0)]]) {
    int2 p = int2(in.position.xy);
    return shown.read(uint2(p.x, p.y + in.up));
}
