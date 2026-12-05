fn main() {
    compile_hlsl_shader(
        std::path::Path::new("src/glass/liquid_glass.hlsl"),
        "vs_glass",
        "vs_5_0",
        &std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("liquid_glass_vs.cso"),
    );
    compile_hlsl_shader(
        std::path::Path::new("src/glass/liquid_glass.hlsl"),
        "fs_glass",
        "ps_5_0",
        &std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("liquid_glass_ps.cso"),
    );
    println!("cargo:rerun-if-changed=src/glass/liquid_glass.hlsl");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/WacTaskbar.ico");
    println!("cargo:rerun-if-changed=app.rc");
    let resource = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("icon.res");
    let kit_root = std::path::PathBuf::from(
        std::env::var_os("ProgramFiles(x86)").unwrap_or_else(|| "C:/Program Files (x86)".into()),
    )
    .join("Windows Kits/10/bin");
    let mut versions: Vec<_> = std::fs::read_dir(kit_root)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    versions.sort();
    let compiler = versions
        .into_iter()
        .rev()
        .map(|path| path.join("x64/rc.exe"))
        .find(|path| path.is_file())
        .unwrap_or_else(|| "rc.exe".into());
    let status = std::process::Command::new(compiler)
        .arg("/nologo")
        .arg("/fo")
        .arg(&resource)
        .arg("app.rc")
        .status()
        .expect("Windows SDK resource compiler");
    assert!(status.success(), "icon resource compilation failed");
    println!("cargo:rustc-link-arg={}", resource.display());
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("app.manifest");
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
}

use std::fs;
use std::path::Path;
#[repr(C)]
struct D3DBlobVtbl {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut D3DBlob) -> u32,
    get_buffer_pointer: unsafe extern "system" fn(*mut D3DBlob) -> *const core::ffi::c_void,
    get_buffer_size: unsafe extern "system" fn(*mut D3DBlob) -> usize,
}

#[repr(C)]
struct D3DBlob {
    vtbl: *const D3DBlobVtbl,
}

#[link(name = "d3dcompiler")]
unsafe extern "system" {
    fn D3DCompile(
        p_src_data: *const core::ffi::c_void,
        src_data_size: usize,
        p_source_name: *const u8,
        p_defines: *const core::ffi::c_void,
        p_include: *const core::ffi::c_void,
        p_entrypoint: *const u8,
        p_target: *const u8,
        flags1: u32,
        flags2: u32,
        pp_code: *mut *mut D3DBlob,
        pp_error_msgs: *mut *mut D3DBlob,
    ) -> i32;
}

fn compile_hlsl_shader(src_path: &Path, entry: &str, target: &str, out_path: &Path) {
    let source = fs::read(src_path).expect("failed to read HLSL shader source");
    let src_name = format!("{}\0", src_path.display());
    let entry_c = format!("{entry}\0");
    let target_c = format!("{target}\0");
    let mut code: *mut D3DBlob = core::ptr::null_mut();
    let mut errors: *mut D3DBlob = core::ptr::null_mut();
    // D3DCOMPILE_OPTIMIZATION_LEVEL3 = 1 << 15
    const D3DCOMPILE_OPT3: u32 = 1 << 15;
    let hr = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            src_name.as_ptr(),
            core::ptr::null(),
            core::ptr::null(),
            entry_c.as_ptr(),
            target_c.as_ptr(),
            D3DCOMPILE_OPT3,
            0,
            &mut code,
            &mut errors,
        )
    };
    if hr < 0 {
        let msg = if !errors.is_null() {
            unsafe {
                let ptr = ((*(*errors).vtbl).get_buffer_pointer)(errors).cast::<u8>();
                let len = ((*(*errors).vtbl).get_buffer_size)(errors);
                let text =
                    String::from_utf8_lossy(core::slice::from_raw_parts(ptr, len)).into_owned();
                ((*(*errors).vtbl).release)(errors);
                text
            }
        } else {
            format!("HRESULT 0x{:08X}", hr as u32)
        };
        if !code.is_null() {
            unsafe {
                ((*(*code).vtbl).release)(code);
            }
        }
        panic!("HLSL compile failed for {entry} ({target}): {msg}");
    }
    if !errors.is_null() {
        unsafe {
            ((*(*errors).vtbl).release)(errors);
        }
    }
    assert!(
        !code.is_null(),
        "D3DCompile succeeded without bytecode blob"
    );
    let bytes = unsafe {
        let ptr = ((*(*code).vtbl).get_buffer_pointer)(code).cast::<u8>();
        let len = ((*(*code).vtbl).get_buffer_size)(code);
        let slice = core::slice::from_raw_parts(ptr, len).to_vec();
        ((*(*code).vtbl).release)(code);
        slice
    };
    fs::write(out_path, bytes).expect("failed to write compiled shader .cso");
}
