"use strict";

(() => {
  const panel = document.getElementById("network-settings-panel");
  const invoke = (command, args) => window.__TAURI__.core.invoke(command, args);
  const categories = [
    ["model", "模型 API", "用于新发起的模型调用与模型目录请求。本机回环地址直接连接。"],
    ["mcp", "科研数据与 MCP", "用于新的科研数据请求与 MCP 进程。"],
    ["code", "本地代码请求", "用于新启动的本地 PowerShell 与工具进程。"],
  ];
  const names = {system:"跟随系统", direct:"直连", custom:"自定义代理"};
  panel.innerHTML = `<div class="network-controls">
    <button type="button" id="network-reload">重新读取</button><p id="network-load-status" role="status"></p>
  </div><div class="settings-card-grid">${categories.map(([id, label, hint]) => `
    <form id="network-${id}" class="settings-card network-card" aria-labelledby="network-heading-${id}">
      <h3 id="network-heading-${id}">${label}</h3><p class="setting-note">${hint}</p>
      <fieldset disabled>
        <label for="network-mode-${id}">连接方式</label>
        <select name="mode" id="network-mode-${id}">
          <option value="system">跟随系统</option><option value="direct">直连</option><option value="custom">自定义代理</option>
        </select>
        <label for="network-address-${id}" data-proxy hidden>代理地址</label>
        <input type="text" name="address" id="network-address-${id}" placeholder="http://127.0.0.1:7890" maxlength="2048" autocomplete="off" spellcheck="false" data-proxy hidden>
        <div class="network-controls network-actions"><button type="submit">保存</button><button type="button" data-reset>恢复系统</button></div>
      </fieldset><p role="status" data-note></p>
    </form>`).join("")}
    <form id="network-mirrors" class="settings-card network-card" aria-labelledby="network-mirrors-title">
      <h3 id="network-mirrors-title">软件包镜像</h3><p class="setting-note">供新启动的本地工具使用。留空沿用已有环境配置。</p>
      <fieldset disabled>
        <label for="network-conda">Conda 通道</label><input name="conda" id="network-conda" type="url" autocomplete="off" maxlength="2048">
        <label for="network-python">Python 包索引</label><input name="python" id="network-python" type="url" autocomplete="off" maxlength="2048">
        <label for="network-ca">CA 证书包</label><input name="ca_bundle" id="network-ca" type="text" autocomplete="off" maxlength="2048">
        <button type="submit">保存镜像</button>
      </fieldset><p role="status" data-note></p>
    </form></div>`;

  const reload = document.getElementById("network-reload");
  const loadStatus = document.getElementById("network-load-status");
  const mirrorForm = document.getElementById("network-mirrors");
  const rows = categories.map(([category]) => ({category, form:document.getElementById(`network-${category}`)}));
  const forms = [mirrorForm, ...rows.map(row => row.form)];
  const mirrorFields = ["conda", "python", "ca_bundle"];
  let settings;
  let pendingSaves = 0;

  function note(element, text, failed = false) {
    element.dataset.error = String(failed);
    element.textContent = text;
  }

  function syncProxy(form) {
    const custom = form.elements.mode.value === "custom";
    for (const element of form.querySelectorAll("[data-proxy]")) element.hidden = !custom;
    form.elements.address.required = custom;
  }

  function applyRoute(form, route) {
    form.elements.mode.value = route.mode;
    form.elements.address.value = route.address || "";
    syncProxy(form);
    note(form.querySelector("[data-note]"), `已保存 ${names[route.mode]}`);
  }

  async function load() {
    if (reload.disabled) return;
    reload.disabled = true;
    note(loadStatus, "正在读取设置…");
    for (const form of forms) form.querySelector("fieldset").disabled = true;
    try {
      const saved = await invoke("network_settings");
      for (const {category, form} of rows) applyRoute(form, saved[category]);
      for (const key of mirrorFields) mirrorForm.elements[key].value = saved.mirrors[key];
      note(mirrorForm.querySelector("[data-note]"), "");
      settings = saved;
      note(loadStatus, "");
    } catch (error) {
      note(loadStatus, String(error), true);
    } finally {
      reload.disabled = false;
      for (const form of forms) form.querySelector("fieldset").disabled = !settings;
    }
  }

  async function save(form, action) {
    const fields = form.querySelector("fieldset");
    if (!settings || fields.disabled) return;
    fields.disabled = reload.disabled = true;
    pendingSaves += 1;
    try {
      await action();
    } catch (error) {
      note(form.querySelector("[data-note]"), String(error), true);
    } finally {
      pendingSaves -= 1;
      fields.disabled = false;
      reload.disabled = pendingSaves > 0;
    }
  }

  for (const {category, form} of rows) {
    form.elements.mode.addEventListener("change", () => syncProxy(form));
    form.querySelector("[data-reset]").addEventListener("click", () => {
      form.elements.mode.value = "system";
      syncProxy(form);
      form.elements.mode.focus();
    });
    form.addEventListener("submit", event => {
      event.preventDefault();
      save(form, async () => {
        const {mode, address} = form.elements;
        const route = mode.value === "custom" ? {mode:mode.value, address:address.value.trim()} : {mode:mode.value};
        settings[category] = await invoke("save_network_route", {category, route, previous:settings[category]});
        applyRoute(form, settings[category]);
      });
    });
  }
  mirrorForm.addEventListener("submit", event => {
    event.preventDefault();
    save(mirrorForm, async () => {
      const mirrors = Object.fromEntries(mirrorFields.map(key => [key, mirrorForm.elements[key].value.trim()]));
      settings.mirrors = await invoke("save_package_mirrors", {mirrors, previous:settings.mirrors});
      for (const key of mirrorFields) mirrorForm.elements[key].value = settings.mirrors[key];
      note(mirrorForm.querySelector("[data-note]"), "已保存软件包镜像。");
    });
  });
  reload.addEventListener("click", load);
  document.addEventListener("kagent:settings-tab", event => { if (event.detail === "network" && !settings) load(); });
})();
