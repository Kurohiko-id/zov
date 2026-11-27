//! Update dari rilis GitHub `Kurohiko-id/zov`. Cek rilis terbaru,
//! unduh installer, cocokkan SHA-256 dari metadata rilis, lalu jalankan diam-diam. Hanya build
//! terpasang yang pernah mengunduh dan menjalankan installer. Semua jaringan di thread latar.
//! Data dari GitHub tidak tepercaya: parse ketat, semua URL dicek prefiksnya. Log hanya memuat
//! tag dan pesan gagal singkat, tidak pernah isi balasan.

use crate::http::{self, Req};
use crate::i18n::{fill, t, Key, Lang};
use crate::stats::InstallMode;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::Duration;

const API_HOST: &str = "api.github.com";
const API_PATH: &str = "/repos/Kurohiko-id/zov/releases/latest";
const RELEASE_PREFIX: &str = "https://github.com/Kurohiko-id/zov/releases/";
const DOWNLOAD_PREFIX: &str = "https://github.com/Kurohiko-id/zov/releases/download/";
const DOWNLOAD_HOST: &str = "github.com";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const API_MAX: usize = 1 << 20;
const API_TIMEOUT_MS: i32 = 10_000;
const MAX_SIZE: u64 = 64 << 20;
const DOWNLOAD_TIMEOUT_MS: i32 = 30_000;
/// Jeda cek otomatis setelah `zov run` mulai.
const AUTO_DELAY: Duration = Duration::from_secs(10);

/// Installer yang lolos semua cek.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub url: String,
    /// SHA-256 huruf kecil, 64 hex.
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    /// Sudah dicek berawalan `RELEASE_PREFIX`; satu-satunya url yang boleh dibuka.
    pub html_url: String,
    pub asset: Option<Asset>,
}

impl Release {
    pub fn newer(&self) -> bool {
        is_newer(&self.tag, VERSION)
    }

    /// Tag tanpa awalan `v`, untuk ditampilkan.
    pub fn shown(&self) -> &str {
        self.tag.trim_start_matches(['v', 'V'])
    }
}

// ---------- bagian murni ----------

/// Versi `v?MAJOR.MINOR.PATCH`; bagian bukan angka = 0, tanpa satu pun angka = `None`.
fn version(s: &str) -> Option<[u64; 3]> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let mut out = [0u64; 3];
    let mut any = false;
    for (slot, part) in out.iter_mut().zip(s.split('.')) {
        if let Ok(n) = part.parse::<u64>() {
            *slot = n;
            any = true;
        }
    }
    any.then_some(out)
}

/// `tag` lebih baru dari `current`. Tag tanpa angka tidak pernah lebih baru.
pub fn is_newer(tag: &str, current: &str) -> bool {
    match (version(tag), version(current)) {
        (Some(a), Some(b)) => a > b,
        (Some(a), None) => a > [0, 0, 0],
        _ => false,
    }
}

/// URL berawalan `prefix`; sisanya hanya `[A-Za-z0-9._/-]` tanpa `..` (jadi tanpa `%`, `\`, `?`,
/// `#`, `@`).
fn url_ok(u: &str, prefix: &str) -> bool {
    u.strip_prefix(prefix).is_some_and(|rest| {
        !rest.is_empty()
            && !rest.contains("..")
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
    })
}

/// Tag rilis: 1..=64 karakter `[0-9A-Za-z.+_-]`, aman masuk log dan UI.
fn tag_ok(t: &str) -> bool {
    (1..=64).contains(&t.len())
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'_' | b'-'))
}

fn parse_asset(a: &Value) -> Option<Asset> {
    let name = a.get("name")?.as_str()?;
    let url = a.get("browser_download_url")?.as_str()?;
    let digest = a.get("digest")?.as_str()?;
    let size = a.get("size")?.as_u64()?;
    let named = name.starts_with("Zov-Setup-") && name.ends_with(".exe");
    let hex = digest.strip_prefix("sha256:")?;
    if !named
        || !url_ok(url, DOWNLOAD_PREFIX)
        || !url.ends_with(&format!("/{name}"))
        || hex.len() != 64
        || !hex.bytes().all(|b| b.is_ascii_hexdigit())
        || !(1..=MAX_SIZE).contains(&size)
    {
        return None;
    }
    Some(Asset {
        url: url.into(),
        sha256: hex.to_ascii_lowercase(),
        size,
    })
}

/// Parse balasan `releases/latest`. Field wajib hilang atau salah tipe, atau html_url asing = `None`.
pub fn parse_release(body: &[u8]) -> Option<Release> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let tag = v.get("tag_name")?.as_str()?;
    let html_url = v.get("html_url")?.as_str()?;
    if !tag_ok(tag) || !url_ok(html_url, RELEASE_PREFIX) {
        return None;
    }
    let asset = v
        .get("assets")
        .and_then(Value::as_array)
        .and_then(|a| a.iter().find_map(parse_asset));
    Some(Release {
        tag: tag.into(),
        html_url: html_url.into(),
        asset,
    })
}

pub fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Argumen installer: diam, tanpa restart, `/UPDATE` (installer menyalakan Zov lagi), dan mode pasang.
fn installer_args(mode: InstallMode) -> [&'static str; 5] {
    [
        "/SILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/UPDATE",
        match mode {
            InstallMode::AllUsers => "/ALLUSERS",
            InstallMode::PerUser => "/CURRENTUSER",
        },
    ]
}

// ---------- jaringan ----------

/// Cek rilis terbaru. Gagal = pesan singkat statis (sudah dicatat ke log).
pub fn check() -> Result<Release, &'static str> {
    let r = Req {
        verb: "GET",
        host: API_HOST,
        path: API_PATH,
        headers: "User-Agent: Zov\r\nAccept: application/vnd.github+json\r\n",
        body: &[],
        timeout_ms: API_TIMEOUT_MS,
        max: API_MAX,
        truncate: false,
        follow: false,
    };
    let fail = |m: &'static str| {
        eprintln!("cek update gagal: {m}");
        m
    };
    let (code, body) = http::request(&r, &mut |_, _| {}).ok_or_else(|| fail("tidak terhubung"))?;
    if code != 200 {
        return Err(fail("kode status bukan 200"));
    }
    let rel = parse_release(&body).ok_or_else(|| fail("balasan tidak sesuai"))?;
    eprintln!("cek update: rilis terbaru {}", rel.tag);
    Ok(rel)
}

/// Unduh installer dan cocokkan SHA-256; hasilnya byte yang sudah terverifikasi. Tidak ada yang
/// ditulis ke disk kalau beda. `progress` = (byte diterima, ukuran total kalau diketahui).
pub fn download(
    asset: &Asset,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<Vec<u8>, &'static str> {
    let path = asset
        .url
        .strip_prefix("https://github.com")
        .filter(|_| url_ok(&asset.url, DOWNLOAD_PREFIX))
        .ok_or("url tidak sah")?;
    let r = Req {
        verb: "GET",
        host: DOWNLOAD_HOST,
        path,
        headers: "User-Agent: Zov\r\n",
        body: &[],
        timeout_ms: DOWNLOAD_TIMEOUT_MS,
        max: MAX_SIZE as usize,
        truncate: false,
        follow: true,
    };
    let fail = |m: &'static str| {
        eprintln!("unduh update gagal: {m}");
        m
    };
    let (code, data) = http::request(&r, progress).ok_or_else(|| fail("tidak terhubung"))?;
    if code != 200 {
        return Err(fail("kode status bukan 200"));
    }
    if sha256_hex(&data) != asset.sha256 {
        return Err(fail("checksum tidak cocok"));
    }
    Ok(data)
}

/// Tulis installer ke `Zov-Setup-update.exe` lalu jalankan; tidak ditunggu (installer menutup Zov
/// dan menyalakannya lagi). Proses biasa: di `%TEMP%` (installer minta UAC sendiri). Proses admin
/// (mode administrator): installer ikut jalan sebagai admin tanpa UAC, jadi berkasnya ditaruh di
/// folder exe di Program Files yang hanya bisa ditulis admin, supaya tidak bisa ditukar setelah
/// cek SHA-256.
pub fn launch(data: &[u8], mode: InstallMode) -> Result<(), &'static str> {
    let fail = |m: &'static str| {
        eprintln!("pasang update gagal: {m}");
        m
    };
    let dir = if crate::admin::is_elevated() {
        let exe = std::env::current_exe().map_err(|_| fail("folder exe tidak terbaca"))?;
        if !crate::admin::in_program_files(&exe, &crate::admin::program_files_dirs()) {
            return Err(fail("proses admin di luar Program Files"));
        }
        exe.parent()
            .map(std::path::Path::to_path_buf)
            .ok_or_else(|| fail("folder exe tidak terbaca"))?
    } else {
        std::env::temp_dir()
    };
    let path = dir.join("Zov-Setup-update.exe");
    std::fs::write(&path, data).map_err(|_| fail("tidak bisa menulis installer"))?;
    std::process::Command::new(&path)
        .args(installer_args(mode))
        .spawn()
        .map(drop)
        .map_err(|_| fail("installer tidak bisa dijalankan"))
}

/// Cek otomatis sekali, 10 detik setelah `zov run` mulai, di thread latar. Ada versi baru = balon
/// tray; gagal atau sudah terbaru = diam. `tray::balloon` hanya memakai Shell_NotifyIcon dan
/// atomik, jadi aman dari thread ini.
pub fn auto_check(l: Lang) {
    std::thread::spawn(move || {
        std::thread::sleep(AUTO_DELAY);
        if let Ok(rel) = check() {
            if rel.newer() {
                let title = fill(t(l, Key::UpdateBalloonTitle), &[rel.shown()]);
                crate::ui::tray::balloon(&title, t(l, Key::UpdateBalloonText));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::install_mode_in;

    const HASH: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const GOOD_URL: &str =
        "https://github.com/Kurohiko-id/zov/releases/download/v0.2.0/Zov-Setup-0.2.0.exe";
    const HTML: &str = "https://github.com/Kurohiko-id/zov/releases/tag/v0.2.0";

    fn json(html: &str, asset: &str) -> String {
        format!(r#"{{"tag_name":"v0.2.0","html_url":"{html}","assets":[{asset}]}}"#)
    }

    fn asset(name: &str, url: &str, digest: &str, size: &str) -> String {
        format!(
            r#"{{"name":"{name}","browser_download_url":"{url}","digest":"{digest}","size":{size}}}"#
        )
    }

    fn good_asset() -> String {
        asset(
            "Zov-Setup-0.2.0.exe",
            GOOD_URL,
            &format!("sha256:{HASH}"),
            "1000",
        )
    }

    fn parse(s: &str) -> Option<Release> {
        parse_release(s.as_bytes())
    }

    #[test]
    fn versi_lebih_baru_sama_lebih_lama() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(is_newer("v0.1.10", "0.1.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
    }

    #[test]
    fn versi_beda_panjang_dan_bukan_angka() {
        assert!(is_newer("v1.2", "1.1.9"));
        assert!(!is_newer("v1.2", "1.2.0"));
        assert!(is_newer("v1.2.1", "1.2"));
        assert!(is_newer("v1", "0.9.0"));
        // bagian bukan angka = 0
        assert!(is_newer("v1.x.1", "1.0.0"));
        assert!(!is_newer("v1.x.0", "1.0.0"));
        // tanpa angka sama sekali tidak pernah lebih baru
        assert!(!is_newer("nightly", "0.1.0"));
        assert!(!is_newer("", "0.0.0"));
        assert!(!is_newer("latest", "garbage"));
    }

    #[test]
    fn rilis_lengkap() {
        let r = parse(&json(HTML, &good_asset())).expect("rilis sah");
        assert_eq!(r.tag, "v0.2.0");
        assert_eq!(r.shown(), "0.2.0");
        assert_eq!(r.html_url, HTML);
        let a = r.asset.expect("aset sah");
        assert_eq!(a.sha256, HASH);
        assert_eq!(a.size, 1000);
    }

    #[test]
    fn digest_huruf_besar_disimpan_kecil() {
        let a = asset(
            "Zov-Setup-0.2.0.exe",
            GOOD_URL,
            &format!("sha256:{}", HASH.to_uppercase()),
            "5",
        );
        let r = parse(&json(HTML, &a)).expect("rilis");
        assert_eq!(r.asset.expect("aset").sha256, HASH);
    }

    #[test]
    fn tanpa_aset_rilis_tetap_tampil() {
        assert!(parse(&json(HTML, "")).expect("rilis").asset.is_none());
        let r = parse(&format!(r#"{{"tag_name":"v1","html_url":"{HTML}"}}"#)).expect("rilis");
        assert!(r.asset.is_none());
    }

    #[test]
    fn aset_tidak_lolos_tanpa_menolak_rilis() {
        let ok = format!("sha256:{HASH}");
        let name = "Zov-Setup-0.2.0.exe";
        let long = "z".repeat(64);
        let cases = [
            // host lain
            asset(name, "https://evil.example/Zov-Setup-0.2.0.exe", &ok, "9"),
            // repo lain di host yang sama
            asset(
                name,
                "https://github.com/Other/zov/releases/download/v1/Zov-Setup-0.2.0.exe",
                &ok,
                "9",
            ),
            // http biasa
            asset(
                name,
                "http://github.com/Kurohiko-id/zov/releases/download/v1/Zov-Setup-0.2.0.exe",
                &ok,
                "9",
            ),
            // nama lain
            asset("zov.exe", GOOD_URL, &ok, "9"),
            asset("Zov-Setup-0.2.0.zip", GOOD_URL, &ok, "9"),
            // digest pendek, bukan hex, algoritma lain
            asset(name, GOOD_URL, "sha256:abc", "9"),
            asset(name, GOOD_URL, &format!("sha256:{long}"), "9"),
            asset(name, GOOD_URL, &format!("md5:{HASH}"), "9"),
            // size 0 dan di atas 64 MiB
            asset(name, GOOD_URL, &ok, "0"),
            asset(name, GOOD_URL, &ok, "67108865"),
            // url dengan spasi
            asset(
                name,
                "https://github.com/Kurohiko-id/zov/releases/download/v1/a b.exe",
                &ok,
                "9",
            ),
        ];
        for c in &cases {
            let r = parse(&json(HTML, c)).expect("rilis tetap sah");
            assert!(r.asset.is_none(), "{c}");
        }
        // digest hilang
        let no_digest =
            format!(r#"{{"name":"{name}","browser_download_url":"{GOOD_URL}","size":9}}"#);
        assert!(parse(&json(HTML, &no_digest))
            .expect("rilis")
            .asset
            .is_none());
        // batas bawah dan atas size lolos
        for size in ["1", "67108864"] {
            let a = asset(name, GOOD_URL, &ok, size);
            assert!(parse(&json(HTML, &a)).expect("rilis").asset.is_some());
        }
        // aset buruk di depan tidak menghalangi aset sah di belakangnya
        let two = format!("{},{}", asset("x.exe", GOOD_URL, &ok, "9"), good_asset());
        assert!(parse(&json(HTML, &two)).expect("rilis").asset.is_some());
    }

    #[test]
    fn rilis_ditolak() {
        // html_url asing atau prefiks mirip
        assert!(parse(&json("https://evil.example/releases/", "")).is_none());
        assert!(parse(&json(
            "https://github.com/Kurohiko-id/zov-evil/releases/x",
            ""
        ))
        .is_none());
        assert!(parse(&json("https://github.com/Kurohiko-id/zov/releases/", "")).is_none());
        assert!(parse(&json(
            "http://github.com/Kurohiko-id/zov/releases/tag/v1",
            ""
        ))
        .is_none());
        // field hilang atau salah tipe
        assert!(parse(&format!(r#"{{"html_url":"{HTML}"}}"#)).is_none());
        assert!(parse(r#"{"tag_name":"v1"}"#).is_none());
        assert!(parse(&format!(r#"{{"tag_name":1,"html_url":"{HTML}"}}"#)).is_none());
        assert!(parse(r#"{"tag_name":"v1","html_url":5}"#).is_none());
        // bukan JSON, kosong, bukan objek
        for bad in ["", "{", "[]", "null", "\"x\"", "{\"tag_name\":"] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        assert!(parse_release(&[0xFF, 0xFE, 0x00]).is_none());
    }

    #[test]
    fn url_dan_tag_ketat() {
        let p = DOWNLOAD_PREFIX;
        assert!(url_ok(&format!("{p}v0.2.0/Zov-Setup-0.2.0.exe"), p));
        for bad in [
            "v1/../x.exe",
            "v1/%2e%2e/x.exe",
            r"v1\x.exe",
            "v1/x.exe?a=b",
            "v1/x.exe#f",
            "@evil/x.exe",
            "",
        ] {
            assert!(!url_ok(&format!("{p}{bad}"), p), "{bad:?}");
        }
        assert!(tag_ok("v0.2.0") && tag_ok("1.0.0-rc.1+b5"));
        for bad in ["", "v1\n", "v 1", "v1\x1b[31m", &"9".repeat(65)] {
            assert!(!tag_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn sha256_vektor_abc() {
        assert_eq!(sha256_hex(b"abc"), HASH);
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn mode_pasang_dari_folder_exe() {
        let pf = [r"C:\Program Files".to_string()];
        let local = [r"C:\Users\Budi\AppData\Local\Programs".to_string()];
        let m = |d| install_mode_in(d, &pf, &local);
        assert_eq!(m(r"C:\Program Files\Zov"), Some(InstallMode::AllUsers));
        assert_eq!(
            m(r"C:\Users\Budi\AppData\Local\Programs\Zov"),
            Some(InstallMode::PerUser)
        );
        assert_eq!(m(r"O:\Project\Zov\target\release"), None);
        assert_eq!(m(r"C:\Program Files\Zov\sub"), None);
    }

    #[test]
    fn argumen_installer_sesuai_mode() {
        let a = installer_args(InstallMode::AllUsers);
        assert!(a.contains(&"/UPDATE") && a.contains(&"/SILENT") && a.contains(&"/ALLUSERS"));
        let b = installer_args(InstallMode::PerUser);
        assert!(b.contains(&"/CURRENTUSER") && !b.contains(&"/ALLUSERS"));
    }

    /// Jaringan sungguhan: sebelum repo publik punya rilis, hasilnya gagal dan hanya dicatat.
    /// Jalankan: `cargo test --lib update -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn jaringan_cek_rilis_terbaru() {
        match check() {
            Ok(r) => eprintln!(
                "rilis {} baru={} aset={}",
                r.tag,
                r.newer(),
                r.asset.is_some()
            ),
            Err(m) => eprintln!("gagal: {m}"),
        }
    }
}
