use std::io;
use std::path::{Path, PathBuf};

fn state_file() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_extension("layout"))
}

pub fn apply(paths: &mut [PathBuf]) {
    let text = state_file()
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let order: Vec<_> = text.lines().collect();
    // Stable sorting preserves Explorer order for items without a local override.
    paths.sort_by_key(|path| {
        order
            .iter()
            .position(|line| Path::new(line) == path)
            .unwrap_or(usize::MAX)
    });
}

pub fn save<'a>(paths: impl Iterator<Item = &'a Path>) -> io::Result<()> {
    let mut text = String::new();
    for path in paths {
        text.push_str(&path.to_string_lossy());
        text.push('\n');
    }
    let destination = state_file()?;
    let temporary = destination.with_extension("layout.tmp");
    std::fs::write(&temporary, text)?;
    std::fs::rename(temporary, destination)
}

pub fn folder() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_extension("pins"))
}

pub fn local() -> Vec<PathBuf> {
    folder()
        .ok()
        .and_then(|path| std::fs::read_dir(path).ok())
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "lnk"))
        .collect()
}

pub fn pin(path: &Path) -> windows::core::Result<()> {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::*;
    use windows::core::{Interface, PCWSTR};
    let folder = folder().map_err(|_| windows::core::Error::from_win32())?;
    std::fs::create_dir_all(&folder).map_err(|_| windows::core::Error::from_win32())?;
    let name = path.file_stem().unwrap_or_default();
    let mut destination = folder.join(name);
    destination.set_extension("lnk");
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
    {
        std::fs::copy(path, destination).map_err(|_| windows::core::Error::from_win32())?;
    } else {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let target = crate::shell::wide(&path.to_string_lossy());
            link.SetPath(PCWSTR(target.as_ptr()))?;
            if let Some(parent) = path.parent() {
                link.SetWorkingDirectory(PCWSTR(
                    crate::shell::wide(&parent.to_string_lossy()).as_ptr(),
                ))?;
            }
            let file: IPersistFile = link.cast()?;
            file.Save(
                PCWSTR(crate::shell::wide(&destination.to_string_lossy()).as_ptr()),
                true,
            )?;
        }
    }
    Ok(())
}
