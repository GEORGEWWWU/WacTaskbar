use crate::shell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::{Dwm::*, Gdi::*};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::w;

const CELL: i32 = 224;
const HEIGHT: i32 = 166;

pub struct Preview {
    hwnd: HWND,
    dock: HWND,
    windows: Vec<HWND>,
    thumbnails: Vec<isize>,
    scale: f32,
}

impl Preview {
    pub fn new(dock: HWND) -> Option<Box<Self>> {
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(null()),
                lpszClassName: w!("WacTaskbar.Preview"),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                class.lpszClassName,
                w!("窗口预览"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                class.hInstance,
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            SetPropW(hwnd, w!("WacTaskbar.Owned"), 1usize as HANDLE);
            let mut state = Box::new(Self {
                hwnd,
                dock,
                windows: Vec::new(),
                thumbnails: Vec::new(),
                scale: 1.0,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&raw mut *state) as isize);
            let dark = 1i32;
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&raw const dark).cast(),
                4,
            );
            Some(state)
        }
    }

    pub fn hide(&mut self) {
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
            KillTimer(self.hwnd, 1);
        }
        for thumbnail in self.thumbnails.drain(..) {
            unsafe {
                DwmUnregisterThumbnail(thumbnail);
            }
        }
        self.windows.clear();
    }

    pub fn show(&mut self, windows: &[HWND], center: i32, top: i32, scale: f32, bounds: RECT) {
        self.hide();
        self.scale = scale;
        let cell = (CELL as f32 * scale).round() as i32;
        let height = (HEIGHT as f32 * scale).round() as i32;
        let capacity = ((bounds.right - bounds.left) / cell).max(1) as usize;
        self.windows = windows
            .iter()
            .copied()
            .filter(|hwnd| unsafe { IsWindow(*hwnd) != 0 })
            .take(capacity)
            .collect();
        if self.windows.is_empty() {
            return;
        }
        let width = cell * self.windows.len() as i32;
        let x = (center - width / 2).clamp(bounds.left, bounds.right - width);
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                top - height - 8,
                width,
                height,
                SWP_NOACTIVATE,
            );
            let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, 16, 16);
            if SetWindowRgn(self.hwnd, region, 0) == 0 {
                DeleteObject(region);
            }
            for (index, source) in self.windows.iter().enumerate() {
                let mut thumbnail = 0;
                if DwmRegisterThumbnail(self.hwnd, *source, &mut thumbnail) < 0 {
                    continue;
                }
                let mut size = SIZE::default();
                DwmQueryThumbnailSourceSize(thumbnail, &mut size);
                let padding = (10. * scale) as i32;
                let available_w = cell - padding * 2;
                let available_h = height - (42. * scale) as i32 - padding;
                let ratio = (available_w as f32 / size.cx.max(1) as f32)
                    .min(available_h as f32 / size.cy.max(1) as f32);
                let w = (size.cx as f32 * ratio) as i32;
                let h = (size.cy as f32 * ratio) as i32;
                let left = index as i32 * cell + (cell - w) / 2;
                let y = (38. * scale) as i32 + (available_h - h) / 2;
                let properties = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_RECTDESTINATION
                        | DWM_TNP_VISIBLE
                        | DWM_TNP_OPACITY
                        | DWM_TNP_SOURCECLIENTAREAONLY,
                    rcDestination: RECT {
                        left,
                        top: y,
                        right: left + w,
                        bottom: y + h,
                    },
                    opacity: 255,
                    fVisible: 1,
                    fSourceClientAreaOnly: 0,
                    ..Default::default()
                };
                DwmUpdateThumbnailProperties(thumbnail, &properties);
                self.thumbnails.push(thumbnail);
            }
            InvalidateRect(self.hwnd, null(), 0);
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            SetTimer(self.hwnd, 1, 200, None);
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.hide();
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let state = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Preview };
    if state.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    let state = unsafe { &mut *state };
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            unsafe {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                let background = CreateSolidBrush(0x252525);
                FillRect(dc, &paint.rcPaint, background);
                DeleteObject(background);
                let font = CreateFontW(
                    -(12. * state.scale) as i32,
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    4,
                    0,
                    w!("Segoe UI Variable Text"),
                );
                let old = SelectObject(dc, font);
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(dc, 0xeeeeee);
                let cell = (CELL as f32 * state.scale) as i32;
                for (index, source) in state.windows.iter().enumerate() {
                    let title = shell::wide(&shell::window_title(*source));
                    let mut rect = RECT {
                        left: index as i32 * cell + 10,
                        top: 10,
                        right: (index + 1) as i32 * cell - 34,
                        bottom: 32,
                    };
                    DrawTextW(
                        dc,
                        title.as_ptr(),
                        (title.len() - 1) as i32,
                        &mut rect,
                        DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    rect.left = rect.right + 4;
                    rect.right += 26;
                    DrawTextW(dc, w!("×"), 1, &mut rect, DT_CENTER | DT_SINGLELINE);
                }
                SelectObject(dc, old);
                DeleteObject(font);
                EndPaint(hwnd, &paint);
            }
            0
        }
        WM_LBUTTONUP => {
            let x = lp as i16 as i32;
            let y = (lp >> 16) as i16 as i32;
            let cell = (CELL as f32 * state.scale) as i32;
            if let Some(source) = state.windows.get((x / cell).max(0) as usize).copied() {
                if x % cell > cell - 34 && y < 34 {
                    unsafe {
                        PostMessageW(source, WM_CLOSE, 0, 0);
                    }
                } else {
                    shell::activate(source);
                }
                state.hide();
            }
            0
        }
        WM_TIMER => {
            unsafe {
                let mut cursor = POINT::default();
                GetCursorPos(&mut cursor);
                let mut preview = RECT::default();
                let mut dock = RECT::default();
                GetWindowRect(hwnd, &mut preview);
                GetWindowRect(state.dock, &mut dock);
                preview.bottom += 10;
                if PtInRect(&preview, cursor) == 0 && PtInRect(&dock, cursor) == 0 {
                    state.hide();
                }
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
