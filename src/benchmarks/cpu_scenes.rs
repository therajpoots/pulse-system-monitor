//! The two scenes the processor draws all by itself, without the graphics card: a flower of mirrors
//! by ray tracing and an island by the way of 3D games (triangles, depth, shadows). Both are made of
//! nothing but mathematics.

use std::ops::{Add, Mul, Neg, Sub};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::Reporter;

/// Size of the finished pictures of the island, and of the flower, which takes much longer.
const WIDTH: usize = 960;
const HEIGHT: usize = 540;
const FLOWER: (usize, usize) = (800, 450);

/// How a scene did: units of work and pictures per second, and the last picture with its size.
pub struct Played {
    pub rate: f64,
    pub fps: f64,
    pub last: Option<(usize, usize, Vec<u8>)>,
}

/// Threads that stay for the whole test: starting new ones for every picture would be measured too.
struct Crew {
    desk: Arc<Desk>,
    threads: Vec<JoinHandle<()>>,
}

#[derive(Default)]
struct Desk {
    orders: Mutex<Orders>,
    begin: Condvar,
    through: Condvar,
}

#[derive(Default)]
struct Orders {
    round: u64,
    job: Option<Job>,
    at_work: usize,
    over: bool,
}

#[derive(Clone, Copy)]
struct Job(*const (dyn Fn() + Sync));
// SAFETY: what it points to may be used by several threads at once (Sync), and `Crew::all` keeps it
// alive until the last of them is through.
unsafe impl Send for Job {}

/// Reports back also when the work ends in a panic.
struct Through<'a>(&'a Desk);
impl Drop for Through<'_> {
    fn drop(&mut self) {
        let mut orders = self.0.orders.lock().unwrap_or_else(|e| e.into_inner());
        orders.at_work -= 1;
        if orders.at_work == 0 {
            self.0.through.notify_all();
        }
    }
}

impl Crew {
    /// The calling thread works too, so there is one less.
    fn new(threads: usize) -> Crew {
        let desk = Arc::new(Desk::default());
        let hire = |_| {
            let desk = Arc::clone(&desk);
            std::thread::spawn(move || {
                let mut done = 0;
                loop {
                    let job = {
                        let mut orders = desk.orders.lock().unwrap_or_else(|e| e.into_inner());
                        while orders.round == done && !orders.over {
                            orders = desk.begin.wait(orders).unwrap_or_else(|e| e.into_inner());
                        }
                        if orders.over {
                            return;
                        }
                        done = orders.round;
                        orders.job
                    };
                    let _through = Through(&desk);
                    if let Some(job) = job {
                        // SAFETY: see `Job`
                        unsafe { (*job.0)() };
                    }
                }
            })
        };
        Crew { threads: (1..threads.max(1)).map(hire).collect(), desk }
    }

    fn count(&self) -> usize {
        self.threads.len() + 1
    }

    /// Everybody does this once at the same time; returns when all are through.
    fn all(&self, work: &(dyn Fn() + Sync)) {
        if !self.threads.is_empty() {
            let mut orders = self.desk.orders.lock().unwrap_or_else(|e| e.into_inner());
            // SAFETY: only the lifetime is taken away; this function does not return while it is used
            orders.job = Some(Job(unsafe { std::mem::transmute::<&(dyn Fn() + Sync), &'static (dyn Fn() + Sync)>(work) }));
            orders.round += 1;
            orders.at_work = self.threads.len();
            self.desk.begin.notify_all();
        }
        /// Waits also when the own share of the work ends in a panic.
        struct Wait<'a>(&'a Desk);
        impl Drop for Wait<'_> {
            fn drop(&mut self) {
                let mut orders = self.0.orders.lock().unwrap_or_else(|e| e.into_inner());
                while orders.at_work > 0 {
                    orders = self.0.through.wait(orders).unwrap_or_else(|e| e.into_inner());
                }
                orders.job = None;
            }
        }
        let _wait = Wait(&self.desk);
        work();
    }
}

impl Drop for Crew {
    fn drop(&mut self) {
        self.desk.orders.lock().unwrap_or_else(|e| e.into_inner()).over = true;
        self.desk.begin.notify_all();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// Ray tracing: millions of rays per second.
pub fn ray_tracing(reporter: &Reporter, threads: usize, secs: f64, fraction: (f32, f32)) -> Played {
    let (flower, crew) = (Flower::new(), Crew::new(threads));
    let facts = [("balls:", flower.balls.len().to_string()), ("threads:", threads.to_string()), ("picture:", format!("{}×{}", FLOWER.0, FLOWER.1))];
    play(reporter, secs, fraction, "M rays/s", FLOWER, &facts, |time| flower.draw(time, &crew))
}

/// Triangles: millions of them per second.
pub fn triangles(reporter: &Reporter, threads: usize, secs: f64, fraction: (f32, f32)) -> Played {
    let (island, crew) = (Island::new(), Crew::new(threads));
    let facts = [("triangles:", island.count().to_string()), ("threads:", threads.to_string()), ("picture:", format!("{}×{}", FINE.0, FINE.1))];
    play(reporter, secs, fraction, "M triangles/s", (WIDTH, HEIGHT), &facts, |time| island.draw(time, &crew))
}

/// Draws one picture after the other. The scene moves by the clock, so a slow processor shows the
/// same journey, only less smoothly.
fn play(reporter: &Reporter, secs: f64, fraction: (f32, f32), unit: &str, size: (usize, usize), facts: &[(&str, String)], draw: impl Fn(f32) -> (Vec<u8>, u64)) -> Played {
    const SHOWN_EVERY: Duration = Duration::from_millis(30);
    let started = Instant::now();
    let mut shown: Option<Instant> = None;
    let (mut pictures, mut work, mut last) = (0u64, 0u64, None);
    loop {
        let before = started.elapsed().as_secs_f64();
        if before >= secs || reporter.cancelled() {
            break;
        }
        let (picture, done) = draw(before as f32);
        pictures += 1;
        work += done;
        let now = started.elapsed().as_secs_f64();
        let fps = pictures as f64 / now;
        reporter.push((done as f64 / (now - before).max(1e-6) / 1e6) as f32);
        reporter.number(work as f64 / now / 1e6, unit, fraction.0 + fraction.1 * (now / secs).min(1.0) as f32);
        if shown.is_none_or(|t| t.elapsed() >= SHOWN_EVERY) {
            shown = Some(Instant::now());
            let mut values = vec![("fps:".to_owned(), format!("{fps:.0}"))];
            values.extend(facts.iter().map(|(name, value)| ((*name).to_owned(), value.clone())));
            reporter.values(values);
            reporter.frame(size.0, size.1, picture.clone());
        }
        last = Some(picture);
    }
    let spent = started.elapsed().as_secs_f64().max(1e-6);
    Played { rate: work as f64 / spent / 1e6, fps: pictures as f64 / spent, last: last.map(|picture| (size.0, size.1, picture)) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct V {
    x: f32,
    y: f32,
    z: f32,
}

const fn v(x: f32, y: f32, z: f32) -> V {
    V { x, y, z }
}

impl Add for V {
    type Output = V;
    fn add(self, o: V) -> V {
        v(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl Sub for V {
    type Output = V;
    fn sub(self, o: V) -> V {
        v(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f32> for V {
    type Output = V;
    fn mul(self, k: f32) -> V {
        v(self.x * k, self.y * k, self.z * k)
    }
}
/// Light through a coloured glass.
impl Mul for V {
    type Output = V;
    fn mul(self, o: V) -> V {
        v(self.x * o.x, self.y * o.y, self.z * o.z)
    }
}
impl Neg for V {
    type Output = V;
    fn neg(self) -> V {
        v(-self.x, -self.y, -self.z)
    }
}

impl V {
    fn dot(self, o: V) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    fn cross(self, o: V) -> V {
        v(self.y * o.z - self.z * o.y, self.z * o.x - self.x * o.z, self.x * o.y - self.y * o.x)
    }
    fn unit(self) -> V {
        self * (1.0 / self.dot(self).max(1e-18).sqrt())
    }
    fn mix(self, o: V, t: f32) -> V {
        self + (o - self) * t
    }
    fn reflect(self, n: V) -> V {
        self - n * (2.0 * self.dot(n))
    }
    fn at(self, axis: usize) -> f32 {
        [self.x, self.y, self.z][axis]
    }
}

fn step(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn scatter(n: u32) -> f32 {
    let s = n.wrapping_mul(747796405).wrapping_add(2891336453);
    let w = ((s >> ((s >> 28) + 4)) ^ s).wrapping_mul(277803737);
    (((w >> 22) ^ w) & 0xff_ffff) as f32 / 16_777_216.0
}
fn scatter2(x: i32, y: i32) -> f32 {
    scatter((x as u32).wrapping_mul(73856093) ^ (y as u32).wrapping_mul(19349663))
}
fn noise(x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let (fx, fy) = (x - ix, y - iy);
    let (ux, uy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let (ix, iy) = (ix as i32, iy as i32);
    let a = scatter2(ix, iy) * (1.0 - ux) + scatter2(ix + 1, iy) * ux;
    let b = scatter2(ix, iy + 1) * (1.0 - ux) + scatter2(ix + 1, iy + 1) * ux;
    a * (1.0 - uy) + b * uy
}
fn hills(x: f32, y: f32, octaves: u32) -> f32 {
    let (mut sum, mut part, mut p) = (0.0, 0.5, (x, y));
    for _ in 0..octaves {
        sum += part * noise(p.0, p.1);
        p = (1.6 * p.0 - 1.2 * p.1 + 3.1, 1.2 * p.0 + 1.6 * p.1 + 7.7);
        part *= 0.5;
    }
    sum
}

/// Random numbers that are the same in every run.
struct Dice(u32);
impl Dice {
    fn roll(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(1);
        scatter(self.0)
    }
    fn between(&mut self, from: f32, to: f32) -> f32 {
        from + (to - from) * self.roll()
    }
}

/// From light to a colour of the screen: the curve of a film, then that of screens, which three
/// square roots come very close to.
fn develop(c: V) -> [u8; 3] {
    let one = |x: f32| {
        let x = x.max(0.0);
        let y = ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).min(1.0);
        let (a, b) = (y.sqrt(), y.sqrt().sqrt());
        ((0.585_122_4 * a + 0.783_140_4 * b - 0.368_262_74 * b.sqrt()).clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    };
    [one(c.x), one(c.y), one(c.z)]
}

struct Camera {
    eye: V,
    right: V,
    up: V,
    ahead: V,
    /// Tangent of half the angle from top to bottom.
    tangent: f32,
}

impl Camera {
    fn new(eye: V, to: V, tangent: f32) -> Camera {
        let ahead = (to - eye).unit();
        let right = v(0.0, 1.0, 0.0).cross(ahead).unit();
        Camera { eye, right, up: ahead.cross(right), ahead, tangent }
    }
    /// The ray through a point of the picture, 0 to 1 from the left and from the top.
    fn ray(&self, x: f32, y: f32) -> V {
        let aspect = 16.0 / 9.0;
        (self.ahead + self.right * ((x * 2.0 - 1.0) * aspect * self.tangent) + self.up * ((1.0 - y * 2.0) * self.tangent)).unit()
    }
}

/// Runs `work` for every row and gives it its part of the target.
fn rows<T: Send>(crew: &Crew, target: &mut [T], width: usize, work: impl Fn(usize, &mut [T]) + Sync) {
    parts(crew, target, width, |first, row| work(first / width, row));
}

// ---- ray tracing: a flower of mirrors --------------------------------------------------------------

#[derive(Clone, Copy)]
struct Ball {
    at: V,
    r: f32,
    /// Colour of the mirror; matt when negative.
    paint: V,
    mirror: f32,
}

/// Four numbers that are computed together: processors have instructions for that, and the compiler
/// finds them by itself in loops over these.
type Four = [f32; 4];

/// Four boxes around parts of the scene. What is in them follows in another node, or in a pack of
/// balls when the highest bit is set.
#[derive(Clone, Copy)]
struct Node {
    low: [Four; 3],
    high: [Four; 3],
    inside: [u32; 4],
}

const PACK: u32 = 1 << 31;
const NOTHING: u32 = u32::MAX;

/// Up to four balls: places, radius squared, and which they are.
#[derive(Clone, Copy)]
struct Pack {
    at: [Four; 3],
    r2: Four,
    which: [u32; 4],
}

/// The scene with the tree that finds the ball a ray meets first.
pub struct Flower {
    balls: Vec<Ball>,
    tree: Vec<Node>,
    packs: Vec<Pack>,
}

const SUN: V = v(0.52, 0.42, 0.744);

impl Flower {
    pub fn new() -> Flower {
        let mut balls = Vec::new();
        // on every ball sit nine smaller ones, on those nine again
        grow(&mut balls, v(0.0, 1.0, 0.0), 1.0, v(0.0, 1.0, 0.0), 0);
        let mut dice = Dice(900);
        for _ in 0..420 {
            let r = dice.between(0.05, 0.17);
            let (a, far) = (dice.between(0.0, std::f32::consts::TAU), 2.1 + 7.5 * dice.roll());
            let at = v(a.cos() * far, r, a.sin() * far);
            if balls.iter().any(|b: &Ball| (b.at - at).dot(b.at - at) < (b.r + r + 0.02).powi(2)) {
                continue;
            }
            let hue = dice.roll();
            let paint = [v(0.95, 0.30, 0.16), v(0.98, 0.66, 0.18), v(0.10, 0.55, 0.62), v(0.92, 0.90, 0.86), v(0.48, 0.20, 0.75)][(hue * 4.99) as usize];
            balls.push(Ball { at, r, paint, mirror: if dice.roll() < 0.35 { 0.85 } else { 0.0 } });
        }
        let mut flower = Flower { balls, tree: Vec::new(), packs: Vec::new() };
        let mut order: Vec<u32> = (0..flower.balls.len() as u32).collect();
        flower.branch(&mut order);
        flower
    }

    fn around(&self, some: &[u32]) -> (V, V) {
        let (mut low, mut high) = (v(f32::MAX, f32::MAX, f32::MAX), v(f32::MIN, f32::MIN, f32::MIN));
        for i in some {
            let b = &self.balls[*i as usize];
            low = v(low.x.min(b.at.x - b.r), low.y.min(b.at.y - b.r), low.z.min(b.at.z - b.r));
            high = v(high.x.max(b.at.x + b.r), high.y.max(b.at.y + b.r), high.z.max(b.at.z + b.r));
        }
        (low, high)
    }

    /// Cuts the balls in two so that rays have as little to look at as possible: the surface of both
    /// boxes, each times what is in it.
    fn cut(&self, some: &mut [u32]) -> usize {
        let surface = |(low, high): (V, V)| {
            let s = high - low;
            s.x * s.y + s.y * s.z + s.z * s.x
        };
        let mut best = (f32::MAX, 0, some.len() / 2);
        for axis in 0..3 {
            some.sort_by(|a, b| self.balls[*a as usize].at.at(axis).total_cmp(&self.balls[*b as usize].at.at(axis)));
            for part in 1..16 {
                let at = some.len() * part / 16;
                if at == 0 || at == some.len() {
                    continue;
                }
                let (left, right) = some.split_at(at);
                let cost = surface(self.around(left)) * left.len() as f32 + surface(self.around(right)) * right.len() as f32;
                if cost < best.0 {
                    best = (cost, axis, at);
                }
            }
        }
        some.sort_by(|a, b| self.balls[*a as usize].at.at(best.1).total_cmp(&self.balls[*b as usize].at.at(best.1)));
        best.2
    }

    /// Builds the node for these balls and everything in it; returns its number.
    fn branch(&mut self, some: &mut [u32]) -> u32 {
        let number = self.tree.len();
        // a box that nothing can meet
        self.tree.push(Node { low: [[f32::MAX; 4]; 3], high: [[f32::MIN; 4]; 3], inside: [NOTHING; 4] });
        let half = self.cut(some);
        let (left, right) = some.split_at_mut(half);
        let mut parts: Vec<&mut [u32]> = Vec::with_capacity(4);
        for part in [left, right] {
            if part.len() > 4 {
                let quarter = self.cut(part);
                let (a, b) = part.split_at_mut(quarter);
                parts.extend([a, b]);
            } else if !part.is_empty() {
                parts.push(part);
            }
        }
        for (slot, part) in parts.into_iter().enumerate() {
            let (low, high) = self.around(part);
            let inside = if part.len() <= 4 {
                self.packs.push(self.pack(part));
                PACK | (self.packs.len() - 1) as u32
            } else {
                self.branch(part)
            };
            let node = &mut self.tree[number];
            for axis in 0..3 {
                node.low[axis][slot] = low.at(axis);
                node.high[axis][slot] = high.at(axis);
            }
            node.inside[slot] = inside;
        }
        number as u32
    }

    fn pack(&self, some: &[u32]) -> Pack {
        // an empty place holds a ball that no ray meets
        let mut pack = Pack { at: [[0.0; 4]; 3], r2: [-1.0; 4], which: [NOTHING; 4] };
        for (slot, i) in some.iter().enumerate() {
            let b = &self.balls[*i as usize];
            for axis in 0..3 {
                pack.at[axis][slot] = b.at.at(axis);
            }
            pack.r2[slot] = b.r * b.r;
            pack.which[slot] = *i;
        }
        pack
    }

    /// The nearest ball on the way and how far it is. With `any` the first one found is enough.
    fn hit(&self, o: V, d: V, any: bool) -> Option<(f32, usize)> {
        let inv = [1.0 / d.x, 1.0 / d.y, 1.0 / d.z];
        let from = [o.x, o.y, o.z];
        let mut nearest = f32::MAX;
        let mut found = NOTHING;
        let mut stack = [(0u32, 0.0f32); 48];
        let mut left = 1;
        while left > 0 {
            left -= 1;
            let (next, enters) = stack[left];
            if enters >= nearest {
                continue;
            }
            if next & PACK != 0 {
                let pack = &self.packs[(next & !PACK) as usize];
                // measured from the point where the ray comes nearest: exact also for small balls far away
                let mut t = [0.0f32; 4];
                let mut e = [0.0f32; 4];
                for i in 0..4 {
                    let (cx, cy, cz) = (o.x - pack.at[0][i], o.y - pack.at[1][i], o.z - pack.at[2][i]);
                    let b = cx * d.x + cy * d.y + cz * d.z;
                    let (nx, ny, nz) = (cx - d.x * b, cy - d.y * b, cz - d.z * b);
                    e[i] = pack.r2[i] - (nx * nx + ny * ny + nz * nz);
                    t[i] = -b;
                }
                for i in 0..4 {
                    if e[i] > 0.0 {
                        let at = t[i] - e[i].sqrt();
                        if at > 1e-4 && at < nearest {
                            nearest = at;
                            found = pack.which[i];
                        }
                    }
                }
                if any && found != NOTHING {
                    break;
                }
                continue;
            }
            let node = &self.tree[next as usize];
            let (mut enter, mut leave) = ([0.0f32; 4], [nearest; 4]);
            for axis in 0..3 {
                for i in 0..4 {
                    let a = (node.low[axis][i] - from[axis]) * inv[axis];
                    let b = (node.high[axis][i] - from[axis]) * inv[axis];
                    let (near, far) = if a < b { (a, b) } else { (b, a) };
                    enter[i] = if near > enter[i] { near } else { enter[i] };
                    leave[i] = if far < leave[i] { far } else { leave[i] };
                }
            }
            // the nearest box comes last onto the stack and is looked at first
            let first = left;
            for i in 0..4 {
                if enter[i] <= leave[i] && node.inside[i] != NOTHING {
                    let mut at = left;
                    while at > first && stack[at - 1].1 < enter[i] {
                        stack[at] = stack[at - 1];
                        at -= 1;
                    }
                    stack[at] = (node.inside[i], enter[i]);
                    left += 1;
                }
            }
        }
        (found != NOTHING).then_some((nearest, found as usize))
    }

    fn sky(&self, d: V) -> V {
        let h = d.y.max(0.0);
        let s = d.dot(SUN).max(0.0);
        let toward = (v(d.x, 0.0, d.z).unit().dot(v(SUN.x, 0.0, SUN.z).unit()) * 0.5 + 0.5).powi(2);
        let low = v(0.55, 0.26, 0.42).mix(v(1.7, 0.72, 0.30), toward);
        let middle = v(0.20, 0.17, 0.48).mix(v(0.72, 0.34, 0.50), toward);
        let mut c = low.mix(middle, (h * 3.6).min(1.0)).mix(v(0.035, 0.07, 0.24), (h.powf(0.65) * 1.12).min(1.0));
        c = c + v(1.0, 0.62, 0.30) * (s.powi(12) * 0.5 + s.powi(160) * 2.2 + if s > 0.9992 { 14.0 } else { 0.0 });
        if d.y > 0.02 {
            let k = 1.4 / (d.y + 0.08);
            let cloud = step(0.46, 0.74, hills(d.x * k * 0.8, d.z * k * 1.9, 4)) * step(0.02, 0.2, d.y);
            c = c.mix(v(0.42, 0.24, 0.44).mix(v(1.7, 0.80, 0.46), toward), cloud * 0.7);
        }
        c
    }

    /// Follows one ray through its reflections. Returns the light and counts the rays.
    fn follow(&self, mut o: V, mut d: V, rays: &mut u64) -> V {
        let mut sum = V::default();
        let mut through = v(1.0, 1.0, 1.0);
        for _ in 0..5 {
            *rays += 1;
            let ball = self.hit(o, d, false);
            let ground = if d.y < -1e-5 { -o.y / d.y } else { f32::INFINITY };
            if ball.is_none() && !ground.is_finite() {
                return sum + through * self.sky(d);
            }
            let (p, n, paint, mirror);
            if ball.is_none_or(|(t, _)| ground < t) {
                p = o + d * ground;
                n = v(0.0, 1.0, 0.0);
                if ground > 90.0 {
                    return sum + through * self.sky(v(d.x, 0.0, d.z).unit());
                }
                // polished tiles, six-sided; in the distance they become one
                let (tile, edge) = honeycomb(p.x * 1.15, p.z * 1.15);
                let far = step(7.0, 22.0, ground);
                let joint = step(0.035, 0.06, edge) * (1.0 - far) + 0.80 * far;
                paint = v(0.055, 0.060, 0.085) * ((0.65 + 0.8 * tile) * (1.0 - far) + 1.05 * far) * (0.25 + 0.75 * joint);
                mirror = -(0.62 * joint);
                // the air between here and there
                let air = 1.0 - (-(ground * 0.026).powi(2)).exp();
                sum = sum + through * self.sky(v(d.x, 0.0, d.z).unit()) * air;
                through = through * (1.0 - air);
            } else {
                let (t, i) = ball.unwrap_or_default();
                let ball = &self.balls[i];
                p = o + d * t;
                n = (p - ball.at).unit();
                paint = ball.paint;
                mirror = ball.mirror;
            }
            let facing = (-d.dot(n)).clamp(0.0, 1.0);
            let graze = (1.0 - facing).powi(5);
            // light of the sun, if nothing is in its way
            let slope = n.dot(SUN);
            let mut lit = 0.0;
            if slope > 0.0 {
                *rays += 1;
                if self.hit(p + n * 1e-3, SUN, true).is_none() {
                    lit = slope;
                }
            }
            let shine = d.reflect(n).unit();
            if mirror > 0.0 {
                through = through * paint.mix(v(1.0, 1.0, 1.0), graze) * mirror;
                sum = sum + through * v(1.0, 0.72, 0.42) * (shine.dot(SUN).max(0.0).powi(90) * lit * 3.0);
            } else {
                let around = v(0.34, 0.27, 0.42).mix(v(0.46, 0.44, 0.72), n.y * 0.5 + 0.5) * 0.8;
                sum = sum + through * paint * (v(1.0, 0.70, 0.42) * (lit * 3.2) + around);
                sum = sum + through * v(1.0, 0.72, 0.42) * (shine.dot(SUN).max(0.0).powi(120) * lit * 2.0);
                let coat = if mirror < 0.0 { (0.16 + 0.84 * graze) * -mirror } else { 0.04 + 0.7 * graze };
                through = through * coat;
            }
            if through.x.max(through.y).max(through.z) < 0.03 {
                break;
            }
            o = p + n * 1e-3;
            d = shine;
        }
        // what is still on its way would find some light
        sum + through * v(0.16, 0.12, 0.17)
    }

    /// One picture of the moment `time`, and the number of rays in it.
    fn draw(&self, time: f32, crew: &Crew) -> (Vec<u8>, u64) {
        const WIDTH: usize = FLOWER.0;
        const HEIGHT: usize = FLOWER.1;
        let turn = 0.9 + time * 0.22;
        let far = 4.5 - 0.9 * (time * 0.4).sin();
        let camera = Camera::new(v(far * turn.sin(), 1.35 + 0.65 * (time * 0.33).sin(), far * turn.cos()), v(0.0, 1.05, 0.0), 0.42);
        let rays = AtomicU64::new(0);
        let look = |x: f32, y: f32, count: &mut u64| self.follow(camera.eye, camera.ray(x / WIDTH as f32, y / HEIGHT as f32), count);
        let mut first = vec![V::default(); WIDTH * HEIGHT];
        rows(crew, &mut first, WIDTH, |y, row| {
            let mut count = 0;
            for (x, point) in row.iter_mut().enumerate() {
                *point = look(x as f32 + 0.5, y as f32 + 0.5, &mut count);
            }
            rays.fetch_add(count, Ordering::Relaxed);
        });
        // where neighbours differ much an edge runs through: look there twice more
        let small = |c: V| v(c.x / (1.0 + c.x), c.y / (1.0 + c.y), c.z / (1.0 + c.z));
        let differ = |a: V, b: V| {
            let d = small(a) - small(b);
            d.x.abs().max(d.y.abs()).max(d.z.abs()) > 0.045
        };
        let mut picture = vec![0u8; WIDTH * HEIGHT * 4];
        rows(crew, &mut picture, WIDTH * 4, |y, row| {
            let mut count = 0;
            for x in 0..WIDTH {
                let here = first[y * WIDTH + x];
                let mut c = here;
                let edge = (x > 0 && differ(here, first[y * WIDTH + x - 1]))
                    || (x + 1 < WIDTH && differ(here, first[y * WIDTH + x + 1]))
                    || (y > 0 && differ(here, first[(y - 1) * WIDTH + x]))
                    || (y + 1 < HEIGHT && differ(here, first[(y + 1) * WIDTH + x]));
                if edge {
                    // bright points weigh less, or single sparks would flicker
                    let mut sum = small(here);
                    for (dx, dy) in [(0.17, 0.22), (0.80, 0.83)] {
                        sum = sum + small(look(x as f32 + dx, y as f32 + dy, &mut count));
                    }
                    let mean = sum * (1.0 / 3.0);
                    c = v(mean.x / (1.0 - mean.x).max(0.02), mean.y / (1.0 - mean.y).max(0.02), mean.z / (1.0 - mean.z).max(0.02));
                }
                let [r, g, b] = develop(c * 0.92);
                row[x * 4..x * 4 + 4].copy_from_slice(&[r, g, b, 255]);
            }
            rays.fetch_add(count, Ordering::Relaxed);
        });
        (picture, rays.into_inner())
    }
}

/// How far the nearest tile's edge is, and a number that belongs to the tile.
fn honeycomb(x: f32, y: f32) -> (f32, f32) {
    const S: (f32, f32) = (1.0, 1.7320508);
    let near = |ox: f32, oy: f32| {
        let (cx, cy) = (((x - ox) / S.0).round(), ((y - oy) / S.1).round());
        let (px, py) = (x - ox - cx * S.0, y - oy - cy * S.1);
        (px, py, cx * 2.0 + ox * 2.0, cy * 2.0 + oy / S.1 * 2.0)
    };
    let (a, b) = (near(0.0, 0.0), near(0.5, S.1 * 0.5));
    let c = if a.0 * a.0 + a.1 * a.1 < b.0 * b.0 + b.1 * b.1 { a } else { b };
    let (px, py) = (c.0.abs(), c.1.abs());
    let edge = 0.5 - px.max(px * 0.5 + py * 0.8660254);
    (scatter2(c.2.round() as i32, c.3.round() as i32), edge)
}

fn grow(balls: &mut Vec<Ball>, at: V, r: f32, up: V, level: usize) {
    const PAINT: [V; 4] = [v(0.78, 0.80, 0.86), v(1.0, 0.74, 0.36), v(0.98, 0.52, 0.42), v(0.42, 0.80, 0.90)];
    balls.push(Ball { at, r, paint: PAINT[level], mirror: 0.92 });
    if level == 3 {
        return;
    }
    let side = if up.y.abs() < 0.9 { v(0.0, 1.0, 0.0) } else { v(1.0, 0.0, 0.0) }.cross(up).unit();
    let other = up.cross(side);
    let small = r / 3.0;
    let mut sprout = |tilt: f32, turn: f32| {
        let d = (side * turn.cos() + other * turn.sin()) * tilt.sin() + up * tilt.cos();
        let middle = at + d * (r + small);
        // nothing grows into the ground
        if middle.y > small * 0.9 {
            grow(balls, middle, small, d, level + 1);
        }
    };
    let sixth = std::f32::consts::TAU / 6.0;
    for i in 0..6 {
        sprout(std::f32::consts::FRAC_PI_2, i as f32 * sixth);
    }
    for i in 0..3 {
        sprout(0.6155, i as f32 * 2.0 * sixth + std::f32::consts::FRAC_PI_6);
    }
}

// ---- triangles: an island ---------------------------------------------------------------------------

/// Everything is drawn four times as fine and then made smaller: soft edges.
const FINE: (usize, usize) = (WIDTH * 2, HEIGHT * 2);
const SHADE: usize = 1024;
const SEA: usize = 72;

#[derive(Clone, Copy)]
struct Triangle {
    corners: [u32; 3],
    paint: V,
    /// It shines by itself.
    glows: bool,
}

pub struct Island {
    points: Vec<V>,
    triangles: Vec<Triangle>,
    /// The points from here on are the sea, the ones from there on the clouds: they move.
    sea: usize,
    clouds: usize,
    boat: usize,
    cloud_drift: Vec<f32>,
    /// What is computed for a picture; it keeps its place in memory from one to the next.
    work: Mutex<Work>,
}

#[derive(Default)]
struct Work {
    points: Vec<V>,
    corners: Vec<Corner>,
    ready: Vec<Ready>,
    nearest: Vec<f32>,
    colours: Vec<(f32, V)>,
}

/// A triangle on its way to the screen: first and last row in both pictures, and its colours in the
/// sun and in the shade.
#[derive(Clone, Copy, Default)]
struct Ready {
    shade_rows: (f32, f32),
    rows: (f32, f32),
    open: V,
    closed: V,
}

/// A corner on the way to the screen: its place there and one over its distance, and its place in the
/// shadow picture.
#[derive(Clone, Copy, Default)]
struct Corner {
    x: f32,
    y: f32,
    w: f32,
    shade: V,
}

const DAY_SUN: V = v(-0.58, 0.52, -0.627);
const HALF: f32 = 7.0;

fn island_height(x: f32, z: f32) -> f32 {
    let r = (x * x + z * z * 1.25).sqrt();
    let bay = (((x - 2.6).powi(2) + (z + 3.6).powi(2)).sqrt() - 1.9).clamp(-1.0, 1.0);
    let shore = 4.9 + 1.5 * (hills(x * 0.55 + 9.0, z * 0.55, 3) - 0.45) * 2.0;
    let land = step(shore, shore - 2.4, r) * step(-0.7, 0.9, bay);
    let peak = (-((x + 1.35).powi(2) + (z - 1.25).powi(2)) * 0.36).exp();
    let rough = hills(x * 0.9 + 3.0, z * 0.9 + 5.0, 5);
    -0.75 + land * (0.98 + 0.75 * rough) + peak * land * (1.55 + 2.1 * hills(x * 1.5, z * 1.5 + 40.0, 4))
}

impl Island {
    pub fn new() -> Island {
        let mut island = Island { points: Vec::new(), triangles: Vec::new(), sea: 0, clouds: 0, boat: 0, cloud_drift: Vec::new(), work: Mutex::default() };
        let mut dice = Dice(4000);
        island.land(&mut dice);
        island.woods(&mut dice);
        island.village(&mut dice);
        island.sea = island.points.len();
        island.waves();
        island.boat = island.points.len();
        island.sails();
        island.clouds = island.points.len();
        island.sky(&mut dice);
        island
    }

    pub fn count(&self) -> usize {
        self.triangles.len()
    }

    fn triangle(&mut self, a: V, b: V, c: V, paint: V, glows: bool) {
        let first = self.points.len() as u32;
        self.points.extend([a, b, c]);
        self.triangles.push(Triangle { corners: [first, first + 1, first + 2], paint, glows });
    }

    fn land(&mut self, dice: &mut Dice) {
        const N: usize = 104;
        let first = self.points.len() as u32;
        for j in 0..=N {
            for i in 0..=N {
                let free = i > 0 && j > 0 && i < N && j < N;
                let shift = if free { (dice.between(-0.36, 0.36), dice.between(-0.36, 0.36)) } else { (0.0, 0.0) };
                let x = ((i as f32 + shift.0) / N as f32 * 2.0 - 1.0) * HALF;
                let z = ((j as f32 + shift.1) / N as f32 * 2.0 - 1.0) * HALF;
                self.points.push(v(x, island_height(x, z), z));
            }
        }
        for j in 0..N as u32 {
            for i in 0..N as u32 {
                let a = first + j * (N as u32 + 1) + i;
                let (b, c, d) = (a + 1, a + N as u32 + 1, a + N as u32 + 2);
                for corners in if (i + j) % 2 == 0 { [[a, c, b], [b, c, d]] } else { [[a, c, d], [a, d, b]] } {
                    let [p, q, r] = corners.map(|k| self.points[k as usize]);
                    let middle = (p + q + r) * (1.0 / 3.0);
                    if middle.y < -0.55 {
                        continue;
                    }
                    let up = (q - p).cross(r - p).unit().y.abs();
                    let shade = 0.88 + 0.24 * dice.roll();
                    let paint = if middle.y < 0.16 {
                        v(0.86, 0.74, 0.50)
                    } else if up < 0.62 || middle.y > 2.45 && up < 0.80 {
                        v(0.42, 0.38, 0.38)
                    } else if middle.y > 2.35 + 0.5 * noise(middle.x * 2.0, middle.z * 2.0) {
                        v(0.94, 0.96, 1.0)
                    } else if middle.y > 1.55 {
                        v(0.40, 0.46, 0.25)
                    } else {
                        v(0.36, 0.60, 0.20).mix(v(0.55, 0.66, 0.24), noise(middle.x * 1.3, middle.z * 1.3))
                    };
                    self.triangles.push(Triangle { corners, paint: paint * shade, glows: false });
                }
            }
        }
    }

    /// A pointed hat with this many sides.
    fn cone(&mut self, at: V, r: f32, height: f32, sides: usize, turn: f32, paint: V) {
        let rim = |i: usize| {
            let a = turn + i as f32 / sides as f32 * std::f32::consts::TAU;
            at + v(a.cos() * r, 0.0, a.sin() * r)
        };
        for i in 0..sides {
            let shade = 0.9 + 0.2 * (i % 2) as f32;
            self.triangle(rim(i), at + v(0.0, height, 0.0), rim(i + 1), paint * shade, false);
            self.triangle(rim(i), rim(i + 1), at, paint * 0.7, false);
        }
    }

    fn pillar(&mut self, at: V, r: (f32, f32), height: f32, sides: usize, paint: V) {
        let rim = |i: usize, r: f32, h: f32| {
            let a = i as f32 / sides as f32 * std::f32::consts::TAU;
            at + v(a.cos() * r, h, a.sin() * r)
        };
        for i in 0..sides {
            let (a, b, c, d) = (rim(i, r.0, 0.0), rim(i + 1, r.0, 0.0), rim(i, r.1, height), rim(i + 1, r.1, height));
            self.triangle(a, c, b, paint, false);
            self.triangle(b, c, d, paint, false);
            self.triangle(c, at + v(0.0, height, 0.0), d, paint, false);
        }
    }

    /// A ball of few corners, pushed out of shape.
    fn lump(&mut self, at: V, size: V, fine: bool, bent: f32, paint: V, dice: &mut Dice) {
        // the golden ratio: its corners make a body of twenty equal triangles
        let g = (1.0 + 5.0f32.sqrt()) * 0.5;
        let corners = [
            v(-1.0, g, 0.0), v(1.0, g, 0.0), v(-1.0, -g, 0.0), v(1.0, -g, 0.0), v(0.0, -1.0, g), v(0.0, 1.0, g),
            v(0.0, -1.0, -g), v(0.0, 1.0, -g), v(g, 0.0, -1.0), v(g, 0.0, 1.0), v(-g, 0.0, -1.0), v(-g, 0.0, 1.0),
        ];
        const FACES: [[usize; 3]; 20] = [
            [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11], [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
            [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9], [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
        ];
        let salt = (dice.roll() * 1e6) as i32;
        let place = |p: V| {
            let p = p.unit();
            let k = 1.0 + bent * (scatter2((p.x * 91.0).round() as i32 + salt, (p.y * 91.0 + p.z * 517.0).round() as i32) - 0.5);
            at + p * size * k
        };
        for face in FACES {
            let [a, b, c] = face.map(|i| corners[i].unit());
            if fine {
                let (ab, bc, ca) = ((a + b).unit(), (b + c).unit(), (c + a).unit());
                for [p, q, r] in [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]] {
                    self.triangle(place(p), place(q), place(r), paint, false);
                }
            } else {
                self.triangle(place(a), place(b), place(c), paint * dice.between(0.92, 1.06), false);
            }
        }
    }

    fn free_place(dice: &mut Dice, low: f32, high: f32, steep: f32) -> Option<V> {
        let (x, z) = (dice.between(-5.6, 5.6), dice.between(-5.2, 5.2));
        let y = island_height(x, z);
        let slope = (island_height(x + 0.12, z) - y).abs().max((island_height(x, z + 0.12) - y).abs()) / 0.12;
        // the village and the lighthouse need room
        let taken = ((x - 1.75).powi(2) + (z + 1.35).powi(2)) < 1.15 || ((x - 3.9).powi(2) + (z - 1.1).powi(2)) < 0.35;
        (y > low && y < high && slope < steep && !taken).then_some(v(x, y, z))
    }

    fn woods(&mut self, dice: &mut Dice) {
        let mut trees = 0;
        for _ in 0..6000 {
            if trees >= 430 {
                break;
            }
            let Some(at) = Self::free_place(dice, 0.30, 1.95, 1.1) else { continue };
            // they stand in groups
            if noise(at.x * 0.8 + 20.0, at.z * 0.8) < 0.44 {
                continue;
            }
            trees += 1;
            let size = dice.between(0.75, 1.25);
            let turn = dice.between(0.0, 6.0);
            if dice.roll() < 0.76 || at.y > 1.2 {
                let green = v(0.10, 0.34, 0.20).mix(v(0.20, 0.46, 0.18), dice.roll());
                self.pillar(at - v(0.0, 0.05, 0.0), (0.030 * size, 0.022 * size), 0.16 * size, 4, v(0.34, 0.22, 0.14));
                for (h, r, tall) in [(0.10, 0.180, 0.24), (0.22, 0.145, 0.22), (0.33, 0.100, 0.22)] {
                    self.cone(at + v(0.0, h * size, 0.0), r * size, tall * size, 7, turn + h * 9.0, green * (0.92 + h * 0.6));
                }
            } else {
                let leaves = [v(0.86, 0.42, 0.12), v(0.90, 0.62, 0.16), v(0.45, 0.62, 0.18), v(0.78, 0.26, 0.14)][(dice.roll() * 3.99) as usize];
                self.pillar(at - v(0.0, 0.05, 0.0), (0.028 * size, 0.02 * size), 0.24 * size, 4, v(0.38, 0.26, 0.18));
                self.lump(at + v(0.0, 0.31 * size, 0.0), v(0.15, 0.17, 0.15) * size, false, 0.35, leaves, dice);
            }
        }
        for _ in 0..90 {
            let Some(at) = Self::free_place(dice, -0.10, 2.6, 3.0) else { continue };
            let s = dice.between(0.04, 0.15);
            self.lump(at, v(s, s * 0.75, s), false, 0.5, v(0.50, 0.47, 0.46), dice);
        }
    }

    fn house(&mut self, x: f32, z: f32, turn: f32, size: V, wall: V, roof: V) {
        let y = island_height(x, z) - 0.03;
        let place = |p: V| v(x + p.x * turn.cos() - p.z * turn.sin(), y + p.y, z + p.x * turn.sin() + p.z * turn.cos());
        let (w, h, d) = (size.x, size.y, size.z);
        let mut four = |a: V, b: V, c: V, e: V, paint: V, glows: bool| {
            self.triangle(place(a), place(b), place(c), paint, glows);
            self.triangle(place(a), place(c), place(e), paint, glows);
        };
        for s in [-1.0f32, 1.0] {
            four(v(-w, 0.0, s * d), v(-w, h, s * d), v(w, h, s * d), v(w, 0.0, s * d), wall, false);
            four(v(s * w, 0.0, -d), v(s * w, h, -d), v(s * w, h, d), v(s * w, 0.0, d), wall, false);
            four(v(-w * 1.2, h * 0.93, s * d * 1.25), v(-w * 1.2, h * 1.75, 0.0), v(w * 1.2, h * 1.75, 0.0), v(w * 1.2, h * 0.93, s * d * 1.25), roof, false);
            // warm light behind the windows
            for i in [-0.5f32, 0.5] {
                let (cx, half) = (i * w, w * 0.18);
                let z = s * (d + 0.004);
                four(v(cx - half, h * 0.35, z), v(cx - half, h * 0.72, z), v(cx + half, h * 0.72, z), v(cx + half, h * 0.35, z), v(1.9, 1.25, 0.55), true);
            }
        }
        for s in [-1.0f32, 1.0] {
            self.triangle(place(v(s * w, h, -d)), place(v(s * w, h * 1.72, 0.0)), place(v(s * w, h, d)), wall, false);
        }
    }

    fn village(&mut self, dice: &mut Dice) {
        let walls = [v(0.90, 0.86, 0.78), v(0.80, 0.34, 0.24), v(0.86, 0.72, 0.46), v(0.42, 0.56, 0.66), v(0.92, 0.90, 0.88)];
        let places = [(1.35f32, -1.05f32, 0.4f32), (1.85, -1.25, -0.3), (2.25, -0.85, 0.9), (1.70, -1.80, 0.1), (1.15, -1.62, 1.2), (2.35, -1.45, -0.7), (0.95, -0.62, -0.2)];
        for (i, (x, z, turn)) in places.into_iter().enumerate() {
            let size = v(dice.between(0.12, 0.17), dice.between(0.12, 0.16), dice.between(0.085, 0.11));
            self.house(x, z, turn, size, walls[i % walls.len()], if i % 2 == 0 { v(0.46, 0.18, 0.13) } else { v(0.26, 0.28, 0.34) });
        }
        // the lighthouse
        let at = v(3.9, island_height(3.9, 1.1) - 0.05, 1.1);
        for i in 0..5 {
            let h = i as f32 * 0.19;
            let r = |k: f32| 0.130 - 0.011 * k;
            self.pillar(at + v(0.0, h, 0.0), (r(i as f32), r(i as f32 + 1.0)), 0.19, 10, if i % 2 == 0 { v(0.95, 0.94, 0.92) } else { v(0.84, 0.16, 0.12) });
        }
        self.pillar(at + v(0.0, 0.95, 0.0), (0.125, 0.125), 0.02, 10, v(0.25, 0.26, 0.30));
        let lamp = self.triangles.len();
        self.pillar(at + v(0.0, 0.97, 0.0), (0.055, 0.055), 0.10, 8, v(4.5, 3.6, 1.8));
        self.triangles[lamp..].iter_mut().for_each(|t| t.glows = true);
        self.cone(at + v(0.0, 1.07, 0.0), 0.095, 0.10, 10, 0.0, v(0.84, 0.16, 0.12));
        // a landing stage in the bay
        let shore = (0..60).map(|i| -1.6 - i as f32 * 0.03).find(|z| island_height(2.28, *z) < 0.10).unwrap_or(-2.4);
        for i in 0..8 {
            self.plank(v(2.28 + i as f32 * 0.03, 0.12, shore + 0.10 - i as f32 * 0.115));
        }
    }

    fn plank(&mut self, at: V) {
        let wood = v(0.50, 0.36, 0.24);
        let (w, d) = (0.10, 0.055);
        self.triangle(at + v(-w, 0.0, -d), at + v(-w, 0.0, d), at + v(w, 0.0, d), wood, false);
        self.triangle(at + v(-w, 0.0, -d), at + v(w, 0.0, d), at + v(w, 0.0, -d), wood, false);
        self.pillar(at + v(-w, -0.4, 0.0), (0.012, 0.012), 0.42, 4, wood * 0.7);
        self.pillar(at + v(w, -0.4, 0.0), (0.012, 0.012), 0.42, 4, wood * 0.7);
    }

    fn waves(&mut self) {
        let first = self.points.len() as u32;
        for j in 0..=SEA {
            for i in 0..=SEA {
                let out = |k: usize| {
                    let t = k as f32 / SEA as f32 * 2.0 - 1.0;
                    // finer near the island, wide open at the edge
                    t * (6.5 + 20.0 * t * t * t * t)
                };
                let odd = |salt: i32| (scatter2(i as i32 + salt, j as i32) - 0.5) * 0.09;
                self.points.push(v(out(i) + odd(0), 0.0, out(j) + odd(700)));
            }
        }
        for j in 0..SEA as u32 {
            for i in 0..SEA as u32 {
                let a = first + j * (SEA as u32 + 1) + i;
                let (b, c, d) = (a + 1, a + SEA as u32 + 1, a + SEA as u32 + 2);
                for corners in if (i + j) % 2 == 0 { [[a, c, b], [b, c, d]] } else { [[a, c, d], [a, d, b]] } {
                    let [p, q, r] = corners.map(|k| self.points[k as usize]);
                    let middle = (p + q + r) * (1.0 / 3.0);
                    let deep = -island_height(middle.x, middle.z);
                    let paint = v(0.40, 0.80, 0.74).mix(v(0.045, 0.31, 0.46), step(0.02, 0.62, deep)).mix(v(0.03, 0.20, 0.38), step(6.0, 16.0, middle.dot(middle).sqrt()));
                    let paint = if deep.abs() < 0.075 { v(0.90, 0.96, 0.95) } else { paint };
                    self.triangles.push(Triangle { corners, paint, glows: false });
                }
            }
        }
    }

    fn sails(&mut self) {
        let wood = v(0.55, 0.30, 0.16);
        let white = v(0.97, 0.95, 0.90);
        let (bow, stern) = (v(0.0, 0.11, 0.34), v(0.0, 0.10, -0.26));
        for s in [-1.0f32, 1.0] {
            let (side, keel) = (v(s * 0.11, 0.10, 0.0), v(0.0, -0.05, 0.0));
            self.triangle(bow, side, keel, wood, false);
            self.triangle(side, stern, keel, wood * 0.9, false);
            self.triangle(bow, side, stern, wood * 1.25, false);
        }
        self.triangle(v(0.0, 0.16, 0.03), v(0.0, 0.78, 0.02), v(0.05, 0.17, -0.30), white, false);
        self.triangle(v(0.0, 0.16, 0.06), v(0.0, 0.66, 0.04), v(0.04, 0.17, 0.32), v(0.90, 0.24, 0.18), false);
    }

    fn sky(&mut self, dice: &mut Dice) {
        for _ in 0..9 {
            let before = self.points.len();
            let at = v(dice.between(-11.0, 11.0), dice.between(4.2, 5.8), dice.between(-8.0, 9.0));
            let size = dice.between(0.65, 1.25);
            for part in 0..5 {
                let shift = v((part as f32 - 2.0) * 0.52 * size, dice.between(-0.10, 0.16) * size, dice.between(-0.26, 0.26) * size);
                let r = size * [0.36, 0.52, 0.66, 0.50, 0.34][part];
                self.lump(at + shift, v(r, r * 0.62, r * 0.85), true, 0.10, v(1.0, 1.0, 1.0), dice);
            }
            self.cloud_drift.extend(std::iter::repeat(dice.between(0.10, 0.22)).take(self.points.len() - before));
        }
    }

    /// Brings everything that moves to its place at this moment.
    fn move_on(&self, points: &mut Vec<V>, time: f32) {
        if points.len() != self.points.len() {
            points.clone_from(&self.points);
        }
        points[self.sea..].copy_from_slice(&self.points[self.sea..]);
        for p in &mut points[self.sea..self.boat] {
            let calm = 0.35 + 0.65 * step(4.0, 8.0, (p.x * p.x + p.z * p.z).sqrt());
            p.y = calm * (0.045 * (p.x * 1.3 + time * 1.5).sin() + 0.040 * (p.z * 1.7 - time * 1.25).sin() + 0.030 * ((p.x + p.z) * 2.6 + time * 2.1).sin());
        }
        // the boat sails round the island
        let a = -time * 0.16 - 0.9;
        let at = v(6.9 * a.cos(), 0.015 + 0.02 * (time * 1.8).sin(), 6.4 * a.sin());
        let (course, heel) = (-a, 0.13 * (time * 1.1).sin() + 0.1);
        for p in &mut points[self.boat..self.clouds] {
            let q = v(p.x * heel.cos() - p.y * heel.sin(), p.x * heel.sin() + p.y * heel.cos(), -p.z);
            *p = at + v(q.x * course.cos() - q.z * course.sin(), q.y, q.x * course.sin() + q.z * course.cos());
        }
        for (p, drift) in points[self.clouds..].iter_mut().zip(&self.cloud_drift) {
            p.x += time * drift;
        }
    }

    fn background(d: V) -> V {
        let h = d.y;
        let s = d.dot(DAY_SUN).max(0.0);
        let c = v(1.05, 0.80, 0.60).mix(v(0.36, 0.62, 0.92), step(-0.06, 0.20, h)).mix(v(0.12, 0.33, 0.74), step(0.14, 0.8, h));
        c + v(1.0, 0.86, 0.60) * (s.powi(16) * 0.35 + s.powi(400) * 3.0)
    }

    /// One picture of the moment `time`, and the triangles that went into it (shadows and picture).
    fn draw(&self, time: f32, crew: &Crew) -> (Vec<u8>, u64) {
        const PART: usize = 1024;
        let mut work = self.work.lock().unwrap_or_else(|e| e.into_inner());
        let Work { points, corners, ready, nearest, colours } = &mut *work;
        self.move_on(points, time);
        let points = &*points;
        let turn = 2.5 + time * 0.17;
        let far = 10.2 - 2.0 * (time * 0.30).sin();
        let camera = Camera::new(v(far * turn.sin(), 2.9 + 1.2 * (time * 0.27).sin(), far * turn.cos()), v(0.0, 1.30, 0.0), 0.36);
        let (fine_w, fine_h) = FINE;

        // ---- where the points are for the sun and for the eye ----
        let side = v(0.0, 1.0, 0.0).cross(DAY_SUN).unit();
        let over = DAY_SUN.cross(side);
        const REACH: f32 = 9.5;
        let zoom = fine_h as f32 * 0.5 / camera.tangent;
        corners.resize(points.len(), Corner::default());
        parts(crew, corners, PART, |first, some| {
            for (corner, p) in some.iter_mut().zip(&points[first..]) {
                let shade = v((p.dot(side) / REACH * 0.5 + 0.5) * SHADE as f32, (p.dot(over) / REACH * 0.5 + 0.5) * SHADE as f32, p.dot(DAY_SUN));
                let q = *p - camera.eye;
                let far = q.dot(camera.ahead);
                // behind the eye: left out later
                let w = if far < 0.2 { 0.0 } else { 1.0 / far };
                *corner = Corner { x: fine_w as f32 * 0.5 + q.dot(camera.right) * w * zoom, y: fine_h as f32 * 0.5 - q.dot(camera.up) * w * zoom, w, shade };
            }
        });
        let corners = &*corners;

        // ---- the light on every triangle: it has one colour in the sun and one in the shade ----
        ready.resize(self.triangles.len(), Ready::default());
        parts(crew, ready, PART, |first, some| {
            for (ready, t) in some.iter_mut().zip(&self.triangles[first..]) {
                *ready = self.light(t, points, corners, camera.eye);
            }
        });
        let ready = &*ready;

        // ---- shadows: how near to the sun the first surface is ----
        let bands = crew.count() * 3;
        nearest.resize(SHADE * SHADE, 0.0);
        fill(crew, nearest, SHADE, bands, |top, bottom, depth| {
            depth.fill(f32::MIN);
            for (t, ready) in self.triangles.iter().zip(ready) {
                if ready.shade_rows.0 >= bottom as f32 || ready.shade_rows.1 < top as f32 {
                    continue;
                }
                let [a, b, c] = t.corners.map(|i| corners[i as usize].shade);
                spans(a, b, c, SHADE, top, bottom, |x, y, wa, wb, wc| {
                    let near = wa * a.z + wb * b.z + wc * c.z;
                    let place = &mut depth[(y - top) * SHADE + x];
                    if near > *place {
                        *place = near;
                    }
                });
            }
        });
        let nearest = &*nearest;

        // ---- the picture ----
        colours.resize(fine_w * fine_h, (0.0, V::default()));
        fill(crew, colours, fine_w, bands, |top, bottom, target| {
            target.fill((0.0, V::default()));
            for (t, ready) in self.triangles.iter().zip(ready) {
                if ready.rows.0 >= bottom as f32 || ready.rows.1 < top as f32 {
                    continue;
                }
                let [a, b, c] = t.corners.map(|i| corners[i as usize]);
                // divided by the distance everything changes evenly across the screen
                let (sa, sb, sc) = (a.shade * a.w, b.shade * b.w, c.shade * c.w);
                let Ready { open, closed, .. } = *ready;
                spans(v(a.x, a.y, 0.0), v(b.x, b.y, 0.0), v(c.x, c.y, 0.0), fine_w, top, bottom, |x, y, wa, wb, wc| {
                    let w = wa * a.w + wb * b.w + wc * c.w;
                    let place = &mut target[(y - top) * fine_w + x];
                    if w <= place.0 {
                        return;
                    }
                    let s = (sa * wa + sb * wb + sc * wc) * (1.0 / w);
                    let (sx, sy) = (s.x as isize, s.y as isize);
                    let mut lit = 1.0;
                    if sx > 0 && sy > 0 && sx < SHADE as isize - 1 && sy < SHADE as isize - 1 {
                        // four neighbours, mixed by where the point lies between them
                        let (fx, fy) = (s.x - sx as f32, s.y - sy as f32);
                        let at = sy as usize * SHADE + sx as usize;
                        let free = |i: usize| if nearest[i] > s.z + 0.035 { 0.0 } else { 1.0 };
                        let top = free(at) * (1.0 - fx) + free(at + 1) * fx;
                        let low = free(at + SHADE) * (1.0 - fx) + free(at + SHADE + 1) * fx;
                        lit = top * (1.0 - fy) + low * fy;
                    }
                    *place = (w, closed.mix(open, lit));
                });
            }
        });
        let colours = &*colours;

        // ---- four points become one ----
        let mut picture = vec![0u8; WIDTH * HEIGHT * 4];
        rows(crew, &mut picture, WIDTH * 4, |y, row| {
            for x in 0..WIDTH {
                let mut sum = V::default();
                let mut sky = None;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (w, c) = colours[(y * 2 + dy) * fine_w + x * 2 + dx];
                    sum = sum + if w > 0.0 { c } else { *sky.get_or_insert_with(|| Island::background(camera.ray((x as f32 + 0.5) / WIDTH as f32, (y as f32 + 0.5) / HEIGHT as f32))) };
                }
                let [r, g, b] = develop(sum * 0.165);
                row[x * 4..x * 4 + 4].copy_from_slice(&[r, g, b, 255]);
            }
        });
        (picture, self.triangles.len() as u64 * 2)
    }

    fn light(&self, t: &Triangle, points: &[V], corners: &[Corner], eye: V) -> Ready {
        const OUTSIDE: (f32, f32) = (f32::MAX, f32::MIN);
        let span = |y: [f32; 3]| (y[0].min(y[1]).min(y[2]), y[0].max(y[1]).max(y[2]));
        let [a, b, c] = t.corners.map(|i| corners[i as usize]);
        let water = (self.sea..self.boat).contains(&(t.corners[0] as usize));
        let shade_rows = if t.glows || water { OUTSIDE } else { span([a.shade.y, b.shade.y, c.shade.y]) };
        if a.w == 0.0 || b.w == 0.0 || c.w == 0.0 {
            return Ready { shade_rows, rows: OUTSIDE, ..Ready::default() };
        }
        let rows = span([a.y, b.y, c.y]);
        let [p, q, r] = t.corners.map(|i| points[i as usize]);
        let middle = (p + q + r) * (1.0 / 3.0);
        let view = middle - eye;
        let distance = view.dot(view).sqrt();
        let mut n = (q - p).cross(r - p).unit();
        if n.dot(view) > 0.0 {
            n = -n;
        }
        let facing = n.dot(DAY_SUN).max(0.0);
        let around = v(0.30, 0.27, 0.30).mix(v(0.44, 0.58, 0.82), n.y * 0.5 + 0.5) * 0.78;
        let sun = v(1.0, 0.86, 0.66) * 1.75;
        let (mut open, mut closed) = if t.glows { (t.paint, t.paint) } else { (t.paint * (sun * facing + around), t.paint * around) };
        if water {
            let d = view * (1.0 / distance);
            let mirrored = d.reflect(n);
            let graze = 0.05 + 0.80 * (1.0 - (-d.dot(n)).clamp(0.0, 1.0)).powi(4);
            let seen = Island::background(v(mirrored.x, mirrored.y.abs(), mirrored.z));
            open = open.mix(seen, graze) + v(1.0, 0.86, 0.60) * (mirrored.dot(DAY_SUN).max(0.0).powi(48) * 1.6);
            closed = closed.mix(seen, graze * 0.8);
        }
        let haze = 1.0 - (-(distance * 0.030).powi(3)).exp();
        let air = v(0.86, 0.74, 0.66);
        Ready { shade_rows, rows, open: open.mix(air, haze), closed: closed.mix(air, haze) }
    }
}

/// Does something with every piece of a list, on all threads. `work` gets the place of the first one.
fn parts<T: Send>(crew: &Crew, list: &mut [T], size: usize, work: impl Fn(usize, &mut [T]) + Sync) {
    let next = AtomicUsize::new(0);
    // one lock for each piece: nobody ever waits for it
    let pieces: Vec<Mutex<&mut [T]>> = list.chunks_mut(size).map(Mutex::new).collect();
    crew.all(&|| loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        let Some(piece) = pieces.get(i) else { break };
        if let Ok(mut piece) = piece.lock() {
            work(i * size, &mut piece);
        }
    });
}

/// Splits the target into bands of rows; every thread takes one after the other and fills it with
/// what `paint(first row, row after the last, band)` puts there.
fn fill<T: Send>(crew: &Crew, target: &mut [T], width: usize, bands: usize, paint: impl Fn(usize, usize, &mut [T]) + Sync) {
    let height = target.len() / width;
    let each = height.div_ceil(bands.max(1));
    parts(crew, target, width * each, |first, part| paint(first / width, first / width + part.len() / width, part));
}

/// Calls `point` for every point of the triangle between two rows, with the weights of its corners.
fn spans(a: V, b: V, c: V, width: usize, top: usize, bottom: usize, mut point: impl FnMut(usize, usize, f32, f32, f32)) {
    let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    if area.abs() < 1e-6 {
        return;
    }
    let (first, last) = ((a.y.min(b.y).min(c.y) - 0.5).ceil().max(top as f32), (a.y.max(b.y).max(c.y) - 0.5).floor().min(bottom as f32 - 1.0));
    if first > last {
        return;
    }
    let inv = 1.0 / area;
    // how the weights change from point to point
    let (ax, bx) = ((b.y - c.y) * inv, (c.y - a.y) * inv);
    let (ay, by) = ((c.x - b.x) * inv, (a.x - c.x) * inv);
    let (left, right) = ((a.x.min(b.x).min(c.x) - 0.5).ceil().max(0.0), (a.x.max(b.x).max(c.x) - 0.5).floor().min(width as f32 - 1.0));
    for y in first as usize..=last as usize {
        let py = y as f32 + 0.5;
        let start_a = (left + 0.5 - c.x) * ax + (py - c.y) * ay;
        let start_b = (left + 0.5 - c.x) * bx + (py - c.y) * by;
        // the part of the row in which all three weights are positive
        let (mut from, mut to) = (0.0f32, right - left);
        for (start, change) in [(start_a, ax), (start_b, bx), (1.0 - start_a - start_b, -ax - bx)] {
            if change > 1e-12 {
                from = from.max(-start / change);
            } else if change < -1e-12 {
                to = to.min(-start / change);
            } else if start < 0.0 {
                to = -1.0;
            }
        }
        if from > to {
            continue;
        }
        let (from, to) = (from.ceil(), to.floor());
        let mut k = from;
        while k <= to {
            let (wa, wb) = (start_a + k * ax, start_b + k * bx);
            point((left + k) as usize, y, wa, wb, 1.0 - wa - wb);
            k += 1.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_finds_the_same_ball_as_a_search_through_all() {
        let flower = Flower::new();
        assert!(flower.balls.len() > 700, "{}", flower.balls.len());
        let mut dice = Dice(5);
        let mut hits = 0;
        for _ in 0..600 {
            let o = v(dice.between(-6.0, 6.0), dice.between(0.1, 4.0), dice.between(-6.0, 6.0));
            let d = (v(dice.between(-1.0, 1.0), dice.between(0.0, 2.0), dice.between(-1.0, 1.0)) - o).unit();
            let mut best: Option<(f32, usize)> = None;
            for (i, ball) in flower.balls.iter().enumerate() {
                let c = o - ball.at;
                let b = c.dot(d);
                let near = c - d * b;
                let e = ball.r * ball.r - near.dot(near);
                let t = -b - e.max(0.0).sqrt();
                if e > 0.0 && t > 1e-4 && best.is_none_or(|(old, _)| t < old) {
                    best = Some((t, i));
                }
            }
            let found = flower.hit(o, d, false);
            assert_eq!(found.map(|f| f.1), best.map(|f| f.1));
            assert_eq!(flower.hit(o, d, true).is_some(), best.is_some());
            hits += usize::from(found.is_some());
        }
        assert!(hits > 200, "{hits}");
    }

    #[test]
    fn every_ray_ends_in_some_light() {
        let flower = Flower::new();
        let mut dice = Dice(77);
        let mut worst = Vec::new();
        for _ in 0..40_000 {
            let camera = Camera::new(v(4.0, 1.4, 1.2), v(0.0, 1.05, 0.0), 0.42);
            let d = camera.ray(dice.roll(), dice.roll());
            let c = flower.follow(camera.eye, d, &mut 0);
            if !(c.x.is_finite() && c.y.is_finite() && c.z.is_finite()) || c.x + c.y + c.z < 0.002 {
                worst.push((d, c));
            }
        }
        assert!(worst.len() < 60, "{} dark or broken, such as {:?}", worst.len(), &worst[..worst.len().min(3)]);
    }

    #[test]
    fn a_triangle_covers_its_points_once() {
        // two triangles make a rectangle: every point inside belongs to exactly one of them
        let (a, b, c, d) = (v(2.0, 3.0, 0.0), v(40.0, 3.0, 0.0), v(40.0, 27.0, 0.0), v(2.0, 27.0, 0.0));
        let mut seen = vec![0u8; 64 * 32];
        for (p, q, r) in [(a, b, c), (a, c, d)] {
            spans(p, q, r, 64, 0, 32, |x, y, wa, wb, wc| {
                assert!((wa + wb + wc - 1.0).abs() < 1e-4 && wa > -1e-3 && wb > -1e-3 && wc > -1e-3);
                seen[y * 64 + x] += 1;
            });
        }
        let inside = |x: usize, y: usize| (2..40).contains(&x) && (3..27).contains(&y);
        let wrong = (0..32).flat_map(|y| (0..64).map(move |x| (x, y))).filter(|(x, y)| (seen[y * 64 + x] == 1) != inside(*x, *y)).count();
        assert!(wrong <= 2, "{wrong} points missed or hit twice");
    }

    #[test]
    fn everybody_works_in_every_round() {
        let crew = Crew::new(4);
        assert_eq!(crew.count(), 4);
        for round in 1..200u64 {
            let sum = AtomicU64::new(0);
            crew.all(&|| {
                sum.fetch_add(round, Ordering::Relaxed);
            });
            assert_eq!(sum.into_inner(), round * 4);
        }
        assert_eq!(Crew::new(1).count(), 1);
    }

    #[test]
    fn bands_cover_everything() {
        let mut target = vec![0u32; 10 * 23];
        fill(&Crew::new(3), &mut target, 10, 4, |top, bottom, band| {
            assert_eq!(band.len(), (bottom - top) * 10);
            band.iter_mut().for_each(|p| *p += 1);
        });
        assert!(target.iter().all(|p| *p == 1), "{target:?}");
    }

    /// Writes pictures of both scenes to `PULSE_SCENE_FOLDER`.
    #[test]
    #[ignore]
    fn live_cpu_scenes() {
        let folder = std::path::PathBuf::from(std::env::var("PULSE_SCENE_FOLDER").expect("PULSE_SCENE_FOLDER"));
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let save = |name: &str, picture: &[u8], (width, height): (usize, usize)| {
            image::save_buffer(folder.join(name), picture, width as u32, height as u32, image::ColorType::Rgba8).expect("saved");
        };
        let crew = Crew::new(threads);
        let begun = std::time::Instant::now();
        let (flower, island) = (Flower::new(), Island::new());
        eprintln!("made in {:.0} ms: {} balls, {} triangles", begun.elapsed().as_secs_f64() * 1000.0, flower.balls.len(), island.count());
        for time in [0.0f32, 3.0, 9.0] {
            let begun = std::time::Instant::now();
            let (picture, rays) = flower.draw(time, &crew);
            let spent = begun.elapsed().as_secs_f64();
            eprintln!("flower {time}: {:.0} ms, {:.1} M rays/s", spent * 1000.0, rays as f64 / spent / 1e6);
            save(&format!("flower-{time}.png"), &picture, FLOWER);
            let begun = std::time::Instant::now();
            let (picture, triangles) = island.draw(time, &crew);
            let spent = begun.elapsed().as_secs_f64();
            eprintln!("island {time}: {:.0} ms, {:.1} M triangles/s", spent * 1000.0, triangles as f64 / spent / 1e6);
            save(&format!("island-{time}.png"), &picture, (WIDTH, HEIGHT));
        }
    }
}
