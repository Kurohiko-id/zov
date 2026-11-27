//! Format paket Zov: kunci, nomor urut, validasi. Tanpa I/O.
//!
//! Datagram versi 1: magic(2) versi(1) jenis(1) sesi(16) urut(8) isi(n) tag(16).

use std::fmt;

use chacha20poly1305::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::{Tag, XChaCha20Poly1305, XNonce};

const HEADER: usize = 28;
const TAG: usize = 16;
pub const MAX_DATAGRAM: usize = 1200;
pub const MAX_PAYLOAD: usize = MAX_DATAGRAM - HEADER - TAG;
const MAGIC: [u8; 2] = *b"ZV";
const VERSION: u8 = 1;
const MAX_SESSIONS: usize = 128;
const WINDOW: u64 = 64;
const MIN_PASSPHRASE: usize = 8;
const SALT: &[u8] = b"zov-key-v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Voice = 1,
    /// Sinyal "aku di sini": isi = nama PC.
    Beacon = 2,
    /// Sinyal dari PC yang sedang pause: isi sama dengan `Beacon`.
    BeaconPaused = 3,
}

impl Kind {
    fn from_u8(b: u8) -> Option<Kind> {
        match b {
            1 => Some(Kind::Voice),
            2 => Some(Kind::Beacon),
            3 => Some(Kind::BeaconPaused),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    PassphraseTooShort,
    TooShort,
    TooLong,
    BadMagic,
    BadVersion,
    BadKind,
    BadTag,
    Replay,
    SeqExhausted,
    Kdf,
}

/// Kunci bersama 32 byte. Sengaja tanpa Clone/PartialEq, dan Debug-nya tidak menampilkan isi.
pub struct Key([u8; 32]);

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(..)")
    }
}

impl Key {
    /// Argon2id dengan salt tetap: semua PC dengan kata sandi sama mendapat kunci sama.
    pub fn from_passphrase(passphrase: &str) -> Result<Key, Error> {
        if passphrase.len() < MIN_PASSPHRASE {
            return Err(Error::PassphraseTooShort);
        }
        let mut key = [0u8; 32];
        argon2::Argon2::default()
            .hash_password_into(passphrase.as_bytes(), SALT, &mut key)
            .map_err(|_| Error::Kdf)?;
        // Batas: kunci tidak dihapus dari memori saat drop; tambah zeroize kalau jadi syarat.
        Ok(Key(key))
    }
}

pub struct Sealer {
    cipher: XChaCha20Poly1305,
    session: [u8; 16],
    seq: u64,
}

impl Sealer {
    /// `session` wajib 16 byte acak dari RNG sistem dan baru untuk tiap `Sealer`.
    /// Sesi yang terpakai ulang = nonce terulang = enkripsinya jebol.
    pub fn new(key: &Key, session: [u8; 16]) -> Sealer {
        Sealer {
            cipher: XChaCha20Poly1305::new((&key.0).into()),
            session,
            seq: 0,
        }
    }

    /// Menulis satu datagram ke `out` (isi lama dibuang). Tidak mengalokasi kalau
    /// kapasitas `out` sudah `MAX_DATAGRAM`.
    pub fn seal(&mut self, kind: Kind, payload: &[u8], out: &mut Vec<u8>) -> Result<(), Error> {
        out.clear();
        if payload.len() > MAX_PAYLOAD {
            return Err(Error::TooLong);
        }
        // Nonce = sesi + nomor urut, jadi nomor urut tidak boleh terpakai dua kali.
        let next = self.seq.checked_add(1).ok_or(Error::SeqExhausted)?;
        out.extend_from_slice(&MAGIC);
        out.push(VERSION);
        out.push(kind as u8);
        out.extend_from_slice(&self.session);
        out.extend_from_slice(&self.seq.to_be_bytes());
        out.extend_from_slice(payload);
        let (header, body) = out.split_at_mut(HEADER);
        let sealed =
            self.cipher
                .encrypt_in_place_detached(XNonce::from_slice(&header[4..]), header, body);
        let Ok(tag) = sealed else {
            out.clear();
            return Err(Error::TooLong);
        };
        out.extend_from_slice(&tag);
        self.seq = next;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opened {
    pub kind: Kind,
    pub session: [u8; 16],
    pub seq: u64,
}

struct Session {
    id: [u8; 16],
    top: u64,
    mask: u64,
    used: u64,
}

pub struct Opener {
    cipher: XChaCha20Poly1305,
    sessions: Vec<Session>,
    clock: u64,
}

impl Opener {
    pub fn new(key: &Key) -> Opener {
        Opener {
            cipher: XChaCha20Poly1305::new((&key.0).into()),
            sessions: Vec::with_capacity(MAX_SESSIONS),
            clock: 0,
        }
    }

    /// Memeriksa dan membuka satu datagram dari jaringan. `out` hanya berisi saat `Ok`.
    pub fn open(&mut self, datagram: &[u8], out: &mut Vec<u8>) -> Result<Opened, Error> {
        out.clear();
        if datagram.len() < HEADER + TAG {
            return Err(Error::TooShort);
        }
        if datagram.len() > MAX_DATAGRAM {
            return Err(Error::TooLong);
        }
        let (header, rest) = datagram.split_at(HEADER);
        let (body, tag) = rest.split_at(rest.len() - TAG);
        let header: &[u8; HEADER] = header.try_into().map_err(|_| Error::TooShort)?;
        if header[..2] != MAGIC {
            return Err(Error::BadMagic);
        }
        if header[2] != VERSION {
            return Err(Error::BadVersion);
        }
        let kind = Kind::from_u8(header[3]).ok_or(Error::BadKind)?;
        let mut session = [0u8; 16];
        session.copy_from_slice(&header[4..20]);
        let mut seq = [0u8; 8];
        seq.copy_from_slice(&header[20..]);
        let seq = u64::from_be_bytes(seq);

        out.extend_from_slice(body);
        let opened = self.cipher.decrypt_in_place_detached(
            XNonce::from_slice(&header[4..]),
            header,
            out,
            Tag::from_slice(tag),
        );
        if opened.is_err() {
            out.clear();
            return Err(Error::BadTag);
        }

        // Catatan ulangan baru disentuh setelah tag sah, supaya paket palsu tidak bisa mengubahnya.
        if let Err(e) = self.note(session, seq) {
            out.clear();
            return Err(e);
        }
        Ok(Opened { kind, session, seq })
    }

    fn note(&mut self, id: [u8; 16], seq: u64) -> Result<(), Error> {
        self.clock += 1;
        let used = self.clock;
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) {
            s.used = used;
            return s.accept(seq);
        }
        // Batas: catatan hanya di memori dan tabelnya dibatasi. Setelah penerima restart
        // atau sesi terbuang, rekaman lama sesi itu bisa diputar ulang.
        if self.sessions.len() >= MAX_SESSIONS {
            let oldest = self.sessions.iter().enumerate().min_by_key(|(_, s)| s.used);
            if let Some((i, _)) = oldest {
                self.sessions.swap_remove(i);
            }
        }
        let (top, mask) = (seq, 1);
        self.sessions.push(Session {
            id,
            top,
            mask,
            used,
        });
        Ok(())
    }
}

impl Session {
    /// Jendela geser: bit ke-n di `mask` = nomor urut `top - n` sudah diterima.
    fn accept(&mut self, seq: u64) -> Result<(), Error> {
        if seq > self.top {
            let shift = seq - self.top;
            self.mask = if shift >= WINDOW {
                0
            } else {
                self.mask << shift
            };
            self.mask |= 1;
            self.top = seq;
            return Ok(());
        }
        let back = self.top - seq;
        if back >= WINDOW {
            return Err(Error::Replay);
        }
        let bit = 1u64 << back;
        if self.mask & bit != 0 {
            return Err(Error::Replay);
        }
        self.mask |= bit;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S1: [u8; 16] = [1; 16];
    const S2: [u8; 16] = [2; 16];

    fn key(b: u8) -> Key {
        Key([b; 32])
    }

    fn seal(s: &mut Sealer, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        s.seal(Kind::Voice, payload, &mut out).unwrap();
        out
    }

    fn open(o: &mut Opener, d: &[u8]) -> Result<(Opened, Vec<u8>), Error> {
        let mut out = Vec::new();
        let r = o.open(d, &mut out);
        if r.is_err() {
            assert!(out.is_empty(), "isi tidak boleh keluar saat gagal");
        }
        r.map(|x| (x, out))
    }

    #[test]
    fn bolak_balik() {
        let mut s = Sealer::new(&key(7), S1);
        let mut o = Opener::new(&key(7));
        for i in 0..3u64 {
            let d = seal(&mut s, b"halo");
            assert_eq!(d.len(), HEADER + 4 + TAG);
            let (got, body) = open(&mut o, &d).unwrap();
            assert_eq!(body, b"halo");
            let want = Opened {
                kind: Kind::Voice,
                session: S1,
                seq: i,
            };
            assert_eq!(got, want);
        }
    }

    #[test]
    fn isi_tidak_terbaca_di_kabel() {
        let d = seal(&mut Sealer::new(&key(7), S1), b"rahasia-rahasia");
        assert!(!d.windows(7).any(|w| w == b"rahasia"));
    }

    #[test]
    fn kunci_salah_ditolak() {
        let d = seal(&mut Sealer::new(&key(7), S1), b"halo");
        let err = open(&mut Opener::new(&key(8)), &d).unwrap_err();
        assert_eq!(err, Error::BadTag);
    }

    #[test]
    fn tiap_byte_diubah_ditolak() {
        let d = seal(&mut Sealer::new(&key(7), S1), b"halo");
        for i in 0..d.len() {
            let mut bad = d.clone();
            bad[i] ^= 0x01;
            let err = open(&mut Opener::new(&key(7)), &bad).unwrap_err();
            let want = match i {
                0 | 1 => Error::BadMagic,
                2 => Error::BadVersion,
                3 => Error::BadKind,
                _ => Error::BadTag,
            };
            assert_eq!(err, want, "byte {i}");
        }
    }

    #[test]
    fn jenis_sinyal_pause_dan_jenis_tak_dikenal() {
        let mut s = Sealer::new(&key(7), S1);
        let mut o = Opener::new(&key(7));
        let mut d = Vec::new();
        s.seal(Kind::BeaconPaused, b"Kasir", &mut d).unwrap();
        let (got, body) = open(&mut o, &d).unwrap();
        assert_eq!(
            (got.kind, body.as_slice()),
            (Kind::BeaconPaused, &b"Kasir"[..])
        );
        // Jenis 4 tidak dikenal: ditolak sebelum tag dicek.
        s.seal(Kind::Beacon, b"Kasir", &mut d).unwrap();
        d[3] = 4;
        assert_eq!(open(&mut o, &d).unwrap_err(), Error::BadKind);
    }

    #[test]
    fn ukuran() {
        let mut o = Opener::new(&key(7));
        let d = seal(&mut Sealer::new(&key(7), S1), b"");
        assert_eq!(d.len(), HEADER + TAG);
        for n in 0..d.len() {
            let err = open(&mut o, &d[..n]).unwrap_err();
            assert_eq!(err, Error::TooShort, "panjang {n}");
        }
        assert!(open(&mut o, &d).is_ok(), "isi kosong sah");
        let err = open(&mut o, &[0u8; MAX_DATAGRAM + 1]).unwrap_err();
        assert_eq!(err, Error::TooLong);

        let mut s = Sealer::new(&key(7), S2);
        let big = vec![9u8; MAX_PAYLOAD];
        let d = seal(&mut s, &big);
        assert_eq!(d.len(), MAX_DATAGRAM);
        assert_eq!(open(&mut o, &d).unwrap().1, big);
        let mut out = Vec::new();
        let too_big = vec![9u8; MAX_PAYLOAD + 1];
        assert_eq!(s.seal(Kind::Voice, &too_big, &mut out), Err(Error::TooLong));
    }

    #[test]
    fn ulangan_ditolak() {
        let mut s = Sealer::new(&key(7), S1);
        let mut o = Opener::new(&key(7));
        let d = seal(&mut s, b"a");
        assert!(open(&mut o, &d).is_ok());
        assert_eq!(open(&mut o, &d).unwrap_err(), Error::Replay);
    }

    #[test]
    fn tidak_berurutan_dalam_jendela_diterima_sekali() {
        let mut s = Sealer::new(&key(7), S1);
        let mut o = Opener::new(&key(7));
        let d: Vec<_> = (0..5).map(|_| seal(&mut s, b"a")).collect();
        for i in [0, 4, 2, 1, 3] {
            assert!(open(&mut o, &d[i]).is_ok(), "paket {i}");
        }
        for (i, p) in d.iter().enumerate() {
            assert_eq!(open(&mut o, p).unwrap_err(), Error::Replay, "paket {i}");
        }
    }

    #[test]
    fn lebih_tua_dari_jendela_ditolak() {
        let mut s = Sealer::new(&key(7), S1);
        let mut o = Opener::new(&key(7));
        let d: Vec<_> = (0..=WINDOW + 1).map(|_| seal(&mut s, b"a")).collect();
        let last = d.len() - 1;
        let w = WINDOW as usize;
        assert!(open(&mut o, &d[last]).is_ok());
        // Tepat di tepi jendela: 63 di belakang masih diterima, 64 tidak.
        assert!(open(&mut o, &d[last - (w - 1)]).is_ok());
        assert_eq!(open(&mut o, &d[last - w]).unwrap_err(), Error::Replay);
        assert_eq!(open(&mut o, &d[0]).unwrap_err(), Error::Replay);
    }

    #[test]
    fn lompatan_besar_lalu_ulangan() {
        let mut s = Sealer::new(&key(7), S1);
        let mut o = Opener::new(&key(7));
        let first = seal(&mut s, b"a");
        assert!(open(&mut o, &first).is_ok());
        s.seq = 1_000_000;
        let far = seal(&mut s, b"a");
        assert!(open(&mut o, &far).is_ok());
        assert_eq!(open(&mut o, &far).unwrap_err(), Error::Replay);
        assert_eq!(open(&mut o, &first).unwrap_err(), Error::Replay);
    }

    #[test]
    fn dua_sesi_tidak_saling_mengganggu() {
        let mut a = Sealer::new(&key(7), S1);
        let mut b = Sealer::new(&key(7), S2);
        let mut o = Opener::new(&key(7));
        let (da, db) = (seal(&mut a, b"a"), seal(&mut b, b"b"));
        assert_eq!(open(&mut o, &da).unwrap().1, b"a");
        assert_eq!(open(&mut o, &db).unwrap().1, b"b");
        assert_eq!(open(&mut o, &da).unwrap_err(), Error::Replay);
        assert_eq!(open(&mut o, &db).unwrap_err(), Error::Replay);
    }

    #[test]
    fn paket_palsu_tidak_mengubah_catatan() {
        let mut s = Sealer::new(&key(7), S1);
        let mut o = Opener::new(&key(7));
        let d0 = seal(&mut s, b"a");
        // Penyerang tanpa kunci mengirim header sesi sama dengan nomor urut sangat besar.
        let mut fake = d0.clone();
        fake[20..28].copy_from_slice(&u64::MAX.to_be_bytes());
        assert_eq!(open(&mut o, &fake).unwrap_err(), Error::BadTag);
        assert!(o.sessions.is_empty());
        assert!(open(&mut o, &d0).is_ok(), "paket asli tetap diterima");
    }

    #[test]
    fn tabel_sesi_dibatasi() {
        let mut o = Opener::new(&key(7));
        let total = MAX_SESSIONS as u8 + 10;
        for i in 0..total {
            let d = seal(&mut Sealer::new(&key(7), [i; 16]), b"a");
            assert!(open(&mut o, &d).is_ok());
            assert!(o.sessions.len() <= MAX_SESSIONS);
        }
        // Yang terbuang adalah yang paling lama tidak dipakai.
        assert!(o.sessions.iter().any(|s| s.id == [total - 1; 16]));
        assert!(!o.sessions.iter().any(|s| s.id == [0; 16]));
    }

    #[test]
    fn tabel_sesi_muat_dua_per_pc() {
        // 32 PC x (sinyal + suara) = 64 sesi, dan masih ada cadangan.
        let mut o = Opener::new(&key(7));
        for i in 0..64u8 {
            let d = seal(&mut Sealer::new(&key(7), [i; 16]), b"a");
            assert!(open(&mut o, &d).is_ok());
        }
        // Sinyal terus datang; sesi suara yang lama tidak boleh terbuang oleh 64 sesi lain.
        for i in 64..120u8 {
            let d = seal(&mut Sealer::new(&key(7), [i; 16]), b"a");
            assert!(open(&mut o, &d).is_ok());
        }
        assert!(o.sessions.iter().any(|s| s.id == [0; 16]));
        assert_eq!(MAX_SESSIONS, 128);
    }

    #[test]
    fn nomor_urut_habis() {
        let mut s = Sealer::new(&key(7), S1);
        s.seq = u64::MAX;
        let mut out = Vec::new();
        assert_eq!(
            s.seal(Kind::Voice, b"a", &mut out),
            Err(Error::SeqExhausted)
        );
        assert!(out.is_empty());
        assert_eq!(s.seq, u64::MAX);
        s.seq = u64::MAX - 1;
        assert_eq!(s.seal(Kind::Voice, b"a", &mut out), Ok(()));
    }

    #[test]
    fn seal_tidak_mengalokasi_ulang() {
        let mut s = Sealer::new(&key(7), S1);
        let mut out = Vec::with_capacity(MAX_DATAGRAM);
        let ptr = out.as_ptr();
        s.seal(Kind::Voice, &[0u8; MAX_PAYLOAD], &mut out).unwrap();
        assert_eq!(out.as_ptr(), ptr);
    }

    #[test]
    fn kata_sandi() {
        let short = Key::from_passphrase("1234567").unwrap_err();
        assert_eq!(short, Error::PassphraseTooShort);
        assert!(Key::from_passphrase("12345678").is_ok());
        let a = Key::from_passphrase("kata sandi panjang").unwrap();
        let b = Key::from_passphrase("kata sandi panjang").unwrap();
        let c = Key::from_passphrase("kata sandi lainnya").unwrap();
        let d = seal(&mut Sealer::new(&a, S1), b"halo");
        assert!(open(&mut Opener::new(&b), &d).is_ok());
        assert_eq!(open(&mut Opener::new(&c), &d).unwrap_err(), Error::BadTag);
        assert_eq!(format!("{a:?}"), "Key(..)");
    }

    #[test]
    fn sampah_tidak_membuat_panic() {
        let mut o = Opener::new(&key(7));
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let mut buf = vec![0u8; MAX_DATAGRAM + 64];
        let valid = seal(&mut Sealer::new(&key(7), S1), b"halo");
        for round in 0..4000usize {
            for b in buf.iter_mut() {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *b = x as u8;
            }
            let n = (x as usize) % buf.len();
            // Separuh percobaan memakai header yang sah supaya lolos sampai cek tag.
            if round % 2 == 0 && n >= 4 {
                buf[..4].copy_from_slice(&valid[..4]);
            }
            assert!(open(&mut o, &buf[..n]).is_err());
        }
    }
}
