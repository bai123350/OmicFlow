"use strict";

(() => {
  const panel = document.getElementById("session-context-controls");
  panel.innerHTML = `<section class="session-section" aria-labelledby="session-context-heading">
    <header class="session-section-head">
      <svg class="session-section-icon" width="18" height="18" aria-hidden="true"><use href="features/research-sidebar/icons.svg#context"></use></svg>
      <div><h3 id="session-context-heading">模型上下文</h3>
        <p data-en="These settings apply to all projects.">此处设置对所有项目生效。</p></div>
    </header>
    <form id="session-context-form">
      <fieldset aria-labelledby="session-context-heading" disabled>
        <div class="session-option">
          <label for="session-dialogue-limit">每次带入的历史问答</label>
          <select id="session-dialogue-limit">
            <option value="0" data-en="Off">关闭</option><option value="1" data-en="1 turn">1 轮</option>
            <option value="3">3 轮</option><option value="6">6 轮</option>
            <option value="12" data-en="12 turns">12 轮</option><option value="16">16 轮</option>
          </select>
        </div>
        <label class="session-option" for="session-compact-dialogue">
          <span>容量不足时缩短旧对话</span><input type="checkbox" role="switch" id="session-compact-dialogue">
        </label>
      </fieldset>
      <footer class="session-footer">
        <p id="session-context-status" role="status"></p>
        <button id="session-context-retry" type="button" hidden>重新读取</button>
        <button type="submit" class="settings-primary" id="session-context-save" disabled>保存上下文设置</button>
      </footer>
    </form>
  </section>`;
  const fieldset = panel.querySelector("fieldset");
  const get = id => document.getElementById(id);
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  const status = get("session-context-status");
  const retry = get("session-context-retry");
  const dialogue = get("session-dialogue-limit");
  const compact = get("session-compact-dialogue");
  const save = get("session-context-save");
  const form = get("session-context-form");
  let saved = null;
  let busy = false;

  function changed() {
    return saved && (Number(dialogue.value) !== saved.dialogue || compact.checked !== saved.compact);
  }
  function controls() {
    fieldset.disabled = busy || !saved;
    save.disabled = fieldset.disabled || !changed();
  }
  function feedback(message, error = false, english) {
    if (english) status.dataset.en = english;
    else delete status.dataset.en;
    status.dataset.error = String(error);
    status.textContent = message;
  }
  function show(preferences) {
    const value = String(preferences.dialogue);
    if (![...dialogue.options].some(option => option.value === value)) {
      const option = new Option(`${value} 轮`, value);
      option.dataset.en = `${value} turns`;
      dialogue.add(option);
    }
    dialogue.value = value;
    compact.checked = preferences.compact;
    saved = preferences;
  }
  async function load() {
    if (busy || saved) return;
    busy = true;
    controls();
    retry.hidden = true;
    feedback("正在读取…");
    try {
      show(await invoke("get_session_context"));
      feedback("");
    } catch (error) {
      feedback(String(error), true);
      retry.hidden = false;
    } finally {
      busy = false;
      controls();
    }
  }
  form.addEventListener("change", () => {
    controls();
    if (changed()) feedback("尚未保存。", false, "Unsaved changes.");
    else feedback("");
  });
  form.addEventListener("submit", async event => {
    event.preventDefault();
    if (busy || !changed()) return;
    busy = true;
    controls();
    feedback("正在保存…");
    try {
      show(await invoke("save_session_context", {preferences:{dialogue:Number(dialogue.value), compact:compact.checked}}));
      feedback("已保存，下次发送时生效。");
    } catch (error) {
      feedback(String(error), true);
    } finally {
      busy = false;
      controls();
    }
  });
  retry.addEventListener("click", load);
  document.addEventListener("kagent:settings-tab", event => { if (event.detail === "agent") load(); });
})();
