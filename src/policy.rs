//! Keputusan volume penerima. Murni: tanpa I/O.
//! Tabel aturan ada di tes modul ini.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    Headset,
    Speaker,
    Unknown,
}

/// `streaming: None` = tidak terbaca.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub streaming: Option<bool>,
    pub output: Output,
}

impl Default for Status {
    fn default() -> Self {
        Status {
            streaming: None,
            output: Output::Unknown,
        }
    }
}

/// Persen volume 0..=100. Yang tidak terbaca dianggap speaker.
/// Rute mixer Wave Link tidak ikut menentukan.
pub fn volume(s: &Status, normal: u8, low: u8) -> u8 {
    match (s.streaming, s.output) {
        (Some(false), _) | (Some(true), Output::Headset) => normal,
        _ => low,
    }
}

/// Ke mana suara diputar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sink {
    /// Device bernama dari config.
    Named,
    /// Device default Windows.
    Default,
    /// Tidak memutar apa pun.
    None,
}

/// Murni. `configured` = `output` di config; `found` = device itu ada. Device bernama yang hilang
/// jatuh ke default hanya kalau pasti tidak live/recording; selain itu bisu.
pub fn sink(configured: Option<&str>, found: bool, streaming: Option<bool>) -> Sink {
    match (configured, found, streaming) {
        (None, ..) => Sink::Default,
        (Some(_), true, _) => Sink::Named,
        (Some(_), false, Some(false)) => Sink::Default,
        (Some(_), false, _) => Sink::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL: u8 = 90;
    const LOW: u8 = 20;

    fn st(streaming: Option<bool>, output: Output) -> Status {
        Status { streaming, output }
    }

    #[test]
    fn tidak_streaming_normal() {
        for o in [Output::Headset, Output::Speaker, Output::Unknown] {
            assert_eq!(volume(&st(Some(false), o), NORMAL, LOW), NORMAL);
        }
    }

    #[test]
    fn streaming_headset_normal() {
        assert_eq!(
            volume(&st(Some(true), Output::Headset), NORMAL, LOW),
            NORMAL
        );
    }

    #[test]
    fn streaming_speaker_kecil() {
        assert_eq!(volume(&st(Some(true), Output::Speaker), NORMAL, LOW), LOW);
    }

    #[test]
    fn streaming_output_tak_terbaca_kecil() {
        assert_eq!(volume(&st(Some(true), Output::Unknown), NORMAL, LOW), LOW);
    }

    #[test]
    fn streaming_tak_terbaca_kecil() {
        for o in [Output::Headset, Output::Speaker, Output::Unknown] {
            assert_eq!(volume(&st(None, o), NORMAL, LOW), LOW);
        }
        assert_eq!(volume(&Status::default(), NORMAL, LOW), LOW);
    }

    #[test]
    fn sink_semua_kasus() {
        let n = Some("Zov (Elgato Virtual Audio)");
        for streaming in [Some(true), Some(false), None] {
            assert_eq!(sink(None, false, streaming), Sink::Default);
            assert_eq!(sink(None, true, streaming), Sink::Default);
            assert_eq!(sink(n, true, streaming), Sink::Named);
        }
        assert_eq!(sink(n, false, Some(false)), Sink::Default);
        assert_eq!(sink(n, false, Some(true)), Sink::None);
        assert_eq!(sink(n, false, None), Sink::None);
    }
}
