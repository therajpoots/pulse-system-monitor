//! What the user has in front: the program and, in a browser, the name of the website, which stands
//! in the address bar. That is read the way screen readers do it (UI Automation); the page itself is
//! not looked at.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND as Window;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::Accessibility::*;

use super::proc::file_version_text;
use super::win::wide;

/// Windows always tells which program is in front.
pub fn possible() -> bool {
    true
}

pub const CAN_SEE_SITES: bool = true;

/// What is in front.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub program: String,
    pub path: String,
    /// "github.com"; empty outside of browsers and where the browser hides it.
    pub site: String,
    /// Seconds since somebody touched the mouse or the keyboard.
    pub untouched: f32,
    /// A program keeps the screen on: a film, a call, a game.
    pub held: bool,
}

/// Browsers whose address bar can be read, by their program files.
const BROWSERS: [&str; 17] = [
    "chrome", "msedge", "brave", "opera", "opera_gx", "vivaldi", "chromium", "thorium", "browser", "arc", "iron", "firefox", "librewolf", "waterfox", "floorp", "zen", "palemoon",
];

/// Whether a program file is one of the browsers.
pub fn is_browser(file: &str) -> bool {
    let name = file.rsplit(['\\', '/']).next().unwrap_or(file).to_ascii_lowercase();
    BROWSERS.contains(&name.strip_suffix(".exe").unwrap_or(&name))
}

/// Remembers the names of programs, and the browser that is being asked.
#[derive(Default)]
pub struct Eyes {
    known: HashMap<String, String>,
    reader: Option<Reader>,
}

impl Eyes {
    /// None on the lock screen.
    pub fn look(&mut self, with_sites: bool) -> Option<Seen> {
        let (window, pid) = window_in_front()?;
        let path = super::win::process_image_name(pid)?;
        let stem = path.rsplit(['\\', '/']).next().unwrap_or(&path);
        let stem = stem.strip_suffix(".exe").or_else(|| stem.strip_suffix(".EXE")).unwrap_or(stem).to_owned();
        let small = stem.to_ascii_lowercase();
        if matches!(small.as_str(), "lockapp" | "logonui" | "scrnsave") {
            return None;
        }
        let program = self.known.entry(path.clone()).or_insert_with(|| title(&stem, &path)).clone();
        let site = if with_sites && BROWSERS.contains(&small.as_str()) { self.reader.get_or_insert_with(Reader::start).site(window) } else { String::new() };
        Some(Seen { program, path, site, untouched: super::sleep::untouched_seconds() as f32, held: screen_is_held() })
    }
}

/// The name a program gives itself, or that of its file.
pub fn title(stem: &str, path: &str) -> String {
    const LONGEST: usize = 40;
    // what these call themselves says little
    let own = match stem.to_ascii_lowercase().as_str() {
        "explorer" => "File Explorer".to_owned(),
        "python" | "pythonw" | "java" | "javaw" | "node" => stem.to_owned(),
        _ => file_version_text(path, "FileDescription").map(|text| text.trim().to_owned()).unwrap_or_default(),
    };
    let own = own.strip_suffix(".exe").unwrap_or(&own).replace(['\t', '\n', '\r'], " ");
    if own.is_empty() || own.chars().count() > LONGEST {
        stem.to_owned()
    } else {
        own
    }
}

/// The process in front. Costs next to nothing to ask.
pub fn pid() -> Option<u32> {
    window_in_front().map(|(_, pid)| pid)
}

/// The window and the process it belongs to. The frame of a store app belongs to a helper of
/// Windows, its content to the app.
fn window_in_front() -> Option<(isize, u32)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let window = GetForegroundWindow();
        if window == 0 {
            return None;
        }
        let mut class = [0u16; 64];
        let length = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        let mut owner = window;
        if String::from_utf16_lossy(&class[..length]) == "ApplicationFrameWindow" {
            let inside = FindWindowExW(window, 0, wide("Windows.UI.Core.CoreWindow").as_ptr(), std::ptr::null());
            owner = if inside != 0 { inside } else { window };
        }
        let mut pid = 0;
        GetWindowThreadProcessId(owner, &mut pid);
        (pid != 0).then_some((window, pid))
    }
}

/// Whether some program asks Windows not to switch the screen off.
pub fn screen_is_held() -> bool {
    use windows_sys::Win32::System::Power::{CallNtPowerInformation, SystemExecutionState, ES_DISPLAY_REQUIRED};
    let mut state = 0u32;
    let done = unsafe { CallNtPowerInformation(SystemExecutionState, std::ptr::null(), 0, (&mut state as *mut u32).cast(), 4) };
    done == 0 && state & ES_DISPLAY_REQUIRED != 0
}

fn window_title(window: isize) -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    let mut text = [0u16; 400];
    let length = unsafe { GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32) };
    String::from_utf16_lossy(&text[..length.max(0) as usize])
}

// ---- the address bar ----------------------------------------------------------------------

/// Asks browsers on a thread of its own, since one that is busy lets the asker wait.
struct Reader {
    ask: Sender<isize>,
    told: Arc<Mutex<Answer>>,
    /// The window that was asked last, its title then, and when.
    asked: (isize, String, Option<Instant>),
}

/// The website in a window; empty where there is none, in a private window, and where that is not sure.
#[derive(Default)]
struct Answer {
    window: isize,
    site: String,
    /// The browser did not say whether the window is a private one.
    unsure: bool,
}

impl Reader {
    fn start() -> Reader {
        let (ask, questions) = std::sync::mpsc::channel();
        let told = Arc::new(Mutex::new(Answer::default()));
        let answers = Arc::clone(&told);
        let _ = std::thread::Builder::new().name("address bar".to_owned()).spawn(move || unsafe { read_along(questions, &answers) });
        Reader { ask, told, asked: (0, String::new(), None) }
    }

    /// The website in this window, as far as it is known. Asks again when the title has changed: then
    /// another page or another tab is shown.
    fn site(&mut self, window: isize) -> String {
        const AGAIN: Duration = Duration::from_secs(20);
        const SOON: Duration = Duration::from_secs(3);
        let title = window_title(window);
        let (site, unsure) = self.told.lock().ok().filter(|told| told.window == window).map(|told| (told.site.clone(), told.unsure)).unwrap_or_default();
        let (last, before, at) = &self.asked;
        if *last != window || *before != title || at.is_none_or(|at| at.elapsed() > if unsure { SOON } else { AGAIN }) {
            self.asked = (window, title, Some(Instant::now()));
            let _ = self.ask.send(window);
        }
        site
    }
}

unsafe fn read_along(questions: Receiver<isize>, answers: &Mutex<Answer>) {
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let Ok(automation) = CoCreateInstance::<_, IUIAutomation2>(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) else { return };
    let _ = automation.SetConnectionTimeout(1_500);
    let _ = automation.SetTransactionTimeout(1_500);
    // the address bar of a window stays the same element
    let mut bars: HashMap<isize, IUIAutomationElement> = HashMap::new();
    while let Ok(mut window) = questions.recv() {
        // only the newest question counts
        while let Ok(newer) = questions.try_recv() {
            window = newer;
        }
        // the title of a new page comes before its address
        std::thread::sleep(Duration::from_millis(250));
        let page = match bars.get(&window).map(|bar| page_of(bar)) {
            Some(Page::Gone) | None => match find_bar(&automation, window) {
                Some(bar) => {
                    let page = page_of(&bar);
                    if bars.len() > 20 {
                        bars.clear();
                    }
                    bars.insert(window, bar);
                    page
                }
                None => Page::Gone,
            },
            Some(page) => page,
        };
        let answer = match page {
            Page::At(address) => {
                let private = is_private(&automation, window);
                let site = if private == Some(false) { site_of(&address).unwrap_or_default() } else { String::new() };
                Some(Answer { window, site, unsure: private.is_none() })
            }
            Page::Typing | Page::Gone => None,
        };
        let Ok(mut told) = answers.lock() else { return };
        match answer {
            Some(answer) => *told = answer,
            // while somebody types, or in full screen, where no bar is to be seen, the last answer stays
            None if told.window == window => {}
            None => *told = Answer { window, ..Answer::default() },
        }
    }
}

enum Page {
    At(String),
    Typing,
    Gone,
}

unsafe fn page_of(bar: &IUIAutomationElement) -> Page {
    if bar.CurrentHasKeyboardFocus().is_ok_and(|focus| focus.as_bool()) {
        return Page::Typing;
    }
    let value = bar.GetCurrentPropertyValue(UIA_ValueValuePropertyId).ok().and_then(|value| windows::core::BSTR::try_from(&value).ok());
    match value {
        Some(value) => Page::At(value.to_string()),
        None => Page::Gone,
    }
}

/// Looks for the address bar from the window inwards, without entering the page or the tabs.
unsafe fn find_bar(automation: &IUIAutomation2, window: isize) -> Option<IUIAutomationElement> {
    const MOST: usize = 400;
    let wanted = automation.CreateCacheRequest().ok()?;
    for property in [UIA_ControlTypePropertyId, UIA_ClassNamePropertyId, UIA_AutomationIdPropertyId, UIA_ValueValuePropertyId] {
        wanted.AddProperty(property).ok()?;
    }
    let all = automation.CreateTrueCondition().ok()?;
    let mut level = vec![automation.ElementFromHandleBuildCache(Window(window as *mut _), &wanted).ok()?];
    let mut seen = 0;
    // any other field with an address in it, for browsers that name their parts differently
    let mut second_best = None;
    while !level.is_empty() && seen < MOST {
        let mut next = Vec::new();
        for parent in &level {
            let Ok(children) = parent.FindAllBuildCache(TreeScope_Children, &all, &wanted) else { continue };
            for i in 0..children.Length().unwrap_or(0) {
                let Ok(child) = children.GetElement(i) else { continue };
                seen += 1;
                let kind = child.CachedControlType().unwrap_or_default();
                if kind == UIA_EditControlTypeId {
                    let class = child.CachedClassName().map(|name| name.to_string()).unwrap_or_default();
                    let id = child.CachedAutomationId().map(|id| id.to_string()).unwrap_or_default();
                    if class.starts_with("Omnibox") || id == "urlbar-input" {
                        return Some(child);
                    }
                    let value = child.GetCachedPropertyValue(UIA_ValueValuePropertyId).ok().and_then(|value| windows::core::BSTR::try_from(&value).ok());
                    if second_best.is_none() && value.is_some_and(|value| site_of(&value.to_string()).is_some()) {
                        second_best = Some(child);
                    }
                } else if ![UIA_DocumentControlTypeId, UIA_TabControlTypeId, UIA_TabItemControlTypeId, UIA_ButtonControlTypeId, UIA_MenuBarControlTypeId, UIA_TextControlTypeId, UIA_ImageControlTypeId]
                    .contains(&kind)
                {
                    next.push(child);
                }
            }
        }
        level = next;
    }
    second_best
}

/// Whether a window is a private one. None: the browser did not answer, because it is busy or just begins,
/// and then nothing may be written down.
unsafe fn is_private(automation: &IUIAutomation2, window: isize) -> Option<bool> {
    let title = window_title(window);
    if says_private(&title) {
        return Some(true);
    }
    let root = automation.ElementFromHandle(Window(window as *mut _)).ok()?;
    let name = root.CurrentName().ok()?.to_string();
    if says_private(&name) {
        return Some(true);
    }
    // Chrome and its relatives say it one step further inside
    if !root.CurrentClassName().ok()?.to_string().starts_with("Chrome_WidgetWin") {
        return Some(false);
    }
    let class = automation.CreatePropertyCondition(UIA_ClassNamePropertyId, &windows::core::VARIANT::from("BrowserRootView")).ok()?;
    match root.FindFirst(TreeScope_Children, &class) {
        Ok(view) => {
            let inner = view.CurrentName().ok()?.to_string();
            // a name that is empty says nothing: the browser has not got that far yet
            (!inner.is_empty()).then(|| says_private(&inner) || has_a_sign(&title, &inner))
        }
        // there is no such part, as in some relatives of Chrome: the title has to do
        Err(why) if why.code().is_ok() => Some(false),
        Err(_) => None,
    }
}

/// The words of the browsers in the languages most used. Only the end of a title belongs to the browser,
/// the beginning to the page.
fn says_private(title: &str) -> bool {
    const WORDS: [&str; 20] = [
        "incognito", "inkognito", "inc\u{f3}gnito", "\u{438}\u{43d}\u{43a}\u{43e}\u{433}\u{43d}\u{438}\u{442}\u{43e}", "inprivate", "private brows", "privater modus", "privates surfen",
        "navigation priv", "navegaci\u{f3}n privada", "navega\u{e7}\u{e3}o an\u{f4}nima", "navega\u{e7}\u{e3}o privada", "gizli", "prywatne", "\u{30b7}\u{30fc}\u{30af}\u{30ec}\u{30c3}\u{30c8}", "\u{30d7}\u{30e9}\u{30a4}\u{30d9}\u{30fc}\u{30c8}",
        "\u{65e0}\u{75d5}", "\u{7121}\u{75d5}", "\u{c2dc}\u{d06c}\u{b9bf}", "(private)",
    ];
    let small: Vec<char> = title.to_lowercase().chars().collect();
    let ending: String = small[small.len().saturating_sub(60)..].iter().collect();
    WORDS.iter().any(|word| ending.contains(word))
}

/// In every language Chrome puts a word in brackets behind the title of a private window (and of one for
/// guests): "Page - Google Chrome (Incognito)" inside, "Page - Google Chrome" outside. The name of a
/// profile stands there without them.
fn has_a_sign(title: &str, inner: &str) -> bool {
    let rest = inner.strip_prefix(title.trim()).unwrap_or("").trim();
    !title.trim().is_empty() && rest.starts_with(['(', '\u{ff08}']) && rest.ends_with([')', '\u{ff09}'])
}

/// "https://www.youtube.com/watch?v=…" is youtube.com. Words somebody searches for, and pages of the
/// browser itself, are no website.
fn site_of(address: &str) -> Option<String> {
    let address = address.trim();
    let rest = match address.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http") => rest,
        Some(_) => return None,
        None => address,
    };
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?.split(':').next()?.trim_end_matches('.').to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let good = |c: char| c.is_alphanumeric() || matches!(c, '-' | '.' | '_');
    let named = host == "localhost" || (host.contains('.') && !host.starts_with('.') && !host.contains(".."));
    (named && host.len() <= 253 && host.chars().all(good)).then(|| host.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_website_is_the_name_in_the_address() {
        let site = |address: &str| site_of(address).unwrap_or_default();
        assert_eq!(site("https://www.youtube.com/watch?v=abc"), "youtube.com");
        assert_eq!(site("github.com/rust-lang/rust#readme"), "github.com");
        assert_eq!(site("docs.google.com"), "docs.google.com");
        assert_eq!(site("http://user:pass@Example.COM:8080/x"), "example.com");
        assert_eq!(site("localhost:3000"), "localhost");
        assert_eq!(site("192.168.0.1/admin"), "192.168.0.1");
        assert_eq!(site("m\u{fc}nchen.de/rathaus"), "m\u{fc}nchen.de");
        for nothing in ["", "how to cook rice", "what is 3.5 inches", "edge://settings", "chrome://flags", "file:///C:/x.html", "about:blank", "rust", "a..b", ".com"] {
            assert_eq!(site_of(nothing), None, "{nothing}");
        }
    }

    #[test]
    fn private_windows_give_themselves_away() {
        for private in [
            "Test - Google Chrome (Incognito)", "Test - [InPrivate] - Microsoft\u{200b} Edge", "Test \u{2014} Mozilla Firefox Private Browsing", "Test - Google Chrome (Inkognito)",
            "Test - Brave (Private)", "Seite - Mozilla Firefox (Privater Modus)",
        ] {
            assert!(says_private(private), "{private}");
        }
        // a page may write about it, as long as its title is not all there is
        let page = "How to open an incognito window on every computer, phone and tablet that you own at home - Google Chrome";
        assert!(!says_private(page) && !says_private("Test - Google Chrome") && !says_private(""));
        // any language
        assert!(has_a_sign("Test - Google Chrome", "Test - Google Chrome (Yksityinen)") && has_a_sign("Test - Google Chrome", "Test - Google Chrome\u{ff08}\u{79c1}\u{ff09}"));
        for open in ["Test - Google Chrome", "Test - Google Chrome - Anna (Work)", "Other - Google Chrome (1)", ""] {
            assert!(!has_a_sign("Test - Google Chrome", open), "{open}");
        }
        assert!(!has_a_sign("", "(3) Inbox"));
    }

    #[test]
    fn programs_have_a_name() {
        assert_eq!(title("explorer", "C:\\Windows\\explorer.exe"), "File Explorer");
        assert_eq!(title("nothing here", "C:\\nothing here.exe"), "nothing here");
        assert_eq!(title("notepad", "C:\\Windows\\System32\\notepad.exe").to_lowercase(), "notepad");
        println!("in front: {:?}, screen held: {}", window_in_front().is_some(), screen_is_held());
    }

    /// Looks at the real desktop for two seconds and says only how that went, not what was seen.
    #[test]
    #[ignore]
    fn looks_at_this_desktop() {
        let mut eyes = Eyes::default();
        for _ in 0..4 {
            let begun = Instant::now();
            let seen = eyes.look(true);
            let ms = begun.elapsed().as_secs_f64() * 1000.0;
            match seen {
                Some(seen) => println!("a program: {}, a website: {}, untouched {:.0} s, held {}, in {ms:.2} ms", !seen.program.is_empty(), !seen.site.is_empty(), seen.untouched, seen.held),
                None => println!("nothing in front, in {ms:.2} ms"),
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Reads the address bar of the window named by `PULSE_BROWSER_WINDOW` (part of its title).
    #[test]
    #[ignore]
    fn reads_an_address_bar() {
        let wanted = std::env::var("PULSE_BROWSER_WINDOW").unwrap();
        let handle = super::super::win::app_windows().iter().find(|w| w.title.contains(&wanted)).map(|w| w.window()).expect("the window");
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let automation: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).unwrap();
            let begun = Instant::now();
            let bar = find_bar(&automation, handle);
            println!("found: {} after {:.1} ms", bar.is_some(), begun.elapsed().as_secs_f64() * 1000.0);
            let begun = Instant::now();
            let page = bar.as_ref().map(|bar| page_of(bar));
            let words = match page {
                Some(Page::At(address)) => format!("{address:?} is {:?}", site_of(&address)),
                Some(Page::Typing) => "typing".to_owned(),
                _ => "gone".to_owned(),
            };
            println!("{words} after {:.1} ms, private: {}", begun.elapsed().as_secs_f64() * 1000.0, is_private(&automation, handle).map_or("nobody knows", |private| if private { "true" } else { "false" }));
        }
    }
}
