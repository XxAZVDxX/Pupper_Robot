import { invoke } from "@tauri-apps/api/core";
import "./style.css";

type Device = {
  pin: string;
  ssid: string;
  url: string;
  paired_at: number;
};

type Pairing = {
  code: string;
  ssid: string;
  url: string;
};

type Environment = {
  os: string;
  auto_wifi: boolean;
  toolchain: boolean;
  note: string;
  current_ssid: string | null;
  last_device: Device | null;
};

type BleCapabilities = {
  supported: boolean;
  reason: string | null;
};

type BleRobot = {
  id: string;
  name: string;
  rssi: number | null;
  pin: string | null;
};

type ProvisionResult = {
  status: string;
  ip: string;
};

type Network = {
  ssid: string;
  code: string | null;
  rssi: number | null;
  secured: boolean;
};

const $ = <T extends HTMLElement>(id: string): T => {
  const node = document.getElementById(id);
  if (!node) throw new Error(`missing #${id}`);
  return node as T;
};

const pinInput = $<HTMLInputElement>("pin");
const prefixInput = $<HTMLInputElement>("ssid-prefix");
const pairBtn = $<HTMLButtonElement>("pair-btn");
const verifyBtn = $<HTMLButtonElement>("verify-btn");
const settingsBtn = $<HTMLButtonElement>("settings-btn");
const openBtn = $<HTMLButtonElement>("open-btn");
const probeBtn = $<HTMLButtonElement>("probe-btn");
const forgetBtn = $<HTMLButtonElement>("forget-btn");
const restoreBtn = $<HTMLButtonElement>("restore-btn");
const bleBox = $("ble");
const bleScanBtn = $<HTMLButtonElement>("ble-scan-btn");
const bleSendBtn = $<HTMLButtonElement>("ble-send-btn");
const bleRobotField = $("ble-robot-field");
const bleRobotSelect = $<HTMLSelectElement>("ble-robot");
const bleSsid = $<HTMLInputElement>("ble-ssid");
const blePassword = $<HTMLInputElement>("ble-password");
const bleHint = $("ble-hint");

const pairCard = $("pair-card");
const robotCard = $("robot-card");
const historyCard = $("history-card");
const manualBox = $("manual");
const manualSsid = $("manual-ssid");
const stepsBox = $("steps");
const errorBox = $("error");
const linkState = $("link-state");
const platformLabel = $("platform");
const historyList = $<HTMLUListElement>("history");

let env: Environment | null = null;
let device: Device | null = null;
let busy = false;
/** Robots found by the last scan, indexed by the id used to address them. */
let bleRobots: BleRobot[] = [];

/** Mask the PIN anywhere it is displayed over someone's shoulder. */
const maskPin = (pin: string) => `••${pin.slice(-2)}`;

function setState(text: string, tone: "idle" | "busy" | "ok" | "error") {
  linkState.textContent = text;
  linkState.className = `pill pill-${tone}`;
}

function showError(message: string | null) {
  if (!message) {
    errorBox.hidden = true;
    errorBox.textContent = "";
    return;
  }
  errorBox.hidden = false;
  errorBox.textContent = message;
}

/** Append a step line and return a handle to mark it done or failed. */
function step(label: string) {
  const item = document.createElement("li");
  item.textContent = label;
  item.className = "step step-running";
  stepsBox.append(item);
  return {
    done(detail?: string) {
      item.className = "step step-done";
      if (detail) item.textContent = `${label} — ${detail}`;
    },
    fail(detail: string) {
      item.className = "step step-fail";
      item.textContent = `${label} — ${detail}`;
    },
  };
}

function clearSteps() {
  stepsBox.replaceChildren();
}

function setBusy(value: boolean, label = "连接中…") {
  busy = value;
  pairBtn.disabled = value;
  verifyBtn.disabled = value;
  settingsBtn.disabled = value;
  pairBtn.textContent = value ? "连接中…" : "连接";
  if (value) setState(label, "busy");
}

function renderDevice(next: Device | null) {
  device = next;
  robotCard.hidden = !next;
  pairCard.hidden = !!next;
  if (!next) {
    restoreBtn.hidden = true;
    setState("未配对", "idle");
    historyCard.hidden = true;
    return;
  }
  $("fact-ssid").textContent = next.ssid;
  $("fact-url").textContent = next.url;
  $("fact-code").textContent = maskPin(next.pin);
  setState("已配对", "ok");
  void renderHistory();
}


async function renderHistory() {
  if (!device) {
    historyCard.hidden = true;
    return;
  }
  historyCard.hidden = false;
  historyList.replaceChildren();

  const rows: Array<[string, Device]> = [["当前", device]];
  try {
    const networks: Network[] = await invoke("scan_networks");
    for (const net of networks) {
      if (!net.code || net.code === device.pin) continue;
      rows.push([
        "附近",
        { pin: net.code, ssid: net.ssid, url: "", paired_at: 0 },
      ]);
    }
  } catch {
    // Scanning is a nicety here; the current device alone is enough.
  }

  for (const [tag, row] of rows) {
    const item = document.createElement("li");
    const name = document.createElement("span");
    name.textContent = row.ssid;
    const meta = document.createElement("span");
    meta.className = "history-meta";
    meta.textContent = `${tag} · ${maskPin(row.pin)}`;
    item.append(name, meta);
    if (tag === "附近") {
      item.classList.add("history-other");
      item.title = "点击切换到这个配对码";
      item.addEventListener("click", () => {
        if (busy) return;
        pinInput.value = row.pin;
        disconnect();
      });
    }
    historyList.append(item);
  }
}

function disconnect() {
  renderDevice(null);
  historyCard.hidden = true;
  clearSteps();
  showError(null);
  pinInput.focus();
}

async function openDashboard(target: Device) {
  try {
    await invoke("open_dashboard", { url: target.url });
    setState("已配对", "ok");
  } catch (error) {
    showError(`打开驾驶舱失败：${error}`);
  }
}

async function startPairing() {
  if (busy || !env) return;
  const pin = pinInput.value.replace(/\D/g, "");
  if (pin.length !== 6) {
    showError("配对码必须是 6 位数字");
    pinInput.focus();
    return;
  }

  showError(null);
  clearSteps();

  if (!env.auto_wifi) {
    manualSsid.textContent = `Pupper P4#${pin}`;
    manualBox.hidden = false;
    setState("等待手动连接", "idle");
    return;
  }

  setBusy(true);
  const scanning = step("扫描 Wi-Fi 寻找配对码匹配的机器人");
  const joining = step("加入机器人热点");
  const verifying = step("校验配对码");

  try {
    const paired = await invoke<Device>("pair", {
      pin,
      prefix: prefixInput.value.trim() || null,
    });
    scanning.done();
    joining.done();
    verifying.done(paired.ssid);
    renderDevice(paired);
    void openDashboard(paired);
  } catch (error) {
    const message = String(error);
    if (message.includes("扫到")) scanning.fail(message);
    else if (message.includes("连上")) verifying.fail(message);
    else joining.fail(message);
    showError(message);
    setState("配对失败", "error");
  } finally {
    setBusy(false, "已配对");
    if (device) setState("已配对", "ok");
  }
}

/**
 * Discover robots over BLE and read each one's pairing code.
 *
 * Reading the code means connecting to every candidate, so the scan reports
 * partial progress rather than staying silent for several seconds.
 */
async function scanBle() {
  if (busy) return;
  showError(null);
  bleScanBtn.disabled = true;
  bleSendBtn.hidden = true;
  bleRobotField.hidden = true;
  bleHint.textContent = "正在扫描蓝牙设备，请让机器人保持开机…";

  const scanning = step("扫描附近的机器人");
  try {
    bleRobots = await invoke<BleRobot[]>("scan_ble_robots", { readPins: true });
    if (bleRobots.length === 0) {
      scanning.fail("没有发现机器人");
      bleHint.textContent =
        "没找到机器人。确认它已开机、蓝牙指示灯在闪，并靠近一些后重试。";
      return;
    }

    scanning.done(`发现 ${bleRobots.length} 台`);
    bleRobotSelect.innerHTML = "";
    for (const robot of bleRobots) {
      const option = document.createElement("option");
      option.value = robot.id;
      const signal = robot.rssi === null ? "" : ` · ${robot.rssi} dBm`;
      option.textContent = `${robot.name}${signal}${robot.pin ? ` · ${robot.pin}` : ""}`;
      bleRobotSelect.append(option);
    }

    // Prefer a robot whose code we could read: that is the one already fully
    // awake and ready to accept credentials.
    const ready = bleRobots.findIndex((robot) => robot.pin !== null);
    if (ready >= 0) bleRobotSelect.selectedIndex = ready;
    if (bleRobots[ready]?.pin) pinInput.value = bleRobots[ready].pin;

    bleRobotField.hidden = false;
    bleSendBtn.hidden = false;
    bleHint.textContent = "输入家里的 Wi-Fi 名称和密码，然后发送给机器人。";
  } catch (error) {
    scanning.fail(String(error));
    showError(String(error));
  } finally {
    bleScanBtn.disabled = false;
  }
}

/**
 * Push the home Wi-Fi credentials over BLE and wait for the robot to associate.
 *
 * On success the robot is on the same network as the phone, so the dashboard
 * URL comes from the IP the firmware reports rather than from the AP address.
 */
async function sendBleCredentials() {
  if (busy) return;
  const robot = bleRobots.find((item) => item.id === bleRobotSelect.value);
  if (!robot) {
    showError("请先扫描并选择一台机器人");
    return;
  }
  const ssid = bleSsid.value.trim();
  if (!ssid) {
    showError("请填写家里的 Wi-Fi 名称");
    bleSsid.focus();
    return;
  }

  showError(null);
  setBusy(true);
  setState("蓝牙配网中", "busy");
  const sending = step("通过蓝牙发送 Wi-Fi 凭据");
  const waiting = step("等待机器人联网");

  try {
    const result = await invoke<ProvisionResult>("provision_ble", {
      id: robot.id,
      ssid,
      password: blePassword.value,
    });
    sending.done();
    waiting.done(result.ip ? `已获得 ${result.ip}` : "已联网");
    // Clear the password: it has served its purpose and there is no reason to
    // leave a household credential sitting in the DOM.
    blePassword.value = "";
    setState("已联入家庭网络", "ok");
    bleHint.textContent = `机器人已连上 ${ssid}。`;
    // The robot is now on the home LAN, so the dashboard is reached by the
    // address it reports rather than the config-AP one used before pairing.
    if (result.ip) {
      const paired: Device = {
        pin: robot.pin ?? pinInput.value,
        ssid,
        url: `http://${result.ip}`,
        paired_at: Math.floor(Date.now() / 1000),
      };
      if (robot.pin) pinInput.value = robot.pin;
      renderDevice(paired);
      void openDashboard(paired);
    }
  } catch (error) {
    sending.fail(String(error));
    waiting.fail(String(error));
    showError(String(error));
    setState("蓝牙配网失败", "error");
  } finally {
    setBusy(false);
  }
}

async function openWifiSettings() {  try {
    await invoke("open_wifi_settings");
  } catch (error) {
    // The OS refuses on mobile; the hint text already tells the user where to go.
    showError(String(error));
  }
}

async function verifyManually() {
  if (busy) return;
  showError(null);
  const pin = pinInput.value.replace(/\D/g, "");
  if (pin.length !== 6) {
    showError("配对码必须是 6 位数字");
    return;
  }
  setBusy(true);
  const verifying = step("读取机器人的配对码");
  try {
    const paired = await invoke<Device>("verify_here", { pin });
    verifying.done(paired.ssid);
    renderDevice(paired);
    void openDashboard(paired);
  } catch (error) {
    verifying.fail(String(error));
    showError(String(error));
    setState("配对失败", "error");
  } finally {
    setBusy(false);
    if (device) setState("已配对", "ok");
  }
}

async function refreshStatus() {
  if (!device) return;
  probeBtn.disabled = true;
  try {
    const live = await invoke<Pairing>("refresh", { url: device.url });
    $("fact-code").textContent = maskPin(live.code);
    setState("在线", "ok");
  } catch (error) {
    setState("离线", "error");
    showError(`读不到机器人：${error}`);
  } finally {
    probeBtn.disabled = false;
  }
}

async function restorePrevious() {
  restoreBtn.disabled = true;
  try {
    const ssid = await invoke<string | null>("restore");
    if (ssid) {
      showError(null);
      restoreBtn.hidden = true;
    }
  } catch (error) {
    showError(`恢复网络失败：${error}`);
  } finally {
    restoreBtn.disabled = false;
  }
}

async function init() {
  pinInput.addEventListener("input", () => {
    pinInput.value = pinInput.value.replace(/\D/g, "").slice(0, 6);
    showError(null);
    if (pinInput.value.length === 6) pinInput.blur();
  });
  pinInput.addEventListener("keydown", (event) => {
    if (event.key === "Enter") void startPairing();
  });
  pairBtn.addEventListener("click", () => void startPairing());
  verifyBtn.addEventListener("click", () => void verifyManually());
  settingsBtn.addEventListener("click", () => void openWifiSettings());
  openBtn.addEventListener("click", () => {
    if (device) void openDashboard(device);
  });
  probeBtn.addEventListener("click", () => void refreshStatus());
  forgetBtn.addEventListener("click", () => {
    if (device) void invoke("forget_network", { ssid: device.ssid });
    disconnect();
  });
  restoreBtn.addEventListener("click", () => void restorePrevious());
  bleScanBtn.addEventListener("click", () => void scanBle());
  bleSendBtn.addEventListener("click", () => void sendBleCredentials());
  bleRobotSelect.addEventListener("change", () => {
    const robot = bleRobots.find((item) => item.id === bleRobotSelect.value);
    // Keep the PIN field in step with the selection: on mobile the field is
    // what the manual fallback uses, so it must not go stale.
    if (robot?.pin) pinInput.value = robot.pin;
  });

  try {
    env = await invoke<Environment>("environment");
  } catch (error) {
    showError(`初始化失败：${error}`);
    setState("初始化失败", "error");
    return;
  }

  const toolchainNote = env.toolchain ? "" : " · 缺少 Wi-Fi 命令行工具";
  platformLabel.textContent = `${env.os}${toolchainNote}`;
  if (!env.toolchain) showError(env.note);
  restoreBtn.hidden = !env.auto_wifi;
  manualBox.hidden = env.auto_wifi;

  // BLE is the only in-app path on mobile, so it is offered whenever the
  // platform can do it, regardless of whether Wi-Fi can be switched
  // programmatically. The reason string explains the absence rather than
  // leaving a hole in the card.
  try {
    const ble = await invoke<BleCapabilities>("ble_capabilities");
    bleBox.hidden = !ble.supported;
    if (!ble.supported && ble.reason) bleHint.textContent = ble.reason;
  } catch {
    bleBox.hidden = true;
  }

  if (env.last_device) {
    renderDevice(env.last_device);
    try {
      const live = await invoke<Pairing>("refresh", { url: env.last_device.url });
      setState("在线", "ok");
      $("fact-code").textContent = maskPin(live.code);
      void openDashboard({ ...env.last_device, url: live.url });
    } catch {
      // Saved device but the AP is gone: show it, let the user re-pair.
      setState("上次设备离线", "idle");
    }
  } else {
    renderDevice(null);
    pinInput.focus();
  }
}

void init();
