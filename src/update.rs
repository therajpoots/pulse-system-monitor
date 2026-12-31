//! New versions: looks at the releases on GitHub once a day and, after one click, puts the new
//! program file in the place of the old one.
//!
//! The file is only taken when its SHA-256 is the one GitHub names for the release. The old file is
//! kept until the new one has started.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::json::Json;
use crate::sha256::Sha256;
use crate::sources::{http, package};

/// Where the releases are.
pub const REPOSITORY: &str = "therajpoots/pulse-system-monitor";
/// The file of a release that belongs to this system.
const FILE: &str = if cfg!(windows) { "Pulse.exe" } else { "pulse-linux-x86_64" };
const VERSION: &str = env!("CARGO_PKG_VERSION");

const FIRST_LOOK: Duration = Duration::from_secs(20);
const NEXT_LOOK: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// Without the "v" in front.
    pub version: String,
    pub notes: String,
    pub page: String,
    /// The day it came out, "2026-12-25".
    pub day: String,
    pub size: u64,
    address: String,
    /// SHA-256 in small hex digits.
    fingerprint: String,
}

/// What is going on.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Stage {
    #[default]
    Idle,
    Looking,
    /// Loaded so far, 0 to 1.
    Loading(f32),
    /// The new file is in place: Pulse has to start again.
    InPlace,
    /// It is in place, but did not start. What Windows said.
    NotStarted(String),
    Failed(String),
}

#[derive(Default)]
struct Shared {
    stage: Stage,
    /// The newest release, whatever its version.
    newest: Option<Release>,
    looked: Option<Instant>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { stage: Stage::Idle, newest: None, looked: None });

pub fn page() -> String {
    format!("https://github.com/{REPOSITORY}/releases/latest")
}

pub fn stage() -> Stage {
    SHARED.lock().map(|s| s.stage.clone()).unwrap_or_default()
}

/// Whether anybody has answered since the start.
pub fn has_looked() -> bool {
    SHARED.lock().is_ok_and(|s| s.newest.is_some() || (s.looked.is_some() && s.stage == Stage::Idle))
}

/// A release that is newer than this program.
pub fn newer() -> Option<Release> {
    let shared = SHARED.lock().ok()?;
    shared.newest.clone().filter(|release| is_newer(&release.version, VERSION))
}

/// The numbers of a version; None for anything that is not a finished one.
fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.trim().trim_start_matches(['v', 'V']).split('.').map(|part| part.parse::<u32>());
    let all = [parts.next()?.ok()?, parts.next().unwrap_or(Ok(0)).ok()?, parts.next().unwrap_or(Ok(0)).ok()?];
    parts.next().is_none().then_some(all)
}

pub fn is_newer(version: &str, than: &str) -> bool {
    matches!((numbers(version), numbers(than)), (Some(new), Some(old)) if new > old)
}

/// A server of one's own stands in for GitHub: updates also work in runs that only take a picture.
pub fn rehearsal() -> bool {
    cfg!(feature = "samples") && std::env::var_os("PULSE_UPDATE_SERVER").is_some()
}

fn api() -> String {
    // a server of one's own, for tests
    #[cfg(any(test, feature = "samples"))]
    if let Ok(address) = std::env::var("PULSE_UPDATE_SERVER") {
        return address;
    }
    format!("https://api.github.com/repos/{REPOSITORY}/releases/latest")
}

/// Reads what GitHub says about the newest release.
fn read(answer: &str) -> Option<Release> {
    let json = Json::parse(answer)?;
    let text = |json: &Json, key: &str| json.get(key).and_then(Json::text).unwrap_or_default().to_owned();
    let file = json.get("assets")?.list().iter().find(|asset| text(asset, "name").eq_ignore_ascii_case(FILE))?;
    let version = text(&json, "tag_name").trim_start_matches(['v', 'V']).to_owned();
    numbers(&version)?;
    Some(Release {
        version,
        notes: text(&json, "body"),
        page: Some(text(&json, "html_url")).filter(|page| page.starts_with("https://github.com/")).unwrap_or_else(page),
        day: text(&json, "published_at").chars().take(10).collect(),
        size: file.get("size").and_then(Json::number).unwrap_or(0.0) as u64,
        address: text(file, "browser_download_url"),
        fingerprint: text(file, "digest").strip_prefix("sha256:").unwrap_or_default().to_ascii_lowercase(),
    })
}

fn set(stage: Stage, ctx: &egui::Context) {
    if let Ok(mut shared) = SHARED.lock() {
        shared.stage = stage;
    }
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

/// The new file is in place but did not start.
pub fn give_up(ctx: &egui::Context, why: String) {
    log::warn!("the new version did not start: {why}");
    set(Stage::NotStarted(why), ctx);
}

/// Another try, without loading the file again.
pub fn start_again(ctx: &egui::Context) {
    if matches!(stage(), Stage::NotStarted(_)) {
        set(Stage::InPlace, ctx);
    }
}

/// Called with every frame: looks a while after the start and then once a day.
pub fn tick(ctx: &egui::Context, wanted: bool, since_start: Duration) {
    if package::from_store() {
        return;
    }
    let due = SHARED.lock().is_ok_and(|s| s.looked.map_or(since_start > FIRST_LOOK, |at| at.elapsed() > NEXT_LOOK));
    if wanted && due {
        look(ctx, false);
    }
}

/// Asks GitHub. `by_hand`: the user waits for the answer and wants to hear when there is none.
pub fn look(ctx: &egui::Context, by_hand: bool) {
    {
        let Ok(mut shared) = SHARED.lock() else { return };
        if matches!(shared.stage, Stage::Looking | Stage::Loading(_) | Stage::InPlace | Stage::NotStarted(_)) {
            return;
        }
        shared.looked = Some(Instant::now());
        shared.stage = Stage::Looking;
    }
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new().name("look for a new version".to_owned()).spawn(move || {
        let answer = http::get(&api(), "application/vnd.github+json");
        let (newest, stage) = match answer {
            Ok(reply) if reply.status == 200 => match read(&reply.body) {
                Some(release) => (Some(release), Stage::Idle),
                None => (None, Stage::Failed("The answer of GitHub was not understood.".to_owned())),
            },
            // nothing has been released yet
            Ok(reply) if reply.status == 404 => (None, Stage::Idle),
            Ok(reply) if matches!(reply.status, 403 | 429) => (None, Stage::Failed("GitHub is asked too often from this internet line. It answers again within the hour.".to_owned())),
            Ok(reply) => (None, Stage::Failed(format!("GitHub answered {}.", reply.status))),
            Err(why) => (None, Stage::Failed(format!("GitHub was not reached: {why}."))),
        };
        if let Ok(mut shared) = SHARED.lock() {
            shared.newest = newest.or(shared.newest.take());
        }
        // a look by itself fails in silence, on a train for example
        set(if by_hand { stage } else { Stage::Idle }, &ctx);
    });
}

/// Whether Pulse can put a new file in its own place. A package of the system belongs to root, and its
/// new version comes as a package, too.
pub fn by_itself() -> bool {
    #[cfg(feature = "samples")]
    if std::env::var_os("PULSE_SAMPLE_PACKAGE").is_some() {
        return false;
    }
    static CAN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // the file of a release needs glibc, so Alpine gets its new version as a package
    !package::packaged() && !cfg!(target_env = "musl") && *CAN.get_or_init(|| {
        let Ok(exe) = own_file() else { return false };
        let trial = beside(&exe, "trial");
        let can = std::fs::write(&trial, b"").is_ok();
        let _ = std::fs::remove_file(trial);
        can
    })
}

/// Who installed a package of the system.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Manager {
    Apt,
    Dnf,
    Zypper,
    Pacman,
    Apk,
}

impl Manager {
    /// The one that has put this program in its place.
    fn of_this() -> Option<Manager> {
        if !cfg!(target_os = "linux") || !own_file().is_ok_and(|exe| exe.starts_with("/usr/bin")) {
            return None;
        }
        // what they have written down about it
        let knows = |folder: &str, package: &str| {
            let is_it = |entry: std::io::Result<std::fs::DirEntry>| entry.is_ok_and(|entry| entry.file_name().to_string_lossy().starts_with(package));
            std::fs::read_dir(folder).is_ok_and(|mut entries| entries.any(is_it))
        };
        let lists = |file: &str| std::fs::read_to_string(file).is_ok_and(|text| text.lines().any(|line| line == "P:pulse-system-monitor"));
        let there = |program: &str| Path::new("/usr/bin").join(program).exists();
        match () {
            _ if knows("/var/lib/pacman/local", "pulse-system-monitor-") => Some(Manager::Pacman),
            _ if knows("/var/lib/dpkg/info", "pulse-system-monitor.") => Some(Manager::Apt),
            _ if lists("/lib/apk/db/installed") || lists("/usr/lib/apk/db/installed") => Some(Manager::Apk),
            _ if there("dnf") => Some(Manager::Dnf),
            _ if there("zypper") => Some(Manager::Zypper),
            _ => None,
        }
    }

    /// The line for a terminal that brings the newest version, as it stands in the README.
    fn line(self) -> String {
        let base = format!("https://github.com/{REPOSITORY}/releases/latest/download");
        match self {
            Manager::Apt => format!("wget -O pulse.deb {base}/pulse-linux-amd64.deb && sudo apt install -y ./pulse.deb"),
            Manager::Dnf => format!("sudo dnf install -y --nogpgcheck {base}/pulse-linux-x86_64.rpm"),
            Manager::Zypper => format!("sudo zypper install -y --allow-unsigned-rpm {base}/pulse-linux-x86_64.rpm"),
            Manager::Pacman => format!("curl -LO {base}/pulse-linux-x86_64.pkg.tar.zst && sudo pacman -U --noconfirm pulse-linux-x86_64.pkg.tar.zst"),
            Manager::Apk => format!("wget -O pulse.apk {base}/pulse-linux-x86_64.apk && doas apk add --allow-untrusted ./pulse.apk"),
        }
    }
}

/// The line that brings the newest version, where Pulse came as a package of the system.
pub fn package_line() -> Option<String> {
    #[cfg(feature = "samples")]
    if std::env::var_os("PULSE_SAMPLE_PACKAGE").is_some() {
        return Some(Manager::Pacman.line());
    }
    static LINE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    LINE.get_or_init(|| Manager::of_this().map(Manager::line)).clone()
}

/// Loads the newer release and puts it in the place of this program.
pub fn install(ctx: &egui::Context) {
    let Some(release) = newer() else { return };
    if matches!(stage(), Stage::Loading(_) | Stage::InPlace | Stage::NotStarted(_)) {
        return;
    }
    set(Stage::Loading(0.0), ctx);
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new().name("update".to_owned()).spawn(move || {
        let done = own_file().and_then(|exe| {
            let new = beside(&exe, "new");
            let result = load(&release, &new, |share| set(Stage::Loading(share), &ctx)).and_then(|()| swap(&exe, &new));
            if result.is_err() {
                let _ = std::fs::remove_file(&new);
            }
            result
        });
        set(done.map_or_else(Stage::Failed, |()| Stage::InPlace), &ctx);
    });
}

/// "Pulse.exe" and "prev" make "Pulse.exe.prev".
fn beside(exe: &Path, ending: &str) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(ending);
    exe.with_file_name(name)
}

/// Loads the file of a release and checks it.
fn load(release: &Release, to: &Path, mut progress: impl FnMut(f32)) -> Result<(), String> {
    /// Nothing Pulse has ever been comes near this.
    const MOST: u64 = 200 << 20;
    if release.fingerprint.len() != 64 {
        return Err("GitHub names no fingerprint for this file, so it cannot be checked. Take it from the page of the release.".to_owned());
    }
    let mut file = std::fs::File::create(to).map_err(|e| cannot_write(to, &e))?;
    let (mut hash, mut length, mut shown) = (Sha256::default(), 0u64, 0.0);
    http::download(&release.address, |piece| {
        length += piece.len() as u64;
        if length > MOST {
            return Err("the file is far too big".to_owned());
        }
        hash.add(piece);
        file.write_all(piece).map_err(|e| cannot_write(to, &e))?;
        let share = length as f32 / release.size.max(1) as f32;
        if share - shown > 0.01 {
            shown = share;
            progress(share.min(1.0));
        }
        Ok(())
    })
    .map_err(|why| format!("The download stopped: {why}."))?;
    file.sync_all().map_err(|e| cannot_write(to, &e))?;
    if hash.finish() != release.fingerprint {
        return Err("The file is not the one that was released, so it was thrown away. Please try again.".to_owned());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o755)).map_err(|e| cannot_write(to, &e))?;
    }
    Ok(())
}

fn cannot_write(to: &Path, why: &std::io::Error) -> String {
    let folder = to.parent().map(|folder| folder.display().to_string()).unwrap_or_default();
    format!("Pulse cannot write into {folder} ({why}). Take the new version from the page of the release instead.")
}

/// Puts the new file in the place of the old one. A program that runs can be renamed, not replaced.
fn swap(exe: &Path, new: &Path) -> Result<(), String> {
    // the charge limit may still run from the last one
    let old = ["prev", "prev2", "prev3"].into_iter().map(|ending| beside(exe, ending)).find(|old| !old.exists() || std::fs::remove_file(old).is_ok());
    let old = old.ok_or_else(|| "Old versions of Pulse are still running. Restart the PC and try again.".to_owned())?;
    std::fs::rename(exe, &old).map_err(|e| cannot_write(exe, &e))?;
    std::fs::rename(new, exe).map_err(|e| {
        let _ = std::fs::rename(&old, exe);
        cannot_write(exe, &e)
    })
}

/// This program file under the name it had at the start: Linux would name the place it was moved to.
fn own_file() -> Result<PathBuf, String> {
    static OWN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    if let Some(known) = OWN.get() {
        return Ok(known.clone());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(OWN.get_or_init(|| exe).clone())
}

/// Removes what earlier versions left behind, at the start.
pub fn tidy() {
    if let Ok(exe) = own_file() {
        for ending in ["prev", "prev2", "prev3", "new"] {
            let _ = std::fs::remove_file(beside(&exe, ending));
        }
    }
}

/// Starts the new version; this one has to quit then.
pub fn start_new(args: &[String]) -> Result<(), String> {
    let exe = own_file()?;
    std::process::Command::new(exe).args(args).args(["--takeover", &std::process::id().to_string()]).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// What one version brought, out of the list of changes that is built into the program.
pub struct Edition {
    pub version: String,
    /// "2026-12-25"
    pub day: String,
    pub notes: String,
}

/// Every version up to this one, the newest first. Needs no internet.
pub fn editions() -> &'static [Edition] {
    static ALL: std::sync::OnceLock<Vec<Edition>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| read_editions(include_str!("../CHANGELOG.md")))
}

fn read_editions(text: &str) -> Vec<Edition> {
    let part = |part: &str| {
        let (head, notes) = part.split_once('\n').unwrap_or((part, ""));
        let (version, day) = head.split_once(" - ").unwrap_or((head, ""));
        numbers(version)?;
        Some(Edition { version: version.trim().to_owned(), day: day.trim().to_owned(), notes: notes.trim().to_owned() })
    };
    text.split("\n## ").skip(1).filter_map(part).collect()
}

/// A line of the notes as it is shown: its rank and the words without marks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Line {
    Title,
    Point,
    Text,
}

/// The notes of a release without the marks GitHub needs.
pub fn lines(notes: &str) -> Vec<(Line, String)> {
    let plain = |text: &str| {
        let mut out = String::new();
        let mut rest = text;
        // [words](address) becomes words
        while let Some(open) = rest.find('[') {
            let link = rest[open..].find("](").and_then(|middle| rest[open + middle..].find(')').map(|end| (open + middle, open + middle + end)));
            let Some((middle, end)) = link else { break };
            out += &rest[..open];
            out += &rest[open + 1..middle];
            rest = &rest[end + 1..];
        }
        (out + rest).replace("**", "").replace('`', "").trim().to_owned()
    };
    let read = |line: &str| match line.trim() {
        "" => None,
        line if line.starts_with('#') => Some((Line::Title, plain(line.trim_start_matches('#')))),
        line => Some(match line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            Some(point) => (Line::Point, plain(point)),
            None => (Line::Text, plain(line)),
        }),
    };
    notes.lines().filter_map(read).filter(|(_, words)| !words.is_empty() && !words.starts_with("<!--")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(version: &str, address: &str, fingerprint: &str) -> String {
        format!(
            r#"{{"tag_name":"{version}","html_url":"https://github.com/x/y/releases/tag/{version}","published_at":"2026-12-25T10:00:00Z","body":"What is new\n- one",
            "assets":[{{"name":"notes.txt","size":3,"browser_download_url":"x"}},{{"name":"{FILE}","size":5,"digest":"sha256:{fingerprint}","browser_download_url":"{address}"}}]}}"#
        )
    }

    #[test]
    fn a_package_comes_with_the_line_of_the_readme() {
        let readme = include_str!("../README.md");
        for manager in [Manager::Apt, Manager::Dnf, Manager::Zypper, Manager::Pacman, Manager::Apk] {
            let line = manager.line();
            assert!(readme.lines().any(|other| other == line), "{line}");
        }
        // this copy was not installed by a package manager
        assert_eq!(package_line(), None);
    }

    #[test]
    fn the_notes_of_every_version_are_there() {
        let all = editions();
        assert_eq!(all[0].version, VERSION, "the list of changes begins with this version");
        assert!(all.len() >= 10 && all.windows(2).all(|pair| is_newer(&pair[0].version, &pair[1].version)));
        assert!(all.iter().all(|edition| edition.day.len() == 10 && !lines(&edition.notes).is_empty()));
        let two = read_editions("# What is new\r\n\r\n## 1.2.0 - 2027-01-02\r\n\r\nWords\r\n- one\r\n\r\n## 1.1.0 - 2027-01-01\r\n- two\r\n## Thanks\r\nto all");
        assert_eq!(two.len(), 2);
        assert_eq!((two[0].version.as_str(), two[0].day.as_str(), two[0].notes.as_str()), ("1.2.0", "2027-01-02", "Words\r\n- one"));
    }

    #[test]
    fn versions_are_compared_by_their_numbers() {
        assert!(is_newer("v0.10.0", "0.9.9") && is_newer("1.0", "0.99.99") && is_newer("0.5.1", "0.5.0"));
        assert!(!is_newer("0.5.0", "0.5.0") && !is_newer("0.4.9", "0.5.0"));
        // drafts and nonsense never count
        assert!(!is_newer("0.6.0-beta1", "0.5.0") && !is_newer("latest", "0.5.0") && !is_newer("", "0.5.0") && !is_newer("1.2.3.4", "0.5.0"));
    }

    /// Windows shows the one in the resources, and every PC compares it with the newest release.
    #[test]
    fn the_file_says_the_same_version() {
        let (resources, version) = (include_str!("../assets/pulse.rc"), env!("CARGO_PKG_VERSION"));
        for key in ["FileVersion", "ProductVersion"] {
            assert!(resources.contains(&format!("\"{key}\", \"{version}\"")), "{key} in assets/pulse.rc is not {version}");
        }
        let numbers = version.replace('.', ",") + ",0";
        assert_eq!(resources.matches(&format!("VERSION {numbers}")).count(), 2, "FILEVERSION and PRODUCTVERSION are not {numbers}");
        assert!(include_str!("../CHANGELOG.md").contains(&format!("\n## {version} - ")), "CHANGELOG.md says nothing about {version}");
    }

    #[test]
    fn github_is_understood() {
        let release = read(&answer("v9.1.0", "https://example.com/Pulse.exe", "AB")).unwrap();
        assert_eq!((release.version.as_str(), release.day.as_str(), release.size, release.fingerprint.as_str()), ("9.1.0", "2026-12-25", 5, "ab"));
        assert_eq!(read(r#"{"tag_name":"v9.1.0","assets":[]}"#), None);
        assert_eq!(read(&answer("nightly", "x", "ab")), None);
        assert_eq!(read("<html>"), None);
    }

    #[test]
    fn notes_lose_their_marks() {
        let notes = "## What is new\r\n\r\n- **Fans** in the `profiles`\n* see [the guide](https://x.y/z) now\nplain [not a link\n<!-- hidden -->";
        let expected = [(Line::Title, "What is new"), (Line::Point, "Fans in the profiles"), (Line::Point, "see the guide now"), (Line::Text, "plain [not a link")];
        assert_eq!(lines(notes), expected.map(|(line, words)| (line, words.to_owned())));
    }

    #[test]
    fn a_file_in_place_is_not_loaded_again() {
        let ctx = egui::Context::default();
        let failed = Stage::NotStarted("The handle is invalid. (os error 6)".to_owned());
        give_up(&ctx, "The handle is invalid. (os error 6)".to_owned());
        look(&ctx, true);
        install(&ctx);
        assert_eq!(stage(), failed);
        start_again(&ctx);
        assert_eq!(stage(), Stage::InPlace);
        set(Stage::Idle, &ctx);
        // nothing is in place now
        start_again(&ctx);
        assert_eq!(stage(), Stage::Idle);
    }

    /// A server on this PC that hands out `body` once.
    fn serve(body: &'static [u8]) -> String {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://127.0.0.1:{}/{FILE}", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = [0u8; 2048];
            let _ = stream.read(&mut seen);
            let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
            let _ = stream.write_all(body);
        });
        address
    }

    #[test]
    fn only_the_right_file_takes_the_place() {
        let folder = std::env::temp_dir().join(format!("pulse-update-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let exe = folder.join(FILE);
        let new = beside(&exe, "new");
        std::fs::write(&exe, "old").unwrap();
        std::fs::write(beside(&exe, "prev"), "older").unwrap();

        // another file than the one named
        let wrong = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9825";
        let release = read(&answer("v9.9.9", &serve(b"hello"), wrong)).unwrap();
        assert!(load(&release, &new, |_| {}).unwrap_err().contains("not the one"));
        let unnamed = read(&answer("v9.9.9", "http://127.0.0.1:1/", "")).unwrap();
        assert!(load(&unnamed, &new, |_| {}).unwrap_err().contains("fingerprint"));

        let right = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        let release = read(&answer("v9.9.9", &serve(b"hello"), right)).unwrap();
        let mut shown = Vec::new();
        load(&release, &new, |share| shown.push(share)).unwrap();
        assert_eq!(shown, [1.0]);
        swap(&exe, &new).unwrap();
        let read_file = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
        assert_eq!((read_file(&exe).as_str(), read_file(&beside(&exe, "prev")).as_str(), new.exists()), ("hello", "old", false));
        let _ = std::fs::remove_dir_all(folder);
    }
}
