use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use asc_adb::{AdbClient, AdbError, ServerProcess};
use asc_audio::{AudioHandle, AudioPlayer, create_audio_decoder};
use asc_hid::{
    GAMEPAD_REPORT_DESC, HidKeyboardState, HidMouseState, KEYBOARD_REPORT_DESC, MOUSE_REPORT_DESC,
    SdlGamepadPoller, UHID_ID_GAMEPAD, UHID_ID_KEYBOARD, UHID_ID_MOUSE, map_key_name_to_hid_usage,
};
use asc_keymap::{KeymapEngine, KeymapProfile};
use asc_protocol::{
    AndroidKeyAction, AndroidMotionAction, AudioCodec, AudioHandshake, ControlMessage, CopyKey,
    DeviceHandshake, MediaPacketHeader, ProtocolError, ScreenPowerMode, SessionConfig, VideoCodec,
    device::device_msg_type,
};
use asc_recorder::{
    MkvRecorder, RecorderError, RecordingConfig, RecordingStats, default_recording_path,
};
use asc_vcam::{VcamError, VirtualCamSink};
use asc_video::{FrameBuffer, VideoError, create_video_decoder};
use parking_lot::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tracing::{debug, error, info, warn};

use crate::clipboard::ClipboardSync;
use crate::input::android_keycode;

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("ADB error: {0}")]
    Adb(#[from] AdbError),

    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),

    #[error("video error: {0}")]
    Video(#[from] VideoError),

    #[error("socket error: {0}")]
    Io(#[from] std::io::Error),

    #[error("timed out waiting for Android server socket on port {0}")]
    ConnectTimeout(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionStatus {
    Idle,
    Connecting(String),
    Streaming {
        device_name: String,
        width: u16,
        height: u16,
    },
    Error(String),
}

#[derive(Debug, Clone)]
pub enum SessionEvent {
    StatusChanged(SessionStatus),
    NewFrame(u64),
    DeviceClipboard(String),
    Log(String),
}

struct StreamMeta {
    device_name: String,
    video_codec: VideoCodec,
    video_width: u16,
    video_height: u16,
    video_config: Option<Vec<u8>>,
    audio_codec: Option<AudioCodec>,
    audio_sample_rate: Option<u32>,
    audio_channels: Option<u16>,
    audio_config: Option<Vec<u8>>,
}

impl Default for StreamMeta {
    fn default() -> Self {
        Self {
            device_name: String::new(),
            video_codec: VideoCodec::H264,
            video_width: 0,
            video_height: 0,
            video_config: None,
            audio_codec: None,
            audio_sample_rate: None,
            audio_channels: None,
            audio_config: None,
        }
    }
}

#[derive(Clone)]
pub struct SessionHandle {
    control_tx: mpsc::UnboundedSender<ControlMessage>,
    stop_tx: watch::Sender<bool>,
    frames: Arc<FrameBuffer>,
    clipboard: Arc<ClipboardSync>,
    audio: Arc<Mutex<Option<AudioHandle>>>,
    recorder: Arc<Mutex<Option<MkvRecorder>>>,
    vcam: Arc<Mutex<Option<VirtualCamSink>>>,
    meta: Arc<Mutex<StreamMeta>>,
    hid_kb: Arc<Mutex<HidKeyboardState>>,
    hid_mouse: Arc<Mutex<HidMouseState>>,
    keymap: Arc<Mutex<KeymapEngine>>,
    keymap_enabled: Arc<AtomicBool>,
}

impl SessionHandle {
    pub fn frames(&self) -> &Arc<FrameBuffer> {
        &self.frames
    }

    pub fn send(&self, msg: ControlMessage) {
        let _ = self.control_tx.send(msg);
    }

    pub fn send_touch(
        &self,
        action: AndroidMotionAction,
        x: i32,
        y: i32,
        screen_width: u16,
        screen_height: u16,
        buttons: u32,
    ) {
        self.send(ControlMessage::InjectTouch {
            action,
            pointer_id: 0,
            x,
            y,
            screen_width,
            screen_height,
            pressure: if action == AndroidMotionAction::Up {
                0.0
            } else {
                1.0
            },
            action_button: buttons,
            buttons,
        });
    }

    pub fn send_scroll(
        &self,
        x: i32,
        y: i32,
        screen_width: u16,
        screen_height: u16,
        hscroll: i32,
        vscroll: i32,
    ) {
        self.send(ControlMessage::InjectScroll {
            x,
            y,
            screen_width,
            screen_height,
            hscroll,
            vscroll,
            buttons: 0,
        });
    }

    pub fn send_key(&self, action: AndroidKeyAction, keycode: u32, metastate: u32) {
        self.send(ControlMessage::InjectKeycode {
            action,
            keycode,
            repeat: 0,
            metastate,
        });
    }

    pub fn tap_key(&self, keycode: u32) {
        self.send_key(AndroidKeyAction::Down, keycode, 0);
        self.send_key(AndroidKeyAction::Up, keycode, 0);
    }

    pub fn send_text(&self, text: String) {
        if !text.is_empty() {
            self.send(ControlMessage::InjectText { text });
        }
    }

    pub fn press_back(&self) {
        self.send(ControlMessage::BackOrScreenOn {
            action: AndroidKeyAction::Down,
        });
        self.send(ControlMessage::BackOrScreenOn {
            action: AndroidKeyAction::Up,
        });
    }

    pub fn press_home(&self) {
        self.tap_key(android_keycode::HOME);
    }

    pub fn press_recents(&self) {
        self.tap_key(android_keycode::APP_SWITCH);
    }

    pub fn press_power(&self) {
        self.tap_key(android_keycode::POWER);
    }

    pub fn press_volume_up(&self) {
        self.tap_key(android_keycode::VOLUME_UP);
    }

    pub fn press_volume_down(&self) {
        self.tap_key(android_keycode::VOLUME_DOWN);
    }

    pub fn set_screen_off(&self, off: bool) {
        self.send(ControlMessage::SetScreenPowerMode {
            mode: if off {
                ScreenPowerMode::Off
            } else {
                ScreenPowerMode::Normal
            },
        });
    }

    pub fn push_clipboard(&self, text: String, paste: bool) {
        let sequence = self.clipboard.next_sequence();
        self.send(ControlMessage::SetClipboard {
            sequence,
            paste,
            text,
        });
    }

    pub fn request_clipboard(&self) {
        self.send(ControlMessage::GetClipboard {
            copy_key: CopyKey::None,
        });
    }

    pub fn update_quality(&self, bit_rate: u32, max_fps: u32) {
        self.send(ControlMessage::UpdateVideoQuality { bit_rate, max_fps });
    }

    pub fn set_audio_muted(&self, muted: bool) {
        if let Some(ref audio) = *self.audio.lock() {
            audio.set_muted(muted);
        }
    }

    pub fn is_audio_muted(&self) -> bool {
        self.audio
            .lock()
            .as_ref()
            .map(|a| a.is_muted())
            .unwrap_or(false)
    }

    pub fn set_audio_volume(&self, volume: f32) {
        if let Some(ref audio) = *self.audio.lock() {
            audio.set_volume(volume);
        }
    }

    pub fn start_recording(&self, custom_path: Option<PathBuf>) -> Result<PathBuf, RecorderError> {
        let meta = self.meta.lock();
        let output_path = custom_path.unwrap_or_else(|| {
            let name = if meta.device_name.is_empty() {
                "android"
            } else {
                &meta.device_name
            };
            default_recording_path(name)
        });

        let cfg = RecordingConfig {
            output_path: output_path.clone(),
            video_codec: meta.video_codec,
            video_width: meta.video_width.max(16),
            video_height: meta.video_height.max(16),
            video_config: meta.video_config.clone(),
            audio_codec: meta.audio_codec,
            audio_sample_rate: meta.audio_sample_rate,
            audio_channels: meta.audio_channels,
            audio_config: meta.audio_config.clone(),
        };
        drop(meta);

        let rec = MkvRecorder::start(cfg)?;
        *self.recorder.lock() = Some(rec);
        Ok(output_path)
    }

    pub fn stop_recording(&self) -> Result<Option<RecordingStats>, RecorderError> {
        let active = self.recorder.lock().take();
        match active {
            Some(rec) => Ok(Some(rec.finish()?)),
            None => Ok(None),
        }
    }

    pub fn recording_stats(&self) -> RecordingStats {
        self.recorder
            .lock()
            .as_ref()
            .map(|r| r.stats())
            .unwrap_or_default()
    }

    pub fn set_virtual_cam(&self, enabled: bool) -> Result<&'static str, VcamError> {
        let mut guard = self.vcam.lock();
        if enabled {
            if let Some(ref existing) = *guard {
                return Ok(existing.backend_name());
            }
            let meta = self.meta.lock();
            let w = (meta.video_width as u32).max(640);
            let h = (meta.video_height as u32).max(480);
            drop(meta);
            let sink = VirtualCamSink::start(w, h, 60)?;
            let name = sink.backend_name();
            *guard = Some(sink);
            Ok(name)
        } else {
            *guard = None;
            Ok("off")
        }
    }

    pub fn is_virtual_cam_active(&self) -> bool {
        self.vcam.lock().is_some()
    }

    pub fn set_keymap_profile(&self, profile: KeymapProfile) {
        let mut km = self.keymap.lock();
        let s = self.frames.stats();
        for msg in km.release_all(s.width as u16, s.height as u16) {
            self.send(msg);
        }
        km.set_profile(profile);
    }

    pub fn set_keymap_enabled(&self, enabled: bool) {
        self.keymap_enabled.store(enabled, Ordering::Relaxed);
        if !enabled {
            let s = self.frames.stats();
            let msgs = self.keymap.lock().release_all(s.width as u16, s.height as u16);
            for msg in msgs {
                self.send(msg);
            }
        }
    }

    pub fn is_keymap_enabled(&self) -> bool {
        self.keymap_enabled.load(Ordering::Relaxed)
    }

    pub fn handle_keymap_key(&self, key: &str, down: bool, dev_w: u16, dev_h: u16) -> bool {
        if !self.keymap_enabled.load(Ordering::Relaxed) {
            return false;
        }
        let (consumed, msgs) = self.keymap.lock().process_key(key, down, dev_w, dev_h);
        for msg in msgs {
            self.send(msg);
        }
        consumed
    }

    pub fn stop(&self) {
        let _ = self.stop_tx.send(true);
    }

    pub fn set_hid_mode(&self, enabled: bool) {
        if enabled {
            self.send(ControlMessage::UhidCreate {
                id: UHID_ID_KEYBOARD,
                vendor_id: 0x18D1,
                product_id: 0x4EE7,
                name: "ASC HID Keyboard".into(),
                report_desc: KEYBOARD_REPORT_DESC.to_vec(),
            });
            self.send(ControlMessage::UhidCreate {
                id: UHID_ID_MOUSE,
                vendor_id: 0x18D1,
                product_id: 0x4EE8,
                name: "ASC HID Mouse".into(),
                report_desc: MOUSE_REPORT_DESC.to_vec(),
            });
        } else {
            self.send(ControlMessage::UhidDestroy {
                id: UHID_ID_KEYBOARD,
            });
            self.send(ControlMessage::UhidDestroy { id: UHID_ID_MOUSE });
        }
    }

    pub fn send_hid_key(
        &self,
        key: &str,
        down: bool,
        shift: bool,
        ctrl: bool,
        alt: bool,
        meta: bool,
    ) {
        let Some(usage) = map_key_name_to_hid_usage(key) else {
            return;
        };
        let mut kb = self.hid_kb.lock();
        let report = if down {
            kb.key_down(usage, shift, ctrl, alt, meta)
        } else {
            kb.key_up(usage, shift, ctrl, alt, meta)
        };
        self.send(ControlMessage::UhidInput {
            id: UHID_ID_KEYBOARD,
            data: report.to_vec(),
        });
    }

    pub fn send_hid_mouse_move(&self, dx: i32, dy: i32) {
        let report = self.hid_mouse.lock().move_rel(dx, dy);
        self.send(ControlMessage::UhidInput {
            id: UHID_ID_MOUSE,
            data: report.to_vec(),
        });
    }

    pub fn send_hid_mouse_button(&self, mask: u8, pressed: bool) {
        let report = self.hid_mouse.lock().set_button(mask, pressed);
        self.send(ControlMessage::UhidInput {
            id: UHID_ID_MOUSE,
            data: report.to_vec(),
        });
    }

    pub fn send_hid_mouse_scroll(&self, hwheel: i32, vwheel: i32) {
        let report = self.hid_mouse.lock().scroll(hwheel, vwheel);
        self.send(ControlMessage::UhidInput {
            id: UHID_ID_MOUSE,
            data: report.to_vec(),
        });
    }
}

pub struct MirrorSession;

impl MirrorSession {
    pub async fn start(
        adb: AdbClient,
        serial: String,
        server_dex: PathBuf,
        config: SessionConfig,
        frames: Arc<FrameBuffer>,
        event_tx: mpsc::UnboundedSender<SessionEvent>,
    ) -> Result<SessionHandle, SessionError> {
        let _ = event_tx.send(SessionEvent::StatusChanged(SessionStatus::Connecting(
            format!("Menyiapkan server di {serial}..."),
        )));

        let server_proc = adb
            .deploy_and_start_server(&serial, &server_dex, &config)
            .await?;

        let _ = event_tx.send(SessionEvent::Log(format!(
            "asc-server dikirim & dijalankan di {serial} (port {})",
            config.local_port
        )));

        let (video_stream, dummy_byte) = connect_video_with_retry(config.local_port, 40).await?;
        let audio_stream = if config.audio_enabled {
            Some(connect_with_retry(config.local_port, 15).await?)
        } else {
            None
        };
        let control_stream = if config.control_enabled {
            Some(connect_with_retry(config.local_port, 15).await?)
        } else {
            None
        };

        let (control_tx, control_rx) = mpsc::unbounded_channel::<ControlMessage>();
        let (stop_tx, stop_rx) = watch::channel(false);
        let clipboard = ClipboardSync::new();
        let audio = Arc::new(Mutex::new(None));
        let recorder = Arc::new(Mutex::new(None));
        let vcam = Arc::new(Mutex::new(None));
        let meta = Arc::new(Mutex::new(StreamMeta::default()));
        let keymap = Arc::new(Mutex::new(KeymapEngine::new(KeymapProfile::default())));
        let keymap_enabled = Arc::new(AtomicBool::new(false));

        let handle = SessionHandle {
            control_tx: control_tx.clone(),
            stop_tx,
            frames: Arc::clone(&frames),
            clipboard: Arc::clone(&clipboard),
            audio: Arc::clone(&audio),
            recorder: Arc::clone(&recorder),
            vcam: Arc::clone(&vcam),
            meta: Arc::clone(&meta),
            hid_kb: Arc::new(Mutex::new(HidKeyboardState::default())),
            hid_mouse: Arc::new(Mutex::new(HidMouseState::default())),
            keymap: Arc::clone(&keymap),
            keymap_enabled: Arc::clone(&keymap_enabled),
        };

        tokio::spawn(run_session_tasks(
            server_proc,
            video_stream,
            dummy_byte,
            audio_stream,
            control_stream,
            config,
            frames,
            clipboard,
            audio,
            recorder,
            vcam,
            meta,
            keymap,
            keymap_enabled,
            control_tx,
            control_rx,
            stop_rx,
            event_tx,
        ));

        Ok(handle)
    }
}

async fn connect_video_with_retry(
    port: u16,
    max_attempts: usize,
) -> Result<(TcpStream, u8), SessionError> {
    let addr = format!("127.0.0.1:{port}");
    for attempt in 1..=max_attempts {
        if let Ok(mut stream) = TcpStream::connect(&addr).await {
            let _ = stream.set_nodelay(true);
            let mut dummy = [0u8; 1];
            if stream.read_exact(&mut dummy).await.is_ok() {
                debug!(port, attempt, "Connected to scrcpy-server video socket");
                return Ok((stream, dummy[0]));
            }
        }
        if attempt < max_attempts {
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
    }
    Err(SessionError::ConnectTimeout(port))
}

async fn connect_with_retry(port: u16, max_attempts: usize) -> Result<TcpStream, SessionError> {
    let addr = format!("127.0.0.1:{port}");
    for attempt in 1..=max_attempts {
        match TcpStream::connect(&addr).await {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                debug!(port, attempt, "Connected to Android server socket");
                return Ok(stream);
            }
            Err(_) if attempt < max_attempts => {
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
            Err(_) => break,
        }
    }
    Err(SessionError::ConnectTimeout(port))
}

#[allow(clippy::too_many_arguments)]
async fn run_session_tasks(
    server_proc: ServerProcess,
    mut video_stream: TcpStream,
    dummy_byte: u8,
    audio_stream: Option<TcpStream>,
    control_stream: Option<TcpStream>,
    config: SessionConfig,
    frames: Arc<FrameBuffer>,
    clipboard: Arc<ClipboardSync>,
    audio_slot: Arc<Mutex<Option<AudioHandle>>>,
    recorder_slot: Arc<Mutex<Option<MkvRecorder>>>,
    vcam_slot: Arc<Mutex<Option<VirtualCamSink>>>,
    meta_slot: Arc<Mutex<StreamMeta>>,
    keymap_slot: Arc<Mutex<KeymapEngine>>,
    keymap_enabled: Arc<AtomicBool>,
    control_tx: mpsc::UnboundedSender<ControlMessage>,
    mut control_rx: mpsc::UnboundedReceiver<ControlMessage>,
    mut stop_rx: watch::Receiver<bool>,
    event_tx: mpsc::UnboundedSender<SessionEvent>,
) {
    let mut handshake_buf = [0u8; DeviceHandshake::WIRE_SIZE];
    handshake_buf[0] = dummy_byte;
    if let Err(err) = video_stream.read_exact(&mut handshake_buf[1..]).await {
        let msg = format!("Gagal membaca handshake dari perangkat: {err}");
        error!("{msg}");
        let _ = event_tx.send(SessionEvent::StatusChanged(SessionStatus::Error(msg)));
        server_proc.shutdown().await;
        return;
    }

    let handshake = match DeviceHandshake::decode(&handshake_buf) {
        Ok(hs) => hs,
        Err(err) => {
            let msg = format!("Handshake protokol tidak valid: {err}");
            error!("{msg}");
            let _ = event_tx.send(SessionEvent::StatusChanged(SessionStatus::Error(msg)));
            server_proc.shutdown().await;
            return;
        }
    };

    {
        let mut m = meta_slot.lock();
        m.device_name = handshake.device_name.clone();
        m.video_codec = handshake.codec().unwrap_or(config.video_codec);
        m.video_width = handshake.width;
        m.video_height = handshake.height;
    }

    info!(
        device = %handshake.device_name,
        width = handshake.width,
        height = handshake.height,
        "Mirroring stream active"
    );

    let _ = event_tx.send(SessionEvent::StatusChanged(SessionStatus::Streaming {
        device_name: handshake.device_name.clone(),
        width: handshake.width,
        height: handshake.height,
    }));

    if config.virtual_cam_enabled {
        match VirtualCamSink::start(
            handshake.width as u32,
            handshake.height as u32,
            config.max_fps.max(30),
        ) {
            Ok(sink) => {
                let _ = event_tx.send(SessionEvent::Log(format!(
                    "Webcam Virtual aktif: {}",
                    sink.backend_name()
                )));
                *vcam_slot.lock() = Some(sink);
            }
            Err(err) => {
                let _ = event_tx.send(SessionEvent::Log(format!("Webcam Virtual gagal: {err}")));
            }
        }
    }

    let mut bg_handles = Vec::new();

    if let Some(audio_stream) = audio_stream {
        let stop_audio = stop_rx.clone();
        let audio_slot_c = Arc::clone(&audio_slot);
        let rec_slot_c = Arc::clone(&recorder_slot);
        let meta_slot_c = Arc::clone(&meta_slot);
        let ev_audio = event_tx.clone();
        bg_handles.push(tokio::spawn(async move {
            run_audio_task(
                audio_stream,
                stop_audio,
                audio_slot_c,
                rec_slot_c,
                meta_slot_c,
                ev_audio,
            )
            .await;
        }));
    }

    if let Some(ctrl_stream) = control_stream {
        let (mut ctrl_reader, mut ctrl_writer) = ctrl_stream.into_split();

        let mut stop_writer = stop_rx.clone();
        bg_handles.push(tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop_writer.changed() => break,
                    maybe_msg = control_rx.recv() => {
                        let Some(msg) = maybe_msg else { break };
                        match msg.encode() {
                            Ok(bytes) if !bytes.is_empty() => {
                                if let Err(err) = ctrl_writer.write_all(&bytes).await {
                                    warn!("Control socket write error: {err}");
                                    break;
                                }
                            }
                            Ok(_) => {}
                            Err(err) => warn!("Failed to encode control message: {err}"),
                        }
                    }
                }
            }
        }));

        let mut stop_reader = stop_rx.clone();
        let cb_in = Arc::clone(&clipboard);
        let ev_in = event_tx.clone();
        bg_handles.push(tokio::spawn(async move {
            loop {
                let mut kind_buf = [0u8; 1];
                tokio::select! {
                    _ = stop_reader.changed() => break,
                    res = ctrl_reader.read_exact(&mut kind_buf) => {
                        if res.is_err() {
                            break;
                        }
                    }
                }
                match kind_buf[0] {
                    device_msg_type::CLIPBOARD_CHANGED => {
                        let mut len_buf = [0u8; 4];
                        if ctrl_reader.read_exact(&mut len_buf).await.is_err() {
                            break;
                        }
                        let len = u32::from_be_bytes(len_buf) as usize;
                        if len > 256 * 1024 {
                            break;
                        }
                        let mut text_buf = vec![0u8; len];
                        if ctrl_reader.read_exact(&mut text_buf).await.is_err() {
                            break;
                        }
                        if let Ok(text) = String::from_utf8(text_buf) {
                            cb_in.apply_from_device(text.clone());
                            let _ = ev_in.send(SessionEvent::DeviceClipboard(text));
                        }
                    }
                    device_msg_type::ACK_CLIPBOARD => {
                        let mut seq_buf = [0u8; 8];
                        if ctrl_reader.read_exact(&mut seq_buf).await.is_err() {
                            break;
                        }
                    }
                    _ => break,
                }
            }
        }));

        if config.turn_screen_off {
            let _ = control_tx.send(ControlMessage::SetScreenPowerMode {
                mode: ScreenPowerMode::Off,
            });
        }

        if config.hid_mode {
            let _ = control_tx.send(ControlMessage::UhidCreate {
                id: UHID_ID_KEYBOARD,
                vendor_id: 0x18D1,
                product_id: 0x4EE7,
                name: "ASC HID Keyboard".into(),
                report_desc: KEYBOARD_REPORT_DESC.to_vec(),
            });
            let _ = control_tx.send(ControlMessage::UhidCreate {
                id: UHID_ID_MOUSE,
                vendor_id: 0x18D1,
                product_id: 0x4EE8,
                name: "ASC HID Mouse".into(),
                report_desc: MOUSE_REPORT_DESC.to_vec(),
            });
        }

        if config.gamepad_enabled {
            let stop_gp = stop_rx.clone();
            let tx_gp = control_tx.clone();
            let ev_gp = event_tx.clone();
            let km_slot = Arc::clone(&keymap_slot);
            let km_enabled = Arc::clone(&keymap_enabled);
            let frames_gp = Arc::clone(&frames);
            let meta_gp = Arc::clone(&meta_slot);
            let _ = std::thread::Builder::new()
                .name("asc-sdl-gamepad".into())
                .spawn(move || {
                    let mut poller = SdlGamepadPoller::new();
                    let mut uhid_registered = false;
                    loop {
                        if *stop_gp.borrow() {
                            break;
                        }
                        if km_enabled.load(Ordering::Relaxed) {
                            if let Some(snap) = poller.poll_snapshot() {
                                let stats = frames_gp.stats();
                                let (w, h) = if stats.width > 0 && stats.height > 0 {
                                    (stats.width as u16, stats.height as u16)
                                } else {
                                    let m = meta_gp.lock();
                                    (m.video_width, m.video_height)
                                };
                                let msgs = km_slot.lock().process_gamepad(&snap, w, h);
                                for msg in msgs {
                                    let _ = tx_gp.send(msg);
                                }
                            }
                        } else {
                            let updates = poller.poll();
                            if !uhid_registered && poller.connected_count() > 0 {
                                let names = poller.connected_names().join(", ");
                                let _ = tx_gp.send(ControlMessage::UhidCreate {
                                    id: UHID_ID_GAMEPAD,
                                    vendor_id: 0x045E,
                                    product_id: 0x028E,
                                    name: "ASC SDL2 Gamepad".into(),
                                    report_desc: GAMEPAD_REPORT_DESC.to_vec(),
                                });
                                uhid_registered = true;
                                let _ = ev_gp.send(SessionEvent::Log(format!(
                                    "Gamepad aktif (SDL2 GameControllerDB): {names}"
                                )));
                            }
                            for u in updates {
                                let _ = tx_gp.send(ControlMessage::UhidInput {
                                    id: UHID_ID_GAMEPAD,
                                    data: u.report.to_vec(),
                                });
                            }
                        }
                        std::thread::sleep(Duration::from_millis(8)); // ~125Hz
                    }
                    if uhid_registered {
                        let _ = tx_gp.send(ControlMessage::UhidDestroy {
                            id: UHID_ID_GAMEPAD,
                        });
                    }
                });
        }

        if config.clipboard_sync {
            let mut stop_cb = stop_rx.clone();
            let cb_poll = Arc::clone(&clipboard);
            let tx_cb = control_tx.clone();
            bg_handles.push(tokio::spawn(async move {
                let mut ticker = tokio::time::interval(Duration::from_millis(350));
                loop {
                    tokio::select! {
                        _ = stop_cb.changed() => break,
                        _ = ticker.tick() => {
                            if let Some((sequence, text)) = cb_poll.poll_host_change() {
                                let _ = tx_cb.send(ControlMessage::SetClipboard {
                                    sequence,
                                    paste: false,
                                    text,
                                });
                            }
                        }
                    }
                }
            }));
        }
    }

    let mut decoder = match create_video_decoder(
        handshake.codec_id,
        handshake.width,
        handshake.height,
    ) {
        Ok(d) => {
            let _ = event_tx.send(SessionEvent::Log(format!(
                "Dekoder video aktif: {}",
                d.name()
            )));
            d
        }
        Err(err) => {
            let msg = format!("Gagal inisialisasi dekoder video: {err}");
            error!("{msg}");
            let _ = event_tx.send(SessionEvent::StatusChanged(SessionStatus::Error(msg)));
            server_proc.shutdown().await;
            return;
        }
    };

    let mut hdr_buf = [0u8; MediaPacketHeader::WIRE_SIZE];
    let mut payload_buf = Vec::with_capacity(256 * 1024);
    let mut logged_decode_error = false;

    loop {
        tokio::select! {
            _ = stop_rx.changed() => {
                info!("Session stop requested");
                break;
            }
            res = video_stream.read_exact(&mut hdr_buf) => {
                if let Err(err) = res {
                    info!("Video stream closed: {err}");
                    break;
                }
            }
        }

        let header = match MediaPacketHeader::decode(&hdr_buf) {
            Ok(h) => h,
            Err(err) => {
                warn!("Invalid media packet header: {err}");
                break;
            }
        };

        let size = header.size as usize;
        if size > 16 * 1024 * 1024 {
            warn!("Oversized video packet ({size} bytes), closing session");
            break;
        }

        payload_buf.resize(size, 0);
        if let Err(err) = video_stream.read_exact(&mut payload_buf).await {
            info!("Video stream ended mid-packet: {err}");
            break;
        }

        frames.record_encoded_bytes(size);

        if header.is_config {
            meta_slot.lock().video_config = Some(payload_buf.clone());
        } else if let Some(ref mut rec) = *recorder_slot.lock() {
            if let Err(err) = rec.write_video_frame(header.pts_us, header.is_keyframe, &payload_buf)
            {
                warn!("MKV video write error: {err}");
            }
        }

        match decoder.decode_packet(&payload_buf, header.is_config, header.is_keyframe) {
            Ok(Some((w, h, bgra))) => {
                if let Some(ref mut vcam) = *vcam_slot.lock() {
                    if let Err(err) = vcam.push_bgra(w, h, &bgra) {
                        debug!("VirtualCam write warning: {err}");
                    }
                }
                let seq = frames.push_frame(w, h, header.pts_us, bgra);
                let _ = event_tx.send(SessionEvent::NewFrame(seq));
            }
            Ok(None) => {}
            Err(err) => {
                warn!("Video decode error ({}): {err}", decoder.name());
                if !logged_decode_error {
                    logged_decode_error = true;
                    let _ = event_tx.send(SessionEvent::Log(format!(
                        "Decode video error ({}): {err}",
                        decoder.name()
                    )));
                }
            }
        }
    }

    if let Some(rec) = recorder_slot.lock().take() {
        if let Ok(stats) = rec.finish() {
            if let Some(path) = stats.output_path {
                let _ = event_tx.send(SessionEvent::Log(format!(
                    "Rekaman disimpan: {}",
                    path.display()
                )));
            }
        }
    }

    *vcam_slot.lock() = None;
    *audio_slot.lock() = None;
    for h in bg_handles {
        h.abort();
    }
    frames.clear();
    server_proc.shutdown().await;
    let _ = event_tx.send(SessionEvent::StatusChanged(SessionStatus::Idle));
}

async fn run_audio_task(
    mut stream: TcpStream,
    mut stop_rx: watch::Receiver<bool>,
    audio_slot: Arc<Mutex<Option<AudioHandle>>>,
    recorder_slot: Arc<Mutex<Option<MkvRecorder>>>,
    meta_slot: Arc<Mutex<StreamMeta>>,
    event_tx: mpsc::UnboundedSender<SessionEvent>,
) {
    let mut hs_buf = [0u8; AudioHandshake::WIRE_SIZE];
    if stream.read_exact(&mut hs_buf).await.is_err() {
        return;
    }
    let hs = match AudioHandshake::decode(&hs_buf) {
        Ok(h) => h,
        Err(err) => {
            warn!("Invalid audio handshake: {err}");
            return;
        }
    };
    if !hs.is_enabled() {
        let _ = event_tx.send(SessionEvent::Log(
            "Audio tidak didukung/dinonaktifkan di perangkat Android ini.".into(),
        ));
        return;
    }

    let mut audio_decoder = match create_audio_decoder(hs.codec_id) {
        Ok(d) => d,
        Err(err) => {
            let _ = event_tx.send(SessionEvent::Log(format!(
                "Codec audio tidak didukung (0x{:08x}): {err}",
                hs.codec_id
            )));
            return;
        }
    };

    {
        let mut m = meta_slot.lock();
        m.audio_codec = hs.codec();
        m.audio_sample_rate = Some(hs.sample_rate);
        m.audio_channels = Some(hs.channels);
    }

    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (audio_stop_tx, audio_stop_rx) = std::sync::mpsc::channel::<()>();
    let sr = hs.sample_rate;
    let ch = hs.channels;

    std::thread::Builder::new()
        .name("asc-wasapi-audio".into())
        .spawn(move || {
            match AudioPlayer::start(sr, ch) {
                Ok(player) => {
                    let handle = player.handle();
                    let _ = ready_tx.send(Ok(handle));
                    let _ = audio_stop_rx.recv();
                    drop(player);
                }
                Err(err) => {
                    let _ = ready_tx.send(Err(err.to_string()));
                }
            }
        })
        .ok();

    let player_handle = match ready_rx.recv() {
        Ok(Ok(h)) => {
            *audio_slot.lock() = Some(h.clone());
            let _ = event_tx.send(SessionEvent::Log(format!(
                "Audio aktif: {} Hz, {} ch • {} (WASAPI)",
                hs.sample_rate,
                hs.channels,
                audio_decoder.name()
            )));
            Some(h)
        }
        Ok(Err(err)) => {
            let _ = event_tx.send(SessionEvent::Log(format!("Audio WASAPI gagal: {err}")));
            None
        }
        Err(_) => None,
    };

    let mut hdr_buf = [0u8; MediaPacketHeader::WIRE_SIZE];
    let mut payload = Vec::with_capacity(8192);

    loop {
        tokio::select! {
            _ = stop_rx.changed() => break,
            res = stream.read_exact(&mut hdr_buf) => {
                if res.is_err() {
                    break;
                }
            }
        }
        let Ok(hdr) = MediaPacketHeader::decode(&hdr_buf) else {
            break;
        };
        let len = hdr.size as usize;
        if len > 1024 * 1024 {
            break;
        }
        payload.resize(len, 0);
        if stream.read_exact(&mut payload).await.is_err() {
            break;
        }

        if hdr.is_config {
            meta_slot.lock().audio_config = Some(payload.clone());
        } else if let Some(ref mut rec) = *recorder_slot.lock() {
            let _ = rec.write_audio_packet(hdr.pts_us, &payload);
        }

        match audio_decoder.decode_packet(&payload, hdr.is_config) {
            Ok(pcm) if !pcm.is_empty() => {
                if let Some(ref handle) = player_handle {
                    handle.push_pcm_i16(&pcm);
                }
            }
            Ok(_) => {}
            Err(err) => {
                warn!("Audio decode error ({}): {err}", audio_decoder.name());
            }
        }
    }

    drop(audio_stop_tx);
}
