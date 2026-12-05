use crate::shell::{self, wide};
use std::path::Path;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::PropertiesSystem::*;
use windows::Win32::UI::Shell::*;
use windows::core::{GUID, PCWSTR};

const APP_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
    pid: 5,
};

fn property(store: IPropertyStore) -> Option<String> {
    unsafe {
        let value = store.GetValue(&APP_ID).ok()?;
        let text = PropVariantToStringAlloc(&value).ok()?;
        let result = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        result.filter(|text| !text.is_empty())
    }
}

pub fn app_id(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<String> {
    unsafe {
        SHGetPropertyStoreForWindow::<_, IPropertyStore>(HWND(hwnd))
            .ok()
            .and_then(property)
            .or_else(|| package_id(hwnd))
    }
}

pub fn shortcut_id(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    if let Some(id) = text.strip_prefix("shell:AppsFolder\\") {
        return Some(id.to_string());
    }
    let name = wide(&text);
    unsafe {
        SHGetPropertyStoreFromParsingName::<_, _, IPropertyStore>(
            PCWSTR(name.as_ptr()),
            None,
            GPS_DEFAULT,
        )
        .ok()
        .and_then(property)
    }
}

pub fn window_key(hwnd: windows_sys::Win32::Foundation::HWND) -> String {
    if let Some(id) = app_id(hwnd) {
        return format!("appid:{}", id.to_lowercase());
    }
    let path = shell::window_path(hwnd);
    if path.is_empty() || path.to_lowercase().ends_with("applicationframehost.exe") {
        format!("window:{hwnd:p}")
    } else {
        format!("exe:{}", path.to_lowercase())
    }
}

pub fn shortcut_key(path: &Path) -> String {
    shortcut_id(path)
        .map(|id| format!("appid:{}", id.to_lowercase()))
        .unwrap_or_else(|| format!("exe:{}", shell::shortcut_target(path).to_lowercase()))
}

pub fn recent(app_id: &str) -> Vec<(String, String)> {
    unsafe {
        let result = (|| -> windows::core::Result<Vec<(String, String)>> {
            let lists: IApplicationDocumentLists =
                CoCreateInstance(&ApplicationDocumentLists, None, CLSCTX_INPROC_SERVER)?;
            lists.SetAppID(PCWSTR(wide(app_id).as_ptr()))?;
            let array: Common::IObjectArray = lists.GetList(ADLT_RECENT, 12)?;
            let mut items = Vec::new();
            for index in 0..array.GetCount()? {
                if let Ok(item) = array.GetAt::<IShellItem>(index) {
                    let name = item.GetDisplayName(SIGDN_NORMALDISPLAY)?;
                    let path = item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)?;
                    let strings = (name.to_string(), path.to_string());
                    CoTaskMemFree(Some(name.0.cast()));
                    CoTaskMemFree(Some(path.0.cast()));
                    if let (Ok(name), Ok(path)) = strings {
                        items.push((name, path));
                    }
                }
            }
            Ok(items)
        })();
        result.unwrap_or_default()
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetApplicationUserModelId(
        process: *mut std::ffi::c_void,
        length: *mut u32,
        id: *mut u16,
    ) -> i32;
}

fn package_id(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<String> {
    use windows_sys::Win32::System::Threading::*;
    let mut pid = 0;
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd, &mut pid);
    }
    let process = crate::shell::Handle::new(unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid)
    })?;
    let mut length = 0;
    unsafe {
        GetApplicationUserModelId(process.0, &mut length, std::ptr::null_mut());
    }
    if length == 0 || length > 32768 {
        return None;
    }
    let mut buffer = vec![0u16; length as usize];
    if unsafe { GetApplicationUserModelId(process.0, &mut length, buffer.as_mut_ptr()) } != 0 {
        return None;
    }
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_ids_separate_windows_owned_by_the_same_process() {
        use windows::Win32::System::Com::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let create = || {
                CreateWindowExW(
                    0,
                    windows_sys::w!("STATIC"),
                    windows_sys::w!("identity regression"),
                    0,
                    0,
                    0,
                    1,
                    1,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            let a = create();
            let b = create();
            assert!(!a.is_null() && !b.is_null());
            let first: IPropertyStore = SHGetPropertyStoreForWindow(HWND(a)).unwrap();
            let second: IPropertyStore = SHGetPropertyStoreForWindow(HWND(b)).unwrap();
            first
                .SetValue(
                    &APP_ID,
                    &windows::core::PROPVARIANT::from("WacTaskbar.Test.First"),
                )
                .unwrap();
            second
                .SetValue(
                    &APP_ID,
                    &windows::core::PROPVARIANT::from("WacTaskbar.Test.Second"),
                )
                .unwrap();
            let first_key = window_key(a);
            let second_key = window_key(b);
            DestroyWindow(a);
            DestroyWindow(b);
            assert_eq!(first_key, "appid:wactaskbar.test.first");
            assert_eq!(second_key, "appid:wactaskbar.test.second");
            assert_ne!(first_key, second_key);
        }
    }
}
