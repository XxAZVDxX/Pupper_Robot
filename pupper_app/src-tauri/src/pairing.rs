//! Pairing model shared by the firmware and the app.
//!
//! The robot serves its access point as `Pupper P4#123456` when
//! `ap_pairing_code` is enabled in `WifiManagerConfig`, and exposes the same value as
//! JSON from `GET /pupper/pairing`:
//!
//! ```json
//! { "code": "123456", "ssid": "Pupper P4#123456", "url": "http://192.168.4.1" }
//! ```
//!
//! The code is a *discovery* token, not a secret: it is broadcast in the SSID and
//! readable by anyone on the access point. Joining still requires the AP password.
//! Its only job is to make sure the app opens the robot the user is holding.

use std::time::{Duration, Instant};

/// Access point password set by `main/boards/common/wifi_board.cc`.
pub const AP_PASSWORD: &str = "PupperP4";

/// Fixed address the firmware assigns to itself in `StartAccessPoint()`.
pub const ROBOT_URL: &str = "http://192.168.4.1";

/// Path of the JSON endpoint added next to `/device-name` in the config AP.
pub const PAIRING_PATH: &str = "/pupper/pairing";

/// Digits the firmware prints after the `#` in the SSID.
pub const PIN_LEN: usize = 6;

/// Body returned by `GET /pupper/pairing`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Pairing {
    pub code: String,
    pub ssid: String,
    pub url: String,
}

/// Pull the pairing code out of a scanned SSID (`"Pupper P4#123456"` -> `"123456"`).
///
/// Returns `None` for networks that are not advertising a code, so ordinary
/// neighbourhood Wi-Fi is ignored while scanning.
pub fn code_from_ssid(ssid: &str) -> Option<String> {
    let (_, tail) = ssid.rsplit_once('#')?;
    let digits: String = tail.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() == PIN_LEN && digits.chars().all(|c| c.is_ascii_digit()) {
        Some(digits)
    } else {
        None
    }
}

/// Normalise what the user typed. Accepts stray spaces and copies with a leading `#`.
pub fn normalize_pin(raw: &str) -> Result<String, String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '#')
        .collect();
    if cleaned.is_empty() {
        return Err("请输入六位配对码".into());
    }
    if cleaned.len() != PIN_LEN || !cleaned.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!("配对码必须是 {PIN_LEN} 位数字"));
    }
    Ok(cleaned)
}

/// True when `ssid` advertises `pin`. Used to rank scan results.
pub fn ssid_matches_pin(ssid: &str, pin: &str) -> bool {
    code_from_ssid(ssid).as_deref() == Some(pin)
}

/// `GET {base}{PAIRING_PATH}` with a short timeout — this runs against a local AP, so/// anything slower than a couple of seconds means "not there yet".
fn fetch_pairing(base: &str) -> Result<Pairing, String> {
    let url = format!("{}{}", base.trim_end_matches('/'), PAIRING_PATH);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(2))
        .timeout_read(Duration::from_secs(3))
        .timeout_write(Duration::from_secs(3))
        .build();
    match agent.get(&url).call() {
        Ok(resp) => resp
            .into_json::<Pairing>()
            .map_err(|e| format!("机器人返回的数据无法解析：{e}")),
        Err(ureq::Error::Status(404, _)) => {
            Err("这台机器人没有开启配对码（固件未设置 ap_pairing_code）".into())
        }
        Err(ureq::Error::Status(code, _)) => Err(format!("机器人返回 HTTP {code}")),
        Err(e) => Err(format!("连不上机器人：{e}")),
    }
}

/// Read the code the robot is currently advertising.
pub fn probe(base: &str) -> Result<Pairing, String> {
    fetch_pairing(base)
}

/// Read the advertised code and check it against what the user typed.
pub fn verify(base: &str, pin: &str) -> Result<Pairing, String> {
    let pin = normalize_pin(pin)?;
    let pairing = fetch_pairing(base)?;
    if pairing.code != pin {
        return Err(format!(
            "配对码不匹配：机身是 {}，你输入的是 {}。请确认连上的是这台机器人。",
            pairing.code, pin
        ));
    }
    Ok(pairing)
}

/// Poll [`probe`] until the robot answers or `timeout` elapses.
///
/// Right after joining the access point the DHCP handshake and the first ARP round
/// trip still have to happen, so a single attempt is not enough.
pub fn wait_for_robot(base: &str, timeout: Duration) -> Result<Pairing, String> {
    let deadline = Instant::now() + timeout;
    loop {
        match fetch_pairing(base) {
            Ok(pairing) => return Ok(pairing),
            Err(err) => {
                if Instant::now() >= deadline {
                    return Err(err);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_code_from_the_ssid_suffix() {
        assert_eq!(code_from_ssid("Pupper P4#486213").as_deref(), Some("486213"));
        assert_eq!(code_from_ssid("PupperP4#000001").as_deref(), Some("000001"));
    }

    #[test]
    fn ignores_networks_without_a_code() {
        assert_eq!(code_from_ssid("Pupper P4"), None);
        assert_eq!(code_from_ssid("My#Home"), None);
        assert_eq!(code_from_ssid("Cafe#12345"), None);
        assert_eq!(code_from_ssid("Cafe#1234567"), None);
        assert_eq!(code_from_ssid("Cafe#12a456"), None);
        assert_eq!(code_from_ssid(""), None);
    }

    #[test]
    fn normalizes_what_the_user_types() {
        assert_eq!(normalize_pin(" 486213 ").unwrap(), "486213");
        assert_eq!(normalize_pin("#486213").unwrap(), "486213");
        assert_eq!(normalize_pin("48 62 13").unwrap(), "486213");
        assert!(normalize_pin("").is_err());
        assert!(normalize_pin("12345").is_err());
        assert!(normalize_pin("1234567").is_err());
        assert!(normalize_pin("12345a").is_err());
    }

    #[test]
    fn matches_only_the_advertised_code() {
        assert!(ssid_matches_pin("Pupper P4#486213", "486213"));
        assert!(!ssid_matches_pin("Pupper P4#486214", "486213"));
        assert!(!ssid_matches_pin("Pupper P4", "486213"));
    }
}
