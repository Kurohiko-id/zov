// Tanpa jendela konsol saat dibuka dari Explorer atau autostart; log diatur di `setup_output`.
#![windows_subsystem = "windows"]

use std::error::Error;
use std::os::windows::io::IntoRawHandle;
use std::process::ExitCode;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{GetLastError, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_CHAR};
use windows_sys::Win32::System::Console::{
    AttachConsole, GetConsoleMode, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS,
    STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Threading::CreateMutexW;
use zov::admin::{self, MutexState};
use zov::hotkey::{self, Hold, Hotkeys};
use zov::i18n::{self, t};
use zov::{config, net, packet::Key, settings, ui};

const USAGE: &str = "pakai: zov [run] | zov settings [--pc <nama>]... | zov talk <ip:port> <detik> | zov hold <ip:port> <F1..F24> | zov admin on|off\n\
                     kata sandi dibaca dari %APPDATA%\\Zov\\zov.conf (lihat README, bagian Config)";

fn main() -> ExitCode {
    // DLL yang dimuat belakangan hanya dicari di folder app dan System32, bukan folder kerja atau
    // PATH (penting saat jalan sebagai admin).
    // SAFETY: tanpa pointer; gagal = tetap urutan pencarian bawaan.
    unsafe {
        windows_sys::Win32::System::LibraryLoader::SetDefaultDllDirectories(
            windows_sys::Win32::System::LibraryLoader::LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // `run`: cek satu instance sebelum log dibuka, supaya instance kedua tidak memotong log
    // milik yang sedang jalan. `--ulang` = menunggu proses lama keluar.
    // Start biasa menunggu sebentar (start ulang lewat Explorer bisa bentrok dengan proses lama
    // yang sedang keluar); `--ulang` dan `--dari-task` menunggu lebih lama.
    let instance = match args.as_slice() {
        [] | ["run"] => Some(single_instance(Duration::from_secs(2))),
        ["run", "--ulang" | "--dari-task"] => Some(single_instance(Duration::from_secs(5))),
        _ => None,
    };
    setup_output(matches!(instance, Some(Ok(()))));
    if matches!(instance, Some(Ok(()))) {
        // Settings meminta inti ini keluar setelah memulai inti baru (Simpan, mode admin).
        ui::listen_quit();
    }
    let result = match instance {
        // Sudah jalan bukan galat: beri tahu saja.
        Some(Err(e)) => {
            ui::notice(&e.to_string());
            return ExitCode::SUCCESS;
        }
        _ => run(&args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            ui::notice(&format!("zov: {e}"));
            ExitCode::FAILURE
        }
    }
}

/// Stdout belum ada (dibuka dari Explorer/autostart, subsystem windows): pakai konsol induk
/// kalau dibuka dari cmd/PowerShell, kalau tidak `%APPDATA%\Zov\zov.log` (hanya `log`, yaitu
/// `run` yang lolos cek satu instance; dipotong tiap start). Tanpa log: hanya kotak pesan.
/// Redirect dari shell sudah punya handle dan tidak diubah. Log tidak pernah memuat rahasia.
fn setup_output(log: bool) {
    // SAFETY: hanya membaca handle standar proses ini.
    let out = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if has_output(out) {
        return;
    }
    // SAFETY: tanpa pointer; gagal = tidak ada konsol induk.
    let file = if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0 {
        std::fs::OpenOptions::new().write(true).open("CONOUT$")
    } else {
        ui::set_no_console();
        if !log {
            return;
        }
        log_file()
    };
    if let Ok(f) = file {
        // Handle sengaja tidak ditutup: dipakai sampai proses selesai.
        let h = f.into_raw_handle();
        // SAFETY: `h` handle berkas/konsol yang valid milik proses ini.
        unsafe {
            SetStdHandle(STD_OUTPUT_HANDLE, h);
            SetStdHandle(STD_ERROR_HANDLE, h);
        }
    }
}

/// Handle stdout yang benar-benar menampung log: berkas, pipa, atau konsol. Handle kosong dan
/// perangkat `NUL` (anak yang dijalankan dengan `Stdio::null()`) tidak dihitung.
fn has_output(h: HANDLE) -> bool {
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        return false;
    }
    // SAFETY: `h` handle standar proses ini; hanya ditanya jenisnya.
    if unsafe { GetFileType(h) } != FILE_TYPE_CHAR {
        return true;
    }
    let mut mode = 0;
    // SAFETY: `mode` milik kita; berhasil hanya untuk konsol.
    unsafe { GetConsoleMode(h, &mut mode) != 0 }
}

fn log_file() -> std::io::Result<std::fs::File> {
    let dir = config::path()
        .map_err(|e| std::io::Error::other(e.to_string()))?
        .parent()
        .map(std::path::Path::to_path_buf)
        .ok_or_else(|| std::io::Error::other("folder config"))?;
    zov::safefs::ensure_dir(&dir)?;
    // Inti mode admin menulis di folder milik user: folder dikunci dan link ditolak (safefs).
    let _locks = zov::safefs::guard(&dir)?;
    zov::safefs::create_fresh(&dir.join("zov.log"))
}

/// Satu `zov run` per sesi Windows. Mutex yang sudah dipegang proses lain ditunggu sampai `wait`
/// (proses lama sedang keluar). Mutex milik proses admin ditolak dengan access denied: itu juga
/// "sudah jalan". Handle mutex dibiarkan terbuka sampai proses selesai.
fn single_instance(wait: Duration) -> Result<(), Box<dyn Error>> {
    let end = Instant::now() + wait;
    loop {
        // SAFETY: nama diakhiri nol; tanpa atribut keamanan; handle tidak dipakai selain dibiarkan hidup.
        let h = unsafe { CreateMutexW(std::ptr::null(), 0, windows_sys::w!("Local\\Zov.Run")) };
        // SAFETY: dibaca langsung setelah CreateMutexW di thread yang sama.
        let err = unsafe { GetLastError() };
        match admin::mutex_state(!h.is_null(), err) {
            MutexState::Acquired => return Ok(()),
            MutexState::Failed => return Err(t(i18n::lang(), i18n::Key::MutexFail).into()),
            MutexState::Taken => {}
        }
        if !h.is_null() {
            // SAFETY: `h` milik kita; dilepas supaya proses lama bisa menghapus mutex-nya.
            unsafe { windows_sys::Win32::Foundation::CloseHandle(h) };
        }
        if Instant::now() >= end {
            return Err(t(i18n::lang(), i18n::Key::AlreadyRunning).into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Muat config, serahkan ke task admin kalau perlu (proses biasa di Program Files dengan task
/// yang ada), lalu jalan. Penyerahan gagal = jalan biasa tanpa notif.
fn start(ulang: bool, from_task: bool) -> Result<(), Box<dyn Error>> {
    let c = config::load()?;
    if admin::try_handoff(from_task) {
        println!("diserahkan ke task administrator");
        return Ok(());
    }
    net::run(&c, ulang)
}

fn run(args: &[&str]) -> Result<(), Box<dyn Error>> {
    match args {
        [] | ["run"] => {
            // Pembukaan pertama (config belum ada): Settings dulu, bukan galat. Config yang ada
            // tapi salah tetap ditolak oleh `load`.
            if matches!(config::read_text(&config::path()?), Ok(None)) {
                return first_run();
            }
            start(false, false)
        }
        // Setelah settings menyimpan: proses lama mungkin belum melepas port dan hotkey.
        ["run", "--ulang"] => start(true, false),
        // Dimulai scheduled task (sudah elevated): tidak pernah menyerahkan lagi.
        ["run", "--dari-task"] => start(true, true),
        ["settings", rest @ ..] => settings::run(&pc_names(rest)?),
        // Dijalankan lewat UAC dari Settings.
        ["admin", mode @ ("on" | "off")] => std::process::exit(admin::command(*mode == "on")),
        ["talk", target, secs] => {
            let c = config::load()?;
            net::talk(target.parse()?, secs.parse()?, &c.key, c.mic)
        }
        ["hold", target, name] => {
            let c = config::load()?;
            hold(target.parse()?, name, &c.key, c.mic)
        }
        _ => Err(USAGE.into()),
    }
}

/// Config belum ada: buka `zov settings` sebagai proses anak (seperti dari tray) dan tunggu.
/// Simpan di sana memulai inti baru dan menyuruh proses ini keluar (`ui::listen_quit`); ditutup
/// tanpa simpan = keluar diam-diam.
fn first_run() -> Result<(), Box<dyn Error>> {
    use std::process::{Command, Stdio};
    Command::new(std::env::current_exe()?)
        .arg("settings")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    Ok(())
}

/// `--pc <nama>` berulang; nama harus sah.
fn pc_names(args: &[&str]) -> Result<Vec<String>, Box<dyn Error>> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(&a) = it.next() {
        match (a, it.next()) {
            ("--pc", Some(&n)) if config::valid_name(n) => out.push(n.to_string()),
            _ => return Err(USAGE.into()),
        }
    }
    Ok(out)
}

/// `zov hold`: tahan tombol untuk bicara; lepas atau lewat batas waktu, mic ditutup.
fn hold(
    target: std::net::SocketAddr,
    name: &str,
    key: &Key,
    mic: Option<String>,
) -> Result<(), Box<dyn Error>> {
    let vk = hotkey::parse_key(name).ok_or("tombol harus F1 sampai F24")?;
    let mut sender = net::Sender::new(key, mic)?;
    let hk = Hotkeys::register(&[vk])?;
    println!("tahan {name} untuk bicara ke {target}");
    loop {
        hk.wait_press()?;
        // Pesan basi atau tap sangat singkat: jangan buka mic kalau tombol sudah lepas.
        if !hk.is_down(0) {
            continue;
        }
        let mut h = Hold::default();
        h.press(Instant::now());
        sender.send_while(&[target], || h.keep(Instant::now(), hk.is_down(0)))?;
        // Setelah batas waktu, tunggu tombol lepas dulu supaya tidak langsung mulai lagi.
        while hk.is_down(0) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}
