//! What the graphics card draws in the benchmark. The scenes are made of nothing but mathematics: no
//! picture and no model is loaded. They move by the clock, so a fast card shows the same journey as
//! a slow one, only more smoothly.

use std::cell::{Cell, RefCell};

use windows::Win32::Graphics::Direct3D::D3D_SRV_DIMENSION_TEXTURE2D;

use super::*;

/// Size of the copy that is shown in the window. The scenes made of rays are computed in this size.
pub const SHOWN: (u32, u32) = (1280, 720);

const COMMON: &str = include_str!("../shaders/common.hlsl");
const FINISH: &str = include_str!("../shaders/finish.hlsl");
const CITY: &str = include_str!("../shaders/city.hlsl");
const RAYS: &str = include_str!("../shaders/rays.hlsl");
const MOUNTAINS: &str = include_str!("../shaders/mountains.hlsl");
const LIGHTS: &str = include_str!("../shaders/lights.hlsl");
const GALAXY: &str = include_str!("../shaders/galaxy.hlsl");

/// The text of a shader. While they are being made, `PULSE_SHADERS` names the folder to read them
/// from, so that nothing has to be built.
fn source(name: &str, built_in: &str) -> String {
    let read = |file: &str, built_in: &str| -> String {
        let folder = if cfg!(any(test, feature = "samples")) { std::env::var_os("PULSE_SHADERS") } else { None };
        folder.and_then(|folder| std::fs::read_to_string(std::path::Path::new(&folder).join(format!("{file}.hlsl"))).ok()).unwrap_or_else(|| built_in.to_owned())
    };
    format!("{}\n{}", read("common", COMMON), read(name, built_in))
}

// ---- a little geometry --------------------------------------------------------------------

type V = [f32; 3];
type Matrix = [[f32; 4]; 4];

fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn along(a: V, b: V, k: f32) -> V {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit(a: V) -> V {
    let length = dot(a, a).sqrt().max(1e-9);
    [a[0] / length, a[1] / length, a[2] / length]
}
fn times(a: &Matrix, b: &Matrix) -> Matrix {
    std::array::from_fn(|row| std::array::from_fn(|column| (0..4).map(|i| a[row][i] * b[i][column]).sum()))
}

/// Where a scene is seen from.
#[derive(Clone, Copy)]
pub struct View {
    eye: V,
    right: V,
    up: V,
    ahead: V,
    /// Tangent of half the angle from top to bottom.
    tangent: f32,
}

impl View {
    fn new(eye: V, to: V, roll: f32, tangent: f32) -> View {
        let ahead = unit(sub(to, eye));
        let right = unit(cross([roll.sin(), roll.cos(), 0.0], ahead));
        View { eye, right, up: cross(ahead, right), ahead, tangent }
    }

    fn matrix(&self) -> Matrix {
        let (r, u, a) = (self.right, self.up, self.ahead);
        [
            [r[0], u[0], a[0], 0.0],
            [r[1], u[1], a[1], 0.0],
            [r[2], u[2], a[2], 0.0],
            [-dot(r, self.eye), -dot(u, self.eye), -dot(a, self.eye), 1.0],
        ]
    }

    fn perspective(&self, aspect: f32, near: f32, far: f32) -> Matrix {
        let y = 1.0 / self.tangent;
        let depth = far / (far - near);
        times(&self.matrix(), &[[y / aspect, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, depth, 1.0], [0.0, 0.0, -near * depth, 0.0]])
    }

    /// Without perspective, `reach` to every side: how the sun sees it.
    fn flat(&self, reach: f32, depth: f32) -> Matrix {
        times(&self.matrix(), &[[1.0 / reach, 0.0, 0.0, 0.0], [0.0, 1.0 / reach, 0.0, 0.0], [0.0, 0.0, 1.0 / depth, 0.0], [0.0, 0.0, 0.0, 1.0]])
    }
}

const NONE: Matrix = [[0.0; 4]; 4];

/// The numbers every shader gets, in the order of `common.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Frame {
    view_proj: Matrix,
    under_proj: Matrix,
    sun_proj: Matrix,
    eye: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    ahead: [f32; 4],
    sun: [f32; 4],
    size: [f32; 4],
    pass: [f32; 4],
}

impl Frame {
    fn new(view: &View, sun: V, time: f32, number: u32) -> Frame {
        let aspect = W as f32 / H as f32;
        let four = |v: V, w: f32| [v[0], v[1], v[2], w];
        let view_proj = view.perspective(aspect, 0.4, 1600.0);
        let mirrored: Matrix = [[1.0, 0.0, 0.0, 0.0], [0.0, -1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
        Frame {
            view_proj,
            under_proj: times(&mirrored, &view_proj),
            sun_proj: NONE,
            eye: four(view.eye, time),
            right: four(view.right, aspect),
            up: four(view.up, view.tangent),
            ahead: four(view.ahead, number as f32),
            sun: four(sun, 0.0),
            size: [W as f32, H as f32, 1.0 / W as f32, 1.0 / H as f32],
            pass: [0.0; 4],
        }
    }
}

// ---- the tools of every scene ---------------------------------------------------------------

/// Something to draw into and to read from.
struct Canvas {
    tex: ID3D11Texture2D,
    into: Option<ID3D11RenderTargetView>,
    from: Option<ID3D11ShaderResourceView>,
    width: u32,
    height: u32,
}

struct Depth {
    into: ID3D11DepthStencilView,
    from: Option<ID3D11ShaderResourceView>,
}

const HDR: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;

/// The device with everything that is the same for all scenes, the finished picture and the way to
/// the window.
pub struct Stage<'a> {
    bench: &'a Bench,
    numbers: ID3D11Buffer,
    full: ID3D11VertexShader,
    copy: ID3D11PixelShader,
    shrink: ID3D11PixelShader,
    grow: ID3D11PixelShader,
    finish: ID3D11PixelShader,
    add: ID3D11BlendState,
    near_first: ID3D11DepthStencilState,
    no_depth: ID3D11DepthStencilState,
    /// The finished picture and its smaller copy.
    out: Canvas,
    shown: Canvas,
    copies: [ID3D11Texture2D; 3],
    copied: Cell<usize>,
    last: RefCell<Option<(usize, usize, Vec<u8>)>>,
    /// Light that spills over: half the size, a quarter, …
    glow: Vec<Canvas>,
    number: Cell<u32>,
}

impl<'a> Stage<'a> {
    pub fn new(bench: &'a Bench) -> Result<Stage<'a>, String> {
        let text = source("finish", FINISH);
        let device = &bench.device;
        let small = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..plain(SHOWN.0, SHOWN.1, DXGI_FORMAT_R8G8B8A8_UNORM, 1)
        };
        let staging = || -> Result<ID3D11Texture2D, String> {
            let mut tex = None;
            unsafe { hr(device.CreateTexture2D(&small, None, Some(&mut tex)), "CreateTexture2D copy")? };
            tex.ok_or_else(|| "no copy".to_owned())
        };
        let mut add = None;
        let mut near_first = None;
        let mut no_depth = None;
        let mut samplers = [None, None, None];
        unsafe {
            let one = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_ONE,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_ONE,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let blend = D3D11_BLEND_DESC { AlphaToCoverageEnable: false.into(), IndependentBlendEnable: false.into(), RenderTarget: [one; 8] };
            hr(device.CreateBlendState(&blend, Some(&mut add)), "CreateBlendState")?;
            let mut depth = D3D11_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ALL,
                DepthFunc: D3D11_COMPARISON_LESS_EQUAL,
                ..Default::default()
            };
            hr(device.CreateDepthStencilState(&depth, Some(&mut near_first)), "CreateDepthStencilState")?;
            depth.DepthEnable = false.into();
            depth.DepthWriteMask = D3D11_DEPTH_WRITE_MASK_ZERO;
            hr(device.CreateDepthStencilState(&depth, Some(&mut no_depth)), "CreateDepthStencilState")?;
            let sampler = |filter: D3D11_FILTER, edge: D3D11_TEXTURE_ADDRESS_MODE, compare: D3D11_COMPARISON_FUNC| D3D11_SAMPLER_DESC {
                Filter: filter,
                AddressU: edge,
                AddressV: edge,
                AddressW: edge,
                MipLODBias: 0.0,
                MaxAnisotropy: 1,
                ComparisonFunc: compare,
                BorderColor: [1.0; 4],
                MinLOD: 0.0,
                MaxLOD: f32::MAX,
            };
            let kinds = [
                sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_COMPARISON_NEVER),
                sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_TEXTURE_ADDRESS_WRAP, D3D11_COMPARISON_NEVER),
                sampler(D3D11_FILTER_COMPARISON_MIN_MAG_MIP_LINEAR, D3D11_TEXTURE_ADDRESS_BORDER, D3D11_COMPARISON_LESS_EQUAL),
            ];
            for (kind, slot) in kinds.iter().zip(&mut samplers) {
                hr(device.CreateSamplerState(kind, Some(slot)), "CreateSamplerState")?;
            }
            // closed shapes are drawn from all sides, whatever their winding
            let raster = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                MultisampleEnable: true.into(),
                ScissorEnable: true.into(),
                ..Default::default()
            };
            let mut state = None;
            hr(device.CreateRasterizerState(&raster, Some(&mut state)), "CreateRasterizerState")?;
            bench.ctx.RSSetState(state.as_ref());
            bench.ctx.PSSetSamplers(0, Some(&samplers));
            bench.ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            bench.ctx.IASetInputLayout(None::<&ID3D11InputLayout>);
        }
        let mut glow = Vec::new();
        for level in 1..=6 {
            glow.push(canvas(device, W >> level, H >> level, HDR, 1)?);
        }
        let numbers = bench.buffer(std::mem::size_of::<Frame>() as u32, D3D11_BIND_CONSTANT_BUFFER.0 as u32, 0, 0, None)?;
        unsafe {
            bench.ctx.VSSetConstantBuffers(0, Some(&[Some(numbers.clone())]));
            bench.ctx.PSSetConstantBuffers(0, Some(&[Some(numbers.clone())]));
        }
        Ok(Stage {
            numbers,
            full: bench.vertex(&text, "vs_full")?,
            copy: bench.pixel(&text, "ps_copy")?,
            shrink: bench.pixel(&text, "ps_shrink")?,
            grow: bench.pixel(&text, "ps_grow")?,
            finish: bench.pixel(&text, "ps_finish")?,
            add: add.ok_or("no blend state")?,
            near_first: near_first.ok_or("no depth state")?,
            no_depth: no_depth.ok_or("no depth state")?,
            out: canvas(device, W, H, DXGI_FORMAT_R8G8B8A8_UNORM, 1)?,
            shown: canvas(device, SHOWN.0, SHOWN.1, DXGI_FORMAT_R8G8B8A8_UNORM, 1)?,
            copies: [staging()?, staging()?, staging()?],
            copied: Cell::new(0),
            last: RefCell::new(None),
            glow,
            number: Cell::new(0),
            bench,
        })
    }

    fn set(&self, frame: &Frame) {
        unsafe { self.bench.ctx.UpdateSubresource(&self.numbers, 0, None, (frame as *const Frame).cast(), 0, 0) };
    }

    /// Draws into this canvas from now on.
    fn into(&self, canvas: &Canvas, depth: Option<&Depth>) {
        self.onto(&[canvas], depth);
    }

    fn onto(&self, canvases: &[&Canvas], depth: Option<&Depth>) {
        let views: Vec<Option<ID3D11RenderTargetView>> = canvases.iter().map(|canvas| canvas.into.clone()).collect();
        let ctx = &self.bench.ctx;
        unsafe {
            // what is drawn into now may still be bound for reading
            ctx.PSSetShaderResources(0, Some(&[None, None, None, None]));
            match depth {
                Some(depth) => ctx.OMSetRenderTargets(Some(&views), &depth.into),
                None => ctx.OMSetRenderTargets(Some(&views), None),
            }
            ctx.OMSetDepthStencilState(if depth.is_some() { &self.near_first } else { &self.no_depth }, 0);
        }
        if let Some(first) = canvases.first() {
            self.window(first.width, first.height);
        }
    }

    fn window(&self, width: u32, height: u32) {
        let window = D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: width as f32, Height: height as f32, MinDepth: 0.0, MaxDepth: 1.0 };
        unsafe { self.bench.ctx.RSSetViewports(Some(&[window])) };
        self.only_rows(0, height);
    }

    fn only_rows(&self, top: u32, bottom: u32) {
        let rows = windows::Win32::Foundation::RECT { left: 0, top: top as i32, right: 8192, bottom: bottom as i32 };
        unsafe { self.bench.ctx.RSSetScissorRects(Some(&[rows])) };
    }

    fn read(&self, from: &[&Canvas]) {
        let views: Vec<Option<ID3D11ShaderResourceView>> = from.iter().map(|canvas| canvas.from.clone()).collect();
        unsafe { self.bench.ctx.PSSetShaderResources(0, Some(&views)) };
    }

    /// One triangle that covers everything.
    fn cover(&self, with: &ID3D11PixelShader) {
        unsafe {
            self.bench.ctx.VSSetShader(&self.full, None);
            self.bench.ctx.PSSetShader(with, None);
            self.bench.ctx.Draw(3, 0);
        }
    }

    /// The same in stripes that are handed over one by one: a slow card then never works so long on
    /// one order that Windows takes it for hung.
    fn cover_in_stripes(&self, with: &ID3D11PixelShader, height: u32) {
        const STRIPES: u32 = 9;
        for stripe in 0..STRIPES {
            self.only_rows(height * stripe / STRIPES, height * (stripe + 1) / STRIPES);
            self.cover(with);
            unsafe { self.bench.ctx.Flush() };
        }
        self.only_rows(0, height);
    }

    /// From light to the finished picture: what is brighter than white glows, then the film.
    fn develop(&self, frame: &Frame, light: &Canvas, glow: f32, exposure: f32) {
        let ctx = &self.bench.ctx;
        let mut set = *frame;
        let size = |canvas: &Canvas| [canvas.width as f32, canvas.height as f32, 1.0 / canvas.width as f32, 1.0 / canvas.height as f32];
        for (i, smaller) in self.glow.iter().enumerate() {
            set.size = size(smaller);
            set.pass = [0.0, if i == 0 { 1.0 } else { 0.0 }, 1.0, 0.0];
            self.set(&set);
            self.into(smaller, None);
            self.read(&[if i == 0 { light } else { &self.glow[i - 1] }]);
            self.cover(&self.shrink);
        }
        unsafe { ctx.OMSetBlendState(&self.add, None, 0xffff_ffff) };
        for i in (1..self.glow.len()).rev() {
            set.size = size(&self.glow[i]);
            self.set(&set);
            self.into(&self.glow[i - 1], None);
            self.read(&[&self.glow[i]]);
            self.cover(&self.grow);
        }
        unsafe { ctx.OMSetBlendState(None::<&ID3D11BlendState>, None, 0xffff_ffff) };
        set.size = size(&self.out);
        set.pass = [0.0, 0.0, glow, exposure];
        self.set(&set);
        self.into(&self.out, None);
        self.read(&[light, &self.glow[0]]);
        self.cover(&self.finish);
        unsafe { ctx.PSSetShaderResources(0, Some(&[None, None, None, None])) };
    }

    /// Number of the picture that is drawn now.
    fn next(&self) -> u32 {
        self.number.set(self.number.get() + 1);
        self.number.get()
    }

    /// Hands the picture to the window. It arrives two pictures late, so that nobody waits for the card.
    pub fn show(&self, reporter: &Reporter) {
        self.take(false);
        if let Some((width, height, picture)) = self.last.borrow_mut().take() {
            reporter.frame(width, height, picture);
        }
    }

    fn take(&self, now: bool) {
        let ctx = &self.bench.ctx;
        self.into(&self.shown, None);
        self.read(&[&self.out]);
        self.cover(&self.copy);
        let at = self.copied.get();
        self.copied.set(at + 1);
        unsafe {
            ctx.OMSetRenderTargets(None, None);
            ctx.CopyResource(&self.copies[at % 3], &self.shown.tex);
        }
        let old = if now {
            at
        } else if at >= 2 {
            at - 2
        } else {
            return;
        };
        let copy = &self.copies[old % 3];
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if ctx.Map(copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).is_err() {
                return;
            }
            let (width, height) = (SHOWN.0 as usize, SHOWN.1 as usize);
            let mut picture = Vec::with_capacity(width * height * 4);
            for y in 0..height {
                picture.extend_from_slice(std::slice::from_raw_parts((mapped.pData as *const u8).add(y * mapped.RowPitch as usize), width * 4));
            }
            ctx.Unmap(copy, 0);
            *self.last.borrow_mut() = Some((width, height, picture));
        }
    }

    /// The picture as it is now: width, height and the colours.
    pub fn picture(&self) -> Option<(usize, usize, Vec<u8>)> {
        self.take(true);
        self.last.borrow_mut().take()
    }
}

fn plain(width: u32, height: u32, format: DXGI_FORMAT, samples: u32) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: samples, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    }
}

fn canvas(device: &ID3D11Device, width: u32, height: u32, format: DXGI_FORMAT, samples: u32) -> Result<Canvas, String> {
    let (width, height) = (width.max(1), height.max(1));
    let (mut tex, mut into, mut from) = (None, None, None);
    unsafe {
        hr(device.CreateTexture2D(&plain(width, height, format, samples), None, Some(&mut tex)), "CreateTexture2D")?;
        let tex = tex.as_ref().ok_or("no canvas")?;
        hr(device.CreateRenderTargetView(tex, None, Some(&mut into)), "CreateRenderTargetView")?;
        hr(device.CreateShaderResourceView(tex, None, Some(&mut from)), "CreateShaderResourceView")?;
    }
    Ok(Canvas { tex: tex.ok_or("no canvas")?, into, from, width, height })
}

fn depth(device: &ID3D11Device, width: u32, height: u32, samples: u32) -> Result<Depth, String> {
    let desc = D3D11_TEXTURE2D_DESC {
        BindFlags: (D3D11_BIND_DEPTH_STENCIL.0 | if samples == 1 { D3D11_BIND_SHADER_RESOURCE.0 } else { 0 }) as u32,
        ..plain(width, height, DXGI_FORMAT_R32_TYPELESS, samples)
    };
    let (mut tex, mut into, mut from) = (None, None, None);
    unsafe {
        hr(device.CreateTexture2D(&desc, None, Some(&mut tex)), "CreateTexture2D depth")?;
        let tex = tex.as_ref().ok_or("no depth")?;
        let view = D3D11_DEPTH_STENCIL_VIEW_DESC {
            Format: DXGI_FORMAT_D32_FLOAT,
            ViewDimension: if samples == 1 { D3D11_DSV_DIMENSION_TEXTURE2D } else { D3D11_DSV_DIMENSION_TEXTURE2DMS },
            ..Default::default()
        };
        hr(device.CreateDepthStencilView(tex, Some(&view), Some(&mut into)), "CreateDepthStencilView")?;
        if samples == 1 {
            let read = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_FLOAT,
                ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 } },
            };
            hr(device.CreateShaderResourceView(tex, Some(&read), Some(&mut from)), "CreateShaderResourceView depth")?;
        }
    }
    Ok(Depth { into: into.ok_or("no depth view")?, from })
}

impl Bench {
    fn vertex(&self, text: &str, name: &str) -> Result<ID3D11VertexShader, String> {
        let code = compile_named(text, name, s!("vs_5_0"))?;
        let mut shader = None;
        unsafe { hr(self.device.CreateVertexShader(&code, None, Some(&mut shader)), "CreateVertexShader")? };
        shader.ok_or_else(|| "no vertex shader".to_owned())
    }

    fn pixel(&self, text: &str, name: &str) -> Result<ID3D11PixelShader, String> {
        let code = compile_named(text, name, s!("ps_5_0"))?;
        let mut shader = None;
        unsafe { hr(self.device.CreatePixelShader(&code, None, Some(&mut shader)), "CreatePixelShader")? };
        shader.ok_or_else(|| "no pixel shader".to_owned())
    }
}

fn compile_named(text: &str, name: &str, target: PCSTR) -> Result<Vec<u8>, String> {
    let entry = std::ffi::CString::new(name).map_err(|e| e.to_string())?;
    compile(text, PCSTR(entry.as_ptr() as *const u8), target).map_err(|e| format!("{name}: {e}"))
}

pub trait Scene {
    /// Draws one picture of the moment `time` (seconds). This is what is measured.
    fn draw(&self, stage: &Stage, time: f32);

    /// What only the eye needs: done before a picture is shown, and not measured.
    fn polish(&self, _stage: &Stage) {}
}

fn clear(stage: &Stage, canvas: &Canvas) {
    if let Some(into) = &canvas.into {
        unsafe { stage.bench.ctx.ClearRenderTargetView(into, &[0.0; 4]) };
    }
}

// ---- the city ----------------------------------------------------------------------------------

/// Triangles the city sends through the card for one picture: shadows, reflection and picture.
pub const CITY_TRIANGLES: f64 = ((CITY_HOUSES * CITY_CORNERS + CITY_THINGS * 36) as f64 / 3.0) * 3.0;
const CITY_HOUSES: u32 = 24 * 36 * 12;
const CITY_CORNERS: u32 = 72;
const CITY_THINGS: u32 = 96 * 3 + 144 + 144 + 240 * 3 + 260;
const SHADOW: u32 = 2048;

pub struct City {
    houses: (ID3D11VertexShader, ID3D11PixelShader),
    things: (ID3D11VertexShader, ID3D11PixelShader),
    ground: (ID3D11VertexShader, ID3D11PixelShader),
    sky: ID3D11PixelShader,
    fine: Canvas,
    fine_depth: Depth,
    light: Canvas,
    mirror: Canvas,
    mirror_depth: Depth,
    shadow: Depth,
}

impl City {
    pub fn new(stage: &Stage) -> Result<City, String> {
        let bench = stage.bench;
        let text = source("city", CITY);
        let device = &bench.device;
        Ok(City {
            houses: (bench.vertex(&text, "vs_city")?, bench.pixel(&text, "ps_city")?),
            things: (bench.vertex(&text, "vs_things")?, bench.pixel(&text, "ps_things")?),
            ground: (bench.vertex(&text, "vs_ground")?, bench.pixel(&text, "ps_ground")?),
            sky: bench.pixel(&text, "ps_sky")?,
            fine: canvas(device, W, H, HDR, 4)?,
            fine_depth: depth(device, W, H, 4)?,
            light: canvas(device, W, H, HDR, 1)?,
            mirror: canvas(device, W / 2, H / 2, HDR, 1)?,
            mirror_depth: depth(device, W / 2, H / 2, 1)?,
            shadow: depth(device, SHADOW, SHADOW, 1)?,
        })
    }

    fn view(t: f32) -> View {
        // along the avenue, from the height of a balcony up and down again
        let eye = [4.6 * (t * 0.31).sin(), 12.5 - 8.0 * (t * 0.42 + 1.0).cos(), 15.0 * t + 6.0];
        let to = [eye[0] * 0.3 + 11.0 * (t * 0.23 + 0.4).sin(), eye[1] + 5.0 + 7.0 * (t * 0.37).sin(), eye[2] + 60.0];
        View::new(eye, to, 0.05 * (t * 0.31).cos(), 0.62)
    }
}

impl Scene for City {
    fn draw(&self, stage: &Stage, time: f32) {
        let ctx = &stage.bench.ctx;
        let view = City::view(time);
        let sun = unit([0.42, 0.20, 0.88]);
        let mut frame = Frame::new(&view, sun, time, stage.next());
        // the sun looks at what lies ahead; its picture moves in whole points, or the edges of the shadows would crawl
        let reach = 190.0;
        let middle = along(view.eye, [view.ahead[0], 0.0, view.ahead[2]], 130.0);
        let from_sun = View::new(along(middle, sun, 420.0), middle, 0.0, 1.0);
        let mut sun_proj = from_sun.flat(reach, 900.0);
        for axis in 0..2 {
            let point = 2.0 / SHADOW as f32;
            sun_proj[3][axis] = (sun_proj[3][axis] / point).round() * point;
        }
        frame.sun_proj = sun_proj;
        let draw = |shaders: &(ID3D11VertexShader, ID3D11PixelShader), corners: u32, count: u32, colours: bool| unsafe {
            ctx.VSSetShader(&shaders.0, None);
            if colours {
                ctx.PSSetShader(&shaders.1, None);
            } else {
                ctx.PSSetShader(None::<&ID3D11PixelShader>, None);
            }
            ctx.DrawInstanced(corners, count, 0, 0);
        };
        unsafe {
            // ---- shadows ----
            frame.pass[0] = 2.0;
            stage.set(&frame);
            stage.onto(&[], Some(&self.shadow));
            stage.window(SHADOW, SHADOW);
            ctx.ClearDepthStencilView(&self.shadow.into, D3D11_CLEAR_DEPTH.0 as u32, 1.0, 0);
            draw(&self.houses, CITY_CORNERS, CITY_HOUSES, false);
            draw(&self.things, 36, CITY_THINGS, false);

            // ---- what the street reflects ----
            frame.pass[0] = 1.0;
            stage.set(&frame);
            stage.into(&self.mirror, Some(&self.mirror_depth));
            ctx.PSSetShaderResources(1, Some(&[self.shadow.from.clone()]));
            ctx.ClearDepthStencilView(&self.mirror_depth.into, D3D11_CLEAR_DEPTH.0 as u32, 1.0, 0);
            draw(&self.houses, CITY_CORNERS, CITY_HOUSES, true);
            draw(&self.things, 36, CITY_THINGS, true);
            stage.cover(&self.sky);

            // ---- the picture ----
            frame.pass[0] = 0.0;
            stage.set(&frame);
            stage.into(&self.fine, Some(&self.fine_depth));
            ctx.PSSetShaderResources(0, Some(&[self.mirror.from.clone(), self.shadow.from.clone()]));
            ctx.ClearDepthStencilView(&self.fine_depth.into, D3D11_CLEAR_DEPTH.0 as u32, 1.0, 0);
            draw(&self.houses, CITY_CORNERS, CITY_HOUSES, true);
            draw(&self.things, 36, CITY_THINGS, true);
            draw(&self.ground, 6, 1, true);
            stage.cover(&self.sky);
            ctx.OMSetRenderTargets(None, None);
            ctx.ResolveSubresource(&self.light.tex, 0, &self.fine.tex, 0, HDR);
        }
        stage.develop(&frame, &self.light, 0.16, 1.15);
    }
}

// ---- the studio: light followed through a room --------------------------------------------------

/// How the studio is seen, one after the other.
const SHOTS: [(V, V, f32); 3] = [
    ([0.0, 1.95, -7.6], [0.0, 1.30, 0.0], 0.40),
    ([-3.7, 0.95, -4.4], [0.55, 1.05, 0.6], 0.42),
    ([3.4, 3.3, -4.9], [-0.1, 0.85, 0.1], 0.40),
];

pub struct Rays {
    trace: ID3D11PixelShader,
    doubt: ID3D11PixelShader,
    smooth: ID3D11PixelShader,
    /// Mean light, shape and paint of the paths so far; the old and the new one change places.
    means: [[Canvas; 3]; 2],
    quiet: [Canvas; 2],
    /// Which of the two is the newest, how many paths are in it, and which view it shows.
    state: Cell<(usize, u32, usize)>,
    frame: Cell<Option<Frame>>,
    /// Seconds for each view.
    each: f32,
}

impl Rays {
    pub fn new(stage: &Stage, seconds: f64) -> Result<Rays, String> {
        let bench = stage.bench;
        let device = &bench.device;
        let text = source("rays", RAYS);
        let (w, h) = SHOWN;
        let means = || -> Result<[Canvas; 3], String> { Ok([canvas(device, w, h, DXGI_FORMAT_R32G32B32A32_FLOAT, 1)?, canvas(device, w, h, HDR, 1)?, canvas(device, w, h, HDR, 1)?]) };
        let rays = Rays {
            trace: bench.pixel(&text, "ps_trace")?,
            doubt: bench.pixel(&text, "ps_doubt")?,
            smooth: bench.pixel(&text, "ps_smooth")?,
            means: [means()?, means()?],
            quiet: [canvas(device, w, h, HDR, 1)?, canvas(device, w, h, HDR, 1)?],
            state: Cell::new((0, 0, usize::MAX)),
            frame: Cell::new(None),
            each: (seconds as f32 / SHOTS.len() as f32).max(0.5),
        };
        rays.means.iter().flatten().for_each(|canvas| clear(stage, canvas));
        Ok(rays)
    }
}

impl Scene for Rays {
    fn draw(&self, stage: &Stage, time: f32) {
        let shot = ((time / self.each) as usize).min(SHOTS.len() - 1);
        let (newest, paths, before) = self.state.get();
        let paths = if shot == before { paths } else { 0 };
        let (eye, to, tangent) = SHOTS[shot];
        let view = View::new(eye, to, 0.0, tangent);
        let mut frame = Frame::new(&view, [0.0, 1.0, 0.0], time, stage.next());
        frame.pass = [paths as f32, dot(sub(to, eye), view.ahead), 0.0, 0.0];
        let (w, h) = (SHOWN.0 as f32, SHOWN.1 as f32);
        frame.size = [w, h, 1.0 / w, 1.0 / h];
        stage.set(&frame);
        let other = 1 - newest;
        stage.onto(&self.means[other].iter().collect::<Vec<_>>(), None);
        stage.read(&self.means[newest].iter().collect::<Vec<_>>());
        stage.cover_in_stripes(&self.trace, SHOWN.1);
        self.state.set((other, paths + 1, shot));
        self.frame.set(Some(frame));
    }

    fn polish(&self, stage: &Stage) {
        let (newest, paths, _) = self.state.get();
        let Some(mut frame) = self.frame.get() else { return };
        let [light, shape, paint] = &self.means[newest];
        frame.pass[0] = paths as f32;
        stage.set(&frame);
        stage.into(&self.quiet[0], None);
        stage.read(&[light]);
        stage.cover(&self.doubt);
        let mut at = 0;
        for gap in [1.0, 2.0, 4.0, 8.0] {
            frame.pass[2] = gap;
            stage.set(&frame);
            stage.into(&self.quiet[1 - at], None);
            stage.read(&[light, shape, paint, &self.quiet[at]]);
            stage.cover_in_stripes(&self.smooth, SHOWN.1);
            at = 1 - at;
        }
        stage.develop(&frame, &self.quiet[at], 0.14, 1.0);
    }
}

// ---- the lake between the mountains --------------------------------------------------------------

pub struct Mountains {
    paint: ID3D11PixelShader,
    grain: ID3D11ShaderResourceView,
    light: Canvas,
}

/// Random numbers that are the same in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    /// Around zero, seldom far from it.
    fn bell(&mut self) -> f32 {
        (0..6).map(|_| self.roll()).sum::<f32>() / 3.0 - 1.0
    }
}

impl Mountains {
    pub fn new(stage: &Stage) -> Result<Mountains, String> {
        const SIDE: u32 = 256;
        let bench = stage.bench;
        let mut dice = Dice(7);
        let numbers: Vec<f32> = (0..SIDE * SIDE).map(|_| dice.roll()).collect();
        let desc = D3D11_TEXTURE2D_DESC { BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, ..plain(SIDE, SIDE, DXGI_FORMAT_R32_FLOAT, 1) };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: numbers.as_ptr().cast(), SysMemPitch: SIDE * 4, SysMemSlicePitch: 0 };
        let (mut tex, mut grain) = (None, None);
        unsafe {
            hr(bench.device.CreateTexture2D(&desc, Some(&data), Some(&mut tex)), "CreateTexture2D grain")?;
            hr(bench.device.CreateShaderResourceView(tex.as_ref().ok_or("no grain")?, None, Some(&mut grain)), "CreateShaderResourceView grain")?;
        }
        Ok(Mountains {
            paint: bench.pixel(&source("mountains", MOUNTAINS), "ps_mountains")?,
            grain: grain.ok_or("no grain")?,
            light: canvas(&bench.device, SHOWN.0, SHOWN.1, HDR, 1)?,
        })
    }
}

impl Scene for Mountains {
    fn draw(&self, stage: &Stage, time: f32) {
        let z = 26.0 * time;
        let x = |z: f32| 90.0 * (z * 0.0021).sin();
        let eye = [x(z) + 14.0 * (time * 0.16).sin(), 15.0 + 7.0 * (time * 0.30).sin(), z];
        let to = [x(z + 700.0) + 170.0 * (time * 0.12 - 0.35).sin(), 78.0, z + 700.0];
        let view = View::new(eye, to, 0.03 * (time * 0.35).sin(), 0.52);
        let frame = Frame::new(&view, unit([0.46, 0.155, 0.82]), time, stage.next());
        stage.set(&frame);
        stage.into(&self.light, None);
        unsafe { stage.bench.ctx.PSSetShaderResources(0, Some(&[Some(self.grain.clone())])) };
        stage.cover_in_stripes(&self.paint, SHOWN.1);
        stage.develop(&frame, &self.light, 0.10, 0.92);
    }
}

// ---- lights out of focus: fill rate -----------------------------------------------------------------

pub struct Lights {
    night: ID3D11PixelShader,
    layers: (ID3D11VertexShader, ID3D11PixelShader),
    pattern: Canvas,
}

impl Lights {
    pub fn new(stage: &Stage) -> Result<Lights, String> {
        let bench = stage.bench;
        let text = source("lights", LIGHTS);
        let pattern = canvas(&bench.device, 1024, 1024, DXGI_FORMAT_R8G8B8A8_UNORM, 1)?;
        stage.into(&pattern, None);
        stage.cover(&bench.pixel(&text, "ps_pattern")?);
        Ok(Lights { night: bench.pixel(&text, "ps_night")?, layers: (bench.vertex(&text, "vs_layers")?, bench.pixel(&text, "ps_layers")?), pattern })
    }
}

impl Scene for Lights {
    fn draw(&self, stage: &Stage, time: f32) {
        let ctx = &stage.bench.ctx;
        let frame = Frame::new(&View::new([0.0; 3], [0.0, 0.0, 1.0], 0.0, 0.6), [0.0, 1.0, 0.0], time, stage.next());
        stage.set(&frame);
        stage.into(&stage.out, None);
        stage.cover(&self.night);
        stage.read(&[&self.pattern]);
        unsafe {
            ctx.OMSetBlendState(&stage.add, None, 0xffff_ffff);
            ctx.VSSetShader(&self.layers.0, None);
            ctx.PSSetShader(&self.layers.1, None);
            ctx.DrawInstanced(3, FILL_LAYERS, 0, 0);
            ctx.OMSetBlendState(None::<&ID3D11BlendState>, None, 0xffff_ffff);
        }
    }
}

// ---- two galaxies: the N-body test ---------------------------------------------------------------------

/// Bodies that pull at each other; the step is what is measured, the drawing is not.
pub struct Galaxy {
    pull: ID3D11ComputeShader,
    space: ID3D11PixelShader,
    sparks: (ID3D11VertexShader, ID3D11PixelShader),
    bodies: [(ID3D11ShaderResourceView, ID3D11UnorderedAccessView); 2],
    newest: Cell<usize>,
    time: Cell<f32>,
    light: Canvas,
}

impl Galaxy {
    pub fn new(stage: &Stage) -> Result<Galaxy, String> {
        let bench = stage.bench;
        let text = source("galaxy", GALAXY).replace("BODIES", &NBODY.to_string());
        let start: Vec<u8> = galaxies().iter().flatten().flat_map(|number| number.to_le_bytes()).collect();
        let buffer = |start: &[u8]| -> Result<(ID3D11ShaderResourceView, ID3D11UnorderedAccessView), String> {
            let bind = (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_UNORDERED_ACCESS.0) as u32;
            let buffer = bench.buffer(NBODY * 32, bind, D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32, 32, Some(start))?;
            let (mut from, mut into) = (None, None);
            unsafe {
                hr(bench.device.CreateShaderResourceView(&buffer, None, Some(&mut from)), "CreateShaderResourceView bodies")?;
                hr(bench.device.CreateUnorderedAccessView(&buffer, None, Some(&mut into)), "CreateUnorderedAccessView bodies")?;
            }
            Ok((from.ok_or("no bodies")?, into.ok_or("no bodies")?))
        };
        let code = compile_named(&text, "cs_pull", s!("cs_5_0"))?;
        let mut pull = None;
        unsafe { hr(bench.device.CreateComputeShader(&code, None, Some(&mut pull)), "CreateComputeShader")? };
        Ok(Galaxy {
            pull: pull.ok_or("no compute shader")?,
            space: bench.pixel(&text, "ps_space")?,
            sparks: (bench.vertex(&text, "vs_sparks")?, bench.pixel(&text, "ps_sparks")?),
            bodies: [buffer(&start)?, buffer(&start)?],
            newest: Cell::new(0),
            time: Cell::new(0.0),
            light: canvas(&bench.device, W, H, HDR, 1)?,
        })
    }

    fn frame(&self, time: f32, number: u32) -> Frame {
        let turn = 0.25 + time * 0.10;
        let eye = [3.5 * turn.sin(), 1.75 + 0.4 * (time * 0.2).sin(), -3.5 * turn.cos()];
        Frame::new(&View::new(eye, [0.0, -0.1, 0.0], 0.16, 0.36), [0.0, 1.0, 0.0], time, number)
    }
}

impl Scene for Galaxy {
    fn draw(&self, stage: &Stage, time: f32) {
        const SPEED: f32 = 0.62;
        let ctx = &stage.bench.ctx;
        // the same journey on every card; a slow one takes larger steps, but none that would tear orbits apart
        let step = (time - self.time.replace(time)).clamp(0.0, 0.022) * SPEED;
        let mut frame = self.frame(time, stage.next());
        frame.pass[0] = step;
        stage.set(&frame);
        let from = self.newest.get();
        unsafe {
            ctx.CSSetShader(&self.pull, None);
            ctx.CSSetConstantBuffers(0, Some(&[Some(stage.numbers.clone())]));
            ctx.CSSetShaderResources(0, Some(&[Some(self.bodies[from].0.clone())]));
            ctx.CSSetUnorderedAccessViews(0, 1, Some(&Some(self.bodies[1 - from].1.clone())), None);
            ctx.Dispatch(NBODY / 256, 1, 1);
            ctx.CSSetUnorderedAccessViews(0, 1, Some(&None), None);
            ctx.CSSetShaderResources(0, Some(&[None]));
        }
        self.newest.set(1 - from);
    }

    fn polish(&self, stage: &Stage) {
        let ctx = &stage.bench.ctx;
        let frame = self.frame(self.time.get(), stage.number.get());
        stage.set(&frame);
        stage.into(&self.light, None);
        stage.cover(&self.space);
        unsafe {
            ctx.OMSetBlendState(&stage.add, None, 0xffff_ffff);
            ctx.VSSetShaderResources(0, Some(&[Some(self.bodies[self.newest.get()].0.clone())]));
            ctx.VSSetShader(&self.sparks.0, None);
            ctx.PSSetShader(&self.sparks.1, None);
            ctx.Draw(NBODY * 6, 0);
            ctx.VSSetShaderResources(0, Some(&[None]));
            ctx.OMSetBlendState(None::<&ID3D11BlendState>, None, 0xffff_ffff);
        }
        stage.develop(&frame, &self.light, 0.55, 1.5);
    }
}

/// Two discs of stars, each round a heavy middle, on their way to each other: place and mass, speed
/// and where in the disc a body began.
fn galaxies() -> Vec<[f32; 8]> {
    const MIDDLE: f32 = 1.0;
    const DISC: f32 = 0.16;
    let mut dice = Dice(20);
    let half = NBODY as usize / 2;
    let mut bodies = Vec::with_capacity(half * 2);
    // place, course, how the disc leans forward and to the side, which way it turns
    let two: [(V, V, f32, f32, f32); 2] =
        [([-1.15, 0.18, 0.12], [0.30, -0.03, 0.14], -0.30, 0.34, 1.0), ([1.15, -0.18, -0.12], [-0.30, 0.03, -0.14], -0.85, -0.38, -1.0)];
    for (which, (centre, drift, tilt, side, turn)) in two.into_iter().enumerate() {
        for i in 0..half {
            if i == 0 {
                bodies.push([centre[0], centre[1], centre[2], MIDDLE, drift[0], drift[1], drift[2], which as f32]);
                continue;
            }
            let part = dice.roll();
            let r = 0.13 - 0.30 * (1.0 - part * 0.955).ln();
            // two arms that are wound up, and stars between them
            let arm = if dice.roll() < 0.5 { 0.0 } else { std::f32::consts::PI };
            let mut angle = dice.roll() * std::f32::consts::TAU;
            if dice.roll() < 0.72 {
                angle = arm + 2.3 * (r / 0.13).ln() * turn + dice.bell() * 0.75;
            }
            let inside = MIDDLE + DISC * part;
            let speed = (inside * r * r / (r * r + 0.0009).powf(1.5)).sqrt() * turn;
            let flat = [r * angle.cos(), dice.bell() * 0.028, r * angle.sin()];
            let course = [-speed * angle.sin(), 0.0, speed * angle.cos()];
            let lean = |v: V| -> V {
                let v = [v[0] * side.cos() - v[1] * side.sin(), v[0] * side.sin() + v[1] * side.cos(), v[2]];
                [v[0], v[1] * tilt.cos() - v[2] * tilt.sin(), v[1] * tilt.sin() + v[2] * tilt.cos()]
            };
            let (at, course) = (lean(flat), lean(course));
            bodies.push([
                centre[0] + at[0],
                centre[1] + at[1],
                centre[2] + at[2],
                DISC / half as f32,
                drift[0] + course[0],
                drift[1] + course[1],
                drift[2] + course[2],
                which as f32 + (r / 1.2).clamp(0.0, 0.999),
            ]);
        }
    }
    bodies
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn galaxies_hold_together_at_the_start() {
        let bodies = galaxies();
        assert_eq!(bodies.len(), NBODY as usize);
        assert!(bodies.iter().flatten().all(|number| number.is_finite()));
        let push: f32 = bodies.iter().map(|b| b[3] * b[4]).sum();
        assert!(push.abs() < 0.02, "they drift away together: {push}");
    }

    #[test]
    fn a_view_puts_what_lies_ahead_into_the_middle() {
        let view = View::new([1.0, 2.0, 3.0], [1.0, 2.0, 13.0], 0.0, 0.6);
        let place = |m: &Matrix, p: V| -> [f32; 3] {
            let at: [f32; 4] = std::array::from_fn(|i| p[0] * m[0][i] + p[1] * m[1][i] + p[2] * m[2][i] + m[3][i]);
            [at[0] / at[3], at[1] / at[3], at[2] / at[3]]
        };
        let m = view.perspective(16.0 / 9.0, 0.5, 100.0);
        let middle = place(&m, [1.0, 2.0, 13.0]);
        assert!(middle[0].abs() < 1e-5 && middle[1].abs() < 1e-5 && middle[2] > 0.9 && middle[2] < 1.0, "{middle:?}");
        // to the right and up on the screen
        let other = place(&m, [2.0, 3.0, 13.0]);
        assert!(other[0] > 0.0 && other[1] > 0.0, "{other:?}");
        let flat = place(&view.flat(10.0, 100.0), [6.0, 2.0, 53.0]);
        assert!((flat[0] - 0.5).abs() < 1e-5 && flat[1].abs() < 1e-5 && (flat[2] - 0.5).abs() < 1e-5, "{flat:?}");
    }

    #[test]
    fn the_numbers_have_the_size_the_shaders_expect() {
        assert_eq!(std::mem::size_of::<Frame>(), 3 * 64 + 7 * 16);
    }

    /// Draws the scenes and writes pictures: `PULSE_SCENES="city:0.5,3,6;rays:2"`, `PULSE_SCENE_GPU`
    /// a part of the name of the card, `PULSE_SCENE_FOLDER` where the pictures go.
    #[test]
    #[ignore]
    fn live_scenes() {
        let wanted = std::env::var("PULSE_SCENES").unwrap_or_else(|_| "city:1".to_owned());
        let card = std::env::var("PULSE_SCENE_GPU").unwrap_or_default().to_lowercase();
        let folder = std::path::PathBuf::from(std::env::var("PULSE_SCENE_FOLDER").expect("PULSE_SCENE_FOLDER"));
        let count: u32 = std::env::var("PULSE_SCENE_FRAMES").ok().and_then(|n| n.parse().ok()).unwrap_or(12);
        let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }.expect("factory");
        let mut i = 0;
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
            i += 1;
            let desc = unsafe { adapter.GetDesc1() }.expect("name");
            let name = name_of(&desc.Description);
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || !name.to_lowercase().contains(&card) {
                continue;
            }
            let bench = Bench::new(&adapter).expect("device");
            let stage = Stage::new(&bench).expect("stage");
            for part in wanted.split(';') {
                let (which, times) = part.split_once(':').unwrap_or((part, "1"));
                let begun = Instant::now();
                let scene = match which {
                    "city" => City::new(&stage).map(|scene| Box::new(scene) as Box<dyn Scene>),
                    // a run of six seconds with three views
                    "rays" => Rays::new(&stage, 6.0).map(|scene| Box::new(scene) as Box<dyn Scene>),
                    "mountains" => Mountains::new(&stage).map(|scene| Box::new(scene) as Box<dyn Scene>),
                    "lights" => Lights::new(&stage).map(|scene| Box::new(scene) as Box<dyn Scene>),
                    "galaxy" => Galaxy::new(&stage).map(|scene| Box::new(scene) as Box<dyn Scene>),
                    other => panic!("no scene {other}"),
                };
                let scene = scene.unwrap_or_else(|e| panic!("{e}"));
                let made = begun.elapsed();
                let mut clock = 0.0f32;
                for time in times.split(',').filter_map(|t| t.trim().parse::<f32>().ok()) {
                    while clock < time {
                        let _ = bench.gpu_time(|_| scene.draw(&stage, clock)).expect("draws");
                        clock += 1.0 / 60.0;
                    }
                    let spent = bench.gpu_time(|_| (0..count).for_each(|n| scene.draw(&stage, time + n as f32 * 0.0001))).expect("draws");
                    scene.polish(&stage);
                    let (width, height, picture) = stage.picture().expect("picture");
                    let short: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).take(10).collect();
                    let file = folder.join(format!("{which}-{short}-{time}.png"));
                    image::save_buffer(&file, &picture, width as u32, height as u32, image::ColorType::Rgba8).expect("saved");
                    eprintln!("{which} on {name} at {time} s: {:.1} pictures/s, shaders made in {:.1} s", f64::from(count) / spent, made.as_secs_f64());
                }
                let removed = unsafe { bench.device.GetDeviceRemovedReason() };
                assert!(removed.is_ok(), "the card gave up: {removed:?}");
            }
        }
    }
}
