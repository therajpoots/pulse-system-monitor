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
                    let value = decode(kind, data[..data_len as usize].to_vec());
                    out.push((String::from_utf16_lossy(&name[..name_len as usize]), value));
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
}
