use std::ffi::OsString;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::HMONITOR;
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::BOOL;
use windows_sys::w;

pub const DOCK_CLASS: *const u16 = w!("WacTaskbar.Dock");
pub const MUTEX_NAME: *const u16 = w!("Local\\WacTaskbar.Desktop");
pub const APPBAR: u32 = WM_APP + 1;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub struct Handle(pub HANDLE);

impl Handle {
    pub fn new(handle: HANDLE) -> Option<Self> {
        (!handle.is_null()).then_some(Self(handle))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn state_path() -> PathBuf {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) };
    std::env::temp_dir().join(format!("WacTaskbar-session-{session}.restore"))
}

fn ready_name(pid: u32) -> Vec<u16> {
    wide(&format!("Local\\WacTaskbar.Ready.{pid}"))
}

pub fn start_guard() -> Result<(), &'static str> {
    let pid = unsafe { GetCurrentProcessId() };
    let ready = Handle::new(unsafe { CreateEventW(null(), 1, 0, ready_name(pid).as_ptr()) })
        .ok_or("无法建立任务栏恢复进程的启动事件。")?;
    let exe = std::env::current_exe().map_err(|_| "无法定位 WacTaskbar.exe。")?;
    let mut child = Command::new(exe)
        .args([OsString::from("--guard"), pid.to_string().into()])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|_| "无法启动任务栏恢复进程。")?;
    let handles = [
        ready.0,
        std::os::windows::io::AsRawHandle::as_raw_handle(&child),
    ];
    if unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, 5000) } != WAIT_OBJECT_0 {
        let _ = child.kill();
        let _ = child.wait();
        restore_pending();
        return Err("任务栏恢复进程启动失败，无法接管系统任务栏。");
    }
    Ok(())
}

pub fn run_guard(pid: u32) {
    let Some(parent) = Handle::new(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) }) else {
        return;
    };
    let Some(_instance) = Handle::new(unsafe { OpenMutexW(MUTEX_ALL_ACCESS, 0, MUTEX_NAME) })
    else {
        return;
    };
    let Some(ready) =
        Handle::new(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, ready_name(pid).as_ptr()) })
    else {
        return;
    };

    let taskbar = primary_taskbar();
    if taskbar.is_null() || unsafe { WaitForSingleObject(parent.0, 0) } != WAIT_TIMEOUT {
        return;
    }
    let previous = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut appbar_data(taskbar)) };
    if fs::write(state_path(), previous.to_string()).is_err() {
        return;
    }
    keep_native_hidden(true);
    unsafe {
        SetEvent(ready.0);
        WaitForSingleObject(parent.0, INFINITE);
    }
    restore_pending();
}

pub fn restore_pending() {
    let path = state_path();
    let Ok(saved) = fs::read_to_string(&path) else {
        return;
    };
    let Ok(state @ 0..=3) = saved.trim().parse::<i32>() else {
        return;
    };
    if primary_taskbar().is_null() {
        return;
    }
    visit_taskbars(|hwnd| unsafe {
        let original = RemovePropW(hwnd, w!("WacTaskbar.NativeStyle")) as usize;
        let alpha = RemovePropW(hwnd, w!("WacTaskbar.NativeAlpha")) as usize;
        let color = RemovePropW(hwnd, w!("WacTaskbar.NativeColor")) as usize;
        let flags = RemovePropW(hwnd, w!("WacTaskbar.NativeFlags")) as usize;
        if original != 0 {
            if (original - 1) & WS_EX_LAYERED as usize != 0
                && alpha != 0
                && color != 0
                && flags != 0
            {
                SetLayeredWindowAttributes(
                    hwnd,
                    (color - 1) as u32,
                    (alpha - 1) as u8,
                    (flags - 1) as u32,
                );
            } else {
                SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
            }
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (original - 1) as isize);
        }
        ShowWindowAsync(hwnd, SW_SHOWNA)
    });
    set_taskbar_state(state as isize);
    let _ = fs::remove_file(path);
}

pub fn primary_taskbar() -> HWND {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), null()) }
}

pub fn is_taskbar(hwnd: HWND) -> bool {
    let mut name = [0; 32];
    let len = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) } as usize;
    len > 0
        && ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"]
            .into_iter()
            .any(|class| name[..len].iter().copied().eq(class.encode_utf16()))
}

fn visit_taskbars(action: impl Fn(HWND) -> i32) {
    // Layered Shell windows can be omitted from EnumWindows. Resolve the known
    // classes directly so recovery always restores transparency and styles.
    for class in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
        let mut previous = std::ptr::null_mut();
        loop {
            let hwnd =
                unsafe { FindWindowExW(std::ptr::null_mut(), previous, class, std::ptr::null()) };
            if hwnd.is_null() {
                break;
            }
            action(hwnd);
            previous = hwnd;
        }
    }
}

fn set_taskbar_state(state: isize) {
    let taskbar = primary_taskbar();
    if !taskbar.is_null() {
        let mut data = appbar_data(taskbar);
        data.lParam = state;
        unsafe { SHAppBarMessage(ABM_SETSTATE, &mut data) };
    }
}

pub fn keep_native_hidden(set_autohide: bool) {
    if set_autohide {
        let taskbar = primary_taskbar();
        if !taskbar.is_null() {
            let previous = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut appbar_data(taskbar)) };
            if previous & ABS_AUTOHIDE as usize == 0 {
                set_taskbar_state((previous | ABS_AUTOHIDE as usize) as isize);
            }
        }
    }
    visit_taskbars(|hwnd| unsafe {
        let key = w!("WacTaskbar.NativeStyle");
        if GetPropW(hwnd, key).is_null() {
            let original = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let mut alpha = 255u8;
            let mut color = 0u32;
            let mut flags = LWA_ALPHA;
            if original & WS_EX_LAYERED as isize != 0 {
                GetLayeredWindowAttributes(hwnd, &mut color, &mut alpha, &mut flags);
            }
            SetPropW(
                hwnd,
                w!("WacTaskbar.NativeAlpha"),
                (alpha as usize + 1) as HANDLE,
            );
            SetPropW(
                hwnd,
                w!("WacTaskbar.NativeColor"),
                (color as usize + 1) as HANDLE,
            );
            SetPropW(
                hwnd,
                w!("WacTaskbar.NativeFlags"),
                (flags as usize + 1) as HANDLE,
            );

            if SetPropW(hwnd, key, (original as usize + 1) as HANDLE) == 0 {
                return ShowWindowAsync(hwnd, SW_HIDE);
            }
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                original | WS_EX_LAYERED as isize | WS_EX_TRANSPARENT as isize,
            );
        }
        if SetLayeredWindowAttributes(hwnd, 0, 0, LWA_ALPHA) != 0 {
            if IsWindowVisible(hwnd) == 0 {
                ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE)
            } else {
                0
            }
        } else {
            ShowWindowAsync(hwnd, SW_HIDE)
        }
    });
}

fn appbar_data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    }
}

pub struct Reservation {
    hwnd: HWND,
    registered: bool,
}

impl Reservation {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            registered: false,
        }
    }

    pub fn shell_restarted(&mut self) {
        self.registered = false;
    }

    pub fn reserve(&mut self, monitor: RECT, height: i32) -> RECT {
        let mut data = appbar_data(self.hwnd);
        if !self.registered {
            data.uCallbackMessage = APPBAR;
            self.registered = unsafe { SHAppBarMessage(ABM_NEW, &mut data) } != 0;
        }
        data.rc = monitor;
        data.uEdge = ABE_BOTTOM;
        if self.registered {
            unsafe { SHAppBarMessage(ABM_QUERYPOS, &mut data) };
            data.rc.top = data.rc.bottom - height;
            unsafe { SHAppBarMessage(ABM_SETPOS, &mut data) };
        } else {
            data.rc.top = data.rc.bottom - height;
        }
        data.rc
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.registered {
            unsafe { SHAppBarMessage(ABM_REMOVE, &mut appbar_data(self.hwnd)) };
        }
    }
}

pub fn window_title(hwnd: HWND) -> String {
    let mut title = [0; 256];
    let len = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
    String::from_utf16_lossy(&title[..len as usize])
}

pub fn task_windows() -> Vec<HWND> {
    unsafe extern "system" fn each(hwnd: HWND, context: LPARAM) -> BOOL {
        if unsafe { IsWindowVisible(hwnd) } == 0 || is_taskbar(hwnd) {
            return 1;
        }
        let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if ex & WS_EX_TOOLWINDOW != 0
            || (ex & WS_EX_APPWINDOW == 0 && !unsafe { GetWindow(hwnd, GW_OWNER) }.is_null())
            || unsafe { GetWindowTextLengthW(hwnd) } == 0
        {
            return 1;
        }
        let mut class = [0; 64];
        let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) } as usize;
        if [
            "Progman",
            "WorkerW",
            "Windows.UI.Core.CoreWindow",
            "MultitaskingViewFrame",
        ]
        .iter()
        .any(|name| class[..len].iter().copied().eq(name.encode_utf16()))
        {
            return 1;
        }
        let mut cloaked = 0u32;
        unsafe {
            DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), 4);
        }
        if cloaked == 0 {
            unsafe { (&mut *(context as *mut Vec<HWND>)).push(hwnd) };
        }
        1
    }
    let mut windows = Vec::new();
    unsafe { EnumWindows(Some(each), (&raw mut windows) as LPARAM) };
    windows
}

pub fn active_task() -> HWND {
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.is_null() {
        return foreground;
    }
    unsafe { GetAncestor(foreground, GA_ROOTOWNER) }
}

pub fn activate(hwnd: HWND) {
    unsafe {
        if IsWindow(hwnd) == 0 {
            return;
        }
        if active_task() == hwnd && IsIconic(hwnd) == 0 {
            ShowWindowAsync(hwnd, SW_MINIMIZE);
            return;
        }
        if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
        let popup = GetLastActivePopup(hwnd);
        SetForegroundWindow(if IsWindowVisible(popup) != 0 {
            popup
        } else {
            hwnd
        });
    }
}

pub fn fullscreen(monitor: HMONITOR, bounds: RECT) -> bool {
    let hwnd = unsafe { GetForegroundWindow() };
    let mut rect = RECT::default();
    unsafe {
        if hwnd.is_null()
            || hwnd == GetShellWindow()
            || IsIconic(hwnd) != 0
            || !GetPropW(hwnd, w!("WacTaskbar.Owned")).is_null()
            || windows_sys::Win32::Graphics::Gdi::MonitorFromWindow(hwnd, 0) != monitor
            || GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION
            || GetWindowRect(hwnd, &mut rect) == 0
        {
            return false;
        }
    }
    rect.left <= bounds.left
        && rect.top <= bounds.top
        && rect.right >= bounds.right
        && rect.bottom >= bounds.bottom
}

pub fn launch(path: *const u16) {
    unsafe { ShellExecuteW(null_mut(), null(), path, null(), null(), SW_SHOWNORMAL) };
}

pub fn native_shortcut(key: u16) {
    let keys = if key == VK_LWIN {
        vec![(VK_LWIN, false), (VK_LWIN, true)]
    } else {
        vec![(VK_LWIN, false), (key, false), (key, true), (VK_LWIN, true)]
    };
    let inputs: Vec<_> = keys
        .into_iter()
        .map(|(key, up)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                    ..Default::default()
                },
            },
        })
        .collect();
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
}

pub fn toggle_search() {
    let foreground = unsafe { GetForegroundWindow() };
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(foreground, &mut pid);
    }
    let searching = process_path(pid)
        .to_lowercase()
        .ends_with("\\searchhost.exe");
    if searching {
        let keys = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_ESCAPE,
                        ..Default::default()
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_ESCAPE,
                        dwFlags: KEYEVENTF_KEYUP,
                        ..Default::default()
                    },
                },
            },
        ];
        unsafe {
            SendInput(2, keys.as_ptr(), std::mem::size_of::<INPUT>() as i32);
        }
    } else {
        native_shortcut(b'S'.into());
    }
}

fn process_path(pid: u32) -> String {
    let Some(process) =
        Handle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })
    else {
        return String::new();
    };
    let mut buffer = vec![0u16; 32768];
    let mut length = buffer.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process.0, 0, buffer.as_mut_ptr(), &mut length) } == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

pub fn window_path(hwnd: HWND) -> String {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    process_path(pid)
}

pub fn shortcut_target(path: &std::path::Path) -> String {
    use windows::Win32::System::Com::*;
    use windows::core::{Interface, PCWSTR};

    use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
    unsafe {
        let result = (|| -> windows::core::Result<String> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let file: IPersistFile = link.cast()?;
            let name = wide(&path.to_string_lossy());
            file.Load(PCWSTR(name.as_ptr()), STGM_READ)?;
            let mut buffer = [0; 32768];
            link.GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
            let length = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
            Ok(String::from_utf16_lossy(&buffer[..length]))
        })();
        result.unwrap_or_default()
    }
}

pub fn input_label() -> String {
    unsafe {
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut());
        let layout = GetKeyboardLayout(thread) as usize;
        let language = (layout & 0xffff) as u32;
        if language & 0x3ff == 4 {
            return "中".into();
        }
        let mut text = [0u16; 16];
        let length = windows_sys::Win32::Globalization::GetLocaleInfoW(
            language,
            windows_sys::Win32::Globalization::LOCALE_SISO639LANGNAME,
            text.as_mut_ptr(),
            text.len() as i32,
        );
        if length > 1 {
            String::from_utf16_lossy(&text[..length as usize - 1]).to_uppercase()
        } else {
            "A".into()
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NetworkKind {
    Wired,
    Wireless,
    Disconnected,
}

pub fn network_kind() -> Option<NetworkKind> {
    use windows_sys::Win32::NetworkManagement::IpHelper::*;
    let mut bytes = 16384u32;
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8)];
    for _ in 0..2 {
        let result = unsafe {
            GetAdaptersAddresses(
                0,
                GAA_FLAG_INCLUDE_GATEWAYS,
                std::ptr::null(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if result == ERROR_BUFFER_OVERFLOW {
            if bytes > 1024 * 1024 {
                return None;
            }
            buffer.resize((bytes as usize).div_ceil(8), 0);
            continue;
        }
        if result != 0 {
            return None;
        }
        let mut adapter = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        let mut selected = None;
        let mut metric = u32::MAX;
        while !adapter.is_null() {
            let item = unsafe { &*adapter };
            if item.OperStatus == 1
                && !item.FirstGatewayAddress.is_null()
                && item.Ipv4Metric < metric
            {
                let kind = match item.IfType {
                    6 | 23 => Some(NetworkKind::Wired),
                    71 => Some(NetworkKind::Wireless),
                    _ => None,
                };
                if kind.is_some() {
                    selected = kind;
                    metric = item.Ipv4Metric;
                }
            }
            adapter = item.Next;
        }
        return Some(selected.unwrap_or(NetworkKind::Disconnected));
    }
    None
}
