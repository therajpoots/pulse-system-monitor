//! What a drive is, in words: its kind, how fast its link is, whether it has a memory of its own, who made
//! it and since when it is sold. What the drive tells comes first. What it keeps to itself is looked up in a
//! short book of models, and what nobody knows is said to be unknown.

use crate::alerts::Level;
use crate::snapshot::{AtaSmart, DriveHealth, NvmeSmart};
use crate::specs::DiskSpec;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Nvme,
    /// An SSD behind a cable or a slot for SATA.
    SataSsd,
    /// Discs that turn, with their speed where the drive tells it.
    HardDisk(Option<u16>),
    /// Behind USB; what is inside stays hidden.
    Usb,
    Card,
    Virtual,
    Unknown,
}

impl Kind {
    pub fn label(self) -> String {
        match self {
            Kind::Nvme => "NVMe SSD".to_owned(),
            Kind::SataSsd => "SATA SSD".to_owned(),
            Kind::HardDisk(Some(rpm)) => format!("Hard disk, {rpm} rpm"),
            Kind::HardDisk(None) => "Hard disk".to_owned(),
            Kind::Usb => "USB drive".to_owned(),
            Kind::Card => "Memory card".to_owned(),
            Kind::Virtual => "Virtual drive".to_owned(),
            Kind::Unknown => "Drive".to_owned(),
        }
    }

    pub fn is_ssd(self) -> bool {
        matches!(self, Kind::Nvme | Kind::SataSsd)
    }
}

/// The memory in which an SSD keeps the list of where everything lies.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cache {
    /// Its own DRAM.
    Own,
    /// None of its own; it borrows so many MiB from the PC, or 0 when it does without.
    Less(u32),
    /// It asks for no memory of the PC, so it most likely has its own.
    LikelyOwn,
    Unknown,
}

impl Cache {
    /// For a small sign.
    pub fn short(self) -> &'static str {
        match self {
            Cache::Own => "DRAM cache",
            Cache::Less(_) => "no DRAM cache",
            Cache::LikelyOwn => "DRAM cache likely",
            Cache::Unknown => "cache not told",
        }
    }

    pub fn words(self) -> String {
        match self {
            Cache::Own => "its own DRAM, so it stays quick with many small files".to_owned(),
            Cache::Less(0) => "none (DRAM-less). Fine for everyday work, slower when many small files are written".to_owned(),
            Cache::Less(mib) => format!("none (DRAM-less), it borrows {mib} MiB of the PC's memory instead. Fine for everyday work"),
            Cache::LikelyOwn => "most likely its own DRAM: it does not ask for memory of the PC".to_owned(),
            Cache::Unknown => "the drive does not tell, and this model is not in Pulse's list".to_owned(),
        }
    }
}

/// A model as its maker describes it.
#[derive(Debug, PartialEq)]
pub struct Model {
    /// A part of what the drive calls itself, in capital letters. `*` in front of the last four letters of a
    /// Western Digital number stands for its size.
    key: &'static str,
    pub name: &'static str,
    /// When it came out, to about a year.
    pub year: u16,
    pub cache: Option<bool>,
    pub cells: &'static str,
}

const fn m(key: &'static str, name: &'static str, year: u16, cache: bool, cells: &'static str) -> Model {
    Model { key, name, year, cache: Some(cache), cells }
}

/// Hard disks have no cells, and a cache that nobody asks about.
const fn disk(key: &'static str, name: &'static str, year: u16) -> Model {
    Model { key, name, year, cache: None, cells: "" }
}

const DRAM: bool = true;
const LESS: bool = false;
const EITHER: &str = "TLC or QLC";

/// Drives that are found in PCs often. December 2026, from the makers' data sheets and reviews.
const BOOK: &[Model] = &[
    // Samsung, in PCs of other makers
    m("MZVPV", "Samsung SM951", 2015, DRAM, "MLC"),
    m("MZVLV", "Samsung PM951", 2015, DRAM, "TLC"),
    m("MZVKW", "Samsung SM961", 2016, DRAM, "MLC"),
    m("MZVLW", "Samsung PM961", 2016, DRAM, "TLC"),
    m("MZVLB", "Samsung PM981", 2017, DRAM, "TLC"),
    m("MZVLQ", "Samsung PM991", 2019, LESS, "TLC"),
    m("MZALQ", "Samsung PM991", 2019, LESS, "TLC"),
    m("MZVL2", "Samsung PM9A1", 2020, DRAM, "TLC"),
    m("MZVL4", "Samsung PM9B1", 2022, LESS, "TLC"),
    m("MZAL4", "Samsung PM9B1", 2022, LESS, "TLC"),
    m("MZVL8", "Samsung PM9C1a", 2023, LESS, "TLC"),
    m("MZAL8", "Samsung PM9C1a", 2023, LESS, "TLC"),
    m("MZVLC", "Samsung PM9E1", 2024, DRAM, "TLC"),
    m("MZNLN", "Samsung PM871", 2015, DRAM, "TLC"),
    m("MZ7LN", "Samsung PM871", 2015, DRAM, "TLC"),
    // Samsung, in a box of their own
    m("SSD 840 EVO", "Samsung 840 EVO", 2013, DRAM, "TLC"),
    m("SSD 840 PRO", "Samsung 840 PRO", 2012, DRAM, "MLC"),
    m("SSD 750 EVO", "Samsung 750 EVO", 2016, DRAM, "TLC"),
    m("SSD 850 EVO", "Samsung 850 EVO", 2014, DRAM, "TLC"),
    m("SSD 850 PRO", "Samsung 850 PRO", 2014, DRAM, "MLC"),
    m("SSD 860 EVO", "Samsung 860 EVO", 2018, DRAM, "TLC"),
    m("SSD 860 PRO", "Samsung 860 PRO", 2018, DRAM, "MLC"),
    m("SSD 860 QVO", "Samsung 860 QVO", 2018, DRAM, "QLC"),
    m("SSD 870 EVO", "Samsung 870 EVO", 2021, DRAM, "TLC"),
    m("SSD 870 QVO", "Samsung 870 QVO", 2020, DRAM, "QLC"),
    m("SSD 950 PRO", "Samsung 950 PRO", 2015, DRAM, "MLC"),
    m("SSD 960 EVO", "Samsung 960 EVO", 2016, DRAM, "TLC"),
    m("SSD 960 PRO", "Samsung 960 PRO", 2016, DRAM, "MLC"),
    m("SSD 970 EVO", "Samsung 970 EVO", 2018, DRAM, "TLC"),
    m("SSD 970 EVO PLUS", "Samsung 970 EVO Plus", 2019, DRAM, "TLC"),
    m("SSD 970 PRO", "Samsung 970 PRO", 2018, DRAM, "MLC"),
    m("SSD 980", "Samsung 980", 2021, LESS, "TLC"),
    m("SSD 980 PRO", "Samsung 980 PRO", 2020, DRAM, "TLC"),
    m("SSD 990 PRO", "Samsung 990 PRO", 2022, DRAM, "TLC"),
    m("SSD 990 EVO", "Samsung 990 EVO", 2024, LESS, "TLC"),
    m("SSD 990 EVO PLUS", "Samsung 990 EVO Plus", 2024, LESS, "TLC"),
    m("SSD 9100 PRO", "Samsung 9100 PRO", 2025, DRAM, "TLC"),
    // Western Digital and SanDisk
    m("PC SN520", "Western Digital PC SN520", 2018, LESS, "TLC"),
    m("PC SN530", "Western Digital PC SN530", 2020, LESS, "TLC"),
    m("PC SN720", "Western Digital PC SN720", 2018, DRAM, "TLC"),
    m("PC SN730", "Western Digital PC SN730", 2019, DRAM, "TLC"),
    m("PC SN740", "Western Digital PC SN740", 2022, LESS, "TLC"),
    m("PC SN810", "Western Digital PC SN810", 2021, DRAM, "TLC"),
    m("WDS*1B0C", "WD Blue SN500", 2019, LESS, "TLC"),
    m("WDS*2B0C", "WD Blue SN550", 2019, LESS, "TLC"),
    m("WDS*3B0C", "WD Blue SN570", 2021, LESS, "TLC"),
    m("WDS*3B0E", "WD Blue SN580", 2023, LESS, "TLC"),
    m("WDS*2X0C", "WD Black (2018)", 2018, DRAM, "TLC"),
    m("WDS*3X0C", "WD Black SN750", 2019, DRAM, "TLC"),
    m("WDS*1X0E", "WD Black SN850", 2020, DRAM, "TLC"),
    m("WDS*2X0E", "WD Black SN850X", 2022, DRAM, "TLC"),
    m("WDS*3X0E", "WD Black SN770", 2022, LESS, "TLC"),
    m("WDS*1R0C", "WD Red SN700", 2021, DRAM, "TLC"),
    m("SN550", "WD Blue SN550", 2019, LESS, "TLC"),
    m("SN570", "WD Blue SN570", 2021, LESS, "TLC"),
    m("SN580", "WD Blue SN580", 2023, LESS, "TLC"),
    m("SN5000", "WD Blue SN5000", 2024, LESS, EITHER),
    m("SN350", "WD Green SN350", 2021, LESS, EITHER),
    m("SN750", "WD Black SN750", 2019, DRAM, "TLC"),
    m("SN750 SE", "WD Black SN750 SE", 2021, LESS, "TLC"),
    m("SN770", "WD Black SN770", 2022, LESS, "TLC"),
    m("SN850", "WD Black SN850", 2020, DRAM, "TLC"),
    m("SN850X", "WD Black SN850X", 2022, DRAM, "TLC"),
    m("SN8100", "WD Black SN8100", 2025, DRAM, "TLC"),
    m("RED SN700", "WD Red SN700", 2021, DRAM, "TLC"),
    m("WDS*1B0A", "WD Blue SATA", 2016, DRAM, "TLC"),
    m("WDS*2B0A", "WD Blue 3D", 2017, DRAM, "TLC"),
    m("WDS*2B0B", "WD Blue 3D", 2017, DRAM, "TLC"),
    m("WDS*3B0A", "WD Blue SA510", 2022, LESS, "TLC"),
    m("WDS*3B0B", "WD Blue SA510", 2022, LESS, "TLC"),
    m("SA510", "WD Blue SA510", 2022, LESS, "TLC"),
    m("WDS*1G0A", "WD Green SATA", 2016, LESS, "TLC"),
    m("WDS*2G0A", "WD Green SATA", 2018, LESS, EITHER),
    m("WDS*2G0B", "WD Green SATA", 2018, LESS, EITHER),
    m("WDS*3G0A", "WD Green SATA", 2021, LESS, EITHER),
    m("WDS*1R0A", "WD Red SA500", 2019, DRAM, "TLC"),
    m("SDSSDH3", "SanDisk Ultra 3D", 2017, DRAM, "TLC"),
    m("SDSSDHII", "SanDisk Ultra II", 2014, DRAM, "TLC"),
    m("SDSSDA", "SanDisk SSD Plus", 2015, LESS, "TLC"),
    m("SD8SN8U", "SanDisk X400", 2016, DRAM, "TLC"),
    m("SD9SN8W", "SanDisk X600", 2018, DRAM, "TLC"),
    // SK hynix and Solidigm
    m("PC401", "SK hynix PC401", 2017, DRAM, "TLC"),
    m("PC601", "SK hynix PC601", 2019, DRAM, "TLC"),
    m("PC611", "SK hynix PC611", 2020, DRAM, "TLC"),
    m("PC711", "SK hynix PC711", 2020, DRAM, "TLC"),
    m("PC801", "SK hynix PC801", 2022, DRAM, "TLC"),
    m("BC501", "SK hynix BC501", 2018, LESS, "TLC"),
    m("BC511", "SK hynix BC511", 2020, LESS, "TLC"),
    m("BC711", "SK hynix BC711", 2020, LESS, "TLC"),
    m("BC901", "SK hynix BC901", 2022, LESS, "TLC"),
    m("SHGP31", "SK hynix Gold P31", 2020, DRAM, "TLC"),
    m("SHPP41", "SK hynix Platinum P41", 2022, DRAM, "TLC"),
    m("SHGS31", "SK hynix Gold S31", 2019, DRAM, "TLC"),
    m("SSDPFKNU", "Solidigm P41 Plus", 2022, LESS, "QLC"),
    m("SSDPFKKW", "Solidigm P44 Pro", 2022, DRAM, "TLC"),
    // Micron and Crucial
    m("MICRON_1100", "Micron 1100", 2016, DRAM, "TLC"),
    m("MICRON 1100", "Micron 1100", 2016, DRAM, "TLC"),
    m("MICRON_1300", "Micron 1300", 2019, DRAM, "TLC"),
    m("MICRON 1300", "Micron 1300", 2019, DRAM, "TLC"),
    m("MICRON_2200", "Micron 2200", 2019, DRAM, "TLC"),
    m("MICRON 2200", "Micron 2200", 2019, DRAM, "TLC"),
    m("MICRON_2300", "Micron 2300", 2020, DRAM, "TLC"),
    m("MICRON 2300", "Micron 2300", 2020, DRAM, "TLC"),
    m("MICRON_2400", "Micron 2400", 2022, LESS, "QLC"),
    m("MICRON 2400", "Micron 2400", 2022, LESS, "QLC"),
    m("MICRON_2450", "Micron 2450", 2021, LESS, "TLC"),
    m("MICRON 2450", "Micron 2450", 2021, LESS, "TLC"),
    m("MICRON_2500", "Micron 2500", 2024, LESS, "QLC"),
    m("MICRON_2550", "Micron 2550", 2022, LESS, "TLC"),
    m("MICRON 2550", "Micron 2550", 2022, LESS, "TLC"),
    m("MICRON_3400", "Micron 3400", 2021, DRAM, "TLC"),
    m("MICRON 3400", "Micron 3400", 2021, DRAM, "TLC"),
    m("MICRON_3500", "Micron 3500", 2023, DRAM, "TLC"),
    m("P1SSD8", "Crucial P1", 2018, DRAM, "QLC"),
    m("P2SSD8", "Crucial P2", 2020, LESS, EITHER),
    m("P3SSD8", "Crucial P3", 2022, LESS, "QLC"),
    m("P3PSSD8", "Crucial P3 Plus", 2022, LESS, "QLC"),
    m("P5SSD8", "Crucial P5", 2020, DRAM, "TLC"),
    m("P5PSSD8", "Crucial P5 Plus", 2021, DRAM, "TLC"),
    m("P310SSD", "Crucial P310", 2024, LESS, "QLC"),
    m("P510SSD", "Crucial P510", 2025, LESS, "TLC"),
    m("T500SSD", "Crucial T500", 2023, DRAM, "TLC"),
    m("T700SSD", "Crucial T700", 2023, DRAM, "TLC"),
    m("T705SSD", "Crucial T705", 2024, DRAM, "TLC"),
    m("MX100SSD", "Crucial MX100", 2014, DRAM, "MLC"),
    m("MX200SSD", "Crucial MX200", 2015, DRAM, "MLC"),
    m("MX300SSD", "Crucial MX300", 2016, DRAM, "TLC"),
    m("MX500SSD", "Crucial MX500", 2017, DRAM, "TLC"),
    m("BX100SSD", "Crucial BX100", 2015, DRAM, "MLC"),
    m("BX500SSD", "Crucial BX500", 2018, LESS, EITHER),
    // Kingston
    m("SA400", "Kingston A400", 2017, LESS, "TLC"),
    m("SKC600", "Kingston KC600", 2019, DRAM, "TLC"),
    m("SUV400", "Kingston UV400", 2016, DRAM, "TLC"),
    m("SUV500", "Kingston UV500", 2018, DRAM, "TLC"),
    m("SV300", "Kingston V300", 2013, LESS, "MLC"),
    m("SA1000", "Kingston A1000", 2018, DRAM, "TLC"),
    m("SA2000", "Kingston A2000", 2019, DRAM, "TLC"),
    m("SNVS", "Kingston NV1", 2021, LESS, EITHER),
    m("SNV2S", "Kingston NV2", 2022, LESS, EITHER),
    m("SNV3S", "Kingston NV3", 2024, LESS, EITHER),
    m("SKC2000", "Kingston KC2000", 2019, DRAM, "TLC"),
    m("SKC2500", "Kingston KC2500", 2020, DRAM, "TLC"),
    m("SKC3000", "Kingston KC3000", 2021, DRAM, "TLC"),
    m("SFYR", "Kingston Fury Renegade", 2021, DRAM, "TLC"),
    // KIOXIA and Toshiba
    m("KBG30", "Toshiba BG3", 2017, LESS, "TLC"),
    m("KBG40", "KIOXIA BG4", 2019, LESS, "TLC"),
    m("KBG50", "KIOXIA BG5", 2021, LESS, "TLC"),
    m("KBG60", "KIOXIA BG6", 2023, LESS, "TLC"),
    m("KXG50", "Toshiba XG5", 2017, DRAM, "TLC"),
    m("KXG60", "KIOXIA XG6", 2018, DRAM, "TLC"),
    m("KXG70", "KIOXIA XG7", 2021, DRAM, "TLC"),
    m("KXG80", "KIOXIA XG8", 2021, DRAM, "TLC"),
    m("TOSHIBA-RC100", "Toshiba RC100", 2018, LESS, "TLC"),
    m("TOSHIBA-TR200", "Toshiba TR200", 2017, LESS, "TLC"),
    // Intel
    m("SSDPEKNW", "Intel 660p", 2018, DRAM, "QLC"),
    m("SSDPEKNU", "Intel 670p", 2021, DRAM, "QLC"),
    // Seagate, ADATA, Corsair, Sabrent, Lexar, HP
    m("FIRECUDA 510", "Seagate FireCuda 510", 2019, DRAM, "TLC"),
    m("FIRECUDA 520", "Seagate FireCuda 520", 2019, DRAM, "TLC"),
    m("FIRECUDA 530", "Seagate FireCuda 530", 2021, DRAM, "TLC"),
    m("FIRECUDA 540", "Seagate FireCuda 540", 2023, DRAM, "TLC"),
    m("BARRACUDA Q5", "Seagate BarraCuda Q5", 2020, LESS, "QLC"),
    m("SX8200PNP", "ADATA XPG SX8200 Pro", 2018, DRAM, "TLC"),
    m("SX8200NP", "ADATA XPG SX8200", 2018, DRAM, "TLC"),
    m("SX6000PNP", "ADATA XPG SX6000 Pro", 2019, LESS, "TLC"),
    m("SX6000LNP", "ADATA XPG SX6000 Lite", 2019, LESS, "TLC"),
    m("S70 BLADE", "ADATA XPG Gammix S70 Blade", 2021, DRAM, "TLC"),
    m("SU630", "ADATA SU630", 2018, LESS, "QLC"),
    m("SU650", "ADATA SU650", 2017, LESS, "TLC"),
    m("SU800", "ADATA SU800", 2016, DRAM, "TLC"),
    m("FORCE MP510", "Corsair MP510", 2018, DRAM, "TLC"),
    m("FORCE MP600", "Corsair MP600", 2019, DRAM, "TLC"),
    m("MP600 PRO", "Corsair MP600 PRO", 2020, DRAM, "TLC"),
    m("MP600 GS", "Corsair MP600 GS", 2022, LESS, "TLC"),
    m("MP600 ELITE", "Corsair MP600 ELITE", 2023, LESS, "TLC"),
    m("MP700", "Corsair MP700", 2023, DRAM, "TLC"),
    m("ROCKET 4.0", "Sabrent Rocket 4.0", 2019, DRAM, "TLC"),
    m("ROCKET 4 PLUS", "Sabrent Rocket 4 Plus", 2020, DRAM, "TLC"),
    m("NM620", "Lexar NM620", 2021, LESS, "TLC"),
    m("NM710", "Lexar NM710", 2022, LESS, "TLC"),
    m("NM790", "Lexar NM790", 2023, LESS, "TLC"),
    m("SSD EX900", "HP EX900", 2018, LESS, "TLC"),
    m("SSD EX920", "HP EX920", 2018, DRAM, "TLC"),
    m("SSD EX950", "HP EX950", 2019, DRAM, "TLC"),
    // hard disks that came with many PCs
    disk("ST1000LM035", "Seagate Mobile HDD", 2016),
    disk("ST1000LM048", "Seagate BarraCuda 2.5", 2016),
    disk("ST2000LM015", "Seagate BarraCuda 2.5", 2016),
    disk("ST1000LM024", "Seagate Spinpoint M8", 2012),
    disk("ST1000DM003", "Seagate Desktop HDD", 2011),
    disk("ST2000DM001", "Seagate Desktop HDD", 2011),
    disk("ST1000DM010", "Seagate BarraCuda", 2016),
    disk("ST2000DM006", "Seagate BarraCuda", 2016),
    disk("ST2000DM008", "Seagate BarraCuda", 2018),
    disk("WD10EZEX", "WD Blue", 2012),
    disk("WD20EZRZ", "WD Blue", 2015),
    disk("WD10JPVX", "WD Blue Mobile", 2013),
    disk("WD10SPZX", "WD Blue Mobile", 2017),
    disk("WD40EFRX", "WD Red", 2013),
    disk("MQ01ABD100", "Toshiba MQ01ABD", 2012),
    disk("MQ01ABF050", "Toshiba MQ01ABF", 2013),
    disk("MQ04ABF100", "Toshiba L200", 2017),
    disk("DT01ACA100", "Toshiba DT01ACA", 2012),
    disk("DT01ACA200", "Toshiba DT01ACA", 2012),
    disk("HTS541010A9E680", "HGST Travelstar 5K1000", 2012),
    disk("HTS545050A7E380", "HGST Travelstar Z5K500", 2012),
    disk("HTS721010A9E630", "HGST Travelstar 7K1000", 2013),
    disk("HTS725050A7E630", "HGST Travelstar Z7K500", 2012),
];

/// The model a drive belongs to: the longest entry that fits, so that a "980 PRO" is not taken for a "980".
pub fn book(model: &str) -> Option<&'static Model> {
    let model = model.to_uppercase();
    // "WDS100T2B0C-00PXH0": the size stands in the middle of the number
    let number = model.find("WDS").and_then(|at| model.get(at + 7..at + 11)).map(|tail| format!("WDS*{tail}"));
    let fits = |entry: &&Model| model.contains(entry.key) || number.as_deref() == Some(entry.key);
    BOOK.iter().filter(fits).max_by_key(|entry| entry.key.len())
}

/// Who made it: from its own words, else from the number of the maker of its controller.
pub fn brand(model: &str, vendor: u16) -> Option<&'static str> {
    const NAMES: [(&str, &str); 62] = [
        ("SAMSUNG", "Samsung"), ("MZ", "Samsung"), ("WD", "Western Digital"), ("SANDISK", "SanDisk"), ("SDSSD", "SanDisk"), ("KINGSTON", "Kingston"), ("CRUCIAL", "Crucial"), ("CT", "Crucial"),
        ("MICRON", "Micron"), ("MTFD", "Micron"), ("INTEL", "Intel"), ("SOLIDIGM", "Solidigm"), ("KIOXIA", "KIOXIA"), ("KBG", "KIOXIA"), ("KXG", "KIOXIA"), ("TOSHIBA", "Toshiba"),
        ("SK HYNIX", "SK hynix"), ("SKHYNIX", "SK hynix"), ("HFS", "SK hynix"), ("HFM", "SK hynix"), ("SHGP", "SK hynix"), ("SHPP", "SK hynix"), ("SEAGATE", "Seagate"), ("ST", "Seagate"),
        ("HGST", "HGST"), ("HITACHI", "Hitachi"), ("ADATA", "ADATA"), ("XPG", "ADATA"), ("CORSAIR", "Corsair"), ("FORCE MP", "Corsair"), ("SABRENT", "Sabrent"), ("LEXAR", "Lexar"),
        ("PATRIOT", "Patriot"), ("VIPER", "Patriot"), ("TEAM", "Team Group"), ("TRANSCEND", "Transcend"), ("TS", "Transcend"), ("HP SSD", "HP"), ("MSI", "MSI"), ("GIGABYTE", "Gigabyte"),
        ("PNY", "PNY"), ("APPLE", "Apple"), ("LITEON", "LITE-ON"), ("LITE-ON", "LITE-ON"), ("SPCC", "Silicon Power"), ("SILICON POWER", "Silicon Power"), ("NETAC", "Netac"), ("FANXIANG", "Fanxiang"),
        ("FIKWOT", "Fikwot"), ("ZHITAI", "ZhiTai"), ("UMIS", "UMIS"), ("SSSTC", "SSSTC"), ("INTENSO", "Intenso"), ("PLEXTOR", "Plextor"), ("OCZ", "OCZ"), ("MAXTOR", "Maxtor"),
        ("FUJITSU", "Fujitsu"), ("ACER", "Acer"), ("KLEVV", "Klevv"), ("GOODRAM", "Goodram"), ("APACER", "Apacer"), ("KINGSPEC", "KingSpec"),
    ];
    const VENDORS: [(u16, &str); 15] = [
        (0x144d, "Samsung"), (0x15b7, "Western Digital"), (0x1c5c, "SK hynix"), (0x1344, "Micron"), (0xc0a9, "Crucial"), (0x8086, "Intel"), (0x025e, "Solidigm"), (0x2646, "Kingston"),
        (0x1e0f, "KIOXIA"), (0x1179, "Toshiba"), (0x1bb1, "Seagate"), (0x1cc1, "ADATA"), (0x106b, "Apple"), (0x1cc4, "UMIS"), (0x1d97, "Lexar"),
    ];
    let model = model.trim().to_uppercase();
    // two letters alone are only a maker when a number follows
    let begins = |start: &str| model.starts_with(start) && (start.len() > 2 || model[start.len()..].starts_with(|c: char| c.is_ascii_digit() || (start != "ST" && start != "CT" && start != "TS")));
    NAMES.iter().filter(|(start, _)| begins(start)).max_by_key(|(start, _)| start.len()).map(|(_, name)| *name).or_else(|| VENDORS.iter().find(|(id, _)| *id == vendor).map(|(_, name)| *name))
}

/// How the drive is connected.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    /// "PCIe 3.0 x4" or "SATA 6 Gb/s (generation 3)".
    pub words: String,
    /// The generation, for a sign.
    pub generation: u32,
    /// What the drive could do when its place is slower.
    pub held_back: Option<String>,
}

fn link(health: &DriveHealth, spec: Option<&DiskSpec>, kind: Kind) -> Option<Link> {
    let speed = |generation: u32| ["", "1.5 Gb/s", "3 Gb/s", "6 Gb/s"].get(generation as usize).copied().unwrap_or("");
    if kind == Kind::Nvme {
        let pci = spec?.pci.as_ref().filter(|pci| pci.cur_gen > 0 && pci.cur_lanes > 0)?;
        let words = |generation: u32, lanes: u32| format!("PCIe {generation}.0 x{lanes}");
        let more = pci.max_gen > pci.cur_gen || pci.max_lanes > pci.cur_lanes;
        return Some(Link { words: words(pci.cur_gen, pci.cur_lanes), generation: pci.cur_gen, held_back: more.then(|| words(pci.max_gen.max(pci.cur_gen), pci.max_lanes.max(pci.cur_lanes))) });
    }
    let ata = spec?.ata.as_ref().filter(|_| health.bus_type != "USB")?;
    let now = if ata.speed_now > 0 { ata.speed_now } else { ata.speed_most };
    (now > 0).then(|| Link { words: format!("SATA {} (generation {now})", speed(now)), generation: now, held_back: (ata.speed_most > now).then(|| format!("SATA {}", speed(ata.speed_most))) })
}

fn kind(health: &DriveHealth, spec: Option<&DiskSpec>) -> Kind {
    let rpm = spec.and_then(|spec| spec.ata.as_ref()).map(|ata| ata.rpm);
    let turns = spec.and_then(|spec| spec.turns);
    match health.bus_type.as_str() {
        "NVMe" => Kind::Nvme,
        "USB" => Kind::Usb,
        "SD" | "MMC" | "SD / eMMC" | "UFS" => Kind::Card,
        "Virtual" | "File-backed virtual" | "Storage Spaces" => Kind::Virtual,
        _ if ["VIRTUAL", "VBOX", "VMWARE", "QEMU"].iter().any(|word| health.model.to_uppercase().contains(word)) => Kind::Virtual,
        // one turn a minute is how an SSD says that nothing turns
        _ if rpm == Some(1) || turns == Some(false) => {
            if spec.is_some_and(|spec| spec.nvme.is_some()) { Kind::Nvme } else { Kind::SataSsd }
        }
        _ if rpm.is_some_and(|rpm| rpm > 1) || turns == Some(true) => Kind::HardDisk(rpm.filter(|rpm| (3600..=15_000).contains(rpm))),
        _ => Kind::Unknown,
    }
}

/// How long it will last, as far as the drive counts that.
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub level: Level,
    pub words: String,
    /// Percent of its life that are left.
    pub left: Option<u8>,
}

/// Everything about one drive.
#[derive(Clone, Debug)]
pub struct About {
    pub kind: Kind,
    pub brand: Option<&'static str>,
    /// The name it is sold under, else what it calls itself.
    pub name: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub link: Option<Link>,
    /// Only SSDs have one worth talking about.
    pub cache: Option<Cache>,
    pub cells: Option<&'static str>,
    /// When the model came out. No drive tells when it was made itself.
    pub year: Option<u16>,
    pub hours: Option<u64>,
    pub starts: Option<u64>,
    pub written: Option<u128>,
    pub verdict: Verdict,
}

impl About {
    pub fn of(health: &DriveHealth, spec: Option<&DiskSpec>) -> About {
        let kind = kind(health, spec);
        let model = health.model.trim().to_owned();
        let known = book(&model);
        let controller = spec.and_then(|spec| spec.nvme.as_ref());
        let vendor = controller.map(|nvme| nvme.vendor_id).filter(|id| *id != 0).or_else(|| spec.and_then(|spec| spec.pci.as_ref()).filter(|_| kind == Kind::Nvme).map(|pci| pci.vendor_id)).unwrap_or(0);
        let borrows = controller.map(|nvme| nvme.wants_mib);
        let cache = match (known.and_then(|known| known.cache), borrows) {
            _ if !kind.is_ssd() => None,
            (Some(true), _) => Some(Cache::Own),
            (Some(false), mib) => Some(Cache::Less(mib.unwrap_or(0))),
            (None, Some(mib)) if mib > 0 => Some(Cache::Less(mib)),
            (None, Some(_)) => Some(Cache::LikelyOwn),
            (None, None) => Some(Cache::Unknown),
        };
        let (nvme, ata) = (health.nvme.as_ref(), health.ata.as_ref());
        About {
            kind,
            brand: brand(&model, vendor),
            name: known.map_or_else(|| model.clone(), |known| known.name.to_owned()),
            model,
            serial: health.serial.trim().to_owned(),
            firmware: health.firmware.trim().to_owned(),
            link: link(health, spec, kind),
            cache,
            cells: known.map(|known| known.cells).filter(|cells| !cells.is_empty()),
            year: known.map(|known| known.year),
            hours: nvme.map(|smart| smart.power_on_hours).or_else(|| ata.and_then(|smart| smart.hours)),
            starts: nvme.map(|smart| smart.power_cycles).or_else(|| ata.and_then(|smart| smart.starts)),
            written: nvme.map(|smart| smart.data_written_bytes).or_else(|| ata.and_then(|smart| smart.written.map(u128::from))),
            verdict: nvme.map(of_nvme).or_else(|| ata.map(|smart| of_ata(smart, kind))).unwrap_or(Verdict { level: Level::Info, words: "tells nothing about its health".to_owned(), left: None }),
        }
    }

    /// The signs below its name: kind, link, cache, cells.
    pub fn signs(&self) -> Vec<String> {
        let mut signs = vec![self.kind.label()];
        signs.extend(self.link.as_ref().map(|link| link.words.clone()));
        signs.extend(self.cache.filter(|cache| *cache != Cache::Unknown).map(|cache| cache.short().to_owned()));
        signs.extend(self.cells.map(str::to_owned));
        signs
    }

    /// One fact in each line, for a card or a report.
    pub fn facts(&self) -> Vec<(&'static str, String)> {
        let mut facts = vec![("Kind", self.kind.label())];
        if let Some(link) = &self.link {
            facts.push(("Link", link.held_back.as_ref().map_or_else(|| link.words.clone(), |more| format!("{}. The drive could do {more}, its slot or the processor holds it back", link.words))));
        }
        facts.extend(self.cache.map(|cache| ("Cache", cache.words())));
        facts.extend(self.cells.map(|cells| ("Memory cells", cells_words(cells))));
        facts.extend(self.brand.map(|brand| ("Brand", brand.to_owned())));
        facts.push(("Model", if self.name == self.model { self.model.clone() } else { format!("{} ({})", self.name, self.model) }));
        facts.push(("Year", self.year.map_or_else(|| "the drive does not tell when it was made".to_owned(), |year| format!("the model came out in about {year}; no drive tells the day it was made"))));
        if let Some(hours) = self.hours {
            let starts = self.starts.map(|starts| format!(", in {} starts", crate::widgets::group_thousands(starts))).unwrap_or_default();
            facts.push(("In use", format!("{} hours{starts}", crate::widgets::group_thousands(hours))));
        }
        facts.extend(self.written.map(|bytes| ("Written", crate::widgets::fmt_bytes(bytes.min(u128::from(u64::MAX)) as u64))));
        facts.extend((!self.firmware.is_empty()).then(|| ("Firmware", self.firmware.clone())));
        facts.extend((!self.serial.is_empty()).then(|| ("Serial number", self.serial.clone())));
        facts
    }
}

fn cells_words(cells: &str) -> String {
    match cells {
        "MLC" => "MLC, 2 bits in each: lasts longest".to_owned(),
        "TLC" => "TLC, 3 bits in each: the usual choice".to_owned(),
        "QLC" => "QLC, 4 bits in each: cheaper, wears out sooner, slow once its quick part is full".to_owned(),
        _ => format!("{cells}, the maker has changed it over time"),
    }
}

fn of_nvme(smart: &NvmeSmart) -> Verdict {
    let left = 100u8.saturating_sub(smart.percentage_used);
    let (level, words) = match () {
        _ if smart.critical_warning & 0b1101 != 0 => (Level::Bad, "warns that it fails: save your files now".to_owned()),
        _ if smart.available_spare < smart.spare_threshold => (Level::Bad, "has no spare blocks left: save your files now".to_owned()),
        _ if smart.media_errors > 0 => (Level::Warn, format!("could not read {} blocks back", smart.media_errors)),
        _ if left == 0 => (Level::Warn, "has reached the end of its rated life".to_owned()),
        _ if left < 20 => (Level::Warn, format!("{left} % of its rated life left")),
        _ if left < 60 => (Level::Info, format!("used, {left} % of its rated life left")),
        _ => (Level::Good, format!("healthy, {left} % of its rated life left")),
    };
    Verdict { level, words, left: Some(left) }
}

fn of_ata(smart: &AtaSmart, kind: Kind) -> Verdict {
    let (moved, waiting, lost) = (smart.reallocated.unwrap_or(0), smart.pending.unwrap_or(0), smart.uncorrectable.unwrap_or(0));
    let (level, words) = match () {
        _ if smart.failing => (Level::Bad, "says itself that it will fail soon: save your files now".to_owned()),
        _ if waiting > 0 || lost > 0 => (Level::Bad, format!("has {} places it cannot read: save your files now", waiting.max(lost))),
        _ if moved > 0 => (Level::Warn, format!("has replaced {moved} bad places, watch whether that grows")),
        _ => match smart.left {
            Some(left) if left < 20 => (Level::Warn, format!("{left} % of its rated life left")),
            Some(left) => (Level::Good, format!("healthy, {left} % of its rated life left")),
            None if matches!(kind, Kind::HardDisk(_)) && smart.hours.unwrap_or(0) > 40_000 => (Level::Info, "no errors, but it has turned for more than 40 000 hours".to_owned()),
            None => (Level::Good, "healthy, no bad places".to_owned()),
        },
    };
    Verdict { level, words, left: smart.left }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::specs::{AtaIdentify, NvmeIdentify, PciDevice};

    #[test]
    fn models_are_found_by_what_they_call_themselves() {
        let name = |model: &str| book(model).map(|known| (known.name, known.cache));
        assert_eq!(name("SAMSUNG MZVLB512HAJQ-000H1"), Some(("Samsung PM981", Some(true))));
        assert_eq!(name("Samsung SSD 980 PRO 1TB"), Some(("Samsung 980 PRO", Some(true))));
        assert_eq!(name("Samsung SSD 980 1TB"), Some(("Samsung 980", Some(false))));
        assert_eq!(name("Samsung SSD 970 EVO Plus 500GB").unwrap().0, "Samsung 970 EVO Plus");
        assert_eq!(name("WDC WDS100T2B0C-00PXH0").unwrap().0, "WD Blue SN550");
        assert_eq!(name("WDC WDS500G2B0A-00SM50").unwrap().0, "WD Blue 3D");
        assert_eq!(name("WD_BLACK SN850X 1000GB").unwrap().0, "WD Black SN850X");
        assert_eq!(name("CT1000P3PSSD8").unwrap().0, "Crucial P3 Plus");
        assert_eq!(name("CT500P3SSD8").unwrap().0, "Crucial P3");
        assert_eq!(name("KINGSTON SNV2S1000G").unwrap().0, "Kingston NV2");
        assert_eq!(name("WDC WD10EZEX-08WN4A0"), Some(("WD Blue", None)));
        assert_eq!(name("ST3500418AS"), None);
        assert_eq!(name(""), None);
    }

    #[test]
    fn brands_come_from_the_name_or_the_controller() {
        assert_eq!(brand("SAMSUNG MZVLB512HAJQ-000H1", 0), Some("Samsung"));
        assert_eq!(brand("WDC WD10EZEX-08WN4A0", 0), Some("Western Digital"));
        assert_eq!(brand("ST1000LM035-1RK172", 0), Some("Seagate"));
        assert_eq!(brand("CT500MX500SSD1", 0), Some("Crucial"));
        assert_eq!(brand("STRANGE DISK", 0), None);
        assert_eq!(brand("SSD 512GB", 0x1c5c), Some("SK hynix"));
        assert_eq!(brand("CTRL", 0), None);
    }

    #[test]
    fn every_entry_of_the_book_makes_sense() {
        for (n, model) in BOOK.iter().enumerate() {
            assert!((2010..=2026).contains(&model.year) && model.key == model.key.to_uppercase() && !model.name.is_empty(), "{model:?}");
            assert!(!BOOK[..n].iter().any(|other| other.key == model.key), "{} twice", model.key);
        }
    }

    fn drive(model: &str, bus: &str) -> DriveHealth {
        DriveHealth { model: model.to_owned(), bus_type: bus.to_owned(), ..DriveHealth::default() }
    }

    #[test]
    fn kinds_links_and_caches() {
        let pci = |cur_gen, max_gen| Some(PciDevice { cur_gen, cur_lanes: 4, max_gen, max_lanes: 4, ..PciDevice::default() });
        let wants = |mib| Some(NvmeIdentify { wants_mib: mib, ..NvmeIdentify::default() });
        let slow = DiskSpec { pci: pci(3, 4), nvme: wants(64), ..DiskSpec::default() };
        let about = About::of(&drive("Some new SSD", "NVMe"), Some(&slow));
        assert_eq!((about.kind, about.cache), (Kind::Nvme, Some(Cache::Less(64))));
        let link = about.link.unwrap();
        assert_eq!((link.words.as_str(), link.held_back.as_deref()), ("PCIe 3.0 x4", Some("PCIe 4.0 x4")));
        // one that is known not to have its own, although it asks for nothing
        let about = About::of(&drive("WDC PC SN520 SDAPNUW-256G-1006", "NVMe"), Some(&DiskSpec { pci: pci(3, 3), nvme: wants(0), ..DiskSpec::default() }));
        assert_eq!((about.cache, about.year), (Some(Cache::Less(0)), Some(2018)));
        assert!(about.link.unwrap().held_back.is_none());
        let sata = |rpm, now, most| DiskSpec { ata: Some(AtaIdentify { rpm, speed_now: now, speed_most: most, ..AtaIdentify::default() }), ..DiskSpec::default() };
        let about = About::of(&drive("CT500MX500SSD1", "SATA"), Some(&sata(1, 2, 3)));
        assert_eq!((about.kind, about.link.as_ref().unwrap().words.as_str()), (Kind::SataSsd, "SATA 3 Gb/s (generation 2)"));
        assert_eq!(about.link.unwrap().held_back.as_deref(), Some("SATA 6 Gb/s"));
        let about = About::of(&drive("ST1000LM035-1RK172", "SATA"), Some(&sata(5400, 3, 3)));
        assert_eq!((about.kind.label().as_str(), about.cache), ("Hard disk, 5400 rpm", None));
        assert_eq!(About::of(&drive("Msft Virtual Disk", "SAS"), None).kind, Kind::Virtual);
    }

    #[test]
    fn health_in_words() {
        let nvme = |used: u8, errors: u64| of_nvme(&NvmeSmart { percentage_used: used, media_errors: errors, available_spare: 100, spare_threshold: 10, ..NvmeSmart::default() });
        assert_eq!((nvme(3, 0).level, nvme(3, 0).left), (Level::Good, Some(97)));
        assert_eq!((nvme(85, 0).level, nvme(120, 0).left, nvme(3, 7).level), (Level::Warn, Some(0), Level::Warn));
        let ata = |smart: AtaSmart| of_ata(&smart, Kind::HardDisk(None)).level;
        assert_eq!(ata(AtaSmart::default()), Level::Good);
        assert_eq!(ata(AtaSmart { reallocated: Some(8), ..AtaSmart::default() }), Level::Warn);
        assert_eq!(ata(AtaSmart { pending: Some(1), ..AtaSmart::default() }), Level::Bad);
    }
}
