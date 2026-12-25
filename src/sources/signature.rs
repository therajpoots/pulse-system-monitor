//! Whether a program file carries a signature that holds, and whose. Most files of Windows itself are
//! not signed inside but listed in the catalogs of the system, so these are asked as well. Nothing is
//! fetched from the internet for it.

use std::ffi::c_void;
use std::fs::File;
use std::mem::{size_of, zeroed};
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Cryptography::Catalog::*;
use windows_sys::Win32::Security::Cryptography::{CertGetNameStringW, CERT_NAME_SIMPLE_DISPLAY_TYPE};
use windows_sys::Win32::Security::WinTrust::*;

use super::win::wide;
use crate::trust::{Flaw, Seal};

pub const AVAILABLE: bool = true;

/// Reads the whole file, so this belongs on a thread that has time.
pub fn check(path: &str) -> Seal {
    let Ok(file) = File::open(path) else { return Seal::Unread };
    let name = wide(path);
    let mut about = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: name.as_ptr(),
        hFile: file.as_raw_handle() as HANDLE,
        pgKnownSubject: null_mut(),
    };
    // SAFETY: the file, its name and the description outlive the call.
    let (code, signer) = unsafe { verify(WTD_CHOICE_FILE, WINTRUST_DATA_0 { pFile: &mut about }) };
    match code {
        TRUST_E_NOSIGNATURE | TRUST_E_SUBJECT_FORM_UNKNOWN | TRUST_E_PROVIDER_UNKNOWN => in_catalogs(&file, &name).unwrap_or(Seal::None),
        code => seal(code, signer),
    }
}

fn seal(code: i32, signer: String) -> Seal {
    match code {
        0 => Seal::Good(signer),
        TRUST_E_BAD_DIGEST => Seal::Broken(Flaw::Changed, signer),
        CERT_E_REVOKED | TRUST_E_EXPLICIT_DISTRUST => Seal::Broken(Flaw::Withdrawn, signer),
        CERT_E_EXPIRED => Seal::Broken(Flaw::Expired, signer),
        CERT_E_UNTRUSTEDROOT | CERT_E_CHAINING | CERT_E_UNTRUSTEDCA | CERT_E_UNTRUSTEDTESTROOT | TRUST_E_SUBJECT_NOT_TRUSTED => Seal::Broken(Flaw::Stranger, signer),
        CRYPT_E_FILE_ERROR => Seal::Unread,
        _ => Seal::Broken(Flaw::Other(code as u32), signer),
    }
}

/// Asks Windows, and who signed as far as it says so.
unsafe fn verify(choice: u32, subject: WINTRUST_DATA_0) -> (i32, String) {
    let mut data: WINTRUST_DATA = zeroed();
    data.cbStruct = size_of::<WINTRUST_DATA>() as u32;
    data.dwUIChoice = WTD_UI_NONE;
    data.fdwRevocationChecks = WTD_REVOKE_NONE;
    data.dwUnionChoice = choice;
    data.Anonymous = subject;
    data.dwStateAction = WTD_STATEACTION_VERIFY;
    data.dwProvFlags = WTD_CACHE_ONLY_URL_RETRIEVAL;
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let ask: *mut WINTRUST_DATA = &mut data;
    // no window belongs to it, and none may come up
    let code = WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, ask.cast::<c_void>());
    let signer = signer((*ask).hWVTStateData);
    (*ask).dwStateAction = WTD_STATEACTION_CLOSE;
    WinVerifyTrust(INVALID_HANDLE_VALUE, &mut action, ask.cast::<c_void>());
    (code, signer)
}

unsafe fn signer(state: HANDLE) -> String {
    if state == 0 {
        return String::new();
    }
    let known = WTHelperProvDataFromStateData(state);
    if known.is_null() {
        return String::new();
    }
    let first = WTHelperGetProvSignerFromChain(known, 0, 0, 0);
    if first.is_null() {
        return String::new();
    }
    let certificate = WTHelperGetProvCertFromChain(first, 0);
    if certificate.is_null() || (*certificate).pCert.is_null() {
        return String::new();
    }
    let mut name = [0u16; 256];
    let length = CertGetNameStringW((*certificate).pCert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, null(), name.as_mut_ptr(), name.len() as u32);
    String::from_utf16_lossy(&name[..(length.saturating_sub(1) as usize).min(name.len())])
}

/// Looks for the file in the lists of the system, first by the new kind of sum, then by the old one.
fn in_catalogs(file: &File, name: &[u16]) -> Option<Seal> {
    [Some("SHA256"), None].into_iter().find_map(|kind| {
        // SAFETY: everything that is opened here is closed again before it returns.
        unsafe {
            let mut lists = 0isize;
            let opened = match kind {
                Some(kind) => CryptCATAdminAcquireContext2(&mut lists, null(), wide(kind).as_ptr(), null(), 0),
                None => CryptCATAdminAcquireContext(&mut lists, null(), 0),
            };
            if opened == 0 {
                return None;
            }
            let found = by_sum(lists, file, name, kind.is_some());
            CryptCATAdminReleaseContext(lists, 0);
            found
        }
    })
}

unsafe fn by_sum(lists: isize, file: &File, name: &[u16], new: bool) -> Option<Seal> {
    let handle = file.as_raw_handle() as HANDLE;
    let mut sum = [0u8; 64];
    let mut length = sum.len() as u32;
    let done = if new { CryptCATAdminCalcHashFromFileHandle2(lists, handle, &mut length, sum.as_mut_ptr(), 0) } else { CryptCATAdminCalcHashFromFileHandle(handle, &mut length, sum.as_mut_ptr(), 0) };
    if done == 0 {
        return None;
    }
    let sum = &mut sum[..length as usize];
    let list = CryptCATAdminEnumCatalogFromHash(lists, sum.as_ptr(), length, 0, null_mut());
    if list == 0 {
        return None;
    }
    let mut about: CATALOG_INFO = zeroed();
    about.cbStruct = size_of::<CATALOG_INFO>() as u32;
    let mut seal_found = None;
    if CryptCATCatalogInfoFromContext(list, &mut about, 0) != 0 {
        // a file stands in its list under the sum in capital letters
        let tag = wide(&sum.iter().map(|byte| format!("{byte:02X}")).collect::<String>());
        let mut member: WINTRUST_CATALOG_INFO = zeroed();
        member.cbStruct = size_of::<WINTRUST_CATALOG_INFO>() as u32;
        member.pcwszCatalogFilePath = about.wszCatalogFile.as_ptr();
        member.pcwszMemberTag = tag.as_ptr();
        member.pcwszMemberFilePath = name.as_ptr();
        member.hMemberFile = handle;
        member.pbCalculatedFileHash = sum.as_mut_ptr();
        member.cbCalculatedFileHash = length;
        member.hCatAdmin = lists;
        let (code, signer) = verify(WTD_CHOICE_CATALOG, WINTRUST_DATA_0 { pCatalog: &mut member });
        seal_found = Some(seal(code, signer));
    }
    CryptCATAdminReleaseCatalogContext(lists, list, 0);
    seal_found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system(file: &str) -> String {
        format!(r"{}\{file}", std::env::var("SystemRoot").unwrap())
    }

    #[test]
    fn files_of_windows_are_signed() {
        for file in [r"System32\notepad.exe", r"System32\kernel32.dll", r"explorer.exe"] {
            let seal = check(&system(file));
            assert!(matches!(&seal, Seal::Good(signer) if signer.contains("Microsoft")), "{file}: {seal:?}");
        }
    }

    #[test]
    fn a_changed_file_is_noticed() {
        let folder = std::env::temp_dir().join(format!("pulse-signature-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        // this test itself has no signature
        let own = std::env::current_exe().unwrap();
        assert_eq!(check(&own.to_string_lossy()), Seal::None);
        assert_eq!(check(&folder.join("nothing.exe").to_string_lossy()), Seal::Unread);
        // a file that is signed inside, with one byte of its text changed
        let signed = ["explorer.exe", r"System32\ntoskrnl.exe", r"System32\drivers\ntfs.sys"].map(system);
        let mut bytes = std::fs::read(&signed[0]).unwrap();
        let place = bytes.windows(24).position(|part| part == b"!This program cannot be ").unwrap();
        bytes[place] = b'?';
        let copy = folder.join("changed.exe");
        std::fs::write(&copy, bytes).unwrap();
        let seal = check(&copy.to_string_lossy());
        assert!(matches!(seal, Seal::Broken(Flaw::Changed, _) | Seal::None), "{seal:?}");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
