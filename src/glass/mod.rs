mod upstream;
use upstream::{BackdropUpdate, LiquidGlassEngine, LiquidGlassStyle};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Result;
pub struct GpuContext {
    pub d3d_device: ID3D11Device,
}
#[derive(Clone, Copy)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub struct Glass {
    gpu: GpuContext,
    engine: LiquidGlassEngine,
    target: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
    staging: ID3D11Texture2D,
    context: ID3D11DeviceContext,
    pub pixels: Vec<u32>,
    width: u32,
    height: u32,
    dark: bool,
    first: bool,
}
pub fn dark_theme() -> bool {
    use windows_sys::Win32::System::Registry::*;
    let mut value = 0u32;
    let mut size = 4;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows_sys::w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            windows_sys::w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut value).cast(),
            &mut size,
        );
    }
    value == 0
}
impl Glass {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        unsafe {
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.unwrap();
            let context = context.unwrap();
            let descriptor = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            };
            let mut target = None;
            device.CreateTexture2D(&descriptor, None, Some(&mut target))?;
            let target = target.unwrap();
            let mut view = None;
            device.CreateRenderTargetView(&target, None, Some(&mut view))?;
            let descriptor = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..descriptor
            };
            let mut staging = None;
            device.CreateTexture2D(&descriptor, None, Some(&mut staging))?;
            Ok(Self {
                gpu: GpuContext { d3d_device: device },
                engine: LiquidGlassEngine::new(),
                target,
                view: view.unwrap(),
                staging: staging.unwrap(),
                context,
                pixels: vec![0; (width * height) as usize],
                width,
                height,
                dark: dark_theme(),
                first: true,
            })
        }
    }
    pub fn matches(&self, w: u32, h: u32) -> bool {
        self.width == w && self.height == h
    }
    pub fn update(&mut self, hwnd: windows_sys::Win32::Foundation::HWND, scale: f32) -> bool {
        let dark = dark_theme();
        let changed = dark != self.dark;
        self.dark = dark;
        let rect = Rect {
            x: 0.,
            y: 0.,
            w: self.width as f32 / scale,
            h: self.height as f32 / scale,
        };
        let update = self
            .engine
            .poll_desktop_backdrop(&self.gpu, HWND(hwnd), scale * 96., rect);
        if !self.first && !changed && update != BackdropUpdate::Updated {
            return false;
        }
        self.first = false;
        let mut position = windows::Win32::Foundation::RECT::default();
        unsafe {
            let _ =
                windows::Win32::UI::WindowsAndMessaging::GetWindowRect(HWND(hwnd), &mut position);
        }
        let style = LiquidGlassStyle {
            is_dark: dark,
            bg_overlay_alpha: 0.03,
            specular_strength: 0.30,
            refraction_strength: 1.0,
        };
        if !self.engine.render_to_rtv(
            &self.gpu,
            &self.view,
            (position.left, position.top),
            self.width,
            self.height,
            scale * 96.,
            rect,
            rect.h / 2.,
            style,
        ) {
            return false;
        }
        unsafe {
            self.context.CopyResource(&self.staging, &self.target);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if self
                .context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .is_err()
            {
                return false;
            }
            for y in 0..self.height as usize {
                let source = std::slice::from_raw_parts(
                    mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize),
                    (self.width * 4) as usize,
                );
                for (x, pixel) in source.chunks_exact(4).enumerate() {
                    self.pixels[y * self.width as usize + x] =
                        u32::from_le_bytes(pixel.try_into().unwrap());
                }
            }
            self.context.Unmap(&self.staging, 0);
        }
        true
    }
}
