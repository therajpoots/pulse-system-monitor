//! What fills a drive: every folder with the room it takes, the biggest files, what they are and
//! when they came. A few threads read the names and sizes while the page is open; no file is
//! opened and nothing is written down.

use std::collections::HashSet;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::sources::folder::{Item, Reader};
use crate::sources::win;

/// Days that count as new.
pub const DAYS: usize = 30;
/// As many of the biggest files are known by name.
const KEPT: usize = 2_000;
/// No folder.
pub const NONE: u32 = u32::MAX;
const DAY_S: i64 = 86_400;
const MIB: u64 = 1_048_576;

// ---- what files are -------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(u8)]
pub enum What {
    Models,
    Media,
    Pictures,
    Archives,
    Images,
    Programs,
    Documents,
    Data,
    Memory,
    Other,
}

impl What {
    pub const ALL: [What; 10] = [
        What::Models,
        What::Media,
        What::Pictures,
        What::Archives,
        What::Images,
        What::Programs,
        What::Documents,
        What::Data,
        What::Memory,
        What::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            What::Models => "AI models and data sets",
            What::Media => "Videos and music",
            What::Pictures => "Pictures",
            What::Archives => "Archives and installers",
            What::Images => "Virtual and disk images",
            What::Programs => "Programs",
            What::Documents => "Documents",
            What::Data => "Code, databases, logs",
            What::Memory => "Memory files of the system",
            What::Other => "Other files",
        }
    }

    /// The endings behind it.
    pub fn hint(self) -> &'static str {
        match self {
            What::Models => "safetensors, pt, pth, ckpt, gguf, onnx, npy, npz, h5, parquet, arrow, pkl, and what Hugging Face, Ollama and Torch load",
            What::Media => "mp4, mkv, mov, avi, webm, mp3, wav, flac, m4a and others",
            What::Pictures => "jpg, png, tif, webp, heic, psd, svg, camera and microscope formats",
            What::Archives => "zip, 7z, rar, gz, xz, zst, msi, msix, cab, whl, jar, nupkg",
            What::Images => "vhdx (Linux in Windows, Docker, virtual machines), vmdk, vdi, qcow2, iso, wim",
            What::Programs => "exe, dll, sys, so, pyd, lib, pdb and what compilers leave behind",
            What::Documents => "pdf, Word, Excel, PowerPoint, txt, md, epub, mail archives",
            What::Data => "json, csv, xml, db, sqlite, log, dat, bin and source code",
            What::Memory => "pagefile.sys, hiberfil.sys and swapfile.sys",
            What::Other => "everything with another ending or none",
        }
    }
}

/// Sorts a file by its ending.
pub fn what_is(name: &str, bytes: u64) -> What {
    let Some((_, ending)) = name.rsplit_once('.') else {
        return if name == "swapfile" && bytes > 64 * MIB { What::Memory } else { What::Other };
    };
    let mut low = [0u8; 12];
    if ending.is_empty() || ending.len() > low.len() {
        return What::Other;
    }
    for (to, from) in low.iter_mut().zip(ending.bytes()) {
        *to = from.to_ascii_lowercase();
    }
    match &low[..ending.len()] {
        b"safetensors" | b"pt" | b"pth" | b"ckpt" | b"gguf" | b"ggml" | b"onnx" | b"tflite" | b"npy" | b"npz" | b"h5" | b"hdf5" | b"parquet" | b"arrow" | b"tfrecord" | b"pkl" | b"pickle"
        | b"mat" | b"engine" | b"caffemodel" | b"weights" | b"keras" | b"pdparams" => What::Models,
        // TypeScript and the recordings of television boxes share an ending
        b"ts" if bytes >= 20 * MIB => What::Media,
        b"mp4" | b"mkv" | b"mov" | b"avi" | b"webm" | b"wmv" | b"m4v" | b"mpg" | b"mpeg" | b"flv" | b"m2ts" | b"vob" | b"mp3" | b"wav" | b"flac" | b"aac" | b"m4a" | b"ogg" | b"opus" | b"wma" => {
            What::Media
        }
        b"jpg" | b"jpeg" | b"png" | b"gif" | b"bmp" | b"tif" | b"tiff" | b"webp" | b"heic" | b"avif" | b"svg" | b"psd" | b"ico" | b"raw" | b"cr2" | b"cr3" | b"nef" | b"arw" | b"dng" | b"exr"
        | b"hdr" | b"xcf" | b"dcm" | b"svs" | b"czi" | b"nd2" | b"lif" | b"ndpi" => What::Pictures,
        b"zip" | b"7z" | b"rar" | b"gz" | b"tgz" | b"xz" | b"zst" | b"bz2" | b"lz4" | b"br" | b"tar" | b"cab" | b"msi" | b"msp" | b"msix" | b"msixbundle" | b"appx" | b"appxbundle" | b"whl"
        | b"conda" | b"jar" | b"nupkg" | b"vsix" | b"crate" | b"apk" | b"deb" | b"rpm" | b"appimage" | b"snap" | b"asar" | b"pak" => What::Archives,
        b"vhdx" | b"vhd" | b"avhdx" | b"vmdk" | b"vdi" | b"qcow2" | b"iso" | b"img" | b"wim" | b"esd" | b"swm" | b"ova" | b"dmg" => What::Images,
        b"exe" | b"dll" | b"sys" | b"so" | b"dylib" | b"pyd" | b"pyc" | b"lib" | b"a" | b"o" | b"obj" | b"rlib" | b"rmeta" | b"pdb" | b"node" | b"wasm" | b"ocx" | b"drv" | b"mui" | b"cpl"
        | b"scr" | b"efi" | b"cat" | b"mum" | b"manifest" | b"class" | b"com" | b"winmd" | b"pri" | b"ko" | b"cubin" | b"ptx" => What::Programs,
        b"pdf" | b"doc" | b"docx" | b"xls" | b"xlsx" | b"xlsm" | b"ppt" | b"pptx" | b"odt" | b"ods" | b"odp" | b"rtf" | b"txt" | b"md" | b"epub" | b"one" | b"pst" | b"ost" | b"eml" | b"msg"
        | b"html" | b"htm" | b"mht" | b"tex" | b"chm" | b"rst" => What::Documents,
        b"json" | b"jsonl" | b"csv" | b"tsv" | b"xml" | b"yaml" | b"yml" | b"toml" | b"ini" | b"db" | b"db3" | b"sqlite" | b"sqlite3" | b"mdb" | b"accdb" | b"mdf" | b"ldf" | b"edb" | b"log"
        | b"etl" | b"evtx" | b"dat" | b"bin" | b"bak" | b"dmp" | b"wal" | b"ldb" | b"sst" | b"idx" | b"pack" | b"py" | b"js" | b"mjs" | b"map" | b"ts" | b"tsx" | b"jsx" | b"css" | b"c" | b"h"
        | b"cpp" | b"hpp" | b"cc" | b"cs" | b"rs" | b"go" | b"java" | b"kt" | b"rb" | b"php" | b"lua" | b"sh" | b"ps1" | b"bat" | b"ipynb" | b"sql" | b"r" | b"m" | b"journal" => What::Data,
        _ => What::Other,
    }
}

/// The files Windows keeps memory in; they lie at the top of a drive.
fn holds_memory(name: &str) -> bool {
    ["pagefile.sys", "hiberfil.sys", "swapfile.sys"].iter().any(|n| name.eq_ignore_ascii_case(n))
}

/// Folders of programs that load AI models and give them names without an ending.
fn keeps_models(path: &str) -> bool {
    let low = path.replace('/', "\\").to_ascii_lowercase();
    [r"\huggingface\", r"\.ollama\models", r"\torch\hub", r"\.lmstudio\models", r"\lm-studio\models", r"\modelscope\"].iter().any(|part| low.contains(part) || low.ends_with(part.trim_end_matches('\\')))
}

/// What is worth knowing about a file or folder before anybody deletes it.
pub fn about(path: &str) -> Option<&'static str> {
    let low = path.replace('/', "\\").to_ascii_lowercase();
    let name = low.rsplit('\\').next().unwrap_or_default();
    let known = match name {
        "pagefile.sys" => "Memory that does not fit into the RAM. Windows makes it as large as it needs; its size is set under Virtual memory.",
        "hiberfil.sys" => "Holds the memory while the PC hibernates. Switching hibernation off (powercfg /h off, as administrator) removes it.",
        "swapfile.sys" => "Memory of store apps that are in the background. Belongs to the page file.",
        "swapfile" => "Memory that does not fit into the RAM. Its size is set by the system's administrator.",
        "ext4.vhdx" => "The disk of a Linux system in Windows (WSL). It grows with its files and does not shrink by itself: \"wsl --manage <name> --set-sparse true\" gives the room back.",
        "docker_data.vhdx" => "All images and containers of Docker. \"docker system prune\" empties it; it shrinks after \"Clean / Purge data\" in Docker's settings.",
        "windows.edb" | "windows.db" if low.contains(r"\search\") => "The search index of Windows. \"Rebuild\" in the indexing options makes it small again.",
        "memory.dmp" => "The memory at the last blue screen. It can go when nobody looks into that crash any more; the Clean page removes it.",
        "winsxs" if low.contains(r"\windows\") => "Parts of Windows for repairs and updates, many of them the same files as in System32. Never delete it by hand: \"Component store cleanup\" on the Clean page does it the right way.",
        "installer" if low.ends_with(r"\windows\installer") => "Needed to repair, update and remove programs. Do not delete it.",
        "softwaredistribution" => "What Windows Update loaded. The Clean page empties it.",
        "windows.old" => "The Windows from before the last big update. The Clean page can remove it.",
        "$recycle.bin" => "What lies in the Recycle Bin. Emptying the bin gives the room back.",
        "system volume information" => "Restore points and other things only Windows may look into.",
        "driverstore" => "All drivers Windows knows. Old graphics drivers can be removed with Disk Cleanup.",
        "huggingface" => "Models and data sets that Hugging Face programs loaded. What is needed again is loaded again.",
        ".ollama" => "Models of Ollama. \"ollama rm <name>\" removes one.",
        ".lmstudio" | "lm-studio" => "Models of LM Studio; remove them in the program.",
        "node_modules" => "Packages of a JavaScript project. \"npm install\" brings them back.",
        "site-packages" => "Python packages. pip or uv installs them again.",
        "pkgs" if low.contains("conda") => "Packages conda keeps. \"conda clean --all\" empties it.",
        "registry" if low.contains(r"\.cargo\") => "Packages Rust programs were built from. Loaded again when needed.",
        ".gradle" | ".m2" | ".nuget" => "Packages of the build tools. Loaded again when needed.",
        "steamapps" => "Games of Steam. Remove them in Steam.",
        "package cache" if low.contains(r"\programdata\") => "Setup files that Visual Studio and others need to repair themselves.",
        "temp" if low.ends_with(r"\appdata\local\temp") => "Temporary files of programs. The Clean page removes the old ones.",
        "pip" | "uv" if low.contains(r"\appdata\local\") || low.contains(r"\.cache\") => "Python packages kept for the next installation. \"pip cache purge\" or \"uv cache clean\" empties it.",
        "docker" if low.ends_with(r"\var\lib\docker") => "All images and containers of Docker. \"docker system prune\" empties it.",
        "journal" if low.ends_with(r"\var\log\journal") => "The system's log. \"journalctl --vacuum-size=200M\" as administrator makes it small.",
        "archives" if low.ends_with(r"\apt\archives") => "Packages that are already installed. \"sudo apt clean\" removes them.",
        "flatpak" if low.ends_with(r"\var\lib\flatpak") => "Programs installed with Flatpak. \"flatpak uninstall --unused\" removes what nobody needs.",
        _ => "",
    };
    if !known.is_empty() {
        return Some(known);
    }
    match name.rsplit_once('.').map(|(_, ending)| ending) {
        Some("vhdx" | "vhd" | "vmdk" | "vdi" | "qcow2") => Some("The disk of a virtual machine. Remove it in the program that made it."),
        Some("ost") => Some("Outlook's copy of a mailbox. It comes back from the server."),
        Some("pst") => Some("A mail archive of Outlook. It exists only here."),
        _ if name.starts_with(".venv") || name == "venv" => Some("The Python packages of one project. Can be made again with pip or uv."),
        _ if low.ends_with(r"\target\debug") || low.ends_with(r"\target\release") => Some("What the Rust compiler built. \"cargo clean\" removes it."),
        _ => None,
    }
}

/// Whether Pulse offers to move a file away: nothing that belongs to the system or to programs.
pub fn may_move(path: &str) -> bool {
    let low = path.replace('/', "\\").to_ascii_lowercase();
    if cfg!(not(windows)) {
        return std::env::var("HOME").is_ok_and(|home| home.len() > 1 && path.starts_with(&format!("{home}/")));
    }
    let inside = low.get(2..).unwrap_or_default();
    let system = [
        r"\windows\",
        r"\program files\",
        r"\program files (x86)\",
        r"\programdata\",
        r"\$recycle.bin\",
        r"\system volume information\",
        r"\recovery\",
        r"\windows.old\",
        r"\$windows.~bt\",
        r"\$windows.~ws\",
    ];
    !(system.iter().any(|s| inside.starts_with(s)) || low.contains(r"\pulse-data\") || inside.matches('\\').count() == 1 && low.ends_with(".sys"))
}

// ---- the tree -------------------------------------------------------------------------------

/// A folder; its sums count everything below it.
#[derive(Clone, Copy)]
pub struct Folder {
    pub parent: u32,
    first: u32,
    next: u32,
    name_at: u32,
    /// Files in it and below, the ones directly in it, and the folders below.
    pub files: u32,
    pub own_files: u32,
    pub folders: u32,
    name_len: u16,
    /// What most of the room is, after a vote; see `mostly`.
    pub what: What,
    /// It could not be read.
    pub shut: bool,
    pub bytes: u64,
    /// Files directly in it.
    pub own: u64,
    /// Came in the last 30 days.
    pub fresh: u64,
    votes: u64,
}

impl Folder {
    /// The kind of files that clearly takes the most room.
    pub fn mostly(&self) -> Option<What> {
        (self.votes as f64 >= self.bytes as f64 * 0.4 && self.bytes > 0).then_some(self.what)
    }

    fn vote(&mut self, what: What, bytes: u64) {
        if self.what == what {
            self.votes += bytes;
        } else if self.votes >= bytes {
            self.votes -= bytes;
        } else {
            (self.what, self.votes) = (what, bytes - self.votes);
        }
    }
}

#[derive(Clone, Debug)]
pub struct BigFile {
    pub name: Box<str>,
    pub folder: u32,
    pub what: What,
    pub bytes: u64,
    pub created: i64,
    pub changed: i64,
}

/// Room and number of files.
pub type Sum = (u64, u32);

#[derive(Default)]
pub struct Tree {
    /// "C:" or, for the top of a Linux system, nothing.
    root: String,
    folders: Vec<Folder>,
    names: String,
    /// The biggest files; in order only after `finish`.
    pub big: Vec<BigFile>,
    /// Smaller files are not worth a name.
    least: u64,
    pub kinds: [Sum; What::ALL.len()],
    /// What came on each of the last days, today first.
    pub days: [Sum; DAYS],
    /// Folders that could not be read.
    pub shut: u32,
}

/// What one folder holds, before it goes into the tree.
#[derive(Default)]
struct Found {
    names: String,
    ends: Vec<usize>,
    files: u32,
    bytes: u64,
    fresh: u64,
    kinds: [Sum; What::ALL.len()],
    days: [Sum; DAYS],
    big: Vec<BigFile>,
}

impl Found {
    fn clear(&mut self) {
        self.names.clear();
        self.ends.clear();
        self.big.clear();
        (self.files, self.bytes, self.fresh) = (0, 0, 0);
        self.kinds = Default::default();
        self.days = Default::default();
    }

    /// `least` is the size from which a file is kept by name, `today` the number of the day.
    fn add(&mut self, item: &Item, models: bool, top: bool, least: u64, today: i64, offset: i64) {
        self.files += 1;
        self.bytes += item.bytes;
        let mut what = what_is(item.name, item.bytes);
        if models && item.bytes >= MIB {
            what = What::Models;
        } else if top && holds_memory(item.name) {
            what = What::Memory;
        }
        let kind = &mut self.kinds[what as usize];
        *kind = (kind.0 + item.bytes, kind.1 + 1);
        let age = today - (item.created + offset).div_euclid(DAY_S);
        if let Some(day) = usize::try_from(age).ok().and_then(|age| self.days.get_mut(age)) {
            *day = (day.0 + item.bytes, day.1 + 1);
            self.fresh += item.bytes;
        }
        if item.bytes >= least {
            self.big.push(BigFile { name: item.name.into(), folder: NONE, what, bytes: item.bytes, created: item.created, changed: item.changed });
        }
    }
}

impl Tree {
    pub fn new(root: &str) -> Self {
        let mut tree = Tree { root: root.trim_end_matches(['\\', '/']).to_owned(), least: MIB, ..Default::default() };
        tree.add_folder(NONE, "");
        tree
    }

    pub fn is_empty(&self) -> bool {
        self.folders.is_empty()
    }

    pub fn len(&self) -> usize {
        self.folders.len()
    }

    pub fn get(&self, id: u32) -> &Folder {
        &self.folders[id as usize]
    }

    /// Name of a folder; the drive for the first one.
    pub fn name(&self, id: u32) -> &str {
        let folder = self.get(id);
        match id {
            0 if self.root.is_empty() => "/",
            0 => &self.root,
            _ => &self.names[folder.name_at as usize..][..folder.name_len as usize],
        }
    }

    /// The way from the drive to a folder, the folder last.
    pub fn way(&self, id: u32) -> Vec<u32> {
        let mut way = vec![id];
        while let Some(parent) = way.last().map(|i| self.get(*i).parent).filter(|p| *p != NONE) {
            way.push(parent);
        }
        way.reverse();
        way
    }

    pub fn path(&self, id: u32) -> String {
        if id == 0 {
            return format!("{}{}", self.root, std::path::MAIN_SEPARATOR);
        }
        let mut path = self.root.clone();
        for part in self.way(id).into_iter().skip(1) {
            path.push(std::path::MAIN_SEPARATOR);
            path += self.name(part);
        }
        path
    }

    pub fn file_path(&self, file: &BigFile) -> String {
        let mut path = self.path(file.folder);
        if !path.ends_with(std::path::MAIN_SEPARATOR) {
            path.push(std::path::MAIN_SEPARATOR);
        }
        path + &file.name
    }

    /// The folders in a folder, the biggest first.
    pub fn children(&self, id: u32) -> Vec<u32> {
        let mut found = Vec::new();
        let mut at = self.get(id).first;
        while at != NONE {
            found.push(at);
            at = self.get(at).next;
        }
        found.sort_by_key(|c| std::cmp::Reverse(self.get(*c).bytes));
        found
    }

    /// Whether `id` is `above` or lies somewhere in it.
    pub fn lies_in(&self, mut id: u32, above: u32) -> bool {
        while id != above {
            id = self.get(id).parent;
            if id == NONE {
                return false;
            }
        }
        true
    }

    /// The folder with this path.
    pub fn find(&self, path: &str) -> Option<u32> {
        let rest = path.get(..self.root.len()).filter(|start| same(start, &self.root)).map(|_| &path[self.root.len()..])?;
        let mut at = 0;
        for part in rest.split(['\\', '/']).filter(|p| !p.is_empty()) {
            at = self.children(at).into_iter().find(|c| same(self.name(*c), part))?;
        }
        Some(at)
    }

    /// Goes down as long as one folder holds at least `share` of what the first one has.
    pub fn follow(&self, from: u32, share: f64, value: impl Fn(&Folder) -> u64) -> u32 {
        let least = value(self.get(from)) as f64 * share;
        let mut at = from;
        while let Some(most) = self.children(at).into_iter().max_by_key(|c| value(self.get(*c))).filter(|c| value(self.get(*c)) as f64 >= least.max(1.0)) {
            at = most;
        }
        at
    }

    fn add_folder(&mut self, parent: u32, name: &str) {
        let id = self.folders.len() as u32;
        let next = if parent == NONE { NONE } else { std::mem::replace(&mut self.folders[parent as usize].first, id) };
        let name_at = self.names.len() as u32;
        self.names += name;
        self.folders.push(Folder {
            parent,
            first: NONE,
            next,
            name_at,
            files: 0,
            own_files: 0,
            folders: 0,
            name_len: name.len() as u16,
            what: What::Other,
            shut: false,
            bytes: 0,
            own: 0,
            fresh: 0,
            votes: 0,
        });
    }

    /// Puts what a folder holds into the tree and adds it to everything above.
    fn insert(&mut self, id: u32, found: &mut Found) {
        let mut from = 0;
        for end in &found.ends {
            self.add_folder(id, &found.names[from..*end]);
            from = *end;
        }
        let own = &mut self.folders[id as usize];
        (own.own, own.own_files) = (found.bytes, found.files);
        let mut at = id;
        while at != NONE {
            let folder = &mut self.folders[at as usize];
            folder.bytes += found.bytes;
            folder.files += found.files;
            folder.folders += found.ends.len() as u32;
            folder.fresh += found.fresh;
            for (what, (bytes, _)) in What::ALL.into_iter().zip(found.kinds).filter(|(_, sum)| sum.0 > 0) {
                folder.vote(what, bytes);
            }
            at = folder.parent;
        }
        let pairs = self.kinds.iter_mut().zip(found.kinds).chain(self.days.iter_mut().zip(found.days));
        for (all, new) in pairs {
            *all = (all.0 + new.0, all.1 + new.1);
        }
        for mut file in found.big.drain(..).filter(|f| f.bytes >= self.least) {
            file.folder = id;
            self.big.push(file);
        }
        if self.big.len() > KEPT * 2 {
            self.trim();
        }
    }

    fn close(&mut self, id: u32) {
        self.folders[id as usize].shut = true;
        self.shut += 1;
    }

    /// Keeps the biggest files, in order.
    fn trim(&mut self) {
        self.big.sort_by_key(|f| std::cmp::Reverse(f.bytes));
        if self.big.len() > KEPT {
            self.big.truncate(KEPT);
            self.least = self.big.last().map_or(MIB, |f| f.bytes);
        }
    }

    fn finish(&mut self) {
        self.trim();
        self.folders.shrink_to_fit();
        self.names.shrink_to_fit();
        self.big.shrink_to_fit();
    }

    /// Forgets a file that is gone from the drive.
    pub fn take(&mut self, folder: u32, name: &str, today: i64, offset: i64) {
        let Some(at) = self.big.iter().position(|f| f.folder == folder && *f.name == *name) else { return };
        let file = self.big.remove(at);
        let own = &mut self.folders[folder as usize];
        (own.own, own.own_files) = (own.own.saturating_sub(file.bytes), own.own_files.saturating_sub(1));
        let age = usize::try_from(today - (file.created + offset).div_euclid(DAY_S)).ok().filter(|age| *age < DAYS);
        let mut up = folder;
        while up != NONE {
            let folder = &mut self.folders[up as usize];
            folder.bytes = folder.bytes.saturating_sub(file.bytes);
            folder.files = folder.files.saturating_sub(1);
            if age.is_some() {
                folder.fresh = folder.fresh.saturating_sub(file.bytes);
            }
            if folder.what == file.what {
                folder.votes = folder.votes.saturating_sub(file.bytes);
            }
            up = folder.parent;
        }
        let less = |sum: &mut Sum| *sum = (sum.0.saturating_sub(file.bytes), sum.1.saturating_sub(1));
        less(&mut self.kinds[file.what as usize]);
        if let Some(age) = age {
            less(&mut self.days[age]);
        }
    }
}

fn same(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.to_lowercase() == b.to_lowercase()
    } else {
        a == b
    }
}

// ---- reading a drive ------------------------------------------------------------------------

#[derive(Default)]
pub struct Map {
    /// "C:\" or "/"; empty before the first start.
    pub root: String,
    pub tree: Tree,
    pub running: bool,
    /// Somebody stopped it before it was through.
    pub stopped: bool,
    /// Unix time of the start, and how long it took.
    pub began: f64,
    pub seconds: f64,
    /// Room taken on the drive when it began.
    pub used: u64,
    /// Grows with every change worth drawing.
    pub version: u64,
    cancel: Arc<AtomicBool>,
    /// The first folder nobody reads yet, and how many are being read right now.
    next: u32,
    busy: u32,
    shown: Option<Instant>,
}

pub type Hub = Arc<Mutex<Map>>;

/// Numbers of files are spread well enough already.
#[derive(Default)]
struct Spread(u64);

impl Hasher for Spread {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ *b as u64).wrapping_mul(0x100_0000_01B3);
        }
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (n ^ (n >> 29)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

/// The number of today in local days.
pub fn today(now: f64, utc_offset: i64) -> i64 {
    (now as i64 + utc_offset).div_euclid(DAY_S)
}

/// Reads a drive from the beginning; what was known before is forgotten.
pub fn start(hub: &Hub, ctx: &egui::Context, root: &str, now: f64, utc_offset: i64) {
    let used = win::drive_room(root).map_or(0, |(free, size)| size.saturating_sub(free));
    let cancel = Arc::new(AtomicBool::new(false));
    if let Ok(mut map) = hub.lock() {
        map.cancel.store(true, Ordering::Relaxed);
        let version = map.version + 1;
        *map = Map { root: root.to_owned(), tree: Tree::new(root), running: true, began: now, used, version, cancel: Arc::clone(&cancel), ..Default::default() };
    }
    let run = Arc::new(Run { hub: Arc::clone(hub), ctx: ctx.clone(), cancel, began: Instant::now(), today: today(now, utc_offset), utc_offset, seen: Mutex::default() });
    let started = (0..readers()).filter(|_| {
        let run = Arc::clone(&run);
        std::thread::Builder::new().name("pulse-disk-map".to_owned()).spawn(move || {
            win::step_back(false);
            run.read();
        }).is_ok()
    });
    if let (0, Ok(mut map)) = (started.count(), hub.lock()) {
        map.running = false;
    }
}

/// Folders read at the same time: nearly all the time goes into waiting until one is open.
fn readers() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get() / 4).clamp(1, 4)
}

pub fn stop(hub: &Hub) {
    if let Ok(map) = hub.lock() {
        map.cancel.store(true, Ordering::Relaxed);
    }
}

/// Gives the memory back.
pub fn forget(hub: &Hub) {
    if let Ok(mut map) = hub.lock() {
        map.cancel.store(true, Ordering::Relaxed);
        *map = Map { version: map.version + 1, ..Default::default() };
    }
}

/// What the threads of one run share.
struct Run {
    hub: Hub,
    ctx: egui::Context,
    cancel: Arc<AtomicBool>,
    began: Instant,
    today: i64,
    utc_offset: i64,
    /// Files with several names count once.
    seen: Mutex<HashSet<u64, BuildHasherDefault<Spread>>>,
}

impl Run {
    fn is_new(&self, item: &Item) -> bool {
        const SHARED_FROM: u64 = 16 * 1024;
        item.bytes < SHARED_FROM || item.id == 0 || self.seen.lock().map_or(true, |mut seen| seen.insert(item.id))
    }

    /// Takes one folder after the other until none is left.
    fn read(&self) {
        let mut reader = Reader::default();
        let mut found = Found::default();
        let mut folder: Option<(u32, String, u64)> = None;
        loop {
            let mut readable = true;
            if let Some((id, path, least)) = &folder {
                found.clear();
                let models = keeps_models(path);
                readable = reader.list(path, &mut |item| {
                    if item.link {
                        return;
                    }
                    if item.folder {
                        found.names += item.name;
                        found.ends.push(found.names.len());
                    } else if self.is_new(item) {
                        found.add(item, models, *id == 0, *least, self.today, self.utc_offset);
                    }
                });
            }
            let Ok(mut map) = self.hub.lock() else { return };
            if !map.running || !Arc::ptr_eq(&map.cancel, &self.cancel) {
                return; // stopped, or another run took over
            }
            if let Some((id, ..)) = folder.take() {
                map.busy -= 1;
                map.tree.insert(id, &mut found);
                if !readable {
                    map.tree.close(id);
                }
            }
            if (map.next as usize) < map.tree.len() {
                folder = Some((map.next, map.tree.path(map.next), map.tree.least));
                map.next += 1;
                map.busy += 1;
            }
            // without a folder of its own a thread waits for what the others find
            let through = map.busy == 0;
            if through || self.cancel.load(Ordering::Relaxed) {
                map.tree.finish();
                (map.running, map.stopped) = (false, !through);
            }
            if !map.running || map.shown.map_or(true, |t| t.elapsed() > Duration::from_millis(400)) {
                map.shown = Some(Instant::now());
                map.seconds = self.began.elapsed().as_secs_f64();
                map.version += 1;
                self.ctx.request_repaint();
            }
            if !map.running {
                return;
            }
            drop(map);
            if folder.is_none() {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn item(name: &str, bytes: u64, created: i64) -> Item<'_> {
        Item { name, folder: false, link: false, bytes, id: 0, created, changed: created }
    }

    /// Fills a folder: names of folders, then files with size and day (0 = today).
    fn fill(tree: &mut Tree, id: u32, folders: &[&str], files: &[(&str, u64, i64)]) {
        let mut found = Found::default();
        for name in folders {
            found.names += name;
            found.ends.push(found.names.len());
        }
        for (name, bytes, age) in files {
            found.add(&item(name, *bytes, (1000 - age) * DAY_S + 50), false, id == 0, MIB, 1000, 0);
        }
        tree.insert(id, &mut found);
    }

    pub(crate) fn small_drive() -> Tree {
        let mut tree = Tree::new("C:\\");
        fill(&mut tree, 0, &["Users", "Windows"], &[("pagefile.sys", 100 * MIB, 200)]);
        fill(&mut tree, 1, &["me"], &[]);
        fill(&mut tree, 2, &[], &[("a.dll", 30 * MIB, 90), ("b.dll", 10 * MIB, 90)]);
        fill(&mut tree, 3, &[], &[("film.mp4", 400 * MIB, 3), ("weights.safetensors", 50 * MIB, 0), ("notes.txt", 100, 40)]);
        tree
    }

    /// The same drive as a map that was read on day 100.
    pub(crate) fn small_map() -> Map {
        Map { root: "C:\\".to_owned(), tree: small_drive(), began: 86_400.0 * 100.0, ..Default::default() }
    }

    #[test]
    fn sums_reach_the_top() {
        let tree = small_drive();
        let top = tree.get(0);
        assert_eq!(top.bytes, 590 * MIB + 100);
        assert_eq!((top.files, top.own_files, top.folders), (6, 1, 3));
        assert_eq!(top.fresh, 450 * MIB);
        assert_eq!(top.mostly(), Some(What::Media));
        assert_eq!(tree.get(2).mostly(), Some(What::Programs));
        assert_eq!(tree.kinds[What::Memory as usize], (100 * MIB, 1));
        assert_eq!((tree.days[0].0, tree.days[3].0), (50 * MIB, 400 * MIB));
        assert_eq!(tree.children(0), [1, 2]);
        assert_eq!(tree.big.len(), 5);
    }

    #[test]
    fn paths_there_and_back() {
        let tree = small_drive();
        let slash = std::path::MAIN_SEPARATOR;
        assert_eq!(tree.path(0), format!("C:{slash}"));
        assert_eq!(tree.path(3), format!("C:{slash}Users{slash}me"));
        assert_eq!(tree.find(&tree.path(3)), Some(3));
        assert_eq!(tree.find(&tree.path(0)), Some(0));
        assert_eq!(tree.find("D:\\Users"), None);
        assert!(tree.lies_in(3, 1) && tree.lies_in(3, 0) && !tree.lies_in(3, 2));
        assert_eq!(tree.follow(0, 0.6, |f| f.fresh), 3);
        assert_eq!(tree.follow(0, 0.9, |f| f.bytes), 0);
        let film = tree.big.iter().find(|f| &*f.name == "film.mp4").unwrap();
        assert_eq!(tree.file_path(film), format!("C:{slash}Users{slash}me{slash}film.mp4"));
    }

    #[test]
    fn a_file_that_is_gone() {
        let mut tree = small_drive();
        tree.take(3, "film.mp4", 1000, 0);
        assert_eq!(tree.get(0).bytes, 190 * MIB + 100);
        assert_eq!((tree.get(3).own_files, tree.get(3).fresh), (2, 50 * MIB));
        assert_eq!((tree.days[3], tree.kinds[What::Media as usize]), ((0, 0), (0, 0)));
        assert!(tree.big.iter().all(|f| &*f.name != "film.mp4"));
    }

    #[test]
    fn endings() {
        assert_eq!(what_is("model.SafeTensors", 1), What::Models);
        assert_eq!(what_is("index.d.ts", 4000), What::Data);
        assert_eq!(what_is("film.ts", 900 * MIB), What::Media);
        assert_eq!(what_is("archive.tar.zst", 1), What::Archives);
        assert_eq!(what_is("no_ending", 1), What::Other);
        assert_eq!(what_is("odd.averylongending", 1), What::Other);
        assert_eq!(what_is("umlaut.\u{e4}\u{f6}", 1), What::Other);
        assert!(keeps_models(r"C:\Users\me\.cache\huggingface\hub\models--x\blobs"));
        assert!(!keeps_models(r"C:\Users\me\Documents"));
    }

    #[test]
    fn what_belongs_to_the_system_stays() {
        if cfg!(windows) {
            assert!(may_move(r"D:\films\holiday.mkv") && may_move(r"C:\Users\me\Downloads\a.iso"));
            assert!(!may_move(r"C:\Windows\MEMORY.DMP") && !may_move(r"C:\pagefile.sys") && !may_move(r"C:\Program Files\x\y.dll"));
        }
        assert!(about(r"C:\Windows\WinSxS").is_some_and(|t| t.contains("by hand")));
        assert!(about(r"C:\x\holiday.mkv").is_none());
    }

    /// How long a whole drive takes: `cargo test --release how_long -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn how_long() {
        let hub = Hub::default();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
        start(&hub, &egui::Context::default(), if cfg!(windows) { "C:\\" } else { "/" }, now, 0);
        while hub.lock().unwrap().running {
            std::thread::sleep(Duration::from_millis(20));
        }
        let map = hub.lock().unwrap();
        let top = map.tree.get(0);
        println!("{:.1} s, {} folders, {} files, {} of {} bytes, {} not readable", map.seconds, top.folders, top.files, top.bytes, map.used, map.tree.shut);
    }

    #[test]
    fn a_real_folder() {
        let place = std::env::temp_dir().join(format!("pulse-map-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&place);
        std::fs::create_dir_all(place.join("one/two")).unwrap();
        std::fs::write(place.join("one/two/x.zip"), vec![1u8; 3 << 20]).unwrap();
        let linked = std::fs::hard_link(place.join("one/two/x.zip"), place.join("one/again.zip")).is_ok();
        std::fs::write(place.join("small.txt"), vec![1u8; 9000]).unwrap();
        let hub = Hub::default();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
        start(&hub, &egui::Context::default(), &place.to_string_lossy(), now, 0);
        let end = Instant::now() + Duration::from_secs(20);
        while hub.lock().unwrap().running {
            assert!(Instant::now() < end, "the map is never finished");
            std::thread::sleep(Duration::from_millis(5));
        }
        let map = hub.lock().unwrap();
        let top = map.tree.get(0);
        assert_eq!((top.folders, map.tree.shut), (2, 0));
        assert_eq!(top.files, if linked { 2 } else { 3 });
        if linked {
            assert!((3 << 20..(3 << 20) + 65_536).contains(&top.bytes), "{}", top.bytes);
        }
        assert_eq!(top.fresh, top.bytes);
        assert_eq!(map.tree.big.len(), if linked { 1 } else { 2 });
        assert!(map.tree.find(&place.join("one/two").to_string_lossy()).is_some());
        drop(map);
        std::fs::remove_dir_all(&place).unwrap();
    }
}
