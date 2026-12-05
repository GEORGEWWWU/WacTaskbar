use std::path::PathBuf;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{SHGetNameFromIDList, SIGDN_DESKTOPABSOLUTEPARSING};
use windows_sys::Win32::System::Registry::*;
use windows_sys::w;

// Taskband's Favorites format is internal to Explorer. Validate every record and
// every SHITEMID before passing an aligned PIDL to the Shell parser.
fn records(data: &[u8]) -> Result<Vec<&[u8]>, ()> {
    let mut offset = 0;
    let mut result = Vec::new();
    while offset < data.len() {
        if data.len() - offset == 1 {
            break;
        }
        let header = data.get(offset..offset + 5).ok_or(())?;
        if header[0] != 0 {
            return Err(());
        }
        let length = u32::from_le_bytes(header[1..5].try_into().map_err(|_| ())?) as usize;
        let start = offset.checked_add(5).ok_or(())?;
        let end = start.checked_add(length).ok_or(())?;
        let record = data.get(start..end).ok_or(())?;
        let mut item = 0;
        loop {
            let size = record.get(item..item + 2).ok_or(())?;
            let size = u16::from_le_bytes(size.try_into().map_err(|_| ())?) as usize;
            if size == 0 {
                if item + 2 != record.len() {
                    return Err(());
                }
                break;
            }
            if size < 2 {
                return Err(());
            }
            item = item.checked_add(size).ok_or(())?;
            if item >= record.len() {
                return Err(());
            }
        }
        result.push(record);
        offset = end;
    }
    Ok(result)
}

pub fn pinned() -> Result<Vec<PathBuf>, ()> {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband");
    let mut length = 0;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("Favorites"),
            RRF_RT_REG_BINARY,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut length,
        )
    };
    if status != 0 || length > 4 * 1024 * 1024 {
        return Err(());
    }
    let mut data = vec![0u8; length as usize];
    if unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("Favorites"),
            RRF_RT_REG_BINARY,
            std::ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut length,
        )
    } != 0
    {
        return Err(());
    }
    data.truncate(length as usize);
    let mut paths = Vec::new();
    for record in records(&data)? {
        let aligned: Vec<u16> = record
            .chunks(2)
            .map(|part| u16::from_le_bytes([part[0], *part.get(1).unwrap_or(&0)]))
            .collect();
        unsafe {
            let name = SHGetNameFromIDList(aligned.as_ptr().cast(), SIGDN_DESKTOPABSOLUTEPARSING)
                .map_err(|_| ())?;
            let parsed = name.to_string();
            CoTaskMemFree(Some(name.0.cast()));
            let mut name = parsed.map_err(|_| ())?;
            if !name.contains('\\') && name.contains('!') {
                name = format!("shell:AppsFolder\\{name}");
            }
            paths.push(PathBuf::from(name));
        }
    }
    for local in crate::order::local() {
        if !paths.contains(&local) {
            paths.push(local);
        }
    }
    crate::order::apply(&mut paths);
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::records;
    fn record(value: u8) -> Vec<u8> {
        vec![0, 6, 0, 0, 0, 4, 0, value, 0, 0, 0]
    }
    #[test]
    fn preserves_record_order_and_supports_unaligned_items() {
        let mut data = record(9);
        data.extend(record(3));
        data.push(255);
        let decoded = records(&data).unwrap();
        assert_eq!(decoded[0][2], 9);
        assert_eq!(decoded[1][2], 3);
    }
    #[test]
    fn rejects_truncated_and_invalid_pidl_records() {
        let mut data = record(9);
        data.pop();
        assert!(records(&data).is_err());
        assert!(records(&[0, 255, 255, 255, 255]).is_err());
        assert!(records(&[0, 2, 0, 0, 0, 1, 0]).is_err());
    }
}
