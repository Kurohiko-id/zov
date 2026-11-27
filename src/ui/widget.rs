//! Widget mic di tiap taskbar: anak jendela berlapis, digambar sendiri.
//! Satu widget per `Shell_TrayWnd` dan `Shell_SecondaryTrayWnd`. Jendela milik Explorer: jangan
//! memanggil apa pun yang menunggu Explorer dari thread UI.

use super::draw::{self, Align, Face, Item, Mode};
use crate::config::Widget as Choice;
use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::w;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, FindWindowW, GetWindow,
    GetWindowRect, IsWindow, RegisterClassExW, SetWindowPos, GW_HWNDPREV, HWND_TOP, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, WM_CAPTURECHANGED, WM_DESTROY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOPARENTNOTIFY,
};

const WM_MOUSELEAVE: u32 = 0x02A3;
/// Lebar jam + lonceng di taskbar sekunder (px logis); tidak bisa ditanya lewat Win32.
// Batas: diukur di Windows 11; kalau meleset, ukur lewat UI Automation di thread terpisah.
const CLOCK_W: i32 = 124;

struct Widget {
    hwnd: isize,
    bar: isize,
    /// Batas mic | panah, px fisik.
    mic_w: i32,
    /// 0 tidak, 1 mic, 2 panah.
    hover: u8,
    tracking: bool,
    /// Hash apa yang terakhir digambar; 0 = belum pernah.
    sig: u64,
    /// (x, y, lebar, tinggi) terakhir dipasang.
    pos: Option<(i32, i32, i32, i32)>,
}

thread_local! {
    // Hanya thread UI. Borrow tidak pernah ditahan selama panggilan Win32 (wndproc masuk ulang).
    static WIDGETS: RefCell<Vec<Widget>> = const { RefCell::new(Vec::new()) };
}

fn with<R>(hwnd: HWND, f: impl FnOnce(&mut Widget) -> R) -> Option<R> {
    WIDGETS.with(|v| {
        v.borrow_mut()
            .iter_mut()
            .find(|w| w.hwnd == hwnd as isize)
            .map(f)
    })
}

pub fn register_class() -> bool {
    // SAFETY: struct angka nol lalu diisi; nama kelas statis.
    unsafe {
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = GetModuleHandleW(std::ptr::null());
        wc.lpszClassName = w!("ZovTaskbarWidget");
        RegisterClassExW(&wc) != 0
    }
}

/// Semua taskbar yang ada sekarang: utama (`true`), lalu setiap sekunder.
fn bars() -> Vec<(HWND, bool)> {
    // SAFETY: hanya mencari jendela top-level; hasil null dibuang.
    unsafe {
        let mut out = Vec::new();
        let main = FindWindowW(w!("Shell_TrayWnd"), std::ptr::null());
        if !main.is_null() {
            out.push((main, true));
        }
        let mut prev = std::ptr::null_mut();
        loop {
            prev = FindWindowExW(
                std::ptr::null_mut(),
                prev,
                w!("Shell_SecondaryTrayWnd"),
                std::ptr::null(),
            );
            if prev.is_null() {
                break;
            }
            out.push((prev, false));
        }
        out
    }
}

/// Nama monitor tempat `bar` berada (`DISPLAYn`, huruf besar); kosong kalau tidak terbaca.
fn monitor_of(bar: HWND) -> String {
    // SAFETY: hanya bertanya; struct milik kita, `cbSize` diisi sesuai ukuran MONITORINFOEXW.
    let (ok, info) = unsafe {
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        let mon = MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST);
        let ok = !mon.is_null()
            && GetMonitorInfoW(
                mon,
                (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>(),
            ) != 0;
        (ok, info)
    };
    if !ok {
        return String::new();
    }
    let len = info.szDevice.iter().position(|&c| c == 0).unwrap_or(32);
    let name = String::from_utf16_lossy(&info.szDevice[..len]);
    name.trim_start_matches(r"\\.\").to_ascii_uppercase()
}

/// Indeks taskbar yang boleh punya widget. `bars` = (taskbar utama?, nama monitor).
/// Monitor yang diminta tidak ada = taskbar utama saja, supaya widget tidak hilang diam-diam.
fn chosen(bars: &[(bool, String)], w: &Choice) -> Vec<usize> {
    let all = || 0..bars.len();
    match w {
        Choice::All => all().collect(),
        Choice::Hidden => Vec::new(),
        Choice::Monitor(x) => {
            let on: Vec<usize> = all().filter(|&i| bars[i].1 == *x).collect();
            if on.is_empty() {
                all().filter(|&i| bars[i].0).collect()
            } else {
                on
            }
        }
    }
}

fn dpi(bar: HWND) -> i32 {
    // SAFETY: hanya membaca DPI jendela.
    match unsafe { GetDpiForWindow(bar) } {
        0 => 96,
        d => i32::try_from(d).unwrap_or(96),
    }
}

/// Buat widget baru sebagai anak `bar`.
fn create(bar: HWND) {
    static WARNED: AtomicBool = AtomicBool::new(false);
    // SAFETY: kelas sudah didaftarkan; `bar` valid saat dicari dan dicek lagi oleh Windows.
    let wnd = unsafe {
        CreateWindowExW(
            // NOPARENTNOTIFY: tanpa WM_PARENTNOTIFY sinkron ke Explorer saat dibuat/dihancurkan.
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY,
            w!("ZovTaskbarWidget"),
            w!(""),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            bar,
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    };
    if wnd.is_null() {
        if !WARNED.swap(true, Ordering::Relaxed) {
            eprintln!("widget taskbar gagal dibuat, tray tetap jalan");
        }
        return;
    }
    WARNED.store(false, Ordering::Relaxed);
    println!("widget dibuat di taskbar {:#x}", bar as isize);
    WIDGETS.with(|v| {
        v.borrow_mut().push(Widget {
            hwnd: wnd as isize,
            bar: bar as isize,
            mic_w: 0,
            hover: 0,
            tracking: false,
            sig: 0,
            pos: None,
        });
    });
}

/// Cocokkan widget dengan taskbar yang ada (buat yang kurang, buang yang hilang), lalu gambar.
pub fn sync() {
    let choice = super::widget_choice();
    // Tersembunyi: tidak pernah ada widget, jadi tidak ada yang perlu dicocokkan.
    if choice == Choice::Hidden {
        return;
    }
    let all = bars();
    let info: Vec<(bool, String)> = all.iter().map(|&(b, main)| (main, monitor_of(b))).collect();
    let bars: Vec<HWND> = chosen(&info, &choice)
        .into_iter()
        .filter_map(|i| all.get(i).map(|b| b.0))
        .collect();
    // Widget yang jendelanya mati (Explorer restart, monitor dicabut) atau taskbarnya sudah tidak ada.
    let dead: Vec<isize> = WIDGETS.with(|v| {
        let mut v = v.borrow_mut();
        let mut dead = Vec::new();
        v.retain(|w| {
            // SAFETY: hanya bertanya apakah handle masih jendela.
            let alive = unsafe { IsWindow(w.hwnd as HWND) } != 0
                && bars.iter().any(|b| *b as isize == w.bar);
            if !alive {
                dead.push(w.hwnd);
            }
            alive
        });
        dead
    });
    for h in dead {
        println!("widget hilang, dibuat ulang kalau taskbar masih ada");
        // Mic tidak boleh nyangkut terbuka karena jendela yang memegang tombol sudah tidak ada.
        super::release();
        // SAFETY: jendela milik thread ini; gagal (sudah hancur) tidak apa-apa.
        unsafe { DestroyWindow(h as HWND) };
    }
    for bar in bars {
        if !WIDGETS.with(|v| v.borrow().iter().any(|w| w.bar == bar as isize)) {
            create(bar);
        }
    }
    refresh();
}

/// Gambar ulang yang berubah, lalu betulkan posisi, untuk semua widget yang ada.
pub fn refresh() {
    let ids: Vec<isize> = WIDGETS.with(|v| v.borrow().iter().map(|w| w.hwnd).collect());
    let (mode, label) = super::view();
    for id in ids {
        let hwnd = id as HWND;
        let Some((bar, hover, sig)) = with(hwnd, |w| (w.bar as HWND, w.hover, w.sig)) else {
            continue;
        };
        let scale = dpi(bar);
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (mode, &label, hover, scale).hash(&mut h);
        let new_sig = h.finish().max(1);
        if new_sig != sig {
            let mic_w = paint(hwnd, scale, mode, &label, hover);
            with(hwnd, |w| {
                w.sig = new_sig;
                w.mic_w = mic_w;
            });
        }
        reposition(hwnd, bar, scale);
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Gambar widget; mengembalikan batas mic | panah (px).
fn paint(hwnd: HWND, scale: i32, mode: Mode, label: &str, hover: u8) -> i32 {
    let px = |v: i32| v * scale / 96;
    let h = px(32);
    let text = wide(label);
    // [8][icon 16][8][teks][8] | [panah 24]
    let text_x = px(8) + px(16) + px(8);
    let mic_w = text_x + draw::text_width(&text, Face::Text, px(12)) + px(8);
    let w = mic_w + px(24);
    let row = |left: i32, right: i32| RECT {
        left,
        top: 0,
        right,
        bottom: h,
    };
    let cov = draw::coverage(
        w,
        h,
        &[
            Item {
                text: &[if mode == Mode::Paused {
                    draw::MIC_OFF
                } else {
                    draw::MIC
                }],
                face: Face::Icons,
                px: px(16),
                rect: row(px(8), px(8) + px(16)),
                align: Align::Center,
            },
            Item {
                text: &text,
                face: Face::Text,
                px: px(12),
                rect: row(text_x, mic_w),
                align: Align::Left,
            },
            Item {
                text: &[draw::CHEVRON],
                face: Face::Icons,
                px: px(10),
                rect: row(mic_w, w),
                align: Align::Center,
            },
        ],
    );
    // Latar "kosong" alpha 1, bukan 0: piksel alpha 0 pada jendela berlapis tembus klik.
    let empty = (1u32, 0u32, 0u32, 0u32); // (a, r, g, b), pra-kali
    let lit = (0x18, 0x18, 0x18, 0x18); // putih 9%
    let mic_bg = if hover == 1 { lit } else { empty };
    let arrow_bg = if hover == 2 { lit } else { empty };
    let (ir, ig, ib) = mode.rgb();
    let pixels: Vec<u32> = cov
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let c = u32::from(c);
            let x = i as i32 % w;
            let (ba, br, bg, bb) = if x < mic_w { mic_bg } else { arrow_bg };
            // Icon berwarna sesuai mode; teks dan panah putih.
            let (fr, fg, fb) = if x < text_x {
                (ir, ig, ib)
            } else {
                (255, 255, 255)
            };
            let over = |fg: u32, bg: u32| (fg * c + bg * (255 - c)) / 255;
            over(255, ba) << 24 | over(fr, br) << 16 | over(fg, bg) << 8 | over(fb, bb)
        })
        .collect();
    draw::present(hwnd, w, h, &pixels);
    mic_w
}

/// Taruh widget di kiri area tray. Koordinat anak jendela relatif ke taskbar.
fn reposition(wnd: HWND, bar: HWND, scale: i32) {
    let zero = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let (mut br, mut tr, mut me) = (zero, zero, zero);
    // SAFETY: handle dicek null/valid oleh Windows; struct RECT milik kita.
    unsafe {
        let tray = FindWindowExW(
            bar,
            std::ptr::null_mut(),
            w!("TrayNotifyWnd"),
            std::ptr::null(),
        );
        if GetWindowRect(bar, &mut br) == 0 || GetWindowRect(wnd, &mut me) == 0 {
            return;
        }
        if tray.is_null() || GetWindowRect(tray, &mut tr) == 0 {
            // Taskbar sekunder: tidak ada TrayNotifyWnd.
            tr.left = br.right - CLOCK_W * scale / 96;
        }
    }
    let (w, h) = (me.right - me.left, me.bottom - me.top);
    let want = (tr.left - br.left - w, (br.bottom - br.top - h) / 2);
    // SAFETY: jendela milik thread ini.
    unsafe {
        // Hanya bergerak kalau posisi berubah atau ada saudara yang menutupi kita.
        let covered = !GetWindow(wnd, GW_HWNDPREV).is_null();
        let pos = Some((want.0, want.1, w, h));
        if covered || with(wnd, |s| std::mem::replace(&mut s.pos, pos)) != Some(pos) {
            SetWindowPos(
                wnd,
                HWND_TOP,
                want.0,
                want.1,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

unsafe extern "system" fn wndproc(wnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let x = (lp & 0xFFFF) as i16 as i32;
    match msg {
        WM_LBUTTONDOWN => {
            let mic_w = with(wnd, |w| w.mic_w).unwrap_or(0);
            if x < mic_w {
                // Capture: tombol dilepas di luar widget pun tetap sampai ke kita.
                // SAFETY: jendela milik thread ini.
                unsafe { SetCapture(wnd) };
                super::press();
            } else {
                let mut r = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                // SAFETY: `r` milik kita.
                if unsafe { GetWindowRect(wnd, &mut r) } != 0 {
                    super::menu(r.left + mic_w, r.top);
                }
            }
        }
        WM_LBUTTONUP => {
            super::release();
            // SAFETY: tanpa argumen.
            unsafe { ReleaseCapture() };
        }
        // Capture direbut (alt-tab, dialog, dsb.) atau jendela hancur = dianggap lepas.
        WM_CAPTURECHANGED | WM_DESTROY => super::release(),
        WM_MOUSEMOVE => {
            let zone = with(wnd, |w| {
                let start = !std::mem::replace(&mut w.tracking, true);
                (start, if x < w.mic_w { 1 } else { 2 })
            });
            if let Some((start, zone)) = zone {
                if start {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: wnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: `t` valid selama panggilan.
                    unsafe { TrackMouseEvent(&mut t) };
                }
                if with(wnd, |w| std::mem::replace(&mut w.hover, zone)) != Some(zone) {
                    refresh();
                }
            }
        }
        WM_MOUSELEAVE => {
            with(wnd, |w| w.tracking = false);
            if with(wnd, |w| std::mem::replace(&mut w.hover, 0)).is_some_and(|h| h != 0) {
                refresh();
            }
        }
        _ => {}
    }
    // SAFETY: meneruskan pesan yang sama.
    unsafe { DefWindowProcW(wnd, msg, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bars(v: &[(bool, &str)]) -> Vec<(bool, String)> {
        v.iter().map(|(m, n)| (*m, n.to_string())).collect()
    }

    #[test]
    fn pilihan_taskbar() {
        let b = bars(&[(true, "DISPLAY1"), (false, "DISPLAY2"), (false, "DISPLAY3")]);
        assert_eq!(chosen(&b, &Choice::All), [0, 1, 2]);
        assert!(chosen(&b, &Choice::Hidden).is_empty());
        assert_eq!(chosen(&b, &Choice::Monitor("DISPLAY2".into())), [1]);
        // Monitor tidak ada: taskbar utama saja.
        assert_eq!(chosen(&b, &Choice::Monitor("DISPLAY9".into())), [0]);
        // Daftar kosong: tidak ada apa pun, tanpa panic.
        for w in [
            Choice::All,
            Choice::Hidden,
            Choice::Monitor("DISPLAY1".into()),
        ] {
            assert!(chosen(&[], &w).is_empty());
        }
    }
}
