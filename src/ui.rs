//! UI di thread utama: widget taskbar di semua monitor, icon tray, menu pilih PC, dan hotkey.
//! Satu loop pesan Windows; perintah bicara dikirim ke thread bicara (`net::speak`).

mod draw;
pub(crate) mod tray;
mod widget;

use crate::config::{valid_name, Widget};
use crate::hotkey::{self, Hotkeys};
use crate::i18n::{self, t, Key, Lang};
use crate::net::{self, Cmd, Roster, Source};
use crate::pause;
use crate::policy::{self, Sink, Status};
use crate::probe::{self, Shared};
use draw::Mode;
use std::cell::RefCell;
use std::error::Error;
use std::net::SocketAddr;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, DispatchMessageW, GetMessageW, MessageBoxW,
    PostMessageW, SetForegroundWindow, SetTimer, TrackPopupMenu, MB_ICONWARNING, MB_OK, MF_CHECKED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_HOTKEY, WM_NULL, WM_TIMER,
};

/// Tombol pointer (widget atau tray) sedang ditahan. Ditulis thread UI: diset saat tekan,
/// dihapus saat lepas, capture direbut, atau jendela hancur. `net::source_down` menambah cek
/// tombol mouse fisik (dua lapis).
pub static POINTER_DOWN: AtomicBool = AtomicBool::new(false);

/// Proses tanpa konsol (log ke berkas): galat dan pesan penting juga tampil sebagai kotak pesan.
static NO_CONSOLE: AtomicBool = AtomicBool::new(false);

pub fn set_no_console() {
    NO_CONSOLE.store(true, Ordering::Relaxed);
}

/// Pesan untuk user: dicetak, dan kalau tanpa konsol juga kotak pesan. Teks harus bebas rahasia.
pub fn notice(msg: &str) {
    println!("{msg}");
    if NO_CONSOLE.load(Ordering::Relaxed) {
        let text: Vec<u16> = msg.encode_utf16().chain([0]).collect();
        // SAFETY: kedua string diakhiri nol dan hidup selama panggilan; tanpa jendela pemilik.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                windows_sys::w!("Zov"),
                MB_OK | MB_ICONWARNING,
            )
        };
    }
}

/// Galat fatal: hapus icon tray (kalau ada), pesan, keluar 1.
pub fn fatal(msg: &str) -> ! {
    tray::remove();
    notice(&format!("zov: {msg}"));
    std::process::exit(1)
}

/// Proses anak (`settings`, `run --ulang`). Tanpa konsol: stdio tidak diwariskan, supaya anak
/// memakai aturannya sendiri (log baru, kotak pesan untuk galat) dan tidak menulis ke log kita.
fn child_cmd(exe: &std::path::Path) -> Command {
    let mut cmd = Command::new(exe);
    if NO_CONSOLE.load(Ordering::Relaxed) {
        use std::process::Stdio;
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    }
    cmd
}

/// Tik cepat selama ada yang berlangsung (tombol ditahan, bicara, suara masuk), lambat saat diam.
const TICK_FAST_MS: u32 = 250;
const TICK_SLOW_MS: u32 = 1000;
/// Jeda cek status guard.
const GUARD_EVERY: std::time::Duration = std::time::Duration::from_secs(1);
/// Id timer thread dan intervalnya sekarang (hanya thread UI).
static TIMER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static TIMER_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const ID_EXIT: usize = 1;
const ID_SETTINGS: usize = 2;
/// id menu untuk entri ke-i = `ID_FIRST + i`.
const ID_FIRST: usize = 3;
/// Pause: durasi dalam menit; 0 = sampai dilanjutkan. Id = `ID_PAUSE + i`.
const PAUSES: [(u64, Key); 4] = [
    (15, Key::Pause15),
    (60, Key::Pause60),
    (480, Key::Pause480),
    (0, Key::PauseForever),
];
const ID_PAUSE: usize = 100_000;
const ID_RESUME: usize = 100_100;
/// Proses `zov settings` anak sedang hidup: jangan buka yang kedua.
static SETTINGS_OPEN: AtomicBool = AtomicBool::new(false);

/// Bahan notif guard: status probe dan setelan config yang relevan.
pub struct Guard {
    pub status: Shared,
    /// `guard.notif`.
    pub notif: bool,
    /// `output` di config.
    pub output: Option<String>,
    /// `widget` di config.
    pub widget: Widget,
}

struct Ctx {
    roster: Arc<Mutex<Roster>>,
    ips: Vec<(String, SocketAddr)>,
    tx: mpsc::Sender<Cmd>,
    /// Tujuan aktif untuk widget dan tray; `None` = semua.
    dest: Option<String>,
    guard: Guard,
    widget: Widget,
    /// Alasan intercom sedang dibisukan guard; `None` = tidak.
    muted: Option<Key>,
    /// Cek guard terakhir; `None` = belum pernah.
    guard_at: Option<std::time::Instant>,
}

thread_local! {
    // Hanya thread UI. Borrow hanya di dalam `ctx`, tanpa panggilan Win32.
    static CTX: RefCell<Option<Ctx>> = const { RefCell::new(None) };
}

fn ctx<R>(f: impl FnOnce(&mut Ctx) -> R) -> Option<R> {
    CTX.with(|c| c.borrow_mut().as_mut().map(f))
}

/// Pilihan tampil widget dari config; bawaan semua kalau konteks belum ada.
fn widget_choice() -> Widget {
    ctx(|c| c.widget.clone()).unwrap_or(Widget::All)
}

/// Mode dan nama tujuan yang ditampilkan semua widget dan tray.
fn view() -> (Mode, String) {
    if pause::paused() {
        return (Mode::Paused, t(i18n::lang(), Key::WidgetPaused).to_string());
    }
    let mode = if net::SENDING.load(Ordering::Relaxed) {
        Mode::Send
    } else if net::receiving() {
        Mode::Recv
    } else {
        Mode::Idle
    };
    let label = ctx(|c| c.dest.clone())
        .flatten()
        .unwrap_or_else(|| t(i18n::lang(), Key::WidgetAllLabel).to_string());
    (mode, label)
}

/// Bangunkan thread UI untuk menggambar ulang; aman dari thread mana pun.
pub fn poke() {
    tray::poke();
}

fn refresh() {
    widget::refresh();
    tray::refresh();
}

/// Pointer ditekan: minta thread bicara mulai ke tujuan aktif.
fn press() {
    POINTER_DOWN.store(true, Ordering::Relaxed);
    fast_tick();
    ctx(|c| {
        // Kirim gagal = thread bicara sudah mati; app akan keluar sendiri.
        let _ = c.tx.send(Cmd {
            dest: c.dest.clone(),
            source: Source::Pointer,
        });
    });
}

fn release() {
    POINTER_DOWN.store(false, Ordering::Relaxed);
}

/// Kenapa intercom dibisukan guard sekarang (membaca status, bukan menentukan volume: itu
/// tetap `policy::volume`/`policy::sink`). `output_found` hanya dipanggil bila perlu.
fn muted_reason(
    st: &Status,
    output: Option<&str>,
    output_found: impl FnOnce() -> bool,
) -> Option<Key> {
    if st.streaming == Some(false) {
        return None;
    }
    let configured = output?;
    (policy::sink(Some(configured), output_found(), st.streaming) == Sink::None)
        .then_some(Key::MutedNoOutput)
}

/// Hitung ulang status bisu tiap `GUARD_EVERY`; balon tray sekali saat berubah jadi bisu. Ada
/// tidaknya device output dibaca dari thread jaringan (`net::OUTPUT_STATE`), tidak dienumerasi lagi;
/// sebelum thread jaringan mengeceknya, status bisu tidak diubah (tanpa balon palsu saat start).
fn check_guard() {
    let due = ctx(|c| {
        let now = std::time::Instant::now();
        let due = c
            .guard_at
            .is_none_or(|t| now.duration_since(t) >= GUARD_EVERY);
        if due {
            c.guard_at = Some(now);
        }
        due.then(|| (probe::read(&c.guard.status), c.guard.output.clone()))
    })
    .flatten();
    let Some((st, output)) = due else { return };
    let state = net::OUTPUT_STATE.load(Ordering::Relaxed);
    if output.is_some() && state == net::OUTPUT_UNKNOWN {
        return;
    }
    let now = muted_reason(&st, output.as_deref(), || state == net::OUTPUT_PRESENT);
    let changed = ctx(|c| {
        let was = std::mem::replace(&mut c.muted, now);
        (was != now).then_some(c.guard.notif)
    })
    .flatten();
    match (changed, now) {
        (Some(notif), Some(why)) => {
            // Log tetap Indonesia; balon mengikuti bahasa user.
            println!("intercom dibisukan: {}", t(Lang::Id, why));
            if notif {
                let l = i18n::lang();
                tray::balloon(t(l, Key::MutedTitle), t(l, why));
            }
        }
        (Some(_), None) => println!("intercom tidak dibisukan lagi"),
        _ => {}
    }
}

/// Jalankan `zov settings` di proses anak; satu jendela sekali waktu. Settings sendiri yang
/// menjalankan ulang inti setelah Simpan (`settings::restart_core` lewat `listen_quit`).
fn open_settings(pcs: Vec<String>) {
    if SETTINGS_OPEN.swap(true, Ordering::Relaxed) {
        return;
    }
    let spawned = std::env::current_exe().and_then(|exe| {
        let mut cmd = child_cmd(&exe);
        cmd.arg("settings");
        for n in &pcs {
            cmd.arg("--pc").arg(n);
        }
        cmd.spawn()
    });
    match spawned {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
                SETTINGS_OPEN.store(false, Ordering::Relaxed);
            });
        }
        Err(e) => {
            SETTINGS_OPEN.store(false, Ordering::Relaxed);
            eprintln!("settings gagal dibuka: {e}");
        }
    }
}

/// Inti yang memegang mutex satu instance: tunggu event `Local\Zov.Quit` (dinyalakan Settings
/// setelah memulai inti baru), lalu keluar seperti menu Keluar. Event auto-reset dibuat setelah
/// mutex didapat, jadi sinyal untuk inti lama tidak mengenai inti baru.
pub fn listen_quit() {
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
    // SAFETY: nama diakhiri nol; tanpa atribut keamanan; auto-reset, mulai mati.
    let ev = unsafe { CreateEventW(std::ptr::null(), 0, 0, windows_sys::w!("Local\\Zov.Quit")) };
    if ev.is_null() {
        eprintln!("event keluar gagal dibuat");
        return;
    }
    // HANDLE pointer mentah tidak Send; dibawa sebagai angka.
    let ev = ev as usize;
    std::thread::spawn(move || {
        // SAFETY: handle milik proses ini dan tidak pernah ditutup.
        unsafe { WaitForSingleObject(ev as windows_sys::Win32::Foundation::HANDLE, INFINITE) };
        println!("diminta keluar oleh settings (jalan ulang)");
        tray::remove();
        std::process::exit(0);
    });
}

/// Satu baris menu pilih PC.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    label: String,
    /// `None` = semua PC.
    dest: Option<String>,
    checked: bool,
}

/// Menu pilih PC: "Semua PC", lalu nama dari `heard` dan `ips` (tanpa beda huruf besar/kecil
/// ASCII, urut abjad, ejaan pertama menang), dengan tanda di tujuan aktif.
fn entries(
    heard: &[(String, SocketAddr)],
    ips: &[(String, SocketAddr)],
    paused: &[SocketAddr],
    active: Option<&str>,
    lang: Lang,
) -> Vec<Entry> {
    // nama terdengar yang semua alamatnya pause diberi akhiran.
    let is_paused = |n: &str| {
        let mut addrs = heard
            .iter()
            .filter(|(h, _)| h.eq_ignore_ascii_case(n))
            .peekable();
        addrs.peek().is_some() && addrs.all(|(_, a)| paused.contains(a))
    };
    let mut names: Vec<&str> = Vec::new();
    for (n, _) in heard.iter().chain(ips) {
        if !names.iter().any(|x| x.eq_ignore_ascii_case(n)) {
            names.push(n);
        }
    }
    names.sort_by_key(|n| n.to_ascii_lowercase());
    let mut out = vec![Entry {
        label: t(lang, Key::AllPcs).to_string(),
        dest: None,
        checked: active.is_none(),
    }];
    out.extend(names.into_iter().map(|n| Entry {
        label: if is_paused(n) {
            i18n::fill(t(lang, Key::PeerPaused), &[n])
        } else {
            n.to_string()
        },
        dest: Some(n.to_string()),
        checked: active.is_some_and(|a| a.eq_ignore_ascii_case(n)),
    }));
    out
}

/// Teks menu Win32 menafsirkan `&` sebagai mnemonic.
fn menu_text(s: &str) -> String {
    s.replace('&', "&&")
}

/// Tampilkan menu di (x, y) layar dan jalankan pilihannya.
fn menu(x: i32, y: i32) {
    let Some((roster, ips, active)) = ctx(|c| (c.roster.clone(), c.ips.clone(), c.dest.clone()))
    else {
        return;
    };
    let (heard, paused) = {
        let r = net::lock(&roster);
        (r.heard(), r.paused())
    };
    let lang = i18n::lang();
    let list = entries(&heard, &ips, &paused, active.as_deref(), lang);
    let owner = tray::hwnd();
    // SAFETY: menu dibuat dan dibebaskan di sini; `owner` jendela milik thread ini; teks lebar
    // berakhiran nol hidup sampai AppendMenuW selesai (menyalinnya).
    let id = unsafe {
        let m = CreatePopupMenu();
        if m.is_null() {
            return;
        }
        let add = |flags: u32, id: usize, text: &str| {
            let w: Vec<u16> = menu_text(text).encode_utf16().chain([0]).collect();
            AppendMenuW(m, flags, id, w.as_ptr());
        };
        for (i, e) in list.iter().enumerate() {
            let check = if e.checked { MF_CHECKED } else { 0 };
            add(MF_STRING | check, ID_FIRST + i, &e.label);
        }
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        if let Some(s) = pause::off_schedule() {
            let line = i18n::fill(t(lang, Key::OffSchedule), &[&s.range()]);
            add(MF_STRING | MF_GRAYED, 0, &line);
        }
        if pause::manual() {
            add(MF_STRING | MF_GRAYED, 0, &paused_line(lang));
            add(MF_STRING, ID_RESUME, t(lang, Key::MenuResume));
        } else {
            let sub = CreatePopupMenu();
            if !sub.is_null() {
                for (i, (_, k)) in PAUSES.iter().enumerate() {
                    let w: Vec<u16> = t(lang, *k).encode_utf16().chain([0]).collect();
                    AppendMenuW(sub, MF_STRING, ID_PAUSE + i, w.as_ptr());
                }
                // Submenu ikut dibebaskan bersama `m` oleh DestroyMenu.
                add(MF_POPUP, sub as usize, t(lang, Key::MenuPause));
            }
        }
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        add(MF_STRING, ID_SETTINGS, t(lang, Key::MenuSettings));
        add(MF_STRING, ID_EXIT, t(lang, Key::MenuExit));
        // Tanpa ini menu tidak menutup saat klik di luar.
        SetForegroundWindow(owner);
        let id = TrackPopupMenu(
            m,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            x,
            y,
            0,
            owner,
            std::ptr::null(),
        );
        PostMessageW(owner, WM_NULL, 0, 0);
        DestroyMenu(m);
        id
    };
    let id = usize::try_from(id).unwrap_or(0);
    if id == ID_SETTINGS {
        let pcs = heard
            .into_iter()
            .map(|(n, _)| n)
            .filter(|n| valid_name(n))
            .collect();
        open_settings(pcs);
        return;
    }
    if id == ID_EXIT {
        println!("keluar dari menu");
        tray::remove();
        std::process::exit(0);
    }
    if id == ID_RESUME {
        println!("pause dilanjutkan dari menu");
        pause::set(0);
        refresh();
        return;
    }
    if let Some((mins, _)) = id.checked_sub(ID_PAUSE).and_then(|i| PAUSES.get(i)) {
        let until = match mins {
            0 => pause::FOREVER,
            m => pause::now().saturating_add(m * 60),
        };
        println!(
            "pause dari menu: {}",
            if *mins == 0 {
                "sampai dilanjutkan".to_string()
            } else {
                format!("{mins} menit")
            }
        );
        pause::set(until);
        refresh();
        return;
    }
    if let Some(e) = id
        .checked_sub(ID_FIRST)
        .and_then(|i| list.into_iter().nth(i))
    {
        println!("tujuan: {}", e.dest.as_deref().unwrap_or("semua"));
        ctx(|c| c.dest = e.dest);
        refresh();
    }
}

/// Baris status di menu saat pause.
fn paused_line(lang: Lang) -> String {
    let until = pause::until();
    if until == pause::FOREVER {
        return t(lang, Key::PausedForever).to_string();
    }
    let at = pause::clock(pause::local_secs(), pause::now(), until);
    i18n::fill(t(lang, Key::PausedUntil), &[&at])
}

fn tick() {
    if pause::update() {
        println!("pause: {}", if pause::paused() { "ya" } else { "tidak" });
    }
    // Jaring pengaman: tombol fisik sudah lepas tapi pesan lepasnya tidak sampai.
    if POINTER_DOWN.load(Ordering::Relaxed) && !hotkey::mouse_primary_down() {
        release();
    }
    widget::sync();
    tray::refresh();
    check_guard();
    // Diam = tik lambat (1 s); selama tombol ditahan, bicara, atau suara masuk = 250 ms.
    let busy = POINTER_DOWN.load(Ordering::Relaxed)
        || net::SENDING.load(Ordering::Relaxed)
        || net::receiving();
    let want = if busy { TICK_FAST_MS } else { TICK_SLOW_MS };
    if TIMER_MS.swap(want, Ordering::Relaxed) != want {
        set_tick(want);
    }
}

/// Ganti interval timer thread. Hasil `SetTimer` disimpan: kalau Windows memberi id baru, id itulah
/// yang dipakai berikutnya (tidak ada timer ganda).
fn set_tick(ms: u32) {
    // SAFETY: tanpa jendela; id timer thread yang sama diganti intervalnya.
    let id = unsafe {
        SetTimer(
            std::ptr::null_mut(),
            TIMER.load(Ordering::Relaxed),
            ms,
            None,
        )
    };
    if id != 0 {
        TIMER.store(id, Ordering::Relaxed);
    }
}

/// Bangunkan tik cepat sekarang (mis. tombol baru ditekan) tanpa menunggu tik lambat.
fn fast_tick() {
    if TIMER_MS.swap(TICK_FAST_MS, Ordering::Relaxed) != TICK_FAST_MS {
        set_tick(TICK_FAST_MS);
    }
}

/// Thread utama: daftar sudah terpasang di `hk`; buat tray dan widget, lalu loop pesan.
/// Hanya kembali (galat) kalau antrean pesan Windows mati; "Keluar" mengakhiri proses.
pub fn run(
    hk: Hotkeys,
    keys: Vec<(Option<String>, u32)>,
    roster: Arc<Mutex<Roster>>,
    ips: Vec<(String, SocketAddr)>,
    tx: mpsc::Sender<Cmd>,
    guard: Guard,
) -> Result<(), Box<dyn Error>> {
    let widget = guard.widget.clone();
    println!("widget: {widget}");
    let hidden = widget == Widget::Hidden;
    CTX.with(|c| {
        *c.borrow_mut() = Some(Ctx {
            roster,
            ips,
            tx,
            dest: None,
            guard,
            widget,
            muted: None,
            guard_at: None,
        });
    });
    tray::create()?;
    if !hidden && !widget::register_class() {
        eprintln!("widget taskbar tidak tersedia, tray tetap jalan");
    }
    // Timer milik thread (tanpa jendela): tetap hidup walau jendela widget ikut hancur.
    // SAFETY: tanpa jendela dan tanpa callback; pesan WM_TIMER ditangani di loop di bawah.
    let id = unsafe { SetTimer(std::ptr::null_mut(), 0, TICK_FAST_MS, None) };
    TIMER.store(id, Ordering::Relaxed);
    TIMER_MS.store(TICK_FAST_MS, Ordering::Relaxed);
    tick();
    let mut msg = MSG::default();
    loop {
        // SAFETY: `msg` valid dan ditulis oleh GetMessageW; hwnd null = semua pesan thread ini.
        let r = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if r <= 0 {
            return Err(t(i18n::lang(), Key::MsgLoopStopped).into());
        }
        if msg.hwnd.is_null() && msg.message == WM_TIMER {
            tick();
        } else if msg.hwnd.is_null() && msg.message == WM_HOTKEY {
            // Tap singkat atau pesan basi: hanya kalau tombolnya masih turun.
            let Some(i) = hk.index(msg.wParam).filter(|&i| hk.is_down(i)) else {
                continue;
            };
            if let Some((dest, vk)) = keys.get(i) {
                ctx(|c| {
                    let _ = c.tx.send(Cmd {
                        dest: dest.clone(),
                        source: Source::Tombol(*vk),
                    });
                });
            }
        } else {
            // SAFETY: `msg` dari GetMessageW.
            unsafe { DispatchMessageW(&msg) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(v: &[(&str, &str)]) -> Vec<(String, SocketAddr)> {
        v.iter()
            .map(|(n, a)| (n.to_string(), a.parse().unwrap()))
            .collect()
    }

    fn names(e: &[Entry]) -> Vec<&str> {
        e.iter().map(|e| e.label.as_str()).collect()
    }

    #[test]
    fn kosong_hanya_semua_dan_tercentang() {
        let e = entries(&[], &[], &[], None, Lang::Id);
        assert_eq!(
            e,
            vec![Entry {
                label: "Semua PC".into(),
                dest: None,
                checked: true
            }]
        );
    }

    #[test]
    fn gabung_urut_abjad_tanpa_ganda() {
        let heard = l(&[("kasir", "10.0.0.2:1"), ("Dapur", "10.0.0.3:1")]);
        let ips = l(&[("Kasir", "10.0.0.2:1"), ("gudang", "10.0.0.5:1")]);
        let e = entries(&heard, &ips, &[], None, Lang::Id);
        // Ejaan dari jaringan menang; urut tanpa beda huruf.
        assert_eq!(names(&e), ["Semua PC", "Dapur", "gudang", "kasir"]);
    }

    #[test]
    fn centang_di_tujuan_aktif_tanpa_beda_huruf() {
        let heard = l(&[("Kasir", "10.0.0.2:1"), ("Dapur", "10.0.0.3:1")]);
        let e = entries(&heard, &[], &[], Some("KASIR"), Lang::Id);
        let checked: Vec<_> = e.iter().filter(|e| e.checked).map(|e| &e.label).collect();
        assert_eq!(checked, ["Kasir"]);
        assert_eq!(e[2].dest.as_deref(), Some("Kasir"));
    }

    #[test]
    fn tujuan_aktif_yang_hilang_tidak_mencentang_apa_pun() {
        let e = entries(
            &l(&[("Dapur", "10.0.0.3:1")]),
            &[],
            &[],
            Some("Kasir"),
            Lang::Id,
        );
        assert!(e.iter().all(|e| !e.checked));
    }

    fn st(streaming: Option<bool>) -> Status {
        Status {
            streaming,
            ..Status::default()
        }
    }

    const NO_DEV: Option<Key> = Some(Key::MutedNoOutput);

    #[test]
    fn bisu_karena_device_output_hilang_saat_live_atau_tidak_terbaca() {
        let m = |s, found| muted_reason(&s, Some("Zov"), || found);
        assert_eq!(m(st(Some(true)), false), NO_DEV);
        assert_eq!(m(st(None), false), NO_DEV);
        assert_eq!(m(st(Some(false)), false), None);
        assert_eq!(m(st(Some(true)), true), None);
        // Tidak live: device tidak dicek sama sekali.
        assert_eq!(
            muted_reason(&st(Some(false)), Some("Zov"), || unreachable!()),
            None
        );
    }

    #[test]
    fn pc_pause_diberi_akhiran_kalau_semua_alamatnya_pause() {
        let heard = l(&[
            ("Kasir", "10.0.0.2:1"),
            ("Dapur", "10.0.0.3:1"),
            ("dapur", "10.0.0.4:1"),
        ]);
        let ips = l(&[("Gudang", "10.0.0.5:1")]);
        let p: Vec<SocketAddr> = vec!["10.0.0.2:1".parse().unwrap(), "10.0.0.3:1".parse().unwrap()];
        let e = entries(&heard, &ips, &p, Some("Kasir"), Lang::Id);
        assert_eq!(names(&e), ["Semua PC", "Dapur", "Gudang", "Kasir (pause)"]);
        // Tujuan tetap nama asli dan tetap tercentang.
        assert_eq!(e[3].dest.as_deref(), Some("Kasir"));
        assert!(e[3].checked);
        let e = entries(&heard, &ips, &p, None, Lang::En);
        assert_eq!(e[3].label, "Kasir (paused)");
    }

    #[test]
    fn ampersand_digandakan() {
        assert_eq!(menu_text("A&B && C"), "A&&B &&&& C");
        assert_eq!(menu_text("Kasir"), "Kasir");
    }
}
