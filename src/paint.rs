use crate::shell::wide;
use std::ffi::c_void;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::w;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Material {
    Transparent,
    Solid,
    Acrylic,
    LiquidGlass,
}

impl Material {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "transparent" => Some(Self::Transparent),
            "solid" => Some(Self::Solid),
            "acrylic" => Some(Self::Acrylic),
            "liquid" | "liquid-glass" => Some(Self::LiquidGlass),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub enum Glyph {
    Start,
    Search,
    More,
    Network(crate::shell::NetworkKind),
    Volume,
}

pub struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    pixels: *mut u32,
    width: i32,
    height: i32,
}

impl Dib {
    fn new(width: i32, height: i32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels: *mut c_void = null_mut();
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        if dc.is_null() {
            return None;
        }
        let bitmap =
            unsafe { CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0) };
        if bitmap.is_null() {
            unsafe { DeleteDC(dc) };
            return None;
        }
        let previous = unsafe { SelectObject(dc, bitmap) };
        Some(Self {
            dc,
            bitmap,
            previous,
            pixels: pixels.cast(),
            width,
            height,
        })
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.pixels, (self.width * self.height) as usize) }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

pub struct Icon {
    size: i32,
    pixels: Vec<u32>,
}

impl Icon {
    pub fn from_window(hwnd: HWND, size: i32) -> Option<Self> {
        let mut icon = 0;
        for slot in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
            unsafe {
                SendMessageTimeoutW(
                    hwnd,
                    WM_GETICON,
                    slot as usize,
                    0,
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    35,
                    &mut icon,
                )
            };
            if icon != 0 {
                break;
            }
        }
        for slot in [GCLP_HICON, GCLP_HICONSM] {
            if icon == 0 {
                icon = unsafe { GetClassLongPtrW(hwnd, slot) } as usize;
            }
        }
        let native = if icon == 0 {
            unsafe { LoadIconW(null_mut(), IDI_APPLICATION) }
        } else {
            icon as HICON
        };
        Self::from_native(native, size)
    }

    pub fn from_file(path: &std::path::Path, size: i32) -> Option<Self> {
        use windows_sys::Win32::UI::Shell::*;
        let name = wide(&path.to_string_lossy());
        let mut info = SHFILEINFOW::default();
        let mut pidl = std::ptr::null_mut();
        if unsafe {
            SHParseDisplayName(
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut pidl,
                0,
                std::ptr::null_mut(),
            )
        } < 0
        {
            return None;
        }
        let result = unsafe {
            SHGetFileInfoW(
                pidl.cast(),
                0,
                &mut info,
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_PIDL | SHGFI_ICON | SHGFI_LARGEICON,
            )
        };
        unsafe {
            windows::Win32::System::Com::CoTaskMemFree(Some(pidl.cast()));
        }
        if result == 0 {
            return None;
        }
        let image = Self::from_native(info.hIcon, size);
        unsafe {
            DestroyIcon(info.hIcon);
        }
        image
    }
    pub fn symbol(symbol: &str, size: i32) -> Option<Self> {
        Self::font_icon(symbol, size, w!("Segoe Fluent Icons"))
    }
    pub fn label(symbol: &str, size: i32) -> Option<Self> {
        Self::font_icon(symbol, size, w!("Segoe UI Variable Text"))
    }
    fn font_icon(symbol: &str, size: i32, face: *const u16) -> Option<Self> {
        let source_size = size * 4;
        let mut dib = Dib::new(source_size, source_size)?;
        dib.pixels().fill(0);
        let font = unsafe {
            CreateFontW(
                -source_size,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                OUT_DEFAULT_PRECIS.into(),
                CLIP_DEFAULT_PRECIS.into(),
                ANTIALIASED_QUALITY.into(),
                DEFAULT_PITCH.into(),
                face,
            )
        };
        if font.is_null() {
            return None;
        }
        let text = wide(symbol);
        unsafe {
            let previous = SelectObject(dib.dc, font);
            SetBkMode(dib.dc, TRANSPARENT as i32);
            SetTextColor(dib.dc, 0xffffff);
            TextOutW(dib.dc, 0, 0, text.as_ptr(), (text.len() - 1) as i32);
            SelectObject(dib.dc, previous);
            DeleteObject(font);
            GdiFlush();
        }
        let pixels = dib
            .pixels()
            .iter()
            .map(|p| {
                let alpha = p & 255;
                premultiply(0xffffff, alpha)
            })
            .collect();
        Some(Self::normalized(pixels, source_size, size))
    }

    fn normalized(pixels: Vec<u32>, source: i32, target: i32) -> Self {
        let mut bounds = [source, source, 0, 0];
        for y in 0..source {
            for x in 0..source {
                if pixels[(y * source + x) as usize] >> 24 > 8 {
                    bounds[0] = bounds[0].min(x);
                    bounds[1] = bounds[1].min(y);
                    bounds[2] = bounds[2].max(x + 1);
                    bounds[3] = bounds[3].max(y + 1);
                }
            }
        }
        let mut output = vec![0; (target * target) as usize];
        let width = bounds[2] - bounds[0];
        let height = bounds[3] - bounds[1];
        if width <= 0 || height <= 0 {
            return Self {
                pixels: output,
                size: target,
            };
        }
        let ratio = width.max(height) as f32 / target as f32;
        let offset_x = (target as f32 - width as f32 / ratio) / 2.0;
        let offset_y = (target as f32 - height as f32 / ratio) / 2.0;
        for y in 0..target {
            for x in 0..target {
                let mut channels = [0u32; 4];
                // Area supersampling preserves premultiplied alpha at the image edges.
                for dy in 0..4 {
                    for dx in 0..4 {
                        let sx = (x as f32 + (dx as f32 + 0.5) / 4.0 - offset_x) * ratio;
                        let sy = (y as f32 + (dy as f32 + 0.5) / 4.0 - offset_y) * ratio;
                        if sx >= 0.0 && sy >= 0.0 && sx < width as f32 && sy < height as f32 {
                            let pixel =
                                pixels[((bounds[1] + sy as i32) * source + bounds[0] + sx as i32)
                                    as usize];
                            for (i, c) in channels.iter_mut().enumerate() {
                                *c += (pixel >> (i * 8)) & 255;
                            }
                        }
                    }
                }
                output[(y * target + x) as usize] = channels
                    .iter()
                    .enumerate()
                    .fold(0, |v, (i, c)| v | ((c + 8) / 16) << (i * 8));
            }
        }
        Self {
            pixels: output,
            size: target,
        }
    }

    fn from_native(native: HICON, size: i32) -> Option<Self> {
        if native.is_null() {
            return None;
        }
        let output_size = size;
        let size = size * 4;
        let mut dib = Dib::new(size, size)?;
        let paint_icon = |dib: &mut Dib, background| {
            dib.pixels().fill(background);
            unsafe {
                DrawIconEx(dib.dc, 0, 0, native, size, size, 0, null_mut(), DI_NORMAL);
                GdiFlush();
            }
        };
        paint_icon(&mut dib, 0);
        let mut pixels = dib.pixels().to_vec();
        paint_icon(&mut dib, 0xffffff);
        for (black, white) in pixels.iter_mut().zip(dib.pixels()) {
            // Drawing against two backgrounds also recovers coverage for classic mask icons.
            let residual = [0, 8, 16]
                .into_iter()
                .map(|shift| ((*white >> shift) & 255).saturating_sub((*black >> shift) & 255))
                .max()
                .unwrap_or(255);
            let alpha = 255 - residual;
            *black = (*black & 0xffffff) | (alpha << 24);
        }
        Some(Self::normalized(pixels, size, output_size))
    }
}

fn over(dst: &mut u32, src: u32) {
    let rest = 255 - (src >> 24);
    let mut output = 0;
    for shift in [0, 8, 16, 24] {
        let channel = ((src >> shift) & 255) + (((*dst >> shift) & 255) * rest + 127) / 255;
        output |= channel.min(255) << shift;
    }
    *dst = output;
}

fn premultiply(rgb: u32, alpha: u32) -> u32 {
    let mut color = alpha << 24;
    for shift in [0, 8, 16] {
        color |= ((((rgb >> shift) & 255) * alpha + 127) / 255) << shift;
    }
    color
}

pub struct Canvas {
    frame: Dib,
    text_mask: Dib,
    foreground: Vec<u32>,
    scale: f32,
}

impl Canvas {
    pub fn new(width: i32, height: i32, scale: f32) -> Option<Self> {
        Some(Self {
            frame: Dib::new(width, height)?,
            text_mask: Dib::new(width * 3, height * 3)?,
            foreground: vec![0; (width * height) as usize],
            scale,
        })
    }

    pub fn matches(&self, width: i32, height: i32, scale: f32) -> bool {
        self.frame.width == width && self.frame.height == height && self.scale == scale
    }

    pub fn clear(&mut self) {
        self.frame.pixels().fill(0);
        self.text_mask.pixels().fill(0);
    }

    pub fn rect(&mut self, bounds: [f32; 4], radius: f32, rgb: u32, alpha: u32) {
        let [x, y, w, h] = bounds.map(|value| value * self.scale);
        let radius = radius * self.scale;
        self.shape([x, y, x + w, y + h], rgb, alpha, |px, py| {
            let dx = (px - x - w / 2.0).abs() - w / 2.0 + radius;
            let dy = (py - y - h / 2.0).abs() - h / 2.0 + radius;
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
        });
    }

    fn shape(
        &mut self,
        [l, t, r, b]: [f32; 4],
        rgb: u32,
        alpha: u32,
        distance: impl Fn(f32, f32) -> f32,
    ) {
        let width = self.frame.width;
        let height = self.frame.height;
        let pixels = self.frame.pixels();
        let base = premultiply(rgb, alpha);
        for y in ((t - 1.0) as i32).max(0)..((b + 2.0) as i32).min(height) {
            for x in ((l - 1.0) as i32).max(0)..((r + 2.0) as i32).min(width) {
                let coverage = (0.5 - distance(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    let src = if coverage == 1.0 {
                        base
                    } else {
                        premultiply(rgb, (alpha as f32 * coverage).round() as u32)
                    };
                    over(&mut pixels[(y * width + x) as usize], src);
                }
            }
        }
    }

    pub fn capsule(&mut self, width: f32, height: f32, material: Material) {
        let radius = height / 2.0;
        match material {
            Material::Solid => {
                self.rect(
                    [0.5, 0.5, width - 1.0, height - 1.0],
                    radius - 0.5,
                    0x555555,
                    255,
                );
                self.rect(
                    [1.5, 1.5, width - 3.0, height - 3.0],
                    radius - 1.5,
                    0x202020,
                    255,
                );
            }
            Material::LiquidGlass => {}
            Material::Acrylic => {
                self.rect(
                    [0.5, 0.5, width - 1.0, height - 1.0],
                    radius - 0.5,
                    0x232323,
                    89,
                );
                self.frame_outline(width, height, 0xd8e4ff, 62);
            }
            Material::Transparent => {
                self.rect(
                    [0.5, 0.5, width - 1.0, height - 1.0],
                    radius - 0.5,
                    0x151b24,
                    1,
                );
                self.frame_outline(width, height, 0xd8e4ff, 105);
            }
        }
    }

    fn frame_outline(&mut self, width: f32, height: f32, rgb: u32, alpha: u32) {
        let [x, y, w, h] = [0.75, 0.75, width - 1.5, height - 1.5].map(|v| v * self.scale);
        let radius = h / 2.0;
        let stroke = self.scale * 0.45;
        self.shape([x, y, x + w, y + h], rgb, alpha, |px, py| {
            let dx = (px - x - w / 2.0).abs() - w / 2.0 + radius;
            let dy = py - y - radius;
            (dx.max(0.0).hypot(dy) - radius).abs() - stroke
        });
    }

    pub fn icon(&mut self, cx: f32, cy: f32, icon: &Icon) {
        let x = (cx * self.scale).round() as i32 - icon.size / 2;
        let y = (cy * self.scale).round() as i32 - icon.size / 2;
        let width = self.frame.width;
        if x < 0 || y < 0 || x + icon.size > width || y + icon.size > self.frame.height {
            return;
        }
        let pixels = self.frame.pixels();
        for sy in 0..icon.size {
            for sx in 0..icon.size {
                over(
                    &mut pixels[((y + sy) * width + x + sx) as usize],
                    icon.pixels[(sy * icon.size + sx) as usize],
                );
            }
        }
    }

    pub fn glyph(&mut self, cx: f32, cy: f32, glyph: Glyph) {
        // The Start button uses the standard Windows four-pane mark.
        if matches!(glyph, Glyph::Start) {
            for dy in [-10.0, 1.0] {
                for dx in [-10.0, 1.0] {
                    self.rect([cx + dx, cy + dy, 9.0, 9.0], 0.0, 0x60b4ff, 255);
                }
            }
            return;
        }
        // Fluent system symbols share a normalized 24 DIP optical box.
        let symbol = match glyph {
            Glyph::Start => "\u{e8a5}",
            Glyph::Search => "\u{e721}",
            Glyph::More => "\u{e712}",
            Glyph::Network(kind) => match kind {
                crate::shell::NetworkKind::Wired => "\u{e839}",
                crate::shell::NetworkKind::Wireless => "\u{e701}",
                crate::shell::NetworkKind::Disconnected => "\u{e774}",
            },
            Glyph::Volume => "\u{e767}",
        };
        let size = (if matches!(glyph, Glyph::Network(_) | Glyph::Volume) {
            14.0
        } else {
            20.0
        } * self.scale)
            .round() as i32;
        if let Some(icon) = Icon::symbol(symbol, size) {
            self.icon(cx, cy, &icon);
        }
    }
    pub fn input_indicator(&mut self, center: f32, label: &str) {
        let label = if label == "中" { "中" } else { "A" };
        if let Some(icon) = Icon::label(label, (12.0 * self.scale).round() as i32) {
            self.icon(center, 22., &icon);
        }
    }
    pub fn tray_arrow(&mut self, center: f32, angle: f32) {
        let Some(icon) = Icon::symbol("\u{e70e}", (13.0 * self.scale).round() as i32) else {
            return;
        };
        let radius = (icon.size as f32 * 0.75).ceil() as i32;
        let cx = (center * self.scale).round() as i32;
        let cy = (21. * self.scale).round() as i32;
        let width = self.frame.width;
        let height = self.frame.height;
        let pixels = self.frame.pixels();
        let (sin, cos) = angle.sin_cos();
        for y in -radius..=radius {
            for x in -radius..=radius {
                let sx = cos * x as f32 + sin * y as f32 + (icon.size - 1) as f32 / 2.;
                let sy = -sin * x as f32 + cos * y as f32 + (icon.size - 1) as f32 / 2.;
                let ix = sx.floor() as i32;
                let iy = sy.floor() as i32;
                let mut channels = [0f32; 4];
                for dy in 0..2 {
                    for dx in 0..2 {
                        if ix + dx >= 0
                            && iy + dy >= 0
                            && ix + dx < icon.size
                            && iy + dy < icon.size
                        {
                            let weight = if dx == 0 {
                                1. - (sx - ix as f32)
                            } else {
                                sx - ix as f32
                            } * if dy == 0 {
                                1. - (sy - iy as f32)
                            } else {
                                sy - iy as f32
                            };
                            let value = icon.pixels[((iy + dy) * icon.size + ix + dx) as usize];
                            for (i, c) in channels.iter_mut().enumerate() {
                                *c += ((value >> (8 * i)) & 255) as f32 * weight;
                            }
                        }
                    }
                }
                if cx + x >= 0 && cy + y >= 0 && cx + x < width && cy + y < height {
                    let value = channels
                        .iter()
                        .enumerate()
                        .fold(0, |v, (i, c)| v | ((c.round() as u32).min(255) << (8 * i)));
                    over(&mut pixels[((cy + y) * width + cx + x) as usize], value);
                }
            }
        }
    }
    pub fn text(&mut self, center: f32, y: f32, value: &str, size: f32, weight: i32, opacity: u32) {
        self.font_text(
            center,
            y,
            value,
            size,
            weight,
            opacity,
            w!("Segoe UI Variable Text"),
        );
    }
    #[allow(clippy::too_many_arguments)]
    fn font_text(
        &mut self,
        center: f32,
        y: f32,
        value: &str,
        size: f32,
        weight: i32,
        opacity: u32,
        face: *const u16,
    ) {
        let font = unsafe {
            CreateFontW(
                -(size * self.scale * 3.0).round() as i32,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                OUT_DEFAULT_PRECIS.into(),
                CLIP_DEFAULT_PRECIS.into(),
                ANTIALIASED_QUALITY.into(),
                DEFAULT_PITCH.into(),
                face,
            )
        };
        if font.is_null() {
            return;
        }
        let text = wide(value);
        let width = (88.0 * self.scale * 3.0).round() as i32;
        let left = (center * self.scale * 3.0).round() as i32 - width / 2;
        let top = (y * self.scale * 3.0).round() as i32;
        let mut rect = RECT {
            left,
            right: left + width,
            top,
            bottom: self.text_mask.height,
        };
        unsafe {
            let dc = self.text_mask.dc;
            let previous = SelectObject(dc, font);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, opacity * 0x010101);
            DrawTextW(
                dc,
                text.as_ptr(),
                (text.len() - 1) as i32,
                &mut rect,
                DT_CENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dc, previous);
            DeleteObject(font);
        }
    }

    pub fn present(&mut self, hwnd: HWND, x: i32, y: i32, background: Option<&[u32]>) -> bool {
        unsafe { GdiFlush() };
        let width = self.frame.width as usize;
        let mask = self.text_mask.pixels();
        for (index, pixel) in self.frame.pixels().iter_mut().enumerate() {
            let offset = index / width * width * 9 + index % width * 3;
            let mut sum = 0;
            for row in 0..3 {
                for col in 0..3 {
                    sum += mask[offset + row * width * 3 + col] & 255;
                }
            }
            if sum > 0 {
                over(pixel, premultiply(0xffffff, (sum + 4) / 9));
            }
        }
        if let Some(background) = background {
            self.foreground.copy_from_slice(self.frame.pixels());
            return self.refresh_glass(background, hwnd, x, y);
        }
        self.upload(hwnd, x, y)
    }

    pub fn refresh_glass(&mut self, background: &[u32], hwnd: HWND, x: i32, y: i32) -> bool {
        for ((pixel, bg), foreground) in self
            .frame
            .pixels()
            .iter_mut()
            .zip(background)
            .zip(&self.foreground)
        {
            *pixel = *bg;
            over(pixel, *foreground);
        }
        self.upload(hwnd, x, y)
    }

    pub fn save_desktop_capture(path: &std::path::Path) -> std::io::Result<()> {
        let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
        let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
        let mut frame = Dib::new(width, height).ok_or_else(std::io::Error::last_os_error)?;
        let screen = unsafe { GetDC(null_mut()) };
        let ok = unsafe {
            BitBlt(
                frame.dc,
                0,
                0,
                width,
                height,
                screen,
                0,
                0,
                SRCCOPY | CAPTUREBLT,
            )
        };
        unsafe {
            ReleaseDC(null_mut(), screen);
        }
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut data = Vec::with_capacity(8 + (width * height * 4) as usize);
        data.extend_from_slice(&width.to_le_bytes());
        data.extend_from_slice(&height.to_le_bytes());
        for pixel in frame.pixels() {
            data.extend_from_slice(&(*pixel | 0xff000000).to_le_bytes());
        }
        std::fs::write(path, data)
    }

    fn upload(&mut self, hwnd: HWND, x: i32, y: i32) -> bool {
        let size = SIZE {
            cx: self.frame.width,
            cy: self.frame.height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                null_mut(),
                &POINT { x, y },
                &size,
                self.frame.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            ) != 0
        }
    }
}
