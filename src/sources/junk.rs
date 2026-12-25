//! Where the programs of Windows leave their junk, and the Recycle Bin.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::cleaner::Kind;

/// A folder from the environment, when it is there.
pub fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_dir())
}

fn windir() -> PathBuf {
    env_path("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

/// Root folders per category: (folder, minimum age of a file in seconds, description).
pub fn roots(kind: Kind) -> Vec<(PathBuf, u64, &'static str)> {
    let local = env_path("LOCALAPPDATA");
    let roaming = env_path("APPDATA");
    let program_data = env_path("ProgramData").unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    let win = windir();
    let hour = 3600;
    let mut out: Vec<(PathBuf, u64, &'static str)> = Vec::new();
    let mut push = |p: Option<PathBuf>, age: u64, what: &'static str| {
        if let Some(p) = p {
            if p.exists() {
                out.push((p, age, what));
            }
        }
    };
    match kind {
        Kind::Temp => {
            // test hook: PULSE_CLEAN_ROOT points this category at a folder of throwaway files
            if let Some(test) = env_path("PULSE_CLEAN_ROOT") {
                out.push((test, 0, "test folder"));
            } else {
                push(env_path("TEMP"), hour, "user temp");
                push(Some(win.join("Temp")), hour, "Windows temp");
            }
        }
        Kind::Browser => {
            // Chromium profiles: Edge, Chrome, Brave and Vivaldi keep them under "User Data";
            // Opera has its caches directly under "Opera Software\\<edition>" (newer builds in "Default")
            let mut bases: Vec<PathBuf> = Vec::new();
            if let Some(l) = &local {
                for rel in [
                    "Microsoft\\Edge\\User Data",
                    "Google\\Chrome\\User Data",
                    "BraveSoftware\\Brave-Browser\\User Data",
                    "Vivaldi\\User Data",
                    "Opera Software\\Opera Stable",
                    "Opera Software\\Opera GX Stable",
                ] {
                    bases.push(l.join(rel));
                }
            }
            for base in bases.into_iter().filter(|b| b.is_dir()) {
                let mut profiles: Vec<PathBuf> = vec![base.clone()];
                if let Ok(rd) = std::fs::read_dir(&base) {
                    profiles.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
                }
                for profile in &profiles {
                    for sub in ["Cache", "Code Cache", "GPUCache", "DawnCache", "DawnGraphiteCache", "DawnWebGPUCache", "Service Worker\\CacheStorage", "Service Worker\\ScriptCache"] {
                        let s = profile.join(sub);
                        if s.is_dir() {
                            out.push((s, 0, "browser cache"));
                        }
                    }
                }
                for sub in ["ShaderCache", "GrShaderCache", "GraphiteDawnCache"] {
                    let s = base.join(sub);
                    if s.is_dir() {
                        out.push((s, 0, "browser shader cache"));
                    }
                }
            }
            if let Some(l) = &local {
                let ff = l.join("Mozilla").join("Firefox").join("Profiles");
                if let Ok(rd) = std::fs::read_dir(&ff) {
                    for profile in rd.flatten() {
                        for sub in ["cache2", "startupCache", "shader-cache"] {
                            let s = profile.path().join(sub);
                            if s.is_dir() {
                                out.push((s, 0, "Firefox cache"));
                            }
                        }
                    }
                }
            }
        }
        Kind::Apps => {
            if let Some(r) = &roaming {
                for app in ["discord", "Slack", "Code", "Teams", "Microsoft\\Teams", "obs-studio", "Zoom"] {
                    for sub in ["Cache", "Code Cache", "GPUCache", "CachedData", "CachedExtensionVSIXs", "Service Worker\\CacheStorage", "logs"] {
                        let s = r.join(app).join(sub);
                        if s.is_dir() {
                            out.push((s, 0, "app cache"));
                        }
                    }
                }
            }
            if let Some(l) = &local {
                for rel in ["pip\\cache", "npm-cache", "Yarn\\Cache", "Microsoft\\Windows\\INetCache", "Microsoft\\Windows\\Explorer", "Spotify\\Data", "Steam\\htmlcache", "Packages\\Microsoft.Windows.Search_cw5n1h2txyewy\\LocalState\\AppIconCache", "Microsoft\\Teams\\Cache", "Adobe\\Common\\Media Cache Files", "Adobe\\Common\\Media Cache", "Temp\\chocolatey", "Microsoft\\Windows\\Caches"] {
                    let s = l.join(rel);
                    if s.is_dir() {
                        out.push((s, 0, "app cache"));
                    }
                }
            }
        }
        Kind::Shader => {
            if let Some(l) = &local {
                for rel in ["NVIDIA\\DXCache", "NVIDIA\\GLCache", "NVIDIA\\OptixCache", "NVIDIA Corporation\\NV_Cache", "D3DSCache", "Intel\\ShaderCache", "AMD\\DxCache", "AMD\\DxcCache", "AMD\\GLCache", "AMD\\VkCache", "Microsoft\\DirectX Shader Cache"] {
                    let s = l.join(rel);
                    if s.is_dir() {
                        out.push((s, 0, "shader cache"));
                    }
                }
            }
            if let Some(low) = local.as_ref().and_then(|l| l.parent().map(|p| p.join("LocalLow"))) {
                for rel in ["NVIDIA\\PerDriverVersion\\DXCache", "NVIDIA\\PerDriverVersion\\GLCache", "AMD\\DXCache", "AMD\\VKCache"] {
                    let s = low.join(rel);
                    if s.is_dir() {
                        out.push((s, 0, "shader cache"));
                    }
                }
            }
            let pd = program_data.join("NVIDIA Corporation").join("NV_Cache");
            if pd.is_dir() {
                out.push((pd, 0, "shader cache"));
            }
        }
        Kind::Dumps => {
            if let Some(l) = &local {
                for rel in ["CrashDumps", "Microsoft\\Windows\\WER\\ReportArchive", "Microsoft\\Windows\\WER\\ReportQueue", "Microsoft\\Windows\\WER\\Temp"] {
                    let s = l.join(rel);
                    if s.is_dir() {
                        out.push((s, 0, "crash dumps"));
                    }
                }
            }
            for rel in ["Microsoft\\Windows\\WER\\ReportArchive", "Microsoft\\Windows\\WER\\ReportQueue", "Microsoft\\Windows\\WER\\Temp"] {
                let s = program_data.join(rel);
                if s.is_dir() {
                    out.push((s, 0, "error reports"));
                }
            }
            for rel in ["Minidump", "LiveKernelReports"] {
                let s = win.join(rel);
                if s.is_dir() {
                    out.push((s, 0, "kernel dumps"));
                }
            }
            let mem = win.join("MEMORY.DMP");
            if mem.is_file() {
                out.push((mem, 0, "full memory dump"));
            }
        }
        Kind::Windows => {
            for (rel, what) in [("SoftwareDistribution\\Download", "update downloads"), ("Logs\\CBS", "servicing logs"), ("Logs\\DISM", "servicing logs"), ("Logs\\WindowsUpdate", "update logs"), ("ServiceProfiles\\NetworkService\\AppData\\Local\\Microsoft\\Windows\\DeliveryOptimization\\Cache", "Delivery Optimization cache"), ("Downloaded Program Files", "downloaded program files")] {
                let s = win.join(rel);
                if s.exists() {
                    out.push((s, 0, what));
                }
            }
            if let Some(root) = win.parent() {
                let old = root.join("Windows.old");
                if old.is_dir() {
                    out.push((old, 0, "previous Windows installation"));
                }
                let bt = root.join("$WINDOWS.~BT");
                if bt.is_dir() {
                    out.push((bt, 0, "update staging"));
                }
            }
        }
        Kind::RecycleBin | Kind::Installers | Kind::Duplicates => {}
    }
    // Windows does not tell capital letters apart: the same folder must not count twice
    let mut seen = std::collections::HashSet::new();
    out.retain(|(folder, ..)| seen.insert(folder.to_string_lossy().to_lowercase()));
    out
}

/// The drive that is cleaned.
pub fn system_root() -> PathBuf {
    windir().parent().map_or_else(|| PathBuf::from(r"C:\"), Path::to_path_buf)
}

/// What a kind of junk is, and what happens without it.
pub fn describe(kind: Kind) -> &'static str {
    match kind {
        Kind::Temp => "Files in the user and system temp folders older than an hour. Programs recreate what they need.",
        Kind::Browser => "Page, code and GPU caches of Edge, Chrome, Brave, Vivaldi, Opera and Firefox. Pages load from the network once more; cookies, logins, passwords, history and bookmarks are never touched.",
        Kind::Apps => "Caches of Discord, Teams, Slack, VS Code, Spotify (not its offline songs), pip, npm, Windows' own Internet cache and thumbnails. Rebuilt on use; sign-ins and settings stay.",
        Kind::Shader => "Compiled shader caches of NVIDIA, Intel, AMD and DirectX. Games and apps recompile them on the next start (a short stutter once).",
        Kind::Dumps => "Crash dumps and Windows Error Reporting archives. Only worth keeping while a crash is being investigated.",
        Kind::Windows => "Windows Update downloads already installed, Delivery Optimization cache, servicing logs and a previous Windows installation (Windows.old removes the option to roll back).",
        Kind::RecycleBin => "Everything in the Recycle Bin of all drives.",
        Kind::Installers => "Setup programs and archives in Downloads older than 30 days (*.exe, *.msi, *.zip, *.7z, *.iso). Tick the ones you no longer need; they go to the Recycle Bin.",
        Kind::Duplicates => "Files of 1 MiB or more that exist more than once in Documents, Pictures, Videos, Music, Desktop and Downloads (same size and content). Tick the copies to recycle; one copy always stays.",
    }
}

/// Where a person keeps files.
pub fn user_folders() -> Vec<PathBuf> {
    let Some(home) = env_path("USERPROFILE") else { return Vec::new() };
    ["Documents", "Pictures", "Videos", "Music", "Desktop", "Downloads"].iter().map(|f| home.join(f)).filter(|p| p.is_dir()).collect()
}

pub fn downloads() -> Option<PathBuf> {
    env_path("USERPROFILE").map(|home| home.join("Downloads"))
}

/// Something that was needed once, to set a program up.
pub fn is_installer(path: &Path) -> bool {
    let ending = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    matches!(ending.as_str(), "exe" | "msi" | "zip" | "7z" | "iso" | "msix" | "appx" | "rar")
}

/// Windows says itself what may not be deleted.
pub fn is_ours(_meta: &std::fs::Metadata) -> bool {
    true
}

/// A junction or a link, which is never followed.
pub fn is_reparse(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Folders only an administrator may write to (Windows, ProgramData).
pub fn system_owned(path: &Path) -> bool {
    let s = path.to_string_lossy().to_ascii_lowercase();
    let win = windir().to_string_lossy().to_ascii_lowercase();
    s.starts_with(&win) || s.starts_with(r"c:\programdata")
}

/// Recycle Bin size and item count over all drives (`SHQueryRecycleBinW`).
pub fn recycle_bin() -> (u64, u64) {
    use windows_sys::Win32::UI::Shell::{SHQueryRecycleBinW, SHQUERYRBINFO};
    let mut info = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, i64Size: 0, i64NumItems: 0 };
    let ok = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
    if ok == 0 {
        (info.i64Size.max(0) as u64, info.i64NumItems.max(0) as u64)
    } else {
        (0, 0)
    }
}

pub fn empty_recycle_bin() -> bool {
    use windows_sys::Win32::UI::Shell::{SHEmptyRecycleBinW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND};
    unsafe { SHEmptyRecycleBinW(0, std::ptr::null(), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND) == 0 }
}

/// Moves a file to the Recycle Bin (`SHFileOperationW` with undo). When it does not fit in there,
/// Windows asks before it is deleted for good.
pub fn recycle(path: &Path) -> bool {
    use windows_sys::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW};
    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.push(0);
    from.push(0); // double null terminated list
    let mut op = SHFILEOPSTRUCTW {
        hwnd: 0,
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    unsafe { SHFileOperationW(&mut op) == 0 && op.fAnyOperationsAborted == 0 }
}

/// Launches Windows' own tools (elevated where they need it).
pub fn open_tool(which: &str) {
    let (file, args, verb) = match which {
        "cleanmgr" => ("cleanmgr.exe", "", "open"),
        "optimize" => ("defrag.exe", "C: /O /U /V", "runas"),
        "storage-sense" => ("ms-settings:storagesense", "", "open"),
        "storage-settings" => ("ms-settings:storagepolicies", "", "open"),
        "dism" => ("dism.exe", "/Online /Cleanup-Image /StartComponentCleanup", "runas"),
        _ => return,
    };
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let file_w: Vec<u16> = file.encode_utf16().chain(std::iter::once(0)).collect();
    let args_w: Vec<u16> = args.encode_utf16().chain(std::iter::once(0)).collect();
    let verb_w: Vec<u16> = verb.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        ShellExecuteW(0, verb_w.as_ptr(), file_w.as_ptr(), if args.is_empty() { std::ptr::null() } else { args_w.as_ptr() }, std::ptr::null(), 1);
    }
}
