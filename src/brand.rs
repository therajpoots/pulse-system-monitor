//! Who made the processor and the graphics cards of this PC, and the colour that goes with it: blue for
//! Intel, red for AMD, green for NVIDIA. It is the same in the tiles, the graphs, the overlay and the widget,
//! so that processor and graphics card are told apart before a word is read.

use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

use egui::Color32;

use crate::history::MAX_GPUS;
use crate::snapshot::GpuSample;
use crate::theme::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Maker {
    #[default]
    Other,
    Intel,
    Amd,
    Nvidia,
}

impl Maker {
    const ALL: [Maker; 4] = [Maker::Other, Maker::Intel, Maker::Amd, Maker::Nvidia];

    /// By the name of a processor: "11th Gen Intel(R) Core(TM) i7-11850H", "AMD Ryzen 7 7800X3D".
    pub fn of_processor(name: &str) -> Maker {
        by_words(name, &[(Maker::Intel, &["INTEL", "XEON", "CELERON", "PENTIUM"]), (Maker::Amd, &["AMD", "RYZEN", "EPYC", "ATHLON"])])
    }

    /// By the number of its maker on the board, or by its name where there is none.
    pub fn of_card(vendor: u32, name: &str) -> Maker {
        match vendor {
            0x10DE => Maker::Nvidia,
            0x8086 | 0x8087 => Maker::Intel,
            0x1002 | 0x1022 => Maker::Amd,
            // the names that come from other PCs are short ones: "RTX 4070", "UHD", "RX 7800 XT"
            _ => by_words(name, &[(Maker::Nvidia, &["NVIDIA", "GEFORCE", "QUADRO", "TESLA", "RTX", "GTX"]), (Maker::Intel, &["INTEL", "UHD", "IRIS", "ARC "]), (Maker::Amd, &["AMD", "RADEON", "RX ", "VEGA"])]),
        }
    }

    /// What one Pulse tells another; `of_card` reads it.
    pub fn word(self) -> &'static str {
        match self {
            Maker::Intel => "intel",
            Maker::Amd => "amd",
            Maker::Nvidia => "nvidia",
            Maker::Other => "",
        }
    }

    /// `other` for everybody else, such as the ARM processors.
    pub fn color(self, other: Color32) -> Color32 {
        match self {
            Maker::Intel => BLUE,
            Maker::Amd => RED,
            Maker::Nvidia => NV_GREEN,
            Maker::Other => other,
        }
    }

    fn store(self, at: &AtomicU8) {
        at.store(self as u8, Relaxed);
    }

    fn load(at: &AtomicU8) -> Maker {
        Maker::ALL[usize::from(at.load(Relaxed)).min(Maker::ALL.len() - 1)]
    }
}

/// The first maker of whom one word is in the name.
fn by_words(name: &str, makers: &[(Maker, &[&str])]) -> Maker {
    let name = name.to_ascii_uppercase();
    makers.iter().find(|(_, words)| words.iter().any(|word| name.contains(word))).map_or(Maker::Other, |(maker, _)| *maker)
}

static PROCESSOR: AtomicU8 = AtomicU8::new(0);
static CARDS: [AtomicU8; MAX_GPUS] = [const { AtomicU8::new(0) }; MAX_GPUS];

/// Called with every reading: a card can come later, when it is plugged in.
pub fn learn(processor: &str, cards: &[GpuSample]) {
    let (of_processor, of_cards) = made_up().unwrap_or_else(|| {
        let of_cards = cards.iter().map(|card| Maker::of_card(card.vendor_id, &card.name)).collect();
        (Maker::of_processor(processor), of_cards)
    });
    of_processor.store(&PROCESSOR);
    for (maker, at) in of_cards.into_iter().zip(&CARDS) {
        maker.store(at);
    }
}

/// For pictures of a PC that somebody else has: `PULSE_SAMPLE_MAKERS=amd,amd,intel`.
fn made_up() -> Option<(Maker, Vec<Maker>)> {
    if !cfg!(feature = "samples") {
        return None;
    }
    let wanted = std::env::var("PULSE_SAMPLE_MAKERS").ok()?;
    let mut makers = wanted.split(',').map(|word| Maker::of_card(0, word));
    Some((makers.next()?, makers.collect()))
}

pub fn of_processor() -> Maker {
    Maker::load(&PROCESSOR)
}

pub fn of_card(index: usize) -> Maker {
    CARDS.get(index).map_or(Maker::Other, Maker::load)
}

/// The colour of the processor of this PC.
pub fn processor() -> Color32 {
    of_processor().color(BLUE)
}

/// The colour of a graphics card of this PC, by its place in the list.
pub fn card(index: usize) -> Color32 {
    of_card(index).color(CYAN)
}

/// Processor and first graphics card for one picture with both in it: when one maker has made both, the card
/// is the lighter one.
pub fn both() -> [Color32; 2] {
    apart(processor(), card(0))
}

pub fn apart(processor: Color32, card: Color32) -> [Color32; 2] {
    let other = if dark() { Color32::WHITE } else { Color32::BLACK };
    [processor, if card == processor { lerp_color(card, other, 0.45) } else { card }]
}

/// "#76b900", for what is written as a web page.
pub fn hex(color: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makers_are_known_by_name_and_number() {
        let processors = ["11th Gen Intel(R) Core(TM) i7-11850H @ 2.50GHz", "AMD Ryzen 7 7800X3D 8-Core Processor", "Snapdragon(R) X Elite", ""];
        assert_eq!(processors.map(Maker::of_processor), [Maker::Intel, Maker::Amd, Maker::Other, Maker::Other]);
        let cards = [(0x10DE, "NVIDIA T1200 Laptop GPU"), (0x8086, "Intel(R) UHD Graphics"), (0x1002, "AMD Radeon RX 7800 XT"), (0x5143, "Adreno X1-85"), (0, "RTX 4070"), (0, "UHD"), (0, "RX 7800 XT"), (0, "T1200")];
        let makers = cards.map(|(vendor, name)| Maker::of_card(vendor, name));
        assert_eq!(makers, [Maker::Nvidia, Maker::Intel, Maker::Amd, Maker::Other, Maker::Nvidia, Maker::Intel, Maker::Amd, Maker::Other]);
        assert_eq!(Maker::ALL.map(|maker| Maker::of_card(0, maker.word())), Maker::ALL);
    }

    #[test]
    fn two_from_one_maker_are_told_apart() {
        assert_eq!(apart(BLUE, NV_GREEN), [BLUE, NV_GREEN]);
        let [processor, card] = apart(RED, RED);
        assert_ne!(processor, card);
        assert_eq!(hex(NV_GREEN), "#76b900");
    }
}
