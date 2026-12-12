//! Dua bahasa (Indonesia, English): `Key` + `t`, dan pemilihan bahasa.
//!
//! Teks log (`zov.log`) tetap Indonesia; yang lewat sini hanya teks yang dilihat user.
//! Teks dengan sisipan memakai `{}`, diisi `fill`.

use crate::config::{self, LangPref};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Id,
    En,
}

/// Primary language id 0x21 = Indonesia; selain itu English.
pub fn from_langid(id: u16) -> Lang {
    if id & 0x3FF == 0x21 {
        Lang::Id
    } else {
        Lang::En
    }
}

/// Bagian murni pemilihan bahasa: config (`id`/`en`) menang; `otomatis` memakai nilai registry
/// `Bahasa` (ditulis installer) kalau sah; terakhir bahasa tampilan Windows.
pub fn resolve(pref: LangPref, registry: Option<&str>, windows_ui: u16) -> Lang {
    match pref {
        LangPref::Id => Lang::Id,
        LangPref::En => Lang::En,
        LangPref::Auto => match registry.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("id") => Lang::Id,
            Some("en") => Lang::En,
            _ => from_langid(windows_ui),
        },
    }
}

/// Pilihan bahasa installer. Pemasangan semua pengguna (exe di Program Files) menulisnya ke
/// HKLM, karena HKCU di sana milik akun yang menaikkan hak (bisa akun admin lain); HKCU tetap
/// dibaca sebagai cadangan. Pemasangan per pengguna: HKCU saja.
fn registry_lang() -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    if crate::admin::exe_in_program_files() {
        registry_lang_in(HKEY_LOCAL_MACHINE).or_else(|| registry_lang_in(HKEY_CURRENT_USER))
    } else {
        registry_lang_in(HKEY_CURRENT_USER)
    }
}

/// Nilai string `Bahasa` di `<root>\Software\Zov`; `None` kalau tidak ada atau tidak terbaca.
fn registry_lang_in(root: windows_sys::Win32::System::Registry::HKEY) -> Option<String> {
    use windows_sys::w;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};
    let mut buf = [0u16; 16];
    let mut len = std::mem::size_of_val(&buf) as u32;
    // SAFETY: `root` kunci bawaan; nama statis berakhiran nol; `buf` hidup selama panggilan dan
    // `len` = ukurannya dalam byte; nilai yang lebih besar dari buffer gagal (ERROR_MORE_DATA).
    let r = unsafe {
        RegGetValueW(
            root,
            w!("Software\\Zov"),
            w!("Bahasa"),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if r != ERROR_SUCCESS {
        return None;
    }
    let n = (len as usize / 2).min(buf.len());
    let s = String::from_utf16(&buf[..n]).ok()?;
    Some(s.trim_end_matches('\0').to_string())
}

/// Bahasa yang dipakai proses ini; dihitung sekali (config > registry > Windows). Tidak
/// memakai `config::load`, supaya galat config pun tetap bisa ditampilkan dengan bahasanya.
pub fn lang() -> Lang {
    static LANG: OnceLock<Lang> = OnceLock::new();
    *LANG.get_or_init(|| {
        // SAFETY: tanpa argumen, hanya membaca setelan Windows.
        let ui = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
        resolve(
            config::lang_pref_from_file(),
            registry_lang().as_deref(),
            ui,
        )
    })
}

/// Isi sisipan `{}` berurutan.
pub fn fill(s: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(s.len() + 32);
    let mut it = args.iter();
    let mut rest = s;
    while let Some(i) = rest.find("{}") {
        out.push_str(&rest[..i]);
        out.push_str(it.next().copied().unwrap_or(""));
        rest = &rest[i + 2..];
    }
    out.push_str(rest);
    out
}

/// Satu tempat untuk enum, daftar `ALL`, dan `match` lengkap `t` (tanpa HashMap).
macro_rules! keys {
    ($($k:ident => $id:expr, $en:expr;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Key { $($k),* }

        impl Key {
            #[cfg(test)]
            const ALL: &'static [Key] = &[$(Key::$k),*];
        }

        pub fn t(l: Lang, k: Key) -> &'static str {
            match k {
                $(Key::$k => match l { Lang::Id => $id, Lang::En => $en },)*
            }
        }
    };
}

keys! {
    // Pesan galat config (tetap statis: tidak pernah memuat isi baris).
    CfgBad => "config salah", "invalid config";
    CfgLine => "baris", "line";
    CfgTooBig => "berkas lebih dari 16 KB", "file is larger than 16 KB";
    CfgLineForm => "baris harus berbentuk kunci = nilai", "line must look like key = value";
    CfgDup => "kunci ganda", "duplicate key";
    CfgBadName => "nama PC harus 1 sampai 32 byte, tanpa spasi di tepi atau karakter kontrol, dan bukan `semua`",
        "PC name must be 1 to 32 bytes, with no edge spaces or control characters, and not `semua`";
    CfgBadPort => "port harus 1024 sampai 65535", "port must be 1024 to 65535";
    CfgBadHeadset => "headset harus id device dari Wave Link", "headset must be a device id from Wave Link";
    CfgBadOutput => "output harus nama device output", "output must be an output device name";
    CfgBadMic => "mic harus nama device mic", "mic must be a microphone device name";
    CfgBadSchedule => "jadwal harus HH:MM-HH:MM dengan jam mulai dan selesai berbeda", "jadwal must be HH:MM-HH:MM with different start and end times";
    CfgBadDays => "jadwal.hari harus daftar sen,sel,rab,kam,jum,sab,min tanpa ganda", "jadwal.hari must list sen,sel,rab,kam,jum,sab,min without duplicates";
    CfgDaysNoSchedule => "jadwal.hari butuh jadwal", "jadwal.hari needs jadwal";
    CfgBadNotif => "guard.notif harus ya atau tidak", "guard.notif must be ya or tidak";
    CfgBadGrab => "tombol.ambil harus ya atau tidak", "tombol.ambil must be ya or tidak";
    CfgBadWidget => "widget harus semua, sembunyi, atau DISPLAY<n>", "widget must be semua, sembunyi, or DISPLAY<n>";
    CfgBadVolume => "volume harus 0 sampai 100", "volume must be 0 to 100";
    CfgBadKey => "tombol harus F1 sampai F24", "key must be F1 to F24";
    CfgDupKey => "tombol yang sama dipakai dua kali", "the same key is used twice";
    CfgIpLan => "alamat IP harus alamat LAN", "IP address must be a LAN address";
    CfgIpBad => "alamat IP tidak valid", "invalid IP address";
    CfgIpV4 => "alamat IP harus IPv4", "IP address must be IPv4";
    CfgUnknown => "kunci tidak dikenal", "unknown key";
    CfgNameEmpty => "nama PC kosong; isi `nama` di config", "PC name is empty; set `nama` in the config";
    CfgPassMissing => "kata_sandi wajib ada", "kata_sandi is required";
    CfgPassShort => "kata_sandi minimal 8 karakter", "kata_sandi needs at least 8 characters";
    CfgPassExample => "kata_sandi masih contoh dari panduan; ganti", "kata_sandi is still the guide's example; change it";
    CfgVolLow => "volume.kecil tidak boleh lebih besar dari volume.normal", "volume.kecil can't be higher than volume.normal";
    CfgKeyFail => "kunci gagal dibuat", "could not create the key";
    CfgBadLang => "bahasa harus otomatis, id, atau en", "bahasa must be otomatis, id, or en";
    // Berkas config.
    NoAppdata => "variabel APPDATA tidak ada", "APPDATA variable is missing";
    CfgOpenFail => "config tidak bisa dibuka ({}): {}", "config can't be opened ({}): {}";
    CfgNotUtf8 => "config bukan UTF-8 yang sah", "config is not valid UTF-8";
    CfgNotFound => "config tidak ditemukan: {}\nbuat berkas itu (panduan: README, bagian Config), isi minimal:\nnama = PC-Studio\nkata_sandi = <kalimat panjang milikmu>\natau jalankan `zov settings`",
        "config not found: {}\ncreate that file (guide: README, Config section), minimum content:\nnama = PC-Studio\nkata_sandi = <your long passphrase>\nor run `zov settings`";
    // Aplikasi: tray, menu, widget, notif.
    AllPcs => "Semua PC", "All PCs";
    WidgetAllLabel => "Semua", "All";
    MenuSettings => "Settings", "Settings";
    MenuExit => "Keluar", "Exit";
    MenuPause => "Pause", "Pause";
    Pause15 => "15 menit", "15 minutes";
    Pause60 => "1 jam", "1 hour";
    Pause480 => "8 jam", "8 hours";
    PauseForever => "Sampai dilanjutkan", "Until resumed";
    MenuResume => "Lanjutkan", "Resume";
    PausedUntil => "Pause sampai {}", "Paused until {}";
    PausedForever => "Pause sampai dilanjutkan", "Paused until resumed";
    WidgetPaused => "Pause", "Paused";
    OffSchedule => "Di luar jadwal (aktif {})", "Outside schedule (active {})";
    PeerPaused => "{} (pause)", "{} (paused)";
    MutedTitle => "Intercom dibisukan", "Intercom muted";
    MutedNoOutput => "Device output Zov tidak ada", "Zov output device not found";
    AlreadyRunning => "Zov sudah jalan (lihat icon mic di taskbar)", "Zov is already running (see the mic icon in the taskbar)";
    MutexFail => "mutex satu instance gagal dibuat", "could not create the single-instance mutex";
    RestartFail => "zov gagal jalan ulang, tetap jalan dengan config lama: {}", "Zov could not restart and keeps running with the old config: {}";
    TrayClassFail => "kelas jendela tray gagal didaftarkan", "could not register the tray window class";
    TrayWindowFail => "jendela tray gagal dibuat", "could not create the tray window";
    MsgLoopStopped => "antrean pesan Windows berhenti", "the Windows message queue stopped";
    HotkeyFail => "tombol F{} tidak bisa didaftarkan (mungkin sudah dipakai app lain): {}", "key F{} can't be registered (another app may be using it): {}";
    HookFail => "hook keyboard gagal dipasang: {}", "could not install the keyboard hook: {}";
    // Settings: pesan.
    BadField => "isian tidak boleh berisi baris baru atau karakter kontrol", "fields can't contain line breaks or control characters";
    WriteFail => "gagal menulis config: {}", "could not write config: {}";
    ConfigNow => "Config sekarang: {}", "Current config: {}";
    AutostartFail => "Gagal mengubah jalan saat Windows start (kode {})", "Could not change start with Windows (code {})";
    TestMic => "Tes mic", "Mic test";
    TestOutput => "Tes output", "Output test";
    MicMissing => "mic tidak ditemukan", "mic not found";
    MicTimeout => "ditutup setelah 15 detik", "closed after 15 seconds";
    // Settings: pilihan ComboBox.
    DefaultWindows => "Default Windows", "Windows default";
    KeyNone => "Tidak ada", "None";
    WidgetAll => "Semua monitor", "All monitors";
    WidgetHidden => "Sembunyi", "Hidden";
    Primary => " (utama)", " (primary)";
    LangAuto => "Otomatis", "Automatic";
    LangId => "Indonesia", "Indonesia";
    LangEn => "English", "English";
    // Settings: teks di ui/settings.slint (global Strings).
    TabGeneral => "Umum", "General";
    TabPassword => "Perangkat", "Devices";
    TabHotkeys => "Tombol", "Hotkeys";
    TabAudio => "Suara", "Audio";
    TabGuard => "Guard", "Guard";
    TabObs => "OBS", "OBS";
    PcName => "Nama PC", "PC name";
    Autostart => "Jalan saat Windows start", "Start with Windows";
    AdminLabel => "Jalankan sebagai administrator", "Run as administrator";
    AdminNote => "Supaya tombol bicara jalan saat game atau aplikasi admin aktif.", "So the talk key works while a game or admin app is active.";
    AdminNeedAllUsers => "Perlu dipasang untuk semua pengguna", "Needs an all-users install";
    AdminNeedAdmin => "Perlu akun administrator", "Needs an administrator account";
    AdminCancelled => "Dibatalkan", "Cancelled";
    AdminApplied => "Diterapkan, Zov dijalankan ulang", "Applied, Zov restarted";
    Saved => "Tersimpan, Zov dijalankan ulang", "Saved, Zov restarted";
    RestartElevated => "Zov jalan sebagai administrator; tutup jendela ini, buka Settings dari tray, lalu Simpan lagi", "Zov runs as administrator; close this window, open Settings from the tray, then Save again";
    AdminFail => "Gagal mengubah mode administrator (kode {})", "Could not change administrator mode (code {})";
    WidgetLabel => "Widget taskbar", "Taskbar widget";
    WidgetNote => "Sembunyi: bicara lewat hotkey (icon tray tidak bisa ditahan).", "Hidden: talk with the hotkey (the tray icon can't be held).";
    LanguageLabel => "Bahasa", "Language";
    Version => "Versi", "Version";
    UpdateLabel => "Update", "Update";
    UpdateCheckBtn => "Cek update", "Check for updates";
    UpdateInstallBtn => "Pasang update", "Install update";
    UpdateOpenBtn => "Buka halaman rilis", "Open release page";
    UpdateChecking => "Mengecek...", "Checking...";
    UpdateLatest => "Versi terbaru (v{})", "Up to date (v{})";
    UpdateAvailable => "v{} tersedia", "v{} available";
    UpdateCheckFail => "Gagal cek update", "Update check failed";
    UpdateDownloading => "Mengunduh {} / {} MB", "Downloading {} / {} MB";
    UpdateInstalling => "Memasang...", "Installing...";
    UpdateInstallFail => "Gagal memasang update", "Could not install the update";
    UpdateBalloonTitle => "Zov v{} tersedia", "Zov v{} available";
    UpdateBalloonText => "Buka Settings > Tentang untuk memasang.", "Open Settings > About to install.";
    SupportTitle => "Dukung developer", "Support the developer";
    SupportSite => "Dukung developer di kurohiko.id", "Support the developer at kurohiko.id";
    HelpTitle => "Bantuan", "Help";
    ReportIssue => "Laporkan masalah", "Report a problem";
    LogLabel => "Log (zov.log)", "Log (zov.log)";
    LogOpen => "Buka folder", "Open folder";
    HelpNote => "Salin zov.log sebelum Zov dijalankan ulang. Log berisi nama PC dan alamat LAN: cek dulu sebelum dilampirkan.", "Copy zov.log before Zov restarts. The log contains PC names and LAN addresses: check it before attaching.";
    IssueTitle => "Masalah: ", "Problem: ";
    IssueBody => "Versi Zov: {}\nWindows: {}\nBahasa: {}\n\n**Apa yang terjadi?**\n\n**Langkah untuk mengulang:**\n1. \n\n**Yang diharapkan:**\n\nLampirkan zov.log (Settings > Tentang > Log > Buka folder) kalau bisa. Cek dulu isinya: log berisi nama PC dan alamat LAN.", "Zov version: {}\nWindows: {}\nLanguage: {}\n\n**What happened?**\n\n**Steps to reproduce:**\n1. \n\n**Expected:**\n\nAttach zov.log (Settings > About > Log > Open folder) if you can. Check it first: the log contains PC names and LAN addresses.";
    SupportKofi => "Buy me a coffee", "Buy me a coffee";
    SupportSaweria => "Traktir lewat Saweria", "Tip via Saweria";
    SupportTopup => "Top up game kamu", "Top up your games";
    NewPassword => "Kata sandi baru", "New password";
    PasswordNote => "Kosong = tidak diubah. Pakai kalimat panjang (4 kata atau lebih), sama di semua PC.",
        "Leave empty to keep it. Use a long passphrase (4 or more words), the same on every PC.";
    HotkeysTitle => "Hotkey bicara", "Talk hotkeys";
    GrabKeys => "Ambil alih tombol", "Take over keys";
    GrabNote => "Mati: tombol tetap sampai ke aplikasi lain (satu tekan = dua aksi).", "Off: keys still reach other apps (one press = two actions).";
    VolumeTitle => "Volume suara masuk", "Incoming volume";
    VolumeNormal => "Volume normal", "Normal volume";
    VolumeLow => "Volume kecil", "Low volume";
    MicTitle => "Mic", "Microphone";
    MicPick => "Pilih mic", "Choose mic";
    MicHold => "Tahan buat tes", "Hold to test";
    OutputTitle => "Output", "Output";
    OutputPick => "Output intercom", "Intercom output";
    OutputTest => "Tes output", "Test output";
    GuardNotif => "Notif saat intercom dibisukan", "Notify when intercom is muted";
    GuardNote => "Intercom selalu dibisukan saat live kalau device output tidak ada; ini hanya mengatur notif.",
        "Intercom is always muted while live if the output device is missing; this only controls the notification.";
    TabSchedule => "Jadwal", "Schedule";
    TabAbout => "Tentang", "About";
    PeersTitle => "PC terhubung", "Connected PCs";
    PeersNone => "Belum ada PC lain terhubung", "No other PC connected yet";
    PeersOne => "Terhubung: 1 PC", "Connected: 1 PC";
    PeersCount => "Terhubung: {} PC", "Connected: {} PCs";
    PeerConnected => "terhubung", "connected";
    PeersNote => "Daftar saat Settings dibuka. Terhubung = satu LAN dan kata sandi sama.", "List as of when Settings opened. Connected = same LAN and same password.";
    PasswordTitle => "Kata sandi", "Password";
    SchedUse => "Pakai jadwal", "Use schedule";
    SchedHours => "Jam aktif (HH:MM)", "Active hours (HH:MM)";
    SchedDays => "Hari", "Days";
    SchedNote => "Di luar jadwal Zov pause: tidak mendengar, tidak mengirim.", "Outside the schedule Zov pauses: no listening, no sending.";
    DayMon => "Sen", "Mon";
    DayTue => "Sel", "Tue";
    DayWed => "Rab", "Wed";
    DayThu => "Kam", "Thu";
    DayFri => "Jum", "Fri";
    DaySat => "Sab", "Sat";
    DaySun => "Min", "Sun";
    BadScheduleTime => "jam jadwal harus HH:MM, mulai dan selesai berbeda", "schedule times must be HH:MM, start and end different";
    BadScheduleDays => "pilih minimal satu hari untuk jadwal", "pick at least one day for the schedule";
    ObsTitle => "OBS WebSocket", "OBS WebSocket";
    ObsPort => "Port", "Port";
    ObsPassword => "Kata sandi WebSocket baru", "New WebSocket password";
    ObsUndo => "Batal hapus", "Undo remove";
    ObsRemove => "Hapus", "Remove";
    ObsRemoveNote => "Kata sandi OBS dihapus saat Simpan.", "The OBS password is removed on Save.";
    ObsKeepNote => "Kosong = tidak diubah.", "Leave empty to keep it.";
    Close => "Tutup", "Close";
    Save => "Simpan", "Save";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semua_key_terisi_di_dua_bahasa() {
        assert!(Key::ALL.len() > 50);
        for k in Key::ALL {
            for l in [Lang::Id, Lang::En] {
                assert!(!t(l, *k).is_empty(), "{k:?} {l:?}");
            }
        }
    }

    #[test]
    fn sisipan_sama_di_dua_bahasa() {
        // Pesan bersisipan harus punya jumlah `{}` sama di kedua bahasa.
        for k in Key::ALL {
            let n = |l| t(l, *k).matches("{}").count();
            assert_eq!(n(Lang::Id), n(Lang::En), "{k:?}");
        }
    }

    #[test]
    fn langid_primary_0x21_indonesia() {
        assert_eq!(from_langid(0x0421), Lang::Id);
        assert_eq!(from_langid(0x0021), Lang::Id);
        assert_eq!(from_langid(0x0409), Lang::En);
        assert_eq!(from_langid(0x0000), Lang::En);
    }

    #[test]
    fn resolve_config_lalu_registry_lalu_windows() {
        let (id, en) = (0x0421, 0x0409);
        // Config id/en menang atas registry dan Windows.
        assert_eq!(resolve(LangPref::Id, Some("en"), en), Lang::Id);
        assert_eq!(resolve(LangPref::En, Some("id"), id), Lang::En);
        // Otomatis: registry sah menang atas Windows, tanpa beda huruf dan spasi tepi.
        assert_eq!(resolve(LangPref::Auto, Some("id"), en), Lang::Id);
        assert_eq!(resolve(LangPref::Auto, Some(" EN "), id), Lang::En);
        // Registry kosong atau tidak sah: ikut Windows.
        assert_eq!(resolve(LangPref::Auto, None, id), Lang::Id);
        assert_eq!(resolve(LangPref::Auto, None, en), Lang::En);
        assert_eq!(resolve(LangPref::Auto, Some("fr"), id), Lang::Id);
        assert_eq!(resolve(LangPref::Auto, Some(""), en), Lang::En);
    }

    #[test]
    fn fill_mengisi_berurutan() {
        assert_eq!(fill("a {} b {}", &["1", "2"]), "a 1 b 2");
        assert_eq!(fill("tanpa", &["x"]), "tanpa");
        assert_eq!(fill("{} {}", &["1"]), "1 ");
    }
}
