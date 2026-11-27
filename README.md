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

**Push to talk between PCs on your home network.**

Hi, I'm Kurohiko. In my setup, I have multiple PCs on the same local network, and one of them is often used for live streaming.

Shouting across rooms to get someone's attention gets old fast, and opening Discord or starting a call just to say a quick sentence is clunky. Worse, when you're streaming, voice chats from other rooms can easily bleed into your speakers and get picked up by your stream mic, or leak straight into your stream audio mix.

I built Zov to fix that. It works like a walkie-talkie intercom: hold the mic widget in your taskbar (or press a hotkey), talk, and release. The PC in the other room hears you right away. No servers, no accounts, and no internet routing required. Best of all: it's built from the ground up to be stream-safe.

## Features

- **Push to talk**: Hold the mic widget in your taskbar or press a hotkey (F1–F24). Release and the mic closes instantly. No open-mic mode, no accidental broadcasts.
- **Pick who hears you**: Speak to a specific PC, or broadcast to all PCs at once. Each PC can have its own dedicated hotkey.
- **Automatic LAN discovery**: PCs discover each other automatically across your local network. A static IP fallback per PC is available if needed.
- **Locked with a shared password**: Every voice packet is encrypted and verified before playback. Audio stays strictly within your local network and never touches the internet.
- **Stream-Safe**: Zov plays incoming voice through its own dedicated output device, never your default Windows device while you are live or recording. If that device is disconnected during a stream, Zov mutes incoming audio instead of leaking it to speakers.
- **Quieter while streaming**: Reads OBS (via WebSocket) and Elgato Wave Link to lower incoming intercom volume when you are live on speakers, and keeps it normal when you're wearing headphones.
- **Pause anytime**: Need some quiet time? Pause from the tray menu for 15 minutes, 1 hour, 8 hours, or until resumed manually. While paused, Zov neither sends nor plays voice, and other PCs see your status as "(pause)". Pause settings persist across restarts.
- **Active schedule**: Configure active hours and days. Outside of your scheduled hours, Zov pauses itself automatically.
- **Take over keys or share them**: By default, the hotkey is claimed by Zov. Turn this off if you want the keypress to also pass through to other apps.
- **Devices page**: See all connected and active PCs on your network at a glance.
- **Versatile taskbar widget**: Show on all monitors, a single monitor, or keep it hidden (hotkeys only). The tray icon shows instant visual status: white = idle, orange = talking, green = incoming audio, grey = paused.
- **Run as administrator**: Keeps hotkeys responsive even when you're focused in a game or an admin-elevated app.
- **Ultra-lightweight**: A single standalone `.exe`, consumes under 30 MB of RAM while idle, and sleeps when no one is talking. Available in English and Bahasa Indonesia.

## Installation

Download **Zov-Setup.exe** from [Releases](../../releases/latest) and install it on each PC. The installer offers "Install for all users" (required for **Run as administrator**) or "Install for me only" (no admin rights needed).

> **Windows SmartScreen:** Releases are not code-signed yet, so Windows may show a "Windows protected your PC" prompt. Simply click **More info → Run anyway**.

On first start, Zov opens Settings automatically. On each PC:

1. **General**: Give your PC a name (e.g. *PC-Studio*, *PC-Bedroom*).
2. **Devices**: Enter the **same password** on every PC. Use a memorable passphrase with 4 or more words.
3. **Hotkeys**: Assign a hotkey for "All PCs" or for specific PCs.
4. Click Save. Within seconds, PCs will discover each other and appear in each other's menu.

Make sure your network profile is set to **Private** in Windows settings. **Install for all users** adds a Windows Firewall rule for Zov (UDP, private networks only); with **Install for me only**, simply allow Zov when Windows Firewall prompts you.

### Hotkey not working in games or OBS?

Windows prevents standard apps from intercepting keys while an elevated administrator app is focused (such as certain games, OBS running as admin, or Task Manager).

Simply enable **Settings → General → Run as administrator**. Admin permissions are requested only once when turned on, with no UAC prompts on future Windows sign-ins. Requires a Windows administrator account and the **Install for all users** option.

## Configuration via File

The Settings window handles everything for you. If you prefer editing a plain text configuration file, it lives at `%APPDATA%\Zov\zov.conf`:

```ini
# Lines starting with # are ignored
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

| Key | Description |
|---|---|
| `nama` | PC name (1–32 characters). Default: the Windows computer name. |
| `kata_sandi` | Shared passphrase (at least 8 characters). Must be identical on all PCs. |
| `port` | UDP port, default `47800`. |
| `hotkey.semua`, `hotkey.<PC>` | F1–F24 key to speak to all PCs or to a specific PC. |
| `ip.<PC>` | Backup LAN IP address for a PC that isn't discovered automatically. |
| `volume.normal`, `volume.kecil` | Incoming voice volume percentage: normal, and while live on speakers. |
| `output`, `mic` | Windows output and microphone device names. Leave empty for default devices. |
| `obs.port`, `obs.kata_sandi` | OBS WebSocket configuration on this PC. |
| `widget` | Taskbar widget position: `semua` (all monitors), `sembunyi` (hidden), or `DISPLAY<n>`. |
| `jadwal`, `jadwal.hari` | Active hours (`HH:MM-HH:MM`, may cross midnight) and days (`sen,sel,rab,kam,jum,sab,min`). |
| `tombol.ambil` | `ya`: hotkey belongs exclusively to Zov. `tidak`: keypress also passes through to other apps. |
| `bahasa` | Language selection: `otomatis`, `id`, or `en`. |

An invalid config line will stop Zov on launch and indicate the exact line number. Passwords are never written to log files.

## Privacy

Hi, I'm Kurohiko, the developer of Zov. I care a lot about your privacy.

To keep Zov moving in the right direction, I need a few basic numbers: how many people install it, which features get used, and which Windows versions you're on. That tells me what is worth improving and what is rarely touched.

All of this data is **completely anonymous**. I do not know who installs Zov, and I do not know who uses which feature. Only the installed release (from the installer) sends telemetry; builds compiled directly from source code send nothing.

**What is sent:**

- A random ID generated when Zov is first launched. It is never linked to your accounts, name, or hardware.
- Zov version, Windows version, CPU architecture (x64/arm64), and Windows system language.
- Country, estimated from the connection. IP addresses are never saved.
- Heartbeats when Zov is installed, updated, or launched (at most once a day).
- Feature usage metrics (counted at most once a day, no per-click telemetry): talking via taskbar widget or tray icon, talking via hotkey, OBS connection status, Zov language, and widget display settings.
- Crash reports if something goes wrong, with all folder paths stripped and usernames and PC names masked.

**What is never sent:** PC names, who you talk to, IP addresses or ports, passwords or keys, config or log contents, file paths, monitor names, or audio data.

Data is sent directly to my personal server (`dash.kurohiko.id`). It is never sold or shared with third parties. The telemetry code is open and verifiable in [`src/stats.rs`](src/stats.rs). If you prefer not to send anything at all, you can block `dash.kurohiko.id` in your firewall or hosts file. Zov will continue to work normally.

## Build from Source

To compile Zov yourself, you need Rust (stable, MSVC toolchain) on Windows 10/11:

```powershell
cargo build --release
```

The resulting executable will be at `target/release/zov.exe`. To generate the installer using Inno Setup:

```powershell
powershell -File installer/build.ps1
```

## Support

Have bug reports or feature ideas? Please [open an issue on GitHub](../../issues) or use **Settings → About → Report a problem**. Attach `zov.log` (**Settings → About → Log → Open folder**) if possible, after checking it first (the log contains local PC names and LAN addresses).

If Zov saves you from shouting across the hallway or walking between rooms, feel free to [buy me a coffee on Ko-fi](https://ko-fi.com/kurohikoid), [donate via Saweria](https://saweria.co/Kurohiko), or top up your favorite games at [KurohikoTopUp](https://kurohikotopup.com).

The settings window is built with [Slint](https://slint.dev) under the Slint Royalty-free License.
