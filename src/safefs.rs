//! Menulis berkas di folder milik user (`%APPDATA%\Zov`) dengan aman, juga dari proses admin:
//! folder dikunci selama ditulis (tidak bisa di-rename atau dihapus, jadi tidak bisa diganti
//! junction) dan ditolak kalau berupa junction/symlink; berkas dibuat baru setelah nama lamanya
//! dihapus, tanpa mengikuti link. Tanpa ini proses biasa bisa membelokkan tulisan proses admin
//! ke berkas lain.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};

/// Handle folder yang dikunci; dilepas saat di-drop.
pub struct DirLock(HANDLE);

impl Drop for DirLock {
    fn drop(&mut self) {
        // SAFETY: handle dibuka `lock_one` dan hanya ditutup di sini.
        unsafe { CloseHandle(self.0) };
    }
}

fn lock_one(dir: &Path) -> io::Result<DirLock> {
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: path lebar berakhiran nol hidup selama panggilan; tanpa atribut keamanan.
    // Tanpa FILE_SHARE_DELETE: folder tidak bisa di-rename/dihapus selama handle ini hidup.
    // Butuh hak data (FILE_LIST_DIRECTORY): handle yang hanya punya hak atribut tidak ikut
    // pengecekan berbagi akses, jadi rename tetap lolos.
    let h = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let lock = DirLock(h);
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `h` handle sah milik kita; `info` ditulis penuh kalau berhasil.
    if unsafe { GetFileInformationByHandle(h, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    check_attrs(info.dwFileAttributes)?;
    Ok(lock)
}

/// Folder sah: direktori biasa, bukan reparse point (junction, symlink, mount point).
fn check_attrs(attrs: u32) -> io::Result<()> {
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("folder berupa link, ditolak"));
    }
    if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(io::Error::other("bukan folder"));
    }
    Ok(())
}

/// Kunci `dir` dan folder induknya selama guard hidup. Galat = jangan menulis di sana.
pub fn lock_dir(dir: &Path) -> io::Result<Vec<DirLock>> {
    let mut locks = Vec::with_capacity(2);
    if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        locks.push(lock_one(parent)?);
    }
    locks.push(lock_one(dir)?);
    Ok(locks)
}

/// Kunci untuk menulis di `dir`. Proses admin: wajib (galat = jangan menulis). Proses biasa:
/// kunci yang gagal (mis. aplikasi lain memegang folder dengan hak hapus) tidak menghentikan
/// tulisan, karena junction tidak bisa menaikkan hak proses biasa.
pub fn guard(dir: &Path) -> io::Result<Option<Vec<DirLock>>> {
    match lock_dir(dir) {
        Ok(l) => Ok(Some(l)),
        Err(_) if !crate::admin::is_elevated() => Ok(None),
        Err(e) => Err(e),
    }
}

/// Pastikan folder `dir` ada. Proses admin tidak membuat folder: path `%APPDATA%` bisa diubah
/// user, jadi proses admin bisa diarahkan membuat folder di tempat terlindung. Folder Zov selalu
/// sudah dibuat proses biasa sebelum mode admin bisa dinyalakan.
pub fn ensure_dir(dir: &Path) -> io::Result<()> {
    if crate::admin::is_elevated() {
        if dir.is_dir() {
            return Ok(());
        }
        return Err(io::Error::other(
            "folder belum ada (proses admin tidak membuatnya)",
        ));
    }
    std::fs::create_dir_all(dir)
}

/// Buat berkas baru di `path`: nama lama dihapus dulu (link ikut terhapus, bukan targetnya),
/// lalu dibuat dengan `create_new` tanpa mengikuti link. Panggil di dalam `lock_dir` foldernya.
pub fn create_fresh(path: &Path) -> io::Result<File> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("zov-safefs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn atribut_link_dan_berkas_ditolak() {
        assert!(check_attrs(FILE_ATTRIBUTE_DIRECTORY).is_ok());
        assert!(check_attrs(FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT).is_err());
        assert!(check_attrs(0).is_err());
    }

    #[test]
    fn folder_biasa_dikunci_junction_ditolak() {
        let d = tmp("junction");
        let real = d.join("asli");
        std::fs::create_dir(&real).unwrap();
        assert!(lock_dir(&real).is_ok());
        let link = d.join("link");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&real)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        assert!(made, "junction tes gagal dibuat");
        assert!(lock_dir(&link).is_err(), "junction harus ditolak");
        // Folder yang dikunci tidak bisa di-rename (supaya tidak bisa diganti junction).
        let guard = lock_dir(&real).unwrap();
        assert!(std::fs::rename(&real, d.join("pindah")).is_err());
        drop(guard);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn berkas_lama_diganti_baru() {
        let d = tmp("fresh");
        let p = d.join("zov.log");
        std::fs::write(&p, "isi lama yang panjang").unwrap();
        {
            let _g = lock_dir(&d).unwrap();
            let mut f = create_fresh(&p).unwrap();
            f.write_all(b"baru").unwrap();
        }
        let mut s = String::new();
        File::open(&p).unwrap().read_to_string(&mut s).unwrap();
        assert_eq!(s, "baru");
        let _ = std::fs::remove_dir_all(&d);
    }
}
