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
        self.read_pixels()
    }
    fn read_pixels(&mut self) -> bool {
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
            let mut changed = false;
            for y in 0..self.height as usize {
                let source = std::slice::from_raw_parts(
                    mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize),
                    (self.width * 4) as usize,
                );
                let destination =
                    &mut self.pixels[y * self.width as usize..(y + 1) * self.width as usize];
                // Windows is little-endian. BGRA bytes already match the layered
                // window's premultiplied u32 layout, so no per-pixel conversion.
                let old =
                    std::slice::from_raw_parts(destination.as_ptr().cast::<u8>(), source.len());
                if old != source {
                    std::ptr::copy_nonoverlapping(
                        source.as_ptr(),
                        destination.as_mut_ptr().cast::<u8>(),
                        source.len(),
                    );
                    changed = true;
                }
            }
            self.context.Unmap(&self.staging, 0);
            changed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gpu_magnifier_samples_a_known_gradient_at_twelve_percent_zoom() {
        let (width, height) = (320, 80);
        let mut glass = Glass::new(width, height).expect("D3D11 device");
        let mut background = vec![0u8; (width * height * 4) as usize];
        for y in 0..height {
            for x in 0..width {
                let offset = ((y * width + x) * 4) as usize;
                background[offset + 2] = (x * 255 / (width - 1)) as u8;
                background[offset + 3] = 255;
            }
        }
        glass
            .engine
            .set_test_backdrop_bgra(&glass.gpu, width, height, &background);
        assert!(glass.engine.render_to_rtv(
            &glass.gpu,
            &glass.view,
            (0, 0),
            width,
            height,
            96.,
            Rect {
                x: 0.,
                y: 0.,
                w: width as f32,
                h: height as f32
            },
            40.,
            LiquidGlassStyle {
                is_dark: false,
                bg_overlay_alpha: 0.,
                specular_strength: 0.,
                refraction_strength: 0.
            }
        ));
        assert!(glass.read_pixels());
        let actual = ((glass.pixels[(40 * width + 80) as usize] >> 16) & 255) as i32;
        // At the midline there is no bevel sampling or highlight. 1.12x maps
        // destination x=80.5 to source x=160+(80.5-160)/1.12, yielding ~71.
        assert!(
            (actual - 71).abs() <= 2,
            "magnified gradient red={actual}, expected ~71 (unmagnified ~64)"
        );
        assert_eq!(
            glass.pixels[0] >> 24,
            0,
            "capsule corner must remain transparent"
        );
    }
}
