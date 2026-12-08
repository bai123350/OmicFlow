"use strict";
(() => {
  const panel = document.getElementById("credentials-panel");
  const invoke = (command, args) => window.__TAURI__.core.invoke(command, args);
  panel.innerHTML = `
    <p>管理科研服务的密钥。Windows 凭据管理器负责保存密钥。</p>
    <div id="credentials-list"></div>
    <button id="credentials-add" type="button" hidden>添加 WispStudy 凭据</button>
    <form id="credentials-form" hidden>
      <h3 id="credentials-editor-title"></h3>
      <label>名称<input id="credentials-name" required maxlength="80" autocomplete="off"></label>
      <label>环境变量<input id="credentials-variable" required maxlength="64" autocomplete="off" spellcheck="false" aria-describedby="credentials-variable-help"></label>
      <small id="credentials-variable-help">使用大写字母、数字和下划线，以 _KEY、_TOKEN、_SECRET 或 _PASSWORD 结尾。</small>
      <label>密钥<input id="credentials-key" type="password" required maxlength="2048" autocomplete="new-password" spellcheck="false"></label>
      <div class="credentials-actions"><button type="submit">保存凭据</button><button id="credentials-cancel" type="button">取消</button></div>
    </form>
    <p id="credentials-status" role="status" aria-live="polite"></p>
    <button id="credentials-retry" type="button" hidden>重新读取</button>`;
  const get = id => document.getElementById("credentials-" + id);
  let current = null;
  let confirming = null;
  let items = [];
  let supported = false;
  let generation = 0;
  let editing = false;
  let pendingWrite = Promise.resolve();

  function button(text, handler) {
    const el = document.createElement("button");
    el.type = "button";
    el.textContent = text;
    el.addEventListener("click", handler);
    return el;
  }
  function status(message, error = false) {
    get("status").textContent = message;
    get("status").dataset.error = String(error);
  }
  function closeEditor() {
    current = null;
    get("form").reset();
    get("form").hidden = true;
  }
  function edit(item) {
    closeEditor();
    confirming = null;
    current = item;
    const builtin = item?.scope === "openalex";
    get("editor-title").textContent = item ? (item.stored ? "替换" : "设置") + " " + item.name + " 凭据" : "添加 WispStudy 凭据";
    get("name").value = item?.name || "";
    get("name").readOnly = builtin;
    get("variable").value = item?.variable || "";
    get("variable").readOnly = Boolean(item);
    get("variable-help").hidden = Boolean(item);
    get("form").hidden = false;
    render();
    status("");
    (item ? get("key") : get("name")).focus();
  }
  function render() {
    const cards = items.map(item => {
      const card = document.createElement("article");
      card.dataset.credentialVariable = item.variable;
      const details = document.createElement("div");
      const title = document.createElement("strong");
      title.textContent = item.name;
      title.translate = false;
      const badge = document.createElement("small");
      badge.textContent = item.stored ? "已保存" : item.from_env ? "来自环境变量" : "未设置";
      const line = document.createElement("p");
      line.textContent = item.scope === "openalex"
        ? "用于 OpenAlex 文献检索与引文追踪。环境变量为 " + item.variable + "。"
        : "仅传给已配置的本机 WispStudy MCP · " + item.variable;
      details.append(title, badge, line);
      const actions = document.createElement("div");
      actions.className = "credentials-actions";
      if (supported && confirming === item) {
        actions.append(button("确认移除", () => mutate("remove_service_credential", {
          scope:item.scope, variable:item.variable
        }, "凭据已移除。")), button("取消", () => { confirming = null; render(); status(""); }));
      } else if (supported) {
        actions.append(button(item.stored ? "替换" : "设置", () => edit(item)));
        if (item.stored) actions.append(button("移除", () => {
          closeEditor(); confirming = item; render();
          status("移除 " + item.name + " 已保存的凭据？");
          actionsFor(item)?.querySelector("button")?.focus();
        }));
      }
      card.append(details, actions);
      return card;
    });
    get("list").replaceChildren(...cards);
    get("add").hidden = !supported;
  }
  function actionsFor(item) {
    return [...get("list").children].find(el => el.dataset.credentialVariable === item.variable)?.lastElementChild;
  }
  function lock(locked) {
    editing = locked;
    for (const el of panel.querySelectorAll("button,input")) el.disabled = locked;
  }
  async function load(message = "") {
    const version = ++generation;
    closeEditor();
    confirming = null;
    lock(true);
    get("retry").hidden = true;
    status("正在读取凭据…");
    try {
      await pendingWrite;
      if (version !== generation) return;
      const data = await invoke("list_service_credentials");
      if (version !== generation) return;
      supported = data.supported;
      items = data.items;
      render();
      status(message || (supported ? "" : "当前平台可通过 OPENALEX_API_KEY 配置 OpenAlex。"));
    } catch (error) {
      if (version !== generation) return;
      supported = false; items = []; render();
      get("retry").hidden = false;
      status(String(error), true);
    } finally { if (version === generation) lock(false); }
  }
  async function mutate(command, args, message) {
    if (editing) return;
    const version = generation;
    lock(true);
    try {
      const operation = invoke(command, args);
      pendingWrite = operation.catch(() => {});
      await operation;
      if (version === generation) await load(message);
    } catch (error) {
      if (version === generation) status(String(error), true);
    } finally { if (version === generation) lock(false); }
  }
  get("form").addEventListener("submit", event => {
    event.preventDefault();
    const variable = get("variable").value.trim();
    if (!current && items.some(item => item.variable === variable)) {
      status("此环境变量已登记，请在列表中选择替换。", true); return;
    }
    const key = get("key").value;
    get("key").value = "";
    mutate("save_service_credential", {
      scope:current?.scope || "wisp-study", variable, name:get("name").value, key
    }, "凭据已保存。");
  });
  get("cancel").addEventListener("click", closeEditor);
  get("add").addEventListener("click", () => edit(null));
  get("retry").addEventListener("click", () => load());
  function leave() { generation++; closeEditor(); confirming = null; }
  document.addEventListener("kagent:settings-tab", event => {
    if (event.detail === "credentials") load(); else leave();
  });
  panel.closest("dialog")?.addEventListener("close", leave);
})();
