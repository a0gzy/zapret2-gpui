//! Stand-in for `fxc.exe` from the Windows SDK.
//!
//! gpui compiles its HLSL shaders with `fxc.exe` in release builds. The
//! SDK is a multi-gigabyte install; the compiler itself is
//! `d3dcompiler_47.dll`, which ships with Windows. This tool takes the
//! `fxc` command line gpui uses and calls the DLL directly:
//!
//! ```text
//! fxc /T <profile> /E <entry> /Fh <out.h> /Vn <name> /O3 <file.hlsl>
//! ```
//!
//! and writes the same C header (`const BYTE <name>[] = { ... };`).
//! Point `GPUI_FXC_PATH` at the built `fxc.exe`.

#[cfg(windows)]
mod imp {
    use std::ffi::{c_void, CString};
    use std::fmt::Write as _;
    use std::os::windows::ffi::OsStrExt;

    #[repr(C)]
    struct Blob {
        vtbl: *const BlobVtbl,
    }

    #[repr(C)]
    struct BlobVtbl {
        query_interface: usize,
        add_ref: usize,
        release: unsafe extern "system" fn(*mut Blob) -> u32,
        get_buffer_pointer: unsafe extern "system" fn(*mut Blob) -> *mut c_void,
        get_buffer_size: unsafe extern "system" fn(*mut Blob) -> usize,
    }

    #[link(name = "d3dcompiler_47", kind = "raw-dylib")]
    extern "system" {
        fn D3DCompileFromFile(
            file_name: *const u16,
            defines: *const c_void,
            include: *const c_void,
            entry_point: *const u8,
            target: *const u8,
            flags1: u32,
            flags2: u32,
            code: *mut *mut Blob,
            errors: *mut *mut Blob,
        ) -> i32;
    }

    /// `D3D_COMPILE_STANDARD_FILE_INCLUDE`: resolve `#include` relative to
    /// the source file.
    const STANDARD_FILE_INCLUDE: *const c_void = 1 as *const c_void;

    const OPTIMIZATION_FLAGS: [(&str, u32); 5] = [
        ("/Od", 1 << 2),
        ("/O0", 1 << 14),
        ("/O1", 0),
        ("/O2", (1 << 14) | (1 << 15)),
        ("/O3", 1 << 15),
    ];

    unsafe fn blob_bytes(blob: *mut Blob) -> Vec<u8> {
        let vtbl = &*(*blob).vtbl;
        let ptr = (vtbl.get_buffer_pointer)(blob) as *const u8;
        let len = (vtbl.get_buffer_size)(blob);
        let bytes = std::slice::from_raw_parts(ptr, len).to_vec();
        (vtbl.release)(blob);
        bytes
    }

    pub fn run(args: &[String]) -> Result<(), String> {
        let mut target = None;
        let mut entry = None;
        let mut header = None;
        let mut name = None;
        let mut source = None;
        let mut flags = 0u32;
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let mut value = |what: &str| {
                it.next()
                    .cloned()
                    .ok_or_else(|| format!("{arg} needs a value ({what})"))
            };
            match arg.as_str() {
                "/T" => target = Some(value("profile")?),
                "/E" => entry = Some(value("entry point")?),
                "/Fh" => header = Some(value("header path")?),
                "/Vn" => name = Some(value("variable name")?),
                "/nologo" => {}
                other => {
                    if let Some((_, bits)) = OPTIMIZATION_FLAGS.iter().find(|(f, _)| *f == other) {
                        flags |= bits;
                    } else if other.starts_with('/') && !std::path::Path::new(other).exists() {
                        return Err(format!("unsupported option: {other}"));
                    } else {
                        source = Some(other.to_owned());
                    }
                }
            }
        }
        let target = target.ok_or("missing /T <profile>")?;
        let entry = entry.ok_or("missing /E <entry point>")?;
        let header = header.ok_or("missing /Fh <header path>")?;
        let name = name.ok_or("missing /Vn <variable name>")?;
        let source = source.ok_or("missing the source file")?;

        let wide: Vec<u16> = std::ffi::OsStr::new(&source)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let entry_c = CString::new(entry.clone()).map_err(|e| e.to_string())?;
        let target_c = CString::new(target).map_err(|e| e.to_string())?;
        let mut code: *mut Blob = std::ptr::null_mut();
        let mut errors: *mut Blob = std::ptr::null_mut();
        let hr = unsafe {
            D3DCompileFromFile(
                wide.as_ptr(),
                std::ptr::null(),
                STANDARD_FILE_INCLUDE,
                entry_c.as_ptr().cast(),
                target_c.as_ptr().cast(),
                flags,
                0,
                &mut code,
                &mut errors,
            )
        };
        let messages = if errors.is_null() {
            String::new()
        } else {
            String::from_utf8_lossy(&unsafe { blob_bytes(errors) }).into_owned()
        };
        if hr < 0 || code.is_null() {
            return Err(format!(
                "compilation of {entry} in {source} failed (0x{:08x})\n{messages}",
                hr as u32
            ));
        }
        if !messages.trim().is_empty() {
            eprint!("{messages}");
        }
        let bytes = unsafe { blob_bytes(code) };

        let mut out = String::with_capacity(bytes.len() * 6 + 64);
        let _ = writeln!(out, "const BYTE {name}[] =\n{{");
        for chunk in bytes.chunks(6) {
            let line: Vec<String> = chunk.iter().map(|b| format!("{b:>6}")).collect();
            let _ = writeln!(out, "{},", line.join(","));
        }
        // No trailing comma before the brace, as in fxc output.
        let trimmed = out.trim_end().trim_end_matches(',').to_owned();
        std::fs::write(&header, format!("{trimmed}\n}};\n"))
            .map_err(|e| format!("cannot write {header}: {e}"))
    }
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(error) = imp::run(&args) {
        eprintln!("fxc-shim: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("fxc-shim: Windows only");
    std::process::exit(1);
}
