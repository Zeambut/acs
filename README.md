# ASC

Desktop Android screen mirroring and control client for Windows built with **Rust**, **GPUI**, and a custom lightweight Android server (`asc-server.jar`). Works over USB or Wi-Fi with no root access, no APK installation on the device, and no FFmpeg dependency.

![ASC Dashboard](assets/dashboard.png)

## Quick Start (Windows Release)

1. Download and extract the latest `ASC-v*-windows-x64.zip` from [GitHub Releases](https://github.com/Zeambut/acs/releases).
2. Install **Android Platform-Tools (`adb.exe`)** once if you don't already have it:
   ```powershell
   winget install Google.PlatformTools
   ```
   *(Or download the official [Android SDK Platform-Tools](https://developer.android.com/tools/releases/platform-tools) zip and place `adb.exe`, `AdbWinApi.dll`, and `AdbWinUsbApi.dll` next to `asc-app.exe`.)*
3. Enable **USB Debugging** on your Android device, connect via USB, and run `asc-app.exe`.

## Features

- **Low-Latency Mirroring**: Multi-codec video pipeline (`H.264`, `H.265/HEVC`, and `AV1` via Windows Media Foundation, with optional dynamic Cisco `openh264-*.dll` software fallback) with automatic dynamic rotation (`Portrait <-> Landscape`).
- **Audio Forwarding**: Royalty-free multi-codec Android audio capture (`Opus`, `FLAC`, `Raw PCM`) streamed to Windows WASAPI (`cpal`).
- **Input & Physical HID**: Mouse, scroll wheel, keyboard, two-way Windows <-> Android clipboard sync, USB/UHID keyboard & mouse simulation, and SDL2 GameControllerDB gamepad support.
- **Custom Keymapper**: Emulator-style gamepad & keyboard-to-touch overlay (`Alt+K` visual drag-and-drop editor, `Alt+J` live toggle, built-in FPS/MOBA presets, saved to `asc_keymap.json`).
- **Recording & Virtual Webcam**: Streaming pure-Rust Matroska (`.mkv`) recorder (`Alt+R`) and Windows OBS Virtual Camera / Linux V4L2 webcam sink (`Alt+W`).
- **Device Tools**: 1-click USB-to-Wi-Fi migration + mDNS auto-discovery, live battery & temperature readout, APK installer, two-way file transfer (`Kirim File` / `Tarik File` + drag-and-drop), quick app launcher, screen-off mirroring (`Alt+O`), virtual display (`720p`/`1080p`), and ADB-free AOAv2 OTG mode.

## Keyboard Shortcuts (Mirroring Mode)

| Shortcut | Action |
| --- | --- |
| `Alt + H` | Home |
| `Alt + B` / Right Click | Back |
| `Alt + S` | Recents |
| `Alt + P` | Power |
| `Alt + O` | Toggle physical screen off/on |
| `Alt + Up` / `Alt + Down` | Volume Up / Down |
| `Alt + M` | Mute / unmute audio |
| `Alt + R` | Start / stop `.mkv` recording |
| `Alt + W` | Toggle Virtual Webcam |
| `Alt + K` | Open / close Custom Keymap Editor |
| `Alt + J` | Toggle Custom Keymapper ON/OFF |
| `Alt + F` | Toggle fullscreen |
| `Alt + X` | Stop mirroring and return to dashboard |
| `Ctrl + V` | Sync Windows clipboard to Android and paste |

## Project Structure

```text
.
├── server/
│   ├── src/com/asc/server/   # Custom Java Android server (Video, Audio, Control, UHID)
│   └── build.ps1             # Portable DEX build script (downloads R8 + android.jar on demand)
├── crates/
│   ├── asc-protocol/         # Binary wire protocol (video, audio, control, UHID)
│   ├── asc-adb/              # ADB discovery, Wi-Fi mDNS, APK install, file transfer, battery/apps
│   ├── asc-video/            # H.264 / H.265 / AV1 decoders + BGRA frame buffer
│   ├── asc-audio/            # Opus / FLAC / Raw PCM decoders + WASAPI playback
│   ├── asc-recorder/         # Pure-Rust streaming Matroska (.mkv) muxer
│   ├── asc-hid/              # HID/UHID descriptors & SDL2 GameControllerDB poller
│   ├── asc-keymap/           # Multi-touch keymapper engine & JSON profiles
│   ├── asc-otg/              # Pure-Rust AOAv2 USB OTG mode (nusb)
│   ├── asc-vcam/             # OBS Virtual Camera (Windows SHM) & V4L2 (Linux)
│   ├── asc-core/             # Mirroring session orchestrator
│   └── asc-app/              # Windows GPUI desktop client (Bento Grid UI)
└── tools/
    └── asc-server.jar        # Prebuilt custom Android server DEX (~17 KB)
```

## Building from Source (Windows)

### Prerequisites

- **Rust** (`stable-x86_64-pc-windows-msvc`) + Visual Studio C++ Build Tools (or `cargo-xwin` + LLVM)
- **ADB (`adb.exe`)** in `tools/platform-tools/` or system `PATH`
- **JDK 17+** (`javac` & `java`) only if rebuilding `tools/asc-server.jar`

### 1. Build Custom Android Server (Optional)

```powershell
.\server\build.ps1
```

Outputs `tools\asc-server.jar`.

### 2. Build Shader Shim & Desktop Client

If building `--profile fast` from a fresh clone (without Windows SDK `fxc.exe`), compile the bundled shader shim once so GPUI precompiles and embeds DXBC shaders into `asc-app.exe`:

```powershell
clang -O2 tools\fxc_shim.c -o tools\fxc-shim.exe
```

Then build with `cargo-xwin`:

```powershell
cargo xwin build --target x86_64-pc-windows-msvc --profile fast -p asc-app
```

Or with standard MSVC toolchain:

```powershell
cargo build --profile fast -p asc-app
```

Place `adb.exe` (+ `AdbWinApi.dll`, `AdbWinUsbApi.dll`) and `tools/asc-server.jar` next to `asc-app.exe` (or keep `adb` in `PATH`). `adb.exe` is not bundled in releases.

## Acknowledgments

Inspired by [scrcpy](https://github.com/Genymobile/scrcpy).

## License & Notices

MIT — see [LICENSE](LICENSE) and [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

> **Disclaimer:** ASC is an independent open-source project and is not affiliated with Genymobile (`scrcpy`), OBS Project, Google/Android, or Cisco.
