//! Icon tray lewat jendela tersembunyi. Juga tempat pesan dari thread lain (`poke`) dan pemilik menu.

use super::draw::{self, Mode};
use crate::i18n::{self, t, Key};
use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicUsize, Ordering};
use windows_sys::w;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, GetCursorPos, GetSystemMetrics,
    PostMessageW, RegisterClassExW, RegisterWindowMessageW, HICON, MSGFLT_ALLOW, SM_CXSMICON,
    WM_APP, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSEXW, WS_OVERLAPPED,
};

/// Pesan dari icon tray ke jendela ini.
const WM_TRAY: u32 = WM_APP + 1;
const TIP: &str = "Zov · Push to talk Intercom LAN";

static WND: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
/// HICON per `Mode` (urutan `Mode::ALL`); hanya dipakai thread UI.
static ICONS: [AtomicIsize; 4] = [
    AtomicIsize::new(0),
    AtomicIsize::new(0),
    AtomicIsize::new(0),
    AtomicIsize::new(0),
];
/// Indeks mode yang sedang tampil di tray.
static SHOWN: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Jendela tersembunyi ini; pemilik menu. Null sebelum `create`.
pub fn hwnd() -> HWND {
    WND.load(Ordering::Relaxed) as HWND
}

fn index(mode: Mode) -> usize {
    Mode::ALL.iter().position(|m| *m == mode).unwrap_or(0)
}

/// Aman dari thread mana pun: membangunkan thread UI untuk menggambar ulang.
pub fn poke() {
    let w = hwnd();
    if !w.is_null() {
        // SAFETY: PostMessageW boleh dari thread mana pun; handle yang mati hanya gagal.
        unsafe { PostMessageW(w, WM_APP, 0, 0) };
    }
}

pub fn create() -> Result<(), String> {
    // SAFETY: struct angka nol lalu diisi; nama statis; hasil dicek kecuali filter pesan
    // (gagal = hanya kehilangan pesan dari Explorer, tidak berbahaya).
    unsafe {
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = GetModuleHandleW(std::ptr::null());
        wc.lpszClassName = w!("ZovTray");
        if RegisterClassExW(&wc) == 0 {
            return Err(t(i18n::lang(), Key::TrayClassFail).into());
        }
        // Jendela biasa yang tidak pernah ditampilkan, bukan message-only: yang terakhir tidak
        // menerima siaran TaskbarCreated.
        let wnd = CreateWindowExW(
            0,
            w!("ZovTray"),
            w!("Zov"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            wc.hInstance,
            std::ptr::null(),
        );
        if wnd.is_null() {
            return Err(t(i18n::lang(), Key::TrayWindowFail).into());
        }
        WND.store(wnd as isize, Ordering::Relaxed);
        let created = RegisterWindowMessageW(w!("TaskbarCreated"));
        TASKBAR_CREATED.store(created, Ordering::Relaxed);
        // Proses admin: pesan dari proses biasa (Explorer) disaring UIPI kecuali diizinkan.
        // Tanpa ini ikon tidak muncul lagi setelah Explorer restart dan klik tray tidak sampai.
        for m in [created, WM_TRAY] {
            if m != 0 {
                ChangeWindowMessageFilterEx(wnd, m, MSGFLT_ALLOW, std::ptr::null_mut());
            }
        }
        let size = GetSystemMetrics(SM_CXSMICON).max(16);
        for (slot, mode) in ICONS.iter().zip(Mode::ALL) {
            slot.store(draw::icon(size, mode) as isize, Ordering::Relaxed);
        }
    }
    add();
    Ok(())
}

fn data(mode: usize) -> NOTIFYICONDATAW {
    // SAFETY: struct angka; nol adalah nilai awal yang sah.
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd();
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = ICONS[mode].load(Ordering::Relaxed) as HICON;
    for (d, s) in nid.szTip.iter_mut().zip(TIP.encode_utf16()) {
        *d = s;
    }
    nid
}

/// Pasang icon (awal, dan lagi saat Explorer restart).
fn add() {
    let mode = index(super::view().0);
    let nid = data(mode);
    // SAFETY: `nid` valid selama panggilan.
    let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } != 0;
    if ok {
        SHOWN.store(mode, Ordering::Relaxed);
    } else {
        eprintln!("icon tray gagal dipasang");
    }
}

/// Ganti gambar icon kalau mode berubah.
pub fn refresh() {
    let mode = index(super::view().0);
    if SHOWN.load(Ordering::Relaxed) != mode {
        let nid = data(mode);
        // SAFETY: `nid` valid selama panggilan.
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) } != 0 {
            SHOWN.store(mode, Ordering::Relaxed);
        }
    }
}

/// Balon sistem sekali (judul dan isi dipotong sesuai batas Windows).
pub fn balloon(title: &str, text: &str) {
    let mut nid = data(SHOWN.load(Ordering::Relaxed).min(ICONS.len() - 1));
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_WARNING;
    // Sisakan satu sel untuk nol penutup (struct sudah berisi nol).
    let limit = nid.szInfoTitle.len() - 1;
    for (d, s) in nid
        .szInfoTitle
        .iter_mut()
        .zip(title.encode_utf16().take(limit))
    {
        *d = s;
    }
    let limit = nid.szInfo.len() - 1;
    for (d, s) in nid.szInfo.iter_mut().zip(text.encode_utf16().take(limit)) {
        *d = s;
    }
    // SAFETY: `nid` valid selama panggilan.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

pub fn remove() {
    let nid = data(0);
    // SAFETY: `nid` valid selama panggilan.
    unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
}

unsafe extern "system" fn wndproc(wnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_APP => super::refresh(),
        WM_TRAY => match (lp & 0xFFFF) as u32 {
            // Windows 11 mengirim tekan dan lepas icon tray bersamaan saat klik dilepas, jadi
            // tahan-untuk-bicara tidak mungkin di sini: klik kiri = menu juga.
            WM_LBUTTONUP | WM_RBUTTONUP => {
                let mut p = POINT { x: 0, y: 0 };
                // SAFETY: `p` milik kita.
                if unsafe { GetCursorPos(&mut p) } != 0 {
                    super::menu(p.x, p.y);
                }
            }
            _ => {}
        },
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            println!("tray dipasang ulang (Explorer restart)");
            add();
        }
        _ => {}
    }
    // SAFETY: meneruskan pesan yang sama.
    unsafe { DefWindowProcW(wnd, msg, wp, lp) }
}
