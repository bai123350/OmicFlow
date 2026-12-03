"use strict";

(() => {
  const panel = document.getElementById("session-context-controls");
  panel.innerHTML = `<section class="settings-card" aria-labelledby="session-context-heading">
    <h3 id="session-context-heading">模型上下文</h3>
    <form id="session-context-form"><fieldset disabled>
      <div class="setting-row"><label for="session-dialogue-limit">每次带入的历史问答</label>
        <select id="session-dialogue-limit">
          <option value="0">关闭</option><option value="1">1 轮</option><option value="3">3 轮</option>
          <option value="6">6 轮</option><option value="12">12 轮</option><option value="16">16 轮</option>
        </select></div>
      <div class="setting-row"><label for="session-compact-dialogue">容量不足时缩短旧对话</label>
        <input type="checkbox" id="session-compact-dialogue"></div>
      <div class="research-setting-actions"><button type="submit">保存上下文设置</button></div>
    </fieldset></form><p id="session-context-status" role="status"></p>
    <button id="session-context-retry" type="button" hidden>重新读取</button>
  </section>`;
  const fieldset = panel.querySelector("fieldset");
  const get = id => document.getElementById(id);
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const status = get("session-context-status");
  const retry = get("session-context-retry");
  const dialogue = get("session-dialogue-limit");
  const compact = get("session-compact-dialogue");
  let loaded = false;
  function show(preferences) {
    let value = String(preferences.dialogue);
    if (![...dialogue.options].some(option => option.value === value)) dialogue.add(new Option(`${value} 轮`, value));
    dialogue.value = value;
    compact.checked = preferences.compact;
  }
  async function load() {
    fieldset.disabled = true;
    retry.hidden = true;
    try {
      show(await invoke("get_session_context"));
      status.textContent = "";
      loaded = true;
    } catch (error) {
      status.textContent = String(error);
      retry.hidden = false;
    } finally {
      fieldset.disabled = !loaded;
    }
  }
  get("session-context-form").addEventListener("submit", async event => {
    event.preventDefault();
    if (fieldset.disabled) return;
    fieldset.disabled = true;
    try {
      show(await invoke("save_session_context", {preferences:{dialogue:Number(dialogue.value), compact:compact.checked}}));
      status.textContent = "已保存，下次发送时生效。";
    } catch (error) {
      status.textContent = String(error);
    } finally {
      fieldset.disabled = false;
    }
  });
  retry.addEventListener("click", load);
  document.addEventListener("kagent:settings-tab", event => { if (event.detail === "agent" && !loaded) load(); });
})();
