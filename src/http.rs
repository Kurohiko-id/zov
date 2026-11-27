//! HTTPS minimal lewat WinHTTP, blocking: POST statistik (`stats`) dan GET cek/unduh update
//! (`update`). Host dan jalur dari pemanggil, port 443. Hanya dipanggil dari thread latar.

use std::ffi::c_void;
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
    WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION,
    WINHTTP_QUERY_STATUS_CODE,
};

/// Batas body kiriman dan balasan yang dibaca.
pub const MAX_BODY: usize = 4096;

/// Handle WinHTTP yang ditutup otomatis.
struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: handle valid milik kita, ditutup tepat sekali.
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Satu permintaan HTTPS (port 443). `max` = batas balasan: `truncate` memotong diam-diam di batas
/// (statistik), kalau tidak balasan yang lebih besar dari `max` dianggap gagal (cek rilis, unduhan).
/// `timeout_ms` berlaku per fase. Redirect tidak pernah diikuti WinHTTP: balasan 3xx dikembalikan
/// beserta `Location`, dan pemanggil yang memutuskan (host diperiksa daftar putih).
pub struct Req<'a> {
    pub verb: &'a str,
    pub host: &'a str,
    pub path: &'a str,
    pub headers: &'a str,
    pub body: &'a [u8],
    pub timeout_ms: i32,
    pub max: usize,
    pub truncate: bool,
}

/// Balasan: kode status, isi, dan header `Location` (hanya untuk 3xx, kalau ada).
pub struct Resp {
    pub code: u32,
    pub body: Vec<u8>,
    pub location: Option<String>,
}

/// Jalankan `r`. Hasil: kode status dan balasan; `None` = gagal, tanpa detail. `progress` dipanggil
/// tiap potongan dengan (byte diterima, Content-Length kalau ada).
pub fn request(r: &Req, progress: &mut dyn FnMut(u64, Option<u64>)) -> Option<Resp> {
    if r.body.len() > MAX_BODY {
        return None;
    }
    let (agent, host, path, verb) = (wide("Zov"), wide(r.host), wide(r.path), wide(r.verb));
    let hdr: Vec<u16> = r.headers.encode_utf16().collect();
    let hdr_len = u32::try_from(hdr.len()).ok()?;
    let body_len = u32::try_from(r.body.len()).ok()?;
    let timeout_ms = r.timeout_ms;
    // SAFETY: semua string diakhiri nol (header memakai panjang eksplisit) dan hidup sampai
    // fungsi selesai; body dikirim lengkap (optional = total = panjangnya) selama `r.body` hidup;
    // handle dibungkus `Handle` supaya selalu ditutup, dan hasil null selalu dicek.
    unsafe {
        let session = Handle(WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        ));
        if session.0.is_null() {
            return None;
        }
        if WinHttpSetTimeouts(session.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms) == 0 {
            return None;
        }
        let conn = Handle(WinHttpConnect(session.0, host.as_ptr(), 443, 0));
        if conn.0.is_null() {
            return None;
        }
        let req = Handle(WinHttpOpenRequest(
            conn.0,
            verb.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if req.0.is_null() {
            return None;
        }
        // Tanpa redirect otomatis: balasan hanya dari host yang diminta. Gagal dipasang = gagal.
        let never: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        if WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            (&never as *const u32).cast(),
            4,
        ) == 0
        {
            return None;
        }
        let hdr_ptr = if hdr.is_empty() {
            std::ptr::null()
        } else {
            hdr.as_ptr()
        };
        if WinHttpSendRequest(
            req.0,
            hdr_ptr,
            hdr_len,
            r.body.as_ptr().cast(),
            body_len,
            body_len,
            0,
        ) == 0
            || WinHttpReceiveResponse(req.0, std::ptr::null_mut()) == 0
        {
            return None;
        }
        let mut code = 0u32;
        let mut n = size_of::<u32>() as u32;
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&mut code as *mut u32).cast(),
            &mut n,
            std::ptr::null_mut(),
        ) == 0
        {
            return None;
        }
        if (300..400).contains(&code) {
            // Isi balasan redirect tidak dibaca; `Location` maks 2048 karakter.
            let mut loc = [0u16; 2048];
            let mut n = size_of_val(&loc) as u32;
            let location = (WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_LOCATION,
                std::ptr::null(),
                loc.as_mut_ptr().cast(),
                &mut n,
                std::ptr::null_mut(),
            ) != 0)
                .then(|| String::from_utf16(loc.get(..n as usize / 2).unwrap_or_default()).ok())
                .flatten();
            return Some(Resp {
                code,
                body: Vec::new(),
                location,
            });
        }
        let mut len = 0u32;
        let mut n = size_of::<u32>() as u32;
        let total = (WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&mut len as *mut u32).cast(),
            &mut n,
            std::ptr::null_mut(),
        ) != 0)
            .then_some(u64::from(len));
        // Content-Length yang sudah melewati batas: gagal sebelum membaca apa pun.
        if !r.truncate && total.is_some_and(|t| t > r.max as u64) {
            return None;
        }
        let mut out = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        while !(r.truncate && out.len() >= r.max) {
            let mut got = 0u32;
            if WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut got) == 0 {
                return None;
            }
            if got == 0 {
                break;
            }
            if !r.truncate && out.len() + got as usize > r.max {
                return None;
            }
            out.extend_from_slice(buf.get(..got as usize).unwrap_or_default());
            progress(out.len() as u64, total);
        }
        out.truncate(r.max);
        Some(Resp {
            code,
            body: out,
            location: None,
        })
    }
}

/// POST `body` (JSON) ke `https://host/path`, tanpa redirect. Balasan paling banyak `MAX_BODY`
/// byte (sisanya dipotong); `None` = gagal, tanpa detail: pemanggil hanya perlu tahu gagal.
pub fn post(
    host: &str,
    path: &str,
    headers: &str,
    body: &[u8],
    timeout_ms: i32,
) -> Option<(u32, Vec<u8>)> {
    let r = Req {
        verb: "POST",
        host,
        path,
        headers,
        body,
        timeout_ms,
        max: MAX_BODY,
        truncate: true,
    };
    request(&r, &mut |_, _| {}).map(|x| (x.code, x.body))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tanpa jaringan: body di atas batas ditolak sebelum WinHTTP disentuh.
    #[test]
    fn body_terlalu_besar_ditolak() {
        let big = vec![0u8; MAX_BODY + 1];
        assert!(post("example.invalid", "/", "", &big, 1000).is_none());
    }
}
