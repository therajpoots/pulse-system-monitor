// What every scene uses: the camera, the sun, random numbers and noise.
cbuffer Frame : register(b0) {
    row_major float4x4 view_proj;
    row_major float4x4 under_proj; // the same view as the wet street shows it
    row_major float4x4 sun_proj;
    float4 eye;   // place of the camera; time in seconds
    float4 right; // of the camera; width / height
    float4 up;    // of the camera; tangent of half the angle it sees
    float4 ahead; // of the camera; number of the frame
    float4 sun;   // direction to the sun
    float4 size;  // of the target: width, height, 1 / width, 1 / height
    float4 how;   // x: 0 picture, 1 reflection, 2 shadow
};

SamplerState smooth_clamp : register(s0);
SamplerState smooth_wrap : register(s1);
SamplerComparisonState shadow_test : register(s2);

static const float PI = 3.14159265;

uint pcg(uint v) {
    uint s = v * 747796405u + 2891336453u;
    uint w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}
uint key(int a, int b) { return pcg((uint)a * 73856093u ^ pcg((uint)b * 19349663u + 77u)); }
float rnd(uint v) { return (pcg(v) & 0xffffffu) / 16777216.0; }
float rnd2(float2 p) { return rnd(key((int)floor(p.x), (int)floor(p.y))); }

float noise2(float2 p) {
    float2 i = floor(p), f = p - i;
    f = f * f * (3.0 - 2.0 * f);
    float a = rnd2(i), b = rnd2(i + float2(1, 0)), c = rnd2(i + float2(0, 1)), d = rnd2(i + float2(1, 1));
    return lerp(lerp(a, b, f.x), lerp(c, d, f.x), f.y);
}
float fbm2(float2 p, int octaves) {
    float sum = 0.0, part = 0.5;
    for (int i = 0; i < octaves; i++) {
        sum += noise2(p) * part;
        p = mul(float2x2(1.6, 1.2, -1.2, 1.6), p) + 3.7;
        part *= 0.5;
    }
    return sum;
}

float3 film(float3 x) { // the curve of a film: bright light turns white softly
    x = max(x, 0.0);
    return saturate((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14));
}

struct Full { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
Full vs_full(uint id : SV_VertexID) {
    Full o;
    o.uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(o.uv * float2(2, -2) + float2(-1, 1), 1, 1);
    return o;
}
float3 ray_of(float2 uv) {
    float2 p = (uv * 2.0 - 1.0) * float2(right.w, -1.0) * up.w;
    return normalize(ahead.xyz + right.xyz * p.x + up.xyz * p.y);
}
