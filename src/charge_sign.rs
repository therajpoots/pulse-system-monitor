//! The small battery that says what the charging does: next to the clock, in the message on the
//! screen and beside its switch. Its colour is the mode, the symbol on it what happens now.

use egui::{Color32, ColorImage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    /// The limit is reached: the battery rests and the laptop runs from the charger.
    Resting,
    /// Charging up to the limit.
    UpToLimit,
    /// Charging to 100 %.
    ToFull,
    /// Unplugged, with the limit for the next time or without one.
    Unplugged { limited: bool, percent: u8 },
    /// The limit is wanted, but something is in its way.
    Asks,
}

impl Sign {
    /// Red, green, blue.
    pub fn color(self) -> [u8; 3] {
        match self {
            Sign::Resting | Sign::UpToLimit | Sign::Unplugged { limited: true, .. } => [30, 108, 208],
            Sign::ToFull | Sign::Unplugged { limited: false, .. } => [56, 132, 32],
            Sign::Asks => [190, 108, 0],
        }
    }

    /// A square picture: red, green, blue and alpha of each pixel, not premultiplied.
    pub fn pixels(self, size: usize) -> Vec<[u8; 4]> {
        /// Points looked at in each pixel, along each side.
        const FINE: usize = 5;
        let shape = Shape::new(self, size);
        let color = self.color();
        (0..size * size)
            .map(|i| {
                let (mut covered, mut white) = (0u32, 0u32);
                for point in 0..FINE * FINE {
                    let part = |at: usize| (at as f32 + 0.5) / FINE as f32;
                    let (x, y) = ((i % size) as f32 + part(point % FINE), (i / size) as f32 + part(point / FINE));
                    if shape.battery(x, y) {
                        covered += 1;
                        white += shape.symbol(x, y) as u32;
                    }
                }
                let mix = |c: u8| (c as u32 + (255 - c as u32) * white / covered.max(1)) as u8;
                [mix(color[0]), mix(color[1]), mix(color[2]), (covered * 255 / (FINE * FINE) as u32) as u8]
            })
            .collect()
    }

    pub fn picture(self, size: usize) -> ColorImage {
        let pixels = self.pixels(size).into_iter().map(|[r, g, b, a]| Color32::from_rgba_unmultiplied(r, g, b, a)).collect();
        ColorImage { size: [size, size], pixels }
    }
}

/// The battery on a grid of whole pixels, so that it is sharp also in 16 of them.
struct Shape {
    sign: Sign,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    corner: f32,
    size: f32,
}

impl Shape {
    fn new(sign: Sign, size: usize) -> Shape {
        let size = size as f32;
        let top = (0.19 * size).round();
        Shape { sign, left: 0.0, top, right: (0.89 * size).round(), bottom: size - top, corner: 0.13 * size, size }
    }

    fn high(&self) -> f32 {
        self.bottom - self.top
    }

    fn center(&self) -> (f32, f32) {
        ((self.left + self.right) / 2.0, (self.top + self.bottom) / 2.0)
    }

    fn battery(&self, x: f32, y: f32) -> bool {
        let (cx, cy) = self.center();
        let dx = (x - cx).abs() - ((self.right - self.left) / 2.0 - self.corner);
        let dy = (y - cy).abs() - (self.high() / 2.0 - self.corner);
        let body = if dx > 0.0 && dy > 0.0 { dx.hypot(dy) <= self.corner } else { dx.max(dy) <= self.corner };
        let pole = (self.right..=self.right + (0.09 * self.size).max(1.0)).contains(&x) && (y - cy).abs() <= self.high() / 2.0 - (0.28 * self.high()).round();
        body || pole
    }

    /// A width of at least two pixels that can stand in the middle without half pixels.
    fn even(&self, share: f32) -> f32 {
        let wide = (share * self.high()).round().max(2.0);
        if (self.right - self.left - wide) % 2.0 == 0.0 { wide } else { wide + 1.0 }
    }

    fn symbol(&self, x: f32, y: f32) -> bool {
        const BOLT: [(f32, f32); 6] = [(0.13, -0.42), (-0.27, 0.07), (-0.02, 0.07), (-0.13, 0.42), (0.27, -0.07), (0.02, -0.07)];
        let (cx, cy) = self.center();
        let high = self.high();
        let (dx, dy) = ((x - cx).abs(), (y - cy) / high);
        match self.sign {
            // two bars
            Sign::Resting => {
                let gap = self.even(0.2) / 2.0;
                (gap..=gap + (0.17 * high).round().max(2.0)).contains(&dx) && dy.abs() <= 0.27
            }
            Sign::UpToLimit | Sign::ToFull => {
                let corner = |i: usize| (cx + BOLT[i].0 * high, cy + BOLT[i].1 * high);
                (0..BOLT.len()).fold(false, |inside, i| {
                    let ((x1, y1), (x2, y2)) = (corner(i), corner((i + 5) % 6));
                    let crossed = (y1 > y) != (y2 > y) && x < (x2 - x1) * (y - y1) / (y2 - y1) + x1;
                    inside != crossed
                })
            }
            // how full it is
            Sign::Unplugged { percent, .. } => {
                let edge = (0.17 * high).round().max(2.0);
                let room = self.right - self.left - 2.0 * edge;
                let filled = room * percent.min(100) as f32 / 100.0;
                (self.left + edge..=self.left + edge + filled).contains(&x) && (self.top + edge..=self.bottom - edge).contains(&y)
            }
            Sign::Asks => dx <= self.even(0.16) / 2.0 && ((-0.32..=0.08).contains(&dy) || (0.17..=0.32).contains(&dy)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Sign; 6] =
        [Sign::Resting, Sign::UpToLimit, Sign::ToFull, Sign::Unplugged { limited: true, percent: 62 }, Sign::Unplugged { limited: false, percent: 20 }, Sign::Asks];

    #[test]
    fn every_sign_can_be_told_apart() {
        for size in [16, 20, 24, 32, 40, 48] {
            let pictures: Vec<_> = ALL.iter().map(|sign| sign.pixels(size)).collect();
            for (i, picture) in pictures.iter().enumerate() {
                let white = picture.iter().filter(|pixel| pixel[..3].iter().all(|part| *part > 160) && pixel[3] == 255).count();
                let solid = picture.iter().filter(|pixel| pixel[3] == 255).count();
                assert!(white * 25 > solid && white * 2 < solid, "{:?} at {size}: {white} of {solid}", ALL[i]);
                assert_eq!((picture[0][3], picture[size * size / 2 + size / 2][3]), (0, 255));
                assert!(pictures[i + 1..].iter().all(|other| other != picture));
            }
        }
    }

    #[test]
    fn a_fuller_battery_shows_more() {
        let white = |percent| Sign::Unplugged { limited: true, percent }.pixels(24).iter().filter(|pixel| pixel[..3] == [255; 3]).count();
        let steps: Vec<usize> = [0, 25, 50, 75, 100].map(white).to_vec();
        assert!(steps[0] == 0 && steps.windows(2).all(|pair| pair[0] < pair[1]), "{steps:?}");
    }
}
