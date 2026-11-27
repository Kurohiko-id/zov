//! Mic dan speaker lewat cpal (WASAPI). Callback audio hanya memindahkan sampel
//! ke atau dari antrean tanpa lock: tanpa alokasi, tanpa I/O.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, SampleFormat, Stream, StreamConfig};
use rtrb::{Consumer, Producer};
use std::error::Error;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const RATE: u32 = 48_000;
/// 20 ms pada 48 kHz.
pub const FRAME: usize = 960;
/// Antrean antara thread audio dan thread jaringan: 200 ms.
pub const QUEUE: usize = FRAME * 10;
/// Speaker mulai memutar setelah antrean berisi 40 ms, untuk meredam jitter.
pub const START: usize = FRAME * 2;

/// Jeda terakhir yang dilaporkan callback audio, dalam mikrodetik.
pub type Delay = Arc<AtomicU32>;

fn store(delay: &Delay, d: Duration) {
    delay.store(
        u32::try_from(d.as_micros()).unwrap_or(u32::MAX),
        Ordering::Relaxed,
    );
}

/// Device input bernama persis `name`.
fn find_input(name: &str) -> Option<cpal::Device> {
    cpal::default_host()
        .input_devices()
        .ok()?
        .find(|d| d.description().is_ok_and(|d| d.name() == name))
}

/// Ada device input bernama persis `name`?
pub fn input_exists(name: &str) -> bool {
    find_input(name).is_some()
}

/// Membuka mic bernama `name` (tidak ada = mic default, dicatat di log) atau mic default kalau
/// `None`, lalu langsung merekam. Rekaman berhenti saat `Stream` di-drop.
pub fn open_mic(
    mut q: Producer<f32>,
    delay: Delay,
    name: Option<&str>,
) -> Result<Stream, Box<dyn Error>> {
    let named = name.and_then(|n| {
        let d = find_input(n);
        if d.is_none() {
            println!("mic \"{n}\" tidak ada, pakai mic default");
        }
        d
    });
    let device = match named {
        Some(d) => d,
        None => cpal::default_host()
            .default_input_device()
            .ok_or("tidak ada mic default")?,
    };
    let supported = device.default_input_config()?;
    // Batas: WASAPI capture hanya menerima format asli device; resample menyusul kalau ada mic yang bukan 48 kHz.
    if supported.sample_rate() != RATE {
        return Err(format!("mic harus 48 kHz, sekarang {} Hz", supported.sample_rate()).into());
    }
    if supported.sample_format() != SampleFormat::F32 {
        return Err(format!("format mic {} belum didukung", supported.sample_format()).into());
    }
    let config = supported.config();
    let channels = usize::from(config.channels.max(1));
    let stream = device.build_input_stream(
        config,
        move |data: &[f32], info: &cpal::InputCallbackInfo| {
            for frame in data.chunks_exact(channels) {
                // Antrean penuh = thread jaringan tertinggal; sampel dibuang.
                let _ = q.push(frame.iter().sum::<f32>() / channels as f32);
            }
            let t = info.timestamp();
            store(&delay, t.callback - t.capture);
        },
        |e| eprintln!("mic: {e}"),
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

/// Device output bernama persis `name`. Dibaca hanya di tik sinyal, bukan di jalur audio.
fn find_output(name: &str) -> Option<cpal::Device> {
    cpal::default_host()
        .output_devices()
        .ok()?
        .find(|d| d.description().is_ok_and(|d| d.name() == name))
}

/// Ada device output bernama persis `name`?
pub fn output_exists(name: &str) -> bool {
    find_output(name).is_some()
}

/// Membuka speaker (48 kHz mono; Windows mengonversi ke format device): device bernama `name`,
/// atau default kalau `None`. Galat stream (mis. device dicabut) menyalakan `broken`.
pub fn open_speaker(
    mut q: Consumer<f32>,
    delay: Delay,
    broken: Arc<AtomicBool>,
    name: Option<&str>,
) -> Result<Stream, Box<dyn Error>> {
    let device = match name {
        Some(n) => find_output(n).ok_or("device output tidak ditemukan")?,
        None => cpal::default_host()
            .default_output_device()
            .ok_or("tidak ada speaker default")?,
    };
    let config = StreamConfig {
        channels: 1,
        sample_rate: RATE,
        buffer_size: BufferSize::Default,
    };
    let mut jitter = Jitter::new(START);
    let stream = device.build_output_stream(
        config,
        move |out: &mut [f32], info: &cpal::OutputCallbackInfo| {
            jitter.fill(&mut q, out);
            let t = info.timestamp();
            store(&delay, t.playback - t.callback);
        },
        move |e: cpal::Error| {
            // Di WASAPI cpal 0.18 tidak pernah mengirim `DeviceChanged` (ganti default = `StreamInvalidated`);
            // pengecualian ini hanya untuk host lain. Galat lain = buka ulang di tik berikutnya.
            if e.kind() != cpal::ErrorKind::DeviceChanged {
                broken.store(true, Ordering::Relaxed);
            }
            eprintln!("speaker: {e}");
        },
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

/// Buffer jitter: diam sampai antrean berisi `start` sampel, lalu memutar.
/// Kalau antrean habis di tengah, sisanya diisi diam dan kembali menunggu.
pub struct Jitter {
    start: usize,
    playing: bool,
}

impl Jitter {
    pub fn new(start: usize) -> Self {
        Self {
            start,
            playing: false,
        }
    }

    pub fn fill(&mut self, q: &mut Consumer<f32>, out: &mut [f32]) {
        if !self.playing && q.slots() >= self.start {
            self.playing = true;
        }
        if !self.playing {
            out.fill(0.0);
            return;
        }
        let (_, rest) = q.pop_partial_slice(out);
        if !rest.is_empty() {
            rest.fill(0.0);
            self.playing = false;
        }
    }
}

/// Nada tes: sinus 440 Hz selama 1 s pada `RATE`, amplitudo `amp`, fade masuk/keluar 20 ms.
pub fn test_tone(amp: f32) -> Vec<f32> {
    let n = RATE as usize;
    let fade = n / 50;
    (0..n)
        .map(|i| {
            let s = (std::f32::consts::TAU * 440.0 * i as f32 / RATE as f32).sin();
            let g = (i.min(n - 1 - i) as f32 / fade as f32).min(1.0);
            amp * g * s
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtrb::RingBuffer;

    #[test]
    fn nada_tes_panjang_dan_puncak() {
        let t = test_tone(0.1);
        assert_eq!(t.len(), RATE as usize);
        let peak = t.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!(peak > 0.09 && peak <= 0.1, "{peak}");
        assert!(t[0].abs() < 1e-6 && t[t.len() - 1].abs() < 0.001);
    }

    #[test]
    fn diam_sampai_cukup_lalu_memutar() {
        let (mut tx, mut rx) = RingBuffer::new(16);
        let mut j = Jitter::new(4);
        let mut out = [9.0; 2];

        tx.push_entire_slice(&[1.0, 2.0, 3.0]).unwrap();
        j.fill(&mut rx, &mut out);
        assert_eq!(out, [0.0, 0.0], "belum cukup: diam, antrean tidak disentuh");
        assert_eq!(rx.slots(), 3);

        tx.push(4.0).unwrap();
        j.fill(&mut rx, &mut out);
        assert_eq!(out, [1.0, 2.0]);
        j.fill(&mut rx, &mut out);
        assert_eq!(out, [3.0, 4.0]);
    }

    #[test]
    fn habis_di_tengah_diisi_diam_lalu_menunggu_lagi() {
        let (mut tx, mut rx) = RingBuffer::new(16);
        let mut j = Jitter::new(2);
        let mut out = [9.0; 3];

        tx.push_entire_slice(&[1.0, 2.0]).unwrap();
        j.fill(&mut rx, &mut out);
        assert_eq!(out, [1.0, 2.0, 0.0]);

        // Satu sampel datang: belum mencapai `start` lagi, jadi tetap diam.
        tx.push(5.0).unwrap();
        j.fill(&mut rx, &mut out);
        assert_eq!(out, [0.0, 0.0, 0.0]);
        assert_eq!(rx.slots(), 1);

        tx.push(6.0).unwrap();
        j.fill(&mut rx, &mut out);
        assert_eq!(out, [5.0, 6.0, 0.0]);
    }
}
