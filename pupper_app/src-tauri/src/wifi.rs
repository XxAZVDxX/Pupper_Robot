//! Wi-Fi control that works without extra native dependencies.
//!
//! Each platform is driven through the CLI its OS already ships:
//!
//! | Platform | scan | join | current |
//! |----------|------|------|---------|
//! | macOS | `airport -s` | `networksetup -setairportnetwork` | `networksetup -getairportnetwork` |
//! | Windows | `netsh wlan show networks` | `netsh wlan add profile` + `netsh wlan connect` | `netsh wlan show interfaces` |
//! | Linux | `nmcli device wifi list` | `nmcli device wifi connect` | `nmcli -t -f ACTIVE,SSID` |
//!
//! Mobile targets have no supported path: iOS and Android both forbid an app from
//! joining a network on its own, so [`Capabilities::auto_wifi`] is false there and the
//! UI walks the user through joining it in system settings. [`open_settings`] is the
//! one thing we *can* do for them: deep-link straight to the Wi-Fi screen instead of
//! making the user hunt for it.

/// What the current platform lets us do without user intervention.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Capabilities {
    /// The app can scan for the robot and join its access point by itself.
    pub auto_wifi: bool,
    pub os: String,
    /// Short, user facing explanation shown under the PIN field.
    pub note: String,
}

fn os_name() -> String {
    if cfg!(target_os = "macos") {
        "macOS".into()
    } else if cfg!(target_os = "windows") {
        "Windows".into()
    } else if cfg!(target_os = "linux") {
        "Linux".into()
    } else if cfg!(target_os = "ios") {
        "iOS".into()
    } else if cfg!(target_os = "android") {
        "Android".into()
    } else {
        std::env::consts::OS.into()
    }
}

pub fn capabilities() -> Capabilities {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        Capabilities {
            auto_wifi: true,
            os: os_name(),
            note: "会自动切换到机器人的 Wi-Fi，配对完成后可一键恢复原网络。".into(),
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Capabilities {
            auto_wifi: false,
            os: os_name(),
            note: "移动系统不允许应用自行切换 Wi-Fi，请先在系统设置里连接机器人热点。".into(),
        }
    }
}

/// A Wi-Fi network discovered by [`scan`].
#[derive(Debug, Clone, serde::Serialize)]
pub struct Network {
    pub ssid: String,
    pub rssi: Option<i32>,
    pub secured: bool,
}

impl Network {
    /// The pairing code a SSID advertises, i.e. the digits after the last `#`.
    pub fn pairing_code(&self) -> Option<String> {
        crate::pairing::code_from_ssid(&self.ssid)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::Network;
    use std::process::Command;

    const AIRPORT: &str = "/System/Library/PrivateFrameworks/Apple80211.framework/Versions/Current/Resources/airport";

    fn run(program: &str, args: &[&str]) -> Option<String> {
        let out = Command::new(program).args(args).output().ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Wi-Fi interfaces can be called `en0`, `en1`, …; ask networksetup which one is Wi-Fi.
    pub fn wifi_interface() -> Option<String> {
        let listing = run("/usr/sbin/networksetup", &["-listallhardwareports"])?;
        let mut in_wifi_block = false;
        for line in listing.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("Hardware Port:") {
                let name = rest.trim();
                in_wifi_block = name.contains("Wi-Fi") || name.contains("AirPort");
            } else if in_wifi_block {
                if let Some(rest) = line.strip_prefix("Device:") {
                    return Some(rest.trim().to_string());
                }
            }
        }
        // No AP found in the hardware listing: fall back to the usual first interface.
        Some("en0".to_string())
    }

    pub fn scan() -> Vec<Network> {
        let Some(raw) = run(AIRPORT, &["-s"]) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for line in raw.lines().skip(1) {
            // Columns are space padded; the SSID may itself contain spaces, so split
            // from the right: SSID | BSSID | RSSI | CHANNEL | HT | CC | SECURITY.
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 3 || !fields[1].contains(':') {
                continue;
            }
            let bssid_at = line.find(fields[1]).unwrap_or(0);
            let ssid = line[..bssid_at].trim();
            if ssid.is_empty() {
                continue;
            }
            found.push(Network {
                ssid: ssid.to_string(),
                rssi: fields.get(2).and_then(|v| v.parse().ok()),
                secured: fields.len() > 6,
            });
        }
        found
    }

    pub fn current() -> Option<String> {
        let iface = wifi_interface()?;
        let out = run("/usr/sbin/networksetup", &["-getairportnetwork", &iface])?;
        let out = out.trim();
        // "Current Wi-Fi Network: Pupper P4#123456" on success,
        // "You are not associated with an AirPort network." otherwise.
        out.split_once(": ")
            .map(|(_, ssid)| ssid.trim().to_string())
            .filter(|ssid| !ssid.is_empty() && !ssid.contains("not associated"))
    }

    pub fn join(ssid: &str, password: &str) -> Result<(), String> {
        let iface = wifi_interface().ok_or("找不到 Wi-Fi 网卡")?;
        let out = Command::new("/usr/sbin/networksetup")
            .args(["-setairportnetwork", &iface, ssid, password])
            .output()
            .map_err(|e| format!("调用 networksetup 失败：{e}"))?;
        // networksetup exits 0 even when it cannot join, so inspect stdout.
        let text = String::from_utf8_lossy(&out.stdout);
        let text = text.trim();
        if !out.status.success() || text.to_lowercase().contains("error") || text.contains("Could not") {
            return Err(if text.is_empty() {
                format!("连接 {ssid} 失败")
            } else {
                text.to_string()
            });
        }
        Ok(())
    }

    /// Re-join a previously known network. The keychain supplies the password, so this
    /// only works for networks the machine has seen before — best effort by design.
    pub fn restore(ssid: &str) -> Result<(), String> {
        let iface = wifi_interface().ok_or("找不到 Wi-Fi 网卡")?;
        Command::new("/usr/sbin/networksetup")
            .args(["-setairportnetwork", &iface, ssid])
            .output()
            .map_err(|e| format!("恢复 Wi-Fi 失败：{e}"))?;
        Ok(())
    }

    pub fn open_settings() -> Result<(), String> {
        // Ventura and later route this URL to the Wi-Fi pane; older releases only have
        // the whole Network pane, so try both before giving up.
        for target in [
            "x-apple.systempreferences:com.apple.wifi-settings-extension",
            "/System/Library/PreferencePanes/Network.prefPane",
        ] {
            if let Ok(out) = Command::new("/usr/bin/open").arg(target).output() {
                if out.status.success() {
                    return Ok(());
                }
            }
        }
        Err("打不开系统 Wi-Fi 设置，请手动打开「系统设置 → Wi-Fi」".into())
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::Network;
    use std::process::Command;

    fn run(program: &str, args: &[&str]) -> Option<String> {
        let out = Command::new(program).args(args).output().ok()?;
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        // netsh writes UTF-16 or the OEM code page depending on the build; the ASCII
        // range is enough for SSIDs and field names we parse here.
        text = text.chars().filter(|c| *c != '\0').collect();
        Some(text)
    }

    pub fn scan() -> Vec<Network> {
        let Some(raw) = run("netsh", &["wlan", "show", "networks"]) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for line in raw.lines() {
            let Some((_, rest)) = line.split_once(" : ") else { continue };
            let head = line.split(':').next().unwrap_or("");
            if head.trim().starts_with("SSID ") {
                let ssid = rest.trim();
                if !ssid.is_empty() {
                    found.push(Network {
                        ssid: ssid.to_string(),
                        rssi: None,
                        secured: true,
                    });
                }
            }
        }
        found
    }

    pub fn current() -> Option<String> {
        let raw = run("netsh", &["wlan", "show", "interfaces"])?;
        for line in raw.lines() {
            let Some((key, value)) = line.split_once(':') else { continue };
            if key.trim() == "SSID" {
                let ssid = value.trim();
                if !ssid.is_empty() {
                    return Some(ssid.to_string());
                }
            }
        }
        None
    }

    /// `netsh wlan connect` needs a saved profile, so write a WPA2-PSK profile for the
    /// robot (that is what `esp_wifi` sets up in `wifi_configuration_ap.cc`) first.
    fn add_profile(ssid: &str, password: &str) -> Result<(), String> {
        let dir = std::env::temp_dir().join("pupper-link");
        std::fs::create_dir_all(&dir).map_err(|e| format!("创建临时目录失败：{e}"))?;
        let path = dir.join("pupper-ap.xml");
        let xml = format!(
            r#"<?xml version="1.0"?>
<WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1">
  <name>{ssid}</name>
  <SSIDConfig><SSID><name>{ssid}</name></SSID></SSIDConfig>
  <connectionType>ESS</connectionType>
  <connectionMode>manual</connectionMode>
  <MSM>
    <security>
      <authEncryption>
        <authentication>WPA2PSK</authentication>
        <encryption>AES</encryption>
        <useOneX>false</useOneX>
      </authEncryption>
      <sharedKey>
        <keyType>passPhrase</keyType>
        <protected>false</protected>
        <keyMaterial>{password}</keyMaterial>
      </sharedKey>
    </security>
  </MSM>
</WLANProfile>
"#
        );
        std::fs::write(&path, xml).map_err(|e| format!("写入 profile 失败：{e}"))?;
        let file = format!("filename={}", path.to_string_lossy());
        let out = Command::new("netsh")
            .args(["wlan", "add", "profile", &file, "user=current"])
            .output()
            .map_err(|e| format!("调用 netsh 失败：{e}"))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let _ = std::fs::remove_file(&path);
        if !out.status.success() {
            return Err(format!("netsh 添加 profile 失败：{}", text.trim()));
        }
        Ok(())
    }

    pub fn join(ssid: &str, password: &str) -> Result<(), String> {
        add_profile(ssid, password)?;
        let name = format!("name={ssid}");
        let target = format!("ssid={ssid}");
        let out = Command::new("netsh")
            .args(["wlan", "connect", &name, &target])
            .output()
            .map_err(|e| format!("调用 netsh 失败：{e}"))?;
        if !out.status.success() {
            return Err(format!(
                "连接 {ssid} 失败：{}",
                String::from_utf8_lossy(&out.stdout).trim()
            ));
        }
        Ok(())
    }

    pub fn restore(ssid: &str) -> Result<(), String> {
        let name = format!("name={ssid}");
        let target = format!("ssid={ssid}");
        Command::new("netsh")
            .args(["wlan", "connect", &name, &target])
            .output()
            .map_err(|e| format!("恢复 Wi-Fi 失败：{e}"))?;
        Ok(())
    }

    pub fn open_settings() -> Result<(), String> {
        // `start` is a cmd builtin, so the empty argument is the window title it
        // would otherwise treat as the URI.
        let out = Command::new("cmd")
            .args(["/C", "start", "", "ms-settings:network-wifi"])
            .output()
            .map_err(|e| format!("打开 Wi-Fi 设置失败：{e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err("打不开 Wi-Fi 设置，请手动打开「设置 → 网络和 Internet → Wi-Fi」".into())
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Network;
    use std::process::Command;

    fn run(args: &[&str]) -> Option<String> {
        let out = Command::new("nmcli").args(args).output().ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn scan() -> Vec<Network> {
        let Some(raw) = run(&["-t", "-f", "SSID,SIGNAL,SECURITY", "device", "wifi", "list"]) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for line in raw.lines() {
            // `-t` escapes the field separator inside values as `\:`.
            let mut parts = line.splitn(3, ':');
            let ssid = parts.next().unwrap_or("").replace("\\:", ":");
            let signal = parts.next().and_then(|v| v.parse::<i32>().ok());
            let security = parts.next().unwrap_or("");
            if ssid.is_empty() || found.iter().any(|n: &Network| n.ssid == ssid) {
                continue;
            }
            found.push(Network {
                ssid,
                rssi: signal.map(|s| s - 100),
                secured: !security.trim().is_empty() && security.trim() != "--",
            });
        }
        found
    }

    pub fn current() -> Option<String> {
        let raw = run(&["-t", "-f", "ACTIVE,SSID", "device", "wifi"])?;
        for line in raw.lines() {
            let Some((active, ssid)) = line.split_once(':') else { continue };
            if active == "yes" && !ssid.is_empty() {
                return Some(ssid.replace("\\:", ":"));
            }
        }
        None
    }

    pub fn join(ssid: &str, password: &str) -> Result<(), String> {
        let out = Command::new("nmcli")
            .args(["device", "wifi", "connect", ssid, "password", password])
            .output()
            .map_err(|e| format!("调用 nmcli 失败：{e}"))?;
        if !out.status.success() {
            return Err(format!(
                "连接 {ssid} 失败：{}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(())
    }

    pub fn restore(ssid: &str) -> Result<(), String> {
        let out = Command::new("nmcli")
            .args(["connection", "up", "id", ssid])
            .output()
            .map_err(|e| format!("恢复 Wi-Fi 失败：{e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(())
    }

    pub fn open_settings() -> Result<(), String> {
        // There is no cross-desktop URI for "the Wi-Fi pane", so try the two programs
        // that exist on GNOME/NetworkManager boxes. Spawn and return: both are GUI apps
        // that stay open, so waiting on them would freeze the caller.
        for (program, args) in [
            ("nm-connection-editor", &["--view", "wifi"][..]),
            ("gnome-control-center", &["wifi"][..]),
        ] {
            if Command::new(program).args(args).spawn().is_ok() {
                return Ok(());
            }
        }
        Err("打不开网络设置，请在系统托盘里打开「Wi-Fi」并连接机器人热点".into())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod imp {
    use super::Network;

    pub fn scan() -> Vec<Network> {
        Vec::new()
    }

    pub fn current() -> Option<String> {
        None
    }

    pub fn join(_ssid: &str, _password: &str) -> Result<(), String> {
        Err("当前平台不支持自动切换 Wi-Fi".into())
    }

    pub fn restore(_ssid: &str) -> Result<(), String> {
        Err("当前平台不支持自动切换 Wi-Fi".into())
    }

    pub fn open_settings() -> Result<(), String> {
        Err("系统不允许应用直接打开 Wi-Fi 设置，请下拉控制中心或进入「设置 → WLAN」".into())
    }
}

/// Every SSID currently in range. Empty on platforms without a scanning path.
pub fn scan() -> Vec<Network> {
    imp::scan()
}

/// The SSID we are on right now, if any.
pub fn current() -> Option<String> {
    imp::current()
}

/// Join the robot access point. `password` is the firmware's AP password.
pub fn join(ssid: &str, password: &str) -> Result<(), String> {
    imp::join(ssid, password)
}

/// Best effort return to the network we were on before pairing.
pub fn restore(ssid: &str) -> Result<(), String> {
    imp::restore(ssid)
}

/// Open the OS Wi-Fi picker. Used by the manual flow, where the OS — not this app —
/// has to perform the join.
pub fn open_settings() -> Result<(), String> {
    imp::open_settings()
}

/// Drop cached supplicant state for a network we created, so a wrong password is not
/// remembered. No-op on platforms where `nmcli`-style profiles do not exist.
pub fn forget(ssid: &str) {
    #[cfg(target_os = "windows")]
    {
        let name = format!("name={ssid}");
        let _ = std::process::Command::new("netsh")
            .args(["wlan", "delete", "profile", &name])
            .output();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("nmcli")
            .args(["connection", "delete", "id", ssid])
            .output();
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = ssid;
    }
}

/// True when the program we rely on for the current platform is installed.
pub fn toolchain_available() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::path::Path::new("/usr/sbin/networksetup").exists()
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("netsh").arg("/?").output().is_ok()
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("nmcli").arg("--version").output().is_ok()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_code_comes_from_the_ssid_suffix() {
        let net = Network {
            ssid: "Pupper P4#486213".into(),
            rssi: None,
            secured: true,
        };
        assert_eq!(net.pairing_code().as_deref(), Some("486213"));
    }

    #[test]
    fn ssid_without_suffix_has_no_pairing_code() {
        let net = Network {
            ssid: "Pupper P4".into(),
            rssi: None,
            secured: true,
        };
        assert_eq!(net.pairing_code(), None);
    }
}
