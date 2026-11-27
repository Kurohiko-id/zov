<p align="center"><img src="assets/banner-id.png" alt="Zov: tahan mic di taskbar untuk bicara ke PC lain di jaringanmu" width="100%"></p>

<h1 align="center">Zov</h1>

<p align="center">
  <a href="https://kurohiko.id">kurohiko.id</a> ·
  <a href="https://ko-fi.com/kurohikoid">Traktir kopi di Ko-fi</a> ·
  <a href="https://saweria.co/Kurohiko">Donasi via Saweria</a> ·
  <a href="https://kurohikotopup.com">Top up game di KurohikoTopUp</a>
</p>

<p align="center"><a href="README.md">English</a> · <b>Bahasa Indonesia</b></p>

---

**Tahan untuk ngomong, antar PC di rumahmu.**

Zov adalah intercom tahan-untuk-ngomong antar PC Windows di satu jaringan lokal. Tahan mic di taskbar (atau hotkey), ngomong, lepas. PC lain langsung dengar. Tanpa server, tanpa akun: PC saling menemukan sendiri di jaringan, dan hanya PC dengan kata sandi yang sama yang bisa saling dengar.

Dibuat untuk setup yang salah satu PC-nya streaming: suaramu ke ruangan sebelah tidak pernah ikut masuk ke stream.

## Fitur

- **Tahan untuk ngomong**: tahan widget mic di taskbar atau hotkey (F1–F24). Lepas, mic langsung tertutup. Tidak ada mode mic terbuka.
- **Pilih siapa yang dengar**: satu PC, atau semua PC sekaligus. Tiap PC bisa punya hotkey sendiri.
- **Menemukan PC lain sendiri** di jaringan lokal. Alamat tetap per PC tersedia sebagai cadangan.
- **Terkunci kata sandi bersama**: tiap paket dienkripsi dan dicek sebelum diputar. Suara tetap di jaringan lokal dan tidak pernah lewat internet.
- **Aman untuk stream**: Zov memutar suara masuk ke device output-nya sendiri, tidak pernah ke device default Windows, selama kamu live atau merekam. Kalau device itu hilang saat stream, intercom dibisukan, bukan bocor.
- **Lebih pelan saat streaming**: membaca OBS (WebSocket) dan Elgato Wave Link untuk mengecilkan suara masuk saat live lewat speaker, dan tetap normal saat pakai headphone.
- **Pause**: dari menu tray, pause 15 menit, 1 jam, 8 jam, atau sampai dilanjutkan. Selama pause Zov tidak memutar dan tidak mengirim suara, dan PC lain melihat "(pause)". Tetap pause setelah restart.
- **Jadwal**: atur jam dan hari aktif. Di luar jadwal Zov pause sendiri.
- **Ambil alih tombol atau berbagi**: bawaannya hotkey milik Zov. Matikan, dan tombolnya tetap sampai ke aplikasi lain.
- **Halaman Perangkat**: lihat PC mana saja yang terhubung.
- **Widget taskbar di semua monitor**, satu monitor, atau disembunyikan (hotkey saja). Icon tray menunjukkan status: putih = diam, oranye = bicara, hijau = ada suara masuk, abu-abu = pause.
- **Jalankan sebagai administrator** supaya hotkey tetap jalan saat game atau aplikasi admin aktif.
- **Ringan**: satu exe, di bawah 30 MB RAM saat diam, dan tidur kalau tidak ada yang ngomong. Bahasa Indonesia dan English.

## Install

Unduh **Zov-Setup.exe** dari [Releases](../../releases/latest) dan pasang di tiap PC. Installer menanyakan "Pasang untuk semua pengguna" (perlu untuk **Jalankan sebagai administrator**) atau "Pasang hanya untuk saya" (tanpa hak admin).

> **Windows SmartScreen:** rilis belum ditandatangani kode, jadi Windows bisa menampilkan "Windows protected your PC". Klik **More info → Run anyway**.

Saat pertama dibuka, Zov langsung membuka Settings. Di tiap PC:

1. **Umum**: beri nama PC.
2. **Perangkat**: isi **kata sandi yang sama** di semua PC. Pakai kalimat panjang, 4 kata atau lebih.
3. **Tombol**: pilih tombol untuk "Semua PC" atau untuk tiap PC.
4. Simpan. Dalam beberapa detik PC saling muncul di menu masing-masing.

Atur jaringanmu ke **Private** di setelan Windows. **Pasang untuk semua pengguna** menambahkan aturan Windows Firewall untuk Zov (UDP, hanya jaringan privat); dengan **Pasang hanya untuk saya**, izinkan Zov saat Windows Firewall bertanya.

### Hotkey tidak jalan di game atau OBS?

Windows tidak mengizinkan aplikasi biasa membaca tombol saat aplikasi yang jalan sebagai administrator sedang aktif (sebagian game, OBS sebagai admin, Task Manager). Nyalakan **Settings → Umum → Jalankan sebagai administrator**. Izin diminta sekali saat dinyalakan, tanpa jendela izin tiap login. Butuh akun administrator Windows dan pilihan **Pasang untuk semua pengguna**.

## Config

Settings menulis semuanya untukmu. Kalau lebih suka berkas teks, letaknya di `%APPDATA%\Zov\zov.conf`:

```
# baris berawalan # diabaikan
nama = PC-Studio
kata_sandi = <kalimat panjang milikmu>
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

| Kunci | Arti |
|---|---|
| `nama` | Nama PC, 1–32 byte. Bawaan: nama komputer Windows. |
| `kata_sandi` | Kata sandi bersama, minimal 8 karakter. Sama di semua PC. |
| `port` | Port UDP, bawaan `47800`. |
| `hotkey.semua`, `hotkey.<PC>` | F1–F24 untuk bicara ke semua PC atau ke satu PC. |
| `ip.<PC>` | Alamat LAN cadangan untuk PC yang tidak ditemukan otomatis. |
| `volume.normal`, `volume.kecil` | Volume suara masuk dalam persen: normal, dan saat live lewat speaker. |
| `output`, `mic` | Nama device output dan mic Windows. Kosong = device default. |
| `obs.port`, `obs.kata_sandi` | OBS WebSocket di PC ini. |
| `widget` | `semua` (semua monitor), `sembunyi`, atau `DISPLAY<n>`. |
| `jadwal`, `jadwal.hari` | Jam aktif (`HH:MM-HH:MM`, boleh lewat tengah malam) dan hari (`sen,sel,rab,kam,jum,sab,min`). |
| `tombol.ambil` | `ya`: hotkey milik Zov. `tidak`: tombol tetap sampai ke aplikasi lain. |
| `bahasa` | `otomatis`, `id`, atau `en`. |

Config yang salah membuat Zov berhenti dengan pesan yang menyebut barisnya. Kata sandi tidak pernah ditulis ke log.

## Privasi

Halo, aku Kurohiko, developer Zov. Aku sangat menghargai privasi kalian.

Supaya Zov bisa terus berkembang ke arah yang tepat, aku butuh beberapa data dasar: berapa orang yang menginstal, fitur apa saja yang dipakai, dan versi Windows apa yang kalian gunakan. Dari situ aku bisa melihat apa yang layak ditingkatkan, dan apa yang ternyata jarang dipakai.

Semua data ini **sepenuhnya anonim**. Aku tidak tahu siapa yang menginstal Zov, dan tidak tahu siapa yang memakai fitur apa. Hanya versi terpasang (dari installer) yang mengirim; build yang kalian compile sendiri tidak mengirim apa pun.

**Yang dikirim:**

- ID acak yang dibuat saat Zov pertama kali dibuka. ID ini tidak terhubung ke akun, nama, atau perangkat kalian.
- Versi Zov, versi Windows, arsitektur CPU (x64/arm64), dan bahasa sistem Windows.
- Negara, diperkirakan dari koneksi. Alamat IP tidak disimpan.
- Catatan saat Zov dipasang, diperbarui, dan dibuka (paling banyak sekali sehari).
- Fitur yang dipakai, tiap fitur dihitung paling banyak sekali sehari, jadi tidak ada catatan per klik: bicara dari widget taskbar atau icon tray, bicara dengan hotkey, OBS tersambung, bahasa Zov, dan setelan widget.
- Pesan crash kalau Zov mengalami masalah. Semua path folder dibuang, nama pengguna dan nama PC disamarkan.

**Yang tidak pernah dikirim:** nama PC, siapa yang kalian ajak bicara, alamat IP atau port, kata sandi atau kunci, isi config atau log, path berkas, nama monitor, dan audio.

Data dikirim ke server milikku sendiri (`dash.kurohiko.id`), tidak dijual, dan tidak dibagikan ke pihak lain. Kode pengirimnya terbuka di [`src/stats.rs`](src/stats.rs). Kalau tetap tidak ingin mengirim apa pun, blokir `dash.kurohiko.id` di firewall atau file hosts. Zov tetap berjalan normal.

## Build dari source

Butuh Rust (stable, toolchain MSVC) di Windows 10/11.

```
cargo build --release
```

Hasilnya di `target/release/zov.exe`. Installer dibuat dengan Inno Setup: `powershell -File installer/build.ps1`.

## Dukungan

Bug dan ide: [buka issue](../../issues), atau pakai **Settings → Tentang → Laporkan masalah**. Lampirkan `zov.log` (**Settings → Tentang → Log → Buka folder**) kalau bisa, setelah dicek dulu: log berisi nama PC dan alamat LAN.

Kalau Zov menghemat langkahmu ke ruangan sebelah, kamu bisa [traktir kopi di Ko-fi](https://ko-fi.com/kurohikoid), [donasi di Saweria](https://saweria.co/Kurohiko), atau top up game di [KurohikoTopUp](https://kurohikotopup.com).

Jendela Settings dibuat dengan [Slint](https://slint.dev) di bawah Slint Royalty-free License.
