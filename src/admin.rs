//! Mode administrator: proses biasa tidak menerima tombol saat jendela aktif jalan sebagai admin
//! (UIPI). Zov ikut jalan sebagai admin lewat scheduled task milik user dengan level tertinggi,
//! jadi tanpa UAC tiap start. Task dibuat dan dihapus oleh `zov admin on|off` yang dijalankan
//! lewat UAC dari Settings.
//!

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use windows_sys::core::GUID;
use windows_sys::w;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_CANCELLED,
};
use windows_sys::Win32::Security::Authentication::Identity::{GetUserNameExW, NameSamCompatible};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TokenElevationType, TokenElevationTypeLimited,
    TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject, CREATE_NO_WINDOW,
    INFINITE,
};
use windows_sys::Win32::System::WindowsProgramming::GetUserNameW;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX64, FOLDERID_ProgramFilesX86,
    SHGetKnownFolderPath, ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

/// Berkas XML sementara di folder exe (hanya admin yang bisa menulis di Program Files).
const XML_FILE: &str = "zov-admin-task.xml";

/// Hasil `CreateMutexW`: apakah instance ini yang memegang mutex.
#[derive(Debug, PartialEq, Eq)]
pub enum MutexState {
    Acquired,
    /// Sudah dipegang proses lain.
    Taken,
    Failed,
}

/// `created` = handle tidak null; `err` = `GetLastError` tepat setelah panggilan. Mutex milik
/// proses admin yang dibuka dari proses biasa gagal dengan `ERROR_ACCESS_DENIED`: itu berarti
/// sudah jalan, bukan galat.
pub fn mutex_state(created: bool, err: u32) -> MutexState {
    match (created, err) {
        (false, ERROR_ACCESS_DENIED) => MutexState::Taken,
        (false, _) => MutexState::Failed,
        (true, ERROR_ALREADY_EXISTS) => MutexState::Taken,
        (true, _) => MutexState::Acquired,
    }
}

/// Serahkan ke task hanya dari proses biasa, bukan yang dimulai task itu sendiri (anti putar-putar),
/// dan hanya untuk exe di Program Files.
pub fn handoff_decision(elevated: bool, from_task: bool, in_pf: bool) -> bool {
    !elevated && !from_task && in_pf
}

/// Komponen path huruf kecil, tanpa awalan `\\?\` dan pemisah ganda.
fn parts(p: &str) -> Vec<String> {
    p.trim_start_matches(r"\\?\")
        .split(['\\', '/'])
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// `exe` berada di bawah salah satu folder `dirs`, dibandingkan per komponen tanpa beda huruf:
/// `C:\Program Files Evil\..` bukan di `C:\Program Files`. Path dengan `..` ditolak.
pub fn in_program_files(exe: &Path, dirs: &[PathBuf]) -> bool {
    let e = parts(&exe.to_string_lossy());
    if e.iter().any(|c| c == "..") {
        return false;
    }
    dirs.iter().any(|d| {
        let d = parts(&d.to_string_lossy());
        !d.is_empty() && e.len() > d.len() && e[..d.len()] == d[..]
    })
}

/// Nama task per user.
pub fn task_name(user: &str) -> String {
    format!("Zov Admin - {user}")
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// XML task: tanpa trigger (hanya dijalankan `schtasks /Run`), token interaktif dengan level
/// tertinggi, satu instance, tanpa batas waktu, tidak berhenti saat baterai. Prioritas 4 = normal
/// (bawaan 7 menjalankan proses dengan prioritas di bawah normal, buruk untuk audio).
pub fn task_xml(exe: &str, user: &str) -> String {
    let exe = xml_escape(exe);
    let user = xml_escape(user);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"{exe}"</Command>
      <Arguments>run --dari-task</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// UTF-16 LE dengan BOM, seperti yang diminta header XML.
fn utf16_bom(s: &str) -> Vec<u8> {
    [0xFEFFu16]
        .into_iter()
        .chain(s.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

/// Baca info token proses ini; `None` kalau gagal.
fn token_info<T: Default>(class: i32) -> Option<T> {
    let mut token = std::ptr::null_mut();
    // SAFETY: handle proses semu tidak perlu ditutup; `token` ditulis hanya kalau berhasil.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let mut v = T::default();
    let mut ret = 0u32;
    // SAFETY: `v` T berukuran tetap yang sesuai kelas info; panjang yang diberikan = ukurannya.
    let ok = unsafe {
        GetTokenInformation(
            token,
            class,
            (&mut v as *mut T).cast(),
            std::mem::size_of::<T>() as u32,
            &mut ret,
        )
    } != 0;
    // SAFETY: `token` dibuka di atas dan hanya ditutup di sini.
    unsafe { CloseHandle(token) };
    ok.then_some(v)
}

/// Proses ini jalan dengan hak administrator penuh. Dihitung sekali.
pub fn is_elevated() -> bool {
    static E: OnceLock<bool> = OnceLock::new();
    *E.get_or_init(|| {
        token_info::<TOKEN_ELEVATION>(TokenElevation).is_some_and(|t| t.TokenIsElevated != 0)
    })
}

/// User bisa menaikkan hak: sudah elevated, atau token terbatas milik akun administrator.
pub fn user_is_admin() -> bool {
    is_elevated() || token_info::<i32>(TokenElevationType) == Some(TokenElevationTypeLimited)
}

/// Path folder known folder (dari Windows, bukan env var yang bisa diubah user).
fn known_folder(id: &GUID) -> Option<PathBuf> {
    let mut p: *mut u16 = std::ptr::null_mut();
    // SAFETY: `id` valid; `p` ditulis Windows dan wajib dibebaskan dengan CoTaskMemFree.
    let hr = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p) };
    let out = if hr >= 0 && !p.is_null() {
        // SAFETY: `p` string lebar berakhiran nol dari Windows, hidup sampai dibebaskan.
        let s = unsafe {
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
        };
        Some(PathBuf::from(s))
    } else {
        None
    };
    // SAFETY: `p` null atau milik kita dari SHGetKnownFolderPath; boleh dibebaskan sekali.
    unsafe { CoTaskMemFree(p.cast()) };
    out
}

/// Folder Program Files (asli, X64, X86) dari known folder.
pub fn program_files_dirs() -> Vec<PathBuf> {
    [
        &FOLDERID_ProgramFiles,
        &FOLDERID_ProgramFilesX64,
        &FOLDERID_ProgramFilesX86,
    ]
    .into_iter()
    .filter_map(known_folder)
    .collect()
}

/// Exe ini ada di bawah Program Files (pemasangan semua pengguna).
pub fn exe_in_program_files() -> bool {
    std::env::current_exe().is_ok_and(|e| in_program_files(&e, &program_files_dirs()))
}

/// Nama user dari `GetUserNameW` (bukan env var).
fn user_name() -> Option<String> {
    let mut buf = [0u16; 257];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` hidup selama panggilan dan `len` = kapasitasnya dalam karakter.
    if unsafe { GetUserNameW(buf.as_mut_ptr(), &mut len) } == 0 {
        return None;
    }
    // `len` termasuk nol penutup.
    let n = usize::try_from(len).ok()?.saturating_sub(1).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..n]);
    (!s.is_empty()).then_some(s)
}

/// User token ini sebagai `DOMAIN\user` untuk `<UserId>` task (bukan env var).
fn sam_name() -> Option<String> {
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` hidup selama panggilan dan `len` = kapasitasnya dalam karakter.
    if !unsafe { GetUserNameExW(NameSamCompatible, buf.as_mut_ptr(), &mut len) } {
        return None;
    }
    // Saat berhasil `len` tanpa nol penutup.
    let n = usize::try_from(len).ok()?.min(buf.len());
    let s = String::from_utf16_lossy(&buf[..n]);
    (!s.is_empty()).then_some(s)
}

/// Folder dari `GetSystemDirectoryW` atau `GetWindowsDirectoryW`.
fn win_dir(f: unsafe extern "system" fn(*mut u16, u32) -> u32) -> Option<PathBuf> {
    let mut buf = [0u16; 260];
    // SAFETY: `buf` hidup selama panggilan; kapasitas = panjangnya.
    let n = unsafe { f(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

/// Jalankan `schtasks` tanpa jendela; keberhasilan hanya dari kode keluar (teksnya dilokalkan
/// dan bisa memuat nama user atau path, jadi tidak dibaca dan tidak dicatat).
fn schtasks(args: &[&dyn AsRef<OsStr>]) -> Result<(), i32> {
    let exe = win_dir(GetSystemDirectoryW).ok_or(-1)?.join("schtasks.exe");
    let status = Command::new(exe)
        .args(args.iter().map(|a| a.as_ref()))
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| -1)?;
    match status.code() {
        Some(0) => Ok(()),
        Some(c) => Err(c),
        None => Err(-1),
    }
}

fn create_task(exe: &Path) -> Result<(), i32> {
    use std::io::Write;
    let name = task_name(&user_name().ok_or(-1)?);
    let xml_path = exe.with_file_name(XML_FILE);
    // Sisa dari proses yang terhenti; folder ini hanya bisa ditulis admin.
    let _ = std::fs::remove_file(&xml_path);
    let bytes = utf16_bom(&task_xml(&exe.to_string_lossy(), &sam_name().ok_or(-1)?));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&xml_path)
        .and_then(|mut f| f.write_all(&bytes))
        .map_err(|_| -2)?;
    let r = schtasks(&[&"/Create", &"/TN", &name, &"/XML", &xml_path, &"/F"]);
    let _ = std::fs::remove_file(&xml_path);
    r
}

/// Hapus task; task yang memang tidak ada dianggap sukses.
fn delete_task() -> Result<(), i32> {
    let name = task_name(&user_name().ok_or(-1)?);
    match schtasks(&[&"/Delete", &"/TN", &name, &"/F"]) {
        Ok(()) => Ok(()),
        Err(c) => match schtasks(&[&"/Query", &"/TN", &name]) {
            Err(_) => Ok(()),
            Ok(()) => Err(c),
        },
    }
}

/// Mulai task (proses elevated yang meneruskan). `true` = diterima Task Scheduler.
fn run_task() -> bool {
    user_name().is_some_and(|u| schtasks(&[&"/Run", &"/TN", &task_name(&u)]).is_ok())
}

/// Di awal start: proses biasa di Program Files menyerahkan diri ke task. `true` = sudah
/// diserahkan, proses ini harus keluar. Gagal (task tidak ada) = `false`, jalan biasa.
pub fn try_handoff(from_task: bool) -> bool {
    handoff_decision(is_elevated(), from_task, exe_in_program_files()) && run_task()
}

/// `zov admin on|off` (dijalankan lewat UAC). Kode keluar 0 = sukses.
pub fn command(on: bool) -> i32 {
    if !is_elevated() {
        println!("admin: perlu hak administrator");
        return 1;
    }
    let Ok(exe) = std::env::current_exe() else {
        return 1;
    };
    if on && !in_program_files(&exe, &program_files_dirs()) {
        println!("admin: hanya untuk pemasangan semua pengguna");
        return 1;
    }
    match if on { create_task(&exe) } else { delete_task() } {
        Ok(()) => 0,
        Err(c) => {
            println!("admin: gagal (kode {c})");
            1
        }
    }
}

/// Hasil menjalankan `zov admin on|off` lewat UAC.
#[derive(Debug, PartialEq, Eq)]
pub enum Elevate {
    Done,
    /// User membatalkan dialog UAC.
    Cancelled,
    Failed(u32),
}

/// Jalankan `zov admin on|off` dengan verb `runas` dan tunggu selesai (panggil dari thread latar).
pub fn run_elevated(on: bool) -> Elevate {
    let Ok(exe) = std::env::current_exe() else {
        return Elevate::Failed(1);
    };
    let file = wide(exe.as_os_str());
    let params = wide(OsStr::new(if on { "admin on" } else { "admin off" }));
    // SAFETY: struct angka; nol adalah nilai awal yang sah.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = w!("runas");
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    info.nShow = SW_HIDE;
    // SAFETY: `info` valid; string berakhiran nol hidup selama panggilan.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        // SAFETY: dibaca langsung setelah panggilan gagal di thread yang sama.
        return match unsafe { GetLastError() } {
            ERROR_CANCELLED => Elevate::Cancelled,
            e => Elevate::Failed(e),
        };
    }
    let h = info.hProcess;
    if h.is_null() {
        return Elevate::Failed(1);
    }
    let mut code = 1u32;
    // SAFETY: `h` handle proses dari SEE_MASK_NOCLOSEPROCESS, milik kita; ditutup di sini.
    unsafe {
        WaitForSingleObject(h, INFINITE);
        if GetExitCodeProcess(h, &mut code) == 0 {
            code = 1;
        }
        CloseHandle(h);
    }
    if code == 0 {
        Elevate::Done
    } else {
        Elevate::Failed(code)
    }
}

/// Buka `target` (URL atau exe) lewat Explorer, jadi hasilnya jalan dengan hak user biasa
/// walau proses ini elevated.
pub fn open_unelevated(target: &str) -> std::io::Result<()> {
    // Tanpa shell yang jalan, explorer.exe dari proses admin bisa jadi shell baru yang ikut admin.
    // SAFETY: tanpa argumen; hanya menanyakan jendela desktop shell.
    if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetShellWindow() }.is_null() {
        return Err(std::io::Error::other("shell Windows tidak jalan"));
    }
    // Path lengkap, bukan pencarian PATH.
    let explorer = win_dir(GetWindowsDirectoryW)
        .ok_or_else(|| std::io::Error::other("folder Windows"))?
        .join("explorer.exe");
    Command::new(explorer)
        .arg(target)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pf() -> Vec<PathBuf> {
        vec![
            PathBuf::from(r"C:\Program Files"),
            PathBuf::from(r"C:\Program Files (x86)"),
        ]
    }

    fn inpf(p: &str) -> bool {
        in_program_files(Path::new(p), &pf())
    }

    #[test]
    fn program_files_per_komponen() {
        assert!(inpf(r"C:\Program Files\Zov\zov.exe"));
        assert!(inpf(r"c:\PROGRAM FILES\zov\ZOV.EXE"));
        assert!(inpf(r"C:\Program Files (x86)\Zov\zov.exe"));
        assert!(inpf(r"\\?\C:\Program Files\Zov\zov.exe"));
        assert!(inpf("C:/Program Files/Zov/zov.exe"));
        // Awalan nama yang sama bukan folder yang sama.
        assert!(!inpf(r"C:\Program Files Evil\Zov\zov.exe"));
        assert!(!inpf(r"C:\Program Filesx\zov.exe"));
        // Beda drive, per pengguna, folder itu sendiri, naik folder.
        assert!(!inpf(r"D:\Program Files\Zov\zov.exe"));
        assert!(!inpf(r"C:\Users\Budi\AppData\Local\Programs\Zov\zov.exe"));
        assert!(!inpf(r"C:\Program Files"));
        assert!(!inpf(r"C:\Program Files\..\Users\Budi\zov.exe"));
        // Daftar kosong atau folder kosong.
        assert!(!in_program_files(
            Path::new(r"C:\Program Files\Zov\zov.exe"),
            &[]
        ));
        assert!(!in_program_files(
            Path::new(r"C:\Program Files\Zov\zov.exe"),
            &[PathBuf::new()]
        ));
    }

    #[test]
    fn nama_task() {
        assert_eq!(task_name("Budi"), "Zov Admin - Budi");
    }

    #[test]
    fn handoff_semua_baris() {
        for elevated in [false, true] {
            for from_task in [false, true] {
                for in_pf in [false, true] {
                    let want = !elevated && !from_task && in_pf;
                    assert_eq!(handoff_decision(elevated, from_task, in_pf), want);
                }
            }
        }
        assert!(handoff_decision(false, false, true));
        assert!(!handoff_decision(true, false, true));
        assert!(!handoff_decision(false, true, true));
        assert!(!handoff_decision(false, false, false));
    }

    #[test]
    fn xml_task_setelan() {
        let x = task_xml(r"C:\Program Files\Zov\zov.exe", r"PC\Budi");
        assert!(!x.contains("<Triggers"));
        for s in [
            "<LogonType>InteractiveToken</LogonType>",
            "<RunLevel>HighestAvailable</RunLevel>",
            "<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>",
            "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>",
            "<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>",
            "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>",
            "<Priority>4</Priority>",
            r#"<Command>"C:\Program Files\Zov\zov.exe"</Command>"#,
            "<Arguments>run --dari-task</Arguments>",
            r"<UserId>PC\Budi</UserId>",
        ] {
            assert!(x.contains(s), "{s}");
        }
    }

    #[test]
    fn xml_escape_nilai() {
        let x = task_xml(r#"C:\A&B\<z>'"o".exe"#, r"PC\A&B");
        assert!(x.contains(r"<UserId>PC\A&amp;B</UserId>"));
        assert!(x.contains(r"C:\A&amp;B\&lt;z&gt;&apos;&quot;o&quot;.exe"));
        assert!(!x.contains("A&B"));
    }

    #[test]
    fn xml_utf16_dengan_bom() {
        let b = utf16_bom("a\u{e9}");
        assert_eq!(b, [0xFF, 0xFE, b'a', 0, 0xE9, 0]);
        let x = utf16_bom(&task_xml("x", "u"));
        assert_eq!(&x[..2], [0xFF, 0xFE]);
        assert_eq!(x.len() % 2, 0);
    }

    #[test]
    fn keputusan_mutex() {
        // Mutex milik proses admin dibuka dari proses biasa = sudah jalan.
        assert_eq!(mutex_state(false, ERROR_ACCESS_DENIED), MutexState::Taken);
        assert_eq!(mutex_state(true, ERROR_ALREADY_EXISTS), MutexState::Taken);
        assert_eq!(mutex_state(true, 0), MutexState::Acquired);
        assert_eq!(mutex_state(false, 0), MutexState::Failed);
        assert_eq!(mutex_state(false, 5000), MutexState::Failed);
    }

    /// Menyentuh OS sungguhan; tidak membuat task dan tidak butuh admin.
    #[test]
    #[ignore]
    fn pencarian_os() {
        let dirs = program_files_dirs();
        let env = std::env::var("ProgramFiles").unwrap();
        assert!(dirs
            .iter()
            .any(|d| d.to_string_lossy().eq_ignore_ascii_case(&env)));
        assert!(user_name().is_some());
        assert!(win_dir(GetSystemDirectoryW).is_some());
        assert!(win_dir(GetWindowsDirectoryW).is_some());
        assert!(sam_name().is_some_and(|s| s.contains('\\')));
    }
}
