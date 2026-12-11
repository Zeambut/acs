# ASC — Android Screen Copy (Rust + GPUI)

Aplikasi screen copy & kontrol Android untuk **Windows** (Linux & macOS menyusul) yang dibangun dengan **Rust + GPUI** dan custom Android server **`asc-server.jar`** (`com.asc.server.Server`) — tanpa akses root, tanpa install APK di perangkat Android, dan tanpa perlu install Android SDK penuh.

## Arsitektur Workspace

```text
asc/
├── server/
│   ├── src/com/asc/server/ # Custom Android server Java (Video, Audio, Control, UHID)
│   └── build.ps1           # Build portable asc-server.jar (otomatis unduh R8 + android.jar)
├── crates/
│   ├── asc-protocol/       # Protokol biner ASC (video, audio, control, UHID)
│   ├── asc-adb/            # Deteksi perangkat USB & Wi-Fi mDNS, push asc-server.jar, forward, app_process
│   ├── asc-video/          # Dekoder multi-codec (H.264 OpenH264, H.265 MediaFoundation, AV1 dav1d)
│   ├── asc-audio/          # Dekoder multi-codec (Opus, AAC, FLAC, Raw) + Windows WASAPI (cpal)
│   ├── asc-recorder/       # Muxer Matroska (.mkv) pure-Rust multi-codec
│   ├── asc-hid/            # HID/UHID keyboard, relative mouse, & SDL2 GameControllerDB gamepad
│   ├── asc-keymap/         # Custom emulator-style Gamepad & Keyboard-to-Touch keymapper
│   ├── asc-otg/            # Mode OTG AOAv2 pure-Rust (nusb, tanpa ADB)
│   ├── asc-vcam/           # Virtual Webcam (OBS Virtual Camera Windows / V4L2 Linux)
│   ├── asc-core/           # Sesi mirroring, input, clipboard 2 arah, keymapper, vcam
│   └── asc-app/            # Aplikasi desktop Windows berbasis GPUI
└── tools/
    ├── platform-tools/     # adb.exe (dibundel juga di samping asc-app.exe)
    └── asc-server.jar      # Custom Android server DEX hasil build server/build.ps1
```

## Status Fitur

### Phase 1 — Core MVP (Sudah Diimplementasikan)
- [x] Pencerminan layar multi-codec (H.264 / H.265 / AV1 -> GPUI `RenderImage`)
- [x] Koneksi **USB** & **TCP/IP (Wi-Fi)** + auto-discovery mDNS via ADB tanpa root & tanpa install APK
- [x] Kontrol **Mouse** (tap, drag, klik kanan = Back, klik tengah = Home, scroll wheel) & **Keyboard**
- [x] **Mirroring dengan layar perangkat Android mati** (`SurfaceControl.setDisplayPowerMode`)
- [x] **Salin-tempel dua arah** (Windows ↔ Android, termasuk `Ctrl+V` langsung paste)
- [x] **Kualitas yang dapat diatur** (resolusi maks, bitrate live-update, FPS maks, stay awake)

### Phase 2 — Audio, Rekaman, Drag-and-Drop & Virtual Webcam (Sudah Diimplementasikan)
- [x] Pengalihan Audio multi-codec (Opus / AAC / FLAC / Raw -> Windows WASAPI via `cpal`)
- [x] Rekaman layar + audio ke `.mkv` (Pure-Rust streaming Matroska muxer, crash-safe, otomatis disimpan ke `Videos\ASC\`)
- [x] Drag-and-drop install `.apk` & transfer file langsung ke `/sdcard/Download`
- [x] Virtual Webcam (OBS Virtual Camera di Windows / V4L2 di Linux, `Alt+W`)

### Phase 3 — Tampilan Virtual, HID, Gamepad, Custom Keymapper & OTG (Sudah Diimplementasikan)
- [x] Tampilan Virtual (`VirtualDisplay` resolusi/DPI kustom: `720p` / `1080p`)
- [x] Simulasi Keyboard & Mouse Fisik (UHID via `/dev/uhid`, 6-key rollover + relative mouse)
- [x] Dukungan Gamepad (SDL2 GameControllerDB via `gilrs`)
- [x] Custom Gamepad & Keyboard Keymapper bergaya emulator (`Alt+K` editor visual, `Alt+J` ON/OFF, tersimpan di `asc_keymap.json`)
- [x] Mode OTG (AOAv2 pure-Rust via `nusb` tanpa ADB & tanpa USB Debugging)

## Cara Menjalankan di Windows

### 1. Prasyarat
- **Rust** (`stable-x86_64-pc-windows-msvc`) + Visual Studio C++ Build Tools (atau `cargo-xwin` + LLVM)
- **Android Platform-Tools (`adb.exe`)** di `tools/platform-tools/` atau `PATH`
- **JDK 17+** (`javac` & `java`) untuk kompilasi custom server `tools\asc-server.jar`

### 2. Build Custom Android Server (`asc-server.jar`)
```powershell
.\server\build.ps1
```
Hasil build otomatis disimpan di `tools\asc-server.jar`.

### 3. Jalankan Aplikasi Desktop (GPUI)
Jika memakai `cargo-xwin` + LLVM (`clang`, `lld-link`, `llvm-rc`):
```powershell
cargo xwin build --target x86_64-pc-windows-msvc --profile fast -p asc-app
```
Atau untuk build cepat saat development:
```powershell
cargo xwin run --target x86_64-pc-windows-msvc -p asc-app
```
