//! UDP antar PC: kirim dan terima suara terkunci, hanya alamat lokal.

use crate::audio::{self, Delay, FRAME, QUEUE, RATE};
use crate::config::{valid_name, Config, Secret};
use crate::hotkey::{key_down, mouse_primary_down, Hold, Hotkeys};
use crate::i18n;
use crate::packet::{Key, Kind, Opened, Opener, Sealer, MAX_DATAGRAM, MAX_PAYLOAD};
use crate::policy::{self, Sink};
use crate::probe::{self, Shared};
use crate::ui;
use cpal::traits::StreamTrait;
use cpal::Stream;
use opus_pure::{Application, OpusDecoder, OpusEncoder};
use rtrb::{Producer, RingBuffer};
use std::error::Error;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// Frame hilang yang ditambal Opus; celah lebih panjang dibiarkan diam.
const MAX_CONCEAL: u64 = 3;
/// Selama pembicara terdengar dalam jeda ini, sesi lain diabaikan.
const HOLD: Duration = Duration::from_millis(500);
/// Windows: datagram lebih besar dari buffer.
const WSAEMSGSIZE: i32 = 10040;
/// Jeda antar sinyal, dan batas waktu PC dianggap hilang.
const BEACON_EVERY: Duration = Duration::from_secs(2);
const PEER_TTL: Duration = Duration::from_secs(6);
/// Daftar penuh = PC baru diabaikan.
const MAX_PEERS: usize = 32;
/// Paket suara diputar kurang dari ini yang lalu = "sedang menerima" di UI.
const RECEIVING_FOR: Duration = Duration::from_millis(400);

/// Sedang mengirim suara (mic terbuka); ditulis thread bicara, dibaca UI.
pub static SENDING: AtomicBool = AtomicBool::new(false);
/// Device `output` dari config: `OUTPUT_UNKNOWN` sampai thread jaringan mengeceknya pertama kali,
/// lalu `OUTPUT_PRESENT`/`OUTPUT_MISSING` tiap sinyal (2 s). Dibaca UI untuk notif guard supaya
/// device tidak dienumerasi dua kali.
pub static OUTPUT_STATE: AtomicU8 = AtomicU8::new(OUTPUT_UNKNOWN);
pub const OUTPUT_UNKNOWN: u8 = 0;
pub const OUTPUT_PRESENT: u8 = 1;
pub const OUTPUT_MISSING: u8 = 2;
/// Speaker di-pause setelah sekian lama tanpa suara masuk (callback audio berhenti), dan
/// dijalankan lagi saat paket suara pertama datang.
const SPEAKER_IDLE: Duration = Duration::from_secs(3);
/// Milidetik sejak start + 1 saat paket suara terakhir diputar; 0 = belum pernah.
static LAST_VOICE: AtomicU64 = AtomicU64::new(0);

fn uptime_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    u64::try_from(START.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX - 1)
}

/// Ada suara masuk yang baru saja diputar.
pub fn receiving() -> bool {
    let last = LAST_VOICE.load(Ordering::Relaxed);
    last != 0 && (uptime_ms() + 1).saturating_sub(last) < RECEIVING_FOR.as_millis() as u64
}

/// Dari mana perintah bicara datang; menentukan apa arti "masih ditahan".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// Hotkey dengan kode VK ini.
    Tombol(u32),
    /// Widget taskbar atau icon tray.
    Pointer,
}

/// Perintah dari thread UI ke thread bicara. `dest` `None` = semua PC.
pub struct Cmd {
    pub dest: Option<String>,
    pub source: Source,
}

/// Sumber masih ditahan. Pointer = flag UI **dan** tombol mouse fisik.
fn source_down(source: Source) -> bool {
    match source {
        Source::Tombol(vk) => key_down(vk),
        Source::Pointer => ui::POINTER_DOWN.load(Ordering::Relaxed) && mouse_primary_down(),
    }
}

/// Hanya loopback, jaringan privat, dan link-local.
pub fn is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_local(IpAddr::V4(v4)),
            None => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
        },
    }
}

/// Jumlah frame yang hilang sebelum `seq`. `None` = paket telat atau dobel, buang.
pub fn missing(last: Option<u64>, seq: u64) -> Option<u64> {
    match last {
        None => Some(0),
        Some(last) if seq > last => Some(seq - last - 1),
        Some(_) => None,
    }
}

fn ms(delay: &Delay) -> u32 {
    delay.load(Ordering::Relaxed) / 1000
}

#[derive(Default, PartialEq, Clone, Copy)]
struct Stats {
    played: u64,
    rejected: u64,
    foreign: u64,
    late: u64,
    busy: u64,
    full: u64,
    paused: u64,
}

fn random_session() -> Result<[u8; 16], Box<dyn Error>> {
    let mut session = [0u8; 16];
    getrandom::getrandom(&mut session).map_err(|e| format!("RNG sistem: {e}"))?;
    Ok(session)
}

/// Kunci hanya dipegang sebentar; thread lain yang panic tidak boleh mematikan yang ini.
pub fn lock(roster: &Mutex<Roster>) -> MutexGuard<'_, Roster> {
    roster.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Jalankan `f` sampai berhasil. Dengan `retry` (start ulang setelah settings), gagal diulang
/// sampai 5 s karena proses lama mungkin belum melepas port atau hotkey.
fn retrying<T, E>(retry: bool, mut f: impl FnMut() -> Result<T, E>) -> Result<T, E> {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        match f() {
            Err(_) if retry && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(200))
            }
            r => return r,
        }
    }
}

/// Satu soket di port config: terima suara (putar) dan sinyal (daftar PC), kirim sinyal tiap 2 s.
/// Berjalan sampai dihentikan. `own` = sesi sinyal kita, sama dengan yang dipakai `Roster::new`.
pub fn serve(
    cfg: &Config,
    roster: &Mutex<Roster>,
    own: [u8; 16],
    status: &Shared,
    retry: bool,
) -> Result<(), Box<dyn Error>> {
    let sock = retrying(retry, || UdpSocket::bind((Ipv4Addr::UNSPECIFIED, cfg.port)))?;
    sock.set_broadcast(true)?;
    let out_delay = Delay::default();
    let broken = Arc::new(AtomicBool::new(false));
    // Output yang sedang terbuka; `None` di `open` = bisu. `cur` = sink yang berhasil dibuka.
    let mut open: Out = None;
    let mut cur: Option<Sink> = None;
    let mut open_failed = false;
    let mut opener = Opener::new(&cfg.key);
    let mut sealer = Sealer::new(&cfg.key, own);
    let mut decoder = OpusDecoder::new(RATE as i32, 1)?;
    let mut targets: Vec<SocketAddr> = vec![(Ipv4Addr::BROADCAST, cfg.port).into()];
    targets.extend(cfg.ips.iter().map(|(_, a)| *a));
    let mut warned = vec![false; targets.len()];
    println!(
        "{} mendengarkan dan mencari PC lain di port {}",
        cfg.name, cfg.port
    );
    // Status dari probe OBS dan Wave Link.
    let mut shown_percent = volume_line(cfg, &probe::read(status), None);

    // +1 supaya datagram kebesaran tetap ditolak oleh `open`, bukan terpotong diam-diam.
    let mut buf = [0u8; MAX_DATAGRAM + 1];
    let mut payload = Vec::with_capacity(MAX_DATAGRAM);
    let mut out = Vec::with_capacity(MAX_DATAGRAM);
    let mut pcm = [0f32; FRAME];
    let mut speaker: Option<([u8; 16], u64, Instant)> = None;
    let mut stats = Stats::default();
    let mut shown = stats;
    let mut last_print = Instant::now();
    let mut next = Instant::now();
    // Speaker sedang jalan (callback aktif) dan kapan suara terakhir diputar.
    let mut playing = false;
    let mut last_voice = Instant::now();

    loop {
        let now = Instant::now();
        if now >= next {
            let kind = if crate::pause::paused() {
                Kind::BeaconPaused
            } else {
                Kind::Beacon
            };
            sealer
                .seal(kind, cfg.name.as_bytes(), &mut out)
                .map_err(|e| format!("gagal mengunci sinyal: {e:?}"))?;
            for (t, warned) in targets.iter().zip(warned.iter_mut()) {
                // Satu tujuan gagal (mis. broadcast ditolak) tidak menghentikan yang lain.
                if let Err(e) = sock.send_to(&out, t) {
                    if !*warned {
                        *warned = true;
                        eprintln!("gagal kirim sinyal ke {t}: {e}");
                    }
                }
            }
            // Batas: paket yang sama ke semua tujuan; duplikat di penerima dibuang sebagai ulangan.
            next = now + BEACON_EVERY;
            // Output dihitung ulang tiap tik: device bisa hilang atau muncul, status bisa berubah.
            let found = cfg.output.as_deref().is_some_and(audio::output_exists);
            OUTPUT_STATE.store(
                if found {
                    OUTPUT_PRESENT
                } else {
                    OUTPUT_MISSING
                },
                Ordering::Relaxed,
            );
            let want = policy::sink(cfg.output.as_deref(), found, probe::read(status).streaming);
            let was_broken = broken.swap(false, Ordering::Relaxed);
            if cur != Some(want) || was_broken {
                open = None; // tutup dulu (tidak ada stream lama yang tertinggal)
                match open_out(cfg, want, &out_delay, &broken) {
                    Ok(o) => {
                        open = o;
                        // `open_out` menjalankan stream; kalau diam, di-pause di bawah.
                        playing = open.is_some();
                        open_failed = false;
                        if cur != Some(want) {
                            println!("{}", sink_line(cfg, want));
                        }
                        cur = Some(want);
                    }
                    Err(e) => {
                        // Bukan galat fatal: dicoba lagi di tik berikutnya.
                        cur = None;
                        if !open_failed {
                            eprintln!("output gagal dibuka, dicoba lagi: {e}");
                        }
                        open_failed = true;
                    }
                }
            }
            if playing && last_voice.elapsed() >= SPEAKER_IDLE {
                if let Some((s, _)) = open.as_ref() {
                    // Gagal pause = biarkan jalan; dicoba lagi di sinyal berikutnya.
                    playing = s.pause().is_err();
                }
            }
            let gone = lock(roster).expire(now);
            for name in gone {
                println!("hilang: {name}");
            }
        }
        // Tidur sampai paket datang atau sinyal berikutnya; tidak ada loop sibuk.
        let wait = next
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1));
        sock.set_read_timeout(Some(wait))?;
        match sock.recv_from(&mut buf) {
            Ok((n, from)) => {
                if !is_local(from.ip()) {
                    stats.foreign += 1;
                    continue;
                }
                let datagram = buf.get(..n).unwrap_or_default();
                let Ok(opened) = opener.open(datagram, &mut payload) else {
                    stats.rejected += 1;
                    continue;
                };
                let now = Instant::now();
                if matches!(opened.kind, Kind::Beacon | Kind::BeaconPaused) {
                    let new = lock(roster).receive(&opened, &payload, from, now);
                    if let Some((name, addr)) = new {
                        println!("muncul: {name} {addr}");
                    }
                    continue;
                }
                // Pause: suara sah dibuang sebelum decode.
                if crate::pause::paused() {
                    stats.paused += 1;
                    continue;
                }
                let last = match speaker {
                    Some((session, last, _)) if session == opened.session => Some(last),
                    Some((_, _, heard)) if now - heard < HOLD => {
                        stats.busy += 1;
                        continue;
                    }
                    _ => {
                        decoder.reset_state()?;
                        None
                    }
                };
                let Some(gap) = missing(last, opened.seq) else {
                    stats.late += 1;
                    continue;
                };
                speaker = Some((opened.session, opened.seq, now));
                let st = probe::read(status);
                let gain = f32::from(volume_line(cfg, &st, Some(&mut shown_percent))) / 100.0;
                // Status bisa berubah di antara tik (mis. live baru mulai saat output = default):
                // kalau output yang terbuka bukan lagi yang benar, jangan putar apa pun.
                let fits = cur
                    == Some(policy::sink(
                        cfg.output.as_deref(),
                        cur == Some(policy::Sink::Named),
                        st.streaming,
                    ));
                if fits && !playing {
                    if let Some((s, _)) = open.as_ref() {
                        playing = s.play().is_ok();
                    }
                }
                last_voice = now;
                let mut tx = open.as_mut().filter(|_| fits).map(|(_, tx)| tx);
                for _ in 0..gap.min(MAX_CONCEAL) {
                    play(
                        &mut decoder,
                        &[],
                        &mut pcm,
                        gain,
                        tx.as_deref_mut(),
                        &mut stats,
                    );
                }
                play(&mut decoder, &payload, &mut pcm, gain, tx, &mut stats);
                LAST_VOICE.store(uptime_ms() + 1, Ordering::Relaxed);
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            // Windows melaporkan tujuan sinyal unicast yang mati lewat galat ini; bukan paket, abaikan.
            Err(e) if e.kind() == ErrorKind::ConnectionReset => {}
            Err(e) if e.raw_os_error() == Some(WSAEMSGSIZE) => stats.rejected += 1,
            Err(e) => return Err(e.into()),
        }

        if stats_due(&shown, &stats, last_print.elapsed()) {
            let queued = open
                .as_ref()
                .map_or(0, |(_, tx)| (QUEUE - tx.slots()) * 1000 / RATE as usize);
            println!(
                "diputar {}, ditolak {}, bukan lokal {}, telat {}, sibuk {}, penuh {}, pause {} | antrean {queued} ms, output {} ms",
                stats.played, stats.rejected, stats.foreign, stats.late, stats.busy, stats.full, stats.paused,
                ms(&out_delay)
            );
            shown = stats;
            last_print = Instant::now();
        }
    }
}

/// Baris statistik perlu dicetak? Paling sering tiap 1 s kalau suara yang sah berubah; kalau yang
/// berubah hanya `ditolak`/`bukan lokal` (bisa dibuat siapa pun di LAN tanpa kunci), paling sering
/// tiap 60 s, supaya paket sampah tidak memenuhi `zov.log`.
fn stats_due(shown: &Stats, now: &Stats, since: Duration) -> bool {
    if shown == now {
        return false;
    }
    let voice = |s: &Stats| (s.played, s.late, s.busy, s.full, s.paused);
    let min = if voice(shown) != voice(now) { 1 } else { 60 };
    since >= Duration::from_secs(min)
}

/// Stream output beserta ujung tulis antreannya; `None` = bisu.
type Out = Option<(Stream, Producer<f32>)>;

/// Buka output sesuai `want`; `Sink::None` = tidak membuka apa pun. Antrean baru tiap buka.
fn open_out(
    cfg: &Config,
    want: Sink,
    delay: &Delay,
    broken: &Arc<AtomicBool>,
) -> Result<Out, Box<dyn Error>> {
    let name = match want {
        Sink::Named => cfg.output.as_deref(),
        Sink::Default => None,
        Sink::None => return Ok(None),
    };
    let (tx, rx) = RingBuffer::new(QUEUE);
    let stream = audio::open_speaker(rx, delay.clone(), broken.clone(), name)?;
    Ok(Some((stream, tx)))
}

/// Satu baris saat sink berubah. Nama device dari config (sudah divalidasi, tanpa karakter kontrol).
fn sink_line(cfg: &Config, want: Sink) -> String {
    let n = cfg.output.as_deref().unwrap_or_default();
    match want {
        Sink::Named => format!("output: {n}"),
        Sink::Default if n.is_empty() => "output: default (output tidak diatur)".to_string(),
        Sink::Default => format!("output: default ({n} tidak ditemukan, tidak live/recording)"),
        Sink::None => format!("output: tidak ada, intercom bisu ({n} tidak ditemukan)"),
    }
}

/// Hitung persen volume dari status; cetak satu baris kalau berubah dari `last`
/// (`None` = cetak selalu, untuk baris awal).
fn volume_line(cfg: &Config, st: &policy::Status, last: Option<&mut u8>) -> u8 {
    let percent = policy::volume(st, cfg.volume_normal, cfg.volume_low);
    if last.as_deref() != Some(&percent) {
        let s = match st.streaming {
            Some(true) => "ya",
            Some(false) => "tidak",
            None => "tidak terbaca",
        };
        let o = match st.output {
            policy::Output::Headset => "headset",
            policy::Output::Speaker => "speaker",
            policy::Output::Unknown => "tidak terbaca",
        };
        println!("volume {percent}% (streaming: {s}, output: {o})");
    }
    if let Some(l) = last {
        *l = percent;
    }
    percent
}

/// Decode satu paket (kosong = tambal paket hilang), kalikan `gain` (0.0..=1.0), lalu masukkan
/// ke antrean speaker. Gain 0 = diam, tapi paket tetap dihitung diputar. `tx` `None` (tidak ada
/// output) = paket tetap di-decode supaya decoder tetap sinkron, tapi tidak masuk antrean.
fn play(
    decoder: &mut OpusDecoder,
    packet: &[u8],
    pcm: &mut [f32; FRAME],
    gain: f32,
    tx: Option<&mut Producer<f32>>,
    stats: &mut Stats,
) {
    // Paket rusak dari pengirim sah: buang frame ini saja.
    // Pengirim sah boleh memakai frame lebih pendek; hanya sampel hasil decode yang diputar.
    let Some(pcm) = decoder
        .decode(packet, FRAME, pcm)
        .ok()
        .and_then(|n| pcm.get_mut(..n))
    else {
        stats.rejected += 1;
        return;
    };
    for s in pcm.iter_mut() {
        *s = (*s * gain).clamp(-1.0, 1.0);
    }
    match tx.map(|tx| tx.push_entire_slice(pcm)) {
        Some(Err(_)) => stats.full += 1,
        _ => stats.played += 1,
    }
}

/// Daftar PC yang terdengar lewat sinyal. Murni: waktu selalu datang dari pemanggil.
pub struct Roster {
    own: [u8; 16],
    /// id (session pengirim) -> (nama, alamat sumber, terakhir terdengar, pause).
    peers: Vec<([u8; 16], String, SocketAddr, Instant, bool)>,
}

impl Roster {
    pub fn new(own: [u8; 16]) -> Roster {
        Roster {
            own,
            peers: Vec::with_capacity(MAX_PEERS),
        }
    }

    /// Satu sinyal yang sudah dibuka `Opener` (kunci sudah dicek di sana). Pemeriksaan
    /// alamat, jenis, dan nama terjadi sebelum daftar disentuh.
    /// Mengembalikan (nama, alamat) kalau PC itu baru muncul.
    pub fn receive(
        &mut self,
        opened: &Opened,
        payload: &[u8],
        from: SocketAddr,
        now: Instant,
    ) -> Option<(String, SocketAddr)> {
        let paused = match opened.kind {
            Kind::Beacon => false,
            Kind::BeaconPaused => true,
            Kind::Voice => return None,
        };
        if !is_local(from.ip()) || opened.session == self.own {
            return None;
        }
        let name = std::str::from_utf8(payload)
            .ok()
            .filter(|n| valid_name(n))?;
        if let Some(p) = self.peers.iter_mut().find(|p| p.0 == opened.session) {
            (p.1, p.2, p.3, p.4) = (name.to_string(), from, now, paused);
            return None;
        }
        if self.peers.len() >= MAX_PEERS {
            return None;
        }
        self.peers
            .push((opened.session, name.to_string(), from, now, paused));
        Some((name.to_string(), from))
    }

    /// Salinan (nama, alamat) semua PC yang terdengar, supaya kunci cepat dilepas.
    pub fn heard(&self) -> Vec<(String, SocketAddr)> {
        self.peers.iter().map(|p| (p.1.clone(), p.2)).collect()
    }

    /// Alamat PC yang sinyal terakhirnya pause.
    pub fn paused(&self) -> Vec<SocketAddr> {
        self.peers.iter().filter(|p| p.4).map(|p| p.2).collect()
    }

    /// Buang PC yang sudah lewat `PEER_TTL` tanpa sinyal; kembalikan namanya.
    pub fn expire(&mut self, now: Instant) -> Vec<String> {
        let mut gone = Vec::new();
        self.peers.retain(|p| {
            let alive = now.saturating_duration_since(p.3) < PEER_TTL;
            if !alive {
                gone.push(p.1.clone());
            }
            alive
        });
        gone
    }
}

/// Tujuan satu tombol: `Some(nama)` = semua PC terdengar dengan nama itu (tanpa beda huruf
/// besar/kecil ASCII) ditambah `ip.<nama>`; `None` = semua PC terdengar ditambah semua `ip.*`.
/// Alamat ganda dibuang. Angka kedua = jumlah alamat terdengar berbeda yang cocok
/// (>1 untuk satu nama = nama ganda; PC restart dari alamat sama tidak dihitung dua).
pub fn destinations(
    heard: &[(String, SocketAddr)],
    ips: &[(String, SocketAddr)],
    name: Option<&str>,
) -> (Vec<SocketAddr>, usize) {
    let hit = |n: &str| name.is_none_or(|w| n.eq_ignore_ascii_case(w));
    let mut out: Vec<SocketAddr> = Vec::new();
    let mut matched = 0;
    for (_, a) in heard.iter().filter(|(n, _)| hit(n)) {
        if !out.contains(a) {
            matched += 1;
            out.push(*a);
        }
    }
    for (_, a) in ips.iter().filter(|(n, _)| hit(n)) {
        if !out.contains(a) {
            out.push(*a);
        }
    }
    (out, matched)
}

/// Pengirim suara: satu socket, satu sesi, satu encoder. Dipakai ulang antar tekan
/// supaya nomor urut lanjut dan penerima tidak menolak "sibuk".
pub struct Sender {
    sock: UdpSocket,
    sealer: Sealer,
    encoder: OpusEncoder,
    /// Nama device mic dari config; `None` = mic default.
    mic: Option<String>,
}

impl Sender {
    pub fn new(key: &Key, mic: Option<String>) -> Result<Self, Box<dyn Error>> {
        let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        let sealer = Sealer::new(key, random_session()?);
        let mut encoder = OpusEncoder::new(RATE as i32, 1, Application::Voip)?;
        encoder.bitrate_bps = 24_000;
        Ok(Self {
            sock,
            sealer,
            encoder,
            mic,
        })
    }

    /// Buka mic, kirim ke semua `targets` selama `held()` true, lalu tutup mic.
    /// Satu tangkap, satu encode, satu seal per frame; gagal ke satu tujuan tidak menghentikan yang lain.
    pub fn send_while(
        &mut self,
        targets: &[SocketAddr],
        mut held: impl FnMut() -> bool,
    ) -> Result<(), Box<dyn Error>> {
        // Tanpa tujuan, mic tidak dibuka.
        if targets.is_empty() {
            return Err("tidak ada tujuan".into());
        }
        // Hanya alamat LAN, dicek lagi di pintu keluar.
        if let Some(t) = targets.iter().find(|t| !is_local(t.ip())) {
            return Err(format!("tujuan {t} bukan alamat lokal (LAN)").into());
        }
        let (tx, mut rx) = RingBuffer::new(QUEUE);
        let in_delay = Delay::default();
        let mic = audio::open_mic(tx, in_delay.clone(), self.mic.as_deref())?;
        println!("bicara ke {} alamat", targets.len());

        let mut frame = [0f32; FRAME];
        let mut packet = [0u8; MAX_PAYLOAD];
        let mut out = Vec::with_capacity(MAX_DATAGRAM);
        let (mut sent, mut failed) = (0u64, 0u64);
        while held() {
            if rx.pop_entire_slice(&mut frame).is_err() {
                // Batas: tidur 5 ms saat menunggu frame; ganti dengan park/unpark kalau CPU terasa.
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let n = self.encoder.encode(&frame, FRAME, &mut packet)?;
            self.sealer
                .seal(Kind::Voice, packet.get(..n).unwrap_or_default(), &mut out)
                .map_err(|e| format!("gagal mengunci paket: {e:?}"))?;
            for t in targets {
                match self.sock.send_to(&out, t) {
                    Ok(_) => sent += 1,
                    Err(_) => failed += 1,
                }
            }
        }
        // Stream ditutup, bukan dibisukan.
        drop(mic);
        println!(
            "selesai: terkirim {sent}, gagal {failed} | mic {} ms",
            ms(&in_delay)
        );
        Ok(())
    }
}

/// `zov talk <ip:port> <detik>`: rekam mic selama `secs`, kirim, lalu tutup mic.
pub fn talk(
    target: SocketAddr,
    secs: u64,
    key: &Key,
    mic: Option<String>,
) -> Result<(), Box<dyn Error>> {
    let mut sender = Sender::new(key, mic)?;
    let end = Instant::now()
        .checked_add(Duration::from_secs(secs))
        .ok_or("durasi terlalu besar")?;
    sender.send_while(&[target], || Instant::now() < end)
}

/// `zov run`: jaringan dan thread bicara di thread sendiri; hotkey, widget, dan tray di thread ini.
/// `retry` = start ulang dari settings: hotkey dan port diulang sampai 5 s kalau gagal.
pub fn run(cfg: &Config, retry: bool) -> Result<(), Box<dyn Error>> {
    crate::pause::load(cfg.schedule);
    if crate::pause::paused() {
        println!("mulai dalam keadaan pause");
    }
    // Tombol dulu: satu gagal = tolak start sebelum apa pun jalan.
    let mut keys: Vec<(Option<String>, u32)> = cfg
        .hotkeys
        .iter()
        .map(|(n, vk)| (Some(n.clone()), *vk))
        .collect();
    keys.extend(cfg.hotkey_all.map(|vk| (None, vk)));
    let vks: Vec<u32> = keys.iter().map(|k| k.1).collect();
    let hk = retrying(retry, || Hotkeys::register_mode(&vks, cfg.grab_keys))?;
    if !cfg.grab_keys && !keys.is_empty() {
        println!("hotkey tidak diambil alih: tombol tetap sampai ke aplikasi lain");
    }
    if keys.is_empty() {
        println!("belum ada hotkey: tambahkan `hotkey.<nama PC>` atau `hotkey.semua` di config");
    }
    let sender = Sender::new(&cfg.key, cfg.mic.clone())?;
    let own = random_session()?;
    let roster = Arc::new(Mutex::new(Roster::new(own)));
    let status: Shared = Arc::default();
    let (tx, rx) = mpsc::channel();

    // Statistik anonim: hanya build terpasang, semua jaringan di thread latar.
    crate::stats::start(&cfg.widget, i18n::lang(), &cfg.name);
    // Cek update sekali, 10 detik setelah start; hanya balon kalau ada versi baru.
    crate::update::auto_check(i18n::lang());
    std::thread::scope(|scope| {
        scope.spawn(|| {
            probe::obs::run(
                cfg.obs_port,
                cfg.obs_password.as_ref().map(Secret::expose),
                &status,
            )
        });
        scope.spawn(|| probe::wavelink::run(&cfg.headset, cfg.output.as_deref(), &status));
        scope.spawn(|| {
            // Jaringan mati = app tidak berguna; keluar dengan pesan, jangan diam.
            if let Err(e) = serve(cfg, &roster, own, &status, retry) {
                ui::fatal(&e.to_string());
            }
        });
        let (roster_ref, ips) = (&*roster, &cfg.ips[..]);
        scope.spawn(move || speak(rx, sender, roster_ref, ips));
        // Hanya kembali kalau antrean pesan Windows mati; thread lain tidak akan berhenti sendiri.
        let guard = ui::Guard {
            status: status.clone(),
            notif: cfg.guard_notif,
            output: cfg.output.clone(),
            widget: cfg.widget.clone(),
        };
        if let Err(e) = ui::run(hk, keys, roster.clone(), cfg.ips.clone(), tx, guard) {
            ui::fatal(&e.to_string());
        }
        Ok(())
    })
}

/// Thread bicara: satu perintah sekali jalan, buka mic hanya selama sumbernya ditahan.
fn speak(
    rx: mpsc::Receiver<Cmd>,
    mut sender: Sender,
    roster: &Mutex<Roster>,
    ips: &[(String, SocketAddr)],
) {
    for cmd in rx.iter() {
        let src = cmd.source;
        // Perintah basi atau tap singkat: jangan buka mic kalau sumber sudah lepas.
        if !source_down(src) {
            continue;
        }
        let name = cmd.dest.as_deref();
        let (heard, paused) = {
            let r = lock(roster);
            (r.heard(), r.paused())
        };
        let (mut to, matched) = destinations(&heard, ips, name);
        // alamat yang terdengar pause dilewati, termasuk `ip.*` di alamat itu.
        let all = to.len();
        to.retain(|a| !paused.contains(a));
        if name.is_some() && matched > 1 {
            println!(
                "peringatan: {} terdengar dari {matched} alamat",
                name.unwrap_or("semua")
            );
        }
        if crate::pause::paused() {
            // Pause: mic tidak dibuka; tunggu lepas di bawah.
            println!("pause: mic tidak dibuka");
        } else if to.is_empty() && all > 0 {
            println!("{} sedang pause", name.unwrap_or("semua PC"));
        } else if to.is_empty() {
            match name {
                Some(n) => println!("{n} tidak terdengar"),
                None => println!("tidak ada PC terdengar"),
            }
        } else {
            crate::stats::talk(src);
            let mut h = Hold::default();
            h.press(Instant::now());
            SENDING.store(true, Ordering::Relaxed);
            ui::poke();
            if let Err(e) = sender.send_while(&to, || {
                h.keep(Instant::now(), source_down(src)) && !crate::pause::paused()
            }) {
                eprintln!("zov: {e}");
            }
            SENDING.store(false, Ordering::Relaxed);
            ui::poke();
        }
        // Setelah batas waktu atau tanpa tujuan, tunggu sumber lepas supaya tidak langsung mulai lagi.
        while source_down(src) {
            std::thread::sleep(Duration::from_millis(20));
        }
        // Tekan lain selama bicara diabaikan.
        while rx.try_recv().is_ok() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn baris_statistik_sampah_dibatasi() {
        let a = Stats::default();
        let junk = Stats {
            rejected: 500,
            foreign: 3,
            ..Stats::default()
        };
        let voice = Stats { played: 1, ..junk };
        let s = Duration::from_secs;
        assert!(!stats_due(&a, &a, s(999)));
        assert!(!stats_due(&a, &junk, s(59)));
        assert!(stats_due(&a, &junk, s(60)));
        assert!(!stats_due(&junk, &voice, Duration::from_millis(999)));
        assert!(stats_due(&junk, &voice, s(1)));
    }

    #[test]
    fn alamat_lokal() {
        for s in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.10",
            "169.254.1.1",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:192.168.1.10",
        ] {
            assert!(is_local(ip(s)), "{s} harus lokal");
        }
    }

    #[test]
    fn alamat_luar_ditolak() {
        for s in [
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "2001:4860::8888",
            "::",
            "::ffff:8.8.8.8",
        ] {
            assert!(!is_local(ip(s)), "{s} harus ditolak");
        }
    }

    mod roster {
        use super::*;

        const OWN: [u8; 16] = [9; 16];
        const LAN: &str = "192.168.1.5:47800";

        fn key(b: &str) -> Key {
            Key::from_passphrase(b).unwrap()
        }

        fn addr(s: &str) -> SocketAddr {
            s.parse().unwrap()
        }

        fn beacon(k: &Key, id: u8, kind: Kind, body: &[u8]) -> Vec<u8> {
            let mut out = Vec::new();
            Sealer::new(k, [id; 16]).seal(kind, body, &mut out).unwrap();
            out
        }

        struct Rig {
            k: Key,
            o: Opener,
            r: Roster,
            t0: Instant,
        }

        fn rig() -> Rig {
            let k = key("kata sandi tes");
            Rig {
                o: Opener::new(&k),
                r: Roster::new(OWN),
                k,
                t0: Instant::now(),
            }
        }

        impl Rig {
            fn hear(&mut self, d: &[u8], from: &str, secs: u64) -> Option<(String, SocketAddr)> {
                let now = self.t0 + Duration::from_secs(secs);
                let mut p = Vec::new();
                let opened = self.o.open(d, &mut p).ok()?;
                self.r.receive(&opened, &p, addr(from), now)
            }
        }

        #[test]
        fn pc_baru_muncul_sekali() {
            let mut g = rig();
            let mut s = Sealer::new(&g.k, [1; 16]);
            let mut d = Vec::new();
            s.seal(Kind::Beacon, b"Kasir", &mut d).unwrap();
            assert_eq!(g.hear(&d, LAN, 0), Some(("Kasir".to_string(), addr(LAN))));
            s.seal(Kind::Beacon, b"Kasir", &mut d).unwrap();
            assert_eq!(g.hear(&d, LAN, 1), None);
            assert_eq!(g.r.peers.len(), 1);
        }

        #[test]
        fn sinyal_pause_menandai_lalu_sinyal_biasa_menghapus() {
            let mut g = rig();
            let mut s = Sealer::new(&g.k, [1; 16]);
            let mut d = Vec::new();
            s.seal(Kind::BeaconPaused, b"Kasir", &mut d).unwrap();
            assert_eq!(g.hear(&d, LAN, 0), Some(("Kasir".to_string(), addr(LAN))));
            assert_eq!(g.r.paused(), vec![addr(LAN)]);
            s.seal(Kind::Beacon, b"Kasir", &mut d).unwrap();
            assert_eq!(g.hear(&d, LAN, 1), None);
            assert!(g.r.paused().is_empty());
            s.seal(Kind::BeaconPaused, b"Kasir", &mut d).unwrap();
            assert_eq!(g.hear(&d, LAN, 2), None);
            assert_eq!(g.r.paused(), vec![addr(LAN)]);
            assert_eq!(g.r.peers.len(), 1);
        }

        #[test]
        fn kunci_salah_tidak_masuk() {
            let mut g = rig();
            let d = beacon(&key("kata sandi lain"), 1, Kind::Beacon, b"Kasir");
            assert_eq!(g.hear(&d, LAN, 0), None);
            assert!(g.r.peers.is_empty());
        }

        #[test]
        fn sinyal_sendiri_dan_jenis_lain_diabaikan() {
            let mut g = rig();
            let own = beacon(&g.k, OWN[0], Kind::Beacon, b"Aku");
            assert_eq!(g.hear(&own, LAN, 0), None);
            let voice = beacon(&g.k, 1, Kind::Voice, b"Kasir");
            assert_eq!(g.hear(&voice, LAN, 0), None);
            assert!(g.r.peers.is_empty());
        }

        #[test]
        fn nama_tidak_valid_dan_sampah_ditolak() {
            let mut g = rig();
            let long = [b'x'; 33];
            let cases: [(u8, &[u8]); 6] = [
                (1, b""),
                (2, &long),
                (3, b" Kasir"),
                (4, b"semua"),
                (5, &[0xff, 0xfe]),
                (6, b"a\x07b"),
            ];
            for (id, body) in cases {
                let d = beacon(&g.k, id, Kind::Beacon, body);
                assert_eq!(g.hear(&d, LAN, 0), None, "{body:?}");
            }
            assert_eq!(g.hear(b"sampah", LAN, 0), None);
            assert!(g.r.peers.is_empty());
        }

        #[test]
        fn alamat_luar_ditolak() {
            let mut g = rig();
            let d = beacon(&g.k, 1, Kind::Beacon, b"Kasir");
            assert_eq!(g.hear(&d, "8.8.8.8:47800", 0), None);
            assert!(g.r.peers.is_empty());
        }

        #[test]
        fn hilang_setelah_enam_detik() {
            let mut g = rig();
            let d = beacon(&g.k, 1, Kind::Beacon, b"Kasir");
            g.hear(&d, LAN, 0);
            assert!(g.r.expire(g.t0 + Duration::from_secs(5)).is_empty());
            let gone = g.r.expire(g.t0 + Duration::from_secs(6));
            assert_eq!(gone, vec!["Kasir".to_string()]);
            assert!(g.r.peers.is_empty());
        }

        #[test]
        fn sinyal_baru_memperpanjang_dan_memperbarui() {
            let mut g = rig();
            let mut s = Sealer::new(&g.k, [1; 16]);
            let mut d = Vec::new();
            s.seal(Kind::Beacon, b"Kasir", &mut d).unwrap();
            g.hear(&d, LAN, 0);
            s.seal(Kind::Beacon, b"Kasir2", &mut d).unwrap();
            g.hear(&d, "192.168.1.6:47800", 5);
            assert!(g.r.expire(g.t0 + Duration::from_secs(10)).is_empty());
            assert_eq!(g.r.peers[0].1, "Kasir2");
            assert_eq!(g.r.peers[0].2, addr("192.168.1.6:47800"));
        }

        #[test]
        fn daftar_penuh_tidak_tumbuh() {
            let mut g = rig();
            for id in 20..20 + MAX_PEERS as u8 {
                let d = beacon(&g.k, id, Kind::Beacon, b"PC");
                assert!(g.hear(&d, LAN, 0).is_some());
            }
            let extra = beacon(&g.k, 100, Kind::Beacon, b"Lebih");
            assert_eq!(g.hear(&extra, LAN, 0), None);
            assert_eq!(g.r.peers.len(), MAX_PEERS);
            // Yang sudah ada tetap diperbarui.
            let mut s = Sealer::new(&g.k, [20; 16]);
            let mut d = Vec::new();
            s.seal(Kind::Beacon, b"x", &mut d).unwrap(); // seq 0 sudah terpakai di atas
            s.seal(Kind::Beacon, b"Baru", &mut d).unwrap();
            g.hear(&d, LAN, 3);
            assert_eq!(
                g.r.peers.iter().find(|p| p.0 == [20; 16]).unwrap().1,
                "Baru"
            );
        }
    }

    mod tujuan {
        use super::*;

        fn a(s: &str) -> SocketAddr {
            s.parse().unwrap()
        }

        fn list(v: &[(&str, &str)]) -> Vec<(String, SocketAddr)> {
            v.iter().map(|(n, s)| (n.to_string(), a(s))).collect()
        }

        #[test]
        fn per_nama_tanpa_beda_huruf() {
            let heard = list(&[("Kasir", "10.0.0.2:1"), ("Dapur", "10.0.0.3:1")]);
            let (to, n) = destinations(&heard, &[], Some("kASIR"));
            assert_eq!((to, n), (vec![a("10.0.0.2:1")], 1));
        }

        #[test]
        fn ip_saja_dan_ip_ditambah_terdengar_tanpa_ganda() {
            let ips = list(&[("Kasir", "10.0.0.9:1")]);
            let (to, n) = destinations(&[], &ips, Some("KASIR"));
            assert_eq!((to, n), (vec![a("10.0.0.9:1")], 0));
            let heard = list(&[("Kasir", "10.0.0.9:1")]);
            let (to, n) = destinations(&heard, &ips, Some("Kasir"));
            assert_eq!((to, n), (vec![a("10.0.0.9:1")], 1));
        }

        #[test]
        fn nama_ganda_ke_semuanya() {
            let heard = list(&[("Kasir", "10.0.0.2:1"), ("kasir", "10.0.0.4:1")]);
            let (to, n) = destinations(&heard, &[], Some("Kasir"));
            assert_eq!((to, n), (vec![a("10.0.0.2:1"), a("10.0.0.4:1")], 2));
        }

        #[test]
        fn tidak_ada_tujuan() {
            let heard = list(&[("Dapur", "10.0.0.3:1")]);
            let ips = list(&[("Gudang", "10.0.0.5:1")]);
            assert_eq!(destinations(&heard, &ips, Some("Kasir")), (vec![], 0));
            assert_eq!(destinations(&[], &[], None), (vec![], 0));
        }

        #[test]
        fn semua_membuang_alamat_ganda() {
            let heard = list(&[("Kasir", "10.0.0.2:1"), ("Dapur", "10.0.0.3:1")]);
            let ips = list(&[("Kasir", "10.0.0.2:1"), ("Gudang", "10.0.0.5:1")]);
            let (to, n) = destinations(&heard, &ips, None);
            assert_eq!(to, vec![a("10.0.0.2:1"), a("10.0.0.3:1"), a("10.0.0.5:1")]);
            assert_eq!(n, 2);
        }

        #[test]
        fn pc_restart_dari_alamat_sama_bukan_nama_ganda() {
            let heard = list(&[("Kasir", "10.0.0.2:1"), ("Kasir", "10.0.0.2:1")]);
            let (to, n) = destinations(&heard, &[], Some("Kasir"));
            assert_eq!((to, n), (vec![a("10.0.0.2:1")], 1));
        }
    }

    #[test]
    fn hitung_frame_hilang() {
        assert_eq!(missing(None, 7), Some(0));
        assert_eq!(missing(Some(7), 8), Some(0));
        assert_eq!(missing(Some(7), 10), Some(2));
        assert_eq!(missing(Some(7), 7), None);
        assert_eq!(missing(Some(7), 3), None);
        assert_eq!(missing(Some(0), u64::MAX), Some(u64::MAX - 1));
    }

    #[test]
    fn decoder_tahan_sampah() {
        let mut decoder = OpusDecoder::new(RATE as i32, 1).unwrap();
        let mut pcm = [0f32; FRAME];
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut packet = [0u8; 300];
        for i in 0..20_000 {
            for b in packet.iter_mut() {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *b = x as u8;
            }
            let n = i % packet.len();
            let _ = decoder.decode(&packet[..n], FRAME, &mut pcm);
        }
    }

    #[test]
    fn gain_di_jalur_putar() {
        let mut encoder = OpusEncoder::new(RATE as i32, 1, Application::Voip).unwrap();
        let frame: Vec<f32> = (0..FRAME)
            .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5)
            .collect();
        let mut packet = [0u8; MAX_PAYLOAD];
        let n = encoder.encode(&frame, FRAME, &mut packet).unwrap();
        // Decoder baru per gain, jadi keluarannya identik sebelum gain.
        let peak = |gain: f32| {
            let mut decoder = OpusDecoder::new(RATE as i32, 1).unwrap();
            let (mut tx, mut rx) = RingBuffer::new(QUEUE);
            let mut stats = Stats::default();
            play(
                &mut decoder,
                &packet[..n],
                &mut [0f32; FRAME],
                gain,
                Some(&mut tx),
                &mut stats,
            );
            assert_eq!(stats.played, 1);
            let mut out = [0f32; FRAME];
            rx.pop_entire_slice(&mut out).unwrap();
            out.iter().fold(0f32, |m, s| m.max(s.abs()))
        };
        let (full, half, zero) = (peak(1.0), peak(0.5), peak(0.0));
        assert!(full > 0.1, "nada harus terdengar");
        assert!((half - full / 2.0).abs() < 1e-6, "{half} vs {full}");
        assert_eq!(zero, 0.0);
    }

    #[test]
    fn tanpa_output_paket_tetap_di_decode_tapi_tidak_diantre() {
        let mut encoder = OpusEncoder::new(RATE as i32, 1, Application::Voip).unwrap();
        let mut decoder = OpusDecoder::new(RATE as i32, 1).unwrap();
        let mut packet = [0u8; MAX_PAYLOAD];
        let n = encoder
            .encode(&[0.3f32; FRAME], FRAME, &mut packet)
            .unwrap();
        let mut stats = Stats::default();
        play(
            &mut decoder,
            &packet[..n],
            &mut [0f32; FRAME],
            1.0,
            None,
            &mut stats,
        );
        assert_eq!((stats.played, stats.full, stats.rejected), (1, 0, 0));
    }

    #[test]
    fn opus_bolak_balik() {
        let mut encoder = OpusEncoder::new(RATE as i32, 1, Application::Voip).unwrap();
        let mut decoder = OpusDecoder::new(RATE as i32, 1).unwrap();
        let mut packet = [0u8; MAX_PAYLOAD];
        let mut pcm = [0f32; FRAME];
        let mut energy = 0.0;
        for k in 0..10 {
            let frame: Vec<f32> = (0..FRAME)
                .map(|i| {
                    ((k * FRAME + i) as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5
                })
                .collect();
            let n = encoder.encode(&frame, FRAME, &mut packet).unwrap();
            assert!(n <= MAX_PAYLOAD);
            assert_eq!(
                decoder.decode(&packet[..n], FRAME, &mut pcm).unwrap(),
                FRAME
            );
            energy = pcm.iter().map(|s| s * s).sum::<f32>();
        }
        assert!(energy > 1.0, "nada harus terdengar setelah decode");
    }
}
