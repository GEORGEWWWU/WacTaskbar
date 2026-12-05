use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Accessibility::*;
use windows::core::{Interface, Result};

// Windows 8+ AppResolver ABI. Interface identifiers and method order are
// described at https://gist.github.com/m417z/451dfc2dad88d7ba88ed1814779a26b4
// Resolve inside the short-lived helper, including implicit desktop AppIDs.
windows::core::define_interface!(
    AppResolver,
    AppResolverVtbl,
    0xde25675a_72de_44b4_9373_05170450c140
);
#[repr(C)]
pub struct AppResolverVtbl {
    base: windows::core::IUnknown_Vtbl,
    shortcut: usize,
    shortcut_object: usize,
    window: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        HWND,
        *mut windows::core::PWSTR,
        *mut i32,
        *mut i32,
        *mut i32,
    ) -> windows::core::HRESULT,
}

fn resolve_window(hwnd: usize) -> Result<String> {
    unsafe {
        let clsid = windows::core::GUID::from_u128(0x660b90c8_73a9_4b58_8cae_355b7f55341b);
        let resolver: AppResolver =
            CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER | CLSCTX_INPROC_HANDLER)?;
        let mut text = windows::core::PWSTR::null();
        (resolver.vtable().window)(
            resolver.as_raw(),
            HWND(hwnd as _),
            &mut text,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
        .ok()?;
        if text.is_null() {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                0x80004005u32 as i32,
            )));
        }
        let result = text.to_string();
        CoTaskMemFree(Some(text.0.cast()));
        Ok(result?)
    }
}

pub const FAILURE: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 10;

pub fn native_elements() -> Result<Vec<(String, String, IUIAutomationElement)>> {
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        unsafe extern "system" fn collect(hwnd: *mut core::ffi::c_void, context: isize) -> i32 {
            let mut class = [0; 128];
            let length = unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW(
                    hwnd,
                    class.as_mut_ptr(),
                    128,
                )
            };
            if String::from_utf16_lossy(&class[..length as usize])
                == "Windows.UI.Input.InputSite.WindowClass"
            {
                unsafe {
                    (&mut *(context as *mut Vec<HWND>)).push(HWND(hwnd));
                }
            }
            1
        }
        let mut roots: Vec<HWND> = Vec::new();
        windows_sys::Win32::UI::WindowsAndMessaging::EnumChildWindows(
            crate::shell::primary_taskbar(),
            Some(collect),
            (&raw mut roots) as isize,
        );
        let condition = automation.CreateTrueCondition()?;
        let mut result = Vec::new();
        for hwnd in roots {
            let root = automation.ElementFromHandle(hwnd)?;
            let elements = root.FindAll(TreeScope_Subtree, &condition)?;
            for index in 0..elements.Length()? {
                let element = elements.GetElement(index)?;
                let name = element
                    .CurrentName()
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                let id = element
                    .CurrentAutomationId()
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                if !result
                    .iter()
                    .any(|(old_name, old_id, _)| old_name == &name && old_id == &id)
                {
                    result.push((name, id, element));
                }
            }
        }
        Ok(result)
    }
}

fn invoke(element: &IUIAutomationElement) -> Result<()> {
    unsafe {
        if let Ok(pattern) = element.GetCurrentPattern(UIA_InvokePatternId) {
            return pattern.cast::<IUIAutomationInvokePattern>()?.Invoke();
        }
        if let Ok(pattern) = element.GetCurrentPattern(UIA_TogglePatternId) {
            return pattern.cast::<IUIAutomationTogglePattern>()?.Toggle();
        }
        element
            .GetCurrentPattern(UIA_LegacyIAccessiblePatternId)?
            .cast::<IUIAutomationLegacyIAccessiblePattern>()?
            .DoDefaultAction()
    }
}

fn dispatch(dock: usize, target: String, context: bool, by_name: bool) {
    use std::os::windows::process::CommandExt;
    let result = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .args([
                "--native-shell",
                &dock.to_string(),
                &target,
                if context { "context" } else { "invoke" },
                if by_name { "name" } else { "identity" },
            ])
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
            .spawn()
    });
    match result {
        Ok(mut child) => {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(child.id());
            }
            std::thread::spawn(move || {
                if !child.wait().is_ok_and(|status| status.success()) {
                    unsafe {
                        windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                            dock as _, FAILURE, 0, 0,
                        );
                    }
                }
            });
        }
        Err(_) => unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(dock as _, FAILURE, 0, 0);
        },
    }
}

pub fn run_helper(dock: usize, target: &str, context: bool, by_name: bool) {
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| -> Result<()> {
            let resolved;
            let target = if !by_name && target.starts_with("@window:") {
                let hwnd = target
                    .trim_start_matches("@window:")
                    .parse::<usize>()
                    .map_err(|_| {
                        windows::core::Error::from_hresult(windows::core::HRESULT(
                            0x80070057u32 as i32,
                        ))
                    })?;
                resolved = resolve_window(hwnd)?;
                resolved.as_str()
            } else {
                target
            };
            let elements = native_elements()?;
            let found = elements
                .into_iter()
                .find(|(name, id, _)| {
                    if by_name {
                        if target == "@input" {
                            name.contains("切换输入法")
                                || name.to_lowercase().contains("input indicator")
                        } else {
                            name == target || name.starts_with(&format!("{target} "))
                        }
                    } else {
                        id.strip_prefix("Appid: ")
                            .is_some_and(|id| id.eq_ignore_ascii_case(target))
                    }
                })
                .ok_or_else(|| {
                    windows::core::Error::from_hresult(windows::core::HRESULT(0x80070490u32 as i32))
                })?;
            if context {
                found.2.cast::<IUIAutomationElement3>()?.ShowContextMenu()
            } else {
                invoke(&found.2)
            }
        })();
        if result.is_err() {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(dock as _, FAILURE, 0, 0);
        }
        if initialized {
            CoUninitialize();
        }
    }
}

pub fn app_context(dock: windows_sys::Win32::Foundation::HWND, key: &str) {
    let id = key
        .strip_prefix("appid:")
        .or_else(|| key.strip_prefix("exe:"))
        .unwrap_or(key);
    let id = if id.to_lowercase().ends_with("\\explorer.exe") {
        "Microsoft.Windows.Explorer"
    } else {
        id
    };
    dispatch(dock as usize, id.to_string(), true, false);
}

pub fn window_context(
    dock: windows_sys::Win32::Foundation::HWND,
    source: windows_sys::Win32::Foundation::HWND,
) {
    dispatch(
        dock as usize,
        format!("@window:{}", source as usize),
        true,
        false,
    );
}

pub fn tray_action(dock: windows_sys::Win32::Foundation::HWND, name: &str, context: bool) {
    dispatch(dock as usize, name.to_string(), context, true);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore]
    fn inspect_explorer_elements() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        for (name, id, _) in native_elements().unwrap() {
            println!("{id:?} {name:?}");
        }
    }
    #[test]
    #[ignore]
    fn show_native_steam_menu() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let (_, _, element) = native_elements()
            .unwrap()
            .into_iter()
            .find(|(_, id, _)| id == "Appid: Valve.Steam.Client")
            .unwrap();
        let peer: IUIAutomationElement3 = element.cast().unwrap();
        unsafe {
            peer.ShowContextMenu().unwrap();
        }
    }
    #[test]
    #[ignore]
    fn show_native_volume_panel() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let (_, _, element) = native_elements()
            .unwrap()
            .into_iter()
            .find(|(name, _, _)| name.starts_with("音量 "))
            .unwrap();
        invoke(&element).unwrap();
    }
    #[test]
    #[ignore]
    fn show_native_input_panel() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let (_, _, element) = native_elements()
            .unwrap()
            .into_iter()
            .find(|(name, _, _)| name.contains("切换输入法"))
            .unwrap();
        invoke(&element).unwrap();
    }
    #[test]
    #[ignore]
    fn show_native_tray_overflow() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let (_, _, element) = native_elements()
            .unwrap()
            .into_iter()
            .find(|(name, _, _)| name == "显示隐藏的图标")
            .unwrap();
        invoke(&element).unwrap();
    }
}
#[cfg(test)]
#[test]
#[ignore]
fn resolve_explorer_context_identity() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let window = crate::shell::task_windows()
        .into_iter()
        .find(|hwnd| {
            crate::shell::window_path(*hwnd)
                .to_lowercase()
                .ends_with("explorer.exe")
        })
        .expect("open an Explorer window for this integration test");
    let identity = resolve_window(window as usize).unwrap();
    assert!(native_elements().unwrap().iter().any(|(_, id, _)| {
        id.strip_prefix("Appid: ")
            .is_some_and(|id| id.eq_ignore_ascii_case(&identity))
    }));
    println!("Resolved Explorer identity={identity}");
}
#[cfg(test)]
#[test]
#[ignore]
fn inspect_tray_toggle() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let (_, _, element) = native_elements()
        .unwrap()
        .into_iter()
        .find(|(name, _, _)| name == "显示隐藏的图标")
        .unwrap();
    for open in [false, true] {
        if open {
            invoke(&element).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        println!("open={open} name={:?}", unsafe { element.CurrentName() });
        for id in [
            UIA_TogglePatternId,
            UIA_ExpandCollapsePatternId,
            UIA_LegacyIAccessiblePatternId,
        ] {
            if let Ok(p) = unsafe { element.GetCurrentPattern(id) } {
                if let Ok(p) = p.cast::<IUIAutomationTogglePattern>() {
                    println!("toggle={:?}", unsafe { p.CurrentToggleState() });
                }
                if let Ok(p) = p.cast::<IUIAutomationExpandCollapsePattern>() {
                    println!("expand={:?}", unsafe { p.CurrentExpandCollapseState() });
                }
                if let Ok(p) = p.cast::<IUIAutomationLegacyIAccessiblePattern>() {
                    println!("legacy={:?}", unsafe { p.CurrentState() });
                }
            }
        }
        for class in [
            windows_sys::w!("TopLevelWindowForOverflowXamlIsland"),
            windows_sys::w!("NotifyIconOverflowWindow"),
        ] {
            let h = unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW(class, std::ptr::null())
            };
            println!("popup={h:p} visible={}", unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(h)
            });
        }
    }
}
