//! `zov settings`: jendela Slint di proses sendiri (proses utama tidak memuat Slint). Teks
//! config baru disusun dari teks lama lewat `config::set`, hanya untuk isian yang berubah, divalidasi `config::parse`, lalu ditulis atomik. Kata sandi
//! tidak pernah diisi dari config, tidak dicetak, dan tidak masuk pesan galat.

mod autostart;

use crate::admin::{self, Elevate};
use crate::audio;
use crate::config::{self, Config, LangPref, Widget};
use crate::i18n::{self, fill, t, Key, Lang};
use crate::pause::{self, Schedule};
use crate::{stats, update};
use rtrb::{Consumer, RingBuffer};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use slint::{Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

slint::include_modules!();

/// Mode administrator sekarang nyala (task ada). Awalnya = proses ini elevated; diperbarui
/// setiap toggle berhasil. Menentukan cara `restart_core` memulai inti.
static ADMIN_ON: AtomicBool = AtomicBool::new(false);

/// Judul jendela; harus sama dengan `title` di ui/settings.slint (dipakai mencari jendela yang
/// sudah terbuka).
const TITLE: &str = "Zov · Push to talk Intercom LAN";

/// Nilai isian yang bisa diubah di jendela (tanpa kata sandi).
#[derive(Clone, Debug, PartialEq)]
struct Form {
    name: String,
    vol_normal: i32,
    vol_low: i32,
    output: Option<String>,
    mic: Option<String>,
    notif: bool,
    widget: Widget,
    lang: LangPref,
    obs_port: String,
    /// (nama PC, indeks tombol: 0 = tidak ada, 1..=24 = F1..F24). Baris pertama = "semua".
    keys: Vec<(String, i32)>,
    /// Jadwal jam aktif; `None` = tanpa jadwal.
    schedule: Option<Schedule>,
    /// `tombol.ambil`.
    grab: bool,
}

/// Urutan hari di Settings (Senin dulu) sebagai indeks bit `pause::DAYS`.
const DAY_ORDER: [usize; 7] = [1, 2, 3, 4, 5, 6, 0];
/// Jadwal yang ditampilkan saat config belum punya jadwal.
const DEFAULT_SCHEDULE: Schedule = Schedule {
    start: 8 * 60,
    end: 23 * 60,
    days: pause::EVERY_DAY,
};

/// Isian jadwal dari jendela -> jadwal. `Err` = jam salah atau tanpa hari.
fn schedule_from(on: bool, start: &str, end: &str, days: &[bool]) -> Result<Option<Schedule>, Key> {
    if !on {
        return Ok(None);
    }
    let (start, end) = pause::parse_range(&format!("{start}-{end}")).ok_or(Key::BadScheduleTime)?;
    let days = DAY_ORDER
        .iter()
        .zip(days)
        .filter(|(_, &on)| on)
        .fold(0u8, |b, (&i, _)| b | 1 << i);
    if days == 0 {
        return Err(Key::BadScheduleDays);
    }
    Ok(Some(Schedule { start, end, days }))
}

enum ObsPass<'a> {
    Keep,
    Clear,
    New(&'a str),
}

/// Nama unik (tanpa beda huruf besar/kecil ASCII), ejaan pertama menang.
fn merge_names<'a>(lists: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in lists {
        if !out.iter().any(|x| x.eq_ignore_ascii_case(n)) {
            out.push(n.to_string());
        }
    }
    out
}

/// Kode VK F1..F24 menjadi 1..=24; tidak ada = 0.
fn key_index(vk: Option<u32>) -> i32 {
    vk.and_then(|v| i32::try_from(v.checked_sub(0x6F)?).ok())
        .unwrap_or(0)
}

impl Form {
    /// Config belum ada atau tidak terbaca: bawaan, dengan satu baris tombol per PC di `pcs`.
    fn blank(pcs: &[String], name: &str) -> Form {
        let mut keys = vec![("semua".to_string(), 0)];
        keys.extend(
            merge_names(pcs.iter().map(String::as_str))
                .into_iter()
                .map(|n| (n, 0)),
        );
        Form {
            name: name.to_string(),
            vol_normal: 100,
            vol_low: 30,
            output: None,
            mic: None,
            notif: true,
            widget: Widget::All,
            lang: LangPref::Auto,
            obs_port: "4455".to_string(),
            keys,
            schedule: None,
            grab: true,
        }
    }

    fn from_config(c: &Config, pcs: &[String]) -> Form {
        let names = merge_names(
            c.hotkeys
                .iter()
                .map(|(n, _)| n.as_str())
                .chain(c.ips.iter().map(|(n, _)| n.as_str()))
                .chain(pcs.iter().map(String::as_str)),
        );
        let mut keys = vec![("semua".to_string(), key_index(c.hotkey_all))];
        keys.extend(names.into_iter().map(|n| {
            let vk = c
                .hotkeys
                .iter()
                .find(|(p, _)| p.eq_ignore_ascii_case(&n))
                .map(|h| h.1);
            (n, key_index(vk))
        }));
        Form {
            name: c.name.clone(),
            vol_normal: i32::from(c.volume_normal),
            vol_low: i32::from(c.volume_low),
            output: c.output.clone(),
            mic: c.mic.clone(),
            notif: c.guard_notif,
            widget: c.widget.clone(),
            lang: c.lang,
            obs_port: c.obs_port.to_string(),
            keys,
            schedule: c.schedule,
            grab: c.grab_keys,
        }
    }
}

fn put(t: &mut String, key: &str, v: Option<&str>) {
    *t = config::set(t, key, v);
}

/// Teks config baru: hanya isian yang beda dari `old` yang ditulis; sisanya (komentar, `ip.*`,
/// `headset`, urutan) tetap. Kata sandi kosong = tidak diubah.
fn apply(text: &str, old: &Form, new: &Form, pass: &str, obs: ObsPass) -> String {
    let mut t = text.to_string();
    if new.name != old.name {
        let name = Some(new.name.as_str()).filter(|n| !n.is_empty());
        put(&mut t, "nama", name);
    }
    if !pass.is_empty() {
        put(&mut t, "kata_sandi", Some(pass));
    }
    if new.vol_normal != old.vol_normal {
        put(&mut t, "volume.normal", Some(&new.vol_normal.to_string()));
    }
    if new.vol_low != old.vol_low {
        put(&mut t, "volume.kecil", Some(&new.vol_low.to_string()));
    }
    if new.output != old.output {
        put(&mut t, "output", new.output.as_deref());
    }
    if new.mic != old.mic {
        put(&mut t, "mic", new.mic.as_deref());
    }
    if new.notif != old.notif {
        let v = if new.notif { "ya" } else { "tidak" };
        put(&mut t, "guard.notif", Some(v));
    }
    if new.widget != old.widget {
        put(&mut t, "widget", Some(&new.widget.to_string()));
    }
    if new.lang != old.lang {
        put(&mut t, "bahasa", Some(new.lang.as_str()));
    }
    if new.obs_port != old.obs_port {
        let port = Some(new.obs_port.as_str()).filter(|p| !p.is_empty());
        put(&mut t, "obs.port", port);
    }
    if new.grab != old.grab {
        put(
            &mut t,
            "tombol.ambil",
            Some(if new.grab { "ya" } else { "tidak" }),
        );
    }
    if new.schedule != old.schedule {
        let s = new.schedule;
        put(&mut t, "jadwal", s.map(|s| s.range()).as_deref());
        let days = s
            .filter(|s| s.days != pause::EVERY_DAY)
            .map(|s| pause::days_text(s.days));
        put(&mut t, "jadwal.hari", days.as_deref());
    }
    match obs {
        ObsPass::Keep => {}
        ObsPass::Clear => put(&mut t, "obs.kata_sandi", None),
        ObsPass::New(p) => put(&mut t, "obs.kata_sandi", Some(p)),
    }
    for (i, (name, k)) in new.keys.iter().enumerate() {
        if old.keys.get(i).map(|o| o.1) == Some(*k) {
            continue;
        }
        let key = if i == 0 {
            "hotkey.semua".to_string()
        } else {
            format!("hotkey.{name}")
        };
        put(&mut t, &key, (*k > 0).then(|| format!("F{k}")).as_deref());
    }
    t
}

/// Nama device output Windows (cara yang sama dengan `audio`), tanpa ganda.
fn output_names() -> Vec<String> {
    use cpal::traits::HostTrait;
    device_names(cpal::default_host().output_devices())
}

/// Nama device input (mic) Windows, tanpa ganda.
fn input_names() -> Vec<String> {
    use cpal::traits::HostTrait;
    device_names(cpal::default_host().input_devices())
}

fn device_names<I: Iterator<Item = cpal::Device>, E>(devices: Result<I, E>) -> Vec<String> {
    use cpal::traits::DeviceTrait;
    let Ok(devices) = devices else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for n in devices.filter_map(|d| d.description().ok().map(|d| d.name().to_string())) {
        // Nama dengan karakter kontrol tidak bisa ditulis ke config; jangan ditawarkan.
        if !has_control(&n) && !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// Isian teks yang akan ditulis berisi baris baru/karakter kontrol (bisa menyisipkan kunci lain).
/// Nama device output dan mic ikut dicek: datang dari Windows, tidak tepercaya.
fn bad_field(new: &Form, pass: &str, obs_pass: &str) -> bool {
    let output = new.output.as_deref().unwrap_or_default();
    let mic = new.mic.as_deref().unwrap_or_default();
    [
        new.name.as_str(),
        new.obs_port.as_str(),
        pass,
        obs_pass,
        output,
        mic,
    ]
    .iter()
    .any(|s| has_control(s))
}

/// Pilihan bahasa di ComboBox: 0 Otomatis, 1 Indonesia, 2 English.
fn lang_from_index(i: i32) -> LangPref {
    match i {
        1 => LangPref::Id,
        2 => LangPref::En,
        _ => LangPref::Auto,
    }
}

fn lang_index(p: LangPref) -> i32 {
    match p {
        LangPref::Auto => 0,
        LangPref::Id => 1,
        LangPref::En => 2,
    }
}

/// Pilihan ComboBox (indeks 0 = "Default Windows") menjadi nama device; `None` = default.
fn pick(index: i32, names: &[String]) -> Option<String> {
    usize::try_from(index)
        .ok()
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| names.get(i))
        .cloned()
}

/// Daftar pilihan ComboBox: `default` ("Default Windows"), lalu nama device; `saved` yang tidak
/// ada tetap ditampilkan. Mengembalikan (daftar nama, teks pilihan, indeks terpilih).
fn choices(
    mut names: Vec<String>,
    saved: Option<&String>,
    default: &str,
) -> (Vec<String>, ModelRc<SharedString>, i32) {
    if let Some(o) = saved.filter(|o| !names.contains(o)) {
        names.push(o.clone());
    }
    let mut shown = vec![SharedString::from(default)];
    shown.extend(names.iter().map(|n| SharedString::from(n.as_str())));
    let index = saved
        .and_then(|o| names.iter().position(|n| n == o))
        .map_or(0, |i| i + 1);
    let index = i32::try_from(index).unwrap_or(0);
    (names, ModelRc::new(VecModel::from(shown)), index)
}

/// Satu monitor yang terhubung: (nama `DISPLAYn`, lebar, tinggi, utama?).
type Mon = (String, i32, i32, bool);

/// Monitor yang sedang terhubung, urut nomor `DISPLAYn`.
fn monitors() -> Vec<Mon> {
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
    };
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
        // SAFETY: `data` adalah `&mut Vec<Mon>` dari `monitors`, hidup selama enumerasi.
        let out = unsafe { &mut *(data as *mut Vec<Mon>) };
        // SAFETY: struct milik kita, `cbSize` sesuai ukuran MONITORINFOEXW.
        let (ok, i) = unsafe {
            let mut i: MONITORINFOEXW = std::mem::zeroed();
            i.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            let ok = GetMonitorInfoW(m, (&mut i as *mut MONITORINFOEXW).cast::<MONITORINFO>());
            (ok != 0, i)
        };
        if ok {
            let len = i.szDevice.iter().position(|&c| c == 0).unwrap_or(32);
            let name = String::from_utf16_lossy(&i.szDevice[..len]);
            let r = i.monitorInfo.rcMonitor;
            out.push((
                name.trim_start_matches(r"\\.\").to_ascii_uppercase(),
                r.right - r.left,
                r.bottom - r.top,
                i.monitorInfo.dwFlags & 1 != 0, // MONITORINFOF_PRIMARY
            ));
        }
        1
    }
    let mut out: Vec<Mon> = Vec::new();
    // SAFETY: callback hanya dipanggil selama panggilan ini; `out` hidup lebih lama.
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(each),
            &mut out as *mut Vec<Mon> as LPARAM,
        );
    }
    out.sort_by_key(|m| (m.0.len(), m.0.clone()));
    out
}

/// Pilihan widget: "Semua monitor", "Sembunyi", lalu tiap monitor; `saved` yang monitornya tidak
/// terhubung tetap tampil. Mengembalikan (nilai tiap pilihan, teks tampil, indeks terpilih).
fn widget_choices(mons: &[Mon], saved: &Widget, l: Lang) -> (Vec<Widget>, Vec<String>, i32) {
    let mut values = vec![Widget::All, Widget::Hidden];
    let mut shown = vec![
        t(l, Key::WidgetAll).to_string(),
        t(l, Key::WidgetHidden).to_string(),
    ];
    for (n, w, h, main) in mons {
        values.push(Widget::Monitor(n.clone()));
        let tail = if *main { t(l, Key::Primary) } else { "" };
        shown.push(format!("{n} \u{b7} {w}x{h}{tail}"));
    }
    if !values.contains(saved) {
        values.push(saved.clone());
        shown.push(saved.to_string());
    }
    let index = values.iter().position(|v| v == saved).unwrap_or(0);
    (values, shown, i32::try_from(index).unwrap_or(0))
}

/// Mic yang sedang ditahan untuk tes: `Stream` hidup = mic terbuka; di-drop = tertutup.
struct MicTest {
    _stream: cpal::Stream,
    rx: Consumer<f32>,
    start: Instant,
}

/// Batas tes mic: Windows bisa menelan lepas tombol (Alt+Tab, UAC, Win+L), jadi mic tes
/// ditutup sendiri setelah ini walau `pressed` belum turun.
const MIC_TEST_MAX: Duration = Duration::from_secs(15);

/// Kosongkan antrean mic dan kembalikan sampel terbesar (nilai mutlak).
fn drain_peak(rx: &mut Consumer<f32>) -> f32 {
    let mut peak = 0f32;
    while let Ok(x) = rx.pop() {
        peak = peak.max(x.abs());
    }
    peak
}

/// Galat tes tampil di teks galat jendela; sukses hanya menghapus galat tes.
fn test_error(ui: &SettingsWindow, what: Key, e: Option<&dyn std::fmt::Display>) {
    let l = i18n::lang();
    match e {
        Some(e) => ui.set_error(format!("{}: {e}", t(l, what)).into()),
        None => {
            let cur = ui.get_error();
            if [Key::TestMic, Key::TestOutput]
                .iter()
                .any(|k| cur.starts_with(t(l, *k)))
            {
                ui.set_error(SharedString::new());
            }
        }
    }
}

/// Susun, validasi, lalu tulis. Galat = pesan statis untuk jendela (tanpa isi isian).
fn save(
    ui: &SettingsWindow,
    rows: &VecModel<HotkeyRow>,
    old: &Form,
    pick_from: (&[String], &[String], &[Widget]),
    path: &Path,
    text: Option<&str>,
) -> Result<(Form, String), String> {
    let (outputs, mics, widgets) = pick_from;
    let mut new = old.clone();
    new.name = ui.get_pc_name().trim().to_string();
    new.vol_normal = ui.get_vol_normal();
    new.vol_low = ui.get_vol_low();
    new.output = pick(ui.get_output_index(), outputs);
    new.mic = pick(ui.get_mic_index(), mics);
    new.notif = ui.get_guard_notif();
    new.grab = ui.get_grab_keys();
    if let Some(w) = usize::try_from(ui.get_widget_index())
        .ok()
        .and_then(|i| widgets.get(i))
    {
        new.widget = w.clone();
    }
    new.lang = lang_from_index(ui.get_lang_index());
    new.obs_port = ui.get_obs_port().trim().to_string();
    let days: Vec<bool> = ui.get_sched_days().iter().collect();
    new.schedule = schedule_from(
        ui.get_sched_on(),
        ui.get_sched_start().trim(),
        ui.get_sched_end().trim(),
        &days,
    )
    .map_err(|k| t(i18n::lang(), k).to_string())?;
    for (i, k) in new.keys.iter_mut().enumerate() {
        if let Some(r) = rows.row_data(i) {
            k.1 = r.key;
        }
    }
    let pass = ui.get_pass().to_string();
    let obs_pass = ui.get_obs_pass().to_string();
    if bad_field(&new, &pass, &obs_pass) {
        return Err(t(i18n::lang(), Key::BadField).into());
    }
    let obs = if ui.get_obs_clear() {
        ObsPass::Clear
    } else if obs_pass.is_empty() {
        ObsPass::Keep
    } else {
        ObsPass::New(&obs_pass)
    };
    let new_text = apply(text.unwrap_or(""), old, &new, &pass, obs);
    drop((pass, obs_pass));
    let host = std::env::var("COMPUTERNAME").unwrap_or_default();
    config::parse(&new_text, &host).map_err(|e| e.to_string())?;
    config::write_atomic(path, &new_text)
        .map_err(|e| fill(t(i18n::lang(), Key::WriteFail), &[&e.to_string()]))?;
    ui.set_pass(SharedString::new());
    ui.set_obs_pass(SharedString::new());
    ui.set_obs_clear(false);
    Ok((new, new_text))
}

/// Ukuran jendela (logis, px). Harus sama dengan `SettingsWindow` di ui/settings.slint.
const WINDOW_SIZE: (f64, f64) = (760.0, 520.0);

thread_local! {
    /// Rect saran Windows selama winit menangani `WM_DPICHANGED` (lihat `dpi_subclass`).
    static DPI_RECT: Cell<Option<windows_sys::Win32::Foundation::RECT>> = const { Cell::new(None) };
}

/// Selama winit menangani `WM_DPICHANGED`, arahkan `SetWindowPos`-nya ke rect saran Windows.
/// winit 0.30.13 memasang rect hitungannya sendiri; menarik jendela dari kiri title bar ke monitor
/// kiri membuat rect itu sebagian besar masih di monitor lama, Windows memicu perubahan DPI kedua
/// di tengah handler, dan ukuran diskalakan dua kali (rust-windowing/winit#4041).
/// Batas: hapus setelah Slint memakai winit >= 0.31.
unsafe extern "system" fn dpi_subclass(
    h: windows_sys::Win32::Foundation::HWND,
    m: u32,
    wp: windows_sys::Win32::Foundation::WPARAM,
    lp: windows_sys::Win32::Foundation::LPARAM,
    _id: usize,
    _data: usize,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::Shell::DefSubclassProc;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SWP_NOMOVE, SWP_NOSIZE, WINDOWPOS, WM_DPICHANGED, WM_WINDOWPOSCHANGING,
    };
    match m {
        WM_DPICHANGED if lp != 0 => {
            // SAFETY: untuk WM_DPICHANGED, lParam menunjuk RECT saran yang valid selama pesan ini.
            DPI_RECT.with(|c| c.set(Some(unsafe { *(lp as *const RECT) })));
            // SAFETY: meneruskan pesan asli dengan argumen asli.
            let res = unsafe { DefSubclassProc(h, m, wp, lp) };
            DPI_RECT.with(|c| c.set(None));
            res
        }
        WM_WINDOWPOSCHANGING if lp != 0 => {
            if let Some(r) = DPI_RECT.with(Cell::get) {
                // SAFETY: untuk WM_WINDOWPOSCHANGING, lParam menunjuk WINDOWPOS yang valid dan
                // boleh diubah selama pesan ini.
                let pos = unsafe { &mut *(lp as *mut WINDOWPOS) };
                pos.x = r.left;
                pos.y = r.top;
                pos.cx = r.right - r.left;
                pos.cy = r.bottom - r.top;
                pos.flags &= !(SWP_NOMOVE | SWP_NOSIZE);
            }
            // SAFETY: meneruskan pesan asli dengan argumen asli.
            unsafe { DefSubclassProc(h, m, wp, lp) }
        }
        // SAFETY: meneruskan pesan asli dengan argumen asli.
        _ => unsafe { DefSubclassProc(h, m, wp, lp) },
    }
}

/// Jaga ukuran jendela tetap `WINDOW_SIZE` antar monitor beda skala: pasang `dpi_subclass` pada
/// event winit pertama, lalu setelah tiap perubahan skala/ukuran (setelah Slint selesai)
/// kembalikan ukuran kalau melenceng.
/// Batas: hapus setelah Slint memakai winit >= 0.31.
fn keep_size_across_dpi(w: &SettingsWindow) {
    use slint::winit_030::{winit, EventResult, WinitWindowAccessor};
    use winit::event::WindowEvent as E;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let weak = w.as_weak();
    let mut hooked = false;
    w.window().on_winit_window_event(move |win, ev| {
        if !hooked {
            hooked = true;
            win.with_winit_window(|ww| {
                if let Ok(RawWindowHandle::Win32(h)) = ww.window_handle().map(|x| x.as_raw()) {
                    // SAFETY: HWND milik jendela ini, hidup selama jendela; callback `dpi_subclass`
                    // bertanda tangan sesuai SUBCLASSPROC.
                    let ok = unsafe {
                        windows_sys::Win32::UI::Shell::SetWindowSubclass(
                            h.hwnd.get() as windows_sys::Win32::Foundation::HWND,
                            Some(dpi_subclass),
                            1,
                            0,
                        )
                    };
                    if ok == 0 {
                        eprintln!("settings: subclass DPI gagal dipasang");
                    }
                }
            });
        }
        if matches!(ev, E::ScaleFactorChanged { .. } | E::Resized(_)) {
            let weak = weak.clone();
            Timer::single_shot(Duration::from_millis(50), move || {
                let Some(w) = weak.upgrade() else { return };
                w.window().with_winit_window(|ww| {
                    let want = winit::dpi::LogicalSize::new(WINDOW_SIZE.0, WINDOW_SIZE.1)
                        .to_physical::<u32>(ww.scale_factor());
                    let have = ww.inner_size();
                    // Toleransi 1 px untuk pembulatan, supaya ukuran yang benar tidak memicu ulang.
                    if have.width.abs_diff(want.width) > 1 || have.height.abs_diff(want.height) > 1
                    {
                        let _ = ww.request_inner_size(want);
                    }
                });
            });
        }
        EventResult::Propagate
    });
}

/// Buka jendela dan tunggu sampai ditutup. Simpan tidak menutup jendela: config ditulis lalu
/// inti dijalankan ulang (`restart_core`). Satu jendela per sesi: kalau sudah ada, jendela itu
/// dibawa ke depan. `pcs` = nama PC yang sedang terdengar; ikut jadi baris di halaman Tombol.
pub fn run(pcs: &[String]) -> Result<(), Box<dyn Error>> {
    if !single_window() {
        focus_existing();
        return Ok(());
    }
    ADMIN_ON.store(admin::is_elevated(), Ordering::Relaxed);
    let path = config::path()?;
    let text = config::read_text(&path)?;
    let host = std::env::var("COMPUTERNAME").unwrap_or_default();
    let l = i18n::lang();
    let mut note = String::new();
    let old = match text.as_deref().map(|t| config::parse(t, &host)) {
        Some(Ok(c)) => Form::from_config(&c, pcs),
        Some(Err(e)) => {
            note = fill(t(l, Key::ConfigNow), &[&e.to_string()]);
            Form::blank(pcs, &host)
        }
        // Config belum ada: Nama diisi nama komputer, dan ikut ditulis saat simpan.
        None => Form::blank(pcs, ""),
    };
    let mut shown = old.clone();
    if text.is_none() {
        shown.name = host;
    }

    let default = t(l, Key::DefaultWindows);
    let (outputs, out_choices, out_index) = choices(output_names(), shown.output.as_ref(), default);
    let (mics, mic_choices, mic_index) = choices(input_names(), shown.mic.as_ref(), default);

    let (widgets, widget_shown, widget_index) = widget_choices(&monitors(), &shown.widget, l);

    let ui = SettingsWindow::new()?;
    keep_size_across_dpi(&ui);
    apply_strings(&ui, l);
    ui.set_langs(ModelRc::new(VecModel::from(vec![
        SharedString::from(t(l, Key::LangAuto)),
        SharedString::from(t(l, Key::LangId)),
        SharedString::from(t(l, Key::LangEn)),
    ])));
    ui.set_lang_index(lang_index(shown.lang));
    ui.set_widgets(ModelRc::new(VecModel::from(
        widget_shown
            .iter()
            .map(|s| SharedString::from(s.as_str()))
            .collect::<Vec<_>>(),
    )));
    ui.set_widget_index(widget_index);
    ui.set_pc_name(shown.name.as_str().into());
    ui.set_autostart(autostart::enabled());
    ui.set_version(env!("CARGO_PKG_VERSION").into());
    ui.set_vol_normal(shown.vol_normal);
    ui.set_vol_low(shown.vol_low);
    ui.set_outputs(out_choices);
    ui.set_output_index(out_index);
    ui.set_mics(mic_choices);
    ui.set_mic_index(mic_index);
    ui.set_guard_notif(shown.notif);
    ui.set_grab_keys(shown.grab);
    ui.set_obs_port(shown.obs_port.as_str().into());
    let peers = merge_names(pcs.iter().map(String::as_str));
    ui.set_peers_status(peers_status(peers.len(), l).into());
    ui.set_peers(ModelRc::new(VecModel::from(
        peers
            .iter()
            .map(|n| SharedString::from(n.as_str()))
            .collect::<Vec<_>>(),
    )));
    let sched = shown.schedule.unwrap_or(DEFAULT_SCHEDULE);
    let hhmm = |m: u16| SharedString::from(format!("{:02}:{:02}", m / 60, m % 60));
    ui.set_sched_on(shown.schedule.is_some());
    ui.set_sched_start(hhmm(sched.start));
    ui.set_sched_end(hhmm(sched.end));
    let days = Rc::new(VecModel::from(
        DAY_ORDER
            .iter()
            .map(|&i| sched.days & (1 << i) != 0)
            .collect::<Vec<_>>(),
    ));
    ui.set_sched_days(ModelRc::from(days.clone()));
    ui.on_day_toggled(move |i, on| {
        if let Ok(i) = usize::try_from(i) {
            if i < days.row_count() {
                days.set_row_data(i, on);
            }
        }
    });
    let mut key_names = vec![SharedString::from(t(l, Key::KeyNone))];
    key_names.extend((1..=24).map(|n| SharedString::from(format!("F{n}"))));
    ui.set_key_names(ModelRc::new(VecModel::from(key_names)));
    let rows = Rc::new(VecModel::from(
        shown
            .keys
            .iter()
            .enumerate()
            .map(|(i, (n, k))| HotkeyRow {
                name: if i == 0 {
                    t(l, Key::AllPcs)
                } else {
                    n.as_str()
                }
                .into(),
                key: *k,
            })
            .collect::<Vec<_>>(),
    ));
    ui.set_hotkeys(ModelRc::from(rows.clone()));
    ui.set_error(note.into());

    let picked = rows.clone();
    ui.on_hotkey_picked(move |i, k| {
        let Ok(i) = usize::try_from(i) else { return };
        if let Some(mut r) = picked.row_data(i) {
            r.key = k;
            picked.set_row_data(i, r);
        }
    });

    let weak = ui.as_weak();
    ui.on_autostart_toggled(move |on| {
        let Some(ui) = weak.upgrade() else { return };
        match autostart::set(on) {
            Ok(()) => ui.set_error(SharedString::new()),
            Err(code) => {
                ui.set_autostart(!on);
                let msg = fill(t(l, Key::AutostartFail), &[&code.to_string()]);
                ui.set_error(msg.into());
            }
        }
    });

    setup_admin(&ui, l);

    // Tes mic: mic hanya terbuka selama tombol ditahan.
    let mic_test: Rc<RefCell<Option<MicTest>>> = Rc::default();
    let mic_timer = Rc::new(Timer::default());
    let (weak, state, mics_t) = (ui.as_weak(), mic_test.clone(), mics.clone());
    ui.on_mic_test(move |down| {
        let Some(ui) = weak.upgrade() else { return };
        if !down {
            state.borrow_mut().take();
            mic_timer.stop();
            ui.set_mic_level(0.0);
            return;
        }
        let (tx, rx) = RingBuffer::new(audio::QUEUE);
        let name = pick(ui.get_mic_index(), &mics_t);
        // Tes tidak ikut fallback ke mic default: bar yang bergerak harus dari mic yang dipilih.
        if name.as_deref().is_some_and(|n| !audio::input_exists(n)) {
            test_error(&ui, Key::TestMic, Some(&t(l, Key::MicMissing)));
            return;
        }
        match audio::open_mic(tx, audio::Delay::default(), name.as_deref()) {
            Ok(stream) => {
                test_error(&ui, Key::TestMic, None);
                *state.borrow_mut() = Some(MicTest {
                    _stream: stream,
                    rx,
                    start: Instant::now(),
                });
                let (weak, state, timer) = (ui.as_weak(), state.clone(), Rc::downgrade(&mic_timer));
                mic_timer.start(TimerMode::Repeated, Duration::from_millis(50), move || {
                    let Some(ui) = weak.upgrade() else { return };
                    let mut s = state.borrow_mut();
                    match s.as_mut() {
                        Some(t) if t.start.elapsed() < MIC_TEST_MAX => {
                            ui.set_mic_level(drain_peak(&mut t.rx).clamp(0.0, 1.0));
                        }
                        _ => {
                            if s.take().is_some() {
                                test_error(&ui, Key::TestMic, Some(&t(l, Key::MicTimeout)));
                            }
                            ui.set_mic_level(0.0);
                            if let Some(timer) = timer.upgrade() {
                                timer.stop();
                            }
                        }
                    }
                });
            }
            Err(e) => test_error(&ui, Key::TestMic, Some(&e)),
        }
    });

    // Tes output: nada 1 s ke device yang dipilih; stream ditutup setelah 1,3 s.
    let tone: Rc<RefCell<Option<cpal::Stream>>> = Rc::default();
    let tone_timer = Timer::default();
    let (weak, state, outs_t) = (ui.as_weak(), tone.clone(), outputs.clone());
    ui.on_output_test(move || {
        let Some(ui) = weak.upgrade() else { return };
        if state.borrow().is_some() {
            return;
        }
        let samples = audio::test_tone(0.1);
        let (mut tx, rx) = RingBuffer::new(samples.len());
        if tx.push_entire_slice(&samples).is_err() {
            return;
        }
        let name = pick(ui.get_output_index(), &outs_t);
        let opened = audio::open_speaker(
            rx,
            audio::Delay::default(),
            Arc::new(AtomicBool::new(false)),
            name.as_deref(),
        );
        match opened {
            Ok(stream) => {
                test_error(&ui, Key::TestOutput, None);
                *state.borrow_mut() = Some(stream);
                let state = state.clone();
                tone_timer.start(
                    TimerMode::SingleShot,
                    Duration::from_millis(1300),
                    move || {
                        state.borrow_mut().take();
                    },
                );
            }
            Err(e) => test_error(&ui, Key::TestOutput, Some(&e)),
        }
    });

    // Simpan berikutnya membandingkan dengan isi yang baru ditulis, supaya kata sandi yang baru
    // diganti tidak tertimpa teks lama.
    let (old, text) = (RefCell::new(old), RefCell::new(text));
    let weak = ui.as_weak();
    ui.on_save(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_status(SharedString::new());
        let result = save(
            &ui,
            &rows,
            &old.borrow(),
            (&outputs, &mics, &widgets),
            &path,
            text.borrow().as_deref(),
        );
        match result {
            Ok((form, new_text)) => {
                *old.borrow_mut() = form;
                *text.borrow_mut() = Some(new_text);
                restart_and_report(&ui, l, Key::Saved);
            }
            Err(msg) => ui.set_error(msg.into()),
        }
    });
    ui.on_report_issue(move || {
        let os = stats::os_name(stats::windows_build());
        open_url(&issue_url(env!("CARGO_PKG_VERSION"), os, l));
    });
    ui.on_open_log(|| match config::path() {
        Ok(p) => {
            if let Some(dir) = p.parent() {
                open_url(&dir.display().to_string());
            }
        }
        Err(e) => eprintln!("folder log tidak ditemukan: {e}"),
    });
    ui.on_open_link(|i| {
        if let Some(url) = usize::try_from(i).ok().and_then(|i| LINKS.get(i)) {
            open_url(url);
        }
    });
    setup_update(&ui, l);
    let weak = ui.as_weak();
    ui.on_cancel(move || {
        if let Some(ui) = weak.upgrade() {
            let _ = ui.hide();
        }
    });

    ui.run()?;
    // Jendela ditutup saat tombol tes mic masih ditahan: mic ikut ditutup.
    mic_test.borrow_mut().take();
    Ok(())
}

/// Jalankan ulang inti lalu tulis hasilnya di bawah jendela: `ok` kalau berhasil, pesan merah
/// kalau gagal (config tetap tersimpan).
fn restart_and_report(ui: &SettingsWindow, l: Lang, ok: Key) {
    match restart_core() {
        Ok(()) => {
            ui.set_error(SharedString::new());
            ui.set_status(t(l, ok).into());
            // Simpan cepat berikutnya bisa jatuh saat inti baru belum membuat event.
            ui.set_save_busy(true);
            let weak = ui.as_weak();
            Timer::single_shot(Duration::from_secs(2), move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_save_busy(false);
                }
            });
        }
        Err(e) => ui.set_error(fill(t(l, Key::RestartFail), &[&e.to_string()]).into()),
    }
}

/// Mulai inti baru, lalu minta inti yang sedang jalan keluar (event `Local\Zov.Quit`, lihat
/// `ui::listen_quit`). Inti baru menunggu inti lama melepas mutex. Proses elevated dengan mode
/// admin mati memulai lewat Explorer (tanpa hak admin); selain itu `run --ulang`, yang kalau mode
/// admin nyala dan proses ini biasa menyerahkan diri ke task. Event dibuka sebelum memulai: inti
/// admin yang tidak bisa disinyal dari proses biasa = galat tanpa memulai apa pun. Gagal memulai =
/// inti lama tidak disuruh keluar.
fn restart_core() -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED};
    use windows_sys::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
    // SAFETY: nama diakhiri nol; handle dicek null dan ditutup di semua jalur di bawah.
    let ev = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, windows_sys::w!("Local\\Zov.Quit")) };
    // SAFETY: dibaca langsung setelah OpenEventW di thread yang sama.
    if ev.is_null() && unsafe { GetLastError() } == ERROR_ACCESS_DENIED {
        return Err(std::io::Error::other(t(i18n::lang(), Key::RestartElevated)));
    }
    let started = start_core();
    if !ev.is_null() {
        // SAFETY: `ev` handle valid milik proses ini; ditutup sekali.
        unsafe {
            if started.is_ok() {
                SetEvent(ev);
            }
            CloseHandle(ev);
        }
    }
    started
}

/// Bagian "mulai inti baru" dari `restart_core`.
fn start_core() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    if admin::is_elevated() && !ADMIN_ON.load(Ordering::Relaxed) {
        admin::open_unelevated(&exe.to_string_lossy())?;
    } else {
        use std::process::{Command, Stdio};
        Command::new(exe)
            .args(["run", "--ulang"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
    }
    Ok(())
}

/// Pegang mutex `Local\Zov.Settings` selama proses hidup. `false` = jendela lain sudah terbuka
/// (termasuk milik proses admin, yang ditolak dengan access denied).
fn single_window() -> bool {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::Threading::CreateMutexW;
    // SAFETY: nama diakhiri nol; tanpa atribut keamanan; handle sengaja dibiarkan hidup.
    let h = unsafe { CreateMutexW(std::ptr::null(), 0, windows_sys::w!("Local\\Zov.Settings")) };
    // SAFETY: dibaca langsung setelah CreateMutexW di thread yang sama.
    let err = unsafe { GetLastError() };
    // Gagal membuat mutex karena alasan lain: tetap buka jendela.
    !matches!(
        admin::mutex_state(!h.is_null(), err),
        admin::MutexState::Taken
    )
}

/// Bawa jendela Settings yang sudah terbuka ke depan.
fn focus_existing() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };
    let title: Vec<u16> = TITLE.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `title` berakhiran nol dan hidup selama panggilan; hwnd dicek null.
    unsafe {
        let w = FindWindowW(std::ptr::null(), title.as_ptr());
        if !w.is_null() {
            ShowWindow(w, SW_RESTORE);
            SetForegroundWindow(w);
        }
    }
}

/// Baris "Jalankan sebagai administrator". Nonaktif kalau bukan pemasangan semua pengguna atau
/// user bukan administrator. Toggle menjalankan `zov admin on|off` lewat UAC di thread latar.
fn setup_admin(ui: &SettingsWindow, l: Lang) {
    ui.set_admin(admin::is_elevated());
    let block = if !admin::exe_in_program_files() {
        Some(Key::AdminNeedAllUsers)
    } else if !admin::user_is_admin() {
        Some(Key::AdminNeedAdmin)
    } else {
        None
    };
    ui.set_admin_enabled(block.is_none());
    if let Some(k) = block {
        ui.set_admin_status(t(l, k).into());
        return;
    }
    let weak = ui.as_weak();
    ui.on_admin_toggled(move |on| {
        let Some(ui) = weak.upgrade() else { return };
        // Satu UAC sekali waktu: nonaktif sampai hasilnya datang.
        ui.set_admin_enabled(false);
        ui.set_admin_status(SharedString::new());
        let weak = weak.clone();
        std::thread::spawn(move || {
            let result = admin::run_elevated(on);
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_admin_enabled(true);
                let say = match result {
                    Elevate::Done => {
                        ADMIN_ON.store(on, Ordering::Relaxed);
                        // Belum ada config (pembukaan pertama): inti mulai saat Simpan.
                        let have = config::path()
                            .and_then(|p| config::read_text(&p))
                            .is_ok_and(|t| t.is_some());
                        if have {
                            restart_and_report(&ui, l, Key::AdminApplied);
                        }
                        String::new()
                    }
                    Elevate::Cancelled => {
                        ui.set_admin(!on);
                        t(l, Key::AdminCancelled).to_string()
                    }
                    Elevate::Failed(code) => {
                        ui.set_admin(!on);
                        fill(t(l, Key::AdminFail), &[&code.to_string()])
                    }
                };
                ui.set_admin_status(say.into());
            });
        });
    });
}

/// Rilis terakhir hasil cek; dibaca thread latar dan callback UI.
static RELEASE: Mutex<Option<update::Release>> = Mutex::new(None);

fn release() -> Option<update::Release> {
    RELEASE.lock().ok().and_then(|r| r.clone())
}

/// Cek di thread latar; hasilnya diterapkan di thread UI.
fn check_update(ui: &SettingsWindow, l: Lang) {
    ui.set_update_busy(true);
    ui.set_update_mode(0);
    ui.set_update_status(t(l, Key::UpdateChecking).into());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = update::check();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_update_busy(false);
            match result {
                Err(_) => ui.set_update_status(t(l, Key::UpdateCheckFail).into()),
                Ok(rel) => {
                    if rel.newer() {
                        ui.set_update_status(
                            fill(t(l, Key::UpdateAvailable), &[rel.shown()]).into(),
                        );
                        // Build dev/portabel tidak pernah memasang; hanya buka halaman rilis.
                        let can = stats::install_mode().is_some() && rel.asset.is_some();
                        ui.set_update_mode(if can { 1 } else { 2 });
                    } else {
                        let msg = fill(t(l, Key::UpdateLatest), &[env!("CARGO_PKG_VERSION")]);
                        ui.set_update_status(msg.into());
                    }
                    if let Ok(mut r) = RELEASE.lock() {
                        *r = Some(rel);
                    }
                }
            }
        });
    });
}

/// Unduh, cocokkan checksum, lalu jalankan installer (menutup dan menyalakan Zov lagi).
fn install_update(ui: &SettingsWindow, l: Lang) {
    let (Some(rel), Some(mode)) = (release(), stats::install_mode()) else {
        return;
    };
    let newer = rel.newer();
    let Some(asset) = rel.asset.filter(|_| newer) else {
        return;
    };
    ui.set_update_busy(true);
    let weak = ui.as_weak();
    let say = move |key: Key, args: Vec<String>, busy: bool| {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let text = fill(t(l, key), &a);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_update_status(text.into());
            ui.set_update_busy(busy);
        });
    };
    std::thread::spawn(move || {
        let mb = |b: u64| format!("{:.1}", b as f64 / 1_048_576.0);
        let mut last = u64::MAX;
        let mut progress = |got: u64, total: Option<u64>| {
            // Perbarui teks tiap 0,1 MB saja, bukan tiap potongan.
            if got / 104_858 != last {
                last = got / 104_858;
                let all = total.unwrap_or(asset.size);
                say(Key::UpdateDownloading, vec![mb(got), mb(all)], true);
            }
        };
        let res = update::download(&asset, &mut progress).and_then(|data| {
            say(Key::UpdateInstalling, vec![], true);
            update::launch(&data, mode)
        });
        if res.is_err() {
            say(Key::UpdateInstallFail, vec![], false);
        }
    });
}

fn setup_update(ui: &SettingsWindow, l: Lang) {
    let weak = ui.as_weak();
    ui.on_update_check(move || {
        if let Some(ui) = weak.upgrade() {
            check_update(&ui, l);
        }
    });
    let weak = ui.as_weak();
    ui.on_update_install(move || {
        if let Some(ui) = weak.upgrade() {
            install_update(&ui, l);
        }
    });
    ui.on_update_open(|| {
        // Hanya html_url yang sudah lolos cek prefiks di `update::parse_release`.
        if let Some(rel) = release() {
            open_url(&rel.html_url);
        }
    });
    check_update(ui, l);
}

/// Isi global `Strings` di ui/settings.slint dengan teks bahasa `l`.
fn apply_strings(ui: &SettingsWindow, l: Lang) {
    let s = ui.global::<Strings>();
    let t = |k| SharedString::from(t(l, k));
    s.set_tab_general(t(Key::TabGeneral));
    s.set_tab_password(t(Key::TabPassword));
    s.set_tab_hotkeys(t(Key::TabHotkeys));
    s.set_tab_audio(t(Key::TabAudio));
    s.set_tab_guard(t(Key::TabGuard));
    s.set_tab_obs(t(Key::TabObs));
    s.set_pc_name(t(Key::PcName));
    s.set_autostart(t(Key::Autostart));
    s.set_admin(t(Key::AdminLabel));
    s.set_admin_note(t(Key::AdminNote));
    s.set_widget_label(t(Key::WidgetLabel));
    s.set_widget_note(t(Key::WidgetNote));
    s.set_language(t(Key::LanguageLabel));
    s.set_version(t(Key::Version));
    s.set_update_label(t(Key::UpdateLabel));
    s.set_update_check(t(Key::UpdateCheckBtn));
    s.set_update_install(t(Key::UpdateInstallBtn));
    s.set_update_open(t(Key::UpdateOpenBtn));
    s.set_support_title(t(Key::SupportTitle));
    s.set_support_site(t(Key::SupportSite));
    s.set_help_title(t(Key::HelpTitle));
    s.set_report_issue(t(Key::ReportIssue));
    s.set_log_label(t(Key::LogLabel));
    s.set_log_open(t(Key::LogOpen));
    s.set_help_note(t(Key::HelpNote));
    s.set_support_kofi(t(Key::SupportKofi));
    s.set_support_saweria(t(Key::SupportSaweria));
    s.set_support_topup(t(Key::SupportTopup));
    s.set_new_password(t(Key::NewPassword));
    s.set_password_note(t(Key::PasswordNote));
    s.set_hotkeys_title(t(Key::HotkeysTitle));
    s.set_grab_keys(t(Key::GrabKeys));
    s.set_grab_note(t(Key::GrabNote));
    s.set_volume_title(t(Key::VolumeTitle));
    s.set_volume_normal(t(Key::VolumeNormal));
    s.set_volume_low(t(Key::VolumeLow));
    s.set_mic_title(t(Key::MicTitle));
    s.set_mic_pick(t(Key::MicPick));
    s.set_mic_hold(t(Key::MicHold));
    s.set_output_title(t(Key::OutputTitle));
    s.set_output_pick(t(Key::OutputPick));
    s.set_output_test(t(Key::OutputTest));
    s.set_guard_notif(t(Key::GuardNotif));
    s.set_guard_note(t(Key::GuardNote));
    s.set_tab_schedule(t(Key::TabSchedule));
    s.set_tab_about(t(Key::TabAbout));
    s.set_peers_title(t(Key::PeersTitle));
    s.set_peer_connected(t(Key::PeerConnected));
    s.set_peers_note(t(Key::PeersNote));
    s.set_password_title(t(Key::PasswordTitle));
    s.set_sched_use(t(Key::SchedUse));
    s.set_sched_hours(t(Key::SchedHours));
    s.set_sched_days(t(Key::SchedDays));
    s.set_sched_note(t(Key::SchedNote));
    let days = [
        Key::DayMon,
        Key::DayTue,
        Key::DayWed,
        Key::DayThu,
        Key::DayFri,
        Key::DaySat,
        Key::DaySun,
    ];
    s.set_day_names(ModelRc::new(VecModel::from(
        days.iter().map(|&k| t(k)).collect::<Vec<_>>(),
    )));
    s.set_obs_title(t(Key::ObsTitle));
    s.set_obs_port(t(Key::ObsPort));
    s.set_obs_password(t(Key::ObsPassword));
    s.set_obs_undo(t(Key::ObsUndo));
    s.set_obs_remove(t(Key::ObsRemove));
    s.set_obs_remove_note(t(Key::ObsRemoveNote));
    s.set_obs_keep_note(t(Key::ObsKeepNote));
    s.set_close(t(Key::Close));
    s.set_save(t(Key::Save));
}

/// Tautan bagian "Dukung developer", urut sama dengan tombol di ui/settings.slint.
const LINKS: [&str; 4] = [
    "https://ko-fi.com/kurohikoid",
    "https://saweria.co/Kurohiko",
    "https://kurohikotopup.com",
    "https://kurohiko.id",
];

/// Baris status halaman Perangkat.
fn peers_status(n: usize, l: Lang) -> String {
    if n == 0 {
        t(l, Key::PeersNone).to_string()
    } else if n == 1 {
        t(l, Key::PeersOne).to_string()
    } else {
        fill(t(l, Key::PeersCount), &[&n.to_string()])
    }
}

/// Halaman issue baru di repo publik.
const ISSUE_URL: &str = "https://github.com/Kurohiko-id/zov/issues/new";

/// Percent-encoding untuk query URL: selain `A-Z a-z 0-9 - _ . ~` jadi `%XX` (byte UTF-8).
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// URL issue baru berisi versi, Windows, bahasa, dan template. Tanpa isi log,
/// nama PC, alamat, atau config.
fn issue_url(version: &str, os: &str, l: Lang) -> String {
    let lang = match l {
        Lang::Id => "id",
        Lang::En => "en",
    };
    let body = fill(t(l, Key::IssueBody), &[version, os, lang]);
    format!(
        "{ISSUE_URL}?title={}&body={}",
        encode(t(l, Key::IssueTitle)),
        encode(&body)
    )
}

/// Buka tautan di browser bawaan. Zov sendiri tidak membuat koneksi. Dari proses elevated lewat
/// Explorer, supaya browser tidak ikut jalan sebagai administrator.
fn open_url(url: &str) {
    if admin::is_elevated() {
        if admin::open_unelevated(url).is_err() {
            eprintln!("tautan gagal dibuka");
        }
        return;
    }
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide: Vec<u16> = url.encode_utf16().chain(Some(0)).collect();
    // SAFETY: semua string berakhiran nol dan hidup selama panggilan; hwnd null diperbolehkan.
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            windows_sys::w!("open"),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Nilai <= 32 berarti gagal (dokumentasi ShellExecuteW).
    if (r as isize) <= 32 {
        eprintln!("tautan gagal dibuka");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tautan_dukungan_https_ke_host_tetap() {
        let hosts = [
            "ko-fi.com",
            "saweria.co",
            "kurohikotopup.com",
            "kurohiko.id",
        ];
        for (url, host) in super::LINKS.iter().zip(hosts) {
            assert!(
                url.starts_with(&format!("https://{host}/")) || *url == format!("https://{host}"),
                "{url}"
            );
        }
    }

    const PASS: &str = "kalimat panjang sekali";

    fn cfg(text: &str) -> Config {
        config::parse(text, "PC").unwrap()
    }

    #[test]
    fn isian_berbaris_baru_ditolak() {
        let mut f = Form::blank(&[], "PC");
        assert!(!bad_field(&f, PASS, ""));
        f.output = Some(format!("Foo{}obs.kata_sandi = x", '\n'));
        assert!(bad_field(&f, PASS, ""));
        f.output = None;
        f.mic = Some(format!("Mic{}obs.kata_sandi = x", '\n'));
        assert!(bad_field(&f, PASS, ""));
        f.mic = None;
        assert!(bad_field(&f, &format!("a{}b", '\r'), ""));
        assert!(bad_field(&f, PASS, &format!("x{}y", '\n')));
    }

    #[test]
    fn status_pc_terhubung() {
        assert_eq!(peers_status(0, Lang::Id), "Belum ada PC lain terhubung");
        assert_eq!(peers_status(2, Lang::En), "Connected: 2 PCs");
        assert_eq!(peers_status(1, Lang::En), "Connected: 1 PC");
        assert_eq!(peers_status(1, Lang::Id), "Terhubung: 1 PC");
    }

    #[test]
    fn url_issue_host_tetap_dan_terenkode() {
        assert_eq!(encode("a b&c=d/é~"), "a%20b%26c%3Dd%2F%C3%A9~");
        let u = issue_url("0.1.0", "Windows 11", Lang::En);
        assert!(u.starts_with("https://github.com/Kurohiko-id/zov/issues/new?title="));
        let q = u.split_once('?').map(|x| x.1).unwrap_or_default();
        // Hanya karakter aman dan `%XX`, `&`, `=` pemisah query.
        assert!(
            q.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.~%&=".contains(&b)),
            "{q}"
        );
        assert!(u.contains("0.1.0") && u.contains("Windows%2011"));
    }

    #[test]
    fn isian_jadwal_dari_jendela() {
        let all = [true; 7];
        assert_eq!(schedule_from(false, "xx", "", &[false; 7]), Ok(None));
        assert_eq!(
            schedule_from(true, "22:00", "02:00", &all),
            Ok(Some(Schedule {
                start: 1320,
                end: 120,
                days: pause::EVERY_DAY
            }))
        );
        // Urutan jendela Senin..Minggu: Senin dan Minggu = bit 1 dan 0.
        let mut d = [false; 7];
        (d[0], d[6]) = (true, true);
        assert_eq!(
            schedule_from(true, "08:00", "17:00", &d).map(|s| s.map(|s| s.days)),
            Ok(Some(0b0000011))
        );
        for (a, b) in [
            ("8:00", "17:00"),
            ("08:00", "08:00"),
            ("08:00", "24:00"),
            ("", ""),
        ] {
            assert_eq!(
                schedule_from(true, a, b, &all),
                Err(Key::BadScheduleTime),
                "{a}-{b}"
            );
        }
        assert_eq!(
            schedule_from(true, "08:00", "17:00", &[false; 7]),
            Err(Key::BadScheduleDays)
        );
    }

    #[test]
    fn tombol_ambil_ditulis_saat_berubah() {
        let t = format!("nama = A\nkata_sandi = {PASS}\n");
        let old = Form::from_config(&cfg(&t), &[]);
        assert!(old.grab);
        let mut new = old.clone();
        new.grab = false;
        let r = apply(&t, &old, &new, "", ObsPass::Keep);
        assert_eq!(r, format!("{t}tombol.ambil = tidak\n"));
        assert!(!cfg(&r).grab_keys);
    }

    #[test]
    fn jadwal_ditulis_lalu_dihapus() {
        let t = format!(
            "nama = A
kata_sandi = {PASS}
"
        );
        let old = Form::from_config(&cfg(&t), &[]);
        let mut new = old.clone();
        new.schedule = Some(Schedule {
            start: 480,
            end: 1380,
            days: 0b0111110,
        });
        let r = apply(&t, &old, &new, "", ObsPass::Keep);
        assert_eq!(
            r,
            format!(
                "{t}jadwal = 08:00-23:00
jadwal.hari = sen,sel,rab,kam,jum
"
            )
        );
        assert_eq!(cfg(&r).schedule, new.schedule);
        // Semua hari = `jadwal.hari` dihapus.
        let old2 = Form::from_config(&cfg(&r), &[]);
        let mut all = old2.clone();
        all.schedule = Some(Schedule {
            start: 480,
            end: 1380,
            days: pause::EVERY_DAY,
        });
        let r2 = apply(&r, &old2, &all, "", ObsPass::Keep);
        assert_eq!(
            r2,
            format!(
                "{t}jadwal = 08:00-23:00
"
            )
        );
        // Jadwal mati = dua kunci dihapus.
        let mut off = old2.clone();
        off.schedule = None;
        assert_eq!(apply(&r, &old2, &off, "", ObsPass::Keep), t);
    }

    #[test]
    fn tanpa_perubahan_teks_sama() {
        let t =
            format!("# catatan\nnama = A\nkata_sandi = {PASS}\nip.B = 10.0.0.2\nhotkey.B = F2\n");
        let f = Form::from_config(&cfg(&t), &[]);
        assert_eq!(apply(&t, &f, &f.clone(), "", ObsPass::Keep), t);
    }

    #[test]
    fn config_baru_menulis_nama_dan_kata_sandi() {
        let old = Form::blank(&[], "");
        let mut new = old.clone();
        new.name = "PC-A".into();
        let t = apply("", &old, &new, PASS, ObsPass::Keep);
        assert_eq!(t, format!("nama = PC-A\nkata_sandi = {PASS}\n"));
        assert_eq!(cfg(&t).name, "PC-A");
    }

    #[test]
    fn hanya_isian_berubah_yang_ditulis() {
        let t = format!(
            "# jangan hilang\nnama = A\nkata_sandi = {PASS}\nhotkey.kasir = F1\nip.Kasir = 10.0.0.2\nheadset = h1\nobs.kata_sandi = x\n"
        );
        let pcs = ["Dapur".to_string()];
        let old = Form::from_config(&cfg(&t), &pcs);
        let mut new = old.clone();
        new.vol_normal = 80;
        new.notif = false;
        new.keys[0].1 = 9; // semua = F9
        new.keys[1].1 = 0; // kasir: hapus
        new.keys[2].1 = 3; // Dapur = F3 (baru)
        let r = apply(&t, &old, &new, "", ObsPass::Clear);
        assert_eq!(
            r,
            format!(
                "# jangan hilang\nnama = A\nkata_sandi = {PASS}\nip.Kasir = 10.0.0.2\nheadset = h1\nvolume.normal = 80\nguard.notif = tidak\nhotkey.semua = F9\nhotkey.Dapur = F3\n"
            )
        );
        let c = cfg(&r);
        assert!(!c.guard_notif && c.obs_password.is_none());
        assert_eq!((c.hotkey_all, c.hotkeys.len()), (Some(0x78), 1));
    }

    #[test]
    fn output_dan_kata_sandi_obs_baru() {
        let t = format!("kata_sandi = {PASS}\noutput = Lama\n");
        let old = Form::from_config(&cfg(&t), &[]);
        let mut new = old.clone();
        new.output = None;
        let r = apply(&t, &old, &new, "", ObsPass::New("sandi-obs"));
        assert_eq!(
            r,
            format!("kata_sandi = {PASS}\nobs.kata_sandi = sandi-obs\n")
        );
    }

    #[test]
    fn mic_hanya_ditulis_saat_berubah() {
        let t = format!("kata_sandi = {PASS}\nmic = Lama\n");
        let old = Form::from_config(&cfg(&t), &[]);
        assert_eq!(old.mic.as_deref(), Some("Lama"));
        assert_eq!(apply(&t, &old, &old.clone(), "", ObsPass::Keep), t);
        let mut new = old.clone();
        new.mic = Some("Baru (X)".into());
        let r = apply(&t, &old, &new, "", ObsPass::Keep);
        assert_eq!(r, format!("kata_sandi = {PASS}\nmic = Baru (X)\n"));
        new.mic = None;
        let r = apply(&t, &old, &new, "", ObsPass::Keep);
        assert_eq!(r, format!("kata_sandi = {PASS}\n"));
    }

    #[test]
    fn widget_hanya_ditulis_saat_berubah() {
        let t = format!("# catatan\nkata_sandi = {PASS}\nmic = Lama\nwidget = DISPLAY1\n");
        let old = Form::from_config(&cfg(&t), &[]);
        assert_eq!(old.widget, Widget::Monitor("DISPLAY1".into()));
        assert_eq!(apply(&t, &old, &old.clone(), "", ObsPass::Keep), t);
        let mut new = old.clone();
        new.widget = Widget::Monitor("DISPLAY2".into());
        let r = apply(&t, &old, &new, "", ObsPass::Keep);
        assert_eq!(
            r,
            format!("# catatan\nkata_sandi = {PASS}\nmic = Lama\nwidget = DISPLAY2\n")
        );
        assert_eq!(cfg(&r).widget, new.widget);
        // Tanpa baris widget sebelumnya: ditambah di akhir, baris lain utuh.
        let t = format!("kata_sandi = {PASS}\nmic = Lama\n");
        let old = Form::from_config(&cfg(&t), &[]);
        assert_eq!(apply(&t, &old, &old.clone(), "", ObsPass::Keep), t);
        new.widget = Widget::Hidden;
        let r = apply(&t, &old, &new, "", ObsPass::Keep);
        assert_eq!(r, format!("{t}widget = sembunyi\n"));
    }

    #[test]
    fn pilihan_widget_urut_dan_nilai_hilang_tetap_tampil() {
        let mons = [
            ("DISPLAY1".to_string(), 2560, 1440, true),
            ("DISPLAY2".to_string(), 1920, 1080, false),
        ];
        let (v, shown, i) = widget_choices(&mons, &Widget::All, Lang::Id);
        assert_eq!((v.len(), i), (4, 0));
        assert_eq!(
            shown,
            [
                "Semua monitor",
                "Sembunyi",
                "DISPLAY1 \u{b7} 2560x1440 (utama)",
                "DISPLAY2 \u{b7} 1920x1080"
            ]
        );
        assert_eq!(widget_choices(&mons, &Widget::Hidden, Lang::Id).2, 1);
        let two = Widget::Monitor("DISPLAY2".into());
        let (v, _, i) = widget_choices(&mons, &two, Lang::Id);
        assert_eq!(v[usize::try_from(i).unwrap()], two);
        // Monitor tidak terhubung: tetap ada di daftar dan terpilih.
        let gone = Widget::Monitor("DISPLAY5".into());
        let (v, shown, i) = widget_choices(&mons, &gone, Lang::Id);
        assert_eq!((v.len(), i, shown[4].as_str()), (5, 4, "DISPLAY5"));
    }

    #[test]
    fn pilihan_widget_english() {
        let mons = [("DISPLAY1".to_string(), 2560, 1440, true)];
        let (_, shown, _) = widget_choices(&mons, &Widget::All, Lang::En);
        assert_eq!(
            shown,
            [
                "All monitors",
                "Hidden",
                "DISPLAY1 \u{b7} 2560x1440 (primary)"
            ]
        );
    }

    #[test]
    fn bahasa_hanya_ditulis_saat_berubah() {
        let t = format!("# catatan\nkata_sandi = {PASS}\nmic = Lama\n");
        let old = Form::from_config(&cfg(&t), &[]);
        assert_eq!(old.lang, LangPref::Auto);
        assert_eq!(apply(&t, &old, &old.clone(), "", ObsPass::Keep), t);
        let mut new = old.clone();
        new.lang = LangPref::En;
        let r = apply(&t, &old, &new, "", ObsPass::Keep);
        assert_eq!(r, format!("{t}bahasa = en\n"));
        assert_eq!(cfg(&r).lang, LangPref::En);
        // Ganti nilai yang sudah ada, lalu kembali ke otomatis.
        let old = Form::from_config(&cfg(&r), &[]);
        new.lang = LangPref::Id;
        let r2 = apply(&r, &old, &new, "", ObsPass::Keep);
        assert_eq!(r2, format!("{t}bahasa = id\n"));
        new.lang = LangPref::Auto;
        let old = Form::from_config(&cfg(&r2), &[]);
        let r3 = apply(&r2, &old, &new, "", ObsPass::Keep);
        assert_eq!(r3, format!("{t}bahasa = otomatis\n"));
        assert_eq!(cfg(&r3).lang, LangPref::Auto);
    }

    #[test]
    fn indeks_bahasa_bolak_balik() {
        for p in [LangPref::Auto, LangPref::Id, LangPref::En] {
            assert_eq!(lang_from_index(lang_index(p)), p);
        }
        assert_eq!(lang_from_index(-1), LangPref::Auto);
        assert_eq!(lang_from_index(9), LangPref::Auto);
    }

    #[test]
    fn nama_pc_beda_huruf_jadi_satu_baris() {
        let t = format!("kata_sandi = {PASS}\nhotkey.Kasir = F1\n");
        let pcs = ["kasir".to_string(), "Dapur".to_string()];
        let f = Form::from_config(&cfg(&t), &pcs);
        let names: Vec<_> = f.keys.iter().map(|k| k.0.as_str()).collect();
        assert_eq!(names, ["semua", "Kasir", "Dapur"]);
    }
}
