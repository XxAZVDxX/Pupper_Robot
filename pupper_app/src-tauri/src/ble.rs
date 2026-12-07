//! Provision a robot over Bluetooth Low Energy.
//!
//! The firmware exposes a GATT service that lets the app read the robot's
//! pairing code and hand over home Wi-Fi credentials without asking the user to
//! leave the app and switch networks by hand. That matters on Android and iOS,
//! where joining a specific access point programmatically is not permitted:
//! BLE needs no such permission, so the whole hand-off stays inside the app.
//!
//! Layout, all derived from the same 128-bit base so one prefix filter finds
//! every attribute:
//!
//! | Attribute | UUID suffix | Access |
//! |-----------|-------------|--------|
//! | service | `...2c640001a7d3` | - |
//! | pairing code | `...2c640002a7d3` | read |
//! | ssid | `...2c640003a7d3` | write |
//! | password | `...2c640004a7d3` | write |
//! | status | `...2c640005a7d3` | read |
//! | ip | `...2c640006a7d3` | read |
//! | command | `...2c640007a7d3` | write |
//!
//! The transport is [`blec`], which drives btleplug on desktop and iOS and a
//! Kotlin backend on Android, so this is one implementation for every target.
//! On Android that backend is a gradle module the `tauri-plugin-blec` build
//! script injects into the APK, and the SDK has to be handed its `JNIEnv` and
//! `Activity` before `blec` works at all — which is why the plugin is
//! registered even though the frontend never calls its JavaScript API.
//!
//! Everything here is `async`: `blec` runs futures on an internal tokio
//! runtime and panics when it is `block_on`-ed from inside a tokio worker, so
//! the commands in [`crate`] await these directly instead of wrapping them in
//! `spawn_blocking`.

use std::sync::Mutex;
use std::time::Duration;

use blec::models::{AdapterState, BleDevice, ScanFilter, WriteType};
use blec::{Connection, Handler, OnDisconnectHandler};
use serde::Serialize;
use tokio::sync::mpsc;
use uuid::Uuid;

/// What this platform lets us do over BLE.
#[derive(Debug, Clone, Serialize)]
pub struct BleCapabilities {
    /// BLE provisioning is available and the radio is usable.
    pub supported: bool,
    /// Set when the platform supports BLE but the adapter is off or absent.
    pub reason: Option<String>,
}

/// A robot found by [`scan`].
#[derive(Debug, Clone, Serialize)]
pub struct BleRobot {
    /// Platform specific peripheral id, used to address [`provision`]. On
    /// Apple platforms this is the peripheral UUID rather than a MAC address,
    /// which is why it is treated as an opaque handle.
    pub id: String,
    /// Advertised device name, e.g. `Pupper P4`.
    pub name: String,
    /// Signal strength when the platform reports it.
    pub rssi: Option<i16>,
    /// The code read over GATT. Present only when the caller asked for it,
    /// because reading requires a connection.
    pub pin: Option<String>,
}

/// Outcome of a provisioning attempt.
#[derive(Debug, Clone, Serialize)]
pub struct ProvisionResult {
    /// `connected`, `failed`, or whatever the firmware reports.
    pub status: String,
    /// Assigned address, empty unless association succeeded.
    pub ip: String,
}

/// Firmware-side limits. Kept here so the app rejects a bad value before
/// opening a connection instead of relying on the robot to refuse it.
pub const MAX_SSID_LEN: usize = 32;
pub const MAX_PASSWORD_LEN: usize = 64;

/// Full UUIDs as the firmware publishes them. Client-side UUIDs are in the
/// canonical big-endian textual order, which is the reverse of the byte order
/// the firmware stores internally.
const SERVICE: Uuid = Uuid::from_u128(0x6f9c_2e51_8a3d_4b77_9e15_2c64_0001_a7d3);
const PAIRING_CODE: Uuid = Uuid::from_u128(0x6f9c_2e51_8a3d_4b77_9e15_2c64_0002_a7d3);
const SSID: Uuid = Uuid::from_u128(0x6f9c_2e51_8a3d_4b77_9e15_2c64_0003_a7d3);
const PASSWORD: Uuid = Uuid::from_u128(0x6f9c_2e51_8a3d_4b77_9e15_2c64_0004_a7d3);
const STATUS: Uuid = Uuid::from_u128(0x6f9c_2e51_8a3d_4b77_9e15_2c64_0005_a7d3);
const IP: Uuid = Uuid::from_u128(0x6f9c_2e51_8a3d_4b77_9e15_2c64_0006_a7d3);
const COMMAND: Uuid = Uuid::from_u128(0x6f9c_2e51_8a3d_4b77_9e15_2c64_0007_a7d3);

/// How long discovery runs before giving up. The robot advertises
/// continuously, so a scan that finds nothing means the radio is off or the
/// robot is out of range; retrying for longer would not help.
///
/// `blec` takes this in milliseconds and polls the adapter every 200 ms.
const SCAN_TIMEOUT_MS: u64 = 8_000;

/// Association can take a few seconds after the credentials arrive. The
/// firmware gives up at 60 s, so this ceiling is what the user sees.
const ASSOCIATE_TIMEOUT: Duration = Duration::from_secs(60);

/// The robot does nothing per-request, so polling much faster than this only
/// burns CPU without learning about association any sooner.
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// How often, and how many times, to look for the handler while the Android
/// plugin is still starting `blec`. Ten seconds matches the plugin's own wait,
/// so this never outlives the initialization it is waiting for.
const INIT_POLL: Duration = Duration::from_millis(100);
const INIT_POLLS: u32 = 100;

/// How long to wait for the radio to report `On`. CoreBluetooth and the
/// Android adapter both start out `Unknown` until the permission prompt is
/// answered; telling a user who just tapped "allow" that there is no Bluetooth
/// would be wrong.
const ADAPTER_POLL: Duration = Duration::from_millis(200);
const ADAPTER_POLLS: u32 = 10;

/// Set when the plugin could not be registered in [`crate::run`]. Without it
/// the handler never appears and [`handler`] would wait out its whole budget
/// before saying so.
static INIT_ERROR: Mutex<Option<String>> = Mutex::new(None);

/// Records that the BLE plugin failed to load, so [`capabilities`] can explain
/// why instead of the radio looking like it is simply switched off.
pub fn record_init_error(error: String) {
    if let Ok(mut slot) = INIT_ERROR.lock() {
        *slot = Some(error);
    }
}

/// Short human readable form of a UUID, used in error messages.
pub fn short(uuid: &str) -> String {
    uuid.rsplit('-').next().unwrap_or(uuid).to_string()
}

/// The `blec` handler, waiting for the Android plugin to finish initializing.
///
/// Off Android the plugin initialized `blec` before the window existed, so this
/// is an immediate `Ok`. On Android the SDK is set up from `RunEvent::Ready`,
/// which can land after the first command has already arrived, so the wait is
/// real there.
async fn handler() -> Result<&'static Handler, String> {
    for _ in 0..=INIT_POLLS {
        if let Ok(handler) = blec::get_handler() {
            return Ok(handler);
        }
        if let Some(error) = INIT_ERROR.lock().ok().and_then(|slot| slot.clone()) {
            return Err(format!("蓝牙初始化失败：{error}"));
        }
        tokio::time::sleep(INIT_POLL).await;
    }
    Err("蓝牙模块还没准备好，请稍后重试。".into())
}

/// Whether provisioning over BLE is usable right now, and why not when it is
/// not.
pub async fn capabilities() -> BleCapabilities {
    match probe().await {
        Ok(()) => BleCapabilities {
            supported: true,
            reason: None,
        },
        Err(reason) => BleCapabilities {
            supported: false,
            reason: Some(reason),
        },
    }
}

async fn probe() -> Result<(), String> {
    // The handler has to come first on Android: every other `blec` call goes
    // through the JNI bridge that the plugin's initialization installs.
    let handler = handler().await?;

    let granted = blec::check_permissions(true)
        .await
        .map_err(|e| format!("检查蓝牙权限失败：{e}"))?;
    if !granted {
        return Err("缺少蓝牙权限，请在系统设置里允许后重试。".into());
    }

    // Only does something on Android, and only starts the request there: the
    // outcome shows up in the adapter state below.
    blec::enable_bluetooth()
        .await
        .map_err(|e| format!("请求打开蓝牙失败：{e}"))?;

    let mut state = handler.get_adapter_state().await;
    // Only `Unknown` is worth retrying: `Off` is a definitive answer.
    for _ in 0..ADAPTER_POLLS {
        if !matches!(state, AdapterState::Unknown) {
            break;
        }
        tokio::time::sleep(ADAPTER_POLL).await;
        state = handler.get_adapter_state().await;
    }

    match state {
        AdapterState::On => Ok(()),
        AdapterState::Off => Err("蓝牙已关闭，请打开蓝牙后重新扫描。".into()),
        AdapterState::Unknown => Err("没有找到可用的蓝牙适配器，请确认设备支持蓝牙。".into()),
    }
}

/// Scan for robots. `read_pins` additionally connects to each one to fetch its
/// code, which is slower but lets the UI show the code without the user typing
/// anything.
pub async fn scan(read_pins: bool) -> Result<Vec<BleRobot>, String> {
    let handler = handler().await?;

    // `discover` returns as soon as its polling task is spawned, so devices
    // arrive over the channel. The receiver has to outlive the scan: the task
    // sends with `expect`, so dropping it early would panic that task.
    let (tx, mut rx) = mpsc::channel::<Vec<BleDevice>>(8);
    handler
        .discover(Some(tx), SCAN_TIMEOUT_MS, ScanFilter::None, false)
        .await
        .map_err(|e| format!("启动蓝牙扫描失败：{e}"))?;

    let mut found: Vec<BleRobot> = Vec::new();
    while let Some(batch) = rx.recv().await {
        for device in batch {
            if !is_robot(&device) || found.iter().any(|r| r.id == device.address) {
                continue;
            }
            found.push(BleRobot {
                id: device.address,
                name: device.name,
                rssi: device.rssi,
                pin: None,
            });
        }
    }

    // The polling task stops the adapter scan itself, but only once its last
    // round is over; this releases the radio deterministically before the
    // connects below, which would otherwise pause a still-running scan.
    let _ = handler.stop_scan().await;

    if read_pins {
        for robot in &mut found {
            robot.pin = read_pin_from(handler, &robot.id).await.ok();
        }
    }

    found.sort_by(|a, b| b.rssi.unwrap_or(i16::MIN).cmp(&a.rssi.unwrap_or(i16::MIN)));
    Ok(found)
}

/// Filter on the service UUID when the platform saw it, and fall back to the
/// name prefix otherwise: macOS caches advertisements, so a robot that was in
/// range a moment ago can still appear without its scan response and therefore
/// without the service UUID.
fn is_robot(device: &BleDevice) -> bool {
    device.services.contains(&SERVICE) || device.name.starts_with("Pupper")
}

async fn connect(handler: &'static Handler, id: &str) -> Result<Connection, String> {
    // `connect` runs service discovery itself, so the characteristics are
    // addressable as soon as it returns.
    handler
        .connect(id, OnDisconnectHandler::None, false)
        .await
        .map_err(|e| match e {
            blec::Error::UnknownPeripheral(_) => {
                "机器人已不在蓝牙范围内，请重新扫描。".to_string()
            }
            other => format!("连接机器人失败：{other}"),
        })
}

async fn read(connection: &Connection, uuid: Uuid) -> Result<String, String> {
    let bytes = connection
        .recv_data(uuid, Some(SERVICE))
        .await
        .map_err(|e| match e {
            blec::Error::CharacNotAvailable(_) => format!(
                "机器人没有暴露 {} 特征值，可能固件版本过旧。",
                short(&uuid.to_string())
            ),
            other => format!("读取特征值失败：{other}"),
        })?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_string())
}

async fn write(connection: &Connection, uuid: Uuid, value: &str) -> Result<(), String> {
    connection
        .send_data(uuid, Some(SERVICE), value.as_bytes(), WriteType::WithResponse)
        .await
        .map_err(|e| match e {
            blec::Error::CharacNotAvailable(_) => {
                format!("机器人没有暴露 {} 特征值。", short(&uuid.to_string()))
            }
            other => format!("写入特征值失败：{other}"),
        })
}

async fn read_pin_from(handler: &'static Handler, id: &str) -> Result<String, String> {
    let connection = connect(handler, id).await?;
    let code = read(&connection, PAIRING_CODE).await;
    // Dropping a `Connection` does not disconnect, and a robot left linked
    // stops advertising, so every path closes the link explicitly.
    let _ = connection.disconnect().await;
    let code = code?;

    if code.len() == 6 && code.chars().all(|c| c.is_ascii_digit()) {
        Ok(code)
    } else {
        // The firmware derives the code from the AP MAC, which does not exist
        // until Wi-Fi starts. A robot that just booted answers with the
        // placeholder for a moment.
        Err("机器人的配对码还没准备好，请稍后重试。".into())
    }
}

pub async fn read_pin(id: &str) -> Result<String, String> {
    let handler = handler().await?;
    read_pin_from(handler, id).await
}

pub async fn provision(id: &str, ssid: &str, password: &str) -> Result<ProvisionResult, String> {
    if ssid.is_empty() || ssid.len() > MAX_SSID_LEN {
        return Err(format!("Wi-Fi 名称长度需在 1-{MAX_SSID_LEN} 字节之间。"));
    }
    if password.len() > MAX_PASSWORD_LEN {
        return Err(format!("Wi-Fi 密码不能超过 {MAX_PASSWORD_LEN} 字节。"));
    }

    let handler = handler().await?;
    let connection = connect(handler, id).await?;
    let outcome = associate(&connection, ssid, password).await;
    let _ = connection.disconnect().await;
    outcome
}

/// Writes the staged credentials, then waits for the firmware to report the
/// association result.
async fn associate(
    connection: &Connection,
    ssid: &str,
    password: &str,
) -> Result<ProvisionResult, String> {
    // Order matters: the firmware stages the credentials and only acts on the
    // command, so the command has to arrive last.
    write(connection, SSID, ssid).await?;
    write(connection, PASSWORD, password).await?;
    write(connection, COMMAND, "connect").await?;

    let deadline = tokio::time::Instant::now() + ASSOCIATE_TIMEOUT;
    loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        let status = read(connection, STATUS).await?;
        if status == "connected" {
            // The address is only populated after association, so it has to be
            // read here rather than before the loop.
            let ip = read(connection, IP).await.unwrap_or_default();
            return Ok(ProvisionResult { status, ip });
        }
        if status == "failed" {
            return Err("机器人无法连接该 Wi-Fi，请检查密码和 2.4G 频段。".into());
        }
        if tokio::time::Instant::now() >= deadline {
            // Clears the staging buffers so the next attempt starts from a
            // clean slate instead of reusing a half-typed password.
            let _ = write(connection, COMMAND, "abort").await;
            return Err("等待机器人联网超时，请确认路由器开着 2.4G 频段。".into());
        }
    }
}
