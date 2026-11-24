"use strict";

const refreshDelay = 2000;
const resourceReadDelay = 2000;
const settingsKey = "kagent.terminals.hosts.v1";
const defaultHelper = "remote/kagent_tmux.py";
const panels = new Map();
const grid = document.querySelector("#panels");
const template = document.querySelector("#panel-template");
const connection = document.querySelector("#connection");
const add = document.querySelector("#add");
const emptyAdd = document.querySelector("#empty-add");
const form = document.querySelector("#connect-form");
const formatTime = new Intl.DateTimeFormat("zh-CN", { timeStyle: "medium", hour12: false });

function text(element, value) {
  if (element.textContent !== value) element.textContent = value;
}

function updateLayout() {
  const health = Array.from(panels.values(), p => p.root.dataset.health);
  document.querySelector("#empty").hidden = panels.size > 0;
  text(document.querySelector("#total"), String(panels.size));
  text(document.querySelector("#healthy"), String(health.filter(state => state === "ok").length));
  const count = health.filter(state => state === "error" || state === "stale").length;
  const attention = document.querySelector("#attention");
  text(attention, String(count));
  attention.toggleAttribute("data-active", count > 0);
}

function saveHosts() {
  const hosts = Array.from(panels.values(), panel => ({host: panel.host, helper: panel.helper}));
  try {
    localStorage.setItem(settingsKey, JSON.stringify(hosts));
  } catch {
    // Panels remain usable when browser storage is disabled or full.
  }
}

function gib(bytes) {
  if (!Number.isFinite(bytes)) return "—";
  const value = bytes / 2 ** 30;
  return value > 0 && value < 0.1 ? "<0.1" : value.toFixed(1);
}

function renderResources(panel, sample) {
  const r = sample.resources;
  const cpuKnown = Number.isFinite(r?.cpu_percent);
  text(panel.cpu, cpuKnown ? r.cpu_percent.toFixed(1) : "—");
  panel.cpuMeter.hidden = !cpuKnown;
  if (cpuKnown) panel.cpuMeter.value = r.cpu_percent;
  text(panel.mem, gib(r?.memory_available_bytes));
  text(panel.memTotal, `总量 ${gib(r?.memory_total_bytes)} GiB`);
  text(panel.load, Number.isFinite(r?.load_one) ? r.load_one.toFixed(2) : "—");
  const last = Number.isFinite(sample.last_success_ms) ? new Date(sample.last_success_ms) : null;
  text(panel.lastSuccess, last ? formatTime.format(last) : "—");
  panel.lastSuccess.title = last ? last.toLocaleString("zh-CN") : "暂无成功样本";
  const failed = sample.status === "degraded" || sample.status === "unreachable";
  const normal = sample.status === "ok" && last !== null;
  const health = failed ? "error" : sample.stale ? "stale" : normal ? "ok" : "pending";
  let state = {ok: "采样正常", stale: "样本陈旧", pending: "待采样", error: "采样异常"}[health];
  if (failed) {
    state = sample.status === "unreachable" ? "采集通道不可达" : "采样异常";
    if (sample.stale && last) state += " · 样本陈旧";
  }
  panel.root.dataset.health = health;
  text(panel.resourceState, state);
  panel.resourceError.hidden = !sample.error;
  const failures = sample.consecutive_failures;
  const prefix = failures > 0 ? `连续 ${failures} 次失败 · ` : "";
  text(panel.resourceError, sample.error ? prefix + sample.error : "");
  updateLayout();
}

function release(id) {
  if (id != null) window.__TAURI__.core.invoke("unwatch_resources", {id}).catch(console.error);
}

async function readResources(panel) {
  const active = () => panels.get(panel.host) === panel;
  try {
    if (panel.watchId == null) {
      const id = await window.__TAURI__.core.invoke("watch_resources", {host: panel.host, helper: panel.helper});
      if (!active()) { release(id); return; }
      panel.watchId = id;
    }
    const sample = await window.__TAURI__.core.invoke("resource_snapshot", {id: panel.watchId});
    if (!active()) return;
    if (sample == null) panel.watchId = null; // Backend registry was reset; subscribe on the next read.
    renderResources(panel, sample ?? {status: "pending"});
  } catch (error) {
    if (!active()) return;
    panel.root.dataset.health = "error";
    text(panel.resourceState, "读取巡查状态失败");
    text(panel.resourceError, String(error));
    panel.resourceError.hidden = false;
    updateLayout();
  } finally {
    if (active()) panel.resourceTimer = setTimeout(() => readResources(panel), resourceReadDelay);
  }
}

function renderScreen(panel, job) {
  const {screen, directory, command} = panel;
  const previous = panel.shownId;
  const changedJob = previous !== job.operation_id;
  const selection = window.getSelection();
  // Leave copied/selected output intact until the user releases the selection.
  if (!changedJob && selection && !selection.isCollapsed && screen.contains(selection.anchorNode)) return;
  text(directory, job.workdir);
  text(command, job.command);
  const body = job.screen || "等待终端输出…";
  if (changedJob || screen.textContent !== body) {
    const followBottom = changedJob || screen.scrollHeight - screen.clientHeight - screen.scrollTop < 8;
    const top = screen.scrollTop;
    const left = screen.scrollLeft;
    text(screen, body);
    screen.scrollTop = followBottom ? screen.scrollHeight : top;
    screen.scrollLeft = changedJob ? 0 : left;
  }
  panel.shownId = job.operation_id;
  panel.info.hidden = false;
}

function renderJobs(panel, jobs) {
  const select = panel.select;
  panel.jobs = jobs;
  if (!jobs.length) {
    // The most recent successful screen remains readable after tmux exits.
    panel.picker.hidden = true;
    text(panel.state, panel.shownId ? "空闲 · 保留上次画面" : "空闲");
    if (!panel.shownId) text(panel.screen, "当前没有运行中的 Kagent 作业。");
    return;
  }
  const active = jobs.find(job => job.operation_id === select.value) || jobs[0];
  const changed = select.options.length !== jobs.length || jobs.some((job, i) =>
    select.options[i]?.value !== job.operation_id || select.options[i]?.text !== job.session
  );
  if (changed) {
    select.replaceChildren(...jobs.map(job => new Option(job.session, job.operation_id)));
  }
  select.value = active.operation_id;
  panel.picker.hidden = false;
  text(panel.state, `在线 · ${jobs.length} 个作业`);
  renderScreen(panel, active);
}

async function refresh(panel) {
  if (panel.busy || panels.get(panel.host) !== panel) return;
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
    panel.root.dataset.state = jobs.length ? "live" : "idle";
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
      panel.timer = setTimeout(() => refresh(panel), refreshDelay);
    }
  }
}

function addHost(host, helper) {
  if (panels.has(host)) return;
  const root = template.content.firstElementChild.cloneNode(true);
  const find = selector => root.querySelector(selector);
  const panel = {
    host, helper, root, timer: null, busy: false, jobs: [], shownId: null,
    watchId: null, resourceTimer: null,
    cpu: find(".cpu"), cpuMeter: find(".cpu-meter"), mem: find(".mem"),
    memTotal: find(".mem-total"), load: find(".load"), lastSuccess: find(".resource-stamp time"),
    resourceError: find(".resource-error"), resourceState: find(".resource-state"),
    screen: find(".screen"), state: find(".state"), failure: find(".failure"),
    time: find(".sample-time"), picker: find(".jobs"), select: find("select"),
    info: find(".command"), directory: find(".directory"), command: find("code"),
    refresh: find(".refresh"),
  };
  root.setAttribute("aria-label", host);
  panel.select.setAttribute("aria-label", host + " 的作业");
  text(find(".host-name"), host);
  text(panel.state, "正在读取终端");
  panel.refresh.onclick = () => refresh(panel);
  panel.select.onchange = () => {
    const job = panel.jobs.find(item => item.operation_id === panel.select.value);
    if (job) renderScreen(panel, job);
  };
  find(".remove").onclick = () => {
    clearTimeout(panel.timer);
    clearTimeout(panel.resourceTimer);
    panels.delete(host);
    release(panel.watchId);
    root.remove();
    saveHosts();
    updateLayout();
  };
  panels.set(host, panel);
  grid.append(root);
  updateLayout();
  refresh(panel);
  readResources(panel);
}

function showConnection(open) {
  if (open && connection.hidden) {
    form.reset();
    text(document.querySelector("#form-error"), "");
  }
  connection.hidden = !open;
  add.setAttribute("aria-expanded", String(open));
  emptyAdd.setAttribute("aria-expanded", String(open));
  if (open) form.elements.host.focus();
  else add.focus();
}

add.onclick = emptyAdd.onclick = () => showConnection(true);
document.querySelector("#cancel").onclick = () => showConnection(false);
form.onkeydown = event => { if (event.key === "Escape") showConnection(false); };
form.onsubmit = event => {
  event.preventDefault();
  const host = form.elements.host.value.trim();
  const helper = form.elements.helper.value.trim();
  if (!host || !helper || panels.has(host)) {
    text(document.querySelector("#form-error"), panels.has(host) ? "这台服务器已经在窗口中。" : "请填写 SSH 主机和远端路径。");
    return;
  }
  addHost(host, helper);
  saveHosts();
  showConnection(false);
};

try {
  const stored = JSON.parse(localStorage.getItem(settingsKey) || "[]");
  if (Array.isArray(stored)) {
    for (const item of stored) {
      if (item && typeof item.host === "string" && item.host.trim()) {
        addHost(item.host, typeof item.helper === "string" && item.helper ? item.helper : defaultHelper);
      }
    }
  }
} catch {
  // A malformed stored configuration leaves the add-host form available.
}
updateLayout();
window.addEventListener("pagehide", event => {
  if (event.persisted) return;
  for (const panel of panels.values()) {
    clearTimeout(panel.resourceTimer);
    clearTimeout(panel.timer);
    release(panel.watchId);
  }
  panels.clear();
});
