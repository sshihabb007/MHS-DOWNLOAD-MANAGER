use std::collections::HashMap;
use std::mem::ManuallyDrop;

use mhs_core::error::{MhsError, MhsResult};
use windows::Win32::Foundation::{
    D2DERR_RECREATE_TARGET, E_FAIL, HMODULE, HWND, RPC_E_CHANGED_MODE, S_OK,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_OPTIONS,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Brush, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
    ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL,
    D3D_FEATURE_LEVEL_9_1, D3D_FEATURE_LEVEL_9_2, D3D_FEATURE_LEVEL_9_3, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_SWAP_EFFECT_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice,
    IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::core::{Error as WinError, HRESULT, Interface, Result as WinResult};

use crate::font_cache::FontCache;
use crate::theme_runtime::{ColorToken, ThemePaletteRuntime};

/// Default Direct2D DPI (`100%` scale = `96.0`).
pub const DEFAULT_DPI: f32 = 96.0;

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct RawVec2 {
    pub(crate) x: f32,
    pub(crate) y: f32,
}

#[inline]
pub(crate) fn to_d2d_vec2<V: Copy>(x: f32, y: f32) -> V {
    assert_eq!(std::mem::size_of::<RawVec2>(), std::mem::size_of::<V>());
    assert_eq!(std::mem::align_of::<RawVec2>(), std::mem::align_of::<V>());
    let raw = RawVec2 { x, y };
    // SAFETY: `windows_numerics::Vector2` is `#[repr(C)] { X: f32, Y: f32 }` with matching layout.
    unsafe { std::mem::transmute_copy(&raw) }
}

/// Converts a `D2D1_COLOR_F` into a packed `0xRRGGBBAA` key for [`BrushCache`].
#[inline]
pub fn color_to_rgba_u32(color: D2D1_COLOR_F) -> u32 {
    let r = (color.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (color.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (color.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    let a = (color.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    (r << 24) | (g << 16) | (b << 8) | a
}

/// Converts a packed `0xRRGGBBAA` integer back into `D2D1_COLOR_F`.
#[inline]
pub fn color_from_rgba_u32(rgba: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgba >> 24) & 0xFF) as f32 / 255.0,
        g: ((rgba >> 16) & 0xFF) as f32 / 255.0,
        b: ((rgba >> 8) & 0xFF) as f32 / 255.0,
        a: (rgba & 0xFF) as f32 / 255.0,
    }
}

/// Device-epoch-aware cache of Direct2D solid color brushes (`(device_epoch, rgba_u32)`).
///
/// Reusing cached brushes avoids per-frame COM allocations, and automatically purges stale
/// brushes tied to a lost device as soon as [`D2dDeviceManager::device_epoch`] advances.
#[derive(Default)]
pub struct BrushCache {
    current_epoch: u64,
    last_dc_raw: usize,
    brushes: HashMap<(u64, u32), ID2D1SolidColorBrush>,
    cache_hits: u64,
}

impl BrushCache {
    /// Creates an empty [`BrushCache`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the `device_epoch` currently associated with cached brushes.
    pub fn epoch(&self) -> u64 {
        self.current_epoch
    }

    /// Returns the number of cached brushes for the active epoch.
    pub fn len(&self) -> usize {
        self.brushes.len()
    }

    /// Returns `true` when no brushes are cached.
    pub fn is_empty(&self) -> bool {
        self.brushes.is_empty()
    }

    /// Returns the cumulative number of cache hits served without COM allocation.
    pub fn cache_hits(&self) -> u64 {
        self.cache_hits
    }

    /// Releases all cached brushes immediately.
    pub fn clear(&mut self) {
        self.brushes.clear();
        self.last_dc_raw = 0;
    }

    /// Returns a cached [`ID2D1SolidColorBrush`] for `color` on `manager`'s current device epoch.
    pub fn get_or_create(
        &mut self,
        manager: &D2dDeviceManager,
        color: D2D1_COLOR_F,
    ) -> MhsResult<&ID2D1SolidColorBrush> {
        let rgba = color_to_rgba_u32(color);
        self.get_or_create_inner(manager, rgba, color)
    }

    /// Returns a cached [`ID2D1SolidColorBrush`] for a [`ThemePaletteRuntime`] color token.
    pub fn get_or_create_token(
        &mut self,
        manager: &D2dDeviceManager,
        palette: &ThemePaletteRuntime,
        token: ColorToken,
    ) -> MhsResult<&ID2D1SolidColorBrush> {
        self.get_or_create_inner(manager, palette.rgba_u32(token), palette.color(token))
    }

    /// Returns a cached [`ID2D1SolidColorBrush`] for a packed `0xRRGGBBAA` color.
    pub fn get_or_create_rgba(
        &mut self,
        manager: &D2dDeviceManager,
        rgba_u32: u32,
    ) -> MhsResult<&ID2D1SolidColorBrush> {
        self.get_or_create_inner(manager, rgba_u32, color_from_rgba_u32(rgba_u32))
    }

    /// Returns a cached [`ID2D1SolidColorBrush`] directly against `dc` (used by retained [`DrawList`]
    /// submission), purging stale brushes automatically if the underlying device context changes.
    pub fn get_or_create_on_context(
        &mut self,
        dc: &ID2D1DeviceContext,
        color: D2D1_COLOR_F,
    ) -> MhsResult<&ID2D1SolidColorBrush> {
        let dc_raw = dc.as_raw() as usize;
        if self.last_dc_raw != 0 && self.last_dc_raw != dc_raw {
            self.brushes.clear();
            self.current_epoch = self.current_epoch.wrapping_add(1);
        }
        self.last_dc_raw = dc_raw;

        let rgba_u32 = color_to_rgba_u32(color);
        let key = (self.current_epoch, rgba_u32);
        if self.brushes.contains_key(&key) {
            self.cache_hits = self.cache_hits.saturating_add(1);
            return Ok(self.brushes.get(&key).expect("checked contains_key"));
        }

        let brush = unsafe { dc.CreateSolidColorBrush(&color, None) }
            .map_err(|e| MhsError::Internal(format!("CreateSolidColorBrush failed: {e}")))?;
        self.brushes.insert(key, brush);
        Ok(self.brushes.get(&key).expect("inserted brush"))
    }

    fn get_or_create_inner(
        &mut self,
        manager: &D2dDeviceManager,
        rgba_u32: u32,
        color: D2D1_COLOR_F,
    ) -> MhsResult<&ID2D1SolidColorBrush> {
        let epoch = manager.device_epoch();
        if self.current_epoch != epoch {
            // Drop COM brushes created against the previous device immediately on recovery.
            self.brushes.clear();
            self.current_epoch = epoch;
        }
        self.last_dc_raw = manager.device_context().as_raw() as usize;

        let key = (epoch, rgba_u32);
        if self.brushes.contains_key(&key) {
            self.cache_hits = self.cache_hits.saturating_add(1);
            return Ok(self.brushes.get(&key).expect("checked contains_key"));
        }

        let brush = unsafe { manager.device_context().CreateSolidColorBrush(&color, None) }
            .map_err(|e| MhsError::Internal(format!("CreateSolidColorBrush failed: {e}")))?;
        self.brushes.insert(key, brush);
        Ok(self.brushes.get(&key).expect("inserted brush"))
    }
}

/// Per-`HWND` DXGI swap chain and Direct2D target bitmap bound to a [`D2dDeviceManager`].
pub struct HwndRenderTarget {
    swap_chain: IDXGISwapChain1,
    device_context: ID2D1DeviceContext,
    target_bitmap: Option<ID2D1Bitmap1>,
    width: u32,
    height: u32,
    dpi: f32,
    device_epoch: u64,
}

impl HwndRenderTarget {
    /// Returns the swap chain width in physical pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Returns the swap chain height in physical pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Returns the active target DPI.
    pub fn dpi(&self) -> f32 {
        self.dpi
    }

    /// Returns the [`D2dDeviceManager::device_epoch`] this target was created on.
    pub fn device_epoch(&self) -> u64 {
        self.device_epoch
    }

    /// Returns `true` when this swap chain still belongs to `manager`'s current device epoch.
    pub fn is_current(&self, manager: &D2dDeviceManager) -> bool {
        self.device_epoch == manager.device_epoch()
    }

    /// Binds this target bitmap to the `ID2D1DeviceContext` and begins a Direct2D draw pass.
    pub fn begin_draw(&self) {
        unsafe {
            if let Some(ref bmp) = self.target_bitmap {
                self.device_context.SetTarget(bmp);
            }
            self.device_context.SetDpi(self.dpi, self.dpi);
            self.device_context
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
            self.device_context.BeginDraw();
        }
    }

    /// Clears the target with `color` inside an active `begin_draw` / `end_draw_and_present` pair.
    pub fn clear(&self, color: D2D1_COLOR_F) {
        unsafe {
            self.device_context.Clear(Some(&color));
        }
    }

    /// Ends the Direct2D draw pass and presents the DXGI swap chain, returning the raw `HRESULT`
    /// for [`D2dDeviceManager::handle_present_result`].
    pub fn end_draw_and_present(&self, sync_interval: u32) -> MhsResult<HRESULT> {
        let end_res = unsafe { self.device_context.EndDraw(None, None) };
        if let Err(err) = end_res {
            let hr = err.code();
            if hr == D2DERR_RECREATE_TARGET
                || hr == DXGI_ERROR_DEVICE_REMOVED
                || hr == DXGI_ERROR_DEVICE_RESET
            {
                return Ok(hr);
            }
            return Err(MhsError::Internal(format!(
                "ID2D1DeviceContext::EndDraw failed: {err}"
            )));
        }

        let hr = unsafe { self.swap_chain.Present(sync_interval, DXGI_PRESENT(0)) };
        Ok(hr)
    }

    /// Resizes the DXGI swap chain safely by detaching and dropping the target bitmap prior to
    /// calling `ResizeBuffers`, then rebinding a fresh bitmap at `(width, height, dpi)`.
    pub fn resize(&mut self, width: u32, height: u32, dpi: f32) -> MhsResult<()> {
        let clamped_w = width.max(1);
        let clamped_h = height.max(1);
        let safe_dpi = sanitize_dpi(dpi);

        unsafe {
            self.device_context.SetTarget(None);
        }
        self.target_bitmap = None;

        unsafe {
            self.swap_chain.ResizeBuffers(
                0,
                clamped_w,
                clamped_h,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            )
        }
        .map_err(|e| MhsError::Internal(format!("IDXGISwapChain1::ResizeBuffers failed: {e}")))?;

        let bitmap = create_target_bitmap(&self.swap_chain, &self.device_context, safe_dpi)?;
        unsafe {
            self.device_context.SetTarget(&bitmap);
            self.device_context.SetDpi(safe_dpi, safe_dpi);
        }

        self.target_bitmap = Some(bitmap);
        self.width = clamped_w;
        self.height = clamped_h;
        self.dpi = safe_dpi;
        Ok(())
    }
}

impl Drop for HwndRenderTarget {
    fn drop(&mut self) {
        // Release the backbuffer target binding before dropping the swap chain.
        unsafe {
            self.device_context.SetTarget(None);
        }
        self.target_bitmap = None;
    }
}

struct ComApartmentGuard {
    should_uninit: bool,
}

impl ComApartmentGuard {
    fn initialize() -> MhsResult<Self> {
        // SAFETY: Initializes an STA apartment on the calling thread; `RPC_E_CHANGED_MODE`
        // indicates COM was already initialized in another mode (e.g., MTA) on this thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(MhsError::Internal(format!(
                "CoInitializeEx failed with HRESULT 0x{:08X}",
                hr.0 as u32
            )))
        }
    }
}

impl Drop for ComApartmentGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Paired 1:1 with successful `CoInitializeEx` after COM interface fields drop.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// Owner of Direct2D 1.1 (`ID2D1Factory1`, `ID2D1Device`, `ID2D1DeviceContext`), Direct3D 11
/// (`ID3D11Device` with automatic `D3D_DRIVER_TYPE_WARP` fallback), and DirectWrite (`IDWriteFactory`).
pub struct D2dDeviceManager {
    prefer_warp: bool,
    is_warp: bool,
    device_epoch: u64,
    d2d_factory: ID2D1Factory1,
    dwrite_factory: IDWriteFactory,
    d3d_device: ID3D11Device,
    d2d_device: ID2D1Device,
    device_context: ID2D1DeviceContext,
    // Must stay last so every COM interface field above drops strictly before `CoUninitialize`.
    _com_guard: ComApartmentGuard,
}

impl D2dDeviceManager {
    /// Initializes Direct2D 1.1, DirectWrite, and D3D11 (`HARDWARE` with automatic `WARP`
    /// fallback, or direct `WARP` when `prefer_warp` is `true`).
    pub fn new(prefer_warp: bool) -> MhsResult<Self> {
        let com_guard = ComApartmentGuard::initialize()?;

        let factory_opts = D2D1_FACTORY_OPTIONS::default();
        let d2d_factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&factory_opts)) }
                .map_err(|e| MhsError::Internal(format!("D2D1CreateFactory failed: {e}")))?;

        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
                .map_err(|e| MhsError::Internal(format!("DWriteCreateFactory failed: {e}")))?;

        let (d3d_device, d2d_device, device_context, is_warp) =
            build_device_stack(&d2d_factory, &dwrite_factory, prefer_warp)?;

        Ok(Self {
            prefer_warp,
            is_warp,
            device_epoch: 1,
            d2d_factory,
            dwrite_factory,
            d3d_device,
            d2d_device,
            device_context,
            _com_guard: com_guard,
        })
    }

    /// Returns `true` when the active D3D11 device is backed by the software `WARP` rasterizer.
    pub fn is_warp(&self) -> bool {
        self.is_warp
    }

    /// Returns the monotonic device epoch, incremented whenever device loss recovery rebuilds the stack.
    pub fn device_epoch(&self) -> u64 {
        self.device_epoch
    }

    /// Returns the shared `ID2D1Factory1`.
    pub fn d2d_factory(&self) -> &ID2D1Factory1 {
        &self.d2d_factory
    }

    /// Returns the shared `IDWriteFactory`.
    pub fn dwrite_factory(&self) -> &IDWriteFactory {
        &self.dwrite_factory
    }

    /// Returns the active `ID3D11Device`.
    pub fn d3d_device(&self) -> &ID3D11Device {
        &self.d3d_device
    }

    /// Returns the active `ID2D1Device`.
    pub fn d2d_device(&self) -> &ID2D1Device {
        &self.d2d_device
    }

    /// Returns the active `ID2D1DeviceContext`.
    pub fn device_context(&self) -> &ID2D1DeviceContext {
        &self.device_context
    }

    /// Creates a DXGI swap chain (`DXGI_FORMAT_B8G8R8A8_UNORM`) bound to `hwnd`.
    pub fn create_hwnd_target(
        &self,
        hwnd: HWND,
        width: u32,
        height: u32,
        dpi: f32,
    ) -> MhsResult<HwndRenderTarget> {
        if hwnd.is_invalid() {
            return Err(MhsError::Internal(
                "create_hwnd_target received invalid HWND".into(),
            ));
        }

        let clamped_w = width.max(1);
        let clamped_h = height.max(1);
        let safe_dpi = sanitize_dpi(dpi);

        let dxgi_device: IDXGIDevice = self
            .d3d_device
            .cast()
            .map_err(|e| MhsError::Internal(format!("cast ID3D11Device -> IDXGIDevice: {e}")))?;
        let adapter: IDXGIAdapter = unsafe { dxgi_device.GetAdapter() }
            .map_err(|e| MhsError::Internal(format!("IDXGIDevice::GetAdapter failed: {e}")))?;
        let dxgi_factory: IDXGIFactory2 = unsafe { adapter.GetParent() }
            .map_err(|e| MhsError::Internal(format!("IDXGIAdapter::GetParent failed: {e}")))?;

        let mut desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: clamped_w,
            Height: clamped_h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: 0,
        };

        let swap_chain = match unsafe {
            dxgi_factory.CreateSwapChainForHwnd(&self.d3d_device, hwnd, &desc, None, None)
        } {
            Ok(sc) => sc,
            Err(_) => {
                desc.SwapEffect = DXGI_SWAP_EFFECT_SEQUENTIAL;
                unsafe {
                    dxgi_factory.CreateSwapChainForHwnd(&self.d3d_device, hwnd, &desc, None, None)
                }
                .map_err(|e| MhsError::Internal(format!("CreateSwapChainForHwnd failed: {e}")))?
            }
        };

        let target_bitmap = create_target_bitmap(&swap_chain, &self.device_context, safe_dpi)?;
        unsafe {
            self.device_context.SetTarget(&target_bitmap);
            self.device_context.SetDpi(safe_dpi, safe_dpi);
            self.device_context
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
        }

        Ok(HwndRenderTarget {
            swap_chain,
            device_context: self.device_context.clone(),
            target_bitmap: Some(target_bitmap),
            width: clamped_w,
            height: clamped_h,
            dpi: safe_dpi,
            device_epoch: self.device_epoch,
        })
    }

    /// Evaluates a `Present()`/`EndDraw()` `HRESULT`:
    /// - Rebuilds the device stack (falling back to `WARP` if hardware fails), bumps `device_epoch`,
    ///   and returns `Ok(true)` on `DXGI_ERROR_DEVICE_REMOVED`, `DXGI_ERROR_DEVICE_RESET`, or
    ///   `D2DERR_RECREATE_TARGET`.
    /// - Returns `Ok(false)` on `S_OK` (or other success status codes like `DXGI_STATUS_OCCLUDED`).
    /// - Returns `Err(...)` on other failure `HRESULT`s.
    pub fn handle_present_result(&mut self, hr: HRESULT) -> MhsResult<bool> {
        if hr == S_OK || hr.is_ok() {
            return Ok(false);
        }
        if hr == DXGI_ERROR_DEVICE_REMOVED
            || hr == DXGI_ERROR_DEVICE_RESET
            || hr == D2DERR_RECREATE_TARGET
        {
            self.recover_from_device_lost()?;
            return Ok(true);
        }
        Err(MhsError::Internal(format!(
            "DXGI/Direct2D present failed with HRESULT 0x{:08X}",
            hr.0 as u32
        )))
    }

    /// Rebuilds the D3D11/D2D1 device stack (with automatic `WARP` fallback) and increments `device_epoch`.
    pub fn recover_from_device_lost(&mut self) -> MhsResult<()> {
        let hw_faulted = unsafe { self.d3d_device.GetDeviceRemovedReason() }.is_err();
        unsafe {
            self.device_context.SetTarget(None);
        }
        let (d3d_device, d2d_device, device_context, is_warp) = build_device_stack(
            &self.d2d_factory,
            &self.dwrite_factory,
            self.prefer_warp || hw_faulted,
        )?;
        self.d3d_device = d3d_device;
        self.d2d_device = d2d_device;
        self.device_context = device_context;
        self.is_warp = is_warp;
        self.device_epoch = self.device_epoch.saturating_add(1);
        Ok(())
    }

    /// Deterministically exercises the real `handle_present_result(DXGI_ERROR_DEVICE_REMOVED)`
    /// recovery path for tests and diagnostics.
    pub fn simulate_device_lost_and_recover(&mut self) -> MhsResult<()> {
        let recovered = self.handle_present_result(DXGI_ERROR_DEVICE_REMOVED)?;
        if !recovered {
            return Err(MhsError::Internal(
                "simulated device-lost did not trigger recovery".into(),
            ));
        }
        Ok(())
    }

    /// Draws an `IDWriteTextLayout` at DIP coordinates `(x, y)` onto `device_context`.
    pub fn draw_text_layout(
        &self,
        x: f32,
        y: f32,
        layout: &IDWriteTextLayout,
        brush: &ID2D1SolidColorBrush,
    ) {
        let base_brush: &ID2D1Brush = brush.into();
        unsafe {
            self.device_context.DrawTextLayout(
                to_d2d_vec2(x, y),
                layout,
                base_brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
    }

    /// Draws a straight line between DIP coordinates `(x0, y0)` and `(x1, y1)`.
    pub fn draw_line(
        &self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        brush: &ID2D1SolidColorBrush,
        stroke_width: f32,
    ) {
        let base_brush: &ID2D1Brush = brush.into();
        unsafe {
            self.device_context.DrawLine(
                to_d2d_vec2(x0, y0),
                to_d2d_vec2(x1, y1),
                base_brush,
                stroke_width,
                None,
            );
        }
    }

    /// Draws a rectangle outline in DIP coordinates.
    pub fn draw_rect(&self, rect: D2D_RECT_F, brush: &ID2D1SolidColorBrush, stroke_width: f32) {
        let base_brush: &ID2D1Brush = brush.into();
        unsafe {
            self.device_context
                .DrawRectangle(&rect, base_brush, stroke_width, None);
        }
    }

    /// Fills a solid rectangle in DIP coordinates.
    pub fn fill_rect(&self, rect: D2D_RECT_F, brush: &ID2D1SolidColorBrush) {
        let base_brush: &ID2D1Brush = brush.into();
        unsafe {
            self.device_context.FillRectangle(&rect, base_brush);
        }
    }

    /// Fills a rounded rectangle in DIP coordinates.
    pub fn fill_rounded_rect(&self, rect: D2D1_ROUNDED_RECT, brush: &ID2D1SolidColorBrush) {
        let base_brush: &ID2D1Brush = brush.into();
        unsafe {
            self.device_context.FillRoundedRectangle(&rect, base_brush);
        }
    }
}

pub(crate) fn sanitize_dpi(dpi: f32) -> f32 {
    if dpi.is_finite() && (48.0..=480.0).contains(&dpi) {
        dpi
    } else {
        DEFAULT_DPI
    }
}

fn create_target_bitmap(
    swap_chain: &IDXGISwapChain1,
    device_context: &ID2D1DeviceContext,
    dpi: f32,
) -> MhsResult<ID2D1Bitmap1> {
    let surface: IDXGISurface = unsafe { swap_chain.GetBuffer(0) }
        .map_err(|e| MhsError::Internal(format!("IDXGISwapChain1::GetBuffer failed: {e}")))?;

    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_IGNORE,
        },
        dpiX: dpi,
        dpiY: dpi,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        colorContext: ManuallyDrop::new(None),
    };

    unsafe { device_context.CreateBitmapFromDxgiSurface(&surface, Some(&props)) }
        .map_err(|e| MhsError::Internal(format!("CreateBitmapFromDxgiSurface failed: {e}")))
}

fn build_device_stack(
    d2d_factory: &ID2D1Factory1,
    dwrite_factory: &IDWriteFactory,
    prefer_warp: bool,
) -> MhsResult<(ID3D11Device, ID2D1Device, ID2D1DeviceContext, bool)> {
    let (d3d_device, is_warp) = if prefer_warp {
        let dev = create_d3d11_device(D3D_DRIVER_TYPE_WARP)
            .map_err(|e| MhsError::Internal(format!("WARP D3D11CreateDevice failed: {e}")))?;
        (dev, true)
    } else if let Ok(hw) = create_d3d11_device(D3D_DRIVER_TYPE_HARDWARE) {
        (hw, false)
    } else {
        let warp = create_d3d11_device(D3D_DRIVER_TYPE_WARP).map_err(|e| {
            MhsError::Internal(format!("Hardware & WARP D3D11CreateDevice failed: {e}"))
        })?;
        (warp, true)
    };

    let dxgi_device: IDXGIDevice = d3d_device
        .cast()
        .map_err(|e| MhsError::Internal(format!("cast ID3D11Device -> IDXGIDevice: {e}")))?;
    let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device) }
        .map_err(|e| MhsError::Internal(format!("ID2D1Factory1::CreateDevice failed: {e}")))?;
    let device_context =
        unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }.map_err(
            |e| MhsError::Internal(format!("ID2D1Device::CreateDeviceContext failed: {e}")),
        )?;

    unsafe {
        device_context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
    }
    if let Ok(params) = FontCache::new(dwrite_factory.clone()).create_cleartype_rendering_params() {
        unsafe {
            device_context.SetTextRenderingParams(&params);
        }
    }

    Ok((d3d_device, d2d_device, device_context, is_warp))
}

fn create_d3d11_device(driver: D3D_DRIVER_TYPE) -> WinResult<ID3D11Device> {
    const LEVELS: [D3D_FEATURE_LEVEL; 7] = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
        D3D_FEATURE_LEVEL_9_3,
        D3D_FEATURE_LEVEL_9_2,
        D3D_FEATURE_LEVEL_9_1,
    ];
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;

    let mut device = None;
    let first = unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            flags,
            Some(&LEVELS),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
    };
    if let Err(err) = first {
        let mut fallback = None;
        unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                flags,
                Some(&LEVELS[1..]),
                D3D11_SDK_VERSION,
                Some(&mut fallback),
                None,
                None,
            )
        }
        .map_err(|_| err)?;
        return fallback.ok_or_else(|| WinError::from(E_FAIL));
    }
    device.ok_or_else(|| WinError::from(E_FAIL))
}
