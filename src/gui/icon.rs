//! アイコン（タスクトレイ・会話窓）。アバターの素材があれば、先頭のキャラの顔から作る。

use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, GetDC, ReleaseDC,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, HICON, ICONINFO, IDI_APPLICATION, LoadIconW,
};

/// 乗算済み BGRA（`size` 四方）から HICON を作る。失敗したら Windows の既定のアイコン。
pub fn from_premultiplied(px: Option<&[u32]>, size: u32) -> HICON {
    let fallback = || unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) };
    let Some(px) = px.filter(|p| p.len() == (size * size) as usize) else {
        return fallback();
    };
    // SAFETY: DIB と単色マスクを作り、アイコンにしたら両方消す（アイコンは中身を複製して持つ）。
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let screen = GetDC(std::ptr::null_mut());
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(
            screen,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        ReleaseDC(std::ptr::null_mut(), screen);
        if color.is_null() || bits.is_null() {
            return fallback();
        }
        // アイコンは乗算前のアルファで持つ
        let dst = std::slice::from_raw_parts_mut(bits as *mut u32, px.len());
        for (d, &s) in dst.iter_mut().zip(px) {
            let a = s >> 24;
            *d = if a == 0 {
                0
            } else {
                let un = |sh: u32| (((s >> sh) & 0xFF) * 255 / a).min(255) << sh;
                (a << 24) | un(16) | un(8) | un(0)
            };
        }
        let mask_bits = vec![0u8; (size.div_ceil(16) * 2 * size) as usize];
        let mask = CreateBitmap(
            size as i32,
            size as i32,
            1,
            1,
            mask_bits.as_ptr() as *const _,
        );
        let ii = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&ii);
        DeleteObject(color);
        DeleteObject(mask);
        if icon.is_null() { fallback() } else { icon }
    }
}
