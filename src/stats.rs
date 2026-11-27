//! Statistik anonim ke dash.kurohiko.id (lihat bagian Privasi di README).
//! Install/update/ping harian, fitur yang dipakai (maks sekali sehari per fitur), dan panic.
//! Hanya build terpasang (exe di folder installer) yang mengirim; build dev tidak mengirim apa
//! pun dan tidak menulis berkas. Selalu nyala, tanpa toggle. Semua jaringan di thread latar,
//! gagal = diam. Tidak pernah dikirim atau dicatat: nama PC, tujuan, IP/port, kata sandi/kunci,
//! isi config, path, audio. uid tidak pernah masuk log; modul ini tidak mencetak apa pun.

use crate::config::Widget;
use crate::i18n::Lang;
use crate::net::Source;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows_sys::w;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

const HOST: &str = "dash.kurohiko.id";
const PATH: &str = "/e";
const APP: &str = "zov";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const TIMEOUT_MS: i32 = 8000;

/// Semua nama event fitur yang boleh dikirim. Tidak ada yang lain.
const EV_TALK_WIDGET: &str = "f_talk_widget";
const EV_TALK_HOTKEY: &str = "f_talk_hotkey";
pub const EV_OBS: &str = "f_obs";

/// Data yang sama di tiap event.
struct Base {
    uid: String,
    os: &'static str,
    arch: &'static str,
    lang: String,
}

static BASE: OnceLock<Base> = OnceLock::new();
/// `nama` dari config; disamarkan di laporan panic bersama `COMPUTERNAME`.
static PC_NAME: OnceLock<String> = OnceLock::new();
static ERRORS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static DEDUPE: Mutex<Dedupe> = Mutex::new(Dedupe {
    day: String::new(),
    sent: Vec::new(),
});

// ---------- bagian murni ----------

/// State lokal `%APPDATA%\Zov\stats.json`: `{uid, installed, ver, day}`.
#[derive(Debug, Default, PartialEq, Eq, Clone)]
struct State {
    uid: String,
    installed: bool,
    ver: Option<String>,
    day: Option<String>,
}

/// Yang dikerjakan saat app dibuka.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    Install,
    Update { from: String },
    Nothing,
}

/// Keputusan saat start dari state: belum terpasang = install; versi tersimpan beda = update.
fn plan_start(st: &State, ver: &str) -> Plan {
    if !st.installed {
        return Plan::Install;
    }
    match st.ver.as_deref() {
        Some(old) if old != ver => Plan::Update { from: old.into() },
        _ => Plan::Nothing,
    }
}

/// Terapkan hasil kirim. Hanya 2xx mengubah `installed`; `ver` selalu disimpan kecuali update
/// yang gagal (supaya update dikirim lagi saat dibuka berikutnya).
fn apply_start(st: &mut State, plan: &Plan, ok: bool, ver: &str) {
    if matches!(plan, Plan::Install) && ok {
        st.installed = true;
    }
    if ok || !matches!(plan, Plan::Update { .. }) {
        st.ver = Some(ver.into());
    }
}

/// Ping bila tanggal UTC tersimpan beda dari hari ini.
fn need_ping(st: &State, today: &str) -> bool {
    st.day.as_deref() != Some(today)
}

/// Fitur yang sudah terkirim hari ini (hanya di memori; mulai ulang tiap hari UTC).
struct Dedupe {
    day: String,
    sent: Vec<&'static str>,
}

impl Dedupe {
    /// True kalau `ev` belum ditandai pada `day`; sekaligus menandainya.
    fn first(&mut self, day: &str, ev: &'static str) -> bool {
        if self.day != day {
            self.day = day.into();
            self.sent.clear();
        }
        if self.sent.contains(&ev) {
            return false;
        }
        self.sent.push(ev);
        true
    }
}

/// `^[a-z][a-z0-9_.-]{0,31}$`
fn valid_ev(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|c| c.is_ascii_lowercase())
        && s.len() <= 32
        && c.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_.-".contains(c))
}

/// `^[A-Za-z0-9-]{8,64}$`
fn valid_uid(s: &str) -> bool {
    (8..=64).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// UUID v4 dari 16 byte acak.
fn uuid_v4(mut b: [u8; 16]) -> String {
    b[6] = (b[6] & 0x0F) | 0x40;
    b[8] = (b[8] & 0x3F) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

pub fn os_name(build: u32) -> &'static str {
    if build >= 22000 {
        "Windows 11"
    } else {
        "Windows 10"
    }
}

/// Gaya Node: `x64`, `arm64`, `ia32`.
fn node_arch(rust: &str) -> &'static str {
    match rust {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        _ => "unknown",
    }
}

/// BCP 47 dengan tanda hubung, maks 16 karakter (`id-ID`, bukan `id_ID`).
fn lang_tag(locale: &str) -> String {
    locale.replace('_', "-").chars().take(16).collect()
}

/// Tanggal UTC `YYYY-MM-DD` dari detik sejak epoch (algoritma tanggal sipil Hinnant).
fn utc_day(secs: u64) -> String {
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn today() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    utc_day(secs)
}

/// Folder exe adalah folder pemasangan installer: `{autopf}\Zov` atau `%LOCALAPPDATA%\Programs\Zov`.
/// `roots` = kandidat folder induk (Program Files dan `%LOCALAPPDATA%\Programs`).
fn is_install_dir(exe_dir: &str, roots: &[String]) -> bool {
    let norm = |s: &str| {
        s.trim_start_matches(r"\\?\")
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    let dir = norm(exe_dir);
    roots
        .iter()
        .filter(|r| !r.trim().is_empty())
        .any(|r| dir == format!(r"{}\zov", norm(r)))
}

/// Cara Zov terpasang: di bawah Program Files = semua pengguna, di bawah
/// `%LOCALAPPDATA%\Programs` = per pengguna.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMode {
    AllUsers,
    PerUser,
}

/// Bagian murni `install_mode`: `pf` = folder Program Files, `local` = `%LOCALAPPDATA%\Programs`.
pub fn install_mode_in(exe_dir: &str, pf: &[String], local: &[String]) -> Option<InstallMode> {
    if is_install_dir(exe_dir, pf) {
        Some(InstallMode::AllUsers)
    } else if is_install_dir(exe_dir, local) {
        Some(InstallMode::PerUser)
    } else {
        None
    }
}

/// Mode pasang build ini dari folder exe; `None` = build dev atau portabel.
pub fn install_mode() -> Option<InstallMode> {
    let var = |n: &str| std::env::var(n).unwrap_or_default();
    let pf = [
        var("ProgramFiles"),
        var("ProgramW6432"),
        var("ProgramFiles(x86)"),
    ];
    let local = var("LOCALAPPDATA");
    let local = if local.is_empty() {
        Vec::new()
    } else {
        vec![format!(r"{local}\Programs")]
    };
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_string_lossy().into_owned()))
        .and_then(|d| install_mode_in(&d, &pf, &local))
}

fn enabled() -> bool {
    install_mode().is_some()
}

/// Nama event untuk satu sumber bicara.
fn talk_event(src: Source) -> &'static str {
    match src {
        Source::Pointer => EV_TALK_WIDGET,
        Source::Tombol(_) => EV_TALK_HOTKEY,
    }
}

/// Setelan `widget` sebagai event; nama monitor tidak ikut.
fn widget_event(w: &Widget) -> &'static str {
    match w {
        Widget::All => "f_widget_all",
        Widget::Monitor(_) => "f_widget_one",
        Widget::Hidden => "f_widget_hidden",
    }
}

fn lang_event(l: Lang) -> &'static str {
    match l {
        Lang::Id => "f_lang_id",
        Lang::En => "f_lang_en",
    }
}

/// Semua nama event yang bisa dikirim modul ini (untuk tes).
#[cfg(test)]
const ALL_EVENTS: [&str; 12] = [
    "install",
    "update",
    "ping",
    "error",
    EV_TALK_WIDGET,
    EV_TALK_HOTKEY,
    EV_OBS,
    "f_lang_id",
    "f_lang_en",
    "f_widget_all",
    "f_widget_one",
    "f_widget_hidden",
];

/// Buang folder dari teks (Rust tanpa lookbehind, jadi dipindai manual). Setara dengan:
/// `/(?:\b[a-z][\w+.-]{0,30}:\/{0,3}(?:[a-z]:)?|\b[a-z]:|(?<![\w.-]))(?:[\\/][^\\/\n"<>|?*:]*)*[\\/]/gi`
/// Membuang semua folder, menyisakan nama file + baris (`main.rs:9:1`); `frame 1/2` dan
/// `read/write` tetap utuh. Input dipotong 20.000 karakter dulu.
pub fn strip_dirs(s: &str) -> String {
    let v: Vec<char> = s.chars().take(20_000).collect();
    let n = v.len();
    let w = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let sep = |i: usize| i < n && (v[i] == '\\' || v[i] == '/');
    // Badan: pemisah, lalu deretan tanpa \n"<>|?*: ; berakhir setelah pemisah terakhirnya.
    let body = |j: usize| -> Option<usize> {
        if !sep(j) {
            return None;
        }
        let mut last = None;
        let mut k = j;
        while k < n && !"\n\"<>|?*:".contains(v[k]) {
            if sep(k) {
                last = Some(k + 1);
            }
            k += 1;
        }
        last
    };
    let drive = |i: usize| i + 1 < n && v[i].is_ascii_alphabetic() && v[i + 1] == ':';
    let mut out = String::with_capacity(n);
    let mut i = 0;
    while i < n {
        let boundary = v[i].is_ascii_alphabetic() && (i == 0 || !w(v[i - 1]));
        let scheme = || {
            if !boundary {
                return None;
            }
            let mut k = i + 1;
            while k < n && k - i - 1 < 30 && (w(v[k]) || "+.-".contains(v[k])) {
                k += 1;
            }
            if k >= n || v[k] != ':' {
                return None;
            }
            k += 1;
            let slashes = (0..3).take_while(|d| k + d < n && v[k + d] == '/').count();
            (0..=slashes).rev().find_map(|s| {
                let p = k + s;
                (if drive(p) { body(p + 2) } else { None }).or_else(|| body(p))
            })
        };
        let end = scheme()
            .or_else(|| {
                if boundary && drive(i) {
                    body(i + 2)
                } else {
                    None
                }
            })
            .or_else(|| {
                let free = i == 0 || !(w(v[i - 1]) || v[i - 1] == '.' || v[i - 1] == '-');
                if free {
                    body(i)
                } else {
                    None
                }
            });
        match end {
            Some(e) => i = e,
            None => {
                out.push(v[i]);
                i += 1;
            }
        }
    }
    out
}

/// Urutan: buang folder, lalu ganti nama user dengan `<user>` dan tiap nama PC di `pcs`
/// dengan `<pc>` (semua kemunculan; nama kosong dilewati).
fn scrub(s: &str, user: &str, pcs: &[&str]) -> String {
    let mut s = strip_dirs(s);
    if !user.is_empty() {
        s = s.replace(user, "<user>");
    }
    for pc in pcs.iter().filter(|p| !p.is_empty()) {
        s = s.replace(pc, "<pc>");
    }
    s
}

/// `msg` maks 300 karakter; pesan kosong jadi `Error`.
fn clean_msg(raw: &str, user: &str, pcs: &[&str]) -> String {
    let m = scrub(raw, user, pcs);
    if m.trim().is_empty() {
        "Error".into()
    } else {
        m.chars().take(300).collect()
    }
}

// ---------- state di disk ----------

fn state_path() -> Option<std::path::PathBuf> {
    crate::config::path()
        .ok()
        .map(|p| p.with_file_name("stats.json"))
}

fn parse_state(text: &str) -> State {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    State {
        uid: s("uid").filter(|u| valid_uid(u)).unwrap_or_default(),
        installed: v.get("installed").and_then(Value::as_u64) == Some(1),
        ver: s("ver").filter(|x| x.len() <= 24),
        day: s("day"),
    }
}

fn state_json(st: &State) -> String {
    json!({
        "uid": st.uid,
        "installed": u8::from(st.installed),
        "ver": st.ver,
        "day": st.day,
    })
    .to_string()
}

/// Batas baca `stats.json`: berkasnya milik user, dibaca juga oleh inti mode admin.
const MAX_STATE: u64 = 64 * 1024;

fn load_state(path: &Path) -> State {
    read_limited(path, MAX_STATE)
        .map(|t| parse_state(&t))
        .unwrap_or_default()
}

/// Baca paling banyak `max` byte sebagai teks; lebih besar = galat.
fn read_limited(path: &Path, max: u64) -> std::io::Result<String> {
    use std::io::Read;
    let mut s = String::new();
    std::fs::File::open(path)?
        .take(max + 1)
        .read_to_string(&mut s)?;
    if s.len() as u64 > max {
        return Err(std::io::Error::other("terlalu besar"));
    }
    Ok(s)
}

fn persist(path: &Path, st: &State) {
    let _ = crate::config::write_atomic(path, &state_json(st));
}

// ---------- Win32 ----------

pub fn windows_build() -> u32 {
    let mut buf = [0u16; 32];
    let mut len = std::mem::size_of_val(&buf) as u32;
    // SAFETY: nama statis berakhiran nol; `buf` hidup selama panggilan dan `len` = ukurannya
    // dalam byte, jadi nilai yang lebih besar gagal, bukan meluap.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if r != ERROR_SUCCESS {
        return 0;
    }
    let n = (len as usize / 2).min(buf.len());
    String::from_utf16_lossy(buf.get(..n).unwrap_or_default())
        .trim_end_matches('\0')
        .parse()
        .unwrap_or(0)
}

fn locale() -> String {
    let mut buf = [0u16; 85];
    // SAFETY: `buf` hidup selama panggilan dan panjangnya benar (LOCALE_NAME_MAX_LENGTH).
    let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    let n = (n.max(1) as usize - 1).min(buf.len());
    lang_tag(&String::from_utf16_lossy(buf.get(..n).unwrap_or_default()))
}

// ---------- kirim ----------

/// Kirim satu event; true bila 2xx. Diam pada semua kegagalan.
fn send(ev: &str, props: Value) -> bool {
    let Some(b) = BASE.get() else { return false };
    if !valid_ev(ev) {
        return false;
    }
    let body = json!({
        "app": APP, "ev": ev, "uid": b.uid, "ver": VERSION,
        "os": b.os, "arch": b.arch, "lang": b.lang, "props": props,
    });
    let Ok(body) = serde_json::to_vec(&body) else {
        return false;
    };
    matches!(
        crate::http::post(
            HOST,
            PATH,
            "content-type: application/json",
            &body,
            TIMEOUT_MS
        ),
        Some((200..=299, _))
    )
}

/// Fitur terpakai: maks sekali per hari UTC per fitur. Tidak memblokir; tanpa efek di build dev.
pub fn feature(ev: &'static str) {
    if BASE.get().is_none() || !valid_ev(ev) {
        return;
    }
    let first = DEDUPE
        .lock()
        .map(|mut d| d.first(&today(), ev))
        .unwrap_or(false);
    if first {
        std::thread::spawn(move || {
            send(ev, json!({}));
        });
    }
}

/// Bicara dimulai dari `src` (widget/tray atau hotkey).
pub fn talk(src: Source) {
    feature(talk_event(src));
}

/// Dipanggil sekali dari `net::run`: aktif hanya di build terpasang. Menyiapkan uid, panic hook,
/// dan thread latar (install/update, lalu tiap jam ping + bahasa + setelan widget).
pub fn start(widget: &Widget, lang: Lang, pc_name: &str) {
    if !enabled() {
        return;
    }
    let _ = PC_NAME.set(pc_name.to_string());
    let Some(path) = state_path() else { return };
    let mut st = load_state(&path);
    let fresh = st.uid.is_empty();
    if fresh {
        let mut b = [0u8; 16];
        if getrandom::getrandom(&mut b).is_err() {
            return;
        }
        st.uid = uuid_v4(b);
        persist(&path, &st);
    }
    let _ = BASE.set(Base {
        uid: st.uid.clone(),
        os: os_name(windows_build()),
        arch: node_arch(std::env::consts::ARCH),
        lang: locale(),
    });
    install_panic_hook();
    let (widget_ev, lang_ev) = (widget_event(widget), lang_event(lang));
    std::thread::spawn(move || {
        let plan = plan_start(&st, VERSION);
        let ok = match &plan {
            Plan::Install => send("install", json!({})),
            Plan::Update { from } => send("update", json!({ "from": from })),
            Plan::Nothing => true,
        };
        apply_start(&mut st, &plan, ok, VERSION);
        persist(&path, &st);
        loop {
            let day = today();
            if need_ping(&st, &day) && send("ping", json!({})) {
                st.day = Some(day);
                persist(&path, &st);
            }
            feature(lang_ev);
            feature(widget_ev);
            // Tidur satu jam: tidak ada polling.
            std::thread::sleep(Duration::from_secs(3600));
        }
    });
}

/// Panic dilaporkan sebagai `error`: pesan + lokasi sumber, folder dibuang dan nama user
/// disamarkan, pesan sama sekali saja, maks 10 per sesi.
fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        prev(info);
        let p = info.payload();
        let raw = p
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| p.downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let at = info.location().map(|l| l.to_string()).unwrap_or_default();
        let user = std::env::var("USERNAME").unwrap_or_default();
        let host = std::env::var("COMPUTERNAME").unwrap_or_default();
        let pcs = [host.as_str(), PC_NAME.get().map_or("", String::as_str)];
        let msg = clean_msg(&raw, &user, &pcs);
        let stack: String = scrub(&at, &user, &pcs).chars().take(600).collect();
        {
            let Ok(mut seen) = ERRORS.lock() else { return };
            let key: String = msg.chars().take(100).collect();
            if seen.len() >= 10 || seen.contains(&key) {
                return;
            }
            seen.push(key);
        }
        // Dikirim dari thread bantu dengan jatah 2 detik: panic di thread UI tidak boleh
        // membekukan tray selama timeout jaringan.
        let (tx, rx) = std::sync::mpsc::channel();
        // Builder, bukan spawn: gagal membuat thread di dalam hook tidak boleh membuat app abort.
        let _ = std::thread::Builder::new().spawn(move || {
            send("error", json!({ "msg": msg, "stack": stack }));
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(Duration::from_secs(2));
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Contoh masukan dan hasil pembuang folder.
    #[test]
    fn strip_dirs_tabel() {
        let same = |s: &'static str| (s, s);
        for (inp, want) in [
            (
                "at f (file:///C:/Users/Budi%20Santoso/AppData/Local/Programs/app/resources/app.asar/main.js:202:3)",
                "at f (main.js:202:3)",
            ),
            (
                r"at g (C:\Users\Budi Santoso\app\x.js:10:5)",
                "at g (x.js:10:5)",
            ),
            (
                r"open 'D:\Rahasia\Kerja\presets.json'",
                "open 'presets.json'",
            ),
            (r"at \\nas\share\lib\y.js:1:1", "at y.js:1:1"),
            ("at /home/budi/app/main.js:3:4", "at main.js:3:4"),
            (r"open 'C:\Users\D'Angelo Putra\x.json'", "open 'x.json'"),
            (
                "at a (file:///C:/Users/Budi%20(Kerja)/app.asar/electron/main.js:9:1)",
                "at a (main.js:9:1)",
            ),
            (
                r"at b (C:\Program Files (x86)\Some App\x.js:1:1)",
                "at b (x.js:1:1)",
            ),
            (
                r"upload 3/10 gagal di C:\Users\Budi\x.mp4",
                "upload 3/10 gagal di x.mp4",
            ),
            same("frame 1/2 gagal"),
            same("read/write error"),
            same("at node:internal/process/task_queues:95:5"),
            same("TypeError: Cannot read properties of undefined (reading 'scene')"),
        ] {
            assert_eq!(strip_dirs(inp), want, "input: {inp}");
        }
    }

    #[test]
    fn strip_dirs_input_raksasa_cepat() {
        let big = "a/".repeat(5_000_000);
        let t0 = std::time::Instant::now();
        let out = strip_dirs(&big);
        assert!(
            t0.elapsed() < Duration::from_millis(500),
            "{:?}",
            t0.elapsed()
        );
        assert!(out.len() <= 20_000);
        assert_eq!(strip_dirs(&"a".repeat(30_000)).len(), 20_000);
    }

    #[test]
    fn state_besar_ditolak() {
        let d = std::env::temp_dir().join(format!("zov-state-{}", std::process::id()));
        std::fs::write(&d, "x".repeat(70)).unwrap();
        assert!(read_limited(&d, 64).is_err());
        assert_eq!(read_limited(&d, 70).unwrap().len(), 70);
        let _ = std::fs::remove_file(&d);
    }

    #[test]
    fn scrub_dan_pesan() {
        assert_eq!(
            scrub(
                r"panicked at C:\Users\budi\src\a.rs:3:1 (budi)",
                "budi",
                &[]
            ),
            "panicked at a.rs:3:1 (<user>)"
        );
        assert_eq!(clean_msg("", "x", &[]), "Error");
        assert_eq!(clean_msg("   ", "x", &[]), "Error");
        assert_eq!(clean_msg(&"z".repeat(1000), "", &[]).len(), 300);
        // Nama PC (komputer dan `nama` config) disamarkan; nama kosong dilewati.
        assert_eq!(
            clean_msg(
                "PC-Studio ke Kasir gagal (budi)",
                "budi",
                &["PC-Studio", "", "Kasir"]
            ),
            "<pc> ke <pc> gagal (<user>)"
        );
    }

    #[test]
    fn os_arch_lang() {
        assert_eq!(os_name(22000), "Windows 11");
        assert_eq!(os_name(22631), "Windows 11");
        assert_eq!(os_name(21999), "Windows 10");
        assert_eq!(os_name(19045), "Windows 10");
        assert_eq!(node_arch("x86_64"), "x64");
        assert_eq!(node_arch("aarch64"), "arm64");
        assert_eq!(node_arch("x86"), "ia32");
        assert_eq!(lang_tag("id_ID"), "id-ID");
        assert_eq!(lang_tag("id-ID"), "id-ID");
        assert_eq!(lang_tag("zh-Hans-CN-x-private-use"), "zh-Hans-CN-x-pri");
        assert!(lang_tag("zh-Hans-CN-x-private-use").len() <= 16);
        // nilai nyata dari mesin ini
        assert!(windows_build() >= 10240);
        let l = locale();
        assert!(!l.is_empty() && !l.contains('_') && l.len() <= 16, "{l}");
    }

    #[test]
    fn uid_uuid_v4() {
        let u = uuid_v4([0xFF; 16]);
        assert_eq!(u, "ffffffff-ffff-4fff-bfff-ffffffffffff");
        assert!(valid_uid(&u));
        assert!(!valid_uid("short"));
        assert!(!valid_uid("has space in it"));
    }

    #[test]
    fn tanggal_utc() {
        assert_eq!(utc_day(0), "1970-01-01");
        assert_eq!(utc_day(951_782_400), "2000-02-29");
        assert_eq!(utc_day(1_700_000_000), "2023-11-14");
        assert_eq!(utc_day(86_399), "1970-01-01");
        assert_eq!(utc_day(86_400), "1970-01-02");
        assert_eq!(today().len(), 10);
    }

    #[test]
    fn nama_event_sah_dan_bebas_data_user() {
        for e in ALL_EVENTS {
            assert!(valid_ev(e), "{e}");
        }
        // widget: nama monitor tidak ikut ke nama event
        let m = widget_event(&Widget::Monitor("DISPLAY2".into()));
        assert_eq!(m, "f_widget_one");
        assert_eq!(widget_event(&Widget::All), "f_widget_all");
        assert_eq!(widget_event(&Widget::Hidden), "f_widget_hidden");
        assert_eq!(lang_event(Lang::Id), "f_lang_id");
        assert_eq!(lang_event(Lang::En), "f_lang_en");
        assert_eq!(talk_event(Source::Pointer), "f_talk_widget");
        // kode tombol tidak bocor ke nama event
        assert_eq!(talk_event(Source::Tombol(0x70)), "f_talk_hotkey");
        for e in [
            m,
            widget_event(&Widget::All),
            widget_event(&Widget::Hidden),
            lang_event(Lang::Id),
            lang_event(Lang::En),
            talk_event(Source::Pointer),
            talk_event(Source::Tombol(0x71)),
            EV_OBS,
        ] {
            assert!(valid_ev(e) && e.starts_with("f_"), "{e}");
            assert!(
                !e.contains("display") && !e.chars().any(|c| c.is_ascii_digit()),
                "{e}"
            );
        }
        for bad in ["", "F_x", "f x", "f/x", "f+x", "1f", &"f".repeat(33)] {
            assert!(!valid_ev(bad), "{bad}");
        }
    }

    #[test]
    fn keputusan_start_dari_state() {
        let st = |installed, ver: Option<&str>| State {
            uid: "u".into(),
            installed,
            ver: ver.map(Into::into),
            day: None,
        };
        // belum terpasang -> install; gagal = tetap belum terpasang, ver tetap disimpan
        let mut s = st(false, None);
        assert_eq!(plan_start(&s, "1.0.0"), Plan::Install);
        apply_start(&mut s, &Plan::Install, false, "1.0.0");
        assert!(!s.installed);
        assert_eq!(s.ver.as_deref(), Some("1.0.0"));
        assert_eq!(plan_start(&s, "1.0.0"), Plan::Install);
        apply_start(&mut s, &Plan::Install, true, "1.0.0");
        assert!(s.installed);
        // versi sama -> tidak ada
        assert_eq!(plan_start(&s, "1.0.0"), Plan::Nothing);
        // versi beda -> update dengan versi lama; gagal = ver lama tidak diganti
        let p = plan_start(&s, "1.1.0");
        assert_eq!(
            p,
            Plan::Update {
                from: "1.0.0".into()
            }
        );
        apply_start(&mut s, &p, false, "1.1.0");
        assert_eq!(s.ver.as_deref(), Some("1.0.0"));
        assert_eq!(plan_start(&s, "1.1.0"), p);
        apply_start(&mut s, &p, true, "1.1.0");
        assert_eq!(s.ver.as_deref(), Some("1.1.0"));
        // terpasang tapi ver hilang -> tidak ada update, ver disimpan
        let mut s = st(true, None);
        assert_eq!(plan_start(&s, "1.1.0"), Plan::Nothing);
        apply_start(&mut s, &Plan::Nothing, true, "1.1.0");
        assert_eq!(s.ver.as_deref(), Some("1.1.0"));
    }

    #[test]
    fn keputusan_ping() {
        let mut s = State::default();
        assert!(need_ping(&s, "2026-11-24"));
        s.day = Some("2026-11-24".into());
        assert!(!need_ping(&s, "2026-11-24"));
        assert!(need_ping(&s, "2026-11-25"));
    }

    #[test]
    fn state_bolak_balik_dan_rusak() {
        let s = State {
            uid: uuid_v4([7; 16]),
            installed: true,
            ver: Some("0.1.0".into()),
            day: Some("2026-11-24".into()),
        };
        assert_eq!(parse_state(&state_json(&s)), s);
        // rusak atau uid tidak sah = state kosong / uid dibuat ulang
        assert_eq!(parse_state("bukan json"), State::default());
        assert!(parse_state(r#"{"uid":"x y","installed":1}"#).uid.is_empty());
    }

    #[test]
    fn fitur_sekali_per_hari() {
        let mut d = Dedupe {
            day: String::new(),
            sent: Vec::new(),
        };
        assert!(d.first("2026-11-24", EV_OBS));
        assert!(!d.first("2026-11-24", EV_OBS));
        assert!(d.first("2026-11-24", "f_lang_id"));
        assert!(!d.first("2026-11-24", "f_lang_id"));
        // hari baru: mulai ulang
        assert!(d.first("2026-11-25", EV_OBS));
        assert!(!d.first("2026-11-25", EV_OBS));
    }

    #[test]
    fn deteksi_build_terpasang() {
        let roots = vec![
            r"C:\Program Files".to_string(),
            String::new(),
            r"C:\Users\Budi\AppData\Local\Programs".to_string(),
        ];
        assert!(is_install_dir(r"C:\Program Files\Zov", &roots));
        assert!(is_install_dir(r"c:\program files\zov\", &roots));
        assert!(is_install_dir(r"\\?\C:\Program Files\Zov", &roots));
        assert!(is_install_dir(
            r"C:\Users\Budi\AppData\Local\Programs\Zov",
            &roots
        ));
        // build dev, folder lain, atau subfolder tidak mengirim
        assert!(!is_install_dir(r"O:\Project\Zov\target\release", &roots));
        assert!(!is_install_dir(r"C:\Program Files\Zov\sub", &roots));
        assert!(!is_install_dir(r"C:\Program Files\Other", &roots));
        assert!(!is_install_dir(r"\Zov", &roots));
        assert!(!is_install_dir(r"C:\Program Files\Zov", &[]));
        assert!(!is_install_dir(r"C:\Program Files\Zov", &[String::new()]));
    }

    #[test]
    fn build_dev_tidak_mengirim() {
        // `cargo test` jalan dari `target\...`, bukan folder pemasangan.
        assert!(!enabled());
        assert!(BASE.get().is_none());
    }
}
