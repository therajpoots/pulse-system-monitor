// Fill rate: layer upon layer over the whole picture, each one blended with what is already there.
// Every layer is one pattern of out-of-focus lights, so that the card has little to compute and much
// to write.
Texture2D<float4> pattern : register(t0);

float4 disc(float2 p, float cells, uint salt) {
    float4 sum = 0.0;
    float2 q = p * cells;
    [unroll] for (int y = -1; y <= 1; y++)
        [unroll] for (int x = -1; x <= 1; x++) {
            float2 c = floor(q) + float2(x, y);
            float2 w = c - floor(c / cells) * cells; // the pattern goes on at its edge
            uint id = key((int)w.x + (int)salt * 17, (int)w.y);
            if (rnd(id) < 0.60) continue;
            float2 to = q - c - 0.5 - (float2(rnd(id + 1u), rnd(id + 2u)) - 0.5) * 0.9;
            float r = 0.24 + 0.30 * rnd(id + 3u);
            float d = length(to) / r;
            // a lens draws the edge of its discs brighter
            float full = smoothstep(1.0, 0.965, d) * (0.62 + 0.38 * smoothstep(0.55, 0.98, d));
            float h = rnd(id + 4u);
            float3 c3 = h < 0.34 ? float3(1.0, 0.58, 0.20) : h < 0.52 ? float3(1.0, 0.80, 0.52) : h < 0.68 ? float3(0.22, 0.60, 1.0) : h < 0.82 ? float3(1.0, 0.18, 0.34) : h < 0.92 ? float3(0.12, 0.95, 0.72) : float3(0.62, 0.32, 1.0);
            sum += float4(c3 * full, full) * (0.35 + 0.65 * rnd(id + 5u));
        }
    return sum;
}

float4 ps_pattern(Full i) : SV_Target { return saturate(disc(i.uv, 6.0, 1u)); }

struct Layer { float4 pos : SV_Position; float2 uv : TEXCOORD0; nointerpolation float3 tint : TEXCOORD1; };
Layer vs_layers(uint v : SV_VertexID, uint i : SV_InstanceID) {
    Layer o;
    float2 p = float2((v << 1) & 2, v & 2);
    o.pos = float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
    float depth = (float)i / 23.0;
    float scale = lerp(1.9, 0.42, pow(depth, 0.8));
    float a = rnd(i + 5u) * 6.28;
    float2 drift = float2(cos(a), sin(a) * 0.4) * 0.012 * (0.4 + depth) * eye.w;
    o.uv = (p - 0.5) * float2(right.w, 1.0) * scale * (1.0 - 0.02 * eye.w * depth) + float2(rnd(i + 40u), rnd(i + 70u)) + drift;
    // near ones are large, faint and shimmer
    float shimmer = 0.75 + 0.25 * sin(eye.w * (0.8 + rnd(i + 9u) * 1.6) + a);
    o.tint = lerp(0.52, 0.15, depth) * shimmer;
    return o;
}
float4 ps_layers(Layer i) : SV_Target { return float4(pattern.Sample(smooth_wrap, i.uv).rgb * i.tint, 1.0); }

float4 ps_night(Full i) : SV_Target {
    float2 q = i.uv - float2(0.5, 0.75);
    float3 c = lerp(float3(0.020, 0.014, 0.050), float3(0.085, 0.030, 0.075), exp(-dot(q, q) * 3.0));
    return float4(c, 1);
}
