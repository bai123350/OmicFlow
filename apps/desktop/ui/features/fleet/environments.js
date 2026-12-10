"use strict";

(() => {
  const get = id => document.getElementById(id);
  const dialog = get("workspace-settings");
  const section = get("servers-title").closest("section");
  const addButton = get("library-servers");
  const form = get("runtime-connect");
  const rows = new Map();

  function button(parent, label, action) {
    const item = document.createElement("button");
    item.type = "button";
    item.textContent = label;
    item.addEventListener("click", action);
    parent.append(item);
  }
  function card(node) {
    const root = document.createElement("article");
    root.className = "runtime-card";
    const title = document.createElement("h4");
    title.textContent = node.local ? "Windows 本机" : node.host;
    const status = document.createElement("span");
    status.className = "runtime-health";
    const heading = document.createElement("header");
    heading.append(title, status);
    const binding = document.createElement("p");
    binding.textContent = node.local ? "本机文献检索与目录整理" : "SSH · tmux · " + node.helper;
    const metrics = document.createElement("p");
    const stamp = document.createElement("p");
    const error = document.createElement("p");
    error.className = "runtime-error";
    const actions = document.createElement("div");
    actions.className = "runtime-actions";
    button(actions, "查看终端", () => {
      dialog.close();
      if (document.body.dataset.view === "home") window.KagentNavigation.openWorkspace();
      window.KagentFleet.showTerminal(node.host);
    });
    if (!node.local) button(actions, "移除主机", async () => {
      const error = await window.KagentFleet.removeHost(node.host);
      if (error) { get("runtime-detect-error").textContent = error; return; }
      addButton.focus();
    });
    root.append(heading, binding, metrics, stamp, error, actions);
    get(node.local ? "runtime-local" : "runtime-remotes").append(root);
    return {root, status, metrics, stamp, error};
  }
  function render() {
    const current = window.KagentFleet.nodes();
    const hosts = new Set(current.map(node => node.host));
    for (const [host, row] of rows) {
      if (!hosts.has(host)) { row.root.remove(); rows.delete(host); }
    }
    for (const node of current) {
      if (!rows.has(node.host)) rows.set(node.host, card(node));
      const row = rows.get(node.host);
      row.status.dataset.health = node.health || "pending";
      row.status.textContent = node.status;
      row.metrics.textContent = "CPU " + node.cpu + "% · 可用内存 " + node.memory + " GiB · " +
        (node.local ? "逻辑处理器 " : "1 分钟负载 ") + node.load;
      row.stamp.textContent = node.sampled ? "最近采样 " + node.sampled : "等待首次成功采样";
      row.error.textContent = node.error;
    }
    get("runtime-empty").hidden = current.some(node => !node.local);
  }
  async function detect() {
    const trigger = get("runtime-detect");
    if (trigger.disabled) return;
    trigger.disabled = true;
    get("runtime-detect-error").textContent = "";
    try {
      const paths = await window.__TAURI__.core.invoke("detect_local_environment");
      for (const tool of ["powershell", "ssh"]) get("runtime-" + tool).textContent = paths[tool] || "未检测到";
    } catch (error) {
      get("runtime-powershell").textContent = get("runtime-ssh").textContent = "无法检测";
      get("runtime-detect-error").textContent = String(error);
    } finally {
      trigger.disabled = false;
    }
  }
  function edit(open) {
    form.hidden = !open;
    addButton.setAttribute("aria-expanded", String(open));
    form.reset();
    get("runtime-connect-error").textContent = "";
    (open ? form.elements.host : addButton).focus();
  }
  addButton.addEventListener("click", () => edit(form.hidden));
  get("runtime-cancel").addEventListener("click", () => edit(false));
  form.addEventListener("submit", async event => {
    event.preventDefault();
    const error = await window.KagentFleet.connectHost(form.elements.host.value.trim(), form.elements.helper.value.trim());
    if (error) get("runtime-connect-error").textContent = error;
    else edit(false);
  });
  get("runtime-detect").addEventListener("click", detect);
  document.addEventListener("kagent:settings-tab", event => {
    if (event.detail === "servers") { render(); detect(); }
  });
  document.addEventListener("kagent:fleet-updated", () => {
    if (dialog.open && !section.hidden) render();
  });
})();
