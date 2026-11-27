//! Tanda tangan installer Zov (Ed25519). Kunci rahasia hanya di PC pengembang, di luar repo.
//!
//!   cargo run --release --example sign -- keygen <berkas-kunci>
//!       sekali saja: membuat kunci (gagal kalau berkas sudah ada) dan mencetak kunci publik
//!       yang ditanam di `src/update.rs` (`PUBLIC_KEY`).
//!   cargo run --release --example sign -- sign <berkas-kunci> <installer.exe> <versi>
//!       menulis `<installer.exe>.sig` (64 byte) untuk diunggah bersama installer. `<versi>` =
//!       versi rilis tanpa `v` (sama dengan tag rilis), ikut ditandatangani.

use ed25519_dalek::{Signer, SigningKey};
use std::error::Error;
use std::io::Write;

fn key_from(path: &str) -> Result<SigningKey, Box<dyn Error>> {
    let seed: [u8; 32] = std::fs::read(path)?
        .try_into()
        .map_err(|_| "berkas kunci harus 32 byte")?;
    Ok(SigningKey::from_bytes(&seed))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["keygen", path] => {
            let mut seed = [0u8; 32];
            getrandom::getrandom(&mut seed).map_err(|e| format!("RNG sistem: {e}"))?;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)?
                .write_all(&seed)?;
            let key = SigningKey::from_bytes(&seed);
            println!("kunci publik: {}", hex(key.verifying_key().as_bytes()));
        }
        ["sign", key, file, version] => {
            let key = key_from(key)?;
            let data = std::fs::read(file)?;
            let sig = key.sign(&zov::update::signed_message(version, &data));
            if !zov::update::verify(version, &data, &sig.to_bytes()) {
                return Err("tanda tangan tidak cocok dengan kunci publik di src/update.rs".into());
            }
            std::fs::write(format!("{file}.sig"), sig.to_bytes())?;
            println!("ditandatangani: {file}.sig");
        }
        _ => {
            return Err(
                "pakai: sign keygen <berkas-kunci> | sign sign <berkas-kunci> <installer> <versi>"
                    .into(),
            )
        }
    }
    Ok(())
}
