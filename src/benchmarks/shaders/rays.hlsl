// A studio, by following light: every picture sends one more path per pixel through the room. It
// starts as noise and becomes clear while the paths add up. Mirrors, glass, gold, soft shadows and
// the colour that walls throw at each other come out by themselves.
Texture2D<float4> old_light : register(t0);  // mean light, mean of its square
Texture2D<float4> old_shape : register(t1);  // direction of the surface, distance
Texture2D<float4> old_paint : register(t2);

static uint seed_;
float next() {
    seed_ = seed_ * 747796405u + 2891336453u;
    uint w = ((seed_ >> ((seed_ >> 28u) + 4u)) ^ seed_) * 277803737u;
    return (((w >> 22u) ^ w) & 0xffffffu) / 16777216.0;
}

// kind of surface
static const int MATT = 0;      // chalk
static const int POLISHED = 1;  // matt under a thin clear coat
static const int METAL = 2;
static const int GLASS = 3;
static const int LIGHT = 4;

struct Surface { float3 color; float rough; int kind; };
struct Hit { float t; float3 n; int thing; };

static const int BALLS = 30;
static const float4 BALL[BALLS] = {
    float4(0.0, 1.05, 0.0, 1.05),
    float4(-3.0, 1.35, 2.5, 1.35), float4(3.0, 1.25, 2.7, 1.25),
    float4(2.12, 0.42, 0.0, 0.42), float4(1.72, 0.36, 1.25, 0.36), float4(0.66, 0.40, 2.02, 0.40), float4(-0.70, 0.36, 2.05, 0.36), float4(-1.75, 0.42, 1.24, 0.42),
    float4(-2.15, 0.38, -0.05, 0.38), float4(-1.70, 0.44, -1.28, 0.44), float4(-0.62, 0.36, -2.02, 0.36), float4(0.68, 0.42, -2.00, 0.42), float4(1.74, 0.38, -1.26, 0.38),
    float4(-0.95, 0.15, -2.95, 0.15), float4(0.10, 0.18, -3.05, 0.18), float4(1.35, 0.14, -2.75, 0.14), float4(2.55, 0.17, -1.75, 0.17), float4(3.05, 0.20, -0.55, 0.20),
    float4(-2.75, 0.19, -1.25, 0.19), float4(-3.25, 0.15, -0.20, 0.15), float4(-1.85, 0.13, -2.55, 0.13), float4(2.95, 0.14, 0.85, 0.14), float4(-3.00, 0.16, 0.75, 0.16),
    float4(0.95, 0.12, -3.35, 0.12), float4(-0.35, 0.11, -3.55, 0.11), float4(2.05, 0.12, -3.05, 0.12), float4(-2.55, 0.12, -2.35, 0.12), float4(3.65, 0.13, -1.45, 0.13),
    float4(1.05, 2.55, 3.1, 0.30), float4(-1.05, 2.75, 3.0, 0.24)
};

static const int BLOCKS = 6; // middle and half size
static const float3 BLOCK[BLOCKS * 2] = {
    float3(-5.2, 1.6, 4.1), float3(0.34, 1.6, 0.34),
    float3(5.2, 2.2, 4.1), float3(0.34, 2.2, 0.34),
    float3(0.0, 0.12, 3.35), float3(1.9, 0.12, 0.62),
    float3(1.05, 1.24, 3.1), float3(0.26, 1.0, 0.26),
    float3(-1.05, 1.36, 3.0), float3(0.26, 1.12, 0.26),
    float3(0.0, 0.02, 0.0), float3(1.32, 0.02, 1.32)
};

static const int LAMPS = 4;
struct Lamp { float3 middle, a, b, n, power; };
Lamp lamp(int i) {
    Lamp l;
    if (i == 0) { l.middle = float3(0, 5.94, -0.6); l.a = float3(2.0, 0, 0); l.b = float3(0, 0, 1.3); l.n = float3(0, -1, 0); l.power = float3(1.0, 0.92, 0.80) * 8.0; }
    else if (i == 1) { l.middle = float3(-5.94, 2.5, 0.4); l.a = float3(0, 2.1, 0); l.b = float3(0, 0, 0.30); l.n = float3(1, 0, 0); l.power = float3(0.08, 0.62, 1.0) * 17.0; }
    else if (i == 2) { l.middle = float3(5.94, 2.5, 0.4); l.a = float3(0, 2.1, 0); l.b = float3(0, 0, 0.30); l.n = float3(-1, 0, 0); l.power = float3(1.0, 0.27, 0.06) * 17.0; }
    else { l.middle = float3(0, 3.9, 5.94); l.a = float3(3.1, 0, 0); l.b = float3(0, 0.8, 0); l.n = float3(0, 0, -1); l.power = float3(0.40, 1.0, 0.08) * 0.85; }
    return l;
}

// the sign on the wall: a heartbeat
float3 heartbeat(float2 p) { // x -3.1 to 3.1, y -0.8 to 0.8
    static const float2 LINE[9] = { float2(-3.0, 0.0), float2(-1.15, 0.0), float2(-0.85, 0.18), float2(-0.55, 0.0), float2(-0.25, 0.72), float2(0.12, -0.72), float2(0.42, 0.26), float2(0.70, 0.0), float2(3.0, 0.0) };
    float d = 9.0;
    [unroll] for (int i = 0; i < 8; i++) {
        float2 a = p - LINE[i], b = LINE[i + 1] - LINE[i];
        d = min(d, length(a - b * saturate(dot(a, b) / dot(b, b))));
    }
    return float3(0.40, 1.0, 0.08) * (smoothstep(0.055, 0.035, d) * 16.0 + exp(-d * 7.0) * 0.45);
}

bool ball(float3 o, float3 d, float4 s, float least, inout float t, out bool inner) {
    float3 c = o - s.xyz;
    float b = dot(c, d), q = dot(c, c) - s.w * s.w;
    float e = b * b - q;
    inner = q < 0.0;
    if (e < 0.0) return false;
    e = sqrt(e);
    float near = -b - e;
    if (near < least) near = -b + e;
    if (near < least || near >= t) return false;
    t = near;
    return true;
}

bool block(float3 o, float3 inv, float3 middle, float3 half_size, float least, inout float t, out float3 n) {
    float3 a = (middle - half_size - o) * inv, b = (middle + half_size - o) * inv;
    float3 near = min(a, b), far = max(a, b);
    float from = max(near.x, max(near.y, near.z)), to = min(far.x, min(far.y, far.z));
    n = 0.0;
    if (from > to || from < least || from >= t) return false;
    n = -sign(inv) * step(near.yzx, near.xyz) * step(near.zxy, near.xyz);
    t = from;
    return true;
}

// the room itself: floor, ceiling, walls
bool room(float3 o, float3 d, inout float t, out float3 n) {
    float3 low = float3(-6, 0, -10), high = float3(6, 6, 6);
    float3 inv = 1.0 / (abs(d) < 1e-6 ? 1e-6 : d);
    float3 far = max((low - o) * inv, (high - o) * inv);
    float to = min(far.x, min(far.y, far.z));
    n = 0.0;
    if (to >= t) return false;
    n = far.x <= to ? float3(-sign(d.x), 0, 0) : far.y <= to ? float3(0, -sign(d.y), 0) : float3(0, 0, -sign(d.z));
    t = to;
    return true;
}

bool trace(float3 o, float3 d, out Hit hit) {
    hit.t = 1e4;
    hit.n = 0.0;
    hit.thing = -1;
    bool inner = false;
    int nearest = -1;
    for (int i = 0; i < BALLS; i++) {
        bool in_it;
        if (ball(o, d, BALL[i], 1e-3, hit.t, in_it)) nearest = i;
    }
    if (nearest >= 0) {
        hit.n = (o + d * hit.t - BALL[nearest].xyz) / BALL[nearest].w;
        hit.thing = nearest;
    }
    float3 inv = 1.0 / (abs(d) < 1e-6 ? 1e-6 : d), n;
    for (int j = 0; j < BLOCKS; j++)
        if (block(o, inv, BLOCK[j * 2], BLOCK[j * 2 + 1], 1e-3, hit.t, n)) { hit.n = n; hit.thing = 100 + j; }
    if (room(o, d, hit.t, n)) { hit.n = n; hit.thing = 200; }
    return hit.thing >= 0;
}

bool in_the_way(float3 o, float3 d, float reach) {
    float t = reach;
    bool in_it;
    for (int i = 0; i < BALLS; i++)
        if (ball(o, d, BALL[i], 1e-3, t, in_it)) return true;
    float3 inv = 1.0 / (abs(d) < 1e-6 ? 1e-6 : d), n;
    for (int j = 0; j < BLOCKS; j++)
        if (block(o, inv, BLOCK[j * 2], BLOCK[j * 2 + 1], 1e-3, t, n)) return true;
    return false;
}

float3 hue(float h) { return saturate(abs(frac(h + float3(0.0, 0.6667, 0.3333)) * 6.0 - 3.0) - 1.0); }

Surface surface(Hit hit, float3 p, out float3 shines) {
    Surface s;
    s.kind = MATT;
    s.rough = 1.0;
    s.color = 0.5;
    shines = 0.0;
    if (hit.thing < 100) {
        int i = hit.thing;
        if (i == 0) { s.kind = GLASS; s.color = float3(0.96, 0.99, 0.985); s.rough = 0.0; }
        else if (i == 1) { s.kind = METAL; s.color = float3(1.0, 0.74, 0.33); s.rough = 0.16; }
        else if (i == 2) { s.kind = METAL; s.color = float3(0.92, 0.93, 0.95); s.rough = 0.015; }
        else if (i <= 12) {
            float3 c = hue((i - 3) / 10.0);
            s.color = lerp(c, 1.0, 0.06) * 0.82;
            int k = (i - 3) % 4;
            s.kind = k == 1 ? METAL : k == 3 ? GLASS : POLISHED;
            s.rough = k == 1 ? 0.10 : k == 3 ? 0.0 : 0.03;
            if (k == 3) s.color = lerp(c, 1.0, 0.45);
        } else {
            float r = rnd((uint)i * 31u + 5u);
            s.kind = r < 0.35 ? METAL : r < 0.5 ? GLASS : POLISHED;
            s.color = r < 0.35 ? lerp(float3(0.95, 0.94, 0.92), float3(1.0, 0.62, 0.42), step(0.17, r)) : r < 0.5 ? float3(0.97, 0.98, 1.0) : lerp(hue(r * 7.3), 1.0, 0.18) * 0.8;
            s.rough = r < 0.35 ? 0.05 : 0.02;
        }
    } else if (hit.thing < 200) {
        int j = hit.thing - 100;
        s.kind = POLISHED;
        s.rough = 0.12;
        s.color = j == 2 ? float3(0.05, 0.052, 0.06) : j == 5 ? float3(0.80, 0.79, 0.76) : float3(0.62, 0.62, 0.63);
        if (j < 2) { s.kind = METAL; s.color = float3(0.62, 0.64, 0.68); s.rough = 0.22; }
    } else if (hit.n.y > 0.5) {
        // large dark slabs of polished stone
        float2 q = p.xz / 1.5;
        float2 joint = abs(frac(q) - 0.5);
        float grain = fbm2(p.xz * 2.2 + rnd2(q) * 40.0, 5);
        float vein = smoothstep(0.016, 0.0, abs(fbm2(p.xz * 0.8 + rnd2(q) * 90.0, 5) - 0.48));
        s.kind = POLISHED;
        s.rough = 0.045;
        s.color = lerp(float3(0.050, 0.054, 0.066), float3(0.095, 0.10, 0.12), grain) + vein * float3(0.13, 0.12, 0.10);
        if (max(joint.x, joint.y) > 0.4955) { s.color = 0.012; s.rough = 0.5; }
    } else {
        s.color = float3(0.36, 0.37, 0.41);
        if (hit.n.y < -0.5) s.color = 0.55;
        // upright laths on the back wall
        if (hit.n.z < -0.5) s.color = lerp(float3(0.30, 0.19, 0.12), float3(0.20, 0.12, 0.075), noise2(float2(floor(p.x / 0.22) * 7.0, p.y * 0.9))) * step(0.13, frac(p.x / 0.22));
        [unroll] for (int i = 0; i < LAMPS; i++) {
            Lamp l = lamp(i);
            float3 q = p - l.middle;
            if (abs(dot(q, l.n)) < 0.1 && abs(dot(q, l.a)) < dot(l.a, l.a) && abs(dot(q, l.b)) < dot(l.b, l.b)) {
                shines = i == 3 ? heartbeat(float2(q.x, q.y)) : l.power;
                if (i < 3) s.kind = LIGHT;
            }
        }
    }
    return s;
}

float3 half_sphere(float3 n) { // more often straight up than to the side
    float a = 2.0 * PI * next(), z = next() * 2.0 - 1.0;
    float r = sqrt(max(0.0, 1.0 - z * z));
    return normalize(n + float3(r * cos(a), r * sin(a), z) * 0.9995);
}
float3 in_ball() {
    float a = 2.0 * PI * next(), z = next() * 2.0 - 1.0, r = pow(next(), 0.3333);
    float s = sqrt(max(0.0, 1.0 - z * z));
    return float3(s * cos(a), s * sin(a), z) * r;
}

float fresnel(float c, float zero) { return zero + (1.0 - zero) * pow(saturate(1.0 - c), 5.0); }

struct Out {
    float4 light : SV_Target0;
    float4 shape : SV_Target1;
    float4 paint : SV_Target2;
};

Out ps_trace(Full i) {
    uint2 at = (uint2)i.pos.xy;
    float count = how.x; // paths so far
    seed_ = pcg(at.x + pcg(at.y + pcg((uint)ahead.w * 977u + 13u)));
    float2 uv = (i.pos.xy - 0.5 + float2(next(), next())) * size.zw;
    float2 q = (uv * 2.0 - 1.0) * float2(right.w, -1.0) * up.w;
    float3 d = ahead.xyz + right.xyz * q.x + up.xyz * q.y;
    // a lens: only what lies at its distance is sharp
    float3 sharp = eye.xyz + d * how.y;
    float a = 2.0 * PI * next(), r = sqrt(next()) * 0.045;
    float3 o = eye.xyz + right.xyz * (cos(a) * r) + up.xyz * (sin(a) * r);
    d = normalize(sharp - o);

    float3 sum = 0.0, through = 1.0, paint = 1.0, shape = 0.0;
    float far = 0.0;
    bool mirror_like = true, first = true;
    [loop] for (int bounce = 0; bounce < 7; bounce++) {
        Hit hit;
        if (!trace(o, d, hit)) break;
        float3 p = o + d * hit.t, shines;
        Surface s = surface(hit, p, shines);
        if (first) {
            if (bounce == 0) { far = hit.t; shape = hit.n; }
            if (s.kind == MATT || s.kind == POLISHED || s.kind == LIGHT) { paint = s.kind == LIGHT ? 1.0 : s.color; first = false; }
        }
        if (mirror_like) sum += through * shines;
        if (s.kind == LIGHT) break;
        bool inner = dot(d, hit.n) > 0.0;
        float3 n = inner ? -hit.n : hit.n;
        float facing = -dot(d, n);
        if (s.kind == GLASS) {
            float ratio = inner ? 1.5 : 1.0 / 1.5;
            float3 bent = refract(d, n, ratio);
            float cos_ = inner ? sqrt(max(0.0, 1.0 - ratio * ratio * (1.0 - facing * facing))) : facing;
            // which way the light goes at the first glass is dealt out evenly instead of by chance
            float luck = first && bounce == 0 ? frac(rnd(at.x * 7919u + at.y) + count * 0.6180340) : next();
            bool back = dot(bent, bent) < 0.5 || luck < fresnel(cos_, 0.04);
            if (back) { d = reflect(d, n); o = p + n * 2e-3; }
            else { d = normalize(bent); o = p - n * 2e-3; if (!inner) through *= s.color; }
            mirror_like = true;
            continue;
        }
        if (s.kind == METAL) {
            d = normalize(reflect(d, n) + in_ball() * s.rough);
            if (dot(d, n) <= 0.0) break;
            through *= s.color + (1.0 - s.color) * pow(saturate(1.0 - facing), 5.0);
            o = p + n * 2e-3;
            mirror_like = true;
            continue;
        }
        if (s.kind == POLISHED && next() < fresnel(facing, 0.045)) {
            d = normalize(reflect(d, n) + in_ball() * s.rough);
            if (dot(d, n) <= 0.0) break;
            o = p + n * 2e-3;
            mirror_like = true;
            continue;
        }
        // matt: ask one of the lamps directly, then go on in any direction
        through *= s.color;
        o = p + n * 2e-3;
        int which = min((int)(next() * LAMPS), LAMPS - 1);
        Lamp l = lamp(which);
        float3 spot = l.middle + l.a * (next() * 2.0 - 1.0) + l.b * (next() * 2.0 - 1.0);
        float3 to = spot - o;
        float d2 = dot(to, to), reach = sqrt(d2);
        to /= reach;
        float falls = dot(to, n), leaves = -dot(to, l.n);
        if (falls > 0.0 && leaves > 0.0 && !in_the_way(o, to, reach - 0.02)) {
            float area = 4.0 * length(l.a) * length(l.b);
            sum += min(through * l.power * (falls * leaves * area * LAMPS / (PI * d2)), 12.0);
        }
        d = half_sphere(n);
        mirror_like = false;
        if (bounce > 2) {
            float go_on = max(through.r, max(through.g, through.b));
            if (next() > go_on) break;
            through /= go_on;
        }
    }
    sum = min(sum, 14.0);
    if (any(isnan(sum))) sum = 0.0;
    float l = dot(sum, float3(0.299, 0.587, 0.114));
    Out o_;
    float part = 1.0 / (count + 1.0);
    int3 here = int3(at, 0);
    o_.light = lerp(old_light.Load(here), float4(sum, l * l), part);
    o_.shape = lerp(old_shape.Load(here), float4(shape, far), part);
    o_.paint = lerp(old_paint.Load(here), float4(paint, 1.0), part);
    return o_;
}

// ---- for the eye: what noise is left is averaged along surfaces, never across their edges ----
Texture2D<float4> blur_in : register(t3);
float4 ps_smooth(Full i) : SV_Target {
    int2 at = (int2)i.pos.xy;
    float4 here = blur_in.Load(int3(at, 0));
    float4 shape = old_shape.Load(int3(at, 0));
    float3 paint = old_paint.Load(int3(at, 0)).rgb;
    float l = dot(here.rgb, float3(0.299, 0.587, 0.114));
    // how sure the mean is
    float spread = 0.0, weights = 0.0;
    [unroll] for (int v = -1; v <= 1; v++)
        [unroll] for (int u = -1; u <= 1; u++) { float w = u == 0 && v == 0 ? 2.0 : 1.0; spread += blur_in.Load(int3(at + int2(u, v), 0)).a * w; weights += w; }
    float doubt = sqrt(max(spread / weights, 0.0));
    static const float K[3] = { 0.375, 0.25, 0.0625 };
    float4 sum = 0.0;
    float total = 0.0;
    int gap = (int)how.z;
    [unroll] for (int y = -2; y <= 2; y++)
        [unroll] for (int x = -2; x <= 2; x++) {
            int2 q = clamp(at + int2(x, y) * gap, int2(0, 0), int2(size.xy) - 1);
            float4 c = blur_in.Load(int3(q, 0));
            float4 s = old_shape.Load(int3(q, 0));
            float3 a = old_paint.Load(int3(q, 0)).rgb;
            float w = K[abs(x)] * K[abs(y)];
            w *= pow(saturate(dot(s.xyz, shape.xyz) / max(length(s.xyz) * length(shape.xyz), 0.01)), 48.0);
            w *= exp(-abs(s.w - shape.w) / (0.03 * shape.w + 0.02 * gap));
            w *= exp(-dot(abs(a - paint), 1.0) * 14.0);
            // with few paths the doubt itself is doubtful: smooth more then
            w *= exp(-abs(dot(c.rgb, float3(0.299, 0.587, 0.114)) - l) / ((3.2 + 14.0 / how.x) * doubt + 0.002 + 0.10 / how.x));
            sum += float4(c.rgb * w, c.a * w * w);
            total += w;
        }
    return float4(sum.rgb / max(total, 1e-5), sum.a / max(total * total, 1e-9));
}

// mean light with the doubt about it instead of the square
float4 ps_doubt(Full i) : SV_Target {
    float4 c = old_light.Load(int3(i.pos.xy, 0));
    float l = dot(c.rgb, float3(0.299, 0.587, 0.114));
    return float4(c.rgb, max(c.a - l * l, 0.0) / max(how.x, 1.0) + (how.x < 4.0 ? 0.02 : 0.0));
}
