//! DXGI adapter enumeration and live video-memory budgets (vendor independent).

use windows::core::Interface;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIAdapter3, IDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
    DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
};

pub struct DxgiAdapter {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    /// Formatted like the PDH instance names: "0x00000000_0x00015ec4" (lowercase).
    pub luid: String,
    pub dedicated_video: u64,
    pub shared_system: u64,
    pub software: bool,
    adapter3: Option<IDXGIAdapter3>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MemoryInfo {
    pub local_budget: u64,
    pub nonlocal_budget: u64,
}

pub struct Dxgi {
    _factory: IDXGIFactory1,
    pub adapters: Vec<DxgiAdapter>,
}

pub fn vendor_name(vendor_id: u32) -> &'static str {
    match vendor_id {
        0x10DE => "NVIDIA",
        0x1002 | 0x1022 => "AMD",
        0x8086 => "Intel",
        0x1414 => "Microsoft",
        0x5143 => "Qualcomm",
        0x15AD => "VMware",
        0x1AE0 => "Google",
        0x106B => "Apple",
        0x13B5 => "Arm",
        0x1EB1 => "Moore Threads",
        _ => "Unknown vendor",
    }
}

impl Dxgi {
    pub fn new() -> Option<Self> {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1().ok()? };
        let mut adapters = Vec::new();
        for index in 0..32u32 {
            let adapter: IDXGIAdapter1 = match unsafe { factory.EnumAdapters1(index) } {
                Ok(a) => a,
                Err(_) => break,
            };
            let desc = match unsafe { adapter.GetDesc1() } {
                Ok(d) => d,
                Err(_) => continue,
            };
            let name_len = desc.Description.iter().position(|c| *c == 0).unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..name_len]).trim().to_owned();
            let luid = format!(
                "0x{:08x}_0x{:08x}",
                desc.AdapterLuid.HighPart as u32, desc.AdapterLuid.LowPart
            );
            adapters.push(DxgiAdapter {
                name,
                vendor_id: desc.VendorId,
                device_id: desc.DeviceId,
                luid,
                dedicated_video: desc.DedicatedVideoMemory as u64,
                shared_system: desc.SharedSystemMemory as u64,
                software: desc.Flags & 2 != 0,
                adapter3: adapter.cast::<IDXGIAdapter3>().ok(),
            });
        }
        Some(Self {
            _factory: factory,
            adapters,
        })
    }

    pub fn memory(&self, index: usize) -> Option<MemoryInfo> {
        let adapter = self.adapters.get(index)?.adapter3.as_ref()?;
        let mut local = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        let mut nonlocal = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut local) }.ok()?;
        unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut nonlocal) }.ok()?;
        Some(MemoryInfo {
            local_budget: local.Budget,
            nonlocal_budget: nonlocal.Budget,
        })
    }
}
