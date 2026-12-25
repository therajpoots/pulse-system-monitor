//! Finds out what a program or a driver keeps open for ever: which kind of thing it is, how much
//! memory is lost with it, and whose marks that memory carries. Windows' core counts all of that;
//! the files of the drivers are only searched for the marks when somebody asks.

use std::sync::{Arc, Mutex};

use crate::sources::proc::file_version_text;
use crate::sources::{kernel, win};
use crate::when;

/// So many handles of one program are no longer normal.
pub const MANY: u32 = 100_000;

/// One kind of thing that programs and drivers can keep open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kind {
    pub name: String,
    pub objects: u64,
    pub handles: u64,
}

/// Memory of the core with the same mark on it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tag {
    pub name: [u8; 4],
    pub blocks: u64,
    /// Bytes that may be moved to the drive, and bytes that stay in the memory.
    pub paged: u64,
    pub fixed: u64,
}

impl Tag {
    pub fn bytes(&self) -> u64 {
        self.paged + self.fixed
    }

    pub fn text(&self) -> String {
        self.name.iter().map(|byte| if (0x20..0x7F).contains(byte) { *byte as char } else { '?' }).collect::<String>().trim_end().to_owned()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Driver {
    pub name: String,
    pub path: String,
}

/// What a kind is, in words.
pub fn words_for(kind: &str) -> &'static str {
    match kind {
        "File" => "open files, folders and lines to devices",
        "Key" => "open places of the registry",
        "Event" => "signals between threads",
        "Thread" => "threads",
        "Process" => "programs that are kept in view, also ended ones",
        "Token" => "proofs of who somebody is",
        "Section" => "memory shared between programs",
        "Mutant" => "locks",
        "Semaphore" => "counters that programs wait for",
        "Timer" | "IRTimer" => "timers",
        "ALPC Port" => "lines between programs",
        "IoCompletion" | "IoCompletionReserve" => "queues for finished work of the drives and the network",
        "EtwRegistration" => "places that can report events",
        "WaitCompletionPacket" => "things a thread pool waits for",
        "TpWorkerFactory" => "groups of worker threads",
        "WindowStation" | "Desktop" => "desktops",
        "Directory" | "SymbolicLink" => "names of the core",
        "Job" => "groups of programs with limits",
        "DxgkSharedResource" | "DxgkSharedSyncObject" | "DxgkCompositionObject" => "pictures shared through the graphics card",
        _ => "",
    }
}

/// Marks of the core itself and what they stand on. They come with every open file.
const WITH_FILES: [(&[u8; 4], &str); 12] = [
    (b"File", "the open files themselves"),
    (b"FMfn", "their names, kept for the filter drivers"),
    (b"FMfc", "notes of the filter drivers about them"),
    (b"FMwi", "work that filter drivers have put off"),
    (b"FMsl", "notes of the filter drivers about them"),
    (b"IoNm", "their names"),
    (b"IoFE", "additions to them"),
    (b"NtfC", "their entries in the file system"),
    (b"NtFC", "their entries in the file system"),
    (b"Ntff", "their entries in the file system"),
    (b"NtfF", "their entries in the file system"),
    (b"NtFs", "their entries in the file system"),
];

/// Some other marks that people ask about.
const OTHERS: [(&[u8; 4], &str); 16] = [
    (b"MmSt", "files that are read into the memory"),
    (b"MmCa", "files that are read into the memory"),
    (b"CM31", "the registry"),
    (b"CM25", "the registry"),
    (b"Toke", "proofs of who somebody is"),
    (b"Thre", "threads"),
    (b"Proc", "programs"),
    (b"Even", "signals"),
    (b"EtwB", "buffers for event logs"),
    (b"Pool", "the memory manager itself"),
    (b"Vad ", "the memory map of the programs"),
    (b"VadS", "the memory map of the programs"),
    (b"Dxgk", "the graphics system of Windows"),
    (b"Gh05", "windows and pictures of the desktop"),
    (b"smNp", "the compressed memory"),
    (b"SmMs", "the compressed memory"),
];

fn meaning(tag: &[u8; 4]) -> &'static str {
    WITH_FILES.iter().chain(&OTHERS).find(|(name, _)| *name == tag).map_or("", |(_, words)| words)
}

/// A fault that is known, with what helps against it.
#[derive(Debug, PartialEq)]
pub struct Known {
    pub driver: &'static str,
    pub title: &'static str,
    pub text: &'static str,
    pub helps: &'static [&'static str],
    /// The page of Windows that switches the cause off, and what the button for it says.
    pub open: Option<(&'static str, &'static str)>,
    pub link: &'static str,
}

const KNOWN: [Known; 1] = [Known {
    driver: "wcifs.sys",
    title: "A known fault of Windows 11",
    text: "wcifs.sys is Windows' own driver for Windows Sandbox and containers. In the versions 25H2 and 26H2 it keeps every file open that a program reads inside of the stored system of the Sandbox. Disk scanners, searches through whole drives and coding assistants do that without meaning to. Microsoft knows about it; at the end of 2026 the repair had not arrived yet.",
    helps: &[
        "Restart the PC. Choose Restart and not Shut down: with the fast start of Windows a shutdown keeps the lost memory.",
        "If you use neither Windows Sandbox nor containers, switch \"Windows Sandbox\" off under \"Turn Windows features on or off\" and restart. Then it does not come back.",
        "If you need them, keep programs that search whole drives away from C:\\ProgramData\\Microsoft\\Windows\\Containers.",
    ],
    open: Some(("OptionalFeatures.exe", "Windows features")),
    link: "https://github.com/microsoft/Windows-Containers/issues/646",
}];

/// One mark of the report.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub tag: Tag,
    pub words: &'static str,
    /// Files of drivers in which this mark was found.
    pub drivers: Vec<String>,
    /// It goes with the things that are kept open.
    pub belongs: bool,
}

/// A driver whose marks go with what is kept open.
#[derive(Clone, Debug, PartialEq)]
pub struct Suspect {
    pub file: String,
    pub path: String,
    pub company: String,
    pub description: String,
    pub bytes: u64,
    pub tags: Vec<String>,
    pub known: Option<&'static Known>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Leak {
    /// Who holds it.
    pub pid: u32,
    pub name: String,
    pub handles: u64,
    pub kind: String,
    pub count: u64,
    /// Memory of the core that goes with it, and the part of it that never leaves the memory.
    pub lost: u64,
    pub fixed: u64,
    /// The most likely one first.
    pub suspects: Vec<Suspect>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub at: f64,
    /// The kinds with the most handles first.
    pub kinds: Vec<Kind>,
    pub handles: u64,
    pub paged: u64,
    pub fixed: u64,
    /// The largest marks first.
    pub rows: Vec<Row>,
    pub leak: Option<Leak>,
    /// Programs with the most handles.
    pub holders: Vec<(u32, String, u32)>,
}

/// Whether a mark appears as often as the things that are kept open, or two to four times as often.
fn goes_with(blocks: u64, count: u64) -> bool {
    if count == 0 {
        return false;
    }
    let times = blocks as f64 / count as f64;
    let nearest = times.round().clamp(1.0, 4.0);
    (times / nearest - 1.0).abs() <= 0.04
}

fn belongs(tag: &Tag, kind: &str, count: u64) -> bool {
    goes_with(tag.blocks, count) || (kind == "File" && tag.blocks * 2 >= count && WITH_FILES.iter().any(|(name, _)| **name == tag.name))
}

/// The drivers of Windows that have to do with every open file.
fn is_core(file: &str) -> bool {
    ["ntoskrnl.exe", "ntfs.sys", "fltmgr.sys", "hal.dll", "ksecdd.sys", "refs.sys", "fastfat.sys", "exfat.sys"].iter().any(|core| file.eq_ignore_ascii_case(core))
}

/// Searches the files of the drivers for marks. `read` hands over a file.
fn owners(wanted: &[[u8; 4]], drivers: &[Driver], mut read: impl FnMut(&str) -> Option<Vec<u8>>) -> Vec<Vec<String>> {
    let mut found = vec![Vec::new(); wanted.len()];
    if wanted.is_empty() {
        return found;
    }
    let mut first = [false; 256];
    wanted.iter().for_each(|tag| first[tag[0] as usize] = true);
    for driver in drivers {
        let Some(bytes) = read(&driver.path) else { continue };
        let mut seen = vec![false; wanted.len()];
        for (at, byte) in bytes.iter().enumerate() {
            if !first[*byte as usize] {
                continue;
            }
            let Some(four) = bytes.get(at..at + 4) else { break };
            for (tag, seen) in wanted.iter().zip(&mut seen) {
                *seen |= four == tag;
            }
        }
        for (names, _) in found.iter_mut().zip(seen).filter(|(_, seen)| *seen) {
            names.push(driver.name.clone());
        }
    }
    found
}

/// Puts the sums together. `holders`: programs with their handles, the most first.
fn assemble(at: f64, mut kinds: Vec<Kind>, mut tags: Vec<Tag>, holders: Vec<(u32, String, u32)>, drivers: &[Driver], read: impl FnMut(&str) -> Option<Vec<u8>>) -> Report {
    const ROWS: usize = 24;
    kinds.sort_by(|a, b| b.handles.cmp(&a.handles).then_with(|| a.name.cmp(&b.name)));
    tags.sort_by_key(|tag| std::cmp::Reverse(tag.bytes()));
    let handles = kinds.iter().map(|kind| kind.handles).sum();
    let (paged, fixed) = tags.iter().fold((0, 0), |(paged, fixed), tag| (paged + tag.paged, fixed + tag.fixed));
    let mut report = Report { at, handles, paged, fixed, holders, ..Report::default() };
    let leak = report.holders.first().filter(|(_, _, held)| *held >= MANY).zip(kinds.first()).map(|((pid, name, held), kind)| Leak {
        pid: *pid,
        name: name.clone(),
        handles: u64::from(*held),
        kind: kind.name.clone(),
        // the others share the rest; a few thousand do not change the picture
        count: kind.handles.min(u64::from(*held)),
        ..Leak::default()
    });
    report.kinds = kinds;
    let goes = |tag: &Tag| leak.as_ref().is_some_and(|leak| belongs(tag, &leak.kind, leak.count));
    let mut chosen: Vec<Tag> = tags.iter().copied().filter(|tag| goes(tag)).collect();
    chosen.extend(tags.iter().copied().filter(|tag| !goes(tag)).take(ROWS.saturating_sub(chosen.len()).max(8)));
    let unknown: Vec<[u8; 4]> = chosen.iter().filter(|tag| meaning(&tag.name).is_empty()).map(|tag| tag.name).collect();
    let mut names = owners(&unknown, drivers, read).into_iter();
    let mut rows: Vec<Row> = chosen
        .into_iter()
        .map(|tag| {
            let words = meaning(&tag.name);
            let drivers = if words.is_empty() { names.next().unwrap_or_default() } else { Vec::new() };
            Row { belongs: goes(&tag), tag, words, drivers }
        })
        .collect();
    if let Some(mut leak) = leak {
        // what else a driver took belongs to the same trouble when most of its marks do
        let guilty: Vec<String> = rows.iter().filter(|row| row.belongs && row.drivers.len() == 1).map(|row| row.drivers[0].clone()).filter(|file| !is_core(file)).collect();
        for row in rows.iter_mut().filter(|row| row.drivers.len() == 1 && row.tag.blocks * 5 >= leak.count) {
            row.belongs |= guilty.contains(&row.drivers[0]);
        }
        for row in rows.iter().filter(|row| row.belongs) {
            leak.lost += row.tag.bytes();
            leak.fixed += row.tag.fixed;
            for file in row.drivers.iter().filter(|file| !is_core(file) && row.drivers.len() <= 2) {
                let suspect = match leak.suspects.iter_mut().find(|suspect| suspect.file == *file) {
                    Some(suspect) => suspect,
                    None => {
                        let path = drivers.iter().find(|driver| driver.name == *file).map(|driver| driver.path.clone()).unwrap_or_default();
                        leak.suspects.push(Suspect {
                            file: file.clone(),
                            company: file_version_text(&path, "CompanyName").unwrap_or_default(),
                            description: file_version_text(&path, "FileDescription").unwrap_or_default(),
                            path,
                            bytes: 0,
                            tags: Vec::new(),
                            known: KNOWN.iter().find(|known| known.driver.eq_ignore_ascii_case(file)),
                        });
                        leak.suspects.last_mut().expect("just added")
                    }
                };
                suspect.bytes += row.tag.bytes();
                suspect.tags.push(row.tag.text());
            }
        }
        leak.suspects.sort_by(|a, b| b.tags.len().cmp(&a.tags.len()).then(b.bytes.cmp(&a.bytes)));
        report.leak = Some(leak);
    }
    rows.sort_by(|a, b| b.belongs.cmp(&a.belongs).then(b.tag.bytes().cmp(&a.tag.bytes())));
    report.rows = rows;
    report
}

/// Takes about a second, most of it for the files of the drivers.
pub fn read() -> Report {
    let mut table = win::process_table(&mut Vec::new());
    table.sort_by_key(|row| std::cmp::Reverse(row.handles));
    let holders = table.into_iter().take(12).map(|row| (row.pid, row.name, row.handles)).collect();
    let file = |path: &str| std::fs::metadata(path).ok().filter(|about| about.len() < 40 << 20).and_then(|_| std::fs::read(path).ok());
    assemble(when::now(), kernel::kinds(), kernel::tags(), holders, &kernel::drivers(), file)
}

// ---- for the page ---------------------------------------------------------------------------

#[derive(Default)]
pub struct State {
    pub report: Option<Arc<Report>>,
    pub reading: bool,
}

pub type Hub = Arc<Mutex<State>>;

/// Looks on a thread of its own, unless that is going on already.
pub fn refresh(hub: &Hub, ctx: &egui::Context) {
    let Ok(mut state) = hub.lock() else { return };
    if state.reading {
        return;
    }
    let (shared, ctx) = (Arc::clone(hub), ctx.clone());
    state.reading = std::thread::Builder::new()
        .name("leak finder".to_owned())
        .spawn(move || {
            win::step_back(false);
            let report = read();
            #[cfg(feature = "samples")]
            let report = if std::env::var_os("PULSE_SAMPLE_LEAK").is_some() { samples::report() } else { report };
            if let Ok(mut state) = shared.lock() {
                state.report = Some(Arc::new(report));
                state.reading = false;
            }
            ctx.request_repaint();
        })
        .is_ok();
}

/// The sums of the PC on which the fault of wcifs.sys was found, for pictures.
#[cfg(any(test, feature = "samples"))]
mod samples {
    use super::*;

    pub const MIB: u64 = 1 << 20;

    pub fn kinds() -> Vec<Kind> {
        let row = |name: &str, objects: u64, handles: u64| Kind { name: name.to_owned(), objects, handles };
        vec![
            row("Event", 31_004, 34_882),
            row("File", 2_063_112, 2_045_194),
            row("Key", 11_210, 12_940),
            row("Thread", 6_133, 7_922),
            row("Section", 9_114, 6_480),
            row("ALPC Port", 5_870, 6_020),
            row("EtwRegistration", 28_112, 27_901),
            row("Semaphore", 9_803, 9_410),
            row("Token", 2_704, 2_230),
            row("Process", 341, 1_904),
        ]
    }

    pub fn tags() -> Vec<Tag> {
        let row = |name: &[u8; 4], blocks: u64, paged: u64, fixed: u64| Tag { name: *name, blocks, paged: paged * MIB, fixed: fixed * MIB };
        vec![
            row(b"FMfn", 8_650_000, 4_813, 0),
            row(b"File", 2_062_000, 0, 794),
            row(b"WCsc", 2_033_900, 0, 745),
            row(b"WCri", 1_990_100, 728, 0),
            row(b"IoNm", 2_050_300, 631, 0),
            row(b"NtfC", 2_061_100, 420, 0),
            row(b"FMfc", 2_049_000, 0, 373),
            row(b"IoFE", 4_081_000, 0, 311),
            row(b"WCfc", 1_460_800, 0, 290),
            row(b"FMwi", 2_035_000, 0, 248),
            row(b"WCse", 2_033_900, 124, 0),
            row(b"WCss", 2_033_900, 124, 0),
            row(b"MmSt", 61_000, 212, 0),
            row(b"EtwB", 410, 0, 118),
            row(b"Vgk1", 900, 0, 96),
            row(b"CM31", 7_500, 88, 0),
        ]
    }

    pub fn holders() -> Vec<(u32, String, u32)> {
        [(4, "System", 2_045_010), (7200, "explorer", 6_310), (5120, "msedge", 4_102), (2204, "Discord", 3_004), (1980, "svchost", 2_611)].map(|(pid, name, handles)| (pid, name.to_owned(), handles)).to_vec()
    }

    pub fn drivers() -> Vec<Driver> {
        let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
        ["wcifs.sys", "ntfs.sys", "vgk.sys"].map(|name| Driver { name: name.to_owned(), path: format!(r"{windows}\System32\drivers\{name}") }).to_vec()
    }

    pub fn file(path: &str) -> Option<Vec<u8>> {
        match path.rsplit('\\').next()? {
            "wcifs.sys" => Some(b"..WCsc..WCfc..WCri..WCse..WCss..".to_vec()),
            "vgk.sys" => Some(b"Vgk1".to_vec()),
            _ => Some(b"NtfC File".to_vec()),
        }
    }

    #[cfg(feature = "samples")]
    pub fn report() -> Report {
        assemble(when::now(), kinds(), tags(), holders(), &drivers(), file)
    }
}

#[cfg(test)]
mod tests {
    use super::samples::MIB;
    use super::*;

    #[test]
    fn the_faulty_driver_is_named() {
        let report = assemble(1.0, samples::kinds(), samples::tags(), samples::holders(), &samples::drivers(), samples::file);
        let leak = report.leak.as_ref().unwrap();
        assert_eq!((leak.pid, leak.kind.as_str(), leak.count), (4, "File", 2_045_010));
        assert_eq!(leak.suspects.iter().map(|suspect| suspect.file.as_str()).collect::<Vec<_>>(), ["wcifs.sys"]);
        assert_eq!(leak.suspects[0].tags.len(), 5);
        assert_eq!(leak.suspects[0].known.map(|known| known.driver), Some("wcifs.sys"));
        // everything that goes with the files, and nothing of the others
        assert_eq!(leak.lost, (4_813 + 794 + 745 + 728 + 631 + 420 + 373 + 311 + 290 + 248 + 124 + 124) * MIB);
        assert_eq!(leak.fixed, (794 + 745 + 373 + 311 + 290 + 248) * MIB);
        assert!(report.rows.iter().filter(|row| row.belongs).count() == 12 && report.rows[0].tag.text() == "FMfn");
        assert_eq!(report.kinds[0].name, "File");
    }

    #[test]
    fn a_healthy_pc_has_no_leak() {
        let holders = vec![(4, "System".to_owned(), 9_000), (9, "a".to_owned(), 5_000)];
        let report = assemble(1.0, samples::kinds()[2..].to_vec(), samples::tags()[12..].to_vec(), holders, &[], |_| None);
        assert_eq!(report.leak, None);
        assert!(report.rows.iter().all(|row| !row.belongs) && report.rows.len() == 4);
    }

    #[test]
    fn a_program_that_leaks_has_no_driver() {
        let kinds = vec![Kind { name: "Event".to_owned(), objects: 500_000, handles: 510_000 }, Kind { name: "File".to_owned(), objects: 9_000, handles: 9_000 }];
        let tags = vec![Tag { name: *b"Even", blocks: 505_000, paged: 0, fixed: 64 * MIB }, Tag { name: *b"File", blocks: 9_000, paged: 0, fixed: 4 * MIB }];
        let report = assemble(1.0, kinds, tags, vec![(77, "leaky".to_owned(), 500_000)], &[], |_| None);
        let leak = report.leak.unwrap();
        assert_eq!((leak.name.as_str(), leak.kind.as_str(), leak.lost), ("leaky", "Event", 64 * MIB));
        assert!(leak.suspects.is_empty());
    }

    #[test]
    fn counts_go_together() {
        assert!(goes_with(1_000, 1_000) && goes_with(2_050, 1_000) && goes_with(3_970, 1_000));
        assert!(!goes_with(1_300, 1_000) && !goes_with(500, 1_000) && !goes_with(9_000, 1_000) && !goes_with(5, 0));
        assert_eq!(Tag { name: *b"Vad ", ..Tag::default() }.text(), "Vad");
    }

    /// What this PC keeps: `cargo test leaks_here -- --ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn leaks_here() {
        let begun = std::time::Instant::now();
        let report = read();
        println!("{:?}, {} handles, paged {} MiB, fixed {} MiB", begun.elapsed(), report.handles, report.paged / MIB, report.fixed / MIB);
        println!("{:#?}", report.leak);
        for row in &report.rows {
            println!("{} {} {} {} MiB {:?} {}", if row.belongs { "*" } else { " " }, row.tag.text(), row.tag.blocks, row.tag.bytes() / MIB, row.drivers, row.words);
        }
    }
}
