# Pupper Link

Companion app for the Mini Pupper quadruped robot (ESP32-P4 firmware).

Type the six-digit **pairing code** shown by the robot and the app joins its Wi-Fi
access point, verifies the code, and opens the robot dashboard in a built-in window.
No URL to remember, no `192.168.4.1` to type.

| Platform | Link path | Artefacts |
| --- | --- | --- |
| macOS 10.15+ | ✅ joins Wi-Fi with `networksetup` | `.app` + `.dmg` |
| Windows 10+ | ✅ joins Wi-Fi with `netsh wlan` | `.exe` (NSIS installer) |
| Linux | ✅ joins Wi-Fi with `nmcli` (needs NetworkManager) | `.AppImage` + `.deb` |
| Android 8+ | ✅ provisions the robot over BLE | `.apk` |
| iOS 15+ | ✅ provisions the robot over BLE | `.ipa` (needs a signing team) |

Phones cannot join a network on the app's behalf, so there the app goes the other
way round: it reads the pairing code over Bluetooth, writes the household Wi-Fi
credentials to the robot, and the robot joins by itself.

## Quick start

macOS: double-click `pupper_app/export.command`. Linux: `pupper_app/export.sh`.
Windows: `pupper_app/export.bat`. The menu builds this machine's bundle, and it builds
the dependencies on first run.

The mobile shells are generated, so run this once per clone before building for a
phone:

```bash
cd pupper_app
npx tauri android init    # then: npx tauri android build --apk
npx tauri ios init        # needs a signing team and a real device
```

Full documentation: [pupper_app/README.md](./pupper_app/README.md) ·
中文版 [pupper_app/README.zh.md](./pupper_app/README.zh.md).

## Layout

```
pupper_app/            Tauri 2 app (front end + Rust back end)
├── src/               front-end logic and styles
├── index.html         UI markup
├── src-tauri/         Rust: pairing protocol, per-platform Wi-Fi CLI wrappers,
│                      BLE provisioning client (blec)
├── src-tauri/gen/     Android / iOS shells from tauri android|ios init
├── export.sh          Linux / macOS export menu
├── export.command     macOS double-click wrapper
└── export.bat         Windows export menu
```
