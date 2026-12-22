//! The Genie on the GPU: a picture of the window poured through the funnel of
//! `macrust_ui::genie` by a pixel shader. The shader finds the window's edges
//! for its own row, so there is no mesh, no strips and no seams, and at rest
//! every pixel is exactly the window's own.
//!
//! The surface is a DirectComposition swap chain in a click-through window
//! just below the Dock, so nothing is copied through the CPU after the
//! picture has been uploaded once. Lives on the scale thread (`scale.rs`).
//!
//! Pacing: the swap chain has a frame latency waitable object, signalled once
//! it can take a frame for the next composition. Every present takes exactly
//! one signal: more would queue frames and the picture would trail its clock.

use std::time::{Duration, Instant};

use macrust_ui::genie::{self, Frame, Path};
use windows::Win32::Foundation::{COLORREF, CloseHandle, HANDLE, HMODULE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    DXGI_FRAME_STATISTICS,
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2, IDXGISwapChain2,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, LWA_ALPHA, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, Interface, PCSTR, PCWSTR, s, w};

const SHADER: &str = r"
cbuffer Run : register(b0) {
  float4 win;    // the window at rest: x, y, w, h (screen px)
  float4 shape;  // bend, top edge, neck width, where the curve ends
  float4 look;   // icon centre x, first hidden row, shadow alpha, shadow sigma
  float4 place;  // the surface's corner x, y; opacity; shadow above the top edge
};
Texture2D picture : register(t0);
SamplerState taps : register(s0);

float4 vs(uint i : SV_VertexID) : SV_Position {
  return float4(i == 1 ? 3 : -1, i == 2 ? -3 : 1, 0, 1);
}

float2 span(float y) {
  float u = saturate((y - win.y) / max(shape.w - win.y, 1));
  float g = (0.5 - 0.5 * cos(3.14159265 * u)) * shape.x;
  return float2(lerp(win.x, look.x - shape.z / 2, g), lerp(win.x + win.z, look.x + shape.z / 2, g));
}

float4 ps(float4 at : SV_Position) : SV_Target {
  float2 p = at.xy + place.xy;
  float bottom = shape.y + win.w;
  float row = clamp(p.y, shape.y, bottom);
  float2 e = span(row);
  float2 slope = span(row + 0.5) - span(row - 0.5);
  float wide = max(e.y - e.x, 1);

  float u = (p.x - e.x) / wide;
  float v = (p.y - shape.y) / win.w;
  float2 dy = float2(-(slope.x + u * (slope.y - slope.x)) / wide, 1 / win.w);
  float inside = saturate(p.x - e.x + 0.5) * saturate(e.y - p.x + 0.5)
               * saturate(p.y - shape.y + 0.5) * saturate(bottom - p.y + 0.5);
  float4 c = picture.SampleGrad(taps, float2(u, v), float2(1 / wide, 0), dy) * inside;

  // The shadow follows the silhouette, measured square to the slanted edge.
  float2 side = float2(e.x - p.x, p.x - e.y) / sqrt(1 + slope * slope);
  float over = max((shape.y - p.y) / place.w, p.y - bottom);
  float d = length(max(float2(max(side.x, side.y), over), 0)) / look.w;
  c.a += look.z * exp(-d * d) * (1 - c.a);
  return c * place.z * (p.y < look.y);
}
";

#[repr(C)]
#[derive(Clone, Copy)]
struct Constants([[f32; 4]; 4]);

/// A window's pixels on the GPU, with smaller copies for the narrow end.
pub(super) struct Picture {
    view: ID3D11ShaderResourceView,
    pub w: i32,
    pub h: i32,
}

impl Picture {
    pub fn bytes(&self) -> usize {
        self.w as usize * self.h as usize * 4 * 4 / 3
    }
}

/// One window to draw.
pub(super) struct Shot<'a> {
    pub picture: &'a Picture,
    pub path: Path,
    pub frame: Frame,
    /// 0 to 1: none while the real window, with its own shadow, is under it.
    pub shadow: f32,
    pub opacity: f32,
}

pub(super) struct Warp {
    pub hwnd: HWND,
    pub origin: (i32, i32),
    pub size: (i32, i32),
    shown: bool,
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    swap: IDXGISwapChain2,
    /// Signalled when the swap chain can take a frame.
    pub ready: HANDLE,
    /// Reached once the graphics card has drawn the last frame.
    drawn: ID3D11Query,
    /// `ready` was waited for and no frame has been presented since.
    pub credit: bool,
    target: ID3D11RenderTargetView,
    constants: ID3D11Buffer,
    // They keep the composition alive.
    _comp: (IDCompositionDevice, IDCompositionTarget, IDCompositionVisual),
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

fn class() -> PCWSTR {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let name = w!("macRustGenie");
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: GetModuleHandleW(PCWSTR::null()).unwrap_or_default().into(),
            lpszClassName: name,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
    name
}

fn none<T>(v: Option<T>, what: &str) -> Result<T, String> {
    v.ok_or_else(|| format!("{what}: nothing returned"))
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob, String> {
    let (mut code, mut errors) = (None, None);
    let r = unsafe {
        D3DCompile(SHADER.as_ptr().cast(), SHADER.len(), s!("genie"), None, None, entry, target, 0, 0, &mut code, Some(&mut errors))
    };
    r.map_err(|e| {
        let text = errors.map(|b: ID3DBlob| String::from_utf8_lossy(bytes(&b)).into_owned()).unwrap_or_default();
        format!("shader: {e} {text}")
    })?;
    none(code, "shader")
}

fn bytes(b: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer().cast(), b.GetBufferSize()) }
}

impl Warp {
    /// A surface of `size` px at `origin`: the Dock's display without the rows
    /// of the menu bar (a window over the whole display would make Explorer
    /// announce a full-screen app).
    pub fn new(origin: (i32, i32), size: (i32, i32)) -> Result<Warp, String> {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST,
                class(),
                w!("macRust genie"),
                WS_POPUP,
                origin.0,
                origin.1,
                size.0,
                size.1,
                None,
                None,
                GetModuleHandleW(PCWSTR::null()).ok().map(Into::into),
                None,
            )
        }
        .map_err(|e| format!("window: {e}"))?;
        Self::build(hwnd, origin, size).inspect_err(|_| unsafe {
            let _ = DestroyWindow(hwnd);
        })
    }

    fn build(hwnd: HWND, origin: (i32, i32), size: (i32, i32)) -> Result<Warp, String> {
        let say = |what: &'static str| move |e: windows::core::Error| format!("{what}: {e}");
        unsafe {
            let off = 1i32;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, (&raw const off).cast(), 4);
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA).map_err(say("layered window"))?;

            let (mut device, mut ctx) = (None, None);
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )
            .map_err(say("device"))?;
            let (device, ctx) = (none(device, "device")?, none(ctx, "context")?);
            let dxgi: IDXGIDevice = device.cast().map_err(say("dxgi"))?;
            // Before the drawing of busy programs: it is little and short.
            let _ = dxgi.SetGPUThreadPriority(7);
            let factory: IDXGIFactory2 = dxgi.GetAdapter().and_then(|a| a.GetParent()).map_err(say("factory"))?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0 as u32,
                Height: size.1 as u32,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
                ..Default::default()
            };
            let swap: IDXGISwapChain2 = factory
                .CreateSwapChainForComposition(&device, &desc, None)
                .and_then(|s| s.cast())
                .map_err(say("swap chain"))?;
            // One frame in flight: the picture must not trail the clock.
            swap.SetMaximumFrameLatency(1).map_err(say("frame latency"))?;
            let back: ID3D11Texture2D = swap.GetBuffer(0).map_err(say("back buffer"))?;
            let mut target = None;
            device.CreateRenderTargetView(&back, None, Some(&mut target)).map_err(say("target"))?;

            let comp: IDCompositionDevice = DCompositionCreateDevice(&dxgi).map_err(say("composition"))?;
            let root = comp.CreateTargetForHwnd(hwnd, true).map_err(say("composition target"))?;
            let visual = comp.CreateVisual().map_err(say("visual"))?;
            visual.SetContent(&swap).map_err(say("visual content"))?;
            root.SetRoot(&visual).map_err(say("visual root"))?;
            comp.Commit().map_err(say("composition commit"))?;

            let (vs, ps) = (compile(s!("vs"), s!("vs_5_0"))?, compile(s!("ps"), s!("ps_5_0"))?);
            let (mut vertex, mut pixel, mut constants, mut sampler, mut blend) = (None, None, None, None, None);
            device.CreateVertexShader(bytes(&vs), None, Some(&mut vertex)).map_err(say("vertex shader"))?;
            device.CreatePixelShader(bytes(&ps), None, Some(&mut pixel)).map_err(say("pixel shader"))?;
            let cb = D3D11_BUFFER_DESC {
                ByteWidth: size_of::<Constants>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            device.CreateBuffer(&cb, None, Some(&mut constants)).map_err(say("constants"))?;
            // Rows are squeezed many times across and never down: anisotropic
            // taps keep them sharp where plain mipmaps would blur both ways.
            let taps = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_ANISOTROPIC,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxAnisotropy: 16,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            device.CreateSamplerState(&taps, Some(&mut sampler)).map_err(say("sampler"))?;
            let mut over = D3D11_BLEND_DESC::default();
            over.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            device.CreateBlendState(&over, Some(&mut blend)).map_err(say("blend"))?;
            let mut raster = None;
            let clip = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                ScissorEnable: true.into(),
                ..Default::default()
            };
            device.CreateRasterizerState(&clip, Some(&mut raster)).map_err(say("raster"))?;

            // Nothing else uses this context: the pipeline is set up once.
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(vertex.as_ref(), None);
            ctx.PSSetShader(pixel.as_ref(), None);
            ctx.PSSetConstantBuffers(0, Some(std::slice::from_ref(&constants)));
            ctx.PSSetSamplers(0, Some(&[sampler]));
            ctx.OMSetBlendState(blend.as_ref(), None, u32::MAX);
            ctx.RSSetState(raster.as_ref());
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: size.0 as f32,
                Height: size.1 as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            let mut drawn = None;
            let event = D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 };
            device.CreateQuery(&event, Some(&mut drawn)).map_err(say("query"))?;
            let ready = swap.GetFrameLatencyWaitableObject();
            if ready.is_invalid() {
                return Err("frame latency: no object".into());
            }
            Ok(Warp {
                hwnd,
                origin,
                size,
                shown: false,
                device,
                ctx,
                swap,
                ready,
                drawn: none(drawn, "query")?,
                credit: false,
                target: none(target, "target")?,
                constants: none(constants, "constants")?,
                _comp: (comp, root, visual),
            })
        }
    }

    /// Uploads a window's premultiplied BGRA pixels.
    pub fn picture(&self, px: &[u8], w: i32, h: i32) -> Result<Picture, String> {
        if w <= 0 || h <= 0 || px.len() < w as usize * h as usize * 4 {
            return Err(format!("picture: {} bytes for {w}x{h}", px.len()));
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w as u32,
            Height: h as u32,
            MipLevels: 0,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
            ..Default::default()
        };
        let (mut texture, mut view) = (None, None);
        unsafe {
            self.device.CreateTexture2D(&desc, None, Some(&mut texture)).map_err(|e| format!("picture: {e}"))?;
            let texture = none(texture, "picture")?;
            self.ctx.UpdateSubresource(&texture, 0, None, px.as_ptr().cast(), w as u32 * 4, 0);
            self.device.CreateShaderResourceView(&texture, None, Some(&mut view)).map_err(|e| format!("picture: {e}"))?;
            let view = none(view, "picture")?;
            self.ctx.GenerateMips(&view);
            Ok(Picture { view, w, h })
        }
    }

    /// Draws and presents one frame; false when the device is gone. Waits
    /// for the swap chain first if the caller has not (`credit`).
    pub fn draw(&mut self, shots: &[Shot]) -> bool {
        /// Longer than a frame at 30 Hz. A hidden surface may never signal.
        const WAIT_MS: u32 = 40;
        unsafe {
            if !std::mem::take(&mut self.credit) {
                WaitForSingleObject(self.ready, WAIT_MS);
            }
            self.ctx.OMSetRenderTargets(Some(&[Some(self.target.clone())]), None);
            self.ctx.ClearRenderTargetView(&self.target, &[0.0; 4]);
            for shot in shots {
                let (p, f) = (&shot.path, &shot.frame);
                let Some(area) = self.area(p, f) else { continue };
                let c = Constants([
                    [p.win.x, p.win.y, p.win.w, p.win.h],
                    [f.k, f.top, f.neck, f.y1],
                    [
                        p.icon.x + p.icon.w / 2.0,
                        // Behind the Dock's glass down to the icon's foot: the
                        // gap under the bar must stay clear.
                        if p.dock_visible { p.icon.y + p.icon.h } else { p.screen_h },
                        genie::SHADOW_A * genie::shadow_fade(p, f) * shot.shadow,
                        genie::SHADOW_SIGMA * p.scale,
                    ],
                    [self.origin.0 as f32, self.origin.1 as f32, shot.opacity, genie::SHADOW_TOP],
                ]);
                self.ctx.UpdateSubresource(&self.constants, 0, None, (&raw const c).cast(), 0, 0);
                self.ctx.PSSetShaderResources(0, Some(&[Some(shot.picture.view.clone())]));
                self.ctx.RSSetScissorRects(Some(&[area]));
                self.ctx.Draw(3, 0);
            }
            self.ctx.End(&self.drawn);
            self.swap.Present(1, DXGI_PRESENT(0)).is_ok()
        }
    }

    /// Frames handed to the desktop and frames it has put on the display.
    pub fn progress(&self) -> Option<(u32, u32)> {
        let mut seen = DXGI_FRAME_STATISTICS::default();
        unsafe {
            self.swap.GetFrameStatistics(&mut seen).ok()?;
            Some((self.swap.GetLastPresentCount().ok()?, seen.PresentCount))
        }
    }

    /// Returns once the last frame is on screen: drawn, taken by the
    /// compositor and composed. The swap chain's own signal comes earlier, and
    /// a window uncovered then shows through a Genie still in the air.
    /// `longest`: a display that is asleep shows nothing at all. False where
    /// there is no compositor.
    pub fn land(&self, longest: Duration) -> bool {
        /// Without the desktop's own count.
        const UNKNOWN: Duration = Duration::from_millis(50);
        let since = Instant::now();
        self.settle();
        for _ in 0..2 {
            if unsafe { DwmFlush() }.is_err() {
                return false;
            }
        }
        while since.elapsed() < longest && self.progress().map_or(since.elapsed() < UNKNOWN, |(sent, seen)| seen < sent) {
            if unsafe { DwmFlush() }.is_err() {
                return false;
            }
        }
        true
    }

    /// Waits until the graphics card has drawn the last frame. The swap chain
    /// takes the next one before that, and on a slow card the picture on
    /// screen would trail far behind what is done to the window under it.
    pub fn settle(&self) {
        const LONGEST: Duration = Duration::from_millis(60);
        let since = Instant::now();
        let mut done = BOOL(0);
        while since.elapsed() < LONGEST {
            let r = unsafe { self.ctx.GetData(&self.drawn, Some((&raw mut done).cast()), size_of::<BOOL>() as u32, 0) };
            if r.is_err() || done.as_bool() {
                return;
            }
            std::thread::yield_now();
        }
    }

    /// What a frame can touch, in surface px.
    fn area(&self, p: &Path, f: &Frame) -> Option<RECT> {
        let reach = genie::SHADOW_REACH * p.scale;
        let cx = p.icon.x + p.icon.w / 2.0;
        let (l, r) = (p.win.x.min(cx - f.neck / 2.0) - reach, (p.win.x + p.win.w).max(cx + f.neck / 2.0) + reach);
        let (t, b) = (f.top - reach, f.top + p.win.h + reach);
        let (ox, oy) = (self.origin.0 as f32, self.origin.1 as f32);
        let area = RECT {
            left: ((l - ox).floor() as i32).max(0),
            top: ((t - oy).floor() as i32).max(0),
            right: ((r - ox).ceil() as i32).min(self.size.0),
            bottom: ((b - oy).ceil() as i32).min(self.size.1),
        };
        (area.left < area.right && area.top < area.bottom).then_some(area)
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    /// Shows the frame drawn last, right below the Dock.
    pub fn show(&mut self, below: HWND) -> bool {
        if !self.shown {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            self.shown = unsafe { SetWindowPos(self.hwnd, Some(below), 0, 0, 0, 0, flags) }.is_ok();
        }
        self.shown
    }

    /// Empties the surface, then hides it: shown again, it must not flash the
    /// last frame of the run before. In this order because the swap chain of
    /// a hidden window may not take a frame.
    pub fn hide(&mut self) {
        if self.shown {
            self.draw(&[]);
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.shown = false;
        }
    }
}

impl Drop for Warp {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.ready);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
