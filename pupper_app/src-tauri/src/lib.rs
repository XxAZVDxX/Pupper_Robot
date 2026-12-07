//! Tauri commands behind the pairing UI.
//!
//! Everything that touches the network is blocking (CLI calls, HTTP polling), so the
//! commands are `async` and hand the work to [`tauri::async_runtime::spawn_blocking`];
//! otherwise the launcher window would freeze while we wait for the robot.
//!
//! The BLE commands are the exception: [`ble`] is already asynchronous and must be
//! awaited on this runtime, because its transport panics if it is driven from a
//! blocking call inside a tokio worker.

mod ble;
mod pairing;
mod wifi;

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

/// How long to keep retrying `GET /pupper/pairing` after joining the AP. Covers the
/// DHCP handshake plus the first couple of ARP round trips.
const READY_TIMEOUT: Duration = Duration::from_secs(20);

/// Label of the window that hosts the robot dashboard.
const DASHBOARD_LABEL: &str = "robot";

/// Shown in the header and reused the next time the app starts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub pin: String,
    pub ssid: String,
    pub url: String,
    /// Unix seconds; the UI sorts history by this.
    pub paired_at: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Environment {
    pub os: String,
    /// False on mobile, where the OS forbids joining a network programmatically.
    pub auto_wifi: bool,
    /// False when the CLI we drive (`nmcli`, `netsh`, `networksetup`) is missing.
    pub toolchain: bool,
    pub note: String,
    pub current_ssid: Option<String>,
    pub last_device: Option<Device>,
}

/// Only used to remember the previously joined network so the user can go back.
#[derive(Default)]
struct Session {
    previous_ssid: Mutex<Option<String>>,
}

fn state_file(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("paired-device.json"))
}

fn load_device(app: &AppHandle) -> Option<Device> {
    let path = state_file(app)?;
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn store_device(app: &AppHandle, device: &Device) -> Result<(), String> {
    let path = state_file(app).ok_or("取不到应用配置目录")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败：{e}"))?;
    }
    let raw = serde_json::to_string_pretty(device).map_err(|e| format!("序列化失败：{e}"))?;
    std::fs::write(&path, raw).map_err(|e| format!("保存配对信息失败：{e}"))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Run blocking network work off the UI thread.
async fn blocking<F, T>(work: F) -> Result<T, String>
where
    F: FnOnce() -> Result<T, String> + Send + 'static,
    T: Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| format!("后台任务失败：{e}"))?
}

#[tauri::command]
async fn environment(app: AppHandle) -> Result<Environment, String> {
    let caps = wifi::capabilities();
    let toolchain = wifi::toolchain_available();
    let current = blocking(|| Ok(wifi::current())).await.ok().flatten();
    let last_device = load_device(&app);
    Ok(Environment {
        os: caps.os,
        auto_wifi: caps.auto_wifi && toolchain,
        toolchain,
        note: caps.note,
        current_ssid: current,
        last_device,
    })
}

/// What a scan hands back to the UI: the SSID plus the pairing code it advertises, so
/// the frontend never has to re-implement the `#123456` parsing.
#[derive(Debug, Clone, Serialize)]
pub struct ScanResult {
    pub ssid: String,
    pub code: Option<String>,
    pub rssi: Option<i32>,
    pub secured: bool,
}

#[tauri::command]
async fn scan_networks() -> Result<Vec<ScanResult>, String> {
    if !wifi::toolchain_available() {
        return Ok(Vec::new());
    }
    blocking(|| {
        Ok(wifi::scan()
            .into_iter()
            .map(|net| ScanResult {
                code: net.pairing_code(),
                ssid: net.ssid,
                rssi: net.rssi,
                secured: net.secured,
            })
            .collect())
    })
    .await
}

/// Full desktop flow: pick the robot advertising `pin`, join its AP, verify, remember.
///
/// `prefix` lets someone with a renamed robot narrow the scan; empty means "any SSID
/// whose `#code` equals the PIN".
#[tauri::command]
async fn pair(app: AppHandle, pin: String, prefix: Option<String>) -> Result<Device, String> {
    let pin = pairing::normalize_pin(&pin)?;
    let prefix = prefix.unwrap_or_default().trim().to_string();

    // The network work runs on a blocking thread, so it must not borrow `app`.
    let (device, previous) = blocking(move || {
        let networks = wifi::scan();
        let mut candidates: Vec<wifi::Network> = networks
            .into_iter()
            .filter(|net| pairing::ssid_matches_pin(&net.ssid, &pin))
            .filter(|net| prefix.is_empty() || net.ssid.starts_with(&prefix))
            .collect();
        // Strongest signal first: that is the robot on the desk, not the one in the
        // next room.
        candidates.sort_by_key(|net| std::cmp::Reverse(net.rssi.unwrap_or(i32::MIN)));

        let target = candidates.into_iter().next().ok_or_else(|| {
            if prefix.is_empty() {
                format!("没有扫到配对码为 {pin} 的机器人。请确认机器人已开机并开启了 Wi-Fi。")
            } else {
                format!("没有扫到名称以「{prefix}」开头、配对码为 {pin} 的机器人。")
            }
        })?;

        // Remember where we came from so the footer can offer a way back.
        let previous = wifi::current().filter(|ssid| *ssid != target.ssid);

        wifi::join(&target.ssid, pairing::AP_PASSWORD).map_err(|e| {
            format!("{e}\n请检查系统是否有切换 Wi-Fi 的权限（macOS 需在 系统设置 → 隐私与安全性 中允许本应用）。")
        })?;

        match pairing::wait_for_robot(pairing::ROBOT_URL, READY_TIMEOUT) {
            Ok(found) if found.code == pin => Ok((
                Device {
                    pin: found.code,
                    ssid: target.ssid,
                    url: found.url,
                    paired_at: now_secs(),
                },
                previous,
            )),
            Ok(found) => {
                // Someone is squatting on the SSID pattern, or two robots are in range.
                wifi::forget(&target.ssid);
                Err(format!(
                    "连上了 {}，但它报的配对码是 {}，与输入不符。",
                    target.ssid, found.code
                ))
            }
            Err(err) => {
                wifi::forget(&target.ssid);
                Err(format!(
                    "已连上 {}，但打不开 {}：{err}",
                    target.ssid,
                    pairing::ROBOT_URL
                ))
            }
        }
    })
    .await?;

    store_device(&app, &device)?;
    *app.state::<Session>().previous_ssid.lock().unwrap() = previous;
    Ok(device)
}

/// Manual flow for mobile and locked-down desktops: the user already joined the AP in
/// system settings, so we only verify the code the robot advertises.
#[tauri::command]
async fn verify_here(pin: String) -> Result<Device, String> {
    let pin = pairing::normalize_pin(&pin)?;
    blocking(move || {
        let found = pairing::verify(pairing::ROBOT_URL, &pin)?;
        Ok(Device {
            pin: found.code,
            ssid: found.ssid,
            url: found.url,
            paired_at: now_secs(),
        })
    })
    .await
}

/// Re-read the robot we already paired with, e.g. after it rebooted.
#[tauri::command]
async fn refresh(url: String) -> Result<pairing::Pairing, String> {
    blocking(move || pairing::probe(&url)).await
}

#[tauri::command]
async fn restore(app: AppHandle) -> Result<Option<String>, String> {
    let state = app.state::<Session>();
    let previous = state.previous_ssid.lock().unwrap().clone();
    let Some(ssid) = previous else {
        return Ok(None);
    };
    let target = ssid.clone();
    blocking(move || wifi::restore(&target)).await?;
    Ok(Some(ssid))
}

#[tauri::command]
fn forget_network(ssid: String) {
    wifi::forget(&ssid);
}

/// Open the OS Wi-Fi screen, so the manual (mobile / locked-down) flow does not make
/// the user hunt through settings for the robot's access point.
#[tauri::command]
fn open_wifi_settings() -> Result<(), String> {
    wifi::open_settings()
}

/// Whether this platform can provision over BLE at all.
#[tauri::command]
async fn ble_capabilities() -> ble::BleCapabilities {
    ble::capabilities().await
}

/// Discover nearby robots, optionally reading each one's pairing code.
///
/// Reading the code opens a connection, so it is opt-in: a plain scan is fast,
/// and the UI only pays for the extra round trips when the user asks for them.
#[tauri::command]
async fn scan_ble_robots(read_pins: bool) -> Result<Vec<ble::BleRobot>, String> {
    ble::scan(read_pins).await
}

#[tauri::command]
async fn read_ble_pin(id: String) -> Result<String, String> {
    ble::read_pin(&id).await
}

/// Hand Wi-Fi credentials to the robot over BLE and wait for association.
///
/// Association can take a while, so the command is `async` and the transport
/// awaits without holding the UI thread. The firmware stops BLE advertising once
/// it succeeds, which is what keeps the camera stream at full frame rate
/// afterwards.
#[tauri::command]
async fn provision_ble(
    id: String,
    ssid: String,
    password: String,
) -> Result<ble::ProvisionResult, String> {
    ble::provision(&id, &ssid, &password).await
}

/// Open (or focus) the robot dashboard in its own window.
///
/// The window is created with `WebviewUrl::External`, so the page is a normal remote
/// origin: it gets no Tauri permissions and cannot call back into the launcher.
#[tauri::command]
async fn open_dashboard(app: AppHandle, url: String) -> Result<(), String> {
    let parsed: tauri::Url = url.parse().map_err(|e| format!("地址无效：{e}"))?;

    if let Some(existing) = app.get_webview_window(DASHBOARD_LABEL) {
        existing
            .navigate(parsed)
            .map_err(|e| format!("切换页面失败：{e}"))?;
        existing.set_focus().map_err(|e| format!("聚焦窗口失败：{e}"))?;
        return Ok(());
    }

    let builder = WebviewWindowBuilder::new(&app, DASHBOARD_LABEL, WebviewUrl::External(parsed))
        .title("Pupper 驾驶舱")
        .inner_size(1180.0, 800.0)
        .min_inner_size(720.0, 560.0);
    // Centering is a desktop window concern; mobile sizes the window to the screen.
    #[cfg(desktop)]
    let builder = builder.center();
    builder
        .build()
        .map_err(|e| format!("打开驾驶舱窗口失败：{e}"))?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut builder = tauri::Builder::default().manage(Session::default());

    // On Android this plugin is what hands `blec` its `JNIEnv` and activity, and
    // its build script is what compiles the Kotlin BLE backend into the APK. On
    // desktop and iOS it initializes the transport before the window opens. A
    // failure here is not fatal: the rest of the app works, and the BLE panel
    // explains that provisioning is unavailable.
    match tauri_plugin_blec::try_init() {
        Ok(plugin) => builder = builder.plugin(plugin),
        Err(error) => ble::record_init_error(error.to_string()),
    }

    builder
        .invoke_handler(tauri::generate_handler![
            environment,
            scan_networks,
            pair,
            verify_here,
            refresh,
            restore,
            forget_network,
            open_wifi_settings,
            open_dashboard,
            ble_capabilities,
            scan_ble_robots,
            read_ble_pin,
            provision_ble
        ])
        .run(tauri::generate_context!())
        .expect("error while running Pupper Link");
}
