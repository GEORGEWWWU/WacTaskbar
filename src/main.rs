#![windows_subsystem = "windows"]

mod attention;
mod backdrop;
mod glass;
mod identity;
mod native_shell;
mod order;
mod paint;
mod preview;
mod shell;
mod taskband;

use paint::{Canvas, Glyph, Icon, Material};
use shell::{DOCK_CLASS, Handle, MUTEX_NAME, Reservation, wide};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering::Relaxed};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Accessibility::*;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::w;

const ACRYLIC_CLASS: *const u16 = w!("WacTaskbar.Acrylic");
const APPBAR_CLASS: *const u16 = w!("WacTaskbar.AppBar");
const REFRESH: u32 = WM_APP + 2;
const ATTENTION: u32 = WM_APP + 9;
const TIMER_ATTENTION: usize = 8;
const TIMER_TRAY_ANIMATION: usize = 9;
const TIMER_GLASS: usize = 10;
const TRAY_STATE: u32 = WM_APP + 12;
const RESERVE: u32 = WM_APP + 3;
const NATIVE_SHOW: u32 = WM_APP + 4;
const EXPLORER: u32 = WM_APP + 5;
const FOCUS: u32 = WM_APP + 6;
const TIMER_WINDOWS: usize = 1;
const TIMER_CLOCK: usize = 2;
const TIMER_SYNC: usize = 6;
const TIMER_PREVIEW: usize = 7;
const TIMER_EXPLORER: usize = 3;
const TIMER_BACKDROP: usize = 4;
const RESTORE_HOTKEY: i32 = 1;
const HEIGHT: f32 = 44.0;
const GAP: f32 = 4.0;
const SLOT: f32 = 40.0;

static DOCK: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static SHELL_MESSAGE: AtomicU32 = AtomicU32::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [command, pid] = args.as_slice()
        && command == "--guard"
        && let Ok(pid) = pid.parse()
    {
        shell::run_guard(pid);
        return;
    }
    if let [command, dock, target, action, lookup] = args.as_slice()
        && command == "--native-shell"
        && let Ok(dock) = dock.parse::<usize>()
    {
        native_shell::run_helper(dock, target, action == "context", lookup == "name");
        return;
    }
    if args.iter().any(|arg| arg == "--poster-capture") {
        let dock = unsafe { FindWindowW(DOCK_CLASS, null()) };
        if !dock.is_null() {
            unsafe {
                PostMessageW(dock, WM_APP + 14, 0, 0);
            }
        }
        return;
    }
    let restore = args.iter().any(|arg| arg == "--restore");
    if restore {
        let dock = unsafe { FindWindowW(DOCK_CLASS, null()) };
        if !dock.is_null() {
            unsafe { PostMessageW(dock, WM_CLOSE, 0, 0) };
            return;
        }
    }
    let raw = unsafe { CreateMutexW(null(), 0, MUTEX_NAME) };
    let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let Some(_instance) = Handle::new(raw) else {
        show_error("无法创建 WacTaskbar 实例。");
        return;
    };
    if existing {
        return;
    }
    shell::restore_pending();
    if restore {
        return;
    }
    let material = args
        .iter()
        .filter_map(|arg| arg.strip_prefix("--material="))
        .find_map(Material::parse)
        .unwrap_or(Material::Acrylic);
    if let Err(error) = run(material) {
        show_error(error);
    }
}

fn show_error(error: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(error).as_ptr(),
            w!("WacTaskbar 0.1.0"),
            MB_OK | MB_ICONERROR,
        )
    };
}

fn post(message: u32) {
    let dock = DOCK.load(Relaxed);
    if !dock.is_null() {
        unsafe { PostMessageW(dock, message, 0, 0) };
    }
}

unsafe extern "system" fn dock_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => return 1,
        WM_QUERYENDSESSION => return 1,
        WM_ENDSESSION if wp != 0 => post(WM_CLOSE),
        WM_CLOSE => {
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => post(RESERVE),
        WM_SETTINGCHANGE | WM_TIMECHANGE | WM_DWMCOMPOSITIONCHANGED => post(RESERVE),
        _ if msg == SHELL_MESSAGE.load(Relaxed) && msg != 0 => {
            if wp == 0x8006 || wp == 6 || wp == 2 {
                unsafe {
                    PostMessageW(hwnd, ATTENTION, wp, lp);
                }
            }
            post(REFRESH);
        }
        _ if msg == TASKBAR_CREATED.load(Relaxed) && msg != 0 => post(EXPLORER),
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn acrylic_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            unsafe {
                BeginPaint(hwnd, &mut paint);
                EndPaint(hwnd, &paint);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

unsafe extern "system" fn appbar_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == shell::APPBAR {
        match wp as u32 {
            ABN_POSCHANGED | ABN_STATECHANGE => post(RESERVE),
            ABN_FULLSCREENAPP => post(FOCUS),
            _ => {}
        }
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn window_event(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if hwnd.is_null() || object != OBJID_WINDOW || child != 0 {
        return;
    }
    if event == EVENT_OBJECT_SHOW || event == EVENT_OBJECT_HIDE {
        let mut class = [0; 80];
        let count = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), 80) };
        if String::from_utf16_lossy(&class[..count as usize])
            == "TopLevelWindowForOverflowXamlIsland"
        {
            post(TRAY_STATE);
        }
    }
    if event == EVENT_SYSTEM_FOREGROUND || event == EVENT_SYSTEM_MINIMIZEEND {
        post(FOCUS);
    } else if shell::is_taskbar(hwnd) {
        if event == EVENT_OBJECT_SHOW || event == EVENT_OBJECT_CREATE {
            post(NATIVE_SHOW);
        }
    } else if event == EVENT_OBJECT_CLOAKED || event == EVENT_OBJECT_UNCLOAKED {
        post(REFRESH);
    }
}

struct Hooks(Vec<HWINEVENTHOOK>);

impl Hooks {
    fn new() -> Self {
        let mut hooks = Vec::new();
        for (first, last) in [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ] {
            let hook = unsafe {
                SetWinEventHook(
                    first,
                    last,
                    null_mut(),
                    Some(window_event),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            if !hook.is_null() {
                hooks.push(hook);
            }
        }
        Self(hooks)
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for hook in self.0.drain(..) {
            unsafe { UnhookWinEvent(hook) };
        }
    }
}

struct Window(HWND);

impl Window {
    fn create(
        name: *const u16,
        proc: WNDPROC,
        extended: u32,
        title: *const u16,
    ) -> Result<Self, &'static str> {
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                lpfnWndProc: proc,
                hInstance: instance,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: name,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err("无法注册 WacTaskbar 窗口类。");
            }
            let hwnd = CreateWindowExW(
                extended,
                name,
                title,
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return Err("无法创建 WacTaskbar 窗口。");
            }
            SetPropW(hwnd, w!("WacTaskbar.Owned"), 1usize as HANDLE);
            Ok(Self(hwnd))
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0) };
    }
}

fn run(material: Material) -> Result<(), &'static str> {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
    }
    let tool = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    let dock = Window::create(
        DOCK_CLASS,
        Some(dock_proc),
        tool | WS_EX_LAYERED | WS_EX_TOPMOST,
        w!("WacTaskbar"),
    )?;
    let acrylic = Window::create(
        ACRYLIC_CLASS,
        Some(acrylic_proc),
        tool | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP,
        w!(""),
    )?;
    let standby = Window::create(
        w!("WacTaskbar.AcrylicStandby"),
        Some(acrylic_proc),
        tool | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP,
        w!(""),
    )?;
    let anchor = Window::create(APPBAR_CLASS, Some(appbar_proc), tool, w!(""))?;
    DOCK.store(dock.0, Relaxed);
    unsafe {
        SHELL_MESSAGE.store(RegisterWindowMessageW(w!("SHELLHOOK")), Relaxed);
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);
        RegisterShellHookWindow(dock.0);
        RegisterHotKey(
            dock.0,
            RESTORE_HOTKEY,
            MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
            VK_F12.into(),
        );
    }
    let _hooks = Hooks::new();
    unsafe {
        DragAcceptFiles(dock.0, 1);
    }
    let mut state = Dock::new(dock.0, acrylic.0, standby.0, anchor.0, material);
    state.update_monitor();
    state.refresh_windows();
    if !state.draw(false) {
        return Err("无法绘制胶囊任务栏。");
    }
    shell::start_guard()?;
    state.reserve(true);
    state.update_focus();
    state.draw(true);
    unsafe {
        SetTimer(dock.0, TIMER_SYNC, 2000, None);
    }
    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } > 0 {
        if message.hwnd == dock.0 && state.handle(&message) {
            continue;
        }
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    DOCK.store(null_mut(), Relaxed);
    unsafe {
        KillTimer(dock.0, TIMER_CLOCK);
        UnregisterHotKey(dock.0, RESTORE_HOTKEY);
        DeregisterShellHookWindow(dock.0);
    }
    Ok(())
}

struct Pin {
    path: std::path::PathBuf,
    icon: Option<Icon>,
    identity: String,
    executable: String,
    windows: Vec<HWND>,
}

struct Task {
    hwnd: HWND,
    windows: Vec<HWND>,
    icon: Option<Icon>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Start,
    Search,
    Task(usize),
    More,
    Clock,
    Tray,
    Network,
    Volume,
    Input,
    Pin(usize),
}

struct Slot {
    item: Item,
    start: f32,
    width: f32,
}

struct Layout {
    slots: Vec<Slot>,
    width: f32,
    visible_tasks: usize,
    clock_divider: f32,
    launcher_divider: Option<f32>,
}

impl Layout {
    fn new(task_count: usize, monitor_width: f32) -> Self {
        // Every icon occupies a 48 DIP cell, with a centered 24 DIP image.
        // Group gaps are 24 DIP, and dividers sit exactly at their midpoint.
        const EDGE: f32 = 4.0;
        const GROUP_GAP: f32 = 8.0;
        const CLOCK: f32 = 88.0;
        const TRAY_WIDTH: f32 = 24.0 * 4.0;
        let fixed = EDGE * 2.0 + SLOT * 2.0 + CLOCK + GROUP_GAP * 2.0 + TRAY_WIDTH;
        let room = (((monitor_width - fixed) / SLOT).floor() as usize).clamp(1, 40);
        let overflow = task_count > room;
        let visible_tasks = if overflow { room - 1 } else { task_count };
        let mut slots = Vec::with_capacity(6 + room);
        let mut x = EDGE;
        let add = |slots: &mut Vec<_>, x: &mut f32, item, width| {
            slots.push(Slot {
                item,
                start: *x,
                width,
            });
            *x += width;
        };
        for item in [Item::Start, Item::Search] {
            add(&mut slots, &mut x, item, SLOT);
        }
        let launcher_divider = (task_count > 0).then_some(x + GROUP_GAP / 2.0);
        if task_count > 0 {
            x += GROUP_GAP;
        }
        for index in 0..visible_tasks {
            add(&mut slots, &mut x, Item::Task(index), SLOT);
        }
        if overflow {
            add(&mut slots, &mut x, Item::More, SLOT);
        }
        let clock_divider = x + GROUP_GAP / 2.0;
        x += GROUP_GAP;
        add(&mut slots, &mut x, Item::Tray, 24.0);
        add(&mut slots, &mut x, Item::Network, 24.0);
        add(&mut slots, &mut x, Item::Volume, 24.0);
        add(&mut slots, &mut x, Item::Input, 24.0);
        add(&mut slots, &mut x, Item::Clock, CLOCK);

        Self {
            slots,
            width: x + EDGE,
            visible_tasks,
            clock_divider,
            launcher_divider,
        }
    }
}

struct Dock {
    hwnd: HWND,
    acrylic: HWND,
    standby: HWND,
    standby_backdrop: Option<backdrop::Backdrop>,
    reservation: Reservation,
    material: Material,
    monitor: HMONITOR,
    bounds: RECT,
    band: RECT,
    scale: f32,
    canvas: Option<Canvas>,
    glass: Option<glass::Glass>,
    tasks: Vec<Task>,
    preview: Option<Box<preview::Preview>>,
    pins: Vec<Pin>,
    active: HWND,
    tray_angle: f32,
    tray_from: f32,
    tray_target: f32,
    tray_started: std::time::Instant,
    input_label: String,
    network: shell::NetworkKind,
    attention: attention::Attention,
    hover: Option<Item>,
    pressed: Option<Item>,
    drag_origin: Option<POINT>,
    dragging: bool,
    fullscreen: bool,
    refresh_pending: bool,
    tracking: bool,
    backdrop: Option<backdrop::Backdrop>,
    acrylic_bounds: (i32, i32, i32, i32),
}

impl Dock {
    fn new(hwnd: HWND, acrylic: HWND, standby: HWND, anchor: HWND, material: Material) -> Self {
        Self {
            hwnd,
            acrylic,
            standby,
            standby_backdrop: None,
            material,
            reservation: Reservation::new(anchor),
            monitor: null_mut(),
            bounds: RECT::default(),
            band: RECT::default(),
            scale: 1.0,
            canvas: None,
            glass: None,
            tasks: Vec::new(),
            preview: preview::Preview::new(hwnd),
            pins: Vec::new(),
            active: null_mut(),
            tray_angle: 0.,
            tray_from: 0.,
            tray_target: 0.,
            tray_started: std::time::Instant::now(),
            input_label: shell::input_label(),
            network: shell::network_kind().unwrap_or(shell::NetworkKind::Disconnected),
            attention: attention::Attention::default(),
            hover: None,
            pressed: None,
            drag_origin: None,
            dragging: false,
            fullscreen: false,
            refresh_pending: false,
            tracking: false,
            backdrop: None,
            acrylic_bounds: (0, 0, 0, 0),
        }
    }

    fn update_monitor(&mut self) -> bool {
        let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
            return false;
        }
        let old_scale = self.scale;
        let dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96);
        self.scale = dpi as f32 / 96.0;
        self.monitor = monitor;
        self.bounds = info.rcMonitor;
        if self.band.bottom == 0 {
            self.band = self.bounds;
        }
        if self.scale != old_scale {
            self.tasks.clear();
            self.refresh_windows();
        }
        true
    }

    fn reserve(&mut self, force: bool) {
        let old_bounds = self.bounds;
        let old_scale = self.scale;
        if !self.update_monitor() {
            return;
        }
        let height = ((HEIGHT + GAP) * self.scale).round() as i32;
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetMonitorInfoW(self.monitor, &mut info) };
        let changed = old_bounds.left != self.bounds.left
            || old_bounds.top != self.bounds.top
            || old_bounds.right != self.bounds.right
            || old_bounds.bottom != self.bounds.bottom;
        if force || changed || old_scale != self.scale || info.rcWork.bottom != self.band.top {
            self.band = self.reservation.reserve(self.bounds, height);
        }
    }

    fn refresh_windows(&mut self) -> bool {
        let paths = taskband::pinned()
            .unwrap_or_else(|_| self.pins.iter().map(|pin| pin.path.clone()).collect());
        let mut pins_changed = !self.pins.iter().map(|pin| &pin.path).eq(paths.iter());
        if pins_changed {
            self.pins = paths
                .into_iter()
                .map(|path| {
                    let icon = Icon::from_file(&path, (20.0 * self.scale).round() as i32);
                    let target = identity::shortcut_key(&path);
                    Pin {
                        executable: shell::shortcut_target(&path),
                        path,
                        icon,
                        identity: target,
                        windows: Vec::new(),
                    }
                })
                .collect();
        }
        let all_windows = shell::task_windows();
        let window_paths: Vec<_> = all_windows
            .iter()
            .map(|hwnd| (*hwnd, identity::window_key(*hwnd)))
            .collect();
        for pin in &mut self.pins {
            let windows: Vec<_> = window_paths
                .iter()
                .filter(|(_, path)| {
                    !pin.identity.is_empty()
                        && (pin.identity.eq_ignore_ascii_case(path)
                            || (path.starts_with("exe:")
                                && pin
                                    .executable
                                    .eq_ignore_ascii_case(path.strip_prefix("exe:").unwrap_or(""))))
                })
                .map(|(hwnd, _)| *hwnd)
                .collect();
            pins_changed |= pin.windows != windows;
            pin.windows = windows;
        }
        let windows: Vec<_> = all_windows
            .into_iter()
            .filter(|hwnd| !self.pins.iter().any(|pin| pin.windows.contains(hwnd)))
            .collect();
        let before: Vec<_> = self.tasks.iter().map(|task| task.windows.clone()).collect();
        let mut groups: Vec<(String, Vec<HWND>)> = Vec::new();
        for hwnd in windows {
            let key = identity::window_key(hwnd);
            if let Some((_, group)) = groups.iter_mut().find(|(candidate, _)| candidate == &key) {
                group.push(hwnd);
            } else {
                groups.push((key, vec![hwnd]));
            }
        }
        self.tasks
            .retain(|task| groups.iter().any(|(_, group)| group.contains(&task.hwnd)));
        for task in &mut self.tasks {
            if let Some((_, group)) = groups.iter().find(|(_, group)| group.contains(&task.hwnd)) {
                task.windows = group.clone();
            }
        }
        let icon_size = (20.0 * self.scale).round() as i32;
        for (_, group) in groups.into_iter().rev() {
            let hwnd = group[0];
            if self.tasks.iter().all(|task| task.hwnd != hwnd) {
                self.tasks.push(Task {
                    hwnd,
                    windows: group,
                    icon: Icon::from_window(hwnd, icon_size),
                });
            }
        }
        pins_changed
            || self
                .tasks
                .iter()
                .map(|task| task.windows.clone())
                .collect::<Vec<_>>()
                != before
    }

    fn update_focus(&mut self) -> bool {
        let active = shell::active_task();
        let fullscreen = shell::fullscreen(self.monitor, self.bounds);
        let changed = self.active != active || self.fullscreen != fullscreen;
        let acknowledged = self.attention.clear(active as usize);
        self.active = active;
        self.fullscreen = fullscreen;
        changed || acknowledged
    }

    fn layout(&self) -> Layout {
        let mut layout = Layout::new(
            self.tasks.len() + self.pins.len(),
            (self.band.right - self.band.left) as f32 / self.scale,
        );
        for slot in &mut layout.slots {
            if let Item::Task(index) = slot.item {
                slot.item = if index < self.pins.len() {
                    Item::Pin(index)
                } else {
                    Item::Task(index - self.pins.len())
                };
            }
        }
        layout
    }

    fn hit(&self, x: i32, y: i32) -> Option<Item> {
        let (x, y) = (x as f32 / self.scale, y as f32 / self.scale);
        if !(5.0..HEIGHT - 5.0).contains(&y) {
            return None;
        }
        self.layout()
            .slots
            .into_iter()
            .find(|slot| (slot.start..slot.start + slot.width).contains(&x))
            .map(|slot| slot.item)
    }

    fn refresh_backdrop(&mut self) {
        if self.material != Material::Acrylic
            || self.fullscreen
            || self.backdrop.is_none()
            || unsafe { IsWindowVisible(self.acrylic) } == 0
        {
            return;
        }
        // Prepare a fresh sampling surface behind the currently displayed one.
        // Keep the front surface visible until DWM has presented its replacement.
        let enable = 1i32;
        unsafe {
            DwmSetWindowAttribute(
                self.standby,
                DWMWA_USE_HOSTBACKDROPBRUSH as u32,
                (&raw const enable).cast(),
                4,
            );
        }
        if self.standby_backdrop.is_none() {
            self.standby_backdrop = backdrop::Backdrop::new(
                windows::Win32::Foundation::HWND(self.standby),
                self.backdrop.as_ref(),
            )
            .ok();
        }
        let Some(next) = &self.standby_backdrop else {
            return;
        };
        let (x, y, width, height) = self.acrylic_bounds;
        if next
            .resize(width, height)
            .and_then(|_| next.refresh())
            .is_err()
        {
            return;
        }
        unsafe {
            if SetWindowPos(
                self.standby,
                self.acrylic,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            ) == 0
            {
                return;
            }
            // Allow the Windows.UI.Composition batch and its host surface to present.
            // Neither synchronization step removes the currently visible material.
            if DwmFlush() < 0 || DwmFlush() < 0 {
                ShowWindow(self.standby, SW_HIDE);
                return;
            }
            ShowWindow(self.acrylic, SW_HIDE);
        }
        std::mem::swap(&mut self.acrylic, &mut self.standby);
        std::mem::swap(&mut self.backdrop, &mut self.standby_backdrop);
    }

    fn acrylic_background(&mut self, x: i32, y: i32, width: i32, height: i32, show: bool) -> bool {
        if self.material != Material::Acrylic || !show {
            if unsafe { IsWindowVisible(self.acrylic) } != 0 {
                unsafe { ShowWindow(self.acrylic, SW_HIDE) };
            }
            return self.material == Material::Acrylic;
        }
        let moved = self.acrylic_bounds != (x, y, width, height);
        if self.backdrop.is_none() {
            let enable = 1i32;
            unsafe {
                DwmSetWindowAttribute(
                    self.acrylic,
                    DWMWA_USE_HOSTBACKDROPBRUSH as u32,
                    (&raw const enable).cast(),
                    4,
                )
            };
            self.backdrop =
                backdrop::Backdrop::new(windows::Win32::Foundation::HWND(self.acrylic), None).ok();
        }
        let Some(backdrop) = &self.backdrop else {
            return false;
        };
        if moved {
            if backdrop.resize(width, height).is_err() {
                return false;
            }
            self.acrylic_bounds = (x, y, width, height);
        }
        if moved || unsafe { IsWindowVisible(self.acrylic) } == 0 {
            unsafe {
                SetWindowPos(
                    self.acrylic,
                    HWND_TOPMOST,
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        unsafe {
            SetWindowPos(
                self.acrylic,
                self.hwnd,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
        true
    }

    fn draw(&mut self, show: bool) -> bool {
        if self.fullscreen {
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
                KillTimer(self.hwnd, TIMER_GLASS);
            }
            self.glass = None;
            self.acrylic_background(0, 0, 0, 0, false);
            return true;
        }
        let layout = self.layout();
        let width = (layout.width * self.scale).round() as i32;
        let height = (HEIGHT * self.scale).round() as i32;
        let x = self.band.left + (self.band.right - self.band.left - width) / 2;
        let y = self.band.bottom - (GAP * self.scale).round() as i32 - height;
        let mut material = self.material;
        if !self.acrylic_background(x, y, width, height, show) && material == Material::Acrylic {
            material = Material::Solid;
        }
        if self
            .canvas
            .as_ref()
            .is_none_or(|canvas| !canvas.matches(width, height, self.scale))
        {
            self.canvas = Canvas::new(width, height, self.scale);
        }
        if material == Material::LiquidGlass {
            unsafe {
                SetWindowDisplayAffinity(self.hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
            if self
                .glass
                .as_ref()
                .is_none_or(|glass| !glass.matches(width as u32, height as u32))
            {
                self.glass = glass::Glass::new(width as u32, height as u32).ok();
                if let Some(glass) = &mut self.glass {
                    glass.update(self.hwnd, self.scale);
                }
            }
            unsafe {
                SetTimer(self.hwnd, TIMER_GLASS, 33, None);
            }
        } else {
            self.glass = None;
            unsafe {
                KillTimer(self.hwnd, TIMER_GLASS);
                SetWindowDisplayAffinity(self.hwnd, WDA_NONE);
            }
        }
        let Some(canvas) = &mut self.canvas else {
            return false;
        };
        canvas.clear();
        canvas.capsule(layout.width, HEIGHT, material);
        if let Some(divider) = layout.launcher_divider {
            canvas.rect([divider - 0.5, 14.0, 1.0, 16.0], 0.5, 0xffffff, 36);
        }
        canvas.rect(
            [layout.clock_divider - 0.5, 14.0, 1.0, 16.0],
            0.5,
            0xffffff,
            36,
        );
        let mut now = SYSTEMTIME::default();
        unsafe { GetLocalTime(&mut now) };
        for slot in layout.slots {
            let center = slot.start + slot.width / 2.0;
            if self.hover == Some(slot.item) || self.pressed == Some(slot.item) {
                let alpha = if self.pressed == Some(slot.item) {
                    20
                } else {
                    10
                };
                let compact = matches!(
                    slot.item,
                    Item::Tray | Item::Network | Item::Volume | Item::Input
                );
                canvas.rect(
                    [
                        slot.start + if compact { 1.0 } else { 2.0 },
                        if compact { 11.0 } else { 4.0 },
                        if slot.item == Item::Clock {
                            slot.width - 4.0
                        } else if compact {
                            22.0
                        } else {
                            36.0
                        },
                        if compact { 22.0 } else { 36.0 },
                    ],
                    6.0,
                    0xeeeeee,
                    alpha,
                );
            }
            let mut glyph = None;
            match slot.item {
                Item::Start => glyph = Some(Glyph::Start),
                Item::Search => glyph = Some(Glyph::Search),
                Item::More => glyph = Some(Glyph::More),
                Item::Tray => canvas.tray_arrow(center, self.tray_angle),
                Item::Network => glyph = Some(Glyph::Network(self.network)),
                Item::Volume => glyph = Some(Glyph::Volume),
                Item::Input => canvas.input_indicator(center, &self.input_label),
                Item::Pin(index) => {
                    if let Some(alpha) = self
                        .attention
                        .alpha(self.pins[index].windows.iter().map(|hwnd| *hwnd as usize))
                    {
                        canvas.rect([slot.start + 2., 4., 36., 36.], 6., 0xffad42, alpha);
                    }
                    let windows = &self.pins[index].windows;
                    if !windows.is_empty() {
                        let active = windows.contains(&self.active);
                        let width = if active { 13.0 } else { 4.0 };
                        canvas.rect(
                            [center - width / 2., 37., width, 2.],
                            1.,
                            if active { 0x60cdff } else { 0xd4dceb },
                            220,
                        );
                    }
                    if let Some(icon) = &self.pins[index].icon {
                        canvas.icon(center, 22.0, icon);
                    }
                }
                Item::Task(index) => {
                    let task = &self.tasks[index];
                    let active = task.windows.contains(&self.active);
                    if let Some(alpha) = self
                        .attention
                        .alpha(task.windows.iter().map(|hwnd| *hwnd as usize))
                    {
                        canvas.rect([slot.start + 2., 4., 36., 36.], 6., 0xffad42, alpha);
                    }
                    if active {
                        canvas.rect([slot.start + 2.0, 4.0, 36.0, 36.0], 6.0, 0xffffff, 10);
                    }
                    if let Some(icon) = &task.icon {
                        canvas.icon(center, 22.0, icon);
                    }
                    let (size, color, alpha) = if active {
                        (13.0, 0x60cdff, 255)
                    } else {
                        (4.0, 0xd4dceb, 178)
                    };
                    canvas.rect([center - size / 2.0, 37.0, size, 2.0], 1.3, color, alpha);
                }
                Item::Clock => {
                    canvas.text(
                        center,
                        5.0,
                        &format!("{:02}:{:02}", now.wHour, now.wMinute),
                        14.0,
                        400,
                        255,
                    );
                    canvas.text(
                        center,
                        24.0,
                        &format!("{:04}/{:02}/{:02}", now.wYear, now.wMonth, now.wDay),
                        12.0,
                        500,
                        184,
                    );
                }
            }
            if let Some(glyph) = glyph {
                canvas.glyph(center, 22.0, glyph);
            }
        }
        let drawn = canvas.present(
            self.hwnd,
            x,
            y,
            self.glass.as_ref().map(|glass| glass.pixels.as_slice()),
        );
        if drawn && show && unsafe { IsWindowVisible(self.hwnd) } == 0 {
            unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        }
        if show {
            unsafe {
                SetTimer(
                    self.hwnd,
                    TIMER_CLOCK,
                    ((60 - now.wSecond as u32) * 1000)
                        .saturating_sub(now.wMilliseconds as u32)
                        .max(100),
                    None,
                )
            };
        }
        drawn
    }

    fn handle(&mut self, message: &MSG) -> bool {
        let item_at = || {
            (
                message.lParam as i16 as i32,
                (message.lParam >> 16) as i16 as i32,
            )
        };
        match message.message {
            value if value == WM_APP + 15 => {
                // Poster fixture: render at the requested DPI, never scale captured pixels.
                self.scale = (message.wParam as f32 / 100.).clamp(1., 2.);
                self.band.bottom = message.lParam as i32;
                self.pins.clear();
                self.tasks.clear();
                self.refresh_windows();
                self.draw(true);
            }
            value if value == WM_APP + 14 => {
                // Block the render loop while the compositor includes the frozen glass frame.
                // This prevents desktop duplication from ever sampling the glass itself.
                unsafe {
                    SetWindowDisplayAffinity(self.hwnd, WDA_NONE);
                    DwmFlush();
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
                if let Ok(exe) = std::env::current_exe() {
                    let _ = Canvas::save_desktop_capture(&exe.with_extension("screenshot"));
                }
                if self.material == Material::LiquidGlass {
                    unsafe {
                        SetWindowDisplayAffinity(self.hwnd, WDA_EXCLUDEFROMCAPTURE);
                        DwmFlush();
                    }
                }
            }
            TRAY_STATE => {
                let popup =
                    unsafe { FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), null()) };
                let target = if unsafe { IsWindowVisible(popup) } != 0 {
                    std::f32::consts::PI
                } else {
                    0.
                };
                if target != self.tray_target {
                    self.tray_from = self.tray_angle;
                    self.tray_target = target;
                    self.tray_started = std::time::Instant::now();
                    unsafe {
                        SetTimer(self.hwnd, TIMER_TRAY_ANIMATION, 16, None);
                    }
                }
            }
            ATTENTION => {
                let hwnd = message.lParam as HWND;
                if message.wParam == 0x8006 && unsafe { IsWindow(hwnd) } != 0 && hwnd != self.active
                {
                    let mut count = 3u32;
                    unsafe {
                        SystemParametersInfoW(
                            SPI_GETFOREGROUNDFLASHCOUNT,
                            0,
                            (&raw mut count).cast(),
                            0,
                        );
                    }
                    self.attention.request(hwnd as usize, count);
                    unsafe {
                        SetTimer(self.hwnd, TIMER_ATTENTION, 500, None);
                    }
                } else {
                    self.attention.clear(hwnd as usize);
                }
                self.draw(true);
            }
            native_shell::FAILURE => {
                show_error("Explorer 的原生菜单或托盘入口暂不可用，请稍后重试。");
            }
            REFRESH => {
                if !self.refresh_pending {
                    self.refresh_pending = true;
                    unsafe { SetTimer(self.hwnd, TIMER_WINDOWS, 65, None) };
                }
            }
            FOCUS => {
                self.refresh_backdrop();
                unsafe { SetTimer(self.hwnd, TIMER_BACKDROP, 250, None) };
                if self.update_focus() {
                    self.draw(true);
                }
            }
            RESERVE => {
                self.refresh_backdrop();
                self.reserve(false);
                self.draw(true);
            }
            NATIVE_SHOW => shell::keep_native_hidden(false),
            EXPLORER => {
                self.reservation.shell_restarted();
                shell::keep_native_hidden(true);
                self.reserve(true);
                self.refresh_windows();
                self.draw(true);
                unsafe { SetTimer(self.hwnd, TIMER_EXPLORER, 800, None) };
            }
            WM_TIMER => match message.wParam {
                TIMER_GLASS => {
                    if let Some(glass) = &mut self.glass
                        && glass.update(self.hwnd, self.scale)
                        && let Some(canvas) = &mut self.canvas
                    {
                        let mut position = RECT::default();
                        unsafe {
                            GetWindowRect(self.hwnd, &mut position);
                        }
                        canvas.refresh_glass(&glass.pixels, self.hwnd, position.left, position.top);
                    }
                }
                TIMER_TRAY_ANIMATION => {
                    let t = (self.tray_started.elapsed().as_secs_f32() / 0.18).min(1.);
                    self.tray_angle = self.tray_from
                        + (self.tray_target - self.tray_from) * t * t * (3. - 2. * t);
                    if t >= 1. {
                        unsafe {
                            KillTimer(self.hwnd, TIMER_TRAY_ANIMATION);
                        }
                    }
                    self.draw(true);
                }
                TIMER_ATTENTION => {
                    self.attention.tick();
                    if !self.attention.animating() {
                        unsafe {
                            KillTimer(self.hwnd, TIMER_ATTENTION);
                        }
                    }
                    self.draw(true);
                }
                TIMER_WINDOWS => {
                    unsafe { KillTimer(self.hwnd, TIMER_WINDOWS) };
                    self.refresh_pending = false;
                    if self.refresh_windows() {
                        self.hover = None;
                        self.pressed = None;
                        self.draw(true);
                    }
                }
                TIMER_BACKDROP => {
                    unsafe { KillTimer(self.hwnd, TIMER_BACKDROP) };
                    self.refresh_backdrop();
                    self.draw(true);
                }
                TIMER_PREVIEW => {
                    unsafe {
                        KillTimer(self.hwnd, TIMER_PREVIEW);
                    }
                    self.show_preview();
                }
                TIMER_SYNC => {
                    shell::keep_native_hidden(false);
                    post(TRAY_STATE);
                    let input = shell::input_label();
                    let network = shell::network_kind().unwrap_or(self.network);
                    let changed = input != self.input_label || network != self.network;
                    self.network = network;
                    self.input_label = input;
                    if self.refresh_windows() || changed {
                        self.draw(true);
                    }
                }
                TIMER_CLOCK => {
                    self.draw(true);
                }
                TIMER_EXPLORER => {
                    unsafe { KillTimer(self.hwnd, TIMER_EXPLORER) };
                    shell::keep_native_hidden(true);
                    self.reserve(false);
                    self.draw(true);
                }
                _ => return false,
            },
            WM_MOUSEMOVE => {
                if !self.tracking {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    self.tracking = unsafe { TrackMouseEvent(&mut track) } != 0;
                }
                let (x, y) = item_at();
                if let Some(origin) = self.drag_origin {
                    self.dragging |= (origin.x - x).abs() > 6 || (origin.y - y).abs() > 6;
                    if self.dragging
                        && let (Some(Item::Pin(from)), Some(Item::Pin(to))) =
                            (self.pressed, self.hit(x, y))
                        && from != to
                    {
                        let pin = self.pins.remove(from);
                        self.pins.insert(to, pin);
                        self.pressed = Some(Item::Pin(to));
                        self.draw(true);
                    }
                }

                let hover = self.hit(x, y);
                if hover != self.hover {
                    self.hover = hover;
                    unsafe {
                        KillTimer(self.hwnd, TIMER_PREVIEW);
                        SetTimer(self.hwnd, TIMER_PREVIEW, 400, None);
                    }
                    self.draw(true);
                }
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.hover = None;
                self.pressed = None;
                self.drag_origin = None;
                self.dragging = false;
                self.draw(true);
            }
            WM_LBUTTONDOWN => {
                let (x, y) = item_at();
                self.pressed = self.hit(x, y);
                self.drag_origin = Some(POINT { x, y });
                self.dragging = false;
                self.draw(true);
            }
            WM_LBUTTONUP => {
                let (x, y) = item_at();
                let clicked = self.hit(x, y);
                self.drag_origin = None;
                if self.dragging {
                    self.dragging = false;
                    self.pressed = None;
                    if order::save(self.pins.iter().map(|pin| pin.path.as_path())).is_err() {
                        show_error("无法保存图标顺序，请检查便携目录写入权限。");
                    }
                    self.draw(true);
                    return true;
                }
                if self.pressed.take() == clicked
                    && let Some(item) = clicked
                {
                    self.click(item);
                }
                self.draw(true);
            }
            WM_DROPFILES => {
                let drop = message.wParam as HDROP;
                let count = unsafe { DragQueryFileW(drop, u32::MAX, null_mut(), 0) };
                let mut failed = false;
                for i in 0..count {
                    let len = unsafe { DragQueryFileW(drop, i, null_mut(), 0) };
                    let mut name = vec![0; len as usize + 1];
                    unsafe {
                        DragQueryFileW(drop, i, name.as_mut_ptr(), name.len() as u32);
                    }
                    let path =
                        std::path::PathBuf::from(String::from_utf16_lossy(&name[..len as usize]));
                    let extension = path.extension().unwrap_or_default().to_string_lossy();
                    if ["exe", "lnk", "url"]
                        .iter()
                        .any(|ext| extension.eq_ignore_ascii_case(ext))
                        && order::pin(&path).is_err()
                    {
                        failed = true;
                    }
                }
                unsafe {
                    DragFinish(drop);
                }
                if failed {
                    show_error("固定程序失败，请检查便携目录写入权限。");
                }
                self.refresh_windows();
                self.draw(true);
            }
            WM_MBUTTONUP => {
                let (x, y) = item_at();
                if let Some(item) = self.hit(x, y) {
                    match item {
                        Item::Pin(index) => shell::launch(
                            shell::wide(&self.pins[index].path.to_string_lossy()).as_ptr(),
                        ),
                        Item::Task(index) => shell::launch(
                            shell::wide(&shell::window_path(self.tasks[index].hwnd)).as_ptr(),
                        ),
                        _ => {}
                    }
                }
            }
            WM_RBUTTONUP => {
                self.hover = None;
                unsafe {
                    KillTimer(self.hwnd, TIMER_PREVIEW);
                }
                if let Some(preview) = &mut self.preview {
                    preview.hide();
                }
                let (x, y) = item_at();
                if let Some(Item::Volume) = self.hit(x, y) {
                    native_shell::tray_action(self.hwnd, "音量", true);
                } else if let Some(Item::Network) = self.hit(x, y) {
                    native_shell::tray_action(self.hwnd, "网络", true);
                } else if let Some(Item::Input) = self.hit(x, y) {
                    native_shell::tray_action(self.hwnd, "@input", true);
                } else if let Some(Item::Pin(index)) = self.hit(x, y) {
                    self.pin_menu(index);
                } else if let Some(Item::Task(index)) = self.hit(x, y) {
                    self.task_menu(index);
                } else {
                    self.settings_menu();
                }
                self.draw(true);
            }
            WM_HOTKEY if message.wParam == RESTORE_HOTKEY as usize => post(WM_CLOSE),
            _ => return false,
        }
        true
    }

    fn show_preview(&mut self) {
        let windows = match self.hover {
            Some(Item::Task(index)) => self.tasks.get(index).map(|task| task.windows.clone()),
            Some(Item::Pin(index)) => self.pins.get(index).map(|pin| pin.windows.clone()),
            _ => None,
        };
        let Some(windows) = windows else {
            if let Some(preview) = &mut self.preview {
                preview.hide();
            }
            return;
        };
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(self.hwnd, &mut rect);
        }
        let center = self
            .layout()
            .slots
            .iter()
            .find(|slot| Some(slot.item) == self.hover)
            .map(|slot| rect.left + ((slot.start + slot.width / 2.) * self.scale) as i32)
            .unwrap_or(rect.left);
        if let Some(preview) = &mut self.preview {
            preview.show(&windows, center, rect.top, self.scale, self.bounds);
        }
    }

    fn click(&mut self, item: Item) {
        if let Some(preview) = &mut self.preview {
            preview.hide();
        }
        match item {
            Item::Start => shell::native_shortcut(VK_LWIN),
            Item::Search => shell::toggle_search(),
            Item::Task(index) => {
                let windows = self.tasks[index].windows.clone();
                if windows.len() == 1 {
                    shell::activate(windows[0]);
                } else {
                    let titles: Vec<_> = windows
                        .iter()
                        .map(|hwnd| shell::window_title(*hwnd).replace('&', "&&"))
                        .collect();
                    let items: Vec<_> = titles
                        .iter()
                        .enumerate()
                        .map(|(i, title)| (i as u32 + 1, title.as_str(), windows[i] == self.active))
                        .collect();
                    let selected = self.popup(&items);
                    if selected > 0 {
                        shell::activate(windows[selected as usize - 1]);
                    }
                }
            }
            Item::More => self.more_menu(),
            Item::Tray => native_shell::tray_action(self.hwnd, "显示隐藏的图标", false),
            Item::Network => native_shell::tray_action(self.hwnd, "网络", false),
            Item::Volume => native_shell::tray_action(self.hwnd, "音量", false),
            Item::Input => native_shell::tray_action(self.hwnd, "@input", false),
            Item::Clock => shell::native_shortcut(b'N'.into()),
            Item::Pin(index) => self.pin_click(index),
        }
    }

    fn popup(&mut self, items: &[(u32, &str, bool)]) -> u32 {
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return 0;
        }
        for &(id, label, checked) in items {
            if id == 0 {
                unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, null()) };
            } else {
                let label = wide(label);
                let flags = MF_STRING | if checked { MF_CHECKED } else { 0 };
                unsafe { AppendMenuW(menu, flags, id as usize, label.as_ptr()) };
            }
        }
        let mut cursor = POINT::default();
        self.hover = None;
        self.pressed = None;
        unsafe {
            GetCursorPos(&mut cursor);
            let last = GetForegroundWindow();
            SetForegroundWindow(self.hwnd);
            let selected = TrackPopupMenu(
                menu,
                TPM_RIGHTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
                cursor.x,
                cursor.y,
                0,
                self.hwnd,
                null(),
            );
            PostMessageW(self.hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            if GetForegroundWindow() == self.hwnd && IsWindow(last) != 0 {
                SetForegroundWindow(last);
            }
            selected as u32
        }
    }

    fn settings_menu(&mut self) {
        let materials = [
            Material::Transparent,
            Material::Solid,
            Material::Acrylic,
            Material::LiquidGlass,
        ];
        let action = self.popup(&[
            (1, "透明", self.material == Material::Transparent),
            (2, "纯色", self.material == Material::Solid),
            (3, "原生亚克力", self.material == Material::Acrylic),
            (0, "", false),
            (4, "液态玻璃", self.material == Material::LiquidGlass),
            (5, "Windows 设置", false),
            (6, "退出并恢复 Windows 任务栏", false),
        ]);
        match action {
            1..=4 => self.material = materials[action as usize - 1],
            5 => shell::launch(w!("ms-settings:")),
            6 => post(WM_CLOSE),
            _ => {}
        }
    }

    fn pin_menu(&mut self, index: usize) {
        native_shell::app_context(self.hwnd, &self.pins[index].identity);
    }

    fn task_menu(&mut self, index: usize) {
        native_shell::window_context(self.hwnd, self.tasks[index].hwnd);
    }

    fn more_menu(&mut self) {
        let start = self.layout().visible_tasks;
        let hidden_pins: Vec<_> = self
            .pins
            .iter()
            .enumerate()
            .skip(start)
            .map(|(index, pin)| {
                (
                    index,
                    pin.path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                )
            })
            .collect();
        let windows: Vec<_> = self
            .tasks
            .iter()
            .skip(start.saturating_sub(self.pins.len()))
            .map(|task| (task.hwnd, shell::window_title(task.hwnd).replace('&', "&&")))
            .collect();
        let mut items: Vec<_> = hidden_pins
            .iter()
            .enumerate()
            .map(|(i, (_, title))| (i as u32 + 1, title.as_str(), false))
            .collect();
        items.extend(windows.iter().enumerate().map(|(i, (hwnd, title))| {
            (
                (i + hidden_pins.len()) as u32 + 1,
                title.as_str(),
                *hwnd == self.active,
            )
        }));
        let selected = self.popup(&items);
        if selected == 0 {
            return;
        }
        let index = selected as usize - 1;
        if let Some((pin, _)) = hidden_pins.get(index) {
            self.pin_click(*pin);
        } else if let Some((hwnd, _)) = windows.get(index - hidden_pins.len()) {
            shell::activate(*hwnd);
        }
    }

    fn pin_click(&mut self, index: usize) {
        let windows = self.pins[index].windows.clone();
        if windows.len() < 2 {
            if let Some(hwnd) = windows.first() {
                shell::activate(*hwnd);
            } else {
                shell::launch(shell::wide(&self.pins[index].path.to_string_lossy()).as_ptr());
            }
            return;
        }
        let titles: Vec<_> = windows
            .iter()
            .map(|hwnd| shell::window_title(*hwnd).replace('&', "&&"))
            .collect();
        let items: Vec<_> = titles
            .iter()
            .enumerate()
            .map(|(i, title)| (i as u32 + 1, title.as_str(), windows[i] == self.active))
            .collect();
        let selected = self.popup(&items);
        if selected > 0 {
            shell::activate(windows[selected as usize - 1]);
        }
    }
}
