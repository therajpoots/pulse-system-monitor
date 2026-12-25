//! Paints the world at night: sea, land with its climates and hills, ice, borders, and the lights of its
//! cities. From the shapes of Natural Earth (public domain, see assets/make_map.py), for any part of the
//! world and any size, so it stays sharp when somebody looks closer.

use std::sync::{Arc, Mutex, PoisonError, Weak};

use egui::{Color32, ColorImage};

use crate::geo::{unpack, Reader};

static PACKED: &[u8] = include_bytes!("../assets/world.bin");

/// The map in units of its width: 0 at 180 degrees west, 1 at 180 degrees east. The poles are drawn less
/// far apart than sailors have it (after Miller), as on most maps in the news.
pub fn place(lat: f32, lon: f32) -> [f32; 2] {
    let up = 1.25 * (std::f32::consts::FRAC_PI_4 + 0.4 * lat.clamp(-89.0, 89.0).to_radians()).tan().ln();
    [lon / 360.0 + 0.5, 0.5 - up / std::f32::consts::TAU]
}

/// Latitude and longitude of a point of the map.
pub fn unplace([x, y]: [f32; 2]) -> (f32, f32) {
    let up = (0.5 - y) * std::f32::consts::TAU;
    let lat = 2.5 * ((0.8 * up).exp().atan() - std::f32::consts::FRAC_PI_4);
    (lat.to_degrees(), (x - 0.5) * 360.0)
}

struct Light {
    at: [f32; 2],
    /// 0..15 by the number of people.
    strength: u8,
}

pub struct World {
    shores: Vec<Vec<[f32; 2]>>,
    lakes: Vec<Vec<[f32; 2]>>,
    borders: Vec<Vec<[f32; 2]>>,
    lights: Vec<Light>,
}

/// Unfolded while somebody holds it, and gone afterwards.
pub fn world() -> Arc<World> {
    static OPEN: Mutex<Weak<World>> = Mutex::new(Weak::new());
    let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    open.upgrade().unwrap_or_else(|| {
        let world = Arc::new(World::read(&unpack(PACKED)));
        *open = Arc::downgrade(&world);
        world
    })
}

impl World {
    fn read(data: &[u8]) -> World {
        let mut from = Reader::new(data);
        let mut lines = || -> Vec<Vec<[f32; 2]>> {
            (0..from.number())
                .map(|_| {
                    let (mut x, mut y) = (0i64, 0i64);
                    (0..from.number())
                        .map(|_| {
                            x += from.signed();
                            y += from.signed();
                            place(y as f32 / 100.0, x as f32 / 100.0)
                        })
                        .collect()
                })
                .collect()
        };
        let (shores, lakes, borders) = (lines(), lines(), lines());
        let mut x = -18_000i64;
        let lights = (0..from.number())
            .map(|_| {
                x += from.number() as i64;
                Light { at: place(from.degrees(), x as f32 / 100.0), strength: from.small() }
            })
            .collect();
        World { shores, lakes, borders, lights }
    }
}

/// The part of the world that is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    /// The point in the middle.
    pub middle: [f32; 2],
    /// Pixels from one end of the world to the other.
    pub width: f32,
}

impl Window {
    /// Where a point of the map lies in a picture of this size.
    pub fn pixel(&self, at: [f32; 2], size: [f32; 2]) -> [f32; 2] {
        [(at[0] - self.middle[0]) * self.width + size[0] / 2.0, (at[1] - self.middle[1]) * self.width + size[1] / 2.0]
    }

    /// The first pixel of a picture of this size, counted from the north-western corner of the world.
    pub fn corner(&self, size: [f32; 2]) -> [f32; 2] {
        std::array::from_fn(|i| (self.middle[i] * self.width - size[i] / 2.0).round())
    }

    pub fn point(&self, pixel: [f32; 2], size: [f32; 2]) -> [f32; 2] {
        [(pixel[0] - size[0] / 2.0) / self.width + self.middle[0], (pixel[1] - size[1] / 2.0) / self.width + self.middle[1]]
    }
}

type Rgb = [f32; 3];

fn mix(a: Rgb, b: Rgb, share: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * share)
}

/// A number between 0 and 1 for a corner of a grid, always the same one.
fn chance(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed.wrapping_mul(0xC2B2_AE3D);
    h = (h ^ (h >> 15)).wrapping_mul(0x2545_F491);
    h = (h ^ (h >> 13)).wrapping_mul(0x9E37_79B1);
    (h ^ (h >> 16)) as f32 / u32::MAX as f32
}

/// Soft hills between the corners of the grid.
fn hills(x: f32, y: f32, seed: u32) -> f32 {
    let (left, top) = (x.floor(), y.floor());
    let soft = |t: f32| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (soft(x - left), soft(y - top));
    let corner = |dx: i32, dy: i32| chance(left as i32 + dx, top as i32 + dy, seed);
    let above = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * fx;
    let below = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * fx;
    above + (below - above) * fy
}

/// Hills on hills, around 0.
fn relief(x: f32, y: f32, finer: u32) -> f32 {
    let (mut sum, mut size, mut step) = (0.0, 0.5, 26.0);
    for octave in 0..4 + finer {
        sum += (hills(x * step, y * step, octave) - 0.5) * size;
        size *= 0.55;
        step *= 2.1;
    }
    sum
}

/// How much of each pixel lies inside of closed lines, 0..1.
fn cover(lines: &[Vec<[f32; 2]>], window: &Window, size: [usize; 2]) -> Vec<f32> {
    /// Rows looked at in each pixel.
    const FINE: usize = 3;
    let [wide, high] = size;
    let whole = size.map(|side| side as f32);
    let mut crossings: Vec<Vec<f32>> = vec![Vec::new(); high * FINE];
    for ring in lines {
        let points: Vec<[f32; 2]> = ring.iter().map(|at| window.pixel(*at, whole)).collect();
        let (low, high_y) = points.iter().fold((f32::MAX, f32::MIN), |(low, high), at| (low.min(at[1]), high.max(at[1])));
        let left = points.iter().map(|at| at[0]).fold(f32::MAX, f32::min);
        if high_y < 0.0 || low > whole[1] || left > whole[0] {
            continue;
        }
        for (i, a) in points.iter().enumerate() {
            let b = points[(i + 1) % points.len()];
            let (from, to) = if a[1] < b[1] { (*a, b) } else { (b, *a) };
            let row = |y: f32| (y * FINE as f32 - 0.5).ceil().clamp(0.0, (high * FINE) as f32) as usize;
            for (number, crossed) in crossings.iter_mut().enumerate().take(row(to[1])).skip(row(from[1])) {
                let y = (number as f32 + 0.5) / FINE as f32;
                crossed.push(from[0] + (to[0] - from[0]) * (y - from[1]) / (to[1] - from[1]));
            }
        }
    }
    let mut out = vec![0.0f32; wide * high];
    for (number, crossed) in crossings.iter_mut().enumerate() {
        crossed.sort_by(f32::total_cmp);
        let row = &mut out[number / FINE * wide..][..wide];
        for pair in crossed.chunks_exact(2) {
            let (from, to) = (pair[0].clamp(0.0, whole[0]), pair[1].clamp(0.0, whole[0]));
            if to <= from {
                continue;
            }
            let (first, last) = (from as usize, (to.ceil() as usize).min(wide));
            for (x, share) in row.iter_mut().enumerate().take(last).skip(first) {
                *share += (to.min(x as f32 + 1.0) - from.max(x as f32)) / FINE as f32;
            }
        }
    }
    out
}

/// Every value becomes the average of the ones around it, twice.
fn blur(values: &[f32], [wide, high]: [usize; 2], reach: usize) -> Vec<f32> {
    let line = |from: &dyn Fn(usize) -> f32, count: usize, put: &mut dyn FnMut(usize, f32)| {
        let span = (2 * reach + 1) as f32;
        let at = |i: isize| from(i.clamp(0, count as isize - 1) as usize);
        let mut sum: f32 = (-(reach as isize)..=reach as isize).map(at).sum();
        for i in 0..count as isize {
            put(i as usize, sum / span);
            sum += at(i + reach as isize + 1) - at(i - reach as isize);
        }
    };
    let mut now = values.to_vec();
    let mut next = vec![0.0; values.len()];
    for _ in 0..2 {
        for y in 0..high {
            line(&|x| now[y * wide + x], wide, &mut |x, value| next[y * wide + x] = value);
        }
        for x in 0..wide {
            line(&|y| next[y * wide + x], high, &mut |y, value| now[y * wide + x] = value);
        }
    }
    now
}

/// Colours of the land by how far it is from the equator: forest, desert, steppe, taiga, ice.
fn climate(lat: f32, dark: bool) -> Rgb {
    const NIGHT: [(f32, Rgb); 7] = [
        (0.0, [30.0, 46.0, 42.0]),
        (13.0, [42.0, 48.0, 44.0]),
        (25.0, [62.0, 55.0, 50.0]),
        (40.0, [50.0, 54.0, 55.0]),
        (56.0, [50.0, 60.0, 64.0]),
        (67.0, [104.0, 112.0, 120.0]),
        (76.0, [150.0, 158.0, 168.0]),
    ];
    const DAY: [(f32, Rgb); 7] = [
        (0.0, [206.0, 224.0, 208.0]),
        (13.0, [220.0, 228.0, 208.0]),
        (25.0, [238.0, 230.0, 212.0]),
        (40.0, [228.0, 232.0, 222.0]),
        (56.0, [222.0, 230.0, 226.0]),
        (67.0, [240.0, 244.0, 247.0]),
        (76.0, [252.0, 253.0, 255.0]),
    ];
    let table = if dark { &NIGHT } else { &DAY };
    let lat = lat.abs();
    let after = table.iter().position(|(limit, _)| lat < *limit).unwrap_or(table.len() - 1).max(1);
    let ((from, a), (to, b)) = (table[after - 1], table[after]);
    mix(a, b, ((lat - from) / (to - from)).clamp(0.0, 1.0))
}

/// Paints a part of the world.
pub fn paint(world: &World, window: &Window, size: [usize; 2], dark: bool) -> ColorImage {
    let [wide, high] = size.map(|side| side.max(1));
    let size = [wide, high];
    let whole = [wide as f32, high as f32];
    let mut land = cover(&world.shores, window, size);
    for (land, lake) in land.iter_mut().zip(cover(&world.lakes, window, size)) {
        *land = (*land - lake).clamp(0.0, 1.0);
    }
    // the sea is lighter near the coast, the land darker
    let scale = window.width / 1600.0;
    let near = blur(&land, size, ((5.0 * scale) as usize).clamp(2, 24));
    let finer = scale.log2().clamp(0.0, 3.0) as u32;
    let (deep, shallow, grid): (Rgb, Rgb, f32) = if dark { ([9.0, 15.0, 28.0], [24.0, 44.0, 72.0], 5.0) } else { ([205.0, 219.0, 235.0], [228.0, 237.0, 246.0], -7.0) };
    let mut light = vec![[0.0f32; 3]; wide * high];

    let threads = std::thread::available_parallelism().map_or(1, |count| count.get().div_ceil(2).min(4));
    let rows = high.div_ceil(threads);
    std::thread::scope(|scope| {
        for (band, part) in light.chunks_mut(rows * wide).enumerate() {
            let (land, near) = (&land, &near);
            scope.spawn(move || {
                for (i, pixel) in part.iter_mut().enumerate() {
                    let at = band * rows * wide + i;
                    let (px, py) = ((at % wide) as f32 + 0.5, (at / wide) as f32 + 0.5);
                    let point = window.point([px, py], whole);
                    let (lat, lon) = unplace(point);
                    let mut color = mix(deep, shallow, (near[at] * 1.6).clamp(0.0, 1.0).powf(1.4));
                    // a fine net every 15 degrees
                    let line = |degrees: f32, span: f32| ((degrees / 15.0).round() * 15.0 - degrees).abs() * span < 0.55;
                    if line(lon, window.width / 360.0) || line(lat, window.width / 360.0) {
                        color = color.map(|part| part + grid);
                    }
                    if land[at] > 0.0 {
                        let here = relief(point[0], point[1], finer);
                        let slope = here - relief(point[0] - 0.0016, point[1] - 0.0016, finer);
                        // ice begins and ends at no exact line
                        let mut ground = climate(lat.abs() + here * 16.0 + if greenland(lat, lon) { 14.0 } else { 0.0 }, dark);
                        let shade = if dark { 1.0 + here * 0.75 + slope * 3.2 } else { 1.0 + here * 0.10 + slope * 0.55 };
                        let shore = if dark { 0.80 + 0.20 * near[at] } else { 1.0 };
                        ground = ground.map(|part| part * shade.clamp(0.45, 1.7) * shore);
                        color = mix(color, ground, land[at].min(1.0));
                    }
                    *pixel = color;
                }
            });
        }
    });

    borders(world, window, size, dark, &mut light);
    lights(world, window, size, dark, &land, &mut light);
    let pixels = light.iter().map(|[r, g, b]| Color32::from_rgb(r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8)).collect();
    ColorImage { size, pixels }
}

fn greenland(lat: f32, lon: f32) -> bool {
    (59.0..84.0).contains(&lat) && (-73.0..-11.0).contains(&lon) && lon > -73.0 + (76.0 - lat).max(0.0) * 1.1
}

/// Borders and coasts as thin lines, a point at every pixel along the way.
fn borders(world: &World, window: &Window, [wide, high]: [usize; 2], dark: bool, light: &mut [Rgb]) {
    let whole = [wide as f32, high as f32];
    let (coast, border): (Rgb, Rgb) = if dark { ([120.0, 140.0, 165.0], [150.0, 160.0, 175.0]) } else { ([120.0, 140.0, 165.0], [120.0, 128.0, 140.0]) };
    let mut draw = |line: &[[f32; 2]], closed: bool, color: Rgb, strength: f32| {
        let count = line.len() - usize::from(!closed);
        for i in 0..count {
            let (a, b) = (window.pixel(line[i], whole), window.pixel(line[(i + 1) % line.len()], whole));
            let steps = (b[0] - a[0]).abs().max((b[1] - a[1]).abs()).ceil().min(4000.0);
            if a[0].max(b[0]) < 0.0 || a[0].min(b[0]) > whole[0] || a[1].max(b[1]) < 0.0 || a[1].min(b[1]) > whole[1] {
                continue;
            }
            for step in 0..steps as usize {
                let part = step as f32 / steps;
                let (x, y) = (a[0] + (b[0] - a[0]) * part, a[1] + (b[1] - a[1]) * part);
                if x >= 0.0 && y >= 0.0 && x < whole[0] && y < whole[1] {
                    let pixel = &mut light[y as usize * wide + x as usize];
                    *pixel = mix(*pixel, color, strength);
                }
            }
        }
    };
    let clear = (window.width / 3000.0).clamp(0.45, 1.0);
    world.borders.iter().filter(|line| line.len() > 1).for_each(|line| draw(line, false, border, 0.20 * clear));
    world.shores.iter().chain(&world.lakes).filter(|line| line.len() > 2).for_each(|line| draw(line, true, coast, 0.34 * clear));
}

/// The lights of the cities, with smaller ones around the large.
fn lights(world: &World, window: &Window, [wide, high]: [usize; 2], dark: bool, land: &[f32], light: &mut [Rgb]) {
    let whole = [wide as f32, high as f32];
    let glow: Rgb = if dark { [255.0, 206.0, 118.0] } else { [232.0, 132.0, 28.0] };
    let scale = (window.width / 1600.0).max(0.35).sqrt();
    let mut shine = |x: f32, y: f32, reach: f32, strength: f32, only_land: bool| {
        let far = (reach * 2.6).max(1.0);
        if x < -far || y < -far || x > whole[0] + far || y > whole[1] + far {
            return;
        }
        let here = |x: f32, y: f32| y.clamp(0.0, whole[1] - 1.0) as usize * wide + x.clamp(0.0, whole[0] - 1.0) as usize;
        if only_land && land[here(x, y)] < 0.5 {
            return;
        }
        for py in (y - far).max(0.0) as usize..((y + far) as usize + 1).min(high) {
            for px in (x - far).max(0.0) as usize..((x + far) as usize + 1).min(wide) {
                let (dx, dy) = (px as f32 + 0.5 - x, py as f32 + 0.5 - y);
                let part = strength * (-(dx * dx + dy * dy) / (reach * reach)).exp();
                if part > 0.01 {
                    let pixel = &mut light[py * wide + px];
                    // light adds up in the dark; on paper the ink covers
                    *pixel = if dark { std::array::from_fn(|i| pixel[i] + (glow[i] - pixel[i] * 0.35) * part) } else { mix(*pixel, glow, (part * 0.75).min(1.0)) };
                }
            }
        }
    };
    for (number, city) in world.lights.iter().enumerate() {
        let [x, y] = window.pixel(city.at, whole);
        if x < -80.0 || y < -80.0 || x > whole[0] + 80.0 || y > whole[1] + 80.0 {
            continue;
        }
        let size = city.strength as f32 / 15.0;
        shine(x, y, (0.62 + 1.5 * size * size) * scale, 0.22 + 0.62 * size, false);
        // suburbs and towns around it, always at the same places
        let around = 2 + (size * size * 26.0) as i32;
        let spread = (0.0009 + 0.0042 * size) * window.width;
        for i in 0..around {
            let turn = chance(number as i32, i, 11) * std::f32::consts::TAU;
            let far = spread * (chance(number as i32, i, 12) + chance(number as i32, i, 13)) * 0.8;
            shine(x + turn.cos() * far, y + turn.sin() * far, 0.55 * scale, 0.10 + 0.22 * chance(number as i32, i, 14), true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn everything(width: f32) -> Window {
        Window { middle: [0.5, 0.455], width }
    }

    #[test]
    fn places_and_back() {
        for (lat, lon) in [(0.0, 0.0), (52.5, 13.4), (-33.9, 151.2), (71.0, -156.8)] {
            let (back_lat, back_lon) = unplace(place(lat, lon));
            assert!((back_lat - lat).abs() < 0.01 && (back_lon - lon).abs() < 0.01, "{lat} {lon}: {back_lat} {back_lon}");
        }
        let window = Window { middle: place(48.0, 11.0), width: 9000.0 };
        let there = window.pixel(place(52.5, 13.4), [800.0, 600.0]);
        assert!(there[0] > 400.0 && there[1] < 300.0);
        let back = window.point(there, [800.0, 600.0]);
        assert!((back[0] - place(52.5, 13.4)[0]).abs() < 1e-5);
    }

    #[test]
    fn land_is_land_and_sea_is_sea() {
        let world = world();
        let (window, size) = (everything(720.0), [720, 330]);
        let mut land = cover(&world.shores, &window, size);
        let lakes = cover(&world.lakes, &window, size);
        land.iter_mut().zip(&lakes).for_each(|(land, lake)| *land -= lake);
        let at = |lat: f32, lon: f32| {
            let [x, y] = window.pixel(place(lat, lon), [720.0, 330.0]);
            land[y as usize * 720 + x as usize]
        };
        for (lat, lon) in [(52.0, 20.0), (30.4, 69.3), (39.0, -98.0), (-25.0, 134.0), (-10.0, -55.0), (72.0, -40.0), (0.0, 25.0)] {
            assert!(at(lat, lon) > 0.95, "{lat} {lon} is {}", at(lat, lon));
        }
        for (lat, lon) in [(30.0, -40.0), (0.0, -150.0), (-30.0, 80.0), (42.5, 51.0), (47.7, -87.5)] {
            assert!(at(lat, lon) < 0.05, "{lat} {lon} is {}", at(lat, lon));
        }
        let share = land.iter().sum::<f32>() / land.len() as f32;
        assert!((0.25..0.45).contains(&share), "{share}");
    }

    /// `PULSE_MAPS` names a folder for the pictures.
    #[test]
    fn it_paints_all_of_it() {
        let world = world();
        let begun = std::time::Instant::now();
        let picture = paint(&world, &everything(1000.0), [1000, 450], true);
        println!("painted in {:?}", begun.elapsed());
        assert!(picture.pixels.iter().any(|pixel| pixel.r() > 200 && pixel.b() < 200));
        if let Some(folder) = std::env::var_os("PULSE_MAPS") {
            let folder = std::path::Path::new(&folder);
            let save = |name: &str, picture: &ColorImage| crate::offscreen::save(picture, &folder.join(name)).unwrap();
            save("world-dark.png", &paint(&world, &everything(1600.0), [1600, 720], true));
            save("world-light.png", &paint(&world, &everything(1600.0), [1600, 720], false));
            save("world-europe.png", &paint(&world, &Window { middle: place(48.0, 12.0), width: 6400.0 }, [1000, 640], true));
        }
    }
}
