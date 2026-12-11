"use strict";

const refreshDelay = 2000;
const resourceReadDelay = 2000;
const settingsKey = "kagent.terminals.hosts.v1";
const sampleKey = host => "kagent.monitor.times.v1:" + host;
const maxSampleAge = 45000; // FleetMonitor marks samples stale after 45 seconds.
const defaultHelper = "remote/kagent_tmux.py";
const localHost = "本机";
const panels = new Map();
const terminalScrollPositions = new WeakMap();
const grid = document.querySelector("#panels");
const template = document.querySelector("#panel-template");
const connection = document.querySelector("#connection");
const add = document.querySelector("#add");
const overviewButton = document.querySelector("#terminal-overview");
const hostSelect = document.querySelector("#tools-host");
const localTerminal = document.querySelector("#local-terminal");
const localNode = document.querySelector("#local-node");
const form = document.querySelector("#connect-form");
const formatTime = new Intl.DateTimeFormat("zh-CN", { timeStyle: "medium", hour12: false });
const formatDateTime = new Intl.DateTimeFormat("zh-CN", {dateStyle: "short", timeStyle: "medium", hour12: false});
let terminalView = {open:false, host:localHost, overview:false};
let pendingConnection;

function text(element, value) {
  if (element.textContent !== value) element.textContent = value;
}

function showResourceStatus(panel, status, error = "") {
  panel.resourceStatus = status;
  panel.resourceFailure = error;
  text(panel.resourceState, status);
  text(panel.resourceError, error);
  panel.resourceError.hidden = !error;
}

function rememberTerminalScroll(screen) {
  if (!screen.getClientRects().length) return;
  const top = screen.scrollTop;
  const following = screen.scrollHeight - screen.clientHeight - top < 8;
  terminalScrollPositions.set(screen, {top, left:screen.scrollLeft, following});
}

function resetTerminalScroll(screen) {
  terminalScrollPositions.delete(screen);
}

function restoreTerminalScroll(screen) {
  if (!screen.getClientRects().length) return;
  const position = terminalScrollPositions.get(screen);
  screen.scrollTop = position?.following === false ? position.top : screen.scrollHeight;
  screen.scrollLeft = position?.left ?? 0;
}

function updateLayout() {
  const health = Array.from(panels.values()).filter(node => !node.local)
    .map(node => node.root.dataset.health);
  document.querySelector("#empty").hidden = health.length > 0;
  overviewButton.disabled = health.length === 0 && !terminalView.overview;
  text(document.querySelector("#total"), String(health.length));
  text(document.querySelector("#healthy"), String(health.filter(state => state === "ok").length));
  const count = health.filter(state => state === "error" || state === "stale").length;
  const attention = document.querySelector("#attention");
  text(attention, String(count));
  attention.toggleAttribute("data-active", count > 0);
  document.dispatchEvent(new Event("kagent:fleet-updated"));
}

function legacyHosts() {
  try {
    const saved = JSON.parse(localStorage.getItem(settingsKey));
    if (Array.isArray(saved)) return saved
      .filter(item => typeof item?.host === "string" && item.kind !== "local" && item.host.trim() !== localHost)
      .map(item => ({host:item.host.trim(), helper:typeof item.helper === "string" && item.helper || defaultHelper}));
  } catch { /* A malformed legacy list must not hide saved hosts. */ }
  return [];
}

function gib(bytes) {
  if (!Number.isFinite(bytes)) return "—";
  const value = bytes / 2 ** 30;
  return value > 0 && value < 0.1 ? "<0.1" : value.toFixed(1);
}

function validTime(ms) {
  return Number.isSafeInteger(ms) && ms > 0 && ms <= 8640000000000000;
}

function restoreSamples(host) {
  try {
    const record = JSON.parse(localStorage.getItem(sampleKey(host)));
    if (validTime(record?.last)) {
      const gap = record.gap;
      return {last: record.last, gap: validTime(gap?.from) && validTime(gap?.to) &&
        gap.from < gap.to && gap.to <= record.last ? {from:gap.from, to:gap.to} : null};
    }
  } catch {
    // A missing or unreadable record must not interrupt polling.
  }
  return {last: null, gap: null};
}

function renderSampleTimes(panel, ms, stale = false) {
  const record = panel.samples;
  const now = Date.now();
  if (validTime(ms) && (record.last === null || ms > record.last || (record.last > now && ms <= now))) {
    if (record.last !== null && ms < record.last) {
      // A backward system clock change starts a new timeline.
      record.gap = null;
    } else if (record.last !== null && (panel.awaitingSample || ms - record.last > maxSampleAge)) {
      record.gap = {from: record.last, to: ms};
    }
    record.last = ms;
    panel.awaitingSample = false;
    try { localStorage.setItem(sampleKey(panel.host), JSON.stringify(record)); } catch { /* Keep in memory. */ }
  }
  if (record.last !== null && (stale || now - record.last > maxSampleAge)) panel.awaitingSample = true;
  const last = record.last;
  text(panel.lastSuccess, last === null ? "—" : formatTime.format(last));
  panel.lastSuccess.title = last === null ? "暂无成功样本" : formatDateTime.format(last);
  const gap = record.gap;
  const message = panel.awaitingSample && last !== null
    ? `监测空档 · ${formatDateTime.format(last)} 起，等待新样本`
    : gap ? `最近监测空档 · ${formatDateTime.format(gap.from)} 至 ${formatDateTime.format(gap.to)}` : "";
  text(panel.gap, message);
  panel.gap.hidden = !message;
}

function renderResources(panel, sample) {
  const r = sample.resources;
  const cpuKnown = Number.isFinite(r?.cpu_percent);
  text(panel.cpu, cpuKnown ? r.cpu_percent.toFixed(1) : "—");
  panel.cpuMeter.hidden = !cpuKnown;
  if (cpuKnown) panel.cpuMeter.value = r.cpu_percent;
  text(panel.mem, gib(r?.memory_available_bytes));
  text(panel.memTotal, `总量 ${gib(r?.memory_total_bytes)} GiB`);
  const thirdMetric = panel.local ? r?.logical_cpus : r?.load_one?.toFixed(2);
  text(panel.load, String(thirdMetric ?? "—"));
  const last = validTime(sample.last_success_ms) ? sample.last_success_ms : null;
  renderSampleTimes(panel, last, sample.stale);
  const failed = sample.status === "degraded" || sample.status === "unreachable";
  const normal = sample.status === "ok" && last !== null;
  const health = failed ? "error" : sample.stale ? "stale" : normal ? "ok" : "pending";
  let state = {ok: "采样正常", stale: "样本陈旧", pending: "待采样", error: "采样异常"}[health];
  if (failed) {
    state = sample.status === "unreachable" ? "采集通道不可达" : "采样异常";
    if (sample.stale && last) state += " · 样本陈旧";
  }
  panel.root.dataset.health = health;
  const failures = sample.consecutive_failures;
  const prefix = failures > 0 ? `连续 ${failures} 次失败 · ` : "";
  showResourceStatus(panel, state, sample.error ? prefix + sample.error : "");
  updateLayout();
}

function release(id) {
  if (id != null) window.__TAURI__.core.invoke("unwatch_resources", {id}).catch(console.error);
}

async function readResources(panel) {
  const active = () => panels.get(panel.host) === panel;
  try {
    if (panel.watchId == null) {
      panel.pendingWatch = panel.local
        ? window.__TAURI__.core.invoke("watch_local_resources")
        : window.__TAURI__.core.invoke("watch_resources", {host: panel.host, helper: panel.helper});
      try {
        const id = await panel.pendingWatch;
        if (!active()) { release(id); return; }
        panel.watchId = id;
      } finally {
        panel.pendingWatch = null;
      }
    }
    const sample = await window.__TAURI__.core.invoke("resource_snapshot", {id: panel.watchId});
    if (!active()) return;
    if (sample == null) {
      panel.watchId = null; // Backend registry was reset; subscribe on the next read.
      panel.awaitingSample = panel.samples.last !== null;
    }
    renderResources(panel, sample ?? {status: "pending"});
  } catch (error) {
    if (!active()) return;
    renderSampleTimes(panel, null);
    panel.root.dataset.health = "error";
    showResourceStatus(panel, "读取巡查状态失败", String(error));
    updateLayout();
  } finally {
    // Keep recording monitoring gaps while hidden, at the backend sampler's cadence.
    if (active()) panel.resourceTimer = setTimeout(() => readResources(panel), document.hidden ? 15000 : resourceReadDelay);
  }
}

function renderScreen(panel, job) {
  const {screen, directory, command} = panel;
  const previous = panel.shownId;
  const changedJob = previous !== job.operation_id;
  const finished = Number.isInteger(job.exit_code);
  text(panel.state, finished ? `已结束 · 退出码 ${job.exit_code}` : "运行中");
  panel.root.dataset.state = finished ? (job.exit_code === 0 ? "completed" : "failed") : "live";
  panel.state.title = panel.state.textContent;
  const selection = window.getSelection();
  // Leave copied/selected output intact until the user releases the selection.
  if (!changedJob && selection && !selection.isCollapsed && screen.contains(selection.anchorNode)) return;
  text(directory, job.workdir);
  directory.title = job.workdir;
  text(command, job.command);
  text(panel.fullCommand, job.command);
  command.title = job.command;
  const body = job.screen || (finished ? "作业没有输出。" : "等待终端输出…");
  if (changedJob || screen.textContent !== body) {
    if (changedJob) resetTerminalScroll(screen);
    else rememberTerminalScroll(screen);
    text(screen, body);
    restoreTerminalScroll(screen);
  }
  panel.shownId = job.operation_id;
  panel.info.hidden = false;
}

function renderJobs(panel, jobs) {
  const select = panel.select;
  const previousJobs = panel.jobs;
  panel.jobs = jobs;
  if (!jobs.length) {
    // The most recent successful screen remains readable after tmux exits.
    panel.picker.hidden = true;
    panel.selectedId = null;
    panel.root.dataset.state = "idle";
    text(panel.state, panel.shownId ? "空闲 · 保留上次画面" : "空闲");
    if (!panel.shownId) text(panel.screen, "当前没有运行中的 OmicFlow 作业。");
    return;
  }
  const selected = jobs.find(job => job.operation_id === panel.selectedId);
  if (!selected) panel.selectedId = null;
  const active = selected || jobs.find(job => !Number.isInteger(job.exit_code)) || jobs[0];
  const label = job => Number.isInteger(job.exit_code) ? `${job.session} · 退出 ${job.exit_code}` : job.session;
  const changed = select.options.length !== jobs.length || jobs.some((job, i) => {
    const previous = previousJobs[i];
    return !previous || previous.operation_id !== job.operation_id || label(previous) !== label(job);
  });
  if (changed) {
    select.replaceChildren(...jobs.map(job => new Option(label(job), job.operation_id)));
  }
  select.value = active.operation_id;
  panel.picker.hidden = false;
  renderScreen(panel, active);
}

function terminalVisible(panel) {
  return !panel.local && !document.hidden && terminalView.open && !panel.card.hidden;
}

async function refresh(panel) {
  if (!terminalVisible(panel) || panel.busy || panels.get(panel.host) !== panel) return;
  clearTimeout(panel.timer);
  panel.busy = true;
  panel.refresh.disabled = true;
  text(panel.refresh, "刷新中");
  try {
    const jobs = await window.__TAURI__.core.invoke("terminal_snapshot", {
      host: panel.host, helper: panel.helper,
    });
    if (panels.get(panel.host) !== panel) return;
    renderJobs(panel, jobs);
    panel.failure.hidden = true;
    text(panel.time, `终端快照 ${formatTime.format(new Date())}`);
  } catch (error) {
    if (panels.get(panel.host) !== panel) return;
    panel.root.dataset.state = "error";
    text(panel.state, panel.shownId ? "读取失败 · 保留上次画面" : "读取失败");
    text(panel.failure, String(error));
    panel.failure.hidden = false;
    if (!panel.shownId) text(panel.screen, "等待恢复连接…");
  } finally {
    panel.busy = false;
    if (panels.get(panel.host) === panel) {
      panel.refresh.disabled = false;
      text(panel.refresh, "刷新");
      if (terminalVisible(panel)) panel.timer = setTimeout(() => refresh(panel), refreshDelay);
    }
  }
}

function monitorNode(host, root, terminal) {
  const find = selector => root.querySelector(selector);
  const samples = restoreSamples(host);
  const panel = {
    host, local: host === localHost, root, ...terminal,
    watchId: null, pendingWatch: null, resourceTimer: null,
    samples, awaitingSample: samples.last !== null, gap: find(".resource-gap"),
    cpu: find(".cpu"), cpuMeter: find(".cpu-meter"), mem: find(".mem"),
    memTotal: find(".mem-total"), load: find(".load"), lastSuccess: find(".resource-stamp time"),
    resourceError: find(".resource-error"), resourceState: find(".resource-state"),
    resourceStatus: "待采样", resourceFailure: "",
  };
  panels.set(host, panel);
  renderSampleTimes(panel, null);
  readResources(panel);
  return panel;
}

function addHost({host, helper, generation}) {
  if (panels.has(host)) return;
  const root = template.content.firstElementChild.cloneNode(true);
  const find = selector => root.querySelector(selector);
  const panel = monitorNode(host, root, {
    card: root, helper, generation, timer: null, busy: false, jobs: [], shownId: null,
    screen: find(".screen"), state: find(".state"), failure: find(".failure"),
    time: find(".sample-time"), picker: find(".jobs"), select: find("select"),
    info: find(".command"), directory: find(".directory"), command: find(".command code"),
    fullCommand: find(".full-command"),
    refresh: find(".refresh"),
  });
  root.setAttribute("aria-label", host);
  text(find(".host-name"), host);
  find(".host-name").title = host;
  panel.select.setAttribute("aria-label", host + " 的作业");
  text(panel.state, "正在读取终端");
  panel.refresh.onclick = () => refresh(panel);
  panel.select.onchange = () => {
    panel.selectedId = panel.select.value;
    const job = panel.jobs.find(item => item.operation_id === panel.select.value);
    if (job) renderScreen(panel, job);
  };
  find(".remove").onclick = async () => {
    const error = await removeHost(host);
    if (error) { text(panel.failure, error); panel.failure.hidden = false; }
  };
  syncTerminalCard(panel);
  grid.append(root);
  updateLayout();
  refresh(panel);
}

async function removeHost(host) {
  const panel = panels.get(host);
  if (!panel || panel.local) return;
  panel.pendingRemoval ??= removePanel(panel).finally(() => { panel.pendingRemoval = null; });
  return panel.pendingRemoval;
}

async function removePanel(panel) {
  const {host, generation} = panel;
  try { await window.__TAURI__.core.invoke("update_fleet_host", {host, helper:null, expectedGeneration:generation}); }
  catch (error) { return String(error); }
  if (panels.get(host) !== panel) return;
  const restoreFocus = panel.card.contains(document.activeElement);
  clearTimeout(panel.timer);
  clearTimeout(panel.resourceTimer);
  panels.delete(host);
  try { localStorage.removeItem(sampleKey(host)); } catch { /* Storage may be disabled. */ }
  release(panel.watchId);
  panel.root.remove();
  updateLayout();
  if (restoreFocus) hostSelect.focus({preventScroll:true});
}

async function connectHost(host, helper) {
  if (host === localHost) return "本机已自动接入，请填写远端服务器的 SSH 主机名。";
  if (panels.has(host)) return "这台服务器已经在窗口中。";
  if (!host || !helper) return "请填写 SSH 主机和远端路径。";
  if (!/^[a-z\d._@:\[\]-]{1,255}$/i.test(host) || host.startsWith("-")) return "请输入 SSH 别名、主机名或 user@host。";
  if (helper.length > 4096 || /[\u0000-\u001f\u007f]/.test(helper)) return "远端程序路径无效。";
  let generation;
  try {
    await restoreHosts();
    generation = await window.__TAURI__.core.invoke("update_fleet_host", {host, helper});
  } catch (error) { return String(error); }
  if (panels.has(localHost)) addHost({host, helper, generation});
  return "";
}

window.KagentFleet = {
  connectHost, removeHost,
  get hostsLoaded() { return hostsLoaded; },
  async prepareFileHost(host) {
    const panel = panels.get(host);
    if (!panel || panel.local) return false;
    if (panel.watchId == null && !panel.pendingWatch) {
      clearTimeout(panel.resourceTimer);
      void readResources(panel);
    }
    if (panel.pendingWatch) await panel.pendingWatch;
    return panels.get(host) === panel && panel.watchId != null;
  },
  nodes() {
    return Array.from(panels.values(), panel => ({
      host:panel.host, local:panel.local, helper:panel.helper, health:panel.root.dataset.health,
      status:panel.resourceStatus, error:panel.resourceFailure,
      cpu:panel.cpu.textContent, memory:panel.mem.textContent, load:panel.load.textContent,
      sampled:panel.samples.last === null ? "" : panel.lastSuccess.title,
    }));
  },
  showTerminal(host) {
    const panel = panels.get(host || localHost);
    if (!panel) return;
    window.KagentWorkspaceTools.open("terminals", {host:panel.local ? "" : panel.host, focus:false});
    panel.screen.scrollIntoView({block:"nearest", inline:"nearest"});
    panel.screen.focus({preventScroll:true});
  },
};

function syncTerminalCard(panel) {
  panel.card.hidden = !terminalView.overview && panel.host !== terminalView.host;
}

function restoreVisibleScreens() {
  if (!terminalView.open) return;
  for (const panel of panels.values()) restoreTerminalScroll(panel.screen);
}

document.addEventListener("kagent:tools-changing", () => {
  for (const panel of panels.values()) rememberTerminalScroll(panel.screen);
});
document.addEventListener("kagent:tools-updated", event => {
  if (pendingConnection && (event.detail.projectPath !== pendingConnection.projectPath ||
      event.detail.sessionId !== pendingConnection.sessionId || event.detail.host !== pendingConnection.host)) {
    showConnection(false, false);
  }
  const next = {
    open: event.detail.open && event.detail.tab === "terminals",
    host: event.detail.host || localHost,
    overview: event.detail.overview,
  };
  if (next.open === terminalView.open && next.host === terminalView.host &&
      next.overview === terminalView.overview) return;
  const previous = terminalView;
  terminalView = next;
  grid.toggleAttribute("data-overview", terminalView.overview);
  overviewButton.setAttribute("aria-pressed", String(terminalView.overview));
  overviewButton.disabled = panels.size <= 1 && !terminalView.overview;
  for (const panel of panels.values()) {
    const previouslyVisible = !panel.local && previous.open && !panel.card.hidden;
    syncTerminalCard(panel);
    if (!terminalVisible(panel)) clearTimeout(panel.timer);
    else if (!previouslyVisible) refresh(panel);
  }
  if (!terminalView.open && !connection.hidden) showConnection(false, false);
  restoreVisibleScreens();
});

document.addEventListener("visibilitychange", () => {
  for (const panel of panels.values()) {
    clearTimeout(panel.timer);
    if (terminalVisible(panel)) refresh(panel);
  }
});

grid.addEventListener("scroll", event => {
  if (event.target.matches(".screen")) rememberTerminalScroll(event.target);
}, {capture:true, passive:true});
document.addEventListener("kagent:project-opened", restoreVisibleScreens);

function showConnection(open, restoreFocus = true) {
  pendingConnection = null;
  if (open) window.KagentWorkspaceTools.open("terminals", {focus:false});
  if (open && connection.hidden) {
    form.reset();
    text(document.querySelector("#form-error"), "");
  }
  connection.hidden = !open;
  add.setAttribute("aria-expanded", String(open));
  if (open) localNode.open = false;
  if (open) form.elements.host.focus();
  else if (restoreFocus) add.focus();
}

add.onclick = () => showConnection(connection.hidden);
overviewButton.onclick = () => window.KagentWorkspaceTools.setOverview(!terminalView.overview);
document.addEventListener("pointerdown", event => {
  if (localNode.open && !localNode.contains(event.target)) localNode.open = false;
});
localNode.onkeydown = event => {
  if (event.key === "Escape" && localNode.open) {
    event.preventDefault();
    event.stopPropagation();
    localNode.open = false;
    localNode.querySelector("summary").focus();
  }
};
document.querySelector("#cancel").onclick = () => showConnection(false);
function cancelConnection(event) {
  if (event.key !== "Escape" || connection.hidden) return;
  event.preventDefault();
  event.stopPropagation();
  showConnection(false);
}
form.onkeydown = cancelConnection;
add.onkeydown = cancelConnection;
form.oninput = () => { pendingConnection = null; };
form.onsubmit = async event => {
  event.preventDefault();
  if (pendingConnection) return;
  const host = form.elements.host.value.trim();
  const helper = form.elements.helper.value.trim();
  const submission = window.KagentWorkspaceTools.state();
  pendingConnection = submission;
  const error = await connectHost(host, helper);
  if (pendingConnection !== submission) return;
  pendingConnection = null;
  if (error) {
    text(document.querySelector("#form-error"), error);
    return;
  }
  showConnection(false, false);
  window.KagentWorkspaceTools.selectHost(host);
  hostSelect.focus({preventScroll:true});
};

let restoringHosts;
let hostsLoaded = false;
let hostRetryTimer;
let hostRetryDelay = 1000;
function restoreHosts() {
  if (restoringHosts) return restoringHosts;
  clearTimeout(hostRetryTimer);
  restoringHosts = window.__TAURI__.core.invoke("load_fleet_hosts", {legacy:legacyHosts()})
    .then(hosts => {
      if (!panels.has(localHost)) return;
      for (const item of hosts) addHost(item);
      hostsLoaded = true;
      document.dispatchEvent(new Event("kagent:fleet-loaded"));
      document.querySelector("#fleet-load-error").hidden = true;
    })
    .catch(error => {
      restoringHosts = null;
      if (panels.has(localHost)) {
        const notice = document.querySelector("#fleet-load-error");
        text(notice, String(error));
        notice.hidden = false;
        hostRetryTimer = setTimeout(() => restoreHosts().catch(console.error), hostRetryDelay);
        hostRetryDelay = Math.min(30000, hostRetryDelay * 2);
      }
      throw error;
    });
  return restoringHosts;
}

monitorNode(localHost, localNode, {card:localTerminal, screen:document.querySelector("#local-output")});
restoreHosts().catch(console.error);
updateLayout();
window.addEventListener("pagehide", event => {
  if (event.persisted) return;
  clearTimeout(hostRetryTimer);
  for (const panel of panels.values()) {
    clearTimeout(panel.resourceTimer);
    clearTimeout(panel.timer);
    release(panel.watchId);
  }
  panels.clear();
});
