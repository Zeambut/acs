use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use asc_adb::{
    AdbClient, AndroidDevice, ConnectionKind, DeviceBatteryInfo, DeviceState, RemoteFileEntry,
};
use asc_core::{
    BindingKind, GamepadButton, HidKeyboardState, HidMouseState, InputTrigger, KeymapProfile,
    MirrorSession, OtgSession, SessionEvent, SessionHandle, SessionStatus, TouchBinding,
    UHID_ID_KEYBOARD, UHID_ID_MOUSE, default_profile_path,
    input::{
        build_metastate, map_canvas_to_device, map_canvas_to_device_clamped,
        map_key_name_to_android,
    },
    list_android_usb_devices, normalize_key_name,
};
use asc_protocol::{AndroidKeyAction, AndroidMotionAction, AudioCodec, SessionConfig, VideoCodec};
use asc_video::FrameBuffer;
use gpui::{
    App, Context, ExternalPaths, FocusHandle, Hsla, IntoElement, KeyDownEvent, KeyUpEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement, Render,
    RenderImage, ScrollDelta, ScrollWheelEvent, SharedString, Styled, Window, WindowControlArea,
    div, img, prelude::*, px, rgba, size, svg,
};
use image::{Frame, ImageBuffer, Rgba};
use smallvec::SmallVec;
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

use crate::theme::Theme;

const TITLEBAR_HEIGHT: f32 = 32.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LauncherModal {
    Apps,
    PullFiles,
}

pub struct AscWorkspace {
    runtime: Arc<Runtime>,
    adb: AdbClient,
    server_dex_path: PathBuf,
    devices: Vec<AndroidDevice>,
    selected_serial: Option<String>,
    config: SessionConfig,
    status: SessionStatus,
    session: Option<SessionHandle>,
    otg_session: Option<OtgSession>,
    otg_kb: HidKeyboardState,
    otg_mouse: HidMouseState,
    last_mouse_pos: Option<(f32, f32)>,
    frames: Arc<FrameBuffer>,
    screen_off_active: bool,
    audio_muted: bool,
    window_fitted_dims: Option<(u32, u32)>,
    pointer_down: bool,
    last_frame_seq: u64,
    cached_image: Option<Arc<RenderImage>>,
    canvas_size: (f32, f32),
    transfer_notice: Option<String>,
    keymap_profile: KeymapProfile,
    keymap_enabled: bool,
    keymap_edit_mode: bool,
    selected_binding_id: Option<u32>,
    dragging_binding_id: Option<u32>,
    battery_info: Option<DeviceBatteryInfo>,
    active_modal: Option<LauncherModal>,
    installed_apps: Vec<String>,
    remote_files: Vec<RemoteFileEntry>,
    modal_loading: bool,
    logs: Vec<String>,
    focus_handle: FocusHandle,
    event_rx: mpsc::UnboundedReceiver<SessionEvent>,
    event_tx: mpsc::UnboundedSender<SessionEvent>,
}

impl AscWorkspace {
    pub fn new(runtime: Arc<Runtime>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let adb = AdbClient::detect().unwrap_or_else(|_| AdbClient::with_path(PathBuf::from("adb")));
        let server_dex_path = detect_server_dex_path();
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let focus_handle = cx.focus_handle();

        let keymap_profile = KeymapProfile::load_from_file(&default_profile_path())
            .unwrap_or_else(|_| KeymapProfile::preset_pubg());

        let mut this = Self {
            runtime,
            adb,
            server_dex_path,
            devices: Vec::new(),
            selected_serial: None,
            config: SessionConfig::default(),
            status: SessionStatus::Idle,
            session: None,
            otg_session: None,
            otg_kb: HidKeyboardState::default(),
            otg_mouse: HidMouseState::default(),
            last_mouse_pos: None,
            frames: FrameBuffer::new(),
            screen_off_active: false,
            audio_muted: false,
            window_fitted_dims: None,
            pointer_down: false,
            last_frame_seq: 0,
            cached_image: None,
            canvas_size: (800.0, 600.0),
            transfer_notice: None,
            keymap_profile,
            keymap_enabled: false,
            keymap_edit_mode: false,
            selected_binding_id: None,
            dragging_binding_id: None,
            battery_info: None,
            active_modal: None,
            installed_apps: Vec::new(),
            remote_files: Vec::new(),
            modal_loading: false,
            logs: vec![
                "ASC siap digunakan (Windows • Rust + GPUI).".into(),
                "Hubungkan perangkat Android via USB (aktifkan USB Debugging) atau TCP/IP.".into(),
            ],
            focus_handle,
            event_rx,
            event_tx,
        };

        this.refresh_devices(cx);

        cx.spawn_in(window, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep_going = weak.update_in(cx, |this, window, cx| {
                    this.poll_events(window, cx);
                });
                if keep_going.is_err() {
                    break;
                }
            }
        })
        .detach();

        this
    }

    fn push_log(&mut self, msg: impl Into<String>) {
        let line = msg.into();
        self.logs.push(line);
        if self.logs.len() > 8 {
            self.logs.remove(0);
        }
    }

    fn poll_events(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut dirty = false;

        while let Ok(ev) = self.event_rx.try_recv() {
            dirty = true;
            match ev {
                SessionEvent::StatusChanged(status) => {
                    if matches!(status, SessionStatus::Idle | SessionStatus::Error(_)) {
                        self.session = None;
                        self.screen_off_active = false;
                        self.keymap_edit_mode = false;
                        self.dragging_binding_id = None;
                        self.window_fitted_dims = None;
                        if let Some(old) = self.cached_image.take() {
                            let _ = window.drop_image(old);
                        }
                        self.last_frame_seq = 0;
                        window.resize(size(px(740.0), px(600.0)));
                    }
                    if let SessionStatus::Streaming { width, height, .. } = status {
                        self.fit_window_to_device(width as u32, height as u32, window);
                    }
                    if let SessionStatus::Error(ref e) = status {
                        self.push_log(format!("Error: {e}"));
                    }
                    self.status = status;
                }
                SessionEvent::NewFrame(_) => {}
                SessionEvent::DeviceClipboard(text) => {
                    let preview: String = text.chars().take(40).collect();
                    self.push_log(format!("Clipboard dari Android: \"{preview}\""));
                }
                SessionEvent::Log(line) => self.push_log(line),
            }
        }

        if let Some(frame) = self.frames.latest_frame() {
            if frame.sequence != self.last_frame_seq {
                if self.window_fitted_dims != Some((frame.width, frame.height)) {
                    self.fit_window_to_device(frame.width, frame.height, window);
                }
                if let Some(buf) =
                    ImageBuffer::<Rgba<u8>, _>::from_raw(frame.width, frame.height, frame.bgra.clone())
                {
                    let render_img = Arc::new(RenderImage::new(SmallVec::from_elem(
                        Frame::new(buf),
                        1,
                    )));
                    if let Some(old) = self.cached_image.replace(render_img) {
                        let _ = window.drop_image(old);
                    }
                    self.last_frame_seq = frame.sequence;
                    dirty = true;
                }
            }
        }

        if dirty {
            cx.notify();
        }
    }

    fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        let adb = self.adb.clone();
        let rt = Arc::clone(&self.runtime);
        cx.spawn(async move |weak, cx| {
            let result = rt
                .spawn(async move { adb.discover_and_autoconnect_wifi().await })
                .await;
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Ok(Ok((devices, auto_wifi))) => {
                        let count = devices.len();
                        for addr in auto_wifi {
                            this.push_log(format!("Wi-Fi auto-connect (mDNS): {addr}"));
                        }
                        if this.selected_serial.is_none()
                            || !devices
                                .iter()
                                .any(|d| Some(d.serial.as_str()) == this.selected_serial.as_deref())
                        {
                            this.selected_serial = devices
                                .iter()
                                .find(|d| d.state == DeviceState::Online)
                                .or_else(|| devices.first())
                                .map(|d| d.serial.clone());
                        }
                        this.devices = devices;
                        this.push_log(format!("Ditemukan {count} perangkat Android (USB/Wi-Fi)."));
                        this.refresh_battery_info(cx);
                    }
                    Ok(Err(err)) => {
                        this.devices.clear();
                        this.push_log(format!("ADB: {err}"));
                    }
                    Err(err) => {
                        this.push_log(format!("Runtime error: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn active_serial(&self) -> Option<String> {
        self.selected_serial.clone().or_else(|| {
            self.devices
                .iter()
                .find(|d| d.state == DeviceState::Online)
                .map(|d| d.serial.clone())
        })
    }

    fn refresh_battery_info(&mut self, cx: &mut Context<Self>) {
        let Some(serial) = self.active_serial() else {
            self.battery_info = None;
            return;
        };
        let adb = self.adb.clone();
        let rt = Arc::clone(&self.runtime);
        cx.spawn(async move |weak, cx| {
            let res = rt
                .spawn(async move { adb.get_battery_info(&serial).await })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.battery_info = res.ok().and_then(|r| r.ok());
                cx.notify();
            });
        })
        .detach();
    }

    fn open_apps_modal(&mut self, cx: &mut Context<Self>) {
        let Some(serial) = self.active_serial() else {
            self.push_log("Belum ada perangkat Android yang terhubung.");
            cx.notify();
            return;
        };
        self.active_modal = Some(LauncherModal::Apps);
        self.modal_loading = true;
        cx.notify();

        let adb = self.adb.clone();
        let rt = Arc::clone(&self.runtime);
        cx.spawn(async move |weak, cx| {
            let res = rt
                .spawn(async move { adb.list_user_packages(&serial).await })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.modal_loading = false;
                match res {
                    Ok(Ok(pkgs)) => this.installed_apps = pkgs,
                    Ok(Err(err)) => this.push_log(format!("Gagal muat aplikasi: {err}")),
                    Err(err) => this.push_log(format!("Task error: {err}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_pull_files_modal(&mut self, cx: &mut Context<Self>) {
        let Some(serial) = self.active_serial() else {
            self.push_log("Belum ada perangkat Android yang terhubung.");
            cx.notify();
            return;
        };
        self.active_modal = Some(LauncherModal::PullFiles);
        self.modal_loading = true;
        cx.notify();

        let adb = self.adb.clone();
        let rt = Arc::clone(&self.runtime);
        cx.spawn(async move |weak, cx| {
            let res = rt
                .spawn(async move { adb.list_recent_phone_files(&serial).await })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.modal_loading = false;
                match res {
                    Ok(Ok(files)) => this.remote_files = files,
                    Ok(Err(err)) => this.push_log(format!("Gagal muat file HP: {err}")),
                    Err(err) => this.push_log(format!("Task error: {err}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn launch_android_app(&mut self, package: String, cx: &mut Context<Self>) {
        let Some(serial) = self.active_serial() else {
            return;
        };
        self.active_modal = None;
        self.push_log(format!("Membuka {package}..."));
        cx.notify();

        let adb = self.adb.clone();
        let rt = Arc::clone(&self.runtime);
        cx.spawn(async move |weak, cx| {
            let res = rt
                .spawn(async move { adb.launch_package(&serial, &package).await })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let Ok(Err(err)) = res {
                    this.push_log(format!("Gagal buka app: {err}"));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pull_remote_file(&mut self, remote_path: String, name: String, cx: &mut Context<Self>) {
        let Some(serial) = self.active_serial() else {
            return;
        };
        self.active_modal = None;
        self.transfer_notice = Some(format!("Mengunduh {name}..."));
        self.push_log(format!("Menarik {name} ke Downloads\\ASC..."));
        cx.notify();

        let adb = self.adb.clone();
        let rt = Arc::clone(&self.runtime);
        cx.spawn(async move |weak, cx| {
            let res = rt
                .spawn(async move { adb.pull_file_to_pc(&serial, &remote_path).await })
                .await;
            let _ = weak.update(cx, |this, cx| {
                match res {
                    Ok(Ok(local_path)) => {
                        this.transfer_notice = Some(format!("Tersimpan: {name}"));
                        this.push_log(format!("Tersimpan ke {}", local_path.display()));
                    }
                    Ok(Err(err)) => {
                        this.transfer_notice = Some("Gagal tarik file".into());
                        this.push_log(format!("Gagal tarik {name}: {err}"));
                    }
                    Err(err) => {
                        this.push_log(format!("Task error: {err}"));
                    }
                }
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(3500))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.transfer_notice = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn send_quick_keyevent(&mut self, keycode: u32, label: &'static str, cx: &mut Context<Self>) {
        let Some(serial) = self.active_serial() else {
            return;
        };
        let adb = self.adb.clone();
        let rt = Arc::clone(&self.runtime);
        cx.spawn(async move |weak, cx| {
            let res = rt
                .spawn(async move { adb.shell_keyevent(&serial, keycode).await })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let Ok(Err(err)) = res {
                    this.push_log(format!("{label} gagal: {err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn disconnect_wifi_device(&mut self, serial: String, cx: &mut Context<Self>) {
        let adb = self.adb.clone();
        let rt = Arc::clone(&self.runtime);
        let serial_log = serial.clone();
        self.push_log(format!("Memutuskan perangkat Wi-Fi {serial_log}..."));
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let _ = rt
                .spawn(async move { adb.disconnect_tcpip(&serial).await })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.selected_serial.as_deref() == Some(serial_log.as_str()) {
                    this.selected_serial = None;
                }
                this.refresh_devices(cx);
            });
        })
        .detach();
    }

    fn enable_wireless_tcpip(&mut self, cx: &mut Context<Self>) {
        let Some(serial) = self.selected_serial.clone() else {
            self.push_log("Pilih perangkat USB terlebih dahulu untuk pindah ke Wi-Fi.");
            cx.notify();
            return;
        };
        let adb = self.adb.clone();
        let rt = Arc::clone(&self.runtime);
        self.push_log(format!("Menghubungkan {serial} ke Wi-Fi secara otomatis..."));
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let res = rt
                .spawn(async move { adb.switch_usb_to_wifi(&serial).await })
                .await;
            let _ = weak.update(cx, |this, cx| {
                match res {
                    Ok(Ok(addr)) => {
                        this.push_log(format!(
                            "Wi-Fi tersambung ke {addr}! Kabel USB sekarang boleh dicabut."
                        ));
                        this.selected_serial = Some(addr);
                        this.refresh_devices(cx);
                    }
                    Ok(Err(err)) => this.push_log(format!("Gagal pindah Wi-Fi: {err}")),
                    Err(err) => this.push_log(format!("Task error: {err}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_or_stop_session(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.session.take() {
            handle.stop();
            self.status = SessionStatus::Idle;
            self.screen_off_active = false;
            self.cached_image = None;
            self.push_log("Sesi mirroring dihentikan.");
            cx.notify();
            return;
        }

        let Some(serial) = self.selected_serial.clone() else {
            self.push_log("Belum ada perangkat Android yang dipilih.");
            cx.notify();
            return;
        };

        let adb = self.adb.clone();
        let dex = self.server_dex_path.clone();
        let cfg = self.config.clone();
        let frames = Arc::clone(&self.frames);
        let event_tx = self.event_tx.clone();
        let rt = Arc::clone(&self.runtime);

        self.screen_off_active = cfg.turn_screen_off;
        self.status = SessionStatus::Connecting(format!("Menghubungkan ke {serial}..."));
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let res = rt
                .spawn(async move {
                    MirrorSession::start(adb, serial, dex, cfg, frames, event_tx).await
                })
                .await;

            let _ = weak.update(cx, |this, cx| {
                match res {
                    Ok(Ok(handle)) => {
                        handle.set_keymap_profile(this.keymap_profile.clone());
                        handle.set_keymap_enabled(this.keymap_enabled);
                        this.session = Some(handle);
                    }
                    Ok(Err(err)) => {
                        this.status = SessionStatus::Error(err.to_string());
                        this.push_log(format!("Gagal mulai mirroring: {err}"));
                    }
                    Err(err) => {
                        this.status = SessionStatus::Error(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn handle_external_drop(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        self.transfer_or_install_files(paths.paths().to_vec(), cx);
    }

    fn pick_and_transfer_files(&mut self, apk_only: bool, cx: &mut Context<Self>) {
        let rt = Arc::clone(&self.runtime);
        cx.spawn(async move |weak, cx| {
            let picked = rt
                .spawn_blocking(move || open_windows_file_dialog(apk_only))
                .await
                .unwrap_or_default();
            if picked.is_empty() {
                return;
            }
            let _ = weak.update(cx, |this, cx| {
                this.transfer_or_install_files(picked, cx);
            });
        })
        .detach();
    }

    fn transfer_or_install_files(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(serial) = self.selected_serial.clone().or_else(|| {
            self.devices
                .iter()
                .find(|d| d.state == DeviceState::Online)
                .map(|d| d.serial.clone())
        }) else {
            self.push_log("Gagal: belum ada perangkat Android yang terhubung.");
            self.transfer_notice = Some("Tidak ada perangkat".into());
            cx.notify();
            return;
        };

        if files.is_empty() {
            return;
        }

        let adb = self.adb.clone();
        let rt = Arc::clone(&self.runtime);
        let first_name = files[0]
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into());
        let is_apk = files[0]
            .extension()
            .map(|e| e.eq_ignore_ascii_case("apk"))
            .unwrap_or(false);

        self.transfer_notice = Some(if is_apk {
            format!("Menginstall {first_name}...")
        } else {
            format!("Mengirim {first_name}...")
        });
        self.push_log(self.transfer_notice.clone().unwrap_or_default());
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let results = rt
                .spawn(async move {
                    let mut out = Vec::with_capacity(files.len());
                    for path in files {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "file".into());
                        let is_apk = path
                            .extension()
                            .map(|e| e.eq_ignore_ascii_case("apk"))
                            .unwrap_or(false);
                        if is_apk {
                            match adb.install_apk(&serial, &path).await {
                                Ok(_) => out.push(Ok(format!("Terinstall: {name}"))),
                                Err(err) => out.push(Err(format!("Gagal install {name}: {err}"))),
                            }
                        } else {
                            match adb
                                .push_file_to_sdcard(&serial, &path, "/sdcard/Download")
                                .await
                            {
                                Ok(remote) => out.push(Ok(format!("Terkirim: {remote}"))),
                                Err(err) => out.push(Err(format!("Gagal kirim {name}: {err}"))),
                            }
                        }
                    }
                    out
                })
                .await;

            let _ = weak.update(cx, |this, cx| {
                if let Ok(list) = results {
                    let mut last_summary = None;
                    for item in list {
                        match item {
                            Ok(msg) => {
                                last_summary = Some(msg.clone());
                                this.push_log(msg);
                            }
                            Err(err) => {
                                last_summary = Some("Transfer gagal".into());
                                this.push_log(err);
                            }
                        }
                    }
                    this.transfer_notice = last_summary;
                }
                cx.notify();
            });

            cx.background_executor()
                .timer(Duration::from_millis(3500))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.transfer_notice = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_otg_mode(&mut self, cx: &mut Context<Self>) {
        if let Some(otg) = self.otg_session.take() {
            let name = otg.info.product_name.clone();
            otg.close();
            self.push_log(format!("Mode OTG dihentikan ({name})."));
            cx.notify();
            return;
        }

        match list_android_usb_devices() {
            Ok(list) => {
                let Some(first) = list.first() else {
                    self.push_log(
                        "OTG: Tidak ada perangkat Android USB terdeteksi (pastikan kabel USB terpasang).",
                    );
                    cx.notify();
                    return;
                };
                match OtgSession::open(
                    first.vendor_id,
                    first.product_id,
                    true,
                    true,
                    self.config.gamepad_enabled,
                ) {
                    Ok(otg) => {
                        self.push_log(format!(
                            "Mode OTG (AOAv2) aktif di {} — Keyboard/Mouse fisik siap tanpa ADB!",
                            otg.info.product_name
                        ));
                        self.otg_session = Some(otg);
                    }
                    Err(err) => {
                        self.push_log(format!("OTG gagal: {err}"));
                    }
                }
            }
            Err(err) => self.push_log(format!("OTG scan gagal: {err}")),
        }
        cx.notify();
    }

    fn toggle_recording(&mut self, cx: &mut Context<Self>) {
        let Some(ref session) = self.session else {
            return;
        };
        let stats = session.recording_stats();
        if stats.is_recording {
            match session.stop_recording() {
                Ok(Some(summary)) => {
                    let mb = summary.bytes_written as f64 / (1024.0 * 1024.0);
                    let path_str = summary
                        .output_path
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    self.push_log(format!(
                        "Rekaman selesai ({:.2} MB, {} frame): {}",
                        mb, summary.video_frames, path_str
                    ));
                }
                Ok(None) => {}
                Err(err) => self.push_log(format!("Gagal menyimpan rekaman: {err}")),
            }
        } else {
            match session.start_recording(None) {
                Ok(path) => {
                    self.push_log(format!("Mulai merekam ke {}", path.display()));
                }
                Err(err) => self.push_log(format!("Gagal mulai merekam: {err}")),
            }
        }
        cx.notify();
    }

    fn fit_window_to_device(&mut self, dev_w: u32, dev_h: u32, window: &mut Window) {
        if dev_w == 0 || dev_h == 0 {
            return;
        }
        let aspect = dev_w as f32 / dev_h as f32;
        let (target_w, target_h) = if dev_h >= dev_w {
            let h = 640.0f32;
            let w = (h * aspect).clamp(240.0, 520.0);
            (w, h)
        } else {
            let w = 800.0f32;
            let h = (w / aspect).clamp(320.0, 620.0);
            (w, h)
        };
        self.window_fitted_dims = Some((dev_w, dev_h));
        if !window.is_fullscreen() {
            window.resize(size(px(target_w), px(target_h + TITLEBAR_HEIGHT)));
        }
    }

    fn device_resolution(&self) -> (u16, u16) {
        let s = self.frames.stats();
        if s.width > 0 && s.height > 0 {
            (s.width as u16, s.height as u16)
        } else if let SessionStatus::Streaming { width, height, .. } = self.status {
            (width, height)
        } else {
            (0, 0)
        }
    }

    fn video_rect(&self) -> (f32, f32, f32, f32) {
        let (cw, ch) = self.canvas_size;
        let (dev_w, dev_h) = self.device_resolution();
        if cw <= 0.0 || ch <= 0.0 || dev_w == 0 || dev_h == 0 {
            return (0.0, 0.0, cw.max(1.0), ch.max(1.0));
        }
        if dev_w > dev_h {
            return (0.0, 0.0, cw, ch);
        }
        let canvas_aspect = cw / ch;
        let dev_aspect = dev_w as f32 / dev_h as f32;
        if canvas_aspect > dev_aspect {
            let rh = ch;
            let rw = ch * dev_aspect;
            ((cw - rw) * 0.5, 0.0, rw, rh)
        } else {
            let rw = cw;
            let rh = cw / dev_aspect;
            (0.0, (ch - rh) * 0.5, rw, rh)
        }
    }

    fn map_stage_to_device(&self, x: f32, local_y: f32, clamp: bool) -> Option<(i32, i32)> {
        let (dev_w, dev_h) = self.device_resolution();
        let (cw, ch) = self.canvas_size;
        if dev_w == 0 || dev_h == 0 || cw <= 0.0 || ch <= 0.0 {
            return None;
        }
        if dev_w > dev_h {
            let nx = if clamp {
                (x / cw).clamp(0.0, 1.0)
            } else {
                if x < 0.0 || x > cw {
                    return None;
                }
                x / cw
            };
            let ny = if clamp {
                (local_y / ch).clamp(0.0, 1.0)
            } else {
                if local_y < 0.0 || local_y > ch {
                    return None;
                }
                local_y / ch
            };
            let dx = (nx * (dev_w - 1) as f32).round() as i32;
            let dy = (ny * (dev_h - 1) as f32).round() as i32;
            return Some((dx, dy));
        }
        if clamp {
            map_canvas_to_device_clamped(x, local_y, cw, ch, dev_w as u32, dev_h as u32)
        } else {
            map_canvas_to_device(x, local_y, cw, ch, dev_w as u32, dev_h as u32)
        }
    }

    fn sync_keymap_to_session(&self) {
        if let Some(ref s) = self.session {
            s.set_keymap_profile(self.keymap_profile.clone());
            s.set_keymap_enabled(self.keymap_enabled && !self.keymap_edit_mode);
        }
    }

    fn save_keymap_profile(&mut self, cx: &mut Context<Self>) {
        let path = default_profile_path();
        match self.keymap_profile.save_to_file(&path) {
            Ok(()) => {
                self.transfer_notice = Some(format!("Keymap '{}' tersimpan", self.keymap_profile.name));
                self.push_log(format!("Profil keymap disimpan ke {}", path.display()));
            }
            Err(err) => {
                self.transfer_notice = Some("Gagal simpan keymap".into());
                self.push_log(format!("Gagal simpan keymap: {err}"));
            }
        }
        self.sync_keymap_to_session();
        cx.notify();
    }

    fn toggle_keymap_edit(&mut self, cx: &mut Context<Self>) {
        self.keymap_edit_mode = !self.keymap_edit_mode;
        self.dragging_binding_id = None;
        if self.keymap_edit_mode {
            self.keymap_enabled = true;
            self.transfer_notice = Some("Editor Keymap (Alt+K selesai)".into());
        } else {
            self.transfer_notice = None;
        }
        self.sync_keymap_to_session();
        cx.notify();
    }

    fn add_binding(&mut self, kind: BindingKind, cx: &mut Context<Self>) {
        let next_id = self
            .keymap_profile
            .bindings
            .iter()
            .map(|b| b.id)
            .max()
            .unwrap_or(0)
            + 1;
        let binding = match kind {
            BindingKind::Tap => TouchBinding {
                id: next_id,
                label: "Jump".into(),
                kind: BindingKind::Tap,
                trigger: InputTrigger::Key("space".into()),
                x: 0.5,
                y: 0.5,
            },
            BindingKind::Joystick { radius } => TouchBinding {
                id: next_id,
                label: "Move".into(),
                kind: BindingKind::Joystick { radius },
                trigger: InputTrigger::LeftStickAndWasd,
                x: 0.18,
                y: 0.72,
            },
            BindingKind::LookStick {
                radius,
                sensitivity,
            } => TouchBinding {
                id: next_id,
                label: "Aim".into(),
                kind: BindingKind::LookStick {
                    radius,
                    sensitivity,
                },
                trigger: InputTrigger::GamepadRightStick,
                x: 0.68,
                y: 0.48,
            },
        };
        self.keymap_profile.bindings.push(binding);
        self.selected_binding_id = Some(next_id);
        self.sync_keymap_to_session();
        cx.notify();
    }

    fn set_selected_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(sel) = self.selected_binding_id else {
            return;
        };
        let norm = normalize_key_name(key);
        if let Some(b) = self.keymap_profile.bindings.iter_mut().find(|b| b.id == sel) {
            if b.kind == BindingKind::Tap {
                b.trigger = InputTrigger::Key(norm);
                self.sync_keymap_to_session();
                cx.notify();
            }
        }
    }

    fn set_selected_label(&mut self, label: &str, cx: &mut Context<Self>) {
        let Some(sel) = self.selected_binding_id else {
            return;
        };
        if let Some(b) = self.keymap_profile.bindings.iter_mut().find(|b| b.id == sel) {
            b.label = label.to_string();
            self.sync_keymap_to_session();
            cx.notify();
        }
    }

    fn delete_selected_binding(&mut self, cx: &mut Context<Self>) {
        if let Some(sel) = self.selected_binding_id {
            self.keymap_profile.bindings.retain(|b| b.id != sel);
            self.selected_binding_id = None;
            self.dragging_binding_id = None;
            self.sync_keymap_to_session();
            cx.notify();
        }
    }

    fn cycle_selected_trigger(&mut self, cx: &mut Context<Self>) {
        let Some(sel) = self.selected_binding_id else {
            return;
        };
        if let Some(b) = self.keymap_profile.bindings.iter_mut().find(|b| b.id == sel) {
            match b.kind {
                BindingKind::Tap => {
                    const ALL_BTNS: [GamepadButton; 16] = [
                        GamepadButton::South,
                        GamepadButton::East,
                        GamepadButton::West,
                        GamepadButton::North,
                        GamepadButton::LB,
                        GamepadButton::RB,
                        GamepadButton::LT,
                        GamepadButton::RT,
                        GamepadButton::Select,
                        GamepadButton::Start,
                        GamepadButton::L3,
                        GamepadButton::R3,
                        GamepadButton::DPadUp,
                        GamepadButton::DPadDown,
                        GamepadButton::DPadLeft,
                        GamepadButton::DPadRight,
                    ];
                    let next = match &b.trigger {
                        InputTrigger::GamepadButton(cur) => {
                            let idx = ALL_BTNS.iter().position(|x| x == cur).unwrap_or(0);
                            ALL_BTNS[(idx + 1) % ALL_BTNS.len()]
                        }
                        _ => ALL_BTNS[0],
                    };
                    b.trigger = InputTrigger::GamepadButton(next);
                }
                BindingKind::Joystick { .. } => {
                    b.trigger = match b.trigger {
                        InputTrigger::LeftStickAndWasd => InputTrigger::GamepadLeftStick,
                        InputTrigger::GamepadLeftStick => InputTrigger::WasdStick,
                        _ => InputTrigger::LeftStickAndWasd,
                    };
                }
                BindingKind::LookStick { .. } => {
                    b.trigger = InputTrigger::GamepadRightStick;
                }
            }
            self.sync_keymap_to_session();
            cx.notify();
        }
    }

    fn handle_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window);
        let x: f32 = event.position.x.into();
        let y: f32 = event.position.y.into();
        self.last_mouse_pos = Some((x, y));

        if self.keymap_edit_mode {
            if event.button == MouseButton::Left {
                let local_y = y - TITLEBAR_HEIGHT;
                let (ox, oy, rw, rh) = self.video_rect();
                let mut hit: Option<(u32, f32)> = None;
                for b in &self.keymap_profile.bindings {
                    let bx = ox + b.x * rw;
                    let by = oy + b.y * rh;
                    let rad = match b.kind {
                        BindingKind::Tap => 22.0,
                        BindingKind::Joystick { radius }
                        | BindingKind::LookStick { radius, .. } => {
                            (radius * rw.min(rh)).clamp(28.0, 60.0)
                        }
                    };
                    let dist = ((x - bx).powi(2) + (local_y - by).powi(2)).sqrt();
                    if dist <= rad && hit.map_or(true, |(_, d)| dist < d) {
                        hit = Some((b.id, dist));
                    }
                }
                if let Some((id, _)) = hit {
                    self.selected_binding_id = Some(id);
                    self.dragging_binding_id = Some(id);
                } else {
                    self.selected_binding_id = None;
                    self.dragging_binding_id = None;
                }
                cx.notify();
            }
            return;
        }

        if let Some(ref otg) = self.otg_session {
            let mask = match event.button {
                MouseButton::Left => HidMouseState::BTN_LEFT,
                MouseButton::Right => HidMouseState::BTN_RIGHT,
                MouseButton::Middle => HidMouseState::BTN_MIDDLE,
                _ => 0,
            };
            if mask != 0 {
                let rep = self.otg_mouse.set_button(mask, true);
                let _ = otg.send_hid_event(UHID_ID_MOUSE, &rep);
            }
            self.pointer_down = true;
            cx.notify();
            return;
        }

        let Some(ref session) = self.session else {
            return;
        };
        if self.config.hid_mode {
            let mask = match event.button {
                MouseButton::Left => HidMouseState::BTN_LEFT,
                MouseButton::Right => HidMouseState::BTN_RIGHT,
                MouseButton::Middle => HidMouseState::BTN_MIDDLE,
                _ => 0,
            };
            if mask != 0 {
                session.send_hid_mouse_button(mask, true);
            }
            self.pointer_down = true;
            cx.notify();
            return;
        }
        if event.button == MouseButton::Right {
            session.press_back();
            return;
        }
        if event.button == MouseButton::Middle {
            session.press_home();
            return;
        }
        let (dev_w, dev_h) = self.device_resolution();
        let local_y = y - TITLEBAR_HEIGHT;

        if let Some((dx, dy)) = self.map_stage_to_device(x, local_y, false) {
            self.pointer_down = true;
            session.send_touch(AndroidMotionAction::Down, dx, dy, dev_w, dev_h, 1);
        }
        cx.notify();
    }

    fn handle_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let x: f32 = event.position.x.into();
        let y: f32 = event.position.y.into();

        if self.keymap_edit_mode {
            if let Some(drag_id) = self.dragging_binding_id {
                let (ox, oy, rw, rh) = self.video_rect();
                if rw > 1.0 && rh > 1.0 {
                    let nx = ((x - ox) / rw).clamp(0.02, 0.98);
                    let ny = (((y - TITLEBAR_HEIGHT) - oy) / rh).clamp(0.02, 0.98);
                    if let Some(b) = self
                        .keymap_profile
                        .bindings
                        .iter_mut()
                        .find(|b| b.id == drag_id)
                    {
                        b.x = nx;
                        b.y = ny;
                        cx.notify();
                    }
                }
            }
            return;
        }

        let (rel_x, rel_y) = if let Some((px, py)) = self.last_mouse_pos {
            ((x - px).round() as i32, (y - py).round() as i32)
        } else {
            (0, 0)
        };
        self.last_mouse_pos = Some((x, y));

        if let Some(ref otg) = self.otg_session {
            if rel_x != 0 || rel_y != 0 {
                let rep = self.otg_mouse.move_rel(rel_x, rel_y);
                let _ = otg.send_hid_event(UHID_ID_MOUSE, &rep);
            }
            return;
        }

        if let Some(ref session) = self.session {
            if self.config.hid_mode {
                if rel_x != 0 || rel_y != 0 {
                    session.send_hid_mouse_move(rel_x, rel_y);
                }
                return;
            }
        }

        if !self.pointer_down {
            return;
        }
        let Some(ref session) = self.session else {
            return;
        };
        let (dev_w, dev_h) = self.device_resolution();
        if let Some((dx, dy)) = self.map_stage_to_device(x, y - TITLEBAR_HEIGHT, true) {
            session.send_touch(AndroidMotionAction::Move, dx, dy, dev_w, dev_h, 1);
        }
    }

    fn handle_mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.keymap_edit_mode {
            if self.dragging_binding_id.take().is_some() {
                self.sync_keymap_to_session();
                cx.notify();
            }
            return;
        }
        if let Some(ref otg) = self.otg_session {
            self.pointer_down = false;
            let rep = self.otg_mouse.set_button(HidMouseState::BTN_LEFT, false);
            let _ = otg.send_hid_event(UHID_ID_MOUSE, &rep);
            return;
        }
        if !self.pointer_down {
            return;
        }
        self.pointer_down = false;
        let Some(ref session) = self.session else {
            return;
        };
        if self.config.hid_mode {
            session.send_hid_mouse_button(HidMouseState::BTN_LEFT, false);
            return;
        }
        let (dev_w, dev_h) = self.device_resolution();
        let x: f32 = event.position.x.into();
        let y: f32 = event.position.y.into();
        let (dx, dy) = self
            .map_stage_to_device(x, y - TITLEBAR_HEIGHT, true)
            .unwrap_or((dev_w as i32 / 2, dev_h as i32 / 2));
        session.send_touch(AndroidMotionAction::Up, dx, dy, dev_w, dev_h, 0);
    }

    fn handle_scroll(&mut self, event: &ScrollWheelEvent) {
        let (hx, vy) = match event.delta {
            ScrollDelta::Lines(pt) => (pt.x.round() as i32, pt.y.round() as i32),
            ScrollDelta::Pixels(pt) => {
                let px_x: f32 = pt.x.into();
                let px_y: f32 = pt.y.into();
                ((px_x / 40.0).round() as i32, (px_y / 40.0).round() as i32)
            }
        };

        if let Some(ref otg) = self.otg_session {
            let rep = self.otg_mouse.scroll(hx, vy);
            let _ = otg.send_hid_event(UHID_ID_MOUSE, &rep);
            return;
        }

        let Some(ref session) = self.session else {
            return;
        };
        if self.config.hid_mode {
            session.send_hid_mouse_scroll(hx, vy);
            return;
        }
        let (dev_w, dev_h) = self.device_resolution();
        let x: f32 = event.position.x.into();
        let y: f32 = event.position.y.into();
        if let Some((dx, dy)) = self.map_stage_to_device(x, y - TITLEBAR_HEIGHT, false) {
            session.send_scroll(dx, dy, dev_w, dev_h, hx, vy);
        }
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = &event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();

        if mods.alt && !mods.control && key.eq_ignore_ascii_case("f") {
            window.toggle_fullscreen();
            return;
        }

        if mods.alt && !mods.control && key.eq_ignore_ascii_case("x") {
            if self.session.is_some() {
                self.start_or_stop_session(cx);
            }
            return;
        }

        if mods.alt && !mods.control && key.eq_ignore_ascii_case("k") {
            if self.session.is_some() {
                self.toggle_keymap_edit(cx);
            }
            return;
        }

        if mods.alt && !mods.control && key.eq_ignore_ascii_case("j") {
            if self.session.is_some() {
                self.keymap_enabled = !self.keymap_enabled;
                self.transfer_notice = Some(if self.keymap_enabled {
                    format!("Keymapper ON ({})", self.keymap_profile.name)
                } else {
                    "Keymapper OFF".into()
                });
                self.sync_keymap_to_session();
                cx.notify();
            }
            return;
        }

        if self.keymap_edit_mode {
            let norm = normalize_key_name(key);
            if norm == "esc" {
                self.toggle_keymap_edit(cx);
                return;
            }
            if norm == "delete" || norm == "backspace" {
                self.delete_selected_binding(cx);
                return;
            }
            if let Some(sel) = self.selected_binding_id {
                if !mods.alt && !mods.control && !mods.platform {
                    if let Some(b) = self
                        .keymap_profile
                        .bindings
                        .iter_mut()
                        .find(|b| b.id == sel)
                    {
                        if b.kind == BindingKind::Tap {
                            b.trigger = InputTrigger::Key(norm);
                            self.sync_keymap_to_session();
                            cx.notify();
                        }
                    }
                }
            }
            return;
        }

        if let Some(ref otg) = self.otg_session {
            if let Some(usage) = asc_hid_usage(key) {
                let rep = self.otg_kb.key_down(
                    usage,
                    mods.shift,
                    mods.control,
                    mods.alt,
                    mods.platform,
                );
                let _ = otg.send_hid_event(UHID_ID_KEYBOARD, &rep);
            }
            return;
        }

        if mods.alt && !mods.control {
            if let Some(ref session) = self.session {
                match key.to_ascii_lowercase().as_str() {
                    "h" => {
                        session.press_home();
                        return;
                    }
                    "b" => {
                        session.press_back();
                        return;
                    }
                    "s" => {
                        session.press_recents();
                        return;
                    }
                    "p" => {
                        session.press_power();
                        return;
                    }
                    "o" => {
                        self.screen_off_active = !self.screen_off_active;
                        session.set_screen_off(self.screen_off_active);
                        cx.notify();
                        return;
                    }
                    "up" | "arrowup" => {
                        session.press_volume_up();
                        return;
                    }
                    "down" | "arrowdown" => {
                        session.press_volume_down();
                        return;
                    }
                    "m" => {
                        self.audio_muted = !self.audio_muted;
                        session.set_audio_muted(self.audio_muted);
                        cx.notify();
                        return;
                    }
                    "r" => {
                        self.toggle_recording(cx);
                        return;
                    }
                    "w" => {
                        let next = !session.is_virtual_cam_active();
                        match session.set_virtual_cam(next) {
                            Ok(name) => {
                                self.config.virtual_cam_enabled = next;
                                self.transfer_notice = Some(if next {
                                    "Webcam Virtual ON".into()
                                } else {
                                    "Webcam Virtual OFF".into()
                                });
                                self.push_log(format!("Webcam Virtual: {name}"));
                            }
                            Err(err) => {
                                self.push_log(format!("Webcam Virtual gagal: {err}"));
                            }
                        }
                        cx.notify();
                        return;
                    }
                    _ => {}
                }
            }
        }

        let (dev_w, dev_h) = self.device_resolution();
        let Some(ref session) = self.session else {
            return;
        };
        if self.keymap_enabled
            && !self.keymap_edit_mode
            && session.handle_keymap_key(key, true, dev_w, dev_h)
        {
            return;
        }
        if self.config.hid_mode {
            session.send_hid_key(
                key,
                true,
                mods.shift,
                mods.control,
                mods.alt,
                mods.platform,
            );
            return;
        }
        if mods.control && key.eq_ignore_ascii_case("v") {
            if let Some(text) = asc_core::clipboard::read_host_clipboard() {
                session.push_clipboard(text, true);
            }
            return;
        }
        let meta = build_metastate(mods.shift, mods.control, mods.alt, mods.platform);
        if let Some(keycode) = map_key_name_to_android(key) {
            session.send_key(AndroidKeyAction::Down, keycode, meta);
        } else if let Some(ref ch) = event.keystroke.key_char {
            session.send_text(ch.clone());
        }
    }

    fn handle_key_up(&mut self, event: &KeyUpEvent) {
        let mods = &event.keystroke.modifiers;
        if let Some(ref otg) = self.otg_session {
            if let Some(usage) = asc_hid_usage(&event.keystroke.key) {
                let rep = self.otg_kb.key_up(
                    usage,
                    mods.shift,
                    mods.control,
                    mods.alt,
                    mods.platform,
                );
                let _ = otg.send_hid_event(UHID_ID_KEYBOARD, &rep);
            }
            return;
        }

        let (dev_w, dev_h) = self.device_resolution();
        let Some(ref session) = self.session else {
            return;
        };
        if self.keymap_enabled
            && !self.keymap_edit_mode
            && session.handle_keymap_key(&event.keystroke.key, false, dev_w, dev_h)
        {
            return;
        }
        if self.config.hid_mode {
            session.send_hid_key(
                &event.keystroke.key,
                false,
                mods.shift,
                mods.control,
                mods.alt,
                mods.platform,
            );
            return;
        }
        let meta = build_metastate(mods.shift, mods.control, mods.alt, mods.platform);
        if let Some(keycode) = map_key_name_to_android(&event.keystroke.key) {
            session.send_key(AndroidKeyAction::Up, keycode, meta);
        }
    }

    fn render_bento_dashboard(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_active = self.session.is_some();
        let online_count = self
            .devices
            .iter()
            .filter(|d| d.state == DeviceState::Online)
            .count();

        div()
            .relative()
            .w_full()
            .h_full()
            .min_h_0()
            .overflow_hidden()
            .bg(Theme::bg_sidebar())
            .p_3()
            .flex()
            .gap_3()
            .child(
                div()
                    .w(px(276.0))
                    .flex_shrink_0()
                    .h_full()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex_shrink_0()
                            .p_3()
                            .rounded_xl()
                            .bg(Theme::bg_card())
                            .border_1()
                            .border_color(Theme::border())
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .gap_2p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xl()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(Theme::text_primary())
                                            .child("ASC"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .when_some(self.battery_info.clone(), |el, bat| {
                                                let bat_col = if bat.level <= 20 {
                                                    Theme::danger()
                                                } else if bat.temperature_c >= 42.0 {
                                                    Theme::warning()
                                                } else {
                                                    Theme::success()
                                                };
                                                let chg = if bat.charging { "+" } else { "" };
                                                el.child(
                                                    div()
                                                        .px_2()
                                                        .py_0p5()
                                                        .rounded_full()
                                                        .bg(Theme::bg_surface())
                                                        .border_1()
                                                        .border_color(Theme::border())
                                                        .text_size(px(10.0))
                                                        .text_color(bat_col)
                                                        .child(format!(
                                                            "{}%{} • {:.0}°C",
                                                            bat.level, chg, bat.temperature_c
                                                        )),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_full()
                                                    .bg(Theme::bg_surface())
                                                    .border_1()
                                                    .border_color(Theme::border())
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .child(
                                                        div()
                                                            .w(px(6.0))
                                                            .h(px(6.0))
                                                            .rounded_full()
                                                            .bg(if online_count > 0 {
                                                                Theme::success()
                                                            } else {
                                                                Theme::text_muted()
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(10.0))
                                                            .text_color(Theme::text_secondary())
                                                            .child(if online_count > 0 {
                                                                format!("{online_count} Siap")
                                                            } else {
                                                                "Offline".into()
                                                            }),
                                                    ),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .id("btn-start-stop")
                                    .w_full()
                                    .py_2()
                                    .rounded_lg()
                                    .bg(if is_active {
                                        Theme::danger()
                                    } else {
                                        Theme::accent()
                                    })
                                    .hover(|s| {
                                        s.bg(if is_active {
                                            Theme::danger()
                                        } else {
                                            Theme::accent_hover()
                                        })
                                    })
                                    .cursor_pointer()
                                    .flex()
                                    .justify_center()
                                    .items_center()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_sm()
                                    .text_color(Theme::text_primary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_or_stop_session(cx);
                                    }))
                                    .child(if is_active {
                                        "Hentikan Mirroring"
                                    } else {
                                        "Mulai Mirroring"
                                    }),
                            )
                            .child(
                                div()
                                    .id("btn-otg-mode")
                                    .w_full()
                                    .py_1p5()
                                    .rounded_md()
                                    .bg(if self.otg_session.is_some() {
                                        Theme::success()
                                    } else {
                                        Theme::bg_surface()
                                    })
                                    .hover(|s| {
                                        s.bg(if self.otg_session.is_some() {
                                            Theme::success()
                                        } else {
                                            Theme::bg_surface_hover()
                                        })
                                    })
                                    .border_1()
                                    .border_color(Theme::border())
                                    .cursor_pointer()
                                    .flex()
                                    .justify_center()
                                    .items_center()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(Theme::text_primary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_otg_mode(cx);
                                    }))
                                    .child(if self.otg_session.is_some() {
                                        "Mode OTG Aktif (Stop)"
                                    } else {
                                        "Mode OTG (Tanpa ADB)"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .p_3()
                            .rounded_xl()
                            .bg(Theme::bg_card())
                            .border_1()
                            .border_color(Theme::border())
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(Theme::text_secondary())
                                            .child("PERANGKAT"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .id("btn-tcpip")
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(Theme::bg_surface())
                                                    .hover(|s| s.bg(Theme::bg_surface_hover()))
                                                    .border_1()
                                                    .border_color(Theme::border())
                                                    .cursor_pointer()
                                                    .text_size(px(10.0))
                                                    .text_color(Theme::text_secondary())
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.enable_wireless_tcpip(cx);
                                                    }))
                                                    .child("USB -> Wi-Fi"),
                                            )
                                            .child(
                                                div()
                                                    .id("btn-refresh")
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(Theme::bg_surface())
                                                    .hover(|s| s.bg(Theme::bg_surface_hover()))
                                                    .border_1()
                                                    .border_color(Theme::border())
                                                    .cursor_pointer()
                                                    .text_size(px(10.0))
                                                    .text_color(Theme::text_primary())
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.refresh_devices(cx);
                                                    }))
                                                    .child("Refresh"),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .id("device-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .child(self.render_device_list(cx)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .pt_1p5()
                                    .border_t_1()
                                    .border_color(Theme::border())
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .flex()
                                            .gap_1p5()
                                            .child(self.tool_btn(
                                                "btn-install-apk",
                                                "Install APK",
                                                cx.listener(|this, _, _, cx| {
                                                    this.pick_and_transfer_files(true, cx);
                                                }),
                                            ))
                                            .child(self.tool_btn(
                                                "btn-send-file",
                                                "Kirim File",
                                                cx.listener(|this, _, _, cx| {
                                                    this.pick_and_transfer_files(false, cx);
                                                }),
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap_1p5()
                                            .child(self.tool_btn(
                                                "btn-pull-file",
                                                "Tarik File",
                                                cx.listener(|this, _, _, cx| {
                                                    this.open_pull_files_modal(cx);
                                                }),
                                            ))
                                            .child(self.tool_btn(
                                                "btn-open-apps",
                                                "Buka App",
                                                cx.listener(|this, _, _, cx| {
                                                    this.open_apps_modal(cx);
                                                }),
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap_1()
                                            .child(self.remote_btn(
                                                "rm-voldn",
                                                "Vol-",
                                                cx.listener(|this, _, _, cx| {
                                                    this.send_quick_keyevent(25, "Vol-", cx);
                                                }),
                                            ))
                                            .child(self.remote_btn(
                                                "rm-volup",
                                                "Vol+",
                                                cx.listener(|this, _, _, cx| {
                                                    this.send_quick_keyevent(24, "Vol+", cx);
                                                }),
                                            ))
                                            .child(self.remote_btn(
                                                "rm-back",
                                                "Back",
                                                cx.listener(|this, _, _, cx| {
                                                    this.send_quick_keyevent(4, "Back", cx);
                                                }),
                                            ))
                                            .child(self.remote_btn(
                                                "rm-home",
                                                "Home",
                                                cx.listener(|this, _, _, cx| {
                                                    this.send_quick_keyevent(3, "Home", cx);
                                                }),
                                            ))
                                            .child(self.remote_btn(
                                                "rm-pwr",
                                                "Power",
                                                cx.listener(|this, _, _, cx| {
                                                    this.send_quick_keyevent(26, "Power", cx);
                                                }),
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .p_3()
                            .rounded_xl()
                            .bg(Theme::bg_card())
                            .border_1()
                            .border_color(Theme::border())
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(Theme::text_muted())
                                    .child("AKTIVITAS"),
                            )
                            .children(self.logs.iter().rev().take(2).rev().map(|line| {
                                div()
                                    .w_full()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(10.5))
                                    .text_color(Theme::text_secondary())
                                    .child(line.clone())
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.render_bento_right_column(cx)),
            )
            .when_some(self.active_modal, |el, modal| {
                el.child(self.render_launcher_modal(modal, cx))
            })
    }

    fn tool_btn(
        &self,
        id: &'static str,
        label: &'static str,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex_1()
            .py_1()
            .rounded_md()
            .bg(Theme::bg_surface())
            .hover(|s| s.bg(Theme::bg_surface_hover()))
            .border_1()
            .border_color(Theme::border())
            .cursor_pointer()
            .flex()
            .justify_center()
            .text_size(px(10.5))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(Theme::text_primary())
            .on_click(on_click)
            .child(label)
    }

    fn remote_btn(
        &self,
        id: &'static str,
        label: &'static str,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex_1()
            .py(px(3.0))
            .rounded_sm()
            .bg(Theme::bg_app())
            .hover(|s| s.bg(Theme::bg_surface_hover()))
            .border_1()
            .border_color(Theme::border())
            .cursor_pointer()
            .flex()
            .justify_center()
            .text_size(px(9.5))
            .text_color(Theme::text_secondary())
            .on_click(on_click)
            .child(label)
    }

    fn render_launcher_modal(&self, modal: LauncherModal, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match modal {
            LauncherModal::Apps => "Buka Aplikasi Android",
            LauncherModal::PullFiles => "Tarik File dari HP (/sdcard)",
        };

        let mut list = div().flex().flex_col().gap_1();
        if self.modal_loading {
            list = list.child(
                div()
                    .p_3()
                    .text_xs()
                    .text_color(Theme::text_muted())
                    .child("Memuat data dari perangkat..."),
            );
        } else {
            match modal {
                LauncherModal::Apps => {
                    if self.installed_apps.is_empty() {
                        list = list.child(
                            div()
                                .p_3()
                                .text_xs()
                                .text_color(Theme::text_muted())
                                .child("Tidak ada aplikasi pihak ketiga ditemukan."),
                        );
                    }
                    for (idx, pkg) in self.installed_apps.iter().enumerate() {
                        let pkg_click = pkg.clone();
                        let short_name = pkg.rsplit('.').next().unwrap_or(pkg).to_string();
                        list = list.child(
                            div()
                                .id(SharedString::from(format!("app-item-{idx}")))
                                .px_2p5()
                                .py_1p5()
                                .rounded_md()
                                .bg(Theme::bg_surface())
                                .hover(|s| s.bg(Theme::bg_surface_hover()))
                                .border_1()
                                .border_color(Theme::border())
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_between()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.launch_android_app(pkg_click.clone(), cx);
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(Theme::text_primary())
                                                .child(short_name),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(Theme::text_muted())
                                                .child(pkg.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(Theme::accent())
                                        .text_size(px(10.0))
                                        .text_color(Theme::text_primary())
                                        .child("Buka"),
                                ),
                        );
                    }
                }
                LauncherModal::PullFiles => {
                    if self.remote_files.is_empty() {
                        list = list.child(
                            div()
                                .p_3()
                                .text_xs()
                                .text_color(Theme::text_muted())
                                .child("Tidak ada file ditemukan di /sdcard/Download atau DCIM/Camera."),
                        );
                    }
                    for (idx, f) in self.remote_files.iter().enumerate() {
                        let rpath = f.remote_path.clone();
                        let fname = f.name.clone();
                        list = list.child(
                            div()
                                .id(SharedString::from(format!("pull-item-{idx}")))
                                .px_2p5()
                                .py_1p5()
                                .rounded_md()
                                .bg(Theme::bg_surface())
                                .hover(|s| s.bg(Theme::bg_surface_hover()))
                                .border_1()
                                .border_color(Theme::border())
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_between()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.pull_remote_file(rpath.clone(), fname.clone(), cx);
                                }))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(Theme::text_primary())
                                                .child(f.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(Theme::text_muted())
                                                .child(f.folder.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px_2()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(Theme::accent())
                                        .text_size(px(10.0))
                                        .text_color(Theme::text_primary())
                                        .child("Unduh"),
                                ),
                        );
                    }
                }
            }
        }

        div()
            .id("launcher-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x06080CCC))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.active_modal = None;
                cx.notify();
            }))
            .child(
                div()
                    .w(px(460.0))
                    .h(px(420.0))
                    .p_3()
                    .rounded_xl()
                    .bg(Theme::bg_card())
                    .border_1()
                    .border_color(Theme::border())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(Theme::text_primary())
                                    .child(title),
                            )
                            .child(
                                div()
                                    .id("modal-close")
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(Theme::bg_surface())
                                    .hover(|s| s.bg(Theme::danger()))
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(Theme::text_primary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_modal = None;
                                        cx.notify();
                                    }))
                                    .child("Tutup"),
                            ),
                    )
                    .child(
                        div()
                            .id("modal-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(list),
                    ),
            )
    }

    fn render_device_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.devices.is_empty() {
            return div()
                .p_3()
                .rounded_md()
                .bg(Theme::bg_surface())
                .border_1()
                .border_color(Theme::border())
                .text_xs()
                .text_color(Theme::text_muted())
                .child("Tidak ada perangkat terdeteksi. Sambungkan HP via USB / Wi-Fi lalu klik Refresh.");
        }

        let mut list = div().flex().flex_col().gap_1();
        for dev in &self.devices {
            let selected = self.selected_serial.as_deref() == Some(dev.serial.as_str());
            let serial = dev.serial.clone();
            let serial_remove = dev.serial.clone();
            let is_wifi = dev.connection == ConnectionKind::TcpIp;
            let badge = match dev.connection {
                ConnectionKind::Usb => "USB",
                ConnectionKind::TcpIp => "Wi-Fi",
            };
            let state_color = match dev.state {
                DeviceState::Online => Theme::success(),
                DeviceState::Unauthorized => Theme::warning(),
                _ => Theme::danger(),
            };

            list = list.child(
                div()
                    .id(SharedString::from(format!("dev-{}", dev.serial)))
                    .p_2()
                    .rounded_md()
                    .bg(if selected {
                        Theme::bg_surface_hover()
                    } else {
                        Theme::bg_surface()
                    })
                    .border_1()
                    .border_color(if selected {
                        Theme::accent()
                    } else {
                        Theme::border()
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_serial = Some(serial.clone());
                        cx.notify();
                    }))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(Theme::text_primary())
                                    .child(dev.display_name()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .px_1()
                                            .rounded_sm()
                                            .bg(Theme::bg_app())
                                            .text_xs()
                                            .text_color(Theme::accent())
                                            .child(badge),
                                    )
                                    .when(is_wifi, |el| {
                                        el.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "del-{}",
                                                    dev.serial
                                                )))
                                                .px_1()
                                                .rounded_sm()
                                                .bg(Theme::bg_app())
                                                .hover(|s| s.bg(Theme::danger()))
                                                .cursor_pointer()
                                                .text_xs()
                                                .text_color(Theme::text_secondary())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.disconnect_wifi_device(
                                                        serial_remove.clone(),
                                                        cx,
                                                    );
                                                }))
                                                .child(icon("icons/x.svg", 11.0, Theme::text_secondary())),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(div().text_color(Theme::text_muted()).child(dev.serial.clone()))
                            .child(div().text_color(state_color).child(dev.state.label())),
                    ),
            );
        }
        list
    }

    fn render_bento_right_column(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let max_size = self.config.max_size;
        let bitrate = self.config.video_bit_rate;
        let fps = self.config.max_fps;
        let video_codec = self.config.video_codec;
        let audio_codec = self.config.audio_codec;

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex_shrink_0()
                    .p_3()
                    .rounded_xl()
                    .bg(Theme::bg_card())
                    .border_1()
                    .border_color(Theme::border())
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(Theme::text_secondary())
                            .child("VIDEO & STREAMING"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2p5()
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(Theme::text_muted())
                                            .child("Codec Video"),
                                    )
                                    .child(
                                        div().flex().gap_1().children(
                                            [VideoCodec::H264, VideoCodec::H265, VideoCodec::Av1]
                                                .into_iter()
                                                .map(|codec| {
                                                    let active = video_codec == codec;
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "vcodec-{}",
                                                            codec.as_arg()
                                                        )))
                                                        .flex_1()
                                                        .py_1()
                                                        .rounded_md()
                                                        .bg(if active {
                                                            Theme::accent()
                                                        } else {
                                                            Theme::bg_surface()
                                                        })
                                                        .hover(|s| {
                                                            s.bg(if active {
                                                                Theme::accent_hover()
                                                            } else {
                                                                Theme::bg_surface_hover()
                                                            })
                                                        })
                                                        .cursor_pointer()
                                                        .flex()
                                                        .justify_center()
                                                        .text_size(px(11.0))
                                                        .text_color(Theme::text_primary())
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.config.video_codec = codec;
                                                            cx.notify();
                                                        }))
                                                        .child(codec.label())
                                                }),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(Theme::text_muted())
                                            .child("Resolusi Maks"),
                                    )
                                    .child(
                                        div().flex().gap_1().children(
                                            [
                                                (720, "720p"),
                                                (1080, "1080p"),
                                                (1280, "1280"),
                                                (0, "Max"),
                                            ]
                                            .into_iter()
                                            .map(|(val, label)| {
                                                let active = max_size == val;
                                                div()
                                                    .id(SharedString::from(format!("res-{val}")))
                                                    .flex_1()
                                                    .py_1()
                                                    .rounded_md()
                                                    .bg(if active {
                                                        Theme::accent()
                                                    } else {
                                                        Theme::bg_surface()
                                                    })
                                                    .hover(|s| {
                                                        s.bg(if active {
                                                            Theme::accent_hover()
                                                        } else {
                                                            Theme::bg_surface_hover()
                                                        })
                                                    })
                                                    .cursor_pointer()
                                                    .flex()
                                                    .justify_center()
                                                    .text_size(px(10.5))
                                                    .text_color(Theme::text_primary())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.config.max_size = val;
                                                        cx.notify();
                                                    }))
                                                    .child(label)
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2p5()
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(Theme::text_muted())
                                            .child("Bitrate"),
                                    )
                                    .child(
                                        div().flex().gap_1().children(
                                            [
                                                (2_000_000, "2M"),
                                                (4_000_000, "4M"),
                                                (8_000_000, "8M"),
                                                (16_000_000, "16M"),
                                            ]
                                            .into_iter()
                                            .map(|(val, label)| {
                                                let active = bitrate == val;
                                                div()
                                                    .id(SharedString::from(format!("br-{val}")))
                                                    .flex_1()
                                                    .py_1()
                                                    .rounded_md()
                                                    .bg(if active {
                                                        Theme::accent()
                                                    } else {
                                                        Theme::bg_surface()
                                                    })
                                                    .hover(|s| {
                                                        s.bg(if active {
                                                            Theme::accent_hover()
                                                        } else {
                                                            Theme::bg_surface_hover()
                                                        })
                                                    })
                                                    .cursor_pointer()
                                                    .flex()
                                                    .justify_center()
                                                    .text_size(px(11.0))
                                                    .text_color(Theme::text_primary())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.config.video_bit_rate = val;
                                                        if let Some(ref s) = this.session {
                                                            s.update_quality(
                                                                val,
                                                                this.config.max_fps,
                                                            );
                                                        }
                                                        cx.notify();
                                                    }))
                                                    .child(label)
                                            }),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(Theme::text_muted())
                                            .child("FPS Maks"),
                                    )
                                    .child(
                                        div().flex().gap_1().children(
                                            [(30, "30"), (60, "60"), (90, "90"), (120, "120")]
                                                .into_iter()
                                                .map(|(val, label)| {
                                                    let active = fps == val;
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "fps-{val}"
                                                        )))
                                                        .flex_1()
                                                        .py_1()
                                                        .rounded_md()
                                                        .bg(if active {
                                                            Theme::accent()
                                                        } else {
                                                            Theme::bg_surface()
                                                        })
                                                        .hover(|s| {
                                                            s.bg(if active {
                                                                Theme::accent_hover()
                                                            } else {
                                                                Theme::bg_surface_hover()
                                                            })
                                                        })
                                                        .cursor_pointer()
                                                        .flex()
                                                        .justify_center()
                                                        .text_size(px(11.0))
                                                        .text_color(Theme::text_primary())
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.config.max_fps = val;
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(label)
                                                }),
                                        ),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .p_3()
                            .rounded_xl()
                            .bg(Theme::bg_card())
                            .border_1()
                            .border_color(Theme::border())
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(Theme::text_secondary())
                                    .child("CODEC AUDIO"),
                            )
                            .child(
                                div().flex().gap_1().children(
                                    [
                                        AudioCodec::Opus,
                                        AudioCodec::Aac,
                                        AudioCodec::Flac,
                                        AudioCodec::Raw,
                                    ]
                                    .into_iter()
                                    .map(|codec| {
                                        let active = audio_codec == codec;
                                        div()
                                            .id(SharedString::from(format!(
                                                "acodec-{}",
                                                codec.as_arg()
                                            )))
                                            .flex_1()
                                            .py_1()
                                            .rounded_md()
                                            .bg(if active {
                                                Theme::accent()
                                            } else {
                                                Theme::bg_surface()
                                            })
                                            .hover(|s| {
                                                s.bg(if active {
                                                    Theme::accent_hover()
                                                } else {
                                                    Theme::bg_surface_hover()
                                                })
                                            })
                                            .cursor_pointer()
                                            .flex()
                                            .justify_center()
                                            .text_size(px(11.0))
                                            .text_color(Theme::text_primary())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.config.audio_codec = codec;
                                                cx.notify();
                                            }))
                                            .child(codec.label())
                                    }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .w(px(172.0))
                            .flex_shrink_0()
                            .p_3()
                            .rounded_xl()
                            .bg(Theme::bg_card())
                            .border_1()
                            .border_color(Theme::border())
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(Theme::text_secondary())
                                    .child("VIRTUAL DISPLAY"),
                            )
                            .child(
                                div().flex().gap_1().children(
                                    [
                                        (None, "Off"),
                                        (Some("1280x720/160"), "720p"),
                                        (Some("1920x1080/240"), "1080p"),
                                    ]
                                    .into_iter()
                                    .map(|(spec, label)| {
                                        let active =
                                            self.config.virtual_display.as_deref() == spec;
                                        div()
                                            .id(SharedString::from(format!("vd-{label}")))
                                            .flex_1()
                                            .py_1()
                                            .rounded_md()
                                            .bg(if active {
                                                Theme::accent()
                                            } else {
                                                Theme::bg_surface()
                                            })
                                            .hover(|s| {
                                                s.bg(if active {
                                                    Theme::accent_hover()
                                                } else {
                                                    Theme::bg_surface_hover()
                                                })
                                            })
                                            .cursor_pointer()
                                            .flex()
                                            .justify_center()
                                            .text_size(px(10.5))
                                            .text_color(Theme::text_primary())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.config.virtual_display =
                                                    spec.map(str::to_string);
                                                cx.notify();
                                            }))
                                            .child(label)
                                    }),
                                ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .rounded_xl()
                    .bg(Theme::bg_card())
                    .border_1()
                    .border_color(Theme::border())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(Theme::text_secondary())
                            .child("FITUR & KONTROL"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .gap_2()
                            .child(self.render_bento_tile(
                                "toggle-audio",
                                "Audio WASAPI",
                                "Suara HP ke PC",
                                self.config.audio_enabled,
                                cx.listener(|this, _, _, cx| {
                                    this.config.audio_enabled = !this.config.audio_enabled;
                                    cx.notify();
                                }),
                            ))
                            .child(self.render_bento_tile(
                                "toggle-hid",
                                "HID Fisik",
                                "Keyboard & Mouse",
                                self.config.hid_mode,
                                cx.listener(|this, _, _, cx| {
                                    this.config.hid_mode = !this.config.hid_mode;
                                    if let Some(ref s) = this.session {
                                        s.set_hid_mode(this.config.hid_mode);
                                    }
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .gap_2()
                            .child(self.render_bento_tile(
                                "toggle-gamepad",
                                "Gamepad SDL2",
                                "GameControllerDB",
                                self.config.gamepad_enabled,
                                cx.listener(|this, _, _, cx| {
                                    this.config.gamepad_enabled = !this.config.gamepad_enabled;
                                    cx.notify();
                                }),
                            ))
                            .child(self.render_bento_tile(
                                "toggle-keymap",
                                "Keymapper",
                                "Alt+K Editor",
                                self.keymap_enabled,
                                cx.listener(|this, _, _, cx| {
                                    this.keymap_enabled = !this.keymap_enabled;
                                    this.sync_keymap_to_session();
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .gap_2()
                            .child(self.render_bento_tile(
                                "toggle-vcam",
                                "Webcam Virtual",
                                "Alt+W OBS / V4L2",
                                self.config.virtual_cam_enabled,
                                cx.listener(|this, _, _, cx| {
                                    this.config.virtual_cam_enabled =
                                        !this.config.virtual_cam_enabled;
                                    if let Some(ref s) = this.session {
                                        let _ = s.set_virtual_cam(this.config.virtual_cam_enabled);
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(self.render_bento_tile(
                                "toggle-screen-off",
                                "Screen-Off",
                                "Alt+O Layar Mati",
                                self.config.turn_screen_off,
                                cx.listener(|this, _, _, cx| {
                                    this.config.turn_screen_off = !this.config.turn_screen_off;
                                    if let Some(ref s) = this.session {
                                        this.screen_off_active = this.config.turn_screen_off;
                                        s.set_screen_off(this.screen_off_active);
                                    }
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .gap_2()
                            .child(self.render_bento_tile(
                                "toggle-clipboard",
                                "Clipboard",
                                "Salin-Tempel 2 Arah",
                                self.config.clipboard_sync,
                                cx.listener(|this, _, _, cx| {
                                    this.config.clipboard_sync = !this.config.clipboard_sync;
                                    cx.notify();
                                }),
                            ))
                            .child(self.render_bento_tile(
                                "toggle-awake",
                                "Stay Awake",
                                "Tetap Menyala",
                                self.config.stay_awake,
                                cx.listener(|this, _, _, cx| {
                                    this.config.stay_awake = !this.config.stay_awake;
                                    cx.notify();
                                }),
                            )),
                    ),
            )
    }

    fn render_bento_tile(
        &self,
        id: &'static str,
        title: &'static str,
        subtitle: &'static str,
        enabled: bool,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .px_2p5()
            .py_1p5()
            .rounded_lg()
            .bg(if enabled {
                rgba(0x1E293BFF)
            } else {
                rgba(0x151C26FF)
            })
            .hover(|s| s.bg(rgba(0x232D3DFF)))
            .border_1()
            .border_color(if enabled {
                rgba(0x3B82F688)
            } else {
                rgba(0x243042FF)
            })
            .overflow_hidden()
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_between()
            .on_click(on_click)
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if enabled {
                                Theme::text_primary()
                            } else {
                                Theme::text_secondary()
                            })
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(Theme::text_muted())
                            .child(subtitle),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(7.0))
                    .h(px(7.0))
                    .rounded_full()
                    .bg(if enabled {
                        Theme::success()
                    } else {
                        Theme::border()
                    }),
            )
    }

    fn render_titlebar(&self, is_streaming: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let rec_stats = self
            .session
            .as_ref()
            .map(|s| s.recording_stats())
            .unwrap_or_default();

        let title_text = if let Some(ref notice) = self.transfer_notice {
            notice.clone()
        } else {
            match &self.status {
                SessionStatus::Streaming { .. } => String::new(),
                SessionStatus::Connecting(msg) => msg.clone(),
                _ => "ASC".to_string(),
            }
        };

        div()
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .bg(Theme::bg_app())
            .border_b_1()
            .border_color(Theme::border())
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .px_3()
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(Theme::text_secondary())
                    .child(title_text),
            )
            .child(
                div()
                    .h_full()
                    .flex()
                    .items_center()
                    .when(is_streaming && rec_stats.is_recording, |el| {
                        el.child(
                            div()
                                .id("tb-rec-pill")
                                .mr_1()
                                .px_2()
                                .py_0p5()
                                .rounded_full()
                                .bg(Theme::danger())
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_xs()
                                .text_color(Theme::text_primary())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_recording(cx);
                                }))
                                .child(icon("icons/record.svg", 9.0, Theme::text_primary()))
                                .child("REC"),
                        )
                    })
                    .child(
                        div()
                            .id("win-min")
                            .h_full()
                            .w(px(36.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(Theme::bg_surface_hover()))
                            .cursor_pointer()
                            .window_control_area(WindowControlArea::Min)
                            .on_click(|_, window, _| window.minimize_window())
                            .child(icon("icons/minus.svg", 13.0, Theme::text_secondary())),
                    )
                    .child(
                        div()
                            .id("win-max")
                            .h_full()
                            .w(px(36.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(Theme::bg_surface_hover()))
                            .cursor_pointer()
                            .window_control_area(WindowControlArea::Max)
                            .on_click(|_, window, _| window.zoom_window())
                            .child(icon("icons/maximize.svg", 12.0, Theme::text_secondary())),
                    )
                    .child(
                        div()
                            .id("win-close")
                            .h_full()
                            .w(px(36.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(Theme::danger()))
                            .cursor_pointer()
                            .window_control_area(WindowControlArea::Close)
                            .on_click(|_, window, _| window.remove_window())
                            .child(icon("icons/x.svg", 13.0, Theme::text_secondary())),
                    ),
            )
    }

    fn render_stage(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let vw: f32 = viewport.width.into();
        let vh: f32 = viewport.height.into();
        self.canvas_size = (vw.max(100.0), (vh - TITLEBAR_HEIGHT).max(100.0));

        div()
            .id("mirror-canvas")
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(Theme::bg_stage())
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev, window, cx| this.handle_mouse_down(ev, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev, window, cx| this.handle_mouse_down(ev, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, ev, window, cx| this.handle_mouse_down(ev, window, cx)),
            )
            .on_mouse_move(cx.listener(|this, ev, _, cx| this.handle_mouse_move(ev, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev, _, cx| this.handle_mouse_up(ev, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, ev, _, cx| this.handle_mouse_up(ev, cx)),
            )
            .on_scroll_wheel(cx.listener(|this, ev, _, _| this.handle_scroll(ev)))
            .on_key_down(cx.listener(|this, ev, window, cx| this.handle_key_down(ev, window, cx)))
            .on_key_up(cx.listener(|this, ev, _, _| this.handle_key_up(ev)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                this.handle_external_drop(paths, cx);
            }))
            .drag_over::<ExternalPaths>(|style, _, _, _| style.border_2().border_color(Theme::accent()))
            .child(if let Some(ref render_img) = self.cached_image {
                let (dev_w, dev_h) = self.device_resolution();
                let fit = if dev_w > dev_h {
                    ObjectFit::Fill
                } else {
                    ObjectFit::Contain
                };
                img(Arc::clone(render_img))
                    .size_full()
                    .object_fit(fit)
                    .into_any_element()
            } else {
                div().into_any_element()
            })
            .when(self.keymap_edit_mode, |el| {
                el.child(self.render_keymap_editor_overlay(cx))
            })
    }

    fn render_keymap_editor_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (ox, oy, rw, rh) = self.video_rect();
        let selected_id = self.selected_binding_id;
        let selected_binding = selected_id.and_then(|id| {
            self.keymap_profile
                .bindings
                .iter()
                .find(|b| b.id == id)
                .cloned()
        });

        let mut overlay = div()
            .id("keymap-editor-overlay")
            .absolute()
            .inset_0()
            .bg(rgba(0x00000038));

        for b in &self.keymap_profile.bindings {
            let is_sel = selected_id == Some(b.id);
            let cx_px = ox + b.x * rw;
            let cy_px = oy + b.y * rh;

            match b.kind {
                BindingKind::Tap => {
                    let diam = 38.0f32;
                    let container_w = 64.0f32;
                    let bg_col = if is_sel {
                        rgba(0x2563EBDD)
                    } else {
                        rgba(0x0B1120CC)
                    };
                    let border_col = if is_sel {
                        rgba(0x93C5FDFF)
                    } else {
                        rgba(0xE2E8F077)
                    };

                    overlay = overlay.child(
                        div()
                            .absolute()
                            .left(px(cx_px - container_w * 0.5))
                            .top(px(cy_px - diam * 0.5))
                            .w(px(container_w))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_0p5()
                            .cursor_pointer()
                            .child(
                                div()
                                    .w(px(diam))
                                    .h(px(diam))
                                    .rounded_full()
                                    .bg(bg_col)
                                    .border_2()
                                    .border_color(border_col)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(Theme::text_primary())
                                            .child(b.trigger.badge()),
                                    ),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded_sm()
                                    .bg(rgba(0x0B1120D8))
                                    .border_1()
                                    .border_color(if is_sel {
                                        rgba(0x60A5FA99)
                                    } else {
                                        rgba(0x33415599)
                                    })
                                    .text_size(px(9.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(Theme::text_primary())
                                    .child(b.label.clone()),
                            ),
                    );
                }
                BindingKind::Joystick { radius } | BindingKind::LookStick { radius, .. } => {
                    let is_look = matches!(b.kind, BindingKind::LookStick { .. });
                    let diam = (radius * rw.min(rh) * 2.0).clamp(64.0, 114.0);
                    let ring_bg = if is_sel {
                        rgba(0x2563EB33)
                    } else if is_look {
                        rgba(0x7C3AED28)
                    } else {
                        rgba(0x10B98128)
                    };
                    let ring_border = if is_sel {
                        rgba(0x60A5FAFF)
                    } else if is_look {
                        rgba(0xA78BFACC)
                    } else {
                        rgba(0x34D399CC)
                    };
                    let knob_bg = if is_sel {
                        rgba(0x2563EBDD)
                    } else if is_look {
                        rgba(0x6D28D9CC)
                    } else {
                        rgba(0x059669CC)
                    };

                    overlay = overlay.child(
                        div()
                            .absolute()
                            .left(px(cx_px - diam * 0.5))
                            .top(px(cy_px - diam * 0.5))
                            .w(px(diam))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .child(
                                div()
                                    .w(px(diam))
                                    .h(px(diam))
                                    .rounded_full()
                                    .bg(ring_bg)
                                    .border_2()
                                    .border_color(ring_border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        div()
                                            .w(px(36.0))
                                            .h(px(36.0))
                                            .rounded_full()
                                            .bg(knob_bg)
                                            .border_1()
                                            .border_color(rgba(0xFFFFFF99))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(10.0))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(Theme::text_primary())
                                            .child(b.trigger.badge()),
                                    ),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded_sm()
                                    .bg(rgba(0x0B1120D8))
                                    .border_1()
                                    .border_color(rgba(0x33415599))
                                    .text_size(px(9.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(Theme::text_primary())
                                    .child(b.label.clone()),
                            ),
                    );
                }
            }
        }

        overlay = overlay.child(
            div()
                .absolute()
                .top(px(10.0))
                .left(px(10.0))
                .right(px(10.0))
                .flex()
                .justify_center()
                .child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .rounded_lg()
                        .bg(rgba(0x0B1120EE))
                        .border_1()
                        .border_color(rgba(0x334155CC))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(self.editor_pill(
                                    "km-preset-pubg",
                                    "PUBG",
                                    self.keymap_profile.name == "PUBG Mobile",
                                    cx.listener(|this, _, _, cx| {
                                        this.keymap_profile = KeymapProfile::preset_pubg();
                                        this.selected_binding_id = None;
                                        this.sync_keymap_to_session();
                                        cx.notify();
                                    }),
                                ))
                                .child(self.editor_pill(
                                    "km-preset-mlbb",
                                    "MLBB",
                                    self.keymap_profile.name == "Mobile Legends",
                                    cx.listener(|this, _, _, cx| {
                                        this.keymap_profile = KeymapProfile::preset_mlbb();
                                        this.selected_binding_id = None;
                                        this.sync_keymap_to_session();
                                        cx.notify();
                                    }),
                                ))
                                .child(self.editor_pill(
                                    "km-preset-empty",
                                    "Kosong",
                                    self.keymap_profile.bindings.is_empty(),
                                    cx.listener(|this, _, _, cx| {
                                        this.keymap_profile = KeymapProfile::preset_empty();
                                        this.selected_binding_id = None;
                                        this.sync_keymap_to_session();
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(div().w(px(1.0)).h(px(16.0)).bg(rgba(0x334155CC)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(self.editor_pill(
                                    "km-add-tap",
                                    "+ Tap",
                                    false,
                                    cx.listener(|this, _, _, cx| {
                                        this.add_binding(BindingKind::Tap, cx)
                                    }),
                                ))
                                .child(self.editor_pill(
                                    "km-add-stick",
                                    "+ Stick",
                                    false,
                                    cx.listener(|this, _, _, cx| {
                                        this.add_binding(
                                            BindingKind::Joystick { radius: 0.11 },
                                            cx,
                                        )
                                    }),
                                ))
                                .child(self.editor_pill(
                                    "km-add-look",
                                    "+ Look",
                                    false,
                                    cx.listener(|this, _, _, cx| {
                                        this.add_binding(
                                            BindingKind::LookStick {
                                                radius: 0.13,
                                                sensitivity: 1.0,
                                            },
                                            cx,
                                        )
                                    }),
                                )),
                        )
                        .child(div().w(px(1.0)).h(px(16.0)).bg(rgba(0x334155CC)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(self.editor_pill(
                                    "km-save",
                                    "Simpan",
                                    true,
                                    cx.listener(|this, _, _, cx| this.save_keymap_profile(cx)),
                                ))
                                .child(self.editor_pill(
                                    "km-done",
                                    "Selesai",
                                    false,
                                    cx.listener(|this, _, _, cx| this.toggle_keymap_edit(cx)),
                                )),
                        ),
                ),
        );

        if let Some(sel_b) = selected_binding {
            let is_tap = sel_b.kind == BindingKind::Tap;
            let quick_labels: &[&str] = &[
                "Jump", "Fire", "Scope", "Crouch", "Prone", "Reload", "Loot", "Lean L", "Lean R",
                "Attack", "Skill 1", "Skill 2", "Ult",
            ];

            overlay.child(
                div()
                    .absolute()
                    .bottom(px(10.0))
                    .left(px(10.0))
                    .right(px(10.0))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(rgba(0x0B1120F2))
                            .border_1()
                            .border_color(rgba(0x3B82F6AA))
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(Theme::accent())
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(Theme::text_primary())
                                            .child(format!(
                                                "{} : {}",
                                                sel_b.label,
                                                sel_b.trigger.display_name()
                                            )),
                                    )
                                    .when(is_tap, |el| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(rgba(0x93C5FDFF))
                                                .child("Tekan tombol keyboard untuk ubah (mis. Space, F, R, C)"),
                                        )
                                        .child(self.editor_pill(
                                            "km-quick-space",
                                            "Space",
                                            sel_b.trigger == InputTrigger::Key("space".into()),
                                            cx.listener(|this, _, _, cx| {
                                                this.set_selected_key("space", cx);
                                            }),
                                        ))
                                    })
                                    .child(self.editor_pill(
                                        "km-cycle-btn",
                                        if is_tap { "Gamepad +" } else { "Ganti Mode" },
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            this.cycle_selected_trigger(cx)
                                        }),
                                    ))
                                    .child(
                                        div()
                                            .id("km-del-btn")
                                            .px_2()
                                            .py_1()
                                            .rounded_sm()
                                            .bg(rgba(0xDC2626CC))
                                            .hover(|s| s.bg(Theme::danger()))
                                            .cursor_pointer()
                                            .text_xs()
                                            .text_color(Theme::text_primary())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.delete_selected_binding(cx)
                                            }))
                                            .child("Hapus"),
                                    ),
                            )
                            .when(is_tap, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(Theme::text_muted())
                                                .mr_1()
                                                .child("Aksi:"),
                                        )
                                        .children(quick_labels.iter().map(|&lbl| {
                                            let active = sel_b.label == lbl;
                                            div()
                                                .id(SharedString::from(format!("km-lbl-{lbl}")))
                                                .px_1p5()
                                                .py(px(2.0))
                                                .rounded_sm()
                                                .bg(if active {
                                                    Theme::accent()
                                                } else {
                                                    Theme::bg_surface()
                                                })
                                                .hover(|s| s.bg(Theme::bg_surface_hover()))
                                                .cursor_pointer()
                                                .text_size(px(10.0))
                                                .text_color(Theme::text_primary())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.set_selected_label(lbl, cx);
                                                }))
                                                .child(lbl)
                                        })),
                                )
                            }),
                    ),
            )
        } else {
            overlay.child(
                div()
                    .absolute()
                    .bottom(px(10.0))
                    .left(px(10.0))
                    .right(px(10.0))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .bg(rgba(0x0B1120E0))
                            .border_1()
                            .border_color(rgba(0x33415599))
                            .text_xs()
                            .text_color(Theme::text_secondary())
                            .child("Klik tombol untuk atur key & nama • Seret untuk geser posisi • Alt+J ON/OFF • Alt+K Tutup"),
                    ),
            )
        }
    }

    fn editor_pill(
        &self,
        id: &'static str,
        label: &'static str,
        accent: bool,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(if accent {
                Theme::accent()
            } else {
                Theme::bg_surface()
            })
            .hover(|s| {
                s.bg(if accent {
                    Theme::accent_hover()
                } else {
                    Theme::bg_surface_hover()
                })
            })
            .cursor_pointer()
            .text_xs()
            .text_color(Theme::text_primary())
            .on_click(on_click)
            .child(label)
    }
}

fn icon(path: &'static str, size_px: f32, color: Hsla) -> impl IntoElement {
    svg().path(path).size(px(size_px)).text_color(color)
}

impl Render for AscWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_streaming = matches!(self.status, SessionStatus::Streaming { .. });

        div()
            .id("asc-root")
            .size_full()
            .flex()
            .flex_col()
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                this.handle_external_drop(paths, cx);
            }))
            .drag_over::<ExternalPaths>(|style, _, _, _| style.border_2().border_color(Theme::accent()))
            .bg(if is_streaming {
                Theme::bg_stage()
            } else {
                Theme::bg_sidebar()
            })
            .text_color(Theme::text_primary())
            .child(self.render_titlebar(is_streaming, cx))
            .child(if is_streaming {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.render_stage(window, cx))
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.render_bento_dashboard(cx))
                    .into_any_element()
            })
    }
}

fn asc_hid_usage(key: &str) -> Option<u8> {
    let lower = key.to_ascii_lowercase();
    if lower.len() == 1 {
        let b = lower.as_bytes()[0];
        if b.is_ascii_lowercase() {
            return Some(0x04 + (b - b'a'));
        }
        if b.is_ascii_digit() {
            return Some(if b == b'0' { 0x27 } else { 0x1E + (b - b'1') });
        }
    }
    match lower.as_str() {
        "enter" | "return" => Some(0x28),
        "escape" | "esc" => Some(0x29),
        "backspace" => Some(0x2A),
        "tab" => Some(0x2B),
        "space" | " " => Some(0x2C),
        "right" | "arrowright" => Some(0x4F),
        "left" | "arrowleft" => Some(0x50),
        "down" | "arrowdown" => Some(0x51),
        "up" | "arrowup" => Some(0x52),
        _ => None,
    }
}

fn detect_server_dex_path() -> PathBuf {
    if let Ok(custom) = std::env::var("ASC_SERVER_PATH") {
        return PathBuf::from(custom);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join("asc-server.jar");
            if bundled.is_file() {
                return bundled;
            }
        }
    }
    let tools_candidate = PathBuf::from("tools/asc-server.jar");
    if tools_candidate.is_file() {
        return tools_candidate;
    }
    tools_candidate
}

#[cfg(windows)]
fn open_windows_file_dialog(apk_only: bool) -> Vec<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: *mut std::ffi::c_void,
        h_instance: *mut std::ffi::c_void,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: isize,
        lpfn_hook: *mut std::ffi::c_void,
        lp_template_name: *const u16,
        pv_reserved: *mut std::ffi::c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
    }

    const OFN_ALLOWMULTISELECT: u32 = 0x0000_0200;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_EXPLORER: u32 = 0x0008_0000;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;

    let filter: Vec<u16> = if apk_only {
        "Android APK (*.apk)\0*.apk\0Semua File (*.*)\0*.*\0\0"
            .encode_utf16()
            .collect()
    } else {
        "Semua File (*.*)\0*.*\0Android APK (*.apk)\0*.apk\0\0"
            .encode_utf16()
            .collect()
    };
    let title: Vec<u16> = if apk_only {
        "Pilih File APK untuk Diinstall ke Android\0"
            .encode_utf16()
            .collect()
    } else {
        "Pilih File untuk Dikirim ke /sdcard/Download\0"
            .encode_utf16()
            .collect()
    };

    let mut file_buf = vec![0u16; 32_768];
    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: std::ptr::null_mut(),
        h_instance: std::ptr::null_mut(),
        lpstr_filter: filter.as_ptr(),
        lpstr_custom_filter: std::ptr::null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 1,
        lpstr_file: file_buf.as_mut_ptr(),
        n_max_file: file_buf.len() as u32,
        lpstr_file_title: std::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: std::ptr::null(),
        lpstr_title: title.as_ptr(),
        flags: OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | if apk_only { 0 } else { OFN_ALLOWMULTISELECT },
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: std::ptr::null(),
        l_cust_data: 0,
        lpfn_hook: std::ptr::null_mut(),
        lp_template_name: std::ptr::null(),
        pv_reserved: std::ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };

    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok == 0 {
        return Vec::new();
    }

    let mut parts: Vec<PathBuf> = Vec::new();
    let mut start = 0usize;
    while start < file_buf.len() {
        let len = file_buf[start..]
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(0);
        if len == 0 {
            break;
        }
        parts.push(PathBuf::from(OsString::from_wide(
            &file_buf[start..start + len],
        )));
        start += len + 1;
    }

    if parts.len() <= 1 {
        parts
    } else {
        let dir = &parts[0];
        parts[1..].iter().map(|name| dir.join(name)).collect()
    }
}

#[cfg(not(windows))]
fn open_windows_file_dialog(_apk_only: bool) -> Vec<PathBuf> {
    Vec::new()
}
