//! HTTPS requests whose body runs through piece by piece, for the internet benchmark: WinHTTP knows the
//! proxy and the certificates of Windows.

use std::ffi::c_void;
use std::ptr::null;

use super::win::wide;

use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    WinHttpWriteData, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
const ACCESS_AUTOMATIC_PROXY: u32 = 4;

pub struct Request {
    session: *mut c_void,
    connect: *mut c_void,
    request: *mut c_void,
}

impl Drop for Request {
    fn drop(&mut self) {
        unsafe {
            if !self.request.is_null() {
                WinHttpCloseHandle(self.request);
            }
            if !self.connect.is_null() {
                WinHttpCloseHandle(self.connect);
            }
            if !self.session.is_null() {
                WinHttpCloseHandle(self.session);
            }
        }
    }
}

impl Request {
    pub fn open(host: &str, path: &str, verb: &str) -> Option<Request> {
        unsafe {
            let agent = wide(concat!("Pulse/", env!("CARGO_PKG_VERSION"), " (benchmark)"));
            let session = WinHttpOpen(agent.as_ptr(), ACCESS_AUTOMATIC_PROXY, null(), null(), 0);
            if session.is_null() {
                return None;
            }
            WinHttpSetTimeouts(session, 8000, 8000, 15000, 15000);
            let host_w = wide(host);
            let connect = WinHttpConnect(session, host_w.as_ptr(), 443, 0);
            if connect.is_null() {
                WinHttpCloseHandle(session);
                return None;
            }
            let verb_w = wide(verb);
            let path_w = wide(path);
            let request = WinHttpOpenRequest(connect, verb_w.as_ptr(), path_w.as_ptr(), null(), null(), null(), WINHTTP_FLAG_SECURE);
            if request.is_null() {
                WinHttpCloseHandle(connect);
                WinHttpCloseHandle(session);
                return None;
            }
            Some(Request { session, connect, request })
        }
    }
    pub fn send(&self, total_len: u32) -> bool {
        unsafe { WinHttpSendRequest(self.request, null(), 0, null(), 0, total_len, 0) != 0 }
    }
    pub fn write(&self, data: &[u8]) -> bool {
        let mut written = 0u32;
        unsafe { WinHttpWriteData(self.request, data.as_ptr() as *const c_void, data.len() as u32, &mut written) != 0 && written as usize == data.len() }
    }
    pub fn receive(&self) -> bool {
        unsafe { WinHttpReceiveResponse(self.request, std::ptr::null_mut()) != 0 }
    }
    pub fn status(&self) -> u32 {
        let mut code = 0u32;
        let mut len = 4u32;
        unsafe { WinHttpQueryHeaders(self.request, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, null(), &mut code as *mut u32 as *mut c_void, &mut len, std::ptr::null_mut()) };
        code
    }
    pub fn read(&self, buf: &mut [u8]) -> Option<usize> {
        let mut read = 0u32;
        let ok = unsafe { WinHttpReadData(self.request, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut read) != 0 };
        ok.then_some(read as usize)
    }
}
