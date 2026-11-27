//! Hotkey tahan-untuk-bicara: logika murni (`Hold`, `parse_key`) dan lapisan Win32 tipis.
//! Dipanggil dari `main` (`zov run`, `zov hold`); mirip pola modul `net`/`audio`.

use std::error::Error;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT, VK_LBUTTON, VK_RBUTTON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, GetSystemMetrics, PeekMessageW, PostThreadMessageW, SetTimer,
    SetWindowsHookExW, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG, PM_NOREMOVE, SM_SWAPBUTTON,
    WH_KEYBOARD_LL, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
};

/// Tombol `vk` sedang turun secara fisik. Desktop lain aktif (Win+L, UAC) = 0 = dianggap lepas.
pub fn key_down(vk: u32) -> bool {
    // SAFETY: hanya membaca status tombol, tanpa pointer.
    let state = unsafe { GetAsyncKeyState(vk as i32) };
    state < 0
}

/// Tombol mouse "kiri" (yang mengirim WM_LBUTTONDOWN) masih turun secara fisik. Kalau tombol
/// ditukar di Windows, itu tombol fisik kanan.
pub fn mouse_primary_down() -> bool {
    // SAFETY: hanya membaca metrik sistem.
    let vk = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
        VK_RBUTTON
    } else {
        VK_LBUTTON
    };
    key_down(u32::from(vk))
}

/// Batas sekali tahan; lewat ini mic ditutup walau tombol dianggap masih turun.
pub const MAX_HOLD: Duration = Duration::from_secs(60);

/// Status tahan: diam atau sedang mengirim sejak `start`.
#[derive(Default)]
pub struct Hold {
    start: Option<Instant>,
}

impl Hold {
    /// true = mulai kirim; false = sudah aktif (auto-repeat diabaikan).
    pub fn press(&mut self, now: Instant) -> bool {
        if self.start.is_some() {
            return false;
        }
        self.start = Some(now);
        true
    }

    /// false saat tombol lepas atau lewat `MAX_HOLD`; lalu kembali diam.
    pub fn keep(&mut self, now: Instant, down: bool) -> bool {
        let Some(start) = self.start else {
            return false;
        };
        if down && now.saturating_duration_since(start) < MAX_HOLD {
            return true;
        }
        self.start = None;
        false
    }
}

/// F1..F24 (tanpa beda huruf besar/kecil) menjadi kode VK (0x70..=0x87).
pub fn parse_key(s: &str) -> Option<u32> {
    let n = s.strip_prefix(['F', 'f'])?;
    if n.starts_with('0') || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Batas: hanya F1..F24; tombol lain belum didukung.
    match n.parse::<u32>().ok()? {
        k @ 1..=24 => Some(0x6F + k),
        _ => None,
    }
}

/// Keputusan hook untuk satu kejadian tombol (murni): `Some(i)` = tombol terdaftar ke-`i` turun
/// (kirim WM_HOTKEY id `i + 1`), termasuk ulangan auto-repeat. Hook dipanggil sebelum status
/// async tombol diperbarui, jadi tekan pertama bisa terbaca "lepas" oleh `is_down` di thread UI
/// lalu dibuang; ulangan berikutnya memicu lagi. Tanpa status "sedang turun", jadi tidak ada yang
/// bisa macet kalau lepasnya terjadi di desktop aman (Win+L, UAC). Bicara yang sedang jalan
/// tidak terganggu: `net::speak` mengabaikan dan menguras perintah selama bicara.
pub fn hook_event(vks: &[u32], vk: u32, down: bool) -> Option<usize> {
    if !down {
        return None;
    }
    vks.iter().position(|&v| v == vk)
}

/// Mode tanpa ambil alih: tombol terdaftar dan thread UI tujuan WM_HOTKEY. Ditulis
/// sebelum hook dipasang.
static HOOK_VKS: OnceLock<Vec<u32>> = OnceLock::new();
/// Interval pasang ulang hook (ms).
const HOOK_REFRESH_MS: u32 = 60_000;
static UI_THREAD: AtomicU32 = AtomicU32::new(0);

/// Hook keyboard tingkat rendah: selalu meneruskan tombol (`CallNextHookEx`); isinya hanya
/// operasi atomik dan satu PostThreadMessageW, supaya tidak melewati batas waktu hook Windows.
unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && lp != 0 {
        let down = match wp as u32 {
            WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
            WM_KEYUP | WM_SYSKEYUP => Some(false),
            _ => None,
        };
        if let (Some(down), Some(vks)) = (down, HOOK_VKS.get()) {
            // SAFETY: untuk WH_KEYBOARD_LL dengan code >= 0, lParam menunjuk KBDLLHOOKSTRUCT
            // yang sah selama panggilan ini; dicek bukan null di atas.
            let vk = unsafe { (*(lp as *const KBDLLHOOKSTRUCT)).vkCode };
            if let Some(i) = hook_event(vks, vk, down) {
                // SAFETY: argumen angka biasa; gagal (thread UI mati) hanya membuang pesan.
                unsafe {
                    PostThreadMessageW(UI_THREAD.load(Ordering::Relaxed), WM_HOTKEY, i + 1, 0)
                };
            }
        }
    }
    // SAFETY: meneruskan kejadian yang sama ke hook berikutnya; hhk diabaikan Windows.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wp, lp) }
}

/// Pasang hook di thread sendiri (loop pesannya hanya untuk hook). Galat = hook gagal dipasang.
fn start_hook(vks: &[u32]) -> Result<(), Box<dyn Error>> {
    let _ = HOOK_VKS.set(vks.to_vec());
    let mut msg = MSG::default();
    // SAFETY: memastikan antrean pesan thread ini ada sebelum hook mengirim ke sini; `msg`
    // milik kita, PM_NOREMOVE tidak mengambil pesan apa pun.
    unsafe {
        PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
        UI_THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
    }
    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    std::thread::spawn(move || {
        let install = || {
            // SAFETY: hook global (thread 0) dengan modul exe ini; `hook_proc` hidup selama proses.
            unsafe {
                SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(hook_proc),
                    GetModuleHandleW(std::ptr::null()),
                    0,
                )
            }
        };
        let mut hook = install();
        if hook.is_null() {
            let _ = tx.send(Err(std::io::Error::last_os_error().to_string()));
            return;
        }
        let _ = tx.send(Ok(()));
        // Windows melepas hook diam-diam kalau pernah melewati batas waktu (mis. setelah resume),
        // tanpa pemberitahuan. Pasang ulang tiap 60 s: hook baru dulu, baru yang lama dilepas.
        // SAFETY: timer milik thread ini, tanpa jendela dan tanpa callback.
        unsafe { SetTimer(std::ptr::null_mut(), 0, HOOK_REFRESH_MS, None) };
        let mut msg = MSG::default();
        // SAFETY: `msg` valid; loop ini hanya menjalankan hook dan timernya.
        while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
            if msg.message == WM_TIMER {
                let fresh = install();
                if !fresh.is_null() {
                    // SAFETY: `hook` dipasang thread ini dan diganti `fresh`; gagal = sudah dilepas.
                    unsafe { UnhookWindowsHookEx(hook) };
                    hook = fresh;
                }
            }
        }
    });
    let r = rx.recv().map_err(|e| e.to_string())?;
    r.map_err(|os| {
        let msg = crate::i18n::t(crate::i18n::lang(), crate::i18n::Key::HookFail);
        crate::i18n::fill(msg, &[&os]).into()
    })
}

/// Banyak hotkey global lewat `RegisterHotKey` (id = urutan + 1): thread tidur di
/// `GetMessageW` sampai ada yang ditekan, dan tidak melihat tombol lain. Antrean pesan milik
/// thread, jadi `register`, `wait_press`, dan `drop` harus di thread yang sama.
pub struct Hotkeys {
    /// Hanya yang sudah terdaftar; `drop` melepas persis ini.
    vks: Vec<u32>,
    /// `false` = lewat hook tanpa ambil alih; tidak ada yang dilepas di `drop`.
    grabbed: bool,
    /// Bukan `Send`: hotkey terikat ke thread yang mendaftarkannya.
    _thread: std::marker::PhantomData<*const ()>,
}

impl Hotkeys {
    /// Satu tombol gagal = galat yang menyebut tombolnya, dan yang sudah terdaftar dilepas lagi.
    pub fn register(vks: &[u32]) -> Result<Self, Box<dyn Error>> {
        Self::register_mode(vks, true)
    }

    /// `grab` = ambil alih tombol (`RegisterHotKey`); `false` = hook yang meneruskan tombol ke
    /// aplikasi lain dan mengirim WM_HOTKEY dengan id yang sama ke thread ini.
    pub fn register_mode(vks: &[u32], grab: bool) -> Result<Self, Box<dyn Error>> {
        if !grab {
            if !vks.is_empty() {
                start_hook(vks)?;
            }
            return Ok(Self {
                vks: vks.to_vec(),
                grabbed: false,
                _thread: std::marker::PhantomData,
            });
        }
        let mut hk = Self {
            vks: Vec::with_capacity(vks.len()),
            grabbed: true,
            _thread: std::marker::PhantomData,
        };
        for &vk in vks {
            let id = i32::try_from(hk.vks.len() + 1)?;
            // SAFETY: hwnd null = hotkey milik thread ini; semua argumen nilai biasa.
            let ok = unsafe { RegisterHotKey(std::ptr::null_mut(), id, MOD_NOREPEAT, vk) };
            if ok == 0 {
                let n = vk.saturating_sub(0x6F).to_string();
                let os = std::io::Error::last_os_error().to_string();
                let msg = crate::i18n::t(crate::i18n::lang(), crate::i18n::Key::HotkeyFail);
                return Err(crate::i18n::fill(msg, &[&n, &os]).into());
            }
            hk.vks.push(vk);
        }
        Ok(hk)
    }

    /// Tidur sampai salah satu tombol ditekan (WM_HOTKEY); mengembalikan urutannya di `register`.
    pub fn wait_press(&self) -> Result<usize, Box<dyn Error>> {
        let mut msg = MSG::default();
        loop {
            // SAFETY: `msg` valid dan ditulis oleh GetMessageW; hwnd null = semua pesan thread ini.
            let r = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
            if r <= 0 {
                let l = crate::i18n::lang();
                return Err(crate::i18n::t(l, crate::i18n::Key::MsgLoopStopped).into());
            }
            if msg.message == WM_HOTKEY {
                if let Some(i) = self.index(msg.wParam) {
                    return Ok(i);
                }
            }
        }
    }

    /// Urutan tombol dari `wParam` pesan WM_HOTKEY; `None` kalau bukan milik kita.
    pub fn index(&self, wparam: usize) -> Option<usize> {
        wparam.checked_sub(1).filter(|&i| i < self.vks.len())
    }

    /// Tombol ke-`i` sedang turun (lihat `key_down`).
    pub fn is_down(&self, i: usize) -> bool {
        self.vks.get(i).is_some_and(|&vk| key_down(vk))
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        if !self.grabbed {
            return;
        }
        for id in 1..=self.vks.len() {
            // SAFETY: id yang sama dengan `register`, di thread yang sama.
            unsafe { UnregisterHotKey(std::ptr::null_mut(), id as i32) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tekan_pertama_mulai_berikutnya_diabaikan() {
        let t = Instant::now();
        let mut h = Hold::default();
        assert!(h.press(t));
        assert!(!h.press(t));
    }

    #[test]
    fn lepas_berhenti_lalu_bisa_mulai_lagi() {
        let t = Instant::now();
        let mut h = Hold::default();
        assert!(h.press(t));
        assert!(h.keep(t, true));
        assert!(!h.keep(t, false));
        assert!(h.press(t));
    }

    #[test]
    fn diam_tidak_menahan() {
        assert!(!Hold::default().keep(Instant::now(), true));
    }

    #[test]
    fn batas_waktu_menghentikan() {
        let t = Instant::now();
        let mut h = Hold::default();
        h.press(t);
        assert!(h.keep(t + MAX_HOLD - Duration::from_millis(1), true));
        assert!(!h.keep(t + MAX_HOLD, true));
        assert!(h.press(t + MAX_HOLD));
    }

    #[test]
    fn jam_mundur_tidak_panic() {
        let t = Instant::now();
        let mut h = Hold::default();
        h.press(t + Duration::from_secs(5));
        assert!(h.keep(t, true));
    }

    #[test]
    fn hook_tekan_ulangan_lepas_dan_tombol_lain() {
        let vks = [0x78, 0x70]; // F9, F1
        assert_eq!(hook_event(&vks, 0x78, true), Some(0));
        // Auto-repeat ikut memicu (tekan pertama bisa dibuang karena status async belum baru).
        assert_eq!(hook_event(&vks, 0x78, true), Some(0));
        assert_eq!(hook_event(&vks, 0x70, true), Some(1));
        // Lepas dan tombol tidak terdaftar tidak memicu.
        assert_eq!(hook_event(&vks, 0x78, false), None);
        assert_eq!(hook_event(&vks, 0x41, true), None);
        assert_eq!(hook_event(&vks, 0x41, false), None);
    }

    #[test]
    fn kunci_f1_sampai_f24() {
        assert_eq!(parse_key("F1"), Some(0x70));
        assert_eq!(parse_key("f13"), Some(0x7C));
        assert_eq!(parse_key("F24"), Some(0x87));
        for k in 1..=24u32 {
            assert_eq!(parse_key(&format!("F{k}")), Some(0x6F + k));
        }
    }

    #[test]
    fn kunci_lain_ditolak() {
        for s in [
            "F0", "F25", "A", "", "F", "F1x", "F01", "F+1", " F1", "F1 ", "FF1",
        ] {
            assert_eq!(parse_key(s), None, "{s:?} harus ditolak");
        }
    }
}
