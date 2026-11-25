"use strict";

(() => {
  const get = id => document.getElementById(id);
  const host = get("memory-host");
  const directory = get("memory-workdir");
  const form = get("memory-form");
  const query = get("memory-query");
  const results = get("memory-results");
  const feedback = get("memory-feedback");
  const invoke = (name, args) => window.__TAURI__.core.invoke(name, args);
  let revision = 0;

  function note(text, failed = false) {
    feedback.dataset.error = String(failed);
    feedback.textContent = text;
  }
  function clearResults() {
    revision++;
    query.disabled = false;
    results.replaceChildren();
    note("");
  }
  function resetScope() {
    form.reset();
    clearResults();
  }
  function text(tag, content) {
    const el = document.createElement(tag);
    el.textContent = content;
    return el;
  }
  function button(title, action) {
    const control = text("button", title);
    control.type = "button";
    control.addEventListener("click", action);
    return control;
  }
  function memoryRow(label, value) {
    const item = document.createElement("article");
    item.className = "setting-row";
    const words = document.createElement("div");
    words.append(text("strong", label), text("p", value));
    item.append(words);
    return item;
  }
  function appendRecord(memory, scope, generation) {
    const row = memoryRow(memory.name, memory.value);
    const actions = document.createElement("div");
    actions.className = "memory-confirm";
    const remove = button("撤回", () => {
      const cancel = button("取消", () => { actions.replaceChildren(remove); remove.focus(); });
      const confirm = button("确认撤回", async () => {
        if (generation !== revision || confirm.disabled) return;
        confirm.disabled = cancel.disabled = true;
        try {
          await invoke("project_forget_named_memory", {...scope, name:memory.name, version:memory.version});
          if (revision !== generation) return;
          await readScope(scope, `已撤回「${memory.name}」。`);
        } catch (error) {
          if (revision !== generation) return;
          clearResults();
          note(`撤回失败 · ${error} 请重新查询。`, true);
        }
      });
      actions.replaceChildren(confirm, cancel);
      cancel.focus();
    });
    remove.setAttribute("aria-label", `撤回记忆「${memory.name}」`);
    actions.append(remove);
    row.append(actions);
    results.append(row);
  }
  async function readScope(scope, success = "") {
    clearResults();
    const generation = revision;
    query.disabled = true;
    note("正在读取项目记忆…");
    try {
      const {preference, memories} = await invoke("project_named_memories", scope);
      if (revision !== generation) return;
      note(success);
      results.append(text("h3", "项目偏好"), text("p", preference?.value || "此范围还没有保存项目偏好。"));
      results.append(text("h3", `命名记忆 · ${memories.length}`));
      for (const memory of memories) appendRecord(memory, scope, generation);
      if (!memories.length) results.append(text("p", "此范围还没有保存命名记忆。"));
    } catch (error) {
      if (revision === generation) note(`读取项目记忆失败 · ${error}`, true);
    } finally { if (revision === generation) query.disabled = false; }
  }
  form.addEventListener("input", clearResults);
  form.addEventListener("submit", event => {
    event.preventDefault();
    if (!query.disabled) readScope({host:host.value.trim(), workdir:directory.value.trim()});
  });
  document.addEventListener("kagent:settings-tab", event => {
    if (event.detail !== "memory") { clearResults(); return; }
    const names = ["本机", ...[...document.querySelectorAll(".host-panel .host-name")].map(el => el.textContent)];
    get("memory-hosts").replaceChildren(...names.map(name => new Option(name, name)));
  });
  get("workspace-settings").addEventListener("close", resetScope);
  document.addEventListener("kagent:project-opened", resetScope);
  document.addEventListener("kagent:workspace-left", resetScope);
})();
