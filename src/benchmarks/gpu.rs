//! GPU benchmark on every adapter through Direct3D 11 (ships with Windows, no
//! extra libraries): the egui window keeps rendering on its own OpenGL context
//! while a separate device on the chosen adapter runs the tests on a worker
//! thread. GPU time comes from timestamp queries, so CPU overhead is excluded.
//!
//! Tests: five scenes that can be watched (`gpu/scenes.rs`: a game-like city, ray tracing, ray
//! marching, fill rate, N-body), FP32 and FP16 tiled matrix multiply ("AI" load), and further
//! compute and memory loads.

use std::ffi::c_void;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{s, PCSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_SRV_DIMENSION_BUFFER};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};

use super::{now_unix, set_extra, set_preview, GpuResult, Kind, Options, Reporter, Slots, Test};

mod scenes;

const N: u32 = 2048; // matrix size
const W: u32 = 1920;
const H: u32 = 1080;
const FILL_LAYERS: u32 = 24;
const COPY_BYTES: u32 = 128 << 20;
const NBODY: u32 = 16384;

/// The graphics cards of the PC, the one with the most memory of its own first: it is the one people
/// want to see.
fn adapters() -> Vec<(IDXGIAdapter1, String)> {
    let mut found: Vec<(usize, IDXGIAdapter1, String)> = Vec::new();
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return Vec::new() };
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(desc) = adapter.GetDesc1() else { continue };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0 {
                found.push((desc.DedicatedVideoMemory, adapter, name_of(&desc.Description)));
            }
        }
    }
    found.sort_by_key(|(memory, ..)| std::cmp::Reverse(*memory));
    found.into_iter().map(|(_, adapter, name)| (adapter, name)).collect()
}

pub fn adapter_names() -> Vec<String> {
    adapters().into_iter().map(|(_, name)| name).collect()
}

fn name_of(wide: &[u16]) -> String {
    let len = wide.iter().position(|c| *c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..len]).trim().to_owned()
}

pub fn run_all(reporter: &Reporter, o: &Options, loads: &[(String, f32)], old: &[GpuResult]) -> Vec<GpuResult> {
    let mut out = Vec::new();
    let adapters = adapters();
    let count = adapters.len().max(1);
    for (i, (adapter, name)) in adapters.into_iter().enumerate() {
        if reporter.cancelled() {
            break;
        }
        reporter.text(name.clone());
        let base = i as f32 / count as f32;
        let span = 1.0 / count as f32;
        let busy = loads
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(&name) || name.contains(n.as_str()) || n.contains(name.as_str()))
            .filter(|(_, l)| *l >= 15.0)
            .map(|(_, l)| format!("other work kept this GPU {l:.0} % busy during the run"))
            .unwrap_or_default();
        // switched-off tests keep the adapter's earlier numbers
        let earlier = old.iter().find(|r| r.name == name);
        let mut result = match Bench::new(&adapter) {
            Ok(b) => b.run(reporter, o, base, span, &name, earlier),
            Err(e) => GpuResult { error: e, ..earlier.cloned().unwrap_or_default() },
        };
        result.when = now_unix();
        result.name = name;
        result.busy_note = busy;
        out.push(result);
    }
    out
}

/// The matrix products of the AI test for as long as they are wanted: `tune` looks for the best clock
/// with them.
pub struct Load {
    bench: Bench,
    reporter: Reporter,
    _products: Products,
}

impl Load {
    /// `card` is its name as the driver says it, which is not always the one of Windows to the letter.
    pub fn new(card: &str, cancel: Arc<AtomicBool>) -> Result<Load, String> {
        let same = |name: &str| name.eq_ignore_ascii_case(card) || name.contains(card) || card.contains(name);
        let (adapter, _) = adapters().into_iter().find(|(_, name)| same(name)).ok_or("Windows does not offer this graphics card at the moment.")?;
        let bench = Bench::new(&adapter)?;
        let products = bench.products(false)?;
        Ok(Load { bench, reporter: Reporter::quiet(cancel), _products: products })
    }

    /// Works for so many seconds; how many 10¹² calculations per second that were.
    pub fn run(&self, seconds: f64) -> Result<f64, String> {
        self.bench.multiply(&self.reporter, seconds, (0.0, 0.0))
    }
}

/// What the card needs at hand for the matrix products: the shader, two matrices, a place for the third.
struct Products {
    _shader: ID3D11ComputeShader,
    _factors: [ID3D11ShaderResourceView; 2],
    _result: ID3D11UnorderedAccessView,
    _size: ID3D11Buffer,
}

struct Bench {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    disjoint: ID3D11Query,
    ts0: ID3D11Query,
    ts1: ID3D11Query,
    level: D3D_FEATURE_LEVEL,
}

fn hr<T>(r: windows::core::Result<T>, what: &str) -> Result<T, String> {
    r.map_err(|e| format!("{what}: {e}"))
}

fn compile(src: &str, entry: PCSTR, target: PCSTR) -> Result<Vec<u8>, String> {
    let mut blob: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    let r = unsafe { D3DCompile(src.as_ptr() as *const c_void, src.len(), PCSTR::null(), None, None, entry, target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut blob, Some(&mut errors)) };
    if let Err(e) = r {
        let msg = errors
            .map(|b| unsafe { String::from_utf8_lossy(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize())).to_string() })
            .unwrap_or_default();
        return Err(format!("shader compile failed: {e} {msg}"));
    }
    let blob = blob.ok_or("no shader bytecode")?;
    Ok(unsafe { std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()).to_vec() })
}

impl Bench {
    fn new(adapter: &IDXGIAdapter1) -> Result<Bench, String> {
        let mut device: Option<ID3D11Device> = None;
        let mut ctx: Option<ID3D11DeviceContext> = None;
        let mut level = D3D_FEATURE_LEVEL_11_0;
        unsafe {
            hr(
                D3D11CreateDevice(
                    adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_FLAG(0),
                    Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    Some(&mut level),
                    Some(&mut ctx),
                ),
                "D3D11CreateDevice",
            )?;
        }
        let device = device.ok_or("no device")?;
        let ctx = ctx.ok_or("no context")?;
        let query = |kind: D3D11_QUERY| -> Result<ID3D11Query, String> {
            let desc = D3D11_QUERY_DESC { Query: kind, MiscFlags: 0 };
            let mut q = None;
            unsafe { hr(device.CreateQuery(&desc, Some(&mut q)), "CreateQuery")? };
            q.ok_or_else(|| "no query".to_owned())
        };
        Ok(Bench { disjoint: query(D3D11_QUERY_TIMESTAMP_DISJOINT)?, ts0: query(D3D11_QUERY_TIMESTAMP)?, ts1: query(D3D11_QUERY_TIMESTAMP)?, device, ctx, level })
    }

    fn buffer(&self, bytes: u32, bind: u32, misc: u32, stride: u32, init: Option<&[u8]>) -> Result<ID3D11Buffer, String> {
        let desc = D3D11_BUFFER_DESC { ByteWidth: bytes, Usage: D3D11_USAGE_DEFAULT, BindFlags: bind, CPUAccessFlags: 0, MiscFlags: misc, StructureByteStride: stride };
        let data = init.map(|d| D3D11_SUBRESOURCE_DATA { pSysMem: d.as_ptr() as *const c_void, SysMemPitch: 0, SysMemSlicePitch: 0 });
        let mut buf = None;
        unsafe { hr(self.device.CreateBuffer(&desc, data.as_ref().map(|d| d as *const _), Some(&mut buf)), "CreateBuffer")? };
        buf.ok_or_else(|| "no buffer".to_owned())
    }

    fn structured(&self, elements: u32, init: Option<&[u8]>) -> Result<(ID3D11Buffer, ID3D11ShaderResourceView, ID3D11UnorderedAccessView), String> {
        let buf = self.buffer(elements * 4, (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_UNORDERED_ACCESS.0) as u32, D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32, 4, init)?;
        let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_UNKNOWN,
            ViewDimension: D3D_SRV_DIMENSION_BUFFER,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: D3D11_BUFFER_SRV { Anonymous1: D3D11_BUFFER_SRV_0 { FirstElement: 0 }, Anonymous2: D3D11_BUFFER_SRV_1 { NumElements: elements } } },
        };
        let uav_desc = D3D11_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_UNKNOWN,
            ViewDimension: D3D11_UAV_DIMENSION_BUFFER,
            Anonymous: D3D11_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D11_BUFFER_UAV { FirstElement: 0, NumElements: elements, Flags: 0 } },
        };
        let mut srv = None;
        let mut uav = None;
        unsafe {
            hr(self.device.CreateShaderResourceView(&buf, Some(&srv_desc), Some(&mut srv)), "CreateShaderResourceView")?;
            hr(self.device.CreateUnorderedAccessView(&buf, Some(&uav_desc), Some(&mut uav)), "CreateUnorderedAccessView")?;
        }
        Ok((buf, srv.ok_or("no srv")?, uav.ok_or("no uav")?))
    }

    fn compute_shader(&self, src: &str) -> Result<ID3D11ComputeShader, String> {
        let code = compile(src, s!("main"), s!("cs_5_0"))?;
        let mut cs = None;
        unsafe { hr(self.device.CreateComputeShader(&code, None, Some(&mut cs)), "CreateComputeShader")? };
        cs.ok_or_else(|| "no compute shader".to_owned())
    }

    /// GPU seconds spent inside `work`, from timestamp queries.
    fn gpu_time(&self, work: impl FnOnce(&ID3D11DeviceContext)) -> Result<f64, String> {
        unsafe {
            self.ctx.Begin(&self.disjoint);
            self.ctx.End(&self.ts0);
            work(&self.ctx);
            self.ctx.End(&self.ts1);
            self.ctx.End(&self.disjoint);
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut dj = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT { Frequency: 0, Disjoint: windows::Win32::Foundation::BOOL(0) };
        loop {
            unsafe {
                let _ = self.ctx.GetData(&self.disjoint, Some(&mut dj as *mut _ as *mut c_void), std::mem::size_of_val(&dj) as u32, 0);
            }
            if dj.Frequency != 0 {
                break;
            }
            if Instant::now() > deadline {
                return Err("GPU did not answer the timing query in 20 s".to_owned());
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        let read = |q: &ID3D11Query| -> u64 {
            let mut v = u64::MAX;
            for _ in 0..200_000 {
                unsafe {
                    let _ = self.ctx.GetData(q, Some(&mut v as *mut u64 as *mut c_void), 8, 0);
                }
                if v != u64::MAX {
                    break;
                }
                std::thread::sleep(Duration::from_micros(100));
            }
            v
        };
        let (a, b) = (read(&self.ts0), read(&self.ts1));
        if dj.Disjoint.as_bool() || a == u64::MAX || b == u64::MAX || b < a {
            return Ok(f64::NAN);
        }
        Ok((b - a) as f64 / dj.Frequency as f64)
    }

    /// Repeats `work` in batches for about `secs` seconds; returns (iterations, GPU seconds).
    fn measure(&self, reporter: &Reporter, secs: f64, fraction: (f32, f32), unit: &str, per_iter: f64, mut work: impl FnMut(&ID3D11DeviceContext), mut between: impl FnMut()) -> Result<(u64, f64), String> {
        let mut batch = 1u64;
        let mut iterations = 0u64;
        let mut gpu_secs = 0.0;
        let started = Instant::now();
        let mut last_between = Instant::now();
        // warm-up: compile / allocate lazily on the first call
        let _ = self.gpu_time(|c| work(c))?;
        while started.elapsed().as_secs_f64() < secs && !reporter.cancelled() {
            let t = self.gpu_time(|c| {
                for _ in 0..batch {
                    work(c);
                }
            })?;
            if t.is_nan() {
                continue;
            }
            iterations += batch;
            gpu_secs += t;
            if t < 0.04 {
                batch = (batch * 2).min(4096);
            }
            let rate = per_iter * batch as f64 / t.max(1e-6);
            reporter.push(rate as f32);
            reporter.number(per_iter * iterations as f64 / gpu_secs.max(1e-9), unit, fraction.0 + fraction.1 * (started.elapsed().as_secs_f64() / secs).min(1.0) as f32);
            // outside the timed region: frame read-back for the live preview
            if last_between.elapsed().as_millis() >= 250 {
                last_between = Instant::now();
                between();
            }
        }
        Ok((iterations, gpu_secs))
    }

    fn fp16_supported(&self) -> bool {
        let mut data = D3D11_FEATURE_DATA_SHADER_MIN_PRECISION_SUPPORT { PixelShaderMinPrecision: 0, AllOtherShaderStagesMinPrecision: 0 };
        let ok = unsafe { self.device.CheckFeatureSupport(D3D11_FEATURE_SHADER_MIN_PRECISION_SUPPORT, &mut data as *mut _ as *mut c_void, std::mem::size_of_val(&data) as u32).is_ok() };
        ok && (data.AllOtherShaderStagesMinPrecision & D3D11_SHADER_MIN_PRECISION_16_BIT.0 as u32) != 0
    }

    /// Lets a scene play for `secs` seconds. Returns the pictures (or steps) it made and the seconds
    /// the card worked on them; showing them in the window is not counted.
    #[allow(clippy::too_many_arguments)]
    fn play(&self, reporter: &Reporter, stage: &scenes::Stage, scene: &dyn scenes::Scene, secs: f64, fraction: (f32, f32), unit: &str, each: f64) -> Result<(u64, f64), String> {
        /// So long the card works between two pictures that are shown.
        const BATCH_S: f64 = 0.022;
        // the driver finishes its own work on the shaders with the first picture
        self.gpu_time(|_| scene.draw(stage, 0.0))?;
        let started = Instant::now();
        let (mut pictures, mut spent, mut batch, mut before) = (0u64, 0.0f64, 1u64, 0.0f64);
        while before < secs && !reporter.cancelled() {
            let now = started.elapsed().as_secs_f64();
            // the pictures of one batch lie evenly in the time since the last one
            let took = self.gpu_time(|_| (1..=batch).for_each(|i| scene.draw(stage, (before + (now - before) * i as f64 / batch as f64) as f32)))?;
            before = now;
            if took.is_nan() || took <= 0.0 {
                continue;
            }
            pictures += batch;
            spent += took;
            let one = took / batch as f64;
            batch = ((BATCH_S / one) as u64).clamp(1, 600);
            reporter.push((each / one) as f32);
            reporter.number(each * pictures as f64 / spent, unit, fraction.0 + fraction.1 * (now / secs).min(1.0) as f32);
            scene.polish(stage);
            stage.show(reporter);
        }
        Ok((pictures, spent))
    }

    /// The tests with a scene: pictures per second of each, and what follows from that.
    fn draw_scenes(&self, reporter: &Reporter, o: &Options, slot: &mut dyn FnMut(Test) -> (f32, f32), name: &str, r: &mut GpuResult) -> Result<(), String> {
        let stage = scenes::Stage::new(self)?;
        let folder = crate::settings::data_dir().join("benchmarks");
        let _ = std::fs::create_dir_all(&folder);
        let safe_name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        for test in Kind::Gpu.tests() {
            let Some(scene) = test.scene().filter(|_| o.has(test)) else { continue };
            if reporter.cancelled() {
                break;
            }
            let place = slot(test);
            reporter.begin(test, &format!("{name} · {}", scene.title), place.0);
            reporter.note(scene.text);
            let secs = test.seconds(o);
            let made: Box<dyn scenes::Scene> = match test {
                Test::GpuGame => Box::new(scenes::City::new(&stage)?),
                Test::GpuTrace => Box::new(scenes::Rays::new(&stage, secs)?),
                Test::GpuRender => Box::new(scenes::Mountains::new(&stage)?),
                Test::GpuFill => Box::new(scenes::Lights::new(&stage)?),
                _ => Box::new(scenes::Galaxy::new(&stage)?),
            };
            let small = f64::from(scenes::SHOWN.0 * scenes::SHOWN.1);
            let filled = f64::from(W) * f64::from(H) * f64::from(FILL_LAYERS);
            let pairs = f64::from(NBODY) * f64::from(NBODY);
            // 3 sub, dot (3 mul + 2 add), 1 add, rsqrt, 3 mul, 3 mad: 16 operations for each pair
            let (unit, each) = match test {
                Test::GpuFill => ("Gpix/s", filled / 1e9),
                Test::GpuNbody => ("GFLOPS", pairs * 16.0 / 1e9),
                Test::GpuTrace => ("M paths/s", small / 1e6),
                _ => ("fps", 1.0),
            };
            let (pictures, spent) = self.play(reporter, &stage, made.as_ref(), secs, place, unit, each)?;
            let rate = pictures as f64 / spent.max(1e-9);
            if pictures == 0 {
                continue;
            }
            reporter.done(test, rate * each);
            match test {
                Test::GpuGame => (r.game_fps, r.game_mtris_s) = (rate, rate * scenes::CITY_TRIANGLES / 1e6),
                Test::GpuTrace => {
                    set_extra(&mut r.extras, "trace_fps", rate);
                    set_extra(&mut r.extras, "trace_mpaths", rate * each);
                }
                Test::GpuRender => (r.render_fps, r.render_gsamples_s) = (rate, rate * small / 1e9),
                Test::GpuFill => r.fill_gpix_s = rate * each,
                _ => {
                    set_extra(&mut r.extras, "nbody_gflops", rate * each);
                    set_extra(&mut r.extras, "nbody_ginter", rate * pairs / 1e9);
                }
            }
            made.polish(&stage);
            if let Some((width, height, picture)) = stage.picture() {
                let path = folder.join(format!("{safe_name}-{}.png", scene.file));
                if image::save_buffer(&path, &picture, width as u32, height as u32, image::ColorType::Rgba8).is_ok() {
                    set_preview(&mut r.previews, scene.file, path.display().to_string());
                }
            }
        }
        Ok(())
    }

    fn run(&self, reporter: &Reporter, o: &Options, base: f32, span: f32, name: &str, earlier: Option<&GpuResult>) -> GpuResult {
        let secs = o.gpu_seconds;
        let mut r = earlier.cloned().unwrap_or_default();
        r.error.clear();
        // this adapter's share of the progress bar, split over its selected tests
        let mut slots = Slots::new(&Kind::Gpu.tests(), o, o.tests);
        let mut slot = |t: Test| {
            let (from, width) = slots.next(t, o);
            (base + span * from, span * width)
        };
        if Kind::Gpu.tests().iter().any(|t| t.scene().is_some() && o.has(*t)) {
            if let Err(e) = self.draw_scenes(reporter, o, &mut slot, name, &mut r) {
                r.error = e;
            }
        }
        let fl = if self.level == D3D_FEATURE_LEVEL_11_1 { "11.1" } else { "11.0" };
        let note = format!("{name} · Direct3D feature level {fl} · GPU time from timestamp queries");
        let mut extras = std::mem::take(&mut r.extras);
        for test in Kind::Gpu.tests() {
            if test.scene().is_some() || !o.has(test) || reporter.cancelled() {
                continue;
            }
            let place = slot(test);
            reporter.begin(test, &format!("{name} · {}", test.label()), place.0);
            reporter.note(&note);
            let measured = match test {
                Test::GpuPeak => self.fma_peak(reporter, secs.min(2.0), place).inspect(|t| r.fma_tflops = *t),
                Test::GpuAi => {
                    let half = (place.0, place.1 * 0.5);
                    self.gemm(reporter, secs, half, false).and_then(|t| {
                        r.fp32_tflops = t;
                        if self.fp16_supported() && !reporter.cancelled() {
                            r.fp16_tflops = self.gemm(reporter, secs, (place.0 + half.1, half.1), true)?;
                        }
                        Ok(t)
                    })
                }
                Test::GpuConv => self.conv(reporter, secs.min(2.0), place).inspect(|g| set_extra(&mut extras, "conv_gflops", *g)),
                Test::GpuVram => self.copy_bandwidth(reporter, secs.min(2.0), place).inspect(|gbs| r.vram_gbs = *gbs),
                Test::GpuFp64 if !self.doubles_supported() => {
                    set_extra(&mut extras, "fp64_unsupported", 1.0);
                    Ok(0.0)
                }
                Test::GpuFp64 => self.fp64_peak(reporter, secs.min(1.5), place).inspect(|g| set_extra(&mut extras, "fp64_gflops", *g)),
                Test::GpuReduce => self.reduce(reporter, secs.min(1.5), place).map(|(gbs, gelem)| {
                    set_extra(&mut extras, "reduce_gbs", gbs);
                    set_extra(&mut extras, "reduce_gelem", gelem);
                    gbs
                }),
                _ => self.dct(reporter, secs.min(1.5), place).inspect(|fps| set_extra(&mut extras, "dct_fps", *fps)),
            };
            reporter.done(test, *measured.as_ref().unwrap_or(&0.0));
            if let Err(e) = measured {
                r.error = e;
            }
        }
        r.extras = extras;
        r
    }

    fn doubles_supported(&self) -> bool {
        let mut data = D3D11_FEATURE_DATA_DOUBLES { DoublePrecisionFloatShaderOps: windows::Win32::Foundation::BOOL(0) };
        let ok = unsafe { self.device.CheckFeatureSupport(D3D11_FEATURE_DOUBLES, &mut data as *mut _ as *mut c_void, std::mem::size_of_val(&data) as u32).is_ok() };
        ok && data.DoublePrecisionFloatShaderOps.as_bool()
    }

    /// Runs a compute shader with float structured inputs (t0..) and one float output (u0) for `secs`.
    fn compute_rate(
        &self,
        reporter: &Reporter,
        secs: f64,
        fraction: (f32, f32),
        unit: &str,
        per_iter: f64,
        src: &str,
        inputs: &[Vec<u8>],
        out_elements: u32,
        constants: Option<&[u32]>,
        dispatch: (u32, u32, u32),
    ) -> Result<(u64, f64), String> {
        let cs = self.compute_shader(src)?;
        let mut keep = Vec::new();
        let mut srvs = Vec::new();
        for init in inputs {
            let (buf, srv, _) = self.structured((init.len() / 4) as u32, Some(init))?;
            keep.push(buf);
            srvs.push(Some(srv));
        }
        let (_o, _, uav) = self.structured(out_elements.max(1), None)?;
        let cb = match constants {
            Some(c) => Some(self.buffer((c.len() * 4).max(16) as u32, D3D11_BIND_CONSTANT_BUFFER.0 as u32, 0, 0, Some(bytemuck_u32(c)))?),
            None => None,
        };
        unsafe {
            self.ctx.CSSetShader(&cs, None);
            if let Some(cb) = &cb {
                self.ctx.CSSetConstantBuffers(0, Some(&[Some(cb.clone())]));
            }
            if !srvs.is_empty() {
                self.ctx.CSSetShaderResources(0, Some(&srvs));
            }
            self.ctx.CSSetUnorderedAccessViews(0, 1, Some(&Some(uav.clone())), None);
        }
        let result = self.measure(reporter, secs, fraction, unit, per_iter, |c| unsafe { c.Dispatch(dispatch.0, dispatch.1, dispatch.2) }, || {});
        unsafe {
            let clear: Vec<Option<ID3D11ShaderResourceView>> = vec![None; srvs.len().max(1)];
            self.ctx.CSSetShaderResources(0, Some(&clear));
            self.ctx.CSSetUnorderedAccessViews(0, 1, Some(&None), None);
            self.ctx.CSSetShader(None::<&ID3D11ComputeShader>, None);
        }
        result
    }

    /// Dependent double-precision chains: FP64 GFLOPS (mul + add counted as 2).
    fn fp64_peak(&self, reporter: &Reporter, secs: f64, fraction: (f32, f32)) -> Result<f64, String> {
        let src = r#"
RWStructuredBuffer<float> O : register(u0);
[numthreads(256, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    double a0 = id.x * 1e-7, a1 = a0 + 0.1, a2 = a0 + 0.2, a3 = a0 + 0.3;
    [loop] for (uint i = 0; i < 256; i++) {
        a0 = a0 * a1 + 0.001; a1 = a1 * a2 + 0.001; a2 = a2 * a3 + 0.001; a3 = a3 * a0 + 0.001;
    }
    O[id.x] = (float)(a0 + a1 + a2 + a3);
}
"#;
        const THREADS: u32 = 1 << 18;
        let flops = THREADS as f64 * 256.0 * 4.0 * 2.0;
        let (iters, gpu_secs) = self.compute_rate(reporter, secs, fraction, "GFLOPS FP64", flops / 1e9, src, &[], THREADS, None, (THREADS / 256, 1, 1))?;
        Ok(flops * iters as f64 / gpu_secs.max(1e-9) / 1e9)
    }

    /// 3×3 convolution, 64 → 64 channels over 128×128 (FP32): GFLOPS.
    fn conv(&self, reporter: &Reporter, secs: f64, fraction: (f32, f32)) -> Result<f64, String> {
        const C: u32 = 64;
        const S: u32 = 128;
        let src = format!(
            r#"
StructuredBuffer<float> I : register(t0);
StructuredBuffer<float> Wt : register(t1);
RWStructuredBuffer<float> O : register(u0);
[numthreads(16, 16, 1)]
void main(uint3 id : SV_DispatchThreadID) {{
    uint x = id.x, y = id.y, o = id.z;
    if (x == 0 || y == 0 || x >= {s} - 1 || y >= {s} - 1) {{ O[(o * {s} + y) * {s} + x] = 0; return; }}
    float acc = 0;
    for (uint ci = 0; ci < {c}; ci++) {{
        uint base = ci * {s} * {s};
        uint wb = (o * {c} + ci) * 9;
        [unroll] for (uint ky = 0; ky < 3; ky++) {{
            uint row = base + (y + ky - 1) * {s} + x - 1;
            acc = mad(I[row], Wt[wb + ky * 3], acc);
            acc = mad(I[row + 1], Wt[wb + ky * 3 + 1], acc);
            acc = mad(I[row + 2], Wt[wb + ky * 3 + 2], acc);
        }}
    }}
    O[(o * {s} + y) * {s} + x] = acc;
}}
"#,
            c = C,
            s = S
        );
        let input: Vec<u8> = (0..C * S * S).flat_map(|i| (((i % 97) as f32) * 0.01).to_le_bytes()).collect();
        let weights: Vec<u8> = (0..C * C * 9).flat_map(|i| (((i % 23) as f32) * 0.01 - 0.11).to_le_bytes()).collect();
        let flops = 2.0 * (C as f64) * (C as f64) * 9.0 * ((S - 2) as f64).powi(2);
        let (iters, gpu_secs) = self.compute_rate(reporter, secs, fraction, "GFLOPS", flops / 1e9, &src, &[input, weights], C * S * S, None, (S / 16, S / 16, C))?;
        Ok(flops * iters as f64 / gpu_secs.max(1e-9) / 1e9)
    }

    /// Sum of 16 M floats through shared-memory trees: (GB/s read, G values/s).
    fn reduce(&self, reporter: &Reporter, secs: f64, fraction: (f32, f32)) -> Result<(f64, f64), String> {
        const ELEMENTS: u32 = 16 << 20;
        let src = r#"
StructuredBuffer<float> I : register(t0);
RWStructuredBuffer<float> O : register(u0);
groupshared float part[256];
[numthreads(256, 1, 1)]
void main(uint3 gid : SV_GroupID, uint3 tid : SV_GroupThreadID) {
    uint base = gid.x * 4096 + tid.x;
    float s = 0;
    [unroll] for (uint k = 0; k < 16; k++) s += I[base + k * 256];
    part[tid.x] = s;
    GroupMemoryBarrierWithGroupSync();
    [unroll] for (uint stride = 128; stride > 0; stride >>= 1) {
        if (tid.x < stride) part[tid.x] += part[tid.x + stride];
        GroupMemoryBarrierWithGroupSync();
    }
    if (tid.x == 0) O[gid.x] = part[0];
}
"#;
        let input: Vec<u8> = (0..ELEMENTS).flat_map(|i| (((i % 13) as f32) * 0.1).to_le_bytes()).collect();
        let bytes = ELEMENTS as f64 * 4.0;
        let (iters, gpu_secs) = self.compute_rate(reporter, secs, fraction, "GB/s", bytes / 1e9, src, &[input], ELEMENTS / 4096, None, (ELEMENTS / 4096, 1, 1))?;
        let per_s = iters as f64 / gpu_secs.max(1e-9);
        Ok((bytes * per_s / 1e9, ELEMENTS as f64 * per_s / 1e9))
    }

    /// 8×8 DCT + JPEG quantisation of every block of a 1920×1080 luma plane: frames/s.
    fn dct(&self, reporter: &Reporter, secs: f64, fraction: (f32, f32)) -> Result<f64, String> {
        let src = r#"
StructuredBuffer<float> I : register(t0);
StructuredBuffer<float> Q : register(t1);
RWStructuredBuffer<float> O : register(u0);
static const float C0 = 0.70710678;
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint bx = id.x % 240, by = id.x / 240;
    if (by >= 135) return;
    float blk[64], tmp[64];
    [unroll] for (uint y = 0; y < 8; y++) [unroll] for (uint x = 0; x < 8; x++) blk[y * 8 + x] = I[(by * 8 + y) * 1920 + bx * 8 + x] - 128.0;
    [unroll] for (uint u = 0; u < 8; u++) {
        float cu = (u == 0) ? C0 : 1.0;
        [unroll] for (uint y2 = 0; y2 < 8; y2++) {
            float s = 0;
            [unroll] for (uint x2 = 0; x2 < 8; x2++) s += cos((2.0 * x2 + 1.0) * u * 0.19634954) * blk[y2 * 8 + x2];
            tmp[y2 * 8 + u] = 0.5 * cu * s;
        }
    }
    [unroll] for (uint v = 0; v < 8; v++) {
        float cv = (v == 0) ? C0 : 1.0;
        [unroll] for (uint u2 = 0; u2 < 8; u2++) {
            float s = 0;
            [unroll] for (uint y3 = 0; y3 < 8; y3++) s += cos((2.0 * y3 + 1.0) * v * 0.19634954) * tmp[y3 * 8 + u2];
            O[id.x * 64 + v * 8 + u2] = round(0.5 * cv * s / Q[v * 8 + u2]);
        }
    }
}
"#;
        const BLOCKS: u32 = 240 * 135;
        let plane: Vec<u8> = (0..1920 * 1080u32).flat_map(|i| (((i % 251) as f32) + ((i / 1920) % 7) as f32 * 3.0).to_le_bytes()).collect();
        let quant: Vec<u8> = [
            16.0f32, 11.0, 10.0, 16.0, 24.0, 40.0, 51.0, 61.0, 12.0, 12.0, 14.0, 19.0, 26.0, 58.0, 60.0, 55.0, 14.0, 13.0, 16.0, 24.0, 40.0, 57.0, 69.0, 56.0, 14.0, 17.0, 22.0, 29.0, 51.0, 87.0, 80.0, 62.0, 18.0, 22.0, 37.0, 56.0, 68.0, 109.0, 103.0, 77.0, 24.0, 35.0, 55.0, 64.0, 81.0, 104.0, 113.0, 92.0, 49.0, 64.0, 78.0, 87.0, 103.0, 121.0, 120.0, 101.0, 72.0, 92.0, 95.0, 98.0, 112.0, 100.0, 103.0, 99.0,
        ]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
        let (iters, gpu_secs) = self.compute_rate(reporter, secs, fraction, "frames/s · 1080p", 1.0, src, &[plane, quant], BLOCKS * 64, None, (BLOCKS / 64 + 1, 1, 1))?;
        Ok(iters as f64 / gpu_secs.max(1e-9))
    }

    fn gemm(&self, reporter: &Reporter, secs: f64, fraction: (f32, f32), half: bool) -> Result<f64, String> {
        let _products = self.products(half)?;
        let speed = self.multiply(reporter, secs, fraction);
        unsafe {
            self.ctx.CSSetShaderResources(0, Some(&[None, None]));
            self.ctx.CSSetUnorderedAccessViews(0, 1, Some(&None), None);
            self.ctx.CSSetShader(None::<&ID3D11ComputeShader>, None);
        }
        speed
    }

    /// Multiplies the matrices that lie ready over and over; 10¹² calculations per second.
    fn multiply(&self, reporter: &Reporter, secs: f64, fraction: (f32, f32)) -> Result<f64, String> {
        let flops = 2.0 * (N as f64).powi(3);
        let (iters, gpu_secs) = self.measure(reporter, secs, fraction, "TFLOPS", flops / 1e12, |c| unsafe { c.Dispatch(N / 64, N / 64, 1) }, || {})?;
        Ok(flops * iters as f64 / gpu_secs.max(1e-9) / 1e12)
    }

    fn products(&self, half: bool) -> Result<Products, String> {
        let ty = if half { "min16float" } else { "float" };
        let src = format!(
            r#"
cbuffer P : register(b0) {{ uint N; uint3 pad; }};
StructuredBuffer<float> A : register(t0);
StructuredBuffer<float> B : register(t1);
RWStructuredBuffer<float> C : register(u0);
groupshared {ty} As[16][64];
groupshared {ty} Bs[16][64];
[numthreads(16, 16, 1)]
void main(uint3 gid : SV_GroupID, uint3 tid : SV_GroupThreadID) {{
    // every thread owns a 4×4 block of the 64×64 tile this group computes
    uint lin = tid.y * 16 + tid.x;
    {ty} acc[4][4];
    [unroll] for (uint i = 0; i < 4; i++) [unroll] for (uint j = 0; j < 4; j++) acc[i][j] = 0;
    for (uint t = 0; t < N; t += 16) {{
        [unroll] for (uint q = 0; q < 4; q++) {{
            uint e = lin + q * 256;
            uint r = e / 16, c = e % 16;
            As[c][r] = ({ty}) A[(gid.y * 64 + r) * N + t + c];
            uint kr = e / 64, cc = e % 64;
            Bs[kr][cc] = ({ty}) B[(t + kr) * N + gid.x * 64 + cc];
        }}
        GroupMemoryBarrierWithGroupSync();
        [unroll] for (uint k = 0; k < 16; k++) {{
            {ty} a[4], b[4];
            [unroll] for (uint i = 0; i < 4; i++) a[i] = As[k][tid.y * 4 + i];
            [unroll] for (uint j = 0; j < 4; j++) b[j] = Bs[k][tid.x * 4 + j];
            [unroll] for (uint i = 0; i < 4; i++) [unroll] for (uint j = 0; j < 4; j++) acc[i][j] = mad(a[i], b[j], acc[i][j]);
        }}
        GroupMemoryBarrierWithGroupSync();
    }}
    [unroll] for (uint i = 0; i < 4; i++) [unroll] for (uint j = 0; j < 4; j++) C[(gid.y * 64 + tid.y * 4 + i) * N + gid.x * 64 + tid.x * 4 + j] = (float) acc[i][j];
}}
"#
        );
        let cs = self.compute_shader(&src)?;
        let elements = N * N;
        let init: Vec<u8> = (0..elements).flat_map(|i| (((i % 97) as f32) * 0.01 - 0.5).to_le_bytes()).collect();
        let (_a, srv_a, _) = self.structured(elements, Some(&init))?;
        let (_b, srv_b, _) = self.structured(elements, Some(&init))?;
        let (_c, _, uav_c) = self.structured(elements, None)?;
        let params = [N, 0, 0, 0];
        let cb = self.buffer(16, D3D11_BIND_CONSTANT_BUFFER.0 as u32, 0, 0, Some(bytemuck_u32(&params)))?;
        unsafe {
            self.ctx.CSSetShader(&cs, None);
            self.ctx.CSSetConstantBuffers(0, Some(&[Some(cb.clone())]));
            self.ctx.CSSetShaderResources(0, Some(&[Some(srv_a.clone()), Some(srv_b.clone())]));
            self.ctx.CSSetUnorderedAccessViews(0, 1, Some(&Some(uav_c.clone())), None);
        }
        Ok(Products { _shader: cs, _factors: [srv_a, srv_b], _result: uav_c, _size: cb })
    }

    /// Dependent FMA chains with no memory traffic: the shader-core peak.
    fn fma_peak(&self, reporter: &Reporter, secs: f64, fraction: (f32, f32)) -> Result<f64, String> {
        let src = r#"
RWStructuredBuffer<float> O : register(u0);
[numthreads(256, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    float a0 = id.x * 1e-7, a1 = a0 + 0.1, a2 = a0 + 0.2, a3 = a0 + 0.3, a4 = a0 + 0.4, a5 = a0 + 0.5, a6 = a0 + 0.6, a7 = a0 + 0.7;
    // chains feed each other, so no compiler can fold the loop into a closed form
    [loop] for (uint i = 0; i < 2048; i++) {
        a0 = mad(a0, a1, 0.001f); a1 = mad(a1, a2, 0.001f); a2 = mad(a2, a3, 0.001f); a3 = mad(a3, a4, 0.001f);
        a4 = mad(a4, a5, 0.001f); a5 = mad(a5, a6, 0.001f); a6 = mad(a6, a7, 0.001f); a7 = mad(a7, a0, 0.001f);
    }
    O[id.x] = a0 + a1 + a2 + a3 + a4 + a5 + a6 + a7;
}
"#;
        let cs = self.compute_shader(src)?;
        const THREADS: u32 = 1 << 20;
        let (_o, _, uav) = self.structured(THREADS, None)?;
        unsafe {
            self.ctx.CSSetShader(&cs, None);
            self.ctx.CSSetUnorderedAccessViews(0, 1, Some(&Some(uav.clone())), None);
        }
        let flops = THREADS as f64 * 2048.0 * 8.0 * 2.0;
        let (iters, gpu_secs) = self.measure(reporter, secs, fraction, "TFLOPS", flops / 1e12, |c| unsafe { c.Dispatch(THREADS / 256, 1, 1) }, || {})?;
        unsafe {
            self.ctx.CSSetUnorderedAccessViews(0, 1, Some(&None), None);
            self.ctx.CSSetShader(None::<&ID3D11ComputeShader>, None);
        }
        Ok(flops * iters as f64 / gpu_secs.max(1e-9) / 1e12)
    }

    fn copy_bandwidth(&self, reporter: &Reporter, secs: f64, fraction: (f32, f32)) -> Result<f64, String> {
        let src = r#"
StructuredBuffer<uint4> A : register(t0);
RWStructuredBuffer<uint4> B : register(u0);
[numthreads(256, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) { B[id.x] = A[id.x]; }
"#;
        let cs = self.compute_shader(src)?;
        let elements = COPY_BYTES / 16;
        let make = |bind: u32| -> Result<ID3D11Buffer, String> { self.buffer(COPY_BYTES, bind, D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32, 16, None) };
        let a = make((D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_UNORDERED_ACCESS.0) as u32)?;
        let b = make((D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_UNORDERED_ACCESS.0) as u32)?;
        let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_UNKNOWN,
            ViewDimension: D3D_SRV_DIMENSION_BUFFER,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: D3D11_BUFFER_SRV { Anonymous1: D3D11_BUFFER_SRV_0 { FirstElement: 0 }, Anonymous2: D3D11_BUFFER_SRV_1 { NumElements: elements } } },
        };
        let uav_desc = D3D11_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_UNKNOWN,
            ViewDimension: D3D11_UAV_DIMENSION_BUFFER,
            Anonymous: D3D11_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D11_BUFFER_UAV { FirstElement: 0, NumElements: elements, Flags: 0 } },
        };
        let mut srv = None;
        let mut uav = None;
        unsafe {
            hr(self.device.CreateShaderResourceView(&a, Some(&srv_desc), Some(&mut srv)), "srv")?;
            hr(self.device.CreateUnorderedAccessView(&b, Some(&uav_desc), Some(&mut uav)), "uav")?;
            self.ctx.CSSetShader(&cs, None);
            self.ctx.CSSetShaderResources(0, Some(&[srv.clone()]));
            self.ctx.CSSetUnorderedAccessViews(0, 1, Some(&uav), None);
        }
        let bytes = 2.0 * COPY_BYTES as f64;
        let (iters, gpu_secs) = self.measure(reporter, secs, fraction, "GB/s", bytes / 1e9, |c| unsafe { c.Dispatch(elements / 256, 1, 1) }, || {})?;
        unsafe {
            self.ctx.CSSetShaderResources(0, Some(&[None]));
            self.ctx.CSSetUnorderedAccessViews(0, 1, Some(&None), None);
            self.ctx.CSSetShader(None::<&ID3D11ComputeShader>, None);
        }
        Ok(bytes * iters as f64 / gpu_secs.max(1e-9) / 1e9)
    }
}

fn bytemuck_u32(v: &[u32]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 4) }
}
