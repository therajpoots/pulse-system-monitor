// A lake between mountains in the last light of the day. Nothing here has corners: for every pixel
// a ray feels its way to the ground, from there to the sun and, on the water, back to the mountains.
Texture2D<float> grain : register(t0);

static const float SEA = 0.0;
static const float PEAK = 620.0;
static const float3 LAST_LIGHT = float3(1.0, 0.50, 0.27);

float3 bumps(float2 p) { // height and how it changes
    float2 i = floor(p), f = p - i;
    float2 u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0), du = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    float4 g = grain.GatherRed(smooth_wrap, (i + 1.0) / 256.0);
    float a = g.w, b = g.z, c = g.x, d = g.y;
    float k = a - b - c + d;
    return float3(a + (b - a) * u.x + (c - a) * u.y + k * u.x * u.y, du * (float2(b - a, c - a) + k * u.yx));
}

// steep places stay bare: where the ground already slopes, less is added
float ground(float2 x, int octaves) {
    float2 p = x * 0.00125 + float2(3.1, 11.7);
    float sum = 0.0, part = 1.0;
    float2 slope = 0.0;
    [loop] for (int i = 0; i < octaves; i++) {
        float3 n = bumps(p);
        slope += n.yz;
        sum += part * n.x / (1.0 + dot(slope, slope));
        part *= 0.5;
        p = mul(float2x2(1.6, -1.2, 1.2, 1.6), p);
    }
    // a valley for the lake, along the way of the camera
    float valley = x.x - 90.0 * sin(x.y * 0.0021);
    float side = smoothstep(120.0, 900.0, abs(valley));
    float end = smoothstep(1500.0, 3300.0, x.y - eye.z * 0.0);
    float shape = lerp(0.20, 1.0, max(side, end * 0.85));
    return (sum * 560.0 - 60.0) * shape - 62.0 * (1.0 - max(side, end));
}

float walk(float3 o, float3 d, float from, float to, int steps, int octaves, float care) {
    if (d.y > 0.0) to = min(to, (PEAK - o.y) / d.y);
    float t = from;
    [loop] for (int i = 0; i < steps; i++) {
        if (t > to) return -1.0;
        float3 p = o + d * t;
        float h = p.y - ground(p.xz, octaves);
        if (h < care * t) break;
        t += h * 0.46 + care * t * 0.5;
    }
    return t > to ? -1.0 : t;
}

float sun_reaches(float3 p, int steps) {
    float open = 1.0, t = 6.0;
    [loop] for (int i = 0; i < steps; i++) {
        float3 q = p + sun.xyz * t;
        if (q.y > PEAK) break;
        float h = q.y - ground(q.xz, 6);
        open = min(open, 14.0 * h / t);
        if (open < 0.01) break;
        t += clamp(h * 0.7, 5.0, 90.0);
    }
    return saturate(open);
}

float clouds(float2 p) {
    float sum = 0.0, part = 0.5;
    [unroll] for (int i = 0; i < 5; i++) {
        sum += bumps(p).x * part;
        p = mul(float2x2(1.6, -1.2, 1.2, 1.6), p) + 5.3;
        part *= 0.5;
    }
    return sum;
}

float3 sky(float3 d, bool detailed) {
    float h = max(d.y, 0.0);
    float s = saturate(dot(d, sun.xyz));
    float toward = pow(saturate(dot(normalize(d.xz), normalize(sun.xz)) * 0.5 + 0.5), 2.0);
    float3 low = lerp(float3(0.36, 0.30, 0.45), float3(1.25, 0.56, 0.25), toward);
    float3 middle = lerp(float3(0.20, 0.27, 0.50), float3(0.55, 0.40, 0.50), toward);
    float3 c = lerp(low, middle, saturate(h * 4.2));
    c = lerp(c, float3(0.055, 0.115, 0.30), saturate(pow(h, 0.62) * 1.15));
    c += LAST_LIGHT * (pow(s, 6.0) * 0.30 + pow(s, 60.0) * 0.9 + pow(s, 700.0) * 5.0);
    if (detailed) c += float3(1.0, 0.86, 0.6) * smoothstep(0.99930, 0.99965, s) * 22.0;
    if (d.y > 0.012) {
        float2 p = d.xz * (1.0 / (d.y + 0.05)) * 1.7 + float2(eye.w * 0.012, 0.0);
        float thick = clouds(p);
        float cover = smoothstep(0.50, 0.80, thick) * smoothstep(0.012, 0.12, d.y);
        float edge = saturate((thick - clouds(p + normalize(sun.xz) * 0.16)) * 3.2 + 0.45);
        float3 lit = lerp(float3(0.30, 0.26, 0.42), float3(1.55, 0.72, 0.46), edge) * (0.55 + 0.75 * toward);
        c = lerp(c, lit, cover * 0.85);
    }
    return c;
}

float3 air(float3 color, float3 o, float3 d, float t) {
    float s = saturate(dot(d, sun.xyz));
    float amount = 1.0 - exp(-pow(t * 0.00025, 1.45));
    float3 tint = lerp(float3(0.42, 0.39, 0.60), float3(1.25, 0.64, 0.36), pow(s, 5.0));
    color = lerp(color, tint, amount);
    // mist that lies on the water
    float k = 0.030;
    float rise = abs(d.y) < 1e-4 ? 1e-4 : d.y;
    float mist = 0.00068 * exp(-max(o.y, 0.0) * k) * (1.0 - exp(-t * rise * k)) / (rise * k);
    return lerp(color, lerp(float3(0.62, 0.52, 0.66), float3(1.45, 0.82, 0.50), pow(s, 4.0)), 1.0 - exp(-max(mist, 0.0)));
}

float3 land(float3 p, float3 d, float t, bool full) {
    float e = max(0.0016 * t, 0.12);
    int fine = full ? 11 : 6;
    float h = ground(p.xz, fine);
    float3 n = normalize(float3(h - ground(p.xz + float2(e, 0), fine), e, h - ground(p.xz + float2(0, e), fine)));
    float detail = bumps(p.xz * 0.21).x * 0.5 + bumps(p.xz * 0.93).x * 0.3 + bumps(p.xz * 3.7).x * 0.2;
    // layers of rock
    float layer = bumps(float2(p.y * 0.075 + bumps(p.xz * 0.012).x * 5.0, 3.0)).x;
    float3 rock = lerp(float3(0.125, 0.105, 0.100), float3(0.27, 0.225, 0.20), layer) * (0.55 + 0.9 * detail);
    float3 wood = lerp(float3(0.018, 0.035, 0.016), float3(0.065, 0.075, 0.025), detail);
    float3 meadow = lerp(float3(0.085, 0.085, 0.030), float3(0.13, 0.115, 0.045), detail);
    float up_ = n.y;
    float3 paint = rock;
    float green = smoothstep(0.58, 0.80, up_ + detail * 0.14) * smoothstep(215.0, 120.0, p.y + detail * 60.0);
    paint = lerp(paint, meadow, green);
    float trees = smoothstep(0.50, 0.66, bumps(p.xz * 0.018).x + detail * 0.22) * smoothstep(0.55, 0.72, up_) * smoothstep(150.0, 85.0, p.y) * smoothstep(3.0, 9.0, p.y);
    paint = lerp(paint, wood, trees);
    float shore = smoothstep(5.5, 1.0, p.y + detail * 2.0);
    paint = lerp(paint, float3(0.22, 0.185, 0.145) * (0.6 + 0.6 * detail), shore);
    float snow = smoothstep(0.52, 0.72, up_ + (detail - 0.5) * 0.35) * smoothstep(165.0, 265.0, p.y + detail * 90.0);
    paint = lerp(paint, float3(0.80, 0.83, 0.90), snow);

    float facing = saturate(dot(n, sun.xyz));
    float open = full ? sun_reaches(p + n * 1.5, 34) : 0.85;
    float hollow = saturate(0.45 + 0.55 * up_) * lerp(0.7, 1.0, saturate((h - ground(p.xz, 3)) * 0.02 + 0.6));
    float3 light = LAST_LIGHT * 4.6 * facing * open;
    light += float3(0.24, 0.29, 0.52) * 1.15 * hollow;
    light += LAST_LIGHT * 0.30 * saturate(0.4 - 0.6 * dot(n, normalize(float3(sun.x, 0, sun.z)))) * hollow;
    float3 color = paint * light;
    // snow glitters where the light grazes it
    float3 r = reflect(d, n);
    color += snow * LAST_LIGHT * pow(saturate(dot(r, sun.xyz)), 12.0) * open * 0.35;
    return color;
}

float4 ps_mountains(Full i) : SV_Target {
    float3 o = eye.xyz, d = ray_of(i.uv);
    float at_water = d.y < 0.0 ? (SEA - o.y) / d.y : 1e6;
    float t = walk(o, d, 2.0, min(at_water, 9000.0), 150, 8, 0.0011);
    float3 color;
    if (t > 0.0) {
        float3 p = o + d * t;
        color = air(land(p, d, t, true), o, d, t);
    } else if (at_water < 9000.0) {
        t = at_water;
        float3 p = o + d * t;
        // ripples, flatter in the distance
        float2 q = p.xz;
        float flat_ = exp(-t * 0.0022);
        float2 w = bumps(q * 0.22 + float2(eye.w * 0.55, eye.w * 0.35)).yz * 0.5 + bumps(q * 0.61 - float2(eye.w * 0.7, 0.2)).yz * 0.3 + bumps(q * 1.9 + eye.w * float2(0.3, -0.9)).yz * 0.16;
        float calm = smoothstep(0.35, 0.7, bumps(q * 0.006 + 3.0).x);
        float3 n = normalize(float3(w.x * 0.055 * (0.12 + 0.88 * flat_) * lerp(0.35, 1.0, calm), 1.0, w.y * 0.055 * (0.12 + 0.88 * flat_) * lerp(0.35, 1.0, calm)));
        float3 r = reflect(d, n);
        r.y = abs(r.y) + 0.002;
        r = normalize(r);
        float3 seen;
        float far = walk(p, r, 6.0, 7000.0, 70, 6, 0.0025);
        if (far > 0.0) seen = air(land(p + r * far, r, far, false), p, r, far);
        else seen = sky(r, false);
        float edge = 0.02 + 0.98 * pow(1.0 - saturate(-dot(d, n)), 5.0);
        float deep = saturate((SEA - ground(p.xz, 6)) * 0.055);
        float3 water = lerp(float3(0.10, 0.12, 0.085), float3(0.008, 0.030, 0.045), deep);
        color = lerp(water, seen, saturate(edge * 1.05 + 0.06));
        color += LAST_LIGHT * pow(saturate(dot(r, sun.xyz)), 420.0) * 16.0 * step(far, 0.0);
        color = air(color, o, d, t);
    } else {
        color = sky(d, true);
        color = air(color, o, d, 900.0 * exp(-max(d.y, 0.0) * 14.0));
    }
    return float4(min(color, 16.0), 1);
}
