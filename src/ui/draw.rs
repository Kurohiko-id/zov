//! Gambar glif, teks, dan logo; dipakai widget taskbar dan icon tray.
//! Glif GDI digambar putih di atas hitam; kecerahan piksel = cakupan (alpha) glif.

use windows_sys::w;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
    DrawTextW, GdiFlush, GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkMode,
    SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAPINFO, BI_RGB,
    BLENDFUNCTION, DIB_RGB_COLORS, DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    HBITMAP, HFONT, TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, UpdateLayeredWindow, HICON, ICONINFO, ULW_ALPHA,
};

/// Segoe Fluent Icons.
pub const MIC: u16 = 0xE720;
pub const CHEVRON: u16 = 0xE70D;
/// Mic dicoret (MicOff, ada di Fluent dan MDL2).
pub const MIC_OFF: u16 = 0xEC54;

/// Keadaan yang ditampilkan semua widget dan icon tray.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    Idle,
    Send,
    Recv,
    /// Pause.
    Paused,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Idle, Mode::Send, Mode::Recv, Mode::Paused];

    pub fn rgb(self) -> (u32, u32, u32) {
        match self {
            Mode::Idle => (0xFF, 0xFF, 0xFF),
            Mode::Send => (0xFF, 0x5A, 0x3C),
            Mode::Recv => (0x3C, 0xDC, 0x78),
            Mode::Paused => (0x80, 0x80, 0x80),
        }
    }
}

#[derive(Clone, Copy)]
pub enum Face {
    Icons,
    Text,
}

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
}

pub struct Item<'a> {
    pub text: &'a [u16],
    pub face: Face,
    pub px: i32,
    pub rect: RECT,
    pub align: Align,
}

/// Font ikon: Segoe Fluent Icons (Windows 11), kalau tidak ada Segoe MDL2 Assets (Windows 10;
/// kode glif `MIC` dan `CHEVRON` sama). Dicek sekali per proses.
fn icon_face() -> *const u16 {
    static FLUENT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *FLUENT.get_or_init(|| font_installed("Segoe Fluent Icons")) {
        w!("Segoe Fluent Icons")
    } else {
        w!("Segoe MDL2 Assets")
    }
}

/// Ada keluarga font bernama persis `name` di sistem.
fn font_installed(name: &str) -> bool {
    use windows_sys::Win32::Foundation::LPARAM;
    use windows_sys::Win32::Graphics::Gdi::{EnumFontFamiliesExW, LOGFONTW, TEXTMETRICW};
    unsafe extern "system" fn found(
        _: *const LOGFONTW,
        _: *const TEXTMETRICW,
        _: u32,
        hit: LPARAM,
    ) -> i32 {
        // SAFETY: `hit` menunjuk `bool` milik `font_installed` yang hidup selama enumerasi.
        unsafe { *(hit as *mut bool) = true };
        0 // cukup satu
    }
    // SAFETY: LOGFONTW boleh nol semua (struct C polos).
    let mut lf: LOGFONTW = unsafe { std::mem::zeroed() };
    lf.lfCharSet = 1; // DEFAULT_CHARSET: semua charset
    for (dst, src) in lf.lfFaceName.iter_mut().zip(name.encode_utf16()).take(31) {
        *dst = src;
    }
    let mut hit = false;
    // SAFETY: DC layar dilepas lagi; `lf` dan `hit` hidup selama panggilan sinkron ini.
    unsafe {
        let dc = GetDC(std::ptr::null_mut());
        EnumFontFamiliesExW(dc, &lf, Some(found), &mut hit as *mut bool as LPARAM, 0);
        ReleaseDC(std::ptr::null_mut(), dc);
    }
    hit
}

fn font(face: Face, px: i32) -> HFONT {
    let name = match face {
        Face::Icons => icon_face(),
        Face::Text => w!("Segoe UI"),
    };
    // SAFETY: `name` adalah string statis berakhiran nol; hasilnya dibebaskan pemanggil.
    unsafe {
        CreateFontW(
            -px,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1, // DEFAULT_CHARSET
            0,
            0,
            ANTIALIASED_QUALITY as _, // abu-abu, bukan ClearType: nilainya dipakai sebagai alpha
            0,
            name,
        )
    }
}

/// Lebar teks dalam piksel.
pub fn text_width(text: &[u16], face: Face, px: i32) -> i32 {
    let mut size = SIZE { cx: 0, cy: 0 };
    // SAFETY: DC dan font dibuat dan dibebaskan di sini; `text` valid selama panggilan.
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let f = font(face, px);
        let old = SelectObject(dc, f);
        GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut size);
        SelectObject(dc, old);
        DeleteObject(f);
        DeleteDC(dc);
    }
    size.cx
}

fn bitmap_info(w: i32, h: i32) -> BITMAPINFO {
    // SAFETY: BITMAPINFO adalah struct angka; nol adalah nilai awal yang sah.
    let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bmi.bmiHeader.biSize = std::mem::size_of_val(&bmi.bmiHeader) as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h; // atas ke bawah
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    bmi
}

/// Cakupan glif per piksel (0..=255), `w * h` byte, baris demi baris dari atas.
pub fn coverage(w: i32, h: i32, items: &[Item]) -> Vec<u8> {
    let n = usize::try_from(w).unwrap_or(0) * usize::try_from(h).unwrap_or(0);
    let mut out = vec![0u8; n];
    if n == 0 {
        return out;
    }
    let bmi = bitmap_info(w, h);
    // SAFETY: semua handle dicek null dan dibebaskan di sini; DIB 32 bit berisi tepat `n` piksel
    // dan hanya dibaca sebelum dibebaskan.
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let dc = CreateCompatibleDC(screen);
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(
            screen,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        if !dib.is_null() && !bits.is_null() {
            let old = SelectObject(dc, dib);
            SetBkMode(dc, TRANSPARENT as _);
            SetTextColor(dc, 0x00FF_FFFF);
            for it in items {
                let f = font(it.face, it.px);
                let prev = SelectObject(dc, f);
                let mut r = it.rect;
                let align = match it.align {
                    Align::Left => DT_LEFT,
                    Align::Center => DT_CENTER,
                };
                DrawTextW(
                    dc,
                    it.text.as_ptr(),
                    it.text.len() as i32,
                    &mut r,
                    align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
                );
                SelectObject(dc, prev);
                DeleteObject(f);
            }
            GdiFlush();
            let px = std::slice::from_raw_parts(bits as *const u32, n);
            for (o, p) in out.iter_mut().zip(px) {
                *o = *p as u8; // kanal biru = kecerahan
            }
            SelectObject(dc, old);
        }
        if !dib.is_null() {
            DeleteObject(dib);
        }
        DeleteDC(dc);
        ReleaseDC(std::ptr::null_mut(), screen);
    }
    out
}

/// DIB 32 bit berisi `pixels` (BGRA), atau null.
///
/// # Safety
/// Pemanggil membebaskan bitmap dengan `DeleteObject`.
unsafe fn dib_from(w: i32, h: i32, pixels: &[u32]) -> HBITMAP {
    let bmi = bitmap_info(w, h);
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let dib = CreateDIBSection(
        std::ptr::null_mut(),
        &bmi,
        DIB_RGB_COLORS,
        &mut bits,
        std::ptr::null_mut(),
        0,
    );
    if dib.is_null() || bits.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: DIB baru berisi `w * h` piksel; yang disalin tidak melebihi itu.
    let dst = std::slice::from_raw_parts_mut(bits as *mut u32, pixels.len());
    dst.copy_from_slice(pixels);
    dib
}

/// Tampilkan `pixels` (BGRA, alpha pra-kali, `w * h`) sebagai isi jendela berlapis `wnd`.
pub fn present(wnd: HWND, w: i32, h: i32, pixels: &[u32]) {
    if usize::try_from(w).unwrap_or(0) * usize::try_from(h).unwrap_or(0) != pixels.len() {
        return;
    }
    // SAFETY: handle dibuat dan dibebaskan di sini; `wnd` hanya dipakai thread UI.
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let dc = CreateCompatibleDC(screen);
        let dib = dib_from(w, h, pixels);
        if !dib.is_null() {
            let old = SelectObject(dc, dib);
            let size = SIZE { cx: w, cy: h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(
                wnd,
                screen,
                std::ptr::null(),
                &size,
                dc,
                &src,
                0,
                &blend,
                ULW_ALPHA,
            );
            SelectObject(dc, old);
            DeleteObject(dib);
        }
        DeleteDC(dc);
        ReleaseDC(std::ptr::null_mut(), screen);
    }
}

/// Jarak titik (px, py) ke ruas a-b.
fn dist_segment(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((px - a.0) * dx + (py - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (px - a.0 - t * dx).hypot(py - a.1 - t * dy)
}

/// Logo Zov (Z dengan titik di ujung) `size` x `size`, cakupan 0..=255 baris demi baris.
/// Geometri sama dengan `assets/zov-logo.svg` (satuan 256): garis lebar 30 lewat tiga ruas,
/// titik r 30 di ujung kiri atas dan kanan bawah. Sampel 4x4 per piksel.
pub fn logo(size: i32) -> Vec<u8> {
    const P: [(f32, f32); 4] = [(60.0, 64.0), (196.0, 64.0), (60.0, 192.0), (196.0, 192.0)];
    let n = usize::try_from(size).unwrap_or(0);
    let scale = 256.0 / n.max(1) as f32;
    let hit = |x: f32, y: f32| {
        P.windows(2).any(|s| dist_segment(x, y, s[0], s[1]) <= 15.0)
            || (x - P[0].0).hypot(y - P[0].1) <= 30.0
            || (x - P[3].0).hypot(y - P[3].1) <= 30.0
    };
    let mut out = Vec::with_capacity(n * n);
    for py in 0..n {
        for px in 0..n {
            let mut count = 0u32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let x = (px as f32 + (sx as f32 + 0.5) / 4.0) * scale;
                    let y = (py as f32 + (sy as f32 + 0.5) / 4.0) * scale;
                    count += u32::from(hit(x, y));
                }
            }
            out.push((count * 255 / 16) as u8);
        }
    }
    out
}

/// Icon tray: logo Zov `size` x `size` dengan warna `mode`. Null kalau gagal.
pub fn icon(size: i32, mode: Mode) -> HICON {
    let cov = logo(size);
    let (r, g, b) = mode.rgb();
    // Icon memakai alpha lurus (bukan pra-kali).
    let pixels: Vec<u32> = cov
        .iter()
        .map(|&c| u32::from(c) << 24 | r << 16 | g << 8 | b)
        .collect();
    let row = (usize::try_from(size).unwrap_or(0).div_ceil(16)) * 2;
    let mask_bits = vec![0u8; row * usize::try_from(size).unwrap_or(0)];
    // SAFETY: bitmap dibuat dan dibebaskan di sini; HICON menyalin isinya.
    unsafe {
        let color = dib_from(size, size, &pixels);
        let mask = CreateBitmap(size, size, 1, 1, mask_bits.as_ptr().cast());
        let mut icon = std::ptr::null_mut();
        if !color.is_null() && !mask.is_null() {
            let info = ICONINFO {
                fIcon: 1,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: color,
            };
            icon = CreateIconIndirect(&info);
        }
        if !color.is_null() {
            DeleteObject(color);
        }
        if !mask.is_null() {
            DeleteObject(mask);
        }
        icon
    }
}

#[cfg(test)]
mod tests {
    use super::{font_installed, logo};

    const N: usize = 256;

    fn at(c: &[u8], x: f32, y: f32) -> u8 {
        c[y as usize * N + x as usize]
    }

    #[test]
    fn logo_titik_dan_ruas_tertutup() {
        let c = logo(N as i32);
        assert_eq!(c.len(), N * N);
        assert_eq!(at(&c, 60.0, 64.0), 255); // pusat titik kiri atas
        assert_eq!(at(&c, 196.0, 192.0), 255); // pusat titik kanan bawah
        assert_eq!(at(&c, 128.0, 128.0), 255); // tengah ruas diagonal
        assert_eq!(at(&c, 128.0, 64.0), 255); // tengah ruas atas
    }

    #[test]
    fn logo_sudut_kosong() {
        let c = logo(N as i32);
        for (x, y) in [(0, 0), (N - 1, 0), (0, N - 1), (N - 1, N - 1)] {
            assert_eq!(c[y * N + x], 0);
        }
    }

    #[test]
    fn logo_simetris_putar_180() {
        for size in [16usize, 32, 256] {
            let c = logo(size as i32);
            assert_eq!(c.len(), size * size);
            for (i, &v) in c.iter().enumerate() {
                let d = c[size * size - 1 - i];
                assert!(v.abs_diff(d) <= 1, "size {size} piksel {i}");
            }
        }
    }

    #[test]
    fn logo_ukuran_nol_atau_negatif_kosong() {
        assert!(logo(0).is_empty());
        assert!(logo(-4).is_empty());
    }

    #[test]
    fn cek_font_terpasang() {
        assert!(font_installed("Segoe UI"));
        assert!(!font_installed("Zov Font Tidak Ada"));
    }
}
