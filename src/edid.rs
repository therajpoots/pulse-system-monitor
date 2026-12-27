//! What a screen says about itself: every screen carries 128 bytes with its maker, its size, the week in which
//! it was made and the colours it can show.

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Link {
    /// Built into the PC.
    Inside,
    Hdmi,
    DisplayPort,
    /// DisplayPort through a USB plug.
    UsbC,
    Dvi,
    Vga,
    Wireless,
    #[default]
    Other,
}

impl Link {
    pub fn label(self) -> &'static str {
        match self {
            Link::Inside => "built in",
            Link::Hdmi => "HDMI",
            Link::DisplayPort => "DisplayPort",
            Link::UsbC => "USB-C",
            Link::Dvi => "DVI",
            Link::Vga => "VGA",
            Link::Wireless => "wireless",
            Link::Other => "another plug",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Panel {
    pub maker: String,
    pub model: String,
    pub link: Link,
    /// Week (0 when only the year is told) and year.
    pub made: Option<(u8, u16)>,
    pub size_mm: (u16, u16),
    pub pixels: (u32, u32),
    pub hz: f32,
    /// Bits for each colour.
    pub bits: Option<u8>,
    /// How large its range of colours is, in percent of the usual one of the web (sRGB).
    pub colours: Option<f32>,
}

/// The makers behind the three letters.
const MAKERS: &[(&str, &str)] = &[
    ("ACI", "ASUS"), ("ACR", "Acer"), ("AOC", "AOC"), ("APP", "Apple"), ("AUO", "AU Optronics"), ("AUS", "ASUS"), ("BNQ", "BenQ"), ("BOE", "BOE"), ("CMN", "Innolux"), ("CMO", "Chi Mei"),
    ("CSO", "CSOT"), ("DEL", "Dell"), ("EIZ", "EIZO"), ("ENC", "EIZO"), ("FUS", "Fujitsu"), ("GBT", "Gigabyte"), ("GSM", "LG"), ("HPN", "HP"), ("HSD", "HannStar"), ("HWP", "HP"), ("HWV", "Huawei"),
    ("INL", "Innolux"), ("INX", "Innolux"), ("IVM", "iiyama"), ("IVO", "InfoVision"), ("KDC", "KDC"), ("LEN", "Lenovo"), ("LGD", "LG Display"), ("LPL", "LG Philips"), ("MEI", "Panasonic"),
    ("MSI", "MSI"), ("MST", "MSI"), ("NEC", "NEC"), ("PHL", "Philips"), ("SAM", "Samsung"), ("SDC", "Samsung Display"), ("SEC", "Samsung"), ("SHP", "Sharp"), ("SNY", "Sony"), ("TMX", "Tianma"),
    ("VSC", "ViewSonic"), ("XMI", "Xiaomi"),
];

impl Panel {
    pub fn parse(bytes: &[u8], link: Link) -> Option<Panel> {
        const HEAD: [u8; 8] = [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0];
        if bytes.len() < 128 || bytes[..8] != HEAD {
            return None;
        }
        let letters = u16::from_be_bytes([bytes[8], bytes[9]]);
        let letters: String = [10, 5, 0].into_iter().filter_map(|shift| char::from_u32(64 + u32::from(letters >> shift & 0x1f))).collect();
        let maker = MAKERS.iter().find(|(short, _)| *short == letters).map_or(letters.as_str(), |(_, name)| name).to_owned();
        let (mut name, mut words) = (String::new(), Vec::new());
        for block in bytes[54..126].chunks_exact(18).filter(|block| block[..3] == [0, 0, 0]) {
            let text = String::from_utf8_lossy(&block[5..18]);
            let text = text.split('\n').next().unwrap_or_default().trim().to_owned();
            match block[3] {
                0xfc => name = text,
                // built-in screens carry their model as plain words
                0xfe if text.chars().filter(|c| c.is_ascii_alphanumeric()).count() > 3 => words.push(text),
                _ => {}
            }
        }
        let model = if name.is_empty() { words.pop().unwrap_or_else(|| format!("{letters}{:02X}{:02X}", bytes[11], bytes[10])) } else { name };
        let year = 1990 + u16::from(bytes[17]);
        // week 255: the year is the one of the model
        let made = (bytes[17] > 10).then_some((if (1..=54).contains(&bytes[16]) { bytes[16] } else { 0 }, year));
        let best = &bytes[54..72];
        let high = |low: u8, high: u8, up: bool| u32::from(low) | u32::from(if up { high >> 4 } else { high & 0xf }) << 8;
        let (wide, wide_gap) = (high(best[2], best[4], true), high(best[3], best[4], false));
        let (tall, tall_gap) = (high(best[5], best[7], true), high(best[6], best[7], false));
        let clock = f32::from(u16::from_le_bytes([best[0], best[1]])) * 10_000.0;
        let all = (wide + wide_gap) * (tall + tall_gap);
        let size = (high(best[12], best[14], true) as u16, high(best[13], best[14], false) as u16);
        let digital = bytes[20] & 0x80 != 0;
        let bits = match bytes[20] >> 4 & 7 {
            n @ 1..=6 if digital && bytes[19] >= 4 => Some(4 + 2 * n),
            _ => None,
        };
        Some(Panel {
            maker,
            model,
            link,
            made,
            size_mm: if size.0 > 50 { size } else { (u16::from(bytes[21]) * 10, u16::from(bytes[22]) * 10) },
            pixels: if clock > 0.0 { (wide, tall) } else { (0, 0) },
            hz: if clock > 0.0 && all > 0 { clock / all as f32 } else { 0.0 },
            bits,
            colours: colours(&bytes[25..35]),
        })
    }

    /// The diagonal in inches.
    pub fn inches(&self) -> Option<f32> {
        let (w, h) = (f32::from(self.size_mm.0), f32::from(self.size_mm.1));
        (w > 0.0 && h > 0.0).then(|| w.hypot(h) / 25.4)
    }

    /// "15.6 inch, 1920 × 1080, 60 Hz"
    pub fn shape(&self) -> String {
        let mut words = Vec::new();
        if let Some(inches) = self.inches() {
            words.push(format!("{inches:.1} inch"));
        }
        if self.pixels.0 > 0 {
            words.push(format!("{} × {}", self.pixels.0, self.pixels.1));
        }
        if self.hz > 1.0 {
            words.push(format!("{:.0} Hz", self.hz));
        }
        words.join(", ")
    }

    /// What the range of colours means for the eye.
    pub fn colour_words(&self) -> Option<&'static str> {
        Some(match self.colours? {
            c if c < 75.0 => "pale: fine for writing, weak for photos and films",
            c if c < 92.0 => "a little pale",
            c if c < 115.0 => "natural",
            _ => "strong, good for photos and films",
        })
    }
}

/// The triangle between its red, green and blue, compared with the one of the web.
fn colours(bytes: &[u8]) -> Option<f32> {
    const WEB: [(f32, f32); 3] = [(0.640, 0.330), (0.300, 0.600), (0.150, 0.060)];
    let value = |high: u8, low: u8, shift: u8| f32::from(u16::from(high) << 2 | u16::from(low >> shift & 3)) / 1024.0;
    let own = [
        (value(bytes[2], bytes[0], 6), value(bytes[3], bytes[0], 4)),
        (value(bytes[4], bytes[0], 2), value(bytes[5], bytes[0], 0)),
        (value(bytes[6], bytes[1], 6), value(bytes[7], bytes[1], 4)),
    ];
    let area = |[a, b, c]: [(f32, f32); 3]| ((b.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (b.1 - a.1)).abs() / 2.0;
    let share = 100.0 * area(own) / area(WEB);
    (own.iter().all(|(x, y)| *x > 0.05 && *y > 0.02) && (30.0..250.0).contains(&share)).then_some(share)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A made-up 15.6 inch screen of BOE for a laptop, from week 23 of 2021.
    pub(crate) fn sample() -> Vec<u8> {
        let mut bytes = vec![0u8; 128];
        bytes[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
        // B O E
        bytes[8..10].copy_from_slice(&(2u16 << 10 | 15 << 5 | 5).to_be_bytes());
        bytes[16..20].copy_from_slice(&[23, 31, 1, 4]);
        bytes[20] = 0xa5;
        bytes[21..23].copy_from_slice(&[34, 19]);
        // the colours of the web
        let put = |value: f32| (value * 1024.0).round() as u16;
        let points = [put(0.640), put(0.330), put(0.300), put(0.600), put(0.150), put(0.060)];
        bytes[25] = ((points[0] & 3) << 6 | (points[1] & 3) << 4 | (points[2] & 3) << 2 | points[3] & 3) as u8;
        bytes[26] = ((points[4] & 3) << 6 | (points[5] & 3) << 4) as u8;
        for (i, point) in points.iter().enumerate() {
            bytes[27 + i] = (point >> 2) as u8;
        }
        // 1920 x 1080 at 60 Hz: 2200 x 1125 with the gaps, 148.5 MHz, 344 x 194 mm
        let timing: [u8; 18] = [0x02, 0x3a, 0x80, 0x18, 0x71, 0x38, 0x2d, 0x40, 0x58, 0x2c, 0x45, 0, 0x58, 0xc2, 0x10, 0, 0, 0x1e];
        bytes[54..72].copy_from_slice(&timing);
        bytes[108..113].copy_from_slice(&[0, 0, 0, 0xfe, 0]);
        bytes[113..126].copy_from_slice(b"NV156FHM-N4X\n");
        bytes
    }

    #[test]
    fn a_screen_describes_itself() {
        let panel = Panel::parse(&sample(), Link::Inside).unwrap();
        assert_eq!((panel.maker.as_str(), panel.model.as_str(), panel.made), ("BOE", "NV156FHM-N4X", Some((23, 2021))));
        assert_eq!((panel.pixels, panel.size_mm, panel.bits), ((1920, 1080), (344, 194), Some(8)));
        assert!((panel.hz - 60.0).abs() < 0.1 && (panel.inches().unwrap() - 15.55).abs() < 0.05);
        assert!((panel.colours.unwrap() - 100.0).abs() < 1.5, "{:?}", panel.colours);
        assert_eq!(panel.shape(), "15.5 inch, 1920 × 1080, 60 Hz");
        assert_eq!(Panel::parse(&[0; 128], Link::Inside), None);
        assert_eq!(Panel::parse(&sample()[..100], Link::Inside), None);
    }
}
