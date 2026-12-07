# Pupper Link

Cross-platform companion app for the Mini Pupper. Type the six-digit **pairing
code** printed on the robot, and the app joins the robot's Wi-Fi access point,
verifies the code, and opens the robot dashboard in a built-in window — no URL to
remember, no `192.168.4.1` to type.

On phones, where the OS forbids an app from joining a network, the app provisions
the robot **over Bluetooth** instead: it reads the pairing code over BLE, writes
the household Wi-Fi credentials, and the robot joins by itself.

| Platform | Link path | Artefacts |
| --- | --- | --- |
| macOS 10.15+ | ✅ joins Wi-Fi with `networksetup` | `.app` + `.dmg` |
| Windows 10+ | ✅ joins Wi-Fi with `netsh wlan` | `.exe` (NSIS installer) |
| Linux | ✅ joins Wi-Fi with `nmcli` (needs NetworkManager) | `.AppImage` + `.deb` |
| Android 8+ | ✅ provisions the robot over BLE | `.apk` |
| iOS 15+ | ✅ provisions the robot over BLE | `.ipa` (needs a signing team) |

中文版：[README.zh.md](./README.zh.md)

---

## Where the pairing code comes from

The robot's AP SSID ends with a six-digit code derived from the last three bytes of
the Wi-Fi MAC with FNV-1a. It is **not stored in NVS**, so a factory reset does not
change it:

| Where | Example |
| --- | --- |
| Name in the Wi-Fi list | `Pupper P4#486213` |
| `GET /pupper/pairing` | `{"code":"486213","ssid":"Pupper P4#486213","url":"http://192.168.4.1"}` |
| Serial log | `I (1234) wifi_configuration_ap: Pairing code: 486213` |

> The pairing code is a **discovery code, not a secret**. The SSID is broadcast in
> clear text by 802.11 and `/pupper/pairing` is readable by anyone on the hotspot; all
> it does is let the app recognise *this* robot. The real barrier is the AP password
> `PupperP4`.

On the firmware side it is enabled by `WifiManagerConfig::ap_pairing_code`, which the
P4 board sets in `main/boards/common/wifi_board.cc` (that file lives in the firmware
repository, which is why it is spelled out rather than linked here). It is mutually
exclusive with `append_mac_to_ssid` — two suffixes do not fit in a 32-byte SSID.

---

## Pairing flow

```
enter PIN → scan Wi-Fi, keep networks whose SSID ends in "#PIN"
          → sort by signal strength, take the strongest
          → join it with networksetup / netsh / nmcli (password PupperP4)
          → poll GET /pupper/pairing for at most 20 s
          → compare the returned code with the PIN that was typed
          → save the result, open http://192.168.4.1 in a dedicated window
```

Failures are handled separately: nothing found → ask the user to confirm the robot is
powered on; cannot join → point at the system Wi-Fi permission; `code` mismatch → treat
it as two robots in range or a duplicate SSID, delete the profile just created and
report an error.

The result is written to `app_config_dir/paired-device.json`, so the next launch
`refresh`es automatically and goes straight to the dashboard. The network the user was
on before pairing is remembered in the session, and "restore previous network" at the
bottom of the window switches back to it.

### Why the dashboard is a separate window

The robot page is loaded through `WebviewUrl::External` in its **own** window (label
`robot`), not as an iframe in the same window. A remote origin gets no Tauri IPC —
`capabilities/default.json` only grants permissions to the `main` window. Do not turn
it into an iframe: the robot page would then be able to call host commands directly.

---

## Mobile (Android / iOS)

Neither Android 10+ nor iOS lets an app join a specific Wi-Fi network by itself
(`NEHotspotConfiguration` needs a special entitlement on iOS, and Android's
`WifiNetworkSuggestion` requires user confirmation). `capabilities().auto_wifi` is
therefore `false` on mobile — but the app does not fall back to a manual flow, it
**provisions the robot over Bluetooth instead**: the phone stays on the home
network, writes the credentials to the robot, and the robot joins by itself. No
switching, no settings detour.

### Provisioning over BLE

```
scan (service UUID …0001a7d3, or a name starting with "Pupper")
  → connect, read the pairing code characteristic
  → compare with the PIN the user typed; drop the connection if it differs
  → write SSID, write password, write "connect"
  → poll the status characteristic until connected / failed (60 s ceiling)
  → read the IP characteristic, open http://<ip> in the dashboard window
```

The GATT table is documented in the firmware README under *BLE provisioning*. The
implementation is [`src-tauri/src/ble.rs`](./src-tauri/src/ble.rs), built on
[`blec`](https://crates.io/crates/blec) 0.20 through
[`tauri-plugin-blec`](https://crates.io/crates/tauri-plugin-blec) 0.20, which is
what makes one implementation cover desktop, Android and iOS:

| Platform | BLE backend |
| --- | --- |
| macOS / iOS | CoreBluetooth |
| Android | `droidplug` (JNI, ships as a Gradle module) |
| Windows | WinRT |
| Linux | BlueZ over D-Bus (needs `bluez` and a running `bluetoothd`) |

Two consequences worth knowing:

- **The plugin must stay registered** even though the front end never calls its
  JavaScript API. On Android it is the plugin that hands `blec` the `JNIEnv` and
  the `Activity`; without it `Handler::new()` fails with
  `Android("ndk-context was not initialized")`. Registration is also what makes
  Tauri compile the plugin's Gradle module into the APK — no manual Gradle edits.
- **Every BLE command is `async`.** `blec` calls `block_on` internally, which
  panics on a Tokio worker thread, so the commands `await` directly instead of
  going through `spawn_blocking` like the Wi-Fi CLI calls do.

### Permissions

| Platform | What is required |
| --- | --- |
| Android | `minSdkVersion` 26, plus `BLUETOOTH_SCAN` / `BLUETOOTH_CONNECT` (and `ACCESS_FINE_LOCATION` on ≤ Android 11). All of these come from the plugin's manifest and are merged automatically; blec prompts for them on the first scan. |
| iOS | `NSBluetoothAlwaysUsageDescription` in [`src-tauri/Info.plist`](./src-tauri/Info.plist) and `CoreBluetooth` linked (already in `bundle.iOS.frameworks`). Needs a real device — the simulator has no Bluetooth. |
| macOS | `NSBluetoothAlwaysUsageDescription` from the same `Info.plist`; the first scan triggers the system prompt. |
| Linux | `bluez` installed and the service running. There is no permission prompt. |

### First-time project setup

The mobile shells are generated, so this only has to happen once per clone:

```bash
npx tauri android init     # writes src-tauri/gen/android/
npx tauri ios init         # writes src-tauri/gen/apple/, installs xcodegen if missing
```

`android init` picks up `bundle.android.minSdkVersion` (26, required by the blec
Gradle module); `ios init` writes `CoreBluetooth.framework` into the generated
`project.yml` from `bundle.iOS.frameworks`. `ios init` also warns about a missing
`developmentTeam` — set `bundle.iOS.developmentTeam` in `tauri.conf.json` or
export `APPLE_DEVELOPMENT_TEAM` before building for a device.

### Running on a device

```bash
npx tauri android dev          # needs a USB-attached device with debugging on
npx tauri android build --apk  # produces app-universal-debug.apk
npx tauri ios dev              # needs a signing team and a real device
```

The APK lands in `src-tauri/gen/android/app/build/outputs/apk/universal/debug/`.

If the robot is out of reach over BLE (older firmware, radio off because a network
is already saved), the app keeps the manual path as a fallback:

1. press "Open Wi-Fi settings" — the app deep-links to the system Wi-Fi screen
   (`x-apple.systempreferences:` on macOS, `ms-settings:network-wifi` on Windows,
   `nm-connection-editor` / `gnome-control-center` on Linux; on mobile the OS refuses
   the deep link and the hint text tells the user where to look);
2. join `Pupper P4#<PIN>` there with the password `PupperP4` (the app shows the name);
3. come back and press "I am connected, continue";
4. the app calls `verify_here`, reads `/pupper/pairing`, verifies the code and opens
   the page.

There is **no way around step 2** for the Wi-Fi hand-off itself: this is an OS rule,
not a missing feature. BLE provisioning sidesteps it entirely by never asking the
phone to change networks — the robot joins, the phone stays where it is.

---

## Building

### With the export script (recommended)

| System | Double-click | Equivalent |
| --- | --- | --- |
| macOS | `export.command` | `./export.sh` |
| Linux | — | `./export.sh` |
| Windows | `export.bat` | `export.bat` |

Menu entries 1/2/3 export macOS / Windows / Linux, 4 runs the type check plus unit
tests, 5 starts dev mode.

**Tauri cannot cross-compile**: choosing "export Windows" on macOS tells you so
explicitly instead of producing a bundle that will not run. To build for another
platform, run the matching script on that machine, or push a tag and let CI do it (see
below).

### Building by hand

```bash
cd pupper_app
npm install
npm run build                  # tsc --noEmit + vite build
npx tauri build --bundles app  # or: --bundles dmg / nsis / appimage,deb
```

The artefacts land in `src-tauri/target/release/bundle/`.

### Prerequisites

| Platform | Needs |
| --- | --- |
| All | Node 18+, Rust 1.80+ (`rustup`), `npm` |
| macOS | Xcode Command Line Tools (`xcode-select --install`) |
| Linux | `libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf`, plus NetworkManager and BlueZ at runtime |
| Windows | WebView2 (bundled with Win10/11); NSIS is downloaded by Tauri |
| Android | Android SDK + NDK, JDK 17+, `minSdkVersion` 26; targets: `aarch64-linux-android`, `armv7-linux-androideabi`, `i686-linux-android`, `x86_64-linux-android` |
| iOS | Xcode, `xcodegen` (installed automatically by `tauri ios init`); targets: `aarch64-apple-ios`, `aarch64-apple-ios-sim` |

Add the mobile Rust targets once:

```bash
rustup target add aarch64-apple-ios aarch64-apple-ios-sim \
  aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
```

### CI

The firmware repository's `.github/workflows/pupper-app.yml` builds a bundle on a
macOS / Windows / Ubuntu runner each (Tauri cannot cross-compile, so this is the only
way). Pull requests only compile-check; a `app-v*` tag uploads the artefacts to a draft
release. There is no signing configured today: macOS builds are ad-hoc signed and the
Windows installer is unsigned — fine for local use, but distributing to other people
needs `APPLE_CERTIFICATE` / `TAURI_SIGNING_PRIVATE_KEY` and friends as repository
secrets.

---

## Code structure

| File | Responsibility |
| --- | --- |
| [`src/main.ts`](./src/main.ts) | front-end logic: `invoke` calls, step progress, BLE scan/provision UI, automatic reconnect |
| [`src/style.css`](./src/style.css) | dark theme (imported by `main.ts`, bundled by Vite) |
| [`index.html`](./index.html) | UI structure |
| [`src-tauri/src/lib.rs`](./src-tauri/src/lib.rs) | Tauri command layer, session state, config read/write |
| [`src-tauri/src/pairing.rs`](./src-tauri/src/pairing.rs) | single source of truth for the pairing protocol (PIN parsing, SSID match, HTTP verify, polling) |
| [`src-tauri/src/ble.rs`](./src-tauri/src/ble.rs) | BLE provisioning client on top of `blec`: scan, read PIN, write credentials, poll status |
| [`src-tauri/src/wifi.rs`](./src-tauri/src/wifi.rs) | per-platform Wi-Fi command wrappers plus the mobile stub |

The Wi-Fi CLI calls are blocking (CLI plus HTTP polling) and are pushed onto a
background thread through `spawn_blocking`; otherwise the window would freeze while
waiting for the robot. The BLE commands are the exception and `await` directly —
`blec` calls `block_on` internally, which panics on a Tokio worker thread.

### Tests

```bash
cd pupper_app/src-tauri && cargo test    # 6 unit tests: PIN parsing / SSID matching
cd pupper_app && npx tsc --noEmit        # type check
```

Cross-target sanity checks (all of them compile today):

```bash
cd pupper_app/src-tauri
cargo check --target aarch64-apple-ios       # CoreBluetooth path
cargo check --target aarch64-linux-android   # droidplug path
```

`npx tauri android build --apk --debug --target aarch64` produces a real APK; it
needs ~10 GB free for the Rust artefacts alone.

---

## Known limitations

- The **AP password is hard-coded** as `AP_PASSWORD` in
  [`pairing.rs`](./src-tauri/src/pairing.rs) and must stay in sync with
  `wifi_board.cc` in the firmware.
- `security.csp` is `null` for simplicity. The robot page lives in its own window with
  no IPC permissions, so the risk is contained, but it can be tightened.
- On macOS `networksetup` exits 0 even when the join fails, so `wifi.rs` looks for
  `error` / `Could not` in stdout rather than trusting the exit code.
- `netsh` output on Windows may be UTF-16, so `\0` is stripped before parsing.
- "Restore previous network" relies on the system having remembered that network's
  password; it is best effort.
- BLE provisioning requires **firmware that exposes the provisioning service**. A
  robot already configured for a network does not advertise at all — that is
  deliberate, since advertising halves the camera frame rate — so provisioning from
  a fresh app needs either an unconfigured robot or `/pupper/ble?on=1`.
- On Linux the BLE stack is BlueZ over D-Bus: `bluetoothd` must be running, and a
  Bluetooth adapter is required. There is no permission prompt, so a failure shows
  up as "no adapter found" rather than an OS dialog.
- `blec` pulls in `btleplug` on every platform, including Android and iOS where only
  one backend is used. It costs binary size, not correctness.
- The BLE provisioning service has been **compile-verified only** — there is no
  robot on hand to confirm a phone can actually connect to the GATT server.

## Signing and distribution

Builds made by `export.sh` / `export.command` / `export.bat` and by the CI workflow are
**not code-signed for distribution**, which is fine for personal use but changes what
the person opening the file sees:

| Platform | What happens | What to do |
|----------|--------------|------------|
| macOS | ad-hoc signature only; Gatekeeper says the app "cannot be checked for malicious software" | right-click the app → **Open**, or `xattr -dr com.apple.quarantine /Applications/Pupper\ Link.app` |
| Windows | installer and exe are unsigned; SmartScreen shows "Windows protected your PC" | click **More info** → **Run anyway** |
| Linux | plain AppImage / deb | `chmod +x pupper-link_*.AppImage` |

To ship signed builds, add these repository secrets and the CI `bundle` job picks them
up automatically (`tauri build` reads them from the environment):

| Secret | Needed for |
|--------|-----------|
| `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` | macOS signing |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | macOS notarisation |
| `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | updater artefacts |

Both require paid accounts: Apple Developer Program (99 USD/year) for macOS, and an
OV/EV code-signing certificate for Windows. Tauri cannot cross-compile, so each bundle
must be produced on the OS it targets — the workflow already runs one job per OS.
