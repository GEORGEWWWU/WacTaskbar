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
    visit_taskbars(|hwnd| unsafe { ShowWindowAsync(hwnd, SW_SHOWNA) });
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

fn visit_taskbars<F: Fn(HWND) -> i32>(action: F) {
    unsafe extern "system" fn each<F: Fn(HWND) -> i32>(hwnd: HWND, context: LPARAM) -> BOOL {
        if is_taskbar(hwnd) {
            unsafe { (&*(context as *const F))(hwnd) };
        }
        1
    }
    unsafe { EnumWindows(Some(each::<F>), (&raw const action) as LPARAM) };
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
        if IsWindowVisible(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_HIDE)
        } else {
            0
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

pub fn pinned_shortcuts() -> Vec<PathBuf> {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return Vec::new();
    };
    let folder =
        PathBuf::from(appdata).join("Microsoft/Internet Explorer/Quick Launch/User Pinned/TaskBar");
    let mut shortcuts: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| PathBuf::from(entry.path().to_string_lossy().replace('/', "\\")))
        .filter(|path| path.extension().is_some_and(|ext| ext == "lnk"))
        .collect();
    // Explorer stores the serialized pinned-item list in Taskband.
    // Locate known shortcut names without assuming record sizes or alignment.
    use windows_sys::Win32::System::Registry::*;
    let mut length = 0u32;
    let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband");
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            w!("Favorites"),
            RRF_RT_REG_BINARY,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut length,
        );
    }
    let mut data = vec![0u8; length as usize];
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            w!("Favorites"),
            RRF_RT_REG_BINARY,
            std::ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut length,
        )
    };
    shortcuts.sort_by_cached_key(|path| {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let bytes: Vec<_> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let order = if status == 0 && !bytes.is_empty() {
            data.windows(bytes.len())
                .position(|part| part == bytes)
                .unwrap_or(usize::MAX)
        } else {
            usize::MAX
        };
        (order, name.to_lowercase())
    });
    shortcuts.extend(crate::order::local());
    shortcuts.dedup();
    crate::order::apply(&mut shortcuts);
    shortcuts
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
