"use strict";

const refreshDelay = 2000;
const settingsKey = "kagent.terminals.hosts.v1";
const defaultHelper = "remote/kagent_tmux.py";
const panels = new Map();
const grid = document.querySelector("#panels");
const template = document.querySelector("#panel-template");
const dialog = document.querySelector("#connection");
const form = document.querySelector("#connect-form");
const formatTime = new Intl.DateTimeFormat("zh-CN", { timeStyle: "medium", hour12: false });

function text(element, value) {
  if (element.textContent !== value) element.textContent = value;
}

function updateLayout() {
  const n = panels.size;
  document.querySelector("#empty").hidden = n > 0;
  text(document.querySelector("#count"), n ? `正在查看 ${n} 台服务器` : "尚未添加服务器");
}

function saveHosts() {
  const hosts = Array.from(panels.values(), panel => ({host: panel.host, helper: panel.helper}));
  try {
    localStorage.setItem(settingsKey, JSON.stringify(hosts));
  } catch {
    // Panels remain usable when browser storage is disabled or full.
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
    text(panel.time, `采集 ${formatTime.format(new Date())}`);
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
    panels.delete(host);
    root.remove();
    saveHosts();
    updateLayout();
  };
  panels.set(host, panel);
  grid.append(root);
  updateLayout();
  refresh(panel);
}

function addDialog() {
  form.reset();
  text(document.querySelector("#form-error"), "");
  dialog.showModal();
  form.elements.host.focus();
}

document.querySelector("#add").onclick = addDialog;
document.querySelector("#empty-add").onclick = addDialog;
document.querySelector("#cancel").onclick = () => dialog.close();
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
  dialog.close();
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
