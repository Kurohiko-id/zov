<p align="center"><img src="assets/banner.png" alt="Zov: hold the mic in the taskbar to talk to another PC on your network" width="100%"></p>

<h1 align="center">Zov</h1>

<p align="center">
  <a href="https://kurohiko.id">kurohiko.id</a> ·
  <a href="https://ko-fi.com/kurohikoid">Buy me a coffee on Ko-fi</a> ·
  <a href="https://saweria.co/Kurohiko">Donate via Saweria</a> ·
  <a href="https://kurohikotopup.com">Game top-ups at KurohikoTopUp</a>
</p>

<p align="center"><b>English</b> · <a href="README.id.md">Bahasa Indonesia</a></p>

---

**Push to talk between the PCs in your home.**

Zov is a push-to-talk intercom for Windows PCs on the same local network. Hold the mic in the taskbar (or a hotkey), talk, let go. The other PC hears you right away. No server, no account: the PCs find each other on the network, and only PCs with the same password can hear each other.

It is made for setups where one PC streams: your voice to the other room never ends up in the stream mix.

## Features

- **Hold to talk**: hold the mic widget in the taskbar or a hotkey (F1–F24). Release and the mic closes. There is no open-mic mode.
- **Pick who hears you**: one PC, or all PCs at once. Each PC can have its own hotkey.
- **Finds the other PCs by itself** on your local network. A fixed address per PC is available as a backup.
- **Locked with a shared password**: every packet is encrypted and checked before anything is played. Voice stays on your local network and never goes over the internet.
- **Stream safe**: Zov plays incoming voice to its own output device, never the Windows default, while you are live or recording. If that device disappears during a stream, the intercom is muted instead of leaking.
- **Quieter while you stream**: reads OBS (WebSocket) and Elgato Wave Link to turn incoming voice down while you are live on speakers, and keep it normal on headphones.
- **Pause**: from the tray menu, pause for 15 minutes, 1 hour, 8 hours or until you resume. While paused Zov neither plays nor sends voice, and the other PCs see "(paused)". It stays paused after a restart.
- **Schedule**: set active hours and days. Outside them Zov pauses by itself.
- **Take over keys or share them**: by default the hotkey belongs to Zov. Turn it off and the key also reaches your other apps.
- **Devices page**: see which PCs are connected.
- **Taskbar widget on every monitor**, on one monitor, or hidden (hotkey only). The tray icon shows the state: white = idle, orange = talking, green = incoming, grey = paused.
- **Run as administrator** so the hotkey works while a game or admin app is focused.
- **Small**: one exe, under 30 MB of RAM while idle, and it sleeps when nobody talks. English and Bahasa Indonesia.

## Install

Download **Zov-Setup.exe** from [Releases](../../releases/latest) and install it on every PC. The installer asks "Install for all users" (needed for **Run as administrator**) or "Install for me only" (no admin rights needed).

> **Windows SmartScreen:** releases aren't code-signed yet, so Windows may say "Windows protected your PC". Click **More info → Run anyway**.

On first start Zov opens Settings. On each PC:

1. **General**: give the PC a name.
2. **Devices**: type the **same password** on every PC. Use a long sentence of 4 words or more.
3. **Hotkeys**: pick a key for "All PCs" or for each PC.
4. Save. The PCs show up in each other's menu within a few seconds.

Set your network to **Private** in Windows settings. **Install for all users** adds a Windows Firewall rule for Zov (UDP, private networks only); with **Install for me only**, allow Zov when Windows Firewall asks.

### Hotkey not working in games or OBS?

Windows doesn't let normal apps see your keys while an app running as administrator is focused (some games, OBS as admin, Task Manager). Turn on **Settings → General → Run as administrator**. It asks for permission once, with no prompt at sign-in. It needs a Windows administrator account and the **Install for all users** option.

## Config

Settings writes everything for you. If you prefer a text file, it lives at `%APPDATA%\Zov\zov.conf`:

```
# lines starting with # are ignored
nama = PC-Studio
kata_sandi = <your long passphrase>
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

| Key | Meaning |
|---|---|
| `nama` | PC name, 1–32 bytes. Default: the Windows computer name. |
| `kata_sandi` | Shared password, at least 8 characters. Same on every PC. |
| `port` | UDP port, default `47800`. |
| `hotkey.semua`, `hotkey.<PC>` | F1–F24 to talk to all PCs or to one PC. |
| `ip.<PC>` | Backup LAN address for a PC that isn't found automatically. |
| `volume.normal`, `volume.kecil` | Incoming volume in percent: normal, and while live on speakers. |
| `output`, `mic` | Windows output and mic device names. Empty = default device. |
| `obs.port`, `obs.kata_sandi` | OBS WebSocket on this PC. |
| `widget` | `semua` (all monitors), `sembunyi` (hidden) or `DISPLAY<n>`. |
| `jadwal`, `jadwal.hari` | Active hours (`HH:MM-HH:MM`, may cross midnight) and days (`sen,sel,rab,kam,jum,sab,min`). |
| `tombol.ambil` | `ya`: the hotkey belongs to Zov. `tidak`: the key also reaches other apps. |
| `bahasa` | `otomatis`, `id` or `en`. |

A wrong config stops Zov with a message that names the line. The password is never written to the log.

## Privacy

Hi, I'm Kurohiko, the developer of Zov. I care a lot about your privacy.

To keep Zov moving in the right direction, I need a few basic numbers: how many people install it, which features get used, and which Windows version you're on. That tells me what is worth improving, and what hardly anyone uses.

All of this is **fully anonymous**. I don't know who installed Zov, and I don't know who uses which feature. Only the installed version (from the installer) sends anything; a build you compile yourself sends nothing.

**What is sent:**

- A random ID created the first time Zov opens. It isn't linked to your accounts, your name, or your device.
- Zov version, Windows version, CPU architecture (x64/arm64), and the Windows system language.
- Country, estimated from the connection. IP addresses are not stored.
- A note when Zov is installed, updated, and opened (at most once a day).
- Which features you use, each counted at most once a day, so there is no per-click record: talking from the taskbar widget or tray icon, talking with a hotkey, OBS connected, Zov's language, and the widget setting.
- Crash messages when something goes wrong, with every folder path removed and your user name and PC name masked.

**Never sent:** PC names, who you talk to, IP addresses or ports, passwords or keys, the contents of your config or log, file paths, monitor names, or audio.

The data goes to my own server (`dash.kurohiko.id`). It is not sold or shared with anyone. The code that sends it is open in [`src/stats.rs`](src/stats.rs). If you'd rather send nothing, block `dash.kurohiko.id` in your firewall or hosts file. Zov keeps working normally.

## Build from source

Needs Rust (stable, MSVC toolchain) on Windows 10/11.

```
cargo build --release
```

The exe lands in `target/release/zov.exe`. The installer is built with Inno Setup: `powershell -File installer/build.ps1`.

## Support

Bugs and ideas: [open an issue](../../issues), or use **Settings → About → Report a problem**. Attach `zov.log` (**Settings → About → Log → Open folder**) if you can, after checking it: the log contains PC names and LAN addresses.

If Zov saves you a walk to the other room, you can [buy me a coffee on Ko-fi](https://ko-fi.com/kurohikoid), [donate on Saweria](https://saweria.co/Kurohiko), or top up your games at [KurohikoTopUp](https://kurohikotopup.com).

The settings window is built with [Slint](https://slint.dev) under the Slint Royalty-free License.
