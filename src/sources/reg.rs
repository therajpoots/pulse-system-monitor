//! Small safe wrapper around the Windows registry.

use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS, HANDLE};
use windows_sys::Win32::System::Registry::*;

use super::win::wide;

pub type Root = HKEY;
pub const USER: Root = HKEY_CURRENT_USER;
pub const MACHINE: Root = HKEY_LOCAL_MACHINE;

/// What a value holds, as far as Pulse has a use for it.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Number(u32),
    Bytes(Vec<u8>),
}

impl Value {
    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }
}

/// An open key; closed when it goes out of scope.
pub struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

impl Key {
    pub fn read(root: HKEY, path: &str) -> Option<Key> {
        Self::open(root, path, KEY_READ | KEY_WOW64_64KEY).ok()
    }

    /// Opens for writing and creates the key when it is not there yet.
    pub fn write(root: HKEY, path: &str) -> Result<Key, String> {
        if root == USER && super::package::packaged() {
            // Windows would only write into a copy that nobody else sees
            return Err("a program from a package may not change this".to_owned());
        }
        let mut handle: HKEY = 0;
        let code = unsafe {
            RegCreateKeyExW(
                root,
                wide(path).as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
                std::ptr::null(),
                &mut handle,
                std::ptr::null_mut(),
            )
        };
        if code == ERROR_SUCCESS {
            Ok(Key(handle))
        } else {
            Err(explain(code))
        }
    }

    fn open(root: HKEY, path: &str, access: u32) -> Result<Key, String> {
        let mut handle: HKEY = 0;
        let code = unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, access, &mut handle) };
        if code == ERROR_SUCCESS {
            Ok(Key(handle))
        } else {
            Err(explain(code))
        }
    }

    pub fn get(&self, name: &str) -> Option<Value> {
        let name = wide(name);
        let (mut kind, mut size) = (0u32, 0u32);
        unsafe {
            if RegQueryValueExW(self.0, name.as_ptr(), std::ptr::null(), &mut kind, std::ptr::null_mut(), &mut size) != ERROR_SUCCESS {
                return None;
            }
            let mut data = vec![0u8; size as usize];
            if RegQueryValueExW(self.0, name.as_ptr(), std::ptr::null(), &mut kind, data.as_mut_ptr(), &mut size) != ERROR_SUCCESS {
                return None;
            }
            data.truncate(size as usize);
            Some(decode(kind, data))
        }
    }

    pub fn text(&self, name: &str) -> Option<String> {
        self.get(name)?.text().map(str::to_owned)
    }

    pub fn number(&self, name: &str) -> Option<u32> {
        match self.get(name)? {
            Value::Number(n) => Some(n),
            _ => None,
        }
    }

    /// All values with their names, in the order Windows keeps them.
    pub fn values(&self) -> Vec<(String, Value)> {
        self.raw_values().into_iter().map(|(name, kind, data)| (name, decode(kind, data))).collect()
    }

    /// All values with their kind and their bytes as Windows keeps them.
    pub fn raw_values(&self) -> Vec<(String, u32, Vec<u8>)> {
        let mut out = Vec::new();
        let mut name = vec![0u16; 16_384];
        let mut data = vec![0u8; 4096];
        let mut index = 0;
        while index < 20_000 {
            let mut name_len = name.len() as u32;
            let mut data_len = data.len() as u32;
            let mut kind = 0u32;
            let code = unsafe {
                RegEnumValueW(self.0, index, name.as_mut_ptr(), &mut name_len, std::ptr::null(), &mut kind, data.as_mut_ptr(), &mut data_len)
            };
            match code {
                ERROR_SUCCESS => {
                    out.push((String::from_utf16_lossy(&name[..name_len as usize]), kind, data[..data_len as usize].to_vec()));
                    index += 1;
                }
                ERROR_MORE_DATA if data.len() < 4 << 20 => {
                    let wanted = (data_len as usize).max(data.len() * 2);
                    data.resize(wanted, 0);
                }
                _ => break,
            }
        }
        out
    }

    pub fn subkeys(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut name = [0u16; 256];
        for index in 0..20_000 {
            let mut len = name.len() as u32;
            let code = unsafe {
                RegEnumKeyExW(self.0, index, name.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
            };
            if code != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&name[..len as usize]));
        }
        out
    }

    pub fn set(&self, name: &str, value: &Value) -> Result<(), String> {
        let (kind, data) = match value {
            Value::Text(text) => (REG_SZ, wide(text).iter().flat_map(|c| c.to_le_bytes()).collect()),
            Value::Number(n) => (REG_DWORD, n.to_le_bytes().to_vec()),
            Value::Bytes(bytes) => (REG_BINARY, bytes.clone()),
        };
        let code = unsafe { RegSetValueExW(self.0, wide(name).as_ptr(), 0, kind, data.as_ptr(), data.len() as u32) };
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(explain(code))
        }
    }

    /// Sets `event` once, as soon as something in or below this key changes. The caller keeps both open.
    pub fn tell_of_changes(&self, event: HANDLE) -> bool {
        const WHAT: u32 = REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET;
        unsafe { RegNotifyChangeKeyValue(self.0, 1, WHAT, event, 1) == ERROR_SUCCESS }
    }

    /// Removes a value; one that is not there counts as removed.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        match unsafe { RegDeleteValueW(self.0, wide(name).as_ptr()) } {
            ERROR_SUCCESS | 2 => Ok(()),
            code => Err(explain(code)),
        }
    }
}

/// Removes a key with everything below it. Returns Windows' code when it does not work.
pub fn remove_tree(root: Root, parent: &str, name: &str) -> Result<(), u32> {
    if name.is_empty() || name.contains('\\') {
        return Err(87);
    }
    const DELETE: u32 = 0x1_0000;
    let mut handle: HKEY = 0;
    // SAFETY: zero-terminated names; the key is closed by `Key`.
    unsafe {
        let code = RegOpenKeyExW(root, wide(parent).as_ptr(), 0, DELETE | KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY, &mut handle);
        if code != ERROR_SUCCESS {
            return Err(code);
        }
        let key = Key(handle);
        match RegDeleteTreeW(key.0, wide(name).as_ptr()) {
            ERROR_SUCCESS => Ok(()),
            code => Err(code),
        }
    }
}

/// Removes one value. Returns Windows' code when it does not work.
pub fn remove_value(root: Root, path: &str, name: &str) -> Result<(), u32> {
    let mut handle: HKEY = 0;
    // SAFETY: as above.
    unsafe {
        let code = RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_SET_VALUE | KEY_WOW64_64KEY, &mut handle);
        if code != ERROR_SUCCESS {
            return Err(code);
        }
        let key = Key(handle);
        match RegDeleteValueW(key.0, wide(name).as_ptr()) {
            ERROR_SUCCESS => Ok(()),
            code => Err(code),
        }
    }
}

/// The first line of a file that Registry Editor reads.
pub const HEAD: &str = "Windows Registry Editor Version 5.00\r\n";

/// One value of a key, in the words of such a file.
pub fn value_line(name: &str, kind: u32, data: &[u8]) -> String {
    let quoted = |text: &str| format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""));
    let name = if name.is_empty() { "@".to_owned() } else { quoted(name) };
    let text = || -> Option<String> {
        let units: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let text = String::from_utf16(units.strip_suffix(&[0])?).ok()?;
        (data.len() % 2 == 0 && !text.contains(['\0', '\r', '\n'])).then_some(text)
    };
    let value = match (kind, data) {
        (REG_SZ, _) if text().is_some() => quoted(&text().unwrap_or_default()),
        (REG_DWORD, [a, b, c, d]) => format!("dword:{:08x}", u32::from_le_bytes([*a, *b, *c, *d])),
        _ => {
            let bytes: Vec<String> = data.iter().map(|byte| format!("{byte:02x}")).collect();
            let kind = if kind == REG_BINARY { String::new() } else { format!("({kind:x})") };
            format!("hex{kind}:{}", bytes.join(","))
        }
    };
    format!("{name}={value}\r\n")
}

/// A key with everything below it, in the words of such a file.
pub fn tree_text(root: Root, path: &str) -> Option<String> {
    let key = Key::read(root, path)?;
    let mut text = format!("\r\n[{}\\{path}]\r\n", root_name(root));
    for (name, kind, data) in key.raw_values() {
        text += &value_line(&name, kind, &data);
    }
    for below in key.subkeys() {
        text += &tree_text(root, &format!("{path}\\{below}")).unwrap_or_default();
    }
    Some(text)
}

pub fn root_name(root: Root) -> &'static str {
    if root == USER { "HKEY_CURRENT_USER" } else { "HKEY_LOCAL_MACHINE" }
}

fn decode(kind: u32, data: Vec<u8>) -> Value {
    match kind {
        REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ => {
            let units: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let end = units.iter().position(|c| *c == 0).unwrap_or(units.len());
            Value::Text(String::from_utf16_lossy(&units[..end]))
        }
        REG_DWORD if data.len() >= 4 => Value::Number(u32::from_le_bytes([data[0], data[1], data[2], data[3]])),
        _ => Value::Bytes(data),
    }
}

fn explain(code: u32) -> String {
    match code {
        2 => "not found in the registry".to_owned(),
        5 => "Windows asks for administrator rights for this".to_owned(),
        code => format!("registry error {code}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_values_and_keys() {
        let key = Key::read(MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion").expect("this key exists on every Windows");
        assert!(key.text("CurrentBuildNumber").is_some_and(|b| b.parse::<u32>().is_ok()));
        assert!(key.values().iter().any(|(name, value)| name == "CurrentBuildNumber" && value.text().is_some()));
        assert!(key.subkeys().len() > 5);
        assert!(key.text("no such value").is_none());
        assert!(Key::read(USER, r"Software\no such key of Pulse").is_none());
    }

    #[test]
    fn values_come_back_as_written() {
        let path = r"Software\Pulse registry test";
        let key = Key::write(USER, path).expect("own key");
        for value in [Value::Text("C:\\a b\\\u{e4}.exe".to_owned()), Value::Number(7), Value::Bytes(vec![3, 0, 255])] {
            key.set("one", &value).unwrap();
            assert_eq!(key.get("one"), Some(value));
        }
        key.remove("one").unwrap();
        key.remove("one").unwrap();
        assert_eq!(key.get("one"), None);
        drop(key);
        unsafe { RegDeleteKeyW(USER, wide(path).as_ptr()) };
    }

    #[test]
    fn a_key_is_written_down_and_removed() {
        let parent = r"Software\Pulse registry tree test";
        let key = Key::write(USER, &format!(r"{parent}\one\two")).expect("own key");
        key.set("", &Value::Text("say \"hi\"".to_owned())).unwrap();
        key.set("n", &Value::Number(255)).unwrap();
        key.set("b", &Value::Bytes(vec![1, 0xab])).unwrap();
        drop(key);
        let text = tree_text(USER, &format!(r"{parent}\one")).unwrap();
        let expected = format!(
            "\r\n[HKEY_CURRENT_USER\\{parent}\\one]\r\n\r\n[HKEY_CURRENT_USER\\{parent}\\one\\two]\r\n@=\"say \\\"hi\\\"\"\r\n\"n\"=dword:000000ff\r\n\"b\"=hex:01,ab\r\n"
        );
        assert_eq!(text, expected);
        assert_eq!(value_line(r"C:\x", REG_EXPAND_SZ, &[0x25, 0, 0, 0]), "\"C:\\\\x\"=hex(2):25,00,00,00\r\n");
        remove_tree(USER, parent, "one").unwrap();
        assert!(Key::read(USER, &format!(r"{parent}\one")).is_none());
        assert_eq!((remove_tree(USER, parent, "one"), remove_tree(USER, parent, r"a\b")), (Err(2), Err(87)));
        unsafe { RegDeleteKeyW(USER, wide(parent).as_ptr()) };
    }
}
