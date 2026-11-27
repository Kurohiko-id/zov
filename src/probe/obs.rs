//! Probe OBS WebSocket v5 di PC sendiri: mengisi `Status::streaming` (live atau recording).
//! Semua yang datang dari soket tidak tepercaya; kata sandi tidak pernah
//! dicetak.

use super::Shared;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;
use tungstenite::client::client_with_config;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::Message;

const RETRY: Duration = Duration::from_secs(3);
/// Jeda cek berikutnya saat OBS tidak jalan (snapshot semua proses).
const IDLE_RETRY: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_MSG: usize = 64 * 1024;
/// Event Outputs (1 << 6).
const SUBSCRIBE_OUTPUTS: u32 = 64;
const PROCESS: &str = "obs64.exe";

/// Base64 baku RFC 4648 dengan padding.
pub fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = c
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            let idx = ((n >> (18 - 6 * i)) & 63) as usize;
            let ch = match T.get(idx) {
                Some(b) if i <= c.len() => char::from(*b),
                _ => '=',
            };
            out.push(ch);
        }
    }
    out
}

/// Jawaban tantangan OBS: `b64(sha256(b64(sha256(password + salt)) + challenge))`.
pub fn auth(password: &str, salt: &str, challenge: &str) -> String {
    let secret = b64(&Sha256::digest(format!("{password}{salt}")));
    b64(&Sha256::digest(format!("{secret}{challenge}")))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Msg {
    /// `Some((challenge, salt))` = OBS minta kata sandi.
    Hello(Option<(String, String)>),
    Identified,
    Stream(bool),
    Record(bool),
    /// Jawaban status kita ditolak (mis. 207 NotReady saat OBS baru start): sambung ulang.
    Failed,
    /// Op tak dikenal, bukan JSON, atau field hilang/bertipe salah.
    Other,
}

fn text<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k)?.as_str()
}

fn active(v: &Value) -> Option<bool> {
    v.get("outputActive")?.as_bool()
}

/// Murni: satu pesan teks -> arti. Tidak pernah panic.
pub fn parse(msg: &str) -> Msg {
    let Ok(v) = serde_json::from_str::<Value>(msg) else {
        return Msg::Other;
    };
    let (Some(op), Some(d)) = (v.get("op").and_then(Value::as_u64), v.get("d")) else {
        return Msg::Other;
    };
    let out = match op {
        0 => match d.get("authentication") {
            None => Some(Msg::Hello(None)),
            Some(a) => text(a, "challenge")
                .zip(text(a, "salt"))
                .map(|(c, s)| Msg::Hello(Some((c.to_string(), s.to_string())))),
        },
        2 => Some(Msg::Identified),
        5 => {
            // Event: `outputActive` salah saat STARTING/STOPPING dan saat RECONNECTED di 5.0.x;
            // anggap aktif kecuali benar-benar STOPPED.
            let on = d
                .pointer("/eventData/outputState")
                .and_then(Value::as_str)
                .map(|st| st != "OBS_WEBSOCKET_OUTPUT_STOPPED");
            match (text(d, "eventType"), on) {
                (Some("StreamStateChanged"), Some(b)) => Some(Msg::Stream(b)),
                (Some("RecordStateChanged"), Some(b)) => Some(Msg::Record(b)),
                _ => None,
            }
        }
        7 => {
            let ok = d.pointer("/requestStatus/result").and_then(Value::as_bool) == Some(true);
            let on = d.get("responseData").and_then(active);
            match (ok, text(d, "requestType"), on) {
                (true, Some("GetStreamStatus"), Some(b)) => Some(Msg::Stream(b)),
                (true, Some("GetRecordStatus"), Some(b)) => Some(Msg::Record(b)),
                // Ditolak atau bentuknya salah: tunggu ulang tidak akan menolong.
                (_, Some("GetStreamStatus" | "GetRecordStatus"), _) => Some(Msg::Failed),
                _ => None,
            }
        }
        _ => None,
    };
    out.unwrap_or(Msg::Other)
}

/// Status stream dan record; "live" baru ada setelah keduanya diketahui.
#[derive(Default)]
pub struct Outputs {
    stream: Option<bool>,
    record: Option<bool>,
}

impl Outputs {
    pub fn apply(&mut self, m: &Msg) {
        match m {
            Msg::Stream(b) => self.stream = Some(*b),
            Msg::Record(b) => self.record = Some(*b),
            _ => {}
        }
    }

    pub fn live(&self) -> Option<bool> {
        Some(self.stream? || self.record?)
    }
}

/// Apakah `obs64.exe` jalan. Gagal membaca daftar proses = `true`: coba sambung saja,
/// yang gagal tetap jatuh ke "tidak terbaca".
#[cfg(windows)]
fn obs_running() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: snapshot milik kita, ditutup di bawah; `entry` nol-terinisialisasi dengan
    // `dwSize` benar sebelum dipakai Process32*, yang hanya menulis ke dalamnya.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return true;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        let mut ok = Process32FirstW(snap, &mut entry) != 0;
        while ok && !found {
            let len = entry
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(entry.szExeFile.get(..len).unwrap_or_default());
            found = name.eq_ignore_ascii_case(PROCESS);
            ok = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
        found
    }
}

#[cfg(not(windows))]
fn obs_running() -> bool {
    true
}

#[derive(PartialEq)]
enum Fail {
    /// Kata sandi salah atau belum diisi.
    Auth,
    Other,
}

#[derive(PartialEq)]
enum Phase {
    Hello,
    Identify,
    Live,
}

fn send(ws: &mut tungstenite::WebSocket<TcpStream>, v: &Value) -> Result<(), Fail> {
    ws.send(Message::Text(v.to_string().into()))
        .map_err(|_| Fail::Other)
}

/// Tulis status dan cetak satu baris kalau berubah, supaya status OBS terlihat tanpa menunggu suara.
fn set_streaming(shared: &Shared, v: Option<bool>) {
    let mut s = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if s.streaming != v {
        s.streaming = v;
        drop(s);
        let t = match v {
            Some(true) => "ya",
            Some(false) => "tidak",
            None => "tidak terbaca",
        };
        println!("OBS: streaming {t}");
    }
}

/// Satu sambungan sampai putus. Selalu mengembalikan alasan gagal; tidak pernah sukses.
fn session(port: u16, password: Option<&str>, shared: &Shared, warned: &mut bool) -> Fail {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else {
        return Fail::Other;
    };
    if stream.set_read_timeout(Some(READ_TIMEOUT)).is_err()
        || stream.set_write_timeout(Some(READ_TIMEOUT)).is_err()
    {
        return Fail::Other;
    }
    let cfg = WebSocketConfig::default()
        .max_message_size(Some(MAX_MSG))
        .max_frame_size(Some(MAX_MSG));
    let Ok((mut ws, _)) = client_with_config(format!("ws://{addr}"), stream, Some(cfg)) else {
        return Fail::Other;
    };

    let mut phase = Phase::Hello;
    let mut sent_auth = false;
    let mut outputs = Outputs::default();
    loop {
        let m = match ws.read() {
            Ok(Message::Text(t)) => parse(t.as_str()),
            Ok(Message::Close(f)) if phase == Phase::Identify => {
                // 4009 = AuthenticationFailed di protokol v5.
                let auth_failed = f.is_some_and(|f| u16::from(f.code) == 4009);
                return if sent_auth && auth_failed {
                    Fail::Auth
                } else {
                    Fail::Other
                };
            }
            Ok(Message::Close(_)) => return Fail::Other,
            Ok(_) => continue,
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                // Timeout bukan galat saat live; cuma cek OBS masih ada.
                if phase == Phase::Live && obs_running() {
                    continue;
                }
                return Fail::Other;
            }
            Err(_) => return Fail::Other,
        };
        match (&phase, m) {
            (Phase::Hello, Msg::Hello(a)) => {
                let mut d = json!({"rpcVersion": 1, "eventSubscriptions": SUBSCRIBE_OUTPUTS});
                if let Some((challenge, salt)) = a {
                    let Some(pw) = password else {
                        return Fail::Auth;
                    };
                    d["authentication"] = json!(auth(pw, &salt, &challenge));
                    sent_auth = true;
                }
                if let Err(f) = send(&mut ws, &json!({"op": 1, "d": d})) {
                    return f;
                }
                phase = Phase::Identify;
            }
            (Phase::Identify, Msg::Identified) => {
                *warned = false;
                crate::stats::feature(crate::stats::EV_OBS);
                for t in ["GetStreamStatus", "GetRecordStatus"] {
                    let req = json!({"op": 6, "d": {"requestType": t, "requestId": t}});
                    if let Err(f) = send(&mut ws, &req) {
                        return f;
                    }
                }
                phase = Phase::Live;
            }
            // Tanpa ini status tidak pernah lengkap dan tetap "tidak terbaca" selamanya.
            (Phase::Live, Msg::Failed) => return Fail::Other,
            (Phase::Live, m @ (Msg::Stream(_) | Msg::Record(_))) => {
                outputs.apply(&m);
                if let Some(live) = outputs.live() {
                    set_streaming(shared, Some(live));
                }
            }
            _ => {}
        }
    }
}

/// Loop probe: tidak pernah kembali. OBS mati = pasti tidak streaming; sisanya yang
/// tidak terbaca = `None`.
pub fn run(port: u16, password: Option<&str>, shared: &Shared) {
    let mut warned = false;
    loop {
        let running = obs_running();
        if running {
            set_streaming(shared, None);
            if session(port, password, shared, &mut warned) == Fail::Auth && !warned {
                warned = true;
                eprintln!("OBS: kata sandi WebSocket salah atau belum diisi (obs.kata_sandi)");
            }
            set_streaming(shared, None);
        } else {
            set_streaming(shared, Some(false));
        }
        std::thread::sleep(if running { RETRY } else { IDLE_RETRY });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_vektor_rfc4648() {
        for (i, o) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(b64(i.as_bytes()), o);
        }
        assert_eq!(b64(&[0xfb, 0xff, 0xfe]), "+//+");
    }

    #[test]
    fn auth_vektor_terpisah() {
        // Dihitung terpisah dengan Python:
        //   s = b64(sha256(b"kata-rahasia" + b"garam-123"))
        //   a = b64(sha256(s + b"tantangan-456"))
        // s = QGoZxmqAwQwh0942QJw4Id+X9g8mGOGftc41+811qz4=
        assert_eq!(
            auth("kata-rahasia", "garam-123", "tantangan-456"),
            "1YH2Zrpj+4zFQnhs8uFid8DxAc3Zwj45WuJGmX67DGY="
        );
    }

    #[test]
    fn hello_dengan_dan_tanpa_auth() {
        let tanpa = r#"{"op":0,"d":{"obsWebSocketVersion":"5.5.0","rpcVersion":1}}"#;
        assert_eq!(parse(tanpa), Msg::Hello(None));
        let dengan =
            r#"{"op":0,"d":{"rpcVersion":1,"authentication":{"challenge":"c","salt":"s"}}}"#;
        assert_eq!(
            parse(dengan),
            Msg::Hello(Some(("c".to_string(), "s".to_string())))
        );
        // Auth ada tapi rusak: bukan "tanpa auth".
        for bad in [
            r#"{"op":0,"d":{"authentication":{"challenge":"c"}}}"#,
            r#"{"op":0,"d":{"authentication":null}}"#,
            r#"{"op":0,"d":{"authentication":{"challenge":1,"salt":"s"}}}"#,
        ] {
            assert_eq!(parse(bad), Msg::Other, "{bad}");
        }
    }

    #[test]
    fn identified() {
        assert_eq!(
            parse(r#"{"op":2,"d":{"negotiatedRpcVersion":1}}"#),
            Msg::Identified
        );
    }

    #[test]
    fn jawaban_status() {
        let r = |t: &str, ok: bool, on: bool| {
            format!(
                r#"{{"op":7,"d":{{"requestType":"{t}","requestId":"x","requestStatus":{{"result":{ok},"code":100}},"responseData":{{"outputActive":{on}}}}}}}"#
            )
        };
        assert_eq!(parse(&r("GetStreamStatus", true, true)), Msg::Stream(true));
        assert_eq!(
            parse(&r("GetStreamStatus", true, false)),
            Msg::Stream(false)
        );
        assert_eq!(parse(&r("GetRecordStatus", true, true)), Msg::Record(true));
        assert_eq!(
            parse(&r("GetRecordStatus", true, false)),
            Msg::Record(false)
        );
        assert_eq!(parse(&r("GetStreamStatus", false, true)), Msg::Failed);
        assert_eq!(parse(&r("GetRecordStatus", false, false)), Msg::Failed);
        assert_eq!(parse(&r("GetVersion", true, true)), Msg::Other);
    }

    #[test]
    fn event_status() {
        // `outputActive` sengaja dibuat bertentangan: yang dipakai `outputState`.
        let e = |t: &str, st: &str| {
            format!(
                r#"{{"op":5,"d":{{"eventType":"{t}","eventIntent":64,"eventData":{{"outputActive":false,"outputState":"OBS_WEBSOCKET_OUTPUT_{st}"}}}}}}"#
            )
        };
        for st in [
            "STARTING",
            "STARTED",
            "RECONNECTING",
            "RECONNECTED",
            "STOPPING",
        ] {
            assert_eq!(
                parse(&e("StreamStateChanged", st)),
                Msg::Stream(true),
                "{st}"
            );
            assert_eq!(
                parse(&e("RecordStateChanged", st)),
                Msg::Record(true),
                "{st}"
            );
        }
        assert_eq!(
            parse(&e("StreamStateChanged", "STOPPED")),
            Msg::Stream(false)
        );
        assert_eq!(
            parse(&e("RecordStateChanged", "STOPPED")),
            Msg::Record(false)
        );
        assert_eq!(parse(&e("ReplayBufferStateChanged", "STARTED")), Msg::Other);
        // outputState hilang atau bukan teks = tidak terbaca.
        let tanpa =
            r#"{"op":5,"d":{"eventType":"StreamStateChanged","eventData":{"outputActive":true}}}"#;
        assert_eq!(parse(tanpa), Msg::Other);
        let angka =
            r#"{"op":5,"d":{"eventType":"RecordStateChanged","eventData":{"outputState":1}}}"#;
        assert_eq!(parse(angka), Msg::Other);
    }

    #[test]
    fn sampah_tidak_jadi_status() {
        for s in [
            "",
            "bukan json",
            "[]",
            "null",
            r#"{"op":99,"d":{}}"#,
            r#"{"op":"5","d":{}}"#,
            r#"{"op":5}"#,
            r#"{"op":5,"d":{}}"#,
            r#"{"op":5,"d":{"eventType":"StreamStateChanged"}}"#,
            r#"{"op":5,"d":{"eventType":"StreamStateChanged","eventData":{"outputActive":"true"}}}"#,
            r#"{"op":5,"d":{"eventType":1,"eventData":{"outputActive":true}}}"#,
        ] {
            assert_eq!(parse(s), Msg::Other, "{s}");
        }
        // Jawaban status kita yang rusak = Failed (sambung ulang), bukan status palsu.
        for s in [
            r#"{"op":7,"d":{"requestType":"GetStreamStatus","responseData":{"outputActive":true}}}"#,
            r#"{"op":7,"d":{"requestType":"GetStreamStatus","requestStatus":{"result":true}}}"#,
            r#"{"op":7,"d":{"requestType":"GetRecordStatus","requestStatus":{"result":true},"responseData":{"outputActive":1}}}"#,
            r#"{"op":7,"d":{"requestType":"GetRecordStatus","requestStatus":{"code":207,"result":false}}}"#,
        ] {
            assert_eq!(parse(s), Msg::Failed, "{s}");
        }
        // Bersarang dalam: ditolak parser, bukan stack overflow.
        assert_eq!(parse(&"[".repeat(100_000)), Msg::Other);
    }

    #[test]
    fn live_menunggu_dua_jawaban() {
        let mut o = Outputs::default();
        assert_eq!(o.live(), None);
        o.apply(&Msg::Stream(false));
        assert_eq!(o.live(), None);
        o.apply(&Msg::Record(false));
        assert_eq!(o.live(), Some(false));
        o.apply(&Msg::Record(true));
        assert_eq!(o.live(), Some(true));
        o.apply(&Msg::Record(false));
        o.apply(&Msg::Stream(true));
        assert_eq!(o.live(), Some(true));
        o.apply(&Msg::Other);
        assert_eq!(o.live(), Some(true));
    }
}
