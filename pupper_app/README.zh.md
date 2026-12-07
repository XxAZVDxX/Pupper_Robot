# Pupper Link

English: [README.md](./README.md)

跨平台配套 App：输入机身六位**配对码** → 自动连上机器人的 Wi-Fi → 校验配对码 →
在 App 内置窗口打开机器人驾驶舱。不用记 URL，不用手输 `192.168.4.1`。

手机上系统不允许 App 自行加入某个网络，所以 App 改成**用蓝牙给机器人配网**：从 BLE
读出配对码、写入家里的 Wi-Fi 凭据，机器人自己去连。

| 平台 | 连接方式 | 产物 |
| --- | --- | --- |
| macOS 10.15+ | ✅ `networksetup` 自动切 Wi-Fi | `.app` + `.dmg` |
| Windows 10+ | ✅ `netsh wlan` 自动切 Wi-Fi | `.exe`（NSIS 安装器） |
| Linux | ✅ `nmcli` 自动切 Wi-Fi（需 NetworkManager） | `.AppImage` + `.deb` |
| Android 8+ | ✅ 用 BLE 给机器人配网 | `.apk` |
| iOS 15+ | ✅ 用 BLE 给机器人配网 | `.ipa`（需要签名团队） |

---

## 配对码从哪来

机器人 AP 的 SSID 末尾带一个六位码，由 Wi-Fi MAC 后三字节 FNV-1a 推出，**不存
NVS**，恢复出厂也不会变：

| 位置 | 例子 |
| --- | --- |
| Wi-Fi 列表里的名字 | `Pupper P4#486213` |
| `GET /pupper/pairing` | `{"code":"486213","ssid":"Pupper P4#486213","url":"http://192.168.4.1"}` |
| 串口日志 | `I (1234) wifi_configuration_ap: Pairing code: 486213` |

> 配对码是**发现码，不是密钥**。SSID 在 802.11 里明文广播，`/pupper/pairing` 对
> 热点内任何人都可读；它只负责让 App 认出「你手上这台」。真正的门槛是 AP 密码
> `PupperP4`。

固件侧由 `WifiManagerConfig::ap_pairing_code` 打开，P4 板在固件仓库的
`main/boards/common/wifi_board.cc` 里已开（本仓库只含 App，所以这里写成路径而不是
链接）。它和 `append_mac_to_ssid` 互斥（两个后缀塞不进 32 字节 SSID）。

---

## 配对流程

```
输入 PIN → 扫描 Wi-Fi，筛出 SSID 以 "#PIN" 结尾的网络
        → 按信号强度排序，取最强的一个
        → networksetup / netsh / nmcli 连上它（密码 PupperP4）
        → 轮询 GET /pupper/pairing，最多 20 秒
        → 比对返回的 code 与输入的 PIN
        → 存盘 + 开独立窗口加载 http://192.168.4.1
```

失败时分别处理：扫不到 → 提示确认机器人开机；连不上 → 提示系统 Wi-Fi 权限；
`code` 不符 → 判定为热点同名/两台机器人同时在范围内，删掉刚建的 profile 并报错。

配对结果写到 `app_config_dir/paired-device.json`，下次启动自动 `refresh` 并直接
打开驾驶舱。配对前所在的网络会记在会话里，窗口底部「恢复上一网络」可以切回去。

### 驾驶舱为什么是独立窗口

机器人页面用 `WebviewUrl::External` 装在一个**单独**的窗口（label `robot`）里，
不是同窗口 iframe。远程 origin 因此拿不到 Tauri 的 IPC—`capabilities/default.json`
只把权限授给 `main` 窗口。别把它改成 iframe，那样机器人网页就能直接调用本机命令。

---

## 移动端（Android / iOS）

Android 10+ 和 iOS 都不允许 App 自行加入某个 Wi-Fi（`NEHotspotConfiguration` 在
iOS 需要特殊 entitlement，Android 的 `WifiNetworkSuggestion` 也由用户确认）。所以
`capabilities().auto_wifi` 在移动端是 `false`——但界面并没有退回手动流程，而是
**改用蓝牙给机器人配网**：手机留在原来的网络上，把凭据写给机器人，机器人自己去连。
不用切网，不用绕系统设置。

### 用 BLE 配网

```
扫描（服务 UUID …0001a7d3，或名字以 "Pupper" 开头）
  → 连接，读配对码特征值
  → 与用户输入的 PIN 比对，不符就断开
  → 写 SSID、写密码、写 "connect"
  → 轮询状态特征值直到 connected / failed（上限 60 秒）
  → 读 IP 特征值，在驾驶舱窗口打开 http://<ip>
```

GATT 表见固件 README 的 *BLE 配网* 一节。实现是
[`src-tauri/src/ble.rs`](./src-tauri/src/ble.rs)，基于
[`blec`](https://crates.io/crates/blec) 0.20 和
[`tauri-plugin-blec`](https://crates.io/crates/tauri-plugin-blec) 0.20——所以一套
实现就能覆盖桌面 + Android + iOS：

| 平台 | BLE 后端 |
| --- | --- |
| macOS / iOS | CoreBluetooth |
| Android | `droidplug`（JNI，作为 Gradle 模块编进来） |
| Windows | WinRT |
| Linux | BlueZ over D-Bus（需要 `bluez` 和运行中的 `bluetoothd`） |

两个容易踩的点：

- **插件必须注册**，即使前端从不调用它的 JS API。Android 上是插件把 `JNIEnv` 和
  `Activity` 交给 `blec` 的，不注册 `Handler::new()` 会直接报
  `Android("ndk-context was not initialized")`。注册同时也让 Tauri 把插件的 Gradle
  模块编进 APK，不用手工改 Gradle。
- **每个 BLE 命令都是 `async`。** `blec` 内部会 `block_on`，在 Tokio worker 线程里
  调用会 panic，所以这些命令直接 `await`，不能像 Wi-Fi 的 CLI 调用那样走
  `spawn_blocking`。

### 权限

| 平台 | 需要什么 |
| --- | --- |
| Android | `minSdkVersion` 26，加 `BLUETOOTH_SCAN` / `BLUETOOTH_CONNECT`（Android 11 及以下还要 `ACCESS_FINE_LOCATION`）。这些都来自插件自带的 manifest，会自动合并；blec 在第一次扫描时弹权限框。 |
| iOS | [`src-tauri/Info.plist`](./src-tauri/Info.plist) 里的 `NSBluetoothAlwaysUsageDescription`，加上链接 `CoreBluetooth`（`bundle.iOS.frameworks` 已配好）。必须真机——模拟器没有蓝牙。 |
| macOS | 同一个 `Info.plist` 里的 `NSBluetoothAlwaysUsageDescription`；第一次扫描会弹系统授权。 |
| Linux | 装 `bluez` 并让服务跑起来。没有授权弹窗。 |

### 首次项目初始化

移动端壳是生成出来的，每个 clone 只需要跑一次：

```bash
npx tauri android init     # 生成 src-tauri/gen/android/
npx tauri ios init         # 生成 src-tauri/gen/apple/，缺 xcodegen 会自动装
```

`android init` 会读 `bundle.android.minSdkVersion`（26，blec 的 Gradle 模块要求）；
`ios init` 会按 `bundle.iOS.frameworks` 把 `CoreBluetooth.framework` 写进生成的
`project.yml`。`ios init` 还会警告缺 `developmentTeam`——上真机前在
`tauri.conf.json` 里填 `bundle.iOS.developmentTeam`，或者导出
`APPLE_DEVELOPMENT_TEAM` 环境变量。

### 在真机上跑

```bash
npx tauri android dev          # 需要插着开了 USB 调试的真机
npx tauri android build --apk  # 产出 app-universal-debug.apk
npx tauri ios dev              # 需要签名团队 + 真机
```

APK 在 `src-tauri/gen/android/app/build/outputs/apk/universal/debug/`。

如果蓝牙上找不到机器人（固件太旧，或者已经存了网络所以广播关着），App 保留手动
流程作为兜底：

1. 点「打开 Wi‑Fi 设置」——App 直接跳系统 Wi‑Fi 页（macOS 用
   `x-apple.systempreferences:`，Windows 用 `ms-settings:network-wifi`，Linux 用
   `nm-connection-editor` / `gnome-control-center`；移动端系统会拒绝这个深链接，
   提示文字会告诉用户去哪找）；
2. 在那里连到 `Pupper P4#<PIN>`，密码 `PupperP4`（界面上会显示该名字）；
3. 回到 App 点「我已连接，继续」；
4. App 调 `verify_here`，读 `/pupper/pairing` 校验配对码后打开页面。

第 2 步**绕不过去**——但只针对「手机自己换网」这件事，这是系统规则而不是缺功能。
BLE 配网完全绕开了它：不让手机换网，改让机器人换网。

---

## 构建

### 用导出脚本（推荐）

| 系统 | 双击 | 等价命令 |
| --- | --- | --- |
| macOS | `export.command` | `./export.sh` |
| Linux | — | `./export.sh` |
| Windows | `export.bat` | `export.bat` |

菜单里 1/2/3 分别导出 macOS / Windows / Linux，4 跑类型检查 + 单测，5 进 dev 模式。

**Tauri 不能交叉编译**：在 macOS 上选「导出 Windows」会明确告诉你做不到，而不是
产出一个跑不起来的包。要在别的平台出包，就在那台机器上跑对应脚本，或者推 tag 让
CI 出（见下）。

### 手工构建

```bash
cd pupper_app
npm install
npm run build                  # tsc --noEmit + vite build
npx tauri build --bundles app  # 或：--bundles dmg / nsis / appimage,deb
```

产物在 `src-tauri/target/release/bundle/`。

### 前置依赖

| 平台 | 需要 |
| --- | --- |
| 通用 | Node 18+、Rust 1.80+（`rustup`）、`npm` |
| macOS | Xcode Command Line Tools（`xcode-select --install`） |
| Linux | `libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf`，运行期需 NetworkManager 与 BlueZ |
| Windows | WebView2（Win10/11 自带）、NSIS 由 Tauri 自动下载 |
| Android | Android SDK + NDK、JDK 17+、`minSdkVersion` 26；target：`aarch64-linux-android`、`armv7-linux-androideabi`、`i686-linux-android`、`x86_64-linux-android` |
| iOS | Xcode、`xcodegen`（`tauri ios init` 会自动装）；target：`aarch64-apple-ios`、`aarch64-apple-ios-sim` |

移动端 Rust target 装一次即可：

```bash
rustup target add aarch64-apple-ios aarch64-apple-ios-sim \
  aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
```

### CI

固件仓库里的 `.github/workflows/pupper-app.yml` 在
macOS / Windows / Ubuntu 三个 runner 上各建各的包（Tauri 无法交叉编译，只能这么
做），PR 只编译验证，推 `app-v*` tag 才把产物传到一个 draft release。当前没有签名
配置：macOS 是 ad-hoc 签名，Windows 是未签名安装器——本机自用没问题，分发给别人
需要自己加 `APPLE_CERTIFICATE` / `TAURI_SIGNING_PRIVATE_KEY` 等 secrets。

---

## 代码结构

| 文件 | 职责 |
| --- | --- |
| [`src/main.ts`](./src/main.ts) | 前端逻辑：`invoke` 调用、步骤进度、BLE 扫描/配网界面、自动重连 |
| [`src/style.css`](./src/style.css) | 深色主题（由 `main.ts` 引入，Vite 打进 bundle） |
| [`index.html`](./index.html) | 界面结构 |
| [`src-tauri/src/lib.rs`](./src-tauri/src/lib.rs) | Tauri 命令层 + 会话状态 + 配置读写 |
| [`src-tauri/src/pairing.rs`](./src-tauri/src/pairing.rs) | 配对协议单一真源（PIN 解析、SSID 匹配、HTTP 校验、轮询） |
| [`src-tauri/src/ble.rs`](./src-tauri/src/ble.rs) | 基于 `blec` 的 BLE 配网客户端：扫描、读 PIN、写凭据、轮询状态 |
| [`src-tauri/src/wifi.rs`](./src-tauri/src/wifi.rs) | 三平台 Wi-Fi 命令封装 + 移动端 stub |

Wi-Fi 的 CLI 调用是阻塞的（CLI + HTTP 轮询），统一经 `spawn_blocking` 丢到后台
线程，否则等待机器人时窗口会卡死。BLE 命令是例外，直接 `await`——`blec` 内部会
`block_on`，在 Tokio worker 线程里调用会 panic。

### 测试

```bash
cd pupper_app/src-tauri && cargo test    # 6 个单测：PIN 解析 / SSID 匹配
cd pupper_app && npx tsc --noEmit        # 类型检查
```

---

## 已知限制

- **AP 密码硬编码**在 [`pairing.rs`](./src-tauri/src/pairing.rs) 的 `AP_PASSWORD`，
  与固件 `wifi_board.cc` 一致；改固件必须同步改这里。
- `security.csp` 为 `null`（简化）。机器人页面在独立窗口、无 IPC 权限，风险可控，
  但要更严可以收紧。
- macOS 上 `networksetup` 连接失败也会 exit 0，所以 `wifi.rs` 检查的是 stdout 里
  有没有 `error` / `Could not`，而不是退出码。
- Windows 的 `netsh` 输出可能是 UTF-16，解析前会滤掉 `\0`。
- 「恢复上一网络」依赖系统已经记住那个网络的密码，是尽力而为。
- BLE 配网要求**固件暴露配网服务**。已经配好网络的机器人根本不广播——这是故意的，
  因为广播会砍掉一半摄像头帧率——所以用 App 从头配网，要么机器人还没配过网，要么先
  打开 `/pupper/ble?on=1`。
- Linux 上 BLE 走 BlueZ over D-Bus：`bluetoothd` 必须在跑，且要有蓝牙适配器。没有
  授权弹窗，失败会表现为「找不到适配器」而不是系统对话框。
- `blec` 在**所有平台**都会拉进 `btleplug`，包括只用得到一种后端类型的 Android 和
  iOS。代价是体积，不是正确性。
- BLE 配网服务目前**只做了编译验证**——手上没有机器人，无法确认真机手机能连上这个
  GATT server。

## 签名与分发

`export.sh` / `export.command` / `export.bat` 和 CI 产出的安装包**都没有做分发签名**，
自己用没问题，但别人打开时看到的东西不一样：

| 平台 | 现象 | 处理方式 |
| --- | --- | --- |
| macOS | 只有 ad-hoc 签名，Gatekeeper 提示「无法验证开发者」 | 右键 App → **打开**，或 `xattr -dr com.apple.quarantine /Applications/Pupper\ Link.app` |
| Windows | 安装器和 exe 未签名，SmartScreen 提示「Windows 已保护你的电脑」 | 点 **更多信息** → **仍要运行** |
| Linux | 普通 AppImage / deb | `chmod +x pupper-link_*.AppImage` |

要产签名版本，加上这些仓库 secrets，CI 的 `bundle` 任务会自动用上（`tauri build`
直接从环境变量读取）：

| Secret | 用途 |
| --- | --- |
| `APPLE_CERTIFICATE`、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY` | macOS 签名 |
| `APPLE_ID`、`APPLE_PASSWORD`、`APPLE_TEAM_ID` | macOS 公证 |
| `TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | 自动更新产物 |

两者都要付费：macOS 需要 Apple Developer Program（99 美元/年），Windows 需要
OV/EV 代码签名证书。Tauri 不能交叉编译，每个包必须在目标系统上产出——workflow
已经是一个系统一个 job。
