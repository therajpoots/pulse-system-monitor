// Two galaxies that fall into each other. The bodies are those of the N-body test: every one of them
// is pulled by all the others, nothing is a recording.
struct Body { float4 at; float4 speed; }; // mass in at.w, what it was in speed.w
StructuredBuffer<Body> bodies : register(t0);

struct Spark { float4 pos : SV_Position; float2 uv : TEXCOORD0; nointerpolation float3 color : TEXCOORD1; };
Spark vs_sparks(uint v : SV_VertexID) {
    static const float2 C[6] = { float2(-1, -1), float2(-1, 1), float2(1, 1), float2(-1, -1), float2(1, 1), float2(1, -1) };
    Body b = bodies[v / 6u];
    Spark o;
    float2 c = C[v % 6u];
    float kind = b.speed.w; // 0 to 1: the first galaxy, 1 to 2: the second; the fraction is how far out it began
    float out_ = frac(kind);
    float r = rnd(v / 6u + 900u);
    bool gas = r < 0.10;
    float wide = gas ? 0.095 : 0.0058 + 0.0085 * pow(rnd(v / 6u + 31u), 7.0);
    float4 p = mul(float4(b.at.xyz, 1.0), view_proj);
    o.pos = p + float4(c * float2(wide / right.w, wide) / up.w, 0, 0);
    o.uv = c;
    float quick = saturate(length(b.speed.xyz) * 0.42);
    float3 inner = kind < 1.0 ? float3(1.0, 0.72, 0.42) : float3(0.75, 0.82, 1.0);
    float3 outer = kind < 1.0 ? float3(1.0, 0.26, 0.42) : float3(0.16, 0.45, 1.0);
    float3 color = lerp(inner, outer, smoothstep(0.05, 0.75, out_));
    color = lerp(color, 1.0, quick * quick * 0.6);
    o.color = gas ? color * color * 0.0125 : color * (0.16 + 1.15 * pow(r, 5.0));
    if (b.at.w > 0.2) { o.color = inner * 2.4; o.pos = p + float4(c * float2(0.05 / right.w, 0.05) / up.w, 0, 0); }
    return o;
}
float4 ps_sparks(Spark i) : SV_Target {
    float d = dot(i.uv, i.uv);
    return float4(i.color * exp(-d * 4.5) * saturate(1.0 - d), 1);
}

float4 ps_space(Full i) : SV_Target {
    float3 d = ray_of(i.uv);
    float3 c = float3(0.0022, 0.0027, 0.0075);
    // seen on the six sides of a box, blended where they meet, so that no seam shows
    float3 w = pow(abs(d), 6.0);
    w /= w.x + w.y + w.z;
    float2 side[3] = { d.yz * 2.6 + 11.0, d.zx * 2.6 + 37.0, d.xy * 2.6 + 61.0 };
    float violet = 0.0, blue = 0.0;
    [unroll] for (int s = 0; s < 3; s++) {
        float2 p = side[s];
        violet += fbm2(p + fbm2(p * 1.7, 3) * 1.4, 5) * w[s];
        blue += fbm2(p * 1.3 + 9.0, 5) * w[s];
    }
    c += float3(0.036, 0.010, 0.050) * smoothstep(0.46, 0.86, violet) + float3(0.004, 0.022, 0.042) * smoothstep(0.48, 0.90, blue);
    uint face = w.x > 0.5 ? 0u : w.y > 0.5 ? 1u : 2u;
    float2 flat_ = face == 0u ? d.yz / abs(d.x) : face == 1u ? d.zx / abs(d.y) : d.xy / abs(d.z);
    [unroll] for (int k = 0; k < 2; k++) {
        float2 q = flat_ * (k == 0 ? 110.0 : 230.0) + 500.0 + k * 50.0 + face * 300.0;
        float r = rnd2(q);
        float2 f = frac(q) - 0.5;
        c += step(0.988, r) * exp(-dot(f, f) * 30.0) * pow(frac(r * 731.0), 3.0) * lerp(float3(1.0, 0.8, 0.6), float3(0.65, 0.8, 1.0), frac(r * 977.0)) * 0.75;
    }
    return float4(c, 1);
}

// ---- what is measured: everybody pulls at everybody ----
RWStructuredBuffer<Body> moved : register(u0);
groupshared float4 tile[256];
[numthreads(256, 1, 1)]
void cs_pull(uint3 id : SV_DispatchThreadID, uint3 tid : SV_GroupThreadID) {
    Body me = bodies[id.x];
    float3 p = me.at.xyz, pull = 0.0;
    for (uint t = 0; t < BODIES; t += 256) {
        tile[tid.x] = bodies[t + tid.x].at;
        GroupMemoryBarrierWithGroupSync();
        [loop] for (uint k = 0; k < 256; k++) {
            float3 d = tile[k].xyz - p;
            float r2 = dot(d, d) + 0.0009;
            float inv = rsqrt(r2);
            pull += d * (inv * inv * inv * tile[k].w);
        }
        GroupMemoryBarrierWithGroupSync();
    }
    me.speed.xyz += pull * how.x;
    me.at.xyz += me.speed.xyz * how.x;
    moved[id.x] = me;
}
