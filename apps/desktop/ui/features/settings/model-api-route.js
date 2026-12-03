"use strict";

(() => {
  const details = document.getElementById("model-api-routing");
  const container = document.getElementById("model-api-route-panel");
  container.innerHTML = `<form id="model-api-route-form"><fieldset disabled>
    <label for="model-api-route-mode">连接方式</label>
    <select id="model-api-route-mode" name="mode">
      <option value="inherit">继承模型 API 设置</option><option value="direct">直连</option><option value="custom">自定义代理</option>
    </select>
    <label for="model-api-route-address" data-route-proxy hidden>代理地址</label>
    <input id="model-api-route-address" data-route-proxy hidden name="address" type="text" maxlength="2048" spellcheck="false" autocomplete="off">
    <button type="submit">保存此地址的路由</button>
  </fieldset></form><p class="setting-note" id="model-api-route-base"></p><p role="status" id="model-api-route-status"></p>
  <button type="button" id="model-api-route-reload" hidden>重新读取路由</button>`;

  const get = id => document.getElementById("model-api-route-" + id);
  const form = get("form");
  const fieldset = form.querySelector("fieldset");
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  let target;
  let saved;
  let generation = 0;
  let throttle;
  let writing = Promise.resolve();

  function proxyField() {
    const custom = get("mode").value === "custom";
    for (const element of form.querySelectorAll("[data-route-proxy]")) element.hidden = !custom;
    get("address").required = custom;
  }

  function render(view) {
    saved = view;
    get("base").textContent = view.base_url;
    get("mode").value = view.route?.mode || "inherit";
    get("address").value = view.route?.address || "";
    fieldset.disabled = view.loopback;
    get("status").textContent = view.loopback ? "本机回环服务始终直连。" : "同一 API 地址的所有模型按此路由连接。";
    proxyField();
  }

  async function load(id) {
    await writing.catch(() => {});
    if (!target || !details.open || id !== generation) return;
    try {
      const view = await invoke("get_model_api_route", target);
      if (details.open && id === generation) render(view);
    } catch (error) {
      if (details.open && id === generation) showError(error);
    }
  }

  function showError(error) {
    get("status").textContent = String(error);
    get("reload").hidden = false;
  }

  function refresh(delay = 0) {
    clearTimeout(throttle);
    const id = ++generation;
    saved = undefined;
    fieldset.disabled = true;
    get("reload").hidden = true;
    if (details.open && target) {
      get("status").textContent = "正在读取此地址的路由…";
      throttle = setTimeout(() => load(id), delay);
    }
  }

  get("reload").addEventListener("click", () => refresh());
  details.addEventListener("toggle", () => { if (details.open) refresh(); });
  document.addEventListener("kagent:settings-tab", event => {
    if (event.detail === "models" && details.open) refresh();
  });
  document.addEventListener("kagent:model-api-address", event => {
    if (target?.provider === event.detail.provider && target?.baseUrl === event.detail.baseUrl) return;
    target = event.detail;
    get("base").textContent = "";
    get("status").textContent = "";
    get("address").value = "";
    refresh(180);
  });

  form.elements.mode.addEventListener("change", proxyField);
  form.addEventListener("submit", async event => {
    event.preventDefault();
    if (fieldset.disabled || !saved || !target) return;
    const mode = get("mode").value;
    const route = mode === "inherit" ? null : mode === "direct" ? {mode} : {mode,address:get("address").value.trim()};
    const id = generation;
    fieldset.disabled = true;
    get("reload").hidden = true;
    try {
      writing = invoke("save_model_api_route", {...target, route, previous:saved.route});
      const view = await writing;
      if (id === generation) {
        render(view);
        get("status").textContent = "此地址的网络路由已保存。";
      }
    } catch (error) {
      if (id === generation) {
        fieldset.disabled = false;
        showError(error);
      }
    }
  });
})();
