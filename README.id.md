<p align="center"><img src="assets/banner-id.png" alt="Zov: tahan mic di taskbar untuk bicara ke PC lain di jaringanmu" width="100%"></p>

<h1 align="center">Zov</h1>

<p align="center">
  <a href="https://kurohiko.id">kurohiko.id</a> ·
  <a href="https://ko-fi.com/kurohikoid">Traktir kopi di Ko-fi</a> ·
  <a href="https://saweria.co/Kurohiko">Dukung lewat Saweria</a> ·
  <a href="https://kurohikotopup.com">Top up game di KurohikoTopUp</a>
</p>

<p align="center"><a href="README.md">English</a> · <b>Bahasa Indonesia</b></p>

---

**Tahan buat ngomong, antar PC di rumah.**

Halo, gue Kurohiko. Di rumah atau studio, gue punya beberapa PC di satu jaringan lokal—dan salah satunya sering banget dipake buat live streaming.

Masalahnya, kalau mau ngomong atau manggil orang di ruangan sebelah, teriak-teriak tuh capek dan ganggu banget. Mau pake Discord atau voice call cuma buat ngomong sepatah dua kata juga ribet. Belum lagi pas lagi live stream: suara obrolan dari ruangan sebelah bisa tiba-tiba bocor ke speaker dan masuk ke mic streaming, atau malah nyelonong masuk ke audio mix stream.

Zov gue bikin buat beresin itu semua. Konsepnya sesimpel walkie-talkie atau intercom: cukup tahan widget mic di taskbar (atau pencet hotkey), ngomong, terus lepas. PC di ruangan sebelah langsung denger seketika. Nggak pake server, nggak pake akun, dan dijamin aman: suara lo nggak bakal bocor ke stream.

## Fitur

- **Tahan buat ngomong (Push-to-Talk)**: tinggal tahan widget mic di taskbar atau hotkey (F1–F24). Pas dilepas, mic langsung nutup. Nggak ada ceritanya mic kebuka terus tanpa sengaja (*no open-mic*).
- **Bisa pilih siapa yang denger**: bisa ngomong ke satu PC tertentu, atau broadcast ke semua PC sekaligus. Tiap PC bisa dikasih hotkey masing-masing.
- **Nemu PC lain otomatis**: PC di jaringan lokal (LAN) bakal saling deteksi otomatis. Kalau butuh, alamat IP statis per PC juga tetep bisa diatur manual buat cadangan.
- **Terkunci kata sandi bersama**: tiap paket suara dienkripsi dan diverifikasi sebelum diputar. Audio cuma muter di jaringan lokal rumah lo, nggak pernah lewat internet sama sekali.
- **Aman buat streamer (*Stream-Safe*)**: Zov memutar audio masuk ke device output khususnya sendiri, bukan ke default output Windows pas lo lagi live atau recording. Kalau device itu tiba-tiba dicabut atau mati pas stream, Zov bakal otomatis ngebisuin suara intercom—bukan malah bocor ke speaker.
- **Mengecil otomatis pas streaming**: Zov bisa baca status OBS (lewat WebSocket) dan Elgato Wave Link. Pas lo lagi live dan dengerin lewat speaker, suara intercom otomatis dikecilin biar nggak bocor ke mic streaming. Kalau lagi pake headphone, volumenya tetep normal.
- **Fitur Pause**: lagi butuh hening atau pengen fokus? Tinggal pause lewat menu tray (15 menit, 1 jam, 8 jam, atau sampai di-resume manual). Selama pause, Zov nggak bakal ngirim ataupun muter suara, dan PC lain bakal ngeliat status lo "(pause)". Setelan pause tetep awet biarpun PC di-restart.
- **Jadwal aktif**: lo bisa atur jam dan hari apa aja Zov aktif. Di luar jadwal, Zov otomatis pause sendiri.
- **Kuasai tombol atau berbagi**: secara bawaan hotkey bakal dikuasai penuh oleh Zov. Tapi kalau mau tombolnya tetep tembus ke aplikasi lain pas dipencet, tinggal matikan opsi ini.
- **Halaman Perangkat**: pantau PC mana aja yang lagi terhubung dan aktif di jaringan.
- **Widget taskbar di semua monitor**: bisa tampil di semua monitor, satu monitor aja, atau disembunyikan (cukup pake hotkey). Ikon tray juga ngasih indikator status: putih = standby/diam, oranye = lagi ngomong, hijau = ada suara masuk, abu-abu = pause.
- **Jalankan sebagai administrator**: bikin hotkey tetep jalan lancar biarpun lo lagi fokus di dalam game atau aplikasi yang jalan dengan hak administrator.
- **Super ringan**: cuma satu file `.exe`, makan RAM di bawah 30 MB pas diam, dan otomatis tidur kalau nggak ada yang ngomong. Tersedia dalam Bahasa Indonesia dan English.

## Instalasi

Unduh **Zov-Setup.exe** dari [Releases](../../releases/latest) lalu pasang di tiap PC. Installer bakal nawarin dua opsi: "Pasang untuk semua pengguna" (wajib dipilih kalau mau pake fitur **Jalankan sebagai administrator**) atau "Pasang hanya untuk saya" (tanpa butuh akses admin).

> **Windows SmartScreen:** Karena rilis ini belum ditandatangani sertifikat digital (*code-signed*), Windows mungkin bakal nampilin peringatan "Windows protected your PC". Nggak usah panik, cukup klik **More info → Run anyway**.

Pas pertama kali dibuka, Zov bakal langsung nampilin jendela Settings. Di tiap PC, cukup atur:

1. **Umum**: kasih nama buat PC lo (misal: *PC-Studio*, *PC-Kamar*).
2. **Perangkat**: masukkan **kata sandi yang sama** di semua PC. Pakai kalimat panjang yang gampang diingat tapi susah ditebak (minimal 4 kata biar aman).
3. **Tombol**: tentukan hotkey buat ngomong ke "Semua PC" atau ke PC tertentu.
4. Klik Simpan. Dalam hitungan detik, PC bakal otomatis saling nemuin dan muncul di menu masing-masing.

Pastikan tipe jaringan di Windows lo udah diatur ke **Private network**. Kalau lo pilih **Pasang untuk semua pengguna**, installer bakal otomatis nambahin aturan Windows Firewall buat Zov (UDP, khusus jaringan privat). Kalau pilih **Pasang hanya untuk saya**, cukup klik Allow pas Windows Firewall minta izin.

### Hotkey nggak jalan pas main game atau buka OBS?

Windows secara bawaan ngeblokir aplikasi biasa buat baca input tombol kalau aplikasi yang lagi aktif berjalan dengan hak administrator (misalnya beberapa game, OBS as admin, atau Task Manager).

Tinggal nyalain opsi **Settings → Umum → Jalankan sebagai administrator**. Izin admin cuma diminta sekali pas pertama kali diaktifkan, jadi nggak bakal muncul popup UAC yang ganggu tiap kali login Windows. Fitur ini butuh akun administrator Windows dan installer yang dipasang lewat opsi **Pasang untuk semua pengguna**.

## Pengaturan via File Config

Menu Settings di aplikasi udah nanganin semuanya buat lo. Tapi kalau lo tipe yang lebih suka ngoprek file teks langsung, file konfigurasinya ada di `%APPDATA%\Zov\zov.conf`:

```ini
# Baris yang diawali tanda # diabaikan
nama = PC-Studio
kata_sandi = <kalimat panjang rahasia lo>
hotkey.semua = F9
hotkey.PC-Kasir = F1
ip.PC-Kasir = 192.168.1.20
volume.normal = 100
volume.kecil = 30
output = Zov (Elgato Virtual Audio)
jadwal = 08:00-23:00
jadwal.hari = sen,sel,rab,kam,jum
tombol.ambil = ya
```

| Kunci | Penjelasan |
|---|---|
| `nama` | Nama PC (1–32 karakter). Default: nama komputer Windows lo. |
| `kata_sandi` | Kata sandi bersama (minimal 8 karakter). Wajib sama persis di semua PC. |
| `port` | Port UDP yang dipakai, default `47800`. |
| `hotkey.semua`, `hotkey.<PC>` | Tombol F1–F24 buat ngomong ke semua PC atau ke PC tertentu. |
| `ip.<PC>` | Alamat IP LAN cadangan kalau PC tujuan gagal terdeteksi otomatis. |
| `volume.normal`, `volume.kecil` | Persentase volume suara masuk: saat kondisi normal, dan saat live lewat speaker. |
| `output`, `mic` | Nama device output dan mic di Windows. Kosongkan untuk pakai device default. |
| `obs.port`, `obs.kata_sandi` | Pengaturan OBS WebSocket di PC ini. |
| `widget` | Posisi widget taskbar: `semua` (semua monitor), `sembunyi`, atau `DISPLAY<n>`. |
| `jadwal`, `jadwal.hari` | Jam aktif (`HH:MM-HH:MM`, bisa lewat tengah malam) dan hari (`sen,sel,rab,kam,jum,sab,min`). |
| `tombol.ambil` | `ya`: hotkey dikuasai penuh oleh Zov. `tidak`: tombol tetap diteruskan ke aplikasi lain. |
| `bahasa` | Pilihan bahasa: `otomatis`, `id`, atau `en`. |

Kalau ada baris config yang keliru, Zov bakal ngasih tau nomor barisnya pas dijalankan. Kata sandi lo juga nggak bakal pernah ditulis ke dalam file log.

## Privasi

Halo, aku Kurohiko, developer Zov. Aku sangat menghargai privasi kalian.

Supaya Zov bisa terus berkembang ke arah yang tepat, aku butuh beberapa data dasar: berapa orang yang menginstal, fitur apa saja yang dipakai, dan versi Windows apa yang kalian gunakan. Dari situ aku bisa melihat apa yang layak ditingkatkan, dan apa yang ternyata jarang dipakai.

Semua data ini **sepenuhnya anonim**. Aku tidak tahu siapa yang menginstal Zov, dan tidak tahu siapa yang memakai fitur apa. Hanya versi terpasang (dari installer) yang mengirim data; build yang kalian compile sendiri tidak mengirim apa pun.

**Yang dikirim:**

- ID acak yang dibuat saat Zov pertama kali dibuka. ID ini tidak terhubung ke akun, nama, atau perangkat kalian.
- Versi Zov, versi Windows, arsitektur CPU (x64/arm64), dan bahasa sistem Windows.
- Negara, diperkirakan dari koneksi. Alamat IP tidak disimpan.
- Catatan saat Zov dipasang, diperbarui, dan dibuka (paling banyak sekali sehari).
- Fitur yang dipakai (dihitung paling banyak sekali sehari, tanpa catatan per klik): bicara dari widget taskbar atau icon tray, bicara dengan hotkey, OBS tersambung, bahasa Zov, dan setelan widget.
- Pesan crash kalau Zov mengalami masalah. Semua path folder dibuang, nama pengguna dan nama PC disamarkan.

**Yang tidak pernah dikirim:** nama PC, siapa yang kalian ajak bicara, alamat IP atau port, kata sandi atau kunci, isi config atau log, path berkas, nama monitor, dan data audio apa pun.

Data dikirim ke server milikku sendiri (`dash.kurohiko.id`), tidak dijual, dan tidak dibagikan ke pihak lain. Kode pengirimnya terbuka di [`src/stats.rs`](src/stats.rs). Kalau tetap tidak ingin mengirim apa pun, blokir `dash.kurohiko.id` di firewall atau file hosts. Zov tetap berjalan normal.

## Build dari Source

Kalau mau compile sendiri, kamu butuh Rust (stable, toolchain MSVC) di Windows 10/11:

```powershell
cargo build --release
```

File exe hasil build ada di `target/release/zov.exe`. Kalau mau bikin installer-nya sendiri pakai Inno Setup, jalankan:

```powershell
powershell -File installer/build.ps1
```

## Dukungan

Punya laporan bug atau ide fitur? Silakan [buka issue di GitHub](../../issues) atau lewat menu **Settings → Tentang → Laporkan masalah**. Kalau bisa, lampirkan juga file `zov.log` (**Settings → Tentang → Log → Buka folder**) setelah dicek terlebih dahulu (log berisi nama PC dan alamat LAN lokal).

Kalau Zov menghemat langkahmu ke ruangan sebelah dan bikin hidupmu lebih praktis, kamu bisa [traktir kopi di Ko-fi](https://ko-fi.com/kurohikoid), [dukung lewat Saweria](https://saweria.co/Kurohiko), atau top up game favoritmu di [KurohikoTopUp](https://kurohikotopup.com).

Jendela Settings dibuat dengan [Slint](https://slint.dev) di bawah lisensi Slint Royalty-free License.
