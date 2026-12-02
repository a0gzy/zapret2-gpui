//! Program icons for the per-app split page, read from the executables
//! through the Windows shell and converted to RGBA for egui textures.

/// 32x32 RGBA icon of an executable, if the shell can provide one.
#[cfg(windows)]
pub fn exe_icon(path: &str) -> Option<(usize, Vec<u8>)> {
    use std::os::windows::ffi::OsStrExt;

    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS,
    };
    use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
    use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};

    let wide: Vec<u16> = std::ffi::OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let mut info = SHFILEINFOW::default();
        let ok = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if ok == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let icon = info.hIcon;
        let mut icon_info = ICONINFO::default();
        let result = (|| {
            GetIconInfo(icon, &mut icon_info).ok()?;
            let size = 32usize;
            let hdc = GetDC(None);
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size as i32,
                    biHeight: -(size as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut color = vec![0u8; size * size * 4];
            let lines = GetDIBits(
                hdc,
                icon_info.hbmColor,
                0,
                size as u32,
                Some(color.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            let mut mask = vec![0u8; size * size * 4];
            let mut mask_bmi = bmi;
            let mask_lines = GetDIBits(
                hdc,
                icon_info.hbmMask,
                0,
                size as u32,
                Some(mask.as_mut_ptr().cast()),
                &mut mask_bmi,
                DIB_RGB_COLORS,
            );
            ReleaseDC(None, hdc);
            if lines == 0 {
                return None;
            }
            // BGRA -> RGBA. Old icons carry no alpha: take it from the mask.
            let has_alpha = color.chunks(4).any(|px| px[3] != 0);
            let mut rgba = Vec::with_capacity(size * size * 4);
            for (i, px) in color.chunks(4).enumerate() {
                let alpha = if has_alpha {
                    px[3]
                } else if mask_lines != 0 && mask[i * 4] == 0 {
                    255
                } else if mask_lines == 0 {
                    255
                } else {
                    0
                };
                rgba.extend_from_slice(&[px[2], px[1], px[0], alpha]);
            }
            Some((size, rgba))
        })();
        if !icon_info.hbmColor.is_invalid() {
            let _ = DeleteObject(icon_info.hbmColor);
        }
        if !icon_info.hbmMask.is_invalid() {
            let _ = DeleteObject(icon_info.hbmMask);
        }
        let _ = DestroyIcon(icon);
        result
    }
}

#[cfg(not(windows))]
pub fn exe_icon(_path: &str) -> Option<(usize, Vec<u8>)> {
    None
}
