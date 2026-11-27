//! Pause: Zov tidak mendengar dan tidak mengirim. Status = `until` (detik Unix): 0 = aktif,
//! `u64::MAX` = sampai dilanjutkan, lainnya = pause sampai waktu itu. Disimpan di
//! `HKCU\Software\Zov\Jeda` (REG_QWORD) supaya tetap berlaku setelah restart.
//!

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::w;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, SYSTEMTIME};
use windows_sys::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_QWORD,
    RRF_RT_REG_QWORD,
};

/// Sampai dilanjutkan.
pub const FOREVER: u64 = u64::MAX;

/// Sedang pause; dihitung thread UI tiap tik, dibaca thread jaringan dan bicara.
static PAUSED: AtomicBool = AtomicBool::new(false);
/// `until` yang berlaku di proses ini.
static UNTIL: AtomicU64 = AtomicU64::new(0);
/// Jadwal dari config; diset sekali saat `run` (Simpan di Settings = proses baru).
static SCHEDULE: std::sync::OnceLock<Schedule> = std::sync::OnceLock::new();

/// Aturan pause (murni).
pub fn active(until: u64, now: u64) -> bool {
    until != 0 && now < until
}

pub fn paused() -> bool {
    PAUSED.load(Ordering::Relaxed)
}

/// Pause manual (dari menu) sedang berlaku.
pub fn manual() -> bool {
    active(until(), now())
}

/// Jadwal kalau sekarang di luar jam aktifnya.
pub fn off_schedule() -> Option<Schedule> {
    let s = *SCHEDULE.get()?;
    let (day, m) = local_day_minute();
    (!s.active(day, m)).then_some(s)
}

pub fn until() -> u64 {
    UNTIL.load(Ordering::Relaxed)
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Baca registry dan pasang jadwal sekali saat start.
pub fn load(schedule: Option<Schedule>) {
    if let Some(s) = schedule {
        let _ = SCHEDULE.set(s);
    }
    UNTIL.store(read(), Ordering::Relaxed);
    update();
}

/// Hitung ulang status pause; pause sementara yang lewat dihapus. `true` kalau berubah.
pub fn update() -> bool {
    let now = now();
    if until() != 0 && !active(until(), now) {
        set(0);
        println!("pause selesai");
    }
    let p = active(until(), now) || off_schedule().is_some();
    PAUSED.swap(p, Ordering::Relaxed) != p
}

/// Ganti status (0 = lanjutkan) dan simpan. Gagal simpan = tetap berlaku di proses ini.
pub fn set(until: u64) {
    UNTIL.store(until, Ordering::Relaxed);
    PAUSED.store(
        active(until, now()) || off_schedule().is_some(),
        Ordering::Relaxed,
    );
    if let Err(e) = write(until) {
        eprintln!("status pause gagal disimpan ke registry (kode {e})");
    }
}

fn read() -> u64 {
    let mut v: u64 = 0;
    let mut len = std::mem::size_of::<u64>() as u32;
    // SAFETY: nama statis berakhiran nol; `v` hidup selama panggilan dan `len` = ukurannya;
    // tipe dibatasi REG_QWORD, jadi Windows tidak menulis lebih dari 8 byte.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Zov"),
            w!("Jeda"),
            RRF_RT_REG_QWORD,
            std::ptr::null_mut(),
            (&mut v as *mut u64).cast(),
            &mut len,
        )
    };
    if r == ERROR_SUCCESS {
        v
    } else {
        0
    }
}

fn write(until: u64) -> Result<(), u32> {
    // SAFETY: nama statis berakhiran nol; data 8 byte hidup selama panggilan. Subkey dibuat
    // kalau belum ada.
    let r = unsafe {
        if until == 0 {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, w!("Software\\Zov"), w!("Jeda"))
        } else {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Zov"),
                w!("Jeda"),
                REG_QWORD,
                (&until as *const u64).cast(),
                8,
            )
        }
    };
    // Menghapus nilai yang memang tidak ada bukan galat.
    if r == ERROR_SUCCESS || (until == 0 && r == ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(r)
    }
}

fn local_time() -> SYSTEMTIME {
    let mut st = SYSTEMTIME::default();
    // SAFETY: `st` milik kita dan ditulis penuh; GetLocalTime tidak bisa gagal.
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st) };
    st
}

/// Detik sejak tengah malam waktu lokal sekarang.
pub fn local_secs() -> u64 {
    let st = local_time();
    u64::from(st.wHour) * 3600 + u64::from(st.wMinute) * 60 + u64::from(st.wSecond)
}

/// (hari, menit sejak tengah malam) waktu lokal; hari 0 = Minggu.
fn local_day_minute() -> (u8, u16) {
    let st = local_time();
    ((st.wDayOfWeek % 7) as u8, st.wHour * 60 + st.wMinute)
}

/// Jam lokal "HH:MM" untuk `until`, dari jam lokal sekarang (`local` detik sejak tengah malam).
// Batas: geser dari jam sekarang, abaikan pergantian DST di tengah pause (Indonesia tanpa DST).
pub fn clock(local: u64, now: u64, until: u64) -> String {
    let s = (local + until.saturating_sub(now)) % 86_400;
    format!("{:02}:{:02}", s / 3600, s % 3600 / 60)
}

/// Nama hari di config, indeks = `SYSTEMTIME::wDayOfWeek` (0 = Minggu).
pub const DAYS: [&str; 7] = ["min", "sen", "sel", "rab", "kam", "jum", "sab"];
/// Semua hari dipilih.
pub const EVERY_DAY: u8 = 0x7F;

/// Jadwal jam aktif: menit sejak tengah malam, bit hari (bit 0 = Minggu).
/// `start != end` dijamin `parse_range`; `end < start` = lewat tengah malam.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Schedule {
    pub start: u16,
    pub end: u16,
    pub days: u8,
}

impl Schedule {
    /// Aktif pada hari `weekday` (0 = Minggu) menit `m` (aturan murni).
    pub fn active(&self, weekday: u8, m: u16) -> bool {
        let on = |d: u8| self.days & (1 << (d % 7)) != 0;
        if self.start < self.end {
            on(weekday) && (self.start..self.end).contains(&m)
        } else {
            (on(weekday) && m >= self.start) || (on(weekday + 6) && m < self.end)
        }
    }

    /// "HH:MM-HH:MM", bentuk yang ditulis ke config.
    pub fn range(&self) -> String {
        let f = |m: u16| format!("{:02}:{:02}", m / 60, m % 60);
        format!("{}-{}", f(self.start), f(self.end))
    }
}

/// "HH:MM" -> menit; jam 0-23, menit 0-59, tepat dua digit masing-masing.
pub fn parse_time(s: &str) -> Option<u16> {
    let (h, m) = s.trim().split_once(':')?;
    let digits = |x: &str| x.len() == 2 && x.bytes().all(|b| b.is_ascii_digit());
    if !digits(h) || !digits(m) {
        return None;
    }
    let (h, m) = (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// "HH:MM-HH:MM" -> (mulai, selesai); mulai = selesai ditolak.
pub fn parse_range(s: &str) -> Option<(u16, u16)> {
    let (a, b) = s.split_once('-')?;
    let (a, b) = (parse_time(a)?, parse_time(b)?);
    (a != b).then_some((a, b))
}

/// "sen,sel" -> bit hari; kosong, nama asing, atau ganda ditolak.
pub fn parse_days(s: &str) -> Option<u8> {
    let mut bits = 0u8;
    for d in s.split(',') {
        let i = DAYS.iter().position(|n| n.eq_ignore_ascii_case(d.trim()))?;
        if bits & (1 << i) != 0 {
            return None;
        }
        bits |= 1 << i;
    }
    Some(bits)
}

/// Bit hari -> "sen,sel,...,min" (Senin dulu, seperti kalender Indonesia).
pub fn days_text(bits: u8) -> String {
    [1, 2, 3, 4, 5, 6, 0]
        .iter()
        .filter(|&&i| bits & (1 << i) != 0)
        .map(|&i| DAYS[i])
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    const KERJA: u8 = 0b0111110; // Senin-Jumat

    #[test]
    fn jadwal_biasa() {
        let s = Schedule {
            start: 8 * 60,
            end: 23 * 60,
            days: KERJA,
        };
        assert!(s.active(1, 8 * 60));
        assert!(!s.active(1, 8 * 60 - 1));
        assert!(s.active(5, 23 * 60 - 1));
        assert!(!s.active(5, 23 * 60));
        // Sabtu dan Minggu tidak dipilih.
        assert!(!s.active(6, 12 * 60));
        assert!(!s.active(0, 12 * 60));
    }

    #[test]
    fn jadwal_lewat_tengah_malam() {
        // Jumat dan Sabtu 22:00-02:00.
        let s = Schedule {
            start: 22 * 60,
            end: 2 * 60,
            days: 0b1100000,
        };
        assert!(s.active(5, 22 * 60));
        assert!(!s.active(5, 22 * 60 - 1));
        // Sabtu 01:59 = sambungan Jumat; Minggu 01:00 = sambungan Sabtu.
        assert!(s.active(6, 119));
        assert!(!s.active(6, 120));
        assert!(s.active(0, 60));
        // Jumat 01:00 = sambungan Kamis (tidak dipilih); Senin 01:00 = sambungan Minggu.
        assert!(!s.active(5, 60));
        assert!(!s.active(1, 60));
        assert!(!s.active(0, 23 * 60));
    }

    #[test]
    fn baca_jam_dan_rentang() {
        assert_eq!(parse_time("08:05"), Some(485));
        assert_eq!(parse_time("23:59"), Some(1439));
        for bad in [
            "24:00", "12:60", "8:00", "08:5", "0800", "aa:bb", "-1:00", "+8:00", "",
        ] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
        assert_eq!(parse_range("22:00-02:00"), Some((1320, 120)));
        assert_eq!(parse_range(" 08:00 - 23:00 "), Some((480, 1380)));
        assert_eq!(parse_range("08:00-08:00"), None);
        assert_eq!(parse_range("08:00"), None);
        let s = Schedule {
            start: 485,
            end: 120,
            days: EVERY_DAY,
        };
        assert_eq!(s.range(), "08:05-02:00");
    }

    #[test]
    fn baca_hari() {
        assert_eq!(parse_days("sen,SEL, rab ,kam,jum"), Some(KERJA));
        assert_eq!(parse_days("min,sen,sel,rab,kam,jum,sab"), Some(EVERY_DAY));
        for bad in ["", "sen,", "senin", "sen,sen", "mon"] {
            assert_eq!(parse_days(bad), None, "{bad}");
        }
        assert_eq!(days_text(0b1000011), "sen,sab,min");
    }

    #[test]
    fn aturan_pause() {
        assert!(!active(0, 100));
        assert!(active(FOREVER, u64::MAX - 1));
        assert!(active(200, 100));
        assert!(!active(100, 100));
        assert!(!active(50, 100));
    }

    #[test]
    fn jam_lokal_selesai() {
        // 10:00 + 90 menit.
        assert_eq!(clock(36_000, 1_000, 1_000 + 5_400), "11:30");
        // Lewat tengah malam: 23:50 + 15 menit.
        assert_eq!(clock(85_800, 0, 900), "00:05");
        // Sudah lewat = jam sekarang.
        assert_eq!(clock(3_660, 500, 100), "01:01");
    }
}
