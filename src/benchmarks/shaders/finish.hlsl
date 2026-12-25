// The last steps of a picture: light that spills over the edges of bright things, the curve of a
// film, a little darker at the corners.
Texture2D<float4> tex0 : register(t0);
Texture2D<float4> tex1 : register(t1);

// smaller by half; the first time only what is brighter than white
float4 ps_shrink(Full i) : SV_Target {
    float2 e = size.zw * 0.5;
    float3 a = tex0.SampleLevel(smooth_clamp, i.uv + float2(-e.x, -e.y), 0).rgb;
    float3 b = tex0.SampleLevel(smooth_clamp, i.uv + float2(e.x, -e.y), 0).rgb;
    float3 c = tex0.SampleLevel(smooth_clamp, i.uv + float2(-e.x, e.y), 0).rgb;
    float3 d = tex0.SampleLevel(smooth_clamp, i.uv + float2(e.x, e.y), 0).rgb;
    if (how.y > 0.5) {
        // single bright points must not flicker
        float4 w = 1.0 / (1.0 + float4(max(a.r, max(a.g, a.b)), max(b.r, max(b.g, b.b)), max(c.r, max(c.g, c.b)), max(d.r, max(d.g, d.b))));
        float3 sum = (a * w.x + b * w.y + c * w.z + d * w.w) / dot(w, 1.0);
        float most = max(sum.r, max(sum.g, sum.b));
        return float4(sum * saturate((most - how.z) / max(most, 0.001)), 1);
    }
    return float4((a + b + c + d) * 0.25, 1);
}

// back to twice the size, soft, added to the next larger one
float4 ps_grow(Full i) : SV_Target {
    float2 e = size.zw;
    float3 c = tex0.SampleLevel(smooth_clamp, i.uv, 0).rgb * 4.0;
    c += (tex0.SampleLevel(smooth_clamp, i.uv + float2(e.x, 0), 0).rgb + tex0.SampleLevel(smooth_clamp, i.uv - float2(e.x, 0), 0).rgb) * 2.0;
    c += (tex0.SampleLevel(smooth_clamp, i.uv + float2(0, e.y), 0).rgb + tex0.SampleLevel(smooth_clamp, i.uv - float2(0, e.y), 0).rgb) * 2.0;
    c += tex0.SampleLevel(smooth_clamp, i.uv + e, 0).rgb + tex0.SampleLevel(smooth_clamp, i.uv - e, 0).rgb;
    c += tex0.SampleLevel(smooth_clamp, i.uv + float2(e.x, -e.y), 0).rgb + tex0.SampleLevel(smooth_clamp, i.uv + float2(-e.x, e.y), 0).rgb;
    return float4(c / 16.0, 1);
}

float4 ps_finish(Full i) : SV_Target {
    float3 c = tex0.SampleLevel(smooth_clamp, i.uv, 0).rgb;
    c += tex1.SampleLevel(smooth_clamp, i.uv, 0).rgb * how.z;
    float2 q = i.uv - 0.5;
    c *= 1.0 - dot(q, q) * 0.75;
    c = film(c * how.w);
    c = pow(c, 1.0 / 2.2);
    // too little to be seen, but it keeps the sky free of steps
    c += (rnd(key((int)i.pos.x, (int)i.pos.y) + (uint)ahead.w) - 0.5) / 160.0;
    return float4(c, 1);
}

float4 ps_copy(Full i) : SV_Target {
    return float4(tex0.SampleLevel(smooth_clamp, i.uv, 0).rgb, 1);
}
