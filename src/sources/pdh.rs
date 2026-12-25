//! Thin wrapper around the Windows Performance Data Helper (PDH) API.
//! Counter paths are English names, so they work on any Windows language.

use std::ptr::{null, null_mut};

use windows_sys::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhGetFormattedCounterValue, PdhOpenQueryW, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W,
};

const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
const PDH_FMT_NOCAP100: u32 = 0x0000_8000;
const PDH_MORE_DATA: u32 = 0x8000_07D2;
const PDH_CSTATUS_VALID_DATA: u32 = 0;
const PDH_CSTATUS_NEW_DATA: u32 = 1;

#[derive(Clone, Copy, Debug)]
pub struct CounterId(usize);

pub struct PdhQuery {
    query: isize,
    counters: Vec<isize>,
    paths: Vec<String>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
}

impl PdhQuery {
    pub fn new() -> Option<Self> {
        let mut query: isize = 0;
        let status = unsafe { PdhOpenQueryW(null(), 0, &mut query) };
        (status == 0).then_some(Self {
            query,
            counters: Vec::new(),
            paths: Vec::new(),
        })
    }

    /// Adds a counter path (may contain a wildcard instance). Returns `None`
    /// when the counter set does not exist on this machine.
    pub fn add(&mut self, path: &str) -> Option<CounterId> {
        let wide_path = wide(path);
        let mut handle: isize = 0;
        let status = unsafe { PdhAddEnglishCounterW(self.query, wide_path.as_ptr(), 0, &mut handle) };
        if status != 0 {
            return None;
        }
        self.counters.push(handle);
        self.paths.push(path.to_owned());
        Some(CounterId(self.counters.len() - 1))
    }

    pub fn collect(&mut self) -> bool {
        unsafe { PdhCollectQueryData(self.query) == 0 }
    }

    /// Single-instance counter value.
    pub fn value(&self, id: CounterId) -> Option<f64> {
        let mut value: PDH_FMT_COUNTERVALUE = unsafe { std::mem::zeroed() };
        let status = unsafe {
            PdhGetFormattedCounterValue(
                self.counters[id.0],
                PDH_FMT_DOUBLE | PDH_FMT_NOCAP100,
                null_mut(),
                &mut value,
            )
        };
        if status != 0 || !(value.CStatus == PDH_CSTATUS_VALID_DATA || value.CStatus == PDH_CSTATUS_NEW_DATA) {
            return None;
        }
        let v = unsafe { value.Anonymous.doubleValue };
        v.is_finite().then_some(v)
    }

    /// All instances of a wildcard counter as (instance name, value).
    pub fn array(&self, id: CounterId) -> Vec<(String, f64)> {
        let handle = self.counters[id.0];
        let format = PDH_FMT_DOUBLE | PDH_FMT_NOCAP100;
        let mut size: u32 = 0;
        let mut count: u32 = 0;
        let status = unsafe { PdhGetFormattedCounterArrayW(handle, format, &mut size, &mut count, null_mut()) };
        if status != PDH_MORE_DATA || size == 0 {
            return Vec::new();
        }
        // u64 storage keeps the item array 8-byte aligned.
        let mut buffer = vec![0u64; (size as usize + 7) / 8];
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                handle,
                format,
                &mut size,
                &mut count,
                buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W,
            )
        };
        if status != 0 {
            return Vec::new();
        }
        let items = unsafe {
            std::slice::from_raw_parts(buffer.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W, count as usize)
        };
        items
            .iter()
            .filter_map(|item| {
                let cstatus = item.FmtValue.CStatus;
                if !(cstatus == PDH_CSTATUS_VALID_DATA || cstatus == PDH_CSTATUS_NEW_DATA) {
                    return None;
                }
                let value = unsafe { item.FmtValue.Anonymous.doubleValue };
                if !value.is_finite() {
                    return None;
                }
                let name = unsafe { wide_ptr_to_string(item.szName) };
                Some((name, value))
            })
            .collect()
    }
}

impl Drop for PdhQuery {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}
