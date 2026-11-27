//! Probe Wave Link 3 di PC sendiri: mengisi `Status::output` (headset atau speaker) dan, kalau
//! `output` di config diisi, mencatat ke log bila channel Zov nyala di mix selain yang didengar
//! (info saja, tidak membisukan).
//! API tidak resmi dan semua yang datang dari soket tidak tepercaya.
//! Hanya method baca yang dipanggil; tidak pernah yang mengubah Wave Link.

use super::{set_output, Shared};
use crate::policy::Output;
use serde_json::{json, Value};
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};
use tungstenite::client::client_with_config;
use tungstenite::http::Uri;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{ClientRequestBuilder, Message};

const RETRY: Duration = Duration::from_secs(3);
const REASK_MIN: Duration = Duration::from_millis(250);
const RECHECK: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Pesan "tidak ada pesan" sudah dicatat; dihapus lagi saat pesan berikutnya datang (sekali saja,
/// bukan tiap sambung ulang selama Wave Link macet).
static SILENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// `getChannels` ±25 KB pada setup biasa (ada `image.imgData` base64 per channel), bisa lebih besar.
const MAX_MSG: usize = 1024 * 1024;
const MAX_INFO: usize = 4 * 1024;
const MAX_SHOWN: usize = 128;
const INFO_PATH: &str = r"Packages\Elgato.WaveLink_g54w8ztgkx496\LocalState\ws-info.json";

/// Device yang sedang didengar (`mainOutput`) beserta namanya dari `outputDevices[]`
/// dan mix yang diputar ke sana (`mixId` tak kosong pertama di `outputs[]`).
#[derive(Debug, PartialEq, Eq)]
pub struct Listen {
    pub id: String,
    pub name: Option<String>,
    pub mix: Option<String>,
}

/// Satu channel dari `getChannels`. `mixes`: (id, isMuted); `None` = bentuknya salah.
#[derive(Debug, PartialEq, Eq)]
pub struct Chan {
    pub name: String,
    pub software: bool,
    pub mixes: Option<Vec<(String, bool)>>,
}

/// Hasil cek rute channel Zov.
#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Safe(String),
    /// (nama channel, id mix lain tempat channel itu nyala)
    Leak(String, String),
    Unreadable(&'static str),
}

impl Route {
    /// Baris log; teks dari soket lewat `clean`.
    pub fn line(&self) -> String {
        match self {
            Route::Safe(n) => format!("Wave Link: channel {} aman", clean(n)),
            Route::Leak(n, m) => format!(
                "Wave Link: channel {} juga nyala di mix {}",
                clean(n),
                clean(m)
            ),
            Route::Unreadable(why) => format!("Wave Link: rute tidak terbaca ({why})"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Msg {
    /// Bukan jawaban/event daftar output (termasuk `levelMeterChanged`): abaikan.
    Ignore,
    /// Daftar output; `None` = field hilang, salah tipe, atau id kosong.
    Devices(Option<Listen>),
    /// Jawaban `getChannels`; `None` = bentuknya salah atau galat.
    Channels(Option<Vec<Chan>>),
    /// Channel atau mix berubah: tanya `getChannels` lagi.
    Refresh,
}

/// Port dari isi `ws-info.json`: 1..=65535.
pub fn parse_port(text: &str) -> Option<u16> {
    let v: Value = serde_json::from_str(text).ok()?;
    let p = u16::try_from(v.get("port")?.as_u64()?).ok()?;
    (p != 0).then_some(p)
}

/// Murni: satu pesan teks -> arti. Tidak pernah panic.
pub fn parse(msg: &str) -> Msg {
    // Dibuang sebelum parse: ~20 pesan per detik, tidak berguna di sini. Pesan yang menyebut
    // `outputDevices` tetap di-parse, supaya nama device tidak bisa menyembunyikan daftar output.
    // Jawaban (`"result"`) tidak pernah dibuang: nama channel tidak boleh menyembunyikan rute bocor.
    if msg.contains("levelMeterChanged")
        && !msg.contains("outputDevices")
        && !msg.contains("\"result\"")
    {
        return Msg::Ignore;
    }
    let Ok(v) = serde_json::from_str::<Value>(msg) else {
        return Msg::Ignore;
    };
    // Jawaban `getOutputDevices` (id 1) ada di `result`, event `outputDevicesChanged` di `params`.
    // Setelah pesan dikenali, bentuk apa pun yang salah = tidak terbaca, supaya
    // headset lama tidak bertahan.
    let id = v.get("id").and_then(Value::as_u64);
    if id == Some(2) {
        return Msg::Channels(parse_channels(v.get("result")));
    }
    let method = v.get("method").and_then(Value::as_str);
    if matches!(
        method,
        Some("channelChanged" | "channelsChanged" | "mixesChanged" | "mixChanged")
    ) {
        return Msg::Refresh;
    }
    let d = if id == Some(1) {
        v.get("result")
    } else if method == Some("outputDevicesChanged") {
        v.get("params")
    } else {
        return Msg::Ignore;
    };
    let Some(d) = d else {
        return Msg::Devices(None);
    };
    let id = d
        .get("mainOutput")
        .and_then(|m| m.get("outputDeviceId"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty());
    Msg::Devices(id.map(|id| {
        let dev = d
            .get("outputDevices")
            .and_then(Value::as_array)
            .and_then(|a| {
                a.iter()
                    .find(|x| x.get("id").and_then(Value::as_str) == Some(id))
            });
        Listen {
            id: id.to_string(),
            name: dev
                .and_then(|x| x.get("name")?.as_str())
                .map(str::to_string),
            mix: dev
                .and_then(|x| x.get("outputs")?.as_array())
                .and_then(|o| {
                    o.iter()
                        .filter_map(|x| x.get("mixId")?.as_str())
                        .find(|m| !m.is_empty())
                })
                .map(str::to_string),
        }
    }))
}

/// `result` dari `getChannels` -> channel. Channel yang bentuknya salah (tanpa nama) dilewati;
/// `mixes` yang salah jadi `None` supaya rute channel itu tidak dianggap aman.
fn parse_channels(result: Option<&Value>) -> Option<Vec<Chan>> {
    let list = result?.get("channels")?.as_array()?;
    Some(
        list.iter()
            .filter_map(|c| {
                Some(Chan {
                    name: c.get("name")?.as_str()?.to_string(),
                    software: c.get("type").and_then(Value::as_str) == Some("Software"),
                    mixes: c.get("mixes").and_then(Value::as_array).and_then(|m| {
                        m.iter()
                            .map(|x| {
                                // Tanpa `isMuted` boolean dihitung menyala (condong ke bocor).
                                let muted = x.get("isMuted").and_then(Value::as_bool) == Some(true);
                                Some((x.get("id")?.as_str()?.to_string(), muted))
                            })
                            .collect()
                    }),
                })
            })
            .collect(),
    )
}

/// Murni: apakah channel Zov menyala di mix selain `listened`? Channel Zov = channel Software yang
/// `output` (nama device Windows) berawalan `<nama channel> (`.
/// Batas: nama device Windows = `<nama channel> (Elgato Virtual Audio)`; Wave Link tidak
/// memberi id device per channel. Pasangan yang tidak mengikuti pola itu = tidak terbaca.
pub fn route(chans: Option<&[Chan]>, output: &str, listened: Option<&str>) -> Route {
    let Some(chans) = chans else {
        return Route::Unreadable("daftar channel tidak terbaca");
    };
    let hit: Vec<&Chan> = chans
        .iter()
        .filter(|c| {
            c.software
                && !c.name.is_empty()
                && output
                    .strip_prefix(c.name.as_str())
                    .is_some_and(|r| r.starts_with(" ("))
        })
        .collect();
    let [c] = hit.as_slice() else {
        return Route::Unreadable(if hit.is_empty() {
            "tidak ada channel yang cocok dengan output"
        } else {
            "lebih dari satu channel cocok dengan output"
        });
    };
    let Some(mixes) = &c.mixes else {
        return Route::Unreadable("mixes channel tidak terbaca");
    };
    let Some(listened) = listened else {
        return Route::Unreadable("mix yang didengar tidak diketahui");
    };
    match mixes.iter().find(|(id, muted)| !muted && id != listened) {
        Some((id, _)) => Route::Leak(c.name.clone(), id.clone()),
        None => Route::Safe(c.name.clone()),
    }
}

/// Id yang didengar ada di daftar `headset` = headset, selain itu speaker.
/// Tidak terbaca atau id kosong = `Unknown`.
pub fn classify(listen: Option<&Listen>, headset: &[String]) -> Output {
    match listen {
        Some(l) if !l.id.is_empty() => {
            if headset.contains(&l.id) {
                Output::Headset
            } else {
                Output::Speaker
            }
        }
        _ => Output::Unknown,
    }
}

/// Teks tidak tepercaya untuk dicetak: buang karakter kontrol, potong ke 128 karakter.
pub fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_SHOWN)
        .collect()
}

/// Port dari `ws-info.json`; berkas hilang, kebesaran, atau rusak = `None`.
fn read_port() -> Option<u16> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let file = std::fs::File::open(std::path::Path::new(&base).join(INFO_PATH)).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_INFO as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_INFO {
        return None;
    }
    parse_port(std::str::from_utf8(&bytes).ok()?)
}

/// Satu sambungan sampai putus atau gagal. Selalu kembali (tidak pernah sukses).
fn session(port: u16, headset: &[String], output: Option<&str>, shared: &Shared) {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else {
        return;
    };
    if stream.set_read_timeout(Some(READ_TIMEOUT)).is_err()
        || stream.set_write_timeout(Some(READ_TIMEOUT)).is_err()
    {
        return;
    }
    let Ok(uri) = format!("ws://{addr}").parse::<Uri>() else {
        return;
    };
    let req = ClientRequestBuilder::new(uri).with_header("Origin", "streamdeck://");
    let cfg = WebSocketConfig::default()
        .max_message_size(Some(MAX_MSG))
        .max_frame_size(Some(MAX_MSG));
    let Ok((mut ws, _)) = client_with_config(req, stream, Some(cfg)) else {
        return;
    };
    // Hanya method baca (Zov tidak pernah mengubah Wave Link): jangan tambah method yang mengubah Wave Link.
    let ask = |id: u32, method: &str| -> Message {
        let q = json!({"id": id, "jsonrpc": "2.0", "method": method, "params": null});
        Message::Text(q.to_string().into())
    };
    if ws.send(ask(1, "getOutputDevices")).is_err() {
        return;
    }
    // `getChannels` hanya ditanya kalau `output` diisi (cek rute).
    if output.is_some() && ws.send(ask(2, "getChannels")).is_err() {
        return;
    }
    let mut last: Option<(String, Output)> = None;
    let mut listen: Option<Listen> = None;
    let mut chans: Option<Vec<Chan>> = None;
    let mut last_route: Option<String> = None;
    let mut asked = Instant::now();
    let mut pending = false;
    // Wave Link boleh diam lama (event level hanya saat ada suara). Diam `READ_TIMEOUT` = tanya
    // daftar output; kalau pertanyaan itu pun tidak dijawab dalam `READ_TIMEOUT`, Wave Link macet
    // walau soket masih terbuka: sambung ulang, status output jadi tidak terbaca.
    let mut probing = false;
    let mut probed_at = Instant::now();
    loop {
        let m = match ws.read() {
            Ok(Message::Text(t)) => {
                probing = false;
                SILENT.store(false, std::sync::atomic::Ordering::Relaxed);
                parse(t.as_str())
            }
            Ok(Message::Close(_)) => return,
            // Ping/biner tidak dihitung jawaban: pertanyaan yang tidak dijawab tetap berarti macet.
            Ok(_) => {
                if probing && probed_at.elapsed() >= READ_TIMEOUT {
                    return;
                }
                continue;
            }
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if probing {
                    if !SILENT.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        eprintln!("Wave Link: tidak menjawab, sambung ulang");
                    }
                    return;
                }
                probing = true;
                probed_at = Instant::now();
                if ws.send(ask(1, "getOutputDevices")).is_err() {
                    return;
                }
                continue;
            }
            Err(_) => return,
        };
        // Perubahan output, channel, atau mix: tanya channel lagi (kecuali ini jawabannya), paling
        // sering tiap REASK_MIN; event yang tertahan dikirim di pesan berikutnya. Jaring pengaman:
        // tanya juga tiap RECHECK, kalau ada event yang namanya tidak kita kenal.
        // `levelMeterChanged` (~20/s) membuat cek waktu ini jalan terus.
        pending |= !matches!(m, Msg::Channels(_) | Msg::Ignore);
        let since = asked.elapsed();
        if output.is_some() && ((pending && since >= REASK_MIN) || since >= RECHECK) {
            pending = false;
            if ws.send(ask(2, "getChannels")).is_err() {
                return;
            }
            asked = Instant::now();
        }
        match m {
            Msg::Ignore => continue,
            Msg::Devices(l) => {
                listen = l;
                let kind = classify(listen.as_ref(), headset);
                set_output(shared, kind);
                let id = listen.as_ref().map(|l| l.id.clone()).unwrap_or_default();
                if last.as_ref() != Some(&(id.clone(), kind)) {
                    if let (Some(l), Some(word)) = (
                        &listen,
                        match kind {
                            Output::Headset => Some("headset"),
                            Output::Speaker => Some("speaker"),
                            Output::Unknown => None,
                        },
                    ) {
                        println!(
                            "Wave Link: output {} = {word} (id {})",
                            clean(l.name.as_deref().unwrap_or("?")),
                            clean(&l.id)
                        );
                    }
                    last = Some((id, kind));
                }
            }
            Msg::Channels(c) => chans = c,
            Msg::Refresh => {}
        }
        let Some(output) = output else {
            continue;
        };
        let r = route(
            chans.as_deref(),
            output,
            listen.as_ref().and_then(|l| l.mix.as_deref()),
        );
        let line = r.line();
        if last_route.as_ref() != Some(&line) {
            println!("{line}");
            last_route = Some(line);
        }
    }
}

/// Loop probe: tidak pernah kembali. Selama belum tersambung, output = `Unknown` dan rute = tidak terbaca.
pub fn run(headset: &[String], output: Option<&str>, shared: &Shared) {
    loop {
        if let Some(port) = read_port() {
            session(port, headset, output, shared);
        }
        set_output(shared, Output::Unknown);
        std::thread::sleep(RETRY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HP: &str = "{0.0.0.00000000}.{0fea137b-e342-4118-979f-6fc875147960}";
    const SP: &str = "{0.0.0.00000000}.{86d3591d-6122-4ff1-9087-1950314ee8f9}";

    fn devices(main: &str) -> String {
        format!(
            r#"{{"mainOutput":{{"outputDeviceId":"{main}","outputId":"{main}"}},"outputDevices":[
            {{"deviceType":"thirdParty","id":"{SP}","name":"Speakers (3- High Definition Audio Device)","outputs":[{{"id":"{SP}","isMuted":false,"level":1,"mixId":""}}]}},
            {{"deviceType":"thirdParty","id":"{HP}","name":"Speakers (USB Audio Device)","outputs":[{{"id":"{HP}","isMuted":false,"level":0.98,"mixId":"PCM_IN_01_V_00_SD1"}}]}}]}}"#
        )
    }

    fn reply(main: &str) -> String {
        format!(r#"{{"id":1,"jsonrpc":"2.0","result":{}}}"#, devices(main))
    }

    fn event(main: &str) -> String {
        format!(
            r#"{{"jsonrpc":"2.0","method":"outputDevicesChanged","params":{}}}"#,
            devices(main)
        )
    }

    fn hp() -> Vec<String> {
        vec![HP.to_string()]
    }

    fn out(msg: &str, headset: &[String]) -> Output {
        match parse(msg) {
            Msg::Devices(l) => classify(l.as_ref(), headset),
            other => panic!("harus daftar output: {other:?} untuk {msg}"),
        }
    }

    #[test]
    fn ws_info_valid_dan_rusak() {
        assert_eq!(parse_port(r#"{"port": 62170}"#), Some(62170));
        assert_eq!(parse_port(r#"{"port": 1}"#), Some(1));
        assert_eq!(parse_port(r#"{"port": 65535}"#), Some(65535));
        for bad in [
            r#"{"port": 0}"#,
            r#"{"port": 65536}"#,
            r#"{"port": -1}"#,
            r#"{"port": "62170"}"#,
            r#"{"port": 6.5}"#,
            r#"{}"#,
            "[]",
            "bukan json",
            "",
        ] {
            assert_eq!(parse_port(bad), None, "{bad}");
        }
    }

    #[test]
    fn jawaban_dan_event_headset_atau_speaker() {
        for f in [reply, event] {
            assert_eq!(out(&f(HP), &hp()), Output::Headset);
            assert_eq!(out(&f(SP), &hp()), Output::Speaker);
            // Daftar headset kosong: tidak ada yang dikenali sebagai headset.
            assert_eq!(out(&f(HP), &[]), Output::Speaker);
            // Dua id; yang cocok persis (huruf besar/kecil dibedakan).
            let two = vec!["lain".to_string(), HP.to_string()];
            assert_eq!(out(&f(HP), &two), Output::Headset);
            assert_eq!(out(&f(&HP.to_uppercase()), &hp()), Output::Speaker);
        }
    }

    #[test]
    fn nama_diambil_dari_daftar() {
        let Msg::Devices(Some(l)) = parse(&reply(HP)) else {
            panic!("harus terbaca");
        };
        assert_eq!(l.id, HP);
        assert_eq!(l.name.as_deref(), Some("Speakers (USB Audio Device)"));
        // Id tidak ada di daftar: nama `None`, tetap terbaca.
        let Msg::Devices(Some(l)) = parse(&reply("{x}")) else {
            panic!("harus terbaca");
        };
        assert_eq!((l.id.as_str(), l.name), ("{x}", None));
    }

    #[test]
    fn level_meter_dibuang() {
        let m = format!(
            r#"{{"method":"levelMeterChanged","params":{}}}"#,
            devices(HP)
        );
        assert_eq!(parse(&m), Msg::Ignore);
        // Substring cukup: dibuang walau bentuknya lain.
        assert_eq!(parse(r#"{"x":"levelMeterChanged"}"#), Msg::Ignore);
        // Nama device memuat teks itu: daftar output tetap terbaca.
        let m = reply(HP).replace("USB Audio", "levelMeterChanged");
        assert!(matches!(parse(&m), Msg::Devices(Some(_))));
    }

    #[test]
    fn pesan_lain_diabaikan() {
        for s in [
            r#"{"jsonrpc":"2.0","method":"outputDeviceChanged","params":{"outputDeviceId":"a"}}"#,
            r#"{"id":3,"jsonrpc":"2.0","result":{"mixes":[]}}"#,
            "bukan json",
            "[]",
            "null",
            "",
        ] {
            assert_eq!(parse(s), Msg::Ignore, "{s}");
        }
        assert_eq!(parse(&"[".repeat(100_000)), Msg::Ignore);
    }

    #[test]
    fn tidak_terbaca_jadi_unknown() {
        for s in [
            r#"{"method":"outputDevicesChanged"}"#,
            r#"{"method":"outputDevicesChanged","params":{}}"#,
            r#"{"method":"outputDevicesChanged","params":5}"#,
            r#"{"id":1,"jsonrpc":"2.0","error":{"code":-32601,"message":"x"}}"#,
            r#"{"id":1,"result":{}}"#,
            r#"{"id":1,"result":{"outputDevices":[]}}"#,
            r#"{"id":1,"result":{"mainOutput":{}}}"#,
            r#"{"id":1,"result":{"mainOutput":{"outputDeviceId":5}}}"#,
            r#"{"id":1,"result":{"mainOutput":{"outputDeviceId":""}}}"#,
            r#"{"id":1,"result":{"mainOutput":null}}"#,
            r#"{"id":1,"result":{"mainOutput":"x"}}"#,
            r#"{"method":"outputDevicesChanged","params":{"mainOutput":{"outputDeviceId":null}}}"#,
        ] {
            assert_eq!(out(s, &hp()), Output::Unknown, "{s}");
        }
        assert_eq!(classify(None, &hp()), Output::Unknown);
        // Id kosong di daftar headset tidak pernah cocok jadi Headset.
        let l = Listen {
            id: String::new(),
            name: None,
            mix: None,
        };
        assert_eq!(classify(Some(&l), &[String::new()]), Output::Unknown);
    }

    #[test]
    fn nama_bukan_teks_tidak_merusak_id() {
        let s = format!(
            r#"{{"id":1,"result":{{"mainOutput":{{"outputDeviceId":"{HP}"}},"outputDevices":[{{"id":"{HP}","name":7}},5,null]}}}}"#
        );
        let Msg::Devices(Some(l)) = parse(&s) else {
            panic!("harus terbaca");
        };
        assert_eq!((l.id.as_str(), l.name), (HP, None));
    }

    const PERSONAL: &str = "PCM_IN_01_V_00_SD1";
    const STREAM: &str = "PCM_IN_02_V_00_SD1";
    const DEV: &str = "Zov (Elgato Virtual Audio)";

    fn chan(name: &str, kind: &str, mixes: &str) -> String {
        format!(
            r#"{{"id":"PCM_OUT_00_V_00_SD1","name":"{name}","type":"{kind}","isMuted":false,"level":1,
            "image":{{"imgData":"data:image/png;base64,AAAA"}},"apps":[{{"id":"zov","name":"Zov"}}],"mixes":{mixes}}}"#
        )
    }

    fn mix(id: &str, muted: bool) -> String {
        format!(r#"{{"id":"{id}","level":1,"isMuted":{muted}}}"#)
    }

    fn channels(list: &[String]) -> String {
        format!(
            r#"{{"id":2,"jsonrpc":"2.0","result":{{"channels":[{}]}}}}"#,
            list.join(",")
        )
    }

    fn route_of(msg: &str, listened: Option<&str>) -> Route {
        match parse(msg) {
            Msg::Channels(c) => route(c.as_deref(), DEV, listened),
            other => panic!("harus jawaban channel: {other:?}"),
        }
    }

    fn zov(mixes: &[String]) -> String {
        chan("Zov", "Software", &format!("[{}]", mixes.join(",")))
    }

    #[test]
    fn mix_didengar_dari_output_device_utama() {
        let Msg::Devices(Some(l)) = parse(&reply(HP)) else {
            panic!("harus terbaca");
        };
        assert_eq!(l.mix.as_deref(), Some(PERSONAL));
        // Device utama tanpa mix (speaker lain): mix tidak diketahui.
        let Msg::Devices(Some(l)) = parse(&reply(SP)) else {
            panic!("harus terbaca");
        };
        assert_eq!(l.mix, None);
        // Event membawa bentuk yang sama.
        let Msg::Devices(Some(l)) = parse(&event(HP)) else {
            panic!("harus terbaca");
        };
        assert_eq!(l.mix.as_deref(), Some(PERSONAL));
        // `outputs` rusak: id tetap terbaca, mix None.
        let s = format!(
            r#"{{"id":1,"result":{{"mainOutput":{{"outputDeviceId":"{HP}"}},"outputDevices":[{{"id":"{HP}","outputs":[5,{{"mixId":7}},{{"mixId":""}}]}}]}}}}"#
        );
        let Msg::Devices(Some(l)) = parse(&s) else {
            panic!("harus terbaca");
        };
        assert_eq!((l.id.as_str(), l.mix), (HP, None));
    }

    #[test]
    fn channel_aman() {
        let m = channels(&[chan("Mic", "Hardware", "[]"), zov(&[mix(PERSONAL, false)])]);
        let r = route_of(&m, Some(PERSONAL));
        assert_eq!(r, Route::Safe("Zov".into()));
        assert_eq!(r.line(), "Wave Link: channel Zov aman");
        // Tanpa mix sama sekali juga aman.
        assert_eq!(
            route_of(&channels(&[zov(&[])]), Some(PERSONAL)),
            Route::Safe("Zov".into())
        );
    }

    #[test]
    fn channel_bocor_ke_mix_lain() {
        let m = channels(&[zov(&[mix(PERSONAL, false), mix(STREAM, false)])]);
        let r = route_of(&m, Some(PERSONAL));
        assert_eq!(r, Route::Leak("Zov".into(), STREAM.into()));
        assert_eq!(
            r.line(),
            format!("Wave Link: channel Zov juga nyala di mix {STREAM}")
        );
        // Tanpa `isMuted` dihitung menyala.
        let m = channels(&[chan(
            "Zov",
            "Software",
            &format!(r#"[{{"id":"{STREAM}"}}]"#),
        )]);
        assert_eq!(
            route_of(&m, Some(PERSONAL)),
            Route::Leak("Zov".into(), STREAM.into())
        );
        // Mix yang didengar lain: Personal Mix jadi yang bocor.
        let m = channels(&[zov(&[mix(PERSONAL, false)])]);
        assert_eq!(
            route_of(&m, Some(STREAM)),
            Route::Leak("Zov".into(), PERSONAL.into())
        );
    }

    #[test]
    fn mix_lain_dibisukan_aman() {
        let m = channels(&[zov(&[mix(PERSONAL, false), mix(STREAM, true)])]);
        assert_eq!(route_of(&m, Some(PERSONAL)), Route::Safe("Zov".into()));
    }

    #[test]
    fn channel_tidak_ada_atau_ganda_tidak_terbaca() {
        let ok = [mix(PERSONAL, false)];
        for (list, why) in [
            (vec![], "tidak ada channel yang cocok dengan output"),
            (
                vec![chan("Mic", "Hardware", "[]")],
                "tidak ada channel yang cocok dengan output",
            ),
            // Awalan harus persis `<nama> (`.
            (
                vec![chan("Zo", "Software", "[]")],
                "tidak ada channel yang cocok dengan output",
            ),
            (
                vec![chan("Zov Lain", "Software", "[]")],
                "tidak ada channel yang cocok dengan output",
            ),
            // Channel Hardware sewarna nama tidak dihitung.
            (
                vec![chan("Zov", "Hardware", "[]")],
                "tidak ada channel yang cocok dengan output",
            ),
            (
                vec![zov(&ok), zov(&[mix(STREAM, false)])],
                "lebih dari satu channel cocok dengan output",
            ),
        ] {
            let r = route_of(&channels(&list), Some(PERSONAL));
            assert_eq!(r, Route::Unreadable(why));
        }
        // Hardware bernama sama + satu Software = tepat satu cocok.
        let m = channels(&[chan("Zov", "Hardware", "[]"), zov(&[mix(PERSONAL, false)])]);
        assert_eq!(route_of(&m, Some(PERSONAL)), Route::Safe("Zov".into()));
        assert_eq!(
            Route::Unreadable("x").line(),
            "Wave Link: rute tidak terbaca (x)"
        );
    }

    #[test]
    fn bentuk_salah_tidak_terbaca() {
        for s in [
            r#"{"id":2,"result":{"channels":5}}"#,
            r#"{"id":2,"result":{"channels":null}}"#,
            r#"{"id":2,"result":{}}"#,
            r#"{"id":2,"result":5}"#,
            r#"{"id":2}"#,
            r#"{"id":2,"jsonrpc":"2.0","error":{"code":-32601,"message":"x"}}"#,
        ] {
            assert_eq!(parse(s), Msg::Channels(None), "{s}");
            assert_eq!(
                route_of(s, Some(PERSONAL)),
                Route::Unreadable("daftar channel tidak terbaca")
            );
        }
        let why = "mixes channel tidak terbaca";
        for mixes in [
            "5".to_string(),
            "null".to_string(),
            r#"[{"id":7}]"#.to_string(),
            r#"[5]"#.to_string(),
            format!("[{},{{}}]", mix(PERSONAL, false)),
        ] {
            let m = channels(&[chan("Zov", "Software", &mixes)]);
            assert_eq!(
                route_of(&m, Some(PERSONAL)),
                Route::Unreadable(why),
                "{mixes}"
            );
        }
        // Channel tanpa nama dilewati; yang lain tetap terbaca.
        let m = format!(
            r#"{{"id":2,"result":{{"channels":[5,null,{{"type":"Software"}},{}]}}}}"#,
            zov(&[mix(PERSONAL, false)])
        );
        assert_eq!(route_of(&m, Some(PERSONAL)), Route::Safe("Zov".into()));
    }

    #[test]
    fn mix_didengar_tidak_diketahui() {
        let m = channels(&[zov(&[mix(PERSONAL, false), mix(STREAM, false)])]);
        assert_eq!(
            route_of(&m, None),
            Route::Unreadable("mix yang didengar tidak diketahui")
        );
        assert!(matches!(
            route(None, DEV, Some(PERSONAL)),
            Route::Unreadable(_)
        ));
    }

    #[test]
    fn pesan_besar_dengan_img_data() {
        // ±600 KB: base64 per channel seperti jawaban nyata.
        let img = "A".repeat(20_000);
        let list: Vec<String> = (0..30)
            .map(|i| {
                format!(
                    r#"{{"id":"c{i}","name":"App {i}","type":"Software","image":{{"imgData":"{img}"}},"mixes":[{}]}}"#,
                    mix(PERSONAL, false)
                )
            })
            .chain([zov(&[mix(PERSONAL, false), mix(STREAM, false)])])
            .collect();
        let m = channels(&list);
        assert!(m.len() > 500_000 && m.len() < MAX_MSG);
        assert_eq!(
            route_of(&m, Some(PERSONAL)),
            Route::Leak("Zov".into(), STREAM.into())
        );
    }

    #[test]
    fn event_channel_dan_mix_minta_tanya_ulang() {
        for method in [
            "channelChanged",
            "channelsChanged",
            "mixesChanged",
            "mixChanged",
        ] {
            for params in ["{}", "5", "null", r#"{"id":"x","mixes":"rusak"}"#] {
                let s = format!(r#"{{"jsonrpc":"2.0","method":"{method}","params":{params}}}"#);
                assert_eq!(parse(&s), Msg::Refresh, "{s}");
            }
            let s = format!(r#"{{"jsonrpc":"2.0","method":"{method}"}}"#);
            assert_eq!(parse(&s), Msg::Refresh, "{s}");
        }
        // Event lain tetap diabaikan.
        assert_eq!(
            parse(r#"{"method":"inputDevicesChanged","params":{}}"#),
            Msg::Ignore
        );
    }

    #[test]
    fn jawaban_channel_tidak_dibuang_filter_level_meter() {
        let m = channels(&[
            chan("levelMeterChanged", "Hardware", "[]"),
            zov(&[mix(PERSONAL, false), mix(STREAM, false)]),
        ]);
        assert_eq!(
            route_of(&m, Some(PERSONAL)),
            Route::Leak("Zov".into(), STREAM.into())
        );
    }

    #[test]
    fn baris_log_membersihkan_teks_soket() {
        let r = Route::Leak("A\u{7}\nB".into(), "m\u{1b}[31m".into());
        assert_eq!(r.line(), "Wave Link: channel AB juga nyala di mix m[31m");
    }

    #[test]
    fn cetak_bersih() {
        assert_eq!(clean("a\u{7}b\nc\u{1b}[31m"), "abc[31m");
        assert_eq!(clean(&"x".repeat(500)).chars().count(), 128);
        assert_eq!(clean(&"é".repeat(500)).chars().count(), 128);
        assert_eq!(clean("Speakers (dbE)"), "Speakers (dbE)");
    }
}
