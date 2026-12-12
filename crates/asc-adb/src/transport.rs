use std::path::{Path, PathBuf};
use std::process::Stdio;

use asc_protocol::SessionConfig;
use tokio::process::{Child, Command};
use tracing::{debug, info};

use crate::discovery::{
    AndroidDevice, ConnectionKind, DeviceBatteryInfo, DeviceState, MdnsService, RemoteFileEntry,
    parse_devices_output, parse_ip_route_src, parse_mdns_services,
};
use crate::error::AdbError;

pub const REMOTE_SERVER_PATH: &str = "/data/local/tmp/asc-server.jar";

pub const SERVER_MAIN_CLASS: &str = "com.asc.server.Server";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct ServerProcess {
    child: Child,
    serial: String,
    local_port: u16,
    adb_path: PathBuf,
}

impl ServerProcess {
    pub async fn shutdown(mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
        let mut cmd = Command::new(&self.adb_path);
        apply_no_window(&mut cmd);
        let _ = cmd
            .args([
                "-s",
                &self.serial,
                "forward",
                "--remove",
                &format!("tcp:{}", self.local_port),
            ])
            .output()
            .await;
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.child.try_wait()
    }
}

#[derive(Debug, Clone)]
pub struct AdbClient {
    adb_path: PathBuf,
}

impl AdbClient {
    pub fn detect() -> Result<Self, AdbError> {
        if let Ok(custom) = std::env::var("ADB_PATH") {
            let p = PathBuf::from(custom);
            if p.is_file() {
                return Ok(Self { adb_path: p });
            }
        }

        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let candidate = dir.join(adb_binary_name());
                if candidate.is_file() {
                    return Ok(Self { adb_path: candidate });
                }
            }
        }
        let local_tools = PathBuf::from("tools")
            .join("platform-tools")
            .join(adb_binary_name());
        if local_tools.is_file() {
            return Ok(Self {
                adb_path: local_tools,
            });
        }

        #[cfg(windows)]
        {
            for env_var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
                if let Ok(sdk) = std::env::var(env_var) {
                    let candidate = PathBuf::from(sdk).join("platform-tools").join("adb.exe");
                    if candidate.is_file() {
                        return Ok(Self { adb_path: candidate });
                    }
                }
            }
            if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
                for candidate in [
                    PathBuf::from(&local_app_data)
                        .join("Microsoft")
                        .join("WinGet")
                        .join("Links")
                        .join("adb.exe"),
                    PathBuf::from(&local_app_data)
                        .join("Android")
                        .join("Sdk")
                        .join("platform-tools")
                        .join("adb.exe"),
                ] {
                    if candidate.is_file() {
                        return Ok(Self { adb_path: candidate });
                    }
                }
            }
            if let Ok(profile) = std::env::var("USERPROFILE") {
                let candidate = PathBuf::from(profile)
                    .join("scoop")
                    .join("shims")
                    .join("adb.exe");
                if candidate.is_file() {
                    return Ok(Self { adb_path: candidate });
                }
            }
        }

        Ok(Self {
            adb_path: PathBuf::from(adb_binary_name()),
        })
    }

    pub fn with_path(adb_path: PathBuf) -> Self {
        Self { adb_path }
    }

    pub fn adb_path(&self) -> &Path {
        &self.adb_path
    }

    async fn run_adb(&self, args: &[&str]) -> Result<String, AdbError> {
        let mut cmd = Command::new(&self.adb_path);
        apply_no_window(&mut cmd);
        let output = cmd.args(args).output().await.map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                AdbError::AdbNotFound
            } else {
                AdbError::Io(err)
            }
        })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let detail = if stderr.is_empty() { stdout } else { stderr };
            return Err(AdbError::CommandFailed {
                cmd: format!("adb {}", args.join(" ")),
                stderr: detail,
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    pub async fn list_devices(&self) -> Result<Vec<AndroidDevice>, AdbError> {
        let out = self.run_adb(&["devices", "-l"]).await?;
        Ok(parse_devices_output(&out))
    }

    pub async fn list_mdns_services(&self) -> Result<Vec<MdnsService>, AdbError> {
        let out = self.run_adb(&["mdns", "services"]).await?;
        Ok(parse_mdns_services(&out))
    }

    pub async fn discover_and_autoconnect_wifi(
        &self,
    ) -> Result<(Vec<AndroidDevice>, Vec<String>), AdbError> {
        let initial = self.list_devices().await?;
        let mut mutated = false;

        for dev in &initial {
            if dev.connection == ConnectionKind::TcpIp && dev.state == DeviceState::Offline {
                let _ = self.disconnect_tcpip(&dev.serial).await;
                mutated = true;
            }
        }

        let existing = if mutated {
            self.list_devices().await?
        } else {
            initial
        };
        let mut connected_addrs = Vec::new();

        if let Ok(services) = self.list_mdns_services().await {
            let mut candidates: Vec<&MdnsService> =
                services.iter().filter(|s| s.is_connectable()).collect();
            candidates.sort_by_key(|s| {
                if s.service_type == "_adb-tls-connect._tcp" {
                    0
                } else {
                    1
                }
            });

            let mut tried_ips = std::collections::HashSet::new();
            for svc in candidates {
                let ip = svc.address.split(':').next().unwrap_or(&svc.address);
                let already_online = existing.iter().any(|d| {
                    d.state == DeviceState::Online
                        && (d.serial == svc.address
                            || d.serial.starts_with(&format!("{ip}:"))
                            || d.serial == svc.instance_name)
                });
                if already_online || !tried_ips.insert(ip.to_string()) {
                    continue;
                }
                if let Ok(out) = self.connect_tcpip(&svc.address).await {
                    if out.contains("connected to") {
                        connected_addrs.push(svc.address.clone());
                    }
                }
            }
        }

        if connected_addrs.is_empty() {
            Ok((existing, connected_addrs))
        } else {
            let refreshed = self.list_devices().await?;
            Ok((refreshed, connected_addrs))
        }
    }

    pub async fn switch_usb_to_wifi(&self, serial: &str) -> Result<String, AdbError> {
        let route = self.run_adb(&["-s", serial, "shell", "ip", "route"]).await?;
        let ip = parse_ip_route_src(&route).ok_or_else(|| AdbError::CommandFailed {
            cmd: "ip route".into(),
            stderr: "IP Wi-Fi HP tidak ditemukan — pastikan HP terhubung ke Wi-Fi yang sama".into(),
        })?;
        self.enable_tcpip(serial, 5555).await?;
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        let addr = format!("{ip}:5555");
        self.connect_tcpip(&addr).await?;
        Ok(addr)
    }

    pub async fn enable_tcpip(&self, serial: &str, port: u16) -> Result<String, AdbError> {
        let port_str = port.to_string();
        self.run_adb(&["-s", serial, "tcpip", &port_str]).await
    }

    pub async fn connect_tcpip(&self, address: &str) -> Result<String, AdbError> {
        self.run_adb(&["connect", address]).await
    }

    pub async fn disconnect_tcpip(&self, address: &str) -> Result<String, AdbError> {
        self.run_adb(&["disconnect", address]).await
    }

    pub async fn install_apk(&self, serial: &str, apk_path: &Path) -> Result<String, AdbError> {
        let path_str = apk_path.to_string_lossy().into_owned();
        info!(serial, apk = %path_str, "Installing APK");
        self.run_adb(&["-s", serial, "install", "-r", "-t", &path_str])
            .await
    }

    pub async fn push_file_to_sdcard(
        &self,
        serial: &str,
        local_path: &Path,
        remote_dir: &str,
    ) -> Result<String, AdbError> {
        let file_name = local_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let local_str = local_path.to_string_lossy().into_owned();
        let remote_target = format!("{}/{file_name}", remote_dir.trim_end_matches('/'));

        info!(serial, local = %local_str, remote = %remote_target, "Pushing file to /sdcard");
        self.run_adb(&["-s", serial, "push", &local_str, &remote_target])
            .await?;

        let scan_cmd = format!(
            "am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d \"file://{remote_target}\""
        );
        let _ = self.run_adb(&["-s", serial, "shell", &scan_cmd]).await;

        Ok(remote_target)
    }

    pub async fn get_battery_info(&self, serial: &str) -> Result<DeviceBatteryInfo, AdbError> {
        let out = self
            .run_adb(&["-s", serial, "shell", "dumpsys", "battery"])
            .await?;
        DeviceBatteryInfo::parse_dumpsys(&out).ok_or_else(|| AdbError::CommandFailed {
            cmd: "dumpsys battery".into(),
            stderr: "Gagal membaca info baterai".into(),
        })
    }

    pub async fn list_user_packages(&self, serial: &str) -> Result<Vec<String>, AdbError> {
        let out = self
            .run_adb(&["-s", serial, "shell", "pm", "list", "packages", "-3"])
            .await?;
        let mut pkgs: Vec<String> = out
            .lines()
            .filter_map(|l| l.trim().strip_prefix("package:").map(str::to_string))
            .filter(|p| !p.is_empty())
            .collect();
        pkgs.sort();
        Ok(pkgs)
    }

    pub async fn launch_package(&self, serial: &str, package: &str) -> Result<String, AdbError> {
        let cmd = format!("monkey -p {package} -c android.intent.category.LAUNCHER 1");
        self.run_adb(&["-s", serial, "shell", &cmd]).await
    }

    pub async fn list_recent_phone_files(
        &self,
        serial: &str,
    ) -> Result<Vec<RemoteFileEntry>, AdbError> {
        let mut files = Vec::new();
        for (dir, label) in [
            ("/sdcard/Download", "Download"),
            ("/sdcard/DCIM/Camera", "Camera"),
        ] {
            let cmd = format!("ls -1t \"{dir}\" 2>/dev/null | head -n 25");
            if let Ok(out) = self.run_adb(&["-s", serial, "shell", &cmd]).await {
                for line in out.lines() {
                    let name = line.trim();
                    if name.is_empty() || name.starts_with('.') {
                        continue;
                    }
                    files.push(RemoteFileEntry {
                        remote_path: format!("{dir}/{name}"),
                        name: name.to_string(),
                        folder: label.to_string(),
                    });
                }
            }
        }
        Ok(files)
    }

    pub async fn pull_file_to_pc(
        &self,
        serial: &str,
        remote_path: &str,
    ) -> Result<PathBuf, AdbError> {
        let file_name = remote_path
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("downloaded_file");
        let base_dir = std::env::var("USERPROFILE")
            .map(|u| PathBuf::from(u).join("Downloads").join("ASC"))
            .unwrap_or_else(|_| PathBuf::from("downloads"));
        let _ = std::fs::create_dir_all(&base_dir);
        let local_target = base_dir.join(file_name);
        let local_str = local_target.to_string_lossy().into_owned();
        info!(serial, remote = remote_path, local = %local_str, "Pulling file from Android");
        self.run_adb(&["-s", serial, "pull", remote_path, &local_str])
            .await?;
        Ok(local_target)
    }

    pub async fn shell_keyevent(&self, serial: &str, keycode: u32) -> Result<String, AdbError> {
        let code = keycode.to_string();
        self.run_adb(&["-s", serial, "shell", "input", "keyevent", &code])
            .await
    }

    pub async fn deploy_and_start_server(
        &self,
        serial: &str,
        server_dex_path: &Path,
        config: &SessionConfig,
    ) -> Result<ServerProcess, AdbError> {
        if !server_dex_path.is_file() {
            return Err(AdbError::ServerBinaryNotFound(
                server_dex_path.to_path_buf(),
            ));
        }

        let dex_str = server_dex_path.to_string_lossy().into_owned();
        info!(serial, dex = %dex_str, "Pushing custom Android server DEX");
        self.run_adb(&["-s", serial, "push", &dex_str, REMOTE_SERVER_PATH])
            .await?;

        let local_spec = format!("tcp:{}", config.local_port);
        let remote_spec = format!("localabstract:{}", config.socket_name);
        debug!(serial, %local_spec, %remote_spec, "Setting up ADB forward");
        self.run_adb(&["-s", serial, "forward", &local_spec, &remote_spec])
            .await?;

        let server_args = config.to_server_args().join(" ");
        let shell_cmd = format!(
            "CLASSPATH={REMOTE_SERVER_PATH} app_process / {SERVER_MAIN_CLASS} {server_args}"
        );
        info!(serial, %shell_cmd, "Starting Android server via app_process");

        let mut cmd = Command::new(&self.adb_path);
        apply_no_window(&mut cmd);
        cmd.args(["-s", serial, "shell", &shell_cmd])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let child = cmd.spawn().map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                AdbError::AdbNotFound
            } else {
                AdbError::Io(err)
            }
        })?;

        Ok(ServerProcess {
            child,
            serial: serial.to_string(),
            local_port: config.local_port,
            adb_path: self.adb_path.clone(),
        })
    }
}

fn adb_binary_name() -> &'static str {
    #[cfg(windows)]
    {
        "adb.exe"
    }
    #[cfg(not(windows))]
    {
        "adb"
    }
}

fn apply_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}
