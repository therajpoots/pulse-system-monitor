// A city at dusk: houses with rooms behind their windows, traffic on the road and in the air,
// screens, street lamps, a wet street that reflects all of it, shadows of the low sun.
Texture2D<float4> mirror_tex : register(t0);
Texture2D<float> shadow_tex : register(t1);

static const float PITCH = 40.0;  // from one street to the next
static const int ACROSS = 24;     // blocks side by side
static const int ALONG = 36;      // blocks one behind the other
static const float3 SUNLIGHT = float3(1.0, 0.50, 0.24) * 2.6;
static const float LANES[6] = { -9.2, -5.6, -2.0, 2.0, 5.6, 9.2 };

// ---- sky ------------------------------------------------------------------------------------
float3 sky(float3 d, bool detailed) {
    float h = saturate(d.y);
    float toward = saturate(dot(normalize(float3(d.x, 0.0, d.z)), normalize(float3(sun.x, 0.0, sun.z))) * 0.5 + 0.5);
    float3 zenith = float3(0.018, 0.030, 0.085);
    float3 middle = lerp(float3(0.07, 0.07, 0.17), float3(0.22, 0.12, 0.20), toward);
    float3 low = lerp(float3(0.16, 0.12, 0.24), float3(1.10, 0.42, 0.20), toward * toward);
    float3 c = lerp(lerp(low, middle, saturate(h * 5.5)), zenith, pow(h, 0.6));
    float s = saturate(dot(d, sun.xyz));
    c += float3(1.0, 0.42, 0.16) * (pow(s, 10.0) * 0.45 + pow(s, 120.0) * (detailed ? 1.6 : 0.2));
    if (detailed && d.y > 0.015) {
        c += float3(1.0, 0.75, 0.45) * smoothstep(0.99955, 0.99985, s) * 9.0;
        float2 p = d.xz / (d.y + 0.09);
        float cloud = fbm2(p * float2(1.1, 2.4) + float2(eye.w * 0.01, 0.0), 5);
        cloud = smoothstep(0.42, 0.78, cloud) * smoothstep(0.0, 0.16, d.y) * saturate(1.3 - h * 1.4);
        float3 lit = lerp(float3(0.10, 0.08, 0.17), float3(1.15, 0.45, 0.30), toward * exp(-h * 2.2));
        c = lerp(c, lit, cloud * 0.75);
        float2 cell = d.xz / (1.0 + d.y) * 260.0;
        float star = rnd2(cell);
        float2 off = frac(cell) - 0.5;
        c += step(0.9955, star) * exp(-dot(off, off) * 22.0) * h * (1.0 - cloud) * 0.9 * (0.6 + 0.4 * sin(eye.w * 3.0 + star * 900.0));
    }
    return c;
}

float3 haze(float3 color, float3 at) {
    float3 to = at - eye.xyz;
    float d = length(to);
    float3 dir = to / max(d, 0.001);
    float low = exp(-max(at.y, 0.0) * 0.016);
    float amount = 1.0 - exp(-d * (0.00055 + 0.0014 * low));
    float3 air = sky(normalize(float3(dir.x, 0.05 + max(dir.y, 0.0), dir.z)), false) * 0.72 + float3(0.10, 0.045, 0.085) * low;
    // a single glaring point would grow into a white disc when the light spills over
    return min(lerp(color, air, amount), 9.0);
}

float sunlight(float3 at, float3 n) {
    float facing = saturate(dot(n, sun.xyz));
    if (facing <= 0.0) return 0.0;
    float4 p = mul(float4(at + n * 0.35, 1.0), sun_proj);
    float2 uv = p.xy * float2(0.5, -0.5) + 0.5;
    if (any(uv < 0.0) || any(uv > 1.0)) return facing;
    float sum = 0.0;
    [unroll] for (int y = -1; y <= 1; y++)
        [unroll] for (int x = -1; x <= 1; x++)
            sum += shadow_tex.SampleCmpLevelZero(shadow_test, uv + float2(x, y) / 2048.0, p.z - 0.0012);
    return facing * sum / 9.0;
}

// ---- houses ---------------------------------------------------------------------------------
struct Wall {
    float4 pos : SV_Position;
    float3 at : TEXCOORD0;
    nointerpolation float3 n : TEXCOORD1;
    nointerpolation float4 look : TEXCOORD2;  // style, colour, height of the top, glowing edge
    nointerpolation uint id : TEXCOORD3;
    float clip : SV_ClipDistance0;
};

float4 project(float3 at) {
    float4x4 m = how.x > 1.5 ? sun_proj : how.x > 0.5 ? under_proj : view_proj;
    return mul(float4(at, 1.0), m);
}

// a house is an upright shape with eight sides; four of them are the cut-off corners
Wall vs_city(uint v : SV_VertexID, uint i : SV_InstanceID) {
    uint tier = i % 3, lot = (i / 3) % 4, block = i / 12;
    int bx = (int)(block % (uint)ACROSS) - ACROSS / 2;
    int bz = (int)(block / (uint)ACROSS) - 3 + (int)floor(eye.z / PITCH);
    float side = bx < 0 ? -1.0 : 1.0;
    float k = bx < 0 ? -1.0 - bx : bx;
    uint id = key(bx * 4 + (int)lot, bz);
    float r1 = rnd(id), r2 = rnd(id + 1u), r3 = rnd(id + 2u), r4 = rnd(id + 3u), r5 = rnd(id + 4u);
    float2 middle = float2(side * (30.0 + k * PITCH), (bz + 0.5) * PITCH) + float2((lot & 1u) ? 7.5 : -7.5, (lot & 2u) ? 7.5 : -7.5);
    float height = 17.0 + r1 * 34.0 + pow(r2, 4.0) * 150.0 * exp(-k * 0.10);
    if (k < 1.0) height += 10.0 + 22.0 * r4;
    float foot = 7.2 * lerp(0.84, 1.0, r3);
    bool tall = height > 58.0;
    float low = 0.0, top = height, half_w = foot, cut = r5 < 0.22 ? foot * 0.585 : r5 < 0.5 ? 1.7 : 0.32;
    float2 shift = 0.0;
    if (tall) {
        if (tier == 0) { top = height * 0.56; }
        if (tier == 1) { low = height * 0.56; top = height * 0.86; half_w *= 0.80; cut *= 0.80; }
        if (tier == 2) { low = height * 0.86; half_w *= 0.52; cut *= 0.52; }
    } else if (tier == 1) {
        low = height; top = height + 2.6 + 1.5 * r4; half_w = 2.2 + 1.6 * r4; cut = 0.1; shift = (float2(r2, r4) - 0.5) * foot;
    } else if (tier == 2) {
        low = height; top = height + 5.0 + 7.0 * r2; half_w = 0.09; cut = 0.03; shift = (float2(r4, r3) - 0.5) * foot * 1.3;
    }
    // corners of the outline
    float a = half_w, b = half_w - cut;
    float2 ring[8] = { float2(a, -b), float2(a, b), float2(b, a), float2(-b, a), float2(-a, b), float2(-a, -b), float2(-b, -a), float2(b, -a) };
    float3 p, n;
    if (v < 48u) {
        uint s = v / 6u, c = v % 6u;
        float2 from = ring[s], to = ring[(s + 1u) % 8u];
        bool second = c == 1u || c == 2u || c == 4u, high = c == 2u || c == 4u || c == 5u;
        float2 q = second ? to : from;
        p = float3(q.x, high ? top : low, q.y);
        float2 d = to - from;
        n = normalize(float3(d.y, 0.0, -d.x));
    } else {
        uint s = (v - 48u) / 3u, c = v % 3u;
        float2 q = c == 0u ? 0.0 : ring[(s + c - 1u) % 8u];
        p = float3(q.x, top, q.y);
        n = float3(0, 1, 0);
    }
    p.xz += middle + shift;
    Wall o;
    o.at = p;
    o.n = n;
    o.id = id + (tall ? 0u : tier);
    bool glows = tall && r5 >= 0.5 && rnd(id + 9u) < 0.55;
    o.look = float4(tall || tier == 0u ? rnd(id + 5u) : 2.0, rnd(id + 6u), top, glows ? 1.0 : 0.0);
    o.pos = project(p);
    o.clip = how.x > 0.5 && how.x < 1.5 ? p.y : 1.0;
    return o;
}

float3 neon(float r) {
    if (r < 0.26) return float3(0.05, 0.75, 1.00);
    if (r < 0.52) return float3(1.00, 0.12, 0.45);
    if (r < 0.70) return float3(0.55, 0.20, 1.00);
    if (r < 0.86) return float3(0.10, 1.00, 0.45);
    return float3(1.00, 0.45, 0.08);
}

// how much of a line from a to b (in cells) lies in a pixel that is w wide
float cover(float x, float a, float b, float w) {
    return saturate((x - a) / w + 0.5) - saturate((x - b) / w + 0.5);
}

float3 room(float2 p, float3 view, float3 n, float3 along, float2 cell, uint id) {
    // the ray goes on into a box behind the window
    float depth = 4.0 + 3.0 * rnd(id + 11u);
    float3 d = float3(dot(view, along) / cell.x, view.y / cell.y, max(-dot(view, n), 0.03) / depth);
    float3 inv = 1.0 / (abs(d) < 1e-4 ? 1e-4 : d);
    float3 o = float3(p, 0.0);
    float3 t3 = max(-o * inv, (1.0 - o) * inv);
    float t = min(t3.x, min(t3.y, t3.z));
    float3 hit = o + d * t;
    float r = rnd(id + 12u);
    float3 paint = lerp(float3(0.55, 0.45, 0.36), float3(0.42, 0.48, 0.55), r);
    float light = (0.35 + 0.65 * hit.y) * (1.0 - 0.45 * hit.z);
    if (t3.y <= min(t3.x, t3.z)) {
        if (d.y > 0.0) { // ceiling with lamps
            float2 lamp = abs(frac(hit.xz * float2(1.0, 2.0)) - 0.5);
            return paint * light * 0.9 + (lamp.x < 0.32 && lamp.y < 0.14 ? 2.6 : 0.0);
        }
        paint *= 0.45;
    } else if (t3.z < t3.x) { // back wall: a door, a picture, shelves
        float2 q = hit.xy;
        if (r < 0.4 && q.y < 0.62 && abs(q.x - 0.35) < 0.14) paint *= 0.45;
        if (r > 0.6 && abs(q.x - 0.6) < 0.2 && abs(q.y - 0.55) < 0.12) paint = lerp(paint, neon(rnd(id + 13u)), 0.55);
        if (r > 0.4 && r < 0.6 && frac(q.y * 6.0) < 0.2) paint *= 0.6;
    }
    // somebody's desk
    if (hit.z > 0.25 && hit.z < 0.7 && hit.y < 0.28) paint *= 0.5;
    return paint * light;
}

float4 ps_city(Wall i) : SV_Target {
    if (how.x > 1.5) return 0;
    float3 to = i.at - eye.xyz;
    if (how.x > 0.5) to.y = i.at.y + eye.y; // seen in the street
    float dist = length(to);
    float3 view = to / dist;
    float seed = i.look.y;
    float3 color;
    float lit_by_sun = sunlight(i.at, i.n);
    float street_glow = exp(-i.at.y * 0.085);
    float3 around = lerp(float3(0.050, 0.044, 0.075), float3(0.045, 0.060, 0.125), i.n.y * 0.5 + 0.5) * lerp(0.55, 1.0, saturate(i.at.y / 45.0)) + float3(0.30, 0.135, 0.085) * street_glow;
    if (i.look.x > 1.5 || i.n.y > 0.5) {
        // roofs, the little houses on them and masts
        float3 paint = float3(0.10, 0.10, 0.12) * (0.7 + 0.6 * noise2(i.at.xz * 1.7));
        color = paint * (SUNLIGHT * lit_by_sun + around * 1.6);
        if (i.look.x > 1.5 && i.look.z - i.at.y < 0.35 && frac(eye.w * 0.7 + seed) < 0.5) color += float3(4.5, 0.25, 0.1) * (i.n.y < 0.5 ? 1.0 : 0.4);
        return float4(haze(color, i.at), 1);
    }
    float3 along = normalize(float3(-i.n.z, 0.0, i.n.x));
    bool corner = min(abs(i.n.x), abs(i.n.z)) > 0.3;
    float2 wall = float2(dot(i.at, along) + 400.0, i.at.y);
    if (i.look.w > 0.5 && corner) {
        // a tube of light along the edge; a pulse runs up
        float wave = 0.55 + 0.9 * pow(saturate(sin(i.at.y * 0.09 - eye.w * 2.4 + seed * 40.0)), 8.0);
        return float4(haze(neon(seed) * 3.4 * wave, i.at), 1);
    }
    // ---- windows ----
    float2 cell;
    float4 frame; // left, right, bottom, top of the glass in a cell
    float share;
    float3 paint;
    float style = i.look.x;
    if (style < 0.36) {
        cell = float2(1.6, 3.7); frame = float4(0.04, 0.96, 0.12, 0.97); share = 0.34;
        paint = float3(0.055, 0.065, 0.085);
    } else if (style < 0.74) {
        cell = float2(2.5, 3.5); frame = float4(0.20, 0.80, 0.26, 0.82); share = 0.42;
        paint = lerp(float3(0.34, 0.27, 0.23), float3(0.22, 0.22, 0.26), step(0.5, seed)) * (0.7 + 0.5 * seed);
        if (seed > 0.72) paint = float3(0.30, 0.13, 0.095);
    } else {
        cell = float2(4.6, 3.6); frame = float4(0.015, 0.985, 0.30, 0.80); share = 0.38;
        paint = float3(0.17, 0.17, 0.20);
    }
    float2 q = wall / cell;
    float2 fine = max(fwidth(q), 0.004);
    float2 inside = q - floor(q);
    uint pane = key((int)floor(q.x), (int)floor(q.y)) ^ i.id;
    float far = saturate((max(fine.x, fine.y) - 0.28) * 2.4);
    float glass = cover(inside.x, frame.x, frame.y, fine.x) * cover(inside.y, frame.z, frame.w, fine.y);
    float mean_glass = (frame.y - frame.x) * (frame.w - frame.z);
    glass = lerp(glass, mean_glass, far);
    // a floor is mostly bright or mostly dark
    float floor_share = share * lerp(0.35, 1.75, rnd(key((int)floor(q.y), (int)i.id)));
    float on = step(1.0 - floor_share, rnd(pane));
    float warm = rnd(pane + 1u);
    float3 lamp = warm < 0.62 ? float3(1.0, 0.66, 0.34) : warm < 0.90 ? float3(1.0, 0.88, 0.72) : float3(0.62, 0.84, 1.0);
    if (warm > 0.975) lamp = neon(rnd(pane + 2u));
    float power = 0.22 + 1.25 * pow(rnd(pane + 3u), 1.6);
    float3 bright = lamp * power;
    [branch] if (on > 0.5 && dist < 190.0 && far < 0.9) {
        float3 seen = room(inside, view, i.n, along, cell, pane) * lamp * (0.45 + power) * 1.9;
        float blind = rnd(pane + 4u) < 0.22 ? smoothstep(0.0, 0.05, inside.y - rnd(pane + 5u)) : 0.0;
        seen = lerp(seen, lamp * power * 0.55, blind);
        bright = lerp(seen, bright, saturate((dist - 120.0) / 70.0));
    }
    float3 mean_bright = float3(1.0, 0.73, 0.46) * 0.78 * floor_share;
    float3 inner = lerp(bright * on, mean_bright, far);
    float3 mirrored = reflect(view, i.n);
    mirrored.y = abs(mirrored.y);
    float edge = pow(1.0 - saturate(-dot(view, i.n)), 5.0);
    float3 sky_in_glass = sky(mirrored, false) * lerp(0.10, 0.95, edge) * lerp(0.45, 1.0, saturate(i.at.y / 50.0));
    float glint = pow(saturate(dot(mirrored, sun.xyz)), 160.0) * lit_by_sun * 3.0;
    float3 pane_color = float3(0.012, 0.016, 0.024) + inner * (1.0 - edge * 0.8) + sky_in_glass + SUNLIGHT * glint;
    // ---- wall ----
    float grain = 0.82 + 0.36 * noise2(wall * 2.3) * noise2(wall * 0.31);
    float joint = lerp(cover(inside.y, 0.02, 0.985, fine.y), 0.96, far);
    float3 stone = paint * grain * lerp(0.6, 1.0, joint) * (SUNLIGHT * lit_by_sun + around * 1.5);
    stone += paint * sky(float3(mirrored.x, abs(mirrored.y), mirrored.z), false) * edge * 0.5;
    color = lerp(stone, pane_color, glass);
    // shops at the street
    if (i.at.y < 4.2 && i.at.y > 0.35) {
        uint shop = key((int)floor(wall.x / 6.0), 5) ^ i.id;
        float2 s = float2(frac(wall.x / 6.0), i.at.y / 4.2);
        float open = step(0.25, rnd(shop));
        float window_ = step(0.05, s.x) * step(s.x, 0.95) * step(0.12, s.y) * step(s.y, 0.74);
        float sign_ = step(0.05, s.x) * step(s.x, 0.95) * step(0.80, s.y) * step(s.y, 0.95);
        float shelves = 0.65 + 0.35 * step(0.4, frac(s.x * 9.0)) * step(0.3, frac(s.y * 7.0));
        color = lerp(color, float3(1.0, 0.78, 0.5) * 1.35 * open * shelves + 0.01, window_);
        color = lerp(color, neon(rnd(shop + 1u)) * 2.4 * open, sign_);
    }
    // a ring of light around the top of some towers
    if (i.look.w > 0.5 && i.look.z - i.at.y < 0.5) color += neon(seed) * 2.6;
    return float4(haze(color, i.at), 1);
}

// ---- lamps, screens, signs and traffic ------------------------------------------------------
static const float3 BOX[36] = {
    float3(-1,-1,-1), float3(-1, 1,-1), float3( 1, 1,-1), float3(-1,-1,-1), float3( 1, 1,-1), float3( 1,-1,-1),
    float3(-1,-1, 1), float3( 1, 1, 1), float3(-1, 1, 1), float3(-1,-1, 1), float3( 1,-1, 1), float3( 1, 1, 1),
    float3(-1,-1,-1), float3(-1,-1, 1), float3(-1, 1, 1), float3(-1,-1,-1), float3(-1, 1, 1), float3(-1, 1,-1),
    float3( 1,-1,-1), float3( 1, 1, 1), float3( 1,-1, 1), float3( 1,-1,-1), float3( 1, 1,-1), float3( 1, 1, 1),
    float3(-1, 1,-1), float3(-1, 1, 1), float3( 1, 1, 1), float3(-1, 1,-1), float3( 1, 1, 1), float3( 1, 1,-1),
    float3(-1,-1,-1), float3( 1,-1, 1), float3(-1,-1, 1), float3(-1,-1,-1), float3( 1,-1,-1), float3( 1,-1, 1)
};
static const float3 BOX_N[6] = { float3(0,0,-1), float3(0,0,1), float3(-1,0,0), float3(1,0,0), float3(0,1,0), float3(0,-1,0) };

static const uint LAMPS = 96;   // of three pieces each
static const uint SCREENS = 144;
static const uint SIGNS = 144;
static const uint CARS = 240;   // of three pieces each
static const uint FLYERS = 260;

struct Thing {
    float4 pos : SV_Position;
    float3 at : TEXCOORD0;
    float3 in_box : TEXCOORD1;                 // -1 to 1 on each axis
    nointerpolation float3 n : TEXCOORD2;
    nointerpolation float3 half_size : TEXCOORD3;
    nointerpolation uint2 what : TEXCOORD4;    // kind, random number
    float clip : SV_ClipDistance0;
};

float lane_speed(uint lane) { return lane < 3u ? -(9.0 + 2.2 * (float)(lane % 3u)) : 13.5 - 2.2 * (float)(lane % 3u); }
static const float GAP = 21.0; // between two cars of a lane

// middle of car number n of a lane, and whether there is one
float2 car_at(uint lane, int n) {
    uint id = key(n, 900 + (int)lane);
    float z = (n + 0.5 + (rnd(id) - 0.5) * 0.55) * GAP + lane_speed(lane) * eye.w;
    return float2(z, rnd(id + 1u) < 0.72 ? 1.0 : 0.0);
}

Thing vs_things(uint v : SV_VertexID, uint i : SV_InstanceID) {
    float3 c = BOX[v];
    float3 n = BOX_N[v / 6u];
    float3 middle = float3(0, -100, 0), half_size = 0.0;
    uint kind = 0u, id = 0u;
    int first = (int)floor(eye.z / PITCH) - 2;
    if (i < LAMPS * 3u) {
        uint lamp = i / 3u, piece = i % 3u;
        float s = (lamp & 1u) ? 1.0 : -1.0;
        float z = (floor(eye.z / 20.0) - 2.0 + (float)(lamp / 2u)) * 20.0 + 10.0;
        if (piece == 0u) { middle = float3(s * 13.4, 4.2, z); half_size = float3(0.07, 4.2, 0.07); kind = 1u; }
        if (piece == 1u) { middle = float3(s * 12.2, 8.35, z); half_size = float3(1.3, 0.05, 0.05); kind = 1u; }
        if (piece == 2u) { middle = float3(s * 11.0, 8.25, z); half_size = float3(0.55, 0.07, 0.17); kind = 2u; }
    } else if ((i -= LAMPS * 3u) < SCREENS) {
        int bz = first + (int)(i / 4u);
        uint lot = i % 4u;
        float s = (lot & 1u) ? 1.0 : -1.0;
        id = key((int)lot + 40, bz);
        if (rnd(id) < 0.34) {
            float tall = 5.0 + 5.0 * rnd(id + 1u);
            middle = float3(s * 14.75, 13.0 + 16.0 * rnd(id + 2u), (bz + 0.5) * PITCH + ((lot & 2u) ? 7.5 : -7.5));
            half_size = float3(0.16, tall, 3.4 + 2.4 * rnd(id + 3u));
            kind = 3u;
        }
    } else if ((i -= SCREENS) < SIGNS) {
        int bz = first + (int)(i / 4u);
        uint lot = i % 4u;
        float s = (lot & 1u) ? 1.0 : -1.0;
        id = key((int)lot + 80, bz);
        if (rnd(id) < 0.6) {
            float tall = 2.2 + 3.6 * rnd(id + 1u);
            middle = float3(s * 13.9, 6.5 + tall + 5.0 * rnd(id + 2u), (bz + 0.5) * PITCH + (rnd(id + 3u) - 0.5) * 26.0);
            half_size = float3(0.85, tall, 0.12);
            kind = 4u;
        }
    } else if ((i -= SIGNS) < CARS * 3u) {
        uint piece = i % 3u, car = i / 3u;
        uint lane = car % 6u;
        int number = (int)floor((eye.z - 30.0 - lane_speed(lane) * eye.w) / GAP) + (int)(car / 6u);
        float2 where = car_at(lane, number);
        id = key(number, 900 + (int)lane);
        if (where.y > 0.5) {
            float dir = lane < 3u ? -1.0 : 1.0;
            float van = rnd(id + 2u) < 0.18 ? 1.0 : 0.0;
            if (piece == 0u) { middle = float3(LANES[lane], 0.62, where.x); half_size = float3(0.93, 0.34, 2.25); }
            if (piece == 1u) { middle = float3(LANES[lane], van > 0.5 ? 1.55 : 1.20, where.x - 0.25 * dir); half_size = float3(0.82, van > 0.5 ? 0.62 : 0.30, van > 0.5 ? 1.95 : 1.18); }
            if (piece == 2u) { middle = float3(LANES[lane], 0.26, where.x); half_size = float3(0.86, 0.14, 1.75); }
            kind = 5u + piece;
            // the roof is shorter than the windows below it
            if (piece == 1u && c.y > 0.0) { c.z *= van > 0.5 ? 0.92 : 0.62; c.x *= 0.88; }
            if (piece == 0u && c.y > 0.0) { c.x *= 0.95; c.z *= 0.97; }
        }
    } else {
        i -= CARS * 3u;
        uint lane = i % 5u;
        id = key((int)i, 1700);
        float speed = (lane & 1u) ? 27.0 : -23.0;
        float z = frac((float)(i / 5u) / 52.0 + rnd(id) * 0.012 + speed * eye.w / 1300.0 - eye.z / 1300.0) * 1300.0 - 60.0 + eye.z;
        float x[5] = { -7.5, 8.5, -3.0, 6.0, 0.0 };
        float y[5] = { 31.0, 37.0, 47.0, 55.0, 66.0 };
        middle = float3(x[lane] + (rnd(id + 1u) - 0.5) * 1.6, y[lane] + (rnd(id + 2u) - 0.5) * 2.0, z);
        half_size = float3(0.95, 0.42, 2.1);
        if (c.y > 0.0) { c.z *= 0.55; c.x *= 0.75; }
        kind = (lane & 1u) ? 8u : 9u;
    }
    Thing o;
    o.at = middle + c * half_size;
    o.in_box = BOX[v];
    o.n = n;
    o.half_size = half_size;
    o.what = uint2(kind, id);
    o.pos = half_size.y > 0.0 ? project(o.at) : float4(0, 0, -1, 1);
    o.clip = how.x > 0.5 && how.x < 1.5 ? o.at.y : 1.0;
    return o;
}

// signs in a writing that does not exist
float writing(float2 p, uint id) {
    uint letter = key((int)floor(p.x), (int)floor(p.y)) ^ id;
    float2 q = frac(p) * float2(7.0, 8.0) - 1.0;
    if (any(q < 0.0) || q.x >= 5.0 || q.y >= 6.0) return 0.0;
    float2 dot_ = floor(q);
    float column = min(dot_.x, 4.0 - dot_.x) + (rnd(letter + 60u) < 0.3 ? dot_.x : 0.0);
    return step(0.42, rnd(letter + (uint)(column + dot_.y * 9.0)));
}

float3 screen(float2 p, float2 half_size, uint id) { // p: -1 to 1
    float t = eye.w;
    float kind = rnd(id + 20u);
    float3 a = neon(rnd(id + 21u)), b = neon(rnd(id + 22u));
    float3 c;
    if (kind < 0.30) {
        // a heartbeat
        float x = p.x * 1.5 + t * 0.9;
        float beat = frac(x) - 0.5;
        float line_ = 0.55 * exp(-pow(beat * 26.0, 2.0)) - 0.30 * exp(-pow((beat - 0.055) * 30.0, 2.0)) - 0.12 * exp(-pow((beat + 0.05) * 30.0, 2.0)) + 0.10 * exp(-pow((beat - 0.22) * 12.0, 2.0));
        float d = abs(p.y * 0.9 - line_);
        c = float3(0.46, 0.95, 0.10) * (exp(-d * 34.0) * 3.0 + exp(-d * 6.0) * 0.35) + float3(0.01, 0.03, 0.02);
        float2 grid = abs(frac(p * half_size * 0.8) - 0.5);
        c += float3(0.02, 0.09, 0.05) * step(0.46, max(grid.x, grid.y));
    } else if (kind < 0.55) {
        float wave = sin(p.x * 3.0 + t) + sin(p.y * 4.0 - t * 1.3) + sin((p.x + p.y) * 2.5 + t * 0.7);
        c = lerp(a, b, 0.5 + 0.5 * sin(wave * 1.4)) * (0.55 + 0.45 * sin(wave * 3.0));
        c += smoothstep(0.42, 0.38, length(p * half_size / half_size.x) ) * 1.1;
        c *= 1.0 - smoothstep(0.30, 0.26, length(p * half_size / half_size.x)) * 0.8;
    } else if (kind < 0.8) {
        float2 q = float2(p.x, -p.y) * half_size / 1.35 + 40.0;
        q.y += t * 0.35;
        c = a * writing(q, id) * 1.7 + b * 0.10;
    } else {
        float bar = floor((p.x * 0.5 + 0.5) * 9.0);
        float h = 0.25 + 0.6 * (0.5 + 0.5 * sin(t * (2.0 + rnd(id + (uint)bar) * 3.0) + bar * 1.7));
        float on = step(p.y * 0.5 + 0.5, h) * step(0.18, frac((p.x * 0.5 + 0.5) * 9.0)) * step(0.25, frac(p.y * 9.0));
        c = lerp(a, b, p.y * 0.5 + 0.5) * on * 1.6 + 0.02;
    }
    float rim = max(abs(p.x), abs(p.y));
    return c * step(rim, 0.965);
}

float3 paint_of(float r) {
    if (r < 0.24) return float3(0.025, 0.027, 0.032);
    if (r < 0.44) return float3(0.42, 0.44, 0.47);
    if (r < 0.60) return float3(0.70, 0.70, 0.68);
    if (r < 0.74) return float3(0.30, 0.015, 0.018);
    if (r < 0.88) return float3(0.02, 0.07, 0.24);
    return float3(0.65, 0.33, 0.02);
}

float4 ps_things(Thing i) : SV_Target {
    if (how.x > 1.5) return 0;
    float3 to = i.at - eye.xyz;
    if (how.x > 0.5) to.y = i.at.y + eye.y;
    float3 view = normalize(to);
    uint kind = i.what.x, id = i.what.y;
    float3 color = 0.0;
    float3 p = i.in_box;
    float lit = sunlight(i.at, i.n);
    float3 around = float3(0.16, 0.10, 0.13);
    float edge = pow(1.0 - saturate(-dot(view, i.n)), 4.0);
    float3 mirrored = reflect(view, i.n);
    float3 shine = sky(float3(mirrored.x, abs(mirrored.y), mirrored.z), false);
    if (kind == 1u) {
        color = float3(0.06, 0.06, 0.07) * (around * 3.0 + SUNLIGHT * lit);
    } else if (kind == 2u) {
        color = i.n.y < -0.5 ? float3(1.0, 0.70, 0.38) * 9.0 : float3(0.05, 0.045, 0.04) + shine * 0.1;
    } else if (kind == 3u) {
        bool front = abs(i.n.x) > 0.5;
        color = front ? screen(float2(p.z * (i.n.x > 0.0 ? -1.0 : 1.0), p.y), i.half_size.zy, id) * 1.35 : float3(0.02, 0.02, 0.025);
    } else if (kind == 4u) {
        float3 a = neon(rnd(id + 5u));
        if (abs(i.n.z) > 0.5) {
            float2 q = float2(p.x * (i.n.z > 0.0 ? 1.0 : -1.0) * 0.5 + 0.5, (p.y + 1.0) * i.half_size.y / 1.7);
            float letters = writing(q, id);
            float rim = step(0.90, max(abs(p.x), 1.0 - (1.0 - abs(p.y)) * i.half_size.y / 0.85));
            float flicker = rnd(id + 7u) < 0.12 ? step(0.25, rnd((uint)(eye.w * 14.0) + id)) : 1.0;
            color = a * (letters * 3.0 + rim * 2.2) * flicker + a * 0.05;
        } else color = a * 1.6;
    } else if (kind == 5u || kind == 7u) {
        float3 paint = kind == 7u ? float3(0.012, 0.012, 0.014) : paint_of(rnd(id + 5u));
        float sharp = pow(saturate(dot(mirrored, sun.xyz)), 60.0) * lit * 8.0;
        color = paint * (around * 2.2 + SUNLIGHT * lit) + shine * lerp(0.06, 0.8, edge) + SUNLIGHT * sharp;
        bool turned = abs(i.at.x - LANES[0]) < 1.5 || abs(i.at.x - LANES[1]) < 1.5 || abs(i.at.x - LANES[2]) < 1.5;
        float front = p.z * (turned ? -1.0 : 1.0);
        if (kind == 5u && abs(i.n.z) > 0.5) {
            float lamp = step(0.50, abs(p.x)) * step(abs(p.x), 0.94) * step(-0.25, p.y) * step(p.y, 0.55);
            if (front > 0.0) color = lerp(color, float3(1.0, 0.95, 0.85) * 12.0, lamp);
            else color = lerp(color, float3(1.0, 0.03, 0.02) * 5.0, saturate(lamp + step(abs(p.y - 0.42), 0.10) * step(abs(p.x), 0.9)));
        }
        // sides: wheels
        if (kind == 7u && abs(i.n.x) > 0.5) {
            float wheel = length(float2(abs(p.z) * 1.75 - 1.32, p.y * 0.14 - 0.03) * float2(1.0, 1.0));
            color = lerp(color, float3(0.10, 0.10, 0.11), smoothstep(0.20, 0.17, wheel));
        }
    } else if (kind == 6u) {
        color = float3(0.01, 0.012, 0.016) + shine * lerp(0.12, 0.9, edge);
        if (i.n.y > 0.5) color = paint_of(rnd(id + 5u)) * (around * 2.2 + SUNLIGHT * lit) + shine * 0.08;
    } else {
        float dir = kind == 8u ? 1.0 : -1.0;
        color = paint_of(rnd(id + 5u)) * (around * 1.6 + SUNLIGHT * lit) + shine * lerp(0.05, 0.7, edge);
        if (abs(i.n.z) > 0.5) {
            float lamp = step(0.35, abs(p.x)) * step(abs(p.y + 0.1), 0.42);
            color = lerp(color, i.n.z * dir > 0.0 ? float3(0.85, 0.95, 1.0) * 11.0 : float3(1.0, 0.08, 0.03) * 7.0, lamp);
        }
        if (i.n.y < -0.5) {
            // four engines and a line of light between them
            float2 q = float2(abs(p.x) - 0.62, abs(p.z) - 0.66) * float2(0.95, 2.1);
            float3 glow = lerp(float3(0.10, 0.62, 1.0), float3(1.0, 0.42, 0.16), step(0.6, rnd(id + 8u)));
            color = float3(0.02, 0.022, 0.028) + glow * (smoothstep(0.30, 0.22, length(q)) * 3.2 + step(abs(abs(p.x) - 0.62), 0.05) * 0.9);
        }
    }
    return float4(haze(color, i.at), 1);
}

// ---- the street -----------------------------------------------------------------------------
struct Ground { float4 pos : SV_Position; float3 at : TEXCOORD0; };
Ground vs_ground(uint v : SV_VertexID) {
    float2 c[6] = { float2(-1, 0), float2(-1, 1), float2(1, 1), float2(-1, 0), float2(1, 1), float2(1, 0) };
    Ground o;
    o.at = float3(c[v].x * 520.0, 0.0, eye.z - 60.0 + c[v].y * 1500.0);
    o.pos = mul(float4(o.at, 1.0), view_proj);
    return o;
}

float4 ps_ground(Ground i) : SV_Target {
    float2 p = i.at.xz;
    float3 to = i.at - eye.xyz;
    float dist = length(to);
    float3 view = to / dist;
    float2 fine = fwidth(p);
    float x = abs(p.x);
    float cross_ = abs(p.y - floor(p.y / PITCH + 0.5) * PITCH); // from the middle of the next side street
    bool avenue = x < 13.0;
    float in_block = abs(frac((x - 15.0) / PITCH) * PITCH - 15.0);
    bool side_street = cross_ < 4.4 || (x > 15.0 && in_block > 15.6);
    bool road = avenue || side_street;
    float grain = noise2(p * 9.0) * 0.5 + noise2(p * 31.0) * 0.5;
    float3 paint = road ? float3(0.030, 0.031, 0.036) * (0.65 + 0.7 * grain) : float3(0.105, 0.10, 0.105) * (0.75 + 0.4 * grain);
    if (!road) { // slabs
        float2 slab = abs(frac(p / 1.5) - 0.5);
        paint *= 1.0 - 0.5 * saturate(1.0 - fine.x) * smoothstep(0.485 - fine.x, 0.49, max(slab.x, slab.y));
    }
    float white = 0.0, yellow = 0.0;
    if (avenue && cross_ > 9.4) {
        float dashed = step(0.45, frac(p.y / 8.0));
        white += (cover(x, 3.74, 3.88, max(fine.x, 0.02)) + cover(x, 7.34, 7.48, max(fine.x, 0.02))) * dashed;
        white += cover(x, 11.0, 11.16, max(fine.x, 0.02));
        yellow += cover(x, 0.10, 0.24, max(fine.x, 0.02));
    }
    if (avenue && cross_ > 5.6 && cross_ < 8.8) white += step(0.5, frac(p.x / 1.3));
    float worn = 0.55 + 0.45 * noise2(p * 3.0);
    paint = lerp(paint, float3(0.55, 0.55, 0.53), saturate(white) * worn * 0.8);
    paint = lerp(paint, float3(0.55, 0.38, 0.05), saturate(yellow) * worn * 0.8);

    // light that falls on it
    float3 light = float3(0.050, 0.045, 0.075) + SUNLIGHT * sunlight(i.at, float3(0, 1, 0)) * 0.6;
    float lamp_z = (floor(p.y / 20.0) + 0.5) * 20.0;
    [unroll] for (int s = -1; s <= 1; s++) {
        float dz = p.y - (lamp_z + s * 20.0);
        [unroll] for (int e = -1; e <= 1; e += 2) {
            float dx = p.x - e * 11.0;
            float d2 = dx * dx + dz * dz + 66.0;
            light += float3(1.0, 0.62, 0.30) * 420.0 / (d2 * sqrt(d2));
        }
    }
    light += float3(0.35, 0.18, 0.13) * exp(-max(x - 13.0, 0.0) * 0.12) * smoothstep(8.0, 15.0, x); // shops
    if (avenue && x < 11.0) {
        uint lane = (uint)clamp(floor((p.x + 11.0) / 3.62), 0.0, 5.0);
        float dir = lane < 3u ? -1.0 : 1.0;
        int number = (int)floor((p.y - lane_speed(lane) * eye.w) / GAP);
        [unroll] for (int n = -1; n <= 1; n++) {
            float2 car = car_at(lane, number + n);
            float dz = (p.y - car.x) * dir, dx = p.x - LANES[lane];
            float beam = exp(-pow((dz - 7.5) / 4.6, 2.0)) * exp(-dx * dx * 0.55) * 1.5;
            float tail = exp(-pow((dz + 3.6) / 1.4, 2.0)) * exp(-dx * dx * 0.7) * 1.1;
            float under = 1.0 - 0.92 * smoothstep(1.25, 0.8, abs(dx)) * smoothstep(2.6, 1.9, abs(dz)) * car.y;
            light = (light + (float3(1.0, 0.92, 0.8) * beam + float3(1.0, 0.05, 0.03) * tail) * car.y) * under;
        }
    }
    float3 color = paint * light * 3.0;

    // what it reflects: clear in puddles, drawn out on wet asphalt
    float wet = smoothstep(0.34, 0.62, fbm2(p * 0.11 + 7.0, 4));
    wet = road ? lerp(0.35, 1.0, wet) : wet * 0.55;
    float rough = lerp(1.0, 0.10, smoothstep(0.55, 0.95, wet));
    float2 uv = i.pos.xy * size.zw;
    float2 ripple = (float2(noise2(p * 2.6 + eye.w * 0.6), noise2(p * 2.6 + 19.0 - eye.w * 0.5)) - 0.5);
    uv += ripple * float2(0.006, 0.010) * saturate(30.0 / dist) * 1.4;
    float3 mirrored = 0.0;
    float weight = 0.0;
    float reach = rough * 0.055;
    [unroll] for (int k = 0; k < 9; k++) {
        float o = (k - 3.0) / 6.0;
        float w = exp(-o * o * 2.2);
        float2 at = uv + float2((frac(k * 0.618) - 0.5) * reach * 0.12, o * reach);
        mirrored += mirror_tex.SampleLevel(smooth_clamp, saturate(at), 0).rgb * w;
        weight += w;
    }
    mirrored /= weight;
    float facing = saturate(-view.y);
    float strength = lerp(0.10, 1.0, pow(1.0 - facing, 4.0)) * wet;
    color = lerp(color, mirrored * 0.92, saturate(strength * (road ? 1.15 : 0.6)));
    return float4(haze(color, i.at), 1);
}

float4 ps_sky(Full i) : SV_Target {
    float3 d = ray_of(i.uv);
    if (how.x > 0.5) d.y = -d.y;
    if (how.x > 0.5) d.y = max(d.y, 0.0);
    return float4(sky(d, true), 1);
}
