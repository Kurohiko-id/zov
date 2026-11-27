//! Config `%APPDATA%\Zov\zov.conf`: parser murni dan pembaca berkas tipis.
//! Pesan galat tidak pernah memuat isi baris atau nilai `kata_sandi`, dan
//! `Debug` hanya menampilkan `Key(..)`.

use std::error::Error;
use std::fmt;
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use crate::hotkey::parse_key;
use crate::i18n::{self, fill, t, Key as Msg, Lang};
use crate::net::is_local;
use crate::packet::Key;
use crate::pause::{self, Schedule};

pub const MAX_BYTES: usize = 16 * 1024;
pub const DEFAULT_PORT: u16 = 47800;
const MAX_NAME: usize = 32;
const MAX_DEVICE_ID: usize = 256;

/// Nama cadangan untuk `hotkey.semua`; tidak boleh jadi nama PC.
const ALL: &str = "semua";
const MIN_CHARS: usize = 8;
const DEFAULT_VOLUME_NORMAL: u8 = 100;
const DEFAULT_VOLUME_LOW: u8 = 30;
const DEFAULT_OBS_PORT: u16 = 4455;
/// Kata sandi contoh di panduan; ditolak supaya tidak dipakai apa adanya.
const EXAMPLE_PASS: &str = "ganti-dengan-kalimat-panjang";

#[derive(Debug)]
pub struct Config {
    pub name: String,
    pub key: Key,
    pub port: u16,
    /// Hotkey untuk bicara ke semua PC.
    pub hotkey_all: Option<u32>,
    /// (nama PC, kode VK).
    pub hotkeys: Vec<(String, u32)>,
    /// Alamat cadangan per PC.
    pub ips: Vec<(String, SocketAddr)>,
    /// Volume penerima dalam persen (0..=100): normal dan kecil.
    pub volume_normal: u8,
    pub volume_low: u8,
    /// OBS WebSocket di PC sendiri: port dan kata sandi (opsional).
    pub obs_port: u16,
    pub obs_password: Option<Secret>,
    /// Id device Wave Link yang dianggap headset (satu `headset = <id>` per baris).
    pub headset: Vec<String>,
    /// Nama device output Windows untuk suara masuk. `None` = device default, tanpa cek rute.
    pub output: Option<String>,
    /// Nama device mic Windows. `None` = mic default.
    pub mic: Option<String>,
    /// Balon tray saat intercom dibisukan guard (`guard.notif`, bawaan ya). Hanya notif.
    pub guard_notif: bool,
    /// Widget taskbar: semua monitor, satu monitor, atau sembunyi (`widget`, bawaan semua).
    pub widget: Widget,
    /// Pilihan bahasa (`bahasa`, bawaan otomatis).
    pub lang: LangPref,
    /// Jam aktif (`jadwal`, `jadwal.hari`). `None` = tanpa jadwal.
    pub schedule: Option<Schedule>,
    /// Hotkey diambil Zov (`tombol.ambil`, bawaan ya); tidak = diteruskan ke aplikasi lain.
    pub grab_keys: bool,
}

/// Nilai kunci `bahasa`. `Auto` = ikut registry installer lalu bahasa Windows (lihat `i18n`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LangPref {
    #[default]
    Auto,
    Id,
    En,
}

impl LangPref {
    /// Bentuk yang ditulis di config.
    pub fn as_str(self) -> &'static str {
        match self {
            LangPref::Auto => "otomatis",
            LangPref::Id => "id",
            LangPref::En => "en",
        }
    }
}

/// `otomatis`, `id`, atau `en`; tanpa beda huruf besar/kecil.
fn parse_lang(v: &str) -> Option<LangPref> {
    match v.to_ascii_lowercase().as_str() {
        "otomatis" => Some(LangPref::Auto),
        "id" => Some(LangPref::Id),
        "en" => Some(LangPref::En),
        _ => None,
    }
}

/// Pemindai ringan: nilai `bahasa` pertama di `text`; salah atau tidak ada = `Auto`. Tidak
/// memvalidasi apa pun, supaya galat config lain tetap tampil dengan bahasa pilihan user.
pub fn lang_pref(text: &str) -> LangPref {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == "bahasa")
        .and_then(|(_, v)| parse_lang(v.trim()))
        .unwrap_or_default()
}

/// `lang_pref` dari `%APPDATA%\Zov\zov.conf`; berkas tidak ada atau tidak terbaca = `Auto`.
/// Sengaja tanpa `path`/`read_text`: galat keduanya memakai `i18n::lang`, yang memanggil ini.
pub fn lang_pref_from_file() -> LangPref {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return LangPref::Auto;
    };
    let path: PathBuf = [appdata.as_os_str(), "Zov".as_ref(), "zov.conf".as_ref()]
        .iter()
        .collect();
    let Ok(file) = std::fs::File::open(path) else {
        return LangPref::Auto;
    };
    let mut bytes = Vec::new();
    if file.take(MAX_BYTES as u64).read_to_end(&mut bytes).is_err() {
        return LangPref::Auto;
    }
    String::from_utf8(bytes).map_or(LangPref::Auto, |t| lang_pref(&t))
}

/// Di mana widget taskbar tampil. `Monitor` memuat nama huruf besar, mis. `DISPLAY2`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Widget {
    All,
    Hidden,
    Monitor(String),
}

impl fmt::Display for Widget {
    /// Bentuk yang ditulis di config dan log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Widget::All => f.write_str("semua"),
            Widget::Hidden => f.write_str("sembunyi"),
            Widget::Monitor(n) => f.write_str(n),
        }
    }
}

/// `semua`, `sembunyi`, atau `DISPLAY<n>` (n 1..=3 digit); tanpa beda huruf besar/kecil.
fn parse_widget(v: &str) -> Option<Widget> {
    let low = v.to_ascii_lowercase();
    match low.as_str() {
        "semua" => Some(Widget::All),
        "sembunyi" => Some(Widget::Hidden),
        _ => {
            let n = low.strip_prefix("display")?;
            ((1..=3).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
                .then(|| Widget::Monitor(format!("DISPLAY{n}")))
        }
    }
}

/// Rahasia yang tidak pernah tampil di `Debug`.
pub struct Secret(String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

/// `line` 0 = galat bukan milik satu baris. Pesan = kunci tetap (`Key`), tidak pernah menyalin
/// isi baris; teksnya diambil lewat `i18n::t`.
#[derive(Debug, PartialEq, Eq)]
pub struct ConfigError {
    pub line: usize,
    pub msg: Msg,
}

impl ConfigError {
    /// Teks galat dalam bahasa `l`.
    pub fn text(&self, l: Lang) -> String {
        let (bad, msg) = (t(l, Msg::CfgBad), t(l, self.msg));
        if self.line == 0 {
            format!("{bad}: {msg}")
        } else {
            format!("{bad}, {} {}: {msg}", t(l, Msg::CfgLine), self.line)
        }
    }
}

impl fmt::Display for ConfigError {
    /// Bahasa pilihan user (`i18n::lang`); untuk bahasa lain pakai `text`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text(i18n::lang()))
    }
}

impl Error for ConfigError {}

/// Persen bulat 0..=100.
fn parse_percent(v: &str) -> Option<u8> {
    v.parse::<u8>().ok().filter(|p| *p <= 100)
}

fn err(line: usize, msg: Msg) -> ConfigError {
    ConfigError { line, msg }
}

/// Nama PC: 1..=32 byte, tanpa spasi di tepi, tanpa karakter kontrol atau karakter format
/// tak terlihat (pembalik arah teks, lebar nol, BOM), bukan `semua`. Nama datang juga dari
/// jaringan: karakter tak terlihat bisa dipakai memalsukan tampilan nama PC lain.
/// Batas: nama dibandingkan tanpa beda huruf besar/kecil ASCII saja.
pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_NAME
        && s.trim() == s
        && !s.chars().any(|c| c.is_control() || invisible(c))
        && !s.eq_ignore_ascii_case(ALL)
}

/// Karakter format Unicode yang tidak terlihat atau membalik arah teks.
fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

/// `ip` atau `ip:port`, IPv4 saja (soket Zov IPv4). Port tanpa tulisan = `None`.
fn parse_addr(v: &str) -> Result<(IpAddr, Option<u16>), Msg> {
    let (ip, port) = match v.parse::<SocketAddr>() {
        Ok(sa) => (sa.ip(), Some(sa.port())),
        Err(_) => (v.parse::<IpAddr>().map_err(|_| Msg::CfgIpBad)?, None),
    };
    if ip.is_ipv6() {
        return Err(Msg::CfgIpV4);
    }
    Ok((ip, port))
}

/// Mengurai isi berkas. `default_name` (mis. COMPUTERNAME) dipakai kalau `nama` tidak ada.
pub fn parse(text: &str, default_name: &str) -> Result<Config, ConfigError> {
    if text.len() > MAX_BYTES {
        return Err(err(0, Msg::CfgTooBig));
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut name: Option<String> = None;
    let mut secret: Option<(usize, &str)> = None;
    let mut port: Option<u16> = None;
    let mut hotkey_all: Option<u32> = None;
    let mut hotkeys: Vec<(String, u32)> = Vec::new();
    let mut ips: Vec<(String, IpAddr, Option<u16>)> = Vec::new();
    let mut used_vk: Vec<u32> = Vec::new();
    let mut vol_normal: Option<u8> = None;
    let mut vol_low: Option<u8> = None;
    let mut obs_port: Option<u16> = None;
    let mut obs_pass: Option<&str> = None;
    let mut headset: Vec<String> = Vec::new();
    let mut output: Option<String> = None;
    let mut mic: Option<String> = None;
    let mut guard_notif: Option<bool> = None;
    let mut grab_keys: Option<bool> = None;
    let mut widget: Option<Widget> = None;
    let mut lang: Option<LangPref> = None;
    let mut sched: Option<(u16, u16)> = None;
    let mut sched_days: Option<(usize, u8)> = None;

    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(err(n, Msg::CfgLineForm));
        };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "nama" => {
                if name.is_some() {
                    return Err(err(n, Msg::CfgDup));
                }
                if !valid_name(v) {
                    return Err(err(n, Msg::CfgBadName));
                }
                name = Some(v.to_string());
            }
            "kata_sandi" => {
                if secret.is_some() {
                    return Err(err(n, Msg::CfgDup));
                }
                secret = Some((n, v));
            }
            "port" | "obs.port" => {
                let slot = if k == "port" {
                    &mut port
                } else {
                    &mut obs_port
                };
                if slot.is_some() {
                    return Err(err(n, Msg::CfgDup));
                }
                *slot = match v.parse::<u16>() {
                    Ok(p) if p >= 1024 => Some(p),
                    _ => return Err(err(n, Msg::CfgBadPort)),
                };
            }
            "obs.kata_sandi" => {
                if obs_pass.is_some() {
                    return Err(err(n, Msg::CfgDup));
                }
                obs_pass = Some(v);
            }
            "headset" => {
                if v.is_empty() || v.len() > MAX_DEVICE_ID || v.chars().any(char::is_control) {
                    return Err(err(n, Msg::CfgBadHeadset));
                }
                if headset.iter().any(|h| h == v) {
                    return Err(err(n, Msg::CfgDup));
                }
                headset.push(v.to_string());
            }
            "output" => {
                if output.is_some() {
                    return Err(err(n, Msg::CfgDup));
                }
                if v.is_empty() || v.len() > MAX_DEVICE_ID || v.chars().any(char::is_control) {
                    return Err(err(n, Msg::CfgBadOutput));
                }
                output = Some(v.to_string());
            }
            "mic" => {
                if mic.is_some() {
                    return Err(err(n, Msg::CfgDup));
                }
                if v.is_empty() || v.len() > MAX_DEVICE_ID || v.chars().any(char::is_control) {
                    return Err(err(n, Msg::CfgBadMic));
                }
                mic = Some(v.to_string());
            }
            "guard.notif" => {
                if guard_notif.is_some() {
                    return Err(err(n, Msg::CfgDup));
                }
                guard_notif = Some(match v.to_ascii_lowercase().as_str() {
                    "ya" => true,
                    "tidak" => false,
                    _ => return Err(err(n, Msg::CfgBadNotif)),
                });
            }
            "tombol.ambil" => {
                if grab_keys.is_some() {
                    return Err(err(n, Msg::CfgDup));
                }
                grab_keys = Some(match v.to_ascii_lowercase().as_str() {
                    "ya" => true,
                    "tidak" => false,
                    _ => return Err(err(n, Msg::CfgBadGrab)),
                });
            }
            "widget" => {
                if widget.is_some() {
                    return Err(err(n, Msg::CfgDup));
                }
                widget = Some(parse_widget(v).ok_or(err(n, Msg::CfgBadWidget))?);
            }
            "jadwal" => {
                if sched.is_some() {
                    return Err(err(n, Msg::CfgDup));
                }
                sched = Some(pause::parse_range(v).ok_or(err(n, Msg::CfgBadSchedule))?);
            }
            "jadwal.hari" => {
                if sched_days.is_some() {
                    return Err(err(n, Msg::CfgDup));
                }
                sched_days = Some((n, pause::parse_days(v).ok_or(err(n, Msg::CfgBadDays))?));
            }
            "bahasa" => {
                if lang.is_some() {
                    return Err(err(n, Msg::CfgDup));
                }
                lang = Some(parse_lang(v).ok_or(err(n, Msg::CfgBadLang))?);
            }
            "volume.normal" | "volume.kecil" => {
                let slot = if k == "volume.normal" {
                    &mut vol_normal
                } else {
                    &mut vol_low
                };
                if slot.is_some() {
                    return Err(err(n, Msg::CfgDup));
                }
                *slot = Some(parse_percent(v).ok_or(err(n, Msg::CfgBadVolume))?);
            }
            _ => {
                let (is_hotkey, pc) = if let Some(pc) = k.strip_prefix("hotkey.") {
                    (true, pc)
                } else if let Some(pc) = k.strip_prefix("ip.") {
                    (false, pc)
                } else {
                    return Err(err(n, Msg::CfgUnknown));
                };
                let all = is_hotkey && pc == ALL;
                if !all && !valid_name(pc) {
                    return Err(err(n, Msg::CfgBadName));
                }
                if is_hotkey {
                    if (all && hotkey_all.is_some())
                        || hotkeys.iter().any(|(p, _)| p.eq_ignore_ascii_case(pc))
                    {
                        return Err(err(n, Msg::CfgDup));
                    }
                    let Some(vk) = parse_key(v) else {
                        return Err(err(n, Msg::CfgBadKey));
                    };
                    if used_vk.contains(&vk) {
                        return Err(err(n, Msg::CfgDupKey));
                    }
                    used_vk.push(vk);
                    if all {
                        hotkey_all = Some(vk);
                    } else {
                        hotkeys.push((pc.to_string(), vk));
                    }
                } else {
                    if ips.iter().any(|(p, ..)| p.eq_ignore_ascii_case(pc)) {
                        return Err(err(n, Msg::CfgDup));
                    }
                    match parse_addr(v) {
                        Ok((ip, _)) if !is_local(ip) => {
                            return Err(err(n, Msg::CfgIpLan));
                        }
                        Ok((_, Some(p))) if p < 1024 => {
                            return Err(err(n, Msg::CfgBadPort));
                        }
                        Ok((ip, p)) => ips.push((pc.to_string(), ip, p)),
                        Err(m) => return Err(err(n, m)),
                    }
                }
            }
        }
    }

    let name = match name {
        Some(n) => n,
        None if valid_name(default_name) => default_name.to_string(),
        None => return Err(err(0, Msg::CfgNameEmpty)),
    };
    let Some((n, pass)) = secret else {
        return Err(err(0, Msg::CfgPassMissing));
    };
    if pass.chars().count() < MIN_CHARS {
        return Err(err(n, Msg::CfgPassShort));
    }
    if pass == EXAMPLE_PASS {
        return Err(err(n, Msg::CfgPassExample));
    }
    let volume_normal = vol_normal.unwrap_or(DEFAULT_VOLUME_NORMAL);
    let volume_low = vol_low.unwrap_or(DEFAULT_VOLUME_LOW.min(volume_normal));
    if volume_low > volume_normal {
        return Err(err(0, Msg::CfgVolLow));
    }
    // Argon2id mahal, jadi baru dihitung setelah semua baris lolos.
    let key = Key::from_passphrase(pass).map_err(|_| err(n, Msg::CfgKeyFail))?;
    if let (None, Some((n, _))) = (sched, sched_days) {
        return Err(err(n, Msg::CfgDaysNoSchedule));
    }
    let schedule = sched.map(|(start, end)| Schedule {
        start,
        end,
        days: sched_days.map_or(pause::EVERY_DAY, |d| d.1),
    });
    let port = port.unwrap_or(DEFAULT_PORT);
    let ips = ips
        .into_iter()
        .map(|(pc, ip, p)| (pc, SocketAddr::new(ip, p.unwrap_or(port))))
        .collect();
    Ok(Config {
        name,
        key,
        port,
        hotkey_all,
        hotkeys,
        ips,
        volume_normal,
        volume_low,
        obs_port: obs_port.unwrap_or(DEFAULT_OBS_PORT),
        obs_password: obs_pass
            .filter(|p| !p.is_empty())
            .map(|p| Secret(p.to_string())),
        headset,
        output,
        mic,
        guard_notif: guard_notif.unwrap_or(true),
        widget: widget.unwrap_or(Widget::All),
        lang: lang.unwrap_or_default(),
        schedule,
        grab_keys: grab_keys.unwrap_or(true),
    })
}

/// Kunci sama setelah trim; nama PC pada `hotkey.`/`ip.` tanpa beda huruf besar/kecil ASCII.
fn same_key(a: &str, b: &str) -> bool {
    for p in ["hotkey.", "ip."] {
        if let (Some(x), Some(y)) = (a.strip_prefix(p), b.strip_prefix(p)) {
            return x.eq_ignore_ascii_case(y);
        }
    }
    a == b
}

/// Penulis config: ganti baris pertama berkunci `key` (hapus kalau `None`), atau tambahkan di
/// akhir kalau belum ada. Komentar, baris lain, urutan, BOM, dan akhir baris (LF/CRLF) tetap.
/// Pemanggil menolak nilai berisi baris baru/karakter kontrol sebelum sampai sini; `parse` atas
/// hasil akhir menjadi penjaga terakhir.
pub fn set(text: &str, key: &str, value: Option<&str>) -> String {
    let (bom, body) = match text.strip_prefix('\u{feff}') {
        Some(b) => ("\u{feff}", b),
        None => ("", text),
    };
    let eol = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(text.len() + key.len() + 16);
    out.push_str(bom);
    let mut done = false;
    for raw in body.split_inclusive('\n') {
        let hit = !done && {
            let line = raw.trim();
            !line.starts_with('#')
                && line
                    .split_once('=')
                    .is_some_and(|(k, _)| same_key(k.trim(), key))
        };
        if !hit {
            out.push_str(raw);
            continue;
        }
        done = true;
        if let Some(v) = value {
            out.push_str(&format!("{key} = {v}"));
            out.push_str(&raw[raw.trim_end_matches(['\r', '\n']).len()..]);
        }
    }
    if let (false, Some(v)) = (done, value) {
        if out.len() > bom.len() && !out.ends_with('\n') {
            out.push_str(eol);
        }
        out.push_str(&format!("{key} = {v}{eol}"));
    }
    out
}

/// Lokasi `%APPDATA%\Zov\zov.conf`.
pub fn path() -> Result<PathBuf, Box<dyn Error>> {
    let appdata = std::env::var_os("APPDATA").ok_or(t(i18n::lang(), Msg::NoAppdata))?;
    Ok([appdata.as_os_str(), "Zov".as_ref(), "zov.conf".as_ref()]
        .iter()
        .collect())
}

/// Isi berkas config; `None` = belum ada. Baca dibatasi sampai 1 byte lewat batas, jadi berkas
/// raksasa tidak pernah dimuat penuh.
pub fn read_text(path: &Path) -> Result<Option<String>, Box<dyn Error>> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            let (shown, e) = (path.display().to_string(), e.to_string());
            return Err(fill(t(i18n::lang(), Msg::CfgOpenFail), &[&shown, &e]).into());
        }
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(err(0, Msg::CfgTooBig).into());
    }
    let text = String::from_utf8(bytes).map_err(|_| t(i18n::lang(), Msg::CfgNotUtf8))?;
    Ok(Some(text))
}

/// Tulis atomik: berkas sementara di folder yang sama, lalu rename (Windows: mengganti yang lama).
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("path config tanpa folder"))?;
    crate::safefs::ensure_dir(dir)?;
    // Bisa dipanggil proses admin (Settings atau inti mode admin): folder dikunci selama menulis
    // dan link ditolak, berkas sementara dibuat baru tanpa mengikuti link (safefs).
    let _locks = crate::safefs::guard(dir)?;
    let tmp = path.with_extension("conf.tmp");
    let mut f = crate::safefs::create_fresh(&tmp)?;
    let r = f
        .write_all(text.as_bytes())
        .and_then(|()| f.sync_all())
        .and_then(|()| {
            drop(f);
            std::fs::rename(&tmp, path)
        });
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// Membaca dan mengurai `%APPDATA%\Zov\zov.conf`.
pub fn load() -> Result<Config, Box<dyn Error>> {
    let path = path()?;
    let Some(text) = read_text(&path)? else {
        let shown = path.display().to_string();
        return Err(fill(t(i18n::lang(), Msg::CfgNotFound), &[&shown]).into());
    };
    let default_name = std::env::var("COMPUTERNAME").unwrap_or_default();
    Ok(parse(&text, &default_name)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PW: &str = "kata_sandi = tes-panjang-sekali\n";

    fn bad(text: &str) -> ConfigError {
        parse(text, "PC").unwrap_err()
    }

    fn at(line: usize, msg: Msg) -> ConfigError {
        ConfigError { line, msg }
    }

    #[test]
    fn bawaan_dan_isi_lengkap() {
        let c = parse(PW, "PC-A").unwrap();
        assert_eq!((c.name.as_str(), c.port), ("PC-A", 47800));
        assert!(c.hotkey_all.is_none() && c.hotkeys.is_empty() && c.ips.is_empty());
        assert_eq!((c.volume_normal, c.volume_low), (100, 30));

        let full = format!(
            "# komentar\n\n  nama =  Studio  \n{PW}port=50000\nhotkey.semua = F9\n\
             hotkey.Kasir = f1\nip.Kasir = 192.168.1.20\n\
             volume.normal = 80\nvolume.kecil = 0\n"
        );
        let c = parse(&full, "PC-A").unwrap();
        assert_eq!((c.name.as_str(), c.port), ("Studio", 50000));
        assert_eq!(c.hotkey_all, Some(0x78));
        assert_eq!(c.hotkeys, vec![("Kasir".to_string(), 0x70)]);
        assert_eq!((c.volume_normal, c.volume_low), (80, 0));
        let sa: SocketAddr = "192.168.1.20:50000".parse().unwrap();
        assert_eq!(c.ips, vec![("Kasir".to_string(), sa)]);
        assert!(!format!("{c:?}").contains("tes-panjang"));
    }

    #[test]
    fn ip_dengan_dan_tanpa_port() {
        let text = format!(
            "{PW}port = 50000
ip.A = 127.0.0.1:47801
ip.B = 10.0.0.2
"
        );
        let c = parse(&text, "PC").unwrap();
        let want: Vec<(String, SocketAddr)> = [("A", "127.0.0.1:47801"), ("B", "10.0.0.2:50000")]
            .iter()
            .map(|(n, a)| (n.to_string(), a.parse().unwrap()))
            .collect();
        assert_eq!(c.ips, want);
        // Port boleh ditulis sesudah baris ip.
        let c = parse(
            &format!(
                "ip.A = 10.0.0.2
port = 50001
{PW}"
            ),
            "PC",
        )
        .unwrap();
        assert_eq!(c.ips[0].1.port(), 50001);
        assert_eq!(bad("ip.A = 8.8.8.8:1"), at(1, Msg::CfgIpLan));
        assert_eq!(bad("ip.A = 8.8.8.8:5000"), at(1, Msg::CfgIpLan));
        assert_eq!(bad("ip.A = 127.0.0.1:80"), at(1, Msg::CfgBadPort));
        assert_eq!(bad("ip.A = 127.0.0.1:x"), at(1, Msg::CfgIpBad));
    }

    #[test]
    fn crlf_dan_bom() {
        let text = format!("\u{feff}# notepad\r\n{}", PW.replace('\n', "\r\n"));
        assert!(parse(&text, "PC").is_ok());
    }

    #[test]
    fn tolak_dengan_nomor_baris() {
        let cases: [(&str, ConfigError); 29] = [
            ("\n\nwarna = biru", at(3, Msg::CfgUnknown)),
            ("hotkey = F1", at(1, Msg::CfgUnknown)),
            ("nama = A\nnama = B", at(2, Msg::CfgDup)),
            ("port = 2000\nport = 3000", at(2, Msg::CfgDup)),
            ("hotkey.A = F1\nhotkey.A = F2", at(2, Msg::CfgDup)),
            ("hotkey.semua = F1\nhotkey.semua = F2", at(2, Msg::CfgDup)),
            ("ip.A = 10.0.0.1\nip.A = 10.0.0.2", at(2, Msg::CfgDup)),
            ("nama", at(1, Msg::CfgLineForm)),
            ("port = 1023", at(1, Msg::CfgBadPort)),
            ("port = 65536", at(1, Msg::CfgBadPort)),
            ("hotkey.A = F25", at(1, Msg::CfgBadKey)),
            ("ip.A = 8.8.8.8", at(1, Msg::CfgIpLan)),
            ("ip.A = bukan-ip", at(1, Msg::CfgIpBad)),
            ("ip.A = [::1]:47801", at(1, Msg::CfgIpV4)),
            ("ip.A = fe80::1", at(1, Msg::CfgIpV4)),
            (
                "kata_sandi = abcdefgh\nkata_sandi = abcdefgh",
                at(2, Msg::CfgDup),
            ),
            ("hotkey.A = F1\nhotkey.a = F2", at(2, Msg::CfgDup)),
            ("ip.A = 10.0.0.1\nip.a = 10.0.0.2", at(2, Msg::CfgDup)),
            ("nama = Semua", at(1, Msg::CfgBadName)),
            ("ip.semua = 10.0.0.1", at(1, Msg::CfgBadName)),
            ("hotkey. A = F1", at(1, Msg::CfgBadName)),
            ("hotkey.A = F1\nhotkey.B = f1", at(2, Msg::CfgDupKey)),
            ("hotkey.semua = F2\nhotkey.A = F2", at(2, Msg::CfgDupKey)),
            ("volume.normal = 101", at(1, Msg::CfgBadVolume)),
            ("volume.kecil = -1", at(1, Msg::CfgBadVolume)),
            ("volume.kecil = abc", at(1, Msg::CfgBadVolume)),
            ("volume.normal =", at(1, Msg::CfgBadVolume)),
            ("volume.normal = 50\nvolume.normal = 60", at(2, Msg::CfgDup)),
            ("volume.kecil = 5\nvolume.kecil = 6", at(2, Msg::CfgDup)),
        ];
        for (text, want) in cases {
            assert_eq!(bad(text), want, "{text:?}");
        }
    }

    #[test]
    fn volume_kecil_lebih_besar_ditolak() {
        let msg = Msg::CfgVolLow;
        assert_eq!(
            bad(&format!(
                "{PW}volume.normal = 40
volume.kecil = 41"
            )),
            at(0, msg)
        );
        // Kecil tidak ditulis: bawaan ikut turun ke normal kalau normal < 30.
        let c = parse(&format!("{PW}volume.normal = 20"), "PC").unwrap();
        assert_eq!((c.volume_normal, c.volume_low), (20, 20));
        let c = parse(
            &format!(
                "{PW}volume.normal = 40
volume.kecil = 40"
            ),
            "PC",
        )
        .unwrap();
        assert_eq!((c.volume_normal, c.volume_low), (40, 40));
    }

    #[test]
    fn tolak_nama_tidak_sah() {
        let long = "x".repeat(33);
        for text in [
            "nama =".to_string(),
            format!("nama = {long}"),
            "nama = a\u{7}b".to_string(),
            "hotkey. = F1".to_string(),
            format!("hotkey.{long} = F1"),
            format!("ip.{long} = 10.0.0.1"),
            "ip.a\u{7}b = 10.0.0.1".to_string(),
        ] {
            assert_eq!(bad(&text).line, 1, "{text:?}");
        }
        assert!(parse(&format!("nama = {}\n{PW}", "x".repeat(32)), "PC").is_ok());
    }

    #[test]
    fn nama_bawaan_kosong_ditolak() {
        assert_eq!(parse(PW, "").unwrap_err().line, 0);
    }

    #[test]
    fn kata_sandi_wajib_dan_cukup_panjang() {
        assert_eq!(bad("nama = A"), at(0, Msg::CfgPassMissing));
        assert_eq!(bad("\nkata_sandi = 1234567"), at(2, Msg::CfgPassShort));
        assert_eq!(bad("kata_sandi ="), at(1, Msg::CfgPassShort));
        // 4 karakter tapi 8 byte: tetap ditolak.
        assert_eq!(bad("kata_sandi = éééé"), at(1, Msg::CfgPassShort));
        assert_eq!(
            bad(&format!("kata_sandi = {EXAMPLE_PASS}")),
            at(1, Msg::CfgPassExample)
        );
    }

    #[test]
    fn obs_bawaan_valid_dan_salah() {
        let c = parse(PW, "PC").unwrap();
        assert_eq!((c.obs_port, c.obs_password.is_none()), (4455, true));
        let c = parse(
            &format!(
                "{PW}obs.port = 5000
obs.kata_sandi = rahasia-obs"
            ),
            "PC",
        )
        .unwrap();
        assert_eq!(c.obs_port, 5000);
        assert_eq!(
            c.obs_password.as_ref().map(Secret::expose),
            Some("rahasia-obs")
        );
        // Kosong = tidak diisi.
        let c = parse(&format!("{PW}obs.kata_sandi ="), "PC").unwrap();
        assert!(c.obs_password.is_none());
        for (text, want) in [
            ("obs.port = 1023", at(1, Msg::CfgBadPort)),
            ("obs.port = 65536", at(1, Msg::CfgBadPort)),
            ("obs.port = x", at(1, Msg::CfgBadPort)),
            (
                "obs.port = 2000
obs.port = 3000",
                at(2, Msg::CfgDup),
            ),
            (
                "obs.kata_sandi = a
obs.kata_sandi = b",
                at(2, Msg::CfgDup),
            ),
        ] {
            assert_eq!(bad(text), want, "{text:?}");
        }
    }

    #[test]
    fn headset_satu_dua_dan_salah() {
        let id = "{0.0.0.00000000}.{0fea137b-e342-4118-979f-6fc875147960}";
        assert!(parse(PW, "PC").unwrap().headset.is_empty());
        let c = parse(&format!("{PW}headset =  {id}  "), "PC").unwrap();
        assert_eq!(c.headset, vec![id.to_string()]);
        let c = parse(&format!("{PW}headset = {id}\nheadset = lain"), "PC").unwrap();
        assert_eq!(c.headset, vec![id.to_string(), "lain".to_string()]);
        let msg = Msg::CfgBadHeadset;
        let long = "x".repeat(257);
        for text in [
            "headset =".to_string(),
            "headset = a\u{7}b".to_string(),
            format!("headset = {long}"),
        ] {
            assert_eq!(bad(&text), at(1, msg), "{text:?}");
        }
        assert!(parse(&format!("{PW}headset = {}", "x".repeat(256)), "PC").is_ok());
        assert_eq!(
            bad(&format!("headset = {id}\n{PW}headset = {id}")),
            at(3, Msg::CfgDup)
        );
    }

    #[test]
    fn output_valid_dan_salah() {
        let name = "Zov (Elgato Virtual Audio)";
        assert_eq!(parse(PW, "PC").unwrap().output, None);
        let c = parse(&format!("{PW}output =  {name}  "), "PC").unwrap();
        assert_eq!(c.output.as_deref(), Some(name));
        let msg = Msg::CfgBadOutput;
        let long = "x".repeat(257);
        for text in [
            "output =".to_string(),
            "output = a\u{7}b".to_string(),
            format!("output = {long}"),
        ] {
            assert_eq!(bad(&text), at(1, msg), "{text:?}");
        }
        assert!(parse(&format!("{PW}output = {}", "x".repeat(256)), "PC").is_ok());
        assert_eq!(
            bad(&format!("output = a\n{PW}output = b")),
            at(3, Msg::CfgDup)
        );
    }

    #[test]
    fn mic_valid_dan_salah() {
        let name = "Microphone (Elgato Wave:3)";
        assert_eq!(parse(PW, "PC").unwrap().mic, None);
        let c = parse(&format!("{PW}mic =  {name}  "), "PC").unwrap();
        assert_eq!(c.mic.as_deref(), Some(name));
        let msg = Msg::CfgBadMic;
        let long = "x".repeat(257);
        for text in [
            "mic =".to_string(),
            "mic = a\u{7}b".to_string(),
            format!("mic = {long}"),
        ] {
            assert_eq!(bad(&text), at(1, msg), "{text:?}");
        }
        assert!(parse(&format!("{PW}mic = {}", "x".repeat(256)), "PC").is_ok());
        assert_eq!(bad(&format!("mic = a\n{PW}mic = b")), at(3, Msg::CfgDup));
    }

    #[test]
    fn guard_notif_bawaan_ya_tidak_dan_salah() {
        assert!(parse(PW, "PC").unwrap().guard_notif);
        for (v, want) in [
            ("ya", true),
            ("tidak", false),
            ("Tidak", false),
            (" YA ", true),
        ] {
            let c = parse(&format!("{PW}guard.notif = {v}"), "PC").unwrap();
            assert_eq!(c.guard_notif, want, "{v:?}");
        }
        let msg = Msg::CfgBadNotif;
        for v in ["", "true", "1", "ya ya"] {
            assert_eq!(bad(&format!("guard.notif = {v}")), at(1, msg), "{v:?}");
        }
        assert_eq!(
            bad("guard.notif = ya\nguard.notif = tidak"),
            at(2, Msg::CfgDup)
        );
    }

    #[test]
    fn nama_tanpa_karakter_tak_terlihat() {
        assert!(valid_name("PC-Kasir"));
        assert!(valid_name("Ruang Tamu"));
        assert!(valid_name("Kamar Ádi"));
        for bad in [
            "Kasir\u{200B}",
            "\u{202E}risaK",
            "Ka\u{200D}sir",
            "Kasir\u{FEFF}",
            "Ka\u{00AD}sir",
            "Ka\u{2066}sir",
            "Ka\u{2028}sir",
            "\u{3164}",
            "Kasir\u{E0041}",
        ] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        // Emoji dengan pemilih variasi tetap boleh.
        assert!(valid_name("Kasir \u{2764}\u{FE0F}"));
    }

    #[test]
    fn jadwal_sah_bawaan_dan_salah() {
        assert_eq!(parse(PW, "PC").unwrap().schedule, None);
        let c = parse(&format!("{PW}jadwal = 22:00-02:00"), "PC").unwrap();
        assert_eq!(
            c.schedule,
            Some(Schedule {
                start: 1320,
                end: 120,
                days: pause::EVERY_DAY
            })
        );
        let c = parse(
            &format!(
                "{PW}jadwal.hari = sen,jum
jadwal = 08:00-23:00"
            ),
            "PC",
        )
        .unwrap();
        assert_eq!(
            c.schedule,
            Some(Schedule {
                start: 480,
                end: 1380,
                days: 0b0100010
            })
        );
        for v in [
            "",
            "24:00-08:00",
            "08:60-09:00",
            "08:00-08:00",
            "8:00-23:00",
            "08:00",
        ] {
            assert_eq!(
                bad(&format!("jadwal = {v}")),
                at(1, Msg::CfgBadSchedule),
                "{v:?}"
            );
        }
        for v in ["", "senin", "sen,sen", "sen,,sel"] {
            assert_eq!(
                bad(&format!(
                    "jadwal = 08:00-09:00
jadwal.hari = {v}"
                )),
                at(2, Msg::CfgBadDays),
                "{v:?}"
            );
        }
        assert_eq!(
            bad(&format!("{PW}jadwal.hari = sen")),
            at(2, Msg::CfgDaysNoSchedule)
        );
        assert_eq!(
            bad("jadwal = 08:00-09:00
jadwal = 10:00-11:00"),
            at(2, Msg::CfgDup)
        );
        assert_eq!(
            bad("jadwal = 08:00-09:00
jadwal.hari = sen
jadwal.hari = sel"),
            at(3, Msg::CfgDup)
        );
    }

    #[test]
    fn tombol_ambil_bawaan_ya_tidak_dan_salah() {
        assert!(parse(PW, "PC").unwrap().grab_keys);
        for (v, want) in [("ya", true), ("Tidak", false), (" TIDAK ", false)] {
            let c = parse(&format!("{PW}tombol.ambil = {v}"), "PC").unwrap();
            assert_eq!(c.grab_keys, want, "{v:?}");
        }
        for v in ["", "no", "1"] {
            assert_eq!(
                bad(&format!("tombol.ambil = {v}")),
                at(1, Msg::CfgBadGrab),
                "{v:?}"
            );
        }
        assert_eq!(
            bad("tombol.ambil = ya\ntombol.ambil = tidak"),
            at(2, Msg::CfgDup)
        );
    }

    #[test]
    fn widget_bawaan_nilai_sah_dan_salah() {
        assert_eq!(parse(PW, "PC").unwrap().widget, Widget::All);
        for (v, want) in [
            ("semua", Widget::All),
            ("Sembunyi", Widget::Hidden),
            ("DISPLAY2", Widget::Monitor("DISPLAY2".into())),
            ("display3", Widget::Monitor("DISPLAY3".into())),
            (" DisPlay123 ", Widget::Monitor("DISPLAY123".into())),
        ] {
            let c = parse(&format!("{PW}widget = {v}"), "PC").unwrap();
            assert_eq!(c.widget, want, "{v:?}");
        }
        let msg = Msg::CfgBadWidget;
        for v in [
            "",
            "DISPLAY",
            "DISPLAY1234",
            "monitor2",
            "DISPLAYx",
            "DISPLAY-1",
        ] {
            assert_eq!(bad(&format!("widget = {v}")), at(1, msg), "{v:?}");
        }
        assert_eq!(
            bad("widget = semua
widget = sembunyi"),
            at(2, Msg::CfgDup)
        );
    }

    #[test]
    fn set_ganti_hapus_tambah() {
        let t = "# komentar\nnama = A\n\nport = 5000\nvolume.normal = 50\n";
        assert_eq!(
            set(t, "port", Some("6000")),
            "# komentar\nnama = A\n\nport = 6000\nvolume.normal = 50\n"
        );
        assert_eq!(
            set(t, "port", None),
            "# komentar\nnama = A\n\nvolume.normal = 50\n"
        );
        assert_eq!(
            set(t, "output", Some("X (Y)")),
            format!("{t}output = X (Y)\n")
        );
        // Kunci tidak ada dan hapus: tidak berubah.
        assert_eq!(set(t, "output", None), t);
        // Tanpa baris baru di akhir: ditambah sebelum baris baru; kosong: tanpa baris kosong depan.
        assert_eq!(set("nama = A", "port", Some("1")), "nama = A\nport = 1\n");
        assert_eq!(set("", "port", Some("1")), "port = 1\n");
    }

    #[test]
    fn set_komentar_tidak_disentuh_dan_kunci_di_trim() {
        let t = "# port = 1\n  port  =  2\nport = 3\n";
        // Baris pertama yang cocok (komentar dilewati).
        assert_eq!(
            set(t, "port", Some("9")),
            "# port = 1\nport = 9\nport = 3\n"
        );
    }

    #[test]
    fn set_nama_pc_beda_huruf_untuk_hotkey_dan_ip() {
        let t = "hotkey.Kasir = F1\nip.Kasir = 10.0.0.2\nnama = A\n";
        assert_eq!(
            set(t, "hotkey.kasir", Some("F2")),
            "hotkey.kasir = F2\nip.Kasir = 10.0.0.2\nnama = A\n"
        );
        assert_eq!(set(t, "ip.KASIR", None), "hotkey.Kasir = F1\nnama = A\n");
        // Kunci biasa tetap peka huruf besar/kecil.
        assert_eq!(set(t, "NAMA", Some("B")), format!("{t}NAMA = B\n"));
        let r = set(&format!("{PW}{t}"), "hotkey.kasir", Some("F3"));
        assert_eq!(parse(&r, "PC").unwrap().hotkeys[0].1, 0x72);
    }

    #[test]
    fn set_crlf_dan_bom_dipertahankan() {
        let t = "\u{feff}nama = A\r\nport = 5000\r\n";
        assert_eq!(
            set(t, "nama", Some("B")),
            "\u{feff}nama = B\r\nport = 5000\r\n"
        );
        assert_eq!(
            set(t, "obs.port", Some("5000")),
            "\u{feff}nama = A\r\nport = 5000\r\nobs.port = 5000\r\n"
        );
        assert_eq!(
            set("a = 1\r\nnama = A", "port", Some("1")),
            "a = 1\r\nnama = A\r\nport = 1\r\n"
        );
    }

    #[test]
    fn tulis_atomik_membuat_dan_mengganti() {
        let dir = std::env::temp_dir().join(format!("zov-test-{}", std::process::id()));
        let path = dir.join("Zov").join("zov.conf");
        write_atomic(&path, "satu\n").unwrap();
        assert_eq!(read_text(&path).unwrap().as_deref(), Some("satu\n"));
        write_atomic(&path, "dua\n").unwrap();
        assert_eq!(read_text(&path).unwrap().as_deref(), Some("dua\n"));
        assert!(!path.with_extension("conf.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(read_text(&path).unwrap(), None);
    }

    #[test]
    fn debug_tidak_memuat_kata_sandi_obs() {
        let c = parse(&format!("{PW}obs.kata_sandi = rahasia-obs"), "PC").unwrap();
        let d = format!("{c:?}");
        assert!(!d.contains("rahasia-obs") && d.contains("***"), "{d}");
    }

    #[test]
    fn berkas_terlalu_besar() {
        let big = format!("# {}\n{PW}", "x".repeat(MAX_BYTES));
        assert_eq!(bad(&big), at(0, Msg::CfgTooBig));
    }

    #[test]
    fn galat_tidak_memuat_kata_sandi() {
        let secret = "rahasia-banget";
        for text in [
            format!("kata_sandi = {secret}\nkata_sandi = {secret}"),
            format!("kata_sandi {secret}"),
            format!("kata_sandi = 1{secret}\nport = 1"),
            "kata_sandi = pendek".to_string(),
        ] {
            let msg = bad(&text).to_string();
            assert!(!msg.contains(secret) && !msg.contains("pendek"), "{msg}");
        }
    }

    #[test]
    fn bahasa_bawaan_nilai_sah_salah_dan_dobel() {
        assert_eq!(parse(PW, "PC").unwrap().lang, LangPref::Auto);
        for (v, want) in [
            ("otomatis", LangPref::Auto),
            ("id", LangPref::Id),
            ("en", LangPref::En),
            ("EN", LangPref::En),
            ("Otomatis", LangPref::Auto),
        ] {
            let c = parse(&format!("{PW}bahasa = {v}"), "PC").unwrap();
            assert_eq!(c.lang, want, "{v:?}");
        }
        for v in ["", "fr", "indonesia", "id en"] {
            let e = bad(&format!("bahasa = {v}"));
            assert_eq!(e, at(1, Msg::CfgBadLang), "{v:?}");
        }
        assert_eq!(
            bad(&format!(
                "bahasa = id
{PW}bahasa = en"
            )),
            at(3, Msg::CfgDup)
        );
    }

    #[test]
    fn pemindai_bahasa_ringan_tahan_config_rusak() {
        assert_eq!(lang_pref(""), LangPref::Auto);
        assert_eq!(lang_pref("\u{feff}bahasa = en"), LangPref::En);
        assert_eq!(
            lang_pref(
                "nama = A
bahasa = en
"
            ),
            LangPref::En
        );
        assert_eq!(lang_pref("  bahasa=ID  "), LangPref::Id);
        // Config lain rusak, komentar, atau nilai salah: tidak mengganggu.
        assert_eq!(
            lang_pref(
                "warna = biru
bahasa = en"
            ),
            LangPref::En
        );
        assert_eq!(
            lang_pref(
                "# bahasa = en
"
            ),
            LangPref::Auto
        );
        assert_eq!(
            lang_pref(
                "bahasa = fr
bahasa = en"
            ),
            LangPref::Auto
        );
        assert_eq!(lang_pref("hotkey.bahasa = F1"), LangPref::Auto);
    }

    #[test]
    fn teks_galat_ikut_bahasa() {
        let e = at(3, Msg::CfgDup);
        assert_eq!(e.text(Lang::Id), "config salah, baris 3: kunci ganda");
        assert_eq!(e.text(Lang::En), "invalid config, line 3: duplicate key");
        let e = at(0, Msg::CfgPassMissing);
        assert_eq!(e.text(Lang::En), "invalid config: kata_sandi is required");
    }
}
