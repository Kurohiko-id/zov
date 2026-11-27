//! Jalan saat Windows start: nilai `Zov` di `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! berisi `"<path exe>"`. Langsung ke registry, bukan config.

use std::path::Path;
use windows_sys::w;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};

/// Data nilai Run: path exe dalam tanda kutip.
fn desired(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

/// Kunci Run yang terbuka; ditutup saat di-drop.
struct Run(HKEY);

impl Run {
    fn open() -> Result<Run, u32> {
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: nama kunci statis berakhiran nol; `key` ditulis hanya kalau berhasil.
        let r = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
                0,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                &mut key,
            )
        };
        if r == ERROR_SUCCESS {
            Ok(Run(key))
        } else {
            Err(r)
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        // SAFETY: `self.0` dibuka oleh `open` dan hanya ditutup di sini.
        unsafe { RegCloseKey(self.0) };
    }
}

/// Nilai `Zov` ada?
pub fn enabled() -> bool {
    let Ok(run) = Run::open() else {
        return false;
    };
    // SAFETY: semua pointer hasil boleh null (hanya cek keberadaan).
    let r = unsafe {
        RegQueryValueExW(
            run.0,
            w!("Zov"),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    r == ERROR_SUCCESS
}

/// Pasang (path exe ini) atau hapus nilainya. Galat = kode Win32.
pub fn set(on: bool) -> Result<(), u32> {
    let run = Run::open()?;
    let r = if on {
        let exe = std::env::current_exe().map_err(|_| 1u32)?;
        let data: Vec<u8> = desired(&exe)
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        let len = u32::try_from(data.len()).map_err(|_| 1u32)?;
        // SAFETY: `data` hidup selama panggilan; `len` = panjangnya dalam byte (REG_SZ + nol).
        unsafe { RegSetValueExW(run.0, w!("Zov"), 0, REG_SZ, data.as_ptr(), len) }
    } else {
        // SAFETY: nama statis berakhiran nol.
        match unsafe { RegDeleteValueW(run.0, w!("Zov")) } {
            ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
            e => e,
        }
    };
    if r == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nilai_run_dikutip() {
        assert_eq!(
            desired(Path::new(r"C:\Program Files\Zov\zov.exe")),
            r#""C:\Program Files\Zov\zov.exe""#
        );
    }
}
